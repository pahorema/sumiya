//! Trying a source from its start to a picture, to tell where it fails.
use crate::App;
use std::time::{Duration, Instant};
use sumiya_core::{Ctl, Error, ErrorKind, Feed, Result, SourceId, SourceInfo};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    /// The extension starts and says what it can do. Nothing is asked of the site.
    Start,
    List,
    Details,
    Cover,
}
impl Probe {
    pub const ALL: [Self; 4] = [Self::Start, Self::List, Self::Details, Self::Cover];
}
#[derive(Clone, Debug)]
pub struct Step {
    pub probe: Probe,
    /// How long it took, or why it failed.
    pub result: Result<Duration>,
}

impl App {
    /// Ask a source for the least that shows it works: one list, one title, one picture.
    /// Stops at the first thing that fails. `tell` hears of each step as it ends.
    pub async fn test_source(
        &self,
        source: SourceId,
        tell: impl Fn(Step) + Send + Sync,
        ctl: &Ctl,
    ) {
        let gateway = self.gateway();
        let mut first = None;
        for probe in Probe::ALL {
            if ctl.cancel.is_cancelled() {
                return;
            }
            let start = Instant::now();
            let result: Result<()> = match probe {
                Probe::Start => {
                    // An answer remembered from before would prove nothing.
                    self.extensions().forget_answers(Some(source));
                    gateway.filters(source, ctl).await.map(drop)
                }
                Probe::List => {
                    gateway
                        .list(source, &Feed::Popular, 1, ctl)
                        .await
                        .and_then(|page| {
                            first = page.items.into_iter().next();
                            first.as_ref().map(drop).ok_or_else(|| {
                                Error::new(ErrorKind::NotFound, "an empty list").key("empty-source")
                            })
                        })
                }
                Probe::Details => match &first {
                    Some(manga) => gateway.details(source, manga, ctl).await.map(|found| {
                        // Some sources give the picture only here.
                        if let Some(one) = &mut first
                            && one.cover.is_none()
                        {
                            one.cover = found.manga.cover;
                        }
                    }),
                    None => return,
                },
                Probe::Cover => match first.as_ref().and_then(|m| m.cover.clone()) {
                    Some(url) => gateway.cover(source, &url, ctl).await.map(drop),
                    // A source may have none: that is not a failure.
                    None => return,
                },
            };
            let failed = result.is_err();
            if ctl.cancel.is_cancelled() {
                return;
            }
            tell(Step {
                probe,
                result: result.map(|()| start.elapsed()),
            });
            if failed {
                return;
            }
        }
    }
    /// A source as it is once the last answers have been counted, which happens once a
    /// second at most.
    pub async fn settled_source(&self, source: SourceId) -> Result<SourceInfo> {
        tokio::time::sleep(Duration::from_millis(1300)).await;
        let extensions = self.extensions().clone();
        self.query(move |_| extensions.source(source)).await
    }
}
