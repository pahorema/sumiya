//! Pictures known only by their address: covers of the public catalogue, icons of
//! extensions. Kept with the other answers of the network for a month.
use crate::App;
use std::time::Duration;
use sumiya_core::{Ctl, Picture, Result};

const LARGEST: usize = 4 << 20;
const MONTH: Duration = Duration::from_secs(30 * 86_400);

impl App {
    /// A picture from the network, its longest side about `side` pixels.
    pub async fn picture_at(&self, url: &str, side: u32, ctl: &Ctl) -> Result<Picture> {
        #[cfg(feature = "fake-sources")]
        if self.fake().is_some() {
            let url = url.to_owned();
            return self
                .exec()
                .cpu(ctl, move || super::fake::picture(&url, side))
                .await;
        }
        let kept = self
            .extensions()
            .http()
            .cached(url, LARGEST, MONTH, ctl)
            .await?;
        self.exec()
            .cpu(ctl, move || sumiya_reader::decode_scaled(&kept.body, side))
            .await
    }
}
