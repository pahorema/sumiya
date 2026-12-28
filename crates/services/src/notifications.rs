//! One notification follows the download queue until it stops.
#[cfg(any(target_os = "android", test))]
mod foreground;

use crate::App;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use sumiya_core::{Ctl, DownloadState, Event, NotificationSettings, Priority, Result};
use sumiya_downloads::QueueProgress;
use sumiya_i18n::{t, t_args};
use sumiya_platform::{APP_ID, Launch, Toast, ToastProgress, Toaster};

const GROUP: &str = "downloads";
const TAG: &str = "queue";
const BETWEEN: Duration = Duration::from_secs(2);
/// Let chapters finishing together announce their results before counting them.
const SETTLE: Duration = Duration::from_millis(150);

pub(crate) struct Following {
    bell: Arc<tokio::sync::Notify>,
    events: sumiya_exec::Subscription,
    /// The activity and the queue replace the same notification, one at a time.
    batch: tokio::sync::Mutex<Batch>,
}

impl Following {
    async fn changed(&self) -> bool {
        #[cfg(target_os = "android")]
        {
            let service = self.batch.lock().await.service;
            if let foreground::Service::Waiting(until) = service {
                // Tokio's clock stops during suspend. Recheck elapsed time without
                // waking a sleeping phone for the deadline.
                loop {
                    let left = until.saturating_sub(sumiya_platform::activity::elapsed());
                    if left.is_zero() {
                        return true;
                    }
                    tokio::select! {
                        () = self.bell.notified() => return false,
                        () = tokio::time::sleep(left.min(Duration::from_secs(60))) => {}
                    }
                }
            }
        }
        self.bell.notified().await;
        false
    }
}

#[derive(Default)]
struct Batch {
    done: u32,
    failed: u32,
    shown: Option<Instant>,
    dismissed: bool,
    waiting: bool,
    #[cfg(target_os = "android")]
    service: foreground::Service,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Start,
    Update,
    Finish { done: u32, failed: u32 },
    Remove,
}

impl Batch {
    /// Terminal events belong to this run. Queue totals also include old jobs.
    fn hear(&mut self, events: Vec<Event>) -> bool {
        let mut changed = false;
        for event in events {
            match event {
                Event::Download(p) => match p.state {
                    DownloadState::Done => self.done += 1,
                    DownloadState::Failed => self.failed += 1,
                    _ => {}
                },
                Event::Queue => {}
                Event::Settings if self.shown.is_some() => {}
                _ => continue,
            }
            changed = true;
        }
        changed
    }

    fn delay(&self, now: Instant) -> Duration {
        self.shown.map_or(SETTLE, |last| {
            BETWEEN.saturating_sub(now - last).max(SETTLE)
        })
    }

    fn bar_visible(&self) -> bool {
        self.shown.is_some() && !self.dismissed
    }

    #[cfg(any(target_os = "android", test))]
    fn pause(&mut self, settings: &NotificationSettings, running: bool) -> Option<Toast> {
        self.waiting = running && !self.dismissed && settings.enabled && settings.downloads;
        self.shown = None;
        self.dismissed = false;
        if !self.waiting {
            return None;
        }
        let mut lines = Vec::new();
        if self.done > 0 {
            lines.push(t_args(
                "notify-download-done",
                &[("count", &self.done.to_string())],
            ));
        }
        if settings.errors && self.failed > 0 {
            lines.push(t_args(
                "notify-download-failed",
                &[("count", &self.failed.to_string())],
            ));
        }
        self.done = 0;
        self.failed = 0;
        Some(toast(
            t("notify-downloads-away").into_owned(),
            lines.join("\n"),
        ))
    }

    fn decide(
        mut self,
        settings: &NotificationSettings,
        queue: &QueueProgress,
    ) -> (Self, Option<Action>) {
        let downloads = settings.enabled && settings.downloads;
        if !downloads {
            self.done = 0;
        }
        if !settings.enabled || !settings.errors {
            self.failed = 0;
        }
        let remove = self.bar_visible().then_some(Action::Remove);
        // A hold stops new jobs. Those already writing can still finish.
        if queue.all.active == 0 && (queue.all.queued == 0 || queue.hold.is_some()) {
            let notice = if self.done > 0 || self.failed > 0 {
                Some(Action::Finish {
                    done: self.done,
                    failed: self.failed,
                })
            } else {
                remove
            };
            return (Self::default(), notice);
        }
        if !downloads {
            self.shown = None;
            self.dismissed = false;
            return (self, remove);
        }
        if self.dismissed || queue.all.active == 0 || queue.hold.is_some() {
            return (self, None);
        }
        let action = if self.shown.is_some() {
            Action::Update
        } else {
            Action::Start
        };
        (self, Some(action))
    }
}

fn toast(title: String, body: String) -> Toast {
    let mut toast = Toast::new(GROUP, TAG, title, body, Launch::Downloads);
    toast.heading = Some(t("notify-heading-downloads").into_owned());
    toast
}

fn progress(queue: &QueueProgress, done: u32) -> ToastProgress {
    let mut toast = toast(t("notify-downloading").into_owned(), String::new());
    toast
        .buttons
        .push((t("notify-pause").into_owned(), Launch::PauseDownloads));
    let total = done + queue.all.active + queue.all.queued;
    let pages: f32 = queue
        .chapters
        .iter()
        .filter_map(|p| {
            let pages = p.pages.filter(|&n| n > 0)?;
            Some(p.completed.min(pages) as f32 / pages as f32)
        })
        .sum();
    let fraction = (done as f32 + pages) / total as f32;
    ToastProgress {
        toast,
        fraction: Some(fraction),
        amount: format!("{:.0}%", fraction * 100.),
        status: format!("{done} / {total}"),
    }
}

/// False means the reader dismissed the moving bar.
fn show(action: Action, queue: &QueueProgress, completed: u32) -> Result<bool> {
    let toaster = Toaster::new(APP_ID)?;
    match action {
        Action::Start => toaster.show_progress(&progress(queue, completed), false)?,
        Action::Update => return toaster.update_progress(&progress(queue, completed)),
        Action::Finish { done, failed } => {
            let count = |key, n: u32| t_args(key, &[("count", &n.to_string())]);
            let failures = || count("notify-download-failed", failed);
            let mut toast = match (done, failed) {
                (0, _) => toast(failures(), String::new()),
                (_, 0) => toast(count("notify-download-done", done), String::new()),
                _ => toast(count("notify-download-done", done), failures()),
            };
            toast
                .buttons
                .push((t("notify-open").into_owned(), Launch::Downloads));
            toaster.show(&toast)?;
        }
        Action::Remove => toaster.remove(GROUP, TAG)?,
    }
    Ok(true)
}

impl App {
    async fn remove_download_bar(&self) {
        let ctl = Ctl::new(Priority::Visible);
        let removed = self
            .exec()
            .disk(&ctl, || Toaster::new(APP_ID)?.remove(GROUP, TAG))
            .await;
        if let Err(e) = removed {
            tracing::debug!("removing download notification: {e:#}");
        }
    }

    fn download_notices(&self) -> &Following {
        self.0.notifications.get_or_init(|| {
            let bell = Arc::new(tokio::sync::Notify::new());
            let ring = bell.clone();
            let events = self
                .exec()
                .bus()
                .subscribe_to(Some(Arc::new(move || ring.notify_one())), |event| {
                    matches!(event, Event::Queue | Event::Download(_) | Event::Settings)
                });
            Following {
                bell,
                events,
                batch: tokio::sync::Mutex::default(),
            }
        })
    }

    #[cfg(target_os = "android")]
    pub(crate) async fn pause_download_notice(&self, running: bool) {
        let following = self.download_notices();
        let mut batch = following.batch.lock().await;
        if !self.is_away() || self.download_service() || batch.waiting {
            return;
        }
        batch.hear(following.events.drain());
        self.show_away(&mut batch, running).await;
    }

    #[cfg(target_os = "android")]
    async fn show_away(&self, batch: &mut Batch, running: bool) {
        batch.service = foreground::Service::Idle;
        let visible = batch.bar_visible();
        if let Some(toast) = batch.pause(&self.settings().notifications, running) {
            let result = self
                .exec()
                .disk(&Ctl::new(Priority::Visible), move || {
                    Toaster::new(APP_ID)?.show(&toast)
                })
                .await;
            if let Err(e) = result {
                tracing::warn!("pausing download notification: {e:#}");
                self.remove_download_bar().await;
            }
        } else if visible {
            self.remove_download_bar().await;
        }
    }

    #[cfg(target_os = "android")]
    pub(crate) async fn resume_download_notice(&self) {
        let mut batch = self.download_notices().batch.lock().await;
        if !self.is_away() {
            if batch.service == foreground::Service::Refused {
                batch.service = foreground::Service::Idle;
            }
            if std::mem::take(&mut batch.waiting) {
                self.remove_download_bar().await;
            }
            self.exec().emit(Event::Queue);
        }
    }

    fn downloads_away(&self) -> bool {
        #[cfg(target_os = "android")]
        return self.is_away() && !self.download_service();
        #[cfg(not(target_os = "android"))]
        self.is_away()
    }

    pub(crate) fn follow_downloads(&self) {
        // Subscribe before the first chapter can finish.
        self.download_notices();
        let app = self.clone();
        self.exec()
            .service("notifications", move |stop| async move {
                let following = app.download_notices();
                // The system can end the process without a chance to take the bar away.
                {
                    let batch = following.batch.lock().await;
                    if !batch.waiting {
                        app.remove_download_bar().await;
                    }
                }
                // Let an in-flight notification finish before removing it on shutdown.
                let ctl = Ctl::new(Priority::Background);
                loop {
                    let expired = tokio::select! {
                        () = stop.cancelled() => break,
                        expired = following.changed() => expired,
                    };
                    let delay = {
                        let mut batch = following.batch.lock().await;
                        if (!batch.hear(following.events.drain()) && !expired)
                            || app.downloads_away()
                            || batch.waiting
                        {
                            continue;
                        }
                        #[cfg(not(target_os = "android"))]
                        {
                            let settings = &app.settings().notifications;
                            let wanted =
                                settings.downloads || (settings.errors && batch.failed > 0);
                            if batch.shown.is_none() && (!settings.enabled || !wanted) {
                                *batch = Batch::default();
                                continue;
                            }
                        }
                        if expired
                            || (cfg!(target_os = "android")
                                && batch.shown.is_none()
                                && app.downloads().running())
                        {
                            Duration::ZERO
                        } else {
                            batch.delay(Instant::now())
                        }
                    };
                    if !delay.is_zero() {
                        tokio::select! {
                            () = stop.cancelled() => break,
                            () = tokio::time::sleep(delay) => {}
                        }
                        let mut batch = following.batch.lock().await;
                        batch.hear(following.events.drain());
                        if app.downloads_away() || batch.waiting {
                            continue;
                        }
                    }
                    // A button can add a chapter and take over the service in one turn.
                    // Do not stop that service on an earlier snapshot of the empty queue.
                    let mut batch = following.batch.lock().await;
                    let progress = tokio::select! {
                        () = stop.cancelled() => break,
                        progress = app.downloads().progress() => progress,
                    };
                    let queue = match progress {
                        Ok(queue) => queue,
                        Err(e) => {
                            tracing::warn!("reading download progress: {e:#}");
                            continue;
                        }
                    };
                    if app.downloads_away()
                        || batch.waiting
                        || queue.hold == Some(sumiya_downloads::Hold::Away)
                    {
                        continue;
                    }
                    #[cfg(target_os = "android")]
                    if app.foreground(&mut batch, &queue, &ctl).await {
                        continue;
                    }
                    let (next, notice) =
                        std::mem::take(&mut *batch).decide(&app.settings().notifications, &queue);
                    *batch = next;
                    let Some(action) = notice else { continue };
                    let done = batch.done;
                    let shown = app
                        .exec()
                        .disk(&ctl, move || show(action, &queue, done))
                        .await;
                    if matches!(action, Action::Start | Action::Update) {
                        batch.shown = Some(Instant::now());
                        batch.dismissed = matches!(shown, Ok(false));
                    }
                    if let Err(e) = shown {
                        tracing::warn!("download notification: {e:#}");
                    }
                }
                #[cfg(target_os = "android")]
                if app.download_service() {
                    app.end_service(&ctl).await;
                }
                if following.batch.lock().await.bar_visible() {
                    let _ = tokio::time::timeout(Duration::from_secs(3), app.remove_download_bar())
                        .await;
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::{ChapterId, DownloadProgress, MangaId};
    use sumiya_downloads::Hold;

    fn chapter(id: i64, state: DownloadState) -> Event {
        Event::Download(DownloadProgress {
            chapter: ChapterId(id),
            manga: MangaId(1),
            state,
            completed: 1,
            pages: Some(2),
            bytes: 42,
            bytes_per_second: 0,
            seconds_left: None,
        })
    }

    #[test]
    fn retrying_before_the_notice_does_not_lose_the_failed_attempt() {
        let bus = sumiya_exec::Bus::default();
        let events = bus.subscribe(None);
        bus.emit(Event::Queue);
        bus.emit(chapter(1, DownloadState::Failed));
        bus.emit(Event::Queue);
        bus.emit(chapter(1, DownloadState::Active));
        let mut batch = Batch::default();
        batch.hear(events.drain());
        assert_eq!(batch.failed, 1);
    }

    #[test]
    fn only_a_working_queue_gets_a_bar_and_only_this_run_gets_counted() {
        let settings = NotificationSettings {
            enabled: true,
            downloads: true,
            errors: true,
            ..Default::default()
        };
        let mut queue = QueueProgress::default();
        queue.all.done = 40;
        queue.all.failed = 10;
        let mut batch = Batch::default();
        batch.hear(vec![chapter(1, DownloadState::Active)]);
        let (batch, action) = batch.decide(&settings, &queue);
        assert_eq!(action, None);
        queue.all.active = 2;
        let (mut batch, action) = batch.decide(&settings, &queue);
        assert_eq!(action, Some(Action::Start));
        let now = Instant::now();
        batch.shown = Some(now);
        assert_eq!(
            batch.delay(now + Duration::from_secs(1)),
            Duration::from_secs(1)
        );
        batch.hear(vec![chapter(1, DownloadState::Done)]);
        queue.all.active = 1;
        let (mut batch, action) = batch.decide(&settings, &queue);
        assert_eq!(action, Some(Action::Update));
        batch.hear(vec![chapter(2, DownloadState::Failed), Event::Queue]);
        queue.all.active = 0;
        let (mut batch, action) = batch.decide(&settings, &queue);
        assert_eq!(action, Some(Action::Finish { done: 1, failed: 1 }));
        batch.hear(vec![Event::Queue, Event::Settings]);
        assert_eq!(batch.decide(&settings, &queue).1, None);
    }

    #[test]
    fn a_hold_ends_the_batch_and_failures_can_be_shown_on_their_own() {
        let mut settings = NotificationSettings {
            enabled: true,
            downloads: false,
            errors: true,
            ..Default::default()
        };
        let mut queue = QueueProgress::default();
        queue.all.active = 1;
        let mut batch = Batch::default();
        batch.hear(vec![
            chapter(1, DownloadState::Done),
            chapter(2, DownloadState::Failed),
        ]);
        let (batch, action) = batch.decide(&settings, &queue);
        assert_eq!(action, None);
        queue.hold = Some(Hold::Metered);
        queue.all.queued = 1;
        queue.all.active = 0;
        let (mut batch, action) = batch.decide(&settings, &queue);
        assert_eq!(action, Some(Action::Finish { done: 0, failed: 1 }));
        settings.enabled = false;
        batch.hear(vec![chapter(3, DownloadState::Failed)]);
        assert_eq!(batch.decide(&settings, &queue).1, None);
    }

    #[test]
    fn turning_notifications_off_or_pausing_before_the_first_chapter_removes_the_bar() {
        let mut settings = NotificationSettings {
            enabled: false,
            ..Default::default()
        };
        let mut queue = QueueProgress::default();
        queue.all.active = 1;
        let running = || Batch {
            shown: Some(Instant::now()),
            ..Default::default()
        };
        assert_eq!(running().decide(&settings, &queue).1, Some(Action::Remove));
        settings.enabled = true;
        queue.all.active = 0;
        queue.all.paused = 1;
        assert_eq!(running().decide(&settings, &queue).1, Some(Action::Remove));
    }

    #[test]
    fn out_of_sight_the_bar_becomes_a_count_without_a_pause_button() {
        let settings = NotificationSettings {
            enabled: true,
            downloads: true,
            ..Default::default()
        };
        let mut batch = Batch {
            shown: Some(Instant::now()),
            done: 3,
            ..Default::default()
        };
        let notice = batch.pause(&settings, true).unwrap();
        assert!(!batch.bar_visible());
        assert!(notice.buttons.is_empty());
        assert_eq!(notice.open, Launch::Downloads);
        assert!(notice.body.contains('3'));
        assert!(!notice.title.is_empty());
        assert!(std::mem::take(&mut batch.waiting));
        assert_eq!(batch.decide(&settings, &QueueProgress::default()).1, None);
    }

    #[test]
    fn only_a_running_download_with_permission_leaves_a_notice_when_going_away() {
        let mut settings = NotificationSettings {
            enabled: true,
            downloads: true,
            ..Default::default()
        };
        let mut batch = Batch::default();
        assert!(batch.pause(&settings, false).is_none());
        settings.downloads = false;
        assert!(batch.pause(&settings, true).is_none());
        settings.enabled = false;
        settings.downloads = true;
        assert!(batch.pause(&settings, true).is_none());
    }

    #[test]
    fn quitting_removes_a_running_bar_but_keeps_the_completion_notice() {
        let settings = NotificationSettings {
            enabled: true,
            downloads: true,
            ..Default::default()
        };
        let mut batch = Batch {
            shown: Some(Instant::now()),
            ..Default::default()
        };
        assert!(batch.bar_visible());
        batch.hear(vec![chapter(1, DownloadState::Done)]);
        let (batch, action) = batch.decide(&settings, &QueueProgress::default());
        assert_eq!(action, Some(Action::Finish { done: 1, failed: 0 }));
        assert!(!batch.bar_visible());
    }

    #[test]
    fn a_dismissed_bar_stays_away_and_a_cancelled_job_is_not_a_failure() {
        let settings = NotificationSettings {
            enabled: true,
            ..Default::default()
        };
        let mut queue = QueueProgress::default();
        queue.all.active = 1;
        let batch = Batch {
            shown: Some(Instant::now()),
            dismissed: true,
            ..Default::default()
        };
        let (batch, action) = batch.decide(&settings, &queue);
        assert_eq!(action, None);
        assert!(!batch.bar_visible());
        queue.all.active = 0;
        assert_eq!(batch.decide(&settings, &queue).1, None);
    }
}
