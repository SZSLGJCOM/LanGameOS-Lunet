# Lunet local arcade

Lunet runs arcade games on the device. The Android adapter lives in
`lunet-core` under `arcade` and `android_arcade`. The board, CPU, sound
and media crates build from the same workspace.

## Playing on Android

Open **街机** and import your own complete ZIP sets or LGARC v1 files. Keep the
original set filenames. You can select companion files in the same batch.
The importer processes firmware first, validates files locally and stores
private copies. It rejects conflicting filenames and reuses identical games.
The APK and repository contain no games, keys, firmware or save states.

The base build accepts registered layouts for CPS-1, CPS-2, CPS-3 (no-CD),
Neo Geo MVS, Sega System 16 and LGARC. The firmware picker accepts `qsound.zip`,
`dl-1425.bin`, `neogeo.zip` and `aes.zip`. CHD import is unavailable.

CPS-3 merged ZIPs can keep their parent names. Lunet selects the no-CD
layout inside each complete archive and verifies the boot flash and all SIMMs.
A CD BIOS alone cannot start the game.

| Merged ZIP | Verified no-CD layout |
| --- | --- |
| `sfiii.zip` | `sfiiin` |
| `sfiii2.zip` | `sfiii2n` |
| `sfiii3.zip` | `sfiii3n` |
| `jojo.zip` | `jojon` |
| `jojoba.zip` | `jojobanr1` |
| `redearth.zip` | `redearthn` |

The registered boards are CPS-1, CPS-2, CPS-3, Neo Geo MVS, Sega System 16
and LGARC M68K. The importer checks individual sets and required files.
Renaming a ZIP cannot make a different revision compatible.

Touch controls share player 1. The cabinet determines how many controllers
can join. LAN rooms use one player per device.
Select inserts a coin, Start
begins play and A/B/X/Y/L1/R1 map to actions 1–6 where available. Keyboard
equivalents are 5, Enter and Z/X/C/A/S/D. Back or right-stick click pauses.
The pause menu can save or load one local state per game content hash.
Saving again replaces that slot. Exiting does not save automatically.

One coin may be worth half a credit. If the title screen shows
`CREDITS 0 (1/2)` or `INSERT 1 MORE COIN`, release Select, insert the
second coin, then press Start. This occurs on several CPS-2 regional sets.

## Two devices on one LAN

1. Connect both devices to the same trusted LAN. Use the same Lunet version
   and import matching copies of the game and any required firmware on both.
2. Open **街机 → 局域网对战** on both devices and allow local network access
   if prompted. Tapping a game card in the library still starts local play.
3. In **街机大厅**, swipe across the cabinets or use the arrows to select a game.
   **换游戏** opens the full list. Tap the selected cabinet or **1P 入座开房**
   and give Player 2 the six-digit code shown in the room.
4. Player 2 looks for a seated host and a plus above the empty stool. Tap that
   cabinet or select the host from **附近房间**, then enter the code. If discovery
   is unavailable, select the matching game and use **输入地址加入** with the
   host's IPv4 address and code. Allow direct TCP connections to port 37623.
5. Player 2 chooses **准备**. Player 1 can then choose **开始对战** for a
   three-second countdown. Player 2 can cancel readiness before the countdown.
   If Player 2 leaves while waiting, the host can reuse the room and code.

While a seat is open, the host advertises the game title, game identifier
and LAN address via local service discovery (mDNS). The code stays out of the
advertisement. Both devices need the lobby protocol (version 2).

Each device uses its own touch controls or first controller. The host controls
1P and the guest controls 2P. Both start from power-on. For coin-operated games,
wait for the board to finish booting, tap **投币** on each device, then tap
**开始** once the game shows credit. Joining the room does not insert a coin.
In the original CPS-1 Street Fighter II, insert one coin per device. Wait
until the title screen shows **CREDIT 2** and **PUSH 1P OR 2P START**.
Player 2 can then press **开始** once to enter two-player character selection.
The game accepts coins during the boot warning but ignores Start there.
Either player can pause. Resuming requires both players. Save and load are
disabled during LAN play.

When an input frame stalls, both cabinets wait for the missing input. After
1.2 seconds the game shows a network notice. Keep both apps in the foreground.
Play continues automatically if the transfer completes within 35 seconds.
Leaving, a broken connection, a full timeout or different game states ends
the match. Start a new room to play again.

The Android runner exchanges button inputs in lockstep. A slow device or
network can slow both players. It checks board, layout, firmware and initial
state before play, then periodically compares state digests. Games, firmware,
save files and video stay local. The one-time code limits joins on a trusted
network. Traffic is unencrypted. The two devices communicate directly.

## Checks

The Android board thread uploads the original RGBA raster to a GLES2 texture.
The GPU rotates the picture as needed and uses nearest-neighbor scaling inside
the cabinet's 4:3 or 3:4 viewport. Check `adb logcat -s lunet-present` for the
`arcade: GLES` line after a successful swap. It reports the renderer, upload,
surface and viewport dimensions. An EGL or GL failure logs `arcade: CPU fallback`
and uses the software presenter until the next Surface. Check both orientations
and pause/resume after Surface recreation when changing the display path.

Run from this repository's root.

```powershell
powershell -File scripts/lunet-cargo.ps1 test --locked -p lunet-core --lib arcade::
powershell -File scripts/lunet-cargo.ps1 test --locked -p lgemu-arcade --tests
```

Real-media regression tests use files supplied outside the repository. For
the CPS-1 startup test set `LANGAME_CPS1_MAME_ROM_ROOT` to a directory with
`sf2.zip`. For the separate System 18 board diagnostics set `LANGAME_S16_ROMS`
to a directory with `shdancer.zip`. These diagnostics do not enable a game
in the Android library.

```powershell
powershell -File scripts/lunet-cargo.ps1 test --locked -p lgemu-arcade --test real_mame_set_startup -- --ignored
powershell -File scripts/lunet-cargo.ps1 test --locked -p lgemu-system16 --test system18_boot --test system18_red --test system18_frames -- --ignored
```

### Reproduce a local play session

For a batch, point `LANGAME_ARCADE_INBOX` at a read-only directory with
owner-supplied ZIPs and companion firmware. Set `LUNET_ARCADE_REVIEW` to a
fresh directory outside the repository. In that directory create `sets.txt`
with one ZIP stem per line. Optional space-separated numbers set the coin
frame, last frame and number of coins. For example, `sf2 1500 3300` uses
one coin. For a two-coin cabinet, use `sfa2 1500 4200 2`. Case directories
must not already exist.

```powershell
powershell -File scripts/lunet-cargo.ps1 test --locked -p lgemu-arcade --test local_play -- --ignored --nocapture
```

On an ARM64 Android test device, build with `build --locked -p lgemu-arcade
--test local_play --target aarch64-linux-android` through the same wrapper.
Run the resulting executable with `--exact local_play --ignored --nocapture`
and the two directory variables pointing to isolated, device-local paths.
This exercises the board core without installing or replacing the app.

Each case records native, unrotated frames and a tab-separated result.
`ERROR` includes the load or execution failure. `OBSERVED` records stem,
board, verified layout, load milliseconds, frame count, core frames per
second, visual differences for start and action against idle runs, changed
one-second samples, frames with non-silent PCM, peak, exact audio/video
replay after restore, and a second-seat comparison. Review the pictures
alongside the measurements. A different credit counter can change a frame
without entering play. Keep captured frames and media out of source control.

For the Android session check, set `LUNET_ARCADE_WORKER_ZIP` to one local
ZIP path and run the ignored `arcade::tests::local_arcade_session` test
in `lunet-core`. It uses the app's metadata reader and worker thread,
checks software presentation and stereo delivery, and saves and restores
in a fresh temporary directory across a surface detach. It does not open
an Activity or access a player's save slot.

For an ARM64 phone, use the normal Android JNI build prerequisites. Build
with `build --locked -p lunet-core --tests --features android-jni --target
aarch64-linux-android` through the wrapper. Use the resulting `lunet_core`
test executable with `--ignored --exact arcade::tests::local_arcade_session
--nocapture`. Set `TMPDIR` to an isolated writable directory on the phone.

See [source notes](REFERENCE.md), the individual board notices and
`contracts/arcade-*.json` for provenance. The existing package license
declarations remain in force. Public distribution still needs review.
