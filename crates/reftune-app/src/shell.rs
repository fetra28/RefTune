//! Jendela utama: title bar, sidebar, halaman, panel kanan, dan player bar.
use crate::account::PlaylistChange;
use crate::i18n::{language, T};
use crate::lyrics::LyricsState;
use crate::page::PageView;
use crate::palette::Palette;
use crate::panel::Panel;
use crate::player_bar::PlayerBar;
use crate::route::{catalog_item, parse_link, LibraryTab, Link, Route};
use crate::settings::SettingsView;
use crate::store::{act, navigate, store, AppEvent, Store, SEEK_STEP_MS};
use crate::theater::Theater;
use crate::widgets::*;
use gpui_kit::assets::IconName as I;
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable, TitleBar, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

gpui_kit::actions!(
    reftune,
    [TogglePlay, SeekBack, SeekForward, VolumeUp, VolumeDown, ToggleMute, NextTrack, PreviousTrack, OpenPalette, ShowShortcuts, GoBack, GoForward, Reload, ToggleTheater, LeaveTheater, ToggleFullscreen, ToggleSidebar]
);

macro_rules! main_key {
    ($key:literal) => {
        if cfg!(target_os = "macos") { concat!("cmd-", $key) } else { concat!("ctrl-", $key) }
    };
}

const MAX_HISTORY: usize = 30;
const SUGGEST_DELAY: Duration = Duration::from_millis(260);
const VOLUME_STEP: f32 = 5.;
/// Di bawah lebar ini panel menggantikan halaman, bukan menghimpitnya.
const COVERS_PAGE: Pixels = px(900.);
/// Di bawah lebar ini sidebar selalu berupa ikon.
const ICONS_ONLY: Pixels = px(1024.);
/// Tidak aktif saat mengetik, di menu, atau di dialog.
const IDLE: &str = "RefTune && !Input";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("space", TogglePlay, Some(IDLE)),
        KeyBinding::new("left", SeekBack, Some(IDLE)),
        KeyBinding::new("right", SeekForward, Some(IDLE)),
        KeyBinding::new("up", VolumeUp, Some(IDLE)),
        KeyBinding::new("down", VolumeDown, Some(IDLE)),
        KeyBinding::new("m", ToggleMute, Some(IDLE)),
        KeyBinding::new(main_key!("right"), NextTrack, Some(IDLE)),
        KeyBinding::new(main_key!("left"), PreviousTrack, Some(IDLE)),
        KeyBinding::new(main_key!("k"), OpenPalette, Some("RefTune")),
        KeyBinding::new(main_key!("k"), OpenPalette, Some("RefTune > Input")),
        KeyBinding::new(main_key!("h"), ShowShortcuts, Some("RefTune")),
        KeyBinding::new(main_key!("h"), ShowShortcuts, Some("RefTune > Input")),
        KeyBinding::new(main_key!("b"), ToggleSidebar, Some("RefTune")),
        KeyBinding::new(main_key!("b"), ToggleSidebar, Some("RefTune > Input")),
        KeyBinding::new("alt-left", GoBack, Some("RefTune")),
        KeyBinding::new("alt-right", GoForward, Some("RefTune")),
        KeyBinding::new("f5", Reload, Some("RefTune")),
        KeyBinding::new("f", ToggleTheater, Some(IDLE)),
        KeyBinding::new("escape", LeaveTheater, Some("Theater && !Input")),
        KeyBinding::new("f11", ToggleFullscreen, Some("Theater")),
    ]);
}

pub fn show_shortcuts(window: &mut Window, cx: &mut App) {
    const ROWS: [(&[&str], T); 12] = [
        (&["space"], T::PlayPause),
        (&["left", "right"], T::ShortcutSeek),
        (&["up", "down"], T::ShortcutVolume),
        (&["m"], T::Mute),
        (&[main_key!("left"), main_key!("right")], T::Next),
        (&[main_key!("k")], T::ShortcutPalette),
        (&[main_key!("h")], T::Shortcuts),
        (&[main_key!("b")], T::CollapseSidebar),
        (&["alt-left", "alt-right"], T::Back),
        (&["f5"], T::Refresh),
        (&["f"], T::Theater),
        (&["f11"], T::Fullscreen),
    ];
    window.open_dialog(cx, |dialog, _, _| {
        let rows = ROWS.iter().map(|(keys, label)| {
            let label = match label {
                T::Next => format!("{} / {}", T::Previous.s(), T::Next.s()),
                T::Back => format!("{} / {}", T::Back.s(), T::Forward.s()),
                T::CollapseSidebar => format!("{} / {}", T::CollapseSidebar.s(), T::ExpandSidebar.s()),
                label => label.s().into(),
            };
            let keys = keys.iter().filter_map(|key| Keystroke::parse(key).ok()).map(Kbd::new);
            h_flex().py_1().child(div().flex_1().child(label)).child(h_flex().gap_1().children(keys))
        });
        dialog.title(T::Shortcuts.s()).w(px(420.)).child(v_flex().children(rows))
    });
}

#[derive(Clone)]
enum View {
    Page(Entity<PageView>),
    Settings(Entity<SettingsView>),
}

impl View {
    fn open(route: Route, window: &mut Window, cx: &mut App) -> Self {
        match route {
            Route::Settings => View::Settings(cx.new(|cx| SettingsView::new(window, cx))),
            route => View::Page(cx.new(|cx| PageView::new(route, window, cx))),
        }
    }

    fn route(&self, cx: &App) -> Route {
        match self {
            View::Page(page) => page.read(cx).route.clone(),
            View::Settings(_) => Route::Settings,
        }
    }
}

/// Baris sidebar; tingginya sama supaya hanya yang terlihat yang digambar.
enum SideRow {
    Group(T, usize),
    Item { title: String, subtitle: T, icon: I, cover: Option<String>, route: Route },
}

pub struct Shell {
    history: Vec<View>,
    at: usize,
    search: Entity<InputState>,
    suggestions: Vec<String>,
    suggesting: bool,
    selected: Option<usize>,
    suggest_task: Option<Task<()>>,
    panel: Option<Entity<Panel>>,
    theater: Option<Entity<Theater>>,
    lyrics_open: bool,
    lyrics: Entity<LyricsState>,
    bar: Entity<PlayerBar>,
    /// Cover lagu yang diblur, di balik semua panel.
    glass: Option<Arc<RenderImage>>,
    glass_of: (Option<String>, bool),
    glass_task: Option<Task<()>>,
    collapsed: HashSet<&'static str>,
    side: Rc<Vec<SideRow>>,
    side_scroll: UniformListScrollHandle,
    focus: FocusHandle,
    language: &'static str,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(T::SearchHint.s()));
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let bar = cx.new(|cx| PlayerBar::new(window, cx));
        let subscriptions = vec![
            cx.observe_in(&store, window, |this: &mut Self, _, window, cx| {
                this.side = Rc::new(side_rows(&this.collapsed, crate::store::store(cx).read(cx)));
                this.load_glass(cx);
                if std::mem::replace(&mut this.language, language()) != language() {
                    this.search.update(cx, |input, cx| input.set_placeholder(T::SearchHint.s(), window, cx));
                    // Halaman dibuat ulang karena teksnya ikut tersimpan di dalamnya.
                    let route = this.view().route(cx);
                    this.history = vec![View::open(route, window, cx)];
                    this.at = 0;
                }
                cx.notify();
            }),
            cx.subscribe_in(&store, window, |this: &mut Self, _, event: &AppEvent, window, cx| this.app_event(event, window, cx)),
            cx.subscribe_in(&search, window, |this: &mut Self, _, event: &InputEvent, window, cx| this.search_event(event, window, cx)),
            cx.on_focus_lost(window, |this: &mut Self, window, cx| this.focus.focus(window, cx)),
        ];
        let collapsed = HashSet::new();
        let side = Rc::new(side_rows(&collapsed, store.read(cx)));
        let mut this = Self {
            history: vec![View::open(Route::Home(None), window, cx)],
            at: 0,
            search,
            suggestions: Vec::new(),
            suggesting: false,
            selected: None,
            suggest_task: None,
            panel: None,
            theater: None,
            lyrics_open: false,
            lyrics: cx.new(|_| LyricsState::new()),
            bar,
            glass: None,
            glass_of: (None, false),
            glass_task: None,
            collapsed,
            side,
            side_scroll: UniformListScrollHandle::new(),
            focus,
            language: language(),
            _subscriptions: subscriptions,
        };
        this.load_glass(cx);
        this
    }

    fn load_glass(&mut self, cx: &mut Context<Self>) {
        let store = store(cx).read(cx);
        let wanted = (store.track.as_ref().and_then(|t| t.thumbnail_url.clone()), store.prefs.dark);
        if wanted == self.glass_of {
            return;
        }
        self.glass_of = wanted.clone();
        // Latar lama tetap tampil sampai yang baru siap.
        self.glass_task = Some(cx.spawn(async move |this, cx| {
            let image = match wanted {
                (Some(url), dark) => {
                    let Ok(loading) = this.update(cx, |_, cx| crate::covers::glass(&url, dark, cx)) else { return };
                    loading.await
                }
                (None, _) => None,
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(old) = std::mem::replace(&mut this.glass, image) {
                    cx.defer(move |cx| cx.drop_image(old, None));
                }
                cx.notify();
            });
        }));
    }

    fn view(&self) -> &View {
        &self.history[self.at]
    }

    fn go(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.view().route(cx);
        self.suggesting = false;
        if self.theater.is_some() {
            self.set_theater(false, false, window, cx);
        }
        if current == route {
            return;
        }
        if let (true, View::Page(page)) = (current.same_page(&route), self.view().clone()) {
            page.update(cx, |page, cx| page.change_tab(route, window, cx));
            return cx.notify();
        }
        self.history.truncate(self.at + 1);
        self.history.push(View::open(route, window, cx));
        if self.history.len() > MAX_HISTORY {
            self.history.remove(0);
        }
        self.at = self.history.len() - 1;
        cx.notify();
    }

    fn step(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.theater.is_some() {
            // Dari lirik, "kembali" berarti kembali ke halaman di bawahnya.
            self.set_theater(false, false, window, cx);
            if back {
                return;
            }
        }
        let to = if back { self.at.checked_sub(1) } else { Some(self.at + 1) };
        if let Some(to) = to.filter(|to| *to < self.history.len()) {
            self.at = to;
            cx.notify();
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if let View::Page(page) = self.view().clone() {
            page.update(cx, |page, cx| page.reload(cx));
        }
    }

    fn app_event(&mut self, event: &AppEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            AppEvent::Navigate(route) => self.go(route.clone(), window, cx),
            AppEvent::Queue => self.toggle_queue(cx),
            AppEvent::Lyrics => self.toggle_lyrics(window, cx),
            AppEvent::Theater => self.toggle_theater(window, cx),
            AppEvent::Toast { text, error } => {
                let note = if *error { Notification::error(text.clone()) } else { Notification::info(text.clone()) };
                window.push_notification(note, cx);
            }
            AppEvent::NewPlaylist(tracks) => {
                let tracks = tracks.clone();
                ask_name(T::NewPlaylist, T::PlaylistName, "", T::Create, window, cx, move |name, cx| {
                    act(cx, |s, cx| s.create_playlist(name, &tracks, cx))
                });
            }
            AppEvent::ImportSpotify(id) => crate::import::Import::open(id.clone(), window, cx),
            AppEvent::RenamePlaylist(id, name) => {
                let id = id.clone();
                ask_name(T::Rename, T::PlaylistName, name, T::Save, window, cx, move |name, cx| {
                    act(cx, |s, cx| s.change_playlist(&id, PlaylistChange::Rename(name.into()), cx))
                });
            }
            AppEvent::DeletePlaylist(id, name) => {
                let (id, shell) = (id.clone(), cx.entity().downgrade());
                let ask = if store(cx).read(cx).remote_id(&id).is_some() { T::DeleteLinkedAsk } else { T::DeletePlaylistAsk };
                confirm(T::Delete, ask.with(name), T::Delete, window, cx, move |cx| {
                    let _ = shell.update(cx, |shell, cx| {
                        if shell.view().route(cx) == Route::Local(id.clone()) {
                            cx.defer(|cx| navigate(Route::Library(LibraryTab::Playlists), cx));
                        }
                    });
                    act(cx, |s, cx| s.delete_playlist(&id, cx));
                });
            }
            AppEvent::Restore => crate::windows::show_main(cx),
        }
    }

    // ---- Pencarian

    fn search_event(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Focus => {
                self.suggesting = true;
                self.suggest(cx);
            }
            InputEvent::Blur => self.suggesting = false,
            InputEvent::Change => {
                self.suggesting = true;
                self.suggest(cx);
            }
            InputEvent::PressEnter { .. } => {
                let chosen = self.selected.and_then(|i| self.options(cx).get(i).cloned());
                let query = chosen.unwrap_or_else(|| self.search.read(cx).value().to_string());
                self.submit(&query, window, cx);
            }
        }
        cx.notify();
    }

    fn submit(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        let query = query.trim().to_string();
        if query.is_empty() {
            return;
        }
        self.suggest_task = None;
        self.search.update(cx, |input, cx| input.set_value(query.clone(), window, cx));
        self.focus.focus(window, cx);
        match parse_link(&query) {
            Some(Link::Track(track)) => act(cx, |s, cx| s.radio(track, cx)),
            Some(Link::Page(route)) => self.go(route, window, cx),
            Some(Link::Spotify(id)) => act(cx, |_, cx| cx.emit(AppEvent::ImportSpotify(Some(id)))),
            None => {
                act(cx, |s, cx| s.remember_search(&query, cx));
                self.go(Route::Search { query, songs_only: false }, window, cx);
            }
        }
        self.suggesting = false;
    }

    fn suggest(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        let query = self.search.read(cx).value().trim().to_string();
        if query.is_empty() || parse_link(&query).is_some() {
            self.suggestions.clear();
            self.suggest_task = None;
            return;
        }
        let api = store(cx).read(cx).services.api.clone();
        self.suggest_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SUGGEST_DELAY).await;
            let Ok(Ok(found)) = tokio::spawn(async move { api.suggestions(&query).await }).await else { return };
            let _ = this.update(cx, |this, cx| {
                this.suggestions = found;
                this.selected = None;
                cx.notify();
            });
        }));
    }

    /// Saran, atau pencarian terakhir saat kolom masih kosong.
    fn options(&self, cx: &App) -> Vec<String> {
        if self.search.read(cx).value().trim().is_empty() { store(cx).read(cx).prefs.searches.clone() } else { self.suggestions.clone() }
    }

    fn select(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.options(cx).len();
        if count > 0 {
            self.selected = Some(match self.selected {
                None => if down { 0 } else { count - 1 },
                Some(i) => (i + if down { 1 } else { count - 1 }) % count,
            });
            cx.notify();
        }
    }

    fn suggestion_box(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let options = self.options(cx);
        if !self.suggesting || options.is_empty() {
            return None;
        }
        let theme = cx.theme().clone();
        let recent = self.search.read(cx).value().trim().is_empty();
        let rows = options.into_iter().enumerate().map(|(i, text)| {
            let query = text.clone();
            h_flex()
                .id(("suggestion", i))
                .role(Role::ListBoxOption)
                .aria_label(text.clone())
                .px_3()
                .h(px(34.))
                .gap_3()
                .cursor_pointer()
                .when(self.selected == Some(i), |this| this.bg(theme.list_active))
                .hover(|s| s.bg(theme.list_hover))
                // Kolom cari kehilangan fokus saat ditekan, jadi pilihan diambil sebelum itu.
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.submit(&query, window, cx);
                }))
                .child(Icon::new(if recent { I::Clock } else { I::Search }).small().text_color(theme.muted_foreground))
                .child(div().flex_1().truncate().child(text))
        });
        Some(
            deferred(
                v_flex()
                    .absolute()
                    .top(px(34.))
                    .left_0()
                    .right_0()
                    .py_1()
                    .occlude()
                    .rounded(theme.radius)
                    .bg(theme.popover)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_lg()
                    .text_sm()
                    .when(recent, |this| this.child(div().px_3().py_1().text_xs().text_color(theme.muted_foreground).child(T::RecentSearches.s())))
                    .children(rows.collect::<Vec<_>>()),
            )
            .into_any_element(),
        )
    }

    // ---- Bagian jendela

    fn toggle_queue(&mut self, cx: &mut Context<Self>) {
        self.panel = if self.panel.is_some() { None } else { Some(cx.new(Panel::new)) };
        self.update_bar(cx);
    }

    fn toggle_lyrics(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Di jendela sempit antrean menutupi halaman lirik, jadi antrean disingkirkan dulu.
        let covered = self.panel.is_some() && window.viewport_size().width < COVERS_PAGE;
        if covered {
            self.panel = None;
        }
        self.set_theater(!self.lyrics_open || covered, false, window, cx);
    }

    fn toggle_theater(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let full = !self.is_full(cx) && store(cx).read(cx).track.is_some();
        self.set_theater(self.lyrics_open, full, window, cx);
    }

    fn is_full(&self, cx: &App) -> bool {
        self.theater.as_ref().is_some_and(|theater| theater.read(cx).full)
    }

    /// Halaman lirik dan layar putar memakai tampilan yang sama; `full` memenuhi jendela.
    fn set_theater(&mut self, lyrics_open: bool, full: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_full(cx) && !full && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        self.lyrics_open = lyrics_open;
        if lyrics_open || full {
            let theater = self.theater.get_or_insert_with(|| cx.new(|cx| Theater::new(self.lyrics.clone(), window, cx)));
            theater.update(cx, |theater, cx| theater.set_full(full, cx));
        } else {
            self.theater = None;
        }
        self.focus.focus(window, cx);
        self.update_bar(cx);
    }

    fn update_bar(&mut self, cx: &mut Context<Self>) {
        let (queue, lyrics) = (self.panel.is_some(), self.lyrics_open);
        self.bar.update(cx, |bar, cx| {
            (bar.queue, bar.lyrics) = (queue, lyrics);
            cx.notify();
        });
        cx.notify();
    }

    fn title_bar(&self, width: Pixels, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = matches!(self.view(), View::Settings(_));
        let suggestions = self.suggestion_box(cx);
        let (icon, label) =
            if store(cx).read(cx).prefs.sidebar_collapsed { (I::PanelLeftOpen, T::ExpandSidebar) } else { (I::PanelLeftClose, T::CollapseSidebar) };
        TitleBar::new().h(px(44.)).bg(transparent_black()).child(
            h_flex()
                .w_full()
                .h_full()
                .items_center()
                .child(
                    h_flex()
                        .flex_1()
                        .gap_1()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .when(width >= ICONS_ONLY, |this| {
                            this.child(
                                icon_button("sidebar", icon, label.s()).small().on_click(|_, _, cx| act(cx, |s, cx| s.toggle_sidebar(cx))),
                            )
                        })
                        .child(
                            icon_button("back", I::ChevronLeft, T::Back.s())
                                .small()
                                .disabled(self.at == 0 && !self.lyrics_open)
                                .on_click(cx.listener(|this, _, window, cx| this.step(true, window, cx))),
                        )
                        .child(
                            icon_button("forward", I::ChevronRight, T::Forward.s())
                                .small()
                                .disabled(self.at + 1 >= self.history.len())
                                .on_click(cx.listener(|this, _, window, cx| this.step(false, window, cx))),
                        )
                        .child(
                            icon_button("refresh", I::RefreshCw, T::Refresh.s())
                                .small()
                                .disabled(settings)
                                .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                        ),
                )
                .child(
                    div()
                        .relative()
                        .w(relative(0.42))
                        .max_w(px(520.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.select(false, cx)))
                        .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.select(true, cx)))
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                this.suggesting = false;
                                this.focus.focus(window, cx);
                                cx.notify();
                            }
                        }))
                        .child(
                            Input::new(&self.search)
                                .small()
                                .cleanable(true)
                                .aria_label(T::SearchHint.s())
                                .prefix(Icon::new(I::Search).small().text_color(cx.theme().muted_foreground)),
                        )
                        .children(suggestions),
                )
                .child(
                    h_flex().flex_1().justify_end().px_2().child(
                        h_flex()
                            .gap_2()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .children(update_button(width < ICONS_ONLY, cx))
                            .child(account_button(width < ICONS_ONLY, cx)),
                    ),
                ),
        )
    }

    fn sidebar(&self, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let current = self.view().route(cx);
        let nav = [
            (T::Home, I::House, Route::Home(None)),
            (T::Library, I::Library, Route::Library(LibraryTab::Liked)),
            (T::Offline, I::Download, Route::Offline),
            (T::Stats, I::ChartColumn, Route::Stats(Some(30))),
            (T::Settings, I::Settings, Route::Settings),
        ];
        let nav = nav.into_iter().map(|(label, icon, route)| {
            let active = current == route || current.same_page(&route);
            let color = if active { theme.link } else { theme.muted_foreground };
            let id: &'static str = label.s();
            if narrow {
                return icon_button(id, icon, label.s())
                    .icon(Icon::new(icon).text_color(color))
                    .toggled(active)
                    .on_click(move |_, _, cx| navigate(route.clone(), cx))
                    .into_any_element();
            }
            h_flex()
                .id(id)
                .role(Role::Button)
                .aria_label(label.s())
                .aria_selected(active)
                .tab_index(0)
                .h(px(38.))
                .px_3()
                .gap_3()
                .rounded(theme.radius)
                .border_1()
                .border_color(transparent_black())
                .cursor_pointer()
                .hover(|s| s.bg(theme.muted))
                .focus_visible(|s| s.border_color(theme.ring))
                .when(active, |this| this.bg(theme.sidebar_accent).font_weight(FontWeight::MEDIUM))
                .on_click(move |_, _, cx| navigate(route.clone(), cx))
                .child(Icon::new(icon).text_color(color))
                .child(label.s())
                .into_any_element()
        });
        let nav = v_flex().p_2().gap_1().when(narrow, |this| this.items_center()).children(nav.collect::<Vec<_>>());
        let rows = self.side.clone();
        let count = rows.len();
        let library = uniform_list(
            "library",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range.filter_map(|i| rows.get(i).map(|row| this.side_row(i, row, narrow, cx))).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.side_scroll)
        .size_full();
        v_flex()
            .w(px(if narrow { 56. } else { 232. }))
            .flex_none()
            .h_full()
            .child(nav)
            .child(div().relative().flex_1().min_h_0().px_2().child(library).vertical_scrollbar(&self.side_scroll))
            .into_any_element()
    }

    fn side_row(&self, index: usize, row: &SideRow, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let base = h_flex()
            .id(("side", index))
            .role(Role::Button)
            .tab_index(0)
            .h(px(44.))
            .w_full()
            .map(|this| if narrow { this.justify_center() } else { this.px_2().gap_2() })
            .rounded(theme.radius)
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .hover(|s| s.bg(theme.muted))
            .focus_visible(|s| s.border_color(theme.ring));
        match row {
            SideRow::Group(title, count) => {
                let name = title.s();
                let (key, open) = (group_key(*title), !self.collapsed.contains(group_key(*title)));
                base.aria_label(title.s())
                    .aria_expanded(open)
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.collapsed.remove(key) {
                            this.collapsed.insert(key);
                        }
                        this.side = Rc::new(side_rows(&this.collapsed, store(cx).read(cx)));
                        cx.notify();
                    }))
                    .map(|this| {
                        if narrow {
                            this.tooltip(move |window, cx| Tooltip::new(name).build(window, cx))
                        } else {
                            this.child(div().flex_1().child(name)).child(count.to_string())
                        }
                    })
                    .child(Icon::new(if open { I::ChevronDown } else { I::ChevronRight }).small())
                    .into_any_element()
            }
            SideRow::Item { title, subtitle, icon, cover: url, route } => {
                let art = match url {
                    Some(url) => cover(Some(url), px(32.), matches!(route, Route::Artist(_)), cx),
                    None => div().size(px(32.)).flex_none().rounded(px(6.)).bg(theme.muted).flex().items_center().justify_center().child(
                        Icon::new(*icon).small().text_color(theme.muted_foreground),
                    ),
                };
                let active = self.view().route(cx) == *route;
                let (open, menu_route, name) = (route.clone(), route.clone(), title.clone());
                base.aria_label(title.clone())
                    .when(active, |this| this.bg(theme.sidebar_accent))
                    .on_click(move |_, _, cx| navigate(open.clone(), cx))
                    .child(art)
                    .map(|this| {
                        let title = SharedString::from(title);
                        if narrow {
                            return this.tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx));
                        }
                        this.child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_sm().truncate().child(title))
                                .child(div().text_xs().text_color(theme.muted_foreground).child(subtitle.s())),
                        )
                    })
                    .context_menu(move |menu, _, cx| match &menu_route {
                        Route::Local(id) => local_playlist_menu(menu, id, &name, cx),
                        route => {
                            let store = store(cx);
                            let saved = store.read(cx).saved.iter().find(|s| Route::of_saved(&s.kind, &s.browse_id).as_ref() == Some(route)).cloned();
                            match saved {
                                Some(saved) => item_menu(menu, &catalog_item(&saved), cx),
                                None => menu,
                            }
                        }
                    })
                    .into_any_element()
            }
        }
    }
}

fn group_key(title: T) -> &'static str {
    match title {
        T::Pinned => "pinned",
        T::Playlists => "playlists",
        T::Albums => "albums",
        _ => "artists",
    }
}

fn side_rows(collapsed: &HashSet<&'static str>, store: &Store) -> Vec<SideRow> {
    let saved = |kind: &str, subtitle: T, icon: I| -> Vec<SideRow> {
        let items = store.saved.iter().filter(|s| s.kind == kind);
        items
            .filter_map(|s| {
                let route = Route::of_saved(&s.kind, &s.browse_id)?;
                Some(SideRow::Item { title: s.title.clone(), subtitle, icon, cover: s.thumbnail_url.clone(), route })
            })
            .collect()
    };
    let mut playlists: Vec<SideRow> = store
        .playlists
        .iter()
        .map(|p| SideRow::Item { title: p.name.clone(), subtitle: T::MyPlaylist, icon: I::ListMusic, cover: p.cover_path.clone(), route: Route::Local(p.id.clone()) })
        .collect();
    playlists.extend(saved("playlist", T::Playlist, I::ListMusic));
    let (albums, artists) = (saved("album", T::Album, I::Disc3), saved("artist", T::Artist, I::User));
    let (mut pinned, mut groups) = (Vec::new(), Vec::new());
    for (title, items) in [(T::Playlists, playlists), (T::Albums, albums), (T::Artists, artists)] {
        // Yang disematkan pindah ke atas, tidak tampil dua kali.
        let (up, rest): (Vec<_>, Vec<_>) = items.into_iter().partition(|row| {
            matches!(row, SideRow::Item { route, .. } if store.prefs.pinned.iter().any(|(k, id)| Route::of_saved(k, id).as_ref() == Some(route)))
        });
        pinned.extend(up);
        groups.push((title, rest));
    }
    groups.insert(0, (T::Pinned, pinned));
    let mut rows = Vec::new();
    for (title, items) in groups.into_iter().filter(|(_, items)| !items.is_empty()) {
        rows.push(SideRow::Group(title, items.len()));
        if !collapsed.contains(group_key(title)) {
            rows.extend(items);
        }
    }
    rows
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let width = window.viewport_size().width;
        let narrow = width < ICONS_ONLY || store(cx).read(cx).prefs.sidebar_collapsed;
        let covers_page = self.panel.is_some() && width < COVERS_PAGE;
        let mut style = StyleRefinement::default();
        style.size.width = Some(relative(1.).into());
        style.size.height = Some(relative(1.).into());
        let view: AnyView = match (&self.theater, self.view()) {
            (Some(theater), _) => theater.clone().into(),
            (None, View::Page(page)) => page.clone().into(),
            (None, View::Settings(settings)) => settings.clone().into(),
        };
        let page = gpui_kit::base::cached_unless_a11y(view, style, window);
        let shell = v_flex()
            .size_full()
            .key_context(if self.theater.is_some() { "RefTune Theater" } else { "RefTune" })
            .track_focus(&self.focus)
            .bg(theme.sidebar)
            .text_color(theme.foreground)
            .on_action(|_: &TogglePlay, _, cx| act(cx, |s, cx| s.toggle_play(cx)))
            .on_action(|_: &SeekBack, _, cx| act(cx, |s, cx| s.seek_by(-SEEK_STEP_MS, cx)))
            .on_action(|_: &SeekForward, _, cx| act(cx, |s, cx| s.seek_by(SEEK_STEP_MS, cx)))
            .on_action(|_: &VolumeUp, _, cx| act(cx, |s, cx| s.set_volume(s.prefs.volume + VOLUME_STEP, cx)))
            .on_action(|_: &VolumeDown, _, cx| act(cx, |s, cx| s.set_volume(s.prefs.volume - VOLUME_STEP, cx)))
            .on_action(|_: &ToggleMute, _, cx| act(cx, |s, cx| s.toggle_mute(cx)))
            .on_action(|_: &NextTrack, _, cx| act(cx, |s, _| s.next()))
            .on_action(|_: &PreviousTrack, _, cx| act(cx, |s, _| s.previous()))
            .on_action(|_: &OpenPalette, window, cx| Palette::open(window, cx))
            .on_action(|_: &ShowShortcuts, window, cx| show_shortcuts(window, cx))
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| {
                // Diabaikan saat sidebar tidak bisa berubah, supaya pilihan tidak berganti diam-diam.
                if window.viewport_size().width >= ICONS_ONLY && !this.is_full(cx) {
                    act(cx, |s, cx| s.toggle_sidebar(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.step(true, window, cx)))
            .on_action(cx.listener(|this, _: &GoForward, window, cx| this.step(false, window, cx)))
            .on_action(cx.listener(|this, _: &Reload, _, cx| this.reload(cx)))
            .on_action(cx.listener(|this, _: &ToggleTheater, window, cx| this.toggle_theater(window, cx)))
            .on_action(cx.listener(|this, _: &LeaveTheater, window, cx| {
                let full = this.is_full(cx);
                if full && window.is_fullscreen() {
                    window.toggle_fullscreen();
                } else {
                    // Dari layar putar kembali ke halaman lirik bila tadi dibuka dari sana.
                    this.set_theater(full && this.lyrics_open, false, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleFullscreen, window, cx| {
                if this.is_full(cx) {
                    window.toggle_fullscreen();
                }
            }));
        if let Some(theater) = self.theater.as_ref().filter(|_| self.is_full(cx)) {
            return shell.child(theater.clone());
        }
        let glass = crate::theme::glass(cx);
        let layer = || div().absolute().top_0().left_0().size_full();
        let backdrop = match self.glass.clone() {
            Some(image) => layer().child(img(image).size_full().object_fit(ObjectFit::Fill)),
            // Belum ada lagu: kaca tetap punya warna dari tema.
            None => layer().bg(linear_gradient(
                135.,
                linear_color_stop(theme.primary.opacity(0.35), 0.),
                linear_color_stop(theme.primary.opacity(0.05), 1.),
            )),
        };
        shell
            .relative()
            .child(backdrop)
            .child(layer().bg(glass.tint))
            .child(self.title_bar(width, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(self.sidebar(narrow, cx))
                    .when(!covers_page, |this| {
                        this.child(
                            div().flex_1().min_w_0().h_full().pb_3().pr_3().child(
                                div().size_full().rounded(theme.radius_lg).overflow_hidden().bg(glass.page).border_1().border_color(glass.edge).child(page),
                            ),
                        )
                    })
                    .children(self.panel.clone().map(|panel| {
                        div()
                            .h_full()
                            .pb_3()
                            .pr_3()
                            .map(|this| if covers_page { this.flex_1().min_w_0() } else { this.w(px(352.)).flex_none() })
                            .child(panel)
                    })),
            )
            .child(self.bar.clone())
    }
}
