//! Drop a *dormant*, not-yet-booted A/B update. This is the recovery
//! subset of libsnapshot cancellation, not a general-purpose snapshot reset.
//! No unmapping, switching slots, touching super or deleting files on /data.
//! An active mapping is a reason to defer to Android, not to tear it down.

use super::*;
use crate::{Abandon, BootSlots, SnapshotState, Standing, METADATA, standing_locked};
use std::os::unix::fs::MetadataExt;

pub struct UpdateReview {
    /// Identifies the disk reading for local diagnostics. Never includes names or file contents.
    pub record: Option<UpdateState>,
    pub phase: SnapshotState,
    pub standing: Standing,
    pub abandon: Abandon,
    pub ticket: Option<AbandonTicket>,
}

/// There is no public constructor. A confirmation is bound to the *same*
/// update, slot flags, snapshot records and image table, not just to a
/// boolean captured when the page opened. Never log this (it includes OTA
/// metadata). Taking the ticket consumes the authorization.
#[derive(PartialEq)]
pub struct AbandonTicket {
    current: Slot,
    boot: (BootSlots, MergeStatus),
    generation: (u64, u64, i64, i64),
    state: Vec<u8>,
    snapshots: Vec<(String, Vec<u8>)>,
    indicators: Vec<(&'static str, Vec<u8>)>,
    images: Option<Vec<u8>>,
    image_names: Vec<String>,
}

// These are libsnapshot's per-update indicators, not the directory, state,
// snapshot descriptions or backing storage. Leave the source marker until last.
const INDICATORS: [&str; 5] = ["rollback-indicator", "allow-forward-merge", "old-partition-metadata", "snapuserd-from-system", SOURCE];

fn optional(path: &Path) -> Result<Option<Vec<u8>>> {
    let meta = match path.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(meta.is_file() && meta.nlink() == 1 && meta.len() <= 16 * 1024 * 1024, "not an OTA record: {}", path.display());
    Ok(Some(fs::read(path).with_context(|| format!("read {}", path.display()))?))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 36 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn source_ok(slot: Slot, slots: BootSlots) -> bool {
    let index = slot.number() as usize;
    slot == slots.active && slots.bootable[index] && slots.successful[index]
}

/// A disconnected source indicator is normal during Initiated, never
/// sufficient evidence for an Unverified package. A target slot that could
/// still boot after its backing images went away is not safe to abandon.
fn eligibility(update: &UpdateStatus, current: Slot, source: Option<Slot>, boot: (BootSlots, MergeStatus)) -> Abandon {
    let (slots, hal) = boot;
    let target = current.other().number() as usize;
    if !source_ok(current, slots) || slots.bootable[target] || slots.successful[target] {
        return Abandon::UnsafeSlot;
    }
    if source.is_some_and(|slot| slot != current) || hal == MergeStatus::Merging
        || update.merge_phase != MergePhase::NoMerge as i32 || update.merge_failure_code != FailureCode::Ok as i32
    {
        return Abandon::InUse;
    }
    match (state_of(update), hal) {
        (Ok(UpdateState::Initiated), MergeStatus::None) => Abandon::Ready,
        (Ok(UpdateState::Unverified), MergeStatus::Snapshotted) if source == Some(current) => Abandon::Ready,
        _ => Abandon::Unknown,
    }
}

fn idle(current: Slot, names: &[String]) -> Result<bool> {
    // Check what is really mapped, including dm-user. A missing name or
    // unreadable map is not evidence that the old system can run unaided.
    let md = skyward_lp::read(&Path::new(BY_NAME).join("super"), current.number())?;
    ensure!(md.damaged.is_empty(), "cannot confirm the source partition layout");
    let mut system = false;
    for p in md.partitions.iter().filter(|p| p.name.ends_with(current.suffix())) {
        if p.name == format!("system{}", current.suffix()) && !p.extents.is_empty() && p.attributes & skyward_lp::ATTR_DISABLED == 0 {
            system = true;
        }
        if dm::status(&p.name)?.is_some() {
            let table = dm::table_status(&p.name)?;
            if table.is_empty() || table.iter().any(|t| !matches!(t.kind.as_str(), "linear" | "zero")) {
                return Ok(false);
            }
        }
    }
    ensure!(system, "no system on the source slot");
    for name in names {
        for suffix in ["", "-base", "-src", "-cow", "-cow-img", "-user"] {
            if dm::status(&format!("{name}{suffix}"))?.is_some() {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

type Idle<'a> = &'a dyn Fn(Slot, &[String]) -> Result<bool>;

fn prepare(snaps: &Snapshots, images: &Path, current: Slot, boot: (BootSlots, MergeStatus), idle: Idle<'_>) -> Result<Result<AbandonTicket, Abandon>> {
    let state_path = snaps.dir.join(STATE);
    let state = optional(&state_path)?.context("update ended")?;
    let metadata = state_path.symlink_metadata()?;
    let generation = (metadata.dev(), metadata.ino(), metadata.ctime(), metadata.ctime_nsec());
    let status = crate::decode_status(&state)?;
    let allowed = eligibility(&status, current, snaps.source()?, boot);
    if allowed != Abandon::Ready {
        return Ok(Err(allowed));
    }
    if snaps.dir.join(WITHOUT_SLOT_SWITCH).try_exists()? || snaps.needed(current)? {
        return Ok(Err(Abandon::InUse));
    }
    let mut indicators = Vec::new();
    for name in INDICATORS {
        if let Some(bytes) = optional(&snaps.dir.join(name))? {
            indicators.push((name, bytes));
        }
    }
    let directory = snaps.dir.join(SNAPSHOTS);
    ensure!(directory.symlink_metadata()?.is_dir(), "no snapshot inventory");
    let mut names = Vec::new();
    for entry in fs::read_dir(&directory)? {
        let entry = entry?;
        ensure!(entry.file_type()?.is_file(), "unrecognized snapshot entry");
        let name = entry.file_name().into_string().map_err(|_| anyhow!("unreadable snapshot name"))?;
        ensure!(valid_name(&name), "bad snapshot name");
        if !name.ends_with(current.other().suffix()) {
            return Ok(Err(Abandon::InUse));
        }
        names.push(name);
    }
    // In particular, when snapshot-boot is not yet present require positive
    // evidence of *which* slot the unfinished update was targeting.
    if names.is_empty() {
        return Ok(Err(Abandon::Unknown));
    }
    names.sort();
    let mut snapshots = Vec::new();
    let mut expected = Vec::new();
    for name in &names {
        let bytes = optional(&directory.join(name))?.context("snapshot disappeared")?;
        let status = SnapshotStatus::decode(bytes.as_slice())?;
        ensure!(status.name.is_empty() || status.name == *name, "snapshot identity changed");
        if status.part_state()? != PartState::Created {
            return Ok(Err(Abandon::InUse));
        }
        if status.cow_file_size == 0 && status.cow_partition_size == 0 {
            return Ok(Err(Abandon::Unknown));
        }
        if status.cow_file_size != 0 {
            expected.push(format!("{name}-cow-img"));
        }
        snapshots.push((name.clone(), bytes));
    }
    if !idle(current, &names)? {
        return Ok(Err(Abandon::InUse));
    }
    let images = optional(images)?;
    if let Some(data) = &images {
        // A reload is read-only. In particular it must not require that
        // libfiemap already set the header version needed for DISABLED.
        if let Err(e) = skyward_lp::validate_ota_images(data, &expected) {
            let reason = if e.is::<skyward_lp::OtaInventoryMismatch>() { Abandon::ImageMismatch } else { Abandon::ImageInvalid };
            eprintln!("OTA inventory: {reason:?}, file-backed snapshots={}, bytes={}, {e:#}", expected.len(), data.len());
            return Ok(Err(reason));
        }
    } else if !expected.is_empty() {
        return Ok(Err(Abandon::ImageMissing));
    }
    Ok(Ok(AbandonTicket { current, boot, generation, state, snapshots, indicators, images, image_names: expected }))
}

// Boot control reports NONE even while an OTA is being prepared. The
// on-disk state must not be discarded or promoted to "written" on that basis.
fn consistent(state: UpdateState, boot: Option<(BootSlots, MergeStatus)>) -> bool {
    let Some((_, status)) = boot else { return false };
    match state {
        UpdateState::None | UpdateState::Cancelled | UpdateState::MergeCompleted => {
            matches!(status, MergeStatus::None | MergeStatus::Cancelled)
        }
        UpdateState::Initiated => status == MergeStatus::None,
        UpdateState::Unverified => status == MergeStatus::Snapshotted,
        // Existing merges are observed, never restarted nor cancelled by this check.
        _ => true,
    }
}

/// The table is a catalogue, not an update flag. A disabled entry can
/// remain in it for multiple boots. Accept only verified, unmapped entries;
/// a mixed or unknown inventory is not evidence that the slot is free.
fn residual_images(images: &Path, current: Slot, idle: Idle<'_>) -> Result<Abandon> {
    let Some(bytes) = optional(images)? else { return Ok(Abandon::Hidden) };
    let Ok(md) = skyward_lp::ota_inventory(&bytes) else { return Ok(Abandon::ImageInvalid) };
    if md.partitions.is_empty() {
        return Ok(Abandon::Hidden);
    }
    let mut names = Vec::new();
    for p in &md.partitions {
        let Some(base) = p.name.strip_suffix("-cow-img") else { return Ok(Abandon::ImageMismatch) };
        if !base.ends_with(current.other().suffix()) || base.len() <= 2 || !valid_name(base) || names.iter().any(|n| n == base) {
            return Ok(Abandon::ImageMismatch);
        }
        if p.attributes & skyward_lp::ATTR_DISABLED == 0 {
            return Ok(Abandon::NeedsSystem);
        }
        names.push(base.to_owned());
    }
    Ok(if idle(current, &names)? { Abandon::Deferred } else { Abandon::InUse })
}

fn inactive(
    raw: UpdateState, current: Slot, boot: Option<(BootSlots, MergeStatus)>,
    images: &Path, snaps: Option<&Snapshots>, idle: Idle<'_>,
) -> Result<UpdateReview> {
    let abandon = if !consistent(raw, boot) {
        Abandon::BootConflict
    } else if let Some(s) = snaps
        && (s.dir.join(WITHOUT_SLOT_SWITCH).try_exists()? || s.dir.join(SOURCE).try_exists()?)
    {
        Abandon::InUse
    } else {
        let status = residual_images(images, current, idle)?;
        if status == Abandon::Deferred && !boot.is_some_and(|(slots, _)| source_ok(current, slots)) {
            Abandon::UnsafeSlot
        } else {
            status
        }
    };
    let free = matches!(abandon, Abandon::Hidden | Abandon::Deferred);
    Ok(UpdateReview {
        record: Some(raw),
        phase: if free { SnapshotState::None } else { SnapshotState::Unknown },
        standing: if free { Standing::None } else { Standing::Unknown },
        abandon,
        ticket: None,
    })
}

fn inspect(snaps: &Snapshots, current: Slot, offer: bool, boot: Option<(BootSlots, MergeStatus)>, images: &Path, idle: Idle<'_>) -> Result<UpdateReview> {
    let update = snaps.update()?;
    let raw = state_of(&update)?;
    let phase = raw.phase();
    if phase == SnapshotState::None {
        return inactive(raw, current, boot, images, Some(snaps), idle);
    }
    let standing = standing_locked(current, snaps, &update)?;
    let mut view = UpdateReview { record: Some(raw), phase, standing, abandon: Abandon::Hidden, ticket: None };
    if !consistent(raw, boot) {
        view.phase = SnapshotState::Unknown;
        view.standing = Standing::Unknown;
        view.abandon = Abandon::BootConflict;
    } else if matches!(view.standing, Standing::Writing | Standing::Installed(_)) {
        view.abandon = match (offer, boot) {
            (false, _) => Abandon::Unavailable,
            (_, None) => Abandon::Unknown,
            (true, Some(boot)) => match prepare(snaps, images, current, boot, idle)? {
                Ok(ticket) => {
                    view.ticket = Some(ticket);
                    Abandon::Ready
                }
                Err(why) => why,
            },
        };
    } else if view.standing == Standing::Unknown {
        view.abandon = Abandon::Unknown;
    }
    Ok(view)
}

/// One shared, nonblocking acquisition per review. The option only controls
/// ticket creation; omitting it never makes the installation guard weaker.
pub fn review_update(current: Slot, offer: bool, boot: Option<(BootSlots, MergeStatus)>) -> Result<UpdateReview> {
    ensure!(skyward_block::mount::is_mount_point(Path::new(METADATA))?, "metadata not mounted");
    let dir = Path::new(OTA_DIR);
    let view = if dir.try_exists()? {
        let snaps = Snapshots::acquire(dir, false, true)?;
        inspect(&snaps, current, offer, boot, Path::new(IMAGES), &idle)?
    } else {
        inactive(UpdateState::None, current, boot, Path::new(IMAGES), None, &idle)?
    };
    if view.phase == SnapshotState::None || view.ticket.is_some() {
        ensure!(writer_idle()?, "another updater is active");
        ensure!(!live_cow()?, "live snapshot mapping without a matching idle state");
    }
    Ok(view)
}

/// In recovery there is no framework job scheduler to serialize writers.
fn writer_idle() -> Result<bool> {
    for entry in fs::read_dir("/proc")? {
        let entry = entry?;
        if entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()).is_none() {
            continue;
        }
        match fs::read_link(entry.path().join("exe")) {
            Ok(exe) if exe.file_name().is_some_and(|n| n == "update_engine_sideload" || n == "update_engine" || n == "fastbootd") => return Ok(false),
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(true)
}

fn live_cow() -> Result<bool> {
    for device in fs::read_dir("/sys/block")? {
        let device = device?;
        if !device.file_name().as_encoded_bytes().starts_with(b"dm-") {
            continue;
        }
        let name = fs::read_to_string(device.path().join("dm/name"))?;
        let name = name.trim();
        if name.ends_with("-cow") || name.ends_with("-cow-img") || name.ends_with("-cow-user") {
            return Ok(true);
        }
        if (name.ends_with("_a") || name.ends_with("_b"))
            && dm::table_status(name)?.iter().any(|t| matches!(t.kind.as_str(), "snapshot" | "snapshot-merge" | "user"))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

// Use the same ordered update-state write as merging. No partition table
// in super is modified. AOSP recovery marks /data images disabled for the
// system to reclaim; it must not unlink their files or their pinned extents.
#[cfg(any(target_os = "android", test))]
fn commit(
    snaps: &Snapshots,
    ticket: AbandonTicket,
    images: &Path,
    idle: Idle<'_>,
    read_boot: &dyn Fn() -> Result<(BootSlots, MergeStatus)>,
    tell: &dyn Fn(MergeStatus) -> Result<()>,
) -> Result<Abandon> {
    ensure!(snaps.exclusive, "abandon requires an exclusive snapshot lock");
    let current = ticket.current;
    match prepare(snaps, images, current, read_boot()?, idle)? {
        Err(why) => return Ok(why),
        Ok(check) if check != ticket => return Ok(Abandon::Unknown),
        _ => {}
    }

    let names: Vec<_> = ticket.snapshots.iter().map(|(name, _)| name.clone()).collect();
    if let Some(data) = ticket.images {
        let disabled = skyward_lp::disable_ota_images(&data, &ticket.image_names)?;
        if disabled != data {
            write_atomic(images, &disabled)?;
        }
        ensure!(optional(images)?.as_ref() == Some(&disabled), "COW images did not stay disabled");
    }
    // Only the fixed per-update indicators in the locked directory.
    // Snapshot status files stay for Android, as in recovery mode.
    for (name, _) in &ticket.indicators {
        fs::remove_file(snaps.dir.join(name)).with_context(|| format!("retire {name}"))?;
    }
    snaps.set_state(UpdateState::None, FailureCode::Ok, tell)?;
    let (slots, hal) = read_boot()?;
    ensure!(slots == ticket.boot.0 && source_ok(current, slots) && hal == MergeStatus::None, "boot control did not confirm cancellation");
    ensure!(snaps.state()? == UpdateState::None && snaps.source()?.is_none() && idle(current, &names)?, "snapshots still in use");
    Ok(match residual_images(images, current, idle)? {
        Abandon::Deferred => Abandon::Reclaiming,
        Abandon::Hidden => Abandon::Cleared,
        why => why,
    })
}

/// The only mutating API is available in the recovery build. Every refusal
/// or error goes back through the same read-only remount path.
#[cfg(target_os = "android")]
pub fn abandon_update(ticket: AbandonTicket, control: &crate::boot::BootControl<'_>) -> Result<Abandon> {
    let metadata = Path::new(METADATA);
    ensure!(skyward_block::mount::is_mount_point(metadata)?, "metadata not mounted");
    let visible = skyward_block::mount::visible(metadata)?.context("no metadata device")?;
    ensure!(visible.device == devnum(Path::new(BY_NAME).join("metadata"))?, "wrong metadata device");
    let snaps = Snapshots::acquire(Path::new(OTA_DIR), true, true)?;
    let current = ticket.current;
    let read_boot = || {
        ensure!(crate::current_slot()? == Some(current), "current slot changed");
        Ok((control.slots()?, control.merge_status()?))
    };
    ensure!(writer_idle()? && !live_cow()?, "update dependencies changed");
    crate::metadata_writable(true)?;
    let result = commit(&snaps, ticket, Path::new(IMAGES), &idle, &read_boot, &|status| control.set_merge_status(status));
    crate::metadata_writable(false).context("restore read-only metadata after cancellation")?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Fixture {
        dir: PathBuf,
        images: PathBuf,
        slot: Slot,
        boot: Cell<(BootSlots, MergeStatus)>,
    }

    impl Fixture {
        fn new(label: &str, slot: Slot, state: UpdateState) -> Self {
            let dir = std::env::temp_dir().join(format!("skyward-abandon-{label}-{}-{}", slot.letter(), std::process::id()));
            fs::create_dir(&dir).unwrap();
            fs::create_dir(dir.join(SNAPSHOTS)).unwrap();
            let mut valid = [false; 2];
            valid[slot.number() as usize] = true;
            let slots = BootSlots { active: slot, bootable: valid, successful: valid };
            let f = Self { images: dir.join("lp_metadata"), dir, slot, boot: Cell::new((slots, MergeStatus::None)) };
            f.state(state);
            if state == UpdateState::Unverified {
                fs::write(f.dir.join(SOURCE), slot.suffix()).unwrap();
                f.boot.set((slots, MergeStatus::Snapshotted));
            }
            f.partition(PartState::Created, 0);
            f
        }

        fn state(&self, state: UpdateState) {
            let record = UpdateStatus { state: state as i32, ..Default::default() };
            fs::write(self.dir.join(STATE), record.encode_to_vec()).unwrap();
        }

        fn partition(&self, state: PartState, file: u64) {
            let name = format!("system{}", self.slot.other().suffix());
            let status = SnapshotStatus {
                name: name.clone(), state: state as i32, cow_file_size: file, cow_partition_size: 8192,
                device_size: 8192, snapshot_size: 8192, ..Default::default()
            };
            fs::write(self.dir.join(SNAPSHOTS).join(name), status.encode_to_vec()).unwrap();
        }

        fn review(&self) -> UpdateReview {
            let snaps = Snapshots::acquire(&self.dir, false, true).unwrap();
            inspect(&snaps, self.slot, true, Some(self.boot.get()), &self.images, &|_, _| Ok(true)).unwrap()
        }

        fn commit(&self, ticket: AbandonTicket) -> Result<Abandon> {
            let snaps = Snapshots::acquire(&self.dir, true, true)?;
            commit(&snaps, ticket, &self.images, &|_, _| Ok(true), &|| Ok(self.boot.get()), &|status| {
                assert_eq!(snaps.state()?, UpdateState::None, "metadata must be durable before releasing the HAL guard");
                self.boot.set((self.boot.get().0, status));
                Ok(())
            })
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.dir).unwrap();
        }
    }

    #[test]
    fn progress_in_userspace_and_reboot_cleanup_are_neither_ready_nor_idle() {
        let f = Fixture::new("cleanup", Slot::B, UpdateState::MergeNeedsReboot);
        assert_eq!(f.review().standing, Standing::NeedsReboot);
        assert!(f.review().ticket.is_none());
        let updating = UpdateStatus { state: UpdateState::Merging as i32, using_snapuserd: true, ..Default::default() };
        fs::write(f.dir.join(STATE), updating.encode_to_vec()).unwrap();
        assert_eq!(f.review().standing, Standing::UserspaceMerge);
        assert!(f.review().ticket.is_none());
        f.state(UpdateState::MergeFailed);
        assert!(matches!(f.review().standing, Standing::Failed(_)));
        assert!(f.review().ticket.is_none());
    }

    #[test]
    fn cancel_on_original_a_or_b_retains_the_package_and_does_not_switch_slots() {
        for slot in [Slot::A, Slot::B] {
            for state in [UpdateState::Initiated, UpdateState::Unverified] {
                let f = Fixture::new("both", slot, state);
                let keep = f.dir.join("package.zip");
                fs::write(&keep, b"keep me").unwrap();
                let view = f.review();
                assert_eq!(view.abandon, Abandon::Ready);
                assert_eq!(view.standing, if state == UpdateState::Initiated { Standing::Writing } else { Standing::Installed(slot.other()) });
                assert_eq!(f.commit(view.ticket.unwrap()).unwrap(), Abandon::Cleared);
                let after = f.review();
                assert_eq!(after.phase, SnapshotState::None);
                assert_eq!(after.standing, Standing::None);
                assert_eq!(after.abandon, Abandon::Hidden);
                assert!(after.ticket.is_none());
                assert_eq!(f.boot.get().0.active, slot);
                assert_eq!(fs::read(keep).unwrap(), b"keep me");
                assert!(!f.dir.join(SOURCE).exists());
                assert_eq!(fs::read_dir(f.dir.join(SNAPSHOTS)).unwrap().count(), 1);
            }
        }
    }

    #[test]
    fn do_not_cancel_a_living_snapshot_merge_or_same_slot_update() {
        let f = Fixture::new("live", Slot::A, UpdateState::Initiated);
        let ticket = f.review().ticket.unwrap();
        fs::write(f.dir.join(WITHOUT_SLOT_SWITCH), "").unwrap();
        assert_eq!(f.review().abandon, Abandon::InUse);
        assert_eq!(f.commit(ticket).unwrap(), Abandon::InUse);
        fs::remove_file(f.dir.join(WITHOUT_SLOT_SWITCH)).unwrap();
        f.partition(PartState::Merging, 0);
        assert_eq!(f.review().abandon, Abandon::InUse);
        f.partition(PartState::Created, 0);
        let first = f.review().ticket.unwrap();
        f.state(UpdateState::Merging);
        assert_ne!(f.commit(first).unwrap(), Abandon::Cleared);
        assert_eq!(read_status(&f.dir).unwrap().state(), UpdateState::Merging);
        for state in [UpdateState::MergeFailed, UpdateState::MergeNeedsReboot, UpdateState::MergeCompleted, UpdateState::Cancelled] {
            f.state(state);
            assert!(f.review().ticket.is_none());
        }
    }

    #[test]
    fn an_unverified_update_requires_an_explicit_source_and_an_inactive_target() {
        let f = Fixture::new("source", Slot::B, UpdateState::Unverified);
        let old = f.review().ticket.unwrap();
        fs::remove_file(f.dir.join(SOURCE)).unwrap();
        assert_eq!(f.review().standing, Standing::Unknown);
        assert_ne!(f.commit(old).unwrap(), Abandon::Cleared);
        fs::write(f.dir.join(SOURCE), "_a").unwrap();
        assert_eq!(f.review().standing, Standing::Waiting);
        assert!(f.review().ticket.is_none());
        fs::write(f.dir.join(SOURCE), "_b").unwrap();
        let (mut slots, status) = f.boot.get();
        slots.active = Slot::A;
        f.boot.set((slots, status));
        assert_eq!(f.review().abandon, Abandon::UnsafeSlot);
        slots.active = Slot::B;
        slots.successful[1] = false;
        f.boot.set((slots, status));
        assert_eq!(f.review().abandon, Abandon::UnsafeSlot);
        assert!(f.dir.join(SOURCE).exists());
    }

    #[test]
    fn a_new_ota_or_a_busy_mapper_invalidates_a_confirmed_swipe() {
        let f = Fixture::new("rechecked", Slot::B, UpdateState::Initiated);
        let ticket = f.review().ticket.unwrap();
        fs::write(f.dir.join("old-partition-metadata"), b"changed").unwrap();
        assert_eq!(f.commit(ticket).unwrap(), Abandon::Unknown);
        let ticket = f.review().ticket.unwrap();
        let snaps = Snapshots::acquire(&f.dir, true, true).unwrap();
        assert!(Snapshots::acquire(&f.dir, false, true).is_err());
        let outcome = commit(&snaps, ticket, &f.images, &|_, _| Ok(false), &|| Ok(f.boot.get()), &|_| panic!("must not release HAL")).unwrap();
        assert_eq!(outcome, Abandon::InUse);
        assert_eq!(snaps.state().unwrap(), UpdateState::Initiated);
        assert!(f.dir.join("old-partition-metadata").exists());
    }

    #[test]
    fn data_backed_cow_is_disabled_without_unlinking_and_waits_for_system_cleanup() {
        // Build a standalone libfiemap-style table from the existing LP
        // fixture. All writes go to this disposable regular file.
        let f = Fixture::new("deferred", Slot::A, UpdateState::Initiated);
        f.partition(PartState::Created, 4096);
        let file = f.dir.join("table-fixture");
        fs::write(&file, include_bytes!("../../../skyward-lp/tests/ishtar-super-metadata.bin")).unwrap();
        let mut md = skyward_lp::read(&file, 0).unwrap();
        // libfiemap starts at 10.0, before there are any disabled images.
        md.minor_version = 0;
        md.header_flags = 0;
        md.block_devices[0].size = 4 << 20;
        md.block_devices[0].partition_name = "userdata".into();
        md.partitions = vec![Partition {
            name: "system_b-cow-img".into(), attributes: 0, group: 0,
            extents: vec![skyward_lp::Extent::Linear { sectors: 8, device: 0, sector: 2048 }],
        }];
        OpenOptions::new().write(true).open(&file).unwrap().set_len(4 << 20).unwrap();
        skyward_lp::write(&file, &md, &[0]).unwrap();
        let bytes = fs::read(file).unwrap();
        let image = [&bytes[4096..8192], &bytes[12288..12288 + 65536]].concat();
        fs::write(&f.images, image).unwrap();
        let marker = f.dir.join("data-payload");
        fs::write(&marker, b"system owns this").unwrap();
        f.partition(PartState::Created, 0);
        assert_eq!(f.review().abandon, Abandon::ImageMismatch);
        assert!(f.review().ticket.is_none());
        f.partition(PartState::Created, 4096);
        for _ in 0..27 {
            let check = f.review();
            assert_eq!((check.standing, check.abandon), (Standing::Writing, Abandon::Ready));
            assert_eq!(skyward_lp::read_image(&f.images).unwrap().minor_version, 0, "checking does not upgrade the table");
        }
        f.state(UpdateState::None);
        assert_eq!(f.review().abandon, Abandon::NeedsSystem, "enabled records cannot be reclaimed implicitly");
        assert_eq!(f.review().phase, SnapshotState::Unknown);
        f.state(UpdateState::Initiated);
        let ticket = f.review().ticket.unwrap();
        assert_eq!(f.commit(ticket).unwrap(), Abandon::Reclaiming);
        assert_eq!(skyward_lp::read_image(&f.images).unwrap().minor_version, 1);
        assert_eq!(skyward_lp::read_image(&f.images).unwrap().partitions[0].attributes, skyward_lp::ATTR_DISABLED);
        assert_eq!(fs::read(marker).unwrap(), b"system owns this");
        let view = f.review();
        assert_eq!(view.abandon, Abandon::Deferred);
        let lock = Snapshots::acquire(&f.dir, false, true).unwrap();
        let reread = |idle: bool| inspect(&lock, f.slot, false, Some(f.boot.get()), &f.images, &|_, _| Ok(idle)).unwrap();
        assert_eq!(reread(true).phase, SnapshotState::None, "even a fresh session can install");
        assert_eq!(reread(false).phase, SnapshotState::Unknown, "a live mapping is not a disabled file");
        fs::write(f.dir.join(WITHOUT_SLOT_SWITCH), "").unwrap();
        assert_eq!(reread(true).abandon, Abandon::InUse);
        fs::remove_file(f.dir.join(WITHOUT_SLOT_SWITCH)).unwrap();
        drop(lock);
        assert_eq!(view.standing, Standing::None, "residual images are not an active update");
        assert_eq!(view.phase, SnapshotState::None);
        // Simulate the system having reclaimed the disabled backing image.
        fs::remove_file(&f.images).unwrap();
        assert_eq!(f.review().phase, SnapshotState::None);
        assert_eq!(f.review().abandon, Abandon::Hidden);
    }

    #[test]
    fn missing_or_invalid_image_inventory_never_releases_the_install_gate() {
        let f = Fixture::new("cow", Slot::A, UpdateState::Initiated);
        f.partition(PartState::Created, 4096);
        assert_eq!(f.review().abandon, Abandon::ImageMissing);
        fs::write(&f.images, b"corrupt").unwrap();
        assert_eq!(f.review().abandon, Abandon::ImageInvalid);
        assert!(f.review().ticket.is_none());
        assert_eq!(fs::read(&f.images).unwrap(), b"corrupt");
        assert_eq!(f.review().phase, SnapshotState::Snapshotted);
    }

    #[test]
    fn rechecking_none_or_cancelled_does_not_override_an_unreadable_or_conflicting_hal() {
        let f = Fixture::new("conflict", Slot::A, UpdateState::Initiated);
        let snaps = Snapshots::acquire(&f.dir, false, true).unwrap();
        for raw in [UpdateState::None, UpdateState::Cancelled, UpdateState::MergeCompleted] {
            f.state(raw);
            let check = |boot| inspect(&snaps, f.slot, true, boot, &f.images, &|_, _| Ok(true)).unwrap();
            assert_eq!(check(None).phase, SnapshotState::Unknown);
            for hal in [MergeStatus::Unknown, MergeStatus::Merging, MergeStatus::Snapshotted] {
                let view = check(Some((f.boot.get().0, hal)));
                assert_eq!(view.phase, SnapshotState::Unknown);
                assert_eq!(view.abandon, Abandon::BootConflict);
                assert!(view.ticket.is_none());
            }
            assert_eq!(check(Some(f.boot.get())).phase, SnapshotState::None);
        }
        f.state(UpdateState::Unverified);
        fs::write(f.dir.join(SOURCE), "_b").unwrap();
        assert_eq!(f.review().standing, Standing::Unknown, "HAL does not corroborate the snapshot");
    }

    #[test]
    fn a_read_only_check_gets_no_ticket_and_a_bootable_target_is_not_discarded() {
        let f = Fixture::new("opt", Slot::A, UpdateState::Initiated);
        let snaps = Snapshots::acquire(&f.dir, false, true).unwrap();
        let disabled = inspect(&snaps, f.slot, false, Some(f.boot.get()), &f.images, &|_, _| panic!()).unwrap();
        assert_eq!(disabled.abandon, Abandon::Unavailable);
        assert!(disabled.ticket.is_none());
        let (mut slots, hal) = f.boot.get();
        slots.bootable[1] = true;
        f.boot.set((slots, hal));
        assert_eq!(f.review().abandon, Abandon::UnsafeSlot);
        assert!(f.review().ticket.is_none());
    }

    #[test]
    fn a_failed_hal_ack_is_not_a_success_even_if_the_disk_says_none() {
        let f = Fixture::new("hal", Slot::B, UpdateState::Unverified);
        let ticket = f.review().ticket.unwrap();
        {
            let snaps = Snapshots::acquire(&f.dir, true, true).unwrap();
            assert!(commit(&snaps, ticket, &f.images, &|_, _| Ok(true), &|| Ok(f.boot.get()), &|_| bail!("HAL unavailable")).is_err());
        }
        let view = f.review();
        assert_eq!(view.abandon, Abandon::BootConflict);
        assert_eq!(view.phase, SnapshotState::Unknown);
        assert!(view.ticket.is_none());
    }
}
