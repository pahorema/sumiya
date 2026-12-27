//! A key that never leaves the keystore of the device, often a chip of its own.
use super::sys::java::{self, Arg};
use sumiya_core::{Context, ErrorKind, Result, ensure};
use zeroize::Zeroizing;

pub fn protect(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>> {
    java::bytes("seal", &[Arg::Bytes(data), Arg::Bytes(entropy)])
        .or_kind(ErrorKind::Internal, "sealing a secret")
}
pub fn unprotect(data: &[u8], entropy: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(!data.is_empty(), Auth, "nothing was sealed");
    java::bytes("unseal", &[Arg::Bytes(data), Arg::Bytes(entropy)])
        .map(Zeroizing::new)
        .or_kind(ErrorKind::Auth, "opening a sealed secret")
}
