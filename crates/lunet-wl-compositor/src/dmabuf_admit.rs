//! Portable linux-dmabuf admission helpers.
//!
//! Kept outside `server` so Windows hosts can exercise the reject / code-4
//! policy without compiling smithay's Wayland server module.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportReject {
    /// fourcc or modifier was never advertised; report `invalid_format` (code 4).
    InvalidFormat,
    /// Advertised pair that the CPU/scanout importer still cannot use.
    Unsupported,
}

pub fn format_is_advertised(advertised: &[(u32, u64)], code: u32, modifier: u64) -> bool {
    advertised
        .iter()
        .any(|(adv_code, adv_mod)| *adv_code == code && *adv_mod == modifier)
}

pub fn import_reject_from(
    advertised: &[(u32, u64)],
    code: u32,
    modifier: u64,
    accepted: bool,
) -> Option<ImportReject> {
    if accepted {
        None
    } else if !format_is_advertised(advertised, code, modifier) {
        Some(ImportReject::InvalidFormat)
    } else {
        Some(ImportReject::Unsupported)
    }
}

fn fourcc_label(code: u32) -> String {
    let chars: String = code
        .to_le_bytes()
        .into_iter()
        .map(|byte| {
            if byte.is_ascii_graphic() {
                char::from(byte)
            } else {
                '.'
            }
        })
        .collect();
    format!("{chars} (0x{code:08x})")
}

pub fn describe_reject(
    code: u32,
    modifier: u64,
    width: u32,
    height: u32,
    planes: &[(u32, u32)],
) -> String {
    let plane_parts: Vec<String> = planes
        .iter()
        .enumerate()
        .map(|(index, (offset, stride))| {
            format!("plane{index}=offset:{offset},stride:{stride}")
        })
        .collect();
    let plane_detail = if plane_parts.is_empty() {
        "none".to_owned()
    } else {
        plane_parts.join(" ")
    };
    format!(
        "lunet-wl: linux-dmabuf rejected fourcc={} modifier=0x{modifier:016x} planes={} size={width}x{height} {plane_detail}",
        fourcc_label(code),
        planes.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARGB8888: u32 = 0x3432_5241; // AR24
    const ABGR8888: u32 = 0x3432_4241; // AB24
    const LINEAR: u64 = 0;
    const INVALID: u64 = 0x00ff_ffff_ffff_ffff;
    const AFBC: u64 = 0x0800_0000_0000_0072;

    fn advertised() -> Vec<(u32, u64)> {
        // Product feedback advertises LINEAR only. AFBC may still be accepted
        // for a host-origin buffer, but it is not in the advertised list.
        vec![(ARGB8888, LINEAR), (ABGR8888, LINEAR)]
    }

    #[test]
    fn advertised_pairs_are_linear_cpu_formats_only() {
        let adv = advertised();
        assert!(format_is_advertised(&adv, ARGB8888, LINEAR));
        assert!(format_is_advertised(&adv, ABGR8888, LINEAR));
        assert!(!format_is_advertised(&adv, ABGR8888, AFBC));
        assert!(!format_is_advertised(&adv, ARGB8888, INVALID));
        assert!(!format_is_advertised(&adv, ARGB8888, AFBC));
        assert!(!format_is_advertised(&adv, ABGR8888, INVALID));
    }

    #[test]
    fn unadvertised_modifier_or_format_is_invalid_format() {
        let adv = advertised();
        assert_eq!(
            import_reject_from(&adv, ARGB8888, INVALID, false),
            Some(ImportReject::InvalidFormat)
        );
        assert_eq!(
            import_reject_from(&adv, ARGB8888, AFBC, false),
            Some(ImportReject::InvalidFormat)
        );
        assert_eq!(
            import_reject_from(&adv, ABGR8888, AFBC, false),
            Some(ImportReject::InvalidFormat)
        );
        assert_eq!(
            import_reject_from(&adv, ARGB8888, LINEAR, false),
            Some(ImportReject::Unsupported)
        );
        assert_eq!(import_reject_from(&adv, ARGB8888, LINEAR, true), None);
        // accepted=true still admits a host-origin AFBC buffer that bypassed advertising.
        assert_eq!(import_reject_from(&adv, ABGR8888, AFBC, true), None);
    }

    #[test]
    fn reject_log_includes_fourcc_modifier_and_each_plane() {
        let line = describe_reject(ABGR8888, INVALID, 2322, 1038, &[(0, 9344), (256, 1024)]);
        assert!(line.contains("fourcc=AB24 (0x34324241)"), "{line}");
        assert!(line.contains("modifier=0x00ffffffffffffff"), "{line}");
        assert!(line.contains("planes=2"), "{line}");
        assert!(line.contains("size=2322x1038"), "{line}");
        assert!(line.contains("plane0=offset:0,stride:9344"), "{line}");
        assert!(line.contains("plane1=offset:256,stride:1024"), "{line}");
    }
}