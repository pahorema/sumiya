//! From a word as it stands in a sentence to the form a dictionary lists.
use std::sync::LazyLock;

/// Kinds of words that change their ending, as a set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Class(pub u8);
impl Class {
    pub const NONE: Self = Self(0);
    /// 食べる: only the last kana changes.
    pub const ICHIDAN: Self = Self(1);
    /// 書く, 話す, 読む…
    pub const GODAN: Self = Self(2);
    /// する and words made with it.
    pub const SURU: Self = Self(4);
    pub const KURU: Self = Self(8);
    /// 高い, and everything ending in ない or たい.
    pub const ADJECTIVE: Self = Self(16);
    /// The connecting form 食べて, which other verbs attach to.
    const TE: Self = Self(32);
    const ANY: Self = Self(63);
    const fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    pub const fn meets(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}
/// What the tags of the word list say.
pub fn class_of<'a>(tags: impl IntoIterator<Item = &'a str>) -> Class {
    tags.into_iter().fold(Class::NONE, |all, tag| {
        all.or(match tag {
            "v1" | "v1-s" => Class::ICHIDAN,
            "vs" | "vs-i" | "vs-s" | "vs-c" => Class::SURU,
            "vk" => Class::KURU,
            "adj-i" | "adj-ix" | "aux-adj" => Class::ADJECTIVE,
            t if t.starts_with("v5") => Class::GODAN,
            _ => Class::NONE,
        })
    })
}

/// What an ending adds to the meaning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Change {
    Negative,
    Polite,
    Past,
    Te,
    Progressive,
    Completed,
    Wish,
    Potential,
    Passive,
    Causative,
    Volitional,
    Conditional,
    Imperative,
    Prohibition,
    Adverb,
    Noun,
    TooMuch,
    Seems,
    While,
    Easy,
    Hard,
    Request,
    Trying,
    Preparing,
    Coming,
    Suru,
}
impl Change {
    /// The message that names it.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Negative => "dictionary-form-negative",
            Self::Polite => "dictionary-form-polite",
            Self::Past => "dictionary-form-past",
            Self::Te => "dictionary-form-te",
            Self::Progressive => "dictionary-form-progressive",
            Self::Completed => "dictionary-form-completed",
            Self::Wish => "dictionary-form-wish",
            Self::Potential => "dictionary-form-potential",
            Self::Passive => "dictionary-form-passive",
            Self::Causative => "dictionary-form-causative",
            Self::Volitional => "dictionary-form-volitional",
            Self::Conditional => "dictionary-form-conditional",
            Self::Imperative => "dictionary-form-imperative",
            Self::Prohibition => "dictionary-form-prohibition",
            Self::Adverb => "dictionary-form-adverb",
            Self::Noun => "dictionary-form-noun",
            Self::TooMuch => "dictionary-form-too-much",
            Self::Seems => "dictionary-form-seems",
            Self::While => "dictionary-form-while",
            Self::Easy => "dictionary-form-easy",
            Self::Hard => "dictionary-form-hard",
            Self::Request => "dictionary-form-request",
            Self::Trying => "dictionary-form-trying",
            Self::Preparing => "dictionary-form-preparing",
            Self::Coming => "dictionary-form-coming",
            Self::Suru => "dictionary-form-suru",
        }
    }
}

struct Rule {
    ending: String,
    base: String,
    /// What the shorter word must be able to be, and what the longer one counts as.
    gives: Class,
    takes: Class,
    change: Change,
}

/// The nine rows: ending in the list, then with a, i, e and o, then the sound before
/// て and た.
const ROWS: [(&str, [&str; 4], &str, bool); 9] = [
    ("う", ["わ", "い", "え", "お"], "っ", false),
    ("く", ["か", "き", "け", "こ"], "い", false),
    ("ぐ", ["が", "ぎ", "げ", "ご"], "い", true),
    ("す", ["さ", "し", "せ", "そ"], "し", false),
    ("つ", ["た", "ち", "て", "と"], "っ", false),
    ("ぬ", ["な", "に", "ね", "の"], "ん", true),
    ("ぶ", ["ば", "び", "べ", "ぼ"], "ん", true),
    ("む", ["ま", "み", "め", "も"], "ん", true),
    ("る", ["ら", "り", "れ", "ろ"], "っ", false),
];

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(rules);

fn rules() -> Vec<Rule> {
    use Change as C;
    const V1: Class = Class::ICHIDAN;
    const V5: Class = Class::GODAN;
    const ADJ: Class = Class::ADJECTIVE;
    const NO: Class = Class::NONE;
    let mut out: Vec<Rule> = Vec::new();
    let mut add = |ending: &str, base: &str, gives: Class, takes: Class, change: Change| {
        out.push(Rule {
            ending: ending.to_owned(),
            base: base.to_owned(),
            gives,
            takes,
            change,
        });
    };
    // Endings after the stem that ends in "a": 書か-ない.
    let after_a = [
        ("ない", ADJ, C::Negative),
        ("ず", NO, C::Negative),
        ("ずに", NO, C::Negative),
        ("ぬ", NO, C::Negative),
        ("ん", NO, C::Negative),
        ("ねえ", NO, C::Negative),
        ("ねぇ", NO, C::Negative),
        ("れる", V1, C::Passive),
        ("せる", V1, C::Causative),
        ("す", V5, C::Causative),
    ];
    // After the stem that ends in "i", and after the bare stem of 食べる: 書き-ます.
    let after_i = [
        ("ます", NO, C::Polite),
        ("ました", NO, C::Past),
        ("ません", NO, C::Negative),
        ("ませんでした", NO, C::Negative),
        ("ましょう", NO, C::Volitional),
        ("まして", NO, C::Te),
        ("たい", ADJ, C::Wish),
        ("たがる", V5, C::Wish),
        ("すぎる", V1, C::TooMuch),
        ("過ぎる", V1, C::TooMuch),
        ("ながら", NO, C::While),
        ("なさい", NO, C::Request),
        ("な", NO, C::Request),
        ("そう", NO, C::Seems),
        ("やすい", ADJ, C::Easy),
        ("にくい", ADJ, C::Hard),
        ("", NO, C::Noun),
    ];
    for (u, [a, i, e, o], sound, soft) in ROWS {
        for (ending, takes, change) in after_a {
            add(&format!("{a}{ending}"), u, V5, takes, change);
        }
        for (ending, takes, change) in after_i {
            add(&format!("{i}{ending}"), u, V5, takes, change);
        }
        let (te, ta) = if soft { ("で", "だ") } else { ("て", "た") };
        add(&format!("{sound}{te}"), u, V5, Class::TE, C::Te);
        for (ending, change) in [("", C::Past), ("ら", C::Conditional), ("り", C::Past)] {
            add(&format!("{sound}{ta}{ending}"), u, V5, NO, change);
        }
        add(&format!("{e}る"), u, V5, V1, C::Potential);
        add(&format!("{e}ば"), u, V5, NO, C::Conditional);
        add(e, u, V5, NO, C::Imperative);
        add(&format!("{o}う"), u, V5, NO, C::Volitional);
        add(&format!("{u}な"), u, V5, NO, C::Prohibition);
    }
    // 行く is the one that sounds different.
    for (stem, base) in [("いっ", "いく"), ("行っ", "行く"), ("逝っ", "逝く")] {
        add(&format!("{stem}て"), base, V5, Class::TE, C::Te);
        for (ending, change) in [("た", C::Past), ("たら", C::Conditional), ("たり", C::Past)]
        {
            add(&format!("{stem}{ending}"), base, V5, NO, change);
        }
    }
    for (ending, takes, change) in after_i {
        add(ending, "る", V1, takes, change);
    }
    for (ending, takes, change) in [
        ("ない", ADJ, C::Negative),
        ("ず", NO, C::Negative),
        ("ずに", NO, C::Negative),
        ("ぬ", NO, C::Negative),
        ("ん", NO, C::Negative),
        ("ねえ", NO, C::Negative),
        ("ねぇ", NO, C::Negative),
        ("られる", V1, C::Passive),
        ("れる", V1, C::Potential),
        ("させる", V1, C::Causative),
        ("て", Class::TE, C::Te),
        ("た", NO, C::Past),
        ("たら", NO, C::Conditional),
        ("たり", NO, C::Past),
        ("れば", NO, C::Conditional),
        ("ろ", NO, C::Imperative),
        ("よ", NO, C::Imperative),
        ("よう", NO, C::Volitional),
        ("るな", NO, C::Prohibition),
    ] {
        add(ending, "る", V1, takes, change);
    }
    for (ending, takes, change) in [
        ("くない", ADJ, C::Negative),
        ("くて", Class::TE, C::Te),
        ("く", NO, C::Adverb),
        ("かった", NO, C::Past),
        ("かったら", NO, C::Conditional),
        ("ければ", NO, C::Conditional),
        ("きゃ", NO, C::Conditional),
        ("さ", NO, C::Noun),
        ("そう", NO, C::Seems),
        ("すぎる", V1, C::TooMuch),
        ("くなる", V5, C::Adverb),
    ] {
        add(ending, "い", ADJ, takes, change);
    }
    // "なきゃ" stands for "なければ", which is a form of "ない".
    add("なきゃ", "ない", ADJ, NO, C::Conditional);
    add("なくちゃ", "ない", ADJ, NO, C::Conditional);
    for (stem, base, class) in [
        ("し", "する", Class::SURU),
        ("き", "くる", Class::KURU),
        ("来", "来る", Class::KURU),
    ] {
        for (ending, takes, change) in after_i
            .into_iter()
            .filter(|e| !e.0.is_empty() || stem == "し")
        {
            add(&format!("{stem}{ending}"), base, class, takes, change);
        }
        add(&format!("{stem}て"), base, class, Class::TE, C::Te);
        for (ending, change) in [("た", C::Past), ("たら", C::Conditional), ("たり", C::Past)]
        {
            add(&format!("{stem}{ending}"), base, class, NO, change);
        }
    }
    for (form, takes, change) in [
        ("しない", ADJ, C::Negative),
        ("せず", NO, C::Negative),
        ("せずに", NO, C::Negative),
        ("せぬ", NO, C::Negative),
        ("しろ", NO, C::Imperative),
        ("せよ", NO, C::Imperative),
        ("すれば", NO, C::Conditional),
        ("しよう", NO, C::Volitional),
        ("される", V1, C::Passive),
        ("させる", V1, C::Causative),
        ("できる", V1, C::Potential),
        ("出来る", V1, C::Potential),
        ("するな", NO, C::Prohibition),
    ] {
        add(form, "する", Class::SURU, takes, change);
    }
    for (stem, base) in [("こ", "くる"), ("来", "来る")] {
        for (ending, takes, change) in [
            ("ない", ADJ, C::Negative),
            ("ず", NO, C::Negative),
            ("い", NO, C::Imperative),
            ("よう", NO, C::Volitional),
            ("られる", V1, C::Passive),
            ("れる", V1, C::Potential),
            ("させる", V1, C::Causative),
        ] {
            add(&format!("{stem}{ending}"), base, Class::KURU, takes, change);
        }
    }
    add("くれば", "くる", Class::KURU, NO, C::Conditional);
    add("来れば", "来る", Class::KURU, NO, C::Conditional);
    // A noun and する: the list has the noun.
    add("する", "", Class::SURU, Class::SURU, C::Suru);
    for (te, de) in [("て", "で"), ("ちゃ", "じゃ")] {
        let long = te == "て";
        for (long_ending, short_ending, takes, change) in [
            ("いる", "る", V1, C::Progressive),
            ("おる", "", V5, C::Progressive),
            ("しまう", "う", V5, C::Completed),
            ("ください", "", NO, C::Request),
            ("くれ", "", NO, C::Request),
            ("みる", "", V1, C::Trying),
            ("おく", "", V5, C::Preparing),
            ("くる", "", Class::KURU, C::Coming),
            ("いく", "", V5, C::Coming),
            ("ある", "", V5, C::Progressive),
            ("も", "", NO, C::Te),
            ("は", "", NO, C::Te),
        ] {
            for start in [te, de] {
                let base = if start == te { "て" } else { "で" };
                if long {
                    add(
                        &format!("{start}{long_ending}"),
                        base,
                        Class::TE,
                        takes,
                        change,
                    );
                }
                // 食べてる, 食べちゃう
                let contracted = if long {
                    long_ending == "いる"
                } else {
                    long_ending == "しまう"
                };
                if contracted {
                    add(
                        &format!("{start}{short_ending}"),
                        base,
                        Class::TE,
                        takes,
                        change,
                    );
                }
            }
        }
    }
    add("とく", "て", Class::TE, V5, C::Preparing);
    add("どく", "で", Class::TE, V5, C::Preparing);
    out
}

/// A possible word of the list, and how the sentence changed it, the last change first.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub base: String,
    /// `None` when the word stands as it is.
    pub class: Option<Class>,
    pub changes: Vec<Change>,
}
/// Every word this could be a form of, itself first.
pub fn candidates(text: &str) -> Vec<Candidate> {
    let mut out = vec![Candidate {
        base: text.to_owned(),
        class: None,
        changes: Vec::new(),
    }];
    let mut at = 0;
    while at < out.len() && out.len() < 400 {
        let now = out[at].clone();
        at += 1;
        if now.changes.len() >= 6 {
            continue;
        }
        for rule in RULES.iter() {
            // The word as found so far has to be of the kind this ending makes.
            if !now.class.unwrap_or(Class::ANY).meets(rule.takes) && now.class.is_some() {
                continue;
            }
            let Some(stem) = now.base.strip_suffix(rule.ending.as_str()) else {
                continue;
            };
            // An ending alone is not a word, except する and くる themselves.
            if stem.is_empty() && rule.base.chars().count() < 2 {
                continue;
            }
            let next = Candidate {
                base: format!("{stem}{}", rule.base),
                class: Some(rule.gives),
                changes: now.changes.iter().copied().chain([rule.change]).collect(),
            };
            if !out
                .iter()
                .any(|c| c.base == next.base && c.class == next.class)
            {
                out.push(next);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn finds(form: &str, base: &str, class: Class) -> Vec<Change> {
        candidates(form)
            .into_iter()
            .find(|c| c.base == base && c.class.is_some_and(|k| k.meets(class)))
            .unwrap_or_else(|| panic!("{form} does not lead to {base}"))
            .changes
    }
    #[test]
    fn verbs_and_adjectives() {
        use Change as C;
        for (form, base, class) in [
            ("書かない", "書く", Class::GODAN),
            ("泳いだ", "泳ぐ", Class::GODAN),
            ("話しました", "話す", Class::GODAN),
            ("待って", "待つ", Class::GODAN),
            ("死んだら", "死ぬ", Class::GODAN),
            ("遊べば", "遊ぶ", Class::GODAN),
            ("読もう", "読む", Class::GODAN),
            ("帰れ", "帰る", Class::GODAN),
            ("言われた", "言う", Class::GODAN),
            ("行った", "行く", Class::GODAN),
            ("食べられなかった", "食べる", Class::ICHIDAN),
            ("起きろ", "起きる", Class::ICHIDAN),
            ("諦めない", "諦める", Class::ICHIDAN),
            ("寝ちゃった", "寝る", Class::ICHIDAN),
            ("勉強しています", "勉強", Class::SURU),
            ("しなければ", "する", Class::SURU),
            ("来なかった", "来る", Class::KURU),
            ("こい", "くる", Class::KURU),
            ("高くない", "高い", Class::ADJECTIVE),
            ("美しかった", "美しい", Class::ADJECTIVE),
            ("食べたくなかった", "食べる", Class::ICHIDAN),
            ("飲んでしまいました", "飲む", Class::GODAN),
            ("忘れてる", "忘れる", Class::ICHIDAN),
            ("持っていけ", "持つ", Class::GODAN),
            ("食べなきゃ", "食べる", Class::ICHIDAN),
        ] {
            finds(form, base, class);
        }
        assert_eq!(
            finds("食べさせられた", "食べる", Class::ICHIDAN),
            [C::Past, C::Passive, C::Causative]
        );
        assert_eq!(
            finds("書いていた", "書く", Class::GODAN),
            [C::Past, C::Progressive, C::Te]
        );
    }
    #[test]
    fn nonsense_leads_nowhere() {
        assert!(
            !candidates("高いた")
                .iter()
                .any(|c| c.base == "高い" && c.class == Some(Class::ADJECTIVE))
        );
        assert!(!candidates("ない").iter().any(|c| c.base == "る"));
        assert_eq!(candidates("")[0].base, "");
    }
    proptest! {
        #[test]
        fn always_ends(text in "[ぁ-ん一-龥]{0,14}") {
            let all = candidates(&text);
            prop_assert!(all.len() < 900);
            prop_assert_eq!(&all[0].base, &text);
        }
    }
}
