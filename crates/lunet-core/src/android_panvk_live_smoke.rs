//! Live submit-and-readback against the packaged Android/Bionic PanVK ICD.
//!
//! This runner loads `liblunet_panvk_android.so` directly (ICD entry points) and
//! never treats the process-wide / system `libvulkan.so` loader as a Passed
//! result. Setup failures stay unrun (`None` → `SmokeTest::NotRun`). A smoke that
//! actually submits and mismatches is `Failed`, not a forged `Passed`.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;

use ash::{vk, Entry};
use lunet_pc_runtime::backend::{SmokeTest, VulkanCaps};
use lunet_pc_runtime::panvk_collect::{CollectSource, PanVkCollectReport};

use crate::vulkan_caps_collect::{RawVulkanCapsSnapshot, RawVulkanFeatureBits};

const RTLD_NOW: c_int = 2;
const FILL_PATTERN: u32 = 0xA5A5_A5A5;
const FILL_BYTES: vk::DeviceSize = 256;

unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}

struct IcdLib {
    handle: *mut c_void,
}

// The ICD handle is only used from this thread for the duration of the probe.
unsafe impl Send for IcdLib {}

impl IcdLib {
    fn open(path: &Path) -> Option<Self> {
        let path = path.to_str()?;
        let c_path = CString::new(path).ok()?;
        let handle = unsafe { dlopen(c_path.as_ptr(), RTLD_NOW) };
        if handle.is_null() {
            None
        } else {
            Some(Self { handle })
        }
    }

    fn sym(&self, name: &CStr) -> Option<*mut c_void> {
        let ptr = unsafe { dlsym(self.handle, name.as_ptr()) };
        if ptr.is_null() {
            None
        } else {
            Some(ptr)
        }
    }
}

impl Drop for IcdLib {
    fn drop(&mut self) {
        unsafe {
            dlclose(self.handle);
        }
    }
}

fn lookup_get_instance_proc_addr(lib: &IcdLib) -> Option<vk::PFN_vkGetInstanceProcAddr> {
    let names = [
        CStr::from_bytes_with_nul(b"vk_icdGetInstanceProcAddr\0").ok(),
        CStr::from_bytes_with_nul(b"vkGetInstanceProcAddr\0").ok(),
    ];
    for name in names.into_iter().flatten() {
        if let Some(ptr) = lib.sym(name) {
            return Some(unsafe { std::mem::transmute(ptr) });
        }
    }
    None
}

/// Run a live packaged-ICD smoke. Returns `None` when the test could not be run.
///
/// The attached library is rehashed before `dlopen`. The report records that
/// attached digest only after it matches the caller's expected SHA; a mismatch
/// or unreadable file stays unrun (`None`) and does not invent `Passed`.
pub fn try_run(icd_path: &Path, expected_android_icd_sha256: &str) -> Option<PanVkCollectReport> {
    let sha = crate::android_panvk_probe::confirm_attached_icd_sha256(
        icd_path,
        expected_android_icd_sha256,
    )?;
    let icd_path = icd_path.to_path_buf();
    let (caps, smoke) = match std::panic::catch_unwind(move || run_inner(&icd_path)) {
        Ok(Some(res)) => res,
        _ => return None,
    };
    Some(PanVkCollectReport {
        source: Some(CollectSource::LiveAndroidIcd),
        icd_sha256: Some(sha),
        caps,
        smoke,
    })
}

fn run_inner(icd_path: &Path) -> Option<(VulkanCaps, SmokeTest)> {
    let lib = IcdLib::open(icd_path)?;
    let get_proc = lookup_get_instance_proc_addr(&lib)?;
    let entry = unsafe {
        Entry::from_static_fn(ash::StaticFn {
            get_instance_proc_addr: get_proc,
        })
    };
    let inst_ver = unsafe { entry.try_enumerate_instance_version().ok().flatten() }
        .unwrap_or_else(|| vk::make_api_version(0, 1, 1, 0));
    let requested_api = if inst_ver >= vk::make_api_version(0, 1, 4, 0) {
        vk::make_api_version(0, 1, 4, 0)
    } else if inst_ver >= vk::make_api_version(0, 1, 3, 0) {
        vk::make_api_version(0, 1, 3, 0)
    } else {
        vk::make_api_version(0, 1, 1, 0)
    };
    let app = vk::ApplicationInfo {
        api_version: requested_api,
        ..Default::default()
    };
    let create_info = vk::InstanceCreateInfo::default().application_info(&app);
    let instance = unsafe { entry.create_instance(&create_info, None).ok()? };
    let result = run_with_instance(&entry, &instance);
    unsafe {
        instance.destroy_instance(None);
    }
    drop(entry);
    drop(lib);
    result
}

fn collect_device_caps(instance: &ash::Instance, pdevice: vk::PhysicalDevice) -> VulkanCaps {
    let props = unsafe { instance.get_physical_device_properties(pdevice) };
    let api_major = vk::api_version_major(props.api_version);
    let api_minor = vk::api_version_minor(props.api_version);
    let extensions: Vec<String> = unsafe {
        instance
            .enumerate_device_extension_properties(pdevice)
            .unwrap_or_default()
    }
    .into_iter()
    .filter_map(|ext| {
        unsafe { CStr::from_ptr(ext.extension_name.as_ptr()) }
            .to_str()
            .ok()
            .map(str::to_owned)
    })
    .collect();
    let has_ext = |name: &str| extensions.iter().any(|e| e == name);
    let has_vk12 = (api_major, api_minor) >= (1, 2);
    let has_vk13 = (api_major, api_minor) >= (1, 3);
    let has_depth_clip = has_ext("VK_EXT_depth_clip_enable");
    let has_robustness2 = has_ext("VK_EXT_robustness2") || has_ext("VK_KHR_robustness2");
    let has_xfb = has_ext("VK_EXT_transform_feedback");
    let has_m5 = has_ext("VK_KHR_maintenance5");
    let has_m6 = has_ext("VK_KHR_maintenance6");

    let mut f11 = vk::PhysicalDeviceVulkan11Features::default();
    let mut f12 = vk::PhysicalDeviceVulkan12Features::default();
    let mut f13 = vk::PhysicalDeviceVulkan13Features::default();
    let mut f_dc = vk::PhysicalDeviceDepthClipEnableFeaturesEXT::default();
    let mut f_rb2 = vk::PhysicalDeviceRobustness2FeaturesEXT::default();
    let mut f_xfb = vk::PhysicalDeviceTransformFeedbackFeaturesEXT::default();
    let mut f_m5 = vk::PhysicalDeviceMaintenance5FeaturesKHR::default();
    let mut f_m6 = vk::PhysicalDeviceMaintenance6FeaturesKHR::default();

    let core = if (api_major, api_minor) >= (1, 1) {
        let mut f2 = vk::PhysicalDeviceFeatures2::default();
        if has_vk12 {
            f2 = f2.push_next(&mut f11).push_next(&mut f12);
        }
        if has_vk13 {
            f2 = f2.push_next(&mut f13);
        }
        if has_depth_clip {
            f2 = f2.push_next(&mut f_dc);
        }
        if has_robustness2 {
            f2 = f2.push_next(&mut f_rb2);
        }
        if has_xfb {
            f2 = f2.push_next(&mut f_xfb);
        }
        if has_m5 {
            f2 = f2.push_next(&mut f_m5);
        }
        if has_m6 {
            f2 = f2.push_next(&mut f_m6);
        }
        unsafe {
            instance.get_physical_device_features2(pdevice, &mut f2);
        }
        f2.features
    } else {
        unsafe { instance.get_physical_device_features(pdevice) }
    };

    let b = |v: vk::Bool32| v != 0;
    let features = RawVulkanFeatureBits {
        depth_bias_clamp: b(core.depth_bias_clamp),
        depth_bounds: b(core.depth_bounds),
        depth_clamp: b(core.depth_clamp),
        dual_src_blend: b(core.dual_src_blend),
        fill_mode_non_solid: b(core.fill_mode_non_solid),
        fragment_stores_and_atomics: b(core.fragment_stores_and_atomics),
        full_draw_index_uint32: b(core.full_draw_index_uint32),
        geometry_shader: b(core.geometry_shader),
        image_cube_array: b(core.image_cube_array),
        independent_blend: b(core.independent_blend),
        logic_op: b(core.logic_op),
        multi_draw_indirect: b(core.multi_draw_indirect),
        multi_viewport: b(core.multi_viewport),
        occlusion_query_precise: b(core.occlusion_query_precise),
        pipeline_statistics_query: b(core.pipeline_statistics_query),
        robust_buffer_access: b(core.robust_buffer_access),
        sample_rate_shading: b(core.sample_rate_shading),
        sampler_anisotropy: b(core.sampler_anisotropy),
        shader_clip_distance: b(core.shader_clip_distance),
        shader_cull_distance: b(core.shader_cull_distance),
        shader_image_gather_extended: b(core.shader_image_gather_extended),
        shader_int16: b(core.shader_int16),
        shader_int64: b(core.shader_int64),
        shader_sampled_image_array_dynamic_indexing: b(
            core.shader_sampled_image_array_dynamic_indexing,
        ),
        sparse_binding: b(core.sparse_binding),
        sparse_residency_buffer: b(core.sparse_residency_buffer),
        sparse_residency_image_2d: b(core.sparse_residency_image2_d),
        tessellation_shader: b(core.tessellation_shader),
        texture_compression_bc: b(core.texture_compression_bc),
        wide_lines: b(core.wide_lines),
        vk11_shader_draw_parameters: has_vk12 && b(f11.shader_draw_parameters),
        vk11_storage_buffer_16bit_access: has_vk12 && b(f11.storage_buffer16_bit_access),
        vk12_buffer_device_address: has_vk12 && b(f12.buffer_device_address),
        vk12_descriptor_indexing: has_vk12 && b(f12.descriptor_indexing),
        vk12_storage_buffer_8bit_access: has_vk12 && b(f12.storage_buffer8_bit_access),
        vk12_descriptor_binding_sampled_image_update_after_bind: has_vk12
            && b(f12.descriptor_binding_sampled_image_update_after_bind),
        vk12_descriptor_binding_update_unused_while_pending: has_vk12
            && b(f12.descriptor_binding_update_unused_while_pending),
        vk12_descriptor_binding_partially_bound: has_vk12
            && b(f12.descriptor_binding_partially_bound),
        vk12_draw_indirect_count: has_vk12 && b(f12.draw_indirect_count),
        vk12_host_query_reset: has_vk12 && b(f12.host_query_reset),
        vk12_runtime_descriptor_array: has_vk12 && b(f12.runtime_descriptor_array),
        vk12_sampler_mirror_clamp_to_edge: has_vk12 && b(f12.sampler_mirror_clamp_to_edge),
        vk12_scalar_block_layout: has_vk12 && b(f12.scalar_block_layout),
        vk12_shader_float16: has_vk12 && b(f12.shader_float16),
        vk12_shader_int8: has_vk12 && b(f12.shader_int8),
        vk12_timeline_semaphore: has_vk12 && b(f12.timeline_semaphore),
        vk12_uniform_buffer_standard_layout: has_vk12 && b(f12.uniform_buffer_standard_layout),
        vk12_vulkan_memory_model: has_vk12 && b(f12.vulkan_memory_model),
        vk13_inline_uniform_block: has_vk13 && b(f13.inline_uniform_block),
        vk13_compute_full_subgroups: has_vk13 && b(f13.compute_full_subgroups),
        vk13_dynamic_rendering: has_vk13 && b(f13.dynamic_rendering),
        vk13_maintenance4: has_vk13 && b(f13.maintenance4),
        vk13_shader_demote_to_helper_invocation: has_vk13
            && b(f13.shader_demote_to_helper_invocation),
        vk13_shader_zero_initialize_workgroup_memory: has_vk13
            && b(f13.shader_zero_initialize_workgroup_memory),
        vk13_subgroup_size_control: has_vk13 && b(f13.subgroup_size_control),
        vk13_synchronization2: has_vk13 && b(f13.synchronization2),
        ext_depth_clip_enable: has_depth_clip && b(f_dc.depth_clip_enable),
        ext_robust_buffer_access2: has_robustness2 && b(f_rb2.robust_buffer_access2),
        ext_robust_image_access2: has_robustness2 && b(f_rb2.robust_image_access2),
        ext_null_descriptor: has_robustness2 && b(f_rb2.null_descriptor),
        ext_transform_feedback: has_xfb && b(f_xfb.transform_feedback),
        ext_geometry_streams: has_xfb && b(f_xfb.geometry_streams),
        khr_maintenance5: has_m5 && b(f_m5.maintenance5),
        khr_maintenance6: has_m6 && b(f_m6.maintenance6),
    };

    RawVulkanCapsSnapshot {
        api_major,
        api_minor,
        max_push_constants_size: props.limits.max_push_constants_size,
        extensions,
        features,
    }
    .into_vulkan_caps()
}

fn run_with_instance(entry: &Entry, instance: &ash::Instance) -> Option<(VulkanCaps, SmokeTest)> {
    let _ = entry;
    let pdevices = unsafe { instance.enumerate_physical_devices().ok()? };
    let pdevice = *pdevices.first()?;
    let caps = collect_device_caps(instance, pdevice);
    let families = unsafe { instance.get_physical_device_queue_family_properties(pdevice) };
    let (queue_family, _) = families.iter().enumerate().find(|(_, fam)| {
        fam.queue_flags.contains(vk::QueueFlags::TRANSFER)
            || fam.queue_flags.contains(vk::QueueFlags::GRAPHICS)
    })?;
    let queue_family = queue_family as u32;
    let priority = 1.0f32;
    let queue_info =
        vk::DeviceQueueCreateInfo::default().queue_family_index(queue_family).queue_priorities(
            std::slice::from_ref(&priority),
        );
    let device_info = vk::DeviceCreateInfo::default().queue_create_infos(std::slice::from_ref(&queue_info));
    let device = unsafe { instance.create_device(pdevice, &device_info, None).ok()? };
    let result = run_with_device(instance, &device, pdevice, queue_family);
    unsafe {
        device.destroy_device(None);
    }
    result.map(|smoke| (caps, smoke))
}

fn run_with_device(
    instance: &ash::Instance,
    device: &ash::Device,
    pdevice: vk::PhysicalDevice,
    queue_family: u32,
) -> Option<SmokeTest> {
    let mem_props = unsafe { instance.get_physical_device_memory_properties(pdevice) };
    let queue = unsafe { device.get_device_queue(queue_family, 0) };
    let buffer_info = vk::BufferCreateInfo::default()
        .size(FILL_BYTES)
        .usage(vk::BufferUsageFlags::TRANSFER_DST)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let buffer = unsafe { device.create_buffer(&buffer_info, None).ok()? };
    let req = unsafe { device.get_buffer_memory_requirements(buffer) };
    let host_flags = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
    let mut mem_type = None;
    for i in 0..mem_props.memory_type_count {
        let ty = mem_props.memory_types[i as usize];
        let type_ok = (req.memory_type_bits & (1 << i)) != 0;
        if type_ok && ty.property_flags.contains(host_flags) {
            mem_type = Some(i);
            break;
        }
    }
    let Some(mem_type) = mem_type else {
        unsafe { device.destroy_buffer(buffer, None) };
        return None;
    };
    let alloc = vk::MemoryAllocateInfo::default()
        .allocation_size(req.size)
        .memory_type_index(mem_type);
    let memory = match unsafe { device.allocate_memory(&alloc, None) } {
        Ok(memory) => memory,
        Err(_) => {
            unsafe { device.destroy_buffer(buffer, None) };
            return None;
        }
    };
    if unsafe { device.bind_buffer_memory(buffer, memory, 0) }.is_err() {
        unsafe {
            device.free_memory(memory, None);
            device.destroy_buffer(buffer, None);
        }
        return None;
    }
    let pool_info = vk::CommandPoolCreateInfo::default()
        .queue_family_index(queue_family)
        .flags(vk::CommandPoolCreateFlags::TRANSIENT);
    let pool = match unsafe { device.create_command_pool(&pool_info, None) } {
        Ok(pool) => pool,
        Err(_) => {
            unsafe {
                device.free_memory(memory, None);
                device.destroy_buffer(buffer, None);
            }
            return None;
        }
    };
    let alloc_info = vk::CommandBufferAllocateInfo::default()
        .command_pool(pool)
        .level(vk::CommandBufferLevel::PRIMARY)
        .command_buffer_count(1);
    let cmd = match unsafe { device.allocate_command_buffers(&alloc_info) } {
        Ok(list) => list.into_iter().next(),
        Err(_) => None,
    };
    let Some(cmd) = cmd else {
        unsafe {
            device.destroy_command_pool(pool, None);
            device.free_memory(memory, None);
            device.destroy_buffer(buffer, None);
        }
        return None;
    };
    let begin = vk::CommandBufferBeginInfo::default()
        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
    let submitted = unsafe {
        device
            .begin_command_buffer(cmd, &begin)
            .and_then(|_| {
                device.cmd_fill_buffer(cmd, buffer, 0, FILL_BYTES, FILL_PATTERN);
                device.end_command_buffer(cmd)
            })
            .is_ok()
    };
    let smoke = if !submitted {
        None
    } else {
        let submit = vk::SubmitInfo::default().command_buffers(std::slice::from_ref(&cmd));
        match unsafe { device.queue_submit(queue, std::slice::from_ref(&submit), vk::Fence::null()) }
        {
            Ok(()) => match unsafe { device.queue_wait_idle(queue) } {
                Ok(()) => Some(read_back(device, memory)),
                Err(_) => Some(SmokeTest::Failed),
            },
            Err(_) => Some(SmokeTest::Failed),
        }
    };
    unsafe {
        device.free_command_buffers(pool, &[cmd]);
        device.destroy_command_pool(pool, None);
        device.free_memory(memory, None);
        device.destroy_buffer(buffer, None);
    }
    smoke
}

fn read_back(device: &ash::Device, memory: vk::DeviceMemory) -> SmokeTest {
    let ptr = unsafe {
        device.map_memory(memory, 0, FILL_BYTES, vk::MemoryMapFlags::empty())
    };
    let Ok(ptr) = ptr else {
        return SmokeTest::Failed;
    };
    let words = unsafe { std::slice::from_raw_parts(ptr as *const u32, (FILL_BYTES / 4) as usize) };
    let passed = words.iter().all(|w| *w == FILL_PATTERN);
    unsafe { device.unmap_memory(memory) };
    if passed {
        SmokeTest::Passed
    } else {
        SmokeTest::Failed
    }
}
