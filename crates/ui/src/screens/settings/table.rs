//! Every setting: where it is, what sets it, and how it goes back to where it started.
use super::{controls::*, graphics, look, own::Own};
use crate::{Ui, kit::*, screens::feed};
use sumiya_core::{
    AiSettings, AutoMode, DownloadSettings, GroupBy, LibraryView, Noise, PageFormat, Profile,
    Provider, Settings, SortKey, Theme,
};
use sumiya_i18n::{Named, bytes, language_name, number, t, t_args};
use sumiya_services::Language;

pub struct Row {
    /// Section and field, as in the saved settings.
    pub id: &'static str,
    pub control: fn(&Ui) -> El,
    pub when: fn(&Ui) -> bool,
    pub changed: fn(&Settings, &Settings) -> bool,
    pub reset: fn(&mut Settings, &Settings),
}
pub enum Part {
    /// A heading over the rows that follow, by message.
    Title(&'static str),
    Row(Row),
    /// Something with a shape of its own.
    Own(Own),
}

impl Part {
    pub(super) fn changed(&self, s: &Settings, usual: &Settings) -> bool {
        match self {
            Self::Row(r) => (r.changed)(s, usual),
            Self::Own(own) => own.changed(s, usual),
            Self::Title(_) => false,
        }
    }
    pub(super) fn reset(&self, s: &mut Settings, to: &Settings) {
        match self {
            Self::Row(r) => (r.reset)(s, to),
            Self::Own(own) => own.reset(s, to),
            Self::Title(_) => {}
        }
    }
}

macro_rules! row {
    ($section:ident . $field:ident, $control:expr) => {
        row!($section.$field, $control, |_| true)
    };
    ($section:ident . $field:ident, $control:expr, $when:expr) => {
        Part::Row(Row {
            id: concat!(stringify!($section), ".", stringify!($field)),
            control: $control,
            when: $when,
            changed: |s, usual| s.$section.$field != usual.$section.$field,
            reset: |s, usual| s.$section.$field = usual.$section.$field.clone(),
        })
    };
}
/// A switch.
macro_rules! flag {
    ($section:ident . $field:ident) => {
        flag!($section.$field, |_| true)
    };
    ($section:ident . $field:ident, $when:expr) => {
        row!(
            $section.$field,
            |ui| flag(
                concat!(stringify!($section), ".", stringify!($field)),
                ui.settings().$section.$field,
                |s, on| s.$section.$field = on
            ),
            $when
        )
    };
}
/// One of the values of a type that names them.
macro_rules! choice {
    ($section:ident . $field:ident) => {
        choice!($section.$field, |_| true)
    };
    ($section:ident . $field:ident, $when:expr) => {
        row!(
            $section.$field,
            |ui| choice(
                ui,
                concat!(stringify!($section), ".", stringify!($field)),
                ui.settings().$section.$field,
                |s, v| s.$section.$field = v
            ),
            $when
        )
    };
}

fn plain(n: u32) -> String {
    number(n.into())
}
fn or_auto(n: u32) -> String {
    if n == 0 {
        t("auto").into_owned()
    } else {
        plain(n)
    }
}
fn days(n: Option<u16>) -> String {
    n.map_or_else(
        || t("never").into_owned(),
        |n| t_args("days-count", &[("count", &n.to_string())]),
    )
}
fn times(v: f32) -> String {
    format!("{}×", number((f64::from(v) * 100.).round() / 100.))
}
fn percent_of(v: f32) -> String {
    sumiya_i18n::percent(v)
}
/// How much a format of saved pages may lose. `usual` is where the slider rests.
fn quality(id: &str, now: u8, usual: u8, set: fn(&mut Settings, f32)) -> El {
    let range = Range {
        min: DownloadSettings::LOWEST_QUALITY.into(),
        max: 100.,
        step: 5.,
        neutral: usual.into(),
    };
    slide(id, now.into(), range, |v| plain(v as u32), set)
}
fn saved_as(ui: &Ui, format: PageFormat) -> bool {
    ui.settings().downloads.format == format
}
fn seconds(n: u32) -> String {
    t_args("duration-seconds", &[("count", &plain(n))])
}
fn minutes(n: u32) -> String {
    t_args("duration-minutes", &[("count", &plain(n))])
}
/// Languages a page can be in or be translated to.
fn tongue(ui: &Ui, id: &'static str, now: &str, set: fn(&mut AiSettings, String)) -> El {
    let options = std::iter::once((None, t("auto")))
        .chain(Language::ALL.into_iter().map(|language| {
            let name = feed::capital(&language_name(language.code()));
            (Some(language), name.into())
        }))
        .collect();
    named(ui, id, options, now.parse().ok(), move |ui, language| {
        let code = language.map_or("", Language::code);
        ui.change(|s| set(&mut s.ai, code.to_owned()));
    })
}
/// Fonts that suit balloons and come with the system, or are easily had; empty lets each
/// script have its own.
fn font(ui: &Ui) -> El {
    #[cfg(target_os = "android")]
    const FONTS: [&str; 7] = [
        "",
        "Roboto",
        "Noto Serif",
        "Noto Sans CJK JP",
        "Noto Sans CJK SC",
        "Noto Sans CJK TC",
        "Noto Sans CJK KR",
    ];
    #[cfg(not(any(windows, target_os = "android")))]
    const FONTS: [&str; 6] = [
        "",
        "Comic Neue",
        "Noto Sans",
        "DejaVu Sans",
        "Liberation Sans",
        "Noto Sans CJK JP",
    ];
    #[cfg(windows)]
    const FONTS: [&str; 6] = [
        "",
        "Comic Sans MS",
        "Segoe UI",
        "Verdana",
        "Trebuchet MS",
        "Yu Gothic UI",
    ];
    let now = ui.settings().ai.font.clone();
    let mut list: Vec<String> = FONTS.iter().map(|f| (*f).to_owned()).collect();
    if !list.contains(&now) {
        list.push(now.clone());
    }
    let names = list
        .iter()
        .map(|f| {
            if f.is_empty() {
                t("auto")
            } else {
                f.clone().into()
            }
        })
        .collect();
    let current = list.iter().position(|f| *f == now);
    select(
        ui,
        "set-ai-font",
        title("ai.font"),
        names,
        current,
        if frame().phone() {
            room() - 2. * gutter(super::MAX)
        } else {
            210. * touch(1., frame().text)
        },
        move |ui, i| {
            let chosen = list[i].clone();
            ui.change(|s| s.ai.font = chosen);
        },
    )
}
/// A limit in MiB, or whatever suits the machine: `usual` says how much that is.
fn limit(
    ui: &Ui,
    id: &'static str,
    list: &[u32],
    now: Option<u32>,
    usual: u64,
    set: fn(&mut Settings, Option<u32>),
) -> El {
    let mut values: Vec<Option<u32>> = std::iter::once(None)
        .chain(list.iter().copied().map(Some))
        .collect();
    if !values.contains(&now) {
        values.push(now);
        values.sort_unstable();
    }
    let names = values
        .iter()
        .map(|v| match v {
            None if now.is_none() => {
                Cow::Owned(t_args("settings-auto-now", &[("size", &bytes(usual))]))
            }
            None => t("auto"),
            Some(mib) => bytes(u64::from(*mib) << 20).into(),
        })
        .collect();
    let current = values.iter().position(|v| *v == now);
    select(
        ui,
        &key(id),
        title(id),
        names,
        current,
        if frame().phone() {
            room() - 2. * gutter(super::MAX)
        } else {
            210. * touch(1., frame().text)
        },
        move |ui, i| {
            let v = values[i];
            ui.change(|s| set(s, v));
        },
    )
}
/// Two limits can be decided outside: the control would lie.
fn or_variable(name: &str, control: El) -> El {
    match std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok()) {
        Some(mib) => row()
            .gap(10.)
            .center_y()
            .child(label(bytes(mib << 20), figures(15., 560.), p().ink2).nowrap())
            .child(tag(t("settings-environment"))),
        None => control,
    }
}

const SIZES: [u32; 9] = [128, 256, 512, 1024, 2048, 4096, 8192, 16_384, 32_768];

/// Windows settings have their own section. These belong to shared sections.
const DESKTOP_ROWS: [&str; 8] = [
    "appearance.mica",
    "appearance.sidebar_collapsed",
    "appearance.hover_preview",
    "reader.immersive",
    "downloads.as_cbz",
    "privacy.clear_cache_on_exit",
    "privacy.discord",
    "privacy.discord_title",
];
const DESKTOP_PARTS: [Own; 2] = [Own::CacheFolder, Own::Discord];
/// What a section shows, in order.
pub fn parts(section: &str) -> Vec<Part> {
    let all = everything(section);
    if !is_mobile() {
        return all;
    }
    let mut parts: Vec<Part> = Vec::with_capacity(all.len());
    for part in all {
        let here = match &part {
            Part::Row(r) => !DESKTOP_ROWS.contains(&r.id),
            Part::Own(own) => !DESKTOP_PARTS.contains(own),
            Part::Title(_) => {
                // A heading with nothing under it goes too.
                if matches!(parts.last(), Some(Part::Title(_))) {
                    parts.pop();
                }
                true
            }
        };
        if here {
            parts.push(part);
        }
    }
    if matches!(parts.last(), Some(Part::Title(_))) {
        parts.pop();
    }
    parts
}
fn everything(section: &str) -> Vec<Part> {
    match section {
        "general" => {
            let mut list = vec![Part::Own(Own::Language), flag!(library.start_home)];
            if is_mobile() {
                // Recent titles are shortcuts on the app icon, not part of a taskbar.
                list.push(flag!(windows.jump_list));
            }
            list.push(Part::Own(Own::ResetAll));
            list
        }
        "appearance" => vec![
            Part::Own(Own::Themes),
            Part::Own(Own::Accents),
            Part::Title("settings-text-and-room"),
            row!(appearance.text_scale, |ui| slide(
                "appearance.text_scale",
                ui.settings().appearance.text_scale.into(),
                Range {
                    min: 80.,
                    max: 160.,
                    step: 5.,
                    neutral: 100.
                },
                |v| percent_of(v / 100.),
                |s, v| s.appearance.text_scale = v as u16,
            )),
            row!(appearance.density, |ui| named(
                ui,
                "appearance.density",
                vec![
                    (0u8, t("density-airy")),
                    (1, t("density-normal")),
                    (2, t("density-tight"))
                ],
                ui.settings().appearance.density,
                |ui, v| ui.change(|s| s.appearance.density = v),
            )),
            choice!(appearance.motion),
            flag!(appearance.mica, |ui| ui.settings().appearance.theme
                != Theme::Amoled),
            Part::Title("settings-sidebar"),
            Part::Own(Own::Sidebar),
            flag!(appearance.sidebar_collapsed),
            Part::Title("settings-covers"),
            row!(appearance.cover_width, |ui| slide(
                "appearance.cover_width",
                ui.settings().appearance.cover_width.into(),
                Range {
                    min: 96.,
                    max: 320.,
                    step: 4.,
                    neutral: 168.
                },
                |v| plain(v as u32),
                |s, v| s.appearance.cover_width = v as u16,
            )),
            flag!(appearance.show_unread),
            flag!(appearance.show_saved),
            flag!(appearance.show_progress),
            flag!(appearance.show_language),
            flag!(appearance.show_source),
            flag!(appearance.hover_preview),
        ],
        "home" => vec![Part::Own(Own::Home)],
        "library" => vec![
            Part::Own(Own::Folders),
            flag!(library.watch_folders),
            Part::Title("settings-shelf"),
            row!(library.view, |ui| choice::<LibraryView>(
                ui,
                "library.view",
                ui.settings().library.view,
                |s, v| s.library.view = v
            )),
            row!(library.sort, |ui| named(
                ui,
                "library.sort",
                SortKey::CHOICES
                    .iter()
                    .filter(|k| **k != SortKey::Manual)
                    .map(|k| (*k, k.name()))
                    .collect(),
                ui.settings().library.sort,
                |ui, v| ui.change(|s| s.library.sort = v),
            )),
            flag!(library.descending),
            row!(library.group, |ui| choice::<GroupBy>(
                ui,
                "library.group",
                ui.settings().library.group,
                |s, v| s.library.group = v
            )),
            flag!(library.auto_state),
        ],
        "reader" => vec![
            Part::Own(Own::Presets),
            Part::Title("settings-movement"),
            choice!(reader.wheel),
            row!(reader.double_click, |ui| {
                let selected = ui.settings().reader.double_click;
                named(
                    ui,
                    "reader.double_click",
                    crate::kit::double_taps(selected)
                        .map(|action| (action, action.name()))
                        .collect(),
                    selected,
                    |ui, v| ui.change(|s| s.reader.double_click = v),
                )
            }),
            row!(reader.scroll_speed, |ui| slide(
                "reader.scroll_speed",
                ui.settings().reader.scroll_speed,
                Range {
                    min: 0.25,
                    max: 4.,
                    step: 0.05,
                    neutral: 1.
                },
                times,
                |s, v| s.reader.scroll_speed = v,
            )),
            row!(reader.inertia, |ui| slide(
                "reader.inertia",
                ui.settings().reader.inertia,
                Range {
                    min: 0.,
                    max: 1.,
                    step: 0.05,
                    neutral: 0.5
                },
                |v| if v <= 0. {
                    t("none").into_owned()
                } else {
                    percent_of(v)
                },
                |s, v| s.reader.inertia = v,
            )),
            flag!(reader.zoom_at_pointer),
            row!(reader.controller, |ui| {
                let on = ui.settings().reader.controller;
                let control = flag("reader.controller", on, |s, enabled| {
                    s.reader.controller = enabled
                });
                #[cfg(target_os = "android")]
                let control = row()
                    .gaps(6., 8.)
                    .center_y()
                    .flex_wrap()
                    .child(
                        button("controller-buttons", t("controller-buttons"))
                            .on(|ui, _| super::system::remap_controller(ui)),
                    )
                    .child(control);
                control
            }),
            Part::Title("settings-on-page"),
            flag!(reader.immersive),
            flag!(reader.show_page),
            flag!(reader.show_chapter),
            flag!(reader.show_progress_line),
            flag!(reader.show_clock),
            flag!(reader.show_battery),
            flag!(reader.keep_awake),
            Part::Title("settings-lens"),
            row!(reader.lens_zoom, |ui| slide(
                "reader.lens_zoom",
                ui.settings().reader.lens_zoom,
                Range {
                    min: 1.25,
                    max: 8.,
                    step: 0.25,
                    neutral: 2.5
                },
                times,
                |s, v| s.reader.lens_zoom = v,
            )),
            row!(reader.lens_size, |ui| slide(
                "reader.lens_size",
                ui.settings().reader.lens_size.into(),
                Range {
                    min: 120.,
                    max: 640.,
                    step: 10.,
                    neutral: 260.
                },
                |v| plain(v as u32),
                |s, v| s.reader.lens_size = v as u16,
            )),
            Part::Title("settings-advance"),
            row!(reader.advance_seconds, |ui| slide(
                "reader.advance_seconds",
                ui.settings().reader.advance_seconds,
                Range {
                    min: 1.,
                    max: 60.,
                    step: 1.,
                    neutral: 8.
                },
                |v| seconds(v as u32),
                |s, v| s.reader.advance_seconds = v,
            )),
            row!(reader.advance_speed, |ui| slide(
                "reader.advance_speed",
                ui.settings().reader.advance_speed,
                Range {
                    min: 5.,
                    max: 400.,
                    step: 5.,
                    neutral: 60.
                },
                |v| plain(v as u32),
                |s, v| s.reader.advance_speed = v,
            )),
        ],
        "upscaling" => vec![
            Part::Own(Own::Engine),
            row!(upscaling.mode, |ui| choice::<AutoMode>(
                ui,
                "upscaling.mode",
                ui.settings().upscaling.mode,
                |s, v| s.upscaling.mode = v
            )),
            row!(upscaling.profile, |ui| choice::<Profile>(
                ui,
                "upscaling.profile",
                ui.settings().upscaling.profile,
                |s, v| {
                    s.upscaling.profile = v;
                }
            )),
            row!(upscaling.factor, |ui| named(
                ui,
                "upscaling.factor",
                vec![(0u8, t("auto")), (2, "2×".into()), (4, "4×".into())],
                ui.settings().upscaling.factor,
                |ui, v| ui.change(|s| s.upscaling.factor = v),
            )),
            row!(upscaling.noise, |ui| choice::<Noise>(
                ui,
                "upscaling.noise",
                ui.settings().upscaling.noise,
                |s, v| s.upscaling.noise = v
            )),
            row!(upscaling.ahead, |ui| count(
                "upscaling.ahead",
                ui.settings().upscaling.ahead.into(),
                (0, 16),
                plain,
                |s, v| {
                    s.upscaling.ahead = v as u8;
                }
            )),
            flag!(upscaling.on_battery),
            Part::Title("settings-saved-pages"),
            flag!(upscaling.downloads),
            row!(upscaling.download_factor, |ui| named(
                ui,
                "upscaling.download_factor",
                vec![(2u8, "2×".into()), (4, "4×".into())],
                ui.settings().upscaling.download_factor,
                |ui, v| ui.change(|s| s.upscaling.download_factor = v),
            )),
            flag!(upscaling.idle),
            row!(upscaling.schedule, |ui| schedule(
                ui,
                "upscaling.schedule",
                ui.settings().upscaling.schedule,
                |s, v| {
                    s.upscaling.schedule = v;
                }
            )),
            Part::Title("settings-hardware"),
            row!(upscaling.provider, |ui| named(
                ui,
                "upscaling.provider",
                [
                    Provider::Auto,
                    Provider::Rtx,
                    Provider::Cuda,
                    // What every other card can use, on each system.
                    if cfg!(windows) {
                        Provider::Directml
                    } else {
                        Provider::Webgpu
                    }
                ]
                .into_iter()
                .filter(|x| !is_mobile()
                    || matches!(x, Provider::Auto | Provider::Webgpu)
                    || *x == ui.settings().upscaling.provider)
                .map(|x| (
                    x,
                    if x == Provider::Auto {
                        t("provider-auto")
                    } else {
                        x.title().into()
                    }
                ))
                .collect(),
                ui.settings().upscaling.provider,
                |ui, v| ui.change(|s| s.upscaling.provider = v),
            )),
            row!(upscaling.tile, |ui| amounts(
                ui,
                "upscaling.tile",
                if is_mobile() {
                    &[0, 160, 192, 256]
                } else {
                    &[0, 256, 384, 512, 768, 1024]
                },
                ui.settings().upscaling.tile,
                or_auto,
                |s, v| {
                    s.upscaling.tile = v;
                }
            )),
            Part::Own(Own::Speed),
            Part::Title("settings-models"),
            row!(upscaling.gray_model, |ui| graphics::gray_model(ui)),
            row!(upscaling.color_model, |ui| graphics::color_model(ui)),
            Part::Own(Own::Models),
        ],
        "ai" => vec![
            row!(ai.from, |ui| tongue(
                ui,
                "ai.from",
                &ui.settings().ai.from,
                |s, v| s.from = v
            )),
            row!(ai.to, |ui| tongue(
                ui,
                "ai.to",
                &ui.settings().ai.to,
                |s, v| s.to = v
            )),
            row!(ai.font_scale, |ui| slide(
                "ai.font_scale",
                ui.settings().ai.font_scale.into(),
                Range {
                    min: 50.,
                    max: 200.,
                    step: 5.,
                    neutral: 100.
                },
                |v| percent_of(v / 100.),
                |s, v| s.ai.font_scale = v as u16,
            )),
            row!(ai.font, |ui| font(ui)),
            flag!(ai.index_saved),
            Part::Title("settings-components"),
            Part::Own(Own::TextParts),
        ],
        "downloads" => vec![
            Part::Own(Own::DownloadFolder),
            flag!(downloads.as_cbz, |ui| ui
                .settings()
                .downloads
                .folder
                .is_some()),
            Part::Own(Own::NamePattern),
            choice!(downloads.format),
            row!(
                downloads.jpeg_quality,
                |ui| quality(
                    "downloads.jpeg_quality",
                    ui.settings().downloads.jpeg_quality,
                    DownloadSettings::default().jpeg_quality,
                    |s, v| s.downloads.jpeg_quality = v as u8,
                ),
                |ui| saved_as(ui, PageFormat::Jpeg)
            ),
            row!(
                downloads.webp_quality,
                |ui| quality(
                    "downloads.webp_quality",
                    ui.settings().downloads.webp_quality,
                    DownloadSettings::default().webp_quality,
                    |s, v| s.downloads.webp_quality = v as u8,
                ),
                |ui| saved_as(ui, PageFormat::Webp)
            ),
            row!(
                downloads.avif_quality,
                |ui| quality(
                    "downloads.avif_quality",
                    ui.settings().downloads.avif_quality,
                    DownloadSettings::default().avif_quality,
                    |s, v| s.downloads.avif_quality = v as u8,
                ),
                |ui| saved_as(ui, PageFormat::Avif)
            ),
            row!(
                downloads.jxl_quality,
                |ui| quality(
                    "downloads.jxl_quality",
                    ui.settings().downloads.jxl_quality,
                    DownloadSettings::default().jxl_quality,
                    |s, v| s.downloads.jxl_quality = v as u8,
                ),
                |ui| saved_as(ui, PageFormat::Jxl)
            ),
            choice!(downloads.export_format, |ui| ui.app.can_enhance()),
            Part::Title("settings-by-itself"),
            flag!(downloads.new_chapters),
            row!(downloads.keep_ahead, |ui| amounts(
                ui,
                "downloads.keep_ahead",
                &[0u8, 1, 2, 3, 5, 10, 20, 50],
                ui.settings().downloads.keep_ahead,
                |n| if n == 0 {
                    t("none").into_owned()
                } else {
                    t_args("chapters-count", &[("count", &n.to_string())])
                },
                |s, v| s.downloads.keep_ahead = v,
            )),
            row!(downloads.remove_read_days, |ui| named(
                ui,
                "downloads.remove_read_days",
                [
                    None,
                    Some(1u16),
                    Some(3),
                    Some(7),
                    Some(14),
                    Some(30),
                    Some(90)
                ]
                .into_iter()
                .chain(
                    ui.settings()
                        .downloads
                        .remove_read_days
                        .filter(|d| ![1, 3, 7, 14, 30, 90].contains(d))
                        .map(Some)
                )
                .map(|d| (d, days(d).into()))
                .collect(),
                ui.settings().downloads.remove_read_days,
                |ui, v| ui.change(|s| s.downloads.remove_read_days = v),
            )),
            Part::Title("settings-speed"),
            row!(downloads.workers, |ui| count(
                "downloads.workers",
                ui.settings().downloads.workers.into(),
                (1, 8),
                plain,
                |s, v| {
                    s.downloads.workers = v as u8;
                }
            )),
            row!(downloads.per_source, |ui| count(
                "downloads.per_source",
                ui.settings().downloads.per_source.into(),
                (1, 4),
                plain,
                |s, v| {
                    s.downloads.per_source = v as u8;
                }
            )),
            row!(downloads.bandwidth, |ui| amounts(
                ui,
                "downloads.bandwidth",
                &[0, 256, 512, 1024, 2048, 5120, 10_240, 25_600, 51_200],
                ui.settings().downloads.bandwidth,
                |kib| if kib == 0 {
                    t("unlimited").into_owned()
                } else {
                    sumiya_i18n::rate(u64::from(kib) * 1024)
                },
                |s, v| s.downloads.bandwidth = v,
            )),
            row!(downloads.schedule, |ui| schedule(
                ui,
                "downloads.schedule",
                ui.settings().downloads.schedule,
                |s, v| {
                    s.downloads.schedule = v;
                }
            )),
        ],
        "updates" => vec![
            row!(updates.library_hours, |ui| amounts(
                ui,
                "updates.library_hours",
                &[0, 1, 3, 6, 12, 24, 48, 168],
                ui.settings().updates.library_hours,
                |h| match h {
                    0 => t("settings-on-request").into_owned(),
                    h if h % 24 == 0 => t_args("days-count", &[("count", &(h / 24).to_string())]),
                    h => t_args("hours-count", &[("count", &h.to_string())]),
                },
                |s, v| s.updates.library_hours = v,
            )),
            flag!(updates.only_reading),
            flag!(updates.skip_unread),
            flag!(updates.skip_completed),
            Part::Title("nav-extensions"),
            flag!(updates.extensions),
            Part::Title("app-name"),
            Part::Own(Own::Newer),
            flag!(updates.application, |ui| ui.app.can_update()),
        ],
        "network" => vec![
            flag!(network.offline),
            Part::Own(Own::Languages),
            flag!(network.catalogues),
            Part::Title("settings-connection"),
            row!(network.timeout_seconds, |ui| amounts(
                ui,
                "network.timeout_seconds",
                &[15, 30, 60, 90, 120, 300],
                ui.settings().network.timeout_seconds,
                |n| seconds(n.into()),
                |s, v| s.network.timeout_seconds = v,
            )),
            row!(network.retries, |ui| count(
                "network.retries",
                ui.settings().network.retries.into(),
                (0, 5),
                plain,
                |s, v| {
                    s.network.retries = v as u8;
                }
            )),
            Part::Title("nav-extensions"),
            row!(network.workers, |ui| count(
                "network.workers",
                ui.settings().network.workers.into(),
                (0, 8),
                or_auto,
                |s, v| {
                    s.network.workers = v as u8;
                }
            )),
            row!(network.idle_minutes, |ui| amounts(
                ui,
                "network.idle_minutes",
                &[1u8, 2, 5, 10, 30, 60, 120],
                ui.settings().network.idle_minutes,
                |n| minutes(n.into()),
                |s, v| s.network.idle_minutes = v,
            )),
        ],
        "cache" => vec![
            Part::Own(Own::Caches),
            Part::Title("settings-on-disk"),
            row!(cache.covers_mib, |ui| limit(
                ui,
                "cache.covers_mib",
                &SIZES[..6],
                ui.settings().cache.covers_mib,
                ui.app.budgets().covers,
                |s, v| {
                    s.cache.covers_mib = v;
                }
            )),
            row!(cache.online_mib, |ui| limit(
                ui,
                "cache.online_mib",
                &SIZES,
                ui.settings().cache.online_mib,
                ui.app.budgets().online,
                |s, v| {
                    s.cache.online_mib = v;
                }
            )),
            row!(
                cache.results_mib,
                |ui| or_variable(
                    "MANGA_CACHE_MIB",
                    limit(
                        ui,
                        "cache.results_mib",
                        &SIZES,
                        ui.settings().cache.results_mib,
                        ui.app.budgets().results,
                        |s, v| {
                            s.cache.results_mib = v;
                        }
                    )
                ),
                |ui| ui.app.can_enhance()
            ),
            Part::Own(Own::CacheFolder),
            Part::Title("settings-in-memory"),
            row!(cache.ram_mib, |ui| limit(
                ui,
                "cache.ram_mib",
                &SIZES[..7],
                ui.settings().cache.ram_mib,
                ui.app.budgets().ram,
                |s, v| {
                    s.cache.ram_mib = v;
                }
            )),
            row!(cache.texture_mib, |ui| or_variable(
                "MANGA_TEXTURE_MIB",
                limit(
                    ui,
                    "cache.texture_mib",
                    &SIZES[..7],
                    ui.settings().cache.texture_mib,
                    ui.app.budgets().textures,
                    |s, v| {
                        s.cache.texture_mib = v;
                    }
                )
            )),
        ],
        "notifications" => vec![
            Part::Own(Own::Blocked),
            flag!(notifications.enabled),
            flag!(notifications.releases, |ui| ui
                .settings()
                .notifications
                .enabled),
            flag!(notifications.downloads, |ui| ui
                .settings()
                .notifications
                .enabled),
            flag!(notifications.errors, |ui| ui
                .settings()
                .notifications
                .enabled),
            Part::Own(Own::Toasts),
        ],
        "privacy" => vec![
            flag!(privacy.incognito),
            Part::Title("settings-remembered"),
            flag!(privacy.statistics),
            flag!(privacy.search_history),
            row!(privacy.history_days, |ui| named(
                ui,
                "privacy.history_days",
                [Some(7u16), Some(30), Some(90), Some(365), None]
                    .into_iter()
                    .chain(
                        ui.settings()
                            .privacy
                            .history_days
                            .filter(|d| ![7, 30, 90, 365].contains(d))
                            .map(Some)
                    )
                    .map(|d| (
                        d,
                        d.map_or_else(
                            || t("always"),
                            |n| t_args("days-count", &[("count", &n.to_string())]).into()
                        )
                    ))
                    .collect(),
                ui.settings().privacy.history_days,
                |ui, v| ui.change(|s| s.privacy.history_days = v),
            )),
            flag!(privacy.clear_cache_on_exit),
            Part::Own(Own::Erase),
            Part::Title("settings-discord"),
            flag!(privacy.discord),
            flag!(privacy.discord_title, |ui| ui.settings().privacy.discord),
            Part::Own(Own::Discord),
        ],
        "power" => vec![
            Part::Own(Own::PowerNow),
            flag!(power.save_on_battery),
            flag!(power.always_save),
        ],
        "windows" => vec![
            row!(windows.close, |ui| choice(
                ui,
                "windows.close",
                ui.settings().windows.close,
                |s, v| s.windows.close = v
            )),
            flag!(windows.taskbar_progress),
            flag!(windows.jump_list),
            Part::Own(Own::Shell),
        ],
        "tracking" => vec![
            Part::Own(Own::Accounts),
            Part::Title("settings-what-to-send"),
            flag!(tracking.progress),
            flag!(tracking.states),
            flag!(tracking.scores),
            flag!(tracking.dates),
            row!(tracking.interval_minutes, |ui| amounts(
                ui,
                "tracking.interval_minutes",
                &[0, 5, 15, 30, 60, 180],
                ui.settings().tracking.interval_minutes,
                |n| if n == 0 {
                    t("settings-at-once").into_owned()
                } else {
                    minutes(n.into())
                },
                |s, v| s.tracking.interval_minutes = v,
            )),
            Part::Own(Own::Conflicts),
        ],
        "backup" => vec![
            Part::Own(Own::Backups),
            row!(backup.every_hours, |ui| amounts(
                ui,
                "backup.every_hours",
                &[0, 6, 12, 24, 72, 168],
                ui.settings().backup.every_hours,
                |h| match h {
                    0 => t("never").into_owned(),
                    h if h % 24 == 0 => t_args("days-count", &[("count", &(h / 24).to_string())]),
                    h => t_args("hours-count", &[("count", &h.to_string())]),
                },
                |s, v| s.backup.every_hours = v,
            )),
            row!(backup.keep, |ui| count(
                "backup.keep",
                ui.settings().backup.keep.into(),
                (1, 60),
                plain,
                |s, v| s.backup.keep = v as u8,
            )),
            Part::Own(Own::BackupFolder),
            Part::Own(Own::Mihon),
            Part::Title("sync-title"),
            Part::Own(Own::Meeting),
            row!(backup.sync_minutes, |ui| amounts(
                ui,
                "backup.sync_minutes",
                &[5, 15, 30, 60, 180, 720],
                ui.settings().backup.sync_minutes,
                |n| minutes(n.into()),
                |s, v| s.backup.sync_minutes = v,
            )),
            flag!(backup.sync_library),
            flag!(backup.sync_progress),
            flag!(backup.sync_statistics),
            flag!(backup.sync_settings),
            Part::Own(Own::Devices),
        ],
        "profiles" => vec![Part::Own(Own::Profiles)],
        "shortcuts" => vec![Part::Own(Own::Keys)],
        "diagnostics" => vec![
            Part::Own(Own::Live),
            Part::Own(Own::Database),
            Part::Title("diagnostics-logs"),
            row!(diagnostics.level, |ui| look::level(ui)),
            row!(diagnostics.keep_days, |ui| amounts(
                ui,
                "diagnostics.keep_days",
                &[1u8, 3, 7, 14, 30, 60, 90],
                ui.settings().diagnostics.keep_days,
                |n| t_args("days-count", &[("count", &n.to_string())]),
                |s, v| s.diagnostics.keep_days = v,
            )),
            flag!(diagnostics.overlay),
            Part::Own(Own::Logs),
        ],
        "components" => vec![Part::Own(Own::Parts)],
        "about" => vec![Part::Own(Own::About)],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::SETTINGS;
    use std::collections::BTreeSet;

    fn rows() -> Vec<Row> {
        SETTINGS
            .iter()
            .flat_map(|s| parts(s))
            .filter_map(|x| if let Part::Row(r) = x { Some(r) } else { None })
            .collect()
    }
    #[test]
    fn an_unknown_translation_language_reads_as_automatic() {
        crate::test_window(crate::Route::Settings(Some("ai")), |window| {
            window.state.change(|s| {
                s.ai.from = "zh-Hans".into();
                s.ai.to = "fr".into();
            });
            window.frame(1. / 60.);
            let caption = |id: &str, value: &str| format!("{}: {value}", title(id));
            let chinese = feed::capital(&language_name("zh"));
            assert!(
                window
                    .find_by_role("combobox", &caption("ai.from", &chinese))
                    .is_ok()
            );
            assert!(
                window
                    .find_by_role("combobox", &caption("ai.to", &t("auto")))
                    .is_ok()
            );
            window.click("set-ai-to");
            let french = feed::capital(&language_name("fr"));
            assert!(window.find_all_by_role("option", &french).is_empty());
        });
    }
    #[test]
    fn every_section_has_something_in_it() {
        for section in SETTINGS {
            assert!(!parts(section).is_empty(), "{section}");
        }
    }
    #[test]
    fn a_setting_stands_in_one_place() {
        let rows = rows();
        let ids: BTreeSet<&str> = rows.iter().map(|r| r.id).collect();
        assert_eq!(ids.len(), rows.len());
    }
    #[test]
    fn every_saved_field_can_be_reached() {
        let here: BTreeSet<String> = rows().iter().map(|r| r.id.to_owned()).collect();
        // Set by something with a shape of its own, or on the page they belong to.
        let elsewhere = [
            "appearance.theme",
            "appearance.accent",
            "appearance.custom_accent",
            "appearance.custom_ground",
            "appearance.custom_ink",
            "appearance.sidebar_hidden",
            // Dragging the edge of the sidebar sets it.
            "appearance.sidebar_width",
            "downloads.folder",
            "downloads.name_pattern",
            "network.languages",
            "tracking.clients",
            "backup.folder",
            "backup.sync_target",
            "cache.folder",
            // For those who publish their own builds.
            "updates.feed",
        ];
        let saved = serde_json::to_value(Settings::default()).unwrap();
        for (section, fields) in saved.as_object().unwrap() {
            let Some(fields) = fields.as_object().filter(|_| section != "shortcuts") else {
                continue;
            };
            for field in fields.keys() {
                let id = format!("{section}.{field}");
                let known = here.contains(&id) || elsewhere.contains(&id.as_str());
                assert!(known, "{id} has no control");
            }
        }
    }
    #[test]
    fn resetting_undoes_a_change() {
        let usual = Settings::default();
        let mut raw = serde_json::to_value(&usual).unwrap();
        // Turn every switch around at once.
        for section in raw.as_object_mut().unwrap().values_mut() {
            for value in section
                .as_object_mut()
                .into_iter()
                .flat_map(|s| s.values_mut())
            {
                if let Some(on) = value.as_bool() {
                    *value = (!on).into();
                }
            }
        }
        let mut s: Settings = serde_json::from_value(raw).unwrap();
        let mut count = 0;
        for r in rows() {
            if (r.changed)(&s, &usual) {
                (r.reset)(&mut s, &usual);
                assert!(!(r.changed)(&s, &usual), "{}", r.id);
                count += 1;
            }
        }
        assert!(count > 20, "{count}");
    }
}
