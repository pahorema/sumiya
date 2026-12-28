//! What Android expects of an application whose window goes away: from then on the process
//! can be ended without another word, and what other programs do to the documents goes unseen.
use crate::App;
use sumiya_core::{Ctl, Event, Priority};
use sumiya_downloads::{Control, Target};
use sumiya_platform::{
    Launch,
    activity::{self, Signal},
};

impl App {
    pub(crate) fn follow_activity(&self) {
        let shown = std::sync::Arc::new(tokio::sync::Notify::new());
        let wake = shown.clone();
        let app = self.clone();
        let listener = activity::listen(move |signal| match signal {
            Signal::Shown => {
                app.set_away(false);
                wake.notify_one();
            }
            Signal::Hidden => app.put_away(),
            Signal::DownloadsStopped => {
                if app.set_download_service(false) {
                    app.download_service_lost();
                }
            }
            Signal::DownloadAction(link) => {
                let app = app.clone();
                app.exec().clone().vital(async move {
                    let ctl = Ctl::new(Priority::Visible);
                    let action = app
                        .exec()
                        .disk(&ctl, move || Ok(Launch::from_link(&link)))
                        .await;
                    if let Ok(Some(Launch::PauseDownloads)) = action
                        && let Err(e) = app.downloads().control(Target::All, Control::Pause).await
                    {
                        tracing::warn!("pausing downloads: {e:#}");
                    }
                });
            }
            Signal::Power | Signal::Network => {}
        });
        let app = self.clone();
        self.exec().service("activity", move |stop| async move {
            let _listener = listener;
            loop {
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = shown.notified() => {}
                }
                app.resume_download_notice().await;
                app.0.folders.notify_one();
                if sumiya_i18n::set_system_languages(activity::languages())
                    && app.settings().language.is_empty()
                {
                    sumiya_i18n::set_language("");
                    app.exec().emit(Event::Settings);
                }
            }
        });
    }
    /// The window is out of sight. Android may freeze this process at any moment.
    pub fn put_away(&self) {
        // The window can report its final position after Android's own signal.
        self.save_reading_places();
        let running = self.downloads().running();
        if !self.set_away(true) {
            return;
        }
        let db = self.database().clone();
        if let Err(e) = self
            .exec()
            .disk_pool()
            .post(&Ctl::new(Priority::Background), move || {
                db.release_readers()
            })
        {
            tracing::warn!("releasing database readers: {e:#}");
        }
        if !self.download_service() {
            let app = self.clone();
            self.exec().vital(async move {
                app.pause_download_notice(running).await;
            });
        }
    }

    pub(crate) fn save_reading_places(&self) {
        self.library().checkpoint_sessions();
        let app = self.clone();
        self.exec().vital(async move {
            let library = app.library().clone();
            let written = app
                .exec()
                .disk(&Ctl::new(Priority::Visible), move || {
                    library.flush_progress()
                })
                .await;
            if let Err(e) = written {
                tracing::error!("saving the progress: {e:#}");
            }
            app.note_tracker_changes().await;
        });
    }
}
