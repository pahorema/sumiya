//! Tokens and passwords, sealed by Windows for the current user.
//!
//! What `seal` returns can be stored anywhere: it opens only for the same user on the
//! same computer, and only for the same purpose.
use crate::sys;
use std::fmt;
use sumiya_core::{Context, ErrorKind, Result, SecretStore};
use zeroize::Zeroizing;

/// Bytes wiped from memory when they are no longer needed, and never printed.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(Zeroizing<Vec<u8>>);
impl Secret {
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self(Zeroizing::new(bytes.into()))
    }
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
    /// `None` when the bytes are not UTF-8.
    pub fn text(&self) -> Option<&str> {
        std::str::from_utf8(&self.0).ok()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(…)")
    }
}
impl From<String> for Secret {
    fn from(text: String) -> Self {
        Self::new(text.into_bytes())
    }
}

/// Mixed into the key, so that another program of the same user cannot open our data by
/// simply handing it to Windows.
fn entropy(purpose: &str) -> Vec<u8> {
    format!("Sumiya/1/{purpose}").into_bytes()
}

/// `purpose` names what the secret is for, such as `anilist`.
pub fn seal(plain: &[u8], purpose: &str) -> Result<Vec<u8>> {
    let sealed = sys::secrets::protect(plain, &entropy(purpose))
        .or_kind(ErrorKind::Internal, "sealing a secret")?;
    Ok(sealed.to_vec())
}

/// Fails with [`ErrorKind::Auth`] when the data is damaged, was sealed for another purpose,
/// by another user or on another computer: the reader has to sign in again.
pub fn open(sealed: &[u8], purpose: &str) -> Result<Secret> {
    sys::secrets::unprotect(sealed, &entropy(purpose))
        .map(Secret)
        .or_kind(ErrorKind::Auth, "opening a sealed secret")
}

/// Seals what `sumiya_database::Secrets` writes in the profile.
#[derive(Clone, Copy, Debug, Default)]
pub struct Vault;
impl Vault {
    const PURPOSE: &str = "profile";
}
impl SecretStore for Vault {
    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>> {
        seal(plain, Self::PURPOSE)
    }
    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>> {
        open(sealed, Self::PURPOSE).map(|secret| secret.bytes().to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sealed_for_one_purpose_only() {
        let token = Secret::from("paróla segreta".to_owned());
        let sealed = seal(token.bytes(), "anilist").unwrap();
        assert!(!sealed.windows(7).any(|w| w == b"segreta"));
        assert_eq!(open(&sealed, "anilist").unwrap(), token);
        assert_eq!(open(&sealed, "anilist").unwrap().text(), token.text());
        assert_eq!(open(&sealed, "mal").unwrap_err().kind(), ErrorKind::Auth);
        let mut damaged = sealed.clone();
        *damaged.last_mut().unwrap() ^= 1;
        assert_eq!(
            open(&damaged, "anilist").unwrap_err().kind(),
            ErrorKind::Auth
        );
        assert!(open(&[], "anilist").is_err());
        let empty = seal(b"", "x").unwrap();
        assert!(open(&empty, "x").unwrap().is_empty());
        assert_eq!(format!("{token:?}"), "Secret(…)");
        let kept = Vault.seal(token.bytes()).unwrap();
        assert_eq!(Vault.open(&kept).unwrap(), token.bytes());
        assert_eq!(Vault.open(&sealed).unwrap_err().kind(), ErrorKind::Auth);
    }
}
