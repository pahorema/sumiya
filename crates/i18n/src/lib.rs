//! Every word the reader sees, and how numbers, dates and sizes are written.
//!
//! Messages live in `locales/*.ftl`, a small part of [Fluent](https://projectfluent.org).
//! Italian and English are inside the program; a file called after its language, such as
//! `fr.ftl`, in the folder given to [`set_folder`] adds one, and what it lacks is shown in
//! English. On Linux and Android a message with `-linux` after its name takes the place
//! of the plain one. On Android a message with `-android` takes precedence over both.
//!
//! ```
//! use sumiya_i18n::{set_language, t, t_args, tr};
//! set_language("en");
//! assert_eq!(t("cancel"), "Cancel");
//! assert_eq!(t_args("chapters-count", &[("count", "1")]), "1 chapter");
//! assert_eq!(tr!("chapters-count", count = 12), "12 chapters");
//! ```
//!
//! Looking up a message costs a few tens of nanoseconds and, when it has no variables,
//! no memory: call it while drawing.
#![forbid(unsafe_code)]

mod format;
pub mod ftl;
mod locale;
mod names;
mod system;

pub use format::*;
pub use locale::{Args, Fallback, Locale};
pub use names::Named;
#[cfg(target_os = "android")]
pub use system::set_system_languages;
pub use system::{local_offset, system_languages};

use std::{
    borrow::Cow,
    cell::Cell,
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        LazyLock, Mutex, MutexGuard, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

pub const IT: &str = "it";
pub const EN: &str = "en";
/// A made-up language for testing layouts, under the name Windows gives it.
pub const PSEUDO: &str = "qps-ploc";
const EMBEDDED: [(&str, &str); 2] = [
    (EN, include_str!("../locales/en.ftl")),
    (IT, include_str!("../locales/it.ftl")),
];
/// A language file from outside.
const LARGEST: u64 = 4 << 20;

/// The languages inside the program. English is where every search ends.
fn embedded(tag: &str) -> &'static Locale {
    static ENGLISH: LazyLock<Locale> = LazyLock::new(|| read(EN, EMBEDDED[0].1, None));
    static ITALIAN: LazyLock<Locale> = LazyLock::new(|| read(IT, EMBEDDED[1].1, Some(english)));
    if tag == IT { &ITALIAN } else { &ENGLISH }
}
fn english() -> &'static Locale {
    embedded(EN)
}
fn italian() -> &'static Locale {
    embedded(IT)
}
fn read(tag: &'static str, source: &'static str, next: Option<Fallback>) -> Locale {
    let (locale, problems) = Locale::parse(tag, source, next);
    for problem in problems.iter().take(20) {
        tracing::warn!(tag, line = problem.line, "{}", problem.what);
    }
    locale
}

#[derive(Default)]
struct Shelf {
    folder: Option<PathBuf>,
    /// Languages already read from the folder. They are never freed, so each is read once.
    outside: Vec<&'static Locale>,
}
fn shelf() -> MutexGuard<'static, Shelf> {
    static SHELF: Mutex<Shelf> = Mutex::new(Shelf {
        folder: None,
        outside: Vec::new(),
    });
    SHELF.lock().unwrap_or_else(PoisonError::into_inner)
}

static CURRENT: RwLock<Option<&'static Locale>> = RwLock::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(1);

/// The language in use; English until [`set_language`] is called.
pub fn current() -> &'static Locale {
    thread_local! {
        static SEEN: Cell<(u64, Option<&'static Locale>)> = const { Cell::new((0, None)) };
    }
    let generation = GENERATION.load(Ordering::Acquire);
    if let (seen, Some(locale)) = SEEN.get()
        && seen == generation
    {
        return locale;
    }
    let locale = CURRENT
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .unwrap_or_else(|| embedded(EN));
    SEEN.set((generation, Some(locale)));
    locale
}
/// Changes whenever the language does: whoever keeps finished text compares it.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// Where further languages are. Call it before [`set_language`].
pub fn set_folder(folder: impl Into<PathBuf>) {
    shelf().folder = Some(folder.into());
}
/// Languages to choose from: tag and name, in the language itself.
pub fn languages() -> Vec<(String, String)> {
    let name = |locale: &Locale| {
        (
            locale.tag().to_owned(),
            locale.text("language-self").into_owned(),
        )
    };
    let mut all = vec![name(embedded(IT)), name(embedded(EN))];
    // `load` locks the shelf again, so it must not be held through the loop.
    let folder = shelf().folder.clone();
    for tag in outside_tags(folder.as_deref()) {
        if !all
            .iter()
            .any(|(known, _)| known.eq_ignore_ascii_case(&tag))
            && let Some(locale) = load(&tag)
        {
            all.push(name(locale));
        }
    }
    all
}
fn outside_tags(folder: Option<&Path>) -> Vec<String> {
    let mut tags: Vec<String> = folder
        .and_then(|folder| std::fs::read_dir(folder).ok())
        .into_iter()
        .flatten()
        .take(200)
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let tag = path.file_stem()?.to_str()?;
            (path.extension()? == "ftl" && valid_tag(tag)).then(|| tag.to_owned())
        })
        .collect();
    tags.sort_unstable();
    tags
}
fn valid_tag(tag: &str) -> bool {
    (2..=35).contains(&tag.len()) && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// A language by its exact tag. A file outside comes before the one inside the program,
/// and takes from it what it lacks, so translators can try their corrections.
pub fn load(tag: &str) -> Option<&'static Locale> {
    if tag.eq_ignore_ascii_case(PSEUDO) {
        static PSEUDO_LOCALE: LazyLock<Locale> = LazyLock::new(|| embedded(EN).pseudo(PSEUDO));
        return Some(&PSEUDO_LOCALE);
    }
    let inside = [IT, EN]
        .into_iter()
        .find(|own| own.eq_ignore_ascii_case(tag));
    let mut shelf = shelf();
    if let Some(known) = shelf
        .outside
        .iter()
        .find(|l| l.tag().eq_ignore_ascii_case(tag))
    {
        return Some(known);
    }
    let file = shelf
        .folder
        .as_ref()
        .filter(|_| valid_tag(tag))
        .map(|folder| folder.join(format!("{tag}.ftl")))
        .filter(|file| {
            file.metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= LARGEST)
        });
    let Some(file) = file else {
        return inside.map(embedded);
    };
    let source = match std::fs::read_to_string(&file) {
        Ok(source) => locale::leak(source),
        Err(e) => {
            tracing::warn!("language file {}: {e}", file.display());
            return inside.map(embedded);
        }
    };
    let tag = locale::leak(tag.to_owned());
    let made: &'static Locale = Box::leak(Box::new(read(
        tag,
        source,
        Some(if inside == Some(IT) { italian } else { english }),
    )));
    shelf.outside.push(made);
    Some(made)
}

/// Change the language of the program. An empty tag follows the system. What is not there
/// falls back: `de-AT`, `de`, English. Returns the tag of the language found.
pub fn set_language(tag: &str) -> &'static str {
    let wanted = if tag.is_empty() {
        system_languages()
    } else {
        vec![tag.to_owned()]
    };
    let found = wanted
        .iter()
        .flat_map(|tag| {
            // From the most to the least specific.
            std::iter::successors(Some(tag.as_str()), |tag| Some(tag.rsplit_once('-')?.0))
        })
        .find_map(load)
        .unwrap_or_else(|| embedded(EN));
    *CURRENT.write().unwrap_or_else(PoisonError::into_inner) = Some(found);
    GENERATION.fetch_add(1, Ordering::Release);
    found.tag()
}

/// Speak like the system unless a language was chosen already: for what has to be said when
/// the settings could not be read.
pub fn speak_early() {
    let silent = CURRENT
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .is_none();
    if silent {
        set_language("");
    }
}

/// Said once per key: a key may be asked for in every frame.
fn missing(key: &str) {
    static SAID: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    if said.len() < 500 && said.insert(key.to_owned()) {
        tracing::warn!(key, "no such message");
    }
}

/// The message of a key. Never fails: English follows, then the key itself.
pub fn t(key: &str) -> Cow<'static, str> {
    current().text(key)
}
/// The message of a key with its values. Values that look like numbers choose the plural;
/// both `12345` and `12.345` do.
pub fn t_args(key: &str, args: &[(&str, &str)]) -> String {
    current().format(key, args)
}
/// The name of a command, `t("command-" + id)` without building the key.
pub fn command(id: &str) -> Cow<'static, str> {
    current().command(id)
}
/// What an error or a notice carries: a key and owned values.
pub fn message(key: &str, args: &[(&'static str, String)]) -> String {
    let args: Vec<(&str, &str)> = args.iter().map(|(n, v)| (*n, v.as_str())).collect();
    t_args(key, &args)
}
/// What went wrong, for the reader.
pub fn error(e: &sumiya_core::Error) -> String {
    message(e.message_key(), e.args())
}

/// `tr!("key")`, or `tr!("key", count = 3, name = title)` with any values that can be
/// printed.
#[macro_export]
macro_rules! tr {
    ($key:expr $(,)?) => { $crate::t($key) };
    ($key:expr, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::t_args($key, &[$((stringify!($name), &*$value.to_string())),+])
    };
}

#[cfg(test)]
mod tests;
