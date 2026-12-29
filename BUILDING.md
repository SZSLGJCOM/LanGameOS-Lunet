# Building Lunet

Run commands from the repository root. The two applications share the Rust
protocol and transport crates. Build Android native code, Linux guest tools
and the Windows host for their own targets.

## Android

Use the pinned [Rust toolchain](rust-toolchain.toml) and `Cargo.lock`, JDK 17 or newer, the Android SDK and NDK specified in [Gradle](apps/lunet/app/build.gradle.kts), CMake, Ninja and the supplied Gradle wrapper. Set `ANDROID_HOME` and `LUNET_XKBCOMMON_LIB_DIR`. Build [libxkbcommon](apps/lunet/tools/xkb/build-libxkbcommon.ps1) separately for each ABI. Linux guest helpers require their own glibc or musl toolchain. Android libraries cannot replace them.

For local tool paths, copy `.lunet.local.example.json` to `.lunet.local.json`. Explicit arguments take precedence over environment variables and then local settings. Keep local paths and signing keys out of version control.

For ARM64, set `JAVA_HOME`, `ANDROID_HOME` and `LUNET_XKBCOMMON_LIB_DIR` to the JDK, SDK and ARM64 library directory. The commands below use a new work directory and the default Cargo target directory. If you set `CARGO_TARGET_DIR`, use its path for `-NativeLibrary`.

```powershell
$work = Join-Path $env:TEMP ("lunet-" + [guid]::NewGuid().ToString('N'))
$ndk = Join-Path $env:ANDROID_HOME 'ndk/30.0.16248370'
powershell -File scripts/lunet-guest-payloads.ps1 -Release
powershell -File scripts/lunet-cargo.ps1 build --locked --release --target aarch64-linux-android -p lunet-core --no-default-features --features android-jni
powershell -File scripts/lunet-proot/build-proot.ps1 -WorkRoot "$work/proot" -NdkRoot $ndk
$runtime = "$work/proot/a/out"
Copy-Item -LiteralPath "$env:LUNET_XKBCOMMON_LIB_DIR/libxkbcommon.so" -Destination $runtime
powershell -File apps/lunet/build.ps1 -JdkHome $env:JAVA_HOME -AndroidSdk $env:ANDROID_HOME `
    -Abi arm64-v8a -NativeLibrary target/aarch64-linux-android/release/liblunet_core.so `
    -GuestRuntimeLibraryDir $runtime -CacheRoot "$work/cache" -BuildRoot "$work/app" -Variant Release -ApplicationOnly
```

For Kotlin-only changes, run `./gradlew :app:testDebugUnitTest` in `apps/lunet` with the Android SDK and JDK. The APK build checks native inputs before merging them.

The [packager](apps/lunet/build.ps1) expects `libproot.so`, `libproot-loader.so` and `libxkbcommon.so` in the ARM64 runtime directory. Debug also builds the [Wayland probe](crates/lunet-wl-compositor/examples/wl_smoke.rs) from source. Release excludes it. The optional `-VerifiedAndroidIcd` accepts a Mali Android driver only when its size and digest match the pinned build.

The packager records bundled guest assets in `assets/guest/MANIFEST.sha256`. Android checks each file against this list before replacing the installed copy. The Mobile archive is a debug-only input. A release build strips debug sections from eligible library copies in the build directory and records both digests in `lunet-build.json`. The Gradle variant does not change the Rust profile. Supply a separately optimized JNI build for distribution.

An ARM64 product build serving Proton Mobile 11.0-3.1 through 11.0-3.3 also needs the
[verified D3D9 pair](apps/lunet/tools/x86-runtime-build/mobile/README.md#steam-已安装运行库)
under `$runtime/mobile-d3d9`. The APK supplies those two libraries for the Steam
session. The signed component, compatibility tool mapping and game launch options stay intact.

For an emulator, build `lunet-core` for `x86_64-linux-android` with the x86_64 libxkbcommon directory. Select `-Abi x86_64`, use the matching JNI library and pass `-X86_64XkbcommonDir $env:LUNET_XKBCOMMON_LIB_DIR` in place of the ARM64 runtime directory. This checks the Android application and does not establish ARM64 game compatibility.

Check an existing Steam image with `bash scripts/lunet-rootfs/verify-import.sh "$bundle"`. The device checks it again during import. See [interface checks](apps/lunet/design-qa.md) and [performance sampling](scripts/lunet-perf/README.md) for validation.

After changing a frame interpolation shader on Windows, run `powershell -File crates/lunet-wl-compositor/shaders/framegen/build_spv.ps1` to regenerate the embedded SPIR-V. Add `-Check` to compile and compare all eight shaders without writing to the checkout.

## Optional guest components

[Build the Windows game runtime](apps/lunet/tools/x86-runtime-build/README.md) from pinned sources. The recipes cover the Valve-based Proton Mobile package, FEX ARM64EC and WoW64, DXVK, VKD3D-Proton and the media stack. The [install receipt](crates/lunet-core/src/steam_proton/mobile-receipt.json) pins the current archive and manifest. Earlier receipts only validate existing installations. The signed [Android feed](updates/android-arm64-v8a-stable.json) points to the component catalog in Releases. Supply your own Linux image and install store clients separately.

The packager loads optional libraries from the selected ARM64 runtime directory or explicit file arguments. Use a fresh cache and build directory for a different set of inputs. To include an audited Android Mali driver, pass `-VerifiedAndroidIcd` explicitly.

To include the ARM64 gamepad, graphics probe and audio helpers, set `LUNET_GLIBC_SYSROOT` to a copy of the guest's glibc link files under `usr/lib`. Build and copy these files before running the packager. The GPU probe dynamically loads guest graphics libraries, so it must use the guest's glibc. The audio helper is a static musl executable.

```powershell
$gnu = "target/aarch64-unknown-linux-gnu/release"
foreach ($package in 'lunet-evdev-shim', 'lunet-evdevd', 'lunet-gpu-probe') {
    powershell -File scripts/lunet-cargo.ps1 build --locked --release --target aarch64-unknown-linux-gnu -p $package
    if ($LASTEXITCODE) { throw "Build failed for $package" }
}
powershell -File scripts/lunet-cargo.ps1 build --locked --release --target aarch64-unknown-linux-musl -p lunet-audio-relay --bin lunet-audio-export
if ($LASTEXITCODE) { throw "Audio helper build failed" }
Copy-Item "$gnu/liblunet_evdev.so" "$runtime/liblunet-evdev.so"
Copy-Item "$gnu/lunet-evdevd", "$gnu/lunet-gpu-probe", "target/aarch64-unknown-linux-musl/release/lunet-audio-export" -Destination $runtime
```

Build the remaining optional libraries in a clean snapshot on Linux with AArch64 GCC, ALSA and Vulkan development headers, and the NDK compiler `aarch64-linux-android31-clang` on `PATH`. Set `NDK_CC` to override that compiler.

```sh
for tool in alsa-plugin ntsync vfs egl-hexp vk-hexp-format; do
    make -C "scripts/lunet-$tool" all test || exit 1
done
make -C scripts/lunet-native-exec check
make -C scripts/lunet-vk-bridge all
```

Copy the selected AArch64 outputs to the runtime directory. The [Vulkan bridge](scripts/lunet-vk-bridge/Makefile) produces a Linux guest library and an Android host executable under `build/`. Keep these two outputs together. The other recipes produce `libasound_module_pcm_lunet.so`, `liblunet-ntsync.so`, `liblunet-vfs.so`, `liblunet-interfaces.so`, `liblunet-egl-hexp.so`, `liblunet-vk-hexp-format.so` and `liblunet-native-exec.so` in their respective directories. Keep host test binaries out of the runtime.

Build the optional Steam client bridge with `bash scripts/lunet-steam-bridge/build.sh <out>` using AArch64 Linux GCC and x86-64 MinGW. Supply its three outputs together via `-GuestSteamBridge`, `-GuestSteamClient64` and `-GuestSteamAgent`. The bridge covers selected lobbies, legacy P2P and remote storage calls. It does not cover SteamNetworkingSockets or SteamNetworkingMessages.

## Local checks

On Windows, run `powershell -File scripts/lunet-guest-payloads.ps1 -Release`
before running `cargo test --locked --workspace --exclude lunet-input-ring --exclude lunet-evdevd --exclude lunet-evdev-shim`.
The core tests verify the actual Linux helper binaries and SHA-256 files.
Run the three Linux-only packages on a Linux target. Tests that require your
own game files or a connected device are separate from the host tests.

The Android release build runs R8. The [JNI rules](apps/lunet/app/lunet.pro)
keep native method names and the audio and video frame constructors used by
Rust. Keep `outputs/mapping/release/mapping.txt` with the matching APK when
collecting crash reports.

## Signing and updating

The Android Release example produces an unsigned APK. Use your own certificate
for local installations and keep it for future upgrades. Use matching public
configuration files for the app and component update channels. A fork needs
its own signing keys and distribution URLs. Keep all private keys outside the
source tree. The official certificate digest and public verification keys
are in [updates/identity.json](updates/identity.json). Compare them with a
trusted local copy before accepting downloads. See [distribution](scripts/lunet-publish/README.md) for the
manifest format and the offline verification steps.

## Windows Host

Install the Rust MSVC toolchain specified in `rust-toolchain.toml`, Visual Studio C++ Build
Tools with the Windows SDK, CMake, Ninja and Node.js 26 with npm. The desktop window uses
the Microsoft Edge WebView2 Evergreen Runtime.

Run these commands in PowerShell from the root of this source package. Build the frontend
first so Tauri can embed it. Stop if any step fails.

```powershell
Push-Location .\crates\lunet-host-ui\ui
npm.cmd ci
npm.cmd test
npm.cmd run build
Pop-Location
cargo test --locked -p lunet-host -p lunet-host-ui -p lunet-stream-protocol -p lunet-stream-transport
cargo build --locked --release -p lunet-host -p lunet-host-ui
```

The four streaming packages are `lunet-stream-protocol`, `lunet-stream-transport`,
`lunet-host` and `lunet-host-ui`. Keep these three executables together in `target\release`
or the corresponding directory under `CARGO_TARGET_DIR`.

| Program | Role |
| --- | --- |
| `lunet-host-ui.exe` | Tauri window for pairing, settings and diagnostics |
| `lunet-host.exe` | Streaming host, tray icon and command-line controls |
| `lunet-hostw.exe` | Starts the host at sign-in without a console window |

## Pair a phone

1. Run `lunet-host-ui.exe`, open **串流** and start the host. Use **扫码配对** if the QR code is hidden.
2. In Lunet on your phone, choose the PC or scan the code. If discovery fails, paste the pairing information.
3. Select **核对请求** on the PC. Approve only if all eight groups of digits match on both devices. The request expires after two minutes.
4. Connect from the phone. Closing the window leaves streaming active. Stop the host from the window, tray or CLI when finished.

LAN discovery uses UDP 47989. Pairing and streaming use UDP 47990 by default. A QR code
can bypass discovery, but the phone must still be able to reach the PC. For a console
session, run `.\lunet-host.exe serve` from the executable directory.

## Launch an installed Steam game

To allow launch requests from paired devices, create `steam-launch.json` in
`%LOCALAPPDATA%\LanGame\LunetHost` or your chosen `--state-dir`. Use absolute paths.
Each AppID maps to the library folder containing `steamapps`.

```json
{
  "steam": "C:/Program Files (x86)/Steam/steam.exe",
  "games": { "570": "D:/SteamLibrary" }
}
```

The PC checks trust, the AppID, the installed manifest and the game folder before asking
the official Steam client to launch the game. Steam handles sign-in, ownership and prompts.
Removing the entry blocks future launch requests for that AppID. A successful request
only confirms that the PC started Steam with the requested AppID.

## Verify a session

Use `.\lunet-host.exe stats` during playback. Compare the configured `videoFps` with
`measuredEncodeFps` and check the phone's playback statistics for decoded and presented
frames. The host accepts frame-rate ceilings of 15–240 FPS. Actual performance depends on
the display, encoder, receiver and network.

See the [host guide](crates/lunet-host/README.md) for CLI controls, settings, probes and
measurement limits. The [window guide](crates/lunet-host-ui/README.md) covers pairing and
video settings in Chinese.
