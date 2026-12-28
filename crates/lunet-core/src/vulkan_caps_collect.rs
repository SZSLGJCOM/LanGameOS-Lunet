//! Pure, host-testable Vulkan capability snapshot -> [`VulkanCaps`] converter.
//!
//! Used by [`crate::android_panvk_live_smoke`] (and any future live ICD collector) so every
//! feature name emitted into `panvk-collect.txt` / `turnip-collect.txt` matches
//! `lunet_pc_runtime::backend::{DXVK_REQUIRED_FEATURES, VKD3D_SPARSE_FEATURES}` without
//! relying on recorded K50-only fill caps on newer Mali / Immortalis / Adreno GPUs.

use lunet_pc_runtime::backend::VulkanCaps;

/// Device feature booleans measured directly from `vkGetPhysicalDeviceFeatures2`.
/// Unqueried extensions stay `false` so capabilities are never fabricated.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawVulkanFeatureBits {
    // Core Vulkan 1.0
    pub depth_bias_clamp: bool,
    pub depth_bounds: bool,
    pub depth_clamp: bool,
    pub dual_src_blend: bool,
    pub fill_mode_non_solid: bool,
    pub fragment_stores_and_atomics: bool,
    pub full_draw_index_uint32: bool,
    pub geometry_shader: bool,
    pub image_cube_array: bool,
    pub independent_blend: bool,
    pub logic_op: bool,
    pub multi_draw_indirect: bool,
    pub multi_viewport: bool,
    pub occlusion_query_precise: bool,
    pub pipeline_statistics_query: bool,
    pub robust_buffer_access: bool,
    pub sample_rate_shading: bool,
    pub sampler_anisotropy: bool,
    pub shader_clip_distance: bool,
    pub shader_cull_distance: bool,
    pub shader_image_gather_extended: bool,
    pub shader_int16: bool,
    pub shader_int64: bool,
    pub shader_sampled_image_array_dynamic_indexing: bool,
    pub sparse_binding: bool,
    pub sparse_residency_buffer: bool,
    pub sparse_residency_image_2d: bool,
    pub tessellation_shader: bool,
    pub texture_compression_bc: bool,
    pub wide_lines: bool,

    // Vulkan 1.1
    pub vk11_shader_draw_parameters: bool,
    pub vk11_storage_buffer_16bit_access: bool,

    // Vulkan 1.2
    pub vk12_buffer_device_address: bool,
    pub vk12_descriptor_indexing: bool,
    pub vk12_storage_buffer_8bit_access: bool,
    pub vk12_descriptor_binding_sampled_image_update_after_bind: bool,
    pub vk12_descriptor_binding_update_unused_while_pending: bool,
    pub vk12_descriptor_binding_partially_bound: bool,
    pub vk12_draw_indirect_count: bool,
    pub vk12_host_query_reset: bool,
    pub vk12_runtime_descriptor_array: bool,
    pub vk12_sampler_mirror_clamp_to_edge: bool,
    pub vk12_scalar_block_layout: bool,
    pub vk12_shader_float16: bool,
    pub vk12_shader_int8: bool,
    pub vk12_timeline_semaphore: bool,
    pub vk12_uniform_buffer_standard_layout: bool,
    pub vk12_vulkan_memory_model: bool,

    // Vulkan 1.3
    pub vk13_inline_uniform_block: bool,
    pub vk13_compute_full_subgroups: bool,
    pub vk13_dynamic_rendering: bool,
    pub vk13_maintenance4: bool,
    pub vk13_shader_demote_to_helper_invocation: bool,
    pub vk13_shader_zero_initialize_workgroup_memory: bool,
    pub vk13_subgroup_size_control: bool,
    pub vk13_synchronization2: bool,

    // Extensions
    pub ext_depth_clip_enable: bool,
    pub ext_robust_buffer_access2: bool,
    pub ext_robust_image_access2: bool,
    pub ext_null_descriptor: bool,
    pub ext_transform_feedback: bool,
    pub ext_geometry_streams: bool,
    pub khr_maintenance5: bool,
    pub khr_maintenance6: bool,
}

/// Raw properties, extensions and feature bits queried from a live Vulkan physical device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawVulkanCapsSnapshot {
    pub api_major: u32,
    pub api_minor: u32,
    pub max_push_constants_size: u32,
    pub extensions: Vec<String>,
    pub features: RawVulkanFeatureBits,
}

impl RawVulkanCapsSnapshot {
    /// Convert the raw measurement into normalized [`VulkanCaps`].
    pub fn into_vulkan_caps(mut self) -> VulkanCaps {
        self.extensions.retain(|e| !e.is_empty());
        self.extensions.sort();
        self.extensions.dedup();
        let supported_features = collect_supported_features(&self.features);
        VulkanCaps {
            api_major: self.api_major,
            api_minor: self.api_minor,
            max_push_constants_size: self.max_push_constants_size,
            extensions: self.extensions,
            supported_features,
        }
    }
}

/// Emit canonical `<struct>.<member>` feature names for every `true` bit.
pub fn collect_supported_features(f: &RawVulkanFeatureBits) -> Vec<String> {
    let entries: &[(&str, bool)] = &[
        ("core.depthBiasClamp", f.depth_bias_clamp),
        ("core.depthBounds", f.depth_bounds),
        ("core.depthClamp", f.depth_clamp),
        ("core.dualSrcBlend", f.dual_src_blend),
        ("core.fillModeNonSolid", f.fill_mode_non_solid),
        ("core.fragmentStoresAndAtomics", f.fragment_stores_and_atomics),
        ("core.fullDrawIndexUint32", f.full_draw_index_uint32),
        ("core.geometryShader", f.geometry_shader),
        ("core.imageCubeArray", f.image_cube_array),
        ("core.independentBlend", f.independent_blend),
        ("core.logicOp", f.logic_op),
        ("core.multiDrawIndirect", f.multi_draw_indirect),
        ("core.multiViewport", f.multi_viewport),
        ("core.occlusionQueryPrecise", f.occlusion_query_precise),
        ("core.pipelineStatisticsQuery", f.pipeline_statistics_query),
        ("core.robustBufferAccess", f.robust_buffer_access),
        ("core.sampleRateShading", f.sample_rate_shading),
        ("core.samplerAnisotropy", f.sampler_anisotropy),
        ("core.shaderClipDistance", f.shader_clip_distance),
        ("core.shaderCullDistance", f.shader_cull_distance),
        ("core.shaderImageGatherExtended", f.shader_image_gather_extended),
        ("core.shaderInt16", f.shader_int16),
        ("core.shaderInt64", f.shader_int64),
        (
            "core.shaderSampledImageArrayDynamicIndexing",
            f.shader_sampled_image_array_dynamic_indexing,
        ),
        ("core.sparseBinding", f.sparse_binding),
        ("core.sparseResidencyBuffer", f.sparse_residency_buffer),
        ("core.sparseResidencyImage2D", f.sparse_residency_image_2d),
        ("core.tessellationShader", f.tessellation_shader),
        ("core.textureCompressionBC", f.texture_compression_bc),
        ("core.wideLines", f.wide_lines),
        ("vk11.shaderDrawParameters", f.vk11_shader_draw_parameters),
        ("vk11.storageBuffer16BitAccess", f.vk11_storage_buffer_16bit_access),
        ("vk12.bufferDeviceAddress", f.vk12_buffer_device_address),
        ("vk12.descriptorIndexing", f.vk12_descriptor_indexing),
        ("vk12.storageBuffer8BitAccess", f.vk12_storage_buffer_8bit_access),
        (
            "vk12.descriptorBindingSampledImageUpdateAfterBind",
            f.vk12_descriptor_binding_sampled_image_update_after_bind,
        ),
        (
            "vk12.descriptorBindingUpdateUnusedWhilePending",
            f.vk12_descriptor_binding_update_unused_while_pending,
        ),
        (
            "vk12.descriptorBindingPartiallyBound",
            f.vk12_descriptor_binding_partially_bound,
        ),
        ("vk12.drawIndirectCount", f.vk12_draw_indirect_count),
        ("vk12.hostQueryReset", f.vk12_host_query_reset),
        ("vk12.runtimeDescriptorArray", f.vk12_runtime_descriptor_array),
        ("vk12.samplerMirrorClampToEdge", f.vk12_sampler_mirror_clamp_to_edge),
        ("vk12.scalarBlockLayout", f.vk12_scalar_block_layout),
        ("vk12.shaderFloat16", f.vk12_shader_float16),
        ("vk12.shaderInt8", f.vk12_shader_int8),
        ("vk12.timelineSemaphore", f.vk12_timeline_semaphore),
        (
            "vk12.uniformBufferStandardLayout",
            f.vk12_uniform_buffer_standard_layout,
        ),
        ("vk12.vulkanMemoryModel", f.vk12_vulkan_memory_model),
        ("vk13.inlineUniformBlock", f.vk13_inline_uniform_block),
        ("vk13.computeFullSubgroups", f.vk13_compute_full_subgroups),
        ("vk13.dynamicRendering", f.vk13_dynamic_rendering),
        ("vk13.maintenance4", f.vk13_maintenance4),
        (
            "vk13.shaderDemoteToHelperInvocation",
            f.vk13_shader_demote_to_helper_invocation,
        ),
        (
            "vk13.shaderZeroInitializeWorkgroupMemory",
            f.vk13_shader_zero_initialize_workgroup_memory,
        ),
        ("vk13.subgroupSizeControl", f.vk13_subgroup_size_control),
        ("vk13.synchronization2", f.vk13_synchronization2),
        ("extDepthClipEnable.depthClipEnable", f.ext_depth_clip_enable),
        ("extRobustness2.robustBufferAccess2", f.ext_robust_buffer_access2),
        ("extRobustness2.robustImageAccess2", f.ext_robust_image_access2),
        ("extRobustness2.nullDescriptor", f.ext_null_descriptor),
        ("extTransformFeedback.transformFeedback", f.ext_transform_feedback),
        ("extTransformFeedback.geometryStreams", f.ext_geometry_streams),
        ("khrMaintenance5.maintenance5", f.khr_maintenance5),
        ("khrMaintenance6.maintenance6", f.khr_maintenance6),
    ];
    entries
        .iter()
        .filter(|(_, supported)| *supported)
        .map(|&(name, _)| name.to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lunet_pc_runtime::backend::{
        DXVK_REQUIRED_EXTENSIONS, DXVK_REQUIRED_FEATURES, VKD3D_SPARSE_FEATURES, dxvk_gap,
    };

    fn all_true_features() -> RawVulkanFeatureBits {
        RawVulkanFeatureBits {
            depth_bias_clamp: true,
            depth_bounds: true,
            depth_clamp: true,
            dual_src_blend: true,
            fill_mode_non_solid: true,
            fragment_stores_and_atomics: true,
            full_draw_index_uint32: true,
            geometry_shader: true,
            image_cube_array: true,
            independent_blend: true,
            logic_op: true,
            multi_draw_indirect: true,
            multi_viewport: true,
            occlusion_query_precise: true,
            pipeline_statistics_query: true,
            robust_buffer_access: true,
            sample_rate_shading: true,
            sampler_anisotropy: true,
            shader_clip_distance: true,
            shader_cull_distance: true,
            shader_image_gather_extended: true,
            shader_int16: true,
            shader_int64: true,
            shader_sampled_image_array_dynamic_indexing: true,
            sparse_binding: true,
            sparse_residency_buffer: true,
            sparse_residency_image_2d: true,
            tessellation_shader: true,
            texture_compression_bc: true,
            wide_lines: true,
            vk11_shader_draw_parameters: true,
            vk11_storage_buffer_16bit_access: true,
            vk12_buffer_device_address: true,
            vk12_descriptor_indexing: true,
            vk12_storage_buffer_8bit_access: true,
            vk12_descriptor_binding_sampled_image_update_after_bind: true,
            vk12_descriptor_binding_update_unused_while_pending: true,
            vk12_descriptor_binding_partially_bound: true,
            vk12_draw_indirect_count: true,
            vk12_host_query_reset: true,
            vk12_runtime_descriptor_array: true,
            vk12_sampler_mirror_clamp_to_edge: true,
            vk12_scalar_block_layout: true,
            vk12_shader_float16: true,
            vk12_shader_int8: true,
            vk12_timeline_semaphore: true,
            vk12_uniform_buffer_standard_layout: true,
            vk12_vulkan_memory_model: true,
            vk13_inline_uniform_block: true,
            vk13_compute_full_subgroups: true,
            vk13_dynamic_rendering: true,
            vk13_maintenance4: true,
            vk13_shader_demote_to_helper_invocation: true,
            vk13_shader_zero_initialize_workgroup_memory: true,
            vk13_subgroup_size_control: true,
            vk13_synchronization2: true,
            ext_depth_clip_enable: true,
            ext_robust_buffer_access2: true,
            ext_robust_image_access2: true,
            ext_null_descriptor: true,
            ext_transform_feedback: true,
            ext_geometry_streams: true,
            khr_maintenance5: true,
            khr_maintenance6: true,
        }
    }

    #[test]
    fn collector_covers_every_dxvk_and_vkd3d_feature_name() {
        let caps = RawVulkanCapsSnapshot {
            api_major: 1,
            api_minor: 4,
            max_push_constants_size: 256,
            extensions: DXVK_REQUIRED_EXTENSIONS
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            features: all_true_features(),
        }
        .into_vulkan_caps();
        let gap = dxvk_gap(&caps);
        assert!(gap.is_suitable(), "unexpected dxvk gap: {gap:?}");
        for req in DXVK_REQUIRED_FEATURES {
            assert!(
                caps.supported_features.iter().any(|f| f == req),
                "missing DXVK feature mapping: {req}"
            );
        }
        for sparse in VKD3D_SPARSE_FEATURES {
            assert!(
                caps.supported_features.iter().any(|f| f == sparse),
                "missing VKD3D sparse feature mapping: {sparse}"
            );
        }
    }

    #[test]
    fn empty_snapshot_stays_honestly_unsuitable() {
        let caps = RawVulkanCapsSnapshot::default().into_vulkan_caps();
        let gap = dxvk_gap(&caps);
        assert!(!gap.is_suitable());
        assert!(gap.api_too_old);
        assert!(gap.push_constants_too_small);
        assert_eq!(gap.missing_extensions.len(), DXVK_REQUIRED_EXTENSIONS.len());
        assert_eq!(gap.missing_features.len(), DXVK_REQUIRED_FEATURES.len());
    }
}
