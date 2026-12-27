//! A made-up library, large and varied, the same for the same seed. For benches,
//! interface tests and trying things out: never part of a real profile.
use crate::{progress::recount, row, rules::check_rule};
use sumiya_core::{
    ContentKind, MangaId, Publication, ReadingState, Result, Rule, RuleField, RuleOp, Timestamp,
    text,
};
use sumiya_database::{Database, Transaction, params};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    /// Titles in the library. As many again divided by ten were only opened.
    pub titles: usize,
    pub chapters: usize,
    pub sessions: usize,
    /// Pieces of recognised text.
    pub texts: usize,
}
impl Size {
    pub const SMALL: Self = Self {
        titles: 200,
        chapters: 8_000,
        sessions: 600,
        texts: 500,
    };
    /// What the library must stay instantaneous with.
    pub const LARGE: Self = Self {
        titles: 5_000,
        chapters: 300_000,
        sessions: 40_000,
        texts: 60_000,
    };
}

/// SplitMix64: small, fast, and the same everywhere.
struct Dice(u64);
impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    fn pick<'a, T: ?Sized>(&mut self, list: &[&'a T]) -> &'a T {
        list[self.below(list.len())]
    }
    /// The first ones come up far more often than the last.
    fn skewed(&mut self, n: usize) -> usize {
        let u = (self.next() >> 11) as f64 / (1u64 << 53) as f64;
        ((u * u * u) * n as f64) as usize
    }
}

const ADJECTIVES: &[&str] = &[
    "Silent",
    "Crimson",
    "Last",
    "Wandering",
    "Hidden",
    "Broken",
    "Golden",
    "Seventh",
    "Forgotten",
    "Electric",
    "Paper",
    "Hollow",
    "Midnight",
    "Distant",
    "Burning",
    "Quiet",
    "Iron",
    "Lonely",
    "Endless",
    "Little",
    "Blue",
    "Strange",
    "Frozen",
    "Summer",
    "Winter",
    "Second",
    "Glass",
    "Velvet",
    "Honest",
    "Reckless",
];
const NOUNS: &[&str] = &[
    "Garden",
    "Blade",
    "Alchemist",
    "Ocean",
    "Detective",
    "Kingdom",
    "Orchestra",
    "Library",
    "Traveller",
    "Princess",
    "Machine",
    "Moon",
    "Village",
    "Hunter",
    "Kitchen",
    "Dragon",
    "Station",
    "Promise",
    "Samurai",
    "Island",
    "Letter",
    "Tournament",
    "Witch",
    "Railway",
    "Painter",
    "Shadow",
    "Clockwork",
    "Festival",
    "Lighthouse",
    "Fox",
];
const PLACES: &[&str] = &[
    "of the North",
    "in the Rain",
    "from Another World",
    "of Kamakura",
    "and the Sea",
    "at Dawn",
    "without a Name",
    "of Ashes",
    "in Tokyo",
    "beyond the Wall",
    "for Beginners",
    "of Yesterday",
];
const ROMAJI: &[&str] = &[
    "Kaze", "Hoshi", "Yoru", "Shoujo", "Sekai", "Kimi", "Boku", "Tsuki", "Hana", "Umi", "Densetsu",
    "Bouken", "Yuusha", "Mahou", "Kuro", "Shiro", "Inu", "Neko", "Senshi", "Ryuu", "Kokoro",
    "Sora", "Natsu", "Fuyu", "Machi",
];
const PARTICLES: &[&str] = &["no", "to", "wa", "ga", "ni"];
const KANA: &[&str] = &[
    "ナルト",
    "ハイキュー",
    "よつばと",
    "バガボンド",
    "カイジ",
    "ドロヘドロ",
    "ベルセルク",
    "モンスター",
    "スラムダンク",
    "ピンポン",
    "ギンガ",
    "ネコ",
];
const KANJI: &[&str] = &[
    "進撃",
    "巨人",
    "銀河",
    "英雄",
    "伝説",
    "鋼",
    "錬金術師",
    "東京",
    "喰種",
    "約束",
    "寄生",
    "獣",
    "惑星",
    "少女",
    "革命",
    "剣",
    "風",
    "谷",
    "夜",
    "桜",
];
const FAMILY: &[&str] = &[
    "Tanaka",
    "Suzuki",
    "Kimura",
    "Itou",
    "Watanabe",
    "Yamamoto",
    "Nakamura",
    "Kobayashi",
    "Rossi",
    "Bianchi",
    "Park",
    "Kim",
    "Lee",
    "Chen",
    "Dubois",
    "Moreau",
    "Silva",
    "Novak",
    "Arai",
    "Mori",
    "Ueda",
    "Hayashi",
];
const GIVEN: &[&str] = &[
    "Akira", "Naoko", "Kentarou", "Yuki", "Hiroshi", "Rei", "Mio", "Sora", "Anna", "Marco", "Jin",
    "Seo-yeon", "Wei", "Claire", "Luca", "Ema", "Takeshi", "Haruka", "Rumiko", "Osamu",
];
const GENRES: &[&str] = &[
    "Action",
    "Drama",
    "Romance",
    "Comedy",
    "Fantasy",
    "Slice of Life",
    "Adventure",
    "School Life",
    "Supernatural",
    "Mystery",
    "Sci-Fi",
    "Horror",
    "Psychological",
    "Sports",
    "Historical",
    "Seinen",
    "Shounen",
    "Shoujo",
    "Josei",
    "Isekai",
    "Martial Arts",
    "Mecha",
    "Music",
    "Cooking",
    "Tragedy",
    "Thriller",
    "Medical",
    "Military",
    "Crime",
    "Samurai",
];
const WORDS: &[&str] = &[
    "a",
    "the",
    "young",
    "village",
    "discovers",
    "secret",
    "war",
    "between",
    "two",
    "families",
    "must",
    "learn",
    "to",
    "trust",
    "again",
    "after",
    "years",
    "alone",
    "with",
    "nothing",
    "but",
    "an",
    "old",
    "sword",
    "and",
    "friend",
    "who",
    "never",
    "forgot",
    "city",
    "where",
    "every",
    "night",
    "someone",
    "vanishes",
    "is",
    "looking",
    "for",
    "answers",
];
const LINES: &[&str] = &[
    "お前は誰だ",
    "魔法が使えるのか",
    "もう遅い、逃げろ！",
    "約束を忘れないで",
    "Where did everyone go?",
    "I won't lose this time.",
    "It was the summer of that year",
    "Non posso crederci",
    "Dove sono finiti tutti?",
    "この剣は渡さない",
    "明日また来るよ",
    "That is not what I meant!",
];
const STATES: [ReadingState; 8] = [
    ReadingState::Reading,
    ReadingState::Reading,
    ReadingState::Reading,
    ReadingState::Planned,
    ReadingState::Planned,
    ReadingState::Completed,
    ReadingState::Paused,
    ReadingState::Dropped,
];

fn title(d: &mut Dice) -> (String, Vec<(String, &'static str)>) {
    let english = |d: &mut Dice| match d.below(4) {
        0 => format!("{} {}", d.pick(ADJECTIVES), d.pick(NOUNS)),
        1 => format!(
            "The {} {} {}",
            d.pick(ADJECTIVES),
            d.pick(NOUNS),
            d.pick(PLACES)
        ),
        2 => format!("{} {}", d.pick(NOUNS), d.pick(PLACES)),
        _ => format!(
            "{} {} & {}",
            d.pick(ADJECTIVES),
            d.pick(NOUNS),
            d.pick(NOUNS)
        ),
    };
    let romaji = |d: &mut Dice| {
        let mut s = format!(
            "{} {} {}",
            d.pick(ROMAJI),
            d.pick(PARTICLES),
            d.pick(ROMAJI)
        );
        if d.chance(30) {
            s = format!("{s} {} {}", d.pick(PARTICLES), d.pick(ROMAJI));
        }
        s
    };
    let japanese = |d: &mut Dice| {
        if d.chance(40) {
            format!("{}{}", d.pick(KANA), d.below(90) + 1)
        } else {
            format!("{}の{}{}", d.pick(KANJI), d.pick(KANJI), d.pick(KANJI))
        }
    };
    let mut aliases = Vec::new();
    let name = match d.below(10) {
        0..=5 => {
            if d.chance(40) {
                aliases.push((romaji(d), "ja-Latn"));
            }
            english(d)
        }
        6..=7 => {
            if d.chance(60) {
                aliases.push((english(d), "en"));
            }
            romaji(d)
        }
        _ => {
            if d.chance(70) {
                aliases.push((english(d), "en"));
            }
            japanese(d)
        }
    };
    if d.chance(20) {
        aliases.push((japanese(d), "ja"));
    }
    let name = if d.chance(12) {
        format!("{name} {}", d.below(6) + 2)
    } else {
        name
    };
    (name, aliases)
}

/// Fill an empty profile. `now` is the moment everything is told from.
pub fn fill(db: &Database, size: Size, seed: u64, now: Timestamp) -> Result<()> {
    db.write(|tx| {
        // One statement per chapter in the triggers would take most of the time: the
        // counters and the index of chapter titles are built at the end instead.
        let triggers = row::collect(
            tx,
            "SELECT name,sql FROM sqlite_master WHERE type='trigger' AND tbl_name='chapter' AND name LIKE '%chapter_insert'",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )?;
        for (name, _) in &triggers {
            tx.execute_batch(&format!("DROP TRIGGER {name}"))?;
        }
        let mut d = Dice(seed);
        sources(tx)?;
        shelves(tx)?;
        let all = size.titles + size.titles / 10;
        let mut lengths = Vec::with_capacity(all);
        for n in 0..all {
            // Many short titles, a few with a thousand chapters.
            lengths.push(if n % 50 == 0 { 400 + d.below(800) } else { 1 + d.skewed(200) });
        }
        let sum: usize = lengths.iter().sum();
        let mut left = size.chapters;
        for (n, length) in lengths.iter_mut().enumerate() {
            let share = if n + 1 == all { left } else { (*length * size.chapters / sum.max(1)).max(1).min(left) };
            left -= share;
            *length = share;
        }
        let mut read = Vec::new();
        for (n, length) in lengths.into_iter().enumerate() {
            book(tx, &mut d, n, n < size.titles, length, now, &mut read)?;
        }
        sessions(tx, &mut d, &read, size.sessions, now)?;
        texts(tx, &mut d, &read, size.texts)?;
        for (_, sql) in &triggers {
            tx.execute_batch(sql)?;
        }
        tx.execute_batch("INSERT INTO chapter_fts(chapter_fts) VALUES('rebuild')")?;
        for id in row::collect(tx, "SELECT id FROM manga", [], |r| r.get(0).map(MangaId))? {
            recount(tx, id)?;
        }
        tx.execute_batch("UPDATE manga SET modified=0")?;
        Ok(())
    })?;
    db.tidy()
}

const LANGUAGES: [&str; 10] = [
    "en", "en", "en", "it", "ja", "es", "pt-BR", "fr", "ko", "zh",
];
fn source_id(n: usize) -> i64 {
    // Real identifiers use all 64 bits.
    7_309_872_737_163_460_316 - n as i64 * 1_000_003_000_007
}
fn sources(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "INSERT INTO repo(url,fingerprint,validators,catalog,name) VALUES('https://example.org/fixture','00','{}','{}','Fixture')",
        [],
    )?;
    let repo = tx.last_insert_rowid();
    for n in 0..40 {
        let package = format!("fixture.source{n}");
        tx.execute(
            "INSERT INTO install(package,repo,version,hash,classes,sources,name,version_name) VALUES(?,?,1,?,'','[]',?,'1.6.1')",
            params![package, repo, format!("{n:064}"), format!("Fixture {n}")],
        )?;
        tx.execute(
            "INSERT INTO source(id,package,name,language) VALUES(?,?,?,?)",
            params![
                source_id(n),
                package,
                format!("{} Scans", NOUNS[n % NOUNS.len()]),
                LANGUAGES[n % LANGUAGES.len()]
            ],
        )?;
    }
    Ok(())
}
const CATEGORIES: [&str; 8] = [
    "Reading", "Weekend", "Classics", "To buy", "Shared", "Webtoon", "Finished", "Someday",
];
const TAGS: [&str; 10] = [
    "great art",
    "slow",
    "reread",
    "gift",
    "library",
    "funny",
    "dark",
    "short",
    "borrowed",
    "recommended",
];
fn shelves(tx: &Transaction<'_>) -> Result<()> {
    for (n, name) in CATEGORIES.iter().enumerate() {
        tx.execute(
            "INSERT INTO category(name,position) VALUES(?,?)",
            params![name, n as i64],
        )?;
    }
    for (n, name) in TAGS.iter().enumerate() {
        tx.execute(
            "INSERT INTO tag(name,color) VALUES(?,?)",
            params![name, 0x1f_4a2b * (n as i64 + 1) % 0xff_ffff],
        )?;
    }
    for (n, name) in ["Favourite endings", "Borrowed from friends"]
        .iter()
        .enumerate()
    {
        tx.execute(
            "INSERT INTO collection(name,position) VALUES(?,?)",
            params![name, n as i64],
        )?;
    }
    let smart = [
        (
            "Almost done",
            Rule::All(vec![
                Rule::is(RuleField::Progress, RuleOp::AtLeast, 80),
                Rule::is(RuleField::Unread, RuleOp::AtLeast, 1),
            ]),
        ),
        (
            "Forgotten",
            Rule::All(vec![
                Rule::is(RuleField::State, RuleOp::Is, ReadingState::Reading.code()),
                Rule::is(RuleField::ReadDays, RuleOp::AtLeast, 90),
            ]),
        ),
        (
            "Drama and mystery",
            Rule::Any(vec![
                Rule::is(RuleField::Genre, RuleOp::Is, "Drama"),
                Rule::is(RuleField::Genre, RuleOp::Is, "Mystery"),
            ]),
        ),
    ];
    for (n, (name, rule)) in smart.iter().enumerate() {
        check_rule(rule)?;
        tx.execute(
            "INSERT INTO collection(name,rule,position) VALUES(?,?,?)",
            params![name, serde_json::to_string(rule)?, n as i64 + 2],
        )?;
    }
    Ok(())
}

struct ReadChapter {
    manga: i64,
    chapter: i64,
    title: String,
    source: i64,
    language: String,
    pages: i64,
}
fn book(
    tx: &Transaction<'_>,
    d: &mut Dice,
    n: usize,
    kept: bool,
    length: usize,
    now: Timestamp,
    read: &mut Vec<ReadChapter>,
) -> Result<()> {
    let (name, aliases) = title(d);
    let site = d.skewed(40);
    let source = source_id(site);
    let language = LANGUAGES[site % LANGUAGES.len()];
    let person = |d: &mut Dice| format!("{} {}", d.pick(FAMILY), d.pick(GIVEN));
    let author = d.chance(92).then(|| person(d));
    let artist = if d.chance(70) {
        author.clone()
    } else {
        d.chance(80).then(|| person(d))
    };
    let mut genres: Vec<&str> = Vec::new();
    for _ in 0..2 + d.below(5) {
        let g = GENRES[d.skewed(GENRES.len())];
        if !genres.contains(&g) {
            genres.push(g);
        }
    }
    let description: Vec<&str> = (0..30 + d.below(70)).map(|_| d.pick(WORDS)).collect();
    let state = if kept {
        STATES[d.below(STATES.len())]
    } else {
        ReadingState::Unset
    };
    let publication = match d.below(10) {
        0..=5 => Publication::Ongoing,
        6..=7 => Publication::Completed,
        8 => Publication::Hiatus,
        _ => Publication::Unknown,
    };
    let kind = match language {
        "ko" => ContentKind::Manhwa,
        "zh" => ContentKind::Manhua,
        _ => ContentKind::Manga,
    };
    let day = 86_400;
    let added = now.0 - (d.skewed(1500) as i64 + 1) * day;
    let id: i64 = tx
        .prepare_cached(
            "INSERT INTO manga(package,source,url,title,sort_key,author,artist,genres,publication,kind,language,year,state,
               rating,pinned,added,refreshed,cover_revision,tint,favorite,cover_url,notes,description)
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,1,?,?,?,?,?) RETURNING id",
        )?
        .query_row(
            params![
                format!("fixture.source{site}"),
                source,
                format!("/title/{n}"),
                name,
                text::sort_key(&name),
                author,
                artist,
                serde_json::to_string(&genres)?,
                publication.code(),
                kind.code(),
                language,
                d.chance(85).then(|| 2026 - d.skewed(45) as i64),
                state.code(),
                (kept && d.chance(35)).then(|| 40 + d.below(61) as i64),
                kept && d.chance(1),
                kept.then_some(added),
                now.0 - d.below(5 * 86_400) as i64,
                (d.next() & 0xff_ffff) as i64,
                kept,
                format!("https://example.org/covers/{n}.jpg"),
                if d.chance(3) { "Ask Giulia about the ending" } else { "" },
                description.join(" "),
            ],
            |r| r.get(0),
        )?;
    for genre in &genres {
        row::execute(tx, "INSERT INTO manga_genre VALUES(?,?)", &[&id, genre])?;
    }
    for (role, who) in [(0, &author), (1, &artist)] {
        if let Some(who) = who {
            row::execute(
                tx,
                "INSERT INTO manga_person VALUES(?,?,?)",
                &[&id, who, &role],
            )?;
        }
    }
    for (alias, language) in &aliases {
        row::execute(
            tx,
            "INSERT INTO manga_alias VALUES(?,?,?) ON CONFLICT DO NOTHING",
            &[&id, alias, language],
        )?;
    }
    if kept {
        if d.chance(60) {
            let name = CATEGORIES[d.skewed(CATEGORIES.len())];
            row::execute(tx, "INSERT INTO membership VALUES(?,?)", &[&id, &name])?;
        }
        for tag in 1..=TAGS.len() as i64 {
            if d.chance(4) {
                row::execute(tx, "INSERT INTO manga_tag VALUES(?,?)", &[&id, &tag])?;
            }
        }
        if d.chance(2) {
            let list = 1 + d.below(2) as i64;
            row::execute(
                tx,
                "INSERT INTO collection_item VALUES(?,?,?)",
                &[&list, &id, &(n as i64)],
            )?;
        }
    }

    // Read up to a point, the last visit somewhere in the past.
    let done = match state {
        ReadingState::Completed => length,
        ReadingState::Reading | ReadingState::Paused | ReadingState::Dropped => d.below(length + 1),
        _ => usize::from(!kept && d.chance(30)).min(length),
    };
    let last = now.0 - (d.skewed(700) as i64) * day - d.below(86_400) as i64;
    let every = [1, 7, 7, 7, 14, 30, 30][d.below(7)] * day;
    let newest = now.0
        - if publication == Publication::Ongoing {
            d.below(20) as i64 * day
        } else {
            (30 + d.below(900) as i64) * day
        };
    let volumes = d.chance(45);
    let groups = d.below(3) + 1;
    let group = d.below(300);
    let mut insert = tx.prepare_cached(
        "INSERT INTO chapter(manga,url,title,number,volume,scanlator,uploaded,fetched,position,pages,offline,progress,
           visited,finished,bookmark,bytes) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) RETURNING id",
    )?;
    for c in 0..length {
        let number = c as i64 + 1;
        let volume = volumes.then_some(c as i64 / 9 + 1);
        let named = d
            .chance(35)
            .then(|| format!("{} {}", d.pick(ADJECTIVES), d.pick(NOUNS)));
        let mut label = volume.map_or_else(
            || format!("Chapter {number}"),
            |v| format!("Vol.{v} Ch.{number}"),
        );
        if let Some(named) = named {
            label = format!("{label} - {named}");
        }
        let uploaded = newest - (length - 1 - c) as i64 * every - d.below(40_000) as i64;
        let pages = 12 + d.below(40) as i64;
        let finished = c < done;
        let visited = (c <= done && (done > 0 || state == ReadingState::Reading))
            .then(|| last - (done.saturating_sub(c)) as i64 * day / 3);
        let offline = kept && c >= done && c < done + 3 && d.chance(15);
        let scanlator = d.chance(90).then(|| {
            format!(
                "{} Scans {}",
                NOUNS[(group + c / 40 % groups) % NOUNS.len()],
                group / NOUNS.len() + 1
            )
        });
        let chapter: i64 = insert.query_row(
            params![
                id,
                format!("/title/{n}/{number}"),
                label,
                number as f64,
                volume.map(|v| v as f64),
                scanlator,
                uploaded,
                (uploaded > added).then_some(uploaded + 7200),
                (length - 1 - c) as i64,
                (finished || visited.is_some() || offline).then_some(pages),
                offline,
                if finished {
                    pages
                } else if visited.is_some() {
                    pages / 3 + 1
                } else {
                    0
                },
                visited,
                finished,
                d.chance(1),
                if offline { pages * 400_000 } else { 0 },
            ],
            |r| r.get(0),
        )?;
        if finished {
            read.push(ReadChapter {
                manga: id,
                chapter,
                title: name.clone(),
                source,
                language: language.to_owned(),
                pages,
            });
        }
        if kept && uploaded > now.0 - 21 * day {
            let seen = uploaded < now.0 - 3 * day;
            row::execute(
                tx,
                "INSERT INTO release VALUES(?,?,?,?)",
                &[&chapter, &id, &(uploaded + 7200).min(now.0), &seen],
            )?;
        }
    }
    Ok(())
}

fn sessions(
    tx: &Transaction<'_>,
    d: &mut Dice,
    read: &[ReadChapter],
    count: usize,
    now: Timestamp,
) -> Result<()> {
    if read.is_empty() {
        return Ok(());
    }
    let mut insert = tx.prepare_cached(
        "INSERT INTO session(manga,chapter,title,source,language,started,seconds,pages,completed) VALUES(?,?,?,?,?,?,?,?,1)",
    )?;
    let step = (read.len() / count.max(1)).max(1);
    for n in 0..count {
        let r = &read[(n * step + d.below(step)) % read.len()];
        // Mostly in the evening.
        let hour = [7, 8, 13, 18, 20, 21, 21, 22, 22, 23][d.below(10)];
        let day = now.0 - d.below(1100) as i64 * 86_400;
        let started = day - day.rem_euclid(86_400) + hour * 3600 + d.below(3600) as i64;
        let seconds = r.pages * (9 + d.below(12) as i64);
        insert.execute(params![
            r.manga,
            r.chapter,
            r.title,
            r.source,
            r.language,
            started.min(now.0 - seconds),
            seconds,
            r.pages
        ])?;
    }
    Ok(())
}
fn texts(tx: &Transaction<'_>, d: &mut Dice, read: &[ReadChapter], count: usize) -> Result<()> {
    if read.is_empty() {
        return Ok(());
    }
    for n in 0..count.div_ceil(8) {
        let (chapter, page) = (
            read[n * 7 % read.len()].chapter,
            (n * 7 / read.len()) as i64,
        );
        if row::execute(
            tx,
            "INSERT OR IGNORE INTO ocr_page VALUES(?,?,'fixture','ja',1)",
            &[&chapter, &page],
        )? == 0
        {
            continue;
        }
        for position in 0..8i64 {
            let line = format!("{} {}", d.pick(LINES), d.pick(LINES));
            row::execute(
                tx,
                "INSERT INTO ocr_region(chapter,page,position,x,y,w,h,text) VALUES(?,?,?,40,?,300,90,?)",
                &[&chapter, &page, &position, &(position * 120), &line],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{StatsRange, Zone, testing::Fixture};
    use sumiya_core::LibraryQuery;

    #[test]
    fn the_same_seed_gives_the_same_library() {
        let now = Timestamp::now();
        let make = |seed| {
            let t = Fixture::new();
            fill(t.lib.database(), Size::SMALL, seed, now).unwrap();
            t
        };
        let (one, two, other) = (make(1), make(1), make(2));
        let list = |t: &Fixture| t.lib.summaries(&LibraryQuery::default()).unwrap();
        assert_eq!(list(&one), list(&two));
        assert_ne!(list(&one), list(&other));
        assert_eq!(list(&one).len(), Size::SMALL.titles);
        let chapters: u32 = one
            .lib
            .database()
            .read(|db| row::count(db, "SELECT count(*) FROM chapter", []))
            .unwrap();
        assert_eq!(chapters as usize, Size::SMALL.chapters);
        let stats = one
            .lib
            .statistics(StatsRange::default(), &Zone::fixed(3600))
            .unwrap();
        assert!(stats.totals.chapters > 100 && !stats.genres.is_empty());
        assert!(one.lib.collections().unwrap().iter().all(|c| c.count > 0));
        assert!(!one.lib.search("garden", 10).unwrap().titles.is_empty());
        let matches = one
            .lib
            .database()
            .read(|db| {
                let (id, alias): (i64, String) = db.query_row(
                    "SELECT manga,title FROM manga_alias WHERE language='en' LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                row::count(
                    db,
                    "SELECT count(*) FROM manga_fts WHERE rowid=? AND manga_fts MATCH ?",
                    params![id, format!("alias : \"{alias}\"")],
                )
            })
            .unwrap();
        assert_eq!(matches, 1);
        assert!(
            !one.lib
                .releases(None, 10, &Zone::fixed(0))
                .unwrap()
                .is_empty()
        );
        assert!(one.lib.database().check().unwrap().ok);
        // The counters agree with a fresh count.
        let wrong: u32 = one
            .lib
            .database()
            .read(|db| {
                row::count(
                    db,
                    "SELECT count(*) FROM manga_stat t WHERE total!=(SELECT count(*) FROM chapter WHERE manga=t.manga)
                     OR unread!=(SELECT count(*) FROM chapter WHERE manga=t.manga AND NOT finished)",
                    [],
                )
            })
            .unwrap();
        assert_eq!(wrong, 0);
    }
}
