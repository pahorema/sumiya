//! What it takes to develop and to release Sumiya: `cargo xtask help`.
#![forbid(unsafe_code)]

mod android;
mod dist;
mod licences;
mod runtime;
mod verify;

use clap::{Parser, Subcommand};
use std::{path::PathBuf, process::ExitCode};
use sumiya_core::{ContentHash, Context, ErrorKind, Result};

#[derive(Parser)]
#[command(
    name = "xtask",
    about = "Development runtime, packages and checks of Sumiya"
)]
struct Cli {
    #[command(subcommand)]
    task: Task,
}
#[derive(clap::Args)]
struct Update {
    /// Text shown to those who are offered this version.
    #[arg(long, value_name = "FILE")]
    notes: Option<PathBuf>,
    /// The update.json of the last release, with its .sig beside it. Without it
    /// the update removes no files.
    #[arg(long, value_name = "FILE")]
    previous: Option<PathBuf>,
}
#[derive(Subcommand)]
enum Task {
    /// Fill `runtime/` for development: Java and the extension bridge, plus any part of
    /// the catalogue named here. `all` brings everything but CUDA and cuDNN.
    Setup { parts: Vec<String> },
    /// Compile the Java side again, after a change in `crates/jvm-bridge/java`.
    Shim,
    /// The same for Android: compile that side, convert it with the libraries extensions
    /// expect, and leave it among the resources of the package. Needs `ANDROID_HOME`.
    Bridge,
    /// Make the key that signs releases, in `.secrets/`. Keep it out of the repository.
    Key,
    /// Pack Java and the bridge for the component installer, with their signed list.
    Components {
        /// Published packages.json from components-1, with packages.json.sig beside it.
        #[arg(long, value_name = "FILE")]
        previous: PathBuf,
    },
    /// Build the program and make the archives (ZIP on Windows, tar.gz on Linux), their
    /// part of the update and the checksums.
    Dist {
        /// Also the archive that needs no downloads.
        #[arg(long)]
        full: bool,
        #[command(flatten)]
        update: Update,
        /// Use the programs already in `target/release`.
        #[arg(long)]
        no_build: bool,
        /// Build archives for offline signing. Embed only this public key and do not
        /// create an update or access the private key on this machine.
        #[arg(long, conflicts_with_all = ["no_build", "notes", "previous"])]
        public_key: Option<String>,
        /// On Linux, build for the other processor: `x86_64-unknown-linux-gnu` or
        /// `aarch64-unknown-linux-gnu`.
        #[arg(long)]
        target: Option<String>,
    },
    /// Add a small Windows or Linux archive built with --public-key to the signed update.
    Sign {
        archive: PathBuf,
        /// SHA-256 of the archive as it was built.
        #[arg(long, value_name = "DIGEST")]
        sha256: ContentHash,
        #[command(flatten)]
        update: Update,
    },
    /// Build and sign the package for Android, with its part of the update and the checksums.
    Android {
        #[command(flatten)]
        update: Update,
        /// Build a package for `sign-android`. Embed only this public key, sign it with a
        /// key good for nothing, and read none of ours.
        #[arg(long, conflicts_with_all = ["notes", "previous"])]
        public_key: Option<String>,
    },
    /// Sign a package built with `android --public-key`, and add it to the signed update.
    SignAndroid {
        package: PathBuf,
        /// SHA-256 of the package as it was built.
        #[arg(long, value_name = "DIGEST")]
        sha256: ContentHash,
        #[command(flatten)]
        update: Update,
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
        Task::Bridge => android::bridge(),
        Task::Key => dist::make_key(),
        Task::Components { previous } => dist::components(&previous),
        Task::Dist {
            full,
            update,
            no_build,
            public_key,
            target,
        } => dist::Target::new(target.as_deref()).and_then(|target| {
            dist::dist(
                full,
                update,
                no_build,
                public_key.as_deref().map(str::parse).transpose()?,
                &target,
            )
        }),
        Task::Sign {
            archive,
            sha256,
            update,
        } => verify::sign(&archive, sha256, update),
        Task::Android { update, public_key } => public_key
            .as_deref()
            .map(str::parse)
            .transpose()
            .and_then(|public| android::dist(update, public)),
        Task::SignAndroid {
            package,
            sha256,
            update,
        } => android::sign(&package, sha256, update),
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
