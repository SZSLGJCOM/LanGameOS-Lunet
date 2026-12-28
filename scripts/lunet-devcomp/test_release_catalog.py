"""Local release integration tests, using generated keys and tiny synthetic archives."""
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

import release_catalog as release


class ReleaseRules(unittest.TestCase):
    def test_release_hosts_and_paths(self):
        self.assertEqual(release.https_host("https://CDN.example.org:8443/a-b_1.2/"), "cdn.example.org")
        for bad in ("http://example.org", "https://127.0.0.1", "https://a.local", "https://a.localhost",
                    "https://u@example.org", "https://example.org?x", "https://example.org/#fragment",
                    "https://example.org:0", "https://example.org:99999", "https://xiaoji.com",
                    "https://example.org/../bad", "https://example.org/%2e%2e", "https://example.org\\a",
                    "https://example.org/white space", "https://a..example.org"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                release.https_host(bad)

    def test_driver_metadata_checks_the_domain_and_integer_ranges(self):
        for field in ({"driverKind": "android-bionic"}, {"mesaCommit": "bad"},
                      {"minKbaseUapi": [1, 65536]}, {"gpuIds": [0]}, {"chipIds": [True]},
                      {"dxvkMinVersion": "../invalid"}, {"unknown": True}):
            with self.subTest(field=field), self.assertRaises(SystemExit):
                release.catalog.driver_compat(field, "vulkanDriver", "aarch64-linux-gnu")
        with self.assertRaises(SystemExit):
            release.catalog.driver_compat({}, "wine", "arm64ec-linux")
        with self.assertRaises(SystemExit):
            release.catalog.driver_compat({"driverKind": "guest-glibc"}, "vulkanDriver", "arm64-v8a")

    def test_malformed_spec_cannot_select_outside_files_or_publish_extra_fields(self):
        component = {"file": "p.tar.zst", "id": "driver", "slot": "vulkanDriver", "version": "1",
                     "entry": "icd.json"}
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "spec.json"
            for changes in ({"file": "../x"}, {"file": "setup.json"}, {"file": "C:\\x"},
                            {"entry": "x/../y"}, {"entry": "."}, {"gpuTiers": ["unknown"]},
                            {"unexpected": 1}, {"entry": None}):
                path.write_text(json.dumps({"source": "main", "base_url": "https://a.example.org",
                                            "components": [{**component, **changes}]}))
                with self.subTest(changes=changes), self.assertRaises(ValueError):
                    release.load_spec(path)
            path.write_text('{"source":"a","source":"b"}')
            with self.assertRaisesRegex(ValueError, "duplicate JSON key"):
                release.load_spec(path)


class ReleaseFixture:
    def setUp(self):
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)
        self.out = self.base / "output"
        self.payload = self.base / "payload"
        self.payload.mkdir()
        self.key = self.base / "signing.raw"
        private = Ed25519PrivateKey.generate()
        self.key.write_bytes(private.private_bytes_raw())
        self.public = private.public_key().public_bytes_raw().hex()
        self.spec = self.base / "spec.json"
        self.receipt = {
            "source": "main", "base_url": "https://updates.example.org/lunet/v1",
            "mirrors": ["https://mirror.example.org/packages"],
            "components": [
                {"id": "steam", "version": "1", "slot": "rootfsSteam",
                 "abi": "aarch64-rootfs", "file": "steam.tar.zst"},
                {"id": "panvk", "version": "2", "slot": "vulkanDriver", "entry": "icd.json",
                 "abi": "aarch64-glibc", "file": "panvk.tar.zst", "gpuTiers": ["mali"],
                 "driverCompat": {"driverKind": "guest-glibc", "mesaCommit": "ab123456",
                                  "gpuIds": [17], "minKbaseUapi": [1, 2]}},
            ],
        }
        self.spec.write_text(json.dumps(self.receipt))
        self.archive("steam.tar.zst", ["./usr/lib/os-release", "usr/lib/ld-linux-aarch64.so.1"])
        self.archive("panvk.tar.zst", ["./icd.json"])

    def archive(self, name, members):
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w") as archive:
            for path in members:
                info = tarfile.TarInfo(path)
                info.size = 4
                archive.addfile(info, io.BytesIO(b"test"))
        compressed = subprocess.run(["zstd", "-qc"], input=buf.getvalue(), capture_output=True, check=True)
        (self.payload / name).write_bytes(compressed.stdout)


@unittest.skipUnless(shutil.which("zstd") and importlib.util.find_spec("cryptography"),
                     "requires zstd and cryptography")
class ReleaseRoundTrip(ReleaseFixture, unittest.TestCase):
    def cli(self, command, *, ok=True, bundled=False, public=None):
        args = [sys.executable, "-B", str(Path(release.__file__)), command,
                "--out", str(self.out), "--spec", str(self.spec)]
        if bundled:
            args.append("--bundled")
        if command == "build":
            args += ["--key", str(self.key), "--payload-dir", str(self.payload)]
        else:
            args += ["--public-key", public or self.public]
        result = subprocess.run(args, capture_output=True)
        if self.key.is_file():
            for sensitive in (self.key.read_bytes(), self.key.read_bytes().hex().encode()):
                self.assertNotIn(sensitive, result.stdout + result.stderr)
        if ok:
            self.assertEqual(result.returncode, 0, result.stderr)
            return json.loads(result.stdout)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(result.stdout)
        self.assertNotIn(b"Traceback", result.stderr)

    def test_cli_signed_site_and_assets_reverify_without_private_material(self):
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
        report = self.cli("build")
        site = self.out / "site"
        assets = self.out / "assets" / "lunet-setup"
        self.assertEqual(set(p.name for p in self.out.iterdir()), {"site", "assets"})
        self.assertEqual(set(p.name for p in site.iterdir()),
                         {"catalog.json", "sources.json", "catalog.sig", "setup.json",
                          "steam.tar.zst", "panvk.tar.zst"})
        self.assertEqual(set(p.name for p in assets.iterdir()), {"trusted_keys.json", "remote-catalog.json"})
        self.assertEqual(json.loads((assets / "trusted_keys.json").read_bytes()), [self.public])
        self.assertEqual(json.loads((assets / "remote-catalog.json").read_bytes()),
                         {"requireSignature": True, "url": "https://updates.example.org/lunet/v1/setup.json",
                          "trustedHosts": ["mirror.example.org", "updates.example.org"]})
        setup = json.loads((site / "setup.json").read_bytes())
        text = (site / "catalog.json").read_bytes()
        self.assertEqual(setup["catalog"].encode(), text)
        self.assertEqual(json.loads(setup["sources"]), {"sources": {"main": self.receipt["base_url"]},
                                                        "mirrors": {"main": self.receipt["mirrors"]}})
        Ed25519PublicKey.from_public_bytes(bytes.fromhex(self.public)).verify(
            bytes.fromhex(setup["signature"]), b"lunet-catalog-v1\0" + text)
        self.assertEqual(report["catalogSha256"], hashlib.sha256(text).hexdigest())
        self.assertEqual(report["files"][1]["url"], self.receipt["base_url"] + "/panvk.tar.zst")
        self.assertEqual(json.loads(text)["components"][1]["driverCompat"],
                         self.receipt["components"][1]["driverCompat"])
        for path in self.out.rglob("*"):
            if path.is_file():
                self.assertNotIn(self.key.read_bytes(), path.read_bytes())
                self.assertNotIn(self.key.read_bytes().hex().encode(), path.read_bytes())
        self.key.unlink()
        self.assertEqual(self.cli("verify"), report)

    def test_bundled_setup_is_byte_exact_and_existing_outputs_are_never_replaced(self):
        report = self.cli("build", bundled=True)
        setup = self.out / "assets" / "lunet-setup" / "default-setup.json"
        self.assertEqual(setup.read_bytes(), (self.out / "site" / "setup.json").read_bytes())
        self.cli("build", ok=False)
        self.assertEqual(self.cli("verify", bundled=True), report)
        self.cli("verify", ok=False)

    def test_split_archive_roundtrip_and_changed_boundaries(self):
        self.receipt["components"][0]["partSize"] = 3  # also split the magic bytes
        self.receipt["trustedHosts"] = ["updates.example.org", "mirror.example.org", "cdn.example.org"]
        self.spec.write_text(json.dumps(self.receipt))
        report = self.cli("build")
        site = self.out / "site"
        original = (self.payload / "steam.tar.zst").read_bytes()
        parts = sorted(site.glob("steam.tar.zst.part*"))
        self.assertFalse((site / "steam.tar.zst").exists())
        self.assertEqual([p.name for p in parts], [f"steam.tar.zst.part{i + 1:04d}"
                                                  for i in range((len(original) + 2) // 3)])
        self.assertEqual(b"".join(p.read_bytes() for p in parts), original)
        item = json.loads((site / "catalog.json").read_bytes())["components"][0]
        self.assertEqual((item["size"], item["sha256"], item["partSize"]),
                         (len(original), hashlib.sha256(original).hexdigest(), 3))
        for path, entry in zip(parts, report["files"]):
            self.assertTrue(entry["url"].endswith("/" + path.name))
            self.assertEqual(entry["sha256"], hashlib.sha256(path.read_bytes()).hexdigest())
        descriptor = json.loads((self.out / "assets/lunet-setup/remote-catalog.json").read_bytes())
        self.assertEqual(descriptor["trustedHosts"], sorted(self.receipt["trustedHosts"]))
        self.assertEqual(report, self.cli("verify"))
        # The concatenation still hashes correctly, but the resume offsets are wrong.
        parts[0].write_bytes(original[:2])
        parts[1].write_bytes(original[2:6])
        self.cli("verify", ok=False)
        parts[0].write_bytes(original[:3])
        parts[1].write_bytes(b"bad")
        self.cli("verify", ok=False)
        parts[1].unlink()
        self.cli("verify", ok=False)

    def test_split_and_host_configuration_reject_ambiguous_names(self):
        item = {**self.receipt["components"][0], "partSize": 10}
        for extra in ({"id": "other", "partSize": 7}, {"id": "other", "file": item["file"] + ".PART0001"}):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                release.validate_components([item, {**item, **extra}])
        for hosts in (["updates.example.org"], ["*.example.org"], ["a.example.org:443"], ["a.example.org/"]):
            self.spec.write_text(json.dumps({**self.receipt, "trustedHosts": hosts}))
            with self.subTest(hosts=hosts), self.assertRaises(ValueError):
                release.load_spec(self.spec)

    def test_steam_tool_entry_must_be_at_component_root(self):
        tool = {"id": "proton-lunet-arm64", "slot": "steamProton", "abi": "aarch64-linux",
                "entry": "lunet-proton", "version": "11.0-3", "file": "proton-lunet-arm64.tar.zst"}
        self.receipt["components"].append(tool)
        self.spec.write_text(json.dumps(self.receipt))
        self.archive(tool["file"], ["proton-lunet-arm64/lunet-proton"])
        self.cli("build", ok=False)
        self.assertFalse((self.out / "site").exists())
        self.out = self.base / "valid"
        self.archive(tool["file"], ["lunet-proton", "toolmanifest.vdf", "compatibilitytool.vdf"])
        receipt = self.cli("build")
        self.assertEqual(receipt["files"][-1]["id"], tool["id"])
        self.assertEqual(self.cli("verify"), receipt)

    def test_changes_to_unsigned_sources_signature_payload_or_asset_fail(self):
        self.cli("build")
        self.cli("verify", ok=False, public="0" * 64)
        for name in ("site/sources.json", "site/catalog.json", "site/catalog.sig", "site/setup.json",
                     "site/panvk.tar.zst", "assets/lunet-setup/trusted_keys.json",
                     "assets/lunet-setup/remote-catalog.json"):
            path = self.out / name
            original = path.read_bytes()
            path.write_bytes(original + b" ")
            with self.subTest(name=name):
                self.cli("verify", ok=False)
            path.write_bytes(original)
        (self.out / "site" / "unreviewed").write_text("unreviewed file")
        self.cli("verify", ok=False)

    def test_refuses_bad_archives_before_exposing_site(self):
        for filename, members in (("panvk.tar.zst", ["no-icd"]), ("panvk.tar.zst", ["icd.json", "../unsafe"]),
                                  ("steam.tar.zst", ["usr/lib/os-release"])):
            self.archive(filename, members)
            self.out = self.base / ("test-" + str(len(list(self.base.iterdir()))))
            with self.subTest(members=members):
                self.cli("build", ok=False)
                self.assertFalse((self.out / "site").exists())
                self.assertFalse((self.out / "assets").exists())

    def test_key_alias_is_not_a_payload(self):
        path = self.payload / "panvk.tar.zst"
        path.unlink()
        path.hardlink_to(self.key)
        self.cli("build", ok=False)
        self.assertFalse(self.out.exists())


if __name__ == "__main__":
    unittest.main()
