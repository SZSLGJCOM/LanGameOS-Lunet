//! Pure, zero-dependency helpers for `lunet-gpu-probe vkcollect`:
//! - RFC 6234 SHA-256 of the actual guest glibc Vulkan ICD `.so` file
//! - Minimal Vulkan ICD manifest JSON `"library_path"` extractor (relative paths resolved
//!   against the manifest directory)
//! - Canonical `turnip-collect.txt` / `panvk-collect.txt` (`source live_guest`) serializer
//!   matching `lunet_pc_runtime::{turnip_collect, panvk_collect}` exactly.

use std::path::{Path, PathBuf};

/// Measured capabilities from a live guest Vulkan physical device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuestVulkanCaps {
    pub api_major: u32,
    pub api_minor: u32,
    pub max_push_constants_size: u32,
    pub device_name: String,
    pub extensions: Vec<String>,
    pub supported_features: Vec<String>,
}

/// Format a live guest Vulkan collect report in the exact text schema accepted by
/// `lunet_pc_runtime::turnip_collect::parse_turnip_collect_report` and
/// `lunet_pc_runtime::panvk_collect::parse_panvk_collect_report`.
pub fn format_live_guest_report(
    icd_sha256: &str,
    smoke_passed: bool,
    caps: &GuestVulkanCaps,
) -> String {
    let smoke = if smoke_passed { "passed" } else { "failed" };
    let mut text = format!(
        "source live_guest\nsmoke {smoke}\nicd_sha256 {}\n",
        icd_sha256.trim().to_ascii_lowercase()
    );
    if caps.api_major != 0 || caps.api_minor != 0 {
        text.push_str(&format!("api {}.{}\n", caps.api_major, caps.api_minor));
    }
    if caps.max_push_constants_size != 0 {
        text.push_str(&format!("push {}\n", caps.max_push_constants_size));
    }
    let mut exts = caps.extensions.clone();
    exts.retain(|e| !e.is_empty());
    exts.sort();
    exts.dedup();
    for ext in exts {
        text.push_str(&format!("ext {ext}\n"));
    }
    for feat in &caps.supported_features {
        if !feat.is_empty() {
            text.push_str(&format!("feature {feat}\n"));
        }
    }
    text
}

/// Extract `"library_path"` from a Khronos Vulkan ICD JSON manifest (`ICD.library_path`).
/// Handles escaped backslashes/slashes and resolves relative paths against `manifest_dir`.
pub fn parse_icd_library_path(json_text: &str, manifest_dir: &Path) -> Option<PathBuf> {
    let key = "\"library_path\"";
    let start = json_text.find(key)? + key.len();
    let rest = &json_text[start..];
    let colon = rest.find(':')?;
    let after_colon = rest[colon + 1..].trim_start();
    let bytes = after_colon.as_bytes();
    if *bytes.first()? != b'"' {
        return None;
    }
    let mut out = String::new();
    let mut i = 1usize;
    while i < bytes.len() {
        let ch = bytes[i];
        if ch == b'\\' {
            i += 1;
            if i >= bytes.len() {
                return None;
            }
            match bytes[i] {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                other => out.push(other as char),
            }
            i += 1;
        } else if ch == b'"' {
            break;
        } else {
            out.push(ch as char);
            i += 1;
        }
    }
    if out.is_empty() {
        return None;
    }
    let candidate = PathBuf::from(&out);
    if candidate.is_absolute() {
        Some(candidate)
    } else if out.contains('/') || out.contains('\\') {
        Some(manifest_dir.join(candidate))
    } else {
        let beside = manifest_dir.join(&candidate);
        if beside.is_file() {
            Some(beside)
        } else {
            Some(candidate)
        }
    }
}

/// Resolve an input path (either a `.json` ICD manifest or a `.so` directly) to the ICD `.so` path.
pub fn resolve_icd_so_path(input: &Path) -> Result<PathBuf, String> {
    let is_json = input
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("json"));
    if !is_json {
        return Ok(input.to_path_buf());
    }
    let text = std::fs::read_to_string(input)
        .map_err(|e| format!("read ICD json {}: {e}", input.display()))?;
    let dir = input.parent().unwrap_or_else(|| Path::new("."));
    parse_icd_library_path(&text, dir)
        .ok_or_else(|| format!("missing library_path in {}", input.display()))
}

/// Pure RFC 6234 SHA-256 (lowercase hex) so `lunet-gpu-probe` stays zero-dependency.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let pad_zeros = (56usize.wrapping_sub((data.len() + 1) % 64)) % 64;
    let total_len = data.len() + 1 + pad_zeros + 8;
    let mut buf = Vec::with_capacity(total_len);
    buf.extend_from_slice(data);
    buf.push(0x80);
    buf.resize(buf.len() + pad_zeros, 0);
    buf.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in buf.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (dst, &word) in w.iter_mut().zip(chunk.as_chunks::<4>().0) {
            *dst = u32::from_be_bytes(word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        for byte in word.to_be_bytes() {
            hex.push_str(&format!("{byte:02x}"));
        }
    }
    hex
}

/// Hash a file on disk using [`sha256_hex`].
pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    Ok(sha256_hex(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_standard_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"lunet-attached-icd-fixture"),
            "07e458c4a0077f1e3d48486c6ee118f75bd2190ad283641962444eb69a890c23"
        );
    }

    #[test]
    fn parse_icd_library_path_handles_absolute_and_relative_json() {
        let abs = r#"{
            "file_format_version": "1.0.0",
            "ICD": {
                "library_path": "/opt/lunet/vulkan/libvulkan_freedreno.so",
                "api_version": "1.4.300"
            }
        }"#;
        assert_eq!(
            parse_icd_library_path(abs, Path::new("/opt/lunet/vulkan")),
            Some(PathBuf::from("/opt/lunet/vulkan/libvulkan_freedreno.so"))
        );

        let rel = r#"{"ICD":{"library_path":"./lib/libvulkan_freedreno.so"}}"#;
        assert_eq!(
            parse_icd_library_path(rel, Path::new("/opt/lunet/vulkan")),
            Some(PathBuf::from("/opt/lunet/vulkan/./lib/libvulkan_freedreno.so"))
        );
    }

    #[test]
    fn format_live_guest_report_matches_turnip_and_panvk_parser_schema() {
        let caps = GuestVulkanCaps {
            api_major: 1,
            api_minor: 4,
            max_push_constants_size: 256,
            device_name: "Turnip Adreno (TM) 740".into(),
            extensions: vec![
                "VK_KHR_swapchain".into(),
                "VK_EXT_robustness2".into(),
                "VK_KHR_swapchain".into(),
            ],
            supported_features: vec!["core.geometryShader".into(), "vk13.dynamicRendering".into()],
        };
        let text = format_live_guest_report(&"AB".repeat(32), true, &caps);
        assert!(text.starts_with("source live_guest\nsmoke passed\n"));
        assert!(text.contains(&format!("icd_sha256 {}\n", "ab".repeat(32))));
        assert!(text.contains("api 1.4\npush 256\n"));
        assert_eq!(text.matches("ext VK_KHR_swapchain\n").count(), 1);
        assert!(text.contains("feature core.geometryShader\n"));
        assert!(text.contains("feature vk13.dynamicRendering\n"));
    }
}
