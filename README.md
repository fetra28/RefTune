# RefTune

A native YouTube Music player for Windows, written in Rust. No Electron, no account needed, no servers of its own.

> **Beta.** RefTune is unofficial and is not affiliated with Google or YouTube. It talks to YouTube's internal API, which can change at any time and stop playback until a new version is released. Using it may be against YouTube's terms of service.

## Features

- Search, home feed, album, artist and playlist pages, and radio
- Synced lyrics on a page of their own or in a full-window player
- Likes, playlists, history and listening stats, stored only on your computer
- Offline songs, volume normalization and a 10-band equalizer
- Import of public Spotify playlists (the first 100 songs)
- Media keys, system tray, mini player and keyboard shortcuts (`Ctrl+H` lists them)
- Light and dark mode, in English and Indonesian

## Install

You need 64-bit Windows 10 (version 1809) or later.

1. Download the `setup.exe` file from [Releases](https://github.com/fetra28/RefTune/releases).
2. Run it. RefTune is installed for your user only and does not need administrator rights.

The installer is not code-signed, so Windows SmartScreen may warn you. To check that your download is intact, compare its hash with the `.sha256` file next to it:

```powershell
Get-FileHash .\RefTune-0.9.0-beta.1-windows-x64-setup.exe
```

There are no automatic updates yet. Install a newer version over the old one; your library is kept.

## Your data

RefTune has no telemetry. It contacts YouTube for music, LRCLIB and lyrics.ovh for lyrics (they receive the song's title and artist, and LRCLIB its length), and Spotify only when you import a playlist.

Your library is in `%LOCALAPPDATA%\RefTune\RefTune\data`, and uninstalling RefTune leaves it there. The log, `reftune.log`, is in the same folder and is never sent anywhere. It can contain song titles and audio links, so read it before you share it.

## Known limits of the beta

- Windows only. Linux and macOS are untested.
- No sign-in, so your YouTube Music library is not synced.
- Gapless playback works with test files but has not been checked on YouTube albums.

## Build

You need [Rust](https://rustup.rs), Visual Studio Build Tools with the C++ workload, and Git Bash.

```bash
bash scripts/siapkan-libmpv.sh   # downloads libmpv once
cargo run --release -p reftune-app
```

Use `--data-dir <folder>` to keep a development library apart from your own. To build the installer, install [Inno Setup 6](https://jrsoftware.org/isinfo.php) and `cargo install cargo-about --features cli`, then run `bash scripts/buat-installer.sh`.

## License

RefTune is available under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your choice. Bundled software keeps its own licenses, including libmpv under the LGPL. They are listed in the `licenses` folder of the installed app.
