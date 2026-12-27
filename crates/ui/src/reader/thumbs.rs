//! Small copies of the pages, for the slider and for the overview. They are made while
//! somebody looks for a page, nearest first, and leave when they take too much room.
use crate::state::Desk;
use rune::{Image, ImageCache, Pixels};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::{Arc, mpsc},
};
use sumiya_core::{CancellationToken, ChapterId, Ctl, PageId, Priority};
use sumiya_reader::layout::Size;
use sumiya_services::App;

/// Height of the largest place a thumbnail is shown in, in points.
pub const TALL: f32 = 232.;
/// A strip page shows only its beginning: no more than this many times its width.
const LONGEST: f32 = 1.6;
const PARALLEL: usize = 6;
const BUDGET: u64 = 96 << 20;

struct Small {
    /// Nothing when the page could not be read.
    image: Option<Image>,
    bytes: u64,
    seen: u64,
}
struct Arrival {
    page: PageId,
    cancel: CancellationToken,
    image: Option<Image>,
    bytes: u64,
}
/// Neighbours to prepare while the slider or overview is open.
struct Rest {
    chapter: ChapterId,
    around: u32,
}

pub struct Thumbs {
    app: App,
    desk: Desk,
    scope: CancellationToken,
    images: Arc<ImageCache>,
    have: HashMap<PageId, Small>,
    pending: HashMap<PageId, Ctl>,
    wanted: RefCell<Vec<(PageId, Option<Size>)>>,
    rest: Option<Rest>,
    side: u32,
    arrivals: (mpsc::Sender<Arrival>, mpsc::Receiver<Arrival>),
    clock: u64,
}

impl Thumbs {
    pub fn new(app: &App, desk: &Desk, scope: &CancellationToken) -> Self {
        let bell = desk.clone();
        Self {
            app: app.clone(),
            desk: desk.clone(),
            scope: scope.clone(),
            images: Arc::new(ImageCache::new(Arc::new(move || bell.wake()))),
            have: HashMap::new(),
            pending: HashMap::new(),
            wanted: RefCell::default(),
            rest: None,
            side: 256,
            arrivals: mpsc::channel(),
            clock: 0,
        }
    }
    pub fn images(&self) -> &Arc<ImageCache> {
        &self.images
    }
    /// The small copy of a page, and a note that somebody looked for it.
    pub fn get(&self, page: PageId, size: Option<Size>) -> Option<&Pixels> {
        self.wanted.borrow_mut().push((page, size));
        self.have.get(&page)?.image.as_ref().map(Image::pixels)
    }
    /// Only for chapters on this computer: never download pages for speculative previews.
    pub fn fill(&mut self, chapter: ChapterId, around: u32, scale: f32) {
        self.rest = Some(Rest { chapter, around });
        self.side = ((TALL * scale).ceil() as u32).clamp(160, 640);
    }

    pub(super) fn clear(&mut self) {
        if !self.pending.is_empty() {
            // A thumbnail past its last cancellation check may still be sent.
            self.arrivals = mpsc::channel();
        }
        self.poll(None);
        self.have.clear();
    }

    /// Take what has arrived and start what is missing. True when something new can be
    /// drawn.
    pub(super) fn poll(&mut self, book: Option<&super::Book>) -> bool {
        let Some(book) = book else {
            self.rest = None;
            self.wanted.get_mut().clear();
            for (_, ctl) in self.pending.drain() {
                ctl.cancel.cancel();
            }
            self.arrivals.1.try_iter().for_each(drop);
            return false;
        };
        let mut changed = false;
        while let Ok(arrival) = self.arrivals.1.try_recv() {
            if arrival.cancel.is_cancelled() {
                continue;
            }
            self.pending.remove(&arrival.page);
            changed |= arrival.image.is_some();
            self.have.insert(
                arrival.page,
                Small {
                    image: arrival.image,
                    bytes: arrival.bytes,
                    seen: self.clock,
                },
            );
        }
        let wanted = std::mem::take(self.wanted.get_mut());
        if !wanted.is_empty() {
            self.clock += 1;
            let sight: HashSet<PageId> = wanted.iter().map(|w| w.0).collect();
            for page in &sight {
                if let Some(small) = self.have.get_mut(page) {
                    small.seen = self.clock;
                }
            }
            // Scrolled past before they were made: something else is wanted now.
            self.pending.retain(|page, ctl| {
                let keep = sight.contains(page)
                    || self.rest.as_ref().is_some_and(|r| {
                        r.chapter == page.chapter
                            && page.index.abs_diff(r.around) <= PARALLEL as u32
                    });
                if !keep {
                    ctl.cancel.cancel();
                }
                keep
            });
            for (page, size) in wanted {
                self.start(page, size, Priority::Thumbnail);
            }
        }
        // A hover should not decode a whole archive. The overview asks for visible
        // pages above; keep just one wave on each side of the pointer ahead of it.
        if let Some(Rest { chapter, around }) = self.rest
            && chapter == book.open.chapter.id
        {
            for page in outwards(around, book.pages()).take(2 * PARALLEL + 1) {
                if self.pending.len() >= PARALLEL {
                    break;
                }
                self.start(
                    PageId::new(chapter, page),
                    book.size(page),
                    Priority::Background,
                );
            }
        }
        if changed {
            self.forget();
        }
        changed
    }
    fn start(&mut self, page: PageId, size: Option<Size>, priority: Priority) {
        if self.have.contains_key(&page) {
            return;
        }
        if let Some(ctl) = self.pending.get(&page) {
            ctl.urgency.raise(priority);
            return;
        }
        if self.pending.len() >= PARALLEL * 2 {
            return;
        }
        let ctl = Ctl::new(priority).cancel_with(self.scope.child_token());
        self.pending.insert(page, ctl.clone());
        let (app, images, desk) = (self.app.clone(), self.images.clone(), self.desk.clone());
        let send = self.arrivals.0.clone();
        let tall = size.map_or(1.5, |(w, h)| h as f32 / w.max(1) as f32);
        // The longer side is what is asked for; a page of a strip is mostly cut away.
        let side = if tall > LONGEST {
            (self.side as f32 / LONGEST * tall) as u32
        } else {
            self.side
        };
        self.app.exec().spawn(async move {
            let made = app
                .page_thumbnail(page, side.min(12_000), &ctl)
                .await
                .and_then(|p| p.crop(0, 0, p.width(), (p.width() as f32 * LONGEST).ceil() as u32));
            if ctl.cancel.is_cancelled() {
                return;
            }
            let bytes = made.as_ref().map_or(0, |p| p.bytes() * 4 / 3);
            let image = made.ok().map(|p| {
                let (w, h) = p.size();
                images.rgba(w, h, p.into_pixels())
            });
            let _ = send.send(Arrival {
                page,
                cancel: ctl.cancel,
                image,
                bytes,
            });
            desk.wake();
        });
    }
    fn forget(&mut self) {
        let mut total: u64 = self.have.values().map(|s| s.bytes).sum();
        if total <= BUDGET {
            return;
        }
        // There is no room for the whole chapter: only what is looked at from now on.
        self.rest = None;
        let mut old: Vec<(u64, PageId)> = self
            .have
            .iter()
            .filter(|(_, s)| s.seen < self.clock)
            .map(|(p, s)| (s.seen, *p))
            .collect();
        old.sort_unstable();
        for (_, page) in old {
            if total <= BUDGET * 3 / 4 {
                break;
            }
            if let Some(small) = self.have.remove(&page) {
                total -= small.bytes;
            }
        }
    }
}

/// All the pages, the nearest to `around` first.
fn outwards(around: u32, pages: u32) -> impl Iterator<Item = u32> {
    let around = around.min(pages.saturating_sub(1));
    (0..pages).flat_map(move |step| {
        let after = around.checked_add(step).filter(|p| *p < pages);
        let before = around.checked_sub(step).filter(|_| step > 0);
        [after, before].into_iter().flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn nearest_first() {
        assert_eq!(outwards(2, 6).collect::<Vec<_>>(), [2, 3, 1, 4, 0, 5]);
        assert_eq!(outwards(99, 3).collect::<Vec<_>>(), [2, 1, 0]);
        assert_eq!(outwards(0, 0).count(), 0);
    }
    proptest! {
        #[test]
        fn every_page_once(around in 0..300u32, pages in 0..200u32) {
            let mut all: Vec<u32> = outwards(around, pages).collect();
            all.sort_unstable();
            prop_assert_eq!(all, (0..pages).collect::<Vec<_>>());
        }
    }
}
