//! From a file to a file, for the thumbnailers of Linux.
use crate::cover::{Feed, PATIENCE, cover};
use std::{ffi::OsString, fs::File, io, os::unix::fs::FileExt};
use sumiya_core::{Context, ErrorKind, Result, bail};

impl Feed for File {
    fn read_at(&mut self, at: u64, buffer: &mut [u8]) -> io::Result<usize> {
        FileExt::read_at(self, buffer, at)
    }
}

/// `archive picture side`: draw the cover of a comic as a PNG that fits a square. The file
/// manager made the empty picture and takes care of it afterwards.
pub fn thumbnail(arguments: &[OsString]) -> Result<()> {
    let [from, to, side] = arguments else {
        bail!(
            Invalid,
            "--thumbnail needs an archive, a picture and a size"
        )
    };
    let side = side.to_str().and_then(|side| side.parse().ok());
    let side = side.or_kind(ErrorKind::Invalid, "size of the picture")?;
    let mut file = File::open(from)?;
    let about = file.metadata()?;
    if !about.is_file() {
        bail!(Unsupported, "not a file")
    }
    let picture = cover(&mut file, about.len(), side, PATIENCE)?;
    let shown =
        image::RgbaImage::from_raw(picture.width(), picture.height(), picture.pixels().to_vec())
            .or_kind(ErrorKind::Internal, "size of the cover")?;
    // Thumbnailers are shared by many programs, and so is their folder: half a picture must
    // not stay there.
    let mut png = io::Cursor::new(Vec::new());
    shown
        .write_to(&mut png, image::ImageFormat::Png)
        .or_kind(ErrorKind::Internal, "writing the cover")?;
    std::fs::write(to, png.into_inner())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_cover_becomes_a_picture() {
        let folder = tempfile::tempdir().unwrap();
        let (from, to) = (folder.path().join("è.cbz"), folder.path().join("out"));
        std::fs::write(&from, include_bytes!("../../platform/assets/sample.cbz")).unwrap();
        let go = |from: &std::path::Path, side: &str| {
            thumbnail(&[from.into(), to.clone().into(), side.into()])
        };
        // The sample is 32 by 48. It gets smaller where it has to, never larger.
        for (side, height) in [("96", 48), ("24", 24)] {
            go(&from, side).unwrap();
            let made = image::load_from_memory(&std::fs::read(&to).unwrap()).unwrap();
            assert_eq!(made.height(), height);
        }
        std::fs::remove_file(&to).unwrap();
        assert!(go(&from, "large").is_err());
        assert!(go(folder.path(), "96").is_err());
        std::fs::write(&from, b"nothing of the kind").unwrap();
        assert!(go(&from, "96").is_err());
        assert!(!to.exists());
        assert!(thumbnail(&[]).is_err());
    }
}
