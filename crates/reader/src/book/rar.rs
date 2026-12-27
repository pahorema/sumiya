//! RAR archives of every age, solid or not, in one file or in volumes.
use super::{
    FoundEntry, MAX_HEADER_BYTES, charge_headers, encrypted,
    index::Place,
    solid::{Delivery, Solid, Walk, threaded},
    span::ensure_count,
};
use crate::{
    limits::{MAX_DICTIONARY, MAX_ENTRIES, MAX_PAGE_BYTES, SOLID_SKIP},
    source::{Cursor, Source, Stamp},
};
use bytes::Bytes;
use rars::{Archive, ArchiveReadOptions, ArchiveReader, ErrorKind as RarKind, ExtractionDecision};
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
    pub later: Vec<(String, Stamp)>,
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
        let mut later = Vec::new();
        while volumes.last().is_some_and(more_follows) {
            ctl.check()?;
            let n = volumes.len();
            if !source.is_file() {
                return Err(missing_volume(n + 1));
            }
            let next = volumes[0]
                .volume_path(path, n)
                .filter(|_| n < MAX_VOLUMES)
                .map(|next| sumiya_files::exists(&next).map(|exists| exists.then_some(next)))
                .transpose()?
                .flatten();
            let Some(next) = next else {
                // Old sets only say that they are sets, not where they end.
                if volumes[n - 1].has_next_volume() == Some(true) || cut(&volumes[n - 1]) {
                    return Err(missing_volume(n + 1));
                }
                break;
            };
            let part = Source::open(&next)?;
            volumes.push(parse(&part)?);
            later.push((
                next.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                part.stamp(),
            ));
        }
        let solid = volumes.iter().any(Archive::is_solid);
        Ok(Self {
            volumes: Arc::new(volumes),
            later,
            solid,
            walked: Solid::default(),
        })
    }
    pub fn is_solid(&self) -> bool {
        self.solid
    }

    pub fn list(&self) -> Result<Vec<FoundEntry>> {
        let mut out = Vec::new();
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
            return self
                .walked
                .read(entry, 0, ctl, || self.walk(MAX_PAGE_BYTES));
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

    fn walk(&self, limit: u64) -> Result<Walk> {
        let volumes = self.volumes.clone();
        threaded("RAR", move |send, stop| {
            let options = reading().with_cancellation(stop);
            let mut skipping = false;
            let mut begin = |size| {
                let large = size > limit;
                if skipping != large {
                    skipping = large;
                    send.send(Delivery::Skipping(large))
                        .map_err(|_| rars::Error::Cancelled)?;
                }
                Ok::<_, rars::Error>(())
            };
            let output = |index, size: u64| {
                Box::new(VolumeFile {
                    index,
                    send: send.clone(),
                    data: Vec::with_capacity(size as usize),
                    limit: size,
                })
            };
            if let [archive] = volumes.as_slice() {
                let mut next = 0;
                return archive
                    .extract_with_control(
                        options
                            .with_max_member_output_bytes(limit)
                            .with_solid_skip_budget(SOLID_SKIP),
                        |member| {
                            let index = next;
                            next += 1;
                            let meta = &member.meta;
                            begin(meta.unpacked_size)?;
                            Ok(
                                if meta.is_directory
                                    || meta.is_redirection
                                    || meta.unpacked_size > limit
                                {
                                    ExtractionDecision::Skip
                                } else {
                                    ExtractionDecision::Extract(output(index, meta.unpacked_size))
                                },
                            )
                        },
                    )
                    .map(|_| ())
                    .map_err(rar_error);
            }
            // Volume walks cannot skip members. Count their sizes from the last
            // fragment, as the index does, and discard large ones without buffering.
            let mut sizes = members(&volumes).enumerate();
            let mut left = SOLID_SKIP;
            rars::extract_engine::walk_volumes(
                volumes.as_slice(),
                options.with_max_member_output_bytes(SOLID_SKIP),
                &mut |index, meta| {
                    let (_, member) = sizes
                        .find(|(i, _)| *i == index)
                        .ok_or(rars::Error::InvalidHeader("missing RAR volume member"))?;
                    let size = member.to_owned().meta.unpacked_size;
                    begin(size)?;
                    if meta.is_directory || size > limit {
                        left =
                            left.checked_sub(size)
                                .ok_or(rars::Error::SolidSkipBudgetExceeded {
                                    limit: SOLID_SKIP,
                                    required: (SOLID_SKIP - left).saturating_add(size),
                                })?;
                        return Ok(Box::new(io::sink()));
                    }
                    Ok(output(index as u32, size))
                },
                &mut |_, _| Ok(()),
            )
            .map_err(rar_error)
        })
    }
}

struct VolumeFile {
    index: u32,
    send: SyncSender<Delivery>,
    data: Vec<u8>,
    limit: u64,
}
impl Write for VolumeFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.data.len() + buf.len() > self.limit as usize {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.data.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        // rars flushes once the whole member has passed its integrity checks.
        self.send
            .send(Delivery::Member(Ok((
                self.index,
                std::mem::take(&mut self.data),
            ))))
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

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::Priority;

    #[test]
    fn asking_again_after_a_cancelled_preload_only_decodes_the_rest_of_the_rar() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let mut builder = rars::Builder::new(rars::ArchiveVersion::Rar50)
            .solid(true)
            .store(false);
        for n in 0..20 {
            builder
                .add_bytes(
                    format!("{n}.png").into_bytes(),
                    vec![n; 32 << 10],
                    None,
                    None,
                )
                .unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.rar");
        std::fs::write(&path, builder.to_bytes().unwrap()).unwrap();
        let preload = Ctl::new(Priority::Prefetch);
        let rar = Rar::open(&path, &Source::open(&path).unwrap(), &preload).unwrap();
        let decoded = Arc::new(AtomicU32::new(0));
        let start = || -> Result<Walk> {
            let count = decoded.clone();
            let cancel = preload.cancel.clone();
            let mut walk = rar.walk(MAX_PAGE_BYTES)?;
            Ok(Box::new(move |ctl| {
                let item = walk(ctl)?;
                if count.fetch_add(1, Ordering::Relaxed) == 17 {
                    cancel.cancel();
                }
                Ok(item)
            }))
        };
        assert!(
            rar.walked
                .read(19, 0, &preload, start)
                .unwrap_err()
                .is_cancelled()
        );
        let before = decoded.load(Ordering::Relaxed);
        assert_eq!(before, 18);
        let visible = Ctl::new(Priority::Visible);
        assert_eq!(rar.walked.read(19, 0, &visible, start).unwrap()[0], 19);
        assert_eq!(decoded.load(Ordering::Relaxed) - before, 2);
        // Starting from scratch instead requires the full twenty members.
        decoded.store(0, Ordering::Relaxed);
        assert_eq!(
            Solid::default().read(19, 0, &visible, start).unwrap()[0],
            19
        );
        assert_eq!(decoded.load(Ordering::Relaxed), 20);
    }

    #[test]
    fn a_large_extra_does_not_hide_the_rest_of_a_solid_book() {
        let ctl = Ctl::new(Priority::Visible);
        for size in [None, Some(4096)] {
            let mut builder = rars::Builder::new(rars::ArchiveVersion::Rar50)
                .solid(true)
                .store(false)
                .volume_size(size);
            for (name, data) in [
                ("a.png", vec![1; 100]),
                (
                    "extra.bin",
                    (0..20_000u32)
                        .map(|i| i.wrapping_mul(2654435761).count_ones() as u8)
                        .collect(),
                ),
                ("b.png", vec![2; 100]),
            ] {
                builder
                    .add_bytes(name.as_bytes().to_vec(), data, None, None)
                    .unwrap();
            }
            let volumes = if size.is_some() {
                builder.build_volumes(None).unwrap()
            } else {
                vec![builder.to_bytes().unwrap()]
            };
            assert_eq!(volumes.len() > 1, size.is_some());
            let dir = tempfile::tempdir().unwrap();
            for (i, data) in volumes.into_iter().enumerate() {
                std::fs::write(dir.path().join(format!("book.part{}.rar", i + 1)), data).unwrap();
            }
            let path = dir.path().join("book.part1.rar");
            let rar = Rar::open(&path, &Source::open(&path).unwrap(), &ctl).unwrap();
            assert!(rar.is_solid());
            let bytes = rar.walked.read(2, 0, &ctl, || rar.walk(1024)).unwrap();
            assert_eq!(bytes, vec![2; 100]);
            assert_eq!(rar.walked.kept().0, 2);
        }
    }
}
