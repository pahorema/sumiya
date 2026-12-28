//! An archive as whoever downloads it finds it: another folder, no development runtime, no
//! variables.
use crate::{
    Update, VERSION,
    dist::{self, CHANGELOG, FORBIDDEN, PORTABLE, PROGRAMS, SUMS, Target},
};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{BufReader, Cursor, Read, Seek},
    path::Path,
    process::Command,
};
use sumiya_components::{SecretKey, UpdateArchive, UpdateManifest, UpdateSystem};
use sumiya_core::{ContentHash, Context, Error, ErrorKind, Result, ensure};

fn bad(e: zip::result::ZipError) -> Error {
    Error::from_cause(ErrorKind::Corrupt, e)
}
/// Extract regular files only. The mode in a tar belongs to the target, not this computer.
fn unpack(
    file: impl Read + Seek,
    target: &Target,
    root: &Path,
    full: bool,
) -> Result<BTreeMap<String, u32>> {
    let mut files = BTreeMap::new();
    let mut names = HashSet::new();
    let mut left = 4_u64 << 30;
    let mut take = |name: &str, mode: u32, input: &mut dyn Read| -> Result<()> {
        ensure!(
            files.len() < 100_000 && name.len() <= 4096,
            Integrity,
            "archive too large"
        );
        let name = name
            .strip_prefix("Sumiya/")
            .or_kind(ErrorKind::Integrity, "file outside Sumiya")?;
        let path = root.join(UpdateManifest::file_path(name)?);
        let lower = name.to_ascii_lowercase();
        ensure!(
            !FORBIDDEN.iter().any(|f| lower.ends_with(f)),
            Integrity,
            "{name} does not belong here"
        );
        ensure!(
            !lower.starts_with("data/"),
            Integrity,
            "a profile is in the archive"
        );
        ensure!(
            full || !lower.starts_with("runtime/"),
            Integrity,
            "a runtime in a small archive"
        );
        if target.windows() {
            ensure!(names.insert(lower), Integrity, "{name} appears twice");
        }
        fs::create_dir_all(path.parent().unwrap())?;
        let mut file = fs::File::create_new(&path)?;
        let limit = left.min(if name == SUMS { 16 << 20 } else { 1 << 30 });
        let written = std::io::copy(&mut input.take(limit + 1), &mut file)?;
        ensure!(written <= limit, Integrity, "archive too large");
        left -= written;
        #[cfg(unix)]
        if mode & 0o111 != 0 {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        files.insert(name.to_owned(), mode);
        Ok(())
    };
    if target.windows() {
        let mut zip = zip::ZipArchive::new(file).map_err(bad)?;
        for i in 0..zip.len() {
            let mut item = zip.by_index(i).map_err(bad)?;
            ensure!(item.is_file(), Integrity, "not a file");
            let name = item.name().map_err(bad)?.into_owned();
            take(&name, item.unix_mode().unwrap_or_default(), &mut item)?;
        }
    } else {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
        for entry in tar.entries()? {
            let mut item = entry?;
            ensure!(
                item.header().entry_type().is_file(),
                Integrity,
                "not a file"
            );
            let name = String::from_utf8(item.path_bytes().into_owned())
                .or_kind(ErrorKind::Corrupt, "file name in archive")?;
            take(&name, item.header().mode()?, &mut item)?;
        }
    }
    Ok(files)
}

/// The home folder must be a whole directory name, not the beginning of another.
fn mentions_home(bytes: &[u8], home: &Path) -> bool {
    if home.parent().is_none() {
        return false;
    }
    let separator = |b: &u8| std::path::is_separator(char::from(*b));
    let mut path = home.as_os_str().as_encoded_bytes();
    while path.last().is_some_and(separator) {
        path = &path[..path.len() - 1];
    }
    let same = |(a, b): (&u8, &u8)| a.eq_ignore_ascii_case(b) || (separator(a) && separator(b));
    bytes
        .windows(path.len() + 1)
        .any(|window| separator(&window[path.len()]) && path.iter().zip(window).all(same))
}

fn checked(
    archive: impl Read + Seek,
    target: &Target,
    root: &Path,
    full: bool,
    public: Option<&str>,
) -> Result<BTreeMap<String, u32>> {
    let files = unpack(archive, target, root, full)?;
    let programs = target.programs();
    for needed in target.required() {
        ensure!(files.contains_key(needed), Integrity, "{needed} is missing");
    }
    let list = fs::read_to_string(root.join(SUMS))?;
    let sums: BTreeMap<&str, &str> = list
        .lines()
        .filter_map(|l| l.split_once("  "))
        .map(|(h, n)| (n, h))
        .collect();
    ensure!(
        sums.len() + 1 == files.len() && sums.len() == list.lines().count(),
        Integrity,
        "{} files, {} digests",
        files.len(),
        sums.len()
    );
    let home = std::env::home_dir();
    // Only the names we extracted, never a path taken from the list of digests.
    for (name, mode) in &files {
        if name == SUMS {
            continue;
        }
        let licence = name.starts_with("licenses/");
        if public.is_some() {
            ensure!(
                target.required().any(|required| name == required)
                    || (licence && (name.ends_with(".txt") || name.ends_with(".md"))),
                Integrity,
                "{name} does not belong in an update"
            );
            ensure!(
                mode & 0o111 == 0 || programs.contains(&name.as_str()),
                Integrity,
                "{name} must not be executable"
            );
        }
        let bytes = fs::read(root.join(name))?;
        if licence && public.is_some() {
            ensure!(
                !bytes.contains(&0) && std::str::from_utf8(&bytes).is_ok(),
                Integrity,
                "{name} is not a licence text"
            );
        }
        let digest = ContentHash::of(&bytes).to_string();
        ensure!(
            sums.get(name.as_str()).copied() == Some(digest.as_str()),
            Integrity,
            "{name} changed"
        );
        if name == CHANGELOG && public.is_some() {
            let text = std::str::from_utf8(&bytes).or_kind(ErrorKind::Corrupt, "changelog")?;
            let first = text
                .lines()
                .filter_map(|line| line.strip_prefix("## "))
                .map(str::trim)
                .find(|heading| *heading != "Unreleased");
            ensure!(
                first == Some(VERSION),
                Integrity,
                "expected Sumiya {VERSION} in the changelog"
            );
        }
        if programs.contains(&name.as_str()) {
            ensure!(
                target.windows() || mode & 0o111 == 0o111,
                Integrity,
                "{name} cannot be started"
            );
            if let Some(home) = &home {
                ensure!(
                    !mentions_home(&bytes, home),
                    Integrity,
                    "{name} contains the path of the home folder"
                );
            }
        }
        // Only the application checks for updates. The helper has no release key.
        if name == programs[0]
            && let Some(key) = public
        {
            ensure!(
                bytes.windows(key.len()).any(|part| part == key.as_bytes()),
                Integrity,
                "{name} was not built with this release key"
            );
        }
    }
    Ok(files)
}

pub fn sign(archive: &Path, sha256: ContentHash, update: Update) -> Result<()> {
    let archive = ForSigning::open(archive, sha256)?;
    archive.publish(update, &dist::output()?, &dist::key()?)?;
    Ok(())
}

/// Keep the exact bytes checked against the digest from the build.
pub struct ForSigning {
    target: Target,
    bytes: Vec<u8>,
    sha256: ContentHash,
}

impl ForSigning {
    pub fn open(path: &Path, sha256: ContentHash) -> Result<Self> {
        let (target, full) = Target::archive(path)?;
        ensure!(!full, Invalid, "sign the small archive, not the full one");
        let file = fs::File::open(path)?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.len() <= 512 << 20,
            Invalid,
            "expected a small archive"
        );
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        file.take(meta.len() + 1).read_to_end(&mut bytes)?;
        ensure!(
            ContentHash::of(&bytes) == sha256,
            Integrity,
            "the archive does not match the SHA-256 from the build"
        );
        Ok(Self {
            target,
            bytes,
            sha256,
        })
    }

    pub fn publish(self, update: Update, out: &Path, key: &SecretKey) -> Result<UpdateManifest> {
        let archive = UpdateArchive::new(
            &self.target.archive_name(false),
            self.bytes.len() as u64,
            self.sha256,
        );
        // Never run a downloaded program on the computer that holds the signing key.
        let folder = tempfile::tempdir()?;
        let root = folder.path().join("Sumiya");
        let files = checked(
            Cursor::new(self.bytes),
            &self.target,
            &root,
            false,
            Some(&key.public().to_string()),
        )?;
        // Installed copies that are not portable use the same update.
        fs::remove_file(root.join(PORTABLE))?;
        fs::remove_file(root.join(SUMS))?;
        let system = UpdateSystem::of(&root, archive, |name| {
            !self.target.windows() && files.get(name).is_some_and(|mode| mode & 0o111 != 0)
        })?;
        update.publish(self.target.platform, system, out, key)
    }
}

pub fn verify(archive: &Path) -> Result<()> {
    let (target, full) = Target::archive(archive)?;
    let folder = tempfile::tempdir()?;
    let root = folder.path().join("Sumiya");
    let file = BufReader::new(fs::File::open(archive)?);
    let files = checked(file, &target, &root, full, None)?;
    if target.foreign {
        println!(
            "{}: {} files, checked without running",
            archive.display(),
            files.len()
        );
        return Ok(());
    }
    // It runs, keeps its data beside itself, and answers.
    let run = |args: &[&str]| -> Result<String> {
        let mut command = Command::new(root.join(PROGRAMS[0]));
        for (name, _) in std::env::vars_os() {
            let text = name.to_string_lossy().to_ascii_uppercase();
            if text.starts_with("MANGA_")
                || text.starts_with("SUMIYA_")
                || text.starts_with("CARGO")
            {
                command.env_remove(name);
            }
        }
        let made = command.current_dir(folder.path()).args(args).output()?;
        let said = String::from_utf8_lossy(&made.stdout).into_owned();
        ensure!(
            made.status.success(),
            Internal,
            "sumiya {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&made.stderr)
        );
        Ok(said)
    };
    ensure!(
        run(&["--version"])?.contains(VERSION),
        Integrity,
        "another version"
    );
    let titles: Vec<serde_json::Value> = serde_json::from_str(&run(&["library"])?)?;
    ensure!(titles.is_empty(), Integrity, "the library is not empty");
    ensure!(
        root.join("data/reader.sqlite").is_file(),
        Integrity,
        "the profile is somewhere else"
    );
    let book = root.join("prova.cbz");
    let page = fs::read(crate::root()?.join("crates/app/assets/sumiya-256.png"))?;
    let mut writer = zip::ZipWriter::new(fs::File::create(&book)?);
    writer
        .start_file("1.png", zip::write::SimpleFileOptions::default())
        .map_err(bad)?;
    std::io::Write::write_all(&mut writer, &page)?;
    writer.finish().map_err(bad)?;
    let opened: serde_json::Value =
        serde_json::from_str(&run(&["open", &book.to_string_lossy()])?)?;
    let chapter = opened["chapter"]
        .as_i64()
        .or_kind(ErrorKind::Integrity, "no chapter")?;
    let read: serde_json::Value = serde_json::from_str(&run(&["read", &chapter.to_string()])?)?;
    ensure!(
        read["bytes"].as_u64() == Some(page.len() as u64),
        Integrity,
        "the page is not the one in the book"
    );
    let parts: Vec<serde_json::Value> = serde_json::from_str(&run(&["components"])?)?;
    let here: Vec<&str> = parts
        .iter()
        .filter(|p| p["state"] == "Bundled")
        .filter_map(|p| p["id"].as_str())
        .collect();
    println!(
        "{}: {} files, parts inside: {here:?}",
        archive.display(),
        files.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_home_folders_are_private_too() {
        assert!(mentions_home(
            b"file: /home/ada/src",
            Path::new("/home/ada")
        ));
        assert!(mentions_home(b"/root/.cargo", Path::new("/root/")));
        #[cfg(windows)]
        assert!(mentions_home(
            br"C:/Users/Ada\app",
            Path::new(r"C:\Users\ada")
        ));
    }

    #[test]
    fn another_home_with_the_same_beginning_does_not_count() {
        let path = b"/home/adam/src";
        assert!(!mentions_home(path, Path::new("/home/ada")));
        assert!(!mentions_home(path, Path::new("/")));
        assert!(!mentions_home(path, Path::new("")));
    }
}
