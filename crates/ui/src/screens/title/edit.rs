//! Correcting what is known about a title, or about many at once. What the reader writes
//! stays, whatever the source says later; every field can go back to the source.
use crate::{
    Ui,
    kit::*,
    overlay::{Dialog, dialog, dialog_scroll},
    screens::library::act,
};
use rune::{Image, TextEdit};
use std::{
    collections::HashSet,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};
use sumiya_core::{
    Alias, CancellationToken, Chapter, ContentKind, Ctl, Error, ErrorKind, Manga, MangaId,
    NoticeLevel, PageId, Priority, Publication,
};
use sumiya_i18n::{Named, language_name, t, t_args};
use sumiya_library::{FieldEdit, Library, MangaField};
use sumiya_reader::MAX_PAGE_BYTES;
use sumiya_services::Undo;

/// Languages offered besides the one a title already has.
const LANGUAGES: &[&str] = &[
    "ja", "en", "it", "es", "es-419", "pt", "pt-BR", "fr", "de", "ko", "zh", "zh-Hant", "ru", "pl",
    "tr", "id", "th", "vi", "ar", "uk", "nl", "cs", "hu", "ca", "el", "ro", "sv",
];

/// A title as it was when the window opened.
#[derive(Clone)]
struct Before {
    manga: Manga,
    edited: Vec<MangaField>,
    aliases: Vec<Alias>,
    custom_cover: bool,
}
pub struct Edit {
    before: Arc<[Before]>,
    saving: Option<Arc<()>>,
    title: TextEdit,
    author: TextEdit,
    artist: TextEdit,
    publisher: TextEdit,
    year: TextEdit,
    genres: TextEdit,
    aliases: TextEdit,
    description: TextEdit,
    language: Option<String>,
    publication: Option<Publication>,
    kind: Option<ContentKind>,
    /// Fields whose value was changed here.
    touched: HashSet<MangaField>,
    named: bool,
    /// Fields to give back to the source.
    returned: HashSet<MangaField>,
}

pub fn open(ui: &mut Ui, ids: Vec<MangaId>) {
    if ids.is_empty() {
        return;
    }
    let page = ui.page().key;
    let app = ui.app.clone();
    ui.act(
        async move {
            app.query(move |library| {
                ids.iter()
                    .map(|id| {
                        Ok(Before {
                            manga: library.manga(*id)?,
                            edited: library.edited(*id)?,
                            aliases: if ids.len() == 1 {
                                library.get(*id)?.aliases
                            } else {
                                Vec::new()
                            },
                            custom_cover: library.has_custom_cover(*id)?,
                        })
                    })
                    .collect::<sumiya_core::Result<Vec<_>>>()
            })
            .await
        },
        move |ui, before, tx| {
            if ui.page().key != page {
                return;
            }
            ui.overlays().show(Edit::new(before));
            if !is_mobile() {
                tx.focus_when_shown("edit-title", false);
            }
        },
    );
}

fn shared<T: PartialEq + Clone>(list: &[Before], of: impl Fn(&Manga) -> T) -> Option<T> {
    let first = of(&list.first()?.manga);
    list.iter().all(|b| of(&b.manga) == first).then_some(first)
}
fn split(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in text
        .split([',', ';', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(part)) {
            out.push(part.to_owned());
        }
    }
    out
}

impl Edit {
    fn new(before: Vec<Before>) -> Self {
        let text =
            |of: &dyn Fn(&Manga) -> String| TextEdit::new(shared(&before, of).unwrap_or_default());
        let names: Vec<&str> = before
            .first()
            .map_or(&[][..], |b| &b.aliases)
            .iter()
            .map(|a| a.title.as_str())
            .collect();
        Self {
            title: text(&|m| m.title.clone()),
            author: text(&|m| m.author.clone().unwrap_or_default()),
            artist: text(&|m| m.artist.clone().unwrap_or_default()),
            publisher: text(&|m| m.publisher.clone().unwrap_or_default()),
            year: text(&|m| m.year.map(|y| y.to_string()).unwrap_or_default()),
            genres: text(&|m| m.genres.join(", ")),
            description: text(&|m| m.description.clone().unwrap_or_default()),
            aliases: TextEdit::new(names.join("\n")),
            language: shared(&before, |m| m.language.clone()).flatten(),
            publication: shared(&before, |m| m.publication),
            kind: shared(&before, |m| m.kind),
            touched: HashSet::new(),
            named: false,
            returned: HashSet::new(),
            before: before.into(),
            saving: None,
        }
    }
    fn many(&self) -> bool {
        self.before.len() > 1
    }
    fn value(&self, field: MangaField) -> FieldEdit {
        let some = |e: &TextEdit| Some(e.text.trim().to_owned()).filter(|s| !s.is_empty());
        match field {
            MangaField::Title => FieldEdit::Title(self.title.text.trim().to_owned()),
            MangaField::Author => FieldEdit::Author(some(&self.author)),
            MangaField::Artist => FieldEdit::Artist(some(&self.artist)),
            MangaField::Publisher => FieldEdit::Publisher(some(&self.publisher)),
            MangaField::Description => FieldEdit::Description(some(&self.description)),
            MangaField::Genres => FieldEdit::Genres(split(&self.genres.text)),
            MangaField::Year => FieldEdit::Year(self.year.text.trim().parse().ok()),
            MangaField::Language => FieldEdit::Language(self.language.clone()),
            MangaField::Publication => FieldEdit::Publication(self.publication.unwrap_or_default()),
            MangaField::Kind => FieldEdit::Kind(self.kind.unwrap_or_default()),
        }
    }
    /// What would be written; nothing when a field cannot be read.
    fn edits(&self) -> Option<Vec<FieldEdit>> {
        if !self.many()
            && self.title.text.trim().is_empty()
            && !self.returned.contains(&MangaField::Title)
        {
            return None;
        }
        let year = self.year.text.trim();
        if !year.is_empty()
            && !year
                .parse::<i32>()
                .is_ok_and(|y| (1000..=2200).contains(&y))
        {
            return None;
        }
        let fields = MangaField::ALL
            .iter()
            .filter(|f| self.touched.contains(f) && !self.returned.contains(f));
        Some(fields.map(|f| self.value(*f)).collect())
    }
    /// Is the value of this field the reader's own?
    fn own(&self, field: MangaField) -> bool {
        !self.returned.contains(&field)
            && (self.touched.contains(&field)
                || self.before.iter().any(|b| b.edited.contains(&field)))
    }
    fn text_of(&mut self, field: MangaField) -> &mut TextEdit {
        match field {
            MangaField::Author => &mut self.author,
            MangaField::Artist => &mut self.artist,
            MangaField::Publisher => &mut self.publisher,
            MangaField::Year => &mut self.year,
            MangaField::Genres => &mut self.genres,
            MangaField::Description => &mut self.description,
            _ => &mut self.title,
        }
    }
}
fn dialog_of(ui: &mut Ui, f: impl FnOnce(&mut Edit)) {
    if let Some(d) = ui.overlays().dialog_mut::<Edit>() {
        f(d);
    }
}
fn touch(ui: &mut Ui, field: MangaField) {
    dialog_of(ui, |d| {
        d.touched.insert(field);
        d.returned.remove(&field);
    });
}

fn save(ui: &mut Ui) {
    let Some(d) = ui.overlays().dialog_mut::<Edit>() else {
        return;
    };
    if d.saving.is_some() {
        return;
    }
    let Some(edits) = d.edits() else { return };
    let returned: Vec<MangaField> = d.returned.iter().copied().collect();
    let names = d.named.then(|| {
        d.aliases
            .text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|title| {
                // A name that was there keeps its language.
                let old = d.before[0].aliases.iter().find(|a| a.title == title);
                old.cloned().unwrap_or(Alias {
                    title: title.to_owned(),
                    language: None,
                })
            })
            .collect::<Vec<_>>()
    });
    if edits.is_empty() && returned.is_empty() && names.is_none() {
        ui.overlays().close_dialog();
        return;
    }
    let save = Arc::new(());
    d.saving = Some(save.clone());
    let before = d.before.clone();
    let app = ui.app.clone();
    ui.work(
        &CancellationToken::new(),
        async move {
            app.query(move |library| write(library, before, edits, returned, names))
                .await
        },
        move |ui, result, _| {
            if let Some(d) = ui.overlays().dialog_mut::<Edit>()
                && d.saving.as_ref().is_some_and(|s| Arc::ptr_eq(s, &save))
            {
                d.saving = None;
                if matches!(result, Ok((_, _, None))) {
                    ui.overlays().close_dialog();
                }
            }
            match result {
                Ok((count, undo, failure)) => {
                    act::done(
                        ui,
                        t_args("notice-titles-changed", &[("count", &count.to_string())]),
                        undo,
                    );
                    if let Some(e) = failure {
                        ui.report(&e);
                    }
                }
                Err(e) => ui.report(&e),
            }
        },
    );
}

/// Each operation commits separately. Even the last title can be partly changed.
fn write(
    library: &Library,
    before: Arc<[Before]>,
    edits: Vec<FieldEdit>,
    returned: Vec<MangaField>,
    names: Option<Vec<Alias>>,
) -> sumiya_core::Result<(usize, Undo, Option<Error>)> {
    let fields: Vec<_> = edits
        .iter()
        .map(FieldEdit::field)
        .chain(returned.iter().copied())
        .collect();
    let mut count = 0;
    let mut last_fields = 0;
    let mut renamed = 0;
    let result = before.iter().enumerate().try_for_each(|(i, b)| {
        if !edits.is_empty() {
            library.edit(b.manga.id, edits.clone())?;
            count = i + 1;
            last_fields = edits.len();
        }
        if !returned.is_empty() {
            library.reset(b.manga.id, &returned)?;
            count = i + 1;
            last_fields = fields.len();
        }
        if let Some(names) = &names {
            library.set_aliases(b.manga.id, names)?;
            count = i + 1;
            renamed = count;
        }
        Ok(())
    });
    let failure = match result {
        Err(e) if count == 0 => return Err(e),
        other => other.err(),
    };
    let undo = Undo::new(move |library| {
        for (i, b) in before[..count].iter().enumerate() {
            let written = if i + 1 == count {
                &fields[..last_fields]
            } else {
                &fields[..]
            };
            let (mine, theirs): (Vec<MangaField>, Vec<MangaField>) =
                written.iter().partition(|f| b.edited.contains(f));
            if !mine.is_empty() {
                library.edit(
                    b.manga.id,
                    mine.iter()
                        .map(|f| FieldEdit::current(&b.manga, *f))
                        .collect(),
                )?;
            }
            if !theirs.is_empty() {
                library.reset(b.manga.id, &theirs)?;
            }
            if i < renamed {
                library.set_aliases(b.manga.id, &b.aliases)?;
            }
        }
        Ok(())
    });
    Ok((count, undo, failure))
}

impl Dialog for Edit {
    fn dismiss(&mut self, ui: &mut Ui) -> bool {
        self.saving.is_none()
            && ui.discard_changes(
                self.named || !self.touched.is_empty() || !self.returned.is_empty(),
            )
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let many = self.many();
        let wide = !frame().mobile && frame().w >= 720.;
        let named = |field: MangaField, name: &'static str, control: El| {
            let mut head = row()
                .w_full()
                .h(22.)
                .gap(6.)
                .center_y()
                .child(label(t(name), body(12.5, 580.), c.ink2).grow(1.));
            if self.own(field) {
                head = head.child(
                    row()
                        .key(format!("return-{}", field.as_str()))
                        .role("button")
                        .label(format!("{}: {}", t(name), t("title-edit-reset-field")))
                        .help(t("title-edit-reset-field"))
                        .focusable(true)
                        .size(22., 22.)
                        .center()
                        .radius(3.)
                        .hover(c.hover)
                        .cursor(Cursor::Pointer)
                        .child(icon(&icons::RESTORE, 13.).color(c.accent_ink))
                        .on_press(move |ui: &mut Ui| {
                            dialog_of(ui, |d| {
                                d.returned.insert(field);
                                d.touched.remove(&field);
                            });
                        }),
                );
            }
            let control = if self.returned.contains(&field) {
                row()
                    .key(format!("returned-{}", field.as_str()))
                    .role("button")
                    .label(t("title-edit-returned"))
                    .focusable(true)
                    .w_full()
                    .h((34. * frame().text).round())
                    .px(10.)
                    .center_y()
                    .radius(4.)
                    .border(1., c.line)
                    .border_dash(5., 4.)
                    .cursor(Cursor::Pointer)
                    .child(label(t("title-edit-returned"), body(13., 450.), c.ink3).truncate())
                    .on_press(move |ui: &mut Ui| {
                        dialog_of(ui, |d| {
                            d.returned.remove(&field);
                        })
                    })
            } else {
                control
            };
            col().w_full().gap(4.).child(head).child(control)
        };
        let line = |field_: MangaField,
                    name: &'static str,
                    key: &'static str,
                    edit: &TextEdit,
                    hint: Option<&'static str>| {
            let hint = if many && edit.text.is_empty() {
                t("title-edit-various")
            } else {
                t(hint.unwrap_or(name))
            };
            named(
                field_,
                name,
                row().w_full().child(field(
                    Field {
                        key,
                        glyph: None,
                        hint,
                        edit,
                    },
                    move |ui: &mut Ui| {
                        ui.overlays()
                            .dialog_mut::<Self>()
                            .map(|d| d.text_of(field_))
                    },
                    move |ui, _| touch(ui, field_),
                    |ui, _| save(ui),
                )),
            )
        };
        let pair = |a: El, b: El| {
            if wide {
                row()
                    .w_full()
                    .gap(14.)
                    .items_start()
                    .child(a.grow(1.).shrink().w_frac(0.5))
                    .child(b.grow(1.).shrink().w_frac(0.5))
            } else {
                col().w_full().gap(12.).child(a).child(b)
            }
        };
        // Inside a dialog a list as wide as its column needs to know how wide that is.
        let half = if frame().mobile {
            frame().w - 32.
        } else if wide {
            ((frame().w - 32.).min(760.) - 56. - if many { 0. } else { 172. } - 14.) / 2.
        } else {
            (frame().w - 32.).min(760.) - 56.
        }
        .floor();

        let publications = Publication::CHOICES;
        let kinds = ContentKind::CHOICES;
        let mut codes: Vec<String> = LANGUAGES.iter().map(|l| (*l).to_owned()).collect();
        if let Some(own) = self.language.clone().filter(|l| !codes.contains(l)) {
            codes.insert(0, own);
        }
        let language = self
            .language
            .as_ref()
            .and_then(|l| codes.iter().position(|c| c == l))
            .map(|i| i + 1);
        let mut languages: Vec<Cow<'static, str>> = vec![t("unknown")];
        languages.extend(codes.iter().map(|code| Cow::Owned(language_name(code))));
        let known = language
            .or((!many || shared(&self.before, |m| m.language.clone()).is_some()).then_some(0));

        let mut form = col().w_full().gap(12.);
        if !many {
            form = form.child(line(
                MangaField::Title,
                "title",
                "edit-title",
                &self.title,
                None,
            ));
        }
        form = form
            .child(pair(
                line(
                    MangaField::Author,
                    "author",
                    "edit-author",
                    &self.author,
                    None,
                ),
                line(
                    MangaField::Artist,
                    "artist",
                    "edit-artist",
                    &self.artist,
                    None,
                ),
            ))
            .child(line(
                MangaField::Genres,
                "title-genres",
                "edit-genres",
                &self.genres,
                Some("title-genres-hint"),
            ))
            .child(pair(
                named(
                    MangaField::Publication,
                    "title-publication",
                    select(
                        ui,
                        "edit-publication",
                        t("title-publication"),
                        publications.iter().map(|v| v.name()).collect(),
                        self.publication
                            .and_then(|v| publications.iter().position(|o| *o == v)),
                        half,
                        move |ui, i| {
                            dialog_of(ui, |d| d.publication = Some(publications[i]));
                            touch(ui, MangaField::Publication);
                        },
                    ),
                ),
                named(
                    MangaField::Kind,
                    "title-kind",
                    select(
                        ui,
                        "edit-kind",
                        t("title-kind"),
                        kinds.iter().map(|v| v.name()).collect(),
                        self.kind.and_then(|v| kinds.iter().position(|o| *o == v)),
                        half,
                        move |ui, i| {
                            dialog_of(ui, |d| d.kind = Some(kinds[i]));
                            touch(ui, MangaField::Kind);
                        },
                    ),
                ),
            ))
            .child(pair(
                named(
                    MangaField::Language,
                    "language",
                    select(
                        ui,
                        "edit-language",
                        t("language"),
                        languages,
                        known,
                        half,
                        move |ui, i| {
                            let value = i.checked_sub(1).map(|i| codes[i].clone());
                            dialog_of(ui, |d| d.language = value);
                            touch(ui, MangaField::Language);
                        },
                    ),
                ),
                line(
                    MangaField::Year,
                    "title-year",
                    "edit-year",
                    &self.year,
                    None,
                ),
            ))
            .child(line(
                MangaField::Publisher,
                "title-publisher",
                "edit-publisher",
                &self.publisher,
                None,
            ));
        if !many {
            form = form
                .child(named(
                    MangaField::Description,
                    "title-synopsis",
                    area(
                        Field {
                            key: "edit-description",
                            glyph: None,
                            hint: t("title-synopsis"),
                            edit: &self.description,
                        },
                        120.,
                        |ui: &mut Ui| {
                            ui.overlays()
                                .dialog_mut::<Self>()
                                .map(|d| &mut d.description)
                        },
                        |ui, _| touch(ui, MangaField::Description),
                    ),
                ))
                .child(
                    col()
                        .w_full()
                        .gap(4.)
                        .child(label(t("title-aliases"), body(12.5, 580.), c.ink2))
                        .child(area(
                            Field {
                                key: "edit-aliases",
                                glyph: None,
                                hint: t("title-aliases-hint"),
                                edit: &self.aliases,
                            },
                            64.,
                            |ui: &mut Ui| {
                                ui.overlays().dialog_mut::<Self>().map(|d| &mut d.aliases)
                            },
                            |ui, _| dialog_of(ui, |d| d.named = true),
                        )),
                );
        }
        let content = match self.before.first().filter(|_| !many) {
            Some(b) => {
                let art = cover_part(ui, b);
                if wide {
                    row()
                        .w_full()
                        .gap(24.)
                        .items_start()
                        .child(art.w(148.))
                        .child(form.grow(1.).shrink().min_w(0.))
                } else {
                    col().w_full().gap(18.).child(art).child(form)
                }
            }
            None => form,
        };
        let saving = self.saving.is_some();
        let content = if saving { content.inert() } else { content };
        let title = if many {
            t_args(
                "title-edit-many",
                &[("count", &self.before.len().to_string())],
            )
            .into()
        } else {
            t("title-edit")
        };
        let submit = button("confirm", t("save"))
            .primary()
            .busy(saving)
            .disabled(saving || self.edits().is_none())
            .on(|ui, _| save(ui));
        if frame().mobile {
            return crate::overlay::form("edit-title-dialog", title, content, Some(submit));
        }
        dialog(
            "edit-title-dialog",
            title,
            760.,
            col()
                .w_full()
                .shrink()
                .min_h(0.)
                .gap(12.)
                .child(
                    label(t("title-edit-hint"), body(12.5, 450.), c.ink3)
                        .w_full()
                        .wrap(),
                )
                .child(dialog_scroll("edit-form", content.pr(12.))),
            vec![
                button("dismiss", t("cancel")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                submit,
            ],
        )
    }
}

fn cover_part(ui: &Ui, b: &Before) -> El {
    let id = b.manga.id;
    if frame().mobile {
        let key = "cover-change";
        if ui.window().overlays.is_open(key) {
            use crate::overlay::Item;
            let mut items = vec![
                Item::new("cover-file", t("title-cover-file"), move |ui, tx| {
                    from_file(ui, tx, id)
                })
                .glyph(&icons::FILE),
                Item::new("cover-paste", t("title-cover-paste"), move |ui, tx| {
                    from_clipboard(ui, tx, id)
                })
                .glyph(&icons::COPY),
                Item::new("cover-page", t("title-cover-page"), move |ui, tx| {
                    PageCover::open(ui, tx, id)
                })
                .glyph(&icons::PAGE_SINGLE),
            ];
            if b.custom_cover {
                items.push(
                    Item::new("cover-reset", t("title-cover-reset"), move |ui, tx| {
                        reset_cover(ui, tx, id)
                    })
                    .glyph(&icons::RESTORE),
                );
            }
            crate::overlay::menu(ui, key, Align::Start, items);
        }
        return row()
            .w_full()
            .gap(16.)
            .center_y()
            .child(cover(
                ui.covers.get(id, b.manga.cover_revision, 60.),
                &b.manga.title,
                60.,
                90.,
            ))
            .child(
                button(key, t("title-cover-change"))
                    .glyph(&icons::EDIT)
                    .on(move |ui, _| ui.overlays().toggle(key)),
            );
    }
    let entry = |key: &'static str,
                 glyph: &'static Icon,
                 title: &'static str,
                 run: fn(&mut Ui, &mut Tx, MangaId)| {
        button(key, t(title))
            .quiet()
            .glyph(glyph)
            .on(move |ui, tx| run(ui, tx, id))
    };
    let mut actions = col()
        .gap(2.)
        .items_start()
        .child(entry(
            "cover-file",
            &icons::FILE,
            "title-cover-file",
            from_file,
        ))
        .child(entry(
            "cover-paste",
            &icons::COPY,
            "title-cover-paste",
            from_clipboard,
        ))
        .child(entry(
            "cover-page",
            &icons::PAGE_SINGLE,
            "title-cover-page",
            PageCover::open,
        ));
    if b.custom_cover {
        actions = actions.child(entry(
            "cover-reset",
            &icons::RESTORE,
            "title-cover-reset",
            reset_cover,
        ));
    }
    let face = cover(
        ui.covers.get(id, b.manga.cover_revision, 148.),
        &b.manga.title,
        148.,
        222.,
    );
    if frame().w >= 720. {
        col().gap(10.).child(face).child(actions.ml(-11.))
    } else {
        row().w_full().gap(16.).child(face).child(actions)
    }
}
fn reset_cover(ui: &mut Ui, _: &mut Tx, id: MangaId) {
    let app = ui.app.clone();
    ui.act(
        async move { app.reset_cover(id).await },
        move |ui, (), _| refreshed(ui, id),
    );
}
/// The cover changed on disk: show the new one here too.
fn refreshed(ui: &mut Ui, id: MangaId) {
    let app = ui.app.clone();
    ui.act(
        async move {
            app.query(move |library| {
                Ok((
                    library.manga(id)?.cover_revision,
                    library.has_custom_cover(id)?,
                ))
            })
            .await
        },
        move |ui, (revision, custom), _| {
            dialog_of(ui, |d| {
                if d.before.first().is_some_and(|b| b.manga.id == id)
                    && let Some(b) = Arc::make_mut(&mut d.before).first_mut()
                {
                    b.manga.cover_revision = revision;
                    b.custom_cover = custom;
                }
            });
        },
    );
}
fn use_cover(
    ui: &mut Ui,
    id: MangaId,
    bytes: impl Future<Output = sumiya_core::Result<Vec<u8>>> + Send + 'static,
) {
    let app = ui.app.clone();
    ui.act(
        async move {
            let bytes = bytes.await?;
            app.set_cover(id, bytes).await
        },
        move |ui, (), _| {
            ui.overlays()
                .toast(NoticeLevel::Success, t("notice-cover-changed"));
            refreshed(ui, id);
        },
    );
}
fn read_cover(path: &Path) -> sumiya_core::Result<Vec<u8>> {
    let (file, meta) = sumiya_files::open(path)?;
    let too_large = |size: u64| {
        Error::new(ErrorKind::Invalid, format!("a cover of {size} bytes"))
            .key("error-page-too-large")
            .arg("mib", size >> 20)
    };
    if meta.size > MAX_PAGE_BYTES {
        return Err(too_large(meta.size));
    }
    let mut bytes = Vec::with_capacity(meta.size as usize + 1);
    file.take(MAX_PAGE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PAGE_BYTES {
        return Err(too_large(bytes.len() as u64));
    }
    Ok(bytes)
}
fn from_path(ui: &mut Ui, id: MangaId, path: PathBuf, picked: bool) {
    let exec = ui.app.exec().clone();
    use_cover(ui, id, async move {
        exec.disk(&Ctl::new(Priority::Visible), move || {
            let result = read_cover(&path);
            if picked && let Err(e) = crate::system::release(&path) {
                tracing::warn!("releasing cover document: {e:#}");
            }
            result
        })
        .await
    });
}
fn from_file(ui: &mut Ui, tx: &mut Tx, id: MangaId) {
    let options = crate::files::options("title-cover-change").filter(
        t("comic-files"),
        &[
            "jpg", "jpeg", "png", "webp", "gif", "bmp", "avif", "jxl", "heic",
        ],
    );
    crate::system::ask_file(ui, tx, options, move |ui, path, _| {
        from_path(ui, id, path, true);
    });
}
fn from_clipboard(_: &mut Ui, tx: &mut Tx, id: MangaId) {
    tx.read_clipboard(move |ui: &mut Ui, content, _| {
        if let Some(image) = content.image() {
            let png = image.png().to_vec();
            use_cover(ui, id, async move { Ok(png) });
        } else if let [path, ..] = content.files() {
            from_path(ui, id, path.clone(), false);
        } else {
            ui.overlays()
                .toast(NoticeLevel::Warning, t("notice-no-image-copied"));
        }
    });
}

/// Choosing a page as the cover.
struct PageCover {
    id: MangaId,
    chapters: Vec<Chapter>,
    chapter: usize,
    page: u32,
    /// The page on show, once it has arrived.
    shown: Option<(PageId, Option<Image>)>,
}
impl PageCover {
    fn open(ui: &mut Ui, _: &mut Tx, id: MangaId) {
        let app = ui.app.clone();
        ui.act(
            async move {
                app.query(move |library| {
                    let mut list = library.chapters(id)?;
                    list.retain(|c| c.offline || c.pages.is_some());
                    list.reverse();
                    Ok(list)
                })
                .await
            },
            move |ui, chapters, _| {
                if chapters.is_empty() {
                    ui.overlays()
                        .toast(NoticeLevel::Info, t("title-cover-no-pages"));
                    return;
                }
                ui.overlays().show(Self {
                    id,
                    chapters,
                    chapter: 0,
                    page: 0,
                    shown: None,
                });
                look(ui);
            },
        );
    }
    fn at(&self) -> PageId {
        PageId::new(self.chapters[self.chapter].id, self.page)
    }
}
/// Load the page on show, a little smaller than it is.
fn look(ui: &mut Ui) {
    let Some(at) = ui.overlays().dialog_mut::<PageCover>().map(|d| d.at()) else {
        return;
    };
    let app = ui.app.clone();
    let scope = ui.page().scope.clone();
    let ctl = Ctl::new(Priority::Visible).cancel_with(scope.clone());
    ui.work(
        &scope,
        async move { app.page_thumbnail(at, 720, &ctl).await },
        move |ui, result, _| {
            let image = result.ok().map(|picture| ui.covers.image(picture));
            if let Some(d) = ui.overlays().dialog_mut::<PageCover>()
                && d.at() == at
            {
                d.shown = Some((at, image));
            }
        },
    );
}
impl Dialog for PageCover {
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let here = self.shown.as_ref().filter(|(at, _)| *at == self.at());
        let mut stage = el().w(260.).h(390.).radius(3.).fill(c.bg).center();
        stage = match here {
            Some((_, Some(image))) => stage.child(
                el().key("page-look")
                    .absolute(0., 0.)
                    .size(260., 390.)
                    .pixels_fit(image.pixels(), rune::SurfaceFit::Fill)
                    .radius(3.),
            ),
            Some((_, None)) => {
                stage.child(label(t("page-not-available"), body(12.5, 480.), c.ink3))
            }
            None => stage.child(spinner(22., c.ink3)),
        };
        let pages = self.chapters[self.chapter].pages.unwrap_or(1).max(1);
        let step = |by: i64| {
            move |ui: &mut Ui| {
                if let Some(d) = ui.overlays().dialog_mut::<Self>() {
                    d.page = (i64::from(d.page) + by).max(0) as u32;
                }
                look(ui);
            }
        };
        let id = self.id;
        let at = self.at();
        dialog(
            "page-cover",
            t("title-cover-page"),
            440.,
            col()
                .w_full()
                .gap(14.)
                .items_center()
                .child(select(
                    ui,
                    "page-cover-chapter",
                    t("chapter"),
                    self.chapters
                        .iter()
                        .map(|c| super::name_of(c).into())
                        .collect(),
                    Some(self.chapter),
                    260.,
                    |ui, i| {
                        if let Some(d) = ui.overlays().dialog_mut::<Self>() {
                            d.chapter = i;
                            d.page = 0;
                        }
                        look(ui);
                    },
                ))
                .child(stage)
                .child(stepper(
                    "page-cover-page",
                    t("page"),
                    t_args(
                        "of-total",
                        &[
                            ("done", &(self.page + 1).to_string()),
                            ("total", &pages.to_string()),
                        ],
                    ),
                    (self.page > 0).then(|| step(-1)),
                    (self.page + 1 < pages).then(|| step(1)),
                )),
            vec![
                button("dismiss", t("cancel")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                button("confirm", t("title-cover-use"))
                    .primary()
                    .disabled(!matches!(here, Some((_, Some(_)))))
                    .on(move |ui, _| {
                        ui.overlays().close_dialog();
                        let app = ui.app.clone();
                        use_cover(ui, id, async move { app.page_bytes(at).await });
                    }),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::screens::testing::{book, until};

    #[test]
    fn a_failed_save_keeps_the_correction_in_the_editor() {
        crate::test_window(crate::Route::Library, |window| {
            let id = book(&window.state.app, "Spring");
            open(&mut window.state, vec![id]);
            until(window, "editor", |w| {
                w.state.window().overlays.dialog::<Edit>().is_some()
            });
            window.state.app.library().delete_titles(&[id]).unwrap();
            dialog_of(&mut window.state, |d| {
                d.title = TextEdit::new("Late spring");
                d.touched.insert(MangaField::Title);
            });
            save(&mut window.state);
            until(window, "editable", |w| {
                w.state
                    .window()
                    .overlays
                    .dialog::<Edit>()
                    .is_none_or(|d| d.saving.is_none())
            });
            let editor = window.state.window().overlays.dialog::<Edit>().unwrap();
            assert_eq!(editor.title.text, "Late spring");
            assert_eq!(
                editor.edits(),
                Some(vec![FieldEdit::Title("Late spring".into())])
            );
        });
    }

    #[test]
    fn a_partial_save_can_be_undone_without_the_missing_title() {
        crate::test_window(crate::Route::Library, |window| {
            let app = &window.state.app;
            let first = book(app, "Spring");
            let second = book(app, "Autumn");
            let library = app.library();
            let titles: Vec<_> = [first, second]
                .into_iter()
                .map(|id| Before {
                    manga: library.manga(id).unwrap(),
                    ..before("", None, &[])
                })
                .collect();
            library.delete_titles(&[second]).unwrap();
            let (count, undo, failure) = write(
                library,
                titles.into(),
                vec![FieldEdit::Year(Some(2000))],
                Vec::new(),
                None,
            )
            .unwrap();
            assert!(failure.is_some());
            assert_eq!(count, 1);
            assert_eq!(library.manga(first).unwrap().year, Some(2000));
            app.exec().block_on(app.undo(undo)).unwrap();
            assert_eq!(library.manga(first).unwrap().year, None);
            assert!(library.edited(first).unwrap().is_empty());
        });
    }

    #[test]
    fn covers_larger_than_one_page_are_rejected_before_decoding() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(MAX_PAGE_BYTES + 1).unwrap();
        let error = read_cover(file.path()).unwrap_err();
        assert_eq!(error.message_key(), "error-page-too-large");
    }

    fn before(title: &str, author: Option<&str>, edited: &[MangaField]) -> Before {
        Before {
            manga: Manga {
                title: title.into(),
                author: author.map(str::to_owned),
                ..Manga::default()
            },
            edited: edited.to_vec(),
            aliases: vec![Alias {
                title: "Other".into(),
                language: Some("en".into()),
            }],
            custom_cover: false,
        }
    }
    #[test]
    fn only_what_was_touched_is_written() {
        let mut d = Edit::new(vec![before("One", Some("Anna"), &[MangaField::Author])]);
        assert_eq!(d.edits(), Some(vec![]));
        assert!(d.own(MangaField::Author) && !d.own(MangaField::Title));
        d.genres = TextEdit::new("Drama, horror;; Horror\nSlice of Life, ");
        d.touched.insert(MangaField::Genres);
        assert_eq!(
            d.edits(),
            Some(vec![FieldEdit::Genres(vec![
                "Drama".into(),
                "horror".into(),
                "Slice of Life".into()
            ])])
        );
        d.returned.insert(MangaField::Genres);
        assert_eq!(d.edits(), Some(vec![]));
        d.year = TextEdit::new("19x");
        assert_eq!(d.edits(), None);
        d.year = TextEdit::new("1999");
        d.title = TextEdit::new("  ");
        assert_eq!(d.edits(), None);
    }
    #[test]
    fn many_titles_show_only_what_they_share() {
        let d = Edit::new(vec![
            before("One", Some("Anna"), &[]),
            before("Two", Some("Anna"), &[]),
        ]);
        assert!(d.many() && d.title.text.is_empty());
        assert_eq!(d.author.text, "Anna");
        assert_eq!(d.edits(), Some(vec![]));
    }
}
