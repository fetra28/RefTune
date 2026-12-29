use crate::db::Database;
use crate::repo::CacheRepository;
use reftune_core::{CoreError, Result};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use tracing::{debug, error, info, warn};

/// Ukuran per permintaan. YouTube memperlambat unduhan yang diminta sekaligus.
const DOWNLOAD_CHUNK: u64 = 8 * 1024 * 1024;
const DEFAULT_CACHE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// File sementara yang lebih tua dari ini dianggap sisa unduhan yang terputus.
const STALE_DOWNLOAD: std::time::Duration = std::time::Duration::from_secs(3600);

pub struct CacheManager {
    cache_dir: PathBuf,
    thumbnails_dir: PathBuf,
    max_size_bytes: AtomicU64,
    db: Option<Database>,
}

impl CacheManager {
    pub fn new() -> Result<Self> {
        let (cache_dir, thumbnails_dir) = if let Some(proj_dirs) = directories::ProjectDirs::from("com", "RefTune", "RefTune") {
            (proj_dirs.cache_dir().join("tracks"), proj_dirs.cache_dir().join("thumbnails"))
        } else {
            (PathBuf::from("./cache/tracks"), PathBuf::from("./cache/thumbnails"))
        };

        fs::create_dir_all(&cache_dir)
            .map_err(|e| CoreError::Storage(format!("Failed to create cache dir: {}", e)))?;
        fs::create_dir_all(&thumbnails_dir)
            .map_err(|e| CoreError::Storage(format!("Failed to create thumbnails dir: {}", e)))?;

        info!("CacheManager initialized at tracks: {:?}, thumbs: {:?}", cache_dir, thumbnails_dir);

        let db = Database::open_default().ok();

        Ok(Self {
            cache_dir,
            thumbnails_dir,
            max_size_bytes: AtomicU64::new(DEFAULT_CACHE_BYTES),
            db,
        })
    }

    pub fn with_database(mut self, db: Database) -> Self {
        self.db = Some(db);
        self
    }

    /// Cache di folder tertentu, misalnya untuk pengujian.
    pub fn at(dir: impl Into<PathBuf>, db: Database) -> Result<Self> {
        let dir = dir.into();
        let manager = Self {
            cache_dir: dir.join("tracks"),
            thumbnails_dir: dir.join("thumbnails"),
            max_size_bytes: AtomicU64::new(DEFAULT_CACHE_BYTES),
            db: Some(db),
        };
        for dir in [&manager.cache_dir, &manager.thumbnails_dir] {
            fs::create_dir_all(dir).map_err(|e| CoreError::Storage(format!("Failed to create cache dir: {}", e)))?;
        }
        Ok(manager)
    }

    pub fn thumbnails_dir(&self) -> &std::path::Path {
        &self.thumbnails_dir
    }

    pub fn get_thumbnail_file(&self, video_id: &str) -> Option<PathBuf> {
        let p = self.thumbnails_dir.join(format!("{}.jpg", video_id));
        if p.exists() {
            if let Ok(meta) = fs::metadata(&p) {
                if meta.len() > 500 {
                    return Some(p);
                }
            }
        }
        None
    }

    /// Download and cache a thumbnail image for a track
    pub async fn ensure_thumbnail_cached(&self, video_id: &str, url: Option<&str>) -> Result<PathBuf> {
        if let Some(existing) = self.get_thumbnail_file(video_id) {
            return Ok(existing);
        }

        let target_path = self.thumbnails_dir.join(format!("{}.jpg", video_id));
        let temp_path = self.thumbnails_dir.join(format!("{}_{}.tmp", video_id, std::process::id()));

        let mut candidate_urls = Vec::new();
        if let Some(u) = url {
            if !u.is_empty() {
                candidate_urls.push(u.to_string());
            }
        }
        candidate_urls.push(format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", video_id));
        candidate_urls.push(format!("https://i.ytimg.com/vi/{}/mqdefault.jpg", video_id));

        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(8))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let mut downloaded = false;
        for cand in candidate_urls {
            if let Ok(resp) = client
                .get(&cand)
                .header(reqwest::header::USER_AGENT, "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(bytes) = resp.bytes().await {
                        if bytes.len() > 500
                            && fs::write(&temp_path, &bytes).is_ok() {
                                let _ = fs::rename(&temp_path, &target_path);
                                downloaded = true;
                                break;
                            }
                    }
                }
            }
        }

        if downloaded && target_path.exists() {
            Ok(target_path)
        } else {
            let _ = fs::remove_file(&temp_path);
            Err(CoreError::Network(format!("Failed to download thumbnail for {}", video_id)))
        }
    }

    pub fn get_track_file(&self, video_id: &str) -> Option<PathBuf> {
        let file_path = self.cache_dir.join(format!("{}.m4a", video_id));
        if file_path.exists() {
            if let Ok(metadata) = fs::metadata(&file_path) {
                if metadata.len() > 50_000 {
                    if let Some(db) = &self.db {
                        let repo = CacheRepository::new(db);
                        let _ = repo.touch(video_id);
                    }
                    return Some(file_path);
                } else {
                    // Stale corrupted or partial fragment (<50KB), remove it to re-download cleanly
                    let _ = fs::remove_file(&file_path);
                }
            }
        }
        None
    }

    pub fn remove_track_file(&self, video_id: &str) -> Result<()> {
        let file_path = self.cache_dir.join(format!("{}.m4a", video_id));
        if file_path.exists() {
            fs::remove_file(&file_path)
                .map_err(|e| CoreError::Storage(format!("Failed to remove cached track: {}", e)))?;
        }
        if let Some(db) = &self.db {
            CacheRepository::new(db).remove(video_id)?;
        }
        Ok(())
    }

    /// Unduh lagu dari URL langsung ke cache. File baru muncul hanya bila seluruh isinya diterima.
    pub async fn download_track(&self, video_id: &str, url: &str, user_agent: &str, length: u64) -> Result<PathBuf> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let target_path = self.cache_dir.join(format!("{}.m4a", video_id));
        let temp_path = self.cache_dir.join(format!("{}_{}_{}.download", video_id, std::process::id(), sequence));

        let result = Self::download_to(&temp_path, url, user_agent, length).await.and_then(|()| {
            fs::rename(&temp_path, &target_path)
                .map_err(|e| CoreError::Storage(format!("Failed to finalize cached file: {}", e)))
        });
        if let Err(e) = result {
            let _ = fs::remove_file(&temp_path);
            return Err(e);
        }

        if let Some(db) = &self.db {
            CacheRepository::new(db).record_cache(video_id, &target_path.to_string_lossy(), length)?;
        }
        self.evict_if_needed(video_id);
        Ok(target_path)
    }

    async fn download_to(path: &std::path::Path, url: &str, user_agent: &str, length: u64) -> Result<()> {
        use std::io::Write;
        let network = |e: reqwest::Error| CoreError::Network(format!("Download failed: {}", e.without_url()));
        let disk = |e: std::io::Error| CoreError::Storage(format!("Failed to write cache file: {}", e));
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .read_timeout(std::time::Duration::from_secs(20))
            .user_agent(user_agent)
            .build()
            .map_err(network)?;
        let mut file = fs::File::create(path).map_err(disk)?;
        let mut done = 0;
        while done < length {
            let end = (done + DOWNLOAD_CHUNK).min(length);
            let mut response = client
                .get(url)
                .header(reqwest::header::RANGE, format!("bytes={}-{}", done, end - 1))
                .send()
                .await
                .map_err(network)?;
            if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
                return Err(CoreError::Api {
                    status: response.status().as_u16(),
                    message: "Audio download rejected".to_string(),
                });
            }
            while let Some(bytes) = response.chunk().await.map_err(network)? {
                file.write_all(&bytes).map_err(disk)?;
                done += bytes.len() as u64;
            }
            if done != end {
                return Err(CoreError::Network(format!("Download stopped at {} of {} bytes", done, length)));
            }
        }
        file.sync_all().map_err(disk)
    }

    /// Mengatur batas cache dan langsung menghapus kelebihannya. Lagu Offline tidak ikut terhapus.
    pub fn set_max_size(&self, bytes: u64) {
        self.max_size_bytes.store(bytes, Ordering::Relaxed);
        self.evict_if_needed("");
    }

    /// Menghapus seluruh cache audio selain lagu Offline.
    pub fn clear(&self) {
        let limit = self.max_size_bytes.swap(0, Ordering::Relaxed);
        self.evict_if_needed("");
        self.max_size_bytes.store(limit, Ordering::Relaxed);
    }

    /// Ukuran file lagu di disk, termasuk lagu Offline.
    pub fn size(&self) -> u64 {
        let files = fs::read_dir(&self.cache_dir).into_iter().flatten().flatten();
        files.filter_map(|f| f.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
    }

    fn evict_if_needed(&self, protected_video_id: &str) {
        let max_size_bytes = self.max_size_bytes.load(Ordering::Relaxed);
        let last_played = self.db.as_ref().and_then(|db| CacheRepository::new(db).last_accessed().ok()).unwrap_or_default();
        let pinned_ids: HashSet<String> = match &self.db {
            Some(db) => match CacheRepository::new(db).get_pinned_ids() {
                Ok(ids) => ids.into_iter().collect(),
                Err(e) => {
                    error!("Failed to inspect offline pins before cache eviction: {}", e);
                    return;
                }
            },
            None => HashSet::new(),
        };

        if let Ok(entries) = fs::read_dir(&self.cache_dir) {
            let mut files = Vec::new();
            let mut total_size = 0u64;

            for entry in entries.flatten() {
                let path = entry.path();
                // Clean up any stray temporary files
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    if ext == "download" || ext == "part" || path.to_string_lossy().contains(".part") {
                        // Unduhan lain mungkin masih berjalan, jadi hanya sisa lama yang dihapus.
                        let age = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
                        if age.is_some_and(|age| age > STALE_DOWNLOAD) {
                            let _ = fs::remove_file(&path);
                        }
                        continue;
                    }
                }

                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        total_size += meta.len();
                        let video_id = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
                        if video_id != protected_video_id && !pinned_ids.contains(video_id) {
                            // File yang tidak tercatat dianggap paling lama.
                            let played = last_played.get(video_id).copied().unwrap_or(0);
                            files.push((path, meta.len(), played));
                        }
                    }
                }
            }

            if total_size > max_size_bytes {
                files.sort_by_key(|f| f.2); // paling lama tidak diputar lebih dulu
                for (path, size, _) in files {
                    if total_size <= max_size_bytes {
                        break;
                    }
                    if let Ok(()) = fs::remove_file(&path) {
                        total_size = total_size.saturating_sub(size);
                        debug!("Evicted cached file: {:?}", path);
                        if let (Some(db), Some(id)) = (&self.db, path.file_stem().and_then(|s| s.to_str())) {
                            let _ = CacheRepository::new(db).remove(id);
                        }
                    }
                }
            }
            if total_size > max_size_bytes {
                warn!(
                    "Audio cache remains above the configured limit because all remaining files are offline-pinned or in use"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Server HTTP kecil: melayani `Range`, dan memutus koneksi lebih awal bila `cut`.
    fn serve(body: Vec<u8>, cut: bool) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/audio", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = [0; 4096];
                let n = stream.read(&mut request).unwrap();
                let request = String::from_utf8_lossy(&request[..n]).to_lowercase();
                let range = request.split("bytes=").nth(1).unwrap().lines().next().unwrap();
                let (start, end) = range.trim().split_once('-').unwrap();
                let part = &body[start.parse().unwrap()..=end.parse().unwrap()];
                write!(stream, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", part.len()).unwrap();
                let _ = stream.write_all(if cut { &part[..part.len() / 2] } else { part });
            }
        });
        url
    }

    #[tokio::test]
    async fn download_is_complete_or_absent() {
        let dir = std::env::temp_dir().join(format!("reftune-download-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let db = Database::in_memory().unwrap();
        let manager = CacheManager { cache_dir: dir.clone(), thumbnails_dir: dir.clone(), max_size_bytes: AtomicU64::new(u64::MAX), db: Some(db.clone()) };
        // Lebih dari satu potongan, agar sambungannya ikut diuji.
        let body: Vec<u8> = (0..DOWNLOAD_CHUNK as usize + 1234).map(|i| (i % 251) as u8).collect();
        let length = body.len() as u64;

        let path = manager.download_track("ok", &serve(body.clone(), false), "test", length).await.unwrap();
        assert!(fs::read(path).unwrap() == body);
        assert_eq!(CacheRepository::new(&db).get_total_size().unwrap(), length);

        assert!(manager.download_track("cut", &serve(body, true), "test", length).await.is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "unduhan gagal tidak meninggalkan file");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn eviction_preserves_offline_pins_and_the_track_being_cached() {
        let fixture = std::env::temp_dir().join(format!(
            "reftune-cache-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cache_dir = fixture.join("tracks");
        let thumbnails_dir = fixture.join("thumbnails");
        fs::create_dir_all(&cache_dir).unwrap();
        fs::create_dir_all(&thumbnails_dir).unwrap();

        let db = Database::in_memory().unwrap();
        let cache_repo = CacheRepository::new(&db);
        for id in ["pinned", "current", "evictable"] {
            let path = cache_dir.join(format!("{}.m4a", id));
            fs::write(&path, b"cached").unwrap();
            cache_repo
                .record_cache(id, &path.to_string_lossy(), 6)
                .unwrap();
        }
        cache_repo.set_pinned("pinned", true).unwrap();

        let manager = CacheManager {
            cache_dir: cache_dir.clone(),
            thumbnails_dir,
            max_size_bytes: AtomicU64::new(6),
            db: Some(db),
        };
        manager.evict_if_needed("current");

        assert!(cache_dir.join("pinned.m4a").exists());
        assert!(cache_dir.join("current.m4a").exists());
        assert!(!cache_dir.join("evictable.m4a").exists());
        assert_eq!(manager.size(), 12);
        manager.clear();
        assert!(cache_dir.join("pinned.m4a").exists() && !cache_dir.join("current.m4a").exists());
        fs::remove_dir_all(fixture).unwrap();
    }
}
