//! Panel kanan: antrean.
use crate::i18n::{clock, long_duration, T};
use crate::store::{act, store, AppEvent};
use crate::widgets::*;
use gpui_kit::assets::IconName as I;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use reftune_core::Track;

pub struct Panel {
    queue_scroll: UniformListScrollHandle,
    _store: Subscription,
}

impl Panel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self { queue_scroll: UniformListScrollHandle::new(), _store: cx.observe(&store(cx), |_, _, cx| cx.notify()) }
    }

    fn queue_row(&self, index: usize, track: &Track, count: usize, cx: &mut Context<Self>) -> AnyElement {
        let art = cover(track.thumbnail_url.as_deref(), px(40.), false, cx);
        let theme = cx.theme().clone();
        let target = theme.link;
        let menu_track = track.clone();
        h_flex()
            .id(("queue", index))
            .role(Role::ListItem)
            .aria_label(format!("{}, {}", track.title, track.artist_name))
            .tab_index(0)
            .h(px(56.))
            .w_full()
            .px_2()
            .gap_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .group("queue-row")
            .hover(|s| s.bg(theme.list_hover))
            .focus_visible(|s| s.border_color(theme.ring))
            .on_click(move |_, _, cx| act(cx, |s, _| s.jump_to(index)))
            .on_drag(DragTrack { index, title: track.title.clone().into() }, |drag, _, _, cx| cx.new(|_| drag.clone()))
            .drag_over::<DragTrack>(move |style, _, _, _| style.border_color(target))
            .on_drop(move |drag: &DragTrack, _, cx| act(cx, |s, _| s.move_upcoming(drag.index, index)))
            .child(art)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(SharedString::from(&track.title)))
                    .child(div().truncate().text_sm().text_color(theme.muted_foreground).child(SharedString::from(&track.artist_name))),
            )
            .when(track.duration_ms > 0, |this| {
                this.child(div().flex_none().text_sm().text_color(theme.muted_foreground).child(clock(track.duration_ms)))
            })
            .child(
                div().flex_none().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(
                    icon_button("remove", I::Close, T::RemoveFromQueue.s()).xsmall().on_click(move |_, _, cx| act(cx, |s, _| s.remove_upcoming(index))),
                ),
            )
            .context_menu(move |menu, window, cx| {
                use gpui_kit::component::menu::PopupMenuItem;
                let shift = |to: usize| move |_: &ClickEvent, _: &mut Window, cx: &mut App| act(cx, |s, _| s.move_upcoming(index, to));
                let mut menu = menu;
                if index > 0 {
                    menu = menu.item(PopupMenuItem::new(T::MoveUp.s()).icon(Icon::new(I::ArrowUp)).on_click(shift(index - 1)));
                }
                if index + 1 < count {
                    menu = menu.item(PopupMenuItem::new(T::MoveDown.s()).icon(Icon::new(I::ArrowDown)).on_click(shift(index + 1)));
                }
                if count > 1 {
                    menu = menu.separator();
                }
                track_menu(menu, &menu_track, None, window, cx)
            })
            .into_any_element()
    }

    fn queue(&self, cx: &mut Context<Self>) -> AnyElement {
        let store = store(cx);
        let (track, upcoming) = (store.read(cx).track.clone(), store.read(cx).upcoming.clone());
        let filling = track.is_some() && store.read(cx).prefs.autoplay;
        let clock = *store.read(cx).clock.read(cx);
        let theme = cx.theme().clone();
        let left: u64 = clock.duration_ms.saturating_sub(clock.position_ms) + upcoming.iter().map(|t| t.duration_ms).sum::<u64>();
        let label = |text: String| div().px_2().pt_3().pb_1().text_sm().text_color(theme.muted_foreground).child(text);
        let now = track.as_ref().map(|track| {
            let art = cover(track.thumbnail_url.as_deref(), px(48.), false, cx);
            v_flex().child(label(T::NowPlaying.s().into())).child(
                h_flex().px_2().gap_3().child(art).child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().font_weight(FontWeight::MEDIUM).text_color(theme.link).child(SharedString::from(&track.title)))
                        .child(div().truncate().text_sm().text_color(theme.muted_foreground).child(SharedString::from(&track.artist_name))),
                ),
            )
        });
        let summary = format!("{} · {} · {}", T::UpNext.s(), T::SongCount.with(upcoming.len()), long_duration(left));
        let count = upcoming.len();
        let all: Vec<Track> = track.into_iter().chain(upcoming.iter().cloned()).collect();
        v_flex()
            .size_full()
            .px_2()
            .children(now)
            .child(
                h_flex()
                    .child(label(if count == 0 { T::UpNext.s().into() } else { summary }).flex_1().min_w_0().truncate())
                    .child(
                        icon_button("save-queue", I::ListPlus, T::SaveQueue.s())
                            .small()
                            .disabled(all.is_empty())
                            .on_click(move |_, _, cx| act(cx, |_, cx| cx.emit(AppEvent::NewPlaylist(all.clone())))),
                    )
                    .child(
                        icon_button("clear-queue", I::Trash, T::ClearQueue.s())
                            .small()
                            .disabled(count == 0)
                            .on_click(|_, _, cx| act(cx, |s, _| s.clear_upcoming())),
                    ),
            )
            .map(|this| {
                if count == 0 {
                    return this.child(empty(if filling { T::QueueAutoplay.s() } else { T::QueueEmpty.s() }, &theme));
                }
                let rows = uniform_list(
                    "queue-list",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range.filter_map(|i| upcoming.get(i).map(|t| this.queue_row(i, t, count, cx))).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.queue_scroll)
                .size_full();
                this.child(div().relative().flex_1().min_h_0().child(rows).vertical_scrollbar(&self.queue_scroll))
            })
            .into_any_element()
    }

}

fn empty(text: &'static str, theme: &gpui_kit::component::Theme) -> AnyElement {
    v_flex().size_full().p_6().items_center().justify_center().text_center().text_color(theme.muted_foreground).child(text).into_any_element()
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let glass = crate::theme::glass(cx);
        let body = self.queue(cx);
        v_flex()
            .size_full()
            .rounded(theme.radius_lg)
            .bg(glass.page)
            .border_1()
            .border_color(glass.edge)
            .overflow_hidden()
            .child(
                h_flex()
                    .px_4()
                    .pt_3()
                    .pb_1()
                    .child(heading(T::Queue.s()).flex_1())
                    .child(icon_button("close-panel", I::Close, T::ClosePanel.s()).small().on_click(|_, _, cx| act(cx, |_, cx| cx.emit(AppEvent::Queue)))),
            )
            .child(div().flex_1().min_h_0().pb_2().child(body))
    }
}
