#![forbid(unsafe_code)]
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn catalog(c: &mut Criterion) {
    let bytes = include_bytes!("../fixtures/index.pb");
    c.bench_function("Keiyoushi gzip + prost", |b| {
        b.iter(|| ext_repo::decode(black_box(bytes)).map(|store| store.extension_list))
    });
}
criterion_group!(benches, catalog);
criterion_main!(benches);
