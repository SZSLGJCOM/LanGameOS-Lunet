"""Offline tests for the pinned Linux package sets and their verification boundaries."""
import hashlib
import lzma
from pathlib import Path
import tempfile
import unittest

from build_debian import LOCK, package_file, prepare_tree, read_packages
from verify_sources import source_files, verify_sources


class LinuxPackagesTest(unittest.TestCase):
    def test_profiles_are_complete_roots(self):
        common = {"base-files", "libc6", "ca-certificates", "python3", "bash", "bash-builtins",
                  "dbus", "xwayland", "x11-xkb-utils", "libwayland-client0", "libxkbregistry0",
                  "libvulkan1", "vulkan-tools", "fonts-dejavu-core"}
        base = {x["name"] for x in read_packages(LOCK, "base")}
        steam = {x["name"] for x in read_packages(LOCK, "steam")}
        self.assertLessEqual(common, base)
        self.assertLess(base, steam)
        desktop = {"fonts-noto-cjk", "libgtk2.0-0t64", "libgtk-3-0t64",
                   "libibus-1.0-5", "libnm0", "libsecret-1-0"}
        self.assertLessEqual(desktop, steam)
        self.assertFalse({"steam", "steam-installer", "steam-launcher"} & steam)

    def test_cache_digest_is_mandatory_even_offline(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            record = {"name": "sample", "archive": "a.deb", "size": "4",
                      "sha256": hashlib.sha256(b"good").hexdigest()}
            (root / "a.deb").write_bytes(b"evil")
            with self.assertRaisesRegex(ValueError, "does not match lock"):
                package_file(root, record, True)

    def test_reject_pool_path_traversal(self):
        data = LOCK.read_text(encoding="utf-8")
        with tempfile.TemporaryDirectory() as temp:
            lock = Path(temp) / "lock"
            lock.write_text(data.replace("debian/pool/main/", "debian/pool/main/../", 1), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "Invalid package"):
                read_packages(lock, "steam")

    def test_escaping_guest_symlink_fails_before_configuration(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            (root / "etc").symlink_to("../outside")
            with self.assertRaisesRegex(ValueError, "Escaping symlink"):
                prepare_tree(root, [])

    def test_source_checksums_cannot_reference_other_directories(self):
        block = b"Checksums-Sha256:\n " + b"a" * 64 + b" 123 ../unrelated"
        with self.assertRaisesRegex(ValueError, "Invalid source entry"):
            source_files(block, "debian/pool/main/a/app")

    def test_wrong_descriptor_version_is_not_accepted(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            pool = root / "debian/pool/main/a/app"
            pool.mkdir(parents=True)
            dsc = b"Source: app\nVersion: 2\n"
            (pool / "app.dsc").write_bytes(dsc)
            sha = hashlib.sha256(dsc).hexdigest()
            index = root / "Sources.xz"
            block = ("Package: app\nVersion: 1\nDirectory: pool/main/a/app\n"
                     f"Checksums-Sha256:\n {sha} {len(dsc)} app.dsc\n\n")
            index.write_bytes(lzma.compress(block.encode()))
            key = ("app", "1")
            row = {"suite": "trixie", "files": [["debian/pool/main/a/app/app.dsc", len(dsc), sha]]}
            with self.assertRaisesRegex(ValueError, "Wrong descriptor"):
                verify_sources([("debian", "trixie", index)], {key}, {key: row}, root)


if __name__ == "__main__":
    unittest.main()
