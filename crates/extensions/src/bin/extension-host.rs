//! The two helper processes alone, for the tests of this crate. The application does the
//! same when it is started with these arguments.
fn main() {
    let result = match std::env::args().nth(1).as_deref() {
        Some("--jvm") => sumiya_jvm::worker_main(),
        Some("--webview") => sumiya_extensions::webview::run(),
        // Stands for a reader who passed the check and agreed: no window.
        Some("--agree") => {
            println!(
                r#"{{"Cookies":[
                {{"name":"clearance","value":"1","path":"/","secure":true,"http_only":true,"expires":null}},
                {{"name":"elsewhere","value":"1","path":"/admin","secure":true,"http_only":true,"expires":null}}]}}"#
            );
            Ok(())
        }
        _ => Err(sumiya_core::Error::new(
            sumiya_core::ErrorKind::Invalid,
            "--jvm or --webview",
        )),
    };
    if let Err(e) = result {
        eprintln!("{e:#}");
        std::process::exit(3);
    }
}
