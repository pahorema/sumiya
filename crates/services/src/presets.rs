//! How each kind of work is read when nothing was saved for the title: the reader's own
//! choice, or a sensible one.
use crate::App;
use std::{collections::BTreeMap, sync::PoisonError};
use sumiya_core::{
    ContentKind, Context, Ctl, ErrorKind, PreferenceScope, Preferences, Priority, Result,
};
use sumiya_database::Database;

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
    /// Take a place in line when the reader moves the control, not when the
    /// runtime first polls the answer. A reset waits for earlier edits too.
    fn write_preferences(
        &self,
        write: impl FnOnce(&Database) -> Result<()> + Send + 'static,
    ) -> impl Future<Output = Result<()>> + Send + 'static {
        let (done, turn) = tokio::sync::oneshot::channel();
        let previous = self
            .0
            .preferences
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(turn);
        let db = self.database().clone();
        let exec = self.exec().clone();
        let task = self.exec().vital(async move {
            if let Some(wait) = previous {
                let _ = wait.await;
            }
            let result = exec
                .disk(&Ctl::new(Priority::Visible), move || write(&db))
                .await;
            let _ = done.send(());
            result
        });
        async move {
            task.await
                .or_kind(ErrorKind::Internal, "saving preferences")?
        }
    }

    pub fn save_preferences(
        &self,
        scope: PreferenceScope,
        value: Preferences,
    ) -> impl Future<Output = Result<()>> + Send + 'static {
        self.write_preferences(move |db| db.save_preferences(scope, &value))
    }
    pub fn forget_preferences(
        &self,
        scope: PreferenceScope,
    ) -> impl Future<Output = Result<()>> + Send + 'static {
        self.write_preferences(move |db| db.forget_preferences(scope))
    }
    /// Nothing brings back the usual ones.
    pub fn save_reading_preset(
        &self,
        kind: ContentKind,
        value: Option<Preferences>,
    ) -> impl Future<Output = Result<()>> + Send + 'static {
        self.write_preferences(move |db| {
            db.change_setting(KEY, |saved: &mut Saved| {
                match value.map(|p| Preferences { preset: kind, ..p }.checked()) {
                    Some(own) => {
                        saved.insert(kind.code(), own);
                        true
                    }
                    None => saved.remove(&kind.code()).is_some(),
                }
            })
        })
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
    fn the_last_slider_position_wins_even_when_the_answers_are_taken_backwards() {
        let b = Bench::new(0);
        let save = |gap| {
            b.app.save_preferences(
                PreferenceScope::Global,
                Preferences {
                    gap,
                    ..Preferences::default()
                },
            )
        };
        let first = save(15);
        let last = save(21);
        b.run(last).unwrap();
        b.run(first).unwrap();
        assert_eq!(b.run(b.app.general_preferences()).unwrap().unwrap().gap, 21);

        let pending = save(9);
        b.run(b.app.forget_preferences(PreferenceScope::Global))
            .unwrap();
        b.run(pending).unwrap();
        assert_eq!(b.run(b.app.general_preferences()).unwrap(), None);
        b.app.shutdown();
    }

    #[test]
    fn editing_two_kinds_keeps_the_last_choice_for_each() {
        let b = Bench::new(0);
        let save = |kind, gap| {
            let prefs = Preferences {
                gap,
                ..Preferences::preset(kind)
            };
            b.app.save_reading_preset(kind, Some(prefs))
        };
        let first = save(ContentKind::Manga, 19);
        let other = save(ContentKind::Comic, 21);
        let last = save(ContentKind::Manga, 23);
        b.run(last).unwrap();
        b.run(other).unwrap();
        b.run(first).unwrap();
        let gap = |kind| b.run(b.app.reading_preset(kind)).unwrap().gap;
        assert_eq!((gap(ContentKind::Manga), gap(ContentKind::Comic)), (23, 21));
        b.app.shutdown();
    }

    #[test]
    fn choosing_the_usual_layout_here_is_not_a_reset_on_another_device() {
        let b = Bench::new(0);
        let kind = ContentKind::Manga;
        let usual = Preferences::preset(kind);
        let chosen = || {
            b.run(b.app.reading_presets())
                .unwrap()
                .into_iter()
                .find(|(k, ..)| *k == kind)
                .unwrap()
        };
        b.run(b.app.save_reading_preset(kind, Some(usual.clone())))
            .unwrap();
        assert_eq!(chosen(), (kind, usual.clone(), true));
        b.run(b.app.save_reading_preset(kind, None)).unwrap();
        assert_eq!(chosen(), (kind, usual, false));
        b.app.shutdown();
    }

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
