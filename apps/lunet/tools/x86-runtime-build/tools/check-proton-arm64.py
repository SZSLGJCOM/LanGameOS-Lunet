#!/usr/bin/env python3
"""Run the real guest launcher against a temporary Steam library on Linux."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

TOOLS = Path(__file__).resolve().parent
APP = "1384160"
BUILD = "1795447101 proton-11.0-3-arm64"


def write(path, data="fixture\n", mode=0o644):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(data, encoding="utf-8")
    path.chmod(mode)


class Launcher(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="lunet steam ")
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        self.real = root / "device"
        self.steam = root / "guest"
        self.steam.symlink_to(self.real, target_is_directory=True)
        self.data = self.real / "steamapps/compatdata" / APP
        self.data.mkdir(parents=True)
        common = self.real / "steamapps/common"
        self.valve = common / "Proton 11.0 (ARM64)"
        self.rt = common / "SteamLinuxRuntime_4-arm64/steamrt4_platform_test/files"
        self.tool = self.real / "compatibilitytools.d/proton-lunet-arm64"
        self.sys = self.data / "pfx/drive_c/windows/system32"
        source = (TOOLS / "proton-arm64.sh").read_text()
        source = source.replace("steam=/opt/steam\n", 'steam="$TEST_ROOT/guest"\n')
        write(self.tool / "lunet-proton", source, 0o755)
        shutil.copyfile(TOOLS / "proton-prefix.py", self.tool / "proton-prefix.py")
        for file in ("files/bin-arm64/wine", "files/bin-arm64/wineserver",
                     "files/lib/wine/aarch64-unix/ntdll.so",
                     "files/lib/wine/aarch64-unix/winebus.so",
                     "files/lib/wine/aarch64-unix/winewayland.so",
                     "wayland/aarch64-windows/winewayland.drv"):
            write(self.tool / file, mode=0o755)
        for file in ("filelock.py", "files/lib/wine/aarch64-unix/lsteamclient.so",
                     "files/lib/wine/aarch64-unix/winebus.so",
                     "files/lib/wine/aarch64-windows/steam.exe",
                     "files/share/default_pfx_arm64/drive_c/windows/system32/steam.exe"):
            write(self.valve / file)
        write(self.valve / "version", BUILD)
        write(self.rt / "lib/aarch64-linux-gnu/libvdpau.so.1.0.0")
        write(self.rt / "bin/python3.13", '#!/bin/sh\nexec "$TEST_PYTHON" -E "$@"\n', 0o755)
        write(self.valve / "proton", """
import json, os, pathlib, shutil, sys
data = pathlib.Path(os.environ['STEAM_COMPAT_DATA_PATH'])
old = data / 'pfx/drive_c/users/steamuser/Local Settings/Application Data/cloud'
if old.exists():
    def audit(event, args):
        if event == 'shutil.copystat' and any('/guest/' in str(p) for p in args):
            raise FileNotFoundError('untranslated xattr')
    sys.addaudithook(audit)
    shutil.copy2(old, data / 'copy', follow_symlinks=False)
print(json.dumps([sys.argv[1:], dict(os.environ)]))
""")
        self.env = dict(PATH=os.defpath, TEST_ROOT=str(root), TEST_PYTHON=sys.executable,
                        STEAM_COMPAT_CLIENT_INSTALL_PATH=str(self.real), STEAM_COMPAT_APP_ID=APP,
                        STEAM_COMPAT_DATA_PATH=str(self.data), WAYLAND_DISPLAY="wayland-lunet",
                        SDL_GAMECONTROLLER_IGNORE_DEVICES="a,0x045e/0x028e,b",
                        WINEPREFIX="/shared", DISPLAY=":1", WINEDLLOVERRIDES="shared",
                        LD_LIBRARY_PATH="/client", LUNET_CLEAN_HOST_EXPORT="1")

    def launch(self, ok=True):
        args = ["waitforexitandrun", "a game.exe", "", "-option"]
        proc = subprocess.run(["/bin/sh", str(self.tool / "lunet-proton"), *args],
                              env=self.env, text=True, capture_output=True, timeout=10)
        if not ok:
            self.assertNotEqual(proc.returncode, 0)
            self.assertNotIn("waitforexitandrun", proc.stdout)
            return
        self.assertEqual(proc.returncode, 0, proc.stderr)
        actual, env = json.loads(proc.stdout)
        self.assertEqual(args, actual)
        return env

    def test_first_and_repeated_launch(self):
        save = self.data / "pfx/drive_c/users/steamuser/Local Settings/Application Data/cloud"
        write(save, "existing")
        for _ in range(2):
            env = self.launch()
            for name in ("DISPLAY", "WINEPREFIX", "WINEDLLOVERRIDES"):
                self.assertNotIn(name, env)
            self.assertEqual(env["STEAM_COMPAT_DATA_PATH"], str(self.steam / "steamapps/compatdata" / APP))
            self.assertEqual(env["LUNET_HOST_EXPORT"], "1")
            self.assertEqual(env["SDL_GAMECONTROLLER_IGNORE_DEVICES"], self.env["SDL_GAMECONTROLLER_IGNORE_DEVICES"])
            self.assertFalse((self.tool / "files/lib/wine/aarch64-unix/winebus.so").is_symlink())
            media = Path(env["LD_LIBRARY_PATH"])
            self.assertTrue((media / "libvdpau.so.1").samefile(self.rt / "lib/aarch64-linux-gnu/libvdpau.so.1.0.0"))
            self.assertTrue((self.sys / "winewayland.drv").samefile(self.tool / "wayland/aarch64-windows/winewayland.drv"))
            driver = Path(env["WINEDLLPATH"]) / "aarch64-unix/winewayland.so"
            self.assertTrue(driver.samefile(self.tool / "files/lib/wine/aarch64-unix/winewayland.so"))
            self.assertTrue((self.tool / "files/lib/wine/aarch64-windows/steam.exe").is_file())
            self.assertEqual(save.read_text(), "existing")
            self.assertEqual((self.data / "copy").read_text(), "existing")
            self.assertFalse((self.valve / "files/lib/wine/aarch64-unix/winewayland.so").exists())
        save.parent.rename(save.parent.with_name("backup"))
        self.launch()
        self.assertEqual((save.parent.with_name("backup") / "cloud").read_text(), "existing")

    def test_only_game_wine_waits_for_new_device_probe(self):
        marker = "base directory: /opt/steam/shader_cache_temp_dir_d3d12_64/fozpipelinesv6\n"
        log = self.real / "logs/shader_log.txt"
        ticks = self.real / "ticks"
        write(self.real / "bin/sleep", '''#!/bin/sh
echo tick >> "$TEST_TICKS"
if [ -n "$TEST_NEW" ]; then echo "$TEST_NEW" >> "$TEST_LOG"; fi
''', 0o755)
        self.env.update(PATH=str(self.real / "bin") + ":" + os.defpath,
                        TEST_TICKS=str(ticks), TEST_LOG=str(log),
                        LUNET_STEAM_SHADER_BASE=str(len(marker)))
        for game, fresh, expected in (("0", "", 0), (APP, "", 0), ("3478050", marker, 1),
                                      ("4148240", "", 15)):
            with self.subTest(game=game):
                data = self.data.parent / game
                data.mkdir(exist_ok=True)
                self.env.update(STEAM_COMPAT_APP_ID=game, STEAM_COMPAT_DATA_PATH=str(data), TEST_NEW=fresh)
                write(log, marker)
                write(ticks, "")
                self.assertNotIn("LUNET_STEAM_SHADER_BASE", self.launch())
                self.assertEqual(len(ticks.read_text().splitlines()), expected)

    def test_reject_unrelated_prefix_or_updated_proton(self):
        for key, value in (("STEAM_COMPAT_DATA_PATH", str(self.data.parent.parent / APP)),
                           ("STEAM_COMPAT_APP_ID", "1"), ("STEAM_COMPAT_CLIENT_INSTALL_PATH", "/")):
            with self.subTest(key=key):
                original = self.env[key]
                self.env[key] = value
                self.launch(False)
                self.env[key] = original
        write(self.valve / "version", "new build")
        self.launch(False)
        self.assertFalse((self.data / "pfx").exists())
        self.assertFalse((self.tool / "proton").is_symlink())

    def test_preserve_foreign_driver(self):
        driver = self.sys / "winewayland.drv"
        write(driver, "owned")
        self.launch(False)
        self.assertEqual(driver.read_text(), "owned")
        driver.unlink()
        driver.symlink_to("foreign")
        self.launch(False)
        self.assertEqual(os.readlink(driver), "foreign")


if __name__ == "__main__":
    unittest.main()
