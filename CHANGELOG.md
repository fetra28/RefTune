# Changelog

## 1.1.0

RefTune can now update itself. This version still has to be installed by hand; later ones install from inside the app.

### New

- RefTune updates itself. It checks GitHub once a day, downloads new versions in the background, and shows **Install version …** at the top right. Nothing is installed until you click it, and only installers signed by RefTune are accepted. Turn it off in **Settings → About**.
- When YouTube asks for a bot check, RefTune now waits and tries the song again, after 30 seconds and then after 2 minutes, instead of stopping at once. YouTube decides when it asks, so it can still happen.
- Lyrics come from one more source, lrcmux, which finds synced lyrics for songs LRCLIB does not have. If the lyrics are wrong, choose another source on the lyrics page; RefTune remembers it for that song.
- The line being sung grows smoothly and fades from top to bottom. The wave is gone.
- Discord shows the artist's name in the friends list, as in "Listening to Tulus".
- Home no longer shows "Listen again" twice when you are signed in.
- Signing in with Google should last longer than about 12 hours. The sign-in window no longer asks for a session that only that window can renew. If you are already signed in, sign in once more when your session ends.

### Install

You need 64-bit Windows 10 (version 1809) or later. Close RefTune, also from the tray, then run the `setup.exe` file over the version you have. Your library is kept.

The installer is not code-signed, so Windows SmartScreen may warn you. To continue, choose **More info**, then **Run anyway**. To check your download first, compare the output of `Get-FileHash` with the `.sha256` file. RefTune uses the `.sig` file for its own updates; you do not need it.

### Known limits

- RefTune is unofficial and relies on YouTube's internal API, so playback can stop working until a new version is released.
- Google can still end a sign-in, for example when you change your password.
- Windows only. Linux and macOS are untested.
- One account at a time, without brand accounts, uploaded songs or podcasts.
- Gapless playback has not been checked on YouTube albums.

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
