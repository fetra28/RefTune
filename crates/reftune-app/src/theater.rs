//! Lirik besar di atas cover yang diblur: sebagai halaman, atau sebagai layar putar yang memenuhi jendela.
use crate::covers::{self, Backdrop};
use crate::i18n::T;
use crate::lyrics::{active_verse, verses, LyricsLoad, LyricsState, Verse};
use crate::player_bar::{mute_button, play_button, skip_button, SeekBar, VolumeBar};
use crate::shell::{ToggleFullscreen, ToggleTheater};
use crate::store::{act, store, AppEvent};
use crate::widgets::*;
use gpui_kit::assets::IconName as I;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable, TitleBar};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use reftune_core::{Lyrics, PlaybackState};
use reftune_innertube::LyricsSource;
use std::rc::Rc;
use std::time::{Duration, Instant};

const HIDE_CONTROLS: Duration = Duration::from_secs(3);
/// Setelah pengguna menggulir sendiri, lirik tidak langsung melompat kembali.
const SCROLL_PAUSE: Duration = Duration::from_secs(4);
/// Letak baris aktif, dihitung dari atas jendela.
const ANCHOR: f32 = 0.38;
/// Kecepatan gulir: makin besar makin cepat sampai.
const GLIDE: f32 = 7.;
/// Kecepatan terang berpindah ke baris berikutnya; lebih pelan dari gulirnya.
const FADE: f32 = 4.;
/// Baris aktif lebih besar sebanyak ini.
const GROW: f32 = 0.15;
/// GPUI menyimpan setiap ukuran huruf selamanya, jadi baris yang membesar hanya memakai ukuran sebanyak ini dan satu lagi.
const SIZE_STEPS: f32 = 3.;
/// Lapis gradasi di dalam huruf, dan seberapa banyak lapis terbawah memudar.
const BANDS: usize = 16;
const FADE_DOWN: f32 = 0.55;
const NARROW: Pixels = px(900.);
const EDGE: Pixels = px(8.);
const TITLE_BAR: Pixels = px(44.);

/// Terang baris menurut jaraknya dari baris aktif: menurun halus, tetapi yang terjauh tetap terbaca.
fn strength(distance: f32) -> f32 {
    0.3 + 0.7 * 0.6_f32.powf(distance.abs())
}

/// 1 untuk baris aktif, 0 untuk yang lain, dan di antaranya saat sedang berpindah.
fn emphasis(distance: f32) -> f32 {
    (1. - distance.abs()).max(0.)
}

/// Terang satu lapis huruf, dari atas ke bawah.
fn shade(band: usize, emphasis: f32) -> f32 {
    1. - emphasis * FADE_DOWN * (band as f32 + 0.5) / BANDS as f32
}

/// Opasitas satu dari dua salinan huruf yang bertumpuk, supaya tumpukannya selalu seterang `strength`.
fn copy_opacity(strength: f32, share: f32) -> f32 {
    // Pada 1 penuh kedua salinan akan selalu tampak utuh dan perpindahannya patah-patah.
    if share == 1. { strength } else { 1. - (1. - strength.min(0.98)).powf(share) }
}

/// Baris yang sedang dinyanyikan, dengan gradasi di dalam hurufnya. GPUI tidak punya warna gradasi untuk teks,
/// jadi huruf yang sama digambar sekali untuk setiap lapis.
fn sung_line(text: String, emphasis: f32, strength: f32) -> Div {
    let text = StyledText::new(text);
    let layout = text.layout().clone();
    let letters = canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let Some(line) = layout.line_layout_for_index(0) else { return };
            let (shaped, height, scale) = (&line.unwrapped_layout, layout.line_height(), window.scale_factor());
            let font = shaped.font_size;
            // Dua ukuran terdekat yang bergantian memudar tampak seperti satu ukuran yang tumbuh halus.
            let size = |step: f32| font / (1. + GROW * emphasis) * (1. + GROW * step / SIZE_STEPS);
            let (step, part) = ((emphasis * SIZE_STEPS).floor(), (emphasis * SIZE_STEPS).fract());
            let copies: Vec<_> = [(size(step), 1. - part), (size(step + 1.), part)].into_iter().filter(|copy| copy.1 > 0.).collect();
            // Letak pecahan juga disimpan terpisah; selama bergerak cukup setengah piksel.
            let snap = |x: Pixels| if part > 0. { px((f32::from(x) * scale * 2.).round() / 2. / scale) } else { x };
            let area = layout.bounds();
            let baseline = (height - shaped.ascent - shaped.descent) / 2. + shaped.ascent;
            let mut rows = vec![Vec::new()];
            let (mut row_x, mut wraps) = (px(0.), line.wrap_boundaries.iter().peekable());
            for (run_ix, run) in shaped.runs.iter().enumerate() {
                for (glyph_ix, glyph) in run.glyphs.iter().enumerate() {
                    if wraps.next_if(|wrap| (wrap.run_ix, wrap.glyph_ix) == (run_ix, glyph_ix)).is_some() {
                        rows.push(Vec::new());
                        row_x = glyph.position.x;
                    }
                    let y = height * (rows.len() - 1) as f32 + baseline + glyph.position.y;
                    let at = point(snap(area.left() + glyph.position.x - row_x), area.top() + y);
                    if glyph.is_emoji {
                        let _ = window.paint_emoji(at, run.font_id, glyph.id, copies[0].0);
                    } else {
                        rows.last_mut().expect("selalu ada satu").push((at, run.font_id, glyph.id));
                    }
                }
            }
            for (row, letters) in rows.iter().enumerate() {
                // Dari puncak huruf besar sampai ekor huruf; batasnya tepat di piksel supaya tidak ada garis di antaranya.
                let top = area.top() + height * row as f32 + baseline - font * 0.75;
                let edge = |band: usize| px((f32::from(top + font * (0.95 * band as f32 / BANDS as f32)) * scale).round() / scale);
                for band in 0..BANDS {
                    let from = if band == 0 { top - height } else { edge(band) };
                    let to = if band + 1 == BANDS { top + height * 2. } else { edge(band + 1) };
                    let bounds = Bounds::from_corners(point(area.left() - font, from), point(area.right() + font, to));
                    let bright = strength * shade(band, emphasis);
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        for (size, share) in &copies {
                            let color = white().opacity(copy_opacity(bright, *share));
                            for (at, font_id, glyph) in letters {
                                let _ = window.paint_glyph(*at, *font_id, *glyph, *size, color);
                            }
                        }
                    });
                }
            }
        },
    );
    // Teks aslinya hanya untuk tata letak. Tanpa `invisible`, GPUI tetap menyimpan hurufnya di setiap ukuran.
    div().relative().child(div().invisible().child(text)).child(letters.absolute().top_0().left_0().size_full())
}

/// Tombol di atas gambar gelap, apa pun tema aplikasinya.
fn on_image(button: Button, cx: &App) -> Button {
    let variant = ButtonCustomVariant::new(cx).foreground(white()).hover(white().opacity(0.16)).active(white().opacity(0.26));
    button.custom(variant)
}

pub struct Theater {
    pub full: bool,
    lyrics: Entity<LyricsState>,
    shown: Option<Rc<Lyrics>>,
    verses: Rc<Vec<Verse>>,
    active: Option<usize>,
    /// Posisi lagu terakhir dan kapan diterima. Jam lagu hanya berdetak beberapa kali per detik.
    heard: (u64, Instant),
    /// Baris yang paling terang; pecahan saat terangnya sedang berpindah.
    focus: f32,
    fading: Option<Instant>,
    lines: ScrollHandle,
    /// Waktu langkah gulir terakhir; `None` bila lirik sudah di tempatnya.
    gliding: Option<Instant>,
    scrolled_at: Option<Instant>,
    /// Ukuran tampilan ini, diukur saat digambar.
    area: Size<Pixels>,
    glided_in: Size<Pixels>,
    art: Option<Backdrop>,
    art_of: Option<String>,
    art_task: Option<Task<()>>,
    controls: bool,
    controls_hovered: bool,
    controls_focus: FocusHandle,
    hide_task: Option<Task<()>>,
    seek: Entity<SeekBar>,
    volume: Entity<VolumeBar>,
    _subscriptions: [Subscription; 4],
}

impl Theater {
    pub fn new(lyrics: Entity<LyricsState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        let clock = store.read(cx).clock.clone();
        let subscriptions = [
            cx.observe(&store, |this: &mut Self, _, cx| this.track_changed(cx)),
            cx.observe(&clock, |this: &mut Self, clock, cx| {
                this.heard = (clock.read(cx).position_ms, Instant::now());
                this.lyrics.update(cx, |lyrics, cx| lyrics.ensure(false, cx));
                this.follow(cx);
            }),
            cx.observe(&lyrics, |this: &mut Self, _, cx| this.lyrics_changed(cx)),
            cx.on_release(|this: &mut Self, cx| this.drop_art(cx)),
        ];
        let mut this = Self {
            full: false,
            lyrics,
            shown: None,
            verses: Rc::default(),
            active: None,
            heard: (clock.read(cx).position_ms, Instant::now()),
            focus: -1.,
            fading: None,
            lines: ScrollHandle::new(),
            gliding: None,
            scrolled_at: None,
            area: Size::default(),
            glided_in: Size::default(),
            art: None,
            art_of: None,
            art_task: None,
            controls: true,
            controls_hovered: false,
            controls_focus: cx.focus_handle(),
            hide_task: None,
            seek: cx.new(|cx| SeekBar::new(window, cx).on_image()),
            volume: cx.new(|cx| VolumeBar::new(window, cx).on_image()),
            _subscriptions: subscriptions,
        };
        this.track_changed(cx);
        this.lyrics_changed(cx);
        this.reveal(cx);
        this
    }

    pub fn set_full(&mut self, full: bool, cx: &mut Context<Self>) {
        if self.full != full {
            (self.full, self.area) = (full, Size::default());
            cx.notify();
        }
    }

    fn size(&self, window: &Window) -> Size<Pixels> {
        if self.area.width > px(0.) { self.area } else { window.viewport_size() }
    }

    fn track_changed(&mut self, cx: &mut Context<Self>) {
        self.lyrics.update(cx, |lyrics, cx| lyrics.ensure(false, cx));
        let url = store(cx).read(cx).track.as_ref().and_then(|t| t.thumbnail_url.clone());
        if url != self.art_of {
            self.art_of = url.clone();
            // Gambar lama tetap tampil sampai yang baru siap.
            self.art_task = Some(cx.spawn(async move |this, cx| {
                let art = match url {
                    Some(url) => {
                        let Ok(loading) = this.update(cx, |_, cx| covers::backdrop(&url, cx)) else { return };
                        loading.await
                    }
                    None => None,
                };
                let _ = this.update(cx, |this, cx| {
                    this.drop_art(cx);
                    this.art = art;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn drop_art(&mut self, cx: &mut App) {
        if let Some(Backdrop { art, veil, wash }) = self.art.take() {
            cx.defer(move |cx| {
                cx.drop_image(art, None);
                cx.drop_image(veil, None);
                cx.drop_image(wash, None);
            });
        }
    }

    fn lyrics_changed(&mut self, cx: &mut Context<Self>) {
        let ready = match &self.lyrics.read(cx).load {
            LyricsLoad::Ready(lyrics) => Some(lyrics.clone()),
            _ => None,
        };
        let same = match (&ready, &self.shown) {
            (Some(new), Some(old)) => Rc::ptr_eq(new, old),
            _ => false,
        };
        if !same {
            self.verses = Rc::new(ready.as_deref().map(verses).unwrap_or_default());
            (self.shown, self.active, self.scrolled_at, self.focus) = (ready, None, None, -1.);
            self.lines = ScrollHandle::new();
            self.follow(cx);
        }
        cx.notify();
    }

    fn synced(&self) -> bool {
        self.shown.as_ref().is_some_and(|lyrics| lyrics.is_synced)
    }

    fn may_scroll(&self) -> bool {
        self.scrolled_at.is_none_or(|at| at.elapsed() > SCROLL_PAUSE)
    }

    fn playing(&self, cx: &App) -> bool {
        matches!(store(cx).read(cx).state, PlaybackState::Playing)
    }

    /// Posisi di antara dua detak jam lagu.
    fn position(&self, cx: &App) -> u64 {
        let (heard, at) = self.heard;
        // Dibatasi supaya lirik tidak berlari sendiri saat lagu tersendat.
        heard + if self.playing(cx) { (at.elapsed().as_millis() as u64).min(500) } else { 0 }
    }

    /// Memindahkan terang dan ukuran satu langkah menuju baris aktif.
    fn fade(&mut self, window: &mut Window, cx: &App) {
        let target = self.active.map_or(-1., |i| i as f32);
        let left = target - self.focus;
        if cx.reduce_motion() || left.abs() < 0.01 {
            (self.focus, self.fading) = (target, None);
            return;
        }
        let last = self.fading.replace(Instant::now()).unwrap_or_else(Instant::now);
        self.focus += left * (1. - (-FADE * last.elapsed().as_secs_f32()).exp());
        window.request_animation_frame();
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if !self.synced() {
            return;
        }
        let position = self.position(cx);
        let active = active_verse(&self.verses, position);
        let in_pause = active.is_some_and(|i| self.verses[i].text.is_none());
        if active != self.active {
            self.active = active;
            if self.may_scroll() {
                self.gliding = Some(Instant::now());
            }
            cx.notify();
        } else if in_pause {
            cx.notify();
        }
    }

    /// Menggeser lirik satu langkah menuju baris aktif. Tujuannya dihitung ulang setiap langkah karena ukuran jendela bisa berubah.
    fn glide(&mut self, window: &mut Window, cx: &App) {
        if self.glided_in != self.area {
            self.glided_in = self.area;
            if self.synced() && self.may_scroll() {
                self.gliding = Some(Instant::now());
            }
        }
        let Some(last) = self.gliding else { return };
        window.request_animation_frame();
        let Some(item) = self.lines.bounds_for_item(self.active.unwrap_or(0)) else { return };
        let view = self.lines.bounds();
        let mut offset = self.lines.offset();
        let target = (view.top() + view.size.height * ANCHOR - item.top()).clamp(-self.lines.max_offset().y, px(0.));
        let left = target - offset.y;
        let share = 1. - (-GLIDE * last.elapsed().as_secs_f32()).exp();
        if cx.reduce_motion() || left.abs() < px(0.5) {
            offset.y = target;
            // Selama baris masih membesar, letaknya masih bergeser.
            self.gliding = self.fading.map(|_| Instant::now());
        } else {
            offset.y += left * share;
            self.gliding = Some(Instant::now());
        }
        self.lines.set_offset(offset);
    }

    /// Menampilkan kontrol, lalu menyembunyikannya lagi bila mouse diam.
    fn reveal(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.controls, true) {
            cx.notify();
        }
        self.hide_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(HIDE_CONTROLS).await;
                let hidden = this.update(cx, |this, cx| {
                    if !this.controls_hovered {
                        this.controls = false;
                        cx.notify();
                    }
                    !this.controls
                });
                if hidden.unwrap_or(true) {
                    break;
                }
            }
        }));
    }

    fn message(&self, text: impl Into<SharedString>) -> Div {
        v_flex().size_full().gap_3().items_center().justify_center().text_center().text_color(white().opacity(0.8)).child(text.into())
    }

    fn lyric_column(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.lyrics.read(cx).load.clone() {
            LyricsLoad::Idle => return self.message(T::NothingPlaying.s()).into_any_element(),
            LyricsLoad::Missing => return self.message(T::LyricsNone.s()).into_any_element(),
            LyricsLoad::Loading => return self.message("").child(Spinner::new().color(white())).into_any_element(),
            LyricsLoad::Failed(reason) => {
                return self
                    .message(T::LyricsFailed.s())
                    .child(div().text_sm().child(reason))
                    .child(on_image(Button::new("theater-retry").label(T::Retry.s()), cx).on_click(cx.listener(|this, _, _, cx| {
                        this.lyrics.update(cx, |lyrics, cx| lyrics.ensure(true, cx))
                    })))
                    .into_any_element()
            }
            LyricsLoad::Ready(_) => {}
        }
        let synced = self.synced();
        let size = self.size(window);
        let font = (size.width * if self.full { 0.026 } else { 0.041 }).clamp(px(24.), px(52.));
        let position = self.position(cx);
        let still = cx.reduce_motion();
        let rows = self.verses.iter().enumerate().map(|(index, verse)| {
            let active = synced && self.active == Some(index);
            let distance = index as f32 - self.focus;
            let (strength, emphasis) = if synced { (strength(distance), emphasis(distance)) } else { (0.92, 0.) };
            let row = div().id(("verse", index)).flex_none().py(font * 0.32).when(synced, |this| {
                let at = verse.at;
                this.tab_index(0)
                    .role(Role::Button)
                    .cursor_pointer()
                    .hover(|s| s.text_color(white()))
                    .focus_visible(|s| s.text_color(white()).underline())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.scrolled_at = None;
                        act(cx, |s, _| s.seek(at));
                    }))
            });
            match &verse.text {
                Some(text) if synced => {
                    // Lebar lipatnya ikut membesar, supaya kata-katanya tidak berpindah baris.
                    let size = 1. + GROW * emphasis;
                    let line = if emphasis > 0. {
                        sung_line(text.clone(), emphasis, strength)
                    } else {
                        div().text_color(white().opacity(strength)).child(SharedString::from(text.clone()))
                    };
                    row.child(line.max_w(relative(size / (1. + GROW))).text_size(font * size)).into_any_element()
                }
                Some(text) => row.text_color(white().opacity(strength)).child(SharedString::from(text.clone())).into_any_element(),
                None => {
                    row.aria_label("♪").child(dots(active.then(|| verse.progress(position)), font, still)).into_any_element()
                }
            }
        });
        v_flex()
            .id("verses")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.lines)
            .on_scroll(cx.listener(|this, _, _, _| (this.scrolled_at, this.gliding) = (Some(Instant::now()), None)))
            .pt(if synced { size.height * ANCHOR } else { TITLE_BAR + px(24.) })
            .pb(size.height * if synced { 1. - ANCHOR } else { 0.2 })
            .text_size(font)
            .line_height(relative(1.25))
            .font_weight(FontWeight::BOLD)
            .when(!synced, |this| {
                this.child(div().text_sm().font_weight(FontWeight::NORMAL).text_color(white().opacity(0.75)).child(T::LyricsPlain.s()))
            })
            .children(rows)
            .when_some(self.shown.as_ref(), |this, lyrics| {
                let source = T::LyricsSource.with(&lyrics.provider);
                this.child(div().pt_4().text_sm().font_weight(FontWeight::NORMAL).text_color(white().opacity(0.75)).child(source))
            })
            .into_any_element()
    }

    /// Memilih sumber lirik lagu ini.
    fn source_button(&self, id: &'static str, cx: &App) -> impl IntoElement {
        let state = self.lyrics.read(cx);
        let (chosen, lyrics) = (state.chosen, self.lyrics.clone());
        let busy = state.switching || matches!(state.load, LyricsLoad::Loading);
        let label = match &state.load {
            _ if busy => T::LyricsSearching.s().to_string(),
            LyricsLoad::Ready(found) => T::LyricsSource.with(&found.provider),
            _ => T::LyricsSourcePick.s().to_string(),
        };
        on_image(Button::new(id).label(label).tooltip(T::LyricsSourcePick.s()).disabled(busy), cx).dropdown_menu(move |menu, _, _| {
            std::iter::once(None).chain(LyricsSource::ALL.map(Some)).fold(menu, |menu, source| {
                let lyrics = lyrics.clone();
                let item = PopupMenuItem::new(source.map_or(T::LyricsAuto.s(), |s| s.name())).checked(source == chosen);
                menu.item(item.on_click(move |_, _, cx| lyrics.update(cx, |lyrics, cx| lyrics.choose(source, cx))))
            })
        })
    }

    fn controls_visible(&self, window: &Window, cx: &App) -> bool {
        // Tombol yang sedang difokus lewat keyboard tidak boleh tersembunyi.
        self.controls || (window.last_input_was_keyboard() && self.controls_focus.contains_focused(window, cx))
    }

    /// Halaman lirik di tengah jendela, di antara sidebar dan antrean.
    fn page(&self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let radius = cx.theme().radius_lg;
        let width = self.size(window).width;
        let visible = self.controls_visible(window, cx);
        let emit = |event: fn() -> AppEvent| move |_: &ClickEvent, _: &mut Window, cx: &mut App| act(cx, |_, cx| cx.emit(event()));
        let playing = store(cx).read(cx).track.is_some();
        let tools = h_flex()
            .id("lyrics-tools")
            .p_1()
            .gap_1()
            .rounded_full()
            .bg(black().opacity(0.55))
            .track_focus(&self.controls_focus)
            .when(!visible, |this| this.opacity(0.))
            .on_hover(cx.listener(|this, hovered: &bool, _, _| this.controls_hovered = *hovered))
            .when(playing, |this| {
                this.child(self.source_button("lyrics-source", cx)).child(on_image(icon_button("lyrics-expand", I::Expand, T::Theater.s()), cx).on_click(emit(|| AppEvent::Theater)))
            })
            .child(on_image(icon_button("lyrics-close", I::Close, T::CloseLyrics.s()), cx).on_click(emit(|| AppEvent::Lyrics)));
        div()
            .id("lyrics-page")
            .rounded(radius)
            .when_some(self.art.clone(), |this, art| {
                this.child(img(art.wash).absolute().top_0().left_0().size_full().rounded(radius).object_fit(ObjectFit::Fill))
            })
            .child(h_flex().absolute().top_0().left_0().right_0().bottom_0().map(|this| {
                let side = if width > px(760.) { width * 0.16 } else { px(28.) };
                this.pl(side).pr(side * 0.5).child(self.lyric_column(window, cx))
            }))
            .child(h_flex().absolute().top(px(16.)).left_0().right_0().justify_center().child(tools))
    }

    fn footer(&self, narrow: bool, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let visible = self.controls_visible(window, cx);
        let store = store(cx);
        let track = store.read(cx).track.clone();
        let art = narrow.then(|| cover(track.as_ref().and_then(|t| t.thumbnail_url.as_deref()), px(52.), false, cx));
        let store = store.read(cx);
        let title = track.as_ref().map_or(T::NothingPlaying.s().into(), |t| t.title.clone());
        let artist = track.as_ref().map(|t| t.artist_name.clone()).unwrap_or_default();
        let liked = track.as_ref().is_some_and(|t| store.liked.contains(&t.video_id));
        let heart = Icon::new(I::Heart).when(liked, |icon| icon.path("icons/reftune-heart-filled.svg"));
        let playing = track.is_some();
        let controls = h_flex()
            .id("theater-controls")
            .flex_wrap()
            .gap_1()
            .track_focus(&self.controls_focus)
            .when(!visible, |this| this.opacity(0.))
            .on_hover(cx.listener(|this, hovered: &bool, _, _| this.controls_hovered = *hovered))
            .child(on_image(skip_button(false, store), cx))
            .child(on_image(play_button(store), cx))
            .child(on_image(skip_button(true, store), cx))
            .when_some(track, |this, track| {
                let label = if liked { T::Unlike.s() } else { T::Like.s() };
                let like = on_image(icon_button("theater-like", I::Heart, label).icon(heart), cx);
                this.child(like.on_click(move |_, _, cx| act(cx, |s, cx| s.toggle_like(&track, cx))))
            })
            .child(on_image(mute_button(store), cx))
            .child(self.volume.clone())
            .when(playing, |this| this.child(self.source_button("theater-source", cx)));
        v_flex()
            .gap_2()
            .child(controls)
            .child(
                h_flex().gap_3().children(art).child(
                    v_flex()
                        .min_w_0()
                        .child(div().truncate().text_2xl().font_weight(FontWeight::BOLD).child(SharedString::from(title)))
                        .child(div().truncate().text_color(white().opacity(0.8)).child(SharedString::from(artist))),
                ),
            )
            .child(self.seek.clone())
    }

    fn top_bar(&self, fullscreen: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let track = store(cx).read(cx).track.clone();
        let more = on_image(icon_button("theater-more", I::Ellipsis, T::More.s()), cx).dropdown_menu(move |menu, window, cx| {
            let label = if fullscreen { T::ExitFullscreen } else { T::Fullscreen };
            let mut menu = menu
                .item(PopupMenuItem::new(label.s()).icon(Icon::new(I::Fullscreen)).action(Box::new(ToggleFullscreen)))
                .item(PopupMenuItem::new(T::CloseTheater.s()).icon(Icon::new(I::Close)).action(Box::new(ToggleTheater)));
            if let Some(track) = &track {
                menu = track_menu(menu.separator(), track, None, window, cx);
            }
            menu
        });
        TitleBar::new()
            .window_controls(!fullscreen)
            .h(TITLE_BAR)
            .bg(transparent_black())
            .border_color(transparent_black())
            .text_color(white())
            .child(div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(more))
    }
}

/// Tiga titik yang terisi satu per satu selama jeda musik.
fn dots(progress: Option<f32>, font: Pixels, still: bool) -> impl IntoElement {
    let size = font * 0.42;
    h_flex().h(font * 1.25).gap(size * 0.7).children((0..3u32).map(move |i| {
        let filled = progress.map_or(0., |p| (p * 3. - i as f32).clamp(0., 1.));
        let dot = div().size(size).rounded_full().bg(white().opacity(if progress.is_some() { 0.35 + 0.65 * filled } else { 0.25 }));
        if progress.is_none() || still {
            return dot.into_any_element();
        }
        let wave = Animation::new(Duration::from_millis(1_800)).repeat().with_max_fps(30.);
        dot.relative()
            .with_animation(("dot", i), wave, move |dot, at| {
                let phase = (at * 3. - i as f32).clamp(0., 1.);
                dot.top(-size * 0.5 * (phase * std::f32::consts::PI).sin())
            })
            .into_any_element()
    }))
}

impl Theater {
    fn window_view(&self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let size = self.size(window);
        let narrow = size.width < NARROW;
        let scrim = |angle: f32, strength: f32| {
            linear_gradient(angle, linear_color_stop(black().opacity(strength), 0.), linear_color_stop(black().opacity(0.), 1.))
        };
        div()
            .id("theater")
            .when(self.art_of.is_none() && !narrow, |this| {
                let icon = Icon::new(I::Music).with_size(size.height * 0.2).text_color(white().opacity(0.25));
                this.child(h_flex().absolute().top_0().left_0().h_full().w(size.width * 0.48).justify_center().child(icon))
            })
            .when_some(self.art.clone(), |this, Backdrop { art, veil, wash }| {
                // Di jendela sempit cover tajam akan menyaingi lirik, jadi hanya latarnya yang tampil.
                this.when(!narrow, |this| {
                    this.child(img(art).absolute().top_0().left_0().w(size.width * covers::VEIL_END).h_full().object_fit(ObjectFit::Cover))
                })
                // Tepi gambar yang diperbesar ikut memudar, jadi digambar sedikit melewati jendela.
                .child(
                    img(if narrow { wash } else { veil })
                        .absolute()
                        .top(-EDGE)
                        .right(-EDGE)
                        .w(size.width + EDGE * 2.)
                        .h(size.height + EDGE * 2.)
                        .object_fit(ObjectFit::Fill),
                )
            })
            .child(div().absolute().bottom_0().left_0().right_0().h(size.height * 0.5).bg(scrim(0., 0.9)))
            .child(div().absolute().top_0().left_0().right_0().h(px(96.)).bg(scrim(180., 0.5)))
            .child(
                div()
                    .absolute()
                    .left(px(28.))
                    .bottom(px(20.))
                    .map(|this| if narrow { this.right(px(28.)) } else { this.w((size.width * 0.32).clamp(px(340.), px(620.))) })
                    .child(self.footer(narrow, window, cx)),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom(if narrow { px(190.) } else { px(0.) })
                    .left(if narrow { px(28.) } else { size.width * 0.48 })
                    .pr(if narrow { px(28.) } else { size.width * 0.05 })
                    .child(self.lyric_column(window, cx)),
            )
            .child(div().absolute().top_0().left_0().right_0().child(self.top_bar(window.is_fullscreen(), cx)))
    }
}

impl Render for Theater {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fade(window, cx);
        self.glide(window, cx);
        let this = cx.entity();
        let measure = canvas(
            move |bounds, window, cx| {
                this.update(cx, |this, _| {
                    if this.area != bounds.size {
                        this.area = bounds.size;
                        window.request_animation_frame();
                    }
                })
            },
            |_, _, _, _| {},
        );
        let view = if self.full { self.window_view(window, cx) } else { self.page(window, cx) };
        view.relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(0x101014))
            .text_color(white())
            .on_mouse_move(cx.listener(|this, _, _, cx| this.reveal(cx)))
            .child(measure.absolute().top_0().left_0().size_full())
    }
}

#[cfg(test)]
mod tests {
    use super::{copy_opacity, emphasis, shade, strength, BANDS};

    #[test]
    fn lines_dim_gradually() {
        let steps: Vec<f32> = (0..12).map(|far| strength(far as f32)).collect();
        assert_eq!((steps[0], strength(-2.)), (1., steps[2]));
        assert!(steps.windows(2).all(|pair| pair[1] < pair[0] && pair[0] - pair[1] < 0.3) && steps[11] > 0.3);
    }

    #[test]
    fn overlapping_letters_keep_one_brightness() {
        for part in [0.1, 0.5, 0.9] {
            let stacked = 1. - (1. - copy_opacity(0.6, part)) * (1. - copy_opacity(0.6, 1. - part));
            assert!((stacked - 0.6).abs() < 0.001, "{part}: {stacked}");
        }
        assert_eq!(copy_opacity(1., 1.), 1.);
    }

    #[test]
    fn only_the_sung_line_grows_and_its_letters_fade_evenly_downwards() {
        assert_eq!([emphasis(-1.), emphasis(0.), emphasis(0.25), emphasis(3.)], [0., 1., 0.75, 0.]);
        let bands: Vec<f32> = (0..BANDS).map(|band| shade(band, 1.)).collect();
        assert!(bands[0] > 0.97 && (0.45..0.5).contains(&bands[BANDS - 1]));
        assert!(bands.windows(2).all(|pair| (0. ..0.04).contains(&(pair[0] - pair[1]))));
        assert_eq!(shade(BANDS - 1, 0.), 1.);
    }
}
