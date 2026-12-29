//! Memberi exe Windows ikon dan informasi versi.
#[path = "src/logo.rs"]
mod logo;

use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::ExtendedColorType;

fn main() {
    println!("cargo:rerun-if-changed=src/logo.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let frames: Vec<IcoFrame> = [16u32, 24, 32, 48, 64, 256]
        .into_iter()
        .map(|size| IcoFrame::as_png(&logo::rgba(size as usize), size, size, ExtendedColorType::Rgba8).unwrap())
        .collect();
    let path = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("reftune.ico");
    IcoEncoder::new(std::fs::File::create(&path).unwrap()).encode_images(&frames).unwrap();
    winresource::WindowsResource::new()
        .set_icon(path.to_str().unwrap())
        .set("ProductName", "RefTune")
        .set("FileDescription", "RefTune")
        .set("CompanyName", "RefTune Contributors")
        .set("LegalCopyright", "RefTune Contributors, MIT OR Apache-2.0")
        .compile()
        .unwrap();
}
