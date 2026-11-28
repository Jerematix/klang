"""klang's "Auf den Server laden" and the listening history.

  POST /klang-requests/track   {"artist", "title", "album"?}
       The release is handed to Lidarr (monitored and searched), and the song
       itself is fetched right away: from the Lidarr library if it is there,
       else YouTube/SoundCloud (yt-dlp worker), else Soulseek. It lands in
       REQUESTS_DIR/<playlist>/<Artist>/<Title>.<ext>, gets real tags and a
       cover, and is added to the playlist file Navidrome imports.
  POST /klang-requests/artist  {"name"}: added to Lidarr, every album searched.
  GET  /klang-requests/        the last 50 wishes and how far each got.
  GET/POST /klang-requests/history  the places played from lately.

Tracks are fetched one at a time by a worker thread; Navidrome's file
watcher picks the new files up by itself.
"""

import json
import logging
import os
import queue
import shutil
import threading
import time
import urllib.parse

from . import config, sources, tagging
from .names import artist_folder, loose, pick_hits, same_wish, sanitize, slskd_sources, tidy_artist, too_short, variants

log = logging.getLogger("klang.wishes")
LOCK = threading.Lock()
WORK = queue.Queue()
HISTORY_KEEP = 40


def state_path():
    return os.path.join(config.DATA_DIR, "requests.json")


def history_path():
    return os.path.join(config.DATA_DIR, "history.json")


def read_json(path):
    try:
        with open(path) as handle:
            return json.load(handle)
    except Exception:
        return []


def write_json(path, value):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    temporary = path + ".tmp"
    with open(temporary, "w") as handle:
        json.dump(value, handle, ensure_ascii=False, indent=1)
    os.replace(temporary, path)


# -- the wish list -----------------------------------------------------------------


def read_requests():
    return read_json(state_path())


def update(request_id, **fields):
    with LOCK:
        items = read_requests()
        for item in items:
            if item["id"] == request_id:
                item.update(fields, at=time.time())
        write_json(state_path(), items[-200:])


def add(kind, **fields):
    with LOCK:
        items = read_requests()
        for item in items:
            if same_wish(item, kind, fields):
                return item
        item = {"id": f"{int(time.time() * 1000)}", "kind": kind, "state": "queued", "detail": "",
                "at": time.time(), **fields}
        items.append(item)
        write_json(state_path(), items[-200:])
        return item


def get(request_id):
    return next((i for i in read_requests() if i["id"] == request_id), None)


# -- tracks --------------------------------------------------------------------------


def playlist_dir():
    return os.path.join(config.REQUESTS_DIR, sanitize(config.REQUESTS_PLAYLIST))


def m3u_add(path):
    """Add a track to the wish playlist file, newest last. Paths are absolute,
    and Navidrome sees the music folder at the same path as this service."""
    folder = playlist_dir()
    os.makedirs(folder, exist_ok=True)
    m3u = os.path.join(folder, f"{sanitize(config.REQUESTS_PLAYLIST)}.m3u")
    lines = ["#EXTM3U"]
    if os.path.exists(m3u):
        with open(m3u) as handle:
            lines = handle.read().splitlines() or lines
    if path not in lines:
        lines.append(path)
        with open(m3u, "w") as handle:
            handle.write("\n".join(lines) + "\n")


def lidarr_root():
    """Lidarr's first root folder; MUSIC_DIR/library is added when there is none."""
    folders = sources.lidarr("GET", "rootfolder") or []
    if folders:
        return folders[0]
    try:
        created = sources.lidarr("POST", "rootfolder", {
            "name": "Music", "path": config.MUSIC_DIR + "/library",
            "defaultQualityProfileId": 1, "defaultMetadataProfileId": 1,
            "defaultMonitorOption": "none", "defaultNewItemMonitorOption": "none", "defaultTags": []})
        log.info("lidarr root folder %s/library added", config.MUSIC_DIR)
        return created or {}
    except Exception as error:
        log.warning("could not add a Lidarr root folder: %s", error)
        return {}


def lidarr_album(artist, album):
    """Hand the release a wished track is on to Lidarr: monitored and searched
    for, its artist added without monitoring anything else. True when Lidarr
    took it (or already has it)."""
    if not (config.lidarr_on() and album):
        return False
    lidarr = sources.lidarr
    found = lidarr("GET", "album/lookup?" + urllib.parse.urlencode({"term": f"{artist} {album}"})) or []
    match = [a for a in found if loose(a.get("title")) == loose(album)
             and loose((a.get("artist") or {}).get("artistName")) == loose(artist)]
    if not match:
        return False
    release = match[0]
    if release.get("id"):
        if not release.get("monitored"):
            lidarr("PUT", "album/monitor", {"albumIds": [release["id"]], "monitored": True})
        lidarr("POST", "command", {"name": "AlbumSearch", "albumIds": [release["id"]]})
        return True
    folder = lidarr_root()
    foreign = (release.get("artist") or {}).get("foreignArtistId")
    existing = [a for a in lidarr("GET", "artist") or [] if a.get("foreignArtistId") == foreign]
    if existing:
        release["artistId"] = existing[0]["id"]
        release["artist"] = existing[0]
    else:
        release["artist"].update(
            qualityProfileId=folder.get("defaultQualityProfileId") or 1,
            metadataProfileId=folder.get("defaultMetadataProfileId") or 1,
            rootFolderPath=folder.get("path") or config.MUSIC_DIR + "/library",
            monitored=False,
            monitorNewItems="none",
            addOptions={"monitor": "none", "searchForMissingAlbums": False},
        )
    release.update(monitored=True, addOptions={"searchForNewAlbum": True})
    lidarr("POST", "album", release)
    return True


def deliver(src, folder, title):
    """Move a downloaded file into the wish folder under its clean name."""
    os.makedirs(folder, exist_ok=True)
    target = tagging.target_path(folder, title, os.path.splitext(src)[1] or ".mp3")
    if os.path.abspath(src) != os.path.abspath(target):
        shutil.move(src, target)
    return target


def drop(path):
    try:
        os.remove(path)
    except OSError:
        pass


def fetch(artist, title):
    """Find one track. {"source", "path"} for a new file, {"source": "library",
    "library_path"} for one Lidarr has, {"source": None, "streaming"?} for a miss."""
    playlist = sanitize(config.REQUESTS_PLAYLIST)
    folder = artist_folder(playlist_dir(), artist)
    existing = tagging.already_done(folder, title)
    if existing:
        return {"source": "existing", "path": existing}
    in_library = sources.library_hit(artist, title)
    if in_library:
        return {"source": "library", "library_path": in_library}

    phrases = variants(artist, title)
    meta = sources.deezer_meta(artist, title)
    expected = (meta or {}).get("duration")
    if meta and meta.get("artist") and meta.get("title"):
        # The release title finds the auto-generated "<Artist> - Topic" uploads.
        phrases = [f"{meta['artist']} {meta['title']}"] + phrases

    if config.youtube_on():
        for phrase in phrases:
            for source in ("soundcloud", "youtube"):
                for hit in pick_hits(sources.ytdlp_search(source, phrase), artist, title):
                    if not hit.get("url"):
                        continue
                    path = sources.ytdlp_download(source, hit["url"], playlist, artist, title)
                    if path and too_short(tagging.file_length(path), expected):
                        log.info("  %s %s - %s: only a preview, next", source, artist, title)
                        drop(path)
                        path = None
                    if path:
                        return {"source": source, "path": path}

    if config.soulseek_on():
        for phrase in phrases:
            try:
                responses = sources.slskd_search(phrase)
            except Exception as error:
                log.info("  soulseek search failed: %s", type(error).__name__)
                continue
            for candidate in slskd_sources(responses, title)[:3]:
                if not candidate["free"] or candidate["queue"] > 30 or candidate["speed"] < 80_000:
                    continue
                local = sources.slskd_fetch(candidate)
                if local and too_short(tagging.file_length(local), expected):
                    log.info("  soulseek %s - %s: only a preview, next", artist, title)
                    local = None
                if local:
                    return {"source": "soulseek", "path": deliver(local, folder, title)}

    return {"source": None, "streaming": meta} if meta else {"source": None}


def fetch_track(item):
    update(item["id"], state="loading", detail="wird gesucht")
    # The lossless way first: Lidarr gets the whole release. That can take a
    # while, so this one song is fetched right away as well.
    via_lidarr = False
    try:
        via_lidarr = lidarr_album(item["artist"], item.get("album") or "")
    except Exception as error:
        log.warning("lidarr album for %s - %s: %s: %s", item["artist"], item.get("album"),
                    type(error).__name__, error)
    artist = tidy_artist(item["artist"])
    result = fetch(artist, item["title"])
    path = result.get("path") or result.get("library_path")
    if not path:
        if via_lidarr:
            update(item["id"], state="done", detail="Lidarr holt das Album")
            return
        why = "nur bei Streamingdiensten" if result.get("streaming") else "nirgends gefunden"
        update(item["id"], state="failed", detail=why)
        log.info("miss: %s - %s", artist, item["title"])
        return
    if result["source"] in ("soundcloud", "youtube", "soulseek"):
        tagging.enrich(path, artist, item["title"], config.REQUESTS_PLAYLIST)
    m3u_add(path)
    detail = result.get("source") or ""
    if via_lidarr:
        detail += " · Lidarr holt das Album"
    update(item["id"], state="done", detail=detail, path=path)
    log.info("done: %s - %s (%s)", artist, item["title"], result.get("source"))


def worker():
    while True:
        item = WORK.get()
        try:
            fetch_track(item)
        except Exception as error:
            log.exception("failed: %s - %s", item.get("artist"), item.get("title"))
            update(item["id"], state="failed", detail=type(error).__name__)


# -- artists --------------------------------------------------------------------------


def fetch_artist(item):
    lidarr = sources.lidarr
    name = item["name"]
    existing = [a for a in lidarr("GET", "artist") or [] if loose(a.get("artistName")) == loose(name)]
    if existing:
        artist = existing[0]
        if not artist.get("monitored"):
            artist["monitored"] = True
            lidarr("PUT", f"artist/{artist['id']}", artist)
        lidarr("POST", "command", {"name": "ArtistSearch", "artistId": artist["id"]})
        update(item["id"], state="done", detail="Lidarr sucht die fehlenden Alben")
        return
    found = lidarr("GET", "artist/lookup?" + urllib.parse.urlencode({"term": name})) or []
    match = [a for a in found if loose(a.get("artistName")) == loose(name)] or found[:1]
    if not match:
        update(item["id"], state="failed", detail="MusicBrainz kennt den Namen nicht")
        return
    folder = lidarr_root()
    if not folder.get("path"):
        update(item["id"], state="failed", detail="Lidarr hat keinen Root-Ordner")
        return
    artist = match[0]
    artist.update(
        qualityProfileId=folder.get("defaultQualityProfileId") or 1,
        metadataProfileId=folder.get("defaultMetadataProfileId") or 1,
        rootFolderPath=folder["path"],
        monitored=True,
        monitorNewItems="all",
        addOptions={"monitor": "all", "searchForMissingAlbums": True},
    )
    added = lidarr("POST", "artist", artist)
    update(item["id"], state="done", detail="Lidarr lädt alle Alben", lidarr_id=(added or {}).get("id"))
    log.info("artist added to Lidarr: %s", name)


# -- listening history ------------------------------------------------------------------


def read_history():
    return read_json(history_path())


def remember(entry):
    """Put a played-from place at the front; the same place once only."""
    key = (entry.get("kind"), entry.get("id"))
    with LOCK:
        items = [i for i in read_history() if (i.get("kind"), i.get("id")) != key]
        entry = {k: str(entry.get(k) or "") for k in ("kind", "id", "name", "cover")}
        entry["at"] = time.time()
        items.insert(0, entry)
        write_json(history_path(), items[:HISTORY_KEEP])
    return entry


# -- HTTP ---------------------------------------------------------------------------------


def handle(method, path, body):
    """(status, JSON value) for a /klang-requests route, or None when unknown."""
    route = path[len("/klang-requests"):].strip("/")
    if method == "GET":
        if route == "":
            return 200, read_requests()[-50:]
        if route == "history":
            return 200, read_history()
        return None
    if method != "POST":
        return None
    if not isinstance(body, dict):
        return 400, {"error": "JSON erwartet"}
    if route == "history":
        if not (body.get("kind") and body.get("name")):
            return 400, {"error": "kind und name fehlen"}
        return 200, remember(body)
    if route == "track":
        if not config.tracks_on():
            return 404, {"error": "Wünsche sind auf diesem Server nicht eingerichtet"}
        artist, title = str(body.get("artist") or "").strip(), str(body.get("title") or "").strip()
        if not (artist and title):
            return 400, {"error": "artist und title fehlen"}
        item = add("track", artist=artist, title=title)
        album = str(body.get("album") or "").strip()
        if album and not item.get("album"):
            update(item["id"], album=album)
            item["album"] = album
        if item["state"] == "queued":
            WORK.put(item)
        return 202, item
    if route == "artist":
        if not config.lidarr_on():
            return 404, {"error": "Lidarr ist nicht eingerichtet"}
        name = str(body.get("name") or "").strip()
        if not name:
            return 400, {"error": "name fehlt"}
        item = add("artist", name=name)
        try:
            fetch_artist(item)
        except Exception as error:
            log.warning("lidarr artist %s: %s: %s", name, type(error).__name__, error)
            update(item["id"], state="failed", detail=f"Lidarr: {type(error).__name__}")
        return 202, get(item["id"]) or item
    return None


def start():
    """Pick up tracks that were still waiting at the last stop, start the worker."""
    if not config.tracks_on():
        return
    for item in read_requests():
        if item.get("kind") == "track" and item.get("state") in ("queued", "loading"):
            WORK.put(item)
    threading.Thread(target=worker, name="wishes", daemon=True).start()
