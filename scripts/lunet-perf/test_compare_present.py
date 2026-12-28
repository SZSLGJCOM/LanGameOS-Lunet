import json
import shlex
import tempfile
import unittest
from concurrent.futures import Future
from pathlib import Path
from unittest.mock import patch

import compare_present as display
from game_matrix import summarize


CASE = {"batch": "a" * 32, "game_id": "fixture", "game_build": "1", "scene": "checkpoint",
        "api": "D3D11", "width": 1280, "height": 720, "quality": "low", "frame_generation": "off"}
PACKAGES = {
    "lunet": ("com.langame.lunet", "0.0.1", 11),
    "droiddeck": ("com.droiddeck.launcher", "0.9.0", 23),
    "gamehub": ("com.xiaoji.egggame", "6.3.2", 143),
}


class Device:
    """Small, synthetic ADB responses. Never contact a device or create acceptance records."""

    def __init__(self, client="lunet"):
        package, version, code = PACKAGES[client]
        activity = ".LinuxSessionActivity" if client == "lunet" else ".GameActivity"
        self.focus = f"mCurrentFocus=Window{{abc u0 {package}/{activity}}}"
        self.layer = f"50b9cd0 SurfaceView[{package}/{package}{activity}](BLAST)#71"
        self.listing = f"StatusBar#1\nRequestedLayerState{{{self.layer} parentId=70}}"
        self.install = f"Package [{package}] (abc):\n versionCode={code} minSdk=29\n versionName={version}"
        if client == "lunet":
            self.install += "\n pkgFlags=[ DEBUGGABLE HAS_CODE ]"
        self.elapsed = 0
        self.lost_focus = False

    def read(self, command):
        if command.startswith("dumpsys package "):
            return self.install
        if command.startswith("dumpsys window"):
            if self.lost_focus and self.elapsed >= 2:
                return "mCurrentFocus=Window{abc u0 com.other/.Menu}"
            return self.focus
        if command.startswith("dumpsys SurfaceFlinger --latency"):
            ts = 10**9 + int(self.elapsed * 10**9)
            return f"16666666\n1 {ts - 250000000} 2\n1 {ts} 2"
        return {
            "dumpsys SurfaceFlinger --list": self.listing,
            "getprop ro.product.model": "test", "getprop ro.soc.model": "testchip",
            "getprop ro.build.id": "build", "getprop ro.build.version.sdk": "37", "uname -r": "6",
            "dumpsys SurfaceFlinger | grep '^GLES:'": "GLES: Qualcomm, Adreno (TM) 840, GLES 3.2",
        }.get(command)

    def sleep(self, seconds):
        self.elapsed += seconds

    def capture(self):
        with (patch.object(display.time, "monotonic", lambda: self.elapsed),
              patch.object(display.time, "sleep", self.sleep),
              patch.object(display.ThreadPoolExecutor, "submit", side_effect=immediate)):
            return display.capture(self.read, "lunet", self.layer, CASE, "cold", "private-serial", 1805)


def immediate(task):
    result = Future()
    result.set_result(task())
    return result


def fixture(client="lunet", index=0, cache="cold"):
    device = Device(client)
    info = display.inspect(device.read, client)
    info.pop("surfaces")
    stamps = [1 + (index * 1900 + i) * 10**9 for i in range(1801)]
    return {"format": "display-comparison-v1", "scene_kind": "comparison-display-only", "client": client,
            "start": info, "end": dict(info), "case": dict(CASE), "cache": cache, "layer": device.layer,
            "target": "0" * 64, "checks_s": list(range(0, 1801, 2)), "requested_s": 1800,
            "actual_present_ns": stamps, "observed_presents": len(stamps), "elapsed_s": 1800,
            "layer_present_at_end": True, "valid": True, "lost_ring_windows": 0}


class DisplayComparisonTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def save(self, name, sample):
        path = self.root / name
        path.write_text(json.dumps(sample), encoding="utf-8")
        return path

    def test_capture_verifies_foreground_during_polling_and_omits_serial(self):
        sample = Device().capture()
        self.assertNotIn("private-serial", json.dumps(sample))
        self.assertEqual(display.validate(sample)["p95_interval_ms"], 250)
        device = Device()
        device.lost_focus = True
        with self.assertRaisesRegex(ValueError, "foreground"):
            device.capture()

    def test_exact_pinned_package_and_component_required(self):
        for client in PACKAGES:
            device = Device(client)
            self.assertIn(device.layer, display.inspect(device.read, client)["surfaces"])
            device.install = device.install.replace("versionCode=", "versionCode=9")
            with self.assertRaisesRegex(ValueError, "installed"):
                display.inspect(device.read, client)
            device = Device(client)
            device.install = device.install.replace("versionName=", "versionName=other")
            with self.assertRaisesRegex(ValueError, "installed"):
                display.inspect(device.read, client)
            device = Device(client)
            device.focus = device.focus.replace("/.", ".other/.")
            with self.assertRaisesRegex(ValueError, "foreground"):
                display.inspect(device.read, client)
        device = Device()
        device.install = device.install.replace("DEBUGGABLE", "HAS_CODE")
        with self.assertRaisesRegex(ValueError, "debuggable"):
            display.inspect(device.read, "lunet")
        device = Device()
        device.focus = device.focus.replace("LinuxSession", "Stream")
        with self.assertRaisesRegex(ValueError, "local"):
            display.inspect(device.read, "lunet")

    def test_base_and_split_digests_keep_no_paths_and_detect_same_version_rebuild(self):
        root = "/data/app/~~token/com.langame.lunet-9==/"
        files = {"base.apk": "a" * 64, "split_arm64.apk": "b" * 64}
        def read(command):
            if command == "pm path com.langame.lunet":
                return "\n".join("package:" + root + f for f in files)
            _, path = shlex.split(command)
            return files[path.split("/")[-1]] + "  " + path
        self.assertEqual(display.apk_digests(read, "lunet"), files)
        self.assertIsNone(display.apk_digests(lambda _: "package:/sdcard/other/base.apk", "lunet"))
        sample = fixture()
        sample["start"]["apk_sha256"] = files
        sample["end"]["apk_sha256"] = dict(files)
        display.validate(sample)
        sample["end"]["apk_sha256"]["base.apk"] = "c" * 64
        with self.assertRaisesRegex(ValueError, "inconsistent"):
            display.validate(sample)

    def test_tail_rate_and_sustained_change_come_from_real_intervals(self):
        sample = fixture()
        # 2 Hz for 20 minutes, then 1 Hz for ten minutes.
        stamps = [1 + i * 500_000_000 for i in range(2401)]
        stamps.extend(1 + i * 10**9 for i in range(1201, 1801))
        sample.update(actual_present_ns=stamps, observed_presents=len(stamps))
        result = display.validate(sample)
        self.assertEqual(result["display_low_1pct_per_s"], 1)
        self.assertEqual(result["first_10min_per_s"], 2)
        self.assertEqual(result["last_10min_per_s"], 1)
        self.assertEqual(result["display_change_pct"], -50)

    def test_display_targets_use_independent_best_competitors_and_exclude_generated_frames(self):
        profiles = {"lunet": (57, 22), "droiddeck": (60, 24), "gamehub": (55, 20)}
        groups = [{"client": client, "cache": cache, "count": 3,
                   "medians": {"displayed_buffers_per_s": fps, "p99_interval_ms": p99}}
                  for cache in display.CACHES for client, (fps, p99) in profiles.items()]
        builds = {name: {"apk_sha256": {"base.apk": "a" * 64}} for name in PACKAGES}
        conditions = {"case": dict(CASE)}
        def check():
            return display.display_targets(groups, conditions, builds)
        result = check()["by_cache"]["warm"]
        self.assertTrue(result["rate_at_least_95pct"] and result["p99_at_most_110pct"])
        groups[0]["medians"].update(displayed_buffers_per_s=56, p99_interval_ms=23)
        result = check()["by_cache"]["cold"]
        self.assertFalse(result["rate_at_least_95pct"] or result["p99_at_most_110pct"])
        conditions["case"]["frame_generation"] = "on"
        self.assertFalse(check()["assessed"])
        conditions["case"]["frame_generation"] = "off"
        builds["gamehub"] = {}
        self.assertFalse(check()["assessed"])

    def test_only_a_provable_child_of_the_current_surface_is_eligible(self):
        device = Device()
        device.listing += "\nRequestedLayerState{lunet-guest-scanout#72 parentId=71}\nlunet-guest-scanout#73"
        device.listing += "\nSurfaceView[com.langame.lunet/.StreamActivity]#74"
        self.assertEqual(display.inspect(device.read, "lunet")["surfaces"],
                         {device.layer: None, "lunet-guest-scanout#72": device.layer})
        device = Device("gamehub")
        device.listing = Device().listing
        self.assertEqual(display.inspect(device.read, "gamehub")["surfaces"], {})

    def test_foreign_or_incomplete_samples_do_not_reach_either_matrix(self):
        with self.assertRaisesRegex(ValueError, "Lunet"):
            summarize(fixture("droiddeck"))
        sample = fixture()
        for corrupt in (
                {"format": None}, {"scene_kind": "menu-demo"}, {"client": "droiddeck"},
                {"layer": Device("gamehub").layer}, {"layer": "lunet-guest-scanout#1"},
                {"end": dict(sample["end"], version="other")}, {"lost_ring_windows": 1},
                {"checks_s": [0, 1800]}, {"valid": False}, {"requested_s": 1799},
                {"actual_present_ns": sample["actual_present_ns"][:-1], "observed_presents": 1800},
                {"actual_present_ns": [1, 1800 * 10**9 + 1], "observed_presents": 2}):
            with self.subTest(fields=corrupt.keys()), self.assertRaises(ValueError):
                display.validate(dict(sample, **corrupt))

    def test_reuse_different_devices_or_gameplay_conditions_are_rejected(self):
        first = self.save("first.json", fixture())
        for field, other in (("width", 720), ("height", 1080), ("game_id", "different"),
                             ("game_build", "2"), ("scene", "menu"), ("quality", "high"),
                             ("api", "D3D12"), ("frame_generation", "on")):
            sample = fixture("gamehub", 1)
            sample["case"][field] = other
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "different device"):
                display.compare([first, self.save("second.json", sample)], "reviewer")
        with self.assertRaisesRegex(ValueError, "different device"):
            display.compare([first, self.save("second.json", dict(fixture("gamehub", 1), target="b"*64))], "reviewer")
        with self.assertRaisesRegex(ValueError, "overlapping"):
            display.compare([first, self.save("copy.json", fixture("gamehub"))], "reviewer")

    def test_each_client_needs_three_independent_cold_and_warm_captures(self):
        paths = []
        for client in PACKAGES:
            for cache in ("cold", "warm"):
                for _ in range(3):
                    sample = fixture(client, len(paths), cache)
                    sample["displayed_buffers_per_s"] = 999
                    paths.append(self.save(f"{len(paths)}.json", sample))
        self.assertFalse(display.compare(paths[:-1], "reviewer")["three_cold_and_warm"])
        result = display.compare(paths, "reviewer")
        self.assertTrue(result["three_cold_and_warm"])
        self.assertFalse(result["display_targets"]["assessed"])
        self.assertEqual(len(result["groups"]), 6)
        self.assertTrue(all(group["medians"]["displayed_buffers_per_s"] == 1 for group in result["groups"]))


if __name__ == "__main__":
    unittest.main()
