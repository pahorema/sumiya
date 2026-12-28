mod common;

use std::{io::ErrorKind, path::Path};
use sumiya_files::{Pending, create_folders, exists, recover, retain_folder};

#[test]
fn a_name_is_never_a_partial_copy_even_after_a_lost_connection() {
    let drive = common::provide();
    let root = Path::new(common::ROOT);
    let disk = tempfile::tempdir().unwrap();
    for folder in [root, disk.path()] {
        let parent = create_folders(folder, &folder.join("books/series")).unwrap();
        let name = parent.join("chapter.cbz");
        let original = Pending::bytes(&name, b"old edition").unwrap();
        assert!(!exists(&name).unwrap());
        original.create().unwrap();
        let race = Pending::bytes(&name, b"late")
            .unwrap()
            .create()
            .unwrap_err();
        assert_eq!(race.kind(), ErrorKind::AlreadyExists);
        let contents = || {
            let mut file = sumiya_files::open_fresh(&name).unwrap();
            std::io::read_to_string(&mut file).unwrap()
        };
        let replacement = Pending::bytes(&name, b"revised").unwrap();
        assert_eq!(contents(), "old edition");
        replacement.replace().unwrap();
        assert_eq!(contents(), "revised");
        if folder == root {
            drive.lock().unwrap().truncate = true;
            assert!(Pending::bytes(&name, b"partial").is_err());
            assert_eq!(contents(), "revised");
            drive.lock().unwrap().truncate = false;
            let upload = Pending::bytes(&name, b"new").unwrap();
            sumiya_files::clear_transfers().unwrap();
            assert!(
                sumiya_files::files(&parent)
                    .unwrap()
                    .iter()
                    .any(|e| e.name.ends_with(".part"))
            );
            drive.lock().unwrap().interrupted = true;
            assert!(upload.replace().is_err());
            assert_eq!(
                exists(&name).unwrap_err().kind(),
                ErrorKind::PermissionDenied
            );
            drive.lock().unwrap().absent = false;
            drive.lock().unwrap().interrupted = false;
            recover(&name).unwrap();
            sumiya_files::clear_transfers().unwrap();
            assert_eq!(sumiya_files::files(&parent).unwrap().len(), 1);
            assert_eq!(contents(), "revised");
        }
        sumiya_files::remove_file(&name).unwrap();
        assert!(!exists(&name).unwrap());
    }
    drive.lock().unwrap().rename = true;
    assert!(retain_folder(root).is_err());
    assert!(create_folders(root, &root.join("../outside")).is_err());
}
