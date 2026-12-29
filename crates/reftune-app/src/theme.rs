use gpui_kit::component::{ActiveTheme, Theme, ThemeMode};
use gpui_kit::{hsla, px, rgb, transparent_black, App, Hsla};
use reftune_storage::Database;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Preset {
    #[default]
    Rose,
    Ocean,
    Violet,
}

impl Preset {
    pub const ALL: [Self; 3] = [Self::Rose, Self::Ocean, Self::Violet];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Rose => "rose",
            Self::Ocean => "ocean",
            Self::Violet => "violet",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Rose => "Rose",
            Self::Ocean => "Ocean",
            Self::Violet => "Violet",
        }
    }

    /// (tombol, tombol saat disorot, teks beraksen di mode gelap)
    const fn colors(self) -> (u32, u32, u32) {
        match self {
            Self::Rose => (0xd7125c, 0xc00f52, 0xff6f9f),
            Self::Ocean => (0x2563eb, 0x1d4fd0, 0x7eaaff),
            Self::Violet => (0x7c3aed, 0x6a2bd4, 0xb39bff),
        }
    }

    pub fn swatch(self) -> Hsla {
        rgb(self.colors().0).into()
    }
}

struct Palette {
    background: u32,
    side: u32,
    surface: u32,
    hover: u32,
    text: u32,
    muted: u32,
}

const DARK: Palette =
    Palette { background: 0x16182a, side: 0x111322, surface: 0x22243a, hover: 0x2b2d46, text: 0xffffff, muted: 0xc4c4d2 };
const LIGHT: Palette =
    Palette { background: 0xf5f4f9, side: 0xeae7f2, surface: 0xffffff, hover: 0xe6e2ef, text: 0x1a1823, muted: 0x4b475a };

/// Lapisan kaca di atas cover yang diblur: (warna, opasitas).
/// GPUI tidak bisa memblur isi di belakang panel, jadi menu dan dialog yang menutupi teks tetap pekat.
struct Layers {
    /// Menutupi seluruh jendela.
    tint: (u32, f32),
    /// Halaman dan antrean, di atas `tint`.
    page: (u32, f32),
    /// Player bar, di atas `tint`.
    bar: (u32, f32),
    /// Kartu di dalam halaman, di atas `page`.
    card: (u32, f32),
    hover: (u32, f32),
    active: (u32, f32),
}

const DARK_GLASS: Layers = Layers {
    tint: (0x111322, 0.62),
    page: (0x0a0b16, 0.38),
    bar: (0x22243a, 0.50),
    card: (0xffffff, 0.05),
    hover: (0xffffff, 0.08),
    active: (0xffffff, 0.12),
};
const LIGHT_GLASS: Layers = Layers {
    tint: (0xeae7f2, 0.10),
    page: (0xffffff, 0.45),
    bar: (0xffffff, 0.45),
    card: (0xffffff, 0.45),
    hover: (0x1a1823, 0.04),
    active: (0x1a1823, 0.06),
};

fn layer((color, opacity): (u32, f32)) -> Hsla {
    Hsla::from(rgb(color)).opacity(opacity)
}

pub struct Glass {
    pub tint: Hsla,
    pub page: Hsla,
    pub bar: Hsla,
    pub card: Hsla,
    /// Garis tepi yang menangkap cahaya.
    pub edge: Hsla,
}

pub fn glass(cx: &App) -> Glass {
    let dark = cx.theme().mode.is_dark();
    let l = if dark { DARK_GLASS } else { LIGHT_GLASS };
    let edge = hsla(0., 0., 1., if dark { 0.14 } else { 0.65 });
    Glass { tint: layer(l.tint), page: layer(l.page), bar: layer(l.bar), card: layer(l.card), edge }
}

/// Kunci pengaturan sama dengan aplikasi lama, jadi pilihan pengguna terbawa.
pub fn saved(db: &Database) -> (Preset, bool) {
    let read = |key| db.get_setting(key).ok().flatten();
    let preset = read("theme_preset").and_then(|key| Preset::ALL.into_iter().find(|p| p.key() == key)).unwrap_or_default();
    (preset, read("theme_mode").as_deref() != Some("light"))
}

pub fn apply(preset: Preset, dark: bool, cx: &mut App) {
    Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    let p = if dark { DARK } else { LIGHT };
    let (accent, accent_hover, accent_text) = preset.colors();
    let glass = if dark { DARK_GLASS } else { LIGHT_GLASS };
    let (hover, active) = (layer(glass.hover), layer(glass.active));
    let c = |value: u32| -> Hsla { rgb(value).into() };
    let line = if dark { hsla(0., 0., 1., 0.10) } else { hsla(0.7, 0.2, 0.2, 0.14) };
    Theme::update(cx, |theme| {
        theme.radius = px(8.);
        theme.radius_lg = px(12.);
        theme.background = c(p.background);
        theme.foreground = c(p.text);
        theme.muted = hover;
        theme.muted_foreground = c(p.muted);
        theme.border = line;
        theme.input = line;
        theme.title_bar = transparent_black();
        theme.title_bar_border = transparent_black();
        theme.sidebar = c(p.side);
        theme.sidebar_foreground = c(p.text);
        theme.sidebar_border = line;
        theme.sidebar_accent = active;
        theme.sidebar_accent_foreground = c(p.text);
        theme.popover = c(p.surface);
        theme.popover_foreground = c(p.text);
        theme.group_box = c(p.surface);
        theme.group_box_foreground = c(p.text);
        theme.secondary = hover;
        theme.secondary_hover = active;
        theme.secondary_active = active;
        theme.secondary_foreground = c(p.text);
        theme.accent = c(p.hover);
        theme.accent_foreground = c(p.text);
        theme.list_hover = hover;
        theme.list_active = active;
        theme.primary = c(accent);
        theme.primary_hover = c(accent_hover);
        theme.primary_active = c(accent_hover);
        theme.primary_foreground = c(0xffffff);
        theme.button_primary = c(accent);
        theme.button_primary_hover = c(accent_hover);
        theme.button_primary_active = c(accent_hover);
        theme.button_primary_foreground = c(0xffffff);
        // `link` dipakai untuk semua teks dan ikon beraksen.
        theme.link = c(if dark { accent_text } else { accent_hover });
        theme.ring = theme.link;
        theme.slider_bar = theme.link;
        theme.slider_thumb = c(if dark { 0xffffff } else { accent });
        theme.switch_thumb = c(0xffffff);
        theme.skeleton = hover;
    });
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: u32, b: u32) -> f64 {
        let luminance = |c: u32| {
            let channel = |shift: u32| {
                let v = (c >> shift & 0xff) as f64 / 255.0;
                if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
        };
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    fn over(back: u32, (color, opacity): (u32, f32)) -> u32 {
        [16, 8, 0].into_iter().fold(0, |all, shift| {
            let channel = |c: u32| (c >> shift & 0xff) as f32;
            all | ((channel(back) * (1. - opacity) + channel(color) * opacity).round() as u32) << shift
        })
    }

    #[test]
    fn text_is_readable_on_glass_over_any_cover() {
        let mut unreadable = Vec::new();
        for (palette, glass, dark) in [(DARK, DARK_GLASS, true), (LIGHT, LIGHT_GLASS, false)] {
            for [r, g, b] in crate::covers::glass_samples(dark) {
                let cover = (r as u32) << 16 | (g as u32) << 8 | b as u32;
                let side = over(cover, glass.tint);
                let page = over(side, glass.page);
                let card = over(page, glass.card);
                for back in [side, over(side, glass.hover), over(side, glass.bar), page, over(page, glass.hover), card, over(card, glass.hover)] {
                    // `muted` selalu lebih lemah daripada `text`.
                    let ratio = contrast(palette.muted, back);
                    if ratio < 4.5 {
                        unreadable.push(format!("dark {dark} cover {cover:06x} back {back:06x} {ratio:.2}"));
                    }
                }
                assert!(contrast(palette.text, over(side, glass.active)) >= 4.5);
                for preset in Preset::ALL {
                    let (_, darker, light) = preset.colors();
                    let accent = if dark { light } else { darker };
                    // Di luar halaman, warna aksen hanya dipakai untuk ikon (batasnya 3:1).
                    for (back, limit) in [(side, 3.), (over(side, glass.active), 3.), (over(side, glass.bar), 3.), (page, 4.5), (card, 4.5)] {
                        let ratio = contrast(accent, back);
                        if ratio < limit {
                            unreadable.push(format!("{preset:?} dark {dark} cover {cover:06x} back {back:06x} {ratio:.2}"));
                        }
                    }
                }
            }
        }
        assert!(unreadable.is_empty(), "{unreadable:#?}");
    }

    #[test]
    fn text_is_readable_in_every_theme() {
        for (palette, dark) in [(DARK, true), (LIGHT, false)] {
            for back in [palette.background, palette.side, palette.surface, palette.hover] {
                assert!(contrast(palette.text, back) >= 4.5 && contrast(palette.muted, back) >= 4.5, "{back:06x}");
            }
            for preset in Preset::ALL {
                let (accent, hover, light) = preset.colors();
                let text = if dark { light } else { hover };
                for back in [palette.background, palette.side, palette.surface] {
                    let ratio = contrast(text, back);
                    // Teks beraksen di sidebar terang hanya dipakai untuk ikon (batasnya 3:1).
                    let limit = if back == palette.side { 3.0 } else { 4.5 };
                    assert!(ratio >= limit, "{preset:?} {back:06x} {ratio:.2}");
                }
                assert!(contrast(0xffffff, accent) >= 4.5 && contrast(0xffffff, hover) >= 4.5);
            }
        }
    }
}
