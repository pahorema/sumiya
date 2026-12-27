//! File names made from titles, safe on Windows and in any archive.
use sumiya_core::digest;

/// UTF-16 units one component may take, leaving room for a suffix and an extension.
const COMPONENT: usize = 120;
/// Linux counts UTF-8 bytes, including any counter and extension.
const COMPONENT_BYTES: usize = 230;

/// What the placeholders of a name pattern stand for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NameParts {
    pub source: String,
    pub title: String,
    pub volume: Option<f64>,
    pub number: Option<f64>,
    pub chapter: String,
    pub group: Option<String>,
}

/// `12` gives `012` and `12.5` gives `012.5`, so names sort like numbers.
pub fn padded(n: f64, width: usize) -> String {
    let whole = n.trunc().abs();
    let text = format!("{n}");
    let fraction = text.split_once('.').map(|(_, f)| f);
    let sign = if n < 0. { "-" } else { "" };
    match fraction {
        Some(f) => format!("{sign}{whole:0>width$}.{f}"),
        None => format!("{sign}{whole:0>width$}"),
    }
}

/// One path component: characters Windows refuses are replaced, device names defused,
/// dots and spaces trimmed from the end, length limited.
pub fn clean_component(raw: &str) -> String {
    clean_to(raw, COMPONENT)
}
fn clean_to(raw: &str, limit: usize) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        let c = match c {
            '/' | '\\' | '|' => '-',
            ':' => '꞉',
            '?' => '？',
            '"' => '\'',
            '<' => '(',
            '>' => ')',
            '*' => '·',
            c if c.is_control() || is_invisible(c) => ' ',
            c => c,
        };
        if c == ' ' && (out.is_empty() || out.ends_with(' ')) {
            continue;
        }
        out.push(c);
    }
    let mut out = trim(&out).to_owned();
    if out.len() > COMPONENT_BYTES || out.encode_utf16().count() > limit {
        // The digest keeps two long names with the same beginning apart.
        let mark = &digest(raw.as_bytes())[..8];
        let (mut units, mut bytes) = (0, 0);
        for c in out.chars() {
            units += c.len_utf16();
            if units > limit - 9 || bytes + c.len_utf8() > COMPONENT_BYTES - 9 {
                break;
            }
            bytes += c.len_utf8();
        }
        out.truncate(trim(&out[..bytes]).len());
        out.push(' ');
        out.push_str(mark);
    }
    if out.is_empty() {
        return "_".to_owned();
    }
    let stem = out.split('.').next().unwrap_or_default().trim_end();
    if is_device(stem) {
        out.insert(stem.len(), '_');
    }
    out
}
fn trim(s: &str) -> &str {
    s.trim_end_matches(['.', ' ']).trim_start()
}
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}
fn is_device(stem: &str) -> bool {
    let name = stem.to_ascii_uppercase();
    if matches!(
        name.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let Some(rest) = name.strip_prefix("COM").or(name.strip_prefix("LPT")) else {
        return false;
    };
    let mut chars = rest.chars();
    matches!(
        (chars.next(), chars.next()),
        (Some('0'..='9' | '¹' | '²' | '³'), None)
    )
}

/// Shorten the components until the whole path fits what every Windows program opens.
pub(crate) fn fit(folder: &std::path::Path, parts: &[String]) -> Vec<String> {
    let units = |s: &str| s.encode_utf16().count();
    let used = units(&folder.to_string_lossy());
    let total: usize = parts.iter().map(|p| units(p) + 1).sum();
    // Room for a counter and an extension.
    let room = 245usize.saturating_sub(used);
    if total <= room {
        return parts.to_vec();
    }
    let limit = (room / parts.len().max(1))
        .saturating_sub(1)
        .clamp(24, COMPONENT);
    parts.iter().map(|p| clean_to(p, limit)).collect()
}

/// The components of the path a pattern gives, without extension. Slashes separate
/// folders only when they are written in the pattern, never when they come from a title.
pub fn expand(pattern: &str, parts: &NameParts) -> Vec<String> {
    let number = parts.number.map(|n| padded(n, 3)).unwrap_or_default();
    let volume = parts.volume.map(|n| padded(n, 2)).unwrap_or_default();
    let chapter = if parts.chapter.trim().is_empty() {
        number.clone()
    } else {
        parts.chapter.clone()
    };
    let mut out = Vec::new();
    for piece in pattern.split(['/', '\\']) {
        let mut text = String::new();
        let mut rest = piece;
        while let Some(at) = rest.find('{') {
            text.push_str(&rest[..at]);
            let Some(end) = rest[at..].find('}') else {
                rest = &rest[at..];
                break;
            };
            match &rest[at + 1..at + end] {
                "source" => text.push_str(&parts.source),
                "title" => text.push_str(&parts.title),
                "volume" => text.push_str(&volume),
                "number" => text.push_str(&number),
                "chapter" => text.push_str(&chapter),
                "group" => text.push_str(parts.group.as_deref().unwrap_or_default()),
                other => {
                    text.push('{');
                    text.push_str(other);
                    text.push('}');
                }
            }
            rest = &rest[at + end + 1..];
        }
        text.push_str(rest);
        // Brackets around something this chapter does not have.
        for empty in ["[]", "()", "[ ]", "( )"] {
            text = text.replace(empty, "");
        }
        let text = text.trim().trim_matches(['-', '_']).trim();
        if !text.is_empty() {
            out.push(clean_component(text));
        }
    }
    if out.is_empty() {
        out.push(clean_component(&chapter));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn parts() -> NameParts {
        NameParts {
            source: "MangaDex".into(),
            title: "Who/What: a \"story\"?".into(),
            volume: Some(3.),
            number: Some(12.5),
            chapter: "Vol.3 Ch.12.5 - Fine...".into(),
            group: None,
        }
    }
    #[test]
    fn patterns() {
        assert_eq!(
            expand("{title}/{chapter}", &parts()),
            ["Who-What꞉ a 'story'？", "Vol.3 Ch.12.5 - Fine"]
        );
        assert_eq!(
            expand("{source}/{title}/v{volume} c{number} [{group}]", &parts())[2],
            "v03 c012.5"
        );
        assert_eq!(
            expand("{odd}/../{number}", &parts()),
            ["{odd}", "_", "012.5"]
        );
        let bare = NameParts {
            number: Some(7.),
            ..NameParts::default()
        };
        assert_eq!(expand("{title}/{chapter}", &bare), ["007"]);
    }
    #[test]
    fn windows_refuses_nothing() {
        for (raw, safe) in [
            ("CON", "CON_"),
            ("nul.txt", "nul_.txt"),
            ("com1", "com1_"),
            ("COM10", "COM10"),
            ("LPT¹", "LPT¹_"),
            ("trailing. . .", "trailing"),
            ("...", "_"),
            ("a\u{202e}gnp.exe", "a gnp.exe"),
            ("tab\there", "tab here"),
        ] {
            assert_eq!(clean_component(raw), safe, "{raw:?}");
        }
        let (a, b) = ("x".repeat(400), format!("{}y", "x".repeat(399)));
        assert_ne!(clean_component(&a), clean_component(&b));
        let long = "巻".repeat(110);
        let short = clean_component(&long);
        assert!(short.len() + " (999).cbz".len() <= 255);
        assert_ne!(short, clean_component(&format!("{long}二")));
    }
    proptest! {
        #[test]
        fn always_a_single_safe_component(raw in "\\PC{0,200}") {
            let c = clean_component(&raw);
            prop_assert!(!c.is_empty() && c.encode_utf16().count() <= COMPONENT + 1);
            prop_assert!(c.len() <= COMPONENT_BYTES + 1);
            prop_assert!(!c.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']));
            prop_assert!(!c.ends_with(['.', ' ']) && !c.starts_with(' '));
            prop_assert!(!is_device(c.split('.').next().unwrap()));
        }
        #[test]
        fn padding_keeps_the_order(a in 0..9999u32, b in 0..9999u32) {
            let (x, y) = (f64::from(a) / 10., f64::from(b) / 10.);
            prop_assert_eq!(padded(x, 3).cmp(&padded(y, 3)), x.total_cmp(&y));
        }
    }
}
