//! The reader's data beyond this run: backups, other computers, other people at this one.
use crate::{App, TaskKind};
use std::path::PathBuf;
use sumiya_core::{Ctl, Priority, Result};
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
            app.library().flush_progress()?;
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
                .await?;
            app.reload_settings().await?;
            Ok(report)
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
    pub async fn import_mihon(&self, path: PathBuf) -> Result<RestoreReport> {
        let app = self.clone();
        self.run_task(TaskKind::Backup, |ctl, _| async move {
            app.backups()
                .import_mihon(path, Choice::default(), &ctl)
                .await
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
    /// Synchronise now, whatever the clock says.
    pub async fn sync_now(&self) -> Result<SyncReport> {
        let report = self.sync().run(&Ctl::new(Priority::Visible)).await?;
        self.reload_settings().await?;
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
