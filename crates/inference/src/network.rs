//! Running any other network under the same rules: only on the graphics card, one at a
//! time, urgent work first.
use crate::{
    Engine,
    engine::{SessionSpec, gpu_error},
    onnx::{self, Dimension, Element, Port},
    sessions::is_memory,
};
use half::f16;
use ort::{
    session::{Session, SessionInputValue},
    value::TensorRef,
};
use std::{path::Path, sync::Arc};
use sumiya_core::{ContentHash, Ctl, Error, ErrorKind, Provider, Result, bail, ensure};

/// Numbers with a shape. Cloning shares the numbers.
#[derive(Clone, Debug, PartialEq)]
pub struct Tensor {
    pub shape: Vec<i64>,
    pub data: TensorData,
}
#[derive(Clone, Debug, PartialEq)]
pub enum TensorData {
    F32(Arc<[f32]>),
    F16(Arc<[f16]>),
    I64(Arc<[i64]>),
}
impl Tensor {
    pub fn f32(shape: impl Into<Vec<i64>>, data: impl Into<Arc<[f32]>>) -> Self {
        Self {
            shape: shape.into(),
            data: TensorData::F32(data.into()),
        }
    }
    pub fn f16(shape: impl Into<Vec<i64>>, data: impl Into<Arc<[f16]>>) -> Self {
        Self {
            shape: shape.into(),
            data: TensorData::F16(data.into()),
        }
    }
    pub fn i64(shape: impl Into<Vec<i64>>, data: impl Into<Arc<[i64]>>) -> Self {
        Self {
            shape: shape.into(),
            data: TensorData::I64(data.into()),
        }
    }
    pub fn len(&self) -> usize {
        match &self.data {
            TensorData::F32(v) => v.len(),
            TensorData::F16(v) => v.len(),
            TensorData::I64(v) => v.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The numbers as `f32`, converting half precision.
    pub fn to_f32(&self) -> Result<Arc<[f32]>> {
        match &self.data {
            TensorData::F32(v) => Ok(v.clone()),
            TensorData::F16(v) => Ok(v.iter().map(|x| x.to_f32()).collect()),
            TensorData::I64(_) => bail!(Invalid, "whole numbers where fractions were expected"),
        }
    }
    fn check(&self) -> Result<()> {
        let count = self
            .shape
            .iter()
            .try_fold(1i64, |n, d| (*d >= 0).then(|| n.checked_mul(*d))?);
        ensure!(
            count == Some(self.len() as i64),
            Invalid,
            "{} numbers for the shape {:?}",
            self.len(),
            self.shape
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct NetworkOptions {
    /// Values for dimensions the file leaves open, by name. Networks whose dimensions
    /// are all known open faster the second time and run faster.
    pub dimensions: Vec<(String, i64)>,
    pub provider: Provider,
    /// Minimum free bytes when opening, including when a discarded session reopens.
    pub min_free: u64,
}

/// An ONNX file ready to run. The session may be closed when the memory is needed and
/// opens again by itself.
#[derive(Clone)]
pub struct Network {
    engine: Engine,
    spec: SessionSpec,
    inputs: Arc<[Port]>,
    outputs: Arc<[Port]>,
}
impl Network {
    pub async fn open(
        engine: &Engine,
        file: &Path,
        options: &NetworkOptions,
        ctl: &Ctl,
    ) -> Result<Self> {
        engine.check_temperature()?;
        engine.prepare(ctl).await?;
        let path = file.to_owned();
        let (sha, signature) = engine
            .exec()
            .disk(ctl, move || {
                let raw = std::fs::read(&path)?;
                Ok((ContentHash::of(&raw), onnx::signature(&raw)?))
            })
            .await?;
        let shapes = signature
            .inputs
            .iter()
            .map(|port| {
                let sides = port
                    .shape
                    .iter()
                    .map(|d| match d {
                        Dimension::Fixed(n) => Some(*n),
                        Dimension::Named(name) => options
                            .dimensions
                            .iter()
                            .find(|(known, _)| known == name)
                            .map(|(_, n)| *n),
                        Dimension::Unknown => None,
                    })
                    .collect::<Option<Vec<i64>>>()?;
                Some((port.name.clone(), sides))
            })
            .collect::<Option<Vec<_>>>();
        let name = file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let mut last: Option<Error> = None;
        for provider in engine.candidates(options.provider, &name)? {
            let spec = SessionSpec {
                file: file.to_owned(),
                sha,
                provider,
                dimensions: options.dimensions.clone(),
                shapes: shapes.clone(),
                min_free: options.min_free,
            };
            let opened = if options.provider == Provider::Auto {
                engine.checked_session(&spec, &name, 0, ctl).await
            } else {
                engine.session(&spec, ctl).await
            };
            match opened {
                Ok(_) => {
                    return Ok(Self {
                        engine: engine.clone(),
                        spec,
                        inputs: signature.inputs.into(),
                        outputs: signature.outputs.into(),
                    });
                }
                Err(e) if e.is_cancelled() || is_memory(&e) => return Err(e),
                Err(e) => {
                    tracing::warn!(model = name, %provider, "{e:#}");
                    last = Some(e);
                }
            }
        }
        Err(last.unwrap_or_else(|| Error::new(ErrorKind::Gpu, "no provider to try")))
    }
    pub fn inputs(&self) -> &[Port] {
        &self.inputs
    }
    pub fn outputs(&self) -> &[Port] {
        &self.outputs
    }
    pub fn provider(&self) -> Provider {
        self.spec.provider
    }

    /// Run once. Outputs come in the order of [`Self::outputs`].
    pub async fn run(&self, inputs: Vec<(String, Tensor)>, ctl: &Ctl) -> Result<Vec<Tensor>> {
        for (name, tensor) in &inputs {
            ensure!(
                self.inputs.iter().any(|p| &p.name == name),
                Invalid,
                "the network has no input {name}"
            );
            tensor.check()?;
        }
        let mut inputs = inputs;
        let mut retried = false;
        loop {
            let session = self.engine.session(&self.spec, ctl).await?;
            let (result, returned) = self
                .engine
                .turn(ctl, session, move |session| {
                    Ok((run(session, &mut inputs), inputs))
                })
                .await?;
            let Err(e) = &result else { return result };
            if e.kind() != ErrorKind::Gpu {
                return result;
            }
            // A driver reset invalidates the session, not the network file.
            self.engine.discard(&self.spec);
            if retried || is_memory(e) {
                return result;
            }
            if crate::sessions::device_lost(e) {
                self.engine.release(ctl).await?;
            }
            retried = true;
            inputs = returned;
        }
    }
}
fn run(session: &mut Session, inputs: &mut [(String, Tensor)]) -> Result<Vec<Tensor>> {
    for (name, tensor) in inputs.iter_mut() {
        let port = session.inputs().iter().find(|port| port.name() == name);
        let wants = port.and_then(|port| port.dtype().tensor_type());
        // The card has no half precision: see `precision`.
        if matches!(tensor.data, TensorData::F16(_))
            && wants.map(Element::from) == Some(Element::F32)
        {
            tensor.data = TensorData::F32(tensor.to_f32()?);
        }
    }
    let mut values: Vec<(&str, SessionInputValue<'_>)> = Vec::with_capacity(inputs.len());
    for (name, tensor) in inputs.iter() {
        let shape = tensor.shape.clone();
        let value: SessionInputValue<'_> = match &tensor.data {
            TensorData::F32(v) => TensorRef::from_array_view((shape, &v[..]))
                .map_err(gpu_error)?
                .into(),
            TensorData::F16(v) => TensorRef::from_array_view((shape, &v[..]))
                .map_err(gpu_error)?
                .into(),
            TensorData::I64(v) => TensorRef::from_array_view((shape, &v[..]))
                .map_err(gpu_error)?
                .into(),
        };
        values.push((name, value));
    }
    let outputs = session.run(values).map_err(gpu_error)?;
    outputs
        .iter()
        .map(|(name, value)| {
            let element = value.dtype().tensor_type().map(Element::from);
            Ok(match element {
                Some(Element::F32) => {
                    let (shape, v) = value.try_extract_tensor::<f32>().map_err(gpu_error)?;
                    Tensor::f32(shape.to_vec(), v)
                }
                Some(Element::F16) => {
                    let (shape, v) = value.try_extract_tensor::<f16>().map_err(gpu_error)?;
                    Tensor::f16(shape.to_vec(), v)
                }
                Some(Element::I64) => {
                    let (shape, v) = value.try_extract_tensor::<i64>().map_err(gpu_error)?;
                    Tensor::i64(shape.to_vec(), v)
                }
                _ => bail!(Unsupported, "output {name} has an unsupported type"),
            })
        })
        .collect()
}
