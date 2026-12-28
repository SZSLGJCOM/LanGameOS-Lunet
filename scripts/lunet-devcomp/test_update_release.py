"""Exercise both release formats with synthetic archives, ephemeral keys and no network."""
import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
import zipfile

import update_release as update


HOSTS = ["updates.example.org", "mirror.example.org", "cdn.example.org"]


def urls(name, tag="v1"):
    return [f"https://{host}/lunet/releases/download/{tag}/{name}" for host in HOSTS[:2]]


def spec_for(target, channel="stable"):
    feeds = {key: urls(f"{target}-{key}.json", "latest") for key in ("stable", "beta")}
    android = target.startswith("android-")
    name = "Lunet-1.2.apk" if android else "lunet-host.zip"
    app = {"file": name, "urls": urls(name), "version": "1.2.0"}
    if android:
        app["versionCode"] = 10
    return {"target": target, "revision": 10, "channel": channel, "trustedHosts": HOSTS,
            "notes": "第一行\n第二行", "feeds": feeds, "app": app}


@unittest.skipUnless(importlib.util.find_spec("cryptography"), "requires cryptography")
class UpdateRoundTrip(unittest.TestCase):
    def setUp(self):
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)
        self.out = self.base / "out"
        self.payload = self.base / "payload"
        self.payload.mkdir()
        self.key = self.base / "throwaway.raw"
        private = Ed25519PrivateKey.generate()
        self.key.write_bytes(private.private_bytes_raw())
        self.public = private.public_key().public_bytes_raw().hex()
        self.data = spec_for("windows-x64")
        self.update_path = self.base / "update.json"

    def load(self):
        self.update_path.write_text(json.dumps(self.data))
        return update.load_spec(self.update_path)

    def cli(self, command, out, *more):
        self.update_path.write_text(json.dumps(self.data))
        args = [sys.executable, "-B", update.__file__, command, "--out", out, "--spec", self.update_path]
        args += (["--key", self.key, "--payload-dir", self.payload] if command == "build"
                 else ["--public-key", self.public])
        return json.loads(subprocess.check_output([*args, *more]))

    def host(self, *, machine=b"\x64\x86", optional=b"\x0b\x02", extra=None):
        data = (b"MZ" + bytes(58) + (128).to_bytes(4, "little") + bytes(64)
                + b"PE\0\0" + machine + bytes(18) + optional + bytes(64))
        path = self.payload / "lunet-host.zip"
        with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
            for name in sorted(update.HOST_FILES):
                archive.writestr(name, data)
            if extra:
                archive.writestr(extra, b"unreviewed")
        return path

    def apk(self, config, component_key=None):
        path = self.payload / self.data["app"]["file"]
        with zipfile.ZipFile(path, "w") as apk:
            apk.writestr("assets/lunet-update/config.json", config)
            apk.writestr("AndroidManifest.xml", b"fixture")
            if component_key:
                apk.writestr("assets/lunet-setup/trusted_keys.json", json.dumps([component_key]))
        return path

    def test_host_cli_produces_a_signed_envelope_and_two_byte_identical_sources(self):
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
        self.host()
        report = self.cli("build", self.out)
        site = self.out / "site"
        self.assertEqual({p.name for p in site.iterdir()}, {"windows-x64-stable.json", "lunet-host.zip"})
        wire = json.loads((site / report["feedFile"]).read_bytes())
        Ed25519PublicKey.from_public_bytes(bytes.fromhex(self.public)).verify(
            bytes.fromhex(wire["signature"]), b"lunet-update-v1\0" + wire["manifest"].encode())
        package = (site / "lunet-host.zip").read_bytes()
        self.assertEqual(json.loads(wire["manifest"]), {
            "schema": 1, "target": "windows-x64", "channel": "stable", "revision": 10,
            "notes": "第一行\n第二行", "app": {"version": "1.2.0", "urls": urls("lunet-host.zip"),
                                        "size": len(package), "sha256": hashlib.sha256(package).hexdigest()}})
        for item in report["checks"]:
            content = (site / item["url"].rsplit("/", 1)[-1]).read_bytes()
            self.assertEqual(item["size"], len(content))
            self.assertEqual(item["sha256"], hashlib.sha256(content).hexdigest())
            self.assertNotIn(self.key.read_bytes(), content)
        self.key.unlink()
        self.assertEqual(report, self.cli("verify", self.out))
        spec = self.load()
        with mock.patch.object(update.check, "get_and_check") as get:
            online = update.verify(self.out, spec, self.public, online=True, expect_plan=report["planSha256"])
            self.assertEqual(online["verifiedGets"], 4)
            self.assertCountEqual([c.args[0]["url"] for c in get.call_args_list],
                                  self.data["feeds"]["stable"] + urls("lunet-host.zip"))
            get.reset_mock()
            with self.assertRaisesRegex(ValueError, "reviewed plan"):
                update.verify(self.out, spec, self.public, online=True, expect_plan="0" * 64)
            get.assert_not_called()

    def test_sign_without_exporting_a_seed_file(self):
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

        self.host()
        signer = Ed25519PrivateKey.generate()
        self.key.unlink()
        spec = self.load()
        update.build(self.out, spec, signer, self.payload)
        public = signer.public_key().public_bytes_raw().hex()
        update.verify(self.out, spec, public)
        with self.assertRaises(ValueError):
            update.verify(self.out, spec, self.public)
        self.assertFalse(self.key.exists())

    def test_offline_filename_must_match_for_all_configured_channels(self):
        self.data["feeds"]["beta"][1] = urls("other.json")[1]
        with self.assertRaisesRegex(ValueError, "same JSON file name"):
            self.load()

    def test_signed_rollback_and_revision_conflicts_fail_before_exposing_site(self):
        self.host()
        spec = self.load()
        update.build(self.out, spec, self.key, self.payload)
        previous = self.out / "site" / spec["feedFile"]
        for revision, version in ((10, "1.3.0"), (11, "1.1.0")):
            self.data["revision"] = revision
            self.data["app"]["version"] = version
            output = self.base / str(revision)
            with self.assertRaises(ValueError):
                update.build(output, self.load(), self.key, self.payload, previous=previous)
            self.assertFalse((output / "site").exists())
        self.data["app"]["version"] = "1.3.0"
        result = update.build(self.base / "new", self.load(), self.key, self.payload, previous=previous)
        self.assertEqual(result["revision"], 11)
        wire = json.loads(previous.read_bytes())
        wire["manifest"] = wire["manifest"].replace("1.2.0", "9.9.9")
        previous.write_text(json.dumps(wire))
        with self.assertRaisesRegex(ValueError, "signature"):
            update.verify(self.out, spec, self.public)

    def test_android_config_before_build_and_apk_certificate_version_abi_checks(self):
        cert = "ab" * 32
        signing = ["Number of signers: 1", "Signer #1 certificate DN: CN=Lunet",
                   f"Signer #1 certificate SHA-256 digest: {cert}"]
        self.data = spec_for("android-arm64-v8a")
        delivery = self.base / "delivery"
        self.cli("config", delivery)
        config = (delivery / "assets/lunet-update/config.json").read_bytes()
        self.assertEqual(json.loads(config), {"schema": 1, "publicKey": self.public,
                                             "trustedHosts": HOSTS, "feeds": self.data["feeds"]})
        self.apk(config)
        self.cli("build", self.out)
        self.assertEqual(self.cli("verify", self.out)["verifiedGets"], 0)
        spec = self.load()
        badge = ("package: name='com.langame.lunet' versionCode='10' versionName='1.2.0'\n"
                 "application: label='Lunet'\nnative-code: 'arm64-v8a'")
        with mock.patch.object(update.check, "sdk_output", side_effect=[signing, badge.splitlines()]):
            report = update.verify(self.out, spec, self.public, cert=cert)
            self.assertEqual(report["productionApk"]["certSha256"], cert)
        for wrong in (badge.replace("10", "11"), badge.replace("1.2.0", "1.3.0"),
                      badge.replace("arm64-v8a", "x86_64")):
            with mock.patch.object(update.check, "sdk_output", side_effect=[signing, wrong.splitlines()]), \
                    self.assertRaisesRegex(ValueError, "versionName|ABI"):
                update.verify(self.out, spec, self.public, cert=cert)
        self.apk(config.replace(self.public.encode(), b"0" * 64))
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            update.build(self.base / "wrong", spec, self.key, self.payload)

    def test_component_only_and_combined_releases_pin_the_complete_signed_setup(self):
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
        self.data = spec_for("android-x86_64", "beta")
        component_key = Ed25519PrivateKey.generate()
        public = component_key.public_key().public_bytes_raw().hex()
        catalog = update.release.catalog
        (self.payload / "test.tar.zst").write_bytes(b"synthetic")
        item = {"id": "test", "slot": "dxvk", "version": "1", "file": "test.tar.zst", "abi": "x86_64"}
        _, _, text = catalog.catalog_text({"components": [item]}, self.payload)
        sources = json.dumps({"sources": {"dev": "https://updates.example.org"}})
        source = self.payload / "setup.json"
        source.write_bytes(catalog.signed_files(component_key, text, sources)["setup.json"].encode())
        self.data["components"] = {"file": "setup.json", "urls": urls("setup.json")}
        config = update.config_files(self.load(), self.public)["config.json"]
        self.apk(config, self.public)
        with self.assertRaisesRegex(ValueError, "component catalog signature"):
            update.build(self.base / "mismatch", self.load(), self.key, self.payload)
        self.apk(config, public)
        self.data["componentPublicKey"] = public
        for expected in (6, 4):
            dst = self.base / str(expected)
            result = update.build(dst, self.load(), self.key, self.payload)
            self.assertEqual(len(result["checks"]), expected)
            doc = json.loads(json.loads((dst / "site/android-x86_64-beta.json").read_bytes())["manifest"])
            self.assertEqual("app" in doc, expected == 6)
            self.assertEqual(doc["components"]["sha256"], hashlib.sha256(source.read_bytes()).hexdigest())
            self.assertEqual((dst / "site/setup.json").read_bytes(), source.read_bytes())
            self.data.pop("app", None)
        with mock.patch.dict(self.data, componentPublicKey=self.public), self.assertRaisesRegex(
                ValueError, "component catalog signature"):
            update.verify(dst, self.load(), self.public)
        (dst / "site/setup.json").write_bytes(source.read_bytes() + b" ")
        with self.assertRaisesRegex(ValueError, "differs"):
            update.verify(dst, self.load(), self.public)

    def test_invalid_versions_unsafe_hosts_and_ambiguous_sources_are_rejected(self):
        app = self.data["app"]
        for invalid in ({"target": "linux"}, {"revision": True}, {"revision": 1 << 63},
                        {"notes": "游" * 1366}, {"app": {**app, "version": "1.2.0-beta"}},
                        {"app": {**app, "version": "v1.2.0"}}, {"app": {**app, "version": "1.02.0"}},
                        {"app": {**app, "versionCode": 1}}, {"app": {**app, "file": "../lunet-host.zip"}},
                        {"trustedHosts": ["*.example.org"]}, {"app": {**app, "urls": list(reversed(app["urls"]))}},
                        {"app": {**app, "urls": [app["urls"][0], app["urls"][0]]}},
                        {"app": {**app, "urls": [u.replace(".org/", ".org:8443/") for u in app["urls"]]}}):
            with self.subTest(keys=invalid.keys()), mock.patch.dict(self.data, invalid), self.assertRaises(ValueError):
                self.load()

    def test_raw_feeds_preserve_provider_order_without_aliasing_trust(self):
        self.data["trustedHosts"] = ["raw.githubusercontent.com", "github.com", "api.gitcode.com", "gitcode.com"]
        self.data["feeds"] = {"stable": [
            "https://raw.githubusercontent.com/example/repo/main/updates/windows-x64-stable.json",
            "https://api.gitcode.com/api/v5/repos/example/repo/raw/updates/windows-x64-stable.json",
        ]}
        mirrors = [f"https://{h}/example/repo/releases/download/v1.2.0/lunet-host.zip"
                   for h in ["github.com", "gitcode.com"]]
        self.data["app"]["urls"] = mirrors
        self.assertEqual(self.load()["app"]["urls"], mirrors)
        mirrors.reverse()
        with self.assertRaisesRegex(ValueError, "source order"):
            self.load()
        mirrors.reverse()
        self.data["trustedHosts"].remove("gitcode.com")
        with self.assertRaisesRegex(ValueError, "untrusted"):
            self.load()

    def test_invalid_archives_pins_and_key_alias_are_rejected(self):
        for invalid in ({"machine": b"\x4c\x01"}, {"optional": b"\x0b\x01"},
                        {"extra": "other.txt"}, {"extra": "../file"}):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                update.host_archive(self.host(**invalid))
        path = self.host()
        self.data["app"]["sha256"] = "0" * 64
        with self.assertRaisesRegex(ValueError, "pin mismatch"):
            update.build(self.out, self.load(), self.key, self.payload)
        path.unlink()
        path.hardlink_to(self.key)
        with self.assertRaisesRegex(ValueError, "signing key"):
            update.build(self.base / "key-test", self.load(), self.key, self.payload)


if __name__ == "__main__":
    unittest.main()
