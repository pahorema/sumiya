//! How wide words are in the fonts of this computer.
use crate::language::Language;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};
use sumiya_core::{Context, ErrorKind, Result};

/// Tried in this order when the reader chose none. The first ones are made for comics
/// and are used where someone installed them.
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

/// Widths in parts of the font size.
#[derive(Debug)]
pub struct Font {
    pub family: String,
    widths: Mutex<HashMap<char, f32>>,
    data: Vec<u8>,
    index: u32,
}
impl Font {
    pub fn width(&self, text: &str) -> f32 {
        let mut widths = self.widths.lock().unwrap_or_else(PoisonError::into_inner);
        if text.chars().any(|c| !widths.contains_key(&c)) {
            let face = ttf_parser::Face::parse(&self.data, self.index).ok();
            for c in text.chars() {
                let wide = sumiya_core::text::is_cjk(c)
                    || sumiya_core::text::is_kana(c)
                    || matches!(c, '가'..='힣');
                let known = face.as_ref().and_then(|f| {
                    let glyph = f.glyph_index(c)?;
                    Some(f32::from(f.glyph_hor_advance(glyph)?) / f32::from(f.units_per_em()))
                });
                widths
                    .entry(c)
                    .or_insert(known.unwrap_or(if wide { 1. } else { 0.6 }));
            }
        }
        text.chars()
            .map(|c| widths.get(&c).copied().unwrap_or(0.6))
            .sum()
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
        let found = names
            .filter_map(|name| {
                let query = fontdb::Query {
                    families: &[fontdb::Family::Name(name)],
                    ..fontdb::Query::default()
                };
                let id = all.query(&query)?;
                let (data, index) = all.with_face_data(id, |data, index| (data.to_vec(), index))?;
                let face = ttf_parser::Face::parse(&data, index).ok()?;
                face.glyph_index(sample)?;
                Some(Font {
                    family: name.to_owned(),
                    widths: Mutex::default(),
                    data,
                    index,
                })
            })
            .next()
            .or_kind(ErrorKind::NotFound, format!("no font for {language}"))?;
        let font = Arc::new(found);
        shelf.ready.insert(key, font.clone());
        Ok(font)
    }
}
