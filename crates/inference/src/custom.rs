//! Networks the reader adds. A file is accepted only after it enlarged a test picture
//! on the graphics card.
use crate::{
    Upscaler,
    models::{Arch, Model, Use},
    onnx,
    tiles::{Plan, pack},
    upscale::TileNetwork,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};
use sumiya_core::{ContentHash, Context, Ctl, Error, ErrorKind, Picture, Provider, Result, ensure};

/// Larger files are not networks for single pages.
const MAX_FILE: u64 = 1 << 30;
/// Tile sizes to try, for networks that accept only some.
const TRIALS: [u32; 3] = [256, 192, 128];

/// What was found out about a file when it was added.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CustomModel {
    pub name: String,
    pub sha: ContentHash,
    pub factor: u8,
    /// 1 or 3.
    pub channels: u8,
    pub half_precision: bool,
    /// Set when it accepts tiles of one size only.
    pub tile: Option<u32>,
    pub bytes: u64,
    /// The provider that passed the test.
    pub provider: Provider,
}
impl CustomModel {
    fn model(&self) -> Model {
        Model {
            name: self.name.clone(),
            sha: self.sha,
            factor: self.factor,
            arch: Arch::Custom,
            purpose: Use::Any,
            tile: self.tile,
            official: false,
        }
    }
}

/// The folder with the reader's networks. Each has a small file with its facts beside it.
pub struct CustomModels {
    folder: Option<PathBuf>,
}
impl CustomModels {
    pub(crate) fn new(folder: Option<PathBuf>) -> Self {
        Self { folder }
    }
    /// Blocks on the disk.
    pub fn list(&self) -> Result<Vec<CustomModel>> {
        let Some(folder) = &self.folder else {
            return Ok(Vec::new());
        };
        let mut found = Vec::new();
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let facts = fs::read(&path)
                .map_err(Error::from)
                .and_then(|raw| Ok(serde_json::from_slice::<CustomModel>(&raw)?));
            match facts {
                Ok(facts) if self.file(&facts.name).is_some_and(|f| f.is_file()) => {
                    found.push(facts);
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(path = %path.display(), "{e:#}"),
            }
        }
        found.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(found)
    }
    pub(crate) fn by_name(&self) -> Result<HashMap<String, Model>> {
        Ok(self
            .list()?
            .into_iter()
            .map(|m| (m.name.clone(), m.model()))
            .collect())
    }
    pub(crate) fn file(&self, name: &str) -> Option<PathBuf> {
        // Names come from settings, which synchronisation can bring from elsewhere.
        plain(name).then(|| Some(self.folder.as_ref()?.join(name)))?
    }
    /// Blocks on the disk.
    pub fn remove(&self, name: &str) -> Result<()> {
        let file = self
            .file(name)
            .or_kind(ErrorKind::Invalid, "not a network of the reader")?;
        for path in [facts_of(&file), file] {
            match fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }
}
fn plain(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':'])
        && name.to_ascii_lowercase().ends_with(".onnx")
}
fn facts_of(file: &Path) -> PathBuf {
    file.with_extension("json")
}

impl Upscaler {
    /// Copy a network into the profile after trying it. The error says what is wrong
    /// with it.
    pub async fn add_model(&self, source: &Path, ctl: &Ctl) -> Result<CustomModel> {
        let name = source
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| plain(n))
            .or_kind(ErrorKind::Invalid, "the file is not called *.onnx")?
            .to_owned();
        let target = self
            .custom()
            .file(&name)
            .or_kind(ErrorKind::Internal, "no folder for networks")?;
        let (exec, path) = (self.engine().exec().clone(), source.to_owned());
        let raw = exec
            .disk(ctl, move || {
                ensure!(
                    path.metadata()?.len() <= MAX_FILE,
                    Unsupported,
                    "the file is too large"
                );
                Ok(fs::read(path)?)
            })
            .await?;
        let mut model = Model {
            name: name.clone(),
            sha: ContentHash::of(&raw),
            factor: 1,
            arch: Arch::Custom,
            purpose: Use::Any,
            tile: fixed_side(&raw)?,
            official: false,
        };
        self.engine().prepare(ctl).await?;
        let refuse = |e: Error| e.key("error-model-refused").arg("model", &name);
        let network = TileNetwork::read(model.clone(), source.to_owned(), &raw).map_err(refuse)?;
        let providers = self.engine().candidates(Provider::Auto, &name)?;
        let trials = model.tile.map_or(TRIALS.to_vec(), |t| vec![t]);
        let mut last = None;
        for side in trials {
            for provider in &providers {
                match self.trial(&network, *provider, side, ctl).await {
                    Ok(factor) => {
                        model.factor = factor;
                        if side != TRIALS[0] {
                            model.tile = Some(side);
                        }
                        let facts = CustomModel {
                            name: name.clone(),
                            sha: model.sha,
                            factor,
                            channels: network.input_channels as u8,
                            half_precision: network.input_half,
                            tile: model.tile,
                            bytes: raw.len() as u64,
                            provider: *provider,
                        };
                        let written = facts.clone();
                        exec.disk(ctl, move || {
                            let folder = target
                                .parent()
                                .or_kind(ErrorKind::Internal, "networks folder")?;
                            fs::create_dir_all(folder)?;
                            let folder = folder.canonicalize()?;
                            for (path, bytes) in [
                                (target.clone(), raw),
                                (facts_of(&target), serde_json::to_vec_pretty(&written)?),
                            ] {
                                let mut temp = tempfile::NamedTempFile::new_in(&folder)?;
                                std::io::Write::write_all(&mut temp, &bytes)?;
                                let name = path.file_name().unwrap_or_default();
                                temp.persist(folder.join(name)).map_err(|e| e.error)?;
                            }
                            Ok(())
                        })
                        .await?;
                        return Ok(facts);
                    }
                    Err(e) if e.is_cancelled() => return Err(e),
                    Err(e) => last = Some(e),
                }
            }
        }
        Err(refuse(last.unwrap_or_else(|| {
            Error::new(ErrorKind::Gpu, "nothing could be tried")
        })))
    }

    /// Enlarge a test picture and see what comes out.
    async fn trial(
        &self,
        network: &TileNetwork,
        provider: Provider,
        side: u32,
        ctl: &Ctl,
    ) -> Result<u8> {
        let session = self
            .engine()
            .session(&network.spec(provider, side), ctl)
            .await?;
        let network = network.clone();
        self.engine()
            .turn(ctl, session, move |session| {
                let picture = test_picture(side)?;
                let plan = Plan::new(
                    side - 16,
                    side - 16,
                    side as usize,
                    network.model.margins(),
                    1,
                );
                let mut buffers = network.buffers(side as usize);
                pack(
                    &picture,
                    &plan,
                    0,
                    network.input_channels,
                    false,
                    &mut buffers.input,
                )?;
                let (shape, values) = network.run_free(session, &mut buffers)?;
                let [_, _, height, width] = shape[..] else {
                    sumiya_core::bail!(Unsupported, "the result is not a picture")
                };
                let factor = width / i64::from(side);
                ensure!(
                    width == height && width % i64::from(side) == 0 && (1..=8).contains(&factor),
                    Unsupported,
                    "a tile of {side} became {width}×{height}"
                );
                ensure!(
                    values.iter().all(|v| v.is_finite()),
                    Unsupported,
                    "the result has invalid numbers"
                );
                // The picture is dark on the left and light on the right. So must be
                // the result, on the scale from 0 to 1.
                let (w, h) = (width as usize, height as usize);
                let mean = |columns: std::ops::Range<usize>| {
                    let mut sum = 0.;
                    for y in h / 4..h * 3 / 4 {
                        sum += values[y * w + columns.start..y * w + columns.end]
                            .iter()
                            .sum::<f32>();
                    }
                    sum / (columns.len() * (h * 3 / 4 - h / 4)) as f32
                };
                let (dark, light) = (mean(w / 8..w / 4), mean(w * 3 / 4..w * 7 / 8));
                ensure!(
                    (-0.2..0.45).contains(&dark) && (0.55..1.2).contains(&light),
                    Unsupported,
                    "the result does not look like the picture ({dark:.2}, {light:.2})"
                );
                Ok(factor as u8)
            })
            .await
    }
}

/// The only tile size a file accepts, if its dimensions are written in it.
fn fixed_side(raw: &[u8]) -> Result<Option<u32>> {
    let signature = onnx::signature(raw)?;
    let shape = &signature.inputs[0].shape;
    match shape.get(2..4) {
        Some([onnx::Dimension::Fixed(h), onnx::Dimension::Fixed(w)]) => {
            ensure!(
                h == w && (64..=2048).contains(h),
                Unsupported,
                "it only accepts pictures of {w}×{h}"
            );
            Ok(Some(*h as u32))
        }
        _ => Ok(None),
    }
}
fn test_picture(side: u32) -> Result<Picture> {
    let size = side - 16;
    let mut raw = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let base = if x < size / 2 { 40 } else { 215 };
            let v = base + ((x / 6 + y / 6) % 2 * 12) as u8;
            raw.extend_from_slice(&[v, v, v, 255]);
        }
    }
    Picture::new(size, size, raw, true, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_stay_inside_the_folder() {
        let models = CustomModels::new(Some(PathBuf::from("C:/models/custom")));
        assert!(models.file("mine.onnx").is_some());
        for bad in ["", "../x.onnx", "a/b.onnx", "c:x.onnx", "x.dll", ".onnx"] {
            assert!(models.file(bad).is_none(), "{bad}");
        }
    }
    #[test]
    fn lists_what_is_still_there() {
        let dir = tempfile::tempdir().unwrap();
        let models = CustomModels::new(Some(dir.path().to_owned()));
        let facts = CustomModel {
            name: "a.onnx".into(),
            sha: ContentHash::of(b"a"),
            factor: 4,
            channels: 1,
            half_precision: true,
            tile: None,
            bytes: 1,
            provider: Provider::Rtx,
        };
        fs::write(
            dir.path().join("a.json"),
            serde_json::to_vec(&facts).unwrap(),
        )
        .unwrap();
        fs::write(dir.path().join("broken.json"), "{").unwrap();
        assert!(models.list().unwrap().is_empty());
        fs::write(dir.path().join("a.onnx"), "a").unwrap();
        assert_eq!(models.list().unwrap(), [facts]);
        assert_eq!(models.by_name().unwrap()["a.onnx"].factor, 4);
        models.remove("a.onnx").unwrap();
        assert!(models.list().unwrap().is_empty() && !dir.path().join("a.json").exists());
    }
}
