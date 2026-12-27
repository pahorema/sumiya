//! Adds made-up repositories, extensions and sources to a profile, to try the online
//! screens without a network. Start the application with `MANGA_FAKE=usual` on it.
//! `cargo run -p sumiya-services --features fake-sources --example online -- FOLDER CATALOGUE SOURCES`
use sumiya_core::{Paths, Result};
use sumiya_database::Database;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |i: usize, usual: usize| args.get(i).and_then(|a| a.parse().ok()).unwrap_or(usual);
    let root = args.first().expect("a folder");
    let db = Database::open(&Paths::single(root).database())?;
    sumiya_services::online::fake::fill(&db, number(1, 1400), number(2, 24))?;
    println!("made-up sources in {root}");
    Ok(())
}
