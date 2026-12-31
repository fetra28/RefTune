use crate::db::Database;
use parking_lot::Mutex;
use reftune_core::{CoreError, Lyrics, Playlist, Result, Track};
use rusqlite::{params, Connection, Row};
use std::sync::Arc;
use std::time::SystemTime;

pub(crate) fn current_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn row_to_track(row: &Row) -> rusqlite::Result<Track> {
    Ok(Track {
        video_id: row.get(0)?,
        title: row.get(1)?,
        artist_name: row.get(2)?,
        artist_id: row.get(3)?,
        album_name: row.get(4)?,
        album_id: row.get(5)?,
        duration_ms: row.get::<_, i64>(6)? as u64,
        thumbnail_url: row.get(7)?,
        loudness_db: row.get(8)?,
        is_liked: row.get::<_, i32>(9)? != 0,
    })
}

/// Playlist sistem "favorites" selalu berisi lagu yang disukai.
pub(crate) fn mirror_favorites(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM playlist_tracks WHERE playlist_id = 'favorites' AND track_id NOT IN (SELECT video_id FROM tracks WHERE is_liked = 1)",
        [],
    )?;
    conn.execute(
        "INSERT INTO playlist_tracks (playlist_id, track_id, position, added_at)
         SELECT 'favorites', video_id,
                (SELECT COALESCE(MAX(position), -1) FROM playlist_tracks WHERE playlist_id = 'favorites') + ROW_NUMBER() OVER (ORDER BY updated_at),
                updated_at
         FROM tracks WHERE is_liked = 1 AND video_id NOT IN (SELECT track_id FROM playlist_tracks WHERE playlist_id = 'favorites')",
        [],
    )?;
    Ok(())
}

pub struct TrackRepository {
    conn: Arc<Mutex<Connection>>,
}

impl TrackRepository {
    pub fn new(db: &Database) -> Self {
        Self {
            conn: db.connection(),
        }
    }

    pub fn upsert(&self, track: &Track) -> Result<()> {
        let conn = self.conn.lock();
        let now = current_timestamp();

        conn.execute(
            r#"
            INSERT INTO tracks (
                video_id, title, artist_name, artist_id, album_name, album_id,
                duration_ms, thumbnail_url, loudness_db, is_liked, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)
            ON CONFLICT(video_id) DO UPDATE SET
                title = excluded.title,
                artist_name = excluded.artist_name,
                artist_id = COALESCE(excluded.artist_id, tracks.artist_id),
                album_name = COALESCE(excluded.album_name, tracks.album_name),
                album_id = COALESCE(excluded.album_id, tracks.album_id),
                duration_ms = CASE WHEN excluded.duration_ms > 0 THEN excluded.duration_ms ELSE tracks.duration_ms END,
                thumbnail_url = COALESCE(excluded.thumbnail_url, tracks.thumbnail_url),
                loudness_db = COALESCE(excluded.loudness_db, tracks.loudness_db),
                updated_at = excluded.updated_at
            "#,
            params![
                track.video_id,
                track.title,
                track.artist_name,
                track.artist_id,
                track.album_name,
                track.album_id,
                track.duration_ms as i64,
                track.thumbnail_url,
                track.loudness_db,
                if track.is_liked { 1 } else { 0 },
                now
            ],
        )
        .map_err(|e| CoreError::Storage(format!("Failed to upsert track: {}", e)))?;

        Ok(())
    }

    pub fn update_duration(&self, video_id: &str, duration_ms: u64) -> Result<()> {
        if duration_ms == 0 {
            return Ok(());
        }
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE tracks SET duration_ms = ?1, updated_at = ?2 WHERE video_id = ?3 AND (duration_ms = 0 OR duration_ms IS NULL)",
            params![duration_ms as i64, current_timestamp(), video_id],
        )
        .map_err(|e| CoreError::Storage(format!("Failed to update track duration: {}", e)))?;
        Ok(())
    }

    pub fn get(&self, video_id: &str) -> Result<Option<Track>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT video_id, title, artist_name, artist_id, album_name, album_id,
                        duration_ms, thumbnail_url, loudness_db, is_liked
                 FROM tracks WHERE video_id = ?1",
            )
            .map_err(|e| CoreError::Storage(format!("Prepare failed: {}", e)))?;

        let mut rows = stmt
            .query(params![video_id])
            .map_err(|e| CoreError::Storage(format!("Query failed: {}", e)))?;

        if let Some(row) = rows.next().map_err(|e| CoreError::Storage(e.to_string()))? {
            Ok(Some(row_to_track(row).map_err(|e| CoreError::Storage(e.to_string()))?))
        } else {
            Ok(None)
        }
    }

    pub fn is_liked(&self, video_id: &str) -> bool {
        let conn = self.conn.lock();
        conn.query_row("SELECT is_liked FROM tracks WHERE video_id = ?1", [video_id], |r| r.get(0)).unwrap_or(false)
    }

    /// Mengembalikan keadaan barunya.
    pub fn toggle_like(&self, video_id: &str) -> Result<bool> {
        let liked = !self.is_liked(video_id);
        self.set_liked(video_id, liked, false)?;
        Ok(liked)
    }

    /// `synced`: keadaan ini sudah sama dengan akun.
    pub fn set_liked(&self, video_id: &str, liked: bool, synced: bool) -> Result<()> {
        let error = |e: rusqlite::Error| CoreError::Storage(format!("Failed to save like: {}", e));
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(error)?;
        tx.execute(
            "INSERT INTO tracks (video_id, title, artist_name, duration_ms, is_liked, synced, created_at, updated_at)
             VALUES (?1, ?1, 'Unknown Artist', 0, ?2, ?3, ?4, ?4)
             ON CONFLICT(video_id) DO UPDATE SET is_liked = excluded.is_liked, synced = excluded.synced, updated_at = excluded.updated_at",
            params![video_id, liked, liked && synced, current_timestamp()],
        )
        .map_err(error)?;
        mirror_favorites(&tx).map_err(error)?;
        tx.commit().map_err(error)
    }

    pub fn get_liked_tracks(&self) -> Result<Vec<Track>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT video_id, title, artist_name, artist_id, album_name, album_id,
                        duration_ms, thumbnail_url, loudness_db, is_liked
                 FROM tracks WHERE is_liked = 1 ORDER BY updated_at DESC",
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let track_iter = stmt
            .query_map([], row_to_track)
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let mut tracks = Vec::new();
        for t in track_iter {
            tracks.push(t.map_err(|e| CoreError::Storage(e.to_string()))?);
        }
        Ok(tracks)
    }

    pub fn search(&self, query: &str) -> Result<Vec<Track>> {
        let conn = self.conn.lock();
        let pattern = format!("%{}%", query);

        let mut stmt = conn
            .prepare(
                "SELECT video_id, title, artist_name, artist_id, album_name, album_id,
                        duration_ms, thumbnail_url, loudness_db, is_liked
                 FROM tracks
                 WHERE title LIKE ?1 OR artist_name LIKE ?1 OR album_name LIKE ?1
                 ORDER BY updated_at DESC LIMIT 50",
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let track_iter = stmt
            .query_map(params![pattern], row_to_track)
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let mut tracks = Vec::new();
        for t in track_iter {
            tracks.push(t.map_err(|e| CoreError::Storage(e.to_string()))?);
        }
        Ok(tracks)
    }
}

pub struct PlaylistRepository {
    conn: Arc<Mutex<Connection>>,
}

impl PlaylistRepository {
    pub fn new(db: &Database) -> Self {
        Self {
            conn: db.connection(),
        }
    }

    pub fn create(&self, name: &str, description: Option<&str>) -> Result<Playlist> {
        let conn = self.conn.lock();
        let now = current_timestamp();
        // Nanodetik: dua playlist yang dibuat dalam detik yang sama tetap berbeda.
        let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let id = format!("pl_{}", nanos);

        conn.execute(
            "INSERT INTO playlists (id, name, description, is_system, created_at, updated_at)
             VALUES (?1, ?2, ?3, 0, ?4, ?4)",
            params![id, name, description, now],
        )
        .map_err(|e| CoreError::Storage(format!("Failed to create playlist: {}", e)))?;

        Ok(Playlist {
            id,
            name: name.to_string(),
            description: description.map(|d| d.to_string()),
            cover_path: None,
            remote_playlist_id: None,
            track_count: 0,
        })
    }

    pub fn get_all(&self) -> Result<Vec<Playlist>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT p.id, p.name, p.description, COUNT(pt.track_id) as track_count,
                        (SELECT t.thumbnail_url FROM playlist_tracks c JOIN tracks t ON t.video_id = c.track_id
                         WHERE c.playlist_id = p.id AND t.thumbnail_url IS NOT NULL ORDER BY c.position LIMIT 1),
                        p.remote_id
                 FROM playlists p
                 LEFT JOIN playlist_tracks pt ON p.id = pt.playlist_id
                 GROUP BY p.id
                 ORDER BY p.is_system DESC, p.created_at ASC",
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let playlist_iter = stmt
            .query_map([], |row| {
                Ok(Playlist {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    description: row.get(2)?,
                    cover_path: row.get(4)?,
                    remote_playlist_id: row.get(5)?,
                    track_count: row.get::<_, i64>(3)? as usize,
                })
            })
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let mut list = Vec::new();
        for p in playlist_iter {
            list.push(p.map_err(|e| CoreError::Storage(e.to_string()))?);
        }
        Ok(list)
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE playlists SET name = ?1, updated_at = ?2 WHERE id = ?3 AND is_system = 0",
            params![name, current_timestamp(), id],
        )
        .map_err(|e| CoreError::Storage(format!("Failed to rename playlist: {}", e)))?;
        Ok(())
    }

    /// Memindahkan lagu ke urutan lain (indeks mulai dari 0).
    pub fn move_track(&self, playlist_id: &str, from: usize, to: usize) -> Result<()> {
        let error = |e: rusqlite::Error| CoreError::Storage(format!("Failed to reorder playlist: {}", e));
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(error)?;
        let mut rows: Vec<(String, i64, Option<String>)> = {
            let mut stmt = tx
                .prepare("SELECT track_id, added_at, set_video_id FROM playlist_tracks WHERE playlist_id = ?1 ORDER BY position")
                .map_err(error)?;
            let rows = stmt.query_map([playlist_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(error)?;
            rows.collect::<rusqlite::Result<_>>().map_err(error)?
        };
        if from >= rows.len() || to >= rows.len() {
            return Ok(());
        }
        let row = rows.remove(from);
        rows.insert(to, row);
        // Posisi adalah bagian dari primary key, jadi semua baris ditulis ulang dalam satu transaksi.
        tx.execute("DELETE FROM playlist_tracks WHERE playlist_id = ?1", [playlist_id]).map_err(error)?;
        for (position, (track_id, added_at, set_id)) in rows.iter().enumerate() {
            tx.execute(
                "INSERT INTO playlist_tracks (playlist_id, track_id, position, added_at, set_video_id) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![playlist_id, track_id, position as i64, added_at, set_id],
            )
            .map_err(error)?;
        }
        tx.commit().map_err(error)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock();
        let is_system: i32 = conn
            .query_row(
                "SELECT is_system FROM playlists WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap_or(0);

        if is_system != 0 {
            return Err(CoreError::Storage("Cannot delete system playlist".to_string()));
        }

        conn.execute("DELETE FROM playlists WHERE id = ?1", params![id])
            .map_err(|e| CoreError::Storage(format!("Failed to delete playlist: {}", e)))?;
        Ok(())
    }

    pub fn add_track(&self, playlist_id: &str, track: &Track) -> Result<()> {
        // Ensure track is in the tracks table first
        let track_repo = TrackRepository {
            conn: Arc::clone(&self.conn),
        };
        track_repo.upsert(track)?;

        let conn = self.conn.lock();
        let now = current_timestamp();

        let count: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(position) + 1, 0) FROM playlist_tracks WHERE playlist_id = ?1",
                params![playlist_id],
                |r| r.get(0),
            )
            .unwrap_or(0);

        // Lagu yang sudah ada di playlist tidak ditambahkan dua kali.
        conn.execute(
            "INSERT INTO playlist_tracks (playlist_id, track_id, position, added_at)
             SELECT ?1, ?2, ?3, ?4
             WHERE NOT EXISTS (SELECT 1 FROM playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2)",
            params![playlist_id, track.video_id, count as i32, now],
        )
        .map_err(|e| CoreError::Storage(format!("Failed to add track to playlist: {}", e)))?;

        Ok(())
    }

    pub fn remove_track(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2",
            params![playlist_id, track_id],
        )
        .map_err(|e| CoreError::Storage(format!("Failed to remove track: {}", e)))?;
        Ok(())
    }

    pub fn get_tracks(&self, playlist_id: &str) -> Result<Vec<Track>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT t.video_id, t.title, t.artist_name, t.artist_id, t.album_name, t.album_id,
                        t.duration_ms, t.thumbnail_url, t.loudness_db, t.is_liked
                 FROM playlist_tracks pt
                 JOIN tracks t ON pt.track_id = t.video_id
                 WHERE pt.playlist_id = ?1
                 ORDER BY pt.position ASC",
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let track_iter = stmt
            .query_map(params![playlist_id], row_to_track)
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let mut tracks = Vec::new();
        for t in track_iter {
            tracks.push(t.map_err(|e| CoreError::Storage(e.to_string()))?);
        }
        Ok(tracks)
    }
}

pub struct HistoryRepository {
    conn: Arc<Mutex<Connection>>,
}

impl HistoryRepository {
    pub fn new(db: &Database) -> Self {
        Self {
            conn: db.connection(),
        }
    }

    pub fn record_play(&self, track_id: &str, duration_played_ms: u64, completed: bool) -> Result<()> {
        let conn = self.conn.lock();
        let now = current_timestamp();

        conn.execute(
            "INSERT INTO play_history (track_id, played_at, duration_played_ms, completed)
             VALUES (?1, ?2, ?3, ?4)",
            params![track_id, now, duration_played_ms as i64, if completed { 1 } else { 0 }],
        )
        .map_err(|e| CoreError::Storage(format!("Failed to record play history: {}", e)))?;

        Ok(())
    }

    pub fn get_recent(&self, limit: usize) -> Result<Vec<Track>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT t.video_id, t.title, t.artist_name, t.artist_id, t.album_name, t.album_id,
                        t.duration_ms, t.thumbnail_url, t.loudness_db, t.is_liked
                 FROM play_history h
                 JOIN tracks t ON h.track_id = t.video_id
                 ORDER BY h.played_at DESC
                 LIMIT ?1",
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let track_iter = stmt
            .query_map(params![limit as i64], row_to_track)
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let mut tracks = Vec::new();
        for t in track_iter {
            tracks.push(t.map_err(|e| CoreError::Storage(e.to_string()))?);
        }
        Ok(tracks)
    }
}

/// Ringkasan waktu dengar dalam satu rentang waktu.
#[derive(Debug, Clone, Default)]
pub struct ListeningStats {
    pub listened_ms: u64,
    pub plays: u64,
    pub tracks: Vec<(Track, u64)>,
    /// (nama, jumlah putar)
    pub artists: Vec<(String, u64)>,
    pub albums: Vec<(String, u64)>,
}

impl HistoryRepository {
    /// Riwayat terbaru lebih dulu: berapa hari yang lalu dan tanggalnya, menurut zona waktu perangkat.
    pub fn entries(&self, limit: usize) -> Result<Vec<(i64, String, Track)>> {
        let error = |e: rusqlite::Error| CoreError::Storage(format!("Failed to read history: {}", e));
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT t.video_id, t.title, t.artist_name, t.artist_id, t.album_name, t.album_id,
                        t.duration_ms, t.thumbnail_url, t.loudness_db, t.is_liked,
                        date(h.played_at, 'unixepoch', 'localtime') AS day,
                        CAST(julianday(date('now', 'localtime')) - julianday(date(h.played_at, 'unixepoch', 'localtime')) AS INTEGER)
                 FROM play_history h JOIN tracks t ON h.track_id = t.video_id
                 ORDER BY h.played_at DESC, h.id DESC LIMIT ?1",
            )
            .map_err(error)?;
        let rows = stmt.query_map([limit as i64], |r| Ok((r.get(11)?, r.get(10)?, row_to_track(r)?))).map_err(error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(error)
    }

    /// Statistik sejak `since` (detik Unix). Pemutaran lama tanpa durasi dengar tidak dihitung.
    pub fn stats(&self, since: i64) -> Result<ListeningStats> {
        const COUNTED: &str = "h.played_at >= ?1 AND (h.duration_played_ms >= 30000 OR (h.completed = 1 AND h.duration_played_ms > 0))";
        let error = |e: rusqlite::Error| CoreError::Storage(format!("Failed to read statistics: {}", e));
        let conn = self.conn.lock();
        let (listened, plays): (i64, i64) = conn
            .query_row(
                &format!("SELECT COALESCE(SUM(h.duration_played_ms), 0), COUNT(*) FROM play_history h WHERE {COUNTED}"),
                [since],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(error)?;
        let tracks = {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT t.video_id, t.title, t.artist_name, t.artist_id, t.album_name, t.album_id,
                            t.duration_ms, t.thumbnail_url, t.loudness_db, t.is_liked, COUNT(*) AS plays
                     FROM play_history h JOIN tracks t ON h.track_id = t.video_id
                     WHERE {COUNTED} GROUP BY t.video_id ORDER BY plays DESC, MAX(h.played_at) DESC LIMIT 20"
                ))
                .map_err(error)?;
            let rows = stmt.query_map([since], |r| Ok((row_to_track(r)?, r.get::<_, i64>(10)? as u64))).map_err(error)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(error)?
        };
        let top = |column: &str| -> Result<Vec<(String, u64)>> {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT t.{column}, COUNT(*) AS plays FROM play_history h JOIN tracks t ON h.track_id = t.video_id
                     WHERE {COUNTED} AND t.{column} IS NOT NULL GROUP BY t.{column} ORDER BY plays DESC, t.{column} LIMIT 10"
                ))
                .map_err(error)?;
            let rows = stmt.query_map([since], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64))).map_err(error)?;
            rows.collect::<rusqlite::Result<_>>().map_err(error)
        };
        Ok(ListeningStats {
            listened_ms: listened as u64,
            plays: plays as u64,
            tracks,
            artists: top("artist_name")?,
            albums: top("album_name")?,
        })
    }

    pub fn clear(&self) -> Result<()> {
        self.conn
            .lock()
            .execute("DELETE FROM play_history", [])
            .map_err(|e| CoreError::Storage(format!("Failed to clear history: {}", e)))?;
        Ok(())
    }
}

/// Album, artis, dan playlist publik yang disimpan pengguna.
pub struct SavedRepository {
    conn: Arc<Mutex<Connection>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedItem {
    /// "album", "artist", atau "playlist"
    pub kind: String,
    pub browse_id: String,
    pub title: String,
    pub subtitle: String,
    pub thumbnail_url: Option<String>,
}

impl SavedRepository {
    pub fn new(db: &Database) -> Self {
        Self { conn: db.connection() }
    }

    /// Menyimpan atau menghapus; mengembalikan `true` bila sekarang tersimpan.
    pub fn toggle(&self, item: &SavedItem) -> Result<bool> {
        let saved = !self.contains(item);
        self.set(item, saved, false)?;
        Ok(saved)
    }

    pub fn contains(&self, item: &SavedItem) -> bool {
        let conn = self.conn.lock();
        conn.query_row("SELECT 1 FROM saved_items WHERE kind = ?1 AND browse_id = ?2", params![item.kind, item.browse_id], |_| Ok(())).is_ok()
    }

    /// `synced`: keadaan ini sudah sama dengan akun.
    pub fn set(&self, item: &SavedItem, saved: bool, synced: bool) -> Result<()> {
        let conn = self.conn.lock();
        let done = if saved {
            insert_saved(&conn, item, synced, current_timestamp())
        } else {
            conn.execute("DELETE FROM saved_items WHERE kind = ?1 AND browse_id = ?2", params![item.kind, item.browse_id]).map(|_| ())
        };
        done.map_err(|e| CoreError::Storage(format!("Failed to save item: {}", e)))
    }

    pub fn all(&self) -> Result<Vec<SavedItem>> {
        let error = |e: rusqlite::Error| CoreError::Storage(format!("Failed to read saved items: {}", e));
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare("SELECT kind, browse_id, title, COALESCE(subtitle, ''), thumbnail_url FROM saved_items ORDER BY saved_at DESC, rowid DESC")
            .map_err(error)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SavedItem { kind: r.get(0)?, browse_id: r.get(1)?, title: r.get(2)?, subtitle: r.get(3)?, thumbnail_url: r.get(4)? })
            })
            .map_err(error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(error)
    }
}

pub(crate) fn insert_saved(conn: &Connection, item: &SavedItem, synced: bool, at: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO saved_items (kind, browse_id, title, subtitle, thumbnail_url, saved_at, synced) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(kind, browse_id) DO UPDATE SET synced = CASE WHEN synced = 0 AND excluded.synced = 1 THEN 2 ELSE synced END",
        params![item.kind, item.browse_id, item.title, item.subtitle, item.thumbnail_url, at, synced],
    )?;
    Ok(())
}

pub struct LyricsRepository {
    conn: Arc<Mutex<Connection>>,
}

pub struct SavedLyrics {
    /// `None`: sudah dicari dan tidak ada.
    pub lyrics: Option<Lyrics>,
    /// Sumbernya dipilih pengguna.
    pub chosen: bool,
    /// `false`: sudah waktunya mencari lagi.
    pub fresh: bool,
}

impl LyricsRepository {
    /// Lagu tanpa lirik bertimestamp dicari lagi setelah seminggu.
    const RETRY_AFTER: i64 = 7 * 24 * 3600;

    pub fn new(db: &Database) -> Self {
        Self { conn: db.connection() }
    }

    pub fn get(&self, video_id: &str) -> Option<SavedLyrics> {
        let (json, fetched_at, chosen): (Option<String>, i64, bool) = self
            .conn
            .lock()
            .query_row("SELECT lyrics_json, fetched_at, chosen FROM lyrics_cache WHERE video_id = ?1", [video_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .ok()?;
        let lyrics: Option<Lyrics> = json.map(|json| serde_json::from_str(&json)).transpose().ok()?;
        let settled = chosen || lyrics.as_ref().is_some_and(|l| l.is_synced);
        Some(SavedLyrics { lyrics, chosen, fresh: settled || current_timestamp() - fetched_at < Self::RETRY_AFTER })
    }

    pub fn put(&self, video_id: &str, lyrics: Option<&Lyrics>, chosen: bool) -> Result<()> {
        let json = lyrics.map(serde_json::to_string).transpose().map_err(|e| CoreError::Storage(e.to_string()))?;
        self.conn
            .lock()
            .execute(
                "INSERT OR REPLACE INTO lyrics_cache (video_id, provider, lyrics_json, fetched_at, chosen) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![video_id, lyrics.map(|l| &l.provider), json, current_timestamp(), chosen],
            )
            .map_err(|e| CoreError::Storage(format!("Failed to cache lyrics: {}", e)))?;
        Ok(())
    }
}

/// Hasil pencocokan lagu impor, supaya impor ulang tidak mencari lagu yang sama lagi.
pub struct ImportRepository {
    conn: Arc<Mutex<Connection>>,
}

impl ImportRepository {
    pub fn new(db: &Database) -> Self {
        Self { conn: db.connection() }
    }

    /// Hasil tersimpan dan umurnya dalam detik.
    pub fn get<M: serde::de::DeserializeOwned>(&self, source: &str, track_id: &str) -> Option<(M, i64)> {
        let (json, updated_at): (String, i64) = self
            .conn
            .lock()
            .query_row(
                "SELECT match_json, updated_at FROM import_matches WHERE source = ?1 AND source_track_id = ?2",
                [source, track_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()?;
        Some((serde_json::from_str(&json).ok()?, current_timestamp() - updated_at))
    }

    pub fn put(&self, source: &str, track_id: &str, found: &impl serde::Serialize) -> Result<()> {
        let json = serde_json::to_string(found).map_err(|e| CoreError::Storage(e.to_string()))?;
        self.conn
            .lock()
            .execute(
                "INSERT OR REPLACE INTO import_matches (source, source_track_id, match_json, updated_at) VALUES (?1, ?2, ?3, ?4)",
                params![source, track_id, json, current_timestamp()],
            )
            .map_err(|e| CoreError::Storage(format!("Failed to save import match: {}", e)))?;
        Ok(())
    }
}

pub struct CacheRepository {
    conn: Arc<Mutex<Connection>>,
}

impl CacheRepository {
    pub fn new(db: &Database) -> Self {
        Self {
            conn: db.connection(),
        }
    }

    pub fn record_cache(&self, video_id: &str, file_path: &str, size_bytes: u64) -> Result<()> {
        let conn = self.conn.lock();
        let now = current_timestamp();

        conn.execute(
            "INSERT INTO audio_cache (video_id, file_path, size_bytes, last_accessed_at, is_pinned)
             VALUES (?1, ?2, ?3, ?4, 0)
             ON CONFLICT(video_id) DO UPDATE SET
                file_path = excluded.file_path,
                size_bytes = excluded.size_bytes,
                last_accessed_at = excluded.last_accessed_at",
            params![video_id, file_path, size_bytes as i64, now],
        )
        .map_err(|e| CoreError::Storage(format!("Failed to record cache entry: {}", e)))?;

        Ok(())
    }

    pub fn touch(&self, video_id: &str) -> Result<()> {
        let conn = self.conn.lock();
        let now = current_timestamp();

        let _ = conn.execute(
            "UPDATE audio_cache SET last_accessed_at = ?1 WHERE video_id = ?2",
            params![now, video_id],
        );
        Ok(())
    }

    pub fn set_pinned(&self, video_id: &str, pinned: bool) -> Result<()> {
        let conn = self.conn.lock();
        let changed = conn
            .execute(
                "UPDATE audio_cache SET is_pinned = ?1 WHERE video_id = ?2",
                params![i32::from(pinned), video_id],
            )
            .map_err(|e| CoreError::Storage(format!("Failed to update offline status: {}", e)))?;
        if changed == 0 {
            return Err(CoreError::Storage(format!(
                "No cached audio found for track '{}'",
                video_id
            )));
        }
        Ok(())
    }

    pub fn get_pinned_tracks(&self) -> Result<Vec<Track>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT tracks.video_id, tracks.title, tracks.artist_name, tracks.artist_id,
                        tracks.album_name, tracks.album_id, tracks.duration_ms,
                        tracks.thumbnail_url, tracks.loudness_db, tracks.is_liked
                 FROM audio_cache
                 JOIN tracks ON tracks.video_id = audio_cache.video_id
                 WHERE audio_cache.is_pinned = 1
                 ORDER BY audio_cache.last_accessed_at DESC",
            )
            .map_err(|e| CoreError::Storage(format!("Failed to query offline tracks: {}", e)))?;
        let rows = stmt
            .query_map([], row_to_track)
            .map_err(|e| CoreError::Storage(format!("Failed to read offline tracks: {}", e)))?;
        let mut tracks = Vec::new();
        for track in rows {
            tracks.push(track.map_err(|e| CoreError::Storage(format!("Invalid offline track row: {}", e)))?);
        }
        Ok(tracks)
    }

    pub fn get_pinned_ids(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare("SELECT video_id FROM audio_cache WHERE is_pinned = 1")
            .map_err(|e| CoreError::Storage(format!("Failed to query offline track IDs: {}", e)))?;
        let rows = stmt
            .query_map([], |row| row.get(0))
            .map_err(|e| CoreError::Storage(format!("Failed to read offline track IDs: {}", e)))?;
        let mut ids = Vec::new();
        for id in rows {
            ids.push(id.map_err(|e| CoreError::Storage(format!("Invalid offline track ID: {}", e)))?);
        }
        Ok(ids)
    }

    /// Waktu terakhir diputar untuk setiap lagu di cache.
    pub fn last_accessed(&self) -> Result<std::collections::HashMap<String, i64>> {
        let error = |e: rusqlite::Error| CoreError::Storage(format!("Failed to read cache entries: {}", e));
        let conn = self.conn.lock();
        let mut stmt = conn.prepare("SELECT video_id, last_accessed_at FROM audio_cache").map_err(error)?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(error)
    }

    pub fn get_total_size(&self) -> Result<u64> {
        let conn = self.conn.lock();
        let size: i64 = conn
            .query_row("SELECT COALESCE(SUM(size_bytes), 0) FROM audio_cache", [], |r| {
                r.get(0)
            })
            .unwrap_or(0);
        Ok(size as u64)
    }

    pub fn get_lru_entries(&self, count: usize) -> Result<Vec<(String, String, u64)>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT video_id, file_path, size_bytes
                 FROM audio_cache
                 WHERE is_pinned = 0
                 ORDER BY last_accessed_at ASC
                 LIMIT ?1",
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let rows = stmt
            .query_map(params![count as i64], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)? as u64))
            })
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let mut entries = Vec::new();
        for item in rows {
            entries.push(item.map_err(|e| CoreError::Storage(e.to_string()))?);
        }
        Ok(entries)
    }

    pub fn remove(&self, video_id: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM audio_cache WHERE video_id = ?1", params![video_id])
            .map_err(|e| CoreError::Storage(format!("Failed to remove cache entry: {}", e)))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_cover_is_the_first_song_with_one() {
        let db = Database::in_memory().unwrap();
        let playlists = PlaylistRepository::new(&db);
        let list = playlists.create("Mix", None).unwrap();
        let cover = || playlists.get_all().unwrap().into_iter().find(|p| p.id == list.id).unwrap().cover_path;
        assert_eq!(cover(), None);
        for (id, url) in [("a", None), ("b", Some("b.jpg")), ("c", Some("c.jpg"))] {
            playlists.add_track(&list.id, &Track { thumbnail_url: url.map(String::from), ..Track::placeholder(id) }).unwrap();
        }
        assert_eq!(cover().as_deref(), Some("b.jpg"));
        playlists.move_track(&list.id, 2, 0).unwrap();
        assert_eq!(cover().as_deref(), Some("c.jpg"));
    }

    #[test]
    fn import_matches_are_kept_per_source() {
        let db = Database::in_memory().unwrap();
        let matches = ImportRepository::new(&db);
        matches.put("spotify", "a", &1).unwrap();
        matches.put("spotify", "a", &2).unwrap();
        let (found, age) = matches.get::<i32>("spotify", "a").unwrap();
        assert!(found == 2 && age < 5);
        assert!(matches.get::<i32>("csv", "a").is_none());
        // Bentuk lama yang tidak terbaca dianggap belum ada, bukan kesalahan.
        assert!(matches.get::<Vec<String>>("spotify", "a").is_none());
    }

    #[test]
    fn test_track_and_playlist_crud() {
        let db = Database::in_memory().expect("In-memory DB");
        let track_repo = TrackRepository::new(&db);
        let playlist_repo = PlaylistRepository::new(&db);
        let history_repo = HistoryRepository::new(&db);
        let cache_repo = CacheRepository::new(&db);

        // 1. Upsert Track
        let track = Track {
            video_id: "test1234567".to_string(),
            title: "Test Song".to_string(),
            artist_name: "Test Artist".to_string(),
            artist_id: Some("artist1".to_string()),
            album_name: Some("Test Album".to_string()),
            album_id: Some("album1".to_string()),
            duration_ms: 180000,
            thumbnail_url: Some("https://example.com/thumb.jpg".to_string()),
            loudness_db: Some(-7.5),
            is_liked: false,
        };

        track_repo.upsert(&track).expect("Upsert track");
        let fetched = track_repo.get("test1234567").expect("Get track").expect("Found track");
        assert_eq!(fetched.title, "Test Song");
        assert!(!fetched.is_liked);

        // 2. Toggle Like
        let is_liked = track_repo.toggle_like("test1234567").expect("Toggle like");
        assert!(is_liked);
        let liked_tracks = track_repo.get_liked_tracks().expect("Get liked tracks");
        assert_eq!(liked_tracks.len(), 1);
        assert_eq!(liked_tracks[0].video_id, "test1234567");

        // 3. Playlist CRUD
        let pl = playlist_repo.create("Chill Vibes", Some("Study music")).expect("Create playlist");
        assert_eq!(pl.name, "Chill Vibes");

        playlist_repo.add_track(&pl.id, &track).expect("Add track to playlist");
        let pl_tracks = playlist_repo.get_tracks(&pl.id).expect("Get playlist tracks");
        assert_eq!(pl_tracks.len(), 1);
        assert_eq!(pl_tracks[0].title, "Test Song");

        // 4. History
        history_repo.record_play("test1234567", 120000, true).expect("Record play");
        let recent = history_repo.get_recent(10).expect("Get recent");
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].video_id, "test1234567");

        // 5. Cache
        cache_repo.record_cache("test1234567", "/tmp/test1234567.m4a", 1024 * 1024).expect("Record cache");
        assert_eq!(cache_repo.get_total_size().expect("Total size"), 1024 * 1024);
        cache_repo.touch("test1234567").expect("Touch cache");
        cache_repo.set_pinned("test1234567", true).expect("Pin cached track");
        let offline_tracks = cache_repo.get_pinned_tracks().expect("List offline tracks");
        assert_eq!(offline_tracks.len(), 1);
        assert_eq!(offline_tracks[0].video_id, "test1234567");
        assert_eq!(cache_repo.get_pinned_ids().expect("List offline IDs"), vec!["test1234567"]);
        assert!(cache_repo.get_lru_entries(10).expect("List evictable cache").is_empty());
        cache_repo.set_pinned("test1234567", false).expect("Unpin cached track");
        assert_eq!(cache_repo.get_pinned_tracks().expect("List offline tracks").len(), 0);
    }

    #[test]
    fn playlists_survive_removal_and_reordering() {
        let db = Database::in_memory().unwrap();
        let repo = PlaylistRepository::new(&db);
        let (a, b) = (repo.create("A", None).unwrap(), repo.create("B", None).unwrap());
        assert_ne!(a.id, b.id);
        let ids = || repo.get_tracks(&a.id).unwrap().into_iter().map(|t| t.video_id).collect::<String>();
        for id in ["1", "2", "3", "2"] {
            repo.add_track(&a.id, &Track::placeholder(id)).unwrap();
        }
        assert_eq!(ids(), "123");
        // Dulu lagu baru hilang diam-diam bila ada lagu yang pernah dihapus.
        repo.remove_track(&a.id, "1").unwrap();
        repo.add_track(&a.id, &Track::placeholder("4")).unwrap();
        assert_eq!(ids(), "234");
        repo.move_track(&a.id, 2, 0).unwrap();
        repo.move_track(&a.id, 0, 9).unwrap();
        assert_eq!(ids(), "423");
        repo.rename(&a.id, "Baru").unwrap();
        repo.rename("favorites", "Rusak").unwrap();
        let names: Vec<String> = repo.get_all().unwrap().into_iter().map(|p| p.name).collect();
        assert!(names.contains(&"Baru".to_string()) && !names.contains(&"Rusak".to_string()));
    }

    #[test]
    fn stats_count_only_real_listening() {
        let db = Database::in_memory().unwrap();
        let (tracks, history) = (TrackRepository::new(&db), HistoryRepository::new(&db));
        for id in ["a", "b"] {
            tracks.upsert(&Track { artist_name: "X".into(), album_name: (id == "a").then(|| "Album".into()), ..Track::placeholder(id) }).unwrap();
        }
        for (id, ms, completed) in [("a", 0, false), ("a", 31_000, false), ("a", 12_000, false), ("b", 20_000, true), ("a", 60_000, true)] {
            history.record_play(id, ms, completed).unwrap();
        }
        let stats = history.stats(0).unwrap();
        assert_eq!((stats.plays, stats.listened_ms), (3, 111_000));
        assert_eq!(stats.tracks.iter().map(|(t, n)| (t.video_id.as_str(), *n)).collect::<Vec<_>>(), [("a", 2), ("b", 1)]);
        assert_eq!((stats.artists, stats.albums), (vec![("X".into(), 3)], vec![("Album".into(), 2)]));
        assert_eq!(history.stats(current_timestamp() + 10).unwrap().plays, 0);
        let entries = history.entries(10).unwrap();
        assert_eq!((entries.len(), entries[0].0, entries[0].1.len()), (5, 0, 10));
        history.clear().unwrap();
        assert!(history.entries(10).unwrap().is_empty());
    }

    #[test]
    fn saved_items_and_lyrics_are_remembered() {
        let db = Database::in_memory().unwrap();
        let saved = SavedRepository::new(&db);
        let item = SavedItem { kind: "album".into(), browse_id: "M".into(), title: "T".into(), subtitle: "S".into(), thumbnail_url: None };
        assert!(saved.toggle(&item).unwrap());
        assert_eq!(saved.all().unwrap(), std::slice::from_ref(&item));
        assert!(!saved.toggle(&item).unwrap());

        let cache = LyricsRepository::new(&db);
        assert!(cache.get("a").is_none());
        cache.put("a", None, false).unwrap();
        assert!(cache.get("a").is_some_and(|saved| saved.lyrics.is_none() && saved.fresh));
        let old = || db.connection().lock().execute("UPDATE lyrics_cache SET fetched_at = 0", []).unwrap();
        // (bertimestamp, dipilih pengguna) dan apakah masih dipakai setelah lama.
        for (is_synced, chosen, kept) in [(true, false, true), (false, false, false), (false, true, true)] {
            let lyrics = Lyrics { video_id: "a".into(), lines: vec![], is_synced, provider: "P".into() };
            cache.put("a", Some(&lyrics), chosen).unwrap();
            old();
            let saved = cache.get("a").unwrap();
            assert_eq!((saved.lyrics.unwrap().provider.as_str(), saved.chosen, saved.fresh), ("P", chosen, kept));
        }
    }
}
