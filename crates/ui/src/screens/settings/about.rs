//! What this is, where its data is, and whose work it stands on.
use super::parts::link;
use crate::{
    Ui,
    kit::*,
    overlay::{Dialog, dialog, dialog_scroll},
};
use rune::TextEdit;
use sumiya_i18n::{t, t_args};

/// The packages the program is made of: name, version, licence, address. Written again by
/// a test below whenever the dependencies change.
const PACKAGES: &str = include_str!("licences.tsv");
fn packages() -> impl Iterator<Item = [&'static str; 4]> {
    PACKAGES.lines().filter_map(|line| {
        let mut cells = line.split('\t');
        Some([cells.next()?, cells.next()?, cells.next()?, cells.next()?])
    })
}

/// The works that deserve to be named one by one.
const WORKS: [(&str, &str, &str, &str); 3] = [
    (
        "Rune",
        "about-work-rune",
        "MIT",
        "https://github.com/anomalyco/rune",
    ),
    (
        "Inter",
        "about-work-inter",
        "OFL-1.1",
        "https://rsms.me/inter/",
    ),
    (
        "SQLite",
        "about-work-sqlite",
        "Public domain",
        "https://sqlite.org/copyright.html",
    ),
];

pub fn view(ui: &Ui, width: f32) -> El {
    let c = p();
    let folder = ui.app.paths().root().to_owned();
    let shown = folder.display().to_string();
    let wide = width >= 480.;
    let side = if wide { 128. } else { 96. };
    let version = t_args("about-version", &[("version", env!("CARGO_PKG_VERSION"))]);
    let head = row()
        .w_full()
        .py(22.)
        .gaps(14., 24.)
        .center_y()
        .flex_wrap()
        .child(ui.brand(side))
        .child(
            col()
                .grow(1.)
                .shrink()
                .min_w(220.)
                .gap(4.)
                .child(label("Sumiya", display(40., 700.), c.ink))
                .child(label(version, figures(16., 500.), c.ink2).selectable(true))
                .child(
                    label(
                        t("about-content"),
                        body(13., 450.).lh((19. * frame().text).round()),
                        c.ink3,
                    )
                    .w_full()
                    .wrap()
                    .pt(6.),
                ),
        );
    let mut block = col().w_full().child(head).child(
        col()
            .w_full()
            .border_sides([1., 0., 1., 0.], c.line)
            .child(option(
                t("about-data-folder"),
                shown,
                button("about-folder", t("open-folder"))
                    .glyph(&icons::OPEN)
                    .on(move |ui, tx| {
                        crate::screens::downloads::space::open_folder(ui, tx, &folder);
                    }),
            )),
    );
    // ── Whose work this stands on ──
    block = block.child(super::heading(
        t("about-licences"),
        Some(
            button("about-packages", t("about-packages"))
                .quiet()
                .on(|ui, _| {
                    ui.overlays().show(Packages {
                        filter: TextEdit::new(""),
                    })
                }),
        ),
    ));
    let work = |name: String, note: String, licence: String, address: String| {
        row()
            .w_full()
            .py(9.)
            .gaps(3., 16.)
            .center_y()
            .flex_wrap()
            .border_sides([0., 0., 1., 0.], c.line)
            .child(
                col()
                    .grow(1.)
                    .shrink()
                    .min_w(200.)
                    .gap(1.)
                    .child(label(name.clone(), body(13.5, 580.), c.ink).wrap())
                    .child(label(note, body(12.5, 450.), c.ink3).w_full().wrap()),
            )
            .child(link(format!("licence-{name}"), licence, address))
    };
    block = block.children(WORKS.map(|(name, note, licence, address)| {
        work(
            name.into(),
            t(note).into_owned(),
            licence.into(),
            address.into(),
        )
    }));
    for part in ui
        .app
        .components()
        .catalogue()
        .parts
        .iter()
        .filter(|x| x.licence.name != "Sumiya")
    {
        block = block.child(work(
            t(&part.title).into_owned(),
            t(&format!("{}-text", part.title)).into_owned(),
            part.licence.name.clone(),
            part.licence.url.clone(),
        ));
    }
    block
}

/// Every package, to look one up.
struct Packages {
    filter: TextEdit,
}
impl Dialog for Packages {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let words = super::needles(&self.filter.text);
        let mut list = col().w_full().role("list").label(t("about-packages"));
        let mut any = false;
        for [name, version, licence, address] in
            packages().filter(|x| super::found(&words, &[x[0], x[2]]))
        {
            any = true;
            list = list.child(
                row()
                    .key(format!("package-{name}-{version}"))
                    .role("link")
                    .label(format!("{name} {version}, {licence}"))
                    .focusable(true)
                    .w_full()
                    .py(5.)
                    .px(6.)
                    .gap(10.)
                    .center_y()
                    .radius(3.)
                    .hover(c.hover)
                    .cursor(Cursor::Pointer)
                    .child(label(name, body(13., 540.), c.ink).truncate().shrink())
                    .child(label(version, figures(12.5, 480.), c.ink3).nowrap())
                    .child(el().grow(1.))
                    .child(label(licence, body(12., 480.), c.ink2).truncate().shrink())
                    .on_press(move |_: &mut Ui, tx: &mut Tx| {
                        if let Err(e) = tx.open_url(address) {
                            tracing::warn!("opening the browser: {e:?}");
                        }
                    }),
            );
        }
        if !any {
            list = list.child(label(t("empty-search"), body(13.5, 480.), c.ink3).py(16.));
        }
        dialog(
            "packages",
            t("about-packages"),
            640.,
            col()
                .w_full()
                .gap(12.)
                .child(row().w_full().child(field(
                    Field {
                        key: "packages-filter",
                        glyph: Some(&icons::SEARCH),
                        hint: t("about-packages-search"),
                        edit: &self.filter,
                    },
                    |ui: &mut Ui| ui.overlays().dialog_mut::<Self>().map(|d| &mut d.filter),
                    |_, _| {},
                    |_, _| {},
                )))
                .child(dialog_scroll("packages-list", list)),
            vec![button("dismiss", t("close")).primary().on(|ui, _| {
                ui.dismiss();
            })],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn workspace() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }
    #[test]
    fn every_package_has_a_licence_and_an_address() {
        let list: Vec<_> = packages().collect();
        assert!(list.len() > 100);
        for [name, version, licence, address] in list {
            assert!(
                !version.is_empty() && !licence.is_empty() && address.starts_with("https://"),
                "{name}"
            );
            // What may not travel with the program never gets in.
            assert!(
                !licence.starts_with("GPL")
                    && !licence.starts_with("AGPL")
                    && !licence.starts_with("LGPL"),
                "{name}: {licence}"
            );
        }
    }
    #[test]
    fn the_list_is_that_of_this_version() {
        let Ok(lock) = std::fs::read_to_string(workspace().join("Cargo.lock")) else {
            return;
        };
        let lock = lock.replace("\r\n", "\n");
        for [name, version, ..] in packages() {
            let entry = format!("name = \"{name}\"\nversion = \"{version}\"");
            assert!(
                lock.contains(&entry),
                "{name} {version} is gone: run the ignored test write_the_list"
            );
        }
    }
    #[test]
    #[ignore = "writes licences.tsv from the dependencies"]
    fn write_the_list() {
        let out = std::process::Command::new("cargo")
            .args([
                "metadata",
                "--format-version",
                "1",
                "--filter-platform",
                "x86_64-pc-windows-msvc",
            ])
            .current_dir(workspace())
            .output()
            .unwrap();
        let all: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let find = |list: &serde_json::Value, id: &str| {
            list.as_array()
                .unwrap()
                .iter()
                .find(|x| x["id"] == id)
                .unwrap()
                .clone()
        };
        let mut left: Vec<String> = all["packages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| ["sumiya", "sumiya-thumbnails"].contains(&x["name"].as_str().unwrap()))
            .map(|x| x["id"].as_str().unwrap().to_owned())
            .collect();
        let mut seen = std::collections::BTreeSet::new();
        let mut lines = std::collections::BTreeSet::new();
        while let Some(id) = left.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            for dep in find(&all["resolve"]["nodes"], &id)["deps"]
                .as_array()
                .unwrap()
            {
                // Only what ends up in the program: not what builds or tests it.
                if dep["dep_kinds"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|k| k["kind"].is_null())
                {
                    left.push(dep["pkg"].as_str().unwrap().to_owned());
                }
            }
            let package = find(&all["packages"], &id);
            let Some(source) = package["source"].as_str() else {
                continue;
            };
            let text = |name: &str| package[name].as_str().unwrap().replace('/', " OR ");
            let address = match (package["repository"].as_str(), source.strip_prefix("git+")) {
                (Some(own), _) if own.starts_with("https://") => own.to_owned(),
                (_, Some(git)) => git.split('?').next().unwrap().to_owned(),
                _ => format!("https://crates.io/crates/{}", text("name")),
            };
            lines.insert(format!(
                "{}\t{}\t{}\t{address}",
                text("name"),
                text("version"),
                text("license")
            ));
        }
        let text = lines.into_iter().collect::<Vec<_>>().join("\n") + "\n";
        std::fs::write(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/screens/settings/licences.tsv"),
            text,
        )
        .unwrap();
    }
}
