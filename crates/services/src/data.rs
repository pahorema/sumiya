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
            app.backups().create(path, options, &ctl, Some(step)).await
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
            let restored = app.after_import(report).await?;
            if restored.chapters > 0
                && let Err(e) = app.check_restored_books(&ctl).await
                && !e.is_cancelled()
            {
                tracing::warn!("checking restored books: {e:#}");
            }
            Ok(restored)
        })
        .await
    }
    async fn check_restored_books(&self, ctl: &Ctl) -> Result<()> {
        // The folder watcher may not be due for another half hour. A
        // restored book has no local timestamp until we look at it here.
        let db = self.database().clone();
        let check = ctl.clone();
        let single = self.exec().disk(ctl, move || {
            let paths = db.read(|db| {
                Ok(db.prepare(
                    "SELECT f.path,f.chapter FROM local_file f JOIN chapter c ON c.id=f.chapter
                     WHERE f.root IS NULL AND f.modified=? AND c.offline")?
                    .query_map([sumiya_sync::UNCHECKED_FILE], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                    .collect::<sumiya_database::rusqlite::Result<Vec<_>>>()?)
            })?;
            let mut checked = Vec::new();
            for (name, id) in paths {
                check.check()?;
                let path = std::path::Path::new(&name);
                let modified = match sumiya_files::meta(path) {
                    Ok(meta) => Some(meta.modified),
                    // A provider can be away. Only a local disk can confirm a loss.
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound
                        && sumiya_files::documents(path).is_none() => None,
                    Err(_) => continue,
                };
                checked.push((name, id, modified));
            }
            if checked.is_empty() {
                return Ok(false);
            }
            db.write(|tx| {
                let mut changed = false;
                for (path, id, modified) in &checked {
                    if tx.prepare_cached(
                        "UPDATE local_file SET missing=?1 IS NULL,modified=coalesce(?1,0)
                         WHERE path=?2 AND chapter=?3 AND root IS NULL AND modified=?4")?
                        .execute(sumiya_database::params![modified,path,id,sumiya_sync::UNCHECKED_FILE])? > 0
                        && modified.is_none()
                    {
                        tx.prepare_cached("UPDATE chapter SET offline=0 WHERE id=?")?.execute([id])?;
                        changed = true;
                    }
                }
                Ok(changed)
            })
        }).await;
        if matches!(single, Ok(true)) {
            self.exec().emit(Event::Library);
        }
        let folders = self.scan_folders(ctl).await;
        single?;
        folders.map(drop)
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
        let events =
            self.exec()
                .bus()
                .subscribe_to(Some(Arc::new(move || ring.notify_one())), |event| {
                    matches!(event, Event::Sync { running: false })
                        || cfg!(target_os = "android") && matches!(event, Event::Settings)
                });
        self.exec().service("settings", move |stop| async move {
            #[cfg(target_os = "android")]
            let mut previous = app.settings();
            #[cfg(target_os = "android")]
            if let Err(e) = app.release_unused(None).await {
                tracing::warn!("checking saved folder permissions: {e:#}");
            }
            loop {
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = bell.notified() => {}
                    () = app.downloads().retired_folder(), if cfg!(target_os = "android") => {
                        if let Err(e) = app.release_unused(None).await {
                            tracing::warn!("checking old download folders: {e:#}");
                        }
                        continue;
                    }
                }
                let received = events.drain();
                #[cfg(target_os = "android")]
                if received.contains(&Event::Settings) {
                    let now = app.settings();
                    for (before, after) in [
                        (previous.backup.folder.as_ref(), now.backup.folder.as_ref()),
                        (
                            previous.downloads.folder.as_ref(),
                            now.downloads.folder.as_ref(),
                        ),
                    ] {
                        if let Some(folder) = before.filter(|_| before != after) {
                            app.release_folder(folder.clone());
                        }
                    }
                    if previous.backup.sync_target != now.backup.sync_target
                        && let Some(place) = &previous.backup.sync_target
                    {
                        app.release_folder(PathBuf::from(place));
                    }
                    previous = now;
                }
                if received.contains(&Event::Sync { running: false })
                    && let Err(e) = app.reload_settings().await
                {
                    tracing::warn!("reading settings after sync: {e:#}");
                }
            }
        });
    }
    /// Synchronise now, whatever the clock says.
    pub async fn sync_now(&self) -> Result<SyncReport> {
        let ctl = Ctl::new(Priority::Visible).cancel_with(self.exec().stopping().child_token());
        let report = self.sync().run(&ctl).await;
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
        self.with_profiles(move |p| {
            p.delete(&token)?;
            #[cfg(target_os = "android")]
            if let Err(e) = sumiya_platform::activity::disable_shortcuts(
                &token.profile.id,
                &sumiya_i18n::t("profile-deleted"),
            ) {
                tracing::warn!("disabling shortcuts: {e:#}");
            }
            Ok(())
        })
        .await?;
        #[cfg(target_os = "android")]
        if let Err(e) = self.release_unused(None).await {
            tracing::warn!("checking deleted profile's folders: {e:#}");
        }
        Ok(())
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

    #[test]
    fn restoring_checks_single_books_and_rescans_folders_already_followed_here() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("books");
        std::fs::create_dir(&root).unwrap();
        let single = dir.path().join("single.cbz");
        let gone = dir.path().join("gone.cbz");
        std::fs::write(&single, b"still here").unwrap();
        let a = App::open_quietly(Paths::single(dir.path().join("a"))).unwrap();
        a.library().add_root(&root).unwrap();
        a.database().write(|tx| {
            for path in [&single, &gone] {
                let name = path.to_str().unwrap();
                tx.execute("INSERT INTO manga(package,source,url,title,favorite) VALUES('local',0,?,'one',1)",[name])?;
                tx.execute("INSERT INTO chapter(manga,url,position,title,offline,progress) VALUES(last_insert_rowid(),?,0,'one',1,5)",[name])?;
            }
            Ok(())
        }).unwrap();
        let file = dir.path().join("books.sumiya");
        a.exec()
            .block_on(a.make_backup(file.clone(), BackupOptions::default()))
            .unwrap();
        a.shutdown();
        let b = App::open_quietly(Paths::single(dir.path().join("b"))).unwrap();
        b.library().add_root(&root).unwrap();
        let result = b
            .exec()
            .block_on(b.restore(file, Choice::default()))
            .unwrap();
        assert_eq!(result.folders, 0);
        let roots = b.library().roots().unwrap();
        assert!(roots[0].enabled && roots[0].scanned.is_some());
        b.database().read(|db| {
            for (path, present) in [(single,true),(gone,false)] {
                let state = db.query_row("SELECT c.offline,f.missing,c.progress FROM local_file f JOIN chapter c ON c.id=f.chapter WHERE path=?",
                    [path.to_str().unwrap()], |r| Ok((r.get::<_,bool>(0)?,r.get::<_,bool>(1)?,r.get::<_,i64>(2)?)))?;
                assert_eq!(state, (present,!present,5));
            }
            Ok(())
        }).unwrap();
        assert_eq!(b.library().forget_missing().unwrap(), 0);
        b.database()
            .read(|db| {
                assert!(
                    !db.prepare("SELECT 1 FROM local_file WHERE modified=?")?
                        .exists([sumiya_sync::UNCHECKED_FILE])?
                );
                Ok(())
            })
            .unwrap();
        b.shutdown();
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
