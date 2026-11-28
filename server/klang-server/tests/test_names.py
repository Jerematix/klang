import os
import tempfile
import unittest

from klang import names


class SpokenNames(unittest.TestCase):
    def test_squash_drops_spaces_dots_and_underscores(self):
        for text in ("d. j. dave", "DJ_Dave", "DJ Dave", "dj-dave"):
            self.assertEqual(names.squash(text), "djdave")

    def test_spoken_joins_spelled_letters(self):
        self.assertEqual(names.spoken("d. j. dave"), "dj dave")
        self.assertEqual(names.spoken("a b c and x y"), "abc and xy")

    def test_alike(self):
        self.assertEqual(names.alike("DJ Dave", "d. j. dave"), 1.0)
        self.assertEqual(names.alike("Daft Punk", "daft"), 0.9)
        self.assertEqual(names.alike("", "x"), 0.0)
        self.assertLess(names.alike("Metallica", "Madonna"), 0.6)

    def test_split_by(self):
        self.assertEqual(names.split_by("afterglow von d. j. dave"), ("afterglow", "d. j. dave"))
        self.assertEqual(names.split_by("Around the World by Daft Punk"), ("Around the World", "Daft Punk"))
        self.assertEqual(names.split_by("help by the beatles"), ("help", "beatles"))
        self.assertEqual(names.split_by("das lied vom tod"), ("das lied", "tod"))
        self.assertEqual(names.split_by("kind of blue"), (None, None))

    def test_best_prefers_exact_then_close_then_first(self):
        items = [{"name": "Daft Punk Tribute"}, {"name": "Daft Punk"}]
        self.assertEqual(names.best(items, "daft punk")["name"], "Daft Punk")
        self.assertIsNone(names.best([{"name": "Madonna"}], "metallica", floor=0.8))
        self.assertEqual(names.best([{"name": "Something"}, {"name": "Else"}], "zzz")["name"], "Something")
        self.assertIsNone(names.best([], "x"))


class Titles(unittest.TestCase):
    def test_clean_title(self):
        self.assertEqual(names.clean_title("Desire - Original Mix"), "Desire")
        self.assertEqual(names.clean_title("Song (feat. Someone)"), "Song")
        self.assertEqual(names.clean_title("Song feat. Someone"), "Song")
        self.assertEqual(names.clean_title("Track [Free Download]"), "Track")

    def test_tidy_and_split_artists(self):
        self.assertEqual(names.tidy_artist("A ,B,  C"), "A, B, C")
        self.assertEqual(names.artists_of("A & B feat. C"), ["A", "B", "C"])
        self.assertEqual(names.lead_artist("Kölsch, Michael Mayer"), "Kölsch")

    def test_variants_are_unique_and_end_with_the_title(self):
        phrases = names.variants("Mononoid", "Pure Blue (Beatamines Remix)")
        self.assertEqual(phrases[0], "Mononoid Pure Blue (Beatamines Remix)")
        self.assertEqual(phrases[-1], "Pure Blue (Beatamines Remix)")
        self.assertEqual(len({names.norm(p) for p in phrases}), len(phrases))

    def test_sanitize_folds_accents_and_keeps_umlauts(self):
        self.assertEqual(names.sanitize("Rōnin"), "Ronin")
        self.assertEqual(names.sanitize("Wünsche"), "Wünsche")
        self.assertEqual(names.sanitize("a/b:c"), "a_b_c")
        self.assertEqual(names.sanitize("..."), "unknown")
        self.assertEqual(names.sanitize(""), "unknown")

    def test_artist_folder_reuses_a_folder_that_means_the_same(self):
        with tempfile.TemporaryDirectory() as root:
            os.mkdir(os.path.join(root, "AKA AKA__Thalstroem"))
            self.assertEqual(names.artist_folder(root, "AKA AKA, Thalstroem"),
                             os.path.join(root, "AKA AKA__Thalstroem"))
            self.assertEqual(names.artist_folder(root, "Other"), os.path.join(root, "Other"))
        self.assertEqual(names.artist_folder("/does/not/exist", "X"), "/does/not/exist/X")


class Hits(unittest.TestCase):
    def test_pick_hits_wants_title_and_artist_word_exact_version_first(self):
        hits = [
            {"title": "Pure Blue", "uploader": "Mononoid", "duration": 300, "url": "a"},
            {"title": "Pure Blue (Beatamines Remix)", "uploader": "Beatamines", "duration": 360, "url": "b"},
            {"title": "Something else", "uploader": "Mononoid", "duration": 200, "url": "c"},
            {"title": "Mononoid - Pure Blue (Beatamines Remix) live set", "uploader": "x", "duration": 3600, "url": "d"},
        ]
        picked = names.pick_hits(hits, "Mononoid", "Pure Blue (Beatamines Remix)")
        # "b" lacks an artist word, "c" the title; "d" is the exact version
        # (even though long), "a" only the bare title.
        self.assertEqual([h["url"] for h in picked], ["d", "a"])
        hits.append({"title": "Mononoid - Pure Blue (Beatamines Remix)", "uploader": "x", "duration": 360, "url": "e"})
        self.assertEqual(names.pick_hits(hits, "Mononoid", "Pure Blue (Beatamines Remix)")[0]["url"], "e")

    def test_slskd_sources_prefers_lossless_and_free_slots(self):
        responses = [
            {"username": "slow", "uploadSpeed": 10, "hasFreeUploadSlot": True, "queueLength": 0,
             "files": [{"filename": "Music\\Artist\\01 Desire.mp3", "extension": "mp3"}]},
            {"username": "flac", "uploadSpeed": 5, "hasFreeUploadSlot": True, "queueLength": 2,
             "files": [{"filename": "Music/Artist/02 Desire.flac", "extension": ""},
                       {"filename": "Music/Artist/cover.jpg", "extension": "jpg"}]},
            {"username": "other", "files": [{"filename": "Other Song.mp3", "extension": "mp3"}]},
        ]
        picked = names.slskd_sources(responses, "Desire - Original Mix")
        self.assertEqual([c["username"] for c in picked], ["flac", "slow"])
        self.assertTrue(picked[0]["lossless"])


class Guards(unittest.TestCase):
    def test_too_short_spots_previews(self):
        self.assertTrue(names.too_short(30, 240))  # a 30 s SoundCloud preview
        self.assertFalse(names.too_short(230, 240))
        self.assertTrue(names.too_short(35, None))  # no catalogue length: 40 s minimum
        self.assertFalse(names.too_short(120, None))
        self.assertFalse(names.too_short(0, 240))  # length unknown: keep it

    def test_same_wish_only_while_on_its_way(self):
        item = {"kind": "track", "state": "loading", "artist": "Daft Punk", "title": "Da Funk"}
        self.assertTrue(names.same_wish(item, "track", {"artist": "daft punk", "title": "Da-Funk"}))
        self.assertFalse(names.same_wish(item, "artist", {"artist": "Daft Punk", "title": "Da Funk"}))
        self.assertFalse(names.same_wish(dict(item, state="done"), "track", {"artist": "Daft Punk", "title": "Da Funk"}))

    def test_release_matching(self):
        self.assertTrue(names.same_title("Desire (Original Mix)", "Desire"))
        self.assertTrue(names.same_version("Desire", "Desire - Original Mix"))
        self.assertFalse(names.same_version("Desire (Frost Remix)", "Desire"))
        self.assertTrue(names.same_version("Desire (Frost Remix)", "Desire - Frost Remix"))
        self.assertFalse(names.same_version("Desire (Frost Remix)", "Desire (Other Remix)"))
        self.assertTrue(names.same_artist("Kölsch & Michael Mayer", "Kolsch"))
        self.assertTrue(names.close_length(300, 310))
        self.assertFalse(names.close_length(30, 300))  # the catalogue track is far shorter than the file
        self.assertTrue(names.COMPILATION.search("Ibiza Hits Vol. 3"))


if __name__ == "__main__":
    unittest.main()
