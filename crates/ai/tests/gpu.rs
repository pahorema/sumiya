//! The real networks on the real card, from the parts in `runtime/models-ai`. Run one at
//! a time: `cargo test -p sumiya-ai --test gpu -- --ignored --nocapture --test-threads 1`.
mod common;

use common::{Bench, RubyMark, differences, page, runtime};
use std::time::Instant;
use sumiya_ai::{Language, PageText, TEXT_EDITED};
use sumiya_cache::DiskCache;
use sumiya_core::{ChapterId, ContentHash, Ctl, PageId, Paths, Picture, Priority, Settings};
use sumiya_database::Database;

type Text = (&'static str, &'static [RubyMark]);
const JAPANESE: [Text; 6] = [
    (
        "この村には近づくなと言ったはずだ。",
        &[(2, 1, "むら"), (5, 1, "ちか")],
    ),
    ("それは秘密です！", &[(3, 2, "ひみつ")]),
    (
        "俺は絶対に諦めない。",
        &[(0, 1, "おれ"), (2, 2, "ぜったい"), (5, 1, "あきら")],
    ),
    ("明日の朝、駅前で会いましょう。", &[(0, 2, "あした")]),
    (
        "まさか、お前が犯人だったとは…",
        &[(5, 1, "まえ"), (7, 2, "はんにん")],
    ),
    ("おい、起きろ！もう八時だぞ！", &[(3, 1, "お")]),
];
const CHINESE: [Text; 6] = [
    ("你怎么现在才来？我等了你一个小时！", &[]),
    ("对不起，路上堵车了。", &[]),
    ("师父，弟子知错了。", &[]),
    ("这把剑是我爷爷留给我的。", &[]),
    ("等等我！别走！", &[]),
    ("快跑！它们追上来了！", &[]),
];
const TRADITIONAL: [Text; 6] = [
    ("別擔心，我會保護你的。", &[]),
    ("這個世界還有希望嗎？", &[]),
    ("聽說學校後面有鬼！", &[]),
    ("我們終於找到寶藏了！", &[]),
    ("請你再說一遍。", &[]),
    ("龍的眼睛發出紅光。", &[]),
];
const KOREAN: [Text; 6] = [
    ("너 어제 왜 전화 안 받았어?", &[]),
    ("미안해 배터리가 나갔었어", &[]),
    ("거짓말하지 마! 다 봤거든", &[]),
    ("배고파 죽겠어요", &[]),
    ("드디어 찾았다! 전설의 검!", &[]),
    ("빨리 도망쳐!", &[]),
];
const ENGLISH: [Text; 6] = [
    ("WHAT ARE YOU DOING HERE AT THIS HOUR?", &[]),
    ("I told you, I can't sleep without my cat.", &[]),
    ("STAY BEHIND ME!", &[]),
    ("You've got to be kidding me!", &[]),
    ("He's been gone for three years.", &[]),
    ("LOOK OUT!", &[]),
];
const ITALIAN: [Text; 6] = [
    ("MA CHE CI FAI QUI A QUEST'ORA?", &[]),
    (
        "Te l'ho detto, non riesco a dormire senza il mio gatto.",
        &[],
    ),
    ("PERCHÉ NON MI HAI ASPETTATO?", &[]),
    ("Qualunque cosa accada, non voltarti.", &[]),
    ("È così buio quaggiù!", &[]),
    ("ATTENTO!", &[]),
];

fn visible() -> Ctl {
    Ctl::new(Priority::Visible)
}
fn id(index: u32) -> PageId {
    PageId::new(ChapterId(1), index)
}
fn show(b: &Bench) {
    let s = b.engine.stats();
    let total: u64 = s.sessions.iter().map(|s| s.vram >> 20).sum();
    println!("graphics memory: {total} MiB");
    for s in s.sessions {
        println!("  {:>5} MiB {} on {}", s.vram >> 20, s.model, s.provider);
    }
}
/// Error rate in percent. Fails when a balloon is missing or in the wrong place.
fn compare(name: &str, found: &PageText, texts: &[Text]) -> f32 {
    let read: Vec<&str> = found.regions.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(read.len(), texts.len(), "{name}: {read:?}");
    let (mut wrong, mut all) = (0, 0);
    for (r, (t, _)) in read.iter().zip(texts) {
        let (w, n) = differences(r, t);
        if w > 0 {
            println!("  {t} -> {r}");
        }
        wrong += w;
        all += n;
    }
    wrong as f32 * 100. / all as f32
}

#[test]
#[ignore = "GPU"]
fn text_of_every_language() {
    let b = Bench::new(Settings::default());
    let cases: [(&str, &[Text], &str, bool, f32); 9] = [
        ("ja", &JAPANESE, "YuGothB.ttc", true, 34.),
        ("ja", &JAPANESE, "msgothic.ttc", true, 24.),
        ("ja", &JAPANESE, "YuGothM.ttc", false, 30.),
        ("zh", &CHINESE, "msyh.ttc", false, 30.),
        ("zh", &CHINESE, "simsun.ttc", true, 30.),
        ("zh-TW", &TRADITIONAL, "msjh.ttc", true, 30.),
        ("ko", &KOREAN, "malgun.ttf", false, 30.),
        ("en", &ENGLISH, "comic.ttf", false, 30.),
        ("it", &ITALIAN, "comic.ttf", false, 26.),
    ];
    for (n, (language, texts, font, vertical, size)) in cases.into_iter().enumerate() {
        // Without their ruby where rows are horizontal.
        let bare: Vec<Text> = texts
            .iter()
            .map(|(t, r)| (*t, if vertical { *r } else { &[][..] }))
            .collect();
        let picture = page(&bare, font, 0, vertical, size).picture();
        let time = |i: u32| {
            let start = Instant::now();
            let found =
                b.exec
                    .block_on(b.ai.text(id(i), &picture, Some(language), vertical, &visible()));
            (
                found.unwrap_or_else(|e| panic!("{}", e.report())),
                start.elapsed().as_millis(),
            )
        };
        let (found, first) = time(n as u32);
        let (_, again) = time(n as u32);
        let rate = compare(language, &found, texts);
        println!(
            "{language} {font} {size}: {rate:.1}% wrong, {first} ms, {again} ms from the profile"
        );
        assert!(rate < 8., "{language} {font}: {rate}");
        assert_eq!(found.regions[0].vertical, vertical);
        let point = found.regions[1].lines[0].area;
        assert_eq!(found.character_at(point.x + 3., point.y + 3.), Some((1, 0)));
    }
    // Nobody said what language it is.
    for (texts, font, language) in [
        (&KOREAN, "malgun.ttf", Language::Korean),
        (&ITALIAN, "comic.ttf", Language::Italian),
        (&TRADITIONAL, "msjh.ttc", Language::Traditional),
    ] {
        let picture = page(texts, font, 0, false, 30.).picture();
        let found = b
            .exec
            .block_on(b.ai.text(id(90), &picture, None, false, &visible()))
            .unwrap();
        assert_eq!(found.language, Some(language));
    }
    show(&b);
}

/// Pages one below the other, or side by side.
fn joined(pages: &[common::Canvas], down: bool) -> Picture {
    let (w, h) = (pages[0].w, pages[0].h);
    let mut out = common::Canvas::new(
        if down { w } else { w * pages.len() },
        if down { h * pages.len() } else { h },
    );
    for (i, p) in pages.iter().enumerate() {
        let (dx, dy) = if down { (0, i * h) } else { (i * w, 0) };
        for y in 0..h {
            let to = (y + dy) * out.w + dx;
            out.pixels[to..to + w].copy_from_slice(&p.pixels[y * w..(y + 1) * w]);
        }
    }
    out.picture()
}
#[test]
#[ignore = "GPU"]
fn strips_and_double_pages() {
    let b = Bench::new(Settings::default());
    let draw = |texts: &[Text], vertical| {
        page(
            texts,
            if vertical {
                "YuGothB.ttc"
            } else {
                "malgun.ttf"
            },
            0,
            vertical,
            32.,
        )
    };
    // Every balloon once, though the looks at a strip overlap.
    let strip = joined(
        &[
            draw(&KOREAN, false),
            draw(&KOREAN, false),
            draw(&KOREAN, false),
            draw(&KOREAN, false),
        ],
        true,
    );
    let start = Instant::now();
    let found = b
        .exec
        .block_on(b.ai.text(id(0), &strip, Some("ko"), false, &visible()))
        .unwrap();
    println!(
        "strip of {:?}: {} balloons, {} ms",
        strip.size(),
        found.regions.len(),
        start.elapsed().as_millis()
    );
    assert!(compare("strip", &found, &[KOREAN; 4].concat()) < 8.);
    // The right page first, and the place to cut between them.
    let mut reversed = JAPANESE;
    reversed.reverse();
    let spread = joined(&[draw(&reversed, true), draw(&JAPANESE, true)], false);
    let layout = b
        .exec
        .block_on(b.ai.layout(id(1), &spread, true, &visible()))
        .unwrap();
    assert_eq!(layout.panels.len(), 12);
    assert!(
        layout.fold.is_some_and(|x| (x - 1100.).abs() < 25.),
        "{:?}",
        layout.fold
    );
    let found = b
        .exec
        .block_on(b.ai.text(id(1), &spread, Some("ja"), true, &visible()))
        .unwrap();
    println!("double page: {} balloons", found.regions.len());
    assert_eq!(found.regions.len(), 12);
    assert!(found.regions[..2].iter().all(|r| r.area.y < 550.));
}

#[test]
#[ignore = "GPU"]
fn translation_into_the_same_balloons() {
    let mut settings = Settings::default();
    settings.ai.to = "it".into();
    let b = Bench::new(settings);
    assert_eq!(b.ai.target("en"), Language::Italian);
    let run = |i: u32, picture: &Picture, from: &str, to| {
        let start = Instant::now();
        let text = b.exec.block_on(b.ai.translated(
            id(i),
            picture,
            Some(from),
            from == "ja",
            to,
            &visible(),
        ));
        (
            text.unwrap_or_else(|e| panic!("{}", e.report())),
            start.elapsed().as_millis(),
        )
    };
    let cases: [(&str, &[Text], &str, Language); 6] = [
        ("ja", &JAPANESE, "YuGothB.ttc", Language::English),
        ("ja", &JAPANESE, "YuGothB.ttc", Language::Italian),
        ("zh", &CHINESE, "msyh.ttc", Language::Italian),
        ("ko", &KOREAN, "malgun.ttf", Language::Italian),
        ("en", &ENGLISH, "comic.ttf", Language::Italian),
        ("it", &ITALIAN, "comic.ttf", Language::English),
    ];
    for (n, (from, texts, font, to)) in cases.into_iter().enumerate() {
        let picture = page(texts, font, 0, from == "ja", 30.).picture();
        let (text, time) = run(n as u32, &picture, from, to);
        let start = Instant::now();
        let sheet = b
            .exec
            .block_on(b.ai.sheet(&picture, &text, &visible()))
            .unwrap();
        println!(
            "{from} to {to}: {time} ms, laid out in {} ms",
            start.elapsed().as_millis()
        );
        assert_eq!((sheet.letterings.len(), text.regions.len()), (6, 6));
        for (region, lettering) in text.regions.iter().zip(&sheet.letterings) {
            println!(
                "  {} => {}",
                region.text,
                region.translation.as_deref().unwrap_or_default()
            );
            assert!(
                region
                    .translation
                    .as_ref()
                    .is_some_and(|t| !t.is_empty() && *t != region.text)
            );
            assert!(!lettering.crowded && lettering.size >= 8.);
            let around = region.balloon.unwrap_or(region.area).grown(6.);
            assert!(
                lettering
                    .lines
                    .iter()
                    .all(|l| l.x >= around.x && l.x + l.width <= around.right()),
                "{lettering:?}"
            );
        }
    }
    show(&b);
    assert_eq!(
        b.ai.can_translate(Language::Italian, Language::Italian)
            .unwrap_err()
            .message_key(),
        "translate-unavailable"
    );
}

/// Finish some work, and count what had to wait for it.
async fn read_left(
    work: impl Future<Output = std::time::Duration>,
    others: &[tokio::task::JoinHandle<std::time::Duration>],
) -> (std::time::Duration, usize) {
    let time = work.await;
    (time, others.iter().filter(|o| !o.is_finished()).count())
}
#[test]
#[ignore = "GPU"]
fn the_page_on_screen_comes_first() {
    let b = Bench::new(Settings::default());
    let paths = Paths::single(b.folder.path());
    let db = Database::open(&paths.database()).unwrap();
    let results = DiskCache::new(db, "upscaled", paths.upscaled(), "png", 1 << 30);
    let upscaler =
        sumiya_inference::Upscaler::new(b.engine.clone(), results, vec![runtime().join("model")]);
    // The same page with another number written on it, so that nothing is known already.
    let picture = |n: usize| {
        let mut canvas = page(&JAPANESE, "YuGothB.ttc", 0, true, 32.);
        canvas.pixels[..n + 1].fill(0);
        canvas.picture()
    };
    let read = |n: u32, picture: Picture, ctl: Ctl| {
        let ai = b.ai.clone();
        async move {
            let start = Instant::now();
            ai.text(id(n), &picture, Some("ja"), true, &ctl)
                .await
                .unwrap();
            start.elapsed()
        }
    };
    let enlarge = |n: usize, priority| {
        let (upscaler, picture) = (upscaler.clone(), picture(n));
        let request = sumiya_inference::UpscaleRequest {
            content: ContentHash::of(picture.pixels()),
            picture,
            factor: 2,
            profile: sumiya_core::Profile::Speed,
            noise: sumiya_core::Noise::Off,
            overrides: Default::default(),
            focus: None,
        };
        async move {
            let start = Instant::now();
            upscaler
                .upscale(
                    &request,
                    &Ctl::new(priority),
                    sumiya_inference::Updates::None,
                )
                .await
                .unwrap();
            start.elapsed()
        }
    };
    // Drawing the pages takes longer than reading them.
    let waiting: Vec<Picture> = (10..40).map(picture).collect();
    let (urgent, urgent_large) = (
        read(3, picture(4), visible()),
        enlarge(41, Priority::Visible),
    );
    let ahead: Vec<_> = (50..53).map(|n| enlarge(n, Priority::Prefetch)).collect();
    b.exec.block_on(async {
        // Everything is opened once before anything is timed.
        read(0, picture(0), visible()).await;
        enlarge(1, Priority::Visible).await;
        read(1, picture(2), visible()).await;
        let alone = read(2, picture(3), visible()).await;
        let large = enlarge(5, Priority::Visible).await;
        // Thirty pages nobody waits for, then the one on screen.
        let mut others: Vec<_> = (10..)
            .zip(waiting)
            .map(|(n, picture)| tokio::spawn(read(n, picture, Ctl::new(Priority::Background))))
            .collect();
        others.extend(ahead.into_iter().map(tokio::spawn));
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        let busy = read_left(urgent, &others).await;
        println!(
            "a page alone {alone:?}, among others {:?} with {} of 33 still waiting",
            busy.0, busy.1
        );
        let shared = read_left(urgent_large, &others).await;
        println!(
            "enlarging alone {large:?}, among others {:?} with {} of 33 still waiting",
            shared.0, shared.1
        );
        // Reading takes the card a few times, and each time a tile of an enlargement may be
        // on it. On a slow card one of those takes longer than the reading.
        assert!(busy.1 >= 15 && busy.0 < (alone * 8).max(large / 2));
        for other in others {
            other.await.unwrap();
        }
    });
    show(&b);
}

#[test]
#[ignore = "GPU"]
fn corrections_stay_and_work_can_be_stopped() {
    let b = Bench::new(Settings::default());
    let picture = page(&JAPANESE, "YuGothB.ttc", 0, true, 32.).picture();
    let stopped = visible();
    stopped.cancel.cancel();
    let error = b
        .exec
        .block_on(b.ai.text(id(5), &picture, Some("ja"), true, &stopped))
        .unwrap_err();
    assert!(error.is_cancelled());
    let text = b
        .exec
        .block_on(b.ai.text(id(5), &picture, Some("ja"), true, &visible()))
        .unwrap();
    // This profile has no chapter, so there is nothing to correct in it.
    assert!(
        text.regions
            .iter()
            .all(|r| r.id == 0 && r.edited & TEXT_EDITED == 0)
    );
    assert!(
        b.exec
            .block_on(b.ai.correct_text(1, "x".into(), &visible()))
            .is_err()
    );
}

/// Pages from a folder, one JSON object each, for measuring on real comics:
/// `SUMIYA_TEST_PAGES` is `language=folder`, separated by `;`.
#[test]
#[ignore = "GPU"]
fn pages_from_folders() {
    let Ok(list) = std::env::var("SUMIYA_TEST_PAGES") else {
        return;
    };
    let b = Bench::new(Settings::default());
    let mut n = 0;
    for (language, folder) in list.split(';').filter_map(|e| e.split_once('=')) {
        let (language, start) = language.split_once('/').unwrap_or((language, ""));
        let mut files: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        files.sort();
        for file in files {
            let name = file.file_name().unwrap().to_string_lossy().into_owned();
            if !name.starts_with(start) || !(name.ends_with(".png") || name.ends_with(".jpg")) {
                continue;
            }
            n += 1;
            let image = image::open(&file).unwrap().to_rgba8();
            let picture =
                Picture::inspect(image.width(), image.height(), image.into_raw()).unwrap();
            let read = || {
                let start = Instant::now();
                let text = b
                    .exec
                    .block_on(b.ai.text(
                        id(n),
                        &picture,
                        Some(language),
                        language == "ja",
                        &visible(),
                    ))
                    .unwrap();
                (text, start.elapsed().as_millis())
            };
            // First read of this page, then the same page from the profile.
            let (text, cold) = read();
            let (_, warm) = read();
            let regions: Vec<_> = text
                .regions
                .iter()
                .map(|r| serde_json::json!({"text": r.text, "sure": r.sure}))
                .collect();
            println!(
                "{}",
                serde_json::json!({"file": file, "language": language, "cold": cold, "warm": warm, "regions": regions})
            );
        }
    }
    show(&b);
}
