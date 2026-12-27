//! The language files against each other and against the code of every crate.
use super::{locale::VARIANTS, *};
use fluent_syntax::ast;
use std::collections::{BTreeMap, BTreeSet};
use sumiya_core::{ErrorKind, Preferences, Settings};

fn source(tag: &str) -> &'static str {
    EMBEDDED.iter().find(|(t, _)| *t == tag).unwrap().1
}

#[test]
fn files_are_read_without_a_complaint() {
    for (tag, source) in EMBEDDED {
        let (_, problems) = Locale::parse(tag, source, None);
        assert_eq!(problems, [], "{tag}.ftl");
        // The official reader agrees, and finds the same messages.
        let resource = fluent_syntax::parser::parse(source)
            .unwrap_or_else(|(_, errors)| panic!("{tag}.ftl: {errors:?}"));
        let official: BTreeSet<&str> = resource
            .body
            .iter()
            .filter_map(|entry| match entry {
                ast::Entry::Message(m) => {
                    Some(m.id.name).filter(|n| !VARIANTS.iter().any(|v| n.ends_with(v)))
                }
                ast::Entry::Junk { content } => panic!("{tag}.ftl: {content}"),
                _ => None,
            })
            .collect();
        assert_eq!(official, embedded(tag).keys().collect());
    }
}

#[test]
fn languages_say_the_same_things() {
    let (it, en) = (embedded(IT), embedded(EN));
    let (a, b): (BTreeSet<_>, BTreeSet<_>) = (it.keys().collect(), en.keys().collect());
    assert_eq!(
        a.difference(&b).collect::<Vec<_>>(),
        Vec::<&&str>::new(),
        "only in it.ftl"
    );
    assert_eq!(
        b.difference(&a).collect::<Vec<_>>(),
        Vec::<&&str>::new(),
        "only in en.ftl"
    );
    let mut wrong = Vec::new();
    for key in a {
        // A language may need a value the other leaves out only to choose a plural.
        if it.variables(key) != en.variables(key) {
            wrong.push(format!(
                "{key}: {:?} and {:?}",
                it.variables(key),
                en.variables(key)
            ));
        }
        for refers in it.refers(key).into_iter().chain(en.refers(key)) {
            assert!(en.has(refers), "{key} refers to {refers}");
        }
    }
    assert!(wrong.is_empty(), "different values:\n{}", wrong.join("\n"));
}

/// The words for Linux and Android stand beside those for Windows, in both languages, and use
/// the same values.
#[test]
fn variants_have_a_message_to_replace() {
    let read = |tag| crate::ftl::parse(source(tag)).messages;
    let (it, en) = (read(IT), read(EN));
    let values = |pattern| {
        let (mut names, mut refers) = (Vec::new(), Vec::new());
        crate::ftl::uses(pattern, &mut names, &mut refers);
        names.sort_unstable();
        names.dedup();
        names
    };
    let mut count = 0;
    for key in it.keys().chain(en.keys()) {
        let Some(base) = VARIANTS.iter().find_map(|v| key.strip_suffix(v)) else {
            continue;
        };
        count += 1;
        for (tag, messages) in [(IT, &it), (EN, &en)] {
            let variant = messages.get(key);
            let variant = variant.unwrap_or_else(|| panic!("{key} is missing in {tag}.ftl"));
            let replaced = messages.get(base);
            let replaced = replaced.unwrap_or_else(|| panic!("{key} replaces nothing in {tag}"));
            assert_eq!(values(variant), values(replaced), "{key} in {tag}.ftl");
        }
    }
    assert!(count > 40);
    let chosen = embedded(EN).text("theme-system");
    assert_eq!(chosen.contains("Windows"), cfg!(windows), "{chosen}");
}

#[test]
fn sections_stand_in_the_same_order() {
    let sections = |tag| -> Vec<&str> {
        source(tag)
            .lines()
            .filter(|l| l.starts_with("## "))
            .collect()
    };
    assert_eq!(sections(IT), sections(EN));
    // Where each message is, so that both files can be read side by side.
    let places = |tag| {
        let (mut section, mut out) = ("", BTreeMap::new());
        for line in source(tag).lines() {
            if line.starts_with("## ") {
                section = line;
            } else if let Some((key, _)) = line.split_once(" =")
                && !line.starts_with([' ', '#'])
            {
                out.insert(key, section);
            }
        }
        out
    };
    let (it, en) = (places(IT), places(EN));
    let moved: Vec<_> = it
        .iter()
        .filter(|(key, s)| en.get(*key).is_some_and(|o| o != *s))
        .collect();
    assert!(moved.is_empty(), "in different sections: {moved:?}");
}

#[test]
fn tone_and_punctuation() {
    let mut wrong = Vec::new();
    for (tag, source) in EMBEDDED {
        for (n, line) in source
            .lines()
            .enumerate()
            .filter(|(_, l)| !l.starts_with('#'))
        {
            let straight = line.contains('\'');
            let quotes = line.replace("{ \"", "").replace("\" }", "").contains('"');
            if line.contains('!')
                || straight
                || quotes
                || line.contains("...")
                || line.contains("  }")
            {
                wrong.push(format!("{tag}.ftl:{}: {line}", n + 1));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `appearance.text_scale` is `set-appearance-text-scale`, with a line of explanation.
#[test]
fn every_setting_has_a_title_and_a_line() {
    let en = embedded(EN);
    let mut missing = Vec::new();
    let mut need = |key: String| {
        if !en.has(&key) {
            missing.push(key);
        }
    };
    let both = |key: String| [format!("{key}-hint"), key];
    let settings = serde_json::to_value(Settings::default()).unwrap();
    for (section, value) in settings.as_object().unwrap() {
        match value.as_object() {
            // Shortcuts are a table of their own.
            Some(fields) if section != "shortcuts" => {
                need(format!("settings-{section}"));
                for field in fields.keys() {
                    both(format!("set-{section}-{field}").replace('_', "-"))
                        .into_iter()
                        .for_each(&mut need);
                }
            }
            _ if section == "language" => {
                both("set-language".to_owned())
                    .into_iter()
                    .for_each(&mut need);
            }
            _ => need(format!("settings-{section}")),
        }
    }
    let preferences = serde_json::to_value(Preferences::default()).unwrap();
    for field in preferences.as_object().unwrap().keys() {
        match field.as_str() {
            "adjust" => {
                for field in preferences["adjust"].as_object().unwrap().keys() {
                    need(format!("adjust-{field}"));
                }
            }
            "style" => {
                for field in preferences["style"].as_object().unwrap().keys() {
                    both(format!("pref-{field}"))
                        .into_iter()
                        .for_each(&mut need);
                }
            }
            // The name version 0.2 saved.
            "mode" => {
                both("pref-fit".to_owned()).into_iter().for_each(&mut need);
            }
            field => {
                both(format!("pref-{field}").replace('_', "-"))
                    .into_iter()
                    .for_each(&mut need);
            }
        }
    }
    assert!(
        missing.is_empty(),
        "add to it.ftl and en.ftl:\n{}",
        missing.join("\n")
    );
}

#[test]
fn every_choice_and_every_error_has_words() {
    let en = embedded(EN);
    use ErrorKind::*;
    let errors = [
        Cancelled,
        Timeout,
        Network,
        Offline,
        Challenge,
        RateLimited,
        Auth,
        NotFound,
        Unsupported,
        Invalid,
        Corrupt,
        Conflict,
        Storage,
        Database,
        Gpu,
        Worker,
        Load,
        Component,
        Permission,
        Integrity,
        Busy,
        Internal,
    ];
    let keys = names::all_keys()
        .into_iter()
        .chain(errors.map(ErrorKind::message_key));
    let missing: Vec<_> = keys.filter(|key| !en.has(key)).collect();
    assert!(missing.is_empty(), "{missing:?}");
}

fn rust_files(folder: &Path, out: &mut Vec<PathBuf>) {
    // Crates come and go while the application is being written.
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        if path.is_dir() {
            if path.file_name().is_none_or(|n| n != "target") {
                rust_files(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}
/// The text of the first literal at or after `at`, unless something else comes first.
fn literal(code: &str, at: usize) -> Option<&str> {
    let rest = code[at..]
        .trim_start()
        .trim_start_matches('&')
        .strip_prefix('"')?;
    let end = rest.find('"')?;
    let key = &rest[..end];
    let kebab = key
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    (kebab && !key.is_empty()).then_some(key)
}

/// Every key written in the code, with the place that uses it.
fn used() -> BTreeMap<String, String> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    rust_files(crates, &mut files);
    let mut keys = BTreeMap::new();
    for file in files {
        let own = file.starts_with(Path::new(env!("CARGO_MANIFEST_DIR")));
        let Ok(code) = std::fs::read_to_string(&file) else {
            continue;
        };
        // Tests make up keys.
        let code = code
            .split("#[cfg(test)]\nmod tests {")
            .next()
            .unwrap_or(&code)
            .replace("\r\n", "\n");
        let mut add = |key: &str, at: usize| {
            let line = code[..at].matches('\n').count() + 1;
            keys.entry(key.to_owned())
                .or_insert_with(|| format!("{}:{line}", file.display()));
        };
        let word = |at: usize| {
            code[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
        };
        if own {
            continue;
        }
        for call in ["t(", "t_args(", "tr!(", "message("] {
            for (at, _) in code.match_indices(call).filter(|(at, _)| !word(*at)) {
                if let Some(key) = literal(&code, at + call.len()) {
                    add(key, at);
                }
            }
        }
        // Element keys are written the same way: only errors are certain.
        for (at, _) in code.match_indices(".key(") {
            if let Some(key) = literal(&code, at + 5).filter(|k| k.starts_with("error-")) {
                add(key, at);
            }
        }
        for (at, _) in code.match_indices("Notice::new(") {
            if let Some(comma) = code[at..].find(',')
                && let Some(key) = literal(&code, at + comma + 1)
            {
                add(key, at);
            }
        }
        for (at, _) in code.match_indices("Command {") {
            if let Some(id) = code[at..].find("id: ").filter(|n| *n < 40)
                && let Some(key) = literal(&code, at + id + 4)
            {
                add(&format!("command-{key}"), at);
            }
        }
    }
    keys
}

#[test]
fn the_code_asks_only_for_what_exists() {
    let en = embedded(EN);
    let missing: Vec<String> = used()
        .into_iter()
        .filter(|(key, _)| !en.has(key))
        .map(|(key, place)| format!("{key}   {place}"))
        .collect();
    assert!(
        missing.is_empty(),
        "add to it.ftl and en.ftl:\n{}",
        missing.join("\n")
    );
}

/// An error message with a gap in it helps nobody: each value it shows must be named in the
/// file that makes the error.
#[test]
fn errors_bring_the_values_their_messages_show() {
    let en = embedded(EN);
    let mut wrong = Vec::new();
    for (key, place) in used()
        .into_iter()
        .filter(|(key, _)| key.starts_with("error-"))
    {
        let Some((file, _)) = place.rsplit_once(':') else {
            continue;
        };
        let code = std::fs::read_to_string(file).unwrap_or_default();
        for name in en.variables(&key) {
            if !code.contains(&format!("\"{name}\"")) {
                wrong.push(format!("{key} shows {name}, unknown to {place}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Not a failure while screens are being written: `cargo test -p sumiya-i18n -- --ignored
/// --nocapture unused` lists what nothing mentions.
#[test]
#[ignore = "a list to read, not a check"]
fn unused_messages() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    rust_files(crates, &mut files);
    let code: String = files
        .iter()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .collect();
    let used = used();
    let mut keys: Vec<&str> = embedded(EN)
        .keys()
        .filter(|key| {
            // Keys made of parts: names of languages, settings, months.
            let made = [
                "lang-",
                "month",
                "weekday",
                "set-",
                "settings-",
                "pref-",
                "adjust-",
                "size-",
                "key-",
                "metric-",
                "log-",
            ];
            !made.iter().any(|m| key.starts_with(m))
                && !used.contains_key(*key)
                && !code.contains(&format!("\"{key}\""))
        })
        .collect();
    keys.sort_unstable();
    println!(
        "{} messages nothing mentions:\n{}",
        keys.len(),
        keys.join("\n")
    );
}

/// The language is one for the whole program, so everything about changing it is here.
#[test]
fn languages_change_while_running() {
    let folder = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(folder.path().join(name), text).unwrap();
    write(
        "fr.ftl",
        "language-self = Français\ncancel = Annuler\nformat-group = { \" \" }\nformat-decimal = ,\njunk\n",
    );
    write("it.ftl", "cancel = Lascia stare\n");
    write("not a tag.ftl", "a = b");
    set_folder(folder.path());

    assert_eq!(set_language("en-GB"), "en");
    let before = generation();
    assert_eq!(
        (t("cancel"), number(1234.5)),
        ("Cancel".into(), "1,234.5".into())
    );
    assert_eq!(set_language("fr-CA"), "fr");
    assert!(generation() > before);
    assert_eq!(
        (t("cancel"), number(1234.5)),
        ("Annuler".into(), "1 234,5".into())
    );
    // What a translation lacks comes in English.
    assert_eq!(tr!("chapters-count", count = 1), "1 chapter");
    assert_eq!(set_language("it"), "it");
    assert_eq!(
        (t("cancel"), t("close")),
        ("Lascia stare".into(), "Chiudi".into())
    );
    assert_eq!(tr!("chapters-count", count = 1500), "1.500 capitoli");
    assert_eq!(
        (command("library"), percent(0.996_f32)),
        ("Vai alla libreria".into(), "99%".into())
    );
    let e = sumiya_core::Error::new(ErrorKind::Conflict, "x")
        .key("error-name-taken")
        .arg("name", "Azione");
    assert_eq!(error(&e), "“Azione” esiste già");
    let names: Vec<String> = languages().into_iter().map(|(_, name)| name).collect();
    assert_eq!(names, ["Italiano", "English", "Français"]);

    assert_eq!(set_language("xx"), "en");
    assert_eq!(set_language(PSEUDO), PSEUDO);
    assert!(t("cancel").starts_with('['));
    // Other threads see the change as well.
    assert!(
        std::thread::spawn(|| t("cancel").starts_with('['))
            .join()
            .unwrap()
    );
    let system = system_languages();
    println!(
        "the system speaks {system:?}, Sumiya chooses {}",
        set_language("")
    );
    #[cfg(windows)]
    assert!(!system.is_empty());
}

#[test]
fn summer_time_follows_the_date() {
    let day = |month| sumiya_core::Day::from_civil(2026, month, 15).start(0);
    let (winter, summer) = (local_offset(day(1)), local_offset(day(7)));
    println!("east of UTC by {winter} s in January, {summer} s in July");
    assert!(winter % 900 == 0 && (summer - winter).abs() <= 7200);
}
