//! The package for Android. The tool of Rune builds and signs it; what is published beside it
//! is what the other systems have.
use crate::{
    Update, VERSION,
    dist::{below, key, nameless, output, publish, target_dir},
    root,
    runtime::{copy, folder, jdk, run, sources},
};
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};
use sumiya_core::{Context, ErrorKind, Result, ensure};

const PLATFORM: &str = "android-arm64";
const BUILT: &str = "sumiya-android/sumiya-android-arm64-v8a.apk";

/// What extensions find on Android, as folders of `compat.jar`: the interface of Mihon and the
/// libraries that come with it. The rest of that JAR is a server and a copy of Android.
const LIBRARIES: [&str; 18] = [
    "_COROUTINE/",
    "androidx/preference/",
    "app/cash/quickjs/",
    "eu/kanade/tachiyomi/network/",
    "eu/kanade/tachiyomi/source/",
    "eu/kanade/tachiyomi/util/JsoupExtensionsKt",
    "eu/kanade/tachiyomi/util/lang/",
    "kotlin/",
    "kotlinx/coroutines/",
    "kotlinx/serialization/",
    "net/greypanther/natsort/",
    "okhttp3/",
    "okio/",
    "org/brotli/",
    "org/jsoup/",
    "rx/",
    "suwayomi/tachidesk/manga/impl/util/lang/",
    "uy/kohesive/injekt/",
];
const NOT_THESE: [&str; 5] = [
    "eu/kanade/tachiyomi/network/interceptor/CFClearance",
    "eu/kanade/tachiyomi/source/local/",
    "kotlin/reflect/full/",
    "kotlin/reflect/jvm/",
    "kotlinx/coroutines/reactive/",
];
const LEAST: &str = "29";
const API: &str = "android-36";

/// Make `res/raw/bridge.jar`, which the package cannot be built without.
pub fn bridge() -> Result<()> {
    let sdk = env::var_os("ANDROID_HOME")
        .map(PathBuf::from)
        .or_kind(ErrorKind::NotFound, "ANDROID_HOME, the folder of the SDK")?;
    let system = sdk.join("platforms").join(API).join("android.jar");
    let converter = newest(&sdk.join("build-tools"))?.join("lib/d8.jar");
    let compat = folder()?.join("compat.jar");
    for file in [&system, &converter, &compat] {
        ensure!(file.is_file(), NotFound, "{}", file.display());
    }
    let work = tempfile::tempdir()?;
    let (classes, code) = (work.path().join("classes"), work.path().join("code"));
    fs::create_dir_all(&classes)?;
    fs::create_dir_all(&code)?;
    let mut files = Vec::new();
    for part in ["shared", "android"] {
        sources(
            &root()?.join("crates/jvm-bridge/java").join(part),
            &mut files,
        )?;
    }
    files.sort();
    // The classes of AndroidCompat first: ours are written against its preferences.
    let path = env::join_paths([&compat, &system]).or_kind(ErrorKind::Invalid, "class path")?;
    run(jdk("javac")?
        .args(["-proc:none", "-encoding", "UTF-8", "-Xlint:none", "-cp"])
        .arg(path)
        .arg("-d")
        .arg(&classes)
        .args(&files))?;
    let everything = work.path().join("everything.jar");
    let others = gather(&compat, &classes, &everything)?;
    run(jdk("java")?
        .arg("-cp")
        .arg(&converter)
        .args(["com.android.tools.r8.D8", "--release", "--min-api", LEAST])
        .arg("--lib")
        .arg(&system)
        .arg("--output")
        .arg(&code)
        .arg(&everything))?;
    let mut made: Vec<(String, Vec<u8>)> = others;
    for entry in fs::read_dir(&code)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        made.push((name, fs::read(entry.path())?));
    }
    made.sort();
    let to = root()?.join("crates/android/res/raw/bridge.jar");
    fs::create_dir_all(to.parent().unwrap_or(Path::new(".")))?;
    pack(&to, &made)?;
    println!("bridge: {} bytes", to.metadata()?.len());
    Ok(())
}
/// The folder with the highest version.
fn newest(tools: &Path) -> Result<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(tools)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let version: Vec<u32> = name.split('.').map_while(|n| n.parse().ok()).collect();
        found.push((version, entry.path()));
    }
    found.sort();
    let newest = found.pop().or_kind(ErrorKind::NotFound, "build tools")?;
    Ok(newest.1)
}
/// Put our classes and those of the libraries in one JAR. Ours stand in for the others of
/// the same name. Returns the files that are not code.
fn gather(compat: &Path, ours: &Path, to: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    let bad = |e: zip::result::ZipError| sumiya_core::Error::from_cause(ErrorKind::Storage, e);
    let mut classes = Vec::new();
    below(ours, "", &mut classes, fs::read)?;
    let stands_in = |name: &str| {
        let whole = name.trim_end_matches(".class");
        let outer = whole.split('$').next().unwrap_or(whole);
        ours.join(format!("{outer}.class")).is_file()
    };
    let mut others = Vec::new();
    let mut zip = zip::ZipArchive::new(fs::File::open(compat)?).map_err(bad)?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(bad)?;
        let name = entry.name().map_err(bad)?.into_owned();
        let wanted = LIBRARIES.iter().any(|l| name.starts_with(l))
            && !NOT_THESE.iter().any(|l| name.starts_with(l));
        if !wanted || entry.is_dir() || stands_in(&name) {
            continue;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        if name.ends_with(".class") {
            classes.push((name, bytes));
        } else {
            others.push((name, bytes));
        }
    }
    pack(to, &classes)?;
    Ok(others)
}
/// Not compressed: the package does that.
fn pack(to: &Path, files: &[(String, Vec<u8>)]) -> Result<()> {
    let bad = |e: zip::result::ZipError| sumiya_core::Error::from_cause(ErrorKind::Storage, e);
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(fs::File::create(to)?));
    let plain = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .last_modified_time(zip::DateTime::default());
    for (name, bytes) in files {
        zip.start_file(name, plain).map_err(bad)?;
        zip.write_all(bytes)?;
    }
    Ok(zip.finish().map_err(bad)?.flush()?)
}

/// The key of the package: that of the environment, as the tool of Rune reads it, or the one
/// in `.secrets/`. It is not the key of the updates: Android does not know that kind.
fn signed(command: &mut Command) -> Result<()> {
    if env::var_os("RUNE_ANDROID_KEYSTORE").is_some() {
        return Ok(());
    }
    let secrets = root()?.join(".secrets");
    let store = secrets.join("android.p12");
    ensure!(
        store.is_file(),
        NotFound,
        "no key for the package: set RUNE_ANDROID_KEYSTORE or put it in {}",
        store.display()
    );
    let word = fs::read_to_string(secrets.join("android.pass"))
        .or_kind(ErrorKind::NotFound, "password of the key")?;
    command
        .env("RUNE_ANDROID_KEYSTORE", store)
        .env("RUNE_ANDROID_KEY_ALIAS", "sumiya")
        .env("RUNE_ANDROID_STORE_PASS", word.trim());
    Ok(())
}

pub fn dist(update: Update) -> Result<()> {
    let (root, out, key) = (root()?, output()?, key()?);
    bridge()?;
    let built = target_dir(&root).join("android").join(BUILT);
    // Never publish the one of another time.
    if built.exists() {
        fs::remove_file(&built)?;
    }
    let mut build = Command::new("rune");
    build
        .current_dir(root.join("crates/android"))
        .args(["android", "build", "--release"])
        .env("SUMIYA_PUBLIC_KEY", key.public().to_string())
        .env("CARGO_ENCODED_RUSTFLAGS", nameless(&root)?);
    signed(&mut build)?;
    run(&mut build)?;

    fs::create_dir_all(&out)?;
    let stage = tempfile::tempdir_in(&out)?;
    copy(&built, &stage.path().join("Sumiya.apk"))?;
    update.write(PLATFORM, stage.path(), &out.join("update"), &key)?;

    let package = out.join(format!("Sumiya-{VERSION}-{PLATFORM}.apk"));
    fs::copy(&built, &package)?;
    publish(PLATFORM, &[package])
}
