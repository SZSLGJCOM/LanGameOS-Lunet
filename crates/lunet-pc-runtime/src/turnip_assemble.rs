//! Assemble a production [`TurnipProbe`] from a guest glibc Turnip package and KGSL facts.
//!
//! Does **not** invent Local/`Tested`: callers still pass the result through
//! [`crate::backend::select_turnip`] / [`select_backend_with_turnip`]. Missing packages yield
//! `None` (→ `TurnipMissing`). Empty Adreno Verified slots never elevate a passing probe to
//! `Tested`. Android/Bionic ICDs are marked [`TurnipAbi::Forbidden`] and must not be used as a
//! glibc guest ICD. Smoke is never filled from a recorded triad (there is no authorized one).

use std::path::Path;

use crate::backend::{SmokeTest, TurnipAbi, TurnipProbe, VulkanCaps};
use crate::gpu::KgslProbeBits;

/// Package facts gathered from a component-store tree (never from APK `nativeLibraryDir`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnipPackageFacts {
    /// `libvulkan_freedreno.so` was found in the tree.
    pub icd_found: bool,
    pub abi: TurnipAbi,
    pub elf_ok: bool,
    /// Contents of `mesa_commit.txt` when present; empty if the file is missing.
    pub mesa_commit: String,
    /// SHA-256 hex of the guest ICD; `None` if the file could not be hashed.
    pub icd_sha256: Option<String>,
    /// Optional package allow-list; `None` means any chip on an accepted Adreno tier.
    pub target_chip_ids: Option<Vec<u32>>,
}

/// Device + package facts needed to build a [`TurnipProbe`] without a live ICD smoke runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnipAssembleInput {
    pub package: Option<TurnipPackageFacts>,
    pub kgsl: Option<KgslProbeBits>,
    pub caps: Option<VulkanCaps>,
    pub smoke: Option<SmokeTest>,
}

fn empty_caps() -> VulkanCaps {
    VulkanCaps {
        api_major: 0,
        api_minor: 0,
        max_push_constants_size: 0,
        extensions: Vec::new(),
        supported_features: Vec::new(),
    }
}

/// Build a [`TurnipProbe`] when a guest Turnip ICD file is present in the package.
///
/// Incomplete or missing packages yield `None`. A found ICD always produces `Some`, even when
/// ABI/ELF/pin/KGSL will fail inside `select_turnip` (so the `NoLocal` reason is visible).
/// Caps/smoke default to empty / [`SmokeTest::NotRun`]; they are never invented from a
/// Verified fingerprint (Adreno slots are empty).
pub fn assemble_turnip_probe(input: &TurnipAssembleInput) -> Option<TurnipProbe> {
    let package = input.package.as_ref()?;
    if !package.icd_found {
        return None;
    }
    let kgsl = input.kgsl.as_ref();
    Some(TurnipProbe {
        installed: true,
        caps: input.caps.clone().unwrap_or_else(empty_caps),
        smoke: input.smoke.unwrap_or(SmokeTest::NotRun),
        abi: package.abi,
        elf_ok: package.elf_ok,
        mesa_commit: package.mesa_commit.clone(),
        kgsl_open_ok: kgsl.map(|k| k.open_ok).unwrap_or(false),
        kgsl_ioctl_failed: kgsl.map(|k| k.ioctl_failed).unwrap_or(false),
        chip_id: kgsl.and_then(|k| k.chip_id),
        target_chip_ids: package.target_chip_ids.clone(),
        icd_sha256: package.icd_sha256.clone(),
    })
}

/// Result of the guest-ICD ELF/ABI gate (`gate_elf_glibc_icd` equivalent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlibcIcdElf {
    /// AArch64 ELF that needs glibc (`libc.so.6`) and is not an Android linker image.
    Ok,
    /// Bionic / AdrenoTools / Android linker — must not enter the glibc guest.
    Forbidden,
    /// Not an acceptable ELF (wrong kind, machine, or unreadable dynamic table).
    Reject,
}

/// Inspect a guest ICD image. Only [`GlibcIcdElf::Ok`] may proceed as [`TurnipAbi::GlibcIcd`].
pub fn gate_elf_glibc_icd(data: &[u8]) -> GlibcIcdElf {
    const AARCH64: u16 = 183;
    if data.len() < 64 || data.get(0..4) != Some(&[0x7f, b'E', b'L', b'F']) {
        return GlibcIcdElf::Reject;
    }
    if data[4] != 2 || data[5] != 1 {
        return GlibcIcdElf::Reject;
    }
    let e_type = u16::from_le_bytes([data[16], data[17]]);
    if e_type != 2 && e_type != 3 {
        return GlibcIcdElf::Reject;
    }
    let machine = u16::from_le_bytes([data[18], data[19]]);
    if machine != AARCH64 {
        return GlibcIcdElf::Reject;
    }
    let Some((interp, needed)) = elf64_interp_and_needed(data) else {
        return GlibcIcdElf::Reject;
    };
    if interp.as_deref().is_some_and(is_android_linker) || needed.iter().any(|n| n == "libc.so") {
        return GlibcIcdElf::Forbidden;
    }
    if needed.iter().any(|n| n == "libc.so.6") {
        GlibcIcdElf::Ok
    } else {
        GlibcIcdElf::Reject
    }
}

fn is_android_linker(interp: &str) -> bool {
    let name = interp.rsplit('/').next().unwrap_or(interp);
    name == "linker" || name == "linker64" || interp.contains("/system/bin/linker")
}

fn elf64_interp_and_needed(data: &[u8]) -> Option<(Option<String>, Vec<String>)> {
    let phoff = u64::from_le_bytes(data.get(32..40)?.try_into().ok()?);
    let phentsize = u16::from_le_bytes(data.get(54..56)?.try_into().ok()?) as u64;
    let phnum = u16::from_le_bytes(data.get(56..58)?.try_into().ok()?) as u64;
    if phentsize < 56 {
        return None;
    }
    let mut interp = None;
    let mut loads = Vec::new();
    let mut dyn_off = None;
    let mut dyn_sz = None;
    for i in 0..phnum {
        let span = i.checked_mul(phentsize)?;
        let off = phoff.checked_add(span)? as usize;
        let end = off.checked_add(56)?;
        if end > data.len() {
            return None;
        }
        let p_type = u32::from_le_bytes(data[off..off + 4].try_into().ok()?);
        let p_offset = u64::from_le_bytes(data[off + 8..off + 16].try_into().ok()?);
        let p_vaddr = u64::from_le_bytes(data[off + 16..off + 24].try_into().ok()?);
        let p_filesz = u64::from_le_bytes(data[off + 32..off + 40].try_into().ok()?);
        match p_type {
            1 => loads.push((p_vaddr, p_offset, p_filesz)),
            2 => {
                dyn_off = Some(p_offset);
                dyn_sz = Some(p_filesz);
            }
            3 => {
                let start = p_offset as usize;
                let stop = start.checked_add(p_filesz as usize)?;
                if stop > data.len() {
                    return None;
                }
                let raw = &data[start..stop];
                let bytes = raw.split(|&b| b == 0).next().unwrap_or(raw);
                interp = Some(String::from_utf8_lossy(bytes).into_owned());
            }
            _ => {}
        }
    }
    let (dyn_off, dyn_sz) = (dyn_off?, dyn_sz?);
    let dyn_start = dyn_off as usize;
    let dyn_end = dyn_start.checked_add(dyn_sz as usize)?;
    if dyn_end > data.len() {
        return None;
    }
    let dyn_bytes = &data[dyn_start..dyn_end];
    let mut strtab_va = None;
    let mut needed_offs = Vec::new();
    for entry in dyn_bytes.as_chunks::<16>().0 {
        let words = entry.as_chunks::<8>().0;
        let tag = i64::from_le_bytes(words[0]);
        let val = u64::from_le_bytes(words[1]);
        match tag {
            0 => break,
            1 => needed_offs.push(val),
            5 => strtab_va = Some(val),
            _ => {}
        }
    }
    let strtab_va = strtab_va?;
    let strtab_off = vaddr_to_off(&loads, strtab_va)? as usize;
    if strtab_off >= data.len() {
        return None;
    }
    let mut needed = Vec::new();
    for off in needed_offs {
        let start = strtab_off.checked_add(off as usize)?;
        if start >= data.len() {
            return None;
        }
        let end = data[start..]
            .iter()
            .position(|&b| b == 0)
            .map(|n| start + n)
            .unwrap_or(data.len());
        needed.push(String::from_utf8_lossy(&data[start..end]).into_owned());
    }
    Some((interp, needed))
}

fn vaddr_to_off(loads: &[(u64, u64, u64)], vaddr: u64) -> Option<u64> {
    for &(v0, off, sz) in loads {
        if vaddr >= v0 {
            let delta = vaddr - v0;
            if delta < sz {
                return off.checked_add(delta);
            }
        }
    }
    None
}

/// Map [`GlibcIcdElf`] onto the probe ABI / `elf_ok` bits.
pub fn abi_from_elf_gate(gate: GlibcIcdElf) -> (TurnipAbi, bool) {
    match gate {
        GlibcIcdElf::Ok => (TurnipAbi::GlibcIcd, true),
        GlibcIcdElf::Forbidden => (TurnipAbi::Forbidden, true),
        GlibcIcdElf::Reject => (TurnipAbi::GlibcIcd, false),
    }
}

/// Read `gpu_model` / `gpu_chipid` (with a `chipid` fallback) under a KGSL sysfs node.
pub fn read_kgsl_sysfs(kgsl_dir: &Path) -> (Option<String>, Option<String>) {
    let read = |name: &str| {
        std::fs::read_to_string(kgsl_dir.join(name))
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    };
    let model = read("gpu_model");
    let chipid = read("gpu_chipid").or_else(|| read("chipid"));
    (model, chipid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{BackendDecision, NoBackendReason, select_backend_with_turnip};
    use crate::driver_plan::{TURNIP_MESA_PIN, VERIFIED_ADRENO_CHIP_ID, VERIFIED_ADRENO_ICD_SHA256};
    use crate::gpu::{GpuFamily, LocalSupport};

    const AARCH64: u16 = 183;

    fn elf64_dyn(machine: u16, interp: Option<&str>, needed: &[&str]) -> Vec<u8> {
        let interp_bytes = interp.map(|s| {
            let mut b = s.as_bytes().to_vec();
            if !b.ends_with(&[0]) {
                b.push(0);
            }
            b
        });
        let mut strtab = vec![0u8];
        let mut needed_off = Vec::new();
        for name in needed {
            needed_off.push(strtab.len() as u64);
            strtab.extend_from_slice(name.as_bytes());
            strtab.push(0);
        }
        let phnum: u16 = if interp_bytes.is_some() { 3 } else { 2 };
        let phoff = 64u64;
        let phentsize = 56u16;
        let dyn_entries = needed.len() + 2; // NEEDED* + STRTAB + NULL
        let mut file_off = phoff as usize + phentsize as usize * phnum as usize;
        let interp_off = file_off;
        if let Some(ref ib) = interp_bytes {
            file_off += ib.len();
        }
        file_off = (file_off + 7) & !7;
        let dyn_off = file_off;
        file_off += dyn_entries * 16;
        let strtab_off = file_off;
        let total = strtab_off + strtab.len();
        let mut data = vec![0u8; total];
        data[0..4].copy_from_slice(&[0x7f, b'E', b'L', b'F']);
        data[4] = 2;
        data[5] = 1;
        data[16..18].copy_from_slice(&3u16.to_le_bytes());
        data[18..20].copy_from_slice(&machine.to_le_bytes());
        data[32..40].copy_from_slice(&phoff.to_le_bytes());
        data[54..56].copy_from_slice(&phentsize.to_le_bytes());
        data[56..58].copy_from_slice(&phnum.to_le_bytes());

        let mut ph = 64usize;
        let write_phdr = |data: &mut [u8], ph: &mut usize, typ: u32, off: u64, vaddr: u64, sz: u64| {
            data[*ph..*ph + 4].copy_from_slice(&typ.to_le_bytes());
            data[*ph + 8..*ph + 16].copy_from_slice(&off.to_le_bytes());
            data[*ph + 16..*ph + 24].copy_from_slice(&vaddr.to_le_bytes());
            data[*ph + 32..*ph + 40].copy_from_slice(&sz.to_le_bytes());
            data[*ph + 40..*ph + 48].copy_from_slice(&sz.to_le_bytes());
            *ph += 56;
        };
        // PT_LOAD covering the whole file at vaddr 0 so STRTAB vaddr == file offset.
        write_phdr(&mut data, &mut ph, 1, 0, 0, total as u64);
        if let Some(ref ib) = interp_bytes {
            write_phdr(&mut data, &mut ph, 3, interp_off as u64, interp_off as u64, ib.len() as u64);
            data[interp_off..interp_off + ib.len()].copy_from_slice(ib);
        }
        write_phdr(
            &mut data,
            &mut ph,
            2,
            dyn_off as u64,
            dyn_off as u64,
            (dyn_entries * 16) as u64,
        );
        let mut dyn_cur = dyn_off;
        let put_dyn = |data: &mut [u8], cur: &mut usize, tag: i64, val: u64| {
            data[*cur..*cur + 8].copy_from_slice(&tag.to_le_bytes());
            data[*cur + 8..*cur + 16].copy_from_slice(&val.to_le_bytes());
            *cur += 16;
        };
        for off in needed_off {
            put_dyn(&mut data, &mut dyn_cur, 1, off);
        }
        put_dyn(&mut data, &mut dyn_cur, 5, strtab_off as u64);
        put_dyn(&mut data, &mut dyn_cur, 0, 0);
        data[strtab_off..strtab_off + strtab.len()].copy_from_slice(&strtab);
        data
    }

    fn glibc_pkg() -> TurnipPackageFacts {
        TurnipPackageFacts {
            icd_found: true,
            abi: TurnipAbi::GlibcIcd,
            elf_ok: true,
            mesa_commit: TURNIP_MESA_PIN.to_owned(),
            icd_sha256: Some("ab".repeat(32)),
            target_chip_ids: None,
        }
    }

    fn kgsl_ok() -> KgslProbeBits {
        KgslProbeBits {
            sysfs_gpu_model: Some("Adreno730".into()),
            sysfs_gpu_chipid: Some("0x43050a01".into()),
            open_ok: true,
            chip_id: Some(0x4305_0a01),
            ver: None,
            ioctl_failed: false,
        }
    }

    fn passing_caps() -> VulkanCaps {
        use crate::backend::{DXVK_REQUIRED_EXTENSIONS, DXVK_REQUIRED_FEATURES};
        VulkanCaps {
            api_major: 1,
            api_minor: 4,
            max_push_constants_size: 256,
            extensions: DXVK_REQUIRED_EXTENSIONS.iter().map(|s| (*s).to_owned()).collect(),
            supported_features: DXVK_REQUIRED_FEATURES.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    fn decide(turnip: Option<&TurnipProbe>, model: u16) -> BackendDecision {
        select_backend_with_turnip(&GpuFamily::Adreno { model }, None, turnip)
    }

    #[test]
    fn missing_package_yields_none_and_turnip_missing() {
        assert!(assemble_turnip_probe(&TurnipAssembleInput {
            package: None,
            kgsl: Some(kgsl_ok()),
            caps: Some(passing_caps()),
            smoke: Some(SmokeTest::Passed),
        })
        .is_none());
        assert_eq!(
            decide(None, 740),
            BackendDecision::NoLocal(NoBackendReason::TurnipMissing)
        );
    }

    #[test]
    fn bionic_package_is_forbidden_not_missing() {
        let mut pkg = glibc_pkg();
        pkg.abi = TurnipAbi::Forbidden;
        let probe = assemble_turnip_probe(&TurnipAssembleInput {
            package: Some(pkg),
            kgsl: Some(kgsl_ok()),
            caps: Some(passing_caps()),
            smoke: Some(SmokeTest::Passed),
        })
        .unwrap();
        assert_eq!(
            decide(Some(&probe), 740),
            BackendDecision::NoLocal(NoBackendReason::ForbiddenAbi)
        );
    }

    #[test]
    fn kgsl_open_failure_is_recorded() {
        let mut kgsl = kgsl_ok();
        kgsl.open_ok = false;
        let probe = assemble_turnip_probe(&TurnipAssembleInput {
            package: Some(glibc_pkg()),
            kgsl: Some(kgsl),
            caps: Some(passing_caps()),
            smoke: Some(SmokeTest::Passed),
        })
        .unwrap();
        assert!(!probe.kgsl_open_ok);
        assert_eq!(
            decide(Some(&probe), 740),
            BackendDecision::NoLocal(NoBackendReason::KgslOpenFailed)
        );
    }

    #[test]
    fn smoke_defaults_to_not_run_and_is_never_invented() {
        let probe = assemble_turnip_probe(&TurnipAssembleInput {
            package: Some(glibc_pkg()),
            kgsl: Some(kgsl_ok()),
            caps: None,
            smoke: None,
        })
        .unwrap();
        assert_eq!(probe.smoke, SmokeTest::NotRun);
        assert_eq!(
            decide(Some(&probe), 740),
            BackendDecision::NoLocal(NoBackendReason::SmokeNotRun)
        );
    }

    #[test]
    fn passing_probe_stays_untested_without_device_triad() {
        assert!(VERIFIED_ADRENO_CHIP_ID.is_none());
        assert!(VERIFIED_ADRENO_ICD_SHA256.is_empty());
        let probe = assemble_turnip_probe(&TurnipAssembleInput {
            package: Some(glibc_pkg()),
            kgsl: Some(kgsl_ok()),
            caps: Some(passing_caps()),
            smoke: Some(SmokeTest::Passed),
        })
        .unwrap();
        assert_eq!(
            decide(Some(&probe), 740),
            BackendDecision::Local {
                backend: crate::backend::GpuBackend::TurnipA7xx,
                support: LocalSupport::Untested,
            }
        );
    }

    #[test]
    fn a8xx_is_local_untested_with_passing_probe_and_a5xx_stays_unsupported() {
        let probe = assemble_turnip_probe(&TurnipAssembleInput {
            package: Some(glibc_pkg()),
            kgsl: Some(kgsl_ok()),
            caps: Some(passing_caps()),
            smoke: Some(SmokeTest::Passed),
        })
        .unwrap();
        assert_eq!(
            decide(Some(&probe), 830),
            BackendDecision::Local {
                backend: crate::backend::GpuBackend::TurnipA8xx,
                support: LocalSupport::Untested,
            }
        );
        assert_eq!(
            decide(Some(&probe), 540),
            BackendDecision::NoLocal(NoBackendReason::UnsupportedGpu)
        );
    }

    #[test]
    fn elf_gate_accepts_glibc_and_rejects_bionic() {
        let glibc = elf64_dyn(
            AARCH64,
            Some("/lib/ld-linux-aarch64.so.1"),
            &["libc.so.6", "libdrm.so.2"],
        );
        assert_eq!(gate_elf_glibc_icd(&glibc), GlibcIcdElf::Ok);
        let bionic = elf64_dyn(
            AARCH64,
            Some("/system/bin/linker64"),
            &["libc.so", "libdl.so", "libm.so"],
        );
        assert_eq!(gate_elf_glibc_icd(&bionic), GlibcIcdElf::Forbidden);
        let bionic_needed_only = elf64_dyn(AARCH64, None, &["libc.so"]);
        assert_eq!(gate_elf_glibc_icd(&bionic_needed_only), GlibcIcdElf::Forbidden);
        assert_eq!(gate_elf_glibc_icd(b"not elf"), GlibcIcdElf::Reject);
        let x86 = elf64_dyn(62, Some("/lib64/ld-linux-x86-64.so.2"), &["libc.so.6"]);
        assert_eq!(gate_elf_glibc_icd(&x86), GlibcIcdElf::Reject);
    }

    #[test]
    fn kgsl_sysfs_reads_model_and_chipid() {
        let dir = std::env::temp_dir().join(format!("lunet-kgsl-sysfs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("gpu_model"), "Adreno730\n").unwrap();
        std::fs::write(dir.join("gpu_chipid"), " 0x43050a01 ").unwrap();
        assert_eq!(
            read_kgsl_sysfs(&dir),
            (
                Some("Adreno730".into()),
                Some("0x43050a01".into())
            )
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
