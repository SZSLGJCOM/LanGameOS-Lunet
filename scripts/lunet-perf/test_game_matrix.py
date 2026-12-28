import json
import tempfile
import unittest
from pathlib import Path

from game_matrix import CHECKS, IDENTITY, matrix, read_run, summarize, template
from sample_present import STACKS, PresentWindow


def sample(offset=1, seconds=1800):
    # Synthetic timestamps for parser tests only. No device or acceptance report is generated.
    window = PresentWindow([])
    times = [offset + i * 1_000_000_000 for i in range(seconds + 1)]
    window.observe("".join(f"1 {t} 2\n" for t in times))
    return {
        **window.summary(seconds + 0.25, True),
        "layer": "lunet-guest-scanout#4321", "actual_present_ns": window.timestamps,
    }


class MatrixTests(unittest.TestCase):
    def test_hardware_query_leaves_gameplay_and_guest_driver_unverified(self):
        from game_matrix import device_template
        values = {"getprop ro.product.model": "fixture", "getprop ro.soc.model": "MT6983",
                  "getprop ro.build.id": "build", "getprop ro.build.version.sdk": "34",
                  "uname -r": "5.10", "dumpsys SurfaceFlinger | grep '^GLES:'": "GLES: ARM, Mali-G710 MC10, GLES 3.2"}
        report = device_template(values.get)
        self.assertEqual(report["identity"]["gpu"], "Mali-G710 MC10")
        self.assertEqual(report["identity"]["driver_build"], "")
        self.assertEqual(report["identity"]["kernel_interface"], "")
        self.assertEqual(report["source"], "")
        self.assertTrue(all(item["outcome"] == "unobserved" for item in report["observations"].values()))

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def write(self, name, record):
        path = self.root / name
        path.write_text(json.dumps(record), encoding="utf-8")
        return path

    def fixture(self, number=1, cache="cold", **identity):
        run = template()
        fields = dict.fromkeys(IDENTITY, "fixture")
        fields.update(gpu="Mali-G710 MC10", kernel_interface="CSF", translator="fex")
        fields.update(identity)
        run.update(run_id=f"test-{number}", observer="test", source="physical-local-game-ui",
                   identity=fields, cache=cache, sample=f"capture-{number}.json")
        run["observations"] = {key: {"outcome": "pass", "note": "fixture"} for key in CHECKS}
        self.write(run["sample"], sample(number))
        return run

    def test_unknown_outcomes_never_count_and_errors_survive(self):
        run = self.fixture()
        del run["observations"]["controller_hotplug"]
        item = read_run(self.write("record.json", run))
        self.assertEqual(item["outcome"], "incomplete")
        self.assertIn("controller_hotplug", item["reasons"])
        run["observations"]["audio"] = {"outcome": "fail", "note": "silent"}
        run["sample"] = ""
        item = read_run(self.write("record.json", run))
        self.assertEqual(item["outcome"], "failed")
        self.assertEqual(item["observations"]["audio"]["note"], "silent")
        self.assertIsNone(item["telemetry"]["audio_underruns"])

    def test_invalid_history_wrong_surface_or_short_run_does_not_count(self):
        run = self.fixture()
        for capture in [
            sample(seconds=1799), dict(sample(), lost_ring_windows=1),
            dict(sample(), layer="SurfaceView[com.langame.lunet/StreamActivity]#342"),
            dict(sample(), observed_presents=42), dict(sample(), layer_present_at_end=False),
            dict(sample(), actual_present_ns=[1] * 1801),
            dict(sample(), observed_presents=2, actual_present_ns=[1, 1_800_000_000_001]),
        ]:
            self.write(run["sample"], capture)
            self.assertEqual(read_run(self.write("record.json", run))["outcome"], "incomplete")

    def test_probe_stream_emulator_and_automatic_preference_are_excluded(self):
        cases = [self.fixture(title="vkcube"), self.fixture(translator="auto"),
                 self.fixture(gpu="PowerVR", kernel_interface="KGSL")]
        cases += [dict(self.fixture(), source=value) for value in ("stream", "probe", "emulator", "store")]
        for case in cases:
            self.assertEqual(read_run(self.write("record.json", case))["outcome"], "excluded")

    def test_duplicate_capture_even_after_renaming_and_wrong_path_are_rejected(self):
        first, second = self.fixture(), self.fixture(2)
        self.write(second["sample"], dict(sample(), layer="lunet-guest-scanout#22"))
        with self.assertRaisesRegex(ValueError, "duplicates"):
            matrix([self.write("a.json", first), self.write("b.json", second)])
        first["sample"] = "../unrelated.json"
        with self.assertRaisesRegex(ValueError, "same directory"):
            read_run(self.write("record.json", first))

    def test_group_by_actual_translator_gpu_and_build_with_separate_cold_and_warm_counts(self):
        runs = [self.fixture(i, "cold" if i <= 3 else "warm") for i in range(1, 7)]
        runs.extend([self.fixture(7, translator="box64"), self.fixture(8, gpu="Adreno (TM) 740", kernel_interface="KGSL"),
                     self.fixture(9, gpu="Immortalis-G720"), self.fixture(10, android_build="other")])
        report = matrix(self.write(f"{i}.json", item) for i, item in enumerate(runs))
        groups = report["groups"]
        self.assertEqual(len(groups), 5)
        self.assertTrue(groups[0]["three_cold_and_warm"])
        self.assertFalse(groups[1]["three_cold_and_warm"])
        self.assertEqual(groups[2]["gpu_group"], "adrenoA7xx")
        self.assertEqual(groups[3]["gpu_group"], "immortalis-CSF")
        self.assertEqual(len(report["runs"][0]["sample"]["sha256"]), 64)

    def test_recompute_percentiles_from_original_presents(self):
        doc = sample()
        doc["actual_present_ns"] = [1, 16_000_001, 33_000_001, 65_000_001]
        doc["observed_presents"] = 4
        doc["p99_present_interval_ms"] = 900
        result = summarize(doc)
        self.assertEqual((result["p50_interval_ms"], result["p95_interval_ms"], result["p99_interval_ms"]), (17, 32, 32))
        self.assertEqual(result["intervals_at_least_24ms"], 1)

    def test_strict_stack_evidence_is_bound_to_the_api_and_component_build(self):
        first = self.fixture(api="D3D11")
        one = self.write("record.json", first)
        self.assertEqual(read_run(one, True)["outcome"], "incomplete")
        proof = {"api": "d3d11", "same_process_at_both_ends": True,
                 "modules": {n: "a" * 64 for n in STACKS["d3d11"]}}
        self.write(first["sample"], dict(sample(), mapped_stack=proof))
        self.assertEqual(read_run(one, True)["outcome"], "observed")
        second = self.fixture(2, api="D3D11")
        two = self.write("other.json", second)
        proof["modules"]["dxgi.dll"] = "b" * 64
        self.write(second["sample"], dict(sample(2), mapped_stack=proof))
        self.assertEqual(len(matrix([one, two], True)["groups"]), 2)
        second["identity"]["api"] = "D3D12"
        self.assertEqual(read_run(self.write("other.json", second))["outcome"], "incomplete")


if __name__ == "__main__":
    unittest.main()
