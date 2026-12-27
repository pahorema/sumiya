//! Writing books as CBZ.
use crate::{
    book::too_large,
    image::{ImageFormat, probe},
    info::{ComicInfo, PageInfo},
    limits::{MAX_PAGE_BYTES, MAX_PAGES},
};
use bytes::Bytes;
use std::{
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};
use sumiya_core::{Context, Ctl, Error, ErrorKind, Result, ensure};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrittenBook {
    pub path: PathBuf,
    pub pages: u32,
    pub bytes: u64,
}

fn zip_failed(e: zip::result::ZipError) -> Error {
    match e {
        zip::result::ZipError::Io(e) => Error::from(e),
        e => Error::from_cause(ErrorKind::Storage, e),
    }
}

/// Write `pages`, in order, into a new CBZ. They are asked for one at a time and never
/// all in memory. The file appears under its name only when it is complete; a file
/// already there is replaced only with `overwrite`.
///
/// Pages keep their bytes and get the extension of what they really are. `info` is
/// completed with the number, the size and the dimensions of the pages.
pub fn write_cbz(
    target: &Path,
    pages: impl IntoIterator<Item = Result<Bytes>>,
    info: Option<&ComicInfo>,
    overwrite: bool,
    ctl: &Ctl,
) -> Result<WrittenBook> {
    let taken = || {
        Error::new(ErrorKind::Conflict, "a file with this name exists")
            .key("error-file-exists")
            .arg("path", target.display())
    };
    let name = target
        .file_name()
        .or_kind(ErrorKind::Invalid, "a book needs a file name")?;
    // The canonical form has no limit on its length.
    let folder = std::path::absolute(target)?
        .parent()
        .or_kind(ErrorKind::Invalid, "a book needs a folder")?
        .canonicalize()?;
    let target_path = folder.join(name);
    if !overwrite && target_path.exists() {
        return Err(taken());
    }

    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    let mut file = builder
        .prefix(".sumiya-")
        .suffix(".part")
        .tempfile_in(&folder)?;
    let pages = pages.into_iter();
    // A stream's lower bound can be zero even in a book of 10,000 pages.
    // Leave room for every page so sorting by letter still works.
    let upper = pages.size_hint().1.unwrap_or(MAX_PAGES).clamp(1, MAX_PAGES);
    let digits = upper.ilog10().max(3) as usize + 1;
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut described = Vec::new();
    let mut count = 0;
    {
        let mut writer = ZipWriter::new(BufWriter::with_capacity(1 << 20, file.as_file_mut()));
        for (i, page) in pages.enumerate() {
            ctl.check()?;
            let page = page?;
            ensure!(i < MAX_PAGES, Invalid, "more than {MAX_PAGES} pages");
            if page.len() as u64 > MAX_PAGE_BYTES {
                return Err(too_large(page.len() as u64));
            }
            let format = ImageFormat::sniff(&page).ok_or_else(|| {
                Error::new(ErrorKind::Corrupt, format!("page {i} is not a picture"))
                    .key("error-page-format")
            })?;
            writer
                .start_file(
                    format!("{:0digits$}.{}", i + 1, format.extension()),
                    options,
                )
                .map_err(zip_failed)?;
            writer.write_all(&page)?;
            count += 1;
            if info.is_some() {
                described.push(PageInfo {
                    image: i as u32,
                    bytes: Some(page.len() as u64),
                    size: probe(&page).ok().map(|head| head.size()),
                    ..PageInfo::default()
                });
            }
        }
        ensure!(count > 0, Invalid, "a book without pages");
        if let Some(info) = info {
            let mut info = info.clone();
            info.page_count = Some(i32::try_from(described.len())?);
            for old in std::mem::take(&mut info.pages) {
                if let Some(new) = described.get_mut(old.image as usize) {
                    new.kind = old.kind;
                    new.double = old.double;
                    new.bookmark = old.bookmark;
                }
            }
            info.pages = described;
            writer
                .start_file(
                    "ComicInfo.xml",
                    options.compression_method(CompressionMethod::Deflated),
                )
                .map_err(zip_failed)?;
            writer.write_all(info.to_xml().as_bytes())?;
        }
        writer.finish().map_err(zip_failed)?.flush()?;
    }
    ctl.check()?;
    file.as_file().sync_all()?;
    let bytes = file.as_file().metadata()?.len();
    if overwrite {
        // Unlike `persist`, this replaces a book that somebody is reading.
        let made = file
            .into_temp_path()
            .keep()
            .map_err(|e| Error::from(e.error))?;
        std::fs::rename(&made, &target_path).inspect_err(|_| {
            let _ = std::fs::remove_file(&made);
        })?;
    } else {
        file.persist_noclobber(&target_path).map_err(|e| {
            if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                taken()
            } else {
                Error::from(e.error)
            }
        })?;
    }
    Ok(WrittenBook {
        path: target.to_path_buf(),
        pages: count,
        bytes,
    })
}
