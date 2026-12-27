//! What a start of the application asks for: a file from the file manager, an entry of the
//! jump list, a click on a notification, the return from a sign-in page.
//!
//! Everything travels as a `sumiya:` link, so it works the same whether the application is
//! running or not. The file manager alone gives a plain path.
use crate::os;
use std::{
    ffi::{OsStr, OsString},
    fmt::Write as _,
    path::{Path, PathBuf},
};
use sumiya_core::{ChapterId, MangaId, digest};

pub const SCHEME: &str = "sumiya";

/// Chapters one link can carry: beyond this a system may start cutting.
const CHAPTERS: usize = 100;
const LONGEST: usize = 8192;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launch {
    Home,
    /// Go on with the last chapter read.
    Resume,
    Library,
    Updates,
    Downloads,
    Settings(Option<String>),
    Manga(MangaId),
    Chapter(ChapterId),
    /// Add chapters to the download queue, without showing a window.
    Save(Vec<ChapterId>),
    /// Mark chapters as read, without showing a window.
    MarkRead(Vec<ChapterId>),
    PauseDownloads,
    /// A sign-in page sends its answer: the name of the service, and what follows `?` or
    /// `#`, untouched. It comes from outside: check its `state` before believing it.
    Callback {
        service: String,
        query: String,
    },
    /// A file or a folder, as an absolute path. Whoever receives it checks that it exists.
    Open(PathBuf),
}

impl Launch {
    /// Whether this changes something by itself, or reaches into the disk. Such links are
    /// signed, since any web page can open a `sumiya:` link.
    fn acts(&self) -> bool {
        matches!(
            self,
            Self::Save(_) | Self::MarkRead(_) | Self::PauseDownloads | Self::Open(_)
        )
    }
    /// `None` for what has no link: answers of sign-in pages, which we never make, more than
    /// a hundred chapters, and paths that are relative, too long or not Unicode.
    pub fn link(&self) -> Option<String> {
        let path = match self {
            Self::Home => "home".to_owned(),
            Self::Resume => "resume".to_owned(),
            Self::Library => "library".to_owned(),
            Self::Updates => "updates".to_owned(),
            Self::Downloads => "downloads".to_owned(),
            Self::Settings(None) => "settings".to_owned(),
            Self::Settings(Some(section)) => {
                if !section_name(section) {
                    return None;
                }
                format!("settings/{section}")
            }
            Self::Manga(id) => format!("manga/{id}"),
            Self::Chapter(id) => format!("chapter/{id}"),
            Self::Save(ids) => format!("save/{}", list(ids)?),
            Self::MarkRead(ids) => format!("read/{}", list(ids)?),
            Self::PauseDownloads => "pause".to_owned(),
            Self::Open(file) => {
                let text = file.to_str().filter(|_| file.is_absolute())?;
                format!("open/{}", encode(text))
            }
            Self::Callback { .. } => return None,
        };
        let link = if self.acts() {
            format!("{SCHEME}://{path}/{}", signature(&path)?)
        } else {
            format!("{SCHEME}://{path}")
        };
        (link.len() <= LONGEST).then_some(link)
    }
    /// Reads a link without touching the disk.
    pub fn from_link(link: &str) -> Option<Self> {
        if link.len() > LONGEST {
            return None;
        }
        let (scheme, rest) = link.split_once(':')?;
        if !scheme.eq_ignore_ascii_case(SCHEME) {
            return None;
        }
        let rest = rest.trim_start_matches('/');
        let (path, query) = match rest.find(['?', '#']) {
            Some(at) => (&rest[..at], &rest[at + 1..]),
            None => (rest, ""),
        };
        let path = path.trim_end_matches('/');
        let mut parts = path.split('/');
        let (verb, value, seal) = (parts.next()?, parts.next(), parts.next());
        if parts.next().is_some() {
            return None;
        }
        let id = || value?.parse::<i64>().ok().filter(|id| *id > 0);
        let signed = |path: &str, seal: Option<&str>| {
            (seal.is_some() && seal == signature(path).as_deref()).then_some(())
        };
        Some(match verb {
            "home" => Self::Home,
            "resume" => Self::Resume,
            "library" => Self::Library,
            "updates" => Self::Updates,
            "downloads" => Self::Downloads,
            "settings" if seal.is_none() && value.is_none_or(section_name) => {
                Self::Settings(value.map(str::to_owned))
            }
            "manga" => Self::Manga(MangaId(id()?)),
            "chapter" => Self::Chapter(ChapterId(id()?)),
            "save" | "read" => {
                let value = value?;
                signed(&format!("{verb}/{value}"), seal)?;
                let ids: Option<Vec<ChapterId>> =
                    value.split(',').map(|id| id.parse().ok()).collect();
                let ids = ids.filter(|ids| ids.len() <= CHAPTERS)?;
                if verb == "save" {
                    Self::Save(ids)
                } else {
                    Self::MarkRead(ids)
                }
            }
            "open" => {
                let value = value?;
                signed(&format!("open/{value}"), seal)?;
                let file = PathBuf::from(decode(value)?);
                if !file.is_absolute() {
                    return None;
                }
                Self::Open(file)
            }
            "pause" => {
                signed("pause", value)?;
                Self::PauseDownloads
            }
            "oauth" => Self::Callback {
                service: value
                    .filter(|s| s.bytes().all(|b| b.is_ascii_alphanumeric()))?
                    .to_owned(),
                query: query.to_owned(),
            },
            _ => return None,
        })
    }
}

fn section_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
}

/// Everything but letters, digits and `-_.~` as `%XX`, slashes too: a path is one part.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}
/// `None` for broken escapes, text that is not UTF-8 and control characters.
fn decode(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        out.push(if byte == b'%' {
            let digit = |b: u8| char::from(b).to_digit(16);
            (digit(bytes.next()?)? * 16 + digit(bytes.next()?)?) as u8
        } else {
            byte
        });
    }
    let text = String::from_utf8(out).ok()?;
    (!text.contains(char::is_control)).then_some(text)
}

fn list(ids: &[ChapterId]) -> Option<String> {
    if ids.is_empty() || ids.len() > CHAPTERS {
        return None;
    }
    let ids: Vec<String> = ids.iter().map(ToString::to_string).collect();
    Some(ids.join(","))
}

/// Proves that a link was made on this computer by this user. A web page does not know
/// the number the system gave to the installation.
fn signature(path: &str) -> Option<String> {
    let machine = os::machine::installation()?;
    let user = os::machine::user();
    let mut proof = digest(format!("sumiya link\0{machine}\0{user}\0{path}").as_bytes());
    proof.truncate(24);
    Some(proof)
}

/// The path in a `file:` address of this computer. File managers of Linux give addresses
/// to programs that also open links.
fn local_file(uri: &str) -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    let (scheme, rest) = uri.split_once("://")?;
    let (host, _) = rest.split_once('/')?;
    let near = host.is_empty() || host.eq_ignore_ascii_case("localhost");
    let path = near && scheme.eq_ignore_ascii_case("file");
    path.then(|| decode(&rest[host.len()..]).map(PathBuf::from))?
}

/// The command line of one start, ours or handed over by a second process.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    /// In the order given. Several files can be opened at once.
    pub launches: Vec<Launch>,
    /// `--new-window`: do not reuse the window already open.
    pub new_window: bool,
}
impl Request {
    /// `arguments` without the name of the program. Relative paths start from `folder`.
    /// Anything unknown is left out, and so are files that do not exist.
    pub fn parse<A: AsRef<OsStr>>(
        arguments: impl IntoIterator<Item = A>,
        folder: Option<&Path>,
    ) -> Self {
        let mut request = Self::default();
        for argument in arguments {
            let argument = argument.as_ref();
            if argument == "--new-window" {
                request.new_window = true;
            } else if let Some(text) = argument.to_str()
                && text
                    .get(..=SCHEME.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case("sumiya:"))
            {
                request.launches.extend(Launch::from_link(text));
            } else if !argument.to_string_lossy().starts_with("--") {
                let file = argument.to_str().and_then(local_file);
                let file = file.unwrap_or_else(|| PathBuf::from(argument));
                let path = match folder {
                    // An absolute path replaces the folder.
                    Some(folder) => folder.join(file),
                    None => file,
                };
                if path.is_absolute() && path.exists() {
                    request.launches.push(Launch::Open(path));
                }
            }
        }
        request
    }
    /// The command line of this process.
    pub fn current() -> Self {
        let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
        Self::parse(arguments, std::env::current_dir().ok().as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Absolute paths with everything a link has to protect.
    #[cfg(windows)]
    const FILES: [&str; 4] = [
        r"C:\Fumetti\日本語 è 📚\Vol. 1 (100%) #2? a+b&c.cbz",
        r"C:\100%25\%2F..%5C.cbz",
        r"\\server\condivisa\Serie A\1.cbr",
        "D:/Manga/con/barre",
    ];
    #[cfg(not(windows))]
    const FILES: [&str; 4] = [
        "/home/è/日本語 📚/Vol. 1 (100%) #2? a+b&c.cbz",
        "/100%25/%2F..%5C.cbz",
        "/mnt/condivisa/Serie A\\1.cbr",
        "/Manga/con/barre",
    ];
    const ROOT: &str = if cfg!(windows) { r"C:\" } else { "/" };

    #[test]
    fn links_come_back_the_same() {
        let all = [
            Launch::Home,
            Launch::Resume,
            Launch::Library,
            Launch::Updates,
            Launch::Downloads,
            Launch::Settings(None),
            Launch::Settings(Some("reader".into())),
            Launch::Manga(MangaId(12)),
            Launch::Chapter(ChapterId(7)),
            Launch::Save(vec![ChapterId(1), ChapterId(22)]),
            Launch::MarkRead(vec![ChapterId(3)]),
            Launch::PauseDownloads,
        ];
        let files = FILES.map(|file| Launch::Open(file.into()));
        for launch in all.into_iter().chain(files) {
            let link = launch.link().unwrap();
            assert_eq!(Launch::from_link(&link), Some(launch.clone()), "{link}");
            // Browsers and the shell like to add a slash and change the case.
            let changed = format!("SUMIYA{}/", &link[6..]);
            assert_eq!(Launch::from_link(&changed), Some(launch));
        }
        assert_eq!(Launch::Save(vec![ChapterId(1); 101]).link(), None);
        // Relative, and too long for a link.
        assert_eq!(Launch::Open("cartella/a.cbz".into()).link(), None);
        assert_eq!(
            Launch::Open(format!("{ROOT}{}", "あ".repeat(1000)).into()).link(),
            None
        );
    }
    #[test]
    fn a_web_page_cannot_act() {
        for link in [
            "sumiya://save/1,2",
            "sumiya://read/1/0123456789abcdef01234567",
            "sumiya://pause",
            "sumiya://open/C%3A%5CWindows",
            "sumiya://open/C%3A%5CWindows/0123456789abcdef01234567",
            "sumiya://manga/-1",
            "sumiya://manga/1/2/3",
            "sumiya://run/calc",
            "https://example.org",
            "sumiya",
        ] {
            assert_eq!(Launch::from_link(link), None, "{link}");
        }
        // The proof of one link does not fit another.
        let link = Launch::Save(vec![ChapterId(1)]).link().unwrap();
        assert_eq!(Launch::from_link(&link.replace("save/1", "save/2")), None);
        assert_eq!(Launch::from_link(&link.replace("save", "read")), None);
        // Signed, and still refused: relative paths, broken escapes, control characters.
        let root = encode(ROOT);
        for path in ["a.cbz", "{}a%0", "{}a%00", "{}%FF"] {
            let path = format!("open/{}", path.replace("{}", &root));
            let link = format!("sumiya://{path}/{}", signature(&path).unwrap());
            assert_eq!(Launch::from_link(&link), None, "{link}");
        }
        assert_eq!(
            Launch::from_link("sumiya://oauth/anilist#access_token=x&state=y"),
            Some(Launch::Callback {
                service: "anilist".into(),
                query: "access_token=x&state=y".into()
            })
        );
    }
    #[test]
    fn command_lines() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Capitolo città 1.cbz");
        std::fs::write(&file, b"x").unwrap();
        let r = Request::parse(
            [
                "--new-window",
                "Capitolo città 1.cbz",
                "missing.cbz",
                "--snap",
                "sumiya://library",
            ],
            Some(dir.path()),
        );
        assert!(r.new_window);
        assert_eq!(r.launches, [Launch::Open(file.clone()), Launch::Library]);
        #[cfg(not(windows))]
        {
            let uri = format!(
                "file://{}",
                encode(file.to_str().unwrap()).replace("%2F", "/")
            );
            assert_eq!(
                Request::parse([&uri], None).launches,
                [Launch::Open(file.clone())]
            );
            let away = uri.replace("file://", "file://elsewhere");
            assert!(Request::parse([&away], None).launches.is_empty());
        }
        assert_eq!(Request::parse([&file], None).launches, [Launch::Open(file)]);
    }
    proptest! {
        #[test]
        fn hostile_links_do_no_harm(link in "(sumiya:)?[ -~é/]{0,60}") {
            if let Some(launch) = Launch::from_link(&link) {
                prop_assert!(!launch.acts());
            }
        }
    }
}
