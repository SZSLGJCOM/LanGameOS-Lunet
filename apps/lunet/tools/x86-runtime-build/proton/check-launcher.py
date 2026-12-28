"""Exercise the packaged Steam and Valve launchers in a temporary library."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from verify import MANIFEST, TOOL


def write(path, data, mode=0o644):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(data)
    path.chmod(mode)


class Launcher(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="lunet mobile ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.steam = self.root / "steam"
        self.tool = self.steam / "compatibilitytools.d" / TOOL
        script = (package / "lunet-proton").read_text()
        write(self.tool / "lunet-proton", script.replace("steam=/opt/steam\n", 'steam="$TEST_STEAM"\n'), 0o755)
        for name in ("proton", "proton-prefix.py", "filelock.py", "default_pfx.py", "lunet_bootstrap.py", MANIFEST):
            shutil.copyfile(package / name, self.tool / name)
        files = self.tool / "files"
        for module in ("ntdll", "lsteamclient", "winewayland", "winebus", "winegstreamer", "winedmo"):
            write(files / "lib/wine/aarch64-unix" / (module + ".so"), "fixture")
        write(files / "share/default_pfx_arm64/system.reg", "fixture")
        write(files / "bin-arm64/wineserver", "#!/bin/sh\nexit 1\n", 0o755)
        # Run Valve's ARM64 path on the build host. Only Wine is a recorder.
        write(files / "python/bin/python3.12", """#!/bin/sh
exec "$TEST_PYTHON" -E -BsS -c '
import platform, runpy, sys
platform.machine = lambda: "aarch64"
sys.argv = sys.argv[2:]
runpy.run_path(sys.argv[0], run_name="__main__")
' "$@"
""", 0o755)
        write(files / "bin-arm64/wine", """#!/bin/sh
exec "$TEST_PYTHON" -E -BsS -c 'import json, os; print(json.dumps({k:v for k,v in os.environ.items() if k.startswith("FEX_")}))'
""", 0o755)

    def launch(self, app="570", **options):
        data = self.steam / "steamapps/compatdata" / app
        data.mkdir(parents=True, exist_ok=True)
        env = dict(PATH=os.defpath, HOME=str(self.root), TEST_PYTHON=sys.executable,
                   TEST_STEAM=str(self.steam), WAYLAND_DISPLAY="wayland-probe",
                   STEAM_COMPAT_CLIENT_INSTALL_PATH=str(self.steam), STEAM_COMPAT_APP_ID=app,
                   STEAM_COMPAT_DATA_PATH=str(data), LUNET_FEX_CACHE_DIR=str(self.root / "cache"))
        env.update(options)
        proc = subprocess.run(["/bin/sh", str(self.tool / "lunet-proton"), "runinprefix", "sample.exe"],
                              env=env, cwd=self.tool, text=True, capture_output=True, timeout=10)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        return json.loads(proc.stdout)

    def test_default_does_not_start_the_writer(self):
        env = self.launch(STEAM_FEX_TSOENABLED="1")
        self.assertEqual(env["FEX_DISKCACHE"], "0")
        self.assertEqual(env["FEX_DISKCACHEANONCACHING"], "0")
        self.assertEqual(env["FEX_APP_CONFIG_LOCATION"], f"{self.tool}/files/share/fex-emu/")
        self.assertEqual(json.loads(Path(env["FEX_APP_CONFIG"]).read_text())["Config"]["TSOEnabled"], "1")
        self.assertFalse((self.root / "cache").exists())

    def test_managed_cache_separates_games_builds_and_translation_settings(self):
        def path(**options):
            env = self.launch(FEX_DISKCACHE="1", **options)
            self.assertEqual(env["FEX_DISKCACHE"], "1")
            self.assertTrue(env["FEX_APP_CACHE_LOCATION"].endswith("/"))
            return Path(env["FEX_APP_CACHE_LOCATION"])

        original = path()
        self.assertTrue(original.is_relative_to(self.root / "cache"))
        self.assertEqual(path(WAYLAND_DISPLAY="other", FEX_DISKCACHEANONCACHING="0"), original)
        for disk, memory in (("0", "0"), ("10485760", "524288")):
            self.assertEqual(path(FEX_DISKCACHEMAXFILESIZE=disk, FEX_DISKCACHEMEMORYSIZE=memory), original)
        self.assertNotEqual(path(app="730"), original)
        self.assertNotEqual(path(FEX_MAXINST="100"), original)
        self.assertNotEqual(path(STEAM_COMPAT_FEX_CONFIG="Multiblock:1"), original)
        self.assertNotEqual(path(FEX_DISKCACHEANONCACHING="1"), original)
        (self.tool / MANIFEST).write_text("different build")
        self.assertNotEqual(path(), original)

    def test_custom_cache_and_game_config_are_not_replaced(self):
        config = self.root / "custom.json"
        write(config, '{"Config":{"DiskCache":"1","DiskCacheAnonCaching":"1"}}')
        env = self.launch(FEX_APP_CONFIG=str(config))
        self.assertEqual(env["FEX_APP_CONFIG"], str(config))
        self.assertNotIn("FEX_DISKCACHE", env)
        self.assertNotIn("FEX_DISKCACHEANONCACHING", env)
        choices = dict(FEX_DISKCACHE="1", FEX_DISKCACHEPATH="/cache/manual/",
                       FEX_DISKCACHEANONCACHING="1")
        env = self.launch(**choices)
        self.assertEqual({key: env[key] for key in choices}, choices)
        self.assertNotIn("FEX_APP_CACHE_LOCATION", env)
        self.assertEqual(env["FEX_DISKCACHEPRUNESTALEENTRIES"], "0")
        env = self.launch(**choices, FEX_DISKCACHEPRUNESTALEENTRIES="1")
        self.assertEqual(env["FEX_DISKCACHEPRUNESTALEENTRIES"], "1")


if __name__ == "__main__":
    package = Path(sys.argv.pop(1)).resolve(strict=True)
    unittest.main()
