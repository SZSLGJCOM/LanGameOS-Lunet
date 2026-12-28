import hashlib
import importlib.util
import io
import json
import shutil
import subprocess
import sys
import tarfile
import unittest
import warnings
import zipfile

import offline_apk as offline
from test_release_catalog import ReleaseFixture


@unittest.skipUnless(shutil.which("zstd") and importlib.util.find_spec("cryptography"),
                     "requires zstd and cryptography")
class OfflineTest(ReleaseFixture, unittest.TestCase):
    def setUp(self):
        super().setUp()
        self.reviewed = {"source": "bundled", "components": self.receipt["components"]}
        for item in self.reviewed["components"]:
            data = (self.payload / item["file"]).read_bytes()
            item.update(size=len(data), sha256=hashlib.sha256(data).hexdigest())
        self.spec.write_text(json.dumps(self.reviewed))
        self.apk = self.base / "test.apk"

    def package(self, edits=None, duplicate=False):
        with zipfile.ZipFile(self.apk, "w") as z:
            for p in self.out.rglob("*"):
                if p.is_file():
                    name = p.relative_to(self.out).as_posix()
                    data = (edits or {}).get(name, p.read_bytes())
                    if data is not None:
                        z.writestr("assets/" + name, data)
            if duplicate:
                with warnings.catch_warnings():
                    warnings.simplefilter("ignore", UserWarning)
                    z.writestr("assets/" + offline.PUBLIC, b"0" * 64)

    def test_assets_verify_and_cannot_be_regenerated_in_place(self):
        result = offline.build(self.spec, self.payload, self.out)
        self.package()
        self.assertEqual(result, offline.verify(self.spec, self.payload, self.apk, result["publicKey"]))
        self.assertEqual(result["components"], 2)
        with self.assertRaisesRegex(ValueError, "reuse"):
            offline.build(self.spec, self.payload, self.out)
        with self.assertRaisesRegex(ValueError, "public key"):
            offline.verify(self.spec, self.payload, self.apk, self.public)

    def test_bad_setup_payload_or_duplicate_is_rejected(self):
        public = offline.build(self.spec, self.payload, self.out)["publicKey"]
        payload = next((self.out / "lunet-offline").glob("*.bin")).relative_to(self.out).as_posix()
        setup = json.loads((self.out / offline.SETUP).read_text())
        tampered = offline.catalog.setup_text(setup["catalog"], setup["sources"], "0" * 128)
        remote = offline.catalog.setup_text(setup["catalog"], "{}", setup["signature"])
        for edits in ({payload: None}, {payload: b"bad"}, {offline.SETUP: tampered}, {offline.SETUP: remote}, {}):
            self.package(edits, duplicate=not edits)
            with self.subTest(fields=list(edits)), self.assertRaises(ValueError):
                offline.verify(self.spec, self.payload, self.apk, public)

    def test_rotation_pins_exact_signed_predecessor_and_preserves_old_entries(self):
        previous = self.base / "previous"
        offline.build(self.spec, self.payload, previous)
        result = offline.build(self.spec, self.payload, self.out, previous)
        self.package()
        self.assertEqual(result, offline.verify(self.spec, self.payload, self.apk, result["publicKey"], previous))
        with self.assertRaises(ValueError):
            offline.verify(self.spec, self.payload, self.apk, result["publicKey"])
        self.package({offline.PREVIOUS: b"0" * 64})
        with self.assertRaisesRegex(ValueError, "pin mismatch"):
            offline.verify(self.spec, self.payload, self.apk, result["publicKey"], previous)
        old = json.loads((previous / offline.SETUP).read_bytes())
        modified = json.loads(old["catalog"])
        modified["components"][0]["priority"] = 999
        with self.assertRaisesRegex(ValueError, "preserve"):
            offline.predecessor(previous, json.dumps(modified))
        (previous / offline.SETUP).write_text(offline.catalog.setup_text(old["catalog"], old["sources"], "0" * 128))
        with self.assertRaisesRegex(ValueError, "previous signature"):
            offline.predecessor(previous, old["catalog"])

    def test_pins_and_exclusive_source_required_before_staging(self):
        item = self.reviewed["components"][0]
        bad = {**item, "size": item["size"] + 1}
        for spec in ({**self.reviewed, "base_url": "https://example.org"},
                     {**self.reviewed, "components": [bad]},
                     {**self.reviewed, "components": [{k: v for k, v in item.items() if k != "sha256"}]}):
            self.spec.write_text(json.dumps(spec))
            with self.assertRaises((SystemExit, ValueError)):
                offline.build(self.spec, self.payload, self.out)
            self.assertFalse(self.out.exists())

    def desktop(self, omit=None, launcher_mode=0o755):
        directory = self.base / "desktop"
        directory.mkdir(exist_ok=True)
        buf = io.BytesIO()
        size = 0
        with tarfile.open(fileobj=buf, mode="w") as tree:
            for path in ("usr/lib/os-release", "usr/lib/ld-linux-aarch64.so.1", "usr/local/bin/lunet-plasma",
                         "usr/bin/bash", "usr/bin/xauth", "usr/bin/xset", "usr/bin/Xwayland",
                         "usr/bin/kwin_x11", "usr/bin/kded5", "usr/bin/plasmashell", "usr/lib/qt5/bin/qdbus",
                         "usr/bin/dbus-run-session", "usr/bin/dbus-uuidgen", "usr/lib/lunet/desktop-qt.so"):
                if path == omit:
                    continue
                member = tarfile.TarInfo("./" + path)
                member.mode = launcher_mode if path == "usr/local/bin/lunet-plasma" else 0o755
                member.size = 4
                tree.addfile(member, io.BytesIO(b"test"))
                size += member.size
            link = tarfile.TarInfo("./usr/bin/bash-copy")
            link.type, link.linkname = tarfile.LNKTYPE, "./usr/bin/bash"
            tree.addfile(link)
            size += 4
        data = subprocess.run(["zstd", "-qc"], input=buf.getvalue(), capture_output=True, check=True).stdout
        (directory / "desktop.tar.zst").write_bytes(data)
        (directory / "desktop.sha256").write_bytes((hashlib.sha256(data).hexdigest() + "  desktop.tar.zst\n").encode())
        (directory / "installed-bytes").write_bytes(f"{size}\n".encode())
        return directory

    def test_desktop_cli_preserves_components_and_verifies_exact_ancestor_chain(self):
        first, second, previous = (self.base / name for name in ("first", "second", "previous"))
        self.spec.write_text(json.dumps({"source": "bundled", "components": self.reviewed["components"][:1]}))
        offline.build(self.spec, self.payload, first)
        self.spec.write_text(json.dumps(self.reviewed))
        offline.build(self.spec, self.payload, second, first)
        offline.build(self.spec, self.payload, previous, second)
        desktop = self.desktop()
        command = [sys.executable, "-B", offline.__file__]
        args = ["--previous-assets", previous, "--desktop-dir", desktop,
                "--ancestor-assets", second, "--ancestor-assets", first]
        built = subprocess.run([*command, "build", *args, "--out", self.out], capture_output=True, check=True)
        result = json.loads(built.stdout)
        self.assertEqual(result["components"], 3)
        old = json.loads(json.loads((previous / offline.SETUP).read_bytes())["catalog"])["components"]
        new = json.loads(json.loads((self.out / offline.SETUP).read_bytes())["catalog"])["components"]
        self.assertEqual(new[:-1], old)
        item = new[-1]
        data = (desktop / "desktop.tar.zst").read_bytes()
        self.assertEqual((item["slot"], item["abi"], item["gpuTiers"]), ("rootfsDesktop", "aarch64-rootfs", []))
        self.assertEqual((item["sha256"], item["size"], item["unpackedSize"]),
                         (hashlib.sha256(data).hexdigest(), len(data), 60))
        self.assertEqual((self.out / "lunet-offline" / (item["sha256"] + ".bin")).read_bytes(), data)
        hashes = [hashlib.sha256((kit / offline.SETUP).read_bytes()).hexdigest().encode()
                  for kit in (previous, second, first)]
        self.assertEqual((self.out / offline.PREVIOUS).read_bytes(), hashes[0])
        self.assertEqual((self.out / offline.ANCESTORS).read_bytes(), b"\n".join(hashes[1:]))
        self.package()
        verified = subprocess.run([*command, "verify", *args, "--apk", self.apk, "--public-key", result["publicKey"]],
                                  capture_output=True, check=True)
        self.assertEqual(json.loads(verified.stdout), result)
        for changed in (None, b"\n".join(hashes[1:]) + b"\n", b"\n".join(hashes[1:][::-1])):
            self.package({offline.ANCESTORS: changed})
            with self.assertRaises(ValueError):
                offline.verify(None, None, self.apk, result["publicKey"], previous, desktop, [second, first])

    def test_desktop_requires_executable_entry_and_session_dependencies(self):
        previous = self.base / "previous"
        offline.build(self.spec, self.payload, previous)
        for path in ("usr/local/bin/lunet-plasma", "usr/bin/kwin_x11", "usr/bin/Xwayland", "usr/bin/plasmashell",
                     "usr/lib/qt5/bin/qdbus", "usr/lib/lunet/desktop-qt.so"):
            with self.subTest(path=path), self.assertRaisesRegex(ValueError, path):
                offline.build(None, None, self.out, previous, self.desktop(omit=path))
            self.assertFalse(self.out.exists())
        with self.assertRaisesRegex(ValueError, "lunet-plasma"):
            offline.build(None, None, self.out, previous, self.desktop(launcher_mode=0o644))

    def test_desktop_sizes_digests_and_old_payloads_are_verified(self):
        previous = self.base / "previous"
        offline.build(self.spec, self.payload, previous)
        desktop = self.desktop()
        (desktop / "installed-bytes").write_bytes(b"61\n")
        with self.assertRaisesRegex(ValueError, "unpackedSize"):
            offline.build(None, None, self.out, previous, desktop)
        self.desktop()
        (desktop / "desktop.tar.zst").write_bytes(b"replaced")
        with self.assertRaisesRegex(SystemExit, "sha256"):
            offline.build(None, None, self.out, previous, desktop)
        self.desktop()
        old = next((previous / "lunet-offline").glob("*.bin"))
        old.write_bytes(b"bad")
        with self.assertRaisesRegex(SystemExit, "sha256"):
            offline.build(None, None, self.out, previous, desktop)
        self.assertFalse(self.out.exists())

    def test_desktop_rejects_unlinked_modified_or_unpreserved_ancestors(self):
        ancestor, previous = self.base / "ancestor", self.base / "previous"
        offline.build(self.spec, self.payload, ancestor)
        self.reviewed["components"][0]["version"] = "2"
        self.spec.write_text(json.dumps(self.reviewed))
        offline.build(self.spec, self.payload, previous)
        desktop = self.desktop()
        for kits in ([ancestor], [ancestor] * 17):
            with self.assertRaisesRegex(ValueError, "ancestor"):
                offline.build(None, None, self.out, previous, desktop, kits)
        original = (ancestor / offline.SETUP).read_bytes()
        (previous / offline.PREVIOUS).write_bytes(hashlib.sha256(original).hexdigest().encode())
        with self.assertRaisesRegex(ValueError, "preserve"):
            offline.build(None, None, self.out, previous, desktop, [ancestor])
        (ancestor / offline.PUBLIC).write_bytes((previous / offline.PUBLIC).read_bytes())
        with self.assertRaisesRegex(ValueError, "previous signature"):
            offline.build(None, None, self.out, previous, desktop, [ancestor])
        self.assertFalse(self.out.exists())

    def test_desktop_only_appends_once_and_does_not_require_ancestors(self):
        previous = self.base / "previous"
        offline.build(self.spec, self.payload, previous)
        desktop = self.desktop()
        result = offline.build(None, None, self.out, previous, desktop)
        self.assertFalse((self.out / offline.ANCESTORS).exists())
        self.package()
        self.assertEqual(offline.verify(None, None, self.apk, result["publicKey"], previous, desktop), result)
        with self.assertRaisesRegex(ValueError, "already contains"):
            offline.build(None, None, self.base / "again", self.out, desktop)
