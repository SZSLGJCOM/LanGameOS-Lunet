"""Local signal tests. With PyAV installed the CLI also decodes a real variable-PTS MKV."""
import importlib.util
import json
from fractions import Fraction
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import optical_latency as optical


VARIABLE_PTS = [0, 4, 8, 12, 17, 24, 28, 31, 39, 44, 48, 52, 56, 60, 64, 68]


def signal(led, screen, times=range(0, 400, 4)):
    def value(i, starts):
        return 235 if any(0 <= i - start < 3 for start in starts) else 15

    return [(time, value(i, led), value(i, screen)) for i, time in enumerate(times)]


class Timing(unittest.TestCase):
    def test_irregular_pts_and_constant_slow_motion(self):
        for factor in (1, 8):
            times = [t * factor + 5300 for t in VARIABLE_PTS]
            report = optical.analyze(signal([3], [8], times), slowdown=factor)
            self.assertTrue(report["valid"])
            self.assertEqual(report["sampling"]["max_frame_ms"], 8)
            self.assertEqual(report["samples"], [
                {"led_frame": 3, "screen_frame": 8, "led_ms": 12, "screen_ms": 39,
                 "latency_ms": 27, "sampling_bounds_ms": [19, 31]}])

    def test_percentiles_and_rearming_after_release(self):
        presses = list(range(10, 2010, 100))
        responses = [i + delta for delta, i in enumerate(presses, 1)]
        report = optical.analyze(signal(presses, responses, range(0, 8000, 4)))
        self.assertEqual(len(report["samples"]), 20)
        self.assertEqual((report["p50_ms"], report["p95_ms"]), (40, 76))

    def test_thresholds_noise_and_hysteresis(self):
        # Single-frame flashes, a dip within a pulse and gray transitions cannot add a press.
        light = [12, 12, 100, 12, 12, 70, 105, 107, 12, 101, 105, 12, 12, 12]
        data = [(i * 4, v, 210 if 9 <= i <= 11 else 8) for i, v in enumerate(light)]
        result = optical.analyze(data, led_levels=(20, 90))
        self.assertEqual(result["led"]["rising_edges"], 1)
        self.assertEqual(result["p50_ms"], 12)

    def test_missing_edges_remain_visible_but_cannot_bias_percentiles(self):
        result = optical.analyze(signal([5, 50], [10, 80]), max_ms=80)
        self.assertFalse(result["valid"])
        self.assertEqual(len(result["samples"]), 1)
        self.assertEqual(result["unmatched_led"][0]["frame"], 50)
        self.assertEqual(result["unmatched_screen"][0]["frame"], 80)
        self.assertIsNone(result["p50_ms"])
        self.assertIsNone(result["p95_ms"])
        for led, screen in (([], []), ([], [10]), ([12], []), ([20], [19])):
            with self.subTest(led=led, screen=screen):
                self.assertFalse(optical.analyze(signal(led, screen))["valid"])

    def test_ambiguous_bursts_and_simultaneous_edges_have_no_pairs(self):
        for led, screen in (([5, 15], [20]), ([5], [20, 40]), ([5, 15], [10, 20]), ([8], [8])):
            with self.subTest(led=led, screen=screen):
                result = optical.analyze(signal(led, screen))
                self.assertFalse(result["valid"])
                self.assertFalse(result["samples"])
                self.assertEqual(len(result["unmatched_led"]), len(led))
                self.assertEqual(len(result["unmatched_screen"]), len(screen))
                self.assertTrue(all(e["reason"] == "ambiguous" for e in result["unmatched_led"]))

    def test_manual_count_catches_a_press_missing_from_both_regions(self):
        data = signal([4], [10])
        self.assertTrue(optical.analyze(data, expected_presses=1)["valid"])
        invalid = optical.analyze(data, expected_presses=2)
        self.assertFalse(invalid["valid"])
        self.assertIsNone(invalid["p95_ms"])

    def test_bad_rate_gap_timestamp_brightness_and_partial_recording(self):
        normal = signal([5], [15])
        for data in ([], normal[:4], signal([3], [8], range(0, 1600, 16)), signal([3], [8], range(0, 900, 9)),
                     normal[:4] + normal[8:], normal[:4] + normal[3:], normal[:5] + normal[2:],
                     normal + [(float("nan"), 0, 0)], normal + [(400, float("inf"), 0)],
                     normal + [(400, 256, 0)], normal + [(400, 0, -1)], normal[5:], normal[:18]):
            with self.subTest(size=len(data)), self.assertRaises(ValueError):
                optical.analyze(data)

    def test_region_and_parameter_validation(self):
        optical.regions(12, 8, (0, 1, 5, 7), (5, 1, 7, 7))
        for other in ((4, 1, 5, 7), (8, 0, 5, 1), (2, -1, 5, 7), (7, 2, 0, 1)):
            with self.subTest(other=other), self.assertRaises(ValueError):
                optical.regions(12, 8, (0, 1, 5, 7), other)
        for config in ({"led_levels": (0, 0)}, {"screen_levels": (5, 256)}, {"slowdown": .5},
                       {"slowdown": float("inf")}, {"max_ms": float("nan")}, {"max_ms": 0}):
            with self.subTest(config=config), self.assertRaises(ValueError):
                optical.analyze(signal([5], [15]), **config)


class LocalFiles(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)

    def cli(self, *args, code=0):
        process = subprocess.run([sys.executable, "-B", optical.__file__, *args], capture_output=True, timeout=30)
        self.assertEqual(process.returncode, code, process.stderr)
        self.assertNotIn(b"Traceback", process.stderr)
        if code == 2:
            self.assertFalse(process.stdout)
        else:
            return json.loads(process.stdout)

    def test_csv_cli_and_nonzero_status_for_incomplete_runs(self):
        path = self.dir / "capture.csv"
        for responses in ([8], []):
            path.write_text("pts_ms,led,screen\n" + "".join(
                f"{t},{a},{b}\n" for t, a, b in signal([3], responses, VARIABLE_PTS)))
            result = self.cli(path, code=0 if responses else 1)
            self.assertEqual(result["p95_ms"], 27 if responses else None)
        self.cli(path, "--led", "0,0,2,2", code=2)
        for text in ("ms,led,screen\n", "pts_ms,led,screen\n1,2,3,4\n", "pts_ms,led,screen\n1,bad,3\n"):
            path.write_text(text)
            self.cli(path, code=2)

    def recording(self, name, offsets, period=4):
        path = self.dir / name
        starts = list(range(10, 2010, 100))
        ends = [start + lag for start, lag in zip(starts, offsets)]
        frames = signal(starts, ends, range(0, 2000 * period, period))
        path.write_text("pts_ms,led,screen\n" + "".join(f"{t},{a},{b}\n" for t, a, b in frames))
        return path

    def test_two_recordings_compare_distributions_and_propagate_sampling_bounds(self):
        candidate = self.recording("a.csv", [5] * 18 + [12, 15])
        baseline = self.recording("b.csv", [9] * 20)
        result = self.cli(candidate, "--baseline", baseline, "--expected-presses", "20")
        self.assertTrue(result["valid"])
        self.assertEqual(result["candidate_minus_baseline"], {
            "p50": {"delta_ms": -16, "sampling_bounds_ms": [-24, -8]},
            "p95": {"delta_ms": 12, "sampling_bounds_ms": [4, 20]},
        })
        self.assertNotIn(str(self.dir), json.dumps(result))
        self.cli(candidate, "--baseline", candidate, "--expected-presses", "20", code=2)

    def test_comparison_withholds_deltas_on_missing_counts_or_incompatible_runs(self):
        candidate = self.recording("a.csv", [5] * 20)
        for offsets, period, count in (([9] * 20, 4, []), ([9] * 19, 4, ["--expected-presses", "20"]),
                                       ([9] * 20, 5, ["--expected-presses", "20"])):
            baseline = self.recording("b.csv", offsets, period)
            result = self.cli(candidate, "--baseline", baseline, *count, code=1)
            self.assertFalse(result["valid"])
            self.assertIsNone(result["candidate_minus_baseline"])
            self.assertTrue(result["blocked"])
            self.assertTrue(result["candidate"]["valid"])
            self.assertEqual(len(result["baseline"]["samples"]), len(offsets))

    @unittest.skipUnless(importlib.util.find_spec("av"), "install PyAV to exercise the video CLI")
    def test_real_video_cli_uses_frame_timestamps_and_two_crops(self):
        import av

        path = self.dir / "signal.mkv"
        # Generate a tiny lossless signal with a nonuniform presentation timeline.
        with av.open(str(path), mode="w") as output:
            stream = output.add_stream("ffv1", rate=250)
            stream.width, stream.height, stream.pix_fmt = 64, 32, "gray"
            stream.codec_context.time_base = stream.time_base = Fraction(1, 1000)
            stream.thread_count = 1
            for t, led, screen in signal([3], [8], VARIABLE_PTS):
                frame = av.VideoFrame(64, 32, "gray")
                plane = frame.planes[0]
                pixels = bytearray(plane.buffer_size)
                for x, level in ((4, led), (28, screen)):
                    for y in range(12, 20):
                        start = y * plane.line_size + x
                        pixels[start:start + 8] = bytes([level]) * 8
                plane.update(pixels)
                frame.pts = t
                frame.time_base = Fraction(1, 1000)
                for packet in stream.encode(frame):
                    output.mux(packet)
            for packet in stream.encode(None):
                output.mux(packet)
        original = path.read_bytes()
        result = self.cli(path, "--led", "4,12,8,8", "--screen", "28,12,8,8")
        self.assertEqual(result["sampling"]["frames"], len(VARIABLE_PTS))
        self.assertEqual(result["p50_ms"], 27)
        self.assertEqual(result["samples"][0]["sampling_bounds_ms"], [19, 31])
        self.cli(path, "--led", "4,12,8,8", "--screen", "59,12,8,8", code=2)
        self.assertEqual(path.read_bytes(), original)
        self.assertEqual(list(self.dir.iterdir()), [path])


if __name__ == "__main__":
    unittest.main()
