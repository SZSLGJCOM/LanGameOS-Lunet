//! Host-testable lookup of a guest glibc Turnip ICD in the component store.
//!
//! Production probes must inspect the selected `vulkanDriver` tree under
//! `files/components`, never APK `nativeLibraryDir` (that path holds Android/Bionic
//! ICDs and must not be treated as a glibc guest driver). [`Store::open`] is not used
//! here because it creates store directories as a side effect.

use std::path::{Path, PathBuf};

use crate::android_icd_probe::load_icd_report;
use lunet_components::manifest::Slot;
use lunet_components::store::{Store, decode_state};
use lunet_pc_runtime::backend::NoBackendReason;
use lunet_pc_runtime::gpu::GpuProbeInput;
use lunet_pc_runtime::manifest::Sha256Digest;
use lunet_pc_runtime::turnip_assemble::{
    TurnipPackageFacts, abi_from_elf_gate, gate_elf_glibc_icd,
};
use lunet_pc_runtime::turnip_collect::{
    TurnipCollectDecision, apply_turnip_collection, parse_turnip_collect_report,
};

const FREEDRENO_ICD: &str = "libvulkan_freedreno.so";
const MESA_COMMIT_FILE: &str = "mesa_commit.txt";
const WALK_DEPTH: u32 = 8;

fn find_named(root: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    let entries = std::fs::read_dir(root).ok()?;
    let mut dirs = Vec::new();
    for ent in entries.flatten() {
        let path = ent.path();
        if path.is_dir() {
            dirs.push(path);
        } else if path.file_name().is_some_and(|n| n == name) {
            return Some(path);
        }
    }
    for dir in dirs {
        if let Some(found) = find_named(&dir, name, depth - 1) {
            return Some(found);
        }
    }
    None
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) enum SelectedDriver {
    #[default]
    Missing,
    Archive,
    Unpacked(PathBuf),
}

impl SelectedDriver {
    pub(crate) fn load(root: Option<&Path>) -> Self {
        root.and_then(selected_driver).unwrap_or_default()
    }

    pub(crate) fn tree(&self) -> Option<&Path> {
        match self {
            Self::Unpacked(path) => Some(path),
            _ => None,
        }
    }

    /// Only the session worker can unpack and measure the driver. Setup never grants playback.
    pub(crate) fn needs_setup(
        &self,
        reason: Option<&NoBackendReason>,
        local_ready: bool,
        can_measure: bool,
    ) -> bool {
        match reason {
            Some(NoBackendReason::TurnipMissing | NoBackendReason::PanVkMissing) => {
                local_ready || matches!(self, Self::Archive)
            }
            Some(NoBackendReason::SmokeNotRun) => can_measure,
            _ => false,
        }
    }
}

/// Read the selection without creating a store. The archive can outlive an APK or catalog upgrade.
fn selected_driver(store_root: &Path) -> Option<SelectedDriver> {
    let bytes = std::fs::read(store_root.join("state.json")).ok()?;
    let state = decode_state(&bytes).ok()?;
    let id = state.selected.get(&Slot::VulkanDriver)?;
    let installed = state.installed.get(id)?;
    if installed.slot != Slot::VulkanDriver {
        return None;
    }
    let tree = store_root.join("trees").join(id).join(&installed.sha256);
    match tree.symlink_metadata() {
        Ok(meta) => meta.is_dir().then_some(SelectedDriver::Unpacked(tree)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let file = store_root.join(Store::payload_rel(id, &installed.sha256));
            let meta = file.symlink_metadata().ok()?;
            (meta.is_file() && meta.len() == installed.size && installed.size > 0)
                .then_some(SelectedDriver::Archive)
        }
        Err(_) => None,
    }
}

/// Inspect a component tree for a guest Turnip ICD. Returns `None` when
/// `libvulkan_freedreno.so` is absent (PanVK or empty trees do not count).
pub(crate) fn package_facts_from_tree(tree: &Path) -> Option<TurnipPackageFacts> {
    use sha2::{Digest, Sha256};

    let icd = find_named(tree, FREEDRENO_ICD, WALK_DEPTH)?;
    // Inspect and fingerprint one snapshot, even if the selected tree changes.
    let bytes = std::fs::read(icd).ok();
    let (abi, elf_ok) = abi_from_elf_gate(gate_elf_glibc_icd(bytes.as_deref().unwrap_or_default()));
    let icd_sha256 = bytes.map(|data| Sha256Digest(Sha256::digest(data).into()).to_string());
    let mesa_commit = find_named(tree, MESA_COMMIT_FILE, WALK_DEPTH)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    Some(TurnipPackageFacts {
        icd_found: true,
        abi,
        elf_ok,
        mesa_commit,
        icd_sha256,
        target_chip_ids: None,
    })
}

/// Why assemble returned `None`, without inventing a SHA or Tested.
fn classify_turnip_assemble(
    tree_present: bool,
    package: Option<&TurnipPackageFacts>,
    assembled: bool,
) -> &'static str {
    if assembled {
        return "assembled";
    }
    if !tree_present {
        return "turnip_tree_missing";
    }
    if package.is_none() {
        return "freedreno_icd_missing";
    }
    "assemble_incomplete"
}

pub(crate) const COLLECT_REPORT_NAME: &str = "turnip-collect.txt";

/// Only the selected guest driver can supply a Turnip measurement.
fn load_turnip_collection_for_package(
    store_root: Option<&Path>,
    package: Option<&TurnipPackageFacts>,
) -> TurnipCollectDecision {
    let sha = package.and_then(|p| p.icd_sha256.as_deref());
    load_icd_report(store_root, COLLECT_REPORT_NAME, |text| {
        let report = text.map(parse_turnip_collect_report);
        apply_turnip_collection(sha, report.as_ref())
    })
}

pub(crate) fn try_assemble_turnip_probe(
    input: &GpuProbeInput,
    store_root: Option<&Path>,
    tree: Option<&Path>,
) -> (Option<lunet_pc_runtime::backend::TurnipProbe>, String) {
    use lunet_pc_runtime::backend::{SmokeTest, TurnipAbi};
    use lunet_pc_runtime::turnip_assemble::{TurnipAssembleInput, assemble_turnip_probe};

    let package = tree.and_then(package_facts_from_tree);
    let collection = load_turnip_collection_for_package(store_root, package.as_ref());
    let facts = TurnipAssembleInput {
        package,
        kgsl: input.kgsl.clone(),
        caps: collection.caps,
        smoke: collection.smoke,
    };
    let assembled = assemble_turnip_probe(&facts);
    let reason =
        classify_turnip_assemble(tree.is_some(), facts.package.as_ref(), assembled.is_some());
    let line = match &assembled {
        Some(probe) => {
            let abi = match probe.abi {
                TurnipAbi::GlibcIcd => "glibc_icd",
                TurnipAbi::Forbidden => "forbidden",
            };
            let smoke = match probe.smoke {
                SmokeTest::Passed => "passed",
                SmokeTest::NotRun => "not_run",
                SmokeTest::Failed => "failed",
            };
            format!(
                "turnip_probe=present assemble={reason} abi={abi} elf={} mesa={} sha={:?} smoke={smoke} {} kgsl_open={} kgsl_ioctl_failed={} chip_id={:?}",
                probe.elf_ok,
                probe.mesa_commit,
                probe.icd_sha256,
                collection.trace,
                probe.kgsl_open_ok,
                probe.kgsl_ioctl_failed,
                probe.chip_id
            )
        }
        None => format!("turnip_probe=absent assemble={reason} {}", collection.trace),
    };
    (assembled, line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lunet_pc_runtime::backend::{
        BackendDecision, DXVK_REQUIRED_EXTENSIONS, DXVK_REQUIRED_FEATURES, GpuBackend,
        NoBackendReason, SmokeTest, TurnipAbi, VulkanCaps, select_backend_with_turnip,
    };
    use lunet_pc_runtime::driver_plan::{
        TURNIP_MESA_PIN, VERIFIED_ADRENO_CHIP_ID, VERIFIED_ADRENO_ICD_SHA256,
    };
    use lunet_pc_runtime::gpu::{GpuFamily, KgslProbeBits, LocalSupport};
    use lunet_pc_runtime::turnip_assemble::{TurnipAssembleInput, assemble_turnip_probe};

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
        let dyn_entries = needed.len() + 2;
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
        let write_phdr =
            |data: &mut [u8], ph: &mut usize, typ: u32, off: u64, vaddr: u64, sz: u64| {
                data[*ph..*ph + 4].copy_from_slice(&typ.to_le_bytes());
                data[*ph + 8..*ph + 16].copy_from_slice(&off.to_le_bytes());
                data[*ph + 16..*ph + 24].copy_from_slice(&vaddr.to_le_bytes());
                data[*ph + 32..*ph + 40].copy_from_slice(&sz.to_le_bytes());
                data[*ph + 40..*ph + 48].copy_from_slice(&sz.to_le_bytes());
                *ph += 56;
            };
        write_phdr(&mut data, &mut ph, 1, 0, 0, total as u64);
        if let Some(ref ib) = interp_bytes {
            write_phdr(
                &mut data,
                &mut ph,
                3,
                interp_off as u64,
                interp_off as u64,
                ib.len() as u64,
            );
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

    fn glibc_elf() -> Vec<u8> {
        elf64_dyn(AARCH64, Some("/lib/ld-linux-aarch64.so.1"), &["libc.so.6"])
    }

    fn bionic_elf() -> Vec<u8> {
        elf64_dyn(AARCH64, Some("/system/bin/linker64"), &["libc.so"])
    }

    fn caps() -> VulkanCaps {
        VulkanCaps {
            api_major: 1,
            api_minor: 4,
            max_push_constants_size: 256,
            extensions: DXVK_REQUIRED_EXTENSIONS
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            supported_features: DXVK_REQUIRED_FEATURES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
        }
    }

    fn kgsl_ok() -> KgslProbeBits {
        KgslProbeBits {
            open_ok: true,
            chip_id: Some(0x4305_0a01),
            ioctl_failed: false,
            ..KgslProbeBits::default()
        }
    }

    fn scratch(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "lunet-turnip-{}-{}-{}",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    fn write_selection(root: &Path, id: &str, sha: &str, size: usize) {
        let state = format!(
            r#"{{"schema":1,"installed":{{"{id}":{{"sha256":"{sha}","size":{size},"slot":"vulkanDriver","version":"1"}}}},"selected":{{"vulkanDriver":"{id}"}}}}"#
        );
        std::fs::write(root.join("state.json"), state).unwrap();
    }

    fn write_store(root: &Path, id: &str, sha: &str, icd: &[u8], mesa: Option<&str>) -> PathBuf {
        let tree = root.join("trees").join(id).join(sha);
        std::fs::create_dir_all(tree.join("lib")).unwrap();
        std::fs::write(tree.join("lib").join(FREEDRENO_ICD), icd).unwrap();
        if let Some(commit) = mesa {
            std::fs::write(tree.join(MESA_COMMIT_FILE), commit).unwrap();
        }
        write_selection(root, id, sha, icd.len());
        tree
    }

    fn decide(
        probe: Option<&lunet_pc_runtime::backend::TurnipProbe>,
        model: u16,
    ) -> BackendDecision {
        select_backend_with_turnip(&GpuFamily::Adreno { model }, None, probe)
    }

    #[test]
    fn driver_installed_before_runtime_can_start_setup_without_granting_playback() {
        let root = scratch("archive");
        let sha = "f".repeat(64);
        let payload = root.join(Store::payload_rel("turnip", &sha));
        write_selection(&root, "turnip", &sha, 4);
        let read = || SelectedDriver::load(Some(&root));
        assert_eq!(read(), SelectedDriver::Missing);
        std::fs::create_dir_all(payload.parent().unwrap()).unwrap();
        std::fs::write(&payload, b"bad").unwrap();
        assert_eq!(read(), SelectedDriver::Missing);
        std::fs::write(&payload, b"pack").unwrap();
        let driver = read();
        assert_eq!(driver, SelectedDriver::Archive);
        assert!(driver.tree().is_none());
        for reason in [NoBackendReason::TurnipMissing, NoBackendReason::PanVkMissing] {
            assert!(driver.needs_setup(Some(&reason), false, false));
            assert!(!SelectedDriver::Missing.needs_setup(Some(&reason), false, false));
        }
        let tree = write_store(&root, "turnip", &sha, b"data", None);
        let unpacked = read();
        assert_eq!(unpacked.tree(), Some(tree.as_path()));
        assert!(!unpacked.needs_setup(Some(&NoBackendReason::TurnipMissing), false, false));
        assert!(unpacked.needs_setup(Some(&NoBackendReason::SmokeNotRun), false, true));
        assert!(!unpacked.needs_setup(Some(&NoBackendReason::SmokeNotRun), true, false));
        for reason in [NoBackendReason::SmokeFailed, NoBackendReason::IcdSha256Mismatch] {
            assert!(!unpacked.needs_setup(Some(&reason), true, true));
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_store_is_absent_and_classified() {
        let root = scratch("missing");
        assert_eq!(SelectedDriver::load(Some(&root)), SelectedDriver::Missing);
        assert_eq!(
            classify_turnip_assemble(false, None, false),
            "turnip_tree_missing"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn native_lib_dir_is_not_treated_as_guest_turnip() {
        let root = scratch("native");
        std::fs::write(root.join(FREEDRENO_ICD), bionic_elf()).unwrap();
        // No state.json / trees — this is an APK nativeLibraryDir layout.
        assert_eq!(SelectedDriver::load(Some(&root)), SelectedDriver::Missing);
        assert!(package_facts_from_tree(&root).is_some()); // walking the dir would see the .so
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn selected_glibc_tree_assembles_and_stays_untested() {
        assert!(VERIFIED_ADRENO_CHIP_ID.is_none());
        assert!(VERIFIED_ADRENO_ICD_SHA256.is_empty());
        let root = scratch("glibc");
        let sha = "a".repeat(64);
        let tree = write_store(
            &root,
            "glibc-turnip",
            &sha,
            &glibc_elf(),
            Some(TURNIP_MESA_PIN),
        );
        let selected = SelectedDriver::load(Some(&root));
        let found = selected.tree().expect("tree");
        assert_eq!(found, tree);
        let package = package_facts_from_tree(found).expect("package");
        assert_eq!(package.abi, TurnipAbi::GlibcIcd);
        assert!(package.elf_ok);
        assert_eq!(package.mesa_commit, TURNIP_MESA_PIN);
        let driver = found.join("lib").join(FREEDRENO_ICD);
        let sha = lunet_components::extract::hash_file(&driver).unwrap();
        assert_eq!(package.icd_sha256.as_deref(), Some(sha.as_str()));
        let probe = assemble_turnip_probe(&TurnipAssembleInput {
            package: Some(package.clone()),
            kgsl: Some(kgsl_ok()),
            caps: Some(caps()),
            smoke: Some(SmokeTest::Passed),
        })
        .unwrap();
        assert_eq!(
            classify_turnip_assemble(true, Some(&package), true),
            "assembled"
        );
        assert_eq!(
            decide(Some(&probe), 740),
            BackendDecision::Local {
                backend: GpuBackend::TurnipA7xx,
                support: LocalSupport::Untested,
            }
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn selected_bionic_tree_is_forbidden_abi() {
        let root = scratch("bionic");
        let sha = "b".repeat(64);
        write_store(
            &root,
            "bionic-turnip",
            &sha,
            &bionic_elf(),
            Some(TURNIP_MESA_PIN),
        );
        let selected = SelectedDriver::load(Some(&root));
        let package = package_facts_from_tree(selected.tree().unwrap()).unwrap();
        assert_eq!(package.abi, TurnipAbi::Forbidden);
        let probe = assemble_turnip_probe(&TurnipAssembleInput {
            package: Some(package),
            kgsl: Some(kgsl_ok()),
            caps: Some(caps()),
            smoke: Some(SmokeTest::Passed),
        })
        .unwrap();
        assert_eq!(
            decide(Some(&probe), 740),
            BackendDecision::NoLocal(NoBackendReason::ForbiddenAbi)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn panvk_tree_without_freedreno_is_not_a_turnip_package() {
        let root = scratch("panvk");
        let sha = "c".repeat(64);
        let tree = root.join("trees").join("panvk").join(&sha);
        std::fs::create_dir_all(tree.join("lib")).unwrap();
        std::fs::write(tree.join("lib").join("libvulkan_panfrost.so"), glibc_elf()).unwrap();
        let state = format!(
            r#"{{"schema":1,"installed":{{"panvk":{{"sha256":"{sha}","size":1,"slot":"vulkanDriver","version":"1"}}}},"selected":{{"vulkanDriver":"panvk"}}}}"#
        );
        std::fs::write(root.join("state.json"), state).unwrap();
        let selected = SelectedDriver::load(Some(&root));
        let found = selected.tree().expect("selected tree exists");
        assert!(package_facts_from_tree(found).is_none());
        assert_eq!(
            classify_turnip_assemble(true, None, false),
            "freedreno_icd_missing"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn write_report(dir: &std::path::Path, body: &str) -> std::path::PathBuf {
        let run = dir.join("run");
        std::fs::create_dir_all(&run).unwrap();
        let path = run.join("turnip-collect.txt");
        std::fs::write(&path, body).unwrap();
        path
    }

    fn live_body(sha: &str, smoke: &str) -> String {
        use lunet_pc_runtime::backend::{DXVK_REQUIRED_EXTENSIONS, DXVK_REQUIRED_FEATURES};
        let mut text =
            format!("source live_guest\nicd_sha256 {sha}\nsmoke {smoke}\napi 1.4\npush 256\n");
        for ext in DXVK_REQUIRED_EXTENSIONS {
            text.push_str(&format!("ext {ext}\n"));
        }
        for feat in DXVK_REQUIRED_FEATURES {
            text.push_str(&format!("feature {feat}\n"));
        }
        text
    }

    #[test]
    fn missing_collect_report_stays_not_run() {
        let root = scratch("collect-missing");
        let decision = load_turnip_collection_for_package(Some(&root), None);
        assert_eq!(decision.trace, "collect=not_run reason=no_live_report");
        assert!(decision.caps.is_none());
        assert!(decision.smoke.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_store_report_does_not_hide_current_guest_evidence() {
        let root = scratch("reports");
        let store = root.join("components");
        let tree = write_store(
            &store,
            "turnip",
            &"a".repeat(64),
            &glibc_elf(),
            Some(TURNIP_MESA_PIN),
        );
        let package = package_facts_from_tree(&tree).unwrap();
        let sha = package.icd_sha256.as_deref().unwrap();
        let load = || load_turnip_collection_for_package(Some(&store), Some(&package));

        write_report(&store, &live_body(&"b".repeat(64), "passed"));
        assert_eq!(load().smoke, None);
        write_report(&root.join("guest"), &live_body(sha, "passed"));
        assert_eq!(load().smoke, Some(SmokeTest::Passed));
        write_report(&store, &live_body(sha, "not_run"));
        assert_eq!(load().smoke, Some(SmokeTest::Passed));
        // Never skip a matching failure in search of a successful report.
        write_report(&store, &live_body(sha, "failed"));
        assert_eq!(load().smoke, Some(SmokeTest::Failed));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn selected_driver_uses_only_its_matching_live_guest_report() {
        use crate::components_api::LocalRouteDecision;
        use lunet_pc_runtime::gpu::{VulkanIdentity, classify};

        let input = GpuProbeInput {
            kgsl_present: true,
            vulkan: Some(VulkanIdentity {
                vendor_id: 0x5143,
                device_name: "Adreno (TM) 740".into(),
                driver_id: Some(8),
                device_id: None,
            }),
            gl_renderer: None,
            kgsl: Some(KgslProbeBits {
                sysfs_gpu_model: Some("Adreno730".into()),
                sysfs_gpu_chipid: Some("0x43050a01".into()),
                ..kgsl_ok()
            }),
        };
        let root = scratch("collect-live");
        let check = || {
            let selected = SelectedDriver::load(Some(&root));
            let (probe, trace) = try_assemble_turnip_probe(&input, Some(&root), selected.tree());
            let backend = select_backend_with_turnip(&classify(&input), None, probe.as_ref());
            let route = LocalRouteDecision::from_backend(&input, backend);
            assert_eq!(route.support, LocalSupport::Untested);
            (probe, trace, route)
        };

        let (probe, trace, route) = check();
        assert!(probe.is_none());
        assert!(trace.starts_with("turnip_probe=absent assemble=turnip_tree_missing "));
        assert_eq!(route.no_local, Some(NoBackendReason::TurnipMissing));
        assert_eq!(route.backend, None);
        let driver = glibc_elf();
        let tree = write_store(
            &root,
            "glibc-turnip",
            &"a".repeat(64),
            &driver,
            Some(TURNIP_MESA_PIN),
        );
        let (probe, trace, route) = check();
        assert_eq!(probe.unwrap().smoke, SmokeTest::NotRun);
        assert!(trace.starts_with("turnip_probe=present assemble=assembled "));
        assert!(trace.contains("smoke=not_run collect=not_run reason=no_live_report"));
        assert_eq!(route.backend, None);
        assert_eq!(route.no_local, Some(NoBackendReason::SmokeNotRun));
        assert_eq!(
            route.explain_suffix(),
            "backend=none no_local=smoke_not_run"
        );

        let sha =
            lunet_components::extract::hash_file(&tree.join("lib").join(FREEDRENO_ICD)).unwrap();
        let report = live_body(&sha, "passed");
        write_report(&root, &report);
        let (probe, trace, route) = check();
        assert_eq!(probe.unwrap().smoke, SmokeTest::Passed);
        assert!(trace.contains("smoke=passed collect=live smoke=passed"));
        assert_eq!(route.backend, Some(GpuBackend::TurnipA7xx));
        assert_eq!(route.no_local, None);
        assert_eq!(route.explain_suffix(), "backend=turnip_a7xx no_local=none");

        // Keep the digest, capabilities and result identical. Only the source changes.
        write_report(
            &root,
            &report.replace("source live_guest", "source host_vulkan"),
        );
        let (probe, trace, route) = check();
        assert_eq!(probe.unwrap().smoke, SmokeTest::NotRun);
        assert!(trace.contains("smoke=not_run collect=not_run reason=rejected_source"));
        assert_eq!(route.backend, None);
        assert_eq!(route.no_local, Some(NoBackendReason::SmokeNotRun));
        std::fs::remove_dir_all(root).unwrap();
    }
}
