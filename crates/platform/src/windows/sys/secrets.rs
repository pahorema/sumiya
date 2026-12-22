use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    },
    core::Result,
};
use zeroize::{Zeroize, Zeroizing};

fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(data.len()).unwrap_or(u32::MAX),
        // Windows only reads through it.
        pbData: data.as_ptr().cast_mut(),
    }
}

pub fn protect(data: &[u8], entropy: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: both blobs describe live slices, the result is written to `out`.
    unsafe {
        CryptProtectData(
            &blob(data),
            None,
            Some(&blob(entropy)),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )?;
        Ok(take(out))
    }
}

pub fn unprotect(data: &[u8], entropy: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: both blobs describe live slices, the result is written to `out`.
    unsafe {
        CryptUnprotectData(
            &blob(data),
            None,
            Some(&blob(entropy)),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )?;
        Ok(take(out))
    }
}

/// Copy a buffer Windows allocated, wipe it, give it back.
///
/// # Safety
/// `out` comes from a successful call of one of the two functions above, once.
unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Zeroizing<Vec<u8>> {
    if out.pbData.is_null() {
        return Zeroizing::default();
    }
    // SAFETY: the buffer holds `cbData` bytes, belongs to us and was made by `LocalAlloc`.
    unsafe {
        let bytes = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let copy = Zeroizing::new(bytes.to_vec());
        bytes.zeroize();
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        copy
    }
}
