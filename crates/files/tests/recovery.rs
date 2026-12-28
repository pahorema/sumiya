mod common;

use std::{
    io::ErrorKind,
    path::Path,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use sumiya_files::{
    Pending, Sweep, clear_transfers, create_folders, exists, hold, open_fresh, recover,
};

// A process installs one provider. Give each scenario an empty tree of its own.
static DRIVE: LazyLock<Mutex<Arc<Mutex<common::Drive>>>> =
    LazyLock::new(|| Mutex::new(common::provide()));
fn run(test: impl FnOnce(&Path, &Arc<Mutex<common::Drive>>)) {
    let root = Path::new(common::ROOT);
    let drive = DRIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut empty = common::Drive::default();
    empty.items.insert(root.to_owned(), None);
    *drive.lock().unwrap() = empty;
    test(root, &drive);
}

#[test]
fn a_late_reply_is_not_a_second_copy() {
    run(|root, drive| {
        let path = root.join("book.cbz");
        let upload = Pending::bytes(&path, b"complete").unwrap();
        drive.lock().unwrap().timed_out_after = true;
        upload.create().unwrap();
        assert_eq!(
            std::io::read_to_string(open_fresh(&path).unwrap()).unwrap(),
            "complete"
        );
        let second = root.join("other.cbz");
        let upload = Pending::bytes(&second, b"other").unwrap();
        drive.lock().unwrap().fail_meta_once = Some(second.clone());
        upload.create().unwrap();
        assert_eq!(
            std::io::read_to_string(open_fresh(&second).unwrap()).unwrap(),
            "other"
        );
    });
}

#[test]
fn cancellation_can_leave_a_stalled_verification_without_waiting_for_a_descriptor() {
    run(|root, drive| {
        let path = root.join("verification.cbz");
        let ctl = sumiya_core::Ctl::new(sumiya_core::Priority::Visible);
        let token = ctl.cancel.clone();
        let (go, stalled) = std::sync::mpsc::channel();
        let (done, ended) = std::sync::mpsc::channel();
        drive.lock().unwrap().on_open = Some(Box::new(move || {
            token.cancel();
            let released = stalled
                .recv_timeout(std::time::Duration::from_secs(2))
                .is_ok();
            done.send(released).unwrap();
        }));
        let result = sumiya_core::Ctl::in_job(ctl.cancel, || Pending::bytes(&path, b"incomplete"));
        let _ = go.send(());
        assert!(
            ended
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap()
        );
        assert!(matches!(result, Err(e) if e.kind() == ErrorKind::ConnectionAborted));
        assert!(sumiya_files::files(root).unwrap().is_empty());
    });
}

#[test]
fn a_rename_landing_between_the_check_and_cleanup_still_publishes_once() {
    run(|root, drive| {
        let path = root.join("winner.cbz");
        let upload = Pending::bytes(&path, b"complete").unwrap();
        drive.lock().unwrap().race_removal = true;
        upload.create().unwrap();
        assert_eq!(
            std::io::read_to_string(open_fresh(&path).unwrap()).unwrap(),
            "complete"
        );
        assert_eq!(sumiya_files::files(root).unwrap().len(), 1);
    });
}

#[test]
fn a_series_deleted_during_repair_can_be_created_again() {
    run(|root, drive| {
        let series = root.join("Series");
        create_folders(root, &series).unwrap();
        let path = series.join("gone.cbz");
        Pending::bytes(&path, b"old").unwrap().create().unwrap();
        let upload = Pending::bytes(&path, b"repair").unwrap();
        drive.lock().unwrap().interrupted = true;
        assert!(upload.replace().is_err());
        {
            let mut d = drive.lock().unwrap();
            d.absent = false;
            d.interrupted = false;
            d.items.retain(|p, _| !p.starts_with(&series));
            d.away_root = Some(root.to_owned());
        }
        assert!(recover(&path).is_err());
        drive.lock().unwrap().away_root = None;
        recover(&path).unwrap();
        create_folders(root, &series).unwrap();
        Pending::bytes(&path, b"new").unwrap().create().unwrap();
        Pending::bytes(&path, b"repaired")
            .unwrap()
            .replace()
            .unwrap();
        assert_eq!(
            std::io::read_to_string(open_fresh(&path).unwrap()).unwrap(),
            "repaired"
        );
    });
}

#[test]
fn losing_a_provider_during_release_does_not_leave_a_permanent_lock() {
    run(|_, drive| {
        let root = Path::new("/documents/crash/Probe");
        drive.lock().unwrap().panic_release = true;
        assert!(std::panic::catch_unwind(|| Sweep::begin().release(root, false, || {})).is_err());
        Sweep::begin().release(root, false, || {}).unwrap();
        assert_eq!(drive.lock().unwrap().releases, 1);
    });
}

#[test]
fn cancellation_after_the_first_rename_does_not_strand_the_previous_book() {
    run(|root, drive| {
        let path = root.join("commit.cbz");
        Pending::bytes(&path, b"before").unwrap().create().unwrap();
        let ctl = sumiya_core::Ctl::new(sumiya_core::Priority::Visible);
        let token = ctl.cancel.clone();
        drive.lock().unwrap().on_rename = Some(Box::new(move || token.cancel()));
        sumiya_core::Ctl::in_job(ctl.cancel.clone(), || {
            Pending::bytes(&path, b"after").unwrap().replace().unwrap();
            assert_eq!(
                open_fresh(&path).unwrap_err().kind(),
                ErrorKind::ConnectionAborted
            );
        });
        assert_eq!(
            std::io::read_to_string(open_fresh(&path).unwrap()).unwrap(),
            "after"
        );
    });
}

#[test]
fn a_cancelled_create_keeps_the_receipt_even_if_the_file_appears_later() {
    run(|root, drive| {
        let path = root.join("cancelled.cbz");
        drive.lock().unwrap().cancel_create = true;
        assert!(Pending::bytes(&path, b"incomplete").is_err());
        let late = drive.lock().unwrap().late_create.take().unwrap();
        drive
            .lock()
            .unwrap()
            .items
            .insert(late.clone(), Some(b"cut".to_vec()));
        clear_transfers().unwrap();
        assert!(!exists(&late).unwrap());
    });
}

#[test]
fn another_profile_taking_the_name_does_not_destroy_the_old_book() {
    run(|root, drive| {
        let path = root.join("conflict.cbz");
        Pending::bytes(&path, b"previous")
            .unwrap()
            .create()
            .unwrap();
        let upload = Pending::bytes(&path, b"replacement").unwrap();
        drive.lock().unwrap().interrupted = true;
        assert!(upload.replace().is_err());
        {
            let mut d = drive.lock().unwrap();
            d.absent = false;
            d.interrupted = false;
            d.items
                .insert(path.clone(), Some(b"someone else's".to_vec()));
        }
        assert_eq!(recover(&path).unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!(
            std::io::read_to_string(open_fresh(&path).unwrap()).unwrap(),
            "someone else's"
        );
        drive.lock().unwrap().items.remove(&path);
        recover(&path).unwrap();
        assert_eq!(
            std::io::read_to_string(open_fresh(&path).unwrap()).unwrap(),
            "previous"
        );
        clear_transfers().unwrap();
    });
}

#[test]
fn an_interrupted_first_rename_is_rolled_back_before_the_next_read() {
    run(|root, drive| {
        let path = root.join("first.cbz");
        Pending::bytes(&path, b"original")
            .unwrap()
            .create()
            .unwrap();
        let upload = Pending::bytes(&path, b"replacement").unwrap();
        drive.lock().unwrap().timed_out_after = true;
        assert!(upload.replace().is_err());
        assert_eq!(
            std::io::read_to_string(open_fresh(&path).unwrap()).unwrap(),
            "original"
        );
        let upload = Pending::bytes(&path, b"replacement").unwrap();
        drive.lock().unwrap().delay_rename = true;
        assert!(upload.replace().is_err());
        assert_eq!(recover(&path).unwrap_err().kind(), ErrorKind::TimedOut);
        let (source, previous) = drive.lock().unwrap().pending.take().unwrap();
        let provider = sumiya_files::documents(&source).unwrap();
        provider.rename(&source, &previous).unwrap();
        recover(&path).unwrap();
        assert_eq!(
            std::io::read_to_string(open_fresh(&path).unwrap()).unwrap(),
            "original"
        );
    });
}

#[test]
fn a_card_taken_out_during_create_retains_the_cleanup_receipt() {
    run(|root, drive| {
        let path = root.join("partial.cbz");
        drive.lock().unwrap().cut_upload = true;
        assert!(Pending::bytes(&path, b"incomplete").is_err());
        drive.lock().unwrap().absent = false;
        let files = sumiya_files::files(root).unwrap();
        assert!(files.iter().any(|e| e.name.ends_with(".part")));
        clear_transfers().unwrap();
        assert!(sumiya_files::files(root).unwrap().is_empty());
    });
}

#[test]
fn a_create_landing_after_cleanup_is_known_at_the_next_start() {
    run(|root, drive| {
        let path = root.join("late.cbz");
        drive.lock().unwrap().delay_create = true;
        assert!(Pending::bytes(&path, b"incomplete").is_err());
        let late = drive.lock().unwrap().late_create.take().unwrap();
        drive
            .lock()
            .unwrap()
            .items
            .insert(late.clone(), Some(b"cut".to_vec()));
        clear_transfers().unwrap();
        assert!(!exists(&late).unwrap());
    });
}

#[test]
fn a_second_job_can_fill_a_folder_before_the_first_create_returns() {
    run(|root, drive| {
        let series = root.join("Series");
        let other = series.clone();
        let base = root.to_owned();
        drive.lock().unwrap().on_create = Some(Box::new(move || {
            create_folders(&base, &other).unwrap();
            Pending::bytes(&other.join("book.cbz"), b"kept")
                .unwrap()
                .create()
                .unwrap();
        }));
        create_folders(root, &series).unwrap();
        assert!(exists(&series.join("book.cbz")).unwrap());
    });
}

#[test]
fn drafts_uploads_and_a_commit_racing_a_sweep_all_keep_the_permission() {
    run(|root, drive| {
        let draft = hold(root).unwrap();
        let name = root.join("chapter.cbz");
        let transfer = Pending::bytes(&name, b"chapter").unwrap();
        let old = Sweep::begin();
        let checked = Arc::new(AtomicBool::new(false));
        let check = checked.clone();
        old.release(root, false, move || check.store(true, Ordering::SeqCst))
            .unwrap();
        drop(draft);
        assert!(!checked.load(Ordering::SeqCst));
        transfer.create().unwrap();
        assert!(checked.load(Ordering::SeqCst));
        old.release(root, false, || {}).unwrap();
        assert_eq!(drive.lock().unwrap().releases, 0);
        Sweep::begin()
            .release(root, false, || panic!("no user left"))
            .unwrap();
        assert_eq!(drive.lock().unwrap().releases, 1);
    });
}
