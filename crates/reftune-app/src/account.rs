//! Akun YouTube Music: masuk, keluar, sinkron, dan mengirim perubahan.
//! Semua yang menyentuh akun bergiliran lewat `Services::gate`, jadi sinkron tidak menimpa perubahan yang sedang dikirim.
use crate::content::HOME_SETTING;
use crate::i18n::T;
use crate::route::saved_item;
use crate::store::{Services, Store};
use gpui_kit::Context;
use reftune_core::{CatalogItem, CoreError, Result, Track};
use reftune_innertube::{LibraryKind, PlaylistEdit, Profile};
use reftune_storage::{Database, PlaylistRepository, SavedRepository, SyncRepository, TrackRepository};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

const SYNC_EVERY_SECS: i64 = 3600;
/// Jeda antarpermintaan saat sinkron.
const PAUSE: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 1 });
/// Perubahan per permintaan.
const EDITS_AT_ONCE: usize = 100;
const PROFILE: &str = "account";
const SYNCED_AT: &str = "account_synced_at";

type Job = Pin<Box<dyn Future<Output = ()> + Send>>;

pub struct Account {
    /// Akun yang tertaut; tetap ada saat sesinya habis.
    pub profile: Option<Profile>,
    pub synced_at: Option<i64>,
    /// Sedang masuk, sinkron, atau keluar.
    pub busy: Option<T>,
    jobs: mpsc::UnboundedSender<Job>,
    /// Nomor perubahan suka terakhir per lagu; jawaban untuk klik yang lebih lama diabaikan.
    likes: HashMap<String, u64>,
}

/// Perubahan isi atau nama playlist.
#[derive(Clone)]
pub enum PlaylistChange {
    Move { from: usize, to: usize },
    Remove(String),
    Rename(String),
}

fn now() -> i64 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs() as i64)
}

fn cookie_file(services: &Services) -> PathBuf {
    services.dir.join("account.bin")
}

fn saved_profile(db: &Database) -> Option<Profile> {
    serde_json::from_str(&db.get_setting(PROFILE).ok()??).ok()
}

impl Account {
    /// Memulihkan akun dari sesi sebelumnya.
    pub fn restore(services: &Services) -> Self {
        let profile = saved_profile(&services.db);
        if profile.is_some() {
            if let Some(cookies) = reftune_os::load_secret(&cookie_file(services)) {
                if let Err(e) = services.api.set_account(Some(&cookies)) {
                    tracing::warn!("Akun tidak dapat dipulihkan: {e}");
                }
            }
        }
        let (jobs, mut queue) = mpsc::unbounded_channel::<Job>();
        let gate = services.gate.clone();
        tokio::spawn(async move {
            while let Some(job) = queue.recv().await {
                let _turn = gate.lock().await;
                job.await;
            }
        });
        let synced_at = services.db.get_setting(SYNCED_AT).ok().flatten().and_then(|v| v.parse().ok());
        Self { profile, synced_at, busy: None, jobs, likes: HashMap::new() }
    }
}

// ---- Pekerjaan di latar belakang. Pemanggilnya memegang giliran, kecuali `sync` yang mengambilnya sendiri.

async fn enter(s: &Services, cookies: &str) -> Result<Profile> {
    s.api.set_account(Some(cookies))?;
    let entered = async {
        let profile = s.api.profile().await?;
        if saved_profile(&s.db).is_none_or(|known| known.id != profile.id) {
            // Akun baru: simpan koleksi seperti sebelum sinkron, lalu lepas sisa akun sebelumnya.
            s.db.copy_to(&s.dir.join("library-before-sync.db"))?;
            SyncRepository::new(&s.db).unlink()?;
            s.db.set_setting(SYNCED_AT, "")?;
        }
        reftune_os::save_secret(&cookie_file(s), cookies)?;
        s.db.set_setting(PROFILE, &serde_json::to_string(&profile).unwrap_or_default())?;
        Ok(profile)
    }
    .await;
    if entered.is_err() {
        s.api.set_account(None)?;
    }
    entered
}

fn leave(s: &Services) -> Result<()> {
    match std::fs::remove_file(cookie_file(s)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(CoreError::Storage(e.to_string())),
        _ => {}
    }
    s.api.set_account(None)?;
    SyncRepository::new(&s.db).unlink()?;
    // Beranda yang tersimpan berisi rekomendasi untuk akun ini.
    for key in [HOME_SETTING, SYNCED_AT] {
        s.db.set_setting(key, "")?;
    }
    s.db.set_setting(PROFILE, "")
}

/// Menyamakan koleksi di perangkat dengan akun. Berhenti pada kegagalan pertama; yang sudah disamakan tetap benar.
async fn sync(s: &Services) -> Result<i64> {
    let repo = SyncRepository::new(&s.db);
    {
        let _turn = s.gate.lock().await;
        let likes: Vec<Track> = s.api.account_playlist("LM").await?.tracks.into_iter().map(|t| t.track).collect();
        repo.merge_likes(&likes)?;
    }
    for (kind, name) in [(LibraryKind::Albums, "album"), (LibraryKind::Artists, "artist")] {
        tokio::time::sleep(PAUSE).await;
        let _turn = s.gate.lock().await;
        let items: Vec<_> = s.api.library(kind).await?.iter().filter_map(saved_item).collect();
        repo.merge_saved(name, &items)?;
    }
    tokio::time::sleep(PAUSE).await;
    let (cards, linked, known) = {
        let _turn = s.gate.lock().await;
        (s.api.library(LibraryKind::Playlists).await?, repo.linked_playlists()?, repo.synced_items("playlist")?)
    };
    let (mut own, mut others) = (HashSet::new(), Vec::new());
    for card in &cards {
        let CatalogItem::Playlist(playlist) = card else { continue };
        // "Lagu disukai" sudah dibaca di atas; "Episode untuk nanti" berisi podcast.
        if ["LM", "SE"].contains(&playlist.id.as_str()) {
            continue;
        }
        if known.contains(&playlist.id) {
            others.extend(saved_item(card));
            continue;
        }
        tokio::time::sleep(PAUSE).await;
        let _turn = s.gate.lock().await;
        match s.api.account_playlist(&playlist.id).await {
            Ok(list) if list.owned => {
                let rows: Vec<_> = list.tracks.into_iter().map(|t| (t.track, t.set_id)).collect();
                repo.merge_playlist(&playlist.id, &list.title, &rows)?;
                own.insert(playlist.id.clone());
            }
            Ok(_) => others.extend(saved_item(card)),
            // Satu playlist yang tidak terbaca tidak menggagalkan sisanya, dan salinannya tidak dihapus.
            Err(e @ (CoreError::Extraction(_) | CoreError::NotFound(_) | CoreError::Api { status: 404, .. })) => {
                tracing::warn!("Satu playlist akun dilewati: {e}");
                own.insert(playlist.id.clone());
            }
            Err(e) => return Err(e),
        }
    }
    let _turn = s.gate.lock().await;
    if !s.api.signed_in() {
        return Err(CoreError::SignedOut);
    }
    repo.merge_saved("playlist", &others)?;
    repo.drop_missing_playlists(&linked, &own)?;
    let at = now();
    s.db.set_setting(SYNCED_AT, &at.to_string())?;
    Ok(at)
}

fn unique_ids<'a>(ids: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.filter(|id| seen.insert(id.as_str())).cloned().collect()
}

async fn create(s: &Services, name: &str, tracks: &[Track]) -> Result<()> {
    let ids = unique_ids(tracks.iter().map(|t| &t.video_id));
    let remote = s.api.create_account_playlist(name, &ids).await?;
    let playlists = PlaylistRepository::new(&s.db);
    let made = playlists.create(name, None)?;
    SyncRepository::new(&s.db).link_playlist(&made.id, &remote, false)?;
    tracks.iter().try_for_each(|t| playlists.add_track(&made.id, t))
}

/// Mengirim playlist yang selama ini hanya ada di perangkat.
async fn upload(s: &Services, id: &str, name: &str) -> Result<()> {
    let repo = SyncRepository::new(&s.db);
    let rows = repo.playlist_rows(id)?;
    let remote = s.api.create_account_playlist(name, &unique_ids(rows.iter().map(|r| &r.0))).await?;
    repo.link_playlist(id, &remote, true)
}

async fn add(s: &Services, id: &str, remote: &str, tracks: &[Track]) -> Result<()> {
    let (repo, playlists) = (SyncRepository::new(&s.db), PlaylistRepository::new(&s.db));
    let rows = repo.playlist_rows(id)?;
    let new: Vec<&Track> = tracks.iter().filter(|t| rows.iter().all(|r| r.0 != t.video_id)).collect();
    for part in unique_ids(new.iter().map(|t| &t.video_id)).chunks(EDITS_AT_ONCE) {
        let edits: Vec<_> = part.iter().map(|id| PlaylistEdit::Add { video_id: id.clone() }).collect();
        let added = s.api.edit_account_playlist(remote, &edits).await?;
        new.iter().filter(|t| part.contains(&t.video_id)).try_for_each(|t| playlists.add_track(id, t))?;
        repo.set_row_ids(id, &added)?;
    }
    Ok(())
}

/// `rows` adalah isi playlist saat pengguna bertindak; perubahan lain bisa sudah berjalan sejak itu.
async fn change(s: &Services, id: &str, remote: &str, change: PlaylistChange, mut rows: Vec<(String, Option<String>)>) -> Result<()> {
    let (repo, playlists) = (SyncRepository::new(&s.db), PlaylistRepository::new(&s.db));
    let send = |edits: Vec<PlaylistEdit>| async move { s.api.edit_account_playlist(remote, &edits).await.map(|_| ()) };
    if !matches!(change, PlaylistChange::Rename(_)) && rows.iter().any(|r| r.1.is_none()) {
        // Playlist yang baru dibuat belum punya ID baris.
        let list = s.api.account_playlist(remote).await?;
        let ids: Vec<_> = list.tracks.into_iter().filter_map(|t| Some((t.track.video_id, t.set_id?))).collect();
        repo.set_row_ids(id, &ids)?;
        for row in rows.iter_mut().filter(|r| r.1.is_none()) {
            row.1 = ids.iter().find(|(video, _)| *video == row.0).map(|(_, set)| set.clone());
        }
    }
    match change {
        PlaylistChange::Rename(name) => {
            send(vec![PlaylistEdit::Rename(name.clone())]).await?;
            playlists.rename(id, &name)
        }
        PlaylistChange::Remove(video_id) => {
            // Lagu tanpa ID baris tidak ada di akun, jadi cukup dihapus di perangkat.
            let sets = rows.into_iter().filter(|r| r.0 == video_id).filter_map(|r| r.1);
            let edits: Vec<_> = sets.map(|set_id| PlaylistEdit::Remove { video_id: video_id.clone(), set_id }).collect();
            if !edits.is_empty() {
                send(edits).await?;
            }
            playlists.remove_track(id, &video_id)
        }
        PlaylistChange::Move { from, to } => {
            if from >= rows.len() || to >= rows.len() || from == to {
                return Ok(());
            }
            let Some(set_id) = rows.remove(from).1 else {
                return Err(CoreError::NotFound("This song is not in the account playlist".into()));
            };
            let before = rows[to..].iter().find_map(|r| r.1.clone());
            send(vec![PlaylistEdit::Move { set_id: set_id.clone(), before: before.clone() }]).await?;
            let rows = repo.playlist_rows(id)?;
            let at = |set: &String| rows.iter().position(|r| r.1.as_ref() == Some(set));
            let Some(from) = at(&set_id) else { return Ok(()) };
            let to = before.as_ref().and_then(at).unwrap_or(rows.len());
            playlists.move_track(id, from, if to > from { to - 1 } else { to })
        }
    }
}

// ---- Tindakan pengguna

fn explain(e: &CoreError) -> String {
    match e {
        CoreError::SignedOut => T::AccountExpired.s().into(),
        CoreError::Network(_) => T::AccountOffline.s().into(),
        e => T::AccountFailed.with(e),
    }
}

impl Store {
    /// Perubahan di RefTune dikirim ke akun. Tetap benar saat sesi habis, supaya koleksi tidak berbeda diam-diam.
    pub fn is_linked(&self) -> bool {
        self.account.profile.is_some()
    }

    pub fn session_ended(&self) -> bool {
        self.is_linked() && !self.services.api.signed_in()
    }

    pub fn remote_id(&self, playlist: &str) -> Option<String> {
        self.playlists.iter().find(|p| p.id == playlist)?.remote_playlist_id.clone()
    }

    /// Satu per satu menurut urutan klik. `done` berjalan setelah koleksi dimuat ulang.
    fn send_change<F>(&self, cx: &mut Context<Self>, work: impl FnOnce(Services) -> F, done: impl FnOnce(&mut Self, Result<()>, &mut Context<Self>) + 'static)
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        let (answer, result) = oneshot::channel();
        let work = work(self.services.clone());
        let _ = self.account.jobs.send(Box::pin(async move {
            let _ = answer.send(work.await);
        }));
        cx.spawn(async move |this, cx| {
            let result = result.await.unwrap_or_else(|_| Err(CoreError::InvalidState("the change was interrupted".into())));
            let _ = this.update(cx, |store, cx| done(store, result, cx));
        })
        .detach();
    }

    fn report(&mut self, result: Result<()>, cx: &mut Context<Self>) -> bool {
        self.library_changed(cx);
        if let Err(e) = &result {
            self.fail(explain(e), cx);
        }
        result.is_ok()
    }

    /// Mengirim keadaan suka yang sudah tampil di layar, dan mengembalikannya bila ditolak.
    pub fn send_like(&mut self, video_id: &str, liked: bool, cx: &mut Context<Self>) {
        let turn = self.account.likes.entry(video_id.into()).or_default();
        *turn += 1;
        let (turn, id, sent) = (*turn, video_id.to_string(), video_id.to_string());
        self.send_change(
            cx,
            move |s| async move { s.api.set_liked(&sent, liked).await },
            move |store, result, cx| {
                if store.account.likes.get(&id) != Some(&turn) {
                    return;
                }
                store.account.likes.remove(&id);
                let tracks = TrackRepository::new(&store.services.db);
                let saved = tracks.set_liked(&id, liked == result.is_ok(), result.is_ok());
                store.check(saved, cx);
                if result.is_err() {
                    store.report(result, cx);
                }
            },
        );
    }

    pub fn send_saved(&self, item: &CatalogItem, saved: bool, cx: &mut Context<Self>) {
        let Some(row) = saved_item(item) else { return };
        let (item, sent) = (item.clone(), row.clone());
        self.send_change(
            cx,
            move |s| async move {
                s.api.set_saved(&item, saved).await?;
                SavedRepository::new(&s.db).set(&sent, saved, true)
            },
            move |store, result, cx| {
                if store.report(result, cx) && !saved && store.is_pinned(&row.kind, &row.browse_id) {
                    store.toggle_pin(&row.kind, &row.browse_id, cx);
                }
            },
        );
    }

    pub fn send_new_playlist(&self, name: &str, tracks: &[Track], cx: &mut Context<Self>) {
        let (name, shown, tracks, empty) = (name.to_string(), name.to_string(), tracks.to_vec(), tracks.is_empty());
        self.send_change(
            cx,
            move |s| async move { create(&s, &name, &tracks).await },
            move |store, result, cx| {
                if store.report(result, cx) && !empty {
                    store.toast(T::AddedToPlaylist.with(shown), cx);
                }
            },
        );
    }

    pub fn upload_playlist(&self, id: &str, name: &str, cx: &mut Context<Self>) {
        let (id, name) = (id.to_string(), name.to_string());
        self.send_change(
            cx,
            move |s| async move { upload(&s, &id, &name).await },
            |store, result, cx| {
                if store.report(result, cx) {
                    store.toast(T::PlaylistUploaded.s(), cx);
                }
            },
        );
    }

    pub fn send_tracks(&self, id: &str, remote: String, tracks: &[Track], cx: &mut Context<Self>) {
        let name = self.playlists.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
        let (id, tracks) = (id.to_string(), tracks.to_vec());
        self.send_change(
            cx,
            move |s| async move { add(&s, &id, &remote, &tracks).await },
            move |store, result, cx| {
                if store.report(result, cx) {
                    store.toast(T::AddedToPlaylist.with(name), cx);
                }
            },
        );
    }

    pub fn send_playlist_change(&mut self, id: &str, remote: String, wanted: PlaylistChange, cx: &mut Context<Self>) {
        let rows = SyncRepository::new(&self.services.db).playlist_rows(id);
        let Some(rows) = self.check(rows, cx) else { return };
        let id = id.to_string();
        self.send_change(
            cx,
            move |s| async move { change(&s, &id, &remote, wanted, rows).await },
            |store, result, cx| {
                store.report(result, cx);
            },
        );
    }

    pub fn send_playlist_delete(&self, id: &str, remote: String, cx: &mut Context<Self>) {
        let (id, gone) = (id.to_string(), id.to_string());
        self.send_change(
            cx,
            move |s| async move {
                s.api.delete_account_playlist(&remote).await?;
                PlaylistRepository::new(&s.db).delete(&gone)
            },
            move |store, result, cx| {
                if store.report(result, cx) && store.is_pinned("local", &id) {
                    store.toggle_pin("local", &id, cx);
                }
            },
        );
    }

    /// Membuka jendela login Google. Yang mengetik di sana hanya pengguna.
    pub fn sign_in(&mut self, cx: &mut Context<Self>) {
        if self.account.busy.replace(T::SigningIn).is_some() {
            return;
        }
        cx.notify();
        let services = self.services.clone();
        let task = tokio::spawn(async move {
            let cookies = tokio::task::spawn_blocking(reftune_os::sign_in).await.map_err(|e| CoreError::InvalidState(e.to_string()))??;
            let Some(cookies) = cookies else { return Ok(None) };
            let _turn = services.gate.lock().await;
            enter(&services, &cookies).await.map(Some)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |store, cx| {
                store.account.busy = None;
                match result {
                    Ok(Ok(Some(profile))) => {
                        store.account.profile = Some(profile);
                        store.library_changed(cx);
                        store.sync(cx);
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(e)) => store.fail(T::SignInFailed.with(e), cx),
                    Err(e) => store.fail(T::SignInFailed.with(e), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn sync_if_old(&mut self, cx: &mut Context<Self>) {
        if self.is_linked() && !self.session_ended() && self.account.synced_at.is_none_or(|at| (now() - at).abs() > SYNC_EVERY_SECS) {
            self.sync(cx);
        }
    }

    pub fn sync(&mut self, cx: &mut Context<Self>) {
        if !self.is_linked() || self.account.busy.replace(T::Syncing).is_some() {
            return;
        }
        cx.notify();
        let services = self.services.clone();
        let task = tokio::spawn(async move { sync(&services).await });
        cx.spawn(async move |this, cx| {
            let result = task.await.unwrap_or_else(|e| Err(CoreError::InvalidState(e.to_string())));
            let _ = this.update(cx, |store, cx| {
                store.account.busy = None;
                match result {
                    Ok(at) => store.account.synced_at = Some(at),
                    Err(e) => {
                        tracing::warn!("Sinkron berhenti: {e}");
                        if matches!(e, CoreError::SignedOut) {
                            let _ = store.services.api.set_account(None);
                        }
                        store.fail(T::SyncFailed.with(explain(&e)), cx);
                    }
                }
                store.library_changed(cx);
            });
        })
        .detach();
    }

    /// Akunnya sendiri tidak disentuh; hanya salinannya di perangkat ini yang dihapus.
    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        if self.account.busy.replace(T::SigningOut).is_some() {
            return;
        }
        cx.notify();
        self.send_change(
            cx,
            |s| async move { leave(&s) },
            |store, result, cx| {
                store.account.busy = None;
                if store.report(result, cx) {
                    (store.account.profile, store.account.synced_at) = (None, None);
                }
                cx.notify();
            },
        );
    }

    /// "5 menit lalu"
    pub fn synced_ago(&self) -> String {
        let Some(at) = self.account.synced_at else { return T::Never.s().into() };
        match (now() - at).max(0) / 60 {
            0 => T::JustNow.s().into(),
            m @ 1..60 => T::MinutesAgo.with(m),
            m @ 60..1440 => T::HoursAgo.with(m / 60),
            m => T::DaysAgo.with(m / 1440),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reftune_innertube::{InnerTubeClient, LyricsService};
    use reftune_storage::CacheManager;
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Akun palsu yang menjawab dari `answer(endpoint, body)`.
    async fn services(name: &str, answer: impl Fn(&str, &Value) -> (u16, Value) + Send + 'static) -> Services {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let (path, body) = loop {
                    stream.read_buf(&mut request).await.unwrap();
                    let text = String::from_utf8_lossy(&request).to_string();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                    if let Ok(body) = serde_json::from_str(body) {
                        let path = head.split_whitespace().nth(1).unwrap().split('?').next().unwrap();
                        break (path.trim_start_matches("/youtubei/v1/").to_string(), body);
                    }
                };
                let (status, page) = answer(&path, &body);
                let page = page.to_string();
                let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", page.len());
                stream.write_all((head + &page).as_bytes()).await.unwrap();
            }
        });
        let api = InnerTubeClient::with_locale("ID", "id").with_origin(origin);
        api.set_account(Some("SAPISID=kunci")).unwrap();
        let dir = std::env::temp_dir().join(format!("reftune-akun-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::in_memory().unwrap();
        let cache = Arc::new(CacheManager::at(dir.join("cache"), db.clone()).unwrap());
        Services { api, db, cache, lyrics: Arc::new(LyricsService::new()), dir, gate: Arc::default() }
    }

    fn runs(text: &str) -> Value {
        json!({"runs": [{"text": text}]})
    }

    fn list(title: &str, owned: bool, songs: &[(&str, &str)]) -> Value {
        let header = json!({"musicResponsiveHeaderRenderer": {"title": runs(title)}});
        let rows: Vec<_> = songs
            .iter()
            .map(|(id, set)| {
                json!({"musicResponsiveListItemRenderer": {
                    "playlistItemData": {"videoId": id, "playlistSetVideoId": set},
                    "flexColumns": [{"musicResponsiveListItemFlexColumnRenderer": {"text": runs(id)}}]
                }})
            })
            .collect();
        let header = if owned { json!({"musicEditablePlaylistDetailHeaderRenderer": header}) } else { header };
        json!({"header": header, "musicPlaylistShelfRenderer": {"contents": rows}})
    }

    fn cards(ids: &[&str]) -> Value {
        let card = |id: &&str| {
            json!({"musicTwoRowItemRenderer": {"title": runs(id), "subtitle": runs(""), "navigationEndpoint": {"browseEndpoint": {
                "browseId": format!("VL{id}"),
                "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": "MUSIC_PAGE_TYPE_PLAYLIST"}}
            }}}})
        };
        json!({"items": ids.iter().map(card).collect::<Vec<_>>(), "new": {"createPlaylistEndpoint": {}}})
    }

    fn names(s: &Services) -> Vec<String> {
        PlaylistRepository::new(&s.db).get_all().unwrap().into_iter().filter(|p| p.id != "favorites").map(|p| p.name).collect()
    }

    fn songs(s: &Services, id: &str) -> String {
        SyncRepository::new(&s.db).playlist_rows(id).unwrap().into_iter().map(|r| r.0).collect()
    }

    #[tokio::test]
    async fn sync_brings_the_account_in_and_a_broken_read_removes_nothing() {
        let round = Arc::new(Mutex::new(1));
        let now = round.clone();
        let s = services("sinkron", move |_, body| {
            let empty = json!({"messageRenderer": {}});
            let round = *now.lock().unwrap();
            match body["browseId"].as_str().unwrap_or_default() {
                "VLLM" => (200, list("Suka", false, &[("a", "1"), ("b", "2")])),
                "FEmusic_liked_playlists" => (200, cards(if round < 3 { &["LM", "PL1", "PL2", "PL3"] } else { &["LM", "PL2", "PL3"] })),
                "VLPL1" => (200, list("Satu", true, &[("a", "1")])),
                "VLPL2" if round == 2 => (500, json!({})),
                "VLPL2" => (200, list("Dua", true, &[("a", "1"), ("b", "2")])),
                "VLPL3" => (200, list("Orang lain", false, &[("c", "1")])),
                _ => (200, empty),
            }
        })
        .await;
        PlaylistRepository::new(&s.db).create("Hanya di sini", None).unwrap();
        sync(&s).await.unwrap();
        assert_eq!(names(&s), ["Hanya di sini", "Satu", "Dua"]);
        assert_eq!(TrackRepository::new(&s.db).get_liked_tracks().unwrap().len(), 2);
        assert_eq!(SavedRepository::new(&s.db).all().unwrap()[0].browse_id, "PL3");

        *round.lock().unwrap() = 2;
        assert!(sync(&s).await.is_err());
        assert_eq!((names(&s).len(), songs(&s, "yt_PL2").as_str()), (3, "ab"));

        *round.lock().unwrap() = 3;
        sync(&s).await.unwrap();
        assert_eq!(names(&s), ["Hanya di sini", "Dua"]);
        leave(&s).unwrap();
        assert_eq!(names(&s), ["Hanya di sini"]);
        assert!(matches!(sync(&s).await, Err(CoreError::SignedOut)));
    }

    #[tokio::test]
    async fn edits_reach_the_account_first_and_refused_ones_change_nothing() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let (log, refuse) = (sent.clone(), Arc::new(Mutex::new(false)));
        let refusing = refuse.clone();
        let s = services("ubah", move |path, body| {
            if path == "browse" {
                return (200, list("Baru", true, &[("a", "1"), ("b", "2"), ("c", "3")]));
            }
            if *refusing.lock().unwrap() {
                return (200, json!({"status": "STATUS_FAILED"}));
            }
            log.lock().unwrap().push(if path == "playlist/create" { body["videoIds"].clone() } else { body["actions"].clone() });
            let added = json!({"playlistEditVideoAddedResultData": {"videoId": "d", "setVideoId": "4"}});
            (200, json!({"status": "STATUS_SUCCEEDED", "playlistId": "PL", "results": [added]}))
        })
        .await;
        let track = |id: &str| Track::placeholder(id);
        create(&s, "Baru", &[track("a"), track("b"), track("a"), track("c")]).await.unwrap();
        let id = PlaylistRepository::new(&s.db).get_all().unwrap().into_iter().find(|p| p.name == "Baru").unwrap().id;
        let rows = || SyncRepository::new(&s.db).playlist_rows(&id).unwrap();

        // Dua klik cepat dari tampilan yang sama: yang kedua dihitung dari isi terbaru.
        let seen = rows();
        change(&s, &id, "PL", PlaylistChange::Move { from: 2, to: 0 }, seen.clone()).await.unwrap();
        assert_eq!(songs(&s, &id), "cab");
        change(&s, &id, "PL", PlaylistChange::Move { from: 0, to: 2 }, seen).await.unwrap();
        assert_eq!(songs(&s, &id), "cba");
        add(&s, &id, "PL", &[track("a"), track("d")]).await.unwrap();
        change(&s, &id, "PL", PlaylistChange::Remove("d".into()), rows()).await.unwrap();
        assert_eq!(songs(&s, &id), "cba");
        assert_eq!(
            json!(*sent.lock().unwrap()),
            json!([
                ["a", "b", "c"],
                [{"action": "ACTION_MOVE_VIDEO_BEFORE", "setVideoId": "3", "movedSetVideoIdSuccessor": "1"}],
                [{"action": "ACTION_MOVE_VIDEO_BEFORE", "setVideoId": "1"}],
                [{"action": "ACTION_ADD_VIDEO", "addedVideoId": "d", "dedupeOption": "DEDUPE_OPTION_SKIP"}],
                [{"action": "ACTION_REMOVE_VIDEO", "removedVideoId": "d", "setVideoId": "4"}]
            ])
        );

        *refuse.lock().unwrap() = true;
        for wanted in [PlaylistChange::Move { from: 0, to: 1 }, PlaylistChange::Remove("a".into()), PlaylistChange::Rename("X".into())] {
            assert!(change(&s, &id, "PL", wanted, rows()).await.is_err());
        }
        assert!(add(&s, &id, "PL", &[track("e")]).await.is_err() && create(&s, "Lain", &[]).await.is_err());
        assert_eq!((songs(&s, &id).as_str(), names(&s)), ("cba", vec!["Baru".to_string()]));
    }
}
