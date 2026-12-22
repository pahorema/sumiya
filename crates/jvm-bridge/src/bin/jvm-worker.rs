//! The worker alone, for the tests of this crate and of `sumiya-extensions`. The
//! application runs the same function when it is started with `--jvm`.
fn main() {
    if let Err(e) = sumiya_jvm::worker_main() {
        eprintln!("{e:#}");
        std::process::exit(3);
    }
}
