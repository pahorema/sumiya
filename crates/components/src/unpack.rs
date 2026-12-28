//! Taking listed members out of archives, and nothing else.
use crate::catalogue::{Archive, Take};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use sumiya_core::{ContentHash, Context, Ctl, ErrorKind, Result, bail, ensure};

/// More members than any archive we use has.
const MAX_MEMBERS: usize = 200_000;

/// A file that was written, for the list kept beside an installed part.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Written {
    pub path: String,
    pub size: u64,
    pub sha256: ContentHash,
}

/// Local copies of download metadata have the same limits as network responses.
pub(crate) fn document(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && meta.len() <= limit as u64,
        Corrupt,
        "invalid document at {}",
        path.display()
    );
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= limit,
        Corrupt,
        "{} is too long",
        path.display()
    );
    Ok(bytes)
}

/// A safe relative name is not enough if one of its parents is a link.
pub(crate) fn directory(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
        Ok(meta) => {
            ensure!(
                meta.is_dir(),
                Integrity,
                "{} is not a folder",
                path.display()
            );
            Ok(true)
        }
    }
}
/// Look up a checked relative file name without following links.
pub(crate) fn regular(root: &Path, path: &Path) -> Result<Option<fs::Metadata>> {
    let mut full = root.to_owned();
    for piece in path.parent().into_iter().flatten() {
        full.push(piece);
        if !directory(&full)? {
            return Ok(None);
        }
    }
    full.push(path.file_name().unwrap());
    match full.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
        Ok(meta) => {
            ensure!(
                meta.is_file(),
                Integrity,
                "{} is not a file",
                full.display()
            );
            Ok(Some(meta))
        }
    }
}

/// Turn a name from a catalogue, an archive or a manifest into a path that stays below
/// the folder it is joined to, on Windows too.
pub(crate) fn safe(name: &str) -> Result<PathBuf> {
    let name = name.strip_suffix('/').unwrap_or(name);
    let mut path = PathBuf::new();
    for piece in name.split('/') {
        ensure!(
            plain_name(piece),
            Integrity,
            "refused path {name:?} in an archive"
        );
        path.push(piece);
    }
    Ok(path)
}
/// One component of a path that means the same everywhere: no way up, no drive, no
/// stream, no device, nothing Windows silently renames.
pub(crate) fn plain_name(piece: &str) -> bool {
    let stem = piece.split('.').next().unwrap_or_default().trim_end();
    let device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .iter()
        .any(|d| stem.eq_ignore_ascii_case(d))
        || (stem.len() == 4
            && stem.is_char_boundary(3)
            && ["COM", "LPT"]
                .iter()
                .any(|d| stem[..3].eq_ignore_ascii_case(d))
            && stem.as_bytes()[3].is_ascii_digit());
    !piece.is_empty()
        && piece.len() <= 200
        && !device
        && !piece.ends_with(['.', ' '])
        && !piece.starts_with(' ')
        && !piece.chars().any(|c| {
            c.is_control() || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
}

/// Where a member goes, if it is wanted.
fn target(takes: &[Take], member: &str) -> Result<Option<(PathBuf, Option<ContentHash>)>> {
    for take in takes {
        if take.from == member {
            return Ok(Some((safe(&take.to)?, take.sha256)));
        }
        if take.from.ends_with('/')
            && let Some(rest) = member.strip_prefix(&take.from)
            && !rest.is_empty()
            && !rest.ends_with('/')
        {
            return Ok(Some((safe(&take.to)?.join(safe(rest)?), None)));
        }
    }
    Ok(None)
}

/// Extract the wanted members of `archive` below `folder`, at most `limit` bytes.
pub(crate) fn unpack(
    archive: &Path,
    format: Archive,
    takes: &[Take],
    folder: &Path,
    limit: u64,
    ctl: &Ctl,
) -> Result<Vec<Written>> {
    let mut out = Output {
        folder,
        left: limit,
        ctl,
        written: Vec::new(),
        found: HashSet::new(),
    };
    match format {
        Archive::Plain => {
            let [take] = takes else {
                bail!(Invalid, "a single file goes to a single place")
            };
            let mut source = File::open(archive)?;
            out.write(&safe(&take.to)?, take.sha256, &mut source)?;
            return Ok(out.written);
        }
        Archive::Tgz => {
            let file = std::io::BufReader::new(File::open(archive)?);
            tape(flate2::read::GzDecoder::new(file), takes, &mut out)?;
        }
        Archive::Txz => {
            let file = std::io::BufReader::new(File::open(archive)?);
            tape(lzma_rust2::XzReader::new(file, true), takes, &mut out)?;
        }
        Archive::Zip => {
            let mut zip = zip::ZipArchive::new(std::io::BufReader::new(File::open(archive)?))
                .or_kind(ErrorKind::Corrupt, "opening the archive")?;
            ensure!(zip.len() <= MAX_MEMBERS, Corrupt, "too many members");
            for i in 0..zip.len() {
                let mut member = zip
                    .by_index(i)
                    .or_kind(ErrorKind::Corrupt, "reading the archive")?;
                if !member.is_file() {
                    continue;
                }
                let name = member
                    .name()
                    .or_kind(ErrorKind::Corrupt, "name in the archive")?
                    .into_owned();
                if let Some((path, sha)) = target(takes, &name)? {
                    let program = member.unix_mode().is_some_and(|mode| mode & 0o111 != 0);
                    out.write(&path, sha, &mut member)?;
                    out.finish(&path, program)?;
                    out.found.insert(name);
                }
            }
        }
        Archive::Seven => {
            let mut seven = sevenz_rust2::ArchiveReader::new(
                std::io::BufReader::new(File::open(archive)?),
                sevenz_rust2::Password::empty(),
            )
            .or_kind(ErrorKind::Corrupt, "opening the archive")?;
            let mut failure = None;
            seven
                .for_each_entries(|entry, input| {
                    if entry.is_directory() {
                        return Ok(true);
                    }
                    let step = target(takes, entry.name()).and_then(|wanted| {
                        if let Some((path, sha)) = wanted {
                            out.write(&path, sha, input)?;
                            out.found.insert(entry.name().to_owned());
                        }
                        Ok(())
                    });
                    if let Err(e) = step {
                        failure = Some(e);
                        return Ok(false);
                    }
                    Ok(true)
                })
                .or_kind(ErrorKind::Corrupt, "reading the archive")?;
            if let Some(e) = failure {
                return Err(e);
            }
        }
    }
    for take in takes {
        let there = if take.from.ends_with('/') {
            out.found.iter().any(|f| f.starts_with(&take.from))
        } else {
            out.found.contains(&take.from)
        };
        ensure!(there, Corrupt, "{} is not in the archive", take.from);
    }
    Ok(out.written)
}

/// Go through a tape archive once. Links are passed over, whatever they point to: those
/// that matter are listed by the name of the file behind them.
fn tape(input: impl Read, takes: &[Take], out: &mut Output<'_>) -> Result<()> {
    let mut tape = tar::Archive::new(input);
    let members = tape
        .entries()
        .or_kind(ErrorKind::Corrupt, "opening the archive")?;
    for (count, member) in members.enumerate() {
        ensure!(count < MAX_MEMBERS, Corrupt, "too many members");
        out.ctl.check()?;
        let mut member = member.or_kind(ErrorKind::Corrupt, "reading the archive")?;
        if !member.header().entry_type().is_file() {
            continue;
        }
        let name = member.path_bytes().into_owned();
        let name = String::from_utf8(name).or_kind(ErrorKind::Corrupt, "name in the archive")?;
        let name = name.strip_prefix("./").unwrap_or(&name).to_owned();
        if let Some((path, sha)) = target(takes, &name)? {
            let program = member.header().mode().is_ok_and(|mode| mode & 0o111 != 0);
            out.write(&path, sha, &mut member)?;
            out.finish(&path, program)?;
            out.found.insert(name);
        }
    }
    Ok(())
}

struct Output<'a> {
    folder: &'a Path,
    left: u64,
    ctl: &'a Ctl,
    written: Vec<Written>,
    found: HashSet<String>,
}
impl Output<'_> {
    /// Say that a file can be run, where a file has to say it.
    fn finish(&self, path: &Path, program: bool) -> Result<()> {
        #[cfg(target_os = "android")]
        if path.extension().is_some_and(|ext| ext == "so") {
            use std::os::unix::fs::PermissionsExt;
            // Android maps a library from private storage; it is not a program.
            fs::set_permissions(self.folder.join(path), fs::Permissions::from_mode(0o400))?;
            return Ok(());
        }
        if program {
            crate::unpack::runnable(&self.folder.join(path))?;
        }
        Ok(())
    }
    fn write(
        &mut self,
        path: &Path,
        expected: Option<ContentHash>,
        input: &mut dyn Read,
    ) -> Result<()> {
        let target = self.folder.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        // Two members for one place would mean that one of them is not what it says.
        let mut file = File::create_new(&target)
            .map_err(|e| sumiya_core::Error::from(e).context(path.display().to_string()))?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 1 << 18];
        let mut size = 0;
        loop {
            self.ctl.check()?;
            let n = input.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            self.left = self
                .left
                .checked_sub(n as u64)
                .or_kind(ErrorKind::Corrupt, "the archive holds more than it should")?;
            hasher.update(&buffer[..n]);
            file.write_all(&buffer[..n])?;
            size += n as u64;
        }
        file.sync_all()?;
        let sha256 = ContentHash::from(<[u8; 32]>::from(hasher.finalize()));
        ensure!(
            expected.is_none_or(|e| e == sha256),
            Integrity,
            "{} is not the expected file",
            path.display()
        );
        self.written.push(Written {
            path: path.to_string_lossy().replace('\\', "/"),
            size,
            sha256,
        });
        Ok(())
    }
}

/// Let a file be run as a program. Windows decides by the name.
pub(crate) fn runnable(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    let _ = path;
    Ok(())
}

/// Digest of a file, a piece at a time.
pub(crate) fn digest_file(path: &Path, ctl: &Ctl) -> Result<(ContentHash, u64)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    let mut size = 0;
    loop {
        ctl.check()?;
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        hasher.update(&buffer[..n]);
    }
    Ok((<[u8; 32]>::from(hasher.finalize()).into(), size))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use sumiya_core::Priority;

    fn zip_of(members: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        for (name, data) in members {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
        file
    }
    fn take(from: &str, to: &str) -> Take {
        Take {
            from: from.into(),
            to: to.into(),
            sha256: None,
        }
    }
    fn run(file: &Path, takes: &[Take], limit: u64) -> (tempfile::TempDir, Result<Vec<Written>>) {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("part");
        fs::create_dir(&folder).unwrap();
        let ctl = Ctl::new(Priority::Background);
        let result = unpack(file, Archive::Zip, takes, &folder, limit, &ctl);
        (dir, result)
    }

    #[test]
    fn only_listed_members_come_out() {
        let zip = zip_of(&[
            ("a/one.dll", b"1"),
            ("a/two.pdb", b"22"),
            ("LICENSE", b"text"),
        ]);
        let takes = [take("a/one.dll", "lib/one.dll"), take("LICENSE", "LICENSE")];
        let (dir, written) = run(zip.path(), &takes, 100);
        let written = written.unwrap();
        assert_eq!(written.len(), 2);
        assert_eq!(written[0].path, "lib/one.dll");
        assert_eq!(written[0].sha256, ContentHash::of(b"1"));
        assert!(dir.path().join("part/lib/one.dll").exists());
        assert!(!dir.path().join("part/a").exists());
        let (_, missing) = run(zip.path(), &[take("b.dll", "b.dll")], 100);
        assert!(missing.is_err());
        let (_, large) = run(zip.path(), &[take("LICENSE", "x")], 3);
        assert_eq!(large.unwrap_err().kind(), ErrorKind::Corrupt);
    }
    #[test]
    fn names_cannot_leave_the_folder() {
        for name in [
            "jre/../../evil.dll",
            "jre/..\\..\\evil.dll",
            "jre/C:/evil.dll",
            "jre/x:stream",
            "jre/NUL.txt",
            "jre/com1",
            "jre/dot./x",
        ] {
            let zip = zip_of(&[("jre/ok.txt", b"ok"), (name, b"evil")]);
            let (dir, result) = run(zip.path(), &[take("jre/", "jre")], 100);
            let kind = result.map_err(|e| e.kind());
            assert_eq!(kind, Err(ErrorKind::Integrity), "{name}");
            let outside = fs::read_dir(dir.path()).unwrap().count();
            assert_eq!(outside, 1, "{name} wrote outside its folder");
        }
    }
    #[test]
    fn a_wrong_member_is_refused() {
        let zip = zip_of(&[("net.onnx", b"weights")]);
        let mut wanted = take("net.onnx", "net.onnx");
        wanted.sha256 = Some(ContentHash::of(b"weights"));
        assert!(run(zip.path(), &[wanted.clone()], 100).1.is_ok());
        wanted.sha256 = Some(ContentHash::of(b"other"));
        let e = run(zip.path(), &[wanted], 100).1.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Integrity);
    }
    #[test]
    fn tapes_give_files_and_no_links() {
        let mut tape = tar::Builder::new(Vec::new());
        let mut add = |name: &str, mode, data: &[u8]| {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(mode);
            tape.append_data(&mut header, name, data).unwrap();
        };
        add("jre/lib/libjvm.so", 0o644, b"machine");
        add("jre/bin/java", 0o755, b"start");
        add("other/x", 0o644, b"x");
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_size(0);
        tape.append_link(&mut link, "jre/legal", "/etc/passwd")
            .unwrap();
        let raw = tape.into_inner().unwrap();

        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&raw).unwrap();
        let options = lzma_rust2::XzOptions::with_preset(0);
        let mut xz = lzma_rust2::XzWriter::new(Vec::new(), options).unwrap();
        xz.write_all(&raw).unwrap();
        for (format, bytes) in [
            (Archive::Tgz, gz.finish().unwrap()),
            (Archive::Txz, xz.finish().unwrap()),
        ] {
            let file = tempfile::NamedTempFile::new().unwrap();
            fs::write(file.path(), &bytes).unwrap();
            let dir = tempfile::tempdir().unwrap();
            let ctl = Ctl::new(Priority::Background);
            let go =
                |takes: &[Take], limit| unpack(file.path(), format, takes, dir.path(), limit, &ctl);
            let written = go(&[take("jre/", "java/jre")], 100).unwrap();
            assert_eq!(written.len(), 2);
            let program = dir.path().join("java/jre/bin/java");
            assert_eq!(fs::read(&program).unwrap(), b"start");
            assert!(!dir.path().join("java/jre/legal").exists());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode();
                assert_eq!(mode(&program) & 0o777, 0o755);
                assert_eq!(mode(&dir.path().join("java/jre/lib/libjvm.so")) & 0o111, 0);
            }
            assert!(go(&[take("jre/legal", "legal")], 100).is_err(), "a link");
            let e = go(&[take("jre/", "again")], 3).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Corrupt);
        }
    }
    proptest! {
        #[test]
        fn accepted_paths_stay_below(name in "[a-zA-Z0-9./\\\\: ]{0,24}") {
            if let Ok(path) = safe(&name) {
                prop_assert!(path.components().all(|c| matches!(c, std::path::Component::Normal(_))));
                prop_assert!(Path::new("C:/base").join(&path).starts_with("C:/base"));
            }
        }
    }
}
