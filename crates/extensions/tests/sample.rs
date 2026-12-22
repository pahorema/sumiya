//! Twenty extensions from the search to the first picture, as readers would use them.
//! A survey, not a pass or fail for each: sites change, close, or want a person.
//!
//! `SUMIYA_SAMPLE` limits it to some, by short name with commas between; then each has
//! to work. `SUMIYA_SAMPLE_REPORT` names a new file for the results.
mod common;

use common::*;
use serde::Serialize;
use std::{collections::BTreeMap, fmt::Write, future::Future, time::Instant};
use sumiya_core::{Error, ErrorKind, Feed, Result, SourceGateway, SourceManga};
use sumiya_extensions::Extensions;

const CASES: [(&str, &str, &str); 20] = [
    ("en.weebcentral", "en", "One Piece"),
    ("it.mangaworld", "it", "One Piece"),
    ("all.mangadex", "it", "Yu☆Gi☆Oh! OCG Structures"),
    ("all.mangaplus", "en", "One Piece"),
    ("en.asurascans", "en", "Solo Leveling"),
    ("en.comix", "en", "One Piece"),
    ("all.mangafire", "en", "One Piece"),
    ("it.gto", "it", ""),
    ("en.mangapill", "en", "One Piece"),
    ("all.webtoons", "en", "Tower of God"),
    ("it.hastateam", "it", ""),
    ("en.mangabuddy", "en", "One Piece"),
    ("all.mangapluscreators", "en", ""),
    ("it.lupiteam", "it", "Area no Kishi"),
    ("en.mangahere", "en", "One Piece"),
    ("en.mangakakalot", "en", "One Piece"),
    ("it.ddtteam", "it", ""),
    ("all.mangaball", "en", "One Piece"),
    ("en.mangafox", "en", "One Piece"),
    ("it.animeshinigami", "it", ""),
];

#[derive(Default, Serialize)]
struct Row {
    extension: String,
    version: String,
    /// Milliseconds, or the error.
    steps: BTreeMap<&'static str, String>,
    popular: usize,
    latest: usize,
    found: usize,
    filters: usize,
    preferences: usize,
    title: String,
    chapters: usize,
    pages: u32,
    pixels: Option<(u32, u32)>,
}

async fn step<T>(
    row: &mut Row,
    name: &'static str,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    let start = Instant::now();
    let result = work.await;
    let text = match &result {
        Ok(_) => start.elapsed().as_millis().to_string(),
        Err(e) => format!(
            "{:?} after {} ms: {}",
            e.kind(),
            start.elapsed().as_millis(),
            e.detail()
        ),
    };
    row.steps.insert(name, text);
    result
}

async fn read(p: &Profile, x: &Extensions, row: &mut Row, case: (&str, &str, &str)) -> Result<()> {
    let (short, language, query) = case;
    let repo = x.repositories()?[0].id;
    let name = package(short);
    let ctl = &now();
    let one = step(row, "install", x.install(repo, &name, &|_| {}, ctl)).await?;
    row.version = one.version_name;
    let source = one
        .sources
        .iter()
        .find(|s| s.language == language)
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "language"))?
        .clone();
    let id = source.id;
    if let Ok(filters) = step(row, "filters", x.filters(id, ctl)).await {
        row.filters = filters.len();
    }
    if source.configurable
        && let Ok(fields) = step(row, "preferences", x.preferences(id, ctl)).await
    {
        row.preferences = fields.len();
    }
    let mut known: Vec<SourceManga> = Vec::new();
    if let Ok(page) = step(row, "popular", x.list(id, &Feed::Popular, 1, ctl)).await {
        row.popular = page.items.len();
        known.extend(page.items);
    }
    if source.latest
        && let Ok(page) = step(row, "latest", x.list(id, &Feed::Latest, 1, ctl)).await
    {
        row.latest = page.items.len();
        known.extend(page.items);
    }
    let words = if query.is_empty() {
        known
            .first()
            .map_or("One Piece".to_owned(), |m| m.title.clone())
    } else {
        query.to_owned()
    };
    let search = Feed::Search {
        query: words.clone(),
        filters: Vec::new(),
    };
    let found = step(row, "search", x.list(id, &search, 1, ctl))
        .await?
        .items;
    row.found = found.len();
    let book = found
        .iter()
        .find(|m| m.title.eq_ignore_ascii_case(&words))
        .or_else(|| {
            found
                .iter()
                .find(|m| m.title.to_lowercase().contains(&words.to_lowercase()))
        })
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "the title was not found"))?;
    row.title = book.title.clone();
    let details = step(row, "details", x.details(id, book, ctl)).await?;
    row.chapters = details.chapters.len();
    let chapter = details
        .chapters
        .first()
        .filter(|_| short == "it.lupiteam" || short == "all.mangadex")
        .or(details.chapters.last())
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "no chapters"))?;
    let dir = p.paths.temp().join(short);
    std::fs::create_dir_all(&dir)?;
    row.pages = step(row, "page", x.pages(id, chapter, 0, 1, &dir, &|_| {}, ctl)).await?;
    row.pixels = image::ImageReader::open(dir.join("0.img"))?
        .with_guessed_format()?
        .into_dimensions()
        .ok();
    if row.pages > 1 {
        let next = x.pages(id, chapter, 1, 1, &dir, &|_| {}, ctl);
        step(row, "next page", next).await?;
    }
    if row.pages > 4 {
        let more = x.pages(id, chapter, 2, 10, &dir, &|_| {}, ctl);
        step(row, "ten pages", more).await?;
    }
    Ok(())
}

#[test]
#[ignore = "Keiyoushi's repository and twenty sites, needs the runtime"]
fn sample() {
    let only = std::env::var("SUMIYA_SAMPLE").unwrap_or_default();
    let cases: Vec<_> = CASES
        .into_iter()
        .filter(|(short, _, _)| only.is_empty() || only.split(',').any(|o| o.trim() == *short))
        .collect();
    assert!(!cases.is_empty());
    let p = Profile::new();
    p.exec
        .block_on(p.extensions.add_repository(INDEX, KEY, &now()))
        .unwrap();
    let mut settings = p.db.settings().unwrap();
    settings.network.workers = 6;
    p.extensions.configure(&settings);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let rows = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(case) =
                    cases.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let mut row = Row {
                        extension: case.0.into(),
                        ..Row::default()
                    };
                    let result = p.exec.block_on(read(&p, &p.extensions, &mut row, *case));
                    println!(
                        "{} {:?} {}",
                        case.0,
                        row.pixels,
                        result.err().map(|e| e.to_string()).unwrap_or_default()
                    );
                    rows.lock().unwrap().push(row);
                }
            });
        }
    });
    let mut rows = rows.into_inner().unwrap();
    rows.sort_by(|a, b| a.extension.cmp(&b.extension));
    for w in p.extensions.pool().status().workers {
        println!(
            "{} {:?} {} MiB private, {} requests, {} restarts",
            w.package,
            w.isolation,
            w.private >> 20,
            w.requests,
            w.restarts
        );
    }
    let mut text = String::new();
    for row in &rows {
        writeln!(text, "{}", serde_json::to_string(row).unwrap()).unwrap();
    }
    println!("{text}");
    if let Ok(path) = std::env::var("SUMIYA_SAMPLE_REPORT") {
        std::fs::write(path, &text).unwrap();
    }
    let read = rows.iter().filter(|r| r.pixels.is_some()).count();
    println!("{read} of {} could be read", rows.len());
    p.end();
    assert!(read > 0 && (only.is_empty() || read == rows.len()));
}
