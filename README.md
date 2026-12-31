<div align="center">

<img src="assets/docs/banner.png" alt="RefTune, an unofficial YouTube Music player for Windows" width="100%">

# RefTune

**A native YouTube Music player for Windows, written in Rust. No Electron, no account needed.**

<p align="center">
  <a href="https://github.com/fetra28/RefTune/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/fetra28/RefTune/total?style=for-the-badge&label=DOWNLOADS&color=d4145a"></a>
  <a href="https://github.com/fetra28/RefTune/releases"><img alt="Latest release" src="https://img.shields.io/github/v/release/fetra28/RefTune?include_prereleases&style=for-the-badge&label=RELEASE&color=ff6f91"></a>
  <a href="#license"><img alt="License: MIT or Apache-2.0" src="https://img.shields.io/badge/LICENSE-MIT_or_Apache--2.0-3b4a7a?style=for-the-badge"></a>
  <br>
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows_10_and_11-0078D6?style=for-the-badge">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-000000?style=for-the-badge&logo=rust&logoColor=white">
</p>

RefTune gets its music straight from YouTube's internal API and plays it through libmpv.
It has no server of its own and no telemetry.

</div>

> [!NOTE]
> RefTune is unofficial and is not affiliated with Google or YouTube. YouTube can change its internal API at any time, which can stop playback until a new version is released. Using RefTune may be against YouTube's terms of service.

---

## Features

<table>
<tr>
<td width="50%" valign="top">

**Listening**

- Search, home feed, album, artist and playlist pages
- Radio, and autoplay that keeps the queue going
- Volume normalization
- 10-band equalizer with presets
- Offline songs

</td>
<td width="50%" valign="top">

**Lyrics**

- Synced lyrics that scroll with the song
- A lyrics page, or a full-window player with the cover
- Several sources, and you can pick another one for a song
- Click a line to jump to it
- Saved on your computer after the first time

</td>
</tr>
<tr>
<td valign="top">

**Your library**

- Likes, playlists, history and stats without an account
- Optional Google sign-in with two-way sync
- Import of public Spotify playlists (the first 100 songs)

</td>
<td valign="top">

**On your desktop**

- Media keys, system tray and mini player
- `Ctrl+K` to search, `Ctrl+H` for every shortcut
- The song you are playing on Discord, if you turn it on
- Three accent colors, dark and light mode
- English and Indonesian

</td>
</tr>
</table>

---

## Screenshots

<table>
  <tr>
    <td><img src="assets/docs/home.webp" alt="The home page with song mixes and playlists"></td>
    <td><img src="assets/docs/lyrics.webp" alt="The full-window player with synced lyrics"></td>
  </tr>
  <tr>
    <td><img src="assets/docs/artist.webp" alt="An artist page with popular songs"></td>
    <td><img src="assets/docs/equalizer.webp" alt="The 10-band equalizer in Settings"></td>
  </tr>
</table>

---

<h2 align="center">Download & Install</h2>

<p align="center">
  <a href="https://github.com/fetra28/RefTune/releases"><img alt="Download from GitHub Releases" src="https://img.shields.io/badge/GitHub_Releases-100000?style=for-the-badge&logo=github&logoColor=white" height="40"></a>
</p>

| Platform | File | Notes |
|---|---|---|
| Windows 10 (version 1809) or later, 64-bit | `-setup.exe` | Installs for your user only, without administrator rights |
| Linux and macOS | none | Untested |

The installer is not code-signed, so Windows SmartScreen may warn you. To check that your download is intact, compare its hash with the `.sha256` file next to it:

```powershell
Get-FileHash .\RefTune-*-windows-x64-setup.exe
```

From version 1.0.0 or older, install a newer version over the old one; your library is kept. Later versions update themselves: RefTune downloads the update and shows **Install version …** at the top right. It only accepts installers signed with a key that is not kept on GitHub.

---

## Your YouTube Music account

Signing in is optional. Choose **Sign in** at the top right, or open **Settings → Account**. RefTune first copies your library to `library-before-sync.db`, then brings in the likes, playlists, albums and artists of the account.

- **Changes go both ways.** If you like, save, add, rename or delete something in RefTune, it changes on YouTube Music too. New playlists are created as private.
- Playlists you made before signing in stay on your computer until you choose **Send to YouTube Music** in their menu.
- Playback and search never use your account.
- Signing out removes what came from the account from this computer and keeps what you had before. Nothing changes on YouTube Music.

> [!WARNING]
> Using an account in an unofficial app may break YouTube's terms, and Google could restrict the account. A spare account is safer.

---

## Your data

RefTune contacts these services, and only for this:

| Service | When | What it receives |
|---|---|---|
| YouTube | Always | What you search for, open and play |
| LRCLIB, lrcmux and lyrics.ovh | When lyrics are looked up. The last two only if LRCLIB has no synced lyrics, or if you choose them | The song's title and artist; LRCLIB and lrcmux also get its length |
| Spotify | When you import a playlist | The playlist link |
| GitHub | When RefTune starts and once a day, unless you turn off automatic updates in Settings | Nothing about you or your music; it sees your internet address |
| Discord, on your computer | If you turn it on in Settings | Title, artist, cover and link of the current song, shown on your profile |

If you sign in, you type your password on Google's own page, and RefTune does not read or store it. The session is stored in `account.bin`, encrypted for your Windows user. It is only sent to YouTube Music.

Your library is in `%LOCALAPPDATA%\RefTune\RefTune\data`, and uninstalling RefTune leaves it there. The log, `reftune.log`, is in the same folder and is never sent anywhere. It can contain song titles and audio links, so read it before you share it.

---

## Known limits

- One account at a time, without brand accounts, uploaded songs or podcasts. Listening history is not sent to YouTube.
- Changes to synced items need an internet connection.
- Gapless playback works with test files but has not been checked on YouTube albums.

---

## Building from source

You need [Rust](https://rustup.rs), Visual Studio Build Tools with the C++ workload, and Git Bash.

```bash
bash scripts/siapkan-libmpv.sh   # downloads libmpv once
cargo build -p reftune-login     # the sign-in window
cargo run -p reftune-app         # the app
```

To keep a development library apart from your own, run `cargo run -p reftune-app -- --data-dir <folder>`.

To build the installer, install [Inno Setup 6](https://jrsoftware.org/isinfo.php) and `cargo install cargo-about --features cli`, then run `bash scripts/buat-installer.sh`.

A release is only offered as an update once it is signed. Before publishing the draft that CI makes, run `bash scripts/tanda-tangan.sh <version>` on the computer that has the signing key. A fork needs its own key in `installer/update-key.der` and its own address in `crates/reftune-app/src/update.rs`.

---

## How it works

- `reftune-innertube` talks to YouTube's InnerTube API and reads its answers.
- `reftune-player` plays audio through libmpv, with a cache on disk and loudness data from YouTube.
- `reftune-storage` keeps the library in one SQLite file.
- `reftune-app` draws the window on the graphics card with [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui), the UI framework of the Zed editor.
- `reftune-login` is the only web page: Google's sign-in, in a small program of its own that closes when you are signed in.

---

## License

RefTune is available under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your choice. Bundled software keeps its own licenses, including libmpv under the LGPL. They are listed in the `licenses` folder of the installed app.
