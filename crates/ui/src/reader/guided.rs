//! Reading panel by panel: the page stays where it is and the window travels over it.
use super::{Reader, camera::Xy, spread::Spread};
use crate::Ui;
use rune::Tx;
use std::collections::{HashMap, HashSet};
use sumiya_core::{CancellationToken, Ctl, PageId, Priority};
use sumiya_services::reading::Area;

/// Seconds from one panel to the next.
const FLIGHT: f64 = 0.34;
/// Empty space around a panel, as a share of it.
const AIR: f64 = 0.035;

#[derive(Default)]
pub struct Guided {
    /// What was found on each page; nothing for pages best seen whole.
    found: HashMap<PageId, Vec<Area>>,
    looking: HashMap<PageId, CancellationToken>,
    interrupted: HashSet<PageId>,
    detector: bool,
    /// The panel in the window; nothing while the whole page is.
    at: Option<usize>,
    /// Waiting for the panels of the page on screen, to go to its first or its last one.
    due: Option<bool>,
}
impl Guided {
    fn finish(&mut self, page: PageId, found: sumiya_core::Result<Vec<Area>>) {
        self.looking.remove(&page);
        if let Err(e) = &found {
            if e.is_cancelled() {
                return;
            }
            if e.kind() == sumiya_core::ErrorKind::Busy {
                self.interrupted.insert(page);
                return;
            }
        }
        let found = found.unwrap_or_else(|e| {
            tracing::warn!(?page, "looking for panels: {e:#}");
            Vec::new()
        });
        self.found.insert(page, found);
    }
    pub fn retry_interrupted(&mut self) {
        self.interrupted.clear();
    }

    fn reset(&mut self) {
        for (_, token) in self.looking.drain() {
            token.cancel();
        }
        self.found.clear();
        self.interrupted.clear();
    }

    fn follow_detector(&mut self, available: bool) -> bool {
        if self.detector == available {
            return false;
        }
        self.detector = available;
        self.reset();
        true
    }

    pub fn is_framed(&self) -> bool {
        self.at.is_some()
    }
    /// The reader zooms by hand: the window is theirs until the next step.
    pub fn leave_frame(&mut self) {
        self.at = None;
        self.due = None;
    }
    /// The panel in the window and how many there are.
    pub fn position(&self, sheet: &Spread) -> Option<(usize, usize)> {
        let count = panels(&self.found, sheet)?.len();
        self.at.map(|at| (at, count))
    }
}

/// The panels of everything on a sheet, in fractions of the sheet, in reading order.
/// Nothing while a page has not been looked at.
fn panels(found: &HashMap<PageId, Vec<Area>>, sheet: &Spread) -> Option<Vec<(Xy, Xy)>> {
    let mut out = Vec::new();
    for p in &sheet.pages {
        let areas = found.get(&p.page)?;
        let (from, shown) = p.columns.unwrap_or((0., p.w));
        let whole = [Area::WHOLE];
        let areas = if areas.is_empty() && sheet.pages.len() > 1 {
            &whole[..]
        } else {
            areas
        };
        for a in areas {
            // Only what this half of the page shows.
            let left = (f64::from(a.x) * p.w - from).max(0.);
            let right = (f64::from(a.right()) * p.w - from).min(shown);
            if right - left < p.w * 0.02 {
                continue;
            }
            let (top, tall) = (f64::from(a.y) * p.h, f64::from(a.h) * p.h);
            out.push((
                [(p.x + left) / sheet.size[0], (p.y + top) / sheet.size[1]],
                [(right - left) / sheet.size[0], tall / sheet.size[1]],
            ));
        }
    }
    // One page in one piece is a page.
    Some(if out.len() < 2 { Vec::new() } else { out })
}
/// The next panel from here, or nothing when it is time for the next page.
fn next(at: Option<usize>, count: usize, forward: bool) -> Option<usize> {
    match (at, forward) {
        (None, true) => (count > 0).then_some(0),
        (None, false) => None,
        (Some(i), true) => (i + 1 < count).then_some(i + 1),
        (Some(i), false) => i.checked_sub(1).map(|i| i.min(count.saturating_sub(1))),
    }
}

impl Reader {
    fn is_guided(&self) -> bool {
        self.prefs.guided && !self.is_strip()
    }
    /// Go to the next panel. False when the page has no more of them.
    pub(super) fn guided_step(&mut self, tx: &mut Tx, forward: bool) -> bool {
        if !self.is_guided() {
            return false;
        }
        let Some(panels) = panels(&self.guided.found, &self.stage.get_mut().sheet) else {
            return false;
        };
        let Some(to) = next(self.guided.at, panels.len(), forward) else {
            return false;
        };
        self.fly_to(&panels, to);
        self.wake(tx);
        true
    }
    pub(super) fn reframe(&self, stage: &mut super::Stage) {
        if self.is_guided()
            && let Some(at) = self.guided.at
            && let Some(panels) = panels(&self.guided.found, &stage.sheet)
            && let Some(&(corner, size)) = panels.get(at)
        {
            frame(stage, corner, size, 0.);
            stage.publish();
        }
    }
    fn fly_to(&mut self, panels: &[(Xy, Xy)], to: usize) {
        let Some((corner, size)) = panels.get(to).copied() else {
            return;
        };
        self.guided.at = Some(to);
        self.guided.due = None;
        frame(
            self.stage.get_mut(),
            corner,
            size,
            if crate::kit::frame().motion {
                FLIGHT
            } else {
                0.
            },
        );
        self.settle = Some(self.clock + FLIGHT + super::SETTLE);
        self.moving = true;
        self.stale = true;
    }
    /// Another page is on screen.
    pub(super) fn guided_landed(&mut self, forward: bool) {
        self.guided.at = None;
        self.guided.due = self.is_guided().then_some(forward);
    }
    /// Look for the panels of the pages that are here, and start with the first one as
    /// soon as it is known. True when something changed on screen.
    pub(super) fn guided_tick(&mut self, ui: &mut Ui) -> bool {
        if !self.is_guided() {
            return false;
        }
        if self.guided.follow_detector(self.app.has_panel_finder()) {
            self.guided_landed(true);
        }
        self.look_for_panels(ui);
        let Some(forward) = self.guided.due else {
            return false;
        };
        if self.turn.is_some() {
            return false;
        }
        let Some(panels) = panels(&self.guided.found, &self.stage.get_mut().sheet) else {
            return false;
        };
        self.guided.due = None;
        if panels.is_empty() {
            return false;
        }
        let to = if forward { 0 } else { panels.len() - 1 };
        self.fly_to(&panels, to);
        true
    }
    fn look_for_panels(&mut self, ui: &Ui) {
        // The pages on screen first, then those already made ready.
        for page in self.wanted.iter().take(4).map(|w| w.page) {
            if self.guided.looking.len() >= 2 {
                break;
            }
            if self.guided.found.contains_key(&page)
                || self.guided.looking.contains_key(&page)
                || self.guided.interrupted.contains(&page)
                || !self.is_ready(page)
            {
                continue;
            }
            let (engine, app) = (self.engine.clone(), self.app.clone());
            let (trim, rtl) = (self.prefs.style.crop, self.prefs.rtl);
            let id = self.ctx.page;
            let token = self.ctx.scope.child_token();
            self.guided.looking.insert(page, token.clone());
            let ctl = Ctl::new(Priority::Adjacent).cancel_with(token.clone());
            ui.work(
                &token.clone(),
                async move {
                    let picture = engine.picture(page, trim, &ctl).await?;
                    app.panels(page, picture, rtl, &ctl).await
                },
                move |ui, found, _| {
                    // An answer may already be on the desk when the page changes.
                    if token.is_cancelled() {
                        return;
                    }
                    ui.with_page::<Self, _>(id, |r, ui| {
                        if let Err(e) = &found
                            && e.kind() == sumiya_core::ErrorKind::Busy
                            && r.page_at_hand() == Some(page)
                        {
                            ui.report(e);
                        }
                        r.guided.finish(page, found);
                    });
                },
            );
        }
        if self.guided.found.len() + self.guided.interrupted.len() > 400 {
            let near: HashSet<PageId> = self.wanted.iter().map(|w| w.page).collect();
            self.guided.found.retain(|p, _| near.contains(p));
            self.guided.interrupted.retain(|p| near.contains(p));
        }
    }
    /// The crop sets the coordinates, the reading direction sets the order.
    pub(super) fn guided_again(&mut self) {
        self.guided.reset();
        self.guided_landed(true);
    }
}

fn frame(stage: &mut super::Stage, corner: Xy, size: Xy, duration: f64) {
    let corner: Xy = std::array::from_fn(|i| corner[i] - size[i] * AIR);
    let size = size.map(|v| v * (1. + 2. * AIR));
    let mut framing = stage.camera.framing_of(corner, size);
    // A small panel does not become a poster.
    framing.zoom = framing.zoom.clamp(1., 5.);
    stage.camera.fly(framing, duration);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::spread::Placed;
    use sumiya_core::ChapterId;

    #[test]
    fn interrupted_detection_is_not_a_page_without_panels() {
        let mut guided = Guided::default();
        let page = PageId::new(ChapterId(1), 0);
        guided.looking.insert(page, CancellationToken::new());
        guided.finish(page, Err(sumiya_core::Error::cancelled()));
        assert!(!guided.looking.contains_key(&page));
        assert!(!guided.found.contains_key(&page));
        guided.finish(page, Ok(vec![Area::WHOLE]));
        assert_eq!(guided.found[&page], [Area::WHOLE]);
        let other = PageId::new(ChapterId(1), 1);
        let in_flight = CancellationToken::new();
        guided.looking.insert(other, in_flight.clone());
        assert!(!guided.follow_detector(false));
        assert!(guided.follow_detector(true));
        assert!(in_flight.is_cancelled());
        assert!(!guided.found.contains_key(&page));
        guided.finish(
            page,
            Err(sumiya_core::Error::new(
                sumiya_core::ErrorKind::Busy,
                "heat",
            )),
        );
        assert!(guided.interrupted.contains(&page) && !guided.found.contains_key(&page));
        guided.retry_interrupted();
        assert!(!guided.interrupted.contains(&page));
    }
    #[test]
    fn walks_over_panels_and_leaves_at_both_ends() {
        let walk = |mut at: Option<usize>, forward| {
            let mut seen: Vec<usize> = Vec::new();
            while let Some(n) = next(at, 3, forward) {
                seen.push(n);
                at = Some(n);
            }
            seen
        };
        assert_eq!(walk(None, true), [0, 1, 2]);
        assert_eq!(walk(Some(2), false), [1, 0]);
        assert!(walk(None, false).is_empty());
        assert_eq!(next(None, 0, true), None);
        // Fewer panels than before, after the margins changed.
        assert_eq!(next(Some(9), 3, false), Some(2));
    }
    #[test]
    fn panels_of_a_pair_are_read_page_by_page() {
        let page = |i| PageId::new(ChapterId(1), i);
        let placed = |i, x, columns| Placed {
            page: page(i),
            x,
            y: 0.,
            w: 400.,
            h: 600.,
            columns,
        };
        let sheet = Spread {
            size: [800., 600.],
            pages: vec![placed(0, 400., None), placed(1, 0., None)],
        };
        let top = Area {
            x: 0.,
            y: 0.,
            w: 1.,
            h: 0.5,
        };
        let bottom = Area { y: 0.5, ..top };
        let mut found = HashMap::from([(page(0), vec![top, bottom])]);
        assert_eq!(panels(&found, &sheet), None);
        found.insert(page(1), Vec::new());
        let all = panels(&found, &sheet).unwrap();
        assert_eq!(
            all,
            [
                ([0.5, 0.], [0.5, 0.5]),
                ([0.5, 0.5], [0.5, 0.5]),
                ([0., 0.], [0.5, 1.])
            ]
        );
        // Half a page shows only its own panels.
        let half = Spread {
            size: [200., 600.],
            pages: vec![placed(0, 0., Some((200., 200.)))],
        };
        let left = Area {
            x: 0.02,
            y: 0.,
            w: 0.44,
            h: 1.,
        };
        let right = [
            Area {
                x: 0.55,
                y: 0.,
                w: 0.4,
                h: 0.5,
            },
            Area {
                x: 0.55,
                y: 0.5,
                w: 0.4,
                h: 0.5,
            },
        ];
        found.insert(page(0), vec![left, right[0], right[1]]);
        let shown = panels(&found, &half).unwrap();
        assert_eq!(shown.len(), 2);
        assert!(
            (shown[0].0[0] - 0.1).abs() < 1e-6 && (shown[0].1[0] - 0.8).abs() < 1e-6,
            "{shown:?}"
        );
    }
}
