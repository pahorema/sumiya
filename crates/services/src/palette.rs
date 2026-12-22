//! Colours found in pictures, for backgrounds and accents that belong to the page.
use sumiya_core::Picture;

/// The colour that best stands for a cover, `0xRRGGBB`: the most present hue among the
/// vivid parts, or the average grey of a picture without any.
pub fn tint(picture: &Picture) -> u32 {
    const HUES: usize = 24;
    let quads = picture.quads();
    let step = (quads.len() / 6000).max(1);
    let mut bins = [[0f32; 4]; HUES];
    let mut all = [0f32; 4];
    for [r, g, b, a] in quads.iter().step_by(step).copied() {
        if a < 128 {
            continue;
        }
        let [r, g, b] = [r, g, b].map(|v| f32::from(v) / 255.);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let chroma = max - min;
        for (sum, v) in all.iter_mut().zip([r, g, b, 1.]) {
            *sum += v;
        }
        // Skin and paper are everywhere on covers; weighting by chroma squared lets
        // the ink the artist chose speak louder.
        if chroma < 0.12 || max < 0.15 {
            continue;
        }
        let hue = if max == r {
            ((g - b) / chroma).rem_euclid(6.)
        } else if max == g {
            (b - r) / chroma + 2.
        } else {
            (r - g) / chroma + 4.
        };
        let weight = chroma * chroma * max;
        let bin = &mut bins[(hue / 6. * HUES as f32) as usize % HUES];
        for (sum, v) in bin
            .iter_mut()
            .zip([r * weight, g * weight, b * weight, weight])
        {
            *sum += v;
        }
    }
    // Neighbouring hues belong together.
    let strength =
        |i: usize| bins[i][3] + 0.6 * (bins[(i + 1) % HUES][3] + bins[(i + HUES - 1) % HUES][3]);
    let best = (0..HUES)
        .max_by(|a, b| strength(*a).total_cmp(&strength(*b)))
        .unwrap_or(0);
    let pick = if bins[best][3] > all[3] * 0.004 {
        bins[best]
    } else {
        all
    };
    pack(pick)
}

/// The usual colour along the edges of a page, to continue its paper into the window.
pub fn edge_color(picture: &Picture) -> u32 {
    let (w, h) = picture.size();
    let mut buckets = std::collections::HashMap::<[u8; 3], (u32, [u32; 3])>::new();
    let mut see = |x: u32, y: u32| {
        let [r, g, b, a] = picture.pixel(x, y);
        if a < 128 {
            return;
        }
        let entry = buckets.entry([r >> 4, g >> 4, b >> 4]).or_default();
        entry.0 += 1;
        for (sum, v) in entry.1.iter_mut().zip([r, g, b]) {
            *sum += u32::from(v);
        }
    };
    for x in (0..w).step_by((w as usize / 200).max(1)) {
        see(x, 0);
        see(x, h - 1);
    }
    for y in (0..h).step_by((h as usize / 200).max(1)) {
        see(0, y);
        see(w - 1, y);
    }
    let Some((n, [r, g, b])) = buckets.into_values().max_by_key(|v| v.0) else {
        return 0;
    };
    (r / n) << 16 | (g / n) << 8 | (b / n)
}

fn pack([r, g, b, n]: [f32; 4]) -> u32 {
    if n <= 0. {
        return 0x808080;
    }
    [r, g, b].iter().fold(0, |out, v| {
        out << 8 | (v / n * 255.).round().clamp(0., 255.) as u32
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_the_ink_and_the_paper() {
        // White paper, a grey figure and a small deep blue title.
        let raw: Vec<u8> = (0..100 * 100u32)
            .flat_map(|i| {
                let (x, y) = (i % 100, i / 100);
                if y > 80 && x > 20 && x < 80 {
                    [20, 40, 200, 255]
                } else if (30..60).contains(&x) && (20..70).contains(&y) {
                    [120, 118, 121, 255]
                } else {
                    [250, 248, 240, 255]
                }
            })
            .collect();
        let p = Picture::inspect(100, 100, raw).unwrap();
        let c = tint(&p);
        assert!((c & 255) > 150 && (c >> 16) < 60, "{c:06x}");
        assert_eq!(edge_color(&p), 0xfaf8f0);
        assert_eq!(
            tint(&Picture::solid(4, 4, [80, 80, 80, 255]).unwrap()),
            0x505050
        );
        assert_eq!(
            edge_color(&Picture::solid(1, 1, [1, 2, 3, 255]).unwrap()),
            0x010203
        );
    }
}
