//! Immutable facts from the 2026-11-03 K50 Pro Android ICD probe, not a requirement table.
//!
//! Keep this identity separate from the active driver pin: updating that pin must not lend
//! a new driver this historical result. See the fixture header for the source and its digest.

use crate::backend::VulkanCaps;

const GPU_ID: u32 = 0xa862_0004;
const CSF_UAPI: (u16, u16) = (1, 18);
const ANDROID_ICD_SHA256: &str = "df3793e8f7b4766c2bba45d44872e7b9b65dfbff23e87f42f1f7cbedcfd6ed0d";
const CAPS: &str = include_str!("fixtures/k50_pro_panvk_v26_3_1.txt");

pub(super) fn matches(gpu_id: u32, sha: &str, uapi: (u16, u16)) -> bool {
    gpu_id == GPU_ID && uapi == CSF_UAPI && sha.eq_ignore_ascii_case(ANDROID_ICD_SHA256)
}

pub(super) fn caps() -> VulkanCaps {
    let mut caps = VulkanCaps::default();
    // This is a checked-in, normalized measurement fixture, not external runtime input.
    for line in CAPS.lines().filter(|line| !line.starts_with('#')) {
        match line.split_once(' ') {
            Some(("api", value)) => {
                let (major, minor) = value.split_once('.').expect("recorded API major.minor");
                caps.api_major = major.parse().expect("recorded API major");
                caps.api_minor = minor.parse().expect("recorded API minor");
            }
            Some(("push", value)) => {
                caps.max_push_constants_size = value.parse().expect("recorded push constant size");
            }
            Some(("ext", name)) => caps.extensions.push(name.to_owned()),
            Some(("feature", name)) => caps.supported_features.push(name.to_owned()),
            _ => panic!("invalid recorded PanVK capability: {line}"),
        }
    }
    caps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_result_belongs_only_to_the_measured_driver_and_device() {
        assert!(matches(GPU_ID, ANDROID_ICD_SHA256, CSF_UAPI));
        assert!(!matches(0xa867_0000, ANDROID_ICD_SHA256, CSF_UAPI));
        assert!(!matches(GPU_ID, &"0".repeat(64), CSF_UAPI));
        assert!(!matches(GPU_ID, ANDROID_ICD_SHA256, (1, 19)));
    }
}
