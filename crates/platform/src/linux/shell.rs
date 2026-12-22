//! What the application writes below `~/.local/share` so that the desktop knows it.
//!
//! Each feature is a [`Plan`]: a few files with names of our own, marked with the path of
//! the copy that made them. A plan is applied whole or not at all.
//!
//! - the identity: an entry in the menu, with the icon, the `sumiya:` links and what a right
//!   click on the icon offers;
//! - files: a second entry, not shown in the menu, that opens comics;
//! - folders: the same for folders, and a line in the menus of Dolphin and Nemo;
//! - covers: a line for the thumbnailers of GNOME, Xfce, Cinnamon, MATE and KDE.
use super::{desktop, recent};
use crate::{APP_ID, COMIC_TYPES, FileLabels, Launch, Registered, SCHEME};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use sumiya_core::{Error, ErrorKind, Result, ensure};

const OWNER: &str = "X-Sumiya-Owner";
/// Everything `Open with` offers us for.
const OPENS: [&str; 9] = [
    "cbz", "cbr", "cb7", "cbt", "epub", "zip", "rar", "7z", "tar",
];
/// How older desktops call the same types.
const OLD_NAMES: [&str; 2] = ["application/x-cbz", "application/x-cbr"];
const ICONS: [(u32, &[u8]); 4] = [
    (24, include_bytes!("../../../app/assets/sumiya-24.png")),
    (32, include_bytes!("../../../app/assets/sumiya-32.png")),
    (48, include_bytes!("../../../app/assets/sumiya-48.png")),
    (256, include_bytes!("../../../app/assets/sumiya-256.png")),
];
/// Entries a right click on the icon can show.
const TASKS: usize = 12;

struct Piece {
    path: PathBuf,
    text: String,
    mode: u32,
}
struct Plan {
    pieces: Vec<Piece>,
}

/// A value of a desktop entry: one line, with its own way of writing backslashes.
fn value(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str(r"\\"),
            '\n' => out.push_str(r"\n"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}
fn plain(value: &str) -> String {
    value.replace(r"\\", r"\")
}
/// One argument of a command line, before [`value`].
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '`' | '$' | '\\' => out.extend(['\\', c]),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
/// The copy that made a file. Nothing for a file somebody else made.
fn owner(text: &str) -> Option<PathBuf> {
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix(OWNER)?.strip_prefix('='))?;
    Some(PathBuf::from(plain(line)))
}

fn write(path: &Path, contents: &[u8], mode: u32) -> Result<()> {
    desktop::write(path, contents, mode).map_err(|e| match e.kind() {
        ErrorKind::Storage => e.with_kind(ErrorKind::Permission),
        _ => e,
    })
}

/// Changes that are taken back, newest first, unless they are kept.
#[derive(Default)]
struct Desk(Vec<(PathBuf, Option<Vec<u8>>, u32)>);
impl Desk {
    fn note(&mut self, path: &Path) {
        let mode = fs::metadata(path).map_or(0o644, |m| m.permissions().mode() & 0o777);
        self.0.push((path.to_owned(), fs::read(path).ok(), mode));
    }
    fn write(&mut self, piece: &Piece) -> Result<()> {
        self.note(&piece.path);
        write(&piece.path, piece.text.as_bytes(), piece.mode)
    }
    fn remove(&mut self, path: &Path) -> Result<()> {
        self.note(path);
        match fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
    fn keep(mut self) {
        self.0.clear();
    }
}
impl Drop for Desk {
    fn drop(&mut self) {
        for (path, old, mode) in self.0.drain(..).rev() {
            let done = match old {
                Some(old) => desktop::write(&path, &old, mode),
                None => match fs::remove_file(&path) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                    _ => Ok(()),
                },
            };
            if let Err(e) = done {
                tracing::warn!("taking back a change to the desktop: {e:#}");
            }
        }
    }
}

/// Registers one copy of the application.
pub struct Shell {
    exe: PathBuf,
    /// `~/.local/share`; somewhere else in tests.
    data: PathBuf,
    /// Tell the desktop, and try things out. Not in tests.
    live: bool,
}
impl Shell {
    /// `exe` is the program, as an absolute path.
    pub fn new(exe: impl Into<PathBuf>) -> Self {
        Self {
            exe: exe.into(),
            data: desktop::data(),
            live: true,
        }
    }
    fn program(&self) -> Result<&str> {
        let text = self.exe.to_str().filter(|text| {
            self.exe.is_absolute() && !text.contains(|c: char| c.is_control() || c == '=')
        });
        text.ok_or_else(|| {
            Error::new(ErrorKind::Invalid, "path unusable in a desktop entry")
                .key("error-shell-path")
                .arg("path", self.exe.display())
        })
    }
    /// A command line, with whatever comes after the program written as it should appear.
    fn command(&self, rest: &str) -> Result<String> {
        Ok(value(&format!("{} {rest}", quoted(self.program()?))))
    }
    fn entry(&self, suffix: &str) -> PathBuf {
        let name = format!("{APP_ID}{suffix}.desktop");
        self.data.join("applications").join(name)
    }
    fn piece(path: PathBuf, text: String) -> Piece {
        Piece {
            path,
            text,
            mode: 0o644,
        }
    }

    fn state_of(&self, piece: &Piece) -> Registered {
        let Ok(text) = fs::read_to_string(&piece.path) else {
            return Registered::No;
        };
        match owner(&text) {
            Some(file) if file == self.exe => Registered::Ours,
            Some(file) if file.exists() => Registered::Other(file),
            // The copy that registered this was moved or deleted.
            Some(_) => Registered::No,
            None => Registered::Other(piece.path.clone()),
        }
    }
    fn state(&self, plan: Result<Plan>) -> Registered {
        let Ok(plan) = plan else {
            return Registered::No;
        };
        let mut all = Registered::Ours;
        for piece in &plan.pieces {
            match self.state_of(piece) {
                Registered::Ours => {}
                other @ Registered::Other(_) => return other,
                Registered::No => all = Registered::No,
            }
        }
        all
    }
    fn commit(&self, plan: &Plan, install: bool) -> Result<()> {
        for piece in &plan.pieces {
            if let Registered::Other(file) = self.state_of(piece) {
                return Err(
                    Error::new(ErrorKind::Conflict, "registered by another copy")
                        .key("error-shell-other-copy")
                        .arg("path", file.display()),
                );
            }
        }
        // Dropped without `keep` on the way out of an error, it takes everything back.
        let mut desk = Desk::default();
        if install {
            ensure!(self.exe.is_file(), NotFound, "{}", self.exe.display());
            self.icons(&mut desk, true)?;
            for piece in &plan.pieces {
                desk.write(piece)?;
            }
        } else {
            for piece in &plan.pieces {
                desk.remove(&piece.path)?;
            }
            // The icon goes with the last feature that shows it.
            if [self.identity(), self.files(), self.folders()] == [const { Registered::No }; 3] {
                self.icons(&mut desk, false)?;
            }
        }
        desk.keep();
        self.changed();
        Ok(())
    }
    fn icons(&self, desk: &mut Desk, there: bool) -> Result<()> {
        for (size, picture) in ICONS {
            let folder = self.data.join(format!("icons/hicolor/{size}x{size}/apps"));
            let path = folder.join(format!("{APP_ID}.png"));
            if !there {
                desk.remove(&path)?;
            } else if fs::read(&path).ok().as_deref() != Some(picture) {
                desk.note(&path);
                write(&path, picture, 0o644)?;
            }
        }
        Ok(())
    }
    /// Desktops of GNOME's family read an index of the entries, which a tool makes. Plasma
    /// notices by itself.
    fn changed(&self) {
        if self.live {
            let applications = self.data.join("applications");
            let _ = run(Command::new("update-desktop-database")
                .arg("-q")
                .arg(applications));
            // Menus look at the time of this folder to notice new icons.
            let icons = self.data.join("icons/hicolor");
            let now = fs::FileTimes::new().set_modified(std::time::SystemTime::now());
            let _ = fs::File::open(icons).and_then(|folder| folder.set_times(now));
        }
    }

    fn mime(&self, types: &[&str]) -> String {
        let named = types.iter().map(|ext| {
            let file = PathBuf::from(format!("a.{ext}"));
            recent::mime(&file)
        });
        named
            .chain(OLD_NAMES)
            .map(|name| format!("{name};"))
            .collect()
    }
    fn files_plan(&self, labels: &FileLabels) -> Result<Plan> {
        let text = format!(
            "[Desktop Entry]\nType=Application\nName=Sumiya\nComment={}\nExec={}\nTryExec={}\n\
             Icon={APP_ID}\nTerminal=false\nNoDisplay=true\nStartupNotify=true\n\
             StartupWMClass={APP_ID}\nInitialPreference=1\nMimeType={}\n{OWNER}={}\n",
            value(&labels.description),
            self.command("%U")?,
            value(self.program()?),
            self.mime(&OPENS),
            value(self.program()?),
        );
        Ok(Plan {
            pieces: vec![Self::piece(self.entry(".Files"), text)],
        })
    }
    /// `Open with` for comics and archives. The default program of a type changes only when
    /// it has none.
    pub fn register_files(&self, labels: &FileLabels) -> Result<()> {
        self.commit(&self.files_plan(labels)?, true)
    }
    pub fn unregister_files(&self) -> Result<()> {
        self.commit(&self.files_plan(&NO_LABELS)?, false)
    }
    pub fn files(&self) -> Registered {
        self.state(self.files_plan(&NO_LABELS))
    }

    fn folders_plan(&self, label: &str) -> Result<Plan> {
        let (label, owner) = (value(label), value(self.program()?));
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Sumiya\nExec={}\nTryExec={owner}\n\
             Icon={APP_ID}\nTerminal=false\nNoDisplay=true\nStartupNotify=true\n\
             StartupWMClass={APP_ID}\nInitialPreference=0\nMimeType=inode/directory;\n\
             {OWNER}={owner}\n",
            self.command("%U")?,
        );
        let dolphin = format!(
            "[Desktop Entry]\nType=Service\nMimeType=inode/directory;\nActions=open;\n\
             X-KDE-Priority=TopLevel\n{OWNER}={owner}\n\n[Desktop Action open]\nName={label}\n\
             Icon={APP_ID}\nExec={}\n",
            self.command("%f")?,
        );
        let nemo = format!(
            "[Nemo Action]\nName={label}\nExec={}\nIcon-Name={APP_ID}\nSelection=s\n\
             Extensions=dir;\nQuote=double\n{OWNER}={owner}\n",
            self.command("%F")?,
        );
        Ok(Plan {
            pieces: vec![
                Self::piece(self.entry(".Folders"), entry),
                Piece {
                    path: self.data.join(format!("kio/servicemenus/{APP_ID}.desktop")),
                    text: dolphin,
                    // Dolphin trusts only entries that can be run.
                    mode: 0o755,
                },
                Self::piece(
                    self.data.join(format!("nemo/actions/{APP_ID}.nemo_action")),
                    nemo,
                ),
            ],
        })
    }
    /// An entry in the menu of folders. `label` is its text.
    pub fn register_folders(&self, label: &str) -> Result<()> {
        let plan = self.folders_plan(label)?;
        self.commit(&plan, true)?;
        // Without a file manager of its own a desktop takes any program that opens
        // folders for the one that does. That must not be a reader of comics.
        let entry = &plan.pieces[0].path;
        let asked = Command::new("xdg-mime")
            .args(["query", "default", "inode/directory"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        if self.live
            && asked.is_ok_and(|answer| {
                let answer = String::from_utf8_lossy(&answer.stdout).trim().to_owned();
                entry.file_name().is_some_and(|name| name == &*answer)
            })
        {
            tracing::info!("no default file manager: Sumiya does not offer itself for folders");
            let text = fs::read_to_string(entry)?;
            let quiet = text.replace("MimeType=inode/directory;\n", "");
            write(entry, quiet.as_bytes(), 0o644)?;
            self.changed();
        }
        Ok(())
    }
    pub fn unregister_folders(&self) -> Result<()> {
        self.commit(&self.folders_plan("")?, false)
    }
    pub fn folders(&self) -> Registered {
        self.state(self.folders_plan(""))
    }

    fn identity_plan(&self, tasks: &[(String, Launch)]) -> Result<Plan> {
        let owner = value(self.program()?);
        let mut text = format!(
            "[Desktop Entry]\nType=Application\nName=Sumiya\nExec={}\nTryExec={owner}\n\
             Icon={APP_ID}\nTerminal=false\nCategories=Graphics;Viewer;\nStartupNotify=true\n\
             StartupWMClass={APP_ID}\nMimeType=x-scheme-handler/{SCHEME};\n{OWNER}={owner}\n",
            self.command("%U")?,
        );
        let tasks: Vec<(&str, String)> = tasks
            .iter()
            .filter_map(|(label, launch)| Some((label.as_str(), launch.link()?)))
            .take(TASKS)
            .collect();
        if !tasks.is_empty() {
            text.push_str("Actions=");
            for at in 0..tasks.len() {
                text.push_str(&format!("task-{at};"));
            }
            text.push('\n');
        }
        for (at, (label, link)) in tasks.iter().enumerate() {
            text.push_str(&format!(
                "\n[Desktop Action task-{at}]\nName={}\nExec={}\n",
                value(label),
                self.command(&quoted(link))?
            ));
        }
        Ok(Plan {
            pieces: vec![Self::piece(self.entry(""), text)],
        })
    }
    /// A place in the menu, which also gives notifications a name and windows their icon,
    /// and `sumiya:` links.
    pub fn register_identity(&self, _: Option<&Path>) -> Result<()> {
        self.commit(&self.identity_plan(&[])?, true)
    }
    pub fn unregister_identity(&self) -> Result<()> {
        self.commit(&self.identity_plan(&[])?, false)
    }
    pub fn identity(&self) -> Registered {
        self.state(self.identity_plan(&[]))
    }
    /// What a right click on the icon offers. Nothing happens before the identity of this
    /// copy is registered, or when nothing changes.
    pub fn set_tasks(&self, tasks: &[(String, Launch)]) -> Result<()> {
        if self.identity() != Registered::Ours {
            return Ok(());
        }
        let plan = self.identity_plan(tasks)?;
        for piece in &plan.pieces {
            if fs::read_to_string(&piece.path)? != piece.text {
                write(&piece.path, piece.text.as_bytes(), piece.mode)?;
                self.changed();
            }
        }
        Ok(())
    }

    fn thumbnails_plan(&self) -> Result<Plan> {
        let owner = value(self.program()?);
        let text = format!(
            "[Thumbnailer Entry]\nTryExec={owner}\nExec={}\nMimeType={}\n{OWNER}={owner}\n",
            self.command("--thumbnail %i %o %s")?,
            self.mime(&COMIC_TYPES),
        );
        let path = format!("thumbnailers/{APP_ID}.thumbnailer");
        Ok(Plan {
            pieces: vec![Self::piece(self.data.join(path), text)],
        })
    }
    /// Covers instead of icons. The program draws them itself, started by the file manager
    /// with `--thumbnail`. One is asked for at once: if it does not come, nothing stays
    /// registered and the error says so.
    pub fn register_thumbnails(&self, _: &Path) -> Result<()> {
        let refused = |why: &'static str| {
            Error::new(ErrorKind::Unsupported, why).key("error-shell-thumbnails")
        };
        // GNOME lets thumbnailers see nothing but `/usr`, themselves included.
        let gnome = std::env::var("XDG_CURRENT_DESKTOP")
            .is_ok_and(|names| names.split(':').any(|name| name == "GNOME"));
        if self.live && gnome && !self.exe.starts_with("/usr") {
            return Err(refused("GNOME runs only thumbnailers below /usr"));
        }
        self.commit(&self.thumbnails_plan()?, true)?;
        if !self.live {
            return Ok(());
        }
        let tried = self.try_cover();
        if tried.is_err() {
            self.commit(&self.thumbnails_plan()?, false)?;
        }
        tried.map_err(|e| {
            tracing::warn!("no cover: {e:#}");
            refused("the thumbnailer made no picture")
        })
    }
    fn try_cover(&self) -> Result<()> {
        const SAMPLE: &[u8] = include_bytes!("../../assets/sample.cbz");
        let folder = tempfile::tempdir()?;
        let (from, to) = (
            folder.path().join("sample.cbz"),
            folder.path().join("cover"),
        );
        fs::write(&from, SAMPLE)?;
        let done = run(Command::new(&self.exe)
            .arg("--thumbnail")
            .args([&from, &to])
            .arg("96"))?;
        ensure!(done, Unsupported, "the thumbnailer failed");
        let made = fs::read(&to)?;
        ensure!(
            made.starts_with(b"\x89PNG"),
            Unsupported,
            "the thumbnailer made something else"
        );
        Ok(())
    }
    pub fn unregister_thumbnails(&self, _: &Path) -> Result<()> {
        self.commit(&self.thumbnails_plan()?, false)
    }
    pub fn thumbnails(&self, _: &Path) -> Registered {
        self.state(self.thumbnails_plan())
    }
}

/// Run a small tool and say whether it went well. One that hangs is ended.
fn run(command: &mut Command) -> Result<bool> {
    const LIMIT: Duration = Duration::from_secs(20);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.success());
        }
        if start.elapsed() > LIMIT {
            child.kill()?;
            child.wait()?;
            return Err(Error::new(ErrorKind::Timeout, "a tool did not end"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

const NO_LABELS: FileLabels = FileLabels {
    kind: String::new(),
    description: String::new(),
};

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::MangaId;

    fn scratch(name: &str) -> (tempfile::TempDir, Shell) {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join(name);
        fs::write(&exe, b"x").unwrap();
        let shell = Shell {
            exe,
            data: dir.path().join("share"),
            live: false,
        };
        (dir, shell)
    }
    fn files_below(folder: &Path) -> usize {
        fs::read_dir(folder).map_or(0, |list| {
            list.flatten()
                .map(|e| {
                    let path = e.path();
                    if path.is_dir() { files_below(&path) } else { 1 }
                })
                .sum()
        })
    }
    fn labels() -> FileLabels {
        FileLabels {
            kind: "Fumetto {}".into(),
            description: "Lettore di \\ fumetti".into(),
        }
    }
    /// The tool every distribution checks its own entries with, where there is one.
    fn valid(entry: &Path) {
        let Ok(told) = Command::new("desktop-file-validate").arg(entry).output() else {
            return;
        };
        let told = String::from_utf8_lossy(&told.stdout).into_owned();
        assert!(!told.contains("error:"), "{told}");
    }

    #[test]
    fn every_plan_goes_in_and_out() {
        let (_dir, shell) = scratch("sumiya \"è\" $HOME 100% \\x");
        let library = shell.exe.clone();
        let state = || {
            [
                shell.identity(),
                shell.files(),
                shell.folders(),
                shell.thumbnails(&library),
            ]
        };
        assert_eq!(state(), [const { Registered::No }; 4]);
        for _ in 0..2 {
            shell.register_identity(None).unwrap();
            shell.register_files(&labels()).unwrap();
            shell.register_folders("Apri con Sumiya").unwrap();
            shell.register_thumbnails(&library).unwrap();
        }
        assert_eq!(state(), [const { Registered::Ours }; 4]);
        for suffix in ["", ".Files", ".Folders"] {
            valid(&shell.entry(suffix));
        }
        let text = fs::read_to_string(shell.entry(".Files")).unwrap();
        // Quoted for a command line, then written as a value.
        assert!(
            text.contains(r#"\\"è\\" \\$HOME 100%% \\\\x" %U"#),
            "{text}"
        );
        assert!(text.contains("application/vnd.comicbook+zip;"));
        assert_eq!(owner(&text), Some(shell.exe.clone()));

        shell.unregister_files().unwrap();
        shell.unregister_files().unwrap();
        shell.unregister_folders().unwrap();
        assert_eq!(files_below(&shell.data.join("icons")), ICONS.len());
        shell.unregister_identity().unwrap();
        shell.unregister_thumbnails(&library).unwrap();
        assert_eq!(state(), [const { Registered::No }; 4]);
        assert_eq!(files_below(&shell.data), 0);
    }
    #[test]
    fn other_copies_are_respected() {
        let (dir, shell) = scratch("sumiya");
        let other = Shell {
            exe: dir.path().join("other"),
            data: shell.data.clone(),
            live: false,
        };
        fs::write(&other.exe, b"x").unwrap();
        other.register_identity(None).unwrap();
        assert_eq!(shell.identity(), Registered::Other(other.exe.clone()));
        for result in [shell.register_identity(None), shell.unregister_identity()] {
            assert_eq!(result.unwrap_err().message_key(), "error-shell-other-copy");
        }
        // A copy that is gone gives way.
        fs::remove_file(&other.exe).unwrap();
        shell.register_identity(None).unwrap();
        assert_eq!(shell.identity(), Registered::Ours);
        // A file under our name without our mark is somebody else's.
        fs::write(shell.entry(".Files"), "[Desktop Entry]\n").unwrap();
        assert!(matches!(shell.files(), Registered::Other(_)));
        assert!(shell.unregister_files().is_err());
    }
    #[test]
    fn a_failure_half_way_changes_nothing() {
        let (_dir, shell) = scratch("sumiya");
        // A file where a folder has to be.
        fs::create_dir_all(&shell.data).unwrap();
        fs::write(shell.data.join("nemo"), b"").unwrap();
        assert!(shell.register_folders("x").is_err());
        assert_eq!(shell.folders(), Registered::No);
        assert_eq!(files_below(&shell.data), 1);
    }
    #[test]
    fn tasks_follow_the_reader() {
        let (_dir, shell) = scratch("sumiya");
        let tasks = [
            ("Riprendi".to_owned(), Launch::Resume),
            ("100% è\nB".to_owned(), Launch::Manga(MangaId(3))),
        ];
        shell.set_tasks(&tasks).unwrap();
        assert_eq!(shell.identity(), Registered::No);
        shell.register_identity(None).unwrap();
        shell.set_tasks(&tasks).unwrap();
        let entry = shell.entry("");
        let text = fs::read_to_string(&entry).unwrap();
        assert!(text.contains("Actions=task-0;task-1;"));
        assert!(text.contains(r"Name=100% è\nB"));
        assert!(text.contains(r#" "sumiya://manga/3""#));
        assert_eq!(shell.identity(), Registered::Ours);
        valid(&entry);
    }
    #[test]
    fn unusable_paths_are_refused() {
        for bad in ["sumiya", "/a\nb/sumiya", "/a=b/sumiya"] {
            let shell = Shell::new(bad);
            assert_eq!(
                shell.register_identity(None).unwrap_err().message_key(),
                "error-shell-path"
            );
            assert_eq!(shell.identity(), Registered::No);
        }
    }
}
