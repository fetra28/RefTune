//! Isi halaman. Semua halaman selain Pengaturan memakai bentuk yang sama.
use crate::i18n::T;
use crate::route::{catalog_item, LibraryTab, Route};
use crate::store::Services;
use reftune_core::{Album, CatalogItem, HomeFeed, Playlist, Result, Shelf, Track};
use reftune_storage::{CacheRepository, HistoryRepository, PlaylistRepository, SavedRepository, TrackRepository};
use std::collections::HashSet;
use std::sync::Arc;

pub const HOME_SETTING: &str = "home_feed";
const HISTORY_ROWS: usize = 500;

#[derive(Clone, Default)]
pub struct Content {
    pub hero: Option<Hero>,
    pub tabs: Vec<(String, Route)>,
    pub notice: Option<String>,
    pub sections: Vec<Section>,
    /// Menampilkan kolom saring dan urutan.
    pub filterable: bool,
    /// Pesan saat tidak ada isi.
    pub empty: Option<T>,
    /// ID playlist lokal, bila isinya dapat diubah pengguna.
    pub local: Option<String>,
}

#[derive(Clone)]
pub struct Hero {
    pub kind: T,
    pub title: String,
    pub subtitle: String,
    pub cover: Option<String>,
    /// Item katalog yang dapat disimpan ke koleksi.
    pub item: Option<CatalogItem>,
}

#[derive(Clone)]
pub enum Section {
    Tracks { title: String, tracks: Arc<Vec<Track>>, play: PlayMode },
    /// Rak yang bergulir ke samping
    Shelf { title: String, items: Arc<Vec<CatalogItem>> },
    /// Daftar ke bawah
    Items { title: String, items: Arc<Vec<CatalogItem>> },
    Playlists(Arc<Vec<Playlist>>),
    Summary { listened_ms: u64, plays: u64 },
    Ranking { title: String, rows: Arc<Vec<(String, u64)>> },
}

/// Apa yang masuk antrean saat satu lagu diklik.
#[derive(Clone, Copy, PartialEq)]
pub enum PlayMode {
    /// Seluruh daftar, bernomor
    Album,
    /// Seluruh daftar
    List,
    /// Lagu itu saja, lalu lagu terkait
    Single,
}

fn tracks(title: impl Into<String>, tracks: Vec<Track>, play: PlayMode) -> Option<Section> {
    (!tracks.is_empty()).then(|| Section::Tracks { title: title.into(), tracks: Arc::new(tracks), play })
}

fn shelf(title: impl Into<String>, items: Vec<CatalogItem>) -> Option<Section> {
    (!items.is_empty()).then(|| Section::Shelf { title: title.into(), items: Arc::new(items) })
}

fn total_time(list: &[Track]) -> String {
    let count = T::SongCount.with(list.len());
    match list.iter().map(|t| t.duration_ms).sum() {
        0 => count,
        total => format!("{count} · {}", crate::i18n::long_duration(total)),
    }
}

fn join(parts: &[&str]) -> String {
    parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" · ")
}

/// Isi yang dapat ditampilkan sebelum internet menjawab.
pub fn cached(route: &Route, services: &Services) -> Option<Content> {
    if *route != Route::Home(None) {
        return None;
    }
    let feed: HomeFeed = serde_json::from_str(&services.db.get_setting(HOME_SETTING).ok()??).ok()?;
    Some(home(feed, None, services))
}

pub async fn load(route: Route, services: Services) -> Result<Content> {
    let Services { api, db, .. } = &services;
    Ok(match route {
        Route::Home(mood) => match api.home(mood.as_deref()).await {
            Ok(feed) => {
                if mood.is_none() && !feed.shelves.is_empty() {
                    let _ = db.set_setting(HOME_SETTING, &serde_json::to_string(&feed).unwrap_or_default());
                }
                home(feed, mood, &services)
            }
            Err(e) => {
                let mut content = cached(&Route::Home(mood), &services).ok_or_else(|| e.clone_text())?;
                content.notice = Some(T::ShowingCached.with(e));
                content
            }
        },
        Route::Search { query, songs_only } => {
            let tab = |title: T, songs_only| (title.s().to_string(), Route::Search { query: query.clone(), songs_only });
            let mut content = Content { tabs: vec![tab(T::All, false), tab(T::Songs, true)], empty: Some(T::EmptySearch), ..Default::default() };
            if songs_only {
                content.sections.extend(tracks("", api.search_songs(&query).await?, PlayMode::Single));
                return Ok(content);
            }
            let found = api.search_all(&query).await?;
            let top = found.top.map(|top| Section::Items { title: T::TopResult.s().into(), items: Arc::new(vec![top]) });
            content.sections = [
                top,
                tracks(T::Songs.s(), found.songs, PlayMode::Single),
                tracks(T::Videos.s(), found.videos, PlayMode::Single),
                shelf(T::Albums.s(), found.albums.into_iter().map(CatalogItem::Album).collect()),
                shelf(T::Artists.s(), found.artists.into_iter().map(CatalogItem::Artist).collect()),
                shelf(T::Playlists.s(), found.playlists.into_iter().map(CatalogItem::Playlist).collect()),
            ]
            .into_iter()
            .flatten()
            .collect();
            content
        }
        Route::Album(id) => {
            let mut album = api.album(&id).await?;
            let list = std::mem::take(&mut album.tracks);
            let hero = Hero {
                kind: T::Album,
                title: album.title.clone(),
                subtitle: join(&[&album.artist_name, album.year.as_deref().unwrap_or_default(), &total_time(&list)]),
                cover: album.thumbnail_url.clone(),
                item: Some(CatalogItem::Album(Album { id, ..album })),
            };
            collection(hero, list, PlayMode::Album)
        }
        Route::Playlist(id) => {
            let mut playlist = api.playlist(&id).await?;
            let list = std::mem::take(&mut playlist.tracks);
            playlist.id = id;
            let hero = Hero {
                kind: T::Playlist,
                title: playlist.title.clone(),
                subtitle: total_time(&list),
                cover: playlist.thumbnail_url.clone(),
                item: Some(CatalogItem::Playlist(playlist)),
            };
            collection(hero, list, PlayMode::List)
        }
        Route::Artist(id) => {
            let page = api.artist(&id).await?;
            Content {
                hero: Some(Hero {
                    kind: T::Artist,
                    title: page.artist.name.clone(),
                    subtitle: page.artist.subscribers.clone().unwrap_or_default(),
                    cover: page.artist.thumbnail_url.clone(),
                    item: Some(CatalogItem::Artist(page.artist)),
                }),
                sections: [
                    tracks(T::PopularSongs.s(), page.top_songs, PlayMode::List),
                    shelf(T::Releases.s(), page.releases.into_iter().map(CatalogItem::Album).collect()),
                    shelf(T::Playlists.s(), page.playlists.into_iter().map(CatalogItem::Playlist).collect()),
                    shelf(T::RelatedArtists.s(), page.related.into_iter().map(CatalogItem::Artist).collect()),
                ]
                .into_iter()
                .flatten()
                .collect(),
                empty: Some(T::EmptyPage),
                ..Default::default()
            }
        }
        Route::Local(id) => {
            let playlists = PlaylistRepository::new(db);
            let playlist = playlists.get_all()?.into_iter().find(|p| p.id == id);
            let playlist = playlist.ok_or_else(|| reftune_core::CoreError::NotFound(T::MyPlaylist.s().into()))?;
            let list = playlists.get_tracks(&id)?;
            let hero = Hero {
                kind: T::MyPlaylist,
                title: playlist.name,
                subtitle: total_time(&list),
                cover: list.iter().find_map(|t| t.thumbnail_url.clone()),
                item: None,
            };
            Content { empty: Some(T::EmptyPlaylist), local: Some(id), ..collection(hero, list, PlayMode::List) }
        }
        Route::Library(tab) => library(tab, &services)?,
        Route::Offline => {
            let list = CacheRepository::new(db).get_pinned_tracks()?;
            Content {
                filterable: true,
                sections: tracks(total_time(&list), list, PlayMode::List).into_iter().collect(),
                empty: Some(T::EmptyOffline),
                ..Default::default()
            }
        }
        Route::Stats(days) => stats(days, &services)?,
        Route::Settings => Content::default(),
    })
}

/// `CoreError` tidak dapat disalin, sedangkan pesannya dipakai dua kali.
trait CloneText {
    fn clone_text(&self) -> reftune_core::CoreError;
}

impl CloneText for reftune_core::CoreError {
    fn clone_text(&self) -> reftune_core::CoreError {
        reftune_core::CoreError::Network(self.to_string())
    }
}

fn collection(hero: Hero, list: Vec<Track>, play: PlayMode) -> Content {
    Content {
        hero: Some(hero),
        filterable: list.len() > 1,
        sections: tracks("", list, play).into_iter().collect(),
        empty: Some(T::EmptyPage),
        ..Default::default()
    }
}

fn home(feed: HomeFeed, mood: Option<String>, services: &Services) -> Content {
    let mut tabs = vec![(T::All.s().to_string(), Route::Home(None))];
    tabs.extend(feed.moods.into_iter().map(|m| (m.title, Route::Home(Some(m.params)))));
    let recent = if mood.is_none() { HistoryRepository::new(&services.db).get_recent(100).unwrap_or_default() } else { Vec::new() };
    let mut seen = HashSet::new();
    // Versi lagu dan versi video punya ID berbeda, tetapi tampak sama di rak.
    let mut new = |t: &Track| seen.insert(t.video_id.clone()) & seen.insert(format!("{}\n{}", t.title, t.artist_name).to_lowercase());
    let mut recent: Vec<_> = recent.into_iter().filter(&mut new).take(20).map(CatalogItem::Track).collect();
    let (again, shelves): (Vec<_>, Vec<_>) = feed.shelves.into_iter().partition(|shelf| shelf.listen_again);
    recent.extend(again.into_iter().flat_map(|shelf| shelf.items).filter(|item| !matches!(item, CatalogItem::Track(t) if !new(t))));
    let recent = shelf(T::ListenAgain.s(), recent);
    let shelves = shelves.into_iter().filter_map(|Shelf { title, items, .. }| shelf(title, items));
    Content { tabs, sections: recent.into_iter().chain(shelves).collect(), empty: Some(T::EmptyPage), ..Default::default() }
}

fn library(tab: LibraryTab, services: &Services) -> Result<Content> {
    let db = &services.db;
    let saved = |kind: &str| -> Result<Vec<Section>> {
        let items: Vec<_> = SavedRepository::new(db).all()?.iter().filter(|s| s.kind == kind).map(catalog_item).collect();
        Ok(if items.is_empty() { Vec::new() } else { vec![Section::Items { title: String::new(), items: Arc::new(items) }] })
    };
    let (sections, empty) = match tab {
        LibraryTab::Liked => {
            let list = TrackRepository::new(db).get_liked_tracks()?;
            (tracks(total_time(&list), list, PlayMode::List).into_iter().collect(), T::EmptyLiked)
        }
        LibraryTab::Playlists => {
            let own: Vec<_> = PlaylistRepository::new(db).get_all()?.into_iter().filter(|p| p.id != "favorites").collect();
            // Tetap ditampilkan saat kosong, karena berisi tombol buat playlist.
            let mut sections = vec![Section::Playlists(Arc::new(own))];
            sections.extend(saved("playlist")?);
            (sections, T::EmptyPlaylists)
        }
        LibraryTab::Albums => (saved("album")?, T::EmptySaved),
        LibraryTab::Artists => (saved("artist")?, T::EmptySaved),
        LibraryTab::History => {
            let mut days: Vec<(String, Vec<Track>)> = Vec::new();
            for (ago, date, track) in HistoryRepository::new(db).entries(HISTORY_ROWS)? {
                let title = match ago {
                    0 => T::Today.s().to_string(),
                    1 => T::Yesterday.s().to_string(),
                    _ => date,
                };
                match days.last_mut() {
                    Some((day, list)) if *day == title => list.push(track),
                    _ => days.push((title, vec![track])),
                }
            }
            (days.into_iter().filter_map(|(day, list)| tracks(day, list, PlayMode::List)).collect(), T::EmptyHistory)
        }
    };
    let names = [
        (T::LikedSongs, LibraryTab::Liked),
        (T::Playlists, LibraryTab::Playlists),
        (T::Albums, LibraryTab::Albums),
        (T::Artists, LibraryTab::Artists),
        (T::History, LibraryTab::History),
    ];
    Ok(Content {
        tabs: names.map(|(name, tab)| (name.s().to_string(), Route::Library(tab))).into(),
        filterable: !sections.is_empty(),
        sections,
        empty: Some(empty),
        ..Default::default()
    })
}

fn stats(days: Option<u32>, services: &Services) -> Result<Content> {
    let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs() as i64);
    let stats = HistoryRepository::new(&services.db).stats(days.map_or(0, |days| now - days as i64 * 86_400))?;
    let ranking = |title: T, rows: Vec<(String, u64)>| Section::Ranking { title: title.s().into(), rows: Arc::new(rows) };
    let sections = if stats.plays == 0 {
        Vec::new()
    } else {
        let songs = stats.tracks.iter().map(|(track, _)| track.clone()).collect();
        let mut sections = vec![Section::Summary { listened_ms: stats.listened_ms, plays: stats.plays }];
        sections.extend(tracks(T::TopSongs.s(), songs, PlayMode::Album));
        sections.push(ranking(T::TopArtists, stats.artists));
        if !stats.albums.is_empty() {
            sections.push(ranking(T::TopAlbums, stats.albums));
        }
        sections
    };
    let tab = |title: T, days| (title.s().to_string(), Route::Stats(days));
    Ok(Content {
        tabs: vec![tab(T::Last7, Some(7)), tab(T::Last30, Some(30)), tab(T::LastYear, Some(365)), tab(T::AllTime, None)],
        sections,
        empty: Some(T::EmptyStats),
        ..Default::default()
    })
}

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Sort {
    #[default]
    Default,
    Title,
    Artist,
    Duration,
}

/// Urutan indeks yang tampil setelah disaring dan diurutkan.
pub fn arrange(list: &[Track], filter: &str, sort: Sort) -> Vec<usize> {
    let filter = filter.trim().to_lowercase();
    let matches = |t: &Track| {
        filter.is_empty() || [Some(&t.title), Some(&t.artist_name), t.album_name.as_ref()].into_iter().flatten().any(|s| s.to_lowercase().contains(&filter))
    };
    let mut order: Vec<usize> = (0..list.len()).filter(|i| matches(&list[*i])).collect();
    match sort {
        Sort::Default => {}
        Sort::Title => order.sort_by_cached_key(|i| list[*i].title.to_lowercase()),
        Sort::Artist => order.sort_by_cached_key(|i| list[*i].artist_name.to_lowercase()),
        Sort::Duration => order.sort_by_key(|i| list[*i].duration_ms),
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;
    use reftune_innertube::{InnerTubeClient, LyricsService};
    use reftune_storage::{CacheManager, Database};

    fn track(id: &str, title: &str, artist: &str, duration_ms: u64) -> Track {
        Track { title: title.into(), artist_name: artist.into(), duration_ms, ..Track::placeholder(id) }
    }

    #[test]
    fn lists_are_filtered_and_sorted_without_losing_songs() {
        let list = [track("1", "Zebra", "tulus", 3), track("2", "apel", "Raisa", 1), track("3", "Mangga", "Tulus", 2)];
        assert_eq!(arrange(&list, " TULUS ", Sort::Default), [0, 2]);
        assert_eq!(arrange(&list, "", Sort::Title), [1, 2, 0]);
        assert_eq!(arrange(&list, "", Sort::Artist), [1, 0, 2]);
        assert_eq!(arrange(&list, "", Sort::Duration), [1, 2, 0]);
        assert!(arrange(&list, "xyz", Sort::Title).is_empty());
    }

    /// Tanpa internet: halaman lokal tetap terisi dan Home memakai feed terakhir.
    #[test]
    fn local_pages_work_without_internet() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let dir = std::env::temp_dir().join(format!("reftune-content-{}", std::process::id()));
        let db = Database::in_memory().unwrap();
        let services = Services {
            api: InnerTubeClient::with_locale("ID", "id").with_origin("http://127.0.0.1:9"),
            db: db.clone(),
            cache: Arc::new(CacheManager::at(&dir, db.clone()).unwrap()),
            lyrics: Arc::new(LyricsService::new()),
            dir: dir.clone(),
            gate: Arc::default(),
        };
        let get = |route: Route| runtime.block_on(load(route, services.clone()));

        assert!(get(Route::Home(None)).is_err());
        let song = track("a", "Lagu", "Artis", 60_000);
        let row = |title: &str, listen_again, songs: Vec<Track>| Shelf { title: title.into(), listen_again, items: songs.into_iter().map(CatalogItem::Track).collect() };
        let feed = HomeFeed { moods: vec![], shelves: vec![row("Mix", false, vec![song.clone()])] };
        db.set_setting(HOME_SETTING, &serde_json::to_string(&feed).unwrap()).unwrap();
        let home = get(Route::Home(None)).unwrap();
        assert!(home.notice.is_some() && home.sections.len() == 1);
        assert!(get(Route::Home(Some("mood".into()))).is_err());

        TrackRepository::new(&db).upsert(&song).unwrap();
        TrackRepository::new(&db).toggle_like("a").unwrap();
        HistoryRepository::new(&db).record_play("a", 45_000, true).unwrap();
        // Rak "Putar lagi" dari YouTube menyatu dengan riwayat di perangkat.
        let again = vec![song.clone(), track("video", "LAGU", "artis", 0), track("b", "Lain", "Artis", 0)];
        let feed = HomeFeed { moods: vec![], shelves: vec![row("Mix", false, vec![song.clone()]), row("Listen again", true, again)] };
        let shelves: Vec<_> = super::home(feed, None, &services).sections.into_iter().map(|s| match s {
            Section::Shelf { title, items } => (title, items.iter().map(|i| if let CatalogItem::Track(t) = i { t.video_id.as_str() } else { "" }).collect::<String>()),
            _ => panic!(),
        }).collect();
        assert_eq!(shelves, [(T::ListenAgain.s().to_string(), "ab".to_string()), ("Mix".into(), "a".into())]);
        let playlist = PlaylistRepository::new(&db).create("P", None).unwrap();
        for route in [
            Route::Library(LibraryTab::Liked),
            Route::Library(LibraryTab::History),
            Route::Library(LibraryTab::Playlists),
            Route::Stats(Some(7)),
        ] {
            assert!(!get(route.clone()).unwrap().sections.is_empty(), "{route:?}");
        }
        for route in [Route::Library(LibraryTab::Albums), Route::Offline, Route::Local(playlist.id)] {
            let content = get(route.clone()).unwrap();
            assert!(content.sections.is_empty() && content.empty.is_some(), "{route:?}");
        }
        assert!(get(Route::Local("tidak-ada".into())).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
