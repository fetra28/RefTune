//! Lirik lagu yang sedang diputar.
use crate::i18n::T;
use crate::store::{act, store, Services};
use gpui_kit::*;
use reftune_core::{CoreError, Lyrics, Track};
use reftune_innertube::LyricsSource;
use reftune_storage::{LyricsRepository, SavedLyrics};
use std::rc::Rc;

/// Jeda musik yang lebih pendek dari ini tidak ditandai.
const MIN_PAUSE_MS: u64 = 3_000;

#[derive(Clone)]
pub enum LyricsLoad {
    Idle,
    Loading,
    Ready(Rc<Lyrics>),
    Missing,
    Failed(String),
}

pub struct LyricsState {
    pub load: LyricsLoad,
    /// Sumber yang dipilih pengguna untuk lagu ini.
    pub chosen: Option<LyricsSource>,
    /// Sedang mencari di sumber lain.
    pub switching: bool,
    video_id: Option<String>,
    task: Option<Task<()>>,
}

impl LyricsState {
    pub fn new() -> Self {
        Self { load: LyricsLoad::Idle, chosen: None, switching: false, video_id: None, task: None }
    }

    /// Dipanggil hanya saat lirik terlihat, supaya sumbernya tidak dihubungi tanpa perlu.
    pub fn ensure(&mut self, retry: bool, cx: &mut Context<Self>) {
        let store = store(cx);
        let store = store.read(cx);
        let Some(track) = store.track.clone() else {
            if !matches!(self.load, LyricsLoad::Idle) {
                (self.load, self.video_id, self.task) = (LyricsLoad::Idle, None, None);
                cx.notify();
            }
            return;
        };
        if !retry && self.video_id.as_ref() == Some(&track.video_id) {
            return;
        }
        // Pencocokan memakai durasi, jadi tunggu sampai durasinya ada.
        let duration = if track.duration_ms > 0 { track.duration_ms } else { store.clock.read(cx).duration_ms };
        let services = store.services.clone();
        if !matches!(self.load, LyricsLoad::Loading) {
            self.load = LyricsLoad::Loading;
            cx.notify();
        }
        self.task = None;
        if duration == 0 {
            self.video_id = None;
            return;
        }
        self.video_id = Some(track.video_id.clone());
        (self.chosen, self.switching) = (None, false);
        let task = tokio::spawn(async move {
            let saved = LyricsRepository::new(&services.db).get(&track.video_id);
            if let Some(SavedLyrics { lyrics, chosen, fresh: true }) = saved {
                return Ok((lyrics, chosen));
            }
            match search(&services, &track, duration, None).await {
                Ok(found) => Ok((found, false)),
                // Lirik lama lebih baik daripada pesan gagal.
                Err(e) => saved.and_then(|s| s.lyrics).map(|lyrics| (Some(lyrics), false)).ok_or(e),
            }
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.load = match result {
                    Ok(Ok((Some(lyrics), chosen))) if !lyrics.lines.is_empty() => {
                        this.chosen = LyricsSource::ALL.into_iter().find(|s| chosen && s.name() == lyrics.provider);
                        LyricsLoad::Ready(Rc::new(lyrics))
                    }
                    Ok(Ok(_)) => LyricsLoad::Missing,
                    Ok(Err(e)) => LyricsLoad::Failed(e),
                    Err(e) => LyricsLoad::Failed(e.to_string()),
                };
                cx.notify();
            });
        }));
    }

    /// Mengganti sumber untuk lagu ini; `None` kembali ke otomatis. Lirik yang tampil tetap ada bila sumbernya tidak punya.
    pub fn choose(&mut self, source: Option<LyricsSource>, cx: &mut Context<Self>) {
        let store = store(cx).read(cx);
        let Some(track) = store.track.clone().filter(|t| self.video_id.as_ref() == Some(&t.video_id)) else { return };
        if self.switching || matches!(self.load, LyricsLoad::Loading) {
            return;
        }
        let duration = if track.duration_ms > 0 { track.duration_ms } else { store.clock.read(cx).duration_ms };
        let services = store.services.clone();
        self.switching = true;
        cx.notify();
        let task = tokio::spawn(async move { search(&services, &track, duration, source).await });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|found| found);
            let _ = this.update(cx, |this, cx| {
                this.switching = false;
                match result {
                    Ok(Some(lyrics)) => (this.load, this.chosen) = (LyricsLoad::Ready(Rc::new(lyrics)), source),
                    Ok(None) => {
                        let text = source.map_or(T::LyricsNone.s().into(), |s| T::LyricsSourceNone.with(s.name()));
                        act(cx, |s, cx| s.fail(text, cx));
                    }
                    Err(e) => act(cx, |s, cx| s.fail(format!("{}: {e}", T::LyricsFailed.s()), cx)),
                }
                cx.notify();
            });
        }));
    }
}

/// Mencari di internet lalu menyimpan hasilnya. Sumber pilihan yang tidak punya lirik tidak menggantikan yang tersimpan.
async fn search(services: &Services, track: &Track, duration: u64, source: Option<LyricsSource>) -> Result<Option<Lyrics>, String> {
    let found = match services.lyrics.get_lyrics(&track.video_id, &track.title, &track.artist_name, duration, source).await {
        Ok(lyrics) => Some(lyrics),
        Err(CoreError::NotFound(_)) => None,
        Err(e) => return Err(e.to_string()),
    };
    if found.is_some() || source.is_none() {
        let _ = LyricsRepository::new(&services.db).put(&track.video_id, found.as_ref(), source.is_some());
    }
    Ok(found)
}

/// Baris yang sedang dinyanyikan.
pub fn active_verse(verses: &[Verse], position_ms: u64) -> Option<usize> {
    verses.partition_point(|verse| verse.at <= position_ms).checked_sub(1)
}

/// Satu baris di layar putar; `text` kosong berarti jeda musik sampai `until`.
#[derive(Debug, PartialEq)]
pub struct Verse {
    pub at: u64,
    pub until: u64,
    pub text: Option<String>,
}

impl Verse {
    /// Bagian jeda yang sudah lewat, 0 sampai 1.
    pub fn progress(&self, position_ms: u64) -> f32 {
        let length = self.until.saturating_sub(self.at).max(1);
        (position_ms.saturating_sub(self.at) as f32 / length as f32).min(1.)
    }
}

/// Lirik dengan intro dan bagian tanpa nyanyian sebagai jeda. Jeda di akhir lagu tidak ditampilkan.
pub fn verses(lyrics: &Lyrics) -> Vec<Verse> {
    let sung = |text: &str| !matches!(text.trim(), "" | "♪");
    if !lyrics.is_synced {
        return lyrics.lines.iter().map(|line| Verse { at: 0, until: 0, text: Some(line.text.clone()) }).collect();
    }
    let mut out: Vec<Verse> = Vec::new();
    let mut quiet_from = Some(0);
    for line in &lyrics.lines {
        let at = line.timestamp_ms;
        if !sung(&line.text) {
            quiet_from.get_or_insert(at);
            continue;
        }
        if let Some(from) = quiet_from.take().filter(|from| at.saturating_sub(*from) >= MIN_PAUSE_MS) {
            out.push(Verse { at: from, until: at, text: None });
        }
        out.push(Verse { at, until: at, text: Some(line.text.clone()) });
    }
    out
}

#[cfg(test)]
mod tests {
    // Bukan `super::*`: GPUI juga mengekspor makro bernama `test`.
    use super::{active_verse, verses};
    use reftune_core::{LyricLine, Lyrics};

    fn lyrics(is_synced: bool, lines: &[(u64, &str)]) -> Lyrics {
        let lines = lines.iter().map(|(timestamp_ms, text)| LyricLine { timestamp_ms: *timestamp_ms, text: text.to_string() }).collect();
        Lyrics { video_id: String::new(), lines, is_synced, provider: String::new() }
    }

    #[test]
    fn the_sung_line_follows_the_music() {
        let verses = verses(&lyrics(true, &[(1_000, "a"), (2_000, "b"), (2_000, "c"), (5_000, "d")]));
        let at = |ms| active_verse(&verses, ms);
        assert_eq!([at(0), at(1_000), at(2_500), at(4_999), at(99_000)], [None, Some(0), Some(2), Some(2), Some(3)]);
    }

    #[test]
    fn quiet_parts_become_one_pause() {
        let song = lyrics(true, &[(8_000, "a"), (10_000, ""), (12_000, "♪"), (20_000, "b"), (21_000, ""), (22_000, "c"), (30_000, "")]);
        let verses = verses(&song);
        let shape: Vec<_> = verses.iter().map(|v| (v.at, v.until, v.text.as_deref())).collect();
        // Intro, jeda gabungan, lalu jeda 1 detik dan akhir lagu yang diabaikan.
        let expected =
            [(0, 8_000, None), (8_000, 8_000, Some("a")), (10_000, 20_000, None), (20_000, 20_000, Some("b")), (22_000, 22_000, Some("c"))];
        assert_eq!(shape, expected);
        assert_eq!([0, 10_000, 15_000, 99_000].map(|ms| verses[2].progress(ms)), [0., 0., 0.5, 1.]);
    }

    #[test]
    fn plain_lyrics_keep_every_line() {
        assert_eq!(verses(&lyrics(false, &[(0, "a"), (0, ""), (0, "b")])).len(), 3);
    }
}
