//! One live worker process and the conversation with it.
use crate::{
    os::{self, Process},
    protocol::{self, BODY_LIMIT, HEAD_LIMIT, Happening, Message, Op, Request, Setup, Vitals},
};
use serde_json::value::RawValue;
use std::{
    collections::HashMap,
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use sumiya_core::{CancellationToken, Context, Error, ErrorKind, PageArrival, Result, ensure};
use sumiya_diagnostics::{Counter, Gauge};
use tokio::sync::{mpsc as channel, oneshot};

/// No page of a comic is larger.
const PAGE_LIMIT: u64 = 48 << 20;
/// Threads that only copy between a pipe and memory.
const STACK: usize = 256 << 10;

pub(crate) type Answer = (Box<RawValue>, Vec<u8>);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the pictures of a request go.
struct Shelf {
    dir: PathBuf,
    /// Tells the unfinished files of two requests for one page apart.
    id: u64,
    first: u32,
    end: u32,
    parts: HashMap<u32, Part>,
    arrivals: channel::UnboundedSender<PageArrival>,
}
struct Part {
    file: File,
    path: PathBuf,
    written: u64,
}
impl Shelf {
    fn write(&mut self, index: u32, at: u64, bytes: &[u8]) -> Result<()> {
        ensure!(
            (self.first..self.end).contains(&index),
            Worker,
            "page {index} was not asked for"
        );
        if at == 0 {
            let path = self.dir.join(format!("{index}.{}.part", self.id));
            let file = File::create(&path)?;
            self.parts.insert(
                index,
                Part {
                    file,
                    path,
                    written: 0,
                },
            );
        }
        let part = self
            .parts
            .get_mut(&index)
            .filter(|p| p.written == at)
            .or_kind(ErrorKind::Worker, "a piece of a page is missing")?;
        part.written += bytes.len() as u64;
        ensure!(part.written <= PAGE_LIMIT, Corrupt, "page too large");
        part.file.write_all(bytes)?;
        Ok(())
    }
    fn finish(&mut self, index: u32, bytes: u64) -> Result<()> {
        let part = self
            .parts
            .remove(&index)
            .or_kind(ErrorKind::Worker, "a page without content")?;
        drop(part.file);
        let whole = part.written == bytes;
        let done = if whole {
            std::fs::rename(&part.path, self.dir.join(format!("{index}.img"))).map_err(Error::from)
        } else {
            Err(Error::new(ErrorKind::Worker, "a page came incomplete"))
        };
        if done.is_err() {
            let _ = std::fs::remove_file(&part.path);
        }
        done?;
        let _ = self.arrivals.send(PageArrival::Page { index, bytes });
        Ok(())
    }
}
impl Drop for Shelf {
    fn drop(&mut self) {
        for (_, part) in self.parts.drain() {
            drop(part.file);
            let _ = std::fs::remove_file(part.path);
        }
    }
}

struct Pending {
    reply: oneshot::Sender<Result<Answer>>,
    shelf: Option<Arc<Mutex<Shelf>>>,
    /// Milliseconds since the worker started, when something last came.
    alive: Arc<AtomicU64>,
}
struct Shared {
    package: String,
    pending: Mutex<HashMap<u64, Pending>>,
    outbox: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    gone: CancellationToken,
    started: Instant,
    /// Something in the process broke for good, such as the setup of a class.
    spoiled: AtomicBool,
}
impl Shared {
    fn now(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }
    fn send(&self, id: u64, op: &Op) -> Result<()> {
        let frame = serde_json::to_vec(&Request { id, op })?;
        ensure!(
            frame.len() <= protocol::REQUEST_LIMIT,
            Invalid,
            "request of {} bytes",
            frame.len()
        );
        lock(&self.outbox)
            .as_ref()
            .and_then(|out| out.send(frame).ok())
            .or_kind(ErrorKind::Worker, "the extension process is closing")
    }
    fn finish(&self, id: u64, result: Result<Answer>) {
        if let Some(pending) = lock(&self.pending).remove(&id) {
            let _ = pending.reply.send(result);
        }
    }
    fn handle(&self, message: Message, body: Vec<u8>) {
        if let Some(line) = message.log {
            tracing::debug!(target: "extension", package = self.package, "{line}");
            return;
        }
        let id = message.id;
        if let Some(event) = message.event {
            let found = {
                let pending = lock(&self.pending);
                pending.get(&id).map(|p| {
                    p.alive.store(self.now(), Ordering::Relaxed);
                    p.shelf.clone()
                })
            };
            // Pieces may still come after a request was given up.
            let Some(Some(shelf)) = found else { return };
            let mut shelf = lock(&shelf);
            let done = match event {
                Happening::Count => {
                    let _ = shelf.arrivals.send(PageArrival::Count(message.count));
                    Ok(())
                }
                Happening::Chunk => shelf.write(message.page, message.at, &body),
                Happening::Page => shelf.finish(message.page, message.bytes),
            };
            drop(shelf);
            if let Err(e) = done {
                self.finish(id, Err(e.context("saving a page")));
                let _ = self.send(id, &Op::Cancel);
            }
            return;
        }
        let result = match (message.error, message.ok) {
            (Some(fault), _) => {
                if fault.restart {
                    self.spoiled.store(true, Ordering::Relaxed);
                }
                Err(fault.into())
            }
            (None, Some(ok)) => Ok((ok, body)),
            (None, None) => Err(Error::new(ErrorKind::Worker, "an empty answer")),
        };
        self.finish(id, result);
    }
    /// The process went away: nothing that was asked will be answered.
    fn close(&self, why: &str) {
        self.gone.cancel();
        lock(&self.outbox).take();
        let left: Vec<Pending> = lock(&self.pending).drain().map(|(_, p)| p).collect();
        for pending in left {
            let _ = pending
                .reply
                .send(Err(Error::new(ErrorKind::Worker, why.to_owned())));
        }
    }
}

pub(crate) struct Worker {
    shared: Arc<Shared>,
    process: Process,
    serial: AtomicU64,
}

/// Pages wanted by a call: numbers, folder, and who to tell.
pub(crate) struct Pages<'a> {
    pub dir: &'a Path,
    pub first: u32,
    pub end: u32,
    pub arrival: &'a (dyn Fn(PageArrival) + Send + Sync),
}

impl Worker {
    /// Start a process. It answers once its JVM is up; [`Worker::ping`] tells.
    /// `spawn` gets the ends of the pipes the process inherits.
    pub fn start(
        package: &str,
        setup: &Setup,
        spawn: impl FnOnce([&File; 2]) -> Result<Process>,
    ) -> Result<Self> {
        let (their_input, mut our_output) = os::pipe()?;
        let (mut our_input, their_output) = os::pipe()?;
        let process = spawn([&their_input, &their_output])?;
        // Only the worker keeps its ends, so that ours notice when it is gone.
        drop((their_input, their_output));
        protocol::write_frame(&mut our_output, &serde_json::to_vec(setup)?, &[])
            .or_kind(ErrorKind::Worker, "instructing the extension process")?;
        let (outbox, frames) = mpsc::channel::<Vec<u8>>();
        let shared = Arc::new(Shared {
            package: package.to_owned(),
            pending: Mutex::default(),
            outbox: Mutex::new(Some(outbox)),
            gone: CancellationToken::new(),
            started: Instant::now(),
            spoiled: AtomicBool::new(false),
        });
        let thread = |name: &str| {
            std::thread::Builder::new()
                .name(name.into())
                .stack_size(STACK)
        };
        let out = shared.clone();
        thread("worker-out").spawn(move || {
            for frame in frames {
                if protocol::write_frame(&mut our_output, &frame, &[]).is_err() {
                    out.close("the extension process no longer listens");
                    return;
                }
            }
        })?;
        let input = shared.clone();
        thread("worker-in").spawn(move || {
            let why = loop {
                match protocol::read_frame(&mut our_input, HEAD_LIMIT, BODY_LIMIT) {
                    Ok(Some((head, body))) => match serde_json::from_slice::<Message>(&head) {
                        Ok(message) => input.handle(message, body),
                        Err(e) => break format!("unreadable answer: {e}"),
                    },
                    Ok(None) => break "the extension process ended".to_owned(),
                    Err(e) => break format!("the extension process broke off: {e}"),
                }
            };
            input.close(&why);
        })?;
        Gauge::WorkersAlive.add(1);
        Ok(Self {
            shared,
            process,
            serial: AtomicU64::new(1),
        })
    }

    pub fn id(&self) -> u32 {
        self.process.id
    }
    pub fn memory(&self) -> (u64, u64) {
        self.process.memory()
    }
    pub fn age(&self) -> Duration {
        self.shared.started.elapsed()
    }
    pub fn spoiled(&self) -> bool {
        self.shared.spoiled.load(Ordering::Relaxed)
    }
    /// Cancelled when the process has ended.
    pub fn gone(&self) -> &CancellationToken {
        &self.shared.gone
    }

    /// Ask and wait. `limit` counts from the last sign of life of this request. Going
    /// away, by dropping the future too, stops the work on the other side.
    pub async fn call(
        &self,
        op: &Op,
        pages: Option<Pages<'_>>,
        cancel: &CancellationToken,
        limit: Duration,
    ) -> Result<Answer> {
        // The worker may have finished starting just as the caller left. Do not
        // send a cancelled change of preferences and try to undo it with Cancel.
        if cancel.is_cancelled() {
            return Err(Error::cancelled());
        }
        let id = self.serial.fetch_add(1, Ordering::Relaxed);
        let (reply, mut answer) = oneshot::channel();
        let (arrivals, mut arrived) = channel::unbounded_channel();
        let alive = Arc::new(AtomicU64::new(self.shared.now()));
        let shelf = pages.as_ref().map(|p| {
            Arc::new(Mutex::new(Shelf {
                dir: p.dir.to_owned(),
                id,
                first: p.first,
                end: p.end,
                parts: HashMap::new(),
                arrivals,
            }))
        });
        lock(&self.shared.pending).insert(
            id,
            Pending {
                reply,
                shelf,
                alive: alive.clone(),
            },
        );
        let seat = Seat {
            shared: &self.shared,
            id,
        };
        if self.shared.gone.is_cancelled() {
            return Err(Error::new(
                ErrorKind::Worker,
                "the extension process has ended",
            ));
        }
        self.shared.send(id, op)?;
        let tell = |a: PageArrival| {
            if let Some(p) = &pages {
                (p.arrival)(a);
            }
        };
        let limit = limit.as_millis() as u64;
        let result = loop {
            let left = (alive.load(Ordering::Relaxed) + limit).saturating_sub(self.shared.now());
            tokio::select! {
                biased;
                result = &mut answer => break result.unwrap_or_else(|_| Err(Error::cancelled())),
                () = cancel.cancelled() => return Err(Error::cancelled()),
                Some(a) = arrived.recv() => tell(a),
                () = tokio::time::sleep(Duration::from_millis(left)) => {
                    if alive.load(Ordering::Relaxed) + limit <= self.shared.now() {
                        return Err(Error::new(ErrorKind::Timeout, "the source did not answer in time"));
                    }
                }
            }
        };
        // Files that were complete before the answer count even if the answer is an error.
        while let Ok(a) = arrived.try_recv() {
            tell(a);
        }
        drop(seat);
        result
    }

    pub async fn ping(&self, limit: Duration) -> Result<Vitals> {
        let (answer, _) = self
            .call(&Op::Ping, None, &CancellationToken::new(), limit)
            .await?;
        protocol::parse(&answer)
    }

    /// Let it save and leave; end it if it does not. Returns once the process is gone.
    pub async fn quit(&self, patience: Duration) {
        let _ = self
            .call(&Op::Quit, None, &CancellationToken::new(), patience)
            .await;
        // Closing our end is the second hint.
        lock(&self.shared.outbox).take();
        if !self.ended(Duration::from_millis(1500)).await {
            tracing::warn!(
                package = self.shared.package,
                "extension process ended by force"
            );
            self.process.kill();
            self.ended(Duration::from_secs(5)).await;
        }
        self.shared.gone.cancel();
    }
    async fn ended(&self, limit: Duration) -> bool {
        let start = Instant::now();
        while self.process.wait(Duration::ZERO).is_none() {
            if start.elapsed() > limit {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        true
    }
    pub fn kill(&self) {
        self.process.kill();
    }
    /// How the process ended, if it has.
    pub fn exit_code(&self) -> Option<u32> {
        self.process.wait(Duration::from_millis(200))
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        Gauge::WorkersAlive.add(-1);
        self.process.kill();
    }
}

/// A place among the pending requests. Leaving before the answer cancels the work.
struct Seat<'a> {
    shared: &'a Shared,
    id: u64,
}
impl Drop for Seat<'_> {
    fn drop(&mut self) {
        let waiting = lock(&self.shared.pending).remove(&self.id).is_some();
        if waiting {
            Counter::JobsCancelled.add(1);
            let _ = self.shared.send(self.id, &Op::Cancel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shelf(dir: &Path) -> (Shelf, channel::UnboundedReceiver<PageArrival>) {
        let (arrivals, arrived) = channel::unbounded_channel();
        let shelf = Shelf {
            dir: dir.to_owned(),
            id: 9,
            first: 2,
            end: 5,
            parts: HashMap::new(),
            arrivals,
        };
        (shelf, arrived)
    }

    #[test]
    fn a_page_appears_only_when_complete() {
        let dir = tempfile::tempdir().unwrap();
        let (mut shelf, mut arrived) = shelf(dir.path());
        shelf.write(2, 0, b"first try").unwrap();
        // The extension started over.
        shelf.write(2, 0, b"abc").unwrap();
        shelf.write(2, 3, b"def").unwrap();
        assert!(!dir.path().join("2.img").exists());
        shelf.finish(2, 6).unwrap();
        assert_eq!(std::fs::read(dir.path().join("2.img")).unwrap(), b"abcdef");
        assert_eq!(
            arrived.try_recv().unwrap(),
            PageArrival::Page { index: 2, bytes: 6 }
        );
        assert!(shelf.write(1, 0, b"x").is_err());
        assert!(shelf.write(5, 0, b"x").is_err());
        assert!(shelf.write(3, 7, b"x").is_err());
        shelf.write(3, 0, b"half").unwrap();
        assert!(shelf.finish(3, 9).is_err());
        shelf.write(4, 0, b"left behind").unwrap();
        drop(shelf);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
