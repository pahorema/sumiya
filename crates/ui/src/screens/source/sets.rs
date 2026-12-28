//! Keeping the filters of a source under a name.
use super::SourceScreen;
use crate::{
    Ui,
    kit::*,
    overlay::{Dialog, dialog},
};
use rune::TextEdit;
use sumiya_core::text::title_key;
use sumiya_i18n::t;
use sumiya_services::online::FilterSet;

pub struct Name {
    name: TextEdit,
}
impl Name {
    pub fn open(ui: &mut Ui, tx: &mut Tx) {
        ui.overlays().show(Self {
            name: TextEdit::new(""),
        });
        tx.focus_when_shown("filter-set-name", false);
    }
    fn save(ui: &mut Ui, _: &mut Tx) {
        let Some(name) = ui
            .overlays()
            .dialog_mut::<Self>()
            .map(|d| d.name.text.trim().to_owned())
        else {
            return;
        };
        if name.is_empty() {
            return;
        }
        ui.overlays().close_dialog();
        ui.with::<SourceScreen, _>(|s, ui| {
            let Some(form) = &s.form else { return };
            let set = FilterSet::new(
                name.clone(),
                s.query.text.trim().to_owned(),
                form.fields(),
                &form.changes(),
            );
            let mut sets = s.sets.clone();
            // The same name again replaces what was there.
            match sets
                .iter_mut()
                .find(|k| title_key(&k.name) == title_key(&name))
            {
                Some(old) => *old = set,
                None => sets.push(set),
            }
            s.save_sets(ui, sets);
        });
    }
}
impl Dialog for Name {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let empty = self.name.text.trim().is_empty();
        let content = col()
            .w_full()
            .gap(12.)
            .child(
                label(
                    t("filter-set-text"),
                    body(13.5, 450.).lh((20. * frame().text).round()),
                    c.ink2,
                )
                .w_full()
                .wrap(),
            )
            .child(row().w_full().child(field(
                Field {
                    key: "filter-set-name",
                    glyph: None,
                    hint: t("name"),
                    edit: &self.name,
                },
                |ui: &mut Ui| ui.overlays().dialog_mut::<Self>().map(|d| &mut d.name),
                |_, _| {},
                Self::save,
            )));
        let save = button("confirm", t("save"))
            .primary()
            .disabled(empty)
            .on(Self::save);
        if frame().mobile {
            return crate::overlay::form("filter-set", t("filter-set-save"), content, Some(save));
        }
        dialog(
            "filter-set",
            t("filter-set-save"),
            440.,
            content,
            vec![
                button("dismiss", t("cancel")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                save,
            ],
        )
    }
}
