//! Update otomatis dari GitHub Releases. Installer hanya dijalankan bila ditandatangani kunci milik RefTune,
//! yang tidak disimpan di GitHub; lihat `scripts/tanda-tangan.sh`.
use crate::i18n::T;
use crate::store::Store;
use anyhow::{ensure, Context as _, Result};
use gpui_kit::Context;
use reftune_storage::Database;
use ring::digest::{Context as Hasher, SHA256};
use ring::signature::{UnparsedPublicKey, ED25519};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

const RELEASES: &str = "https://github.com/fetra28/RefTune/releases";
/// Berformat SPKI; 32 byte terakhirnya kunci Ed25519.
const KEY: &[u8; 44] = include_bytes!("../../../installer/update-key.der");
const MAX_BYTES: u64 = 500 << 20;
const EVERY: Duration = Duration::from_secs(24 * 3600);

#[derive(Default)]
pub struct Update {
    /// `None` bila RefTune tidak dipasang lewat installer.
    source: Option<Source>,
    pub busy: bool,
    pub ready: Option<Installer>,
}

#[derive(Clone)]
struct Source {
    http: reqwest::Client,
    releases: String,
    key: Vec<u8>,
    dir: PathBuf,
    current: String,
}

/// Installer yang sudah diunduh dan tanda tangannya cocok.
#[derive(Clone)]
pub struct Installer {
    pub version: String,
    path: PathBuf,
    signature: Vec<u8>,
}

/// Versi beta berada sebelum versi jadinya.
fn order(version: &str) -> Option<([u64; 3], bool)> {
    let (numbers, beta) = version.split_once('-').map_or((version, false), |(numbers, _)| (numbers, true));
    let numbers = numbers.split('.').map(|n| n.parse().ok()).collect::<Option<Vec<_>>>()?;
    Some((numbers.try_into().ok()?, !beta))
}

fn is_newer(version: &str, current: &str) -> bool {
    order(version).is_some_and(|new| new.1 && order(current).is_some_and(|now| new > now))
}

/// Versinya ikut ditandatangani, supaya installer lama tidak dapat disajikan sebagai versi baru.
fn signed(key: &[u8], version: &str, hash: &[u8], signature: &[u8]) -> Result<()> {
    let hash: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    let valid = UnparsedPublicKey::new(&ED25519, key).verify(format!("RefTune {version} {hash}\n").as_bytes(), signature);
    valid.ok().context("the signature does not match")
}

fn hash(path: &Path) -> Result<Vec<u8>> {
    struct Sink(Hasher);
    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut sink = Sink(Hasher::new(&SHA256));
    std::io::copy(&mut File::open(path)?, &mut sink)?;
    Ok(sink.0.finish().as_ref().to_vec())
}

impl Source {
    fn new(data: &Path) -> Option<Self> {
        if !cfg!(windows) || !std::env::current_exe().ok()?.with_file_name("unins000.exe").exists() {
            return None;
        }
        #[allow(unused_mut)]
        let mut source = Self::at(RELEASES.into(), KEY[12..].to_vec(), data.join("update"), env!("CARGO_PKG_VERSION"))?;
        // Pengujian dari pasang sampai terbuka lagi memakai server dan kunci sendiri.
        #[cfg(feature = "driver")]
        if let (Ok(releases), Ok(key)) = (std::env::var("REFTUNE_TEST_RELEASES"), std::env::var("REFTUNE_TEST_KEY")) {
            (source.releases, source.key) = (releases, fs::read(key).ok()?[12..].to_vec());
        }
        Some(source)
    }

    fn at(releases: String, key: Vec<u8>, dir: PathBuf, current: &str) -> Option<Self> {
        let http = reqwest::Client::builder()
            .user_agent("RefTune")
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .build()
            .ok()?;
        Some(Self { http, releases, key, dir, current: current.into() })
    }

    /// Mengunduh versi yang lebih baru, bila ada.
    async fn fetch(&self) -> Result<Option<Installer>> {
        // GitHub mengalihkan alamat ini ke `releases/tag/v1.2.3`; draf dan beta tidak ikut.
        let latest = self.http.head(format!("{}/latest", self.releases)).send().await?.error_for_status()?;
        let version = latest.url().path().rsplit('/').next().and_then(|tag| tag.strip_prefix('v')).context("no release found")?.to_string();
        if !is_newer(&version, &self.current) {
            // Sisa update yang sudah terpasang.
            let _ = fs::remove_dir_all(&self.dir);
            return Ok(None);
        }
        let name = format!("RefTune-{version}-windows-x64-setup.exe");
        let url = format!("{}/download/v{version}/{name}", self.releases);
        let signature = self.http.get(format!("{url}.sig")).send().await?.error_for_status()?.bytes().await?.to_vec();
        let installer = Installer { version, path: self.dir.join(&name), signature };
        if self.verify(&installer).is_ok() {
            return Ok(Some(installer));
        }

        fs::create_dir_all(&self.dir)?;
        let part = installer.path.with_extension("part");
        let result = self.download(&url, &part, &installer).await;
        if result.is_err() {
            let _ = fs::remove_file(&part);
        }
        result?;
        fs::rename(&part, &installer.path)?;
        Ok(Some(installer))
    }

    async fn download(&self, url: &str, part: &Path, installer: &Installer) -> Result<()> {
        let mut response = self.http.get(url).send().await?.error_for_status()?;
        let (mut file, mut hasher, mut size) = (File::create(part)?, Hasher::new(&SHA256), 0);
        while let Some(bytes) = response.chunk().await? {
            size += bytes.len() as u64;
            ensure!(size <= MAX_BYTES, "the installer is too large");
            hasher.update(&bytes);
            file.write_all(&bytes)?;
        }
        signed(&self.key, &installer.version, hasher.finish().as_ref(), &installer.signature)
    }

    fn verify(&self, installer: &Installer) -> Result<()> {
        signed(&self.key, &installer.version, &hash(&installer.path)?, &installer.signature)
    }

    /// Installer menunggu RefTune tertutup, lalu membukanya lagi.
    fn install(&self, installer: &Installer, data: &Path) -> Result<()> {
        // File bisa berubah sejak diunduh.
        self.verify(installer)?;
        let program = std::env::current_exe()?;
        let folder = |name: &str, path: &Path| {
            let mut arg = std::ffi::OsString::from(name);
            arg.push(path);
            arg
        };
        let mut setup = std::process::Command::new(&installer.path);
        setup.args(["/SILENT", "/NORESTART", "/RELAUNCH=1"]).arg(folder("/DIR=", program.parent().context("no folder")?));
        if data != Database::default_dir() {
            setup.arg(folder("/DATADIR=", &std::path::absolute(data)?));
        }
        setup.spawn()?;
        Ok(())
    }
}

impl Update {
    pub fn new(data: &Path) -> Self {
        Self { source: Source::new(data), ..Default::default() }
    }

    pub fn available(&self) -> bool {
        self.source.is_some()
    }
}

impl Store {
    /// Memeriksa sekarang, lalu sekali sehari selama aplikasi terbuka.
    pub fn watch_updates(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while this.update(cx, |store, cx| if store.prefs.auto_update { store.check_update(false, cx) }).is_ok() {
                tokio::time::sleep(EVERY).await;
            }
        })
        .detach();
    }

    pub fn set_auto_update(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.auto_update = on;
        self.set_on("auto_update", on);
        if on {
            self.check_update(false, cx);
        }
        cx.notify();
    }

    /// Hanya pemeriksaan yang diminta pengguna yang melaporkan hasilnya.
    pub fn check_update(&mut self, asked: bool, cx: &mut Context<Self>) {
        let Some(source) = self.update.source.clone().filter(|_| !self.update.busy) else { return };
        self.update.busy = true;
        cx.notify();
        let task = tokio::spawn(async move { source.fetch().await });
        cx.spawn(async move |this, cx| {
            let result = task.await.unwrap_or_else(|e| Err(e.into()));
            let _ = this.update(cx, |store, cx| {
                store.update.busy = false;
                match result {
                    Ok(ready) => {
                        if ready.is_none() && asked {
                            store.toast(T::UpToDate.s(), cx);
                        }
                        store.update.ready = ready;
                    }
                    Err(e) => {
                        tracing::warn!("Update: {e:#}");
                        if asked {
                            store.fail(T::UpdateFailed.with(format!("{e:#}")), cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn install_update(&mut self, cx: &mut Context<Self>) {
        let (Some(source), Some(installer)) = (&self.update.source, self.update.ready.take()) else { return };
        match source.install(&installer, &self.services.dir) {
            Ok(()) => cx.defer(crate::windows::quit),
            Err(e) => {
                tracing::warn!("Update: {e:#}");
                self.fail(T::UpdateFailed.with(format!("{e:#}")), cx);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn only_newer_finished_versions_are_offered() {
        assert!(is_newer("1.0.1", "1.0.0") && is_newer("1.10.0", "1.9.9") && is_newer("1.1.0", "1.1.0-beta.1"));
        for same_or_older in ["1.0.0", "0.9.9", "1.1.0-beta.1", "2.0", "", "x.y.z"] {
            assert!(!is_newer(same_or_older, "1.0.0"), "{same_or_older}");
        }
    }

    #[tokio::test]
    async fn only_a_signed_installer_is_kept() {
        let files: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let releases = format!("http://{}", listener.local_addr().unwrap());
        let served = files.clone();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0; 2048];
                let read = stream.read(&mut request).await.unwrap();
                let path = String::from_utf8_lossy(&request[..read]).split_whitespace().nth(1).unwrap_or_default().to_string();
                let body = served.lock().unwrap().get(&path).cloned();
                let head = match (path.as_str(), &body) {
                    ("/latest", _) => "HTTP/1.1 302 X\r\nLocation: /tag/v1.1.0\r\nContent-Length: 0".to_string(),
                    ("/tag/v1.1.0", _) => "HTTP/1.1 200 X\r\nContent-Length: 0".to_string(),
                    (_, Some(body)) => format!("HTTP/1.1 200 X\r\nContent-Length: {}", body.len()),
                    _ => "HTTP/1.1 404 X\r\nContent-Length: 0".to_string(),
                };
                let _ = stream.write_all(format!("{head}\r\nConnection: close\r\n\r\n").as_bytes()).await;
                let _ = stream.write_all(&body.unwrap_or_default()).await;
            }
        });

        let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let sign = |version: &str, bytes: &[u8]| {
            let hash: String = ring::digest::digest(&SHA256, bytes).as_ref().iter().map(|b| format!("{b:02x}")).collect();
            pair.sign(format!("RefTune {version} {hash}\n").as_bytes()).as_ref().to_vec()
        };
        let dir = std::env::temp_dir().join(format!("reftune-update-{}", std::process::id()));
        let source = |current: &str| Source::at(releases.clone(), pair.public_key().as_ref().to_vec(), dir.clone(), current).unwrap();
        let file = "/download/v1.1.0/RefTune-1.1.0-windows-x64-setup.exe".to_string();
        let publish = |bytes: &[u8], signature: Option<Vec<u8>>| {
            let mut files = files.lock().unwrap();
            files.clear();
            files.insert(file.clone(), bytes.to_vec());
            files.extend(signature.map(|s| (format!("{file}.sig"), s)));
        };

        publish(b"installer", None);
        assert!(source("1.0.0").fetch().await.is_err(), "belum ditandatangani");
        publish(b"diubah", Some(sign("1.1.0", b"installer")));
        assert!(source("1.0.0").fetch().await.is_err(), "isinya diubah");
        publish(b"installer", Some(sign("1.0.0", b"installer")));
        assert!(source("1.0.0").fetch().await.is_err(), "tanda tangan versi lain");
        let mut other = source("1.0.0");
        other.key = KEY[12..].to_vec();
        publish(b"installer", Some(sign("1.1.0", b"installer")));
        assert!(other.fetch().await.is_err(), "kunci lain");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "unduhan yang ditolak tidak tertinggal");

        let ready = source("1.0.0").fetch().await.unwrap().unwrap();
        assert_eq!((ready.version.as_str(), fs::read(&ready.path).unwrap().as_slice()), ("1.1.0", &b"installer"[..]));
        // Unduhan yang utuh dipakai lagi.
        files.lock().unwrap().remove(&file);
        assert!(source("1.0.0").fetch().await.unwrap().is_some());
        fs::write(&ready.path, b"diganti").unwrap();
        assert!(source("1.0.0").install(&ready, &dir).is_err(), "diubah setelah diunduh");

        assert!(source("1.1.0").fetch().await.unwrap().is_none());
        assert!(!dir.exists(), "installer lama dibersihkan");
        assert!(Source::at("http://127.0.0.1:1".into(), vec![], dir, "1.0.0").unwrap().fetch().await.is_err(), "tanpa internet");
    }
}
