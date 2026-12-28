//! Guest evdev shim shipped in the APK.
//!
//! The guest preloads `/usr/lib/liblunet-evdev.so` (rootfs `LD_PRELOAD`). The APK ships the current
//! build as `nativeLibraryDir/liblunet-evdev.so`; when present the session binds that file over the
//! guest path, so the shipped copy is what the preload resolves even if the rootfs carries an older
//! or hand-deployed one. Only when the APK copy is absent does the rootfs file stay in effect; the
//! choice is reported so logs show which copy ran. The other APK-shipped guest executables
//! (`lunet-evdevd`, `lunet-gpu-probe`) follow the same shipped-wins rule.

use std::path::Path;

/// Guest path the rootfs preloads.
pub const GUEST_PATH: &str = "/usr/lib/liblunet-evdev.so";
/// File name inside `nativeLibraryDir`.
pub const SHIPPED_NAME: &str = "liblunet-evdev.so";
/// Guest path preloaded into x86_64 processes under FEX (`FEX_ENV=LD_PRELOAD=...`) / Box64.
/// Lives under `/run/lunet` (outside FEX's `FEX_ROOTFS` `/usr/lib` overlay) so x86_64 `ld.so`
/// under FEX resolves the bound shim instead of failing ENOENT against Ubuntu's `/usr/lib`.
pub const EVDEV_X86_64_GUEST_PATH: &str = "/run/lunet/liblunet-evdev-x86_64.so";
/// Legacy rootfs fallback path checked only when the APK-shipped x86_64 shim is absent.
const EVDEV_X86_64_ROOTFS_FALLBACK_PATH: &str = "/usr/lib/liblunet-evdev-x86_64.so";
/// File name extracted from APK assets (`guest/liblunet-evdev-x86_64.so`) into `filesDir/guest/`.
pub const EVDEV_X86_64_SHIPPED_NAME: &str = "liblunet-evdev-x86_64.so";
/// Guest path of `lunet-evdevd`.
pub const EVDEVD_GUEST_PATH: &str = "/usr/lib/lunet/lunet-evdevd";
/// APK-shipped guest evdevd, packaged as a jniLibs ELF like `libproot.so`.
pub const EVDEVD_SHIPPED_NAME: &str = "liblunet-evdevd.so";
/// Guest path of `lunet-audio-export`, piped by `/etc/asound.conf` into `/run/lunet/audio.ring`.
pub const AUDIO_EXPORT_GUEST_PATH: &str = "/usr/local/bin/lunet-audio-export";
/// APK-shipped static musl guest audio exporter, packaged as a jniLibs ELF.
pub const AUDIO_EXPORT_SHIPPED_NAME: &str = "liblunet-audio-export.so";
/// Guest path of `lunet-gpu-probe`, which the X11 session's GL gate runs.
pub const GPU_PROBE_GUEST_PATH: &str = "/usr/lib/lunet/lunet-gpu-probe";
/// APK-shipped guest GPU probe, packaged as a jniLibs ELF.
pub const GPU_PROBE_SHIPPED_NAME: &str = "liblunet-gpu-probe.so";
/// Guest path of the Vulkan implicit layer filtering surface formats to host-export caps.
pub const VK_HEXP_LAYER_GUEST_PATH: &str = "/usr/lib/lunet/liblunet-vk-hexp-format.so";
/// APK-shipped aarch64 glibc Vulkan implicit layer, packaged as a jniLibs ELF.
pub const VK_HEXP_LAYER_SHIPPED_NAME: &str = "liblunet-vk-hexp-format.so";
/// Guest path of the Wayland EGL config format-preference proxy for Zink + `lunet-host-export`.
pub const EGL_HEXP_SHIM_GUEST_PATH: &str = "/usr/lib/lunet/liblunet-egl-hexp.so";
/// APK-shipped aarch64 glibc Wayland EGL config proxy, packaged as a jniLibs ELF.
pub const EGL_HEXP_SHIM_SHIPPED_NAME: &str = "liblunet-egl-hexp.so";
/// Runtime subdir holding implicit Vulkan layer JSON manifests (guest `/run/lunet/vk-layers`).
pub const VK_LAYERS_RUNTIME_SUBDIR: &str = "vk-layers";
/// Guest path passed in `VK_ADD_IMPLICIT_LAYER_PATH`.
pub const VK_LAYERS_GUEST_DIR: &str = "/run/lunet/vk-layers";
/// Guest path of the clean-room ARM64 Steamworks bridge daemon (forwards Wine games to the user's
/// own `/opt/steam/linuxarm64/steamclient.so`).
pub const STEAM_BRIDGE_GUEST_PATH: &str = "/usr/lib/lunet/lunet-steam-bridge";
/// APK-shipped aarch64 glibc Steamworks bridge daemon, packaged as a jniLibs ELF.
pub const STEAM_BRIDGE_SHIPPED_NAME: &str = "liblunet-steam-bridge.so";
/// Guest path of the clean-room Win64 Steamworks bridge DLL staged inside `/run/lunet`.
pub const STEAMCLIENT64_GUEST_PATH: &str = "/run/lunet/lunet-steamclient64.dll";
/// File name extracted from APK assets (`guest/lunet-steamclient64.dll`) into `filesDir/guest/`.
pub const STEAMCLIENT64_SHIPPED_NAME: &str = "lunet-steamclient64.dll";
/// Guest path of the clean-room Win64 ActiveProcess keepalive agent staged inside `/run/lunet`.
pub const STEAM_AGENT_GUEST_PATH: &str = "/run/lunet/lunet-steam-agent.exe";
/// File name extracted from APK assets (`guest/lunet-steam-agent.exe`) into `filesDir/guest/`.
pub const STEAM_AGENT_SHIPPED_NAME: &str = "lunet-steam-agent.exe";
/// Guest path of the clean-room userspace `/dev/ntsync` futex preload library.
pub const NTSYNC_SHIM_GUEST_PATH: &str = "/usr/lib/liblunet-ntsync.so";
/// APK-shipped aarch64 glibc userspace `/dev/ntsync` library, packaged as a jniLibs ELF.
pub const NTSYNC_SHIM_SHIPPED_NAME: &str = "liblunet-ntsync.so";
/// Guest path of the clean-room PRoot-free Native Guest VFS + seccomp SIGSYS preload library.
pub const VFS_SHIM_GUEST_PATH: &str = "/usr/lib/liblunet-vfs.so";
/// APK-shipped aarch64 glibc Native Guest VFS library, packaged as a jniLibs ELF.
pub const VFS_SHIM_SHIPPED_NAME: &str = "liblunet-vfs.so";
/// APK-shipped freestanding AArch64 ELF loader in `nativeLibraryDir` (`apk_data_file`) used by
/// PRoot-free Native Guest mode to launch `rootfs/lib/ld-linux-aarch64.so.1` under Android W^X.
pub const NATIVE_EXEC_SHIPPED_NAME: &str = "liblunet-native-exec.so";
/// Guest path of the zero-subprocess ALSA `ioplug` shared-memory audio plugin.
/// Lives under `/usr/lib/alsa-lib/` (the compiled-in plugin dir on SteamOS/Arch rootfs; `WINE_SHIM`
/// also exports `ALSA_PLUGIN_DIR=/usr/lib/alsa-lib` so Debian/Ubuntu rootfs resolve it identically).
pub const ALSA_PLUGIN_GUEST_PATH: &str = "/usr/lib/alsa-lib/libasound_module_pcm_lunet.so";
/// APK-shipped aarch64 glibc ALSA `ioplug` plugin, packaged as a jniLibs ELF (zero `DT_NEEDED libasound`).
pub const ALSA_PLUGIN_SHIPPED_NAME: &str = "libasound_module_pcm_lunet.so";
/// Guest path of the clean-room Zero-Copy Vendor-Vulkan Bridge glibc ICD.
pub const VK_BRIDGE_ICD_GUEST_PATH: &str = "/usr/lib/lunet/liblunet-vk-bridge.so";
/// APK-shipped aarch64 glibc Vendor-Vulkan Bridge ICD (`lib/arm64-v8a/liblunet-vk-bridge.so`).
pub const VK_BRIDGE_ICD_SHIPPED_NAME: &str = "liblunet-vk-bridge.so";
/// APK-shipped Android Bionic Vendor-Vulkan Bridge host server (`lib/arm64-v8a/liblunet-vk-host.so`).
pub const VK_BRIDGE_HOST_SHIPPED_NAME: &str = "liblunet-vk-host.so";
/// Runtime subdir holding the Vendor-Vulkan Bridge ICD manifest (`/run/lunet/vk-bridge/icd.json`).
pub const VK_BRIDGE_ICD_RUNTIME_SUBDIR: &str = "vk-bridge";
/// File name extracted from APK assets (`guest/wine-media-arm64ec.tar.zst`) into `filesDir/guest/`.
pub const WINE_MEDIA_BUNDLE_SHIPPED_NAME: &str = "wine-media-arm64ec.tar.zst";
/// Host subdir under `filesDir/guest/` holding the unpacked Wine Media Foundation runtime.
pub const WINE_MEDIA_UNPACK_SUBDIR: &str = "wine-media";
/// Guest path where the self-contained AArch64 Wine Media Foundation runtime is bound.
pub const WINE_MEDIA_GUEST_DIR: &str = "/opt/lunet/wine-media";
const LEGACY_MEDIA_BUILTINS: &[(&str, &str)] = &[
    ("mfreadwrite.dll", "bc2d61af99f6c3d7d254bee9141c0d0ce8577e65aeacea4fec3531120aa9c72b"),
    ("msvproc.dll", "123eada3c5b30209967bd6b89988bb7c63440338ebf8ea32c0f2dc2e664c73d3"),
];
/// File name extracted from APK assets (`guest/dxvk-sarek-arm64ec.tar.zst`) into `filesDir/guest/`.
pub const DXVK_SAREK_BUNDLE_SHIPPED_NAME: &str = "dxvk-sarek-arm64ec.tar.zst";
/// Host subdir under `filesDir/guest/` holding the unpacked DXVK-Sarek (Vulkan 1.1) DLLs.
pub const DXVK_SAREK_UNPACK_SUBDIR: &str = "dxvk-sarek";
/// Guest path exported in `VK_ICD_FILENAMES` / `VK_DRIVER_FILES` when Vendor-Vulkan Bridge is active.
pub const VK_BRIDGE_ICD_GUEST_MANIFEST: &str = "/run/lunet/vk-bridge/icd.json";
/// Unix domain socket file name inside `runtime_dir` (`/run/lunet/vk-bridge.sock`).
pub const VK_BRIDGE_SOCK_NAME: &str = "vk-bridge.sock";
/// Guest path exported in `LUNET_VK_BRIDGE_SOCKET`.
pub const VK_BRIDGE_GUEST_SOCK: &str = "/run/lunet/vk-bridge.sock";

/// Which copy the guest will load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShimSource {
    /// APK copy at this host path, bound over [`GUEST_PATH`].
    Shipped { host: String, guest: String },
    /// A session-local copy from the base image for a missing Steam input helper.
    BaseImage { host: String, guest: String },
    /// No APK copy; the rootfs file is used as a fallback.
    RootfsFallback,
    /// No usable copy.
    Missing,
}

impl ShimSource {
    /// Short label for diagnostics.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Shipped { .. } => "shipped",
            Self::BaseImage { .. } => "base_image",
            Self::RootfsFallback => "rootfs_fallback",
            Self::Missing => "missing",
        }
    }

    /// Only paths outside the active image need a bind.
    pub fn bind(&self) -> Option<(String, String)> {
        match self {
            Self::Shipped { host, guest } | Self::BaseImage { host, guest } => {
                Some((host.clone(), guest.clone()))
            }
            _ => None,
        }
    }
}

/// Pick the copy: the APK file wins over the rootfs file.
pub fn select(native_lib_dir: &Path, rootfs: &Path) -> ShimSource {
    select_named(native_lib_dir, rootfs, SHIPPED_NAME, GUEST_PATH)
}

/// Pick the x86_64 evdev shim extracted from APK assets into `guest_dir` (e.g. `filesDir/guest`).
#[cfg_attr(not(test), allow(dead_code))]
pub fn select_x86_64(guest_dir: &Path, rootfs: &Path) -> ShimSource {
    let shipped = guest_dir.join(EVDEV_X86_64_SHIPPED_NAME);
    if shipped.is_file() {
        return ShimSource::Shipped {
            host: shipped.to_string_lossy().into_owned(),
            guest: EVDEV_X86_64_GUEST_PATH.to_owned(),
        };
    }
    if rootfs
        .join(EVDEV_X86_64_ROOTFS_FALLBACK_PATH.trim_start_matches('/'))
        .is_file()
    {
        ShimSource::RootfsFallback
    } else {
        ShimSource::Missing
    }
}

/// Stage the x86_64 evdev shim directly inside `runtime_dir` (`files/guest/run`, already bound
/// by PRoot at `/run/lunet`) instead of adding a nested PRoot `-b` file bind on top of
/// `/run/lunet`.
///
/// PRoot's `glue.c` creates a 0-byte mode-0000 mountpoint stub inside the parent bound directory
/// when a nested file bind targets a path under an already-bound directory; under FEX's x86_64
/// `ld.so`, that breaks `LD_PRELOAD=/run/lunet/liblunet-evdev-x86_64.so`. Copying the shim
/// atomically into `runtime_dir` with mode `0755` exposes it directly at [`EVDEV_X86_64_GUEST_PATH`]
/// with no nested PRoot bind and cleans up any leftover 0-byte stub.
pub fn stage_x86_64_into_runtime(
    guest_dir: &Path,
    runtime_dir: &Path,
    rootfs: &Path,
) -> std::io::Result<ShimSource> {
    let dest = runtime_dir.join(EVDEV_X86_64_SHIPPED_NAME);
    let shipped = guest_dir.join(EVDEV_X86_64_SHIPPED_NAME);
    let fallback = rootfs.join(EVDEV_X86_64_ROOTFS_FALLBACK_PATH.trim_start_matches('/'));
    let (src, is_shipped) = if shipped.is_file() {
        (shipped, true)
    } else if fallback.is_file() {
        (fallback, false)
    } else {
        let _ = std::fs::remove_file(&dest);
        return Ok(ShimSource::Missing);
    };

    if stage_executable(&src, runtime_dir, EVDEV_X86_64_SHIPPED_NAME)?.is_none() {
        let _ = std::fs::remove_file(&dest);
        return Ok(ShimSource::Missing);
    }
    if is_shipped {
        Ok(ShimSource::Shipped {
            host: dest.to_string_lossy().into_owned(),
            guest: EVDEV_X86_64_GUEST_PATH.to_owned(),
        })
    } else {
        Ok(ShimSource::RootfsFallback)
    }
}

fn stage_executable(
    src: &Path,
    runtime_dir: &Path,
    name: &str,
) -> std::io::Result<Option<std::path::PathBuf>> {
    let dest = runtime_dir.join(name);
    let bytes = std::fs::read(src)?;
    if bytes.is_empty() {
        return Ok(None);
    }

    std::fs::create_dir_all(runtime_dir)?;
    let up_to_date = std::fs::symlink_metadata(&dest).ok().is_some_and(|meta| {
        if !meta.is_file() || meta.len() != bytes.len() as u64 {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if (meta.permissions().mode() & 0o777) != 0o755 {
                return false;
            }
        }
        std::fs::read(&dest).ok().as_deref() == Some(bytes.as_slice())
    });

    if !up_to_date {
        use std::io::Write;
        let tmp = runtime_dir.join(format!(".{name}.tmp"));
        let _ = std::fs::remove_file(&tmp);
        std::fs::File::create_new(&tmp)?.write_all(&bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::rename(&tmp, &dest)?;
    }

    Ok(Some(dest))
}

pub struct InputHelpers {
    pub shim: ShimSource,
    pub daemon: ShimSource,
}

impl InputHelpers {
    pub fn select(native: &Path, rootfs: &Path) -> Self {
        Self {
            shim: select(native, rootfs),
            daemon: select_evdevd(native, rootfs),
        }
    }

    pub fn incomplete(&self) -> bool {
        self.shim == ShimSource::Missing || self.daemon == ShimSource::Missing
    }

    /// The base image isn't leased by a Steam session. Snapshot missing files into
    /// the session directory so an update can't change the binds mid-game.
    pub fn fill_from_base(&mut self, base: &Path, runtime: &Path) -> std::io::Result<()> {
        for (source, guest, name) in [
            (&mut self.shim, GUEST_PATH, SHIPPED_NAME),
            (&mut self.daemon, EVDEVD_GUEST_PATH, EVDEVD_SHIPPED_NAME),
        ] {
            if *source != ShimSource::Missing {
                continue;
            }
            let src = base.join(guest.trim_start_matches('/'));
            if src.is_file()
                && let Some(staged) = stage_executable(&src, runtime, name)?
            {
                *source = ShimSource::BaseImage {
                    host: staged.to_string_lossy().into_owned(),
                    guest: guest.to_owned(),
                };
            }
        }
        Ok(())
    }
}

/// Pick the `lunet-evdevd` copy using the same shipped-wins-over-rootfs rule.
pub fn select_evdevd(native_lib_dir: &Path, rootfs: &Path) -> ShimSource {
    select_named(
        native_lib_dir,
        rootfs,
        EVDEVD_SHIPPED_NAME,
        EVDEVD_GUEST_PATH,
    )
}

/// Pick the `lunet-audio-export` copy using the same shipped-wins-over-rootfs rule.
pub fn select_audio_export(native_lib_dir: &Path, rootfs: &Path) -> ShimSource {
    select_named(
        native_lib_dir,
        rootfs,
        AUDIO_EXPORT_SHIPPED_NAME,
        AUDIO_EXPORT_GUEST_PATH,
    )
}

/// Pick the `lunet-gpu-probe` copy using the same shipped-wins-over-rootfs rule.
pub fn select_gpu_probe(native_lib_dir: &Path, rootfs: &Path) -> ShimSource {
    select_named(
        native_lib_dir,
        rootfs,
        GPU_PROBE_SHIPPED_NAME,
        GPU_PROBE_GUEST_PATH,
    )
}

/// Pick the `liblunet-vk-hexp-format.so` Vulkan implicit layer (shipped wins over rootfs).
pub fn select_vk_hexp_layer(native_lib_dir: &Path, rootfs: &Path) -> ShimSource {
    select_named(
        native_lib_dir,
        rootfs,
        VK_HEXP_LAYER_SHIPPED_NAME,
        VK_HEXP_LAYER_GUEST_PATH,
    )
}

/// Pick the `liblunet-egl-hexp.so` Wayland EGL config format-preference proxy.
pub fn select_egl_hexp_shim(native_lib_dir: &Path, rootfs: &Path) -> ShimSource {
    select_named(
        native_lib_dir,
        rootfs,
        EGL_HEXP_SHIM_SHIPPED_NAME,
        EGL_HEXP_SHIM_GUEST_PATH,
    )
}

/// Pick the `lunet-steam-bridge` AArch64 daemon (shipped wins over rootfs).
pub fn select_steam_bridge(native_lib_dir: &Path, rootfs: &Path) -> ShimSource {
    select_named(
        native_lib_dir,
        rootfs,
        STEAM_BRIDGE_SHIPPED_NAME,
        STEAM_BRIDGE_GUEST_PATH,
    )
}

/// Pick the `liblunet-ntsync.so` userspace `/dev/ntsync` futex library (shipped wins over rootfs).
pub fn select_ntsync_shim(native_lib_dir: &Path, rootfs: &Path) -> ShimSource {
    select_named(
        native_lib_dir,
        rootfs,
        NTSYNC_SHIM_SHIPPED_NAME,
        NTSYNC_SHIM_GUEST_PATH,
    )
}

/// Pick the `liblunet-vfs.so` PRoot-free Native Guest VFS library (shipped wins over rootfs).
pub fn select_vfs_shim(native_lib_dir: &Path, rootfs: &Path) -> ShimSource {
    select_named(
        native_lib_dir,
        rootfs,
        VFS_SHIM_SHIPPED_NAME,
        VFS_SHIM_GUEST_PATH,
    )
}

/// Locate the APK-shipped `liblunet-native-exec.so` W^X helper in `native_lib_dir` if present.
pub fn find_native_exec_helper(native_lib_dir: &Path) -> Option<String> {
    let p = native_lib_dir.join(NATIVE_EXEC_SHIPPED_NAME);
    p.is_file().then(|| p.to_string_lossy().into_owned())
}

/// Pick the `libasound_module_pcm_lunet.so` zero-subprocess ALSA `ioplug` plugin.
pub fn select_alsa_plugin(native_lib_dir: &Path, rootfs: &Path) -> ShimSource {
    select_named(
        native_lib_dir,
        rootfs,
        ALSA_PLUGIN_SHIPPED_NAME,
        ALSA_PLUGIN_GUEST_PATH,
    )
}

/// Pick the `liblunet-vk-bridge.so` glibc Vendor-Vulkan Bridge ICD (shipped wins over rootfs).
pub fn select_vk_bridge_icd(native_lib_dir: &Path, rootfs: &Path) -> ShimSource {
    select_named(
        native_lib_dir,
        rootfs,
        VK_BRIDGE_ICD_SHIPPED_NAME,
        VK_BRIDGE_ICD_GUEST_PATH,
    )
}

/// Locate the APK-shipped Android Bionic `liblunet-vk-host.so` server binary in `native_lib_dir`.
pub fn find_vk_bridge_host(native_lib_dir: &Path) -> Option<String> {
    let p = native_lib_dir.join(VK_BRIDGE_HOST_SHIPPED_NAME);
    p.is_file().then(|| p.to_string_lossy().into_owned())
}

/// Write the Khronos Vulkan ICD JSON manifest into `<runtime_dir>/vk-bridge/icd.json` pointing
/// to `/usr/lib/lunet/liblunet-vk-bridge.so`.
pub fn write_vk_bridge_icd_manifest(runtime_dir: &Path) -> std::io::Result<std::path::PathBuf> {
    let dir = runtime_dir.join(VK_BRIDGE_ICD_RUNTIME_SUBDIR);
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join("icd.json");
    let tmp = dir.join(".icd.json.tmp");
    let body = format!(
        r#"{{
  "file_format_version": "1.0.0",
  "ICD": {{
    "library_path": "{VK_BRIDGE_ICD_GUEST_PATH}",
    "api_version": "1.1.0"
  }}
}}
"#
    );
    let _ = std::fs::remove_file(&tmp);
    std::fs::write(&tmp, body.as_bytes())?;
    std::fs::rename(&tmp, &dest)?;
    Ok(dest)
}

/// Stage an APK-extracted guest asset from `guest_dir/<name>` into `runtime_dir/<name>`
/// (exposed at `guest_path` under `/run/lunet` without nested PRoot file binds).
fn stage_guest_asset_into_runtime(
    guest_dir: &Path,
    runtime_dir: &Path,
    shipped_name: &str,
    guest_path: &str,
) -> std::io::Result<ShimSource> {
    let dest = runtime_dir.join(shipped_name);
    let src = guest_dir.join(shipped_name);
    if !src.is_file() {
        let _ = std::fs::remove_file(&dest);
        return Ok(ShimSource::Missing);
    }
    let bytes = std::fs::read(&src)?;
    if bytes.is_empty() {
        let _ = std::fs::remove_file(&dest);
        return Ok(ShimSource::Missing);
    }
    std::fs::create_dir_all(runtime_dir)?;
    let up_to_date = std::fs::metadata(&dest).ok().is_some_and(|meta| {
        if !meta.is_file() || meta.len() != bytes.len() as u64 {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if (meta.permissions().mode() & 0o777) != 0o755 {
                return false;
            }
        }
        std::fs::read(&dest).ok().as_deref() == Some(bytes.as_slice())
    });
    if !up_to_date {
        let tmp = runtime_dir.join(format!(".{shipped_name}.tmp"));
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(&tmp, &bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        }
        let _ = std::fs::remove_file(&dest);
        std::fs::rename(&tmp, &dest)?;
    }
    Ok(ShimSource::Shipped {
        host: dest.to_string_lossy().into_owned(),
        guest: guest_path.to_owned(),
    })
}

/// Stage `lunet-steamclient64.dll` directly into `runtime_dir` (`/run/lunet/lunet-steamclient64.dll`).
pub fn stage_steamclient64_into_runtime(
    guest_dir: &Path,
    runtime_dir: &Path,
) -> std::io::Result<ShimSource> {
    stage_guest_asset_into_runtime(
        guest_dir,
        runtime_dir,
        STEAMCLIENT64_SHIPPED_NAME,
        STEAMCLIENT64_GUEST_PATH,
    )
}

/// Stage `lunet-steam-agent.exe` directly into `runtime_dir` (`/run/lunet/lunet-steam-agent.exe`).
pub fn stage_steam_agent_into_runtime(
    guest_dir: &Path,
    runtime_dir: &Path,
) -> std::io::Result<ShimSource> {
    stage_guest_asset_into_runtime(
        guest_dir,
        runtime_dir,
        STEAM_AGENT_SHIPPED_NAME,
        STEAM_AGENT_GUEST_PATH,
    )
}

/// Build the read-only bind mounts that overlay `winedmo.so` (LGPL FFmpeg demuxer) and
/// `winegstreamer` (GStreamer 1.24 + `gst-libav` H.264/HEVC/VP8/VP9/WMV/AAC decoders) onto an
/// existing ARM64EC Wine component tree that was built without `winegstreamer.so`.
///
/// Leaves SHA-pinned Wine component trees completely untouched (zero in-place mutation) and stays
/// dormant whenever the Wine tree already ships its own `lib/wine/aarch64-unix/winegstreamer.so`.
pub fn wine_media_overlay_binds(
    media_root: &Path,
    wine_host_dir: &Path,
    wine_guest_dir: &str,
) -> Vec<(String, String)> {
    // Only overlay native ARM64/ARM64EC Wine trees that do not already ship winegstreamer.so.
    if !wine_host_dir.join("lib/wine/aarch64-unix/ntdll.so").is_file() {
        return Vec::new();
    }
    if wine_host_dir
        .join("lib/wine/aarch64-unix/winegstreamer.so")
        .is_file()
    {
        return Vec::new();
    }
    let winedmo = media_root.join("aarch64-unix/winedmo.so");
    let gst_so = media_root.join("aarch64-unix/winegstreamer.so");
    let gst_dll64 = media_root.join("aarch64-windows/winegstreamer.dll");
    let gst_dll32 = media_root.join("i386-windows/winegstreamer.dll");
    if !winedmo.is_file() || !gst_so.is_file() || !gst_dll64.is_file() {
        return Vec::new();
    }
    let wine_guest = wine_guest_dir.trim_end_matches('/');
    let mut binds = vec![
        (
            media_root.to_string_lossy().into_owned(),
            WINE_MEDIA_GUEST_DIR.to_owned(),
        ),
        (
            winedmo.to_string_lossy().into_owned(),
            format!("{wine_guest}/lib/wine/aarch64-unix/winedmo.so"),
        ),
        (
            gst_so.to_string_lossy().into_owned(),
            format!("{wine_guest}/lib/wine/aarch64-unix/winegstreamer.so"),
        ),
        (
            gst_dll64.to_string_lossy().into_owned(),
            format!("{wine_guest}/lib/wine/aarch64-windows/winegstreamer.dll"),
        ),
    ];
    if gst_dll32.is_file() {
        binds.push((
            gst_dll32.to_string_lossy().into_owned(),
            format!("{wine_guest}/lib/wine/i386-windows/winegstreamer.dll"),
        ));
    }
    binds
}

/// Upgrade only the exact Wine 11.21 ARM64EC modules the public replacements were built against.
fn legacy_media_modules<'a>(wine: &Path, revisions: &'a [(&str, &str)]) -> Vec<&'a str> {
    let pe_dir = wine.join("lib/wine/aarch64-windows");
    revisions.iter().filter_map(|&(module, sha)| {
        lunet_components::extract::hash_file(&pe_dir.join(module))
            .is_ok_and(|actual| actual == sha).then_some(module)
    }).collect()
}

/// Wine's loader recognizes a builtin by its DOS-header signature. Its installed PE directory
/// precedes WINEDLLPATH, including when a process first finds an old builtin in system32.
fn media_builtin_bind(media: &Path, wine_guest: &str, module: &str) -> Option<(String, String)> {
    use lunet_components::direct_launch::{pe_machine, PeMachine};
    use std::io::Read;
    let source = media.join("aarch64-windows").join(module);
    if !source.symlink_metadata().ok()?.is_file() { return None; }
    let mut header = Vec::new();
    std::fs::File::open(&source).ok()?.take(64 * 1024).read_to_end(&mut header).ok()?;
    let signature = b"Wine builtin DLL\0";
    if pe_machine(&header) != Some(PeMachine::Arm64)
        || header.get(64..64 + signature.len()) != Some(signature.as_slice())
    {
        return None;
    }
    let mut perms = source.metadata().ok()?.permissions();
    if !perms.readonly() {
        perms.set_readonly(true);
        std::fs::set_permissions(&source, perms).ok()?;
    }
    Some((
        source.to_string_lossy().into_owned(),
        format!("{}/lib/wine/aarch64-windows/{module}", wine_guest.trim_end_matches('/')),
    ))
}

/// Expose missing GStreamer support and compatible builtin upgrades in the actual Wine tree.
/// Both native VFS and PRoot use the same file binds. Wine owns prefix creation and DLL order.
pub(crate) fn stage_wine_media_overlay(
    guest_dir: &Path, wine_host_dir: &Path, wine_guest_dir: &str,
) -> std::io::Result<Vec<(String, String)>> {
    let archive = guest_dir.join(WINE_MEDIA_BUNDLE_SHIPPED_NAME);
    if !archive.is_file() { return Ok(Vec::new()); }
    let wine_guest_dir = wine_guest_dir.trim_end_matches('/');
    let Some((wine_host, wine_guest)) = [
        (wine_host_dir.to_path_buf(), wine_guest_dir.to_owned()),
        (wine_host_dir.join("files"), format!("{wine_guest_dir}/files")),
    ].into_iter().find(|(host, _)| host.join("lib/wine/aarch64-unix/ntdll.so").is_file())
    else { return Ok(Vec::new()); };

    let modules = legacy_media_modules(&wine_host, LEGACY_MEDIA_BUILTINS);
    if modules.is_empty() && wine_host.join("lib/wine/aarch64-unix/winegstreamer.so").is_file() {
        return Ok(Vec::new());
    }
    let dest = guest_dir.join(WINE_MEDIA_UNPACK_SUBDIR);
    let sha = lunet_components::extract::hash_file(&archive)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    lunet_components::extract::unpack(&archive, &sha, &dest, &|| false)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    let mut binds = wine_media_overlay_binds(&dest, &wine_host, &wine_guest);
    binds.extend(modules.into_iter().filter_map(|m| media_builtin_bind(&dest, &wine_guest, m)));
    Ok(binds)
}

/// Unpack `guest_dir/dxvk-sarek-arm64ec.tar.zst` (idempotently via content SHA-256 stamp) and
/// return the unpacked DXVK-Sarek directory if it provides `arm64ec/d3d11.dll`.
#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
pub fn stage_dxvk_sarek_bundle(guest_dir: &Path) -> std::io::Result<Option<std::path::PathBuf>> {
    let archive = guest_dir.join(DXVK_SAREK_BUNDLE_SHIPPED_NAME);
    if !archive.is_file() {
        return Ok(None);
    }
    let dest = guest_dir.join(DXVK_SAREK_UNPACK_SUBDIR);
    let sha = lunet_components::extract::hash_file(&archive)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    lunet_components::extract::unpack(&archive, &sha, &dest, &|| false)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    if dest.join("arm64ec/d3d11.dll").is_file() {
        Ok(Some(dest))
    } else {
        Ok(None)
    }
}

/// Write the Vulkan implicit layer manifest JSON into `<runtime_dir>/vk-layers/` so the guest
/// Vulkan loader discovers `VK_LAYER_LUNET_hexp_format` via `VK_ADD_IMPLICIT_LAYER_PATH`.
pub fn write_vk_hexp_layer_manifest(runtime_dir: &Path) -> std::io::Result<std::path::PathBuf> {
    let dir = runtime_dir.join(VK_LAYERS_RUNTIME_SUBDIR);
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join("lunet_vk_hexp_format.json");
    let tmp = dir.join(".lunet_vk_hexp_format.json.tmp");
    let body = format!(
        r#"{{
  "file_format_version": "1.2.0",
  "layer": {{
    "name": "VK_LAYER_LUNET_hexp_format",
    "type": "GLOBAL",
    "library_path": "{VK_HEXP_LAYER_GUEST_PATH}",
    "api_version": "1.4.0",
    "implementation_version": "1",
    "description": "Filter Vulkan surface formats to Lunet host-export allocatable fourccs",
    "functions": {{
      "vkNegotiateLoaderLayerInterfaceVersion": "vkNegotiateLoaderLayerInterfaceVersion",
      "vkGetInstanceProcAddr": "lunet_vkGetInstanceProcAddr",
      "vkGetDeviceProcAddr": "lunet_vkGetDeviceProcAddr",
      "vk_layerGetPhysicalDeviceProcAddr": "lunet_vkGetPhysicalDeviceProcAddr"
    }},
    "disable_environment": {{
      "LUNET_VK_HEXP_FORMAT_FILTER": "0"
    }}
  }}
}}
"#
    );
    let _ = std::fs::remove_file(&tmp);
    std::fs::write(&tmp, body.as_bytes())?;
    std::fs::rename(&tmp, &dest)?;
    Ok(dest)
}

fn select_named(
    native_lib_dir: &Path,
    rootfs: &Path,
    shipped_name: &str,
    guest_path: &str,
) -> ShimSource {
    let shipped = native_lib_dir.join(shipped_name);
    if shipped.is_file() {
        return ShimSource::Shipped {
            host: shipped.to_string_lossy().into_owned(),
            guest: guest_path.to_owned(),
        };
    }
    if rootfs.join(guest_path.trim_start_matches('/')).is_file() {
        ShimSource::RootfsFallback
    } else {
        ShimSource::Missing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("lunet-evdev-shim-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn shipped_copy_wins_over_rootfs_copy() {
        let root = scratch("both");
        let (native, rootfs) = (root.join("lib"), root.join("rootfs"));
        std::fs::create_dir_all(rootfs.join("usr/lib")).unwrap();
        std::fs::create_dir_all(&native).unwrap();
        std::fs::write(rootfs.join("usr/lib/liblunet-evdev.so"), b"manual").unwrap();
        std::fs::write(native.join(SHIPPED_NAME), b"shipped").unwrap();
        let source = select(&native, &rootfs);
        assert_eq!(source.label(), "shipped");
        let (host, guest) = source.bind().unwrap();
        assert_eq!(std::fs::read(host).unwrap(), b"shipped");
        assert_eq!(guest, GUEST_PATH);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rootfs_copy_is_fallback_only_without_shipped_copy() {
        let root = scratch("fallback");
        let (native, rootfs) = (root.join("lib"), root.join("rootfs"));
        std::fs::create_dir_all(rootfs.join("usr/lib")).unwrap();
        std::fs::create_dir_all(&native).unwrap();
        assert_eq!(select(&native, &rootfs), ShimSource::Missing);
        std::fs::write(rootfs.join("usr/lib/liblunet-evdev.so"), b"manual").unwrap();
        let source = select(&native, &rootfs);
        assert_eq!(source, ShimSource::RootfsFallback);
        assert_eq!(source.bind(), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shipped_gpu_probe_is_bound_at_the_gate_path() {
        let root = scratch("gpu-probe");
        let (native, rootfs) = (root.join("lib"), root.join("rootfs"));
        std::fs::create_dir_all(&native).unwrap();
        std::fs::create_dir_all(&rootfs).unwrap();
        assert_eq!(select_gpu_probe(&native, &rootfs), ShimSource::Missing);
        std::fs::write(native.join(GPU_PROBE_SHIPPED_NAME), b"probe").unwrap();
        let (host, guest) = select_gpu_probe(&native, &rootfs).bind().unwrap();
        assert_eq!(std::fs::read(host).unwrap(), b"probe");
        assert_eq!(guest, GPU_PROBE_GUEST_PATH);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn steam_input_only_stages_missing_helpers_without_modifying_either_image() {
        let root = scratch("input");
        let (native, runtime) = (root.join("apk"), root.join("run"));
        let (steam, base) = (root.join("steam"), root.join("base"));
        std::fs::create_dir_all(&native).unwrap();
        std::fs::create_dir_all(steam.join("usr/lib")).unwrap();
        std::fs::create_dir_all(base.join("usr/lib/lunet")).unwrap();
        let image_shim = steam.join("usr/lib/liblunet-evdev.so");
        let base_daemon = base.join("usr/lib/lunet/lunet-evdevd");
        std::fs::write(&image_shim, b"steam").unwrap();
        std::fs::write(base.join("usr/lib/liblunet-evdev.so"), b"other").unwrap();
        std::fs::write(&base_daemon, b"input").unwrap();
        let mut input = InputHelpers::select(&native, &steam);
        assert!(input.incomplete());
        input.fill_from_base(&base, &runtime).unwrap();
        assert!(!input.incomplete());
        assert_eq!(input.shim, ShimSource::RootfsFallback);
        assert_eq!(std::fs::read(&image_shim).unwrap(), b"steam");
        assert!(!steam.join("usr/lib/lunet").exists());
        let (host, guest) = input.daemon.bind().unwrap();
        assert_eq!(guest, EVDEVD_GUEST_PATH);
        assert_eq!(input.daemon.label(), "base_image");
        assert_eq!(std::fs::read(&base_daemon).unwrap(), b"input");
        std::fs::write(&base_daemon, b"newer").unwrap();
        assert_eq!(std::fs::read(&host).unwrap(), b"input");
        std::fs::write(native.join(SHIPPED_NAME), b"apk").unwrap();
        let mut next = InputHelpers::select(&native, &steam);
        next.fill_from_base(&base, &runtime).unwrap();
        assert_eq!(std::fs::read(next.shim.bind().unwrap().0).unwrap(), b"apk");
        assert_eq!(std::fs::read(&host).unwrap(), b"newer");
        std::fs::remove_file(base_daemon).unwrap();
        let mut absent = InputHelpers::select(&native, &steam);
        absent.fill_from_base(&base, &runtime).unwrap();
        assert_eq!(absent.daemon, ShimSource::Missing);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn shipped_evdevd_wins_over_rootfs_copy() {
        let root = scratch("evdevd-both");
        let (native, rootfs) = (root.join("lib"), root.join("rootfs"));
        std::fs::create_dir_all(rootfs.join("usr/lib/lunet")).unwrap();
        std::fs::create_dir_all(&native).unwrap();
        std::fs::write(rootfs.join("usr/lib/lunet/lunet-evdevd"), b"manual").unwrap();
        std::fs::write(native.join(EVDEVD_SHIPPED_NAME), b"shipped-evdevd").unwrap();
        let source = select_evdevd(&native, &rootfs);
        assert_eq!(source.label(), "shipped");
        let (host, guest) = source.bind().unwrap();
        assert_eq!(std::fs::read(host).unwrap(), b"shipped-evdevd");
        assert_eq!(guest, EVDEVD_GUEST_PATH);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shipped_audio_export_wins_over_rootfs_copy() {
        let root = scratch("audio-export");
        let (native, rootfs) = (root.join("lib"), root.join("rootfs"));
        std::fs::create_dir_all(rootfs.join("usr/local/bin")).unwrap();
        std::fs::create_dir_all(&native).unwrap();
        assert_eq!(select_audio_export(&native, &rootfs), ShimSource::Missing);
        std::fs::write(rootfs.join("usr/local/bin/lunet-audio-export"), b"rootfs").unwrap();
        assert_eq!(select_audio_export(&native, &rootfs), ShimSource::RootfsFallback);
        std::fs::write(native.join(AUDIO_EXPORT_SHIPPED_NAME), b"shipped-audio").unwrap();
        let source = select_audio_export(&native, &rootfs);
        assert_eq!(source.label(), "shipped");
        let (host, guest) = source.bind().unwrap();
        assert_eq!(std::fs::read(host).unwrap(), b"shipped-audio");
        assert_eq!(guest, AUDIO_EXPORT_GUEST_PATH);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shipped_x86_64_shim_is_bound_at_x86_64_path() {
        let root = scratch("evdev-x86-64");
        let (guest_dir, rootfs) = (root.join("guest"), root.join("rootfs"));
        std::fs::create_dir_all(rootfs.join("usr/lib")).unwrap();
        std::fs::create_dir_all(&guest_dir).unwrap();
        assert_eq!(select_x86_64(&guest_dir, &rootfs), ShimSource::Missing);
        std::fs::write(rootfs.join("usr/lib/liblunet-evdev-x86_64.so"), b"legacy").unwrap();
        assert_eq!(select_x86_64(&guest_dir, &rootfs), ShimSource::RootfsFallback);
        std::fs::write(guest_dir.join(EVDEV_X86_64_SHIPPED_NAME), b"x64-shim").unwrap();
        let (host, guest) = select_x86_64(&guest_dir, &rootfs).bind().unwrap();
        assert_eq!(std::fs::read(host).unwrap(), b"x64-shim");
        assert_eq!(guest, EVDEV_X86_64_GUEST_PATH);
        assert!(
            guest.starts_with("/run/lunet/"),
            "x86_64 shim must sit outside FEX's /usr/lib overlay: {guest}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stage_x86_64_into_runtime_replaces_zero_byte_stub_and_cleans_missing() {
        let root = scratch("evdev-x86-64-stage");
        let (guest_dir, runtime_dir, rootfs) = (
            root.join("guest"),
            root.join("guest/run"),
            root.join("rootfs"),
        );
        std::fs::create_dir_all(rootfs.join("usr/lib")).unwrap();
        std::fs::create_dir_all(&runtime_dir).unwrap();

        // Simulate a leftover 0-byte PRoot glue stub in runtime_dir.
        let staged = runtime_dir.join(EVDEV_X86_64_SHIPPED_NAME);
        std::fs::write(&staged, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o000)).unwrap();
        }

        // Missing source cleans up the stale 0-byte stub.
        assert_eq!(
            stage_x86_64_into_runtime(&guest_dir, &runtime_dir, &rootfs).unwrap(),
            ShimSource::Missing
        );
        assert!(!staged.exists());

        // Rootfs fallback stages directly into runtime_dir.
        std::fs::write(rootfs.join("usr/lib/liblunet-evdev-x86_64.so"), b"legacy-x64").unwrap();
        assert_eq!(
            stage_x86_64_into_runtime(&guest_dir, &runtime_dir, &rootfs).unwrap(),
            ShimSource::RootfsFallback
        );
        assert_eq!(std::fs::read(&staged).unwrap(), b"legacy-x64");

        // APK-shipped copy replaces rootfs fallback in runtime_dir atomically.
        std::fs::write(guest_dir.join(EVDEV_X86_64_SHIPPED_NAME), b"shipped-x64-v2").unwrap();
        let source = stage_x86_64_into_runtime(&guest_dir, &runtime_dir, &rootfs).unwrap();
        assert_eq!(source.label(), "shipped");
        let (host, guest) = source.bind().unwrap();
        assert_eq!(Path::new(&host), staged.as_path());
        assert_eq!(guest, EVDEV_X86_64_GUEST_PATH);
        assert_eq!(std::fs::read(&staged).unwrap(), b"shipped-x64-v2");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&staged).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o755);
        }

        // Idempotent second call keeps the staged file intact.
        let again = stage_x86_64_into_runtime(&guest_dir, &runtime_dir, &rootfs).unwrap();
        assert_eq!(again, source);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shipped_vk_hexp_layer_and_manifest_round_trip() {
        let root = scratch("vk-hexp-layer");
        let (native, rootfs, runtime) = (root.join("lib"), root.join("rootfs"), root.join("run"));
        std::fs::create_dir_all(&native).unwrap();
        std::fs::create_dir_all(&rootfs).unwrap();
        std::fs::create_dir_all(&runtime).unwrap();
        assert_eq!(select_vk_hexp_layer(&native, &rootfs), ShimSource::Missing);
        std::fs::write(native.join(VK_HEXP_LAYER_SHIPPED_NAME), b"layer").unwrap();
        let (host, guest) = select_vk_hexp_layer(&native, &rootfs).bind().unwrap();
        assert_eq!(std::fs::read(host).unwrap(), b"layer");
        assert_eq!(guest, VK_HEXP_LAYER_GUEST_PATH);
        let manifest = write_vk_hexp_layer_manifest(&runtime).unwrap();
        let json = std::fs::read_to_string(&manifest).unwrap();
        assert!(json.contains("VK_LAYER_LUNET_hexp_format"));
        assert!(json.contains(VK_HEXP_LAYER_GUEST_PATH));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shipped_steam_bridge_daemon_and_win64_assets_round_trip() {
        let root = scratch("steam-bridge");
        let (native, rootfs, guest, runtime) = (
            root.join("lib"),
            root.join("rootfs"),
            root.join("guest"),
            root.join("guest/run"),
        );
        std::fs::create_dir_all(&native).unwrap();
        std::fs::create_dir_all(&rootfs).unwrap();
        std::fs::create_dir_all(&runtime).unwrap();

        assert_eq!(select_steam_bridge(&native, &rootfs), ShimSource::Missing);
        std::fs::write(native.join(STEAM_BRIDGE_SHIPPED_NAME), b"bridge-elf").unwrap();
        let (host, gpath) = select_steam_bridge(&native, &rootfs).bind().unwrap();
        assert_eq!(std::fs::read(host).unwrap(), b"bridge-elf");
        assert_eq!(gpath, STEAM_BRIDGE_GUEST_PATH);

        assert_eq!(
            stage_steamclient64_into_runtime(&guest, &runtime).unwrap(),
            ShimSource::Missing
        );
        std::fs::write(guest.join(STEAMCLIENT64_SHIPPED_NAME), b"MZdll").unwrap();
        let dll = stage_steamclient64_into_runtime(&guest, &runtime).unwrap();
        assert_eq!(dll.label(), "shipped");
        assert_eq!(std::fs::read(runtime.join(STEAMCLIENT64_SHIPPED_NAME)).unwrap(), b"MZdll");

        std::fs::write(guest.join(STEAM_AGENT_SHIPPED_NAME), b"MZexe").unwrap();
        let exe = stage_steam_agent_into_runtime(&guest, &runtime).unwrap();
        assert_eq!(exe.label(), "shipped");
        assert_eq!(std::fs::read(runtime.join(STEAM_AGENT_SHIPPED_NAME)).unwrap(), b"MZexe");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shipped_ntsync_vfs_and_alsa_plugin_follow_shipped_wins_rule() {
        let root = scratch("ntsync-vfs-alsa");
        let (native, rootfs) = (root.join("lib"), root.join("rootfs"));
        std::fs::create_dir_all(&native).unwrap();
        std::fs::create_dir_all(rootfs.join("usr/lib/alsa-lib")).unwrap();

        assert_eq!(select_ntsync_shim(&native, &rootfs), ShimSource::Missing);
        assert_eq!(select_vfs_shim(&native, &rootfs), ShimSource::Missing);
        assert_eq!(select_alsa_plugin(&native, &rootfs), ShimSource::Missing);

        // Rootfs copies work as fallback when APK copies are absent.
        std::fs::write(rootfs.join("usr/lib/liblunet-ntsync.so"), b"rf-ntsync").unwrap();
        std::fs::write(rootfs.join("usr/lib/liblunet-vfs.so"), b"rf-vfs").unwrap();
        std::fs::write(
            rootfs.join("usr/lib/alsa-lib/libasound_module_pcm_lunet.so"),
            b"rf-alsa",
        )
        .unwrap();
        assert_eq!(select_ntsync_shim(&native, &rootfs), ShimSource::RootfsFallback);
        assert_eq!(select_vfs_shim(&native, &rootfs), ShimSource::RootfsFallback);
        assert_eq!(select_alsa_plugin(&native, &rootfs), ShimSource::RootfsFallback);

        // APK-shipped copies win over rootfs copies.
        std::fs::write(native.join(NTSYNC_SHIM_SHIPPED_NAME), b"apk-ntsync").unwrap();
        std::fs::write(native.join(VFS_SHIM_SHIPPED_NAME), b"apk-vfs").unwrap();
        std::fs::write(native.join(ALSA_PLUGIN_SHIPPED_NAME), b"apk-alsa").unwrap();
        assert_eq!(
            select_ntsync_shim(&native, &rootfs).bind().unwrap().1,
            NTSYNC_SHIM_GUEST_PATH
        );
        assert_eq!(
            select_vfs_shim(&native, &rootfs).bind().unwrap().1,
            VFS_SHIM_GUEST_PATH
        );
        assert_eq!(
            select_alsa_plugin(&native, &rootfs).bind().unwrap().1,
            ALSA_PLUGIN_GUEST_PATH
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn vk_bridge_icd_host_and_manifest_contract() {
        let root = scratch("vk-bridge");
        let (native, rootfs, runtime) = (root.join("lib"), root.join("rootfs"), root.join("run"));
        std::fs::create_dir_all(&native).unwrap();
        std::fs::create_dir_all(&rootfs).unwrap();
        std::fs::create_dir_all(&runtime).unwrap();

        assert_eq!(select_vk_bridge_icd(&native, &rootfs), ShimSource::Missing);
        assert_eq!(find_vk_bridge_host(&native), None);

        std::fs::write(native.join(VK_BRIDGE_ICD_SHIPPED_NAME), b"icd-elf").unwrap();
        std::fs::write(native.join(VK_BRIDGE_HOST_SHIPPED_NAME), b"host-elf").unwrap();
        let (host, guest) = select_vk_bridge_icd(&native, &rootfs).bind().unwrap();
        assert_eq!(std::fs::read(&host).unwrap(), b"icd-elf");
        assert_eq!(guest, VK_BRIDGE_ICD_GUEST_PATH);
        assert!(find_vk_bridge_host(&native).is_some());

        let manifest = write_vk_bridge_icd_manifest(&runtime).unwrap();
        let text = std::fs::read_to_string(&manifest).unwrap();
        assert!(text.contains(VK_BRIDGE_ICD_GUEST_PATH));
        assert!(text.contains("\"api_version\": \"1.1.0\""));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wine_media_overlay_applies_only_when_arm64_wine_lacks_winegstreamer() {
        let root = scratch("wine-media");
        let media = root.join("wine-media");
        let wine = root.join("wine-tree");
        std::fs::create_dir_all(media.join("aarch64-unix")).unwrap();
        std::fs::create_dir_all(media.join("aarch64-windows")).unwrap();
        std::fs::create_dir_all(media.join("i386-windows")).unwrap();
        std::fs::write(media.join("aarch64-unix/winedmo.so"), b"ffmpeg-dmo").unwrap();
        std::fs::write(media.join("aarch64-unix/winegstreamer.so"), b"gst-so").unwrap();
        std::fs::write(media.join("aarch64-windows/winegstreamer.dll"), b"gst-64").unwrap();
        std::fs::write(media.join("i386-windows/winegstreamer.dll"), b"gst-32").unwrap();

        // Not an ARM64 Wine tree (no ntdll.so) -> stays dormant.
        assert!(wine_media_overlay_binds(&media, &wine, "/opt/lunet/wine").is_empty());

        // ARM64 Wine tree without winegstreamer.so -> produces all 5 binds.
        std::fs::create_dir_all(wine.join("lib/wine/aarch64-unix")).unwrap();
        std::fs::write(wine.join("lib/wine/aarch64-unix/ntdll.so"), b"ntdll").unwrap();
        let binds = wine_media_overlay_binds(&media, &wine, "/opt/lunet/wine");
        assert_eq!(binds.len(), 5);
        assert_eq!(binds[0].1, WINE_MEDIA_GUEST_DIR);
        assert_eq!(binds[1].1, "/opt/lunet/wine/lib/wine/aarch64-unix/winedmo.so");
        assert_eq!(binds[2].1, "/opt/lunet/wine/lib/wine/aarch64-unix/winegstreamer.so");
        assert_eq!(binds[3].1, "/opt/lunet/wine/lib/wine/aarch64-windows/winegstreamer.dll");
        assert_eq!(binds[4].1, "/opt/lunet/wine/lib/wine/i386-windows/winegstreamer.dll");

        // Wine tree already shipping winegstreamer.so natively -> stays dormant.
        std::fs::write(wine.join("lib/wine/aarch64-unix/winegstreamer.so"), b"native").unwrap();
        assert!(wine_media_overlay_binds(&media, &wine, "/opt/lunet/wine").is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn public_wine_builtins_upgrade_independently_and_bind_only_the_install_tree() {
        use std::fs;
        let root = scratch("wine-builtin-media");
        let wine = root.join("wine");
        let media = root.join("media");
        let installed = wine.join("lib/wine/aarch64-windows");
        let assets = media.join("aarch64-windows");
        fs::create_dir_all(&installed).unwrap();
        fs::create_dir_all(&assets).unwrap();
        fs::write(installed.join("mfreadwrite.dll"), b"stock reader").unwrap();
        fs::write(installed.join("msvproc.dll"), b"stock processor").unwrap();
        let sha = |name: &str| lunet_components::extract::hash_file(&installed.join(name)).unwrap();
        let (reader_sha, processor_sha) = (sha("mfreadwrite.dll"), sha("msvproc.dll"));
        let revisions = [("mfreadwrite.dll", reader_sha.as_str()), ("msvproc.dll", processor_sha.as_str())];
        let plan = || legacy_media_modules(&wine, &revisions).into_iter()
            .filter_map(|m| media_builtin_bind(&media, "/opt/lunet/wine/", m)).collect::<Vec<_>>();

        assert!(plan().is_empty());
        let mut pe = [0u8; 160];
        pe[..2].copy_from_slice(b"MZ");
        pe[0x3c] = 0x60;
        pe[0x60..0x64].copy_from_slice(b"PE\0\0");
        pe[0x64..0x66].copy_from_slice(&0xaa64u16.to_le_bytes());
        let reader = assets.join("mfreadwrite.dll");
        let processor = assets.join("msvproc.dll");
        fs::write(&reader, pe).unwrap();
        assert!(plan().is_empty(), "an ordinary app-local PE is not a Wine builtin");
        pe[64..81].copy_from_slice(b"Wine builtin DLL\0");
        fs::write(&reader, pe).unwrap();
        let writer = reader.metadata().unwrap().permissions();
        assert_eq!(plan(), [(reader.to_string_lossy().into_owned(), "/opt/lunet/wine/lib/wine/aarch64-windows/mfreadwrite.dll".to_owned())]);
        assert!(reader.metadata().unwrap().permissions().readonly());
        pe[0x64..0x66].copy_from_slice(&0x8664u16.to_le_bytes());
        fs::write(&processor, pe).unwrap();
        assert_eq!(plan().len(), 1, "a wrong-architecture processor does not disable the reader");
        pe[0x64..0x66].copy_from_slice(&0xaa64u16.to_le_bytes());
        fs::write(&processor, pe).unwrap();
        assert_eq!(plan().len(), 2);
        fs::write(installed.join("mfreadwrite.dll"), b"user Wine build").unwrap();
        assert_eq!(plan(), [(processor.to_string_lossy().into_owned(), "/opt/lunet/wine/lib/wine/aarch64-windows/msvproc.dll".to_owned())]);
        assert_eq!(fs::read(installed.join("msvproc.dll")).unwrap(), b"stock processor");
        fs::set_permissions(reader, writer.clone()).unwrap();
        fs::set_permissions(processor, writer).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dxvk_sarek_bundle_absent_returns_none_and_corrupt_errors() {
        let root = scratch("dxvk-sarek-bundle");
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(stage_dxvk_sarek_bundle(&root).unwrap(), None);

        std::fs::write(root.join(DXVK_SAREK_BUNDLE_SHIPPED_NAME), b"not-a-zst").unwrap();
        assert!(stage_dxvk_sarek_bundle(&root).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }
}
