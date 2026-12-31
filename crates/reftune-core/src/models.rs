use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum PlaybackState {
    Idle,
    Buffering,
    Playing,
    Paused,
    Stopped,
    Failed(String),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub video_id: String,
    pub title: String,
    pub artist_name: String,
    pub artist_id: Option<String>,
    pub album_name: Option<String>,
    pub album_id: Option<String>,
    pub duration_ms: u64,
    pub thumbnail_url: Option<String>,
    pub loudness_db: Option<f32>,
    pub is_liked: bool,
}

impl Track {
    /// Lagu yang baru diketahui ID-nya; judul dan artis menyusul.
    pub fn placeholder(video_id: &str) -> Self {
        Self {
            video_id: video_id.to_string(),
            title: video_id.to_string(),
            artist_name: "Unknown Artist".to_string(),
            artist_id: None,
            album_name: None,
            album_id: None,
            duration_ms: 0,
            thumbnail_url: None,
            loudness_db: None,
            is_liked: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artist {
    pub id: String,
    pub name: String,
    pub thumbnail_url: Option<String>,
    pub subscribers: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Album {
    pub id: String,
    pub title: String,
    pub artist_name: String,
    pub artist_id: Option<String>,
    pub year: Option<String>,
    pub thumbnail_url: Option<String>,
    pub tracks: Vec<Track>,
}

/// Playlist YouTube Music. Playlist milik pengguna di perangkat memakai `Playlist`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogPlaylist {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub thumbnail_url: Option<String>,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtistPage {
    pub artist: Artist,
    pub top_songs: Vec<Track>,
    /// Album, single, dan EP
    pub releases: Vec<Album>,
    pub playlists: Vec<CatalogPlaylist>,
    pub related: Vec<Artist>,
}

/// Satu item katalog. `Track` mencakup lagu dan video.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum CatalogItem {
    Track(Track),
    Album(Album),
    Artist(Artist),
    Playlist(CatalogPlaylist),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Shelf {
    pub title: String,
    /// Riwayat dengar milik akun, yang digabung dengan riwayat di perangkat.
    #[serde(default)]
    pub listen_again: bool,
    pub items: Vec<CatalogItem>,
}

/// Chip suasana hati di Home; `params` dikirim kembali untuk memuat isinya.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mood {
    pub title: String,
    pub params: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HomeFeed {
    pub moods: Vec<Mood>,
    pub shelves: Vec<Shelf>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchResults {
    pub top: Option<CatalogItem>,
    pub songs: Vec<Track>,
    pub videos: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<Artist>,
    pub playlists: Vec<CatalogPlaylist>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// URL cover lagu pertama yang punya cover
    pub cover_path: Option<String>,
    /// ID di YouTube Music bila playlist ini tertaut ke akun
    pub remote_playlist_id: Option<String>,
    pub track_count: usize,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AudioCodec {
    Opus,
    Aac,
    Vorbis,
    Mp3,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioFormat {
    pub itag: u32,
    pub mime_type: String,
    pub codec: AudioCodec,
    pub bitrate: u32,
    pub sample_rate: u32,
    pub channels: u16,
    pub content_length: Option<u64>,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamInfo {
    pub video_id: String,
    pub title: String,
    pub duration_ms: u64,
    pub formats: Vec<AudioFormat>,
    pub loudness_db: Option<f32>,
    pub expires_at: Option<u64>,
}

impl StreamInfo {
    /// Select best playable audio format (prioritize AAC for native Symphonia support, then Opus)
    pub fn best_audio_format(&self) -> Option<&AudioFormat> {
        self.formats
            .iter()
            .filter(|f| f.codec == AudioCodec::Aac)
            .max_by_key(|f| f.bitrate)
            .or_else(|| {
                self.formats
                    .iter()
                    .filter(|f| f.codec == AudioCodec::Opus)
                    .max_by_key(|f| f.bitrate)
            })
            .or_else(|| self.formats.iter().max_by_key(|f| f.bitrate))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricLine {
    pub timestamp_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Lyrics {
    pub video_id: String,
    pub lines: Vec<LyricLine>,
    pub is_synced: bool,
    pub provider: String,
}
