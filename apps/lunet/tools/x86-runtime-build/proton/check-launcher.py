"""Exercise the packaged Steam and Valve launchers in a temporary library."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from verify import MANIFEST, TOOL


def write(path, data, mode=0o644):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(data)
    path.chmod(mode)


class SteamCompiler(unittest.TestCase):
    def setUp(self):
        with patch.object(sys, "path", [str(package), *sys.path]):
            import lunet_bootstrap
        self.bootstrap = lunet_bootstrap
        tmp = tempfile.TemporaryDirectory(prefix="lunet compiler ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def test_only_bind_over_the_builtin_once_and_respect_explicit_choices(self):
        windows = self.root / "pfx/drive_c/windows"
        target = windows / "syswow64/d3dcompiler_43.dll"
        write(target, "MZ".ljust(64, "\0") + "Wine builtin DLL")
        base = "/cache=/opt/lunet/cache"
        env = {"LUNET_VFS_BINDS": base}
        bind = self.bootstrap.bind_steam_compilers
        with patch.object(self.bootstrap, "_cache_compiler", return_value=True) as extract:
            bind(self.root, windows, env)
            bind(self.root, windows, env)
            self.assertEqual(env["LUNET_VFS_BINDS"], f"{base};/cache/directx/{target.name}={target}")
            self.assertEqual(extract.call_count, 1)
            env = {"LUNET_VFS_BINDS": base, "WINEDLLOVERRIDES": "d3dcompiler_43=b"}
            bind(self.root, windows, env)
            self.assertEqual(env["LUNET_VFS_BINDS"], base)
            del env["WINEDLLOVERRIDES"]
            write(target, "player's DLL")
            bind(self.root, windows, env)
            self.assertEqual(env["LUNET_VFS_BINDS"], base)
            self.assertEqual(target.read_text(), "player's DLL")

    def test_missing_or_altered_redistributable_is_never_decoded(self):
        cab, dll, cab_hash, dll_hash = self.bootstrap._COMPILERS[-1]
        source, dest = self.root / cab, self.root / dll
        with patch.object(self.bootstrap, "_compiler_bytes") as decode:
            self.assertFalse(self.bootstrap._cache_compiler(source, dest, cab_hash, dll_hash))
            write(source, "incomplete download")
            write(dest, "invalid cache")
            self.assertFalse(self.bootstrap._cache_compiler(source, dest, cab_hash, dll_hash))
            decode.assert_not_called()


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
        for module in ("ntdll", "winewayland", "winebus", "winegstreamer", "winedmo"):
            write(files / "lib/wine/aarch64-unix" / (module + ".so"), "fixture")
        write(files / "share/default_pfx_arm64/system.reg", "fixture")
        write(files / "share/fex-emu/Config.json", '{"Config":{"MaxInst":"500"}}')
        (files / "share/default_pfx_arm64/dosdevices").mkdir()
        write(files / "share/wine/wine.inf", "fixture")
        (files / "share/fonts").mkdir()
        (files / "share/wine/fonts").mkdir()
        for folder in ("system32", "syswow64"):
            for module in ("kernel32", "d3d8", "dxgi"):
                write(files / "share/default_pfx_arm64/drive_c/windows" / folder / (module + ".dll"), "fixture")
        for arch in ("aarch64-windows", "i386-windows"):
            for module in ("dxgi", "d3d8", "d3d9", "d3d10core", "d3d11"):
                write(files / "lib/wine/dxvk" / arch / (module + ".dll"), "fixture")
            for module in ("d3d12", "d3d12core"):
                write(files / "lib/wine/vkd3d-proton" / arch / (module + ".dll"), "fixture")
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
exec "$TEST_PYTHON" -E -BsS -c 'import json, os; print(json.dumps({k:v for k,v in os.environ.items() if k.startswith("FEX_") or k in ("WINEDLLPATH","SteamGameId")}))'
""", 0o755)

    def launch(self, app="570", verb="runinprefix", error=None, target="sample.exe", **options):
        data = self.steam / "steamapps/compatdata" / app
        data.mkdir(parents=True, exist_ok=True)
        env = dict(PATH=os.defpath, HOME=str(self.root), TEST_PYTHON=sys.executable,
                   TEST_STEAM=str(self.steam), WAYLAND_DISPLAY="wayland-probe",
                   STEAM_COMPAT_CLIENT_INSTALL_PATH=str(self.steam), STEAM_COMPAT_APP_ID=app,
                   STEAM_COMPAT_DATA_PATH=str(data), LUNET_FEX_CACHE_DIR=str(self.root / "cache"))
        env.update(options)
        proc = subprocess.run(["/bin/sh", str(self.tool / "lunet-proton"), verb, target],
                              env=env, cwd=self.tool, text=True, capture_output=True, timeout=10)
        if error:
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn(error, proc.stderr)
            return
        self.assertEqual(proc.returncode, 0, proc.stderr)
        return json.loads(proc.stdout)

    def test_only_steam_driver_queries_hold_the_probe_lock(self):
        write(self.tool / "files/python/bin/python3.12", """#!/bin/sh
if flock -n "$TEST_STEAM/steamapps/compatdata/0" true; then
    echo '{"busy":false}'
else
    echo '{"busy":true}'
fi
""", 0o755)
        query = "/opt/steam/bin/d3ddriverquery64.exe"
        self.assertTrue(self.launch(app="0", verb="run", target=query)["busy"])
        self.assertFalse(self.launch(app="0", verb="run")["busy"])
        self.assertFalse(self.launch(verb="run", target=query)["busy"])
        self.assertFalse(self.launch(verb="run", LUNET_STEAM_SHADER_BASE="0")["busy"])

    def test_game_without_steam_does_not_require_the_bridge(self):
        env = self.launch(verb="run", SteamGameId="0")
        self.assertNotIn("SteamGameId", env)
        bridge = self.steam / "steamapps/compatdata/570/lunet-steam"
        self.assertNotIn(str(bridge), env["WINEDLLPATH"].split(":"))
        self.assertFalse(bridge.exists())

    def test_steam_game_uses_only_the_matching_official_bridge(self):
        def game(error=None):
            return self.launch(verb="run", SteamGameId="570", WINEDLLPATH="/untrusted", error=error)

        game("missing Steam ARM64 client")
        write(self.root / ".steam/sdkarm64/steamclient.so", "sdk")
        valve = self.steam / "steamapps/common/Proton 11.0 (ARM64)"
        write(valve / "version", "other")
        game("install the matching Proton")
        write(valve / "version", "1795447101 proton-11.0-3-arm64\n")
        game("repair Proton")

        data = self.steam / "steamapps/compatdata/570"
        bridge = data / "lunet-steam"
        windows = data / "pfx/drive_c/windows"
        links = {
            bridge / "lsteamclient.so": "aarch64-unix/lsteamclient.so",
            windows / "system32/lsteamclient.dll": "aarch64-windows/lsteamclient.dll",
            windows / "syswow64/lsteamclient.dll": "i386-windows/lsteamclient.dll",
        }
        for file in links.values():
            write(valve / "files/lib/wine" / file, "bridge")
        for _ in range(2):
            paths = game()["WINEDLLPATH"].split(":")
            self.assertEqual(paths[-1], str(bridge))
            self.assertNotIn("/untrusted", paths)
            self.assertNotIn(str(valve / "files/lib/wine"), paths)
            for link, source in links.items():
                self.assertTrue(link.is_symlink())
                self.assertTrue(link.samefile(valve / "files/lib/wine" / source))
        conflict = windows / "system32/lsteamclient.dll"
        conflict.unlink()
        write(conflict, "player's copy")
        game("conflicting lsteamclient.dll")
        self.assertEqual(conflict.read_text(), "player's copy")

    def test_default_does_not_start_the_writer(self):
        env = self.launch(STEAM_FEX_TSOENABLED="1")
        self.assertEqual(env["FEX_DISKCACHE"], "0")
        self.assertEqual(env["FEX_DISKCACHEANONCACHING"], "0")
        root = Path(env["FEX_APP_CONFIG_LOCATION"])
        self.assertEqual(root.parent, self.steam / "steamapps/compatdata/570")
        defaults = self.tool / "files/share/fex-emu/Config.json"
        self.assertEqual((root / "Config.json").read_bytes(), defaults.read_bytes())
        self.assertFalse((root / "Config.json").samefile(defaults))
        self.assertEqual(json.loads(Path(env["FEX_APP_CONFIG"]).read_text())["Config"]["TSOEnabled"], "1")
        self.assertFalse((self.root / "cache").exists())

    def test_fex_settings_stay_with_the_game(self):
        first = Path(self.launch()["FEX_APP_CONFIG_LOCATION"])
        custom = '{"Config":{"MaxInst":"700"}}'
        write(first / "Config.json", custom)
        (first / "AppConfig").mkdir()
        self.assertEqual(first, Path(self.launch()["FEX_APP_CONFIG_LOCATION"]))
        self.assertEqual((first / "Config.json").read_text(), custom)
        other = Path(self.launch(app="730")["FEX_APP_CONFIG_LOCATION"])
        self.assertNotEqual(first, other)
        self.assertNotEqual((other / "Config.json").read_text(), custom)
        self.assertFalse((self.tool / "files/share/fex-emu/AppConfig").exists())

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

    def test_cache_follows_the_game_started_inside_steam(self):
        base = Path("/opt/lunet/cache/fex")

        def path(scope, app="570"):
            env = self.launch(app=app, FEX_DISKCACHE="1", LUNET_FEX_CACHE_DIR=str(base / scope))
            return Path(env["FEX_APP_CACHE_LOCATION"])

        direct = path("game-570")
        self.assertEqual(direct.parent, base / "game-570")
        self.assertEqual(path("steam"), direct)
        self.assertEqual(path("game-730"), direct)
        self.assertEqual(path("game-570", app="730").parent, base / "game-730")
        self.assertEqual(path("game-570", app="0").parent, base / "steam")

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
