//! The window as a program of its own. On Linux it is one, beside the application: only this
//! one needs WebKitGTK, and the application starts without. On Windows the application does
//! the same when it is started with `--webview`.
#![forbid(unsafe_code)]

fn main() {
    if let Err(e) = sumiya_webview::run() {
        eprintln!("{e:#}");
        std::process::exit(3);
    }
}
