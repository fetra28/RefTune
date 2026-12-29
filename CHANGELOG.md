# Changelog

## 1.0.0

RefTune is a native YouTube Music player for Windows. No Electron, and no account needed.

> RefTune is unofficial and is not affiliated with Google or YouTube. It relies on YouTube's internal API, so playback can stop working until a new version is released. Using it may be against YouTube's terms of service.

### New since 0.9.0-beta.1

- Sign in with Google to sync likes, playlists, albums and artists with YouTube Music. It works both ways: what you change or delete in RefTune also changes in your account. Signing in is optional; choose **Sign in** at the top right. Using an account in an unofficial app may break YouTube's terms, and Google could restrict it, so a spare account is safer.
- A new logo.
- Discord can show the song you are playing, with its cover, progress and a link. It is off by default. Turn it on in **Settings → General**.
- The equalizer can be turned off without losing its settings.

### Install

You need 64-bit Windows 10 (version 1809) or later. Close RefTune if it is running, then run the `setup.exe` file. If you have the beta, install this version over it; your library is kept.

The installer is not code-signed, so Windows SmartScreen may warn you. To continue, choose **More info**, then **Run anyway**. To check your download first, compare the output of `Get-FileHash` with the `.sha256` file.

### Known limits

- Windows only. Linux and macOS are untested.
- One account at a time, without brand accounts, uploaded songs or podcasts.
- Changes to synced items need an internet connection.
- No automatic updates.
- Gapless playback has not been checked on YouTube albums.

## 0.9.0-beta.1

First public beta, for Windows only. See the [README](README.md) for features and known limits.
