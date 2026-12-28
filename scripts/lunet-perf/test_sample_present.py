import hashlib
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

from sample_present import STACKS, PresentWindow, actual_present_times, lunet_layers, mapped_stack, stack_references


def dump(*stamps):
    return "8333333\n" + "".join(f"1 {stamp} 2\n" for stamp in stamps)


class MappedStackTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        self.dll = self.root / "files" / "Test Game's prefix"
        self.dll.mkdir(parents=True)
        for name in STACKS["d3d11"] | STACKS["d3d12"]:
            (self.dll / name).write_bytes(name.encode())
        self.references = stack_references([self.dll / n for n in STACKS["d3d11"]])[1]
        self.maps = "1-2 r--p 0 00:01 8 /games/Test Game.exe\n" + "".join(
            f"1-2 r--p 0 00:01 {(self.dll / n).stat().st_ino} {(self.dll / n).as_posix()}\n"
            for n in self.references)
        self.started = [123, 123]

    def shell(self, args):
        if args[0] == "sh":
            return hashlib.sha256(Path(args[-2]).read_bytes()).hexdigest() + "  -\n"
        if args[1] == "/proc/3/maps":
            return self.maps
        self.assertEqual(args, ["cat", "/proc/3/stat"])
        return "3 (Game ) Name) S " + "0 " * 18 + str(self.started.pop(0))

    def check(self):
        return mapped_stack(self.shell, 3, "Test Game.exe", self.references)

    def test_same_process_and_actual_payloads(self):
        self.assertEqual(self.check(), "123")
        self.started = [123, 456]
        with self.assertRaisesRegex(ValueError, "changed"):
            self.check()
        self.started = [123]
        (self.dll / "dxgi.dll").write_bytes(b"replacement")
        with self.assertRaisesRegex(ValueError, "differs"):
            self.check()

    def test_wrong_title_and_missing_or_duplicate_dll(self):
        self.started = [123] * 3
        with self.assertRaisesRegex(ValueError, "executable"):
            mapped_stack(self.shell, 3, "other.exe", self.references)
        self.maps += "1-2 r--p 0 00:01 9 /other/d3d11.dll\n"
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            self.check()
        self.maps = self.maps.replace("d3d11.dll", "wrong.dll")
        with self.assertRaisesRegex(ValueError, "missing"):
            self.check()

    def test_d3d12_needs_both_vkd3d_libraries(self):
        files = [self.dll / n for n in STACKS["d3d12"]]
        self.assertEqual(stack_references(files)[0], "d3d12")
        with self.assertRaises(ValueError):
            stack_references([p for p in files if p.name != "d3d12core.dll"])

    @unittest.skipUnless(os.name == "posix" and Path("/proc/self/fd").is_dir(), "needs Linux file descriptors")
    def test_shell_hash_matches_mapped_inode_and_private_root(self):
        def shell(args):
            if args[0] != "sh":
                return self.shell(args)
            return subprocess.check_output(args, cwd=self.root, text=True)
        self.assertEqual(mapped_stack(shell, 3, "Test Game.exe", self.references), "123")
        self.started = [123]
        self.maps = self.maps.replace("00:01 ", "00:01 9")
        with self.assertRaises(subprocess.CalledProcessError):
            mapped_stack(shell, 3, "Test Game.exe", self.references)


class PresentWindowTests(unittest.TestCase):
    def test_android_layer_listing_styles_preserve_the_exact_id(self):
        name = "50b9cd0 SurfaceView[com.langame.lunet/activity](BLAST)#7360"
        listed = f"StatusBar#1\nlunet-guest-scanout#2240\nRequestedLayerState{{{name} parentId=7359}}"
        self.assertEqual(lunet_layers(listed), ["lunet-guest-scanout#2240", name])

    def test_history_and_pending_fences_do_not_count_as_new_presents(self):
        window = PresentWindow(actual_present_times(dump(1, 2)))
        window.observe(dump(0, 2, 3, 3, 18_000_003, 2**63 - 1))
        window.observe(dump(3, 18_000_003, 43_000_003))
        result = window.summary(1, True)
        self.assertEqual(window.timestamps, [3, 18_000_003, 43_000_003])
        self.assertEqual(result["p99_present_interval_ms"], 25)
        self.assertEqual(result["intervals_at_least_24ms"], 1)

    def test_overrun_or_disappearing_layer_invalidates_rate(self):
        window = PresentWindow([1])
        window.observe(dump(1, 2, 3))
        self.assertIsNone(window.summary(1, False)["displayed_buffers_per_s"])
        window.observe(dump(8, 9))
        self.assertEqual(window.lost_windows, 1)
        self.assertEqual(len(window.intervals_ms), 2)
        self.assertFalse(window.summary(1, True)["valid"])

    def test_stale_or_single_frame_has_no_measurable_rate(self):
        window = PresentWindow([3])
        window.observe(dump(1, 2, 3))
        self.assertFalse(window.summary(1, True)["valid"])
        window.observe(dump(3, 4))
        self.assertFalse(window.summary(1, True)["valid"])
