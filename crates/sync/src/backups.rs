//! Backups as a service: made on request, made by themselves, kept in number.
use crate::{
    BackupContents, BackupOptions, Choice, MihonContents, MihonExport, RestoreFiles, RestoreReport,
    SettingsSource, Step, create_backup, export_mihon, import_mihon, inspect_backup, inspect_mihon,
    native::EXTENSION, restore_backup, verify_backup,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use sumiya_core::{Ctl, Event, Notice, Paths, Priority, Result, Timestamp};
use sumiya_database::Database;
use sumiya_exec::Exec;

const AUTO: &str = "sumiya-auto-";
const STATE: &str = "backup/auto";

/// `2026-12-21-153000`, in the time of this computer.
pub(crate) fn stamp(now: Timestamp) -> String {
    let utc = time::OffsetDateTime::from_unix_timestamp(now.0)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    let here = time::UtcOffset::local_offset_at(utc).map_or(utc, |o| utc.to_offset(o));
    format!(
        "{:04}-{:02}-{:02}-{:02}{:02}{:02}",
        here.year(),
        u8::from(here.month()),
        here.day(),
        here.hour(),
        here.minute(),
        here.second()
    )
}
/// Whether a name is one that [`stamp`] makes between these two ends.
fn ours<'a>(name: &'a str, prefix: &str, suffix: &str) -> Option<&'a str> {
    let middle = name.strip_prefix(prefix)?.strip_suffix(suffix)?;
    // A second file in the same second carries a number after the date.
    let date = middle.get(..17)?;
    let shape = date.bytes().enumerate().all(|(n, b)| {
        if matches!(n, 4 | 7 | 10) {
            b == b'-'
        } else {
            b.is_ascii_digit()
        }
    });
    let rest = &middle[17..];
    let counted = rest.is_empty()
        || rest
            .strip_prefix('-')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    (shape && counted).then_some(middle)
}
/// Delete all but the newest files with names we gave. Everything else in the folder
/// belongs to the reader.
pub(crate) fn keep_newest(
    folder: &Path,
    prefix: &str,
    suffix: &str,
    keep: usize,
) -> Result<Vec<PathBuf>> {
    let mut found: Vec<(String, PathBuf)> = fs::read_dir(folder)?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_owned();
            Some((ours(&name, prefix, suffix)?.to_owned(), e.path()))
        })
        .collect();
    found.sort_unstable_by(|a, b| b.cmp(a));
    let old: Vec<PathBuf> = found.into_iter().skip(keep.max(1)).map(|f| f.1).collect();
    for path in &old {
        fs::remove_file(path)?;
    }
    Ok(old)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutomaticBackup {
    pub last: Option<Timestamp>,
    pub path: Option<PathBuf>,
    /// Localisation key and detail, one per line.
    pub error: Option<String>,
}

struct Inner {
    exec: Exec,
    db: Database,
    paths: Paths,
    settings: SettingsSource,
}
#[derive(Clone)]
pub struct Backups(Arc<Inner>);

impl Backups {
    pub fn new(exec: Exec, db: Database, paths: Paths, settings: SettingsSource) -> Self {
        Self(Arc::new(Inner {
            exec,
            db,
            paths,
            settings,
        }))
    }
    async fn work<T: Send + 'static>(
        &self,
        ctl: &Ctl,
        f: impl FnOnce(&Inner, &Ctl) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (inner, own) = (self.0.clone(), ctl.clone());
        self.0.exec.disk(ctl, move || f(&inner, &own)).await
    }
    fn changed(&self) {
        for event in [
            Event::Library,
            Event::Categories,
            Event::Collections,
            Event::Settings,
        ] {
            self.0.exec.emit(event);
        }
    }

    /// Where backups go unless the reader says otherwise.
    pub fn folder(&self) -> PathBuf {
        (self.0.settings)()
            .backup
            .folder
            .clone()
            .unwrap_or_else(|| self.0.paths.backups())
    }
    /// A name nobody has used in that folder.
    pub fn suggest_name(&self) -> String {
        format!("sumiya-{}.{EXTENSION}", stamp(Timestamp::now()))
    }
    pub async fn create(
        &self,
        target: PathBuf,
        options: BackupOptions,
        ctl: &Ctl,
        step: Option<Step>,
    ) -> Result<BackupContents> {
        self.work(ctl, move |i, ctl| {
            create_backup(&i.db, &i.paths, &target, &options, ctl, step.as_ref())
        })
        .await
    }
    pub async fn inspect(&self, path: PathBuf, ctl: &Ctl) -> Result<BackupContents> {
        self.work(ctl, move |_, _| inspect_backup(&path)).await
    }
    pub async fn verify(&self, path: PathBuf, ctl: &Ctl) -> Result<BackupContents> {
        self.work(ctl, move |_, ctl| verify_backup(&path, ctl))
            .await
    }
    pub async fn restore(
        &self,
        path: PathBuf,
        choice: Choice,
        files: RestoreFiles,
        ctl: &Ctl,
        step: Option<Step>,
    ) -> Result<RestoreReport> {
        let report = self
            .work(ctl, move |i, ctl| {
                restore_backup(&i.db, &i.paths, &path, &choice, files, ctl, step.as_ref())
            })
            .await?;
        self.changed();
        Ok(report)
    }

    pub async fn inspect_mihon(&self, path: PathBuf, ctl: &Ctl) -> Result<MihonContents> {
        self.work(ctl, move |i, ctl| inspect_mihon(&i.db, &path, ctl))
            .await
    }
    pub async fn import_mihon(
        &self,
        path: PathBuf,
        choice: Choice,
        ctl: &Ctl,
    ) -> Result<RestoreReport> {
        let report = self
            .work(ctl, move |i, ctl| import_mihon(&i.db, &path, &choice, ctl))
            .await?;
        self.changed();
        Ok(report)
    }
    pub async fn export_mihon(&self, path: PathBuf, ctl: &Ctl) -> Result<MihonExport> {
        self.work(ctl, move |i, ctl| export_mihon(&i.db, &path, ctl))
            .await
    }

    /// Automatic backups in the folder, newest first.
    pub async fn automatic(&self, ctl: &Ctl) -> Result<Vec<PathBuf>> {
        let folder = self.folder();
        self.work(ctl, move |_, _| {
            let mut found: Vec<PathBuf> = fs::read_dir(folder)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| {
                    e.file_name()
                        .to_str()
                        .is_some_and(|n| ours(n, AUTO, &format!(".{EXTENSION}")).is_some())
                })
                .map(|e| e.path())
                .collect();
            found.sort_unstable_by(|a, b| b.cmp(a));
            Ok(found)
        })
        .await
    }
    pub async fn automatic_state(&self) -> Result<AutomaticBackup> {
        self.work(&Ctl::new(Priority::Background), |i, _| {
            Ok(i.db.get(STATE)?.unwrap_or_default())
        })
        .await
    }

    /// Make a backup if the last one is old enough, and delete the oldest beyond the
    /// number to keep. An old one is only deleted once the new one has been verified.
    pub async fn run_if_due(&self, ctl: &Ctl) -> Result<Option<PathBuf>> {
        let settings = (self.0.settings)();
        let every = i64::from(settings.backup.every_hours) * 3600;
        let state = self.automatic_state().await?;
        let now = Timestamp::now();
        // A clock set back must not stop backups for years.
        let due = state.last.is_none_or(|t| now.0 - t.0 >= every || t > now);
        if every == 0 || !due {
            return Ok(None);
        }
        let folder = self.folder();
        let keep = usize::from(settings.backup.keep);
        let result = self
            .work(ctl, move |i, ctl| {
                let base = format!("{AUTO}{}", stamp(now));
                let target = (1..100)
                    .map(|n| {
                        let count = if n == 1 {
                            String::new()
                        } else {
                            format!("-{n}")
                        };
                        folder.join(format!("{base}{count}.{EXTENSION}"))
                    })
                    .find(|p| !p.exists())
                    .unwrap_or_else(|| folder.join(format!("{base}.{EXTENSION}")));
                let options = BackupOptions::default();
                create_backup(&i.db, &i.paths, &target, &options, ctl, None)?;
                verify_backup(&target, ctl)?;
                keep_newest(&folder, AUTO, &format!(".{EXTENSION}"), keep)?;
                Ok(target)
            })
            .await;
        let next = match &result {
            Ok(path) => AutomaticBackup {
                last: Some(now),
                path: Some(path.clone()),
                error: None,
            },
            // Tried again at the next look, not at every one of them.
            Err(e) => AutomaticBackup {
                last: Some(Timestamp(now.0 - every + every.min(3600))),
                error: Some(format!("{}\n{e}", e.message_key())),
                ..state
            },
        };
        self.work(&Ctl::new(Priority::Background), move |i, _| {
            i.db.set(STATE, &next)
        })
        .await?;
        result.map(Some)
    }
    pub fn start(&self) {
        let me = self.clone();
        self.0.exec.service("backups", move |stop| async move {
            let ctl = Ctl::new(Priority::Background).cancel_with(stop.clone());
            let mut wait = Duration::from_secs(120);
            loop {
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = tokio::time::sleep(wait) => {}
                }
                wait = Duration::from_secs(600);
                if let Err(e) = me.run_if_due(&ctl).await
                    && !e.is_cancelled()
                {
                    tracing::warn!("automatic backup: {e:#}");
                    me.0.exec.emit(Event::Notice(Notice::from_error(&e)));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Shared, fill, profile, source, sql};
    use sumiya_exec::ExecConfig;

    #[test]
    fn names_and_retention() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "sumiya-auto-2026-01-01-000000.sumiya",
            "sumiya-auto-2026-01-02-000000.sumiya",
            "sumiya-auto-2026-01-02-000000-2.sumiya",
            "sumiya-auto-2026-01-03-000000.sumiya",
            "sumiya-auto-importante.sumiya",
            "sumiya-2020-01-01-000000.sumiya",
            "sumiya-auto-2020-01-01-000000.sumiya.txt",
        ] {
            fs::write(dir.path().join(name), b"").unwrap();
        }
        let gone = keep_newest(dir.path(), AUTO, ".sumiya", 2).unwrap();
        assert_eq!(gone.len(), 2);
        assert!(
            dir.path()
                .join("sumiya-auto-2026-01-03-000000.sumiya")
                .exists()
        );
        assert!(
            dir.path()
                .join("sumiya-auto-2026-01-02-000000-2.sumiya")
                .exists()
        );
        assert!(dir.path().join("sumiya-auto-importante.sumiya").exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 5);
        let now = stamp(Timestamp::now());
        assert!(
            ours(&format!("{AUTO}{now}.sumiya"), AUTO, ".sumiya").is_some(),
            "{now}"
        );
    }

    #[test]
    fn made_when_due() {
        let dir = tempfile::tempdir().unwrap();
        let db = profile(dir.path());
        fill(&db);
        let exec = Exec::new(ExecConfig::default()).unwrap();
        let settings = Shared::default();
        settings.lock().unwrap().backup.keep = 1;
        let backups = Backups::new(
            exec.clone(),
            db.clone(),
            Paths::single(dir.path()),
            source(&settings),
        );
        let ctl = Ctl::new(Priority::Background);
        exec.block_on(async {
            let first = backups.run_if_due(&ctl).await.unwrap().unwrap();
            assert!(first.starts_with(dir.path().join("backups")));
            assert_eq!(backups.run_if_due(&ctl).await.unwrap(), None);
            sql(&db, "UPDATE setting SET value=json_set(value,'$.last',json_extract(value,'$.last')-90000) WHERE key='backup/auto';");
            let second = backups.run_if_due(&ctl).await.unwrap().unwrap();
            assert_ne!(first, second);
            assert_eq!(backups.automatic(&ctl).await.unwrap(), std::slice::from_ref(&second));
            settings.lock().unwrap().backup.every_hours = 0;
            sql(&db, "DELETE FROM setting WHERE key='backup/auto';");
            assert_eq!(backups.run_if_due(&ctl).await.unwrap(), None);
        });
        exec.shutdown(Duration::from_secs(5));
    }
}
