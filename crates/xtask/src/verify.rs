//! An archive as whoever downloads it finds it: another folder, no development runtime, no
//! variables.
use crate::{
    VERSION,
    dist::{FORBIDDEN, PROGRAMS},
};
use std::{collections::BTreeMap, fs, path::Path, process::Command};
use sumiya_core::{ContentHash, Context, Error, ErrorKind, Result, ensure};

fn bad(e: zip::result::ZipError) -> Error {
    Error::from_cause(ErrorKind::Corrupt, e)
}
/// Extract the archive, and say what is in it.
#[cfg(windows)]
fn unpack(archive: &Path, folder: &Path) -> Result<Vec<String>> {
    let mut zip = zip::ZipArchive::new(fs::File::open(archive)?).map_err(bad)?;
    let names = (0..zip.len())
        .map(|i| {
            Ok(zip
                .by_index_raw(i)
                .map_err(bad)?
                .name()
                .map_err(bad)?
                .into_owned())
        })
        .collect::<Result<Vec<String>>>()?;
    zip.extract(folder).map_err(bad)?;
    Ok(names)
}
#[cfg(not(windows))]
fn unpack(archive: &Path, folder: &Path) -> Result<Vec<String>> {
    use std::os::unix::fs::PermissionsExt;
    let open = || -> Result<_> {
        let file = std::io::BufReader::new(fs::File::open(archive)?);
        Ok(tar::Archive::new(flate2::read::GzDecoder::new(file)))
    };
    let mut names = Vec::new();
    for entry in open()?.entries()? {
        let entry = entry?;
        ensure!(
            entry.header().entry_type().is_file(),
            Integrity,
            "not a file"
        );
        names.push(entry.path()?.to_string_lossy().into_owned());
    }
    // With the tool everybody has.
    let done = Command::new("tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(folder)
        .status()?;
    ensure!(done.success(), Corrupt, "tar cannot read it");
    for program in PROGRAMS {
        let mode = fs::metadata(folder.join("Sumiya").join(program))?.permissions();
        ensure!(
            mode.mode() & 0o111 == 0o111,
            Integrity,
            "{program} cannot be started"
        );
    }
    Ok(names)
}

pub fn verify(archive: &Path) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let mut names = unpack(archive, folder.path())?;
    let mut sorted = names.clone();
    sorted.sort();
    names.sort();
    sorted.dedup();
    ensure!(
        sorted.len() == names.len(),
        Integrity,
        "a name appears twice"
    );
    for name in &names {
        let lower = name.to_ascii_lowercase();
        ensure!(
            name.starts_with("Sumiya/") && !name.contains(['\\', ':']),
            Integrity,
            "{name}"
        );
        ensure!(
            !FORBIDDEN.iter().any(|f| lower.ends_with(f)),
            Integrity,
            "{name} does not belong here"
        );
        ensure!(
            !lower.starts_with("sumiya/data/"),
            Integrity,
            "a profile is in the archive"
        );
    }
    let root = folder.path().join("Sumiya");
    for needed in ["portable.flag", "README.txt", "licenses/CRATES.txt"]
        .into_iter()
        .chain(PROGRAMS)
    {
        ensure!(
            root.join(needed).is_file(),
            Integrity,
            "{needed} is missing"
        );
    }
    // Every file is listed with its digest, and nothing else is there.
    let list = fs::read_to_string(root.join("SHA256SUMS"))?;
    let sums: BTreeMap<&str, &str> = list
        .lines()
        .filter_map(|l| l.split_once("  "))
        .map(|(h, n)| (n, h))
        .collect();
    ensure!(
        sums.len() + 1 == names.len(),
        Integrity,
        "{} files, {} digests",
        names.len(),
        sums.len()
    );
    for (name, wanted) in &sums {
        let found = ContentHash::of(&fs::read(root.join(name))?).to_string();
        ensure!(found == *wanted, Integrity, "{name} changed");
    }
    // Traces of the computer it was built on.
    let home = if cfg!(windows) {
        let user = std::env::var("USERNAME").unwrap_or_default();
        format!("Users\\{user}")
    } else {
        std::env::var("HOME").unwrap_or_default()
    };
    if home.len() > 9 {
        for file in PROGRAMS {
            let raw = fs::read(root.join(file))?;
            let found = raw
                .windows(home.len())
                .any(|w| w.eq_ignore_ascii_case(home.as_bytes()));
            ensure!(
                !found,
                Integrity,
                "{file} contains the path of the home folder"
            );
        }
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
        names.len()
    );
    Ok(())
}
