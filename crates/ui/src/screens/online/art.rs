//! Pictures known only by their address: covers of the public catalogue, icons of
//! extensions. A screen owns its own; what it draws is fetched, a few at a time.
use super::super::Ctx;
use crate::{Ui, kit::*, state::Screen};
use rune::{Image, Pixels};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};
use sumiya_core::{Ctl, Priority};

const PARALLEL: usize = 6;
const SIDES: [u32; 4] = [64, 128, 480, 960];

type Key = (String, u32);

#[derive(Default)]
pub struct Art {
    /// Nothing for a picture that could not be had.
    loaded: HashMap<Key, Option<Image>>,
    pending: HashSet<Key>,
    epoch: u64,
    wanted: RefCell<Vec<Key>>,
}
/// A screen, or the screen under a dialog, that draws such pictures.
pub trait HasArt: Screen {
    fn art(&mut self) -> &mut Art;
}

impl Art {
    /// The picture for a place whose longest side is `side` points.
    pub fn get(&self, url: &str, side: f32) -> Option<&Pixels> {
        let pixels = (side * frame().scale).ceil() as u32;
        let size = SIDES.into_iter().find(|s| *s >= pixels).unwrap_or(SIDES[3]);
        let key = (url.to_owned(), size);
        if let Some(known) = self.loaded.get(&key) {
            return known.as_ref().map(Image::pixels);
        }
        self.wanted.borrow_mut().push(key);
        // A smaller one will do until the right one is here.
        SIDES
            .into_iter()
            .rev()
            .find_map(|s| self.loaded.get(&(url.to_owned(), s))?.as_ref())
            .map(Image::pixels)
    }
    pub fn retry_missing(&mut self) {
        self.loaded.retain(|_, image| image.is_some());
    }
    /// Ask for what the last frame missed. Call it from `Screen::tick`.
    pub fn fetch<S: HasArt>(&mut self, ui: &Ui, ctx: &Ctx) {
        if self.epoch != ui.picture_epoch {
            self.epoch = ui.picture_epoch;
            self.retry_missing();
        }
        for key in std::mem::take(self.wanted.get_mut()) {
            if self.pending.len() >= PARALLEL {
                break;
            }
            if self.loaded.contains_key(&key) || !self.pending.insert(key.clone()) {
                continue;
            }
            let app = ui.app.clone();
            let page = ctx.page;
            let ctl = Ctl::new(Priority::Thumbnail).cancel_with(ctx.scope.clone());
            let (url, side) = key.clone();
            ui.work(
                &ctx.scope,
                async move { app.picture_at(&url, side, &ctl).await },
                move |ui, result, tx| {
                    let image = match result {
                        Ok(picture) => Some(ui.covers.image(picture)),
                        Err(e) => {
                            tracing::debug!("a picture from the network: {e}");
                            None
                        }
                    };
                    ui.with_page::<S, _>(page, |s, _| {
                        let art = s.art();
                        art.pending.remove(&key);
                        art.loaded.insert(key, image);
                    });
                    tx.request_poll();
                },
            );
        }
    }
}
