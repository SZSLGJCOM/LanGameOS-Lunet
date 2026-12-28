# lunet-perf

Read-only device measurements for Lunet.

## Community compatibility library

Players export a game report in the Android game settings. Curators can aggregate
those files into a local SQLite database and create a per-game JSON collection.
The database stays local. Import only reports whose authors agreed to share
them. Check the device and version fields for personal details before import.
Curators can hand over individual JSON files or build a static site.

~~~sh
python compat_db.py reports.sqlite import one.json two.json
python compat_db.py reports.sqlite export steam 570 --output 570.json
python compat_db.py reports.sqlite export steam 570 --soc MT6983 --output 570-mt6983.json
python compat_db.py reports.sqlite site --output reviewed-site
~~~

The site command builds a new directory. It never uploads files or replaces
an existing directory. Keep the database and the input reports outside the
public document root. A site contains one collection per title at
`v1/<source>/<game>.json`. Steam uses the decimal AppID. Other platforms
use the 64-character lowercase hash in the export. The newest 32 distinct
reports per title include both successful and failed attempts. The build checks
the stored payload digests and the application schema before creating the site.
These checks cannot establish the identity of a contributor.

Serve the contents of the generated directory over HTTPS at a trusted domain.
Each file must return an HTTP 200 response with `Content-Type: application/json`
and uncompressed UTF-8 content no larger than 128 KiB. The client rejects
redirects and URLs containing credentials, queries or fragments. For example,
if the file is at `https://curator.example/games/v1/steam/570.json`, enter
`https://curator.example/games` as the base address. The example is illustrative.
There is no default community provider.

On Android, open the game's settings, choose **可玩配置与兼容性记录** and
**查询在线兼容库**. Check the complete target URL and confirm the request.
The site sees the platform, title identifier and network address. No save,
profile, system version or device model is submitted in the request. Successful
imports remember the last site address. Choose **忘记上次查询的站点** to clear
it. Opening a game or viewing saved records never triggers a lookup.

The app imports a single report or a collection under the matching game's
settings. Import validates the full collection before retaining up to 32
records. A player can inspect differences and explicitly apply a playable
profile. An unsuccessful run remains visible. Reports contain no caller-defined
environment or executable fields. Player ratings are independent of the
measured game matrix below.

## sample_present.py

Use `python sample_present.py --serial SERIAL --list` to find the foreground
game layer. Pass its exact name to
`python sample_present.py --serial SERIAL --layer "LAYER" --seconds 30 --output run.json`.
Run this host-side sampler as the regular ADB shell user. It reads the second
column of SurfaceFlinger's per-layer latency history and ignores pre-existing
records, pending fences and repeated timestamps. A replaced layer, missing
frames due to a ring overrun, or fewer than two new presents invalidates the run.
The JSON keeps the Android timestamps for inspection. The rate counts displayed
buffers including any generated frames. Record the game, scene, render settings
and frame generation setting separately for comparisons.

## compare_present.py

Compare displayed buffers across three Android builds on the same physical
device. Use `lunet` for debuggable com.langame.lunet 0.0.1 (11), `droiddeck`
for com.droiddeck.launcher 0.9.0 (23), and `gamehub` for com.xiaoji.egggame
6.3.2 (143). This tool reads public ADB diagnostics without launching apps,
changing settings, or inspecting other apps' private files.

Create a case outside the repository. Keep its generated batch ID. Enter
`game_id`, `game_build`, `scene`, `api`, integer render dimensions `width`
and `height`, and `quality` including the preset, scaling, frame limit and
panel refresh rate. Set `frame_generation` to `off` for the baseline. For
an `on` comparison use a separate batch and include the mode in `quality`.
The observer must check these values in all three apps. Start the same
local game through each app's normal UI, enter the same gameplay sequence
and inspect the foreground game surface just before each capture.

Capture hashes the installed base and split APKs before and after timing. An
unreadable APK leaves the run usable for diagnostics only. Changed hashes
invalidate a comparison even when the package version stays the same.
The display report includes the reciprocal mean of the slowest 1% of display
intervals and the buffer rate change between the first and last ten minutes.
Negative change means fewer buffers per second near the end. With verified
APKs, frame generation off and at least three independent runs per group,
`display_targets` checks 95% of the fastest competing buffer rate and at
most 110% of the shortest competing P99 interval separately for each cache
state. Those checks do not certify gameplay FPS, power use or input latency.

~~~sh
python -B compare_present.py template --output OUT/case.json
python -B compare_present.py inspect --serial SERIAL --client lunet
python -B compare_present.py capture --serial SERIAL --client lunet --case OUT/case.json --cache cold --layer "EXACT_LAYER" --output OUT/lunet-cold-1.json
python -B compare_present.py report OUT/lunet-cold-1.json OUT/droiddeck-cold-1.json OUT/gamehub-cold-1.json --observer ALIAS --confirm-local-gameplay --output OUT/partial.json
python -B -m unittest test_compare_present test_game_matrix test_sample_present
~~~

Repeat inspect and capture for each client and cache state with a fresh
output filename. Use the same USB ADB target, boot, app installations, power
mode and cooling conditions throughout. Record a cold run after a fresh app
start and a warm run after revisiting the same scene with cached resources.
Rotate client order. Keep initial temperatures comparable. Avoid clearing
player data. The batch binds the hardware profile and a batch-specific digest
of the selected ADB target. The raw serial stays out of the output.

The sampler checks installed package and version at both ends, then requires
the same foreground activity and SurfaceView throughout periodic checks.
Lunet direct scanout needs an explicit parent ID linking it to the local
activity's SurfaceView. Missing ownership or latency data, a changed window,
more than five seconds between checks, lost ring history or a full minute
without a present invalidates the run. Leave the default 1,805 seconds to
cover at least 1,800 seconds between first and last displayed buffers.

Pass all captures together to `report`. Confirm local gameplay only after
witnessing every run on the device. Menus, probes, streaming and unattended
videos are excluded. The game, scene, rendering conditions, cache state and
continuity of gameplay require human observation. The tool rejects reused or
overlapping windows and mismatched cases. It recalculates rates and interval
percentiles from raw timestamps and reports medians by client and cache.
The three-file example writes a partial report and exits 1. A complete set
requires at least three separate cold and three warm windows per client,
18 runs in total. Counts include generated frames. A complete report measures
display presentation only. It cannot establish game engine FPS, input latency,
game compatibility or gameplay acceptance. Use the separate Lunet game matrix
for its session and gameplay evidence.

## capture_game.py

Use this host-side tool with an already running local Linux or Wine game in
a debuggable Lunet build. It does not start the app, touch saves, clear frame
history, install files, enable global tracing or write to the device. Pick the
game PID, its exact executable basename and one current local display layer.
Keep each output directory outside the source tree. For a menu demonstration
and a separate gameplay run, use

~~~sh
python capture_game.py --serial SERIAL --inspect
python capture_game.py --serial SERIAL --game-pid PID --game-exe openttd --scene menu-demo --layer "LAYER" --seconds 30 --output NEW_MENU_DIR
python capture_game.py --serial SERIAL --game-pid PID --game-exe Game.exe --scene gameplay --layer "LAYER" --seconds 1805 --output NEW_GAME_DIR
python -B -m unittest test_capture_game test_game_matrix test_sample_present
~~~

The inspection reports public platform facts, including the reported SoC or
board platform, and distinguishes missing packages, unavailable run-as,
stale runtime state, missing first present and an unconfirmed foreground
activity. A ready inspection still requires a PID check. The capture verifies
the app UID, the file-backed game mapping and the same process start time
at both ends. Linux basenames are case sensitive. Optional --stack-modules
uses the Wine validation below. Mappings cannot prove a particular game scene,
translator or API use. No serial, PID, runtime handle or process path is saved.

Some ARM64EC Wine games keep the EXE open while loading its sections into
anonymous memory. If the normal mapping check fails on such a build, obtain
the SHA-256 of the installed EXE separately. Pass its lowercase digest as
`--wine-open-exe-sha256 HEX` with the exact basename and PID. This mode
requires an untruncated process name (at most 15 UTF-8 bytes), the FEX Unix
library mapping, and an open file under Lunet's private files directory.
Both ends must agree on start time, file device, inode and digest. The
`wine_open_exe` result identifies the process for display diagnostics only.
It cannot be combined with `--stack-modules` or satisfy a mapped DLL check.

Each new output directory contains frames.json and a draft record.json.
The first keeps raw presentation times, periodic samples with monotonic
offsets and any invalidation reasons. The second leaves observer, source,
cache, driver and gameplay judgments for manual verification. Menu demos
and the default unclassified scene remain excluded by game_matrix.py.
A successful capture only means that the presentation window was usable.

When sampling a game menu, select the menu scene and confirm which screen is
visible before capture. A menu sample measures idle or menu rendering only.

X11 fixtures lack the normal first-frame handover. If the sole inspection
blocker is `no_first_present`, only an `openttd` menu capture can proceed,
with the same Lunet-owned Xwayland process present at both ends. Such data
is labeled `menu_display_only` and retains `first_present: false`. The
gameplay gate remains unchanged.

SurfaceFlinger measures displayed buffers, including generated frames.
The optional Lunet service counters bracket that window. Their deltas count
compositor copies or host-export posts (frames), guest buffer submissions (guest_commits), mailbox
replacements before presentation (replaced) and late synthetic drops (fg_late).
The fg_real_disp and fg_synth_disp fields are sampled rates in FPS. None of
these values establishes engine FPS or a total count of lost game frames.
For real source frames, `copy_direct_pct` is the increase in direct posts
divided by the increase in all classified and unknown posts. The denominator
includes GPU blits, CPU copies and unknown producer paths. Synthesized frames
are counted separately in `copy_synth_delta`. A missing path counter or a
window without source frames leaves the percentage absent. A direct post
does not establish end-to-end zero copy. `thermal_limited_samples` counts
constrained samples out of `thermal_budget_samples`, not seconds.

Unavailable counters stay missing. A changed session, lost layer, process
restart, ring overrun or counter reset invalidates a capture. When the layer
exists but its latency history is restricted, the sampler retains independent
sensor readings and session counts and exits with code 1.

The sampler tracks game-process RSS, thermal status and current CPU/GPU
temperatures when exposed by Android. Battery temperature stays separate.
Estimated whole-device discharge watts require an unplugged, discharging
battery, positive millivolts and negative microamps. USB power, ambiguous
polarity and restricted reads leave the value absent. The mean covers only
the reported discharge samples. Missing values never count as zero.

For Wine runs, the sampler reads `/proc/<pid>/smaps` once after frame polling
and before the final process identity check. `game_pss_end_mib` is the game's
proportional share of resident memory. The `wine_image_*_end_mib` metrics cover
only Wine's `lunet-pe` mappings. `rss` counts resident pages, `pss` apportions
them, and `shared` sums the kernel's shared clean and dirty counts. These
figures describe one process at one instant. They do not measure bytes saved
across all Wine processes. Compare equivalent scenes with and without
`WINE_LUNET_SHARE_IMAGES=0`. Missing `awk` or restricted `smaps` reads leave
the fields absent. A successful scan with no such mappings reports zero for
the image fields.

## Stream response

[Windows target, client sampling and optical analysis](OPTICAL.md) describes
two separate timing intervals and how to verify the button and display edges.

## game_matrix.py

Create one blank observation record per physical-device run. Keep captures and
records outside the source tree. Launch a real, legally obtained game through
the ordinary local UI. Use the same game build, scene and render settings for
the full 30-minute foreground window. Leave extra time around the measurement
so the first and last observed presents span at least 1,800 seconds. A full
minute without a displayed frame leaves a gap in the observation and the
script marks the evidence incomplete.

~~~sh
python game_matrix.py --template --output cold-1.json
python sample_present.py --serial SERIAL --layer "LAYER" --seconds 1805 --output frames-cold-1.json
python game_matrix.py cold-1.json warm-1.json --output matrix.json
python -B -m unittest test_game_matrix test_sample_present
~~~

Add --serial SERIAL to --template to pre-fill the hardware model, SoC,
Android build, kernel version and system GPU name via ADB. It does not
launch the app or record a serial. Verify the active guest driver separately.

For the ARM64EC FEX test matrix, supply the Wine game PID, the game's actual
executable name and the exact DLLs from the tested build. Use a debuggable
Lunet build that permits run-as and file-backed module inspection. Sample
after entering gameplay. For a DXVK D3D11 run, use

~~~sh
python sample_present.py --serial SERIAL --layer "LAYER" --seconds 1805 --output frames-cold-1.json --game-pid PID --game-exe "Game.exe" --stack-modules libarm64ecfex.dll dxgi.dll d3d11.dll
python game_matrix.py --require-stack cold-1.json --output matrix-d3d11.json
~~~

For VKD3D-Proton D3D12, replace d3d11.dll with d3d12.dll and d3d12core.dll.
Enter D3D11 or D3D12 in the API field and fex in the translator field.
The sampler checks the game executable and the module file mappings in the
same process before and after the frame window. It compares the mapped files'
inodes and SHA-256 values with the reference binaries. A restarted process,
ambiguous path, missing mapping or hash mismatch cannot qualify. Anonymous
Wine mappings and restricted devices may prevent a check. The matrix keeps
different module hashes separate. Mappings establish module presence only.
API calls, gameplay quality and the provenance of the reference files still
need independent verification. No process addresses or file paths are kept.

Complete the blank record before generating the matrix. Use a unique run ID,
an observer alias and the adjacent capture filename in "sample". Set "source"
to "physical-local-game-ui" only when witnessed. A stream, store page, smoke
test, probe or emulator never counts as local gameplay. Enter "cold" or "warm"
in "cache". Fill every identity field with observed text, including the actual
translator ("fex", "box64" or "native"), its version, Wine/DXVK/VKD3D versions
where used, driver, guest, game architecture, frame generation and kernel
interface ("KGSL", "JM" or "CSF"). Keep device and Android build identifiers
consistent across runs. Avoid personal identifiers, credentials and save data.

Each observation needs an outcome ("pass", "fail" or "unobserved") and a note
describing what happened. Verify controller disconnect and reconnect, text
input, background return, clean exit and save reload after restarting alongside
the gameplay, picture and audio checks. Perform disruptive checks outside the
continuous foreground sample. Leave unavailable telemetry null. Never substitute
battery temperature for SoC temperature or infer zero audio underruns from silence.

The output preserves file digests, observations and missing evidence. Frame
percentiles and slow intervals are recalculated from raw displayed timestamps.
An "observed" row combines human testimony with a valid presentation window.
The script cannot authenticate hardware or certify gameplay on its own.
"three_cold_and_warm" requires three distinct observed windows in each cache
state for an identical configuration. Failures remain visible. An incomplete,
failed or excluded run returns exit code 1 after writing the report. Invalid
records or reused captures stop generation. Existing files are never replaced.

## sample-idle.sh

Snapshots libproot / Steam / `CSteamController` around an idle window: `status`
(including `Seccomp`), per-thread `wchan`/`syscall`/context switches, a short
syscall series on the controller thread, optional `/proc/<tid>/mem` pathname
reads for aarch64 `faccessat` (48) and `openat` (56), plus a guest device listing
and inotify `fdinfo`.

This replaces the 1510 helper that wrote a header-only `ctx-switches.txt`
because it treated Android `ps -A` column 1 (`USER`, value `u0_a286`) as a pid,
and that missed `CSteamControlle` when matching the untruncated name.

### Push and run (K50, no USB-debugging “security settings” / no input injection)

From the package data directory, `files/` is already the app’s files dir.
`run-as` cwd is `/data/data/com.langame.lunet`.

```sh
# On the development machine (example serial omitted):
adb push scripts/lunet-perf/sample-idle.sh /sdcard/Download/sample-idle.sh
# Copy into the app-writable tree. Do not leave the script in /data/local/tmp
# as the output dir; the sampler refuses that prefix.
adb shell "run-as com.langame.lunet sh -c 'mkdir -p files/tmp/evidence && cat > files/tmp/evidence/sample-idle.sh'" \
  < scripts/lunet-perf/sample-idle.sh

# Prefer a one-shot pipe if the host `adb` can feed stdin to run-as:
#   cat scripts/lunet-perf/sample-idle.sh | adb shell run-as com.langame.lunet \
#     sh -c 'mkdir -p files/tmp/evidence && cat > files/tmp/evidence/sample-idle.sh && chmod 755 files/tmp/evidence/sample-idle.sh'

adb shell run-as com.langame.lunet chmod 755 files/tmp/evidence/sample-idle.sh

# Steam UI already up and idle. Window 30s, syscall series 15s, 50ms interval:
adb shell run-as com.langame.lunet sh files/tmp/evidence/sample-idle.sh 30 files/tmp/evidence/idle-run 15 0.05
```

If `adb push` to `/sdcard` works but `run-as` cannot read it, pipe the script
on stdin as above (same pattern as `scripts/lunet-panvk/bench/k50_sample.sh`).

### Pull results

```sh
adb exec-out run-as com.langame.lunet tar cf - files/tmp/evidence/idle-run \
  > idle-run.tar
# or, after mkdir on the host:
adb shell run-as com.langame.lunet cat files/tmp/evidence/idle-run/summary.txt
```

Do not use `/data/local/tmp` as the destination on device. `tar cf -` through
`run-as` was the reliable pull path on 1633.

### Local checks (no device)

```sh
dash -n scripts/lunet-perf/sample-idle.sh
dash -n scripts/lunet-perf/test-sample-idle.sh
dash scripts/lunet-perf/test-sample-idle.sh
```

The functional test builds a fake `/proc` from the 1633 shapes; it does not
talk to a phone.
