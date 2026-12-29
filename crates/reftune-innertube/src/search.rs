use crate::client::{InnerTubeClient, INNERTUBE_API_BASE};
use reftune_core::{CoreError, Result, Track};
use serde_json::json;
use tracing::debug;

impl InnerTubeClient {
    /// Search YouTube Music catalog
    pub async fn search(&self, query: &str) -> Result<Vec<Track>> {
        let url = format!("{}/search", INNERTUBE_API_BASE);
        let body = json!({
            "context": self.web_remix_context(),
            "query": query
        });

        debug!("Searching YouTube Music for: {}", query);
        let response = self
            .http
            .post(&url)
            .header(
                reqwest::header::USER_AGENT,
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
            )
            .json(&body)
            .send()
            .await
            .map_err(|e| CoreError::Network(format!("Search request failed: {}", e)))?;

        if !response.status().is_success() {
            return Err(CoreError::Api {
                status: response.status().as_u16(),
                message: format!("Search API error: {}", response.status()),
            });
        }

        let json_val: serde_json::Value = response
            .json()
            .await
            .map_err(|e| CoreError::Network(format!("Failed to parse JSON search response: {}", e)))?;

        Self::parse_search_results(&json_val)
    }

    fn parse_search_results(json: &serde_json::Value) -> Result<Vec<Track>> {
        let mut tracks = Vec::new();

        // Traverse contents -> tabbedSearchResultsRenderer -> tabs -> tabRenderer -> content -> sectionListRenderer -> contents
        let contents = json
            .pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
            .and_then(|v| v.as_array());

        if let Some(sections) = contents {
            for section in sections {
                // Case 1: musicCardShelfRenderer (Top result card)
                if let Some(card_shelf) = section.get("musicCardShelfRenderer") {
                    // Check if card has nested list items
                    if let Some(items) = card_shelf.get("contents").and_then(|c| c.as_array()) {
                        for item in items {
                            if let Some(music_item) = item.get("musicResponsiveListItemRenderer") {
                                if let Some(track) = Self::parse_list_item(music_item) {
                                    if Self::is_single_track(&track) {
                                        tracks.push(track);
                                    }
                                }
                            }
                        }
                    } else if let Some(track) = Self::parse_card_shelf(card_shelf) {
                        if Self::is_single_track(&track) {
                            tracks.push(track);
                        }
                    }
                }

                // Case 2: Direct musicShelfRenderer
                if let Some(shelf) = section.get("musicShelfRenderer") {
                    Self::extract_from_shelf(shelf, &mut tracks);
                }

                // Case 3: itemSectionRenderer (wraps musicShelfRenderer or other items)
                if let Some(item_section) = section.get("itemSectionRenderer") {
                    if let Some(nested_contents) = item_section.get("contents").and_then(|c| c.as_array()) {
                        for nested in nested_contents {
                            if let Some(shelf) = nested.get("musicShelfRenderer") {
                                Self::extract_from_shelf(shelf, &mut tracks);
                            } else if let Some(music_item) = nested.get("musicResponsiveListItemRenderer") {
                                if let Some(track) = Self::parse_list_item(music_item) {
                                    if Self::is_single_track(&track) {
                                        tracks.push(track);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        debug!("Parsed {} tracks from search results", tracks.len());
        Ok(tracks)
    }

    fn extract_from_shelf(shelf: &serde_json::Value, tracks: &mut Vec<Track>) {
        if let Some(items) = shelf.get("contents").and_then(|c| c.as_array()) {
            for item in items {
                if let Some(music_item) = item.get("musicResponsiveListItemRenderer") {
                    if let Some(track) = Self::parse_list_item(music_item) {
                        if Self::is_single_track(&track) {
                            tracks.push(track);
                        }
                    }
                }
            }
        }
    }

    /// Filter out compilations, full albums, playlists, and multi-song videos
    pub fn is_single_track(track: &Track) -> bool {
        // Exclude tracks longer than 5 minutes (300,000 ms)
        if track.duration_ms > 300_000 {
            return false;
        }

        let title_lower = track.title.to_lowercase();
        let artist_lower = track.artist_name.to_lowercase();

        // Singles do not start with generic "Lagu ..."
        if title_lower.starts_with("lagu ") {
            return false;
        }

        const EXCLUDED_PATTERNS: &[&str] = &[
            "kumpulan",
            "lagu terbaru",
            "terbaru 202",
            "lagu santai",
            "santai viral",
            "viral tiktok",
            "viral",
            "top hits",
            "tophits",
            "top hit",
            "full album",
            "kompilasi",
            "compilation",
            "greatest hits",
            "best hits",
            "nonstop",
            "best songs",
            "lagu terbaik",
            "album lengkap",
            "playlist lagu",
            "sepanjang masa",
            "tembang kenangan",
            "lagu lawas",
            "pilihan terbaik",
            "enak didengar",
            "teman kerja",
            "saat kerja",
            "pengantar tidur",
            "lagu pop",
            "lagu indonesia",
            "lagu galau",
            "lagu barat",
            "lagu tiktok",
            "lagu timur",
            "dj remix",
            "remix viral",
            "slowed",
            "reverb",
            "1 hour",
            "hours",
            "1 jam",
            "2 jam",
            "3 jam",
        ];

        for pattern in EXCLUDED_PATTERNS {
            if title_lower.contains(pattern) || artist_lower.contains(pattern) {
                return false;
            }
        }

        true
    }

    fn parse_card_shelf(card: &serde_json::Value) -> Option<Track> {
        // Reject non-single card shelves (Playlists, Albums, Artists)
        if let Some(runs) = card.pointer("/subtitle/runs").and_then(|r| r.as_array()) {
            for run in runs {
                let text = run.get("text").and_then(|t| t.as_str()).unwrap_or("");
                let text_lower = text.to_lowercase();
                if text_lower == "playlist"
                    || text_lower == "daftar putar"
                    || text_lower == "album"
                    || text_lower == "ep"
                    || text_lower == "singel"
                    || text_lower == "artis"
                    || text_lower == "artist"
                    || text_lower == "episode"
                {
                    return None;
                }
            }
        }

        let title = card
            .pointer("/title/runs/0/text")
            .and_then(|t| t.as_str())?
            .to_string();

        let video_id = card
            .pointer("/onTap/watchEndpoint/videoId")
            .or_else(|| card.pointer("/buttons/0/buttonRenderer/command/watchEndpoint/videoId"))
            .and_then(|v| v.as_str())?
            .to_string();

        let mut artist_name = "Unknown Artist".to_string();
        let mut duration_ms = 0;
        if let Some(runs) = card.pointer("/subtitle/runs").and_then(|r| r.as_array()) {
            for run in runs {
                let text = run.get("text").and_then(|t| t.as_str()).unwrap_or("");
                let text_lower = text.to_lowercase();
                if text == " • " || text.is_empty() || text == "Song" || text == "Lagu" || text == "Video" || text_lower.contains("views") || text_lower.contains("pemutaran") {
                    continue;
                }
                if Self::is_time_str(text) {
                    let d = Self::parse_duration_str(text);
                    if d > 0 {
                        duration_ms = d;
                    }
                } else if artist_name == "Unknown Artist" {
                    artist_name = text.to_string();
                }
            }
        }

        let thumbnail_url = card
            .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
            .and_then(|t| t.as_array())
            .and_then(|arr| arr.last())
            .and_then(|thumb| thumb.get("url"))
            .and_then(|u| u.as_str())
            .map(|s| s.to_string());

        Some(Track {
            video_id,
            title,
            artist_name,
            artist_id: None,
            album_name: None,
            album_id: None,
            duration_ms,
            thumbnail_url,
            loudness_db: None,
            is_liked: false,
        })
    }

    fn parse_list_item(item: &serde_json::Value) -> Option<Track> {
        // 1. Check subtitle entity type
        let first_sub = item
            .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text/runs/0/text")
            .and_then(|t| t.as_str())
            .unwrap_or("");
        let first_sub_lower = first_sub.to_lowercase();
        if first_sub_lower == "playlist"
            || first_sub_lower == "daftar putar"
            || first_sub_lower == "album"
            || first_sub_lower == "ep"
            || first_sub_lower == "artis"
            || first_sub_lower == "artist"
            || first_sub_lower == "episode"
            || first_sub_lower == "tangga lagu"
            || first_sub_lower == "chart"
            || first_sub_lower == "profil"
            || first_sub_lower == "channel"
            || first_sub_lower == "saluran"
        {
            return None;
        }

        // 2. Reject user-generated video compilations (UGC)
        let video_type = item
            .pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType")
            .or_else(|| item.pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/navigationEndpoint/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if video_type == "MUSIC_VIDEO_TYPE_UGC" {
            return None;
        }
        if first_sub_lower == "video" && video_type != "MUSIC_VIDEO_TYPE_ATV" && video_type != "MUSIC_VIDEO_TYPE_OMV" {
            return None;
        }
        // videoId can be in playlistItemData, or runs navigationEndpoint, or overlay watchEndpoint
        let video_id = item
            .pointer("/playlistItemData/videoId")
            .or_else(|| {
                item.pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/navigationEndpoint/watchEndpoint/videoId")
            })
            .or_else(|| {
                item.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId")
            })
            .and_then(|v| v.as_str())?
            .to_string();

        let title = item
            .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/text")
            .and_then(|t| t.as_str())?
            .to_string();

        let mut artist_name = "Unknown Artist".to_string();
        let mut artist_id = None;
        let mut album_name = None;
        let mut album_id = None;
        let mut duration_ms = 0;

        if let Some(runs) = item
            .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text/runs")
            .and_then(|r| r.as_array())
        {
            for (idx, run) in runs.iter().enumerate() {
                let text = run.get("text").and_then(|t| t.as_str()).unwrap_or("");
                let text_lower = text.to_lowercase();
                if text == " • "
                    || text.is_empty()
                    || text == "Song"
                    || text == "Lagu"
                    || text == "Video"
                    || text == "Video musik"
                    || text == "Episode"
                    || text_lower.contains("plays")
                    || text_lower.contains("views")
                    || text_lower.contains("pemutaran")
                    || text_lower.contains("ditonton")
                {
                    continue;
                }

                let nav_endpoint = run.get("navigationEndpoint");
                let browse_id = nav_endpoint
                    .and_then(|n| n.pointer("/browseEndpoint/browseId"))
                    .and_then(|b| b.as_str());

                let page_type = nav_endpoint
                    .and_then(|n| n.pointer("/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType"))
                    .and_then(|p| p.as_str());

                if let Some(page_type) = page_type {
                    if page_type == "MUSIC_PAGE_TYPE_ARTIST" {
                        if artist_name == "Unknown Artist" {
                            artist_name = text.to_string();
                            artist_id = browse_id.map(|s| s.to_string());
                        } else if !artist_name.contains(text) {
                            artist_name = format!("{}, {}", artist_name, text);
                        }
                    } else if page_type == "MUSIC_PAGE_TYPE_ALBUM" {
                        album_name = Some(text.to_string());
                        album_id = browse_id.map(|s| s.to_string());
                    }
                } else if Self::is_time_str(text) {
                    if duration_ms == 0 {
                        duration_ms = Self::parse_duration_str(text);
                    }
                } else if artist_name == "Unknown Artist" && text != " & " && text != ", " {
                    artist_name = text.to_string();
                } else if !artist_name.is_empty() && artist_name != "Unknown Artist" && !artist_name.contains(text) && text != " & " && text != ", " && idx < 3 {
                    artist_name = format!("{}, {}", artist_name, text);
                }
            }
        }

        // If duration is in fixedColumns (standard YouTube Music desktop web layout)
        if duration_ms == 0 {
            if let Some(fixed_cols) = item.get("fixedColumns").and_then(|f| f.as_array()) {
                for col in fixed_cols {
                    if let Some(runs) = col
                        .pointer("/musicResponsiveListItemFixedColumnRenderer/text/runs")
                        .and_then(|r| r.as_array())
                    {
                        for run in runs {
                            let text = run.get("text").and_then(|t| t.as_str()).unwrap_or("");
                            if Self::is_time_str(text) {
                                let d = Self::parse_duration_str(text);
                                if d > 0 {
                                    duration_ms = d;
                                    break;
                                }
                            }
                        }
                    }
                    if duration_ms > 0 {
                        break;
                    }
                }
            }
        }

        // If duration is in flexColumn 2, 3, etc.
        if duration_ms == 0 {
            if let Some(flex_cols) = item.get("flexColumns").and_then(|f| f.as_array()) {
                for col in flex_cols.iter().skip(1) {
                    if let Some(runs) = col
                        .pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs")
                        .and_then(|r| r.as_array())
                    {
                        for run in runs {
                            let text = run.get("text").and_then(|t| t.as_str()).unwrap_or("");
                            if Self::is_time_str(text) {
                                let d = Self::parse_duration_str(text);
                                if d > 0 {
                                    duration_ms = d;
                                    break;
                                }
                            }
                        }
                    }
                    if duration_ms > 0 {
                        break;
                    }
                }
            }
        }

        let thumbnail_url = item
            .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
            .and_then(|t| t.as_array())
            .and_then(|arr| arr.last())
            .and_then(|thumb| thumb.get("url"))
            .and_then(|u| u.as_str())
            .map(|s| s.to_string());

        Some(Track {
            video_id,
            title,
            artist_name,
            artist_id,
            album_name,
            album_id,
            duration_ms,
            thumbnail_url,
            loudness_db: None,
            is_liked: false,
        })
    }

    pub fn is_time_str(s: &str) -> bool {
        let s = s.trim();
        if s.is_empty() {
            return false;
        }
        let (sep, count) = if s.contains(':') {
            (':', s.matches(':').count())
        } else if s.contains('.') {
            ('.', s.matches('.').count())
        } else {
            return false;
        };
        if count != 1 && count != 2 {
            return false;
        }
        let parts: Vec<&str> = s.split(sep).collect();
        parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    }

    pub fn parse_duration_str(s: &str) -> u64 {
        let s = s.trim();
        let parts: Vec<&str> = if s.contains(':') {
            s.split(':').collect()
        } else if s.contains('.') {
            s.split('.').collect()
        } else {
            return 0;
        };
        match parts.len() {
            2 => {
                let mins: u64 = parts[0].parse().unwrap_or(0);
                let secs: u64 = parts[1].parse().unwrap_or(0);
                if secs >= 60 {
                    return 0;
                }
                (mins * 60 + secs) * 1000
            }
            3 => {
                let hours: u64 = parts[0].parse().unwrap_or(0);
                let mins: u64 = parts[1].parse().unwrap_or(0);
                let secs: u64 = parts[2].parse().unwrap_or(0);
                if mins >= 60 || secs >= 60 {
                    return 0;
                }
                (hours * 3600 + mins * 60 + secs) * 1000
            }
            _ => 0,
        }
    }

    /// Fetch recommended radio / auto-queue tracks for a song
    pub async fn get_radio_tracks(&self, video_id: &str) -> Result<Vec<Track>> {
        let url = format!("{}/next", INNERTUBE_API_BASE);
        let playlist_id = format!("RDAMVM{}", video_id);
        let body = json!({
            "context": self.web_remix_context(),
            "videoId": video_id,
            "playlistId": playlist_id,
            "isAudioOnly": true
        });

        debug!("Fetching radio queue tracks for: {}", video_id);
        let response = self
            .http
            .post(&url)
            .header(
                reqwest::header::USER_AGENT,
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
            )
            .json(&body)
            .send()
            .await
            .map_err(|e| CoreError::Network(format!("Radio queue request failed: {}", e)))?;

        if !response.status().is_success() {
            return Err(CoreError::Api {
                status: response.status().as_u16(),
                message: format!("Radio queue API error: {}", response.status()),
            });
        }

        let json_val: serde_json::Value = response
            .json()
            .await
            .map_err(|e| CoreError::Network(format!("Failed to parse radio queue response: {}", e)))?;

        let mut tracks = Vec::new();
        Self::collect_radio_tracks(&json_val, &mut tracks);

        // Deduplicate and filter: single tracks (< 5 min), exclude seed video itself
        let mut seen = std::collections::HashSet::new();
        seen.insert(video_id.to_string());

        let filtered: Vec<Track> = tracks
            .into_iter()
            .filter(|t| seen.insert(t.video_id.clone()) && Self::is_single_track(t))
            .collect();

        Ok(filtered)
    }

    fn collect_radio_tracks(val: &serde_json::Value, out: &mut Vec<Track>) {
        if let Some(obj) = val.as_object() {
            if let Some(r) = obj.get("playlistPanelVideoRenderer") {
                if let Some(t) = Self::parse_playlist_panel_video(r) {
                    out.push(t);
                }
            }
            for (_, child) in obj {
                Self::collect_radio_tracks(child, out);
            }
        } else if let Some(arr) = val.as_array() {
            for item in arr {
                Self::collect_radio_tracks(item, out);
            }
        }
    }

    fn parse_playlist_panel_video(item: &serde_json::Value) -> Option<Track> {
        let video_id = item.get("videoId").and_then(|v| v.as_str())?.to_string();
        let title = item
            .pointer("/title/runs/0/text")
            .and_then(|t| t.as_str())?
            .to_string();

        let artist_name = item
            .pointer("/shortBylineText/runs/0/text")
            .or_else(|| item.pointer("/longBylineText/runs/0/text"))
            .and_then(|t| t.as_str())
            .unwrap_or("Unknown Artist")
            .to_string();

        let duration_ms = item
            .pointer("/lengthText/runs/0/text")
            .and_then(|t| t.as_str())
            .map(Self::parse_duration_str)
            .unwrap_or(0);

        let thumbnail_url = item
            .pointer("/thumbnail/thumbnails")
            .and_then(|t| t.as_array())
            .and_then(|arr| arr.last())
            .and_then(|thumb| thumb.get("url"))
            .and_then(|u| u.as_str())
            .map(|s| s.to_string());

        Some(Track {
            video_id,
            title,
            artist_name,
            artist_id: None,
            album_name: None,
            album_id: None,
            duration_ms,
            thumbnail_url,
            loudness_db: None,
            is_liked: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_duration_str() {
        assert_eq!(InnerTubeClient::parse_duration_str("03:45"), 225000);
        assert_eq!(InnerTubeClient::parse_duration_str("3.47"), 227000);
        assert_eq!(InnerTubeClient::parse_duration_str("04:22"), 262000);
        assert_eq!(InnerTubeClient::parse_duration_str("4.40"), 280000);
        assert_eq!(InnerTubeClient::parse_duration_str("01:02:03"), 3723000);
        assert_eq!(InnerTubeClient::parse_duration_str(""), 0);
        assert_eq!(InnerTubeClient::parse_duration_str("48 jt"), 0);
    }

    #[test]
    fn test_parse_item_with_fixed_columns_duration() {
        let mock_item = serde_json::json!({
            "playlistItemData": { "videoId": "test1234567" },
            "flexColumns": [
                {
                    "musicResponsiveListItemFlexColumnRenderer": {
                        "text": { "runs": [{ "text": "Test Song" }] }
                    }
                },
                {
                    "musicResponsiveListItemFlexColumnRenderer": {
                        "text": { "runs": [{ "text": "Test Artist" }] }
                    }
                }
            ],
            "fixedColumns": [
                {
                    "musicResponsiveListItemFixedColumnRenderer": {
                        "text": { "runs": [{ "text": "03:45" }] }
                    }
                }
            ]
        });

        let track = InnerTubeClient::parse_list_item(&mock_item).unwrap();
        assert_eq!(track.video_id, "test1234567");
        assert_eq!(track.title, "Test Song");
        assert_eq!(track.artist_name, "Test Artist");
        assert_eq!(track.duration_ms, 225000);
    }

    #[tokio::test]
    async fn test_live_search() {
        let client = InnerTubeClient::new();
        let radio_tracks = client.get_radio_tracks("IIkRLsknCJQ").await.unwrap();
        assert!(!radio_tracks.is_empty(), "Should return radio queue tracks");
        for t in &radio_tracks {
            assert!(t.duration_ms > 0, "Radio track should have parsed duration");
            assert!(InnerTubeClient::is_single_track(t), "Radio track should be a single track");
        }
    }

    #[test]
    fn test_is_single_track_filter() {
        let single = Track {
            video_id: "s1".to_string(),
            title: "Hati-Hati di Jalan".to_string(),
            artist_name: "Tulus".to_string(),
            artist_id: None,
            album_name: None,
            album_id: None,
            duration_ms: 242_000, // 4m 02s (< 5m)
            thumbnail_url: None,
            loudness_db: None,
            is_liked: false,
        };
        assert!(InnerTubeClient::is_single_track(&single));

        // Over 5 minutes (305,000 ms = 5m 05s) should be rejected
        let over_5_mins = Track {
            video_id: "s2".to_string(),
            title: "Long Song".to_string(),
            artist_name: "Artist".to_string(),
            artist_id: None,
            album_name: None,
            album_id: None,
            duration_ms: 305_000,
            thumbnail_url: None,
            loudness_db: None,
            is_liked: false,
        };
        assert!(!InnerTubeClient::is_single_track(&over_5_mins));

        let lagu_terbaru = Track {
            video_id: "c1".to_string(),
            title: "Lagu Terbaru 2026 Enak Didengar".to_string(),
            artist_name: "Various Artists".to_string(),
            artist_id: None,
            album_name: None,
            album_id: None,
            duration_ms: 200_000,
            thumbnail_url: None,
            loudness_db: None,
            is_liked: false,
        };
        assert!(!InnerTubeClient::is_single_track(&lagu_terbaru));

        let lagu_santai_viral = Track {
            video_id: "c2".to_string(),
            title: "Lagu Santai Viral TikTok Pilihan".to_string(),
            artist_name: "Channel Musik".to_string(),
            artist_id: None,
            album_name: None,
            album_id: None,
            duration_ms: 210_000,
            thumbnail_url: None,
            loudness_db: None,
            is_liked: false,
        };
        assert!(!InnerTubeClient::is_single_track(&lagu_santai_viral));
    }
}
