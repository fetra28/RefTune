use reftune_core::{CoreError, LyricLine, Lyrics, Result};
use regex::Regex;
use reqwest::Client;
use serde::Deserialize;
use std::sync::LazyLock;
use tracing::debug;

static LRC_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\[(\d{2}):(\d{2})(?:\.(\d{2,3}))?\](.*)$").expect("Valid regex")
});

#[derive(Debug, Deserialize)]
struct LrclibResponse {
    #[serde(rename = "plainLyrics")]
    plain_lyrics: Option<String>,
    #[serde(rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LyricsOvhResponse {
    lyrics: Option<String>,
}

pub struct LyricsService {
    http: Client,
}

impl LyricsService {
    pub fn new() -> Self {
        Self {
            http: Client::new(),
        }
    }

    /// Fetch timed or plain lyrics from LRCLIB
    pub async fn get_lyrics(&self, video_id: &str, track_title: &str, artist_name: &str, duration_ms: u64) -> Result<Lyrics> {
        let duration_secs = duration_ms / 1000;
        let duration_secs = duration_secs.to_string();
        debug!("Fetching lyrics for '{}' by '{}'", track_title, artist_name);

        // Jaringan yang gagal tidak boleh disimpulkan sebagai "lagu ini tidak punya lirik".
        let mut unreachable = None;
        let exact_url = "https://lrclib.net/api/get";
        let exact = self.http
            .get(exact_url)
            .query(&[
                ("track_name", track_title),
                ("artist_name", artist_name),
                ("duration", duration_secs.as_str()),
            ])
            .header(reqwest::header::USER_AGENT, concat!("RefTune/", env!("CARGO_PKG_VERSION")))
            .send()
            .await;

        let exact = exact.map_err(|e| unreachable = Some(e));
        if let Ok(response) = exact {
            if response.status().is_success() {
                if let Ok(data) = response.json::<LrclibResponse>().await {
                    if let Some(result) = Self::from_lrclib(video_id, data) {
                        return Ok(result);
                    }
                }
            }
        }

        // Secondary LRCLIB search handles titles where artist metadata or duration differs.
        let search_url = "https://lrclib.net/api/search";
        let search = self.http
            .get(search_url)
            .query(&[
                ("track_name", track_title),
                ("artist_name", artist_name),
            ])
            .header(reqwest::header::USER_AGENT, concat!("RefTune/", env!("CARGO_PKG_VERSION")))
            .send()
            .await;

        let search = search.map_err(|e| unreachable = Some(e));
        if let Ok(response) = search {
            if response.status().is_success() {
                if let Ok(results) = response.json::<Vec<LrclibResponse>>().await {
                    for data in results {
                        if let Some(result) = Self::from_lrclib(video_id, data) {
                            return Ok(result);
                        }
                    }
                }
            }
        }

        // Plain-text fallback from a second public source.
        let artist = artist_name.replace('/', "-");
        let title = track_title.replace('/', "-");
        let fallback_url = format!(
            "https://api.lyrics.ovh/v1/{}/{}",
            url::form_urlencoded::byte_serialize(artist.as_bytes()).collect::<String>(),
            url::form_urlencoded::byte_serialize(title.as_bytes()).collect::<String>(),
        );
        let fallback = self.http.get(&fallback_url).send().await.map_err(|e| unreachable = Some(e));
        if let Ok(response) = fallback {
            if response.status().is_success() {
                if let Ok(data) = response.json::<LyricsOvhResponse>().await {
                    if let Some(lyrics) = data.lyrics {
                        let lines = lyrics.lines()
                            .map(|line| LyricLine {
                                timestamp_ms: 0,
                                text: line.trim().to_string(),
                            })
                            .filter(|line| !line.text.is_empty())
                            .collect();
                        return Ok(Lyrics {
                            video_id: video_id.to_string(),
                            lines,
                            is_synced: false,
                            provider: "Lyrics.ovh".to_string(),
                        });
                    }
                }
            }
        }

        if let Some(e) = unreachable {
            return Err(CoreError::Network(format!("Lyrics request failed: {e}")));
        }
        Err(CoreError::NotFound(
            "No lyrics found from LRCLIB or Lyrics.ovh".to_string(),
        ))
    }

    fn from_lrclib(video_id: &str, data: LrclibResponse) -> Option<Lyrics> {
        if let Some(synced) = data.synced_lyrics {
            let lines = Self::parse_lrc(&synced);
            if !lines.is_empty() {
                return Some(Lyrics {
                    video_id: video_id.to_string(),
                    lines,
                    is_synced: true,
                    provider: "LRCLIB".to_string(),
                });
            }
        }

        data.plain_lyrics.map(|plain| {
            let lines = plain
                .lines()
                .map(|line| LyricLine {
                    timestamp_ms: 0,
                    text: line.trim().to_string(),
                })
                .filter(|line| !line.text.is_empty())
                .collect();
            Lyrics {
                video_id: video_id.to_string(),
                lines,
                is_synced: false,
                provider: "LRCLIB".to_string(),
            }
        }).filter(|lyrics| !lyrics.lines.is_empty())
    }

    pub fn parse_lrc(lrc_content: &str) -> Vec<LyricLine> {
        let mut lines = Vec::new();

        for raw_line in lrc_content.lines() {
            let line = raw_line.trim();
            if let Some(caps) = LRC_REGEX.captures(line) {
                let mins: u64 = caps[1].parse().unwrap_or(0);
                let secs: u64 = caps[2].parse().unwrap_or(0);
                let millis: u64 = if let Some(m) = caps.get(3) {
                    let s = m.as_str();
                    if s.len() == 2 {
                        s.parse::<u64>().unwrap_or(0) * 10
                    } else {
                        s.parse::<u64>().unwrap_or(0)
                    }
                } else {
                    0
                };

                let timestamp_ms = (mins * 60 + secs) * 1000 + millis;
                let text = caps[4].trim().to_string();

                lines.push(LyricLine { timestamp_ms, text });
            }
        }

        lines.sort_by_key(|l| l.timestamp_ms);
        lines
    }
}

impl Default for LyricsService {
    fn default() -> Self {
        Self::new()
    }
}
