//! Archives whose pages can be read by position: ZIP, EPUB and TAR.
use super::{
    FoundEntry, MAX_HEADER_BYTES, encrypted, headers_too_large,
    index::{PageEntry, Place},
    too_large,
};
use crate::{
    limits::{MAX_ENTRIES, MAX_PAGE_BYTES},
    source::{Cursor, Source, lock},
};
use bytes::Bytes;
use flate2::{Decompress, FlushDecompress, Status};
use std::{
    collections::HashMap,
    io::{self, Read, Seek, SeekFrom},
    sync::{Arc, Mutex},
};
use sumiya_core::{Ctl, Error, ErrorKind, Result};
use zip::{
    CompressionMethod, read::OwnedZipFileEntry, result::ZipError, unstable::read::ZipIterable,
};

/// Count metadata reads, not seeks over pages. In particular the TAR parser
/// reads GNU long names and PAX records into memory before returning an entry.
struct Headers {
    cursor: Cursor,
    left: u64,
}
impl Headers {
    fn new(source: &Arc<Source>) -> Self {
        Self {
            cursor: Cursor::new(source),
            left: MAX_HEADER_BYTES,
        }
    }
}
impl Read for Headers {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 && !buf.is_empty() {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let limit = buf.len().min(self.left as usize);
        let n = self.cursor.read(&mut buf[..limit])?;
        self.left -= n as u64;
        Ok(n)
    }
}
impl Seek for Headers {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.cursor.seek(pos)
    }
}

type Uncommon = HashMap<u32, OwnedZipFileEntry>;

pub(super) fn zip_error(e: ZipError) -> Error {
    match e {
        ZipError::Io(e) if e.kind() == io::ErrorKind::FileTooLarge => headers_too_large(),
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

/// Check the raw entry count before allocating the index. ZipArchive builds
/// its whole directory first and its length no longer includes duplicates.
fn list_zip(source: &Arc<Source>, ctl: &Ctl) -> Result<(Vec<FoundEntry>, Uncommon)> {
    let mut archive =
        ZipIterable::try_new(Headers::new(source), Default::default()).map_err(zip_error)?;
    ensure_count(archive.len())?;
    let mut uncommon = Uncommon::new();
    let mut numbers = HashMap::<Box<[u8]>, usize>::with_capacity(archive.len());
    let mut out = Vec::with_capacity(archive.len());
    let mut locked = false;
    for (i, entry) in archive.files().map_err(zip_error)?.enumerate() {
        if i % 1024 == 0 {
            ctl.check()?;
        }
        let entry = entry.map_err(zip_error)?;
        // Keep the first slot and the last contents, as in the saved index.
        let number = if let Some(&n) = numbers.get(entry.name_raw()) {
            uncommon.remove(&(n as u32));
            out[n] = None;
            n
        } else {
            let n = out.len();
            numbers.insert(entry.name_raw().into(), n);
            out.push(None);
            n
        };
        if entry.is_dir() || entry.is_symlink() {
            continue;
        }
        if entry.encrypted() {
            locked = true;
            continue;
        }
        let name = entry
            .name()
            .map(|n| n.into_owned())
            .unwrap_or_else(|_| String::from_utf8_lossy(entry.name_raw()).into_owned());
        let size = entry.size();
        let place = match entry.compression() {
            CompressionMethod::Stored if entry.compressed_size() == size => {
                Place::ZipStored(entry.header_start())
            }
            CompressionMethod::Deflated => Place::ZipDeflated {
                at: entry.header_start(),
                packed: entry.compressed_size(),
            },
            _ => {
                uncommon.insert(number as u32, entry.into());
                Place::Entry(number as u32)
            }
        };
        out[number] = Some(FoundEntry { name, size, place });
    }
    let out: Vec<_> = out.into_iter().flatten().collect();
    if out.is_empty() && locked {
        return Err(encrypted());
    }
    Ok((out, uncommon))
}

pub(super) fn list_tar(source: &Arc<Source>, ctl: &Ctl) -> Result<Vec<FoundEntry>> {
    let broken = |e: std::io::Error| source.explain(e).key("error-archive-damaged");
    let mut archive = tar::Archive::new(Headers::new(source));
    let mut out = Vec::new();
    for (i, entry) in archive.entries_with_seek().map_err(broken)?.enumerate() {
        // A download cut short still shows what it has.
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) if e.kind() == io::ErrorKind::FileTooLarge => return Err(headers_too_large()),
            Err(e) if !out.is_empty() => {
                tracing::warn!(error = %e, "archive ends early");
                break;
            }
            Err(e) => return Err(broken(e)),
        };
        ensure_count(i + 1)?;
        if i % 1024 == 0 {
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
    /// Only methods that need zip's decoder retain full central headers.
    uncommon: Mutex<Option<Arc<Uncommon>>>,
}
impl Spans {
    pub fn new(source: Arc<Source>) -> Self {
        Self {
            source,
            uncommon: Mutex::new(None),
        }
    }
    pub fn open_zip(source: &Arc<Source>, ctl: &Ctl) -> Result<(Vec<FoundEntry>, Self)> {
        let (entries, uncommon) = list_zip(source, ctl)?;
        let spans = Self {
            source: source.clone(),
            uncommon: Mutex::new((!uncommon.is_empty()).then(|| Arc::new(uncommon))),
        };
        Ok((entries, spans))
    }
    /// The bytes of an entry, or at least its first `head` bytes.
    pub fn read(&self, page: &PageEntry, head: Option<usize>, ctl: &Ctl) -> Result<Bytes> {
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
            Place::Entry(n) => self.other(n, size, ctl),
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

    fn other(&self, n: u32, size: usize, ctl: &Ctl) -> Result<Bytes> {
        let uncommon = {
            let mut slot = lock(&self.uncommon);
            match &*slot {
                Some(headers) => headers.clone(),
                // With a saved index, the common methods still need no ZIP scan.
                None => slot
                    .insert(Arc::new(list_zip(&self.source, ctl)?.1))
                    .clone(),
            }
        };
        let damaged = || {
            Error::new(ErrorKind::Corrupt, "inconsistent ZIP entry").key("error-archive-damaged")
        };
        let entry = uncommon.get(&n).ok_or_else(damaged)?;
        if entry.compression() == CompressionMethod::Stored {
            // Stored entries only reach here if their two lengths disagree.
            return Err(damaged());
        }
        if entry.compressed_size() > MAX_PAGE_BYTES + (1 << 16) {
            return Err(too_large(entry.compressed_size()));
        }
        let mut cursor = Cursor::new(&self.source);
        let entry = entry
            .as_ref()
            .with_reader(&mut cursor, Default::default())
            .map_err(zip_error)?;
        // Ask for EOF too: that is where the decoder checks size and checksum.
        let mut out = Vec::with_capacity(size + 1);
        entry
            .take(size as u64 + 1)
            .read_to_end(&mut out)
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::Unsupported => {
                    Error::from_cause(ErrorKind::Unsupported, e).key("error-archive-method")
                }
                std::io::ErrorKind::InvalidData
                | std::io::ErrorKind::InvalidInput
                | std::io::ErrorKind::UnexpectedEof => {
                    Error::from_cause(ErrorKind::Corrupt, e).key("error-archive-damaged")
                }
                _ => self.source.explain(e),
            })?;
        if out.len() != size {
            return Err(damaged());
        }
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
