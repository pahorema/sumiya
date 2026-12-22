//! Reading entries that are compressed one after the other.
//!
//! To reach an entry everything before it has to be decompressed. So the decoder is
//! kept where it stopped, turning pages goes on from there, and the entries it walks
//! over are kept as long as they fit, closest to the reader first.
use crate::{limits::SOLID_KEEP, source::lock};
use bytes::Bytes;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Mutex,
};
use sumiya_core::{Ctl, Error, ErrorKind, Result};

/// Gives the wanted entries of one run in archive order, with their numbers.
pub(super) type Walk = Box<dyn Iterator<Item = Result<(u32, Vec<u8>)>> + Send>;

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
    kept: BTreeMap<u32, Bytes>,
    bytes: u64,
    /// Entries somebody is waiting for right now: they are not thrown away.
    wanted: HashMap<u32, u32>,
}
impl State {
    fn keep(&mut self, entry: u32, data: Bytes, near: u32) {
        self.bytes += data.len() as u64;
        if let Some(old) = self.kept.insert(entry, data) {
            self.bytes -= old.len() as u64;
        }
        while self.bytes > SOLID_KEEP && self.kept.len() > 1 {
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
            if let Some(old) = self.kept.remove(&leaves) {
                self.bytes -= old.len() as u64;
            }
        }
    }
}
#[derive(Default)]
pub(super) struct Solid(Mutex<State>);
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
        let _wish = Wish::new(self, entry);
        loop {
            ctl.check()?;
            // One entry at a time, so that several readers advance together and a
            // nearer page never waits for a farther one.
            let mut state = lock(&self.0);
            if let Some(found) = state.kept.get(&entry) {
                return Ok(found.clone());
            }
            let ahead = state
                .position
                .as_ref()
                .is_some_and(|p| p.run == run && p.next <= entry);
            if !ahead {
                // Free the old decoder before making room for a new one.
                state.position = None;
                state.position = Some(Position {
                    run,
                    walk: start()?,
                    next: 0,
                });
            }
            let Some(position) = &mut state.position else {
                continue;
            };
            match position.walk.next() {
                Some(Ok((n, data))) => {
                    position.next = n + 1;
                    let missed = n > entry;
                    state.keep(n, Bytes::from(data), entry);
                    if missed {
                        return Err(gone(entry));
                    }
                }
                Some(Err(e)) => {
                    state.position = None;
                    return Err(e);
                }
                None => {
                    state.position = None;
                    return Err(gone(entry));
                }
            }
        }
    }
    #[cfg(test)]
    pub fn kept(&self) -> (usize, u64) {
        let state = lock(&self.0);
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

struct Wish<'a>(&'a Solid, u32);
impl<'a> Wish<'a> {
    fn new(solid: &'a Solid, entry: u32) -> Self {
        *lock(&solid.0).wanted.entry(entry).or_default() += 1;
        Self(solid, entry)
    }
}
impl Drop for Wish<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.0.0);
        if let Some(n) = state.wanted.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                state.wanted.remove(&self.1);
            }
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
                Ok(Box::new((0..self.entries).map(move |i| {
                    steps.fetch_add(1, Ordering::SeqCst);
                    Ok((i, vec![i as u8; size]))
                })))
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
        assert!(f.solid.kept().1 <= SOLID_KEEP + 8 * (6 << 20));
        assert!(lock(&f.solid.0).wanted.is_empty());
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
            Ok(Box::new(std::iter::once(Err(Error::new(
                ErrorKind::Corrupt,
                "x",
            )))))
        };
        assert!(solid.read(1, 0, &ctl, failing).is_err());
        let good = || -> Result<Walk> { Ok(Box::new((0..3).map(|i| Ok((i, vec![1]))))) };
        assert_eq!(solid.read(1, 0, &ctl, good).unwrap().len(), 1);
    }
}
