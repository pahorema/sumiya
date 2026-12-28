//! Opening the networks that look at pages.
use crate::onnx::best_only;
use std::{
    io::Write,
    path::{Path, PathBuf},
};
use sumiya_core::{ContentHash, Ctl, Provider, Result};
use sumiya_inference::{Engine, Network, NetworkOptions};

/// What runs on any card: the one of Windows, and the one of everybody else.
pub const GENERAL: Provider = if cfg!(windows) {
    Provider::Directml
} else {
    Provider::Webgpu
};

/// Open a network whose open dimensions get these values, in the order the file names
/// them. DirectML comes first: on the card in docs/BENCHMARKS.md it opens these
/// networks in seconds, where TensorRT-RTX compiles for up to a minute, and runs them
/// as fast. On Linux WebGPU stands in its place, for the same reason.
pub async fn open(
    engine: &Engine,
    file: &Path,
    dimensions: &[(&str, i64)],
    ctl: &Ctl,
) -> Result<Network> {
    let mut options = NetworkOptions {
        dimensions: dimensions
            .iter()
            .map(|(name, n)| ((*name).to_owned(), *n))
            .collect(),
        provider: GENERAL,
        min_free: 0,
    };
    if cfg!(target_os = "android") {
        return Network::open(engine, file, &options, ctl).await;
    }
    if engine.available()?.contains(&GENERAL) {
        match Network::open(engine, file, &options, ctl).await {
            Ok(network) => return Ok(network),
            Err(e) if e.is_cancelled() => return Err(e),
            Err(e) => tracing::warn!(file = %file.display(), "{GENERAL}: {e:#}"),
        }
    }
    options.provider = Provider::Auto;
    Network::open(engine, file, &options, ctl).await
}

/// A copy of a recognition network that answers with the best letter only.
pub async fn shortened(engine: &Engine, file: &Path, folder: &Path, ctl: &Ctl) -> Result<PathBuf> {
    let (file, folder) = (file.to_owned(), folder.to_owned());
    engine
        .exec()
        .disk(ctl, move || {
            let raw = std::fs::read(&file)?;
            let short = best_only(&raw)?;
            let name = ContentHash::of_parts([b"best-1".as_slice(), &raw]).to_string();
            let target = folder.join(format!("{}.onnx", &name[..24]));
            if !target
                .metadata()
                .is_ok_and(|m| m.len() == short.len() as u64)
            {
                std::fs::create_dir_all(&folder)?;
                // A refresh can start another reader while the first is still writing.
                let mut part = tempfile::NamedTempFile::new_in(&folder)?;
                part.write_all(&short)?;
                part.persist(&target).map_err(|e| e.error)?;
            }
            Ok(target)
        })
        .await
}
