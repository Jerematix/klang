"""Signed public URLs for the Echo, and Amazon's request signature.

Stream and cover URLs carry `<expiry>-<offset>-<hmac>` so the Echo can fetch
them without any login, and nobody else can make new ones.

Alexa requests are checked as Amazon asks for self-hosted skills
(https://developer.amazon.com/docs/custom-skills/host-a-custom-skill-as-a-web-service.html):
the certificate chain URL must point into Amazon's echo.api bucket and is
fetched over verified TLS; the leaf's validity and SAN are checked and the
RSA/SHA-256 signature over the body is verified by hand, in the standard
library only.
"""

import base64
import datetime
import hashlib
import hmac
import os
import re
import time
import urllib.parse
import urllib.request

# -- signed URLs -----------------------------------------------------------------


def sign(secret, kind, ident, exp, offset=0):
    message = f"{kind}|{ident}|{exp}|{offset}".encode()
    return hmac.new(secret, message, hashlib.sha256).hexdigest()[:32]


def signed_path(secret, kind, ident, ttl, offset=0, now=None):
    """'/stream/<exp>-<offset>-<sig>/<ident>' valid for ttl seconds."""
    exp = int(now if now is not None else time.time()) + ttl
    sig = sign(secret, kind, ident, exp, offset)
    return f"/{kind}/{exp}-{offset}-{sig}/{urllib.parse.quote(ident, safe='')}"


def check_sig(secret, kind, token, ident, now=None):
    """The offset a token was signed with, or None when it is expired or forged."""
    try:
        exp, offset, sig = token.split("-")
        exp, offset = int(exp), int(offset)
    except (AttributeError, ValueError):
        return None
    if exp < (now if now is not None else time.time()):
        return None
    if not hmac.compare_digest(sig, sign(secret, kind, ident, exp, offset)):
        return None
    return offset


# -- Amazon's signature ----------------------------------------------------------

CERT_CACHE = {}
SHA256_DIGESTINFO = bytes.fromhex("3031300d060960864801650304020105000420")


def tlv(b, i):
    """(tag, content start, content end) of the DER element at i."""
    tag = b[i]
    length = b[i + 1]
    i += 2
    if length & 0x80:
        n = length & 0x7F
        length = int.from_bytes(b[i:i + n], "big")
        i += n
    return tag, i, i + length


def children(b, start, end):
    out = []
    i = start
    while i < end:
        tag, s, e = tlv(b, i)
        out.append((tag, s, e))
        i = e
    return out


def der_time(tag, raw):
    fmt = "%y%m%d%H%M%SZ" if tag == 0x17 else "%Y%m%d%H%M%SZ"
    return datetime.datetime.strptime(raw.decode(), fmt).replace(tzinfo=datetime.timezone.utc)


def parse_leaf(der):
    """(n, e, not_before, not_after, san_bytes) of an X.509 certificate."""
    _, cs, ce = tlv(der, 0)
    _, ts, te = children(der, cs, ce)[0]
    tbs = children(der, ts, te)
    if tbs[0][0] == 0xA0:  # explicit version
        tbs = tbs[1:]
    validity, spki = tbs[3], tbs[5]
    nb, na = children(der, validity[1], validity[2])
    not_before = der_time(nb[0], der[nb[1]:nb[2]])
    not_after = der_time(na[0], der[na[1]:na[2]])
    _, bit = children(der, spki[1], spki[2])
    _, rs, re_ = tlv(der, bit[1] + 1)  # skip the "unused bits" byte
    n_t, e_t = children(der, rs, re_)
    n = int.from_bytes(der[n_t[1]:n_t[2]], "big")
    e = int.from_bytes(der[e_t[1]:e_t[2]], "big")
    san = b""
    for tag, s, _ in tbs[6:]:
        if tag != 0xA3:
            continue
        _, xs, xe = tlv(der, s)
        for _, es, ee in children(der, xs, xe):
            parts = children(der, es, ee)
            if der[parts[0][1]:parts[0][2]] == b"\x55\x1d\x11":  # subjectAltName
                san = der[parts[-1][1]:parts[-1][2]]
    return n, e, not_before, not_after, san


def chain_url_ok(url):
    parts = urllib.parse.urlsplit(url or "")
    path = os.path.normpath(urllib.parse.unquote(parts.path))
    try:
        port = parts.port
    except ValueError:
        return False
    return (parts.scheme.lower() == "https" and (parts.hostname or "").lower() == "s3.amazonaws.com"
            and path.startswith("/echo.api/") and port in (None, 443))


def leaf_key(url):
    cached = CERT_CACHE.get(url)
    if cached and cached["fetched"] > time.time() - 86400:
        return cached
    with urllib.request.urlopen(url, timeout=10) as response:
        pem = response.read().decode()
    block = re.search(r"-----BEGIN CERTIFICATE-----(.+?)-----END CERTIFICATE-----", pem, re.S)
    der = base64.b64decode("".join(block.group(1).split()))
    n, e, nb, na, san = parse_leaf(der)
    entry = {"n": n, "e": e, "nb": nb, "na": na, "san": san, "fetched": time.time()}
    CERT_CACHE[url] = entry
    return entry


def rsa_sha256_ok(n, e, signature, body):
    k = (n.bit_length() + 7) // 8
    if len(signature) != k:
        return False
    m = pow(int.from_bytes(signature, "big"), e, n).to_bytes(k, "big")
    digest = SHA256_DIGESTINFO + hashlib.sha256(body).digest()
    expected = b"\x00\x01" + b"\xff" * (k - len(digest) - 3) + b"\x00" + digest
    return hmac.compare_digest(m, expected)


def verify_alexa(headers, body):
    """None when the request is Amazon's, else why not."""
    url = headers.get("SignatureCertChainUrl", "")
    sig = headers.get("Signature-256", "")
    if not url or not sig or not chain_url_ok(url):
        return "missing or bad SignatureCertChainUrl/Signature-256"
    try:
        key = leaf_key(url)
    except Exception as error:
        return f"cert fetch failed: {error}"
    now = datetime.datetime.now(datetime.timezone.utc)
    if not (key["nb"] <= now <= key["na"]):
        return "cert expired"
    if b"echo-api.amazon.com" not in key["san"]:
        return "cert SAN mismatch"
    try:
        raw = base64.b64decode(sig)
    except Exception:
        return "bad signature encoding"
    if not rsa_sha256_ok(key["n"], key["e"], raw, body):
        return "signature mismatch"
    return None


def fresh(timestamp, now=None, window=150):
    """Amazon's requests must be at most 150 s old."""
    try:
        ts = datetime.datetime.fromisoformat((timestamp or "").replace("Z", "+00:00"))
    except ValueError:
        return False
    return abs((now if now is not None else time.time()) - ts.timestamp()) <= window
