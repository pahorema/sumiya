//! EPUB made of pictures: pages in the order of the spine, contents, metadata.
use super::{
    FoundEntry, MAX_HEADER_BYTES, TocEntry, charge_headers, ensure_pages, index::PageEntry,
    span::Spans,
};
use crate::{
    image::is_page_name,
    info::{ComicInfo, MangaFlag, damaged, xml_text},
    limits::{MAX_PAGES, MAX_XML, MAX_XML_TOTAL},
};
use roxmltree::{Document, Node};
use std::collections::HashMap;
use sumiya_core::{Ctl, Error, ErrorKind, Result};

pub(super) struct Epub {
    pub pages: Vec<PageEntry>,
    pub info: ComicInfo,
    pub cover: Option<u32>,
    pub toc: Vec<TocEntry>,
}

struct Files<'a> {
    spans: &'a Spans,
    entries: HashMap<&'a str, &'a FoundEntry>,
    /// Some producers disagree with themselves about upper case.
    folded: HashMap<String, &'a FoundEntry>,
    budget: u64,
    paths_left: u64,
    ctl: &'a Ctl,
}
impl<'a> Files<'a> {
    fn find(&self, name: &str) -> Option<&'a FoundEntry> {
        self.entries
            .get(name)
            .or_else(|| self.folded.get(&name.to_lowercase()))
            .copied()
    }
    fn text(&mut self, name: &str) -> Result<String> {
        let entry = self.find(name).ok_or_else(|| {
            Error::new(ErrorKind::Corrupt, format!("{name} is missing"))
                .key("error-archive-damaged")
        })?;
        if entry.size > MAX_XML || entry.size > self.budget {
            return Err(
                Error::new(ErrorKind::Invalid, "EPUB text too large").key("error-archive-damaged")
            );
        }
        self.budget -= entry.size;
        xml_text(&self.spans.read(&entry.page(), None, self.ctl)?)
    }
    fn push_page(&mut self, pages: &mut Vec<PageEntry>, entry: &FoundEntry) -> Result<()> {
        ensure_pages(pages.len() + 1)?;
        charge_headers(&mut self.paths_left, entry.name.len())?;
        pages.push(entry.page());
        Ok(())
    }
}

/// XHTML with named entities is not well formed XML on its own: the reader of the book
/// only wants pictures, so entities other than those of XML become spaces.
fn parse(text: &str) -> Result<Document<'_>> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        nodes_limit: 2_000_000,
        ..Default::default()
    };
    Document::parse_with_options(text, options).map_err(damaged)
}
fn without_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest
            .as_bytes()
            .iter()
            .take(12)
            .position(|&b| b == b';')
            .filter(|end| {
                (2..12).contains(end) && rest[1..*end].chars().all(char::is_alphanumeric)
            });
        match end {
            Some(end) if !matches!(&rest[1..end], "amp" | "lt" | "gt" | "quot" | "apos") => {
                out.push(' ');
                rest = &rest[end + 1..];
            }
            Some(end) => {
                out.push_str(&rest[..=end]);
                rest = &rest[end + 1..];
            }
            None if rest.starts_with("&#") => {
                out.push('&');
                rest = &rest[1..];
            }
            None => {
                out.push_str("&amp;");
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A link inside the book: its file and its fragment. Links that leave it are ignored.
fn target(document: &str, link: &str) -> Option<(String, String)> {
    let (link, fragment) = link.split_once('#').unwrap_or((link, ""));
    let link = link.split('?').next()?;
    if link.contains(':') || link.starts_with('/') || link.contains('\\') {
        return None;
    }
    let link = percent_encoding::percent_decode_str(link)
        .decode_utf8()
        .ok()?;
    let mut parts: Vec<&str> = document.split('/').collect();
    if !link.is_empty() {
        parts.pop();
    }
    for part in link.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some((parts.join("/"), fragment.to_owned()))
}
fn file(document: &str, link: &str) -> Option<String> {
    target(document, link).map(|(file, _)| file)
}

fn content(node: Node<'_, '_>) -> Option<String> {
    // Both text and markup can be shared by thousands of enclosing links or subjects.
    let limit = if node.tag_name().name() == "description" {
        20_000
    } else {
        512
    };
    let mut text = String::new();
    let mut space = false;
    for c in node
        .descendants()
        .take(limit)
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .flat_map(str::chars)
        .take(limit)
    {
        if c.is_whitespace() {
            space = !text.is_empty();
        } else {
            if space {
                text.push(' ');
                space = false;
            }
            text.push(c);
        }
    }
    (!text.is_empty()).then_some(text)
}

pub(super) fn read(entries: &[FoundEntry], spans: &Spans, ctl: &Ctl) -> Result<Epub> {
    let mut files = Files {
        spans,
        entries: entries.iter().map(|e| (e.name.as_str(), e)).collect(),
        folded: entries.iter().map(|e| (e.name.to_lowercase(), e)).collect(),
        budget: MAX_XML_TOTAL,
        paths_left: MAX_HEADER_BYTES,
        ctl,
    };
    let container = files.text("META-INF/container.xml")?;
    let opf = Document::parse(&container)
        .map_err(damaged)?
        .descendants()
        .find_map(|n| n.attribute("full-path").map(str::to_owned))
        .ok_or_else(|| {
            Error::new(ErrorKind::Corrupt, "container without a package")
                .key("error-archive-damaged")
        })?;
    let text = files.text(&opf)?;
    let package = parse(&text)?;

    struct Item {
        file: String,
        kind: String,
        properties: String,
    }
    let mut manifest = HashMap::new();
    for node in package
        .descendants()
        .filter(|n| n.tag_name().name() == "item")
    {
        let Some(id) = node.attribute("id") else {
            continue;
        };
        let Some(path) = node.attribute("href").and_then(|href| file(&opf, href)) else {
            continue;
        };
        charge_headers(&mut files.paths_left, path.capacity())?;
        let get = |name| node.attribute(name).unwrap_or_default().to_owned();
        manifest.insert(
            id,
            Item {
                file: path,
                kind: get("media-type"),
                properties: get("properties"),
            },
        );
    }
    let spine = package
        .descendants()
        .find(|n| n.tag_name().name() == "spine");

    let mut pages: Vec<PageEntry> = Vec::new();
    // Where each document starts, and each anchor inside it.
    let mut starts: HashMap<&str, u32> = HashMap::new();
    let mut anchors: HashMap<&str, HashMap<String, u32>> = HashMap::new();
    let mut letters = 0;
    let mut broken = None;
    for item in spine
        .iter()
        .flat_map(|s| s.children())
        .filter(|n| n.tag_name().name() == "itemref")
        .filter_map(|n| manifest.get(n.attribute("idref")?))
    {
        ctl.check()?;
        let here = pages.len() as u32;
        starts.entry(&item.file).or_insert(here);
        if is_page_name(&item.file) {
            if let Some(entry) = files.find(&item.file) {
                files.push_page(&mut pages, entry)?;
            }
            continue;
        }
        let html = files.text(&item.file).map(|t| without_entities(&t));
        let html = match html {
            Ok(html) => html,
            Err(e) => {
                broken = Some(e);
                continue;
            }
        };
        let document = match parse(&html) {
            Ok(document) => document,
            Err(e) => {
                broken = Some(e);
                continue;
            }
        };
        for node in document.descendants() {
            if let Some(text) = node.text().filter(|_| node.is_text()) {
                letters += text.chars().filter(|c| c.is_alphanumeric()).count();
            }
            if let Some(id) = node.attribute("id") {
                anchors
                    .entry(&item.file)
                    .or_default()
                    .insert(id.to_owned(), pages.len() as u32);
            }
            if !matches!(node.tag_name().name(), "img" | "image") {
                continue;
            }
            let found = node
                .attributes()
                .find(|a| matches!(a.name(), "src" | "href"))
                .and_then(|a| file(&item.file, a.value()))
                .and_then(|name| files.find(&name))
                .filter(|e| is_page_name(&e.name));
            if let Some(entry) = found {
                // The same picture twice in a row is one drawing shown by two layers.
                if pages.last().is_none_or(|last| last.name != entry.name) {
                    files.push_page(&mut pages, entry)?;
                }
            }
        }
    }
    if pages.is_empty() && letters == 0 {
        return Err(broken.unwrap_or_else(super::no_pages));
    }
    // A novel with a few drawings is not something this reader can show.
    if letters > 2000 + pages.len() * 400 {
        return Err(
            Error::new(ErrorKind::Unsupported, "an EPUB made of text").key("error-epub-text")
        );
    }

    let mut pictures = HashMap::new();
    for (i, page) in pages.iter().enumerate() {
        pictures.entry(page.name.as_str()).or_insert(i as u32);
    }
    let page_of = |name: &str| pictures.get(name).copied();
    let place = |document: &str, link: &str| {
        let (name, anchor) = target(document, link)?;
        let page = anchors
            .get(name.as_str())
            .and_then(|ids| ids.get(&anchor))
            .or_else(|| starts.get(name.as_str()))
            .copied()
            .or_else(|| page_of(&name))?;
        ((page as usize) < pages.len()).then_some(page)
    };

    let mut toc = Vec::new();
    let mut text_left = MAX_XML;
    let nav = manifest
        .values()
        .find(|i| i.properties.split_whitespace().any(|p| p == "nav"));
    if let Some(nav) = nav
        && let Ok(html) = files.text(&nav.file).map(|t| without_entities(&t))
        && let Ok(document) = parse(&html)
    {
        let list = document
            .descendants()
            .filter(|n| n.tag_name().name() == "nav")
            .find(|n| {
                n.attributes()
                    .any(|a| a.name() == "type" && a.value() == "toc")
            });
        for link in list.iter().flat_map(|n| n.descendants()) {
            if link.tag_name().name() == "a"
                && let Some(page) = link.attribute("href").and_then(|h| place(&nav.file, h))
                && let Some(title) = content(link)
            {
                charge_headers(&mut text_left, title.capacity())?;
                toc.push(TocEntry { title, page });
                if toc.len() == MAX_PAGES {
                    break;
                }
            }
        }
    }
    let ncx = spine
        .and_then(|s| manifest.get(s.attribute("toc")?))
        .or_else(|| {
            manifest
                .values()
                .find(|i| i.kind == "application/x-dtbncx+xml")
        });
    if toc.is_empty()
        && let Some(ncx) = ncx
        && let Ok(text) = files.text(&ncx.file)
        && let Ok(document) = parse(&text)
    {
        for point in document
            .descendants()
            .filter(|n| n.tag_name().name() == "navPoint")
        {
            let child = |name| point.children().find(|n| n.tag_name().name() == name);
            if let Some(page) = child("content")
                .and_then(|n| n.attribute("src"))
                .and_then(|h| place(&ncx.file, h))
                && let Some(title) = child("navLabel").and_then(content)
            {
                charge_headers(&mut text_left, title.capacity())?;
                toc.push(TocEntry { title, page });
                if toc.len() == MAX_PAGES {
                    break;
                }
            }
        }
    }

    let cover = manifest
        .values()
        .find(|i| i.properties.split_whitespace().any(|p| p == "cover-image"))
        .or_else(|| {
            let id = package
                .descendants()
                .find(|n| n.tag_name().name() == "meta" && n.attribute("name") == Some("cover"))?
                .attribute("content")?;
            manifest.get(id)
        })
        .and_then(|i| page_of(&i.file).or_else(|| starts.get(i.file.as_str()).copied()));
    let mut info = metadata(&package, ctl, &mut text_left)?;
    if let Some(direction) = spine.and_then(|s| s.attribute("page-progression-direction")) {
        info.manga = match direction {
            "rtl" => MangaFlag::YesAndRightToLeft,
            "ltr" => MangaFlag::No,
            _ => MangaFlag::Unknown,
        };
    }
    Ok(Epub {
        pages,
        info,
        cover,
        toc,
    })
}

fn metadata(package: &Document<'_>, ctl: &Ctl, text_left: &mut u64) -> Result<ComicInfo> {
    // EPUB 3 writes facts about an element in another one that points at it.
    let mut facts = HashMap::new();
    for node in package.descendants() {
        if let Some(property @ ("role" | "group-position")) = node.attribute("property")
            && let Some(id) = node.attribute("refines").and_then(|r| r.strip_prefix('#'))
        {
            ctl.check()?;
            if let std::collections::hash_map::Entry::Vacant(slot) = facts.entry((id, property)) {
                let value = content(node);
                if let Some(text) = &value {
                    charge_headers(text_left, text.capacity())?;
                }
                slot.insert(value);
            }
        }
    }
    let mut info = ComicInfo::default();
    let first = |name: &str| {
        package
            .descendants()
            .find(|n| n.tag_name().name() == name)
            .and_then(content)
    };
    info.title = first("title");
    info.publisher = first("publisher");
    info.summary = first("description");
    info.language = first("language").filter(|l| l != "und");
    let mut writers = Vec::new();
    let mut artists = Vec::new();
    for node in package.descendants() {
        ctl.check()?;
        let refined =
            |property: &'static str| facts.get(&(node.attribute("id")?, property))?.as_deref();
        match node.tag_name().name() {
            "creator" => {
                let Some(name) = content(node) else { continue };
                charge_headers(text_left, name.capacity())?;
                let role = node
                    .attributes()
                    .find(|a| a.name() == "role")
                    .map(|a| a.value())
                    .or_else(|| refined("role"));
                match role {
                    Some("art" | "ill" | "pbd") => artists.push(name),
                    _ => writers.push(name),
                }
            }
            "subject" => {
                if let Some(genre) = content(node) {
                    charge_headers(text_left, genre.capacity())?;
                    info.genres.push(genre);
                }
            }
            "meta" => {
                let value = node.attribute("content").map(str::to_owned);
                match node.attribute("name").or(node.attribute("property")) {
                    Some("calibre:series") => info.series = value,
                    Some("calibre:series_index") => info.number = value,
                    Some("belongs-to-collection") => {
                        info.series = info.series.take().or_else(|| content(node));
                        info.number = info
                            .number
                            .take()
                            .or_else(|| refined("group-position").map(str::to_owned));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let line = |names: Vec<String>| (!names.is_empty()).then(|| names.join(", "));
    info.writer = line(writers);
    info.penciller = line(artists);
    if let Some(date) = first("date") {
        let mut parts = date.split(['-', 'T']).map(|p| p.parse::<i32>().ok());
        info.year = parts.next().flatten().filter(|y| (1000..=2100).contains(y));
        if info.year.is_some() {
            info.month = parts.next().flatten().filter(|m| (1..=12).contains(m));
            info.day = parts.next().flatten().filter(|d| (1..=31).contains(d));
        }
    }
    Ok(info)
}
