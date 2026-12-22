//! Documents signed with Ed25519. The signature lies beside the document, in a file
//! with `.sig` at the end of its name, as Base64 text.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use std::{fmt, str::FromStr};
use sumiya_core::{Context, Error, ErrorKind, Result};

/// Decides who may publish parts and updates.
#[derive(Clone, PartialEq, Eq)]
pub struct PublicKey(VerifyingKey);

impl PublicKey {
    /// The key set by the release process at build time, if this is a release.
    pub fn built_in() -> Option<Self> {
        let text = option_env!("SUMIYA_PUBLIC_KEY")?;
        match text.parse() {
            Ok(key) => Some(key),
            Err(e) => {
                tracing::error!("the built-in public key is invalid: {e}");
                None
            }
        }
    }
    pub fn verify(&self, document: &[u8], signature: &str) -> Result<()> {
        let refused = || {
            Error::new(ErrorKind::Integrity, "the signature is not valid").key("error-signature")
        };
        let raw = STANDARD.decode(signature.trim()).map_err(|_| refused())?;
        let signature = Signature::from_slice(&raw).map_err(|_| refused())?;
        // Strict: refuses keys and signatures with more than one valid form.
        self.0
            .verify_strict(document, &signature)
            .map_err(|_| refused())
    }
}
impl FromStr for PublicKey {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        let raw = bytes(s)?;
        VerifyingKey::from_bytes(&raw)
            .map(Self)
            .or_kind(ErrorKind::Invalid, "public key")
    }
}
impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&STANDARD.encode(self.0.as_bytes()))
    }
}
impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({self})")
    }
}

/// Belongs to whoever makes releases. Never part of the application.
pub struct SecretKey(SigningKey);

impl SecretKey {
    pub fn generate() -> Result<Self> {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed)
            .map_err(|e| Error::new(ErrorKind::Internal, format!("random numbers: {e}")))?;
        Ok(Self(SigningKey::from_bytes(&seed)))
    }
    pub fn public(&self) -> PublicKey {
        PublicKey(self.0.verifying_key())
    }
    /// For the file only the release process reads.
    pub fn to_text(&self) -> String {
        STANDARD.encode(self.0.to_bytes())
    }
    pub fn sign(&self, document: &[u8]) -> String {
        STANDARD.encode(self.0.sign(document).to_bytes())
    }
}
impl FromStr for SecretKey {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(Self(SigningKey::from_bytes(&bytes(s)?)))
    }
}
// Printing it by accident must not reveal it.
impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey(…)")
    }
}
fn bytes(text: &str) -> Result<[u8; 32]> {
    STANDARD
        .decode(text.trim())
        .ok()
        .and_then(|raw| raw.try_into().ok())
        .or_kind(ErrorKind::Invalid, "a key has 32 bytes in Base64")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_right_key_and_the_same_bytes() {
        let key = SecretKey::generate().unwrap();
        let signature = key.sign(b"version 0.4");
        let public: PublicKey = key.public().to_string().parse().unwrap();
        public.verify(b"version 0.4", &signature).unwrap();
        for (document, signature) in [
            (&b"version 0.5"[..], signature.as_str()),
            (b"version 0.4", ""),
            (b"version 0.4", "AAAA"),
        ] {
            let e = public.verify(document, signature).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Integrity);
        }
        let other = SecretKey::generate().unwrap();
        assert!(other.public().verify(b"version 0.4", &signature).is_err());
        let again: SecretKey = key.to_text().parse().unwrap();
        assert_eq!(again.sign(b"x"), key.sign(b"x"));
        assert!(!format!("{key:?}").contains(&key.to_text()));
        assert!("short".parse::<PublicKey>().is_err());
    }
}
