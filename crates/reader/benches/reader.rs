//! How long pages take, next to what version 0.2 did: it opened, listed and sorted the
//! archive again for every page, and made covers from the whole picture.
#[path = "../tests/common/mod.rs"]
mod common;
use common::{encode, *};
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use std::{
    fs::File,
    hint::black_box,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};
use sumiya_core::text::natural_key;
use sumiya_reader::*;
use zip::CompressionMethod;

/// The page reading of version 0.2.
mod before {
    use super::*;
    pub fn page(path: &Path, index: usize) -> Vec<u8> {
        if path.extension().is_some_and(|e| e == "cb7") {
            return seven(path, index);
        }
        let mut archive = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
        let mut files: Vec<String> = archive
            .file_names()
            .flatten()
            .filter(|n| !n.starts_with("__MACOSX/") && is_page_name(n))
            .map(String::from)
            .collect();
        files.sort_by_cached_key(|n| natural_key(n));
        let mut out = Vec::new();
        archive
            .by_name(&files[index])
            .unwrap()
            .take(MAX_PAGE_BYTES)
            .read_to_end(&mut out)
            .unwrap();
        out
    }
    fn seven(path: &Path, index: usize) -> Vec<u8> {
        let mut archive = sevenz_rust2::ArchiveReader::new(
            File::open(path).unwrap(),
            sevenz_rust2::Password::empty(),
        )
        .unwrap();
        let mut names: Vec<String> = archive
            .archive()
            .files
            .iter()
            .map(|f| f.name().to_owned())
            .collect();
        names.sort_by_cached_key(|n| natural_key(n));
        archive.read_file(&names[index]).unwrap()
    }
    pub fn decode(bytes: &[u8]) -> image::RgbaImage {
        image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .unwrap()
            .decode()
            .unwrap()
            .into_rgba8()
    }
}

fn pages(count: u32, width: u32, height: u32) -> Files {
    let kinds: Vec<Vec<u8>> = (0..8)
        .map(|seed| scanned_jpeg(width, height, seed))
        .collect();
    (0..count)
        .map(|n| (format!("Capitolo/{n}.jpg"), kinds[n as usize % 8].clone()))
        .collect()
}
fn put(dir: &Path, name: &str, data: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, data).unwrap();
    path
}

fn pictures(c: &mut Criterion) {
    let page = scanned(1600, 2400, 1);
    let whole = image::DynamicImage::ImageRgb8(page.clone());
    let options = DecodeOptions::default();
    let mut samples = vec![
        ("jpeg", scanned_jpeg(1600, 2400, 1)),
        ("png", encode(&whole, image::ImageFormat::Png)),
        ("webp", encode(&whole, image::ImageFormat::WebP)),
    ];
    {
        use zune_core::{bit_depth::BitDepth, colorspace::ColorSpace, options::EncoderOptions};
        let settings = EncoderOptions::new(1600, 2400, ColorSpace::RGB, BitDepth::Eight);
        let mut raw = Vec::new();
        zune_jpegxl::JxlSimpleEncoder::new(page.as_raw(), settings)
            .encode(&mut raw)
            .unwrap();
        samples.push(("jxl", raw));
    }
    let mut group = c.benchmark_group("probe");
    for (name, raw) in &samples {
        group.bench_function(*name, |b| b.iter(|| probe(black_box(raw)).unwrap()));
    }
    group.finish();

    let mut group = c.benchmark_group("decode 1600x2400");
    for (name, raw) in &samples {
        group.bench_function(*name, |b| {
            b.iter(|| decode(black_box(raw), &options).unwrap())
        });
        if *name != "jxl" {
            group.bench_function(format!("{name} (0.2)"), |b| {
                b.iter(|| before::decode(black_box(raw)))
            });
        }
    }
    group.finish();

    let mut group = c.benchmark_group("cover 384");
    for (name, raw) in &samples {
        group.bench_function(*name, |b| {
            b.iter(|| decode_scaled(black_box(raw), 384).unwrap())
        });
        if *name != "jxl" {
            group.bench_function(format!("{name} (0.2)"), |b| {
                b.iter(|| {
                    image::DynamicImage::ImageRgba8(before::decode(black_box(raw)))
                        .thumbnail(384, 384)
                })
            });
        }
    }
    group.finish();

    let large = scanned_jpeg(3200, 4800, 1);
    c.bench_function("cover 384 of jpeg 3200x4800", |b| {
        b.iter(|| decode_scaled(black_box(&large), 384).unwrap())
    });

    let picture = decode(&samples[0].1, &options).unwrap();
    c.bench_function("margins 1600x2400", |b| {
        b.iter(|| margins(black_box(&picture)))
    });
    c.bench_function("shrink 1600x2400 to 1200", |b| {
        b.iter(|| shrink(black_box(&picture), 1200).unwrap())
    });
}

fn archives(c: &mut Criterion) {
    let dir = tempfile::tempdir().unwrap();
    let long = pages(3000, 200, 300);
    let large = pages(200, 1600, 2400);
    let solid = pages(60, 800, 1200);
    let books = [
        (
            "zip 3000 pages",
            put(
                dir.path(),
                "long.cbz",
                &zip(&long, CompressionMethod::Stored),
            ),
            3000,
        ),
        (
            "zip 200 large pages",
            put(
                dir.path(),
                "large.cbz",
                &zip(&large, CompressionMethod::Stored),
            ),
            200,
        ),
        (
            "zip deflated 200",
            put(
                dir.path(),
                "deflated.cbz",
                &zip(&large, CompressionMethod::Deflated),
            ),
            200,
        ),
    ];
    let rar = put(
        dir.path(),
        "large.cbr",
        &rar(&large, rars::ArchiveVersion::Rar50, false, true),
    );
    let seven = put(dir.path(), "solid.cb7", &seven(&solid, 60, None));

    let mut group = c.benchmark_group("open");
    for (name, path, _) in &books {
        group.bench_function(*name, |b| b.iter(|| Book::open(path).unwrap()));
        let index = Book::open(path).unwrap().index();
        group.bench_function(format!("{name}, index known"), |b| {
            b.iter_batched(
                || index.clone(),
                |index| Book::with_index(path, index, &ctl()).unwrap(),
                BatchSize::LargeInput,
            )
        });
    }
    group.bench_function("rar 200 large pages", |b| {
        b.iter(|| Book::open(&rar).unwrap())
    });
    group.finish();

    let mut group = c.benchmark_group("random page");
    let turn = AtomicU32::new(0);
    let next = |count: u32| turn.fetch_add(7919, Ordering::Relaxed) % count;
    let ctl = ctl();
    for (name, path, count) in &books {
        let book = Book::open(path).unwrap();
        group.bench_function(*name, |b| b.iter(|| book.page(next(*count), &ctl).unwrap()));
        group.bench_function(format!("{name} (0.2)"), |b| {
            b.iter(|| before::page(path, next(*count) as usize))
        });
    }
    let book = Book::open(&rar).unwrap();
    group.bench_function("rar 200 large pages", |b| {
        b.iter(|| book.page(next(200), &ctl).unwrap())
    });
    group.bench_function("rar 200 large pages, opened each time", |b| {
        b.iter(|| Book::open(&rar).unwrap().page(next(200), &ctl).unwrap())
    });
    group.finish();

    let mut group = c.benchmark_group("solid 7z, 60 pages in order");
    group.sample_size(10);
    group.bench_function("now", |b| {
        b.iter(|| {
            let book = Book::open(&seven).unwrap();
            for page in 0..60 {
                black_box(book.page(page, &ctl).unwrap());
            }
        })
    });
    group.bench_function("0.2", |b| {
        b.iter(|| {
            for page in 0..60 {
                black_box(before::page(&seven, page));
            }
        })
    });
    group.finish();

    let mut group = c.benchmark_group("measure all sizes");
    group.bench_function("zip 3000 pages", |b| {
        b.iter_batched(
            || Book::open(&books[0].1).unwrap(),
            |book| assert_eq!(book.measure(&ctl).unwrap(), 3000),
            BatchSize::LargeInput,
        )
    });
    group.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .sample_size(20)
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(2));
    targets = pictures, archives
}
criterion_main!(benches);
