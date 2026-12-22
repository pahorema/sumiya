//! Optional encryption of everything that is synchronised. The passphrase never leaves
//! the computer; whoever keeps the files sees their names and sizes, nothing else.
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use serde::{Deserialize, Serialize};
use sumiya_core::{Error, ErrorKind, Result, ensure, hex};

const NONCE: usize = 24;
const CHECK: &[u8] = b"sumiya";
/// More would let a hostile file eat the memory of the computer.
const MAX_MEMORY: u32 = 1 << 20;

/// What turns a passphrase into the key, kept in clear beside the files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Lock {
    salt: Vec<u8>,
    /// KiB.
    memory: u32,
    passes: u32,
    /// A known text under the key: tells a wrong passphrase from damaged files.
    check: Vec<u8>,
}
#[derive(Clone)]
pub(crate) struct Key(XChaCha20Poly1305);

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0; N];
    getrandom::fill(&mut out)
        .map_err(|e| Error::new(ErrorKind::Internal, format!("no randomness: {e}")))?;
    Ok(out)
}
pub(crate) fn random_name() -> Result<String> {
    Ok(hex(&random::<8>()?))
}
fn wrong() -> Error {
    Error::new(ErrorKind::Auth, "wrong passphrase").key("error-sync-passphrase")
}

impl Lock {
    /// 64 MiB and three passes: about a tenth of a second for us, far too slow for
    /// anyone who wants to try words from a dictionary.
    pub fn new(passphrase: &str) -> Result<(Self, Key)> {
        let mut lock = Self {
            salt: random::<16>()?.to_vec(),
            memory: 64 << 10,
            passes: 3,
            check: Vec::new(),
        };
        let key = lock.derive(passphrase)?;
        lock.check = key.seal(CHECK, "check")?;
        Ok((lock, key))
    }
    fn derive(&self, passphrase: &str) -> Result<Key> {
        ensure!(
            self.memory <= MAX_MEMORY && (1..=16).contains(&self.passes),
            Corrupt,
            "unreasonable cost of the key"
        );
        let bad = |e: argon2::Error| Error::new(ErrorKind::Corrupt, format!("key: {e}"));
        let params = Params::new(self.memory, self.passes, 1, Some(32)).map_err(bad)?;
        let mut raw = [0u8; 32];
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(passphrase.as_bytes(), &self.salt, &mut raw)
            .map_err(bad)?;
        Ok(Key(XChaCha20Poly1305::new(&raw.into())))
    }
    pub fn open(&self, passphrase: &str) -> Result<Key> {
        let key = self.derive(passphrase)?;
        match key.open(&self.check, "check") {
            Ok(text) if text == CHECK => Ok(key),
            _ => Err(wrong()),
        }
    }
}
impl Key {
    /// `name` is bound to the content: a file cannot pass for another one.
    pub fn seal(&self, plain: &[u8], name: &str) -> Result<Vec<u8>> {
        let nonce = random::<NONCE>()?;
        let payload = Payload {
            msg: plain,
            aad: name.as_bytes(),
        };
        let sealed = self
            .0
            .encrypt(&XNonce::from(nonce), payload)
            .map_err(|_| Error::new(ErrorKind::Internal, "encryption failed"))?;
        Ok([nonce.as_slice(), &sealed].concat())
    }
    pub fn open(&self, sealed: &[u8], name: &str) -> Result<Vec<u8>> {
        let damaged = || Error::new(ErrorKind::Integrity, format!("{name} cannot be decrypted"));
        let (nonce, text) = sealed.split_first_chunk::<NONCE>().ok_or_else(damaged)?;
        let payload = Payload {
            msg: text,
            aad: name.as_bytes(),
        };
        self.0
            .decrypt(&XNonce::from(*nonce), payload)
            .map_err(|_| damaged())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_passphrase_opens() {
        let (lock, key) = Lock::new("cavallo batteria graffetta").unwrap();
        let sealed = key.seal(b"segreto", "a.log").unwrap();
        assert!(!sealed.windows(7).any(|w| w == b"segreto"));
        // Another computer that knows only the lock and the words.
        let lock: Lock = serde_json::from_str(&serde_json::to_string(&lock).unwrap()).unwrap();
        let other = lock.open("cavallo batteria graffetta").unwrap();
        assert_eq!(other.open(&sealed, "a.log").unwrap(), b"segreto");
        assert_eq!(
            lock.open("cavallo").map(|_| ()).unwrap_err().message_key(),
            "error-sync-passphrase"
        );
        assert!(other.open(&sealed, "b.log").is_err());
        let mut bent = sealed.clone();
        *bent.last_mut().unwrap() ^= 1;
        assert!(other.open(&bent, "a.log").is_err() && other.open(&sealed[..10], "a.log").is_err());
        assert_ne!(key.seal(b"segreto", "a.log").unwrap(), sealed);
        let greedy = Lock {
            memory: u32::MAX,
            ..lock
        };
        assert!(greedy.open("x").is_err());
    }
}
