//! Window-thread work when archive headers arrive and full-width texture preparation.
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use sumiya_core::{Mode, Picture, Preferences};
use sumiya_reader::layout::{PageShape, Plan, StripLayout};

fn run(c: &mut Criterion) {
    let sizes: Vec<_> = (0..1000).map(|i| (i, (800, 1200 + i % 53))).collect();
    let unknown = vec![None; sizes.len()];
    c.bench_function("strip, 1000 headers", |b| {
        b.iter_batched(
            || StripLayout::from_sizes(&unknown, 900., 8.),
            |mut strip| {
                strip.set_sizes(black_box(&sizes).iter().copied());
                black_box(strip)
            },
            BatchSize::LargeInput,
        )
    });
    let pages: Vec<_> = sizes
        .iter()
        .map(|&(i, size)| PageShape {
            size: Some(size),
            double: i % 17 == 0,
        })
        .collect();
    let prefs = Preferences {
        layout: Mode::Single,
        split: true,
        ..Preferences::default()
    };
    c.bench_function("split spreads, 1000 pages", |b| {
        b.iter(|| Plan::new(black_box(&pages), &prefs))
    });
    let strip = Picture::solid(800, 8000, [180, 164, 120, 255]).unwrap();
    c.bench_function("strip, copy 800x2048 band", |b| {
        b.iter(|| black_box(&strip).crop(0, 2048, 800, 2048).unwrap())
    });
}
criterion_group!(benches, run);
criterion_main!(benches);
