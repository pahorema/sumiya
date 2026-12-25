//! Copies of saved chapters as CBZ files, for other readers and other people.
use crate::{Downloads, PageData, Step, Target, check, names, storage};
use futures_util::future::BoxFuture;
use std::{path::PathBuf, sync::Arc};
use sumiya_core::{ChapterId, Context, Ctl, Error, ErrorKind, MangaId, PageId, Result, ensure};
use sumiya_reader::{Bytes, ComicInfo, PageInfo, WrittenBook, write_cbz};
use tokio::sync::mpsc;

/// Gives a page as it should be exported, for instance enhanced. Pages that were not
/// asked to change come from the saved chapter.
pub type PageSupplier =
    Arc<dyn Fn(PageId, Ctl) -> BoxFuture<'static, Result<PageData>> + Send + Sync>;

#[derive(Clone)]
pub struct Export {
    /// Only saved chapters are exported; the report counts the others.
    pub targets: Vec<Target>,
    pub folder: PathBuf,
    /// One file for all chapters of a volume. Chapters without one stay alone.
    pub per_volume: bool,
    pub pages: Option<PageSupplier>,
}
#[derive(Clone, Debug, Default)]
pub struct ExportReport {
    pub files: Vec<PathBuf>,
    /// Chapters left out because they are not saved.
    pub skipped: u32,
    /// The first chapter of each file that could not be written.
    pub failed: Vec<(ChapterId, Error)>,
}

struct Part {
    chapter: ChapterId,
    title: String,
    pages: u32,
}
struct Volume {
    path: PathBuf,
    info: ComicInfo,
    parts: Vec<Part>,
}

/// Pages handed from the asynchronous side to the thread that writes them.
struct Feed {
    pages: mpsc::Receiver<Result<Bytes>>,
    left: usize,
}
impl Iterator for Feed {
    type Item = Result<Bytes>;
    fn next(&mut self) -> Option<Self::Item> {
        self.left = self.left.checked_sub(1)?;
        // A sender that gave up must not look like the end of the book.
        Some(
            self.pages
                .blocking_recv()
                .unwrap_or_else(|| Err(Error::cancelled())),
        )
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl Downloads {
    pub async fn export(&self, job: Export, ctl: &Ctl, step: Option<Step>) -> Result<ExportReport> {
        let (targets, folder, per_volume) = (job.targets, job.folder, job.per_volume);
        let (volumes, skipped) = self
            .disk(ctl, move |i| plan(i, &targets, &folder, per_volume))
            .await?;
        let mut report = ExportReport {
            skipped,
            ..ExportReport::default()
        };
        let total = volumes.len() as u32;
        for (n, volume) in volumes.into_iter().enumerate() {
            ctl.check()?;
            let first = volume.parts[0].chapter;
            match self.write(volume, job.pages.as_ref(), ctl).await {
                Ok(book) => report.files.push(book.path),
                Err(e) if ctl.cancel.is_cancelled() => return Err(e),
                Err(e) => report.failed.push((first, e)),
            }
            if let Some(step) = &step {
                step(n as u32 + 1, total);
            }
        }
        Ok(report)
    }

    /// Export one saved chapter to exactly this file, which must not exist yet.
    pub async fn export_chapter(
        &self,
        chapter: ChapterId,
        path: PathBuf,
        pages: Option<&PageSupplier>,
        ctl: &Ctl,
    ) -> Result<WrittenBook> {
        let volume = self
            .disk(ctl, move |i| {
                let mut volume = one(i, chapter)?;
                volume.path = path;
                Ok(volume)
            })
            .await?;
        self.write(volume, pages, ctl).await
    }

    async fn write(
        &self,
        volume: Volume,
        supplier: Option<&PageSupplier>,
        ctl: &Ctl,
    ) -> Result<WrittenBook> {
        let _guards: Vec<_> = volume.parts.iter().map(|p| self.guard(p.chapter)).collect();
        let (tx, rx) = mpsc::channel(4);
        let feed = Feed {
            pages: rx,
            left: volume.parts.iter().map(|p| p.pages as usize).sum(),
        };
        let (path, info, inner) = (volume.path, volume.info, ctl.clone());
        // Waits for pages, so it must not occupy a thread that brings them.
        let writer = self.0.exec.handle().spawn_blocking(move || {
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            write_cbz(&path, feed, Some(&info), false, &inner)
        });
        let send = async {
            for part in &volume.parts {
                for index in 0..part.pages {
                    let page = match supplier {
                        Some(supply) => supply(PageId::new(part.chapter, index), ctl.clone()).await,
                        None => self.page(part.chapter, index, ctl).await,
                    };
                    let raw = match page {
                        Ok(page) => {
                            self.disk(ctl, move |_| {
                                let raw = page.read()?;
                                check::complete(&raw, index)?;
                                Ok(raw)
                            })
                            .await
                        }
                        Err(e) => Err(e),
                    };
                    let failed = raw.is_err();
                    // The writer has stopped, and says why itself.
                    if tx.send(raw).await.is_err() || failed {
                        return;
                    }
                }
            }
        };
        send.await;
        drop(tx);
        writer
            .await
            .or_kind(ErrorKind::Internal, "writing a book")?
    }
}

fn one(i: &crate::Inner, chapter: ChapterId) -> Result<Volume> {
    let (row, facts) = i.db.read(|db| {
        Ok((
            storage::placed(db, &i.paths, chapter)?,
            storage::facts(db, chapter)?,
        ))
    })?;
    ensure!(row.offline, NotFound, "chapter {chapter} is not saved");
    let pages = row
        .pages
        .filter(|n| *n > 0)
        .or_kind(ErrorKind::Corrupt, "the length of the chapter is unknown")?;
    let prefs = storage::reading_preferences(i, &facts)?;
    Ok(Volume {
        path: PathBuf::new(),
        info: storage::describe(&facts, &prefs, pages),
        parts: vec![Part {
            chapter,
            title: facts.names.chapter.clone(),
            pages,
        }],
    })
}

fn plan(
    i: &crate::Inner,
    targets: &[Target],
    folder: &std::path::Path,
    per_volume: bool,
) -> Result<(Vec<Volume>, u32)> {
    let mut chapters = Vec::new();
    let mut skipped = 0;
    for target in targets {
        let found = i.db.read(|db| storage::saved(db, target))?;
        if let Target::Chapters(asked) = target {
            skipped += (asked.len() - found.len()) as u32;
        }
        for id in found {
            if !chapters.contains(&id) {
                chapters.push(id);
            }
        }
    }
    let pattern = (i.settings)().downloads.name_pattern.clone();
    let mut out: Vec<Volume> = Vec::new();
    let mut joined: Vec<((MangaId, String), usize)> = Vec::new();
    for id in chapters {
        let mut volume = one(i, id)?;
        let facts = i.db.read(|db| storage::facts(db, id))?;
        let number = facts.names.volume.filter(|_| per_volume);
        if let Some(number) = number {
            let key = (facts.manga, names::padded(number, 2));
            if let Some((_, at)) = joined.iter().find(|(k, _)| *k == key) {
                out[*at].parts.append(&mut volume.parts);
                continue;
            }
            volume.info.title = None;
            volume.info.number = None;
            let title = names::clean_component(&facts.names.title);
            let parts = [title.clone(), format!("{title} v{}", key.1)];
            volume.path = join(folder, &parts);
            joined.push((key, out.len()));
        } else {
            volume.path = join(folder, &names::expand(&pattern, &facts.names));
        }
        out.push(volume);
    }
    let mut taken = std::collections::HashSet::new();
    for volume in &mut out {
        if volume.parts.len() > 1 {
            // Where each chapter begins, as bookmarks other readers understand.
            let mut at = 0;
            for part in &volume.parts {
                volume.info.pages.push(PageInfo {
                    image: at,
                    bookmark: part.title.clone(),
                    ..PageInfo::default()
                });
                at += part.pages;
            }
        }
        let base = volume.path.clone();
        for n in 1.. {
            let mut name = base.file_name().unwrap_or_default().to_owned();
            name.push(if n == 1 {
                ".cbz".to_owned()
            } else {
                format!(" ({n}).cbz")
            });
            let path = base.with_file_name(name);
            if !path.exists() && taken.insert(path.to_string_lossy().to_lowercase()) {
                volume.path = path;
                break;
            }
        }
    }
    Ok((out, skipped))
}
fn join(folder: &std::path::Path, parts: &[String]) -> PathBuf {
    names::fit(folder, parts)
        .iter()
        .fold(folder.to_owned(), |p, part| p.join(part))
}
