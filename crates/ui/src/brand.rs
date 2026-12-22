//! The picture of the application inside its own windows.
use crate::{covers::Covers, kit::frame};
use rune::{El, Image, SurfaceFit, el};
use std::{
    cell::{OnceCell, RefCell},
    collections::HashMap,
};
use sumiya_core::Picture;

const MASTER: &[u8] = include_bytes!("../../app/assets/sumiya-256.png");

/// Made once for each size in pixels, so its thin lines stay sharp.
#[derive(Default)]
pub struct Brand {
    master: OnceCell<Option<Picture>>,
    made: RefCell<HashMap<u32, Image>>,
}
impl Brand {
    /// The icon in a square `size` points wide. It says nothing to assistive technology:
    /// the name always stands next to it.
    pub fn draw(&self, images: &Covers, size: f32) -> El {
        let face = el().size(size, size).a11y_hidden();
        let side = ((size * frame().scale).round() as u32).clamp(8, 256);
        let mut made = self.made.borrow_mut();
        if let std::collections::hash_map::Entry::Vacant(e) = made.entry(side) {
            let master = self
                .master
                .get_or_init(|| sumiya_services::decode_picture(MASTER).ok());
            let Some(Ok(small)) = master
                .as_ref()
                .map(|m| sumiya_renderer::thumbnail(m, side, side))
            else {
                return face;
            };
            e.insert(images.image(small));
        }
        match made.get(&side) {
            Some(image) => face.pixels_fit(image.pixels(), SurfaceFit::Fill),
            None => face,
        }
    }
}
