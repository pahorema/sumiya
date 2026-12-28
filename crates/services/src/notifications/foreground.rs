//! Only a visible window or a press on a notification can start the download service.
use super::*;
use sumiya_core::Timestamp;
use sumiya_downloads::Hold;

const GRACE: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Service {
    #[default]
    Idle,
    Working,
    Waiting(Duration),
    /// A refusal must not turn every page into another request to start.
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    None,
    Start,
    Update,
    Wait(Option<Hold>),
    Stop,
    Away,
}

impl Command {
    /// A short retry needs the timer to advance even while the screen is off.
    fn keep_awake(self, ready: Option<Timestamp>, now: Timestamp) -> bool {
        matches!(
            self,
            Self::Start | Self::Update | Self::Wait(Some(Hold::Folder))
        ) || (self == Self::Wait(None) && ready.is_some_and(|at| at > now && at.since(now) <= 120))
    }
}

impl Service {
    fn active(self) -> bool {
        matches!(self, Self::Working | Self::Waiting(_))
    }

    fn lost(away: bool) -> (Self, Command) {
        if away {
            (Self::Idle, Command::Away)
        } else {
            (Self::Refused, Command::None)
        }
    }

    fn decide(
        self,
        queue: &QueueProgress,
        running: bool,
        away: bool,
        now: Duration,
    ) -> (Self, Command) {
        let empty = queue.all.active == 0 && queue.all.queued == 0;
        // With short chapters even the first snapshot can fall between workers.
        let clock = Timestamp::now();
        let claimed = queue.own_lease.is_some_and(|until| until >= clock);
        let working = queue.hold.is_none()
            && ((running || claimed) && queue.all.active > 0
                || queue.next_ready.is_some_and(|at| at <= clock));
        if !self.active() {
            if empty {
                return (Self::Idle, Command::None);
            }
            return if self == Self::Idle && working && !away {
                (Self::Working, Command::Start)
            } else {
                (self, Command::None)
            };
        }
        if empty || matches!(queue.hold, Some(Hold::Space | Hold::Schedule | Hold::Away)) {
            return (Self::Idle, Command::Stop);
        }
        if let Self::Waiting(until) = self
            && now >= until
        {
            return (Self::Idle, if away { Command::Away } else { Command::Stop });
        }
        if working {
            return (Self::Working, Command::Update);
        }
        // No hold and no worker: the next chapter or a retry is not due yet. Neither
        // that nor a change from one temporary hold to another buys another ten minutes.
        let until = match self {
            Self::Waiting(until) => until,
            _ => now + GRACE,
        };
        (Self::Waiting(until), Command::Wait(queue.hold))
    }
}

fn notice(command: Command, queue: &QueueProgress, done: u32, details: bool) -> ToastProgress {
    if details && matches!(command, Command::Start | Command::Update) {
        return progress(queue, done);
    }
    let title = match command {
        Command::Wait(Some(Hold::Battery)) => t("downloads-battery"),
        Command::Wait(Some(Hold::Metered)) => t("downloads-metered"),
        Command::Wait(Some(Hold::Offline)) => t("downloads-offline"),
        Command::Wait(Some(Hold::Folder)) => t("notify-download-folder"),
        Command::Wait(_) => t("notify-download-retry"),
        _ => t("notify-downloading"),
    };
    let mut toast = toast(title.into_owned(), String::new());
    if details {
        toast
            .buttons
            .push((t("notify-pause").into_owned(), Launch::PauseDownloads));
    }
    ToastProgress {
        toast,
        fraction: None,
        amount: String::new(),
        status: String::new(),
    }
}

#[cfg(target_os = "android")]
impl App {
    /// Android has already promoted the service for this button press. Hand it to the
    /// normal progress loop under the same lock as the decision to stop it.
    pub async fn download_from_notice(&self, chapters: Vec<sumiya_core::ChapterId>) -> Result<()> {
        let mut batch = self.download_notices().batch.lock().await;
        self.downloads().now(chapters, false).await?;
        self.download_service_state(true, true);
        if let Err(e) = sumiya_platform::activity::adopt_downloads() {
            self.set_download_service(false);
            return Err(e);
        }
        batch.waiting = false;
        batch.dismissed = false;
        batch.service = Service::Working;
        self.exec().emit(Event::Queue);
        Ok(())
    }

    pub(crate) fn download_service_lost(&self) {
        let app = self.clone();
        self.exec().vital(async move {
            let mut batch = app.download_notices().batch.lock().await;
            if batch.service.active() {
                app.lost_service(&mut batch).await;
            }
        });
    }

    async fn lost_service(&self, batch: &mut Batch) {
        let (next, command) = Service::lost(self.is_away());
        batch.service = next;
        if command == Command::Away {
            self.show_away(batch, true).await;
        } else {
            batch.shown = None;
            self.exec().emit(Event::Queue);
        }
    }

    pub(super) async fn end_service(&self, ctl: &Ctl) {
        self.set_download_service(false);
        if let Err(e) = self
            .exec()
            .disk(ctl, sumiya_platform::activity::end_downloads)
            .await
        {
            tracing::warn!("stopping the download service: {e:#}");
        }
    }

    /// True if the service owns this notice. Otherwise the ordinary bar or final count
    /// takes its place, including when a start was refused with a window still open.
    pub(super) async fn foreground(
        &self,
        batch: &mut Batch,
        queue: &QueueProgress,
        ctl: &Ctl,
    ) -> bool {
        use sumiya_platform::{ToastStatus, activity};
        let away = self.is_away();
        let running = !queue.chapters.is_empty();
        let (next, command) = batch
            .service
            .decide(queue, running, away, activity::elapsed());
        if command == Command::Start && !self.set_download_service(true) {
            return true;
        }
        batch.service = next;
        match command {
            // A plain progress bar would postpone promotion by two seconds.
            Command::None => return next == Service::Idle && queue.all.active > 0,
            Command::Stop | Command::Away => {
                self.end_service(ctl).await;
                if command == Command::Away && self.is_away() {
                    self.show_away(batch, true).await;
                    return true;
                }
                return false;
            }
            Command::Start | Command::Update | Command::Wait(_) => {}
        }
        let settings = &self.settings().notifications;
        let details = settings.enabled && settings.downloads;
        if !details {
            batch.done = 0;
        }
        if !settings.enabled || !settings.errors {
            batch.failed = 0;
        }
        let mut notice = notice(command, queue, batch.done, details);
        let awake = command.keep_awake(queue.next_ready, Timestamp::now());
        let shown = self
            .exec()
            .disk(ctl, move || {
                if details && Toaster::new(APP_ID)?.status()? != ToastStatus::Enabled {
                    notice.fraction = None;
                    notice.amount.clear();
                    notice.status.clear();
                    notice.toast.buttons.clear();
                }
                activity::downloads(&notice, command == Command::Start, awake)
            })
            .await;
        if let Err(e) = shown {
            tracing::warn!("keeping downloads in the foreground: {e:#}");
            self.end_service(ctl).await;
            self.lost_service(batch).await;
        } else {
            batch.shown = Some(Instant::now());
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue() -> QueueProgress {
        let mut queue = QueueProgress::default();
        queue.all.active = 1;
        queue
    }

    #[test]
    fn start_only_in_sight_and_only_for_our_own_work() {
        let mut q = queue();
        let now = Duration::from_secs(60);
        assert_eq!(Service::Idle.decide(&q, false, false, now).1, Command::None);
        assert_eq!(Service::Idle.decide(&q, true, true, now).1, Command::None);
        assert_eq!(
            Service::Idle.decide(&q, true, false, now),
            (Service::Working, Command::Start)
        );
        for away in [false, true] {
            assert_eq!(
                Service::Working.decide(&q, true, away, now),
                (Service::Working, Command::Update)
            );
        }
        q.all.active = 0;
        q.all.queued = 2;
        assert_eq!(Service::Idle.decide(&q, false, false, now).1, Command::None);
        q.next_ready = Some(Timestamp(0));
        assert_eq!(Service::Idle.decide(&q, false, true, now).1, Command::None);
        q.hold = Some(Hold::Offline);
        assert_eq!(Service::Idle.decide(&q, true, false, now).1, Command::None);
        assert_eq!(Service::Idle.decide(&q, false, false, now).1, Command::None);
    }

    #[test]
    fn only_a_current_unblocked_claim_bridges_a_worker_finishing_during_the_read() {
        let mut q = queue();
        let awake = |q: &QueueProgress| {
            let (_, command) = Service::Working.decide(q, false, true, Duration::ZERO);
            command.keep_awake(q.next_ready, Timestamp::now())
        };
        q.own_lease = Some(Timestamp(i64::MAX));
        assert!(awake(&q));
        q.hold = Some(Hold::Offline);
        assert!(!awake(&q));
        q.hold = None;
        q.own_lease = Some(Timestamp(1));
        assert!(!awake(&q));
    }

    #[test]
    fn short_chapters_keep_one_service_even_when_every_snapshot_falls_between_jobs() {
        let mut q = QueueProgress {
            next_ready: Some(Timestamp(0)),
            ..Default::default()
        };
        let mut state = Service::Idle;
        for left in (1..=1390).rev() {
            q.all.queued = left;
            let (next, command) = state.decide(&q, false, left < 1390, Duration::ZERO);
            assert_eq!(
                command,
                if left == 1390 {
                    Command::Start
                } else {
                    Command::Update
                }
            );
            state = next;
        }
        assert_eq!(
            state
                .decide(&QueueProgress::default(), false, true, Duration::ZERO)
                .1,
            Command::Stop
        );
    }

    #[test]
    fn only_a_short_retry_needs_the_clock_to_keep_running() {
        let now = Timestamp(1_000);
        let wait = Command::Wait(None);
        assert!(wait.keep_awake(Some(Timestamp(1_020)), now));
        assert!(!wait.keep_awake(Some(Timestamp(4_600)), now));
        assert!(!wait.keep_awake(Some(Timestamp(999)), now));
        assert!(!Command::Wait(Some(Hold::Metered)).keep_awake(Some(Timestamp(1_020)), now));
    }

    #[test]
    fn a_refusal_timeout_or_destruction_cannot_restart_a_hidden_service() {
        let now = Duration::from_secs(60);
        let (visible, command) = Service::lost(false);
        assert_eq!(command, Command::None);
        assert_eq!(visible.decide(&queue(), true, false, now).1, Command::None);
        assert_eq!(
            visible
                .decide(&QueueProgress::default(), false, false, now)
                .0,
            Service::Idle
        );
        let (hidden, command) = Service::lost(true);
        assert_eq!(command, Command::Away);
        assert_eq!(hidden.decide(&queue(), true, true, now).1, Command::None);
        assert_eq!(hidden.decide(&queue(), true, false, now).1, Command::Start);
    }

    #[test]
    fn power_network_and_retry_share_a_deadline_until_work_really_resumes() {
        let mut q = queue();
        let now = Duration::from_secs(60);
        q.all.active = 0;
        q.all.queued = 1;
        let mut state = Service::Working;
        for (i, hold) in [
            Some(Hold::Battery),
            Some(Hold::Metered),
            Some(Hold::Offline),
            None,
        ]
        .into_iter()
        .enumerate()
        {
            q.hold = hold;
            let (next, command) =
                state.decide(&q, false, true, now + Duration::from_secs(i as u64));
            assert_eq!(next, Service::Waiting(now + GRACE));
            assert_eq!(command, Command::Wait(hold));
            assert!(!command.keep_awake(None, Timestamp(0)));
            let waiting = notice(command, &q, 2, true);
            assert_eq!(waiting.fraction, None);
            assert_eq!(waiting.toast.buttons[0].1, Launch::PauseDownloads);
            state = next;
        }
        assert_eq!(
            state.decide(&q, false, true, now + GRACE),
            (Service::Idle, Command::Away)
        );
        assert_eq!(
            state.decide(&q, false, false, now + GRACE),
            (Service::Idle, Command::Stop)
        );
        // A reconnect is the first event after the phone slept through the deadline.
        assert_eq!(
            state.decide(&queue(), true, true, now + GRACE * 2),
            (Service::Idle, Command::Away)
        );
        assert!(
            Command::Start.keep_awake(None, Timestamp(0))
                && Command::Update.keep_awake(None, Timestamp(0))
        );
        assert!(
            !Command::Stop.keep_awake(None, Timestamp(0))
                && !Command::Away.keep_awake(None, Timestamp(0))
        );
        assert_eq!(
            state.decide(&queue(), true, true, now + GRACE / 2),
            (Service::Working, Command::Update)
        );
    }

    #[test]
    fn a_missing_folder_can_return_while_hidden_or_leave_a_pause_notice() {
        let now = Duration::from_secs(60);
        let mut q = queue();
        q.hold = Some(Hold::Folder);
        let (waiting, command) = Service::Working.decide(&q, false, true, now);
        assert!(command.keep_awake(None, Timestamp(0)));
        assert_eq!(waiting, Service::Waiting(now + GRACE));
        let folder = notice(command, &q, 0, true);
        let retry = notice(Command::Wait(None), &q, 0, true);
        assert_ne!(folder.toast.title, retry.toast.title);
        assert_eq!(
            waiting.decide(&q, false, true, now + GRACE),
            (Service::Idle, Command::Away)
        );
        assert_eq!(
            waiting.decide(&queue(), true, true, now + Duration::from_secs(30)),
            (Service::Working, Command::Update)
        );
    }

    #[test]
    fn pause_empty_space_and_schedule_stop_even_during_grace() {
        let now = Duration::from_secs(60);
        for state in [Service::Working, Service::Waiting(now + GRACE)] {
            let mut q = QueueProgress::default();
            assert_eq!(state.decide(&q, false, true, now).1, Command::Stop);
            q.all.paused = 2;
            assert_eq!(state.decide(&q, false, true, now).1, Command::Stop);
            q.all.queued = 1;
            for hold in [Hold::Space, Hold::Schedule, Hold::Away] {
                q.hold = Some(hold);
                assert_eq!(
                    state.decide(&q, false, true, now),
                    (Service::Idle, Command::Stop)
                );
            }
        }
    }

    #[test]
    fn the_required_notice_without_permission_or_preference_has_no_details() {
        let plain = notice(Command::Start, &queue(), 4, false);
        assert!(plain.fraction.is_none() && plain.amount.is_empty() && plain.status.is_empty());
        assert!(!plain.toast.sound && plain.toast.buttons.is_empty());
        let bar = notice(Command::Update, &queue(), 4, true);
        assert_eq!(plain.toast.open, Launch::Downloads);
        assert_eq!(bar.toast.group, plain.toast.group);
        assert_eq!(bar.toast.tag, plain.toast.tag);
        assert_eq!(bar.fraction, Some(0.8));
        assert_eq!(bar.toast.buttons[0].1, Launch::PauseDownloads);
    }
}
