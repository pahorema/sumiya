//! What can only be seen with a desktop. Run by hand:
//! `cargo test -p sumiya-platform --test desktop -- --ignored --nocapture --test-threads=1`
use std::time::Duration;
use sumiya_core::{ChapterId, MangaId};
use sumiya_platform::*;

const TEST_APP: &str = "Sumiya.Test";

/// An identity of its own, taken away at the end however the test goes.
struct Identity;
#[cfg(not(windows))]
impl Identity {
    fn new() -> Self {
        Self
    }
}
#[cfg(not(windows))]
impl Drop for Identity {
    fn drop(&mut self) {
        let _ = Toaster::new(TEST_APP).and_then(|t| t.remove_all());
    }
}
#[cfg(windows)]
impl Identity {
    fn new() -> Self {
        const TEST_KEY: &str = r"Software\Classes\AppUserModelId\Sumiya.Test";
        let key = windows_registry::CURRENT_USER.create(TEST_KEY).unwrap();
        key.set_string("DisplayName", "Sumiya, prova").unwrap();
        Self
    }
}
#[cfg(windows)]
impl Drop for Identity {
    fn drop(&mut self) {
        let _ = Toaster::new(TEST_APP).and_then(|t| t.remove_all());
        // Ours, and what Windows notes about a sender it has seen.
        for parent in [
            r"Software\Classes\AppUserModelId",
            r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings",
        ] {
            let parent = windows_registry::CURRENT_USER
                .options()
                .read()
                .write()
                .access(0x0001_0000)
                .open(parent)
                .unwrap();
            let _ = parent.remove_tree(TEST_APP);
        }
    }
}
/// The notification centre is another process: give it a moment.
fn eventually(what: &str, check: impl Fn() -> bool) {
    for _ in 0..50 {
        if check() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("{what}");
}

#[test]
#[ignore = "shows notifications on the desktop"]
fn notifications_come_move_and_go() {
    let _identity = Identity::new();
    let toaster = Toaster::new(TEST_APP).unwrap();
    println!("status {:?}", toaster.status().unwrap());
    toaster.remove_all().unwrap();
    let toast = |tag: &str| Toast {
        heading: Some("Nuovi capitoli".into()),
        buttons: vec![
            (
                "Scarica".into(),
                Launch::Save(vec![ChapterId(1), ChapterId(2)]),
            ),
            (
                "Segna come letto".into(),
                Launch::MarkRead(vec![ChapterId(1), ChapterId(2)]),
            ),
        ],
        expires: Some(Duration::from_secs(60)),
        ..Toast::new(
            "releases",
            tag,
            // Plasma refuses two that say the same at the same time.
            format!("Prova & <titolo> {{value}} {tag}"),
            "2 nuovi capitoli",
            Launch::Manga(MangaId(1)),
        )
    };
    toaster.show(&toast("one")).unwrap();
    toaster.show(&toast("two")).unwrap();
    eventually("two notifications", || toaster.shown().unwrap() == 2);
    // The same tag replaces.
    toaster.show(&toast("two")).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(toaster.shown().unwrap(), 2);
    toaster.remove("releases", "one").unwrap();
    eventually("one left", || toaster.shown().unwrap() == 1);

    let progress = |done: u32| ToastProgress {
        toast: Toast::new(
            "downloads",
            "queue",
            "Download dei capitoli",
            "Prova",
            Launch::Downloads,
        ),
        fraction: Some(done as f32 / 10.),
        amount: format!("{done} di 10"),
        status: "Download".into(),
    };
    toaster.show_progress(&progress(0), false).unwrap();
    eventually("the bar", || toaster.shown().unwrap() == 2);
    for done in 1..=10 {
        assert!(
            toaster.update_progress(&progress(done)).unwrap(),
            "step {done}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    toaster.remove_group("downloads").unwrap();
    eventually("the bar is gone", || toaster.shown().unwrap() == 1);
    assert!(!toaster.update_progress(&progress(1)).unwrap(), "put away");
    toaster.remove_all().unwrap();
    eventually("nothing left", || toaster.shown().unwrap() == 0);
}

#[test]
#[ignore = "writes one entry in the recent files of the desktop and removes ours"]
fn recent_files_are_added_and_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("prova.cbz");
    std::fs::write(&file, b"x").unwrap();
    remember_file(&file).unwrap();
    clear_recent().unwrap();
}

/// A click on a notification, an entry of the jump list, the end of a sign-in: all of them
/// are links that the system turns into a command line. On Linux run it with `XDG_DATA_HOME`
/// set to an empty folder.
#[test]
#[ignore = "registers the sumiya: links for the current user while it runs"]
fn links_start_the_application() {
    let dir = tempfile::Builder::new()
        .prefix("Sumiya è ")
        .tempdir()
        .unwrap();
    // Stands in for the program: writes down what it was started with.
    let seen = dir.path().join("seen.txt");
    let (name, script) = if cfg!(windows) {
        ("sumiya.cmd", "@echo off\r\n>\"%~dp0seen.txt\" echo %1\r\n")
    } else {
        (
            "sumiya",
            "#!/bin/sh\necho \"$1\" > \"$(dirname \"$0\")/seen.txt\"\n",
        )
    };
    let program = dir.path().join(name);
    std::fs::write(&program, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let shell = Shell::new(&program);
    assert_eq!(
        shell.identity(),
        Registered::No,
        "leave a real registration alone"
    );
    struct Undo<'a>(&'a Shell);
    impl Drop for Undo<'_> {
        fn drop(&mut self) {
            self.0.unregister_identity().unwrap();
        }
    }
    shell.register_identity(None).unwrap();
    let _undo = Undo(&shell);
    assert_eq!(shell.identity(), Registered::Ours);
    let wanted = Launch::MarkRead(vec![ChapterId(7), ChapterId(8)]);
    // The way a browser and the notification centre open a link.
    let (opener, arguments): (_, &[&str]) = if cfg!(windows) {
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else {
        ("gio", &["open"])
    };
    let status = std::process::Command::new(opener)
        .args(arguments)
        .arg(wanted.link().unwrap())
        .status()
        .unwrap();
    assert!(status.success());
    eventually("the program was started", || {
        std::fs::read_to_string(&seen).is_ok_and(|text| text.contains("read"))
    });
    let text = std::fs::read_to_string(&seen).unwrap();
    println!("started with {}", text.trim());
    let request = Request::parse([text.trim().trim_matches('"')], None);
    assert_eq!(request.launches, [wanted]);
}
