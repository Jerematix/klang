# klang

A small, fast, native music client for **Navidrome** and any other
**Subsonic/OpenSubsonic** server. Written in Rust with egui — one window,
no browser engine, no web app, ~10 MB.

It exists because desktop Subsonic clients either cannot talk to a server that
sits behind an authenticating reverse proxy, or carry a whole Chromium with
them. klang sends the proxy's headers itself.

## Features

- Library browsing: albums (grid with covers), artists, playlists, search
- Album and playlist views with track numbers, duration and one-click play
- Queue: playing from a list keeps the list; previous/next, auto-advance at
  the end of a track, click on the progress line to seek, volume and mute
- Back/forward through the views visited
- Hearts: heart a track in any list or in the player bar; stored on the
  server (Subsonic `star`), so every client sees them; "Lieblingssongs" lists them
- Pictures from outside when the server has none: artist photos from
  Navidrome's agents, then Deezer; album covers from Deezer, then iTunes
- Search as you type; the playing track's bars (and the logo) dance
- The first track of an opened album or playlist, and the next track half a
  minute before the current one ends, are fetched ahead, so play starts at once
- Artist pages: "Beliebt" lists their best-known songs in this library (the
  server's top list via Last.fm if configured, else Deezer's charts, else
  what was played most), then the albums
- Plays are counted on the server (Subsonic `scrobble`): "now playing" at the
  start, a play after half the song or four minutes
- Queue: right click a track for "Als Nächstes spielen" / "Zur Warteschlange
  hinzufügen"; the queue button in the player bar shows what plays next
  (click to jump, right click to move up or remove)
- Streams start once the first 30 seconds are in; the rest loads while it plays
- Speakers: send the queue to an Alexa (or Sonos, Chromecast, AirPlay) through
  Music Assistant; set its URL and a token in the speaker picker
- Back/forward also with ⌘[ ⌘] and the mouse's side buttons
- Search goes beyond the library: below what the server has, "Im Katalog"
  lists Deezer's artists and tracks that are missing, each with a button that
  fetches it to the server (needs the `music-requests` service of the
  homeserver: tracks the importer's way, artists through Lidarr)
- Shuffle: "Zufällig" next to "Alles abspielen", and a toggle in the player bar
  that reshuffles what is left of the queue (off restores the list's order)
- Cover art, loaded lazily and cached as GPU textures
- Plays MP3, FLAC, Ogg/Vorbis, WAV and AAC (Symphonia via rodio)
- **Two auth layers**, because self-hosted servers usually sit behind a proxy:
  - Subsonic token auth (`u`/`t`/`s`) for Navidrome itself
  - any number of static headers for the proxy (`X-Api-Key` is only the
    example; a Cloudflare Access pair or any custom header works the same),
    and/or HTTP Basic
- Settings stored in `~/Library/Application Support/klang/settings.json`
- All network and audio work on background threads; the UI never blocks

## Fonts

The UI is set in [Inter](https://rsms.me/inter/) (regular and semibold, Latin
subsets), embedded from `assets/fonts/` under the SIL Open Font License
(`assets/fonts/OFL.txt`).

## Build

```bash
cargo build --release
./target/release/klang
```

macOS app bundle (double-clickable):

```bash
./scripts/make-app.sh            # -> /Applications/klang.app
```

It carries the app icon (`scripts/make-icon.py` draws it into
`assets/icon/`). A local `post-commit` hook can rebuild the bundle after every
commit:

```bash
printf '#!/bin/sh\n(nohup ./scripts/make-app.sh >/tmp/klang-make-app.log 2>&1 &)\n' > .git/hooks/post-commit
chmod +x .git/hooks/post-commit
```

The bundle is unsigned; `xattr -cr /Applications/klang.app` if Gatekeeper
complains.

`cargo test` renders the real UI headlessly into `target/preview/*.png`, which
is how layout changes get checked without opening a window.

## Phone (Android and iPhone)

The same app runs on phones; below 600 pt width it lays itself out with tabs,
a mini player and a full-screen player.

Android (APK, sideloaded; needs the Android SDK/NDK and `cargo install cargo-apk`):

```bash
export PATH=~/.cargo/bin:$PATH ANDROID_HOME=~/Library/Android/sdk
export ANDROID_NDK_ROOT=$(ls -d ~/Library/Android/sdk/ndk/* | tail -1)
export CARGO_APK_RELEASE_KEYSTORE=~/.android/klang-release.keystore
export CARGO_APK_RELEASE_KEYSTORE_PASSWORD="$(cat ~/.android/klang-release.pass)"
cargo apk build --release --lib       # -> target/release/apk/klang.apk
```

Keep the keystore: an update installs over the old app only with the same key.

iPhone:

```bash
./scripts/make-ios.sh sim       # Simulator build, target/ios/sim/klang.app
./scripts/make-ios.sh device    # a real iPhone; needs KLANG_IOS_IDENTITY and KLANG_IOS_PROFILE
```

On iOS 27 winit's window is attached to the UIScene by hand (`attach_to_scene`);
on Android TLS uses Mozilla's roots, as the system store needs the JVM.

## Connect

Fill in the server URL, your Navidrome user and password. If a reverse proxy
asks for its own credentials first, add them too:

| Field | Meaning |
| --- | --- |
| Server | `https://music.example.org` (no trailing slash needed) |
| Benutzer / Passwort | Navidrome login |
| Gateway → Header | name and value, sent on every request; add as many rows as the proxy needs (`X-Api-Key` is just the placeholder) |
| Gateway → Basic Auth | sent as `Authorization: Basic …` when set |

Older settings files with a single `api_key` are read as an `X-Api-Key`
header row.

## Status

Early but usable. The next things worth adding:

- queue with next/previous and shuffle
- seek bar and gapless playback
- offline cache
- scrobbling
- artist images (currently album covers only)

## License

MIT

## Self-hosting

No server yet? [`server/`](server/README.md) is a Docker Compose setup with
Navidrome, Lidarr and klang-server behind Caddy (automatic HTTPS), plus
optional Soulseek, YouTube and a private Alexa skill:
`cd server && cp .env.example .env && docker compose up -d`.
