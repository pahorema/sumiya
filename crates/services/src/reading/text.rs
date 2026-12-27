//! Text found on a page, and what it means in another language.
use super::Area;
use async_trait::async_trait;
use sumiya_ai::Lettering;
use sumiya_core::{Ctl, PageId, Picture, Result};

/// One balloon, caption or sign.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextRegion {
    /// Names it when the reader corrects it.
    pub id: i64,
    pub area: Area,
    pub text: String,
    pub translation: Option<String>,
}
/// The translation as it looks on the page.
#[derive(Clone, Debug, PartialEq)]
pub struct Lettered {
    /// Pixels of the picture the letterings are measured in.
    pub size: (u32, u32),
    /// The page without the words that are replaced.
    pub patches: Vec<(Area, Picture)>,
    pub letterings: Vec<Lettering>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageWords {
    /// In reading order.
    pub regions: Vec<TextRegion>,
    pub sheet: Option<Lettered>,
    /// The words can be looked up in the Japanese dictionary.
    pub japanese: bool,
}
/// Reads the text of a page, and translates it when asked to.
#[async_trait]
pub trait ReadText: Send + Sync + 'static {
    /// Recognise the untrimmed page; place the result on the displayed crop.
    async fn read(
        &self,
        page: PageId,
        picture: &Picture,
        translate: bool,
        crop: bool,
        rtl: bool,
        ctl: &Ctl,
    ) -> Result<PageWords>;
}
