//! Guest helper ELF acceptance for files copied into the rootfs.
//!
//! Official helpers are static `aarch64-unknown-linux-musl` binaries
//! (`crt-static`, no `PT_INTERP`). An Android NDK binary asks for
//! `/system/bin/linker64`, which the guest rootfs does not ship.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestBridgeElf {
    pub machine: u16,
    pub interp: Option<String>,
}

pub const AARCH64: u16 = 183;

pub fn inspect_guest_bridge(data: &[u8]) -> Result<GuestBridgeElf, String> {
    if data.len() >= 2 && data.starts_with(b"#!") {
        let line = data.split(|&b| b == b'\n').next().unwrap_or(data);
        let text = String::from_utf8_lossy(line);
        return Err(format!("shebang helper is not a guest ELF: {text}"));
    }
    if data.len() < 64 || data.get(0..4) != Some(&[0x7f, b'E', b'L', b'F']) {
        return Err("not an ELF image".into());
    }
    if data[4] != 2 {
        return Err("not ELF64".into());
    }
    if data[5] != 1 {
        return Err("not little-endian ELF".into());
    }
    let machine = u16::from_le_bytes([data[18], data[19]]);
    let phoff = u64::from_le_bytes(data[32..40].try_into().unwrap());
    let phentsize = u16::from_le_bytes([data[54], data[55]]) as u64;
    let phnum = u16::from_le_bytes([data[56], data[57]]) as u64;
    let mut interp = None;
    for i in 0..phnum {
        let span = i.checked_mul(phentsize).ok_or("phdr overflow")?;
        let off = phoff.checked_add(span).ok_or("phdr overflow")? as usize;
        if off.checked_add(40).ok_or("phdr truncated")? > data.len() {
            return Err("ELF program headers truncated".into());
        }
        let p_type = u32::from_le_bytes(data[off..off + 4].try_into().unwrap());
        if p_type != 3 {
            continue;
        }
        let p_offset = u64::from_le_bytes(data[off + 8..off + 16].try_into().unwrap()) as usize;
        let p_filesz = u64::from_le_bytes(data[off + 32..off + 40].try_into().unwrap()) as usize;
        let end = p_offset.checked_add(p_filesz).ok_or("interp overflow")?;
        if end > data.len() {
            return Err("PT_INTERP truncated".into());
        }
        let raw = &data[p_offset..end];
        let bytes = raw.split(|&b| b == 0).next().unwrap_or(raw);
        interp = Some(String::from_utf8_lossy(bytes).into_owned());
    }
    Ok(GuestBridgeElf { machine, interp })
}

pub fn guest_bridge_acceptable(data: &[u8]) -> Result<(), String> {
    let info = inspect_guest_bridge(data)?;
    if info.machine != AARCH64 {
        return Err(format!("e_machine={} (want AArch64)", info.machine));
    }
    match info.interp.as_deref() {
        None | Some("") => Ok(()),
        Some(interp) => Err(format!(
            "PT_INTERP={interp}; guest rootfs has no Android linker, use static musl"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elf64_le(machine: u16, interp: Option<&[u8]>) -> Vec<u8> {
        let mut data = vec![0u8; 168];
        data[0..4].copy_from_slice(&[0x7f, b'E', b'L', b'F']);
        data[4] = 2;
        data[5] = 1;
        data[18..20].copy_from_slice(&machine.to_le_bytes());
        data[32..40].copy_from_slice(&64u64.to_le_bytes());
        data[54..56].copy_from_slice(&56u16.to_le_bytes());
        if let Some(interp) = interp {
            data[56..58].copy_from_slice(&1u16.to_le_bytes());
            data[64..68].copy_from_slice(&3u32.to_le_bytes());
            data[72..80].copy_from_slice(&120u64.to_le_bytes());
            data[96..104].copy_from_slice(&(interp.len() as u64).to_le_bytes());
            data[120..120 + interp.len()].copy_from_slice(interp);
        } else {
            data[56..58].copy_from_slice(&0u16.to_le_bytes());
        }
        data
    }

    #[test]
    fn bundled_helpers_match_their_pins_and_run_without_an_android_linker() {
        use lunet_pc_runtime::manifest::Sha256Digest;
        use sha2::{Digest, Sha256};
        use std::{fs, path::Path};

        for name in ["lunet-xim-bridge", "lunet-lsof"] {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join(name)
                .join("dist");
            let payload = fs::read(dir.join(name)).unwrap_or_else(|e| {
                panic!("{name}: {e}. Run scripts/lunet-guest-payloads.ps1 first")
            });
            let pin = fs::read_to_string(dir.join(format!("{name}.sha256"))).expect("payload pin");
            assert_eq!(
                Sha256Digest(Sha256::digest(&payload).into()).to_string(),
                pin.trim(),
                "{name}"
            );
            guest_bridge_acceptable(&payload).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    #[test]
    fn static_aarch64_is_accepted() {
        assert!(guest_bridge_acceptable(&elf64_le(AARCH64, None)).is_ok());
    }

    #[test]
    fn android_linker_is_rejected() {
        let err = guest_bridge_acceptable(&elf64_le(AARCH64, Some(b"/system/bin/linker64\0")))
            .expect_err("android interp");
        assert!(err.contains("/system/bin/linker64"), "{err}");
    }

    #[test]
    fn shebang_is_rejected() {
        let err = guest_bridge_acceptable(b"#!/system/bin/sh\n").expect_err("shebang");
        assert!(err.contains("shebang"), "{err}");
    }
}
