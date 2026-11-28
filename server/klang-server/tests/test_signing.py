import hashlib
import random
import time
import unittest

from klang import signing

SECRET = b"test-secret"


def probable_prime(bits, rng):
    while True:
        n = rng.getrandbits(bits) | (1 << (bits - 1)) | 1
        if all(n % p for p in (3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37)) and all(
                pow(a, n - 1, n) == 1 for a in (2, 3, 5, 7, 11, 13, 17)):
            return n


def rsa_key(rng, bits=1024):
    e = 65537
    while True:
        p, q = probable_prime(bits // 2, rng), probable_prime(bits // 2, rng)
        phi = (p - 1) * (q - 1)
        if p != q and phi % e:
            return p * q, e, pow(e, -1, phi)


def pkcs1_sign(n, d, body):
    k = (n.bit_length() + 7) // 8
    digest = signing.SHA256_DIGESTINFO + hashlib.sha256(body).digest()
    padded = b"\x00\x01" + b"\xff" * (k - len(digest) - 3) + b"\x00" + digest
    return pow(int.from_bytes(padded, "big"), d, n).to_bytes(k, "big")


class StreamUrls(unittest.TestCase):
    def test_round_trip(self):
        now = 1_800_000_000
        path = signing.signed_path(SECRET, "stream", "song 1", ttl=60, offset=30, now=now)
        kind, token, ident = path.strip("/").split("/")
        self.assertEqual((kind, ident), ("stream", "song%201"))
        self.assertEqual(signing.check_sig(SECRET, "stream", token, "song 1", now=now), 30)

    def test_expired_forged_or_moved(self):
        now = 1_800_000_000
        token = signing.signed_path(SECRET, "stream", "s1", ttl=60, now=now).split("/")[2]
        self.assertIsNone(signing.check_sig(SECRET, "stream", token, "s1", now=now + 61))
        self.assertIsNone(signing.check_sig(b"other", "stream", token, "s1", now=now))
        self.assertIsNone(signing.check_sig(SECRET, "stream", token, "s2", now=now))
        self.assertIsNone(signing.check_sig(SECRET, "art", token, "s1", now=now))
        exp, offset, sig = token.split("-")
        self.assertIsNone(signing.check_sig(SECRET, "stream", f"{exp}-5-{sig}", "s1", now=now))
        self.assertIsNone(signing.check_sig(SECRET, "stream", "garbage", "s1", now=now))
        self.assertIsNone(signing.check_sig(SECRET, "stream", None, "s1", now=now))


class AmazonSignature(unittest.TestCase):
    def test_chain_url(self):
        ok = signing.chain_url_ok
        self.assertTrue(ok("https://s3.amazonaws.com/echo.api/echo-api-cert.pem"))
        self.assertTrue(ok("https://s3.amazonaws.com:443/echo.api/../echo.api/echo-api-cert.pem"))
        self.assertFalse(ok("http://s3.amazonaws.com/echo.api/echo-api-cert.pem"))
        self.assertFalse(ok("https://notamazon.com/echo.api/echo-api-cert.pem"))
        self.assertFalse(ok("https://s3.amazonaws.com/EcHo.aPi/echo-api-cert.pem"))
        self.assertFalse(ok("https://s3.amazonaws.com/invalid.path/echo-api-cert.pem"))
        self.assertFalse(ok("https://s3.amazonaws.com/echo.api/../evil/cert.pem"))
        self.assertFalse(ok("https://s3.amazonaws.com:563/echo.api/echo-api-cert.pem"))
        self.assertFalse(ok(""))

    def test_rsa_sha256(self):
        n, e, d = rsa_key(random.Random(7))
        body = b'{"request": {"type": "LaunchRequest"}}'
        signature = pkcs1_sign(n, d, body)
        self.assertTrue(signing.rsa_sha256_ok(n, e, signature, body))
        self.assertFalse(signing.rsa_sha256_ok(n, e, signature, body + b" "))
        self.assertFalse(signing.rsa_sha256_ok(n, e, signature[:-1], body))

    def test_verify_rejects_missing_headers(self):
        self.assertIsNotNone(signing.verify_alexa({}, b"{}"))
        self.assertIsNotNone(signing.verify_alexa(
            {"SignatureCertChainUrl": "https://example.com/echo.api/x.pem", "Signature-256": "AAAA"}, b"{}"))

    def test_fresh(self):
        now = time.time()
        stamp = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now))
        self.assertTrue(signing.fresh(stamp, now=now))
        self.assertFalse(signing.fresh(stamp, now=now + 200))
        self.assertFalse(signing.fresh("not a time", now=now))
        self.assertFalse(signing.fresh(None, now=now))


if __name__ == "__main__":
    unittest.main()
