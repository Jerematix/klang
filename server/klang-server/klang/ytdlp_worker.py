"""The yt-dlp worker (compose profile `youtube`): searches YouTube and
SoundCloud and downloads one upload at a time as mp3, straight into the wish
folder that klang-server and Navidrome share.

  GET /health
  GET /search?source=youtube|soundcloud&q=...&limit=5
      {"hits": [{"title", "uploader", "duration", "url"}]}
  GET /download?url=...&source=...&playlist=...&artist=...&title=...
      {"path": "/music/requests/<playlist>/<Artist>/<Title>.mp3"}, or 4xx {"error"}

It runs on the internal compose network only and accepts only YouTube and
SoundCloud URLs. A separate container, so its traffic can be routed through
a VPN container of your own, and yt-dlp can be updated without touching the
rest.
"""

import glob
import http.server
import json
import logging
import os
import socketserver
import threading
import urllib.parse

from . import config
from .names import artist_folder, sanitize

log = logging.getLogger("klang.ytdlp")
PORT = int(os.environ.get("YTDLP_PORT", "8081"))
ALLOWED_HOSTS = ("youtube.com", "www.youtube.com", "m.youtube.com", "music.youtube.com", "youtu.be",
                 "soundcloud.com", "www.soundcloud.com", "m.soundcloud.com")
SEARCH_PREFIX = {"youtube": "ytsearch", "soundcloud": "scsearch"}
MAX_SECONDS = 1800  # nothing longer than 30 minutes is a track
ONE_AT_A_TIME = threading.Semaphore(1)


def allowed(url):
    parts = urllib.parse.urlsplit(url or "")
    return parts.scheme in ("http", "https") and (parts.hostname or "").lower() in ALLOWED_HOSTS


def search(source, query, limit):
    import yt_dlp

    options = {"quiet": True, "no_warnings": True, "skip_download": True, "cachedir": False,
               "extract_flat": "in_playlist" if source == "youtube" else False}
    with yt_dlp.YoutubeDL(options) as ydl:
        info = ydl.extract_info(f"{SEARCH_PREFIX[source]}{limit}:{query}", download=False) or {}
    hits = []
    for entry in info.get("entries") or []:
        if not entry:
            continue
        url = entry.get("webpage_url") or entry.get("url") or ""
        if source == "youtube" and url and not url.startswith("http"):
            url = f"https://www.youtube.com/watch?v={entry.get('id') or url}"
        hits.append({"title": entry.get("title") or "", "uploader": entry.get("uploader") or entry.get("channel") or "",
                     "duration": entry.get("duration") or 0, "url": url})
    return hits


def download(url, playlist, artist, title):
    import yt_dlp

    folder = artist_folder(os.path.join(config.REQUESTS_DIR, sanitize(playlist)), artist)
    os.makedirs(folder, exist_ok=True)
    base = os.path.join(folder, sanitize(title))

    def short_enough(info, *, incomplete):
        duration = info.get("duration")
        if duration and duration > MAX_SECONDS:
            return "longer than 30 minutes"
        return None

    options = {
        "quiet": True, "no_warnings": True, "noplaylist": True, "cachedir": False,
        "format": "bestaudio/best",
        "outtmpl": base + ".%(ext)s",
        "match_filter": short_enough,
        "max_filesize": 300 * 1024 * 1024,
        "postprocessors": [{"key": "FFmpegExtractAudio", "preferredcodec": "mp3", "preferredquality": "0"}],
    }
    with yt_dlp.YoutubeDL(options) as ydl:
        ydl.download([url])
    path = base + ".mp3"
    if not os.path.exists(path):
        leftovers = [p for p in glob.glob(glob.escape(base) + ".*") if not p.endswith(".mp3")]
        for leftover in leftovers:
            os.remove(leftover)
        raise RuntimeError("nothing downloaded (filtered or unavailable)")
    return path


class Handler(http.server.BaseHTTPRequestHandler):
    server_version = "klang-ytdlp"

    def log_message(self, fmt, *args):
        pass

    def answer(self, code, value):
        body = json.dumps(value, ensure_ascii=False).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        parts = urllib.parse.urlsplit(self.path)
        query = {k: v[0] for k, v in urllib.parse.parse_qs(parts.query).items()}
        if parts.path == "/health":
            return self.answer(200, {"ok": True})
        if parts.path == "/search":
            source = query.get("source", "youtube")
            if source not in SEARCH_PREFIX or not query.get("q"):
                return self.answer(400, {"error": "source youtube|soundcloud and q needed"})
            limit = max(1, min(10, int(query.get("limit") or 5)))
            try:
                return self.answer(200, {"hits": search(source, query["q"], limit)})
            except Exception as error:
                log.info("search %s failed: %s", source, error)
                return self.answer(502, {"error": str(error)[:300]})
        if parts.path == "/download":
            url = query.get("url", "")
            if not allowed(url) or not query.get("title") or not query.get("artist"):
                return self.answer(400, {"error": "a YouTube or SoundCloud url, artist and title needed"})
            with ONE_AT_A_TIME:
                try:
                    path = download(url, query.get("playlist") or config.REQUESTS_PLAYLIST,
                                    query["artist"], query["title"])
                except Exception as error:
                    message = str(error)
                    log.info("download failed: %s", message[:200])
                    code = 403 if ("DRM" in message or "not available" in message) else 422
                    return self.answer(code, {"error": message[:300]})
            log.info("downloaded %s - %s", query["artist"], query["title"])
            return self.answer(200, {"path": path})
        self.answer(404, {"error": "not found"})


class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True


def main():
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(name)s: %(message)s")
    import yt_dlp.version

    log.info("yt-dlp %s worker on :%d, writing to %s", yt_dlp.version.__version__, PORT, config.REQUESTS_DIR)
    Server(("", PORT), Handler).serve_forever()
