//! Backups as a service: made on request, made by themselves, kept in number.
use crate::{
    BackupContents, BackupOptions, Choice, MihonContents, MihonExport, RestoreFiles, RestoreReport,
    SettingsSource, Step, create_backup, export_mihon, import_mihon, inspect_backup, inspect_mihon,
    native::{EXTENSION, restore_into},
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
/// A second backup in the same second must never reuse the previous safety copy.
pub(crate) fn next_path(
    folder: &Path,
    prefix: &str,
    suffix: &str,
    now: Timestamp,
) -> Result<PathBuf> {
    let base = format!("{prefix}{}", stamp(now));
    let mut path = folder.join(format!("{base}{suffix}"));
    let mut n = 1u32;
    while path.try_exists()? {
        n += 1;
        path = folder.join(format!("{base}-{n}{suffix}"));
    }
    Ok(path)
}
/// Whether a name is one that [`stamp`] makes between these two ends.
fn ours<'a>(name: &'a str, prefix: &str, suffix: &str) -> Option<(&'a str, u32)> {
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
    let count = if rest.is_empty() {
        1
    } else {
        let digits = rest.strip_prefix('-')?;
        if digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse::<u32>().ok().filter(|n| *n >= 2)?
    };
    shape.then_some((date, count))
}
fn managed(
    folder: &Path,
    prefix: &str,
    suffix: &str,
    newest: Option<&Path>,
) -> Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut found: Vec<_> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name();
            let (date, count) = ours(name.to_str()?, prefix, suffix)?;
            let path = e.path();
            // The clock may have gone back since the previous backup.
            Some((Some(path.as_path()) == newest, date.to_owned(), count, path))
        })
        .collect();
    found.sort_unstable_by(|a, b| b.cmp(a));
    Ok(found.into_iter().map(|f| f.3).collect())
}
/// Delete all but the newest files with names we gave. Everything else in the folder
/// belongs to the reader.
pub(crate) fn keep_newest(
    folder: &Path,
    prefix: &str,
    suffix: &str,
    keep: usize,
    newest: &Path,
) -> Result<()> {
    let found = managed(folder, prefix, suffix, Some(newest))?;
    if found.first().is_none_or(|path| path != newest) {
        // The new copy disappeared or could not be enumerated. Don't rotate.
        return Ok(());
    }
    remove_old(found.into_iter().skip(keep.max(1)));
    Ok(())
}
fn remove_old(paths: impl Iterator<Item = PathBuf>) {
    for path in paths {
        if let Err(e) = fs::remove_file(&path) {
            tracing::warn!("old backup not deleted: {e}");
        }
    }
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
    pub async fn restore(
        &self,
        path: PathBuf,
        choice: Choice,
        files: RestoreFiles,
        ctl: &Ctl,
        step: Option<Step>,
    ) -> Result<RestoreReport> {
        let backups = self.clone();
        let notify: Step = Arc::new(move |done, total| {
            // The first step commits all records. Pictures follow separately.
            if done == 1 {
                backups.changed();
            }
            if let Some(step) = &step {
                step(done, total);
            }
        });
        // Wait for the worker even if cancellation races the commit.
        let check = ctl.clone();
        self.work(&Ctl::new(ctl.priority()), move |i, _| {
            let mut report = RestoreReport::default();
            let result = restore_into(
                &i.db,
                &i.paths,
                &path,
                &choice,
                files,
                &check,
                Some(&notify),
                &mut report,
            );
            if report.covers > 0 || report.saved_chapters > 0 {
                i.exec.emit(Event::Library);
            }
            result.map(|()| report)
        })
        .await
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
        self.work(ctl, move |i, _| {
            let state: AutomaticBackup = i.db.get(STATE)?.unwrap_or_default();
            managed(
                &folder,
                AUTO,
                &format!(".{EXTENSION}"),
                state.path.as_deref(),
            )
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
                let suffix = format!(".{EXTENSION}");
                let target = next_path(&folder, AUTO, &suffix, now)?;
                let options = BackupOptions::default();
                create_backup(&i.db, &i.paths, &target, &options, ctl, None)?;
                if let Err(e) = keep_newest(&folder, AUTO, &suffix, keep, &target) {
                    tracing::warn!("could not list old backups: {e:#}");
                }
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
        let latest = dir.path().join("sumiya-auto-2026-01-03-000000.sumiya");
        keep_newest(dir.path(), AUTO, ".sumiya", 2, &latest).unwrap();
        assert!(
            !dir.path()
                .join("sumiya-auto-2026-01-02-000000.sumiya")
                .exists()
        );
        assert!(
            !dir.path()
                .join("sumiya-auto-2026-01-01-000000.sumiya")
                .exists()
        );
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
    fn a_failed_deletion_does_not_stop_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("old.sumiya");
        fs::write(&other, b"old").unwrap();
        remove_old([dir.path().to_owned(), other.clone()].into_iter());
        assert!(!other.exists());
    }

    #[test]
    fn a_clock_change_cannot_discard_the_newest_copy() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("sumiya-auto-2099-01-01-000000.sumiya");
        fs::write(&old, b"future").unwrap();
        let now = Timestamp(1_750_000_000);
        let first = next_path(dir.path(), AUTO, ".sumiya", now).unwrap();
        fs::write(&first, b"first").unwrap();
        let second = next_path(dir.path(), AUTO, ".sumiya", now).unwrap();
        fs::write(&second, b"second").unwrap();
        keep_newest(dir.path(), AUTO, ".sumiya", 1, &second).unwrap();
        assert_eq!(fs::read(second).unwrap(), b"second");
        assert!(!first.exists());
        assert!(!old.exists());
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
