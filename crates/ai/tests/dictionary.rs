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
