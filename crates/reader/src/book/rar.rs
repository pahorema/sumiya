//! RAR archives of every age, solid or not, in one file or in volumes.
use super::{
    FoundEntry, MAX_HEADER_BYTES, charge_headers, encrypted,
    index::Place,
    solid::{Solid, Walk, threaded},
    span::ensure_count,
};
use crate::{
    limits::{MAX_DICTIONARY, MAX_ENTRIES, MAX_PAGE_BYTES},
    source::{Cursor, Source},
};
use bytes::Bytes;
use rars::{Archive, ArchiveReadOptions, ArchiveReader, ErrorKind as RarKind};
use std::{
    io::{self, Read, Write},
    path::Path,
    sync::{Arc, mpsc::SyncSender},
};
use sumiya_core::{Ctl, Error, ErrorKind, Result};

/// Volumes of one set.
const MAX_VOLUMES: usize = 500;

#[derive(Debug)]
pub(super) struct Rar {
    volumes: Arc<Vec<Archive>>,
    /// Payloads selected for a single-volume solid walk.
    files: Vec<usize>,
    solid: bool,
    walked: Solid,
}

fn rar_error(e: rars::Error) -> Error {
    let kind = e.kind();
    let detail = e.to_string();
    match kind {
        RarKind::Cancelled => Error::cancelled(),
        RarKind::PasswordRequired | RarKind::BadPassword => encrypted().context(detail),
        RarKind::UnsupportedFormat | RarKind::UnsupportedFeature => {
            Error::new(ErrorKind::Unsupported, detail).key("error-archive-method")
        }
        RarKind::ResourceLimit => {
            Error::new(ErrorKind::Invalid, detail).key("error-archive-damaged")
        }
        RarKind::Io => Error::from_cause(ErrorKind::Storage, e),
        _ => Error::new(ErrorKind::Corrupt, detail).key("error-archive-damaged"),
    }
}

fn missing_volume(number: usize) -> Error {
    Error::new(ErrorKind::NotFound, format!("volume {number} is missing"))
        .key("error-archive-volume")
        .arg("number", number)
}

fn reading() -> ArchiveReadOptions<'static> {
    ArchiveReadOptions::new()
        .with_max_member_output_bytes(MAX_PAGE_BYTES)
        .with_max_rar50_dictionary_bytes(MAX_DICTIONARY)
        .with_max_reader_workspace_bytes(MAX_DICTIONARY + (512 << 20))
}

impl Rar {
    pub fn open(path: &Path, source: &Arc<Source>, ctl: &Ctl) -> Result<Self> {
        let mut count = 0;
        let mut names_left = MAX_HEADER_BYTES;
        let mut parse = |source: &Arc<Source>| {
            let options = ArchiveReadOptions::new()
                .with_max_header_count(2 * MAX_ENTRIES as u64)
                .with_max_header_bytes(names_left);
            let archive = ArchiveReader::read_reader_with_options(Cursor::new(source), options)
                .map_err(rar_error)?;
            if archive.has_encrypted_headers() {
                return Err(encrypted());
            }
            // rars resets its parser limits for every physical volume. Bound
            // the member names and logical entry count across the whole set.
            for member in archive.member_refs() {
                count += usize::from(!member.is_split_before());
                charge_headers(&mut names_left, member.name_bytes().len())?;
            }
            ensure_count(count)?;
            Ok(archive)
        };
        let first = parse(source)?;
        if first.is_first_volume() == Some(false) {
            return Err(Error::new(
                ErrorKind::Invalid,
                "this is not the first volume of the set",
            )
            .key("error-archive-volume")
            .arg("number", 1));
        }
        let mut volumes = vec![first];
        while volumes.last().is_some_and(more_follows) {
            ctl.check()?;
            let n = volumes.len();
            if !source.is_file() {
                return Err(missing_volume(n + 1));
            }
            let next = volumes[0]
                .volume_path(path, n)
                .filter(|_| n < MAX_VOLUMES)
                .filter(|next| sumiya_files::exists(next));
            let Some(next) = next else {
                // Old sets only say that they are sets, not where they end.
                if volumes[n - 1].has_next_volume() == Some(true) || cut(&volumes[n - 1]) {
                    return Err(missing_volume(n + 1));
                }
                break;
            };
            volumes.push(parse(&Source::open(&next)?)?);
        }
        let solid = volumes.iter().any(Archive::is_solid);
        let files = if solid && volumes.len() == 1 {
            members(&volumes)
                .enumerate()
                .filter(|(_, m)| m.has_payload())
                .map(|(i, _)| i)
                .collect()
        } else {
            Vec::new()
        };
        Ok(Self {
            volumes: Arc::new(volumes),
            files,
            solid,
            walked: Solid::default(),
        })
    }
    pub fn is_solid(&self) -> bool {
        self.solid
    }

    pub fn list(&self) -> Result<Vec<FoundEntry>> {
        let mut out = Vec::with_capacity(self.files.len());
        let mut locked = false;
        for (i, member) in members(&self.volumes).enumerate() {
            if !member.has_payload() {
                continue;
            }
            let member = member.to_owned();
            if member.meta.is_redirection
                || rars::output_links::is_legacy_symlink_member(&member.meta)
            {
                continue;
            }
            if member.meta.is_encrypted {
                locked = true;
                continue;
            }
            let name = member
                .decoded_name(None)
                .map(|n| String::from_utf8_lossy(&n).into_owned())
                .unwrap_or_else(|_| member.meta.name_lossy());
            out.push(FoundEntry {
                name,
                size: member.meta.unpacked_size,
                place: Place::Entry(i as u32),
            });
        }
        if out.is_empty() && locked {
            return Err(encrypted());
        }
        Ok(out)
    }

    pub fn read(&self, entry: u32, size: u64, ctl: &Ctl) -> Result<Bytes> {
        if self.solid {
            return self.walked.read(entry, 0, ctl, || self.walk());
        }
        let n = entry as usize;
        let absent = || Error::new(ErrorKind::Corrupt, "the entry has no data");
        let [archive] = self.volumes.as_slice() else {
            let mut found =
                rars::read_volume_members_at_with_options(&self.volumes, &[n], reading())
                    .map_err(rar_error)?;
            return found.pop().flatten().map(Bytes::from).ok_or_else(absent);
        };
        // Most pages are pictures stored as they are: those are read straight away.
        let stored = archive
            .member_refs()
            .nth(n)
            .is_some_and(|m| m.to_owned().meta.is_stored);
        if stored {
            // One more byte, to see the end without growing.
            let mut out = Vec::with_capacity(size.min(MAX_PAGE_BYTES) as usize + 1);
            archive
                .open_member(n, reading())
                .map_err(rar_error)?
                .take(MAX_PAGE_BYTES + 1)
                .read_to_end(&mut out)
                .map_err(|e| {
                    Error::from_cause(ErrorKind::Corrupt, e).key("error-archive-damaged")
                })?;
            return Ok(Bytes::from(out));
        }
        archive
            .read_member_at_with_options(n, reading())
            .map_err(rar_error)?
            .map(Bytes::from)
            .ok_or_else(absent)
    }

    fn walk(&self) -> Result<Walk> {
        if let [archive] = self.volumes.as_slice() {
            let entries = archive
                .read_members_iter(&self.files, reading())
                .map_err(rar_error)?;
            return Ok(Box::new(entries.map(|item| {
                item.map(|(i, data)| (i as u32, data)).map_err(rar_error)
            })));
        }
        let volumes = self.volumes.clone();
        threaded("RAR volumes", move |send| {
            // The walk counts directories and links, but split members only once,
            // just like the index. Never collect the entire set in memory.
            rars::extract_engine::walk_volumes(
                volumes.as_slice(),
                reading(),
                &mut |index, meta| {
                    if meta.is_directory {
                        return Ok(Box::new(io::sink()));
                    }
                    Ok(Box::new(VolumeFile {
                        index: index as u32,
                        send: send.clone(),
                        data: Vec::new(),
                    }))
                },
                &mut |_, _| Ok(()),
            )
            .map_err(rar_error)
        })
    }
}

struct VolumeFile {
    index: u32,
    send: SyncSender<Result<(u32, Vec<u8>)>>,
    data: Vec<u8>,
}
impl Write for VolumeFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.data.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        // rars flushes once the whole member has passed its integrity checks.
        self.send
            .send(Ok((self.index, std::mem::take(&mut self.data))))
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
}

/// The last fragment records the unpacked size of the whole file.
fn members(volumes: &[Archive]) -> impl Iterator<Item = rars::ArchiveMemberRef<'_>> {
    volumes
        .iter()
        .flat_map(Archive::member_refs)
        .filter(|m| !m.is_split_after())
}
fn cut(volume: &Archive) -> bool {
    volume
        .member_refs()
        .last()
        .is_some_and(|m| m.is_split_after())
}
fn more_follows(volume: &Archive) -> bool {
    volume.is_volume() && (volume.has_next_volume().unwrap_or(true) || cut(volume))
}
