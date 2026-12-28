//! Covers on screen. Views say which ones they draw; the missing ones are loaded a few
//! at a time, nearest first, and the ones not seen for a while are let go.
use crate::{Ui, kit::frame, state::PageKey};
use rune::{El, Image, ImageCache, IntersectionSpec, Pixels};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use sumiya_core::{CancellationToken, Ctl, MangaId, Priority};
use sumiya_services::App;

/// Widths covers are decoded at, in pixels. A few sizes, so that resizing the window by
/// a little does not decode everything again.
const WIDTHS: &[u32] = &[96, 192, 336, 512, 800];
const MOBILE_WIDTHS: &[u32] = &[96, 128, 192, 256, 336, 416, 512, 800];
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
    cancel: CancellationToken,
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
    strips: HashSet<(PageKey, Rc<str>)>,
    arrivals: (mpsc::Sender<Arrival>, mpsc::Receiver<Arrival>),
    wake: Arc<dyn Fn() + Send + Sync>,
    clock: u64,
}

impl Ui {
    /// A horizontal strip mounts all its tiles. Keep their geometry, but only ask
    /// for the artwork where both the strip and the page let it show through.
    pub(crate) fn strip_cover(
        &self,
        key: impl Into<Rc<str>>,
        build: impl FnOnce(bool) -> El,
    ) -> El {
        if !frame().mobile {
            return build(true);
        }
        let tile = (self.page().key, key.into());
        let shown = self.covers.strips.contains(&tile);
        let gone = tile.clone();
        build(shown)
            .on_intersection(IntersectionSpec::new(), move |ui: &mut Ui, entry, tx| {
                if entry.is_intersecting {
                    ui.covers.strips.insert(tile.clone());
                } else {
                    ui.covers.strips.remove(&tile);
                    tx.live_only();
                }
            })
            .on_unmount(move |ui: &mut Ui, tx| {
                ui.covers.strips.remove(&gone);
                tx.live_only();
            })
    }
}

impl Covers {
    pub fn new(app: &App, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            app: app.clone(),
            images: Arc::new(ImageCache::new(wake.clone())),
            loaded: HashMap::new(),
            pending: HashMap::new(),
            wanted: RefCell::default(),
            strips: HashSet::new(),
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
        let f = frame();
        let pixels = (width * f.scale).ceil() as u32;
        let widths = if f.mobile { MOBILE_WIDTHS } else { WIDTHS };
        let size = widths
            .iter()
            .copied()
            .find(|w| *w >= pixels)
            .unwrap_or(widths[widths.len() - 1]);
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
        widths
            .iter()
            .rev()
            .filter_map(|&w| self.loaded.get(&(id, w)))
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
            // A cancellation can race the send. Do not retire a newer request for the same tile.
            if arrival.cancel.is_cancelled() {
                continue;
            }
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
        if self.wanted.get_mut().is_empty() {
            return changed;
        }
        let mut wanted = std::mem::take(self.wanted.get_mut());
        self.clock += 1;
        // Another window need not redraw in this frame. Let its bounded batch
        // finish rather than repeatedly cancelling the other window's requests.
        if !shared && !self.pending.is_empty() {
            self.pending.retain(|key, ctl| {
                let keep = wanted.iter().any(|(tile, _)| tile == key);
                if !keep {
                    ctl.cancel.cancel();
                }
                keep
            });
        }
        for (key, revision) in wanted.drain(..) {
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
        *self.wanted.get_mut() = wanted;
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
                cancel: ctl.cancel,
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
fn a_cover_that_finished_during_a_clear_cannot_replace_the_new_request() {
    crate::test_window(crate::Route::Settings(None), |window| {
        let covers = &mut window.state.covers;
        let key = (MangaId(1), 96);
        let old = Ctl::new(Priority::Thumbnail);
        covers.pending.insert(key, old.clone());
        covers
            .arrivals
            .0
            .send(Arrival {
                key,
                cancel: old.cancel,
                revision: 1,
                image: None,
            })
            .unwrap();
        covers.clear();
        covers.pending.insert(key, Ctl::new(Priority::Thumbnail));
        covers.get(key.0, 2, 96.);
        assert!(!covers.poll(false));
        assert!(covers.pending.contains_key(&key));
        assert!(!covers.loaded.contains_key(&key));
    });
}

#[test]
fn a_phone_strip_asks_only_for_covers_inside_its_scroll_area() {
    use crate::Route;
    use rune::{Env, Runtime, col, el};

    crate::test_window(Route::Settings(None), |root| {
        let mut window = Runtime::new(
            Ui::new(root.state.app.clone(), Route::Settings(None), true),
            |ui: &Ui, _| {
                crate::theme::on_phone([0.; 4], || {
                    let tile = |name: &'static str, id| {
                        ui.strip_cover(name, |shown| {
                            if shown {
                                ui.covers.get(MangaId(id), 1, 96.);
                            }
                            el().key(name).size(96., 120.)
                        })
                    };
                    col()
                        .key("strip")
                        .size(96., 120.)
                        .scroll(Default::default())
                        .child(col().w(96.).child(tile("first", 1)).child(tile("last", 2)))
                })
            },
            (96., 120.),
            Env::new(true, 1.),
        );
        window.frame(0.);
        window.frame(0.);
        let wanted = window.state.covers.wanted.get_mut();
        assert!(wanted.iter().any(|((id, _), _)| *id == MangaId(1)));
        assert!(!wanted.iter().any(|((id, _), _)| *id == MangaId(2)));
        window.update(|_, tx| tx.scroll_into_view("last"));
        window.frame(1.);
        window.frame(1.);
        let wanted = window.state.covers.wanted.get_mut();
        assert!(wanted.iter().any(|((id, _), _)| *id == MangaId(2)));
    });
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
