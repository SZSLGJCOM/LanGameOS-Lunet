#!/usr/bin/env python3
"""Measure press LED to display light from one high-speed recording or a PTS/brightness CSV."""
import argparse
from bisect import bisect_left, bisect_right
import csv
from dataclasses import dataclass
import json
import math
from pathlib import Path
import statistics
import sys


# Allow time bases rounded to milliseconds and the usual 120/1.001 frame rate.
MIN_HZ = 119
MAX_INTERVAL_MS = 9
FORMATS = {".mp4": "mov", ".mov": "mov", ".m4v": "mov", ".mkv": "matroska",
           ".webm": "matroska", ".avi": "avi"}


def csv_frames(path):
    with path.open(encoding="utf-8-sig", newline="") as stream:
        rows = csv.reader(stream, strict=True)
        if next(rows, None) != ["pts_ms", "led", "screen"]:
            raise ValueError("CSV needs the header pts_ms,led,screen")
        for row in rows:
            if len(row) != 3:
                raise ValueError(f"expected three fields on CSV line {rows.line_num}")
            yield tuple(map(float, row))


def regions(width, height, led, screen):
    for x, y, w, h in (led, screen):
        if min(x, y) < 0 or min(w, h) <= 0 or x + w > width or y + h > height:
            raise ValueError(f"ROI outside the decoded {width}x{height} image")
    x, y, w, h = led
    u, v, a, b = screen
    if x < u + a and u < x + w and y < v + b and v < y + h:
        raise ValueError("LED and screen ROIs must not overlap")


def brightness(plane, rect):
    x, y, width, height = rect
    pixels = memoryview(plane)
    total = 0
    for row in range(y, y + height):
        start = row * plane.line_size + x
        total += sum(pixels[start:start + width])
    return total / (width * height)


def video_frames(path, led, screen):
    try:
        import av
    except ImportError:
        raise ValueError("video analysis needs PyAV (av), or supply a brightness CSV") from None
    # Pass an already-open file, restrict demuxers and forbid secondary protocol opens.
    try:
        with path.open("rb") as file, av.open(file, mode="r", format=FORMATS[path.suffix.lower()],
                                              options={"protocol_whitelist": "none"}) as video:
            if len(video.streams.video) != 1:
                raise ValueError("expected exactly one video stream")
            stream = video.streams.video[0]
            stream.thread_count = 2
            size = None
            for frame in video.decode(stream):
                if frame.pts is None or frame.time_base is None or frame.time_base <= 0 or frame.is_corrupt:
                    raise ValueError("corrupt frame or missing presentation timestamp")
                if size is None:
                    size = (frame.width, frame.height)
                    regions(*size, led, screen)
                elif size != (frame.width, frame.height):
                    raise ValueError("frame size changed during recording")
                gray = frame.reformat(format="gray")
                plane = gray.planes[0]
                yield frame.pts * frame.time_base * 1000, brightness(plane, led), brightness(plane, screen)
    except av.error.FFmpegError as error:
        raise ValueError(f"video decode failed ({type(error).__name__})") from None


@dataclass(frozen=True)
class Edge:
    frame: int
    ms: float
    previous_ms: float


class Detector:
    """Two dark frames arm the detector. Confirm the first bright frame with a second."""
    def __init__(self, levels):
        self.low, self.high = levels
        if not 0 <= self.low < self.high <= 255:
            raise ValueError("brightness thresholds must satisfy 0 <= low < high <= 255")
        self.armed = False
        self.dark = 0
        self.pending = None
        self.edges = []
        self.minimum = 255
        self.maximum = 0

    def observe(self, value, index, ms, previous):
        if not 0 <= value <= 255:
            raise ValueError(f"brightness outside 0..255 at frame {index}")
        if index < 2 and value > self.low:
            raise ValueError("start the recording with both regions dark")
        self.minimum = min(self.minimum, value)
        self.maximum = max(self.maximum, value)
        self.dark = self.dark + 1 if value <= self.low else 0
        if self.dark >= 2:
            self.armed = True
        if self.armed and value >= self.high:
            if self.pending is None:
                self.pending = Edge(index, ms, previous)
                return
            self.edges.append(self.pending)
            self.armed = False
        self.pending = None

    def summary(self):
        return {"low": self.low, "high": self.high, "minimum": round(self.minimum, 2),
                "maximum": round(self.maximum, 2), "rising_edges": len(self.edges)}


def pair(led, screen, max_ms):
    # Count compatible edges in both directions. Never pick the nearest edge in
    # a burst or reuse a response for two presses, even when an event is missing.
    starts = [edge.ms for edge in led]
    ends = [ms + max_ms for ms in starts]
    times = [edge.ms for edge in screen]
    windows = [(bisect_left(times, start), bisect_right(times, end)) for start, end in zip(starts, ends)]
    reverse = [(bisect_left(ends, ms), bisect_right(starts, ms)) for ms in times]
    matched_led, matched_screen = set(), set()
    samples = []
    for i, (j, stop) in enumerate(windows):
        if stop - j != 1 or reverse[j] != (i, i + 1) or led[i].frame == screen[j].frame:
            continue
        press, response = led[i], screen[j]
        matched_led.add(i)
        matched_screen.add(j)
        samples.append({"led_frame": press.frame, "screen_frame": response.frame,
                        "led_ms": round(press.ms, 4), "screen_ms": round(response.ms, 4),
                        "latency_ms": round(response.ms - press.ms, 4),
                        "sampling_bounds_ms": [round(response.previous_ms - press.ms, 4),
                                               round(response.ms - press.previous_ms, 4)]})

    def unmatched(edges, spans, matched):
        return [{"frame": edge.frame, "ms": round(edge.ms, 4), "candidates": end - start,
                 "reason": "missing" if start == end else "ambiguous"}
                for i, (edge, (start, end)) in enumerate(zip(edges, spans)) if i not in matched]

    return samples, unmatched(led, windows, matched_led), unmatched(screen, reverse, matched_screen)


def analyze(frames, *, slowdown=1, max_ms=250, led_levels=(50, 160), screen_levels=(50, 160),
            expected_presses=None):
    if not math.isfinite(slowdown) or slowdown < 1 or not math.isfinite(max_ms) or max_ms <= 0:
        raise ValueError("expected a finite slowdown >= 1 and a positive finite pairing window")
    if expected_presses is not None and expected_presses <= 0:
        raise ValueError("expected press count must be positive")
    led, screen = Detector(led_levels), Detector(screen_levels)
    intervals = []
    previous = 0.0
    for index, (pts, light, target) in enumerate(frames):
        if index == 0:
            origin = pts
        ms = float(pts - origin) / slowdown
        if not math.isfinite(ms) or (index and ms <= previous):
            raise ValueError(f"missing or non-increasing PTS at frame {index}")
        if index:
            gap = ms - previous
            if gap > MAX_INTERVAL_MS + 1e-9:
                raise ValueError(f"sampling gap over {MAX_INTERVAL_MS} ms at frame {index}")
            intervals.append(gap)
        led.observe(light, index, ms, previous)
        screen.observe(target, index, ms, previous)
        previous = ms
    if len(intervals) < 5:
        raise ValueError("recording too short for a complete pulse")
    rate = 1000 * len(intervals) / previous
    if not math.isfinite(rate) or rate < MIN_HZ:
        raise ValueError("sampling rate too low, use at least 120 fps")
    if min(led.dark, screen.dark) < 2:
        raise ValueError("end the recording with both regions dark")
    samples, missing_led, missing_screen = pair(led.edges, screen.edges, max_ms)
    valid = bool(samples) and not missing_led and not missing_screen
    delays = sorted(s["latency_ms"] for s in samples)
    limits = [
        "PTS spacing cannot verify sensor rate, duplicated images or the supplied slowdown.",
        "Bounds cover frame sampling only. LED synchronization, exposure, rolling shutter, "
        "scanout, display response and brightness thresholds affect the result.",
        "LED-to-light measures the full observed path and cannot isolate individual processing stages.",
    ]
    if expected_presses is not None and len(led.edges) != expected_presses:
        valid = False
        limits.append("Detected LED count differs from the independently counted presses.")
    if not valid:
        limits.append("No complete unambiguous set of presses. Percentiles withheld.")
    elif len(samples) < 20:
        limits.append("Fewer than 20 pairs. The nearest-rank P95 is the largest sample.")
    return {
        "format": "lunet-optical-latency-1", "valid": valid, "max_ms": max_ms, "expected_presses": expected_presses,
        "sampling": {"frames": len(intervals) + 1, "slowdown": slowdown, "duration_ms": round(previous, 4),
                     "effective_hz": round(rate, 3), "median_frame_ms": round(statistics.median(intervals), 4),
                     "max_frame_ms": round(max(intervals), 4)},
        "led": led.summary(), "screen": screen.summary(), "samples": samples,
        "unmatched_led": missing_led, "unmatched_screen": missing_screen,
        "p50_ms": delays[math.ceil(len(delays) * .50) - 1] if valid else None,
        "p95_ms": delays[math.ceil(len(delays) * .95) - 1] if valid else None,
        "limitations": limits,
    }


def integers(value, count):
    try:
        fields = tuple(map(int, value.split(",")))
    except ValueError:
        fields = ()
    if len(fields) != count:
        raise argparse.ArgumentTypeError(f"expected {count} comma-separated integers")
    return fields


def read_capture(path, args):
    if not path.is_file():
        raise ValueError("expected a local recording file")
    suffix = path.suffix.lower()
    if suffix == ".csv":
        if args.led or args.screen:
            raise ValueError("CSV already contains mean brightness, omit both ROIs")
        frames = csv_frames(path)
    elif suffix in FORMATS and args.led and args.screen:
        frames = video_frames(path, args.led, args.screen)
    else:
        raise ValueError("expected CSV or a supported video with --led and --screen")
    result = analyze(frames, slowdown=args.slowdown, max_ms=args.max_ms,
                     led_levels=args.led_levels, screen_levels=args.screen_levels,
                     expected_presses=args.expected_presses)
    result["input"] = {"type": suffix[1:], "led_roi": args.led, "screen_roi": args.screen}
    return result


def compare(candidate, baseline):
    """Compare two independently recorded runs. Never pair trials by ordinal."""
    reasons = []
    for name, run in (("candidate", candidate), ("baseline", baseline)):
        if not run["valid"]:
            reasons.append(name + ": missing or ambiguous responses")
        if not run["expected_presses"] or run["expected_presses"] < 20:
            reasons.append(name + ": independently count at least 20 presses")
    rates = [run["sampling"]["effective_hz"] for run in (candidate, baseline)]
    if max(rates) > min(rates) * 1.01:
        reasons.append("effective sampling rates differ by more than 1%")
    differences = {}
    if not reasons:
        for label, q in (("p50", .50), ("p95", .95)):
            def bounds(run):
                # Sampling uncertainty can change which sample has this rank.
                samples = run["samples"]
                index = math.ceil(len(samples) * q) - 1
                return [sorted(row["sampling_bounds_ms"][i] for row in samples)[index] for i in (0, 1)]

            low, high = bounds(candidate)
            base_low, base_high = bounds(baseline)
            key = label + "_ms"
            differences[label] = {
                "delta_ms": round(candidate[key] - baseline[key], 4),
                "sampling_bounds_ms": [round(low - base_high, 4), round(high - base_low, 4)],
            }
    return {
        "format": "lunet-optical-comparison-1", "valid": not reasons, "blocked": reasons,
        "candidate_minus_baseline": differences or None, "candidate": candidate, "baseline": baseline,
        "limitations": [
            "Negative deltas indicate lower observed candidate latency. Sampling bounds are not confidence intervals.",
            "Confirm the same target, input device, panel, camera, network and stream settings separately.",
        ],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("capture", type=Path, help="local MP4, MOV, M4V, MKV, WebM, AVI or CSV")
    parser.add_argument("--baseline", type=Path, help="compare a separate recording using the same settings and press count")
    parser.add_argument("--led", type=lambda s: integers(s, 4), metavar="X,Y,W,H")
    parser.add_argument("--screen", type=lambda s: integers(s, 4), metavar="X,Y,W,H")
    parser.add_argument("--led-levels", type=lambda s: integers(s, 2), metavar="LOW,HIGH", default=(50, 160))
    parser.add_argument("--screen-levels", type=lambda s: integers(s, 2), metavar="LOW,HIGH", default=(50, 160))
    parser.add_argument("--slowdown", type=float, default=1, help="constant playback stretch, e.g. 8 for 240 to 30 fps")
    parser.add_argument("--max-ms", type=float, default=250, help="maximum press-to-response interval in ms")
    parser.add_argument("--expected-presses", type=int, help="reject a mismatch with a manual press count")
    args = parser.parse_args()
    try:
        if args.baseline and args.capture.samefile(args.baseline):
            raise ValueError("supply two distinct recordings")
        result = read_capture(args.capture, args)
        if args.baseline:
            result = compare(result, read_capture(args.baseline, args))
    except (OSError, ValueError, csv.Error) as error:
        parser.error(str(error))
    print(json.dumps(result, indent=2, allow_nan=False))
    return 0 if result["valid"] else 1


if __name__ == "__main__":
    sys.exit(main())
