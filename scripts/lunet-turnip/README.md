# Turnip KGSL for the Linux guest

Builds the AArch64 glibc `vulkanDriver` component for Adreno. The Mesa source is pinned at
`5a07217f034b3e50d8c7c7794f97a2df1742613b`. This recipe builds the Freedreno Vulkan ICD
with KGSL and MSM kernel backends and X11/Wayland WSI. The shared Lunet patch series comes from
[`lunet-panvk/patches/series`](../lunet-panvk/patches/series). Patches 0004 and 0005 in its
`hostexport` section target Panfrost/PanVK. The remaining host-export patches apply directly
to upstream Mesa. The guest process loads `icd.json` under `/opt/lunet/vulkan`.

## Build

Use a Linux host with Meson, Ninja, GCC/G++ and their `aarch64-linux-gnu` cross tools, Python
with Mesa's build dependencies, host Wayland scanner, glslangValidator, and a glibc AArch64
development sysroot with Wayland, XCB/DRI3, libdrm, expat, zlib and zstd. Packaging uses
binutils, patchelf, curl, dpkg-deb, GNU tar and zstd. The default cross file targets a Debian
multiarch installation. On an existing cross SDK, supply its Meson machine files and make its
build tools available on `PATH`.

```sh
export LUNET_MESON_CROSS_FILE=/path/to/aarch64-linux-gnu.ini
export LUNET_MESON_NATIVE_FILE=/path/to/native.ini  # optional host tool paths
export LUNET_MESA_REPO=/path/to/mesa                # optional local Git object store
export LUNET_BUILD_JOBS=4
bash scripts/lunet-turnip/build-turnip.sh /path/to/new-turnip-build
```

The build directory must be new. A local source checkout supplies the named commit.
By default the script fetches the commit from upstream Mesa. The output contains the patched
source, Meson build log and machine description, the package and its SHA-256. The package
records the patch digests. The [runtime dependency lock](runtime-debs.lock)
pins eleven Debian trixie arm64 libraries, including XCB 1.17 for the DRI3 and Present functions
used by this Mesa build. To retry packaging in a fresh output location, run
`bash scripts/lunet-turnip/pack-turnip.sh /path/to/new-turnip-build /path/to/output`.
`LUNET_RUNTIME_DEB_DIR` accepts a local directory of those exact deb filenames for offline
packaging. The recipe fixes the Python generator seed and archive timestamps. Compiler and
sysroot versions affect the resulting binary hash.

## Validate

Run `sh scripts/lunet-panvk/tests/run_hexp_format_order_test.sh /path/to/new-turnip-build/mesa`
to exercise K100 linear metadata, K50 ARM AFBC metadata and the optional producer field in
HEXP v1. The Meson build supplies the API version in the packaged ICD manifest. The driver
uses `$ORIGIN/lib` for the locked libraries. The guest must also provide the glibc, C++ and
Wayland symbol versions referenced by the chosen cross SDK.

Run `bash scripts/lunet-turnip/check-guest-icd.sh /path/to/unpacked/guest /path/to/component.tar.zst`
on a Linux host with `qemu-aarch64-static`. It runs the guest glibc loader, resolves every required
symbol and negotiates the Vulkan loader interface with component-first and guest-first library lookup.

The component archive can be the `vulkanDriver` payload of a development catalog. For a device
test, pair it with the host compositor from the same source tree and a compatible guest rootfs.
In a real game, check the selected KGSL ICD, accepted host buffer pool, `producer_copy=direct`
present frames and Android scanout counters for the same session. A build or a Vulkan probe
alone establishes no game-level acceptance.
