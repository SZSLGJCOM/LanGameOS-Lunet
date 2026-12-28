//! GPU identity classification and the separation of identity from verified support.

use super::*;

fn vk(name: &str, driver_id: Option<u32>) -> GpuProbeInput {
    GpuProbeInput {
        kgsl_present: true,
        vulkan: Some(VulkanIdentity {
            vendor_id: VENDOR_ID_QUALCOMM,
            device_name: name.to_string(),
            driver_id,
            device_id: None,
        }),
        gl_renderer: None,
        kgsl: None,
    }
}

/// Names from Mesa `src/freedreno/common/freedreno_devices.py` (main, 2026-11-01) and the
/// `Adreno (TM) NNN` form Qualcomm's driver reports.
#[test]
fn upstream_device_names_parse_to_their_model_or_unknown() {
    let cases: &[(&str, u16)] = &[
        ("Adreno (TM) 618", 618),
        ("Adreno623", 623),
        ("Adreno (TM) 650", 650),
        ("Adreno (TM) 722", 722),
        ("Adreno (TM) 740", 740),
        ("Adreno (TM) 740v3", 740),
        ("Adreno (TM) 753", 753),
        ("Turnip Adreno (TM) 750", 750),
        ("Adreno (TM) 830", 830),
        ("Adreno (TM) 830v1", 830),
        ("Adreno (TM) 840", 840),
        // Not a plain three-digit model: unknown, never a guessed 7xx.
        ("Adreno 7c+ Gen 3", 0),
        ("Adreno 7c+ Gen 3 Lite", 0),
        ("Adreno 8c Gen 3", 0),
        ("Adreno X1-85", 0),
        ("Adreno X1-45", 0),
        ("Adreno (TM) X2-85", 0),
        ("Adreno (TM) X2-90", 0),
        ("Adreno (TM) 8 Elite", 0),
        ("Adreno (TM) 7400", 0),
    ];
    for &(name, model) in cases {
        assert_eq!(
            classify(&vk(name, Some(DRIVER_ID_MESA_TURNIP))),
            GpuFamily::Adreno { model },
            "{name}"
        );
    }
}

#[test]
fn unknown_adreno_names_have_no_local_driver() {
    for name in ["Adreno 7c+ Gen 3", "Adreno X1-85", "Adreno (TM) 8 Elite"] {
        assert_eq!(
            local_support(&vk(name, Some(DRIVER_ID_QUALCOMM_PROPRIETARY))),
            LocalSupport::Unsupported,
            "{name}"
        );
    }
}

#[test]
fn no_adreno_is_tested_not_even_with_the_host_proprietary_driver() {
    for driver in [DRIVER_ID_QUALCOMM_PROPRIETARY, DRIVER_ID_MESA_TURNIP] {
        for name in ["Adreno (TM) 725", "Adreno (TM) 740", "Adreno (TM) 750"] {
            assert_eq!(
                local_support(&vk(name, Some(driver))),
                LocalSupport::Untested,
                "{name} driver {driver}"
            );
        }
    }
}

#[test]
fn guest_drivers_cover_supported_tiers_and_reject_neighbors() {
    use DriverCandidate::*;
    for (model, native) in [
        (600, TurnipA6xx), (699, TurnipA6xx),
        (700, TurnipA7xx), (799, TurnipA7xx),
        (800, TurnipA8xx), (899, TurnipA8xx),
    ] {
        let gpu = GpuFamily::Adreno { model };
        assert_eq!(gpu.drivers(), &[native, VendorBridge], "{model}");
        assert_ne!(local_support(&vk(&format!("Adreno {model}"), Some(8))), LocalSupport::Tested);
    }
    for model in [0, 540, 599, 900] {
        assert!(GpuFamily::Adreno { model }.drivers().is_empty(), "{model}");
    }
    assert!(GpuFamily::Other { renderer: "Xclipse 940".into() }.drivers().is_empty());
}

#[test]
fn arm_mali_and_immortalis_names_share_the_panvk_family() {
    for (name, model) in [
        ("Mali-G710 MC10", "G710"),
        ("Immortalis-G715 MC11", "G715"),
        ("Immortalis-G720 MC12", "G720"),
        ("Immortalis-G925", "G925"),
        ("Mali-G1-Ultra MC12", "G1-Ultra"),
    ] {
        let mut input = vk(name, Some(9));
        input.vulkan.as_mut().unwrap().vendor_id = 0x13b5;
        assert_eq!(
            classify(&input),
            GpuFamily::Mali {
                model: model.into()
            }
        );
        // Recognizing a family is not evidence of a working driver or game.
        assert_eq!(local_support(&input), LocalSupport::Unsupported);
        assert_eq!(
            crate::backend::select_backend(&classify(&input), None),
            crate::backend::BackendDecision::NoLocal(crate::backend::NoBackendReason::PanVkMissing)
        );
    }
}

#[test]
fn arm_names_cannot_override_a_different_vulkan_vendor() {
    for vendor in [0, VENDOR_ID_QUALCOMM, 0x10de, 0x10005] {
        for name in ["Mali-G710 MC10", "Immortalis-G720 MC12"] {
            let mut input = vk(name, Some(9));
            input.vulkan.as_mut().unwrap().vendor_id = vendor;
            input.gl_renderer = Some("Mali-G710 MC10".into());
            assert_eq!(
                classify(&input),
                GpuFamily::Other {
                    renderer: name.into()
                }
            );
        }
    }
}

#[test]
fn arm_gl_fallback_requires_a_direct_renderer_name() {
    for (name, model) in [("  Immortalis-G720 MC12  ", "G720"), ("mali-g710", "g710")] {
        let input = GpuProbeInput {
            gl_renderer: Some(name.into()),
            ..Default::default()
        };
        assert_eq!(
            classify(&input),
            GpuFamily::Mali {
                model: model.into()
            }
        );
        assert_eq!(local_support(&input), LocalSupport::Unsupported);
    }
    for name in ["Mali-", "Immortalis-", "ANGLE (Mali-G710)", "FakeMali-G710"] {
        let input = GpuProbeInput {
            gl_renderer: Some(name.into()),
            ..Default::default()
        };
        assert_eq!(
            classify(&input),
            GpuFamily::Other {
                renderer: name.into()
            }
        );
    }
}
