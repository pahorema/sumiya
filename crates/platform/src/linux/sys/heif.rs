//! `libheif`, which most distributions have, with its decoders for AVIF and HEIC. It is
//! looked for when the first such picture comes, and the application works without it.
//!
//! The numbers and the shapes are those of its C interface, the same since version 1.3.
use libloading::Library;
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    ptr::{null, null_mut},
    sync::{Mutex, PoisonError},
};
use sumiya_core::Result;

#[repr(C)]
struct Outcome {
    code: c_int,
    detail: c_int,
    message: *const c_char,
}
/// The start of `heif_color_profile_nclx`; the rest is not read.
#[repr(C)]
struct Numbers {
    version: u8,
    primaries: c_int,
    transfer: c_int,
}
const UNSUPPORTED: c_int = 4;
const NO_CODEC: c_int = 3000;
const RGB: c_int = 1;
const INTERLEAVED_RGBA: c_int = 11;
const INTERLEAVED: c_int = 10;
const HEVC: c_int = 1;
const AV1: c_int = 4;

type Raw = *mut c_void;

macro_rules! library {
    ($($name:ident: fn($($argument:ty),*) $(-> $result:ty)?;)*) => {
        struct Heif {
            $($name: unsafe extern "C" fn($($argument),*) $(-> $result)?,)*
            _library: Library,
        }
        impl Heif {
            fn load() -> Option<Self> {
                // SAFETY: a library of the system, whose start only fills its own tables.
                // Each name is one of its functions with the arguments its header gives.
                unsafe {
                    let library = Library::new("libheif.so.1").ok()?;
                    $(let $name = *library
                        .get(concat!("heif_", stringify!($name), "\0").as_bytes())
                        .ok()?;)*
                    Some(Self { $($name,)* _library: library })
                }
            }
        }
    };
}
library! {
    init: fn(Raw) -> Outcome;
    have_decoder_for_format: fn(c_int) -> c_int;
    context_alloc: fn() -> Raw;
    context_free: fn(Raw);
    context_read_from_memory_without_copy: fn(Raw, *const c_void, usize, *const c_void) -> Outcome;
    context_get_primary_image_handle: fn(Raw, *mut Raw) -> Outcome;
    image_handle_release: fn(Raw);
    image_handle_get_width: fn(Raw) -> c_int;
    image_handle_get_height: fn(Raw) -> c_int;
    image_handle_get_raw_color_profile_size: fn(Raw) -> usize;
    image_handle_get_raw_color_profile: fn(Raw, *mut c_void) -> Outcome;
    image_handle_get_nclx_color_profile: fn(Raw, *mut *mut Numbers) -> Outcome;
    nclx_color_profile_free: fn(*mut Numbers);
    decode_image: fn(Raw, *mut Raw, c_int, c_int, *const c_void) -> Outcome;
    image_get_width: fn(Raw, c_int) -> c_int;
    image_get_height: fn(Raw, c_int) -> c_int;
    image_get_plane_readonly: fn(Raw, c_int, *mut c_int) -> *const u8;
    image_release: fn(Raw);
}

/// The library, kept once it was found: it may be installed while we run.
fn heif() -> Option<&'static Heif> {
    static FOUND: Mutex<Option<&'static Heif>> = Mutex::new(None);
    let mut found = FOUND.lock().unwrap_or_else(PoisonError::into_inner);
    if found.is_none() {
        let heif = Heif::load()?;
        // SAFETY: no parameters, as the header allows. It finds the decoders that are
        // libraries of their own; without them it has those it was built with.
        unsafe { (heif.init)(null_mut()) };
        *found = Some(Box::leak(Box::new(heif)));
    }
    *found
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// The library or the decoder for this format is not installed.
    Missing,
    Damaged(String),
    /// Refused by whoever asked, because of its size.
    Refused,
}
impl Heif {
    fn check(&self, outcome: &Outcome) -> std::result::Result<(), Failure> {
        match outcome.code {
            0 => Ok(()),
            UNSUPPORTED if outcome.detail == NO_CODEC => Err(Failure::Missing),
            _ if outcome.message.is_null() => Err(Failure::Damaged(String::new())),
            _ => {
                // SAFETY: a text that ends in zero and belongs to the library or to the
                // context, both alive here.
                let text = unsafe { CStr::from_ptr(outcome.message) };
                Err(Failure::Damaged(text.to_string_lossy().into_owned()))
            }
        }
    }
}

/// Gives back what the library made.
struct Owned(Raw, unsafe extern "C" fn(Raw));
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: made by the library, given back once with the function that pairs
            // with it.
            unsafe { (self.1)(self.0) };
        }
    }
}

/// A decoded picture, turned the way its container asks.
pub struct Still {
    pub width: u32,
    pub height: u32,
    /// Red, green, blue, straight alpha.
    pub pixels: Vec<u8>,
    /// An ICC profile.
    pub profile: Option<Vec<u8>>,
    /// Without one, the numbers of ITU-T H.273 for the colours and the curve.
    pub colours: Option<(u16, u16)>,
}

/// Which formats can be read right now: HEIC, AVIF.
pub fn formats() -> [bool; 2] {
    [HEVC, AV1].map(|format| {
        // SAFETY: a question with a number.
        heif().is_some_and(|heif| unsafe { (heif.have_decoder_for_format)(format) } != 0)
    })
}

/// `accept` sees the size before anything is unpacked.
pub fn decode(
    bytes: &[u8],
    accept: impl FnOnce(u32, u32) -> Result<()>,
) -> std::result::Result<Still, Failure> {
    let heif = heif().ok_or(Failure::Missing)?;
    let damaged = |what: &str| Failure::Damaged(what.to_owned());
    // SAFETY: every object is made by the library, checked, used only with it and given
    // back by its `Owned` after the last use, in the reverse order. `bytes` outlives the
    // context that reads them. Places for results are live locals.
    unsafe {
        let context = Owned((heif.context_alloc)(), heif.context_free);
        if context.0.is_null() {
            return Err(damaged("no memory"));
        }
        heif.check(&(heif.context_read_from_memory_without_copy)(
            context.0,
            bytes.as_ptr().cast(),
            bytes.len(),
            null(),
        ))?;
        let mut handle = Owned(null_mut(), heif.image_handle_release);
        heif.check(&(heif.context_get_primary_image_handle)(
            context.0,
            &mut handle.0,
        ))?;
        let size = |w: c_int, h: c_int| {
            let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
            (w > 0 && h > 0).then_some((w, h))
        };
        let (width, height) = size(
            (heif.image_handle_get_width)(handle.0),
            (heif.image_handle_get_height)(handle.0),
        )
        .ok_or_else(|| damaged("no size"))?;
        accept(width, height).map_err(|_| Failure::Refused)?;

        let mut image = Owned(null_mut(), heif.image_release);
        heif.check(&(heif.decode_image)(
            handle.0,
            &mut image.0,
            RGB,
            INTERLEAVED_RGBA,
            null(),
        ))?;
        // What came out counts, not what the container promised.
        let (width, height) = size(
            (heif.image_get_width)(image.0, INTERLEAVED),
            (heif.image_get_height)(image.0, INTERLEAVED),
        )
        .ok_or_else(|| damaged("no size"))?;
        let mut stride = 0;
        let plane = (heif.image_get_plane_readonly)(image.0, INTERLEAVED, &mut stride);
        let line = width as usize * 4;
        let stride = usize::try_from(stride).unwrap_or(0);
        if plane.is_null() || stride < line {
            return Err(damaged("no pixels"));
        }
        let mut pixels = Vec::with_capacity(line * height as usize);
        for y in 0..height as usize {
            // The plane has `height` lines of `stride` bytes, of which `line` are pixels.
            let row = std::slice::from_raw_parts(plane.add(y * stride), line);
            pixels.extend_from_slice(row);
        }
        Ok(Still {
            width,
            height,
            pixels,
            profile: profile(heif, handle.0),
            colours: colours(heif, handle.0),
        })
    }
}

/// # Safety
/// `handle` is an image handle of `heif` that is still alive. The same below.
unsafe fn profile(heif: &Heif, handle: Raw) -> Option<Vec<u8>> {
    const LARGEST: usize = 4 << 20;
    // SAFETY: the buffer has exactly the size the library asked for.
    unsafe {
        let size = (heif.image_handle_get_raw_color_profile_size)(handle);
        if size == 0 || size > LARGEST {
            return None;
        }
        let mut icc = vec![0u8; size];
        let done = (heif.image_handle_get_raw_color_profile)(handle, icc.as_mut_ptr().cast());
        (done.code == 0).then_some(icc)
    }
}
unsafe fn colours(heif: &Heif, handle: Raw) -> Option<(u16, u16)> {
    let mut numbers = null_mut();
    // SAFETY: on success the pointer is a structure at least as long as ours, given back
    // after reading.
    unsafe {
        let done = (heif.image_handle_get_nclx_color_profile)(handle, &mut numbers);
        if done.code != 0 || numbers.is_null() {
            return None;
        }
        let found = ((*numbers).primaries, (*numbers).transfer);
        (heif.nclx_color_profile_free)(numbers);
        Some((found.0.try_into().ok()?, found.1.try_into().ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nonsense_is_refused() {
        let expected = if heif().is_some() {
            Failure::Damaged(String::new())
        } else {
            Failure::Missing
        };
        for bytes in [&b""[..], b"\0\0\0\x18ftypheic\0\0\0\0mif1heic", &[7; 4000]] {
            let failure = decode(bytes, |_, _| Ok(())).err().unwrap();
            assert_eq!(
                std::mem::discriminant(&failure),
                std::mem::discriminant(&expected),
                "{failure:?}"
            );
        }
        println!("HEIC, AVIF: {:?}", formats());
    }
}
