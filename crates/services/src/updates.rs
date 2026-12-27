//! Looking for new chapters, and telling about them.
use crate::App;
use std::{
    sync::{Mutex, OnceLock, PoisonError},
    time::Duration,
};
use sumiya_core::{
    CancellationToken, ChapterId, Ctl, Error, ErrorKind, MangaId, NotificationSettings, Priority,
    Result, SourceManga,
};
use sumiya_i18n::{t, t_args};
use sumiya_library::{UpdatePace, UpdateReport, UpdateScope};
use sumiya_platform::{Launch, Toast};

/// Titles that get a notification of their own; the others are counted together.
const ALONE: usize = 4;

/// Keep ownership of the stop button until the report has been recorded, even
/// when two updates are requested at once. Dropping the future also releases it.
struct Updating<'a>(&'a Mutex<Option<CancellationToken>>);

impl<'a> Updating<'a> {
    fn claim(
        slot: &'a Mutex<Option<CancellationToken>>,
        token: &CancellationToken,
    ) -> Result<Self> {
        let mut running = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if running.is_some() {
            return Err(Error::new(ErrorKind::Busy, "an update is already running"));
        }
        *running = Some(token.clone());
        Ok(Self(slot))
    }
}
impl Drop for Updating<'_> {
    fn drop(&mut self) {
        let token = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(token) = token {
            token.cancel();
        }
    }
}

fn update_warning(
    settings: &NotificationSettings,
    automatic: bool,
    outcome: &Result<UpdateReport>,
) -> bool {
    automatic
        && settings.enabled
        && settings.errors
        && match outcome {
            Ok(report) => !report.failed.is_empty(),
            Err(e) => !e.is_cancelled(),
        }
}

impl App {
    /// Ask the sources for new chapters, queue those the reader wants saved, and say
    /// what was found.
    pub async fn update_library(&self, scope: UpdateScope, ctl: &Ctl) -> Result<UpdateReport> {
        ctl.check()?;
        if self.is_offline() {
            return Err(Error::new(ErrorKind::Offline, "no network"));
        }
        let by_itself = scope == UpdateScope::Due;
        let inner = ctl.clone().cancel_with(ctl.cancel.child_token());
        let updating = Updating::claim(&self.0.updating, &inner.cancel)?;
        // Let the library finish a partial report on cancellation rather than
        // dropping it mid-request with its progress bar still visible.
        let queue_error = OnceLock::new();
        let checked = self
            .library()
            .run_update(
                self.gateway().clone(),
                scope,
                UpdatePace::default(),
                &inner,
                || self.resume_update(by_itself),
                |manga, chapters| {
                    let wanted = self.settings().downloads.new_chapters;
                    self.queue_release(
                        manga,
                        if wanted {
                            chapters.to_vec()
                        } else {
                            Vec::new()
                        },
                        &queue_error,
                    )
                },
            )
            .await;
        if update_warning(&self.settings().notifications, by_itself, &checked) {
            let mut toast = Toast::new(
                "releases",
                "failed",
                t("notify-heading-releases"),
                t("notify-update-failed"),
                Launch::Updates,
            );
            toast
                .buttons
                .push((t("notify-open").into_owned(), Launch::Updates));
            self.notify(toast, None);
        }
        let report = self.keep_report(checked?).await?;
        let total = report.checked + report.failed.len() as u32 + report.skipped.len() as u32;
        // Whoever shows the progress learns that it is over, stopped half way or not.
        self.exec().emit(sumiya_core::Event::LibraryUpdate {
            done: total,
            total,
            found: report.found(),
        });
        drop(updating);
        for (title, e) in &report.failed {
            tracing::warn!(manga = title.manga.0, "update: {e:#}");
        }
        if by_itself {
            self.tell_releases(&report);
        }
        if let Some(e) = queue_error.into_inner() {
            return Err(e);
        }
        ctl.check()?;
        Ok(report)
    }

    async fn resume_update(&self, automatic: bool) -> bool {
        if automatic {
            return false;
        }
        let mut waited = false;
        loop {
            let changed = self.0.changed.notified();
            if !self.is_away() {
                return waited && !self.is_offline();
            }
            waited = true;
            tokio::select! {
                () = self.exec().stopping().cancelled() => return false,
                () = changed => {}
            }
        }
    }

    async fn queue_release(
        &self,
        manga: MangaId,
        chapters: Vec<ChapterId>,
        failure: &OnceLock<Error>,
    ) {
        if let Err(e) = self.downloads().after_update(manga, chapters).await {
            tracing::warn!(%manga, "queueing new chapters: {e:#}");
            let _ = failure.set(e);
        }
    }
    /// Stop the update that is running, if there is one. What it found stays.
    pub fn stop_update(&self) {
        if let Some(token) = &*self
            .0
            .updating
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            token.cancel();
        }
    }

    /// Read a title again from its source.
    pub async fn refresh_title(
        &self,
        id: MangaId,
        ctl: &Ctl,
    ) -> Result<sumiya_library::DetailsChange> {
        let manga = self
            .query_with(ctl, move |library| library.manga(id))
            .await?;
        if manga.source.is_local() {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "local titles have no source",
            ));
        }
        let details = self
            .gateway()
            .details(manga.source, &SourceManga::from(&manga), ctl)
            .await?;
        self.query_with(ctl, move |library| library.upsert_details(id, &details))
            .await
    }

    fn tell_releases(&self, report: &UpdateReport) {
        let settings = self.settings();
        if !settings.notifications.enabled || !settings.notifications.releases {
            return;
        }
        for new in report.new.iter().take(ALONE) {
            let count = new.chapters.len().to_string();
            let mut toast = Toast::new(
                "releases",
                format!("title-{}", new.manga),
                &new.title,
                t_args("notify-new-chapters", &[("count", &count)]),
                Launch::Manga(new.manga),
            );
            toast.heading = Some(t("notify-heading-releases").into_owned());
            // The oldest of the new ones is the next to read.
            if let Some(next) = new.chapters.last() {
                toast
                    .buttons
                    .push((t("notify-read").into_owned(), Launch::Chapter(*next)));
            }
            toast.buttons.push((
                t("notify-download").into_owned(),
                Launch::Save(new.chapters.clone()),
            ));
            toast.buttons.push((
                t("notify-mark-read").into_owned(),
                Launch::MarkRead(new.chapters.clone()),
            ));
            toast.expires = Some(Duration::from_secs(7 * 86_400));
            self.notify(toast, Some(new.manga));
        }
        if let Some(rest) = report.new.get(ALONE..).filter(|r| !r.is_empty()) {
            let names: Vec<_> = rest.iter().take(3).map(|n| n.title.as_str()).collect();
            let more = rest.len() - names.len();
            let body = if more == 0 {
                names.join(", ")
            } else {
                t_args(
                    "notify-new-chapters-many",
                    &[("titles", &names.join(", ")), ("count", &more.to_string())],
                )
            };
            let chapters: usize = rest.iter().map(|n| n.chapters.len()).sum();
            let mut toast = Toast::new(
                "releases",
                "others",
                t_args("notify-new-chapters", &[("count", &chapters.to_string())]),
                body,
                Launch::Updates,
            );
            toast.heading = Some(t("notify-heading-releases").into_owned());
            self.notify(toast, None);
        }
    }

    /// Show a notification, with the cover of a title beside it when it is at hand.
    pub fn notify(&self, mut toast: Toast, cover: Option<MangaId>) {
        let app = self.clone();
        self.exec().spawn(async move {
            let ctl = Ctl::new(Priority::Background).timeout(Duration::from_secs(5));
            if let Some(id) = cover
                && app.background_network()
            {
                toast.picture = app.cover_file(id, &ctl).await.ok();
            }
            if !app.settings().notifications.enabled {
                return;
            }
            let result = app
                .exec()
                .disk(&ctl, move || {
                    let toaster = sumiya_platform::Toaster::new(sumiya_platform::APP_ID)?;
                    toaster.show(&toast)
                })
                .await;
            if let Err(e) = result {
                tracing::warn!("notification: {e:#}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::{Paths, ReadingState, SourceId};
    use sumiya_library::{DueTitle, NewChapters};

    #[test]
    fn only_automatic_checks_warn_about_failed_lookups_and_only_when_requested() {
        let mut settings = NotificationSettings {
            enabled: true,
            releases: false,
            errors: true,
            ..Default::default()
        };
        let mut report = UpdateReport::default();
        let title = DueTitle {
            manga: MangaId(1),
            source: SourceId(2),
            title: "Series".into(),
        };
        let error = Error::new(ErrorKind::Network, "unreachable");
        report.failed.push((title, error.clone()));
        let partial = Ok(report);
        assert!(update_warning(&settings, true, &partial));
        assert!(update_warning(&settings, true, &Err(error)));
        assert!(!update_warning(&settings, true, &Err(Error::cancelled())));
        assert!(!update_warning(&settings, false, &partial));
        settings.errors = false;
        assert!(!update_warning(&settings, true, &partial));
        settings.enabled = false;
        settings.errors = true;
        assert!(!update_warning(&settings, true, &partial));
    }

    #[test]
    fn a_queue_error_for_one_title_does_not_skip_the_next_release() {
        let b = crate::testing::Bench::new(2);
        b.app.change_settings_here(|s| {
            s.downloads.new_chapters = true;
            s.network.offline = true;
        });
        let mut report = UpdateReport::default();
        for &manga in &b.titles {
            let chapter = b.app.library().chapters(manga).unwrap()[0].id;
            report.new.push(NewChapters {
                manga,
                title: manga.to_string(),
                chapters: vec![chapter],
            });
        }
        b.app
            .database()
            .write(|tx| {
                tx.execute("UPDATE manga SET state=?", [ReadingState::Reading.code()])?;
                tx.execute_batch(&format!(
                    "CREATE TRIGGER reject BEFORE INSERT ON download WHEN NEW.chapter={}
                     BEGIN SELECT RAISE(ABORT,'one title only'); END;",
                    report.new[0].chapters[0].0
                ))?;
                Ok(())
            })
            .unwrap();
        let failure = OnceLock::new();
        for new in &report.new {
            b.app.exec().block_on(
                b.app
                    .queue_release(new.manga, new.chapters.clone(), &failure),
            );
        }
        assert!(failure.get().is_some());
        let jobs = b.run(b.app.downloads().list()).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].chapter, report.new[1].chapters[0]);
        b.app.shutdown();
    }

    #[test]
    fn only_a_manual_update_waits_for_the_window_to_return() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(Paths::single(dir.path())).unwrap();
        app.set_away(true);
        app.exec().block_on(async {
            assert!(!app.resume_update(true).await);
            let manual = app.resume_update(false);
            tokio::pin!(manual);
            tokio::select! {
                biased;
                _ = &mut manual => panic!("the window is still hidden"),
                () = std::future::ready(()) => {}
            }
            app.set_away(false);
            assert!(manual.await);
            assert!(!app.resume_update(false).await);
        });
        app.shutdown();
    }

    #[test]
    fn a_second_update_cannot_steal_the_first_ones_stop_button() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(Paths::single(dir.path())).unwrap();
        let ctl = Ctl::new(Priority::Visible);
        let first = ctl.cancel.child_token();
        let running = Updating::claim(&app.0.updating, &first).unwrap();
        let update = || {
            app.exec()
                .block_on(app.update_library(UpdateScope::Library, &ctl))
        };
        assert_eq!(update().unwrap_err().kind(), ErrorKind::Busy);
        app.stop_update();
        assert!(first.is_cancelled() && !ctl.cancel.is_cancelled());
        drop(running);

        // A quiet command-line profile has no connection watch. Unknown must
        // allow a manual request, but the explicit offline preference still wins.
        assert_eq!(update().unwrap().checked, 0);
        app.change_settings_here(|settings| settings.network.offline = true);
        assert_eq!(update().unwrap_err().kind(), ErrorKind::Offline);
        app.shutdown();
    }
}
