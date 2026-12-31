use anyhow::Result;
use clap::{Parser, Subcommand};
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use reftune_core::{PlaybackState, Track};
use reftune_innertube::{InnerTubeClient, LibraryKind, LyricsService};
use reftune_player::{Engine, EngineCommand, EngineEvent, EngineOptions};
use reftune_storage::{CacheManager, Database, HistoryRepository, PlaylistRepository, TrackRepository};
use std::io::{stdout, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tracing::Level;
use tracing_subscriber::FmtSubscriber;

#[derive(Parser)]
#[command(name = "reftune-cli")]
#[command(about = "RefTune Native Rust Desktop Music Client - Headless Test Runner", long_about = None)]
struct Cli {
    /// Use a separate library and cache folder instead of the app's own
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Search tracks on YouTube Music
    Search {
        /// Search keyword
        query: String,
    },
    /// Play a track by video ID or search query
    Play {
        /// YouTube video ID or search keyword
        query: String,
        /// Maximum seconds to play before auto-exiting (useful for tests)
        #[arg(long)]
        timeout: Option<u64>,
    },
    /// Show an album by browse ID (MPREb_...)
    Album { id: String },
    /// Show an artist by browse ID (UC...)
    Artist { id: String },
    /// Show a YouTube Music playlist by ID
    Playlist { id: String },
    /// Play many songs in a row through the radio and report failures
    Soak {
        /// Video ID that seeds the radio
        seed: String,
        #[arg(long, default_value_t = 60)]
        count: usize,
        /// Jump close to the end after this many seconds; omit to play songs in full
        #[arg(long)]
        listen: Option<u64>,
    },
    /// Fetch synced/plain lyrics for a song
    Lyrics {
        /// Track title
        title: String,
        /// Artist name
        artist: String,
    },
    /// Toggle like status for a track by video ID
    Like {
        /// Video ID
        video_id: String,
    },
    /// Display local library and liked tracks
    Library,
    /// List playlists
    Playlists,
    /// Sign in to YouTube Music and keep the session, encrypted, in the data folder
    #[cfg(windows)]
    Login,
    /// Check that the saved session still works; prints counts only
    #[cfg(windows)]
    Account,
}

#[cfg(windows)]
fn account_file(data_dir: &Option<PathBuf>) -> PathBuf {
    data_dir.clone().unwrap_or_else(Database::default_dir).join("account.bin")
}

#[cfg(windows)]
async fn check_account(api: &InnerTubeClient) -> Result<()> {
    api.profile().await?;
    println!("Account: ok");
    println!("Playlists: {}", api.library(LibraryKind::Playlists).await?.len());
    println!("Liked songs: {}", api.account_playlist("LM").await?.tracks.len());
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let subscriber = FmtSubscriber::builder()
        .with_max_level(Level::INFO)
        .finish();
    let _ = tracing::subscriber::set_global_default(subscriber);

    let cli = Cli::parse();
    let innertube = InnerTubeClient::new();
    let lyrics_service = LyricsService::new();
    let (db, cache) = match &cli.data_dir {
        Some(dir) => {
            let db = Database::open(dir.join("library.db"))?;
            (db.clone(), CacheManager::at(dir, db)?)
        }
        None => {
            let db = Database::open_default()?;
            (db.clone(), CacheManager::new()?.with_database(db))
        }
    };
    let options = EngineOptions::default();
    let track_repo = TrackRepository::new(&db);
    let playlist_repo = PlaylistRepository::new(&db);
    let history_repo = HistoryRepository::new(&db);

    match cli.command {
        #[cfg(windows)]
        Commands::Login => {
            let Some(cookies) = tokio::task::spawn_blocking(reftune_os::sign_in).await?? else {
                println!("Sign-in was cancelled.");
                return Ok(());
            };
            innertube.set_account(Some(&cookies))?;
            reftune_os::save_secret(&account_file(&cli.data_dir), &cookies)?;
            println!("Signed in.");
            check_account(&innertube).await?;
        }
        #[cfg(windows)]
        Commands::Account => {
            let Some(cookies) = reftune_os::load_secret(&account_file(&cli.data_dir)) else {
                println!("Not signed in.");
                return Ok(());
            };
            innertube.set_account(Some(&cookies))?;
            check_account(&innertube).await?;
        }
        Commands::Search { query } => {
            println!("🔍 Searching YouTube Music for: \"{}\"...", query);
            let tracks = innertube.search_songs(&query).await?;
            if tracks.is_empty() {
                println!("No tracks found.");
                return Ok(());
            }

            println!("\nFound {} tracks:", tracks.len());
            println!("{:-<75}", "");
            print_tracks(&tracks[..tracks.len().min(10)]);
            println!("{:-<75}", "");
            println!("💡 To play: cargo run -p reftune-cli -- play <video_id>");
        }
        Commands::Play { query, timeout } => {
            let track = if query.len() == 11 && !query.contains(' ') {
                if let Ok(Some(cached_track)) = track_repo.get(&query) {
                    cached_track
                } else {
                    Track::placeholder(&query)
                }
            } else {
                println!("🔍 Searching for: \"{}\"...", query);
                let tracks = innertube.search_songs(&query).await?;
                if tracks.is_empty() {
                    println!("No tracks found for query: {}", query);
                    return Ok(());
                }
                tracks.into_iter().next().unwrap()
            };

            println!("🎵 Track Selected: {} - {}", track.title, track.artist_name);

            // Fetch lyrics in background
            let track_title = track.title.clone();
            let artist_name = track.artist_name.clone();
            let dur_ms = track.duration_ms;
            let vid = track.video_id.clone();
            tokio::spawn(async move {
                if let Ok(lyrics) = lyrics_service
                    .get_lyrics(&vid, &track_title, &artist_name, dur_ms, None)
                    .await
                {
                    println!(
                        "\n📝 [Lyrics Available] {} lines (Synced: {}) from {}",
                        lyrics.lines.len(),
                        lyrics.is_synced,
                        lyrics.provider
                    );
                }
            });

            let engine = Engine::start(innertube, db, cache.into(), options)?;
            let mut events = engine.subscribe();
            engine.send(EngineCommand::Play { tracks: vec![track], start: 0 });

            println!("\n▶️  [Space]=Pause/Play  [n/p]=Next/Previous  [←/→]=Seek 5s  [↑/↓]=Volume  [q]=Quit\n");

            let is_raw = enable_raw_mode().is_ok();
            let mut volume = 100.0f64;
            let start_time = Instant::now();

            loop {
                if timeout.is_some_and(|limit| start_time.elapsed().as_secs() >= limit) {
                    break;
                }
                let status = engine.status();
                if is_raw && event::poll(Duration::ZERO).unwrap_or(false) {
                    if let Ok(Event::Key(key)) = event::read() {
                        if key.kind == KeyEventKind::Press {
                            match key.code {
                                KeyCode::Char('q') | KeyCode::Esc => break,
                                KeyCode::Char(' ') => {
                                    engine.send(EngineCommand::SetPaused(status.state != PlaybackState::Paused))
                                }
                                KeyCode::Char('n') => engine.send(EngineCommand::Next),
                                KeyCode::Char('p') => engine.send(EngineCommand::Previous),
                                KeyCode::Left => engine.send(EngineCommand::Seek(status.position_ms.saturating_sub(5000))),
                                KeyCode::Right => engine.send(EngineCommand::Seek(status.position_ms + 5000)),
                                KeyCode::Up | KeyCode::Down => {
                                    let step = if key.code == KeyCode::Up { 10.0 } else { -10.0 };
                                    volume = (volume + step).clamp(0.0, 100.0);
                                    engine.send(EngineCommand::SetVolume(volume));
                                }
                                _ => {}
                            }
                        }
                    }
                }

                let mut stopped = false;
                while let Ok(event) = events.try_recv() {
                    print!("\r\x1b[2K{}\r\n", describe(&event));
                    stopped |= matches!(event, EngineEvent::Stopped { .. });
                }
                if stopped {
                    break;
                }

                let state_str = match status.state {
                    PlaybackState::Playing => "▶ PLAY",
                    PlaybackState::Paused => "⏸ PAUSE",
                    PlaybackState::Buffering => "⏳ BUFFER",
                    PlaybackState::Stopped => "⏹ STOP",
                    PlaybackState::Failed(_) => "❌ ERROR",
                    PlaybackState::Idle => "💤 IDLE",
                };
                let (pos_sec, dur_sec) = (status.position_ms / 1000, status.duration_ms / 1000);
                print!(
                    "\r\x1b[2K{} [{} / {}] {} Vol: {:3.0}%",
                    state_str,
                    clock(pos_sec),
                    clock(dur_sec),
                    make_progress_bar(pos_sec, dur_sec, 24),
                    volume
                );
                let _ = stdout().flush();
                tokio::time::sleep(Duration::from_millis(100)).await;
            }

            if is_raw {
                let _ = disable_raw_mode();
            }
            engine.shutdown().await;
            println!("\nPlayback terminated cleanly.");
        }
        Commands::Album { id } => {
            let album = innertube.album(&id).await?;
            println!("💿 {} - {} ({})", album.title, album.artist_name, album.year.unwrap_or_default());
            print_tracks(&album.tracks);
        }
        Commands::Artist { id } => {
            let page = innertube.artist(&id).await?;
            println!("🎤 {} ({})", page.artist.name, page.artist.subscribers.unwrap_or_default());
            print_tracks(&page.top_songs);
            for album in page.releases {
                println!(" 💿 [{}] {} ({})", album.id, album.title, album.year.unwrap_or_default());
            }
            for related in page.related {
                println!(" 🎤 [{}] {}", related.id, related.name);
            }
        }
        Commands::Playlist { id } => {
            let playlist = innertube.playlist(&id).await?;
            println!("📂 {} ({} tracks read; YouTube says: {})", playlist.title, playlist.tracks.len(), playlist.subtitle);
            print_tracks(&playlist.tracks[..playlist.tracks.len().min(10)]);
        }
        Commands::Soak { seed, count, listen } => {
            let engine = Engine::start(innertube, db, cache.into(), options)?;
            soak(engine, &seed, count, listen).await?;
        }
        Commands::Lyrics { title, artist } => {
            println!("🔍 Fetching lyrics for \"{}\" by \"{}\"...", title, artist);
            match lyrics_service.get_lyrics("", &title, &artist, 180000, None).await {
                Ok(lyrics) => {
                    println!("\nLyrics (Provider: {}, Synced: {}):", lyrics.provider, lyrics.is_synced);
                    println!("{:-<50}", "");
                    for line in lyrics.lines {
                        if lyrics.is_synced {
                            let sec = line.timestamp_ms / 1000;
                            println!("[{:02}:{:02}] {}", sec / 60, sec % 60, line.text);
                        } else {
                            println!("{}", line.text);
                        }
                    }
                    println!("{:-<50}", "");
                }
                Err(e) => {
                    println!("Failed to retrieve lyrics: {}", e);
                }
            }
        }
        Commands::Like { video_id } => {
            let is_liked = track_repo.toggle_like(&video_id)?;
            println!(
                "{} Track '{}' {}",
                if is_liked { "❤️ Liked" } else { "🤍 Unliked" },
                video_id,
                if is_liked { "added to Liked Songs." } else { "removed from Liked Songs." }
            );
        }
        Commands::Library => {
            println!("📚 Local Library (SQLite):");
            let liked = track_repo.get_liked_tracks()?;
            println!("\n❤️ Liked Songs ({})", liked.len());
            println!("{:-<75}", "");
            for (idx, t) in liked.iter().enumerate() {
                println!(" {:2}. [{}] {:<32} | {:<20}", idx + 1, t.video_id, truncate(&t.title, 32), truncate(&t.artist_name, 20));
            }
            if liked.is_empty() {
                println!("   (No liked tracks yet. Use `cargo run -p reftune-cli -- like <video_id>`)");
            }
            println!("{:-<75}", "");

            let history = history_repo.get_recent(5)?;
            println!("\n🕒 Recently Played ({})", history.len());
            println!("{:-<75}", "");
            for (idx, t) in history.iter().enumerate() {
                println!(" {:2}. [{}] {:<32} | {:<20}", idx + 1, t.video_id, truncate(&t.title, 32), truncate(&t.artist_name, 20));
            }
            println!("{:-<75}", "");
        }
        Commands::Playlists => {
            println!("📂 Playlists (SQLite):");
            let playlists = playlist_repo.get_all()?;
            println!("{:-<60}", "");
            for p in playlists {
                println!(" • [{}] {} ({} tracks) - {}", p.id, p.name, p.track_count, p.description.unwrap_or_default());
            }
            println!("{:-<60}", "");
        }
    }

    Ok(())
}

fn clock(seconds: u64) -> String {
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

fn print_tracks(tracks: &[Track]) {
    for (idx, track) in tracks.iter().enumerate() {
        println!(
            " {:2}. [{}] {:<32} | {:<20} ({})",
            idx + 1,
            track.video_id,
            truncate(&track.title, 32),
            truncate(&track.artist_name, 20),
            clock(track.duration_ms / 1000)
        );
    }
}

fn describe(event: &EngineEvent) -> String {
    match event {
        EngineEvent::TrackStarted { track, source } => format!("▶ {} - {} [{}]", track.title, track.artist_name, source),
        EngineEvent::TrackFinished { track, heard_ms, completed } => {
            let end = if *completed { "" } else { ", not finished" };
            format!("✓ {} (heard {}{})", track.title, clock(heard_ms / 1000), end)
        }
        EngineEvent::Retrying { track, reason } => format!("↻ {}: {}", track.title, reason),
        EngineEvent::BotCheck { retry_secs: Some(secs) } => format!("🤖 YouTube asks for bot verification, trying again in {secs} s"),
        EngineEvent::BotCheck { retry_secs: None } => "🤖 YouTube still asks for bot verification".to_string(),
        EngineEvent::Skipped { track, reason } => format!("⏭ {}: {}", track.title, reason),
        EngineEvent::Stopped { reason: Some(reason) } => format!("⏹ {}", reason),
        EngineEvent::Stopped { reason: None } => "⏹ Queue finished".to_string(),
    }
}

/// Memutar `count` lagu tanpa suara dan gagal bila ada lagu yang dilewati atau berhenti.
async fn soak(engine: Engine, seed: &str, count: usize, listen: Option<u64>) -> Result<()> {
    /// Cukup jauh dari akhir agar lagu berikutnya sempat disambung tanpa jeda.
    const TAIL_MS: u64 = 25_000;
    /// Batas satu lagu tanpa kemajuan sebelum uji dianggap macet.
    const STUCK: Duration = Duration::from_secs(300);

    let begin = Instant::now();
    let mut events = engine.subscribe();
    engine.send(EngineCommand::SetVolume(0.0));
    engine.send(EngineCommand::Play { tracks: vec![Track::placeholder(seed)], start: 0 });

    let (mut finished, mut retries, mut skipped) = (0, 0, 0);
    let mut ended_at: Option<Instant> = None;
    let mut slowest_switch = Duration::ZERO;
    let mut jumped = false;
    let mut progress = (0, Instant::now());
    let failure = loop {
        match tokio::time::timeout(Duration::from_millis(250), events.recv()).await {
            Ok(Ok(event)) => {
                println!("[{} | {}/{}] {}", clock(begin.elapsed().as_secs()), finished, count, describe(&event));
                match event {
                    EngineEvent::TrackStarted { .. } => {
                        jumped = false;
                        if let Some(at) = ended_at.take() {
                            slowest_switch = slowest_switch.max(at.elapsed());
                        }
                    }
                    EngineEvent::TrackFinished { completed: true, .. } => {
                        finished += 1;
                        ended_at = Some(Instant::now());
                        if finished == count {
                            break None;
                        }
                    }
                    EngineEvent::TrackFinished { .. } => {}
                    EngineEvent::Retrying { .. } => retries += 1,
                    EngineEvent::Skipped { .. } => skipped += 1,
                    EngineEvent::BotCheck { .. } => break Some("YouTube asks for bot verification".to_string()),
                    EngineEvent::Stopped { reason } => break Some(reason.unwrap_or_else(|| "queue ran out".to_string())),
                }
            }
            Ok(Err(e)) => break Some(e.to_string()),
            Err(_) => {}
        }
        let status = engine.status();
        if status.position_ms != progress.0 {
            progress = (status.position_ms, Instant::now());
        } else if progress.1.elapsed() > STUCK {
            break Some("playback is stuck".to_string());
        }
        let tail = status.duration_ms.saturating_sub(TAIL_MS);
        if !jumped && status.position_ms < tail && listen.is_some_and(|s| status.position_ms >= s * 1000) {
            jumped = true;
            engine.send(EngineCommand::Seek(tail));
        }
    };
    engine.shutdown().await;
    println!(
        "{} of {} songs finished in {}; retries {}, skipped {}, slowest switch {:?}",
        finished, count, clock(begin.elapsed().as_secs()), retries, skipped, slowest_switch
    );
    match failure {
        Some(reason) => anyhow::bail!("stopped early: {}", reason),
        None if skipped > 0 => anyhow::bail!("{} skipped", skipped),
        None => Ok(()),
    }
}

fn truncate(s: &str, max_len: usize) -> String {
    if s.chars().count() > max_len {
        format!("{}...", s.chars().take(max_len - 3).collect::<String>())
    } else {
        s.to_string()
    }
}

fn make_progress_bar(cur: u64, total: u64, width: usize) -> String {
    if total == 0 {
        return format!("[{}]", "-".repeat(width));
    }
    let filled = ((cur as f64 / total as f64) * width as f64).round() as usize;
    let filled = filled.min(width);
    let empty = width - filled;
    format!("[{}>{}]", "=".repeat(filled.saturating_sub(1)), "-".repeat(empty))
}
