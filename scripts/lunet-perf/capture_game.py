#!/usr/bin/env python3
"""Read-only foreground Lunet game capture with optional session, thermal and discharge samples."""

import argparse
import json
import math
import re
import shlex
import subprocess
import sys
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from game_matrix import device_template, game_layer, summarize
from sample_present import PresentWindow, actual_present_times, lunet_layers, mapped_stack, stack_references


PACKAGE = "com.langame.lunet"
SERVICE = f"dumpsys activity service {PACKAGE}/.LinuxSessionService lunet-perf"
RUNTIME_STATE = f"run-as {PACKAGE} cat files/lunet-runtime-state"
CURRENT = "cat /sys/class/power_supply/battery/current_now"
SESSION_COUNTERS = ("frames", "guest_commits", "replaced")
COPY_PATHS = ("copy_direct", "copy_gpu_blit", "copy_cpu", "copy_unknown")
COUNTERS = (*SESSION_COUNTERS, "fg_late", "copy_total", *COPY_PATHS, "copy_synth")
RATES = ("fg_real_disp", "fg_synth_disp")
SAMPLE_INTERVAL_S = 2


def adb_reader(adb, serial):
    def read(command):
        try:
            result = subprocess.run([adb, "-s", serial, "shell", command], capture_output=True,
                                    encoding="utf-8", timeout=15)
        except (subprocess.SubprocessError, UnicodeError, OSError):
            return None
        if result.returncode or re.match(r"(?i)^\s*(permission denial|securityexception|can't find service)", result.stdout):
            return None
        return result.stdout.strip()
    return read


def battery_sample(dump, current):
    fields = dict(re.findall(r"(?m)^\s*([A-Za-z ]+):[ \t]*(\S+)", dump or ""))
    if "UPDATES STOPPED" in (dump or "").upper() or not fields:
        return {"power_state": "unknown"}
    sample = {}
    if re.fullmatch(r"-?\d+", fields.get("temperature", "")):
        sample["battery_temp_c"] = int(fields["temperature"]) / 10
    sources = [fields.get(key + " powered") for key in ("AC", "USB", "Wireless")]
    sources.append(fields.get("Dock powered", "false"))
    if "true" in sources or fields.get("status") in ("2", "5"):
        sample["power_state"] = "external_or_full"
    elif fields.get("status") == "3" and all(value == "false" for value in sources):
        sample["power_state"] = "discharging"
        voltage = fields.get("voltage", "")
        # Android reports battery voltage in mV and discharge current in negative microamps.
        if voltage.isdecimal() and int(voltage) > 0 and re.fullmatch(r"-[1-9]\d*", current or ""):
            sample.update(voltage_mv=int(voltage), current_ua=int(current),
                          discharge_w=round(-int(current) * int(voltage) / 1e9, 4))
    else:
        sample["power_state"] = "unknown"
    return sample


def thermal_sample(dump):
    result = {}
    status = re.search(r"(?im)^\s*Thermal Status:\s*([0-6])\s*$", dump or "")
    if status:
        result["thermal_status"] = int(status[1])
    # Exclude cached values, cooling devices and thresholds. HAL types 0/1 are CPU/GPU.
    current = re.split(r"(?i)Current temperatures from HAL:", dump or "")
    if len(current) == 1:
        return result
    for item in re.findall(r"\bTemperature\{([^}]+)\}", current[-1]):
        fields = dict(re.findall(r"\b(mValue|mType)\s*=\s*([^, ]+)", item))
        category = {"0": "cpu_temp_c", "1": "gpu_temp_c"}.get(fields.get("mType"))
        value = fields.get("mValue", "")
        if category and re.fullmatch(r"-?\d+(?:\.\d+)?", value):
            result[category] = max(result.get(category, -math.inf), float(value))
    return result


def counters(dump):
    rows = re.findall(r"(?m)^[ \t]*lunet-perf[ \t]+([^\r\n]+)", dump or "")
    if len(rows) != 1:
        return {}
    result = {}
    for token in rows[0].split():
        key, _, raw = token.partition("=")
        if key in result:
            return {}
        if key in (*COUNTERS, "handle") and re.fullmatch(r"[0-9]{1,20}", raw):
            result[key] = int(raw)
        elif key in RATES and re.fullmatch(r"[0-9]{1,6}\.[0-9]", raw):
            result[key] = float(raw)
        elif key in ("fg_active", "thermal_limited") and raw in ("0", "1"):
            result[key] = int(raw)
    return result if result.get("handle") else {}


def sensors(read):
    return {**thermal_sample(read("dumpsys thermalservice")),
            **battery_sample(read("dumpsys battery"), read(CURRENT))}


def layers(read):
    return [name for name in lunet_layers(read("dumpsys SurfaceFlinger --list") or "") if game_layer(name)]


def foreground(read):
    lines = read("dumpsys activity activities | grep -E 'topResumedActivity|mResumedActivity|ResumedActivity:'")
    if not lines:
        lines = read("dumpsys window windows | grep 'mCurrentFocus'")
    elif "topResumedActivity" in lines:
        lines = "\n".join(line for line in lines.splitlines() if "topResumedActivity" in line)
    return bool(lines and re.search(r"com\.langame\.lunet/(?:com\.langame\.lunet)?\.LinuxSessionActivity\b", lines))


def session(read):
    state = dict(line.split("=", 1) for line in (read(RUNTIME_STATE) or "").splitlines() if "=" in line)
    process = PACKAGE + ":runtime"
    if (state.get("process") == process and state.get("failed") == "false"
            and re.fullmatch(r"[1-9]\d*", state.get("pid", ""))
            and re.fullmatch(r"[1-9]\d*", state.get("handle", ""))
            and state["pid"] == read("pidof " + process)):
        return (state["pid"], int(state["handle"]), state.get("firstPresent") == "true")
    return None


def inspect(read):
    record = device_template(lambda command: read(command) or "", allow_partial=True)
    platform = {key: record["identity"][key] or None for key in ("device", "soc", "gpu", "android_build")}
    packages = read(f"pm list packages {PACKAGE}")
    if packages and not all(line.startswith("package:") for line in packages.splitlines()):
        packages = None
    installed = f"package:{PACKAGE}" in packages.splitlines() if packages is not None else None
    uid = read(f"run-as {PACKAGE} id -u") if installed else None
    live = session(read) if uid and uid.isdecimal() else None
    local = foreground(read)
    surfaces = layers(read)
    emulated = any(read(f"getprop ro.{key}.qemu") == "1" for key in ("kernel", "boot"))
    blocked = []
    if emulated:
        blocked.append("emulator")
    if installed is None:
        blocked.append("package_query_unavailable")
    elif not installed:
        blocked.append("app_not_installed")
    elif not uid or not uid.isdecimal():
        blocked.append("run_as_unavailable")
    elif not live:
        blocked.append("runtime_not_ready")
    elif not live[2]:
        blocked.append("no_first_present")
    if not local:
        blocked.append("local_foreground_unconfirmed")
    if not surfaces:
        blocked.append("no_local_layer")
    service = counters(read(SERVICE)) if live else {}
    if service and service.pop("handle") != live[1]:
        blocked.append("service_session_changed")
    report = {"platform": platform, "installed": installed, "run_as": bool(uid and uid.isdecimal()),
              "runtime_live": bool(live), "first_present": live[2] if live else None, "local_foreground": local,
              "candidate_layers": surfaces, "session_counters": service, "sensors": sensors(read),
              "blocked": blocked, "ready_for_pid_check": not blocked}
    return report, record, live, uid


def check_game(game):
    if not re.fullmatch(r'[^/\\:\x00-\x1f]+', game) or game in (".", ".."):
        raise ValueError("invalid_executable_basename")
    if re.search(r"(?i)vkcube|vulkaninfo|glmark|smoke|probe|benchmark|sample|example|d3d\d*cube|"
                 r"^(?:steam|steamwebhelper|explorer|wineboot|wineserver|services|cmd|notepad|launcher|demo|"
                 r"fexinterpreter|fexloader|wine|wine64|proot|bash|sh)(?:\.exe)?$", game):
        raise ValueError("probe_or_non_game")


def snapshot(read, live, uid, pid, start):
    if session(read) != live:
        raise ValueError("runtime_changed_or_missing")
    if not foreground(read):
        raise ValueError("local_foreground_lost")
    status = read(f"run-as {PACKAGE} cat /proc/{pid}/status") or ""
    owner = re.search(r"(?m)^Uid:\s*(\d+)\b", status)
    if not owner or owner[1] != uid:
        raise ValueError("game_process_unavailable_or_different_uid")
    rss = re.search(r"(?m)^VmRSS:\s*(\d+)\s+kB\b", status)
    service = counters(read(SERVICE))
    if service and service.pop("handle") != live[1]:
        raise ValueError("service_session_changed")
    sample = {"offset_s": round(time.monotonic() - start, 3), **service, **sensors(read)}
    if rss:
        sample["game_rss_mib"] = round(int(rss[1]) / 1024, 3)
    return sample


# Read smaps once outside the presentation window. Never send addresses or file names to the host.
IMAGE_MEMORY = r"""
/^[[:xdigit:]]+-[[:xdigit:]]+ / {
    maps++
    pe = ($6 == "/memfd:lunet-pe" && (NF == 6 || (NF == 7 && $7 == "(deleted)")))
    images += pe
    next
}
$3 != "kB" || $2 !~ /^[0-9]+$/ { next }
$1 == "Pss:" { total += $2; sampled++ }
pe && $1 == "Rss:" { rss += $2; resident++ }
pe && $1 == "Pss:" { pss += $2 }
pe && $1 == "Shared_Clean:" { shared += $2; clean++ }
pe && $1 == "Shared_Dirty:" { shared += $2; dirty++ }
END {
    if (maps && sampled == maps && resident == images && clean == images && dirty == images)
        printf "%d %d %d %d\n", total, rss, pss, shared
}
"""


def image_memory(read, pid):
    reply = read(shlex.join(["run-as", PACKAGE, "awk", IMAGE_MEMORY, f"/proc/{pid}/smaps"]))
    if not reply or not re.fullmatch(r"\d+ \d+ \d+ \d+", reply):
        return {}
    total, rss, pss, shared = map(int, reply.split())
    if pss > min(total, rss) or shared > rss:
        return {}
    return {"game_pss_end_mib": round(total / 1024, 3),
            "wine_image_rss_end_mib": round(rss / 1024, 3),
            "wine_image_pss_end_mib": round(pss / 1024, 3),
            "wine_image_shared_end_mib": round(shared / 1024, 3)}


def statistics(rows):
    result = {"samples": len(rows), "sample_span_s": round(rows[-1]["offset_s"] - rows[0]["offset_s"], 3)}
    for key in COUNTERS:
        values = [row.get(key) for row in rows]
        if None in values:
            continue
        if any(y < x for x, y in zip(values, values[1:])):
            raise ValueError("counter_reset")
        result[key + "_delta"] = values[-1] - values[0]
    # Count unknown producers in the denominator. Synthetic posts have no producer.
    if all(key + "_delta" in result for key in ("copy_total", *COPY_PATHS)):
        if any(row["copy_total"] != sum(row[key] for key in COPY_PATHS) for row in rows):
            raise ValueError("copy_counter_mismatch")
        if total := result["copy_total_delta"]:
            result["copy_direct_pct"] = round(100 * result["copy_direct_delta"] / total, 3)
    budgets = [row["thermal_limited"] for row in rows if "thermal_limited" in row]
    if budgets:
        result["thermal_budget_samples"] = len(budgets)
        result["thermal_limited_samples"] = sum(budgets)
    for key in ("cpu_temp_c", "gpu_temp_c", "game_rss_mib", "thermal_status", "discharge_w"):
        values = [row[key] for row in rows if key in row]
        result[key + "_samples"] = len(values)
        if values:
            result["peak_" + key] = max(values)
            if key == "discharge_w":
                result["mean_discharge_w"] = round(sum(values) / len(values), 4)
    return result


def wine_open_exe(shell, pid, game, digest):
    """Wine may copy PE sections into anonymous mappings while keeping the EXE open."""
    check_game(game)
    if (pid <= 0 or not game.lower().endswith(".exe") or len(game.encode()) > 15
            or not re.fullmatch(r"[0-9a-f]{64}", digest)):
        raise ValueError("expected untruncated Wine comm and lowercase executable SHA-256")

    # Check the process identity around the FD survey. Pin each candidate before
    # inspecting its canonical target and hashing it. Never return device paths.
    script = r"""set -eu
root=$(pwd -P)
p=/proc/$1
started() {
    row=$(cat "$p/stat")
    set -- ${row##*) }
    echo "${20}"
}
start=$(started)
[ "$(cat "$p/comm")" = "$2" ]
grep -q '/libarm64ecfex\.so$' "$p/maps"
for f in "$p"/fd/*; do
    target=$(readlink "$f") || continue
    [ "${target##*/}" = "$2" ] && [ -f "$f" ] || continue
    exec 3<"$f"
    real=$(readlink /proc/$$/fd/3)
    # Android can expose /data/data and /data/user/0 for the same private directory.
    case "$real" in */files/*) [ "${real%%/files/*}/files" -ef "$root/files" ] ;; *) exit 1 ;; esac
    [ "$real" = "$target" ] && [ -f /proc/$$/fd/3 ] || exit 1
    identity=$(stat -Lc %d:%i /proc/$$/fd/3)
    hash=$(sha256sum <&3)
    echo "$start $identity ${hash%% *}"
done
[ "$start" = "$(started)" ]"""
    proof = shell(["sh", "-c", script, "lunet", str(pid), game]).splitlines()
    if (not proof or len(set(proof)) != 1 or
            not re.fullmatch(r"[0-9]+ [0-9]+:[1-9][0-9]* " + digest, proof[0])):
        raise ValueError("missing, ambiguous or different Wine executable")
    return proof[0]


def capture(read, layer, seconds, pid, game, live, uid, stack, wine_sha256=None):
    def app_shell(command):
        result = read(shlex.join(["run-as", PACKAGE, *command]))
        if result is None:
            raise ValueError("process_read_failed")
        return result

    def latency():
        return read(shlex.join(["dumpsys", "SurfaceFlinger", "--latency", layer]))

    check_game(game)
    api, references = stack
    linux = not game.lower().endswith(".exe")
    if linux and references:
        raise ValueError("d3d_stack_requires_wine_executable")
    if wine_sha256 is not None and references:
        raise ValueError("open_executable_cannot_prove_mapped_stack")

    def identity():
        if wine_sha256 is not None:
            return wine_open_exe(app_shell, pid, game, wine_sha256)
        return mapped_stack(app_shell, pid, game, references, linux=linux)

    process = identity()
    start = time.monotonic()
    rows = [snapshot(read, live, uid, pid, start)]
    baseline = latency()
    display_available = bool(baseline and baseline.splitlines()[0].isdecimal())
    window = PresentWindow(actual_present_times(baseline or ""))
    began = time.monotonic()
    elapsed = 0
    errors = [] if display_available else ["layer_latency_unavailable"]
    game_verified = False
    # Keep slow sensor and /proc calls off the SurfaceFlinger ring polling path.
    with ThreadPoolExecutor(max_workers=1) as worker:
        pending = None
        due = began + SAMPLE_INTERVAL_S
        try:
            while elapsed < seconds:
                time.sleep(min(0.25 if display_available else SAMPLE_INTERVAL_S, seconds - elapsed))
                if display_available:
                    dump = latency()
                    if dump and dump.splitlines()[0].isdecimal():
                        window.observe(dump)
                    else:
                        display_available = False
                        errors.append("layer_latency_lost")
                now = time.monotonic()
                elapsed = now - began
                if pending and pending.done():
                    rows.append(pending.result())
                    pending = None
                if pending is None and due <= now < began + seconds:
                    pending = worker.submit(snapshot, read, live, uid, pid, start)
                    due = now + SAMPLE_INTERVAL_S
            if pending:
                rows.append(pending.result())
            rows.append(snapshot(read, live, uid, pid, start))
            memory = {} if linux else image_memory(read, pid)
            if identity() != process:
                raise ValueError("game_process_changed")
            game_verified = True
        except ValueError as exc:
            errors.append(str(exc))
    layer_exists = layer in layers(read)
    result = {"layer": layer, **window.summary(elapsed, layer_exists), "actual_present_ns": window.timestamps,
              "game_exe": game, "samples": rows, "frame_window_offset_s": round(began - start, 3),
              "errors": errors}
    if not layer_exists:
        errors.append("layer_disappeared")
    if window.lost_windows:
        errors.append("ring_overrun")
    if len(window.timestamps) < 2:
        errors.append("insufficient_new_presents")
    if game_verified:
        try:
            stats = statistics(rows)
            stats.update(memory)
            result["telemetry"] = stats
            if stats.get("guest_commits_delta") == 0 or stats.get("frames_delta") == 0:
                errors.append("no_new_guest_content_or_compositor_frames")
            if not errors:
                result["presentation"] = summarize(result)
            if references:
                result["mapped_stack"] = {"api": api, "modules": references, "same_process_at_both_ends": True}
            if wine_sha256 is not None:
                result["wine_open_exe"] = {"sha256": wine_sha256, "same_process_at_both_ends": True}
        except ValueError as exc:
            errors.append(str(exc))
    if errors:
        result.update(valid=False, displayed_buffers_per_s=None, p99_present_interval_ms=None,
                      intervals_at_least_24ms=None)
    return result


def x11_server(read, uid):
    pid = read("pidof Xwayland") or ""
    if not re.fullmatch(r"[1-9]\d*", pid):
        return None
    status = read(f"run-as {PACKAGE} cat /proc/{pid}/status") or ""
    owner = re.search(r"(?m)^Uid:\s*(\d+)\b", status)
    return pid if owner and owner[1] == uid else None


def run(args, read):
    report, record, live, uid = inspect(read)
    if args.inspect:
        return report, int(bool(report["blocked"]))
    if args.layer not in report["candidate_layers"]:
        report["blocked"].append("specified_layer_absent")
        report["ready_for_pid_check"] = False
    # The engineering X11 fixture has no takeover policy and never publishes a
    # first frame to LocalPlaySession. Only allow display diagnostics for its menu.
    menu_server = None
    if report["blocked"] == ["no_first_present"] and args.scene == "menu-demo" and args.game_exe == "openttd":
        menu_server = x11_server(read, uid)
    if report["blocked"] and not menu_server:
        return report, 1
    stack = stack_references(args.stack_modules) if args.stack_modules else (None, {})
    result = capture(read, args.layer, args.seconds, args.game_pid, args.game_exe, live, uid, stack,
                     args.wine_open_exe_sha256)
    if menu_server and x11_server(read, uid) != menu_server:
        raise ValueError("menu_display_server_changed")
    result["scene_kind"] = args.scene
    result["first_present"] = report["first_present"]
    stats = result.get("telemetry", {})
    record.update(run_id=uuid.uuid4().hex, sample="frames.json")
    record["identity"]["scene"] = args.scene if args.scene == "menu-demo" else ""
    record["telemetry"]["peak_rss_mib"] = stats.get("peak_game_rss_mib")
    peaks = [v for key, v in stats.items() if key in ("peak_cpu_temp_c", "peak_gpu_temp_c")]
    record["telemetry"]["peak_soc_temp_c"] = max(peaks, default=None)
    result["platform"] = report["platform"]
    result["evidence"] = ("invalid" if not result["valid"] else
                          "menu_display_only" if menu_server else
                          "display_and_session" if all(key + "_delta" in stats for key in SESSION_COUNTERS)
                          else "display_only_or_partial_counters")
    args.output.mkdir()
    for name, data in (("frames.json", result), ("record.json", record)):
        with (args.output / name).open("x", encoding="utf-8") as stream:
            json.dump(data, stream, allow_nan=False, indent=2)
            stream.write("\n")
    return {key: value for key, value in result.items() if key not in ("samples", "actual_present_ns")}, int(not result["valid"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--adb", default="adb")
    parser.add_argument("--serial", required=True)
    parser.add_argument("--inspect", action="store_true", help="check readiness and list exact local game layers")
    parser.add_argument("--layer")
    parser.add_argument("--seconds", type=float, default=30)
    parser.add_argument("--game-pid", type=int)
    parser.add_argument("--game-exe")
    parser.add_argument("--scene", choices=("gameplay", "menu-demo", "unclassified"), default="unclassified")
    proof = parser.add_mutually_exclusive_group()
    proof.add_argument("--stack-modules", type=Path, nargs="+")
    proof.add_argument("--wine-open-exe-sha256", help="verify an open ARM64EC Wine EXE by SHA-256, without DLL claims")
    parser.add_argument("--output", type=Path, help="create a new directory for frames.json and record.json")
    args = parser.parse_args()
    if args.inspect:
        if any((args.layer, args.game_pid, args.game_exe, args.stack_modules, args.wine_open_exe_sha256, args.output)):
            parser.error("--inspect takes only --adb and --serial")
    elif not (args.layer and args.game_pid and args.game_pid > 0 and args.game_exe and args.output
              and math.isfinite(args.seconds) and args.seconds > 0):
        parser.error("provide --layer, positive --game-pid, --game-exe, positive --seconds and --output")
    elif args.output.exists() or not args.output.parent.is_dir():
        parser.error("--output requires a new directory inside an existing parent")
    try:
        report, code = run(args, adb_reader(args.adb, args.serial))
    except ValueError as exc:
        report, code = {"blocked": [str(exc)]}, 1
    except OSError:
        report, code = {"blocked": ["local_file_error"]}, 1
    print(json.dumps(report, allow_nan=False, indent=2))
    return code


if __name__ == "__main__":
    sys.exit(main())
