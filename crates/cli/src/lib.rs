//! Everything that can be done from a terminal. Answers are JSON on the standard output;
//! what goes wrong is told on the standard error, with a code other than zero.
#![forbid(unsafe_code)]

mod bench;
mod commands;

use clap::{CommandFactory, Parser, Subcommand};
use std::{
    ffi::OsString,
    io::{ErrorKind, Write},
    path::PathBuf,
    process::ExitCode,
};
use sumiya_services::App;

#[derive(Parser)]
#[command(
    name = "sumiya",
    version,
    about = "Sumiya from the terminal. Answers are JSON."
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    // ── Library ──
    /// Titles in the library, or those that match a text.
    Library {
        #[arg(default_value = "")]
        text: String,
        /// Also titles that were only opened.
        #[arg(long)]
        all: bool,
    },
    /// Search titles, chapters and the text recognised on the pages.
    Find {
        text: String,
    },
    /// Read a title again from its source.
    Details {
        manga: i64,
    },
    Chapters {
        manga: i64,
    },
    /// Add titles to the library.
    Add {
        manga: Vec<i64>,
    },
    /// Take titles out of the library. What was read of them stays.
    Unfavorite {
        manga: Vec<i64>,
    },
    /// Change chapters: read, unread, previous, bookmark, unbookmark.
    Mark {
        chapter: i64,
        change: String,
    },
    /// Put a title in a category, or take it out.
    Category {
        manga: i64,
        name: String,
        #[arg(long)]
        remove: bool,
    },
    History {
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Look for new chapters.
    UpdateLibrary,

    // ── Books on disk ──
    /// Register a book or a folder of pages and say which chapter it is.
    Open {
        path: PathBuf,
    },
    /// The folders the library follows.
    Folders {
        /// Follow this folder from now on.
        #[arg(long)]
        add: Option<PathBuf>,
        /// Look at all of them again.
        #[arg(long)]
        scan: bool,
    },

    // ── Sources ──
    Sources,
    /// What a source offers, or answers to a search.
    Browse {
        source: i64,
        #[arg(default_value = "")]
        query: String,
        #[arg(long)]
        latest: bool,
        #[arg(long, default_value_t = 1)]
        page: u32,
    },
    /// Filters of a source, or its preferences.
    Options {
        source: i64,
        #[arg(long)]
        preferences: bool,
    },
    Repos,
    /// Look at a repository. With its fingerprint, trust it and add it.
    Repo {
        url: String,
        #[arg(long)]
        trust: Option<String>,
    },
    /// Extensions a repository offers.
    Catalog {
        #[arg(default_value = "")]
        text: String,
        #[arg(long)]
        repo: Option<i64>,
        #[arg(long)]
        updates: bool,
    },
    Extensions,
    Install {
        repo: i64,
        package: String,
    },
    UpdateExtensions,
    /// Go back to the version before the last update.
    RollBack {
        package: String,
    },
    Remove {
        package: String,
        /// Its settings and cookies too.
        #[arg(long)]
        everything: bool,
    },

    // ── Downloads ──
    /// Fetch a page and say where its file is.
    Read {
        chapter: i64,
        /// Counted from one.
        #[arg(default_value_t = 1)]
        page: u32,
    },
    /// Save chapters now. Ends early when the next attempt is more than a minute away.
    Download {
        chapter: Vec<i64>,
        #[arg(long)]
        upscale: bool,
    },
    Queue,
    Enqueue {
        chapter: Vec<i64>,
        #[arg(long)]
        upscale: bool,
    },
    /// Put every unread chapter of a title in the queue.
    Unread {
        manga: i64,
        #[arg(long)]
        upscale: bool,
    },
    /// pause, resume, cancel, top, bottom or clear, for one chapter or for all.
    Control {
        action: String,
        #[arg(long)]
        chapter: Option<i64>,
    },
    /// Work through the queue until it is empty or the next attempt is more than a minute away.
    Drain,
    /// Write a saved chapter as CBZ.
    Cbz {
        chapter: i64,
        path: PathBuf,
        /// With its pages made better on the graphics card.
        #[arg(long)]
        upscale: bool,
    },
    /// Look at every saved page.
    Verify,
    /// Write saved pages again in the format of the settings. All chapters if none is given.
    Compress {
        chapter: Vec<i64>,
    },

    // ── Data ──
    Backup {
        path: PathBuf,
    },
    /// Bring a backup back: of Sumiya or of Mihon.
    Restore {
        path: PathBuf,
        /// What the backup says replaces what is here.
        #[arg(long)]
        replace: bool,
    },
    /// Write the library in the format of Mihon.
    Export {
        path: PathBuf,
    },
    /// Synchronise with the place chosen in the settings.
    Sync,
    Profiles,
    /// All reading statistics as JSON.
    Statistics {
        path: PathBuf,
    },

    // ── Graphics card ──
    /// Enlarge a picture.
    Upscale {
        input: PathBuf,
        /// Where to write the PNG. Next to the input otherwise.
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long, default_value_t = 2)]
        scale: u8,
        /// saver, speed, quality or maximum.
        #[arg(long)]
        profile: Option<String>,
        /// auto, rtx, cuda, directml or webgpu.
        #[arg(long)]
        ep: Option<String>,
    },
    /// The text of a picture, translated if a language is given.
    Text {
        input: PathBuf,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
    },
    /// Measure the graphics card with the installed networks.
    Calibrate,

    // ── This computer ──
    /// Optional parts, or one to install or remove.
    Components {
        #[arg(long)]
        install: Vec<String>,
        #[arg(long)]
        remove: Vec<String>,
    },
    /// Add “Open with Sumiya” to the menu of folders, for this user.
    Explorer {
        #[arg(long)]
        remove: bool,
    },
    /// Offer Sumiya for comic files, for this user.
    OpenWith {
        #[arg(long)]
        remove: bool,
    },
    /// Everything that helps to understand a problem, as plain text.
    Doctor,
    /// Time what the application does most, on the profile in use.
    Bench {
        #[arg(long, default_value_t = 50)]
        rounds: u32,
    },
}

/// Whether the first word asks for a command rather than for a window.
pub fn is_command(word: &str) -> bool {
    matches!(word, "help" | "--help" | "-h" | "--version" | "-V")
        || Cli::command()
            .get_subcommands()
            .any(|c| c.get_name() == word)
}

/// `args` without the name of the program.
pub fn run(args: &[OsString]) -> ExitCode {
    let line = std::iter::once("sumiya".into()).chain(args.iter().cloned());
    let cli = match Cli::try_parse_from(line) {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            return if e.use_stderr() {
                ExitCode::from(2)
            } else {
                ExitCode::SUCCESS
            };
        }
    };
    let result = (|| {
        let app = App::open_quietly(sumiya_services::profile(sumiya_services::locate()?)?)?;
        let answer = app.exec().block_on(commands::run(&app, cli.command));
        app.shutdown();
        answer
    })();
    match result {
        Ok(commands::Answer::Json(value)) => say(format_args!("{value:#}")),
        Ok(commands::Answer::Text(text)) => say(format_args!("{text}")),
        Err(e) => {
            sumiya_i18n::speak_early();
            eprintln!("{}\n{e:#}", sumiya_i18n::error(&e));
            ExitCode::FAILURE
        }
    }
}
/// Whoever reads the answer may have had enough before its end, like `head`.
fn say(answer: std::fmt::Arguments) -> ExitCode {
    let mut out = std::io::stdout().lock();
    match writeln!(out, "{answer}").and_then(|()| out.flush()) {
        Err(e) if e.kind() != ErrorKind::BrokenPipe => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
        _ => ExitCode::SUCCESS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_commands_are_well_formed() {
        Cli::command().debug_assert();
        assert!(is_command("library") && is_command("update-library") && is_command("--help"));
        // Files and flags of the window are not commands.
        assert!(
            !is_command("--snap")
                && !is_command(r"C:\books\one.cbz")
                && !is_command("--new-window")
        );
    }
    #[test]
    fn replace_can_move_reading_back_to_the_page_in_a_mihon_backup() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
        let path = dir.path().join("reading.tachibk");
        let sql = |statement| {
            app.database()
                .write(|tx| {
                    tx.execute_batch(statement)?;
                    Ok(())
                })
                .unwrap();
        };
        sql(
            "INSERT INTO manga(id,package,source,url,title,favorite) VALUES(1,'ext',5,'/a','A',1);
             INSERT INTO chapter(id,manga,url,position,progress) VALUES(1,1,'/1',0,3);",
        );
        app.exec().block_on(app.export_mihon(path.clone())).unwrap();
        sql("UPDATE chapter SET progress=7 WHERE id=1;");
        for (replace, expected) in [(false, 7), (true, 3)] {
            let mut args = vec!["sumiya", "restore", path.to_str().unwrap()];
            if replace {
                args.push("--replace");
            }
            let cli = Cli::try_parse_from(args).unwrap();
            app.exec()
                .block_on(commands::run(&app, cli.command))
                .unwrap();
            let chapter = app.library().chapter(sumiya_core::ChapterId(1)).unwrap();
            assert_eq!(chapter.progress, expected);
        }
        app.shutdown();
    }
    #[test]
    fn commands_of_the_version_before_still_work() {
        for line in [
            &["library"][..],
            &["browse", "7", "pepper", "--latest"],
            &["read", "12"],
            &["download", "12"],
            &["upscale", "a.png", "--scale", "2", "--ep", "auto"],
            &["mark", "3", "read"],
            &["explorer", "--remove"],
            &["open-with"],
            &["unread", "4", "--upscale"],
            &["cbz", "4", "a.cbz"],
        ] {
            let args = std::iter::once("sumiya").chain(line.iter().copied());
            assert!(Cli::try_parse_from(args).is_ok(), "{line:?}");
        }
    }
}
