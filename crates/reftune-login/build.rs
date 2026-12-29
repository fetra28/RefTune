//! Memberi exe Windows ikon dan informasi versi.
fn main() {
    const ICON: &str = "../../assets/logo.ico";
    println!("cargo:rerun-if-changed={ICON}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    winresource::WindowsResource::new()
        .set_icon(ICON)
        .set("ProductName", "RefTune")
        .set("FileDescription", "RefTune sign-in")
        .set("CompanyName", "RefTune Contributors")
        .set("LegalCopyright", "RefTune Contributors, MIT OR Apache-2.0")
        .compile()
        .unwrap();
}
