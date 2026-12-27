//! Reading entries that are compressed one after the other.
//!
//! To reach an entry everything before it has to be decompressed. So the decoder is
//! kept where it stopped, turning pages goes on from there, and the entries it walks
//! over are kept as long as they fit, closest to the reader first.
use crate::{limits::SOLID_KEEP, source::lock};
use bytes::Bytes;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Condvar, Mutex, PoisonError, mpsc},
    thread,
    time::Duration,
};
use sumiya_core::{Ctl, Error, ErrorKind, Result};

/// Gives the wanted entries of one run in archive order, with their numbers.
type WalkItem = Result<(u32, Vec<u8>)>;
/// A cancelled wait can be resumed. An error from the decoder ends the walk.
pub(super) type Walk = Box<dyn FnMut(&Ctl) -> Result<Option<WalkItem>> + Send>;

pub(super) enum Delivery {
    Member(WalkItem),
    /// Start or end of discarding an oversized member.
    Skipping(bool),
}

const POLL: Duration = Duration::from_millis(50);

/// A decoder that borrows its input or writes through callbacks lives on a
/// producer thread. A rendezvous leaves at most one page being decoded ahead.
pub(super) fn threaded(
    name: &str,
    run: impl FnOnce(&mpsc::SyncSender<Delivery>, &rars::ReadCancellation) -> Result<()>
    + Send
    + 'static,
) -> Result<Walk> {
    let (send, receive) = mpsc::sync_channel(0);
    let cancel = rars::ReadCancellation::new();
    let stop = cancel.clone();
    let worker = thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            if let Err(e) = run(&send, &stop) {
                let _ = send.send(Delivery::Member(Err(e)));
            }
        })?;
    let producer = Producer {
        receive: Some(receive),
        worker: Some(worker),
        cancel,
    };
    Ok(Box::new(move |ctl| producer.next(ctl)))
}

struct Producer {
    receive: Option<mpsc::Receiver<Delivery>>,
    worker: Option<thread::JoinHandle<()>>,
    cancel: rars::ReadCancellation,
}
impl Producer {
    fn next(&self, ctl: &Ctl) -> Result<Option<WalkItem>> {
        let mut skipping = false;
        let receive = self.receive.as_ref().expect("the walk is open");
        loop {
            match receive.recv_timeout(POLL) {
                Ok(Delivery::Member(item)) => return Ok(Some(item)),
                Ok(Delivery::Skipping(active)) => skipping = active,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Err(e) = ctl.check() {
                        // An ordinary page can finish into the rendezvous. A
                        // long discard must stop even if nobody asks again.
                        return if skipping { Ok(Some(Err(e))) } else { Err(e) };
                    }
                }
            }
        }
    }
}
impl Drop for Producer {
    fn drop(&mut self) {
        // Wake a blocked sender, then release its dictionary before a jump can
        // start another decoder.
        self.cancel.cancel();
        self.receive = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Position {
    /// Which run is being walked.
    run: u32,
    walk: Walk,
    /// The entry after the last one given.
    next: u32,
}
#[derive(Default)]
struct State {
    position: Option<Position>,
    /// Only one reader advances the decoder. Readers of another block must
    /// not keep starting their respective decoders over between entries.
    walking: bool,
    kept: BTreeMap<u32, (Bytes, u64)>,
    bytes: u64,
    /// Entries somebody is waiting for right now: they are not thrown away.
    wanted: HashMap<u32, u32>,
}
impl State {
    fn keep(&mut self, entry: u32, data: Vec<u8>, near: u32) {
        // Bytes retains the Vec's allocation, including any unused capacity.
        let bytes = data.capacity() as u64;
        self.bytes += bytes;
        if let Some((_, old)) = self.kept.insert(entry, (Bytes::from(data), bytes)) {
            self.bytes -= old;
        }
        self.trim(near);
    }
    fn trim(&mut self, near: u32) {
        while self.bytes > SOLID_KEEP {
            // Whatever is farthest is at one of the ends, unless it is wanted.
            let free = |i: &&u32| !self.wanted.contains_key(*i);
            let ends = [
                self.kept.keys().find(free),
                self.kept.keys().rev().find(free),
            ];
            let farthest = ends.into_iter().flatten().max_by_key(|i| i.abs_diff(near));
            let Some(leaves) = farthest.copied() else {
                break;
            };
            if let Some((_, old)) = self.kept.remove(&leaves) {
                self.bytes -= old;
            }
        }
    }
}
#[derive(Default)]
pub(super) struct Solid {
    state: Mutex<State>,
    ready: Condvar,
}
impl std::fmt::Debug for Solid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Solid")
    }
}
impl Solid {
    /// The data of `entry`, which belongs to `run`. `start` begins walking that run from
    /// its first entry.
    pub fn read(
        &self,
        entry: u32,
        run: u32,
        ctl: &Ctl,
        start: impl Fn() -> Result<Walk>,
    ) -> Result<Bytes> {
        let mut wish = Wish::new(self, entry);
        loop {
            ctl.check()?;
            let mut state = lock(&self.state);
            if let Some((found, _)) = state.kept.get(&entry) {
                return Ok(found.clone());
            }
            if state.walking && !wish.driving {
                drop(
                    self.ready
                        .wait_timeout(state, POLL)
                        .unwrap_or_else(PoisonError::into_inner),
                );
                continue;
            }
            state.walking = true;
            wish.driving = true;
            // Do not block cache hits or new requests during disk I/O or decoding.
            let previous = state.position.take();
            drop(state);
            let mut position = match previous {
                Some(p) if p.run == run && p.next <= entry => p,
                old => {
                    drop(old);
                    Position {
                        run,
                        walk: start()?,
                        next: 0,
                    }
                }
            };
            let (n, data) = match (position.walk)(ctl) {
                Ok(item) => item.ok_or_else(|| gone(entry))??,
                Err(e) => {
                    lock(&self.state).position = Some(position);
                    return Err(e);
                }
            };
            position.next = n + 1;
            let mut state = lock(&self.state);
            state.position = Some(position);
            state.keep(n, data, entry);
            if n != entry && state.wanted.contains_key(&n) {
                self.ready.notify_all();
            }
            if n > entry {
                return Err(gone(entry));
            }
        }
    }
    #[cfg(test)]
    pub fn kept(&self) -> (usize, u64) {
        let state = lock(&self.state);
        (state.kept.len(), state.bytes)
    }
}
fn gone(entry: u32) -> Error {
    Error::new(
        ErrorKind::Corrupt,
        format!("entry {entry} is listed but has no data"),
    )
    .key("error-archive-damaged")
}

struct Wish<'a> {
    solid: &'a Solid,
    entry: u32,
    driving: bool,
}
impl<'a> Wish<'a> {
    fn new(solid: &'a Solid, entry: u32) -> Self {
        *lock(&solid.state).wanted.entry(entry).or_default() += 1;
        Self {
            solid,
            entry,
            driving: false,
        }
    }
}
impl Drop for Wish<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.solid.state);
        if let Some(n) = state.wanted.get_mut(&self.entry) {
            *n -= 1;
            if *n == 0 {
                state.wanted.remove(&self.entry);
                // Simultaneous requests may have pinned more than the cache
                // can hold. Do not retain the excess until another page turn.
                state.trim(self.entry);
            }
        }
        if self.driving {
            state.walking = false;
            self.solid.ready.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use sumiya_core::Priority;

    struct Fake {
        solid: Solid,
        entries: u32,
        size: usize,
        starts: AtomicUsize,
        steps: Arc<AtomicUsize>,
    }
    impl Fake {
        fn new(entries: u32, size: usize) -> Self {
            Self {
                solid: Solid::default(),
                entries,
                size,
                starts: AtomicUsize::new(0),
                steps: Arc::default(),
            }
        }
        fn read(&self, n: u32) -> Result<Bytes> {
            self.solid.read(n, 0, &Ctl::new(Priority::Visible), || {
                self.starts.fetch_add(1, Ordering::SeqCst);
                let (steps, size) = (self.steps.clone(), self.size);
                let mut entries = (0..self.entries).map(move |i| {
                    steps.fetch_add(1, Ordering::SeqCst);
                    Ok((i, vec![i as u8; size]))
                });
                Ok(Box::new(move |_| Ok(entries.next())))
            })
        }
        fn work(&self) -> (usize, usize) {
            (
                self.starts.load(Ordering::SeqCst),
                self.steps.load(Ordering::SeqCst),
            )
        }
    }

    #[test]
    fn reading_on_decompresses_each_entry_once() {
        let f = Fake::new(50, 10);
        for n in 0..50 {
            assert_eq!(f.read(n).unwrap()[0], n as u8);
        }
        assert_eq!(f.work(), (1, 50));
        // Everything still fits: going back costs nothing.
        assert_eq!(f.read(3).unwrap()[0], 3);
        assert_eq!(f.work(), (1, 50));
        assert!(f.read(50).is_err());
    }
    #[test]
    fn keeps_what_is_near_within_the_limit() {
        let mib = 1 << 20;
        let f = Fake::new(40, 8 * mib);
        f.read(30).unwrap();
        let (count, bytes) = f.solid.kept();
        assert_eq!((count, bytes), (12, 12 * 8 * mib as u64));
        // Reading backwards after a jump is served from what was passed.
        for n in (19..30).rev() {
            f.read(n).unwrap();
        }
        assert_eq!(f.work(), (1, 31));
        f.read(18).unwrap();
        assert_eq!(f.work(), (2, 31 + 19));
    }
    #[test]
    fn readers_in_every_direction_all_get_there() {
        let f = Fake::new(64, 6 << 20);
        std::thread::scope(|s| {
            for t in 0..8u32 {
                let f = &f;
                s.spawn(move || {
                    for i in 0..12 {
                        let n = (t * 23 + i * 37) % 64;
                        assert_eq!(f.read(n).unwrap()[0], n as u8);
                    }
                });
            }
        });
        assert!(f.solid.kept().1 <= SOLID_KEEP);
        assert!(lock(&f.solid.state).wanted.is_empty());
    }
    #[test]
    fn released_pages_stop_charging_the_cache_for_concurrent_requests() {
        let solid = Solid::default();
        let first = Wish::new(&solid, 0);
        let last = Wish::new(&solid, 1);
        {
            let mut state = lock(&solid.state);
            // Only a few bytes are in use, but the allocations belong to the cache.
            for n in 0..2 {
                let mut data = Vec::with_capacity(SOLID_KEEP as usize / 2 + 1);
                data.push(n as u8);
                state.keep(n, data, 1);
            }
        }
        drop(first);
        assert_eq!(solid.kept().0, 1);
        assert_eq!(lock(&solid.state).kept[&1].0[0], 1);
        drop(last);
        assert!(solid.kept().1 <= SOLID_KEEP);
    }
    #[test]
    fn cancelling_a_read_stops_an_oversized_skip_before_the_next_member() {
        let solid = Solid::default();
        let ctl = Ctl::new(Priority::Visible);
        let cancel = ctl.cancel.clone();
        let e = solid
            .read(1, 0, &ctl, || {
                let cancel = cancel.clone();
                threaded("cancel", move |send, stop| {
                    send.send(Delivery::Skipping(true)).unwrap();
                    cancel.cancel();
                    let until = std::time::Instant::now() + Duration::from_secs(3);
                    while !stop.is_cancelled() && std::time::Instant::now() < until {
                        thread::park_timeout(POLL);
                    }
                    Ok(())
                })
            })
            .unwrap_err();
        assert!(e.is_cancelled());
        assert!(!lock(&solid.state).walking);
        assert!(lock(&solid.state).position.is_none());
    }

    #[test]
    fn cancelling_while_a_page_is_decoding_leaves_it_for_the_next_reader() {
        let solid = Solid::default();
        let preload = Ctl::new(Priority::Prefetch);
        let (resume, wait) = mpsc::channel();
        let wait = Mutex::new(Some(wait));
        let error = solid
            .read(0, 0, &preload, || {
                let cancel = preload.cancel.clone();
                let wait = lock(&wait).take().unwrap();
                threaded("pause", move |send, _| {
                    cancel.cancel();
                    if wait.recv_timeout(Duration::from_secs(3)).is_ok() {
                        let _ = send.send(Delivery::Member(Ok((0, vec![42]))));
                    }
                    Ok(())
                })
            })
            .unwrap_err();
        assert!(error.is_cancelled());
        resume.send(()).unwrap();
        let page = solid
            .read(0, 0, &Ctl::new(Priority::Visible), || unreachable!())
            .unwrap();
        assert_eq!(page.as_ref(), [42]);
    }

    #[test]
    fn stops_when_cancelled_and_recovers_from_errors() {
        let ctl = Ctl::new(Priority::Prefetch);
        ctl.cancel.cancel();
        let solid = Solid::default();
        let e = solid.read(1, 0, &ctl, || unreachable!()).unwrap_err();
        assert!(e.is_cancelled());
        let ctl = Ctl::new(Priority::Visible);
        let failing = || -> Result<Walk> {
            Ok(Box::new(|_| {
                Ok(Some(Err(Error::new(ErrorKind::Corrupt, "x"))))
            }))
        };
        assert!(solid.read(1, 0, &ctl, failing).is_err());
        let good = || -> Result<Walk> {
            let mut entries = (0..3).map(|i| Ok((i, vec![1])));
            Ok(Box::new(move |_| Ok(entries.next())))
        };
        assert_eq!(solid.read(1, 0, &ctl, good).unwrap().len(), 1);
    }
}
