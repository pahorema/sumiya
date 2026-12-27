//! The reader's data beyond this run: backups, other computers, other people at this one.
use crate::{App, TaskKind};
use std::{path::PathBuf, sync::Arc};
use sumiya_core::{Ctl, Event, Priority, Result};
use sumiya_sync::{
    BackupContents, BackupOptions, Backups, Choice, DeletionToken, MihonContents, MihonExport,
    Profile, Profiles, RestoreFiles, RestoreReport, SyncReport, SyncService,
};

impl App {
    pub fn backups(&self) -> &Backups {
        &self.0.backups
    }
    pub fn sync(&self) -> &SyncService {
        &self.0.sync
    }
    /// Write a backup of everything chosen, and read it again to be sure.
    pub async fn make_backup(
        &self,
        path: PathBuf,
        options: BackupOptions,
    ) -> Result<BackupContents> {
        let app = self.clone();
        self.run_task(TaskKind::Backup, |ctl, step| async move {
            app.query_with(&ctl, |library| library.flush_progress())
                .await?;
            app.backups()
                .create(path.clone(), options, &ctl, Some(step))
                .await?;
            app.backups().verify(path, &ctl).await
        })
        .await
    }
    pub async fn restore(&self, path: PathBuf, choice: Choice) -> Result<RestoreReport> {
        let app = self.clone();
        self.run_task(TaskKind::Backup, |ctl, step| async move {
            let report = app
                .backups()
                .restore(path, choice, RestoreFiles::default(), &ctl, Some(step))
                .await;
            app.after_import(report).await
        })
        .await
    }
    pub async fn look_at_backup(&self, path: PathBuf) -> Result<BackupContents> {
        self.backups()
            .inspect(path, &Ctl::new(Priority::Visible))
            .await
    }
    pub async fn look_at_mihon(&self, path: PathBuf) -> Result<MihonContents> {
        self.backups()
            .inspect_mihon(path, &Ctl::new(Priority::Visible))
            .await
    }
    pub async fn import_mihon(&self, path: PathBuf, choice: Choice) -> Result<RestoreReport> {
        let app = self.clone();
        self.run_task(TaskKind::Backup, |ctl, _| async move {
            app.backups().import_mihon(path, choice, &ctl).await
        })
        .await
    }
    pub async fn export_mihon(&self, path: PathBuf) -> Result<MihonExport> {
        let app = self.clone();
        self.run_task(TaskKind::Backup, |ctl, _| async move {
            app.backups().export_mihon(path, &ctl).await
        })
        .await
    }
    pub(crate) fn follow_sync(&self) {
        let app = self.clone();
        let bell = Arc::new(tokio::sync::Notify::new());
        let ring = bell.clone();
        let events = self
            .exec()
            .bus()
            .subscribe(Some(Arc::new(move || ring.notify_one())));
        self.exec().service("settings", move |stop| async move {
            loop {
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = bell.notified() => {}
                }
                if events.drain().contains(&Event::Sync { running: false })
                    && let Err(e) = app.reload_settings().await
                {
                    tracing::warn!("reading settings after sync: {e:#}");
                }
            }
        });
    }
    /// Synchronise now, whatever the clock says.
    pub async fn sync_now(&self) -> Result<SyncReport> {
        let report = self.sync().run(&Ctl::new(Priority::Visible)).await;
        self.after_import(report).await
    }

    // Records can commit before a later file or group fails.
    async fn after_import<T>(&self, report: Result<T>) -> Result<T> {
        let reloaded = self.reload_settings().await;
        let report = report?;
        reloaded?;
        Ok(report)
    }

    async fn with_profiles<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Profiles) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let app = self.clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || f(&app.0.profiles))
            .await
    }
    /// Every profile, and the one in use.
    pub async fn profiles(&self) -> Result<(Vec<Profile>, Profile)> {
        self.with_profiles(|p| Ok((p.list()?, p.current()?))).await
    }
    pub async fn create_profile(&self, name: String) -> Result<Profile> {
        self.with_profiles(move |p| p.create(&name)).await
    }
    pub async fn rename_profile(&self, id: String, name: String) -> Result<()> {
        self.with_profiles(move |p| p.rename(&id, &name)).await
    }
    /// Choose the profile to open. It takes effect when the application starts again.
    pub async fn choose_profile(&self, id: String) -> Result<()> {
        self.with_profiles(move |p| p.switch(&id).map(drop)).await
    }
    /// What would be lost, and the permission to lose it, good for a few minutes.
    pub async fn ask_delete_profile(&self, id: String) -> Result<DeletionToken> {
        self.with_profiles(move |p| p.ask_delete(&id)).await
    }
    pub async fn delete_profile(&self, token: DeletionToken) -> Result<()> {
        self.with_profiles(move |p| p.delete(&token)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Rule, testing::Bench};
    use std::{sync::mpsc, time::Duration};
    use sumiya_core::{ErrorKind, Paths, Picture};
    use sumiya_database::rusqlite::functions::FunctionFlags;

    #[test]
    fn a_cover_that_cannot_be_restored_does_not_hide_the_committed_records() {
        let source = Bench::new(1);
        let image = Picture::solid(16, 24, [80, 20, 10, 255]).unwrap();
        let png = crate::reading::png(&image).unwrap();
        source
            .run(source.app.set_cover(source.titles[0], png))
            .unwrap();
        let mut incoming = source.app.database().settings().unwrap();
        incoming.library.start_home = !incoming.library.start_home;
        source.app.database().save_settings(&incoming).unwrap();
        let file = source.app.paths().backups().join("library.sumiya");
        let options = BackupOptions {
            covers: true,
            ..Default::default()
        };
        source
            .run(source.app.make_backup(file.clone(), options))
            .unwrap();
        source.app.shutdown();

        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(Paths::single(dir.path())).unwrap();
        std::fs::create_dir_all(app.paths().covers()).unwrap();
        std::fs::write(app.paths().covers().join("custom"), b"occupied").unwrap();
        let events = app.exec().bus().subscribe(None);
        let choice = Choice {
            rule: Rule::Replace,
            ..Default::default()
        };
        assert!(app.exec().block_on(app.restore(file, choice)).is_err());
        assert_eq!(app.settings().library, incoming.library);
        assert!(events.drain().contains(&Event::Library));
        app.shutdown();
    }

    fn fail_edit(app: &App) {
        let (tell, attempted) = mpsc::channel();
        app.database()
            .write(|tx| {
                tx.create_scalar_function("attempt", 0, FunctionFlags::SQLITE_UTF8, move |_| {
                    let _ = tell.send(());
                    Ok(true)
                })?;
                tx.execute_batch(
                    "CREATE TEMP TRIGGER fail_edit BEFORE INSERT ON setting
                     WHEN NEW.key='settings' AND attempt()
                     BEGIN SELECT RAISE(ABORT,'disk full'); END;",
                )?;
                Ok(())
            })
            .unwrap();
        app.change_settings(|s| s.network.offline = true);
        attempted.recv_timeout(Duration::from_secs(3)).unwrap();
        app.database()
            .write(|tx| {
                tx.execute_batch("DROP TRIGGER fail_edit")?;
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn reloading_after_a_failed_save_keeps_both_local_and_incoming_settings() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(Paths::single(dir.path())).unwrap();
        fail_edit(&app);
        let mut incoming = app.database().settings().unwrap();
        incoming.library.start_home = !incoming.library.start_home;
        app.database().save_settings(&incoming).unwrap();
        app.exec().block_on(app.reload_settings()).unwrap();
        incoming.network.offline = true;
        assert_eq!(*app.settings(), incoming);
        assert_eq!(app.database().settings().unwrap(), incoming);
        app.shutdown();
    }

    #[test]
    fn closing_retries_a_failed_save_but_leaves_temporary_settings_alone() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(Paths::single(dir.path())).unwrap();
        let mut expected = app.database().settings().unwrap();
        fail_edit(&app);
        app.change_settings_here(|s| s.library.start_home = !s.library.start_home);
        app.shutdown();
        expected.network.offline = true;
        assert_eq!(app.database().settings().unwrap(), expected);
    }

    #[test]
    fn settings_from_a_background_round_survive_the_next_edit() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open(Paths::single(dir.path())).unwrap();
        let mut incoming = app.database().settings().unwrap();
        incoming.library.start_home = !incoming.library.start_home;
        app.database().save_settings(&incoming).unwrap();
        let bell = Arc::new(tokio::sync::Notify::new());
        let ring = bell.clone();
        let events = app
            .exec()
            .bus()
            .subscribe(Some(Arc::new(move || ring.notify_one())));
        app.exec().emit(Event::Sync { running: false });
        app.exec().block_on(async {
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    bell.notified().await;
                    if events.drain().contains(&Event::Settings) && *app.settings() == incoming {
                        break;
                    }
                }
            })
            .await
            .unwrap();
        });
        app.change_settings(|s| s.network.offline = true);
        app.shutdown();
        incoming.network.offline = true;
        assert_eq!(app.database().settings().unwrap(), incoming);
    }

    #[test]
    fn a_failed_round_still_applies_committed_settings_without_writing_back() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(Paths::single(dir.path())).unwrap();
        let mut incoming = app.database().settings().unwrap();
        incoming.library.start_home = !incoming.library.start_home;
        let mut document = serde_json::to_value(&incoming).unwrap();
        document["future"] = true.into();
        app.database().set("settings", &document).unwrap();
        let error = app.exec().block_on(app.sync_now()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Invalid);
        assert_eq!(*app.settings(), incoming);
        let events = app.exec().bus().subscribe(None);
        app.exec().block_on(app.reload_settings()).unwrap();
        assert!(!events.drain().contains(&Event::Settings));
        app.shutdown();
        let saved: Option<serde_json::Value> = app.database().get("settings").unwrap();
        assert_eq!(saved, Some(document));
    }

    #[test]
    fn local_edits_waiting_to_be_saved_keep_other_incoming_sections() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(Paths::single(dir.path())).unwrap();
        let turn = app.0.saving.lock().unwrap();
        let mut incoming = app.database().settings().unwrap();
        incoming.library.start_home = !incoming.library.start_home;
        app.database().save_settings(&incoming).unwrap();
        app.change_settings(|s| s.network.offline = true);
        drop(turn);
        app.exec().block_on(app.reload_settings()).unwrap();
        app.shutdown();
        incoming.network.offline = true;
        assert_eq!(*app.settings(), incoming);
        assert_eq!(app.database().settings().unwrap(), incoming);
    }
}
