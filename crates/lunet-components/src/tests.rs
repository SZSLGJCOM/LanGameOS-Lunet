use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use sha2_compat::{Digest, Sha256};

use crate::download::{self, RangeDecision, RangeSource};
use crate::error::ComponentError;
use crate::manifest::{Catalog, ComponentManifest, SCHEMA_VERSION, Slot, SourceConfig};
use crate::session::SetupProfile;
use crate::store::{Fault, GuestReadiness, Recovery, Step, Store, resolve, setup_readiness};
use crate::tier::GpuTier;

pub(crate) const ABI: &str = "arm64-v8a";

pub(crate) fn scratch() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "lunet-components-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

pub(crate) fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn manifest(id: &str, slot: Slot, payload: &[u8], tiers: Vec<GpuTier>, priority: u32) -> ComponentManifest {
    ComponentManifest {
        id: id.into(),
        slot,
        version: "1.0".into(),
        schema: SCHEMA_VERSION,
        abi: ABI.into(),
        sha256: sha(payload),
        size: payload.len() as u64,
        part_size: None,
        file: format!("{id}.tar.zst"),
        source: "primary".into(),
        gpu_tiers: tiers,
        priority,
        unpacked_size: None,
        driver_compat: None,
        entry: match slot {
            Slot::VulkanDriver => Some("icd.json".into()),
            Slot::X86Emulator => Some("bin/FEXInterpreter".into()),
            Slot::Wine => Some("bin/wine".into()),
            _ => None,
        },
    }
}

pub(crate) fn catalog(components: Vec<ComponentManifest>) -> Catalog {
    Catalog { schema: SCHEMA_VERSION, components }
}

/// Serves `data` with Range support; optionally drops the stream after `cut` bytes or
/// ignores Range (200) or answers with a wrong Content-Range.
pub(crate) struct FakeServer {
    data: Vec<u8>,
    cut: Option<usize>,
    ignore_range: bool,
    bad_range: bool,
    requests: Vec<u64>,
}

struct Cut<'a> {
    data: &'a [u8],
    fail: bool,
}

impl Read for Cut<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.data.is_empty() {
            return if self.fail { Err(io::Error::new(io::ErrorKind::ConnectionReset, "reset")) } else { Ok(0) };
        }
        let n = buf.len().min(self.data.len()).min(7);
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

impl FakeServer {
    pub(crate) fn new(data: &[u8]) -> Self {
        Self { data: data.to_vec(), cut: None, ignore_range: false, bad_range: false, requests: Vec::new() }
    }
}

impl RangeSource for FakeServer {
    fn open(&mut self, offset: u64) -> io::Result<(u16, Option<String>, Box<dyn Read + '_>)> {
        self.requests.push(offset);
        let total = self.data.len();
        let start = if self.ignore_range { 0 } else { offset as usize };
        let end = self.cut.take().map_or(total, |c| c.min(total));
        let body = Cut { data: &self.data[start..end.max(start)], fail: end < total };
        if self.ignore_range || offset == 0 {
            return Ok((200, None, Box::new(body)));
        }
        let reported = if self.bad_range { start + 1 } else { start };
        Ok((206, Some(format!("bytes {reported}-{}/{total}", total - 1)), Box::new(body)))
    }
}




#[test]
fn slot_serde_accepts_vkd3d_proton_aliases() {
    let proton: Slot = serde_json::from_str("\"vkd3dProton\"").expect("vkd3dProton");
    assert_eq!(proton, Slot::Vkd3d);
    let hyphen: Slot = serde_json::from_str("\"vkd3d-proton\"").expect("vkd3d-proton");
    assert_eq!(hyphen, Slot::Vkd3d);
    let canon: Slot = serde_json::from_str("\"vkd3d\"").expect("vkd3d");
    assert_eq!(canon, Slot::Vkd3d);
    assert_eq!(Slot::parse("vkd3dProton"), Some(Slot::Vkd3d));
    assert_eq!(Slot::parse("vkd3d-proton"), Some(Slot::Vkd3d));
}

#[test]
fn fex_rootfs_dir_entry_dot_catalog_parse() {
    let json = |c: &Catalog| serde_json::to_string(c).unwrap();
    let mut dir = manifest("lunet-fex-rootfs-ubuntu-24.04-dir", Slot::FexRootfsDir, b"x", vec![], 0);
    dir.abi = "x86_64-rootfs-dir".into();
    dir.entry = Some("Ubuntu_24_04".into());
    assert!(Catalog::parse(&json(&catalog(vec![dir.clone()])), ABI).is_ok());
    dir.entry = Some(".".into());
    assert!(Catalog::parse(&json(&catalog(vec![dir])), ABI).is_ok());
}

#[test]
fn rootfs_steam_entry_dot_does_not_poison_catalog_parse() {
    let json = |c: &Catalog| serde_json::to_string(c).unwrap();
    let mut steam = manifest("lunet-rootfs-steamos-aarch64", Slot::RootfsSteam, b"x", vec![], 0);
    steam.abi = "aarch64-rootfs".into();
    steam.entry = Some(".".into());
    assert!(
        Catalog::parse(&json(&catalog(vec![steam.clone()])), ABI).is_ok(),
        "entry=. must be accepted for RootfsSteam"
    );
    steam.entry = Some("".into());
    assert!(Catalog::parse(&json(&catalog(vec![steam.clone()])), ABI).is_ok());
    steam.entry = None;
    assert!(Catalog::parse(&json(&catalog(vec![steam])), ABI).is_ok());

    // Non-rootfs slots still reject "." (not a safe_name segment).
    let mut wine = manifest("lunet-wine", Slot::Wine, b"x", vec![], 0);
    wine.abi = "x86_64-linux".into();
    wine.entry = Some(".".into());
    assert!(Catalog::parse(&json(&catalog(vec![wine])), ABI).is_err());
}

#[test]
fn catalog_validation_rejects_bad_entries() {
    let good = manifest("rootfs-base", Slot::Rootfs, b"x", vec![], 0);
    let json = |c: &Catalog| serde_json::to_string(c).unwrap();
    assert!(Catalog::parse(&json(&catalog(vec![good.clone()])), ABI).is_ok());

    let mut bad_schema = catalog(vec![good.clone()]);
    bad_schema.schema = 2;
    assert!(matches!(Catalog::parse(&json(&bad_schema), ABI), Err(ComponentError::UnsupportedSchema(2))));

    let mut bad_abi = good.clone();
    bad_abi.abi = "x86_64".into();
    assert!(matches!(Catalog::parse(&json(&catalog(vec![bad_abi])), ABI), Err(ComponentError::AbiMismatch { .. })));

    let mut bad_sha = good.clone();
    bad_sha.sha256 = "ABC".into();
    assert!(Catalog::parse(&json(&catalog(vec![bad_sha])), ABI).is_err());

    let mut traversal = good.clone();
    traversal.id = "../etc".into();
    assert!(Catalog::parse(&json(&catalog(vec![traversal])), ABI).is_err());

    let mut no_icd = manifest("turnip", Slot::VulkanDriver, b"x", vec![], 0);
    no_icd.entry = None;
    assert!(Catalog::parse(&json(&catalog(vec![no_icd.clone()])), ABI).unwrap_err().to_string().contains("entry"));
    no_icd.entry = Some("../../etc/vulkan.json".into());
    assert!(Catalog::parse(&json(&catalog(vec![no_icd])), ABI).is_err());

    assert!(Catalog::parse(&json(&catalog(vec![good.clone(), good])), ABI).is_err());
    assert!(Catalog::parse(r#"{"schema":1,"components":[],"tracker":"x"}"#, ABI).is_err());
}

#[test]
fn devcomp_wine_entry_with_foreign_abi_and_priority_parses() {
    // catalog.json written by scripts/lunet-devcomp/build_catalog.py for the imageread Wine build.
    let json = r#"{
 "schema": 1,
 "components": [
  {
   "id": "lunet-wine-11.0-x86_64",
   "slot": "wine",
   "version": "11.0-x86_64-imageread",
   "schema": 1,
   "abi": "x86_64-linux",
   "sha256": "8772f40a34c1698aa046bf5c6c7752dc767ae0edd03ff09ebc9cf676b94b1b13",
   "size": 140615831,
   "file": "lunet-wine-11.0-x86_64.tar.zst",
   "source": "dev",
   "gpuTiers": [],
   "priority": 200,
   "entry": "bin/wine"
  }
 ]
}"#;
    for device in [ABI, "x86_64"] {
        let cat = Catalog::parse(json, device).expect("generated wine catalog must parse");
        let wine = cat.get("lunet-wine-11.0-x86_64").unwrap();
        assert_eq!((wine.slot, wine.abi.as_str(), wine.priority), (Slot::Wine, "x86_64-linux", 200));
    }
    // build_catalog.py omits priority when the spec has none; the parser reads that as 0.
    let mut value: serde_json::Value = serde_json::from_str(json).unwrap();
    value["components"][0].as_object_mut().unwrap().remove("priority");
    assert_eq!(Catalog::parse(&value.to_string(), ABI).unwrap().components[0].priority, 0);
}

#[test]
fn source_urls_come_only_from_configuration() {
    let c = manifest("turnip", Slot::VulkanDriver, b"x", vec![], 0);
    assert!(matches!(SourceConfig::default().url_for(&c), Err(ComponentError::SourceNotConfigured(_))));
    let http = SourceConfig::parse(r#"{"sources":{"primary":"http://mirror.invalid"}}"#).unwrap();
    assert!(http.url_for(&c).is_err());
    let ok = SourceConfig::parse(r#"{"sources":{"primary":"https://mirror.invalid/lunet/"}}"#).unwrap();
    assert_eq!(ok.url_for(&c).unwrap(), "https://mirror.invalid/lunet/turnip.tar.zst");
}

#[test]
fn mirrors_follow_the_primary_url_with_the_same_rules() {
    let c = manifest("turnip", Slot::VulkanDriver, b"x", vec![], 0);
    let primary_only = SourceConfig::parse(r#"{"sources":{"primary":"https://a.invalid/l"}}"#).unwrap();
    assert_eq!(primary_only.urls_for_with(&c, false).unwrap(), vec![primary_only.url_for(&c).unwrap()]);
    let mirrored = SourceConfig::parse(
        r#"{"sources":{"primary":"https://a.invalid/l"},"mirrors":{"primary":["https://a.invalid/l/","https://b.invalid/l"],"other":["https://c.invalid"]}}"#,
    )
    .unwrap();
    assert_eq!(
        mirrored.urls_for_with(&c, false).unwrap(),
        vec!["https://a.invalid/l/turnip.tar.zst", "https://b.invalid/l/turnip.tar.zst"]
    );
    // A cleartext mirror is refused like a cleartext primary.
    let http = SourceConfig::parse(r#"{"sources":{"primary":"https://a.invalid"},"mirrors":{"primary":["http://b.invalid"]}}"#).unwrap();
    assert!(matches!(http.urls_for_with(&c, false), Err(ComponentError::SourceNotConfigured(_))));
    // Mirrors alone never stand in for a missing primary.
    let orphan = SourceConfig::parse(r#"{"sources":{},"mirrors":{"primary":["https://b.invalid"]}}"#).unwrap();
    assert!(orphan.urls_for_with(&c, false).is_err());
}

#[test]
fn proxy_must_be_a_plain_http_endpoint() {
    let endpoint = |raw: &str| {
        SourceConfig::parse(&serde_json::json!({"sources": {}, "proxy": raw}).to_string())
            .map(|c| c.proxy_endpoint().unwrap().map(|p| (p.host, p.port)))
    };
    assert_eq!(SourceConfig::parse(r#"{"sources":{}}"#).unwrap().proxy_endpoint().unwrap(), None);
    assert_eq!(endpoint("http://proxy.invalid:3128").unwrap(), Some(("proxy.invalid".into(), 3128)));
    assert_eq!(endpoint("http://10.0.0.1/").unwrap(), Some(("10.0.0.1".into(), 80)));
    assert_eq!(endpoint("http://[fd00::1]:8080").unwrap(), Some(("fd00::1".into(), 8080)));
    for bad in [
        "",
        "proxy.invalid:3128",
        "https://proxy.invalid:3128",
        "socks5://proxy.invalid:1080",
        "http://user:pw@proxy.invalid:3128",
        "http://proxy.invalid:0",
        "http://proxy.invalid:70000",
        "http://proxy.invalid:31a8",
        "http://proxy.invalid:3128/path",
        "http://prox y.invalid:3128",
        "http://[fd00::1]x",
    ] {
        assert!(matches!(endpoint(bad), Err(ComponentError::InvalidInput(_))), "{bad}");
    }
}

#[test]
fn range_decisions_validate_content_range() {
    assert_eq!(download::decide(206, Some("bytes 10-99/100"), 10, 100).unwrap(), RangeDecision::Append);
    assert_eq!(download::decide(200, None, 10, 100).unwrap(), RangeDecision::Restart);
    assert_eq!(download::decide(416, None, 100, 100).unwrap(), RangeDecision::Complete);
    assert!(download::decide(206, Some("bytes 11-99/100"), 10, 100).is_err());
    assert!(download::decide(206, Some("bytes 10-99/101"), 10, 100).is_err());
    assert!(download::decide(206, None, 10, 100).is_err());
    assert!(download::decide(416, None, 50, 100).is_err());
    assert!(matches!(download::decide(503, None, 0, 100), Err(ComponentError::HttpStatus(503))));
}

#[test]
fn interrupted_download_resumes_and_installs() {
    let root = scratch();
    let payload: Vec<u8> = (0..200u8).collect();
    let c = manifest("rootfs-base", Slot::Rootfs, &payload, vec![], 0);
    let store = Store::open(&root).unwrap();
    let mut server = FakeServer::new(&payload);
    server.cut = Some(83);
    assert!(download::download(&root, &c, &mut server).is_err());
    assert_eq!(download::resume_offset(&root, &c).unwrap(), 83);
    download::download(&root, &c, &mut server).unwrap();
    assert_eq!(server.requests, vec![0, 83]);
    store.install(&c).unwrap();
    assert_eq!(fs::read(store.payload_path("rootfs-base").unwrap()).unwrap(), payload);
    assert!(!download::part_path(&root, &c).exists());
    assert_eq!(store.state().unwrap().selected.get(&Slot::Rootfs).unwrap(), "rootfs-base");
}

#[test]
fn server_ignoring_range_restarts_from_zero() {
    let root = scratch();
    let payload = vec![5u8; 64];
    let c = manifest("fex", Slot::X86Emulator, &payload, vec![], 0);
    let mut server = FakeServer::new(&payload);
    server.cut = Some(20);
    assert!(download::download(&root, &c, &mut server).is_err());
    server.ignore_range = true;
    download::download(&root, &c, &mut server).unwrap();
    assert_eq!(fs::read(download::part_path(&root, &c)).unwrap(), payload);
}

#[test]
fn inconsistent_content_range_discards_part() {
    let root = scratch();
    let payload = vec![9u8; 50];
    let c = manifest("dxvk", Slot::Dxvk, &payload, vec![], 0);
    let mut server = FakeServer::new(&payload);
    server.cut = Some(10);
    assert!(download::download(&root, &c, &mut server).is_err());
    server.bad_range = true;
    assert!(matches!(download::download(&root, &c, &mut server), Err(ComponentError::RangeMismatch(_))));
    assert!(!download::part_path(&root, &c).exists());
}

#[test]
fn part_from_another_payload_is_not_resumed() {
    let root = scratch();
    let c = manifest("vkd3d", Slot::Vkd3d, b"new payload", vec![], 0);
    let part = download::part_path(&root, &c);
    fs::create_dir_all(part.parent().unwrap()).unwrap();
    fs::write(&part, b"new").unwrap();
    fs::write(format!("{}.json", part.display()), br#"{"sha256":"00","size":11}"#).unwrap();
    assert_eq!(download::resume_offset(&root, &c).unwrap(), 0);
}

#[test]
fn downloaded_bytes_counts_only_a_resumable_part_and_writes_nothing() {
    let root = scratch();
    let payload: Vec<u8> = (0..100u8).collect();
    let c = manifest("rootfs-base", Slot::Rootfs, &payload, vec![], 0);
    let part = download::part_path(&root, &c);
    assert_eq!(download::downloaded_bytes(&root, &c), 0);
    assert!(!part.exists());
    let mut server = FakeServer::new(&payload);
    server.cut = Some(40);
    assert!(download::download(&root, &c, &mut server).is_err());
    assert_eq!(download::downloaded_bytes(&root, &c), 40);
    assert_eq!(download::resume_offset(&root, &c).unwrap(), 40);
    // A part whose sidecar names another payload does not count, and is left for resume_offset.
    fs::write(format!("{}.json", part.display()), br#"{"sha256":"00","size":100}"#).unwrap();
    assert_eq!(download::downloaded_bytes(&root, &c), 0);
    assert!(part.exists());
}

#[test]
fn digest_mismatch_rejects_and_keeps_previous_install() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let v1 = manifest("turnip", Slot::VulkanDriver, b"driver v1", vec![], 0);
    download::download(&root, &v1, &mut FakeServer::new(b"driver v1")).unwrap();
    store.install(&v1).unwrap();
    let before = store.state().unwrap();

    let mut v2 = manifest("turnip", Slot::VulkanDriver, b"driver v2", vec![], 0);
    v2.version = "2.0".into();
    // The mirror serves corrupted bytes of the right length.
    download::download(&root, &v2, &mut FakeServer::new(b"driver XX")).unwrap();
    assert!(matches!(store.install(&v2), Err(ComponentError::DigestMismatch)));
    assert_eq!(store.state().unwrap(), before);
    assert!(!download::part_path(&root, &v2).exists());
    assert_eq!(fs::read(store.payload_path("turnip").unwrap()).unwrap(), b"driver v1");
}

#[test]
fn wrong_size_part_is_refused_before_staging() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let c = manifest("rootfs-base", Slot::Rootfs, b"0123456789", vec![], 0);
    download::resume_offset(&root, &c).unwrap();
    fs::write(download::part_path(&root, &c), b"01234").unwrap();
    assert!(matches!(store.install(&c), Err(ComponentError::SizeMismatch { .. })));
    assert!(fs::read_dir(root.join("staging")).unwrap().next().is_none());
}

fn upgrade_fixture() -> (PathBuf, Store, ComponentManifest) {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let v1 = manifest("turnip", Slot::VulkanDriver, b"driver v1", vec![], 0);
    download::download(&root, &v1, &mut FakeServer::new(b"driver v1")).unwrap();
    store.install(&v1).unwrap();
    let mut v2 = manifest("turnip", Slot::VulkanDriver, b"driver v2", vec![], 0);
    v2.version = "2.0".into();
    download::download(&root, &v2, &mut FakeServer::new(b"driver v2")).unwrap();
    (root, store, v2)
}

#[test]
fn failure_at_every_step_rolls_back() {
    for step in [Step::AfterStage, Step::AfterJournal, Step::AfterPlace, Step::AfterState] {
        let (root, store, v2) = upgrade_fixture();
        let before = store.state().unwrap();
        let result = store.install_with(&v2, &|s: Step| if s == step { Fault::Fail } else { Fault::None });
        assert!(result.is_err(), "{step:?}");
        let after = store.state().unwrap();
        if step == Step::AfterState {
            // The state was already durable: the transaction rolls forward despite the error.
            assert_eq!(after.installed["turnip"].version, "2.0");
        } else {
            assert_eq!(after, before, "{step:?}");
            assert_eq!(fs::read(store.payload_path("turnip").unwrap()).unwrap(), b"driver v1");
            assert!(!root.join(Store::payload_rel("turnip", &v2.sha256)).exists(), "{step:?}");
        }
        assert!(!root.join("journal.json").exists());
        assert!(!root.join("state.json.bak").exists());
        assert!(fs::read_dir(root.join("staging")).unwrap().next().is_none());
    }
}

#[test]
fn disk_full_while_copying_or_writing_state_rolls_back() {
    for step in [Step::CopyPayload, Step::WriteState] {
        let (root, store, v2) = upgrade_fixture();
        let before = store.state().unwrap();
        let err = store.install_with(&v2, &|s: Step| if s == step { Fault::NoSpace } else { Fault::None }).unwrap_err();
        assert!(matches!(&err, ComponentError::Io(e) if e.kind() == std::io::ErrorKind::StorageFull), "{step:?}: {err:?}");
        // The previous version stays installed, selected and byte-identical.
        assert_eq!(store.state().unwrap(), before, "{step:?}");
        assert_eq!(fs::read(store.payload_path("turnip").unwrap()).unwrap(), b"driver v1");
        assert!(!root.join(Store::payload_rel("turnip", &v2.sha256)).exists(), "{step:?}");
        // No torn housekeeping files are left behind.
        for leftover in ["journal.json", "journal.json.tmp", "state.json.bak", "state.json.tmp"] {
            assert!(!root.join(leftover).exists(), "{step:?}: {leftover}");
        }
        assert!(fs::read_dir(root.join("staging")).unwrap().next().is_none(), "{step:?}");
        // The verified download is kept, so once space is freed the upgrade succeeds from a consistent store.
        assert!(download::part_path(&root, &v2).exists(), "{step:?}");
        assert_eq!(store.recover().unwrap(), Recovery::Clean);
        store.install(&v2).unwrap();
        assert_eq!(store.state().unwrap().installed["turnip"].version, "2.0");
        assert_eq!(fs::read(store.payload_path("turnip").unwrap()).unwrap(), b"driver v2");
    }
}

#[test]
fn crash_at_every_step_recovers_consistently() {
    for step in [Step::AfterStage, Step::AfterJournal, Step::AfterPlace, Step::WriteState, Step::AfterState] {
        let (root, store, v2) = upgrade_fixture();
        let before = store.state().unwrap();
        let result = store.install_with(&v2, &|s: Step| if s == step { Fault::Crash } else { Fault::None });
        assert!(matches!(result, Err(ComponentError::Crashed)));
        // Simulated restart.
        let reopened = Store::open(&root).unwrap();
        let recovery = reopened.recover().unwrap();
        let after = reopened.state().unwrap();
        match step {
            Step::AfterStage => {
                assert_eq!(recovery, Recovery::Clean);
                assert_eq!(after, before);
            }
            // WriteState: killed while state.json.tmp was half written; the old state.json is intact.
            Step::AfterJournal | Step::AfterPlace | Step::WriteState => {
                assert_eq!(recovery, Recovery::RolledBack, "{step:?}");
                assert_eq!(after, before, "{step:?}");
                assert!(!root.join(Store::payload_rel("turnip", &v2.sha256)).exists(), "{step:?}");
            }
            Step::AfterState => {
                assert_eq!(recovery, Recovery::RolledForward);
                assert_eq!(after.installed["turnip"].sha256, v2.sha256);
                assert_eq!(fs::read(reopened.payload_path("turnip").unwrap()).unwrap(), b"driver v2");
            }
            Step::CopyPayload => unreachable!(),
        }
        assert!(fs::read_dir(root.join("staging")).unwrap().next().is_none());
        assert_eq!(reopened.recover().unwrap(), Recovery::Clean);
    }
}

#[test]
fn tier_selection_and_switching() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let rootfs = manifest("rootfs-base", Slot::Rootfs, b"rootfs", vec![], 0);
    let turnip_stable = manifest("turnip-stable", Slot::VulkanDriver, b"t1", vec![GpuTier::AdrenoA7xx], 10);
    let turnip_next = manifest("turnip-next", Slot::VulkanDriver, b"t2", vec![GpuTier::AdrenoA7xx], 5);
    let panvk = manifest("panvk", Slot::VulkanDriver, b"p1", vec![GpuTier::Mali], 0);
    let cat = catalog(vec![rootfs.clone(), turnip_stable.clone(), turnip_next.clone(), panvk.clone()]);

    let empty = resolve(&cat, &store.state().unwrap(), GpuTier::AdrenoA7xx);
    assert_eq!(setup_readiness(GpuTier::AdrenoA7xx, &empty, SetupProfile::Vkcube), GuestReadiness::NeedsComponents);
    assert_eq!(setup_readiness(GpuTier::AdrenoA6xx, &empty, SetupProfile::Vkcube), GuestReadiness::NeedsComponents);
    assert_eq!(setup_readiness(GpuTier::AdrenoA8xx, &empty, SetupProfile::Vkcube), GuestReadiness::NeedsComponents);
    assert_eq!(setup_readiness(GpuTier::Other, &empty, SetupProfile::Vkcube), GuestReadiness::Unsupported);
    let drivers = empty.iter().find(|s| s.slot == Slot::VulkanDriver).unwrap();
    assert_eq!(drivers.candidates, vec!["turnip-stable", "turnip-next"]);

    for (c, payload) in [(&rootfs, &b"rootfs"[..]), (&turnip_next, b"t2"), (&turnip_stable, b"t1"), (&panvk, b"p1")] {
        download::download(&root, c, &mut FakeServer::new(payload)).unwrap();
        store.install(c).unwrap();
    }
    // First installed driver became the selection.
    let slots = resolve(&cat, &store.state().unwrap(), GpuTier::AdrenoA7xx);
    assert_eq!(setup_readiness(GpuTier::AdrenoA7xx, &slots, SetupProfile::Vkcube), GuestReadiness::Ready);
    // Steam boots its own rootfs variant, which is not installed.
    assert_eq!(setup_readiness(GpuTier::AdrenoA7xx, &slots, SetupProfile::Steam), GuestReadiness::NeedsComponents);
    let active = |slots: &[crate::store::SlotStatus]| slots.iter().find(|s| s.slot == Slot::VulkanDriver).unwrap().clone();
    assert_eq!(active(&slots).active.as_deref(), Some("turnip-next"));

    store.select(&cat, GpuTier::AdrenoA7xx, Slot::VulkanDriver, "turnip-stable").unwrap();
    assert_eq!(active(&resolve(&cat, &store.state().unwrap(), GpuTier::AdrenoA7xx)).active.as_deref(), Some("turnip-stable"));

    // A driver for another tier cannot be selected, and the state is untouched.
    let before = store.state().unwrap();
    assert!(matches!(
        store.select(&cat, GpuTier::AdrenoA7xx, Slot::VulkanDriver, "panvk"),
        Err(ComponentError::IncompatibleTier(_))
    ));
    assert_eq!(store.state().unwrap(), before);

    // The same state on a Mali device falls back to the Mali driver.
    let mali = active(&resolve(&cat, &store.state().unwrap(), GpuTier::Mali));
    assert_eq!(mali.active.as_deref(), Some("panvk"));
    assert!(mali.fallback);
}

#[test]
fn crashed_switch_rolls_back() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let a = manifest("turnip-a", Slot::VulkanDriver, b"a", vec![], 0);
    let b = manifest("turnip-b", Slot::VulkanDriver, b"b", vec![], 0);
    let cat = catalog(vec![a.clone(), b.clone()]);
    for (c, p) in [(&a, &b"a"[..]), (&b, b"b")] {
        download::download(&root, c, &mut FakeServer::new(p)).unwrap();
        store.install(c).unwrap();
    }
    let crash = |s: Step| if s == Step::AfterJournal { Fault::Crash } else { Fault::None };
    assert!(store.select_with(&cat, GpuTier::Other, Slot::VulkanDriver, "turnip-b", &crash).is_err());
    assert_eq!(store.recover().unwrap(), Recovery::RolledBack);
    assert_eq!(store.state().unwrap().selected[&Slot::VulkanDriver], "turnip-a");
}
