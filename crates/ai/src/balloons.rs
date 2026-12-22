//! Balloons and blocks of text, told apart from the drawing.
use crate::{
    geometry::Rect,
    lines::windows,
    raster::{Colours, Rgb},
    vision,
};
use std::{path::Path, sync::Arc};
use sumiya_core::{Ctl, Result, ensure};
use sumiya_inference::{Engine, Network, Tensor, TensorData};

const SIDE: u32 = 640;
const LEAST: f32 = 0.35;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Balloon,
    /// Text inside a balloon or a box.
    Speech,
    /// Text over the drawing: signs, sounds, thoughts.
    Free,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub what: What,
    pub area: Rect,
    pub sure: f32,
}

pub struct Balloons {
    network: Network,
}
impl Balloons {
    pub async fn open(engine: &Engine, file: &Path, ctl: &Ctl) -> Result<Self> {
        let sizes = [("N", 1), ("H", i64::from(SIDE)), ("W", i64::from(SIDE))];
        Ok(Self {
            network: vision::open(engine, file, &sizes, ctl).await?,
        })
    }
    pub async fn find(&self, engine: &Engine, page: &Arc<Rgb>, ctl: &Ctl) -> Result<Vec<Shape>> {
        let mut all = Vec::new();
        for window in windows(page.width, page.height, (100, 145)) {
            ctl.check()?;
            let source = page.clone();
            let planes = engine
                .exec()
                .cpu(ctl, move || {
                    let small = source.crop(window).resized(SIDE, SIDE)?;
                    let side = SIDE as usize;
                    let mut planes = vec![0f32; 3 * side * side];
                    Colours::PLAIN.fill(&small, &mut planes, side, side, |v| v);
                    Ok(planes)
                })
                .await?;
            let side = i64::from(SIDE);
            let inputs = vec![
                ("images".to_owned(), Tensor::f32([1, 3, side, side], planes)),
                (
                    "orig_target_sizes".to_owned(),
                    Tensor::i64(
                        [1, 2],
                        vec![window.w.round() as i64, window.h.round() as i64],
                    ),
                ),
            ];
            let out = self.network.run(inputs, ctl).await?;
            let [labels, boxes, scores] = out.as_slice() else {
                sumiya_core::bail!(Gpu, "the balloon detector gave something else")
            };
            let (TensorData::I64(labels), boxes, scores) =
                (&labels.data, boxes.to_f32()?, scores.to_f32()?)
            else {
                sumiya_core::bail!(Gpu, "the balloon detector gave other types")
            };
            ensure!(
                boxes.len() == labels.len() * 4 && scores.len() == labels.len(),
                Gpu,
                "sizes do not agree"
            );
            for ((label, corners), sure) in labels
                .iter()
                .zip(boxes.as_chunks::<4>().0)
                .zip(scores.iter())
            {
                let what = match label {
                    0 => What::Balloon,
                    1 => What::Speech,
                    _ => What::Free,
                };
                let [x0, y0, x1, y1] = *corners;
                let area = Rect::from_corners(x0, y0, x1, y1)
                    .moved(window.x, window.y)
                    .clipped(page.width, page.height);
                if *sure >= LEAST && area.w > 3. && area.h > 3. {
                    all.push(Shape {
                        what,
                        area,
                        sure: *sure,
                    });
                }
            }
        }
        Ok(once(all))
    }
}

/// One shape for each thing, the surest. Two looks may both see a balloon, one of them
/// only half of it.
fn once(mut all: Vec<Shape>) -> Vec<Shape> {
    all.sort_by(|a, b| b.sure.total_cmp(&a.sure));
    let mut kept: Vec<Shape> = Vec::new();
    for shape in all {
        let text = shape.what != What::Balloon;
        let same = kept.iter_mut().find(|k| {
            text == (k.what != What::Balloon)
                && (k.area.likeness(&shape.area) > 0.5
                    || k.area.inside(&shape.area) > 0.85
                    || shape.area.inside(&k.area) > 0.85)
        });
        match same {
            Some(k) if shape.area.area() > k.area.area() * 1.3 && shape.sure > 0.6 => {
                k.area = shape.area
            }
            Some(_) => {}
            None => kept.push(shape),
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn twice_seen_is_once_there() {
        let shape = |what, x, y, w, h, sure| Shape {
            what,
            area: Rect::new(x, y, w, h),
            sure,
        };
        let kept = once(vec![
            shape(What::Speech, 10., 10., 50., 80., 0.9),
            shape(What::Free, 12., 11., 50., 80., 0.5),
            shape(What::Balloon, 0., 0., 70., 100., 0.8),
            shape(What::Balloon, 0., 0., 70., 40., 0.95),
        ]);
        assert_eq!(kept.len(), 2);
        assert!(
            kept.iter()
                .any(|s| s.what == What::Balloon && s.area.h == 100.)
        );
        assert!(kept.iter().any(|s| s.what == What::Speech));
    }
}
