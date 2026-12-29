use reftune_core::{CatalogItem, Track};
use reftune_storage::SavedItem;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryTab {
    Liked,
    Playlists,
    Albums,
    Artists,
    History,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    /// Isi: `Mood::params`
    Home(Option<String>),
    Search { query: String, songs_only: bool },
    Library(LibraryTab),
    Offline,
    /// Isi: jumlah hari; `None` untuk semua waktu
    Stats(Option<u32>),
    Settings,
    Album(String),
    Artist(String),
    Playlist(String),
    /// Playlist milik pengguna di perangkat
    Local(String),
}

impl Route {
    /// Pindah tab di halaman yang sama tidak menambah riwayat navigasi.
    pub fn same_page(&self, other: &Route) -> bool {
        use Route::*;
        matches!((self, other), (Home(_), Home(_)) | (Library(_), Library(_)) | (Stats(_), Stats(_)))
            || matches!((self, other), (Search { query: a, .. }, Search { query: b, .. }) if a == b)
    }

    pub fn of(item: &CatalogItem) -> Option<Route> {
        match item {
            CatalogItem::Track(_) => None,
            CatalogItem::Album(a) => Some(Route::Album(a.id.clone())),
            CatalogItem::Artist(a) => Some(Route::Artist(a.id.clone())),
            CatalogItem::Playlist(p) => Some(Route::Playlist(p.id.clone())),
        }
    }

    pub fn of_saved(kind: &str, id: &str) -> Option<Route> {
        match kind {
            "album" => Some(Route::Album(id.into())),
            "artist" => Some(Route::Artist(id.into())),
            "playlist" => Some(Route::Playlist(id.into())),
            "local" => Some(Route::Local(id.into())),
            _ => None,
        }
    }
}

pub fn saved_item(item: &CatalogItem) -> Option<SavedItem> {
    let (kind, browse_id, title, subtitle, thumbnail_url) = match item {
        CatalogItem::Track(_) => return None,
        CatalogItem::Album(a) => ("album", &a.id, &a.title, a.artist_name.clone(), &a.thumbnail_url),
        CatalogItem::Artist(a) => ("artist", &a.id, &a.name, a.subscribers.clone().unwrap_or_default(), &a.thumbnail_url),
        CatalogItem::Playlist(p) => ("playlist", &p.id, &p.title, p.subtitle.clone(), &p.thumbnail_url),
    };
    Some(SavedItem { kind: kind.into(), browse_id: browse_id.clone(), title: title.clone(), subtitle, thumbnail_url: thumbnail_url.clone() })
}

pub fn catalog_item(saved: &SavedItem) -> CatalogItem {
    use reftune_core::{Album, Artist, CatalogPlaylist};
    let (id, title, thumbnail_url) = (saved.browse_id.clone(), saved.title.clone(), saved.thumbnail_url.clone());
    match saved.kind.as_str() {
        "album" => CatalogItem::Album(Album {
            id,
            title,
            artist_name: saved.subtitle.clone(),
            artist_id: None,
            year: None,
            thumbnail_url,
            tracks: Vec::new(),
        }),
        "artist" => CatalogItem::Artist(Artist {
            id,
            name: title,
            thumbnail_url,
            subscribers: Some(saved.subtitle.clone()).filter(|s| !s.is_empty()),
        }),
        _ => CatalogItem::Playlist(CatalogPlaylist { id, title, subtitle: saved.subtitle.clone(), thumbnail_url, tracks: Vec::new() }),
    }
}

pub fn track_link(video_id: &str) -> String {
    format!("https://music.youtube.com/watch?v={video_id}")
}

pub fn route_link(route: &Route) -> Option<String> {
    match route {
        Route::Album(id) => Some(format!("https://music.youtube.com/browse/{id}")),
        Route::Artist(id) => Some(format!("https://music.youtube.com/channel/{id}")),
        Route::Playlist(id) => Some(format!("https://music.youtube.com/playlist?list={}", id.strip_prefix("VL").unwrap_or(id))),
        _ => None,
    }
}

pub enum Link {
    Track(Track),
    Page(Route),
    /// ID playlist Spotify, untuk diimpor
    Spotify(String),
}

/// Tautan YouTube, YouTube Music, atau playlist Spotify yang ditempel pengguna.
pub fn parse_link(text: &str) -> Option<Link> {
    let text = text.trim();
    let spotify = |id: &str| (id.len() == 22 && id.chars().all(|c| c.is_ascii_alphanumeric())).then(|| Link::Spotify(id.to_string()));
    if let Some(id) = text.strip_prefix("spotify:playlist:") {
        return spotify(id);
    }
    let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")).unwrap_or(text);
    let (host, rest) = rest.split_once('/')?;
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let query = query.split('#').next().unwrap_or_default();
    let param = |name: &str| query.split('&').find_map(|pair| pair.split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v));
    let valid = |id: &str| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let video = |id: &str| (id.len() == 11 && valid(id)).then(|| Link::Track(Track::placeholder(id)));
    let page = |id: &str, route: fn(String) -> Route| valid(id).then(|| Link::Page(route(id.to_string())));
    let host = host.to_ascii_lowercase();
    if host == "youtu.be" {
        return video(path);
    }
    if host == "open.spotify.com" {
        // Di depannya bisa ada bahasa: `/intl-id/playlist/…`.
        return spotify(path.split_once("playlist/")?.1.trim_end_matches('/'));
    }
    if !matches!(host.trim_start_matches("www.").trim_start_matches("m."), "youtube.com" | "music.youtube.com") {
        return None;
    }
    match path.split('/').collect::<Vec<_>>()[..] {
        ["watch"] => video(param("v")?),
        ["playlist"] => page(param("list")?, Route::Playlist),
        ["shorts" | "embed", id] => video(id),
        ["channel", id] => page(id, Route::Artist),
        ["browse", id] if id.starts_with("MPRE") => page(id, Route::Album),
        ["browse", id] if id.starts_with("UC") => page(id, Route::Artist),
        ["browse", id] if id.starts_with("VL") => page(id, Route::Playlist),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_open_the_right_page() {
        let describe = |text: &str| match parse_link(text) {
            Some(Link::Track(t)) => format!("track {}", t.video_id),
            Some(Link::Page(route)) => format!("{route:?}"),
            Some(Link::Spotify(id)) => format!("spotify {id}"),
            None => "-".into(),
        };
        for (text, expected) in [
            (" https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RD ", "track dQw4w9WgXcQ"),
            ("https://youtu.be/dQw4w9WgXcQ?si=x", "track dQw4w9WgXcQ"),
            ("www.youtube.com/shorts/dQw4w9WgXcQ", "track dQw4w9WgXcQ"),
            ("https://www.youtube.com/playlist?list=PLabc-1", "Playlist(\"PLabc-1\")"),
            ("https://music.youtube.com/browse/MPREb_x", "Album(\"MPREb_x\")"),
            ("https://music.youtube.com/channel/UCabc", "Artist(\"UCabc\")"),
            ("https://youtube.com/watch?v=short", "-"),
            ("https://youtube.com.evil.test/watch?v=dQw4w9WgXcQ", "-"),
            ("https://example.com/watch?v=dQw4w9WgXcQ", "-"),
            ("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=ab", "spotify 37i9dQZF1DXcBWIGoYBM5M"),
            ("https://open.spotify.com/intl-id/playlist/37i9dQZF1DXcBWIGoYBM5M", "spotify 37i9dQZF1DXcBWIGoYBM5M"),
            ("spotify:playlist:37i9dQZF1DXcBWIGoYBM5M", "spotify 37i9dQZF1DXcBWIGoYBM5M"),
            ("https://open.spotify.com/playlist/../../x", "-"),
            ("https://open.spotify.com/album/37i9dQZF1DXcBWIGoYBM5M", "-"),
            ("hati-hati di jalan", "-"),
        ] {
            assert_eq!(describe(text), expected, "{text}");
        }
    }

    #[test]
    fn copied_links_can_be_opened_again() {
        for route in [Route::Album("MPREb_x".into()), Route::Artist("UCabc".into()), Route::Playlist("PLabc".into())] {
            assert!(matches!(parse_link(&route_link(&route).unwrap()), Some(Link::Page(r)) if r == route));
        }
        assert!(matches!(parse_link(&track_link("dQw4w9WgXcQ")), Some(Link::Track(_))));
    }
}
