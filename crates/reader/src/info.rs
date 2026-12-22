//! ComicInfo.xml, the description comic archives carry inside themselves. Version 2.1
//! of the schema, read with tolerance and written back without losing what we do not
//! understand.
use crate::limits::{MAX_PAGES, MAX_XML};
use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};
use std::fmt::Write;
use sumiya_core::{Error, ErrorKind, Result, ensure};

/// The value of the `Manga` element.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MangaFlag {
    #[default]
    Unknown,
    No,
    Yes,
    YesAndRightToLeft,
}
impl MangaFlag {
    fn name(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::No => "No",
            Self::Yes => "Yes",
            Self::YesAndRightToLeft => "YesAndRightToLeft",
        }
    }
    fn parse(s: &str) -> Self {
        [Self::No, Self::Yes, Self::YesAndRightToLeft]
            .into_iter()
            .find(|v| v.name().eq_ignore_ascii_case(s))
            .unwrap_or_default()
    }
}

/// What the archive says about one of its pages.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PageInfo {
    /// Position among the pages in reading order, from zero.
    pub image: u32,
    /// `Story`, `FrontCover`, `Advertisement`…
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub double: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<(u32, u32)>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub bookmark: String,
}
impl PageInfo {
    pub fn is_front_cover(&self) -> bool {
        self.kind.eq_ignore_ascii_case("FrontCover")
    }
}

macro_rules! texts {
    ($($field:ident = $name:literal),+ $(,)?) => {
        #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
        #[serde(default)]
        pub struct ComicInfo {
            $(#[serde(skip_serializing_if = "Option::is_none")] pub $field: Option<String>,)+
            /// Issues in the whole series.
            #[serde(skip_serializing_if = "Option::is_none")]
            pub count: Option<i32>,
            #[serde(skip_serializing_if = "Option::is_none")]
            pub volume: Option<i32>,
            #[serde(skip_serializing_if = "Option::is_none")]
            pub year: Option<i32>,
            #[serde(skip_serializing_if = "Option::is_none")]
            pub month: Option<i32>,
            #[serde(skip_serializing_if = "Option::is_none")]
            pub day: Option<i32>,
            #[serde(skip_serializing_if = "Option::is_none")]
            pub page_count: Option<i32>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            pub genres: Vec<String>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            pub tags: Vec<String>,
            pub manga: MangaFlag,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            pub pages: Vec<PageInfo>,
            /// Elements without a field here, kept so that writing the file again
            /// does not lose them.
            #[serde(skip_serializing_if = "Vec::is_empty")]
            pub other: Vec<(String, String)>,
        }
        impl ComicInfo {
            fn text_mut(&mut self, name: &str) -> Option<&mut Option<String>> {
                match name { $($name => Some(&mut self.$field),)+ _ => None }
            }
            fn texts(&self) -> impl Iterator<Item = (&'static str, &str)> {
                [$(($name, self.$field.as_deref())),+].into_iter().filter_map(|(n, v)| Some((n, v?)))
            }
        }
    };
}
// In the order of the schema, which some readers insist on.
texts! {
    title = "Title",
    series = "Series",
    number = "Number",
    summary = "Summary",
    notes = "Notes",
    writer = "Writer",
    penciller = "Penciller",
    inker = "Inker",
    colorist = "Colorist",
    letterer = "Letterer",
    cover_artist = "CoverArtist",
    editor = "Editor",
    translator = "Translator",
    publisher = "Publisher",
    imprint = "Imprint",
    web = "Web",
    language = "LanguageISO",
    format = "Format",
    characters = "Characters",
    scan_information = "ScanInformation",
    story_arc = "StoryArc",
    series_group = "SeriesGroup",
    age_rating = "AgeRating",
    gtin = "GTIN",
}

/// The position of every element in the schema.
const ORDER: &[&str] = &[
    "Title",
    "Series",
    "Number",
    "Count",
    "Volume",
    "AlternateSeries",
    "AlternateNumber",
    "AlternateCount",
    "Summary",
    "Notes",
    "Year",
    "Month",
    "Day",
    "Writer",
    "Penciller",
    "Inker",
    "Colorist",
    "Letterer",
    "CoverArtist",
    "Editor",
    "Translator",
    "Publisher",
    "Imprint",
    "Genre",
    "Tags",
    "Web",
    "PageCount",
    "LanguageISO",
    "Format",
    "BlackAndWhite",
    "Manga",
    "Characters",
    "Teams",
    "Locations",
    "ScanInformation",
    "StoryArc",
    "StoryArcNumber",
    "SeriesGroup",
    "AgeRating",
    "Pages",
    "CommunityRating",
    "MainCharacterOrTeam",
    "Review",
    "GTIN",
];

/// Bytes of an XML document as text, whichever way they were written.
pub(crate) fn xml_text(raw: &[u8]) -> Result<String> {
    ensure!(
        raw.len() as u64 <= MAX_XML,
        Invalid,
        "XML document of {} bytes",
        raw.len()
    );
    let wide = |order: fn([u8; 2]) -> u16| {
        let units = raw[2..].as_chunks::<2>().0.iter().map(|p| order(*p));
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
    };
    Ok(match raw {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => {
            let raw = raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw);
            match std::str::from_utf8(raw) {
                Ok(text) => text.to_owned(),
                // Latin 1 maps to the first 256 code points.
                Err(_) => raw.iter().map(|b| char::from(*b)).collect(),
            }
        }
    })
}
pub(crate) fn damaged(e: roxmltree::Error) -> Error {
    Error::from_cause(ErrorKind::Corrupt, e)
}

fn list(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in text.split([',', ';']).map(str::trim) {
        if !item.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(item)) {
            out.push(item.to_owned());
        }
    }
    out
}
fn flag(text: &str) -> bool {
    matches!(
        text.trim().to_ascii_lowercase().as_str(),
        "true" | "1" | "yes"
    )
}
/// Numbers in this schema use -1 for "unknown".
fn count(text: &str) -> Option<i32> {
    text.trim().parse().ok().filter(|n| *n >= 0)
}

impl ComicInfo {
    pub fn parse(raw: &[u8]) -> Result<Self> {
        let text = xml_text(raw)?;
        let doc = Document::parse(text.trim_start()).map_err(damaged)?;
        let root = doc.root_element();
        ensure!(
            root.tag_name().name() == "ComicInfo",
            Corrupt,
            "not a ComicInfo document"
        );
        let mut info = Self::default();
        for node in root.children().filter(Node::is_element) {
            let name = node.tag_name().name();
            if name == "Pages" {
                info.pages = node
                    .children()
                    .filter(|n| n.has_tag_name("Page"))
                    .take(MAX_PAGES)
                    .filter_map(page)
                    .collect();
                continue;
            }
            let value = node.text().unwrap_or_default().trim();
            if value.is_empty() {
                continue;
            }
            match name {
                "Count" => info.count = count(value),
                "Volume" => info.volume = count(value),
                "Year" => info.year = count(value),
                "Month" => info.month = count(value).filter(|m| (1..=12).contains(m)),
                "Day" => info.day = count(value).filter(|d| (1..=31).contains(d)),
                "PageCount" => info.page_count = count(value),
                "Genre" => info.genres = list(value),
                "Tags" => info.tags = list(value),
                "Manga" => info.manga = MangaFlag::parse(value),
                _ => match info.text_mut(name) {
                    Some(slot) => *slot = Some(value.to_owned()),
                    None if ORDER.contains(&name) => {
                        info.other.push((name.to_owned(), value.to_owned()));
                    }
                    None => {}
                },
            }
        }
        Ok(info)
    }

    pub fn to_xml(&self) -> String {
        let mut fields: Vec<(&str, String)> = self
            .texts()
            .map(|(name, value)| (name, value.to_owned()))
            .collect();
        let numbers = [
            ("Count", self.count),
            ("Volume", self.volume),
            ("Year", self.year),
            ("Month", self.month),
            ("Day", self.day),
            ("PageCount", self.page_count),
        ];
        fields.extend(
            numbers
                .into_iter()
                .filter_map(|(name, n)| Some((name, n?.to_string()))),
        );
        for (name, items) in [("Genre", &self.genres), ("Tags", &self.tags)] {
            if !items.is_empty() {
                fields.push((name, items.join(", ")));
            }
        }
        if self.manga != MangaFlag::Unknown {
            fields.push(("Manga", self.manga.name().to_owned()));
        }
        for (name, value) in &self.other {
            if let Some(name) = ORDER.iter().find(|known| *known == name) {
                fields.push((name, value.clone()));
            }
        }
        if !self.pages.is_empty() {
            fields.push(("Pages", String::new()));
        }
        fields.sort_by_key(|(name, _)| ORDER.iter().position(|known| known == name));

        let mut out = String::from(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<ComicInfo \
             xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" \
             xmlns:xsd=\"http://www.w3.org/2001/XMLSchema\">\n",
        );
        for (name, value) in fields {
            if name == "Pages" {
                out.push_str("  <Pages>\n");
                for page in &self.pages {
                    page.write(&mut out);
                }
                out.push_str("  </Pages>\n");
            } else {
                // Writing into a String cannot fail.
                let _ = writeln!(out, "  <{name}>{}</{name}>", escape(&value));
            }
        }
        out.push_str("</ComicInfo>\n");
        out
    }

    pub fn right_to_left(&self) -> Option<bool> {
        match self.manga {
            MangaFlag::Unknown => None,
            MangaFlag::YesAndRightToLeft => Some(true),
            MangaFlag::No | MangaFlag::Yes => Some(false),
        }
    }
    /// People who wrote and drew, as one line each.
    pub fn author(&self) -> Option<&str> {
        self.writer.as_deref()
    }
    pub fn artist(&self) -> Option<&str> {
        self.penciller.as_deref().or(self.inker.as_deref())
    }
    pub fn front_cover(&self) -> Option<u32> {
        self.pages
            .iter()
            .find(|p| p.is_front_cover())
            .map(|p| p.image)
    }
}

fn page(node: Node<'_, '_>) -> Option<PageInfo> {
    let get = |name| node.attribute(name).map(str::trim);
    let side = |name| get(name).and_then(|v| v.parse().ok()).filter(|n| *n > 0);
    Some(PageInfo {
        image: get("Image")?.parse().ok()?,
        kind: get("Type").unwrap_or_default().to_owned(),
        double: get("DoublePage").is_some_and(flag),
        bytes: get("ImageSize").and_then(|v| v.parse().ok()),
        size: side("ImageWidth").zip(side("ImageHeight")),
        bookmark: get("Bookmark").unwrap_or_default().to_owned(),
    })
}
impl PageInfo {
    fn write(&self, out: &mut String) {
        let _ = write!(out, "    <Page Image=\"{}\"", self.image);
        if !self.kind.is_empty() {
            let _ = write!(out, " Type=\"{}\"", escape(&self.kind));
        }
        if self.double {
            out.push_str(" DoublePage=\"true\"");
        }
        if let Some(bytes) = self.bytes {
            let _ = write!(out, " ImageSize=\"{bytes}\"");
        }
        if !self.bookmark.is_empty() {
            let _ = write!(out, " Bookmark=\"{}\"", escape(&self.bookmark));
        }
        if let Some((w, h)) = self.size {
            let _ = write!(out, " ImageWidth=\"{w}\" ImageHeight=\"{h}\"");
        }
        out.push_str(" />\n");
    }
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' => out.push(c),
            // XML 1.0 has no way to write these.
            c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const SAMPLE: &str = r#"<?xml version="1.0"?>
<ComicInfo xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <Title>L'inizio &amp; la fine</Title><Series>Città 漫画</Series><Number>12.5</Number><Volume>3</Volume>
  <Count>-1</Count><Summary>Prima riga
seconda riga</Summary><Year>2004</Year><Month>13</Month><Writer>A, B</Writer>
  <Genre>Action, Drama; action</Genre><Tags>x</Tags><LanguageISO>it</LanguageISO>
  <Manga>YesAndRightToLeft</Manga><Teams>Falchi</Teams><Invented>?</Invented>
  <Translator>T</Translator><PageCount>3</PageCount>
  <Pages><Page Image="0" Type="FrontCover" ImageWidth="800" ImageHeight="1200"/>
    <Page Image="1" DoublePage="True" ImageSize="99" Bookmark="Capitolo 2"/><Page Image="x"/></Pages>
</ComicInfo>"#;

    #[test]
    fn reads_the_useful_fields() {
        let info = ComicInfo::parse(SAMPLE.as_bytes()).unwrap();
        assert_eq!(info.title.as_deref(), Some("L'inizio & la fine"));
        assert_eq!(info.series.as_deref(), Some("Città 漫画"));
        assert_eq!(
            (info.number.as_deref(), info.volume),
            (Some("12.5"), Some(3))
        );
        assert_eq!(
            (info.count, info.month, info.year),
            (None, None, Some(2004))
        );
        assert_eq!(info.genres, ["Action", "Drama"]);
        assert_eq!(info.right_to_left(), Some(true));
        assert_eq!(info.other, [("Teams".to_owned(), "Falchi".to_owned())]);
        assert_eq!((info.pages.len(), info.front_cover()), (2, Some(0)));
        assert!(info.pages[1].double && info.pages[1].bookmark == "Capitolo 2");
        assert_eq!(info.pages[0].size, Some((800, 1200)));
        assert_eq!(ComicInfo::parse(info.to_xml().as_bytes()).unwrap(), info);
    }
    #[test]
    fn other_encodings_and_hostile_documents() {
        let mut wide = vec![0xff, 0xfe];
        wide.extend(SAMPLE.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(
            ComicInfo::parse(&wide).unwrap(),
            ComicInfo::parse(SAMPLE.as_bytes()).unwrap()
        );
        let latin = b"<ComicInfo><Title>Citt\xe0</Title></ComicInfo>";
        assert_eq!(
            ComicInfo::parse(latin).unwrap().title.as_deref(),
            Some("Città")
        );
        let bomb = br#"<!DOCTYPE x [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;">]>
            <ComicInfo><Title>&b;</Title></ComicInfo>"#;
        assert!(ComicInfo::parse(bomb).is_err());
        assert!(ComicInfo::parse(b"<html/>").is_err());
        assert!(ComicInfo::parse(b"").is_err());
        assert!(ComicInfo::parse(&vec![b' '; 5 << 20]).is_err());
    }
    proptest! {
        #[test]
        fn what_is_written_is_read_back(
            title in "[^\\p{Cc}]{0,40}", tags in proptest::collection::vec("[a-z ]{1,12}", 0..5),
            number in 0..9999i32, image in 0..500u32, double: bool,
        ) {
            let clean = title.trim().trim_matches(|c| matches!(c, '\u{fffe}' | '\u{ffff}'));
            prop_assume!(!clean.contains(['\u{fffe}', '\u{ffff}']) && clean == clean.trim());
            let info = ComicInfo {
                title: Some(clean.to_owned()).filter(|t| !t.is_empty()),
                tags: list(&tags.join(",")),
                volume: Some(number),
                pages: vec![PageInfo { image, double, ..PageInfo::default() }],
                ..ComicInfo::default()
            };
            prop_assert_eq!(ComicInfo::parse(info.to_xml().as_bytes()).unwrap(), info);
        }
    }
}
