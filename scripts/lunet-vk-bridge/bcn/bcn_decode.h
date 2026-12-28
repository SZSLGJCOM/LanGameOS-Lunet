/* SPDX-License-Identifier: MIT
 *
 * Clean-room GPU Compute BC1–BC7 texture decompression engine for Lunet's
 * Vendor-Vulkan Bridge (`lunet-vk-host`).
 *
 * Contract shared between `scripts/lunet-vk-bridge/bcn/bcn_decode.c` and
 * `scripts/lunet-vk-bridge/vk_bridge_host.c`.
 */
#ifndef LUNET_VK_BRIDGE_BCN_DECODE_H
#define LUNET_VK_BRIDGE_BCN_DECODE_H

#include <stdbool.h>
#include <stdint.h>
#include <vulkan/vulkan.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct LunetBcnContext LunetBcnContext;

/* Returns true if `fmt` is any Vulkan BC1..BC7 compressed format (131..146). */
bool lunet_bcn_is_bc_format(VkFormat fmt);

/*
 * Returns the uncompressed GPU-native backing format used on hosts lacking
 * hardware textureCompressionBC:
 *   - BC1/BC2/BC3/BC7 UNORM -> VK_FORMAT_R8G8B8A8_UNORM
 *   - BC1/BC2/BC3/BC7 SRGB  -> VK_FORMAT_R8G8B8A8_SRGB
 *   - BC4 UNORM             -> VK_FORMAT_R8_UNORM (or R8G8B8A8_UNORM fallback)
 *   - BC4 SNORM             -> VK_FORMAT_R8_SNORM (or R8G8B8A8_SNORM fallback)
 *   - BC5 UNORM             -> VK_FORMAT_R8G8_UNORM (or R8G8B8A8_UNORM fallback)
 *   - BC5 SNORM             -> VK_FORMAT_R8G8_SNORM (or R8G8B8A8_SNORM fallback)
 *   - BC6H UFLOAT / SFLOAT  -> VK_FORMAT_R16G16B16A16_SFLOAT
 * Returns `fmt` unchanged if `fmt` is not a BC format.
 */
VkFormat lunet_bcn_backing_format(VkFormat fmt);

/*
 * Returns the storage-compatible UNORM/UINT/SFLOAT format used for `imageStore()`
 * inside the compute shader (since SRGB formats cannot have STORAGE_BIT directly):
 *   - BC1/BC2/BC3/BC7 UNORM or SRGB -> VK_FORMAT_R8G8B8A8_UNORM
 *   - BC4 UNORM                     -> VK_FORMAT_R8_UNORM
 *   - BC4 SNORM                     -> VK_FORMAT_R8_SNORM
 *   - BC5 UNORM                     -> VK_FORMAT_R8G8_UNORM
 *   - BC5 SNORM                     -> VK_FORMAT_R8G8_SNORM
 *   - BC6H UFLOAT / SFLOAT          -> VK_FORMAT_R16G16B16A16_SFLOAT
 * (Backing image MUST be created with VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT and
 *  VK_IMAGE_USAGE_STORAGE_BIT whenever `lunet_bcn_is_bc_format(orig_fmt)` is true.)
 */
VkFormat lunet_bcn_storage_format(VkFormat fmt);

/* Bytes per 4x4 block: 8 for BC1/BC4, 16 for BC2/BC3/BC5/BC6H/BC7, 0 otherwise. */
uint32_t lunet_bcn_block_bytes(VkFormat fmt);

/* Initialize compute pipelines, descriptor pool/layout, and shader modules on `device`. */
VkResult lunet_bcn_init(
    VkDevice device,
    PFN_vkGetDeviceProcAddr gdpa,
    LunetBcnContext **out_ctx);

/*
 * Enable AFBC-preserving staging decode on 2D BCn textures: compute shaders write into a
 * tiny reusable DEVICE_LOCAL staging image (STORAGE_BIT | TRANSFER_SRC_BIT) and copy via
 * vkCmdCopyImage into the final texture so the destination image never needs STORAGE_BIT
 * or forced MUTABLE_FORMAT_BIT (preserving Arm Mali AFBC hardware texture compression).
 */
void lunet_bcn_enable_staging(
    LunetBcnContext *ctx,
    const VkPhysicalDeviceMemoryProperties *mem_props);

bool lunet_bcn_supports_staging(const LunetBcnContext *ctx);

/* Destroy all Vulkan objects owned by `ctx` (safe to pass NULL). */
void lunet_bcn_destroy(LunetBcnContext *ctx);

/*
 * Record in-stream GPU compute decompression for `vkCmdCopyBufferToImage` when
 * `dstImage` was created with original BC format `bc_format` and backed by an
 * uncompressed image of `extent` (`mipLevels`, `arrayLayers`).
 *
 * When `use_staging` is true (and `lunet_bcn_enable_staging` was called), decodes into a
 * reusable staging image and copies into `dstImage` via `vkCmdCopyImage` so `dstImage`
 * retains native AFBC compression and requires zero layout transitions or per-slice views.
 * Otherwise writes directly via `imageStore()` (for 3D or STORAGE_BIT images).
 */
VkResult lunet_bcn_cmd_decode_buffer_to_image_ex(
    LunetBcnContext *ctx,
    VkCommandBuffer cmd,
    VkBuffer src_buffer,
    VkDeviceSize src_buffer_size,
    VkImage dst_image,
    VkFormat bc_format,
    VkImageLayout dst_layout,
    VkExtent3D base_extent,
    uint32_t region_count,
    const VkBufferImageCopy *regions,
    bool use_staging);

VkResult lunet_bcn_cmd_decode_buffer_to_image(
    LunetBcnContext *ctx,
    VkCommandBuffer cmd,
    VkBuffer src_buffer,
    VkDeviceSize src_buffer_size,
    VkImage dst_image,
    VkFormat bc_format,
    VkImageLayout dst_layout,
    VkExtent3D base_extent,
    uint32_t region_count,
    const VkBufferImageCopy *regions);

/*
 * Reclaim temporary descriptor sets / storage VkImageViews queued during earlier
 * command buffer recordings. Call after fences complete or on device idle.
 */
void lunet_bcn_gc_views(LunetBcnContext *ctx);
size_t lunet_bcn_pool_count(const LunetBcnContext *ctx);
size_t lunet_bcn_pending_view_count(const LunetBcnContext *ctx);

#ifdef __cplusplus
}
#endif

#endif /* LUNET_VK_BRIDGE_BCN_DECODE_H */
