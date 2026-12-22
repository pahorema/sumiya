//! `recently-used.xbel`: the list of recent files every program of the desktop shares.
//!
//! Only what is ours is touched. The rest of the file, which other programs wrote, keeps
//! every byte it has.
use super::desktop;
use std::{
    fmt::Write as _,
    fs,
    ops::Range,
    path::{Path, PathBuf},
};
use sumiya_core::{Context, ErrorKind, Result, Timestamp, ensure};

const LARGEST: u64 = 16 << 20;
const EMPTY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0" xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks" xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info">
</xbel>
"#;

pub fn list() -> PathBuf {
    desktop::data().join("recently-used.xbel")
}

fn read(list: &Path) -> Result<Option<String>> {
    match fs::metadata(list) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(meta) => ensure!(meta.len() <= LARGEST, Storage, "recent files: too many"),
    }
    let text = fs::read_to_string(list)?;
    Ok((!text.trim().is_empty()).then_some(text))
}

/// One file in the list.
struct Mark {
    whole: Range<usize>,
    address: String,
    /// Our line among those of the programs that opened it.
    ours: Option<Range<usize>>,
    /// Where another line would go.
    programs_end: Option<usize>,
    others: usize,
}
struct List {
    marks: Vec<Mark>,
    end: usize,
}
fn parse(text: &str, program: &str) -> Result<List> {
    let document =
        roxmltree::Document::parse(text).or_kind(ErrorKind::Corrupt, "the list of recent files")?;
    let root = document.root_element();
    ensure!(
        root.has_tag_name("xbel"),
        Corrupt,
        "the list of recent files is something else"
    );
    let marks = root
        .children()
        .filter(|node| node.has_tag_name("bookmark"))
        .map(|node| {
            let programs = node
                .descendants()
                .find(|n| n.tag_name().name() == "applications");
            let lines = || {
                programs
                    .into_iter()
                    .flat_map(|p| p.children())
                    .filter(|n| n.is_element())
            };
            Mark {
                whole: node.range(),
                address: node.attribute("href").unwrap_or_default().to_owned(),
                ours: lines()
                    .find(|n| n.attribute("name") == Some(program))
                    .map(|n| n.range()),
                programs_end: lines().next_back().map(|n| n.range().end),
                others: lines()
                    .filter(|n| n.attribute("name") != Some(program))
                    .count(),
            }
        })
        .collect();
    // Before the closing tag, or in place of the end of one that closes itself.
    let end = text[root.range()]
        .rfind("</")
        .map(|at| root.range().start + at);
    Ok(List {
        marks,
        end: end.or_kind(ErrorKind::Corrupt, "an empty list of recent files")?,
    })
}

/// `2026-12-22T15:22:41Z`
fn stamp(now: Timestamp) -> String {
    let (year, month, date) = now.day(0).civil();
    let seconds = now.get().rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{date:02}T{:02}:{:02}:{:02}Z",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// What the desktop calls the type of a file we open.
pub fn mime(path: &Path) -> &'static str {
    let name = path.extension().unwrap_or_default().to_string_lossy();
    match name.to_ascii_lowercase().as_str() {
        _ if path.is_dir() => "inode/directory",
        "cbz" => "application/vnd.comicbook+zip",
        "cbr" => "application/vnd.comicbook-rar",
        "cb7" => "application/x-cb7",
        "cbt" => "application/x-cbt",
        "epub" => "application/epub+zip",
        "zip" => "application/zip",
        "rar" => "application/vnd.rar",
        "7z" => "application/x-7z-compressed",
        "tar" => "application/x-tar",
        _ => "application/octet-stream",
    }
}

pub fn add(list: &Path, path: &Path, program: &str) -> Result<()> {
    let text = read(list)?.unwrap_or_else(|| EMPTY.to_owned());
    let now = stamp(Timestamp::now());
    let address = desktop::address(path);
    let ours = std::env::current_exe()?;
    let line = format!(
        r#"<bookmark:application name="{}" exec="&apos;{} %u&apos;" modified="{now}" count="1"/>"#,
        escape(program),
        escape(&ours.to_string_lossy())
    );
    let List { marks, end } = parse(&text, program)?;
    let old = marks.into_iter().find(|mark| mark.address == address);
    let mut next = String::with_capacity(text.len() + 1024);
    match old {
        // Others opened it too: our line changes, and the time of the whole.
        Some(mark) if mark.others > 0 => {
            let at = mark.ours.or(mark.programs_end.map(|end| end..end));
            let at = at.or_kind(ErrorKind::Internal, "a line without a place")?;
            next.push_str(&text[..mark.whole.start]);
            next.push_str(&renewed(&text[mark.whole.start..at.start], &now));
            next.push_str(&line);
            next.push_str(&text[at.end..]);
        }
        old => {
            let (before, after) = match old {
                Some(mark) => (mark.whole.start, mark.whole.end),
                None => (end, end),
            };
            next.push_str(&text[..before]);
            let _ = write!(
                next,
                r#"  <bookmark href="{}" added="{now}" modified="{now}" visited="{now}">
    <info>
      <metadata owner="http://freedesktop.org">
        <mime:mime-type type="{}"/>
        <bookmark:applications>
          {line}
        </bookmark:applications>
      </metadata>
    </info>
  </bookmark>
"#,
                escape(&address),
                mime(path)
            );
            next.push_str(text[after..].trim_start_matches('\n'));
        }
    }
    keep(list, &next, program)
}
/// The opening tag of a mark, with new times.
fn renewed(text: &str, now: &str) -> String {
    let (tag, rest) = text.split_at(text.find('>').unwrap_or(0));
    let mut tag = tag.to_owned();
    for name in [" modified=\"", " visited=\""] {
        let Some(at) = tag.find(name).map(|at| at + name.len()) else {
            continue;
        };
        if let Some(length) = tag[at..].find('"') {
            tag.replace_range(at..at + length, now);
        }
    }
    tag + rest
}

pub fn clear(list: &Path, program: &str) -> Result<()> {
    let Some(text) = read(list)? else {
        return Ok(());
    };
    let List { marks, .. } = parse(&text, program)?;
    let mut next = String::with_capacity(text.len());
    let mut at = 0;
    for mark in &marks {
        let Some(ours) = &mark.ours else { continue };
        let gone = if mark.others == 0 { &mark.whole } else { ours };
        // With the spaces in front of it, so that no empty line stays.
        next.push_str(text[at..gone.start].trim_end());
        at = gone.end;
    }
    if at == 0 {
        return Ok(());
    }
    next.push_str(&text[at..]);
    keep(list, &next, program)
}

/// Never replace the list with something that cannot be read back.
fn keep(list: &Path, text: &str, program: &str) -> Result<()> {
    parse(text, program)?;
    desktop::write(list, text.as_bytes(), 0o600)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OTHERS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0"
      xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks"
      xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info"
>
  <bookmark href="file:///home/a/x.png" added="2026-01-01T00:00:00.5Z" modified="2026-01-01T00:00:00.5Z" visited="2026-01-01T00:00:00.5Z">
    <info>
      <metadata owner="http://freedesktop.org">
        <mime:mime-type type="image/png"/>
        <bookmark:applications>
          <bookmark:application name="Viewer &amp; more" exec="&apos;viewer %u&apos;" modified="2026-01-01T00:00:00.5Z" count="3"/>
        </bookmark:applications>
      </metadata>
    </info>
  </bookmark>
</xbel>
"#;

    #[test]
    fn files_come_and_go_and_others_stay() {
        let dir = tempfile::tempdir().unwrap();
        let list = dir.path().join("recently-used.xbel");
        clear(&list, "Sumiya").unwrap();
        assert!(!list.exists());
        fs::write(&list, OTHERS).unwrap();
        let comic = Path::new("/home/a/Città & <co>/Vol. 1 \"b\".cbz");
        add(&list, comic, "Sumiya").unwrap();
        // Opened again, and one that another program has opened as well.
        add(&list, comic, "Sumiya").unwrap();
        add(&list, Path::new("/home/a/x.png"), "Sumiya").unwrap();
        add(&list, Path::new("/home/a/x.png"), "Sumiya").unwrap();
        let text = fs::read_to_string(&list).unwrap();
        let known = parse(&text, "Sumiya").unwrap();
        assert_eq!(known.marks.len(), 2);
        assert!(known.marks.iter().all(|mark| mark.ours.is_some()));
        assert_eq!((known.marks[0].others, known.marks[1].others), (1, 0));
        assert_eq!(known.marks[1].address, desktop::address(comic));
        assert!(
            text.contains("application/vnd.comicbook+zip") && text.contains("Viewer &amp; more")
        );
        assert!(!text.contains(r#"visited="2026-01-01"#));

        clear(&list, "Sumiya").unwrap();
        let text = fs::read_to_string(&list).unwrap();
        assert!(!text.contains("Sumiya"));
        let known = parse(&text, "Sumiya").unwrap();
        assert_eq!((known.marks.len(), known.marks[0].others), (1, 1));
        clear(&list, "Sumiya").unwrap();
        assert_eq!(fs::read_to_string(&list).unwrap(), text);
    }
    #[test]
    fn the_first_file_and_a_damaged_list() {
        let dir = tempfile::tempdir().unwrap();
        let list = dir.path().join("share/recently-used.xbel");
        add(&list, Path::new("/a.epub"), "Sumiya").unwrap();
        let text = fs::read_to_string(&list).unwrap();
        assert_eq!(parse(&text, "Sumiya").unwrap().marks.len(), 1);
        clear(&list, "Sumiya").unwrap();
        let text = fs::read_to_string(&list).unwrap();
        assert!(parse(&text, "Sumiya").unwrap().marks.is_empty());
        fs::write(&list, "<xbel><bookmark>").unwrap();
        let e = add(&list, Path::new("/a.epub"), "Sumiya").unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Corrupt);
        assert_eq!(fs::read_to_string(&list).unwrap(), "<xbel><bookmark>");
    }
    #[test]
    fn moments() {
        assert_eq!(stamp(Timestamp(1_797_890_323)), "2026-12-21T21:58:43Z");
    }
}
