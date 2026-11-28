"""Feature switches and the parts of the HTTP contract that need no network."""

import os
import tempfile
import unittest
from unittest import mock

from klang import alexa, config, wishes


class Switches(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        patcher = mock.patch.multiple(config, DATA_DIR=self.tmp.name, LIDARR_URL="", LIDARR_API_KEY="",
                                      SLSKD_URL="", SLSKD_API_KEY="", YOUTUBE=False)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.addCleanup(self.tmp.cleanup)

    def test_wishes_are_404_without_a_source(self):
        self.assertEqual(wishes.handle("POST", "/klang-requests/track", {"artist": "a", "title": "b"})[0], 404)
        self.assertEqual(wishes.handle("POST", "/klang-requests/artist", {"name": "a"})[0], 404)
        self.assertEqual(wishes.handle("GET", "/klang-requests/", None), (200, []))

    def test_artist_wishes_need_lidarr_even_with_youtube(self):
        with mock.patch.object(config, "YOUTUBE", True):
            self.assertTrue(config.tracks_on())
            self.assertEqual(wishes.handle("POST", "/klang-requests/artist", {"name": "a"})[0], 404)

    def test_history_works_without_any_source(self):
        wishes.handle("POST", "/klang-requests/history", {"kind": "album", "id": "1", "name": "A", "cover": "c"})
        wishes.handle("POST", "/klang-requests/history", {"kind": "playlist", "id": "2", "name": "P"})
        code, value = wishes.handle("POST", "/klang-requests/history", {"kind": "album", "id": "1", "name": "A"})
        self.assertEqual(code, 200)
        history = wishes.handle("GET", "/klang-requests/history", None)[1]
        self.assertEqual([(h["kind"], h["id"]) for h in history], [("album", "1"), ("playlist", "2")])
        self.assertTrue(os.path.exists(os.path.join(self.tmp.name, "history.json")))
        self.assertEqual(wishes.handle("POST", "/klang-requests/history", {"kind": "album"})[0], 400)

    def test_alexa_and_echo_need_all_their_settings(self):
        full = dict(ALEXA_PATH_TOKEN="t" * 20, ALEXA_SKILL_IDS={"amzn1.ask.skill.x"},
                    PUBLIC_BASE="https://music.example.com", NAVIDROME_USER="u", NAVIDROME_PASSWORD="p",
                    HA_WEBHOOK_URL="http://ha:8123", HA_WEBHOOK_ID="hook", ECHOS=[("kitchen", "Kitchen")])
        with mock.patch.multiple(config, **full):
            self.assertTrue(config.alexa_on())
            self.assertTrue(config.echo_on())
        for name in ("ALEXA_PATH_TOKEN", "PUBLIC_BASE", "NAVIDROME_PASSWORD"):
            with mock.patch.multiple(config, **dict(full, **{name: ""})):
                self.assertFalse(config.alexa_on(), name)
                self.assertFalse(config.echo_on(), name)
        with mock.patch.multiple(config, **dict(full, PUBLIC_BASE="http://music.example.com")):
            self.assertFalse(config.alexa_on())
        with mock.patch.multiple(config, **dict(full, ECHOS=[])):
            self.assertTrue(config.alexa_on())
            self.assertFalse(config.echo_on())


class SkillPieces(unittest.TestCase):
    def test_tokens(self):
        self.assertEqual(alexa.parse_token("ab12.3.4000"), ("ab12", 3, 4000))
        self.assertEqual(alexa.parse_token("nonsense"), (None, None, 0))
        self.assertEqual(alexa.parse_token(None), (None, None, 0))

    def test_language_and_labels(self):
        self.assertEqual(alexa.language({"request": {"locale": "en-GB"}}), "en")
        self.assertEqual(alexa.language({"request": {"locale": "de-DE"}}), "de")
        self.assertEqual(alexa.language({}), "de")
        song = {"kind": "song", "name": "Da Funk", "artist": "Daft Punk"}
        self.assertEqual(alexa.label_text("de", song), "Da Funk von Daft Punk")
        self.assertEqual(alexa.label_text("en", song), "Da Funk by Daft Punk")
        self.assertEqual(alexa.label_text("de", {"kind": "playlist", "name": "Wünsche"}), "die Playlist Wünsche")
        self.assertEqual(set(alexa.TEXT["de"]), set(alexa.TEXT["en"]))

    def test_pick_playlist(self):
        lists = [{"name": "Lieblingslieder"}, {"name": "Party Mix 2025"}, {"name": "Wünsche"}]
        self.assertEqual(alexa.pick_playlist(lists, "wünsche")["name"], "Wünsche")
        self.assertEqual(alexa.pick_playlist(lists, "party mix")["name"], "Party Mix 2025")
        self.assertEqual(alexa.pick_playlist(lists, "mix für die party")["name"], "Party Mix 2025")
        self.assertIsNone(alexa.pick_playlist(lists, "jazz"))


if __name__ == "__main__":
    unittest.main()
