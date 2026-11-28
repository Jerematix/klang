"""A private Alexa custom skill that plays the Navidrome library on an Echo
(AudioPlayer interface), and the app-facing /klang-echo routes.

  POST /k/<ALEXA_PATH_TOKEN>/alexa   the skill endpoint (Amazon signs it)
  GET  /stream/<exp>-<offset>-<sig>/<song id>   audio for the Echo (HMAC, expires)
  GET  /art/<exp>-<offset>-<sig>/<cover id>     cover art for an Echo Show
  POST /queue, GET /queue            pending queue (header X-Klang-Token: QUEUE_TOKEN)
  GET  /klang-echo/speakers, GET /klang-echo/status?device=
  POST /klang-echo/play, POST /klang-echo/control

"Send to Echo" from the app: /klang-echo/play stores the songs as the pending
queue, then Home Assistant's webhook makes that Echo say "Alexa, öffne klang"
(Alexa Media Player); the skill's LaunchRequest plays the pending queue.

The skill speaks German by default (de-DE); requests from an en-* locale get
English answers. State (queues per Echo and the pending queue) lives in
DATA_DIR/alexa.json, so a restart in the middle of a song does not end it.
"""

import json
import logging
import os
import random
import secrets
import threading
import time
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor

from . import config, signing
from .names import alike, best, plain, split_by, spoken
from .subsonic import api, song_info

log = logging.getLogger("klang.alexa")
RAW_SUFFIXES = {"mp3"}  # served as they are (with Range); everything else is transcoded to mp3
MAX_QUEUE = 500

# -- what the skill says ------------------------------------------------------------

TEXT = {
    "de": {
        "play": "Ich spiele {label}.",
        "by": "{name} von {artist}",
        "playlist": "die Playlist {name}",
        "shuffle": "deine Bibliothek gemischt",
        "what": "Was soll ich spielen?",
        "want": "Was möchtest du hören?",
        "help": ("Sag zum Beispiel: spiele Musik von Daft Punk, spiele das Album Kind of Blue, "
                 "spiele die Playlist Lieblingslieder, oder: spiele zufällige Musik."),
        "offline": "Ich erreiche die Musikbibliothek gerade nicht.",
        "nothing_for": "Ich habe zu {query} nichts gefunden.",
        "instead": "Was soll ich stattdessen spielen?",
        "idle": "Es läuft gerade nichts.",
        "last": "Das war das letzte Lied.",
        "shuffled": "Der Rest der Warteschlange ist jetzt gemischt.",
        "cannot": "Das kann klang noch nicht.",
        "unclear": "Das habe ich nicht verstanden.",
        "failed": "Da ist etwas schiefgegangen.",
        "no_player": ("Dieses Gerät kann über klang nichts abspielen. Im Skill unter Build, Interfaces "
                      "muss der Audio Player eingeschaltet sein."),
    },
    "en": {
        "play": "Playing {label}.",
        "by": "{name} by {artist}",
        "playlist": "the playlist {name}",
        "shuffle": "your library on shuffle",
        "what": "What should I play?",
        "want": "What would you like to hear?",
        "help": ("Say for example: play music by Daft Punk, play the album Kind of Blue, "
                 "play the playlist Favourites, or: play random music."),
        "offline": "I can't reach the music library right now.",
        "nothing_for": "I found nothing for {query}.",
        "instead": "What should I play instead?",
        "idle": "Nothing is playing right now.",
        "last": "That was the last song.",
        "shuffled": "The rest of the queue is shuffled now.",
        "cannot": "klang can't do that yet.",
        "unclear": "Sorry, I didn't get that.",
        "failed": "Something went wrong.",
        "no_player": ("This device can't play through klang. Turn on the Audio Player interface "
                      "under Build, Interfaces in the skill."),
    },
}


def language(payload):
    locale = ((payload or {}).get("request") or {}).get("locale") or ""
    return "en" if locale.lower().startswith("en") else "de"


def say(lang, key, **values):
    return TEXT[lang][key].format(**values)


def label_text(lang, label):
    if label["kind"] == "playlist":
        return say(lang, "playlist", name=label["name"])
    if label.get("artist"):
        return say(lang, "by", name=label["name"], artist=label["artist"])
    return label["name"]


# -- the library ---------------------------------------------------------------------


def search(query, artists=0, albums=0, songs=0):
    result = api("search3", query=query, artistCount=artists, albumCount=albums,
                 songCount=songs).get("searchResult3", {})
    return result.get("artist", []), result.get("album", []), result.get("song", [])


def album_songs(album_id):
    return [song_info(s) for s in api("getAlbum", id=album_id)["album"].get("song", [])]


def artist_albums(artist_id):
    return api("getArtist", id=artist_id)["artist"].get("album", [])


def artist_songs(artist_id):
    out = []
    for album in artist_albums(artist_id):
        out.extend(album_songs(album["id"]))
        if len(out) >= MAX_QUEUE:
            break
    return out[:MAX_QUEUE]


def random_songs(n=100):
    return [song_info(s) for s in api("getRandomSongs", size=n).get("randomSongs", {}).get("song", [])]


ARTISTS = {"at": 0.0, "list": []}


def all_artists():
    if time.time() - ARTISTS["at"] > 600:
        index = api("getArtists").get("artists", {}).get("index", [])
        ARTISTS["list"] = [a for i in index for a in i.get("artist", [])]
        ARTISTS["at"] = time.time()
    return ARTISTS["list"]


def continue_with(first):
    """After a song or an album: the rest of that album, then the artist's
    other songs shuffled, so the music doesn't stop after one track."""
    out = list(first)
    have = {x["id"] for x in out}
    head = out[0] if out else None
    if head and len(out) == 1 and head.get("albumId"):
        try:
            album = album_songs(head["albumId"])
            pos = next((i for i, x in enumerate(album) if x["id"] == head["id"]), -1)
            following = [x for x in album[pos + 1:] if x["id"] not in have]
            out += following
            have |= {x["id"] for x in following}
        except Exception as error:
            log.warning("album of song failed: %s", error)
    if head and head.get("artistId"):
        try:
            rest = [x for x in artist_songs(head["artistId"]) if x["id"] not in have]
            random.shuffle(rest)
            out += rest
        except Exception as error:
            log.warning("artist songs failed: %s", error)
    return out[:MAX_QUEUE]


def resolve_artist(query, strict=False):
    """The library artist meant by a spoken name, or None."""
    for q in dict.fromkeys([query, spoken(query)]):
        artists, _, _ = search(q, artists=10)
        found = best(artists, query, floor=0.8)
        if found:
            return found
    found = best(all_artists(), query, floor=0.8)
    if found or strict:
        return found
    artists, _, _ = search(query, artists=10)
    return artists[0] if artists else None


# Finders: ({"kind", "name", "artist"}, songs), or (None, []).


def find_artist(query):
    artist = resolve_artist(query)
    if not artist:
        return None, []
    songs = artist_songs(artist["id"])
    random.shuffle(songs)
    return {"kind": "artist", "name": artist["name"]}, songs


def find_song_by(query):
    title, who = split_by(query)
    if not title:
        return None, []
    artist = resolve_artist(who, strict=True)
    if not artist:
        return None, []
    pool = artist_songs(artist["id"])
    if not pool:
        return None, []
    hit = max(pool, key=lambda x: alike(x["title"], title))
    if alike(hit["title"], title) < 0.6:
        album = best(artist_albums(artist["id"]), title, floor=0.7)
        if album:
            return ({"kind": "album", "name": album.get("name"), "artist": artist["name"]},
                    continue_with(album_songs(album["id"])))
        return None, []
    return {"kind": "song", "name": hit["title"], "artist": hit["artist"]}, continue_with([hit])


def find_album(query):
    title, who = split_by(query)
    artist = resolve_artist(who, strict=True) if who else None
    if artist:
        album = best(artist_albums(artist["id"]), title, floor=0.6)
        if album:
            return ({"kind": "album", "name": album.get("name"), "artist": artist["name"]},
                    continue_with(album_songs(album["id"])))
    _, albums, _ = search(query, albums=10)
    album = best(albums, query)
    if not album:
        return None, []
    return ({"kind": "album", "name": album.get("name"), "artist": album.get("artist", "")},
            continue_with(album_songs(album["id"])))


def find_song(query):
    label, found = find_song_by(query)
    if found:
        return label, found
    _, _, songs = search(query, songs=10)
    if not songs and spoken(query) != plain(query):
        _, _, songs = search(spoken(query), songs=10)
    song = best(songs, query, key="title")
    if not song:
        return None, []
    first = song_info(song)
    return {"kind": "song", "name": first["title"], "artist": first["artist"]}, continue_with([first])


def playlists():
    return api("getPlaylists").get("playlists", {}).get("playlist", [])


def pick_playlist(lists, query):
    """Exact name, then a name containing the query (or the other way), then
    the most shared words."""
    wanted = plain(query)
    for playlist in lists:
        if plain(playlist.get("name")) == wanted:
            return playlist
    for playlist in lists:
        name = plain(playlist.get("name"))
        if name and (wanted in name or name in wanted):
            return playlist
    words = set(wanted.split())
    scored = [(len(words & set(plain(p.get("name")).split())), p) for p in lists]
    scored = [x for x in scored if x[0] > 0]
    return max(scored, key=lambda x: x[0])[1] if scored else None


def playlist_songs(playlist):
    entries = api("getPlaylist", id=playlist["id"])["playlist"].get("entry", [])
    return {"kind": "playlist", "name": playlist["name"]}, [song_info(s) for s in entries][:MAX_QUEUE]


def find_playlist(query):
    playlist = pick_playlist(playlists(), query)
    return playlist_songs(playlist) if playlist else (None, [])


def find_playlist_exact(query):
    wanted = plain(query)
    for playlist in playlists():
        if plain(playlist.get("name")) == wanted:
            return playlist_songs(playlist)
    return None, []


def find_any(query):
    for finder in (find_playlist_exact, find_song_by, find_artist, find_album, find_song):
        label, songs = finder(query)
        if songs:
            return label, songs
    return None, []


FINDERS = {
    "PlayArtistIntent": find_artist,
    "PlayAlbumIntent": find_album,
    "PlaySongIntent": find_song,
    "PlayPlaylistIntent": find_playlist,
    "PlayIntent": find_any,
}


def pending_songs(ids):
    """Song infos for these ids, looked up in parallel; unknown ids are counted."""
    def one(song_id):
        try:
            return song_info(api("getSong", id=song_id)["song"])
        except Exception:
            return None

    with ThreadPoolExecutor(8) as pool:
        found = list(pool.map(one, ids))
    songs = [x for x in found if x]
    return songs, len(found) - len(songs)


# -- state ------------------------------------------------------------------------------

LOCK = threading.RLock()
STATE = {"devices": {}, "pending": None, "echo_ids": {}}


def state_file():
    return os.path.join(config.DATA_DIR, "alexa.json")


def load_state():
    try:
        with open(state_file()) as handle:
            STATE.update(json.load(handle))
    except FileNotFoundError:
        pass
    except Exception as error:
        log.warning("alexa.json unreadable, starting empty: %s", error)
    STATE.setdefault("devices", {})
    STATE.setdefault("pending", None)
    STATE.setdefault("echo_ids", {})


def save_state():
    os.makedirs(config.DATA_DIR, exist_ok=True)
    temporary = state_file() + ".tmp"
    with open(temporary, "w") as handle:
        json.dump(STATE, handle)
    os.replace(temporary, state_file())


def new_queue(device, songs, radio=False):
    q = {"qid": secrets.token_hex(4), "songs": songs, "idx": 0, "offset": 0,
         "radio": bool(radio), "more": radio or None, "updated": time.time()}
    STATE["devices"][device] = q
    return q


def parse_token(token):
    """Our AudioPlayer tokens are '<qid>.<idx>.<base_ms>'."""
    try:
        qid, idx, base = (token or "").split(".")
        return qid, int(idx), int(base)
    except ValueError:
        return None, None, 0


# -- responses -------------------------------------------------------------------------


def public_url(kind, ident, offset=0):
    return config.PUBLIC_BASE + signing.signed_path(config.stream_secret(), kind, ident, config.STREAM_TTL, offset)


def speech(text, end=True, reprompt=None):
    response = {"outputSpeech": {"type": "PlainText", "text": text}, "shouldEndSession": end}
    if reprompt:
        response["reprompt"] = {"outputSpeech": {"type": "PlainText", "text": reprompt}}
    return response


def play_directive(q, idx, offset_ms=0, behavior="REPLACE_ALL", expected_prev=None):
    song = q["songs"][idx]
    if song["suffix"] in RAW_SUFFIXES:
        url_offset, item_offset = 0, offset_ms
    else:
        # A transcoded stream cannot seek; Navidrome starts it at timeOffset.
        url_offset, item_offset = offset_ms // 1000, 0
    stream = {
        "url": public_url("stream", song["id"], url_offset),
        "token": f"{q['qid']}.{idx}.{url_offset * 1000}",
        "offsetInMilliseconds": item_offset,
    }
    if expected_prev:
        stream["expectedPreviousToken"] = expected_prev
    meta = {"title": song["title"] or "klang", "subtitle": song["artist"]}
    if song.get("coverArt"):
        meta["art"] = {"sources": [{"url": public_url("art", song["coverArt"])}]}
    return {"type": "AudioPlayer.Play", "playBehavior": behavior,
            "audioItem": {"stream": stream, "metadata": meta}}


def stop_directive():
    return {"type": "AudioPlayer.Stop"}


def envelope(response):
    return {"version": "1.0", "response": response}


def current_position(q, context):
    """idx and absolute offset (ms) of what the Echo plays for this queue."""
    player = (context or {}).get("AudioPlayer", {})
    qid, idx, base = parse_token(player.get("token"))
    if qid == q["qid"] and idx is not None and idx < len(q["songs"]):
        return idx, base + int(player.get("offsetInMilliseconds", 0))
    return q["idx"], q.get("offset", 0)


def start(device, songs, lang, label=None, radio=False, offset_ms=0):
    q = new_queue(device, songs[:MAX_QUEUE], radio=radio)
    q["offset"] = offset_ms
    save_state()
    response = {"directives": [play_directive(q, 0, offset_ms)], "shouldEndSession": True}
    if label:
        response["outputSpeech"] = {"type": "PlainText", "text": say(lang, "play", label=label)}
    return response


def extend_radio(q):
    """The queue ran out: more of the same artist (reshuffled), or random songs."""
    if len(q["songs"]) >= 2000:  # a day of music; then it ends
        return
    more = q.get("more") or "random"
    try:
        recent = {s["id"] for s in q["songs"][-300:]}
        if isinstance(more, dict) and more.get("artist"):
            pool = artist_songs(more["artist"])
            random.shuffle(pool)
            fresh = [s for s in pool if s["id"] not in recent] or pool
            if fresh:
                q["songs"].extend(fresh[:100])
                return
        q["songs"].extend(s for s in random_songs(50) if s["id"] not in recent)
    except Exception as error:
        log.warning("radio refill failed: %s", error)


def handle_intent(device, intent, context, lang):
    name = intent.get("name", "")
    slots = intent.get("slots") or {}
    q = STATE["devices"].get(device)
    help_text = say(lang, "help")

    if name in FINDERS:
        query = ((slots.get("query") or {}).get("value") or "").strip()
        if not query:
            return speech(say(lang, "what"), end=False, reprompt=help_text)
        try:
            label, songs = FINDERS[name](query)
        except Exception as error:
            log.warning("search failed: %s", error)
            return speech(say(lang, "offline"))
        if not songs:
            return speech(say(lang, "nothing_for", query=query), end=False, reprompt=say(lang, "instead"))
        log.info("%s %r -> %s (%d songs)", name, query, label.get("name"), len(songs))
        artist = songs[0].get("artistId")
        # After a playlist: the library, shuffled; after an artist, album or song: that artist.
        more = "random" if label["kind"] == "playlist" or not artist else {"artist": artist}
        return start(device, songs, lang, label_text(lang, label), radio=more)

    if name == "ShuffleLibraryIntent":
        try:
            songs = random_songs()
        except Exception:
            return speech(say(lang, "offline"))
        return start(device, songs, lang, say(lang, "shuffle"), radio=True)

    if name in ("AMAZON.PauseIntent", "AMAZON.StopIntent", "AMAZON.CancelIntent"):
        if q:
            q["idx"], q["offset"] = current_position(q, context)
            save_state()
        return {"directives": [stop_directive()], "shouldEndSession": True}

    if name in ("AMAZON.ResumeIntent", "AMAZON.StartOverIntent", "AMAZON.NextIntent",
                "AMAZON.PreviousIntent", "AMAZON.RepeatIntent"):
        if not q or not q["songs"]:
            return speech(say(lang, "idle") + " " + help_text, end=False, reprompt=help_text)
        idx, offset = current_position(q, context)
        if name == "AMAZON.NextIntent":
            if idx + 1 >= len(q["songs"]) and q.get("radio"):
                extend_radio(q)
            if idx + 1 >= len(q["songs"]):
                return speech(say(lang, "last"))
            idx, offset = idx + 1, 0
        elif name == "AMAZON.PreviousIntent":
            idx, offset = max(idx - 1, 0), 0
        elif name in ("AMAZON.StartOverIntent", "AMAZON.RepeatIntent"):
            offset = 0
        q["idx"], q["offset"] = idx, offset
        save_state()
        return {"directives": [play_directive(q, idx, offset)], "shouldEndSession": True}

    if name == "AMAZON.ShuffleOnIntent":
        if not q:
            return speech(say(lang, "idle"))
        idx, _ = current_position(q, context)
        rest = q["songs"][idx + 1:]
        random.shuffle(rest)
        q["songs"] = q["songs"][:idx + 1] + rest
        save_state()
        return speech(say(lang, "shuffled"))

    if name in ("AMAZON.ShuffleOffIntent", "AMAZON.LoopOnIntent", "AMAZON.LoopOffIntent"):
        return speech(say(lang, "cannot"))

    if name == "AMAZON.HelpIntent":
        return speech(help_text, end=False, reprompt=say(lang, "want"))

    if name == "AMAZON.NavigateHomeIntent":
        return {"shouldEndSession": True}

    return speech(say(lang, "unclear") + " " + help_text, end=False, reprompt=say(lang, "want"))


def handle_audio_event(device, req, context):
    """AudioPlayer.* and PlaybackController.*: only AudioPlayer directives allowed."""
    rtype = req["type"]
    token = req.get("token") or (context or {}).get("AudioPlayer", {}).get("token")
    qid, idx, base = parse_token(token)
    q = STATE["devices"].get(device)
    mine = q is not None and qid == q["qid"] and idx is not None and idx < len(q["songs"])

    if rtype == "AudioPlayer.PlaybackStarted" and mine:
        q["idx"], q["offset"], q["updated"] = idx, base + int(req.get("offsetInMilliseconds", 0)), time.time()
        q["playing"] = True
        save_state()
    elif rtype == "AudioPlayer.PlaybackStopped" and mine:
        q["idx"], q["offset"] = idx, base + int(req.get("offsetInMilliseconds", 0))
        q["playing"], q["updated"] = False, time.time()
        save_state()
    elif rtype == "AudioPlayer.PlaybackFinished" and mine:
        q["idx"], q["offset"] = idx, 0
        q["playing"], q["updated"] = False, time.time()
        save_state()
    elif rtype == "AudioPlayer.PlaybackNearlyFinished" and mine:
        if idx + 1 >= len(q["songs"]) and q.get("radio"):
            extend_radio(q)
            save_state()
        if idx + 1 < len(q["songs"]):
            return {"directives": [play_directive(q, idx + 1, 0, "ENQUEUE", expected_prev=token)]}
    elif rtype == "AudioPlayer.PlaybackFailed":
        log.warning("playback failed: %s", json.dumps(req.get("error")))
        if mine and idx + 1 < len(q["songs"]):
            q["idx"], q["offset"] = idx + 1, 0
            save_state()
            return {"directives": [play_directive(q, idx + 1)]}
    elif rtype.startswith("PlaybackController.") and q:
        cidx, offset = current_position(q, context)
        if rtype == "PlaybackController.PauseCommandIssued":
            q["idx"], q["offset"] = cidx, offset
            save_state()
            return {"directives": [stop_directive()]}
        if rtype == "PlaybackController.PlayCommandIssued":
            return {"directives": [play_directive(q, cidx, offset)]}
        if rtype == "PlaybackController.NextCommandIssued":
            if cidx + 1 >= len(q["songs"]) and q.get("radio"):
                extend_radio(q)
            if cidx + 1 < len(q["songs"]):
                q["idx"], q["offset"] = cidx + 1, 0
                save_state()
                return {"directives": [play_directive(q, cidx + 1)]}
        if rtype == "PlaybackController.PreviousCommandIssued":
            q["idx"], q["offset"] = max(cidx - 1, 0), 0
            save_state()
            return {"directives": [play_directive(q, q["idx"])]}
    return {}


def handle_alexa(payload):
    """The answer; spoken advice instead of a Play directive where the device
    has no audio player (or the skill's Audio Player interface is off):
    Alexa rejects such answers with a bare "Problem" otherwise."""
    lang = language(payload)
    answer = _handle_alexa(payload, lang)
    system = (payload.get("context") or {}).get("System", {})
    supported = (system.get("device") or {}).get("supportedInterfaces") or {}
    directives = (answer.get("response") or {}).get("directives") or []
    if "AudioPlayer" not in supported and any(d.get("type", "").startswith("AudioPlayer.") for d in directives):
        log.warning("device without AudioPlayer interface; answering with speech")
        return envelope(speech(say(lang, "no_player")))
    return answer


def _handle_alexa(payload, lang):
    req = payload.get("request", {})
    context = payload.get("context", {})
    system = context.get("System", {})
    device = (system.get("device") or {}).get("deviceId", "unknown")
    rtype = req.get("type", "")
    log.info("alexa %s %s device=...%s", rtype, (req.get("intent") or {}).get("name", ""), device[-8:])

    with LOCK:
        if rtype == "LaunchRequest":
            pending = STATE.get("pending")
            if pending and pending.get("expires", 0) > time.time() and pending.get("songs"):
                STATE["pending"] = None
                if pending.get("device"):  # which Alexa device that Echo is, for /klang-echo/status
                    STATE["echo_ids"][pending["device"]] = device
                log.info("launch: playing pending queue (%d songs, for %s)",
                         len(pending["songs"]), pending.get("device") or "any")
                last = pending["songs"][-1].get("artistId")
                more = {"artist": last} if last else "random"
                return envelope(start(device, pending["songs"], lang, radio=more,
                                      offset_ms=int(pending.get("offset_ms") or 0)))
            return envelope(speech(say(lang, "want"), end=False, reprompt=say(lang, "help")))
        if rtype == "IntentRequest":
            return envelope(handle_intent(device, req.get("intent", {}), context, lang))
        if rtype.startswith(("AudioPlayer.", "PlaybackController.")):
            return envelope(handle_audio_event(device, req, context))
        if rtype == "System.ExceptionEncountered":
            log.warning("alexa exception: %s", json.dumps(req.get("error")))
    return envelope({})


def skill_request(headers, body, test=False):
    """(status, JSON) for a POST to the skill endpoint. `test` (the request
    carried QUEUE_TOKEN) skips the signature and timestamp, not the skill id."""
    if config.VERIFY_SIGNATURE and not test:
        error = signing.verify_alexa(headers, body)
        if error:
            log.warning("rejected alexa request: %s", error)
            return 400, {"error": "bad signature"}
    try:
        payload = json.loads(body)
    except ValueError:
        return 400, {"error": "bad json"}
    if not test and not signing.fresh((payload.get("request") or {}).get("timestamp")):
        return 400, {"error": "stale request"}
    app_id = ((((payload.get("context") or {}).get("System") or {}).get("application") or {}).get("applicationId")
              or ((payload.get("session") or {}).get("application") or {}).get("applicationId"))
    if app_id not in config.ALEXA_SKILL_IDS:
        log.warning("rejected applicationId %s", app_id)
        return 400, {"error": "wrong skill"}
    try:
        return 200, handle_alexa(payload)
    except Exception:
        log.exception("alexa handler failed")
        return 200, envelope(speech(say(language(payload), "failed")))


# -- pending queue and Echo casting ----------------------------------------------------------


def set_pending(songs, device, offset_ms=0):
    with LOCK:
        STATE["pending"] = {"songs": songs, "device": device, "offset_ms": offset_ms,
                            "expires": time.time() + config.PENDING_TTL}
        save_state()


def ha_webhook(payload):
    """POST to Home Assistant's klang webhook; an error text, or None."""
    request = urllib.request.Request(f"{config.HA_WEBHOOK_URL}/api/webhook/{config.HA_WEBHOOK_ID}",
                                     data=json.dumps(payload).encode(), method="POST",
                                     headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(request, timeout=10) as response:
            response.read()
        return None
    except Exception as error:
        log.warning("home assistant webhook failed: %s", error)
        return str(error)


def parse(body):
    try:
        data = json.loads(body or b"{}")
    except ValueError:
        return None
    return data if isinstance(data, dict) else None


def queue_post(body):
    data = parse(body)
    if data is None or not isinstance(data.get("song_ids", []), list):
        return 400, {"error": "expected {\"song_ids\": [...]}"}
    ids = [str(i) for i in data.get("song_ids", [])][:MAX_QUEUE]
    songs, missing = pending_songs(ids)
    if not songs:
        return 400, {"error": "no playable song_ids", "missing": missing}
    set_pending(songs, data.get("device"))
    log.info("queue: %d songs pending (missing %d) for %s", len(songs), missing, data.get("device") or "any")
    return 200, {"ok": True, "queued": len(songs), "missing": missing, "expires_in": config.PENDING_TTL}


def queue_get():
    with LOCK:
        pending = STATE.get("pending")
        active = bool(pending and pending.get("expires", 0) > time.time())
        return 200, {"pending": len(pending["songs"]) if active else 0,
                     "device": pending.get("device") if active else None,
                     "devices": len(STATE["devices"])}


def speakers():
    return 200, [{"id": i, "name": n, "kind": "alexa"} for i, n in config.ECHOS]


def echo_play(body):
    """Queue the songs, then have Home Assistant tell that Echo "öffne klang"."""
    data = parse(body)
    try:
        ids = [str(i) for i in data.get("song_ids", [])][:MAX_QUEUE]
        device = str(data.get("device") or "")
        offset_ms = max(0, int(data.get("offset_ms") or 0))
    except (AttributeError, TypeError, ValueError):
        return 400, {"error": "expected {\"song_ids\": [...], \"device\": ...}"}
    names = dict(config.ECHOS)
    if device not in names:
        return 400, {"error": "unknown echo", "echos": list(names)}
    songs, missing = pending_songs(ids)
    if not songs:
        return 400, {"error": "no playable song_ids", "missing": missing}
    set_pending(songs, device, offset_ms)
    error = ha_webhook({"device": device, "queued": True})
    if error:
        return 502, {"error": f"Home Assistant: {error}"}
    log.info("echo: %d songs to %s", len(songs), device)
    return 200, {"ok": True, "queued": len(songs), "missing": missing, "name": names[device]}


def echo_status(device):
    """What an Echo plays now, for the app's progress bar."""
    with LOCK:
        alexa_device = STATE["echo_ids"].get(device)
        q = STATE["devices"].get(alexa_device) if alexa_device else None
        if not q or not q.get("songs") or q["idx"] >= len(q["songs"]):
            return 200, {"song_id": None, "playing": False}
        song = q["songs"][q["idx"]]
        playing = bool(q.get("playing"))
        position = q.get("offset", 0)
        if playing:
            position += int((time.time() - q.get("updated", time.time())) * 1000)
        return 200, {"song_id": song["id"], "title": song["title"], "artist": song["artist"],
                     "album": song.get("album", ""), "cover_art": song.get("coverArt", ""),
                     "duration": song.get("duration", 0), "album_id": song.get("albumId", ""),
                     "artist_id": song.get("artistId", ""),
                     "position_ms": position, "playing": playing, "index": q["idx"]}


def echo_control(body):
    data = parse(body)
    if data is None:
        return 400, {"error": "bad json"}
    device, action = str(data.get("device") or ""), str(data.get("action") or "")
    if device not in dict(config.ECHOS) or action not in ("pause", "resume", "next", "previous", "volume", "seek"):
        return 400, {"error": "unknown echo or action"}
    if action == "seek":
        # Alexa takes directives only as answers, so the song starts over at
        # that point: the rest of the queue as pending, then "open klang" again.
        with LOCK:
            q = STATE["devices"].get(STATE["echo_ids"].get(device))
            if not q or q["idx"] >= len(q["songs"]):
                return 409, {"error": "nothing playing there"}
            try:
                offset_ms = max(0, int(data.get("position_ms") or 0))
            except (TypeError, ValueError):
                return 400, {"error": "position_ms is a number"}
            STATE["pending"] = {"songs": q["songs"][q["idx"]:], "device": device, "offset_ms": offset_ms,
                                "expires": time.time() + config.PENDING_TTL}
            save_state()
        error = ha_webhook({"device": device, "queued": True})
        if error:
            return 502, {"error": f"Home Assistant: {error}"}
        return 200, {"ok": True}
    payload = {"device": device, "action": action}
    if action == "volume":
        try:
            payload["volume"] = max(0.0, min(1.0, float(data.get("volume") or 0)))
        except (TypeError, ValueError):
            return 400, {"error": "volume is 0..1"}
    error = ha_webhook(payload)
    if error:
        return 502, {"error": f"Home Assistant: {error}"}
    return 200, {"ok": True}


def echo_handle(method, path, query, body):
    route = path[len("/klang-echo/"):].strip("/")
    if method == "GET" and route == "speakers":
        return speakers()
    if method == "GET" and route == "status":
        return echo_status((urllib.parse.parse_qs(query).get("device") or [""])[0])
    if method == "POST" and route == "play":
        return echo_play(body)
    if method == "POST" and route == "control":
        return echo_control(body)
    return None


def stream_source(kind, token, ident, ranged):
    """(upstream URL, headers) for a signed /stream or /art request, or an error (status, JSON)."""
    offset = signing.check_sig(config.stream_secret(), kind, token, ident)
    if offset is None:
        return None, (403, {"error": "expired or bad signature"})
    from .subsonic import url as subsonic_url

    headers = {}
    if kind == "art":
        return (subsonic_url("getCoverArt", id=ident, size=600), headers), None
    try:
        suffix = (api("getSong", id=ident)["song"].get("suffix") or "").lower()
    except Exception:
        return None, (404, {"error": "unknown song"})
    if suffix in RAW_SUFFIXES and offset == 0:
        upstream = subsonic_url("stream", id=ident, format="raw")
    else:
        # No estimateContentLength: Navidrome's estimate is often too big, and
        # a client then waits forever for the missing bytes.
        upstream = subsonic_url("stream", id=ident, format="mp3", maxBitRate=config.MP3_BITRATE,
                                timeOffset=offset or None)
    if ranged:
        headers["Range"] = ranged
    return (upstream, headers), None


def start_up():
    if config.alexa_on():
        load_state()
        config.stream_secret()
