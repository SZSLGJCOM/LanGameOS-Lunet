"""Offline checks for the release-only source selection."""
import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock


sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import prepare_release as release


def section(name, hunks):
    path = "src/panfrost/vulkan/" + name
    return f"diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n{hunks}".encode()


class ReleaseRecipeTest(unittest.TestCase):
    def test_remove_only_selected_hunk_in_selected_file(self):
        first = "@@ -10 +10 @@\n-first\n+edited\n"
        later = "@@ -20 +20 @@\n-second\n+changed\n"
        second = section("b.h", first)
        diff = section("a.h", first + later) + second
        self.assertEqual(release.without_rebased_hunks(diff, {("a.h", 10)}),
                         section("a.h", later) + second)
        self.assertEqual(release.without_rebased_hunks(diff, {("a.h", 10), ("a.h", 20)}), second)

    def test_missing_and_duplicate_hunks_fail(self):
        hunk = section("a.h", "@@ -15 +15 @@\n-original\n+patched\n")
        with self.assertRaisesRegex(ValueError, "Missing rebase"):
            release.without_rebased_hunks(hunk, {("a.h", 16)})
        with self.assertRaisesRegex(ValueError, "Duplicate rebase"):
            release.without_rebased_hunks(hunk + hunk, {("a.h", 15)})

    def test_unrelated_failure_rejects_whole_patch(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            directory = root / "src/panfrost/vulkan"
            directory.mkdir(parents=True)
            (directory / "a.h").write_text("first\n")
            patch = root / "edit.patch"
            hunk = "@@ -1 +1 @@\n-first\n+edited\n"
            patch.write_bytes(section("a.h", hunk) + section("missing.h", hunk))
            with self.assertRaisesRegex(ValueError, "Patch did not apply"):
                release.apply(root, patch)
            self.assertEqual((directory / "a.h").read_text(), "first\n")
            self.assertFalse(list(root.rglob("*.rej")))

    def test_tree_digest_covers_files_modes_and_links(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source = root / "untracked"
            source.write_text("original")
            original = release.tree_digest(root)
            source.chmod(0o755)
            self.assertNotEqual(release.tree_digest(root), original)
            source.chmod(0o644)
            link = root / "alias"
            link.symlink_to("untracked")
            before = release.tree_digest(root)
            link.unlink()
            link.symlink_to("other")
            self.assertNotEqual(release.tree_digest(root), before)

    def test_source_download_uses_only_github_and_discards_invalid_bytes(self):
        def fetch(command, *, stdout):
            self.assertTrue(command[-1].startswith("https://github.com/SZSLGJCOM/LanGameOS-Lunet/releases/"))
            stdout.write(payload)
            return subprocess.CompletedProcess(command, status)

        cases = [(b"wrong", 0, False), (b"verified", 22, False), (b"verified", 0, True)]
        for payload, status, accepted in cases:
            with self.subTest(payload=payload, status=status), tempfile.TemporaryDirectory() as temp, \
                    mock.patch.object(release, "TURNIP_SHA", hashlib.sha256(b"verified").hexdigest()), \
                    mock.patch.object(release.subprocess, "run", side_effect=fetch) as run:
                root = Path(temp)
                if accepted:
                    self.assertEqual(release.download_turnip(root).read_bytes(), payload)
                else:
                    with self.assertRaisesRegex(ValueError, "GitHub"):
                        release.download_turnip(root)
                    self.assertFalse(list(root.iterdir()))
                run.assert_called_once()

    def test_archive_mismatch_fails_before_extraction(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            archive = root / "sources.zip"
            archive.write_bytes(b"untrusted")
            with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
                release.prepare(archive, archive, root / "prepared")
            self.assertFalse((root / "prepared").exists())


if __name__ == "__main__":
    unittest.main()
