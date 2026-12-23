//! The update page: asking the phone maker's server for the newest system
//! and downloading its full package.

use super::*;

/// How far asking the update server for the newest system has come.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Check {
    #[default]
    Idle,
    Asking,
    Failed(Unanswered),
    /// The newest system the server knows; none when it knows of none for
    /// the installed one.
    Answered(Option<Release>),
}

/// What internal storage holds of the newest system's full package.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Have {
    #[default]
    Nothing,
    /// Part of it, this many bytes, from a download stopped before its end.
    Part(u64),
    /// All of it, checked, this many bytes.
    Whole(u64),
}

/// Downloading the newest system's full package, as the update page shows
/// it: how far it has come, how fast, and how it ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadJob {
    /// None until the download has begun.
    pub progress: Option<Progress>,
    /// Bytes a second.
    pub rate: u64,
    /// The network joined does not reach the internet, or none is joined:
    /// the download waits for one that does, and goes on by itself then.
    pub waiting: bool,
    pub outcome: Option<DownloadEnd>,
    /// Stopping was asked for and is under way.
    pub stopping: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadEnd {
    Downloaded,
    Stopped,
    Failed(Failure),
}

/// Where the full packages downloaded go, from the top of internal
/// storage: the folder the stock updater keeps them in.
pub const DOWNLOADS: &str = "downloaded_rom";

impl State {
    /// A download can still be paused on this page. It never authorizes
    /// changing snapshots, nor does the presence of a complete zip.
    pub(crate) fn update_busy(&self) -> bool {
        self.abandoning
            || self.downloading()
            || self.check == Check::Asking
            || self.updating_skyward()
            || self.systems_work.is_some()
            || self.backup_job.as_ref().is_some_and(|job| job.outcome.is_none())
            || self.part_work.as_ref().is_some_and(|job| job.outcome.is_none())
            || !(matches!(self.install, Install::Idle) || self.install_conflict())
    }

    /// This installer has *ended*. Keep its selection and failure on the
    /// installation page, without treating a running installer as idle.
    pub fn install_conflict(&self) -> bool {
        if matches!(self.source, Source::Asked { .. } | Source::Rescue) {
            return false;
        }
        match &self.install {
            Install::Finished { outcome: Outcome::Refused(Refusal::Pending(_)), .. } => true,
            Install::Finished { outcome: Outcome::Failed(failure), damage: None } => {
                self.update_failed || matches!(failure, skyward_install::Failure::Engine(_))
            }
            _ => false,
        }
    }

    pub(crate) fn can_recheck_file(&self) -> bool {
        self.install_conflict() && self.can_start_update() && self.retry_available()
            && self.retry_package.is_some() && self.retry_stamp.is_some()
    }

    pub(crate) fn can_abandon(&self) -> bool {
        self.abandon == Abandon::Ready
            && matches!(self.update, Standing::Writing | Standing::Installed(_))
            && !self.update_busy()
            && (!self.install_conflict() || self.source == Source::Computer
                || self.retry_package.is_some() && self.retry_available())
    }

    /// A coarse reading alone cannot authorize a write. Likewise, the
    /// disappearance of the record is not proof that cleanup succeeded.
    pub(crate) fn update_outstanding(&self, snapshot: SnapshotState) -> bool {
        !self.review_clear() || snapshot != SnapshotState::None
    }

    fn review_clear(&self) -> bool {
        matches!(self.update, Standing::None | Standing::Merged)
            && matches!(self.abandon, Abandon::Hidden | Abandon::Cleared | Abandon::Deferred | Abandon::Reclaiming)
    }

    pub(crate) fn can_merge(&self) -> bool {
        self.update == Standing::Waiting && self.abandon == Abandon::Hidden && !self.update_busy()
    }

    pub(crate) fn retry_available(&self) -> bool {
        match self.source {
            Source::File(place) => self.place_open(place),
            Source::Opened { drive: true } => self.place_open(Place::UsbDrive),
            Source::Opened { drive: false } => true,
            _ => false,
        }
    }

    pub(crate) fn can_start_update(&self) -> bool {
        self.review_clear() && !self.update_busy()
    }

    pub(crate) fn abandon_note(&self) -> Option<&'static str> {
        use texts::update::abandon as said;
        let text = match self.abandon {
            Abandon::Hidden => return None,
            Abandon::Ready if self.can_abandon() || self.update_busy() => return None,
            Abandon::Ready | Abandon::Unknown => said::UNKNOWN,
            Abandon::Unavailable => said::UNAVAILABLE,
            Abandon::InUse => said::IN_USE,
            Abandon::UnsafeSlot => said::UNSAFE_SLOT,
            Abandon::NeedsSystem => said::NEEDS_SYSTEM,
            Abandon::Reclaiming => said::RECLAIMED_LATER,
            Abandon::Deferred => said::DEFERRED,
            Abandon::ImageMissing => said::IMAGE_MISSING,
            Abandon::ImageMismatch => said::IMAGE_MISMATCH,
            Abandon::ImageInvalid => said::IMAGE_INVALID,
            Abandon::BootConflict => said::BOOT_CONFLICT,
            Abandon::Failed => said::FAILED,
            Abandon::Cleared => said::CLEARED,
        };
        Some(self.lang.pick(text))
    }
}

impl App {
    /// Only the explicit local button reports a toast. Background reads,
    /// page opens and network checks must not masquerade as manual checks.
    pub fn update_rechecked(&mut self, before: (&Standing, Abandon), now: u64) {
        use texts::update::abandon as said;
        if self.state.abandoning || !(self.screen() == Screen::Update
            || self.screen() == Screen::Installing && self.state.install_conflict()) {
            return;
        }
        let message = if matches!(self.state.abandon, Abandon::Unknown | Abandon::ImageInvalid | Abandon::ImageMissing
            | Abandon::ImageMismatch | Abandon::BootConflict | Abandon::Failed) {
            said::CHECK_FAILED
        } else if before == (&self.state.update, self.state.abandon) {
            said::UNCHANGED
        } else {
            said::CHECKED
        };
        self.say(self.state.lang.pick(message), now);
    }

    /// A late local check cannot complete a submitted request or grant
    /// another swipe while the runtime is still checking its outcome.
    pub fn set_abandon(&mut self, status: Abandon) {
        if self.state.abandoning {
            return;
        }
        self.state.abandon = match status {
            Abandon::Cleared | Abandon::Deferred | Abandon::Reclaiming if self.state.update != Standing::None => Abandon::Unknown,
            _ => status,
        };
        if self.confirming_abandon() && !self.state.can_abandon() {
            self.close_abandon();
        }
        self.refresh();
    }

    /// The runtime has finished the request and reported the latest standing.
    /// Only this callback releases the interlock; it never starts an install.
    pub fn abandon_finished(&mut self, status: Abandon) {
        if self.state.abandoning {
            self.state.abandoning = false;
            self.set_abandon(status);
        }
    }

    pub fn confirming_abandon(&self) -> bool {
        self.screen() == Screen::AbandonUpdate
            || self.screen() == Screen::Installing && self.state.install_conflict() && self.state.inline_abandon
    }

    /// A different update or a failed recheck invalidates even a swipe
    /// already in progress. Show the new reading on the update page.
    pub(super) fn close_abandon(&mut self) {
        self.drop_button();
        self.drag = Drag::Idle;
        self.finger = None;
        self.state.confirm = 0.0;
        if self.state.inline_abandon {
            self.state.inline_abandon = false;
            self.refresh();
        } else {
            self.back(0);
        }
    }

    /// Only the completion of a verified in-place cancellation may resume
    /// the preflight automatically. A passive refresh never calls this.
    pub fn resume_after_abandon(&mut self) -> Option<Effect> {
        if !matches!(self.state.abandon, Abandon::Cleared | Abandon::Reclaiming) {
            return None;
        }
        self.recheck_file()
    }

    /// Reuse the current page. The old installer has exited, and this
    /// effect can only open the original file, never authorize a write.
    pub(super) fn recheck_file(&mut self) -> Option<Effect> {
        if self.screen() != Screen::Installing || !self.state.can_recheck_file() {
            return None;
        }
        let place = match self.state.source {
            Source::File(p) => Some(p),
            Source::Opened { .. } => None,
            _ => return None,
        };
        let (path, size) = self.state.retry_package.clone()?;
        let stamp = self.state.retry_stamp.take()?;
        self.state.install = Install::Checking { size, stage: None };
        self.state.update_failed = false;
        self.state.reflash = None;
        self.state.script_output.clear();
        self.state.install_details = false;
        self.state.reboot_once = false;
        self.state.confirm = 0.0;
        *self.top_mut() = (Screen::Installing, 0.0, Focus::Unset);
        self.settle_page();
        self.refresh();
        Some(Effect::RecheckFile { place, path, stamp })
    }

    /// Replace the finished installer rather than stacking a second one
    /// above it. An online package already has its update page underneath.
    pub(super) fn review_update(&mut self) -> Vec<Effect> {
        if self.state.install_conflict() || self.state.source == Source::Rescue
            || !matches!(self.state.install, Install::Finished { outcome: Outcome::Refused(Refusal::Pending(_)) | Outcome::Failed(_), .. })
        {
            return Vec::new();
        }
        self.state.install = Install::Idle;
        self.state.retry_package = None;
        self.state.retry_stamp = None;
        self.leave(false);
        self.stack.pop();
        if self.stack.last().is_some_and(|s| s.0 == Screen::Update) {
            *self.top_mut() = (Screen::Update, 0.0, Focus::Unset);
            self.settle_page();
            self.refresh();
        } else {
            self.push(Screen::Update);
        }
        vec![Effect::ReadUpdate]
    }

    /// What the update server answered, and what internal storage holds of
    /// the full package of the newest system it told of.
    pub fn update_checked(&mut self, answer: Result<Option<Release>, Unanswered>, have: Have) {
        self.state.check = match answer {
            Ok(newest) => Check::Answered(newest),
            Err(why) => Check::Failed(why),
        };
        self.state.have = have;
        if matches!(self.screen(), Screen::Advanced | Screen::Update) {
            self.refresh();
        }
    }

    /// How far downloading the full package has come, and how fast it goes,
    /// in bytes a second.
    pub fn download_progress(&mut self, progress: Progress, rate: u64) {
        let job = self.state.download.as_mut().expect("only a download under way moves on");
        job.progress = Some(progress);
        job.rate = rate;
        job.waiting = false;
        if self.screen() == Screen::Update {
            self.refresh();
        }
    }

    /// Whether the download waits for a network that reaches the internet,
    /// which the update page says, and the advanced page beside its entry.
    pub fn download_waiting(&mut self, waiting: bool) {
        let job = self.state.download.as_mut().expect("only a download under way waits");
        if job.waiting != waiting {
            job.waiting = waiting;
            if matches!(self.screen(), Screen::Advanced | Screen::Update) {
                self.refresh();
            }
        }
    }

    /// Downloading the full package has ended, leaving `have` of it: the
    /// update page says how, lit for the user to read.
    pub fn download_ended(&mut self, end: DownloadEnd, have: Have, now: u64) {
        let job = self.state.download.as_mut().expect("only a download under way ends");
        job.stopping = false;
        job.outcome = Some(end);
        self.state.have = have;
        self.wake(now);
        self.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::*;

    fn newest() -> Release {
        Release {
            version: "OS3.0.310.0.WMACNXM".into(),
            name: "ishtar-ota_full-OS3.0.310.0.WMACNXM-user-16.0-0123456789.zip".into(),
            urls: vec!["https://ultimateota.d.miui.com/OS3.0.310.0.WMACNXM/ishtar-ota_full.zip".into()],
            md5: "0123456789abcdef0123456789abcdef".into(),
            size: "7.1G".into(),
            length: Some(7_572_375_802),
        }
    }

    const REVIEW: Action = Action::Open(Screen::AbandonUpdate);
    const ABANDON: Action = Action::Confirm(Confirm::AbandonUpdate);

    fn offered(app: &mut App, f: &Fonts, i: &DeviceInfo, action: Action) -> bool {
        app.frame(f, i).hits.iter().any(|h| h.action == action)
    }

    #[test]
    fn abandoning_checks_again_needs_one_swipe_and_never_starts_the_downloaded_package() {
        let (f, mut i) = (fonts(), DeviceInfo { snapshot: SnapshotState::Snapshotted, ..info() });
        let mut app = App::new(Screen::Update, W, H, PPD);
        app.state.update_server = true;
        app.update_checked(Ok(Some(newest())), Have::Whole(4096));
        app.set_update(Standing::Writing);
        app.set_abandon(Abandon::Ready);
        assert!(!offered(&mut app, &f, &i, Action::InstallDownloaded));
        assert!(app.act(Action::InstallDownloaded, 0).is_empty());
        assert_eq!(tap(&mut app, &f, &i, REVIEW), [Effect::ReadUpdate]);
        assert!(!offered(&mut app, &f, &i, ABANDON), "the previous grant does not carry over");
        app.set_abandon(Abandon::Ready);
        assert!(tap(&mut app, &f, &i, Action::Back).is_empty());
        assert_eq!(app.screen(), Screen::Update);
        assert_eq!(tap(&mut app, &f, &i, REVIEW), [Effect::ReadUpdate]);
        app.set_abandon(Abandon::Ready);
        assert_eq!(swipe(&mut app, &f, &i, Confirm::AbandonUpdate), [Effect::AbandonUpdate]);
        assert_eq!(app.screen(), Screen::Update);
        assert!(app.frame(&f, &i).hits.is_empty(), "the request is in flight");
        assert!(app.confirmed(Confirm::AbandonUpdate, 0).is_empty());
        assert!(app.act(Action::RefreshUpdate, 0).is_empty());
        assert!(app.act(Action::InstallDownloaded, 0).is_empty());
        i.snapshot = SnapshotState::None;
        app.set_update(Standing::None);
        app.abandon_finished(Abandon::Cleared);
        assert_eq!((app.state.have, &app.state.install), (Have::Whole(4096), &Install::Idle));
        assert!(!offered(&mut app, &f, &i, REVIEW));
        assert_eq!(tap(&mut app, &f, &i, Action::InstallDownloaded), [Effect::InstallFile(Place::Storage, format!("{DOWNLOADS}/{}", newest().name))]);
    }

    #[test]
    fn only_abandon_finished_unlocks_navigation_and_rejects_late_inputs_until_then() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Advanced, W, H, PPD);
        app.set_update(Standing::Writing);
        app.set_abandon(Abandon::Ready);
        tap(&mut app, &f, &i, Action::Open(Screen::Update));
        tap(&mut app, &f, &i, REVIEW);
        app.set_abandon(Abandon::Ready);
        assert_eq!(swipe(&mut app, &f, &i, Confirm::AbandonUpdate), [Effect::AbandonUpdate]);
        assert!(!app.frame(&f, &i).back && !app.can_edge_back());
        assert!(press(&mut app, Key::Back, 100).is_empty());
        assert!(app.back(100).is_empty());
        for action in [Action::Open(Screen::Install), Action::Dismiss, Action::Skip, Action::RebootTo(Target::System), REVIEW] {
            assert!(app.act(action, 100).is_empty());
            assert_eq!(app.screen(), Screen::Update);
        }
        app.set_abandon(Abandon::Ready);
        assert!(app.confirmed(Confirm::AbandonUpdate, 100).is_empty());
        assert!(app.confirmed(Confirm::Reboot, 100).is_empty());
        app.set_update(Standing::None);
        app.set_abandon(Abandon::Hidden);
        assert!(app.state.abandoning && !app.state.can_start_update());
        app.abandon_finished(Abandon::Cleared);
        app.abandon_finished(Abandon::Failed);
        assert_eq!(app.state.abandon, Abandon::Cleared, "a duplicate completion is ignored");
        assert!(app.state.can_start_update());
        press(&mut app, Key::Back, 200);
        assert_eq!(app.screen(), Screen::Advanced);
    }

    #[test]
    fn a_tablet_cannot_switch_panes_away_from_an_abandonment() {
        let mut app = App::new(Screen::Home, 2800, 1980, 2.25);
        assert!(app.split_active());
        app.open_from_sidebar(Screen::Update, 0);
        app.set_update(Standing::Writing);
        app.set_abandon(Abandon::Ready);
        assert_eq!(app.act(REVIEW, 0), [Effect::ReadUpdate]);
        app.set_abandon(Abandon::Ready);
        assert_eq!(app.confirmed(Confirm::AbandonUpdate, 0), [Effect::AbandonUpdate]);
        assert!(app.open_from_sidebar(Screen::Install, 100).is_empty());
        assert_eq!(app.screen(), Screen::Update);
        app.abandon_finished(Abandon::Failed);
        app.open_from_sidebar(Screen::Install, 200);
        assert_eq!(app.screen(), Screen::Install);
    }

    #[test]
    fn a_manual_recheck_reports_unchanged_changed_and_unreadable_without_network_or_cancellation() {
        use texts::update::abandon as said;
        let (f, i) = (fonts(), DeviceInfo { snapshot: SnapshotState::Snapshotted, ..info() });
        let mut app = App::new(Screen::Update, W, H, PPD);
        app.set_update(Standing::Writing);
        app.set_abandon(Abandon::Ready);
        for (status, message) in [(Abandon::Ready, said::UNCHANGED), (Abandon::ImageMismatch, said::CHECK_FAILED),
                                  (Abandon::ImageMissing, said::CHECK_FAILED), (Abandon::ImageInvalid, said::CHECK_FAILED),
                                  (Abandon::BootConflict, said::CHECK_FAILED), (Abandon::Ready, said::CHECKED)] {
            let before = app.state.abandon;
            assert_eq!(app.act(Action::RefreshUpdate, 0), [Effect::RefreshUpdate]);
            assert_eq!(app.state.abandon, before);
            app.set_abandon(status);
            app.update_rechecked((&Standing::Writing, before), 700);
            assert_eq!(app.toast.as_ref().unwrap().0, app.state.lang.pick(message));
            assert_eq!(offered(&mut app, &f, &i, REVIEW), status == Abandon::Ready);
            assert!(!app.state.abandoning);
        }
    }

    #[test]
    fn an_unverified_result_does_not_unlock_the_package_or_leave_a_stale_home_notice() {
        let (f, mut i) = (fonts(), DeviceInfo { snapshot: SnapshotState::Snapshotted, ..info() });
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.state.update_server = true;
        app.update_checked(Ok(Some(newest())), Have::Whole(4096));
        app.set_update(Standing::Unknown);
        app.set_abandon(Abandon::Unknown);
        assert_eq!(tap(&mut app, &f, &i, Action::Open(Screen::Update)), [Effect::ReadUpdate]);
        assert!(!offered(&mut app, &f, &i, REVIEW));
        assert!(!offered(&mut app, &f, &i, Action::InstallDownloaded));
        app.set_update(Standing::Installed(Slot::A));
        app.set_abandon(Abandon::Ready);
        tap(&mut app, &f, &i, REVIEW);
        app.set_abandon(Abandon::Ready);
        assert_eq!(swipe(&mut app, &f, &i, Confirm::AbandonUpdate), [Effect::AbandonUpdate]);
        app.abandon_finished(Abandon::Failed);
        assert!(!offered(&mut app, &f, &i, REVIEW));
        assert!(!offered(&mut app, &f, &i, Action::InstallDownloaded));
        assert_eq!(tap(&mut app, &f, &i, Action::RefreshUpdate), [Effect::RefreshUpdate]);
        i.snapshot = SnapshotState::None;
        app.set_update(Standing::None);
        app.set_abandon(Abandon::NeedsSystem);
        assert!(!offered(&mut app, &f, &i, Action::InstallDownloaded));
        app.set_abandon(Abandon::Hidden);
        assert!(offered(&mut app, &f, &i, Action::InstallDownloaded));
        app.key(Key::Back, 0);
        assert_eq!(app.screen(), Screen::Home);
        assert!(!offered(&mut app, &f, &i, Action::Open(Screen::Update)));
    }

    #[test]
    fn a_denial_or_an_unrelated_stage_never_authorizes_abandonment() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Update, W, H, PPD);
        app.state.update_server = true;
        app.state.wlan = Some(connected("Skyward"));
        app.set_update(Standing::Writing);
        for status in [Abandon::Hidden, Abandon::Unavailable, Abandon::InUse, Abandon::UnsafeSlot, Abandon::Unknown, Abandon::NeedsSystem, Abandon::Failed] {
            app.set_abandon(status);
            assert!(!offered(&mut app, &f, &i, REVIEW));
            assert!(app.act(REVIEW, 0).is_empty());
            assert!(app.confirmed(Confirm::AbandonUpdate, 0).is_empty());
            if status == Abandon::Hidden {
                assert!(offered(&mut app, &f, &i, Action::RefreshUpdate));
            } else {
                assert!(app.state.abandon_note().is_some());
                assert_eq!(tap(&mut app, &f, &i, Action::RefreshUpdate), [Effect::RefreshUpdate]);
            }
        }
        assert_eq!(app.state.check, Check::Idle);
        for standing in [Standing::None, Standing::Unknown, Standing::Compressed, Standing::Waiting, Standing::Merging(0.4), Standing::Merged] {
            app.set_update(standing);
            app.set_abandon(Abandon::Ready);
            assert!(!offered(&mut app, &f, &i, REVIEW));
            assert!(app.act(REVIEW, 0).is_empty());
        }
        app.set_update(Standing::Writing);
        app.set_abandon(Abandon::Ready);
        app.state.download = Some(DownloadJob { progress: None, rate: 0, waiting: false, outcome: None, stopping: false });
        assert!(!app.state.can_abandon());
        app.state.download = None;
        app.state.install = Install::Starting;
        assert!(!app.state.can_abandon());
    }

    #[test]
    fn a_recheck_can_refuse_and_a_merge_invalidates_a_swipe_already_under_way() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Update, W, H, PPD);
        app.set_update(Standing::Installed(Slot::B));
        app.set_abandon(Abandon::Ready);
        assert_eq!(tap(&mut app, &f, &i, REVIEW), [Effect::ReadUpdate]);
        app.set_abandon(Abandon::UnsafeSlot);
        assert_eq!(app.screen(), Screen::Update);
        assert!(!offered(&mut app, &f, &i, ABANDON));
        app.set_abandon(Abandon::Ready);
        assert_eq!(tap(&mut app, &f, &i, REVIEW), [Effect::ReadUpdate]);
        app.set_abandon(Abandon::Ready);
        let track = app.frame(&f, &i).hits.iter().find(|h| h.action == ABANDON).unwrap().rect;
        let y = track.centre().1;
        app.touch(Touch::Down(0, track.x + track.h / 2.0, y), &f, 0);
        app.touch(Touch::Move(0, track.x + track.w, y), &f, 0);
        assert!(app.state.confirm > 0.9);
        app.set_update(Standing::Merging(0.1));
        app.set_abandon(Abandon::InUse);
        assert!(app.touch(Touch::Up(0), &f, 0).is_empty());
        assert_eq!((app.screen(), app.state.confirm), (Screen::Update, 0.0));
        assert!(app.confirmed(Confirm::AbandonUpdate, 0).is_empty());
    }

    fn stamp() -> skyward_install::fuse::FileStamp {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        skyward_install::fuse::LocalFile::open(&path).unwrap().0.stamp().unwrap()
    }

    fn interrupted(app: &mut App) {
        app.install(Event::LocalFile(stamp()), 0);
        app.install(Event::Finished(Outcome::Refused(Refusal::Pending(SnapshotState::Snapshotted))), 0);
        app.set_update(Standing::Writing);
        app.set_abandon(Abandon::Ready);
    }

    #[test]
    fn inline_cancel_keeps_the_usb_rom_and_needs_a_separate_swipe_to_install() {
        let (f, mut i) = (fonts(), DeviceInfo { slot: Some(Slot::A), snapshot: SnapshotState::Snapshotted, ..info() });
        let mut app = App::new(Screen::Install, W, H, PPD);
        app.state.update_server = true;
        app.update_checked(Ok(Some(newest())), Have::Whole(4096));
        app.set_usb_drive(Some(UsbDrive::Shown));
        let path = "updates/subfolder/original.zip";
        app.install_file(Place::UsbDrive, path.into(), 128, 0);
        interrupted(&mut app);
        let stack = app.stack.len();
        let hits = |app: &mut App| app.frame(&f, &i).hits.iter().map(|h| h.action).collect::<Vec<_>>();
        assert_eq!(hits(&mut app), [Action::InstallDetails, REVIEW, Action::Back]);
        assert_eq!(tap_at(&mut app, &f, &i, Action::InstallDetails, 1000), [Effect::ReadUpdate]);
        assert!(offered(&mut app, &f, &i, Action::Open(Screen::Logs)));
        assert_eq!(app.screen(), Screen::Installing);
        assert!(app.act(Action::RetryUpdate, 1000).is_empty());
        assert_eq!(tap_at(&mut app, &f, &i, REVIEW, 1100), [Effect::ReadUpdate]);
        assert!(!offered(&mut app, &f, &i, ABANDON));
        app.set_abandon(Abandon::Ready);
        assert_eq!(app.screen(), Screen::Installing);
        assert_eq!(app.stack.len(), stack);
        assert!(tap_at(&mut app, &f, &i, Action::Back, 1200).is_empty());
        assert_eq!(hits(&mut app), [Action::InstallDetails, REVIEW, Action::Back]);
        assert_eq!(tap_at(&mut app, &f, &i, REVIEW, 1300), [Effect::ReadUpdate]);
        app.set_abandon(Abandon::Ready);
        assert_eq!(swipe_at(&mut app, &f, &i, Confirm::AbandonUpdate, 1500), [Effect::AbandonUpdate]);
        assert!(!app.frame(&f, &i).back && !app.can_edge_back() && app.back(1550).is_empty());
        assert!(app.frame(&f, &i).hits.is_empty());
        assert!(app.confirmed(Confirm::AbandonUpdate, 1550).is_empty());
        i.snapshot = SnapshotState::None;
        app.set_update(Standing::None);
        app.abandon_finished(Abandon::Reclaiming);
        assert_eq!(app.resume_after_abandon(), Some(Effect::RecheckFile {
            place: Some(Place::UsbDrive), path: path.into(), stamp: stamp(),
        }));
        assert_eq!(app.resume_after_abandon(), None);
        assert_eq!((app.screen(), app.stack.len()), (Screen::Installing, stack));
        assert_eq!(app.state.install, Install::Checking { size: 128, stage: None });
        assert!(app.confirmed(Confirm::Install, 1700).is_empty());
        app.install(Event::Ready { version: Some("OS4".into()), wipe: false }, 2000);
        assert_eq!(app.state.package_name.as_deref(), Some("original.zip"));
        assert_eq!(app.frame(&f, &i).hits.iter().map(|h| h.action).collect::<Vec<_>>(), [Action::Confirm(Confirm::Install)]);
        assert_eq!(swipe_at(&mut app, &f, &i, Confirm::Install, 3000), [Effect::Install]);
    }

    #[test]
    fn downloaded_package_uses_the_same_inline_review_and_never_asks_the_network() {
        let (f, i) = (fonts(), DeviceInfo { slot: Some(Slot::B), snapshot: SnapshotState::Snapshotted, ..info() });
        let mut app = App::new(Screen::Advanced, W, H, PPD);
        app.state.data = Data::Open;
        app.state.update_server = true;
        app.update_checked(Ok(Some(newest())), Have::Whole(4096));
        app.set_update(Standing::Writing);
        tap(&mut app, &f, &i, Action::Open(Screen::Update));
        let original = format!("{DOWNLOADS}/{}", newest().name);
        assert_eq!(tap(&mut app, &f, &i, Action::ReviewDownloaded), [Effect::InstallFile(Place::Storage, original.clone())]);
        app.install(Event::LocalFile(stamp()), 0);
        app.install(Event::Installing { version: None }, 0);
        app.install(Event::Finished(Outcome::Failed(skyward_install::Failure::Engine(7))), 0);
        app.set_update(Standing::Writing);
        app.set_abandon(Abandon::Ready);
        assert_eq!(app.state.retry_package, Some((original.clone(), 4096)));
        assert!(!offered(&mut app, &f, &i, Action::Open(Screen::Update)));
        assert_eq!(tap_at(&mut app, &f, &i, REVIEW, 1000), [Effect::ReadUpdate]);
        app.set_abandon(Abandon::Ready);
        assert_eq!(swipe_at(&mut app, &f, &i, Confirm::AbandonUpdate, 1100), [Effect::AbandonUpdate]);
        app.set_update(Standing::None);
        app.abandon_finished(Abandon::Cleared);
        assert_eq!(app.resume_after_abandon(), Some(Effect::RecheckFile {
            place: Some(Place::Storage), path: original, stamp: stamp(),
        }));
        app.install(Event::Ready { version: None, wipe: false }, 1200);
        assert!(matches!(app.state.install, Install::Confirming { .. }));
        assert_eq!(app.back(2200), [Effect::Cancel, Effect::ReadUpdate]);
        assert_eq!(app.screen(), Screen::Update);
        assert!(app.state.retry_package.is_none());
        assert_eq!(app.state.have, Have::Whole(4096));
        app.back(2300);
        assert_eq!(app.screen(), Screen::Advanced);
    }

    #[test]
    fn failed_or_stale_cancellation_does_not_resume_or_lose_the_selected_file() {
        let (f, i) = (fonts(), DeviceInfo { slot: Some(Slot::A), snapshot: SnapshotState::Snapshotted, ..info() });
        let mut app = App::new(Screen::Install, W, H, PPD);
        app.install_opened("/sdcard/rom.zip".into(), 500, 0);
        interrupted(&mut app);
        assert_eq!(app.act(REVIEW, 1000), [Effect::ReadUpdate]);
        app.set_abandon(Abandon::Ready);
        app.set_update(Standing::UserspaceMerge);
        assert!(!app.confirming_abandon());
        assert!(!offered(&mut app, &f, &i, REVIEW));
        assert!(app.confirmed(Confirm::AbandonUpdate, 1001).is_empty());
        app.set_update(Standing::Writing);
        app.set_abandon(Abandon::Ready);
        assert_eq!(app.act(REVIEW, 1100), [Effect::ReadUpdate]);
        app.set_abandon(Abandon::Ready);
        assert_eq!(app.confirmed(Confirm::AbandonUpdate, 1200), [Effect::AbandonUpdate]);
        app.abandon_finished(Abandon::Failed);
        assert_eq!(app.resume_after_abandon(), None);
        assert_eq!(app.screen(), Screen::Installing);
        assert_eq!(app.state.retry_package, Some(("/sdcard/rom.zip".into(), 500)));
        assert!(offered(&mut app, &f, &i, Action::RefreshUpdate));
        app.set_update(Standing::None);
        app.set_abandon(Abandon::Deferred);
        assert_eq!(app.resume_after_abandon(), None);
        assert_eq!(app.act(Action::RetryUpdate, 1400), [Effect::RecheckFile {
            place: None, path: "/sdcard/rom.zip".into(), stamp: stamp(),
        }]);
        app.install(Event::Finished(Outcome::Failed(skyward_install::Failure::Changed)), 1500);
        assert!(!offered(&mut app, &f, &i, Action::Confirm(Confirm::Install)));
    }

    #[test]
    fn an_ended_sideload_cannot_be_replayed_as_a_local_package() {
        let (f, mut i) = (fonts(), DeviceInfo { slot: Some(Slot::A), snapshot: SnapshotState::Snapshotted, ..info() });
        let mut app = sideloading(&f, &i);
        app.install(Event::Finished(Outcome::Refused(Refusal::Pending(SnapshotState::Snapshotted))), 0);
        app.set_update(Standing::Writing);
        app.set_abandon(Abandon::Ready);
        assert_eq!(app.act(REVIEW, 1000), [Effect::ReadUpdate]);
        app.set_abandon(Abandon::Ready);
        assert_eq!(app.confirmed(Confirm::AbandonUpdate, 1100), [Effect::AbandonUpdate]);
        i.snapshot = SnapshotState::None;
        app.set_update(Standing::None);
        app.abandon_finished(Abandon::Cleared);
        assert!(app.resume_after_abandon().is_none());
        assert!(offered(&mut app, &f, &i, Action::Sideload));
        assert!(!offered(&mut app, &f, &i, Action::RetryUpdate));
    }

    #[test]
    fn the_update_page_asks_for_the_newest_system_and_downloads_its_full_package_to_install() {
        let f = fonts();
        let i = DeviceInfo { os_version: Some("OS3.0.308.0.WMACNXM".into()), ..info() };
        let mut app = App::new(Screen::Advanced, W, H, PPD);
        app.state.update_server = true;
        app.state.wlan = Some(Wlan::default());
        app.refresh();
        assert_eq!(tap(&mut app, &f, &i, Action::Open(Screen::Update)), vec![Effect::ReadUpdate], "nothing is asked without a network");
        assert!(tap(&mut app, &f, &i, Action::CheckUpdate).is_empty());
        assert_eq!(app.screen(), Screen::Wlan, "asking takes a network, which the WLAN page joins");
        app.key(Key::Back, 0);
        app.set_wlan(connected("Skyward"), 0);
        assert_eq!(tap(&mut app, &f, &i, Action::CheckUpdate), vec![Effect::CheckUpdate]);
        assert_eq!(app.state.check, Check::Asking);
        app.update_checked(Ok(Some(newest())), Have::Nothing);
        app.state.data = Data::Locked { user: 0, keys: Keys::Digits, checking: false };
        app.refresh();
        assert!(tap(&mut app, &f, &i, Action::Download).is_empty());
        assert_eq!(app.screen(), Screen::Decrypt, "the package goes to internal storage, which opens with the owner's files");
        app.state.data = Data::Open;
        app.act(Action::Skip, 0);
        assert_eq!(app.screen(), Screen::Update);
        assert_eq!(tap(&mut app, &f, &i, Action::Download), vec![Effect::Download(newest())]);
        app.download_progress(Progress::Checking { done: 0, total: 7_572_375_802 }, 0);
        app.download_progress(Progress::Downloading { done: 1_000_000_000, total: 7_572_375_802 }, 12_000_000);
        assert!(app.state.downloading());
        // A network lost is waited for, the download still under way.
        app.download_waiting(true);
        assert!(app.state.downloading());
        let waits = |app: &mut App| app.state.download.as_ref().unwrap().waiting;
        assert!(waits(&mut app));
        assert!(app.frame(&f, &i).hits.iter().any(|h| h.action == Action::StopDownload), "a download waiting can be paused as one going");
        app.download_progress(Progress::Downloading { done: 1_000_000_000, total: 7_572_375_802 }, 0);
        assert!(!waits(&mut app), "it goes on once the network is back");
        app.download_waiting(true);
        assert_eq!(tap(&mut app, &f, &i, Action::StopDownload), vec![Effect::StopDownload]);
        assert!(!app.frame(&f, &i).hits.iter().any(|h| h.action == Action::StopDownload), "stopping, it is not asked again");
        // An end lights the panel, and a touch just after only keeps it lit.
        app.download_ended(DownloadEnd::Stopped, Have::Part(1_000_000_000), 0);
        assert_eq!(tap_at(&mut app, &f, &i, Action::Download, 2000), vec![Effect::Download(newest())], "a download stopped carries on");
        let damaged = skyward_net::download::Failure::Damaged;
        app.download_ended(DownloadEnd::Failed(damaged.clone()), Have::Nothing, 3000);
        assert_eq!(fmt::download_failure(Lang::Hans, &damaged), "完整更新包校验失败，已删除，请重新下载。");
        assert_eq!(tap_at(&mut app, &f, &i, Action::Download, 5000), vec![Effect::Download(newest())]);
        app.download_ended(DownloadEnd::Downloaded, Have::Whole(7_572_375_802), 6000);
        let fx = tap_at(&mut app, &f, &i, Action::InstallDownloaded, 8000);
        assert_eq!(fx, vec![Effect::InstallFile(Place::Storage, format!("downloaded_rom/{}", newest().name))]);
        assert_eq!(app.screen(), Screen::Installing);
    }

    #[test]
    fn advanced_snapshot_management_is_local_but_online_update_still_checks() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Advanced, W, H, PPD);
        app.state.wlan = Some(connected("Skyward"));
        app.state.update_server = true;
        assert_eq!(tap(&mut app, &f, &i, Action::Open(Screen::Update)), [Effect::ReadUpdate]);
        assert!(app.state.snapshot_tools);
        assert_eq!(app.state.check, Check::Idle);
        assert_eq!(tap(&mut app, &f, &i, Action::CheckUpdate), [Effect::CheckUpdate]);
        app.update_checked(Err(Unanswered::Failed("offline".into())), Have::Nothing);
        app.back(1000);
        assert!(!app.state.snapshot_tools);
        assert_eq!(app.arrive_at(Screen::Update), [Effect::ReadUpdate, Effect::CheckUpdate]);
    }

    #[test]
    fn disabled_space_is_informational_and_a_retry_still_requires_a_new_confirmation() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Install, W, H, PPD);
        app.state.data = Data::Open;
        let path = "downloaded_rom/same.zip";
        app.install_file(Place::Storage, path.into(), 1234, 0);
        interrupted(&mut app);
        assert_eq!(app.screen(), Screen::Installing);
        assert!(app.act(Action::RetryUpdate, 0).is_empty());
        app.set_update(Standing::None);
        for status in [Abandon::ImageInvalid, Abandon::BootConflict, Abandon::NeedsSystem, Abandon::InUse] {
            app.set_abandon(status);
            assert!(!offered(&mut app, &f, &i, Action::RetryUpdate));
        }
        for status in [Abandon::Reclaiming, Abandon::Deferred] {
            app.set_abandon(status);
            assert!(offered(&mut app, &f, &i, Action::RetryUpdate));
            assert!(!app.state.update_outstanding(i.snapshot));
            assert!(!offered(&mut app, &f, &i, REVIEW));
            assert_ne!(app.state.abandon_note(), None);
        }
        assert_eq!(app.act(Action::RetryUpdate, 10), [Effect::RecheckFile {
            place: Some(Place::Storage), path: path.into(), stamp: stamp(),
        }]);
        app.install(Event::Ready { version: None, wipe: false }, 0);
        assert!(matches!(app.state.install, Install::Confirming { .. }));
        assert!(!app.state.reboot_once);
    }

    #[test]
    fn cancelled_usb_and_late_errors_never_turn_into_an_automatic_install() {
        let mut app = App::new(Screen::Install, W, H, PPD);
        app.set_usb_drive(Some(UsbDrive::Shown));
        app.install_file(Place::UsbDrive, "rom.zip".into(), 900, 0);
        app.install(Event::Installing { version: None }, 0);
        let mut evidence = skyward_install::ota::Diagnostics::default();
        evidence.record("system_dlkm_a-cow-img");
        evidence.record("Can't open COW device: /dev/block/dm-1");
        evidence.record("CancelUpdate() failed");
        let problem = evidence.failure(Some(7), Some(1)).unwrap();
        app.install(Event::EngineIssue(problem.clone()), 1);
        app.install(Event::Finished(Outcome::Failed(skyward_install::Failure::Engine(7))), 2);
        for t in 3..11 {
            app.install(Event::Finished(Outcome::Refused(Refusal::Pending(SnapshotState::Snapshotted))), t);
        }
        assert_eq!(app.state.engine_issue.as_ref(), Some(&problem));
        assert_eq!(app.screen(), Screen::Installing);
        assert!(app.state.retry_package.is_some());
        app.set_update(Standing::Writing);
        app.set_abandon(Abandon::Ready);
        assert_eq!(app.act(REVIEW, 15), [Effect::ReadUpdate]);
        app.set_abandon(Abandon::Ready);
        app.set_usb_drive(None);
        app.set_usb_drive(Some(UsbDrive::Shown));
        assert!(app.state.retry_package.is_none());
        assert!(app.act(Action::RetryUpdate, 20).is_empty());
        assert!(!app.confirming_abandon());
        assert!(app.confirmed(Confirm::AbandonUpdate, 25).is_empty());
    }

    #[test]
    fn auto_reboot_is_one_shot_local_only_and_requires_all_results() {
        let mut app = App::new(Screen::Install, W, H, PPD);
        assert!(!app.state.reboot_once);
        app.act(Action::RebootOnce, 0);
        app.install_file(Place::Storage, "rom.zip".into(), 42, 0);
        app.install(Event::Ready { version: None, wipe: true }, 0);
        assert!(!app.state.can_offer_reboot() && !app.state.reboot_once);
        let mut app = App::new(Screen::Install, W, H, PPD);
        app.act(Action::RebootOnce, 0);
        app.install_file(Place::Storage, "rom.zip".into(), 42, 0);
        app.install(Event::Ready { version: None, wipe: false }, 1);
        assert!(app.state.can_offer_reboot());
        assert!(app.state.reboot_once);
        app.install(Event::Installing { version: None }, 3);
        app.install(Event::Finished(Outcome::Installed { slot: Slot::B, wipe: false }), 4);
        assert!(!app.state.may_reboot_installed());
        app.set_boot_slots(Ok(BootSlots { active: Slot::B, bootable: [true, true], successful: [true, false] }));
        app.set_update(Standing::Installed(Slot::B));
        assert!(app.state.may_reboot_installed());
        app.state.reflash = Some(Reflash::Failed("test".into()));
        assert!(!app.state.may_reboot_installed());
        app.state.reflash = None;
        app.set_update(Standing::Unknown);
        assert!(!app.state.may_reboot_installed());
        app.start_sideload();
        assert!(!app.state.reboot_once);
        assert!(!app.state.can_offer_reboot());
    }

    #[test]
    fn userspace_merge_and_restart_are_not_manual_merge_or_cancel() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Update, W, H, PPD);
        for standing in [Standing::NeedsReboot, Standing::UserspaceMerge, Standing::Compressed, Standing::Unknown] {
            app.set_update(standing);
            assert!(!app.state.can_start_update());
            assert!(!offered(&mut app, &f, &i, Action::Confirm(Confirm::Merge)));
            assert!(!offered(&mut app, &f, &i, REVIEW));
            assert_eq!(app.act(Action::RefreshUpdate, 0), [Effect::RefreshUpdate]);
        }
    }

}
