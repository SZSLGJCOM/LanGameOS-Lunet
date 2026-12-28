//! Wine + DXVK + PanVK backend contract (validated on K50 Pro / Mali-G710, 2026-10-26).
//!
//! Wine 10.0 (Debian arm64 `wine64` 10.0~repack-6) runs D3D11 through DXVK v3.1.1 on Mesa PanVK
//! (`panvk 26.2.99`) inside an app sandbox. Three binary patches are required; their byte-level
//! apply/verify lives here so the platform layer only has to read files and hash them.
//! Log parsing lives in [`crate::wine_dxvk_log`]. See `docs/lunet-pc-runtime.md` §5.3.

use crate::manifest::{ManifestError, Sha256Digest};

/// Why a deployed file was altered from its upstream bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileOrigin {
    /// Byte-identical to the upstream package.
    Upstream,
    /// Upstream file with one [`PatchId`] applied.
    Patched(PatchId),
    /// Upstream ELF re-linked with patchelf: `PT_INTERP` = `<root>/ld-linux-aarch64.so.1`,
    /// `RUNPATH` = `<root>/lib`, extra `DT_NEEDED` = `lunet-tmpdirshim.so` ([`PatchId::TmpdirShim`]).
    Relinked,
    /// Built by Lunet (shim, PanVK build, ICD manifest).
    Lunet,
}

/// Known binary patches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchId {
    /// Clear BTI in the `ntdll.so` GNU property note.
    ///
    /// `__wine_syscall_dispatcher` has no `bti` landing pad, so with BTI enforced the kernel
    /// raises `SIGILL ILL_ILLOPC` on every syscall return and wineboot loops forever.
    NtdllBtiStrip,
    /// Rename `VK_WINE_nulldrv_surface` to `VK_EXT_headless_surface` in `win32u.so`.
    ///
    /// wine-10.0 `dlls/win32u/vulkan.c:581` asks the host ICD for a Wine-only instance
    /// extension when no display driver is loaded; PanVK rejects it with
    /// `VK_ERROR_EXTENSION_NOT_PRESENT` (`res=-7`). The headless surface keeps the same length.
    Win32uHeadlessSurface,
    /// `lunet-tmpdirshim.so` (DT_NEEDED of wine64/wineserver64), built from Lunet source.
    ///
    /// * `secure_getenv("TMPDIR")` returns a `strdup` copy so the app-private tmp is honoured.
    /// * `mprotect(PROT_EXEC)` failing with `EACCES` (app data is mounted so that PE `.text`
    ///   mappings cannot become executable) copies the range into anonymous pages and retries.
    TmpdirShim,
}

/// One file of the on-device deployment, relative to the deploy root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeployFile {
    pub rel_path: &'static str,
    pub size: u64,
    pub sha256_hex: &'static str,
    pub origin: FileOrigin,
}

const fn file(
    rel_path: &'static str,
    size: u64,
    sha256_hex: &'static str,
    origin: FileOrigin,
) -> DeployFile {
    DeployFile {
        rel_path,
        size,
        sha256_hex,
        origin,
    }
}

/// Pinned files of the validated deployment (sizes and digests read on the device).
///
/// DXVK v3.1.1 `d3d11.dll`/`dxgi.dll` (aarch64 build) sit beside the game executable and are
/// selected with `WINEDLLOVERRIDES=d3d11,dxgi=n,b`; `test/` is the validated working directory.
pub const DEPLOY_FILES: &[DeployFile] = &[
    file(
        "ld-linux-aarch64.so.1",
        201_344,
        "1b882eddacd494b060413a8aa4f0a4754ee3f84775e68cecbf8a86092b59cca6",
        FileOrigin::Upstream,
    ),
    file(
        "lib/libvulkan.so.1",
        592_496,
        "22b6ce3145007566e3e47ce1f379135ba9b83e734cba2edc2d0c3e1b28ffeea7",
        FileOrigin::Upstream,
    ),
    // Guest glibc PanVK ICD (Wine/DXVK). Dual-track with the Verified Android/Bionic ICD
    // (`ANDROID_ICD_FILE` / `VERIFIED_MALI_ANDROID_ICD_*`); never ship Bionic here.
    file(
        "lib/libvulkan_panfrost.so",
        35_833_320,
        "1b57d135e3b60f8ca898233fc0ff6ed3d25fe40aad220f60948aa0839feafc2f",
        FileOrigin::Lunet,
    ),
    file(
        "lib/lunet-tmpdirshim.so",
        69_920,
        "a5e98539444840d2441aabb6c5d53a7924df9440bb69fea54202c84b4191773e",
        FileOrigin::Lunet,
    ),
    file(
        "icd.json",
        151,
        "270a6e4a57bb3c057ee38b3c363ddd8820de33ed4362c9b7ac21e66e0db0dea5",
        FileOrigin::Lunet,
    ),
    file(
        "wine/usr/lib/wine/wine64",
        393_729,
        "49aa10573a8b900df87ea203e01745125e5e994cd620796ad44169ad11ed508e",
        FileOrigin::Relinked,
    ),
    file(
        "wine/usr/lib/wine/wineserver64",
        1_049_961,
        "f86f605fdd0c80bb542a4bcaf350ac929f4b334d1570006b201eb8c015933536",
        FileOrigin::Relinked,
    ),
    file(
        "wine/usr/lib/aarch64-linux-gnu/wine/aarch64-unix/ntdll.so",
        527_744,
        "a7c4df7a9dfdbc25e31f083913b820c61ce9f392ce546d44eb7a46176e84da19",
        FileOrigin::Patched(PatchId::NtdllBtiStrip),
    ),
    file(
        "wine/usr/lib/aarch64-linux-gnu/wine/aarch64-unix/win32u.so",
        1_367_912,
        "c33589935e0f030c4f19f0ad665fbc304c2e1c33f9d7a11834605e027111c80c",
        FileOrigin::Patched(PatchId::Win32uHeadlessSurface),
    ),
    file(
        "wine/usr/lib/aarch64-linux-gnu/wine/aarch64-unix/winevulkan.so",
        788_592,
        "2d2fbb07b6d5cf97a91c57ab28bf2a3c013b68129169f8c50ec0200de3099832",
        FileOrigin::Upstream,
    ),
    file(
        "test/d3d11.dll",
        7_438_336,
        "f44b264846d04ffd09edfa4614e3f69e5f7a1b9aa9636c0afc3540d2f303ca5c",
        FileOrigin::Upstream,
    ),
    file(
        "test/dxgi.dll",
        5_062_656,
        "b53491301b9cd68a79457c31c3d68658c3a5e6518d990515b1b576b68226393a",
        FileOrigin::Upstream,
    ),
];

/// Upstream digests of the two patched files, for verifying the input before patching.
pub const NTDLL_UPSTREAM_SHA256: &str =
    "8c2196ee32df9cedfb8f27617953ae5c9fe2d287c69045e07b79cc15b33eaf01";
pub const WIN32U_UPSTREAM_SHA256: &str =
    "4287b44a2ce78296c78d8f31c1f20fe3e4cf4040322eb0559bb9403beb9f6d74";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeployError {
    UnknownFile(String),
    Manifest(ManifestError),
    SizeMismatch {
        rel_path: &'static str,
        expected: u64,
        actual: u64,
    },
    DigestMismatch {
        rel_path: &'static str,
    },
}

impl From<ManifestError> for DeployError {
    fn from(e: ManifestError) -> Self {
        Self::Manifest(e)
    }
}


/// Verified Android/Bionic PanVK ICD pin (App jniLibs / probe track).
///
/// Distinct from [`DEPLOY_FILES`] `lib/libvulkan_panfrost.so` (guest **glibc**). Packaged as
/// [`crate::driver_plan::VERIFIED_MALI_ANDROID_ICD_JNI_NAME`] under `jniLibs/arm64-v8a`.
pub const ANDROID_ICD_FILE: DeployFile = file(
    "android/libvulkan_panfrost.so",
    35_676_632,
    "df3793e8f7b4766c2bba45d44872e7b9b65dfbff23e87f42f1f7cbedcfd6ed0d",
    FileOrigin::Lunet,
);

/// Checks a measured (size, digest) against the Verified Android ICD pin.
pub fn verify_android_icd(size: u64, digest: &Sha256Digest) -> Result<(), DeployError> {
    if ANDROID_ICD_FILE.size != size {
        return Err(DeployError::SizeMismatch {
            rel_path: ANDROID_ICD_FILE.rel_path,
            expected: ANDROID_ICD_FILE.size,
            actual: size,
        });
    }
    if Sha256Digest::from_hex(ANDROID_ICD_FILE.sha256_hex)? != *digest {
        return Err(DeployError::DigestMismatch {
            rel_path: ANDROID_ICD_FILE.rel_path,
        });
    }
    Ok(())
}

/// Looks up a pinned file.
pub fn deploy_file(rel_path: &str) -> Option<&'static DeployFile> {
    DEPLOY_FILES.iter().find(|f| f.rel_path == rel_path)
}

/// Checks a measured (size, digest) against the pinned entry. Hashing is the caller's job.
pub fn verify_deployed(
    rel_path: &str,
    size: u64,
    digest: &Sha256Digest,
) -> Result<(), DeployError> {
    let entry =
        deploy_file(rel_path).ok_or_else(|| DeployError::UnknownFile(rel_path.to_owned()))?;
    if entry.size != size {
        return Err(DeployError::SizeMismatch {
            rel_path: entry.rel_path,
            expected: entry.size,
            actual: size,
        });
    }
    if Sha256Digest::from_hex(entry.sha256_hex)? != *digest {
        return Err(DeployError::DigestMismatch {
            rel_path: entry.rel_path,
        });
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchError {
    /// Neither the unpatched nor the patched pattern was found.
    PatternNotFound,
    /// The pattern occurs more than once; refusing to guess.
    Ambiguous(usize),
}

/// Result of applying a patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchOutcome {
    Applied { offset: usize },
    AlreadyApplied { offset: usize },
}

/// `NT_GNU_PROPERTY_TYPE_0` entry header: `pr_type = GNU_PROPERTY_AARCH64_FEATURE_1_AND`, `pr_datasz = 4`.
const AARCH64_FEATURE_1_AND_HEADER: [u8; 8] = [0x00, 0x00, 0x00, 0xc0, 0x04, 0x00, 0x00, 0x00];
const FEATURE_1_BTI: u32 = 1;

fn find_all(haystack: &[u8], needle: &[u8]) -> Vec<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return Vec::new();
    }
    haystack
        .windows(needle.len())
        .enumerate()
        .filter(|(_, w)| *w == needle)
        .map(|(i, _)| i)
        .collect()
}

fn single(offsets: &[usize]) -> Result<Option<usize>, PatchError> {
    match offsets {
        [] => Ok(None),
        [one] => Ok(Some(*one)),
        many => Err(PatchError::Ambiguous(many.len())),
    }
}

fn read_u32_le(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at.checked_add(4)?)?;
    let arr: [u8; 4] = slice.try_into().ok()?;
    Some(u32::from_le_bytes(arr))
}

/// Clears the BTI bit of the AArch64 feature property (on the device: property at 0x248, value at 0x250, 3 -> 2).
/// PAC (bit 1) is kept.
pub fn strip_bti(elf: &mut [u8]) -> Result<PatchOutcome, PatchError> {
    let header_at = single(&find_all(elf, &AARCH64_FEATURE_1_AND_HEADER))?
        .ok_or(PatchError::PatternNotFound)?;
    let value_at = header_at + AARCH64_FEATURE_1_AND_HEADER.len();
    let value = read_u32_le(elf, value_at).ok_or(PatchError::PatternNotFound)?;
    if value & FEATURE_1_BTI == 0 {
        return Ok(PatchOutcome::AlreadyApplied { offset: value_at });
    }
    elf[value_at..value_at + 4].copy_from_slice(&(value & !FEATURE_1_BTI).to_le_bytes());
    Ok(PatchOutcome::Applied { offset: value_at })
}

/// Returns whether the ELF still requests BTI. `None` if it has no AArch64 feature property.
pub fn requests_bti(elf: &[u8]) -> Option<bool> {
    let offsets = find_all(elf, &AARCH64_FEATURE_1_AND_HEADER);
    let [at] = offsets.as_slice() else {
        return None;
    };
    read_u32_le(elf, at + AARCH64_FEATURE_1_AND_HEADER.len()).map(|v| v & FEATURE_1_BTI != 0)
}

pub const NULLDRV_SURFACE_EXT: &[u8] = b"VK_WINE_nulldrv_surface\0";
pub const HEADLESS_SURFACE_EXT: &[u8] = b"VK_EXT_headless_surface\0";
const _: () = assert!(NULLDRV_SURFACE_EXT.len() == HEADLESS_SURFACE_EXT.len());

/// Replaces the single `VK_WINE_nulldrv_surface` string in `win32u.so`, keeping its length.
pub fn patch_headless_surface(so: &mut [u8]) -> Result<PatchOutcome, PatchError> {
    if let Some(offset) = single(&find_all(so, NULLDRV_SURFACE_EXT))? {
        so[offset..offset + HEADLESS_SURFACE_EXT.len()].copy_from_slice(HEADLESS_SURFACE_EXT);
        return Ok(PatchOutcome::Applied { offset });
    }
    match single(&find_all(so, HEADLESS_SURFACE_EXT))? {
        Some(offset) => Ok(PatchOutcome::AlreadyApplied { offset }),
        None => Err(PatchError::PatternNotFound),
    }
}

/// Inputs for one Wine launch. `root` is the deploy root inside app-private storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WineLaunch {
    pub root: String,
    /// Working directory relative to `root` (holds the exe and the DXVK dlls).
    pub work_dir: String,
    /// Executable file name inside `work_dir`.
    pub exe: String,
    pub args: Vec<String>,
    /// Extra variables for the game (e.g. `LUNET_FRAMES`); may not override pinned ones.
    pub extra_env: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchError {
    RootNotAbsolute,
    BadPath(String),
    BadExe(String),
    ReservedEnv(String),
}

/// Variables removed so Wine never tries X11/Wayland.
pub const UNSET_ENV: &[&str] = &["DISPLAY", "WAYLAND_DISPLAY"];

/// Fully resolved process spec; the platform layer `execve`s it as is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub program: String,
    pub argv: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub unset_env: &'static [&'static str],
}

fn clean_component(s: &str) -> bool {
    !s.is_empty() && !s.contains('\0') && !s.split('/').any(|p| p == "..")
}

impl WineLaunch {
    /// Builds the environment validated on device (mirrors `run-wine.sh`).
    pub fn spec(&self) -> Result<LaunchSpec, LaunchError> {
        if !self.root.starts_with('/') {
            return Err(LaunchError::RootNotAbsolute);
        }
        for p in [&self.root, &self.work_dir] {
            if !clean_component(p) {
                return Err(LaunchError::BadPath(p.clone()));
            }
        }
        // Wine interprets backslashes and drive prefixes as paths, not basenames.
        if !clean_component(&self.exe)
            || self.exe.contains('/')
            || self.exe.contains('\\')
            || self.exe.contains(':')
            || !self.exe.to_ascii_lowercase().ends_with(".exe")
        {
            return Err(LaunchError::BadExe(self.exe.clone()));
        }
        let g = self.root.trim_end_matches('/');
        let icd = format!("{g}/icd.json");
        let mut env: Vec<(String, String)> = [
            ("VK_ICD_FILENAMES", icd.clone()),
            ("VK_DRIVER_FILES", icd),
            ("HOME", format!("{g}/home")),
            ("XDG_CACHE_HOME", format!("{g}/home/.cache")),
            ("TMPDIR", format!("{g}/tmp")),
            ("WINEPREFIX", format!("{g}/home/prefix")),
            ("WINEDEBUG", "err+all,fixme-all".to_owned()),
            (
                "WINEDLLOVERRIDES",
                "d3d11,dxgi=n,b;mscoree,mshtml=".to_owned(),
            ),
            ("DXVK_LOG_LEVEL", "info".to_owned()),
            ("DXVK_LOG_PATH", format!("{g}/home")),
            ("WINESERVER", format!("{g}/wine/usr/lib/wine/wineserver64")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        for (k, v) in &self.extra_env {
            let reserved = env.iter().any(|(pk, _)| pk == k) || UNSET_ENV.contains(&k.as_str());
            if reserved || k.is_empty() || k.contains('=') || k.contains('\0') || v.contains('\0') {
                return Err(LaunchError::ReservedEnv(k.clone()));
            }
            env.push((k.clone(), v.clone()));
        }
        let program = format!("{g}/wine/usr/lib/wine/wine64");
        let mut argv = vec![program.clone(), self.exe.clone()];
        argv.extend(self.args.iter().cloned());
        Ok(LaunchSpec {
            program,
            argv,
            cwd: format!("{g}/{}", self.work_dir.trim_matches('/')),
            env,
            unset_env: UNSET_ENV,
        })
    }
}

#[cfg(test)]
#[path = "wine_dxvk_tests.rs"]
mod tests;
