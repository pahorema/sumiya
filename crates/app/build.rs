//! Icon, version and manifest of the program.
fn main() {
    println!("cargo:rerun-if-changed=assets/sumiya.ico");
    println!("cargo:rerun-if-changed=assets/sumiya.manifest");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    // Windows gives the first thread one megabyte. Without optimisation the interface
    // framework needs more than that to open a window.
    println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("assets/sumiya.ico")
        .set_manifest_file("assets/sumiya.manifest")
        .set("ProductName", "Sumiya")
        .set("FileDescription", "Sumiya")
        .set("LegalCopyright", "")
        .set("OriginalFilename", "sumiya.exe");
    if let Err(e) = resource.compile() {
        panic!("Windows resources: {e}");
    }
}
