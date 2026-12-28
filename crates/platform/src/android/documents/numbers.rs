//! A document may keep its number even when it moves. A new listing replaces the old one,
//! including what it said about names the folder no longer has.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

pub(super) type Listing = HashMap<String, Option<String>>;

#[derive(Default)]
pub(super) struct Numbers {
    folders: HashMap<PathBuf, Listing>,
    count: usize,
}

impl Numbers {
    pub(super) fn get(&self, path: &Path) -> std::io::Result<Option<&String>> {
        let find = || {
            self.folders
                .get(path.parent()?)?
                .get(path.file_name()?.to_str()?)
        };
        match find() {
            Some(None) => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "ambiguous document name",
            )),
            other => Ok(other.and_then(Option::as_ref)),
        }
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
        let one =
            |number: &str, name: &str| Listing::from([(name.to_owned(), Some(number.to_owned()))]);
        numbers.replace(root, one("7", "Series"));
        numbers.replace(&series, one("42", "one.cbz"));
        assert_eq!(numbers.get(&first).unwrap().unwrap(), "42");
        numbers.replace(&series, one("42", "two.cbz"));
        assert_eq!(numbers.get(&first).unwrap(), None);
        assert_eq!(numbers.get(&other).unwrap().unwrap(), "42");
        numbers.replace(root, one("7", "Elsewhere"));
        assert_eq!(numbers.get(&other).unwrap(), None);
    }

    #[test]
    fn duplicate_names_do_not_hide_another_book_or_let_a_writer_pick_one() {
        let ids = Listing::from([
            ("same".to_owned(), None),
            ("book.cbz".to_owned(), Some("2".to_owned())),
        ]);
        let root = Path::new("/documents/grant/Books");
        let mut numbers = Numbers::default();
        numbers.replace(root, ids);
        assert!(numbers.get(&root.join("same")).is_err());
        assert_eq!(numbers.get(&root.join("book.cbz")).unwrap().unwrap(), "2");
    }
}
