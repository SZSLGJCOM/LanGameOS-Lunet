//! Host Vulkan capabilities and dma-buf imports for the compositor's filtered blit.

use std::os::fd::{AsRawFd, BorrowedFd, IntoRawFd};
use std::sync::Once;

use ash::khr::external_memory_fd;
use ash::vk;
use ash::{Device, Entry, Instance};
use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::allocator::{Buffer as _, Fourcc, Modifier};

use super::log as present_log;

const INTERESTING: &[&str] = &[
    "VK_KHR_external_memory",
    "VK_KHR_external_memory_fd",
    "VK_EXT_external_memory_dma_buf",
    "VK_EXT_image_drm_format_modifier",
    "VK_ANDROID_external_memory_android_hardware_buffer",
    "VK_EXT_queue_family_foreign",
    "VK_KHR_swapchain",
    "VK_KHR_external_semaphore_fd",
    "VK_KHR_external_fence_fd",
];

/// Imported guest image. Caller destroys `image` then `memory`.
pub struct ImportedDmaBufImage {
    pub image: vk::Image,
    pub memory: vk::DeviceMemory,
    pub width: u32,
    pub height: u32,
    pub format: vk::Format,
    pub tiling: vk::ImageTiling,
    pub path: &'static str,
}

pub fn format_cap_line(ext: &str, present: bool) -> String {
    format!(
        "lunet-present: vk-cap {ext}={}",
        if present { "present" } else { "ABSENT" }
    )
}

pub fn log_host_vk_import_caps() {
    static CAPS: Once = Once::new();
    CAPS.call_once(|| {
        if let Err(e) = unsafe { caps_inner() } {
            present_log::warn(&format!("lunet-present: vk-cap probe failed: {e}"));
        }
    });
}

unsafe fn caps_inner() -> Result<(), String> {
    let entry = unsafe { Entry::load() }.map_err(|e| format!("load libvulkan: {e}"))?;
    let app = vk::ApplicationInfo::default()
        .application_name(c"lunet-vk-import-probe")
        .api_version(vk::API_VERSION_1_1);
    let info = vk::InstanceCreateInfo::default().application_info(&app);
    let instance = unsafe { entry.create_instance(&info, None) }
        .map_err(|e| format!("vkCreateInstance: {e:?}"))?;
    let result = (|| {
        let physicals = unsafe { instance.enumerate_physical_devices() }
            .map_err(|e| format!("enumerate_physical_devices: {e:?}"))?;
        present_log::info(&format!(
            "lunet-present: vk-cap physical_devices={}",
            physicals.len()
        ));
        for (idx, phys) in physicals.iter().enumerate() {
            let props = unsafe { instance.get_physical_device_properties(*phys) };
            let name = props
                .device_name_as_c_str()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|_| "unknown".into());
            present_log::info(&format!(
                "lunet-present: vk-cap device[{idx}] name={name} type={:?} api={}.{}.{}",
                props.device_type,
                vk::api_version_major(props.api_version),
                vk::api_version_minor(props.api_version),
                vk::api_version_patch(props.api_version)
            ));
            let exts = unsafe { instance.enumerate_device_extension_properties(*phys) }
                .map_err(|e| format!("enumerate_device_extension_properties: {e:?}"))?;
            for ext in INTERESTING {
                let present = exts.iter().any(|e| {
                    e.extension_name_as_c_str()
                        .is_ok_and(|name| name.to_bytes() == ext.as_bytes())
                });
                present_log::info(&format_cap_line(ext, present));
            }
        }
        Ok(())
    })();
    unsafe { instance.destroy_instance(None) };
    result
}

pub(crate) fn fourcc_to_vk(code: Fourcc) -> Option<vk::Format> {
    match code {
        Fourcc::Abgr8888 | Fourcc::Xbgr8888 => Some(vk::Format::R8G8B8A8_UNORM),
        Fourcc::Argb8888 | Fourcc::Xrgb8888 => Some(vk::Format::B8G8R8A8_UNORM),
        _ => None,
    }
}

/// A 2D, single-layer modifier image leaves size, array pitch and depth pitch to Vulkan.
pub fn explicit_plane_layout(
    offset: vk::DeviceSize,
    row_pitch: vk::DeviceSize,
) -> vk::SubresourceLayout {
    vk::SubresourceLayout {
        offset,
        row_pitch,
        ..Default::default()
    }
}

struct GuestImage<'a> {
    fd: BorrowedFd<'a>,
    width: u32,
    height: u32,
    format: vk::Format,
    modifier: Modifier,
    plane: vk::SubresourceLayout,
}

fn describe_guest(dmabuf: &Dmabuf) -> Result<GuestImage<'_>, String> {
    let format = dmabuf.format();
    if format.modifier == Modifier::Invalid {
        return Err("dma-buf modifier is unspecified".into());
    }
    let (width, height) = (dmabuf.width(), dmabuf.height());
    if width == 0 || height == 0 {
        return Err("empty dma-buf".into());
    }
    let vk_format =
        fourcc_to_vk(format.code).ok_or_else(|| format!("unsupported fourcc {:?}", format.code))?;
    // Only one memory object is imported and bound. Extra planes can have distinct fds.
    if dmabuf.num_planes() != 1 {
        return Err(format!(
            "expected one dma-buf plane, got {}",
            dmabuf.num_planes()
        ));
    }
    let fd = dmabuf.handles().next().ok_or("missing dma-buf fd")?;
    let offset = dmabuf.offsets().next().ok_or("missing dma-buf offset")?;
    let stride = dmabuf.strides().next().ok_or("missing dma-buf stride")?;
    if stride == 0
        || (format.modifier == Modifier::Linear && u64::from(stride) < u64::from(width) * 4)
    {
        return Err(format!("invalid dma-buf stride {stride} for width {width}"));
    }
    Ok(GuestImage {
        fd,
        width,
        height,
        format: vk_format,
        modifier: format.modifier,
        plane: explicit_plane_layout(offset.into(), stride.into()),
    })
}

pub(super) fn check_blit_features(features: vk::FormatFeatureFlags) -> Result<(), String> {
    let required = vk::FormatFeatureFlags::TRANSFER_SRC
        | vk::FormatFeatureFlags::BLIT_SRC
        | vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR;
    if !features.contains(required) {
        return Err(format!(
            "filtered blit requires {required:?}, got {features:?}"
        ));
    }
    Ok(())
}

unsafe fn modifier_features(
    instance: &Instance,
    physical: vk::PhysicalDevice,
    guest: &GuestImage<'_>,
) -> Result<vk::FormatFeatureFlags, String> {
    let mut list = vk::DrmFormatModifierPropertiesListEXT::default();
    let mut props = vk::FormatProperties2::default().push_next(&mut list);
    unsafe { instance.get_physical_device_format_properties2(physical, guest.format, &mut props) };
    if list.drm_format_modifier_count == 0 {
        return Err("driver advertised no DRM modifiers".into());
    }
    let mut storage = vec![
        vk::DrmFormatModifierPropertiesEXT::default();
        list.drm_format_modifier_count as usize
    ];
    let mut list = vk::DrmFormatModifierPropertiesListEXT::default()
        .drm_format_modifier_properties(&mut storage);
    let mut props = vk::FormatProperties2::default().push_next(&mut list);
    unsafe { instance.get_physical_device_format_properties2(physical, guest.format, &mut props) };
    let count = list.drm_format_modifier_count as usize;
    let entry = storage
        .iter()
        .take(count)
        .find(|m| m.drm_format_modifier == u64::from(guest.modifier))
        .ok_or("modifier not advertised for this format")?;
    if entry.drm_format_modifier_plane_count != 1 {
        return Err(format!(
            "modifier requires {} planes, got 1",
            entry.drm_format_modifier_plane_count
        ));
    }
    Ok(entry.drm_format_modifier_tiling_features)
}

const DMA_BUF: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;

unsafe fn check_import_support(
    instance: &Instance,
    physical: vk::PhysicalDevice,
    guest: &GuestImage<'_>,
    tiling: vk::ImageTiling,
) -> Result<(), String> {
    let explicit = tiling == vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT;
    let features = if explicit {
        unsafe { modifier_features(instance, physical, guest)? }
    } else {
        unsafe { instance.get_physical_device_format_properties(physical, guest.format) }
            .linear_tiling_features
    };
    check_blit_features(features)?;

    let mut external = vk::PhysicalDeviceExternalImageFormatInfo::default().handle_type(DMA_BUF);
    let mut modifier = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
        .drm_format_modifier(guest.modifier.into())
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let mut info = vk::PhysicalDeviceImageFormatInfo2::default()
        .format(guest.format)
        .ty(vk::ImageType::TYPE_2D)
        .tiling(tiling)
        .usage(vk::ImageUsageFlags::TRANSFER_SRC)
        .push_next(&mut external);
    if explicit {
        info = info.push_next(&mut modifier);
    }
    let mut ext_props = vk::ExternalImageFormatProperties::default();
    let mut out = vk::ImageFormatProperties2::default().push_next(&mut ext_props);
    unsafe { instance.get_physical_device_image_format_properties2(physical, &info, &mut out) }
        .map_err(|e| format!("vkGetPhysicalDeviceImageFormatProperties2: {e:?}"))?;
    let caps = out.image_format_properties;
    let memory = ext_props.external_memory_properties;
    if !memory
        .external_memory_features
        .contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
        || !memory.compatible_handle_types.contains(DMA_BUF)
    {
        return Err(format!(
            "dma-buf import unsupported: features={:?} handles={:?}",
            memory.external_memory_features, memory.compatible_handle_types
        ));
    }
    if guest.width > caps.max_extent.width || guest.height > caps.max_extent.height {
        return Err(format!(
            "image exceeds max extent {}x{}",
            caps.max_extent.width, caps.max_extent.height
        ));
    }
    if !caps.sample_counts.contains(vk::SampleCountFlags::TYPE_1) {
        return Err("single-sample image unsupported".into());
    }
    Ok(())
}

pub(super) fn import_memory_type(
    props: &vk::PhysicalDeviceMemoryProperties,
    type_bits: u32,
) -> Option<u32> {
    let excluded = vk::MemoryPropertyFlags::PROTECTED | vk::MemoryPropertyFlags::LAZILY_ALLOCATED;
    (0..props.memory_type_count).find(|&i| {
        type_bits & (1 << i) != 0
            && !props.memory_types[i as usize]
                .property_flags
                .intersects(excluded)
    })
}

// A dedicated image binds at byte zero. Ordinary LINEAR tiling cannot override the
// driver's layout, so check it before transferring an fd to Vulkan.
fn check_linear_layout(
    plane: vk::SubresourceLayout,
    actual: vk::SubresourceLayout,
) -> Result<(), String> {
    if actual.offset != plane.offset || actual.row_pitch != plane.row_pitch {
        return Err(format!(
            "layout mismatch: image offset={} rowPitch={}, guest offset={} rowPitch={}",
            actual.offset, actual.row_pitch, plane.offset, plane.row_pitch
        ));
    }
    Ok(())
}

unsafe fn allocate_image_memory(
    device: &Device,
    props: &vk::PhysicalDeviceMemoryProperties,
    guest: &GuestImage<'_>,
    fd_bits: u32,
    image: vk::Image,
    tiling: vk::ImageTiling,
) -> Result<vk::DeviceMemory, String> {
    if tiling == vk::ImageTiling::LINEAR {
        let color = vk::ImageSubresource::default().aspect_mask(vk::ImageAspectFlags::COLOR);
        let layout = unsafe { device.get_image_subresource_layout(image, color) };
        check_linear_layout(guest.plane, layout)?;
    }
    let reqs = unsafe { device.get_image_memory_requirements(image) };
    let index = import_memory_type(props, reqs.memory_type_bits & fd_bits).ok_or_else(|| {
        format!(
            "no usable memory type: image bits={:#x}, fd bits={fd_bits:#x}",
            reqs.memory_type_bits
        )
    })?;
    let dup = guest
        .fd
        .try_clone_to_owned()
        .map_err(|e| format!("dup dma-buf fd: {e}"))?;
    let mut import = vk::ImportMemoryFdInfoKHR::default()
        .handle_type(DMA_BUF)
        .fd(dup.as_raw_fd());
    let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
    let alloc = vk::MemoryAllocateInfo::default()
        .allocation_size(reqs.size)
        .memory_type_index(index)
        .push_next(&mut import)
        .push_next(&mut dedicated);
    let memory = unsafe { device.allocate_memory(&alloc, None) }
        .map_err(|e| format!("vkAllocateMemory(size={}, type={index}): {e:?}", reqs.size))?;
    // Vulkan takes ownership of the duplicate only on successful allocation.
    let _ = dup.into_raw_fd();
    Ok(memory)
}

unsafe fn prepare_import(
    instance: &Instance,
    device: &Device,
    physical: vk::PhysicalDevice,
    guest: &GuestImage<'_>,
    fd_bits: u32,
    tiling: vk::ImageTiling,
) -> Result<ImportedDmaBufImage, String> {
    unsafe { check_import_support(instance, physical, guest, tiling) }?;
    let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(DMA_BUF);
    let mut modifier = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
        .drm_format_modifier(guest.modifier.into())
        .plane_layouts(std::slice::from_ref(&guest.plane));
    let mut info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(guest.format)
        .extent(vk::Extent3D {
            width: guest.width,
            height: guest.height,
            depth: 1,
        })
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(tiling)
        .usage(vk::ImageUsageFlags::TRANSFER_SRC)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED)
        .push_next(&mut external);
    let path = if tiling == vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT {
        info = info.push_next(&mut modifier);
        "drm-modifier-explicit"
    } else {
        "linear-dma-buf"
    };
    let image =
        unsafe { device.create_image(&info, None) }.map_err(|e| format!("vkCreateImage: {e:?}"))?;
    let props = unsafe { instance.get_physical_device_memory_properties(physical) };
    let memory = unsafe { allocate_image_memory(device, &props, guest, fd_bits, image, tiling) }
        .inspect_err(|_| unsafe { device.destroy_image(image, None) })?;
    Ok(ImportedDmaBufImage {
        image,
        memory,
        width: guest.width,
        height: guest.height,
        format: guest.format,
        tiling,
        path,
    })
}

/// Import a guest dma-buf as a filtered blit source. The guest keeps its fd.
///
/// # Safety
/// The handles must refer to the same live Vulkan 1.1 device with dma-buf import
/// enabled. Set `modifier_ext` only when VK_EXT_image_drm_format_modifier is enabled.
/// The caller synchronizes guest writes and handles queue ownership before reading.
pub unsafe fn import_guest_dmabuf_image(
    instance: &Instance,
    device: &Device,
    physical: vk::PhysicalDevice,
    fd_loader: &external_memory_fd::Device,
    dmabuf: &Dmabuf,
    modifier_ext: bool,
) -> Result<ImportedDmaBufImage, String> {
    let guest = describe_guest(dmabuf)?;
    let mut fd_props = vk::MemoryFdPropertiesKHR::default();
    unsafe { fd_loader.get_memory_fd_properties(DMA_BUF, guest.fd.as_raw_fd(), &mut fd_props) }
        .map_err(|e| format!("vkGetMemoryFdPropertiesKHR(DMA_BUF_EXT): {e:?}"))?;

    let prepare = |tiling| unsafe {
        prepare_import(
            instance,
            device,
            physical,
            &guest,
            fd_props.memory_type_bits,
            tiling,
        )
    };
    // Query the modifier list only if a native LINEAR image cannot express this layout.
    let result = if guest.modifier == Modifier::Linear {
        match prepare(vk::ImageTiling::LINEAR) {
            Err(linear) if modifier_ext => prepare(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
                .map_err(|explicit| format!("LINEAR: {linear}, DRM modifier: {explicit}")),
            other => other,
        }
    } else if modifier_ext {
        prepare(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
    } else {
        Err("DRM modifier extension disabled".into())
    };
    let imported = result.map_err(|e| {
        format!(
            "dma-buf {:?} {}x{} modifier={:#x} offset={} stride={}: {e}",
            guest.format,
            guest.width,
            guest.height,
            u64::from(guest.modifier),
            guest.plane.offset,
            guest.plane.row_pitch,
        )
    })?;
    if let Err(e) = unsafe { device.bind_image_memory(imported.image, imported.memory, 0) } {
        unsafe {
            device.destroy_image(imported.image, None);
            device.free_memory(imported.memory, None);
        }
        return Err(format!("vkBindImageMemory({}): {e:?}", imported.path));
    }
    Ok(imported)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_import_matches_offset_and_pitch_but_not_driver_padding() {
        let guest = explicit_plane_layout(4096, 7680);
        let mut image = vk::SubresourceLayout {
            size: 8_294_400,
            ..guest
        };
        assert!(check_linear_layout(guest, image).is_ok());
        image.offset = 0;
        assert!(check_linear_layout(guest, image).is_err());
        image.offset = guest.offset;
        image.row_pitch = 8192;
        assert!(check_linear_layout(guest, image).is_err());
    }

    #[test]
    fn imported_images_require_usable_unprotected_memory() {
        let mut props = vk::PhysicalDeviceMemoryProperties {
            memory_type_count: 4,
            ..Default::default()
        };
        props.memory_types[0].property_flags = vk::MemoryPropertyFlags::PROTECTED;
        props.memory_types[1].property_flags = vk::MemoryPropertyFlags::LAZILY_ALLOCATED;
        props.memory_types[2].property_flags = vk::MemoryPropertyFlags::DEVICE_LOCAL;
        assert_eq!(import_memory_type(&props, 0b10011), None);
        assert_eq!(import_memory_type(&props, 0b01011), Some(3));
        assert_eq!(import_memory_type(&props, 0b01111), Some(2));
    }

    #[test]
    fn transfer_support_alone_does_not_allow_filtered_blits() {
        let transfer = vk::FormatFeatureFlags::TRANSFER_SRC;
        let blit = vk::FormatFeatureFlags::BLIT_SRC;
        let filter = vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR;
        assert!(check_blit_features(transfer | blit).is_err());
        assert!(check_blit_features(transfer | filter).is_err());
        assert!(check_blit_features(transfer | blit | filter).is_ok());
    }
}
