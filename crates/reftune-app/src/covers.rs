//! Gambar cover: diunduh sekali, disimpan di disk, dan dibatasi jumlahnya di memori.
use gpui_kit::{App, AppContext, Context, Entity, Global, Image, ImageFormat, RenderImage};
use image::imageops::{self, FilterType};
use image::{DynamicImage, Frame, RgbaImage};
use std::collections::HashMap;
use std::future::Future;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

const MAX_IN_MEMORY: usize = 200;
const MAX_DISK_BYTES: u64 = 200 * 1024 * 1024;
const MAX_DOWNLOAD_BYTES: usize = 4 * 1024 * 1024;
const RETRY_AFTER: Duration = Duration::from_secs(60);

enum Cover {
    Loading,
    Ready(Arc<RenderImage>),
    Failed(Instant),
}

pub struct Covers {
    covers: HashMap<String, (Cover, u64)>,
    uses: u64,
    dir: PathBuf,
    http: reqwest::Client,
    downloads: Arc<Semaphore>,
    refresh_pending: bool,
}

struct GlobalCovers(Entity<Covers>);
impl Global for GlobalCovers {}

pub fn init(dir: PathBuf, cx: &mut App) {
    let _ = std::fs::create_dir_all(&dir);
    let prune_dir = dir.clone();
    std::thread::spawn(move || prune(&prune_dir, MAX_DISK_BYTES));
    let http = reqwest::Client::builder().timeout(Duration::from_secs(15)).build().unwrap_or_default();
    let covers =
        cx.new(|_| Covers { covers: HashMap::new(), uses: 0, dir, http, downloads: Arc::new(Semaphore::new(6)), refresh_pending: false });
    cx.set_global(GlobalCovers(covers));
}

/// Gambar bila sudah siap; bila belum, pengunduhan dimulai dan jendela digambar ulang nanti.
pub fn get(url: &str, size: u32, cx: &mut App) -> Option<Arc<RenderImage>> {
    let covers = cx.global::<GlobalCovers>().0.clone();
    covers.update(cx, |covers, cx| covers.get(sized(url, size), cx))
}

impl Covers {
    fn get(&mut self, url: String, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        self.uses += 1;
        if let Some((cover, used)) = self.covers.get_mut(&url) {
            *used = self.uses;
            match cover {
                Cover::Ready(image) => return Some(image.clone()),
                Cover::Failed(at) if at.elapsed() > RETRY_AFTER => {}
                _ => return None,
            }
        }
        self.covers.insert(url.clone(), (Cover::Loading, self.uses));
        let (bytes, svg) = (self.bytes(url.clone()), cx.svg_renderer());
        let task = tokio::spawn(async move {
            let bytes = bytes.await?;
            tokio::task::spawn_blocking(move || Image::from_bytes(format_of(&bytes)?, bytes).to_image_data(svg).ok()).await.ok()?
        });
        cx.spawn(async move |this, cx| {
            let image = task.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                let cover = image.map_or_else(|| Cover::Failed(Instant::now()), Cover::Ready);
                this.covers.insert(url, (cover, this.uses));
                this.evict(cx);
                this.refresh_soon(cx);
            });
        })
        .detach();
        None
    }

    /// Isi file gambar, dari disk atau dari internet.
    fn bytes(&self, url: String) -> impl Future<Output = Option<Vec<u8>>> + Send + 'static {
        let mut hasher = DefaultHasher::new();
        url.hash(&mut hasher);
        let path = self.dir.join(format!("{:016x}.img", hasher.finish()));
        let (http, downloads) = (self.http.clone(), self.downloads.clone());
        async move {
            let _permit = downloads.acquire().await.ok()?;
            if let Ok(bytes) = tokio::fs::read(&path).await {
                return Some(bytes);
            }
            let response = http.get(&url).send().await.ok()?.error_for_status().ok()?;
            let bytes = response.bytes().await.ok().filter(|b| b.len() <= MAX_DOWNLOAD_BYTES)?.to_vec();
            format_of(&bytes)?;
            let _ = tokio::fs::write(&path, &bytes).await;
            Some(bytes)
        }
    }

    fn evict(&mut self, cx: &mut Context<Self>) {
        if self.covers.len() <= MAX_IN_MEMORY {
            return;
        }
        let mut used: Vec<u64> = self.covers.values().map(|(_, used)| *used).collect();
        used.sort_unstable();
        let oldest = used[used.len() - MAX_IN_MEMORY * 3 / 4];
        let removed: Vec<String> = self.covers.iter().filter(|(_, (_, used))| *used < oldest).map(|(url, _)| url.clone()).collect();
        for url in removed {
            if let Some((Cover::Ready(image), _)) = self.covers.remove(&url) {
                cx.defer(move |cx| cx.drop_image(image, None));
            }
        }
    }

    /// Banyak cover selesai hampir bersamaan; jendela cukup digambar ulang sekali.
    fn refresh_soon(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.refresh_pending, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(60)).await;
            let _ = this.update(cx, |this, cx| {
                this.refresh_pending = false;
                cx.refresh_windows();
            });
        })
        .detach();
    }
}

/// Gambar untuk layar putar. Tidak masuk cache di atas karena ukurannya besar.
#[derive(Clone)]
pub struct Backdrop {
    pub art: Arc<RenderImage>,
    /// Cover yang diblur dan digelapkan: transparan di kiri, utuh mulai `VEIL_END`.
    pub veil: Arc<RenderImage>,
    /// Seperti `veil`, tetapi utuh seluruhnya.
    pub wash: Arc<RenderImage>,
}

const ART_SIZE: u32 = 1080;
const VEIL_SIZE: (u32, u32) = (320, 180);
/// Lebih rapat daripada `veil`, karena tepinya terlihat di sudut halaman lirik.
const WASH_SIZE: (u32, u32) = (640, 360);
const VEIL_START: f32 = 0.30;
pub const VEIL_END: f32 = 0.54;
/// Luminans tertinggi latar, supaya teks putih tetap berkontras 4,5:1.
const MAX_LUMINANCE: f32 = 0.17;
/// Kebalikannya untuk latar jendela di mode terang: bagian tergelap diangkat ke nilai ini.
const MIN_LIGHT: f32 = 0.785;
/// Tidak sampai putih, supaya panel kaca yang lebih terang tetap terlihat tepinya.
const MIST: f32 = 0.88;
const GLASS_COVER: u32 = 160;

/// Hasilnya `None` bila cover tidak dapat diunduh atau dibaca.
pub fn backdrop(url: &str, cx: &App) -> impl Future<Output = Option<Backdrop>> + 'static {
    let bytes = cx.global::<GlobalCovers>().0.read(cx).bytes(sized(url, ART_SIZE));
    let task = tokio::spawn(async move {
        let bytes = bytes.await?;
        tokio::task::spawn_blocking(move || {
            let art = square(image::load_from_memory(&bytes).ok()?);
            let dim = dimmed(&art);
            let wash = imageops::resize(&dim, WASH_SIZE.0, WASH_SIZE.1, FilterType::CatmullRom);
            Some(Backdrop { veil: render_image(veil(dim)), wash: render_image(wash), art: render_image(art) })
        })
        .await
        .ok()?
    });
    async move { task.await.ok().flatten() }
}

/// Latar jendela di balik panel kaca: cover yang diblur, digelapkan atau dicerahkan mengikuti mode warna.
pub fn glass(url: &str, dark: bool, cx: &App) -> impl Future<Output = Option<Arc<RenderImage>>> + 'static {
    let bytes = cx.global::<GlobalCovers>().0.read(cx).bytes(sized(url, GLASS_COVER));
    let task = tokio::spawn(async move {
        let bytes = bytes.await?;
        tokio::task::spawn_blocking(move || {
            let art = square(image::load_from_memory(&bytes).ok()?);
            let soft = if dark { dimmed(&art) } else { brightened(&art) };
            Some(render_image(imageops::resize(&soft, WASH_SIZE.0, WASH_SIZE.1, FilterType::CatmullRom)))
        })
        .await
        .ok()?
    });
    async move { task.await.ok().flatten() }
}

fn render_image(mut image: RgbaImage) -> Arc<RenderImage> {
    // GPUI menyimpan piksel sebagai BGRA.
    image.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
    Arc::new(RenderImage::new(vec![Frame::new(image)]))
}

fn square(image: DynamicImage) -> RgbaImage {
    let (width, height) = (image.width(), image.height());
    // Thumbnail video YouTube 4:3 berisi gambar 16:9 dengan pita hitam di atas dan bawah.
    let content = if width * 3 == height * 4 { width * 9 / 16 } else { height };
    let side = width.min(content).max(1);
    image.crop_imm((width - side) / 2, (height - side) / 2, side, side).into_rgba8()
}

fn blurred(art: &RgbaImage) -> RgbaImage {
    let small = imageops::blur(&imageops::resize(art, 32, 32, FilterType::Triangle), 2.5);
    imageops::resize(&small, VEIL_SIZE.0, VEIL_SIZE.1, FilterType::CatmullRom)
}

fn luminance(p: &image::Rgba<u8>) -> f32 {
    let linear = |c: u8| (c as f32 / 255.).powf(2.2);
    0.2126 * linear(p[0]) + 0.7152 * linear(p[1]) + 0.0722 * linear(p[2])
}

/// Cover yang diblur dan dicampur warna kabut terang, supaya teks gelap terbaca di atasnya.
fn brightened(art: &RgbaImage) -> RgbaImage {
    let mut light = blurred(art);
    let darkest = light.pixels().map(luminance).fold(1., f32::min).powf(1. / 2.2);
    let keep = ((MIST - MIN_LIGHT) / (MIST - darkest.min(MIN_LIGHT))).min(0.45);
    for pixel in light.pixels_mut() {
        // Campuran kabut memudarkan warna, jadi warnanya dikuatkan dulu.
        let gray = luminance(pixel).powf(1. / 2.2) * 255.;
        for channel in &mut pixel.0[..3] {
            let vivid = (gray + (*channel as f32 - gray) * 1.8).clamp(0., 255.);
            *channel = (MIST * 255. + (vivid - MIST * 255.) * keep) as u8;
        }
        // Warna yang dikuatkan bisa menjadi lebih gelap, jadi batasnya diperiksa lagi.
        let light = luminance(pixel).powf(1. / 2.2);
        let lift = ((MIN_LIGHT - light) / (1. - light)).max(0.);
        for channel in &mut pixel.0[..3] {
            *channel += ((255 - *channel) as f32 * lift) as u8;
        }
    }
    light
}

/// Cover yang diblur dan digelapkan.
fn dimmed(art: &RgbaImage) -> RgbaImage {
    let mut dim = blurred(art);
    let brightest = dim.pixels().map(luminance).fold(0., f32::max);
    let shade = (MAX_LUMINANCE / brightest.max(MAX_LUMINANCE)).powf(1. / 2.2).min(0.8);
    for pixel in dim.pixels_mut() {
        for channel in &mut pixel.0[..3] {
            *channel = (*channel as f32 * shade) as u8;
        }
    }
    dim
}

fn veil(mut dim: RgbaImage) -> RgbaImage {
    let last = (dim.width() - 1) as f32;
    for (x, _, pixel) in dim.enumerate_pixels_mut() {
        let share = ((x as f32 / last - VEIL_START) / (VEIL_END - VEIL_START)).clamp(0., 1.);
        pixel.0[3] = (share * share * (3. - 2. * share) * 255.) as u8;
    }
    dim
}

fn format_of(bytes: &[u8]) -> Option<ImageFormat> {
    match bytes {
        [0xff, 0xd8, ..] => Some(ImageFormat::Jpeg),
        [0x89, b'P', ..] => Some(ImageFormat::Png),
        [b'R', b'I', b'F', b'F', ..] => Some(ImageFormat::Webp),
        _ => None,
    }
}

/// Server gambar Google menerima ukuran di akhir URL; alamat lain dipakai apa adanya.
fn sized(url: &str, size: u32) -> String {
    match url.rsplit_once("=w") {
        Some((base, _)) if url.contains("googleusercontent.com") || url.contains("ggpht.com") => format!("{base}=w{size}-h{size}-l90-rj"),
        _ => url.to_string(),
    }
}

fn prune(dir: &std::path::Path, limit: u64) {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| f.metadata().ok().map(|m| (m.modified().ok(), m.len(), f.path())))
        .filter(|(_, _, path)| path.extension().is_some_and(|e| e == "img"))
        .collect();
    files.sort();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    for (_, len, path) in files {
        if total <= limit {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= len;
        }
    }
}

/// Warna latar yang mungkin muncul dari cover apa pun, untuk memeriksa kontras teks di atas kaca.
#[cfg(test)]
pub fn glass_samples(dark: bool) -> Vec<[u8; 3]> {
    const STEPS: [u8; 3] = [0, 128, 255];
    let colors = STEPS.iter().flat_map(|r| STEPS.iter().flat_map(move |g| STEPS.iter().map(move |b| [*r, *g, *b, 255])));
    colors
        .map(|color| {
            let art = RgbaImage::from_pixel(32, 32, image::Rgba(color));
            let soft = if dark { dimmed(&art) } else { brightened(&art) };
            let [r, g, b, _] = soft.get_pixel(160, 90).0;
            [r, g, b]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_are_requested_in_the_size_needed() {
        let url = "https://lh3.googleusercontent.com/abc=w60-h60-l90-rj";
        assert_eq!(sized(url, 320), "https://lh3.googleusercontent.com/abc=w320-h320-l90-rj");
        assert_eq!(sized("https://i.ytimg.com/vi/a/hq=w1.jpg", 320), "https://i.ytimg.com/vi/a/hq=w1.jpg");
    }

    #[test]
    fn white_text_stays_readable_on_any_cover() {
        for color in [[255, 255, 255, 255], [250, 220, 0, 255], [10, 10, 10, 255]] {
            let veil = veil(dimmed(&RgbaImage::from_pixel(300, 300, image::Rgba(color))));
            let (left, right) = (veil.get_pixel(0, 90).0, veil.get_pixel(VEIL_SIZE.0 - 1, 90).0);
            assert_eq!((left[3], right[3]), (0, 255));
            let channel = |c: u8| match c as f32 / 255. {
                c if c <= 0.04045 => c / 12.92,
                c => ((c + 0.055) / 1.055).powf(2.4),
            };
            let luminance = 0.2126 * channel(right[0]) + 0.7152 * channel(right[1]) + 0.0722 * channel(right[2]);
            assert!(1.05 / (luminance + 0.05) >= 4.5, "{color:?} -> {right:?}");
        }
    }

    #[test]
    fn video_thumbnails_lose_their_black_bars() {
        let sizes = [(480, 360), (1280, 720), (1080, 1080)].map(|(w, h)| square(DynamicImage::new_rgb8(w, h)).dimensions());
        assert_eq!(sizes, [(270, 270), (720, 720), (1080, 1080)]);
    }

    #[test]
    fn disk_cache_keeps_other_files_and_stays_small() {
        let dir = std::env::temp_dir().join(format!("reftune-covers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["a.img", "b.img", "lagu.jpg"] {
            std::fs::write(dir.join(name), [0; 10]).unwrap();
        }
        prune(&dir, 10);
        assert!(dir.join("lagu.jpg").exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
