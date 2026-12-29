//! Pembungkus tipis libmpv: memuat, menyambung, dan melaporkan lagu.
use libmpv2::Mpv;
use reftune_core::{CoreError, Result};
use std::ffi::CStr;
use std::sync::Arc;
use tokio::sync::mpsc;

pub const EQUALIZER_FREQUENCIES: [u32; 10] = [32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];

/// Nomor unik yang diberikan mpv untuk setiap lagu yang dimuat.
pub type EntryId = i64;

#[derive(Debug, Clone, PartialEq)]
pub enum PlayerEvent {
    Started(EntryId),
    /// `error` kosong berarti lagu mencapai akhir data.
    Ended { entry: EntryId, error: Option<String> },
}

pub struct Player {
    mpv: Arc<Mpv>,
    watcher: Option<std::thread::JoinHandle<()>>,
}

fn audio_error(e: libmpv2::Error) -> CoreError {
    CoreError::AudioOutput(format!("libmpv: {:?}", e))
}

impl Player {
    /// `extra` menimpa opsi mpv bawaan, misalnya keluaran audio untuk pengujian.
    pub fn new(user_agent: &str, extra: &[(String, String)]) -> Result<(Self, mpsc::UnboundedReceiver<PlayerEvent>)> {
        let mpv = Mpv::with_initializer(|o| {
            for (name, value) in [
                ("vid", "no"),
                ("ytdl", "no"),
                ("audio-client-name", "RefTune"),
                ("user-agent", user_agent),
                ("gapless-audio", "yes"),
                ("prefetch-playlist", "yes"),
                ("volume-max", "100"),
                // Lagu dibaca jauh ke depan agar tetap berbunyi saat koneksi terputus sebentar.
                ("cache", "yes"),
                ("cache-secs", "3600"),
                ("demuxer-max-bytes", "32MiB"),
                ("demuxer-max-back-bytes", "16MiB"),
                ("network-timeout", "15"),
                ("stream-lavf-o", "reconnect=1,reconnect_streamed=1,reconnect_on_network_error=1,reconnect_delay_max=5"),
            ] {
                o.set_option(name, value)?;
            }
            extra.iter().try_for_each(|(name, value)| o.set_option(name, value.as_str()))
        })
        .map_err(audio_error)?;

        let mpv = Arc::new(mpv);
        let (tx, rx) = mpsc::unbounded_channel();
        let handle = Arc::clone(&mpv);
        let watcher = std::thread::Builder::new()
            .name("reftune-mpv-events".to_string())
            .spawn(move || while let Some(event) = next_event(&handle) {
                if tx.send(event).is_err() {
                    break;
                }
            })
            .map_err(|e| CoreError::AudioOutput(e.to_string()))?;
        Ok((Self { mpv, watcher: Some(watcher) }, rx))
    }

    /// Mengganti lagu yang sedang diputar.
    pub fn load(&self, source: &str, filter: &str, start_ms: u64) -> Result<EntryId> {
        self.mpv.set_property("pause", false).map_err(audio_error)?;
        self.add(source, "replace", filter, start_ms)
    }

    /// Menyiapkan lagu yang disambung tanpa jeda setelah lagu sekarang.
    pub fn append(&self, source: &str, filter: &str) -> Result<EntryId> {
        self.add(source, "append", filter, 0)
    }

    fn add(&self, source: &str, mode: &str, filter: &str, start_ms: u64) -> Result<EntryId> {
        // Opsi per lagu: gain lagu berikutnya tidak memengaruhi akhir lagu sekarang.
        let options = format!("start={},af=%{}%{}", start_ms as f64 / 1000.0, filter.len(), filter);
        self.mpv.command("loadfile", &[source, mode, "-1", &options]).map_err(audio_error)?;
        let count: i64 = self.mpv.get_property("playlist-count").map_err(audio_error)?;
        self.mpv.get_property(&format!("playlist/{}/id", count - 1)).map_err(audio_error)
    }

    /// Membuang lagu yang sudah disiapkan; lagu sekarang tetap berjalan.
    pub fn drop_appended(&self) {
        let _ = self.mpv.command("playlist-clear", &[]);
    }

    pub fn stop(&self) {
        let _ = self.mpv.command("stop", &[]);
    }

    pub fn set_filter(&self, filter: &str) -> Result<()> {
        self.mpv.set_property("af", filter).map_err(audio_error)
    }

    pub fn set_paused(&self, paused: bool) -> Result<()> {
        self.mpv.set_property("pause", paused).map_err(audio_error)
    }

    pub fn seek(&self, position_ms: u64) -> Result<()> {
        self.mpv.command("seek", &[&(position_ms as f64 / 1000.0).to_string(), "absolute"]).map_err(audio_error)
    }

    /// 0–100. mpv memakai kurva kubik, sehingga perubahan terdengar merata.
    pub fn set_volume(&self, volume: f64) -> Result<()> {
        self.mpv.set_property("volume", volume.clamp(0.0, 100.0)).map_err(audio_error)
    }

    pub fn set_muted(&self, muted: bool) -> Result<()> {
        self.mpv.set_property("mute", muted).map_err(audio_error)
    }

    fn time(&self, property: &str) -> Option<u64> {
        self.mpv.get_property::<f64>(property).ok().map(|s| (s.max(0.0) * 1000.0) as u64)
    }

    pub fn position_ms(&self) -> Option<u64> {
        self.time("time-pos")
    }

    pub fn duration_ms(&self) -> Option<u64> {
        self.time("duration").filter(|d| *d > 0)
    }

    pub fn buffered_ms(&self) -> Option<u64> {
        self.time("demuxer-cache-time")
    }

    pub fn is_buffering(&self) -> bool {
        self.mpv.get_property("paused-for-cache").unwrap_or(false)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.mpv.command("quit", &[]);
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
    }
}

/// Menunggu kejadian berikutnya; `None` saat mpv ditutup.
/// Memakai API C langsung karena pembungkus `libmpv2` membuang nomor lagunya.
fn next_event(mpv: &Mpv) -> Option<PlayerEvent> {
    use libmpv2_sys as sys;
    loop {
        // SAFETY: hanya thread ini yang memanggil mpv_wait_event, dan data dibaca sebelum panggilan berikutnya.
        unsafe {
            let event = &*sys::mpv_wait_event(mpv.ctx.as_ptr(), -1.0);
            match event.event_id {
                sys::mpv_event_id_MPV_EVENT_SHUTDOWN => return None,
                sys::mpv_event_id_MPV_EVENT_START_FILE => {
                    let data = &*(event.data as *const sys::mpv_event_start_file);
                    return Some(PlayerEvent::Started(data.playlist_entry_id));
                }
                sys::mpv_event_id_MPV_EVENT_END_FILE => {
                    let data = &*(event.data as *const sys::mpv_event_end_file);
                    let error = match data.reason {
                        sys::mpv_end_file_reason_MPV_END_FILE_REASON_EOF => None,
                        sys::mpv_end_file_reason_MPV_END_FILE_REASON_ERROR => {
                            Some(CStr::from_ptr(sys::mpv_error_string(data.error)).to_string_lossy().into_owned())
                        }
                        // Dihentikan atau diganti atas perintah kita sendiri.
                        _ => continue,
                    };
                    return Some(PlayerEvent::Ended { entry: data.playlist_entry_id, error });
                }
                _ => {}
            }
        }
    }
}

/// Rantai filter untuk normalisasi volume dan equalizer. Kosong bila keduanya tidak mengubah suara.
pub fn audio_filter(gain_db: f32, bands: &[f32; 10]) -> String {
    let mut chain = Vec::new();
    if gain_db != 0.0 {
        chain.push(format!("volume={:.2}dB", gain_db));
    }
    for (frequency, gain) in EQUALIZER_FREQUENCIES.iter().zip(bands).filter(|(_, g)| **g != 0.0) {
        chain.push(format!("equalizer=f={}:t=o:w=1:g={:.1}", frequency, gain));
    }
    if bands.iter().any(|g| *g > 0.0) {
        // Band yang dinaikkan dapat melewati batas digital dan terdengar pecah.
        chain.push("alimiter=limit=0.98:level=false".to_string());
    }
    if chain.is_empty() { String::new() } else { format!("lavfi=[{}]", chain.join(",")) }
}
