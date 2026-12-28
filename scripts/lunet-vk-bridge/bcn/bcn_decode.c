/* SPDX-License-Identifier: MIT
 *
 * Clean-room GPU Compute BC1-BC7 texture decompression engine for Lunet's
 * Vendor-Vulkan Bridge (`lunet-vk-host`).
 *
 * Implements the public contract in `bcn_decode.h`.
 */
#include "bcn_decode.h"
#include "bcn_spv.h"

#include <pthread.h>
#include <stdlib.h>
#include <string.h>

#define LUNET_BCN_POOL_SETS_PER_CHUNK 4096u
#define LUNET_BCN_MAX_POOLS_KEPT      4u
#define LUNET_BCN_SSBO_ALIGN          256u
#define LUNET_BCN_STAGING_MIN_DIM     256u
#define LUNET_BCN_STAGING_MAX_DIM     2048u
#define LUNET_BCN_STAGING_BUCKETS     6u

typedef struct LunetBcnStagingImg {
    VkFormat       format;
    uint32_t       width;
    uint32_t       height;
    VkImage        image;
    VkDeviceMemory memory;
    VkImageView    view;
} LunetBcnStagingImg;

enum LunetBcnPipeId {
    LUNET_BCN_PIPE_BC123 = 0,
    LUNET_BCN_PIPE_BC4_UNORM,
    LUNET_BCN_PIPE_BC4_SNORM,
    LUNET_BCN_PIPE_BC5_UNORM,
    LUNET_BCN_PIPE_BC5_SNORM,
    LUNET_BCN_PIPE_BC6H,
    LUNET_BCN_PIPE_BC7,
    LUNET_BCN_PIPE_COUNT
};

typedef struct LunetBcnPushConstants {
    uint32_t srcByteOffset;
    uint32_t rowStrideBlocks;
    int32_t  dstOffX;
    int32_t  dstOffY;
    uint32_t widthTexels;
    uint32_t heightTexels;
    uint32_t modeFlags;
} LunetBcnPushConstants;

struct LunetBcnContext {
    VkDevice device;

    /* Device dispatch table loaded strictly via caller-supplied gdpa. */
    PFN_vkCreateShaderModule        CreateShaderModule;
    PFN_vkDestroyShaderModule       DestroyShaderModule;
    PFN_vkCreateDescriptorSetLayout CreateDescriptorSetLayout;
    PFN_vkDestroyDescriptorSetLayout DestroyDescriptorSetLayout;
    PFN_vkCreatePipelineLayout      CreatePipelineLayout;
    PFN_vkDestroyPipelineLayout     DestroyPipelineLayout;
    PFN_vkCreateComputePipelines    CreateComputePipelines;
    PFN_vkDestroyPipeline           DestroyPipeline;
    PFN_vkCreateDescriptorPool      CreateDescriptorPool;
    PFN_vkDestroyDescriptorPool     DestroyDescriptorPool;
    PFN_vkResetDescriptorPool       ResetDescriptorPool;
    PFN_vkAllocateDescriptorSets    AllocateDescriptorSets;
    PFN_vkUpdateDescriptorSets      UpdateDescriptorSets;
    PFN_vkCreateImageView           CreateImageView;
    PFN_vkDestroyImageView          DestroyImageView;
    PFN_vkCmdPipelineBarrier        CmdPipelineBarrier;
    PFN_vkCmdBindPipeline           CmdBindPipeline;
    PFN_vkCmdBindDescriptorSets     CmdBindDescriptorSets;
    PFN_vkCmdPushConstants          CmdPushConstants;
    PFN_vkCmdDispatch               CmdDispatch;

    /* Optional staging-image functions for AFBC-preserving 2D decode. */
    PFN_vkCreateImage                CreateImage;
    PFN_vkDestroyImage               DestroyImage;
    PFN_vkGetImageMemoryRequirements GetImageMemoryRequirements;
    PFN_vkAllocateMemory             AllocateMemory;
    PFN_vkFreeMemory                 FreeMemory;
    PFN_vkBindImageMemory            BindImageMemory;
    PFN_vkCmdCopyImage               CmdCopyImage;
    bool                             staging_enabled;
    VkPhysicalDeviceMemoryProperties mem_props;

    VkDescriptorSetLayout set_layout;
    VkPipelineLayout      pipe_layout;
    VkPipeline            pipelines[LUNET_BCN_PIPE_COUNT];

    /* Synchronizes descriptor pool allocation/growth, staging images, and deferred views. */
    pthread_mutex_t lock;

    VkDescriptorPool *pools;
    size_t            pool_count;
    size_t            pool_cap;
    size_t            active_pool;

    VkImageView      *pending_views;
    size_t            view_count;
    size_t            view_cap;

    LunetBcnStagingImg  staging[LUNET_BCN_STAGING_BUCKETS];
    LunetBcnStagingImg *retired_staging;
    size_t              retired_count;
    size_t              retired_cap;
};

bool lunet_bcn_is_bc_format(VkFormat fmt) {
    switch (fmt) {
    case VK_FORMAT_BC1_RGB_UNORM_BLOCK:
    case VK_FORMAT_BC1_RGB_SRGB_BLOCK:
    case VK_FORMAT_BC1_RGBA_UNORM_BLOCK:
    case VK_FORMAT_BC1_RGBA_SRGB_BLOCK:
    case VK_FORMAT_BC2_UNORM_BLOCK:
    case VK_FORMAT_BC2_SRGB_BLOCK:
    case VK_FORMAT_BC3_UNORM_BLOCK:
    case VK_FORMAT_BC3_SRGB_BLOCK:
    case VK_FORMAT_BC4_UNORM_BLOCK:
    case VK_FORMAT_BC4_SNORM_BLOCK:
    case VK_FORMAT_BC5_UNORM_BLOCK:
    case VK_FORMAT_BC5_SNORM_BLOCK:
    case VK_FORMAT_BC6H_UFLOAT_BLOCK:
    case VK_FORMAT_BC6H_SFLOAT_BLOCK:
    case VK_FORMAT_BC7_UNORM_BLOCK:
    case VK_FORMAT_BC7_SRGB_BLOCK:
        return true;
    default:
        return false;
    }
}

VkFormat lunet_bcn_backing_format(VkFormat fmt) {
    switch (fmt) {
    case VK_FORMAT_BC1_RGB_UNORM_BLOCK:
    case VK_FORMAT_BC1_RGBA_UNORM_BLOCK:
    case VK_FORMAT_BC2_UNORM_BLOCK:
    case VK_FORMAT_BC3_UNORM_BLOCK:
    case VK_FORMAT_BC7_UNORM_BLOCK:
        return VK_FORMAT_R8G8B8A8_UNORM;

    case VK_FORMAT_BC1_RGB_SRGB_BLOCK:
    case VK_FORMAT_BC1_RGBA_SRGB_BLOCK:
    case VK_FORMAT_BC2_SRGB_BLOCK:
    case VK_FORMAT_BC3_SRGB_BLOCK:
    case VK_FORMAT_BC7_SRGB_BLOCK:
        return VK_FORMAT_R8G8B8A8_SRGB;

    case VK_FORMAT_BC4_UNORM_BLOCK:
        return VK_FORMAT_R8_UNORM;
    case VK_FORMAT_BC4_SNORM_BLOCK:
        return VK_FORMAT_R8_SNORM;
    case VK_FORMAT_BC5_UNORM_BLOCK:
        return VK_FORMAT_R8G8_UNORM;
    case VK_FORMAT_BC5_SNORM_BLOCK:
        return VK_FORMAT_R8G8_SNORM;

    case VK_FORMAT_BC6H_UFLOAT_BLOCK:
    case VK_FORMAT_BC6H_SFLOAT_BLOCK:
        return VK_FORMAT_R16G16B16A16_SFLOAT;

    default:
        return fmt;
    }
}

VkFormat lunet_bcn_storage_format(VkFormat fmt) {
    switch (fmt) {
    case VK_FORMAT_BC1_RGB_UNORM_BLOCK:
    case VK_FORMAT_BC1_RGB_SRGB_BLOCK:
    case VK_FORMAT_BC1_RGBA_UNORM_BLOCK:
    case VK_FORMAT_BC1_RGBA_SRGB_BLOCK:
    case VK_FORMAT_BC2_UNORM_BLOCK:
    case VK_FORMAT_BC2_SRGB_BLOCK:
    case VK_FORMAT_BC3_UNORM_BLOCK:
    case VK_FORMAT_BC3_SRGB_BLOCK:
    case VK_FORMAT_BC7_UNORM_BLOCK:
    case VK_FORMAT_BC7_SRGB_BLOCK:
        return VK_FORMAT_R8G8B8A8_UNORM;

    case VK_FORMAT_BC4_UNORM_BLOCK:
        return VK_FORMAT_R8_UNORM;
    case VK_FORMAT_BC4_SNORM_BLOCK:
        return VK_FORMAT_R8_SNORM;
    case VK_FORMAT_BC5_UNORM_BLOCK:
        return VK_FORMAT_R8G8_UNORM;
    case VK_FORMAT_BC5_SNORM_BLOCK:
        return VK_FORMAT_R8G8_SNORM;

    case VK_FORMAT_BC6H_UFLOAT_BLOCK:
    case VK_FORMAT_BC6H_SFLOAT_BLOCK:
        return VK_FORMAT_R16G16B16A16_SFLOAT;

    default:
        return fmt;
    }
}

uint32_t lunet_bcn_block_bytes(VkFormat fmt) {
    switch (fmt) {
    case VK_FORMAT_BC1_RGB_UNORM_BLOCK:
    case VK_FORMAT_BC1_RGB_SRGB_BLOCK:
    case VK_FORMAT_BC1_RGBA_UNORM_BLOCK:
    case VK_FORMAT_BC1_RGBA_SRGB_BLOCK:
    case VK_FORMAT_BC4_UNORM_BLOCK:
    case VK_FORMAT_BC4_SNORM_BLOCK:
        return 8u;

    case VK_FORMAT_BC2_UNORM_BLOCK:
    case VK_FORMAT_BC2_SRGB_BLOCK:
    case VK_FORMAT_BC3_UNORM_BLOCK:
    case VK_FORMAT_BC3_SRGB_BLOCK:
    case VK_FORMAT_BC5_UNORM_BLOCK:
    case VK_FORMAT_BC5_SNORM_BLOCK:
    case VK_FORMAT_BC6H_UFLOAT_BLOCK:
    case VK_FORMAT_BC6H_SFLOAT_BLOCK:
    case VK_FORMAT_BC7_UNORM_BLOCK:
    case VK_FORMAT_BC7_SRGB_BLOCK:
        return 16u;

    default:
        return 0u;
    }
}

static bool select_pipeline_and_mode(
    VkFormat fmt,
    enum LunetBcnPipeId *out_pipe,
    uint32_t *out_mode)
{
    switch (fmt) {
    case VK_FORMAT_BC1_RGB_UNORM_BLOCK:
    case VK_FORMAT_BC1_RGB_SRGB_BLOCK:
        *out_pipe = LUNET_BCN_PIPE_BC123;
        *out_mode = 0u;
        return true;
    case VK_FORMAT_BC1_RGBA_UNORM_BLOCK:
    case VK_FORMAT_BC1_RGBA_SRGB_BLOCK:
        *out_pipe = LUNET_BCN_PIPE_BC123;
        *out_mode = 1u;
        return true;
    case VK_FORMAT_BC2_UNORM_BLOCK:
    case VK_FORMAT_BC2_SRGB_BLOCK:
        *out_pipe = LUNET_BCN_PIPE_BC123;
        *out_mode = 2u;
        return true;
    case VK_FORMAT_BC3_UNORM_BLOCK:
    case VK_FORMAT_BC3_SRGB_BLOCK:
        *out_pipe = LUNET_BCN_PIPE_BC123;
        *out_mode = 3u;
        return true;
    case VK_FORMAT_BC4_UNORM_BLOCK:
        *out_pipe = LUNET_BCN_PIPE_BC4_UNORM;
        *out_mode = 0u;
        return true;
    case VK_FORMAT_BC4_SNORM_BLOCK:
        *out_pipe = LUNET_BCN_PIPE_BC4_SNORM;
        *out_mode = 1u;
        return true;
    case VK_FORMAT_BC5_UNORM_BLOCK:
        *out_pipe = LUNET_BCN_PIPE_BC5_UNORM;
        *out_mode = 2u;
        return true;
    case VK_FORMAT_BC5_SNORM_BLOCK:
        *out_pipe = LUNET_BCN_PIPE_BC5_SNORM;
        *out_mode = 3u;
        return true;
    case VK_FORMAT_BC6H_UFLOAT_BLOCK:
        *out_pipe = LUNET_BCN_PIPE_BC6H;
        *out_mode = 0u;
        return true;
    case VK_FORMAT_BC6H_SFLOAT_BLOCK:
        *out_pipe = LUNET_BCN_PIPE_BC6H;
        *out_mode = 1u;
        return true;
    case VK_FORMAT_BC7_UNORM_BLOCK:
    case VK_FORMAT_BC7_SRGB_BLOCK:
        *out_pipe = LUNET_BCN_PIPE_BC7;
        *out_mode = 0u;
        return true;
    default:
        return false;
    }
}

static VkResult create_pool_chunk_locked(LunetBcnContext *ctx) {
    if (ctx->pool_count == ctx->pool_cap) {
        size_t new_cap = (ctx->pool_cap == 0) ? 4u : (ctx->pool_cap * 2u);
        VkDescriptorPool *np = (VkDescriptorPool *)realloc(
            ctx->pools, new_cap * sizeof(VkDescriptorPool));
        if (!np) {
            return VK_ERROR_OUT_OF_HOST_MEMORY;
        }
        ctx->pools = np;
        ctx->pool_cap = new_cap;
    }

    VkDescriptorPoolSize sizes[2];
    sizes[0].type = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    sizes[0].descriptorCount = LUNET_BCN_POOL_SETS_PER_CHUNK;
    sizes[1].type = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    sizes[1].descriptorCount = LUNET_BCN_POOL_SETS_PER_CHUNK;

    VkDescriptorPoolCreateInfo pci;
    memset(&pci, 0, sizeof(pci));
    pci.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO;
    pci.flags = VK_DESCRIPTOR_POOL_CREATE_FREE_DESCRIPTOR_SET_BIT;
    pci.maxSets = LUNET_BCN_POOL_SETS_PER_CHUNK;
    pci.poolSizeCount = 2u;
    pci.pPoolSizes = sizes;

    VkDescriptorPool pool = VK_NULL_HANDLE;
    VkResult res = ctx->CreateDescriptorPool(ctx->device, &pci, NULL, &pool);
    if (res != VK_SUCCESS) {
        return res;
    }

    ctx->pools[ctx->pool_count++] = pool;
    return VK_SUCCESS;
}

static VkResult alloc_descriptor_set_locked(
    LunetBcnContext *ctx,
    VkDescriptorSet *out_set)
{
    if (ctx->pool_count == 0) {
        VkResult res = create_pool_chunk_locked(ctx);
        if (res != VK_SUCCESS) {
            return res;
        }
        ctx->active_pool = 0;
    }

    for (;;) {
        VkDescriptorSetAllocateInfo ai;
        memset(&ai, 0, sizeof(ai));
        ai.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO;
        ai.descriptorPool = ctx->pools[ctx->active_pool];
        ai.descriptorSetCount = 1u;
        ai.pSetLayouts = &ctx->set_layout;

        VkResult res = ctx->AllocateDescriptorSets(ctx->device, &ai, out_set);
        if (res == VK_SUCCESS) {
            return VK_SUCCESS;
        }
        if (res != VK_ERROR_OUT_OF_POOL_MEMORY && res != VK_ERROR_FRAGMENTED_POOL) {
            return res;
        }

        if (ctx->active_pool + 1u < ctx->pool_count) {
            ctx->active_pool++;
        } else {
            res = create_pool_chunk_locked(ctx);
            if (res != VK_SUCCESS) {
                return res;
            }
            ctx->active_pool = ctx->pool_count - 1u;
        }
    }
}

static VkResult track_view_locked(LunetBcnContext *ctx, VkImageView view) {
    if (ctx->view_count == ctx->view_cap) {
        size_t new_cap = (ctx->view_cap == 0) ? 256u : (ctx->view_cap * 2u);
        VkImageView *nv = (VkImageView *)realloc(
            ctx->pending_views, new_cap * sizeof(VkImageView));
        if (!nv) {
            return VK_ERROR_OUT_OF_HOST_MEMORY;
        }
        ctx->pending_views = nv;
        ctx->view_cap = new_cap;
    }
    ctx->pending_views[ctx->view_count++] = view;
    return VK_SUCCESS;
}

static VkResult create_compute_pipeline(
    LunetBcnContext *ctx,
    const uint32_t *code,
    size_t code_bytes,
    VkPipeline *out_pipe)
{
    VkShaderModuleCreateInfo smci;
    memset(&smci, 0, sizeof(smci));
    smci.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
    smci.codeSize = code_bytes;
    smci.pCode = code;

    VkShaderModule mod = VK_NULL_HANDLE;
    VkResult res = ctx->CreateShaderModule(ctx->device, &smci, NULL, &mod);
    if (res != VK_SUCCESS) {
        return res;
    }

    VkComputePipelineCreateInfo cpci;
    memset(&cpci, 0, sizeof(cpci));
    cpci.sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO;
    cpci.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    cpci.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
    cpci.stage.module = mod;
    cpci.stage.pName = "main";
    cpci.layout = ctx->pipe_layout;

    res = ctx->CreateComputePipelines(ctx->device, VK_NULL_HANDLE, 1u, &cpci, NULL, out_pipe);
    ctx->DestroyShaderModule(ctx->device, mod, NULL);
    return res;
}

VkResult lunet_bcn_init(
    VkDevice device,
    PFN_vkGetDeviceProcAddr gdpa,
    LunetBcnContext **out_ctx)
{
    if (device == VK_NULL_HANDLE || !gdpa || !out_ctx) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    *out_ctx = NULL;

    LunetBcnContext *ctx = (LunetBcnContext *)calloc(1, sizeof(*ctx));
    if (!ctx) {
        return VK_ERROR_OUT_OF_HOST_MEMORY;
    }
    ctx->device = device;
    if (pthread_mutex_init(&ctx->lock, NULL) != 0) {
        free(ctx);
        return VK_ERROR_INITIALIZATION_FAILED;
    }

#define LOAD_DEV_FN(name)                                                       \
    do {                                                                        \
        ctx->name = (PFN_vk##name)gdpa(device, "vk" #name);                     \
        if (!ctx->name) {                                                       \
            pthread_mutex_destroy(&ctx->lock);                                  \
            free(ctx);                                                          \
            return VK_ERROR_INITIALIZATION_FAILED;                              \
        }                                                                       \
    } while (0)

    LOAD_DEV_FN(CreateShaderModule);
    LOAD_DEV_FN(DestroyShaderModule);
    LOAD_DEV_FN(CreateDescriptorSetLayout);
    LOAD_DEV_FN(DestroyDescriptorSetLayout);
    LOAD_DEV_FN(CreatePipelineLayout);
    LOAD_DEV_FN(DestroyPipelineLayout);
    LOAD_DEV_FN(CreateComputePipelines);
    LOAD_DEV_FN(DestroyPipeline);
    LOAD_DEV_FN(CreateDescriptorPool);
    LOAD_DEV_FN(DestroyDescriptorPool);
    LOAD_DEV_FN(ResetDescriptorPool);
    LOAD_DEV_FN(AllocateDescriptorSets);
    LOAD_DEV_FN(UpdateDescriptorSets);
    LOAD_DEV_FN(CreateImageView);
    LOAD_DEV_FN(DestroyImageView);
    LOAD_DEV_FN(CmdPipelineBarrier);
    LOAD_DEV_FN(CmdBindPipeline);
    LOAD_DEV_FN(CmdBindDescriptorSets);
    LOAD_DEV_FN(CmdPushConstants);
    LOAD_DEV_FN(CmdDispatch);
#undef LOAD_DEV_FN

    /* Optional staging-image dispatch functions for AFBC-preserving 2D decode. */
    ctx->CreateImage = (PFN_vkCreateImage)gdpa(device, "vkCreateImage");
    ctx->DestroyImage = (PFN_vkDestroyImage)gdpa(device, "vkDestroyImage");
    ctx->GetImageMemoryRequirements = (PFN_vkGetImageMemoryRequirements)gdpa(device, "vkGetImageMemoryRequirements");
    ctx->AllocateMemory = (PFN_vkAllocateMemory)gdpa(device, "vkAllocateMemory");
    ctx->FreeMemory = (PFN_vkFreeMemory)gdpa(device, "vkFreeMemory");
    ctx->BindImageMemory = (PFN_vkBindImageMemory)gdpa(device, "vkBindImageMemory");
    ctx->CmdCopyImage = (PFN_vkCmdCopyImage)gdpa(device, "vkCmdCopyImage");

    VkDescriptorSetLayoutBinding bindings[2];
    memset(bindings, 0, sizeof(bindings));
    bindings[0].binding = 0u;
    bindings[0].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    bindings[0].descriptorCount = 1u;
    bindings[0].stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;

    bindings[1].binding = 1u;
    bindings[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    bindings[1].descriptorCount = 1u;
    bindings[1].stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;

    VkDescriptorSetLayoutCreateInfo dslci;
    memset(&dslci, 0, sizeof(dslci));
    dslci.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO;
    dslci.bindingCount = 2u;
    dslci.pBindings = bindings;

    VkResult res = ctx->CreateDescriptorSetLayout(device, &dslci, NULL, &ctx->set_layout);
    if (res != VK_SUCCESS) {
        lunet_bcn_destroy(ctx);
        return res;
    }

    VkPushConstantRange pcr;
    memset(&pcr, 0, sizeof(pcr));
    pcr.stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;
    pcr.offset = 0u;
    pcr.size = (uint32_t)sizeof(LunetBcnPushConstants);

    VkPipelineLayoutCreateInfo plci;
    memset(&plci, 0, sizeof(plci));
    plci.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO;
    plci.setLayoutCount = 1u;
    plci.pSetLayouts = &ctx->set_layout;
    plci.pushConstantRangeCount = 1u;
    plci.pPushConstantRanges = &pcr;

    res = ctx->CreatePipelineLayout(device, &plci, NULL, &ctx->pipe_layout);
    if (res != VK_SUCCESS) {
        lunet_bcn_destroy(ctx);
        return res;
    }

    struct {
        enum LunetBcnPipeId id;
        const uint32_t     *code;
        size_t              bytes;
    } specs[LUNET_BCN_PIPE_COUNT] = {
        { LUNET_BCN_PIPE_BC123,     k_bcn_spv_bc123,     sizeof(k_bcn_spv_bc123)     },
        { LUNET_BCN_PIPE_BC4_UNORM, k_bcn_spv_bc4_unorm, sizeof(k_bcn_spv_bc4_unorm) },
        { LUNET_BCN_PIPE_BC4_SNORM, k_bcn_spv_bc4_snorm, sizeof(k_bcn_spv_bc4_snorm) },
        { LUNET_BCN_PIPE_BC5_UNORM, k_bcn_spv_bc5_unorm, sizeof(k_bcn_spv_bc5_unorm) },
        { LUNET_BCN_PIPE_BC5_SNORM, k_bcn_spv_bc5_snorm, sizeof(k_bcn_spv_bc5_snorm) },
        { LUNET_BCN_PIPE_BC6H,      k_bcn_spv_bc6h,      sizeof(k_bcn_spv_bc6h)      },
        { LUNET_BCN_PIPE_BC7,       k_bcn_spv_bc7,       sizeof(k_bcn_spv_bc7)       },
    };

    for (size_t i = 0; i < LUNET_BCN_PIPE_COUNT; i++) {
        res = create_compute_pipeline(ctx, specs[i].code, specs[i].bytes, &ctx->pipelines[specs[i].id]);
        if (res != VK_SUCCESS) {
            lunet_bcn_destroy(ctx);
            return res;
        }
    }

    /* Pre-warm one descriptor pool chunk so the hot path avoids initial creation. */
    pthread_mutex_lock(&ctx->lock);
    res = create_pool_chunk_locked(ctx);
    pthread_mutex_unlock(&ctx->lock);
    if (res != VK_SUCCESS) {
        lunet_bcn_destroy(ctx);
        return res;
    }

    *out_ctx = ctx;
    return VK_SUCCESS;
}

static int staging_bucket_for_format(VkFormat storage_fmt) {
    switch (storage_fmt) {
    case VK_FORMAT_R8G8B8A8_UNORM:     return 0;
    case VK_FORMAT_R8_UNORM:           return 1;
    case VK_FORMAT_R8_SNORM:           return 2;
    case VK_FORMAT_R8G8_UNORM:         return 3;
    case VK_FORMAT_R8G8_SNORM:         return 4;
    case VK_FORMAT_R16G16B16A16_SFLOAT:return 5;
    default:                           return -1;
    }
}

static uint32_t choose_staging_dim(uint32_t cur, uint32_t need) {
    if (need > LUNET_BCN_STAGING_MAX_DIM) need = LUNET_BCN_STAGING_MAX_DIM;
    uint32_t d = (cur >= need) ? cur : need;
    if (d < LUNET_BCN_STAGING_MIN_DIM) d = LUNET_BCN_STAGING_MIN_DIM;
    /* Round up to 64-texel (16-block) boundary to avoid frequent staging reallocations. */
    d = (d + 63u) & ~63u;
    if (d > LUNET_BCN_STAGING_MAX_DIM) d = LUNET_BCN_STAGING_MAX_DIM;
    return d;
}

static void destroy_staging_img(LunetBcnContext *ctx, LunetBcnStagingImg *st) {
    if (!st) return;
    if (st->view != VK_NULL_HANDLE) ctx->DestroyImageView(ctx->device, st->view, NULL);
    if (st->image != VK_NULL_HANDLE) ctx->DestroyImage(ctx->device, st->image, NULL);
    if (st->memory != VK_NULL_HANDLE) ctx->FreeMemory(ctx->device, st->memory, NULL);
    memset(st, 0, sizeof(*st));
}

static void retire_staging_locked(LunetBcnContext *ctx, const LunetBcnStagingImg *old) {
    if (!old || old->image == VK_NULL_HANDLE) return;
    if (ctx->retired_count == ctx->retired_cap) {
        size_t ncap = ctx->retired_cap ? ctx->retired_cap * 2u : 8u;
        LunetBcnStagingImg *nr = (LunetBcnStagingImg *)realloc(
            ctx->retired_staging, ncap * sizeof(*nr));
        if (!nr) {
            /* Worst-case OOM: leak deferred image until device destroy rather than UAF. */
            return;
        }
        ctx->retired_staging = nr;
        ctx->retired_cap = ncap;
    }
    ctx->retired_staging[ctx->retired_count++] = *old;
}

static uint32_t pick_dev_local_mtype(const VkPhysicalDeviceMemoryProperties *mp, uint32_t type_bits) {
    for (uint32_t i = 0; i < mp->memoryTypeCount; i++) {
        if ((type_bits & (1u << i)) &&
            (mp->memoryTypes[i].propertyFlags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT) &&
            !(mp->memoryTypes[i].propertyFlags & VK_MEMORY_PROPERTY_LAZILY_ALLOCATED_BIT)) {
            return i;
        }
    }
    return type_bits ? (uint32_t)__builtin_ctz(type_bits) : 0u;
}

static VkResult ensure_staging_locked(
    LunetBcnContext *ctx,
    VkFormat storage_fmt,
    uint32_t need_w,
    uint32_t need_h,
    VkImage *out_img,
    VkImageView *out_view,
    uint32_t *out_w,
    uint32_t *out_h)
{
    int bi = staging_bucket_for_format(storage_fmt);
    if (bi < 0 || !ctx->staging_enabled) return VK_ERROR_FORMAT_NOT_SUPPORTED;
    LunetBcnStagingImg *st = &ctx->staging[bi];
    uint32_t clamped_w = (need_w > LUNET_BCN_STAGING_MAX_DIM) ? LUNET_BCN_STAGING_MAX_DIM : need_w;
    uint32_t clamped_h = (need_h > LUNET_BCN_STAGING_MAX_DIM) ? LUNET_BCN_STAGING_MAX_DIM : need_h;

    if (st->image == VK_NULL_HANDLE || st->width < clamped_w || st->height < clamped_h) {
        uint32_t nw = choose_staging_dim(st->width, clamped_w);
        uint32_t nh = choose_staging_dim(st->height, clamped_h);

        VkImageCreateInfo ici;
        memset(&ici, 0, sizeof(ici));
        ici.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
        ici.imageType = VK_IMAGE_TYPE_2D;
        ici.format = storage_fmt;
        ici.extent.width = nw;
        ici.extent.height = nh;
        ici.extent.depth = 1u;
        ici.mipLevels = 1u;
        ici.arrayLayers = 1u;
        ici.samples = VK_SAMPLE_COUNT_1_BIT;
        ici.tiling = VK_IMAGE_TILING_OPTIMAL;
        ici.usage = VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
        ici.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
        ici.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;

        VkImage img = VK_NULL_HANDLE;
        VkResult r = ctx->CreateImage(ctx->device, &ici, NULL, &img);
        if (r != VK_SUCCESS) return r;

        VkMemoryRequirements mr;
        memset(&mr, 0, sizeof(mr));
        ctx->GetImageMemoryRequirements(ctx->device, img, &mr);

        VkMemoryAllocateInfo mai;
        memset(&mai, 0, sizeof(mai));
        mai.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO;
        mai.allocationSize = mr.size;
        mai.memoryTypeIndex = pick_dev_local_mtype(&ctx->mem_props, mr.memoryTypeBits);

        VkDeviceMemory mem = VK_NULL_HANDLE;
        r = ctx->AllocateMemory(ctx->device, &mai, NULL, &mem);
        if (r != VK_SUCCESS) {
            ctx->DestroyImage(ctx->device, img, NULL);
            return r;
        }
        r = ctx->BindImageMemory(ctx->device, img, mem, 0u);
        if (r != VK_SUCCESS) {
            ctx->FreeMemory(ctx->device, mem, NULL);
            ctx->DestroyImage(ctx->device, img, NULL);
            return r;
        }

        VkImageViewCreateInfo ivci;
        memset(&ivci, 0, sizeof(ivci));
        ivci.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
        ivci.image = img;
        ivci.viewType = VK_IMAGE_VIEW_TYPE_2D;
        ivci.format = storage_fmt;
        ivci.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
        ivci.subresourceRange.baseMipLevel = 0u;
        ivci.subresourceRange.levelCount = 1u;
        ivci.subresourceRange.baseArrayLayer = 0u;
        ivci.subresourceRange.layerCount = 1u;

        VkImageView view = VK_NULL_HANDLE;
        r = ctx->CreateImageView(ctx->device, &ivci, NULL, &view);
        if (r != VK_SUCCESS) {
            ctx->FreeMemory(ctx->device, mem, NULL);
            ctx->DestroyImage(ctx->device, img, NULL);
            return r;
        }

        if (st->image != VK_NULL_HANDLE) {
            retire_staging_locked(ctx, st);
        }
        st->format = storage_fmt;
        st->width = nw;
        st->height = nh;
        st->image = img;
        st->memory = mem;
        st->view = view;
    }

    *out_img = st->image;
    *out_view = st->view;
    *out_w = st->width;
    *out_h = st->height;
    return VK_SUCCESS;
}

void lunet_bcn_enable_staging(
    LunetBcnContext *ctx,
    const VkPhysicalDeviceMemoryProperties *mem_props)
{
    if (!ctx || !mem_props) return;
    if (!ctx->CreateImage || !ctx->DestroyImage || !ctx->GetImageMemoryRequirements ||
        !ctx->AllocateMemory || !ctx->FreeMemory || !ctx->BindImageMemory || !ctx->CmdCopyImage) {
        return;
    }
    pthread_mutex_lock(&ctx->lock);
    ctx->mem_props = *mem_props;
    ctx->staging_enabled = true;
    pthread_mutex_unlock(&ctx->lock);
}

bool lunet_bcn_supports_staging(const LunetBcnContext *ctx) {
    return ctx && ctx->staging_enabled;
}

size_t lunet_bcn_pool_count(const LunetBcnContext *ctx) {
    if (!ctx) return 0u;
    LunetBcnContext *m = (LunetBcnContext *)(uintptr_t)ctx;
    pthread_mutex_lock(&m->lock);
    size_t n = m->pool_count;
    pthread_mutex_unlock(&m->lock);
    return n;
}

size_t lunet_bcn_pending_view_count(const LunetBcnContext *ctx) {
    if (!ctx) return 0u;
    LunetBcnContext *m = (LunetBcnContext *)(uintptr_t)ctx;
    pthread_mutex_lock(&m->lock);
    size_t n = m->view_count;
    pthread_mutex_unlock(&m->lock);
    return n;
}

void lunet_bcn_gc_views(LunetBcnContext *ctx) {
    if (!ctx) {
        return;
    }

    pthread_mutex_lock(&ctx->lock);

    for (size_t i = 0; i < ctx->view_count; i++) {
        if (ctx->pending_views[i] != VK_NULL_HANDLE) {
            ctx->DestroyImageView(ctx->device, ctx->pending_views[i], NULL);
        }
    }
    ctx->view_count = 0;

    for (size_t i = 0; i < ctx->retired_count; i++) {
        destroy_staging_img(ctx, &ctx->retired_staging[i]);
    }
    ctx->retired_count = 0;

    /* Reset warm pools and destroy any burst-allocated excess pools. */
    for (size_t i = 0; i < ctx->pool_count; i++) {
        if (i < LUNET_BCN_MAX_POOLS_KEPT) {
            ctx->ResetDescriptorPool(ctx->device, ctx->pools[i], 0u);
        } else {
            ctx->DestroyDescriptorPool(ctx->device, ctx->pools[i], NULL);
            ctx->pools[i] = VK_NULL_HANDLE;
        }
    }
    if (ctx->pool_count > LUNET_BCN_MAX_POOLS_KEPT) {
        ctx->pool_count = LUNET_BCN_MAX_POOLS_KEPT;
    }
    ctx->active_pool = 0;

    pthread_mutex_unlock(&ctx->lock);
}

void lunet_bcn_destroy(LunetBcnContext *ctx) {
    if (!ctx) {
        return;
    }

    lunet_bcn_gc_views(ctx);

    pthread_mutex_lock(&ctx->lock);
    for (size_t i = 0; i < LUNET_BCN_STAGING_BUCKETS; i++) {
        destroy_staging_img(ctx, &ctx->staging[i]);
    }
    free(ctx->retired_staging);
    ctx->retired_staging = NULL;
    ctx->retired_count = 0;
    ctx->retired_cap = 0;

    for (size_t i = 0; i < ctx->pool_count; i++) {
        if (ctx->pools[i] != VK_NULL_HANDLE) {
            ctx->DestroyDescriptorPool(ctx->device, ctx->pools[i], NULL);
        }
    }
    free(ctx->pools);
    free(ctx->pending_views);
    ctx->pools = NULL;
    ctx->pending_views = NULL;
    ctx->pool_count = 0;
    ctx->pool_cap = 0;
    ctx->view_count = 0;
    ctx->view_cap = 0;
    pthread_mutex_unlock(&ctx->lock);

    for (size_t i = 0; i < LUNET_BCN_PIPE_COUNT; i++) {
        if (ctx->pipelines[i] != VK_NULL_HANDLE) {
            ctx->DestroyPipeline(ctx->device, ctx->pipelines[i], NULL);
        }
    }
    if (ctx->pipe_layout != VK_NULL_HANDLE) {
        ctx->DestroyPipelineLayout(ctx->device, ctx->pipe_layout, NULL);
    }
    if (ctx->set_layout != VK_NULL_HANDLE) {
        ctx->DestroyDescriptorSetLayout(ctx->device, ctx->set_layout, NULL);
    }

    pthread_mutex_destroy(&ctx->lock);
    free(ctx);
}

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
    bool use_staging)
{
    if (!ctx || cmd == VK_NULL_HANDLE || src_buffer == VK_NULL_HANDLE || dst_image == VK_NULL_HANDLE) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    if (region_count == 0u) {
        return VK_SUCCESS;
    }
    if (!regions) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }

    enum LunetBcnPipeId pipe_id = LUNET_BCN_PIPE_BC123;
    uint32_t mode_flags = 0u;
    if (!select_pipeline_and_mode(bc_format, &pipe_id, &mode_flags)) {
        return VK_ERROR_FORMAT_NOT_SUPPORTED;
    }

    const uint32_t block_bytes = lunet_bcn_block_bytes(bc_format);
    const VkFormat storage_fmt = lunet_bcn_storage_format(bc_format);
    const VkPipeline pipeline = ctx->pipelines[pipe_id];
    if (block_bytes == 0u || pipeline == VK_NULL_HANDLE) {
        return VK_ERROR_FORMAT_NOT_SUPPORTED;
    }

    /* Make any preceding host or GPU transfer writes to src_buffer visible to compute reads. */
    VkBufferMemoryBarrier buf_barrier;
    memset(&buf_barrier, 0, sizeof(buf_barrier));
    buf_barrier.sType = VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER;
    buf_barrier.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT | VK_ACCESS_HOST_WRITE_BIT;
    buf_barrier.dstAccessMask = VK_ACCESS_SHADER_READ_BIT;
    buf_barrier.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    buf_barrier.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    buf_barrier.buffer = src_buffer;
    buf_barrier.offset = 0u;
    buf_barrier.size = VK_WHOLE_SIZE;

    ctx->CmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, pipeline);

    /* AFBC-preserving 2D staging decode path: compute shader writes to a reusable DEVICE_LOCAL
     * staging image (STORAGE | TRANSFER_SRC), then vkCmdCopyImage copies into `dst_image`
     * (pure SAMPLED | TRANSFER_DST without STORAGE_BIT) so Arm Mali keeps AFBC compression. */
    if (use_staging && ctx->staging_enabled && base_extent.depth <= 1u) {
        uint32_t max_w = 0u, max_h = 0u;
        for (uint32_t r = 0u; r < region_count; r++) {
            const VkBufferImageCopy *reg = &regions[r];
            if (reg->imageExtent.width == 0u || reg->imageExtent.height == 0u) continue;
            if (reg->imageSubresource.layerCount == 0u) continue;
            if (reg->imageExtent.width > max_w) max_w = reg->imageExtent.width;
            if (reg->imageExtent.height > max_h) max_h = reg->imageExtent.height;
        }
        if (max_w == 0u || max_h == 0u) {
            return VK_SUCCESS;
        }

        VkImage st_img = VK_NULL_HANDLE;
        VkImageView st_view = VK_NULL_HANDLE;
        uint32_t st_w = 0u, st_h = 0u;
        pthread_mutex_lock(&ctx->lock);
        VkResult sres = ensure_staging_locked(
            ctx, storage_fmt, max_w, max_h, &st_img, &st_view, &st_w, &st_h);
        pthread_mutex_unlock(&ctx->lock);
        if (sres != VK_SUCCESS) {
            return sres;
        }

        VkImageLayout dst_copy_layout = dst_layout;
        if (dst_copy_layout == VK_IMAGE_LAYOUT_UNDEFINED) {
            VkImageMemoryBarrier dst_init;
            memset(&dst_init, 0, sizeof(dst_init));
            dst_init.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
            dst_init.srcAccessMask = 0u;
            dst_init.dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
            dst_init.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
            dst_init.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
            dst_init.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            dst_init.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            dst_init.image = dst_image;
            dst_init.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
            dst_init.subresourceRange.baseMipLevel = 0u;
            dst_init.subresourceRange.levelCount = VK_REMAINING_MIP_LEVELS;
            dst_init.subresourceRange.baseArrayLayer = 0u;
            dst_init.subresourceRange.layerCount = VK_REMAINING_ARRAY_LAYERS;
            ctx->CmdPipelineBarrier(
                cmd,
                VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                0u,
                0u, NULL,
                0u, NULL,
                1u, &dst_init);
            dst_copy_layout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
        }

        bool buf_barrier_emitted = false;
        for (uint32_t r = 0u; r < region_count; r++) {
            const VkBufferImageCopy *reg = &regions[r];
            const uint32_t copy_w = reg->imageExtent.width;
            const uint32_t copy_h = reg->imageExtent.height;
            const uint32_t slice_count = reg->imageSubresource.layerCount;
            if (copy_w == 0u || copy_h == 0u || slice_count == 0u) {
                continue;
            }
            const uint32_t base_slice = reg->imageSubresource.baseArrayLayer;
            const uint32_t row_texels = (reg->bufferRowLength != 0u) ? reg->bufferRowLength : copy_w;
            const uint32_t col_texels = (reg->bufferImageHeight != 0u) ? reg->bufferImageHeight : copy_h;
            const uint32_t row_blocks = (row_texels + 3u) >> 2u;
            const uint32_t col_blocks = (col_texels + 3u) >> 2u;
            const VkDeviceSize slice_stride_bytes =
                (VkDeviceSize)row_blocks * (VkDeviceSize)col_blocks * (VkDeviceSize)block_bytes;

            for (uint32_t s = 0u; s < slice_count; s++) {
                const VkDeviceSize slice_byte_offset =
                    reg->bufferOffset + (VkDeviceSize)s * slice_stride_bytes;

                for (uint32_t ty = 0u; ty < copy_h; ty += st_h) {
                    const uint32_t th = ((copy_h - ty) < st_h) ? (copy_h - ty) : st_h;
                    const uint32_t tile_blocks_y = (th + 3u) >> 2u;
                    for (uint32_t tx = 0u; tx < copy_w; tx += st_w) {
                        const uint32_t tw = ((copy_w - tx) < st_w) ? (copy_w - tx) : st_w;
                        const uint32_t tile_blocks_x = (tw + 3u) >> 2u;

                        const VkDeviceSize tile_byte_offset =
                            slice_byte_offset +
                            (((VkDeviceSize)(ty >> 2u) * (VkDeviceSize)row_blocks) +
                             (VkDeviceSize)(tx >> 2u)) * (VkDeviceSize)block_bytes;
                        const VkDeviceSize aligned_offset =
                            tile_byte_offset & ~(VkDeviceSize)(LUNET_BCN_SSBO_ALIGN - 1u);
                        const uint32_t byte_delta = (uint32_t)(tile_byte_offset - aligned_offset);
                        const VkDeviceSize needed_bytes =
                            (VkDeviceSize)byte_delta +
                            (((VkDeviceSize)(tile_blocks_y - 1u) * (VkDeviceSize)row_blocks +
                              (VkDeviceSize)tile_blocks_x) * (VkDeviceSize)block_bytes);

                        VkDeviceSize bind_range = needed_bytes;
                        if (src_buffer_size != 0u && src_buffer_size != VK_WHOLE_SIZE) {
                            if (aligned_offset >= src_buffer_size) {
                                return VK_ERROR_OUT_OF_DEVICE_MEMORY;
                            }
                            const VkDeviceSize avail = src_buffer_size - aligned_offset;
                            if (bind_range > avail) {
                                bind_range = avail;
                            }
                        }

                        /* Prepare staging image for compute write (UNDEFINED discards stale contents). */
                        VkImageMemoryBarrier st_pre;
                        memset(&st_pre, 0, sizeof(st_pre));
                        st_pre.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
                        st_pre.srcAccessMask = VK_ACCESS_TRANSFER_READ_BIT | VK_ACCESS_SHADER_WRITE_BIT;
                        st_pre.dstAccessMask = VK_ACCESS_SHADER_WRITE_BIT;
                        st_pre.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
                        st_pre.newLayout = VK_IMAGE_LAYOUT_GENERAL;
                        st_pre.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        st_pre.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        st_pre.image = st_img;
                        st_pre.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
                        st_pre.subresourceRange.baseMipLevel = 0u;
                        st_pre.subresourceRange.levelCount = 1u;
                        st_pre.subresourceRange.baseArrayLayer = 0u;
                        st_pre.subresourceRange.layerCount = 1u;

                        VkPipelineStageFlags pre_src_stages =
                            VK_PIPELINE_STAGE_TRANSFER_BIT | VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT;
                        uint32_t bb_cnt = 0u;
                        const VkBufferMemoryBarrier *bb_ptr = NULL;
                        if (!buf_barrier_emitted) {
                            pre_src_stages |= VK_PIPELINE_STAGE_HOST_BIT;
                            bb_cnt = 1u;
                            bb_ptr = &buf_barrier;
                            buf_barrier_emitted = true;
                        }
                        ctx->CmdPipelineBarrier(
                            cmd,
                            pre_src_stages,
                            VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                            0u,
                            0u, NULL,
                            bb_cnt, bb_ptr,
                            1u, &st_pre);

                        VkDescriptorSet dset = VK_NULL_HANDLE;
                        pthread_mutex_lock(&ctx->lock);
                        VkResult res = alloc_descriptor_set_locked(ctx, &dset);
                        pthread_mutex_unlock(&ctx->lock);
                        if (res != VK_SUCCESS) {
                            return res;
                        }

                        VkDescriptorBufferInfo dbi;
                        memset(&dbi, 0, sizeof(dbi));
                        dbi.buffer = src_buffer;
                        dbi.offset = aligned_offset;
                        dbi.range = bind_range;

                        VkDescriptorImageInfo dii;
                        memset(&dii, 0, sizeof(dii));
                        dii.imageView = st_view;
                        dii.imageLayout = VK_IMAGE_LAYOUT_GENERAL;

                        VkWriteDescriptorSet writes[2];
                        memset(writes, 0, sizeof(writes));
                        writes[0].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                        writes[0].dstSet = dset;
                        writes[0].dstBinding = 0u;
                        writes[0].descriptorCount = 1u;
                        writes[0].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
                        writes[0].pBufferInfo = &dbi;

                        writes[1].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
                        writes[1].dstSet = dset;
                        writes[1].dstBinding = 1u;
                        writes[1].descriptorCount = 1u;
                        writes[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
                        writes[1].pImageInfo = &dii;

                        ctx->UpdateDescriptorSets(ctx->device, 2u, writes, 0u, NULL);

                        LunetBcnPushConstants pc;
                        pc.srcByteOffset = byte_delta;
                        pc.rowStrideBlocks = row_blocks;
                        pc.dstOffX = 0;
                        pc.dstOffY = 0;
                        pc.widthTexels = tw;
                        pc.heightTexels = th;
                        pc.modeFlags = mode_flags;

                        ctx->CmdBindDescriptorSets(
                            cmd, VK_PIPELINE_BIND_POINT_COMPUTE, ctx->pipe_layout,
                            0u, 1u, &dset, 0u, NULL);
                        ctx->CmdPushConstants(
                            cmd, ctx->pipe_layout, VK_SHADER_STAGE_COMPUTE_BIT,
                            0u, (uint32_t)sizeof(pc), &pc);
                        ctx->CmdDispatch(
                            cmd, (tile_blocks_x + 7u) >> 3u, (tile_blocks_y + 7u) >> 3u, 1u);

                        /* Transition staging image GENERAL -> TRANSFER_SRC_OPTIMAL and copy into AFBC dst. */
                        VkImageMemoryBarrier st_post;
                        memset(&st_post, 0, sizeof(st_post));
                        st_post.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
                        st_post.srcAccessMask = VK_ACCESS_SHADER_WRITE_BIT;
                        st_post.dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT;
                        st_post.oldLayout = VK_IMAGE_LAYOUT_GENERAL;
                        st_post.newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
                        st_post.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        st_post.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                        st_post.image = st_img;
                        st_post.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
                        st_post.subresourceRange.baseMipLevel = 0u;
                        st_post.subresourceRange.levelCount = 1u;
                        st_post.subresourceRange.baseArrayLayer = 0u;
                        st_post.subresourceRange.layerCount = 1u;
                        ctx->CmdPipelineBarrier(
                            cmd,
                            VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                            VK_PIPELINE_STAGE_TRANSFER_BIT,
                            0u,
                            0u, NULL,
                            0u, NULL,
                            1u, &st_post);

                        VkImageCopy ic;
                        memset(&ic, 0, sizeof(ic));
                        ic.srcSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
                        ic.srcSubresource.mipLevel = 0u;
                        ic.srcSubresource.baseArrayLayer = 0u;
                        ic.srcSubresource.layerCount = 1u;
                        ic.srcOffset.x = 0;
                        ic.srcOffset.y = 0;
                        ic.srcOffset.z = 0;
                        ic.dstSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
                        ic.dstSubresource.mipLevel = reg->imageSubresource.mipLevel;
                        ic.dstSubresource.baseArrayLayer = base_slice + s;
                        ic.dstSubresource.layerCount = 1u;
                        ic.dstOffset.x = reg->imageOffset.x + (int32_t)tx;
                        ic.dstOffset.y = reg->imageOffset.y + (int32_t)ty;
                        ic.dstOffset.z = 0;
                        ic.extent.width = tw;
                        ic.extent.height = th;
                        ic.extent.depth = 1u;
                        ctx->CmdCopyImage(
                            cmd,
                            st_img, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                            dst_image, dst_copy_layout,
                            1u, &ic);
                    }
                }
            }
        }
        return VK_SUCCESS;
    }

    VkImageLayout post_layout =
        (dst_layout == VK_IMAGE_LAYOUT_UNDEFINED) ? VK_IMAGE_LAYOUT_GENERAL : dst_layout;

    /* Check if all valid regions target disjoint (mipLevel, arrayLayers) subresources.
     * When disjoint (the common mip-chain / cubemap upload case), emit ONE batched pre-barrier
     * before all dispatches and ONE batched post-barrier after so Mali shader cores execute
     * every mip/slice BCn decode concurrently without 2*N serialized barriers. */
    bool batch_barriers = (region_count > 1u && region_count <= 64u);
    if (batch_barriers) {
        for (uint32_t a = 0u; a < region_count && batch_barriers; a++) {
            const VkBufferImageCopy *ra = &regions[a];
            if (ra->imageExtent.width == 0u || ra->imageExtent.height == 0u) continue;
            const bool a3d = (base_extent.depth > 1u) || (ra->imageExtent.depth > 1u) || (ra->imageOffset.z != 0);
            const uint32_t a_cnt = a3d ? ra->imageExtent.depth : ra->imageSubresource.layerCount;
            if (a_cnt == 0u) continue;
            const uint32_t a_mip = ra->imageSubresource.mipLevel;
            const uint32_t a_base = a3d ? 0u : ra->imageSubresource.baseArrayLayer;
            const uint32_t a_lcnt = a3d ? 1u : a_cnt;
            for (uint32_t b = a + 1u; b < region_count; b++) {
                const VkBufferImageCopy *rb = &regions[b];
                if (rb->imageExtent.width == 0u || rb->imageExtent.height == 0u) continue;
                const bool b3d = (base_extent.depth > 1u) || (rb->imageExtent.depth > 1u) || (rb->imageOffset.z != 0);
                const uint32_t b_cnt = b3d ? rb->imageExtent.depth : rb->imageSubresource.layerCount;
                if (b_cnt == 0u) continue;
                if (rb->imageSubresource.mipLevel != a_mip) continue;
                const uint32_t b_base = b3d ? 0u : rb->imageSubresource.baseArrayLayer;
                const uint32_t b_lcnt = b3d ? 1u : b_cnt;
                if (a3d || b3d || (a_base < b_base + b_lcnt && b_base < a_base + a_lcnt)) {
                    batch_barriers = false;
                    break;
                }
            }
        }
    }

    VkImageMemoryBarrier batch_pre[64];
    VkImageMemoryBarrier batch_post[64];
    uint32_t batch_n = 0u;
    if (batch_barriers) {
        for (uint32_t r = 0u; r < region_count; r++) {
            const VkBufferImageCopy *reg = &regions[r];
            if (reg->imageExtent.width == 0u || reg->imageExtent.height == 0u) continue;
            const bool is_3d =
                (base_extent.depth > 1u) || (reg->imageExtent.depth > 1u) || (reg->imageOffset.z != 0);
            const uint32_t slice_count = is_3d ? reg->imageExtent.depth : reg->imageSubresource.layerCount;
            if (slice_count == 0u) continue;
            const uint32_t base_slice = is_3d ? (uint32_t)reg->imageOffset.z : reg->imageSubresource.baseArrayLayer;

            VkImageMemoryBarrier *pre_img = &batch_pre[batch_n];
            memset(pre_img, 0, sizeof(*pre_img));
            pre_img->sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
            pre_img->srcAccessMask = (dst_layout == VK_IMAGE_LAYOUT_UNDEFINED)
                ? 0u
                : (VK_ACCESS_TRANSFER_WRITE_BIT | VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_SHADER_WRITE_BIT);
            pre_img->dstAccessMask = VK_ACCESS_SHADER_WRITE_BIT;
            pre_img->oldLayout = dst_layout;
            pre_img->newLayout = VK_IMAGE_LAYOUT_GENERAL;
            pre_img->srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            pre_img->dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            pre_img->image = dst_image;
            pre_img->subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
            pre_img->subresourceRange.baseMipLevel = reg->imageSubresource.mipLevel;
            pre_img->subresourceRange.levelCount = 1u;
            pre_img->subresourceRange.baseArrayLayer = is_3d ? 0u : base_slice;
            pre_img->subresourceRange.layerCount = is_3d ? 1u : slice_count;

            VkImageMemoryBarrier *post_img = &batch_post[batch_n];
            memset(post_img, 0, sizeof(*post_img));
            post_img->sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
            post_img->srcAccessMask = VK_ACCESS_SHADER_WRITE_BIT;
            post_img->dstAccessMask =
                VK_ACCESS_SHADER_READ_BIT |
                VK_ACCESS_TRANSFER_READ_BIT |
                VK_ACCESS_TRANSFER_WRITE_BIT;
            post_img->oldLayout = VK_IMAGE_LAYOUT_GENERAL;
            post_img->newLayout = post_layout;
            post_img->srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            post_img->dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            post_img->image = dst_image;
            post_img->subresourceRange = pre_img->subresourceRange;
            batch_n++;
        }
        if (batch_n > 0u) {
            ctx->CmdPipelineBarrier(
                cmd,
                VK_PIPELINE_STAGE_HOST_BIT |
                VK_PIPELINE_STAGE_TRANSFER_BIT |
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT |
                VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                0u,
                0u, NULL,
                1u, &buf_barrier,
                batch_n, batch_pre);
        }
    }

    bool buf_barrier_emitted = (batch_barriers && batch_n > 0u);
    for (uint32_t r = 0u; r < region_count; r++) {
        const VkBufferImageCopy *reg = &regions[r];
        const uint32_t copy_w = reg->imageExtent.width;
        const uint32_t copy_h = reg->imageExtent.height;
        if (copy_w == 0u || copy_h == 0u) {
            continue;
        }

        const bool is_3d =
            (base_extent.depth > 1u) ||
            (reg->imageExtent.depth > 1u) ||
            (reg->imageOffset.z != 0);

        const uint32_t base_slice = is_3d
            ? (uint32_t)reg->imageOffset.z
            : reg->imageSubresource.baseArrayLayer;
        const uint32_t slice_count = is_3d
            ? reg->imageExtent.depth
            : reg->imageSubresource.layerCount;
        if (slice_count == 0u) {
            continue;
        }

        /* Vulkan spec: for compressed formats, bufferRowLength / bufferImageHeight are in texels. */
        const uint32_t row_texels = (reg->bufferRowLength != 0u) ? reg->bufferRowLength : copy_w;
        const uint32_t col_texels = (reg->bufferImageHeight != 0u) ? reg->bufferImageHeight : copy_h;
        const uint32_t row_blocks = (row_texels + 3u) >> 2u;
        const uint32_t col_blocks = (col_texels + 3u) >> 2u;
        const uint32_t blocks_x   = (copy_w + 3u) >> 2u;
        const uint32_t blocks_y   = (copy_h + 3u) >> 2u;
        const VkDeviceSize slice_stride_bytes =
            (VkDeviceSize)row_blocks * (VkDeviceSize)col_blocks * (VkDeviceSize)block_bytes;

        if (!batch_barriers) {
            /* Pre-barrier: transition target subresource from dst_layout to GENERAL for imageStore(). */
            VkImageMemoryBarrier pre_img;
            memset(&pre_img, 0, sizeof(pre_img));
            pre_img.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
            pre_img.srcAccessMask = (dst_layout == VK_IMAGE_LAYOUT_UNDEFINED)
                ? 0u
                : (VK_ACCESS_TRANSFER_WRITE_BIT | VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_SHADER_WRITE_BIT);
            pre_img.dstAccessMask = VK_ACCESS_SHADER_WRITE_BIT;
            pre_img.oldLayout = dst_layout;
            pre_img.newLayout = VK_IMAGE_LAYOUT_GENERAL;
            pre_img.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            pre_img.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            pre_img.image = dst_image;
            pre_img.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
            pre_img.subresourceRange.baseMipLevel = reg->imageSubresource.mipLevel;
            pre_img.subresourceRange.levelCount = 1u;
            pre_img.subresourceRange.baseArrayLayer = is_3d ? 0u : base_slice;
            pre_img.subresourceRange.layerCount = is_3d ? 1u : slice_count;

            VkPipelineStageFlags pre_src_stages =
                VK_PIPELINE_STAGE_TRANSFER_BIT |
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT |
                VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT;
            uint32_t buf_barrier_count = 0u;
            const VkBufferMemoryBarrier *buf_barrier_ptr = NULL;
            if (!buf_barrier_emitted) {
                pre_src_stages |= VK_PIPELINE_STAGE_HOST_BIT;
                buf_barrier_count = 1u;
                buf_barrier_ptr = &buf_barrier;
                buf_barrier_emitted = true;
            }

            ctx->CmdPipelineBarrier(
                cmd,
                pre_src_stages,
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                0u,
                0u, NULL,
                buf_barrier_count, buf_barrier_ptr,
                1u, &pre_img);
        }

        const uint32_t groups_x = (blocks_x + 7u) >> 3u;
        const uint32_t groups_y = (blocks_y + 7u) >> 3u;

        for (uint32_t s = 0u; s < slice_count; s++) {
            const VkDeviceSize slice_byte_offset =
                reg->bufferOffset + (VkDeviceSize)s * slice_stride_bytes;

            /* Align SSBO bind offset down to 256 B (spec max minStorageBufferOffsetAlignment)
             * and forward the exact residual byte offset via push constants. */
            const VkDeviceSize aligned_offset =
                slice_byte_offset & ~(VkDeviceSize)(LUNET_BCN_SSBO_ALIGN - 1u);
            const uint32_t byte_delta = (uint32_t)(slice_byte_offset - aligned_offset);

            const VkDeviceSize needed_bytes =
                (VkDeviceSize)byte_delta +
                (((VkDeviceSize)(blocks_y - 1u) * (VkDeviceSize)row_blocks + (VkDeviceSize)blocks_x) *
                 (VkDeviceSize)block_bytes);

            VkDeviceSize bind_range = needed_bytes;
            if (src_buffer_size != 0u && src_buffer_size != VK_WHOLE_SIZE) {
                if (aligned_offset >= src_buffer_size) {
                    return VK_ERROR_OUT_OF_DEVICE_MEMORY;
                }
                const VkDeviceSize avail = src_buffer_size - aligned_offset;
                if (bind_range > avail) {
                    bind_range = avail;
                }
            }

            /* Create per-(mip, slice) 2D storage VkImageView. */
            VkImageViewCreateInfo ivci;
            memset(&ivci, 0, sizeof(ivci));
            ivci.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
            ivci.image = dst_image;
            ivci.viewType = VK_IMAGE_VIEW_TYPE_2D;
            ivci.format = storage_fmt;
            ivci.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
            ivci.subresourceRange.baseMipLevel = reg->imageSubresource.mipLevel;
            ivci.subresourceRange.levelCount = 1u;
            ivci.subresourceRange.baseArrayLayer = base_slice + s;
            ivci.subresourceRange.layerCount = 1u;

            VkImageView view = VK_NULL_HANDLE;
            VkResult res = ctx->CreateImageView(ctx->device, &ivci, NULL, &view);
            if (res != VK_SUCCESS) {
                return res;
            }

            VkDescriptorSet dset = VK_NULL_HANDLE;
            bool view_tracked = false;
            pthread_mutex_lock(&ctx->lock);
            res = track_view_locked(ctx, view);
            if (res == VK_SUCCESS) {
                view_tracked = true;
                res = alloc_descriptor_set_locked(ctx, &dset);
            }
            pthread_mutex_unlock(&ctx->lock);

            if (res != VK_SUCCESS) {
                if (!view_tracked) {
                    ctx->DestroyImageView(ctx->device, view, NULL);
                }
                return res;
            }

            VkDescriptorBufferInfo dbi;
            memset(&dbi, 0, sizeof(dbi));
            dbi.buffer = src_buffer;
            dbi.offset = aligned_offset;
            dbi.range = bind_range;

            VkDescriptorImageInfo dii;
            memset(&dii, 0, sizeof(dii));
            dii.imageView = view;
            dii.imageLayout = VK_IMAGE_LAYOUT_GENERAL;

            VkWriteDescriptorSet writes[2];
            memset(writes, 0, sizeof(writes));
            writes[0].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
            writes[0].dstSet = dset;
            writes[0].dstBinding = 0u;
            writes[0].descriptorCount = 1u;
            writes[0].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
            writes[0].pBufferInfo = &dbi;

            writes[1].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
            writes[1].dstSet = dset;
            writes[1].dstBinding = 1u;
            writes[1].descriptorCount = 1u;
            writes[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
            writes[1].pImageInfo = &dii;

            ctx->UpdateDescriptorSets(ctx->device, 2u, writes, 0u, NULL);

            LunetBcnPushConstants pc;
            pc.srcByteOffset = byte_delta;
            pc.rowStrideBlocks = row_blocks;
            pc.dstOffX = reg->imageOffset.x;
            pc.dstOffY = reg->imageOffset.y;
            pc.widthTexels = copy_w;
            pc.heightTexels = copy_h;
            pc.modeFlags = mode_flags;

            ctx->CmdBindDescriptorSets(
                cmd,
                VK_PIPELINE_BIND_POINT_COMPUTE,
                ctx->pipe_layout,
                0u,
                1u, &dset,
                0u, NULL);

            ctx->CmdPushConstants(
                cmd,
                ctx->pipe_layout,
                VK_SHADER_STAGE_COMPUTE_BIT,
                0u,
                (uint32_t)sizeof(pc),
                &pc);

            ctx->CmdDispatch(cmd, groups_x, groups_y, 1u);
        }

        if (!batch_barriers) {
            /* Post-barrier: transition GENERAL -> dst_layout and make decoded texels visible. */
            VkImageMemoryBarrier post_img;
            memset(&post_img, 0, sizeof(post_img));
            post_img.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
            post_img.srcAccessMask = VK_ACCESS_SHADER_WRITE_BIT;
            post_img.dstAccessMask =
                VK_ACCESS_SHADER_READ_BIT |
                VK_ACCESS_TRANSFER_READ_BIT |
                VK_ACCESS_TRANSFER_WRITE_BIT;
            post_img.oldLayout = VK_IMAGE_LAYOUT_GENERAL;
            post_img.newLayout = post_layout;
            post_img.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            post_img.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            post_img.image = dst_image;
            post_img.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
            post_img.subresourceRange.baseMipLevel = reg->imageSubresource.mipLevel;
            post_img.subresourceRange.levelCount = 1u;
            post_img.subresourceRange.baseArrayLayer = is_3d ? 0u : base_slice;
            post_img.subresourceRange.layerCount = is_3d ? 1u : slice_count;

            ctx->CmdPipelineBarrier(
                cmd,
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                VK_PIPELINE_STAGE_ALL_GRAPHICS_BIT |
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT |
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                0u,
                0u, NULL,
                0u, NULL,
                1u, &post_img);
        }
    }

    if (batch_barriers && batch_n > 0u) {
        ctx->CmdPipelineBarrier(
            cmd,
            VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
            VK_PIPELINE_STAGE_ALL_GRAPHICS_BIT |
            VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT |
            VK_PIPELINE_STAGE_TRANSFER_BIT,
            0u,
            0u, NULL,
            0u, NULL,
            batch_n, batch_post);
    }

    return VK_SUCCESS;
}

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
    const VkBufferImageCopy *regions)
{
    return lunet_bcn_cmd_decode_buffer_to_image_ex(
        ctx, cmd, src_buffer, src_buffer_size, dst_image,
        bc_format, dst_layout, base_extent, region_count, regions, false);
}
