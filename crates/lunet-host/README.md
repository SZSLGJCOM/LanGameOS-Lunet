# Lunet Host

Lunet Host streams a Windows desktop or game to a paired phone. The PC captures the selected
display, encodes video and audio, and receives input. You can keep the host in the system tray
or run it in a console. No Lunet account is required.

## Build on Windows

Use the Rust MSVC toolchain pinned in `rust-toolchain.toml`, Visual Studio C++ Build Tools
with the Windows SDK, CMake and Ninja. For the Tauri window, install Node.js 26 with npm
and the Microsoft Edge WebView2 Evergreen Runtime.

Start in the source root. Build the frontend first, then choose the Cargo commands for your
workspace. Check that each command succeeded before continuing.

```powershell
Push-Location .\crates\lunet-host-ui\ui
npm.cmd ci
npm.cmd test
npm.cmd run build
Pop-Location
```

**Windows release.** Test the streaming packages and build both Host applications.

```powershell
cargo test --locked -p lunet-host -p lunet-host-ui -p lunet-stream-protocol -p lunet-stream-transport
cargo build --locked --release -p lunet-host -p lunet-host-ui
```

**Full development checkout.** Use the local wrapper from the repository root.

```powershell
powershell -File scripts\lunet-cargo.ps1 test --locked -p lunet-host -p lunet-host-ui -p lunet-stream-protocol -p lunet-stream-transport
powershell -File scripts\lunet-cargo.ps1 build --locked -p lunet-host -p lunet-host-ui
```

Keep the three executables together. The default output directory is `target\release` for
the release build and `target\debug` for the development build. `CARGO_TARGET_DIR` can
change the output root. Stop the host and close the window before replacing executables.

| Executable | Responsibility |
| --- | --- |
| `lunet-host.exe` | Console commands, streaming, device trust, the system tray and native dialogs |
| `lunet-hostw.exe` | Runs the adjacent host without opening a console at Windows sign-in |
| `lunet-host-ui.exe` | Separate Tauri window for pairing, settings and diagnostics |

For a console and tray build only, omit the frontend steps and build `-p lunet-host` alone.
A full release build of `lunet-host-ui` requires `ui/dist/index.html`. Without it, the debug
window executable only reports the missing frontend.

## Start and pair

Run the following commands from the executable directory. Choose one way to start the host.

| Command | Behavior |
| --- | --- |
| `.\lunet-host-ui.exe` | Open the window and choose **启动主机** on the **串流** page |
| `.\lunet-host.exe start` | Start in the background with a tray icon and print pairing information |
| `.\lunet-host.exe serve` | Stay in the console and accept commands on standard input |
| `.\lunet-host.exe serve --tray` | Keep the console and add a tray icon |

1. Connect the PC and phone to the same LAN. Select the PC on the phone, scan the QR code
   or paste the `lunet://pair?...` string. The address and certificate fingerprint identify the PC.
2. Compare all eight groups of the 32-digit confirmation code. Approve only a matching
   request from a device you recognize. The receiver can then view and control the PC.
   A request expires after 120 seconds.
3. Connect from the phone. Pairing pins the host certificate and binds the receiver's
   certificate to its device ID. Closing the window leaves the host and streams running.

Choose **打开 LanGameOS Lunet** in the tray menu to open the window. The menu can also show
a QR code, copy pairing information and handle requests. When the window or WebView2 is unavailable,
the tray provides native settings, pairing and QR dialogs. See the
[window guide in Chinese](../lunet-host-ui/README.md) for the desktop controls.

Discovery uses UDP 47989. Pairing and streaming use QUIC on UDP 47990 by default. If the
phone sees the PC but cannot connect, check client isolation, Windows firewall rules and
the advertised interface. Use `serve --advertise IP[:PORT]` to select a reachable address
on a PC with multiple adapters. Scanning or pasting bypasses discovery. The phone still
needs direct access to the session port.

## Control a running host

Use `.\lunet-host.exe --help` for the complete command syntax. The table lists arguments
to `.\lunet-host.exe`. Replace `CODE` with the full confirmation code and `sha256:HEX`
with a full fingerprint from `clients`.

| Arguments | Result |
| --- | --- |
| `status` | Show startup state, pairing information, live warnings, paths and sign-in registration |
| `approve --code CODE` or `reject --code CODE` | Decide a waiting request |
| `clients` | List paired devices and last connection times, including while stopped |
| `disconnect --fingerprint sha256:HEX` | End a live stream and retain trust |
| `revoke --fingerprint sha256:HEX` | Remove trust and close that device's active session |
| `keyframe [--fingerprint sha256:HEX]` | Request a fresh key frame for one receiver or all active sessions |
| `stats` | Read a versioned JSON snapshot of the host and live sessions |
| `log --lines 200 --bytes 65536` | Read a bounded, redacted log tail |
| `stop` | Stop the host and all sessions while keeping sign-in registration |

At the `serve` prompt, use `approve CODE`, `reject CODE`, `clients`, `disconnect sha256:HEX`,
`revoke sha256:HEX`, `keyframe [sha256:HEX]`, `stats` or `quit`. Once pairing completes, use
`revoke` to withdraw access. Reserve `--auto-approve` for controlled tests because it skips
manual confirmation.

### Start at sign-in

`install` registers the host for the current Windows user and starts it. `install --no-start`
or `autostart enable` registers it for the next sign-in. `autostart disable` removes the
registration and leaves a running host alone. `uninstall` removes the registration and stops
the host. It keeps the identity, trusted devices, settings and logs.

The registration lives in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\LunetHost`.
It uses `lunet-hostw.exe start` when the launcher is present and `lunet-host.exe start --no-wait`
otherwise. The window's sign-in switch registers the start command and any custom state
directory. Explicit streaming options supplied to `install` or `autostart enable` on the CLI
stay in the registered command. Use absolute paths for those options.

## Settings

The default state directory is `%LOCALAPPDATA%\LanGame\LunetHost`. Use the same
`--state-dir DIR` for the host, CLI and window if you change it. Only one host may own a
directory. Explicit command-line options override `settings.json`, which overrides defaults.

Use `settings get` to see each field's `stored`, `effective` and `running` values, plus its
source, effect, pending status and any CLI override. The following PowerShell 7.3+ example
validates a change before saving it against the current revision.

```powershell
$view = .\lunet-host.exe settings get | ConvertFrom-Json
$patch = '{"values":{"fps":60,"encoder":null}}'
.\lunet-host.exe settings validate $patch
.\lunet-host.exe settings set $view.revision $patch
```

A JSON `null` removes a stored key. In Windows PowerShell 5.1, escape the inner double quotes
for native programs, for example `'{\"values\":{\"fps\":60}}'`. A revision conflict means
another writer changed the file. Read the latest revision and review the changes before retrying.

| Stored keys | Accepted values | Takes effect |
| --- | --- | --- |
| `fps` | 15–240 FPS | Restart |
| `maxWidth`, `maxHeight` | 2–7680 and 2–4320 pixels in the file, capped at 3840 × 2160 for streaming | Restart |
| `bitrateBps` | 500,000–150,000,000 bits/s for video, audio and error correction | Restart |
| `fecParityPercent` | 0–100, default 20, zero disables FEC | Restart |
| `bind`, `advertise` | Listen on `IP:PORT`, advertise `IP` or `IP:PORT` | Restart |
| `display` | `primary`, `virtual-preferred` or a device name from `displays` | Restart |
| `audio`, `gamepad`, `discovery` | Booleans, enabled by default | Restart |
| `encoder`, `codec` | `auto`, `hardware` or `software` for the encoder. `auto`, `h264`, `h265` or `av1` for the codec | Next session |
| `encoderQuality` | `latency`, `balanced` or `quality` | Next session |
| `hdr`, `clipboard`, `matchClientMode`, `renderSilence` | Booleans, disabled by default | Next session |

The host clamps `--fps` to 15–240. If an existing file specifies 1–14 FPS, the host reports
`out-of-range` and uses 15 FPS unless the CLI overrides it. The original value stays on disk
when you edit other settings. Set a supported value or use `settings reset REVISION fps` to
remove that limit. Restart the host to apply it.

By default each phone requests its own resolution, frame rate and total bitrate. The host
checks the capture size and the exact encoder and decoder modes before accepting a session.
The built-in ceilings are 3840 × 2160, 240 FPS and 150 Mbps. To restore **画质跟随手机**
from the CLI, run `settings reset REVISION maxWidth maxHeight fps bitrateBps` and restart.
Remove any corresponding launch options first.

### Recovery and sign-in settings

Settings writes are atomic and require the current revision. An unreadable file or a newer
`settingsVersion` leaves the host on defaults with read-only settings.
`settings reset REVISION` removes every setting and keeps the previous file as
`settings.json.unreadable-<unix ms>`. Use this only when you intend to reset all keys.

To move registered options into the file, run `settings migrate-autostart preview`. Review
the proposed changes, conflicts and options that must remain on the command line. Apply
the reviewed plan with `settings migrate-autostart apply REVISION SHA256` using the current
revision and `runValueSha256`. If an interrupted migration leaves `settings-migration.json`,
use `settings migrate-autostart undo` or `settings migrate-autostart resume` before editing.

## Steam launch requests

Desktop streaming works without a launch policy. Open **设置 → 声音与控制 → Steam 游戏启动 → 管理游戏**
in the main host window, or use the following commands as the signed-in user.

```powershell
lunet-host steam-games list
lunet-host steam-games allow 570
lunet-host steam-games revoke 570
```

These commands also accept `--state-dir DIR`. The list is local to the PC. The host uses
the configured Steam executable or the Windows Steam installation, reads its primary
and additional libraries, and checks each local install. It never starts Steam during
discovery. A missing or moved game remains revocable. Revoke it first, refresh, then
allow the new installation. All paired receivers share these grants. Changes affect
the next request and do not stop a running game or restrict desktop control.

Existing `steam-launch.json` in the host state directory is supported. To specify a
custom installation manually, use the same format.

```json
{
  "steam": "C:/Program Files (x86)/Steam/steam.exe",
  "games": { "570": "D:/SteamLibrary" }
}
```

Use absolute paths. Map each permitted AppID to the parent of its `steamapps` directory.
The receiver supplies a numeric AppID. The host checks trust, the allowed ID, the installed
manifest and the game directory before running `steam.exe -applaunch APPID`. It accepts at
most one launch every ten seconds. Remove an entry to stop accepting new requests for it.

The official Steam client handles sign-in, ownership, installation and prompts. A successful
request confirms that the host started the client. Check the game itself to confirm it
reached a playable state. Use other stores through their official Windows clients.

## Input and media

Keyboard and mouse input go to the captured desktop. Clipboard text sharing is off by default.
`--allow-clipboard` lets a paired receiver read and replace clipboard text during its session.

Virtual Xbox controllers require an installed ViGEmBus driver. The host does not install
drivers. Up to four controllers can use available XInput slots. Vibration feedback requires
support from the driver and receiver and a negotiated rumble capability. `--no-gamepad`
disables gamepad input. Disconnecting releases held inputs and removes session controllers.

Video uses DXGI capture and Media Foundation encoding. When the encoder accepts D3D11
textures, color conversion stays on the GPU. The system-memory path converts rows directly
from a mapped staging texture. Both paths reuse the converted image when the desktop is
unchanged. `--encoder-quality` selects the speed and quality trade-off. `--match-client-mode`
can temporarily change the Windows display mode. Use `displays` to check the available
displays before enabling it.

The host reserves part of the total bitrate for audio and forward error correction (FEC).
Eligible frames up to 256 KiB use Reed–Solomon recovery over QUIC datagrams. Larger frames,
paths without datagrams and `--fec-parity 0` use reliable streams. Short-frame capable peers
default to 5 ms Opus packets. `--opus-frame-ms` accepts 2.5, 5, 10 or 20. Peers without
short-frame negotiation use 20 ms. Packet duration is only one part of playback latency.

## Diagnostics and verification

`status` reports `stopped`, `starting`, `serving` or `failed`. A console startup failure
returns exit code 2. A tray host can stay open after a startup failure so you can inspect
`failure.json`, fix the settings and restart. A `state-locked` error means another process
owns the directory. Check the current host before starting a second instance.

`stats` returns exit code 0 for a valid snapshot, including stopped and failed states.
Exit code 1 means the host returned an error. Exit code 2 means the CLI could not obtain
a snapshot. The snapshot's `version` describes the status schema. Each session's
`protocolVersion` describes its negotiated QUIC protocol.

| Session fields | Interpretation |
| --- | --- |
| `videoWidth`, `videoHeight`, `videoFps`, `videoCodec` | Current encoder configuration |
| `measuredEncodeFps`, `measuredBitrateKbps`, `measuredWindowMs` | Observed encoded frames/s and video kbit/s over a rolling window of about five seconds |
| `bitrateCeilingBps`, `bitrateTargetBps`, `bitrateAppliedBps` | Video budget, rate controller request and value accepted by the encoder |
| `videoEncodedBps`, `transportSentBps` | Recent video payload and total QUIC traffic including audio, repair, retries and overhead |
| `rttUs`, `lossPermille`, `encodeUsAvg` | Round-trip time and mean encode time in microseconds, packet loss in parts per thousand |
| `measuredDroppedFramesTotal`, `measuredSkippedFramesTotal` | Encoded frames discarded before transmission and capture periods skipped, cumulative per session |
| `receiverFecReportNegotiated`, `receiverFecFramesRecoveredTotal` | Whether reports were agreed and how many frames the receiver recovered. Missing reports leave counts unset |

Use `serve --report FILE` to record session diagnostics. For a targeted check, run these
commands from the executable directory.

```powershell
.\lunet-host.exe probe-encoders --codec h264 --width 1280 --height 720 --frames 120 --require-d3d11 --out encoders.json
.\lunet-host.exe probe-gamepad
```

The encoder probe uses synthetic frames. Strict D3D11 mode requires hardware input, valid
decoder configuration, key-frame recovery and a live bitrate change on that path. The
gamepad probe creates a temporary virtual controller, checks its neutral state through
XInput and verifies removal.

To test a running host, open a second console and replace the quoted URI with its full
pairing string. Compare and approve the test receiver's code on the host.

```powershell
.\lunet-host.exe e2e-client --pairing 'lunet://pair?...' --require-d3d11 --out session.json
```

This exercises pairing, media delivery, key-frame requests and input. The strict flag checks
D3D11 conversion on every observed video frame. The optional `--clipboard-test` writes a
test marker to the host clipboard. Revoke the test receiver when done. For performance
claims, also measure decoded and presented frames, input response and audio sync on a real
phone during sustained gameplay over the intended network.

### Private state and logs

The host protects its identity with the current Windows user's DPAPI keys. Access to the
state directory is limited to that account, SYSTEM and Administrators. An unreadable
identity or trust file causes a startup error.
`trusted-clients.json` records grants and `device-activity.json` records recent connections.

The window reads `ui-snapshot.json`. Local commands use request files in `control\` with a
4 KiB request limit and 64 KiB reply limit. `clients` fetches the list in pages. The host
removes transient pairing, startup and runtime files when it stops.

`host.log` can contain pairing information and confirmation codes. The background host
rotates it to `host.log.old` above 8 MiB. `log` returns up to 5,000 lines from at most 1 MiB
and redacts codes and credential-like values. Review device names, paths and addresses before
sharing diagnostics. Keep raw logs, state files, pairing information and any `--input-log`
recordings private.
