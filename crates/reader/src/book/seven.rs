//! 7z archives. Files share compressed blocks: a block is walked from its start.
use super::{
    FoundEntry, encrypted,
    index::Place,
    solid::{Solid, Walk},
    span::ensure_count,
};
use crate::{
    limits::{MAX_DICTIONARY, MAX_PAGE_BYTES},
    source::{Cursor, Source},
};
use bytes::Bytes;
use sevenz_rust2::{Archive, BlockDecoder, Password};
use std::sync::{Arc, mpsc};
use sumiya_core::{Ctl, Error, ErrorKind, Result};

const MEMORY_KIB: usize = (MAX_DICTIONARY >> 10) as usize;

#[derive(Debug)]
pub(super) struct Seven {
    archive: Arc<Archive>,
    source: Arc<Source>,
    walked: Solid,
}

fn seven_error(e: sevenz_rust2::Error) -> Error {
    use sevenz_rust2::Error as E;
    match e {
        E::Io(e, _) | E::FileOpen(e, _) => Error::from(e),
        E::PasswordRequired | E::MaybeBadPassword(_) => encrypted(),
        // Without the cipher built in, that is how an encrypted list of files looks.
        E::UnsupportedCompressionMethod(name) if name.contains("AES") => encrypted(),
        E::UnsupportedCompressionMethod(_)
        | E::Unsupported(_)
        | E::UnsupportedVersion { .. }
        | E::ExternalUnsupported
        | E::MaxMemLimited { .. } => {
            Error::from_cause(ErrorKind::Unsupported, e).key("error-archive-method")
        }
        e => Error::from_cause(ErrorKind::Corrupt, e).key("error-archive-damaged"),
    }
}

impl Seven {
    pub fn open(source: &Arc<Source>) -> Result<Self> {
        let archive = Archive::read_with_memory_limit(
            &mut Cursor::new(source),
            &Password::empty(),
            MEMORY_KIB,
        )
        .map_err(seven_error)?;
        ensure_count(archive.files.len())?;
        Ok(Self {
            archive: Arc::new(archive),
            source: source.clone(),
            walked: Solid::default(),
        })
    }
    /// Whether some block holds more than one file.
    pub fn is_solid(&self) -> bool {
        self.archive.is_solid
    }
    pub fn list(&self) -> Result<Vec<FoundEntry>> {
        let mut locked = false;
        let mut out = Vec::new();
        for (i, file) in self.archive.files.iter().enumerate() {
            if file.is_directory() || !file.has_stream() {
                continue;
            }
            if self.archive.is_file_encrypted(i) {
                locked = true;
                continue;
            }
            out.push(FoundEntry {
                name: file.name().to_owned(),
                size: file.size(),
                place: Place::Entry(i as u32),
            });
        }
        if out.is_empty() && locked {
            return Err(encrypted());
        }
        Ok(out)
    }
    pub fn read(&self, entry: u32, ctl: &Ctl) -> Result<Bytes> {
        let block = self
            .archive
            .stream_map
            .file_block_index
            .get(entry as usize)
            .copied()
            .flatten()
            .ok_or_else(|| Error::new(ErrorKind::Corrupt, "the entry has no data"))?;
        self.walked
            .read(entry, block as u32, ctl, || Ok(self.walk(block)))
    }

    /// The decoder borrows what it reads from, so it lives on a thread of its own that
    /// stays one entry ahead and ends when nobody listens any more.
    fn walk(&self, block: usize) -> Walk {
        let (send, receive) = mpsc::sync_channel(1);
        let archive = self.archive.clone();
        let mut source = Cursor::new(&self.source);
        let run = move || {
            let mut entry = archive.stream_map.block_first_file_index[block];
            let password = Password::empty();
            let decoder = BlockDecoder::new_with_memory_limit(
                1,
                MEMORY_KIB,
                block,
                &archive,
                &password,
                &mut source,
            );
            let done = decoder.for_each_entries(&mut |file, data| {
                let number = entry as u32;
                entry += 1;
                if !file.has_stream() {
                    return Ok(true);
                }
                // Too large for a page: walked over without being kept.
                let item = if file.size() > MAX_PAGE_BYTES {
                    std::io::copy(data, &mut std::io::sink())?;
                    Vec::new()
                } else {
                    let mut out = Vec::with_capacity(file.size() as usize);
                    data.read_to_end(&mut out)?;
                    out
                };
                Ok(send.send(Ok((number, item))).is_ok())
            });
            if let Err(e) = done {
                // The listener may be gone, and then nobody cares.
                let _ = send.send(Err(seven_error(e)));
            }
        };
        let spawned = std::thread::Builder::new().name("7z".to_owned()).spawn(run);
        match spawned {
            Ok(_) => Box::new(receive.into_iter()),
            Err(e) => Box::new(std::iter::once(Err(Error::from(e)))),
        }
    }
}
