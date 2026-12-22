//! What Windows calls. All of the `unsafe` of this crate, and no work.
#![allow(unsafe_code)]

use crate::cover::{Feed, PATIENCE, cover};
use std::{
    cell::RefCell,
    ffi::c_void,
    io,
    panic::{AssertUnwindSafe, catch_unwind},
};
use sumiya_core::Picture;
use windows::{
    Win32::{
        Foundation::{
            CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, E_POINTER,
            E_UNEXPECTED, ERROR_ALREADY_INITIALIZED, S_FALSE,
        },
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, HBITMAP,
        },
        System::Com::{
            IClassFactory, IClassFactory_Impl, IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
        },
        UI::Shell::{
            IThumbnailProvider, IThumbnailProvider_Impl,
            PropertiesSystem::{IInitializeWithStream, IInitializeWithStream_Impl},
            WTS_ALPHATYPE, WTSAT_ARGB, WTSAT_RGB,
        },
    },
    core::{BOOL, Error, GUID, HRESULT, IUnknown, Interface, Ref, Result, implement},
};

/// The same as `sumiya_platform::THUMBNAIL_CLASS`.
const CLASS: GUID = GUID::from_u128(0x6c1e0b1f_7f0b_4b8b_9c55_5b0e6d7a5a31);

/// One file for which Explorer wants a picture.
#[derive(Default)]
#[implement(IInitializeWithStream, IThumbnailProvider)]
pub struct ComicThumbnail {
    stream: RefCell<Option<IStream>>,
}

impl IInitializeWithStream_Impl for ComicThumbnail_Impl {
    fn Initialize(&self, stream: Ref<IStream>, _mode: u32) -> Result<()> {
        let mut mine = self
            .stream
            .try_borrow_mut()
            .map_err(|_| Error::from(E_UNEXPECTED))?;
        if mine.is_some() {
            return Err(ERROR_ALREADY_INITIALIZED.to_hresult().into());
        }
        *mine = Some(stream.ok()?.clone());
        Ok(())
    }
}

impl IThumbnailProvider_Impl for ComicThumbnail_Impl {
    fn GetThumbnail(
        &self,
        side: u32,
        bitmap: *mut HBITMAP,
        alpha: *mut WTS_ALPHATYPE,
    ) -> Result<()> {
        if bitmap.is_null() || alpha.is_null() {
            return Err(E_POINTER.into());
        }
        let stream = self
            .stream
            .try_borrow()
            .ok()
            .and_then(|s| s.clone())
            .ok_or_else(|| Error::from(E_UNEXPECTED))?;
        // A panic must not cross into Windows.
        let made = catch_unwind(AssertUnwindSafe(|| {
            let mut stat = STATSTG::default();
            // SAFETY: `stat` is live, and without the name nothing has to be freed.
            unsafe { stream.Stat(&mut stat, STATFLAG_NONAME) }?;
            let picture = cover(&mut Stream(stream), stat.cbSize, side, PATIENCE)
                .map_err(|e| Error::new(E_FAIL, e.to_string()))?;
            to_bitmap(&picture)
        }))
        .unwrap_or_else(|_| Err(E_UNEXPECTED.into()))?;
        // SAFETY: both pointers were checked; Windows owns the bitmap from here.
        unsafe {
            *bitmap = made.0;
            *alpha = made.1;
        }
        Ok(())
    }
}

struct Stream(IStream);
impl Feed for Stream {
    fn read_at(&mut self, at: u64, buffer: &mut [u8]) -> io::Result<usize> {
        let at = i64::try_from(at).map_err(io::Error::other)?;
        let mut done = 0;
        // SAFETY: the length given is never more than what is left of the buffer.
        unsafe {
            self.0
                .Seek(at, STREAM_SEEK_SET, None)
                .map_err(io::Error::other)?;
            while done < buffer.len() {
                let rest = &mut buffer[done..];
                let want = u32::try_from(rest.len()).unwrap_or(u32::MAX);
                let mut got = 0;
                self.0
                    .Read(rest.as_mut_ptr().cast(), want, Some(&mut got))
                    .ok()
                    .map_err(io::Error::other)?;
                if got == 0 {
                    break;
                }
                done += (got as usize).min(rest.len());
            }
        }
        Ok(done)
    }
}

/// Windows wants blue first, rows top first, and colours already multiplied by alpha.
fn to_bitmap(picture: &Picture) -> Result<(HBITMAP, WTS_ALPHATYPE)> {
    let (width, height) = picture.size();
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: i32::try_from(width).map_err(|_| Error::from(E_INVALIDARG))?,
            biHeight: -i32::try_from(height).map_err(|_| Error::from(E_INVALIDARG))?,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: `info` describes the bitmap and `bits` receives its memory: four bytes for
    // each pixel, without gaps, which live as long as the bitmap.
    let bitmap = unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }?;
    if bits.is_null() {
        return Err(E_FAIL.into());
    }
    // SAFETY: as above, and nobody else knows the bitmap yet.
    let target =
        unsafe { std::slice::from_raw_parts_mut(bits.cast::<u8>(), picture.pixels().len()) };
    let (from, _) = picture.pixels().as_chunks::<4>();
    let (to, _) = target.as_chunks_mut::<4>();
    for (to, &[r, g, b, a]) in to.iter_mut().zip(from) {
        let by_alpha = |c: u8| (u16::from(c) * u16::from(a) / 255) as u8;
        *to = [by_alpha(b), by_alpha(g), by_alpha(r), a];
    }
    let kind = if picture.is_opaque() {
        WTSAT_RGB
    } else {
        WTSAT_ARGB
    };
    Ok((bitmap, kind))
}

#[implement(IClassFactory)]
struct Factory;
impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        id: *const GUID,
        object: *mut *mut c_void,
    ) -> Result<()> {
        if id.is_null() || object.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: checked above; a failed query leaves nothing behind.
        unsafe {
            *object = std::ptr::null_mut();
            if outer.is_some() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let made: IUnknown = ComicThumbnail::default().into();
            made.query(id, object).ok()
        }
    }
    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

/// Windows asks for the factory of a class.
///
/// # Safety
/// As COM promises: two identifiers and a place for the result.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    class: *const GUID,
    id: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    if class.is_null() || id.is_null() || object.is_null() {
        return E_POINTER;
    }
    // SAFETY: checked above.
    unsafe {
        *object = std::ptr::null_mut();
        if *class != CLASS {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IUnknown = Factory.into();
        factory.query(id, object)
    }
}

/// Never while the process lives: threads of the decoders may still be finishing, and the
/// process that Windows keeps for thumbnails ends by itself.
#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}
