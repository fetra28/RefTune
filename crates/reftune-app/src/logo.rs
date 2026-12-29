//! Logo untuk tray. Gambarnya dibuat oleh `examples/logo.rs`; ikon exe diatur di `build.rs`.

/// (RGBA, lebar) dari gambar persegi.
pub fn tray() -> (Vec<u8>, u32) {
    let image = image::load_from_memory(include_bytes!("../../../assets/logo-tray.png")).expect("logo tray").to_rgba8();
    let width = image.width();
    (image.into_raw(), width)
}
