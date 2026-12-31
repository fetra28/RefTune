//! Bagian yang dipakai beberapa tampilan: tombol, cover, baris lagu, kartu, menu, dan dialog.
#![allow(clippy::type_complexity)]
use crate::account::PlaylistChange;
use crate::covers;
use crate::i18n::{clock, T};
use crate::route::{route_link, track_link, Route};
use crate::store::{act, navigate, store, AppEvent};
use gpui_kit::assets::IconName as I;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use reftune_core::{CatalogItem, Track};
use std::rc::Rc;

pub type Run = Rc<dyn Fn(&mut App)>;

pub fn icon_button(id: impl Into<ElementId>, icon: I, label: impl Into<SharedString>) -> Button {
    let label = label.into();
    Button::new(id).icon(Icon::new(icon)).ghost().accessibility_label(label.clone()).tooltip(label)
}

pub fn cover(url: Option<&str>, size: Pixels, round: bool, cx: &mut App) -> Div {
    let image = url.and_then(|url| covers::get(url, if size > px(64.) { 400 } else { 120 }, cx));
    let radius = if round { size / 2. } else { px(6.) };
    div()
        .size(size)
        .flex_none()
        .rounded(radius)
        .overflow_hidden()
        .bg(cx.theme().muted)
        .flex()
        .items_center()
        .justify_center()
        .map(|this| match image {
            Some(image) => this.child(img(image).size_full().rounded(radius).object_fit(ObjectFit::Cover)),
            None => this.child(Icon::new(I::Music).with_size(size * 0.4).text_color(cx.theme().muted_foreground)),
        })
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    div().text_lg().font_weight(FontWeight::BOLD).truncate().child(text.into())
}

/// Lagu di playlist lokal: dapat dipindah dan dikeluarkan.
#[derive(Clone)]
pub struct LocalRow {
    pub playlist: String,
    pub index: usize,
    pub count: usize,
}

fn menu_item(icon: I, label: impl Into<SharedString>, run: impl Fn(&mut App) + 'static) -> PopupMenuItem {
    PopupMenuItem::new(label).icon(Icon::new(icon)).on_click(move |_, _, cx| run(cx))
}

/// Menu lagu yang sama di semua halaman.
pub fn track_menu(menu: PopupMenu, track: &Track, local: Option<LocalRow>, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let store = store(cx);
    let store = store.read(cx);
    let (liked, offline) = (store.liked.contains(&track.video_id), store.offline.contains(&track.video_id));
    let playlists: Vec<_> = store.playlists.iter().map(|p| (p.id.clone(), p.name.clone())).collect();
    let on = |run: fn(&Track, &mut App)| {
        let track = track.clone();
        move |cx: &mut App| run(&track, cx)
    };
    let for_playlist = track.clone();
    let like = if liked { T::Unlike } else { T::Like };
    let download = if offline { T::RemoveDownload } else { T::Download };
    let mut menu = menu
        .scrollable(false)
        .item(menu_item(I::ListPlus, T::PlayNext.s(), on(|t, cx| act(cx, |s, cx| s.play_next(t.clone(), cx)))))
        .item(menu_item(I::ListEnd, T::AddToQueue.s(), on(|t, cx| act(cx, |s, cx| s.enqueue(vec![t.clone()], cx)))))
        .item(menu_item(I::Radio, T::StartRadio.s(), on(|t, cx| act(cx, |s, cx| s.radio(t.clone(), cx)))))
        .separator()
        .item(menu_item(I::Heart, like.s(), on(|t, cx| act(cx, |s, cx| s.toggle_like(t, cx)))))
        .submenu_with_icon(Some(Icon::new(I::Plus)), T::SaveToPlaylist.s(), window, cx, move |menu, _, _| {
            let track = for_playlist.clone();
            let mut menu = menu.scrollable(true).max_h(px(320.)).item(menu_item(I::Plus, T::NewPlaylist.s(), move |cx| {
                act(cx, |_, cx| cx.emit(AppEvent::NewPlaylist(vec![track.clone()])))
            }));
            if !playlists.is_empty() {
                menu = menu.separator();
            }
            for (id, name) in playlists.clone() {
                let track = for_playlist.clone();
                menu = menu.item(menu_item(I::ListMusic, name, move |cx| act(cx, |s, cx| s.add_to_playlist(&id, std::slice::from_ref(&track), cx))));
            }
            menu
        })
        .item(menu_item(I::Download, download.s(), on(|t, cx| act(cx, |s, cx| s.toggle_offline(t, cx)))));
    if let Some(LocalRow { playlist, index, count }) = local {
        menu = menu.separator();
        let shift = |to: usize| {
            let playlist = playlist.clone();
            move |cx: &mut App| act(cx, |s, cx| s.change_playlist(&playlist, PlaylistChange::Move { from: index, to }, cx))
        };
        if index > 0 {
            menu = menu.item(menu_item(I::ArrowUp, T::MoveUp.s(), shift(index - 1)));
        }
        if index + 1 < count {
            menu = menu.item(menu_item(I::ArrowDown, T::MoveDown.s(), shift(index + 1)));
        }
        let (playlist, id) = (playlist.clone(), track.video_id.clone());
        menu = menu.item(menu_item(I::Close, T::RemoveFromPlaylist.s(), move |cx| {
            act(cx, |s, cx| s.change_playlist(&playlist, PlaylistChange::Remove(id.clone()), cx))
        }));
    }
    menu = menu.separator();
    if let Some(id) = track.artist_id.clone() {
        menu = menu.item(menu_item(I::User, T::OpenArtist.s(), move |cx| navigate(Route::Artist(id.clone()), cx)));
    }
    if let Some(id) = track.album_id.clone() {
        menu = menu.item(menu_item(I::Disc3, T::OpenAlbum.s(), move |cx| navigate(Route::Album(id.clone()), cx)));
    }
    let link = track_link(&track.video_id);
    menu.item(menu_item(I::Copy, T::CopyLink.s(), move |cx| copy_link(&link, cx)))
}

pub fn copy_link(link: &str, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(link.to_string()));
    act(cx, |s, cx| s.toast(T::LinkCopied.s(), cx));
}

/// Menu album, artis, dan playlist publik.
pub fn item_menu(menu: PopupMenu, item: &CatalogItem, cx: &App) -> PopupMenu {
    let Some(route) = Route::of(item) else { return menu };
    let Some(saved) = crate::route::saved_item(item) else { return menu };
    let store = store(cx);
    let store = store.read(cx);
    let (is_saved, is_pinned) = (store.is_saved(&saved.kind, &saved.browse_id), store.is_pinned(&saved.kind, &saved.browse_id));
    let on = |run: fn(&CatalogItem, &mut App)| {
        let item = item.clone();
        move |cx: &mut App| run(&item, cx)
    };
    let mut menu = menu
        .item(menu_item(I::Play, T::Play.s(), on(|i, cx| act(cx, |s, cx| s.play_item(i.clone(), false, cx)))))
        .item(menu_item(I::Radio, T::StartRadio.s(), on(|i, cx| act(cx, |s, cx| s.play_item(i.clone(), true, cx)))))
        .separator()
        .item(menu_item(
            if is_saved { I::BookmarkCheck } else { I::Bookmark },
            if is_saved { T::RemoveFromLibrary.s() } else { T::SaveToLibrary.s() },
            on(|i, cx| act(cx, |s, cx| s.toggle_saved(i, cx))),
        ));
    if is_saved {
        let label = if is_pinned { T::Unpin } else { T::Pin };
        menu = menu.item(menu_item(I::Pin, label.s(), move |cx| act(cx, |s, cx| s.toggle_pin(&saved.kind, &saved.browse_id, cx))));
    }
    if let Some(link) = route_link(&route) {
        menu = menu.item(menu_item(I::Copy, T::CopyLink.s(), move |cx| copy_link(&link, cx)));
    }
    menu
}

pub fn local_playlist_menu(menu: PopupMenu, id: &str, name: &str, cx: &App) -> PopupMenu {
    let store = store(cx);
    let store = store.read(cx);
    let (pinned, can_upload) = (store.is_pinned("local", id), store.is_linked() && store.remote_id(id).is_none());
    let owned = (id.to_string(), name.to_string());
    let (pin, rename, delete) = (owned.clone(), owned.clone(), owned.clone());
    menu.when(can_upload, |menu| {
        menu.item(menu_item(I::Upload, T::UploadPlaylist.s(), move |cx| act(cx, |s, cx| s.upload_playlist(&owned.0, &owned.1, cx))))
    })
    .item(menu_item(I::Pin, if pinned { T::Unpin.s() } else { T::Pin.s() }, move |cx| {
        act(cx, |s, cx| s.toggle_pin("local", &pin.0, cx))
    }))
    .item(menu_item(I::Pencil, T::Rename.s(), move |cx| {
        act(cx, |_, cx| cx.emit(AppEvent::RenamePlaylist(rename.0.clone(), rename.1.clone())))
    }))
    .item(menu_item(I::Trash, T::Delete.s(), move |cx| {
        act(cx, |_, cx| cx.emit(AppEvent::DeletePlaylist(delete.0.clone(), delete.1.clone())))
    }))
}

pub fn ask_sign_in(window: &mut Window, cx: &mut App) {
    ask(T::SignIn, T::SignInRisk.s().into(), T::Continue, false, window, cx, |cx| act(cx, |s, cx| s.sign_in(cx)));
}

pub fn ask_sign_out(window: &mut Window, cx: &mut App) {
    confirm(T::SignOut, T::SignOutAsk.s().into(), T::SignOut, window, cx, |cx| act(cx, |s, cx| s.sign_out(cx)));
}

/// Foto akun, atau gambar orang selama fotonya belum ada.
pub fn avatar(url: Option<&str>, size: Pixels, cx: &mut App) -> Div {
    let image = url.and_then(|url| covers::get(url, 120, cx));
    let circle = div().size(size).flex_none().rounded(size / 2.).overflow_hidden().bg(cx.theme().muted).flex().items_center().justify_center();
    match image {
        Some(image) => circle.child(img(image).size_full().rounded(size / 2.).object_fit(ObjectFit::Cover)),
        None => circle.child(Icon::new(I::User).with_size(size * 0.6).text_color(cx.theme().muted_foreground)),
    }
}

/// Muncul bila versi baru sudah siap dipasang.
pub fn update_button(icon_only: bool, cx: &App) -> Option<Button> {
    let version = store(cx).read(cx).update.ready.as_ref()?.version.clone();
    let button = Button::new("install-update").small().primary().icon(Icon::new(I::Download)).tooltip(T::InstallUpdateHelp.with(&version));
    let label = T::InstallUpdate.with(version);
    let button = if icon_only { button.accessibility_label(label) } else { button.label(label) };
    Some(button.on_click(|_, _, cx| act(cx, |s, cx| s.install_update(cx))))
}

/// Tombol masuk di kanan atas; setelah masuk menjadi foto akun dengan menu.
pub fn account_button(icon_only: bool, cx: &mut App) -> AnyElement {
    let store = store(cx);
    let (profile, busy, ended) = {
        let store = store.read(cx);
        (store.account.profile.clone(), store.account.busy, store.session_ended())
    };
    let Some(profile) = profile.filter(|_| !ended) else {
        let label = busy.unwrap_or(if ended { T::SignInAgain } else { T::SignInShort }).s();
        let button = Button::new("account").small().icon(Icon::new(I::User)).disabled(busy.is_some()).on_click(|_, window, cx| ask_sign_in(window, cx));
        return if icon_only { button.accessibility_label(label).tooltip(label) } else { button.label(label) }.into_any_element();
    };
    let label = T::SignedInAs.with(&profile.name);
    Button::new("account")
        .ghost()
        .size(px(32.))
        .p_0()
        .rounded(px(16.))
        .accessibility_label(label.clone())
        .tooltip(label)
        .child(avatar(profile.photo_url.as_deref(), px(28.), cx))
        .dropdown_menu(move |menu, _, cx| {
            let status = T::LastSync.with(store.read(cx).synced_ago());
            menu.item(PopupMenuItem::label(profile.name.clone()))
                .item(PopupMenuItem::label(status))
                .separator()
                .item(menu_item(I::RefreshCw, busy.unwrap_or(T::Sync).s(), |cx| act(cx, |s, cx| s.sync(cx))).disabled(busy.is_some()))
                .item(menu_item(I::Settings, T::Settings.s(), |cx| navigate(Route::Settings, cx)))
                .item(PopupMenuItem::new(T::SignOut.s()).icon(Icon::new(I::LogOut)).disabled(busy.is_some()).on_click(|_, window, cx| ask_sign_out(window, cx)))
        })
        .into_any_element()
}

/// Yang diseret saat mengurutkan antrean atau playlist.
#[derive(Clone)]
pub struct DragTrack {
    pub index: usize,
    pub title: SharedString,
}

impl Render for DragTrack {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div().px_3().py_2().rounded(theme.radius).bg(theme.primary).text_color(theme.primary_foreground).text_sm().child(self.title.clone())
    }
}

pub struct TrackRow<'a> {
    pub id: ElementId,
    pub track: &'a Track,
    pub number: Option<usize>,
    pub wide: bool,
    pub local: Option<LocalRow>,
    pub play: Run,
}

impl TrackRow<'_> {
    pub fn build(self, cx: &mut App) -> AnyElement {
        let Self { id, track, number, wide, local, play } = self;
        let (liked, offline, downloading, current) = {
            let store = store(cx);
            let store = store.read(cx);
            let id = &track.video_id;
            (store.liked.contains(id), store.offline.contains(id), store.is_downloading(id), store.is_current(id))
        };
        let art = cover(track.thumbnail_url.as_deref(), px(40.), false, cx);
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let (menu_track, more_track, like_track) = (track.clone(), track.clone(), track.clone());
        let (menu_local, more_local) = (local.clone(), local.clone());
        let artist_link = track.artist_id.clone();
        let artist = div()
            .id("artist")
            .text_sm()
            .text_color(muted)
            .truncate()
            .child(SharedString::from(&track.artist_name))
            .when_some(artist_link, |this, id| {
                this.hover(|s| s.underline()).on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    navigate(Route::Artist(id.clone()), cx);
                })
            });
        h_flex()
            .id(id)
            .role(Role::ListItem)
            .aria_label(format!("{}, {}", track.title, track.artist_name))
            .tab_index(0)
            .h(px(56.))
            .w_full()
            .px_2()
            .gap_3()
            .rounded(theme.radius)
            .cursor_pointer()
            .border_1()
            .border_color(transparent_black())
            .hover(|s| s.bg(theme.list_hover))
            .focus_visible(|s| s.border_color(theme.ring))
            .on_click(move |_, _, cx| play(cx))
            .when_some(number, |this, n| {
                this.child(div().w(px(28.)).flex_none().text_right().text_sm().text_color(muted).child(n.to_string()))
            })
            .child(art)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .when(current, |this| this.text_color(theme.link))
                            .child(SharedString::from(&track.title)),
                    )
                    .child(artist),
            )
            .when(wide, |this| {
                let album_id = track.album_id.clone();
                this.child(
                    div().w(relative(0.28)).flex_none().text_sm().text_color(muted).child(
                        div()
                            .id("album")
                            .truncate()
                            .children(track.album_name.clone().map(SharedString::from))
                            .when_some(album_id, |this, id| {
                                this.hover(|s| s.underline()).on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    navigate(Route::Album(id.clone()), cx);
                                })
                            }),
                    ),
                )
            })
            .when(offline || downloading, |this| {
                let (icon, label) = if offline { (I::CircleCheck, T::Offline) } else { (I::LoaderCircle, T::Downloading) };
                this.child(
                    div()
                        .id("offline")
                        .aria_label(label.s())
                        .flex_none()
                        .child(Icon::new(icon).small().text_color(if offline { theme.link } else { muted })),
                )
            })
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        like_button("like", liked, &theme).small().on_click(move |_, _, cx| act(cx, |s, cx| s.toggle_like(&like_track, cx))),
                    )
                    .child(
                        div()
                            .w(px(48.))
                            .text_right()
                            .text_sm()
                            .text_color(muted)
                            .when(track.duration_ms > 0, |this| this.child(clock(track.duration_ms))),
                    )
                    .child(
                        icon_button("more", I::Ellipsis, T::More.s())
                            .small()
                            .dropdown_menu(move |menu, window, cx| track_menu(menu, &more_track, more_local.clone(), window, cx)),
                    ),
            )
            .context_menu(move |menu, window, cx| track_menu(menu, &menu_track, menu_local.clone(), window, cx))
            .into_any_element()
    }
}

pub fn like_button(id: impl Into<ElementId>, liked: bool, theme: &gpui_kit::component::Theme) -> Button {
    let color = if liked { theme.link } else { theme.muted_foreground };
    let label = if liked { T::Unlike.s() } else { T::Like.s() };
    let icon = Icon::new(I::Heart).text_color(color);
    let icon = if liked { icon.path("icons/reftune-heart-filled.svg") } else { icon };
    icon_button(id, I::Heart, label).icon(icon).toggled(liked)
}

pub fn item_text(item: &CatalogItem) -> (String, String, Option<&str>) {
    match item {
        CatalogItem::Track(t) => (t.title.clone(), t.artist_name.clone(), t.thumbnail_url.as_deref()),
        CatalogItem::Album(a) => {
            let parts = [T::Album.s(), a.artist_name.as_str(), a.year.as_deref().unwrap_or_default()];
            let text = parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ");
            (a.title.clone(), text, a.thumbnail_url.as_deref())
        }
        CatalogItem::Artist(a) => {
            (a.name.clone(), a.subscribers.clone().unwrap_or_else(|| T::Artist.s().into()), a.thumbnail_url.as_deref())
        }
        CatalogItem::Playlist(p) => (p.title.clone(), p.subtitle.clone(), p.thumbnail_url.as_deref()),
    }
}

pub fn open_item(item: &CatalogItem, cx: &mut App) {
    match Route::of(item) {
        Some(route) => navigate(route, cx),
        None => act(cx, |s, cx| s.play_item(item.clone(), false, cx)),
    }
}

const CARD: Pixels = px(152.);

/// Kartu di rak yang bergulir ke samping.
pub fn card(id: impl Into<ElementId>, item: &CatalogItem, cx: &mut App) -> AnyElement {
    let (title, subtitle, url) = item_text(item);
    let art = cover(url, CARD, matches!(item, CatalogItem::Artist(_)), cx);
    let theme = cx.theme().clone();
    let (open, play, menu_of) = (item.clone(), item.clone(), item.clone());
    let is_track = matches!(item, CatalogItem::Track(_));
    v_flex()
        .id(id)
        .group("card")
        .role(Role::Button)
        .aria_label(format!("{title}, {subtitle}"))
        .tab_index(0)
        .w(CARD + px(18.))
        .flex_none()
        .p_2()
        .gap_1()
        .rounded(theme.radius_lg)
        .border_1()
        .border_color(transparent_black())
        .cursor_pointer()
        .hover(|s| s.bg(theme.list_hover))
        .focus_visible(|s| s.border_color(theme.ring))
        .on_click(move |_, _, cx| open_item(&open, cx))
        .child(
            div().relative().child(art).when(!is_track, |this| {
                this.child(
                    div()
                        .absolute()
                        .right_2()
                        .bottom_2()
                        .invisible()
                        .group_hover("card", |s| s.visible())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            icon_button("play", I::Play, T::Play.s())
                                .primary()
                                .on_click(move |_, _, cx| act(cx, |s, cx| s.play_item(play.clone(), false, cx))),
                        ),
                )
            }),
        )
        .child(div().pt_1().truncate().font_weight(FontWeight::MEDIUM).child(SharedString::from(title)))
        .child(div().truncate().text_sm().text_color(theme.muted_foreground).child(SharedString::from(subtitle)))
        .context_menu(move |menu, window, cx| match &menu_of {
            CatalogItem::Track(track) => track_menu(menu, track, None, window, cx),
            item => item_menu(menu, item, cx),
        })
        .into_any_element()
}

/// Album, artis, atau playlist sebagai baris.
pub fn item_row(id: impl Into<ElementId>, item: &CatalogItem, cx: &mut App) -> AnyElement {
    let (title, subtitle, url) = item_text(item);
    let art = cover(url, px(48.), matches!(item, CatalogItem::Artist(_)), cx);
    let open = item.clone();
    let menu_of = item.clone();
    plain_row(id, art, title, subtitle, move |cx| open_item(&open, cx), cx)
        .context_menu(move |menu, window, cx| match &menu_of {
            CatalogItem::Track(track) => track_menu(menu, track, None, window, cx),
            item => item_menu(menu, item, cx),
        })
        .into_any_element()
}

pub fn plain_row(
    id: impl Into<ElementId>,
    art: impl IntoElement,
    title: String,
    subtitle: String,
    open: impl Fn(&mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme().clone();
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(title.clone())
        .tab_index(0)
        .h(px(64.))
        .w_full()
        .px_2()
        .gap_3()
        .rounded(theme.radius)
        .border_1()
        .border_color(transparent_black())
        .cursor_pointer()
        .hover(|s| s.bg(theme.list_hover))
        .focus_visible(|s| s.border_color(theme.ring))
        .on_click(move |_, _, cx| open(cx))
        .child(art)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(SharedString::from(title)))
                .child(div().truncate().text_sm().text_color(theme.muted_foreground).child(SharedString::from(subtitle))),
        )
}

fn dialog_buttons(ok: T, danger: bool, run: Rc<dyn Fn(&mut Window, &mut App)>) -> Div {
    let button = Button::new("dialog-ok").label(ok.s());
    h_flex()
        .w_full()
        .pt_2()
        .gap_2()
        .justify_end()
        .child(Button::new("dialog-cancel").ghost().label(T::Cancel.s()).on_click(|_, window, cx| window.close_dialog(cx)))
        .child(if danger { button.danger() } else { button.primary() }.on_click(move |_, window, cx| run(window, cx)))
}

/// Menanyakan satu nama. Nama kosong tidak diterima.
pub fn ask_name(title: T, hint: T, initial: &str, ok: T, window: &mut Window, cx: &mut App, done: impl Fn(&str, &mut App) + 'static) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint.s()).default_value(initial.to_string()));
    let submit: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new({
        let input = input.clone();
        move |window, cx| {
            let name = input.read(cx).value().trim().to_string();
            if !name.is_empty() {
                window.close_dialog(cx);
                done(&name, cx);
            }
        }
    });
    let on_enter = submit.clone();
    let enter = window.subscribe(&input, cx, move |_, event: &InputEvent, window, cx| {
        if matches!(event, InputEvent::PressEnter { .. }) {
            on_enter(window, cx);
        }
    });
    input.update(cx, |input, cx| input.focus(window, cx));
    // Langganan hidup selama dialog terbuka.
    let enter = Rc::new(enter);
    window.open_dialog(cx, move |dialog, _, _| {
        let _keep = enter.clone();
        dialog
            .title(title.s())
            .w(px(400.))
            .on_close(move |_, _, _| drop(_keep.clone()))
            .child(v_flex().gap_2().child(Input::new(&input).aria_label(hint.s())).child(dialog_buttons(ok, false, submit.clone())))
    });
}

pub fn confirm(title: T, text: String, ok: T, window: &mut Window, cx: &mut App, done: impl Fn(&mut App) + 'static) {
    ask(title, text, ok, true, window, cx, done);
}

#[allow(clippy::too_many_arguments)]
pub fn ask(title: T, text: String, ok: T, danger: bool, window: &mut Window, cx: &mut App, done: impl Fn(&mut App) + 'static) {
    let run: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |window, cx| {
        window.close_dialog(cx);
        done(cx);
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.s()).w(px(420.)).child(v_flex().gap_2().child(text.clone()).child(dialog_buttons(ok, danger, run.clone())))
    });
}
