"""Where a wished track can come from: Deezer (metadata only), Lidarr,
Soulseek through slskd, and YouTube/SoundCloud through the yt-dlp worker."""

import json
import logging
import os
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

from . import config
from .names import artists_of, clean_title, norm

log = logging.getLogger("klang.sources")
USER_AGENT = "klang-server/1"


def get_json(url, timeout=15, headers=None):
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT, **(headers or {})})
    with urllib.request.urlopen(request, timeout=timeout) as response:
        raw = response.read()
    return json.loads(raw) if raw else None


# -- Deezer ----------------------------------------------------------------------


def deezer_meta(artist, title):
    """How the track is really titled, from Deezer's public catalogue.

    Uploads follow the label's release name, not the playlist's
    "Artist - Version" string, so the canonical title is what makes a search
    find the upload; its length is what tells a preview from the song."""
    base = clean_title(title)
    name = artists_of(artist)[0]
    wanted = [w for w in (norm(base), norm(title)) if w]
    words = [w for w in norm(name).split() if len(w) > 2]
    for query in (f"{name} {base}", f"{artist} {base}"):
        url = f"{config.DEEZER_API}/search?" + urllib.parse.urlencode({"q": query, "limit": 5})
        try:
            hits = (get_json(url, timeout=10) or {}).get("data") or []
        except Exception:
            return None
        for hit in hits:
            hit_title = norm(hit.get("title"))
            if not hit_title or not any(w and (w in hit_title or hit_title in w) for w in wanted):
                continue
            hit_artist = norm((hit.get("artist") or {}).get("name"))
            if words and not any(w in hit_artist for w in words):
                continue
            return {
                "title": hit.get("title"),
                "artist": (hit.get("artist") or {}).get("name"),
                "duration": hit.get("duration"),
            }
    return None


# -- Lidarr ----------------------------------------------------------------------


def lidarr(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    request = urllib.request.Request(
        f"{config.LIDARR_URL}/api/v1/{path}",
        data=data,
        method=method,
        headers={"X-Api-Key": config.LIDARR_API_KEY, "Content-Type": "application/json"},
    )
    with urllib.request.urlopen(request, timeout=60) as response:
        raw = response.read()
    return json.loads(raw) if raw else None


LIBRARY = {"at": 0.0, "index": {}}
LIBRARY_TTL = 3600


def library_index():
    """{title key: [(artist key, path)]} of the files Lidarr has, so a wish
    points at them instead of fetching a copy. Rebuilt once an hour."""
    if not config.lidarr_on() or time.time() - LIBRARY["at"] < LIBRARY_TTL:
        return LIBRARY["index"]
    index = {}
    try:
        for artist in lidarr("GET", "artist") or []:
            name = norm(artist.get("artistName"))
            for album in lidarr("GET", f"album?artistId={artist['id']}") or []:
                if not ((album.get("statistics") or {}).get("trackFileCount") or 0):
                    continue
                files = {f["id"]: f["path"] for f in lidarr("GET", f"trackfile?albumId={album['id']}") or []}
                for track in lidarr("GET", f"track?albumId={album['id']}") or []:
                    path = files.get(track.get("trackFileId"))
                    if not path:
                        continue
                    for key in (norm(track.get("title")), norm(clean_title(track.get("title")))):
                        if key:
                            index.setdefault(key, []).append((name, path))
        LIBRARY.update(at=time.time(), index=index)
        log.info("library index: %d titles", len(index))
    except Exception as error:
        LIBRARY["at"] = time.time() - LIBRARY_TTL + 300  # try again in 5 minutes
        log.warning("library index failed: %s", type(error).__name__)
    return LIBRARY["index"]


def library_hit(artist, title):
    index = library_index()
    words = [w for w in norm(artist).split() if len(w) > 2]
    for key in (norm(clean_title(title)), norm(title)):
        for name, path in index.get(key) or []:
            if not words or any(word in name for word in words) or any(
                    word in norm(artist) for word in name.split() if len(word) > 2):
                return path
    return None


# -- Soulseek (slskd) --------------------------------------------------------------

SEARCH_GATE = threading.Semaphore(2)


def slskd(method, path, body=None):
    request = urllib.request.Request(
        f"{config.SLSKD_URL}/api/v0/{path}",
        method=method,
        data=json.dumps(body).encode() if body is not None else None,
        headers={"X-API-Key": config.SLSKD_API_KEY, "Content-Type": "application/json"},
    )
    with urllib.request.urlopen(request, timeout=60) as response:
        return json.loads(response.read() or b"null")


def slskd_search(query, timeout=90):
    """The responses of one Soulseek search, waited for."""
    with SEARCH_GATE:
        search = None
        for attempt in range(8):
            try:
                search = slskd("POST", "searches", {"searchText": query})
                break
            except urllib.error.HTTPError as error:
                if error.code == 429:
                    time.sleep(6 + attempt * 4)
                    continue
                raise
        if not search:
            return []
        end = time.time() + timeout
        data = {}
        while time.time() < end:
            data = slskd("GET", f"searches/{search['id']}") or {}
            if (data.get("state") or "").startswith("Completed"):
                break
            time.sleep(4)
    responses = data.get("responses") or []
    if not responses:
        try:
            responses = slskd("GET", f"searches/{search['id']}/responses") or []
        except Exception:
            responses = []
    return responses


def find_local(remote_name):
    base = os.path.basename((remote_name or "").replace("\\", "/"))
    for root, _, files in os.walk(config.SLSKD_DOWNLOADS):
        if base in files:
            return os.path.join(root, base)
    return None


def slskd_fetch(candidate, timeout=240):
    """Download one Soulseek file; its local path, or None."""
    username = candidate["username"]
    file = candidate["file"]
    try:
        slskd("POST", f"transfers/downloads/{urllib.parse.quote(username)}",
              [{"filename": file["filename"], "size": file.get("size")}])
    except Exception as error:
        log.info("  enqueue failed: %s", type(error).__name__)
        return None
    end = time.time() + timeout
    while time.time() < end:
        try:
            users = slskd("GET", "transfers/downloads") or []
        except Exception:
            time.sleep(5)
            continue
        for user in users:
            for directory in user.get("directories") or []:
                for item in directory.get("files") or []:
                    if item.get("username", username) != username or item.get("filename") != file["filename"]:
                        continue
                    state = item.get("state") or ""
                    if state.startswith("Completed, Succeeded"):
                        local = find_local(file["filename"])
                        if local:
                            return local
                    elif state.startswith(("Completed, Errored", "Completed, Cancelled", "Completed, Rejected",
                                           "Completed, TimedOut", "Errored", "Cancelled")):
                        return None
        time.sleep(5)
    return None


# -- YouTube and SoundCloud (the yt-dlp worker) --------------------------------------


def ytdlp_search(source, query):
    url = f"{config.YTDLP_URL}/search?" + urllib.parse.urlencode({"source": source, "q": query, "limit": 5})
    try:
        return (get_json(url, timeout=150) or {}).get("hits") or []
    except Exception as error:
        log.info("  search %s failed: %s", source, type(error).__name__)
        return []


def ytdlp_download(source, target, playlist, artist, title):
    """Download into the wish folder; the file's path, or None. A protected
    upload is protected on every try, so that ends it right away."""
    query = urllib.parse.urlencode({"url": target, "source": source, "playlist": playlist,
                                    "artist": artist, "title": title})
    for attempt in range(2):
        if attempt:
            time.sleep(5)
        try:
            data = get_json(f"{config.YTDLP_URL}/download?{query}", timeout=320)
        except urllib.error.HTTPError as error:
            body = error.read().decode(errors="replace")
            try:
                data = json.loads(body)
            except ValueError:
                data = {"error": body[:200]}
            message = data.get("error") or ""
            if "DRM" in message or "not available" in message or error.code == 403:
                log.info("  download %s refused: %s", source, message[:90])
                return None
            log.info("  download %s failed: %s %s", source, error.code, message[:90])
            continue
        except Exception as error:
            log.info("  download %s failed: %s", source, type(error).__name__)
            continue
        if (data or {}).get("path"):
            return data["path"]
    return None
