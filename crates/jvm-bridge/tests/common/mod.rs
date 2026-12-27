//! A pool with the real runtime, an extension made for these tests, and a small web
//! server for it to talk to.
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use sumiya_core::{ContentHash, Ctl, FieldValue, Priority, SourceId};
use sumiya_exec::{Exec, ExecConfig};
use sumiya_jvm::{Artifact, Isolation, JvmRuntime, Limits, Pool, PoolConfig};

pub const SITE: SourceId = SourceId(1);

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
pub fn runtime() -> JvmRuntime {
    let runtime = JvmRuntime::in_folder(&root().canonicalize().map(plain).unwrap().join("runtime"));
    assert!(runtime.is_present(), "run xtask setup first");
    runtime
}
/// `canonicalize` gives paths Java cannot read.
fn plain(path: PathBuf) -> PathBuf {
    PathBuf::from(path.to_string_lossy().trim_start_matches(r"\\?\"))
}
/// Set `RUST_LOG=debug` to see what the extensions print.
pub fn exec() -> Exec {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .try_init();
    Exec::new(ExecConfig {
        async_threads: 2,
        cpu_threads: 2,
        disk_threads: 4,
    })
    .unwrap()
}
pub fn limits(isolation: Isolation) -> Limits {
    Limits {
        workers: 4,
        idle: Duration::from_secs(60),
        timeout: Duration::from_secs(30),
        heap_mib: 256,
        isolation,
    }
}
pub fn pool(exec: &Exec, homes: &Path, isolation: Isolation) -> Pool {
    let config = PoolConfig {
        program: env!("CARGO_BIN_EXE_jvm-worker").into(),
        args: Vec::new(),
        homes: homes.to_owned(),
        cache: Path::new(env!("CARGO_TARGET_TMPDIR")).join("jvm-tests"),
        limits: limits(isolation),
    };
    Pool::new(exec, Some(runtime()), config)
}

/// A program of the JDK that `xtask setup` leaves in `runtime/`.
pub fn jdk(name: &str) -> Command {
    let tools = root().join("runtime/jdk-21.0.13.1+2/bin");
    Command::new(tools.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
}
/// Run it, and give back what it printed.
pub fn output(command: &mut Command) -> String {
    let done = command.output().unwrap();
    let said = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{command:?}: {said}");
    String::from_utf8(done.stdout).unwrap()
}
/// A signed Android package with one class, made here, and the fingerprint of its key.
pub fn package(dir: &Path, name: &str, version: i64) -> (PathBuf, String) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture");
    let classpath = std::env::join_paths(runtime().classpath).unwrap();
    let (keys, dex, apk) = (
        dir.join("keys.p12"),
        dir.join("classes.dex"),
        dir.join("source.apk"),
    );
    output(
        jdk("javac")
            .args(["--release", "8", "-nowarn", "-Xlint:-options", "-d"])
            .arg(dir)
            .arg(fixture.join("Small.java")),
    );
    output(
        jdk("java")
            .arg("-cp")
            .arg(&classpath)
            .args(["com.android.dx.command.Main", "--dex"])
            .arg(format!("--output={}", dex.display()))
            .arg("fixture/Small.class")
            .current_dir(dir),
    );
    output(
        jdk("keytool")
            .args(["-genkeypair", "-alias", "fixture", "-keyalg", "RSA"])
            .args(["-dname", "CN=Fixture", "-storepass", "fixture", "-keystore"])
            .arg(&keys),
    );
    let key = output(
        jdk("java")
            .arg("-cp")
            .arg(&classpath)
            .arg(fixture.join("Package.java"))
            .args([&dex, &keys])
            .args([name, &version.to_string(), "fixture.Small"])
            .arg(&apk),
    );
    (apk, key)
}

fn jar() -> &'static Path {
    static JAR: OnceLock<PathBuf> = OnceLock::new();
    JAR.get_or_init(|| {
        let out =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("fixture-{}", std::process::id()));
        let classes = out.join("classes");
        std::fs::create_dir_all(&classes).unwrap();
        let path = std::env::join_paths(runtime().classpath).unwrap();
        let done = jdk("javac")
            .args(["-proc:none", "-nowarn", "-encoding", "UTF-8", "-cp"])
            .arg(path)
            .arg("-d")
            .arg(&classes)
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture/Fixture.java"))
            .output()
            .unwrap();
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
        let jar = out.join("fixture.jar");
        let done = jdk("jar")
            .arg("cf")
            .arg(&jar)
            .arg("-C")
            .arg(&classes)
            .arg(".")
            .status()
            .unwrap();
        assert!(done.success());
        jar
    })
}
/// Whether a process of this name is still there.
pub fn is_alive(id: u32) -> bool {
    if cfg!(windows) {
        let left = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {id}"), "/NH"])
            .output()
            .unwrap();
        return String::from_utf8_lossy(&left.stdout).contains("jvm-worker");
    }
    std::fs::read_to_string(format!("/proc/{id}/comm")).is_ok_and(|name| name.contains("jvm"))
}
/// End a process from outside.
pub fn end(id: u32) {
    let mut command = if cfg!(windows) {
        let mut command = Command::new("taskkill");
        command.args(["/F", "/PID"]);
        command
    } else {
        let mut command = Command::new("kill");
        command.arg("-KILL");
        command
    };
    let done = command.arg(id.to_string()).output().unwrap();
    assert!(done.status.success());
}

/// The test extension under a package name of its own, in the given folder.
pub fn artifact(dir: &Path, package: &str) -> Artifact {
    let bytes = std::fs::read(jar()).unwrap();
    let path = dir.join(format!("{package}.jar"));
    std::fs::write(&path, &bytes).unwrap();
    Artifact {
        package: package.into(),
        jar: path,
        hash: ContentHash::of(&bytes),
        classes: "fixture.Fixture".into(),
        this_computer: false,
    }
}
pub fn now() -> Ctl {
    Ctl::new(Priority::Visible)
}

/// Serves `/image/N` with a body that depends on N, `/status/N` with that status.
/// Remembers what was asked.
pub struct Server {
    pub address: String,
    pub asked: Arc<Mutex<Vec<String>>>,
}
pub fn server() -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let log = log.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut stream = stream;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let path = line.split(' ').nth(1).unwrap_or("/").to_owned();
                    while line.trim() != "" {
                        line.clear();
                        reader.read_line(&mut line).unwrap();
                    }
                    log.lock().unwrap().push(path.clone());
                    let answer = answer(&path, stream.local_addr().unwrap().port());
                    if stream.write_all(&answer).is_err() {
                        return;
                    }
                }
            });
        }
    });
    Server { address, asked }
}
pub fn image(n: usize) -> Vec<u8> {
    (0..200_000 + n * 70_000)
        .map(|i| (i * 31 + n) as u8)
        .collect()
}
fn answer(path: &str, port: u16) -> Vec<u8> {
    if path == "/redirect" {
        return format!(
            "HTTP/1.1 302 Found\r\nLocation: http://pictures.example.net:{port}/status/429\r\nContent-Length: 0\r\n\r\n"
        ).into_bytes();
    }
    let last = path.rsplit('/').next().unwrap_or_default();
    let number: usize = last
        .split('?')
        .next()
        .unwrap_or_default()
        .parse()
        .unwrap_or(0);
    let (status, more, body) = if path.starts_with("/image/") {
        std::thread::sleep(Duration::from_millis(30));
        (200, "Content-Type: image/png\r\n", image(number))
    } else if path.starts_with("/status/") {
        let more = match number {
            429 if path.ends_with("?bare") => "",
            429 if path.ends_with("?date") => "Retry-After: Thu, 31 Dec 2099 23:59:59 GMT\r\n",
            429 => "Retry-After: 77\r\n",
            403 => "cf-mitigated: challenge\r\n",
            _ => "",
        };
        (number, more, b"no".to_vec())
    } else {
        (404, "", Vec::new())
    };
    let mut out = format!(
        "HTTP/1.1 {status} x\r\n{more}Content-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend(body);
    out
}

pub fn text(value: &str) -> FieldValue {
    FieldValue::Text(value.into())
}
