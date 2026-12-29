//! `Ctrl+K`: lagu, halaman, perintah, dan tautan YouTube dalam satu kolom.
use crate::i18n::T;
use crate::route::{parse_link, LibraryTab, Link, Route};
use crate::store::{act, navigate, store, AppEvent};
use crate::widgets::{item_text, open_item};
use gpui_kit::assets::IconName as I;
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::{ActiveTheme, Icon, WindowExt};
use gpui_kit::*;
use reftune_core::CatalogItem;
use std::rc::Rc;
use std::time::Duration;

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct Palette {
    state: Entity<CommandState>,
    query: String,
    found: Vec<CatalogItem>,
    task: Option<Task<()>>,
}

impl Palette {
    pub fn open(window: &mut Window, cx: &mut App) {
        let state = cx.new(|cx| CommandState::new(window, cx));
        let palette = cx.new(|_| Palette { state: state.clone(), query: String::new(), found: Vec::new(), task: None });
        window.open_dialog(cx, move |dialog, _, _| dialog.w(px(580.)).p_0().close_button(false).child(palette.clone()));
        state.update(cx, |state, cx| state.focus(window, cx));
    }

    fn search(&mut self, query: String, cx: &mut Context<Self>) {
        self.query = query.trim().to_string();
        self.found.clear();
        cx.notify();
        if self.query.chars().count() < 2 || parse_link(&self.query).is_some() {
            self.task = None;
            return;
        }
        let (api, query) = (store(cx).read(cx).services.api.clone(), self.query.clone());
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let Ok(Ok(found)) = tokio::spawn(async move { api.search_all(&query).await }).await else { return };
            let _ = this.update(cx, |this, cx| {
                let songs = found.songs.into_iter().take(5).map(CatalogItem::Track);
                let albums = found.albums.into_iter().take(2).map(CatalogItem::Album);
                let artists = found.artists.into_iter().take(2).map(CatalogItem::Artist);
                this.found = songs.chain(albums).chain(artists).collect();
                cx.notify();
            });
        }));
    }

    fn commands(cx: &App) -> Vec<(T, I, Run)> {
        let store = store(cx);
        let prefs = &store.read(cx).prefs;
        let (preset, dark) = (prefs.preset, prefs.dark);
        let run = |f: fn(&mut App)| -> Run { Rc::new(move |_, cx| f(cx)) };
        vec![
            (T::PlayPause, I::Play, run(|cx| act(cx, |s, cx| s.toggle_play(cx)))),
            (T::Next, I::SkipForward, run(|cx| act(cx, |s, _| s.next()))),
            (T::Previous, I::SkipBack, run(|cx| act(cx, |s, _| s.previous()))),
            (T::Shuffle, I::Shuffle, run(|cx| act(cx, |s, cx| s.toggle_shuffle(cx)))),
            (T::MiniPlayer, I::PictureInPicture2, run(crate::windows::open_mini)),
            (T::Lyrics, I::MicVocal, run(|cx| act(cx, |_, cx| cx.emit(AppEvent::Lyrics)))),
            (T::Theater, I::Expand, run(|cx| act(cx, |_, cx| cx.emit(AppEvent::Theater)))),
            (T::ImportSpotify, I::Import, run(|cx| act(cx, |_, cx| cx.emit(AppEvent::ImportSpotify(None))))),
            (T::ToggleTheme, I::Palette, Rc::new(move |_, cx| act(cx, |s, cx| s.set_theme(preset, !dark, cx)))),
            (T::Shortcuts, I::Keyboard, Rc::new(crate::shell::show_shortcuts)),
            (T::Quit, I::LogOut, run(crate::windows::quit)),
        ]
    }
}

pub const PAGES: [(T, I, Route); 6] = [
    (T::Home, I::House, Route::Home(None)),
    (T::Library, I::Library, Route::Library(LibraryTab::Liked)),
    (T::History, I::Clock, Route::Library(LibraryTab::History)),
    (T::Offline, I::Download, Route::Offline),
    (T::Stats, I::ChartColumn, Route::Stats(Some(30))),
    (T::Settings, I::Settings, Route::Settings),
];

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wanted = self.query.to_lowercase();
        let matches = |name: T| wanted.is_empty() || name.s().to_lowercase().contains(&wanted);
        let mut runs: Vec<Vec<Run>> = Vec::new();
        let mut command = Command::new(&self.state).filterable(false).bordered(false).max_h(px(420.)).placeholder(T::PaletteHint.s());
        let mut add = |command: Command, title: T, entries: Vec<(SharedString, I, Run)>| {
            if entries.is_empty() {
                return command;
            }
            let mut group = CommandGroup::new().label(title.s());
            let mut run = Vec::new();
            for (label, icon, action) in entries {
                group = group.item(CommandItem::new().label(label).icon(Icon::new(icon)));
                run.push(action);
            }
            runs.push(run);
            command.group(group)
        };

        if let Some(link) = parse_link(&self.query) {
            let label = if matches!(link, Link::Spotify(_)) { T::ImportSpotify } else { T::OpenLink };
            let run: Run = match link {
                Link::Track(track) => Rc::new(move |_, cx| act(cx, |s, cx| s.radio(track.clone(), cx))),
                Link::Page(route) => Rc::new(move |_, cx| navigate(route.clone(), cx)),
                Link::Spotify(id) => Rc::new(move |_, cx| act(cx, |_, cx| cx.emit(AppEvent::ImportSpotify(Some(id.clone()))))),
            };
            command = add(command, T::Commands, vec![(label.s().into(), I::Link, run)]);
        } else {
            if !self.query.is_empty() {
                let query = self.query.clone();
                let run: Run = Rc::new(move |_, cx| navigate(Route::Search { query: query.clone(), songs_only: false }, cx));
                command = add(command, T::Search, vec![(format!("{}: {}", T::Search.s(), self.query).into(), I::Search, run)]);
            }
            let found = self.found.iter().map(|item| {
                let (title, subtitle, _) = item_text(item);
                let icon = match item {
                    CatalogItem::Track(_) => I::Music,
                    CatalogItem::Album(_) => I::Disc3,
                    CatalogItem::Artist(_) => I::User,
                    CatalogItem::Playlist(_) => I::ListMusic,
                };
                let item = item.clone();
                let run: Run = Rc::new(move |_, cx| open_item(&item, cx));
                (format!("{title} · {subtitle}").into(), icon, run)
            });
            command = add(command, T::Songs, found.collect());
            let pages = PAGES.into_iter().filter(|(name, ..)| matches(*name)).map(|(name, icon, route)| {
                let run: Run = Rc::new(move |_, cx| navigate(route.clone(), cx));
                (name.s().into(), icon, run)
            });
            command = add(command, T::Pages, pages.collect());
            let commands = Self::commands(cx).into_iter().filter(|(name, ..)| matches(*name)).map(|(name, icon, run)| (name.s().into(), icon, run));
            command = add(command, T::Commands, commands.collect());
        }

        let this = cx.entity().downgrade();
        command
            .bg(cx.theme().popover)
            .empty(|_, _, cx| div().p_6().text_center().text_color(cx.theme().muted_foreground).child(T::PaletteEmpty.s()))
            .on_query(move |query, _, cx| {
                let _ = this.update(cx, |this, cx| this.search(query.to_string(), cx));
            })
            .on_confirm(move |at, window, cx| {
                let Some(run) = runs.get(at.section).and_then(|group| group.get(at.row)).cloned() else { return };
                window.close_dialog(cx);
                run(window, cx);
            })
    }
}
