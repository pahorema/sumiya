//! Books and pictures made on the spot, shared by the tests and the benchmarks.
#![allow(dead_code)]
use std::{
    io::{Cursor, Write},
    path::Path,
};
use sumiya_core::{Ctl, Priority};

pub type Files = Vec<(String, Vec<u8>)>;

pub fn ctl() -> Ctl {
    Ctl::new(Priority::Visible)
}

/// A page with paper, frames and tones, never the same for two seeds.
pub fn drawing(width: u32, height: u32, seed: u32) -> image::RgbImage {
    image::RgbImage::from_fn(width, height, |x, y| {
        let border = (width / 16).max(1);
        if x < border || y < border || x + border >= width || y + border >= height {
            return image::Rgb([252, 252, 250]);
        }
        let frame = (x / border + y / border + seed).is_multiple_of(7);
        let tone = ((x * 7 + y * 13 + seed * 31) % 97) as u8;
        let dots = (x / 3 + y / 3).is_multiple_of(2);
        if frame {
            image::Rgb([20, 18, 22])
        } else if dots {
            image::Rgb([200 - tone, 190 - tone / 2, 180])
        } else {
            image::Rgb([235, 230 - tone / 4, 225])
        }
    })
}
/// A page as scanners make them: soft tones and thin lines. Compresses like a real one.
pub fn scanned(width: u32, height: u32, seed: u32) -> image::RgbImage {
    image::RgbImage::from_fn(width, height, |x, y| {
        let border = width / 20;
        if x < border || y < border || x + border >= width || y + border >= height {
            return image::Rgb([252, 252, 250]);
        }
        if (x / 5 + y / 3 + seed).is_multiple_of(40) {
            return image::Rgb([20, 20, 25]);
        }
        let (a, b) = ((x + seed * 40) as f32 / 90., y as f32 / 70.);
        let tone = ((a.sin() + b.cos()) * 50. + 150.) as u8;
        image::Rgb([tone, tone, tone - 4])
    })
}
pub fn scanned_jpeg(width: u32, height: u32, seed: u32) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88)
        .encode_image(&scanned(width, height, seed))
        .unwrap();
    out
}
pub fn png(width: u32, height: u32, seed: u32) -> Vec<u8> {
    encode(
        &drawing(width, height, seed).into(),
        image::ImageFormat::Png,
    )
}
pub fn jpeg(width: u32, height: u32, seed: u32) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88)
        .encode_image(&drawing(width, height, seed))
        .unwrap();
    out
}
pub fn encode(picture: &image::DynamicImage, format: image::ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    picture.write_to(&mut out, format).unwrap();
    out.into_inner()
}

/// The names of ten pages in the order they are read, with their bytes.
pub fn ten_pages() -> Files {
    (1..=10)
        .map(|n| {
            let name = if n <= 5 {
                format!("Capitolo 2/tavola{n}.png")
            } else {
                format!("Capitolo 10/tavola{n}.png")
            };
            (name, png(20 + n, 30, n))
        })
        .collect()
}
/// The same pages shuffled among things that are not pages.
pub fn untidy(pages: &Files) -> Files {
    let mut files = pages.clone();
    files.reverse();
    files.swap(2, 7);
    let junk = png(5, 5, 0);
    for name in [
        "__MACOSX/Capitolo 2/._tavola1.png",
        "Capitolo 2/.nascosta.png",
        "@eaDir/miniatura.jpg",
    ] {
        files.insert(3, (name.to_owned(), junk.clone()));
    }
    files.push(("Thumbs.db".to_owned(), vec![1, 2, 3]));
    files.push((
        "ComicInfo.xml".to_owned(),
        b"<ComicInfo><Series>Prova</Series><Number>7</Number></ComicInfo>".to_vec(),
    ));
    files
}

pub fn write_folder(root: &Path, files: &Files) {
    for (name, data) in files {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }
}
pub fn zip(files: &Files, method: zip::CompressionMethod) -> Vec<u8> {
    let options = zip::write::SimpleFileOptions::default().compression_method(method);
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in files {
        writer.start_file(name.as_str(), options).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}
pub fn tar(files: &Files) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        builder
            .append_data(&mut header, name, data.as_slice())
            .unwrap();
    }
    builder.into_inner().unwrap()
}
/// `block` files share each compressed block.
pub fn seven(files: &Files, block: usize, password: Option<&str>) -> Vec<u8> {
    use sevenz_rust2::{
        ArchiveEntry, ArchiveWriter, EncoderMethod, Password, SourceReader,
        encoder_options::{AesEncoderOptions, Lzma2Options},
    };
    let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    let mut methods = vec![
        sevenz_rust2::EncoderConfiguration::new(EncoderMethod::LZMA2)
            .with_options(Lzma2Options::from_level(1).into()),
    ];
    if let Some(password) = password {
        methods.insert(0, AesEncoderOptions::new(Password::from(password)).into());
    }
    writer.set_content_methods(methods);
    writer.set_encrypt_header(password.is_some_and(|p| p.starts_with("header")));
    for group in files.chunks(block) {
        let entries = group
            .iter()
            .map(|(n, _)| ArchiveEntry::new_file(n))
            .collect();
        let readers = group
            .iter()
            .map(|(_, d)| SourceReader::new(d.as_slice()))
            .collect();
        writer.push_archive_entries(entries, readers).unwrap();
    }
    writer.finish().unwrap().into_inner()
}
pub fn rar(files: &Files, version: rars::ArchiveVersion, solid: bool, store: bool) -> Vec<u8> {
    rar_builder(files, version)
        .solid(solid)
        .store(store)
        .to_bytes()
        .unwrap()
}
pub fn rar_builder(files: &Files, version: rars::ArchiveVersion) -> rars::Builder {
    let mut builder = rars::Builder::new(version);
    for (name, data) in files {
        builder
            .add_bytes(name.clone().into_bytes(), data.clone(), None, None)
            .unwrap();
    }
    builder
}
