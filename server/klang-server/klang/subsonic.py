"""Navidrome through the Subsonic API, as NAVIDROME_USER."""

import hashlib
import json
import secrets
import urllib.parse
import urllib.request

from . import config


class SubsonicError(Exception):
    pass


def _auth_params():
    salt = secrets.token_hex(6)
    token = hashlib.md5((config.NAVIDROME_PASSWORD + salt).encode()).hexdigest()
    return {"u": config.NAVIDROME_USER, "t": token, "s": salt, "v": "1.16.1", "c": "klang-server"}


def url(endpoint, **params):
    query = _auth_params()
    query.update({k: v for k, v in params.items() if v is not None})
    return f"{config.NAVIDROME_URL}/rest/{endpoint}?{urllib.parse.urlencode(query)}"


def api(endpoint, **params):
    params["f"] = "json"
    with urllib.request.urlopen(url(endpoint, **params), timeout=20) as response:
        data = json.load(response)["subsonic-response"]
    if data.get("status") != "ok":
        raise SubsonicError(data.get("error", {}).get("message", "error"))
    return data


def song_info(song):
    return {
        "id": song["id"],
        "title": song.get("title") or "",
        "artist": song.get("artist") or "",
        "album": song.get("album") or "",
        "suffix": (song.get("suffix") or "").lower(),
        "coverArt": song.get("coverArt") or "",
        "duration": int(song.get("duration") or 0),
        "artistId": song.get("artistId") or "",
        "albumId": song.get("albumId") or song.get("parent") or "",
    }
