//! The languages text can be in.
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Language {
    #[serde(rename = "ja")]
    Japanese,
    /// Simplified.
    #[serde(rename = "zh")]
    Chinese,
    #[serde(rename = "zh-Hant")]
    Traditional,
    #[serde(rename = "ko")]
    Korean,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "it")]
    Italian,
}
impl Language {
    pub const ALL: [Self; 6] = [
        Self::Japanese,
        Self::Chinese,
        Self::Traditional,
        Self::Korean,
        Self::English,
        Self::Italian,
    ];
    pub const fn code(self) -> &'static str {
        match self {
            Self::Japanese => "ja",
            Self::Chinese => "zh",
            Self::Traditional => "zh-Hant",
            Self::Korean => "ko",
            Self::English => "en",
            Self::Italian => "it",
        }
    }
    /// No spaces between words.
    pub const fn is_dense(self) -> bool {
        matches!(self, Self::Japanese | Self::Chinese | Self::Traditional)
    }
    /// What the letters say, when they say anything. `hint` decides between languages
    /// that share their letters.
    pub fn of(text: &str, hint: Option<Self>) -> Option<Self> {
        let count = |is: fn(char) -> bool| text.chars().filter(|c| is(*c)).count();
        let kana = count(|c| matches!(c, 'ぁ'..='ゖ' | 'ァ'..='ヺ'));
        let hangul = count(|c| matches!(c, '가'..='힣' | 'ㄱ'..='ㅣ'));
        let han = count(sumiya_core::text::is_cjk);
        let latin = count(|c| c.is_alphabetic() && (c as u32) < 0x250);
        let most = (kana + han).max(hangul).max(latin);
        if most == 0 {
            return hint;
        }
        if hangul == most {
            return Some(Self::Korean);
        }
        if latin == most && kana + han < latin {
            return Some(match hint {
                Some(h @ (Self::English | Self::Italian)) => h,
                _ => latin_language(text),
            });
        }
        if kana * 12 >= kana + han {
            return Some(Self::Japanese);
        }
        Some(match hint {
            // A short line of characters alone is common in Japanese.
            Some(h) if h.is_dense() => h,
            _ if count(is_traditional) > count(is_simplified) => Self::Traditional,
            _ => Self::Chinese,
        })
    }
}
/// The most frequent characters that one of the two ways of writing Chinese changed.
fn is_simplified(c: char) -> bool {
    "们这来说时国会对没过还从学发里个为样开关见问听话头点实现电让给进动长门边种车东书马鸟鱼风飞钱铁错气红绿岁岛战斗杀龙师"
        .contains(c)
}
fn is_traditional(c: char) -> bool {
    "們這來說時國會對沒過還從學發裡個為樣開關見問聽話頭點實現電讓給進動長門邊種車東書馬鳥魚風飛錢鐵錯氣紅綠歲島戰鬥殺龍師"
        .contains(c)
}
/// English unless the small words are Italian.
fn latin_language(text: &str) -> Language {
    let folded = text.to_lowercase();
    let words = || {
        folded
            .split(|c: char| !c.is_alphabetic())
            .filter(|w| !w.is_empty())
    };
    let count = |list: &[&str]| words().filter(|w| list.contains(w)).count();
    let italian = count(&[
        "il", "lo", "la", "gli", "le", "di", "che", "non", "è", "un", "una", "per", "sono", "mi",
        "ti", "ci", "si", "ma", "con", "del", "della", "questo", "questa", "cosa", "perché",
        "come", "sei", "ho", "hai", "ha", "anche", "più", "nel", "tu", "io", "e",
    ]);
    let english = count(&[
        "the", "of", "and", "to", "a", "in", "is", "you", "that", "it", "he", "was", "for", "on",
        "are", "with", "i", "this", "have", "not", "be", "at", "my", "me", "we", "she", "what",
        "your", "don", "t", "s", "do", "no",
    ]);
    if italian > english {
        Language::Italian
    } else {
        Language::English
    }
}
impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}
impl FromStr for Language {
    type Err = ();
    /// Understands the codes extensions and settings use, such as `zh-TW` or `en-US`.
    fn from_str(s: &str) -> Result<Self, ()> {
        let code = s.trim().to_ascii_lowercase().replace('_', "-");
        Ok(match code.split('-').next().unwrap_or_default() {
            "ja" | "jp" => Self::Japanese,
            "zh" if ["hant", "tw", "hk", "mo"]
                .iter()
                .any(|t| code.split('-').any(|p| p == *t)) =>
            {
                Self::Traditional
            }
            "zh" | "cn" => Self::Chinese,
            "ko" | "kr" => Self::Korean,
            "en" => Self::English,
            "it" => Self::Italian,
            _ => return Err(()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn told_by_the_letters() {
        for (text, language) in [
            ("それは秘密です", Language::Japanese),
            ("你怎么现在才来", Language::Chinese),
            ("別擔心，我會保護你的", Language::Traditional),
            ("빨리 도망쳐!", Language::Korean),
            ("What are you doing?", Language::English),
            ("Ma che ci fai qui?", Language::Italian),
        ] {
            assert_eq!(Language::of(text, None), Some(language), "{text}");
        }
        assert_eq!(Language::of("！？", None), None);
        assert_eq!(
            Language::of("絶対", Some(Language::Japanese)),
            Some(Language::Japanese)
        );
        assert_eq!(
            Language::of("OK", Some(Language::Italian)),
            Some(Language::Italian)
        );
    }
    #[test]
    fn codes() {
        assert_eq!("zh-TW".parse(), Ok(Language::Traditional));
        assert_eq!("zh_Hans".parse(), Ok(Language::Chinese));
        assert_eq!("en-US".parse(), Ok(Language::English));
        assert!("fr".parse::<Language>().is_err());
        for l in Language::ALL {
            assert_eq!(l.code().parse(), Ok(l));
        }
    }
}
