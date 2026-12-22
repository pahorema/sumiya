//! The real dictionary, from the lists in `runtime/models-ai/dictionary`.
use std::{path::PathBuf, time::Instant};
use sumiya_ai::dictionary::{Change, Dictionary};
use sumiya_core::{Ctl, Priority};

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../runtime/models-ai/dictionary")
}
fn open() -> Dictionary {
    let start = Instant::now();
    let dictionary = Dictionary::open(&folder(), &Ctl::new(Priority::Visible)).unwrap();
    println!("open {:.0} ms", start.elapsed().as_secs_f64() * 1000.);
    dictionary
}

#[test]
#[ignore = "needs the dictionary part"]
fn words_under_the_pointer() {
    let d = open();
    for (sentence, at, spelling, length, change) in [
        ("だから昨日早く寝ろって言ったのに。", 3, "昨日", 2, None),
        (
            "だから昨日早く寝ろって言ったのに。",
            8,
            "寝る",
            2,
            Some(Change::Imperative),
        ),
        (
            "だから昨日早く寝ろって言ったのに。",
            11,
            "言う",
            3,
            Some(Change::Past),
        ),
        ("俺は絶対に諦めない。", 3, "絶対に", 3, None),
        (
            "俺は絶対に諦めない。",
            6,
            "諦める",
            4,
            Some(Change::Negative),
        ),
        (
            "魔法の剣を持つ勇者よ、立ち上がれ！",
            13,
            "立ち上がる",
            5,
            Some(Change::Imperative),
        ),
        (
            "明日の朝、駅前で会いましょう。",
            9,
            "会う",
            6,
            Some(Change::Volitional),
        ),
        ("ご飯食べちゃった", 3, "食べる", 6, Some(Change::Past)),
    ] {
        let start = Instant::now();
        let found = d.look_up(sentence, at).unwrap();
        let time = start.elapsed();
        let first = found
            .words
            .first()
            .unwrap_or_else(|| panic!("nothing in {sentence} at {at}"));
        println!(
            "{spelling}: {:?} {:?} {:?}",
            first.word.senses[0].meanings, first.changes, time
        );
        assert!(
            first.word.spellings.iter().any(|s| s.text == spelling),
            "{sentence} {at}: {first:?}"
        );
        assert_eq!(first.length, length, "{sentence} {at}");
        assert_eq!(first.changes.first().copied(), change, "{sentence} {at}");
        assert!(!found.kanji.is_empty());
    }
    let love = d.kanji('愛').unwrap().unwrap();
    assert_eq!((love.strokes, love.grade), (13, Some(4)));
    assert!(love.on.contains(&"アイ".to_owned()) && !love.meanings.is_empty());
    assert!(
        d.search("たべ", 10)
            .unwrap()
            .iter()
            .any(|w| w.readings.iter().any(|r| r.text == "たべる"))
    );
    assert!(d.look_up("", 0).unwrap().words.is_empty());
}

#[test]
#[ignore = "needs the dictionary part"]
fn readings_over_sentences() {
    let d = open();
    let known: [(&str, &[(&str, &str)]); 24] = [
        ("それは秘密です！", &[("秘密", "ひみつ")]),
        (
            "おい、起きろ！もう八時だぞ！",
            &[("起", "お"), ("八時", "はちじ")],
        ),
        (
            "だから昨日早く寝ろって言ったのに。",
            &[
                ("昨日", "きのう"),
                ("早", "はや"),
                ("寝", "ね"),
                ("言", "い"),
            ],
        ),
        (
            "まったく、誰に似たんだか。",
            &[("誰", "だれ"), ("似", "に")],
        ),
        (
            "まさか、お前が犯人だったとは…！",
            &[("前", "まえ"), ("犯人", "はんにん")],
        ),
        (
            "この村には近づくなと言ったはずだ。",
            &[("村", "むら"), ("近", "ちか"), ("言", "い")],
        ),
        (
            "魔法の剣を持つ勇者よ、立ち上がれ！",
            &[
                ("魔法", "まほう"),
                ("剣", "けん"),
                ("持", "も"),
                ("勇者", "ゆうしゃ"),
                ("立", "た"),
                ("上", "あ"),
            ],
        ),
        ("ずっと前から好きでした。", &[("前", "まえ"), ("好", "す")]),
        ("ちょっと待ってください！", &[("待", "ま")]),
        (
            "俺は絶対に諦めない。",
            &[("俺", "おれ"), ("絶対", "ぜったい"), ("諦", "あきら")],
        ),
        (
            "明日の朝、駅前で会いましょう。",
            &[
                ("明日", "あした"),
                ("朝", "あさ"),
                ("駅前", "えきまえ"),
                ("会", "あ"),
            ],
        ),
        (
            "お兄ちゃん、ご飯できたよー！",
            &[("兄", "にい"), ("飯", "はん")],
        ),
        (
            "ふふふ、今さら気づいても遅いわ。",
            &[("今", "いま"), ("気", "き"), ("遅", "おそ")],
        ),
        ("逃げるんだ、早く！", &[("逃", "に"), ("早", "はや")]),
        (
            "彼女は毎日学校に行く。",
            &[
                ("彼女", "かのじょ"),
                ("毎日", "まいにち"),
                ("学校", "がっこう"),
                ("行", "い"),
            ],
        ),
        (
            "友達と一緒に映画を見た。",
            &[
                ("友達", "ともだち"),
                ("一緒", "いっしょ"),
                ("映画", "えいが"),
                ("見", "み"),
            ],
        ),
        ("何を考えているんだ？", &[("何", "なに"), ("考", "かんが")]),
        ("誰も来ないじゃないか。", &[("誰", "だれ"), ("来", "こ")]),
        (
            "母さんが病気なんだ。",
            &[("母", "かあ"), ("病気", "びょうき")],
        ),
        (
            "戦う準備はできたか？",
            &[("戦", "たたか"), ("準備", "じゅんび")],
        ),
        (
            "あの人は私の先生です。",
            &[("人", "ひと"), ("私", "わたし"), ("先生", "せんせい")],
        ),
        ("雨が降りそうだ。", &[("雨", "あめ"), ("降", "ふ")]),
        (
            "世界を救うのはお前だ。",
            &[("世界", "せかい"), ("救", "すく"), ("前", "まえ")],
        ),
        ("今日は暑いね。", &[("今日", "きょう"), ("暑", "あつ")]),
    ];
    let (mut right, mut all) = (0, 0);
    let start = Instant::now();
    for (sentence, readings) in known {
        let letters: Vec<char> = sentence.chars().collect();
        let found: Vec<(String, String)> = d
            .furigana(sentence)
            .unwrap()
            .into_iter()
            .map(|r| {
                (
                    letters[r.from..r.from + r.length].iter().collect(),
                    r.reading,
                )
            })
            .collect();
        for (kanji, reading) in readings {
            all += 1;
            if found.iter().any(|(k, r)| k == kanji && r == reading) {
                right += 1;
            } else {
                println!("{sentence}: {kanji} should be {reading}, found {found:?}");
            }
        }
    }
    println!(
        "{right} of {all} readings, {:.1} ms a sentence",
        start.elapsed().as_secs_f64() * 1000. / 24.
    );
    assert!(right * 100 >= all * 95);
}
