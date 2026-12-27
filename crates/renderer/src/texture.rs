//! Pages as GPU textures.
use rune::{El, GpuBudget, Image, ImageCache, PixelsWrap, Waker, el};
use std::{collections::HashSet, sync::Arc};
use sumiya_core::{Context, ErrorKind, Picture, Result};
use sumiya_diagnostics::{Gauge, Metric};

/// The largest side Rune accepts for one image.
const LIMIT: u32 = 8192;
/// Size of the pieces of anything larger.
const PIECE: u32 = 4096;
/// Pixels shared by neighbouring pieces: context for the filter, never shown twice.
const OVERLAP: u32 = 32;

/// Turns pictures into textures. Rune decides which of them stay on the GPU, within the
/// budget given here.
pub struct Textures {
    cache: ImageCache,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextureStats {
    pub resident_bytes: u64,
    pub resident: usize,
    pub budget: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    /// Pixels this piece is responsible for.
    from: u32,
    to: u32,
    /// Pixels it holds, including the overlap.
    start: u32,
    end: u32,
}
fn spans(len: u32) -> impl ExactSizeIterator<Item = Span> + Clone {
    let width = if len <= LIMIT { LIMIT } else { PIECE };
    (0..len).step_by(width as usize).map(move |from| {
        let to = len.min(from.saturating_add(width));
        Span {
            from,
            to,
            start: from.saturating_sub(OVERLAP),
            end: to.saturating_add(OVERLAP).min(len),
        }
    })
}

struct Piece {
    image: Image,
    x: Span,
    y: Span,
    /// Rune shares one decode and upload for identical pieces, even far apart.
    first: bool,
}
struct Inner {
    size: (u32, u32),
    opaque: bool,
    pieces: Vec<Piece>,
    /// What was counted when the page became ready, once per distinct piece.
    bytes: i64,
    textures: i64,
}
impl Drop for Inner {
    fn drop(&mut self) {
        Gauge::TextureBytes.add(-self.bytes);
        Gauge::TextureCount.add(-self.textures);
    }
}

/// A page ready to be drawn at any size. Cloning shares the textures.
#[derive(Clone)]
pub struct PageTexture(Arc<Inner>);

impl PartialEq for PageTexture {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::hash::Hash for PageTexture {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

impl Textures {
    /// `wake` is called when something finishes loading in the background.
    pub fn new(wake: Waker) -> Self {
        Self {
            cache: ImageCache::new(wake),
        }
    }
    pub fn set_budget(bytes: u64) {
        ImageCache::set_gpu_budget(Some(GpuBudget {
            resident: bytes,
            volatile: 0,
        }));
    }
    pub fn stats() -> TextureStats {
        let gpu = ImageCache::gpu_stats();
        TextureStats {
            resident_bytes: gpu.resident_bytes,
            resident: gpu.textures,
            budget: ImageCache::gpu_budget().map_or(0, |b| b.resident),
        }
    }

    /// Prepare a picture and start sending it to the GPU. Blocks while the levels are
    /// built, so call it from a worker thread.
    pub fn load(&self, picture: &Picture) -> Result<PageTexture> {
        let _timer = Metric::Upload.timer();
        let (width, height) = picture.size();
        let (xs, ys) = (spans(width), spans(height));
        let count = xs.len() * ys.len();
        let mut pieces = Vec::with_capacity(count);
        let mut seen = HashSet::new();
        for y in ys {
            for x in xs.clone() {
                // A whole picture is shared as it is; only pieces are copied out.
                let part = picture.crop(x.start, y.start, x.end - x.start, y.end - y.start)?;
                let (w, h) = part.size();
                let image = self.cache.rgba(w, h, part.into_pixels());
                let first = count == 1 || seen.insert(image.id());
                if first {
                    // Rune can begin uploading as soon as this piece finishes decoding.
                    image.warm();
                }
                pieces.push(Piece { image, x, y, first });
            }
        }
        let (mut bytes, mut textures) = (0, 0);
        for piece in pieces.iter().filter(|p| p.first) {
            piece
                .image
                .wait()
                .map_err(|e| sumiya_core::Error::new(ErrorKind::Gpu, e.0.clone()))
                .and_then(|size| {
                    (size == [piece.x.end - piece.x.start, piece.y.end - piece.y.start])
                        .then_some(())
                        .or_kind(ErrorKind::Internal, "texture of an unexpected size")
                })?;
            bytes += piece.image.decoded_bytes() as i64;
            textures += 1;
        }
        Gauge::TextureBytes.add(bytes);
        Gauge::TextureCount.add(textures);
        Ok(PageTexture(Arc::new(Inner {
            size: (width, height),
            opaque: picture.is_opaque(),
            pieces,
            bytes,
            textures,
        })))
    }
}

impl PageTexture {
    pub fn size(&self) -> (u32, u32) {
        self.0.size
    }
    /// Nothing shows through it.
    pub fn is_opaque(&self) -> bool {
        self.0.opaque
    }
    fn images(&self) -> impl Iterator<Item = &Image> {
        self.0.pieces.iter().filter(|p| p.first).map(|p| &p.image)
    }
    /// Memory kept by the pixels and their smaller levels, counting shared pieces once.
    pub fn bytes(&self) -> u64 {
        self.images()
            .map(|image| image.decoded_bytes() as u64)
            .sum()
    }

    /// The page filling `width` × `height` points on a screen with `scale` pixels per
    /// point.
    pub fn paint(&self, width: f32, height: f32, scale: f32) -> El {
        let scale = scale.max(0.25);
        let (sx, sy) = (width / self.0.size.0 as f32, height / self.0.size.1 as f32);
        // One texel per pixel: nothing to filter, and nothing that could blur.
        let exact = (width * scale - self.0.size.0 as f32).abs() < 0.51
            && (height * scale - self.0.size.1 as f32).abs() < 0.51;
        // While a finer copy is on its way, four samples a quarter of a pixel off centre
        // stand in for the area a screen pixel covers. Drawn over each other at 1/n they
        // average, which only works for opaque pages.
        let area = !exact && self.0.opaque && (sx * scale).max(sy * scale) < 0.92;
        let mut page = el().size(width, height);
        for piece in &self.0.pieces {
            let (x, y) = (piece.x, piece.y);
            // Both sides of a seam round the same number, so they always meet.
            let snap = |v: f32| (v * scale).round() / scale;
            let (left, top) = (snap(x.from as f32 * sx), snap(y.from as f32 * sy));
            let (right, bottom) = (snap(x.to as f32 * sx), snap(y.to as f32 * sy));
            let (w, h) = (right - left, bottom - top);
            if w <= 0. || h <= 0. {
                continue;
            }
            let pixels = piece.image.pixels();
            let mut plane = el().absolute(left, top).size(w, h);
            if self.0.pieces.len() == 1 && !area {
                plane = plane.pixels(pixels);
            } else {
                let origin = [x.start as f32 * sx - left, y.start as f32 * sy - top];
                let samples: &[(f32, f32)] = if area {
                    &[(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)]
                } else {
                    &[(0., 0.)]
                };
                let off = 0.25 / scale;
                for (i, &(dx, dy)) in samples.iter().enumerate() {
                    let rect = [
                        origin[0] + off * dx,
                        origin[1] + off * dy,
                        (x.end - x.start) as f32 * sx,
                        (y.end - y.start) as f32 * sy,
                    ];
                    plane = plane.child(
                        el().absolute(0., 0.)
                            .size(w, h)
                            .pixels_wrap(pixels, rect, PixelsWrap::Extend)
                            .opacity(1. / (i + 1) as f32),
                    );
                }
            }
            page = page.child(plane);
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn pieces_cover_everything_once(len in 1..=65_000u32) {
            let mut at = 0;
            for s in spans(len) {
                prop_assert_eq!(s.from, at);
                prop_assert!(s.start <= s.from && s.from < s.to && s.to <= s.end && s.end <= len);
                prop_assert!(s.end - s.start <= LIMIT);
                at = s.to;
            }
            prop_assert_eq!(at, len);
        }
    }

    // Both tests use the process-wide texture gauges.
    static LOADING: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn textures_are_counted_until_the_last_copy_goes_away() {
        let _turn = LOADING.lock().unwrap();
        let textures = Textures::new(Arc::new(|| {}));
        let gauges = || (Gauge::TextureCount.get(), Gauge::TextureBytes.get());
        let before = gauges();
        let page = textures
            .load(&Picture::solid(64, 13_000, [9, 9, 9, 255]).unwrap())
            .unwrap();
        let copy = page.clone();
        let bytes = page.bytes() as i64;
        drop(page);
        // Two identical middle pieces share one texture.
        assert_eq!(gauges(), (before.0 + 3, before.1 + bytes));
        drop(copy);
        assert_eq!(gauges(), before);
    }

    #[test]
    fn long_strips_are_cut_and_small_pages_shared() {
        let _turn = LOADING.lock().unwrap();
        let textures = Textures::new(Arc::new(|| {}));
        let strip = textures
            .load(&Picture::solid(64, 13_000, [9, 9, 9, 255]).unwrap())
            .unwrap();
        assert_eq!((strip.size(), strip.0.pieces.len()), ((64, 13_000), 4));
        // Removing one identical middle piece changes the height, not the memory.
        let shorter = textures
            .load(&Picture::solid(64, 13_000 - PIECE, [9, 9, 9, 255]).unwrap())
            .unwrap();
        assert!(shorter.bytes() >= 64 * 8_904 * 4);
        assert_eq!(strip.bytes(), shorter.bytes());
        let page = Picture::solid(300, 400, [1, 2, 3, 255]).unwrap();
        let shared = textures.load(&page).unwrap();
        assert_eq!(shared.0.pieces.len(), 1);
        assert!(shared == shared.clone() && shared != strip);
    }
}
