//! Logo RefTune. Dipakai untuk tray, dan oleh `build.rs` untuk ikon exe.

/// Lingkaran Rose dengan segitiga putar, sebagai RGBA.
pub fn rgba(size: usize) -> Vec<u8> {
    let center = (size as f32 - 1.) / 2.;
    let mut pixels = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = ((x as f32 - center) / center, (y as f32 - center) / center);
            let edge = ((1. - dx.hypot(dy)) * center).clamp(0., 1.);
            let triangle = dx > -0.3 && dy.abs() < (0.55 - dx) * 0.6;
            let [r, g, b] = if triangle { [255, 255, 255] } else { [0xd7, 0x12, 0x5c] };
            pixels.extend([r, g, b, (edge * 255.) as u8]);
        }
    }
    pixels
}
