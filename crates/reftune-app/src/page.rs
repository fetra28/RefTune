//! Satu tampilan untuk semua halaman. Isinya diubah menjadi baris, dan hanya baris yang terlihat yang digambar.
use crate::content::{self, arrange, Content, Hero, PlayMode, Section, Sort};
use crate::account::PlaylistChange;
use crate::i18n::{long_duration, T};
use crate::route::Route;
use crate::store::{act, navigate, store, AppEvent};
use crate::widgets::*;
use gpui_kit::assets::IconName as I;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use reftune_core::Track;
use std::rc::Rc;

enum Load {
    Loading,
    Ready,
    Failed(String),
}

#[derive(Clone, Copy)]
enum Row {
    Hero,
    Tabs,
    Notice,
    Tools,
    Title(usize),
    Track { section: usize, position: usize },
    Shelf(usize),
    Item { section: usize, index: usize },
    NewPlaylist,
    ImportPlaylist,
    Playlist { section: usize, index: usize },
    Summary(usize),
    Rank { section: usize, index: usize },
    Empty(T),
}

pub struct PageView {
    pub route: Route,
    load: Load,
    content: Content,
    rows: Vec<Row>,
    /// Urutan lagu yang tampil di tiap bagian
    orders: Vec<Rc<Vec<usize>>>,
    shelves: Vec<ScrollHandle>,
    list: ListState,
    filter: Entity<InputState>,
    sort: Sort,
    /// Lebar halaman, bukan jendela: panel dan sidebar ikut mengurangi ruang.
    width: Pixels,
    revision: u64,
    task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl PageView {
    pub fn new(route: Route, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(T::FilterHint.s()));
        let store = store(cx);
        let subscriptions = vec![
            cx.subscribe(&filter, |this: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.arrange_rows(cx);
                }
            }),
            cx.observe(&store, |this: &mut Self, store, cx| {
                let revision = store.read(cx).revision;
                if std::mem::replace(&mut this.revision, revision) != revision && this.is_local() {
                    this.reload(cx);
                }
                cx.notify();
            }),
        ];
        let revision = store.read(cx).revision;
        let mut this = Self {
            route,
            load: Load::Loading,
            content: Content::default(),
            rows: Vec::new(),
            orders: Vec::new(),
            shelves: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(300.)),
            filter,
            sort: Sort::Default,
            width: px(0.),
            revision,
            task: None,
            _subscriptions: subscriptions,
        };
        if let Some(content) = content::cached(&this.route, &store.read(cx).services) {
            this.show(content, cx);
        }
        this.reload(cx);
        this
    }

    fn is_local(&self) -> bool {
        matches!(self.route, Route::Library(_) | Route::Offline | Route::Stats(_) | Route::Local(_))
    }

    /// Berpindah tab di halaman yang sama.
    pub fn change_tab(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        self.route = route;
        self.load = Load::Loading;
        self.sort = Sort::Default;
        self.filter.update(cx, |filter, cx| filter.set_value("", window, cx));
        self.content = Content { tabs: std::mem::take(&mut self.content.tabs), ..Default::default() };
        self.arrange_rows(cx);
        self.list.scroll_to(ListOffset { item_ix: 0, offset_in_item: px(0.) });
        self.reload(cx);
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if matches!(self.load, Load::Failed(_)) {
            self.load = Load::Loading;
        }
        let services = store(cx).read(cx).services.clone();
        let task = tokio::spawn(content::load(self.route.clone(), services));
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(content)) => this.show(content, cx),
                    Ok(Err(e)) => this.fail(e.to_string(), cx),
                    Err(e) => this.fail(e.to_string(), cx),
                }
            });
        }));
        cx.notify();
    }

    fn fail(&mut self, reason: String, cx: &mut Context<Self>) {
        // Isi yang sudah tampil tidak dibuang hanya karena pembaruan gagal.
        if matches!(self.load, Load::Ready) && !self.is_local() {
            act(cx, |_, cx| cx.emit(AppEvent::Toast { text: format!("{}: {reason}", T::LoadFailed.s()), error: true }));
        } else {
            self.load = Load::Failed(reason);
        }
        cx.notify();
    }

    fn show(&mut self, content: Content, cx: &mut Context<Self>) {
        self.load = Load::Ready;
        self.content = content;
        self.arrange_rows(cx);
    }

    fn arrange_rows(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter.read(cx).value().to_string();
        let content = &self.content;
        let mut rows = Vec::new();
        if content.hero.is_some() {
            rows.push(Row::Hero);
        }
        if content.tabs.len() > 1 {
            rows.push(Row::Tabs);
        }
        if content.notice.is_some() {
            rows.push(Row::Notice);
        }
        if content.filterable {
            rows.push(Row::Tools);
        }
        self.orders.clear();
        self.shelves.resize_with(content.sections.len(), ScrollHandle::new);
        let before = rows.len();
        let wanted = filter.trim().to_lowercase();
        let named = |name: &str| wanted.is_empty() || name.to_lowercase().contains(&wanted);
        for (section, part) in content.sections.iter().enumerate() {
            let mut order = Vec::new();
            match part {
                Section::Tracks { title, tracks, .. } => {
                    order = arrange(tracks, &filter, self.sort);
                    if !order.is_empty() && !title.is_empty() {
                        rows.push(Row::Title(section));
                    }
                    rows.extend((0..order.len()).map(|position| Row::Track { section, position }));
                }
                Section::Shelf { .. } => rows.extend([Row::Title(section), Row::Shelf(section)]),
                Section::Items { title, items } => {
                    if !title.is_empty() {
                        rows.push(Row::Title(section));
                    }
                    let shown = items.iter().enumerate().filter(|(_, item)| named(&item_text(item).0));
                    rows.extend(shown.map(|(index, _)| Row::Item { section, index }));
                }
                Section::Playlists(playlists) => {
                    rows.extend([Row::NewPlaylist, Row::ImportPlaylist]);
                    let shown = playlists.iter().enumerate().filter(|(_, p)| named(&p.name));
                    rows.extend(shown.map(|(index, _)| Row::Playlist { section, index }));
                }
                Section::Summary { .. } => rows.push(Row::Summary(section)),
                Section::Ranking { rows: ranks, .. } => {
                    rows.push(Row::Title(section));
                    rows.extend((0..ranks.len()).map(|index| Row::Rank { section, index }));
                }
            }
            self.orders.push(Rc::new(order));
        }
        let nothing = rows.len() == before || matches!(rows[before..], [Row::NewPlaylist, Row::ImportPlaylist]);
        if nothing && matches!(self.load, Load::Ready) {
            if !wanted.is_empty() {
                rows.push(Row::Empty(T::EmptyFilter));
            } else if let Some(text) = content.empty {
                rows.push(Row::Empty(text));
            }
        }
        self.rows = rows;
        // Memuat ulang tidak menggulir halaman ke atas.
        let top = self.list.logical_scroll_top();
        self.list.reset(self.rows.len());
        if top.item_ix < self.rows.len() {
            self.list.scroll_to(top);
        }
        cx.notify();
    }

    fn all_tracks(&self) -> Vec<Track> {
        self.content.sections.iter().find_map(|s| if let Section::Tracks { tracks, .. } = s { Some(tracks.to_vec()) } else { None }).unwrap_or_default()
    }

    fn hero(&self, hero: &Hero, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let tracks = Rc::new(self.all_tracks());
        let size = if narrow { px(120.) } else { px(184.) };
        let art = cover(hero.cover.as_deref(), size, hero.kind == T::Artist, cx);
        let theme = cx.theme().clone();
        let saved = hero.item.as_ref().and_then(crate::route::saved_item).map(|s| store(cx).read(cx).is_saved(&s.kind, &s.browse_id));
        let with = |run: fn(Vec<Track>, &mut App)| {
            let tracks = tracks.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| run(tracks.to_vec(), cx)
        };
        let none = tracks.is_empty();
        let mut buttons = h_flex()
            .flex_wrap()
            .gap_2()
            .pt_3()
            .child(
                Button::new("play-all")
                    .primary()
                    .icon(Icon::new(I::Play))
                    .label(T::Play.s())
                    .disabled(none)
                    .on_click(with(|tracks, cx| act(cx, |s, _| s.play(tracks, 0)))),
            )
            .child(
                Button::new("shuffle-all")
                    .icon(Icon::new(I::Shuffle))
                    .label(T::Shuffle.s())
                    .disabled(none)
                    .on_click(with(|tracks, cx| act(cx, |s, cx| s.play_shuffled(tracks, cx)))),
            )
            .child(icon_button("radio-all", I::Radio, T::StartRadio.s()).disabled(none).on_click(with(|tracks, cx| {
                if let Some(track) = tracks.into_iter().next() {
                    act(cx, |s, cx| s.radio(track, cx));
                }
            })))
            .child(
                icon_button("queue-all", I::ListEnd, T::AddToQueue.s())
                    .disabled(none)
                    .on_click(with(|tracks, cx| act(cx, |s, cx| s.enqueue(tracks, cx)))),
            );
        if hero.kind != T::Artist {
            buttons = buttons.child(
                icon_button("download-all", I::Download, T::DownloadAll.s())
                    .disabled(none)
                    .on_click(with(|tracks, cx| act(cx, |s, cx| s.download(tracks, cx)))),
            );
        }
        if let (Some(saved), Some(item)) = (saved, hero.item.clone()) {
            let (icon, label) =
                if saved { (I::BookmarkCheck, T::RemoveFromLibrary) } else { (I::Bookmark, T::SaveToLibrary) };
            let menu_of = item.clone();
            buttons = buttons
                .child(
                    icon_button("save", icon, label.s()).toggled(saved).on_click(move |_, _, cx| act(cx, |s, cx| s.toggle_saved(&item, cx))),
                )
                .child(icon_button("hero-more", I::Ellipsis, T::More.s()).dropdown_menu(move |menu, _, cx| item_menu(menu, &menu_of, cx)));
        }
        if let Some(id) = self.content.local.clone() {
            let name = hero.title.clone();
            buttons = buttons.child(
                icon_button("hero-more", I::Ellipsis, T::More.s())
                    .dropdown_menu(move |menu, _, cx| local_playlist_menu(menu, &id, &name, cx)),
            );
        }
        h_flex()
            .pb_5()
            .gap_6()
            .items_end()
            .child(art)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(div().text_sm().text_color(theme.muted_foreground).child(hero.kind.s()))
                    .child(
                        div()
                            .text_size(if narrow { px(24.) } else { px(34.) })
                            .line_height(relative(1.35))
                            .font_weight(FontWeight::BOLD)
                            .line_clamp(2)
                            .child(SharedString::from(&hero.title)),
                    )
                    .child(div().text_color(theme.muted_foreground).line_clamp(2).child(SharedString::from(&hero.subtitle)))
                    .child(buttons),
            )
            .into_any_element()
    }

    fn tabs(&self) -> AnyElement {
        let tabs = self.content.tabs.iter().enumerate().map(|(i, (title, route))| {
            let active = *route == self.route;
            let route = route.clone();
            let button = Button::new(("tab", i)).label(title.clone()).small().rounded(px(999.)).toggled(active);
            if active { button.primary() } else { button }.on_click(move |_, _, cx| {
                if !active {
                    navigate(route.clone(), cx);
                }
            })
        });
        h_flex().pb_4().gap_2().flex_wrap().children(tabs).into_any_element()
    }

    fn tools(&self, cx: &mut Context<Self>) -> AnyElement {
        let has_tracks = self.content.sections.iter().any(|s| matches!(s, Section::Tracks { .. }));
        let (sort, this) = (self.sort, cx.entity().downgrade());
        let names = [(Sort::Default, T::SortDefault), (Sort::Title, T::SortTitle), (Sort::Artist, T::SortArtist), (Sort::Duration, T::SortDuration)];
        let current = names.iter().find(|(s, _)| *s == sort).map_or(T::Sort, |(_, name)| *name);
        h_flex()
            .pb_3()
            .gap_2()
            .child(
                div().w(px(260.)).child(
                    Input::new(&self.filter)
                        .small()
                        .cleanable(true)
                        .aria_label(T::FilterHint.s())
                        .prefix(Icon::new(I::Search).small().text_color(cx.theme().muted_foreground)),
                ),
            )
            .when(has_tracks, |row| {
                row.child(
                    Button::new("sort")
                        .small()
                        .icon(Icon::new(I::SortAscending))
                        .label(current.s())
                        .accessibility_label(format!("{}: {}", T::Sort.s(), current.s()))
                        .dropdown_menu(move |mut menu, _, _| {
                            for (choice, name) in names {
                                let this = this.clone();
                                menu = menu.item(PopupMenuItem::new(name.s()).checked(choice == sort).on_click(move |_, _, cx| {
                                    let _ = this.update(cx, |this, cx| {
                                        this.sort = choice;
                                        this.arrange_rows(cx);
                                    });
                                }));
                            }
                            menu
                        }),
                )
            })
            .into_any_element()
    }

    fn title(&self, section: usize, cx: &mut Context<Self>) -> AnyElement {
        let (title, scrolls) = match &self.content.sections[section] {
            Section::Tracks { title, .. } | Section::Items { title, .. } | Section::Ranking { title, .. } => (title, false),
            Section::Shelf { title, .. } => (title, true),
            Section::Playlists(_) | Section::Summary { .. } => return div().into_any_element(),
        };
        let handle = self.shelves[section].clone();
        let scroll = |id: &'static str, icon: I, label: T, direction: f32| {
            let handle = handle.clone();
            icon_button((id, section), icon, label.s()).small().on_click(cx.listener(move |_, _, _, cx| {
                let step = handle.bounds().size.width * 0.8 * direction;
                let x = (handle.offset().x + step).clamp(-handle.max_offset().x, px(0.));
                handle.set_offset(point(x, px(0.)));
                cx.notify();
            }))
        };
        h_flex()
            .pt_4()
            .pb_2()
            .gap_1()
            .child(heading(title.clone()).flex_1())
            .when(scrolls, |row| {
                row.child(scroll("shelf-back", I::ChevronLeft, T::Back, 1.)).child(scroll("shelf-next", I::ChevronRight, T::Forward, -1.))
            })
            .into_any_element()
    }

    fn track(&self, section: usize, position: usize, wide: bool, cx: &mut Context<Self>) -> AnyElement {
        let Section::Tracks { tracks, play, .. } = &self.content.sections[section] else { return div().into_any_element() };
        let order = self.orders[section].clone();
        let index = order[position];
        let mode = *play;
        let list = tracks.clone();
        let play: Run = Rc::new(move |cx| {
            act(cx, |store, cx| match mode {
                PlayMode::Single => store.radio(list[index].clone(), cx),
                _ => store.play(order.iter().map(|i| list[*i].clone()).collect(), position),
            })
        });
        let local = self.content.local.clone().map(|playlist| LocalRow { playlist, index, count: tracks.len() });
        let row = TrackRow {
            id: ElementId::NamedInteger(format!("track-{section}").into(), position as u64),
            track: &tracks[index],
            number: (mode == PlayMode::Album).then_some(position + 1),
            wide,
            local: local.clone(),
            play,
        }
        .build(cx);
        // Menyeret hanya masuk akal pada urutan aslinya.
        let sortable = self.sort == Sort::Default && self.orders[section].len() == tracks.len();
        let Some(LocalRow { playlist, .. }) = local.filter(|_| sortable) else { return row };
        let theme = cx.theme().clone();
        div()
            .id(("drag", position))
            .on_drag(DragTrack { index, title: tracks[index].title.clone().into() }, |drag, _, _, cx| cx.new(|_| drag.clone()))
            .drag_over::<DragTrack>(move |style, _, _, _| style.border_t_2().border_color(theme.link))
            .on_drop(move |drag: &DragTrack, _, cx| {
                let (from, playlist) = (drag.index, playlist.clone());
                act(cx, |s, cx| s.change_playlist(&playlist, PlaylistChange::Move { from, to: index }, cx));
            })
            .child(row)
            .into_any_element()
    }

    fn row(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(index).copied() else { return div().into_any_element() };
        let (wide, narrow) = (self.width > px(760.), self.width < px(560.));
        let theme = cx.theme().clone();
        let element = match row {
            Row::Hero => {
                let hero = self.content.hero.clone();
                hero.map_or_else(|| div().into_any_element(), |hero| self.hero(&hero, narrow, cx))
            }
            Row::Tabs => self.tabs(),
            Row::Notice => h_flex()
                .mb_3()
                .p_3()
                .gap_2()
                .rounded(theme.radius)
                .bg(theme.muted)
                .child(Icon::new(I::CloudOff).flex_none())
                .child(div().flex_1().min_w_0().child(self.content.notice.clone().unwrap_or_default()))
                .into_any_element(),
            Row::Tools => self.tools(cx),
            Row::Title(section) => self.title(section, cx),
            Row::Track { section, position } => self.track(section, position, wide, cx),
            Row::Shelf(section) => {
                let Section::Shelf { items, .. } = &self.content.sections[section] else { return div().into_any_element() };
                let cards: Vec<_> = items.iter().enumerate().map(|(i, item)| card(("card", i), item, cx)).collect();
                h_flex()
                    .id(("shelf", section))
                    // Cover sejajar dengan judul rak.
                    .ml(px(-9.))
                    .items_start()
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.shelves[section])
                    .children(cards)
                    .into_any_element()
            }
            Row::Item { section, index } => {
                let Section::Items { items, .. } = &self.content.sections[section] else { return div().into_any_element() };
                item_row(ElementId::NamedInteger(format!("item-{section}").into(), index as u64), &items[index], cx)
            }
            Row::NewPlaylist | Row::ImportPlaylist => {
                let import = matches!(row, Row::ImportPlaylist);
                let (id, icon, label) = if import { ("import-playlist", I::Import, T::ImportSpotify) } else { ("new-playlist", I::Plus, T::NewPlaylist) };
                let icon = div()
                    .size(px(48.))
                    .flex_none()
                    .rounded(px(6.))
                    .bg(theme.muted)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(icon));
                plain_row(id, icon, label.s().into(), String::new(), move |cx| {
                    act(cx, |_, cx| cx.emit(if import { AppEvent::ImportSpotify(None) } else { AppEvent::NewPlaylist(Vec::new()) }))
                }, cx)
                .into_any_element()
            }
            Row::Playlist { section, index } => {
                let Section::Playlists(playlists) = &self.content.sections[section] else { return div().into_any_element() };
                let playlist = playlists[index].clone();
                let art = cover(playlist.cover_path.as_deref(), px(48.), false, cx);
                let id = playlist.id.clone();
                plain_row(
                    ("playlist", index),
                    art,
                    playlist.name.clone(),
                    T::SongCount.with(playlist.track_count),
                    move |cx| navigate(Route::Local(id.clone()), cx),
                    cx,
                )
                .context_menu(move |menu, _, cx| local_playlist_menu(menu, &playlist.id, &playlist.name, cx))
                .into_any_element()
            }
            Row::Summary(section) => {
                let Section::Summary { listened_ms, plays } = self.content.sections[section] else { return div().into_any_element() };
                let card = crate::theme::glass(cx).card;
                let box_of = |label: T, value: String| {
                    v_flex()
                        .flex_1()
                        .p_4()
                        .gap_1()
                        .rounded(theme.radius_lg)
                        .bg(card)
                        .child(div().text_sm().text_color(theme.muted_foreground).child(label.s()))
                        .child(div().text_2xl().font_weight(FontWeight::BOLD).child(value))
                };
                h_flex()
                    .gap_3()
                    .child(box_of(T::ListeningTime, long_duration(listened_ms)))
                    .child(box_of(T::PlayCount, plays.to_string()))
                    .into_any_element()
            }
            Row::Rank { section, index } => {
                let Section::Ranking { rows, .. } = &self.content.sections[section] else { return div().into_any_element() };
                let (name, count) = &rows[index];
                let share = *count as f32 / rows[0].1.max(1) as f32;
                v_flex()
                    .py_2()
                    .px_2()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_3()
                            .child(div().flex_1().min_w_0().truncate().child(SharedString::from(name)))
                            .child(div().text_sm().text_color(theme.muted_foreground).child(T::Times.with(count))),
                    )
                    .child(div().h(px(4.)).w_full().rounded(px(2.)).bg(theme.muted).child(div().h_full().w(relative(share)).rounded(px(2.)).bg(theme.link)))
                    .into_any_element()
            }
            Row::Empty(text) => self.message(I::Music, text.s().into(), None, cx),
        };
        div().px_6().when(index == 0, |this| this.pt_5()).when(index + 1 == self.rows.len(), |this| this.pb_6()).child(element).into_any_element()
    }

    fn message(&self, icon: I, text: String, detail: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let retry = detail.is_some();
        let muted = cx.theme().muted_foreground;
        v_flex()
            .w_full()
            .py_12()
            .px_6()
            .gap_3()
            .items_center()
            .text_center()
            .child(Icon::new(icon).with_size(px(32.)).text_color(muted))
            .child(div().max_w(px(460.)).child(text))
            .children(detail.map(|detail| div().max_w(px(460.)).text_sm().text_color(muted).child(detail)))
            .when(retry, |this| {
                this.child(Button::new("retry").primary().label(T::Retry.s()).on_click(cx.listener(|this, _, _, cx| this.reload(cx))))
            })
            .into_any_element()
    }
}

impl Render for PageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.load {
            Load::Failed(reason) => {
                let reason = reason.clone();
                self.message(I::CloudOff, T::LoadFailed.s().into(), Some(reason), cx)
            }
            Load::Loading if self.rows.is_empty() || matches!(self.rows[..], [Row::Tabs]) => v_flex()
                .size_full()
                .when(!self.rows.is_empty(), |this| this.child(div().px_6().pt_5().child(self.tabs())))
                .child(
                    v_flex()
                        .id("loading")
                        .aria_label(T::Loading.s())
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .child(Spinner::new().large().color(cx.theme().muted_foreground)),
                )
                .into_any_element(),
            _ => list(self.list.clone(), cx.processor(|this, index, _, cx| this.row(index, cx))).size_full().into_any_element(),
        };
        let this = cx.entity();
        // Diukur sebelum baris digambar, jadi langsung berlaku di frame yang sama.
        let measure = canvas(move |area, _, cx| this.update(cx, |this, _| this.width = area.size.width), |_, _, _, _| {});
        // GPUI membuang tinggi semua baris saat lebar berubah, lalu mengira daftar berakhir di baris yang sudah digambar.
        // Perkiraan setinggi baris lagu dipasang setelah daftar disusun, supaya scrollbar mencapai baris terakhir.
        let list = self.list.clone();
        let estimate = canvas(move |_, _, _| drop(list.with_uniform_item_height(px(56.))), |_, _, _, _| {});
        div()
            .relative()
            .size_full()
            .child(measure.absolute().size_full())
            .child(body)
            .child(estimate.absolute().size_full())
            .vertical_scrollbar(&self.list)
    }
}
