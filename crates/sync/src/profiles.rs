//! Several readers, or several shelves, on one computer. The first profile is the
//! folder of the installation itself; the others live in `profiles/<id>` below it.
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use sumiya_core::{Context, Error, ErrorKind, Paths, Result, Timestamp, bail, ensure};

const VERSION: u32 = 1;
const MAX_PROFILES: usize = 50;
/// How long a confirmation to delete stays good.
const PATIENCE: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// Empty for the first one.
    pub id: String,
    /// Empty until the reader gives the first profile a name.
    pub name: String,
    pub created: Timestamp,
}
impl Profile {
    pub fn is_first(&self) -> bool {
        self.id.is_empty()
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Document {
    version: u32,
    /// The profile to open next time.
    current: String,
    profiles: Vec<Profile>,
}
/// Proof that the reader was told what a deletion takes away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletionToken {
    token: String,
    pub profile: Profile,
    /// Files and bytes that will be gone.
    pub files: u64,
    pub bytes: u64,
}

pub struct Profiles {
    base: PathBuf,
    tokens: Mutex<HashMap<String, (String, Instant)>>,
}

fn is_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}
fn clean(name: &str) -> Result<String> {
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect::<String>()
        .trim()
        .to_owned();
    ensure!(!name.is_empty(), Invalid, "a profile needs a name");
    Ok(name)
}
fn unknown() -> Error {
    Error::new(ErrorKind::NotFound, "no such profile")
}

impl Profiles {
    pub fn new(base: impl Into<PathBuf>) -> Self {
        Self {
            base: base.into(),
            tokens: Mutex::default(),
        }
    }
    fn tokens(&self) -> MutexGuard<'_, HashMap<String, (String, Instant)>> {
        self.tokens.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn file(&self) -> PathBuf {
        Paths::single(&self.base).profiles_file()
    }
    fn load(&self) -> Result<Document> {
        let mut document = match fs::read(self.file()) {
            Ok(raw) => serde_json::from_slice::<Document>(&raw)
                .or_kind(ErrorKind::Corrupt, "profiles.json")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Document {
                version: VERSION,
                current: String::new(),
                profiles: Vec::new(),
            },
            Err(e) => return Err(e.into()),
        };
        ensure!(
            document.version <= VERSION,
            Unsupported,
            "profiles.json was written by a later version"
        );
        document
            .profiles
            .retain(|p| p.id.is_empty() || is_id(&p.id));
        if !document.profiles.iter().any(Profile::is_first) {
            document.profiles.insert(
                0,
                Profile {
                    id: String::new(),
                    name: String::new(),
                    created: Timestamp(0),
                },
            );
        }
        let known = document.profiles.iter().any(|p| p.id == document.current);
        if !known {
            document.current.clear();
        }
        Ok(document)
    }
    /// Serialise read-modify-write across windows. Lock a separate file because
    /// saving replaces the document itself.
    fn for_update(&self) -> Result<(fs::File, Document)> {
        fs::create_dir_all(&self.base)?;
        let lock = fs::File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.file().with_extension("lock"))?;
        lock.lock()?;
        Ok((lock, self.load()?))
    }
    fn save(&self, document: &Document) -> Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(&self.base)?;
        temp.write_all(&serde_json::to_vec_pretty(document)?)?;
        temp.as_file().sync_all()?;
        temp.persist(self.file()).map_err(|e| e.error)?;
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<Profile>> {
        Ok(self.load()?.profiles)
    }
    pub fn current(&self) -> Result<Profile> {
        let document = self.load()?;
        document
            .profiles
            .into_iter()
            .find(|p| p.id == document.current)
            .ok_or_else(unknown)
    }
    /// Where a profile keeps its files.
    pub fn paths(&self, profile: &Profile) -> Result<Paths> {
        if profile.is_first() {
            return Ok(Paths::single(&self.base));
        }
        ensure!(is_id(&profile.id), Invalid, "identifier of a profile");
        Ok(Paths::profile(&self.base, &profile.id))
    }
    pub fn create(&self, name: &str) -> Result<Profile> {
        let name = clean(name)?;
        let (_lock, mut document) = self.for_update()?;
        ensure!(
            document.profiles.len() < MAX_PROFILES,
            Invalid,
            "too many profiles"
        );
        taken(&document, &name, None)?;
        let profile = Profile {
            id: crate::crypt::random_name()?,
            name,
            created: Timestamp::now(),
        };
        fs::create_dir_all(self.paths(&profile)?.root())?;
        document.profiles.push(profile.clone());
        self.save(&document)?;
        Ok(profile)
    }
    pub fn rename(&self, id: &str, name: &str) -> Result<()> {
        let name = clean(name)?;
        let (_lock, mut document) = self.for_update()?;
        taken(&document, &name, Some(id))?;
        let profile = document
            .profiles
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or_else(unknown)?;
        profile.name = name;
        self.save(&document)
    }
    /// Choose the profile to open. The caller closes the services of the old one and
    /// opens the new one, or restarts.
    pub fn switch(&self, id: &str) -> Result<Paths> {
        self.open_selected(id, Ok)
    }

    /// Open a requested library before committing to it. A failed migration or a
    /// process lost mid-switch leaves the old selection on disk. The caller starts
    /// background work only once the selection has been saved.
    pub fn open_selected<T>(&self, id: &str, open: impl FnOnce(Paths) -> Result<T>) -> Result<T> {
        let (_lock, mut document) = self.for_update()?;
        let profile = document
            .profiles
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(unknown)?;
        let opened = open(self.paths(profile)?)?;
        id.clone_into(&mut document.current);
        self.save(&document)?;
        Ok(opened)
    }

    /// The first step of a deletion: what would be lost. Reads the whole folder.
    pub fn ask_delete(&self, id: &str) -> Result<DeletionToken> {
        let document = self.load()?;
        let profile = document
            .profiles
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or_else(unknown)?;
        self.may_delete(&document, &profile)?;
        let (files, bytes) = measure(self.paths(&profile)?.root(), 0)?;
        let token = crate::crypt::random_name()?;
        self.tokens()
            .insert(token.clone(), (profile.id.clone(), Instant::now()));
        Ok(DeletionToken {
            token,
            profile,
            files,
            bytes,
        })
    }
    fn may_delete(&self, document: &Document, profile: &Profile) -> Result<()> {
        if profile.is_first() {
            // Its folder also holds the programs and models every profile uses.
            bail!(Unsupported, "the first profile cannot be deleted");
        }
        if profile.id == document.current {
            return Err(
                Error::new(ErrorKind::Conflict, "the profile is open").key("error-profile-open")
            );
        }
        Ok(())
    }
    /// The second step. Works once for each token.
    pub fn delete(&self, token: &DeletionToken) -> Result<()> {
        let (id, asked) = self
            .tokens()
            .remove(&token.token)
            .or_kind(ErrorKind::Invalid, "the deletion was not confirmed")?;
        ensure!(
            asked.elapsed() < PATIENCE && id == token.profile.id,
            Invalid,
            "the confirmation is too old"
        );
        let (_lock, mut document) = self.for_update()?;
        self.may_delete(&document, &token.profile)?;
        ensure!(
            document.profiles.contains(&token.profile),
            Conflict,
            "the profile changed"
        );
        let root = self.paths(&token.profile)?.root().to_owned();
        ensure!(
            measure(&root, 0)? == (token.files, token.bytes),
            Conflict,
            "the profile contents changed"
        );
        // Gone from the list first: half a profile must never be offered again.
        document.profiles.retain(|p| p.id != id);
        self.save(&document)?;
        if root.is_dir() {
            fs::remove_dir_all(&root)?;
        }
        Ok(())
    }
}
fn taken(document: &Document, name: &str, except: Option<&str>) -> Result<()> {
    let twin = document
        .profiles
        .iter()
        .any(|p| Some(p.id.as_str()) != except && p.name.to_lowercase() == name.to_lowercase());
    if twin {
        return Err(
            Error::new(ErrorKind::Conflict, "a profile has this name already")
                .key("error-profile-name"),
        );
    }
    Ok(())
}
fn measure(folder: &Path, depth: u32) -> Result<(u64, u64)> {
    if depth == 0 {
        ensure!(
            !folder.is_symlink() && !folder.parent().is_some_and(Path::is_symlink),
            Invalid,
            "the profile folder is a link"
        );
    }
    ensure!(depth <= 32, Unsupported, "the profile folder is too deep");
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) if depth == 0 && e.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(e) => return Err(e.into()),
    };
    let mut sum = (0, 0);
    for item in entries {
        let item = item?;
        let meta = item.metadata()?;
        if meta.is_dir() {
            let inside = measure(&item.path(), depth + 1)?;
            sum = (sum.0 + inside.0, sum.1 + inside.1);
        } else {
            sum = (sum.0 + 1, sum.1 + meta.len());
        }
    }
    Ok(sum)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_life_of_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let profiles = Profiles::new(dir.path());
        assert!(profiles.current().unwrap().is_first());
        let kids = profiles.create(" Bambini\n ").unwrap();
        assert_eq!(kids.name, "Bambini");
        assert_eq!(
            profiles.create("BAMBINI").unwrap_err().message_key(),
            "error-profile-name"
        );
        assert!(profiles.create("  ").is_err());
        let paths = profiles.switch(&kids.id).unwrap();
        assert_eq!(paths.root(), dir.path().join("profiles").join(&kids.id));
        assert_eq!(paths.models(), dir.path().join("models"));
        // Another window sees the same.
        assert_eq!(Profiles::new(dir.path()).current().unwrap(), kids);
        profiles.rename("", "Io").unwrap();
        profiles.rename(&kids.id, "Ragazzi").unwrap();
        assert_eq!(
            profiles
                .list()
                .unwrap()
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["Io", "Ragazzi"]
        );

        fs::write(paths.root().join("reader.sqlite"), b"12345").unwrap();
        assert_eq!(
            profiles.ask_delete(&kids.id).unwrap_err().message_key(),
            "error-profile-open"
        );
        assert!(profiles.ask_delete("").is_err());
        profiles.switch("").unwrap();
        let token = profiles.ask_delete(&kids.id).unwrap();
        assert_eq!((token.files, token.bytes), (1, 5));
        let forged = DeletionToken {
            token: "x".into(),
            ..token.clone()
        };
        assert!(profiles.delete(&forged).is_err());
        profiles.delete(&token).unwrap();
        assert!(profiles.delete(&token).is_err());
        assert!(!paths.root().exists());
        assert_eq!(profiles.list().unwrap().len(), 1);
    }
    #[test]
    fn confirmation_does_not_cover_later_files_or_a_reused_folder() {
        let dir = tempfile::tempdir().unwrap();
        let profiles = Profiles::new(dir.path());
        let profile = profiles.create("X").unwrap();
        let paths = profiles.paths(&profile).unwrap();
        let token = profiles.ask_delete(&profile.id).unwrap();
        let file = paths.root().join("new.cbz");
        fs::write(&file, b"book").unwrap();
        assert_eq!(
            profiles.delete(&token).unwrap_err().kind(),
            ErrorKind::Conflict
        );
        assert_eq!(fs::read(&file).unwrap(), b"book");

        let first = profiles.ask_delete(&profile.id).unwrap();
        let second = profiles.ask_delete(&profile.id).unwrap();
        profiles.delete(&first).unwrap();
        fs::create_dir(paths.root()).unwrap();
        fs::write(&file, b"mine").unwrap();
        assert!(profiles.delete(&second).is_err());
        assert_eq!(fs::read(file).unwrap(), b"mine");
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_parent_cannot_redirect_a_confirmed_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let profiles = Profiles::new(dir.path());
        let profile = profiles.create("X").unwrap();
        let token = profiles.ask_delete(&profile.id).unwrap();
        let folders = dir.path().join("profiles");
        let elsewhere = dir.path().join("elsewhere");
        fs::rename(&folders, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &folders).unwrap();
        assert!(profiles.delete(&token).is_err());
        assert!(elsewhere.join(&profile.id).is_dir());
        assert!(profiles.list().unwrap().contains(&profile));
    }

    #[test]
    fn a_switch_commits_only_after_the_new_library_opens() {
        let dir = tempfile::tempdir().unwrap();
        let profiles = Profiles::new(dir.path());
        let next = profiles.create("Other").unwrap();
        let previous = fs::read(profiles.file()).unwrap();
        let failed = profiles.open_selected(&next.id, |paths| {
            assert_eq!(paths, profiles.paths(&next)?);
            assert!(Profiles::new(dir.path()).current()?.is_first());
            fs::write(paths.database(), b"incomplete")?;
            Err::<(), _>(Error::new(ErrorKind::Corrupt, "interrupted migration"))
        });
        assert_eq!(failed.unwrap_err().kind(), ErrorKind::Corrupt);
        assert_eq!(fs::read(profiles.file()).unwrap(), previous);
        assert!(Profiles::new(dir.path()).current().unwrap().is_first());
        let opened = profiles
            .open_selected(&next.id, |paths| {
                assert!(profiles.current()?.is_first());
                Ok(paths)
            })
            .unwrap();
        assert_eq!(profiles.current().unwrap(), next);
        assert_eq!(opened, profiles.paths(&next).unwrap());
        profiles
            .open_selected("", |paths| {
                assert_eq!(profiles.current()?, next);
                assert_eq!(paths.root(), dir.path());
                Ok(())
            })
            .unwrap();
        assert!(profiles.current().unwrap().is_first());
    }

    #[test]
    fn a_damaged_list_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("profiles.json"), b"{").unwrap();
        let profiles = Profiles::new(dir.path());
        assert!(profiles.create("X").is_err());
        assert_eq!(fs::read(dir.path().join("profiles.json")).unwrap(), b"{");
        // An identifier can never lead outside the folder.
        let raw =
            r#"{"version":1,"current":"../..","profiles":[{"id":"../..","name":"x","created":0}]}"#;
        fs::write(dir.path().join("profiles.json"), raw).unwrap();
        assert_eq!(profiles.list().unwrap().len(), 1);
        assert!(profiles.current().unwrap().is_first());
    }
}
