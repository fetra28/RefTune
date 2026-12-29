//! Membuat ulang file di `assets/` setelah SVG-nya diubah: `cargo run -p reftune-app --example logo`.
use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::{ExtendedColorType, RgbaImage};
use resvg::{tiny_skia, usvg};
use std::path::Path;

fn draw(svg: &Path, size: u32) -> RgbaImage {
    let tree = usvg::Tree::from_data(&std::fs::read(svg).unwrap(), &usvg::Options::default()).unwrap();
    let mut pixels = tiny_skia::Pixmap::new(size, size).unwrap();
    let scale = size as f32 / tree.size().width();
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixels.as_mut());
    let straight = pixels.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    });
    RgbaImage::from_raw(size, size, straight.collect()).unwrap()
}

fn main() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let (large, small) = (assets.join("logo.svg"), assets.join("logo-small.svg"));
    draw(&large, 1024).save(assets.join("logo-1024.png")).unwrap();
    // Ikon tray tampil 16 sampai 32 px.
    draw(&small, 32).save(assets.join("logo-tray.png")).unwrap();
    let frames: Vec<IcoFrame> = [16, 20, 24, 32, 40, 48, 64, 128, 256]
        .into_iter()
        .map(|size| {
            let image = draw(if size <= 24 { &small } else { &large }, size);
            IcoFrame::as_png(&image, size, size, ExtendedColorType::Rgba8).unwrap()
        })
        .collect();
    IcoEncoder::new(std::fs::File::create(assets.join("logo.ico")).unwrap()).encode_images(&frames).unwrap();
}
