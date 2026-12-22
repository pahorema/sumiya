//! Enlarge a picture and print where the time went.
//!
//! `cargo run --release -p sumiya-inference --example page -- page.png [name=value]…`
//! with `factor`, `profile`, `provider`, `tile`, `rounds`, `data`, `runtime`, `models`,
//! `out`, or `calibrate=1`; `analyse=1` only says what kind of pages the files are.
use std::{collections::HashMap, path::PathBuf};
use sumiya_cache::DiskCache;
use sumiya_core::{
    ContentHash, Context, Ctl, Error, ErrorKind, Noise, Paths, Picture, Priority, Profile, Result,
};
use sumiya_database::Database;
use sumiya_exec::{Exec, ExecConfig};
use sumiya_inference::{DirectMl, Engine, OrtRuntime, Overrides, UpscaleRequest, Upscaler};

fn main() -> Result<()> {
    let mut files = Vec::new();
    let mut options = HashMap::new();
    for arg in std::env::args().skip(1) {
        match arg.split_once('=') {
            Some((name, value)) => {
                options.insert(name.to_owned(), value.to_owned());
            }
            None => files.push(PathBuf::from(arg)),
        }
    }
    let get = |name: &str, default: &str| {
        options
            .get(name)
            .cloned()
            .unwrap_or_else(|| default.to_owned())
    };
    if options.contains_key("analyse") {
        for file in &files {
            let picture = open(&std::fs::read(file)?)?;
            let start = std::time::Instant::now();
            let found = sumiya_inference::analyse(&picture);
            println!(
                "{:.2} ms {:?} {} {found:?}",
                start.elapsed().as_secs_f64() * 1000.,
                picture.size(),
                file.display()
            );
        }
        return Ok(());
    }
    let runtime = PathBuf::from(get("runtime", "runtime"));
    let data = PathBuf::from(get("data", "target/tmp/inference"));
    let paths = Paths::single(&data);
    let exec = Exec::new(ExecConfig::default())?;
    let db = Database::open(&paths.database())?;
    let directml = DirectMl {
        ort_dll: runtime.join("dml/onnxruntime.dll"),
        directml_dll: runtime.join("dml/DirectML.dll"),
    };
    let libraries = OrtRuntime {
        ort_dll: Some(runtime.join("onnxruntime-win-x64-1.31.1/lib/onnxruntime.dll")),
        rtx_dir: Some(runtime.join("TensorRT-RTX-EP-ABI-v0.5.1-cu13")),
        cuda_dir: Some(runtime.join("cuda")),
        cudnn_dir: Some(runtime.join("cudnn-windows-x86_64-9.15.1.9_cuda13-archive/bin")),
        directml: (get("build", "directml") == "directml").then_some(directml),
    };
    let engine = Engine::new(exec.clone(), db.clone(), &paths, libraries)?;
    let results = DiskCache::new(db, "upscaled", paths.upscaled(), "png", 1 << 30);
    let models = PathBuf::from(get("models", "runtime/model"));
    let upscaler = Upscaler::new(engine.clone(), results, vec![models]);
    let ctl = Ctl::new(Priority::Visible);
    println!("{:?}", engine.gpu());

    if options.contains_key("calibrate") {
        let start = std::time::Instant::now();
        exec.block_on(upscaler.calibrate(&ctl, |step| println!("{step:?}")))?;
        for row in exec.block_on(engine.measurements(&ctl))? {
            println!(
                "{},{},{},{:.1},{:.2},{}",
                row.provider,
                row.model,
                row.tile,
                row.open_ms,
                row.tile_ms,
                row.error.unwrap_or_default()
            );
        }
        println!("calibration took {:.1} s", start.elapsed().as_secs_f64());
    }
    let Some(file) = files.first() else {
        return Ok(());
    };
    let raw = std::fs::read(file)?;
    let picture = open(&raw)?;
    let request = UpscaleRequest {
        page: None,
        content: ContentHash::of(&raw),
        factor: get("factor", "2").parse().map_err(invalid)?,
        profile: match get("profile", "speed").as_str() {
            "quality" => Profile::Quality,
            "maximum" => Profile::Maximum,
            _ => Profile::Speed,
        },
        noise: Noise::Off,
        overrides: Overrides {
            provider: get("provider", "auto").parse().map_err(invalid)?,
            tile: get("tile", "0").parse().map_err(invalid)?,
            ..Overrides::default()
        },
        focus: None,
        picture,
    };
    println!("{:?}", sumiya_inference::analyse(&request.picture));
    let guess = exec.block_on(upscaler.estimate(&request, &ctl))?;
    let rounds = get("rounds", "8").parse().map_err(invalid)?;
    let report = exec.block_on(upscaler.bench(&request, rounds, &ctl))?;
    println!(
        "{} {} {}x{} tile {} × {}",
        report.provider,
        report.model,
        report.width,
        report.height,
        report.first.tile,
        report.first.tiles
    );
    println!(
        "estimate {:.1} | first page {:.1} (open {:.1}, first tile {:.1})",
        guess.as_secs_f64() * 1000.,
        report.first.total,
        report.first.open,
        report.first.first_tile
    );
    let p = |share: f64, f: fn(&sumiya_inference::Timing) -> f64| report.percentile(share, f);
    println!(
        "page median {:.2} p95 {:.2} | first tile {:.2} | per page pack {:.2} run {:.2} blend {:.2} | save {:.1} ms {} bytes, load {:.1} ms",
        p(0.5, |t| t.total),
        p(0.95, |t| t.total),
        p(0.5, |t| t.first_tile),
        p(0.5, |t| t.pack),
        p(0.5, |t| t.run),
        p(0.5, |t| t.blend),
        report.save_ms,
        report.saved_bytes,
        report.load_ms
    );
    for session in engine.stats().sessions {
        println!(
            "{} {} {} MiB",
            session.provider,
            session.model,
            session.vram >> 20
        );
    }
    if let Some(out) = options.get("out") {
        let result = exec.block_on(upscaler.upscale(&request, &ctl, |_| {}))?;
        let all = result.rows(0, result.height)?;
        image::RgbaImage::from_raw(all.width(), all.height(), all.pixels().to_vec())
            .or_kind(ErrorKind::Internal, "size")?
            .save(out)
            .or_kind(ErrorKind::Storage, "writing the result")?;
    }
    Ok(())
}
fn open(raw: &[u8]) -> Result<Picture> {
    let picture = image::load_from_memory(raw)
        .or_kind(ErrorKind::Corrupt, "decoding")?
        .into_rgba8();
    Picture::inspect(picture.width(), picture.height(), picture.into_raw())
}
fn invalid(e: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::Invalid, e.to_string())
}
