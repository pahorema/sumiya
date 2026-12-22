//! What the application writes in the registry so that Explorer knows it: always for the
//! current user, always on request, always reversible.
//!
//! Each feature is a [`Plan`]: branches only we use, marked with the command line of the
//! copy that made them, and single values left in keys that belong to everybody. A plan is
//! applied whole or not at all. A copy of the application never touches what another copy
//! registered, unless that one is gone.
use crate::{APP_ID, SCHEME, sys};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};
use sumiya_core::{Context, Error, ErrorKind, Result, ensure};
use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE, Value};

/// Archives that contain nothing but comics. These get a type name, an icon and covers.
pub const COMIC_TYPES: [&str; 5] = ["cbz", "cbr", "cb7", "cbt", "epub"];
/// Everything `Open with` offers us for.
const OPENS: [&str; 9] = [
    "cbz", "cbr", "cb7", "cbt", "epub", "zip", "rar", "7z", "tar",
];
/// The class in `sumiya_thumbnails.dll`.
pub const THUMBNAIL_CLASS: &str = "{6C1E0B1F-7F0B-4B8B-9C55-5B0E6D7A5A31}";
/// What Explorer calls a thumbnail provider.
const THUMBNAIL_HANDLER: &str = "{E357FCCD-A995-4576-B01F-234630154E96}";
const VERB: &str = "Sumiya.MangaReader.Open";
const OWNER: &str = "SumiyaOwner";
/// The right to delete a key.
const DELETE: u32 = 0x0001_0000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Registered {
    No,
    Ours,
    /// By another copy of the application, still on disk.
    Other(PathBuf),
}

/// Words Explorer shows. They are written down once: register again after a change of
/// language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileLabels {
    /// Name of a file type; `{}` stands for its extension in capitals.
    pub kind: String,
    /// One line about the application in the default apps of Windows.
    pub description: String,
}

struct Branch {
    path: String,
    /// Key under `path`, name, text.
    values: Vec<(String, String, String)>,
    /// Version 0.2 made this one without a mark.
    unmarked: bool,
}
impl Branch {
    fn new(path: String) -> Self {
        Self {
            path,
            values: Vec::new(),
            unmarked: false,
        }
    }
    fn set(mut self, key: &str, name: &str, text: impl Into<String>) -> Self {
        self.values.push((key.into(), name.into(), text.into()));
        self
    }
    /// Every key of the branch, itself included, parents before children.
    fn keys(&self) -> Vec<String> {
        let mut keys = vec![String::new()];
        for (key, _, _) in &self.values {
            let mut whole = String::new();
            for part in key.split('\\').filter(|p| !p.is_empty()) {
                if !whole.is_empty() {
                    whole.push('\\');
                }
                whole.push_str(part);
                if !keys.contains(&whole) {
                    keys.push(whole.clone());
                }
            }
        }
        keys
    }
}
struct Guest {
    path: String,
    name: String,
    text: String,
    /// Leave it alone when somebody else already chose something.
    only_if_free: bool,
}
struct Plan {
    /// The file the marks point to: the executable or the library.
    file: PathBuf,
    mark: String,
    branches: Vec<Branch>,
    guests: Vec<Guest>,
}

fn quoted(path: &Path) -> Result<String> {
    let text = path
        .to_str()
        .or_kind(ErrorKind::Invalid, "path is not Unicode");
    let text = text.map_err(|e| e.key("error-shell-path"))?;
    if !path.is_absolute() || text.contains(['%', '"', '\0']) {
        return Err(
            Error::new(ErrorKind::Invalid, "path unusable in a command line")
                .key("error-shell-path")
                .arg("path", text),
        );
    }
    Ok(format!("\"{text}\""))
}
/// The file at the start of a mark.
fn marked_file(mark: &str) -> Option<PathBuf> {
    mark.strip_prefix('"')?
        .split_once('"')
        .map(|(path, _)| PathBuf::from(path))
}

enum Undo {
    /// A key that was not there.
    Made(String),
    /// A value as it was, or its absence.
    Value(String, String, Option<Value>),
    /// A key that was there, empty.
    Key(String),
}
/// Changes to the registry that are taken back, newest first, unless they are kept.
///
/// Windows has transactions for this, and version 0.2 used them, but the service behind
/// them can be out of order for a whole user profile, with nothing an application can do.
struct Desk(RefCell<Vec<Undo>>);
impl Desk {
    fn new() -> Self {
        Self(RefCell::default())
    }
    fn keep(self) {
        self.0.borrow_mut().clear();
    }
    fn open(&self, path: &str) -> Option<Key> {
        CURRENT_USER.options().read().write().open(path).ok()
    }
    fn write(&self, path: &str, name: &str, text: &str) -> Result<()> {
        // Every key on the way that does not exist yet, the outermost first.
        let mut missing: Vec<&str> = Vec::new();
        let mut at = Some(path);
        while let Some(key) = at.filter(|key| CURRENT_USER.open(*key).is_err()) {
            missing.push(key);
            at = key.rsplit_once('\\').map(|(parent, _)| parent);
        }
        let mut undo = self.0.borrow_mut();
        undo.extend(
            missing
                .iter()
                .rev()
                .map(|key| Undo::Made((*key).to_owned())),
        );
        let key = CURRENT_USER
            .options()
            .read()
            .write()
            .create()
            .open(path)
            .or_kind(ErrorKind::Permission, "writing the registry")?;
        undo.push(Undo::Value(
            path.to_owned(),
            name.to_owned(),
            key.get_value(name).ok(),
        ));
        key.set_string(name, text)
            .or_kind(ErrorKind::Permission, "writing the registry")
    }
    fn remove_value(&self, path: &str, name: &str) -> Result<()> {
        let Some(key) = self.open(path) else {
            return Ok(());
        };
        let Ok(old) = key.get_value(name) else {
            return Ok(());
        };
        self.0
            .borrow_mut()
            .push(Undo::Value(path.to_owned(), name.to_owned(), Some(old)));
        key.remove_value(name)
            .or_kind(ErrorKind::Permission, "removing a registry value")
    }
    /// Remove a key with everything in it. The caller has looked at what that is.
    fn remove(&self, path: &str) -> Result<()> {
        let Some(key) = self.open(path) else {
            return Ok(());
        };
        let read = |e| Error::from_cause(ErrorKind::Permission, e).context("reading the registry");
        let children: Vec<String> = key.keys().map_err(read)?.collect();
        for child in children {
            self.remove(&format!(r"{path}\{child}"))?;
        }
        let values: Vec<(String, Value)> = key.values().map_err(read)?.collect();
        // Taken back in reverse: first the key, then what was in it.
        let mut undo = self.0.borrow_mut();
        undo.extend(
            values
                .into_iter()
                .map(|(name, value)| Undo::Value(path.to_owned(), name, Some(value))),
        );
        undo.push(Undo::Key(path.to_owned()));
        drop((undo, key));
        delete(path).or_kind(ErrorKind::Permission, "removing a registry key")
    }
}
impl Drop for Desk {
    fn drop(&mut self) {
        for step in self.0.get_mut().drain(..).rev() {
            let done = match &step {
                // Somebody else may have used it meanwhile.
                Undo::Made(path) => match CURRENT_USER.open(path) {
                    Ok(key) if is_empty(&key) => delete(path),
                    _ => Ok(()),
                },
                Undo::Key(path) => CURRENT_USER.create(path).map(drop),
                Undo::Value(path, name, old) => {
                    match (CURRENT_USER.options().read().write().open(path), old) {
                        (Ok(key), Some(old)) => key.set_value(name, old),
                        (Ok(key), None) => key.remove_value(name),
                        (Err(_), None) => Ok(()),
                        (Err(e), Some(_)) => Err(e),
                    }
                }
            };
            if let Err(e) = done {
                tracing::warn!("taking back a change to the registry: {e}");
            }
        }
    }
}
fn delete(path: &str) -> windows_registry::Result<()> {
    let Some((parent, name)) = path.rsplit_once('\\') else {
        return Ok(());
    };
    CURRENT_USER
        .options()
        .read()
        .write()
        .access(DELETE)
        .open(parent)?
        .remove_tree(name)
}
fn is_empty(key: &Key) -> bool {
    key.keys().is_ok_and(|mut k| k.next().is_none())
        && key.values().is_ok_and(|mut v| v.next().is_none())
}

impl Plan {
    fn owner(&self, desk: &Desk, branch: &Branch) -> Registered {
        let Some(key) = desk.open(&branch.path) else {
            return Registered::No;
        };
        match key.get_string(OWNER) {
            Ok(mark) if mark == self.mark => Registered::Ours,
            Ok(mark) => match marked_file(&mark) {
                Some(file) if file != self.file && file.exists() => Registered::Other(file),
                // The copy that registered this was moved or deleted.
                _ => Registered::No,
            },
            Err(_) if branch.unmarked => Registered::No,
            Err(_) => Registered::Other(PathBuf::new()),
        }
    }
    fn state(&self, desk: &Desk) -> Registered {
        let mut all = Registered::Ours;
        for branch in &self.branches {
            match self.owner(desk, branch) {
                Registered::Ours => {}
                other => {
                    all = other;
                    if matches!(all, Registered::Other(_)) {
                        break;
                    }
                }
            }
        }
        all
    }
    fn check(&self, desk: &Desk) -> Result<()> {
        for branch in &self.branches {
            if let Registered::Other(file) = self.owner(desk, branch) {
                return Err(
                    Error::new(ErrorKind::Conflict, "registered by another copy")
                        .key("error-shell-other-copy")
                        .arg("path", file.display()),
                );
            }
        }
        Ok(())
    }
    fn install(&self, desk: &Desk) -> Result<()> {
        self.check(desk)?;
        for branch in &self.branches {
            desk.write(&branch.path, OWNER, &self.mark)?;
            for (key, name, text) in &branch.values {
                let path = if key.is_empty() {
                    branch.path.clone()
                } else {
                    format!(r"{}\{key}", branch.path)
                };
                desk.write(&path, name, text)?;
            }
        }
        for guest in &self.guests {
            if guest.only_if_free {
                let taken = |key: Option<Key>| {
                    key.and_then(|k| k.get_string(&guest.name).ok())
                        .is_some_and(|v| !v.is_empty() && v != guest.text)
                };
                if taken(desk.open(&guest.path)) || taken(LOCAL_MACHINE.open(&guest.path).ok()) {
                    tracing::info!(key = guest.path, "left to another program");
                    continue;
                }
            }
            desk.write(&guest.path, &guest.name, &guest.text)?;
        }
        Ok(())
    }
    /// `root` is never removed, however empty.
    fn uninstall(&self, desk: &Desk, root: &str) -> Result<()> {
        self.check(desk)?;
        for branch in &self.branches {
            let keys = branch.keys();
            for relative in &keys {
                let path = format!(r"{}\{relative}", branch.path);
                let Some(key) = desk.open(path.trim_end_matches('\\')) else {
                    continue;
                };
                let child = |name: &str| {
                    let whole = if relative.is_empty() {
                        name.to_owned()
                    } else {
                        format!(r"{relative}\{name}")
                    };
                    keys.iter().any(|k| k.eq_ignore_ascii_case(&whole))
                };
                let known = |name: &str| {
                    (relative.is_empty() && name.eq_ignore_ascii_case(OWNER))
                        || branch.values.iter().any(|(k, n, _)| {
                            k.eq_ignore_ascii_case(relative) && n.eq_ignore_ascii_case(name)
                        })
                };
                let ours = key.keys().is_ok_and(|mut k| k.all(|k| child(&k)))
                    && key.values().is_ok_and(|mut v| v.all(|(n, _)| known(&n)));
                ensure!(ours, Conflict, "other entries under {path}");
            }
            if desk.open(&branch.path).is_some() {
                desk.remove(&branch.path)?;
            }
        }
        for guest in &self.guests {
            let Some(key) = desk.open(&guest.path) else {
                continue;
            };
            if key.get_string(&guest.name).is_ok_and(|v| v == guest.text) {
                desk.remove_value(&guest.path, &guest.name)?;
            }
            drop(key);
            // Keys we may have made for this value. Empty ones mean nothing to anybody.
            let mut path = guest.path.as_str();
            while path.len() > root.len() && desk.open(path).is_some_and(|key| is_empty(&key)) {
                desk.remove(path)?;
                path = path.rsplit_once('\\').map_or("", |(parent, _)| parent);
            }
        }
        Ok(())
    }
}

/// Registers one copy of the application.
pub struct Shell {
    exe: PathBuf,
    /// `Software`; somewhere else in tests.
    root: String,
}
impl Shell {
    /// `exe` is the program without a console, as an absolute path.
    pub fn new(exe: impl Into<PathBuf>) -> Self {
        Self {
            exe: exe.into(),
            root: "Software".to_owned(),
        }
    }
    fn classes(&self) -> String {
        format!(r"{}\Classes", self.root)
    }
    fn command(&self) -> Result<String> {
        Ok(format!(r#"{} "%1""#, quoted(&self.exe)?))
    }
    fn plan(&self, branches: Vec<Branch>, guests: Vec<Guest>) -> Result<Plan> {
        Ok(Plan {
            file: self.exe.clone(),
            mark: self.command()?,
            branches,
            guests,
        })
    }
    fn read(&self, plan: Result<Plan>) -> Registered {
        plan.map_or(Registered::No, |plan| plan.state(&Desk::new()))
    }
    fn commit(&self, plan: &Plan, install: bool) -> Result<()> {
        // Dropped without `keep` on the way out of an error, it takes everything back.
        let desk = Desk::new();
        if install {
            ensure!(plan.file.is_file(), NotFound, "{}", plan.file.display());
            plan.install(&desk)?;
        } else {
            plan.uninstall(&desk, &self.classes())?;
        }
        desk.keep();
        sys::shell::associations_changed();
        Ok(())
    }

    fn files_plan(&self, labels: &FileLabels) -> Result<Plan> {
        let (classes, command) = (self.classes(), self.command()?);
        let name = self
            .exe
            .file_name()
            .and_then(|n| n.to_str())
            .or_kind(ErrorKind::Invalid, "program name")?;
        let icon = format!("{},0", quoted(&self.exe)?);
        let mut app = Branch::new(format!(r"{classes}\Applications\{name}"))
            .set("", "FriendlyAppName", "Sumiya")
            .set(r"shell\open\command", "", &*command);
        for ext in OPENS {
            app = app.set("SupportedTypes", &format!(".{ext}"), "");
        }
        let capabilities = format!(r"{}\Sumiya\Capabilities", self.root);
        let mut about = Branch::new(capabilities.clone())
            .set("", "ApplicationName", "Sumiya")
            .set("", "ApplicationDescription", &*labels.description);
        let mut guests = vec![Guest {
            path: format!(r"{}\RegisteredApplications", self.root),
            name: "Sumiya".to_owned(),
            text: capabilities,
            only_if_free: false,
        }];
        let mut branches = Vec::new();
        for ext in COMIC_TYPES {
            let kind = format!("Sumiya.{ext}");
            about = about.set("FileAssociations", &format!(".{ext}"), &*kind);
            branches.push(
                Branch::new(format!(r"{classes}\{kind}"))
                    .set("", "", labels.kind.replace("{}", &ext.to_uppercase()))
                    .set("", "AppUserModelID", APP_ID)
                    .set("DefaultIcon", "", &*icon)
                    .set(r"shell\open\command", "", &*command),
            );
            guests.push(Guest {
                path: format!(r"{classes}\.{ext}\OpenWithProgids"),
                name: kind.clone(),
                text: String::new(),
                only_if_free: false,
            });
            // Only a type nobody opens yet becomes ours without asking.
            guests.push(Guest {
                path: format!(r"{classes}\.{ext}"),
                name: String::new(),
                text: kind,
                only_if_free: true,
            });
        }
        branches.push(app);
        branches.push(about);
        self.plan(branches, guests)
    }
    /// `Open with`, type names, icons, and a place in the default apps of Windows. Types
    /// already opened by another program stay with it.
    pub fn register_files(&self, labels: &FileLabels) -> Result<()> {
        self.commit(&self.files_plan(labels)?, true)
    }
    pub fn unregister_files(&self) -> Result<()> {
        self.commit(&self.files_plan(&NO_LABELS)?, false)
    }
    pub fn files(&self) -> Registered {
        self.read(self.files_plan(&NO_LABELS))
    }

    fn folders_plan(&self, label: &str) -> Result<Plan> {
        let verb = Branch::new(format!(r"{}\Directory\shell\{VERB}", self.classes()))
            .set("", "", label)
            .set("", "MultiSelectModel", "Single")
            .set("", "Icon", format!("{},0", quoted(&self.exe)?))
            .set("command", "", self.command()?);
        self.plan(vec![verb], Vec::new())
    }
    /// An entry in the menu of folders. `label` is its text.
    pub fn register_folders(&self, label: &str) -> Result<()> {
        self.commit(&self.folders_plan(label)?, true)
    }
    pub fn unregister_folders(&self) -> Result<()> {
        self.commit(&self.folders_plan("")?, false)
    }
    pub fn folders(&self) -> Registered {
        self.read(self.folders_plan(""))
    }

    fn identity_plan(&self, icon: Option<&Path>) -> Result<Plan> {
        let classes = self.classes();
        let mut app = Branch::new(format!(r"{classes}\AppUserModelId\{APP_ID}"));
        app = app.set("", "DisplayName", "Sumiya");
        app = app.set(
            "",
            "IconUri",
            icon.map_or_else(String::new, |i| i.display().to_string()),
        );
        app.unmarked = true;
        let link = Branch::new(format!(r"{classes}\{SCHEME}"))
            .set("", "", "URL:Sumiya")
            .set("", "URL Protocol", "")
            .set("DefaultIcon", "", format!("{},0", quoted(&self.exe)?))
            .set(r"shell\open\command", "", self.command()?);
        self.plan(vec![app, link], Vec::new())
    }
    /// Notifications and `sumiya:` links. `icon` is a PNG or an ICO.
    pub fn register_identity(&self, icon: Option<&Path>) -> Result<()> {
        self.commit(&self.identity_plan(icon)?, true)
    }
    pub fn unregister_identity(&self) -> Result<()> {
        self.commit(&self.identity_plan(None)?, false)
    }
    pub fn identity(&self) -> Registered {
        self.read(self.identity_plan(None))
    }

    fn thumbnails_plan(&self, library: &Path, types: &[&str]) -> Result<Plan> {
        let (classes, class) = (self.classes(), THUMBNAIL_CLASS);
        let branch = Branch::new(format!(r"{classes}\CLSID\{class}"))
            .set("", "", "Sumiya comic covers")
            .set("InprocServer32", "", library.display().to_string())
            .set("InprocServer32", "ThreadingModel", "Apartment");
        let guests = types
            .iter()
            .map(|ext| Guest {
                path: format!(
                    r"{classes}\SystemFileAssociations\.{ext}\ShellEx\{THUMBNAIL_HANDLER}"
                ),
                name: String::new(),
                text: class.to_owned(),
                only_if_free: true,
            })
            .collect();
        Ok(Plan {
            file: library.to_path_buf(),
            mark: quoted(library)?,
            branches: vec![branch],
            guests,
        })
    }
    /// Covers instead of icons. `library` is `sumiya_thumbnails.dll`; Explorer keeps the
    /// file open for a while after unregistering.
    ///
    /// Archives are not to be trusted, so Windows is left to open them in a process of its
    /// own and never inside Explorer. Some installations of Windows do not start such a
    /// process for what a single user registered. One cover is therefore asked for at once:
    /// if it does not come, nothing stays registered and the error says so.
    pub fn register_thumbnails(&self, library: &Path) -> Result<()> {
        self.commit(&self.thumbnails_plan(library, &COMIC_TYPES)?, true)?;
        let tried = self.try_cover();
        if tried.is_err() {
            self.unregister_thumbnails(library)?;
        }
        tried
    }
    fn try_cover(&self) -> Result<()> {
        const SAMPLE: &[u8] = include_bytes!("../assets/sample.cbz");
        let ours = |ext: &&str| {
            let path = format!(
                r"{}\SystemFileAssociations\.{ext}\ShellEx\{THUMBNAIL_HANDLER}",
                self.classes()
            );
            CURRENT_USER
                .open(path)
                .and_then(|key| key.get_string(""))
                .is_ok_and(|class| class == THUMBNAIL_CLASS)
        };
        // With every type drawn by another program there is nothing to try.
        let Some(ext) = COMIC_TYPES.iter().find(|ext| ours(ext)) else {
            return Ok(());
        };
        let folder = tempfile::tempdir()?;
        // Windows remembers thumbnails by path and time: a new folder is always asked anew.
        let file = folder.path().join(format!("sample.{ext}"));
        std::fs::write(&file, SAMPLE)?;
        sys::shell::try_thumbnail(&file)
            .or_kind(ErrorKind::Unsupported, "Windows made no thumbnail")
            .map_err(|e| e.key("error-shell-thumbnails"))
    }
    pub fn unregister_thumbnails(&self, library: &Path) -> Result<()> {
        self.commit(&self.thumbnails_plan(library, &COMIC_TYPES)?, false)
    }
    pub fn thumbnails(&self, library: &Path) -> Registered {
        self.read(self.thumbnails_plan(library, &COMIC_TYPES))
    }
    /// For the test that goes through Windows with a made-up file type. Without
    /// `isolated` the library works inside the caller, which no release may ask for.
    #[doc(hidden)]
    pub fn try_thumbnails(
        &self,
        library: &Path,
        ext: &str,
        isolated: bool,
        install: bool,
    ) -> Result<()> {
        self.commit(&self.thumbnails_plan(library, &[ext])?, install)?;
        let class = format!(r"{}\CLSID\{THUMBNAIL_CLASS}", self.classes());
        if install && !isolated {
            CURRENT_USER
                .create(class)
                .and_then(|key| key.set_u32("DisableProcessIsolation", 1))
                .or_kind(ErrorKind::Permission, "writing the registry")?;
        }
        Ok(())
    }
}

const NO_LABELS: FileLabels = FileLabels {
    kind: String::new(),
    description: String::new(),
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Works in a key of its own, whose changes are never kept: when the test ends, even
    /// by failing, the registry is as it was. This also tests the taking back.
    fn scratch(test: impl FnOnce(&Shell, &Desk, &Path)) {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("sumiya è.exe");
        std::fs::write(&exe, b"x").unwrap();
        let name = dir.path().file_name().unwrap().to_str().unwrap();
        let root = format!(r"Software\SumiyaTest-{}-{name}", std::process::id());
        let shell = Shell {
            exe,
            root: root.clone(),
        };
        let desk = Desk::new();
        test(&shell, &desk, dir.path());
        drop(desk);
        assert!(CURRENT_USER.open(root).is_err());
    }
    fn labels() -> FileLabels {
        FileLabels {
            kind: "Fumetto {}".into(),
            description: "Lettore".into(),
        }
    }

    #[test]
    fn every_plan_goes_in_and_out() {
        scratch(|shell, desk, dir| {
            let library = dir.join("t.dll");
            std::fs::write(&library, b"x").unwrap();
            let plans = [
                shell.files_plan(&labels()).unwrap(),
                shell.folders_plan("Apri con Sumiya").unwrap(),
                shell.identity_plan(None).unwrap(),
                shell.thumbnails_plan(&library, &COMIC_TYPES).unwrap(),
            ];
            for plan in &plans {
                assert_eq!(plan.state(desk), Registered::No);
                plan.install(desk).unwrap();
                plan.install(desk).unwrap();
                assert_eq!(plan.state(desk), Registered::Ours);
            }
            let cbz = desk.open(&format!(r"{}\.cbz", shell.classes())).unwrap();
            assert_eq!(cbz.get_string("").unwrap(), "Sumiya.cbz");
            drop(cbz);
            let kind = desk
                .open(&format!(r"{}\Sumiya.cb7", shell.classes()))
                .unwrap();
            assert_eq!(kind.get_string("").unwrap(), "Fumetto CB7");
            drop(kind);
            for plan in &plans {
                plan.uninstall(desk, &shell.classes()).unwrap();
                plan.uninstall(desk, &shell.classes()).unwrap();
                assert_eq!(plan.state(desk), Registered::No);
            }
            let classes = desk.open(&shell.classes()).unwrap();
            let left: Vec<String> = classes.keys().unwrap().collect();
            // Parents of our branches may stay, empty.
            for name in left {
                let key = desk.open(&format!(r"{}\{name}", shell.classes())).unwrap();
                assert!(!name.starts_with('.') && key.values().unwrap().next().is_none());
            }
        });
    }
    #[test]
    fn other_copies_and_other_programs_are_respected() {
        scratch(|shell, desk, dir| {
            let other = Shell {
                exe: dir.join("other.exe"),
                root: shell.root.clone(),
            };
            std::fs::write(&other.exe, b"x").unwrap();
            other.folders_plan("x").unwrap().install(desk).unwrap();
            let mine = shell.folders_plan("x").unwrap();
            assert_eq!(mine.state(desk), Registered::Other(other.exe.clone()));
            for result in [mine.install(desk), mine.uninstall(desk, &shell.classes())] {
                let e = result.unwrap_err();
                assert_eq!(e.message_key(), "error-shell-other-copy");
            }
            // A copy that is gone gives way.
            std::fs::remove_file(&other.exe).unwrap();
            mine.install(desk).unwrap();
            assert_eq!(mine.state(desk), Registered::Ours);
            // Entries added by somebody else are not deleted with ours.
            let verb = format!(r"{}\Directory\shell\{VERB}", shell.classes());
            desk.write(&verb, "Extra", "1").unwrap();
            assert_eq!(
                mine.uninstall(desk, &shell.classes()).unwrap_err().kind(),
                ErrorKind::Conflict
            );
            desk.remove_value(&verb, "Extra").unwrap();
            mine.uninstall(desk, &shell.classes()).unwrap();

            // A type that already has a program keeps it, before and after.
            desk.write(&format!(r"{}\.cbr", shell.classes()), "", "Other.Reader")
                .unwrap();
            let files = shell.files_plan(&labels()).unwrap();
            files.install(desk).unwrap();
            files.uninstall(desk, &shell.classes()).unwrap();
            let cbr = desk.open(&format!(r"{}\.cbr", shell.classes())).unwrap();
            assert_eq!(cbr.get_string("").unwrap(), "Other.Reader");
            assert!(cbr.keys().unwrap().next().is_none());
        });
    }
    #[test]
    fn marks_of_version_0_2_are_ours() {
        scratch(|shell, desk, _| {
            let line = shell.command().unwrap();
            let verb = format!(r"{}\Directory\shell\{VERB}", shell.classes());
            for (key, name, text) in [
                ("", "", "Apri con Sumiya"),
                ("", OWNER, &*line),
                ("", "MultiSelectModel", "Single"),
                (r"\command", "", &*line),
            ] {
                desk.write(&format!("{verb}{key}"), name, text).unwrap();
            }
            assert_eq!(
                shell.folders_plan("").unwrap().state(desk),
                Registered::Ours
            );
            // The identity had no mark at all.
            let id = format!(r"{}\AppUserModelId\{APP_ID}", shell.classes());
            desk.write(&id, "DisplayName", "Sumiya").unwrap();
            let plan = shell.identity_plan(None).unwrap();
            plan.install(desk).unwrap();
            assert_eq!(plan.state(desk), Registered::Ours);
        });
    }
    #[test]
    fn a_failure_half_way_changes_nothing() {
        scratch(|shell, desk, _| {
            let kept = format!(r"{}\Kept", shell.root);
            desk.write(&kept, "a", "1").unwrap();
            desk.write(&format!(r"{kept}\inner"), "", "2").unwrap();
            let folders = shell.folders_plan("x").unwrap();
            folders.install(desk).unwrap();

            // Another round over the same keys, abandoned.
            let half = Desk::new();
            half.write(&kept, "a", "changed").unwrap();
            half.write(&kept, "b", "new").unwrap();
            half.write(&format!(r"{}\New\deep\er", shell.root), "", "3")
                .unwrap();
            half.remove(&format!(r"{kept}\inner")).unwrap();
            folders.uninstall(&half, &shell.classes()).unwrap();
            assert_eq!(folders.state(&half), Registered::No);
            drop(half);

            let key = desk.open(&kept).unwrap();
            assert_eq!(key.get_string("a").unwrap(), "1");
            assert!(key.get_string("b").is_err());
            let inner = key.open("inner").unwrap();
            assert_eq!(inner.get_string("").unwrap(), "2");
            assert!(desk.open(&format!(r"{}\New", shell.root)).is_none());
            assert_eq!(folders.state(desk), Registered::Ours);
            let verb = format!(r"{}\Directory\shell\{VERB}\command", shell.classes());
            let command = desk.open(&verb).unwrap().get_string("").unwrap();
            assert_eq!(command, shell.command().unwrap());
        });
    }
    #[test]
    fn command_lines_are_quoted() {
        let shell = Shell::new(r"C:\Fumetti e libri\日本語\sumiya.exe");
        assert_eq!(
            shell.command().unwrap(),
            r#""C:\Fumetti e libri\日本語\sumiya.exe" "%1""#
        );
        for bad in [r"C:\libri%1\sumiya.exe", "sumiya.exe"] {
            let e = Shell::new(bad).command().unwrap_err();
            assert_eq!(e.message_key(), "error-shell-path");
        }
        assert_eq!(
            marked_file(r#""C:\a b\s.exe" "%1""#),
            Some(PathBuf::from(r"C:\a b\s.exe"))
        );
    }
}
