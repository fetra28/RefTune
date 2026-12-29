//! Akun YouTube Music. Hanya permintaan di sini, Beranda, dan isi playlist yang memakai akun;
//! pemutaran dan pencarian selalu anonim.
use crate::catalog::{all, card_item, continuation, header, list_items, row_item, text, track};
use crate::client::InnerTubeClient;
use reftune_core::{CatalogItem, CoreError, Result, Track};
use reqwest::header::HeaderValue;
use serde_json::{json, Value};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const MUSIC_ORIGIN: &str = "https://music.youtube.com";
/// Pengaman terhadap halaman lanjutan yang tidak pernah berakhir.
const MAX_PAGES: usize = 100;
/// Permintaan akun sengaja dibuat jarang.
const PAGE_GAP: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 1 });
/// Lagu per permintaan saat mengisi playlist.
const ADD_AT_ONCE: usize = 100;

/// Sengaja tanpa `Debug`, supaya cookie tidak bisa tertulis di log.
pub struct Account {
    cookie: HeaderValue,
    key: String,
    visitor: Arc<OnceLock<String>>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Profile {
    /// Membedakan akun: ID kanal, atau namanya bila akun tidak punya kanal.
    pub id: String,
    pub name: String,
    pub photo_url: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LibraryKind {
    Playlists,
    Albums,
    Artists,
}

/// Satu lagu di playlist. Lagu yang sama bisa ada dua kali, jadi baris dikenali dari `set_id`.
#[derive(Clone, Debug)]
pub struct AccountTrack {
    pub track: Track,
    pub set_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct AccountPlaylist {
    pub id: String,
    pub title: String,
    /// Milik akun ini, jadi boleh diubah.
    pub owned: bool,
    pub tracks: Vec<AccountTrack>,
}

/// Satu perubahan pada playlist.
#[derive(Clone, Debug, PartialEq)]
pub enum PlaylistEdit {
    Add { video_id: String },
    Remove { video_id: String, set_id: String },
    /// Tanpa `before`, lagu dipindah ke akhir.
    Move { set_id: String, before: Option<String> },
    Rename(String),
}

impl PlaylistEdit {
    fn json(&self) -> Value {
        match self {
            Self::Add { video_id } => json!({"action": "ACTION_ADD_VIDEO", "addedVideoId": video_id, "dedupeOption": "DEDUPE_OPTION_SKIP"}),
            Self::Remove { video_id, set_id } => json!({"action": "ACTION_REMOVE_VIDEO", "removedVideoId": video_id, "setVideoId": set_id}),
            Self::Move { set_id, before: Some(before) } => {
                json!({"action": "ACTION_MOVE_VIDEO_BEFORE", "setVideoId": set_id, "movedSetVideoIdSuccessor": before})
            }
            Self::Move { set_id, before: None } => json!({"action": "ACTION_MOVE_VIDEO_BEFORE", "setVideoId": set_id}),
            Self::Rename(name) => json!({"action": "ACTION_SET_PLAYLIST_NAME", "playlistName": name}),
        }
    }
}

impl Account {
    fn parse(cookies: &str) -> Result<Self> {
        let invalid = || CoreError::InvalidState("The sign-in is incomplete".into());
        let value = |name: &str| cookies.split("; ").find_map(|c| c.split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v));
        let key = value("SAPISID").or_else(|| value("__Secure-3PAPISID")).ok_or_else(invalid)?.to_string();
        let mut cookie = HeaderValue::from_str(cookies).map_err(|_| invalid())?;
        cookie.set_sensitive(true);
        Ok(Self { cookie, key, visitor: Arc::default() })
    }

    /// Bentuk yang sama dengan yang dikirim situs YouTube Music.
    fn authorization(&self, seconds: u64) -> String {
        let hash = sha1_smol::Sha1::from(format!("{seconds} {} {MUSIC_ORIGIN}", self.key)).hexdigest();
        format!("SAPISIDHASH {seconds}_{hash}")
    }
}

impl InnerTubeClient {
    /// `None` untuk keluar. Berlaku untuk semua salinan klien ini.
    pub fn set_account(&self, cookies: Option<&str>) -> Result<()> {
        *self.account.write().expect("kunci akun") = cookies.map(Account::parse).transpose()?;
        Ok(())
    }

    pub fn signed_in(&self) -> bool {
        self.account.read().expect("kunci akun").is_some()
    }

    pub(crate) fn account_visitor(&self) -> Arc<OnceLock<String>> {
        self.account.read().expect("kunci akun").as_ref().map(|a| a.visitor.clone()).unwrap_or_default()
    }

    /// Permintaan yang hanya masuk akal dengan akun; sebagai tamu, koleksinya akan tampak kosong.
    async fn own(&self, endpoint: &str, query: &[(&str, &str)], body: Value) -> Result<Value> {
        if self.signed_in() { self.request(endpoint, query, body, true).await } else { Err(CoreError::SignedOut) }
    }

    pub async fn profile(&self) -> Result<Profile> {
        let page = self.own("account/account_menu", &[], json!({})).await?;
        let menu = all(&page, "activeAccountHeaderRenderer").into_iter().next().ok_or(CoreError::SignedOut)?;
        let name = text(&menu["accountName"]);
        let photo = menu["accountPhoto"]["thumbnails"].as_array().and_then(|t| t.last()?["url"].as_str()).map(str::to_string);
        let channel = all(&page, "browseId").into_iter().filter_map(Value::as_str).find(|id| id.starts_with("UC"));
        let id = channel.unwrap_or(&name).to_string();
        if name.is_empty() { Err(CoreError::SignedOut) } else { Ok(Profile { id, name, photo_url: photo }) }
    }

    /// Halaman pertama dan semua lanjutannya; `list` menunjuk daftar yang dilanjutkan. Gagal bila satu halaman saja tidak terbaca,
    /// karena daftar yang terpotong akan tampak seperti penghapusan.
    async fn all_pages(&self, first: Value, list: impl Fn(&Value) -> &Value) -> Result<Vec<Value>> {
        let mut next = continuation(list(&first));
        let mut pages = vec![first];
        while let Some(token) = next {
            if pages.len() == MAX_PAGES {
                return Err(CoreError::Extraction("The list is too long to sync".into()));
            }
            let query = [("ctoken", token.as_str()), ("continuation", token.as_str()), ("type", "next")];
            tokio::time::sleep(PAGE_GAP).await;
            let page = self.own("browse", &query, json!({"continuation": token})).await?;
            next = continuation(&page);
            pages.push(page);
        }
        Ok(pages)
    }

    pub async fn library(&self, kind: LibraryKind) -> Result<Vec<CatalogItem>> {
        let id = match kind {
            LibraryKind::Playlists => "FEmusic_liked_playlists",
            LibraryKind::Albums => "FEmusic_liked_albums",
            LibraryKind::Artists => "FEmusic_library_corpus_artists",
        };
        let first = self.own("browse", &[], json!({"browseId": id})).await?;
        let pages = self.all_pages(first, |page| page).await?;
        let cards = pages.iter().flat_map(|page| all(page, "musicTwoRowItemRenderer")).filter_map(card_item);
        let rows = pages.iter().flat_map(list_items).filter_map(row_item);
        let wanted = |item: &CatalogItem| {
            matches!(
                (kind, item),
                (LibraryKind::Playlists, CatalogItem::Playlist(_)) | (LibraryKind::Albums, CatalogItem::Album(_)) | (LibraryKind::Artists, CatalogItem::Artist(_))
            )
        };
        let items: Vec<_> = cards.chain(rows).filter(wanted).collect();
        if items.is_empty() { confirm_empty(&pages[0])? }
        Ok(items)
    }

    /// `LM` adalah lagu yang disukai. Isi playlist orang lain tidak ikut dibaca.
    pub async fn account_playlist(&self, id: &str) -> Result<AccountPlaylist> {
        // Saran lagu di bawah playlist bukan bagian dari isinya.
        fn shelf(page: &Value) -> &Value {
            all(page, "musicPlaylistShelfRenderer").into_iter().next().unwrap_or(&Value::Null)
        }
        let first = self.own("browse", &[], json!({"browseId": format!("VL{id}")})).await?;
        let title = text(&header(&first)?["title"]);
        let owned = !all(&first, "musicEditablePlaylistDetailHeaderRenderer").is_empty();
        if !owned && id != "LM" {
            return Ok(AccountPlaylist { id: id.to_string(), title, owned, tracks: Vec::new() });
        }
        let pages = self.all_pages(first, shelf).await?;
        let shelves = std::iter::once(shelf(&pages[0])).chain(pages.iter().skip(1));
        let mut tracks = Vec::new();
        for item in shelves.flat_map(list_items) {
            let set_id = item["playlistItemData"]["playlistSetVideoId"].as_str().map(str::to_string);
            tracks.extend(track(item).map(|track| AccountTrack { track, set_id }));
        }
        if id == "LM" && tracks.is_empty() { confirm_empty(&pages[0])? }
        Ok(AccountPlaylist { id: id.to_string(), title, owned, tracks })
    }

    pub async fn set_liked(&self, video_id: &str, liked: bool) -> Result<()> {
        self.rate(json!({"videoId": video_id}), liked).await
    }

    async fn rate(&self, target: Value, liked: bool) -> Result<()> {
        let endpoint = if liked { "like/like" } else { "like/removelike" };
        self.change(endpoint, json!({"target": target})).await.map(|_| ())
    }

    /// Menyimpan atau menghapus album, artis, atau playlist orang lain dari koleksi akun.
    pub async fn set_saved(&self, item: &CatalogItem, saved: bool) -> Result<()> {
        match item {
            CatalogItem::Track(track) => self.set_liked(&track.video_id, saved).await,
            CatalogItem::Artist(artist) => {
                let endpoint = if saved { "subscription/subscribe" } else { "subscription/unsubscribe" };
                self.change(endpoint, json!({"channelIds": [artist.id]})).await.map(|_| ())
            }
            CatalogItem::Playlist(playlist) => self.rate(json!({"playlistId": playlist.id}), saved).await,
            CatalogItem::Album(album) => {
                // Album disimpan lewat ID playlist audionya, bukan ID halamannya.
                let page = self.own("browse", &[], json!({"browseId": album.id})).await?;
                let id = all(header(&page)?, "playlistId").into_iter().filter_map(Value::as_str).find(|id| id.starts_with("OLAK"));
                let id = id.ok_or_else(|| CoreError::Extraction("This album cannot be saved to an account".into()))?;
                self.rate(json!({"playlistId": id}), saved).await
            }
        }
    }

    /// Playlist privat baru; mengembalikan ID-nya.
    pub async fn create_account_playlist(&self, title: &str, video_ids: &[String]) -> Result<String> {
        let (first, rest) = video_ids.split_at(video_ids.len().min(ADD_AT_ONCE));
        let made = self.change("playlist/create", json!({"title": title, "privacyStatus": "PRIVATE", "videoIds": first})).await?;
        let id = made["playlistId"].as_str().ok_or_else(|| CoreError::Extraction("YouTube Music did not return the new playlist".into()))?;
        for ids in rest.chunks(ADD_AT_ONCE) {
            let edits: Vec<_> = ids.iter().map(|id| PlaylistEdit::Add { video_id: id.clone() }).collect();
            self.edit_account_playlist(id, &edits).await?;
        }
        Ok(id.to_string())
    }

    /// Mengembalikan `(videoId, setVideoId)` lagu yang ditambahkan.
    pub async fn edit_account_playlist(&self, id: &str, edits: &[PlaylistEdit]) -> Result<Vec<(String, String)>> {
        let actions: Vec<_> = edits.iter().map(PlaylistEdit::json).collect();
        let done = self.change("browse/edit_playlist", json!({"playlistId": id, "actions": actions})).await?;
        let added = all(&done, "playlistEditVideoAddedResultData").into_iter();
        Ok(added.filter_map(|a| Some((a["videoId"].as_str()?.to_string(), a["setVideoId"].as_str()?.to_string()))).collect())
    }

    pub async fn delete_account_playlist(&self, id: &str) -> Result<()> {
        self.change("playlist/delete", json!({"playlistId": id})).await.map(|_| ())
    }

    async fn change(&self, endpoint: &str, body: Value) -> Result<Value> {
        let done = self.own(endpoint, &[], body).await?;
        match done["status"].as_str() {
            Some("STATUS_FAILED") => Err(CoreError::Extraction("YouTube Music did not accept the change".into())),
            _ => Ok(done),
        }
    }

    pub(crate) fn sign(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let account = self.account.read().expect("kunci akun");
        let Some(account) = account.as_ref() else { return request };
        let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
        request
            .header(reqwest::header::COOKIE, account.cookie.clone())
            .header(reqwest::header::AUTHORIZATION, account.authorization(now))
            .header("x-origin", MUSIC_ORIGIN)
            .header("x-goog-authuser", "0")
    }
}

/// Daftar kosong hanya dipercaya bila YouTube sendiri yang mengatakannya: ada pesan "belum ada isi",
/// atau tombol untuk membuat playlist pertama. Selain itu format halamannya mungkin berubah.
fn confirm_empty(page: &Value) -> Result<()> {
    if ["messageRenderer", "createPlaylistEndpoint"].iter().any(|key| !all(page, key).is_empty()) {
        return Ok(());
    }
    Err(CoreError::Extraction("The library page has an unknown format".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_matches_a_known_value() {
        let account = Account::parse("SID=a; SAPISID=kunci; HSID=b").unwrap();
        // printf '1700000000 kunci https://music.youtube.com' | sha1sum
        assert_eq!(account.authorization(1_700_000_000), "SAPISIDHASH 1700000000_6f8fa4c5eb7dfbe9783578f5e0a861eaed73741e");
        assert!(Account::parse("SID=a").is_err());
        assert!(!format!("{:?}", account.cookie).contains("kunci"));
    }

    fn row(id: &str, set: &str) -> Value {
        json!({"musicResponsiveListItemRenderer": {
            "playlistItemData": {"videoId": id, "playlistSetVideoId": set},
            "flexColumns": [{"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": id}]}}}]
        }})
    }

    fn signed(answer: impl Fn(&str) -> (u16, Value) + Send + 'static) -> InnerTubeClient {
        let origin = crate::catalog::tests::serve(move |request| {
            let (status, page) = answer(request);
            (status, page.to_string())
        });
        let api = InnerTubeClient::with_locale("ID", "id").with_origin(origin);
        api.set_account(Some("SAPISID=kunci")).unwrap();
        api
    }

    #[tokio::test]
    async fn playlists_are_read_completely_or_not_at_all() {
        let api = signed(|request| {
            let more = |token: &str| json!({"continuationCommand": {"token": token}});
            let page = |shelf: Value| json!({
                "musicEditablePlaylistDetailHeaderRenderer": {"musicResponsiveHeaderRenderer": {"title": {"runs": [{"text": "P"}]}}},
                "musicPlaylistShelfRenderer": shelf,
                // Saran di bawah playlist punya daftar dan lanjutannya sendiri.
                "musicShelfRenderer": {"contents": [row("saran", "s")], "next": more("saran")}
            });
            match () {
                _ if request.contains("hal-2") => (200, json!([row("a", "3")])),
                _ if request.contains("putus") => (500, json!({})),
                _ if request.contains("VLutuh") => (200, page(json!([row("a", "1"), row("b", "2"), more("hal-2")]))),
                _ if request.contains("VLrusak") => (200, page(json!([row("a", "1"), more("putus")]))),
                _ if request.contains("VLLM") => (200, page(json!([]))),
                _ => (200, json!({})),
            }
        });
        let list = api.account_playlist("utuh").await.unwrap();
        let rows: Vec<_> = list.tracks.iter().map(|t| (t.track.video_id.as_str(), t.set_id.as_deref().unwrap())).collect();
        assert_eq!((list.owned, rows), (true, vec![("a", "1"), ("b", "2"), ("a", "3")]));
        assert!(api.account_playlist("rusak").await.is_err());
        assert!(api.account_playlist("LM").await.is_err(), "kosong tanpa pesan dari YouTube bukan daftar kosong");
        assert!(api.library(LibraryKind::Albums).await.is_err());
    }

    #[tokio::test]
    async fn each_edit_sends_one_small_change() {
        let api = signed(|request| {
            if request.contains("gagal") {
                return (200, json!({"status": "STATUS_FAILED"}));
            }
            let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(body["actions"], json!([
                {"action": "ACTION_ADD_VIDEO", "addedVideoId": "a", "dedupeOption": "DEDUPE_OPTION_SKIP"},
                {"action": "ACTION_REMOVE_VIDEO", "removedVideoId": "b", "setVideoId": "2"},
                {"action": "ACTION_MOVE_VIDEO_BEFORE", "setVideoId": "3", "movedSetVideoIdSuccessor": "1"},
                {"action": "ACTION_SET_PLAYLIST_NAME", "playlistName": "Baru"}
            ]));
            (200, json!({"status": "STATUS_SUCCEEDED", "playlistEditResults": [{"playlistEditVideoAddedResultData": {"videoId": "a", "setVideoId": "9"}}]}))
        });
        let edits = [
            PlaylistEdit::Add { video_id: "a".into() },
            PlaylistEdit::Remove { video_id: "b".into(), set_id: "2".into() },
            PlaylistEdit::Move { set_id: "3".into(), before: Some("1".into()) },
            PlaylistEdit::Rename("Baru".into()),
        ];
        assert_eq!(api.edit_account_playlist("PL", &edits).await.unwrap(), [("a".to_string(), "9".to_string())]);
        assert!(api.edit_account_playlist("gagal", &edits).await.is_err());
        api.set_account(None).unwrap();
        assert!(matches!(api.delete_account_playlist("PL").await, Err(CoreError::SignedOut)));
    }
}
