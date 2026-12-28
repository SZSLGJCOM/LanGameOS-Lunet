#!/usr/bin/env python3
"""Offline tests for build_catalog.py (throwaway keys and payloads). Run: python3 test_build_catalog.py"""
import hashlib, importlib.util, json, os, pathlib, subprocess, sys, tempfile, unittest
sys.path.insert(0, str(pathlib.Path(__file__).parent))
import build_catalog as bc

SCRIPT = pathlib.Path(__file__).with_name("build_catalog.py")


class Entry(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = self.tmp.name
        with open(os.path.join(self.dir, "p.tar.zst"), "wb") as f:
            f.write(b"payload")

    def tearDown(self):
        self.tmp.cleanup()

    def make(self, **extra):
        spec = {"id": "c", "slot": "rootfs", "version": "1", "file": "p.tar.zst", **extra}
        return bc.entry(spec, self.dir, "dev")

    def test_defaults_unchanged(self):
        e = self.make()
        self.assertEqual(list(e), ["id", "slot", "version", "schema", "abi", "sha256", "size", "file",
                                   "source", "gpuTiers"])
        self.assertEqual(e["abi"], "arm64-v8a")
        self.assertEqual(e["size"], 7)

    def test_wine_x86_64_linux_with_priority(self):
        e = self.make(slot="wine", abi="x86_64-linux", priority=200, entry="bin/wine")
        self.assertEqual((e["abi"], e["priority"], e["entry"]), ("x86_64-linux", 200, "bin/wine"))
        self.assertEqual(list(e)[-2:], ["priority", "entry"])
        self.assertEqual(self.make(priority=0)["priority"], 0)

    def test_steam_compatibility_tool_has_a_distinct_launcher_and_abi(self):
        spec = {"slot": "steamProton", "abi": "aarch64-linux", "entry": "lunet-proton"}
        self.assertEqual(self.make(**spec)["slot"], "steamProton")
        for bad in [{"entry": None}, {"entry": "bin/wine"}, {"abi": "arm64-v8a"}, {"abi": "x86_64-linux"}]:
            with self.subTest(bad=bad), self.assertRaises(SystemExit):
                self.make(**{**spec, **bad})

    def test_foreign_abi_only_on_its_slot(self):
        for slot, abi in [("fexRootfsDir", "x86_64-rootfs"), ("vkd3dProton", "win-dll-x64-x86"),
                          ("vkd3d", "win-dll-arm64ec"), ("vkd3d", "win-dll-arm64x"),
                          ("rootfsSteam", "aarch64-rootfs"), ("dxvk", "x86_64"),
                          ("dxvk", "win-dll-arm64ec"), ("dxvk", "win-dll-arm64x"),
                          ("wine", "arm64ec-linux"), ("wine", "aarch64-linux"), ("wine", "arm64x-linux"),
                          ("fexDll", "win-dll-arm64ec"), ("fex-dll", "win-dll-fex"), ("fexArm64ec", "win-dll-arm64ec")]:
            self.assertEqual(self.make(slot=slot, abi=abi)["abi"], abi)
        for slot, abi in [("rootfs", "x86_64-linux"), ("wine", "x86_64-rootfs"), ("dxvk", "win-dll-x64-x86"),
                          ("fexDll", "win-dll-x64-x32"), ("rootfs", "bogus"), ("rootfs", "ARM64-V8A")]:
            with self.assertRaises(SystemExit, msg=(slot, abi)):
                self.make(slot=slot, abi=abi)

    def test_rejects_bad_priority_and_slot(self):
        for p in [-1, 2**32, True, "200", 1.0]:
            with self.assertRaises(SystemExit, msg=p):
                self.make(priority=p)
        self.assertEqual(self.make(priority=2**32 - 1)["priority"], 2**32 - 1)
        with self.assertRaises(SystemExit):
            self.make(slot="totallyUnknownSlot")

    def test_rejects_mixed_device_abis(self):
        comp = {"slot": "rootfs", "version": "1", "file": "p.tar.zst"}
        spec = {"components": [{"id": "a", **comp}, {"id": "b", **comp, "abi": "x86_64"}]}
        with self.assertRaises(SystemExit):
            bc.catalog_text(spec, self.dir)
        spec["components"][1]["abi"] = "aarch64-rootfs"
        self.assertEqual(bc.catalog_text(spec, self.dir)[1], 2)

    def test_desktop_rootfs_with_unpacked_size(self):
        e = self.make(slot="rootfsDesktop", abi="aarch64-rootfs", unpackedSize=1269566006)
        self.assertEqual((e["slot"], e["abi"], e["unpackedSize"]), ("rootfsDesktop", "aarch64-rootfs", 1269566006))
        self.assertEqual(list(e)[-1], "unpackedSize")
        self.assertNotIn("unpackedSize", self.make(slot="rootfsDesktop", abi="aarch64-rootfs"))
        for n in [0, -1, 2**36 + 1, True, "1", 1.0]:
            with self.assertRaises(SystemExit, msg=n):
                self.make(slot="rootfsDesktop", abi="aarch64-rootfs", unpackedSize=n)
        with self.assertRaises(SystemExit):
            self.make(slot="rootfsDesktop", abi="x86_64-rootfs")

    def test_spec_pins_must_match_the_payload(self):
        good = hashlib.sha256(b"payload").hexdigest()
        self.assertEqual(self.make(sha256=good, size=7)["sha256"], good)
        for bad in [{"sha256": "0" * 64}, {"size": 8}, {"sha256": good.upper()}, {"sha256": good[:-1]},
                    {"sha256": 1}, {"size": 0}, {"size": True}, {"size": "7"}]:
            with self.assertRaises(SystemExit, msg=bad):
                self.make(**bad)
        self.assertNotIn("pin", self.make(sha256=good))

    def test_part_size_ties_to_the_complete_payload(self):
        self.assertEqual(self.make(partSize=3)["partSize"], 3)
        for bad in (0, -1, True, "2", 2.0, 7, 8, 2 << 30):
            with self.subTest(part=bad), self.assertRaises(SystemExit):
                self.make(partSize=bad)
        pathlib.Path(self.dir, "p.tar.zst").write_bytes(b"x" * 10_000)
        with self.assertRaises(SystemExit):
            self.make(partSize=1)


class SetupBundle(unittest.TestCase):
    def test_exact_signed_text_and_sources_survive_roundtrip(self):
        catalog = '{"schema":1, "components":[]}\r\n'
        sources = '{"sources":{"main":"https://example.com/组件"}}'
        setup = json.loads(bc.setup_text(catalog, sources, "a" * 128))
        self.assertEqual(setup, {"schema": 1, "catalog": catalog, "sources": sources, "signature": "a" * 128})
        self.assertNotIn("trustedKeys", setup)

    def test_import_limit_applies_to_encoded_bundle(self):
        with self.assertRaises(SystemExit):
            bc.setup_text("a" * bc.SETUP_MAX_BYTES, "{}", "a" * 128)


@unittest.skipUnless(importlib.util.find_spec("cryptography"), "needs the 'cryptography' package")
class Cli(unittest.TestCase):
    def test_signs_with_throwaway_key(self):
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
        with tempfile.TemporaryDirectory() as d:
            key = os.path.join(d, "throwaway.raw")
            with open(key, "wb") as f:
                f.write(os.urandom(32))
            with open(os.path.join(d, "w.tar.zst"), "wb") as f:
                f.write(b"wine")
            spec = {"source": "dev", "base_url": "http://127.0.0.1:8766", "components": [
                {"id": "w", "slot": "wine", "version": "1", "file": "w.tar.zst", "entry": "bin/wine",
                 "abi": "x86_64-linux", "priority": 200}]}
            with open(os.path.join(d, "spec.json"), "w") as f:
                json.dump(spec, f)
            out = os.path.join(d, "out")
            r = subprocess.run([sys.executable, str(SCRIPT), "--key", key, "--spec", os.path.join(d, "spec.json"),
                                "--payload-dir", d, "--out", out], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stderr)
            text = pathlib.Path(out, "catalog.json").read_bytes()
            comp = json.loads(text)["components"][0]
            self.assertEqual((comp["abi"], comp["priority"]), ("x86_64-linux", 200))
            sig = bytes.fromhex(pathlib.Path(out, "catalog.sig").read_text())
            setup = json.loads(pathlib.Path(out, "setup.json").read_text(encoding="utf-8"))
            self.assertEqual(set(setup), {"schema", "catalog", "sources", "signature"})
            self.assertEqual(setup["catalog"].encode("utf-8"), text)
            self.assertEqual(setup["sources"], pathlib.Path(out, "sources.json").read_text(encoding="utf-8"))
            self.assertEqual(bytes.fromhex(setup["signature"]), sig)
            with open(key, "rb") as f:
                Ed25519PrivateKey.from_private_bytes(f.read()).public_key().verify(sig, bc.DOMAIN + text)


if __name__ == "__main__":
    unittest.main()
