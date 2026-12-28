//! Which provider and which tile size make a page ready soonest.
use crate::{
    Engine,
    models::{Arch, Model, official_models},
    profiles::GpuProfile,
    tiles::{Axis, Margins},
    upscale::TileNetwork,
};
use sumiya_core::{Priority, Provider};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tiling {
    pub provider: Provider,
    pub side: u32,
}

/// Tiles needed for a page of this size.
pub(crate) fn tiles(size: (u32, u32), side: u32, margins: Margins) -> usize {
    let count = |length: u32| Axis::origins(length as usize, side as usize, margins).len();
    count(size.0) * count(size.1)
}

/// How long one tile takes here, in milliseconds: measured if possible, else derived
/// from the measurements closest to it, else from the card in docs/BENCHMARKS.md.
pub(crate) fn tile_ms(
    measured: &[GpuProfile],
    model: &Model,
    provider: Provider,
    side: u32,
) -> f64 {
    let reference = model.reference_ms(provider, side);
    let rows = || measured.iter().filter(|p| p.tile_ms > 0.);
    // The same network with another tile size says most.
    let closest = rows()
        .filter(|p| p.provider == provider && p.model == model.name)
        .min_by_key(|p| p.tile.abs_diff(side));
    if let Some(row) = closest {
        return row.tile_ms * reference / model.reference_ms(provider, row.tile);
    }
    // Then how this card compares with the reference: on the same provider, or at all.
    let compare = |same: bool| {
        let ratios: Vec<f64> = rows()
            .filter(|p| !same || p.provider == provider)
            .filter_map(|p| {
                let known = official_models().iter().find(|m| m.name == p.model)?;
                Some(p.tile_ms / known.reference_ms(p.provider, p.tile))
            })
            .collect();
        (!ratios.is_empty()).then(|| ratios.iter().sum::<f64>() / ratios.len() as f64)
    };
    reference * compare(true).or_else(|| compare(false)).unwrap_or(1.)
}

/// Time the card spends waiting: while the first tile is prepared, while the last one is
/// put into the page, and a moment between tiles. Everything else overlaps.
fn idle_ms(model: &Model, side: u32, count: usize) -> f64 {
    let area = f64::from(side).powi(2);
    area * (2. + 1.5 * f64::from(model.factor).powi(2)) / 1e6 + count as f64 * 0.1
}

/// How long it takes until a session is ready, in milliseconds.
pub(crate) fn open_ms(
    engine: &Engine,
    measured: &[GpuProfile],
    network: &TileNetwork,
    provider: Provider,
    side: u32,
) -> f64 {
    let spec = network.spec(provider, side);
    if engine.is_resident(&spec) {
        return 0.;
    }
    let known = measured
        .iter()
        .filter(|p| p.open_ms > 0. && p.provider == provider && p.model == network.model.name)
        .min_by_key(|p| p.tile.abs_diff(side))
        .map(|p| p.open_ms);
    let open = known.unwrap_or_else(|| network.model.reference_open_ms(provider));
    if engine.loader().is_compiled(&spec) {
        open
    } else {
        open + network.model.reference_compile_ms()
    }
}

/// WebGPU guarantees a 128 MiB binding. A 4× convolution with 64 channels
/// reaches it at 256 pixels in half precision and 181 in full precision.
pub(crate) fn phone_sizes(model: &Model, halves: bool) -> &'static [u32] {
    match (model.arch, model.factor, halves) {
        (_, 4, false) => &[160],
        (Arch::FdatXl, _, _) | (_, _, false) => &[160, 192],
        _ => &[160, 192, 256],
    }
}

fn sizes(model: &Model, wanted: u32, phone: Option<bool>) -> Vec<u32> {
    if let Some(only) = model.tile {
        return vec![only];
    }
    let (automatic, largest) = if let Some(halves) = phone {
        let choices = phone_sizes(model, halves);
        (choices, choices[choices.len() - 1])
    } else {
        (model.tiles(), 1024)
    };
    if wanted == 0 {
        automatic.to_vec()
    } else {
        vec![wanted.clamp(160, largest).next_multiple_of(16)]
    }
}

/// The fastest way to do a page of this size. `refused` lists what already failed for
/// it: a provider with the smallest tile it could not hold, or with zero for good.
pub(crate) fn choose(
    engine: &Engine,
    network: &TileNetwork,
    size: (u32, u32),
    providers: &[Provider],
    wanted: u32,
    priority: Priority,
    refused: &[(Provider, u32)],
) -> Option<(Tiling, f64)> {
    let model = &network.model;
    let measured = engine.profiles().all();
    let margins = model.margins();
    let phone = cfg!(target_os = "android").then(|| engine.loader().gpu.halves());
    let sizes = sizes(model, wanted, phone);
    let smallest = sizes.iter().copied().min();
    let run = |provider: Provider, side: u32| {
        let count = tiles(size, side, margins);
        count as f64 * tile_ms(&measured, model, provider, side) + idle_ms(model, side, count)
    };
    // The provider is the one that is fastest in the long run, however long it takes to
    // open: changing it for a page or two would mean closing the sessions of the other.
    let (provider, usable) = providers
        .iter()
        .filter_map(|&provider| {
            let usable: Vec<u32> = sizes
                .iter()
                .copied()
                .filter(|s| !refused.iter().any(|(p, r)| *p == provider && r <= s))
                .filter(|s| {
                    !measured.iter().any(|m| {
                        m.provider == provider
                            && m.tile == *s
                            && m.model == model.name
                            && m.error.is_some()
                    })
                })
                // The smallest size is always worth a try: the figures are estimates.
                .filter(|s| {
                    Some(*s) == smallest
                        || engine.fits(&network.spec(provider, *s), model.reference_vram(*s))
                })
                .collect();
            let best = usable
                .iter()
                .map(|s| run(provider, *s))
                .min_by(f64::total_cmp)?;
            Some((provider, usable, best))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(provider, usable, _)| (provider, usable))?;
    // Someone waiting for this page pays for opening a session in full. Work ahead of
    // the reader invests in what suits the pages to come: a chapter has dozens of the
    // same size, and a graph is compiled once for all of them.
    let patience = if priority <= Priority::Visible {
        1.
    } else {
        0.03
    };
    usable
        .into_iter()
        .map(|side| {
            let (run, open) = (
                run(provider, side),
                open_ms(engine, &measured, network, provider, side),
            );
            (Tiling { provider, side }, run + open * patience, run + open)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(tiling, _, total)| (tiling, total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::Timestamp;

    fn row(provider: Provider, model: &str, tile: u32, tile_ms: f64) -> GpuProfile {
        GpuProfile {
            device: String::new(),
            provider,
            model: model.into(),
            tile,
            open_ms: 0.,
            tile_ms,
            error: None,
            measured: Timestamp(0),
        }
    }

    #[test]
    fn phone_tiles_fit_a_webgpu_binding_even_with_a_desktop_override() {
        let model = official_models()
            .iter()
            .find(|m| m.arch == Arch::Esrgan && m.factor == 4)
            .unwrap();
        for halves in [true, false] {
            for wanted in [0, 192, 256, 1024] {
                let sizes = sizes(model, wanted, Some(halves));
                assert!(!sizes.is_empty());
                for side in sizes {
                    assert!(side > 2 * model.margins().border as u32 && side.is_multiple_of(16));
                    assert!((side * 4).pow(2) * 64 * if halves { 2 } else { 4 } <= 128 << 20);
                }
            }
        }
        assert_eq!(sizes(model, 512, None), [512]);
        assert!(sizes(model, 0, Some(true)).len() > 1);
    }
    #[test]
    fn estimates_learn_from_measurements() {
        let all = official_models();
        let span = all.iter().find(|m| m.name.contains("detail_SPAN")).unwrap();
        let other = all
            .iter()
            .find(|m| m.name.contains("detail_FDAT_M_unsh"))
            .unwrap();
        let reference = span.reference_ms(Provider::Rtx, 512);
        assert!((tile_ms(&[], span, Provider::Rtx, 512) - reference).abs() < 1e-9);
        // A card three times slower than the reference.
        let rows = [row(Provider::Rtx, &span.name, 512, reference * 3.)];
        let near = tile_ms(&rows, span, Provider::Rtx, 1024);
        assert!((near / span.reference_ms(Provider::Rtx, 1024) - 3.).abs() < 1e-6);
        let far = tile_ms(&rows, other, Provider::Directml, 256);
        assert!((far / other.reference_ms(Provider::Directml, 256) - 3.).abs() < 1e-6);
    }
    #[test]
    fn rounding_the_last_origin_does_not_add_a_row_and_column() {
        // Three 256-pixel tiles cover 480 pixels with 48-pixel margins. Rounding
        // the last start up but the middle one down used to require four.
        let margins = Margins {
            border: 48,
            edge: 48,
        };
        assert_eq!(tiles((479, 479), 256, margins), 9);
        assert_eq!(tiles((481, 481), 256, margins), 16);
        let axis = Axis::new(479, 256, margins);
        assert_eq!(axis.starts, [-48, 112, 272]);
    }

    #[test]
    fn fewer_tiles_than_version_0_2() {
        // 0.2 overlapped tiles by 128 pixels: nine for this page.
        let margins = official_models()[0].margins();
        assert_eq!(tiles((800, 800), 512, margins), 4);
        assert_eq!(tiles((400, 300), 512, margins), 1);
    }
}
