//! Shared import for allocator-backed color images used by the presenter,
//! frame interpolation and the host clear probe.

use std::sync::Arc;

use ash::android::external_memory_android_hardware_buffer;
use ash::{Device, Instance, vk};

use crate::ahb_blit::RetainedAhb;

pub(super) const COLOR_SUBRESOURCE: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

#[derive(Clone, Copy)]
pub(super) enum AhbUsage {
    BlitSource,
    TransferSource,
    TransferDestination,
    History,
    Synthesis,
}

impl AhbUsage {
    fn flags(
        &self,
        format: vk::Format,
        features: vk::FormatFeatureFlags,
    ) -> Result<vk::ImageUsageFlags, String> {
        use vk::{FormatFeatureFlags as Feature, ImageUsageFlags as Usage};

        match self {
            Self::BlitSource => {
                super::vk_import_probe::check_blit_features(features)?;
                Ok(Usage::TRANSFER_SRC)
            }
            Self::TransferSource => Ok(Usage::TRANSFER_SRC),
            Self::History => Ok(Usage::SAMPLED | Usage::TRANSFER_DST),
            Self::Synthesis if format == vk::Format::R8G8B8A8_UNORM
                && features.contains(Feature::STORAGE_IMAGE) =>
            {
                Ok(Usage::STORAGE)
            }
            Self::TransferDestination | Self::Synthesis => {
                if !features.contains(Feature::TRANSFER_DST) {
                    return Err(format!("AHB {format:?} cannot receive transfers"));
                }
                Ok(Usage::TRANSFER_DST)
            }
        }
    }
}

pub(super) struct AhbImporter {
    instance: Instance,
    physical: vk::PhysicalDevice,
    device: Device,
    ext: external_memory_android_hardware_buffer::Device,
    memory: vk::PhysicalDeviceMemoryProperties,
}

pub(super) struct AhbVkImage {
    api: Arc<AhbImporter>,
    pub ahb: RetainedAhb,
    pub image: vk::Image,
    memory: vk::DeviceMemory,
    pub view: vk::ImageView,
    pub format: vk::Format,
    pub features: vk::FormatFeatureFlags,
    pub supports_storage_rgba8: bool,
    pub size: (u32, u32),
}

impl AhbVkImage {
    pub(super) fn check_blit_from(&self, source: vk::FormatFeatureFlags) -> Result<(), String> {
        if !source.contains(vk::FormatFeatureFlags::BLIT_SRC)
            || !self.features.contains(vk::FormatFeatureFlags::BLIT_DST)
        {
            return Err(format!("AHB format conversion to {:?} unavailable", self.format));
        }
        Ok(())
    }
}

impl AhbImporter {
    pub(super) unsafe fn new(instance: &Instance, physical: vk::PhysicalDevice, device: &Device) -> Arc<Self> {
        Arc::new(Self {
            instance: instance.clone(),
            physical,
            device: device.clone(),
            memory: unsafe { instance.get_physical_device_memory_properties(physical) },
            ext: external_memory_android_hardware_buffer::Device::new(instance, device),
        })
    }

    fn supports_image(
        &self,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
        width: u32,
        height: u32,
    ) -> bool {
        let mut external = vk::PhysicalDeviceExternalImageFormatInfo::default()
            .handle_type(vk::ExternalMemoryHandleTypeFlags::ANDROID_HARDWARE_BUFFER_ANDROID);
        let info = vk::PhysicalDeviceImageFormatInfo2::default()
            .format(format)
            .ty(vk::ImageType::TYPE_2D)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .push_next(&mut external);
        let mut external_props = vk::ExternalImageFormatProperties::default();
        let mut props = vk::ImageFormatProperties2::default().push_next(&mut external_props);
        let result = unsafe {
            self.instance.get_physical_device_image_format_properties2(self.physical, &info, &mut props)
        };
        result.is_ok()
            && width <= props.image_format_properties.max_extent.width
            && height <= props.image_format_properties.max_extent.height
            && external_props.external_memory_properties.external_memory_features
                .contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
    }

    /// The dimensions must describe this single-layer AHB. Finish all GPU
    /// work before dropping its image, and drop all images before the device.
    pub(super) unsafe fn import(
        self: &Arc<Self>,
        ahb: RetainedAhb,
        (width, height): (u32, u32),
        purpose: AhbUsage,
    ) -> Result<AhbVkImage, String> {
        let mut format_props = vk::AndroidHardwareBufferFormatPropertiesANDROID::default();
        let (size, types) = {
            let mut props = vk::AndroidHardwareBufferPropertiesANDROID::default()
                .push_next(&mut format_props);
            unsafe { self.ext.get_android_hardware_buffer_properties(ahb.as_ptr().cast(), &mut props) }
                .map_err(|e| format!("vkGetAndroidHardwareBufferPropertiesANDROID: {e:?}"))?;
            (props.allocation_size, props.memory_type_bits)
        };
        if size == 0 || types == 0 {
            return Err(format!("invalid AHB memory size={size} types={types:#x}"));
        }
        let memory_type = super::vk_import_probe::import_memory_type(&self.memory, types)
            .ok_or("no compatible AHB memory type")?;
        let format = format_props.format;
        if format == vk::Format::UNDEFINED {
            return Err("AHB requires an external-format sampler".into());
        }
        // The AHB's formatFeatures describes external-format sampling. These
        // images use a defined Vulkan format and optimal tiling.
        let features = unsafe {
            self.instance.get_physical_device_format_properties(self.physical, format)
        }.optimal_tiling_features;
        let mut usage = purpose.flags(format, features)?;
        if !self.supports_image(format, usage, width, height) {
            if !usage.contains(vk::ImageUsageFlags::STORAGE) {
                return Err(format!("unsupported AHB import {format:?} {usage:?}"));
            }
            // Synthesis can write to an intermediate image and transfer into this AHB.
            usage = AhbUsage::TransferDestination.flags(format, features)?;
            if !self.supports_image(format, usage, width, height) {
                return Err(format!("unsupported AHB import {format:?} {usage:?}"));
            }
        }
        let mut external = vk::ExternalMemoryImageCreateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::ANDROID_HARDWARE_BUFFER_ANDROID);
        let info = vk::ImageCreateInfo::default()
            .push_next(&mut external)
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D { width, height, depth: 1 })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let device = &self.device;
        let image = unsafe { device.create_image(&info, None) }
            .map_err(|e| format!("vkCreateImage(AHB): {e:?}"))?;
        let mut binding = AhbVkImage {
            api: self.clone(),
            ahb,
            image,
            memory: vk::DeviceMemory::null(),
            view: vk::ImageView::null(),
            format,
            features,
            supports_storage_rgba8: usage.contains(vk::ImageUsageFlags::STORAGE),
            size: (width, height),
        };
        // AHB imports require the exact size reported above. Querying image
        // memory requirements before binding is invalid for this handle type.
        let mut import = vk::ImportAndroidHardwareBufferInfoANDROID::default()
            .buffer(binding.ahb.as_ptr().cast());
        let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
        let allocation = vk::MemoryAllocateInfo::default()
            .allocation_size(size)
            .memory_type_index(memory_type)
            .push_next(&mut dedicated)
            .push_next(&mut import);
        binding.memory = unsafe { device.allocate_memory(&allocation, None) }
            .map_err(|e| format!("vkAllocateMemory(AHB): {e:?}"))?;
        unsafe { device.bind_image_memory(image, binding.memory, 0) }
            .map_err(|e| format!("vkBindImageMemory(AHB): {e:?}"))?;
        if usage.intersects(vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::STORAGE) {
            let view = vk::ImageViewCreateInfo::default()
                .image(image)
                .view_type(vk::ImageViewType::TYPE_2D)
                .format(format)
                .subresource_range(COLOR_SUBRESOURCE);
            binding.view = unsafe { device.create_image_view(&view, None) }
                .map_err(|e| format!("vkCreateImageView(AHB): {e:?}"))?;
        }
        Ok(binding)
    }
}

impl Drop for AhbVkImage {
    fn drop(&mut self) {
        let device = &self.api.device;
        unsafe {
            device.destroy_image_view(self.view, None);
            device.destroy_image(self.image, None);
            device.free_memory(self.memory, None);
        }
    }
}
