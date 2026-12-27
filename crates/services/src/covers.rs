//! The picture that stands for a title.
//!
//! In order: the one the reader chose, the one kept from the source, the one the source
//! still has, the first page of something saved. Whatever is found is kept, at a size
//! that is enough for the largest place covers are shown in.
use crate::{App, palette};
use std::{io::Write, path::PathBuf};
use sumiya_cache::DiskCache;
use sumiya_core::{
    ChapterId, Context, Ctl, Error, ErrorKind, MangaId, Picture, Priority, Result, SourceId, ensure,
};
use sumiya_database::{OptionalExtension, params};
use sumiya_diagnostics::Metric;

/// Longest side of a cover kept on disk.
const KEEP: u32 = 1200;
/// A cover file this small is kept as the source sent it.
const SMALL: usize = 500 << 10;

struct Facts {
    source: SourceId,
    url: Option<String>,
    revision: i64,
    custom: bool,
    tinted: bool,
}

impl App {
    pub(crate) fn cover_cache(&self) -> &DiskCache {
        &self.0.covers
    }

    /// The cover of a title, about `width` pixels wide.
    pub async fn cover(&self, id: MangaId, width: u32, ctl: &Ctl) -> Result<Picture> {
        let _timer = Metric::Cover.timer();
        let app = self.clone();
        let (facts, key, cached) = self.exec().disk(ctl, move || {
            let facts = app.database().read(|db| {
                Ok(db.prepare_cached(
                    "SELECT source,cover_url,cover_revision,custom_cover,tint IS NOT NULL FROM manga WHERE id=?",
                )?.query_row([id.0], |r| Ok(Facts {
                    source: SourceId(r.get(0)?),
                    url: r.get(1)?,
                    revision: r.get(2)?,
                    custom: r.get(3)?,
                    tinted: r.get(4)?,
                }))?)
            })?;
            let key = format!("{id}-{}", facts.revision);
            let cached = if facts.custom {
                std::fs::read(app.paths().custom_cover(id, facts.revision)).ok()
            } else {
                app.cover_cache().read(&key).ok().flatten()
            };
            Ok((facts, key, cached))
        }).await?;
        if let Some(bytes) = cached {
            match self.decode_cover(id, width, &facts, bytes, ctl).await {
                Ok(picture) => return Ok(picture),
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) => tracing::debug!(%id, "damaged cover: {e:#}"),
            }
        }
        let bytes = self.cover_bytes(id, key, &facts, ctl).await?;
        self.decode_cover(id, width, &facts, bytes, ctl).await
    }

    async fn decode_cover(
        &self,
        id: MangaId,
        width: u32,
        facts: &Facts,
        bytes: Vec<u8>,
        ctl: &Ctl,
    ) -> Result<Picture> {
        let app = self.clone();
        let revision = facts.revision;
        let tinted = facts.tinted;
        self.exec()
            .cpu(ctl, move || {
                // Covers are about half again as tall as wide.
                let picture = sumiya_reader::decode_scaled(&bytes, width.saturating_mul(8) / 5)?;
                if !tinted {
                    let tint = palette::tint(&picture);
                    let library = app.library().clone();
                    app.exec().clone().spawn(async move {
                        let work = library.clone();
                        let _ = library
                            .exec()
                            .disk(&Ctl::new(Priority::Background), move || {
                                work.set_tint(id, revision, tint)
                            })
                            .await;
                    });
                }
                Ok(picture)
            })
            .await
    }

    async fn cover_bytes(
        &self,
        id: MangaId,
        key: String,
        facts: &Facts,
        ctl: &Ctl,
    ) -> Result<Vec<u8>> {
        let mut failure = Error::new(ErrorKind::NotFound, "no cover");
        if let Some(url) = facts.url.as_deref().filter(|_| !facts.source.is_local())
            && !self.settings().network.offline
        {
            match self.gateway().cover(facts.source, url, ctl).await {
                Ok(bytes) => return self.keep_cover(key, bytes, ctl).await,
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) => failure = e,
            }
        }
        // The first saved chapter and old thumbnails only matter on a cache miss.
        let local = facts.source.is_local();
        let db = self.database().clone();
        let (saved, thumbnail) = self.exec().disk(ctl, move || db.read(|db| {
            let saved = db.prepare_cached(if local {
                "SELECT id,url FROM chapter WHERE manga=? AND offline ORDER BY position DESC LIMIT 1"
            } else {
                "SELECT id,NULL FROM chapter WHERE manga=? AND offline ORDER BY number IS NULL,number,position DESC LIMIT 1"
            })?.query_row([id.0], |r| Ok((ChapterId(r.get(0)?), r.get::<_,Option<String>>(1)?.map(PathBuf::from)))).optional()?;
            let thumbnail = db.prepare_cached("SELECT thumbnail FROM artwork WHERE manga=?")?
                .query_row([id.0], |r| r.get::<_, Option<Vec<u8>>>(0)).optional()?.flatten();
            Ok((saved, thumbnail))
        })).await?;
        if let Some((chapter, book)) = saved {
            let page = match book {
                Some(path) => {
                    let (app, inner) = (self.clone(), ctl.clone());
                    self.exec()
                        .disk(ctl, move || {
                            let book = app.0.pages.shelf.open(&path, &inner)?;
                            Ok(book.page(book.cover_page(), &inner)?.to_vec())
                        })
                        .await
                }
                None => match self.downloads().page(chapter, 0, ctl).await {
                    Ok(page) => {
                        self.exec()
                            .disk(ctl, move || Ok(page.read()?.to_vec()))
                            .await
                    }
                    Err(e) => Err(e),
                },
            };
            match page {
                Ok(bytes) => return self.keep_cover(key, bytes, ctl).await,
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) => failure = e,
            }
        }
        // Small, from version 0.2, but better than nothing.
        thumbnail.ok_or(failure)
    }

    /// A small square file with the cover, for places that only take files.
    pub(crate) async fn cover_file(&self, id: MangaId, ctl: &Ctl) -> Result<PathBuf> {
        let picture = self.cover(id, 160, ctl).await?;
        let file = self
            .paths()
            .covers()
            .join("square")
            .join(format!("{id}.jpg"));
        let bytes = self
            .exec()
            .cpu(ctl, move || {
                let (w, h) = picture.size();
                let side = w.min(h);
                // Faces and titles are in the upper part of a cover.
                encode(&picture.crop((w - side) / 2, 0, side, side)?)
            })
            .await?;
        self.exec()
            .disk(ctl, move || {
                std::fs::create_dir_all(
                    file.parent().or_kind(ErrorKind::Internal, "cover folder")?,
                )?;
                std::fs::write(&file, bytes)?;
                Ok(file)
            })
            .await
    }

    /// Store a cover and give back what was stored.
    async fn keep_cover(&self, key: String, bytes: Vec<u8>, ctl: &Ctl) -> Result<Vec<u8>> {
        let bytes = self
            .exec()
            .cpu(ctl, move || {
                let head = sumiya_reader::probe(&bytes)?;
                let (w, h) = head.size();
                if bytes.len() <= SMALL && w.max(h) <= KEEP * 2 {
                    Ok(bytes)
                } else {
                    encode(&sumiya_reader::decode_scaled(&bytes, KEEP)?)
                }
            })
            .await?;
        let cache = self.cover_cache().clone();
        self.exec()
            .disk(ctl, move || {
                cache.put(&key, &bytes)?;
                Ok(bytes)
            })
            .await
    }

    /// Use a picture from the disk, or a page of the title, as its cover.
    pub async fn set_cover(&self, id: MangaId, bytes: Vec<u8>) -> Result<()> {
        let ctl = Ctl::new(Priority::Visible);
        let (encoded, tint) = self
            .exec()
            .cpu(&ctl, move || {
                let picture = sumiya_reader::decode_scaled(&bytes, KEEP)?;
                Ok((encode(&picture)?, palette::tint(&picture)))
            })
            .await?;
        let app = self.clone();
        self.exec()
            .disk(&ctl, move || {
                let folder = app.paths().covers().join("custom");
                std::fs::create_dir_all(&folder)?;
                let mut staged = tempfile::NamedTempFile::new_in(&folder)?;
                staged.write_all(&encoded)?;
                staged.as_file().sync_all()?;
                let mut placed = None;
                // The next file name belongs to us only once we have the write turn.
                app.database()
                    .write(|tx| {
                        let revision: i64 = tx.query_row(
                            "SELECT cover_revision+1 FROM manga WHERE id=?",
                            [id.0],
                            |r| r.get(0),
                        )?;
                        let file = app.paths().custom_cover(id, revision);
                        staged.persist(&file).map_err(|e| e.error)?;
                        placed = Some(file);
                        tx.query_row(
                            "UPDATE manga SET custom_cover=1,cover_revision=?,tint=? WHERE id=?
                             RETURNING id",
                            params![revision, tint, id.0],
                            |_| Ok(()),
                        )?;
                        Ok(())
                    })
                    .inspect_err(|_| {
                        if let Some(file) = placed {
                            let _ = std::fs::remove_file(file);
                        }
                    })?;
                app.exec().emit(sumiya_core::Event::Manga(vec![id]));
                Ok(())
            })
            .await
    }
    /// Go back to the cover of the source.
    pub async fn reset_cover(&self, id: MangaId) -> Result<()> {
        self.query(move |library| library.set_custom_cover(id, false))
            .await?;
        Ok(())
    }
}

/// JPEG for opaque pictures, PNG when transparency has to survive.
fn encode(picture: &Picture) -> Result<Vec<u8>> {
    use image::{ExtendedColorType, ImageEncoder};
    let (w, h) = picture.size();
    let mut out = Vec::new();
    if picture.is_opaque() {
        let rgb: Vec<u8> = picture
            .quads()
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88)
            .write_image(&rgb, w, h, ExtendedColorType::Rgb8)
            .or_kind(ErrorKind::Internal, "encoding a cover")?;
    } else {
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(picture.pixels(), w, h, ExtendedColorType::Rgba8)
            .or_kind(ErrorKind::Internal, "encoding a cover")?;
    }
    ensure!(!out.is_empty(), Internal, "empty cover");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_damaged_cached_cover_falls_back_to_the_kept_thumbnail() {
        let b = crate::testing::Bench::new(1);
        let id = b.titles[0];
        let image = encode(&Picture::solid(16, 24, [50, 20, 10, 255]).unwrap()).unwrap();
        b.app
            .database()
            .write(|tx| {
                tx.execute(
                    "INSERT INTO artwork(manga,url,thumbnail) VALUES(?,'',?)",
                    params![id.0, image],
                )?;
                Ok(())
            })
            .unwrap();
        let revision = b.app.library().manga(id).unwrap().cover_revision;
        b.app
            .cover_cache()
            .put(&format!("{id}-{revision}"), &[])
            .unwrap();
        let picture = b
            .run(b.app.cover(id, 32, &Ctl::new(Priority::Visible)))
            .unwrap();
        assert_eq!(picture.size(), (16, 24));
        b.app.shutdown();
    }

    #[test]
    fn a_failed_cover_write_keeps_the_chosen_picture_and_revision() {
        let b = crate::testing::Bench::new(1);
        let id = b.titles[0];
        let image = |color| encode(&Picture::solid(16, 24, color).unwrap()).unwrap();
        b.run(b.app.set_cover(id, image([50, 20, 10, 255])))
            .unwrap();
        let revision = b.app.library().manga(id).unwrap().cover_revision;
        let next = b.app.paths().custom_cover(id, revision + 1);
        std::fs::create_dir(&next).unwrap();
        let events = b.app.exec().bus().subscribe(None);
        assert!(
            b.run(b.app.set_cover(id, image([20, 50, 10, 255])))
                .is_err()
        );
        assert_eq!(b.app.library().manga(id).unwrap().cover_revision, revision);
        assert!(
            !events
                .drain()
                .contains(&sumiya_core::Event::Manga(vec![id]))
        );
        let ctl = Ctl::new(Priority::Visible);
        let kept = b.run(b.app.cover(id, 32, &ctl)).unwrap();
        let pixel = kept.quads()[0];
        assert!(pixel[0] > pixel[1]);
        b.app.shutdown();
    }

    #[test]
    fn a_rejected_cover_leaves_no_new_file() {
        let b = crate::testing::Bench::new(1);
        let id = b.titles[0];
        let revision = b.app.library().manga(id).unwrap().cover_revision;
        b.app
            .database()
            .write(|tx| {
                tx.execute_batch(
                    "CREATE TRIGGER reject BEFORE UPDATE OF custom_cover ON manga
                     BEGIN SELECT RAISE(ABORT,'no cover'); END;",
                )?;
                Ok(())
            })
            .unwrap();
        let image = encode(&Picture::solid(16, 24, [0, 0, 0, 255]).unwrap()).unwrap();
        assert!(b.run(b.app.set_cover(id, image)).is_err());
        assert!(!b.app.paths().custom_cover(id, revision + 1).exists());
        assert!(!b.app.library().has_custom_cover(id).unwrap());
        b.app.shutdown();
    }

    #[test]
    fn covers_are_encoded_by_need() {
        let solid = encode(&Picture::solid(60, 90, [200, 30, 40, 255]).unwrap()).unwrap();
        assert_eq!(sumiya_reader::probe(&solid).unwrap().size(), (60, 90));
        assert!(solid.starts_with(&[0xff, 0xd8]));
        let clear = encode(&Picture::solid(8, 8, [1, 2, 3, 100]).unwrap()).unwrap();
        assert!(clear.starts_with(b"\x89PNG"));
    }
}
