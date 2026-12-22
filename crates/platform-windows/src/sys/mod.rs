//! The calls into Windows the compiler cannot check, and nothing else. Every function
//! here is safe to call with any argument; the rest of the crate has no `unsafe`.
#![allow(unsafe_code)]

pub mod machine;
pub mod pad;
pub mod power;
pub mod process;
pub mod secrets;
pub mod shell;
pub mod taskbar;

use sumiya_core::{Error, ErrorKind};
use windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};

/// Attach a note to an error of Windows.
pub(crate) trait Win<T> {
    fn note(self, note: &'static str) -> sumiya_core::Result<T>;
}
impl<T> Win<T> for windows::core::Result<T> {
    fn note(self, note: &'static str) -> sumiya_core::Result<T> {
        self.map_err(|e| {
            let code = e.code();
            let kind = if code == E_ACCESSDENIED {
                ErrorKind::Permission
            } else if code == ERROR_FILE_NOT_FOUND.to_hresult()
                || code == ERROR_PATH_NOT_FOUND.to_hresult()
            {
                ErrorKind::NotFound
            } else {
                ErrorKind::Internal
            };
            Error::from_cause(kind, e).context(note)
        })
    }
}

/// Text from a fixed buffer, up to its first zero.
fn text(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}
fn size<T>() -> u32 {
    size_of::<T>() as u32
}
