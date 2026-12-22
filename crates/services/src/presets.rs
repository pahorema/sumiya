//! How each kind of work is read when nothing was saved for the title: the reader's own
//! choice, or a sensible one.
use crate::App;
use std::collections::BTreeMap;
use sumiya_core::{ContentKind, Ctl, PreferenceScope, Preferences, Priority, Result};

const KEY: &str = "presets";
/// By code of the kind.
type Saved = BTreeMap<i64, Preferences>;

impl App {
    /// The preferences of every kind, and whether the reader changed them.
    pub async fn reading_presets(&self) -> Result<Vec<(ContentKind, Preferences, bool)>> {
        let db = self.database().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                let saved: Saved = db.get(KEY)?.unwrap_or_default();
                let one = |kind: ContentKind| match saved.get(&kind.code()) {
                    Some(own) => (kind, own.clone().checked(), true),
                    None => (kind, Preferences::preset(kind), false),
                };
                Ok(ContentKind::ALL.iter().copied().map(one).collect())
            })
            .await
    }
    pub(crate) async fn reading_preset(&self, kind: ContentKind) -> Result<Preferences> {
        let all = self.reading_presets().await?;
        Ok(all
            .into_iter()
            .find(|(k, ..)| *k == kind)
            .map_or_else(|| Preferences::preset(kind), |(_, p, _)| p))
    }
    /// Nothing brings back the usual ones.
    pub async fn save_reading_preset(
        &self,
        kind: ContentKind,
        value: Option<Preferences>,
    ) -> Result<()> {
        let db = self.database().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                let mut saved: Saved = db.get(KEY)?.unwrap_or_default();
                match value.map(|p| Preferences { preset: kind, ..p }.checked()) {
                    Some(own) if own != Preferences::preset(kind) => saved.insert(kind.code(), own),
                    _ => saved.remove(&kind.code()),
                };
                if saved.is_empty() {
                    db.forget(KEY)
                } else {
                    db.set(KEY, &saved)
                }
            })
            .await
    }
    /// Preferences saved for every title, which come before those of the kinds.
    pub async fn general_preferences(&self) -> Result<Option<Preferences>> {
        let db = self.database().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                let (value, from) = db.preferences(&[PreferenceScope::Global])?;
                Ok(from.map(|_| value))
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;
    use sumiya_core::Mode;

    #[test]
    fn a_kind_keeps_the_choice_until_it_is_reset() {
        let b = Bench::new(1);
        let of = |kind| b.run(b.app.reading_preset(kind)).unwrap();
        assert_eq!(
            of(ContentKind::Manga),
            Preferences::preset(ContentKind::Manga)
        );
        let own = Preferences {
            layout: Mode::Single,
            gap: 200,
            ..Preferences::preset(ContentKind::Manga)
        };
        b.run(b.app.save_reading_preset(ContentKind::Manga, Some(own)))
            .unwrap();
        assert_eq!(
            (of(ContentKind::Manga).layout, of(ContentKind::Manga).gap),
            (Mode::Single, 64)
        );
        assert_eq!(
            of(ContentKind::Comic),
            Preferences::preset(ContentKind::Comic)
        );
        let changed: Vec<_> = b
            .run(b.app.reading_presets())
            .unwrap()
            .into_iter()
            .filter(|p| p.2)
            .map(|p| p.0)
            .collect();
        assert_eq!(changed, [ContentKind::Manga]);
        b.run(b.app.save_reading_preset(ContentKind::Manga, None))
            .unwrap();
        assert_eq!(
            of(ContentKind::Manga),
            Preferences::preset(ContentKind::Manga)
        );
        assert_eq!(b.run(b.app.general_preferences()).unwrap(), None);
    }
}
