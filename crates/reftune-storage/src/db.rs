use parking_lot::Mutex;
use reftune_core::{CoreError, Result};
use rusqlite::{Connection, OptionalExtension};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::info;

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| CoreError::Storage(format!("Failed to create db dir: {}", e)))?;
        }

        let conn = Connection::open(path)
            .map_err(|e| CoreError::Storage(format!("Failed to open SQLite database: {}", e)))?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.backup_before_migration(&path.with_extension("v0.bak"))?;
        db.init_schema()?;
        Ok(db)
    }

    /// Menyalin database lama sebelum migrasi pertama. Database baru atau yang sudah dimigrasi dilewati.
    fn backup_before_migration(&self, backup: &Path) -> Result<()> {
        let conn = self.conn.lock();
        let error = |e: rusqlite::Error| CoreError::Storage(format!("Failed to back up database: {}", e));
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(error)?;
        let tables: i64 = conn.query_row("SELECT COUNT(*) FROM sqlite_master", [], |r| r.get(0)).map_err(error)?;
        if version > 0 || tables == 0 || backup.exists() {
            return Ok(());
        }
        // VACUUM INTO ikut menyalin isi WAL, tidak seperti menyalin file biasa.
        conn.execute("VACUUM INTO ?1", [backup.to_string_lossy()]).map_err(error)?;
        info!("Backed up library to {:?} before migration", backup);
        Ok(())
    }

    /// Salinan utuh ke file lain; salinan lama di sana diganti setelah yang baru selesai.
    pub fn copy_to(&self, path: &Path) -> Result<()> {
        let failed = |e: String| CoreError::Storage(format!("Failed to copy the library: {}", e));
        let fresh = path.with_extension("new");
        if fresh.exists() {
            fs::remove_file(&fresh).map_err(|e| failed(e.to_string()))?;
        }
        self.conn.lock().execute("VACUUM INTO ?1", [fresh.to_string_lossy()]).map_err(|e| failed(e.to_string()))?;
        fs::rename(&fresh, path).map_err(|e| failed(e.to_string()))
    }

    pub fn default_dir() -> PathBuf {
        directories::ProjectDirs::from("com", "RefTune", "RefTune").map_or_else(|| PathBuf::from("."), |dirs| dirs.data_local_dir().into())
    }

    pub fn open_default() -> Result<Self> {
        let db_path = Self::default_dir().join("library.db");

        info!("Opening RefTune database at: {:?}", db_path);
        Self::open(db_path)
    }

    pub fn in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()
            .map_err(|e| CoreError::Storage(format!("Failed to open in-memory SQLite: {}", e)))?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.init_schema()?;
        Ok(db)
    }

    pub fn connection(&self) -> Arc<Mutex<Connection>> {
        Arc::clone(&self.conn)
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT value FROM app_settings WHERE key = ?1",
            rusqlite::params![key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| CoreError::Storage(format!("Failed to read setting: {}", e)))
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO app_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![key, value, current_timestamp()],
        )
        .map_err(|e| CoreError::Storage(format!("Failed to save setting: {}", e)))?;
        Ok(())
    }

    fn init_schema(&self) -> Result<()> {
        let mut conn = self.conn.lock();

        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS tracks (
                video_id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                artist_name TEXT NOT NULL,
                artist_id TEXT,
                album_name TEXT,
                album_id TEXT,
                duration_ms INTEGER NOT NULL,
                thumbnail_url TEXT,
                loudness_db REAL,
                is_liked INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS playlists (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT,
                is_system INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS playlist_tracks (
                playlist_id TEXT NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
                track_id TEXT NOT NULL REFERENCES tracks(video_id) ON DELETE CASCADE,
                position INTEGER NOT NULL,
                added_at INTEGER NOT NULL,
                PRIMARY KEY (playlist_id, position)
            );

            CREATE TABLE IF NOT EXISTS play_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                track_id TEXT NOT NULL REFERENCES tracks(video_id) ON DELETE CASCADE,
                played_at INTEGER NOT NULL,
                duration_played_ms INTEGER NOT NULL,
                completed INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS audio_cache (
                video_id TEXT PRIMARY KEY,
                file_path TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                last_accessed_at INTEGER NOT NULL,
                is_pinned INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS app_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS stream_url_cache (
                video_id TEXT PRIMARY KEY,
                url TEXT NOT NULL,
                itag INTEGER NOT NULL,
                loudness_db REAL,
                expires_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS lyrics_cache (
                video_id TEXT PRIMARY KEY,
                provider TEXT,
                lyrics_json TEXT,
                fetched_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS saved_items (
                kind TEXT NOT NULL CHECK (kind IN ('album', 'artist', 'playlist')),
                browse_id TEXT NOT NULL,
                title TEXT NOT NULL,
                subtitle TEXT,
                thumbnail_url TEXT,
                saved_at INTEGER NOT NULL,
                PRIMARY KEY (kind, browse_id)
            );

            CREATE TABLE IF NOT EXISTS import_matches (
                source TEXT NOT NULL,
                source_track_id TEXT NOT NULL,
                match_json TEXT NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (source, source_track_id)
            );

            CREATE INDEX IF NOT EXISTS idx_tracks_is_liked ON tracks(is_liked);
            CREATE INDEX IF NOT EXISTS idx_playlist_tracks_playlist ON playlist_tracks(playlist_id, position);
            CREATE INDEX IF NOT EXISTS idx_play_history_played_at ON play_history(played_at DESC);
            CREATE INDEX IF NOT EXISTS idx_audio_cache_accessed ON audio_cache(last_accessed_at ASC);
            "#
        )
        .map_err(|e| CoreError::Storage(format!("Failed to execute schema migrations: {}", e)))?;
        remember_lyrics_choice(&mut conn).map_err(|e| CoreError::Storage(format!("Failed to upgrade the lyrics: {}", e)))?;
        link_to_account(&mut conn).map_err(|e| CoreError::Storage(format!("Failed to upgrade the library: {}", e)))?;

        // Seed system playlists (e.g. Liked Songs)
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        conn.execute(
            "INSERT OR IGNORE INTO playlists (id, name, description, is_system, created_at, updated_at)
             VALUES ('favorites', 'Liked Songs', 'Your favorite tracks', 1, ?1, ?1)",
            rusqlite::params![now],
        )
        .map_err(|e| CoreError::Storage(format!("Failed to seed system playlists: {}", e)))?;

        Ok(())
    }
}

/// Sumber lirik pilihan pengguna. Sumber baru ditambahkan bersamaan, jadi lagu tanpa lirik bertimestamp dicari lagi sekali.
fn remember_lyrics_choice(conn: &mut Connection) -> rusqlite::Result<()> {
    let done: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM pragma_table_info('lyrics_cache') WHERE name = 'chosen')", [], |r| r.get(0))?;
    if done {
        return Ok(());
    }
    let tx = conn.transaction()?;
    tx.execute_batch(
        "ALTER TABLE lyrics_cache ADD COLUMN chosen INTEGER NOT NULL DEFAULT 0;
         UPDATE lyrics_cache SET fetched_at = 0;",
    )?;
    tx.commit()
}

/// Versi 2: kaitan dengan akun YouTube Music.
/// `synced`: 0 hanya di perangkat, 1 datang dari akun, 2 sudah ada di perangkat sebelum tertaut.
fn link_to_account(conn: &mut Connection) -> rusqlite::Result<()> {
    // Kolomnya yang diperiksa, bukan `user_version`: RefTune 0.9 menulis ulang angka itu menjadi 1.
    let done: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM pragma_table_info('tracks') WHERE name = 'synced')", [], |r| r.get(0))?;
    if done {
        return Ok(());
    }
    let tx = conn.transaction()?;
    tx.execute_batch(
        "ALTER TABLE tracks ADD COLUMN synced INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE saved_items ADD COLUMN synced INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE playlists ADD COLUMN synced INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE playlists ADD COLUMN remote_id TEXT;
         ALTER TABLE playlist_tracks ADD COLUMN set_video_id TEXT;
         CREATE UNIQUE INDEX idx_playlists_remote ON playlists(remote_id);
         PRAGMA user_version = 2;",
    )?;
    tx.commit()
}

fn current_timestamp() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::Database;

    #[test]
    fn old_library_is_backed_up_once_and_kept_intact() {
        let dir = std::env::temp_dir().join(format!("reftune-db-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.db");
        let old = rusqlite::Connection::open(&path).unwrap();
        old.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE app_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at INTEGER NOT NULL);
             INSERT INTO app_settings VALUES ('theme_preset', 'ocean', 1);",
        )
        .unwrap();

        // Koneksi lama tetap terbuka, jadi datanya masih berada di WAL.
        for _ in 0..2 {
            let db = Database::open(&path).unwrap();
            assert_eq!(db.get_setting("theme_preset").unwrap().as_deref(), Some("ocean"));
        }
        let count = |file: &str| -> i64 {
            let conn = rusqlite::Connection::open(dir.join(file)).unwrap();
            conn.query_row("SELECT (SELECT COUNT(*) FROM app_settings) * 100 + COUNT(*) FROM sqlite_master WHERE name = 'saved_items'", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(count("library.v0.bak"), 100, "cadangan berisi data lama tanpa tabel baru");
        assert_eq!(count("library.db"), 101);

        let fresh = dir.join("fresh.db");
        drop(Database::open(&fresh).unwrap());
        assert!(!dir.join("fresh.v0.bak").exists());
        drop(old);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn settings_can_be_saved_and_loaded() {
        let db = Database::in_memory().unwrap();

        assert_eq!(db.get_setting("theme_preset").unwrap(), None);
        db.set_setting("theme_preset", "ocean").unwrap();
        assert_eq!(
            db.get_setting("theme_preset").unwrap().as_deref(),
            Some("ocean")
        );

        db.set_setting("theme_preset", "violet").unwrap();
        assert_eq!(
            db.get_setting("theme_preset").unwrap().as_deref(),
            Some("violet")
        );
    }
}
