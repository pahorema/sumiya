use criterion::{Criterion, criterion_group, criterion_main};
use std::{hint::black_box, sync::Arc};
use sumiya_core::Picture;
use sumiya_renderer::{Kernel, Textures, resample, thumbnail};

fn page(gray: bool) -> Picture {
    let (w, h) = (1600u32, 2400u32);
    let raw: Vec<u8> = (0..h)
        .flat_map(|y| {
            (0..w).flat_map(move |x| {
                let v = ((x * 7 + y * 13) % 256) as u8;
                [v, if gray { v } else { v / 2 }, v, 255]
            })
        })
        .collect();
    Picture::inspect(w, h, raw).unwrap_or_else(|e| panic!("{e}"))
}

fn run(c: &mut Criterion) {
    for (name, gray) in [("gray", true), ("colour", false)] {
        let p = page(gray);
        c.bench_function(&format!("1600x2400 {name} to 933x1400"), |b| {
            b.iter(|| resample(black_box(&p), 933, 1400, Kernel::Lanczos))
        });
    }
    let p = page(false);
    c.bench_function("cover 1600x2400 to 336x504", |b| {
        b.iter(|| thumbnail(black_box(&p), 336, 504))
    });
    let small = resample(&p, 933, 1400, Kernel::Lanczos).unwrap_or_else(|e| panic!("{e}"));
    let textures = Textures::new(Arc::new(|| {}));
    c.bench_function("texture 933x1400", |b| {
        b.iter(|| textures.load(black_box(&small)))
    });
}
criterion_group! {
    name = benches;
    config = Criterion::default().sample_size(20).warm_up_time(std::time::Duration::from_millis(500)).measurement_time(std::time::Duration::from_secs(3));
    targets = run
}
criterion_main!(benches);
