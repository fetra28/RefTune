//! Semua teks antarmuka. Teks Indonesia yang kosong memakai bahasa Inggris.
use std::sync::atomic::{AtomicBool, Ordering};

static INDONESIAN: AtomicBool = AtomicBool::new(false);

pub fn set_language(code: &str) {
    INDONESIAN.store(code == "id", Ordering::Relaxed);
}

pub fn language() -> &'static str {
    if INDONESIAN.load(Ordering::Relaxed) { "id" } else { "en" }
}

/// Bahasa antarmuka OS; selain Indonesia memakai Inggris.
pub fn system_language() -> &'static str {
    #[cfg(windows)]
    {
        extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        // SAFETY: fungsi Win32 tanpa argumen. 0x21 = LANG_INDONESIAN.
        if unsafe { GetUserDefaultUILanguage() } & 0x3ff == 0x21 { "id" } else { "en" }
    }
    #[cfg(not(windows))]
    {
        let lang = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()));
        if lang.is_some_and(|lang| lang.starts_with("id")) { "id" } else { "en" }
    }
}

macro_rules! texts {
    ($($key:ident: $en:literal, $id:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum T { $($key),* }

        impl T {
            #[cfg(test)]
            const ALL: &'static [T] = &[$(T::$key),*];

            const fn both(self) -> (&'static str, &'static str) {
                match self { $(T::$key => ($en, $id)),* }
            }

            pub fn s(self) -> &'static str {
                let (en, id) = self.both();
                if INDONESIAN.load(Ordering::Relaxed) && !id.is_empty() { id } else { en }
            }

            /// Mengganti `{}` pertama dengan nilai.
            pub fn with(self, value: impl std::fmt::Display) -> String {
                self.s().replacen("{}", &value.to_string(), 1)
            }
        }
    };
}

texts! {
    Home: "Home", "Beranda";
    Search: "Search", "Cari";
    Library: "Library", "Koleksi";
    Offline: "Offline", "Offline";
    Stats: "Stats", "Statistik";
    Settings: "Settings", "Pengaturan";
    Pinned: "Pinned", "Disematkan";
    Playlists: "Playlists", "Playlist";
    Albums: "Albums", "Album";
    Artists: "Artists", "Artis";
    Songs: "Songs", "Lagu";
    Videos: "Videos", "Video";
    TopResult: "Top result", "Hasil teratas";
    PopularSongs: "Popular songs", "Lagu populer";
    Releases: "Albums and singles", "Album dan single";
    RelatedArtists: "Related artists", "Artis terkait";
    ListenAgain: "Listen again", "Putar lagi";
    LikedSongs: "Liked songs", "Lagu disukai";
    History: "History", "Riwayat";
    Today: "Today", "Hari ini";
    Yesterday: "Yesterday", "Kemarin";
    All: "All", "Semua";
    Album: "Album", "Album";
    Artist: "Artist", "Artis";
    Playlist: "Playlist", "Playlist";
    MyPlaylist: "Your playlist", "Playlist Anda";

    Back: "Back", "Kembali";
    Forward: "Forward", "Maju";
    Refresh: "Refresh", "Muat ulang";
    SearchHint: "Search songs, albums, artists", "Cari lagu, album, artis";
    RecentSearches: "Recent searches", "Pencarian terakhir";
    ClearRecent: "Clear recent searches", "Hapus pencarian terakhir";
    FilterHint: "Filter this list", "Saring daftar ini";
    Sort: "Sort", "Urutkan";
    SortDefault: "Default order", "Urutan asli";
    SortTitle: "Title", "Judul";
    SortArtist: "Artist", "Artis";
    SortDuration: "Duration", "Durasi";

    Play: "Play", "Putar";
    Pause: "Pause", "Jeda";
    Next: "Next", "Berikutnya";
    Previous: "Previous", "Sebelumnya";
    Shuffle: "Shuffle", "Acak";
    ShuffleOn: "Shuffle: on", "Acak: aktif";
    ShuffleOff: "Shuffle: off", "Acak: mati";
    RepeatOff: "Repeat: off", "Ulangi: mati";
    RepeatAll: "Repeat: all", "Ulangi: semua";
    RepeatOne: "Repeat: one song", "Ulangi: satu lagu";
    Mute: "Mute", "Bisukan";
    Unmute: "Unmute", "Bunyikan";
    Volume: "Volume", "Volume";
    SeekBar: "Playback position", "Posisi lagu";
    NothingPlaying: "Nothing is playing", "Belum ada lagu yang diputar";

    PlayNext: "Play next", "Putar berikutnya";
    AddToQueue: "Add to queue", "Tambah ke antrean";
    SaveToPlaylist: "Save to playlist", "Simpan ke playlist";
    NewPlaylist: "New playlist", "Playlist baru";
    Like: "Like", "Suka";
    Unlike: "Remove like", "Batal suka";
    StartRadio: "Start radio", "Mulai radio";
    OpenArtist: "Go to artist", "Buka artis";
    OpenAlbum: "Go to album", "Buka album";
    Download: "Download", "Unduh";
    RemoveDownload: "Remove download", "Hapus unduhan";
    Downloading: "Downloading", "Sedang diunduh";
    DownloadAll: "Download all", "Unduh semua";
    CopyLink: "Copy link", "Salin tautan";
    LinkCopied: "Link copied", "Tautan disalin";
    RemoveFromPlaylist: "Remove from playlist", "Keluarkan dari playlist";
    MoveUp: "Move up", "Pindah ke atas";
    MoveDown: "Move down", "Pindah ke bawah";
    More: "More", "Lainnya";
    SaveToLibrary: "Save to library", "Simpan ke koleksi";
    RemoveFromLibrary: "Remove from library", "Hapus dari koleksi";
    Pin: "Pin to sidebar", "Sematkan di sidebar";
    Unpin: "Unpin", "Lepas sematan";
    Rename: "Rename", "Ubah nama";
    Delete: "Delete", "Hapus";
    DeletePlaylistAsk: "Delete playlist “{}”? The songs stay in your other lists.", "Hapus playlist “{}”? Lagunya tetap ada di daftar lain.";
    PlaylistName: "Playlist name", "Nama playlist";
    Create: "Create", "Buat";
    Save: "Save", "Simpan";
    Cancel: "Cancel", "Batal";
    AddedToPlaylist: "Saved to {}", "Disimpan ke {}";
    AddedToQueue: "Added to queue", "Ditambahkan ke antrean";
    SavedOffline: "{} is available offline", "{} tersedia offline";
    DownloadFailed: "Download failed: {}", "Unduhan gagal: {}";
    SongSkipped: "Skipped {}", "{} dilewati";
    PlaybackStopped: "Playback stopped", "Pemutaran berhenti";
    BotCheckWait: "YouTube is asking for a bot check. Trying again in {} seconds.", "YouTube meminta verifikasi bot. Dicoba lagi dalam {} detik.";
    BotCheckStopped: "Playback stopped. YouTube keeps asking for a bot check. Wait a few minutes, then press play.", "Pemutaran berhenti. YouTube masih meminta verifikasi bot. Tunggu beberapa menit, lalu putar lagi.";
    BotCheckDownload: "YouTube is asking for a bot check. Wait a few minutes, then download again.", "YouTube meminta verifikasi bot. Tunggu beberapa menit, lalu unduh lagi.";

    Queue: "Queue", "Antrean";
    Lyrics: "Lyrics", "Lirik";
    MiniPlayer: "Mini player", "Pemutar mini";
    Theater: "Full-window player", "Layar putar";
    CloseLyrics: "Close lyrics", "Tutup lirik";
    CloseTheater: "Close full-window player", "Tutup layar putar";
    Fullscreen: "Full screen", "Layar penuh";
    ExitFullscreen: "Exit full screen", "Keluar dari layar penuh";
    ClosePanel: "Close panel", "Tutup panel";
    MainWindow: "Back to main window", "Kembali ke jendela utama";
    NowPlaying: "Now playing", "Sedang diputar";
    UpNext: "Up next", "Berikutnya";
    QueueEmpty: "The queue is empty. Add songs from any list.", "Antrean kosong. Tambahkan lagu dari daftar mana pun.";
    QueueAutoplay: "Related songs are added after the song has played for a moment.", "Lagu terkait ditambahkan setelah lagu ini terdengar sebentar.";
    ClearQueue: "Clear queue", "Kosongkan antrean";
    SaveQueue: "Save queue as playlist", "Simpan antrean sebagai playlist";
    RemoveFromQueue: "Remove from queue", "Hapus dari antrean";
    SongCount: "{} songs", "{} lagu";
    LyricsNone: "No lyrics found for this song.", "Lirik lagu ini tidak ditemukan.";
    LyricsFailed: "Could not load lyrics", "Lirik gagal dimuat";
    LyricsPlain: "These lyrics are not synced to the music.", "Lirik ini tidak mengikuti musik.";
    LyricsSource: "Source: {}", "Sumber: {}";
    LyricsSourcePick: "Lyrics source", "Sumber lirik";
    LyricsAuto: "Automatic", "Otomatis";
    LyricsSearching: "Searching for lyrics", "Mencari lirik";
    LyricsSourceNone: "{} has no lyrics for this song.", "{} tidak punya lirik lagu ini.";

    Loading: "Loading", "Memuat";
    LoadFailed: "Could not load this page", "Halaman ini gagal dimuat";
    Retry: "Try again", "Coba lagi";
    ShowingCached: "Showing the last saved feed. It could not be updated: {}", "Menampilkan feed terakhir. Pembaruan gagal: {}";
    EmptySearch: "No results. Try another spelling or fewer words.", "Tidak ada hasil. Coba ejaan lain atau kata yang lebih sedikit.";
    EmptyLiked: "Songs you like appear here.", "Lagu yang Anda sukai muncul di sini.";
    EmptyPlaylists: "Create a playlist to group songs your way.", "Buat playlist untuk mengelompokkan lagu.";
    EmptySaved: "Albums, artists and playlists you save appear here.", "Album, artis, dan playlist yang Anda simpan muncul di sini.";
    EmptyHistory: "Songs you play appear here.", "Lagu yang Anda putar muncul di sini.";
    EmptyOffline: "Download songs to play them without internet.", "Unduh lagu untuk memutarnya tanpa internet.";
    EmptyPlaylist: "This playlist has no songs yet.", "Playlist ini belum berisi lagu.";
    EmptyStats: "Nothing counted in this period. A play counts after 30 seconds.", "Belum ada yang dihitung di rentang ini. Pemutaran dihitung setelah 30 detik.";
    EmptyFilter: "Nothing matches this filter.", "Tidak ada yang cocok dengan saringan ini.";
    EmptyPage: "Nothing here yet.", "Belum ada isi.";

    Last7: "7 days", "7 hari";
    Last30: "30 days", "30 hari";
    LastYear: "1 year", "1 tahun";
    AllTime: "All time", "Semua waktu";
    ListeningTime: "Listening time", "Waktu dengar";
    PlayCount: "Plays", "Pemutaran";
    TopSongs: "Top songs", "Lagu teratas";
    TopArtists: "Top artists", "Artis teratas";
    TopAlbums: "Top albums", "Album teratas";
    Times: "{} plays", "{} kali";

    Account: "Account", "Akun";
    YouTubeMusic: "YouTube Music", "YouTube Music";
    AccountHelp: "Sign in to see your likes, playlists, albums and artists here. RefTune works without an account too.", "Masuk untuk melihat lagu disukai, playlist, album, dan artis Anda di sini. RefTune tetap bisa dipakai tanpa akun.";
    SignIn: "Sign in with Google", "Masuk dengan Google";
    SignInShort: "Sign in", "Masuk";
    SignInAgain: "Sign in again", "Masuk lagi";
    SignInRisk: "RefTune is not an official app. Using an account in it may break YouTube's terms, and Google could restrict that account. A spare account is safer.\n\nSync works both ways. What you like, save, add, rename or delete here also changes on YouTube Music.\n\nGoogle's own sign-in page opens in a separate window. RefTune does not read or store your password. It keeps the sign-in session encrypted on this computer.", "RefTune bukan aplikasi resmi. Memakai akun di sini bisa melanggar ketentuan YouTube, dan Google dapat membatasi akun itu. Akun cadangan lebih aman.\n\nSinkron berjalan dua arah. Yang Anda sukai, simpan, tambah, ubah namanya, atau hapus di sini juga berubah di YouTube Music.\n\nHalaman login milik Google terbuka di jendela terpisah. RefTune tidak membaca atau menyimpan kata sandi Anda. Sesi login disimpan terenkripsi di komputer ini.";
    Continue: "Continue", "Lanjutkan";
    SigningIn: "Waiting for sign-in", "Menunggu login";
    SignInFailed: "Could not sign in: {}", "Gagal masuk: {}";
    SignedInAs: "Signed in as {}.", "Masuk sebagai {}.";
    LastSync: "Last sync: {}", "Sinkron terakhir: {}";
    Sync: "Sync now", "Sinkronkan";
    Syncing: "Syncing", "Menyinkronkan";
    SyncFailed: "Sync stopped. {}", "Sinkron berhenti. {}";
    SignOut: "Sign out", "Keluar akun";
    SigningOut: "Signing out", "Sedang keluar";
    SignOutAsk: "Sign out? Likes, playlists and saved items that came from this account are removed from this computer. Nothing changes on YouTube Music.", "Keluar dari akun? Lagu disukai, playlist, dan simpanan yang berasal dari akun ini dihapus dari komputer ini. Di YouTube Music tidak ada yang berubah.";
    AccountExpired: "Your YouTube Music session has ended. Sign in again in Settings; music keeps playing without it.", "Sesi YouTube Music Anda habis. Masuk lagi di Pengaturan; musik tetap bisa diputar tanpanya.";
    AccountOffline: "YouTube Music could not be reached, so nothing was changed.", "YouTube Music tidak dapat dihubungi, jadi tidak ada yang diubah.";
    AccountFailed: "YouTube Music did not accept the change: {}", "YouTube Music tidak menerima perubahan ini: {}";
    UploadPlaylist: "Send to YouTube Music", "Kirim ke YouTube Music";
    PlaylistUploaded: "Playlist is now in your YouTube Music account, set to private", "Playlist sudah ada di akun YouTube Music Anda sebagai playlist privat";
    DeleteLinkedAsk: "Delete playlist “{}”? It is also deleted from YouTube Music and cannot be restored.", "Hapus playlist “{}”? Playlist ini juga dihapus dari YouTube Music dan tidak dapat dipulihkan.";
    Never: "never", "belum pernah";
    JustNow: "just now", "baru saja";
    MinutesAgo: "{} min ago", "{} menit lalu";
    HoursAgo: "{} h ago", "{} jam lalu";
    DaysAgo: "{} days ago", "{} hari lalu";

    General: "General", "Umum";
    Appearance: "Appearance", "Tampilan";
    Playback: "Playback", "Pemutaran";
    Data: "Data", "Data";
    About: "About", "Tentang";
    SettingsHint: "Search settings", "Cari pengaturan";
    Language: "Language", "Bahasa";
    LanguageHelp: "Recommendations from YouTube Music follow after a restart.", "Rekomendasi YouTube Music menyesuaikan setelah aplikasi dibuka ulang.";
    LanguageSystem: "Follow system", "Ikuti sistem";
    CloseToTray: "Keep playing when the window is closed", "Tetap memutar saat jendela ditutup";
    CloseToTrayHelp: "The close button hides RefTune to the system tray.", "Tombol tutup menyembunyikan RefTune ke system tray.";
    Discord: "Show the current song on Discord", "Tampilkan lagu yang diputar di Discord";
    DiscordHelp: "Sends the title, artist and cover to Discord while a song plays. Discord must be open.", "Mengirim judul, artis, dan cover ke Discord selama lagu diputar. Discord harus terbuka.";
    ThemeColor: "Color", "Warna";
    ThemeMode: "Mode", "Mode";
    Dark: "Dark", "Gelap";
    Light: "Light", "Terang";
    ReduceMotion: "Reduce motion", "Kurangi gerakan";
    ReduceMotionHelp: "Turns off animations. Off follows the system setting.", "Mematikan animasi. Bila mati, mengikuti pengaturan sistem.";
    Normalize: "Normalize volume", "Samakan volume";
    NormalizeHelp: "Evens out loudness between songs.", "Membuat volume antar lagu setara.";
    Autoplay: "Autoplay", "Putar otomatis";
    AutoplayHelp: "Adds related songs when the queue is almost empty.", "Menambah lagu terkait saat antrean hampir habis.";
    Equalizer: "Equalizer", "Equalizer";
    EqualizerHelp: "±12 dB per band. Changes are heard right away.", "±12 dB per band. Perubahan langsung terdengar.";
    PresetSave: "Save preset", "Simpan preset";
    PresetName: "Preset name", "Nama preset";
    PresetCustom: "Custom", "Ubahan sendiri";
    PresetDelete: "Delete preset", "Hapus preset";
    CacheLimit: "Audio cache limit", "Batas cache audio";
    CacheUsed: "{} used, including offline songs. Offline songs are never removed automatically.", "Terpakai {}, termasuk lagu offline. Lagu offline tidak pernah dihapus otomatis.";
    ClearCache: "Clear audio cache", "Hapus cache audio";
    ClearCacheHelp: "Offline songs stay.", "Lagu offline tetap ada.";
    CacheCleared: "Audio cache cleared", "Cache audio dihapus";
    ClearHistory: "Clear history and stats", "Hapus riwayat dan statistik";
    ClearHistoryHelp: "Both come from the same local record and cannot be restored.", "Keduanya berasal dari catatan yang sama di perangkat dan tidak dapat dipulihkan.";
    ClearHistoryAsk: "Delete your listening history and stats from this device?", "Hapus riwayat dan statistik dengar dari perangkat ini?";
    HistoryCleared: "History and stats cleared", "Riwayat dan statistik dihapus";
    Clear: "Clear", "Hapus";
    Version: "Version", "Versi";
    Updates: "Automatic updates", "Update otomatis";
    UpdatesHelp: "Checks GitHub once a day and downloads new versions. They are only installed when you choose to.", "Memeriksa GitHub sekali sehari dan mengunduh versi baru. Baru dipasang bila Anda memilihnya.";
    CheckUpdate: "Check now", "Periksa sekarang";
    GettingUpdate: "Checking…", "Memeriksa…";
    UpToDate: "RefTune is up to date", "RefTune sudah versi terbaru";
    InstallUpdate: "Install version {}", "Pasang versi {}";
    InstallUpdateHelp: "RefTune closes, installs version {}, and opens again", "RefTune menutup, memasang versi {}, lalu terbuka lagi";
    UpdateFailed: "The update did not work: {}", "Update gagal: {}";
    AboutText: "An unofficial YouTube Music player. RefTune is not affiliated with Google or YouTube.", "Pemutar YouTube Music tidak resmi. RefTune tidak berafiliasi dengan Google atau YouTube.";
    Log: "Log", "Log";
    LogHelp: "Useful when reporting a problem. It is never sent anywhere; check it before sharing.", "Berguna saat melaporkan masalah. Log tidak pernah dikirim; periksa isinya sebelum dibagikan.";
    OpenFolder: "Open folder", "Buka folder";
    PrivacyText: "No telemetry. History and stats stay on this device. If you sign in, likes, playlists and saved items are synced with your YouTube Music account.", "Tanpa telemetri. Riwayat dan statistik tetap di perangkat ini. Bila Anda masuk, lagu disukai, playlist, dan simpanan disinkronkan dengan akun YouTube Music Anda.";

    Shortcuts: "Keyboard shortcuts", "Pintasan keyboard";
    CollapseSidebar: "Collapse sidebar", "Ciutkan sidebar";
    ExpandSidebar: "Expand sidebar", "Bentangkan sidebar";
    ShortcutSeek: "Seek 5 seconds", "Maju atau mundur 5 detik";
    ShortcutVolume: "Volume", "Volume";
    ShortcutPalette: "Search and commands", "Cari dan jalankan perintah";
    ImportSpotify: "Import from Spotify", "Impor dari Spotify";
    ImportHint: "Spotify playlist link", "Tautan playlist Spotify";
    ImportHelp: "In Spotify, open a playlist and choose Share, then Copy link. The playlist must be public.", "Di Spotify, buka playlist, pilih Bagikan, lalu Salin tautan. Playlist harus publik.";
    ImportNotLink: "This is not a Spotify playlist link.", "Ini bukan tautan playlist Spotify.";
    ImportNotFound: "Spotify did not return this playlist. Check that it is public and not empty.", "Spotify tidak memberikan playlist ini. Pastikan playlist publik dan tidak kosong.";
    ImportBusy: "YouTube is refusing searches from your connection for now. Wait a few hours before trying again, because more searches can make it last longer. The songs already checked are saved, so you can close this window.", "YouTube sedang menolak pencarian dari koneksi Anda. Tunggu beberapa jam sebelum mencoba lagi, karena pencarian baru bisa memperpanjangnya. Lagu yang sudah dicek tersimpan, jadi jendela ini boleh ditutup.";
    ImportFind: "Find songs", "Cari lagu";
    ImportMatched: "Songs checked: {}", "Lagu yang sudah dicek: {}";
    ImportSure: "Matched automatically: {}", "Cocok otomatis: {}";
    ImportDoubtful: "Please check: {}", "Perlu Anda periksa: {}";
    ImportLimit: "Spotify only shares the first 100 songs of a playlist. Any songs after that are not included.", "Spotify hanya membagikan 100 lagu pertama dari sebuah playlist. Lagu setelah itu tidak ikut.";
    ImportSkip: "Skip this song", "Lewati lagu ini";
    ImportSave: "Import songs: {}", "Impor lagu: {}";
    PaletteHint: "Song, page, command, or YouTube link", "Lagu, halaman, perintah, atau tautan YouTube";
    PaletteEmpty: "Nothing found", "Tidak ditemukan";
    OpenLink: "Open YouTube link", "Buka tautan YouTube";
    Pages: "Pages", "Halaman";
    Commands: "Commands", "Perintah";
    ToggleTheme: "Switch dark or light mode", "Ganti mode gelap atau terang";
    ShowWindow: "Show RefTune", "Tampilkan RefTune";
    PlayPause: "Play or pause", "Putar atau jeda";
    Quit: "Quit", "Keluar";
}

/// `3:07`, atau `1:02:03` untuk satu jam ke atas.
pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

/// `2 j 15 mnt`
pub fn long_duration(ms: u64) -> String {
    let minutes = ms / 60_000;
    let (h, m) = if language() == "id" { ("j", "mnt") } else { ("h", "min") };
    if minutes >= 60 { format!("{} {h} {} {m}", minutes / 60, minutes % 60) } else { format!("{minutes} {m}") }
}

pub fn file_size(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    let text = if mb >= 1024.0 { format!("{:.1} GB", mb / 1024.0) } else { format!("{mb:.0} MB") };
    if language() == "id" { text.replace('.', ",") } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_languages_take_the_same_values() {
        for text in T::ALL {
            let (en, id) = text.both();
            assert!(!en.is_empty() && !id.is_empty(), "{text:?} belum lengkap");
            assert_eq!(en.matches("{}").count(), id.matches("{}").count(), "{text:?}");
        }
    }

    #[test]
    fn times_are_readable() {
        assert_eq!((clock(187_000), clock(3_723_000), clock(0)), ("3:07".into(), "1:02:03".into(), "0:00".into()));
        assert_eq!(long_duration(59_000), "0 min");
        assert_eq!(long_duration(8_100_000), "2 h 15 min");
    }
}
