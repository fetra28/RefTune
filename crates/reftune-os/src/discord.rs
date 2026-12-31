//! Kartu "Listening to RefTune" di Discord. Berjalan di thread sendiri: Discord yang tertutup atau macet tidak mengganggu musik.
use discord_rich_presence::activity::{Activity, ActivityType, Assets, Button, StatusDisplayType, Timestamps};
use discord_rich_presence::{DiscordIpc, DiscordIpcClient};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// Discord menolak lebih dari 5 pembaruan per 20 detik.
const PACE: Duration = Duration::from_secs(4);
/// Dikirim ulang secara berkala, supaya kartunya muncul lagi setelah Discord dibuka ulang.
const REPEAT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub cover_url: Option<String>,
    pub link: String,
    /// Milidetik sejak 1970, saat lagu dimulai seandainya tidak pernah dijeda.
    pub started_at_ms: i64,
    /// 0 bila belum diketahui
    pub duration_ms: u64,
}

pub struct Discord {
    shown: Option<NowPlaying>,
    updates: Sender<Option<NowPlaying>>,
}

impl Discord {
    pub fn start(app_id: &str) -> Self {
        let (updates, inbox) = channel();
        let client = DiscordIpcClient::new(app_id);
        std::thread::spawn(move || run(client, inbox));
        Self { shown: None, updates }
    }

    /// Boleh dipanggil sesering apa pun; hanya perubahan yang diteruskan. `None` menghapus kartu.
    pub fn show(&mut self, now: Option<NowPlaying>) {
        if !same(&self.shown, &now) {
            self.shown = now.clone();
            let _ = self.updates.send(now);
        }
    }
}

/// Waktu mulai bergeser beberapa milidetik di setiap pembaruan; hanya lompatan yang berarti seek.
fn same(a: &Option<NowPlaying>, b: &Option<NowPlaying>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            a.started_at_ms.abs_diff(b.started_at_ms) < 2_000 && *a == NowPlaying { started_at_ms: a.started_at_ms, ..b.clone() }
        }
        (a, b) => a.is_none() && b.is_none(),
    }
}

fn run(mut client: DiscordIpcClient, inbox: Receiver<Option<NowPlaying>>) {
    let mut wanted: Option<NowPlaying> = None;
    let mut connected = false;
    loop {
        match inbox.recv_timeout(REPEAT) {
            Ok(next) => wanted = next,
            Err(RecvTimeoutError::Timeout) if wanted.is_none() => continue,
            Err(RecvTimeoutError::Timeout) => {}
            // Sambungan yang putus menghapus kartunya.
            Err(RecvTimeoutError::Disconnected) => return,
        }
        while let Ok(next) = inbox.try_recv() {
            wanted = next;
        }
        if !connected && (wanted.is_none() || client.connect().is_err()) {
            continue;
        }
        connected = send(&mut client, wanted.as_ref());
        let resume = Instant::now() + PACE;
        loop {
            match inbox.recv_timeout(resume.saturating_duration_since(Instant::now())) {
                Ok(next) => {
                    wanted = next;
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => break,
            }
        }
    }
}

/// Mengembalikan `false` bila sambungannya putus.
fn send(client: &mut DiscordIpcClient, now: Option<&NowPlaying>) -> bool {
    let sent = match now {
        Some(now) => client.set_activity(activity(now)),
        None => client.clear_activity(),
    };
    match sent.and_then(|_| client.recv()) {
        Ok((_, reply)) => {
            tracing::debug!("Discord: {reply}");
            if reply["evt"] == "ERROR" {
                tracing::warn!("Discord menolak kartu: {}", reply["data"]["message"]);
            }
            true
        }
        Err(_) => false,
    }
}

/// Discord hanya menerima teks 2 sampai 128 karakter.
fn text(value: &str) -> String {
    let cut: String = value.chars().take(128).collect();
    if cut.chars().count() < 2 { format!("{cut}\u{200b}\u{200b}") } else { cut }
}

fn activity(now: &NowPlaying) -> Activity<'static> {
    let mut times = Timestamps::new().start(now.started_at_ms);
    if now.duration_ms > 0 {
        times = times.end(now.started_at_ms + now.duration_ms as i64);
    }
    let mut activity = Activity::new()
        .activity_type(ActivityType::Listening)
        // Daftar teman menampilkan "Listening to <artis>", bukan nama aplikasi.
        .status_display_type(StatusDisplayType::State)
        .details(text(&now.title))
        .state(text(&now.artist))
        .timestamps(times)
        .buttons(vec![Button::new("Open in YouTube Music", now.link.clone())]);
    if let Some(cover) = now.cover_url.clone().filter(|url| url.starts_with("https://") && url.len() <= 256) {
        activity = activity.assets(Assets::new().large_image(cover));
    }
    activity
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> NowPlaying {
        NowPlaying {
            title: "Lagu".into(),
            artist: "Artis".into(),
            cover_url: Some("https://example.com/a.jpg".into()),
            link: "https://music.youtube.com/watch?v=a".into(),
            started_at_ms: 1_000_000,
            duration_ms: 60_000,
        }
    }

    #[test]
    fn only_real_changes_are_sent() {
        let (updates, inbox) = channel();
        let mut discord = Discord { shown: None, updates };
        discord.show(None);
        discord.show(Some(song()));
        discord.show(Some(NowPlaying { started_at_ms: 1_000_300, ..song() }));
        discord.show(Some(NowPlaying { started_at_ms: 1_020_000, ..song() })); // seek
        discord.show(Some(NowPlaying { title: "Lain".into(), started_at_ms: 1_020_000, ..song() }));
        discord.show(None);
        discord.show(None);
        assert_eq!(inbox.try_iter().count(), 4);
    }

    #[test]
    fn text_stays_within_the_limits_of_discord() {
        for (title, length) in [("", 2), ("X", 3), ("Lagu", 4), (&"é".repeat(300), 128)] {
            assert_eq!(text(title).chars().count(), length);
        }
        let json = serde_json::to_value(activity(&song())).unwrap();
        assert_eq!(json["type"], 2);
        assert_eq!((&json["status_display_type"], &json["state"]), (&1.into(), &"Artis".into()));
        assert_eq!(json["timestamps"]["end"], 1_060_000);
        let long = NowPlaying { cover_url: Some(format!("https://{}", "a".repeat(300))), duration_ms: 0, ..song() };
        let json = serde_json::to_value(activity(&long)).unwrap();
        assert!(json.get("assets").is_none() && json["timestamps"].get("end").is_none());
    }
}
