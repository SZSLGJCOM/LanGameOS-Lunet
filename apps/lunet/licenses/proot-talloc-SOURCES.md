# PRoot and talloc: licenses and source

Lunet's APK can carry two GPL-family executables, `libproot.so` and `libproot-loader.so`, for the local Linux guest. They run only as **separate processes** started by `lunet-guest-launcher`. No Lunet code links against them, and they link against no Lunet code.

| Component | Version | License | Where it ends up | License text |
|---|---|---|---|---|
| PRoot (termux fork) | 5.1.107.101 | GPL-2.0-or-later | `libproot.so`, `libproot-loader.so` | [proot-5.1.107.101-COPYING.txt](proot-5.1.107.101-COPYING.txt) |
| talloc | 2.5.0 | LGPL-3.0-or-later | statically linked into `libproot.so` | [talloc-2.5.0-LICENSE.txt](talloc-2.5.0-LICENSE.txt), [GPL-3.0.txt](GPL-3.0.txt) |

## Corresponding source

The upstream archives are pinned by SHA-256. The build stops if either digest differs.

- https://github.com/termux/proot/archive/v5.1.107.101.zip, SHA-256 `a66743f50c7b0bac1913b83bf55e139d679c80a0ca2808eec76432a65640017f`
- https://www.samba.org/ftp/talloc/talloc-2.5.0.tar.gz, SHA-256 `912afa237510ae542a7733998eb18a12bcda35ab6729c8e2ddb43e8d0ebab007`

[build-proot.ps1](../../../scripts/lunet-proot/build-proot.ps1) contains the PRoot changes. The patch names below match the build manifest.

| Patch | Purpose |
| --- | --- |
| `execveat-absolute-path` | Handle absolute-path execution requests with no flags when the directory descriptor is immaterial. |
| `sigsegv-spf-accerr` | Handle the access error reported by affected Android kernels with speculative page faults. |
| `seccomp-ioctl-prctl-fastpath` | Narrow the traced calls on Android AArch64. |
| `seccomp-fast-ipc-fstat` | Provide opt-in handling for IPC and file metadata operations. |

The talloc build uses Lunet’s [replacement header](../../../scripts/lunet-proot/talloc-shim/replace.h) in place of Samba’s `lib/replace`. Use Android NDK 30.0.16248370 and a new working directory.

```powershell
powershell -NoProfile -File scripts/lunet-proot/build-proot.ps1 -WorkRoot <work> -NdkRoot <ndk> -Verify
powershell -NoProfile -File scripts/lunet-proot/test-build-proot.ps1 -OutDir <work>/a/out
```

The build writes the executables, `proot-build-manifest.json` and `sources/` under `<work>/a/out`. The manifest records the input pins, patch names and output digests. `-Verify` rebuilds in a second directory and compares both executables byte for byte.

Keep the matching manifest and source bundle with any APK containing these binaries. The bundle includes both upstream archives, the build script and `talloc-shim/replace.h`. Run the bundled `build-proot.ps1` with the same arguments and a fresh working directory to rebuild using the bundled archives.

Source distribution and aggregation in an APK still require license review.
