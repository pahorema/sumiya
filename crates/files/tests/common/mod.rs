use std::{
    collections::HashMap,
    fs::File,
    io::{self, ErrorKind, Seek, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use sumiya_files::{Documents, Entry, Kind, Meta};

pub const ROOT: &str = "/documents/b8ec/Drive";

/// No sizes, no timestamps. Only a descriptor returned by open has a real length.
#[derive(Default)]
pub struct Drive {
    pub items: HashMap<PathBuf, Option<Vec<u8>>>,
    pub absent: bool,
    pub truncate: bool,
    pub rename: bool,
    pub free: Option<u64>,
    pub interrupted: bool,
    pub slow: bool,
    pub opens: usize,
    pub sibling_on_upload: Option<PathBuf>,
    pub listing_error: bool,
    pub cut_upload: bool,
    pub late_create: Option<PathBuf>,
    pub delay_create: bool,
    pub timed_out_after: bool,
    pub delay_rename: bool,
    pub pending: Option<(PathBuf, PathBuf)>,
    pub on_rename: Option<Box<dyn FnOnce() + Send>>,
    pub on_create: Option<Box<dyn FnOnce() + Send>>,
    pub releases: usize,
    pub fail_meta_once: Option<PathBuf>,
    pub duplicate: Option<PathBuf>,
    pub away_root: Option<PathBuf>,
    pub race_removal: bool,
    pub panic_release: bool,
    pub on_open: Option<Box<dyn FnOnce() + Send>>,
    pub cancel_create: bool,
    pub on_retain: Option<Box<dyn FnOnce() + Send>>,
}
struct Cloud(Arc<Mutex<Drive>>, tempfile::TempDir);

pub fn provide() -> Arc<Mutex<Drive>> {
    let state = Arc::new(Mutex::new(Drive::default()));
    state.lock().unwrap().items.insert(ROOT.into(), None);
    sumiya_files::provide(Box::new(Cloud(state.clone(), tempfile::tempdir().unwrap())));
    state
}

fn describe(bytes: &Option<Vec<u8>>) -> Meta {
    Meta {
        kind: if bytes.is_some() {
            Kind::File
        } else {
            Kind::Folder
        },
        ..Meta::default()
    }
}
impl Cloud {
    fn ready(&self) -> io::Result<std::sync::MutexGuard<'_, Drive>> {
        if sumiya_core::Ctl::job_cancelled() {
            return Err(ErrorKind::ConnectionAborted.into());
        }
        let drive = self.0.lock().unwrap();
        if drive.absent {
            return Err(ErrorKind::PermissionDenied.into());
        }
        if drive.slow {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        Ok(drive)
    }
}
impl Documents for Cloud {
    fn meta(&self, path: &Path) -> io::Result<Meta> {
        let mut drive = self.ready()?;
        if drive.duplicate.as_deref() == Some(path) {
            return Err(ErrorKind::InvalidInput.into());
        }
        if drive
            .away_root
            .as_ref()
            .is_some_and(|root| path.starts_with(root))
        {
            return Err(ErrorKind::PermissionDenied.into());
        }
        if drive.fail_meta_once.as_deref() == Some(path) {
            drive.fail_meta_once = None;
            return Err(ErrorKind::TimedOut.into());
        }
        drive
            .items
            .get(path)
            .map(describe)
            .ok_or_else(|| ErrorKind::NotFound.into())
    }
    fn list(&self, folder: &Path) -> io::Result<Vec<Entry>> {
        if self.ready()?.listing_error {
            return Err(ErrorKind::TimedOut.into());
        }
        if !self.meta(folder)?.is_dir() {
            return Err(ErrorKind::NotADirectory.into());
        }
        let drive = self.ready()?;
        let rows = drive
            .items
            .iter()
            .filter(|(p, _)| p.parent() == Some(folder))
            .flat_map(|(p, raw)| {
                let entry = Entry {
                    name: p.file_name().unwrap().to_string_lossy().into_owned(),
                    meta: describe(raw),
                };
                let duplicate =
                    (drive.duplicate.as_ref() == Some(p)).then(|| ("other", entry.clone()));
                std::iter::once(("first", entry)).chain(duplicate)
            });
        Ok(sumiya_files::document_index(rows).1)
    }
    fn open(&self, path: &Path) -> io::Result<(File, Meta)> {
        self.meta(path)?;
        let opened = self.ready()?.on_open.take();
        if let Some(opened) = opened {
            opened();
        }
        let mut drive = self.ready()?;
        drive.opens += 1;
        let data = drive.items.get(path).ok_or(ErrorKind::NotFound)?;
        let mut file = tempfile::tempfile()?;
        file.write_all(data.as_ref().ok_or(ErrorKind::IsADirectory)?)?;
        file.rewind()?;
        Ok((file, describe(data)))
    }
    fn scratch(&self) -> io::Result<PathBuf> {
        Ok(self.1.path().to_owned())
    }
    fn create(&self, path: &Path, source: Option<&Path>) -> io::Result<()> {
        let mut drive = self.ready()?;
        if drive.items.contains_key(path) {
            return Err(ErrorKind::AlreadyExists.into());
        }
        if !drive
            .items
            .get(path.parent().unwrap())
            .is_some_and(Option::is_none)
        {
            return Err(ErrorKind::NotFound.into());
        }
        if std::mem::take(&mut drive.cancel_create) {
            drive.late_create = Some(path.to_owned());
            return Err(ErrorKind::ConnectionAborted.into());
        }
        if std::mem::take(&mut drive.delay_create) {
            drive.late_create = Some(path.to_owned());
            return Err(ErrorKind::TimedOut.into());
        }
        let mut data = source.map(std::fs::read).transpose()?;
        if let Some(other) = drive.sibling_on_upload.take() {
            drive.items.insert(other, Some(b"another device".to_vec()));
        }
        if drive.truncate
            && let Some(data) = &mut data
        {
            data.truncate(data.len() / 2);
        }
        drive.items.insert(path.to_owned(), data);
        if drive.cut_upload && source.is_some() {
            drive.absent = true;
            return Err(ErrorKind::TimedOut.into());
        }
        if let Some(created) = drive.on_create.take() {
            drop(drive);
            created();
            return Err(ErrorKind::TimedOut.into());
        }
        Ok(())
    }
    fn rename(&self, path: &Path, target: &Path) -> io::Result<()> {
        let mut drive = self.ready()?;
        if drive.interrupted && path.extension().is_some_and(|s| s == "part") {
            drive.absent = true;
            return Err(ErrorKind::TimedOut.into());
        }
        if drive.items.contains_key(target) {
            return Err(ErrorKind::AlreadyExists.into());
        }
        if drive.race_removal {
            drive.pending = Some((path.to_owned(), target.to_owned()));
            return Err(ErrorKind::TimedOut.into());
        }
        if std::mem::take(&mut drive.delay_rename) {
            drive.pending = Some((path.to_owned(), target.to_owned()));
            return Err(ErrorKind::TimedOut.into());
        }
        let file = drive.items.remove(path).ok_or(ErrorKind::NotFound)?;
        let name = if drive.rename {
            target.with_extension("(1)")
        } else {
            target.to_owned()
        };
        drive.items.insert(name, file);
        if std::mem::take(&mut drive.timed_out_after) {
            return Err(ErrorKind::TimedOut.into());
        }
        if let Some(renamed) = drive.on_rename.take() {
            drop(drive);
            renamed();
        }
        Ok(())
    }
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        let mut drive = self.ready()?;
        if drive.race_removal
            && let Some((source, target)) = drive.pending.take()
        {
            assert_eq!(source, path);
            drive.race_removal = false;
            let file = drive.items.remove(path).unwrap();
            drive.items.insert(target, file);
            return Err(ErrorKind::TimedOut.into());
        }
        drive
            .items
            .remove(path)
            .map(drop)
            .ok_or_else(|| ErrorKind::NotFound.into())
    }
    fn pending(&self, path: &Path) -> io::Result<bool> {
        Ok(self
            .ready()?
            .pending
            .as_ref()
            .is_some_and(|(source, _)| source == path))
    }
    fn release(&self, _: &Path, _: bool) -> io::Result<()> {
        let panic = std::mem::take(&mut self.ready()?.panic_release);
        assert!(!panic, "provider crashed while releasing");
        self.ready()?.releases += 1;
        Ok(())
    }
    fn writable(&self, path: &Path) -> io::Result<Option<u64>> {
        let drive = self.ready()?;
        if drive
            .away_root
            .as_ref()
            .is_some_and(|root| path.starts_with(root))
        {
            return Err(ErrorKind::PermissionDenied.into());
        }
        Ok(drive.free)
    }
    fn retain_read(&self, _: &Path) -> io::Result<()> {
        let hook = self.ready()?.on_retain.take();
        if let Some(hook) = hook {
            hook();
        }
        self.ready().map(drop)
    }
    fn retain_write(&self, path: &Path) -> io::Result<()> {
        self.retain_read(path)
    }
}
