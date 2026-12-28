#!/usr/bin/env python3
"""Sample actual SurfaceFlinger presents for one exact Lunet layer, without clearing its history."""

import argparse
import hashlib
import json
import math
import re
import shlex
import subprocess
import sys
import time
from pathlib import Path


# Compare the files backing a single game's mappings with the exact extracted
# build being tested. Do not persist maps, device paths, arguments or PIDs.
STACKS = {
    "d3d11": {"libarm64ecfex.dll", "dxgi.dll", "d3d11.dll"},
    "d3d12": {"libarm64ecfex.dll", "dxgi.dll", "d3d12.dll", "d3d12core.dll"},
}


def stack_references(files):
    found = {}
    for file in files:
        name = file.name.lower()
        if name in found or not file.is_file() or not 0 < file.stat().st_size <= 256 << 20:
            raise ValueError("expected a distinct, nonempty reference DLL for each module")
        with file.open("rb") as data:
            digest = hashlib.sha256()
            for chunk in iter(lambda: data.read(1 << 20), b""):
                digest.update(chunk)
        found[name] = digest.hexdigest()
    for api, names in STACKS.items():
        if names == found.keys():
            return api, found
    raise ValueError("expected ARM64EC FEX, DXGI and either D3D11 or D3D12 with D3D12Core")


def mapped_stack(shell, pid, game, expected, *, linux=False):
    executable = r"[^/\\:\x00-\x1f]+" if linux else r"[^/\\\x00-\x1f]+\.exe"
    if pid <= 0 or not re.fullmatch(executable, game, re.I) or (linux and expected):
        raise ValueError("expected a positive game PID and the executable basename")

    def start_time():
        # Field 22 in /proc/pid/stat. The comm field can include spaces and parentheses.
        fields = shell(["cat", f"/proc/{pid}/stat"]).rpartition(") ")[2].split()
        if len(fields) < 20 or not fields[19].isdecimal():
            raise ValueError("cannot establish game process identity")
        return fields[19]

    started = start_time()
    mapped = {}
    matched_game = False
    for entry in shell(["cat", f"/proc/{pid}/maps"]).splitlines():
        fields = entry.split(maxsplit=5)
        if len(fields) != 6 or not fields[4].isdecimal() or int(fields[4]) == 0:
            continue
        path = fields[5]
        basename = path.rsplit("/", 1)[-1]
        name = basename.lower()
        # FEX can map the ELF text without host execute permissions.
        matched_game |= (basename == game if linux else name == game.lower()) and path.startswith("/")
        if name in expected:
            mapped.setdefault(name, set()).add((fields[4], path))
    if not matched_game:
        raise ValueError("game executable was not mapped by the selected process")
    for name, digest in expected.items():
        if len(mapped.get(name, ())) != 1:
            raise ValueError(f"missing or ambiguous game mapping for {name}")
        inode, path = next(iter(mapped[name]))
        # Only hash regular, app-private files with the same inode as the map.
        # Use an already-open fd so a replacement cannot swap the path between checks.
        script = """root=$(pwd -P) || exit 1
real=$(readlink -f "$1") || exit 1
case "$real" in "$root"/files/*) ;; *) exit 1 ;; esac
[ -f "$real" ] && exec 3<"$real" || exit 1
[ "$(stat -Lc %i /proc/self/fd/3)" = "$2" ] || exit 1
sha256sum <&3"""
        actual = shell(["sh", "-c", script, "lunet", path, inode]).split()
        if not actual or actual[0] != digest:
            raise ValueError(f"mapped {name} differs from the selected build")
    if start_time() != started:
        raise ValueError("game process changed during module sampling")
    return started


def lunet_layers(dump):
    layers = []
    for line in dump.splitlines():
        if "lunet" not in line.lower():
            continue
        # Newer SurfaceFlinger lists the layer inside a debug record. --latency
        # still takes the layer name, including its unique #ID.
        record = re.fullmatch(r"RequestedLayerState\{(.+#\d+)(?:\s+.*)?\}", line)
        layers.append(record[1] if record else line)
    return layers


def actual_present_times(dump):
    # FrameTracker columns are desiredPresentTime, actualPresentTime, frameReadyTime.
    timestamps = set()
    for line in dump.splitlines():
        fields = line.split()
        if len(fields) == 3 and all(field.isdecimal() for field in fields):
            actual = int(fields[1])
            if 0 < actual < 2**63 - 1:  # Zero means unused; INT64_MAX is a pending fence.
                timestamps.add(actual)
    return sorted(timestamps)


class PresentWindow:
    def __init__(self, baseline):
        self.cursor = baseline[-1] if baseline else None
        self.timestamps = []
        self.intervals_ms = []
        self.lost_windows = 0

    def observe(self, dump):
        observed = actual_present_times(dump)
        if not observed or (self.cursor is not None and observed[-1] <= self.cursor):
            return
        fresh = [stamp for stamp in observed if self.cursor is None or stamp > self.cursor]
        previous = self.timestamps[-1] if self.timestamps else None
        if self.cursor is not None and self.cursor not in observed:
            # The finite ring may have wrapped between queries. Never join across that gap.
            self.lost_windows += 1
            previous = None
        for stamp in fresh:
            if previous is not None:
                self.intervals_ms.append((stamp - previous) / 1_000_000)
            previous = stamp
        self.timestamps.extend(fresh)
        self.cursor = fresh[-1]

    def summary(self, elapsed_s, layer_exists):
        intervals = sorted(self.intervals_ms)
        valid = layer_exists and bool(intervals) and self.lost_windows == 0
        return {
            "valid": valid,
            "layer_present_at_end": layer_exists,
            "elapsed_s": round(elapsed_s, 3),
            "observed_presents": len(self.timestamps),
            "lost_ring_windows": self.lost_windows,
            "displayed_buffers_per_s": round(len(self.timestamps) / elapsed_s, 2) if valid else None,
            "p99_present_interval_ms": round(intervals[math.ceil(0.99 * len(intervals)) - 1], 3) if valid else None,
            "intervals_at_least_24ms": sum(v >= 24 for v in intervals) if valid else None,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--adb", default="adb")
    parser.add_argument("--serial", required=True)
    surface = parser.add_mutually_exclusive_group(required=True)
    surface.add_argument("--list", action="store_true", help="list Lunet layers and their exact names")
    surface.add_argument("--layer", help="exact name including the layer ID from --list")
    parser.add_argument("--seconds", type=float, default=30)
    parser.add_argument("--game-pid", type=int, help="Lunet Wine game process on a debuggable build")
    parser.add_argument("--game-exe", help="exact game executable basename")
    parser.add_argument("--stack-modules", type=Path, nargs="+", help="reference DLLs from the deployed components")
    parser.add_argument("--output", type=Path, help="create a new JSON evidence file including the raw timestamps")
    args = parser.parse_args()
    if not math.isfinite(args.seconds) or args.seconds <= 0:
        parser.error("--seconds must be positive and finite")
    if args.output and args.output.exists():
        parser.error("--output already exists")
    check_stack = any(v is not None for v in (args.game_pid, args.game_exe, args.stack_modules))
    if check_stack and (args.list or not (args.game_pid and args.game_exe and args.stack_modules)):
        parser.error("use --game-pid, --game-exe and --stack-modules together with --layer")

    def app_shell(command):
        try:
            return subprocess.run(
                [args.adb, "-s", args.serial, "shell", shlex.join(["run-as", "com.langame.lunet", *command])],
                check=True, capture_output=True, encoding="utf-8", timeout=20,
            ).stdout
        except (subprocess.SubprocessError, UnicodeError):
            raise ValueError("Lunet module check failed, verify run-as access and the game PID") from None

    def sf(*flags):
        command = shlex.join(["dumpsys", "SurfaceFlinger", *flags])
        return subprocess.run(
            [args.adb, "-s", args.serial, "shell", command], check=True, capture_output=True,
            encoding="utf-8", errors="replace", timeout=10,
        ).stdout

    layers = lunet_layers(sf("--list"))
    if args.list:
        print("\n".join(layers))
        return 0
    if args.layer not in layers:
        parser.error("the named Lunet layer is absent; use --list to find the current ID")

    if check_stack:
        api, references = stack_references(args.stack_modules)
        process = mapped_stack(app_shell, args.game_pid, args.game_exe, references)
    state = PresentWindow(actual_present_times(sf("--latency", args.layer)))
    start = time.monotonic()
    elapsed = 0
    while elapsed < args.seconds:
        time.sleep(min(0.35, args.seconds - elapsed))
        state.observe(sf("--latency", args.layer))
        elapsed = time.monotonic() - start
    result = {"layer": args.layer, **state.summary(elapsed, args.layer in lunet_layers(sf("--list")))}
    if check_stack:
        try:
            if process != mapped_stack(app_shell, args.game_pid, args.game_exe, references):
                raise ValueError("game process restarted during the capture")
            result["mapped_stack"] = {"api": api, "modules": references, "same_process_at_both_ends": True}
        except ValueError as error:
            result.update(valid=False, module_error=str(error))
    if args.output:
        with args.output.open("x", encoding="utf-8") as out:
            json.dump({**result, "actual_present_ns": state.timestamps}, out)
            out.write("\n")
    print(json.dumps(result))
    return 0 if result["valid"] else 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        sys.exit(str(exc))
