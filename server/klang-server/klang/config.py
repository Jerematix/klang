"""Everything klang-server does is switched on by environment variables.

A feature whose variables are missing is off, and its routes answer 404, so
the klang apps hide what the server cannot do. See ../../README.md.
"""

import logging
import os
import secrets


def env(name, default=""):
    return (os.environ.get(name) or default).strip()


def flag(name, default="0"):
    return env(name, default).lower() in ("1", "true", "yes", "on")


PORT = int(env("PORT", "8080"))
DATA_DIR = env("DATA_DIR", "/data")

# -- wishes ("Auf den Server laden") ----------------------------------------------
MUSIC_DIR = env("MUSIC_DIR", "/music").rstrip("/")
REQUESTS_DIR = env("REQUESTS_DIR", MUSIC_DIR + "/requests").rstrip("/")
REQUESTS_PLAYLIST = env("REQUESTS_PLAYLIST", "Wünsche")
DEEZER_API = env("DEEZER_API", "https://api.deezer.com").rstrip("/")

LIDARR_URL = env("LIDARR_URL").rstrip("/")
LIDARR_API_KEY = env("LIDARR_API_KEY")

SLSKD_URL = env("SLSKD_URL").rstrip("/")
SLSKD_API_KEY = env("SLSKD_API_KEY")
SLSKD_DOWNLOADS = env("SLSKD_DOWNLOADS", "/downloads/soulseek")

YOUTUBE = flag("YOUTUBE")
YTDLP_URL = env("YTDLP_URL", "http://ytdlp:8081").rstrip("/")

# -- Navidrome (Subsonic API, for Alexa and the Echos) ---------------------------
NAVIDROME_URL = env("NAVIDROME_URL", "http://navidrome:4533").rstrip("/")
NAVIDROME_USER = env("NAVIDROME_USER")
NAVIDROME_PASSWORD = os.environ.get("NAVIDROME_PASSWORD", "")

# -- Alexa skill -----------------------------------------------------------------
PUBLIC_BASE = env("PUBLIC_BASE").rstrip("/")
ALEXA_PATH_TOKEN = env("ALEXA_PATH_TOKEN")
ALEXA_SKILL_IDS = {s.strip() for s in env("ALEXA_SKILL_ID").split(",") if s.strip()}
VERIFY_SIGNATURE = env("ALEXA_VERIFY_SIGNATURE", "1") != "0"
QUEUE_TOKEN = env("QUEUE_TOKEN")
STREAM_TTL = int(env("STREAM_TTL", "21600"))  # 6 h
PENDING_TTL = int(env("PENDING_TTL", "300"))  # 5 min
MP3_BITRATE = int(env("MP3_BITRATE", "256"))

# -- Echo casting through Home Assistant -------------------------------------------
HA_WEBHOOK_URL = env("HA_WEBHOOK_URL").rstrip("/")
HA_WEBHOOK_ID = env("HA_WEBHOOK_ID")
# "<Home Assistant object id>=<name shown in the app>,..."
ECHOS = [tuple(part.strip() for part in item.split("=", 1))
         for item in env("ECHOS").split(",") if "=" in item]


def lidarr_on():
    return bool(LIDARR_URL and LIDARR_API_KEY)


def soulseek_on():
    return bool(SLSKD_URL and SLSKD_API_KEY)


def youtube_on():
    return YOUTUBE and bool(YTDLP_URL)


def tracks_on():
    """A wished track can be fetched when at least one source is set up."""
    return lidarr_on() or soulseek_on() or youtube_on()


def navidrome_on():
    return bool(NAVIDROME_URL and NAVIDROME_USER and NAVIDROME_PASSWORD)


def alexa_on():
    return bool(ALEXA_PATH_TOKEN and ALEXA_SKILL_IDS and PUBLIC_BASE.startswith("https://") and navidrome_on())


def echo_on():
    return alexa_on() and bool(HA_WEBHOOK_URL and HA_WEBHOOK_ID and ECHOS)


_SECRET = []


def stream_secret():
    """The HMAC key of the public stream and cover URLs: STREAM_SECRET, else a
    random one kept in DATA_DIR, so links stay valid across restarts."""
    if _SECRET:
        return _SECRET[0]
    value = env("STREAM_SECRET")
    if not value:
        path = os.path.join(DATA_DIR, "stream-secret")
        try:
            with open(path) as handle:
                value = handle.read().strip()
        except FileNotFoundError:
            value = secrets.token_hex(32)
            os.makedirs(DATA_DIR, exist_ok=True)
            with open(path, "w") as handle:
                handle.write(value)
            os.chmod(path, 0o600)
    _SECRET.append(value.encode())
    return _SECRET[0]


def summary():
    def on(value):
        return "on" if value else "off"

    return (f"lidarr {on(lidarr_on())}, soulseek {on(soulseek_on())}, youtube {on(youtube_on())}, "
            f"navidrome {on(navidrome_on())}, alexa {on(alexa_on())}, echo {on(echo_on())}")


def warn_incomplete(log=logging.getLogger("klang")):
    """Say why a feature someone half set up stays off."""
    if (ALEXA_PATH_TOKEN or ALEXA_SKILL_IDS) and not alexa_on():
        missing = [name for name, value in (
            ("ALEXA_PATH_TOKEN", ALEXA_PATH_TOKEN), ("ALEXA_SKILL_ID", ALEXA_SKILL_IDS),
            ("PUBLIC_BASE (https://...)", PUBLIC_BASE.startswith("https://")),
            ("NAVIDROME_USER", NAVIDROME_USER), ("NAVIDROME_PASSWORD", NAVIDROME_PASSWORD)) if not value]
        log.warning("alexa stays off, missing: %s", ", ".join(missing))
    if ALEXA_PATH_TOKEN and len(ALEXA_PATH_TOKEN) < 16:
        log.warning("ALEXA_PATH_TOKEN is short; use at least 16 random characters")
    if (HA_WEBHOOK_URL or HA_WEBHOOK_ID or ECHOS) and not echo_on():
        log.warning("echo casting stays off: it needs the Alexa skill plus HA_WEBHOOK_URL, HA_WEBHOOK_ID and ECHOS")
    if LIDARR_URL and not LIDARR_API_KEY:
        log.info("lidarr is off until LIDARR_API_KEY is set")
    if SLSKD_API_KEY and not SLSKD_URL:
        log.warning("soulseek stays off: SLSKD_URL is missing")
