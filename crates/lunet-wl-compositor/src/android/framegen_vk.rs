//! Vulkan 1.1 frame interpolation. Import guest hardware buffers, cache the
//! feature pyramid for each frame and export a sync fence for each output.

use std::ffi::{CStr, CString};
use std::ptr;

use std::sync::Arc;
use ash::khr::external_semaphore_fd;
use ash::vk;
use ash::{Device, Entry, Instance};

use crate::framegen_policy::SceneCutBlock;

use super::ahb::{
    AHardwareBuffer, AhbFns, AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM,
    AHARDWAREBUFFER_USAGE_COMPOSER_OVERLAY, AHARDWAREBUFFER_USAGE_GPU_DATA_BUFFER,
};
use super::framegen::{HISTORY_SLOTS, SYNTH_SLOTS, slot_releases};
use super::framegen_spv;
use super::log as present_log;
use super::vk_ahb::{AhbImporter, AhbUsage, AhbVkImage, COLOR_SUBRESOURCE};

const CMD_SLOTS: usize = 8;
const PYR_LEVELS: usize = 5;
const GUEST_IMPORT_CACHE_MAX: usize = 16;
const PROFILE_TS_COUNT: u32 = 10;

const DEV_EXTS: &[&CStr] = &[
    vk::KHR_EXTERNAL_MEMORY_NAME,
    vk::KHR_DEDICATED_ALLOCATION_NAME,
    vk::KHR_SAMPLER_YCBCR_CONVERSION_NAME,
    vk::KHR_GET_MEMORY_REQUIREMENTS2_NAME,
    vk::EXT_QUEUE_FAMILY_FOREIGN_NAME,
    vk::ANDROID_EXTERNAL_MEMORY_ANDROID_HARDWARE_BUFFER_NAME,
    vk::KHR_EXTERNAL_SEMAPHORE_NAME,
    vk::KHR_EXTERNAL_SEMAPHORE_FD_NAME,
];

#[inline]
fn close_fd_if_valid(fd: &mut i32) {
    if *fd >= 0 {
        unsafe { libc::close(*fd) };
        *fd = -1;
    }
}

/// RAII guard for a borrowed/owned `sync_file` fd so early errors never leak file descriptors.
struct FdGuard(i32);

impl FdGuard {
    fn new(fd: i32) -> Self {
        Self(fd)
    }
    fn take(&mut self) -> i32 {
        let fd = self.0;
        self.0 = -1;
        fd
    }
}

impl Drop for FdGuard {
    fn drop(&mut self) {
        close_fd_if_valid(&mut self.0);
    }
}

fn ext_present(names: &[String], wanted: &CStr) -> bool {
    let w = wanted.to_string_lossy();
    names.iter().any(|n| n == w.as_ref())
}

fn pick_memory_type(
    instance: &Instance,
    physical: vk::PhysicalDevice,
    type_bits: u32,
    required: vk::MemoryPropertyFlags,
) -> Result<u32, String> {
    let props = unsafe { instance.get_physical_device_memory_properties(physical) };
    for i in 0..props.memory_type_count {
        if (type_bits & (1 << i)) != 0
            && props.memory_types[i as usize]
                .property_flags
                .contains(required)
        {
            return Ok(i);
        }
    }
    Err(format!(
        "no memory type matching bits=0x{type_bits:x} flags={required:?}"
    ))
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PyrInitPc {
    dst0_w: u32,
    dst0_h: u32,
    dst1_w: u32,
    dst1_h: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PyrDownPc {
    dst_w: u32,
    dst_h: u32,
    inv_w: f32,
    inv_h: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SceneCutPc {
    l4_w: u32,
    l4_h: u32,
    frame_seq: u32,
    _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FlowEstPc {
    w: u32,
    h: u32,
    inv_w: f32,
    inv_h: f32,
    inv_coarse_w: f32,
    inv_coarse_h: f32,
    flags: u32,
    temp_scale: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SizeInvPc {
    w: u32,
    h: u32,
    inv_w: f32,
    inv_h: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FlowProjectPc {
    w: u32,
    h: u32,
    inv_w: f32,
    inv_h: f32,
    alpha: f32,
    _pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SynthPc {
    w: u32,
    h: u32,
    inv_w: f32,
    inv_h: f32,
    alpha: f32,
    flags: u32,
}

fn as_bytes<T: Copy>(v: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts((v as *const T).cast::<u8>(), std::mem::size_of::<T>()) }
}

fn compute_read(image: vk::Image) -> vk::ImageMemoryBarrier<'static> {
    vk::ImageMemoryBarrier::default()
        .src_access_mask(vk::AccessFlags::SHADER_WRITE)
        .dst_access_mask(vk::AccessFlags::SHADER_READ)
        .old_layout(vk::ImageLayout::GENERAL)
        .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .image(image)
        .subresource_range(COLOR_SUBRESOURCE)
}

fn compute_write(image: vk::Image) -> vk::ImageMemoryBarrier<'static> {
    vk::ImageMemoryBarrier::default()
        .src_access_mask(vk::AccessFlags::SHADER_READ)
        .dst_access_mask(vk::AccessFlags::SHADER_WRITE)
        .old_layout(vk::ImageLayout::UNDEFINED)
        .new_layout(vk::ImageLayout::GENERAL)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .image(image)
        .subresource_range(COLOR_SUBRESOURCE)
}

const COLOR_LAYERS: vk::ImageSubresourceLayers = vk::ImageSubresourceLayers {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    mip_level: 0,
    base_array_layer: 0,
    layer_count: 1,
};

struct ComputePass {
    ds_layout: vk::DescriptorSetLayout,
    pipe_layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    spv_words: &'static [u32],
}

impl ComputePass {
    unsafe fn create(
        device: &Device,
        spv_words: &'static [u32],
        bindings: &[(u32, vk::DescriptorType)],
        push_bytes: u32,
    ) -> Result<Self, String> {
        let vk_bindings: Vec<vk::DescriptorSetLayoutBinding<'_>> = bindings
            .iter()
            .map(|&(binding, ty)| {
                vk::DescriptorSetLayoutBinding::default()
                    .binding(binding)
                    .descriptor_type(ty)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::COMPUTE)
            })
            .collect();
        let ds_layout = unsafe {
            device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&vk_bindings),
                None,
            )
        }
        .map_err(|e| format!("create_descriptor_set_layout: {e:?}"))?;

        let push_range = vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::COMPUTE)
            .offset(0)
            .size(push_bytes);
        let pipe_layout = match unsafe {
            device.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(std::slice::from_ref(&ds_layout))
                    .push_constant_ranges(std::slice::from_ref(&push_range)),
                None,
            )
        } {
            Ok(l) => l,
            Err(e) => {
                unsafe { device.destroy_descriptor_set_layout(ds_layout, None) };
                return Err(format!("create_pipeline_layout: {e:?}"));
            }
        };

        Ok(Self { ds_layout, pipe_layout, pipeline: vk::Pipeline::null(), spv_words })
    }

    // Copy-only users must not pay to compile the eight optical-flow kernels.
    unsafe fn compile(&mut self, device: &Device) -> Result<(), String> {
        let module = unsafe {
            device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(self.spv_words), None)
        }.map_err(|e| format!("create_shader_module: {e:?}"))?;

        let stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(module)
            .name(c"main");
        let cp_info = vk::ComputePipelineCreateInfo::default()
            .stage(stage)
            .layout(self.pipe_layout);
        let result = unsafe {
            device.create_compute_pipelines(vk::PipelineCache::null(), &[cp_info], None)
        };
        unsafe { device.destroy_shader_module(module, None) };
        match result {
            Ok(pipes) => self.pipeline = pipes[0],
            Err((pipes, e)) => {
                for pipeline in pipes {
                    unsafe { device.destroy_pipeline(pipeline, None) };
                }
                return Err(format!("create_compute_pipelines: {e:?}"));
            }
        }
        Ok(())
    }

    unsafe fn destroy(&self, device: &Device) {
        unsafe {
            device.destroy_pipeline(self.pipeline, None);
            device.destroy_pipeline_layout(self.pipe_layout, None);
            device.destroy_descriptor_set_layout(self.ds_layout, None);
        }
    }
}

// A target set is assembled in stages. Each image must unwind independently
// when a later allocation fails, including a partially built pyramid.
struct GpuImage {
    device: Arc<Device>,
    image: vk::Image,
    memory: vk::DeviceMemory,
    view: vk::ImageView,
}

impl GpuImage {
    unsafe fn create(
        instance: &Instance,
        physical: vk::PhysicalDevice,
        device: &Arc<Device>,
        width: u32,
        height: u32,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
    ) -> Result<Self, String> {
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D { width, height, depth: 1 })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        let image = unsafe { device.create_image(&info, None) }
            .map_err(|e| format!("vkCreateImage({width}x{height} {format:?}): {e:?}"))?;
        let mut allocation = Self {
            device: Arc::clone(device),
            image,
            memory: vk::DeviceMemory::null(),
            view: vk::ImageView::null(),
        };
        let req = unsafe { device.get_image_memory_requirements(image) };
        let mem_idx = pick_memory_type(
            instance,
            physical,
            req.memory_type_bits,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )?;
        allocation.memory = unsafe {
            device.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(req.size)
                    .memory_type_index(mem_idx),
                None,
            )
        }
        .map_err(|e| format!("vkAllocateMemory(internal): {e:?}"))?;
        unsafe { device.bind_image_memory(image, allocation.memory, 0) }
            .map_err(|e| format!("vkBindImageMemory(internal): {e:?}"))?;
        allocation.view = unsafe {
            device.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .format(format)
                    .subresource_range(COLOR_SUBRESOURCE),
                None,
            )
        }
        .map_err(|e| format!("vkCreateImageView(internal): {e:?}"))?;
        Ok(allocation)
    }
}

impl Drop for GpuImage {
    fn drop(&mut self) {
        // Vulkan ignores null handles. The worker drains submitted work before
        // dropping targets and destroys the logical device last.
        unsafe {
            self.device.destroy_image_view(self.view, None);
            self.device.destroy_image(self.image, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

struct CmdSlot {
    cmd: vk::CommandBuffer,
    fence: vk::Fence,
    ds_pool: vk::DescriptorPool,
    query_pool: vk::QueryPool,
    wait_sems: [vk::Semaphore; 2],
    export_sem: vk::Semaphore,
    submitted: bool,
    has_profile: bool,
}

impl CmdSlot {
    unsafe fn create(device: &Device, cmd_pool: vk::CommandPool, enable_timestamps: bool) -> Result<Self, String> {
        let cmd = unsafe {
            device.allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(cmd_pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )
        }
        .map_err(|e| format!("allocate_command_buffers: {e:?}"))?[0];

        let fence = unsafe {
            device.create_fence(
                &vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED),
                None,
            )
        }
        .map_err(|e| format!("create_fence: {e:?}"))?;

        let pool_sizes = [
            vk::DescriptorPoolSize { ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER, descriptor_count: 256 },
            vk::DescriptorPoolSize { ty: vk::DescriptorType::STORAGE_IMAGE, descriptor_count: 64 },
            vk::DescriptorPoolSize { ty: vk::DescriptorType::STORAGE_BUFFER, descriptor_count: 16 },
        ];
        let ds_pool = unsafe {
            device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default().max_sets(64).pool_sizes(&pool_sizes),
                None,
            )
        }
        .map_err(|e| format!("create_descriptor_pool: {e:?}"))?;

        let query_pool = if enable_timestamps {
            unsafe {
                device.create_query_pool(
                    &vk::QueryPoolCreateInfo::default()
                        .query_type(vk::QueryType::TIMESTAMP)
                        .query_count(PROFILE_TS_COUNT),
                    None,
                )
            }
            .unwrap_or(vk::QueryPool::null())
        } else {
            vk::QueryPool::null()
        };

        let sem_plain = vk::SemaphoreCreateInfo::default();
        let w0 = unsafe { device.create_semaphore(&sem_plain, None) }
            .map_err(|e| format!("create_semaphore(wait0): {e:?}"))?;
        let w1 = unsafe { device.create_semaphore(&sem_plain, None) }
            .map_err(|e| format!("create_semaphore(wait1): {e:?}"))?;
        let export_sem = unsafe { super::vk_sync::create_export_semaphore(device) }?;
        Ok(Self {
            cmd,
            fence,
            ds_pool,
            query_pool,
            wait_sems: [w0, w1],
            export_sem,
            submitted: false,
            has_profile: false,
        })
    }

    unsafe fn wait_and_reset(
        &mut self,
        device: &Device,
        timestamp_period_ns: f32,
        last_profile_log: &mut std::time::Instant,
    ) -> Result<(), String> {
        unsafe {
            if self.submitted {
                device
                    .wait_for_fences(&[self.fence], true, 500_000_000)
                    .map_err(|e| format!("wait_for_fences: {e:?}"))?;
                self.submitted = false;
                if self.has_profile && self.query_pool != vk::QueryPool::null() && timestamp_period_ns > 0.0 {
                    self.has_profile = false;
                    if last_profile_log.elapsed() >= std::time::Duration::from_secs(2) {
                        let mut ts = [0u64; PROFILE_TS_COUNT as usize];
                        if device
                            .get_query_pool_results(
                                self.query_pool,
                                0,
                                &mut ts,
                                vk::QueryResultFlags::TYPE_64,
                            )
                            .is_ok()
                        {
                            *last_profile_log = std::time::Instant::now();
                            let to_us = |a: u64, b: u64| -> u64 {
                                ((b.saturating_sub(a) as f64) * (timestamp_period_ns as f64) / 1000.0) as u64
                            };
                            present_log::info(&format!(
                                "lunet-fg: gpu-profile total_us={} pyr={} sc={} coarse={} l0_est={} l0_flt={} occ={} proj={} synth={} copy={}",
                                to_us(ts[0], ts[9]),
                                to_us(ts[0], ts[1]),
                                to_us(ts[1], ts[2]),
                                to_us(ts[2], ts[3]),
                                to_us(ts[3], ts[4]),
                                to_us(ts[4], ts[5]),
                                to_us(ts[5], ts[6]),
                                to_us(ts[6], ts[7]),
                                to_us(ts[7], ts[8]),
                                to_us(ts[8], ts[9]),
                            ));
                        }
                    }
                } else {
                    self.has_profile = false;
                }
            }
            device.reset_fences(&[self.fence]).map_err(|e| format!("reset_fences: {e:?}"))?;
            device
                .reset_command_buffer(self.cmd, vk::CommandBufferResetFlags::empty())
                .map_err(|e| format!("reset_command_buffer: {e:?}"))?;
            device
                .reset_descriptor_pool(self.ds_pool, vk::DescriptorPoolResetFlags::empty())
                .map_err(|e| format!("reset_descriptor_pool: {e:?}"))?;
        }
        Ok(())
    }

    unsafe fn destroy(&self, device: &Device, cmd_pool: vk::CommandPool) {
        unsafe {
            device.destroy_semaphore(self.export_sem, None);
            device.destroy_semaphore(self.wait_sems[1], None);
            device.destroy_semaphore(self.wait_sems[0], None);
            if self.query_pool != vk::QueryPool::null() {
                device.destroy_query_pool(self.query_pool, None);
            }
            device.destroy_descriptor_pool(self.ds_pool, None);
            device.destroy_fence(self.fence, None);
            device.free_command_buffers(cmd_pool, &[self.cmd]);
        }
    }
}

struct CachedGuestAhb {
    buffer_id: u32,
    img: AhbVkImage,
}

struct Targets {
    width: u32,
    height: u32,
    level_sizes: [(u32, u32); PYR_LEVELS],
    synth: Vec<AhbVkImage>,
    synth_stage: Option<GpuImage>,
    pyr: [[GpuImage; PYR_LEVELS]; 2],
    pyr_owner_history_idx: [Option<usize>; 2],
    flow_raw_fwd: [GpuImage; PYR_LEVELS],
    flow_raw_bwd: [GpuImage; PYR_LEVELS],
    flow_filt_fwd: [GpuImage; PYR_LEVELS],
    flow_filt_bwd: [GpuImage; PYR_LEVELS],
    flow_temp_fwd: GpuImage,
    flow_temp_bwd: GpuImage,
    temporal_flow_valid: bool,
    hud_persist: [GpuImage; 2],
    hud_persist_cursor: usize,
    hud_persist_valid: bool,
    flow_meta: GpuImage,
    flow_proj: GpuImage,
}

pub(super) struct VulkanPipeline {
    _entry: Entry,
    instance: Instance,
    physical: vk::PhysicalDevice,
    device: Arc<Device>,
    importer: Arc<AhbImporter>,
    sem_fd_ext: external_semaphore_fd::Device,
    ahb_fns: AhbFns,
    queue: vk::Queue,
    qf: u32,
    cmd_pool: vk::CommandPool,
    sampler_linear: vk::Sampler,
    pass_pyr_init: ComputePass,
    pass_pyr_down: ComputePass,
    pass_scene_cut: ComputePass,
    pass_flow_est: ComputePass,
    pass_flow_filter: ComputePass,
    pass_occ_hud: ComputePass,
    pass_flow_project: ComputePass,
    pass_synth: ComputePass,
    sc_buf: vk::Buffer,
    sc_mem: vk::DeviceMemory,
    sc_ptr: *mut SceneCutBlock,
    cmd_slots: Vec<CmdSlot>,
    cmd_cursor: usize,
    // Copy-only scanout uses just these three buffers, with no optical-flow
    // textures, synthesized output ring, or auxiliary synthesis surface.
    history: Vec<AhbVkImage>,
    history_extent: Option<(u32, u32)>,
    targets: Option<Targets>,
    guest_cache: Vec<CachedGuestAhb>,
    history_cursor: usize,
    pub(super) prev_history_idx: Option<usize>,
    synth_cursor: usize,
    pub(super) slot_generation: u32,
    frame_seq: u32,
    last_observed_cut_seq: u32,
    scene_cut_writer: Option<usize>,
    timestamp_period_ns: f32,
    last_profile_log: std::time::Instant,
}

impl VulkanPipeline {
    pub(super) fn new() -> Result<Self, String> {
        let Some(ahb_fns) = AhbFns::load() else {
            return Err("AhbFns unavailable".into());
        };
        unsafe {
            let entry = Entry::load().map_err(|e| format!("dlopen libvulkan.so: {e}"))?;
            let app_name = CString::new("lunet-fg").unwrap();
            let app = vk::ApplicationInfo::default()
                .application_name(&app_name)
                .application_version(2)
                .api_version(vk::API_VERSION_1_1);
            let instance = entry
                .create_instance(&vk::InstanceCreateInfo::default().application_info(&app), None)
                .map_err(|e| format!("vkCreateInstance: {e:?}"))?;
            Self::init_with_instance(entry, instance, ahb_fns)
        }
    }

    unsafe fn init_with_instance(
        entry: Entry,
        instance: Instance,
        ahb_fns: AhbFns,
    ) -> Result<Self, String> {
        let physicals = unsafe { instance.enumerate_physical_devices() }
            .map_err(|e| format!("enumerate_physical_devices: {e:?}"))?;
        let mut chosen = None;
        let mut chosen_name = String::from("unknown");
        for phys in physicals {
            let exts = unsafe { instance.enumerate_device_extension_properties(phys) }
                .unwrap_or_default();
            let names: Vec<String> = exts
                .iter()
                .filter_map(|e| e.extension_name_as_c_str().ok())
                .map(|s| s.to_string_lossy().into_owned())
                .collect();
            if DEV_EXTS.iter().all(|req| ext_present(&names, req)) {
                let props = unsafe { instance.get_physical_device_properties(phys) };
                chosen_name = props
                    .device_name_as_c_str()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| "unknown".into());
                chosen = Some(phys);
                break;
            }
        }
        let Some(physical) = chosen else {
            unsafe { instance.destroy_instance(None) };
            return Err("no Vulkan 1.1 physical device with AHB + SYNC_FD semaphore support".into());
        };

        let phys_props = unsafe { instance.get_physical_device_properties(physical) };
        let queues = unsafe { instance.get_physical_device_queue_family_properties(physical) };
        let qf = queues
            .iter()
            .position(|q| q.queue_flags.contains(vk::QueueFlags::COMPUTE | vk::QueueFlags::GRAPHICS))
            .or_else(|| queues.iter().position(|q| q.queue_flags.contains(vk::QueueFlags::COMPUTE)))
            .ok_or_else(|| {
                unsafe { instance.destroy_instance(None) };
                "no COMPUTE queue family".to_string()
            })? as u32;
        let ts_valid = queues[qf as usize].timestamp_valid_bits > 0 && phys_props.limits.timestamp_period > 0.0;
        let timestamp_period_ns = if ts_valid { phys_props.limits.timestamp_period } else { 0.0 };

        let prio = [1.0f32];
        let qinfo = vk::DeviceQueueCreateInfo::default().queue_family_index(qf).queue_priorities(&prio);
        let ext_ptrs: Vec<*const std::ffi::c_char> = DEV_EXTS.iter().map(|e| e.as_ptr()).collect();
        let device = match unsafe {
            instance.create_device(
                physical,
                &vk::DeviceCreateInfo::default()
                    .queue_create_infos(std::slice::from_ref(&qinfo))
                    .enabled_extension_names(&ext_ptrs),
                None,
            )
        } {
            Ok(d) => d,
            Err(e) => {
                unsafe { instance.destroy_instance(None) };
                return Err(format!("vkCreateDevice: {e:?}"));
            }
        };
        let queue = unsafe { device.get_device_queue(qf, 0) };
        let importer = unsafe { AhbImporter::new(&instance, physical, &device) };
        let sem_fd_ext = external_semaphore_fd::Device::new(&instance, &device);

        let cmd_pool = unsafe {
            device.create_command_pool(
                &vk::CommandPoolCreateInfo::default()
                    .queue_family_index(qf)
                    .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                None,
            )
        }
        .map_err(|e| format!("create_command_pool: {e:?}"))?;

        let sampler_linear = unsafe {
            device.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )
        }
        .map_err(|e| format!("create_sampler: {e:?}"))?;

        use vk::DescriptorType as DT;
        let pass_pyr_init = unsafe {
            ComputePass::create(
                &device,
                framegen_spv::FG_PYR_INIT_SPV,
                &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE), (2, DT::STORAGE_IMAGE)],
                std::mem::size_of::<PyrInitPc>() as u32,
            )?
        };
        let pass_pyr_down = unsafe {
            ComputePass::create(
                &device,
                framegen_spv::FG_PYR_DOWN_SPV,
                &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
                std::mem::size_of::<PyrDownPc>() as u32,
            )?
        };
        let pass_scene_cut = unsafe {
            ComputePass::create(
                &device,
                framegen_spv::FG_SCENE_CUT_SPV,
                &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::COMBINED_IMAGE_SAMPLER), (2, DT::STORAGE_BUFFER)],
                std::mem::size_of::<SceneCutPc>() as u32,
            )?
        };
        let pass_flow_est = unsafe {
            ComputePass::create(
                &device,
                framegen_spv::FG_FLOW_EST_SPV,
                &[
                    (0, DT::COMBINED_IMAGE_SAMPLER),
                    (1, DT::COMBINED_IMAGE_SAMPLER),
                    (2, DT::COMBINED_IMAGE_SAMPLER),
                    (3, DT::COMBINED_IMAGE_SAMPLER),
                    (4, DT::STORAGE_IMAGE),
                ],
                std::mem::size_of::<FlowEstPc>() as u32,
            )?
        };
        let pass_flow_filter = unsafe {
            ComputePass::create(
                &device,
                framegen_spv::FG_FLOW_FILTER_SPV,
                &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::COMBINED_IMAGE_SAMPLER), (2, DT::STORAGE_IMAGE)],
                std::mem::size_of::<SizeInvPc>() as u32,
            )?
        };
        let pass_occ_hud = unsafe {
            ComputePass::create(
                &device,
                framegen_spv::FG_OCCLUSION_HUD_SPV,
                &[
                    (0, DT::COMBINED_IMAGE_SAMPLER),
                    (1, DT::COMBINED_IMAGE_SAMPLER),
                    (2, DT::COMBINED_IMAGE_SAMPLER),
                    (3, DT::COMBINED_IMAGE_SAMPLER),
                    (4, DT::COMBINED_IMAGE_SAMPLER),
                    (5, DT::STORAGE_BUFFER),
                    (6, DT::STORAGE_IMAGE),
                    (7, DT::STORAGE_IMAGE),
                ],
                std::mem::size_of::<SizeInvPc>() as u32,
            )?
        };
        let pass_flow_project = unsafe {
            ComputePass::create(
                &device,
                framegen_spv::FG_FLOW_PROJECT_SPV,
                &[
                    (0, DT::COMBINED_IMAGE_SAMPLER),
                    (1, DT::COMBINED_IMAGE_SAMPLER),
                    (2, DT::COMBINED_IMAGE_SAMPLER),
                    (3, DT::COMBINED_IMAGE_SAMPLER),
                    (4, DT::COMBINED_IMAGE_SAMPLER),
                    (5, DT::STORAGE_IMAGE),
                    (6, DT::STORAGE_BUFFER),
                ],
                std::mem::size_of::<FlowProjectPc>() as u32,
            )?
        };
        let pass_synth = unsafe {
            ComputePass::create(
                &device,
                framegen_spv::FG_SYNTHESIZE_SPV,
                &[
                    (0, DT::COMBINED_IMAGE_SAMPLER),
                    (1, DT::COMBINED_IMAGE_SAMPLER),
                    (2, DT::COMBINED_IMAGE_SAMPLER),
                    (3, DT::COMBINED_IMAGE_SAMPLER),
                    (4, DT::STORAGE_BUFFER),
                    (5, DT::STORAGE_IMAGE),
                ],
                std::mem::size_of::<SynthPc>() as u32,
            )?
        };

        let sc_buf = unsafe {
            device.create_buffer(
                &vk::BufferCreateInfo::default()
                    .size(std::mem::size_of::<SceneCutBlock>() as u64)
                    .usage(vk::BufferUsageFlags::STORAGE_BUFFER)
                    .sharing_mode(vk::SharingMode::EXCLUSIVE),
                None,
            )
        }
        .map_err(|e| format!("create_buffer(scene_cut): {e:?}"))?;
        let sc_req = unsafe { device.get_buffer_memory_requirements(sc_buf) };
        let sc_mem_idx = pick_memory_type(
            &instance,
            physical,
            sc_req.memory_type_bits,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        let sc_mem = unsafe {
            device.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(sc_req.size)
                    .memory_type_index(sc_mem_idx),
                None,
            )
        }
        .map_err(|e| format!("allocate_memory(scene_cut): {e:?}"))?;
        unsafe { device.bind_buffer_memory(sc_buf, sc_mem, 0) }
            .map_err(|e| format!("bind_buffer_memory(scene_cut): {e:?}"))?;
        let sc_ptr = unsafe {
            device.map_memory(
                sc_mem,
                0,
                std::mem::size_of::<SceneCutBlock>() as u64,
                vk::MemoryMapFlags::empty(),
            )
        }
        .map_err(|e| format!("map_memory(scene_cut): {e:?}"))?
        .cast::<SceneCutBlock>();
        unsafe { ptr::write(sc_ptr, SceneCutBlock::default()) };

        let mut cmd_slots = Vec::with_capacity(CMD_SLOTS);
        for _ in 0..CMD_SLOTS {
            cmd_slots.push(unsafe { CmdSlot::create(&device, cmd_pool, ts_valid)? });
        }

        present_log::info(&format!(
            "lunet-scanout: Vulkan 1.1 AHB worker ready device={chosen_name} qf={qf} ts_ns={timestamp_period_ns:.2}"
        ));

        Ok(Self {
            _entry: entry,
            instance,
            physical,
            device: Arc::new(device),
            importer,
            sem_fd_ext,
            ahb_fns,
            queue,
            qf,
            cmd_pool,
            sampler_linear,
            pass_pyr_init,
            pass_pyr_down,
            pass_scene_cut,
            pass_flow_est,
            pass_flow_filter,
            pass_occ_hud,
            pass_flow_project,
            pass_synth,
            sc_buf,
            sc_mem,
            sc_ptr,
            cmd_slots,
            cmd_cursor: 0,
            history: Vec::with_capacity(HISTORY_SLOTS),
            history_extent: None,
            targets: None,
            guest_cache: Vec::new(),
            history_cursor: 0,
            prev_history_idx: None,
            synth_cursor: 0,
            slot_generation: 0,
            frame_seq: 0,
            last_observed_cut_seq: 0,
            scene_cut_writer: None,
            timestamp_period_ns,
            last_profile_log: std::time::Instant::now(),
        })
    }

    pub(super) fn prepare_interpolation(&mut self) -> Result<(), String> {
        if self.pass_synth.pipeline != vk::Pipeline::null() {
            return Ok(());
        }
        for pass in [
            &mut self.pass_pyr_init, &mut self.pass_pyr_down, &mut self.pass_scene_cut,
            &mut self.pass_flow_est, &mut self.pass_flow_filter, &mut self.pass_occ_hud,
            &mut self.pass_flow_project, &mut self.pass_synth,
        ] {
            unsafe { pass.compile(&self.device)? };
        }
        present_log::info("lunet-fg: Vulkan 1.1 Compute bidirectional optical-flow engine ready");
        Ok(())
    }

    pub(super) fn history_ahb(&self, idx: usize) -> *mut AHardwareBuffer {
        self.history[idx].ahb.as_ptr()
    }

    fn destroy_targets(&mut self) {
        unsafe {
            let _ = self.device.queue_wait_idle(self.queue);
            for slot in &mut self.cmd_slots {
                slot.submitted = false;
            }
            self.guest_cache.clear();
            self.targets = None;
            self.history.clear();
            self.history_extent = None;
        }
        self.history_cursor = 0;
        self.prev_history_idx = None;
        self.synth_cursor = 0;
    }

    unsafe fn alloc_host_ahb(
        &self,
        width: u32,
        height: u32,
        purpose: AhbUsage,
    ) -> Result<AhbVkImage, String> {
        // STORAGE requires GPU_DATA_BUFFER on the actual allocation. Drivers
        // without this scanout combination use the existing transfer image.
        let rgba = AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM;
        let storage = matches!(purpose, AhbUsage::Synthesis).then(|| unsafe {
            self.ahb_fns.allocate_buffer(
                width,
                height,
                rgba,
                AHARDWAREBUFFER_USAGE_COMPOSER_OVERLAY | AHARDWAREBUFFER_USAGE_GPU_DATA_BUFFER,
            )
        });
        let (ahb, desc) = match storage {
            Some(Ok(buffer)) => buffer,
            _ => unsafe {
                self.ahb_fns
                    .allocate_guest_scanout_format(width, height, rgba)
                    .or_else(|_| self.ahb_fns.allocate_guest_scanout(width, height))
            }?,
        };
        let purpose = match purpose {
            AhbUsage::Synthesis if desc.usage & AHARDWAREBUFFER_USAGE_GPU_DATA_BUFFER == 0 => {
                AhbUsage::TransferDestination
            }
            other => other,
        };
        unsafe {
            self.importer.import(self.ahb_fns.take_owned(ahb), (width, height), purpose)
        }
    }

    fn rebuild_history(&mut self, width: u32, height: u32, purpose: AhbUsage) -> Result<(), String> {
        self.destroy_targets();
        for _ in 0..HISTORY_SLOTS {
            match unsafe { self.alloc_host_ahb(width, height, purpose) } {
                Ok(img) => self.history.push(img),
                Err(error) => {
                    self.destroy_targets();
                    return Err(error);
                }
            }
        }
        self.history_extent = Some((width, height));
        self.slot_generation = self.slot_generation.wrapping_add(1).max(1);
        slot_releases().reset_generation(self.slot_generation);
        Ok(())
    }

    pub(super) fn prepare_copy(&mut self, width: u32, height: u32) -> Result<(), String> {
        if self.targets.is_some() || self.history_extent != Some((width, height)) {
            self.rebuild_history(width, height, AhbUsage::TransferDestination)?;
        }
        Ok(())
    }

    pub(super) fn ensure_targets(&mut self, width: u32, height: u32) -> Result<(), String> {
        if let Some(t) = &self.targets
            && t.width == width
            && t.height == height
        {
            return Ok(());
        }
        self.rebuild_history(width, height, AhbUsage::History)?;

        // Bound optical-flow work independently of the final full-resolution synthesis.
        const MAX_FLOW_L0_LONG_EDGE: u32 = 448;
        let mut level_sizes = [(0u32, 0u32); PYR_LEVELS];
        let mut lw = (width / 2).max(16);
        let mut lh = (height / 2).max(16);
        let long_edge = lw.max(lh);
        if long_edge > MAX_FLOW_L0_LONG_EDGE {
            lw = ((u64::from(lw) * u64::from(MAX_FLOW_L0_LONG_EDGE)) / u64::from(long_edge)) as u32;
            lh = ((u64::from(lh) * u64::from(MAX_FLOW_L0_LONG_EDGE)) / u64::from(long_edge)) as u32;
            lw = (lw & !1).max(32);
            lh = (lh & !1).max(32);
        }
        for lv in &mut level_sizes {
            *lv = (lw, lh);
            lw = (lw / 2).max(2);
            lh = (lh / 2).max(2);
        }

        let mut synth = Vec::with_capacity(SYNTH_SLOTS);
        let mut all_direct_storage = true;
        for _ in 0..SYNTH_SLOTS {
            let img = unsafe { self.alloc_host_ahb(width, height, AhbUsage::Synthesis)? };
            if img.format != vk::Format::R8G8B8A8_UNORM {
                let source = unsafe {
                    self.instance.get_physical_device_format_properties(
                        self.physical, vk::Format::R8G8B8A8_UNORM,
                    )
                };
                img.check_blit_from(source.optimal_tiling_features)?;
            }
            all_direct_storage &= img.supports_storage_rgba8;
            synth.push(img);
        }

        let synth_stage = if all_direct_storage {
            None
        } else {
            Some(unsafe {
                GpuImage::create(
                    &self.instance,
                    self.physical,
                    &self.device,
                    width,
                    height,
                    vk::Format::R8G8B8A8_UNORM,
                    vk::ImageUsageFlags::STORAGE
                        | vk::ImageUsageFlags::TRANSFER_SRC
                        | vk::ImageUsageFlags::SAMPLED,
                )?
            })
        };

        let rw = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::STORAGE;
        let rw_src = rw | vk::ImageUsageFlags::TRANSFER_SRC;
        let rw_dst = rw | vk::ImageUsageFlags::TRANSFER_DST;

        let make_levels = |fmt: vk::Format, l0_usage: vk::ImageUsageFlags| -> Result<[GpuImage; PYR_LEVELS], String> {
            let mut v = Vec::with_capacity(PYR_LEVELS);
            for (idx, &(w, h)) in level_sizes.iter().enumerate() {
                let u = if idx == 0 { l0_usage } else { rw };
                v.push(unsafe { GpuImage::create(&self.instance, self.physical, &self.device, w, h, fmt, u)? });
            }
            v.try_into().map_err(|_| "level count mismatch".to_string())
        };

        let pyr = [
            make_levels(vk::Format::R8G8B8A8_UNORM, rw)?,
            make_levels(vk::Format::R8G8B8A8_UNORM, rw)?,
        ];
        let flow_raw_fwd = make_levels(vk::Format::R16G16_SFLOAT, rw)?;
        let flow_raw_bwd = make_levels(vk::Format::R16G16_SFLOAT, rw)?;
        let flow_filt_fwd = make_levels(vk::Format::R16G16_SFLOAT, rw_src)?;
        let flow_filt_bwd = make_levels(vk::Format::R16G16_SFLOAT, rw_src)?;

        let (l0w, l0h) = level_sizes[0];
        let flow_temp_fwd = unsafe { GpuImage::create(&self.instance, self.physical, &self.device, l0w, l0h, vk::Format::R16G16_SFLOAT, rw_dst)? };
        let flow_temp_bwd = unsafe { GpuImage::create(&self.instance, self.physical, &self.device, l0w, l0h, vk::Format::R16G16_SFLOAT, rw_dst)? };
        let hud_persist = [
            unsafe { GpuImage::create(&self.instance, self.physical, &self.device, l0w, l0h, vk::Format::R16G16_SFLOAT, rw_dst)? },
            unsafe { GpuImage::create(&self.instance, self.physical, &self.device, l0w, l0h, vk::Format::R16G16_SFLOAT, rw_dst)? },
        ];
        let flow_meta = unsafe { GpuImage::create(&self.instance, self.physical, &self.device, l0w, l0h, vk::Format::R16G16B16A16_SFLOAT, rw)? };
        let flow_proj = unsafe { GpuImage::create(&self.instance, self.physical, &self.device, l0w, l0h, vk::Format::R16G16B16A16_SFLOAT, rw)? };

        self.targets = Some(Targets {
            width,
            height,
            level_sizes,
            synth,
            synth_stage,
            pyr,
            pyr_owner_history_idx: [None, None],
            flow_raw_fwd,
            flow_raw_bwd,
            flow_filt_fwd,
            flow_filt_bwd,
            flow_temp_fwd,
            flow_temp_bwd,
            temporal_flow_valid: false,
            hud_persist,
            hud_persist_cursor: 0,
            hud_persist_valid: false,
            flow_meta,
            flow_proj,
        });
        unsafe { ptr::write(self.sc_ptr, SceneCutBlock::default()) };
        self.last_observed_cut_seq = 0;
        self.scene_cut_writer = None;

        present_log::info(&format!(
            "lunet-fg: allocated Vulkan rings {width}x{height} L0={l0w}x{l0h} L4={}x{} direct_storage={all_direct_storage} history={HISTORY_SLOTS} synth={SYNTH_SLOTS} gen={}",
            level_sizes[PYR_LEVELS - 1].0,
            level_sizes[PYR_LEVELS - 1].1,
            self.slot_generation
        ));
        Ok(())
    }

    pub(super) fn invalidate_history(&mut self) {
        self.prev_history_idx = None;
        if let Some(t) = self.targets.as_mut() {
            t.pyr_owner_history_idx = [None, None];
            t.temporal_flow_valid = false;
            t.hud_persist_valid = false;
        }
    }

    pub(super) fn reset_temporal_state(&mut self) {
        // A session may never submit to this worker again. Release interpolation
        // and copy-only images here instead of waiting for a size change.
        self.destroy_targets();
        slot_releases().reset_generation(0);
        unsafe { ptr::write(self.sc_ptr, SceneCutBlock::default()) };
        self.last_observed_cut_seq = 0;
        self.scene_cut_writer = None;
    }

    pub(super) fn poll_completed_scene_cut(&mut self) -> bool {
        // HOST_COHERENT eliminates explicit invalidation, but not the device/host race.
        // Poll the most recent writer without stalling for an unfinished flow pass.
        let Some(slot) = self.scene_cut_writer else { return false };
        if !matches!(unsafe { self.device.get_fence_status(self.cmd_slots[slot].fence) }, Ok(true)) {
            return false;
        }
        self.scene_cut_writer = None;
        let sc = unsafe { ptr::read_volatile(self.sc_ptr) };
        if sc.frame_seq != 0 && sc.frame_seq != self.last_observed_cut_seq {
            self.last_observed_cut_seq = sc.frame_seq;
            if sc.is_cut != 0 {
                if let Some(t) = self.targets.as_mut() {
                    t.temporal_flow_valid = false;
                }
                return true;
            }
        }
        false
    }

    /// Only an imported fence needs a GPU wait. Missing or CPU-waited fences are ready.
    unsafe fn import_wait_fd(&self, sem: vk::Semaphore, mut fd: FdGuard) -> Result<bool, String> {
        if fd.0 < 0 {
            return Ok(false);
        }
        let info = vk::ImportSemaphoreFdInfoKHR::default()
            .semaphore(sem)
            .flags(vk::SemaphoreImportFlags::TEMPORARY)
            .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD)
            .fd(fd.0);
        match unsafe { self.sem_fd_ext.import_semaphore_fd(&info) } {
            Ok(()) => {
                fd.take(); // Vulkan owns the fd after a successful import.
                Ok(true)
            }
            Err(error) => {
                let mut pfd = libc::pollfd {
                    fd: fd.0,
                    events: libc::POLLIN,
                    revents: 0,
                };
                // An optional copy can always fall back to direct scanout with
                // the original producer fence, never wait for it on the CPU.
                let timeout = if self.targets.is_some() { 30 } else { 0 };
                let rc = unsafe { libc::poll(&mut pfd, 1, timeout) };
                if rc <= 0 || pfd.revents & libc::POLLIN == 0 {
                    return Err(format!(
                        "unsignaled acquire fence after import failure: {error:?}"
                    ));
                }
                Ok(false)
            }
        }
    }

    unsafe fn submit_slot(
        &mut self,
        slot_idx: usize,
        label: &str,
        waits: [(FdGuard, vk::PipelineStageFlags); 2],
    ) -> Result<vk::Semaphore, String> {
        let slot = &self.cmd_slots[slot_idx];
        unsafe { self.device.end_command_buffer(slot.cmd) }
            .map_err(|e| format!("end_command_buffer({label}): {e:?}"))?;

        let mut semaphores = slot.wait_sems;
        let mut stages = [vk::PipelineStageFlags::empty(); 2];
        let mut count = 0;
        for (sem, (fd, stage)) in slot.wait_sems.into_iter().zip(waits) {
            if unsafe { self.import_wait_fd(sem, fd)? } {
                semaphores[count] = sem;
                stages[count] = stage;
                count += 1;
            }
        }
        let signal = slot.export_sem;
        let submit = vk::SubmitInfo::default()
            .wait_semaphores(&semaphores[..count])
            .wait_dst_stage_mask(&stages[..count])
            .command_buffers(std::slice::from_ref(&slot.cmd))
            .signal_semaphores(std::slice::from_ref(&signal));
        unsafe { self.device.queue_submit(self.queue, &[submit], slot.fence) }
            .map_err(|e| format!("queue_submit({label}): {e:?}"))?;
        self.cmd_slots[slot_idx].submitted = true;
        Ok(signal)
    }

    unsafe fn export_signal_fd(&self, sem: vk::Semaphore) -> Result<i32, String> {
        unsafe { super::vk_sync::export_signal_fd(&self.device, &self.sem_fd_ext, self.queue, sem) }
    }

    unsafe fn barrier_img(
        &self,
        cmd: vk::CommandBuffer,
        image: vk::Image,
        old_layout: vk::ImageLayout,
        new_layout: vk::ImageLayout,
        src_stage: vk::PipelineStageFlags,
        dst_stage: vk::PipelineStageFlags,
        src_access: vk::AccessFlags,
        dst_access: vk::AccessFlags,
        src_qf: u32,
        dst_qf: u32,
    ) {
        let b = vk::ImageMemoryBarrier::default()
            .src_access_mask(src_access)
            .dst_access_mask(dst_access)
            .old_layout(old_layout)
            .new_layout(new_layout)
            .src_queue_family_index(src_qf)
            .dst_queue_family_index(dst_qf)
            .image(image)
            .subresource_range(COLOR_SUBRESOURCE);
        unsafe {
            self.device.cmd_pipeline_barrier(
                cmd,
                src_stage,
                dst_stage,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                std::slice::from_ref(&b),
            );
        }
    }

    // Each pass supplies a stack slice. Submit all transitions for the pass in one command.
    unsafe fn compute_barrier(&self, cmd: vk::CommandBuffer, barriers: &[vk::ImageMemoryBarrier<'_>]) {
        unsafe {
            self.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                barriers,
            );
        }
    }

    #[inline]
    unsafe fn write_ts(&self, cmd: vk::CommandBuffer, qp: vk::QueryPool, idx: u32) {
        if qp != vk::QueryPool::null() {
            unsafe {
                self.device.cmd_write_timestamp(cmd, vk::PipelineStageFlags::COMPUTE_SHADER, qp, idx);
            }
        }
    }

    unsafe fn copy_or_blit_same_extent(
        &self,
        cmd: vk::CommandBuffer,
        src: vk::Image,
        src_fmt: vk::Format,
        dst: vk::Image,
        dst_fmt: vk::Format,
        width: u32,
        height: u32,
    ) {
        unsafe {
            if src_fmt == dst_fmt {
                let region = vk::ImageCopy::default()
                    .src_subresource(COLOR_LAYERS)
                    .dst_subresource(COLOR_LAYERS)
                    .extent(vk::Extent3D { width, height, depth: 1 });
                self.device.cmd_copy_image(
                    cmd,
                    src,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    dst,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    std::slice::from_ref(&region),
                );
            } else {
                let bounds = [
                    vk::Offset3D { x: 0, y: 0, z: 0 },
                    vk::Offset3D { x: width as i32, y: height as i32, z: 1 },
                ];
                let blit = vk::ImageBlit::default()
                    .src_subresource(COLOR_LAYERS)
                    .src_offsets(bounds)
                    .dst_subresource(COLOR_LAYERS)
                    .dst_offsets(bounds);
                self.device.cmd_blit_image(
                    cmd,
                    src,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    dst,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    std::slice::from_ref(&blit),
                    vk::Filter::NEAREST,
                );
            }
        }
    }

    unsafe fn alloc_and_write_ds<const S: usize, const W: usize>(
        &self,
        ds_pool: vk::DescriptorPool,
        layout: vk::DescriptorSetLayout,
        sampled: &[(u32, vk::ImageView); S],
        storage: &[(u32, vk::ImageView); W],
        ssbo: Option<(u32, vk::Buffer)>,
    ) -> Result<vk::DescriptorSet, String> {
        // The largest pass (occlusion/HUD) binds five samplers, two outputs and the scene buffer.
        const MAX_WRITES: usize = 8;
        const { assert!(S + W + 1 <= MAX_WRITES) };
        let ds = unsafe {
            self.device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(ds_pool)
                    .set_layouts(std::slice::from_ref(&layout)),
            )
        }
        .map_err(|e| format!("allocate_descriptor_sets: {e:?}"))?[0];

        let inputs = sampled.map(|(_, view)| {
            vk::DescriptorImageInfo::default()
                .sampler(self.sampler_linear)
                .image_view(view)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
        });
        let outputs = storage.map(|(_, view)| {
            vk::DescriptorImageInfo::default()
                .image_view(view)
                .image_layout(vk::ImageLayout::GENERAL)
        });
        let buf_info = ssbo.map(|(_, buffer)| {
            vk::DescriptorBufferInfo::default()
                .buffer(buffer)
                .offset(0)
                .range(std::mem::size_of::<SceneCutBlock>() as u64)
        });

        let mut writes = [vk::WriteDescriptorSet::default(); MAX_WRITES];
        for (idx, &(binding, _)) in sampled.iter().enumerate() {
            writes[idx] = vk::WriteDescriptorSet::default()
                .dst_set(ds)
                .dst_binding(binding)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(std::slice::from_ref(&inputs[idx]));
        }
        for (idx, &(binding, _)) in storage.iter().enumerate() {
            writes[S + idx] = vk::WriteDescriptorSet::default()
                .dst_set(ds)
                .dst_binding(binding)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .image_info(std::slice::from_ref(&outputs[idx]));
        }
        if let (Some((binding, _)), Some(bi)) = (ssbo, buf_info.as_ref()) {
            writes[S + W] = vk::WriteDescriptorSet::default()
                .dst_set(ds)
                .dst_binding(binding)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(std::slice::from_ref(bi));
        }
        let count = S + W + usize::from(buf_info.is_some());
        unsafe { self.device.update_descriptor_sets(&writes[..count], &[]) };
        Ok(ds)
    }

    unsafe fn dispatch_pass<P: Copy, const S: usize, const W: usize>(
        &self,
        cmd: vk::CommandBuffer,
        ds_pool: vk::DescriptorPool,
        pass: &ComputePass,
        sampled: &[(u32, vk::ImageView); S],
        storage: &[(u32, vk::ImageView); W],
        ssbo: Option<(u32, vk::Buffer)>,
        pc: &P,
        gx: u32,
        gy: u32,
    ) -> Result<(), String> {
        let ds = unsafe { self.alloc_and_write_ds(ds_pool, pass.ds_layout, sampled, storage, ssbo)? };
        unsafe {
            self.device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pass.pipeline);
            self.device.cmd_bind_descriptor_sets(cmd, vk::PipelineBindPoint::COMPUTE, pass.pipe_layout, 0, &[ds], &[]);
            self.device.cmd_push_constants(cmd, pass.pipe_layout, vk::ShaderStageFlags::COMPUTE, 0, as_bytes(pc));
            self.device.cmd_dispatch(cmd, gx, gy, 1);
        }
        Ok(())
    }

    fn get_or_import_guest(
        &mut self,
        buffer_id: u32,
        ahb: *mut AHardwareBuffer,
        width: u32,
        height: u32,
    ) -> Result<usize, String> {
        if buffer_id != 0
            && let Some(pos) = self.guest_cache.iter().position(|c| c.buffer_id == buffer_id)
        {
            return Ok(pos);
        }
        if self.guest_cache.len() >= GUEST_IMPORT_CACHE_MAX {
            unsafe { self.device.queue_wait_idle(self.queue) }
                .map_err(|e| format!("wait for guest imports: {e:?}"))?;
            self.guest_cache.remove(0);
        }
        // Vulkan AHB imports must match the physical descriptor (VUID 02388).
        // The history copy below uses just the visible swapchain rectangle.
        let storage = unsafe { self.ahb_fns.description(ahb) };
        if storage.layers != 1 || storage.width != width || storage.height < height {
            return Err("guest hardware buffer does not cover the frame".into());
        }
        let img = unsafe {
            self.importer.import(
                self.ahb_fns.retain(ahb),
                (storage.width, storage.height),
                AhbUsage::TransferSource,
            )?
        };
        self.guest_cache.push(CachedGuestAhb { buffer_id, img });
        Ok(self.guest_cache.len() - 1)
    }

    pub(super) fn next_history_slot(&self) -> Option<(usize, i32)> {
        if self.targets.is_none() {
            let cmd = &self.cmd_slots[self.cmd_cursor];
            if cmd.submitted && !matches!(unsafe { self.device.get_fence_status(cmd.fence) }, Ok(true)) {
                return None;
            }
        }
        slot_releases().acquire_for_write(
            self.slot_generation,
            false,
            self.history_cursor,
            self.prev_history_idx,
        )
    }

    pub(super) fn ingest_guest_frame(
        &mut self,
        guest_ahb: *mut AHardwareBuffer,
        buffer_id: u32,
        acquire_fd: i32,
        (curr_idx, sf_release_fd): (usize, i32),
    ) -> Result<(usize, i32), String> {
        let acquire_guard = FdGuard::new(acquire_fd);
        let sf_guard = FdGuard::new(sf_release_fd);
        let (width, height) = self.history_extent.ok_or("history unallocated")?;
        self.history_cursor = (curr_idx + 1) % HISTORY_SLOTS;

        let guest_pos = self.get_or_import_guest(buffer_id, guest_ahb, width, height)?;
        let guest_image = self.guest_cache[guest_pos].img.image;
        let guest_format = self.guest_cache[guest_pos].img.format;
        let dst = &self.history[curr_idx];
        let (dst_image, dst_format) = (dst.image, dst.format);
        if guest_format != dst_format {
            dst.check_blit_from(self.guest_cache[guest_pos].img.features)?;
        }

        let slot_idx = self.cmd_cursor;
        self.cmd_cursor = (self.cmd_cursor + 1) % CMD_SLOTS;
        unsafe {
            self.cmd_slots[slot_idx].wait_and_reset(
                &self.device,
                self.timestamp_period_ns,
                &mut self.last_profile_log,
            )?
        };

        let cmd = self.cmd_slots[slot_idx].cmd;
        if let Some(t) = self.targets.as_mut() {
            for owner in &mut t.pyr_owner_history_idx {
                if *owner == Some(curr_idx) {
                    *owner = None;
                }
            }
        }

        unsafe {
            self.device
                .begin_command_buffer(
                    cmd,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )
                .map_err(|e| format!("begin_command_buffer(ingest): {e:?}"))?;

            self.barrier_img(
                cmd, guest_image,
                vk::ImageLayout::GENERAL, vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::TRANSFER,
                vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_READ,
                vk::QUEUE_FAMILY_FOREIGN_EXT, self.qf,
            );
            self.barrier_img(
                cmd, dst_image,
                vk::ImageLayout::UNDEFINED, vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::TRANSFER,
                vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE,
                vk::QUEUE_FAMILY_IGNORED, vk::QUEUE_FAMILY_IGNORED,
            );
            self.copy_or_blit_same_extent(cmd, guest_image, guest_format, dst_image, dst_format, width, height);
            self.barrier_img(
                cmd, guest_image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL, vk::ImageLayout::GENERAL,
                vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                vk::AccessFlags::TRANSFER_READ, vk::AccessFlags::empty(),
                self.qf, vk::QUEUE_FAMILY_FOREIGN_EXT,
            );
            if self.targets.is_some() {
                // Frame generation still needs to sample this history image.
                self.barrier_img(
                    cmd, dst_image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::SHADER_READ | vk::AccessFlags::MEMORY_READ,
                    vk::QUEUE_FAMILY_IGNORED, vk::QUEUE_FAMILY_IGNORED,
                );
            } else {
                // The next consumer is SurfaceFlinger, not a compute shader.
                self.barrier_img(
                    cmd, dst_image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::ImageLayout::GENERAL,
                    vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                    vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::empty(),
                    self.qf, vk::QUEUE_FAMILY_FOREIGN_EXT,
                );
            }
            let export_sem = self.submit_slot(
                slot_idx,
                "ingest",
                [
                    (acquire_guard, vk::PipelineStageFlags::TRANSFER),
                    (sf_guard, vk::PipelineStageFlags::TRANSFER),
                ],
            )?;
            let fence = self.cmd_slots[slot_idx].fence;
            let copy_fence = self.export_signal_fd(export_sem)?;
            if buffer_id == 0 && self.device.wait_for_fences(&[fence], true, 50_000_000).is_ok() {
                self.guest_cache.remove(guest_pos);
            }
            Ok((curr_idx, copy_fence))
        }
    }

    unsafe fn record_build_pyramid(
        &self,
        cmd: vk::CommandBuffer,
        ds_pool: vk::DescriptorPool,
        src_view: vk::ImageView,
        pyr: &[GpuImage; PYR_LEVELS],
        level_sizes: &[(u32, u32); PYR_LEVELS],
    ) -> Result<(), String> {
        unsafe {
            self.compute_barrier(cmd, &[compute_write(pyr[0].image), compute_write(pyr[1].image)]);
            let pc_init = PyrInitPc {
                dst0_w: level_sizes[0].0,
                dst0_h: level_sizes[0].1,
                dst1_w: level_sizes[1].0,
                dst1_h: level_sizes[1].1,
            };
            self.dispatch_pass(
                cmd, ds_pool, &self.pass_pyr_init,
                &[(0, src_view)],
                &[(1, pyr[0].view), (2, pyr[1].view)],
                None,
                &pc_init,
                level_sizes[0].0.div_ceil(16),
                level_sizes[0].1.div_ceil(16),
            )?;
            self.compute_barrier(cmd, &[
                compute_read(pyr[0].image),
                compute_read(pyr[1].image),
                compute_write(pyr[2].image),
            ]);

            for lv in 2..PYR_LEVELS {
                let (w, h) = level_sizes[lv];
                let pc = PyrDownPc { dst_w: w, dst_h: h, inv_w: 1.0 / (w as f32), inv_h: 1.0 / (h as f32) };
                self.dispatch_pass(
                    cmd, ds_pool, &self.pass_pyr_down,
                    &[(0, pyr[lv - 1].view)],
                    &[(1, pyr[lv].view)],
                    None,
                    &pc,
                    w.div_ceil(16),
                    h.div_ceil(16),
                )?;
                if lv + 1 < PYR_LEVELS {
                    self.compute_barrier(cmd, &[
                        compute_read(pyr[lv].image),
                        compute_write(pyr[lv + 1].image),
                    ]);
                } else {
                    self.compute_barrier(cmd, &[compute_read(pyr[lv].image)]);
                }
            }
        }
        Ok(())
    }

    unsafe fn record_project_and_synth(
        &self,
        cmd: vk::CommandBuffer,
        ds_pool: vk::DescriptorPool,
        qp: vk::QueryPool,
        t: &Targets,
        prev_idx: usize,
        curr_idx: usize,
        prev_pyr_slot: usize,
        curr_pyr_slot: usize,
        synth_slot: usize,
        alpha: f32,
    ) -> Result<(), String> {
        let (l0w, l0h) = t.level_sizes[0];
        unsafe {
            self.compute_barrier(cmd, &[compute_write(t.flow_proj.image)]);
            let pc_proj = FlowProjectPc {
                w: l0w, h: l0h, inv_w: 1.0 / (l0w as f32), inv_h: 1.0 / (l0h as f32), alpha, _pad: 0.0,
            };
            self.dispatch_pass(
                cmd, ds_pool, &self.pass_flow_project,
                &[
                    (0, t.flow_filt_fwd[0].view),
                    (1, t.flow_filt_bwd[0].view),
                    (2, t.flow_meta.view),
                    (3, t.pyr[prev_pyr_slot][0].view),
                    (4, t.pyr[curr_pyr_slot][0].view),
                ],
                &[(5, t.flow_proj.view)],
                Some((6, self.sc_buf)),
                &pc_proj,
                l0w.div_ceil(8),
                l0h.div_ceil(8),
            )?;
            self.write_ts(cmd, qp, 7);

            let dst_ahb = &t.synth[synth_slot];
            let (out_image, out_view, direct_write) = if dst_ahb.supports_storage_rgba8 {
                (dst_ahb.image, dst_ahb.view, true)
            } else {
                let stage = t.synth_stage.as_ref().ok_or("missing synth_stage")?;
                (stage.image, stage.view, false)
            };

            self.compute_barrier(cmd, &[compute_read(t.flow_proj.image), compute_write(out_image)]);
            let pc_synth = SynthPc {
                w: t.width, h: t.height, inv_w: 1.0 / (t.width as f32), inv_h: 1.0 / (t.height as f32), alpha, flags: 0,
            };
            self.dispatch_pass(
                cmd, ds_pool, &self.pass_synth,
                &[
                    (0, self.history[prev_idx].view),
                    (1, self.history[curr_idx].view),
                    (2, t.flow_proj.view),
                    (3, t.flow_meta.view),
                ],
                &[(5, out_view)],
                Some((4, self.sc_buf)),
                &pc_synth,
                t.width.div_ceil(8),
                t.height.div_ceil(8),
            )?;
            self.write_ts(cmd, qp, 8);

            if direct_write {
                self.barrier_img(
                    cmd, dst_ahb.image,
                    vk::ImageLayout::GENERAL, vk::ImageLayout::GENERAL,
                    vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                    vk::AccessFlags::SHADER_WRITE, vk::AccessFlags::empty(),
                    self.qf, vk::QUEUE_FAMILY_FOREIGN_EXT,
                );
            } else {
                self.barrier_img(
                    cmd, out_image,
                    vk::ImageLayout::GENERAL, vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::TRANSFER,
                    vk::AccessFlags::SHADER_WRITE, vk::AccessFlags::TRANSFER_READ,
                    vk::QUEUE_FAMILY_IGNORED, vk::QUEUE_FAMILY_IGNORED,
                );
                self.barrier_img(
                    cmd, dst_ahb.image,
                    vk::ImageLayout::UNDEFINED, vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::TRANSFER,
                    vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE,
                    vk::QUEUE_FAMILY_IGNORED, vk::QUEUE_FAMILY_IGNORED,
                );
                self.copy_or_blit_same_extent(
                    cmd, out_image, vk::Format::R8G8B8A8_UNORM, dst_ahb.image, dst_ahb.format, t.width, t.height,
                );
                self.barrier_img(
                    cmd, dst_ahb.image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::ImageLayout::GENERAL,
                    vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                    vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::empty(),
                    self.qf, vk::QUEUE_FAMILY_FOREIGN_EXT,
                );
            }
        }
        Ok(())
    }

    pub(super) fn compute_flow_and_first_synth(
        &mut self,
        prev_idx: usize,
        curr_idx: usize,
        alpha0: f32,
        ingest_wait_fd: i32,
    ) -> Result<(usize, *mut AHardwareBuffer, i32), String> {
        let ingest_guard = FdGuard::new(ingest_wait_fd);
        let (synth_slot, sf_release_fd) =
            slot_releases().acquire_for_write(self.slot_generation, true, self.synth_cursor, None)
                .ok_or("all synthetic buffers still on display")?;
        let sf_guard = FdGuard::new(sf_release_fd);
        self.synth_cursor = (synth_slot + 1) % SYNTH_SLOTS;

        let slot_idx = self.cmd_cursor;
        self.cmd_cursor = (self.cmd_cursor + 1) % CMD_SLOTS;
        unsafe {
            self.cmd_slots[slot_idx].wait_and_reset(
                &self.device,
                self.timestamp_period_ns,
                &mut self.last_profile_log,
            )?
        };

        let cmd = self.cmd_slots[slot_idx].cmd;
        let ds_pool = self.cmd_slots[slot_idx].ds_pool;
        let qp = self.cmd_slots[slot_idx].query_pool;
        self.frame_seq = self.frame_seq.wrapping_add(1).max(1);
        let frame_seq = self.frame_seq;

        let t = self.targets.as_ref().ok_or("targets unallocated")?;
        let (prev_pyr_slot, need_build_prev) = if t.pyr_owner_history_idx[0] == Some(prev_idx) {
            (0usize, false)
        } else if t.pyr_owner_history_idx[1] == Some(prev_idx) {
            (1usize, false)
        } else {
            (0usize, true)
        };
        let curr_pyr_slot = 1 - prev_pyr_slot;
        let hud_prev_slot = t.hud_persist_cursor;
        let hud_next_slot = 1 - hud_prev_slot;
        let use_temporal = t.temporal_flow_valid;
        let hud_persist_init = !t.hud_persist_valid;
        let synth_ahb = t.synth[synth_slot].ahb.as_ptr();

        unsafe {
            self.device
                .begin_command_buffer(
                    cmd,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )
                .map_err(|e| format!("begin_command_buffer(flow): {e:?}"))?;
            if qp != vk::QueryPool::null() {
                self.device.cmd_reset_query_pool(cmd, qp, 0, PROFILE_TS_COUNT);
                self.write_ts(cmd, qp, 0);
            }

            if hud_persist_init {
                self.barrier_img(
                    cmd, t.hud_persist[hud_prev_slot].image,
                    vk::ImageLayout::UNDEFINED, vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::TRANSFER,
                    vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE,
                    vk::QUEUE_FAMILY_IGNORED, vk::QUEUE_FAMILY_IGNORED,
                );
                let zero = vk::ClearColorValue { float32: [0.0; 4] };
                self.device.cmd_clear_color_image(
                    cmd, t.hud_persist[hud_prev_slot].image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL, &zero, &[COLOR_SUBRESOURCE],
                );
                self.barrier_img(
                    cmd, t.hud_persist[hud_prev_slot].image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::SHADER_READ,
                    vk::QUEUE_FAMILY_IGNORED, vk::QUEUE_FAMILY_IGNORED,
                );
            }

            // Stage 1: Cached 5-level Luma + Structure Pyramid (`prev` reused from prior frame).
            if need_build_prev {
                self.record_build_pyramid(cmd, ds_pool, self.history[prev_idx].view, &t.pyr[prev_pyr_slot], &t.level_sizes)?;
            }
            self.record_build_pyramid(cmd, ds_pool, self.history[curr_idx].view, &t.pyr[curr_pyr_slot], &t.level_sizes)?;
            self.write_ts(cmd, qp, 1);

            // Detect scene cuts using the coarsest pyramid level.
            {
                let (l4w, l4h) = t.level_sizes[PYR_LEVELS - 1];
                let pc_sc = SceneCutPc { l4_w: l4w, l4_h: l4h, frame_seq, _pad: 0 };
                self.dispatch_pass(
                    cmd, ds_pool, &self.pass_scene_cut,
                    &[
                        (0, t.pyr[prev_pyr_slot][PYR_LEVELS - 1].view),
                        (1, t.pyr[curr_pyr_slot][PYR_LEVELS - 1].view),
                    ],
                    &[],
                    Some((2, self.sc_buf)),
                    &pc_sc,
                    1, 1,
                )?;
                let buf_bar = vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(self.sc_buf)
                    .offset(0)
                    .size(vk::WHOLE_SIZE);
                self.device.cmd_pipeline_barrier(
                    cmd, vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(), &[], std::slice::from_ref(&buf_bar), &[],
                );
            }
            self.write_ts(cmd, qp, 2);

            // Filter each flow level before the next finer pass samples it.
            for lv in (0..PYR_LEVELS).rev() {
                let (w, h) = t.level_sizes[lv];
                let is_coarsest = lv == PYR_LEVELS - 1;
                let (cw, ch) = if is_coarsest { (w, h) } else { t.level_sizes[lv + 1] };
                let flags = u32::from(!is_coarsest)
                    | (u32::from(use_temporal && lv <= 1) << 1)
                    | (u32::from(is_coarsest) << 2)
                    | (u32::from(lv >= PYR_LEVELS - 2) << 3)
                    | (u32::from(lv == 0) << 4);
                let pc_est = FlowEstPc {
                    w, h, inv_w: 1.0 / (w as f32), inv_h: 1.0 / (h as f32),
                    inv_coarse_w: 1.0 / (cw as f32), inv_coarse_h: 1.0 / (ch as f32),
                    flags, temp_scale: 1.0f32 / ((1u32 << lv) as f32),
                };
                let (gx, gy) = (w.div_ceil(8), h.div_ceil(8));

                if is_coarsest {
                    self.compute_barrier(cmd, &[
                        compute_write(t.flow_raw_fwd[lv].image),
                        compute_write(t.flow_raw_bwd[lv].image),
                    ]);
                }

                let coarse_fwd = if is_coarsest { t.pyr[prev_pyr_slot][lv].view } else { t.flow_filt_fwd[lv + 1].view };
                let coarse_bwd = if is_coarsest { t.pyr[curr_pyr_slot][lv].view } else { t.flow_filt_bwd[lv + 1].view };
                let temp_fwd = if use_temporal { t.flow_temp_fwd.view } else { t.pyr[prev_pyr_slot][lv].view };
                let temp_bwd = if use_temporal { t.flow_temp_bwd.view } else { t.pyr[curr_pyr_slot][lv].view };

                self.dispatch_pass(
                    cmd, ds_pool, &self.pass_flow_est,
                    &[
                        (0, t.pyr[prev_pyr_slot][lv].view),
                        (1, t.pyr[curr_pyr_slot][lv].view),
                        (2, coarse_fwd),
                        (3, temp_fwd),
                    ],
                    &[(4, t.flow_raw_fwd[lv].view)],
                    None, &pc_est, gx, gy,
                )?;
                self.dispatch_pass(
                    cmd, ds_pool, &self.pass_flow_est,
                    &[
                        (0, t.pyr[curr_pyr_slot][lv].view),
                        (1, t.pyr[prev_pyr_slot][lv].view),
                        (2, coarse_bwd),
                        (3, temp_bwd),
                    ],
                    &[(4, t.flow_raw_bwd[lv].view)],
                    None, &pc_est, gx, gy,
                )?;
                if lv == 0 {
                    self.write_ts(cmd, qp, 4);
                }

                self.compute_barrier(cmd, &[
                    compute_read(t.flow_raw_fwd[lv].image),
                    compute_read(t.flow_raw_bwd[lv].image),
                    compute_write(t.flow_filt_fwd[lv].image),
                    compute_write(t.flow_filt_bwd[lv].image),
                ]);

                let pc_flt = SizeInvPc { w, h, inv_w: 1.0 / (w as f32), inv_h: 1.0 / (h as f32) };
                self.dispatch_pass(
                    cmd, ds_pool, &self.pass_flow_filter,
                    &[(0, t.flow_raw_fwd[lv].view), (1, t.pyr[prev_pyr_slot][lv].view)],
                    &[(2, t.flow_filt_fwd[lv].view)],
                    None, &pc_flt, gx, gy,
                )?;
                self.dispatch_pass(
                    cmd, ds_pool, &self.pass_flow_filter,
                    &[(0, t.flow_raw_bwd[lv].view), (1, t.pyr[curr_pyr_slot][lv].view)],
                    &[(2, t.flow_filt_bwd[lv].view)],
                    None, &pc_flt, gx, gy,
                )?;

                if lv > 0 {
                    self.compute_barrier(cmd, &[
                        compute_read(t.flow_filt_fwd[lv].image),
                        compute_read(t.flow_filt_bwd[lv].image),
                        compute_write(t.flow_raw_fwd[lv - 1].image),
                        compute_write(t.flow_raw_bwd[lv - 1].image),
                    ]);
                    if lv == 1 {
                        self.write_ts(cmd, qp, 3);
                    }
                } else {
                    self.write_ts(cmd, qp, 5);
                    self.compute_barrier(cmd, &[
                        compute_read(t.flow_filt_fwd[0].image),
                        compute_read(t.flow_filt_bwd[0].image),
                        compute_write(t.flow_meta.image),
                        compute_write(t.hud_persist[hud_next_slot].image),
                    ]);
                }
            }

            // Stage 4: Forward-Backward Occlusion + Multi-Frame Persistent Decoupled HUD Mask.
            {
                let (l0w, l0h) = t.level_sizes[0];
                let pc_occ = SizeInvPc { w: l0w, h: l0h, inv_w: 1.0 / (l0w as f32), inv_h: 1.0 / (l0h as f32) };
                self.dispatch_pass(
                    cmd, ds_pool, &self.pass_occ_hud,
                    &[
                        (0, t.flow_filt_fwd[0].view),
                        (1, t.flow_filt_bwd[0].view),
                        (2, t.pyr[prev_pyr_slot][0].view),
                        (3, t.pyr[curr_pyr_slot][0].view),
                        (4, t.hud_persist[hud_prev_slot].view),
                    ],
                    &[(6, t.flow_meta.view), (7, t.hud_persist[hud_next_slot].view)],
                    Some((5, self.sc_buf)),
                    &pc_occ,
                    l0w.div_ceil(8),
                    l0h.div_ceil(8),
                )?;
                self.write_ts(cmd, qp, 6);
                self.compute_barrier(cmd, &[
                    compute_read(t.flow_meta.image),
                    compute_read(t.hud_persist[hud_next_slot].image),
                ]);
            }

            // Stages 5 & 6: Midpoint Flow Projection + Clamped Catmull-Rom Synthesis (`alpha0`).
            self.record_project_and_synth(
                cmd, ds_pool, qp, t, prev_idx, curr_idx, prev_pyr_slot, curr_pyr_slot, synth_slot, alpha0,
            )?;

            // Snapshot L0 filtered flows into temporal prediction buffers for next frame (batched).
            let (l0w, l0h) = t.level_sizes[0];
            let region = vk::ImageCopy::default()
                .src_subresource(COLOR_LAYERS)
                .dst_subresource(COLOR_LAYERS)
                .extent(vk::Extent3D { width: l0w, height: l0h, depth: 1 });
            let pre_copy_bars = [
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_READ)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(t.flow_filt_fwd[0].image)
                    .subresource_range(COLOR_SUBRESOURCE),
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_READ)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(t.flow_filt_bwd[0].image)
                    .subresource_range(COLOR_SUBRESOURCE),
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_READ)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(t.flow_temp_fwd.image)
                    .subresource_range(COLOR_SUBRESOURCE),
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_READ)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(t.flow_temp_bwd.image)
                    .subresource_range(COLOR_SUBRESOURCE),
            ];
            self.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &pre_copy_bars,
            );
            self.device.cmd_copy_image(
                cmd, t.flow_filt_fwd[0].image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                t.flow_temp_fwd.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, std::slice::from_ref(&region),
            );
            self.device.cmd_copy_image(
                cmd, t.flow_filt_bwd[0].image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                t.flow_temp_bwd.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, std::slice::from_ref(&region),
            );
            let post_copy_bars = [
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)
                    .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(t.flow_filt_fwd[0].image)
                    .subresource_range(COLOR_SUBRESOURCE),
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)
                    .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(t.flow_filt_bwd[0].image)
                    .subresource_range(COLOR_SUBRESOURCE),
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)
                    .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(t.flow_temp_fwd.image)
                    .subresource_range(COLOR_SUBRESOURCE),
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)
                    .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(t.flow_temp_bwd.image)
                    .subresource_range(COLOR_SUBRESOURCE),
            ];
            self.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &post_copy_bars,
            );
            if qp != vk::QueryPool::null() {
                self.device.cmd_write_timestamp(cmd, vk::PipelineStageFlags::TRANSFER, qp, 9);
            }

            let export_sem = self.submit_slot(
                slot_idx,
                "flow",
                [
                    (ingest_guard, vk::PipelineStageFlags::COMPUTE_SHADER),
                    (
                        sf_guard,
                        vk::PipelineStageFlags::COMPUTE_SHADER | vk::PipelineStageFlags::TRANSFER,
                    ),
                ],
            )?;
            self.cmd_slots[slot_idx].has_profile = qp != vk::QueryPool::null();
            self.scene_cut_writer = Some(slot_idx);

            let t = self.targets.as_mut().unwrap();
            t.pyr_owner_history_idx[prev_pyr_slot] = Some(prev_idx);
            t.pyr_owner_history_idx[curr_pyr_slot] = Some(curr_idx);
            t.hud_persist_cursor = hud_next_slot;
            t.hud_persist_valid = true;
            t.temporal_flow_valid = true;

            let synth_fence = self.export_signal_fd(export_sem)?;
            Ok((synth_slot, synth_ahb, synth_fence))
        }
    }

    pub(super) fn synthesize_extra_frame(
        &mut self,
        prev_idx: usize,
        curr_idx: usize,
        alpha: f32,
        flow_ready_fd: i32,
    ) -> Result<(usize, *mut AHardwareBuffer, i32), String> {
        let ready_guard = FdGuard::new(flow_ready_fd);
        let (synth_slot, sf_release_fd) =
            slot_releases().acquire_for_write(self.slot_generation, true, self.synth_cursor, None)
                .ok_or("all synthetic buffers still on display")?;
        let sf_guard = FdGuard::new(sf_release_fd);
        self.synth_cursor = (synth_slot + 1) % SYNTH_SLOTS;

        let slot_idx = self.cmd_cursor;
        self.cmd_cursor = (self.cmd_cursor + 1) % CMD_SLOTS;
        unsafe {
            self.cmd_slots[slot_idx].wait_and_reset(
                &self.device,
                self.timestamp_period_ns,
                &mut self.last_profile_log,
            )?
        };

        let cmd = self.cmd_slots[slot_idx].cmd;
        let ds_pool = self.cmd_slots[slot_idx].ds_pool;
        let t = self.targets.as_ref().ok_or("targets unallocated")?;
        let synth_ahb = t.synth[synth_slot].ahb.as_ptr();
        let prev_pyr_slot = if t.pyr_owner_history_idx[0] == Some(prev_idx) { 0 } else { 1 };
        let curr_pyr_slot = 1 - prev_pyr_slot;

        unsafe {
            self.device
                .begin_command_buffer(
                    cmd,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )
                .map_err(|e| format!("begin_command_buffer(extra_synth): {e:?}"))?;
            self.record_project_and_synth(
                cmd, ds_pool, vk::QueryPool::null(), t, prev_idx, curr_idx, prev_pyr_slot, curr_pyr_slot, synth_slot, alpha,
            )?;
            let export_sem = self.submit_slot(
                slot_idx,
                "extra_synth",
                [
                    (ready_guard, vk::PipelineStageFlags::COMPUTE_SHADER),
                    (
                        sf_guard,
                        vk::PipelineStageFlags::COMPUTE_SHADER | vk::PipelineStageFlags::TRANSFER,
                    ),
                ],
            )?;
            let synth_fence = self.export_signal_fd(export_sem)?;
            Ok((synth_slot, synth_ahb, synth_fence))
        }
    }
}

impl Drop for VulkanPipeline {
    fn drop(&mut self) {
        self.destroy_targets();
        unsafe {
            let _ = self.device.device_wait_idle();
            for slot in &self.cmd_slots {
                slot.destroy(&self.device, self.cmd_pool);
            }
            self.device.unmap_memory(self.sc_mem);
            self.device.destroy_buffer(self.sc_buf, None);
            self.device.free_memory(self.sc_mem, None);
            self.pass_pyr_init.destroy(&self.device);
            self.pass_pyr_down.destroy(&self.device);
            self.pass_scene_cut.destroy(&self.device);
            self.pass_flow_est.destroy(&self.device);
            self.pass_flow_filter.destroy(&self.device);
            self.pass_occ_hud.destroy(&self.device);
            self.pass_flow_project.destroy(&self.device);
            self.pass_synth.destroy(&self.device);
            self.device.destroy_sampler(self.sampler_linear, None);
            self.device.destroy_command_pool(self.cmd_pool, None);
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires Vulkan AHB imports, foreign queues and sync files"]
fn padded_guest_copy_preserves_storage_and_reuses_import() {
    use super::ahb_gpu_host;
    use crate::sync_file::{FenceStatus, fence_status};

    let mut pipe = VulkanPipeline::new().unwrap();
    let api = pipe.ahb_fns;
    let (raw, desc) = unsafe {
        api.allocate_guest_scanout_format(1280, 700, AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM)
    }.unwrap();
    let guest = unsafe { api.take_owned(raw) };
    unsafe { ahb_gpu_host::clear_ahb(guest.as_ptr(), 1280, 700, desc.usage, 0) }.unwrap();
    ahb_gpu_host::shutdown();

    pipe.prepare_copy(1280, 698).unwrap();
    assert!(pipe.get_or_import_guest(5, guest.as_ptr(), 1280, 701).is_err());
    for _ in 0..2 {
        let slot = pipe.next_history_slot().unwrap();
        let (idx, fd) = pipe.ingest_guest_frame(guest.as_ptr(), 5, -1, slot).unwrap();
        let ready = FdGuard::new(fd);
        unsafe { pipe.device.queue_wait_idle(pipe.queue) }.unwrap();
        if ready.0 >= 0 {
            assert_eq!(fence_status(ready.0), FenceStatus::Signaled);
        }
        assert_eq!(pipe.history[idx].size, (1280, 698));
        assert_eq!(pipe.history[idx].view, vk::ImageView::null());
        assert_eq!(pipe.guest_cache.len(), 1);
        assert_eq!(pipe.guest_cache[0].img.size, (1280, 700));
        assert_eq!(pipe.guest_cache[0].img.view, vk::ImageView::null());
    }
    pipe.ensure_targets(1280, 698).unwrap();
    assert!(pipe.guest_cache.is_empty());
    assert!(pipe.history.iter().all(|img| img.view != vk::ImageView::null()));
}
