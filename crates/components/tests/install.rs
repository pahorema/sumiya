//! Installing and updating against a server on this computer that can misbehave.
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};
use sumiya_components::{
    Applied, Archive, Catalogue, Components, Download, Fetcher, Hardware, Installation, Licence,
    Needs, PLATFORM, PackageSource, Part, PartState, SecretKey, Take, Trust, UpdateArchive,
    UpdateManifest, UpdateSystem, confirm, pack_folder, rollback, swap_pending, write_packages,
};
use sumiya_core::{ComponentPhase, ContentHash, Ctl, ErrorKind, Event, Paths, Priority};
use sumiya_exec::{Exec, ExecConfig};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// Serves files from memory, with ranges.
#[derive(Clone, Default)]
struct Server {
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    /// Close the connection after this many bytes of a body, this many times.
    cut: Arc<Mutex<(usize, usize)>>,
    /// Answer range requests with the whole file.
    no_ranges: Arc<AtomicBool>,
    sent: Arc<AtomicUsize>,
    ranges: Arc<Mutex<Vec<String>>>,
    base: String,
}
impl Server {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Self {
            base: format!("http://{}", listener.local_addr().unwrap()),
            ..Self::default()
        };
        let state = server.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let state = state.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buffer = [0; 2048];
                    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut buffer).await {
                            Ok(n) if n > 0 => raw.extend_from_slice(&buffer[..n]),
                            _ => return,
                        }
                    }
                    let (head, body) = state.answer(&String::from_utf8_lossy(&raw));
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                    let _ = stream.flush().await;
                });
            }
        });
        server
    }
    fn answer(&self, request: &str) -> (String, Vec<u8>) {
        let path = request.split(' ').nth(1).unwrap_or_default();
        let Some(file) = self.files.lock().unwrap().get(path).cloned() else {
            return (
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
                Vec::new(),
            );
        };
        let range = request
            .lines()
            .filter_map(|l| l.split_once(": "))
            .find(|(name, _)| name.eq_ignore_ascii_case("range"))
            .map(|(_, value)| value.to_owned());
        let from = range
            .as_deref()
            .filter(|_| !self.no_ranges.load(SeqCst))
            .and_then(|r| r.strip_prefix("bytes=")?.strip_suffix('-')?.parse().ok())
            .unwrap_or(0usize);
        self.ranges.lock().unwrap().extend(range);
        let mut body = file[from..].to_vec();
        let head = format!(
            "HTTP/1.1 {}\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n",
            if from > 0 {
                "206 Partial Content"
            } else {
                "200 OK"
            },
            body.len(),
            if from > 0 {
                format!(
                    "Content-Range: bytes {from}-{}/{}\r\n",
                    file.len() - 1,
                    file.len()
                )
            } else {
                String::new()
            }
        );
        let mut cut = self.cut.lock().unwrap();
        if cut.1 > 0 && body.len() > cut.0 {
            body.truncate(cut.0);
            cut.1 -= 1;
        }
        self.sent.fetch_add(body.len(), SeqCst);
        (head, body)
    }
    fn put(&self, path: &str, data: Vec<u8>) {
        self.files.lock().unwrap().insert(path.into(), data);
    }
    fn put_folder(&self, prefix: &str, folder: &Path) {
        for entry in fs::read_dir(folder).unwrap().flatten() {
            let name = format!("{prefix}/{}", entry.file_name().to_string_lossy());
            if entry.path().is_dir() {
                self.put_folder(&name, &entry.path());
            } else {
                self.put(&name, fs::read(entry.path()).unwrap());
            }
        }
    }
}

fn zip_of(members: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in members {
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file(*name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}
fn random(size: usize, seed: u32) -> Vec<u8> {
    let mut n = seed | 1;
    (0..size)
        .map(|_| {
            n ^= n << 13;
            n ^= n >> 17;
            n ^= n << 5;
            n as u8
        })
        .collect()
}
fn part(id: &str, version: &str, url: String, raw: &[u8], takes: &[(&str, &str)]) -> Part {
    Part {
        id: id.into(),
        platform: None,
        title: format!("component-{id}"),
        version: version.into(),
        package: false,
        files: vec![Download {
            name: format!("{id}.zip"),
            url,
            sha256: ContentHash::of(raw),
            size: raw.len() as u64,
            format: Archive::Zip,
            take: takes
                .iter()
                .map(|(from, to)| Take {
                    from: (*from).into(),
                    to: (*to).into(),
                    sha256: None,
                })
                .collect(),
        }],
        key: Vec::new(),
        needs: Needs::default(),
        depends: Vec::new(),
        licence: Licence {
            name: "MIT".into(),
            url: String::new(),
            bundle: true,
        },
        size: raw.len() as u64,
    }
}
fn exec() -> Exec {
    Exec::new(ExecConfig {
        async_threads: 2,
        cpu_threads: 2,
        disk_threads: 2,
    })
    .unwrap()
}
fn ctl() -> Ctl {
    Ctl::new(Priority::Background)
}
struct Place {
    exec: Exec,
    folder: tempfile::TempDir,
    server: Server,
}
impl Place {
    fn new() -> Self {
        let exec = exec();
        Self {
            server: exec.block_on(Server::start()),
            exec,
            folder: tempfile::tempdir().unwrap(),
        }
    }
    fn components(&self, parts: Vec<Part>, trust: Trust) -> Components {
        Components::with(
            self.exec.clone(),
            &Paths::single(self.folder.path().join("profile")),
            vec![self.folder.path().join("runtime")],
            trust,
            Catalogue { format: 1, parts },
            Fetcher::with_loopback().unwrap(),
        )
        .unwrap()
    }
    fn root(&self) -> PathBuf {
        self.folder.path().join("profile/components")
    }
}
fn state(components: &Components, id: &str) -> PartState {
    components
        .status()
        .into_iter()
        .find(|s| s.id == id)
        .unwrap()
        .state
}

#[test]
fn going_offline_blocks_both_documents_and_files_before_the_next_request() {
    let place = Place::new();
    let raw = b"data";
    place.server.put("/file", raw.to_vec());
    let url = format!("{}/file", place.server.base);
    let offline = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let setting = offline.clone();
    let fetcher = Fetcher::with_loopback()
        .unwrap()
        .with_offline(move || setting.load(SeqCst));
    place.exec.block_on(async {
        assert_eq!(fetcher.document(&url, 16, &ctl()).await.unwrap(), raw);
        offline.store(true, SeqCst);
        assert_eq!(
            fetcher.document(&url, 16, &ctl()).await.unwrap_err().kind(),
            ErrorKind::Offline
        );
        let file = fetcher
            .file(
                &place.exec,
                &url,
                ContentHash::of(raw),
                4,
                &place.root(),
                &ctl(),
                |_| {},
            )
            .await;
        assert_eq!(file.unwrap_err().kind(), ErrorKind::Offline);
    });
    assert_eq!(place.server.sent.load(SeqCst), raw.len());
}

#[test]
fn going_offline_stops_a_transfer_and_keeps_its_prefix_for_later() {
    let place = Place::new();
    let raw = vec![71; 2 << 20];
    let hash = ContentHash::of(&raw);
    let size = raw.len() as u64;
    place.server.put("/book", raw);
    let url = format!("{}/book", place.server.base);
    let offline = Arc::new(AtomicBool::new(false));
    let setting = offline.clone();
    let fetcher = Fetcher::with_loopback()
        .unwrap()
        .with_offline(move || setting.load(SeqCst));
    let folder = place.root();
    let get = |progress: fn(u64)| {
        place
            .exec
            .block_on(fetcher.file(&place.exec, &url, hash, size, &folder, &ctl(), progress))
    };
    let stopped =
        place.exec.block_on(
            fetcher.file(&place.exec, &url, hash, size, &folder, &ctl(), |n| {
                if n > 0 {
                    offline.store(true, SeqCst);
                }
            }),
        );
    assert_eq!(stopped.unwrap_err().kind(), ErrorKind::Offline);
    let part = folder.join(hash.to_string()).with_extension("part");
    let have = fs::metadata(&part).unwrap().len();
    assert!((1..size).contains(&have));
    offline.store(false, SeqCst);
    assert_eq!(fs::metadata(get(|_| {}).unwrap()).unwrap().len(), size);
    assert_eq!(
        *place.server.ranges.lock().unwrap(),
        [format!("bytes={have}-")]
    );
}

#[test]
fn installs_with_dependencies_and_continues_after_a_cut() {
    let place = Place::new();
    let library = zip_of(&[
        ("bin/a.dll", random(3_000_000, 5)),
        ("bin/a.pdb", vec![1; 50]),
    ]);
    let base = zip_of(&[("b.dll", vec![7; 100])]);
    place.server.put("/a.zip", library.clone());
    place.server.put("/b.zip", base.clone());
    // Twice the connection breaks after a million bytes.
    *place.server.cut.lock().unwrap() = (1_000_000, 2);
    let url = |name: &str| format!("{}/{name}", place.server.base);
    let mut a = part(
        "a",
        "1.0",
        url("a.zip"),
        &library,
        &[("bin/a.dll", "lib/a.dll")],
    );
    a.depends = vec![vec!["b".into()]];
    let b = part("b", "2.0", url("b.zip"), &base, &[("b.dll", "b.dll")]);
    let components = place.components(vec![a, b], Trust::default());
    let events = place.exec.bus().subscribe(None);
    assert_eq!(state(&components, "a"), PartState::Missing);
    assert!(components.location("a").is_none());

    place
        .exec
        .block_on(components.install("a", &ctl()))
        .unwrap();

    assert_eq!(state(&components, "a"), PartState::Installed);
    assert_eq!(state(&components, "b"), PartState::Installed);
    let folder = components.location("a").unwrap();
    assert_eq!(
        fs::read(folder.join("lib/a.dll")).unwrap(),
        random(3_000_000, 5)
    );
    assert!(!folder.join("bin").exists() && !folder.join("lib/a.pdb").exists());
    // Nothing was sent twice.
    assert_eq!(place.server.sent.load(SeqCst), library.len() + base.len());
    assert_eq!(
        *place.server.ranges.lock().unwrap(),
        ["bytes=1000000-", "bytes=2000000-"]
    );
    let phases: Vec<Event> = events.drain();
    let ready = |name: &str| {
        phases.iter().position(
            |e| matches!(e, Event::Component { id, phase: ComponentPhase::Ready } if id == name),
        )
    };
    assert!(ready("b").unwrap() < ready("a").unwrap());
    // The archives are no longer needed.
    let space = place.exec.block_on(components.space(&ctl())).unwrap();
    assert_eq!((space.parts, space.downloads), (3_000_100, 0));
    assert!(space.free > 0);

    // A linked folder is not an intact installation, even with identical bytes.
    #[cfg(unix)]
    {
        let saved = place.folder.path().join("saved");
        fs::rename(folder.join("lib"), &saved).unwrap();
        std::os::unix::fs::symlink(&saved, folder.join("lib")).unwrap();
        let checked = place.exec.block_on(components.verify("a", &ctl())).unwrap();
        assert_eq!(checked.damaged, ["lib/a.dll"]);
        fs::remove_file(folder.join("lib")).unwrap();
        fs::rename(saved, folder.join("lib")).unwrap();
    }
    // Damage is found, and installing again repairs it.
    fs::write(folder.join("lib/a.dll"), "x").unwrap();
    #[cfg(windows)]
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(folder.join("lib/a.dll"))
            .unwrap()
    };
    let checked = place.exec.block_on(components.verify("a", &ctl())).unwrap();
    assert_eq!(
        (checked.files, checked.damaged),
        (1, vec!["lib/a.dll".to_owned()])
    );
    place
        .exec
        .block_on(components.install("a", &ctl()))
        .unwrap();
    #[cfg(windows)]
    drop(held);
    let repaired = components.location("a").unwrap();
    let checked = place.exec.block_on(components.verify("a", &ctl())).unwrap();
    assert!(checked.damaged.is_empty());
    assert_eq!(
        fs::read(repaired.join("lib/a.dll")).unwrap(),
        random(3_000_000, 5)
    );

    let e = place
        .exec
        .block_on(components.remove("b", &ctl()))
        .unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Conflict, "error-component-needed")
    );
    place.exec.block_on(components.remove("a", &ctl())).unwrap();
    place.exec.block_on(components.remove("b", &ctl())).unwrap();
    assert_eq!(state(&components, "a"), PartState::Missing);
    assert!(!repaired.exists());
    #[cfg(unix)]
    assert!(!folder.exists());

    // A failed check must also end the busy state in Settings.
    let events = place.exec.bus().subscribe(None);
    let error = place
        .exec
        .block_on(components.verify("a", &ctl()))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert!(
        matches!(events.drain().last(), Some(Event::Component { id, phase: ComponentPhase::Failed(_) }) if id == "a")
    );
}

#[test]
fn a_server_without_ranges_starts_over() {
    let place = Place::new();
    let raw = zip_of(&[("a.dll", random(600_000, 9))]);
    place.server.put("/a.zip", raw.clone());
    place.server.no_ranges.store(true, SeqCst);
    *place.server.cut.lock().unwrap() = (200_000, 1);
    let url = format!("{}/a.zip", place.server.base);
    let parts = vec![part("a", "1", url, &raw, &[("a.dll", "a.dll")])];
    let components = place.components(parts, Trust::default());
    place
        .exec
        .block_on(components.install("a", &ctl()))
        .unwrap();
    assert_eq!(state(&components, "a"), PartState::Installed);
}

#[test]
fn wrong_bytes_are_never_used() {
    let place = Place::new();
    let good = zip_of(&[("a.dll", random(1000, 3))]);
    let mut bad = good.clone();
    bad[60] ^= 1;
    place.server.put("/a.zip", bad);
    let url = format!("{}/a.zip", place.server.base);
    let parts = vec![part("a", "1", url, &good, &[("a.dll", "a.dll")])];
    let components = place.components(parts, Trust::default());
    let e = place
        .exec
        .block_on(components.install("a", &ctl()))
        .unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Integrity, "error-download-damaged")
    );
    assert_eq!(state(&components, "a"), PartState::Missing);
    assert_eq!(
        fs::read_dir(place.root().join("downloads"))
            .unwrap()
            .count(),
        0
    );

    // Leftovers of something else in the partial file: noticed, thrown away, repeated.
    place.server.put("/a.zip", good.clone());
    let partial = place
        .root()
        .join("downloads")
        .join(format!("{}.part", ContentHash::of(&good)));
    fs::write(partial, vec![0; 500]).unwrap();
    place
        .exec
        .block_on(components.install("a", &ctl()))
        .unwrap();
    assert_eq!(state(&components, "a"), PartState::Installed);
}

#[test]
fn an_evil_archive_writes_nothing_outside() {
    let place = Place::new();
    let raw = zip_of(&[("x/ok.txt", vec![1]), ("x/../../../../evil.txt", vec![2])]);
    place.server.put("/a.zip", raw.clone());
    let url = format!("{}/a.zip", place.server.base);
    let mut evil = part("a", "1", url, &raw, &[("x/", "x")]);
    evil.key = vec!["x/ok.txt".into()];
    let components = place.components(vec![evil], Trust::default());
    let e = place
        .exec
        .block_on(components.install("a", &ctl()))
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Integrity);
    assert_eq!(state(&components, "a"), PartState::Missing);
    fn walk(folder: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(folder).unwrap().flatten() {
            if entry.path().is_dir() {
                walk(&entry.path(), out);
            } else {
                out.push(entry.path());
            }
        }
    }
    let mut files = Vec::new();
    walk(place.folder.path(), &mut files);
    assert!(files.iter().all(|f| !f.ends_with("evil.txt")), "{files:?}");
}

#[test]
fn an_interrupted_installation_leaves_the_old_version() {
    let place = Place::new();
    let (one, two) = (
        zip_of(&[("a.dll", vec![1; 9])]),
        zip_of(&[("a.dll", random(4_000_000, 8))]),
    );
    place.server.put("/1.zip", one.clone());
    place.server.put("/2.zip", two.clone());
    let url = |n: u32| format!("{}/{n}.zip", place.server.base);
    let takes = [("a.dll", "a.dll")];
    let first = place.components(vec![part("a", "1", url(1), &one, &takes)], Trust::default());
    place.exec.block_on(first.install("a", &ctl())).unwrap();
    // The process died while unpacking a newer version.
    let staging = place.root().join("a/.staging-dead");
    fs::create_dir(&staging).unwrap();
    fs::write(staging.join("a.dll"), "half").unwrap();
    fs::create_dir(place.root().join("a/2")).unwrap();

    let second = place.components(vec![part("a", "2", url(2), &two, &takes)], Trust::default());
    assert_eq!(state(&second, "a"), PartState::Outdated);
    assert!(second.location("a").unwrap().ends_with("a/1"));
    // Cancelled while downloading: the part that arrived stays for the next time.
    let stop = ctl();
    let cancel = stop.cancel.clone();
    *place.server.cut.lock().unwrap() = (1_500_000, usize::MAX);
    let waiting = second.clone();
    let result = place.exec.block_on(async move {
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            cancel.cancel();
        });
        waiting.install("a", &stop).await
    });
    assert!(result.unwrap_err().is_cancelled());
    assert_eq!(state(&second, "a"), PartState::Outdated);
    let kept = place.exec.block_on(second.space(&ctl())).unwrap().downloads;
    assert!(kept >= 1_500_000, "{kept}");

    place.server.cut.lock().unwrap().1 = 0;
    place.exec.block_on(second.install("a", &ctl())).unwrap();
    assert_eq!(state(&second, "a"), PartState::Installed);
    assert!(second.location("a").unwrap().ends_with("a/2"));
    assert!(!place.root().join("a/1").exists());
    place.exec.block_on(second.clean(&ctl())).unwrap();
}

#[test]
fn bundled_parts_and_hardware() {
    let place = Place::new();
    let raw = zip_of(&[("a.dll", vec![1])]);
    let mut card = part(
        "card",
        "1",
        "https://example.org/x".into(),
        &raw,
        &[("a.dll", "card/a.dll")],
    );
    card.needs = Needs {
        nvidia: true,
        ..Needs::default()
    };
    let components = place.components(vec![card], Trust::default());
    fs::create_dir_all(place.folder.path().join("runtime/card")).unwrap();
    fs::write(place.folder.path().join("runtime/card/a.dll"), "x").unwrap();
    assert_eq!(state(&components, "card"), PartState::Bundled);
    components.set_hardware(Hardware {
        gpu: true,
        ..Hardware::default()
    });
    assert_eq!(
        state(&components, "card"),
        PartState::Incompatible("component-needs-nvidia")
    );
    let e = place
        .exec
        .block_on(components.install("card", &ctl()))
        .unwrap_err();
    assert_eq!(e.message_key(), "component-needs-nvidia");
}

#[test]
fn our_own_packages_need_our_signature() {
    let place = Place::new();
    let source = place.folder.path().join("shim");
    fs::create_dir_all(source.join("shim/sumiya")).unwrap();
    fs::write(source.join("shim/Bridge.class"), "class").unwrap();
    fs::write(source.join("shim/sumiya/Deep.class"), "deep").unwrap();
    // A package folder inside the profile is still not the download cache.
    let out = place.root().join("packages");
    let key = SecretKey::generate().unwrap();
    let package = pack_folder("bridge", "0.3.0", &source, &out).unwrap();
    write_packages(vec![package], &out, &key).unwrap();
    let mut wanted = part("bridge", "0.3.0", String::new(), b"", &[]);
    wanted.package = true;
    wanted.files.clear();
    wanted.key = vec!["shim/Bridge.class".into()];
    wanted.size = 9;

    let trust = |key: Option<&SecretKey>, packages| Trust {
        key: key.map(SecretKey::public),
        packages,
    };
    let local = PackageSource::Folder(out.clone());
    for bad in [
        trust(None, Some(local.clone())),
        trust(Some(&key), None),
        trust(Some(&SecretKey::generate().unwrap()), Some(local.clone())),
    ] {
        let components = place.components(vec![wanted.clone()], bad);
        assert!(
            place
                .exec
                .block_on(components.install("bridge", &ctl()))
                .is_err()
        );
        assert_eq!(state(&components, "bridge"), PartState::Missing);
    }
    place.server.put_folder("/packages", &out);
    let url = PackageSource::Url(format!("{}/packages/", place.server.base));
    for source in [local, url] {
        let components = place.components(vec![wanted.clone()], trust(Some(&key), Some(source)));
        place
            .exec
            .block_on(components.install("bridge", &ctl()))
            .unwrap();
        let folder = components.location("bridge").unwrap();
        assert_eq!(
            fs::read(folder.join("shim/sumiya/Deep.class")).unwrap(),
            b"deep"
        );
        place
            .exec
            .block_on(components.remove("bridge", &ctl()))
            .unwrap();
    }
    // A local package folder is the reader's, not ours to empty.
    assert!(out.join("bridge-0.3.0.zip").exists());
}

fn tree(folder: &Path) -> HashMap<String, Vec<u8>> {
    fn walk(root: &Path, folder: &Path, out: &mut HashMap<String, Vec<u8>>) {
        for entry in fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                if entry.file_name() != ".update" {
                    walk(root, &path, out);
                }
            } else {
                let name = path.strip_prefix(root).unwrap().to_string_lossy();
                out.insert(name.replace('\\', "/"), fs::read(&path).unwrap());
            }
        }
    }
    let mut out = HashMap::new();
    walk(folder, folder, &mut out);
    out
}
fn fill(folder: &Path, files: &[(&str, &[u8])]) {
    for (name, data) in files {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
}

fn start(here: &Installation, key: &sumiya_components::PublicKey) -> Option<Applied> {
    swap_pending(
        here,
        Some(key),
        |_| Ok(()),
        |e| panic!("unexpected warning: {e:#}"),
    )
    .unwrap()
}

fn kept(here: &Installation, key: &sumiya_components::PublicKey) -> sumiya_core::Error {
    let mut warning = None;
    let applied = swap_pending(here, Some(key), |_| Ok(()), |e| warning = Some(e.clone())).unwrap();
    assert!(applied.is_none());
    warning.expect("the reader must hear why the update was not applied")
}

/// Leave a version in `out` as a release has it: the archive for everybody, the signed list.
fn release(
    folder: &Path,
    version: &str,
    earlier: Option<&UpdateManifest>,
    out: &Path,
    key: &SecretKey,
) -> UpdateManifest {
    let program = |name: &str| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(folder.join(name))
                .unwrap()
                .permissions()
                .mode();
            mode & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            let _ = name;
            false
        }
    };
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    for (name, data) in tree(folder)
        .into_iter()
        .chain([("portable.flag".to_owned(), Vec::new())])
    {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, format!("Sumiya/{name}"), &data[..])
            .unwrap();
    }
    let raw = tar.into_inner().unwrap().finish().unwrap();
    let archive = UpdateArchive::new(
        &format!("Sumiya-{version}.tar.gz"),
        raw.len() as u64,
        ContentHash::of(&raw),
    );
    fs::create_dir_all(out).unwrap();
    fs::write(out.join(&archive.name), raw).unwrap();
    UpdateManifest::publish(
        PLATFORM,
        UpdateSystem::of(folder, archive, program).unwrap(),
        version.parse().unwrap(),
        None,
        earlier,
        out,
        key,
    )
    .unwrap()
}

#[test]
fn updates_swap_confirm_and_roll_back() {
    let place = Place::new();
    let key = SecretKey::generate().unwrap();
    let base = place.folder.path();
    let (app, new, out) = (base.join("app"), base.join("new"), base.join("out"));
    let old: &[(&str, &[u8])] = &[
        ("sumiya.exe", b"old program"),
        ("docs/a.txt", b"same"),
        ("gone.dll", b"no longer needed"),
    ];
    fill(&app, old);
    fill(&base.join("old"), old);
    fill(
        &new,
        &[
            ("sumiya.exe", b"new program"),
            ("docs/a.txt", b"same"),
            ("lib/x.dll", b"twice"),
            ("lib/y.dll", b"twice"),
        ],
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let program = fs::Permissions::from_mode(0o755);
        fs::set_permissions(new.join("sumiya.exe"), program.clone()).unwrap();
        fs::set_permissions(new.join("lib/y.dll"), program.clone()).unwrap();
        fs::set_permissions(new.join("docs/a.txt"), program).unwrap();
    }
    let version = |v: &str| v.parse().unwrap();
    let first = release(&base.join("old"), "0.3.0", None, &base.join("o"), &key);
    let manifest = release(&new, "0.4.0", Some(&first), &out, &key);
    let system = &manifest.systems[PLATFORM];
    assert_eq!(system.remove, ["gone.dll"]);
    place.server.put_folder("/list", &out);
    let feed = format!("{}/list", place.server.base);
    let public = key.public();
    let fetcher = Fetcher::with_loopback().unwrap();
    let here = Installation {
        folder: app.clone(),
        version: version("0.3.0"),
    };
    let check = |here: &Installation, feed: &str, key| {
        place
            .exec
            .block_on(here.check(feed, key, &place.exec, &fetcher, &ctl()))
    };
    // Nothing is asked without a feed, and nothing is believed without a key.
    let before = place.server.sent.load(SeqCst);
    assert!(check(&here, "", Some(&public)).unwrap().is_none());
    assert!(check(&here, &feed, None).is_err());
    assert_eq!(place.server.sent.load(SeqCst), before);
    let stranger = SecretKey::generate().unwrap().public();
    let e = check(&here, &feed, Some(&stranger)).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Integrity);
    for current in ["0.4.0", "0.5.0"] {
        let newer = Installation {
            folder: app.clone(),
            version: version(current),
        };
        assert!(check(&newer, &feed, Some(&public)).unwrap().is_none());
    }

    let update = check(&here, &feed, Some(&public)).unwrap().unwrap();
    assert_eq!(update.changed.len(), 3);
    assert_eq!(update.size, system.archive.size);
    let download = || {
        place
            .exec
            .block_on(here.download(&update, &place.exec, &fetcher, &ctl(), |_, _| {}))
            .unwrap();
    };
    download();
    let untouched = tree(&app);
    assert_eq!(untouched.len(), 3);
    // Only what changed is taken out, equal files once, and the archive does not stay.
    let waiting = |folder: &str| fs::read_dir(app.join(".update").join(folder));
    assert_eq!(waiting("files").unwrap().count(), 2);
    assert!(waiting("archive").is_err());

    // A file that cannot move, as when another program has it open: everything returns
    // to what it was.
    #[cfg(unix)]
    let close = |closed: bool| {
        use std::os::unix::fs::PermissionsExt;
        let mode = if closed { 0o555 } else { 0o755 };
        fs::set_permissions(&app, fs::Permissions::from_mode(mode)).unwrap();
    };
    #[cfg(unix)]
    close(true);
    #[cfg(windows)]
    let blocker = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1)
            .open(app.join("sumiya.exe"))
            .unwrap()
    };
    assert_eq!(kept(&here, &public).message_key(), "error-update-swap");
    assert_eq!(tree(&app), untouched);
    #[cfg(windows)]
    drop(blocker);
    #[cfg(unix)]
    close(false);
    assert!(start(&here, &public).is_none());

    // Only a single file can be a package for the system to install.
    download();
    assert_eq!(
        here.package(Some(&public)).unwrap_err().kind(),
        ErrorKind::Corrupt
    );

    // The download was changed on disk after it was verified.
    download();
    let store = app.join(".update/files");
    for entry in fs::read_dir(&store).unwrap().flatten() {
        fs::write(entry.path(), "tampered!!!").unwrap();
    }
    assert_eq!(kept(&here, &public).kind(), ErrorKind::Integrity);
    assert_eq!(tree(&app), untouched);

    download();
    let applied = start(&here, &public).unwrap();
    assert_eq!(
        applied,
        Applied {
            from: "0.3.0".into(),
            to: "0.4.0".into(),
            gave_up: false
        }
    );
    assert_eq!(tree(&app), tree(&new));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |name: &str| fs::metadata(app.join(name)).unwrap().permissions().mode();
        assert_eq!(mode("sumiya.exe") & 0o777, 0o755, "it has to start again");
        assert_eq!(mode("lib/x.dll") & 0o111, 0);
        assert_eq!(mode("lib/y.dll") & 0o111, 0o111);
        assert_eq!(mode("docs/a.txt") & 0o111, 0o111);
    }
    let now = Installation {
        folder: app.clone(),
        version: version("0.4.0"),
    };
    assert!(start(&now, &public).is_none());
    confirm(&app).unwrap();
    for _ in 0..5 {
        assert!(start(&now, &public).is_none());
    }
    // A damaged backup cannot leave half the application at an older version.
    let backup = app.join(".update/previous/gone.dll");
    fs::write(&backup, "wrong").unwrap();
    assert_eq!(
        rollback(&app, |_| Ok(())).unwrap_err().kind(),
        ErrorKind::Integrity
    );
    assert_eq!(tree(&app), tree(&new));
    fs::write(backup, "no longer needed").unwrap();
    let refuse = |_: &Installation| {
        Err(sumiya_core::Error::new(
            ErrorKind::Unsupported,
            "newer profile",
        ))
    };
    assert_eq!(
        rollback(&app, refuse).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    assert_eq!(tree(&app), tree(&new));
    let back = rollback(&app, |_| Ok(())).unwrap();
    assert_eq!((back.from.as_str(), back.to.as_str()), ("0.4.0", "0.3.0"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(app.join("docs/a.txt"))
                .unwrap()
                .permissions()
                .mode()
                & 0o111,
            0
        );
    }
    assert_eq!(tree(&app), untouched);
    assert!(rollback(&app, |_| Ok(())).is_err());
    // What was given up is not offered again.
    assert!(check(&here, &feed, Some(&public)).unwrap().is_none());
    fs::remove_file(app.join(".update/skip")).unwrap();

    // A version that never confirms is given up at the third start.
    download();
    assert!(start(&here, &public).is_some());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // A failed attempt count isn't a failed update. The next writable
        // start must resume counting, so an unusable update still rolls back.
        let receipt = app.join(".update");
        let permissions = fs::metadata(&receipt).unwrap().permissions();
        fs::set_permissions(&receipt, fs::Permissions::from_mode(0o555)).unwrap();
        assert!(start(&now, &public).is_none());
        fs::set_permissions(receipt, permissions).unwrap();
        assert_eq!(tree(&app), tree(&new));
    }
    assert!(start(&now, &public).is_none());
    assert!(start(&now, &public).is_none());
    let mut warning = None;
    assert!(
        swap_pending(&now, Some(&public), refuse, |e| warning = Some(e.kind()))
            .unwrap()
            .is_none()
    );
    assert_eq!(warning, Some(ErrorKind::Unsupported));
    assert_eq!(tree(&app), tree(&new));
    let back = start(&now, &public).unwrap();
    assert!(back.gave_up && back.to == "0.3.0");
    assert_eq!(tree(&app), untouched);
}

#[test]
fn an_interrupted_swap_is_undone() {
    let place = Place::new();
    let key = SecretKey::generate().unwrap();
    let base = place.folder.path();
    let (app, new, out) = (base.join("app"), base.join("new"), base.join("out"));
    fill(&app, &[("a.dll", b"1"), ("b.dll", b"1"), ("z.exe", b"1")]);
    fill(
        &new,
        &[
            ("a.dll", b"2"),
            ("b.dll", b"2"),
            ("c.dll", b"2"),
            ("z.exe", b"3"),
        ],
    );
    release(&new, "1.1.0", None, &out, &key);
    place.server.put_folder("", &out);
    let here = Installation {
        folder: app.clone(),
        version: "1.0.0".parse().unwrap(),
    };
    let fetcher = Fetcher::with_loopback().unwrap();
    let public = key.public();
    let original = tree(&app);
    let install = || {
        place.exec.block_on(async {
            let update = here
                .check(
                    &place.server.base,
                    Some(&public),
                    &place.exec,
                    &fetcher,
                    &ctl(),
                )
                .await
                .unwrap()
                .unwrap();
            here.download(&update, &place.exec, &fetcher, &ctl(), |_, _| {})
                .await
                .unwrap();
        });
        start(&here, &public).unwrap();
    };
    install();
    // Rewind the disk to several moments in the middle of the exchange.
    let update = app.join(".update");
    let receipt = update.join("state.json");
    let read =
        || serde_json::from_slice::<serde_json::Value>(&fs::read(&receipt).unwrap()).unwrap();
    let save = |state: &serde_json::Value| {
        fs::write(&receipt, serde_json::to_vec(state).unwrap()).unwrap()
    };
    let interrupted = |rewind: &dyn Fn()| {
        let mut state = read();
        state["step"] = "Swapping".into();
        save(&state);
        // The manifest survives a crash, but some of its files have already
        // been moved out of the store. Recovery must not attempt a second swap.
        for entry in fs::read_dir(&out).unwrap().flatten() {
            if entry.file_name().to_string_lossy().contains(".json") {
                fs::copy(entry.path(), update.join(entry.file_name())).unwrap();
            }
        }
        rewind();
        assert!(start(&here, &public).is_none());
        assert_eq!(tree(&app), original);
    };
    interrupted(&|| {});
    install();
    // The program had moved away and nothing was in its place yet.
    interrupted(&|| fs::remove_file(app.join("z.exe")).unwrap());
    install();
    // The program and the last library had not been touched.
    interrupted(&|| {
        fs::remove_file(app.join("z.exe")).unwrap();
        fs::rename(update.join("previous/z.exe"), app.join("z.exe")).unwrap();
        fs::remove_file(app.join("c.dll")).unwrap();
    });

    install();
    confirm(&app).unwrap();
    // A second swap stopped after replacing the executable. Restart the
    // restored version and keep its own rollback available.
    let next = Installation {
        folder: app.clone(),
        version: "1.2.0".parse().unwrap(),
    };
    save(&serde_json::json!({
        "from": "1.1.0", "to": "1.2.0", "step": "Swapping", "alternate": true,
        "before": read(),
        "files": [{"path": "z.exe", "old": true, "digest": ContentHash::of(b"3")}]
    }));
    fs::create_dir(update.join("alternate")).unwrap();
    fs::rename(app.join("z.exe"), update.join("alternate/z.exe")).unwrap();
    fs::write(app.join("z.exe"), "4").unwrap();
    assert_eq!(start(&next, &public).unwrap().to, "1.1.0");
    assert_eq!(tree(&app), tree(&new));

    // A manual rollback stopped after putting back just the program.
    let mut state = read();
    state["step"] = "RollingBack".into();
    save(&state);
    fs::remove_file(app.join("z.exe")).unwrap();
    fs::rename(update.join("previous/z.exe"), app.join("z.exe")).unwrap();
    assert_eq!(start(&here, &public).unwrap().to, "1.0.0");
    assert_eq!(tree(&app), original);
    assert!(rollback(&app, |_| Ok(())).is_err());
}

#[test]
fn an_additions_only_update_can_be_undone() {
    let place = Place::new();
    let base = place.folder.path();
    let (app, new, out) = (base.join("app"), base.join("new"), base.join("out"));
    fill(&app, &[("reader", b"same")]);
    fill(&new, &[("reader", b"same"), ("docs/empty", b"")]);
    let key = SecretKey::generate().unwrap();
    release(&new, "1.1.0", None, &out, &key);
    place.server.put_folder("", &out);
    let here = Installation {
        folder: app.clone(),
        version: "1.0.0".parse().unwrap(),
    };
    let fetcher = Fetcher::with_loopback().unwrap();
    let public = key.public();
    let download = || {
        place.exec.block_on(async {
            let update = here
                .check(
                    &place.server.base,
                    Some(&public),
                    &place.exec,
                    &fetcher,
                    &ctl(),
                )
                .await
                .unwrap()
                .unwrap();
            here.download(&update, &place.exec, &fetcher, &ctl(), |_, _| {})
                .await
                .unwrap();
        })
    };
    let original = tree(&app);
    download();
    #[cfg(unix)]
    {
        // The destination may have changed between the download and next launch.
        let outside = base.join("outside");
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, app.join("docs")).unwrap();
        assert_eq!(kept(&here, &public).kind(), ErrorKind::Integrity);
        assert!(!outside.join("empty").exists());
        fs::remove_file(app.join("docs")).unwrap();
        download();
    }
    start(&here, &public).unwrap();
    assert_eq!(tree(&app), tree(&new));
    rollback(&app, |_| Ok(())).unwrap();
    assert_eq!(tree(&app), original);
}

/// Where the system installs programs, what is published is the only file.
#[test]
fn a_package_is_downloaded_as_it_is() {
    let place = Place::new();
    let base = place.folder.path();
    let (app, new, out) = (base.join("app"), base.join("new"), base.join("out"));
    fs::create_dir(&app).unwrap();
    let raw = b"a whole package".repeat(1000);
    fill(&new, &[("Sumiya.apk", &raw)]);
    fill(&out, &[("Sumiya-1.1.0.apk", &raw)]);
    let key = SecretKey::generate().unwrap();
    let archive = UpdateArchive::new("Sumiya-1.1.0.apk", raw.len() as u64, ContentHash::of(&raw));
    UpdateManifest::publish(
        PLATFORM,
        UpdateSystem::of(&new, archive, |_| false).unwrap(),
        "1.1.0".parse().unwrap(),
        None,
        None,
        &out,
        &key,
    )
    .unwrap();
    place.server.put_folder("", &out);
    let here = Installation {
        folder: app,
        version: "1.0.0".parse().unwrap(),
    };
    let fetcher = Fetcher::with_loopback().unwrap();
    let public = key.public();
    // The connection falls on the way: what has arrived is not asked for again.
    let update = place
        .exec
        .block_on(here.check(
            &place.server.base,
            Some(&public),
            &place.exec,
            &fetcher,
            &ctl(),
        ))
        .unwrap()
        .unwrap();
    *place.server.cut.lock().unwrap() = (4000, 1);
    place
        .exec
        .block_on(here.download(&update, &place.exec, &fetcher, &ctl(), |_, _| {}))
        .unwrap();
    assert_eq!(*place.server.ranges.lock().unwrap(), ["bytes=4000-"]);
    let package = here.package(Some(&public)).unwrap();
    assert_eq!(fs::read(package).unwrap(), raw);
}
/// The parts of this project, found where a development build looks for them.
#[test]
#[ignore = "needs the project's runtime folder"]
fn the_project_runtime_is_complete() {
    let folder = tempfile::tempdir().unwrap();
    let components = Components::new(
        exec(),
        &Paths::single(folder.path()),
        None,
        Trust::default(),
        Vec::new(),
        Fetcher::new().unwrap(),
    )
    .unwrap();
    for status in components.status() {
        // On Linux only some people have a card for these.
        if cfg!(windows) || !["tensorrt-rtx", "cuda", "cudnn"].contains(&status.id.as_str()) {
            assert_eq!(status.state, PartState::Bundled, "{}", status.id);
        }
    }
    let java = components.java().unwrap();
    let machine = if cfg!(windows) {
        "bin/server/jvm.dll"
    } else {
        "lib/server/libjvm.so"
    };
    assert!(java.home.join(machine).is_file());
    assert!(java.compat_jar.is_file() && java.apksig_jar.is_file());
    assert!(java.shim.join("sumiya/Host.class").is_file());
    let ort = components.ort().unwrap();
    assert!(ort.ort_dll.unwrap().is_file());
    assert!(components.models().len() >= 2);
    if !cfg!(windows) {
        let webgpu = ort.webgpu_dir.unwrap();
        assert!(webgpu.join("libonnxruntime_providers_webgpu.so").is_file());
        return;
    }
    let (runtime, directml) = ort.directml.unwrap();
    assert!(runtime.is_file() && directml.is_file());
    for (folder, file) in [
        (ort.rtx_dir, "tensorrt_rtx_1_8.dll"),
        (ort.cuda_dir, "cublas64_13.dll"),
        (ort.cudnn_dir, "cudnn64_9.dll"),
    ] {
        assert!(folder.unwrap().join(file).is_file());
    }
}

/// The smallest real downloads, end to end.
#[test]
#[ignore = "downloads about 330 MB"]
fn real_parts_install() {
    let folder = tempfile::tempdir().unwrap();
    let exec = exec();
    let components = Components::with(
        exec.clone(),
        &Paths::single(folder.path()),
        Vec::new(),
        Trust::default(),
        Catalogue::built_in().unwrap(),
        Fetcher::new().unwrap(),
    )
    .unwrap();
    let general = if cfg!(windows) { "directml" } else { "webgpu" };
    for id in [general, "models-illustration"] {
        exec.block_on(components.install(id, &ctl())).unwrap();
        let checked = exec.block_on(components.verify(id, &ctl())).unwrap();
        println!("{id}: {checked:?}");
        assert!(checked.files > 0 && checked.damaged.is_empty());
    }
    let ort = components.ort().unwrap();
    if cfg!(target_os = "android") {
        assert!(
            ort.ort_dll
                .unwrap()
                .metadata()
                .unwrap()
                .permissions()
                .readonly()
        );
    } else {
        assert!(ort.directml.is_some() || ort.webgpu_dir.is_some());
    }
    assert_eq!(components.models().len(), 2);
}
