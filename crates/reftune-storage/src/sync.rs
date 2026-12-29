//! Menyamakan koleksi di perangkat dengan akun YouTube Music.
//! Item yang hanya ada di perangkat (`synced = 0`) tidak pernah dihapus oleh sinkron.
use crate::db::Database;
use crate::repo::{current_timestamp, insert_saved, mirror_favorites, SavedItem};
use parking_lot::Mutex;
use reftune_core::{CoreError, Result, Track};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::collections::HashSet;
use std::sync::Arc;

/// Lagu di playlist akun beserta `setVideoId`-nya.
pub type RemoteTrack = (Track, Option<String>);

pub struct SyncRepository {
    conn: Arc<Mutex<Connection>>,
}

impl SyncRepository {
    pub fn new(db: &Database) -> Self {
        Self { conn: db.connection() }
    }

    fn write<R>(&self, work: impl FnOnce(&Transaction) -> rusqlite::Result<R>) -> Result<R> {
        let error = |e: rusqlite::Error| CoreError::Storage(format!("Failed to sync the library: {}", e));
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(error)?;
        let done = work(&tx).map_err(error)?;
        tx.commit().map_err(error)?;
        Ok(done)
    }

    /// `remote` harus daftar yang terbaca lengkap, yang terbaru lebih dulu.
    pub fn merge_likes(&self, remote: &[Track]) -> Result<()> {
        self.write(|tx| {
            let now = current_timestamp();
            for (age, track) in remote.iter().enumerate() {
                insert_track(tx, track)?;
                tx.execute("UPDATE tracks SET synced = 2 WHERE video_id = ?1 AND is_liked = 1 AND synced = 0", [&track.video_id])?;
                tx.execute(
                    "UPDATE tracks SET is_liked = 1, synced = 1, updated_at = ?2 WHERE video_id = ?1 AND is_liked = 0",
                    params![track.video_id, now - age as i64],
                )?;
            }
            let before = ids(tx, "SELECT video_id FROM tracks WHERE is_liked = 1 AND synced > 0", [])?;
            for id in missing(&before, remote.iter().map(|t| t.video_id.as_str())) {
                tx.execute("UPDATE tracks SET is_liked = 0, synced = 0 WHERE video_id = ?1", [id])?;
            }
            mirror_favorites(tx)
        })
    }

    /// Item satu jenis yang diketahui ada di akun.
    pub fn synced_items(&self, kind: &str) -> Result<HashSet<String>> {
        self.write(|tx| ids(tx, "SELECT browse_id FROM saved_items WHERE kind = ?1 AND synced > 0", [kind]).map(|ids| ids.into_iter().collect()))
    }

    pub fn merge_saved(&self, kind: &str, remote: &[SavedItem]) -> Result<()> {
        self.write(|tx| {
            let now = current_timestamp();
            for (age, item) in remote.iter().enumerate() {
                insert_saved(tx, item, true, now - age as i64)?;
            }
            let before = ids(tx, "SELECT browse_id FROM saved_items WHERE kind = ?1 AND synced > 0", [kind])?;
            for id in missing(&before, remote.iter().map(|i| i.browse_id.as_str())) {
                tx.execute("DELETE FROM saved_items WHERE kind = ?1 AND browse_id = ?2", [kind, id])?;
            }
            Ok(())
        })
    }

    /// ID YouTube Music semua playlist yang tertaut.
    pub fn linked_playlists(&self) -> Result<Vec<String>> {
        self.write(|tx| ids(tx, "SELECT remote_id FROM playlists WHERE remote_id IS NOT NULL", []))
    }

    /// Mengganti isi playlist tertaut dengan isi di akun, atau membuatnya bila belum ada.
    pub fn merge_playlist(&self, remote_id: &str, name: &str, tracks: &[RemoteTrack]) -> Result<()> {
        self.write(|tx| {
            let now = current_timestamp();
            let known: Option<String> = tx.query_row("SELECT id FROM playlists WHERE remote_id = ?1", [remote_id], |r| r.get(0)).optional()?;
            let id = known.unwrap_or_else(|| format!("yt_{remote_id}"));
            tx.execute(
                "INSERT INTO playlists (id, name, is_system, created_at, updated_at, synced, remote_id) VALUES (?1, ?2, 0, ?3, ?3, 1, ?4)
                 ON CONFLICT(id) DO UPDATE SET name = excluded.name",
                params![id, name, now, remote_id],
            )?;
            let before: i64 = tx.query_row("SELECT COUNT(*) FROM playlist_tracks WHERE playlist_id = ?1", [&id], |r| r.get(0))?;
            if tracks.is_empty() && before > 1 {
                tracing::warn!("Isi playlist akun tiba-tiba kosong; isi di perangkat dibiarkan");
                return Ok(());
            }
            tx.execute("DELETE FROM playlist_tracks WHERE playlist_id = ?1", [&id])?;
            for (position, (track, set_id)) in tracks.iter().enumerate() {
                insert_track(tx, track)?;
                tx.execute(
                    "INSERT INTO playlist_tracks (playlist_id, track_id, position, added_at, set_video_id) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![id, track.video_id, position as i64, now, set_id],
                )?;
            }
            Ok(())
        })
    }

    /// Menghapus playlist yang tadinya tertaut tetapi tidak ada lagi di akun.
    /// Playlist yang asalnya dari perangkat hanya dilepas tautannya.
    pub fn drop_missing_playlists(&self, linked_before: &[String], remote: &HashSet<String>) -> Result<()> {
        self.write(|tx| {
            for id in missing(linked_before, remote.iter().map(String::as_str)) {
                tx.execute("DELETE FROM playlists WHERE remote_id = ?1 AND synced = 1", [id])?;
                tx.execute("UPDATE playlists SET remote_id = NULL, synced = 0 WHERE remote_id = ?1", [id])?;
            }
            Ok(())
        })
    }

    /// Menautkan playlist perangkat ke akun. `was_local`: tetap disimpan setelah keluar akun.
    pub fn link_playlist(&self, id: &str, remote_id: &str, was_local: bool) -> Result<()> {
        self.write(|tx| {
            let synced = if was_local { 2 } else { 1 };
            tx.execute("UPDATE playlists SET remote_id = ?2, synced = ?3 WHERE id = ?1", params![id, remote_id, synced])?;
            Ok(())
        })
    }

    /// Mencatat `setVideoId` untuk lagu yang belum memilikinya.
    pub fn set_row_ids(&self, id: &str, rows: &[(String, String)]) -> Result<()> {
        self.write(|tx| {
            for (video_id, set_id) in rows {
                tx.execute(
                    "UPDATE playlist_tracks SET set_video_id = ?3 WHERE playlist_id = ?1 AND track_id = ?2 AND set_video_id IS NULL",
                    params![id, video_id, set_id],
                )?;
            }
            Ok(())
        })
    }

    /// Isi playlist menurut urutannya: `(videoId, setVideoId)`.
    pub fn playlist_rows(&self, id: &str) -> Result<Vec<(String, Option<String>)>> {
        self.write(|tx| {
            let mut stmt = tx.prepare("SELECT track_id, set_video_id FROM playlist_tracks WHERE playlist_id = ?1 ORDER BY position")?;
            let rows = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }

    /// Menghapus salinan dari akun. Yang sudah ada di perangkat sebelum tertaut tetap ada.
    pub fn unlink(&self) -> Result<()> {
        self.write(|tx| {
            tx.execute_batch(
                "UPDATE tracks SET is_liked = 0 WHERE synced = 1;
                 UPDATE tracks SET synced = 0;
                 DELETE FROM saved_items WHERE synced = 1;
                 UPDATE saved_items SET synced = 0;
                 DELETE FROM playlists WHERE synced = 1;
                 UPDATE playlists SET synced = 0, remote_id = NULL;
                 UPDATE playlist_tracks SET set_video_id = NULL;",
            )?;
            mirror_favorites(tx)
        })
    }
}

fn ids(tx: &Transaction, sql: &str, params: impl rusqlite::Params) -> rusqlite::Result<Vec<String>> {
    let mut stmt = tx.prepare(sql)?;
    let rows = stmt.query_map(params, |r| r.get(0))?;
    rows.collect()
}

/// Yang ada di `before` tetapi tidak di `remote`. Daftar yang tiba-tiba kosong dianggap salah baca.
fn missing<'a>(before: &'a [String], remote: impl Iterator<Item = &'a str>) -> Vec<&'a String> {
    let remote: HashSet<_> = remote.collect();
    if remote.is_empty() && before.len() > 1 {
        tracing::warn!("Daftar akun tiba-tiba kosong; {} item di perangkat dibiarkan", before.len());
        return Vec::new();
    }
    before.iter().filter(|id| !remote.contains(id.as_str())).collect()
}

/// Data lagu yang sudah ada di perangkat tidak ditimpa.
fn insert_track(tx: &Transaction, t: &Track) -> rusqlite::Result<()> {
    let now = current_timestamp();
    tx.execute(
        "INSERT OR IGNORE INTO tracks (video_id, title, artist_name, artist_id, album_name, album_id, duration_ms, thumbnail_url, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
        params![t.video_id, t.title, t.artist_name, t.artist_id, t.album_name, t.album_id, t.duration_ms as i64, t.thumbnail_url, now],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PlaylistRepository, SavedRepository, TrackRepository};

    fn liked(db: &Database) -> Vec<String> {
        TrackRepository::new(db).get_liked_tracks().unwrap().into_iter().map(|t| t.video_id).collect()
    }

    fn songs(ids: &[&str]) -> Vec<Track> {
        ids.iter().map(|id| Track { title: format!("Lagu {id}"), ..Track::placeholder(id) }).collect()
    }

    fn rows(ids: &[&str]) -> Vec<RemoteTrack> {
        songs(ids).into_iter().enumerate().map(|(i, t)| (t, Some(format!("set{i}")))).collect()
    }

    fn album(id: &str) -> SavedItem {
        SavedItem { kind: "album".into(), browse_id: id.into(), title: id.into(), subtitle: String::new(), thumbnail_url: None }
    }

    #[test]
    fn likes_follow_the_account_but_local_ones_survive() {
        let db = Database::in_memory().unwrap();
        let (tracks, sync) = (TrackRepository::new(&db), SyncRepository::new(&db));
        for id in ["lama", "milik-sendiri"] {
            tracks.set_liked(id, true, false).unwrap();
        }
        sync.merge_likes(&songs(&["baru", "lama", "lain"])).unwrap();
        assert_eq!(liked(&db).len(), 4);
        // Dihapus di YouTube: hilang. Yang belum pernah ada di akun: tetap.
        sync.merge_likes(&songs(&["baru", "lama"])).unwrap();
        assert!(!liked(&db).contains(&"lain".to_string()) && liked(&db).contains(&"milik-sendiri".to_string()));
        // Kosong mendadak tidak menghapus apa pun.
        sync.merge_likes(&[]).unwrap();
        assert_eq!(liked(&db).len(), 3);
        assert_eq!(PlaylistRepository::new(&db).get_tracks("favorites").unwrap().len(), 3);
        sync.unlink().unwrap();
        let mut left = liked(&db);
        left.sort();
        assert_eq!(left, ["lama", "milik-sendiri"]);
    }

    #[test]
    fn saved_items_and_playlists_follow_the_account() {
        let db = Database::in_memory().unwrap();
        let (lists, saved, sync) = (PlaylistRepository::new(&db), SavedRepository::new(&db), SyncRepository::new(&db));
        saved.toggle(&album("A")).unwrap();
        saved.toggle(&album("B")).unwrap();
        sync.merge_saved("album", &[album("B"), album("C")]).unwrap();
        assert_eq!(sync.synced_items("album").unwrap().len(), 2);
        sync.merge_saved("album", &[album("B")]).unwrap();
        assert_eq!(saved.all().unwrap().len(), 2, "C dihapus di akun, A hanya ada di perangkat");

        let mine = lists.create("Milik saya", None).unwrap();
        lists.add_track(&mine.id, &songs(&["x"])[0]).unwrap();
        sync.merge_playlist("PL1", "Satu", &rows(&["a", "b", "a"])).unwrap();
        sync.merge_playlist("PL2", "Dua", &rows(&["a", "b"])).unwrap();
        lists.move_track("yt_PL1", 2, 0).unwrap();
        let first = |set: &str, id: &str| (id.to_string(), Some(set.to_string()));
        assert_eq!(sync.playlist_rows("yt_PL1").unwrap(), [first("set2", "a"), first("set0", "a"), first("set1", "b")]);
        sync.merge_playlist("PL1", "Satu baru", &[]).unwrap();
        assert_eq!(sync.playlist_rows("yt_PL1").unwrap().len(), 3, "kosong mendadak dianggap salah baca");

        let linked = sync.linked_playlists().unwrap();
        sync.drop_missing_playlists(&linked, &HashSet::new()).unwrap();
        assert_eq!(sync.linked_playlists().unwrap().len(), 2);
        sync.drop_missing_playlists(&linked, &HashSet::from(["PL1".to_string()])).unwrap();
        assert_eq!(sync.linked_playlists().unwrap(), ["PL1"]);

        sync.link_playlist(&mine.id, "PL3", true).unwrap();
        sync.set_row_ids(&mine.id, &[("x".into(), "s".into())]).unwrap();
        assert_eq!(sync.playlist_rows(&mine.id).unwrap(), [first("s", "x")]);
        sync.unlink().unwrap();
        let left: Vec<_> = lists.get_all().unwrap().into_iter().filter(|p| p.id != "favorites").collect();
        assert_eq!((left.len(), &left[0].id, &left[0].remote_playlist_id), (1, &mine.id, &None));
        assert_eq!(sync.playlist_rows(&mine.id).unwrap(), [("x".to_string(), None)]);
        assert_eq!(saved.all().unwrap().len(), 2, "A dan B sudah ada sebelum login");
    }

    #[test]
    fn a_version_1_library_is_upgraded_and_copied() {
        let dir = std::env::temp_dir().join(format!("reftune-sync-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.db");
        {
            // Bentuk versi 1: tabel yang sama tanpa kolom akun.
            let db = Database::open(&path).unwrap();
            TrackRepository::new(&db).toggle_like("a").unwrap();
            let conn = db.connection();
            conn.lock()
                .execute_batch(
                    "DROP INDEX idx_playlists_remote; ALTER TABLE tracks DROP COLUMN synced; ALTER TABLE saved_items DROP COLUMN synced;
                     ALTER TABLE playlists DROP COLUMN synced; ALTER TABLE playlists DROP COLUMN remote_id;
                     ALTER TABLE playlist_tracks DROP COLUMN set_video_id; PRAGMA user_version = 1;",
                )
                .unwrap();
        }
        for _ in 0..2 {
            let db = Database::open(&path).unwrap();
            assert!(liked(&db).contains(&"a".to_string()));
            // Aplikasi versi lama pernah membuka database ini.
            db.connection().lock().execute_batch("PRAGMA user_version = 1").unwrap();
            SyncRepository::new(&db).merge_likes(&songs(&["b"])).unwrap();
            db.copy_to(&dir.join("salinan.db")).unwrap();
        }
        assert_eq!(liked(&Database::open(dir.join("salinan.db")).unwrap()).len(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
