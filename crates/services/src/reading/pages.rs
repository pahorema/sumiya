//! What the reader does with single pages besides drawing them.
use super::{FindPanels, PageBytes, ReadText};
use crate::App;
use std::{
    fs::File,
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use sumiya_core::{ChapterId, Context, Ctl, ErrorKind, MangaId, PageId, Picture, Priority, Result};
use sumiya_reader::{Bytes, ImageFormat, MAX_PAGE_BYTES};

/// A failed encoder or full disk must not truncate the file being replaced.
pub(crate) fn write_picture(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<&File>) -> Result<()>,
) -> Result<()> {
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let file = tempfile::NamedTempFile::new_in(folder)?;
    {
        let mut out = BufWriter::new(file.as_file());
        write(&mut out)?;
        out.flush()?;
    }
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

impl App {
    /// Wake the page when the phone is plugged in or unplugged. Use the same
    /// reading as the other services, after the system callback has published it.
    #[cfg(target_os = "android")]
    pub fn watch_reader_power(
        &self,
        cancel: sumiya_core::CancellationToken,
        wake: impl Fn() + Send + 'static,
    ) {
        let app = self.clone();
        let mut on_battery = self.conditions().power.on_battery;
        self.exec().spawn(async move {
            loop {
                let changed = app.0.changed.notified();
                let now = app.conditions().power.on_battery;
                if on_battery != now {
                    on_battery = now;
                    wake();
                }
                tokio::select! {
                    () = cancel.cancelled() => break,
                    () = changed => {}
                }
            }
        });
    }

    /// Whether pages can be enhanced on this computer.
    pub fn can_enhance(&self) -> bool {
        self.gpu().is_some_and(crate::enhance::Gpu::is_ready)
    }
    /// Something better than blank space at telling panels apart, when there is one.
    pub(crate) fn panel_finder(&self) -> Option<Arc<dyn FindPanels>> {
        self.text().panel_finder()
    }
    /// Something that reads the text of a page, when there is one.
    pub fn text_reader(&self) -> Option<Arc<dyn ReadText>> {
        self.text().text_reader()
    }

    /// The same input limit for pictures opened directly and inside an archive.
    pub async fn decode_file(&self, path: PathBuf, ctl: &Ctl) -> Result<Picture> {
        let bytes = self
            .exec()
            .disk(ctl, move || {
                let file = File::open(path)?;
                let len = file.metadata()?.len();
                sumiya_core::ensure!(
                    len <= MAX_PAGE_BYTES,
                    Invalid,
                    "picture too large: {len} bytes"
                );
                let mut bytes = Vec::with_capacity(len as usize);
                file.take(MAX_PAGE_BYTES + 1).read_to_end(&mut bytes)?;
                Ok(bytes)
            })
            .await?;
        self.exec()
            .cpu(ctl, move || crate::decode_picture(&bytes))
            .await
    }
    /// The usual ending of a page's file name.
    pub async fn page_extension(&self, page: PageId) -> Result<&'static str> {
        let bytes = self.bytes(page, &Ctl::new(Priority::Visible)).await?;
        Ok(ImageFormat::sniff(&bytes).map_or("png", ImageFormat::extension))
    }
    /// Write a page to a file: the very bytes it came as, unless another picture of it is
    /// given or the name asks for another format.
    pub async fn export_page(
        &self,
        page: PageId,
        picture: Option<Picture>,
        to: PathBuf,
    ) -> Result<()> {
        let ctl = Ctl::new(Priority::Visible);
        let wanted = to
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let jpeg_out = matches!(wanted.as_str(), "jpg" | "jpeg");
        let encode = move |p: &Picture| if jpeg_out { jpeg(p) } else { png(p) };
        let bytes: Bytes = if let Some(picture) = picture {
            self.exec()
                .cpu(&ctl, move || encode(&picture))
                .await?
                .into()
        } else {
            let raw = self.bytes(page, &ctl).await?;
            let own = ImageFormat::sniff(&raw).map_or("", ImageFormat::extension);
            if wanted == own || (own == "jpg" && jpeg_out) {
                raw
            } else {
                self.exec()
                    .cpu(&ctl, move || encode(&crate::decode_picture(&raw)?))
                    .await?
                    .into()
            }
        };
        self.exec()
            .disk(&ctl, move || {
                write_picture(&to, |out| Ok(out.write_all(&bytes)?))
            })
            .await
    }
    pub async fn use_page_as_cover(&self, manga: MangaId, page: PageId) -> Result<()> {
        let bytes = self.bytes(page, &Ctl::new(Priority::Visible)).await?;
        self.set_cover(manga, bytes.to_vec()).await
    }
    /// The file or the folder a chapter is in.
    pub async fn chapter_place(&self, id: ChapterId) -> Result<PathBuf> {
        self.downloads().chapter_place(id).await
    }
}

pub(crate) fn png(picture: &Picture) -> Result<Vec<u8>> {
    use image::{ExtendedColorType, ImageEncoder};
    let (w, h) = picture.size();
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(picture.pixels(), w, h, ExtendedColorType::Rgba8)
        .or_kind(ErrorKind::Internal, "encoding a page")?;
    Ok(out)
}
pub(crate) fn jpeg(picture: &Picture) -> Result<Vec<u8>> {
    use image::{ExtendedColorType, ImageEncoder};
    let (w, h) = picture.size();
    // JPEG has no transparency: what shows through is paper.
    let over =
        |v: u8, a: u8| ((u32::from(v) * u32::from(a) + 255 * (255 - u32::from(a))) / 255) as u8;
    let rgb: Vec<u8> = picture
        .quads()
        .iter()
        .flat_map(|p| [0, 1, 2].map(|i| over(p[i], p[3])))
        .collect();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95)
        .write_image(&rgb, w, h, ExtendedColorType::Rgb8)
        .or_kind(ErrorKind::Internal, "encoding a page")?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_export_preserves_the_destination() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("page.png");
        std::fs::write(&path, b"original").unwrap();
        let failed = write_picture(&path, |out| {
            out.write_all(b"partial")?;
            Err(sumiya_core::Error::cancelled())
        });
        assert!(failed.unwrap_err().is_cancelled());
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    #[test]
    fn a_picture_can_be_saved_after_the_source_disappears() {
        let bench = crate::testing::Bench::new(0);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("page.png");
        let page = PageId::new(ChapterId(99), 0);
        let p = Picture::solid(4, 8, [40, 100, 200, 80]).unwrap();
        bench
            .run(bench.app.export_page(page, Some(p.clone()), path.clone()))
            .unwrap();
        let ctl = Ctl::new(Priority::Visible);
        let saved = bench
            .run(bench.app.decode_file(path.clone(), &ctl))
            .unwrap();
        assert_eq!(saved.pixels(), p.pixels());
        File::create(&path)
            .unwrap()
            .set_len(MAX_PAGE_BYTES + 1)
            .unwrap();
        assert_eq!(
            bench
                .run(bench.app.decode_file(path, &ctl))
                .unwrap_err()
                .kind(),
            ErrorKind::Invalid
        );
    }

    #[test]
    fn pages_are_written_in_the_format_of_their_name() {
        let clear = Picture::solid(4, 4, [200, 10, 10, 0]).unwrap();
        let bytes = jpeg(&clear).unwrap();
        let back = sumiya_reader::decode(&bytes, &sumiya_reader::DecodeOptions::default()).unwrap();
        assert!(back.quads().iter().all(|p| p[0] > 250 && p[1] > 250));
        assert!(png(&clear).unwrap().starts_with(b"\x89PNG"));
    }
}
