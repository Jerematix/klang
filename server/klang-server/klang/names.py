"""Pure name handling: folding, matching, file names, guards.

Nothing here touches the network or the disk except `artist_folder`, which
only lists a directory. Everything else is covered by tests/.
"""

import difflib
import os
import re
import unicodedata

# -- folding -------------------------------------------------------------------


def fold(text):
    """'Rōnin' -> 'Ronin': accents must not stop a match."""
    decomposed = unicodedata.normalize("NFKD", text or "")
    return "".join(ch for ch in decomposed if not unicodedata.combining(ch))


def loose(text):
    """Letters and digits only: "Kölsch & Michael Mayer" ~ "kolschmichaelmayer"."""
    return re.sub(r"[^a-z0-9]", "", fold(text).lower())


def norm(text):
    """Lower case words without brackets: what a search hit is compared by."""
    text = fold(text).lower()
    text = re.sub(r"\(.*?\)|\[.*?\]", " ", text)
    text = re.sub(r"[^a-z0-9äöüß ]+", " ", text)
    return re.sub(r"\s+", " ", text).strip()


def norm_keep(text):
    """Like norm, but keeps "(Beatamines Remix)": the version is the difference."""
    text = fold(text).lower()
    text = re.sub(r"[^a-z0-9äöüß ]+", " ", text)
    return re.sub(r"\s+", " ", text).strip()


# -- titles and artists ----------------------------------------------------------

FEAT = re.compile(r"\s+(?:feat\.?|ft\.?|featuring)\s+.*$", re.I)
MIX_SUFFIX = re.compile(
    r"\s+-\s+[^-]*?\b(?:originals?|mix|remix|blend|re-?edit|rework|reprise|version|dub|edit|bootleg)\b.*$",
    re.I,
)


def clean_title(title):
    """'Desire - Original Mix' -> 'Desire', 'Song (feat. X)' -> 'Song'."""
    text = re.sub(r"\((?:feat\.?|ft\.?) .*?\)", " ", title or "", flags=re.I)
    text = re.sub(r"\[.*?\]", " ", text)
    text = FEAT.sub("", text)
    text = MIX_SUFFIX.sub("", text)
    text = re.sub(r"\s+", " ", text).strip(" -")
    return text or (title or "")


def tidy_artist(artist):
    """", " and "," must not become different folders for the same artist."""
    text = re.sub(r"\s*,\s*", ", ", artist or "")
    text = re.sub(r"\s+", " ", text).strip(" ,")
    return text or artist


def artists_of(artist):
    parts = [p.strip() for p in re.split(r",|&|\bfeat\b\.?|\bft\b\.?", artist or "") if p.strip()]
    return parts or [artist or ""]


def lead_artist(artist):
    return re.split(r",| & | feat\.? | ft\.? | x | vs\.? ", artist or "", maxsplit=1, flags=re.I)[0].strip()


def variants(artist, title):
    """Search phrases, most specific first, deduplicated, order kept.

    A hit is usually titled like the release ("Fynn - Here Is My Soul (Junge
    Junge feat. Kyle Pearce Remix)"), so the raw title is searched too, with
    the first artist alone: a comma list of four artists matches nothing. The
    title alone comes last, since labels often upload under their own name.
    """
    clean = clean_title(title)
    names = artists_of(artist)
    phrases = [f"{artist} {title}", f"{names[0]} {title}", f"{artist} {clean}", f"{names[0]} {clean}"]
    if len(names) > 1:
        phrases.append(f"{' '.join(names)} {title}")
        phrases.append(f"{' '.join(names[:2])} {clean}")
    phrases.append(title)
    seen, out = set(), []
    for phrase in phrases:
        key = norm(phrase)
        if key and key not in seen:
            seen.add(key)
            out.append(phrase)
    return out


# -- file names ------------------------------------------------------------------


def sanitize(text, limit=80):
    """A safe file name: accents become their base letter, umlauts stay."""
    kept = []
    for char in text or "":
        if re.match(r"[A-Za-z0-9À-ÿ ._&'-]", char):
            kept.append(char)
            continue
        base = fold(char)
        kept.append(base if re.match(r"[A-Za-z0-9]", base) else "_")
    cleaned = "".join(kept).strip()
    return (cleaned[:limit] or "unknown").rstrip(". ") or "unknown"


def folder_key(name):
    """'AKA AKA__Thalstroem' and 'AKA AKA_ Thalstroem' are the same artist."""
    return re.sub(r"\s+", " ", name.replace("_", " ")).strip().lower()


def artist_folder(root, artist):
    """The artist's folder under root, reusing an existing one that means the same."""
    desired = sanitize(tidy_artist(artist))
    target = os.path.join(root, desired)
    if os.path.isdir(target) or not os.path.isdir(root):
        return target
    key = folder_key(desired)
    for name in os.listdir(root):
        candidate = os.path.join(root, name)
        if os.path.isdir(candidate) and folder_key(name) == key:
            return candidate
    return target


# -- search hits -----------------------------------------------------------------


def _seconds(hit):
    try:
        return float(hit.get("duration") or 0)
    except (TypeError, ValueError):
        return 0.0


def pick_hits(hit_list, artist, title):
    """Up to three hits that carry the track title and one of the artist's words.

    The exact version (with its "(X Remix)") comes first, then a hit that only
    matches the bare title; a one-hour live set that mentions the title is not
    the track, so hits longer than 15 minutes go last.
    """
    full = norm_keep(title)
    clean = norm(clean_title(title))
    wanted = [w for w in (full, clean) if w]
    words = [w for w in norm(artist).split() if len(w) > 2]
    hits = []
    for hit in hit_list or []:
        hit_title = norm_keep(hit.get("title"))
        if not hit_title or not any(w in hit_title for w in wanted):
            continue
        haystack = norm((hit.get("uploader") or "") + " " + hit_title)
        if words and not any(w in haystack for w in words):
            continue
        exact = bool(full and full in hit_title)
        hits.append((0 if exact else 1, hit))
    hits.sort(key=lambda pair: (pair[0], 0 if 0 < _seconds(pair[1]) <= 900 else 1))
    return [hit for _, hit in hits[:3]]


def slskd_sources(responses, title):
    """Soulseek files whose name carries the track title, best first:
    lossless, a free upload slot, a short queue, then speed."""
    wanted = norm(clean_title(title))
    if not wanted:
        return []
    candidates = []
    for response in responses or []:
        for file in response.get("files") or []:
            name = norm(os.path.basename((file.get("filename") or "").replace("\\", "/")))
            extension = (file.get("extension") or "").lower().lstrip(".")
            if not extension:
                extension = os.path.splitext(file.get("filename") or "")[1].lower().lstrip(".")
            if wanted not in name or extension not in ("flac", "mp3", "m4a", "wav"):
                continue
            candidates.append({
                "username": response.get("username"),
                "file": file,
                "speed": response.get("uploadSpeed") or 0,
                "free": bool(response.get("hasFreeUploadSlot")),
                "queue": response.get("queueLength") or 0,
                "lossless": extension in ("flac", "wav"),
            })
    candidates.sort(key=lambda c: (c["lossless"], c["free"], -c["queue"], c["speed"]), reverse=True)
    return candidates


# -- guards ----------------------------------------------------------------------


def too_short(length, expected):
    """A preview is not the song: SoundCloud hands out 30 seconds of Go+
    tracks, and some uploads are teasers. `length` is measured on the file,
    `expected` comes from the catalogue (Deezer), both in seconds."""
    if not length:
        return False
    if expected and expected > 60:
        return length < expected * 0.8
    return length < 40


def same_wish(item, kind, fields):
    """The same wish twice while the first is still on its way is one wish."""
    if item.get("kind") != kind or item.get("state") not in ("queued", "loading"):
        return False
    return all(loose(item.get(key)) == loose(value) for key, value in fields.items())


# -- catalogue matching (Deezer, iTunes) -------------------------------------------


def bare(title):
    """A title without what catalogues spell differently: "(Original Mix)",
    "[Radio Edit]", " / KATER101", a trailing "EP", quotes, "snippet"."""
    text = re.sub(r"\(.*?\)|\[.*?\]", " ", title or "")
    text = text.split(" / ")[0]
    text = re.sub(r"\b(snippet|official (video|audio)|hq|hd)\b", " ", text, flags=re.I)
    text = re.sub(r"\s+-\s+(single|ep)$|\s+ep$", "", text.strip(), flags=re.I)
    return text.strip(" \"'") or (title or "").strip()


def name_words(artist):
    """Name words long enough to tell artists apart."""
    return [w for w in re.split(r"[^a-z0-9]+", fold(artist).lower()) if len(w) > 2]


def same_title(hit, wanted):
    a, b = loose(bare(hit)), loose(bare(wanted))
    return bool(a and b) and (a == b or a.startswith(b) or b.startswith(a))


VERSION = re.compile(r"remix|edit|rework|bootleg|\bdub\b|\bvip\b|blend|cover|live")
PLAIN = {"original", "mix", "extended", "radio", "edit", "version", "remix", "feat", "featuring", "remastered", "club"}


def version(title):
    """What sets a version apart: "(Max Styler Extended Remix)", "- Frost Remix"."""
    parts = re.findall(r"\((.*?)\)|\[(.*?)\]", title or "")
    text = " ".join(a or b for a, b in parts)
    if " - " in (title or ""):
        text += " " + title.split(" - ", 1)[1]
    return fold(text).lower()


def same_version(hit, wanted):
    """A remix only matches the same remix; an original never matches a remix."""
    hit_version, wanted_version = version(hit), version(wanted)
    hit_remix, wanted_remix = bool(VERSION.search(hit_version)), bool(VERSION.search(wanted_version))
    if hit_remix != wanted_remix:
        return False
    if not hit_remix:
        return True
    names = [w for w in re.split(r"[^a-z0-9]+", hit_version) if len(w) > 2 and w not in PLAIN]
    return not names or any(w in loose(wanted) for w in names)


def same_artist(hit, wanted):
    names = name_words(wanted)
    hit_words = set(name_words(hit))
    return bool(names) and any(w in hit_words for w in names)


def close_length(hit, seconds):
    """Snippets and radio rips can be shorter; only a clearly longer file is wrong."""
    return not seconds or not hit or seconds <= hit + 25


COMPILATION = re.compile(r"\bvol\.|\bvolume\b|selection|compilation|\bhits\b|best of|mixed by|presents|various|top \d+", re.I)


# -- spoken queries (Alexa) ------------------------------------------------------


def plain(text):
    """Lower case, punctuation as spaces: how a spoken query is compared."""
    return re.sub(r"[^\w ]+", " ", (text or "").lower()).strip()


def squash(text):
    """'d. j. dave', 'DJ_Dave' and 'DJ Dave' all become 'djdave'."""
    return re.sub(r"[\W_]+", "", (text or "").lower())


def spoken(query):
    """Alexa spells some names letter by letter ('d. j. dave'): join single letters."""
    out, run = [], ""
    for word in plain(query).split():
        if len(word) == 1:
            run += word
            continue
        if run:
            out.append(run)
            run = ""
        out.append(word)
    if run:
        out.append(run)
    return " ".join(out)


def alike(a, b):
    """0..1, how close two names are once spaces and punctuation are gone."""
    a, b = squash(a), squash(b)
    if not a or not b:
        return 0.0
    if a == b:
        return 1.0
    if a in b or b in a:
        return 0.9
    return difflib.SequenceMatcher(None, a, b).ratio()


def best(items, query, key="name", floor=0.0):
    """The search hit whose name fits the spoken query best.

    With a floor: the best one if it reaches the floor, else None. Without:
    an exact name, else a close one (0.75), else the server's first hit."""
    if not items:
        return None
    scored = max(items, key=lambda it: alike(it.get(key), query))
    if floor:
        return scored if alike(scored.get(key), query) >= floor else None
    wanted = plain(query)
    for item in items:
        if plain(item.get(key)) == wanted:
            return item
    if alike(scored.get(key), query) >= 0.75:
        return scored
    return items[0]


def split_by(query):
    """'afterglow von d. j. dave' -> ('afterglow', 'd. j. dave'); also "by"."""
    match = re.match(r"^(.+?)\s+(?:von|vom|by)\s+(?:der |den |dem |die |the )?(.+)$", (query or "").strip(), re.I)
    return (match.group(1), match.group(2)) if match else (None, None)
