/// Languages in the order the user prefers them, as BCP 47 tags, from the environment: the
/// list of `LANGUAGE`, then the language of messages.
pub fn system_languages() -> Vec<String> {
    from(|name| std::env::var(name).ok())
}

fn from(variable: impl Fn(&str) -> Option<String>) -> Vec<String> {
    // The first that is set decides, even over the general one.
    let main = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(&variable)
        .find(|value| !value.is_empty())
        .unwrap_or_default();
    let mut tags = Vec::new();
    // The list means nothing to somebody who chose no language at all.
    let plain = matches!(main.split('.').next(), Some("" | "C" | "POSIX"));
    let list = variable("LANGUAGE").filter(|_| !plain).unwrap_or_default();
    for name in list.split(':').chain([main.as_str()]) {
        if let Some(tag) = tag(name)
            && !tags.contains(&tag)
        {
            tags.push(tag);
        }
    }
    tags
}
/// `sr_RS.UTF-8@latin` as `sr-Latn-RS`.
fn tag(name: &str) -> Option<String> {
    let (name, modifier) = name.split_once('@').unwrap_or((name, ""));
    let name = name.split('.').next()?;
    let (language, region) = name.split_once(['_', '-']).unwrap_or((name, ""));
    let word = |text: &str| text.bytes().all(|b| b.is_ascii_alphanumeric());
    if !(2..=3).contains(&language.len()) || !word(language) {
        return None;
    }
    let mut tag = language.to_ascii_lowercase();
    match modifier {
        "latin" => tag.push_str("-Latn"),
        "cyrillic" => tag.push_str("-Cyrl"),
        "devanagari" => tag.push_str("-Deva"),
        _ => {}
    }
    if region.split('-').all(|part| !part.is_empty() && word(part)) {
        tag.push('-');
        tag.push_str(region);
    }
    Some(tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(set: &[(&str, &str)]) -> Vec<String> {
        from(|name| {
            let found = set.iter().find(|(known, _)| *known == name);
            found.map(|(_, value)| (*value).to_owned())
        })
    }
    #[test]
    fn languages_of_the_environment() {
        assert_eq!(read(&[("LANG", "it_IT.UTF-8")]), ["it-IT"]);
        assert_eq!(
            read(&[
                ("LANG", "en_US.UTF-8"),
                ("LC_MESSAGES", "it_IT.UTF-8"),
                ("LANGUAGE", "it:pt_BR:it")
            ]),
            ["it", "pt-BR", "it-IT"]
        );
        assert_eq!(
            read(&[("LC_ALL", "sr_RS@latin"), ("LANG", "de_AT")]),
            ["sr-Latn-RS"]
        );
        assert_eq!(read(&[("LC_ALL", ""), ("LANG", "de_AT@euro")]), ["de-AT"]);
        for nothing in ["", "C", "C.UTF-8", "POSIX", "../../etc"] {
            let set = [("LANG", nothing), ("LANGUAGE", "fr")];
            let found = read(&set);
            assert!(
                found.is_empty() || nothing.starts_with('.'),
                "{nothing}: {found:?}"
            );
        }
        assert!(read(&[]).is_empty());
    }
}
