//! Archives, component packages, update files and checksums. The same sources give the
//! same archives: names are sorted and times are fixed.
use crate::{VERSION, licences, root, runtime, runtime::copy};
use serde::Serialize;
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};
use sumiya_components::{SecretKey, pack_folder, pack_update, write_packages};
use sumiya_core::{ContentHash, Context, Error, ErrorKind, Result, ensure};

/// Parts of the archive that needs no downloads. The networks for enhancement are only
/// for personal use and stay out; CUDA and cuDNN are large and slower than DirectML.
const INCLUDED: [&str; 5] = ["java", "suwayomi", "bridge", "directml", "tensorrt-rtx"];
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
fn key() -> Result<SecretKey> {
    match env::var("SUMIYA_SIGNING_KEY") {
        Ok(text) => text.parse(),
        Err(_) => fs::read_to_string(key_file()?)
            .or_kind(ErrorKind::NotFound, "no key: run `cargo xtask key` once")?
            .parse(),
    }
}
/// Rust writes the place of the sources into its messages: whoever downloads the program
/// has no use for the folders of this computer.
fn nameless(root: &Path) -> Result<String> {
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
fn output() -> Result<PathBuf> {
    Ok(root()?.join("dist"))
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

pub fn components() -> Result<()> {
    let (key, runtime, out) = (key()?, runtime::folder()?, output()?.join("components"));
    empty(&out)?;
    let catalogue = runtime::catalogue()?;
    let version = |id: &str| -> Result<String> {
        Ok(catalogue
            .part(id)
            .or_kind(ErrorKind::Internal, "part")?
            .version
            .replace('+', "_"))
    };
    let mut packages = Vec::new();
    for (id, folder) in [("java", "jre"), ("bridge", "shim")] {
        let stage = tempfile::tempdir_in(output()?)?;
        copy(&runtime.join(folder), &stage.path().join(folder))?;
        only_to_run(&stage.path().join(folder))?;
        let mut package = pack_folder(id, &version(id)?, stage.path(), &out)?;
        // The name of the file cannot have a plus, the version keeps it.
        package.version = catalogue
            .part(id)
            .map(|p| p.version.clone())
            .unwrap_or_default();
        println!("{}: {} bytes", package.file, package.size);
        packages.push(package);
    }
    write_packages(packages, &out, &key)
}

/// A file of an archive: where it is and what it is called there.
type Entry = (String, PathBuf);
fn below(folder: &Path, prefix: &str, out: &mut Vec<Entry>) -> Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            below(&entry.path(), &format!("{name}/"), out)?;
        } else {
            out.push((name, entry.path()));
        }
    }
    Ok(())
}
fn write_zip(folder: &Path, target: &Path) -> Result<()> {
    let mut files = Vec::new();
    below(folder, "", &mut files)?;
    files.sort();
    for (name, _) in &files {
        let lower = name.to_ascii_lowercase();
        ensure!(
            !FORBIDDEN.iter().any(|f| lower.ends_with(f)),
            Integrity,
            "{name} does not belong in an archive"
        );
    }
    let bad = |e: zip::result::ZipError| Error::from_cause(ErrorKind::Storage, e);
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
    below(folder, "", &mut files)?;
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

pub fn dist(full: bool, notes: Option<PathBuf>, no_build: bool) -> Result<()> {
    let (root, out, key) = (root()?, output()?, key()?);
    if !no_build {
        runtime::run(
            Command::new(env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
                .current_dir(&root)
                .env("SUMIYA_PUBLIC_KEY", key.public().to_string())
                .env("CARGO_ENCODED_RUSTFLAGS", nameless(&root)?)
                .args([
                    "build",
                    "--release",
                    "--locked",
                    "-p",
                    "sumiya",
                    "-p",
                    "sumiya-thumbnails",
                ]),
        )?;
    }
    fs::create_dir_all(&out)?;
    let stage = tempfile::tempdir_in(&out)?;
    let base = stage.path().join("Sumiya");
    fs::create_dir_all(&base)?;
    let built = root.join("target/release");
    for file in ["sumiya.exe", "sumiya_thumbnails.dll"] {
        copy(&built.join(file), &base.join(file))?;
    }
    for (from, to) in [
        ("docs/README.txt", "README.txt"),
        ("LICENSE", "licenses/LICENSE.txt"),
        ("THIRD_PARTY_NOTICES.md", "licenses/COMPONENTS.md"),
        ("CHANGELOG.md", "CHANGELOG.md"),
    ] {
        copy(&root.join(from), &base.join(to))?;
    }
    copy(&root.join("docs/licenses"), &base.join("licenses"))?;
    licences::write(&base.join("licenses/CRATES.txt"))?;

    // What an installed copy updates to: the same files, without the mark of the portable
    // version, so that both kinds can use them.
    let update = out.join("update");
    empty(&update)?;
    let notes = notes.map(fs::read_to_string).transpose()?;
    let version = VERSION.parse().or_kind(ErrorKind::Internal, "version")?;
    pack_update(&base, version, notes, None, &update, &key)?;

    fs::write(base.join("portable.flag"), "")?;
    fs::write(base.join("SHA256SUMS"), checksums(&base, "SHA256SUMS")?)?;
    let small = out.join(format!("Sumiya-{VERSION}-win-x64.zip"));
    write_zip(stage.path(), &small)?;
    let mut archives = vec![small];
    if full {
        let parts = runtime::installed()?;
        for id in INCLUDED {
            let part = parts
                .catalogue()
                .part(id)
                .or_kind(ErrorKind::Internal, "part")?
                .clone();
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
                "bridge" => copy(&from.join("shim"), &to.join("shim"))?,
                _ => {
                    for take in part.files.iter().flat_map(|f| &f.take) {
                        copy(&from.join(&take.to), &to.join(&take.to))?;
                    }
                }
            }
        }
        fs::write(base.join("SHA256SUMS"), checksums(&base, "SHA256SUMS")?)?;
        let large = out.join(format!("Sumiya-{VERSION}-win-x64-full.zip"));
        write_zip(stage.path(), &large)?;
        archives.push(large);
    }
    let mut list = Vec::new();
    let mut sums = String::new();
    for path in &archives {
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
    fs::write(out.join("SHA256SUMS.txt"), sums)?;
    fs::write(
        out.join("manifest.json"),
        serde_json::to_vec_pretty(&serde_json::json!({ "version": VERSION, "files": list }))?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archives_repeat_and_refuse_private_files() {
        let folder = tempfile::tempdir().unwrap();
        let from = folder.path().join("from");
        fs::create_dir_all(from.join("b")).unwrap();
        fs::write(from.join("b/two.txt"), "2").unwrap();
        fs::write(from.join("one.txt"), "1").unwrap();
        let (a, b) = (folder.path().join("a.zip"), folder.path().join("b.zip"));
        write_zip(&from, &a).unwrap();
        // Written again later, and with other times on the files.
        fs::write(from.join("one.txt"), "1").unwrap();
        write_zip(&from, &b).unwrap();
        assert_eq!(fs::read(&a).unwrap(), fs::read(&b).unwrap());
        fs::write(from.join("reader.sqlite"), "x").unwrap();
        assert!(write_zip(&from, &b).is_err());
    }
}
