//! Binary semaphore signals shared by Vulkan presentation and frame generation.

use ash::{Device, Instance, khr::external_semaphore_fd, vk};

pub(super) unsafe fn can_export(instance: &Instance, physical: vk::PhysicalDevice) -> bool {
    let info = vk::PhysicalDeviceExternalSemaphoreInfo::default()
        .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD);
    let mut properties = vk::ExternalSemaphoreProperties::default();
    unsafe {
        instance.get_physical_device_external_semaphore_properties(physical, &info, &mut properties)
    };
    properties
        .external_semaphore_features
        .contains(vk::ExternalSemaphoreFeatureFlags::EXPORTABLE)
}

pub(super) unsafe fn create_export_semaphore(device: &Device) -> Result<vk::Semaphore, String> {
    let mut export = vk::ExportSemaphoreCreateInfo::default()
        .handle_types(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD);
    unsafe {
        device.create_semaphore(
            &vk::SemaphoreCreateInfo::default().push_next(&mut export),
            None,
        )
    }
    .map_err(|e| format!("create sync file semaphore: {e:?}"))
}

/// Export a pending or signaled semaphore. A nonnegative descriptor belongs
/// to the caller. A return value of -1 means no further wait is needed.
pub(super) unsafe fn export_signal_fd(
    device: &Device,
    loader: &external_semaphore_fd::Device,
    queue: vk::Queue,
    sem: vk::Semaphore,
) -> Result<i32, String> {
    let info = vk::SemaphoreGetFdInfoKHR::default()
        .semaphore(sem)
        .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD);
    match unsafe { loader.get_semaphore_fd(&info) } {
        Ok(fd) => Ok(fd),
        Err(error) => {
            // On a failed SYNC_FD export, the binary semaphore still has its signal.
            // Consume it before reuse. Never report an immediately-ready buffer while
            // the GPU is still writing to it.
            let stage = vk::PipelineStageFlags::ALL_COMMANDS;
            let drain = vk::SubmitInfo::default()
                .wait_semaphores(std::slice::from_ref(&sem))
                .wait_dst_stage_mask(std::slice::from_ref(&stage));
            let result = unsafe { device.queue_submit(queue, &[drain], vk::Fence::null()) };
            unsafe { device.queue_wait_idle(queue) }
                .map_err(|e| format!("queue idle after fence export error {error:?}: {e:?}"))?;
            result.map_err(|e| format!("drain after fence export error {error:?}: {e:?}"))?;
            Ok(-1)
        }
    }
}
