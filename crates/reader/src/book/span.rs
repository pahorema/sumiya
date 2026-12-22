//! Archives whose pages can be read by position: ZIP, EPUB and TAR.
use super::{
    FoundEntry, encrypted,
    index::{PageEntry, Place},
    too_large,
};
use crate::{
    limits::{MAX_ENTRIES, MAX_PAGE_BYTES},
    source::{Cursor, Source},
};
use bytes::Bytes;
use flate2::{Decompress, FlushDecompress, Status};
use std::{
    io::Read,
    sync::{Arc, Mutex},
};
use sumiya_core::{Ctl, Error, ErrorKind, Result};
use zip::{CompressionMethod, ZipArchive, result::ZipError};

pub(super) fn zip_error(e: ZipError) -> Error {
    match e {
        ZipError::Io(e) => Error::from(e),
        ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED) | ZipError::InvalidPassword => {
            encrypted()
        }
        ZipError::CompressionMethodNotSupported(_) | ZipError::UnsupportedArchive(_) => {
            Error::from_cause(ErrorKind::Unsupported, e).key("error-archive-method")
        }
        e => Error::from_cause(ErrorKind::Corrupt, e).key("error-archive-damaged"),
    }
}

/// The files of a ZIP, from its central directory.
pub(super) fn list_zip(source: &Arc<Source>, ctl: &Ctl) -> Result<Vec<FoundEntry>> {
    let archive = ZipArchive::new(Cursor::new(source)).map_err(zip_error)?;
    ensure_count(archive.len())?;
    let mut out = Vec::with_capacity(archive.len());
    let mut locked = false;
    for i in 0..archive.len() {
        if i % 1024 == 0 {
            ctl.check()?;
        }
        let entry = archive.by_index_data(i).map_err(zip_error)?;
        if entry.is_dir() || entry.is_symlink() {
            continue;
        }
        if entry.encrypted() {
            locked = true;
            continue;
        }
        let place = match entry.compression() {
            CompressionMethod::Stored => Place::ZipStored(entry.header_start()),
            CompressionMethod::Deflated => Place::ZipDeflated {
                at: entry.header_start(),
                packed: entry.compressed_size(),
            },
            _ => Place::Entry(i as u32),
        };
        let name = entry
            .name()
            .map(|n| n.into_owned())
            .unwrap_or_else(|_| String::from_utf8_lossy(entry.name_raw()).into_owned());
        out.push(FoundEntry {
            name,
            size: entry.size(),
            place,
        });
    }
    if out.is_empty() && locked {
        return Err(encrypted());
    }
    Ok(out)
}

pub(super) fn list_tar(source: &Arc<Source>, ctl: &Ctl) -> Result<Vec<FoundEntry>> {
    let broken = |e: std::io::Error| source.explain(e).key("error-archive-damaged");
    let mut archive = tar::Archive::new(Cursor::new(source));
    let mut out = Vec::new();
    for entry in archive.entries_with_seek().map_err(broken)? {
        // A download cut short still shows what it has.
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) if !out.is_empty() => {
                tracing::warn!(error = %e, "archive ends early");
                break;
            }
            Err(e) => return Err(broken(e)),
        };
        if out.len() % 1024 == 0 {
            ctl.check()?;
        }
        if !entry.header().entry_type().is_file() {
            continue;
        }
        out.push(FoundEntry {
            name: String::from_utf8_lossy(&entry.path_bytes()).into_owned(),
            size: entry.size(),
            place: Place::Plain(entry.raw_file_position()),
        });
        ensure_count(out.len())?;
    }
    Ok(out)
}

pub(super) fn ensure_count(n: usize) -> Result<()> {
    if n > MAX_ENTRIES {
        return Err(
            Error::new(ErrorKind::Invalid, format!("{n} entries in one book"))
                .key("error-book-too-many")
                .arg("count", n),
        );
    }
    Ok(())
}

const LOCAL_HEADER: usize = 30;
/// Room for the extra field, whose length is only known once it is read.
const EXTRA_GUESS: usize = 96;

#[derive(Debug)]
pub(super) struct Spans {
    source: Arc<Source>,
    /// Only opened for the compression methods we do not read ourselves.
    zip: Mutex<Option<ZipArchive<Cursor>>>,
}
impl Spans {
    pub fn new(source: Arc<Source>) -> Self {
        Self {
            source,
            zip: Mutex::new(None),
        }
    }
    /// The bytes of an entry, or at least its first `head` bytes.
    pub fn read(&self, page: &PageEntry, head: Option<usize>) -> Result<Bytes> {
        if page.size > MAX_PAGE_BYTES {
            return Err(too_large(page.size));
        }
        let size = page.size as usize;
        let want = head.map_or(size, |head| head.min(size));
        match page.place {
            Place::Plain(at) => Ok(Bytes::from(self.source.exactly(at, want)?)),
            Place::ZipStored(at) => self.local(at, page.name.len(), want),
            Place::ZipDeflated { at, packed } => {
                if packed > MAX_PAGE_BYTES + (1 << 16) {
                    return Err(too_large(packed));
                }
                // Pictures hardly shrink: this much input is enough for a head.
                let input = head.map_or(packed as usize, |head| (packed as usize).min(head));
                let raw = self.local(at, page.name.len(), input)?;
                inflate(&raw, want, head.is_some())
            }
            Place::Entry(n) => self.other(n as usize, want),
            Place::File => Err(Error::new(ErrorKind::Internal, "not an archive entry")),
        }
    }

    /// The data behind a local header, in one read when the guess is right.
    fn local(&self, at: u64, name: usize, len: usize) -> Result<Bytes> {
        let guess = LOCAL_HEADER + name + EXTRA_GUESS;
        let mut raw = self.source.bytes(at, guess + len)?;
        let head = raw
            .first_chunk::<LOCAL_HEADER>()
            .filter(|h| h.starts_with(b"PK\x03\x04"))
            .ok_or_else(|| {
                Error::new(ErrorKind::Corrupt, format!("no local header at {at}"))
                    .key("error-archive-damaged")
            })?;
        let field = |i: usize| usize::from(u16::from_le_bytes([head[i], head[i + 1]]));
        let data = LOCAL_HEADER + field(26) + field(28);
        if raw.len() < data + len {
            let missing = data + len - raw.len();
            raw.extend(self.source.exactly(at + raw.len() as u64, missing)?);
        }
        Ok(Bytes::from(raw).slice(data..data + len))
    }

    fn other(&self, n: usize, want: usize) -> Result<Bytes> {
        let mut archive = {
            let mut slot = crate::source::lock(&self.zip);
            match &*slot {
                Some(archive) => archive.clone(),
                None => {
                    let archive = ZipArchive::new(Cursor::new(&self.source)).map_err(zip_error)?;
                    slot.insert(archive).clone()
                }
            }
        };
        let entry = archive.by_index(n).map_err(zip_error)?;
        let mut out = Vec::with_capacity(want);
        entry
            .take(want as u64)
            .read_to_end(&mut out)
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::Unsupported => {
                    Error::from_cause(ErrorKind::Unsupported, e).key("error-archive-method")
                }
                std::io::ErrorKind::InvalidData | std::io::ErrorKind::InvalidInput => {
                    Error::from_cause(ErrorKind::Corrupt, e).key("error-archive-damaged")
                }
                _ => self.source.explain(e),
            })?;
        Ok(Bytes::from(out))
    }
}

/// Decompress into exactly the declared size: whatever a hostile archive would give
/// beyond it is never produced.
fn inflate(raw: &[u8], size: usize, partial: bool) -> Result<Bytes> {
    let broken =
        |what: &'static str| Error::new(ErrorKind::Corrupt, what).key("error-archive-damaged");
    let mut out = vec![0; size];
    let mut state = Decompress::new(false);
    let flush = if partial {
        FlushDecompress::None
    } else {
        FlushDecompress::Finish
    };
    let status = state
        .decompress(raw, &mut out, flush)
        .map_err(|_| broken("compressed data not readable"))?;
    let made = state.total_out() as usize;
    if partial {
        out.truncate(made);
    } else {
        // A size of zero in the directory leaves nothing to compare.
        if status != Status::StreamEnd || made != size {
            return Err(broken("the entry is not as long as it says"));
        }
    }
    Ok(Bytes::from(out))
}
