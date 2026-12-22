//! What the reader does with single pages besides drawing them.
use super::{FindPanels, PageBytes, ReadText};
use crate::App;
use std::{path::PathBuf, sync::Arc};
use sumiya_core::{ChapterId, Context, Ctl, ErrorKind, MangaId, PageId, Picture, Priority, Result};
use sumiya_reader::ImageFormat;

impl App {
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
        let bytes = self.bytes(page, &ctl).await?;
        let wanted = to
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let bytes = self
            .exec()
            .cpu(&ctl, move || {
                let own = ImageFormat::sniff(&bytes).map_or("", ImageFormat::extension);
                let same = wanted == own || (own == "jpg" && wanted == "jpeg");
                if picture.is_none() && same {
                    return Ok(bytes.to_vec());
                }
                let picture = match picture {
                    Some(picture) => picture,
                    None => {
                        sumiya_reader::decode(&bytes, &sumiya_reader::DecodeOptions::default())?
                    }
                };
                if matches!(wanted.as_str(), "jpg" | "jpeg") {
                    jpeg(&picture)
                } else {
                    png(&picture)
                }
            })
            .await?;
        self.exec()
            .disk(&ctl, move || Ok(std::fs::write(to, bytes)?))
            .await
    }
    pub async fn use_page_as_cover(&self, manga: MangaId, page: PageId) -> Result<()> {
        let bytes = self.bytes(page, &Ctl::new(Priority::Visible)).await?;
        self.set_cover(manga, bytes.to_vec()).await
    }
    /// The file or the folder a chapter is in.
    pub async fn chapter_place(&self, id: ChapterId) -> Result<PathBuf> {
        let saved = self.paths().chapter(id);
        self.query(move |library| {
            let chapter = library.chapter(id)?;
            Ok(if library.manga(chapter.manga)?.source.is_local() {
                PathBuf::from(chapter.url)
            } else {
                saved
            })
        })
        .await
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
    fn pages_are_written_in_the_format_of_their_name() {
        let clear = Picture::solid(4, 4, [200, 10, 10, 0]).unwrap();
        let bytes = jpeg(&clear).unwrap();
        let back = sumiya_reader::decode(&bytes, &sumiya_reader::DecodeOptions::default()).unwrap();
        assert!(back.quads().iter().all(|p| p[0] > 250 && p[1] > 250));
        assert!(png(&clear).unwrap().starts_with(b"\x89PNG"));
    }
}
