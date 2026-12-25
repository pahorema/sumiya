//! Finished pages on disk: ordinary PNG files that any program opens, written so that
//! Sumiya can compress and read them on several threads, or read a few rows only.
//!
//! The rows are cut into segments that do not refer to each other. Each is compressed
//! on its own and becomes one IDAT chunk; a private chunk at the end lists them.
use flate2::{Compress, Compression, Crc, Decompress, FlushCompress, FlushDecompress, Status};
use std::{
    fs::File,
    io::Write,
    ops::Range,
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};
use sumiya_core::{Context, ErrorKind, Picture, Result, ensure};

/// Rows per segment. Large enough to compress well, small enough to share the work.
pub(crate) const ROWS: usize = 128;
const SIGNATURE: [u8; 8] = *b"\x89PNG\r\n\x1a\n";
/// Ancillary, private, not to be copied by programs that change the picture.
const INDEX: [u8; 4] = *b"syIX";
const VERSION: u8 = 1;
/// More than any result: 160 megapixels and some room.
const MAX_PIXELS: u64 = 200_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    pub width: u32,
    pub height: u32,
    pub gray: bool,
    pub opaque: bool,
}
impl Layout {
    fn channels(&self) -> usize {
        match (self.gray, self.opaque) {
            (true, true) => 1,
            (true, false) => 2,
            (false, true) => 3,
            (false, false) => 4,
        }
    }
    fn code(&self) -> u8 {
        match (self.gray, self.opaque) {
            (true, true) => 0,
            (false, true) => 2,
            (true, false) => 4,
            (false, false) => 6,
        }
    }
    pub fn segments(&self) -> usize {
        (self.height as usize).div_ceil(ROWS)
    }
    fn rows(&self, segment: usize) -> usize {
        ROWS.min(self.height as usize - segment * ROWS)
    }
}

/// A compressed piece of the picture.
pub(crate) struct Segment {
    pub data: Vec<u8>,
    length: usize,
    adler: u32,
    raw: u64,
}

/// Compress the rows of one segment. `rows` are RGBA.
pub(crate) fn squeeze(layout: Layout, index: usize, rows: &[u8]) -> Result<Segment> {
    let count = layout.rows(index);
    let width = layout.width as usize;
    let channels = layout.channels();
    ensure!(
        rows.len() == count * width * 4,
        Internal,
        "segment of the wrong size"
    );
    let line = width * channels;
    let mut filtered = Vec::with_capacity((line + 1) * count);
    let (mut above, mut current) = (vec![0u8; line], vec![0u8; line]);
    let (mut sub, mut up) = (vec![0u8; line], vec![0u8; line]);
    for (y, row) in rows.chunks_exact(width * 4).enumerate() {
        gather(layout, row, &mut current);
        difference(&current, &mut sub, channels);
        // The first row must not refer to another segment.
        let best = if y == 0 {
            (1, &sub)
        } else {
            for ((d, a), b) in up.iter_mut().zip(&current).zip(&above) {
                *d = a.wrapping_sub(*b);
            }
            if effort(&up) <= effort(&sub) {
                (2, &up)
            } else {
                (1, &sub)
            }
        };
        filtered.push(best.0);
        filtered.extend_from_slice(best.1);
        std::mem::swap(&mut above, &mut current);
    }
    let last = index + 1 == layout.segments();
    let mut data = Vec::with_capacity(filtered.len() / 3 + 64);
    // Level 2 is a quarter smaller than level 1 here; from 3 on, time grows faster than
    // the files shrink.
    let mut packer = Compress::new(Compression::new(2), false);
    let flush = if last {
        FlushCompress::Finish
    } else {
        FlushCompress::Sync
    };
    loop {
        let used = packer.total_in() as usize;
        let room = data.capacity() - data.len();
        let status = packer
            .compress_vec(&filtered[used..], &mut data, flush)
            .or_kind(ErrorKind::Internal, "compressing")?;
        let all = packer.total_in() as usize == filtered.len();
        // Room left over means that the flush is complete.
        if status == Status::StreamEnd || (!last && all && data.len() < data.capacity()) {
            break;
        }
        data.reserve(room.max(filtered.len() / 8).max(64));
    }
    let mut adler = simd_adler32::Adler32::new();
    adler.write(&filtered);
    Ok(Segment {
        length: data.len(),
        data,
        adler: adler.finish(),
        raw: filtered.len() as u64,
    })
}
/// Keep only the channels the file needs.
fn gather(layout: Layout, row: &[u8], out: &mut [u8]) {
    let quads = row.as_chunks::<4>().0;
    match (layout.gray, layout.opaque) {
        (true, true) => {
            for (dst, p) in out.iter_mut().zip(quads) {
                *dst = p[1];
            }
        }
        (true, false) => {
            for (dst, p) in out.as_chunks_mut::<2>().0.iter_mut().zip(quads) {
                *dst = [p[1], p[3]];
            }
        }
        (false, true) => {
            for (dst, p) in out.as_chunks_mut::<3>().0.iter_mut().zip(quads) {
                *dst = [p[0], p[1], p[2]];
            }
        }
        (false, false) => out.copy_from_slice(row),
    }
}
fn difference(current: &[u8], out: &mut [u8], channels: usize) {
    let head = channels.min(current.len());
    out[..head].copy_from_slice(&current[..head]);
    for ((d, a), b) in out[head..].iter_mut().zip(&current[head..]).zip(current) {
        *d = a.wrapping_sub(*b);
    }
}
/// How far a filtered row is from being all zeros, a good guess of how it compresses.
fn effort(row: &[u8]) -> u32 {
    row.iter()
        .map(|b| u32::from(b.cast_signed().unsigned_abs()))
        .sum()
}

/// Where the compressed segments come from: memory, or a file they wait in.
pub(crate) enum Part<'a> {
    Memory(&'a Segment),
    File {
        file: &'a File,
        at: u64,
        length: usize,
        adler: u32,
        raw: u64,
    },
}
impl Segment {
    /// The data was written elsewhere; keep only what describes it.
    pub fn park(&mut self) {
        self.length = self.data.len();
        self.data = Vec::new();
    }
    pub fn parked<'a>(&self, file: &'a File, at: u64) -> Part<'a> {
        Part::File {
            file,
            at,
            length: self.length,
            adler: self.adler,
            raw: self.raw,
        }
    }
}

/// Write the whole file from its segments, given in order.
pub(crate) fn assemble(layout: Layout, parts: &[Part<'_>], out: &mut impl Write) -> Result<()> {
    ensure!(
        parts.len() == layout.segments(),
        Internal,
        "missing segments"
    );
    let mut at = SIGNATURE.len() as u64;
    out.write_all(&SIGNATURE)?;
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&layout.width.to_be_bytes());
    header.extend_from_slice(&layout.height.to_be_bytes());
    header.extend_from_slice(&[8, layout.code(), 0, 0, 0]);
    at += chunk(out, *b"IHDR", &[&header])?;

    let mut index = Vec::with_capacity(9 + parts.len() * 16 + 4);
    index.push(VERSION);
    index.extend_from_slice(&(ROWS as u32).to_be_bytes());
    index.extend_from_slice(&(parts.len() as u32).to_be_bytes());
    let mut total = 1u32;
    let mut buffer = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let (data, adler, raw) = match part {
            Part::Memory(s) => (s.data.as_slice(), s.adler, s.raw),
            Part::File {
                file,
                at,
                length,
                adler,
                raw,
            } => {
                buffer.resize(*length, 0);
                read_at(file, *at, &mut buffer)?;
                (buffer.as_slice(), *adler, *raw)
            }
        };
        // Header of the one zlib stream that all chunks form together.
        let head: &[u8] = if i == 0 { &[0x78, 0x01] } else { &[] };
        index.extend_from_slice(&(at + 8 + head.len() as u64).to_be_bytes());
        index.extend_from_slice(&u32::try_from(data.len())?.to_be_bytes());
        index.extend_from_slice(&adler.to_be_bytes());
        total = join(total, adler, raw);
        let tail = total.to_be_bytes();
        let tail: &[u8] = if i + 1 == parts.len() { &tail } else { &[] };
        at += chunk(out, *b"IDAT", &[head, data, tail])?;
    }
    // Its own length closes the index, so that it can be found from the end.
    index.extend_from_slice(&(index.len() as u32 + 4).to_be_bytes());
    chunk(out, INDEX, &[&index])?;
    chunk(out, *b"IEND", &[])?;
    Ok(())
}
fn chunk(out: &mut impl Write, name: [u8; 4], parts: &[&[u8]]) -> Result<u64> {
    let length: usize = parts.iter().map(|p| p.len()).sum();
    let mut crc = Crc::new();
    crc.update(&name);
    out.write_all(&u32::try_from(length)?.to_be_bytes())?;
    out.write_all(&name)?;
    for part in parts {
        crc.update(part);
        out.write_all(part)?;
    }
    out.write_all(&crc.sum().to_be_bytes())?;
    Ok(length as u64 + 12)
}
/// The Adler-32 of two pieces of data, from the ones of each piece.
fn join(first: u32, second: u32, length: u64) -> u32 {
    const BASE: u64 = 65_521;
    let (a1, b1) = (u64::from(first & 0xffff), u64::from(first >> 16));
    let (a2, b2) = (u64::from(second & 0xffff), u64::from(second >> 16));
    let a = (a1 + a2 + BASE - 1) % BASE;
    let b = (b1 + b2 + (length % BASE) * (a1 + BASE - 1)) % BASE;
    (b << 16 | a) as u32
}

/// Compress a complete picture, given as bands of rows, on several threads.
pub(crate) fn compress(layout: Layout, bands: &[Picture]) -> Result<Vec<Segment>> {
    let mut rows = Vec::new();
    for band in bands {
        rows.extend(band.pixels().chunks(layout.width as usize * 4 * ROWS));
    }
    ensure!(
        rows.len() == layout.segments(),
        Internal,
        "bands do not match the segments"
    );
    spread(rows.len(), |i| squeeze(layout, i, rows[i]))
}
pub(crate) fn encode(layout: Layout, bands: &[Picture]) -> Result<Vec<u8>> {
    let segments = compress(layout, bands)?;
    let size: usize = segments.iter().map(|s| s.data.len()).sum();
    let mut out = Vec::with_capacity(size + segments.len() * 40 + 256);
    let parts: Vec<Part> = segments.iter().map(Part::Memory).collect();
    assemble(layout, &parts, &mut out)?;
    Ok(out)
}

/// Run `work` for every index on a few threads and collect the results in order.
fn spread<T: Send>(count: usize, work: impl Fn(usize) -> Result<T> + Sync) -> Result<Vec<T>> {
    let threads = std::thread::available_parallelism()
        .map_or(2, |n| n.get() / 2)
        .clamp(1, 6)
        .min(count);
    if threads <= 1 {
        return (0..count).map(work).collect();
    }
    let next = AtomicUsize::new(0);
    let found = Mutex::new(Vec::with_capacity(count));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Relaxed);
                    if i >= count {
                        return;
                    }
                    let value = work(i);
                    let failed = value.is_err();
                    found
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push((i, value));
                    if failed {
                        next.store(count, Relaxed);
                    }
                }
            });
        }
    });
    let mut found = found.into_inner().unwrap_or_else(PoisonError::into_inner);
    found.sort_by_key(|(i, _)| *i);
    found.into_iter().map(|(_, value)| value).collect()
}

fn read_at(file: &File, mut at: u64, mut out: &mut [u8]) -> Result<()> {
    while !out.is_empty() {
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_read(file, out, at)?;
        #[cfg(not(windows))]
        let n = std::os::unix::fs::FileExt::read_at(file, out, at)?;
        ensure!(n > 0, Corrupt, "the file ends too early");
        at += n as u64;
        out = &mut out[n..];
    }
    Ok(())
}

/// A finished page on disk. Keeps the file open, so it stays readable even after the
/// cache removes it.
#[derive(Debug)]
pub(crate) struct Saved {
    file: File,
    pub layout: Layout,
    /// Position, length and checksum of every segment.
    segments: Vec<(u64, u32, u32)>,
}
impl Saved {
    /// The indexed cache file already is a PNG. Copy from the open handle without
    /// changing its cursor or materialising the decompressed strip.
    pub fn copy_to(&self, out: &mut impl Write) -> Result<()> {
        let size = self.file.metadata()?.len();
        let mut buffer = vec![0; 128 << 10];
        let mut at = 0;
        while at < size {
            let count = buffer.len().min((size - at) as usize);
            read_at(&self.file, at, &mut buffer[..count])?;
            out.write_all(&buffer[..count])?;
            at += count as u64;
        }
        Ok(())
    }
    /// Fails for a PNG written by another program, which has no index.
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        ensure!(size > 100, Corrupt, "file too short");
        let mut head = [0u8; 33];
        read_at(&file, 0, &mut head)?;
        let number = |b: &[u8]| b.iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
        let mut crc = Crc::new();
        crc.update(&head[12..29]);
        ensure!(
            head[..8] == SIGNATURE
                && number(&head[8..12]) == 13
                && head[12..16] == *b"IHDR"
                && head[24] == 8
                && head[26..29] == [0; 3]
                && number(&head[29..]) == u64::from(crc.sum()),
            Corrupt,
            "damaged PNG header"
        );
        let (gray, opaque) = match head[25] {
            0 => (true, true),
            2 => (false, true),
            4 => (true, false),
            6 => (false, false),
            other => sumiya_core::bail!(Unsupported, "colour type {other}"),
        };
        let layout = Layout {
            width: number(&head[16..20]) as u32,
            height: number(&head[20..24]) as u32,
            gray,
            opaque,
        };
        ensure!(
            layout.width > 0
                && layout.height > 0
                && u64::from(layout.width) * u64::from(layout.height) <= MAX_PIXELS,
            Corrupt,
            "impossible size"
        );
        // From the end: IEND, the checksum of the index, its length.
        let mut tail = [0u8; 20];
        read_at(&file, size - 20, &mut tail)?;
        let length = number(&tail[..4]);
        let expected = 13 + layout.segments() as u64 * 16;
        ensure!(
            tail[12..16] == *b"IEND" && length == expected && size > length + 24,
            Corrupt,
            "no index"
        );
        let index_at = size - length - 24;
        let mut index = vec![0u8; length as usize + 8];
        read_at(&file, index_at, &mut index)?;
        let mut crc = Crc::new();
        crc.update(&index[4..]);
        ensure!(
            number(&index[..4]) == length
                && index[4..8] == INDEX
                && u64::from(crc.sum()) == number(&tail[4..8]),
            Corrupt,
            "damaged index"
        );
        let index = &index[8..];
        ensure!(
            index[0] == VERSION
                && number(&index[1..5]) == ROWS as u64
                && number(&index[5..9]) == layout.segments() as u64,
            Unsupported,
            "written by another version"
        );
        // One contiguous IDAT per segment. A stale index must not replay a different
        // band, or dictate how much memory to allocate from the file size alone.
        let mut segments = Vec::with_capacity(layout.segments());
        let mut next = head.len() as u64;
        let line = u64::from(layout.width) * layout.channels() as u64 + 1;
        for (i, entry) in index[9..index.len() - 4]
            .as_chunks::<16>()
            .0
            .iter()
            .enumerate()
        {
            let at = number(&entry[..8]);
            let length = number(&entry[8..12]);
            let raw = line * layout.rows(i) as u64;
            // Each chunk has a length, name and CRC. The first also has the zlib
            // header. Allow ample room for deflate overhead and the sync flush.
            ensure!(
                at == next + 8 + if i == 0 { 2 } else { 0 }
                    && length > 0
                    && length <= raw + raw / 4 + 64,
                Corrupt,
                "invalid segment"
            );
            segments.push((at, length as u32, number(&entry[12..]) as u32));
            next = at + length + 4;
        }
        // The last IDAT includes the Adler-32 of the entire stream.
        ensure!(next + 4 == index_at, Corrupt, "misplaced index");
        Ok(Self {
            file,
            layout,
            segments,
        })
    }

    /// Decode some rows. Blocks, and uses several threads for many rows.
    pub fn rows(&self, range: Range<u32>) -> Result<Picture> {
        let (from, to) = (range.start as usize, range.end as usize);
        ensure!(
            from < to && to <= self.layout.height as usize,
            Invalid,
            "rows {range:?} of {}",
            self.layout.height
        );
        let line = self.layout.width as usize * 4;
        let first = from / ROWS;
        let count = to.div_ceil(ROWS) - first;
        let mut pixels: Arc<[u8]> = std::iter::repeat_n(0, line * (to - from)).collect();
        {
            let raw = Arc::get_mut(&mut pixels).or_kind(ErrorKind::Internal, "shared pixels")?;
            // Every segment writes to its own part of the picture.
            let mut parts = Vec::with_capacity(count);
            let mut rest = raw;
            for i in first..first + count {
                let top = i * ROWS;
                let rows = from.max(top)..to.min(top + self.layout.rows(i));
                let (part, next) = rest.split_at_mut(rows.len() * line);
                rest = next;
                parts.push(Mutex::new((i, rows.start - top..rows.end - top, part)));
            }
            spread(count, |n| {
                let mut part = parts[n].lock().unwrap_or_else(PoisonError::into_inner);
                let (index, rows, out) = &mut *part;
                self.segment(*index, rows.clone(), out)
            })?;
        }
        Picture::new(
            self.layout.width,
            (to - from) as u32,
            pixels,
            self.layout.opaque,
            self.layout.gray,
        )
    }
    fn segment(&self, index: usize, keep: Range<usize>, out: &mut [u8]) -> Result<()> {
        let (at, length, adler) = self.segments[index];
        let mut packed = vec![0; length as usize];
        read_at(&self.file, at, &mut packed)?;
        let channels = self.layout.channels();
        let line = self.layout.width as usize * channels;
        let rows = self.layout.rows(index);
        let mut raw = vec![0u8; rows * (line + 1)];
        let mut unpacker = Decompress::new(false);
        while (unpacker.total_out() as usize) < raw.len() {
            let (read, written) = (unpacker.total_in(), unpacker.total_out());
            let status = unpacker
                .decompress(
                    &packed[read as usize..],
                    &mut raw[written as usize..],
                    FlushDecompress::None,
                )
                .or_kind(ErrorKind::Corrupt, "damaged picture")?;
            let stuck = (read, written) == (unpacker.total_in(), unpacker.total_out());
            if stuck || status == Status::StreamEnd {
                break;
            }
        }
        let mut sum = simd_adler32::Adler32::new();
        sum.write(&raw);
        ensure!(
            unpacker.total_out() as usize == raw.len() && sum.finish() == adler,
            Corrupt,
            "damaged picture"
        );
        let mut above = vec![0u8; line];
        for (y, row) in raw.chunks_exact_mut(line + 1).enumerate() {
            let (filter, row) = row
                .split_first_mut()
                .or_kind(ErrorKind::Internal, "empty row")?;
            match *filter {
                0 => {}
                1 => undo_difference(row, channels),
                2 => {
                    for (v, a) in row.iter_mut().zip(&above) {
                        *v = v.wrapping_add(*a);
                    }
                }
                other => sumiya_core::bail!(Corrupt, "unexpected filter {other}"),
            }
            above.copy_from_slice(row);
            if keep.contains(&y) {
                let from = (y - keep.start) * self.layout.width as usize * 4;
                let target = &mut out[from..from + self.layout.width as usize * 4];
                scatter(self.layout, row, target);
            }
        }
        Ok(())
    }
}
fn undo_difference(row: &mut [u8], channels: usize) {
    fn run<const N: usize>(row: &mut [u8]) {
        let mut last = [0u8; N];
        for p in row.as_chunks_mut::<N>().0 {
            for (v, l) in p.iter_mut().zip(last) {
                *v = v.wrapping_add(l);
            }
            last = *p;
        }
    }
    match channels {
        1 => run::<1>(row),
        2 => run::<2>(row),
        3 => run::<3>(row),
        _ => run::<4>(row),
    }
}
fn scatter(layout: Layout, row: &[u8], out: &mut [u8]) {
    let quads = out.as_chunks_mut::<4>().0;
    match (layout.gray, layout.opaque) {
        (true, true) => {
            for (dst, v) in quads.iter_mut().zip(row) {
                *dst = [*v, *v, *v, 255];
            }
        }
        (true, false) => {
            for (dst, [v, a]) in quads.iter_mut().zip(row.as_chunks::<2>().0) {
                *dst = [*v, *v, *v, *a];
            }
        }
        (false, true) => {
            for (dst, [r, g, b]) in quads.iter_mut().zip(row.as_chunks::<3>().0) {
                *dst = [*r, *g, *b, 255];
            }
        }
        (false, false) => out.copy_from_slice(row),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn page(w: u32, h: u32, opaque: bool, gray: bool) -> Picture {
        let mut raw = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let a = (x * 3 + y * 5 + (x * y) % 17) as u8;
                let b = if gray { a } else { (x * 7) as u8 };
                raw.extend_from_slice(&[a, a, b, if opaque { 255 } else { (y * 9) as u8 }]);
            }
        }
        Picture::new(w, h, raw, opaque, gray).unwrap()
    }
    fn layout(p: &Picture) -> Layout {
        Layout {
            width: p.width(),
            height: p.height(),
            gray: p.is_gray(),
            opaque: p.is_opaque(),
        }
    }
    fn save(p: &Picture) -> (tempfile::NamedTempFile, Vec<u8>) {
        let raw = encode(layout(p), std::slice::from_ref(p)).unwrap();
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), &raw).unwrap();
        (file, raw)
    }

    #[test]
    fn other_programs_read_the_files_too() {
        for (opaque, gray) in [(true, true), (true, false), (false, true), (false, false)] {
            let p = page(300, 700, opaque, gray);
            let (file, raw) = save(&p);
            let foreign = image::load_from_memory(&raw).unwrap().into_rgba8();
            assert_eq!(foreign.as_raw().as_slice(), &p.pixels()[..]);
            let saved = Saved::open(file.path()).unwrap();
            let mut exported = Vec::new();
            saved.copy_to(&mut exported).unwrap();
            assert_eq!(exported, raw);
            assert_eq!(saved.rows(0..700).unwrap(), p);
            assert_eq!(
                saved.rows(120..390).unwrap(),
                p.crop(0, 120, 300, 270).unwrap()
            );
        }
    }
    #[test]
    fn damage_is_noticed() {
        let p = page(200, 400, true, true);
        let (file, raw) = save(&p);
        assert!(Saved::open(file.path()).unwrap().rows(390..401).is_err());
        // Inside the compressed data of the second segment.
        let mut broken = raw.clone();
        let middle = raw.len() / 2;
        broken[middle] ^= 0x55;
        std::fs::write(file.path(), &broken).unwrap();
        assert!(Saved::open(file.path()).unwrap().rows(0..400).is_err());
        std::fs::write(file.path(), &raw[..raw.len() - 9]).unwrap();
        assert!(Saved::open(file.path()).is_err());
        // A PNG made elsewhere, as version 0.2 wrote them.
        let other = image::RgbaImage::from_pixel(50, 50, image::Rgba([9, 9, 9, 255]));
        other
            .save_with_format(file.path(), image::ImageFormat::Png)
            .unwrap();
        assert!(Saved::open(file.path()).is_err());
    }
    #[test]
    fn an_index_cannot_replay_another_band() {
        let (file, mut raw) = save(&page(48, 256, true, true));
        // Copy both the first segment's address and its checksum, and give the
        // changed index a valid CRC. The rows themselves would pass their checksum.
        let end = raw.len() - 16;
        let index = end - (4 + 13 + 2 * 16);
        let first = index + 4 + 9;
        raw.copy_within(first..first + 16, first + 16);
        let mut crc = Crc::new();
        crc.update(&raw[index..end]);
        raw[end..end + 4].copy_from_slice(&crc.sum().to_be_bytes());
        std::fs::write(file.path(), raw).unwrap();
        assert!(Saved::open(file.path()).is_err());
    }

    #[test]
    fn a_tiny_page_cannot_claim_an_oversized_compressed_buffer() {
        let picture = page(1, 1, true, true);
        let layout = layout(&picture);
        let mut segment = squeeze(layout, 0, picture.pixels()).unwrap();
        segment.data.resize(4096, 0);
        let mut file = tempfile::NamedTempFile::new().unwrap();
        assemble(layout, &[Part::Memory(&segment)], &mut file).unwrap();
        assert!(Saved::open(file.path()).is_err());
    }

    proptest! {
        #[test]
        fn checksums_join(a in proptest::collection::vec(any::<u8>(), 0..400), b in proptest::collection::vec(any::<u8>(), 0..400)) {
            let sum = |d: &[u8]| { let mut s = simd_adler32::Adler32::new(); s.write(d); s.finish() };
            prop_assert_eq!(join(sum(&a), sum(&b), b.len() as u64), sum(&[a.clone(), b.clone()].concat()));
        }
    }
}
