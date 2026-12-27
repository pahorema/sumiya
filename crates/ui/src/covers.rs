//! Covers on screen. Views say which ones they draw; the missing ones are loaded a few
//! at a time, nearest first, and the ones not seen for a while are let go.
use crate::kit::frame;
use rune::{Image, ImageCache, Pixels};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use sumiya_core::{Ctl, MangaId, Priority};
use sumiya_services::App;

/// Widths covers are decoded at, in pixels. A few sizes, so that resizing the window by
/// a little does not decode everything again.
const WIDTHS: [u32; 5] = [96, 192, 336, 512, 800];
const PARALLEL: usize = 8;
/// Memory for covers that are not on screen.
const BUDGET: u64 = 96 << 20;

type Key = (MangaId, u32);
struct Loaded {
    revision: i64,
    /// Nothing means the title has no cover to show.
    image: Option<Image>,
    seen: u64,
    retry: Option<Instant>,
}
struct Arrival {
    key: Key,
    revision: i64,
    image: Option<Image>,
}

pub struct Covers {
    app: App,
    images: Arc<ImageCache>,
    loaded: HashMap<Key, Loaded>,
    pending: HashMap<Key, Ctl>,
    /// Asked for since the last frame, in drawing order.
    wanted: RefCell<Vec<(Key, i64)>>,
    arrivals: (mpsc::Sender<Arrival>, mpsc::Receiver<Arrival>),
    wake: Arc<dyn Fn() + Send + Sync>,
    clock: u64,
}

impl Covers {
    pub fn new(app: &App, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            app: app.clone(),
            images: Arc::new(ImageCache::new(wake.clone())),
            loaded: HashMap::new(),
            pending: HashMap::new(),
            wanted: RefCell::default(),
            arrivals: mpsc::channel(),
            wake,
            clock: 0,
        }
    }

    /// A picture made elsewhere, ready to be drawn.
    pub fn image(&self, picture: sumiya_core::Picture) -> Image {
        let (w, h) = picture.size();
        self.images.rgba(w, h, picture.into_pixels())
    }

    /// The cover of a title for a place `width` points wide, or a smaller one while the
    /// right one is on its way.
    pub fn get(&self, id: MangaId, revision: i64, width: f32) -> Option<&Pixels> {
        let pixels = (width * frame().scale).ceil() as u32;
        let size = WIDTHS
            .into_iter()
            .find(|w| *w >= pixels)
            .unwrap_or(WIDTHS[4]);
        let mut wanted = self.wanted.borrow_mut();
        wanted.push(((id, size), revision));
        drop(wanted);
        if let Some(hit) = self
            .loaded
            .get(&(id, size))
            .filter(|l| l.revision == revision)
        {
            return hit.image.as_ref().map(Image::pixels);
        }
        WIDTHS
            .into_iter()
            .rev()
            .filter_map(|w| self.loaded.get(&(id, w)))
            .find_map(|l| l.image.as_ref())
            .map(Image::pixels)
    }
    /// Whether covers drawn since the last frame are still on their way.
    pub fn expecting(&self) -> bool {
        let wanted = self.wanted.borrow();
        wanted.iter().any(|(key, _)| !self.loaded.contains_key(key))
    }
    /// These titles changed: a cover that was missing may exist now.
    pub fn refresh(&mut self, ids: &[MangaId]) {
        self.loaded
            .retain(|(id, _), l| l.image.is_some() || !ids.contains(id));
    }
    pub fn retry_missing(&mut self) {
        self.loaded.retain(|_, entry| entry.image.is_some());
    }
    pub fn clear(&mut self) {
        self.loaded.clear();
        for (_, ctl) in self.pending.drain() {
            ctl.cancel.cancel();
        }
    }

    pub fn poll(&mut self, shared: bool) -> bool {
        let mut changed = false;
        while let Ok(arrival) = self.arrivals.1.try_recv() {
            self.pending.remove(&arrival.key);
            // A failed fetch frees a slot for a visible cover too.
            changed = true;
            self.loaded.insert(
                arrival.key,
                Loaded {
                    revision: arrival.revision,
                    retry: arrival
                        .image
                        .is_none()
                        .then(|| Instant::now() + Duration::from_secs(30)),
                    image: arrival.image,
                    seen: self.clock,
                },
            );
        }
        let wanted = std::mem::take(self.wanted.get_mut());
        if wanted.is_empty() {
            return changed;
        }
        self.clock += 1;
        // Another window need not redraw in this frame. Let its bounded batch
        // finish rather than repeatedly cancelling the other window's requests.
        if !shared && !self.pending.is_empty() {
            let visible: HashSet<Key> = wanted.iter().map(|w| w.0).collect();
            self.pending.retain(|key, ctl| {
                let keep = visible.contains(key);
                if !keep {
                    ctl.cancel.cancel();
                }
                keep
            });
        }
        for (key, revision) in wanted {
            if let Some(l) = self.loaded.get_mut(&key)
                && l.revision == revision
                && l.retry.is_none_or(|retry| Instant::now() < retry)
            {
                l.seen = self.clock;
                continue;
            }
            if self.pending.len() >= PARALLEL || self.pending.contains_key(&key) {
                continue;
            }
            self.load(key, revision);
        }
        self.forget();
        changed
    }
    fn load(&mut self, key: Key, revision: i64) {
        let ctl = Ctl::new(Priority::Thumbnail);
        self.pending.insert(key, ctl.clone());
        let (app, images) = (self.app.clone(), self.images.clone());
        let (send, wake) = (self.arrivals.0.clone(), self.wake.clone());
        self.app.exec().spawn(async move {
            let image = match app.cover(key.0, key.1, &ctl).await {
                Ok(picture) => {
                    let (w, h) = picture.size();
                    Some(images.rgba(w, h, picture.into_pixels()))
                }
                Err(e) => {
                    if ctl.cancel.is_cancelled() {
                        return;
                    }
                    tracing::debug!(manga = key.0.get(), "no cover: {e}");
                    None
                }
            };
            let _ = send.send(Arrival {
                key,
                revision,
                image,
            });
            wake();
        });
    }
    fn forget(&mut self) {
        let weight = |l: &Loaded| l.image.as_ref().map_or(64, |i| i.decoded_bytes() as u64);
        let mut total: u64 = self.loaded.values().map(weight).sum();
        if total <= BUDGET {
            return;
        }
        let mut old: Vec<(u64, Key)> = self
            .loaded
            .iter()
            .filter(|(_, l)| l.seen < self.clock)
            .map(|(k, l)| (l.seen, *k))
            .collect();
        old.sort_unstable();
        for (_, key) in old {
            if total <= BUDGET {
                break;
            }
            if let Some(l) = self.loaded.remove(&key) {
                total -= weight(&l);
            }
        }
    }
}

#[test]
fn drawing_another_window_does_not_cancel_a_cover_still_on_show() {
    use crate::Route;

    crate::test_window(Route::Settings(None), |window| {
        let ui = &mut window.state;
        let slow = Ctl::new(Priority::Thumbnail);
        ui.covers.pending.insert((MangaId(1), 96), slow.clone());
        ui.add_window("other", Route::Settings(None));
        ui.covers.get(MangaId(2), 0, 96.);
        ui.poll(&mut rune::Tx::default());
        assert!(!slow.cancel.is_cancelled());
        ui.close_window("other");
        ui.covers.get(MangaId(2), 0, 96.);
        ui.poll(&mut rune::Tx::default());
        assert!(slow.cancel.is_cancelled());
    });
}
