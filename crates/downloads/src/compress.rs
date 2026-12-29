//! Pages written again in the format the reader chose: before their chapter is saved, or later.
use crate::{Downloads, check, fetch::MAX_PAGES, storage};
use futures_util::{StreamExt, stream};
use std::io::Write;
use sumiya_core::{
    CancellationToken, ChapterId, Context, Ctl, ErrorKind, PageFormat, PageId, Picture, Result,
    ensure,
};
use sumiya_reader::{Bytes, DecodeOptions, ImageFormat, decode, encode, probe};

/// Hundredths of its bytes a page may keep, or it stays as it came.
const WORTH: usize = 85;
/// The same for a page already in the chosen format. Writing it again at the same quality
/// never saves this much, so pausing a download or compressing twice does not spoil it.
const AGAIN: usize = 40;
/// Pages of one chapter worked on at the same time.
const TOGETHER: usize = if cfg!(target_os = "android") { 1 } else { 4 };

impl Downloads {
    /// The format and the quality of the settings, unless pages stay as they come.
    fn chosen(&self) -> Option<(ImageFormat, u8)> {
        let settings = (self.0.settings)();
        let format = match settings.downloads.format {
            PageFormat::Original => return None,
            PageFormat::Jpeg => ImageFormat::Jpeg,
            PageFormat::Webp => ImageFormat::Webp,
            PageFormat::Avif => ImageFormat::Avif,
            PageFormat::Jxl => ImageFormat::Jxl,
        };
        Some((format, settings.downloads.quality()))
    }

    /// Make the pages of a complete chapter smaller, if the settings say so. Whatever goes
    /// wrong, the chapter that came is not lost.
    pub(crate) async fn compress(&self, chapter: ChapterId, pages: u32, ctl: &Ctl) -> Result<()> {
        let Some((format, quality)) = self.chosen() else {
            return Ok(());
        };
        let mut work = stream::iter(0..pages)
            .map(|index| async move {
                let page = PageId::new(chapter, index);
                (index, self.compress_page(page, format, quality, ctl).await)
            })
            .buffer_unordered(TOGETHER);
        while let Some((index, result)) = work.next().await {
            match result {
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) => {
                    tracing::warn!(chapter = chapter.0, index, "compressing a page: {e:#}");
                }
                Ok(()) => {}
            }
        }
        Ok(())
    }

    async fn compress_page(
        &self,
        page: PageId,
        format: ImageFormat,
        quality: u8,
        ctl: &Ctl,
    ) -> Result<()> {
        let raw = self
            .disk(ctl, move |i| {
                storage::read_page(&i.paths.page(page.chapter, page.index))
            })
            .await?;
        let Some(made) = self.shrink(page, raw, format, quality, ctl).await? else {
            return Ok(());
        };
        self.disk(ctl, move |i| {
            let file = i.paths.page(page.chapter, page.index);
            std::fs::create_dir_all(i.paths.temp())?;
            let mut staged = tempfile::NamedTempFile::new_in(i.paths.temp())?;
            staged.write_all(&made)?;
            // Like the arrival of a page: in one step, and never while the chapter changes.
            i.db.write(|_| {
                ensure!(file.is_file(), Conflict, "page {} is gone", page.index);
                staged.persist(&file).map_err(|e| e.error)?;
                Ok(())
            })
        })
        .await
    }

    /// The page made smaller, or nothing if it stays: also when it cannot be written again.
    async fn shrink(
        &self,
        page: PageId,
        raw: Bytes,
        format: ImageFormat,
        quality: u8,
        ctl: &Ctl,
    ) -> Result<Option<Vec<u8>>> {
        let cancel = ctl.cancel.clone();
        let made = self
            .0
            .exec
            .cpu(ctl, move || smaller(&raw, format, quality, cancel))
            .await;
        match made {
            Err(e) if e.is_cancelled() => Err(e),
            Err(e) => {
                let (chapter, index) = (page.chapter.0, page.index);
                // Such as a strip too tall for WebP.
                if e.kind() == ErrorKind::Unsupported {
                    tracing::debug!(chapter, index, "page kept as it is: {e:#}");
                } else {
                    tracing::warn!(chapter, index, "page kept as it is: {e:#}");
                }
                Ok(None)
            }
            made => made,
        }
    }

    /// Make the pages of a chapter saved earlier smaller, wherever it is. Returns the bytes
    /// given back. Nothing changes until all the new pages are ready.
    pub async fn compress_saved(&self, chapter: ChapterId, ctl: &Ctl) -> Result<u64> {
        let Some((format, quality)) = self.chosen() else {
            return Ok(0);
        };
        let _guard = self.guard(chapter);
        let row = self
            .disk(ctl, move |i| storage::saved_place(i, chapter))
            .await?;
        let pages = row
            .pages
            .filter(|n| (1..=MAX_PAGES).contains(n))
            .or_kind(ErrorKind::Corrupt, "the length of the chapter is unknown")?;
        let stage = self.stage(ctl).await?;
        let (spot, folder) = (&row.spot, stage.path());
        let mut work = stream::iter(0..pages)
            .map(|index| async move {
                let (from, inner) = (spot.clone(), ctl.clone());
                let raw = self
                    .disk(ctl, move |i| {
                        storage::page_at(i, &from, index, &inner)?.read()
                    })
                    .await?;
                let before = raw.len();
                let page = PageId::new(chapter, index);
                let Some(made) = self.shrink(page, raw, format, quality, ctl).await? else {
                    return Ok(None);
                };
                let freed = (before - made.len()) as u64;
                let file = storage::page_file(folder, index);
                self.disk(ctl, move |_| {
                    let mut file = std::fs::File::create(file)?;
                    file.write_all(&made)?;
                    // The page it replaces may not be anywhere else.
                    Ok(file.sync_all()?)
                })
                .await?;
                Ok(Some((index, freed)))
            })
            .buffer_unordered(TOGETHER);
        let (mut wanted, mut freed) = (Vec::new(), 0);
        let mut ready = Ok(());
        while let Some(done) = work.next().await {
            match done {
                Ok(None) => {}
                Ok(Some((index, bytes))) => {
                    wanted.push(index);
                    freed += bytes;
                }
                Err(e) => {
                    ready = Err(e);
                    break;
                }
            }
        }
        drop(work);
        if ready.is_ok() && wanted.is_empty() {
            return Ok(0);
        }
        wanted.sort_unstable();
        self.replace_pages(chapter, row, pages, wanted, stage, ready, ctl)
            .await?;
        Ok(freed)
    }
}

/// The page in another format, or nothing if it is better off as it is.
fn smaller(
    raw: &[u8],
    format: ImageFormat,
    quality: u8,
    cancel: CancellationToken,
) -> Result<Option<Vec<u8>>> {
    // Only the first frame of an animation would be left, and a page cut short would
    // no longer be recognised as one to repair.
    let head = probe(raw)?;
    if head.animated || !check::check(raw)?.whole {
        return Ok(None);
    }
    let options = DecodeOptions {
        cancel,
        ..DecodeOptions::default()
    };
    let picture = decode(raw, &options)?;
    if format == ImageFormat::Jpeg && !Picture::all_opaque(picture.pixels()) {
        return Ok(None);
    }
    let made = encode(&picture, format, quality)?;
    let share = if head.format == format { AGAIN } else { WORTH };
    if made.len() * 100 > raw.len() * share {
        return Ok(None);
    }
    // The page that came is about to go: this one has to open, on this very computer.
    ensure!(
        check::check(&made)?.whole && decode(&made, &options)?.size() == picture.size(),
        Internal,
        "the {} made from a page does not match it",
        format.name()
    );
    Ok(Some(made))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMATS: [ImageFormat; 4] = [
        ImageFormat::Jpeg,
        ImageFormat::Webp,
        ImageFormat::Avif,
        ImageFormat::Jxl,
    ];
    /// Soft shapes with some grain, as a PNG: large, and easy to make smaller.
    fn page(alpha: u8) -> Vec<u8> {
        grainy(alpha, 3)
    }
    /// `grain` is in bits: 0 is smooth, 6 is like sand.
    fn grainy(alpha: u8, grain: u32) -> Vec<u8> {
        let mut seed = 7u32;
        let picture = image::RgbaImage::from_fn(240, 320, |x, y| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let wave = ((x as f32 * 0.05).sin() + (y as f32 * 0.04).cos()) * 30. + 90.;
            let v = wave as u8 + ((seed >> 16) % (1 << grain)) as u8;
            image::Rgba([v, v, v, if y < 9 { alpha } else { 255 }])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }
    fn run(raw: &[u8], format: ImageFormat, quality: u8) -> Option<Vec<u8>> {
        smaller(raw, format, quality, CancellationToken::new()).unwrap()
    }

    #[test]
    fn a_second_pass_leaves_the_page_alone() {
        let options = DecodeOptions::default();
        for grain in [0, 3, 6] {
            let raw = grainy(255, grain);
            for format in FORMATS {
                for quality in [30, 80] {
                    let page = decode(&raw, &options).unwrap();
                    let once = encode(&page, format, quality).unwrap();
                    let twice = encode(&decode(&once, &options).unwrap(), format, quality).unwrap();
                    let share = twice.len() * 100 / once.len();
                    // Well above the limit, not just past it.
                    assert!(
                        share >= AGAIN + 10,
                        "{format:?} {grain} {quality}: {share}%"
                    );
                    assert!(run(&once, format, quality).is_none());
                }
            }
        }
    }

    #[test]
    fn a_page_in_the_same_format_can_still_become_much_smaller() {
        let options = DecodeOptions::default();
        let page = decode(&grainy(255, 5), &options).unwrap();
        for format in FORMATS {
            let fine = encode(&page, format, 95).unwrap();
            assert!(run(&fine, format, 30).is_some(), "{format:?}");
        }
    }

    #[test]
    fn what_would_lose_more_than_bytes_stays() {
        // JPEG would fill the transparent part.
        let clear = page(0);
        assert!(run(&clear, ImageFormat::Jpeg, 60).is_none());
        assert!(run(&clear, ImageFormat::Webp, 60).is_some());
        // Cut short: it has to be recognised later.
        let whole = page(255);
        assert!(run(&whole[..whole.len() - 20], ImageFormat::Webp, 60).is_none());
        let mut frames = Vec::new();
        {
            let mut gif = image::codecs::gif::GifEncoder::new(&mut frames);
            for shade in [0, 200] {
                let still = image::RgbaImage::from_pixel(64, 64, image::Rgba([shade, 9, 9, 255]));
                gif.encode_frame(image::Frame::new(still)).unwrap();
            }
        }
        assert!(run(&frames, ImageFormat::Jpeg, 30).is_none());
    }

    #[test]
    fn a_stopped_download_stops_here_too() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let error = smaller(&page(255), ImageFormat::Avif, 60, cancel).unwrap_err();
        assert!(error.is_cancelled());
    }
}
