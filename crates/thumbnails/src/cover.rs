//! From an archive to the picture of its cover.
use std::{
    io,
    sync::{
        Mutex, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::{Duration, Instant},
};
use sumiya_core::{Ctl, Error, ErrorKind, Picture, Priority, Result, bail};
use sumiya_reader::{Book, ReadAt, decode_scaled};

/// Whatever Explorer waits for longer than this, nobody is looking at any more.
pub const PATIENCE: Duration = Duration::from_secs(10);
/// Explorer never asks for more.
const LARGEST: u32 = 2560;

/// Bytes from a position. Called only on the thread that called [`cover`], because a
/// stream of COM belongs to its thread.
pub trait Feed {
    fn read_at(&mut self, at: u64, buffer: &mut [u8]) -> io::Result<usize>;
}

struct Request {
    at: u64,
    length: usize,
}
type Answer = io::Result<Vec<u8>>;
/// The end that the reading threads hold: it asks the thread of the stream for bytes.
struct Remote(Mutex<(Sender<Request>, Receiver<Answer>)>);
impl ReadAt for Remote {
    fn read_at(&self, at: u64, buffer: &mut [u8]) -> io::Result<usize> {
        let gone = || io::Error::other("the stream was closed");
        let line = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let length = buffer.len();
        line.0.send(Request { at, length }).map_err(|_| gone())?;
        let bytes = line.1.recv().map_err(|_| gone())??;
        buffer[..bytes.len()].copy_from_slice(&bytes);
        Ok(bytes.len())
    }
}

/// Decode the cover of the archive in `feed`, `size` bytes long, to fit a square of
/// `side`. Damaged and hostile files end in an error, never in a panic.
pub fn cover(feed: &mut dyn Feed, size: u64, side: u32, patience: Duration) -> Result<Picture> {
    let (ask, asked) = channel();
    let (answer, answers) = channel();
    let (finish, finished) = channel();
    let ctl = Ctl::new(Priority::Visible);
    let cancel = ctl.cancel.clone();
    let remote = Remote(Mutex::new((ask, answers)));
    std::thread::Builder::new()
        .name("cover".to_owned())
        .spawn(move || {
            let work = std::panic::AssertUnwindSafe(|| read(remote, size, side, &ctl));
            let result = std::panic::catch_unwind(work)
                .unwrap_or_else(|_| Err(Error::new(ErrorKind::Internal, "the reader panicked")));
            let _ = finish.send(result);
        })?;
    let end = Instant::now() + patience;
    loop {
        if Instant::now() >= end {
            // The thread sees this at its next step, and its reads fail from now on.
            cancel.cancel();
            bail!(Timeout, "no cover within {patience:?}");
        }
        match asked.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(Request { at, length }) => {
                let mut buffer = vec![0; length];
                let got = feed.read_at(at, &mut buffer).map(|n| {
                    buffer.truncate(n.min(length));
                    buffer
                });
                let _ = answer.send(got);
            }
            Err(RecvTimeoutError::Timeout) => {}
            // Nobody reads any more: the picture is being decoded, or is ready.
            Err(RecvTimeoutError::Disconnected) => {
                return finished
                    .recv_timeout(end.saturating_duration_since(Instant::now()))
                    .unwrap_or_else(|_| {
                        cancel.cancel();
                        Err(Error::new(ErrorKind::Timeout, "no cover in time"))
                    });
            }
        }
    }
}

fn read(remote: Remote, size: u64, side: u32, ctl: &Ctl) -> Result<Picture> {
    // The name only helps with archives that do not look like one.
    let book = Book::from_stream("cover.cbz", size, remote, ctl)?;
    let page = book.page(book.cover_page(), ctl)?;
    drop(book);
    decode_scaled(&page, side.clamp(16, LARGEST))
}
