//! The library with 5 000 titles and 300 000 chapters: what a screen waits for.
use criterion::{Criterion, criterion_group, criterion_main};
use std::{hint::black_box, time::Duration};
use sumiya_core::{GroupBy, LibraryQuery, Paths, Rule, RuleField, RuleOp, SortKey, Timestamp};
use sumiya_database::Database;
use sumiya_exec::{Exec, ExecConfig};
use sumiya_library::{Library, Mark, StatsRange, Zone, fixture};

fn library(c: &mut Criterion) {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let paths = Paths::single(dir.path());
    let db = Database::open(&paths.database()).expect("a new database");
    let start = std::time::Instant::now();
    fixture::fill(&db, fixture::Size::LARGE, 7, Timestamp::now()).expect("the data set");
    eprintln!(
        "data set made in {:.1?}, {} MiB",
        start.elapsed(),
        db.sizes().expect("sizes").bytes >> 20
    );
    let exec = Exec::new(ExecConfig::default()).expect("threads");
    let lib = Library::new(db, exec, paths);
    let zone = Zone::local();
    let ids: Vec<_> = lib
        .summaries(&LibraryQuery::default())
        .expect("titles")
        .iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(ids.len(), 5_000);

    let mut g = c.benchmark_group("library");
    g.sample_size(20)
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(2));
    let by = |sort| LibraryQuery {
        sort,
        ..LibraryQuery::default()
    };
    g.bench_function("summaries/title", |b| {
        b.iter(|| lib.summaries(black_box(&by(SortKey::Title))))
    });
    g.bench_function("summaries/last_read", |b| {
        b.iter(|| lib.summaries(black_box(&by(SortKey::LastRead))))
    });
    let filtered = LibraryQuery {
        rule: Some(Rule::All(vec![
            Rule::is(RuleField::Genre, RuleOp::Is, "Drama"),
            Rule::is(RuleField::Unread, RuleOp::AtLeast, 1),
            Rule::Not(Box::new(Rule::is(RuleField::State, RuleOp::Is, 5))),
        ])),
        ..LibraryQuery::default()
    };
    g.bench_function("summaries/three_filters", |b| {
        b.iter(|| lib.summaries(black_box(&filtered)))
    });
    let title = LibraryQuery {
        rule: Some(Rule::is(RuleField::Title, RuleOp::Contains, "garden")),
        ..LibraryQuery::default()
    };
    g.bench_function("summaries/title_contains", |b| {
        b.iter(|| lib.summaries(black_box(&title)))
    });
    let group = LibraryQuery {
        rule: Some(Rule::is(RuleField::Scanlator, RuleOp::Contains, "garden")),
        ..LibraryQuery::default()
    };
    g.bench_function("summaries/scanlator_contains", |b| {
        b.iter(|| lib.summaries(black_box(&group)))
    });
    let text = LibraryQuery {
        text: "gard".into(),
        ..LibraryQuery::default()
    };
    g.bench_function("summaries/text", |b| {
        b.iter(|| lib.summaries(black_box(&text)))
    });
    g.bench_function("summary/one", |b| {
        b.iter(|| lib.summary(black_box(ids[2_500])))
    });
    let list = lib.summaries(&LibraryQuery::default()).expect("titles");
    g.bench_function("group/genre", |b| {
        b.iter(|| sumiya_library::group(black_box(&list), GroupBy::Genre, &[]))
    });
    g.bench_function("facets", |b| b.iter(|| lib.facets()));
    g.bench_function("collections", |b| b.iter(|| lib.collections()));
    g.bench_function("get/page", |b| b.iter(|| lib.get(black_box(ids[2_500]))));
    let longest = list
        .iter()
        .max_by_key(|m| m.counts.total)
        .expect("a title")
        .id;
    g.bench_function("get/longest", |b| b.iter(|| lib.get(black_box(longest))));
    let chapter = lib.chapters(longest).expect("chapters")[5].id;
    g.bench_function("next_chapter/longest", |b| {
        b.iter(|| lib.next_chapter(black_box(chapter)))
    });
    g.bench_function("mark/one", |b| {
        b.iter(|| {
            lib.mark(black_box(&[chapter]), Mark::Read)?;
            lib.mark(black_box(&[chapter]), Mark::Unread)
        });
    });
    g.bench_function("continue_reading", |b| b.iter(|| lib.continue_reading(12)));
    g.bench_function("suggestions", |b| b.iter(|| lib.suggestions(12)));
    g.bench_function("duplicates", |b| b.iter(|| lib.find_duplicates()));
    g.bench_function("history/page", |b| b.iter(|| lib.history(None, 100, &zone)));
    g.bench_function("releases/page", |b| {
        b.iter(|| lib.releases(None, 100, &zone))
    });
    let today = zone.today();
    g.bench_function("calendar/month", |b| {
        b.iter(|| lib.calendar(today.plus(-15), today.plus(15), &zone))
    });
    g.finish();

    let mut g = c.benchmark_group("search");
    g.sample_size(20)
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_secs(1));
    for typed in [
        "g",
        "ga",
        "gar",
        "garden",
        "the silent garden",
        "crimsno drgaon",
        "hoshi no",
        "ナル",
        "進撃",
        "巨人",
        "the",
        "ch",
        "garden 12",
        "魔法",
        "summer of that",
    ] {
        g.bench_function(typed, |b| b.iter(|| lib.search(black_box(typed), 20)));
    }
    g.bench_function("hints", |b| {
        b.iter(|| lib.search_hints(black_box("sil"), 8))
    });
    g.finish();

    let mut g = c.benchmark_group("statistics");
    g.sample_size(10)
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_secs(2));
    let (year, ..) = today.civil();
    g.bench_function("all_time", |b| {
        b.iter(|| lib.statistics(StatsRange::default(), &zone))
    });
    g.bench_function("month", |b| {
        b.iter(|| lib.statistics(StatsRange::days(today.plus(-30), today), &zone))
    });
    g.bench_function("year_review", |b| b.iter(|| lib.year_review(year, &zone)));
    g.bench_function("milestones", |b| b.iter(|| lib.milestones(&zone)));
    g.bench_function("title_time", |b| {
        b.iter(|| lib.title_time(black_box(longest), &zone))
    });
    g.bench_function("zone", |b| b.iter(Zone::local));
    g.finish();
}

criterion_group!(benches, library);
criterion_main!(benches);
