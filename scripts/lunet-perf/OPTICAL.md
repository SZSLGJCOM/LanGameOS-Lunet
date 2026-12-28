# Physical button to screen latency

`optical_latency.py` takes a high-speed video of two lights in the same frame.
One light is an LED synchronized to a controller's physical button contact.
The other is the center of the phone display showing the streamed response
target. The target turns bright on A down and black on release. The measured
interval starts at the LED's rising edge and ends when the phone turns bright.

## Windows target

On the Windows PC being streamed, use Python with Tk and run
`python -B response_target.py --slot 0` from this directory. Choose the XInput
slot of the streamed gamepad (0 to 3). Keep this full-screen window focused on
the streamed display. Release A after connecting. A valid idle target has
cyan, white, black, black and magenta tiles from left to right. Only the
middle tile turns white on A. Loss of focus or controller removes the tiles.
The count below the target records presses received by Windows. Escape exits.
The target polls XInput every 4 ms as scheduling allows. Windows polling,
drawing and capture are part of the measured path. No input is generated.

## Client measurement without a camera

Choose gamepad input in Lunet, then **画面设置 → 测量按键响应**. Keep other
controllers idle. Confirm the five tiles are visible before pressing A.
The client waits up to eight seconds for two neutral observations, then
samples for 30 seconds. Hold A until the middle turns white, release it and
wait for black before pressing again. Reopen picture settings to see results.
Check the PC's count against the number of presses. An input sent to another
window may affect that window. Stop sampling before switching applications.

This separate measurement starts just before Lunet submits an A press and
ends when a [PixelCopy](https://developer.android.com/reference/android/view/PixelCopy)
callback returns a matching video buffer. It samples only the stream surface
in memory. Readback and scheduling add overhead. The physical switch,
the controller's trip to the phone and panel scanout are outside this interval.
Missing or ambiguous responses, including responses over 500 ms, suppress
percentiles. At least five complete pairs are needed for the median and 20
for P95. Decoder replacement, disconnect or loss of the target cancels the run.
Run this separately from the camera test and the 15-second decoder check.

## Capture

1. Stream the Windows response target to the phone. Put the synchronized LED
   beside the phone and in the same camera scan row as the target center if
   practical. Keep the phone display, LED and camera fixed. Avoid glare,
   reflections and light spilling between regions.
2. Use a real high-speed mode, preferably 240 fps or faster. Lock exposure and
   focus if available. Use the original recording with no interpolation or
   edits. Check its capture rate and how the camera encodes slow motion.
3. Start with both regions dark. Press and hold A until the phone turns bright,
   release it and wait until both regions are dark. Leave at least half a
   second between presses for the default 250 ms response window. Count
   presses independently. End with both regions dark.
4. Keep runs separate by camera settings, target, controller, display refresh,
   host encoder, stream settings, client decoder and network path. Keep the
   original clip and settings locally for review. Aim for at least 20 pairs
   per run when interpreting P95.

## Analyze locally

Use Python 3.10 or later. Video decoding uses the optional Python package
`av` (PyAV). CSV analysis uses only the standard library. The script reads a
local file and writes JSON to stdout. It never contacts a device or uploads
the recording. From `scripts/lunet-perf` run, for example,

```sh
python -B optical_latency.py capture.mp4 --led 80,210,12,12 --screen 600,190,48,48 --expected-presses 30
```

Replace the example count and rectangles with the values for the recording.
Each rectangle is `x,y,width,height` in decoded pixels, measured from the
top left before player rotation or scaling. Choose disjoint regions entirely
inside the LED and the response target. Use one video track in MP4, MOV,
M4V, MKV, WebM or AVI. Audio is ignored.

The tool averages 8-bit grayscale pixels per rectangle. Two consecutive
frames at or below the low threshold arm a detector. Two consecutive frames
at or above the high threshold confirm a rise, timed at the first bright
frame. A new rise requires another dark interval. Both rectangles must be
dark for the first and last two frames. The defaults are `50,160` for both.
Check `led` and `screen` in the JSON for the observed ranges. For a dim LED,
for example, try `--led-levels 30,90`. Use `--screen-levels LOW,HIGH` to set
the display thresholds independently. Document and retain the same thresholds
across comparison runs.

Timing uses the actual frame presentation timestamps (PTS), relative to the
first decoded frame. For a 240 fps recording encoded as uniform 30 fps slow
motion, add `--slowdown 8`. For a file that keeps 240 fps timestamps, leave
the factor at 1. The program divides all PTS differences by this explicit
factor. Never use it to promote ordinary low-speed footage. Mixed-speed edits
cannot be analyzed with one factor. The corrected rate must average at least
119 Hz (allowing 120/1.001 fps), and every gap must be at most 9 ms to allow
for millisecond rounding at 120 fps. Missing, repeated or backward PTS fail.

For external measurements, give a UTF-8 `.csv` with one row per video frame
in presentation order. Use the header `pts_ms,led,screen` with the original
PTS in milliseconds and two brightness values in the range 0 to 255. Omit
both rectangles. The same timing, detection and validation rules apply.

```sh
python -B optical_latency.py brightness.csv --expected-presses 30
```

## Compare two recordings

Keep the camera, phone, controller, Windows target and network fixed. Use the
same resolution, refresh rate, codec, bitrate and display settings for both
systems. Record each combination separately, with the same independently
counted number of presses. Alternate the recording order across repeat runs
to check for drift. For example, when testing Lunet against Moonlight with
Sunshine, use local clips from those two sessions.

```sh
python -B optical_latency.py lunet.mp4 --baseline moonlight-sunshine.mp4 --led 80,210,12,12 --screen 600,190,48,48 --expected-presses 30
```

The command uses the same regions, thresholds, pairing window and slowdown
for both clips. Two CSV files also work without regions. It keeps both
reports but withholds deltas on incomplete runs, fewer than 20 counted
presses per clip or an effective camera rate mismatch over 1%. Negative
`candidate_minus_baseline` values mean lower observed latency for the
first clip. P50 and P95 compare the independent distributions. Bounds use
the corresponding ranks of the lower and upper sampling limits of each
recording. They cover camera sampling only. If zero is inside those bounds,
the observed ordering can change within that sampling uncertainty alone.
Repeated runs and matched settings are still needed to assess performance.

## Read the report

- Exit 0 means at least one pair and no unmatched or ambiguous edges.
  Each press must have exactly one response in its inclusive `--max-ms`
  window, and each response must have exactly one candidate press. Same-frame
  onsets are ambiguous. The script never chooses the nearest of several edges.
- Exit 1 retains the JSON and any individually valid `samples` for diagnosis.
  Check `unmatched_led`, `unmatched_screen`, the two edge counts and any
  mismatch with `--expected-presses`. Percentiles are withheld on incomplete
  runs to avoid bias from dropped responses. A missing pulse in both regions
  may escape detection without an independent count.
- Exit 2 indicates an input, decoding, sampling or configuration error. The
  diagnostic goes to stderr.
- Frame numbers start at zero. `p50_ms` and `p95_ms` use nearest rank over
  measured rising-edge differences. With fewer than 20 pairs P95 is the
  largest sample. `sampling` reports effective frequency and median and
  maximum frame intervals. Each pair includes the two frame numbers,
  corrected times and `sampling_bounds_ms`. The lower bound subtracts the
  LED onset frame time from the preceding screen frame time. The upper bound
  subtracts the preceding LED frame time from the screen onset frame time.

These bounds account only for sampling the two threshold crossings between
frames. They assume a single transition at each edge. LED synchronization,
exposure duration, rolling shutter, display scanout, pixel response, panel
flicker and the thresholds affect the measurement. The program cannot prove
that a camera captured every frame independently. It cannot separate input,
encoding, network, decoding and display delay, or establish game performance.

## Reproduce the signal tests

```sh
python -B -m unittest -v test_optical_latency test_response_target
```

With PyAV installed, the test generates a tiny lossless FFV1/MKV clip in a
temporary directory and calls the CLI. Its irregular timestamps place the
LED at 12 ms and the target at 39 ms. The expected measurement is 27 ms with
sampling bounds of 19 to 31 ms. The video test is skipped without PyAV.
These values describe synthetic input only.
