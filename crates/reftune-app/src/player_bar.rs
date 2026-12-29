use crate::i18n::{clock, T};
use crate::route::Route;
use crate::store::{act, navigate, store, AppEvent, Clock, Store};
use crate::widgets::*;
use gpui_kit::assets::IconName as I;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use reftune_core::{PlaybackState, RepeatMode};
use std::cell::Cell;
use std::rc::Rc;

/// Seek bar: bagian yang sudah diputar, bagian yang sudah dimuat, dan waktu di bawah kursor.
pub struct SeekBar {
    slider: Entity<SliderState>,
    dragging: bool,
    hover: Option<f32>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    on_image: bool,
    _subscriptions: [Subscription; 2],
}

impl SeekBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let slider = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.0005).default_value(0.));
        let clock = store(cx).read(cx).clock.clone();
        let subscriptions = [
            cx.observe_in(&clock, window, |this: &mut Self, clock, window, cx| {
                let Clock { position_ms, duration_ms, .. } = *clock.read(cx);
                if !this.dragging {
                    let share = position_ms as f32 / duration_ms.max(1) as f32;
                    this.slider.update(cx, |slider, cx| slider.set_value(share.min(1.), window, cx));
                }
                cx.notify();
            }),
            cx.subscribe(&slider, |this: &mut Self, _, event: &SliderEvent, cx| {
                this.dragging = matches!(event, SliderEvent::Change(_));
                if let SliderEvent::Release(value) = event {
                    let duration = this.clock(cx).duration_ms;
                    let target = (value.end() as f64 * duration as f64) as u64;
                    act(cx, |s, _| s.seek(target));
                }
                cx.notify();
            }),
        ];
        Self { slider, dragging: false, hover: None, bounds: Rc::default(), on_image: false, _subscriptions: subscriptions }
    }

    /// Putih di atas gambar, dengan waktu di bawah garis.
    pub fn on_image(mut self) -> Self {
        self.on_image = true;
        self
    }

    fn clock(&self, cx: &App) -> Clock {
        *store(cx).read(cx).clock.read(cx)
    }
}

impl Render for SeekBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let time = self.clock(cx);
        let theme = cx.theme().clone();
        let duration = time.duration_ms;
        let shown = if self.dragging { (self.slider.read(cx).value().end() as f64 * duration as f64) as u64 } else { time.position_ms };
        let buffered = (time.buffered_ms as f32 / duration.max(1) as f32).min(1.);
        let bounds = self.bounds.clone();
        let label = |text: String| div().w(px(44.)).flex_none().text_xs().text_color(theme.muted_foreground).child(text);
        let on_image = self.on_image;
        let slider = Slider::new(&self.slider)
            .disabled(duration == 0)
            .accessibility_label(T::SeekBar.s())
            .when(on_image, |slider| slider.bg(white()).text_color(white()));
        let loaded = if on_image { white().opacity(0.3) } else { theme.muted_foreground.opacity(0.35) };
        let bar =
                div()
                    .id("seek")
                    .relative()
                    .flex_1()
                    .child(canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {}).absolute().size_full())
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(relative(buffered))
                            .flex()
                            .items_center()
                            .child(div().w_full().h(px(6.)).rounded(px(3.)).bg(loaded)),
                    )
                    .child(slider)
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        let area = this.bounds.get();
                        if area.size.width > px(0.) {
                            this.hover = Some(((event.position.x - area.origin.x) / area.size.width).clamp(0., 1.));
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !hovered {
                            this.hover = None;
                            cx.notify();
                        }
                    }))
                    .when_some(self.hover.filter(|_| duration > 0), |this, share| {
                        this.child(
                            div().absolute().left(relative(share)).bottom(px(18.)).child(
                                div()
                                    .ml(px(-24.))
                                    .w(px(48.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(theme.foreground)
                                    .text_color(theme.background)
                                    .text_xs()
                                    .text_center()
                                    .child(clock((share as f64 * duration as f64) as u64)),
                            ),
                        )
                    });
        if on_image {
            let time = |ms| div().text_xs().text_color(white().opacity(0.85)).child(clock(ms));
            return v_flex().w_full().child(h_flex().w_full().child(bar)).child(h_flex().justify_between().child(time(shown)).child(time(duration)));
        }
        h_flex()
            .w_full()
            .gap_3()
            .child(label(clock(shown)).text_right())
            .child(bar)
            .child(label(clock(duration)))
    }
}

pub struct VolumeBar {
    slider: Entity<SliderState>,
    on_image: bool,
    _subscriptions: [Subscription; 2],
}

impl VolumeBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        let level = |store: &Store| if store.prefs.muted { 0. } else { store.prefs.volume };
        let slider = cx.new(|cx| SliderState::new().min(0.).max(100.).step(1.).default_value(level(store.read(cx))));
        let subscriptions = [
            cx.observe_in(&store, window, move |this: &mut Self, store, window, cx| {
                let value = level(store.read(cx));
                if this.slider.read(cx).value().end() != value {
                    this.slider.update(cx, |slider, cx| slider.set_value(value, window, cx));
                }
                cx.notify();
            }),
            cx.subscribe(&slider, |_, _, event: &SliderEvent, cx| match event {
                SliderEvent::Change(value) => act(cx, |s, cx| s.drag_volume(value.end(), cx)),
                SliderEvent::Release(value) => act(cx, |s, cx| s.set_volume(value.end(), cx)),
            }),
        ];
        Self { slider, on_image: false, _subscriptions: subscriptions }
    }

    pub fn on_image(mut self) -> Self {
        self.on_image = true;
        self
    }
}

impl Render for VolumeBar {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let slider = Slider::new(&self.slider).accessibility_label(T::Volume.s());
        div().w(px(96.)).child(slider.when(self.on_image, |slider| slider.bg(white()).text_color(white())))
    }
}

pub fn mute_button(store: &Store) -> Button {
    let prefs = &store.prefs;
    let icon = match prefs.volume {
        _ if prefs.muted => I::VolumeX,
        v if v < 50. => I::Volume1,
        _ => I::Volume2,
    };
    icon_button("mute", icon, if prefs.muted { T::Unmute.s() } else { T::Mute.s() }).on_click(|_, _, cx| act(cx, |s, cx| s.toggle_mute(cx)))
}

pub fn play_button(store: &Store) -> Button {
    let playing = store.is_playing();
    let button = icon_button("play-pause", if playing { I::Pause } else { I::Play }, if playing { T::Pause.s() } else { T::Play.s() });
    let button = if store.state == PlaybackState::Buffering { button.icon(Icon::new(I::Pause)) } else { button };
    button.primary().rounded(px(999.)).disabled(store.track.is_none()).on_click(|_, _, cx| act(cx, |s, cx| s.toggle_play(cx)))
}

pub fn skip_button(next: bool, store: &Store) -> Button {
    let (id, icon, label) = if next { ("next", I::SkipForward, T::Next) } else { ("previous", I::SkipBack, T::Previous) };
    icon_button(id, icon, label.s()).disabled(store.track.is_none()).on_click(move |_, _, cx| {
        act(cx, |s, _| if next { s.next() } else { s.previous() })
    })
}

pub struct PlayerBar {
    seek: Entity<SeekBar>,
    volume: Entity<VolumeBar>,
    pub queue: bool,
    pub lyrics: bool,
    _store: Subscription,
}

impl PlayerBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _store = cx.observe(&store(cx), |_, _, cx| cx.notify());
        Self { seek: cx.new(|cx| SeekBar::new(window, cx)), volume: cx.new(|cx| VolumeBar::new(window, cx)), queue: false, lyrics: false, _store }
    }
}

impl Render for PlayerBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = store(cx);
        let track = store.read(cx).track.clone();
        let art = cover(track.as_ref().and_then(|t| t.thumbnail_url.as_deref()), px(52.), false, cx);
        let theme = cx.theme().clone();
        let store = store.read(cx);
        let width = window.viewport_size().width;
        let (roomy, tight) = (width >= px(960.), width < px(760.));
        // Tombol yang aktif dibedakan dengan warna dan latar, bukan warna saja.
        let accent = |button: Button, icon: I, on: bool| {
            if on { button.toggled(true).icon(Icon::new(icon).text_color(theme.link)) } else { button }
        };

        let open_theater = |_: &ClickEvent, _: &mut Window, cx: &mut App| act(cx, |_, cx| cx.emit(AppEvent::Theater));
        let art = div().id("now-cover").rounded(px(6.)).child(art).when(track.is_some(), |this| {
            this.role(Role::Button)
                .aria_label(T::Theater.s())
                .tab_index(0)
                .cursor_pointer()
                .hover(|s| s.opacity(0.8))
                .focus_visible(|s| s.border_2().border_color(theme.ring))
                .on_click(open_theater)
        });
        let info = h_flex().flex_1().min_w_0().gap_3().child(art).map(|this| match &track {
            None => this.child(div().truncate().text_color(theme.muted_foreground).child(T::NothingPlaying.s())),
            Some(track) => {
                let (liked, like_track, menu_track) = (store.liked.contains(&track.video_id), track.clone(), track.clone());
                let link = |id: &'static str, text: &str, route: Option<Route>| {
                    div().id(id).truncate().child(SharedString::from(text)).when_some(route, |this, route| {
                        this.cursor_pointer().hover(|s| s.underline()).on_click(move |_, _, cx| navigate(route.clone(), cx))
                    })
                };
                this.child(
                    v_flex()
                        .min_w_0()
                        .child(link("now-title", &track.title, track.album_id.clone().map(Route::Album)).font_weight(FontWeight::MEDIUM))
                        .child(
                            link("now-artist", &track.artist_name, track.artist_id.clone().map(Route::Artist))
                                .text_sm()
                                .text_color(theme.muted_foreground),
                        ),
                )
                .child(
                    like_button("now-like", liked, &theme)
                        .flex_none()
                        .on_click(move |_, _, cx| act(cx, |s, cx| s.toggle_like(&like_track, cx))),
                )
                .context_menu(move |menu, window, cx| track_menu(menu, &menu_track, None, window, cx))
                .into_any_element()
                .map(|menu| h_flex().flex_1().min_w_0().child(menu))
            }
        });

        let (repeat_icon, repeat_label) = match store.prefs.repeat {
            RepeatMode::Off => (I::Repeat, T::RepeatOff),
            RepeatMode::All => (I::Repeat, T::RepeatAll),
            RepeatMode::One => (I::Repeat1, T::RepeatOne),
        };
        let shuffle = store.prefs.shuffle;
        let buttons = h_flex()
            .gap_1()
            .justify_center()
            .child(accent(
                icon_button("shuffle", I::Shuffle, if shuffle { T::ShuffleOn.s() } else { T::ShuffleOff.s() })
                    .on_click(|_, _, cx| act(cx, |s, cx| s.toggle_shuffle(cx))),
                I::Shuffle,
                shuffle,
            ))
            .child(skip_button(false, store))
            .child(play_button(store))
            .child(skip_button(true, store))
            .child(accent(
                icon_button("repeat", repeat_icon, repeat_label.s()).on_click(|_, _, cx| act(cx, |s, cx| s.cycle_repeat(cx))),
                repeat_icon,
                store.prefs.repeat != RepeatMode::Off,
            ))
            .when(store.state == PlaybackState::Buffering, |this| {
                this.child(Spinner::new().small().color(theme.muted_foreground))
            });

        let toggle = |id: &'static str, icon: I, label: T, on: bool, event: fn() -> AppEvent| {
            accent(icon_button(id, icon, label.s()).on_click(move |_, _, cx| act(cx, |_, cx| cx.emit(event()))), icon, on)
        };
        let extras = h_flex()
            .when(!tight, |this| this.flex_1())
            .flex_none()
            .justify_end()
            .gap_1()
            .child(toggle("lyrics", I::MicVocal, T::Lyrics, self.lyrics, || AppEvent::Lyrics))
            .child(toggle("queue", I::ListMusic, T::Queue, self.queue, || AppEvent::Queue))
            .when(!tight, |this| this.child(icon_button("theater", I::Expand, T::Theater.s()).disabled(track.is_none()).on_click(open_theater)))
            .child(icon_button("mini", I::PictureInPicture2, T::MiniPlayer.s()).on_click(|_, _, cx| crate::windows::open_mini(cx)))
            .child(mute_button(store))
            .when(roomy, |this| this.child(self.volume.clone()));

        let glass = crate::theme::glass(cx);
        div().px_3().pb_3().child(
            h_flex()
                .h(px(80.))
                .px_3()
                .gap_3()
                .rounded(theme.radius_lg)
                .bg(glass.bar)
                .border_1()
                .border_color(glass.edge)
                .child(info)
                .child(v_flex().when(!tight, |this| this.flex_1()).when(tight, |this| this.w(px(260.))).gap_1().child(buttons).child(self.seek.clone()))
                .child(extras),
        )
    }
}
