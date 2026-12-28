use super::{Frontend, GuestKind, SessionConfig};
use crate::android_icd_probe::{AndroidIcdHash, classify_panvk_assemble, hash_android_icd};
use crate::android_jni::{native_entry, throw_state};
use crate::android_panvk_probe::collect_panvk_for_package;
use crate::android_turnip_probe::{SelectedDriver, try_assemble_turnip_probe};
use jni::EnvUnowned;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jintArray, jstring};
use lunet_pc_runtime::backend::{NoBackendReason, VendorBridgeProbe};
use lunet_pc_runtime::gpu::{GpuProbeInput, KgslProbeBits, LocalSupport, VulkanIdentity};
use lunet_pc_runtime::route::{RouteDecision, RouteInput, UserPreference, decide_with_backend};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Route codes shared with `LocalGuestPlaybackSource` / `GpuCapabilityProbe`.
const ROUTE_LOCAL: jint = 0;
const ROUTE_STREAM: jint = 1;
const ROUTE_NEEDS_COMPONENTS: jint = 2;
pub(super) const ROUTE_NONE: jint = 3;

pub(super) fn route_code(route: RouteDecision) -> jint {
    use lunet_pc_runtime::route::UnavailableReason;
    match route {
        RouteDecision::Local => ROUTE_LOCAL,
        RouteDecision::Stream => ROUTE_STREAM,
        RouteDecision::Unavailable(UnavailableReason::NeedsComponents) => ROUTE_NEEDS_COMPONENTS,
        RouteDecision::Unavailable(UnavailableReason::NoRoute) => ROUTE_NONE,
    }
}

#[derive(Clone)]
struct HostVulkan {
    identity: VulkanIdentity,
    api: (u32, u32),
    has_ahb: bool,
}

/// The system GPU stays fixed for this process. Guest drivers and their probe
/// results can change on install and must be read again on every launch.
fn host_vulkan() -> Option<HostVulkan> {
    static HOST: std::sync::OnceLock<HostVulkan> = std::sync::OnceLock::new();
    if let Some(host) = HOST.get() {
        return Some(host.clone());
    }
    let host = query_host_vulkan()?;
    Some(HOST.get_or_init(|| host).clone())
}

#[cfg(target_os = "android")]
fn query_host_vulkan() -> Option<HostVulkan> {
    use ash::vk;
    // SAFETY: loads the platform `libvulkan.so`; the entry is only used inside this function.
    let entry = unsafe { ash::Entry::load() }.ok()?;
    let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
    let info = vk::InstanceCreateInfo::default().application_info(&app);
    // SAFETY: valid create info; the instance is destroyed before returning.
    let instance = unsafe { entry.create_instance(&info, None) }.ok()?;
    // SAFETY: `instance` is live for the whole block below.
    let identity = unsafe {
        let device = instance
            .enumerate_physical_devices()
            .ok()
            .and_then(|devices| devices.into_iter().next());
        device.map(|device| {
            let props = instance.get_physical_device_properties(device);
            let driver_id = (props.api_version >= vk::API_VERSION_1_2).then(|| {
                let mut driver = vk::PhysicalDeviceDriverProperties::default();
                let mut props2 = vk::PhysicalDeviceProperties2::default().push_next(&mut driver);
                instance.get_physical_device_properties2(device, &mut props2);
                driver.driver_id.as_raw() as u32
            });
            let identity = VulkanIdentity {
                vendor_id: props.vendor_id,
                device_name: props
                    .device_name_as_c_str()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                driver_id,
                device_id: Some(props.device_id),
            };
            let has_ahb = instance
                .enumerate_device_extension_properties(device)
                .is_ok_and(|extensions| {
                    extensions.iter().any(|ext| {
                        ext.extension_name_as_c_str().ok()
                            == Some(ash::android::external_memory_android_hardware_buffer::NAME)
                    })
                });
            HostVulkan {
                identity,
                api: (
                    vk::api_version_major(props.api_version),
                    vk::api_version_minor(props.api_version),
                ),
                has_ahb,
            }
        })
    };
    // SAFETY: no child objects were created from the instance.
    unsafe { instance.destroy_instance(None) };
    identity
}

#[cfg(not(target_os = "android"))]
fn query_host_vulkan() -> Option<HostVulkan> {
    None
}

fn kgsl_present() -> bool {
    Path::new("/dev/kgsl-3d0").exists()
}

fn collect_kgsl_bits() -> KgslProbeBits {
    let (sysfs_gpu_model, sysfs_gpu_chipid) =
        lunet_pc_runtime::turnip_assemble::read_kgsl_sysfs(Path::new("/sys/class/kgsl/kgsl-3d0"));
    let mut bits = KgslProbeBits {
        sysfs_gpu_model,
        sysfs_gpu_chipid,
        ..KgslProbeBits::default()
    };
    #[cfg(target_os = "android")]
    probe_kgsl_device(&mut bits);
    bits
}

/// `IOCTL_KGSL_DEVICE_GETPROPERTY` + `KGSL_PROP_DEVICE_INFO` on `/dev/kgsl-3d0`.
/// Open / ioctl outcomes are recorded as-is; a missing device is not treated as Adreno.
#[cfg(target_os = "android")]
fn probe_kgsl_device(bits: &mut KgslProbeBits) {
    use std::os::fd::AsRawFd;
    // _IOWR(0x09, 0x2, struct kgsl_device_getproperty) on LP64: size 24 → 0xC0180902.
    const IOCTL_KGSL_DEVICE_GETPROPERTY: u64 = 0xC018_0902;
    const KGSL_PROP_DEVICE_INFO: u32 = 0x1;
    #[repr(C)]
    struct KgslDevinfo {
        device_id: u32,
        chip_id: u32,
        mmu_enabled: u32,
        gmem_gpubaseaddr: u32,
        gpu_id: u32,
        gmem_sizebytes: u32,
    }
    #[repr(C)]
    struct KgslDeviceGetproperty {
        type_: u32,
        _pad: u32,
        value: *mut KgslDevinfo,
        sizebytes: usize,
    }
    unsafe extern "C" {
        fn ioctl(fd: i32, request: u64, ...) -> i32;
    }
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kgsl-3d0")
    {
        Ok(file) => file,
        Err(_) => return,
    };
    bits.open_ok = true;
    let mut info = KgslDevinfo {
        device_id: 0,
        chip_id: 0,
        mmu_enabled: 0,
        gmem_gpubaseaddr: 0,
        gpu_id: 0,
        gmem_sizebytes: 0,
    };
    let mut req = KgslDeviceGetproperty {
        type_: KGSL_PROP_DEVICE_INFO,
        _pad: 0,
        value: &mut info,
        sizebytes: std::mem::size_of::<KgslDevinfo>(),
    };
    // SAFETY: ioctl writes DEVICE_INFO into `info`; fd is an open kgsl node; request is GETPROPERTY.
    let rc = unsafe { ioctl(file.as_raw_fd(), IOCTL_KGSL_DEVICE_GETPROPERTY, &mut req) };
    if rc != 0 {
        bits.ioctl_failed = true;
        return;
    }
    bits.chip_id = Some(info.chip_id);
}

fn mali0_present() -> bool {
    Path::new("/dev/mali0").exists()
}

/// Set by [`Java_com_langame_lunet_NativeBridge_setNativeLibraryDir`] before route probes.
static NATIVE_LIB_DIR: Mutex<Option<String>> = Mutex::new(None);
/// Set by [`Java_com_langame_lunet_NativeBridge_setComponentStoreDir`] before route probes.
static COMPONENT_STORE_DIR: Mutex<Option<String>> = Mutex::new(None);

pub(super) fn set_native_library_dir(dir: String) {
    if let Ok(mut guard) = NATIVE_LIB_DIR.lock() {
        *guard = Some(dir.clone());
    }
    #[cfg(target_os = "android")]
    lunet_wl_compositor::android::gralloc_helper::set_native_library_dir(PathBuf::from(dir));
}

fn native_lib_dir() -> Option<PathBuf> {
    NATIVE_LIB_DIR
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .map(PathBuf::from)
}

fn component_store_dir() -> Option<PathBuf> {
    COMPONENT_STORE_DIR
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .map(PathBuf::from)
}

/// `KBASE_IOCTL_VERSION_CHECK_CSF` (_IOWR 0x80, 52, {u16,u16}) -> kernel-written (major, minor).
#[cfg(target_os = "android")]
pub(super) fn read_kbase_csf_uapi(requested: (u16, u16)) -> Option<(u16, u16)> {
    use std::os::fd::AsRawFd;
    // The ioctl payload is a pair of u16 values (four bytes).
    const KBASE_IOCTL_VERSION_CHECK_CSF: u64 = 0xC004_8034;
    #[repr(C)]
    struct VersionCheck {
        major: u16,
        minor: u16,
    }
    unsafe extern "C" {
        fn ioctl(fd: i32, request: u64, ...) -> i32;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/mali0")
        .ok()?;
    let mut ver = VersionCheck {
        major: requested.0,
        minor: requested.1,
    };
    // SAFETY: ioctl writes back into `ver`; fd is open /dev/mali0; request is CSF VERSION_CHECK.
    let rc = unsafe { ioctl(file.as_raw_fd(), KBASE_IOCTL_VERSION_CHECK_CSF, &mut ver) };
    if rc != 0 {
        return None;
    }
    Some((ver.major, ver.minor))
}

#[cfg(not(target_os = "android"))]
pub(super) fn read_kbase_csf_uapi(_requested: (u16, u16)) -> Option<(u16, u16)> {
    None
}

/// Last App Probe field dump for logcat (GpuCapabilityProbe / gpuProbeExplain).
static LAST_PROBE_EXPLAIN: Mutex<Option<String>> = Mutex::new(None);

fn set_probe_explain(line: String) {
    if let Ok(mut g) = LAST_PROBE_EXPLAIN.lock() {
        *g = Some(line);
    }
}

fn take_probe_explain() -> String {
    LAST_PROBE_EXPLAIN
        .lock()
        .ok()
        .and_then(|mut g| g.take())
        .unwrap_or_else(|| "explain=none".into())
}

/// Production PanVK probe from mali0 + CSF uAPI + Mali Vulkan `deviceID` + packaged ICD SHA.
/// Incomplete evidence leaves PanVK unavailable. The bridge requires its own probe.
fn try_assemble_panvk_probe(
    input: &GpuProbeInput,
    dir: Option<&Path>,
    store_root: Option<&Path>,
) -> (Option<lunet_pc_runtime::backend::PanVkProbe>, String) {
    use lunet_pc_runtime::gpu::GpuFamily;
    use lunet_pc_runtime::panvk_assemble::{PanVkAssembleInput, assemble_panvk_probe};
    let mali0 = mali0_present();
    let icd = dir.map(hash_android_icd);
    let sha = match &icd {
        Some(AndroidIcdHash::Hashed { sha256, .. }) => Some(sha256.clone()),
        _ => None,
    };
    let gpu_id = match lunet_pc_runtime::gpu::classify(input) {
        GpuFamily::Mali { .. } => input.vulkan.as_ref().and_then(|v| v.device_id),
        _ => None,
    };
    let csf = read_kbase_csf_uapi(lunet_pc_runtime::driver_plan::VERIFIED_MALI_KBASE_CSF_UAPI);
    let collection = collect_panvk_for_package(store_root, sha.as_deref(), dir);
    let assembled = match (dir.as_ref(), sha.as_ref()) {
        (Some(_), Some(sha)) => assemble_panvk_probe(&PanVkAssembleInput {
            mali0_present: mali0,
            gpu_id,
            csf_uapi: csf,
            android_icd_sha256: Some(sha.clone()),
            caps: collection.caps,
            smoke: collection.smoke,
        }),
        _ => None,
    };
    let reason = classify_panvk_assemble(
        dir.is_some(),
        icd.as_ref(),
        assembled.is_some(),
        mali0,
        gpu_id.is_some(),
        csf.is_some(),
    );
    let line = format!(
        "mali0={mali0} gpu_id={gpu_id:?} csf={csf:?} sha={sha:?} assemble={reason} {}",
        collection.trace
    );
    (assembled, line)
}

fn support_label(support: LocalSupport) -> &'static str {
    match support {
        LocalSupport::Tested => "LocalSupport::Tested",
        LocalSupport::Untested => "LocalSupport::Untested",
        LocalSupport::Unsupported => "LocalSupport::Unsupported",
    }
}

/// Probes and guest startup can run on different threads. Serialize unpack of the shared tree.
pub(super) fn stage_sarek(guest: &Path, components: Option<&Path>) -> Option<PathBuf> {
    static STAGE: Mutex<()> = Mutex::new(());
    let _guard = STAGE.lock().unwrap_or_else(|e| e.into_inner());
    let bundled = match crate::guest_evdev_shim::stage_dxvk_sarek_bundle(guest) {
        Ok(tree) => tree,
        Err(error) => {
            eprintln!("lunet-dxvk-sarek: bundle staging failed: {error}");
            None
        }
    };
    bundled
        .into_iter()
        .chain(components.map(|root| root.join("dxvk-sarek")))
        .find(|dir| crate::components_api::complete_sarek_tree(dir))
}

fn probe_bridge_export() -> bool {
    #[cfg(target_os = "android")]
    {
        // SAFETY: uses the same locked allocator, plane export and Gralloc layout check as
        // the real guest. Pool ownership stays with the compositor for reuse on first present.
        unsafe { lunet_wl_compositor::android::host_ahb_pool::allocatable_caps() }
            .is_ok_and(|caps| caps.supports_required())
    }
    #[cfg(not(target_os = "android"))]
    false
}

pub(super) struct LocalGraphics {
    pub(super) decision: crate::components_api::LocalRouteDecision,
    pub(super) pending_report: Option<&'static str>,
    pub(super) panvk_gpu_id: Option<u32>,
    pub(super) sarek: Option<PathBuf>,
    has_vulkan: bool,
}

impl LocalGraphics {
    pub(super) fn check_launch(&self, config: &SessionConfig) -> Result<(), String> {
        if config.frontend != Frontend::PlaySession
            || !matches!(config.kind, GuestKind::Steam { .. } | GuestKind::WineApp(_))
        {
            return Ok(());
        }
        if self.decision.backend.is_none() {
            return Err(format!(
                "本次会话没有可用的 Vulkan 驱动（{}）",
                self.decision.explain_suffix()
            ));
        }
        Ok(())
    }
}

pub(super) fn local_graphics(
    gl: Option<String>,
    native_dir: Option<&Path>,
    components: Option<&Path>,
    guest: Option<&Path>,
    driver_tree: Option<&Path>,
) -> LocalGraphics {
    use crate::components_api::LocalRouteDecision;
    use crate::guest_evdev_shim::{VK_BRIDGE_HOST_SHIPPED_NAME, VK_BRIDGE_ICD_SHIPPED_NAME};
    use lunet_pc_runtime::backend::{BackendDecision, select_backend_with_turnip};
    use lunet_pc_runtime::gpu::{DriverCandidate, GpuFamily, classify};
    let host = host_vulkan();
    let api = host.as_ref().map(|h| h.api).unwrap_or_default();
    let has_ahb = host.as_ref().is_some_and(|h| h.has_ahb);
    let input = &gpu_input(gl, host);
    let family = classify(input);
    let mali = matches!(family, GpuFamily::Mali { .. });
    let guest_icd = driver_tree.filter(|_| mali).and_then(crate::android_panvk_probe::guest_icd_library);
    let (panvk, panvk_line) = if mali && guest_icd.is_none() {
        try_assemble_panvk_probe(input, native_dir, components)
    } else {
        (None, "panvk_probe=skipped".to_owned())
    };
    let (turnip, turnip_line) = if matches!(family, GpuFamily::Adreno { .. }) {
        try_assemble_turnip_probe(input, components, driver_tree)
    } else {
        (None, "turnip_probe=skipped".to_owned())
    };
    let primary = if let Some(library) = &guest_icd {
        use lunet_pc_runtime::driver_plan::VERIFIED_MALI_KBASE_CSF_UAPI;
        let measurement = components.and_then(crate::android_panvk_probe::guest_report);
        match lunet_components::extract::hash_file(library) {
            Ok(sha) => lunet_pc_runtime::backend::select_guest_panvk(
                &sha, read_kbase_csf_uapi(VERIFIED_MALI_KBASE_CSF_UAPI), measurement.as_ref(),
            ),
            Err(_) => BackendDecision::NoLocal(NoBackendReason::ElfReject),
        }
    } else {
        select_backend_with_turnip(&family, panvk.as_ref(), turnip.as_ref())
    };
    let pending_report = match (&primary, &guest_icd, &turnip) {
        (BackendDecision::NoLocal(NoBackendReason::SmokeNotRun), Some(_), _) =>
            Some(crate::android_panvk_probe::GUEST_REPORT),
        (BackendDecision::NoLocal(NoBackendReason::SmokeNotRun), _, Some(_)) =>
            Some(crate::android_turnip_probe::COLLECT_REPORT_NAME),
        _ => None,
    };
    let bridge_shipped = native_dir.is_some_and(|dir| {
        [VK_BRIDGE_HOST_SHIPPED_NAME, VK_BRIDGE_ICD_SHIPPED_NAME]
            .iter()
            .all(|name| {
                dir.join(name).metadata().is_ok_and(|meta| {
                    use std::os::unix::fs::PermissionsExt;
                    meta.is_file() && meta.len() > 0 && meta.permissions().mode() & 0o111 != 0
                })
            })
    });
    let candidate = matches!(primary, BackendDecision::NoLocal(_))
        && api >= VendorBridgeProbe::MIN_API
        && has_ahb
        && bridge_shipped
        && family.drivers().contains(&DriverCandidate::VendorBridge);
    let sarek = guest
        .filter(|_| candidate)
        .and_then(|dir| stage_sarek(dir, components));
    let ahb_export_ok = sarek.is_some() && probe_bridge_export();
    let bridge = VendorBridgeProbe {
        host_vk_api: api,
        bridge_shipped,
        dxvk_sarek_present: sarek.is_some(),
        ahb_export_ok,
    };
    let decision =
        LocalRouteDecision::from_backend(input, primary.with_vendor_bridge(&family, Some(&bridge)));
    let kgsl = input.kgsl.as_ref();
    let ident = input.vulkan.as_ref();
    set_probe_explain(format!(
        "{panvk_line} {turnip_line} bridge_candidate={candidate} ahb_ext={has_ahb} bridge={bridge:?} kgsl_open={} kgsl_ioctl_failed={} chip_id={:?} sysfs_model={:?} sysfs_chipid={:?} vendor_id={:?} device_name={:?} driver_id={:?} {} {}",
        kgsl.map(|k| k.open_ok).unwrap_or(false),
        kgsl.map(|k| k.ioctl_failed).unwrap_or(false),
        kgsl.and_then(|k| k.chip_id),
        kgsl.and_then(|k| k.sysfs_gpu_model.as_deref()),
        kgsl.and_then(|k| k.sysfs_gpu_chipid.as_deref()),
        ident.map(|v| v.vendor_id),
        ident.map(|v| v.device_name.as_str()),
        ident.and_then(|v| v.driver_id),
        support_label(decision.support),
        decision.explain_suffix()
    ));
    LocalGraphics {
        decision,
        pending_report,
        panvk_gpu_id: panvk.map(|probe| probe.gpu_id)
            .or_else(|| guest_icd.and_then(|_| ident.and_then(|v| v.device_id))),
        sarek,
        has_vulkan: input.vulkan.is_some(),
    }
}

/// Catalog selection needs only the GPU identity. KGSL ioctls belong to the launch probe.
pub(crate) fn component_gpu() -> lunet_pc_runtime::gpu::GpuFamily {
    lunet_pc_runtime::gpu::classify(&GpuProbeInput {
        vulkan: host_vulkan().map(|host| host.identity),
        ..GpuProbeInput::default()
    })
}

fn gpu_input(gl_renderer: Option<String>, host: Option<HostVulkan>) -> GpuProbeInput {
    let kgsl_present = kgsl_present();
    GpuProbeInput {
        kgsl_present,
        vulkan: host.map(|h| h.identity),
        gl_renderer,
        kgsl: kgsl_present.then(collect_kgsl_bits),
    }
}

fn support_code(support: LocalSupport) -> jint {
    match support {
        LocalSupport::Tested => 1,
        LocalSupport::Untested => 2,
        LocalSupport::Unsupported => 0,
    }
}

fn probe_route(
    gl_renderer: Option<String>,
    stream_available: bool,
    local_ready: bool,
    preference: jint,
    dev_tier: Option<lunet_components::tier::GpuTier>,
) -> [jint; 3] {
    let root = component_store_dir();
    let driver = SelectedDriver::load(root.as_deref());
    let guest = root.as_deref().and_then(Path::parent).map(|files| files.join("guest"));
    let graphics = local_graphics(
        gl_renderer,
        native_lib_dir().as_deref(),
        root.as_deref(),
        guest.as_deref(),
        driver.tree(),
    );
    let decision = graphics.decision;
    let input = RouteInput {
        local_support: crate::components_api::route_local_support(decision.support, dev_tier),
        local_ready,
        stream_available,
        local_known_bad: decision.backend.is_none() && dev_tier.is_none(),
        preference: match preference {
            1 => UserPreference::PreferLocal,
            2 => UserPreference::PreferStream,
            _ => UserPreference::Auto,
        },
    };
    let route = if !stream_available && dev_tier.is_none()
        && driver.needs_setup(decision.no_local.as_ref(), local_ready, graphics.pending_report.is_some())
    {
        RouteDecision::Unavailable(lunet_pc_runtime::route::UnavailableReason::NeedsComponents)
    } else {
        decide_with_backend(&input, decision.backend)
    };
    [
        route_code(route),
        support_code(decision.support),
        graphics.has_vulkan as jint,
    ]
}

/// `NativeBridge.setNativeLibraryDir(path)`: APK `nativeLibraryDir` for Verified Android ICD hashing.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_setNativeLibraryDir(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    path: JString<'_>,
) {
    native_entry(unowned_env, |env| {
        if path.is_null() {
            return;
        }
        if let Ok(s) = path.mutf8_chars(env) {
            set_native_library_dir(String::from(s));
        }
    })
}

/// `NativeBridge.setComponentStoreDir(path)`: `files/components` for the guest glibc Turnip ICD.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_setComponentStoreDir(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    path: JString<'_>,
) {
    native_entry(unowned_env, |env| {
        if path.is_null() {
            return;
        }
        if let Ok(s) = path.mutf8_chars(env) {
            if let Ok(mut guard) = COMPONENT_STORE_DIR.lock() {
                *guard = Some(String::from(s));
            }
        }
    })
}

/// Return the automatic route, real support level and Vulkan availability
/// from the same sample. In particular, avoid re-hashing ICDs between the route and UI text.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_gpuRouteSnapshot(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    gl_renderer: JString<'_>,
    stream_available: jboolean,
    local_ready: jboolean,
    preference: jint,
    dev_tier: JString<'_>,
) -> jintArray {
    native_entry(unowned_env, |env| {
        let result = (|| -> Result<jintArray, String> {
            let gl = if gl_renderer.is_null() {
                None
            } else {
                Some(String::from(
                    gl_renderer.mutf8_chars(env).map_err(|e| e.to_string())?,
                ))
            };
            let dev = if dev_tier.is_null() {
                None
            } else {
                let name = String::from(dev_tier.mutf8_chars(env).map_err(|e| e.to_string())?);
                crate::components_api::dev_tier(Some(&name))?
            };
            let values = probe_route(gl, stream_available, local_ready, preference, dev);
            let array = env.new_int_array(values.len()).map_err(|e| e.to_string())?;
            array
                .set_region(env, 0, &values)
                .map_err(|e| e.to_string())?;
            Ok(array.into_raw())
        })();
        result.unwrap_or_else(|message| {
            if !env.exception_check() {
                throw_state(env, message);
            }
            std::ptr::null_mut()
        })
    })
}

/// `NativeBridge.gpuProbeExplain()`: last assemble/support dump for logcat (no silent NotTested).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_gpuProbeExplain(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
) -> jstring {
    native_entry(unowned_env, |env| {
        let line = take_probe_explain();
        match env.new_string(line) {
            Ok(value) => JString::into_raw(value),
            Err(_) => std::ptr::null_mut(),
        }
    })
}

/// Selected guest Vulkan driver path for a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VkDriverMode {
    /// Prefer a working PanVK or Turnip. Bridge only when its own probe passed.
    Auto,
    /// Clean-room Zero-Copy Vendor-Vulkan Bridge (`liblunet-vk-bridge.so` <-> `liblunet-vk-host.so`
    /// -> Android `/system/lib64/libvulkan.so` with GPU Compute BC1-BC7 decode + `lunet-hexp` WSI).
    VendorBridge,
    /// Direct Mesa PanVK (`/dev/mali0` kbase CSF, Vulkan 1.4).
    Panvk,
}

impl VkDriverMode {
    fn parse(raw: Option<&str>) -> Self {
        let Some(v) = raw else { return Self::Auto };
        match v.trim().to_ascii_lowercase().as_str() {
            "vendor" | "bridge" | "vk-bridge" | "vendor_bridge" | "system" => Self::VendorBridge,
            "panvk" | "mesa" => Self::Panvk,
            _ => Self::Auto,
        }
    }

    pub(super) fn resolve(extra_env: &[(String, String)], runtime_dir: &Path) -> Self {
        if let Some((_, val)) = extra_env.iter().rev().find(|(k, _)| k == "LUNET_VK_DRIVER") {
            let parsed = Self::parse(Some(val));
            if parsed != Self::Auto {
                return parsed;
            }
        }
        if let Ok(val) = std::env::var("LUNET_VK_DRIVER") {
            let parsed = Self::parse(Some(&val));
            if parsed != Self::Auto {
                return parsed;
            }
        }
        if let Ok(flag) = std::fs::read_to_string(runtime_dir.join("vk-driver-mode")) {
            let parsed = Self::parse(Some(&flag));
            if parsed != Self::Auto {
                return parsed;
            }
        }
        Self::Auto
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::VendorBridge => "vendor_bridge",
            Self::Panvk => "panvk",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::VkDriverMode;

    #[test]
    fn vk_driver_mode_parses_env_and_runtime_flag() {
        let dir = std::env::temp_dir().join(format!("lunet-vk-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        assert_eq!(VkDriverMode::parse(None), VkDriverMode::Auto);
        assert_eq!(
            VkDriverMode::parse(Some("vendor")),
            VkDriverMode::VendorBridge
        );
        assert_eq!(
            VkDriverMode::parse(Some("bridge")),
            VkDriverMode::VendorBridge
        );
        assert_eq!(VkDriverMode::parse(Some("panvk")), VkDriverMode::Panvk);

        std::fs::write(dir.join("vk-driver-mode"), "vendor\n").unwrap();
        assert_eq!(VkDriverMode::resolve(&[], &dir), VkDriverMode::VendorBridge);

        // Explicit session env overrides the runtime flag file.
        let env = vec![("LUNET_VK_DRIVER".to_owned(), "panvk".to_owned())];
        assert_eq!(VkDriverMode::resolve(&env, &dir), VkDriverMode::Panvk);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
