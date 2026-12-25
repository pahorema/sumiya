//! What it takes to develop and to release Sumiya: `cargo xtask help`.
#![forbid(unsafe_code)]

mod dist;
mod licences;
mod runtime;
mod verify;

use clap::{Parser, Subcommand};
use std::{path::PathBuf, process::ExitCode};
use sumiya_core::{Context, ErrorKind, Result};

#[derive(Parser)]
#[command(
    name = "xtask",
    about = "Development runtime, packages and checks of Sumiya"
)]
struct Cli {
    #[command(subcommand)]
    task: Task,
}
#[derive(Subcommand)]
enum Task {
    /// Fill `runtime/` for development: Java and the extension bridge, plus any part of
    /// the catalogue named here. `all` brings everything but CUDA and cuDNN.
    Setup { parts: Vec<String> },
    /// Compile the Java side again, after a change in `crates/jvm-bridge/java`.
    Shim,
    /// Make the key that signs releases, in `.secrets/`. Keep it out of the repository.
    Key,
    /// Pack Java and the bridge for the component installer, with their signed list.
    Components,
    /// Build the program and make the ZIP archives, the update files and the checksums.
    Dist {
        /// Also the archive that needs no downloads.
        #[arg(long)]
        full: bool,
        /// Text shown to those who are offered this version.
        #[arg(long)]
        notes: Option<PathBuf>,
        /// Use the programs already in `target/release`.
        #[arg(long)]
        no_build: bool,
        /// Build archives for offline signing. Embed only this public key and do not
        /// create an update or access the private key on this machine.
        #[arg(long, conflicts_with_all = ["no_build", "notes"])]
        public_key: Option<String>,
        /// On Linux, build for the other processor: `x86_64-unknown-linux-gnu` or
        /// `aarch64-unknown-linux-gnu`.
        #[arg(long)]
        target: Option<String>,
    },
    /// Extract an archive elsewhere and look at everything that can go wrong with it.
    Verify { archive: PathBuf },
    /// Collect the licences of every crate the program is made of.
    Licences { output: PathBuf },
}

/// The folder of the workspace.
pub fn root() -> Result<PathBuf> {
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    Ok(here
        .ancestors()
        .nth(2)
        .or_kind(ErrorKind::Internal, "root of the workspace")?
        .to_owned())
}
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    let result = match Cli::parse().task {
        Task::Setup { parts } => runtime::setup(parts),
        Task::Shim => runtime::shim(),
        Task::Key => dist::make_key(),
        Task::Components => dist::components(),
        Task::Dist {
            full,
            notes,
            no_build,
            public_key,
            target,
        } => dist::Target::new(target.as_deref()).and_then(|target| {
            dist::dist(
                full,
                notes,
                no_build,
                public_key.as_deref().map(str::parse).transpose()?,
                &target,
            )
        }),
        Task::Verify { archive } => verify::verify(&archive),
        Task::Licences { output } => {
            dist::Target::new(None).and_then(|target| licences::write(&output, &target))
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::FAILURE
        }
    }
}
