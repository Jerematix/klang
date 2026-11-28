"""Real tags and a cover for a fetched file (mutagen).

Uploads arrive with the uploader's tags: "AaRON - 'Blouson Noir'" by
"PLAYY. Records", no album, no picture. The wish says what the file is, so
the release is looked up in Deezer's catalogue (iTunes as the fallback),
checked by artist, title, version and length, and written into the file with
its cover. A track no catalogue knows keeps the wished artist and title, with
the wish playlist as its album.
"""

import base64
import logging
import os
import urllib.parse
import urllib.request

from . import config
from .names import (COMPILATION, bare, clean_title, close_length, lead_artist, norm, same_artist,
                    same_title, same_version, sanitize)
from .sources import USER_AGENT, get_json

log = logging.getLogger("klang.tagging")
AUDIO = {".mp3", ".flac", ".m4a", ".mp4", ".ogg", ".opus", ".wav"}


def file_length(path):
    """Seconds of audio in the file, 0 when unknown."""
    try:
        from mutagen import File

        audio = File(path)
        return float(audio.info.length) if audio and audio.info else 0.0
    except Exception:
        return 0.0


def get_bytes(url):
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request, timeout=20) as response:
        return response.read()


def find_track(artist, title, seconds):
    """{title, artist, album, cover} of the release, or None. The artist's own
    release wins over a sampler that has the track as well."""
    lead = lead_artist(artist)
    for query in (f'artist:"{lead}" track:"{bare(title)}"', f"{lead} {bare(title)}"):
        try:
            hits = (get_json(f"{config.DEEZER_API}/search?" + urllib.parse.urlencode({"q": query, "limit": 25}))
                    or {}).get("data") or []
        except Exception:
            hits = []
        found = []
        for hit in hits:
            names = " ".join([(hit.get("artist") or {}).get("name") or ""]
                             + [c.get("name") or "" for c in hit.get("contributors") or []])
            album = hit.get("album") or {}
            if (same_title(hit.get("title"), title) and same_version(hit.get("title") or "", title)
                    and same_artist(names, artist) and close_length(hit.get("duration"), seconds)
                    and album.get("cover_xl")):
                found.append({"title": hit.get("title"), "artist": (hit.get("artist") or {}).get("name"),
                              "album": album.get("title"), "cover": album.get("cover_xl")})
        if found:
            own = [hit for hit in found if not COMPILATION.search(hit["album"] or "")]
            return (own or found)[0]
    try:
        results = (get_json("https://itunes.apple.com/search?" + urllib.parse.urlencode(
            {"term": f"{lead} {bare(title)}", "entity": "song", "limit": 10})) or {}).get("results") or []
    except Exception:
        results = []
    for hit in results:
        length = (hit.get("trackTimeMillis") or 0) / 1000
        if (same_title(hit.get("trackName"), title) and same_version(hit.get("trackName") or "", title)
                and same_artist(hit.get("artistName") or "", artist) and close_length(length, seconds)):
            return {"title": hit.get("trackName"), "artist": hit.get("artistName"),
                    "album": hit.get("collectionName"),
                    "cover": (hit.get("artworkUrl100") or "").replace("100x100bb", "1000x1000bb")}
    return None


def write_tags(path, title, artist, album, albumartist, cover):
    """Text tags through mutagen's easy interface, the picture per format."""
    from mutagen import File
    from mutagen.flac import Picture

    audio = File(path, easy=True)
    if audio is None:
        return False
    if audio.tags is None:
        audio.add_tags()
    audio["title"] = [title]
    audio["artist"] = [artist]
    audio["album"] = [album]
    audio["albumartist"] = [albumartist]
    audio.save()
    if not cover:
        return True
    full = File(path)
    extension = os.path.splitext(path)[1].lower()
    if extension == ".mp3":
        from mutagen.id3 import APIC

        full.tags.delall("APIC")
        full.tags.add(APIC(encoding=3, mime="image/jpeg", type=3, desc="Cover", data=cover))
    elif extension == ".flac":
        picture = Picture()
        picture.type, picture.mime, picture.data = 3, "image/jpeg", cover
        full.clear_pictures()
        full.add_picture(picture)
    elif extension in (".m4a", ".mp4"):
        from mutagen.mp4 import MP4Cover

        full.tags["covr"] = [MP4Cover(cover, imageformat=MP4Cover.FORMAT_JPEG)]
    elif extension in (".ogg", ".opus"):
        picture = Picture()
        picture.type, picture.mime, picture.data = 3, "image/jpeg", cover
        full["metadata_block_picture"] = [base64.b64encode(picture.write()).decode()]
    full.save()
    return True


def enrich(path, artist, title, playlist):
    """Tag a freshly fetched file; True when a catalogue knew it."""
    hit = find_track(artist, title, file_length(path))
    try:
        if hit:
            cover = None
            if hit.get("cover"):
                try:
                    cover = get_bytes(hit["cover"])
                except Exception:
                    cover = None
            write_tags(path, hit["title"], hit["artist"], hit["album"], hit["artist"], cover)
            log.info("tagged %s - %s as [%s]", artist, title, hit["album"])
            return True
        write_tags(path, bare(title), artist, playlist, "Various Artists", None)
    except Exception as error:
        log.warning("could not tag %s: %s: %s", path, type(error).__name__, error)
    return False


def already_done(folder, title):
    """A file for this title in the artist folder from an earlier wish."""
    if not os.path.isdir(folder):
        return None
    wanted = [w for w in (norm(title), norm(clean_title(title))) if w]
    names = sorted(os.listdir(folder))
    for name in names:
        if os.path.splitext(name)[1].lower() not in AUDIO:
            continue
        have = norm(os.path.splitext(name)[0])
        if any(have == w or have.startswith(w + " ") for w in wanted):
            return os.path.join(folder, name)
    # Its tag says what a file is when its name was mangled.
    try:
        from mutagen import File
    except ImportError:
        return None
    for name in names[:150]:
        if os.path.splitext(name)[1].lower() not in AUDIO:
            continue
        path = os.path.join(folder, name)
        try:
            audio = File(path, easy=True)
        except Exception:
            continue
        tagged = norm(((audio or {}).get("title") or [""])[0])
        if tagged and tagged in wanted:
            return path
    return None


def target_path(folder, title, extension):
    return os.path.join(folder, sanitize(title) + extension)
