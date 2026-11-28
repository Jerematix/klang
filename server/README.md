# klang server

Everything the klang apps (desktop, iOS, Android) talk to, as one Docker
Compose project: [Navidrome](https://www.navidrome.org/) for the library and
streaming, [Lidarr](https://lidarr.audio/) for whole albums, **klang-server**
for wishes, listening history, the Alexa skill and Echo casting, and
[Caddy](https://caddyserver.com/) in front with automatic HTTPS.

```text
              klang apps                     Amazon Alexa / Echo
                  │  https://DOMAIN                  │  /k/ /stream/ /art/
                  ▼                                  ▼
 ┌──────────────────────────── caddy :80/:443 ──────────────────────────┐
 │  optional gate: X-Api-Key or Basic auth (KLANG_API_KEY)  │ no gate     │
 │   /                  /klang-requests/*   /klang-echo/*   │ (profile    │
 │   │                        │                  │          │  alexa)     │
 └───┼────────────────────────┼──────────────────┼──────────┼─────────────┘
     ▼                        ▼                  ▼          ▼
 navidrome :4533 ◄─ Subsonic ─ klang-server :8080 ◄──────── alexa (forwarder)
     ▲                        │   │    │    │
     │ reads             Lidarr│   │    │    └─ webhook ─► Home Assistant ─► Echo
     │                        ▼   │    │                  (Alexa Media Player)
     │                   lidarr :8686   └─ slskd :5030   (profile soulseek)
     │                        │   └────── ytdlp :8081    (profile youtube)
     │                        ▼
     └──────────── MUSIC_DIR: library/ (Lidarr)  requests/ (wishes, playlist)
```

## Quick start

```bash
cd server
cp .env.example .env
$EDITOR .env          # at least NAVIDROME_PASSWORD; DOMAIN for HTTPS
docker compose up -d
docker compose ps     # all "healthy" after a minute
```

- With `DOMAIN=music.example.com` (DNS pointing at this host, ports 80 and 443
  reachable) Caddy fetches a certificate and serves `https://music.example.com`.
- With `DOMAIN` empty it serves plain HTTP on `HTTP_PORT` (default 80). Use
  that only on a LAN or behind a VPN.
- `NAVIDROME_PASSWORD` creates the Navidrome user `admin` on the first start.
  Left empty, the first visitor of the web UI creates the admin account, so on
  a public domain set it before you start.

Put music into `data/music/` (or point `MUSIC_DIR` at your library). Navidrome
watches the folder and picks up new files by itself.

### Lidarr

Lidarr's web UI listens on `127.0.0.1:8686` of the host only (from another
machine: `ssh -L 8686:localhost:8686 yourserver`). It needs an indexer and a
download client of your choice before it can fetch anything; klang adds its
root folder `/music/library` by itself on the first wish. Set
`LIDARR_API_KEY` in `.env` to any 32 hex characters (`openssl rand -hex 16`):
Lidarr and klang-server both pick it up.

## Log in from the klang app

| Field | Value |
| --- | --- |
| Server | `https://music.example.com` (or `http://<host>:<HTTP_PORT>`) |
| Benutzer / Passwort | a Navidrome user, e.g. `admin` and `NAVIDROME_PASSWORD` |
| Gateway → Header | only with `KLANG_API_KEY`: name `X-Api-Key`, value the key |
| Gateway → Basic Auth | alternatively: user `KLANG_API_USER` (default `klang`), password the key |

The app finds `/klang-requests` and `/klang-echo` on the same address by
itself; features the server does not offer answer 404 and stay hidden or
inactive in the app. More Navidrome users can be added in its web UI.

## Profiles

Optional services, switched on with `COMPOSE_PROFILES=...` in `.env` (comma
separated) or `docker compose --profile <name> up -d`:

| Profile | Starts | Also set in `.env` |
| --- | --- | --- |
| `soulseek` | slskd, a Soulseek client (web UI on `127.0.0.1:5030`) | `SLSKD_SLSK_USERNAME`, `SLSKD_SLSK_PASSWORD`, `SLSKD_WEB_PASSWORD`, `SLSKD_API_KEY` |
| `youtube` | the yt-dlp worker (same image as klang-server) | `YOUTUBE=1` |
| `alexa` | a forwarder that opens `/k/`, `/stream/`, `/art/` to the internet | `PUBLIC_BASE`, `ALEXA_PATH_TOKEN`, `ALEXA_SKILL_ID`; see [alexa/SETUP.md](alexa/SETUP.md) |

slskd shares nothing by default. Soulseek expects you to share: mount a folder
into the slskd container in `compose.yaml` and list it under
`shares: directories:` in `data/slskd/slskd.yml`.

## Legal note

Downloading from Soulseek, YouTube or SoundCloud may infringe copyright or the
terms of service of those platforms, depending on where you live and what you
download. Both are off by default. You are responsible for what you fetch;
prefer music you own, bought or that is freely licensed.

## Environment variables

Everything lives in `.env` (see `.env.example`); empty means off.

| Variable | Default | Meaning |
| --- | --- | --- |
| `DOMAIN` | empty | public name for automatic HTTPS; empty: plain HTTP |
| `HTTP_PORT`, `HTTPS_PORT` | `80`, `443` | host ports of Caddy |
| `PUID`, `PGID` | `1000` | owner of the files the services write |
| `TZ` | `Etc/UTC` | time zone |
| `COMPOSE_PROFILES` | empty | `soulseek`, `youtube`, `alexa` |
| `MUSIC_DIR` | `./data/music` | the library on the host; mounted as `/music` everywhere |
| `DOWNLOADS_DIR` | `./data/downloads` | Lidarr's and slskd's downloads |
| `NAVIDROME_USER` | `admin` | the Navidrome user klang-server uses (Alexa, Echo) |
| `NAVIDROME_PASSWORD` | empty | its password; also creates `admin` on Navidrome's first start |
| `KLANG_API_KEY` | empty | gate in front of everything but the Alexa paths; letters, digits, `._~-` |
| `KLANG_API_USER` | `klang` | user name for the Basic auth variant of the gate |
| `REQUESTS_PLAYLIST` | `Wünsche` | playlist (and folder under `requests/`) for wished tracks |
| `LIDARR_API_KEY` | empty | shared by Lidarr and klang-server; empty turns Lidarr wishes off |
| `LIDARR_PORT` | `8686` | Lidarr web UI on 127.0.0.1 |
| `SLSKD_SLSK_USERNAME`, `SLSKD_SLSK_PASSWORD` | empty | your Soulseek account |
| `SLSKD_WEB_USERNAME`, `SLSKD_WEB_PASSWORD` | `slskd`, `slskd` | slskd's web UI login; change the password |
| `SLSKD_API_KEY` | empty | 16+ characters; klang-server uses Soulseek only when set |
| `SLSKD_PORT`, `SLSKD_LISTEN_PORT` | `5030`, `50300` | slskd web UI (127.0.0.1) and peer port |
| `YOUTUBE` | `0` | `1`: search YouTube and SoundCloud for wishes (needs the profile) |
| `PUBLIC_BASE` | empty | `https://DOMAIN`, as the Echo reaches it |
| `ALEXA_PATH_TOKEN` | empty | secret part of the skill endpoint `/k/<token>/alexa` |
| `ALEXA_SKILL_ID` | empty | `amzn1.ask.skill....`; only this skill is answered (comma separated for several) |
| `STREAM_SECRET` | generated | HMAC key of the stream/cover URLs; kept in `data/klang/stream-secret` when empty |
| `QUEUE_TOKEN` | empty | enables `/queue` (compose network only) and the curl test bypass of the skill |
| `HA_WEBHOOK_URL` | empty | Home Assistant as klang-server reaches it |
| `HA_WEBHOOK_ID` | empty | webhook id of `alexa/home-assistant/klang.yaml` |
| `ECHOS` | empty | `<object id>=<name>,...` of the Alexa Media Player entities |

klang-server reads a few more with sensible defaults, set in `compose.yaml`
if needed: `STREAM_TTL` (21600 s), `PENDING_TTL` (300 s), `MP3_BITRATE` (256),
`ALEXA_VERIFY_SIGNATURE` (`1`; never turn it off on a public server),
`DEEZER_API`, `YTDLP_URL`, `NAVIDROME_URL`, `LIDARR_URL`, `SLSKD_URL`.

What switches a feature on:

| Feature | Needs |
| --- | --- |
| history (`/klang-requests/history`) | always on |
| artist wishes | `LIDARR_API_KEY` |
| track wishes | Lidarr, Soulseek or YouTube (at least one) |
| Alexa skill | `ALEXA_PATH_TOKEN`, `ALEXA_SKILL_ID`, `PUBLIC_BASE` (https), Navidrome login, profile `alexa` |
| Echo casting (`/klang-echo`) | the Alexa skill plus `HA_WEBHOOK_URL`, `HA_WEBHOOK_ID`, `ECHOS` |

`docker compose logs klang-server` prints the result on start, e.g.
`(lidarr on, soulseek off, youtube off, navidrome on, alexa off, echo off)`,
and names what is missing for a half-configured feature.

## HTTP contracts

All JSON. Behind the gate when `KLANG_API_KEY` is set.

### `/klang-requests`: wishes and history

`POST /klang-requests/track` `{"artist": "...", "title": "...", "album": "..."}`
(album optional): `202` with the wish. The album goes to Lidarr (monitored and
searched); the song itself is fetched right away: from the Lidarr library if
it is there, else SoundCloud/YouTube, else Soulseek. It is tagged (Deezer,
iTunes as fallback, with cover), filed under
`requests/<REQUESTS_PLAYLIST>/<Artist>/<Title>.<ext>` and added to the
playlist `<REQUESTS_PLAYLIST>`, which Navidrome imports. The same wish while
the first is still on its way returns the first. `404` when no source is set
up, `400` without artist or title.

`POST /klang-requests/artist` `{"name": "..."}`: `202`, the artist is added
to Lidarr with every album monitored and searched (or searched again when
Lidarr already has it). `404` without Lidarr.

A wish:

```json
{"id": "1795877585678", "kind": "track", "state": "done", "detail": "youtube · Lidarr holt das Album",
 "artist": "...", "title": "...", "album": "...", "path": "/music/requests/...", "at": 1795877586.3}
```

`state` is `queued`, `loading`, `done` or `failed`; `detail` is a short
German text the app shows (`wird gesucht`, `nirgends gefunden`, `nur bei
Streamingdiensten`, `Lidarr lädt alle Alben`, ...). Artist wishes have `name`
instead of `artist`/`title`.

`GET /klang-requests/`: the last 50 wishes, oldest first.

`GET /klang-requests/history`: the places played from lately, newest first,
at most 40: `[{"kind": "album|playlist|artist|favorites", "id", "name", "cover", "at"}]`.
`POST /klang-requests/history` with `{"kind", "id", "name", "cover"}` moves
that place to the front (`kind` and `name` required).

### `/klang-echo`: Echos as speakers

All `404` unless Echo casting is on, which hides the speakers in the app.

- `GET /klang-echo/speakers` → `[{"id": "kitchen_echo", "name": "Kitchen", "kind": "alexa"}]`
- `POST /klang-echo/play` `{"device": "kitchen_echo", "song_ids": ["<navidrome id>", ...], "offset_ms": 0}`
  → `200 {"ok": true, "queued": N, "missing": M, "name": "Kitchen"}`. Stores
  the pending queue (max 500 songs, valid 5 minutes) and calls the Home
  Assistant webhook with `{"device", "queued": true}`. `400` unknown Echo or
  no playable song, `502` Home Assistant did not answer.
- `GET /klang-echo/status?device=kitchen_echo` →
  `{"song_id", "title", "artist", "position_ms", "playing", "index"}`, or
  `{"song_id": null, "playing": false}` when idle.
- `POST /klang-echo/control` `{"device", "action": "pause|resume|next|previous|volume|seek", "volume": 0..1, "position_ms": n}` (seek restarts the song there)
  → `200 {"ok": true}`, passed on to the webhook.

When the app's queue ends, the Echo keeps playing that last artist.

### Alexa (profile `alexa`, no gate)

- `POST /k/<ALEXA_PATH_TOKEN>/alexa`: the skill endpoint. Amazon's request
  signature (`Signature-256`, `SignatureCertChainUrl`), a timestamp within
  150 s and the skill ID are checked.
- `GET /stream/<expiry>-<offset>-<hmac>/<song id>`: audio for the Echo. mp3
  is passed through with Range support; other formats are transcoded to mp3
  by Navidrome. The URL is valid for `STREAM_TTL`.
- `GET /art/<expiry>-<offset>-<hmac>/<cover id>`: cover art for an Echo Show.
- `GET|POST /queue` with `X-Klang-Token: <QUEUE_TOKEN>`: the pending queue
  (`{"song_ids": [...]}`); reachable only inside the compose network.

`GET /healthz` answers `{"ok": true}` (not routed by Caddy).

## Data and backups

Everything that matters is in `server/data/` (and `MUSIC_DIR` /
`DOWNLOADS_DIR` if you moved them):

| Folder | Contents |
| --- | --- |
| `data/music/` | your library, Lidarr's albums (`library/`), wishes (`requests/`) |
| `data/navidrome/` | users, play counts, favourites, playlists (SQLite) |
| `data/lidarr/` | Lidarr's database and settings |
| `data/klang/` | wish list, history, Alexa queues, the stream secret |
| `data/slskd/` | slskd settings and state |
| `data/caddy/` | certificates |
| `data/downloads/` | in-flight downloads, safe to skip |

A consistent copy: `docker compose stop`, copy or snapshot `data/` (and
`.env`), `docker compose start`. Restore by putting the folder back before
`docker compose up -d`.

## Updating

Image versions are pinned in `compose.yaml`. Raise them there, then
`docker compose pull && docker compose up -d --build`. yt-dlp ages fastest:
bump it in `klang-server/requirements.txt` when YouTube downloads start
failing.

## Development

```bash
cd klang-server
python -m unittest          # pure functions, no network, no mutagen needed
python -m klang             # runs the server locally with whatever env you give it
```

The service is standard-library Python; `mutagen` (tags) and `yt-dlp` (worker)
are the only dependencies. Wishes and replies are German, like the app; the
Alexa skill answers in German or English.
