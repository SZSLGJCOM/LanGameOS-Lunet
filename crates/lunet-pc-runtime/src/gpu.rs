//! GPU classification and driver selection.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuFamily {
    Adreno {
        model: u16,
    },
    /// Includes Immortalis devices with the same Vulkan vendor ID.
    Mali {
        model: String,
    },
    Other {
        renderer: String,
    },
}

/// `VkPhysicalDeviceProperties.vendorID` of Qualcomm.
pub const VENDOR_ID_QUALCOMM: u32 = 0x5143;
/// `VkPhysicalDeviceProperties.vendorID` of Arm.
pub const VENDOR_ID_ARM: u32 = 0x13b5;
/// `VK_DRIVER_ID_QUALCOMM_PROPRIETARY`.
pub const DRIVER_ID_QUALCOMM_PROPRIETARY: u32 = 8;
/// `VK_DRIVER_ID_MESA_TURNIP`.
pub const DRIVER_ID_MESA_TURNIP: u32 = 18;

/// Identity of the first Vulkan physical device, read through the platform Vulkan loader.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VulkanIdentity {
    pub vendor_id: u32,
    pub device_name: String,
    /// `VkPhysicalDeviceDriverProperties.driverID`; `None` when the driver predates Vulkan 1.2.
    pub driver_id: Option<u32>,
    /// `VkPhysicalDeviceProperties.deviceID`. On Mali CSF this matches kbase `gpu_id`.
    pub device_id: Option<u32>,
}

/// KGSL facts for the Turnip probe. The device node alone does not identify the GPU.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KgslProbeBits {
    pub sysfs_gpu_model: Option<String>,
    pub sysfs_gpu_chipid: Option<String>,
    /// `open("/dev/kgsl-3d0")` succeeded.
    pub open_ok: bool,
    /// `IOCTL_KGSL_DEVICE_GETPROPERTY` + `DEVICE_INFO` chip_id when read.
    pub chip_id: Option<u32>,
    /// Optional `KGSL_PROP_VERSION` → `Kgsl.ver`.
    pub ver: Option<u32>,
    /// GETPROPERTY failed after a successful open.
    pub ioctl_failed: bool,
}

/// Facts the Android side gathers at session start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GpuProbeInput {
    /// `/dev/kgsl-3d0` exists. A precondition only; never enough to claim Adreno 7xx.
    pub kgsl_present: bool,
    /// `None` when Vulkan is unavailable.
    pub vulkan: Option<VulkanIdentity>,
    /// `glGetString(GL_RENDERER)`; consulted only when `vulkan` is `None`.
    pub gl_renderer: Option<String>,
    /// Filled when the host gathered KGSL sysfs/open/ioctl facts; unused by [`classify`].
    pub kgsl: Option<KgslProbeBits>,
}

/// A possible guest driver. Only a passing probe can select a backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverCandidate {
    TurnipA6xx,
    TurnipA7xx,
    TurnipA8xx,
    PanVk,
    VendorBridge,
}

impl GpuFamily {
    /// Native driver first, then the Android Vulkan bridge when available.
    pub fn drivers(&self) -> &'static [DriverCandidate] {
        use DriverCandidate::*;
        match self {
            Self::Adreno { model: 600..=699 } => &[TurnipA6xx, VendorBridge],
            Self::Adreno { model: 700..=799 } => &[TurnipA7xx, VendorBridge],
            Self::Adreno { model: 800..=899 } => &[TurnipA8xx, VendorBridge],
            Self::Mali { .. } => &[PanVk, VendorBridge],
            Self::Adreno { .. } | Self::Other { .. } => &[],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalSupport {
    Tested,
    /// No registered device/driver fingerprint. The selected backend's probe
    /// determines launch eligibility independently of this diagnostic label.
    Untested,
    Unsupported,
}

/// Classifies the GPU from the Vulkan identity, or from `GL_RENDERER` when Vulkan is unavailable.
/// A device is Adreno only when Vulkan reports Qualcomm's vendor ID (or, without Vulkan, the GL
/// renderer names an Adreno). Mali and Immortalis require Arm's vendor ID when Vulkan is
/// available. Without Vulkan, only a direct renderer name is used, not a wrapper's description.
/// GPU identity does not establish driver support or a passing game run.
pub fn classify(input: &GpuProbeInput) -> GpuFamily {
    let name = match (&input.vulkan, &input.gl_renderer) {
        (Some(vk), _) => vk.device_name.trim(),
        (None, Some(gl)) => gl.trim(),
        (None, None) => "",
    };
    let lower = name.to_ascii_lowercase();
    let adreno = match &input.vulkan {
        Some(vk) => vk.vendor_id == VENDOR_ID_QUALCOMM && lower.contains("adreno"),
        None => lower.starts_with("adreno"),
    };
    if adreno {
        return GpuFamily::Adreno {
            model: adreno_model(&lower).unwrap_or(0),
        };
    }
    let arm_vendor = input
        .vulkan
        .as_ref()
        .is_none_or(|vk| vk.vendor_id == VENDOR_ID_ARM);
    if arm_vendor {
        for prefix in ["mali-", "immortalis-"] {
            if lower.starts_with(prefix)
                && let Some(model) = name[prefix.len()..].split_whitespace().next()
            {
                return GpuFamily::Mali {
                    model: model.to_string(),
                };
            }
        }
    }
    GpuFamily::Other {
        renderer: name.to_string(),
    }
}

/// Session routing gate. Adreno 6xx/7xx/8xx with a Qualcomm or Turnip Vulkan driver (or, without
/// Vulkan, a matching `Adreno (TM) Nxx` GL renderer plus `/dev/kgsl-3d0`) is at most
/// [`LocalSupport::Untested`]: a host driver says nothing about Turnip in the guest.
/// Everything else is `Unsupported` until a backend passes its probe.
pub fn local_support(input: &GpuProbeInput) -> LocalSupport {
    let family = classify(input);
    if !matches!(family, GpuFamily::Adreno { .. }) || family.drivers().is_empty() {
        return LocalSupport::Unsupported;
    }
    let driver_ok = match &input.vulkan {
        Some(vk) => matches!(
            vk.driver_id,
            Some(DRIVER_ID_QUALCOMM_PROPRIETARY | DRIVER_ID_MESA_TURNIP)
        ),
        None => input.kgsl_present,
    };
    if driver_ok {
        LocalSupport::Untested
    } else {
        LocalSupport::Unsupported
    }
}

/// Model number from a lowercased device name such as `adreno (tm) 740`, `turnip adreno (tm) 750`
/// or `adreno623`. Names that are not a plain three-digit model (`7c+ gen 3`, `x1-85`, `8 elite`,
/// `x2-90`) give `None` rather than a guessed number.
fn adreno_model(lower: &str) -> Option<u16> {
    let rest = lower[lower.find("adreno")? + "adreno".len()..].trim_start();
    let rest = rest.strip_prefix("(tm)").unwrap_or(rest).trim_start();
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let plain_tail = matches!(rest.as_bytes().get(digits), None | Some(b' ' | b'v' | b','));
    if digits != 3 || !plain_tail {
        return None;
    }
    rest[..3].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vk(vendor_id: u32, name: &str, driver_id: Option<u32>) -> GpuProbeInput {
        GpuProbeInput {
            kgsl_present: vendor_id == VENDOR_ID_QUALCOMM,
            vulkan: Some(VulkanIdentity {
                vendor_id,
                device_name: name.to_string(),
                driver_id,
                device_id: None,
            }),
            gl_renderer: None,
            kgsl: None,
        }
    }

    #[test]
    fn adreno_7xx_with_known_driver_is_local() {
        let i = vk(VENDOR_ID_QUALCOMM, "Adreno (TM) 740", Some(8));
        assert_eq!(classify(&i), GpuFamily::Adreno { model: 740 });
        assert_eq!(local_support(&i), LocalSupport::Untested);
        let turnip = vk(VENDOR_ID_QUALCOMM, "Turnip Adreno (TM) 750", Some(18));
        assert_eq!(local_support(&turnip), LocalSupport::Untested);
    }

    #[test]
    fn adreno_requires_a_known_driver_and_supported_generation() {
        assert_eq!(
            local_support(&vk(VENDOR_ID_QUALCOMM, "Adreno (TM) 740", None)),
            LocalSupport::Unsupported
        );
        assert_eq!(
            local_support(&vk(VENDOR_ID_QUALCOMM, "Adreno (TM) 740", Some(1))),
            LocalSupport::Unsupported
        );
        assert_eq!(
            local_support(&vk(0x13B5, "Adreno (TM) 740", Some(8))),
            LocalSupport::Unsupported
        );
        for name in ["Adreno (TM) 540", "Adreno (TM) 900"] {
            assert_eq!(
                local_support(&vk(VENDOR_ID_QUALCOMM, name, Some(8))),
                LocalSupport::Unsupported
            );
        }
        for name in ["Adreno (TM) 650", "Adreno (TM) 830", "Adreno (TM) 840"] {
            assert_eq!(
                local_support(&vk(VENDOR_ID_QUALCOMM, name, Some(8))),
                LocalSupport::Untested
            );
        }
    }

    #[test]
    fn gl_renderer_is_used_only_without_vulkan() {
        let gl = GpuProbeInput {
            kgsl_present: true,
            vulkan: None,
            gl_renderer: Some("Adreno (TM) 730".into()),
            kgsl: None,
        };
        assert_eq!(local_support(&gl), LocalSupport::Untested);
        let no_kgsl = GpuProbeInput {
            kgsl_present: false,
            ..gl.clone()
        };
        assert_eq!(local_support(&no_kgsl), LocalSupport::Unsupported);
        let vk_wins = GpuProbeInput {
            vulkan: Some(VulkanIdentity {
                vendor_id: 0x13B5,
                device_name: "Mali-G710 MC10".into(),
                driver_id: Some(9),
                device_id: None,
            }),
            ..gl
        };
        assert_eq!(local_support(&vk_wins), LocalSupport::Unsupported);
    }

    #[test]
    fn k50_pro_mali_g710_needs_a_panvk_probe() {
        let i = vk(0x13B5, "Mali-G710 MC10", Some(9));
        assert_eq!(
            classify(&i),
            GpuFamily::Mali {
                model: "G710".into()
            }
        );
        assert_eq!(
            classify(&i).drivers(),
            &[DriverCandidate::PanVk, DriverCandidate::VendorBridge]
        );
        assert_eq!(local_support(&i), LocalSupport::Unsupported);
    }

    #[test]
    fn kgsl_alone_does_not_make_an_adreno() {
        let i = GpuProbeInput {
            kgsl_present: true,
            vulkan: None,
            gl_renderer: None,
            kgsl: None,
        };
        assert_eq!(local_support(&i), LocalSupport::Unsupported);
    }
}

#[cfg(test)]
#[path = "gpu_tests.rs"]
mod identity_tests;
