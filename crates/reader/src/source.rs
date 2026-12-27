//! One file read by several threads at once.
//!
//! Every read names its own position, so nobody shares a cursor. A few handles stay
//! open for the next reader; when the drive goes away they are dropped, and the next
//! read opens the file again and makes sure it is still the same one.
use crate::limits::IDLE_HANDLES;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use sumiya_core::{Error, ErrorKind, Result, ensure};
use sumiya_files::{self as files, Meta};

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Tells whether a file or a folder is still the one that was looked at before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Stamp {
    /// Listed bytes, zero if unknown. For a folder, those of its pages together.
    pub size: u64,
    /// Milliseconds since the Unix epoch. For a folder, its newest time mixed with page names.
    pub modified: i64,
}
impl Stamp {
    pub(crate) fn of(meta: &Meta) -> Self {
        Self {
            size: meta.size,
            modified: meta.modified,
        }
    }
}

/// Codes of the system that mean the drive or the server went away, not the file.
#[cfg(not(windows))]
fn drive_gone(e: &io::Error) -> bool {
    // no such device or address, no such device, network down, unreachable, aborted, reset,
    // not connected, timeout, host down, no route, stale handle, remote error, no medium
    const GONE: [i32; 13] = [6, 19, 100, 101, 103, 104, 107, 110, 112, 113, 116, 121, 123];
    e.raw_os_error().is_some_and(|code| GONE.contains(&code))
}
#[cfg(windows)]
fn drive_gone(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        // not ready, bad network path, device gone, network error, name deleted, bad share,
        // timeout, unreachable network, host and port, connection aborted, no logon server
        Some(
            21 | 53
                | 55
                | 59
                | 64
                | 67
                | 121
                | 433
                | 1167
                | 1222
                | 1231
                | 1232
                | 1234
                | 1236
                | 1311
        )
    )
}
/// Whether anything answers at the start of this path: a drive, a share.
#[cfg(windows)]
pub(crate) fn drive_answers(path: &Path) -> bool {
    path.ancestors()
        .last()
        .is_none_or(|root| root.as_os_str().is_empty() || root.exists())
}
/// Whether the drive or the share below which this path is has been mounted. Its place may
/// be there without it, and is then empty.
#[cfg(not(windows))]
pub(crate) fn drive_answers(path: &Path) -> bool {
    volume(path)
        .is_none_or(|root| std::fs::read_dir(root).is_ok_and(|mut inside| inside.next().is_some()))
}
/// Where the desktop and people put what can be taken away. Everything else is always there.
#[cfg(not(windows))]
fn volume(path: &Path) -> Option<&Path> {
    // How many names below each place belong to the drive itself.
    const PLACES: [(&str, usize); 4] = [
        ("/run/media", 2),
        ("/run/user", 3),
        ("/media", 1),
        ("/mnt", 1),
    ];
    let (place, below) = PLACES.iter().find(|(place, _)| path.starts_with(place))?;
    let deep = Path::new(place).components().count() + below;
    let whole = path.components().count();
    let found = path.ancestors().nth(whole.checked_sub(deep)?)?;
    // Some desktops have a folder for each person here too.
    let own = std::env::var_os("USER").is_some_and(|user| found.file_name() == Some(&user));
    if *place == "/media" && own {
        return path.ancestors().nth(whole.checked_sub(deep + 1)?);
    }
    Some(found)
}
/// Explain a failure to reach `path` in terms the reader can act on.
pub(crate) fn unreachable(path: &Path, e: io::Error) -> Error {
    let shown = files::shown(path);
    if drive_gone(&e) || (e.kind() == io::ErrorKind::NotFound && !drive_answers(path)) {
        Error::from_cause(ErrorKind::Storage, e)
            .key("error-book-unreachable")
            .arg("path", shown.display())
    } else if e.kind() == io::ErrorKind::NotFound {
        Error::from(e)
            .key("error-book-missing")
            .arg("path", shown.display())
    } else {
        Error::from(e)
    }
}

/// Bytes that do not come from a path: Explorer hands over a stream. Several threads may
/// ask at once.
pub trait ReadAt: Send + Sync {
    /// Fewer bytes than asked mean the end.
    fn read_at(&self, at: u64, buf: &mut [u8]) -> io::Result<usize>;
}
struct Stream(Box<dyn ReadAt>);
impl std::fmt::Debug for Stream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Stream")
    }
}

#[derive(Debug)]
pub(crate) struct Source {
    path: PathBuf,
    stamp: Stamp,
    /// The length for reads and seeks, even if it was missing from the listing.
    size: u64,
    idle: Mutex<Vec<File>>,
    stream: Option<Stream>,
}
impl Source {
    fn file(path: &Path) -> io::Result<(File, Stamp, u64)> {
        let (file, meta) = files::open(path)?;
        let size = if meta.size == 0 {
            file.metadata()?.len()
        } else {
            meta.size
        };
        Ok((file, Stamp::of(&meta), size))
    }
    pub fn open(path: &Path) -> Result<Arc<Self>> {
        let (file, stamp, size) = Self::file(path).map_err(|e| unreachable(path, e))?;
        Ok(Arc::new(Self {
            path: path.to_path_buf(),
            stamp,
            size,
            idle: Mutex::new(vec![file]),
            stream: None,
        }))
    }
    pub fn stream(name: &Path, size: u64, stream: impl ReadAt + 'static) -> Arc<Self> {
        Arc::new(Self {
            path: name.to_path_buf(),
            stamp: Stamp { size, modified: 0 },
            size,
            idle: Mutex::default(),
            stream: Some(Stream(Box::new(stream))),
        })
    }
    /// A file already known. Only a missing length needs a handle before the first read.
    pub fn known(path: &Path, stamp: Stamp) -> Result<Arc<Self>> {
        if stamp.size == 0 {
            return Self::open(path);
        }
        Ok(Arc::new(Self {
            path: path.to_path_buf(),
            stamp,
            size: stamp.size,
            idle: Mutex::default(),
            stream: None,
        }))
    }
    pub fn stamp(&self) -> Stamp {
        self.stamp
    }
    /// Whether there is a path to look at, and not somebody else's stream.
    pub fn is_file(&self) -> bool {
        self.stream.is_none()
    }
    pub fn size(&self) -> u64 {
        self.size
    }

    fn handle(&self) -> io::Result<File> {
        if let Some(file) = lock(&self.idle).pop() {
            return Ok(file);
        }
        let (file, stamp, size) = Self::file(&self.path)?;
        if stamp != self.stamp || size != self.size {
            return Err(io::Error::other(Changed));
        }
        Ok(file)
    }
    /// Fill `buf` from `at`, stopping early only at the end of the file.
    pub fn read_at(&self, at: u64, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(Stream(stream)) = &self.stream {
            return stream.read_at(at, buf);
        }
        let mut second = false;
        loop {
            let file = self.handle()?;
            match fill(&file, at, buf) {
                Ok(n) => {
                    let mut idle = lock(&self.idle);
                    if idle.len() < IDLE_HANDLES {
                        idle.push(file);
                    }
                    return Ok(n);
                }
                Err(e) if second => return Err(e),
                Err(_) => {
                    // A share that came back needs new handles.
                    lock(&self.idle).clear();
                    second = true;
                }
            }
        }
    }
    /// Up to `len` bytes from `at`; fewer at the end of the file.
    pub fn bytes(&self, at: u64, len: usize) -> Result<Vec<u8>> {
        let mut out = vec![0; len];
        let n = self.read_at(at, &mut out).map_err(|e| self.explain(e))?;
        out.truncate(n);
        Ok(out)
    }
    pub fn exactly(&self, at: u64, len: usize) -> Result<Vec<u8>> {
        let out = self.bytes(at, len)?;
        ensure!(
            out.len() == len,
            Corrupt,
            "the file ends inside a page at {at}"
        );
        Ok(out)
    }
    pub fn explain(&self, e: io::Error) -> Error {
        if e.get_ref().is_some_and(|inner| inner.is::<Changed>()) {
            Error::from_cause(ErrorKind::Conflict, e).key("error-book-changed")
        } else if self.is_file() {
            unreachable(&self.path, e)
        } else {
            Error::from(e)
        }
    }
}

/// Read from a place without disturbing the others who read the same file.
fn read_there(file: &File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    #[cfg(windows)]
    return std::os::windows::fs::FileExt::seek_read(file, buf, at);
    #[cfg(not(windows))]
    return std::os::unix::fs::FileExt::read_at(file, buf, at);
}
fn fill(file: &File, at: u64, buf: &mut [u8]) -> io::Result<usize> {
    let mut done = 0;
    while done < buf.len() {
        match read_there(file, &mut buf[done..], at + done as u64) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}

#[derive(Debug)]
struct Changed;
impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the file changed since it was opened")
    }
}
impl std::error::Error for Changed {}

const WINDOW: usize = 4 << 10;
const WINDOW_MAX: usize = 256 << 10;

/// A cursor over a [`Source`] for parsers that want `Read + Seek`. It reads ahead a
/// little, more when it is read straight through, and a seek does not lose what was
/// read, so walking the headers of an archive costs few system calls.
#[derive(Debug)]
pub(crate) struct Cursor {
    source: Arc<Source>,
    at: u64,
    window: Vec<u8>,
    window_at: u64,
    step: usize,
}
impl Cursor {
    pub fn new(source: &Arc<Source>) -> Self {
        Self {
            source: source.clone(),
            at: 0,
            window: Vec::new(),
            window_at: 0,
            step: WINDOW,
        }
    }
}
impl Read for Cursor {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let end = self.window_at + self.window.len() as u64;
        if !(self.window_at..end).contains(&self.at) {
            if buf.len() >= WINDOW_MAX {
                let n = self.source.read_at(self.at, buf)?;
                self.at += n as u64;
                return Ok(n);
            }
            self.step = if self.at == end && !self.window.is_empty() {
                (self.step * 2).min(WINDOW_MAX)
            } else {
                WINDOW
            };
            let left = self.source.size().saturating_sub(self.at);
            let len = usize::try_from(left).map_or(self.step, |left| left.min(self.step));
            let mut window = std::mem::take(&mut self.window);
            window.resize(len, 0);
            let n = self.source.read_at(self.at, &mut window)?;
            window.truncate(n);
            self.window = window;
            self.window_at = self.at;
        }
        let from = (self.at - self.window_at) as usize;
        let ready = self.window.get(from..).unwrap_or_default();
        let n = ready.len().min(buf.len());
        buf[..n].copy_from_slice(&ready[..n]);
        self.at += n as u64;
        Ok(n)
    }
}
impl Seek for Cursor {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(d) => self.source.size().checked_add_signed(d),
            SeekFrom::Current(d) => self.at.checked_add_signed(d),
        };
        self.at = at.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn sample(len: usize) -> (tempfile::TempDir, PathBuf, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dati.bin");
        let data: Vec<u8> = (0..len).map(|i| (i * 7 + i / 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        (dir, path, data)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]
        #[test]
        fn behaves_like_a_cursor_in_memory(
            steps in proptest::collection::vec((0..3u8, 0..700_000i64, 1..300_000usize), 1..30)
        ) {
            let (_dir, path, data) = sample(600_000);
            let mut ours = Cursor::new(&Source::open(&path).unwrap());
            let mut theirs = io::Cursor::new(&data);
            for (kind, offset, len) in steps {
                let to = match kind {
                    0 => SeekFrom::Start(offset as u64),
                    1 => SeekFrom::End(-offset),
                    _ => SeekFrom::Current(offset / 2 - 100_000),
                };
                prop_assert_eq!(ours.seek(to).ok(), theirs.seek(to).ok());
                let (mut a, mut b) = (Vec::new(), Vec::new());
                ours.by_ref().take(len as u64).read_to_end(&mut a).unwrap();
                theirs.by_ref().take(len as u64).read_to_end(&mut b).unwrap();
                prop_assert!(a == b);
            }
        }
    }

    #[test]
    fn many_threads_share_few_handles() {
        let (_dir, path, data) = sample(1 << 20);
        let source = Source::open(&path).unwrap();
        std::thread::scope(|s| {
            for t in 0..12 {
                let (source, data) = (&source, &data);
                s.spawn(move || {
                    for i in 0..50 {
                        let at = (t * 7919 + i * 104_729) % (data.len() - 5000);
                        assert_eq!(
                            source.exactly(at as u64, 5000).unwrap(),
                            data[at..at + 5000]
                        );
                    }
                });
            }
        });
        assert!(lock(&source.idle).len() <= IDLE_HANDLES);
        assert_eq!(source.bytes(data.len() as u64 - 3, 10).unwrap().len(), 3);
        assert!(source.exactly(data.len() as u64 - 3, 10).is_err());
    }

    #[cfg(not(windows))]
    #[test]
    fn drives_that_can_be_taken_away() {
        let root = |path: &str| volume(Path::new(path)).map(|p| p.to_string_lossy().into_owned());
        let drive = Some("/run/media/ada/Comics".to_owned());
        assert_eq!(root("/run/media/ada/Comics/A/1.cbz"), drive);
        assert_eq!(root("/mnt/nas/A/1.cbz"), Some("/mnt/nas".to_owned()));
        assert_eq!(
            root("/run/user/1000/gvfs/smb-share:x/A"),
            Some("/run/user/1000/gvfs/smb-share:x".to_owned())
        );
        assert_eq!(root("/home/ada/mnt/1.cbz"), None);
        assert_eq!(root("/mnt"), None);
        assert!(drive_answers(Path::new("/home/ada/1.cbz")));
        assert!(!drive_answers(Path::new("/mnt/sumiya-no-such-drive/1.cbz")));
    }

    #[test]
    fn notices_a_replaced_and_a_missing_file() {
        let (_dir, path, _) = sample(1000);
        let source = Source::open(&path).unwrap();
        lock(&source.idle).clear();
        std::fs::write(&path, b"another file").unwrap();
        let e = source.bytes(0, 4).unwrap_err();
        assert_eq!(
            (e.kind(), e.message_key()),
            (ErrorKind::Conflict, "error-book-changed")
        );
        std::fs::remove_file(&path).unwrap();
        let e = source.bytes(0, 4).unwrap_err();
        assert_eq!(
            (e.kind(), e.message_key()),
            (ErrorKind::NotFound, "error-book-missing")
        );
        let free = if cfg!(windows) {
            (b'D'..=b'Z')
                .map(|c| format!("{}:\\", char::from(c)))
                .find(|root| !Path::new(root).exists())
                .unwrap()
        } else {
            "/run/media/nobody/drive".to_owned()
        };
        let e = Source::open(&Path::new(&free).join("Manga/uno.cbz")).unwrap_err();
        assert_eq!(e.message_key(), "error-book-unreachable");
    }
}
