//! The wire format of Mihon's backups, field by field as in its `Backup*.kt`. Fields we
//! have no use for are left out: the decoder skips them, as it skips those a later
//! version may add. Numbers of fields are a contract and never change meaning.
use prost::Message;

/// Everything but the titles, which are read one at a time.
#[derive(Clone, PartialEq, Message)]
pub(crate) struct Metadata {
    #[prost(message, repeated, tag = "2")]
    pub categories: Vec<Category>,
    #[prost(message, repeated, tag = "101")]
    pub sources: Vec<Source>,
    // Preferences of another application. Only counted.
    #[prost(bytes = "vec", repeated, tag = "104")]
    pub preferences: Vec<Vec<u8>>,
    #[prost(bytes = "vec", repeated, tag = "105")]
    pub source_preferences: Vec<Vec<u8>>,
    #[prost(message, repeated, tag = "106")]
    pub stores: Vec<Store>,
}
pub(crate) const TITLE: u32 = 1;
pub(crate) const TITLE_CHAPTER: u32 = 16;

#[derive(Clone, PartialEq, Message)]
pub(crate) struct Source {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(int64, required, tag = "2")]
    pub id: i64,
    #[prost(string, tag = "3")]
    pub language: String,
}
#[derive(Clone, PartialEq, Message)]
pub(crate) struct Store {
    #[prost(string, required, tag = "1")]
    pub url: String,
    #[prost(string, required, tag = "2")]
    pub name: String,
    #[prost(string, required, tag = "5")]
    pub key: String,
}
#[derive(Clone, PartialEq, Message)]
pub(crate) struct Category {
    #[prost(string, required, tag = "1")]
    pub name: String,
    #[prost(int64, tag = "2")]
    pub order: i64,
    #[prost(int64, tag = "3")]
    pub id: i64,
    #[prost(int64, tag = "100")]
    pub flags: i64,
}
#[derive(Clone, PartialEq, Message)]
pub(crate) struct Title {
    #[prost(int64, required, tag = "1")]
    pub source: i64,
    #[prost(string, required, tag = "2")]
    pub url: String,
    #[prost(string, tag = "3")]
    pub title: String,
    #[prost(string, optional, tag = "4")]
    pub artist: Option<String>,
    #[prost(string, optional, tag = "5")]
    pub author: Option<String>,
    #[prost(string, optional, tag = "6")]
    pub description: Option<String>,
    #[prost(string, repeated, tag = "7")]
    pub genres: Vec<String>,
    #[prost(int32, tag = "8")]
    pub status: i32,
    #[prost(string, optional, tag = "9")]
    pub cover: Option<String>,
    /// Milliseconds.
    #[prost(int64, tag = "13")]
    pub added: i64,
    #[prost(int32, tag = "14")]
    pub viewer: i32,
    #[prost(message, repeated, tag = "16")]
    pub chapters: Vec<Chapter>,
    /// Places of categories in the list, not their numbers.
    #[prost(int64, repeated, packed = "false", tag = "17")]
    pub categories: Vec<i64>,
    #[prost(message, repeated, tag = "18")]
    pub tracking: Vec<Tracking>,
    #[prost(bool, optional, tag = "100")]
    pub favorite: Option<bool>,
    #[prost(int32, optional, tag = "103")]
    pub viewer_flags: Option<i32>,
    #[prost(message, repeated, tag = "104")]
    pub history: Vec<History>,
    /// Seconds, unlike every other moment.
    #[prost(int64, optional, tag = "107")]
    pub favorite_modified: Option<i64>,
    #[prost(string, repeated, tag = "108")]
    pub excluded_scanlators: Vec<String>,
    #[prost(string, tag = "110")]
    pub notes: String,
    #[prost(bool, tag = "111")]
    pub initialized: bool,
    /// JSON object.
    #[prost(bytes = "vec", tag = "112")]
    pub memo: Vec<u8>,
    #[prost(string, repeated, tag = "114")]
    pub alt_titles: Vec<String>,
    #[prost(string, optional, tag = "116")]
    pub language: Option<String>,
    #[prost(string, optional, tag = "121")]
    pub original_language: Option<String>,
}
#[derive(Clone, PartialEq, Message)]
pub(crate) struct Chapter {
    #[prost(string, required, tag = "1")]
    pub url: String,
    #[prost(string, required, tag = "2")]
    pub name: String,
    #[prost(string, optional, tag = "3")]
    pub scanlator: Option<String>,
    #[prost(bool, tag = "4")]
    pub read: bool,
    #[prost(bool, tag = "5")]
    pub bookmark: bool,
    /// Counted from zero.
    #[prost(int64, tag = "6")]
    pub last_page: i64,
    #[prost(int64, tag = "7")]
    pub fetched: i64,
    #[prost(int64, tag = "8")]
    pub uploaded: i64,
    #[prost(float, tag = "9")]
    pub number: f32,
    #[prost(int64, tag = "10")]
    pub order: i64,
    #[prost(bytes = "vec", tag = "13")]
    pub memo: Vec<u8>,
    #[prost(string, optional, tag = "14")]
    pub volume_text: Option<String>,
    #[prost(string, optional, tag = "15")]
    pub number_text: Option<String>,
    #[prost(string, repeated, tag = "16")]
    pub scanlators: Vec<String>,
    #[prost(string, optional, tag = "17")]
    pub language: Option<String>,
}
#[derive(Clone, PartialEq, Message)]
pub(crate) struct History {
    #[prost(string, required, tag = "1")]
    pub url: String,
    #[prost(int64, required, tag = "2")]
    pub last_read: i64,
    /// Milliseconds spent in the chapter, all visits together.
    #[prost(int64, tag = "3")]
    pub duration: i64,
}
#[derive(Clone, PartialEq, Message)]
pub(crate) struct Tracking {
    #[prost(int32, required, tag = "1")]
    pub service: i32,
    #[prost(int64, required, tag = "2")]
    pub entry: i64,
    /// Before identifiers outgrew 32 bits.
    #[prost(int32, tag = "3")]
    pub old_remote: i32,
    #[prost(string, tag = "4")]
    pub url: String,
    #[prost(string, tag = "5")]
    pub title: String,
    #[prost(float, tag = "6")]
    pub progress: f32,
    #[prost(int32, tag = "7")]
    pub total: i32,
    #[prost(float, tag = "8")]
    pub score: f32,
    #[prost(int32, tag = "9")]
    pub status: i32,
    #[prost(int64, tag = "10")]
    pub started: i64,
    #[prost(int64, tag = "11")]
    pub finished: i64,
    #[prost(bool, tag = "12")]
    pub private: bool,
    #[prost(int64, tag = "100")]
    pub remote: i64,
}

/// Visit the fields of a message without decoding them: number of the field and, for
/// those that have a length, their content. `None` when the bytes make no sense.
pub(crate) fn walk<'a>(
    mut raw: &'a [u8],
    visit: &mut impl FnMut(u32, Option<&'a [u8]>, &'a [u8]) -> bool,
) -> Option<()> {
    fn varint(raw: &mut &[u8]) -> Option<u64> {
        let mut out = 0u64;
        for n in 0..10 {
            let (first, rest) = raw.split_first()?;
            *raw = rest;
            if n == 9 && *first > 1 {
                return None;
            }
            out |= u64::from(first & 0x7f) << (n * 7);
            if first & 0x80 == 0 {
                return Some(out);
            }
        }
        None
    }
    while !raw.is_empty() {
        let start = raw;
        let tag = u32::try_from(varint(&mut raw)?).ok()?;
        let number = tag >> 3;
        if number == 0 {
            return None;
        }
        let content = match tag & 7 {
            0 => {
                varint(&mut raw)?;
                None
            }
            1 => {
                raw = raw.get(8..)?;
                None
            }
            5 => {
                raw = raw.get(4..)?;
                None
            }
            2 => {
                let size = usize::try_from(varint(&mut raw)?).ok()?;
                let content = raw.get(..size)?;
                raw = &raw[size..];
                Some(content)
            }
            _ => return None,
        };
        if !visit(number, content, &start[..start.len() - raw.len()]) {
            return Some(());
        }
    }
    Some(())
}
