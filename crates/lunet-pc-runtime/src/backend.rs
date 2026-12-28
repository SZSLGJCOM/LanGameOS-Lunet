//! GPU driver-backend abstraction and DXVK capability gating.
//!
//! The DXVK requirement tables mirror `getFeatureList()` entries with `require = true` in
//! doitsujin/dxvk `src/dxvk/dxvk_device_info.cpp` (master cbd2206, 2026-10-24), plus
//! `DxvkVulkanApiVersion = VK_API_VERSION_1_3` (`dxvk_instance.h`) and
//! `MaxTotalPushDataSize = 256` (`dxvk_limits.h`). Re-sync these when bumping DXVK.

use crate::driver_plan::{
    TurnipPinPolicy, VERIFIED_ADRENO_CHIP_ID, VERIFIED_ADRENO_ICD_SHA256,
    VERIFIED_MALI_ANDROID_ICD_SHA256, VERIFIED_MALI_GPU_ID,
};
use crate::gpu::{DriverCandidate, GpuFamily, LocalSupport};

/// Vulkan driver backend loaded inside the guest session. Turnip on Adreno 6xx/7xx/8xx; PanVK
/// on Mali when its probe passes [`select_backend`]; clean-room VendorBridge on Mali/Immortalis
/// or non-Turnip Vulkan 1.1+ devices via [`select_backend_with_vendor_bridge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuBackend {
    /// Mesa Turnip on KGSL (Adreno 6xx; pair with DXVK 2.x/Sarek, sysmem default).
    TurnipA6xx,
    /// Mesa Turnip on KGSL (Adreno 7xx; sysmem default).
    TurnipA7xx,
    /// Mesa Turnip on KGSL (Adreno 8xx / 8 Elite; native GMEM).
    TurnipA8xx,
    /// Mesa PanVK. `d3d12_limited` is set when VKD3D-Proton's sparse features are missing.
    PanVk { d3d12_limited: bool },
    /// Clean-room Zero-Copy Android Vendor-Vulkan Bridge (`liblunet-vk-host.so` +
    /// `liblunet-vk-bridge.so` + GPU Compute BC1-BC7 decode + DXVK-Sarek).
    VendorBridge,
}

/// Kernel interface PanVK drives the Mali GPU through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaliKernel {
    /// Vendor kbase driver, CSF front end (`/dev/mali0`), with its uAPI (major, minor).
    KbaseCsf { uapi: (u16, u16) },
    /// Vendor kbase driver, job-manager front end.
    KbaseJm { uapi: (u16, u16) },
    /// Upstream panthor DRM driver (render node).
    Panthor,
}

/// kbase CSF uAPI versions PanVK has been run against (K50 Pro).
/// Aligns with [`crate::driver_plan::VERIFIED_MALI_KBASE_CSF_UAPI`] (Android ICD Verified triad).
pub const TESTED_KBASE_CSF_UAPI: &[(u16, u16)] = &[crate::driver_plan::VERIFIED_MALI_KBASE_CSF_UAPI];

/// Features VKD3D-Proton needs for tiled resources; missing ones mark D3D12 as limited.
pub const VKD3D_SPARSE_FEATURES: &[&str] = &[
    "core.sparseBinding",
    "core.sparseResidencyBuffer",
    "core.sparseResidencyImage2D",
];

/// Outcome of the submit-and-readback smoke test run against the PanVK ICD in the guest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmokeTest {
    /// The test ran and the read-back image matched.
    Passed,
    /// The test ran and failed.
    Failed,
    /// The test has not been run on this device; never enough for Local.
    NotRun,
}

/// What the guest measured for PanVK on this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanVkProbe {
    pub caps: VulkanCaps,
    pub kernel: MaliKernel,
    pub smoke: SmokeTest,
    /// Mali `gpu_id` from kbase; must equal [`VERIFIED_MALI_GPU_ID`] for Tested.
    pub gpu_id: u32,
    /// SHA-256 hex of the **Android/Bionic** ICD package used for this probe
    /// (must equal [`VERIFIED_MALI_ANDROID_ICD_SHA256`]). Guest glibc ICD is a separate pin.
    pub android_icd_sha256: String,
}

/// Guest ICD ABI for Turnip. Only [`TurnipAbi::GlibcIcd`] may proceed; bionic/AdrenoTools is SOFA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnipAbi {
    GlibcIcd,
    /// Bionic AdrenoTools / other forbidden guest ABIs.
    Forbidden,
}

/// What the guest measured for Turnip on this device. Without it an Adreno never goes Local.
///
/// Gate order in [`select_turnip`]: ABI → ELF → Mesa pin → KGSL open/ioctl → target chip_ids →
/// smoke → DXVK → Local (`Tested` only if Verified fingerprint slots match; else `Untested`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnipProbe {
    /// A Turnip ICD from a pinned driver package is installed in the guest.
    pub installed: bool,
    pub caps: VulkanCaps,
    pub smoke: SmokeTest,
    pub abi: TurnipAbi,
    /// `gate_elf_glibc_icd` (or equivalent) passed on the installed package.
    pub elf_ok: bool,
    /// Mesa commit of the installed package (full hash or ≥8-char prefix of [`crate::driver_plan::TURNIP_MESA_PIN`] under the compiled default policy, or any valid 8..=64-char hex commit under [`TurnipPinPolicy::CatalogManifest`]).
    pub mesa_commit: String,
    /// `open("/dev/kgsl-3d0")` succeeded.
    pub kgsl_open_ok: bool,
    /// GETPROPERTY failed after open.
    pub kgsl_ioctl_failed: bool,
    /// chip_id from KGSL DEVICE_INFO when read.
    pub chip_id: Option<u32>,
    /// Optional package `chip_ids` allow-list; `None` means any chip on an accepted Adreno tier.
    pub target_chip_ids: Option<Vec<u32>>,
    /// Guest glibc ICD SHA-256 hex, used to bind live evidence and check driver pins.
    pub icd_sha256: Option<String>,
}

/// Android Vulkan bridge inputs. A shipped library alone cannot qualify the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorBridgeProbe {
    /// Host Android Vulkan driver API version `(major, minor)` (requires >= 1.1).
    pub host_vk_api: (u32, u32),
    /// Both `liblunet-vk-host.so` and `liblunet-vk-bridge.so` are shipped and executable.
    pub bridge_shipped: bool,
    /// DXVK-Sarek (Vulkan 1.1 compatible) is staged for Direct3D 9/10/11 workloads.
    pub dxvk_sarek_present: bool,
    /// `AHardwareBuffer` zero-copy scanout (`lunet-hexp`) is available on this device.
    pub ahb_export_ok: bool,
}

impl VendorBridgeProbe {
    pub const MIN_API: (u32, u32) = (1, 1);

    pub fn is_ready(&self) -> bool {
        self.host_vk_api >= Self::MIN_API
            && self.bridge_shipped
            && self.dxvk_sarek_present
            && self.ahb_export_ok
    }
}

/// Minimum Vulkan API version DXVK accepts (major, minor).
pub const DXVK_MIN_API: (u32, u32) = (1, 3);
/// Minimum `maxPushConstantsSize` DXVK accepts when descriptor heaps are not in use.
pub const DXVK_MIN_PUSH_CONSTANTS: u32 = 256;

/// Device extensions DXVK refuses to run without.
pub const DXVK_REQUIRED_EXTENSIONS: &[&str] = &[
    "VK_EXT_depth_clip_enable",
    "VK_EXT_robustness2",
    "VK_KHR_load_store_op_none",
    "VK_KHR_maintenance5",
    "VK_KHR_maintenance6",
    "VK_KHR_swapchain",
];

/// Extensions accepted as equivalent to a required one.
const EXTENSION_ALIASES: &[(&str, &str)] = &[("VK_EXT_robustness2", "VK_KHR_robustness2")];

/// Device features DXVK refuses to run without, named `<struct>.<member>`.
pub const DXVK_REQUIRED_FEATURES: &[&str] = &[
    "core.depthBiasClamp",
    "core.depthClamp",
    "core.dualSrcBlend",
    "core.fillModeNonSolid",
    "core.fragmentStoresAndAtomics",
    "core.fullDrawIndexUint32",
    "core.geometryShader",
    "core.imageCubeArray",
    "core.independentBlend",
    "core.multiDrawIndirect",
    "core.multiViewport",
    "core.occlusionQueryPrecise",
    "core.robustBufferAccess",
    "core.sampleRateShading",
    "core.samplerAnisotropy",
    "core.shaderClipDistance",
    "core.shaderCullDistance",
    "core.shaderImageGatherExtended",
    "core.shaderInt16",
    "core.shaderInt64",
    "core.shaderSampledImageArrayDynamicIndexing",
    "core.textureCompressionBC",
    "vk11.shaderDrawParameters",
    "vk11.storageBuffer16BitAccess",
    "vk12.bufferDeviceAddress",
    "vk12.descriptorIndexing",
    "vk12.storageBuffer8BitAccess",
    "vk12.descriptorBindingSampledImageUpdateAfterBind",
    "vk12.descriptorBindingUpdateUnusedWhilePending",
    "vk12.descriptorBindingPartiallyBound",
    "vk12.hostQueryReset",
    "vk12.runtimeDescriptorArray",
    "vk12.samplerMirrorClampToEdge",
    "vk12.scalarBlockLayout",
    "vk12.shaderInt8",
    "vk12.timelineSemaphore",
    "vk12.uniformBufferStandardLayout",
    "vk12.vulkanMemoryModel",
    "vk13.inlineUniformBlock",
    "vk13.computeFullSubgroups",
    "vk13.dynamicRendering",
    "vk13.maintenance4",
    "vk13.shaderDemoteToHelperInvocation",
    "vk13.shaderZeroInitializeWorkgroupMemory",
    "vk13.subgroupSizeControl",
    "vk13.synchronization2",
    "extDepthClipEnable.depthClipEnable",
    "extRobustness2.robustBufferAccess2",
    "extRobustness2.nullDescriptor",
    "khrMaintenance5.maintenance5",
    "khrMaintenance6.maintenance6",
];

/// What a Vulkan probe reported for one physical device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VulkanCaps {
    pub api_major: u32,
    pub api_minor: u32,
    pub max_push_constants_size: u32,
    pub extensions: Vec<String>,
    /// Features reported as supported (`<struct>.<member>`). Absent means unsupported or unqueryable.
    pub supported_features: Vec<String>,
}

/// Difference between a device and DXVK's hard requirements.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DxvkGap {
    pub api_too_old: bool,
    pub push_constants_too_small: bool,
    pub missing_extensions: Vec<&'static str>,
    pub missing_features: Vec<&'static str>,
}

impl DxvkGap {
    pub fn is_suitable(&self) -> bool {
        !self.api_too_old
            && !self.push_constants_too_small
            && self.missing_extensions.is_empty()
            && self.missing_features.is_empty()
    }
}

fn has_extension(caps: &VulkanCaps, name: &str) -> bool {
    let direct = |n: &str| caps.extensions.iter().any(|e| e == n);
    direct(name)
        || EXTENSION_ALIASES
            .iter()
            .any(|(req, alt)| *req == name && direct(alt))
}

/// Compares a device against DXVK's required API version, extensions, features and limits.
pub fn dxvk_gap(caps: &VulkanCaps) -> DxvkGap {
    DxvkGap {
        api_too_old: (caps.api_major, caps.api_minor) < DXVK_MIN_API,
        push_constants_too_small: caps.max_push_constants_size < DXVK_MIN_PUSH_CONSTANTS,
        missing_extensions: DXVK_REQUIRED_EXTENSIONS
            .iter()
            .copied()
            .filter(|e| !has_extension(caps, e))
            .collect(),
        missing_features: DXVK_REQUIRED_FEATURES
            .iter()
            .copied()
            .filter(|f| !caps.supported_features.iter().any(|s| s == f))
            .collect(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoBackendReason {
    UnsupportedGpu,
    /// Adreno without a probe showing an installed Turnip driver package.
    TurnipMissing,
    /// Guest ABI is not glibc ICD (e.g. Bionic AdrenoTools).
    ForbiddenAbi,
    /// ELF / package gate rejected the ICD (bionic NEEDED, wrong kind, …).
    ElfReject,
    /// Installed package Mesa commit does not match [`crate::driver_plan::TURNIP_MESA_PIN`] or the active [`TurnipPinPolicy`].
    MesaPinMismatch,
    /// Installed guest ICD SHA-256 does not match the catalog manifest pin.
    IcdSha256Mismatch,
    /// `/dev/kgsl-3d0` missing or open failed.
    KgslOpenFailed,
    /// KGSL GETPROPERTY ioctl failed after open.
    KgslIoctlFailed,
    /// Package target chip_ids do not match the probed chip_id.
    TargetMismatch,
    /// Mali without an installed PanVK ICD.
    PanVkMissing,
    /// The kernel interface has not been tested with PanVK.
    KernelUntested(MaliKernel),
    /// `gpu_id` or Android ICD package SHA does not match the Verified triad.
    FingerprintMismatch,
    /// The smoke test has not been run on this device.
    SmokeNotRun,
    SmokeFailed,
    DxvkRequirementsUnmet(DxvkGap),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendDecision {
    Local {
        backend: GpuBackend,
        support: LocalSupport,
    },
    NoLocal(NoBackendReason),
}

impl GpuBackend {
    /// Stable ASCII token for logs and tests. Not user-facing copy.
    pub fn tag(self) -> &'static str {
        match self {
            Self::TurnipA6xx => "turnip_a6xx",
            Self::TurnipA7xx => "turnip_a7xx",
            Self::TurnipA8xx => "turnip_a8xx",
            Self::PanVk {
                d3d12_limited: false,
            } => "panvk",
            Self::PanVk {
                d3d12_limited: true,
            } => "panvk_d3d12_limited",
            Self::VendorBridge => "vendor_bridge",
        }
    }
}

impl NoBackendReason {
    /// Stable ASCII token for logs and tests. Not user-facing copy.
    pub fn tag(&self) -> String {
        match self {
            Self::UnsupportedGpu => "unsupported_gpu".to_owned(),
            Self::TurnipMissing => "turnip_missing".to_owned(),
            Self::ForbiddenAbi => "forbidden_abi".to_owned(),
            Self::ElfReject => "elf_reject".to_owned(),
            Self::MesaPinMismatch => "mesa_pin_mismatch".to_owned(),
            Self::IcdSha256Mismatch => "icd_sha256_mismatch".to_owned(),
            Self::KgslOpenFailed => "kgsl_open_failed".to_owned(),
            Self::KgslIoctlFailed => "kgsl_ioctl_failed".to_owned(),
            Self::TargetMismatch => "target_mismatch".to_owned(),
            Self::PanVkMissing => "panvk_missing".to_owned(),
            Self::KernelUntested(MaliKernel::KbaseCsf { uapi }) => {
                format!("kernel_untested_kbase_csf_{}_{}", uapi.0, uapi.1)
            }
            Self::KernelUntested(MaliKernel::KbaseJm { uapi }) => {
                format!("kernel_untested_kbase_jm_{}_{}", uapi.0, uapi.1)
            }
            Self::KernelUntested(MaliKernel::Panthor) => "kernel_untested_panthor".to_owned(),
            Self::FingerprintMismatch => "fingerprint_mismatch".to_owned(),
            Self::SmokeNotRun => "smoke_not_run".to_owned(),
            Self::SmokeFailed => "smoke_failed".to_owned(),
            Self::DxvkRequirementsUnmet(_) => "dxvk_requirements_unmet".to_owned(),
        }
    }
}

fn kernel_tested(kernel: MaliKernel) -> bool {
    match kernel {
        MaliKernel::KbaseCsf { uapi } => TESTED_KBASE_CSF_UAPI.contains(&uapi),
        MaliKernel::KbaseJm { .. } => false,
        MaliKernel::Panthor => true,
    }
}

/// Select from PanVK evidence alone. Adreno requires a separate Turnip probe.
pub fn select_backend(family: &GpuFamily, panvk: Option<&PanVkProbe>) -> BackendDecision {
    select_backend_with_turnip(family, panvk, None)
}

/// [`select_backend`] plus the guest's Turnip probe using the compiled default Mesa pin
/// ([`TurnipPinPolicy::CompiledDefault`]). Adreno 6xx/7xx/8xx go Local only after the symmetric
/// gates (ABI/ELF/pin/KGSL/target/smoke/DXVK); without a filled Adreno Verified fingerprint they
/// stay [`LocalSupport::Untested`] (never host-driverID elevation).
pub fn select_backend_with_turnip(
    family: &GpuFamily,
    panvk: Option<&PanVkProbe>,
    turnip: Option<&TurnipProbe>,
) -> BackendDecision {
    select_backend_with_turnip_policy(family, panvk, turnip, &TurnipPinPolicy::CompiledDefault)
}

/// [`select_backend_with_turnip`] parameterized by a [`TurnipPinPolicy`].
///
/// Under [`TurnipPinPolicy::CatalogManifest`], independently updated Turnip builds with a new
/// Mesa commit can unlock `Local { support: LocalSupport::Untested }` without recompiling the
/// app, while still enforcing ABI (`GlibcIcd`) → ELF → catalog commit/SHA-256 → KGSL →
/// target `chip_ids` → `SmokeTest::Passed` → DXVK gates.
pub fn select_backend_with_turnip_policy(
    family: &GpuFamily,
    panvk: Option<&PanVkProbe>,
    turnip: Option<&TurnipProbe>,
    turnip_policy: &TurnipPinPolicy,
) -> BackendDecision {
    let backend = match family.drivers().first() {
        Some(DriverCandidate::TurnipA6xx) => GpuBackend::TurnipA6xx,
        Some(DriverCandidate::TurnipA7xx) => GpuBackend::TurnipA7xx,
        Some(DriverCandidate::TurnipA8xx) => GpuBackend::TurnipA8xx,
        Some(DriverCandidate::PanVk) => return select_panvk(panvk),
        Some(DriverCandidate::VendorBridge) | None => {
            return BackendDecision::NoLocal(NoBackendReason::UnsupportedGpu);
        }
    };
    select_turnip(backend, turnip, turnip_policy)
}

impl BackendDecision {
    /// Keep a passing native driver, or its rejection reason if the bridge is unavailable.
    /// Android performs the costly bridge probe only after native selection fails.
    pub fn with_vendor_bridge(self, family: &GpuFamily, bridge: Option<&VendorBridgeProbe>) -> Self {
        if matches!(self, Self::NoLocal(_))
            && family.drivers().contains(&DriverCandidate::VendorBridge)
            && bridge.is_some_and(VendorBridgeProbe::is_ready)
        {
            Self::Local {
                backend: GpuBackend::VendorBridge,
                support: LocalSupport::Untested,
            }
        } else {
            self
        }
    }
}

/// Prefer native PanVK or Turnip. A working Android bridge is still untested for games.
pub fn select_backend_with_vendor_bridge(
    family: &GpuFamily,
    panvk: Option<&PanVkProbe>,
    turnip: Option<&TurnipProbe>,
    vendor_bridge: Option<&VendorBridgeProbe>,
) -> BackendDecision {
    select_backend_with_vendor_bridge_and_policy(
        family,
        panvk,
        turnip,
        vendor_bridge,
        &TurnipPinPolicy::CompiledDefault,
    )
}

/// [`select_backend_with_vendor_bridge`] using an explicit [`TurnipPinPolicy`] so independently
/// upgraded catalog Turnip drivers take precedence over [`GpuBackend::VendorBridge`] once all
/// safety gates pass.
pub fn select_backend_with_vendor_bridge_and_policy(
    family: &GpuFamily,
    panvk: Option<&PanVkProbe>,
    turnip: Option<&TurnipProbe>,
    vendor_bridge: Option<&VendorBridgeProbe>,
    turnip_policy: &TurnipPinPolicy,
) -> BackendDecision {
    select_backend_with_turnip_policy(family, panvk, turnip, turnip_policy)
        .with_vendor_bridge(family, vendor_bridge)
}

fn turnip_fingerprint_verified(probe: &TurnipProbe) -> bool {
    // Verified slots are NotRun (empty/`None`) until a real-device triad is authorized.
    let Some(verified_chip) = VERIFIED_ADRENO_CHIP_ID else {
        return false;
    };
    if VERIFIED_ADRENO_ICD_SHA256.is_empty() {
        return false;
    }
    let Some(chip) = probe.chip_id else {
        return false;
    };
    let Some(sha) = probe.icd_sha256.as_deref() else {
        return false;
    };
    chip == verified_chip && sha.eq_ignore_ascii_case(VERIFIED_ADRENO_ICD_SHA256)
}

fn targets_match(probe: &TurnipProbe) -> bool {
    match &probe.target_chip_ids {
        None => true,
        Some(ids) => probe.chip_id.map(|c| ids.contains(&c)).unwrap_or(false),
    }
}

fn select_turnip(
    backend: GpuBackend,
    turnip: Option<&TurnipProbe>,
    turnip_policy: &TurnipPinPolicy,
) -> BackendDecision {
    let Some(probe) = turnip.filter(|p| p.installed) else {
        return BackendDecision::NoLocal(NoBackendReason::TurnipMissing);
    };
    // 1) ABI / ELF / commit + catalog SHA-256
    if probe.abi != TurnipAbi::GlibcIcd {
        return BackendDecision::NoLocal(NoBackendReason::ForbiddenAbi);
    }
    if !probe.elf_ok {
        return BackendDecision::NoLocal(NoBackendReason::ElfReject);
    }
    if !turnip_policy.matches_mesa_commit(&probe.mesa_commit) {
        return BackendDecision::NoLocal(NoBackendReason::MesaPinMismatch);
    }
    if !turnip_policy.matches_icd_sha256(probe.icd_sha256.as_deref()) {
        return BackendDecision::NoLocal(NoBackendReason::IcdSha256Mismatch);
    }
    // 2) KGSL
    if !probe.kgsl_open_ok {
        return BackendDecision::NoLocal(NoBackendReason::KgslOpenFailed);
    }
    if probe.kgsl_ioctl_failed {
        return BackendDecision::NoLocal(NoBackendReason::KgslIoctlFailed);
    }
    // 3) Target (chip_ids from package and/or catalog policy); Candidate carries no gpu_id
    if !targets_match(probe) || !turnip_policy.matches_chip_id(probe.chip_id) {
        return BackendDecision::NoLocal(NoBackendReason::TargetMismatch);
    }
    // 4) smoke + DXVK (Adreno 6xx lacks vk12.storageBuffer8BitAccess needed by DXVK 3.x and pairs
    //    with DXVK 2.x/Sarek; relax only that single A6xx hardware gap while keeping all other checks).
    match probe.smoke {
        SmokeTest::Passed => {}
        SmokeTest::NotRun => return BackendDecision::NoLocal(NoBackendReason::SmokeNotRun),
        SmokeTest::Failed => return BackendDecision::NoLocal(NoBackendReason::SmokeFailed),
    }
    let mut gap = dxvk_gap(&probe.caps);
    if backend == GpuBackend::TurnipA6xx {
        gap.missing_features
            .retain(|f| *f != "vk12.storageBuffer8BitAccess");
    }
    if !gap.is_suitable() {
        return BackendDecision::NoLocal(NoBackendReason::DxvkRequirementsUnmet(gap));
    }
    // 5) Local; CatalogManifest never elevates to Tested (and Verified slots are currently empty).
    let support = match turnip_policy {
        TurnipPinPolicy::CompiledDefault if turnip_fingerprint_verified(probe) => {
            LocalSupport::Tested
        }
        TurnipPinPolicy::CompiledDefault | TurnipPinPolicy::CatalogManifest { .. } => {
            LocalSupport::Untested
        }
    };
    BackendDecision::Local { backend, support }
}

fn fingerprint_verified(probe: &PanVkProbe) -> bool {
    probe.gpu_id == VERIFIED_MALI_GPU_ID
        && probe
            .android_icd_sha256
            .eq_ignore_ascii_case(VERIFIED_MALI_ANDROID_ICD_SHA256)
}

fn select_panvk(panvk: Option<&PanVkProbe>) -> BackendDecision {
    let Some(probe) = panvk else {
        return BackendDecision::NoLocal(NoBackendReason::PanVkMissing);
    };
    if !kernel_tested(probe.kernel) {
        return BackendDecision::NoLocal(NoBackendReason::KernelUntested(probe.kernel));
    }
    if !fingerprint_verified(probe) {
        return BackendDecision::NoLocal(NoBackendReason::FingerprintMismatch);
    }
    panvk_capabilities(probe.smoke, &probe.caps, LocalSupport::Tested)
}

/// A glibc ICD is measured inside its own Linux environment. An Android fingerprint
/// or a previous driver's readback cannot establish compatibility for this driver.
pub fn select_guest_panvk(
    digest: &str,
    uapi: Option<(u16, u16)>,
    report: Option<&crate::panvk_collect::PanVkCollectReport>,
) -> BackendDecision {
    use crate::panvk_collect::CollectSource;
    if digest != crate::driver_plan::LUNET_PANVK_GLIBC_SHA256 {
        return BackendDecision::NoLocal(NoBackendReason::IcdSha256Mismatch);
    }
    let Some(uapi) = uapi else {
        return BackendDecision::NoLocal(NoBackendReason::PanVkMissing);
    };
    if uapi.0 != 1 {
        return BackendDecision::NoLocal(NoBackendReason::KernelUntested(MaliKernel::KbaseCsf { uapi }));
    }
    let Some(report) = report.filter(|r| {
        r.source == Some(CollectSource::LiveGuest) && r.icd_sha256.as_deref() == Some(digest)
    }) else {
        return BackendDecision::NoLocal(NoBackendReason::SmokeNotRun);
    };
    panvk_capabilities(report.smoke, &report.caps, LocalSupport::Untested)
}

fn panvk_capabilities(smoke: SmokeTest, caps: &VulkanCaps, support: LocalSupport) -> BackendDecision {
    match smoke {
        SmokeTest::Passed => {}
        SmokeTest::NotRun => return BackendDecision::NoLocal(NoBackendReason::SmokeNotRun),
        SmokeTest::Failed => return BackendDecision::NoLocal(NoBackendReason::SmokeFailed),
    }
    let gap = dxvk_gap(caps);
    if !gap.is_suitable() {
        return BackendDecision::NoLocal(NoBackendReason::DxvkRequirementsUnmet(gap));
    }
    let d3d12_limited = VKD3D_SPARSE_FEATURES
        .iter()
        .any(|f| !caps.supported_features.iter().any(|s| s == f));
    BackendDecision::Local {
        backend: GpuBackend::PanVk { d3d12_limited },
        support,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn full_caps() -> VulkanCaps {
        VulkanCaps {
            api_major: 1,
            api_minor: 4,
            max_push_constants_size: 256,
            extensions: strings(DXVK_REQUIRED_EXTENSIONS),
            supported_features: strings(DXVK_REQUIRED_FEATURES),
        }
    }

    #[test]
    fn guest_panvk_needs_its_own_live_readback_and_dxvk_features() {
        use crate::driver_plan::LUNET_PANVK_GLIBC_SHA256 as sha;
        use crate::panvk_collect::{CollectSource, PanVkCollectReport};
        let mut r = PanVkCollectReport {
            source: Some(CollectSource::LiveGuest),
            icd_sha256: Some(sha.into()),
            smoke: SmokeTest::Passed,
            caps: full_caps(),
        };
        fn pick(report: Option<&PanVkCollectReport>) -> BackendDecision {
            select_guest_panvk(sha, Some((1, 18)), report)
        }
        assert_eq!(pick(None), BackendDecision::NoLocal(NoBackendReason::SmokeNotRun));
        assert!(matches!(pick(Some(&r)), BackendDecision::Local {
            backend: GpuBackend::PanVk { .. }, support: LocalSupport::Untested
        }));
        let missing = BackendDecision::NoLocal(NoBackendReason::SmokeNotRun);
        r.source = Some(CollectSource::LiveAndroidIcd);
        assert_eq!(pick(Some(&r)), missing);
        r.source = Some(CollectSource::LiveGuest);
        r.icd_sha256 = Some("0".repeat(64));
        assert_eq!(pick(Some(&r)), missing);
        r.icd_sha256 = Some(sha.into());
        assert_eq!(select_guest_panvk("bad", Some((1, 18)), Some(&r)),
            BackendDecision::NoLocal(NoBackendReason::IcdSha256Mismatch));
        assert!(matches!(select_guest_panvk(sha, None, Some(&r)), BackendDecision::NoLocal(_)));
        r.smoke = SmokeTest::Failed;
        assert_eq!(pick(Some(&r)), BackendDecision::NoLocal(NoBackendReason::SmokeFailed));
        r.smoke = SmokeTest::Passed;
        r.caps.extensions.clear();
        assert!(matches!(pick(Some(&r)), BackendDecision::NoLocal(NoBackendReason::DxvkRequirementsUnmet(_))));
    }

    /// Redmi K50 Pro, Mali-G710 MC10, DDK v1.r32p1, probed 2026-10-26 (Vulkan 1.1.177).
    fn k50_pro_native() -> VulkanCaps {
        VulkanCaps {
            api_major: 1,
            api_minor: 1,
            max_push_constants_size: 256,
            extensions: strings(&[
                "VK_KHR_swapchain",
                "VK_EXT_transform_feedback",
                "VK_EXT_custom_border_color",
            ]),
            supported_features: strings(&[
                "core.depthBiasClamp",
                "core.depthClamp",
                "core.fragmentStoresAndAtomics",
                "core.fullDrawIndexUint32",
                "core.geometryShader",
                "core.imageCubeArray",
                "core.independentBlend",
                "core.multiDrawIndirect",
                "core.occlusionQueryPrecise",
                "core.robustBufferAccess",
                "core.sampleRateShading",
                "core.samplerAnisotropy",
                "core.shaderImageGatherExtended",
                "core.shaderInt16",
                "core.shaderSampledImageArrayDynamicIndexing",
            ]),
        }
    }

    #[test]
    fn full_caps_are_suitable() {
        assert!(dxvk_gap(&full_caps()).is_suitable());
    }

    #[test]
    fn k50_pro_native_gap_matches_probe() {
        let gap = dxvk_gap(&k50_pro_native());
        assert!(gap.api_too_old);
        assert!(!gap.push_constants_too_small);
        assert_eq!(
            gap.missing_extensions,
            vec![
                "VK_EXT_depth_clip_enable",
                "VK_EXT_robustness2",
                "VK_KHR_load_store_op_none",
                "VK_KHR_maintenance5",
                "VK_KHR_maintenance6",
            ]
        );
        for f in [
            "core.textureCompressionBC",
            "core.shaderClipDistance",
            "core.dualSrcBlend",
        ] {
            assert!(gap.missing_features.contains(&f), "{f}");
        }
        assert!(!gap.missing_features.contains(&"core.geometryShader"));
    }

    #[test]
    fn khr_robustness2_alias_accepted() {
        let mut caps = full_caps();
        caps.extensions.retain(|e| e != "VK_EXT_robustness2");
        caps.extensions.push("VK_KHR_robustness2".into());
        assert!(dxvk_gap(&caps).missing_extensions.is_empty());
    }

    #[test]
    fn api_and_push_limits_checked() {
        let mut caps = full_caps();
        caps.api_minor = 2;
        caps.max_push_constants_size = 128;
        let gap = dxvk_gap(&caps);
        assert!(gap.api_too_old && gap.push_constants_too_small && !gap.is_suitable());
    }

    fn mali() -> GpuFamily {
        GpuFamily::Mali {
            model: "G710".into(),
        }
    }

    fn probe(caps: VulkanCaps, smoke: SmokeTest) -> PanVkProbe {
        PanVkProbe {
            caps,
            kernel: MaliKernel::KbaseCsf { uapi: (1, 18) },
            smoke,
            gpu_id: VERIFIED_MALI_GPU_ID,
            android_icd_sha256: VERIFIED_MALI_ANDROID_ICD_SHA256.to_owned(),
        }
    }

    #[test]
    fn adreno_6xx_7xx_8xx_have_turnip_backends_and_older_are_unsupported() {
        for model in [650, 740, 830, 840] {
            assert_eq!(
                select_backend(&GpuFamily::Adreno { model }, None),
                BackendDecision::NoLocal(NoBackendReason::TurnipMissing),
                "model {model}"
            );
        }
        for family in [
            GpuFamily::Adreno { model: 530 },
            GpuFamily::Other {
                renderer: "x".into(),
            },
        ] {
            assert_eq!(
                select_backend(&family, None),
                BackendDecision::NoLocal(NoBackendReason::UnsupportedGpu),
                "{family:?}"
            );
        }
    }

    #[test]
    fn vendor_bridge_unlocks_multi_gen_dimensity_mali_and_adreno_fallback() {
        let ready_bridge = VendorBridgeProbe {
            host_vk_api: (1, 1),
            bridge_shipped: true,
            dxvk_sarek_present: true,
            ahb_export_ok: true,
        };
        let g925 = GpuFamily::Mali {
            model: "G925".into(),
        };
        // Without PanVK (or on newer CSF uAPI), VendorBridge unlocks Local/Untested.
        assert_eq!(
            select_backend_with_vendor_bridge(&g925, None, None, Some(&ready_bridge)),
            BackendDecision::Local {
                backend: GpuBackend::VendorBridge,
                support: LocalSupport::Untested,
            }
        );
        // Verified K50 Pro PanVK still wins as Local/Tested over VendorBridge.
        let k50_ok = probe(full_caps(), SmokeTest::Passed);
        assert_eq!(
            select_backend_with_vendor_bridge(&mali(), Some(&k50_ok), None, Some(&ready_bridge)),
            BackendDecision::Local {
                backend: GpuBackend::PanVk {
                    d3d12_limited: true
                },
                support: LocalSupport::Tested,
            }
        );
        // Adreno 830 without Turnip can also fall back to VendorBridge as Untested.
        assert_eq!(
            select_backend_with_vendor_bridge(
                &GpuFamily::Adreno { model: 830 },
                None,
                None,
                Some(&ready_bridge)
            ),
            BackendDecision::Local {
                backend: GpuBackend::VendorBridge,
                support: LocalSupport::Untested,
            }
        );
        // Incomplete VendorBridge (missing DXVK-Sarek) stays NoLocal.
        let no_sarek = VendorBridgeProbe {
            dxvk_sarek_present: false,
            ..ready_bridge
        };
        assert_eq!(
            select_backend_with_vendor_bridge(&g925, None, None, Some(&no_sarek)),
            BackendDecision::NoLocal(NoBackendReason::PanVkMissing)
        );
    }

    #[test]
    fn mali_without_panvk_is_sofa_only() {
        assert_eq!(
            select_backend(&mali(), None),
            BackendDecision::NoLocal(NoBackendReason::PanVkMissing)
        );
    }

    #[test]
    fn mali_with_passing_probe_runs_panvk_d3d12_limited_without_sparse() {
        let p = probe(full_caps(), SmokeTest::Passed);
        assert_eq!(
            select_backend(&mali(), Some(&p)),
            BackendDecision::Local {
                backend: GpuBackend::PanVk {
                    d3d12_limited: true
                },
                support: LocalSupport::Tested
            }
        );
        let mut caps = full_caps();
        caps.supported_features
            .extend(strings(VKD3D_SPARSE_FEATURES));
        assert_eq!(
            select_backend(&mali(), Some(&probe(caps, SmokeTest::Passed))),
            BackendDecision::Local {
                backend: GpuBackend::PanVk {
                    d3d12_limited: false
                },
                support: LocalSupport::Tested
            }
        );
    }

    #[test]
    fn smoke_test_must_have_run_and_passed() {
        assert_eq!(
            select_backend(&mali(), Some(&probe(full_caps(), SmokeTest::NotRun))),
            BackendDecision::NoLocal(NoBackendReason::SmokeNotRun)
        );
        assert_eq!(
            select_backend(&mali(), Some(&probe(full_caps(), SmokeTest::Failed))),
            BackendDecision::NoLocal(NoBackendReason::SmokeFailed)
        );
    }

    #[test]
    fn untested_kernel_interface_is_refused() {
        for kernel in [
            MaliKernel::KbaseCsf { uapi: (1, 21) },
            MaliKernel::KbaseJm { uapi: (11, 40) },
        ] {
            let p = PanVkProbe {
                kernel,
                ..probe(full_caps(), SmokeTest::Passed)
            };
            assert_eq!(
                select_backend(&mali(), Some(&p)),
                BackendDecision::NoLocal(NoBackendReason::KernelUntested(kernel))
            );
        }
        let panthor = PanVkProbe {
            kernel: MaliKernel::Panthor,
            ..probe(full_caps(), SmokeTest::Passed)
        };
        assert!(matches!(
            select_backend(&mali(), Some(&panthor)),
            BackendDecision::Local { .. }
        ));
    }

    #[test]
    fn dxvk_gap_is_reported() {
        let p = probe(k50_pro_native(), SmokeTest::Passed);
        assert_eq!(
            select_backend(&mali(), Some(&p)),
            BackendDecision::NoLocal(NoBackendReason::DxvkRequirementsUnmet(dxvk_gap(
                &k50_pro_native()
            )))
        );
    }

    #[test]
    fn verified_fingerprint_required_for_panvk_tested() {
        let mut bad_id = probe(full_caps(), SmokeTest::Passed);
        bad_id.gpu_id = 0;
        assert_eq!(
            select_backend(&mali(), Some(&bad_id)),
            BackendDecision::NoLocal(NoBackendReason::FingerprintMismatch)
        );
        let mut bad_sha = probe(full_caps(), SmokeTest::Passed);
        bad_sha.android_icd_sha256 = "0".repeat(64);
        assert_eq!(
            select_backend(&mali(), Some(&bad_sha)),
            BackendDecision::NoLocal(NoBackendReason::FingerprintMismatch)
        );
        assert!(matches!(
            select_backend(&mali(), Some(&probe(full_caps(), SmokeTest::Passed))),
            BackendDecision::Local {
                support: LocalSupport::Tested,
                ..
            }
        ));
    }

    /// Measured PanVK-kbase rc4 caps on the K50 Pro (see the fixture header for provenance).
    const K50_PRO_PANVK_RC4: &str = include_str!("fixtures/k50_pro_panvk_rc4.txt");

    fn parse_probe_fixture(text: &str) -> VulkanCaps {
        let mut caps = VulkanCaps::default();
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            match line.split_once(' ') {
                Some(("api", v)) => {
                    let (major, minor) = v.split_once('.').expect("api major.minor");
                    caps.api_major = major.parse().expect("api major");
                    caps.api_minor = minor.parse().expect("api minor");
                }
                Some(("push", v)) => caps.max_push_constants_size = v.parse().expect("push size"),
                Some(("ext", v)) => caps.extensions.push(v.to_string()),
                Some(("feature", v)) => caps.supported_features.push(v.to_string()),
                _ => panic!("bad fixture line: {line}"),
            }
        }
        caps
    }

    #[test]
    fn k50_pro_panvk_rc4_fixture_meets_dxvk() {
        let caps = parse_probe_fixture(K50_PRO_PANVK_RC4);
        assert_eq!((caps.api_major, caps.api_minor), (1, 4));
        assert_eq!(caps.max_push_constants_size, 256);
        assert_eq!(caps.extensions.len(), 185);
        assert!(
            !caps
                .supported_features
                .iter()
                .any(|f| f == "core.shaderFloat64")
        );
        assert_eq!(dxvk_gap(&caps), DxvkGap::default());
        // The fixture carries no smoke-test result, so it alone never selects Local.
        assert_eq!(
            select_backend(&mali(), Some(&probe(caps, SmokeTest::NotRun))),
            BackendDecision::NoLocal(NoBackendReason::SmokeNotRun)
        );
    }
}

#[cfg(test)]
#[path = "backend_turnip_tests.rs"]
mod turnip_tests;
