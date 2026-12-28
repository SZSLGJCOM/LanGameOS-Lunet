import json
from pathlib import Path
import sqlite3
import tempfile
import unittest

from compat_db import build_site, bundle, ingest, validate


class CommunityLibraryTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.sample = dict(format="lunet-compat-1", game="570", source="steam", soc="MT6983",
                           version="test", sdk=33, result="可玩", settings={"fpsLimit": 40, "panvkNoafbc": True})

    def report(self, name, **fields):
        path = self.root / name
        path.write_text(json.dumps(self.sample | fields), encoding="utf-8")
        return path

    def test_matching_title_soc_failure_and_deduplication(self):
        one = self.report("one.json")
        ingest(self.db, [one, one, self.report("other.json", game="571"),
                         self.report("failed.json", soc="other", result="启动失败")])
        items = bundle(self.db, "steam", "570")["records"]
        self.assertEqual(["启动失败", "可玩"], [i["result"] for i in items])
        self.assertEqual([self.sample], bundle(self.db, "steam", "570", "mt6983")["records"])
        with self.assertRaises(ValueError):
            bundle(self.db, "epic", "570")

    def test_invalid_batch_does_not_change_existing_reports(self):
        ingest(self.db, [self.report("old.json")])
        with self.assertRaises(ValueError):
            ingest(self.db, [self.report("new.json", sdk=34), self.report("invalid.json", settings={"env": {}})])
        self.assertEqual([self.sample], bundle(self.db, "steam", "570")["records"])

    def test_legacy_and_explicit_display_modes_round_trip(self):
        legacy = {"resolution": "1024x768"}
        settings = [legacy] + [legacy | {"displayMode": mode} for mode in ("smart", "fit", "crop", "stretch")]
        ingest(self.db, [self.report(f"{i}.json", settings=item) for i, item in enumerate(settings)])
        records = bundle(self.db, "steam", "570")["records"]
        self.assertEqual(settings[::-1], [record["settings"] for record in records])

    def test_rejects_untrusted_fields_and_invalid_values(self):
        for fields in [{"game": "0"}, {"game": "../570"}, {"settings": {"fpsLimit": True}},
                       {"settings": {"displayMode": "fill"}}, {"settings": {"displayMode": 1}},
                       {"sdk": 33.0}, {"source": "local"}, {"settings": {"components": {"wine": "x"}}},
                       {"settings": {"resolution": "9000x600"}}, {"soc": "a\nb"}, {"email": "private"},
                       {"version": "🎮" * 41}]:
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                validate(self.sample | fields)

    def test_limit_matches_client(self):
        ingest(self.db, [self.report(f"{i}.json", version=str(i)) for i in range(38)])
        data = bundle(self.db, "steam", "570")
        self.assertEqual("lunet-compat-library-1", data["format"])
        self.assertEqual(32, len(data["records"]))
        self.assertEqual("37", data["records"][0]["version"])

    def test_build_site_is_per_source_and_title_and_never_overwrites(self):
        title = "f" * 64
        ingest(self.db, [self.report("one.json"), self.report("two.json", soc="b", result="启动失败"),
                         self.report("epic.json", source="epic", game=title),
                         self.report("gog.json", source="gog", game=title)])
        site = self.root / "public"
        self.assertEqual(build_site(self.db, site), 3)
        expected = {f"v1/{source}/{game}.json" for source, game in [
            ("steam", "570"), ("epic", title), ("gog", title)]}
        self.assertEqual({p.relative_to(site).as_posix() for p in site.rglob("*") if p.is_file()}, expected)
        for name in expected:
            _, source, game = name.split("/")
            data = (site / name).read_bytes()
            self.assertLessEqual(len(data), 128 * 1024)
            self.assertEqual(json.loads(data.decode("utf-8")), bundle(self.db, source, Path(game).stem))
        sentinel = site / "existing.txt"
        sentinel.write_bytes(b"do not overwrite")
        with self.assertRaises(FileExistsError):
            build_site(self.db, site)
        self.assertEqual(sentinel.read_bytes(), b"do not overwrite")

    def test_site_rejects_corruption_and_does_not_publish_partial_outputs(self):
        site = self.root / "public"
        ingest(self.db, [])
        with self.assertRaisesRegex(ValueError, "no reviewed"):
            build_site(self.db, site)
        ingest(self.db, [self.report("a.json"), self.report("z.json", game="777")])
        self.db.execute("UPDATE reports SET game='../777' WHERE game='777'")
        with self.assertRaisesRegex(ValueError, "mismatched"):
            build_site(self.db, site)
        self.db.execute("UPDATE reports SET game='777', payload='{}' WHERE game='../777'")
        with self.assertRaisesRegex(ValueError, "differs"):
            build_site(self.db, site)
        self.assertEqual(sorted(p.name for p in self.root.iterdir()), ["a.json", "z.json"])


if __name__ == "__main__":
    unittest.main()
