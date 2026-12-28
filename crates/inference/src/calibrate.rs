//! Measuring this card: which provider and which tile size to use, how long a page
//! will take, and where the time goes.
use crate::{
    GpuProfile, Updates, Upscaler,
    models::{Arch, Model, Use, official_models},
    plan::{choose, open_ms, tile_ms},
    store::{Layout, Saved, encode},
    upscale::{TileNetwork, Timing, UpscaleRequest, ms},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use sumiya_core::{Ctl, Error, Picture, Provider, Result, Timestamp};

const RUNS: usize = 5;

/// What calibration is doing.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct CalibrationStep {
    pub done: u32,
    pub total: u32,
    pub provider: Provider,
    pub model: String,
    pub tile: u32,
}

/// Times of one page, stage by stage, over several rounds.
#[derive(Clone, Debug, serde::Serialize)]
pub struct BenchReport {
    pub width: u32,
    pub height: u32,
    pub factor: u8,
    pub model: String,
    pub provider: Provider,
    /// Includes opening the session.
    pub first: Timing,
    pub rounds: Vec<Timing>,
    /// Compressing and writing the result, and its size.
    pub save_ms: f64,
    pub saved_bytes: u64,
    /// Reading it back into memory.
    pub load_ms: f64,
}
impl BenchReport {
    /// The value below which `share` of the rounds stay, by nearest rank.
    pub fn percentile(&self, share: f64, value: impl Fn(&Timing) -> f64) -> f64 {
        let mut all: Vec<f64> = self.rounds.iter().map(value).collect();
        all.sort_by(f64::total_cmp);
        let rank = (all.len() as f64 * share).ceil() as usize;
        all.get(rank.max(1) - 1).copied().unwrap_or_default()
    }
}

/// Networks that stand for their kind.
fn representatives() -> impl Iterator<Item = (&'static Model, &'static [u32])> {
    let of = |arch, factor, sizes: &'static [u32]| {
        official_models()
            .iter()
            .find(move |m| {
                m.arch == arch
                    && m.factor == factor
                    && matches!(m.purpose, Use::Gray(1600) | Use::Color { denoise: false })
            })
            .map(|m| (m, sizes))
    };
    [
        of(Arch::Span, 2, &[512]),
        of(Arch::Esrgan, 2, &[512]),
        of(Arch::FdatM, 2, &[384]),
        of(Arch::Esrgan, 4, &[256]),
        of(Arch::Span, 2, &[1024, 256]),
        of(Arch::Esrgan, 2, &[384]),
        of(Arch::FdatM, 4, &[256]),
        of(Arch::FdatXl, 4, &[256]),
    ]
    .into_iter()
    .flatten()
}

/// One provider after the other, each with a deadline in seconds from the start.
fn jobs(providers: &[Provider]) -> Vec<(&'static Model, Provider, u32, u64)> {
    let mut jobs = Vec::new();
    for (i, &provider) in providers.iter().enumerate() {
        let limit = match i {
            0 => 28,
            1 => 42,
            // Share the remaining seconds between all the other providers.
            _ => 42 + (13 * (i - 1)).div_ceil(providers.len() - 2) as u64,
        };
        for (model, sizes) in representatives() {
            jobs.extend(sizes.iter().map(|s| (model, provider, *s, limit)));
        }
    }
    jobs
}

impl Upscaler {
    /// Measure every provider with the installed networks, most useful combinations
    /// first, for less than a minute. Replaces what was known, remembered failures
    /// included.
    pub async fn calibrate(
        &self,
        ctl: &Ctl,
        progress: impl Fn(CalibrationStep),
    ) -> Result<Vec<GpuProfile>> {
        let engine = self.engine();
        engine.prepare(ctl).await?;
        let providers = engine.available()?;
        let device = engine.profiles().device()?;
        let jobs = if cfg!(target_os = "android") {
            let mut phone = Vec::new();
            for (model, _) in representatives() {
                if phone.iter().any(|(m, _, _, _)| m == &model) {
                    continue;
                }
                let sizes = crate::plan::phone_sizes(model, engine.loader().gpu.halves());
                phone.extend(
                    sizes
                        .iter()
                        .rev()
                        .map(|side| (model, Provider::Webgpu, *side, 28)),
                );
            }
            phone
        } else {
            jobs(&providers)
        };
        let start = Instant::now();
        let total = jobs.len() as u32;
        let mut missing: Option<Error> = None;
        // Calibration deliberately retries previous failures. Keep both new timings
        // and new failures private until the last job finishes.
        let mut rows: Vec<GpuProfile> = Vec::new();
        for (done, (model, provider, side, limit)) in jobs.into_iter().enumerate() {
            ctl.check()?;
            progress(CalibrationStep {
                done: done as u32,
                total,
                provider,
                model: model.name.clone(),
                tile: side,
            });
            let limit = Duration::from_secs(limit);
            if start.elapsed() >= limit
                || rows
                    .iter()
                    .any(|r| r.provider == provider && r.model == model.name && r.error.is_some())
            {
                continue;
            }
            let network = match self.network(model, ctl).await {
                Ok(network) => network,
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) => {
                    missing = missing.or(Some(e));
                    continue;
                }
            };
            // One warm-up and the timed tiles, not a whole page with margins.
            let tile = tile_ms(&rows, model, provider, side);
            let expected =
                open_ms(engine, &rows, &network, provider, side) + tile * (RUNS + 1) as f64;
            if start.elapsed() + Duration::from_secs_f64(expected / 1000.) > limit {
                continue;
            }
            match self.measure(&network, provider, side, ctl).await {
                Ok((open_ms, tile_ms)) => {
                    rows.push(GpuProfile {
                        device: device.clone(),
                        provider,
                        model: model.name.clone(),
                        tile: side,
                        open_ms: open_ms.unwrap_or_default(),
                        tile_ms,
                        error: None,
                        measured: Timestamp::now(),
                    });
                }
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) => {
                    tracing::warn!(%provider, model = model.name, side, "{e:#}");
                    if let Some(row) = GpuProfile::failure(&device, provider, &model.name, &e) {
                        rows.push(row);
                    } else {
                        missing = missing.or(Some(e));
                    }
                }
            }
        }
        ctl.check()?;
        if rows.is_empty() {
            if let Some(e) = missing {
                return Err(e);
            }
        } else {
            let (worker, stop) = (engine.clone(), ctl.clone());
            engine
                .exec()
                .disk(ctl, move || worker.profiles().replace(device, rows, &stop))
                .await?;
        }
        Ok(engine.profiles().all())
    }

    /// Open a session and time its tiles.
    async fn measure(
        &self,
        network: &Arc<TileNetwork>,
        provider: Provider,
        side: u32,
        ctl: &Ctl,
    ) -> Result<(Option<f64>, f64)> {
        let engine = self.engine();
        let spec = network.spec(provider, side);
        let ready = engine.is_resident(&spec);
        let compiled = engine.loader().is_compiled(&spec);
        let session = engine.session(&spec, ctl).await?;
        let open = (!ready && compiled).then(|| ms(session.opening));
        let mut buffers = network.buffers(side as usize);
        let mut times = Vec::with_capacity(RUNS);
        for _ in 0..RUNS {
            let network = network.clone();
            let (back, time) = engine
                .turn(ctl, session.clone(), move |session| {
                    let start = Instant::now();
                    network.run(session, &mut buffers)?;
                    Ok((buffers, ms(start.elapsed())))
                })
                .await?;
            buffers = back;
            times.push(time);
        }
        times.sort_by(f64::total_cmp);
        Ok((open, times[RUNS / 2]))
    }

    /// How long this page would take now, including opening a session if none is open.
    pub async fn estimate(&self, request: &UpscaleRequest, ctl: &Ctl) -> Result<Duration> {
        let engine = self.engine();
        engine.prepare(ctl).await?;
        let choice = self.choice(request, ctl).await?;
        let network = self.network(&choice.model, ctl).await?;
        let providers = engine.candidates(request.overrides.provider, &choice.model.name)?;
        let chosen = choose(
            engine,
            &network,
            request.picture.size(),
            &providers,
            request.overrides.tile,
            ctl.priority(),
            &[],
        );
        let time = chosen.map_or(0., |(_, time)| time);
        Ok(Duration::from_secs_f64(time / 1000.))
    }

    /// Enlarge the same page several times and report every stage on its own. Decoding
    /// is not part of it: the request carries pixels.
    pub async fn bench(
        &self,
        request: &UpscaleRequest,
        rounds: u32,
        ctl: &Ctl,
    ) -> Result<BenchReport> {
        let mut result = self.refresh(request, ctl, Updates::None).await?;
        let first = self.timing();
        let mut all = Vec::with_capacity(rounds as usize);
        for _ in 0..rounds {
            // Compressing the round before would compete for the processor.
            self.settle().await;
            result = self.refresh(request, ctl, Updates::None).await?;
            all.push(self.timing());
        }
        self.settle().await;
        let exec = self.engine().exec();
        let layout = Layout {
            width: result.width,
            height: result.height,
            gray: !result.bands().is_empty() && result.bands().iter().all(Picture::is_gray),
            opaque: request.picture.is_opaque(),
        };
        let bands = result.bands().to_vec();
        let (save_ms, saved_bytes, load_ms) = if bands.is_empty() {
            // A very large result is written while it is made.
            (0., 0, 0.)
        } else {
            exec.disk(ctl, move || {
                let folder = tempfile::tempdir()?;
                let path = folder.path().join("page.png");
                let start = Instant::now();
                let raw = encode(layout, &bands)?;
                std::fs::write(&path, &raw)?;
                let saved = ms(start.elapsed());
                let start = Instant::now();
                Saved::open(&path)?.rows(0..layout.height)?;
                Ok((saved, raw.len() as u64, ms(start.elapsed())))
            })
            .await?
        };
        Ok(BenchReport {
            width: result.width,
            height: result.height,
            factor: result.factor,
            model: result.model.clone(),
            provider: result.provider,
            first,
            rounds: all,
            save_ms,
            saved_bytes,
            load_ms,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::PROVIDERS;

    #[test]
    fn every_available_provider_gets_time_to_measure_the_same_tiles() {
        let plan = jobs(&PROVIDERS);
        let tiles = |provider| {
            plan.iter()
                .filter(|(_, p, ..)| *p == provider)
                .map(|(model, _, side, _)| (&model.name, *side))
                .collect::<Vec<_>>()
        };
        let expected = tiles(PROVIDERS[0]);
        assert!(!expected.is_empty());
        let mut previous = 0;
        for provider in PROVIDERS {
            assert_eq!(tiles(provider), expected);
            let deadline = plan.iter().find(|job| job.1 == provider).unwrap().3;
            assert!(deadline > previous && deadline < 60);
            previous = deadline;
        }
    }
}
