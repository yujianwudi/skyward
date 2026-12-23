//! Recovery/UI adapter. Reading or refreshing never mounts anything writable.
//! Only an explicit, single-use confirmation can start a cancellation.
use super::*;
use skyward_binder::driver::Binder;
use skyward_sys::worker::Worker;
use skyward_vab::{Abandon, AbandonTicket, SnapshotState, UpdateReview, boot::BootControl};

#[derive(Default)]
pub(super) struct Abandonment {
    ticket: Option<AbandonTicket>,
    pub(super) job: Option<Worker<Result<Abandon>>>,
    // An in-place installer may already have damaged the source. Never
    // describe that as an ordinary interrupted inactive-slot update.
    pub(super) overwritten: bool,
}

fn system_idle() -> Result<bool> {
    let state = skyward_systems::install::state()?;
    Ok(state.occupied.is_none() && state.switching.is_none())
}

fn execute(ticket: AbandonTicket) -> Result<Abandon> {
    let (binder, hardware) = (Binder::open()?, Binder::hardware()?);
    let control = BootControl::open(&binder, &hardware)?;
    ensure!(mount::is_mount_point(Path::new("/metadata"))?, "metadata not mounted");
    if !system_idle()? {
        return Ok(Abandon::InUse);
    }
    skyward_vab::abandon_update(ticket, &control)
}

impl Pages<'_> {
    fn occupied(&self) -> bool {
        self.merger.is_some() || self.installer.is_some() || self.eraser.is_some() || self.backuper.is_some()
            || self.part_worker.is_some() || self.skyward_updater.is_some() || self.worker.is_some()
            || self.systems_worker.as_ref().is_some_and(systems::Worker::busy)
            || self.fastboot || self.sideloading || self.leave_at.is_some() || self.pending.is_some()
            || self.switch_asked || self.switched || self.rescue_leaves.is_some()
    }

    /// Invalidate the old permission before looking at the new state. An
    /// error here must not drop the entire recovery UI or reuse old success.
    pub(super) fn read_update(&mut self, completed: Option<Abandon>) {
        if self.abandonment.job.is_some() {
            return;
        }
        let previous = self.abandonment.ticket.take();
        let Some(current) = self.info.slot else {
            if completed.is_some() {
                self.app.abandon_finished(Abandon::Unknown);
            }
            return;
        };
        let slots = skyward_vab::boot::observation();
        self.app.set_boot_slots(slots.as_ref().map(|(slots, _)| *slots).map_err(|e| format!("{e:#}")));
        let boot = slots.ok().and_then(|(s, merge)| merge.map(|m| (s, m)));
        let request_ticket = matches!(self.app.screen(), Screen::Update | Screen::AbandonUpdate)
            || self.app.screen() == Screen::Installing && self.app.state.install_conflict();
        let checked = skyward_vab::review_update(current, request_ticket, boot);
        let mut view = checked.unwrap_or_else(|e| {
            eprintln!("OTA status not confirmed: {e:#}");
            UpdateReview { record: None, standing: Standing::Unknown, phase: SnapshotState::Unknown, abandon: Abandon::Unknown, ticket: None }
        });
        // Never replace a ticket under an in-progress swipe, even when
        // both updates have the same coarse phase and target slot.
        if view.ticket.is_some() {
            if self.app.confirming_abandon() && previous.is_some() && previous != view.ticket {
                view.abandon = Abandon::Unknown;
            } else if self.abandonment.overwritten {
                view.abandon = Abandon::UnsafeSlot;
            } else if self.occupied() || !system_idle().unwrap_or(false) {
                view.abandon = Abandon::Unknown;
            }
        }
        if request_ticket || completed.is_some() {
            // No raw image contents, file names, user identifiers or build fingerprint.
            let _ = skyward_sys::kmsg(&format!(
                "OTA review current={current:?} next={:?} record={:?} hal={:?} phase={:?} result={:?} request={completed:?}",
                boot.map(|(s, _)| s.active), view.record, boot.map(|(_, h)| h), view.phase, view.abandon
            ));
        }
        // An older background reading must not reintroduce a completed OTA.
        self.read_at = Instant::now();
        self.info.snapshot = view.phase;
        self.app.set_update(view.standing);
        if let Some(outcome) = completed {
            let verified = view.phase == SnapshotState::None
                && self.app.state.update == Standing::None
                && matches!(view.abandon, Abandon::Hidden | Abandon::Deferred)
                && boot.is_some_and(|(s, m)| s.active == current && s.bootable[current.number() as usize]
                    && s.successful[current.number() as usize] && m == skyward_vab::MergeStatus::None);
            let shown = match outcome {
                Abandon::Cleared | Abandon::Reclaiming if !verified => Abandon::Failed,
                Abandon::Cleared | Abandon::Reclaiming if view.abandon == Abandon::Deferred => Abandon::Reclaiming,
                Abandon::Cleared | Abandon::Reclaiming => Abandon::Cleared,
                other => other,
            };
            self.app.abandon_finished(shown);
        } else {
            if view.abandon == Abandon::Ready && self.app.confirming_abandon() {
                self.abandonment.ticket = view.ticket;
            }
            // Within this session we know this cancellation actually completed.
            // Do not infer cancellation from an orphaned table on a later boot.
            let reported = match (self.app.state.abandon, view.abandon) {
                (Abandon::Reclaiming, Abandon::Deferred) => Abandon::Reclaiming,
                _ => view.abandon,
            };
            self.app.set_abandon(reported);
        }
        self.app.refresh();
    }

    pub(super) fn begin_abandon(&mut self) {
        if self.abandonment.job.is_some() || !self.app.state.abandoning {
            return;
        }
        let ticket = self.abandonment.ticket.take();
        if self.occupied() || self.abandonment.overwritten {
            self.read_update(Some(Abandon::InUse));
            return;
        }
        let Some(ticket) = ticket else {
            self.read_update(Some(Abandon::Unknown));
            return;
        };
        match Worker::start("abandon OTA", move |tell| {
            tell.tell(execute(ticket));
        }) {
            Ok(job) => self.abandonment.job = Some(job),
            Err(e) => {
                eprintln!("could not start OTA cancellation: {e:#}");
                self.read_update(Some(Abandon::Failed));
            }
        }
    }

    pub(super) fn abandon_told(&mut self, now: u64) -> Result<()> {
        let Some(job) = &self.abandonment.job else { return Ok(()) };
        let Some(result) = job.events().into_iter().next() else { return Ok(()) };
        self.abandonment.job = None;
        let outcome = result.unwrap_or_else(|e| {
            eprintln!("OTA cancellation not confirmed: {e:#}");
            Abandon::Failed
        });
        eprintln!("OTA cancellation: {outcome:?}");
        self.read_update(Some(outcome));
        // Re-open only on the originating installer, after the second
        // read has attested the outcome. No Install/Flash command here.
        if self.info.snapshot == SnapshotState::None
            && let Some(effect) = self.app.resume_after_abandon()
        {
            self.carry_out(vec![effect], now)?;
        }
        Ok(())
    }
}
