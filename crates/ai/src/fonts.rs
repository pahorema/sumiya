//! How wide words are in the fonts of this computer.
use crate::language::Language;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};
use sumiya_core::{Context, ErrorKind, Result};

/// Tried in this order when the reader chose none. The first ones are made for comics
/// and are used where someone installed them.
#[cfg(windows)]
fn usual(language: Language) -> &'static [&'static str] {
    match language {
        Language::English | Language::Italian => {
            &["Comic Neue", "Anime Ace", "Comic Sans MS", "Segoe UI"]
        }
        Language::Japanese => &["Yu Gothic UI", "Yu Gothic", "Meiryo", "MS Gothic"],
        Language::Chinese => &["Microsoft YaHei UI", "Microsoft YaHei", "SimSun"],
        Language::Traditional => &["Microsoft JhengHei UI", "Microsoft JhengHei", "MingLiU"],
        Language::Korean => &["Malgun Gothic", "Gulim"],
    }
}

#[cfg(target_os = "android")]
fn usual(language: Language) -> &'static [&'static str] {
    match language {
        Language::English | Language::Italian => &["Roboto", "Noto Sans"],
        Language::Japanese => &["Noto Sans CJK JP", "Noto Sans JP"],
        Language::Chinese => &["Noto Sans CJK SC", "Noto Sans SC"],
        Language::Traditional => &["Noto Sans CJK TC", "Noto Sans TC"],
        Language::Korean => &["Noto Sans CJK KR", "Noto Sans KR"],
    }
}

/// The same for the fonts that distributions of Linux come with or offer.
#[cfg(not(any(windows, target_os = "android")))]
fn usual(language: Language) -> &'static [&'static str] {
    match language {
        Language::English | Language::Italian => &[
            "Comic Neue",
            "Anime Ace",
            "Comic Relief",
            "Comic Sans MS",
            "Noto Sans",
            "Open Sans",
            "Ubuntu",
            "Cantarell",
            "Adwaita Sans",
            "DejaVu Sans",
            "Liberation Sans",
        ],
        Language::Japanese => &[
            "Noto Sans CJK JP",
            "Noto Sans JP",
            "Source Han Sans JP",
            "Source Han Sans",
            "IPAexGothic",
            "IPAPGothic",
            "TakaoPGothic",
            "VL PGothic",
        ],
        Language::Chinese => &[
            "Noto Sans CJK SC",
            "Noto Sans SC",
            "Source Han Sans SC",
            "Source Han Sans CN",
            "WenQuanYi Micro Hei",
            "WenQuanYi Zen Hei",
        ],
        Language::Traditional => &[
            "Noto Sans CJK TC",
            "Noto Sans TC",
            "Source Han Sans TC",
            "Source Han Sans TW",
            "WenQuanYi Micro Hei",
        ],
        Language::Korean => &[
            "Noto Sans CJK KR",
            "Noto Sans KR",
            "Source Han Sans KR",
            "NanumGothic",
            "UnDotum",
        ],
    }
}

// The reader draws translations at weight 600, including on variable faces.
const WEIGHT: fontdb::Weight = fontdb::Weight(600);

/// Marks that belong to the preceding character, including ideographic variants.
pub(super) fn attached(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036f}' | '\u{3099}' | '\u{309a}'
        | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}'
        | '\u{200c}' | '\u{200d}' | '\u{20d0}'..='\u{20ff}' | '\u{1f3fb}'..='\u{1f3ff}')
}

fn missing(c: char) -> f32 {
    if attached(c) || matches!(c, '\u{200b}' | '\u{2060}') {
        0.
    } else if sumiya_core::text::is_cjk(c)
        || sumiya_core::text::is_kana(c)
        || matches!(c, '가'..='힣' | '\u{3000}'..='\u{303f}' | '\u{ff01}'..='\u{ff60}'
            | '\u{20000}'..='\u{323af}')
    {
        1.
    } else {
        0.6
    }
}

/// Widths in parts of the font size.
#[derive(Debug)]
pub struct Font {
    pub family: String,
    widths: Mutex<HashMap<char, f32>>,
    data: Vec<u8>,
    index: u32,
}
impl Font {
    /// Measure a run of words or individual characters. Open the face at most once
    /// per run, even when every character is new.
    pub fn measure(&self) -> impl FnMut(&str) -> f32 + '_ {
        let mut widths = self.widths.lock().unwrap_or_else(PoisonError::into_inner);
        let face = std::cell::LazyCell::new(move || {
            let mut face = ttf_parser::Face::parse(&self.data, self.index).ok()?;
            let _ = face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), f32::from(WEIGHT.0));
            Some(face)
        });
        move |text: &str| {
            text.chars()
                .map(|c| {
                    *widths.entry(c).or_insert_with(|| {
                        face.as_ref()
                            .and_then(|f| {
                                let glyph = f.glyph_index(c)?;
                                Some(
                                    f32::from(f.glyph_hor_advance(glyph)?)
                                        / f32::from(f.units_per_em()),
                                )
                            })
                            .unwrap_or_else(|| missing(c))
                    })
                })
                .sum()
        }
    }
}

/// The fonts of the computer, looked up once.
#[derive(Default)]
pub struct Fonts(Mutex<Shelf>);
#[derive(Default)]
struct Shelf {
    all: Option<fontdb::Database>,
    ready: HashMap<(String, Language), Arc<Font>>,
}
impl Fonts {
    /// The wanted family, or a usual one that has the letters of the language. Slow the
    /// first time.
    pub fn get(&self, wanted: &str, language: Language) -> Result<Arc<Font>> {
        let mut shelf = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (wanted.to_owned(), language);
        if let Some(font) = shelf.ready.get(&key) {
            return Ok(font.clone());
        }
        let all = shelf.all.get_or_insert_with(|| {
            let mut all = fontdb::Database::new();
            #[cfg(target_os = "android")]
            for folder in ["/system/fonts", "/product/fonts", "/system_ext/fonts"] {
                all.load_fonts_dir(folder);
            }
            #[cfg(not(target_os = "android"))]
            all.load_system_fonts();
            all
        });
        let names = Some(wanted)
            .filter(|w| !w.is_empty())
            .into_iter()
            .chain(usual(language).iter().copied());
        let sample = match language {
            Language::Japanese => 'あ',
            Language::Chinese => '们',
            Language::Traditional => '們',
            Language::Korean => '가',
            Language::English | Language::Italian => 'e',
        };
        let open = |name: &str, id: fontdb::ID| {
            // Copied only when it has the letters: some are large.
            let (data, index) = all.with_face_data(id, |data, index| {
                let face = ttf_parser::Face::parse(data, index).ok()?;
                face.glyph_index(sample)?;
                Some((data.to_vec(), index))
            })??;
            Some(Font {
                family: name.to_owned(),
                widths: Mutex::default(),
                data,
                index,
            })
        };
        let named = names.filter_map(|name| {
            let query = fontdb::Query {
                families: &[fontdb::Family::Name(name)],
                weight: WEIGHT,
                ..fontdb::Query::default()
            };
            open(name, all.query(&query)?)
        });
        // None of those: the first upright one with the letters.
        let others = all
            .faces()
            .filter(|face| {
                face.style == fontdb::Style::Normal
                    && face.weight == fontdb::Weight::NORMAL
                    && !face.monospaced
            })
            .filter_map(|face| open(&face.families.first()?.0, face.id));
        let found = named
            .chain(others)
            .next()
            .or_kind(ErrorKind::NotFound, format!("no font for {language}"))?;
        let font = Arc::new(found);
        shelf.ready.insert(key, font.clone());
        Ok(font)
    }
}
