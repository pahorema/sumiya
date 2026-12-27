//! One random key for each user, and everything sealed with it.
//!
//! The key is in the keyring of the desktop (GNOME Keyring, KWallet, KeePassXC), which the
//! password of the user opens. Without a keyring it is in a file only the user can read:
//! that keeps secrets out of backups and copies of a profile, and no more. The first byte
//! of what is sealed says which of the two it was, so that both can be opened later.
use super::{
    bus::{self, Bus},
    desktop, machine,
};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use rune_dbus::{Connection, MatchRule, ObjectPath, Signature, Value};
use rustix::rand::GetRandomFlags;
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};
use sumiya_core::{Context, Error, ErrorKind, Result, bail, ensure};
use zeroize::Zeroizing;

type Key = Zeroizing<[u8; 32]>;
const NONCE: usize = 24;
const IN_KEYRING: u8 = 1;
const IN_FILE: u8 = 2;
/// Someone who closed the question of the keyring is not asked again at once.
const REFUSED: Duration = Duration::from_secs(600);

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    let mut done = 0;
    while done < N {
        done += rustix::rand::getrandom(&mut bytes[done..], GetRandomFlags::empty())
            .map_err(std::io::Error::from)?;
    }
    Ok(bytes)
}

/// Somewhere a key can be kept.
trait Keyring: Send + Sync {
    /// The key, if there is one. With `make`, a new one instead of nothing.
    fn key(&self, make: bool) -> Result<Option<Key>>;
}

#[derive(Default)]
struct Known {
    keyring: Option<Key>,
    file: Option<Key>,
    refused: Option<Instant>,
}
struct Keeper<K> {
    keyring: K,
    file: PathBuf,
    known: Mutex<Known>,
}
impl<K: Keyring> Keeper<K> {
    fn new(keyring: K, file: PathBuf) -> Self {
        Self {
            keyring,
            file,
            known: Mutex::default(),
        }
    }
    fn in_keyring(&self, make: bool) -> Result<Option<Key>> {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if known.keyring.is_none() {
            ensure!(
                known.refused.is_none_or(|at| at.elapsed() > REFUSED),
                Permission,
                "the keyring stays closed"
            );
            known.keyring = self.keyring.key(make).inspect_err(|e| {
                if e.kind() == ErrorKind::Permission {
                    known.refused = Some(Instant::now());
                }
            })?;
        }
        Ok(known.keyring.clone())
    }
    fn in_file(&self, make: bool) -> Result<Option<Key>> {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if known.file.is_none() {
            known.file = key_file(&self.file, make)?;
        }
        Ok(known.file.clone())
    }

    fn protect(&self, data: &[u8], entropy: &[u8]) -> Result<Vec<u8>> {
        let (place, key) = match self.in_keyring(true) {
            Ok(Some(key)) => (IN_KEYRING, key),
            other => {
                if let Err(e) = other {
                    tracing::info!("no keyring, a file instead: {e:#}");
                }
                let key = self.in_file(true)?;
                (IN_FILE, key.or_kind(ErrorKind::Storage, "no key")?)
            }
        };
        let nonce = random::<NONCE>()?;
        let sealed = cipher(&key)
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: data,
                    aad: entropy,
                },
            )
            .map_err(|_| Error::new(ErrorKind::Internal, "sealing a secret"))?;
        let mut out = Vec::with_capacity(1 + NONCE + sealed.len());
        out.push(place);
        out.extend(nonce);
        out.extend(sealed);
        Ok(out)
    }
    fn unprotect(&self, data: &[u8], entropy: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let wrong = || Error::new(ErrorKind::Auth, "opening a sealed secret");
        let (place, rest) = data.split_first().ok_or_else(wrong)?;
        let (nonce, sealed) = rest.split_first_chunk::<NONCE>().ok_or_else(wrong)?;
        let key = match *place {
            // The secret is fine, and opens again once the keyring does.
            IN_KEYRING => self
                .in_keyring(false)
                .map_err(|e| e.with_kind(ErrorKind::Busy).key("error-keyring"))?,
            IN_FILE => self.in_file(false)?,
            _ => return Err(wrong()),
        };
        cipher(&key.ok_or_else(wrong)?)
            .decrypt(
                &XNonce::from(*nonce),
                Payload {
                    msg: sealed,
                    aad: entropy,
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| wrong())
    }
}
fn cipher(key: &Key) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new((&**key).into())
}

/// The key in a file only its owner can read.
fn key_file(path: &Path, make: bool) -> Result<Option<Key>> {
    let read = || -> Result<Option<Key>> {
        let bytes = match fs::read(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            other => Zeroizing::new(other?),
        };
        let mode = fs::metadata(path)?.mode();
        if mode & 0o077 != 0 {
            tracing::warn!("others could read the key of the secrets");
            let own = <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o600);
            fs::set_permissions(path, own)?;
        }
        let key: [u8; 32] = bytes.as_slice().try_into().or_kind(
            ErrorKind::Corrupt,
            "the key of the secrets has the wrong length",
        )?;
        Ok(Some(Zeroizing::new(key)))
    };
    if let Some(key) = read()? {
        return Ok(Some(key));
    }
    if !make {
        return Ok(None);
    }
    let _turn = turn(path)?;
    // Another window may have been first.
    if let Some(key) = read()? {
        return Ok(Some(key));
    }
    let key = Zeroizing::new(random::<32>()?);
    desktop::write(path, &*key, 0o600)?;
    Ok(Some(key))
}
/// Held while a key is made: two programs must not make one each.
fn turn(path: &Path) -> Result<File> {
    let path = path.with_extension("lock");
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(path)?;
    file.lock()?;
    Ok(file)
}

// ── The keyring of the desktop ──

const SERVICE: &str = "org.freedesktop.secrets";
const PLACE: &str = "/org/freedesktop/secrets";
/// Unlocking takes as long as someone needs to type a password.
const ANSWER: Duration = Duration::from_secs(120);
const ASK: Duration = Duration::from_secs(20);

struct Desktop {
    /// Beside the file with the other key.
    lock: PathBuf,
    /// Tells our item from those of others.
    schema: &'static str,
}
/// A session, no parameters, the secret, its type.
type Sealed = (ObjectPath, Vec<u8>, Vec<u8>, String);

struct Talk {
    bus: Connection,
    session: ObjectPath,
}
fn failed(e: rune_dbus::Error) -> Error {
    bus::failed(e, "the keyring of the desktop")
}
impl Talk {
    fn start() -> Result<Self> {
        let bus = Bus::Session.alone()?;
        let (_, session): (Value, ObjectPath) = bus
            .call(
                Some(SERVICE),
                PLACE,
                Some("org.freedesktop.Secret.Service"),
                "OpenSession",
                &("plain", Value::from("")),
                ASK,
            )
            .map_err(failed)?;
        Ok(Self { bus, session })
    }
    /// Wait for the user to answer a question of the keyring. `/` is no question.
    fn answered(&self, prompt: &ObjectPath) -> Result<()> {
        if prompt.as_str() == "/" {
            return Ok(());
        }
        let rule = MatchRule::signal()
            .sender(SERVICE)
            .path(prompt.as_str())
            .interface("org.freedesktop.Secret.Prompt")
            .member("Completed");
        let signal = self.bus.subscribe(rule, ASK).map_err(failed)?;
        self.bus
            .call::<_, ()>(
                Some(SERVICE),
                prompt.as_str(),
                Some("org.freedesktop.Secret.Prompt"),
                "Prompt",
                &("",),
                ASK,
            )
            .map_err(failed)?;
        let answer = self.bus.wait_signal(signal, Some(ANSWER), None);
        self.bus.unsubscribe(signal);
        let (dismissed, _): (bool, Value) = answer
            .and_then(|answer| answer.decode_body())
            .or_kind(ErrorKind::Permission, "nobody unlocked the keyring")?;
        ensure!(!dismissed, Permission, "the keyring was not unlocked");
        Ok(())
    }
    /// Where passwords go, unlocked. `None` if there is only the place of this session.
    fn collection(&self) -> Result<Option<ObjectPath>> {
        let service = Some("org.freedesktop.Secret.Service");
        let mut found: ObjectPath = self
            .bus
            .call(
                Some(SERVICE),
                PLACE,
                service,
                "ReadAlias",
                &("default",),
                ASK,
            )
            .map_err(failed)?;
        if found.as_str() == "/" {
            let all: Value = self
                .bus
                .get_property(
                    SERVICE,
                    PLACE,
                    "org.freedesktop.Secret.Service",
                    "Collections",
                    ASK,
                )
                .map_err(failed)?;
            let list = all.as_array().map_or(&[][..], |(_, list)| list);
            ensure!(!list.is_empty(), NotFound, "the keyring is empty");
            let mut places = list.iter().filter_map(Value::as_object_path);
            let Some(first) = places.find(|place| lasts(place.as_str())) else {
                return Ok(None);
            };
            found = first.clone();
        }
        let (_, prompt): (Vec<ObjectPath>, ObjectPath) = self
            .bus
            .call(
                Some(SERVICE),
                PLACE,
                service,
                "Unlock",
                &(vec![found.clone()],),
                ASK,
            )
            .map_err(failed)?;
        self.answered(&prompt)?;
        Ok(Some(found))
    }
}
/// The collection of the session is in memory, and forgotten when the user logs out.
fn lasts(collection: &str) -> bool {
    collection != "/org/freedesktop/secrets/collection/session"
}
impl Desktop {
    fn find(&self, talk: &Talk, collection: &ObjectPath) -> Result<Option<Key>> {
        let marks = HashMap::from([("xdg:schema", self.schema)]);
        let items: Vec<ObjectPath> = talk
            .bus
            .call(
                Some(SERVICE),
                collection.as_str(),
                Some("org.freedesktop.Secret.Collection"),
                "SearchItems",
                &(marks,),
                ASK,
            )
            .map_err(failed)?;
        let Some(item) = items.first() else {
            return Ok(None);
        };
        let (_, _, secret, _): Sealed = talk
            .bus
            .call_with_options::<_, (Sealed,)>(
                Some(SERVICE),
                item.as_str(),
                Some("org.freedesktop.Secret.Item"),
                "GetSecret",
                &(&talk.session,),
                ASK,
                None,
                true,
            )
            .map_err(failed)?
            .0;
        let secret = Zeroizing::new(secret);
        match secret.as_slice().try_into() {
            Ok(key) => Ok(Some(Zeroizing::new(key))),
            Err(_) => bail!(Corrupt, "the key in the keyring has the wrong length"),
        }
    }
    fn make(&self, talk: &Talk, collection: &ObjectPath) -> Result<Key> {
        let key = Zeroizing::new(random::<32>()?);
        let text = || Signature::try_from("s");
        let marks = Value::Dict(
            text().map_err(failed)?,
            text().map_err(failed)?,
            vec![(Value::from("xdg:schema"), Value::from(self.schema))],
        );
        let properties = HashMap::from([
            ("org.freedesktop.Secret.Item.Label", Value::from("Sumiya")),
            ("org.freedesktop.Secret.Item.Attributes", marks),
        ]);
        let nothing: &[u8] = &[];
        let secret = (&talk.session, nothing, &key[..], "application/octet-stream");
        let (_, prompt): (ObjectPath, ObjectPath) = talk
            .bus
            .call_with_options(
                Some(SERVICE),
                collection.as_str(),
                Some("org.freedesktop.Secret.Collection"),
                "CreateItem",
                &(properties, &secret, true),
                ASK,
                None,
                true,
            )
            .map_err(failed)?;
        talk.answered(&prompt)?;
        Ok(key)
    }
}
impl Keyring for Desktop {
    fn key(&self, make: bool) -> Result<Option<Key>> {
        let talk = Talk::start()?;
        let Some(collection) = talk.collection()? else {
            ensure!(!make, NotFound, "the keyring forgets at logout");
            return Ok(None);
        };
        if let Some(key) = self.find(&talk, &collection)? {
            return Ok(Some(key));
        }
        if !make {
            return Ok(None);
        }
        let _turn = turn(&self.lock)?;
        if let Some(key) = self.find(&talk, &collection)? {
            return Ok(Some(key));
        }
        self.make(&talk, &collection)?;
        // What counts is what can be read back.
        self.find(&talk, &collection)
    }
}

#[cfg(not(test))]
fn keeper() -> &'static Keeper<Desktop> {
    static KEEPER: OnceLock<Keeper<Desktop>> = OnceLock::new();
    KEEPER.get_or_init(|| {
        let folder = desktop::data().join(crate::APP_ID);
        Keeper::new(
            Desktop {
                lock: folder.join("keyring"),
                schema: crate::APP_ID,
            },
            folder.join("secret.key"),
        )
    })
}
/// A profile taken to another computer does not take its secrets along.
fn here(entropy: &[u8]) -> Vec<u8> {
    let mut all = entropy.to_vec();
    all.push(0);
    all.extend(machine::installation().unwrap_or_default().into_bytes());
    all
}
#[cfg(not(test))]
pub fn protect(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>> {
    keeper().protect(data, &here(entropy))
}
#[cfg(not(test))]
pub fn unprotect(data: &[u8], entropy: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    keeper().unprotect(data, &here(entropy))
}

// Tests leave the keyring of whoever runs them alone.
#[cfg(test)]
pub use tests::{protect, unprotect};
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU8, Ordering};

    /// Nothing, an empty one, one with a key, one the user keeps closed.
    #[derive(Default)]
    struct Fake(AtomicU8);
    impl Keyring for Fake {
        fn key(&self, make: bool) -> Result<Option<Key>> {
            match self.0.load(Ordering::Relaxed) {
                0 => bail!(NotFound, "no keyring"),
                1 if !make => Ok(None),
                1 | 2 => {
                    self.0.store(2, Ordering::Relaxed);
                    Ok(Some(Zeroizing::new([7; 32])))
                }
                _ => bail!(Permission, "closed"),
            }
        }
    }
    fn fake() -> &'static Keeper<Fake> {
        static FAKE: OnceLock<Keeper<Fake>> = OnceLock::new();
        FAKE.get_or_init(|| Keeper::new(Fake(AtomicU8::new(1)), "/nonexistent/key".into()))
    }
    pub fn protect(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>> {
        fake().protect(data, &here(entropy))
    }
    pub fn unprotect(data: &[u8], entropy: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        fake().unprotect(data, &here(entropy))
    }

    #[test]
    fn without_a_keyring_and_with_one_later() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("share/secret.key");
        let open = |state| Keeper::new(Fake(AtomicU8::new(state)), file.clone());
        let early = open(0).protect(b"token", b"a").unwrap();
        assert_eq!(early[0], IN_FILE);
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
        // The desktop got a keyring: the old secret still opens, new ones go there.
        let later = open(1);
        assert_eq!(*later.unprotect(&early, b"a").unwrap(), b"token");
        assert!(later.unprotect(&early, b"b").is_err());
        let sealed = later.protect(b"token", b"a").unwrap();
        assert_eq!(sealed[0], IN_KEYRING);
        assert_eq!(*open(2).unprotect(&sealed, b"a").unwrap(), b"token");
        // The keyring is new and has no key: the reader has to sign in again.
        let e = open(1).unprotect(&sealed, b"a").unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Auth);
        // It is closed or gone: nothing is lost.
        for state in [0, 3] {
            let e = open(state).unprotect(&sealed, b"a").unwrap_err();
            assert_eq!(
                (e.kind(), e.message_key()),
                (ErrorKind::Busy, "error-keyring")
            );
        }
        assert_eq!(open(3).protect(b"x", b"a").unwrap()[0], IN_FILE);
    }
    #[test]
    fn a_keyring_that_forgets_is_not_used() {
        assert!(lasts("/org/freedesktop/secrets/collection/login"));
        assert!(lasts("/org/freedesktop/secrets/collection/kdewallet"));
        assert!(!lasts("/org/freedesktop/secrets/collection/session"));
    }
    #[test]
    fn a_key_others_can_read_is_closed_and_a_short_one_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("secret.key");
        assert!(key_file(&file, false).unwrap().is_none());
        let key = key_file(&file, true).unwrap().unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(*key_file(&file, true).unwrap().unwrap(), *key);
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
        fs::write(&file, b"short").unwrap();
        assert_eq!(
            key_file(&file, true).unwrap_err().kind(),
            ErrorKind::Corrupt
        );
    }
    /// `cargo test -p sumiya-platform -- --ignored keyring`
    #[test]
    #[ignore = "makes an item in the keyring of the desktop and removes it"]
    fn the_real_keyring() {
        let dir = tempfile::tempdir().unwrap();
        let ring = Desktop {
            lock: dir.path().join("keyring"),
            schema: "Sumiya.Test",
        };
        let key = ring.key(true).unwrap().unwrap();
        assert_eq!(*ring.key(false).unwrap().unwrap(), *key);
        let talk = Talk::start().unwrap();
        let collection = talk.collection().unwrap().unwrap();
        let marks = HashMap::from([("xdg:schema", ring.schema)]);
        let items: Vec<ObjectPath> = talk
            .bus
            .call(
                Some(SERVICE),
                collection.as_str(),
                Some("org.freedesktop.Secret.Collection"),
                "SearchItems",
                &(marks,),
                ASK,
            )
            .unwrap();
        assert_eq!(items.len(), 1);
        for item in items {
            let prompt: ObjectPath = talk
                .bus
                .call(
                    Some(SERVICE),
                    item.as_str(),
                    Some("org.freedesktop.Secret.Item"),
                    "Delete",
                    &(),
                    ASK,
                )
                .unwrap();
            talk.answered(&prompt).unwrap();
        }
        assert!(ring.key(false).unwrap().is_none());
    }
}
