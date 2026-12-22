//! The folder `runtime/`, laid out like the parts of the component catalogue.
use crate::root;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};
use sumiya_components::{Catalogue, Components, Fetcher, PLATFORM, Trust};
use sumiya_core::{
    ComponentPhase, Context, Ctl, ErrorKind, Event, Paths, Priority, Result, ensure,
};
use sumiya_exec::{Exec, ExecConfig};

/// The whole Java, for its compiler. On Windows the reduced runtime is made from it as well;
/// for Linux its authors publish one that is small enough.
const JDK: &str = "jdk-21.0.13.1+2";
/// Address, digest and size for each system.
const JDK_FILE: (&str, &str, u64) = match PLATFORM.as_bytes() {
    b"linux-x64" => (
        "https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13.1%2B2/OpenJDK21U-jdk_x64_linux_hotspot_21.0.13.1_2.tar.gz",
        "bb8a93f9ae6e7a693b2b721e85dbeff26ae1a77447985a8d7afcdd9c7cf6222e",
        207869899,
    ),
    b"linux-aarch64" => (
        "https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13.1%2B2/OpenJDK21U-jdk_aarch64_linux_hotspot_21.0.13.1_2.tar.gz",
        "8c72816a6b308842d5ed1f13e5826b69c567da4784f7238d7e800efa71fe54b1",
        206031041,
    ),
    _ => (
        "https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13.1%2B2/OpenJDK21U-jdk_x64_windows_hotspot_21.0.13.1_2.zip",
        "bbebea1469996b276683c9299c227b294f85c847039c82633218186a4ad4fbf2",
        205447663,
    ),
};
/// What extensions and Suwayomi reach. Found by running them, not by `jdeps`: much of it
/// is reflection.
const MODULES: &str = "java.se,jdk.unsupported,jdk.crypto.ec,jdk.zipfs,jdk.charsets,jdk.localedata,jdk.net,jdk.management,jdk.security.auth,jdk.crypto.mscapi,jdk.naming.dns,jdk.httpserver,jdk.jfr,jdk.attach";

pub fn folder() -> Result<PathBuf> {
    Ok(root()?.join("runtime"))
}
pub fn exec() -> Result<Exec> {
    Exec::new(ExecConfig::default())
}
/// The catalogue of the application, with the parts for text.
pub fn catalogue() -> Result<Catalogue> {
    let mut all = Catalogue::built_in()?;
    all.extend(sumiya_ai::components()?)?;
    Ok(all)
}
pub fn run(command: &mut Command) -> Result<()> {
    let name = command.get_program().to_string_lossy().into_owned();
    let status = command
        .status()
        .or_kind(ErrorKind::NotFound, name.clone())?;
    ensure!(status.success(), Internal, "{name}: {status}");
    Ok(())
}
/// Copy a folder over another, by hard link where the disk allows it.
pub fn copy(from: &Path, to: &Path) -> Result<()> {
    if from.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        if to.exists() {
            fs::remove_file(to)?;
        }
        if fs::hard_link(from, to).is_err() {
            fs::copy(from, to)?;
        }
    }
    Ok(())
}

pub fn setup(parts: Vec<String>) -> Result<()> {
    let target = folder()?;
    fs::create_dir_all(&target)?;
    let all = catalogue()?;
    let mut wanted: Vec<String> = vec!["suwayomi".to_owned()];
    if !cfg!(windows) {
        wanted.push("java".to_owned());
    }
    for part in parts {
        if part == "all" {
            let usual =
                |id: &str| !matches!(id, "java" | "bridge" | "cuda" | "cudnn" | "onnxruntime");
            wanted.extend(
                all.parts
                    .iter()
                    .map(|p| p.id.clone())
                    .filter(|id| usual(id)),
            );
        } else {
            ensure!(all.part(&part).is_some(), NotFound, "no part called {part}");
            wanted.push(part);
        }
    }
    wanted.dedup();
    let exec = exec()?;
    // Downloads go through the installer of the application, into a profile of their own
    // that keeps what was fetched for the next time.
    let work = target.join(".setup");
    let installer = Components::with(
        exec.clone(),
        &Paths::single(&work),
        vec![target.clone()],
        Trust::default(),
        all.clone(),
        Fetcher::new()?,
    )?;
    let ctl = Ctl::new(Priority::Visible);
    let heard = exec.bus().subscribe(None);
    for id in wanted {
        if installer.location(&id).is_some() {
            println!("{id}: already here");
            continue;
        }
        println!("{id}: downloading");
        exec.block_on(installer.install(&id, &ctl))?;
        for event in heard.drain() {
            if let Event::Component {
                id,
                phase: ComponentPhase::Ready,
            } = event
            {
                let made = installer
                    .location(&id)
                    .or_kind(ErrorKind::Internal, "installed part")?;
                copy(&made, &target)?;
                println!("{id}: ready");
            }
        }
    }
    java(&exec, &target, &ctl)?;
    shim()?;
    exec.shutdown(std::time::Duration::from_secs(5));
    println!("The development runtime is in {}", target.display());
    Ok(())
}

/// The compiler, and the smaller runtime made from it.
fn java(exec: &Exec, target: &Path, ctl: &Ctl) -> Result<()> {
    let jdk = target.join(JDK);
    if !jdk.is_dir() {
        println!("java: downloading the JDK");
        let (url, sha, size) = JDK_FILE;
        let sha = sha
            .parse()
            .map_err(|_| sumiya_core::Error::new(ErrorKind::Internal, "digest"))?;
        let fetcher = Fetcher::new()?;
        let packed = exec.block_on(fetcher.file(exec, url, sha, size, target, ctl, |_| {}))?;
        // Some files of the JDK are read-only: unpack aside and move it as a whole.
        let aside = tempfile::tempdir_in(target)?;
        if cfg!(windows) {
            zip::ZipArchive::new(fs::File::open(&packed)?)
                .and_then(|mut z| z.extract(aside.path()))
                .or_kind(ErrorKind::Corrupt, "unpacking the JDK")?;
        } else {
            let mut tar = Command::new("tar");
            run(tar.arg("-xzf").arg(&packed).arg("-C").arg(aside.path()))?;
        }
        fs::rename(aside.path().join(JDK), &jdk)?;
    }
    if !cfg!(windows) {
        return Ok(());
    }
    let jre = target.join("jre");
    if !jre.join("bin/server/jvm.dll").is_file() {
        run(Command::new(jdk.join("bin/jlink.exe"))
            .args(["--add-modules", MODULES])
            .args([
                "--no-header-files",
                "--no-man-pages",
                "--strip-debug",
                "--output",
            ])
            .arg(&jre))?;
    }
    Ok(())
}
fn sources(folder: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            sources(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "java") {
            out.push(path);
        }
    }
    Ok(())
}
pub fn shim() -> Result<()> {
    let target = folder()?;
    let out = target.join("shim");
    let mut files = Vec::new();
    sources(&root()?.join("crates/jvm-bridge/java"), &mut files)?;
    files.sort();
    // Classes that are no longer made must not stay behind.
    if out.is_dir() {
        fs::remove_dir_all(&out)?;
    }
    fs::create_dir_all(&out)?;
    let path = std::env::join_paths([target.join("apksig.jar"), target.join("compat.jar")])
        .or_kind(ErrorKind::Invalid, "class path")?;
    let compiler = if cfg!(windows) {
        "bin/javac.exe"
    } else {
        "bin/javac"
    };
    run(Command::new(target.join(JDK).join(compiler))
        .args(["-proc:none", "-encoding", "UTF-8", "-Xlint:none", "-cp"])
        .arg(path)
        .arg("-d")
        .arg(&out)
        .args(&files))?;
    println!("bridge: {} sources compiled", files.len());
    Ok(())
}
/// Shares the installer with whoever only wants to know where things are.
pub fn installed() -> Result<Arc<Components>> {
    let exec = exec()?;
    let aside = folder()?.join(".setup");
    Components::with(
        exec,
        &Paths::single(aside),
        vec![folder()?],
        Trust::default(),
        catalogue()?,
        Fetcher::new()?,
    )
    .map(Arc::new)
}
