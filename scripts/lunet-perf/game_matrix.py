#!/usr/bin/env python3
"""Group physical-device game observations with their original sample_present.py captures."""

import argparse
import hashlib
import json
import math
import re
import subprocess
import sys
from pathlib import Path

from sample_present import STACKS


IDENTITY = (
    "game_id", "title", "game_build", "scene", "api", "binary_arch", "render_settings",
    "frame_generation", "device", "soc", "gpu", "kernel_interface", "android_build",
    "lunet_build", "guest_build", "driver_build", "translator", "translator_build",
    "compatibility_stack",
)
CHECKS = (
    "continuous_gameplay", "video", "audio", "controller", "controller_hotplug",
    "ime", "background_resume", "clean_exit", "save_reload_after_restart",
)
TELEMETRY = ("first_present_ms", "peak_rss_mib", "peak_soc_temp_c", "throttled", "audio_underruns")
MIN_SECONDS = 30 * 60


def template():
    """Leave every observation and all device claims unset."""
    return {
        "schema": 1, "run_id": "", "observer": "", "source": "", "cache": "",
        "identity": dict.fromkeys(IDENTITY, ""),
        "sample": "",
        "observations": {k: {"outcome": "unobserved", "note": ""} for k in CHECKS},
        "telemetry": dict.fromkeys(TELEMETRY),
    }


def device_template(read, *, allow_partial=False):
    """Collect public platform facts. No device serial, account, game or acceptance status."""
    report = template()
    model = read("getprop ro.product.model")
    soc = read("getprop ro.soc.model") or read("getprop ro.board.platform")
    build = read("getprop ro.build.id")
    sdk = read("getprop ro.build.version.sdk")
    kernel = read("uname -r")
    gles = read("dumpsys SurfaceFlinger | grep '^GLES:'")
    gpu = re.search(r"^GLES:\s*[^,\n]+,\s*([^,\n]+),", gles, re.M)
    android = f"{build} / API {sdk} / {kernel}" if build and sdk and sdk.isdecimal() and kernel else ""
    if not allow_partial and not (model and soc and android and gpu):
        raise ValueError("incomplete device information, use --template without --serial to enter it manually")
    report["identity"].update(device=model or "", soc=soc or "", gpu=gpu[1].strip() if gpu else "",
                              android_build=android)
    # The Android GLES string does not identify the selected guest Vulkan driver,
    # the kernel GPU interface or the game's actual translation path.
    return report


def text(value):
    return isinstance(value, str) and value.strip() != ""


def read_document(path):
    data = path.read_bytes()
    document = json.loads(data.decode("utf-8-sig"))
    if not isinstance(document, dict):
        raise ValueError(f"{path.name} must be a JSON object")
    return document, hashlib.sha256(data).hexdigest()


def gpu_group(gpu, interface):
    """Group declared hardware. Do not infer a Mali kernel interface or driver readiness."""
    match = re.match(r"^Adreno(?:\s*\(TM\))?\s*([678])\d{2}\b", gpu, re.I)
    if match and interface == "KGSL":
        return f"adrenoA{match[1]}xx"
    arm = re.match(r"^(Mali|Immortalis)[ -]G\d+", gpu, re.I)
    if arm and interface in ("JM", "CSF"):
        return f"{arm[1].lower()}-{interface}"
    return "other"


def game_layer(layer):
    return text(layer) and bool(re.search(
        r"(?:lunet-guest-scanout|SurfaceView.*com\.langame\.lunet/[^]]*LinuxSessionActivity.*)#\d+$", layer
    ))


def summarize(sample):
    if not game_layer(sample.get("layer")):
        raise ValueError("not a local Lunet game surface")
    return summarize_present(sample)


def summarize_present(sample):
    """Recalculate display statistics after the caller verifies its own layer identity."""
    layer = sample.get("layer")
    stamps = sample.get("actual_present_ns")
    elapsed = sample.get("elapsed_s")
    if (sample.get("valid") is not True or sample.get("layer_present_at_end") is not True
            or sample.get("lost_ring_windows") != 0 or not isinstance(stamps, list)
            or len(stamps) < 2 or sample.get("observed_presents") != len(stamps)
            or type(elapsed) not in (int, float) or not math.isfinite(elapsed) or elapsed <= 0
            or any(type(t) is not int or t <= 0 or t >= 2**63 - 1 for t in stamps)):
        raise ValueError("invalid, lost or incomplete SurfaceFlinger sample")
    intervals = sorted(b - a for a, b in zip(stamps, stamps[1:]))
    span = (stamps[-1] - stamps[0]) / 1e9
    if intervals[0] <= 0 or span > elapsed + 0.001:
        raise ValueError("inconsistent presentation timestamps")
    # Recompute from raw data rather than trusting pasted counters. Includes generated frames.
    result = {
        "layer": layer, "elapsed_s": elapsed, "present_span_s": round(span, 6),
        "presents": len(stamps), "displayed_buffers_per_s": round(len(stamps) / elapsed, 2),
        "intervals_at_least_24ms": sum(n >= 24_000_000 for n in intervals),
        "max_interval_ms": round(intervals[-1] / 1e6, 3),
        "timestamps_sha256": hashlib.sha256(json.dumps(stamps, separators=(",", ":")).encode()).hexdigest(),
    }
    for p in (50, 95, 99):
        result[f"p{p}_interval_ms"] = round(intervals[math.ceil(len(intervals) * p / 100) - 1] / 1e6, 3)
    # Display intervals include repeats and generated frames. The slowest 1%
    # uses the reciprocal of the mean interval, not a percentile converted to FPS.
    tail = intervals[-math.ceil(len(intervals) / 100):]
    result["display_low_1pct_per_s"] = round(1e9 * len(tail) / sum(tail), 3)
    if stamps[-1] - stamps[0] >= 1_200 * 10**9:
        # Count complete intervals in two disjoint windows. A buffer exactly
        # on either end contributes to the interval, never an extra frame.
        width = 600 * 10**9
        first = sum(t <= stamps[0] + width for t in stamps) - 1
        last = sum(t >= stamps[-1] - width for t in stamps) - 1
        result.update(first_10min_per_s=round(first / 600, 3), last_10min_per_s=round(last / 600, 3),
                      display_change_pct=round(100 * (last - first) / first, 3) if first else None)
    return result


def check_mappings(raw, identity):
    evidence = raw.get("mapped_stack")
    if evidence is None:
        return None
    api = identity["api"].strip().lower().replace("direct3d ", "d3d").replace("dx", "d3d")
    if (api not in STACKS or identity["translator"] != "fex" or not isinstance(evidence, dict)
            or evidence.get("api") != api or evidence.get("same_process_at_both_ends") is not True):
        raise ValueError("module evidence conflicts with the game API, translator or process")
    modules = evidence.get("modules")
    if (not isinstance(modules, dict) or modules.keys() != STACKS[api]
            or not all(isinstance(v, str) and re.fullmatch("[a-f0-9]{64}", v) for v in modules.values())):
        raise ValueError("missing or invalid module digests")
    return dict(sorted(modules.items()))


def read_run(path, require_stack=False):
    record, digest = read_document(path)
    if type(record.get("schema")) is not int or record["schema"] != 1 or not text(record.get("run_id")):
        raise ValueError(f"{path.name} needs schema 1 and a unique run_id")
    identity = record.get("identity")
    observations = record.get("observations")
    telemetry = record.get("telemetry", {})
    if not all(isinstance(section, dict) for section in (identity, observations, telemetry)):
        raise ValueError(f"{path.name} needs identity, observations and optional telemetry objects")
    identity = {key: identity.get(key) for key in IDENTITY}
    missing = [key for key, value in identity.items() if not text(value)]
    if missing or record.get("cache") not in ("cold", "warm"):
        raise ValueError(f"{path.name} needs cold/warm cache and complete identity, missing {missing}")
    group = gpu_group(identity["gpu"], identity["kernel_interface"])
    excluded, failed, gaps = [], [], []
    if record.get("source") != "physical-local-game-ui":
        excluded.append("requires an actual local game launched through the normal UI on physical hardware")
    if group == "other":
        excluded.append("unknown GPU generation or incompatible kernel interface")
    if identity["translator"] not in ("fex", "box64", "native"):
        excluded.append("record the executed translator, not a preference")
    if re.search(r"\b(vkcube|vulkaninfo|glmark2|probe|smoke)\b", identity["title"].lower().replace("_", " ")):
        excluded.append("probe or smoke test")
    if not text(record.get("observer")):
        gaps.append("missing observer")
    for key in CHECKS:
        item = observations.get(key, {})
        if not isinstance(item, dict):
            raise ValueError(f"{path.name} observation {key} needs an outcome and note")
        if item.get("outcome") == "fail":
            failed.append(key)
        elif item.get("outcome") != "pass" or not text(item.get("note")):
            gaps.append(key)
    for key in TELEMETRY:
        value = telemetry.get(key)
        if value is None:
            continue
        if key == "throttled":
            valid = type(value) is bool
        elif key == "audio_underruns":
            valid = type(value) is int and value >= 0
        else:
            valid = type(value) in (int, float) and math.isfinite(value) and (key == "peak_soc_temp_c" or value >= 0)
        if not valid:
            raise ValueError(f"{path.name} invalid telemetry field {key}")
    sample = None
    if text(record.get("sample")):
        name = record["sample"]
        candidate = (path.parent / name).resolve()
        if candidate.parent != path.parent.resolve() or name != candidate.name:
            raise ValueError(f"{path.name} sample must name a file in the same directory")
        raw, sha = read_document(candidate)
        sample = {"file": name, "sha256": sha}
        if "scene_kind" in raw and raw["scene_kind"] != "gameplay":
            excluded.append("menu demo or unclassified capture")
        try:
            sample.update(summarize(raw))
            sample["mapped_modules"] = check_mappings(raw, identity)
            if require_stack and not sample["mapped_modules"]:
                gaps.append("missing ARM64EC FEX and graphics module evidence")
        except ValueError as exc:
            gaps.append(str(exc))
        else:
            if sample["elapsed_s"] < MIN_SECONDS or sample["present_span_s"] < MIN_SECONDS:
                gaps.append("less than 30 minutes of observed presents")
            if sample["max_interval_ms"] >= 60_000:
                gaps.append("at least one minute without an observed present")
    else:
        gaps.append("missing SurfaceFlinger evidence")
    return {
        "file": path.name, "sha256": digest, "run_id": record["run_id"], "source": record.get("source"),
        "observer": record.get("observer"), "cache": record["cache"], "identity": identity, "gpu_group": group,
        "observations": {key: observations.get(key) for key in CHECKS}, "sample": sample,
        "telemetry": {key: telemetry.get(key) for key in TELEMETRY},
        "outcome": "excluded" if excluded else "failed" if failed else "incomplete" if gaps else "observed",
        "reasons": excluded + failed + gaps,
    }


def matrix(paths, require_stack=False):
    runs, groups, captures = {}, {}, set()
    for path in paths:
        run = read_run(path, require_stack)
        name = run["run_id"]
        fingerprint = (run["sample"] or {}).get("timestamps_sha256")
        if name in runs or fingerprint and fingerprint in captures:
            raise ValueError(f"{path.name} duplicates a run ID or capture")
        if fingerprint:
            captures.add(fingerprint)
        runs[name] = run
        identity = run["identity"]
        modules = (run["sample"] or {}).get("mapped_modules")
        key = tuple(identity.values()), tuple((modules or {}).items())
        group = groups.setdefault(key, {
            "identity": identity, "gpu_group": run["gpu_group"], "mapped_modules": modules, "runs": [],
            "observed": {"cold": 0, "warm": 0},
        })
        group["runs"].append(name)
        if run["outcome"] == "observed":
            group["observed"][run["cache"]] += 1
    for group in groups.values():
        group["three_cold_and_warm"] = min(group["observed"].values()) >= 3
    return {"schema": 1, "groups": list(groups.values()), "runs": list(runs.values())}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("records", type=Path, nargs="*")
    parser.add_argument("--template", action="store_true", help="write a blank observation record")
    parser.add_argument("--serial", help="pre-fill hardware fields from a selected ADB device with --template")
    parser.add_argument("--require-stack", action="store_true", help="require matching FEX and graphics module mappings")
    parser.add_argument("--adb", default="adb")
    parser.add_argument("--output", type=Path, help="create a new JSON file, default stdout")
    args = parser.parse_args()
    if args.template == bool(args.records):
        parser.error("supply either --template or one or more run records")
    if args.serial and not args.template:
        parser.error("--serial requires --template")
    if args.require_stack and args.template:
        parser.error("--require-stack requires one or more run records")
    if args.serial:
        def read(command):
            try:
                result = subprocess.run([args.adb, "-s", args.serial, "shell", command],
                                        capture_output=True, timeout=15, text=True, encoding="utf-8")
            except subprocess.TimeoutExpired as exc:
                raise ValueError("device information query timed out") from exc
            if result.returncode:
                raise ValueError(f"device query failed: {command}")
            return result.stdout.strip()
        report = device_template(read)
    else:
        report = template() if args.template else matrix(args.records, args.require_stack)
    output = json.dumps(report, ensure_ascii=False, allow_nan=False, indent=2)
    if args.output:
        with args.output.open("x", encoding="utf-8") as out:
            print(output, file=out)
    else:
        print(output)
    if not args.template and any(run["outcome"] != "observed" for run in report["runs"]):
        return 1
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError) as exc:
        sys.exit(str(exc))
