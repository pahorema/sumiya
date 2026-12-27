//! 7z archives. Files share compressed blocks: a block is walked from its start.
use super::{
    FoundEntry, encrypted,
    index::Place,
    solid::{Delivery, Solid, Walk, threaded},
    span::ensure_count,
};
use crate::{
    limits::{MAX_DICTIONARY, MAX_PAGE_BYTES, SOLID_SKIP},
    source::{Cursor, Source},
};
use bytes::Bytes;
use sevenz_rust2::{Archive, BlockDecoder, Password};
use std::sync::Arc;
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
            .read(entry, block as u32, ctl, || self.walk(block))
    }

    fn walk(&self, block: usize) -> Result<Walk> {
        let archive = self.archive.clone();
        let mut source = Cursor::new(&self.source);
        threaded("7z", move |send, stop| {
            let mut entry = archive.stream_map.block_first_file_index[block];
            let mut left = SOLID_SKIP;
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
                if file.size() > MAX_PAGE_BYTES {
                    // Continuing with unread bytes asks BlockDecoder to drain the
                    // entire entry, without giving us another chance to stop.
                    if file.size() > left {
                        send.send(Delivery::Member(Err(super::too_large(file.size()))))
                            .ok();
                        return Ok(false);
                    }
                    left -= file.size();
                    // Do not start a long skip just to prefetch a page.
                    return Ok(send.send(Delivery::Skipping(true)).is_ok()
                        && discard(data, stop)?
                        && send.send(Delivery::Skipping(false)).is_ok());
                }
                let mut out = Vec::with_capacity(file.size() as usize + 1);
                data.read_to_end(&mut out)?;
                Ok(send.send(Delivery::Member(Ok((number, out)))).is_ok())
            });
            done.map(|_| ()).map_err(seven_error)
        })
    }
}

fn discard(data: &mut dyn std::io::Read, stop: &rars::ReadCancellation) -> std::io::Result<bool> {
    let mut buffer = [0; 64 << 10];
    while !stop.is_cancelled() {
        if data.read(&mut buffer)? == 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Read};

    #[test]
    fn skipping_an_oversized_member_stops_between_reads() {
        let stop = rars::ReadCancellation::new();
        let mut data = io::repeat(0).take(MAX_PAGE_BYTES + 1);
        let mut first = data.by_ref().take(100);
        struct Cancel<'a>(&'a mut dyn Read, &'a rars::ReadCancellation);
        impl Read for Cancel<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let read = self.0.read(buf)?;
                self.1.cancel();
                Ok(read)
            }
        }
        assert!(!discard(&mut Cancel(&mut first, &stop), &stop).unwrap());
        assert_eq!(data.limit(), MAX_PAGE_BYTES + 1 - 100);
    }
}
