//! Orkestrasi pemutaran: antrean, sumber audio, percobaan ulang, radio, dan catatan dengar.
//! UI dan CLI hanya mengirim `EngineCommand` dan membaca `EngineStatus` serta `EngineEvent`.
use crate::mpv::{audio_filter, EntryId, Player, PlayerEvent};
use reftune_core::{CoreError, PlaybackState, Queue, RepeatMode, Result, Track};
use reftune_innertube::{InnerTubeClient, STREAM_USER_AGENT};
use reftune_storage::{CacheManager, CacheRepository, Database, HistoryRepository, TrackRepository};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, watch};
use tracing::{debug, warn};

const TICK: Duration = Duration::from_millis(250);
/// Unduhan dan radio baru dimulai setelah lagu benar-benar didengarkan, bukan saat pengguna melompat-lompat.
const SETTLED_MS: u64 = 10_000;
const PREPARE_BEFORE_END_MS: u64 = 40_000;
const APPEND_BEFORE_END_MS: u64 = 20_000;
/// Lagu dihitung sebagai didengar setelah 30 detik (FR-19).
const COUNTED_MS: u64 = 30_000;
const STALL_LIMIT: Duration = Duration::from_secs(20);
/// Rekaman yang lebih besar (sekitar 30 menit) diputar langsung tanpa disimpan.
const MAX_CACHED_BYTES: u64 = 30 * 1024 * 1024;
const MAX_NETWORK_ATTEMPTS: u32 = 12;
const MAX_PLAYBACK_ATTEMPTS: u32 = 5;
const MAX_CONSECUTIVE_SKIPS: u32 = 5;
const MIN_UPCOMING: usize = 3;
/// Verifikasi bot sering hanya sesaat, tetapi permintaan beruntun memperburuknya.
const BOT_CHECK_WAITS: [u64; 2] = if cfg!(test) { [1, 1] } else { [30, 120] };
/// Penyiapan lagu berikutnya setelah verifikasi bot; dilipatgandakan setiap kali ditolak lagi.
const PREPARE_WAIT_SECS: u64 = 120;
const MAX_PREPARE_WAIT_SECS: u64 = 3600;
/// Pengunjung yang sama dipakai paling lama sehari, juga setelah aplikasi dibuka ulang.
const VISITOR_SETTING: &str = "stream_visitor";
const VISITOR_AGE_SECS: u64 = 24 * 3600;

#[derive(Debug, Clone)]
pub enum EngineCommand {
    Play { tracks: Vec<Track>, start: usize },
    Enqueue(Vec<Track>),
    PlayNext(Track),
    /// Indeks antrean dihitung dari lagu berikutnya.
    RemoveUpcoming(usize),
    MoveUpcoming { from: usize, to: usize },
    ClearUpcoming,
    Next,
    Previous,
    /// Memutar salah satu lagu berikutnya sekarang.
    JumpTo(usize),
    SetPaused(bool),
    Seek(u64),
    /// 0–100
    SetVolume(f64),
    SetMuted(bool),
    SetRepeat(RepeatMode),
    SetShuffle(bool),
    SetAutoplay(bool),
    SetNormalize(bool),
    SetEqualizer([f32; 10]),
    Stop,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    /// `source`: "cache" atau "visionos"
    TrackStarted { track: Track, source: &'static str },
    TrackFinished { track: Track, heard_ms: u64, completed: bool },
    Retrying { track: Track, reason: String },
    /// YouTube meminta verifikasi. Dicoba lagi setelah `retry_secs`; `None` bila sudah menyerah.
    BotCheck { retry_secs: Option<u64> },
    Skipped { track: Track, reason: String },
    Stopped { reason: Option<String> },
}

#[derive(Debug, Clone)]
pub struct EngineStatus {
    pub state: PlaybackState,
    pub track: Option<Track>,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub buffered_ms: u64,
    pub upcoming: Vec<Track>,
}

#[derive(Default)]
pub struct EngineOptions {
    /// Opsi mpv tambahan, misalnya `ao=null` untuk pengujian.
    pub mpv: Vec<(String, String)>,
}

pub struct Engine {
    commands: mpsc::UnboundedSender<EngineCommand>,
    events: broadcast::Sender<EngineEvent>,
    status: watch::Receiver<EngineStatus>,
    sources: Sources,
    task: tokio::task::JoinHandle<()>,
}

impl Engine {
    /// Harus dipanggil di dalam runtime tokio.
    pub fn start(innertube: InnerTubeClient, db: Database, cache: Arc<CacheManager>, options: EngineOptions) -> Result<Self> {
        let (player, player_events) = Player::new(STREAM_USER_AGENT, &options.mpv)?;
        let (commands, command_rx) = mpsc::unbounded_channel();
        let (events, _) = broadcast::channel(64);
        let (job_tx, jobs) = mpsc::unbounded_channel();
        let (status_tx, status) = watch::channel(EngineStatus {
            state: PlaybackState::Idle,
            track: None,
            position_ms: 0,
            duration_ms: 0,
            buffered_ms: 0,
            upcoming: Vec::new(),
        });
        let now = Instant::now();
        let innertube = match saved_visitor(&db) {
            Some(visitor) => innertube.with_visitor(Some(visitor)),
            None => innertube,
        };
        let sources = Sources { innertube, db, cache };
        let worker = Worker {
            player,
            sources: sources.clone(),
            queue: Queue::default(),
            current: None,
            next: None,
            preparing: None,
            prepare_after: now,
            prepare_wait: PREPARE_WAIT_SECS,
            radio_pending: false,
            radio_after: now,
            waiting_for_radio: false,
            generation: 0,
            skips: 0,
            paused: false,
            autoplay: true,
            normalize: true,
            bands: [0.0; 10],
            idle_state: PlaybackState::Idle,
            job_tx,
            events: events.clone(),
            status: status_tx,
        };
        let task = tokio::spawn(worker.run(command_rx, player_events, jobs));
        Ok(Self { commands, events, status, sources, task })
    }

    pub fn send(&self, command: EngineCommand) {
        let _ = self.commands.send(command);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.events.subscribe()
    }

    pub fn status(&self) -> EngineStatus {
        self.status.borrow().clone()
    }

    /// Menunggu perubahan status berikutnya; `None` setelah engine berhenti.
    pub fn watch_status(&self) -> watch::Receiver<EngineStatus> {
        self.status.clone()
    }

    /// Menyimpan lagu ke Offline: diunduh penuh dan tidak pernah dihapus otomatis.
    pub fn save_offline(&self, track: Track) -> impl Future<Output = Result<()>> + Send + 'static {
        let sources = self.sources.clone();
        async move {
            let (track, _) = sources.prepare(&track, u64::MAX).await?;
            CacheRepository::new(&sources.db).set_pinned(&track.video_id, true)
        }
    }

    /// Menghentikan musik dan menunggu catatan dengar tersimpan.
    pub async fn shutdown(self) {
        drop(self.commands);
        let _ = self.task.await;
    }
}

#[derive(Debug, Clone)]
struct Audio {
    /// Path file atau URL
    location: String,
    /// Ukuran file bila `location` adalah URL
    length: Option<u64>,
    is_file: bool,
    source: &'static str,
    loudness_db: Option<f32>,
}

fn unix_now() -> u64 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs())
}

/// Tersimpan sebagai "waktu identitas".
fn saved_visitor(db: &Database) -> Option<String> {
    let saved = db.get_setting(VISITOR_SETTING).ok()??;
    let (since, visitor) = saved.split_once(' ')?;
    (unix_now().checked_sub(since.parse().ok()?)? < VISITOR_AGE_SECS).then(|| visitor.to_string())
}

#[derive(Clone)]
struct Sources {
    innertube: InnerTubeClient,
    db: Database,
    cache: Arc<CacheManager>,
}

impl Sources {
    async fn resolve(&self, track: &Track, skip_cache: bool) -> Result<(Track, Audio)> {
        let repo = TrackRepository::new(&self.db);
        let mut track = track.clone();
        if !skip_cache {
            if let Some(path) = self.cache.get_track_file(&track.video_id) {
                // shortcut: file cache lama tanpa loudness diputar apa adanya; minta nilainya bila UI baru membutuhkannya
                let known = repo.get(&track.video_id)?.and_then(|t| t.loudness_db);
                track.loudness_db = track.loudness_db.or(known);
                repo.upsert(&track)?;
                let audio = Audio {
                    location: path.to_string_lossy().into_owned(),
                    length: None,
                    is_file: true,
                    source: "cache",
                    loudness_db: track.loudness_db,
                };
                return Ok((track, audio));
            }
        }

        let before = self.innertube.visitor().await;
        let info = self.innertube.get_stream_info(&track.video_id).await;
        let visitor = self.innertube.visitor().await;
        if let Some(visitor) = visitor.filter(|v| before.as_ref() != Some(v)) {
            self.db.set_setting(VISITOR_SETTING, &format!("{} {visitor}", unix_now()))?;
        }
        let info = info?;
        let format = info.best_audio_format().ok_or_else(|| CoreError::Extraction("No audio format".to_string()))?;
        if track.title == track.video_id {
            track.title = info.title.clone();
        }
        if track.duration_ms == 0 {
            track.duration_ms = info.duration_ms;
        }
        track.loudness_db = info.loudness_db.or(track.loudness_db);
        repo.upsert(&track)?;
        let audio = Audio {
            location: format.url.clone(),
            length: format.content_length,
            is_file: false,
            source: "visionos",
            loudness_db: track.loudness_db,
        };
        Ok((track, audio))
    }

    /// Seperti `resolve`, tetapi lagunya diunduh dulu agar pergantian lagu tidak bergantung pada jaringan.
    /// Rekaman yang lebih besar dari `limit` dibiarkan berupa URL.
    async fn prepare(&self, track: &Track, limit: u64) -> Result<(Track, Audio)> {
        let (track, mut audio) = self.resolve(track, false).await?;
        if let Some(length) = audio.length.filter(|len| *len <= limit) {
            let path = self.cache.download_track(&track.video_id, &audio.location, STREAM_USER_AGENT, length).await?;
            audio.location = path.to_string_lossy().into_owned();
            audio.is_file = true;
        }
        Ok((track, audio))
    }
}

struct Current {
    track: Track,
    audio: Option<Audio>,
    entry: Option<EntryId>,
    announced: bool,
    settled: bool,
    position_ms: u64,
    heard_ms: u64,
    attempts: u32,
    bot_checks: usize,
    /// Waktu dengar saat kegagalan terakhir; percobaan dihitung dari nol hanya setelah ada kemajuan.
    heard_at_failure: u64,
    skip_cache: bool,
    retry_at: Option<Instant>,
    stalled_since: Option<Instant>,
}

impl Current {
    fn new(track: Track) -> Self {
        Self {
            track,
            audio: None,
            entry: None,
            announced: false,
            settled: false,
            position_ms: 0,
            heard_ms: 0,
            attempts: 0,
            bot_checks: 0,
            heard_at_failure: 0,
            skip_cache: false,
            retry_at: None,
            stalled_since: None,
        }
    }
}

struct Next {
    track: Track,
    audio: Audio,
    entry: Option<EntryId>,
}

enum Job {
    Resolved(u64, Result<(Track, Audio)>),
    Prepared(String, Result<(Track, Audio)>),
    Radio(Result<Vec<Track>>),
}

struct Worker {
    player: Player,
    sources: Sources,
    queue: Queue,
    current: Option<Current>,
    next: Option<Next>,
    preparing: Option<String>,
    prepare_after: Instant,
    prepare_wait: u64,
    radio_pending: bool,
    radio_after: Instant,
    waiting_for_radio: bool,
    /// Naik setiap lagu berganti, agar hasil pencarian URL yang terlambat diabaikan.
    generation: u64,
    skips: u32,
    paused: bool,
    autoplay: bool,
    normalize: bool,
    bands: [f32; 10],
    idle_state: PlaybackState,
    job_tx: mpsc::UnboundedSender<Job>,
    events: broadcast::Sender<EngineEvent>,
    status: watch::Sender<EngineStatus>,
}

impl Worker {
    async fn run(
        mut self,
        mut commands: mpsc::UnboundedReceiver<EngineCommand>,
        mut player_events: mpsc::UnboundedReceiver<PlayerEvent>,
        mut jobs: mpsc::UnboundedReceiver<Job>,
    ) {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                command = commands.recv() => match command {
                    Some(command) => self.on_command(command),
                    None => break,
                },
                Some(event) = player_events.recv() => self.on_player(event),
                Some(job) = jobs.recv() => self.on_job(job),
                _ = tick.tick() => self.on_tick(),
            }
            self.publish();
        }
        self.finish(false);
    }

    fn emit(&self, event: EngineEvent) {
        let _ = self.events.send(event);
    }

    fn publish(&self) {
        let current = self.current.as_ref();
        let playing = current.is_some_and(|c| c.entry.is_some() && c.announced);
        let state = if current.is_none() && !self.waiting_for_radio {
            self.idle_state.clone()
        } else if self.paused {
            PlaybackState::Paused
        } else if !playing || self.player.is_buffering() {
            PlaybackState::Buffering
        } else {
            PlaybackState::Playing
        };
        let _ = self.status.send(EngineStatus {
            state,
            track: current.map(|c| c.track.clone()),
            position_ms: current.map_or(0, |c| c.position_ms),
            duration_ms: current.map_or(0, |c| c.track.duration_ms),
            buffered_ms: if playing { self.player.buffered_ms().unwrap_or(0) } else { 0 },
            upcoming: self.queue.upcoming().cloned().collect(),
        });
    }

    fn on_command(&mut self, command: EngineCommand) {
        match command {
            EngineCommand::Play { tracks, start } => {
                self.finish(false);
                self.queue.set(tracks, start);
                self.skips = 0;
                self.prepare_after = Instant::now();
                self.start_current();
            }
            EngineCommand::Enqueue(tracks) => self.queue.push(tracks),
            EngineCommand::PlayNext(track) => self.queue.play_next(track),
            EngineCommand::RemoveUpcoming(index) => {
                self.queue.remove_upcoming(index);
            }
            EngineCommand::MoveUpcoming { from, to } => self.queue.move_upcoming(from, to),
            EngineCommand::ClearUpcoming => self.queue.clear_upcoming(),
            EngineCommand::Next => {
                self.finish(false);
                self.skips = 0;
                self.go_next(false);
            }
            EngineCommand::JumpTo(index) => {
                if self.queue.jump_upcoming(index).is_some() {
                    self.finish(false);
                    self.skips = 0;
                    self.start_current();
                }
            }
            EngineCommand::Previous => {
                let restart = self.current.as_ref().is_some_and(|c| c.position_ms > 3000);
                if !restart && self.queue.previous().is_some() {
                    self.finish(false);
                    self.start_current();
                } else {
                    self.seek(0);
                }
            }
            EngineCommand::SetPaused(paused) => {
                self.paused = paused;
                self.log(self.player.set_paused(paused));
            }
            EngineCommand::Seek(position) => self.seek(position),
            EngineCommand::SetVolume(volume) => self.log(self.player.set_volume(volume)),
            EngineCommand::SetMuted(muted) => self.log(self.player.set_muted(muted)),
            EngineCommand::SetRepeat(mode) => self.queue.repeat = mode,
            EngineCommand::SetShuffle(on) => self.queue.set_shuffle(on),
            EngineCommand::SetAutoplay(on) => self.autoplay = on,
            EngineCommand::SetNormalize(on) => {
                self.normalize = on;
                self.apply_filter();
            }
            EngineCommand::SetEqualizer(bands) => {
                self.bands = bands.map(|g| g.clamp(-12.0, 12.0));
                self.apply_filter();
            }
            EngineCommand::Stop => {
                self.finish(false);
                self.halt(None);
            }
        }
    }

    fn log(&self, result: Result<()>) {
        if let Err(e) = result {
            warn!("{}", e);
        }
    }

    fn filter(&self, audio: &Audio) -> String {
        // Seperti YouTube Music: lagu keras dikecilkan, lagu pelan tidak dinaikkan.
        let gain = audio.loudness_db.filter(|l| self.normalize && *l > 0.0).map_or(0.0, |l| -l);
        audio_filter(gain, &self.bands)
    }

    fn apply_filter(&mut self) {
        if let Some(audio) = self.current.as_ref().filter(|c| c.entry.is_some()).and_then(|c| c.audio.as_ref()) {
            self.log(self.player.set_filter(&self.filter(audio)));
        }
        // Lagu berikutnya disambung ulang dengan filter baru pada tick berikutnya.
        if self.next.as_mut().and_then(|n| n.entry.take()).is_some() {
            self.player.drop_appended();
        }
    }

    fn seek(&mut self, position: u64) {
        let Some(current) = &mut self.current else { return };
        current.position_ms = position;
        if current.entry.is_some() {
            let result = self.player.seek(position);
            self.log(result);
        }
    }

    /// Menutup lagu sekarang dan mencatat waktu dengarnya.
    fn finish(&mut self, completed: bool) {
        self.waiting_for_radio = false;
        let Some(current) = self.current.take() else { return };
        if current.heard_ms >= COUNTED_MS || (completed && current.heard_ms > 0) {
            let history = HistoryRepository::new(&self.sources.db);
            self.log(history.record_play(&current.track.video_id, current.heard_ms, completed));
        }
        if current.announced {
            self.emit(EngineEvent::TrackFinished { track: current.track, heard_ms: current.heard_ms, completed });
        }
    }

    fn halt(&mut self, reason: Option<String>) {
        self.generation += 1;
        self.current = None;
        self.next = None;
        self.player.stop();
        self.idle_state = reason.clone().map_or(PlaybackState::Stopped, PlaybackState::Failed);
        self.emit(EngineEvent::Stopped { reason });
    }

    fn start_current(&mut self) {
        self.player.stop();
        if let Some(next) = &mut self.next {
            next.entry = None;
        }
        self.paused = false;
        let Some(track) = self.queue.current().cloned() else { return self.halt(None) };
        self.current = Some(Current::new(track));
        // Lagu yang sudah disiapkan tidak perlu dicari lagi.
        match self.next.take() {
            Some(next) if self.queue.current().is_some_and(|t| t.video_id == next.track.video_id) => {
                self.generation += 1;
                self.play(next.track, next.audio);
            }
            _ => self.resolve_current(),
        }
    }

    fn resolve_current(&mut self) {
        self.generation += 1;
        let Some(current) = &mut self.current else { return };
        current.entry = None;
        current.retry_at = None;
        current.stalled_since = None;
        let (sources, jobs, generation) = (self.sources.clone(), self.job_tx.clone(), self.generation);
        let (track, skip_cache) = (current.track.clone(), current.skip_cache);
        tokio::spawn(async move {
            let _ = jobs.send(Job::Resolved(generation, sources.resolve(&track, skip_cache).await));
        });
    }

    fn play(&mut self, track: Track, audio: Audio) {
        let filter = self.filter(&audio);
        let Some(current) = &mut self.current else { return };
        match self.player.load(&audio.location, &filter, current.position_ms) {
            Ok(entry) => {
                current.track = track;
                current.audio = Some(audio);
                current.entry = Some(entry);
                if self.paused {
                    let result = self.player.set_paused(true);
                    self.log(result);
                }
            }
            Err(e) => self.halt(Some(e.to_string())),
        }
    }

    fn go_next(&mut self, auto: bool) {
        if self.queue.advance(auto).is_some() {
            return self.start_current();
        }
        self.request_radio();
        if self.radio_pending {
            self.player.stop();
            self.waiting_for_radio = true;
        } else {
            self.halt(None);
        }
    }

    fn skip(&mut self, reason: String) {
        let Some(current) = self.current.take() else { return };
        warn!("Skipping {}: {}", current.track.video_id, reason);
        self.emit(EngineEvent::Skipped { track: current.track, reason: reason.clone() });
        self.skips += 1;
        if self.skips >= MAX_CONSECUTIVE_SKIPS {
            return self.halt(Some(reason));
        }
        self.go_next(false);
    }

    fn retry(&mut self, reason: String, limit: u32) {
        let Some(current) = &mut self.current else { return };
        current.attempts += 1;
        if current.attempts > limit {
            return self.skip(reason);
        }
        current.heard_at_failure = current.heard_ms;
        current.entry = None;
        current.stalled_since = None;
        let delay = (1u64 << current.attempts.min(5)).min(30);
        current.retry_at = Some(Instant::now() + Duration::from_secs(delay));
        let track = current.track.clone();
        self.player.stop();
        self.emit(EngineEvent::Retrying { track, reason });
    }

    /// Menunggu lalu mencoba lagu yang sama; berhenti setelah semua jeda terpakai.
    fn wait_for_bot_check(&mut self) {
        let Some(current) = &mut self.current else { return };
        let retry_secs = BOT_CHECK_WAITS.get(current.bot_checks).copied();
        current.bot_checks += 1;
        current.retry_at = retry_secs.map(|secs| Instant::now() + Duration::from_secs(secs));
        warn!("YouTube asks for bot verification; next attempt: {retry_secs:?} s");
        self.emit(EngineEvent::BotCheck { retry_secs });
        if retry_secs.is_none() {
            self.finish(false);
            self.halt(None);
        }
    }

    fn on_player(&mut self, event: PlayerEvent) {
        let Some(current) = &mut self.current else { return };
        match event {
            PlayerEvent::Started(entry) if current.entry == Some(entry) => {
                self.skips = 0;
                if !current.announced {
                    current.announced = true;
                    let source = current.audio.as_ref().map_or("", |a| a.source);
                    let track = current.track.clone();
                    self.emit(EngineEvent::TrackStarted { track, source });
                }
            }
            PlayerEvent::Started(entry) if self.next.as_ref().is_some_and(|n| n.entry == Some(entry)) => {
                // Sambungan tanpa jeda: mpv sudah pindah, antrean menyusul.
                self.finish(true);
                self.queue.advance(true);
                let Some(next) = self.next.take() else { return };
                let mut current = Current::new(next.track.clone());
                current.entry = Some(entry);
                current.announced = true;
                self.emit(EngineEvent::TrackStarted { track: next.track, source: next.audio.source });
                current.audio = Some(next.audio);
                self.current = Some(current);
            }
            // Sambungan yang dibatalkan sesaat setelah mpv telanjur pindah.
            PlayerEvent::Started(entry) if current.entry.is_some_and(|c| entry > c) => {
                self.finish(true);
                self.go_next(true);
            }
            PlayerEvent::Ended { entry, error } if current.entry == Some(entry) => {
                if self.next.as_ref().is_some_and(|n| n.entry.is_some()) {
                    return; // mpv segera melaporkan lagu berikutnya
                }
                let is_file = current.audio.as_ref().is_some_and(|a| a.is_file);
                let cut_short = !is_file && current.position_ms + 5000 < current.track.duration_ms;
                match error {
                    Some(reason) => {
                        current.skip_cache |= is_file;
                        self.retry(reason, MAX_PLAYBACK_ATTEMPTS);
                    }
                    None if cut_short => self.retry("Stream ended early".to_string(), MAX_PLAYBACK_ATTEMPTS),
                    None => {
                        self.finish(true);
                        self.go_next(true);
                    }
                }
            }
            _ => {}
        }
    }

    fn on_job(&mut self, job: Job) {
        match job {
            Job::Resolved(generation, _) if generation != self.generation => {}
            Job::Resolved(_, Ok((track, audio))) => self.play(track, audio),
            Job::Resolved(_, Err(e)) => match e {
                CoreError::Network(_) => self.retry(e.to_string(), MAX_NETWORK_ATTEMPTS),
                CoreError::BotCheck(_) => self.wait_for_bot_check(),
                _ => self.skip(e.to_string()),
            },
            Job::Prepared(video_id, result) => {
                if self.preparing.as_ref() == Some(&video_id) {
                    self.preparing = None;
                }
                match result {
                    Ok((track, audio)) => {
                        self.prepare_wait = PREPARE_WAIT_SECS;
                        if self.queue.peek_next(true).is_some_and(|t| t.video_id == video_id) {
                            self.next = Some(Next { track, audio, entry: None });
                        }
                    }
                    Err(e) => {
                        warn!("Could not prepare {}: {}", video_id, e);
                        let mut wait = 30;
                        if matches!(e, CoreError::BotCheck(_)) {
                            wait = self.prepare_wait;
                            self.prepare_wait = (wait * 2).min(MAX_PREPARE_WAIT_SECS);
                        }
                        self.prepare_after = Instant::now() + Duration::from_secs(wait);
                    }
                }
            }
            Job::Radio(result) => {
                self.radio_pending = false;
                let fresh: Vec<Track> = match result {
                    Ok(tracks) => tracks.into_iter().filter(|t| !self.queue.contains(&t.video_id)).collect(),
                    Err(e) => {
                        warn!("Radio failed: {}", e);
                        Vec::new()
                    }
                };
                debug!("Radio added {} tracks", fresh.len());
                if fresh.is_empty() {
                    self.radio_after = Instant::now() + Duration::from_secs(60);
                }
                self.queue.push(fresh);
                if std::mem::take(&mut self.waiting_for_radio) {
                    self.go_next(false);
                }
            }
        }
    }

    fn on_tick(&mut self) {
        let Some(current) = &mut self.current else { return };
        if current.retry_at.is_some_and(|at| at <= Instant::now()) {
            return self.resolve_current();
        }
        if current.entry.is_none() || !current.announced {
            return;
        }
        if let Some(duration) = self.player.duration_ms() {
            current.track.duration_ms = duration;
        }
        if let Some(position) = self.player.position_ms() {
            // Lompatan akibat seek tidak dihitung sebagai waktu dengar.
            let step = position.saturating_sub(current.position_ms);
            if !self.paused && step <= 1500 {
                current.heard_ms += step;
            }
            if step > 0 {
                current.stalled_since = None;
            }
            current.position_ms = position;
            if current.heard_ms > current.heard_at_failure + SETTLED_MS {
                current.attempts = 0;
            }
        }
        if !self.paused && self.player.is_buffering() {
            let since = *current.stalled_since.get_or_insert_with(Instant::now);
            if since.elapsed() > STALL_LIMIT {
                return self.retry("Connection stalled".to_string(), MAX_NETWORK_ATTEMPTS);
            }
        }

        let (position, duration) = (current.position_ms, current.track.duration_ms);
        let left = duration.saturating_sub(position);
        if current.heard_ms < SETTLED_MS && (duration == 0 || left > PREPARE_BEFORE_END_MS) {
            return;
        }
        if !std::mem::replace(&mut current.settled, true) {
            self.cache_current();
        }
        self.request_radio();
        self.prepare_next();
        if duration > 0 && left < APPEND_BEFORE_END_MS {
            self.append_next();
        }
    }

    /// Menyimpan lagu yang sedang diputar dari URL, agar pemutaran berikutnya langsung dari cache.
    // shortcut: lagu diunduh sekali lagi (3–5 MB); ganti dengan menyimpan data dari mpv bila kuota menjadi masalah
    fn cache_current(&self) {
        let Some((track, audio)) = self.current.as_ref().and_then(|c| Some((&c.track, c.audio.as_ref()?))) else { return };
        let (false, Some(length)) = (audio.is_file, audio.length.filter(|len| *len <= MAX_CACHED_BYTES)) else { return };
        let (cache, id, url) = (Arc::clone(&self.sources.cache), track.video_id.clone(), audio.location.clone());
        tokio::spawn(async move {
            if let Err(e) = cache.download_track(&id, &url, STREAM_USER_AGENT, length).await {
                warn!("Could not cache {}: {}", id, e);
            }
        });
    }

    fn request_radio(&mut self) {
        let wanted = self.autoplay && self.queue.repeat == RepeatMode::Off && self.queue.upcoming().count() < MIN_UPCOMING;
        if !wanted || self.radio_pending || self.radio_after > Instant::now() {
            return;
        }
        let Some(seed) = self.queue.upcoming().last().or(self.queue.current()).map(|t| t.video_id.clone()) else { return };
        self.radio_pending = true;
        let (innertube, jobs) = (self.sources.innertube.clone(), self.job_tx.clone());
        tokio::spawn(async move {
            let _ = jobs.send(Job::Radio(innertube.radio(&seed).await));
        });
    }

    fn prepare_next(&mut self) {
        let wanted = self.queue.peek_next(true).cloned();
        let wanted_id = wanted.as_ref().map(|t| &t.video_id);
        if self.next.as_ref().is_some_and(|n| Some(&n.track.video_id) != wanted_id) {
            // Antrean berubah setelah lagu berikutnya disiapkan.
            if self.next.take().is_some_and(|n| n.entry.is_some()) {
                self.player.drop_appended();
            }
        }
        let Some(track) = wanted else { return };
        if self.next.is_some() || self.preparing.is_some() || self.prepare_after > Instant::now() {
            return;
        }
        self.preparing = Some(track.video_id.clone());
        let (sources, jobs) = (self.sources.clone(), self.job_tx.clone());
        tokio::spawn(async move {
            let result = sources.prepare(&track, MAX_CACHED_BYTES).await;
            let _ = jobs.send(Job::Prepared(track.video_id, result));
        });
    }

    fn append_next(&mut self) {
        let Some(next) = self.next.as_ref().filter(|n| n.entry.is_none()) else { return };
        match self.player.append(&next.audio.location, &self.filter(&next.audio)) {
            Ok(entry) => self.next.as_mut().unwrap().entry = Some(entry),
            Err(e) => warn!("{}", e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    const RATE: u32 = 44_100;

    /// WAV stereo 16-bit berisi potongan gelombang sinus 440 Hz mulai dari sampel `from`.
    fn write_sine(path: &Path, from: u32, samples: u32) {
        let mut out = Vec::new();
        let bytes = samples * 4;
        out.extend(b"RIFF");
        out.extend((36 + bytes).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(2u16.to_le_bytes());
        out.extend(RATE.to_le_bytes());
        out.extend((RATE * 4).to_le_bytes());
        out.extend(4u16.to_le_bytes());
        out.extend(16u16.to_le_bytes());
        out.extend(b"data");
        out.extend(bytes.to_le_bytes());
        for i in from..from + samples {
            let v = ((i as f64 * 440.0 * std::f64::consts::TAU / RATE as f64).sin() * 8000.0) as i16;
            out.extend(v.to_le_bytes());
            out.extend(v.to_le_bytes());
        }
        std::fs::write(path, out).unwrap();
    }

    fn read_left(path: &Path) -> Vec<f64> {
        let bytes = std::fs::read(path).unwrap();
        let data = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
        bytes[data..].as_chunks::<4>().0.iter().map(|f| i16::from_le_bytes([f[0], f[1]]) as f64).collect()
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("reftune-{}-{}", name, std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn option(name: &str, value: &str) -> (String, String) {
        (name.to_string(), value.to_string())
    }

    fn wait_for_end(events: &mut mpsc::UnboundedReceiver<PlayerEvent>, entry: EntryId) {
        while events.blocking_recv().expect("mpv berhenti") != (PlayerEvent::Ended { entry, error: None }) {}
    }

    #[test]
    fn songs_join_without_a_gap_and_each_keeps_its_own_gain() {
        let dir = temp("gapless");
        let (a, b, out) = (dir.join("a.wav"), dir.join("b.wav"), dir.join("out.wav"));
        // Satu gelombang dipotong dua: sambungan yang benar menghasilkan gelombang utuh.
        let half = RATE * 30;
        write_sine(&a, 0, half);
        write_sine(&b, half, half);
        let options = [option("ao", "pcm"), option("ao-pcm-file", out.to_str().unwrap()), option("audio-format", "s16")];
        let (player, mut events) = Player::new("test", &options).unwrap();
        player.load(a.to_str().unwrap(), "", 0).unwrap();
        let entry = player.append(b.to_str().unwrap(), &audio_filter(-6.0, &[0.0; 10])).unwrap();
        wait_for_end(&mut events, entry);
        drop(player);

        let samples = read_left(&out);
        assert_eq!(samples.len(), 2 * half as usize, "tidak ada sampel yang hilang atau ditambah");
        for (i, value) in samples.iter().enumerate() {
            let gain = if i < half as usize { 1.0 } else { 10f64.powf(-6.0 / 20.0) };
            let expected = (i as f64 * 440.0 * std::f64::consts::TAU / RATE as f64).sin() * 8000.0 * gain;
            assert!((value - expected).abs() < 4.0, "sampel {i}: {value} seharusnya {expected}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn equalizer_changes_only_its_band() {
        let dir = temp("eq");
        let input = dir.join("in.wav");
        write_sine(&input, 0, RATE * 5);
        let level = |band: usize| {
            let out = dir.join(format!("out{band}.wav"));
            let options = [option("ao", "pcm"), option("ao-pcm-file", out.to_str().unwrap()), option("audio-format", "s16")];
            let (player, mut events) = Player::new("test", &options).unwrap();
            let mut bands = [0.0; 10];
            bands[band] = 6.0;
            let entry = player.load(input.to_str().unwrap(), &audio_filter(0.0, &bands), 0).unwrap();
            wait_for_end(&mut events, entry);
            drop(player);
            let samples = read_left(&out);
            let middle = &samples[RATE as usize..RATE as usize * 4];
            let rms = (middle.iter().map(|v| v * v).sum::<f64>() / middle.len() as f64).sqrt();
            20.0 * (rms / (8000.0 / 2f64.sqrt())).log10()
        };
        let (near, far) = (level(4), level(9)); // 500 Hz dan 16 kHz terhadap nada 440 Hz
        assert!(near > 4.0, "500 Hz: {near:.2} dB");
        assert!(far.abs() < 0.2, "16 kHz: {far:.2} dB");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn queue_plays_through_from_cache_and_records_listening() {
        let dir = temp("engine");
        let db = Database::in_memory().unwrap();
        let cache = Arc::new(CacheManager::at(&dir, db.clone()).unwrap());
        for id in ["a", "b", "c"] {
            write_sine(&dir.join("tracks").join(format!("{id}.m4a")), 0, RATE * 3);
        }
        let options = EngineOptions { mpv: vec![option("ao", "null")] };
        let engine = Engine::start(InnerTubeClient::with_locale("ID", "id"), db.clone(), cache, options).unwrap();
        let mut events = engine.subscribe();
        engine.send(EngineCommand::SetAutoplay(false));
        engine.send(EngineCommand::Play { tracks: ["a", "b", "c"].map(Track::placeholder).to_vec(), start: 0 });

        let mut log = Vec::new();
        let run = async {
            loop {
                match events.recv().await.unwrap() {
                    EngineEvent::TrackStarted { track, source } => {
                        log.push(format!("+{}", track.video_id));
                        assert_eq!(source, "cache");
                    }
                    EngineEvent::TrackFinished { track, heard_ms, completed } => {
                        log.push(format!("-{}", track.video_id));
                        assert!(completed && (2000..=3300).contains(&heard_ms), "{}: {heard_ms} ms", track.video_id);
                    }
                    EngineEvent::Stopped { reason } => break assert_eq!(reason, None),
                    other => panic!("{other:?}"),
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(30), run).await.expect("antrean tidak selesai");
        assert_eq!(log.join(" "), "+a -a +b -b +c -c");
        assert_eq!(engine.status().state, PlaybackState::Stopped);
        engine.shutdown().await;
        assert_eq!(HistoryRepository::new(&db).get_recent(10).unwrap().len(), 3);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// YouTube tiruan. URL pertama putus di tengah lagu lalu ditolak; URL berikutnya utuh.
    /// Mengembalikan alamat dan jumlah permintaan `player`.
    fn fake_youtube(audio: Vec<u8>, bot_checks: usize) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (players, cut) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (counter, base, audio) = (players.clone(), origin.clone(), Arc::new(audio));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (mut stream, counter, cut, base, audio) = (stream.unwrap(), counter.clone(), cut.clone(), base.clone(), audio.clone());
                std::thread::spawn(move || {
                    let mut request = [0; 8192];
                    let n = stream.read(&mut request).unwrap_or(0);
                    let request = String::from_utf8_lossy(&request[..n]).to_string();
                    let mut reply = |status: &str, headers: String, length: usize, body: &[u8]| {
                        let head = format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\n{headers}Connection: close\r\n\r\n");
                        let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body));
                    };
                    if request.starts_with("GET / ") {
                        let body = br#"{"VISITOR_DATA":"tamu"}"#;
                        reply("200 OK", String::new(), body.len(), body);
                    } else if request.contains("/player") {
                        let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
                        let body = if n <= bot_checks {
                            r#"{"playabilityStatus":{"status":"UNPLAYABLE","reason":"Sign in to confirm you're not a bot"}}"#.to_string()
                        } else {
                            format!(
                                r#"{{"playabilityStatus":{{"status":"OK"}},"videoDetails":{{"title":"T","lengthSeconds":"14"}},"streamingData":{{"adaptiveFormats":[{{"itag":140,"mimeType":"audio/mp4; codecs=mp4a","contentLength":"{}","url":"{base}/audio/{n}"}}]}}}}"#,
                                audio.len()
                            )
                        };
                        reply("200 OK", String::new(), body.len(), body.as_bytes());
                    } else {
                        let range = request.to_lowercase().split("bytes=").nth(1).and_then(|r| r.lines().next().map(str::to_string)).unwrap_or("0-".into());
                        let (start, end) = range.trim().split_once('-').unwrap();
                        let start: usize = start.parse().unwrap();
                        let end = end.parse().map_or(audio.len(), |e: usize| e + 1);
                        let first = request.contains("/audio/1 ");
                        if first && cut.fetch_add(1, Ordering::SeqCst) > 0 {
                            return reply("403 Forbidden", String::new(), 0, b"");
                        }
                        let send = if first { audio.len() / 2 } else { end };
                        let headers = format!("Accept-Ranges: bytes\r\nContent-Range: bytes {start}-{}/{}\r\n", end - 1, audio.len());
                        reply("206 Partial Content", headers, end - start, &audio[start..send]);
                    }
                });
            }
        });
        (origin, players)
    }

    async fn play_against(origin: &str, dir: &Path) -> (Vec<EngineEvent>, Option<Track>) {
        let db = Database::in_memory().unwrap();
        let cache = Arc::new(CacheManager::at(dir, db.clone()).unwrap());
        let options = EngineOptions { mpv: vec![option("ao", "null")] };
        let innertube = InnerTubeClient::with_locale("ID", "id").with_origin(origin);
        let engine = Engine::start(innertube, db.clone(), cache, options).unwrap();
        let mut events = engine.subscribe();
        engine.send(EngineCommand::SetAutoplay(false));
        engine.send(EngineCommand::Play { tracks: vec![Track::placeholder("a")], start: 0 });
        let mut seen = Vec::new();
        let run = async {
            loop {
                let event = events.recv().await.unwrap();
                let stop = matches!(event, EngineEvent::Stopped { .. });
                seen.push(event);
                if stop {
                    break;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(50), run).await.expect("pemutaran tidak selesai");
        engine.shutdown().await;
        (seen, TrackRepository::new(&db).get("a").unwrap())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn broken_stream_continues_from_the_same_position() {
        let dir = temp("recovery");
        let wav = dir.join("a.wav");
        write_sine(&wav, 0, RATE * 14);
        let (origin, players) = fake_youtube(std::fs::read(&wav).unwrap(), 0);
        let (events, track) = play_against(&origin, &dir).await;
        assert_eq!(events.iter().filter(|e| matches!(e, EngineEvent::TrackStarted { .. })).count(), 1, "{events:?}");
        assert!(events.iter().any(|e| matches!(e, EngineEvent::Retrying { .. })), "{events:?}");
        let heard = events.iter().find_map(|e| match e {
            EngineEvent::TrackFinished { heard_ms, completed: true, .. } => Some(*heard_ms),
            _ => None,
        });
        // Mengulang dari awal akan menghasilkan sekitar 21 detik.
        assert!(heard.is_some_and(|ms| (12_000..=15_500).contains(&ms)), "{events:?}");
        assert_eq!(players.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(track.unwrap().title, "T");
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn bot_checks(events: &[EngineEvent]) -> Vec<Option<u64>> {
        events.iter().filter_map(|e| if let EngineEvent::BotCheck { retry_secs } = e { Some(*retry_secs) } else { None }).collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_passing_bot_check_does_not_stop_the_music() {
        let dir = temp("bot-pass");
        let wav = dir.join("a.wav");
        write_sine(&wav, 0, RATE * 2);
        let (origin, players) = fake_youtube(std::fs::read(&wav).unwrap(), 2);
        let (events, _) = play_against(&origin, &dir).await;
        assert_eq!(bot_checks(&events), [Some(1), Some(1)]);
        assert!(events.iter().any(|e| matches!(e, EngineEvent::TrackFinished { completed: true, .. })), "{events:?}");
        assert_eq!(players.load(std::sync::atomic::Ordering::SeqCst), 3);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_lasting_bot_check_stops_after_two_more_tries() {
        let dir = temp("bot");
        let (origin, players) = fake_youtube(Vec::new(), usize::MAX);
        let (events, _) = play_against(&origin, &dir).await;
        assert_eq!(bot_checks(&events), [Some(1), Some(1), None]);
        assert!(matches!(events.last(), Some(EngineEvent::Stopped { reason: None })), "{events:?}");
        assert_eq!(players.load(std::sync::atomic::Ordering::SeqCst), 3);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn another_song_cancels_the_wait_and_the_visitor_is_kept() {
        let dir = temp("bot-next");
        let db = Database::in_memory().unwrap();
        let cache = Arc::new(CacheManager::at(&dir, db.clone()).unwrap());
        write_sine(&dir.join("tracks").join("b.m4a"), 0, RATE * 3);
        let (origin, players) = fake_youtube(Vec::new(), usize::MAX);
        let options = EngineOptions { mpv: vec![option("ao", "null")] };
        let innertube = InnerTubeClient::with_locale("ID", "id").with_origin(&origin);
        let engine = Engine::start(innertube, db.clone(), cache, options).unwrap();
        let mut events = engine.subscribe();
        engine.send(EngineCommand::SetAutoplay(false));
        engine.send(EngineCommand::Play { tracks: ["a", "b"].map(Track::placeholder).to_vec(), start: 0 });
        let mut seen = Vec::new();
        let run = async {
            loop {
                match events.recv().await.unwrap() {
                    EngineEvent::BotCheck { .. } => engine.send(EngineCommand::Next),
                    EngineEvent::TrackStarted { track, .. } => seen.push(track.video_id),
                    EngineEvent::Stopped { .. } => break,
                    _ => {}
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(20), run).await.expect("pemutaran tidak selesai");
        assert_eq!((seen, players.load(std::sync::atomic::Ordering::SeqCst)), (vec!["b".to_string()], 1));
        engine.shutdown().await;
        assert_eq!(saved_visitor(&db).as_deref(), Some("tamu"));
        db.set_setting(VISITOR_SETTING, &format!("{} lama", unix_now() - VISITOR_AGE_SECS)).unwrap();
        assert_eq!(saved_visitor(&db), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
