use super::sys;
use sumiya_core::{Context, ErrorKind, Result};
use zeroize::Zeroizing;

pub fn protect(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>> {
    let sealed =
        sys::secrets::protect(data, entropy).or_kind(ErrorKind::Internal, "sealing a secret")?;
    Ok(sealed.to_vec())
}
pub fn unprotect(data: &[u8], entropy: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    sys::secrets::unprotect(data, entropy).or_kind(ErrorKind::Auth, "opening a sealed secret")
}
