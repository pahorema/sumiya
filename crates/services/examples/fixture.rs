//! Fills an empty folder with a made-up profile, covers included, to try the interface
//! and to measure it. `cargo run -p sumiya-services --example fixture -- FOLDER [small|large]`
use std::path::Path;
use sumiya_core::{MangaId, Paths, Result, Timestamp};
use sumiya_database::Database;
use sumiya_library::fixture::{Size, fill};

/// Different pictures; titles share them.
const DESIGNS: u32 = 240;

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let root = args.next().expect("a folder");
    let size = if args.next().as_deref() == Some("small") {
        Size::SMALL
    } else {
        Size::LARGE
    };
    let paths = Paths::single(&root);
    let db = Database::open(&paths.database())?;
    fill(&db, size, 7, Timestamp::now())?;
    let ids: Vec<i64> = db.read(|db| {
        let mut stmt = db.prepare("SELECT id FROM manga ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    })?;
    // One title in forty stays without a cover.
    let covered: Vec<i64> = ids.into_iter().filter(|id| id % 40 != 0).collect();
    let first = paths.custom_cover(MangaId(covered[0]), 1);
    let folder = first.parent().expect("cover folder");
    std::fs::create_dir_all(folder)?;
    for design in 0..DESIGNS {
        draw(design, &folder.join(format!("design-{design}.jpg")))?;
    }
    db.write(|tx| {
        for (n, id) in covered.iter().enumerate() {
            tx.execute(
                "UPDATE manga SET custom_cover=1,cover_revision=1 WHERE id=?",
                [id],
            )?;
            let design = folder.join(format!("design-{}.jpg", n as u32 % DESIGNS));
            std::fs::hard_link(design, paths.custom_cover(MangaId(*id), 1))?;
        }
        Ok(())
    })?;
    println!("{} titles in {root}", covered.len());
    Ok(())
}

/// Flat shapes in a few colours, different enough to tell neighbours apart.
fn draw(design: u32, file: &Path) -> Result<()> {
    let (w, h) = (480u32, 720u32);
    let mut dice = design.wrapping_mul(0x9e37_79b9) ^ 0x5bd1_e995;
    let mut roll = |n: u32| {
        dice ^= dice << 13;
        dice ^= dice >> 17;
        dice ^= dice << 5;
        dice % n
    };
    let hue = roll(360) as f32;
    let color = |h: f32, s: f32, v: f32| {
        let f = |n: f32| {
            let k = (n + h / 60.) % 6.;
            ((v - v * s * k.min(4. - k).clamp(0., 1.)) * 255.) as u8
        };
        image::Rgb([f(5.), f(3.), f(1.)])
    };
    let ground = color(
        hue,
        0.35 + roll(50) as f32 / 100.,
        0.25 + roll(65) as f32 / 100.,
    );
    let mut picture = image::RgbImage::from_pixel(w, h, ground);
    for _ in 0..4 + roll(5) {
        let tone = color(
            (hue + [0., 30., 180., 210.][roll(4) as usize]) % 360.,
            roll(90) as f32 / 100.,
            0.3 + roll(70) as f32 / 100.,
        );
        let (cx, cy, r) = (roll(w) as i32, roll(h) as i32, 40 + roll(190) as i32);
        let round = roll(3) > 0;
        for y in (cy - r).max(0)..(cy + r).min(h as i32) {
            for x in (cx - r).max(0)..(cx + r).min(w as i32) {
                if !round || (x - cx).pow(2) + (y - cy).pow(2) < r * r {
                    picture.put_pixel(x as u32, y as u32, tone);
                }
            }
        }
    }
    // A strip where a cover has its title.
    let band = 60 + roll(500);
    let paper = color(hue, 0.08, 0.97);
    for y in band..band + 74 {
        for x in 36..w - 36 {
            picture.put_pixel(x, y, paper);
        }
    }
    for line in 0..2u32 {
        for y in band + 16 + line * 26..band + 28 + line * 26 {
            for x in 60..(w - 60 - roll(140).min(120)) {
                picture.put_pixel(x, y, ground);
            }
        }
    }
    picture
        .save(file)
        .map_err(|e| sumiya_core::Error::new(sumiya_core::ErrorKind::Internal, e.to_string()))
}
