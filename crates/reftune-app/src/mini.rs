use crate::i18n::T;
use crate::player_bar::{mute_button, play_button, skip_button, SeekBar, VolumeBar};
use crate::store::{act, store};
use crate::widgets::*;
use gpui_kit::assets::IconName as I;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// Jendela kecil yang selalu di atas. Bagian atasnya dapat diseret.
pub struct MiniPlayer {
    seek: Entity<SeekBar>,
    volume: Entity<VolumeBar>,
    _store: Subscription,
}

impl MiniPlayer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _store = cx.observe(&store(cx), |_, _, cx| cx.notify());
        Self { seek: cx.new(|cx| SeekBar::new(window, cx)), volume: cx.new(|cx| VolumeBar::new(window, cx)), _store }
    }
}

impl Render for MiniPlayer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = store(cx);
        let track = store.read(cx).track.clone();
        let art = cover(track.as_ref().and_then(|t| t.thumbnail_url.as_deref()), px(48.), false, cx);
        let theme = cx.theme().clone();
        let store = store.read(cx);
        let title = track.as_ref().map_or(T::NothingPlaying.s().into(), |t| t.title.clone());
        let artist = track.as_ref().map(|t| t.artist_name.clone()).unwrap_or_default();
        v_flex()
            .size_full()
            .p_3()
            .gap_2()
            .bg(theme.popover)
            .text_color(theme.foreground)
            .border_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .id("drag-area")
                            .window_control_area(WindowControlArea::Drag)
                            .flex_1()
                            .min_w_0()
                            .gap_3()
                            .child(art)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(SharedString::from(title)))
                                    .child(div().truncate().text_sm().text_color(theme.muted_foreground).child(SharedString::from(artist))),
                            ),
                    )
                    .when_some(track, |this, track| {
                        let liked = store.liked.contains(&track.video_id);
                        this.child(like_button("mini-like", liked, &theme).small().on_click(move |_, _, cx| act(cx, |s, cx| s.toggle_like(&track, cx))))
                    })
                    .child(icon_button("main", I::Maximize, T::MainWindow.s()).small().on_click(|_, _, cx| cx.defer(crate::windows::show_main))),
            )
            .child(self.seek.clone())
            .child(
                h_flex()
                    .gap_1()
                    .child(skip_button(false, store).small())
                    .child(play_button(store).small())
                    .child(skip_button(true, store).small())
                    .child(div().flex_1())
                    .child(mute_button(store).small())
                    .child(self.volume.clone()),
            )
    }
}
