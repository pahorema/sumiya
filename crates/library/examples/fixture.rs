//! Write a made-up profile to a folder, to try the application or a query on it.
//!
//! `cargo run -p sumiya-library --example fixture --features fixture -- FOLDER [large]`
use std::path::PathBuf;
use sumiya_core::{Paths, Timestamp, bail};
use sumiya_database::Database;
use sumiya_library::fixture::{Size, fill};

fn main() -> sumiya_core::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let Some(folder) = args.next().map(PathBuf::from) else {
        bail!(Invalid, "which folder?");
    };
    let size = if args.next().is_some_and(|a| a == "large") {
        Size::LARGE
    } else {
        Size::SMALL
    };
    let path = Paths::single(folder).database();
    if path.exists() {
        bail!(Conflict, "{} already exists", path.display());
    }
    fill(&Database::open(&path)?, size, 7, Timestamp::now())
}
