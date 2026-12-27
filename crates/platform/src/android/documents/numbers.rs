//! A document may keep its number even when it moves. A new listing replaces the old one,
//! including what it said about names the folder no longer has.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

type Listing = HashMap<String, String>;

#[derive(Default)]
pub(super) struct Numbers {
    folders: HashMap<PathBuf, Listing>,
    count: usize,
}

impl Numbers {
    pub(super) fn get(&self, path: &Path) -> Option<&String> {
        self.folders
            .get(path.parent()?)?
            .get(path.file_name()?.to_str()?)
    }

    pub(super) fn replace(&mut self, path: &Path, names: Listing) {
        if let Some(old) = self.folders.remove(path) {
            self.count -= old.len();
            // Forget the contents of renamed or replaced subfolders as well.
            if old.iter().any(|(name, id)| names.get(name) != Some(id)) {
                self.folders.retain(|folder, listing| {
                    let child = folder
                        .strip_prefix(path)
                        .ok()
                        .and_then(|p| p.iter().next()?.to_str());
                    let keep = child.is_none_or(|name| names.get(name) == old.get(name));
                    if !keep {
                        self.count -= listing.len();
                    }
                    keep
                });
            }
        }
        if self.count > 50_000 {
            self.folders.clear();
            self.count = 0;
        }
        if !names.is_empty() {
            self.count += names.len();
            self.folders.insert(path.to_owned(), names);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renaming_a_book_or_its_folder_retires_the_old_path_even_with_a_stable_id() {
        let mut numbers = Numbers::default();
        let root = Path::new("/documents/grant/Books");
        let series = root.join("Series");
        let first = series.join("one.cbz");
        let other = series.join("two.cbz");
        numbers.replace(root, Listing::from([("Series".into(), "7".into())]));
        numbers.replace(&series, Listing::from([("one.cbz".into(), "42".into())]));
        assert_eq!(numbers.get(&first).unwrap(), "42");
        numbers.replace(&series, Listing::from([("two.cbz".into(), "42".into())]));
        assert_eq!(numbers.get(&first), None);
        assert_eq!(numbers.get(&other).unwrap(), "42");
        numbers.replace(root, Listing::from([("Elsewhere".into(), "7".into())]));
        assert_eq!(numbers.get(&other), None);
    }
}
