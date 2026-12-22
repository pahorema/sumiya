//! The picture that stands for a title.
//!
//! In order: the one the reader chose, the one kept from the source, the one the source
//! still has, the first page of something saved. Whatever is found is kept, at a size
//! that is enough for the largest place covers are shown in.
use crate::{App, palette};
use std::path::PathBuf;
use sumiya_cache::DiskCache;
use sumiya_core::{
    ChapterId, Context, Ctl, Error, ErrorKind, MangaId, Picture, Priority, Result, SourceId, ensure,
};
use sumiya_database::OptionalExtension;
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
    thumbnail: Option<Vec<u8>>,
    /// A chapter whose pages are here, and its address if it is a book.
    saved: Option<(ChapterId, Option<PathBuf>)>,
}

impl App {
    pub(crate) fn cover_cache(&self) -> &DiskCache {
        &self.0.covers
    }
    fn custom_cover(&self, id: MangaId, revision: i64) -> PathBuf {
        // Outside the cache folder proper: trimming must never reach it.
        self.paths()
            .covers()
            .join("custom")
            .join(format!("{id}-{revision}.img"))
    }

    /// The cover of a title, about `width` pixels wide.
    pub async fn cover(&self, id: MangaId, width: u32, ctl: &Ctl) -> Result<Picture> {
        let _timer = Metric::Cover.timer();
        let facts = self.cover_facts(id, ctl).await?;
        let bytes = self.cover_bytes(id, &facts, ctl).await?;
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

    async fn cover_facts(&self, id: MangaId, ctl: &Ctl) -> Result<Facts> {
        let app = self.clone();
        self.exec()
            .disk(ctl, move || {
                app.database().read(|db| {
                    let (source, url, revision, custom, tinted, thumbnail) = db
                        .prepare_cached(
                            "SELECT m.source,m.cover_url,m.cover_revision,m.custom_cover,m.tint IS NOT NULL,a.thumbnail
                             FROM manga m LEFT JOIN artwork a ON a.manga=m.id WHERE m.id=?",
                        )?
                        .query_row([id.0], |r| {
                            Ok((
                                SourceId(r.get(0)?),
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        })?;
                    let saved = db
                        .prepare_cached(
                            "SELECT id,url FROM chapter WHERE manga=? AND offline ORDER BY number IS NULL,number,position DESC LIMIT 1",
                        )?
                        .query_row([id.0], |r| Ok((ChapterId(r.get(0)?), r.get::<_, String>(1)?)))
                        .optional()?
                        .map(|(chapter, url)| (chapter, source.is_local().then(|| PathBuf::from(url))));
                    Ok(Facts {
                        source,
                        url,
                        revision,
                        custom,
                        tinted,
                        thumbnail,
                        saved,
                    })
                })
            })
            .await
    }

    async fn cover_bytes(&self, id: MangaId, facts: &Facts, ctl: &Ctl) -> Result<Vec<u8>> {
        let key = format!("{id}-{}", facts.revision);
        let kept = {
            let (cache, key) = (self.cover_cache().clone(), key.clone());
            let custom = facts.custom.then(|| self.custom_cover(id, facts.revision));
            self.exec()
                .disk(ctl, move || match custom {
                    Some(file) => Ok(Some(std::fs::read(file)?)),
                    None => cache.read(&key),
                })
                .await
        };
        if let Ok(Some(bytes)) = kept {
            return Ok(bytes);
        }
        let mut failure = Error::new(ErrorKind::NotFound, "no cover");
        if let Some(url) = facts.url.clone().filter(|_| !facts.source.is_local())
            && !self.settings().network.offline
        {
            match self.gateway().cover(facts.source, &url, ctl).await {
                Ok(bytes) => return self.keep_cover(key, bytes, ctl).await,
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) => failure = e,
            }
        }
        if let Some((chapter, book)) = &facts.saved {
            let page = match book {
                Some(path) => {
                    let (app, path, inner) = (self.clone(), path.clone(), ctl.clone());
                    self.exec()
                        .disk(ctl, move || {
                            let book = app.0.pages.shelf.open(&path, &inner)?;
                            Ok(book.page(book.cover_page(), &inner)?.to_vec())
                        })
                        .await
                }
                None => {
                    let file = self.paths().page(*chapter, 0);
                    self.exec()
                        .disk(ctl, move || Ok(std::fs::read(file)?))
                        .await
                }
            };
            match page {
                Ok(bytes) => return self.keep_cover(key, bytes, ctl).await,
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) => failure = e,
            }
        }
        // Small, from version 0.2, but better than nothing.
        facts.thumbnail.clone().ok_or(failure)
    }

    /// A small square file with the cover, for places that only take files.
    pub(crate) async fn cover_file(&self, id: MangaId, ctl: &Ctl) -> Result<PathBuf> {
        let picture = self.cover(id, 160, ctl).await?;
        let file = self
            .paths()
            .covers()
            .join("square")
            .join(format!("{id}.jpg"));
        self.exec()
            .disk(ctl, move || {
                let (w, h) = picture.size();
                let side = w.min(h);
                // Faces and titles are in the upper part of a cover.
                let square = picture.crop((w - side) / 2, 0, side, side)?;
                std::fs::create_dir_all(
                    file.parent().or_kind(ErrorKind::Internal, "cover folder")?,
                )?;
                std::fs::write(&file, encode(&square)?)?;
                Ok(file)
            })
            .await
    }

    /// Store a cover and give back what was stored.
    async fn keep_cover(&self, key: String, bytes: Vec<u8>, ctl: &Ctl) -> Result<Vec<u8>> {
        let app = self.clone();
        self.exec()
            .cpu(ctl, move || {
                let head = sumiya_reader::probe(&bytes)?;
                let (w, h) = head.size();
                let bytes = if bytes.len() <= SMALL && w.max(h) <= KEEP * 2 {
                    bytes
                } else {
                    encode(&sumiya_reader::decode_scaled(&bytes, KEEP)?)?
                };
                app.cover_cache().put(&key, &bytes)?;
                Ok(bytes)
            })
            .await
    }

    /// Use a picture from the disk, or a page of the title, as its cover.
    pub async fn set_cover(&self, id: MangaId, bytes: Vec<u8>) -> Result<()> {
        let app = self.clone();
        let ctl = Ctl::new(Priority::Visible);
        self.exec()
            .cpu(&ctl, move || {
                let picture = sumiya_reader::decode_scaled(&bytes, KEEP)?;
                let encoded = encode(&picture)?;
                let revision = app.library().set_custom_cover(id, true)?;
                let file = app.custom_cover(id, revision);
                std::fs::create_dir_all(
                    file.parent().or_kind(ErrorKind::Internal, "cover folder")?,
                )?;
                std::fs::write(&file, encoded)?;
                app.library()
                    .set_tint(id, revision, palette::tint(&picture))?;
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
    fn covers_are_encoded_by_need() {
        let solid = encode(&Picture::solid(60, 90, [200, 30, 40, 255]).unwrap()).unwrap();
        assert_eq!(sumiya_reader::probe(&solid).unwrap().size(), (60, 90));
        assert!(solid.starts_with(&[0xff, 0xd8]));
        let clear = encode(&Picture::solid(8, 8, [1, 2, 3, 100]).unwrap()).unwrap();
        assert!(clear.starts_with(b"\x89PNG"));
    }
}
