#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account;
mod content;
mod covers;
mod i18n;
mod import;
mod logo;
mod lyrics;
mod mini;
mod page;
mod palette;
mod panel;
mod player_bar;
mod route;
mod settings;
mod shell;
mod startup;
mod store;
mod theater;
mod theme;
mod update;
mod widgets;
mod windows;

use anyhow::{bail, Context as _, Result};
use gpui_kit::assets::{icon_assets, Assets};
use gpui_kit::{AssetSource, SharedString};
use reftune_innertube::{client::detect_system_region, InnerTubeClient, LyricsService};
use reftune_player::{Engine, EngineOptions};
use reftune_storage::{CacheManager, Database};
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;

icon_assets!(
    ExtraIcons,
    [
        Bookmark, BookmarkCheck, ChartColumn, Clock, CloudOff, Disc3, Download, Expand, Fullscreen, House, Import, Keyboard, Library, Link, ListEnd, ListMusic, ListPlus,
        LogOut, MicVocal, Music, PanelLeftClose, PanelLeftOpen, Pencil, PictureInPicture2, Pin, Radio, Repeat, Repeat1, Shuffle, SkipBack, SkipForward, Trash, Upload, Volume1, Volume2,
        VolumeX
    ]
);

/// Gambar milik RefTune sendiri.
const HEART_FILLED: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M12 21 3.5 12.6A5.4 5.4 0 0 1 3.4 5a5.3 5.3 0 0 1 7.6 0l1 1.1 1-1.1a5.3 5.3 0 0 1 7.6 0 5.4 5.4 0 0 1-.1 7.6z"/></svg>"#;

struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        if path == "icons/reftune-heart-filled.svg" {
            return Ok(Some(Cow::Borrowed(HEART_FILLED)));
        }
        match ExtraIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        Assets.list(path)
    }
}

/// `--data-dir DIR` memakai folder lain, supaya pengujian tidak menyentuh koleksi pengguna.
fn data_dir() -> Result<Option<PathBuf>> {
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        None => Ok(None),
        Some(flag) if flag == "--data-dir" => Ok(Some(args.next().context("--data-dir butuh nama folder")?.into())),
        Some(other) => bail!("Pilihan tidak dikenal: {}", other.to_string_lossy()),
    }
}

fn main() -> Result<()> {
    let result = run();
    #[cfg(windows)]
    if let Err(e) = &result {
        // Tanpa ini aplikasi yang gagal dibuka tidak menampilkan apa pun.
        tracing::error!("{e:#}");
        reftune_os::show_error("RefTune", &format!("{e:#}"));
    }
    result
}

fn run() -> Result<()> {
    let custom = data_dir()?;
    let dir = custom.clone().unwrap_or_else(Database::default_dir);
    std::fs::create_dir_all(&dir).with_context(|| format!("{}", dir.display()))?;
    let Some(instance) = startup::Instance::acquire(&dir)? else { return Ok(()) };
    startup::start_log(&dir)?;
    #[cfg(windows)]
    reftune_os::announce_running();
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build()?;
    let _inside = runtime.enter();

    let (db, cache, covers) = match custom {
        Some(dir) => {
            let db = Database::open(dir.join("library.db"))?;
            (db.clone(), CacheManager::at(dir.join("cache"), db)?, dir.join("covers"))
        }
        None => {
            let db = Database::open_default()?;
            let cache = CacheManager::new()?.with_database(db.clone());
            let covers = cache.thumbnails_dir().join("covers");
            (db, cache, covers)
        }
    };
    let prefs = store::Prefs::load(&db);
    i18n::set_language(if prefs.language.is_empty() { i18n::system_language() } else { &prefs.language });
    let api = InnerTubeClient::with_locale(detect_system_region().0, i18n::language());
    let services = store::Services { api: api.clone(), db: db.clone(), cache: Arc::new(cache), lyrics: Arc::new(LyricsService::new()), dir, gate: Arc::default() };
    let engine = Engine::start(api, db, services.cache.clone(), EngineOptions::default())?;

    gpui_kit::application().with_assets(AppAssets).run(move |cx| {
        gpui_kit::init(cx);
        shell::bind_keys(cx);
        theme::apply(prefs.preset, prefs.dark, cx);
        store::apply_reduce_motion(prefs.reduce_motion, cx);
        covers::init(covers, cx);
        store::init(services, engine, prefs, cx);
        windows::open_main(instance, cx);
        windows::create_tray(cx);
        cx.activate(true);
    });
    Ok(())
}
