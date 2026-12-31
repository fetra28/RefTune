use reftune_core::{CoreError, LyricLine, Lyrics, Result};
use regex::Regex;
use reqwest::Client;
use serde::Deserialize;
use std::sync::LazyLock;
use std::time::Duration;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LyricsSource {
    Lrclib,
    /// Gabungan Deezer, KuGou, dan YouTube Music; jawabannya berformat LRCLIB.
    Lrcmux,
    /// Hanya teks tanpa timestamp
    LyricsOvh,
}

impl LyricsSource {
    pub const ALL: [Self; 3] = [Self::Lrclib, Self::Lrcmux, Self::LyricsOvh];

    /// Juga tersimpan sebagai `Lyrics::provider`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Lrclib => "LRCLIB",
            Self::Lrcmux => "lrcmux",
            Self::LyricsOvh => "Lyrics.ovh",
        }
    }
}

/// Satu permintaan. LRCLIB dicari dua kali: yang persis, lalu yang longgar.
#[derive(Clone, Copy)]
enum Step {
    Exact(LyricsSource),
    Loose,
    Ovh,
}

pub struct LyricsService {
    http: Client,
    lrclib: String,
    lrcmux: String,
    ovh: String,
}

impl LyricsService {
    pub fn new() -> Self {
        Self {
            http: Client::builder()
                .timeout(Duration::from_secs(10))
                .user_agent(concat!("RefTune/", env!("CARGO_PKG_VERSION")))
                .build()
                .expect("Failed to build HTTP client"),
            lrclib: "https://lrclib.net/api".into(),
            lrcmux: "https://api.lrcmux.dev/compat/lrclib/api".into(),
            ovh: "https://api.lyrics.ovh/v1".into(),
        }
    }

    /// Lirik bertimestamp pertama yang ditemukan; tanpa itu, lirik biasa pertama. `only` membatasi ke satu sumber.
    pub async fn get_lyrics(&self, video_id: &str, title: &str, artist: &str, duration_ms: u64, only: Option<LyricsSource>) -> Result<Lyrics> {
        use LyricsSource::*;
        let (mut plain, mut failure) = (None, None);
        for (source, step) in [(Lrclib, Step::Exact(Lrclib)), (Lrcmux, Step::Exact(Lrcmux)), (Lrclib, Step::Loose), (LyricsOvh, Step::Ovh)] {
            if only.is_some_and(|only| only != source) {
                continue;
            }
            debug!("Fetching lyrics for '{}' by '{}' from {}", title, artist, source.name());
            match self.ask(step, title, artist, duration_ms / 1000).await {
                Ok(Some((lines, is_synced))) => {
                    let lyrics = Lyrics { video_id: video_id.into(), lines, is_synced, provider: source.name().into() };
                    if is_synced {
                        return Ok(lyrics);
                    }
                    plain.get_or_insert(lyrics);
                }
                Ok(None) => {}
                // Sumber yang gagal tidak boleh disimpulkan sebagai "lagu ini tidak punya lirik".
                Err(e) => failure = Some(CoreError::Network(format!("{}: {e}", source.name()))),
            }
        }
        plain.ok_or_else(|| failure.unwrap_or_else(|| CoreError::NotFound("No lyrics found".into())))
    }

    async fn ask(&self, step: Step, title: &str, artist: &str, seconds: u64) -> reqwest::Result<Option<(Vec<LyricLine>, bool)>> {
        let song = [("track_name", title), ("artist_name", artist)];
        let request = match step {
            Step::Exact(source) => {
                let base = if source == LyricsSource::Lrcmux { &self.lrcmux } else { &self.lrclib };
                self.http.get(format!("{base}/get")).query(&song).query(&[("duration", seconds)])
            }
            Step::Loose => self.http.get(format!("{}/search", self.lrclib)).query(&song),
            Step::Ovh => {
                let part = |text: &str| url::form_urlencoded::byte_serialize(text.replace('/', "-").as_bytes()).collect::<String>().replace('+', "%20");
                self.http.get(format!("{}/{}/{}", self.ovh, part(artist), part(title)))
            }
        };
        let response = request.send().await?;
        let status = response.status();
        // 404 berarti tidak ada. lyrics.ovh menjawab lagu yang tidak dikenal dengan bermacam status.
        if status.is_client_error() && status != 429 || matches!(step, Step::Ovh) && !status.is_success() {
            return Ok(None);
        }
        let response = response.error_for_status()?;
        Ok(match step {
            Step::Exact(_) => Self::from_lrclib(response.json().await?),
            Step::Loose => {
                let found: Vec<_> = response.json::<Vec<LrclibResponse>>().await?.into_iter().filter_map(Self::from_lrclib).collect();
                let synced = found.iter().position(|(_, synced)| *synced).unwrap_or(0);
                found.into_iter().nth(synced)
            }
            Step::Ovh => response.json::<LyricsOvhResponse>().await?.lyrics.and_then(|text| Self::plain(&text)),
        })
    }

    fn plain(text: &str) -> Option<(Vec<LyricLine>, bool)> {
        let lines: Vec<_> =
            text.lines().map(str::trim).filter(|line| !line.is_empty()).map(|line| LyricLine { timestamp_ms: 0, text: line.into() }).collect();
        (!lines.is_empty()).then_some((lines, false))
    }

    fn from_lrclib(data: LrclibResponse) -> Option<(Vec<LyricLine>, bool)> {
        let synced = data.synced_lyrics.map(|text| Self::parse_lrc(&text)).filter(|lines| lines.iter().any(|line| !line.text.is_empty()));
        synced.map(|lines| (lines, true)).or_else(|| Self::plain(&data.plain_lyrics?))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::tests::serve;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    /// `answer(sumber, lagu)`; alamat sumber menjadi bagian pertama path.
    fn service(answer: impl Fn(&str, &str) -> (u16, String) + Send + 'static) -> (LyricsService, Arc<Mutex<Vec<String>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        let origin = serve(move |request| {
            let path = request.split_whitespace().nth(1).unwrap().to_string();
            let source = path.split(['/', '?']).nth(1).unwrap().to_string();
            log.lock().unwrap().push(source.clone());
            answer(&source, &path)
        });
        let at = |name: &str| format!("{origin}/{name}");
        (LyricsService { lrclib: at("lrclib"), lrcmux: at("lrcmux"), ovh: at("ovh"), ..LyricsService::new() }, asked)
    }

    #[tokio::test]
    async fn synced_lyrics_win_and_one_broken_source_is_skipped() {
        let (lyrics, asked) = service(|source, path| {
            let plain = json!({"plainLyrics": "biasa", "syncedLyrics": null});
            let synced = json!({"plainLyrics": "a", "syncedLyrics": "[00:01.50] a\n[00:03.00] b"});
            match source {
                _ if path.contains("kosong") => (404, "{}".into()),
                "ovh" => (200, json!({"lyrics": "satu\n\ndua"}).to_string()),
                "lrclib" if path.contains("/get") && path.contains("biasa") => (200, plain.to_string()),
                "lrclib" if path.contains("/search") && path.contains("biasa") => (200, json!([plain]).to_string()),
                "lrclib" if path.contains("longgar") && path.contains("/search") => (200, json!([plain, synced]).to_string()),
                "lrcmux" if path.contains("campur") => (200, synced.to_string()),
                "lrclib" if path.contains("campur") => (200, plain.to_string()),
                _ => (503, String::new()),
            }
        });
        let get = |title: &'static str, only| lyrics.get_lyrics("id", title, "x", 1_000, only);
        let found = get("campur", None).await.unwrap();
        assert_eq!((found.provider.as_str(), found.is_synced, found.lines[0].timestamp_ms), ("lrcmux", true, 1_500));
        assert_eq!(std::mem::take(&mut *asked.lock().unwrap()), ["lrclib", "lrcmux"]);
        // lrcmux sedang mati: pencarian berlanjut.
        let found = get("longgar", None).await.unwrap();
        assert_eq!((found.provider.as_str(), found.is_synced), ("LRCLIB", true));
        let found = get("biasa", None).await.unwrap();
        assert_eq!((found.provider.as_str(), found.is_synced), ("LRCLIB", false));
        asked.lock().unwrap().clear();
        assert_eq!(get("biasa", Some(LyricsSource::LyricsOvh)).await.unwrap().lines.len(), 2);
        assert_eq!(*asked.lock().unwrap(), ["ovh"]);
        assert!(matches!(get("kosong", None).await, Err(CoreError::NotFound(_))));
        assert!(matches!(get("biasa", Some(LyricsSource::Lrcmux)).await, Err(CoreError::Network(_))));
    }
}
