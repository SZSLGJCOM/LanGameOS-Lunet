import argparse
import json
import os
import shlex
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import capture_game as capture
from game_matrix import CHECKS, IDENTITY, device_template, read_run, summarize

LAYER = "lunet-guest-scanout#5"
ACTIVITY = "topResumedActivity=ActivityRecord{abc u0 com.langame.lunet/.LinuxSessionActivity t456}"
BATTERY = """Current Battery Service state:
  AC powered: false
  USB powered: false
  Wireless powered: false
  status: 3
  voltage: 4150
  temperature: 381
"""
THERMAL = """Thermal Status: 2
  Cached temperatures:
    Temperature{mValue=97.0, mType=0, mName=cpu0, mStatus=3}
  Current temperatures from HAL:
    Temperature{mValue=39.0, mType=2, mName=battery, mStatus=0}
    Temperature{mValue=61.0, mType=0, mName=cpu0, mStatus=1}
    Temperature{mValue=62.5, mType=0, mName=cpu1, mStatus=1}
    Temperature{mValue=59.4, mType=1, mName=gpu, mStatus=1}
"""
STATE = """process=com.langame.lunet:runtime
pid=45
handle=123
firstPresent=true
failed=false
"""


@unittest.skipUnless(os.name == "posix" and shutil.which("bash"), "needs a POSIX bash guest fixture")
class MenuLaunchTests(unittest.TestCase):
    def test_actual_guest_argv_and_config_isolation(self):
        path = Path(__file__).resolve().parents[2] / "crates/lunet-guest-launcher/guest/lunet-x11-echo-session"
        subprocess.run(["bash", "-n", path], check=True)
        script = path.read_text(encoding="utf-8")
        # Exercise the installed launch branch without Xwayland, GPU, FEX or a game.
        branch = script[script.index("lunet_flag_on() {"):script.index('echo "lunet-x11-echo-session: DISPLAY=')]
        branch = branch.replace(". /usr/lib/lunet/lunet-gl-gate", ":")
        branch = branch.replace("/run/lunet", "$SANDBOX").replace("/tmp/lunet-openttd-menu.", "$SANDBOX/menu.")
        harness = r"""
lunet_gl_gate() { :; }
lunet_gl_x86() { :; }
lunet_x86_run() {
    if [[ "$3" == -h ]]; then return 0; fi
    printf '%s\n' "$HOME" "$PWD" "$@" > "$TRACE"
    return 17
}
"""
        for menu, legacy in (("1", "0"), ("1", "1"), ("0", "1"), ("0", "0")):
            with self.subTest(menu=menu, legacy=legacy), tempfile.TemporaryDirectory() as temp:
                root = Path(temp).resolve()
                game = root / "game with space" / "openttd-15.3-linux-generic-amd64" / "openttd"
                game.parent.mkdir(parents=True)
                game.touch(mode=0o700)
                trace = root / "argv"
                env = {"PATH": os.defpath, "SANDBOX": str(root), "TRACE": str(trace),
                       "LUNET_X86_EMULATOR": "/bin/true", "LUNET_OPENTTD_MENU": menu,
                       "LUNET_OFFICIAL_OPENTTD": legacy, "LUNET_OFFICIAL_OPENTTD_DIR": str(game.parents[1])}
                result = subprocess.run(["bash", "-c", harness + branch], env=env, cwd=root,
                                        capture_output=True, text=True, timeout=10)
                if menu == legacy == "0":
                    self.assertFalse(trace.exists())
                    self.assertEqual(result.returncode, 0)
                    continue
                self.assertEqual(result.returncode, 17, result.stderr)
                home, cwd, fex, binary, *args = trace.read_text().splitlines()
                self.assertEqual((fex, binary), ("/bin/true", str(game)))
                self.assertEqual(args[-4:-1], ["-x", "-X", "-c"])
                if menu == "1":
                    self.assertFalse(any(arg.startswith("-g") or arg.endswith(".sav") for arg in args))
                    self.assertEqual((home, args[-1]), (cwd, cwd + "/openttd.cfg"))
                    self.assertEqual(Path(home).parent, root)
                    self.assertFalse(Path(home).exists())
                    self.assertEqual(list(game.parents[1].iterdir()), [game.parent])
                else:
                    self.assertEqual(args.count("-g"), 1)


class SensorTests(unittest.TestCase):
    def test_unplugged_microamps_and_millivolts_only(self):
        row = capture.battery_sample(BATTERY, "-2000000")
        self.assertEqual(row["discharge_w"], 8.3)
        self.assertEqual(row["battery_temp_c"], 38.1)
        for dump, current in ((BATTERY.replace("USB powered: false", "USB powered: true"), "-2000000"),
                              (BATTERY.replace("status: 3", "status: 2"), "-2000000"),
                              ("UPDATES STOPPED\n" + BATTERY, "-2000000"),
                              (BATTERY, "2000000"), (BATTERY, None), (None, None)):
            self.assertNotIn("discharge_w", capture.battery_sample(dump, current))

    def test_current_cpu_and_gpu_only(self):
        self.assertEqual(capture.thermal_sample(THERMAL),
                         {"thermal_status": 2, "cpu_temp_c": 62.5, "gpu_temp_c": 59.4})
        self.assertEqual(capture.thermal_sample(THERMAL.split("Current")[0]), {"thermal_status": 2})
        self.assertEqual(capture.thermal_sample(None), {})

    def test_direct_share_counts_real_posts_in_the_window_including_unknowns(self):
        first = capture.counters("lunet-perf handle=2 copy_total=50 copy_direct=4 copy_gpu_blit=12 "
                                 "copy_cpu=24 copy_unknown=10 copy_synth=5 thermal_limited=0")
        first["offset_s"] = 0
        last = dict(first, offset_s=2, copy_total=60, copy_direct=10, copy_gpu_blit=13,
                    copy_cpu=25, copy_unknown=12, copy_synth=23, thermal_limited=1)
        stats = capture.statistics([first, last])
        self.assertEqual(stats["copy_direct_pct"], 60.0)
        self.assertEqual(stats["copy_synth_delta"], 18)
        self.assertEqual(stats["thermal_limited_samples"], 1)
        self.assertEqual(stats["thermal_budget_samples"], 2)
        self.assertNotIn("copy_direct_pct", capture.statistics([first, first]))
        self.assertNotIn("copy_direct_pct", capture.statistics([first, {}, last]))
        with self.assertRaisesRegex(ValueError, "counter_reset"):
            capture.statistics([first, dict(last, copy_cpu=20)])
        with self.assertRaisesRegex(ValueError, "copy_counter_mismatch"):
            capture.statistics([first, dict(last, copy_total=78)])

    def test_cumulative_counts_and_instantaneous_frame_generation_rates(self):
        row = capture.counters("  lunet-perf handle=54 frames=6 guest_commits=3 replaced=1 fg_active=1 "
                               "fg_real_disp=23.7 fg_synth_disp=20.2 fg_late=3 secret=/private/files")
        self.assertEqual(row["fg_real_disp"], 23.7)
        self.assertNotIn("secret", row)
        row["offset_s"] = 0
        stats = capture.statistics([row, dict(row, offset_s=2.5, frames=16, fg_real_disp=15.3, fg_late=6)])
        self.assertEqual(stats["sample_span_s"], 2.5)
        self.assertEqual(stats["frames_delta"], 10)
        self.assertEqual(stats["fg_late_delta"], 3)
        self.assertNotIn("fg_real_disp_delta", stats)
        self.assertNotIn("fg_synth_disp_delta", stats)
        self.assertNotIn("frames_delta", capture.statistics([row, {}, row]))
        with self.assertRaisesRegex(ValueError, "counter_reset"):
            capture.statistics([row, dict(row, guest_commits=0)])

    def test_bad_or_old_service_dumps_are_unknown(self):
        self.assertEqual(capture.counters("Service running frames=88"), {})
        self.assertEqual(capture.counters("lunet-perf frames=88"), {})
        self.assertEqual(capture.counters("lunet-perf handle=7 fg_active=2 frames=-1 fg_synth_disp=NaN"), {"handle": 7})
        self.assertEqual(capture.counters("lunet-perf handle=7 frames=0 frames=10"), {})

    def test_probe_launchers_and_paths(self):
        for name in ("vkcube", "D3D11Probe.exe", "steam.exe", "FEXInterpreter", "demo", "../openttd", "D:game.exe"):
            with self.assertRaises(ValueError):
                capture.check_game(name)


class FakeDevice:
    """Synthetic adb responses only. No real game or device."""
    def __init__(self):
        self.values = {
            "getprop ro.product.model": "fixture",
            "getprop ro.soc.model": "MT6983",
            "getprop ro.build.id": "build",
            "getprop ro.build.version.sdk": "34",
            "uname -r": "5.10",
            "dumpsys SurfaceFlinger | grep '^GLES:'": "GLES: ARM, Mali-G710 MC10, GLES 3.2",
            "pm list packages com.langame.lunet": "package:com.langame.lunet",
            "run-as com.langame.lunet id -u": "10123",
            capture.RUNTIME_STATE: STATE,
            "pidof com.langame.lunet:runtime": "45",
            "dumpsys SurfaceFlinger --list": LAYER + "\nSurfaceView[com.langame.lunet/.StreamActivity]#777",
            "run-as com.langame.lunet cat /proc/77/maps": "1-2 r--p 000000 00:01 8 /private/bin/openttd",
            "run-as com.langame.lunet cat /proc/77/status": "Uid:\t10123\t10123\nVmRSS:\t4096 kB",
            "dumpsys thermalservice": THERMAL,
            "dumpsys battery": BATTERY,
            capture.CURRENT: "-2000000",
        }
        self.polls = 0
        self.restart = False
        self.foreground = True
        self.counters = True
        self.lost = False
        self.handle = 123

    def __call__(self, command):
        if command in self.values:
            return self.values[command]
        if command.startswith("dumpsys activity activities"):
            return ACTIVITY if self.foreground else "mResumedActivity: com.example/.Other"
        if command == "run-as com.langame.lunet cat /proc/77/stat":
            return "77 (openttd) S " + "0 " * 18 + ("33" if self.restart and self.polls else "22")
        if command == capture.SERVICE and self.counters:
            return (f"  lunet-perf handle={self.handle} frames={self.polls * 20} guest_commits={self.polls * 21} "
                    f"replaced={self.polls} fg_active=1 fg_real_disp=19.7 fg_synth_disp=20.9 fg_late={self.polls}")
        if command.startswith("dumpsys SurfaceFlinger --latency"):
            self.polls += 1
            if self.polls == 1:
                return "16666667\n1 10000000 2"
            history = "" if self.lost else "1 10000000 2\n"
            return "16666667\n" + history + "1 20000000 2\n1 35000000 2\n1 65000000 2"
        return None


class CaptureTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.out = Path(directory.name) / "new"
        self.args = argparse.Namespace(inspect=False, output=self.out, layer=LAYER, seconds=0.2,
                                       game_pid=77, game_exe="openttd", scene="menu-demo", stack_modules=None,
                                       wine_open_exe_sha256=None)
        self.device = FakeDevice()

    def run_capture(self):
        with patch("capture_game.time.monotonic", side_effect=[0, 0.01, 0.03, 0.25, 0.27]), \
                patch("capture_game.time.sleep"):
            return capture.run(self.args, self.device)

    @unittest.skipUnless(shutil.which("awk"), "device filter requires awk")
    def test_image_memory_counts_only_lunet_pe_mappings_and_requires_complete_data(self):
        def sample(name, rss, pss, clean, dirty):
            return (f"802000-803000 r-xp 00001000 00:01 123 {name}\n"
                    f"Rss: {rss} kB\nPss: {pss} kB\nShared_Clean: {clean} kB\nShared_Dirty: {dirty} kB\n")

        def measure(text):
            result = subprocess.run(["awk", capture.IMAGE_MEMORY], input=text, text=True,
                                    capture_output=True, check=True)
            self.assertNotIn("private", result.stdout)
            return capture.image_memory(lambda _: result.stdout.strip(), 77)

        other = sample("/private/game.dll", 2048, 1024, 2048, 0)
        other += sample("/memfd:lunet-pe-other (deleted)", 1024, 1024, 0, 0)
        self.assertEqual(measure(other)["wine_image_rss_end_mib"], 0)
        text = other + sample("/memfd:lunet-pe (deleted)", 4096, 2048, 3072, 1024)
        text += sample("/memfd:lunet-pe", 2048, 1536, 1024, 0)
        self.assertEqual(measure(text), {"game_pss_end_mib": 5.5, "wine_image_rss_end_mib": 6,
                                         "wine_image_pss_end_mib": 3.5, "wine_image_shared_end_mib": 5})
        self.assertEqual(measure(text.rsplit("Shared_Dirty:", 1)[0]), {})
        self.assertEqual(measure(""), {})

    def test_missing_image_memory_is_not_zero(self):
        for reply in (None, "", "awk unavailable", "4096 1024 2048 0", "4096 512 256 1024"):
            self.assertEqual(capture.image_memory(lambda _: reply, 77), {})

    def test_open_wine_exe_requires_digest_and_stable_process_and_inode(self):
        digest = "a" * 64
        first = f"123 8:99 {digest}"
        for proof in ("", "123 8:99 " + "b" * 64, first + "\n" + f"123 8:98 {digest}"):
            with self.assertRaisesRegex(ValueError, "missing, ambiguous or different"):
                capture.wine_open_exe(lambda _: proof, 77, "Game.exe", digest)
        for game in ("steam.exe", "a" * 12 + ".exe", "game", "../game.exe"):
            with self.assertRaises(ValueError):
                capture.wine_open_exe(lambda _: first, 77, game, digest)
        self.args.game_exe = "Game.exe"
        self.args.wine_open_exe_sha256 = digest
        self.out.mkdir()
        for i, last in enumerate((f"124 8:99 {digest}", f"123 8:98 {digest}", first)):
            self.args.output = self.out / str(i)
            default = FakeDevice()
            answers = iter((first, last))
            default.values[shlex.join(["run-as", capture.PACKAGE, "awk", capture.IMAGE_MEMORY, "/proc/77/smaps"])] = "5120 1024 512 1024"
            self.device = lambda cmd: next(answers) if cmd.startswith("run-as com.langame.lunet sh -c") else default(cmd)
            result, code = self.run_capture()
            self.assertNotIn("mapped_stack", result)
            self.assertNotIn("8:99", json.dumps(result))
            if first == last:
                self.assertEqual(code, 0)
                self.assertEqual(result["wine_open_exe"]["sha256"], digest)
                self.assertEqual(result["telemetry"]["wine_image_shared_end_mib"], 1)
            else:
                self.assertEqual(code, 1)
                self.assertIn("game_process_changed", result["errors"])
                self.assertNotIn("wine_open_exe", result)
                self.assertNotIn("telemetry", result)

    def test_menu_capture_keeps_raw_presents_without_claiming_gameplay(self):
        summary, code = self.run_capture()
        self.assertEqual(code, 0)
        self.assertEqual(summary["scene_kind"], "menu-demo")
        self.assertEqual(summary["telemetry"]["replaced_delta"], 2)
        self.assertEqual(summary["telemetry"]["mean_discharge_w"], 8.3)
        self.assertEqual(summary["presentation"]["intervals_at_least_24ms"], 1)
        raw = (self.out / "frames.json").read_text()
        self.assertNotIn("/private/", raw)
        self.assertNotIn("handle", raw)
        self.assertNotIn("10123", raw)
        frames = json.loads(raw)
        self.assertEqual(frames["actual_present_ns"], [20000000, 35000000, 65000000])
        self.assertEqual(summarize(frames)["p99_interval_ms"], 30)
        path = self.out / "record.json"
        record = json.loads(path.read_text())
        self.assertEqual(record["identity"]["soc"], "MT6983")
        self.assertEqual(record["identity"]["scene"], "menu-demo")
        self.assertEqual(record["telemetry"]["peak_soc_temp_c"], 62.5)
        self.assertEqual(record["telemetry"]["peak_rss_mib"], 4)
        self.assertIsNone(record["telemetry"]["throttled"])
        self.assertEqual(record["source"], "")
        self.assertTrue(all(record["observations"][key]["outcome"] == "unobserved" for key in CHECKS))
        record.update(source="physical-local-game-ui", cache="cold", observer="test")
        record["identity"].update(dict.fromkeys(IDENTITY, "fixture"), kernel_interface="CSF",
                                  gpu="Mali-G710 MC10", translator="fex")
        path.write_text(json.dumps(record))
        result = read_run(path)
        self.assertEqual(result["outcome"], "excluded")
        self.assertIn("menu demo or unclassified capture", result["reasons"])

    def test_permission_limited_dumps_keep_evidence_separate(self):
        self.device.values["dumpsys thermalservice"] = None
        self.device.values[capture.CURRENT] = None
        self.device.values["dumpsys SurfaceFlinger | grep '^GLES:'"] = ""
        self.device.counters = False
        with self.assertRaises(ValueError):
            device_template(self.device)
        summary, code = self.run_capture()
        self.assertEqual(code, 0)
        self.assertEqual(summary["platform"]["soc"], "MT6983")
        self.assertIsNone(summary["platform"]["gpu"])
        self.assertEqual(summary["evidence"], "display_only_or_partial_counters")
        self.assertNotIn("frames_delta", summary["telemetry"])
        self.assertEqual(summary["telemetry"]["discharge_w_samples"], 0)
        record = json.loads((self.out / "record.json").read_text())
        self.assertIsNone(record["telemetry"]["peak_soc_temp_c"])

    def test_no_app_or_stale_runtime_does_not_create_capture(self):
        self.device.values["pm list packages com.langame.lunet"] = "package:com.langame.lunet.debug"
        summary, code = capture.run(self.args, self.device)
        self.assertIn("app_not_installed", summary["blocked"])
        self.assertEqual(code, 1)
        self.assertFalse(self.out.exists())
        self.device = FakeDevice()
        self.device.values["pidof com.langame.lunet:runtime"] = "1234"
        self.assertIn("runtime_not_ready", capture.inspect(self.device)[0]["blocked"])
        self.device.values["pidof com.langame.lunet:runtime"] = "45"
        self.device.values[capture.RUNTIME_STATE] = STATE.replace("firstPresent=true", "firstPresent=false")
        self.assertIn("no_first_present", capture.inspect(self.device)[0]["blocked"])

    def test_needs_local_foreground_session_handle_and_exact_layer(self):
        self.device.foreground = False
        self.device.handle = 987
        self.device.values["getprop ro.boot.qemu"] = "1"
        self.args.layer = "SurfaceView[com.langame.lunet/.StreamActivity]#777"
        summary, code = capture.run(self.args, self.device)
        self.assertEqual(code, 1)
        self.assertEqual(set(summary["blocked"]), {"emulator", "local_foreground_unconfirmed",
                                                   "service_session_changed", "specified_layer_absent"})
        self.assertFalse(self.out.exists())

    def test_legacy_x11_menu_never_substitutes_for_gameplay_or_first_present(self):
        self.device.values[capture.RUNTIME_STATE] = STATE.replace("firstPresent=true", "firstPresent=false")
        self.assertEqual(self.run_capture()[1], 1)
        self.device.values["pidof Xwayland"] = "78"
        key = "run-as com.langame.lunet cat /proc/78/status"
        self.device.values[key] = "Uid:\t123"
        self.assertEqual(self.run_capture()[1], 1)
        self.device.values[key] = "Uid:\t10123"
        self.args.scene = "gameplay"
        self.assertEqual(self.run_capture()[1], 1)
        self.args.scene = "menu-demo"
        self.args.game_exe = "game.exe"
        self.assertEqual(self.run_capture()[1], 1)
        self.args.game_exe = "openttd"
        summary, code = self.run_capture()
        self.assertEqual(code, 0)
        self.assertEqual(summary["evidence"], "menu_display_only")
        self.assertFalse(summary["first_present"])
        path = self.out / "record.json"
        record = json.loads(path.read_text())
        record.update(source="physical-local-game-ui", cache="warm", observer="test")
        record["identity"].update(dict.fromkeys(IDENTITY, "fixture"), kernel_interface="CSF",
                                  gpu="Mali-G710 MC10", translator="fex", scene="gameplay")
        path.write_text(json.dumps(record))
        self.assertEqual(read_run(path)["outcome"], "excluded")

    def test_wrong_elf_and_wrong_uid_are_rejected(self):
        self.args.game_exe = "OpenTTD"
        with self.assertRaisesRegex(ValueError, "not mapped"):
            self.run_capture()
        self.args.game_exe = "openttd"
        self.device.values["run-as com.langame.lunet id -u"] = "12345"
        with self.assertRaisesRegex(ValueError, "different_uid"):
            self.run_capture()

    def test_restarted_game_invalidates_visible_buffers(self):
        self.device.restart = True
        summary, code = self.run_capture()
        self.assertEqual(code, 1)
        self.assertFalse(summary["valid"])
        self.assertEqual(summary["errors"], ["game_process_changed"])
        self.assertIsNone(summary["displayed_buffers_per_s"])

    def test_ring_overrun_keeps_unqualified_data(self):
        self.device.lost = True
        summary, code = self.run_capture()
        self.assertEqual(code, 1)
        self.assertIn("ring_overrun", summary["errors"])
        self.assertEqual(summary["evidence"], "invalid")
        self.assertTrue((self.out / "frames.json").exists())

    def test_slow_sensor_work_runs_alongside_continuous_display_polling(self):
        self.args.seconds = 3
        with patch("capture_game.time") as clock:
            clock.monotonic.return_value = 0

            def advance(seconds):
                clock.monotonic.return_value += seconds

            clock.sleep.side_effect = advance
            summary, code = capture.run(self.args, self.device)
        self.assertEqual(code, 0)
        self.assertGreaterEqual(summary["telemetry"]["samples"], 3)
        self.assertEqual(self.device.polls, 13)

    def test_restricted_latency_retains_sensor_data_but_no_presentation_claim(self):
        self.device.counters = False
        self.device.values["dumpsys SurfaceFlinger --latency '" + LAYER + "'"] = None
        summary, code = self.run_capture()
        self.assertEqual(code, 1)
        self.assertIn("layer_latency_unavailable", summary["errors"])
        self.assertNotIn("presentation", summary)
        self.assertIsNone(summary["displayed_buffers_per_s"])
        self.assertEqual(summary["telemetry"]["discharge_w_samples"], 2)


if __name__ == "__main__":
    unittest.main()
