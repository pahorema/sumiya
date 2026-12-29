//! What each command does. Everything goes through the same services as the window.
use crate::{Command, bench};
use serde::Serialize;
use serde_json::{Value, json};
use std::time::Duration;
use sumiya_core::{
    ChapterId, Context, Ctl, Error, ErrorKind, Feed, LibraryQuery, MangaId, PackageName, PageId,
    Priority, Profile, Provider, RepoId, Result, SourceId, bail,
};
use sumiya_downloads::{Control, Hold, PageData, Pick, Place, Target};
use sumiya_extensions::{CatalogQuery, Removal};
use sumiya_library::{Mark, UpdateScope, Zone};
use sumiya_platform::{FileLabels, Shell};
use sumiya_services::{App, BackupOptions, Choice, Rule, reading::PageBytes};

pub enum Answer {
    Json(Value),
    Text(String),
}
fn told(value: impl Serialize) -> Result<Answer> {
    Ok(Answer::Json(serde_json::to_value(value)?))
}
fn wrong(what: &str) -> Error {
    Error::new(ErrorKind::Invalid, what.to_owned())
}

pub async fn run(app: &App, command: Command) -> Result<Answer> {
    let ctl = Ctl::new(Priority::Visible);
    match command {
        Command::Library { text, all } => {
            let query = LibraryQuery {
                text,
                include_unsaved: all,
                ..LibraryQuery::default()
            };
            told(app.query(move |l| l.summaries(&query)).await?)
        }
        Command::Find { text } => {
            let found = app.query(move |l| l.search(&text, 30)).await?;
            Ok(Answer::Json(json!({
                "titles": found.titles.iter().map(|h| json!({
                    "id": h.title.id, "title": h.title.title, "score": h.score, "found_as": h.matched,
                })).collect::<Vec<_>>(),
                "chapters": found.chapters.iter().map(|h| json!({
                    "id": h.chapter, "manga": h.manga, "title": h.title, "chapter": h.chapter_title,
                })).collect::<Vec<_>>(),
                "pages": found.pages.iter().map(|h| json!({
                    "chapter": h.chapter, "page": h.page + 1, "title": h.title, "text": h.snippet,
                })).collect::<Vec<_>>(),
            })))
        }
        Command::Details { manga } => {
            let id = MangaId(manga);
            app.refresh_title(id, &ctl).await?;
            told(app.query(move |l| l.get(id)).await?)
        }
        Command::Chapters { manga } => told(app.chapter_list(MangaId(manga)).await?),
        Command::Add { manga } => favorite(app, manga, true).await,
        Command::Unfavorite { manga } => favorite(app, manga, false).await,
        Command::Mark { chapter, change } => {
            let mark = match change.as_str() {
                "read" => Mark::Read,
                "unread" => Mark::Unread,
                "previous" => Mark::Previous,
                "bookmark" => Mark::Bookmark,
                "unbookmark" => Mark::Unbookmark,
                _ => return Err(wrong("read, unread, previous, bookmark or unbookmark")),
            };
            let changed = app
                .query(move |l| l.mark(&[ChapterId(chapter)], mark))
                .await?;
            Ok(Answer::Json(json!({ "changed": changed })))
        }
        Command::Category {
            manga,
            name,
            remove,
        } => {
            app.query(move |l| {
                if !remove && !l.categories()?.iter().any(|c| c.name == name) {
                    l.create_category(&name)?;
                }
                l.set_category(&[MangaId(manga)], &name, !remove)
            })
            .await?;
            Ok(Answer::Json(json!({ "ok": true })))
        }
        Command::History { limit } => {
            let days = app
                .query(move |l| l.history(None, limit as u32, &Zone::local()))
                .await?;
            told(days.into_iter().flat_map(|d| d.entries).collect::<Vec<_>>())
        }
        Command::UpdateLibrary => {
            let report = app.update_library(UpdateScope::Library, &ctl).await?;
            Ok(Answer::Json(json!({
                "checked": report.checked,
                "new": report.new.iter().map(|n| json!({
                    "manga": n.manga, "title": n.title, "chapters": n.chapters,
                })).collect::<Vec<_>>(),
                "failed": report.failed.iter().map(|(t, e)| json!({
                    "manga": t.manga, "title": t.title, "error": e.to_string(),
                })).collect::<Vec<_>>(),
            })))
        }

        Command::Open { path } => {
            let opened = app.open_path(path).await?;
            Ok(Answer::Json(
                json!({ "manga": opened.manga, "chapter": opened.chapter }),
            ))
        }
        Command::Folders { add, scan } => {
            let mut report = None;
            if let Some(path) = add {
                report = Some(app.follow_folder(path).await?);
            } else if scan {
                report = Some(app.scan_folders(&ctl).await?);
            }
            let roots = app.query(|l| l.roots()).await?;
            Ok(Answer::Json(json!({
                "folders": roots.iter().map(|r| json!({
                    "id": r.id, "path": r.path, "books": r.books, "missing": r.missing, "enabled": r.enabled,
                })).collect::<Vec<_>>(),
                "scan": report.map(|s| json!({
                    "added": s.added, "moved": s.moved, "updated": s.updated, "missing": s.missing,
                    "failed": s.failed.iter().map(|(p, e)| json!({ "path": p, "error": e })).collect::<Vec<_>>(),
                })),
            })))
        }

        Command::Sources => told(app.sources().await?),
        Command::Browse {
            source,
            query,
            latest,
            page,
        } => {
            let all = app.sources().await?;
            let source = all
                .into_iter()
                .find(|s| s.id == SourceId(source))
                .or_kind(ErrorKind::NotFound, "no such source")?;
            let feed = match (query.is_empty(), latest) {
                (true, true) => Feed::Latest,
                (true, false) => Feed::Popular,
                _ => Feed::Search {
                    query,
                    filters: Vec::new(),
                },
            };
            let found = app.browse(source, &feed, page, &ctl).await?;
            Ok(Answer::Json(
                json!({ "items": found.titles, "more": found.more }),
            ))
        }
        Command::Options {
            source,
            preferences,
        } => {
            let id = SourceId(source);
            told(if preferences {
                app.source_preferences(id, &ctl).await?
            } else {
                app.gateway().filters(id, &ctl).await?
            })
        }
        Command::Repos => {
            let extensions = app.extensions().clone();
            told(
                app.exec()
                    .disk(&ctl, move || extensions.repositories())
                    .await?,
            )
        }
        Command::Repo { url, trust } => {
            let preview = app.preview_repository(&url, &ctl).await?;
            let trusted = match trust {
                Some(key) if key.eq_ignore_ascii_case(&preview.fingerprint) => {
                    app.add_repository(&preview, &ctl).await?;
                    true
                }
                Some(_) => bail!(Integrity, "the fingerprint is {}", preview.fingerprint),
                None => false,
            };
            let mut value = serde_json::to_value(&preview)?;
            value["trusted"] = trusted.into();
            Ok(Answer::Json(value))
        }
        Command::Catalog {
            text,
            repo,
            updates,
        } => {
            let extensions = app.extensions().clone();
            let query = CatalogQuery {
                text,
                repo: repo.map(RepoId),
                only_updates: updates,
                ..CatalogQuery::default()
            };
            told(
                app.exec()
                    .disk(&ctl, move || extensions.available(&query))
                    .await?,
            )
        }
        Command::Extensions => {
            let extensions = app.extensions().clone();
            told(
                app.exec()
                    .disk(&ctl, move || extensions.installed())
                    .await?,
            )
        }
        Command::Install { repo, package } => {
            let package = PackageName::from(package);
            told(app.install_extension(RepoId(repo), &package).await?)
        }
        Command::UpdateExtensions => {
            let done = app.extensions().update_all(&ctl).await?;
            Ok(Answer::Json(
                done.iter()
                    .map(|(package, result)| match result {
                        Ok(i) => json!({ "package": package, "version": i.version_name }),
                        Err(e) => json!({ "package": package, "error": e.to_string() }),
                    })
                    .collect(),
            ))
        }
        Command::RollBack { package } => told(
            app.extensions()
                .roll_back(&PackageName::from(package), &ctl)
                .await?,
        ),
        Command::Remove {
            package,
            everything,
        } => {
            let how = if everything {
                Removal::Everything
            } else {
                Removal::KeepSettings
            };
            app.extensions()
                .uninstall(&PackageName::from(package), how, &ctl)
                .await?;
            Ok(Answer::Json(json!({ "ok": true })))
        }

        Command::Read { chapter, page } => {
            let page = PageId::new(ChapterId(chapter), page.saturating_sub(1));
            let place = app.downloads().page(page.chapter, page.index, &ctl).await;
            Ok(Answer::Json(match place {
                Ok(PageData::File(file)) => json!({ "file": file }),
                // Local books keep their pages inside: only the size can be told.
                _ => json!({ "bytes": app.bytes(page, &ctl).await?.len() }),
            }))
        }
        Command::Download { chapter, upscale } => {
            let ids: Vec<ChapterId> = chapter.into_iter().map(ChapterId).collect();
            app.downloads().now(ids.clone(), upscale).await?;
            drain(app).await?;
            queue(app).await
        }
        Command::Queue => queue(app).await,
        Command::Enqueue { chapter, upscale } => {
            let ids = chapter.into_iter().map(ChapterId).collect();
            let count = app
                .downloads()
                .enqueue(Pick::Chapters(ids), Place::Bottom, upscale)
                .await?;
            Ok(Answer::Json(json!({ "added": count })))
        }
        Command::Unread { manga, upscale } => {
            let pick = Pick::Unread(MangaId(manga));
            let count = app
                .downloads()
                .enqueue(pick, Place::Bottom, upscale)
                .await?;
            Ok(Answer::Json(json!({ "added": count })))
        }
        Command::Control { action, chapter } => {
            let action = match action.as_str() {
                "pause" => Control::Pause,
                "resume" | "retry" => Control::Resume,
                "cancel" => Control::Cancel,
                "top" => Control::Top,
                "bottom" => Control::Bottom,
                "clear" => Control::ClearDone,
                _ => return Err(wrong("pause, resume, cancel, top, bottom or clear")),
            };
            let target = chapter.map_or(Target::All, |c| Target::Chapters(vec![ChapterId(c)]));
            let count = app.downloads().control(target, action).await?;
            Ok(Answer::Json(json!({ "changed": count })))
        }
        Command::Drain => {
            drain(app).await?;
            queue(app).await
        }
        Command::Cbz {
            chapter,
            path,
            upscale,
        } => {
            let supplier = if upscale {
                app.find_parts().await;
                Some(app.enhanced_pages())
            } else {
                None
            };
            let made = app
                .downloads()
                .export_chapter(ChapterId(chapter), path, supplier.as_ref(), &ctl)
                .await?;
            Ok(Answer::Json(
                json!({ "pages": made.pages, "bytes": made.bytes }),
            ))
        }
        Command::Compress { chapter } => {
            let target = if chapter.is_empty() {
                Target::All
            } else {
                Target::Chapters(chapter.into_iter().map(ChapterId).collect())
            };
            let done = app.compress_saved(target).await?;
            Ok(Answer::Json(json!({
                "chapters": done.chapters,
                "freed": done.freed,
                "failed": done.failed.iter().map(|(chapter, e)| json!({
                    "chapter": chapter, "error": e.to_string(),
                })).collect::<Vec<_>>(),
            })))
        }
        Command::Verify => {
            let check = app.check_saved(Target::All).await?;
            Ok(Answer::Json(json!({
                "checked": check.checked,
                "damaged": check.damaged.iter().map(|d| json!({
                    "chapter": d.chapter, "title": d.title, "name": d.chapter_title,
                })).collect::<Vec<_>>(),
            })))
        }

        Command::Backup { path } => {
            let options = BackupOptions {
                covers: true,
                ..BackupOptions::default()
            };
            told(app.make_backup(path, options).await?)
        }
        Command::Restore { path, replace } => {
            let mihon = path.extension().is_some_and(|e| {
                ["tachibk", "gz", "proto"]
                    .iter()
                    .any(|k| e.eq_ignore_ascii_case(k))
            });
            let choice = Choice {
                rule: if replace {
                    Rule::Replace
                } else {
                    Rule::Combine
                },
                ..Choice::default()
            };
            told(if mihon {
                app.import_mihon(path, choice).await?
            } else {
                app.restore(path, choice).await?
            })
        }
        Command::Export { path } => told(app.export_mihon(path).await?),
        Command::Sync => {
            let report = app.sync_now().await?;
            Ok(Answer::Json(json!({
                "received": report.received, "sent": report.sent, "pending": report.pending,
            })))
        }
        Command::Profiles => {
            let (list, current) = app.profiles().await?;
            Ok(Answer::Json(json!({
                "profiles": list.iter().map(|p| json!({ "id": p.id, "name": p.name })).collect::<Vec<_>>(),
                "current": current.id,
            })))
        }
        Command::Statistics { path } => {
            app.export_statistics(path).await?;
            Ok(Answer::Json(json!({ "ok": true })))
        }

        Command::Upscale {
            input,
            output,
            scale,
            profile,
            ep,
        } => {
            app.find_parts().await;
            let profile = match profile.as_deref() {
                None => None,
                Some("saver") => Some(Profile::Saver),
                Some("speed") => Some(Profile::Speed),
                Some("quality") => Some(Profile::Quality),
                Some("maximum") => Some(Profile::Maximum),
                Some(_) => return Err(wrong("saver, speed, quality or maximum")),
            };
            let provider: Option<Provider> = ep
                .map(|e| e.parse().map_err(|e: String| wrong(&e)))
                .transpose()?;
            let output = output.unwrap_or_else(|| {
                let stem = input.file_stem().unwrap_or_default().to_string_lossy();
                input.with_file_name(format!("{stem}-{scale}x.png"))
            });
            let made = app
                .enlarge_file(input, output.clone(), scale, profile, provider)
                .await?;
            Ok(Answer::Json(json!({
                "file": output, "width": made.width, "height": made.height, "model": made.model,
                "timing": made.timing,
            })))
        }
        Command::Text { input, from, to } => {
            let picture = app.decode_file(input, &ctl).await?;
            app.find_parts().await;
            app.change_settings_here(|s| {
                s.ai.from = from.clone().unwrap_or_default();
                if let Some(to) = &to {
                    s.ai.to.clone_from(to);
                }
            });
            told(app.text().file(&picture, to.is_some(), &ctl).await?)
        }
        Command::Calibrate => {
            app.find_parts().await;
            told(app.calibrate().await?)
        }

        Command::Components { install, remove } => {
            app.find_parts().await;
            for id in install {
                app.install_component(&id).await?;
            }
            for id in remove {
                app.remove_component(&id).await?;
            }
            let components = app.components().clone();
            let list = app
                .exec()
                .disk(&ctl, move || Ok(components.status()))
                .await?;
            Ok(Answer::Json(
                list.iter()
                    .map(|x| {
                        json!({
                            "id": x.id, "name": sumiya_i18n::t(&x.title), "version": x.version,
                            "installed": x.installed, "state": format!("{:?}", x.state),
                            "recommended": x.recommended, "download": x.download, "size": x.size,
                            "licence": x.licence.name,
                        })
                    })
                    .collect(),
            ))
        }
        Command::Explorer { remove } => {
            let shell = shell()?;
            if remove {
                shell.unregister_folders()?;
            } else {
                shell.register_folders(&sumiya_i18n::t("explorer-open-with"))?;
            }
            Ok(Answer::Json(json!({ "registered": !remove })))
        }
        Command::OpenWith { remove } => {
            let shell = shell()?;
            if remove {
                shell.unregister_files()?;
            } else {
                shell.register_files(&FileLabels {
                    kind: sumiya_i18n::t_args("explorer-file-kind", &[("kind", "{}")]),
                    description: sumiya_i18n::t("explorer-description").into_owned(),
                })?;
            }
            Ok(Answer::Json(json!({ "registered": !remove })))
        }
        Command::Doctor => Ok(Answer::Text(app.technical_report().await?)),
        Command::Bench { rounds } => bench::run(app, rounds.clamp(5, 5000))
            .await
            .map(Answer::Json),
    }
}

fn shell() -> Result<Shell> {
    Ok(Shell::new(sumiya_services::program()?))
}
async fn favorite(app: &App, manga: Vec<i64>, on: bool) -> Result<Answer> {
    let ids: Vec<MangaId> = manga.into_iter().map(MangaId).collect();
    let count = ids.len();
    app.query(move |l| l.set_favorite(&ids, on)).await?;
    Ok(Answer::Json(json!({ "changed": count })))
}
async fn queue(app: &App) -> Result<Answer> {
    let progress = app.downloads().progress().await?;
    Ok(Answer::Json(json!({
        "chapters": app.downloads().list().await?,
        "all": progress.all,
        "hold": progress.hold,
    })))
}
/// Return the queue rather than silently waiting through a long retry.
async fn drain(app: &App) -> Result<()> {
    app.find_parts().await;
    app.downloads().force();
    app.downloads().start();
    loop {
        app.pause_for(Duration::from_millis(400)).await;
        let now = app.downloads().progress().await?;
        if now.all.active + now.all.queued == 0 {
            return Ok(());
        }
        if now.all.active == 0 {
            // What `force` does not get past would keep this waiting for ever.
            match now.hold {
                Some(Hold::Offline) => bail!(Offline, "downloads wait for the network"),
                Some(Hold::Space) => {
                    return Err(Error::new(ErrorKind::Storage, "downloads wait for space")
                        .key("error-download-space"));
                }
                _ => {}
            }
            let until = sumiya_core::Timestamp(sumiya_core::Timestamp::now().0 + 60);
            if !app.downloads().work_by(until).await? {
                return Ok(());
            }
        }
    }
}
