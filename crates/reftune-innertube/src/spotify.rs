//! Membaca playlist Spotify publik dan mencocokkan lagunya dengan YouTube Music.
use reftune_core::{CoreError, Result, Track};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Halaman sematan Spotify tidak memberi lebih dari ini.
pub const MAX_TRACKS: usize = 100;
const MAX_OPTIONS: usize = 5;
const SAME_LENGTH_MS: u64 = 5_000;
/// Kata yang menandai rekaman berbeda dari lagu yang sama.
const VERSIONS: [&str; 16] = [
    "live", "remix", "mix", "cover", "karaoke", "instrumental", "acoustic", "akustik", "piano", "orchestral", "demo", "edit", "sped", "slowed", "reverb", "version",
];

#[derive(Debug, Clone)]
pub struct SpotifyTrack {
    pub id: String,
    pub title: String,
    /// Dipisahkan koma
    pub artists: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone)]
pub struct SpotifyPlaylist {
    pub name: String,
    pub tracks: Vec<SpotifyTrack>,
}

/// Calon lagu, dari yang paling mirip. `sure` berarti tidak perlu ditinjau.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SongMatch {
    pub options: Vec<Track>,
    pub pick: Option<usize>,
    pub sure: bool,
}

/// Tanpa login, jadi hanya playlist publik. `id` sudah diperiksa pemanggil.
pub async fn playlist(id: &str) -> Result<SpotifyPlaylist> {
    // Bukan klien YouTube: header bawaannya menyebut music.youtube.com.
    let response = reqwest::Client::new()
        .get(format!("https://open.spotify.com/embed/playlist/{id}"))
        .header(reqwest::header::USER_AGENT, "Mozilla/5.0")
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| CoreError::Network(format!("Spotify request failed: {e}")))?;
    let status = response.status();
    if !status.is_success() {
        return Err(CoreError::Api { status: status.as_u16(), message: "Spotify error".into() });
    }
    let page = response.text().await.map_err(|e| CoreError::Network(format!("Spotify request failed: {e}")))?;
    parse(&page)
}

fn parse(page: &str) -> Result<SpotifyPlaylist> {
    let data = page
        .split_once("id=\"__NEXT_DATA__\"")
        .and_then(|(_, rest)| rest.split_once('>'))
        .and_then(|(_, rest)| rest.split_once("</script>"))
        .and_then(|(json, _)| serde_json::from_str::<Value>(json).ok())
        .ok_or_else(|| CoreError::Extraction("Spotify page has changed".into()))?;
    let entity = &data["props"]["pageProps"]["state"]["data"]["entity"];
    let text = |value: &Value| value.as_str().unwrap_or_default().replace('\u{a0}', " ");
    let items = entity["trackList"].as_array().into_iter().flatten().filter(|item| item["entityType"] == "track");
    let tracks: Vec<_> = items
        .map(|item| SpotifyTrack {
            id: text(&item["uri"]),
            title: text(&item["title"]),
            artists: text(&item["subtitle"]),
            duration_ms: item["duration"].as_u64().unwrap_or(0),
        })
        .filter(|track| !track.id.is_empty() && !track.title.is_empty())
        .collect();
    if tracks.is_empty() {
        return Err(CoreError::NotFound("Spotify playlist".into()));
    }
    Ok(SpotifyPlaylist { name: text(&entity["name"]), tracks })
}

/// Huruf kecil tanpa tanda baca, diapit spasi agar pencarian kata tidak mengenai potongan kata.
fn words(text: &str) -> String {
    let plain: String = text.to_lowercase().replace(['\'', '\u{2019}'], "").chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    format!(" {} ", plain.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Judul tanpa keterangan seperti "(feat. X)" atau "- Remastered 2011".
fn core_title(title: &str) -> String {
    let end = ["(", "[", " - ", " feat. ", " ft. "].iter().filter_map(|mark| title.find(mark)).filter(|at| *at > 0).min();
    words(&title[..end.unwrap_or(title.len())])
}

impl SpotifyTrack {
    pub fn query(&self) -> String {
        format!("{} {}", self.title, self.artists.split(',').next().unwrap_or_default())
    }

    pub fn rank(&self, candidates: Vec<Track>) -> SongMatch {
        let (title, full) = (core_title(&self.title), words(&self.title));
        let artists: Vec<String> = self.artists.split(',').map(words).filter(|a| !a.trim().is_empty()).collect();
        let mut ranked: Vec<_> = candidates
            .into_iter()
            .map(|track| {
                let (other, by) = (words(&track.title), words(&track.artist_name));
                let same_song = !title.trim().is_empty() && core_title(&track.title) == title && artists.iter().any(|a| by.contains(a));
                let same_length = track.duration_ms.abs_diff(self.duration_ms) <= SAME_LENGTH_MS;
                let same_version = VERSIONS.iter().map(|v| format!(" {v} ")).all(|v| full.contains(&v) == other.contains(&v));
                (same_song as u8 * 4 + same_version as u8 * 2 + same_length as u8, track)
            })
            .collect();
        // Urutan YouTube dipertahankan untuk nilai yang sama.
        ranked.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        ranked.truncate(MAX_OPTIONS);
        let best = ranked.first().map_or(0, |(score, _)| *score);
        SongMatch { pick: (best >= 4).then_some(0), sure: best == 7, options: ranked.into_iter().map(|(_, track)| track).collect() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, artist: &str, seconds: u64) -> Track {
        Track { title: title.into(), artist_name: artist.into(), duration_ms: seconds * 1000, ..Track::placeholder("x") }
    }

    #[test]
    fn only_the_same_recording_is_sure() {
        let wanted = |title: &str, artists: &str| SpotifyTrack { id: "x".into(), title: title.into(), artists: artists.into(), duration_ms: 200_000 };
        let love = wanted("Love Story - Remastered", "Taylor Swift, Other");
        for (candidate, pick, sure) in [
            (song("Love Story", "Taylor Swift", 203), true, true),
            (song("Love Story (feat. X)", "Other & X", 200), true, true),
            (song("Love Story (Taylor’s Version)", "Taylor Swift", 200), true, false),
            (song("Love Story", "Taylor Swift", 230), true, false),
            (song("Love Story", "Indila", 200), false, false),
            (song("Love Story Two", "Taylor Swift", 200), false, false),
        ] {
            let found = love.rank(vec![candidate.clone()]);
            assert_eq!((found.pick.is_some(), found.sure), (pick, sure), "{candidate:?}");
        }
        // Rekaman yang tepat menang walau YouTube menaruhnya di bawah.
        let found = wanted("Hello", "Adele").rank(vec![song("Hello (Live)", "Adele", 200), song("Hello", "Adele", 200)]);
        assert_eq!((found.options[0].title.as_str(), found.sure), ("Hello", true));
        // Judul tanpa huruf tidak boleh dianggap sama dengan judul lain.
        assert!(!wanted("???", "Adele").rank(vec![song("!!!", "Adele", 200)]).sure);
        assert!(love.rank(Vec::new()).pick.is_none());
    }

    #[test]
    fn embed_page_is_read() {
        let page = |tracks: &str| {
            format!(r#"<html><script id="__NEXT_DATA__" type="application/json">{{"props":{{"pageProps":{{"state":{{"data":{{"entity":{{"name":"Mix","trackList":[{tracks}]}}}}}}}}}}}}</script></html>"#)
        };
        let list = parse(&page(
            r#"{"entityType":"track","uri":"spotify:track:1","title":"A","subtitle":"B, C","duration":1000},{"entityType":"episode","title":"Podcast"}"#,
        ))
        .unwrap();
        assert_eq!((list.name.as_str(), list.tracks.len()), ("Mix", 1));
        assert_eq!((list.tracks[0].id.as_str(), list.tracks[0].artists.as_str(), list.tracks[0].duration_ms), ("spotify:track:1", "B, C", 1000));
        assert!(matches!(parse(&page("")), Err(CoreError::NotFound(_))));
        assert!(matches!(parse("<html>"), Err(CoreError::Extraction(_))));
    }

    /// Dijalankan manual: `cargo test -p reftune-innertube spotify -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "memakai internet"]
    async fn live_playlist_is_matched() {
        let list = playlist("37i9dQZF1DXcBWIGoYBM5M").await.unwrap();
        let api = crate::InnerTubeClient::new();
        let mut sure = 0;
        let tracks = &list.tracks[..20];
        for track in tracks {
            let found = track.rank(api.search_songs(&track.query()).await.unwrap());
            sure += found.sure as usize;
            if !found.sure {
                let best = found.options.first().map(|t| format!("{} · {} · {}", t.title, t.artist_name, t.duration_ms));
                println!("{} · {} · {} -> {:?} {best:?}", track.title, track.artists, track.duration_ms, found.pick);
            }
        }
        println!("{}: {sure}/{}", list.name, tracks.len());
        assert!(sure * 2 > tracks.len());
    }
}
