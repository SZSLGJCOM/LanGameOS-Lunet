//! Vulkan presentation on the Android window. Direct guest imports and the
//! host staging buffer both return ownership to the foreign producer after
//! the blit. The per-frame fence completes before a cached image is reused.

use std::ffi::{CStr, c_void};
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ash::khr::{android_surface, external_memory_fd, external_semaphore_fd, surface, swapchain};
use ash::vk;
use ash::{Device, Entry, Instance};
use smithay::backend::allocator::Buffer as _;
use smithay::backend::allocator::dmabuf::{Dmabuf, WeakDmabuf};

use super::ahb::AhbFns;
use super::vk_ahb::{AhbImporter, AhbUsage, AhbVkImage, COLOR_SUBRESOURCE};
use super::vk_import_probe::{ImportedDmaBufImage, import_guest_dmabuf_image};
use super::vk_sync;
use crate::server::FrameRead;

enum Source {
    Guest {
        loader: external_memory_fd::Device,
        images: Vec<(WeakDmabuf, ImportedDmaBufImage)>,
    },
    Staging {
        ahb: AhbFns,
        importer: Arc<AhbImporter>,
        slot: Option<AhbVkImage>,
    },
}

unsafe fn destroy_import(device: &Device, imported: ImportedDmaBufImage) {
    unsafe {
        device.destroy_image(imported.image, None);
        device.free_memory(imported.memory, None);
    }
}

struct WindowSurface {
    _entry: Entry,
    instance: Instance,
    surface_loader: surface::Instance,
    surface: vk::SurfaceKHR,
}

impl Drop for WindowSurface {
    fn drop(&mut self) {
        unsafe {
            self.surface_loader.destroy_surface(self.surface, None);
            self.instance.destroy_instance(None);
        }
    }
}

pub struct VkGpuPresenter {
    window: WindowSurface,
    physical: vk::PhysicalDevice,
    device: Device,
    swapchain_loader: swapchain::Device,
    source: Source,
    queue: vk::Queue,
    swapchain: vk::SwapchainKHR,
    swap_images: Vec<vk::Image>,
    swap_extent: vk::Extent2D,
    cmd_pool: vk::CommandPool,
    cmd: vk::CommandBuffer,
    acquired: vk::Semaphore,
    // Presentation may still wait on a signal after the submit fence completes.
    // Only reacquisition of this swapchain image permits reusing its signal.
    present_ready: Vec<vk::Semaphore>,
    release: Option<(external_semaphore_fd::Device, vk::Semaphore)>,
    done_fence: vk::Fence,
    pending: bool,
    queue_family: u32,
}

// SAFETY: constructed, used and dropped on the present thread only.
unsafe impl Send for VkGpuPresenter {}

/// Releases partially built objects if the window or driver rejects the swapchain.
impl VkGpuPresenter {
    /// Select an import mode supported by the device and the requested Surface.
    ///
    /// # Safety
    /// The caller must retain the native window until this presenter is dropped.
    pub unsafe fn try_new(window: *mut c_void, prefer_guest_dmabuf: bool) -> Result<Self, String> {
        if window.is_null() {
            return Err("null ANativeWindow".into());
        }
        if crate::vk_dmabuf_gpu_import::vk_dmabuf_gpu_import_force_fail() {
            return Err("Vulkan import failure requested by the session".into());
        }
        let entry = unsafe { Entry::load() }.map_err(|e| format!("load libvulkan: {e}"))?;
        let app = vk::ApplicationInfo::default()
            .application_name(c"lunet-present")
            .application_version(0)
            .api_version(vk::API_VERSION_1_1);
        let inst_exts = [surface::NAME.as_ptr(), android_surface::NAME.as_ptr()];
        let info = vk::InstanceCreateInfo::default()
            .application_info(&app)
            .enabled_extension_names(&inst_exts);
        let instance = unsafe { entry.create_instance(&info, None) }
            .map_err(|e| format!("vkCreateInstance: {e:?}"))?;
        let surface_loader = surface::Instance::new(&entry, &instance);
        let android_loader = android_surface::Instance::new(&entry, &instance);
        let create = vk::AndroidSurfaceCreateInfoKHR::default().window(window.cast());
        let surface = match unsafe { android_loader.create_android_surface(&create, None) } {
            Ok(s) => s,
            Err(e) => {
                unsafe { instance.destroy_instance(None) };
                return Err(format!("vkCreateAndroidSurfaceKHR: {e:?}"));
            }
        };
        let window = WindowSurface {
            _entry: entry,
            instance,
            surface_loader,
            surface,
        };
        let physicals = unsafe { window.instance.enumerate_physical_devices() }
            .map_err(|e| format!("enumerate devices: {e:?}"))?;

        let ahb_name = vk::ANDROID_EXTERNAL_MEMORY_ANDROID_HARDWARE_BUFFER_NAME;
        let mut chosen_ahb = None;
        let mut chosen_dmabuf = None;
        for phys in physicals {
            let props = unsafe { window.instance.get_physical_device_properties(phys) };
            if props.api_version < vk::API_VERSION_1_1 {
                continue;
            }
            let exts = unsafe { window.instance.enumerate_device_extension_properties(phys) }
                .unwrap_or_default();
            let names: Vec<&CStr> = exts
                .iter()
                .filter_map(|e| e.extension_name_as_c_str().ok())
                .collect();
            let queues = unsafe {
                window
                    .instance
                    .get_physical_device_queue_family_properties(phys)
            };
            let mut qf = None;
            for (i, q) in queues.iter().enumerate() {
                let i = i as u32;
                if !q.queue_flags.contains(vk::QueueFlags::GRAPHICS) {
                    continue;
                }
                let present = unsafe {
                    window
                        .surface_loader
                        .get_physical_device_surface_support(phys, i, surface)
                        .unwrap_or(false)
                };
                if present {
                    qf = Some(i);
                    break;
                }
            }
            let Some(queue_family) = qf else {
                continue;
            };
            if !names.contains(&swapchain::NAME)
                || !names.contains(&vk::EXT_QUEUE_FAMILY_FOREIGN_NAME)
            {
                continue;
            }
            if names.contains(&ahb_name) {
                chosen_ahb.get_or_insert((phys, queue_family, false));
            }
            if names.contains(&vk::KHR_EXTERNAL_MEMORY_FD_NAME)
                && names.contains(&vk::EXT_EXTERNAL_MEMORY_DMA_BUF_NAME)
                && names.contains(&vk::EXT_IMAGE_DRM_FORMAT_MODIFIER_NAME)
                && names.contains(&vk::KHR_IMAGE_FORMAT_LIST_NAME)
            {
                let export = names.contains(&external_semaphore_fd::NAME)
                    && unsafe { vk_sync::can_export(&window.instance, phys) };
                chosen_dmabuf.get_or_insert((phys, queue_family, export));
            }
        }
        let ((physical, queue_family, export), staging) =
            if !prefer_guest_dmabuf && let Some((target, ahb)) = chosen_ahb.zip(AhbFns::load()) {
                (target, Some(ahb))
            } else {
                (
                    chosen_dmabuf.ok_or("no presentation queue with foreign dma-buf import")?,
                    None,
                )
            };
        let prio = [1.0f32];
        let qinfo = vk::DeviceQueueCreateInfo::default()
            .queue_family_index(queue_family)
            .queue_priorities(&prio);
        let mut dev_exts = vec![
            swapchain::NAME.as_ptr(),
            vk::EXT_QUEUE_FAMILY_FOREIGN_NAME.as_ptr(),
        ];
        if staging.is_some() {
            dev_exts.push(ahb_name.as_ptr());
        } else {
            dev_exts.extend([
                vk::KHR_EXTERNAL_MEMORY_FD_NAME.as_ptr(),
                vk::EXT_EXTERNAL_MEMORY_DMA_BUF_NAME.as_ptr(),
                vk::KHR_IMAGE_FORMAT_LIST_NAME.as_ptr(),
                vk::EXT_IMAGE_DRM_FORMAT_MODIFIER_NAME.as_ptr(),
            ]);
        }
        if export {
            dev_exts.push(external_semaphore_fd::NAME.as_ptr());
        }
        let dinfo = vk::DeviceCreateInfo::default()
            .queue_create_infos(std::slice::from_ref(&qinfo))
            .enabled_extension_names(&dev_exts);
        let device = unsafe { window.instance.create_device(physical, &dinfo, None) }
            .map_err(|e| format!("vkCreateDevice: {e:?}"))?;
        let queue = unsafe { device.get_device_queue(queue_family, 0) };
        let swapchain_loader = swapchain::Device::new(&window.instance, &device);
        let source = match staging {
            Some(ahb) => Source::Staging {
                ahb,
                importer: unsafe { AhbImporter::new(&window.instance, physical, &device) },
                slot: None,
            },
            None => Source::Guest {
                loader: external_memory_fd::Device::new(&window.instance, &device),
                images: Vec::new(),
            },
        };

        let mut presenter = Self {
            window,
            physical,
            device,
            swapchain_loader,
            source,
            queue,
            queue_family,
            swapchain: vk::SwapchainKHR::null(),
            swap_images: Vec::new(),
            swap_extent: vk::Extent2D::default(),
            cmd_pool: vk::CommandPool::null(),
            cmd: vk::CommandBuffer::null(),
            acquired: vk::Semaphore::null(),
            present_ready: Vec::new(),
            release: None,
            done_fence: vk::Fence::null(),
            pending: false,
        };
        unsafe { presenter.init_swapchain(export)? };
        Ok(presenter)
    }

    unsafe fn init_swapchain(&mut self, export: bool) -> Result<(), String> {
        let window = &self.window;
        let surface = window.surface;
        let physical = self.physical;
        let device = &self.device;
        let swapchain_loader = &self.swapchain_loader;
        let caps = unsafe {
            window
                .surface_loader
                .get_physical_device_surface_capabilities(physical, surface)
        }
        .map_err(|e| format!("surface caps: {e:?}"))?;
        let formats = unsafe {
            window
                .surface_loader
                .get_physical_device_surface_formats(physical, surface)
        }
        .map_err(|e| format!("surface formats: {e:?}"))?;
        let present_modes = unsafe {
            window
                .surface_loader
                .get_physical_device_surface_present_modes(physical, surface)
        }
        .map_err(|e| format!("present modes: {e:?}"))?;
        if !caps
            .supported_usage_flags
            .contains(vk::ImageUsageFlags::TRANSFER_DST)
        {
            return Err("window does not support Vulkan transfer writes".into());
        }
        let swap_format = formats
            .iter()
            .filter(|f| {
                matches!(
                    f.format,
                    vk::Format::R8G8B8A8_UNORM | vk::Format::B8G8R8A8_UNORM
                )
            })
            .find(|f| {
                let properties = unsafe {
                    window
                        .instance
                        .get_physical_device_format_properties(physical, f.format)
                };
                properties
                    .optimal_tiling_features
                    .contains(vk::FormatFeatureFlags::BLIT_DST)
            })
            .ok_or("no compatible window format for a Vulkan blit")?;
        let present_mode = if present_modes.contains(&vk::PresentModeKHR::MAILBOX) {
            vk::PresentModeKHR::MAILBOX
        } else {
            vk::PresentModeKHR::FIFO
        };
        let mut extent = caps.current_extent;
        if extent.width == u32::MAX {
            extent.width = caps.min_image_extent.width.max(1);
            extent.height = caps.min_image_extent.height.max(1);
        }
        let max_count = if caps.max_image_count == 0 {
            caps.min_image_count + 1
        } else {
            caps.max_image_count
        };
        let image_count = (caps.min_image_count + 1).min(max_count);
        let sc_info = vk::SwapchainCreateInfoKHR::default()
            .surface(surface)
            .min_image_count(image_count)
            .image_format(swap_format.format)
            .image_color_space(swap_format.color_space)
            .image_extent(extent)
            .image_array_layers(1)
            .image_usage(vk::ImageUsageFlags::TRANSFER_DST)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(caps.current_transform)
            .composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE)
            .present_mode(present_mode)
            .clipped(true);
        let swapchain = unsafe { swapchain_loader.create_swapchain(&sc_info, None) }
            .map_err(|e| format!("vkCreateSwapchainKHR: {e:?}"))?;
        self.swapchain = swapchain;
        self.swap_extent = extent;
        self.swap_images = unsafe { swapchain_loader.get_swapchain_images(swapchain) }
            .map_err(|e| format!("get_swapchain_images: {e:?}"))?;

        let pool_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(self.queue_family)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        let cmd_pool = unsafe { device.create_command_pool(&pool_info, None) }
            .map_err(|e| format!("cmd pool: {e:?}"))?;
        self.cmd_pool = cmd_pool;
        let alloc = vk::CommandBufferAllocateInfo::default()
            .command_pool(cmd_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        self.cmd = unsafe { device.allocate_command_buffers(&alloc) }
            .map_err(|e| format!("cmd alloc: {e:?}"))?[0];
        let semaphore = || {
            unsafe { device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None) }
                .map_err(|e| format!("create swapchain semaphore: {e:?}"))
        };
        self.acquired = semaphore()?;
        for _ in &self.swap_images {
            self.present_ready.push(semaphore()?);
        }
        self.done_fence = unsafe { device.create_fence(&vk::FenceCreateInfo::default(), None) }
            .map_err(|e| format!("create submit fence: {e:?}"))?;
        if export {
            self.release = Some((
                external_semaphore_fd::Device::new(&window.instance, device),
                unsafe { vk_sync::create_export_semaphore(device)? },
            ));
        }
        Ok(())
    }

    pub fn why(&self) -> &'static str {
        match self.source {
            Source::Guest { .. } => "dmabuf-vk",
            Source::Staging { .. } => "ahb-alloc-cpu",
        }
    }

    /// # Safety
    /// The producer must have completed this write. Keep the guest buffer
    /// leased through return. Drop the presenter before switching window APIs.
    /// Wait only at reuse of the command buffer and cached images. A missed
    /// frame budget leaves the previous submission intact for the next call.
    unsafe fn finish_previous(&mut self, timeout: u64) -> Result<bool, String> {
        if !self.pending {
            return Ok(true);
        }
        match unsafe {
            self.device
                .wait_for_fences(&[self.done_fence], true, timeout)
        } {
            Ok(()) => self.pending = false,
            Err(vk::Result::TIMEOUT) => return Ok(false),
            Err(e) => return Err(format!("wait for Vulkan transfer: {e:?}")),
        }
        unsafe { self.device.reset_fences(&[self.done_fence]) }
            .map_err(|e| format!("reset submit fence: {e:?}"))?;
        Ok(true)
    }

    /// # Safety
    /// The window is retained and the guest writer has finished this frame.
    pub unsafe fn present_dmabuf(
        &mut self,
        dmabuf: &Dmabuf,
        read: &FrameRead,
        budget: Duration,
    ) -> Result<Option<(u32, u32)>, String> {
        let start = Instant::now();
        let remaining = || {
            budget
                .saturating_sub(start.elapsed())
                .as_nanos()
                .min(u128::from(u64::MAX - 1)) as u64
        };
        if !unsafe { self.finish_previous(remaining())? } {
            return Ok(None);
        }
        let size = (dmabuf.width(), dmabuf.height());
        let (image, cpu) = match &mut self.source {
            Source::Guest { loader, images } => {
                // The same descriptor number may be reused for an unrelated
                // object. Smithay weak identity follows the wl_buffer instead.
                let key = dmabuf.weak();
                let image = if let Some((_, cached)) = images.iter().find(|(id, _)| *id == key) {
                    cached.image
                } else {
                    let limit = self.swap_images.len().max(3);
                    let mut i = 0;
                    while i < images.len() {
                        if images[i].0.is_gone() {
                            let (_, stale) = images.swap_remove(i);
                            unsafe { destroy_import(&self.device, stale) };
                        } else {
                            i += 1;
                        }
                    }
                    if images.len() >= limit {
                        let (_, oldest) = images.remove(0);
                        unsafe { destroy_import(&self.device, oldest) };
                    }
                    let imported = unsafe {
                        import_guest_dmabuf_image(
                            &self.window.instance,
                            &self.device,
                            self.physical,
                            loader,
                            dmabuf,
                            true,
                        )?
                    };
                    let image = imported.image;
                    images.push((key, imported));
                    image
                };
                (image, None)
            }
            Source::Staging {
                ahb,
                importer,
                slot,
            } => {
                if slot.as_ref().is_none_or(|previous| previous.size != size) {
                    *slot = None;
                    let (buf, _) = unsafe { ahb.allocate_frame(size.0, size.1)? };
                    *slot = Some(unsafe {
                        importer.import(ahb.take_owned(buf), size, AhbUsage::BlitSource)?
                    });
                }
                let staging = slot.as_ref().expect("allocated staging image");
                // The previous submission waited for done_fence and released
                // the allocation to the CPU before this lock.
                let sample = unsafe { ahb.blit_dmabuf_cpu(staging.ahb.as_ptr(), dmabuf, None)? };
                (staging.image, Some(sample))
            }
        };
        let index = match unsafe {
            self.swapchain_loader.acquire_next_image(
                self.swapchain,
                remaining(),
                self.acquired,
                vk::Fence::null(),
            )
        } {
            Ok((index, _)) => index,
            Err(vk::Result::TIMEOUT | vk::Result::NOT_READY) => return Ok(None),
            Err(e) => return Err(format!("acquire swapchain image: {e:?}")),
        };
        unsafe {
            self.record_blit(index, image, size, dmabuf.y_inverted())?;
            self.submit(index, read)?;
        }
        if let Some(sample) = cpu {
            crate::present_cpu_stats::record_success(sample);
        }
        Ok(Some((self.swap_extent.width, self.swap_extent.height)))
    }

    unsafe fn record_blit(
        &self,
        index: u32,
        src_image: vk::Image,
        (width, height): (u32, u32),
        inverted: bool,
    ) -> Result<(), String> {
        let dst = self.swap_images[index as usize];

        unsafe {
            self.device
                .reset_command_buffer(self.cmd, vk::CommandBufferResetFlags::empty())
                .map_err(|e| format!("reset cmd: {e:?}"))?;
            self.device
                .begin_command_buffer(
                    self.cmd,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )
                .map_err(|e| format!("begin cmd: {e:?}"))?;
        }

        let sub = COLOR_SUBRESOURCE;
        let window = (self.swap_extent.width, self.swap_extent.height);
        let (src_rect, dst_rect) = crate::guest_output::present_blit_rects((width, height), window);
        let barriers = [
            vk::ImageMemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::empty())
                .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                .old_layout(vk::ImageLayout::GENERAL)
                .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
                .dst_queue_family_index(self.queue_family)
                .image(src_image)
                .subresource_range(sub),
            vk::ImageMemoryBarrier::default()
                .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .image(dst)
                .subresource_range(sub),
        ];
        unsafe {
            self.device.cmd_pipeline_barrier(
                self.cmd,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &barriers,
            );
            if (dst_rect.w, dst_rect.h) != window {
                let clear = vk::ClearColorValue {
                    float32: [0.063, 0.063, 0.078, 1.0],
                };
                self.device.cmd_clear_color_image(
                    self.cmd,
                    dst,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &clear,
                    &[sub],
                );
                // Clear and blit write overlapping pixels when there are bars.
                self.device.cmd_pipeline_barrier(
                    self.cmd,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[vk::MemoryBarrier::default()
                        .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                        .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)],
                    &[],
                    &[],
                );
            }
        }
        let mut source = blit_offsets(src_rect);
        if inverted {
            for corner in &mut source {
                corner.y = height as i32 - corner.y;
            }
        }
        let regions = [vk::ImageBlit {
            src_subresource: vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            },
            src_offsets: source,
            dst_subresource: vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            },
            dst_offsets: blit_offsets(dst_rect),
        }];
        unsafe {
            self.device.cmd_blit_image(
                self.cmd,
                src_image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                dst,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &regions,
                vk::Filter::LINEAR,
            );
            let after_blit = [
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .new_layout(vk::ImageLayout::PRESENT_SRC_KHR)
                    .image(dst)
                    .subresource_range(sub),
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .dst_access_mask(vk::AccessFlags::empty())
                    .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .new_layout(vk::ImageLayout::GENERAL)
                    .src_queue_family_index(self.queue_family)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
                    .image(src_image)
                    .subresource_range(sub),
            ];
            self.device.cmd_pipeline_barrier(
                self.cmd,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &after_blit,
            );
            self.device
                .end_command_buffer(self.cmd)
                .map_err(|e| format!("end cmd: {e:?}"))
        }
    }

    unsafe fn submit(&mut self, index: u32, read: &FrameRead) -> Result<(), String> {
        let ready = self.present_ready[index as usize];
        let signals = [
            ready,
            self.release
                .as_ref()
                .map_or(vk::Semaphore::null(), |(_, sem)| *sem),
        ];
        let stages = [vk::PipelineStageFlags::TRANSFER];
        let submit = vk::SubmitInfo::default()
            .wait_semaphores(std::slice::from_ref(&self.acquired))
            .wait_dst_stage_mask(&stages)
            .command_buffers(std::slice::from_ref(&self.cmd))
            .signal_semaphores(&signals[..1 + usize::from(self.release.is_some())]);
        unsafe {
            self.device
                .queue_submit(self.queue, &[submit], self.done_fence)
        }
        .map_err(|e| format!("queue_submit: {e:?}"))?;
        self.pending = true;
        if let Some((loader, signal)) = &self.release {
            let fd =
                unsafe { vk_sync::export_signal_fd(&self.device, loader, self.queue, *signal)? };
            if fd >= 0 {
                read.release_after(unsafe { OwnedFd::from_raw_fd(fd) });
            }
        }
        let indices = [index];
        let present = vk::PresentInfoKHR::default()
            .wait_semaphores(std::slice::from_ref(&ready))
            .swapchains(std::slice::from_ref(&self.swapchain))
            .image_indices(&indices);
        let result = unsafe { self.swapchain_loader.queue_present(self.queue, &present) };
        // Staging has already copied the guest pixels. Direct imports without
        // a sync file must complete before the Wayland buffer can be released.
        if self.release.is_none() && matches!(self.source, Source::Guest { .. }) {
            if !unsafe { self.finish_previous(u64::MAX)? } {
                return Err("timed out retiring guest read".into());
            }
        }
        result
            .map(|_| ())
            .map_err(|e| format!("queue_present: {e:?}"))
    }
}

impl Drop for VkGpuPresenter {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            match &mut self.source {
                Source::Guest { images, .. } => {
                    for (_, imported) in images.drain(..) {
                        destroy_import(&self.device, imported);
                    }
                }
                Source::Staging { slot, .. } => *slot = None,
            }
            if let Some((_, sem)) = self.release.take() {
                self.device.destroy_semaphore(sem, None);
            }
            for signal in self.present_ready.drain(..) {
                self.device.destroy_semaphore(signal, None);
            }
            self.device.destroy_semaphore(self.acquired, None);
            self.device.destroy_fence(self.done_fence, None);
            self.device.destroy_command_pool(self.cmd_pool, None);
            self.swapchain_loader
                .destroy_swapchain(self.swapchain, None);
            self.device.destroy_device(None);
        }
    }
}

fn blit_offsets(rect: lunet_pc_runtime::compositor::DstRect) -> [vk::Offset3D; 2] {
    [
        vk::Offset3D {
            x: rect.x,
            y: rect.y,
            z: 0,
        },
        vk::Offset3D {
            x: rect.x + rect.w as i32,
            y: rect.y + rect.h as i32,
            z: 1,
        },
    ]
}
