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
    let mut block = col().w_full().child(head);
    if !frame().mobile {
        let folder = ui.app.paths().root().to_owned();
        let shown = folder.display().to_string();
        block = block.child(
            col()
                .w_full()
                .border_sides([1., 0., 1., 0.], c.line)
                .child(option(
                    t("about-data-folder"),
                    shown,
                    if crate::system::SHOWS_FOLDERS {
                        button("about-folder", t("open-folder"))
                            .glyph(&icons::OPEN)
                            .on(move |ui, tx| {
                                crate::screens::downloads::space::open_folder(ui, tx, &folder);
                            })
                    } else {
                        el()
                    },
                )),
        );
    }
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
        let found: std::rc::Rc<[_]> = packages()
            .filter(|x| super::found(&words, &[x[0], x[2]]))
            .collect();
        let names = found.clone();
        let list = if found.is_empty() {
            label(t("empty-search"), body(13.5, 480.), c.ink3).py(16.)
        } else {
            rows(
                found.len(),
                touch(28., 60.),
                &self.filter.text,
                move |_, i| format!("package-{}-{}", names[i][0], names[i][1]),
                move |_, i| {
                    let [name, version, licence, address] = found[i];
                    let mut line = row()
                        .key(format!("package-{name}-{version}"))
                        .min_h(touch(0., 48.))
                        .press(c.press)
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
                        .on_press(move |_: &mut Ui, tx: &mut Tx| {
                            if let Err(e) = tx.open_url(address) {
                                tracing::warn!("opening the browser: {e:?}");
                            }
                        });
                    if frame().mobile {
                        line = line.child(
                            col()
                                .w_full()
                                .gap(4.)
                                .child(
                                    label(format!("{name} {version}"), body(13., 540.), c.ink)
                                        .w_full()
                                        .wrap_anywhere(),
                                )
                                .child(
                                    label(licence, body(12., 480.), c.ink2)
                                        .w_full()
                                        .wrap_anywhere(),
                                ),
                        );
                    } else {
                        line = line
                            .child(label(name, body(13., 540.), c.ink).truncate().shrink())
                            .child(label(version, figures(12.5, 480.), c.ink3).nowrap())
                            .child(el().grow(1.))
                            .child(label(licence, body(12., 480.), c.ink2).truncate().shrink());
                    }
                    line
                },
            )
            .role("list")
            .label(t("about-packages"))
        };
        let filter = row().w_full().child(field(
            Field {
                key: "packages-filter",
                glyph: Some(&icons::SEARCH),
                hint: t("about-packages-search"),
                edit: &self.filter,
            }
            .search(),
            |ui: &mut Ui| ui.overlays().dialog_mut::<Self>().map(|d| &mut d.filter),
            |_, tx| {
                tx.scroll_to_instant(
                    if frame().mobile {
                        "packages-scroll"
                    } else {
                        "packages-list"
                    },
                    0.,
                    0.,
                )
            },
            |_, _| {},
        ));
        let content = col().w_full().gap(12.).child(filter);
        if frame().mobile {
            return crate::overlay::form(
                "packages",
                t("about-packages"),
                content.child(list),
                None,
            );
        }
        dialog(
            "packages",
            t("about-packages"),
            640.,
            content.child(dialog_scroll("packages-list", list)),
            vec![button("dismiss", t("close")).primary().on(|ui, _| {
                ui.dismiss();
            })],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::{BTreeSet, HashMap, HashSet},
        path::Path,
    };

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
    fn collect(target: &str, programs: &[&str], lines: &mut BTreeSet<String>) {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let out = std::process::Command::new(cargo)
            .args([
                "metadata",
                "--locked",
                "--format-version",
                "1",
                "--filter-platform",
                target,
            ])
            .current_dir(workspace())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let all: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let packages = all["packages"].as_array().unwrap();
        let nodes: HashMap<_, _> = all["resolve"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| (x["id"].as_str().unwrap(), &x["deps"]))
            .collect();
        let mut left: Vec<_> = packages
            .iter()
            .filter(|x| x["source"].is_null() && programs.contains(&x["name"].as_str().unwrap()))
            .map(|x| x["id"].as_str().unwrap())
            .collect();
        assert_eq!(left.len(), programs.len());
        let mut seen = HashSet::new();
        while let Some(id) = left.pop() {
            if !seen.insert(id) {
                continue;
            }
            for dep in nodes[id].as_array().unwrap() {
                // Only what ends up in the program: not what builds or tests it.
                if dep["dep_kinds"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|k| k["kind"].is_null())
                {
                    left.push(dep["pkg"].as_str().unwrap());
                }
            }
        }
        for package in packages {
            let Some(source) = package["source"].as_str() else {
                continue;
            };
            if !seen.contains(package["id"].as_str().unwrap()) {
                continue;
            }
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
    }
    #[test]
    #[ignore = "writes licences.tsv from the dependencies"]
    fn write_the_list() {
        let mut lines = BTreeSet::new();
        let linux = &["sumiya", "sumiya-webview"];
        // Released targets of deny.toml, with every program that goes into each archive.
        collect(
            "x86_64-pc-windows-msvc",
            &["sumiya", "sumiya-thumbnails"],
            &mut lines,
        );
        collect("x86_64-unknown-linux-gnu", linux, &mut lines);
        collect("aarch64-unknown-linux-gnu", linux, &mut lines);
        collect("aarch64-linux-android", &["sumiya-android"], &mut lines);
        let text = lines.into_iter().collect::<Vec<_>>().join("\n") + "\n";
        std::fs::write(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/screens/settings/licences.tsv"),
            text,
        )
        .unwrap();
    }
}
