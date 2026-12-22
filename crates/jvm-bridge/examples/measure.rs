//! Measures an installed extension through the pool, against the live site.
//!
//! `measure JAR CLASSES PACKAGE SOURCE [search words]`
//!
//! Needs `runtime/` in the current folder and `jvm-worker` next to the parent of this
//! program. Prints one CSV line per operation; `RUST_LOG=debug` shows what goes on.
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use sumiya_core::{
    ContentHash, Context, Ctl, ErrorKind, Feed, NetworkSettings, Priority, Result, SourceId,
    SourceManga, ensure,
};
use sumiya_exec::{Exec, ExecConfig};
use sumiya_jvm::{Artifact, Isolation, JvmRuntime, Limits, Pool, PoolConfig};

fn report(name: &str, mut times: Vec<f64>) {
    let first = times[0];
    times.sort_by(f64::total_cmp);
    let at = |q: f64| times[((times.len() as f64 * q).ceil() as usize).max(1) - 1];
    println!(
        "{name},{},{first:.1},{:.1},{:.1},{:.1}",
        times.len(),
        at(0.5),
        at(0.95),
        times[times.len() - 1]
    );
}
fn memory(pool: &Pool, when: &str) {
    for w in pool.status().workers {
        println!(
            "memory {when},{} MiB working set,{} MiB private,{:?},{} requests",
            w.working_set >> 20,
            w.private >> 20,
            w.isolation,
            w.requests
        );
    }
}

const WORKER: &str = if cfg!(windows) {
    "jvm-worker.exe"
} else {
    "jvm-worker"
};

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    ensure!(
        args.len() >= 4,
        Invalid,
        "JAR CLASSES PACKAGE SOURCE [words]"
    );
    let source: SourceId = args[3].parse().or_kind(ErrorKind::Invalid, "source")?;
    let words = args.get(4);
    let exec = Exec::new(ExecConfig::default())?;
    let here = std::env::current_dir()?;
    let work = tempfile::tempdir()?;
    let program = std::env::current_exe()?
        .ancestors()
        .find_map(|p| Some(p.join(WORKER)).filter(|p| p.is_file()))
        .or_kind(ErrorKind::NotFound, WORKER)?;
    let at = Artifact {
        package: args[2].as_str().into(),
        jar: PathBuf::from(&args[0]),
        hash: ContentHash::of(&std::fs::read(&args[0])?),
        classes: args[1].clone(),
        this_computer: false,
    };
    let mut limits = Limits::from(&NetworkSettings::default());
    if std::env::var_os("SUMIYA_JVM_OPTIONS").is_some() {
        limits.isolation = Isolation::Job;
    }
    let pool = Pool::new(
        &exec,
        Some(JvmRuntime::in_folder(&here.join("runtime"))),
        PoolConfig {
            program,
            args: Vec::new(),
            homes: work.path().join("jvm"),
            cache: std::env::var_os("SUMIYA_MEASURE_CACHE")
                .map_or_else(|| work.path().join("cache"), PathBuf::from),
            limits,
        },
    );
    let now = || Ctl::new(Priority::Visible);
    exec.block_on(measure(&pool, &at, source, words, work.path(), now))?;
    ensure!(
        exec.shutdown(Duration::from_secs(10)),
        Worker,
        "workers did not leave"
    );
    Ok(())
}

async fn measure(
    pool: &Pool,
    at: &Artifact,
    source: SourceId,
    words: Option<&String>,
    work: &Path,
    now: impl Fn() -> Ctl,
) -> Result<()> {
    println!("operation,n,first_ms,median_ms,p95_ms,max_ms");
    let ms = |start: Instant| start.elapsed().as_secs_f64() * 1000.;
    let recording = std::env::var_os("SUMIYA_JVM_OPTIONS").is_some();
    if !recording {
        for prepared in [false, true] {
            if prepared {
                let start = Instant::now();
                pool.archive_now().await?;
                println!("archive,1,{:.0},,,", ms(start));
            }
            let mut starts = Vec::new();
            for _ in 0..if prepared { 10 } else { 3 } {
                pool.retire(&at.package).await;
                let start = Instant::now();
                pool.filters(at, source, &now()).await?;
                starts.push(ms(start));
            }
            report(
                if prepared {
                    "cold filters, prepared"
                } else {
                    "cold filters"
                },
                starts,
            );
        }
        memory(pool, "after start");
    }
    let mut times = Vec::new();
    for _ in 0..50 {
        let start = Instant::now();
        pool.filters(at, source, &now()).await?;
        times.push(ms(start));
    }
    report("warm filters", times);

    let feed = words.map_or(Feed::Popular, |w| Feed::Search {
        query: w.clone(),
        filters: Vec::new(),
    });
    let repeat = if recording { 1 } else { 20 };
    let mut times = Vec::new();
    let mut found = Vec::new();
    for _ in 0..repeat {
        let start = Instant::now();
        found = pool
            .list(at, source, &Feed::Popular, 1, &now())
            .await?
            .items;
        times.push(ms(start));
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    report("warm popular", times);
    if words.is_some() {
        let mut times = Vec::new();
        for _ in 0..repeat / 2 + 1 {
            let start = Instant::now();
            found = pool.list(at, source, &feed, 1, &now()).await?.items;
            times.push(ms(start));
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        report("warm search", times);
    }
    let book: SourceManga = found
        .iter()
        .find(|m| words.is_none_or(|w| &m.title == w))
        .or(found.first())
        .cloned()
        .or_kind(ErrorKind::NotFound, "an empty list")?;
    let mut times = Vec::new();
    let mut chapters = Vec::new();
    for _ in 0..repeat / 2 + 1 {
        let start = Instant::now();
        chapters = pool.details(at, source, &book, &now()).await?.chapters;
        times.push(ms(start));
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    report("warm details", times);
    if let Some(url) = &book.cover {
        let start = Instant::now();
        let bytes = pool.cover(at, source, url, &now()).await?.len();
        println!("cover of {bytes} bytes,1,{:.0},,,", ms(start));
    }
    let chapter = chapters
        .last()
        .or_kind(ErrorKind::NotFound, "no chapters")?;
    let dir = work.join("pages");
    std::fs::create_dir_all(&dir)?;
    let start = Instant::now();
    let count = pool
        .pages(at, source, chapter, 0, 1, &dir, &|_| {}, &now())
        .await?;
    println!("first page of {count},1,{:.0},,,", ms(start));
    if count > 1 {
        let start = Instant::now();
        pool.pages(at, source, chapter, 1, 1, &dir, &|_| {}, &now())
            .await?;
        println!("second page,1,{:.0},,,", ms(start));
        let start = Instant::now();
        pool.pages(at, source, chapter, 2, 60, &dir, &|_| {}, &now())
            .await?;
        let seconds = start.elapsed().as_secs_f64();
        let bytes: u64 = std::fs::read_dir(&dir)?
            .flatten()
            .filter_map(|e| e.metadata().ok())
            .map(|m| m.len())
            .sum();
        let pages = count.saturating_sub(2).min(60);
        println!(
            "batch of {pages},1,{:.0},{:.1} pages/s,{:.1} MiB in all,",
            seconds * 1000.,
            f64::from(pages) / seconds,
            bytes as f64 / 1048576.
        );
    }
    memory(pool, "after work");
    if !recording {
        tokio::time::sleep(Duration::from_secs(17)).await;
        memory(pool, "at rest");
    }
    Ok(())
}
