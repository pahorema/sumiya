//! Tests that need the card, the libraries in `runtime/` and the official networks.
//! They run one provider per process: `SUMIYA_TEST_PROVIDER=rtx|cuda|directml|webgpu`.
use crate::{
    Area, Engine, Network, NetworkOptions, OrtRuntime, Tensor, TileUpdate, Updates, UpscaleRequest,
    Upscaler,
    models::{Arch, Model, official_models},
    tiles::{Canvas, Margins, Plan, pack},
    upscale::TileNetwork,
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};
use sumiya_cache::DiskCache;
use sumiya_core::{
    ContentHash, Ctl, ErrorKind, Noise, Paths, Picture, Priority, Profile, Provider, Result, ensure,
};
use sumiya_database::Database;
use sumiya_diagnostics::Metric;
use sumiya_exec::{Exec, ExecConfig};

fn project() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}
pub(crate) fn provider() -> Provider {
    let usual = if cfg!(windows) {
        Provider::Rtx
    } else {
        Provider::Webgpu
    };
    std::env::var("SUMIYA_TEST_PROVIDER").map_or(usual, |v| v.parse().unwrap())
}
fn libraries() -> OrtRuntime {
    let mut all = OrtRuntime::in_folder(&project().join("runtime"));
    // `SUMIYA_TEST_BUILD=nvidia` tests the build without DirectML.
    if std::env::var("SUMIYA_TEST_BUILD").is_ok_and(|v| v == "nvidia") {
        all.directml = None;
    }
    all
}
impl Drop for Bench {
    fn drop(&mut self) {
        self.exec.shutdown(Duration::from_secs(20));
    }
}
pub(crate) struct Bench {
    pub exec: Exec,
    pub upscaler: Upscaler,
    _folder: tempfile::TempDir,
}
pub(crate) fn setup() -> Bench {
    let folder = tempfile::tempdir().unwrap();
    // Compiled graphs are shared between runs, or every test would compile them again.
    let paths = Paths::single(folder.path());
    let engines = Paths::single(project().join("target/tmp/inference-tests"));
    let exec = Exec::new(ExecConfig::default()).unwrap();
    let db = Database::open(&paths.database()).unwrap();
    let engine = Engine::new(exec.clone(), db.clone(), &engines, libraries()).unwrap();
    let results = DiskCache::new(db, "upscaled", paths.upscaled(), "png", 1 << 30);
    let models = std::env::var_os("SUMIYA_TEST_MODELS")
        .map_or_else(|| project().join("runtime/model"), PathBuf::from);
    Bench {
        upscaler: Upscaler::new(engine, results, vec![models]),
        exec,
        _folder: folder,
    }
}
/// Hard outlines, a fine screentone, gradients and colour, none of it aligned to tiles.
pub(crate) fn drawing(w: u32, h: u32, gray: bool) -> Picture {
    let mut raw = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32, y as f32);
            let wave = ((fx * 0.043).sin() + (fy * 0.031).cos()) * 60. + 150.;
            let dots = if (x + y / 3) % 7 < 3 && (y + x / 5) % 6 < 3 {
                -45.
            } else {
                0.
            };
            let circle = ((fx - 130.).hypot(fy - 170.) % 61.) < 3.;
            let line = (x * 3 + y * 7) % 211 < 9;
            let v = if circle || line { 12. } else { wave + dots };
            let p = if gray {
                [v, v, v]
            } else {
                [v, v * 0.7 + fx % 97. * 0.6, 255. - v * 0.6]
            };
            raw.extend(p.map(|c| c.clamp(0., 255.) as u8));
            raw.push(255);
        }
    }
    Picture::inspect(w, h, raw).unwrap()
}
fn request(picture: Picture, factor: u8, profile: Profile) -> UpscaleRequest {
    UpscaleRequest {
        content: ContentHash::of(picture.pixels()),
        picture,
        factor,
        profile,
        noise: Noise::Off,
        overrides: crate::Overrides {
            provider: provider(),
            ..Default::default()
        },
        focus: None,
    }
}
impl Bench {
    pub(crate) fn network(&self, model: &Model) -> Arc<TileNetwork> {
        self.exec
            .block_on(self.upscaler.network(model, &Ctl::new(Priority::Visible)))
            .unwrap()
    }
    /// Without the scheduler: every tile in order, straight into a canvas.
    fn tiled(
        &self,
        network: &Arc<TileNetwork>,
        picture: &Picture,
        side: u32,
        margins: Margins,
        gray: bool,
    ) -> Result<Picture> {
        let ctl = Ctl::new(Priority::Visible);
        let factor = usize::from(network.model.factor);
        let plan = Plan::new(
            picture.width(),
            picture.height(),
            side as usize,
            margins,
            factor,
        );
        let mut canvas = Canvas::new(
            picture.clone(),
            plan.clone(),
            gray,
            false,
            usize::MAX / 2,
            network.model.arch,
        );
        let engine = self.upscaler.engine();
        self.exec.block_on(async {
            engine.prepare(&ctl).await?;
            let session = engine
                .session(&network.spec(provider(), side), &ctl)
                .await?;
            let mut last = None;
            let mut buffers = network.buffers_for(side as usize, session.io_half);
            // Backwards, so that borders are met from the unusual side too.
            for tile in (0..plan.count()).rev() {
                pack(
                    picture,
                    &plan,
                    tile,
                    network.input_channels,
                    gray,
                    &mut buffers.input,
                )?;
                let net = network.clone();
                buffers = engine
                    .turn(&ctl, session.clone(), move |s| {
                        net.run(s, &mut buffers)?;
                        Ok(buffers)
                    })
                    .await?;
                let done = canvas.merge(tile, &buffers.output, network.output_channels)?;
                last = done.into_iter().next().or(last);
            }
            Ok(last.unwrap().1)
        })
    }
}
/// Largest difference, and the share of values that differ by more than four levels.
fn compare(a: &Picture, b: &Picture, frame: u32) -> (u8, f64) {
    let (mut worst, mut far, mut count) = (0, 0u64, 0u64);
    for y in frame..a.height() - frame {
        for x in frame..a.width() - frame {
            for (p, q) in a.pixel(x, y).into_iter().zip(b.pixel(x, y)) {
                let d = p.abs_diff(q);
                worst = worst.max(d);
                far += u64::from(d > 4);
                count += 1;
            }
        }
    }
    (worst, far as f64 / count as f64)
}
fn correlation(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len() as f64;
    let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
    let (mut ab, mut aa, mut bb) = (0., 0., 0.);
    for (x, y) in a.iter().zip(b) {
        ab += (x - ma) * (y - mb);
        aa += (x - ma).powi(2);
        bb += (y - mb).powi(2);
    }
    ab / (aa * bb).sqrt()
}
pub(crate) fn model(part: &str) -> &'static Model {
    official_models()
        .iter()
        .find(|m| m.name.contains(part))
        .unwrap()
}

/// A real page when `SUMIYA_TEST_PAGE` names one, the drawing above otherwise.
fn sample(size: u32, gray: bool) -> Picture {
    let Ok(path) = std::env::var("SUMIYA_TEST_PAGE") else {
        return drawing(size, size, gray);
    };
    let page = image::open(path).unwrap();
    let page = if gray {
        image::DynamicImage::ImageLuma8(page.into_luma8()).into_rgba8()
    } else {
        page.into_rgba8()
    };
    let (x, y) = ((page.width() - size) / 2, (page.height() - size) / 3);
    let part = image::imageops::crop_imm(&page, x, y, size, size).to_image();
    Picture::inspect(size, size, part.into_raw()).unwrap()
}

/// Prints how much tiles differ from the whole picture for several margins. Not a
/// check: it is how `Model::margins` was chosen. The picture is as large as four tiles
/// allow, so that they overlap by exactly the border under test.
#[test]
#[ignore = "a measurement; needs a GPU, the runtime and the official networks"]
fn margins() {
    const SIDE: usize = 256;
    let bench = setup();
    let parts = [
        "2x_IllustrationJaNai_V3detail_SPAN",
        "2x_MangaJaNai_1600p",
        "2x_IllustrationJaNai_V3detail_FDAT",
        "4x_MangaJaNai_1600p",
        "4x_IllustrationJaNai_V3detail_FDAT_M",
    ];
    let only = std::env::var("SUMIYA_TEST_MODEL").unwrap_or_default();
    for part in parts.into_iter().filter(|p| p.contains(&only)) {
        let network = bench.network(model(part));
        let gray = network.model.arch == Arch::Esrgan;
        for (border, edge) in [
            (16, 16),
            (24, 16),
            (32, 16),
            (48, 16),
            (64, 16),
            (32, 32),
            (32, 48),
        ] {
            let size = (2 * SIDE - 2 * border - 2 * edge) as u32;
            let picture = sample(size, gray);
            let margins = Margins { border, edge };
            assert_eq!(crate::plan::tiles((size, size), SIDE as u32, margins), 4);
            let whole = bench.tiled(&network, &picture, 640, margins, gray).unwrap();
            let tiled = bench
                .tiled(&network, &picture, SIDE as u32, margins, gray)
                .unwrap();
            let frame = 48 * u32::from(network.model.factor);
            let (all, inside) = (compare(&whole, &tiled, 0), compare(&whole, &tiled, frame));
            println!(
                "MARGIN,{},{part},{border},{edge},all max {} far {:.4}%,inside max {} far {:.4}%",
                provider(),
                all.0,
                all.1 * 100.,
                inside.0,
                inside.1 * 100.
            );
        }
    }
}

#[test]
#[ignore = "needs a GPU, the runtime and the official networks"]
fn every_official_network_runs() {
    let bench = setup();
    let ctl = Ctl::new(Priority::Visible);
    let engine = bench.upscaler.engine().clone();
    bench.exec.block_on(engine.prepare(&ctl)).unwrap();
    let mut failed = Vec::new();
    for model in official_models() {
        let network = bench.network(model);
        let gray = model.arch == Arch::Esrgan;
        let picture = drawing(144, 144, gray);
        let start = Instant::now();
        let attempt = bench
            .tiled(&network, &picture, 160, model.margins(), gray)
            .and_then(|out| {
                let factor = u32::from(model.factor);
                ensure!(out.size() == (144 * factor, 144 * factor), Gpu, "size");
                // Shrunk again, the result must show the same things in the same places. The
                // gray networks turn smooth tones into dots and lighten them, so the levels
                // themselves say nothing; how they rise and fall together does.
                let block = |p: &Picture, k: u32| -> Vec<f64> {
                    (0..36 * 36)
                        .map(|i| {
                            let (x, y, side) = (i % 36 * 4 * k, i / 36 * 4 * k, 4 * k);
                            let sum: u32 = (0..side * side)
                                .map(|j| u32::from(p.pixel(x + j % side, y + j / side)[1]))
                                .sum();
                            f64::from(sum) / f64::from(side * side)
                        })
                        .collect()
                };
                let likeness = correlation(&block(&picture, 1), &block(&out, factor));
                ensure!(likeness > 0.95, Gpu, "likeness of only {likeness:.3}");
                Ok(likeness)
            });
        match attempt {
            Ok(likeness) => println!(
                "MODEL,{},{},{:.0} ms,likeness {likeness:.4}",
                provider(),
                model.name,
                start.elapsed().as_secs_f64() * 1000.
            ),
            Err(e) => failed.push(format!("{}: {e:#}", model.name)),
        }
        bench.exec.block_on(engine.release(&ctl)).unwrap();
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
#[ignore = "needs a GPU, the runtime and the official networks"]
fn flat_greys_stay_flat_with_the_official_manga_networks() {
    let bench = setup();
    for part in ["2x_MangaJaNai_1200p", "4x_MangaJaNai_1600p"] {
        let net = bench.network(model(part));
        let source = Picture::solid(201, 49, [128, 128, 128, 255]).unwrap();
        let enlarged = bench
            .tiled(&net, &source, 192, net.model.margins(), true)
            .unwrap();
        assert!(
            enlarged.quads().iter().all(|p| *p == [128, 128, 128, 255]),
            "{part}"
        );
    }
}

/// What a card without 16-bit arithmetic gets on WebGPU. The picture is the same, except
/// for the last digit of a number.
#[test]
#[ignore = "needs a GPU with Vulkan, the runtime and the official networks"]
fn full_precision_gives_the_same_picture() {
    if provider() != Provider::Webgpu {
        return;
    }
    let pages: Vec<Vec<Picture>> = [true, false]
        .map(|halves| {
            let bench = setup();
            let loader = bench.upscaler.engine().loader();
            loader.halves.store(halves, Relaxed);
            [
                "2x_IllustrationJaNai_V3detail_SPAN",
                "2x_MangaJaNai_1600p",
                "4x_IllustrationJaNai_V3detail_FDAT_M",
            ]
            .map(|part| {
                let network = bench.network(model(part));
                let gray = network.model.arch == Arch::Esrgan;
                let margins = network.model.margins();
                let picture = drawing(200, 200, gray);
                bench.tiled(&network, &picture, 256, margins, gray).unwrap()
            })
            .into()
        })
        .into();
    for (half, full) in pages[0].iter().zip(&pages[1]) {
        let (worst, far) = compare(half, full, 0);
        println!("PRECISION,max {worst},far {:.4}%", far * 100.);
        assert!(far < 0.001, "{worst} {far}");
    }
}

/// Tiles against the whole picture, as version 0.2 checked it. The small colour network
/// must agree within four levels everywhere. The others look further than any overlap:
/// for them the share of visibly different values is limited, away from the border.
#[test]
#[ignore = "needs a GPU, the runtime and the official networks"]
fn tiles_match_the_whole_picture() {
    let bench = setup();
    for (part, worst, share) in [
        ("2x_IllustrationJaNai_V3detail_SPAN", 4, 0.),
        ("2x_MangaJaNai_1600p", 12, 0.0005),
        ("2x_IllustrationJaNai_V3detail_FDAT", 24, 0.002),
    ] {
        let network = bench.network(model(part));
        let gray = network.model.arch == Arch::Esrgan;
        let margins = network.model.margins();
        let size = (2 * 256 - 2 * margins.border - 2 * margins.edge) as u32;
        let picture = drawing(size, size, gray);
        let whole = bench.tiled(&network, &picture, 640, margins, gray).unwrap();
        let tiled = bench.tiled(&network, &picture, 256, margins, gray).unwrap();
        let frame = if worst == 4 { 0 } else { 96 };
        let (max, far) = compare(&whole, &tiled, frame);
        println!(
            "SEAM,{},{part},max {max}/255,beyond 4 levels {:.4}%",
            provider(),
            far * 100.
        );
        assert!(max <= worst && far <= share, "{part}: {max} {far}");
    }
}

fn collect() -> (
    Arc<Mutex<Vec<TileUpdate>>>,
    impl Fn(TileUpdate) + Send + Sync + 'static,
) {
    let list = Arc::new(Mutex::new(Vec::new()));
    let sink = list.clone();
    (list, move |update| sink.lock().unwrap().push(update))
}
/// Paint updates in the order they came, as a screen would.
fn paint(updates: &[TileUpdate], width: u32, height: u32) -> Vec<u8> {
    let mut screen = vec![0u8; (width * height * 4) as usize];
    for u in updates {
        for y in 0..u.area.height {
            let at = (((u.area.y + y) * width + u.area.x) * 4) as usize;
            screen[at..at + u.area.width as usize * 4].copy_from_slice(u.picture.row(y));
        }
    }
    screen
}

#[test]
#[ignore = "needs a GPU, the runtime and the official networks"]
fn a_hot_device_serves_saved_pages_but_does_not_start_new_work() {
    let bench = setup();
    let up = &bench.upscaler;
    let ctl = Ctl::new(Priority::Visible);
    let known = request(drawing(128, 128, false), 2, Profile::Speed);
    let other = request(drawing(129, 128, false), 2, Profile::Speed);
    bench.exec.block_on(async {
        let first = up.upscale(&known, &ctl, Updates::None).await.unwrap();
        up.settle().await;
        up.engine().release(&ctl).await.unwrap();
        up.engine().set_hot(true);
        let saved = up.upscale(&known, &ctl, Updates::None).await.unwrap();
        assert_eq!(first.picture().unwrap(), saved.picture().unwrap());
        let error = up.upscale(&other, &ctl, Updates::None).await.unwrap_err();
        assert_eq!(
            (error.kind(), error.message_key()),
            (ErrorKind::Busy, "error-gpu-hot")
        );
        assert!(up.engine().stats().sessions.is_empty());
        up.engine().set_hot(false);
        let fresh = up.upscale(&other, &ctl, Updates::None).await.unwrap();
        assert_eq!(fresh.size(), (258, 256));
    });
}

#[test]
#[ignore = "needs a GPU, the runtime and the official networks"]
fn pages_from_request_to_disk() {
    let bench = setup();
    let ctl = Ctl::new(Priority::Visible);
    let up = &bench.upscaler;
    let mut wanted = request(drawing(1000, 1400, false), 2, Profile::Speed);
    wanted.focus = Some(Area::new(100, 1000, 500, 300));
    bench.exec.block_on(async {
        assert!(up.cached(&wanted, &ctl).await.unwrap().is_none());
        let (updates, sink) = collect();
        let result = up
            .upscale(&wanted, &ctl, Updates::Tiles(Box::new(sink)))
            .await
            .unwrap();
        assert_eq!((result.size(), result.provider), ((2000, 2800), provider()));
        let same = up.cached(&wanted, &ctl).await.unwrap().unwrap();
        assert_eq!(same.picture(), result.picture());
        let picture = result.picture().unwrap().clone();
        {
            let updates = updates.lock().unwrap();
            let first = updates[0].area;
            assert!(
                first.bottom() > 2000,
                "the visible part comes first: {first:?}"
            );
            assert_eq!(updates.last().unwrap().done, updates.last().unwrap().tiles);
            assert!(paint(&updates, 2000, 2800) == picture.pixels()[..]);
        }
        up.settle().await;
        let start = Instant::now();
        let stored = up.cached(&wanted, &ctl).await.unwrap().unwrap();
        println!(
            "CACHED,{},{:.1} ms",
            provider(),
            start.elapsed().as_secs_f64() * 1000.
        );
        assert_eq!(stored.picture().unwrap(), &picture);
        // A tall one comes in bands that a texture can hold.
        let tall = request(drawing(700, 10_000, false), 2, Profile::Speed);
        let out = up.upscale(&tall, &ctl, Updates::None).await.unwrap();
        let heights: Vec<u32> = out.bands().iter().map(Picture::height).collect();
        assert_eq!(heights, [4096, 4096, 4096, 4096, 3616]);
        up.settle().await;
        let stored = up.cached(&tall, &ctl).await.unwrap().unwrap();
        assert!(stored.bands() == out.bands() && out.picture().is_none());
        assert_eq!(
            stored.rows(4000, 200).unwrap(),
            out.rows(4000, 200).unwrap()
        );
        // A gray page comes back gray, and a transparent one transparent.
        let gray = request(drawing(700, 1000, true), 2, Profile::Speed);
        let out = up.upscale(&gray, &ctl, Updates::None).await.unwrap();
        assert!(out.model.contains("MangaJaNai_1200p") && out.picture().unwrap().is_gray());
        let clear = Picture::new(
            90,
            60,
            drawing(90, 60, false)
                .quads()
                .iter()
                .enumerate()
                .flat_map(|(i, p)| [p[0], p[1], p[2], if i % 90 < 45 { 255 } else { 0 }])
                .collect::<Vec<u8>>(),
            false,
            false,
        )
        .unwrap();
        let out = up
            .upscale(&request(clear, 2, Profile::Speed), &ctl, Updates::None)
            .await
            .unwrap();
        let out = out.picture().unwrap();
        assert_eq!((out.pixel(10, 10)[3], out.pixel(170, 10)[3]), (255, 0));
    });
    assert!(
        bench.upscaler.engine().stats().sessions.len() >= 2,
        "both stay open"
    );
}

#[test]
#[ignore = "needs a GPU, the runtime and the official networks"]
fn a_visible_page_interrupts_and_cancelling_stops() {
    let bench = setup();
    let up = bench.upscaler.clone();
    let exec = bench.exec.clone();
    // Small tiles, so that the long page takes a while.
    let mut long = request(drawing(1600, 9000, false), 2, Profile::Speed);
    long.overrides.tile = 256;
    let mut short = request(drawing(600, 600, false), 2, Profile::Speed);
    short.overrides.tile = 256;
    bench.exec.block_on(async {
        let ready = Ctl::new(Priority::Visible);
        up.upscale(&request(drawing(64, 64, false), 2, Profile::Speed), &ready, Updates::None)
            .await
            .unwrap();
        let (updates, sink) = collect();
        let behind = Ctl::new(Priority::Prefetch);
        let (page, work, ctl) = (up.clone(), long.clone(), behind.clone());
        let background = exec.spawn(async move {
            let result = page.upscale(&work, &ctl, Updates::Tiles(Box::new(sink))).await;
            (Instant::now(), result)
        });
        while updates.lock().unwrap().len() < 5 {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let before = updates.lock().unwrap().len();
        let start = Instant::now();
        up.upscale(&short, &Ctl::new(Priority::Visible), Updates::None).await.unwrap();
        let urgent = Instant::now();
        let between = updates.lock().unwrap().len() - before;
        let (end, result) = background.await.unwrap();
        println!(
            "PREEMPT,{},visible page {:.1} ms,background tiles meanwhile {between},background total {} tiles",
            provider(),
            (urgent - start).as_secs_f64() * 1000.,
            updates.lock().unwrap().len()
        );
        assert!(urgent < end, "the page on screen finished first");
        // Work ahead may use the card while the urgent page prepares or shows a tile,
        // but not more often than that.
        let tiles = crate::plan::tiles((600, 600), 256, model("detail_SPAN").margins());
        assert!(between <= tiles + 4, "{between}");
        let done = updates.lock().unwrap().clone();
        let out = result.unwrap();
        // It resumed: no tile was made twice.
        let steps: std::collections::HashSet<u32> = done.iter().map(|u| u.done).collect();
        assert_eq!(steps.len(), done[0].tiles as usize);
        assert_eq!(out.size(), (3200, 18_000));

        // Cancelled in the middle: stops within a tile or two, and leaves nothing.
        let stop = Ctl::new(Priority::Visible);
        let (updates, sink) = collect();
        let cancel = stop.cancel.clone();
        let sink = move |u| {
            sink(u);
            cancel.cancel();
        };
        let result = up.refresh(&long, &stop, Updates::Tiles(Box::new(sink))).await;
        assert!(result.unwrap_err().is_cancelled());
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(updates.lock().unwrap().len() <= 4);
        let waiting: usize = up.engine().stats().waiting.iter().sum();
        assert_eq!(waiting, 0);
    });
}

#[test]
#[ignore = "needs a GPU, the runtime and the official networks"]
fn requests_for_the_same_page_share_the_work() {
    let bench = setup();
    let up = &bench.upscaler;
    let mut page = request(drawing(1500, 3000, false), 2, Profile::Speed);
    page.overrides.tile = 256;
    bench.exec.block_on(async {
        let ctl = Ctl::new(Priority::Visible);
        up.upscale(
            &request(drawing(64, 64, false), 2, Profile::Speed),
            &ctl,
            Updates::None,
        )
        .await
        .unwrap();
        let ((one, first), (two, second)) = (collect(), collect());
        let early = Ctl::new(Priority::Prefetch);
        let late = async {
            while one.lock().unwrap().len() < 10 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            up.upscale(&page, &ctl, Updates::Tiles(Box::new(second)))
                .await
        };
        let (a, b) = tokio::join!(
            up.upscale(&page, &early, Updates::Tiles(Box::new(first))),
            late
        );
        let (a, b) = (a.unwrap(), b.unwrap());
        assert!(Arc::ptr_eq(&a, &b));
        let (one, two) = (one.lock().unwrap(), two.lock().unwrap());
        let tiles = one[0].tiles as usize;
        assert_eq!(one.len(), tiles, "made once");
        // The second one saw everything too, however late it came.
        assert_eq!(
            two.len(),
            tiles,
            "no duplicates between replay and live updates"
        );
        assert!(paint(&two, 3000, 6000) == a.picture().unwrap().pixels()[..]);
    });
}

/// A webtoon strip whose result does not fit in memory comfortably.
#[test]
#[ignore = "needs a GPU, the runtime and the official networks; takes a minute"]
fn a_very_long_strip_goes_through_the_disk() {
    let bench = setup();
    let ctl = Ctl::new(Priority::Visible);
    let up = &bench.upscaler;
    let mut strip = request(drawing(1600, 20_000, false), 2, Profile::Speed);
    strip.focus = Some(Area::new(0, 9000, 1600, 900));
    bench.exec.block_on(async {
        let (updates, sink) = collect();
        let updates_len = updates.clone();
        let start = Instant::now();
        let out = up
            .upscale(
                &strip,
                &ctl,
                Updates::Tiles(Box::new(move |mut u| {
                    // Keep the place only; the pixels are 512 MB.
                    u.picture = u.picture.crop(0, 0, 1, 1).unwrap();
                    sink(u);
                })),
            )
            .await
            .unwrap();
        println!(
            "STRIP,{},{:.0} ms for {}x{},{} updates",
            provider(),
            start.elapsed().as_secs_f64() * 1000.,
            out.width,
            out.height,
            updates_len.lock().unwrap().len()
        );
        assert!(out.bands().is_empty() && out.bytes() == 0);
        assert!(updates.lock().unwrap()[0].area.bottom() > 18_000);
        // Any rows, across the borders of bands and segments, look like the page.
        for top in [0, 1500, 17_990, 39_000] {
            let rows = out.rows(top, 700).unwrap();
            let mut error = 0u64;
            for y in (0..700).step_by(20) {
                for x in (0..3200).step_by(16) {
                    let source = strip.picture.pixel(x / 2, (top + y) / 2);
                    error += u64::from(rows.pixel(x, y)[1].abs_diff(source[1]));
                }
            }
            let mean = error as f64 / (35. * 200.);
            assert!(mean < 25., "rows at {top} differ by {mean}");
        }
        assert!(out.rows(39_999, 2).is_err());
        let stored = up.cached(&strip, &ctl).await.unwrap().unwrap();
        assert_eq!(stored.rows(5000, 64).unwrap(), out.rows(5000, 64).unwrap());
        let mut huge = strip.clone();
        huge.factor = 4;
        let e = up.upscale(&huge, &ctl, Updates::None).await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Unsupported);
    });
}

#[test]
#[ignore = "needs a GPU and the runtime"]
fn a_chosen_network_cannot_exceed_the_callers_pixel_budget() {
    let bench = setup();
    let up = &bench.upscaler;
    let ctl = Ctl::new(Priority::Visible);
    let mut page = request(drawing(128, 128, false), 2, Profile::Speed);
    let four = official_models()
        .iter()
        .find(|m| m.factor == 4 && matches!(m.purpose, crate::Use::Color { .. }))
        .unwrap();
    page.overrides.color_model = Some(four.name.clone());
    let limit = page.picture.area() * 4;
    bench.exec.block_on(async {
        let err = up
            .upscale_with_limit(
                &page,
                crate::OutputLimit::Fit(limit - 1),
                &ctl,
                Updates::None,
            )
            .await
            .unwrap_err();
        assert_eq!(err.message_key(), "error-page-too-tall");
        let err = up
            .upscale_with_limit(&page, crate::OutputLimit::Exact(limit), &ctl, Updates::None)
            .await
            .unwrap_err();
        assert_eq!(err.message_key(), "error-page-too-tall");
        assert!(up.engine().stats().sessions.is_empty());
        for factor in [2, 4] {
            page.factor = factor;
            let made = up
                .upscale_with_limit(&page, crate::OutputLimit::Fit(limit), &ctl, Updates::None)
                .await
                .unwrap();
            assert_eq!(made.size(), (256, 256));
            assert_ne!(made.model, four.name);
        }
        page.factor = 2;
        let exported = up
            .upscale_with_limit(
                &page,
                crate::OutputLimit::Export(limit),
                &ctl,
                Updates::None,
            )
            .await
            .unwrap();
        assert_eq!(exported.size(), (512, 512));
        assert_eq!(exported.model, four.name);
    });
}

#[cfg(not(windows))]
#[test]
#[ignore = "needs WebGPU and the runtime"]
fn one_operator_needing_the_cpu_refuses_the_whole_network() {
    use crate::onnx::tests::{bytes, port_of};
    let bench = setup();
    let relu = [bytes(1, b"x"), bytes(2, b"a"), bytes(4, b"Relu")].concat();
    let det = [bytes(1, b"a"), bytes(2, b"y"), bytes(4, b"Det")].concat();
    let graph = [
        bytes(1, &relu),
        bytes(1, &det),
        bytes(2, b"determinant"),
        bytes(11, &port_of("x", 1, &[Ok(2), Ok(2)])),
        bytes(12, &port_of("y", 1, &[])),
    ]
    .concat();
    let file = bench._folder.path().join("det.onnx");
    std::fs::write(
        &file,
        [vec![8, 8], bytes(7, &graph), bytes(8, &[16, 18])].concat(),
    )
    .unwrap();
    let options = NetworkOptions {
        provider: Provider::Webgpu,
        dimensions: Vec::new(),
        min_free: u64::MAX,
    };
    let engine = bench.upscaler.engine();
    let result = bench.exec.block_on(Network::open(
        engine,
        &file,
        &options,
        &Ctl::new(Priority::Visible),
    ));
    assert_eq!(result.err().unwrap().message_key(), "error-gpu-memory");
    let spec = crate::engine::SessionSpec {
        file,
        sha: ContentHash::of(&graph),
        provider: options.provider,
        dimensions: Vec::new(),
        shapes: None,
        min_free: 0,
    };
    let ctl = Ctl::new(Priority::Visible);
    let result = bench
        .exec
        .block_on(engine.checked_session(&spec, "det.onnx", 192, &ctl));
    let err = result.err().expect("Det must not be handed to the CPU");
    assert_eq!(err.message_key(), "error-gpu-partial", "{err:#}");
    assert!(engine.stats().sessions.is_empty());
    assert!(
        engine
            .profiles()
            .failure(Provider::Webgpu, "det.onnx")
            .is_some()
    );
    assert!(
        !engine
            .candidates(Provider::Auto, "det.onnx")
            .unwrap_or_default()
            .contains(&Provider::Webgpu)
    );
}

/// A one-channel network whose output channel count is not in the file.
/// Its bias covers the whole tile, so it only runs at the size tried on import.
fn gray_network(external: bool) -> Vec<u8> {
    use crate::onnx::tests::{bytes, port_of};
    let input = port_of("input", 1, &[Ok(1), Ok(1), Err("height"), Err("width")]);
    let output = port_of("output", 1, &[Ok(1), Err("channels"), Err("h"), Err("w")]);
    let node = [
        bytes(1, b"input"),
        bytes(1, b"bias"),
        bytes(2, b"output"),
        bytes(4, b"Add"),
    ]
    .concat();
    let mut bias = vec![8, 1, 8, 1, 8, 128, 2, 8, 128, 2, 16, 1];
    bias.extend(bytes(8, b"bias"));
    if external {
        let location = [bytes(1, b"location"), bytes(2, b"weights.data")].concat();
        bias.extend(bytes(13, &location));
        bias.extend([112, 1]);
    } else {
        bias.extend(bytes(9, &vec![0; 256 * 256 * 4]));
    }
    let graph = [
        bytes(1, &node),
        bytes(2, b"gray"),
        bytes(5, &bias),
        bytes(11, &input),
        bytes(12, &output),
    ]
    .concat();
    [vec![8, 8], bytes(7, &graph), bytes(8, &[16, 13])].concat()
}

#[test]
#[ignore = "needs a GPU and the runtime"]
fn added_networks_use_their_measured_channels_and_can_recover_from_a_wrong_tile() {
    let bench = setup();
    let models = tempfile::tempdir().unwrap();
    let up = Upscaler::new(
        bench.upscaler.engine().clone(),
        bench.upscaler.results().clone(),
        vec![models.path().to_owned()],
    );
    let ctl = Ctl::new(Priority::Visible);
    let name = "one.onnx";
    let file = models.path().join(name);
    bench.exec.block_on(async {
        std::fs::write(&file, gray_network(true)).unwrap();
        std::fs::write(models.path().join("weights.data"), vec![0; 256 * 256 * 4]).unwrap();
        let e = up.add_model(&file, &ctl).await.unwrap_err();
        assert_eq!(e.message_key(), "error-model-refused");
        assert!(up.custom().list().unwrap().is_empty());

        std::fs::write(&file, gray_network(false)).unwrap();
        let engine = up.engine();
        engine.prepare(&ctl).await.unwrap();
        engine.remember_failure(
            provider(),
            name,
            0,
            &sumiya_core::Error::new(ErrorKind::Gpu, "old network"),
        );
        let facts = up.add_model(&file, &ctl).await.unwrap();
        assert_eq!(facts.output_channels, Some(1));
        assert!(engine.profiles().failure(provider(), name).is_none());
        assert!(engine.stats().sessions.is_empty());

        let mut page = request(drawing(96, 80, true), 2, Profile::Speed);
        page.overrides.provider = Provider::Auto;
        page.overrides.gray_model = Some(name.into());
        page.overrides.tile = 384;
        assert!(up.upscale(&page, &ctl, Updates::None).await.is_err());
        assert!(engine.profiles().failure(provider(), name).is_none());
        assert!(
            engine
                .profiles()
                .all()
                .iter()
                .any(|p| p.model == name && p.tile == 384 && p.error.is_some())
        );
        let before = Metric::SessionOpen.summary().count;
        let err = up.upscale(&page, &ctl, Updates::None).await.unwrap_err();
        assert!(
            err.args()
                .iter()
                .any(|(key, name)| *key == "provider" && !name.is_empty())
        );
        assert_eq!(Metric::SessionOpen.summary().count, before);
        page.overrides.tile = 0;
        let result = up.upscale(&page, &ctl, Updates::None).await.unwrap();
        assert_eq!(result.size(), page.picture.size());
        assert_eq!(result.picture().unwrap().pixels(), page.picture.pixels());
    });
}

#[test]
#[ignore = "needs a GPU, the runtime and the official networks"]
fn other_networks_and_added_ones() {
    let bench = setup();
    let ctl = Ctl::new(Priority::Visible);
    let up = &bench.upscaler;
    let official = model("2x_IllustrationJaNai_V3detail_SPAN");
    let file = bench.network(official).file.clone();
    let added = tempfile::tempdir().unwrap();
    let copy = added.path().join("Mine 2x.onnx");
    std::fs::copy(&file, &copy).unwrap();
    let models = tempfile::tempdir().unwrap();
    up.set_folders(vec![models.path().to_owned()]);
    bench.exec.block_on(async {
        // The generic runner.
        let options = NetworkOptions {
            dimensions: vec![("height".into(), 192), ("width".into(), 192)],
            provider: provider(),
            min_free: 0,
        };
        let network = Network::open(up.engine(), &file, &options, &ctl)
            .await
            .unwrap();
        assert_eq!(network.provider(), provider());
        let half = half::f16::from_f32(0.5);
        let input = Tensor::f16(vec![1, 3, 192, 192], vec![half; 3 * 192 * 192]);
        let out = network
            .run(vec![("input".into(), input)], &ctl)
            .await
            .unwrap()
            .remove(0);
        assert_eq!(out.shape, [1, 3, 384, 384]);
        let middle = out.to_f32().unwrap()[384 * 192 + 192];
        assert!((middle - 0.5).abs() < 0.05, "{middle}");
        let short = Tensor::f16(vec![1, 3, 192, 192], vec![half; 5]);
        assert!(
            network
                .run(vec![("input".into(), short)], &ctl)
                .await
                .is_err()
        );

        // A valid tensor with the wrong shape reaches the driver. Its failing
        // session must not stay resident, even if the second attempt fails too.
        let wrong = Tensor::f16(vec![1, 2, 192, 192], vec![half; 2 * 192 * 192]);
        let err = network
            .run(vec![("input".into(), wrong)], &ctl)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Gpu);
        assert!(up.engine().stats().sessions.is_empty());
        let next = Tensor::f16(vec![1, 3, 192, 192], vec![half; 3 * 192 * 192]);
        let out = network
            .run(vec![("input".into(), next)], &ctl)
            .await
            .unwrap();
        assert_eq!(out[0].shape, [1, 3, 384, 384]);

        // Without files the error says what to install.
        let page = request(drawing(200, 200, false), 2, Profile::Speed);
        let e = up.upscale(&page, &ctl, Updates::None).await.unwrap_err();
        assert_eq!(e.message_key(), "error-models-missing");
        let junk = added.path().join("junk.onnx");
        std::fs::write(&junk, b"not a network").unwrap();
        assert!(up.add_model(&junk, &ctl).await.is_err());
    });
    // `custom` is fixed when the upscaler is made, so make one with this folder.
    let up = Upscaler::new(
        up.engine().clone(),
        up.results().clone(),
        vec![models.path().to_owned()],
    );
    bench.exec.block_on(async {
        let facts = up.add_model(&copy, &ctl).await.unwrap();
        assert_eq!(
            (facts.factor, facts.channels, facts.half_precision),
            (2, 3, true)
        );
        let mut page = request(drawing(300, 200, false), 2, Profile::Quality);
        page.overrides.color_model = Some("Mine 2x.onnx".into());
        let out = up.upscale(&page, &ctl, Updates::None).await.unwrap();
        assert_eq!(
            (out.model.as_str(), out.size()),
            ("Mine 2x.onnx", (600, 400))
        );
    });
}

/// Opening a network for the pages ahead must not hold back the page on screen, and
/// going back and forth between gray and colour must not open anything again.
#[test]
#[ignore = "needs a GPU, the runtime and the official networks"]
fn several_networks_stay_open() {
    let bench = setup();
    let up = bench.upscaler.clone();
    let color = request(drawing(800, 800, false), 2, Profile::Speed);
    let gray = request(drawing(800, 1200, true), 2, Profile::Speed);
    bench.exec.block_on(async {
        let ctl = Ctl::new(Priority::Visible);
        let start = Instant::now();
        up.refresh(&color, &ctl, Updates::None).await.unwrap();
        println!("FIRST,{},{:.0} ms", provider(), start.elapsed().as_secs_f64() * 1000.);
        let ahead = {
            let (up, gray) = (up.clone(), gray.clone());
            bench.exec.spawn(async move {
                let start = Instant::now();
                up.refresh(&gray, &Ctl::new(Priority::Prefetch), Updates::None)
                    .await
                    .unwrap();
                start.elapsed()
            })
        };
        let mut worst = Duration::ZERO;
        let mut pages = 0;
        while !ahead.is_finished() {
            let start = Instant::now();
            up.refresh(&color, &ctl, Updates::None).await.unwrap();
            worst = worst.max(start.elapsed());
            pages += 1;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        println!(
            "OPENING,{},gray network ready after {:.0} ms,{pages} colour pages meanwhile,slowest {:.0} ms",
            provider(),
            ahead.await.unwrap().as_secs_f64() * 1000.,
            worst.as_secs_f64() * 1000.
        );
        let opened = Metric::SessionOpen.summary().count;
        let mut times = [Vec::new(), Vec::new()];
        for _ in 0..6 {
            for (page, list) in [&color, &gray].into_iter().zip(&mut times) {
                up.settle().await;
                let start = Instant::now();
                up.refresh(page, &ctl, Updates::None).await.unwrap();
                list.push(start.elapsed().as_secs_f64() * 1000.);
            }
        }
        for list in &mut times {
            list.sort_by(f64::total_cmp);
        }
        println!(
            "ALTERNATE,{},colour median {:.1} max {:.1} ms,gray median {:.1} max {:.1} ms",
            provider(),
            times[0][3],
            times[0][5],
            times[1][3],
            times[1][5]
        );
        let stats = up.engine().stats();
        for s in &stats.sessions {
            println!("SESSION,{},{},{} MiB", s.provider, s.model, s.vram >> 20);
        }
        assert_eq!(Metric::SessionOpen.summary().count, opened, "something was opened again");
        up.engine().release(&ctl).await.unwrap();
        assert!(up.engine().stats().sessions.is_empty());
    });
}

/// Runs networks on several providers in one process, in the order given by
/// `SUMIYA_TEST_ORDER`, such as `directml:SPAN,rtx:FDAT_M`.
#[test]
#[cfg_attr(not(windows), ignore = "about DirectML, which only Windows has")]
#[cfg_attr(windows, ignore = "needs a GPU, the runtime and the official networks")]
fn providers_side_by_side() {
    let bench = setup();
    let ctl = Ctl::new(Priority::Visible);
    let engine = bench.upscaler.engine().clone();
    bench.exec.block_on(engine.prepare(&ctl)).unwrap();
    let order = std::env::var("SUMIYA_TEST_ORDER").unwrap_or_else(|_| {
        "rtx:SPAN,directml:SPAN,rtx:MangaJaNai_1600p,directml:MangaJaNai_1600p,rtx:FDAT_M,\
         directml:FDAT_M,rtx:SPAN"
            .into()
    });
    let mut failed = Vec::new();
    for step in order.split(',') {
        if step == "close" {
            bench.exec.block_on(engine.release(&ctl)).unwrap();
            println!("SIDE,every session closed");
            continue;
        }
        let (provider, part) = step.trim().split_once(':').unwrap();
        let provider: Provider = provider.parse().unwrap();
        let found = official_models()
            .iter()
            .find(|m| m.factor == 2 && m.name.contains(part) && !m.name.contains("denoise"));
        let network = bench.network(found.unwrap());
        let side = if part.contains("FDAT") { 384 } else { 512 };
        let result = bench.exec.block_on(async {
            let session = engine.session(&network.spec(provider, side), &ctl).await?;
            let mut buffers = network.buffers(side as usize);
            engine
                .turn(&ctl, session, move |s| {
                    let start = Instant::now();
                    for _ in 0..4 {
                        network.run(s, &mut buffers)?;
                    }
                    Ok(start.elapsed() / 4)
                })
                .await
        });
        let free = engine.gpu().vram_free >> 20;
        match result {
            Ok(time) => println!(
                "SIDE,{step},{:.1} ms,free {free} MiB",
                time.as_secs_f64() * 1000.
            ),
            Err(e) => {
                println!("SIDE,{step},free {free} MiB,{e:#}");
                failed.push(step.to_owned());
            }
        }
    }
    assert!(failed.is_empty(), "{failed:?}");

    // A page on DirectML is being made when another one wants TensorRT-RTX.
    let up = bench.upscaler.clone();
    let on = |picture, profile, provider| {
        let mut request = request(picture, 2, profile);
        request.overrides.provider = provider;
        request
    };
    let slow = on(
        drawing(1600, 2400, false),
        Profile::Speed,
        Provider::Directml,
    );
    let late = on(drawing(500, 500, false), Profile::Quality, Provider::Rtx);
    bench.exec.block_on(async {
        engine.release(&ctl).await.unwrap();
        let (updates, sink) = collect();
        let (other, behind) = (up.clone(), Ctl::new(Priority::Prefetch));
        let running = bench.exec.spawn(async move {
            other
                .upscale(&slow, &behind, Updates::Tiles(Box::new(sink)))
                .await
        });
        while updates.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let out = up.upscale(&late, &ctl, Updates::None).await.unwrap();
        assert_eq!(out.provider, Provider::Rtx);
        assert_eq!(running.await.unwrap().unwrap().provider, Provider::Directml);
    });
}

#[test]
#[ignore = "needs an RTX card, the runtime and the official networks; compiles for a minute"]
fn graphs_are_compiled_once() {
    let bench = setup();
    let up = &bench.upscaler;
    let ctl = Ctl::new(Priority::Background);
    bench.exec.block_on(async {
        let start = Instant::now();
        let made = up.compile_ahead(2, &ctl).await.unwrap();
        println!(
            "AHEAD,{made} graphs in {:.1} s",
            start.elapsed().as_secs_f64()
        );
        assert_eq!(up.compile_ahead(2, &ctl).await.unwrap(), 0);
        // What was used last opens by itself at the next start.
        let page = request(drawing(200, 200, false), 2, Profile::Speed);
        up.upscale(&page, &Ctl::new(Priority::Visible), Updates::None)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        up.engine().release(&ctl).await.unwrap();
        assert!(up.warm_up(&ctl).await.unwrap() >= 1);
        assert_eq!(up.engine().stats().sessions.len(), 1);
    });
}
