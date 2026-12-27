//! What a worker needs before it can start: the runtime, readable from inside a
//! container, and an archive of prepared classes that halves the time a JVM takes.
use crate::{
    os::{self, Fence, Isolation, Spawn},
    protocol::Setup,
};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};
use sumiya_core::{ContentHash, Context, ErrorKind, Result, ensure};

/// Where the Java runtime and the classes of the extension host are. Located by the
/// caller; in development everything is in the `runtime` folder of the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JvmRuntime {
    /// `jre/bin/server/jvm.dll`, or `jre/lib/server/libjvm.so`.
    pub jvm_dll: PathBuf,
    /// The shim (a folder or a JAR), `apksig.jar`, `compat.jar`, in this order.
    pub classpath: Vec<PathBuf>,
    /// Folders the libraries of the runtime load each other from.
    pub dll_dirs: Vec<PathBuf>,
}
impl JvmRuntime {
    /// `home` is the folder of the runtime, which each system lays out in its own way.
    pub fn new(home: &Path, classpath: Vec<PathBuf>) -> Self {
        let (folder, jvm) = if cfg!(windows) {
            ("bin", "jvm.dll")
        } else {
            ("lib", "libjvm.so")
        };
        let libraries = home.join(folder);
        let server = libraries.join("server");
        Self {
            jvm_dll: server.join(jvm),
            classpath,
            dll_dirs: vec![libraries, server],
        }
    }
    /// The layout `xtask setup` makes and the component keeps.
    pub fn in_folder(root: &Path) -> Self {
        let classpath = ["shim", "apksig.jar", "compat.jar"].map(|n| root.join(n));
        Self::new(&root.join("jre"), classpath.into())
    }
    pub fn is_present(&self) -> bool {
        self.jvm_dll.is_file() && self.classpath.iter().all(|p| p.exists())
    }
}

/// Classes a worker loads until it has shown a few pages, recorded from a real one with
/// `-XX:DumpLoadedClassList`. Names the runtime does not know are skipped.
const CLASSES: &str = include_str!("../java/classes.lst");
const DRAFT: &str = "draft-";
const SHIM: &str = "shim.jar";
const ARCHIVE: &str = "classes.jsa";
const SHARED: &str = "shared";

/// A runtime made ready in a folder of its own, named after everything it is made of.
#[derive(Debug)]
pub(crate) struct Prepared {
    runtime: JvmRuntime,
    pub archiving: crate::pool::Archiving,
    classpath: OsString,
    folder: PathBuf,
}

fn stamp(path: &Path, parts: &mut Vec<Vec<u8>>, depth: u8) -> Result<()> {
    let meta = fs::metadata(path).or_kind(ErrorKind::Component, path.display().to_string())?;
    parts.push(path.as_os_str().as_encoded_bytes().to_vec());
    if meta.is_dir() {
        ensure!(depth < 6, Component, "unexpected folder in the runtime");
        let mut inside: Vec<_> = fs::read_dir(path)?
            .map(|e| Ok(e?.path()))
            .collect::<Result<_>>()?;
        inside.sort();
        return inside.iter().try_for_each(|p| stamp(p, parts, depth + 1));
    }
    let modified = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    parts.push(meta.len().to_le_bytes().to_vec());
    parts.push(modified.as_nanos().to_le_bytes().to_vec());
    Ok(())
}

impl Prepared {
    /// Blocking, and quick once it has been done for this runtime.
    pub fn new(runtime: &JvmRuntime, cache: &Path) -> Result<Self> {
        ensure!(
            runtime.is_present(),
            Component,
            "the Java runtime is not installed"
        );
        let mut parts = vec![CLASSES.as_bytes().to_vec(), OPTIONS.join(" ").into_bytes()];
        stamp(&runtime.jvm_dll, &mut parts, 0)?;
        for entry in &runtime.classpath {
            stamp(entry, &mut parts, 0)?;
        }
        let name = ContentHash::of_parts(parts.iter().map(Vec::as_slice)).to_string();
        let parent = cache.join("jvm");
        let folder = parent.join(&name[..24]);
        if !folder.is_dir() {
            fs::create_dir_all(&parent)?;
            // Made aside and renamed, so a half filled folder is never taken for a whole one.
            let draft = tempfile::Builder::new().prefix(DRAFT).tempdir_in(&parent)?;
            for entry in runtime.classpath.iter().filter(|p| p.is_dir()) {
                pack(entry, &draft.path().join(SHIM))?;
            }
            let mut tries = 0;
            while let Err(e) = fs::rename(draft.path(), &folder) {
                // Another window was first, or a virus scanner is still reading.
                if folder.is_dir() {
                    break;
                }
                tries += 1;
                ensure!(tries < 20, Storage, "preparing the Java runtime: {e}");
                std::thread::sleep(Duration::from_millis(50));
            }
            forget_others(&parent, &folder);
        }
        // Classes can be archived from JAR files only, not from a folder.
        let entries = runtime.classpath.iter().map(|p| {
            if p.is_dir() {
                folder.join(SHIM)
            } else {
                p.clone()
            }
        });
        Ok(Self {
            classpath: std::env::join_paths(entries).or_kind(ErrorKind::Component, "class path")?,
            runtime: runtime.clone(),
            folder,
            archiving: Default::default(),
        })
    }

    /// Let containers read the runtime. Changes access lists of its files once.
    pub fn share(&self) -> Result<()> {
        let done = self.folder.join(SHARED);
        if done.exists() {
            return Ok(());
        }
        os::share_with_workers(&self.places()?)?;
        File::create(done)?;
        Ok(())
    }

    /// Everything a worker reads that does not belong to its package.
    pub fn places(&self) -> Result<Vec<&Path>> {
        let home = self
            .runtime
            .jvm_dll
            .ancestors()
            .nth(3)
            .or_kind(ErrorKind::Component, "unexpected place of the JVM")?;
        let mut paths = vec![home, &self.folder];
        paths.extend(
            self.runtime
                .classpath
                .iter()
                .filter(|p| p.is_file())
                .map(PathBuf::as_path),
        );
        Ok(paths)
    }

    fn archive(&self) -> PathBuf {
        self.folder.join(ARCHIVE)
    }
    pub fn is_archived(&self) -> bool {
        self.archive().is_file()
    }

    pub fn setup(&self, home: &Path, heap_mib: u32, isolation: Isolation, fence: Fence) -> Setup {
        let mut options = self.options(home);
        // So that it can explain why a server on this computer does not answer.
        options.push(format!(
            "-Dsumiya.contained={}",
            isolation == Isolation::Container
        ));
        options.push(format!("-Xmx{heap_mib}m"));
        // For developers: `java/classes.lst` is recorded this way, see `java/README.md`.
        let extra = cfg!(debug_assertions)
            .then(|| std::env::var("SUMIYA_JVM_OPTIONS").ok())
            .flatten();
        if let Some(extra) = extra {
            options.extend(extra.split_whitespace().map(str::to_owned));
        } else if self.is_archived() {
            options.push(format!(
                "-XX:SharedArchiveFile={}",
                self.archive().display()
            ));
            options.push("-Xshare:auto".into());
        }
        Setup {
            jvm_dll: self.runtime.jvm_dll.clone(),
            options,
            home: home.to_owned(),
            fence,
        }
    }
    fn options(&self, home: &Path) -> Vec<String> {
        let mut options: Vec<String> = OPTIONS.map(str::to_owned).into();
        options.extend([
            format!("-Djava.class.path={}", self.classpath.display()),
            format!("-Djava.io.tmpdir={}", home.join("tmp").display()),
            format!("-Duser.home={}", home.display()),
            format!("-XX:ErrorFile={}", home.join("crash.log").display()),
            format!(
                "-Dsuwayomi.tachidesk.config.server.rootDir={}",
                home.display()
            ),
        ]);
        options
    }

    /// Everything a worker finds in its environment. Nothing of the user's is passed on.
    pub fn environment(&self, home: &Path) -> Result<BTreeMap<OsString, OsString>> {
        if !cfg!(windows) {
            let home = home.as_os_str().to_owned();
            let tmp = Path::new(&home).join("tmp").into_os_string();
            return Ok(BTreeMap::from(
                [
                    ("PATH", OsString::from("/usr/bin:/bin")),
                    ("HOME", home),
                    ("TMPDIR", tmp),
                    ("LANG", "C.UTF-8".into()),
                    // The usual way of asking for two addresses at once is one a container
                    // may not use: an address could hide in it.
                    ("RES_OPTIONS", "single-request".into()),
                    // Threads come and go here, and each would keep some memory.
                    ("MALLOC_ARENA_MAX", "2".into()),
                ]
                .map(|(name, value)| (name.into(), value)),
            ));
        }
        let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let mut path = self.runtime.dll_dirs.clone();
        path.push(Path::new(&windows).join("System32"));
        let tmp = home.join("tmp").into_os_string();
        let mut env = BTreeMap::from([
            (
                "PATH".into(),
                std::env::join_paths(path).or_kind(ErrorKind::Component, "library path")?,
            ),
            ("SystemRoot".into(), windows.clone()),
            ("windir".into(), windows),
            ("TEMP".into(), tmp.clone()),
            ("TMP".into(), tmp),
        ]);
        // Windows replaces it for containers, but wants to find it.
        for name in ["LOCALAPPDATA", "SystemDrive", "NUMBER_OF_PROCESSORS"] {
            if let Some(value) = std::env::var_os(name) {
                env.insert(name.into(), value);
            }
        }
        Ok(env)
    }

    /// Prepare the classes. A process of its own does it, in two or three seconds, and
    /// runs no extension code. Blocking.
    pub fn archive_classes(&self, program: &Path, args: &[OsString]) -> Result<()> {
        if self.is_archived() {
            return Ok(());
        }
        // Several windows may do this at the same time. Removed at the end in any case.
        let work = tempfile::Builder::new()
            .prefix("work-")
            .tempdir_in(&self.folder)?;
        let work = work.path();
        let (list, draft) = (work.join("classes.lst"), work.join(ARCHIVE));
        fs::create_dir_all(work.join("tmp"))?;
        fs::write(&list, CLASSES)?;
        {
            let mut options = self.options(work);
            options.push("-Xshare:dump".into());
            options.push(format!("-XX:SharedClassListFile={}", list.display()));
            options.push(format!("-XX:SharedArchiveFile={}", draft.display()));
            const MEMORY: u64 = 2 << 30;
            let setup = Setup {
                jvm_dll: self.runtime.jvm_dll.clone(),
                options,
                home: work.to_owned(),
                fence: Spawn::fence(Isolation::Job, work, Vec::new(), MEMORY),
            };
            let (their_input, mut our_output) = os::pipe()?;
            let (mut our_input, their_output) = os::pipe()?;
            let process = os::spawn(&Spawn {
                program,
                args,
                env: &self.environment(work)?,
                folder: work,
                code: None,
                pipes: [&their_input, &their_output],
                isolation: Isolation::Job,
                container: "",
                memory: MEMORY,
                background: true,
            })?;
            drop((their_input, their_output));
            crate::protocol::write_frame(&mut our_output, &serde_json::to_vec(&setup)?, &[])?;
            // The JVM leaves by itself once the archive is written.
            let code = process.wait(Duration::from_secs(120));
            process.kill();
            let mut said = Vec::new();
            let _ = our_input.read_to_end(&mut said);
            ensure!(
                code == Some(0) && draft.is_file(),
                Worker,
                "the archive was not written ({code:?}) {}",
                String::from_utf8_lossy(&said)
            );
            // The JVM leaves the file read-only.
            let mut rights = fs::metadata(&draft)?.permissions();
            #[cfg(windows)]
            #[expect(clippy::permissions_set_readonly_false, reason = "Windows attribute")]
            rights.set_readonly(false);
            #[cfg(not(windows))]
            std::os::unix::fs::PermissionsExt::set_mode(&mut rights, 0o644);
            fs::set_permissions(&draft, rights)?;
            if let Err(e) = fs::rename(&draft, self.archive()) {
                ensure!(self.is_archived(), Storage, "keeping the archive: {e}");
            }
            Ok(())
        }
    }
}

/// Options that decide what an archive is good for, and the frugal habits of a process
/// that mostly waits for the network.
const OPTIONS: [&str; 14] = [
    "-XX:+UseSerialGC",
    "-XX:TieredStopAtLevel=1",
    "-XX:MinHeapFreeRatio=10",
    "-XX:MaxHeapFreeRatio=30",
    "-XX:ReservedCodeCacheSize=48m",
    "-XX:-UsePerfData",
    "-XX:+DisableAttachMechanism",
    "-XX:+ExitOnOutOfMemoryError",
    "-XX:-CreateCoredumpOnCrash",
    "-Xms24m",
    "-Djava.awt.headless=true",
    "-Dfile.encoding=UTF-8",
    "-Dsuwayomi.tachidesk.config.server.flareSolverrEnabled=false",
    "-Dslf4j.provider=sumiya.Logs",
];

/// Put a folder of classes in a JAR, always with the same bytes.
fn pack(folder: &Path, jar: &Path) -> Result<()> {
    fn add(zip: &mut zip::ZipWriter<File>, root: &Path, folder: &Path) -> Result<()> {
        let mut entries: Vec<_> = fs::read_dir(folder)?
            .map(|e| Ok(e?.path()))
            .collect::<Result<_>>()?;
        entries.sort();
        for path in entries {
            if path.is_dir() {
                add(zip, root, &path)?;
            } else {
                let name = path
                    .strip_prefix(root)
                    .or_kind(ErrorKind::Internal, "class outside of its folder")?
                    .to_string_lossy()
                    .replace('\\', "/");
                let plain = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored);
                zip.start_file(name, plain)
                    .or_kind(ErrorKind::Storage, "packing the shim")?;
                std::io::copy(&mut File::open(&path)?, zip)?;
            }
        }
        Ok(())
    }
    let mut zip = zip::ZipWriter::new(File::create(jar)?);
    add(&mut zip, folder, folder)?;
    zip.finish()
        .or_kind(ErrorKind::Storage, "packing the shim")?
        .sync_all()?;
    Ok(())
}

/// Remove what was prepared for earlier versions, unless it is still in use.
fn forget_others(parent: &Path, keep: &Path) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten().filter(|e| e.path() != keep) {
        // Another window may be working on a draft right now.
        let draft = entry.file_name().to_string_lossy().starts_with(DRAFT);
        let age = entry.metadata().and_then(|m| m.modified()).ok();
        let old = age.and_then(|t| t.elapsed().ok()) > Some(Duration::from_secs(3600));
        if draft && !old {
            continue;
        }
        if let Err(e) = fs::remove_dir_all(entry.path()) {
            tracing::debug!("old Java archive kept: {e}");
        }
    }
}
