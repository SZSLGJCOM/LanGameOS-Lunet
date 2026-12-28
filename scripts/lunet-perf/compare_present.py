#!/usr/bin/env python3
"""Read-only cross-client comparison of displayed buffers, with observer-supplied gameplay conditions."""

import argparse
import hashlib
import json
import math
import re
import shlex
import statistics
import sys
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from capture_game import adb_reader
from game_matrix import MIN_SECONDS, device_template, read_document, summarize_present, text
from sample_present import PresentWindow, actual_present_times


CLIENTS = {
    "lunet": ("com.langame.lunet", "0.0.1", 11),
    "droiddeck": ("com.droiddeck.launcher", "0.9.0", 23),
    "gamehub": ("com.xiaoji.egggame", "6.3.2", 143),
}
FORMAT = "display-comparison-v1"
CASE_FIELDS = ("batch", "game_id", "game_build", "scene", "api", "width", "height", "quality", "frame_generation")
PLATFORM = ("device", "soc", "gpu", "android_build")
CACHES = ("cold", "warm")
MAX_CHECK_GAP = 5


def check_case(case):
    if (not isinstance(case, dict) or case.keys() != set(CASE_FIELDS)
            or any(type(case[k]) is not int or case[k] <= 0 for k in ("width", "height"))
            or any(not text(case[k]) for k in CASE_FIELDS if k not in ("width", "height"))
            or case["frame_generation"] not in ("off", "on")
            or not re.fullmatch("[a-f0-9]{32}", case["batch"])):
        raise ValueError("fill in the case template, including pixel dimensions and frame_generation off/on")


def package_info(read, client):
    package, version, code = CLIENTS[client]
    dump = read(f"dumpsys package {package} | grep -E 'Package \\[|versionCode=|versionName=|pkgFlags=|flags='") or ""
    if (re.findall(r"(?m)^\s*Package \[([^]]+)]", dump) != [package]
            or re.findall(r"(?m)^\s*versionName=(\S+)", dump) != [version]
            or re.findall(r"(?m)^\s*versionCode=(\d+)\b", dump) != [str(code)]):
        raise ValueError(f"expected installed {package} {version} ({code})")
    debuggable = bool(re.search(r"(?m)^\s*(?:pkgFlags|flags)=\[[^\n]*\bDEBUGGABLE\b", dump))
    if client == "lunet" and not debuggable:
        raise ValueError("expected the debuggable Lunet build")
    return {"package": package, "version": version, "code": code, "debuggable": debuggable}


def component(package, activity):
    return package + "/" + (package + activity if activity.startswith(".") else activity)


def foreground(read, client):
    package = CLIENTS[client][0]
    lines = read("dumpsys window windows | grep 'mCurrentFocus'") or ""
    if not lines:
        lines = read("dumpsys activity activities | grep 'topResumedActivity'") or ""
    found = re.findall(r"\s([\w.]+)/([\w.$]+)(?=[\s}])", lines)
    if len(found) != 1 or found[0][0] != package:
        raise ValueError(f"cannot verify a unique foreground activity for {package}")
    active = component(*found[0])
    if client == "lunet" and active != component(package, ".LinuxSessionActivity"):
        raise ValueError("expected Lunet local Linux gameplay")
    return active


def surface_of(name, active):
    match = re.fullmatch(
        r"(?:[0-9a-fA-F]+ )?SurfaceView(?:\[| - )([\w.]+)/([\w.$]+)]?(?:\(BLAST\))?#\d+", name,
    )
    return bool(match and component(*match.groups()) == active)


def candidates(dump, active):
    """Require an exact activity surface or a Lunet child explicitly linked to that surface."""
    layers = {}
    for line in dump.splitlines():
        row = re.fullmatch(r"RequestedLayerState\{(.+#\d+)(\s+.*)?}", line)
        name = row[1] if row else line
        layer_id = re.search(r"#(\d+)$", name)
        if not layer_id:
            continue
        parent = re.search(r"\bparentId=(\d+)\b", row[2] or "") if row else None
        if layer_id[1] in layers:
            raise ValueError("ambiguous SurfaceFlinger layer ID")
        layers[layer_id[1]] = (name, parent[1] if parent else None)
    result = {}
    for name, parent in layers.values():
        if surface_of(name, active):
            result[name] = None
        elif (active == component(CLIENTS["lunet"][0], ".LinuxSessionActivity")
              and re.fullmatch(r"lunet-guest-scanout#\d+", name) and parent in layers
              and surface_of(layers[parent][0], active)):
            result[name] = layers[parent][0]
    return result


def platform(read):
    if any(read(f"getprop ro.{key}.qemu") == "1" for key in ("boot", "kernel")):
        raise ValueError("emulator excluded")
    facts = device_template(lambda command: read(command) or "")["identity"]
    return {key: facts[key] for key in PLATFORM}


def inspect(read, client):
    info = package_info(read, client)
    active = foreground(read, client)
    surfaces = candidates(read("dumpsys SurfaceFlinger --list") or "", active)
    return {**info, "activity": active, "platform": platform(read), "surfaces": surfaces}


def apk_digests(read, client):
    """Fingerprints for base and splits. Never store device-specific install paths."""
    package = CLIENTS[client][0]
    paths = (read(f"pm path {package}") or "").splitlines()
    hashes = {}
    for line in paths:
        match = re.fullmatch(r"package:(/(?:data/app|mnt/expand)/[a-zA-Z0-9_=./+~-]+/([a-zA-Z0-9_.-]+\.apk))", line)
        if not match or ".." in match[1].split("/") or match[2] in hashes:
            return None
        path, name = match.groups()
        output = read(shlex.join(["sha256sum", path])) or ""
        row = re.fullmatch(r"([a-f0-9]{64})\s+" + re.escape(path), output)
        if not row:
            return None
        hashes[name] = row[1]
    return hashes if "base.apk" in hashes else None


def capture(read, client, layer, case, cache, serial, seconds):
    check_case(case)
    # Hash outside the capture window to avoid competing with the game for I/O.
    before = apk_digests(read, client)
    start = inspect(read, client)
    if layer not in start["surfaces"]:
        raise ValueError("layer is absent or not bound to the current activity, use inspect")
    parent = start["surfaces"][layer]

    def guard():
        active = foreground(read, client)
        current = candidates(read("dumpsys SurfaceFlinger --list") or "", active)
        if active != start["activity"] or layer not in current or current[layer] != parent:
            raise ValueError("foreground activity or selected layer changed")
        return time.monotonic()

    def latency():
        rows = read(shlex.join(["dumpsys", "SurfaceFlinger", "--latency", layer])) or ""
        if not rows or not rows.splitlines()[0].isdecimal():
            raise ValueError("SurfaceFlinger latency is unavailable for this layer")
        return rows

    guard()
    baseline = actual_present_times(latency())
    if not baseline:
        raise ValueError("no presentation history, confirm a rendering gameplay layer before sampling")
    window = PresentWindow(baseline)
    began = time.monotonic()
    elapsed = 0
    checks = [0.0]
    # Keep package/window queries off the small SurfaceFlinger ring's polling path.
    with ThreadPoolExecutor(max_workers=1) as worker:
        pending = None
        while elapsed < seconds:
            time.sleep(min(0.25, seconds - elapsed))
            window.observe(latency())
            elapsed = time.monotonic() - began
            if pending and pending.done():
                checks.append(round(pending.result() - began, 3))
                pending = None
            if elapsed - checks[-1] > MAX_CHECK_GAP or window.lost_windows:
                raise ValueError("foreground checks or display history interrupted")
            if pending is None and elapsed - checks[-1] >= 2:
                pending = worker.submit(guard)
        if pending:
            checks.append(round(pending.result() - began, 3))
    finished = round(guard() - began, 3)
    if finished != checks[-1]:
        checks.append(finished)
    end = inspect(read, client)
    start["apk_sha256"] = before
    end["apk_sha256"] = apk_digests(read, client)
    start.pop("surfaces")
    surfaces = end.pop("surfaces")
    if start != end or layer not in surfaces or surfaces[layer] != parent:
        raise ValueError("platform, package, version or surface changed")
    # Bind this batch to one ADB target without persisting its serial or a cross-batch identifier.
    target = hashlib.sha256((case["batch"] + serial).encode()).hexdigest()
    sample = {
        "format": FORMAT, "scene_kind": "comparison-display-only", "client": client,
        "start": start, "end": end, "target": target, "checks_s": checks,
        "case": case, "cache": cache, "requested_s": seconds, "layer": layer, "parent": parent,
        "actual_present_ns": window.timestamps, **window.summary(elapsed, True),
    }
    validate(sample)
    return sample


def validate(sample):
    if sample.get("format") != FORMAT or sample.get("scene_kind") != "comparison-display-only":
        raise ValueError("requires a compare_present.py capture, not a standalone layer or game matrix sample")
    check_case(sample.get("case"))
    client = sample.get("client")
    if not text(client) or client not in CLIENTS or sample.get("cache") not in CACHES:
        raise ValueError("unknown client or cache state")
    package, version, code = CLIENTS[client]
    begin = sample.get("start")
    if (not isinstance(begin, dict) or begin != sample.get("end")
            or (begin.get("package"), begin.get("version"), begin.get("code")) != (package, version, code)
            or type(begin.get("debuggable")) is not bool or (client == "lunet" and not begin["debuggable"])
            or not isinstance(begin.get("platform"), dict) or any(not text(begin["platform"].get(k)) for k in PLATFORM)
            or not text(sample.get("target")) or not re.fullmatch("[a-f0-9]{64}", sample["target"])):
        raise ValueError("missing or inconsistent platform or package evidence")
    apks = begin.get("apk_sha256")
    if apks is not None and (not isinstance(apks, dict) or "base.apk" not in apks
                             or any(not re.fullmatch(r"[a-zA-Z0-9_.-]+\.apk", k) or not text(v)
                                    or not re.fullmatch("[a-f0-9]{64}", v) for k, v in apks.items())):
        raise ValueError("invalid APK fingerprints")
    active, layer, parent = begin.get("activity"), sample.get("layer"), sample.get("parent")
    if (not text(active) or not active.startswith(package + "/") or not text(layer)
            or (client == "lunet" and active != component(package, ".LinuxSessionActivity"))
            or not (parent is None and surface_of(layer, active)
                    or client == "lunet" and re.fullmatch(r"lunet-guest-scanout#\d+", layer)
                    and text(parent) and surface_of(parent, active))):
        raise ValueError("layer does not belong to the recorded foreground activity")
    summary = summarize_present(sample)
    elapsed, seconds, checks = summary["elapsed_s"], sample.get("requested_s"), sample.get("checks_s")
    if (not isinstance(checks, list) or len(checks) < 2
            or any(type(t) not in (float, int) or not math.isfinite(t) for t in checks)
            or checks[0] != 0 or not elapsed <= checks[-1] <= elapsed + MAX_CHECK_GAP
            or any(not 0 < b - a <= MAX_CHECK_GAP for a, b in zip(checks, checks[1:]))):
        raise ValueError("foreground verification gap")
    stamps = sample["actual_present_ns"]
    if (type(seconds) is not int or seconds < MIN_SECONDS or not seconds <= elapsed <= seconds + MAX_CHECK_GAP
            or stamps[-1] - stamps[0] < MIN_SECONDS * 10**9 or summary["max_interval_ms"] >= 60_000):
        raise ValueError("need a continuous 30-minute gameplay display window")
    return summary


def display_targets(groups, conditions, installs):
    """Check only the two display targets. Input latency, playability and power need separate evidence."""
    if not conditions or conditions["case"]["frame_generation"] != "off":
        return {"assessed": False, "reason": "need a frame-generation-off batch"}
    if any(g["count"] < 3 for g in groups):
        return {"assessed": False, "reason": "need three runs per client and cache"}
    if not all(installs[client].get("apk_sha256") for client in CLIENTS):
        return {"assessed": False, "reason": "missing APK fingerprints"}
    by_cache = {}
    for cache in CACHES:
        data = {g["client"]: g["medians"] for g in groups if g["cache"] == cache}
        own = data.pop("lunet")
        best_rate = max(m["displayed_buffers_per_s"] for m in data.values())
        best_tail = min(m["p99_interval_ms"] for m in data.values())
        if best_rate <= 0 or best_tail <= 0:
            return {"assessed": False, "reason": "insufficient timing resolution"}
        rate_ratio = own["displayed_buffers_per_s"] / best_rate
        tail_ratio = own["p99_interval_ms"] / best_tail
        by_cache[cache] = {"rate_ratio": round(rate_ratio, 5), "p99_ratio": round(tail_ratio, 5),
                           "rate_at_least_95pct": rate_ratio >= 0.95, "p99_at_most_110pct": tail_ratio <= 1.1}
    return {"assessed": True, "by_cache": by_cache}


def compare(paths, observer):
    if not text(observer):
        raise ValueError("provide an observer alias")
    rows, windows, installs = [], [], {}
    conditions = None
    for path in paths:
        sample, digest = read_document(path)
        summary = validate(sample)
        current = {k: sample[k] for k in ("case", "target", "requested_s")}
        current["platform"] = sample["start"]["platform"]
        client = sample["client"]
        if installs.setdefault(client, sample["start"]) != sample["start"]:
            raise ValueError("changed client build or activity between runs")
        if conditions is not None and conditions != current:
            raise ValueError("different device, batch, duration or gameplay conditions")
        conditions = current
        stamps = sample["actual_present_ns"]
        if any(stamps[0] <= last and stamps[-1] >= first for first, last in windows):
            raise ValueError("reused or overlapping presentation windows")
        windows.append((stamps[0], stamps[-1]))
        rows.append({"file": path.name, "sha256": digest, "client": sample["client"],
                     "cache": sample["cache"], **summary})
    groups = []
    for cache in CACHES:
        for client, (package, version, code) in CLIENTS.items():
            runs = [r for r in rows if r["cache"] == cache and r["client"] == client]
            metrics = ("displayed_buffers_per_s", "p50_interval_ms", "p95_interval_ms", "p99_interval_ms",
                       "display_low_1pct_per_s", "first_10min_per_s", "last_10min_per_s", "display_change_pct")
            groups.append({"client": client, "package": package, "version": version, "code": code,
                           "cache": cache, "count": len(runs),
                           "medians": {k: statistics.median(r[k] for r in runs) for k in metrics} if runs else None})
    return {"format": FORMAT, "scope": "display only, including generated frames, observer-reported gameplay",
            "observer": observer, "conditions": conditions, "clients": installs, "groups": groups, "runs": rows,
            "display_targets": display_targets(groups, conditions, installs),
            "three_cold_and_warm": all(g["count"] >= 3 for g in groups)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    device = argparse.ArgumentParser(add_help=False)
    device.add_argument("--adb", default="adb")
    device.add_argument("--serial", required=True)
    device.add_argument("--client", choices=CLIENTS, required=True)
    commands.add_parser("inspect", parents=[device])
    template = commands.add_parser("template")
    take = commands.add_parser("capture", parents=[device])
    take.add_argument("--case", type=Path, required=True)
    take.add_argument("--layer", required=True)
    take.add_argument("--cache", choices=CACHES, required=True)
    take.add_argument("--seconds", type=int, default=1805)
    report = commands.add_parser("report")
    report.add_argument("samples", nargs="+", type=Path)
    report.add_argument("--observer", required=True)
    report.add_argument("--confirm-local-gameplay", action="store_true", required=True)
    for command in (template, take, report):
        command.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.action == "inspect":
        info = inspect(adb_reader(args.adb, args.serial), args.client)
        print(json.dumps(info, ensure_ascii=False, indent=2))
        return int(not info["surfaces"])
    if args.output.exists() or not args.output.parent.is_dir():
        parser.error("use a new output file in an existing directory")
    if args.action == "template":
        result = dict.fromkeys(CASE_FIELDS, "")
        result.update(batch=uuid.uuid4().hex, width=None, height=None)
    elif args.action == "capture":
        if args.seconds < MIN_SECONDS:
            parser.error("capture requires at least 1800 seconds")
        result = capture(adb_reader(args.adb, args.serial), args.client, args.layer, read_document(args.case)[0],
                         args.cache, args.serial, args.seconds)
    else:
        result = compare(args.samples, args.observer)
    with args.output.open("x", encoding="utf-8") as out:
        json.dump(result, out, ensure_ascii=False, indent=2, allow_nan=False)
        out.write("\n")
    return int(result.get("three_cold_and_warm") is False)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError) as exc:
        sys.exit(str(exc))
