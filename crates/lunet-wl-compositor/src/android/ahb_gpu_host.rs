//! Fill an allocator-backed image on the Android Vulkan queue for the
//! SurfaceControl color probe. The guest renderer does not use this queue.

use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use ash::vk;
use ash::{Device, Entry, Instance};

use super::ahb::{AhbFns, AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER, AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE};
use super::log;
use super::vk_ahb::{AhbImporter, AhbUsage, COLOR_SUBRESOURCE};

struct Gpu {
    _entry: Entry,
    instance: Instance,
    device: Device,
    importer: Arc<AhbImporter>,
    queue: vk::Queue,
    qf: u32,
    cmd_pool: vk::CommandPool,
}

static GPU: Mutex<Option<Result<Gpu, String>>> = Mutex::new(None);

const DEV_EXTS: &[&std::ffi::CStr] = &[
    vk::EXT_QUEUE_FAMILY_FOREIGN_NAME,
    vk::ANDROID_EXTERNAL_MEMORY_ANDROID_HARDWARE_BUFFER_NAME,
];

fn gpu_color(frame: u64) -> [f32; 4] {
    // Hold each color ~800ms so screenshots can observe blue then magenta.
    // Distinct from CPU bars (red/green/blue thirds) and from near-white (~0.95+).
    let tick = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() / 800)
        .unwrap_or(u128::from(frame));
    if tick % 2 == 0 {
        [0.04, 0.16, 0.86, 1.0]
    } else {
        [0.86, 0.08, 0.62, 1.0]
    }
}

unsafe fn init_gpu() -> Result<Gpu, String> {
    let entry = unsafe { Entry::load() }.map_err(|e| format!("load libvulkan: {e}"))?;
    let app = vk::ApplicationInfo::default()
        .application_name(c"lunet-ahb-gpu-host")
        .application_version(0)
        .api_version(vk::API_VERSION_1_1);
    let info = vk::InstanceCreateInfo::default().application_info(&app);
    let instance = unsafe { entry.create_instance(&info, None) }
        .map_err(|e| format!("vkCreateInstance: {e:?}"))?;

    let built = (|| -> Result<_, String> {
        let physicals = unsafe { instance.enumerate_physical_devices() }
            .map_err(|e| format!("enumerate_physical_devices: {e:?}"))?;
        let (physical, qf) = physicals.into_iter().find_map(|physical| {
            let props = unsafe { instance.get_physical_device_properties(physical) };
            if props.api_version < vk::API_VERSION_1_1 {
                return None;
            }
            let extensions = unsafe { instance.enumerate_device_extension_properties(physical) }.ok()?;
            if !DEV_EXTS.iter().all(|ext| extensions.iter().any(|e| {
                e.extension_name_as_c_str().ok() == Some(*ext)
            })) {
                return None;
            }
            let queues = unsafe { instance.get_physical_device_queue_family_properties(physical) };
            let qf = queues.iter().position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS))?;
            Some((physical, qf as u32))
        }).ok_or("no Vulkan 1.1 graphics queue with AHB import and foreign ownership")?;
        let prio = [1.0f32];
        let qinfo = vk::DeviceQueueCreateInfo::default()
            .queue_family_index(qf)
            .queue_priorities(&prio);
        let ext_ptrs: Vec<*const std::ffi::c_char> = DEV_EXTS.iter().map(|e| e.as_ptr()).collect();
        let dinfo = vk::DeviceCreateInfo::default()
            .queue_create_infos(std::slice::from_ref(&qinfo))
            .enabled_extension_names(&ext_ptrs);
        let device = unsafe { instance.create_device(physical, &dinfo, None) }
            .map_err(|e| format!("vkCreateDevice: {e:?}"))?;
        let queue = unsafe { device.get_device_queue(qf, 0) };
        let pool_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(qf)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        let cmd_pool = match unsafe { device.create_command_pool(&pool_info, None) } {
            Ok(p) => p,
            Err(e) => {
                unsafe { device.destroy_device(None) };
                return Err(format!("vkCreateCommandPool: {e:?}"));
            }
        };
        let importer = unsafe { AhbImporter::new(&instance, physical, &device) };
        Ok((device, importer, queue, qf, cmd_pool))
    })();

    match built {
        Ok((device, importer, queue, qf, cmd_pool)) => Ok(Gpu {
            _entry: entry,
            instance,
            device,
            importer,
            queue,
            qf,
            cmd_pool,
        }),
        Err(e) => {
            unsafe { instance.destroy_instance(None) };
            Err(e)
        }
    }
}

fn gpu() -> Result<std::sync::MutexGuard<'static, Option<Result<Gpu, String>>>, String> {
    let mut g = GPU.lock().map_err(|_| "ahb-gpu-host lock poisoned".to_string())?;
    if g.is_none() {
        *g = Some(unsafe { init_gpu() });
    }
    Ok(g)
}

/// Drop the cached host Vulkan device. Safe to call from session stop / generation retire.
pub fn shutdown() {
    let Ok(mut g) = GPU.lock() else {
        return;
    };
    if let Some(Ok(gpu)) = g.take() {
        unsafe {
            gpu.device.destroy_command_pool(gpu.cmd_pool, None);
            gpu.device.destroy_device(None);
            gpu.instance.destroy_instance(None);
        }
        log::info("ahb-gpu-host: vulkan device destroyed (session stop / generation retire)");
    }
}

/// Clear a scanout allocation and return -1 after the queue finishes.
///
/// # Safety
/// `ahb` and its size/usage must belong to a live, writable pool slot.
pub(super) unsafe fn clear_ahb(
    ahb: *mut c_void,
    width: u32,
    height: u32,
    usage: u64,
    frame: u64,
) -> Result<i32, String> {
    if ahb.is_null() || width == 0 || height == 0 {
        return Err("empty scanout buffer".into());
    }
    let required = AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER | AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE;
    if usage & required != required || usage & crate::ahb_direct_contract::CPU_WRITE_MASK != 0 {
        return Err(format!("invalid GPU probe usage {usage:#x}"));
    }
    let mut guard = gpu()?;
    let gpu = match guard.as_mut() {
        Some(Ok(g)) => g,
        Some(Err(e)) => return Err(e.clone()),
        None => return Err("ahb-gpu-host: gpu slot empty".into()),
    };
    let fns = AhbFns::load().ok_or("AHB API unavailable")?;
    let binding = unsafe {
        gpu.importer.import(fns.retain(ahb), (width, height), AhbUsage::TransferDestination)
    }?;
    let image = binding.image;
    let alloc_cmd = vk::CommandBufferAllocateInfo::default()
        .command_pool(gpu.cmd_pool)
        .level(vk::CommandBufferLevel::PRIMARY)
        .command_buffer_count(1);
    let cmd = unsafe { gpu.device.allocate_command_buffers(&alloc_cmd) }
        .map_err(|e| format!("vkAllocateCommandBuffers: {e:?}"))?[0];
    let fence = match unsafe { gpu.device.create_fence(&vk::FenceCreateInfo::default(), None) } {
        Ok(f) => f,
        Err(e) => {
            unsafe { gpu.device.free_command_buffers(gpu.cmd_pool, &[cmd]) };
            return Err(format!("vkCreateFence: {e:?}"));
        }
    };
    let range = COLOR_SUBRESOURCE;
    let to_dst = vk::ImageMemoryBarrier::default()
        .src_access_mask(vk::AccessFlags::empty())
        .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
        .old_layout(vk::ImageLayout::UNDEFINED)
        .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
        .src_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
        .dst_queue_family_index(gpu.qf)
        .image(image)
        .subresource_range(range);
    let to_foreign = vk::ImageMemoryBarrier::default()
        .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
        .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
        .new_layout(vk::ImageLayout::GENERAL)
        .src_queue_family_index(gpu.qf)
        .dst_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
        .image(image)
        .subresource_range(range);
    let color = vk::ClearColorValue {
        float32: gpu_color(frame),
    };
    let begin = vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
    let outcome = (|| {
        unsafe {
            gpu.device
                .begin_command_buffer(cmd, &begin)
                .map_err(|e| format!("vkBeginCommandBuffer: {e:?}"))?;
            gpu.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                std::slice::from_ref(&to_dst),
            );
            gpu.device.cmd_clear_color_image(
                cmd,
                image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &color,
                std::slice::from_ref(&range),
            );
            gpu.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                std::slice::from_ref(&to_foreign),
            );
            gpu.device
                .end_command_buffer(cmd)
                .map_err(|e| format!("vkEndCommandBuffer: {e:?}"))?;
            let submit = vk::SubmitInfo::default().command_buffers(std::slice::from_ref(&cmd));
            gpu.device
                .queue_submit(gpu.queue, std::slice::from_ref(&submit), fence)
                .map_err(|e| format!("vkQueueSubmit: {e:?}"))?;
            gpu.device
                .wait_for_fences(std::slice::from_ref(&fence), true, 2_000_000_000)
                .map_err(|e| {
                    // A timeout does not retire the command buffer or its image.
                    let _ = gpu.device.queue_wait_idle(gpu.queue);
                    format!("vkWaitForFences: {e:?}")
                })?;
        }
        Ok::<(), String>(())
    })();

    unsafe {
        gpu.device.destroy_fence(fence, None);
        gpu.device.free_command_buffers(gpu.cmd_pool, &[cmd]);
    }
    outcome?;
    Ok(-1)
}
