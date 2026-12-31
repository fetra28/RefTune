//! Katalog bertipe: pencarian, album, artis, dan playlist.
//! Jenis item dibaca dari `pageType` dan `musicVideoType`, sehingga tidak bergantung pada bahasa.
use crate::client::InnerTubeClient;
use reftune_core::{
    Album, Artist, ArtistPage, CatalogItem, CatalogPlaylist, CoreError, HomeFeed, Mood, Result, SearchResults, Shelf, Track,
};
use serde_json::{json, Value};

const WEB_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
/// Filter "Lagu" di halaman pencarian YouTube Music
const SONGS_FILTER: &str = "EgWKAQIIAWoKEAkQBRAKEAMQBA==";
const UNKNOWN_ARTIST: &str = "Unknown Artist";
/// Pengaman terhadap halaman lanjutan yang tidak pernah berakhir (100 lagu per halaman).
const MAX_PLAYLIST_PAGES: usize = 50;
const HOME_EXTRA_PAGES: usize = 2;

impl InnerTubeClient {
    async fn catalog_request(&self, endpoint: &str, query: &[(&str, &str)], body: Value) -> Result<Value> {
        self.request(endpoint, query, body, false).await
    }

    /// Memakai akun bila sudah login; tanpa login sama dengan `catalog_request`.
    /// Bila sesinya habis, halaman tetap dibuka sebagai tamu dan akun dilepas sampai login lagi.
    async fn account_request(&self, endpoint: &str, query: &[(&str, &str)], body: Value) -> Result<Value> {
        if self.signed_in() {
            match self.request(endpoint, query, body.clone(), true).await {
                Err(CoreError::SignedOut) => self.set_account(None)?,
                answer => return answer,
            }
        }
        self.catalog_request(endpoint, query, body).await
    }

    pub(crate) async fn request(&self, endpoint: &str, query: &[(&str, &str)], mut body: Value, signed: bool) -> Result<Value> {
        body["context"] = self.web_remix_context();
        // Identitas pengunjung akun tidak boleh terbawa ke permintaan anonim, dan sebaliknya.
        let visitor_of = if signed { self.account_visitor() } else { self.catalog_visitor.clone() };
        if let Some(visitor) = visitor_of.get() {
            body["context"]["client"]["visitorData"] = visitor.as_str().into();
        }
        let request = self
            .http
            .post(format!("{}/youtubei/v1/{}", self.origin, endpoint))
            .query(query)
            .header(reqwest::header::USER_AGENT, WEB_USER_AGENT)
            .json(&body);
        let response = if signed { self.sign(request) } else { request }
            .send()
            .await
            .map_err(|e| CoreError::Network(format!("Catalog request failed: {}", e)))?;
        let status = response.status();
        if signed && status == 401 {
            return Err(CoreError::SignedOut);
        }
        if !status.is_success() {
            return Err(CoreError::Api { status: status.as_u16(), message: format!("Catalog {} error", endpoint) });
        }
        let page: Value =
            response.json().await.map_err(|e| CoreError::Network(format!("Failed to parse catalog response: {}", e)))?;
        // YouTube menjawab sesi yang habis dengan halaman biasa untuk tamu.
        if signed && logged_in(&page) == Some(false) {
            return Err(CoreError::SignedOut);
        }
        if let Some(visitor) = page["responseContext"]["visitorData"].as_str() {
            let _ = visitor_of.set(visitor.to_string());
        }
        Ok(page)
    }

    /// Hasil campuran: lagu, video, album, artis, dan playlist.
    pub async fn search_all(&self, query: &str) -> Result<SearchResults> {
        Ok(parse_search(&self.catalog_request("search", &[], json!({"query": query})).await?))
    }

    /// Rak Home. `mood` adalah `Mood::params` dari feed sebelumnya.
    pub async fn home(&self, mood: Option<&str>) -> Result<HomeFeed> {
        let mut body = json!({"browseId": "FEmusic_home"});
        if let Some(params) = mood {
            body["params"] = params.into();
        }
        let mut page = self.account_request("browse", &[], body).await?;
        let mut feed = parse_home(&page);
        for _ in 0..HOME_EXTRA_PAGES {
            let Some(token) = continuation(&page) else { break };
            let query = [("ctoken", token.as_str()), ("continuation", token.as_str()), ("type", "next")];
            // Halaman lanjutan hanya pelengkap: yang sudah ada tetap ditampilkan bila gagal.
            let Ok(next) = self.account_request("browse", &query, json!({"continuation": token})).await else { break };
            feed.shelves.extend(parse_home(&next).shelves);
            page = next;
        }
        Ok(feed)
    }

    /// Saran saat mengetik di kolom cari.
    pub async fn suggestions(&self, input: &str) -> Result<Vec<String>> {
        let page = self.catalog_request("music/get_search_suggestions", &[], json!({"input": input})).await?;
        Ok(all(&page, "searchSuggestionRenderer").into_iter().map(|s| text(&s["suggestion"])).filter(|s| !s.is_empty()).collect())
    }

    /// Hanya lagu, lengkap dengan album dan durasi.
    pub async fn search_songs(&self, query: &str) -> Result<Vec<Track>> {
        let body = json!({"query": query, "params": SONGS_FILTER});
        Ok(parse_search(&self.catalog_request("search", &[], body).await?).songs)
    }

    pub async fn album(&self, browse_id: &str) -> Result<Album> {
        let page = self.catalog_request("browse", &[], json!({"browseId": browse_id})).await?;
        let mut album = parse_album(browse_id, &page)?;
        // Halaman album menunjuk ke video klip; playlist album berisi rekaman aslinya.
        let audio_id = header(&page).ok().and_then(|h| all(h, "playlistId").first()?.as_str());
        if let Some(id) = audio_id.filter(|id| id.starts_with("OLAK")) {
            let body = json!({"browseId": format!("VL{}", id)});
            if let Ok(page) = self.catalog_request("browse", &[], body).await {
                use_audio_versions(&mut album.tracks, &page);
            }
        }
        Ok(album)
    }

    pub async fn artist(&self, browse_id: &str) -> Result<ArtistPage> {
        parse_artist(browse_id, &self.catalog_request("browse", &[], json!({"browseId": browse_id})).await?)
    }

    /// Lagu terkait untuk mengisi antrean, tanpa lagu asalnya.
    pub async fn radio(&self, video_id: &str) -> Result<Vec<Track>> {
        let body = json!({"videoId": video_id, "playlistId": format!("RDAMVM{}", video_id), "isAudioOnly": true});
        let mut tracks = parse_radio(&self.catalog_request("next", &[], body).await?);
        tracks.retain(|t| t.video_id != video_id);
        Ok(tracks)
    }

    /// Seluruh isi playlist, termasuk halaman lanjutannya. Menerima ID dengan atau tanpa awalan `VL`.
    pub async fn playlist(&self, id: &str) -> Result<CatalogPlaylist> {
        let id = id.strip_prefix("VL").unwrap_or(id);
        let page = self.account_request("browse", &[], json!({"browseId": format!("VL{}", id)})).await?;
        let (mut playlist, mut next) = parse_playlist(id, &page)?;
        for _ in 0..MAX_PLAYLIST_PAGES {
            let Some(token) = next.take() else { break };
            let query = [("ctoken", token.as_str()), ("continuation", token.as_str()), ("type", "next")];
            let page = self.account_request("browse", &query, json!({"continuation": token})).await?;
            let tracks: Vec<Track> = list_items(&page).filter_map(track).collect();
            // Halaman tanpa lagu baru berarti server mengulang isi yang sama.
            if tracks.iter().all(|t| playlist.tracks.iter().any(|known| known.video_id == t.video_id)) {
                break;
            }
            playlist.tracks.extend(tracks);
            next = continuation(&page);
        }
        Ok(playlist)
    }
}

/// `None` bila jawabannya tidak menyebutkannya.
fn logged_in(page: &Value) -> Option<bool> {
    let params = all(&page["responseContext"], "params").into_iter().filter_map(Value::as_array).flatten();
    params.into_iter().find(|p| p["key"] == "logged_in").map(|p| p["value"] == "1")
}

/// Semua nilai `key` di mana pun dalam `json`, sesuai urutan dokumen.
fn find_all<'a>(json: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match json {
        Value::Object(map) => {
            for (k, v) in map {
                if k == key {
                    out.push(v);
                }
                find_all(v, key, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|v| find_all(v, key, out)),
        _ => {}
    }
}

pub(crate) fn all<'a>(json: &'a Value, key: &str) -> Vec<&'a Value> {
    let mut out = Vec::new();
    find_all(json, key, &mut out);
    out
}

pub(crate) fn list_items(json: &Value) -> impl Iterator<Item = &Value> {
    all(json, "musicResponsiveListItemRenderer").into_iter()
}

pub(crate) fn text(runs: &Value) -> String {
    runs["runs"].as_array().into_iter().flatten().filter_map(|r| r["text"].as_str()).collect()
}

/// `(browseId, jenis halaman)`, misalnya `("MPREb_…", "ALBUM")`.
fn browse_target(endpoint: &Value) -> Option<(String, &str)> {
    let browse = &endpoint["browseEndpoint"];
    let page = browse["browseEndpointContextSupportedConfigs"]["browseEndpointContextMusicConfig"]["pageType"].as_str()?;
    Some((browse["browseId"].as_str()?.to_string(), page.trim_start_matches("MUSIC_PAGE_TYPE_")))
}

pub(crate) fn thumbnail(json: &Value) -> Option<String> {
    all(json, "thumbnails").first()?.as_array()?.last()?["url"].as_str().map(str::to_string)
}

/// Artis dan album dari satu baris subjudul.
#[derive(Default)]
struct Credits {
    artists: Vec<String>,
    artist_id: Option<String>,
    album: Option<(String, String)>,
}

fn credits<'a>(runs: impl Iterator<Item = &'a Value>) -> Credits {
    let mut out = Credits::default();
    for run in runs {
        let Some((id, page)) = browse_target(&run["navigationEndpoint"]) else { continue };
        let name = run["text"].as_str().unwrap_or_default().to_string();
        match page {
            "ARTIST" | "USER_CHANNEL" => {
                // Kanal otomatis YouTube bernama "Tulus - Topic", atau "Tulus - Topik" dalam bahasa Indonesia.
                let artist = name.trim_end_matches(" - Topic").trim_end_matches(" - Topik");
                out.artists.push(artist.to_string());
                out.artist_id.get_or_insert(id);
            }
            "ALBUM" => out.album = Some((name, id)),
            _ => {}
        }
    }
    out
}

pub(crate) fn track(item: &Value) -> Option<Track> {
    let columns: Vec<&Value> = ["flexColumns", "fixedColumns"]
        .iter()
        .flat_map(|k| item[*k].as_array().into_iter().flatten())
        .filter_map(|c| c.as_object()?.values().next().map(|c| &c["text"]))
        .collect();
    let video_id = item["playlistItemData"]["videoId"]
        .as_str()
        .or_else(|| all(&item["overlay"], "videoId").first()?.as_str())?;
    let title = text(columns.first()?);
    if title.is_empty() {
        return None;
    }
    let runs = || columns.iter().skip(1).flat_map(|c| c["runs"].as_array().into_iter().flatten());
    let credits = credits(runs());
    let duration_ms = runs()
        .filter_map(|r| r["text"].as_str())
        .filter(|t| InnerTubeClient::is_time_str(t))
        .map(InnerTubeClient::parse_duration_str)
        .find(|d| *d > 0)
        .unwrap_or(0);
    let artist_name = if credits.artists.is_empty() {
        // Sebagian artis tidak punya halaman, jadi namanya hanya teks: "Lagu • Artis • 3:45".
        let line = columns.get(1).map(|c| text(c)).unwrap_or_default();
        let parts: Vec<&str> = line.split(" • ").filter(|p| !p.is_empty() && !InnerTubeClient::is_time_str(p)).collect();
        parts.get(1).or(parts.first()).unwrap_or(&UNKNOWN_ARTIST).to_string()
    } else {
        credits.artists.join(", ")
    };
    let (album_name, album_id) = credits.album.unzip();
    Some(Track {
        title,
        artist_name,
        artist_id: credits.artist_id,
        album_name,
        album_id,
        duration_ms,
        thumbnail_url: thumbnail(&item["thumbnail"]),
        ..Track::placeholder(video_id)
    })
}

fn year(subtitle: &str) -> Option<String> {
    subtitle
        .split(" • ")
        .find(|p| p.len() == 4 && p.bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_string)
}

/// Kartu atau baris yang membuka album, artis, atau playlist.
fn entity(target: (String, &str), title: String, subtitle: &Value, thumbnail_url: Option<String>) -> Option<CatalogItem> {
    let (id, page) = target;
    let line = text(subtitle);
    Some(match page {
        "ALBUM" => {
            let credits = credits(subtitle["runs"].as_array().into_iter().flatten());
            CatalogItem::Album(Album {
                id,
                title,
                artist_name: credits.artists.join(", "),
                artist_id: credits.artist_id,
                year: year(&line),
                thumbnail_url,
                tracks: Vec::new(),
            })
        }
        "ARTIST" => CatalogItem::Artist(Artist {
            id,
            name: title,
            thumbnail_url,
            subscribers: line.split(" • ").last().filter(|s| !s.is_empty()).map(str::to_string),
        }),
        "PLAYLIST" => CatalogItem::Playlist(CatalogPlaylist {
            id: id.trim_start_matches("VL").to_string(),
            title,
            subtitle: line,
            thumbnail_url,
            tracks: Vec::new(),
        }),
        _ => return None,
    })
}

/// Baris daftar: lagu, atau tautan ke album, artis, dan playlist.
pub(crate) fn row_item(item: &Value) -> Option<CatalogItem> {
    if let Some(target) = browse_target(&item["navigationEndpoint"]) {
        let column = |i: usize| &item["flexColumns"][i]["musicResponsiveListItemFlexColumnRenderer"]["text"];
        return entity(target, text(column(0)), column(1), thumbnail(&item["thumbnail"]));
    }
    track(item).map(CatalogItem::Track)
}

/// Kartu bergambar di rak: album, artis, playlist, atau video.
pub(crate) fn card_item(card: &Value) -> Option<CatalogItem> {
    let thumbnail_url = thumbnail(&card["thumbnailRenderer"]);
    if let Some(target) = browse_target(&card["navigationEndpoint"]) {
        return entity(target, text(&card["title"]), &card["subtitle"], thumbnail_url);
    }
    let id = card["navigationEndpoint"]["watchEndpoint"]["videoId"].as_str()?;
    let credits = credits(card["subtitle"]["runs"].as_array().into_iter().flatten());
    Some(CatalogItem::Track(Track {
        title: text(&card["title"]),
        artist_name: if credits.artists.is_empty() { text(&card["subtitle"]) } else { credits.artists.join(", ") },
        artist_id: credits.artist_id,
        thumbnail_url,
        ..Track::placeholder(id)
    }))
}

fn parse_home(json: &Value) -> HomeFeed {
    let moods = all(json, "chipCloudChipRenderer").into_iter().filter_map(|chip| {
        let params = chip["navigationEndpoint"]["browseEndpoint"]["params"].as_str()?;
        Some(Mood { title: text(&chip["text"]), params: params.to_string() })
    });
    let shelves = all(json, "musicCarouselShelfRenderer").into_iter().filter_map(|shelf| {
        let items: Vec<CatalogItem> = shelf["contents"]
            .as_array()?
            .iter()
            .filter_map(|item| match item.get("musicResponsiveListItemRenderer") {
                Some(row) => row_item(row),
                None => card_item(item.get("musicTwoRowItemRenderer")?),
            })
            .collect();
        let title = text(&shelf["header"]["musicCarouselShelfBasicHeaderRenderer"]["title"]);
        // Rak tidak punya penanda tetap, jadi judulnya yang dikenali, dalam dua bahasa yang diminta RefTune.
        let listen_again = ["listen again", "dengarkan lagi", "dengarkan kembali", "putar lagi"].contains(&title.trim().to_lowercase().as_str());
        (!items.is_empty()).then_some(Shelf { title, listen_again, items })
    });
    HomeFeed { moods: moods.collect(), shelves: shelves.collect() }
}

fn parse_search(json: &Value) -> SearchResults {
    let mut out = SearchResults::default();
    if let Some(card) = all(json, "musicCardShelfRenderer").first() {
        let title = text(&card["title"]);
        if let Some(target) = browse_target(&card["title"]["runs"][0]["navigationEndpoint"]) {
            out.top = entity(target, title, &card["subtitle"], thumbnail(&card["thumbnail"]));
        } else if let Some(id) = all(&card["title"], "videoId").first().and_then(|v| v.as_str()) {
            let line = text(&card["subtitle"]);
            let credits = credits(card["subtitle"]["runs"].as_array().into_iter().flatten());
            let duration_ms = line.split(" • ").filter(|p| InnerTubeClient::is_time_str(p)).map(InnerTubeClient::parse_duration_str).next();
            out.top = Some(CatalogItem::Track(Track {
                title,
                artist_name: if credits.artists.is_empty() { UNKNOWN_ARTIST.into() } else { credits.artists.join(", ") },
                artist_id: credits.artist_id,
                duration_ms: duration_ms.unwrap_or(0),
                thumbnail_url: thumbnail(&card["thumbnail"]),
                ..Track::placeholder(id)
            }));
        }
    }
    for item in list_items(json) {
        match row_item(item) {
            Some(CatalogItem::Track(track)) if is_song(item) => out.songs.push(track),
            Some(CatalogItem::Track(track)) => out.videos.push(track),
            Some(CatalogItem::Album(album)) => out.albums.push(album),
            Some(CatalogItem::Artist(artist)) => out.artists.push(artist),
            Some(CatalogItem::Playlist(playlist)) => out.playlists.push(playlist),
            None => {}
        }
    }
    out
}

fn is_song(item: &Value) -> bool {
    all(item, "musicVideoType").first().and_then(|v| v.as_str()) == Some("MUSIC_VIDEO_TYPE_ATV")
}

pub(crate) fn header(json: &Value) -> Result<&Value> {
    ["musicResponsiveHeaderRenderer", "musicImmersiveHeaderRenderer", "musicVisualHeaderRenderer"]
        .iter()
        .find_map(|key| all(json, key).into_iter().next())
        .ok_or_else(|| CoreError::NotFound("Page has no header; it may have been removed".to_string()))
}

fn parse_album(id: &str, json: &Value) -> Result<Album> {
    let header = header(json)?;
    let credits = credits(header["straplineTextOne"]["runs"].as_array().into_iter().flatten());
    let title = text(&header["title"]);
    let artist_name = text(&header["straplineTextOne"]);
    let thumbnail_url = thumbnail(&header["thumbnail"]);
    let tracks = all(json, "musicShelfRenderer")
        .into_iter()
        .flat_map(list_items)
        .filter_map(track)
        .map(|mut t| {
            // Baris album tidak mengulang nama album, cover, dan artis utamanya.
            if t.artist_id.is_none() {
                t.artist_name = artist_name.clone();
                t.artist_id = credits.artist_id.clone();
            }
            t.album_name = Some(title.clone());
            t.album_id = Some(id.to_string());
            t.thumbnail_url = t.thumbnail_url.or_else(|| thumbnail_url.clone());
            t
        })
        .collect();
    Ok(Album {
        id: id.to_string(),
        year: year(&text(&header["subtitle"])),
        artist_id: credits.artist_id.clone(),
        artist_name: artist_name.clone(),
        title: title.clone(),
        thumbnail_url: thumbnail_url.clone(),
        tracks,
    })
}

fn use_audio_versions(tracks: &mut [Track], playlist: &Value) {
    let shelves = all(playlist, "musicPlaylistShelfRenderer");
    let audio: Vec<Track> = shelves.into_iter().take(1).flat_map(list_items).filter_map(track).collect();
    // Jumlah yang berbeda berarti ada lagu yang tidak tersedia, sehingga urutannya tidak bisa dipasangkan.
    if audio.len() == tracks.len() {
        for (track, audio) in tracks.iter_mut().zip(audio) {
            track.video_id = audio.video_id;
            track.duration_ms = audio.duration_ms;
        }
    }
}

fn parse_artist(id: &str, json: &Value) -> Result<ArtistPage> {
    let header = header(json)?;
    let name = text(&header["title"]);
    let mut cards = SearchResults::default();
    for card in all(json, "musicTwoRowItemRenderer") {
        match card_item(card) {
            Some(CatalogItem::Album(album)) => cards.albums.push(album),
            Some(CatalogItem::Artist(artist)) => cards.artists.push(artist),
            Some(CatalogItem::Playlist(playlist)) => cards.playlists.push(playlist),
            Some(CatalogItem::Track(_)) | None => {}
        }
    }
    for album in cards.albums.iter_mut().filter(|a| a.artist_name.is_empty()) {
        album.artist_name = name.clone();
        album.artist_id = Some(id.to_string());
    }
    Ok(ArtistPage {
        artist: Artist {
            id: id.to_string(),
            name,
            thumbnail_url: thumbnail(&header["thumbnail"]),
            subscribers: Some(text(&header["monthlyListenerCount"])).filter(|s| !s.is_empty()),
        },
        top_songs: all(json, "musicShelfRenderer").into_iter().flat_map(list_items).filter_map(track).collect(),
        releases: cards.albums,
        playlists: cards.playlists,
        related: cards.artists,
    })
}

fn parse_radio(json: &Value) -> Vec<Track> {
    let panel = all(json, "playlistPanelRenderer").into_iter().next().unwrap_or(&Value::Null);
    let items = panel["contents"].as_array().into_iter().flatten();
    items
        .filter_map(|item| {
            // Pembungkus berisi versi lagu dan versi video; cukup ambil yang utama.
            let wrapped = &item["playlistPanelVideoWrapperRenderer"]["primaryRenderer"];
            let item = [item, wrapped].into_iter().find_map(|i| i.get("playlistPanelVideoRenderer"))?;
            let credits = credits(item["longBylineText"]["runs"].as_array().into_iter().flatten());
            let (album_name, album_id) = credits.album.unzip();
            Some(Track {
                title: text(&item["title"]),
                artist_name: if credits.artists.is_empty() { text(&item["shortBylineText"]) } else { credits.artists.join(", ") },
                artist_id: credits.artist_id,
                album_name,
                album_id,
                duration_ms: InnerTubeClient::parse_duration_str(&text(&item["lengthText"])),
                thumbnail_url: thumbnail(&item["thumbnail"]),
                ..Track::placeholder(item["videoId"].as_str()?)
            })
        })
        .collect()
}

/// Token halaman berikutnya, dalam format lama maupun baru.
pub(crate) fn continuation(json: &Value) -> Option<String> {
    let old = all(json, "nextContinuationData").first().and_then(|c| c["continuation"].as_str());
    old.or_else(|| all(json, "continuationCommand").first()?["token"].as_str()).map(str::to_string)
}

fn parse_playlist(id: &str, json: &Value) -> Result<(CatalogPlaylist, Option<String>)> {
    let header = header(json)?;
    // Hanya rak playlist: rak lain berisi rekomendasi, bukan isi playlist.
    let shelf = all(json, "musicPlaylistShelfRenderer").into_iter().next().unwrap_or(&Value::Null);
    let playlist = CatalogPlaylist {
        id: id.to_string(),
        title: text(&header["title"]),
        subtitle: text(&header["secondSubtitle"]),
        thumbnail_url: thumbnail(&header["thumbnail"]),
        tracks: list_items(shelf).filter_map(track).collect(),
    };
    Ok((playlist, continuation(shelf)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn run(text: &str, page: &str) -> Value {
        if page.is_empty() {
            return json!({"text": text});
        }
        json!({"text": text, "navigationEndpoint": {"browseEndpoint": {
            "browseId": format!("{page}-id"),
            "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": format!("MUSIC_PAGE_TYPE_{page}")}}
        }}})
    }

    fn song(id: &str, kind: &str, title: &str, line: Vec<Value>, time: &str) -> Value {
        json!({"musicResponsiveListItemRenderer": {
            "playlistItemData": {"videoId": id},
            "overlay": {"musicVideoType": format!("MUSIC_VIDEO_TYPE_{kind}")},
            "flexColumns": [
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": title}]}}},
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": line}}}
            ],
            "fixedColumns": [{"musicResponsiveListItemFixedColumnRenderer": {"text": {"runs": [{"text": time}]}}}]
        }})
    }

    #[test]
    fn search_groups_results_and_keeps_long_songs() {
        let mut artist = song("", "", "Tulus", vec![run("Artis • 47 jt audiens", "")], "");
        artist["musicResponsiveListItemRenderer"]["navigationEndpoint"] = run("", "ARTIST")["navigationEndpoint"].clone();
        let out = parse_search(&json!([
            {"musicCardShelfRenderer": {"title": {"runs": [run("Manusia", "ALBUM")]}, "subtitle": {"runs": [run("Album • ", ""), run("Tulus", "ARTIST"), run(" • 2022", "")]}}},
            song("a", "ATV", "Lagu Panjang (1 Hour)", vec![run("A", "ARTIST"), run(" & ", ""), run("B", "ARTIST"), run(" • ", ""), run("Album", "ALBUM")], "1:02:03"),
            song("b", "OMV", "Klip", vec![run("Video", ""), run(" • ", ""), run("Tanpa Halaman", ""), run(" • ", ""), run("3.45", "")], ""),
            artist
        ]));
        assert_eq!((out.songs.len(), out.videos.len(), out.artists.len(), out.albums.len()), (1, 1, 1, 0));
        let long = &out.songs[0];
        assert_eq!((long.artist_name.as_str(), long.album_id.as_deref(), long.duration_ms), ("A, B", Some("ALBUM-id"), 3_723_000));
        assert_eq!((out.videos[0].artist_name.as_str(), out.videos[0].duration_ms), ("Tanpa Halaman", 225_000));
        let Some(CatalogItem::Album(top)) = out.top else { panic!("hasil teratas hilang") };
        assert_eq!((top.artist_name.as_str(), top.year.as_deref()), ("Tulus", Some("2022")));
    }

    #[test]
    fn album_tracks_inherit_artist_and_album() {
        let json = json!({
            "musicResponsiveHeaderRenderer": {"title": {"runs": [{"text": "Manusia"}]}, "subtitle": {"runs": [{"text": "Album • 2022"}]}, "straplineTextOne": {"runs": [run("Tulus", "ARTIST")]}},
            "musicShelfRenderer": {"contents": [song("a", "ATV", "Kelana", vec![], "3.12")]}
        });
        let album = parse_album("MPREb_1", &json).unwrap();
        let t = &album.tracks[0];
        assert_eq!((t.artist_name.as_str(), t.album_name.as_deref(), t.duration_ms), ("Tulus", Some("Manusia"), 192_000));
        assert_eq!(album.year.as_deref(), Some("2022"));
        assert!(parse_album("x", &json!({})).is_err());

        let mut tracks = album.tracks;
        let playlist = |n: usize| json!({"musicPlaylistShelfRenderer": {"contents": vec![song("audio", "ATV", "Kelana", vec![], "3.10"); n]}});
        use_audio_versions(&mut tracks, &playlist(2));
        assert_eq!(tracks[0].video_id, "a");
        use_audio_versions(&mut tracks, &playlist(1));
        assert_eq!((tracks[0].video_id.as_str(), tracks[0].duration_ms), ("audio", 190_000));
    }

    #[test]
    fn home_has_moods_and_mixed_shelves() {
        let shelf = |title: &str, contents: Vec<Value>| json!({"musicCarouselShelfRenderer": {
            "header": {"musicCarouselShelfBasicHeaderRenderer": {"title": {"runs": [{"text": title}]}}}, "contents": contents}});
        let mut playlist = json!({"musicTwoRowItemRenderer": {"title": {"runs": [{"text": "Rock"}]}}});
        playlist["musicTwoRowItemRenderer"]["navigationEndpoint"] = run("", "PLAYLIST")["navigationEndpoint"].clone();
        let feed = parse_home(&json!([
            {"chipCloudChipRenderer": {"text": {"runs": [{"text": "Fokus"}]}, "navigationEndpoint": {"browseEndpoint": {"params": "p"}}}},
            shelf("Mix", vec![song("a", "ATV", "A", vec![run("X", "ARTIST")], "")]),
            shelf("Playlist", vec![playlist]),
            shelf("Kosong", vec![]),
            shelf("Dengarkan lagi", vec![song("b", "ATV", "B", vec![run("X", "ARTIST")], "")])
        ]));
        assert_eq!((feed.moods[0].title.as_str(), feed.moods[0].params.as_str()), ("Fokus", "p"));
        assert_eq!(feed.shelves.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Mix", "Playlist", "Dengarkan lagi"]);
        assert_eq!(feed.shelves.iter().map(|s| s.listen_again).collect::<Vec<_>>(), [false, false, true]);
        assert!(matches!(&feed.shelves[1].items[0], CatalogItem::Playlist(p) if p.title == "Rock"));
    }

    #[test]
    fn radio_takes_one_version_of_each_song() {
        let video = |id: &str| json!({"playlistPanelVideoRenderer": {"videoId": id, "title": {"runs": [{"text": id}]}, "lengthText": {"runs": [{"text": "6:00"}]}, "longBylineText": {"runs": [run("Tulus", "ARTIST")]}}});
        let tracks = parse_radio(&json!({"playlistPanelRenderer": {"contents": [
            video("a"),
            {"playlistPanelVideoWrapperRenderer": {"primaryRenderer": video("b"), "counterpart": [{"counterpartRenderer": video("c")}]}}
        ]}}));
        assert_eq!(tracks.iter().map(|t| t.video_id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!((tracks[0].duration_ms, tracks[0].artist_name.as_str()), (360_000, "Tulus"));
    }

    #[test]
    fn playlist_ignores_recommendations_outside_its_shelf() {
        let json = json!({
            "musicResponsiveHeaderRenderer": {"title": {"runs": [{"text": "P"}]}},
            "musicPlaylistShelfRenderer": {
                "contents": [song("a", "UGC", "A", vec![run("X", "USER_CHANNEL")], "1.00")],
                "continuations": [{"nextContinuationData": {"continuation": "T"}}]
            },
            "musicShelfRenderer": {"contents": [song("z", "ATV", "Saran", vec![], "1.00")]}
        });
        let (playlist, next) = parse_playlist("PL1", &json).unwrap();
        assert_eq!(playlist.tracks.iter().map(|t| t.video_id.as_str()).collect::<Vec<_>>(), ["a"]);
        assert_eq!(next.as_deref(), Some("T"));
    }

    /// Server kecil yang menjawab setiap permintaan (baris pertama dan body) dengan status dan JSON.
    pub(crate) fn serve(answer: impl Fn(&str) -> (u16, String) + Send + 'static) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let (mut request, mut chunk) = (Vec::new(), [0; 4096]);
                loop {
                    let n = stream.read(&mut chunk).unwrap();
                    request.extend(&chunk[..n]);
                    let text = String::from_utf8_lossy(&request).to_lowercase();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                    let length = head.split("content-length: ").nth(1).map_or(0, |v| v.lines().next().unwrap().parse().unwrap());
                    if n == 0 || body.len() >= length {
                        break;
                    }
                }
                let (status, body) = answer(&String::from_utf8_lossy(&request));
                let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                stream.write_all((head + &body).as_bytes()).unwrap();
            }
        });
        origin
    }

    #[tokio::test]
    async fn long_playlists_keep_one_visitor_and_never_loop() {
        let origin = serve(|request| {
            let songs = |ids: &[&str]| ids.iter().map(|id| song(id, "ATV", id, vec![run("X - Topik", "ARTIST")], "")).collect::<Vec<_>>();
            let next = json!({"nextContinuationData": {"continuation": "lanjut"}});
            let page = if !request.contains("lanjut") {
                json!({"responseContext": {"visitorData": "tamu-1"}, "header": {"musicResponsiveHeaderRenderer": {"title": {"runs": [{"text": "P"}]}}},
                    "musicPlaylistShelfRenderer": {"contents": songs(&["a", "b"]), "more": next}})
            } else if request.contains("tamu-1") {
                // Setelah halaman kedua, server terus mengulang isi yang sama.
                json!([songs(&["c", "b"]), next])
            } else {
                json!([songs(&["a", "b"]), next])
            };
            (200, page.to_string())
        });
        let api = crate::InnerTubeClient::with_locale("ID", "id").with_origin(origin);
        let playlist = tokio::time::timeout(std::time::Duration::from_secs(10), api.playlist("PL")).await.unwrap().unwrap();
        assert_eq!(playlist.tracks.iter().map(|t| t.video_id.as_str()).collect::<String>(), "abcb");
        assert_eq!(playlist.tracks[0].artist_name, "X");
    }

    #[tokio::test]
    async fn only_account_pages_carry_the_cookie() {
        use std::sync::{Arc, Mutex};
        let signed = Arc::new(Mutex::new(Vec::new()));
        let seen = signed.clone();
        let origin = serve(move |request| {
            let path = request.split_whitespace().nth(1).unwrap().split('?').next().unwrap().to_string();
            let has = |name: &str| request.to_lowercase().contains(&format!("\r\n{name}: "));
            assert_eq!(has("cookie"), has("authorization"));
            if has("cookie") {
                seen.lock().unwrap().push(path.clone());
            }
            if path == "/" {
                return (200, r#""VISITOR_DATA":"tamu""#.into());
            }
            let guest = json!({"responseContext": {"serviceTrackingParams": [{"params": [{"key": "logged_in", "value": "0"}]}]}});
            (200, if request.contains("PLhabis") { guest } else { json!({}) }.to_string())
        });
        let api = crate::InnerTubeClient::with_locale("ID", "id").with_origin(origin);
        let engine_copy = api.clone();
        api.set_account(Some("SAPISID=kunci")).unwrap();
        for api in [&api, &engine_copy] {
            let _ = api.get_stream_info("a").await;
            let _ = (api.search_all("a").await, api.search_songs("a").await, api.suggestions("a").await, api.radio("a").await);
        }
        assert!(signed.lock().unwrap().is_empty(), "pemutaran dan pencarian harus anonim");
        api.home(None).await.unwrap();
        assert_eq!(*signed.lock().unwrap(), ["/youtubei/v1/browse"]);
        assert!(matches!(api.account_playlist("PLhabis").await, Err(CoreError::SignedOut)));
        // Sesi yang habis: halaman dibuka sebagai tamu, dan akun tidak dipakai lagi.
        assert!(!matches!(api.playlist("PLhabis").await, Err(CoreError::SignedOut)));
        assert!(!api.signed_in());
        api.home(None).await.unwrap();
        assert_eq!(signed.lock().unwrap().len(), 3);
        assert!(matches!(api.library(crate::LibraryKind::Albums).await, Err(CoreError::SignedOut)));
    }

    #[tokio::test]
    async fn rejected_visitor_is_replaced_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let (visits, players) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (v, p) = (visits.clone(), players.clone());
        let origin = serve(move |request| {
            if request.starts_with("GET / ") {
                return (200, format!(r#""VISITOR_DATA":"tamu-{}""#, v.fetch_add(1, Ordering::SeqCst)));
            }
            p.fetch_add(1, Ordering::SeqCst);
            let ok = json!({"playabilityStatus": {"status": "OK"}, "streamingData": {"adaptiveFormats": [
                {"itag": 140, "mimeType": "audio/mp4; codecs=mp4a", "url": "http://x/"}]}});
            if request.contains("tamu-1") && !request.contains("rusak") { (200, ok.to_string()) } else { (400, "{}".into()) }
        });
        let api = crate::InnerTubeClient::with_locale("ID", "id").with_origin(origin);
        assert!(api.get_stream_info("a").await.is_ok());
        assert!(api.get_stream_info("rusak").await.is_err());
        assert_eq!((visits.load(Ordering::SeqCst), players.load(Ordering::SeqCst)), (3, 4));
    }
}
