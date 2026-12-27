//! Archives, component packages, update files and checksums. The same sources give the
//! same archives: names are sorted and times are fixed.
use crate::{Update, VERSION, licences, root, runtime, runtime::copy};
use serde::Serialize;
use std::{
    collections::HashSet,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};
use sumiya_components::{
    BRIDGE_VERSION, PLATFORM, Package, PackageList, PublicKey, SecretKey, UpdateManifest,
    pack_folder, pack_update, write_packages,
};
use sumiya_core::{ContentHash, Context, ErrorKind, Result, ensure};

/// Parts of the archive that needs no downloads. The networks for enhancement are only
/// for personal use and stay out; CUDA and cuDNN are large and slower than DirectML.
const INCLUDED: &[&str] = if cfg!(windows) {
    &["java", "suwayomi", "bridge", "directml", "tensorrt-rtx"]
} else {
    &["java", "suwayomi", "bridge", "onnxruntime", "webgpu"]
};
/// What gets built, and what comes of it. The program that draws covers in Explorer and the
/// one with the window for sites are separate where the system wants them so.
pub const PACKAGES: [&str; 2] = if cfg!(windows) {
    ["sumiya", "sumiya-thumbnails"]
} else {
    LINUX
};
const WINDOWS: [&str; 2] = ["sumiya.exe", "sumiya_thumbnails.dll"];
const LINUX: [&str; 2] = ["sumiya", "sumiya-webview"];
pub const PROGRAMS: [&str; 2] = if cfg!(windows) { WINDOWS } else { LINUX };
pub const CHANGELOG: &str = "CHANGELOG.md";
pub const PORTABLE: &str = "portable.flag";
pub const SUMS: &str = "SHA256SUMS";
const CRATES: &str = "licenses/CRATES.txt";
/// Who an archive is for: the computer it is made on, or on Linux one with another processor.
pub struct Target {
    pub triple: &'static str,
    pub platform: &'static str,
    /// Another one than this computer.
    pub foreign: bool,
}
impl Target {
    fn all() -> impl Iterator<Item = Self> {
        [
            ("x86_64-pc-windows-msvc", "win-x64"),
            ("x86_64-unknown-linux-gnu", "linux-x64"),
            ("aarch64-unknown-linux-gnu", "linux-aarch64"),
        ]
        .into_iter()
        .map(|(triple, platform)| Self {
            triple,
            platform,
            foreign: platform != PLATFORM,
        })
    }

    pub fn new(triple: Option<&str>) -> Result<Self> {
        Self::all()
            .find(|t| {
                t.windows() == cfg!(windows)
                    && triple.map_or(!t.foreign, |wanted| t.triple == wanted)
            })
            .or_kind(ErrorKind::Unsupported, "target")
    }

    pub fn windows(&self) -> bool {
        self.platform == "win-x64"
    }

    pub fn programs(&self) -> [&'static str; 2] {
        if self.windows() { WINDOWS } else { LINUX }
    }

    fn documents(&self) -> [(&'static str, &'static str); 4] {
        let readme = if self.windows() {
            "docs/README.txt"
        } else {
            "docs/README-linux.txt"
        };
        [
            (readme, "README.txt"),
            ("LICENSE", "licenses/LICENSE.txt"),
            ("THIRD_PARTY_NOTICES.md", "licenses/COMPONENTS.md"),
            (CHANGELOG, CHANGELOG),
        ]
    }

    /// The files in every archive, besides the individual licence texts.
    pub fn required(&self) -> impl Iterator<Item = &'static str> {
        self.programs()
            .into_iter()
            .chain(self.documents().map(|(_, name)| name))
            .chain([CRATES, PORTABLE, SUMS])
    }

    fn archive_name(&self, full: bool) -> String {
        let ending = if self.windows() { "zip" } else { "tar.gz" };
        let kind = if full { "-full" } else { "" };
        format!("Sumiya-{VERSION}-{}{kind}.{ending}", self.platform)
    }

    pub fn archive(path: &Path) -> Result<(Self, bool)> {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        Self::all()
            .find_map(|target| {
                let full = name == target.archive_name(true);
                (full || name == target.archive_name(false)).then_some((target, full))
            })
            .or_kind(
                ErrorKind::Invalid,
                format!("expected a Windows or Linux archive of Sumiya {VERSION}"),
            )
    }
}
/// Names that have no business in an archive.
pub const FORBIDDEN: [&str; 10] = [
    ".pdb",
    ".lib",
    ".sqlite",
    ".sqlite-wal",
    ".apk",
    ".onnx",
    ".log",
    ".jsonl",
    ".key",
    ".tachibk",
];

fn key_file() -> Result<PathBuf> {
    Ok(root()?.join(".secrets/release.key"))
}
pub fn make_key() -> Result<()> {
    let file = key_file()?;
    ensure!(
        !file.exists(),
        Conflict,
        "{} exists already",
        file.display()
    );
    fs::create_dir_all(
        file.parent()
            .or_kind(ErrorKind::Internal, "folder of the key")?,
    )?;
    let key = SecretKey::generate()?;
    fs::write(&file, key.to_text())?;
    println!("public key: {}", key.public());
    println!(
        "Whoever has {} can publish updates. Keep a copy somewhere safe.",
        file.display()
    );
    Ok(())
}
/// From `SUMIYA_SIGNING_KEY`, or from the file made by `xtask key`.
pub fn key() -> Result<SecretKey> {
    match env::var("SUMIYA_SIGNING_KEY") {
        Ok(text) => text.parse(),
        Err(_) => fs::read_to_string(key_file()?)
            .or_kind(ErrorKind::NotFound, "no key: run `cargo xtask key` once")?
            .parse(),
    }
}
/// Rust writes the place of the sources into its messages: whoever downloads the program
/// has no use for the folders of this computer.
pub fn nameless(root: &Path) -> Result<String> {
    let cargo = match env::var_os("CARGO_HOME") {
        Some(folder) => PathBuf::from(folder),
        None => env::home_dir()
            .or_kind(ErrorKind::NotFound, "home folder")?
            .join(".cargo"),
    };
    let flags = [(cargo.as_path(), "cargo"), (root, "sumiya")]
        .map(|(from, to)| format!("--remap-path-prefix={}={to}", from.display()));
    Ok(flags.join("\u{1f}"))
}
pub fn output() -> Result<PathBuf> {
    Ok(root()?.join("dist"))
}
pub fn target_dir(root: &Path) -> PathBuf {
    match env::var_os("CARGO_TARGET_DIR") {
        Some(folder) => PathBuf::from(folder),
        None => root.join("target"),
    }
}
fn empty(folder: &Path) -> Result<()> {
    if folder.exists() {
        fs::remove_dir_all(folder)?;
    }
    Ok(fs::create_dir_all(folder)?)
}

/// Java comes with a few libraries for linking against it, which nobody needs to run it.
fn only_to_run(folder: &Path) -> Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            only_to_run(&path)?;
        } else if path.extension().is_some_and(|e| e == "lib") {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

pub fn components(previous: &Path) -> Result<()> {
    let (key, runtime, out) = (key()?, runtime::folder()?, output()?.join("components"));
    let mut packages = PackageList::published(previous, &key.public())?.packages;
    ensure!(
        !packages.is_empty(),
        Invalid,
        "the previous package list is empty"
    );
    let catalogue = runtime::catalogue()?;
    if out.exists() {
        ensure!(
            !previous.canonicalize()?.starts_with(out.canonicalize()?),
            Invalid,
            "keep the previous package list outside dist/components"
        );
    }
    empty(&out)?;
    // On Linux Java comes straight from its authors.
    let made: &[(&str, &str)] = if cfg!(windows) {
        &[("java", "jre"), ("bridge", "shim")]
    } else {
        &[("bridge", "shim")]
    };
    for &(id, folder) in made {
        let part = catalogue.part(id).or_kind(ErrorKind::Internal, "part")?;
        // Never replace a file an installed reader can still be downloading.
        if packages
            .iter()
            .any(|p| p.id == id && p.version == part.version)
        {
            continue;
        }
        if id == "bridge" {
            check_bridge(&runtime, &part.version)?;
        }
        let stage = tempfile::tempdir_in(output()?)?;
        copy(&runtime.join(folder), &stage.path().join(folder))?;
        only_to_run(&stage.path().join(folder))?;
        add_package(&mut packages, id, &part.version, stage.path(), &out)?;
    }
    write_packages(packages, &out, &key)
}

fn check_bridge(runtime: &Path, version: &str) -> Result<()> {
    ensure!(
        fs::read(runtime.join(BRIDGE_VERSION)).is_ok_and(|v| v == version.as_bytes()),
        Invalid,
        "run cargo xtask shim to build bridge {version}"
    );
    Ok(())
}

fn add_package(
    packages: &mut Vec<Package>,
    id: &str,
    version: &str,
    folder: &Path,
    out: &Path,
) -> Result<()> {
    // The name of the file cannot have a plus, the version keeps it.
    let mut package = pack_folder(id, &version.replace('+', "_"), folder, out)?;
    ensure!(
        !packages.iter().any(|p| p.file == package.file),
        Conflict,
        "{} is already published",
        package.file
    );
    package.version = version.to_owned();
    println!("{}: {} bytes", package.file, package.size);
    packages.push(package);
    Ok(())
}

/// A file of an archive: where it is and what it is called there.
type Entry = (String, PathBuf);
/// Keep the paths for desktop archives and read the files for the Android JAR.
pub fn below<T>(
    folder: &Path,
    prefix: &str,
    out: &mut Vec<(String, T)>,
    take: fn(PathBuf) -> std::io::Result<T>,
) -> Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            below(&entry.path(), &format!("{name}/"), out, take)?;
        } else {
            out.push((name, take(entry.path())?));
        }
    }
    Ok(())
}
fn entries(folder: &Path) -> Result<Vec<Entry>> {
    let mut files = Vec::new();
    below(folder, "", &mut files, Ok)?;
    files.sort();
    for (name, _) in &files {
        let lower = name.to_ascii_lowercase();
        ensure!(
            !FORBIDDEN.iter().any(|f| lower.ends_with(f)),
            Integrity,
            "{name} does not belong in an archive"
        );
    }
    Ok(files)
}
/// Made by nobody at no time, with programs marked as such.
#[cfg(not(windows))]
fn write_archive(folder: &Path, target: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let file = std::io::BufWriter::new(fs::File::create(target)?);
    let packed = flate2::GzBuilder::new().write(file, flate2::Compression::best());
    let mut tar = tar::Builder::new(packed);
    for (name, path) in entries(folder)? {
        let about = path.metadata()?;
        let program = about.permissions().mode() & 0o111 != 0;
        let mut header = tar::Header::new_gnu();
        header.set_size(about.len());
        header.set_mode(if program { 0o755 } else { 0o644 });
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        tar.append_data(&mut header, name, fs::File::open(path)?)?;
    }
    Ok(tar.into_inner()?.finish()?.flush()?)
}
#[cfg(windows)]
use write_zip as write_archive;
#[cfg(any(windows, test))]
fn write_zip(folder: &Path, target: &Path) -> Result<()> {
    let files = entries(folder)?;
    let bad = |e: zip::result::ZipError| sumiya_core::Error::from_cause(ErrorKind::Storage, e);
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(fs::File::create(target)?));
    let when = zip::DateTime::default();
    for (name, path) in files {
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .compression_level(Some(9))
            .last_modified_time(when)
            .large_file(path.metadata()?.len() > u64::from(u32::MAX));
        zip.start_file(name, options).map_err(bad)?;
        std::io::copy(&mut fs::File::open(path)?, &mut zip)?;
    }
    Ok(zip.finish().map_err(bad)?.flush()?)
}
fn hash(path: &Path) -> Result<ContentHash> {
    Ok(ContentHash::of(&fs::read(path)?))
}
fn checksums(folder: &Path, skip: &str) -> Result<String> {
    let mut files = Vec::new();
    below(folder, "", &mut files, Ok)?;
    files.sort();
    let mut text = String::new();
    for (name, path) in files.into_iter().filter(|(n, _)| n != skip) {
        text.push_str(&format!("{}  {name}\n", hash(&path)?));
    }
    Ok(text)
}

#[derive(Serialize)]
struct Published {
    name: String,
    size: u64,
    sha256: ContentHash,
}

impl Update {
    pub fn write(
        self,
        platform: &str,
        folder: &Path,
        out: &Path,
        key: &SecretKey,
    ) -> Result<UpdateManifest> {
        self.publish(platform, folder, out, key, None)
    }

    pub fn publish(
        self,
        platform: &str,
        folder: &Path,
        out: &Path,
        key: &SecretKey,
        archived_programs: Option<&HashSet<String>>,
    ) -> Result<UpdateManifest> {
        let version = VERSION.parse().or_kind(ErrorKind::Internal, "version")?;
        let notes = self.notes.map(fs::read_to_string).transpose()?;
        let earlier = if let Some(path) = self.previous {
            let old = UpdateManifest::published(platform, &path, &key.public())?;
            ensure!(
                old.version < version,
                Invalid,
                "the previous release must be older than {VERSION}"
            );
            Some(old)
        } else {
            eprintln!("No --previous FILE given: this update will remove no files.");
            None
        };
        if let Some(programs) = archived_programs {
            return UpdateManifest::pack(
                platform,
                folder,
                version,
                notes,
                earlier.as_ref(),
                out,
                key,
                |name, _| Ok(programs.contains(name)),
            );
        }
        // The previous manifest may itself be in the output folder. Other targets
        // put their files beside those of this computer, named after their content.
        if platform == PLATFORM {
            empty(out)?;
        }
        pack_update(platform, folder, version, notes, earlier.as_ref(), out, key)
    }
}

pub fn dist(
    full: bool,
    update: Update,
    no_build: bool,
    public_key: Option<PublicKey>,
    target: &Target,
) -> Result<()> {
    let (root, out) = (root()?, output()?);
    let (public, signing) = match public_key {
        Some(public) => (public, None),
        None => {
            let key = key()?;
            (key.public(), Some(key))
        }
    };
    ensure!(
        !(full && target.foreign),
        Unsupported,
        "the full archive needs the parts of the same system: run it there"
    );
    let (platform, mut build) = (target.platform, vec!["build", "--release", "--locked"]);
    if target.foreign {
        build.extend(["--target", target.triple]);
    }
    if !no_build {
        runtime::run(
            Command::new(env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
                .current_dir(&root)
                .env("SUMIYA_PUBLIC_KEY", public.to_string())
                .env("CARGO_ENCODED_RUSTFLAGS", nameless(&root)?)
                .args(build)
                .args(PACKAGES.map(|name| format!("--package={name}"))),
        )?;
    }
    fs::create_dir_all(&out)?;
    let stage = tempfile::tempdir_in(&out)?;
    let base = stage.path().join("Sumiya");
    fs::create_dir_all(&base)?;
    let built = target_dir(&root);
    let built = if target.foreign {
        built.join(target.triple).join("release")
    } else {
        built.join("release")
    };
    for file in target.programs() {
        copy(&built.join(file), &base.join(file))?;
    }
    for (from, to) in target.documents() {
        copy(&root.join(from), &base.join(to))?;
    }
    copy(&root.join("docs/licenses"), &base.join("licenses"))?;
    licences::write(&base.join(CRATES), target)?;

    // What an installed copy updates to: the same files, without the mark of the portable
    // version, so that both kinds can use them.
    if let Some(key) = signing {
        update.write(platform, &base, &out.join("update"), &key)?;
    }

    fs::write(base.join(PORTABLE), "")?;
    fs::write(base.join(SUMS), checksums(&base, SUMS)?)?;
    let small = out.join(target.archive_name(false));
    write_archive(stage.path(), &small)?;
    let mut archives = vec![small];
    if full {
        let parts = runtime::installed()?;
        for &id in INCLUDED {
            let part = parts
                .catalogue()
                .part(id)
                .or_kind(ErrorKind::Internal, "part")?;
            ensure!(part.licence.bundle, Integrity, "{id} may not be handed on");
            let from = parts
                .location(id)
                .or_kind(ErrorKind::NotFound, format!("{id}: run xtask setup"))?;
            let to = base.join("runtime");
            match id {
                "java" => {
                    copy(&from.join("jre"), &to.join("jre"))?;
                    only_to_run(&to.join("jre"))?;
                }
                "bridge" => {
                    check_bridge(&from, &part.version)?;
                    copy(&from.join("shim"), &to.join("shim"))?;
                }
                _ => {
                    for take in part.files.iter().flat_map(|f| &f.take) {
                        copy(&from.join(&take.to), &to.join(&take.to))?;
                    }
                }
            }
        }
        fs::write(base.join(SUMS), checksums(&base, SUMS)?)?;
        let large = out.join(target.archive_name(true));
        write_archive(stage.path(), &large)?;
        archives.push(large);
    }
    publish(platform, &archives)
}

/// Sizes and digests of what goes into a release.
pub fn publish(platform: &str, archives: &[PathBuf]) -> Result<()> {
    let out = output()?;
    let mut list = Vec::new();
    let mut sums = String::new();
    for path in archives {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let sha256 = hash(path)?;
        println!("{name}: {} bytes", path.metadata()?.len());
        sums.push_str(&format!("{sha256}  {name}\n"));
        list.push(Published {
            name,
            size: path.metadata()?.len(),
            sha256,
        });
    }
    // A release has the files of every system side by side.
    let of = if platform == "win-x64" {
        String::new()
    } else {
        format!("-{platform}")
    };
    fs::write(out.join(format!("SHA256SUMS{of}.txt")), sums)?;
    fs::write(
        out.join(format!("manifest{of}.json")),
        serde_json::to_vec_pretty(&serde_json::json!({ "version": VERSION, "files": list }))?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stage(folder: &Path, target: &Target, key: &SecretKey) -> PathBuf {
        let root = folder.join("Sumiya");
        fs::create_dir_all(root.join("licenses")).unwrap();
        fs::write(root.join("README.txt"), "read me").unwrap();
        fs::write(
            root.join("CHANGELOG.md"),
            format!("# Changelog\n## Unreleased\n### Reading\n## {VERSION}\n"),
        )
        .unwrap();
        fs::write(root.join("licenses/LICENSE.txt"), "licence").unwrap();
        fs::write(root.join("licenses/COMPONENTS.md"), "components").unwrap();
        fs::write(root.join("licenses/CRATES.txt"), "crates").unwrap();
        fs::write(root.join("licenses/another.txt"), "another licence").unwrap();
        let [app, helper] = target.programs();
        fs::write(root.join(app), format!("application: {}.", key.public())).unwrap();
        fs::write(root.join(helper), "helper").unwrap();
        #[cfg(unix)]
        if !target.windows() {
            use std::os::unix::fs::PermissionsExt;
            for program in target.programs() {
                fs::set_permissions(root.join(program), fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        root
    }

    fn sign_to(
        archive: &Path,
        update: Update,
        out: &Path,
        key: &SecretKey,
    ) -> Result<UpdateManifest> {
        crate::verify::ForSigning::open(archive, hash(archive)?)?.publish(update, out, key)
    }

    fn portable(root: &Path) {
        fs::write(root.join("portable.flag"), "").unwrap();
        fs::write(
            root.join("SHA256SUMS"),
            checksums(root, "SHA256SUMS").unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn signing_each_small_archive_gives_the_same_update_as_the_folder() {
        let folder = tempfile::tempdir().unwrap();
        let out = folder.path().join("update");
        fs::create_dir(&out).unwrap();
        fs::write(out.join("other-target"), "kept").unwrap();
        let key = SecretKey::generate().unwrap();
        let notes = folder.path().join("notes");
        fs::write(&notes, "new release").unwrap();
        for target in Target::all().filter(|t| t.windows() || cfg!(unix)) {
            let from = tempfile::tempdir().unwrap();
            let root = stage(from.path(), &target, &key);
            let name = if target.windows() {
                "update.json".into()
            } else {
                format!("update-{}.json", target.platform)
            };
            let old = tempfile::tempdir().unwrap();
            let before = old.path().join("app");
            fs::create_dir(&before).unwrap();
            fs::write(before.join("retired"), "gone").unwrap();
            pack_update(
                target.platform,
                &before,
                "0.1.0".parse().unwrap(),
                None,
                None,
                old.path(),
                &key,
            )
            .unwrap();
            let options = || Update {
                notes: Some(notes.clone()),
                previous: Some(old.path().join(&name)),
            };
            let direct = folder.path().join("direct");
            let expected = options()
                .write(target.platform, &root, &direct, &key)
                .unwrap();
            portable(&root);
            let archive = folder.path().join(target.archive_name(false));
            if target.windows() {
                write_zip(from.path(), &archive).unwrap();
            } else {
                write_archive(from.path(), &archive).unwrap();
            }
            sign_to(&archive, options(), &out, &key).unwrap();
            let signed =
                UpdateManifest::published(target.platform, &out.join(name), &key.public()).unwrap();
            assert_eq!(signed.files, expected.files);
            assert_eq!(signed.remove, ["retired"]);
            assert_eq!(signed.notes.as_deref(), Some("new release"));
            for file in signed.files {
                assert!(!matches!(
                    file.path.as_str(),
                    "portable.flag" | "SHA256SUMS"
                ));
                assert_eq!(
                    file.program,
                    !target.windows() && target.programs().contains(&file.path.as_str())
                );
                assert_eq!(
                    fs::read(out.join(file.sha256.to_string())).unwrap(),
                    fs::read(root.join(file.path)).unwrap()
                );
            }
        }
        assert_eq!(fs::read(out.join("other-target")).unwrap(), b"kept");
    }

    #[test]
    fn signing_refuses_a_full_archive_another_version_or_an_android_package() {
        let folder = tempfile::tempdir().unwrap();
        let from = tempfile::tempdir().unwrap();
        let target = Target::all().find(Target::windows).unwrap();
        let key = SecretKey::generate().unwrap();
        let root = stage(from.path(), &target, &key);
        portable(&root);
        let out = folder.path().join("update");
        let sign = |path: &Path| {
            sign_to(
                path,
                Update {
                    notes: None,
                    previous: None,
                },
                &out,
                &key,
            )
        };
        for name in [
            target.archive_name(true),
            "Sumiya-0.1.0-win-x64.zip".into(),
            format!("Sumiya-{VERSION}-android-arm64.apk"),
        ] {
            let archive = folder.path().join(name);
            write_zip(from.path(), &archive).unwrap();
            assert_eq!(sign(&archive).unwrap_err().kind(), ErrorKind::Invalid);
        }
        // Renaming a full archive does not make it an application update.
        fs::create_dir(root.join("runtime")).unwrap();
        fs::write(root.join("runtime/extra"), "bundled").unwrap();
        portable(&root);
        let archive = folder.path().join(target.archive_name(false));
        write_zip(from.path(), &archive).unwrap();
        assert_eq!(sign(&archive).unwrap_err().kind(), ErrorKind::Integrity);
        assert!(!out.exists());
    }

    #[test]
    fn signing_requires_the_applications_own_key_and_the_listed_bytes() {
        let folder = tempfile::tempdir().unwrap();
        let from = tempfile::tempdir().unwrap();
        let target = Target::all().find(Target::windows).unwrap();
        let key = SecretKey::generate().unwrap();
        let other = SecretKey::generate().unwrap();
        let root = stage(from.path(), &target, &key);
        fs::write(root.join("README.txt"), other.public().to_string()).unwrap();
        portable(&root);
        let archive = folder.path().join(target.archive_name(false));
        let out = folder.path().join("update");
        let sign = |key| {
            sign_to(
                &archive,
                Update {
                    notes: None,
                    previous: None,
                },
                &out,
                key,
            )
        };
        write_zip(from.path(), &archive).unwrap();
        assert_eq!(sign(&other).unwrap_err().kind(), ErrorKind::Integrity);
        fs::write(root.join("README.txt"), "changed").unwrap();
        write_zip(from.path(), &archive).unwrap();
        assert_eq!(sign(&key).unwrap_err().kind(), ErrorKind::Integrity);
        assert!(!out.exists());
    }

    #[test]
    fn publishing_a_bridge_preserves_earlier_readers_exact_package() {
        use clap::Parser;
        let missing = crate::Cli::try_parse_from(["xtask", "components"])
            .err()
            .unwrap();
        assert_eq!(
            missing.kind(),
            clap::error::ErrorKind::MissingRequiredArgument
        );
        let (source, old, out) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        let key = SecretKey::generate().unwrap();
        let file = source.path().join("Host.class");
        fs::write(&file, "old").unwrap();
        let earlier = pack_folder("bridge", "0.3.0", source.path(), old.path()).unwrap();
        write_packages(vec![earlier.clone()], old.path(), &key).unwrap();
        let previous = old.path().join("packages.json");
        let mut packages = PackageList::published(&previous, &key.public())
            .unwrap()
            .packages;
        fs::write(&file, "new").unwrap();
        add_package(&mut packages, "bridge", "0.4.0", source.path(), out.path()).unwrap();
        write_packages(packages, out.path(), &key).unwrap();
        let signed =
            PackageList::published(&out.path().join("packages.json"), &key.public()).unwrap();
        assert_eq!(
            signed.clone().into_package("bridge", "0.3.0"),
            Some(earlier)
        );
        let current = signed.into_package("bridge", "0.4.0").unwrap();
        assert_eq!(
            hash(&out.path().join(current.file)).unwrap(),
            current.sha256
        );
        fs::write(&previous, "{}").unwrap();
        assert_eq!(
            PackageList::published(&previous, &key.public())
                .unwrap_err()
                .kind(),
            ErrorKind::Integrity
        );
    }

    #[test]
    fn signing_requires_the_digest_even_when_the_inner_checksums_match() {
        use clap::Parser;
        let args = ["xtask", "sign", "archive.zip"];
        let error = crate::Cli::try_parse_from(args).err().unwrap();
        assert_eq!(
            error.kind(),
            clap::error::ErrorKind::MissingRequiredArgument
        );

        let folder = tempfile::tempdir().unwrap();
        let from = tempfile::tempdir().unwrap();
        let target = Target::all().find(Target::windows).unwrap();
        let key = SecretKey::generate().unwrap();
        let root = stage(from.path(), &target, &key);
        portable(&root);
        let archive = folder.path().join(target.archive_name(false));
        write_zip(from.path(), &archive).unwrap();
        let digest = hash(&archive).unwrap();
        let approved = crate::verify::ForSigning::open(&archive, digest).unwrap();

        // Both the replacement and its own list of digests agree.
        fs::write(root.join("sumiya_thumbnails.dll"), "replacement").unwrap();
        portable(&root);
        write_zip(from.path(), &archive).unwrap();
        let error = crate::verify::ForSigning::open(&archive, digest)
            .err()
            .unwrap();
        assert_eq!(error.kind(), ErrorKind::Integrity);

        let update = Update {
            notes: None,
            previous: None,
        };
        let signed = approved
            .publish(update, &folder.path().join("update"), &key)
            .unwrap();
        let helper = signed
            .files
            .iter()
            .find(|f| f.path == "sumiya_thumbnails.dll")
            .unwrap();
        assert_eq!(helper.sha256, ContentHash::of(b"helper"));
    }

    fn altered(change: impl FnOnce(&Path)) -> Result<UpdateManifest> {
        let folder = tempfile::tempdir().unwrap();
        let from = tempfile::tempdir().unwrap();
        let target = Target::all().find(Target::windows).unwrap();
        let key = SecretKey::generate().unwrap();
        let root = stage(from.path(), &target, &key);
        change(&root);
        portable(&root);
        let archive = folder.path().join(target.archive_name(false));
        write_zip(from.path(), &archive).unwrap();
        sign_to(
            &archive,
            Update {
                notes: None,
                previous: None,
            },
            &folder.path().join("update"),
            &key,
        )
    }

    #[test]
    fn signing_requires_the_whole_application_and_its_notices() {
        for name in [
            "sumiya.exe",
            "sumiya_thumbnails.dll",
            "README.txt",
            "CHANGELOG.md",
            "licenses/LICENSE.txt",
            "licenses/COMPONENTS.md",
            "licenses/CRATES.txt",
        ] {
            let error = altered(|root| fs::remove_file(root.join(name)).unwrap()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Integrity, "{name}");
        }
    }

    #[test]
    fn only_licence_texts_can_be_added_to_a_release() {
        for (name, bytes) in [
            ("extra.dll", &b"extra"[..]),
            ("extra.txt", b"extra"),
            ("licenses/extra.dll", b"extra"),
            ("licenses/program.md", b"MZ\0binary"),
            ("licenses/bad.txt", b"\xff"),
        ] {
            let error = altered(|root| fs::write(root.join(name), bytes).unwrap()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Integrity, "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_licence_cannot_be_an_executable_script() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let from = tempfile::tempdir().unwrap();
        let target = Target::new(None).unwrap();
        let key = SecretKey::generate().unwrap();
        let root = stage(from.path(), &target, &key);
        let licence = root.join("licenses/another.txt");
        fs::set_permissions(licence, fs::Permissions::from_mode(0o755)).unwrap();
        portable(&root);
        let archive = folder.path().join(target.archive_name(false));
        write_archive(from.path(), &archive).unwrap();
        let update = Update {
            notes: None,
            previous: None,
        };
        let error = sign_to(&archive, update, &folder.path().join("update"), &key).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Integrity);
    }

    #[test]
    fn renaming_an_older_archive_does_not_make_it_the_current_release() {
        let error = altered(|root| {
            let text = format!("# Changelog\n## Unreleased\n## 0.1.0\n## {VERSION}\n");
            fs::write(root.join("CHANGELOG.md"), text).unwrap();
        })
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Integrity);
    }

    #[test]
    fn only_a_signed_previous_release_can_remove_old_files() {
        let folder = tempfile::tempdir().unwrap();
        let base = folder.path().join("app");
        let out = folder.path().join("update");
        fs::create_dir(&base).unwrap();
        fs::write(base.join("sumiya"), "old").unwrap();
        fs::write(base.join("retired"), "unused").unwrap();
        let key = SecretKey::generate().unwrap();
        let platform = "linux-x64";
        pack_update(
            platform,
            &base,
            "0.1.0".parse().unwrap(),
            None,
            None,
            &out,
            &key,
        )
        .unwrap();
        fs::write(base.join("sumiya"), "new").unwrap();
        fs::remove_file(base.join("retired")).unwrap();
        let publish = |key| {
            Update {
                notes: None,
                previous: Some(out.join("update-linux-x64.json")),
            }
            .write(platform, &base, &out, key)
        };
        let other = SecretKey::generate().unwrap();
        assert_eq!(publish(&other).unwrap_err().kind(), ErrorKind::Integrity);
        let manifest = publish(&key).unwrap();
        assert_eq!(manifest.remove, ["retired"]);
    }

    #[test]
    fn archives_repeat_and_refuse_private_files() {
        let folder = tempfile::tempdir().unwrap();
        let from = folder.path().join("from");
        fs::create_dir_all(from.join("b")).unwrap();
        fs::write(from.join("b/two.txt"), "2").unwrap();
        fs::write(from.join("one.txt"), "1").unwrap();
        let (a, b) = (folder.path().join("a"), folder.path().join("b"));
        write_archive(&from, &a).unwrap();
        // Written again later, and with other times on the files.
        fs::write(from.join("one.txt"), "1").unwrap();
        write_archive(&from, &b).unwrap();
        assert_eq!(fs::read(&a).unwrap(), fs::read(&b).unwrap());
        fs::write(from.join("reader.sqlite"), "x").unwrap();
        assert!(write_archive(&from, &b).is_err());
    }
}
