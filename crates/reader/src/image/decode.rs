//! From the bytes of a file to a [`Picture`].
use super::{
    ImageFormat, canvas,
    color::{Samples, converter},
    probe::{admit, probe},
    scale::{Reducer, shrink_to, thumbnail_size},
    system,
};
use crate::{
    book::too_large,
    limits::{DECODING_BYTES, MAX_HEIGHT, MAX_PAGE_BYTES, MAX_PIXELS},
    source::lock,
};
use image::{ColorType, DynamicImage, ImageDecoder, metadata::Orientation};
use jxl_oxide::{AllocTracker, EnumColourEncoding, JxlImage, JxlThreadPool, RenderingIntent};
use std::{
    io::Cursor,
    sync::{Arc, Condvar, Mutex, OnceLock, PoisonError},
    time::Duration,
};
use sumiya_core::{CancellationToken, Error, ErrorKind, Picture, Result};
use sumiya_diagnostics::Metric;
use zune_core::{
    bytestream::ZCursor,
    colorspace::ColorSpace,
    options::{DecoderOptions, JpegScale},
};
use zune_jpeg::{JpegDecoder, errors::DecodeErrors};

#[derive(Clone, Debug)]
pub struct DecodeOptions {
    /// Larger pictures are refused. Never more than [`MAX_PIXELS`].
    pub max_pixels: u64,
    pub cancel: CancellationToken,
}
impl Default for DecodeOptions {
    fn default() -> Self {
        Self {
            max_pixels: MAX_PIXELS,
            cancel: CancellationToken::new(),
        }
    }
}

/// Large pictures decoded at once could fill the memory of the machine: they take
/// turns. One alone always goes through, whatever its size.
struct Gate {
    used: Mutex<u64>,
    freed: Condvar,
}
static GATE: Gate = Gate {
    used: Mutex::new(0),
    freed: Condvar::new(),
};
struct Pass(u64);
impl Gate {
    fn enter(&'static self, bytes: u64, cancel: &CancellationToken) -> Result<Pass> {
        let mut used = lock(&self.used);
        while *used > 0 && *used + bytes > DECODING_BYTES {
            if cancel.is_cancelled() {
                return Err(Error::cancelled());
            }
            used = self
                .freed
                .wait_timeout(used, Duration::from_millis(50))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        *used += bytes;
        Ok(Pass(bytes))
    }
}
impl Drop for Pass {
    fn drop(&mut self) {
        *lock(&GATE.used) -= self.0;
        GATE.freed.notify_all();
    }
}

fn damaged(e: impl std::error::Error + Send + Sync + 'static) -> Error {
    Error::from_cause(ErrorKind::Corrupt, e).key("error-page-damaged")
}

/// Decode a page at full size.
pub fn decode(bytes: &[u8], options: &DecodeOptions) -> Result<Picture> {
    run(bytes, options, None)
}

/// Decode a picture that fits in a square of `max_side`, for covers and thumbnails.
/// Costs much less than decoding it whole where the format allows.
pub fn decode_scaled(bytes: &[u8], max_side: u32) -> Result<Picture> {
    run(bytes, &DecodeOptions::default(), Some(max_side.max(1)))
}

// For a JPEG whose height comes after the scan the decoder must reserve the
// largest possible output up front.
const MAX_DNL_PIXELS: u64 = 40_000_000;

fn run(bytes: &[u8], options: &DecodeOptions, side: Option<u32>) -> Result<Picture> {
    if bytes.len() as u64 > MAX_PAGE_BYTES {
        return Err(too_large(bytes.len() as u64));
    }
    if options.cancel.is_cancelled() {
        return Err(Error::cancelled());
    }
    let head = probe(bytes)?;
    let stored = if swaps(head.orientation) {
        (head.height, head.width)
    } else {
        head.size()
    };
    let delayed = head.format == ImageFormat::Jpeg && stored.1 == 0;
    let pixels = if delayed {
        admit(stored.0, 1, options.max_pixels)?;
        options.max_pixels.min(MAX_DNL_PIXELS)
    } else {
        admit(head.width, head.height, options.max_pixels)?;
        u64::from(head.width) * u64::from(head.height)
    };
    // A thumbnail still needs the entire image unless the codec can reduce it.
    // JPEG XL keeps its render planes alive while writing the RGBA canvas.
    let per_pixel = match head.format {
        ImageFormat::Jxl => 16 + 4,
        ImageFormat::Png if side.is_some() => 4,
        _ => 8,
    };
    let pass = GATE.enter(pixels * per_pixel, &options.cancel)?;
    if options.cancel.is_cancelled() {
        return Err(Error::cancelled());
    }
    let timer = Metric::Decode.timer();
    let picture = match head.format {
        ImageFormat::Jpeg => jpeg(bytes, stored, options, side),
        ImageFormat::Png => png(bytes, options, side),
        ImageFormat::Webp => {
            // VP8L's alpha_is_used bit is advisory (RFC 9649 §3.4). Asking for RGBA
            // avoids a second full canvas, packing it to RGB and expanding it again.
            // Copy only when the compressed input is smaller than the canvas saved.
            let mut hinted;
            let data = if bytes.get(12..16) == Some(b"VP8L")
                && bytes.get(24).is_some_and(|b| b & 0x10 == 0)
                && (bytes.len() as u64) < pixels * 4
            {
                hinted = bytes.to_vec();
                hinted[24] |= 0x10;
                &hinted[..]
            } else {
                bytes
            };
            let decoder =
                image::codecs::webp::WebPDecoder::new(Cursor::new(data)).map_err(damaged)?;
            through_image(decoder, pixels)
        }
        ImageFormat::Gif => {
            let decoder =
                image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).map_err(damaged)?;
            through_image(decoder, pixels)
        }
        ImageFormat::Bmp => {
            let decoder =
                image::codecs::bmp::BmpDecoder::new(Cursor::new(bytes)).map_err(damaged)?;
            through_image(decoder, pixels)
        }
        ImageFormat::Tiff => {
            let decoder =
                image::codecs::tiff::TiffDecoder::new(Cursor::new(bytes)).map_err(damaged)?;
            through_image(decoder, pixels)
        }
        ImageFormat::Jxl => jxl(bytes, options),
        ImageFormat::Avif | ImageFormat::Heic => {
            system::decode(bytes, head.format, side, options.max_pixels)
        }
    };
    let picture = match picture {
        Ok(picture) => picture,
        Err(e) => {
            timer.discard();
            return Err(e.context(format!("decoding {}", head.format.name())));
        }
    };
    if options.cancel.is_cancelled() {
        return Err(Error::cancelled());
    }
    let picture = if let Some(side) = side {
        // JPEG rounds both reduced dimensions up independently. The final
        // thumbnail must have the aspect ratio of the original, not that preview.
        let source = if head.format == ImageFormat::Jpeg && !delayed {
            stored
        } else {
            picture.size()
        };
        shrink_to(&picture, thumbnail_size(source, side))?
    } else {
        picture
    };
    let picture = match head.format {
        // These decoders turn the picture by themselves.
        ImageFormat::Jxl | ImageFormat::Avif | ImageFormat::Heic => picture,
        _ => turn(picture, head.orientation)?,
    };
    drop(pass);
    Ok(picture)
}

fn jpeg_error(e: DecodeErrors) -> Error {
    match e {
        DecodeErrors::Cancelled => Error::cancelled(),
        DecodeErrors::Unsupported(_) => {
            Error::new(ErrorKind::Unsupported, e.to_string()).key("error-page-format")
        }
        e => Error::new(ErrorKind::Corrupt, e.to_string()).key("error-page-damaged"),
    }
}

fn jpeg(
    bytes: &[u8],
    (width, height): (u32, u32),
    options: &DecodeOptions,
    side: Option<u32>,
) -> Result<Picture> {
    let room = if height == 0 {
        (options.max_pixels.min(MAX_DNL_PIXELS) / u64::from(width)).min(u64::from(MAX_HEIGHT))
            as usize
    } else {
        height as usize
    };
    let settings = DecoderOptions::new_fast()
        .set_max_width(width as usize)
        .set_max_height(room)
        .jpeg_set_max_scans(200)
        .jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), settings);
    decoder.set_cancel({
        let cancel = options.cancel.clone();
        move || cancel.is_cancelled()
    });
    decoder.decode_headers().map_err(jpeg_error)?;

    let samples = match decoder.input_colorspace() {
        Some(ColorSpace::Luma) => Samples::Gray,
        Some(ColorSpace::CMYK | ColorSpace::YCCK) => Samples::Cmyk,
        _ => Samples::Rgb,
    };
    let convert = decoder
        .icc_profile()
        .and_then(|icc| converter(&icc, samples));

    let mut settings = settings;
    // The decoder has no direct way from these to RGBA.
    let plain = decoder.input_colorspace() == Some(ColorSpace::RGB);
    if plain {
        settings = settings.jpeg_set_out_colorspace(ColorSpace::RGB);
    } else if samples == Samples::Cmyk && convert.is_some() {
        settings = settings.jpeg_set_out_colorspace(ColorSpace::CMYK);
    }
    if let Some(side) = side.filter(|_| height > 0) {
        let target = thumbnail_size((width, height), side);
        // The decoder can stop at an eighth of the size and save the rest of the work.
        // It offers sizes in between too, but those take longer than the whole picture.
        if width.div_ceil(8) >= target.0 && height.div_ceil(8) >= target.1 {
            settings = settings.jpeg_set_scale(JpegScale::Eighth);
        }
    }
    decoder.set_options(settings);

    let (width, height, mut pixels) = if height == 0 {
        let raw = decoder.decode().map_err(jpeg_error)?;
        let (w, h) = decoder.dimensions().unwrap_or_default();
        admit(w as u32, h as u32, options.max_pixels)?;
        let mut pixels = canvas(w as u32, h as u32);
        if let Some(out) = Arc::get_mut(&mut pixels) {
            if plain {
                widen(png::ColorType::Rgb, &raw, out);
            } else {
                out.copy_from_slice(&raw);
            }
        }
        (w as u32, h as u32, pixels)
    } else {
        let (w, h) = decoder
            .output_dimensions()
            .unwrap_or((width as usize, height as usize));
        let mut pixels = canvas(w as u32, h as u32);
        if let Some(out) = Arc::get_mut(&mut pixels) {
            if plain {
                decoder
                    .decode_into(&mut out[..w * h * 3])
                    .map_err(jpeg_error)?;
                widen_in_place(png::ColorType::Rgb, out);
            } else {
                decoder.decode_into(out).map_err(jpeg_error)?;
            }
        }
        (w as u32, h as u32, pixels)
    };
    let mut gray = samples == Samples::Gray;
    if let (Some(convert), Some(out)) = (convert, Arc::get_mut(&mut pixels)) {
        if samples == Samples::Cmyk {
            // These files store the paper left white, profiles want the ink.
            out.iter_mut().for_each(|v| *v = 255 - *v);
        }
        convert.apply(out, samples);
        gray &= convert.keeps_gray();
    }
    Picture::new(width, height, pixels, true, gray)
}

fn png_error(e: png::DecodingError) -> Error {
    match e {
        png::DecodingError::LimitsExceeded => {
            Error::from_cause(ErrorKind::Unsupported, e).key("error-page-dimensions")
        }
        e => damaged(e),
    }
}

/// One row of any eight bit PNG as RGBA.
fn widen(color: png::ColorType, row: &[u8], out: &mut [u8]) {
    let out = out.as_chunks_mut::<4>().0;
    match color {
        png::ColorType::Rgba => out.as_flattened_mut().copy_from_slice(row),
        png::ColorType::Rgb => {
            for (o, [r, g, b]) in out.iter_mut().zip(row.as_chunks::<3>().0) {
                *o = [*r, *g, *b, 255];
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for (o, [v, a]) in out.iter_mut().zip(row.as_chunks::<2>().0) {
                *o = [*v, *v, *v, *a];
            }
        }
        // The decoder has already looked up the palette.
        png::ColorType::Grayscale | png::ColorType::Indexed => {
            for (o, v) in out.iter_mut().zip(row) {
                *o = [*v, *v, *v, 255];
            }
        }
    }
}

/// Expand packed samples in the front of the canvas without another page-sized
/// allocation. Work backwards in disjoint spans so `widen` can still use whole
/// slices. Only the first three pixels can overlap their own source.
fn widen_in_place(color: png::ColorType, out: &mut [u8]) {
    let samples = color.samples();
    if samples == 4 {
        return;
    }
    let mut end = out.len() / 4;
    while end > 3 {
        let start = (end * samples).div_ceil(4);
        let (raw, rgba) = out.split_at_mut(start * 4);
        widen(
            color,
            &raw[start * samples..end * samples],
            &mut rgba[..(end - start) * 4],
        );
        end = start;
    }
    let mut first = [0; 9];
    let raw = &mut first[..end * samples];
    raw.copy_from_slice(&out[..raw.len()]);
    widen(color, raw, &mut out[..end * 4]);
}

fn png(bytes: &[u8], options: &DecodeOptions, side: Option<u32>) -> Result<Picture> {
    // The decoder's default allocation limit covers row buffers and metadata,
    // not the canvas. A palette or profile can dwarf the pixels of a tiny image.
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    decoder.set_ignore_text_chunk(true);
    decoder.ignore_checksums(true);
    let mut reader = decoder.read_info().map_err(png_error)?;
    let (width, height) = (reader.info().width, reader.info().height);
    let (color, _) = reader.output_color_type();
    let gray = matches!(
        color,
        png::ColorType::Grayscale | png::ColorType::GrayscaleAlpha
    );
    let alpha = matches!(color, png::ColorType::Rgba | png::ColorType::GrayscaleAlpha);
    let samples = if gray { Samples::Gray } else { Samples::Rgb };
    let convert = reader
        .info()
        .icc_profile
        .as_ref()
        .filter(|_| reader.info().srgb.is_none())
        .and_then(|icc| converter(icc, samples));
    let gray = gray && convert.as_ref().is_none_or(|c| c.keeps_gray());

    let stopped = |y: u32| y.is_multiple_of(256) && options.cancel.is_cancelled();
    let target = side.map(|side| thumbnail_size((width, height), side));
    if let Some(target) = target.filter(|t| *t != (width, height) && !reader.info().interlaced) {
        let mut reducer = Reducer::new((width, height), target, alpha);
        let mut line = vec![0; width as usize * 4];
        let mut y = 0;
        while let Some(row) = reader.next_row().map_err(png_error)? {
            widen(color, row.data(), &mut line);
            if let Some(convert) = &convert {
                convert.apply(&mut line, samples);
            }
            reducer.push(&line);
            y += 1;
            if stopped(y) {
                return Err(Error::cancelled());
            }
        }
        return reducer.finish(!alpha, gray);
    }

    let mut pixels = canvas(width, height);
    if let Some(out) = Arc::get_mut(&mut pixels) {
        let stride = width as usize * 4;
        if reader.info().interlaced {
            reader.next_frame(out).map_err(png_error)?;
            widen_in_place(color, out);
        } else {
            for (y, out) in (0..).zip(out.chunks_mut(stride)) {
                let row = reader
                    .next_row()
                    .map_err(png_error)?
                    .ok_or_else(|| Error::new(ErrorKind::Corrupt, "rows are missing"))?;
                widen(color, row.data(), out);
                if stopped(y) {
                    return Err(Error::cancelled());
                }
            }
        }
        if let Some(convert) = &convert {
            convert.apply(out, samples);
        }
    }
    let opaque = !alpha || Picture::all_opaque(&pixels);
    Picture::new(width, height, pixels, opaque, gray)
}

/// Formats the `image` crate decodes well enough.
fn through_image(mut decoder: impl ImageDecoder, pixels: u64) -> Result<Picture> {
    let (width, height) = decoder.dimensions();
    admit(width, height, pixels)?;
    let color = decoder.color_type();
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_PIXELS * 8);
    decoder.set_limits(limits).map_err(damaged)?;
    let icc = decoder.icc_profile().ok().flatten();
    let gray = matches!(
        color,
        ColorType::L8 | ColorType::L16 | ColorType::La8 | ColorType::La16
    );
    let alpha = color.has_alpha();
    let packed = match color {
        ColorType::Rgba8 => Some(png::ColorType::Rgba),
        ColorType::Rgb8 => Some(png::ColorType::Rgb),
        ColorType::L8 => Some(png::ColorType::Grayscale),
        ColorType::La8 => Some(png::ColorType::GrayscaleAlpha),
        _ => None,
    };
    let mut pixels = if let Some(packed) = packed {
        let mut pixels = canvas(width, height);
        if let Some(out) = Arc::get_mut(&mut pixels) {
            let len = decoder.total_bytes() as usize;
            decoder.read_image(&mut out[..len]).map_err(damaged)?;
            widen_in_place(packed, out);
        }
        pixels
    } else {
        let full = DynamicImage::from_decoder(decoder).map_err(damaged)?;
        full.into_rgba8().into_raw().into()
    };
    let samples = if gray { Samples::Gray } else { Samples::Rgb };
    if let Some(convert) = icc.and_then(|icc| converter(&icc, samples))
        && let Some(out) = Arc::get_mut(&mut pixels)
    {
        convert.apply(out, samples);
        if gray && !convert.keeps_gray() {
            return Picture::inspect(width, height, pixels);
        }
    }
    let opaque = !alpha || Picture::all_opaque(&pixels);
    Picture::new(width, height, pixels, opaque, gray)
}

/// JPEG XL is slow enough to deserve several cores, but not all of them.
fn jxl_pool() -> JxlThreadPool {
    static POOL: OnceLock<JxlThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(4, usize::from);
        JxlThreadPool::rayon(Some((cores / 2).clamp(2, 8)))
    })
    .clone()
}

fn jxl(bytes: &[u8], options: &DecodeOptions) -> Result<Picture> {
    let max_pixels = options.max_pixels.min(MAX_PIXELS);
    let failed = |e: Box<dyn std::error::Error + Send + Sync>| {
        Error::new(ErrorKind::Corrupt, e.to_string()).key("error-page-damaged")
    };
    let mut image = JxlImage::builder()
        .pool(jxl_pool())
        .alloc_tracker(AllocTracker::with_limit(
            (max_pixels as usize).saturating_mul(16),
        ))
        .read(Cursor::new(bytes))
        .map_err(failed)?;
    let (width, height) = (image.width(), image.height());
    admit(width, height, max_pixels)?;
    if image.original_icc().is_none() {
        let intent = RenderingIntent::Perceptual;
        image.request_color_encoding(if image.pixel_format().is_grayscale() {
            EnumColourEncoding::gray_srgb(intent)
        } else {
            EnumColourEncoding::srgb(intent)
        });
    }
    let format = image.pixel_format();
    let render = image.render_frame(0).map_err(failed)?;
    let mut stream = render.stream();
    let channels = stream.channels() as usize;
    if channels != format.channels() {
        return Err(
            Error::new(ErrorKind::Corrupt, "inconsistent JPEG XL channels")
                .key("error-page-damaged"),
        );
    }
    let (gray, alpha) = (format.is_grayscale(), format.has_alpha());
    let samples = if gray { Samples::Gray } else { Samples::Rgb };
    let mut pixels = canvas(width, height);
    if let Some(out) = Arc::get_mut(&mut pixels) {
        // The render already holds all the planes. Interleave straight into
        // the canvas, with at most a row of scratch space for CMYK plus alpha.
        if format.has_black() {
            let mut inks = vec![0u8; width as usize * channels];
            for (y, row) in out.chunks_exact_mut(width as usize * 4).enumerate() {
                if y.is_multiple_of(256) && options.cancel.is_cancelled() {
                    return Err(Error::cancelled());
                }
                stream.write_to_buffer(&mut inks);
                // Stored as the light each ink lets through, followed by alpha.
                for (o, p) in row
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(inks.chunks_exact(channels))
                {
                    let mix = |v: u8| (u16::from(v) * u16::from(p[3]) / 255) as u8;
                    *o = [
                        mix(p[0]),
                        mix(p[1]),
                        mix(p[2]),
                        if alpha { p[4] } else { 255 },
                    ];
                }
            }
        } else {
            let packed = out.len() / 4 * channels;
            for block in out[..packed].chunks_mut((64 << 10) * channels) {
                if options.cancel.is_cancelled() {
                    return Err(Error::cancelled());
                }
                stream.write_to_buffer(block);
            }
            let kind = match channels {
                1 => png::ColorType::Grayscale,
                2 => png::ColorType::GrayscaleAlpha,
                3 => png::ColorType::Rgb,
                _ => png::ColorType::Rgba,
            };
            widen_in_place(kind, out);
            if image.original_icc().is_some()
                && let Some(convert) = converter(&image.rendered_icc(), samples)
            {
                convert.apply(out, samples);
            }
        }
    }
    if gray && image.original_icc().is_some() {
        return Picture::inspect(width, height, pixels);
    }
    let opaque = !alpha || Picture::all_opaque(&pixels);
    Picture::new(width, height, pixels, opaque, gray)
}

/// Whether width and height trade places.
fn swaps(o: Orientation) -> bool {
    matches!(
        o,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    )
}

/// Turn and mirror the way the file asks.
fn turn(picture: Picture, orientation: Orientation) -> Result<Picture> {
    if orientation == Orientation::NoTransforms {
        return Ok(picture);
    }
    let (w, h) = (picture.width() as usize, picture.height() as usize);
    let (out_w, out_h) = if swaps(orientation) { (h, w) } else { (w, h) };
    let from = picture.quads();
    let mut pixels = canvas(out_w as u32, out_h as u32);
    if let Some(out) = Arc::get_mut(&mut pixels) {
        // For every target pixel, where it comes from: a start and two steps.
        let (w, h) = (w as isize, h as isize);
        let last = w * h - 1;
        let (start, across, down) = match orientation {
            Orientation::NoTransforms => (0, 1, w),
            Orientation::FlipHorizontal => (w - 1, -1, w),
            Orientation::Rotate180 => (last, -1, -w),
            Orientation::FlipVertical => (last - w + 1, 1, -w),
            Orientation::Rotate90FlipH => (0, w, 1),
            Orientation::Rotate90 => (last - w + 1, -w, 1),
            Orientation::Rotate270FlipH => (last, -w, -1),
            Orientation::Rotate270 => (w - 1, w, -1),
        };
        for (y, line) in (0..).zip(out.as_chunks_mut::<4>().0.chunks_mut(out_w)) {
            let mut at = start + y * down;
            for p in line {
                *p = from[at as usize];
                at += across;
            }
        }
    }
    Picture::new(
        out_w as u32,
        out_h as u32,
        pixels,
        picture.is_opaque(),
        picture.is_gray(),
    )
}
