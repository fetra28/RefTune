//! Keadaan aplikasi yang dipakai semua tampilan, dan semua tindakan pengguna.
use crate::account::{Account, PlaylistChange};
use crate::i18n::{self, T};
use crate::route::{saved_item, track_link, Route};
use crate::theme::{self, Preset};
use crate::update::Update;
use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global};
use reftune_core::{CatalogItem, PlaybackState, Playlist, RepeatMode, Track};
use reftune_innertube::{InnerTubeClient, LyricsService};
use reftune_os::{Discord, MediaControlEvent, MediaControlsIntegration, NowPlaying, SeekDirection};
use reftune_player::{Engine, EngineCommand, EngineEvent, EngineStatus};
use reftune_storage::{
    CacheManager, CacheRepository, Database, HistoryRepository, PlaylistRepository, SavedItem, SavedRepository, TrackRepository,
};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

pub const SEEK_STEP_MS: i64 = 5_000;
pub const DEFAULT_CACHE_GB: u64 = 2;
/// Application ID dari Discord Developer Portal; bukan rahasia.
const DISCORD_APP_ID: &str = "1587432386864615436";

/// Dapat dikirim ke tugas latar belakang.
#[derive(Clone)]
pub struct Services {
    pub api: InnerTubeClient,
    pub db: Database,
    pub cache: Arc<CacheManager>,
    pub lyrics: Arc<LyricsService>,
    pub dir: PathBuf,
    /// Dipegang oleh satu pekerjaan yang menyentuh akun.
    pub gate: Arc<tokio::sync::Mutex<()>>,
}

pub enum AppEvent {
    Navigate(Route),
    Toast { text: String, error: bool },
    /// Meminta nama playlist baru, lalu mengisinya.
    NewPlaylist(Vec<Track>),
    /// Mengimpor playlist Spotify; tanpa ID, tautannya ditanyakan.
    ImportSpotify(Option<String>),
    RenamePlaylist(String, String),
    DeletePlaylist(String, String),
    Restore,
    /// Membuka atau menutup antrean, halaman lirik, dan layar putar.
    Queue,
    Lyrics,
    Theater,
}

/// Berubah beberapa kali per detik, jadi terpisah dari `Store`.
#[derive(Default, Clone, Copy, PartialEq)]
pub struct Clock {
    pub position_ms: u64,
    pub duration_ms: u64,
    pub buffered_ms: u64,
}

pub struct Prefs {
    pub preset: Preset,
    pub dark: bool,
    /// "id", "en", atau "" untuk mengikuti sistem
    pub language: String,
    pub volume: f32,
    pub muted: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub autoplay: bool,
    pub normalize: bool,
    pub equalizer: [f32; 10],
    pub equalizer_on: bool,
    pub presets: BTreeMap<String, [f32; 10]>,
    pub close_to_tray: bool,
    pub discord: bool,
    pub auto_update: bool,
    pub reduce_motion: bool,
    pub sidebar_collapsed: bool,
    pub cache_gb: u64,
    pub searches: Vec<String>,
    /// (jenis, id), lihat `Route::of_saved`
    pub pinned: Vec<(String, String)>,
}

impl Prefs {
    pub fn load(db: &Database) -> Self {
        let read = |key: &str| db.get_setting(key).ok().flatten();
        let json = |key: &str| read(key).unwrap_or_default();
        let on = |key: &str, default: bool| read(key).map_or(default, |v| v == "1");
        let (preset, dark) = theme::saved(db);
        Self {
            preset,
            dark,
            language: read("language").filter(|l| l == "id" || l == "en").unwrap_or_default(),
            volume: read("volume").and_then(|v| v.parse().ok()).filter(|v: &f32| (0.0..=100.0).contains(v)).unwrap_or(80.0),
            muted: on("muted", false),
            shuffle: on("shuffle", false),
            repeat: match read("repeat").as_deref() {
                Some("all") => RepeatMode::All,
                Some("one") => RepeatMode::One,
                _ => RepeatMode::Off,
            },
            autoplay: on("autoplay", true),
            normalize: on("normalize", true),
            equalizer: serde_json::from_str(&json("equalizer")).unwrap_or_default(),
            equalizer_on: on("equalizer_on", true),
            presets: serde_json::from_str(&json("equalizer_presets")).unwrap_or_default(),
            close_to_tray: on("close_to_tray", false),
            discord: on("discord", false),
            auto_update: on("auto_update", true),
            reduce_motion: on("reduce_motion", false),
            sidebar_collapsed: on("sidebar_collapsed", false),
            cache_gb: read("cache_limit_gb").and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_CACHE_GB),
            searches: serde_json::from_str(&json("recent_searches")).unwrap_or_default(),
            pinned: serde_json::from_str(&json("pinned")).unwrap_or_default(),
        }
    }
}

pub struct Store {
    pub services: Services,
    engine: Option<Engine>,
    pub clock: Entity<Clock>,
    pub track: Option<Track>,
    pub state: PlaybackState,
    pub upcoming: Arc<Vec<Track>>,
    pub liked: HashSet<String>,
    pub offline: HashSet<String>,
    downloads: VecDeque<Track>,
    downloading: Option<Track>,
    pub playlists: Vec<Playlist>,
    pub saved: Vec<SavedItem>,
    pub account: Account,
    pub update: Update,
    /// Naik setiap kali isi koleksi berubah, supaya halaman lokal memuat ulang.
    pub revision: u64,
    pub prefs: Prefs,
    media: Option<MediaControlsIntegration>,
    media_position_ms: u64,
    discord: Option<Discord>,
}

impl EventEmitter<AppEvent> for Store {}

struct GlobalStore(Entity<Store>);
impl Global for GlobalStore {}

pub fn store(cx: &App) -> Entity<Store> {
    cx.global::<GlobalStore>().0.clone()
}

/// Menjalankan satu tindakan dari tombol mana pun.
pub fn act(cx: &mut App, action: impl FnOnce(&mut Store, &mut Context<Store>)) {
    store(cx).update(cx, action);
}

pub fn navigate(route: Route, cx: &mut App) {
    act(cx, |_, cx| cx.emit(AppEvent::Navigate(route)));
}

pub fn init(services: Services, engine: Engine, prefs: Prefs, cx: &mut App) -> Entity<Store> {
    let clock = cx.new(|_| Clock::default());
    let store = cx.new(|cx| {
        let mut status = engine.watch_status();
        cx.spawn(async move |this, cx| {
            while status.changed().await.is_ok() {
                let next = status.borrow_and_update().clone();
                if this.update(cx, |store: &mut Store, cx| store.apply_status(next, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut events = engine.subscribe();
        cx.spawn(async move |this, cx| {
            use tokio::sync::broadcast::error::RecvError;
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                };
                if this.update(cx, |store: &mut Store, cx| store.apply_event(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut store = Store {
            account: Account::restore(&services),
            update: Update::new(&services.dir),
            services,
            engine: Some(engine),
            clock,
            track: None,
            state: PlaybackState::Idle,
            upcoming: Arc::default(),
            liked: HashSet::new(),
            offline: HashSet::new(),
            downloads: VecDeque::new(),
            downloading: None,
            playlists: Vec::new(),
            saved: Vec::new(),
            revision: 0,
            prefs,
            media: None,
            media_position_ms: 0,
            discord: None,
        };
        store.connect_discord();
        store.send(EngineCommand::SetVolume(store.prefs.volume as f64));
        store.send(EngineCommand::SetMuted(store.prefs.muted));
        store.send(EngineCommand::SetShuffle(store.prefs.shuffle));
        store.send(EngineCommand::SetRepeat(store.prefs.repeat));
        store.send(EngineCommand::SetAutoplay(store.prefs.autoplay));
        store.send(EngineCommand::SetNormalize(store.prefs.normalize));
        store.send_equalizer();
        store.services.cache.set_max_size(store.prefs.cache_gb << 30);
        store.library_changed(cx);
        store.sync_if_old(cx);
        Store::watch_updates(cx);
        store
    });
    cx.set_global(GlobalStore(store.clone()));
    store
}

impl Store {
    fn send(&self, command: EngineCommand) {
        if let Some(engine) = &self.engine {
            engine.send(command);
        }
    }

    /// Untuk menghentikan musik dan mencatat waktu dengar saat keluar.
    pub fn take_engine(&mut self) -> Option<Engine> {
        self.media = None;
        self.discord = None;
        self.engine.take()
    }

    fn set(&self, key: &str, value: &str) {
        if let Err(e) = self.services.db.set_setting(key, value) {
            tracing::error!("Pengaturan {key} gagal disimpan: {e}");
        }
    }

    pub(crate) fn set_on(&self, key: &str, value: bool) {
        self.set(key, if value { "1" } else { "0" });
    }

    pub fn set_json(&self, key: &str, value: &impl serde::Serialize) {
        if let Ok(json) = serde_json::to_string(value) {
            self.set(key, &json);
        }
    }

    pub fn toast(&self, text: impl Into<String>, cx: &mut Context<Self>) {
        cx.emit(AppEvent::Toast { text: text.into(), error: false });
    }

    pub(crate) fn fail(&self, text: impl Into<String>, cx: &mut Context<Self>) {
        cx.emit(AppEvent::Toast { text: text.into(), error: true });
    }

    /// Melaporkan kegagalan penyimpanan; mengembalikan nilai bila berhasil.
    pub(crate) fn check<R>(&self, result: reftune_core::Result<R>, cx: &mut Context<Self>) -> Option<R> {
        result.map_err(|e| self.fail(e.to_string(), cx)).ok()
    }

    pub(crate) fn library_changed(&mut self, cx: &mut Context<Self>) {
        let db = &self.services.db;
        self.liked = TrackRepository::new(db).get_liked_tracks().unwrap_or_default().into_iter().map(|t| t.video_id).collect();
        self.offline = CacheRepository::new(db).get_pinned_ids().unwrap_or_default().into_iter().collect();
        self.playlists = PlaylistRepository::new(db).get_all().unwrap_or_default().into_iter().filter(|p| p.id != "favorites").collect();
        self.saved = SavedRepository::new(db).all().unwrap_or_default();
        self.revision += 1;
        cx.notify();
    }

    fn apply_status(&mut self, status: EngineStatus, cx: &mut Context<Self>) {
        let id = |track: &Option<Track>| track.as_ref().map(|t| (t.video_id.clone(), t.title.clone(), t.duration_ms));
        let new_track = id(&status.track) != id(&self.track);
        let new_state = status.state != self.state;
        let same_queue = status.upcoming.len() == self.upcoming.len()
            && status.upcoming.iter().zip(self.upcoming.iter()).all(|(a, b)| a.video_id == b.video_id);
        let clock = Clock { position_ms: status.position_ms, duration_ms: status.duration_ms, buffered_ms: status.buffered_ms };
        self.clock.update(cx, |current, cx| {
            // Beberapa pembaruan per detik cukup untuk seek bar dan lirik.
            let moved = clock.position_ms.abs_diff(current.position_ms) >= 200 || new_track || new_state;
            if moved || clock.duration_ms != current.duration_ms || clock.buffered_ms.abs_diff(current.buffered_ms) >= 1_000 {
                *current = clock;
                cx.notify();
            }
        });
        if let Some(media) = &mut self.media {
            if new_track {
                if let Some(track) = &status.track {
                    media.update_metadata(track);
                }
            }
            if new_track || new_state || clock.position_ms.abs_diff(self.media_position_ms) >= 5_000 {
                self.media_position_ms = clock.position_ms;
                media.update_playback(&status.state, clock.position_ms);
            }
        }
        self.show_on_discord(&status);
        if new_track || new_state || !same_queue {
            self.track = status.track;
            self.state = status.state;
            if !same_queue {
                self.upcoming = Arc::new(status.upcoming);
            }
            cx.notify();
        }
    }

    fn apply_event(&mut self, event: EngineEvent, cx: &mut Context<Self>) {
        match event {
            EngineEvent::Skipped { track, reason } => self.fail(format!("{}: {reason}", T::SongSkipped.with(&track.title)), cx),
            EngineEvent::Stopped { reason: Some(reason) } => self.fail(format!("{}: {reason}", T::PlaybackStopped.s()), cx),
            EngineEvent::BotCheck { retry_secs: Some(secs) } => self.fail(T::BotCheckWait.with(secs), cx),
            EngineEvent::BotCheck { retry_secs: None } => self.fail(T::BotCheckStopped.s(), cx),
            EngineEvent::TrackFinished { .. } => {
                self.revision += 1;
                cx.notify();
            }
            EngineEvent::Retrying { track, reason } => tracing::warn!("Mencoba ulang {}: {reason}", track.video_id),
            EngineEvent::TrackStarted { .. } | EngineEvent::Stopped { reason: None } => {}
        }
    }

    // ---- Discord

    fn connect_discord(&mut self) {
        self.discord = self.prefs.discord.then(|| Discord::start(DISCORD_APP_ID));
    }

    fn show_on_discord(&mut self, status: &EngineStatus) {
        let Some(discord) = &mut self.discord else { return };
        discord.show(match (&status.state, &status.track) {
            // Selama memuat, kartu sebelumnya dibiarkan.
            (PlaybackState::Buffering, _) => return,
            (PlaybackState::Playing, Some(track)) => {
                let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis() as i64);
                Some(NowPlaying {
                    title: track.title.clone(),
                    artist: track.artist_name.clone(),
                    cover_url: track.thumbnail_url.clone(),
                    link: track_link(&track.video_id),
                    started_at_ms: now - status.position_ms as i64,
                    duration_ms: status.duration_ms,
                })
            }
            _ => None,
        });
    }

    // ---- Media key

    pub fn attach_media(&mut self, media: MediaControlsIntegration) {
        self.media = Some(media);
    }

    pub fn media_event(&mut self, event: MediaControlEvent, cx: &mut Context<Self>) {
        match event {
            MediaControlEvent::Play if !self.is_playing() => self.toggle_play(cx),
            MediaControlEvent::Pause if self.is_playing() => self.toggle_play(cx),
            MediaControlEvent::Toggle => self.toggle_play(cx),
            MediaControlEvent::Next => self.next(),
            MediaControlEvent::Previous => self.previous(),
            MediaControlEvent::Stop => self.send(EngineCommand::Stop),
            MediaControlEvent::Seek(direction) => self.seek_by(if direction == SeekDirection::Forward { SEEK_STEP_MS } else { -SEEK_STEP_MS }, cx),
            MediaControlEvent::SeekBy(direction, by) => {
                let by = by.as_millis() as i64;
                self.seek_by(if direction == SeekDirection::Forward { by } else { -by }, cx);
            }
            MediaControlEvent::SetPosition(position) => self.seek(position.0.as_millis() as u64),
            MediaControlEvent::SetVolume(volume) => self.set_volume((volume * 100.0) as f32, cx),
            MediaControlEvent::Raise => cx.emit(AppEvent::Restore),
            _ => {}
        }
    }

    // ---- Pemutaran

    pub fn is_playing(&self) -> bool {
        matches!(self.state, PlaybackState::Playing | PlaybackState::Buffering)
    }

    pub fn is_current(&self, video_id: &str) -> bool {
        self.track.as_ref().is_some_and(|t| t.video_id == video_id)
    }

    pub fn play(&self, tracks: Vec<Track>, start: usize) {
        if !tracks.is_empty() {
            self.send(EngineCommand::Play { tracks, start });
        }
    }

    pub fn play_shuffled(&mut self, tracks: Vec<Track>, cx: &mut Context<Self>) {
        if tracks.is_empty() {
            return;
        }
        if !self.prefs.shuffle {
            self.toggle_shuffle(cx);
        }
        let nanos = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.subsec_nanos() as usize / 100);
        let start = nanos % tracks.len();
        self.play(tracks, start);
    }

    pub fn play_next(&self, track: Track, cx: &mut Context<Self>) {
        self.send(EngineCommand::PlayNext(track));
        self.toast(T::AddedToQueue.s(), cx);
    }

    pub fn enqueue(&self, tracks: Vec<Track>, cx: &mut Context<Self>) {
        self.send(EngineCommand::Enqueue(tracks));
        self.toast(T::AddedToQueue.s(), cx);
    }

    /// Lagu ini lalu lagu terkait.
    pub fn radio(&self, track: Track, cx: &mut Context<Self>) {
        let seed = track.video_id.clone();
        self.play(vec![track], 0);
        if self.prefs.autoplay {
            return; // engine mengisi antrean sendiri
        }
        let api = self.services.api.clone();
        let task = tokio::spawn(async move { (api.radio(&seed).await, seed) });
        cx.spawn(async move |this, cx| {
            let Ok((result, seed)) = task.await else { return };
            let _ = this.update(cx, |store, cx| match result {
                Ok(tracks) if store.is_current(&seed) => {
                    store.send(EngineCommand::Enqueue(tracks.into_iter().filter(|t| t.video_id != seed).collect()))
                }
                Ok(_) => {}
                Err(e) => store.fail(e.to_string(), cx),
            });
        })
        .detach();
    }

    /// Memutar kartu apa pun, termasuk yang isinya belum dimuat.
    pub fn play_item(&self, item: CatalogItem, radio: bool, cx: &mut Context<Self>) {
        if let CatalogItem::Track(track) = item {
            return self.radio(track, cx);
        }
        let api = self.services.api.clone();
        let task = tokio::spawn(async move {
            match item {
                CatalogItem::Track(track) => Ok(vec![track]),
                CatalogItem::Album(a) => api.album(&a.id).await.map(|a| a.tracks),
                CatalogItem::Artist(a) => api.artist(&a.id).await.map(|a| a.top_songs),
                CatalogItem::Playlist(p) => api.playlist(&p.id).await.map(|p| p.tracks),
            }
        });
        cx.spawn(async move |this, cx| {
            let Ok(result) = task.await else { return };
            let _ = this.update(cx, |store, cx| match result {
                Ok(tracks) if radio => {
                    if let Some(track) = tracks.into_iter().next() {
                        store.radio(track, cx);
                    }
                }
                Ok(tracks) => store.play(tracks, 0),
                Err(e) => store.fail(e.to_string(), cx),
            });
        })
        .detach();
    }

    pub fn toggle_play(&self, _: &mut Context<Self>) {
        match (&self.state, &self.track) {
            (PlaybackState::Playing | PlaybackState::Buffering, _) => self.send(EngineCommand::SetPaused(true)),
            (PlaybackState::Paused, _) => self.send(EngineCommand::SetPaused(false)),
            (_, Some(track)) => {
                let tracks = std::iter::once(track).chain(self.upcoming.iter()).cloned().collect();
                self.play(tracks, 0);
            }
            _ => {}
        }
    }

    pub fn next(&self) {
        self.send(EngineCommand::Next);
    }

    pub fn previous(&self) {
        self.send(EngineCommand::Previous);
    }

    pub fn seek(&self, ms: u64) {
        self.send(EngineCommand::Seek(ms));
    }

    pub fn seek_by(&self, delta_ms: i64, cx: &App) {
        if self.track.is_some() {
            let clock = self.clock.read(cx);
            self.seek(clock.position_ms.saturating_add_signed(delta_ms).min(clock.duration_ms));
        }
    }

    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.drag_volume(volume, cx);
        self.set("volume", &self.prefs.volume.round().to_string());
    }

    /// Selama digeser, volume langsung terdengar tetapi belum disimpan.
    pub fn drag_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.prefs.volume = volume.clamp(0.0, 100.0);
        self.send(EngineCommand::SetVolume(self.prefs.volume as f64));
        if self.prefs.muted && volume > 0.0 {
            self.toggle_mute(cx);
        }
        cx.notify();
    }

    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.prefs.muted = !self.prefs.muted;
        self.send(EngineCommand::SetMuted(self.prefs.muted));
        self.set_on("muted", self.prefs.muted);
        cx.notify();
    }

    pub fn toggle_shuffle(&mut self, cx: &mut Context<Self>) {
        self.prefs.shuffle = !self.prefs.shuffle;
        self.send(EngineCommand::SetShuffle(self.prefs.shuffle));
        self.set_on("shuffle", self.prefs.shuffle);
        cx.notify();
    }

    pub fn cycle_repeat(&mut self, cx: &mut Context<Self>) {
        let (mode, key) = match self.prefs.repeat {
            RepeatMode::Off => (RepeatMode::All, "all"),
            RepeatMode::All => (RepeatMode::One, "one"),
            RepeatMode::One => (RepeatMode::Off, "off"),
        };
        self.prefs.repeat = mode;
        self.send(EngineCommand::SetRepeat(mode));
        self.set("repeat", key);
        cx.notify();
    }

    pub fn jump_to(&self, index: usize) {
        self.send(EngineCommand::JumpTo(index));
    }

    pub fn remove_upcoming(&self, index: usize) {
        self.send(EngineCommand::RemoveUpcoming(index));
    }

    pub fn move_upcoming(&self, from: usize, to: usize) {
        if from != to && to < self.upcoming.len() {
            self.send(EngineCommand::MoveUpcoming { from, to });
        }
    }

    pub fn clear_upcoming(&self) {
        self.send(EngineCommand::ClearUpcoming);
    }

    // ---- Koleksi

    pub fn toggle_like(&mut self, track: &Track, cx: &mut Context<Self>) {
        let tracks = TrackRepository::new(&self.services.db);
        let result = tracks.upsert(track).and_then(|_| tracks.toggle_like(&track.video_id));
        let liked = self.check(result, cx);
        self.library_changed(cx);
        if let (Some(liked), true) = (liked, self.is_linked()) {
            self.send_like(&track.video_id, liked, cx);
        }
    }

    pub fn create_playlist(&mut self, name: &str, tracks: &[Track], cx: &mut Context<Self>) {
        if self.is_linked() {
            return self.send_new_playlist(name, tracks, cx);
        }
        let playlists = PlaylistRepository::new(&self.services.db);
        let result = playlists.create(name, None).and_then(|p| tracks.iter().try_for_each(|t| playlists.add_track(&p.id, t)));
        if self.check(result, cx).is_some() && !tracks.is_empty() {
            self.toast(T::AddedToPlaylist.with(name), cx);
        }
        self.library_changed(cx);
    }

    pub fn add_to_playlist(&mut self, id: &str, tracks: &[Track], cx: &mut Context<Self>) {
        if let Some(remote) = self.remote_id(id) {
            return self.send_tracks(id, remote, tracks, cx);
        }
        let playlists = PlaylistRepository::new(&self.services.db);
        let result = tracks.iter().try_for_each(|t| playlists.add_track(id, t));
        if self.check(result, cx).is_some() {
            let name = self.playlists.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
            self.toast(T::AddedToPlaylist.with(name), cx);
        }
        self.library_changed(cx);
    }

    pub fn change_playlist(&mut self, id: &str, change: PlaylistChange, cx: &mut Context<Self>) {
        if let Some(remote) = self.remote_id(id) {
            return self.send_playlist_change(id, remote, change, cx);
        }
        let playlists = PlaylistRepository::new(&self.services.db);
        let result = match change {
            PlaylistChange::Move { from, to } => playlists.move_track(id, from, to),
            PlaylistChange::Remove(video_id) => playlists.remove_track(id, &video_id),
            PlaylistChange::Rename(name) => playlists.rename(id, &name),
        };
        self.check(result, cx);
        self.library_changed(cx);
    }

    pub fn delete_playlist(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(remote) = self.remote_id(id) {
            return self.send_playlist_delete(id, remote, cx);
        }
        let result = PlaylistRepository::new(&self.services.db).delete(id);
        self.check(result, cx);
        self.library_changed(cx);
        if self.is_pinned("local", id) {
            self.toggle_pin("local", id, cx);
        }
    }

    pub fn is_saved(&self, kind: &str, id: &str) -> bool {
        self.saved.iter().any(|s| s.kind == kind && s.browse_id == id)
    }

    pub fn toggle_saved(&mut self, item: &CatalogItem, cx: &mut Context<Self>) {
        let Some(row) = saved_item(item) else { return };
        if self.is_linked() {
            return self.send_saved(item, !self.is_saved(&row.kind, &row.browse_id), cx);
        }
        let item = row;
        let result = SavedRepository::new(&self.services.db).toggle(&item);
        if self.check(result, cx) == Some(false) && self.is_pinned(&item.kind, &item.browse_id) {
            self.toggle_pin(&item.kind, &item.browse_id, cx);
        }
        self.library_changed(cx);
    }

    pub fn is_pinned(&self, kind: &str, id: &str) -> bool {
        self.prefs.pinned.iter().any(|(k, i)| k == kind && i == id)
    }

    pub fn toggle_pin(&mut self, kind: &str, id: &str, cx: &mut Context<Self>) {
        if self.is_pinned(kind, id) {
            self.prefs.pinned.retain(|(k, i)| !(k == kind && i == id));
        } else {
            self.prefs.pinned.push((kind.into(), id.into()));
        }
        self.set_json("pinned", &self.prefs.pinned);
        cx.notify();
    }

    // ---- Offline

    pub fn is_downloading(&self, id: &str) -> bool {
        self.downloading.iter().chain(&self.downloads).any(|t| t.video_id == id)
    }

    pub fn toggle_offline(&mut self, track: &Track, cx: &mut Context<Self>) {
        if self.offline.contains(&track.video_id) {
            // File dibiarkan di cache biasa; hanya perlindungannya yang dicabut.
            let result = CacheRepository::new(&self.services.db).set_pinned(&track.video_id, false);
            self.check(result, cx);
            self.library_changed(cx);
        } else {
            self.download(vec![track.clone()], cx);
        }
    }

    pub fn download(&mut self, tracks: Vec<Track>, cx: &mut Context<Self>) {
        for track in tracks {
            if !self.offline.contains(&track.video_id) && !self.is_downloading(&track.video_id) {
                self.downloads.push_back(track);
            }
        }
        self.start_download(cx);
        cx.notify();
    }

    /// Satu per satu, supaya YouTube tidak menerima banyak permintaan sekaligus.
    fn start_download(&mut self, cx: &mut Context<Self>) {
        if self.downloading.is_some() {
            return;
        }
        let (Some(track), Some(engine)) = (self.downloads.pop_front(), &self.engine) else { return };
        self.downloading = Some(track.clone());
        let (title, url, id) = (track.title.clone(), track.thumbnail_url.clone(), track.video_id.clone());
        let save = engine.save_offline(track);
        let cache = self.services.cache.clone();
        let task = tokio::spawn(async move {
            let _ = cache.ensure_thumbnail_cached(&id, url.as_deref()).await;
            save.await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |store, cx| {
                store.downloading = None;
                match result {
                    Ok(Ok(())) => store.toast(T::SavedOffline.with(title), cx),
                    Ok(Err(e)) => {
                        // Permintaan berikutnya pasti ditolak juga.
                        if matches!(e, reftune_core::CoreError::BotCheck(_)) {
                            store.downloads.clear();
                            store.fail(T::DownloadFailed.with(T::BotCheckDownload.s()), cx);
                        } else {
                            store.fail(T::DownloadFailed.with(format!("{title}: {e}")), cx);
                        }
                    }
                    Err(e) => store.fail(T::DownloadFailed.with(e), cx),
                }
                store.library_changed(cx);
                store.start_download(cx);
            });
        })
        .detach();
    }

    // ---- Pengaturan

    pub fn set_theme(&mut self, preset: Preset, dark: bool, cx: &mut Context<Self>) {
        (self.prefs.preset, self.prefs.dark) = (preset, dark);
        self.set("theme_preset", preset.key());
        self.set("theme_mode", if dark { "dark" } else { "light" });
        cx.defer(move |cx| theme::apply(preset, dark, cx));
        cx.notify();
    }

    pub fn set_language(&mut self, language: &str, cx: &mut Context<Self>) {
        self.prefs.language = language.into();
        self.set("language", language);
        i18n::set_language(if language.is_empty() { i18n::system_language() } else { language });
        self.revision += 1;
        cx.notify();
        cx.refresh_windows();
    }

    pub fn set_autoplay(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.autoplay = on;
        self.send(EngineCommand::SetAutoplay(on));
        self.set_on("autoplay", on);
        cx.notify();
    }

    pub fn set_normalize(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.normalize = on;
        self.send(EngineCommand::SetNormalize(on));
        self.set_on("normalize", on);
        cx.notify();
    }

    pub fn set_equalizer(&mut self, bands: [f32; 10], cx: &mut Context<Self>) {
        self.drag_equalizer(bands, cx);
        self.set_json("equalizer", &bands);
    }

    pub fn drag_equalizer(&mut self, bands: [f32; 10], cx: &mut Context<Self>) {
        self.prefs.equalizer = bands;
        self.send_equalizer();
        cx.notify();
    }

    /// Saat dimatikan, setelan band tetap tersimpan.
    pub fn set_equalizer_on(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.equalizer_on = on;
        self.set_on("equalizer_on", on);
        self.send_equalizer();
        cx.notify();
    }

    fn send_equalizer(&self) {
        self.send(EngineCommand::SetEqualizer(if self.prefs.equalizer_on { self.prefs.equalizer } else { [0.; 10] }));
    }

    pub fn save_preset(&mut self, name: &str, cx: &mut Context<Self>) {
        self.prefs.presets.insert(name.into(), self.prefs.equalizer);
        self.set_json("equalizer_presets", &self.prefs.presets);
        cx.notify();
    }

    pub fn delete_preset(&mut self, name: &str, cx: &mut Context<Self>) {
        self.prefs.presets.remove(name);
        self.set_json("equalizer_presets", &self.prefs.presets);
        cx.notify();
    }

    pub fn set_close_to_tray(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.close_to_tray = on;
        self.set_on("close_to_tray", on);
        cx.notify();
    }

    pub fn set_discord(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.discord = on;
        self.set_on("discord", on);
        self.connect_discord();
        if let Some(status) = self.engine.as_ref().map(|engine| engine.watch_status().borrow().clone()) {
            self.show_on_discord(&status);
        }
        cx.notify();
    }

    pub fn set_reduce_motion(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.reduce_motion = on;
        self.set_on("reduce_motion", on);
        apply_reduce_motion(on, cx);
        cx.notify();
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.prefs.sidebar_collapsed = !self.prefs.sidebar_collapsed;
        self.set_on("sidebar_collapsed", self.prefs.sidebar_collapsed);
        cx.notify();
    }

    pub fn set_cache_gb(&mut self, gb: u64, cx: &mut Context<Self>) {
        self.prefs.cache_gb = gb;
        self.set("cache_limit_gb", &gb.to_string());
        self.services.cache.set_max_size(gb << 30);
        cx.notify();
    }

    pub fn clear_cache(&mut self, cx: &mut Context<Self>) {
        self.services.cache.clear();
        self.toast(T::CacheCleared.s(), cx);
        cx.notify();
    }

    pub fn clear_history(&mut self, cx: &mut Context<Self>) {
        let result = HistoryRepository::new(&self.services.db).clear();
        if self.check(result, cx).is_some() {
            self.toast(T::HistoryCleared.s(), cx);
        }
        self.library_changed(cx);
    }

    pub fn remember_search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.prefs.searches.retain(|q| !q.eq_ignore_ascii_case(query));
        self.prefs.searches.insert(0, query.into());
        self.prefs.searches.truncate(8);
        self.set_json("recent_searches", &self.prefs.searches);
        cx.notify();
    }

    pub fn clear_searches(&mut self, cx: &mut Context<Self>) {
        self.prefs.searches.clear();
        self.set_json("recent_searches", &self.prefs.searches);
        cx.notify();
    }
}

pub fn apply_reduce_motion(on: bool, cx: &mut App) {
    use gpui_kit::base::{set_reduce_motion_preference, ReduceMotionPreference};
    set_reduce_motion_preference(if on { ReduceMotionPreference::Reduce } else { ReduceMotionPreference::System }, cx);
}
