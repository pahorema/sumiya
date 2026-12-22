//! Looking for new chapters, and telling about them.
use crate::App;
use std::{sync::PoisonError, time::Duration};
use sumiya_core::{
    CancellationToken, Ctl, Error, ErrorKind, MangaId, Priority, Result, SourceManga,
};
use sumiya_i18n::{t, t_args};
use sumiya_library::{UpdatePace, UpdateReport, UpdateScope};
use sumiya_platform::{Launch, Toast};

/// Titles that get a notification of their own; the others are counted together.
const ALONE: usize = 4;

impl App {
    /// Ask the sources for new chapters, queue those the reader wants saved, and say
    /// what was found.
    pub async fn update_library(&self, scope: UpdateScope, ctl: &Ctl) -> Result<UpdateReport> {
        if self.is_offline() {
            return Err(Error::new(ErrorKind::Offline, "no network"));
        }
        let by_itself = scope == UpdateScope::Due;
        let looked = self.update_targets(scope.clone()).await;
        let token = CancellationToken::new();
        *self
            .0
            .updating
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(token.clone());
        let inner = ctl.clone().cancel_with(token.clone());
        let work =
            self.library()
                .run_update(self.gateway().clone(), scope, UpdatePace::default(), &inner);
        let result = tokio::select! {
            result = work => result,
            // The caller left: what was found so far is already kept.
            () = ctl.cancel.cancelled() => Err(Error::cancelled()),
        };
        *self
            .0
            .updating
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        let report = result?;
        let total = looked.len() as u32;
        self.keep_report(looked, &report).await?;
        // Whoever shows the progress learns that it is over, stopped half way or not.
        self.exec().emit(sumiya_core::Event::LibraryUpdate {
            done: total,
            total,
            found: report.found(),
        });
        for new in &report.new {
            self.downloads()
                .after_update(new.manga, new.chapters.clone())
                .await?;
        }
        for (title, e) in &report.failed {
            tracing::warn!(manga = title.manga.0, "update: {e:#}");
        }
        if by_itself {
            self.tell_releases(&report);
        }
        Ok(report)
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
            if let Some(id) = cover {
                toast.picture = app.cover_file(id, &ctl).await.ok();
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
