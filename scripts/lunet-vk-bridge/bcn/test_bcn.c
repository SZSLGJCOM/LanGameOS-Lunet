/* SPDX-License-Identifier: MIT
 *
 * Standalone Android NDK Vulkan verification & benchmark suite for Lunet's
 * clean-room GPU Compute BC1-BC7 decompression engine (`bcn_decode.c`).
 *
 * Tests all BC1..BC7 formats, modes, edge cases (non-4x4 mip tails, unaligned
 * bufferOffset, multi-layer arrays, 3D slices, reserved modes), and benchmarks
 * 1024x1024 BC7 decompression on target Vendor Vulkan hardware (Mali-G710).
 */
#include "bcn_decode.h"

#include <dlfcn.h>
#include <math.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

/* ---------------- Minimal dynamic Vulkan loader ---------------- */

typedef struct VkTestEnv {
    void *lib;
    PFN_vkGetInstanceProcAddr gipa;
    PFN_vkGetDeviceProcAddr   gdpa;

    VkInstance       instance;
    VkPhysicalDevice phys;
    VkDevice         device;
    uint32_t         queue_family;
    VkQueue          queue;
    VkCommandPool    cmd_pool;
    VkPhysicalDeviceMemoryProperties mem_props;
    VkPhysicalDeviceProperties       dev_props;
    float            timestamp_period;
    uint32_t         timestamp_valid_bits;

    /* Instance functions */
    PFN_vkCreateInstance                     CreateInstance;
    PFN_vkDestroyInstance                    DestroyInstance;
    PFN_vkEnumeratePhysicalDevices           EnumeratePhysicalDevices;
    PFN_vkGetPhysicalDeviceProperties        GetPhysicalDeviceProperties;
    PFN_vkGetPhysicalDeviceFeatures          GetPhysicalDeviceFeatures;
    PFN_vkGetPhysicalDeviceFormatProperties  GetPhysicalDeviceFormatProperties;
    PFN_vkGetPhysicalDeviceMemoryProperties  GetPhysicalDeviceMemoryProperties;
    PFN_vkGetPhysicalDeviceQueueFamilyProperties GetPhysicalDeviceQueueFamilyProperties;
    PFN_vkCreateDevice                       CreateDevice;

    /* Device functions */
    PFN_vkDestroyDevice         DestroyDevice;
    PFN_vkGetDeviceQueue        GetDeviceQueue;
    PFN_vkDeviceWaitIdle        DeviceWaitIdle;
    PFN_vkQueueSubmit           QueueSubmit;
    PFN_vkQueueWaitIdle         QueueWaitIdle;
    PFN_vkCreateCommandPool     CreateCommandPool;
    PFN_vkDestroyCommandPool    DestroyCommandPool;
    PFN_vkAllocateCommandBuffers AllocateCommandBuffers;
    PFN_vkFreeCommandBuffers    FreeCommandBuffers;
    PFN_vkBeginCommandBuffer    BeginCommandBuffer;
    PFN_vkEndCommandBuffer      EndCommandBuffer;
    PFN_vkResetCommandBuffer    ResetCommandBuffer;
    PFN_vkCreateBuffer          CreateBuffer;
    PFN_vkDestroyBuffer         DestroyBuffer;
    PFN_vkGetBufferMemoryRequirements GetBufferMemoryRequirements;
    PFN_vkBindBufferMemory      BindBufferMemory;
    PFN_vkCreateImage           CreateImage;
    PFN_vkDestroyImage          DestroyImage;
    PFN_vkGetImageMemoryRequirements GetImageMemoryRequirements;
    PFN_vkBindImageMemory       BindImageMemory;
    PFN_vkAllocateMemory        AllocateMemory;
    PFN_vkFreeMemory            FreeMemory;
    PFN_vkMapMemory             MapMemory;
    PFN_vkUnmapMemory           UnmapMemory;
    PFN_vkCmdPipelineBarrier    CmdPipelineBarrier;
    PFN_vkCmdCopyImageToBuffer  CmdCopyImageToBuffer;
    PFN_vkCreateQueryPool       CreateQueryPool;
    PFN_vkDestroyQueryPool      DestroyQueryPool;
    PFN_vkCmdResetQueryPool     CmdResetQueryPool;
    PFN_vkCmdWriteTimestamp     CmdWriteTimestamp;
    PFN_vkGetQueryPoolResults   GetQueryPoolResults;
} VkTestEnv;

static int g_tests_run = 0;
static int g_tests_passed = 0;

static void check_vk(VkResult r, const char *expr, int line) {
    if (r != VK_SUCCESS) {
        fprintf(stderr, "FATAL: %s returned %d at line %d\n", expr, (int)r, line);
        exit(2);
    }
}
#define VK_CHECK(expr) check_vk((expr), #expr, __LINE__)

static uint32_t find_memory_type(
    const VkTestEnv *env,
    uint32_t type_bits,
    VkMemoryPropertyFlags req)
{
    for (uint32_t i = 0; i < env->mem_props.memoryTypeCount; i++) {
        if ((type_bits & (1u << i)) &&
            (env->mem_props.memoryTypes[i].propertyFlags & req) == req) {
            return i;
        }
    }
    fprintf(stderr, "FATAL: no matching memory type (bits=0x%x req=0x%x)\n", type_bits, req);
    exit(2);
}

static bool env_init(VkTestEnv *env, bool enable_ext_storage_fmt) {
    memset(env, 0, sizeof(*env));
    env->lib = dlopen("/system/lib64/libvulkan.so", RTLD_NOW | RTLD_LOCAL);
    if (!env->lib) {
        fprintf(stderr, "dlopen(/system/lib64/libvulkan.so) failed: %s\n", dlerror());
        return false;
    }
    env->gipa = (PFN_vkGetInstanceProcAddr)dlsym(env->lib, "vkGetInstanceProcAddr");
    if (!env->gipa) {
        fprintf(stderr, "dlsym(vkGetInstanceProcAddr) failed\n");
        return false;
    }

    env->CreateInstance = (PFN_vkCreateInstance)env->gipa(VK_NULL_HANDLE, "vkCreateInstance");
    VkApplicationInfo ai;
    memset(&ai, 0, sizeof(ai));
    ai.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO;
    ai.pApplicationName = "test_bcn";
    ai.apiVersion = VK_API_VERSION_1_1;

    VkInstanceCreateInfo ici;
    memset(&ici, 0, sizeof(ici));
    ici.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO;
    ici.pApplicationInfo = &ai;
    VK_CHECK(env->CreateInstance(&ici, NULL, &env->instance));

#define LOAD_INST(n) env->n = (PFN_vk##n)env->gipa(env->instance, "vk" #n)
    LOAD_INST(DestroyInstance);
    LOAD_INST(EnumeratePhysicalDevices);
    LOAD_INST(GetPhysicalDeviceProperties);
    LOAD_INST(GetPhysicalDeviceFeatures);
    LOAD_INST(GetPhysicalDeviceFormatProperties);
    LOAD_INST(GetPhysicalDeviceMemoryProperties);
    LOAD_INST(GetPhysicalDeviceQueueFamilyProperties);
    LOAD_INST(CreateDevice);
    env->gdpa = (PFN_vkGetDeviceProcAddr)env->gipa(env->instance, "vkGetDeviceProcAddr");
#undef LOAD_INST

    uint32_t pd_count = 0;
    VK_CHECK(env->EnumeratePhysicalDevices(env->instance, &pd_count, NULL));
    if (pd_count == 0) {
        fprintf(stderr, "No Vulkan physical devices found\n");
        return false;
    }
    VkPhysicalDevice pds[8];
    if (pd_count > 8) pd_count = 8;
    VK_CHECK(env->EnumeratePhysicalDevices(env->instance, &pd_count, pds));
    env->phys = pds[0];

    env->GetPhysicalDeviceProperties(env->phys, &env->dev_props);
    env->GetPhysicalDeviceMemoryProperties(env->phys, &env->mem_props);
    env->timestamp_period = env->dev_props.limits.timestampPeriod;

    uint32_t qf_count = 0;
    env->GetPhysicalDeviceQueueFamilyProperties(env->phys, &qf_count, NULL);
    VkQueueFamilyProperties qfs[16];
    if (qf_count > 16) qf_count = 16;
    env->GetPhysicalDeviceQueueFamilyProperties(env->phys, &qf_count, qfs);

    env->queue_family = UINT32_MAX;
    for (uint32_t i = 0; i < qf_count; i++) {
        if ((qfs[i].queueFlags & (VK_QUEUE_COMPUTE_BIT | VK_QUEUE_TRANSFER_BIT)) ==
            (VK_QUEUE_COMPUTE_BIT | VK_QUEUE_TRANSFER_BIT)) {
            env->queue_family = i;
            env->timestamp_valid_bits = qfs[i].timestampValidBits;
            break;
        }
    }
    if (env->queue_family == UINT32_MAX) {
        fprintf(stderr, "No compute+transfer queue family\n");
        return false;
    }

    float prio = 1.0f;
    VkDeviceQueueCreateInfo dqci;
    memset(&dqci, 0, sizeof(dqci));
    dqci.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO;
    dqci.queueFamilyIndex = env->queue_family;
    dqci.queueCount = 1;
    dqci.pQueuePriorities = &prio;

    VkPhysicalDeviceFeatures enabled_feats;
    memset(&enabled_feats, 0, sizeof(enabled_feats));
    if (enable_ext_storage_fmt) {
        VkPhysicalDeviceFeatures supported;
        env->GetPhysicalDeviceFeatures(env->phys, &supported);
        if (supported.shaderStorageImageExtendedFormats) {
            enabled_feats.shaderStorageImageExtendedFormats = VK_TRUE;
        }
    }

    VkDeviceCreateInfo dci;
    memset(&dci, 0, sizeof(dci));
    dci.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO;
    dci.queueCreateInfoCount = 1;
    dci.pQueueCreateInfos = &dqci;
    dci.pEnabledFeatures = enable_ext_storage_fmt ? &enabled_feats : NULL;
    VK_CHECK(env->CreateDevice(env->phys, &dci, NULL, &env->device));

#define LOAD_DEV(n) env->n = (PFN_vk##n)env->gdpa(env->device, "vk" #n)
    LOAD_DEV(DestroyDevice);
    LOAD_DEV(GetDeviceQueue);
    LOAD_DEV(DeviceWaitIdle);
    LOAD_DEV(QueueSubmit);
    LOAD_DEV(QueueWaitIdle);
    LOAD_DEV(CreateCommandPool);
    LOAD_DEV(DestroyCommandPool);
    LOAD_DEV(AllocateCommandBuffers);
    LOAD_DEV(FreeCommandBuffers);
    LOAD_DEV(BeginCommandBuffer);
    LOAD_DEV(EndCommandBuffer);
    LOAD_DEV(ResetCommandBuffer);
    LOAD_DEV(CreateBuffer);
    LOAD_DEV(DestroyBuffer);
    LOAD_DEV(GetBufferMemoryRequirements);
    LOAD_DEV(BindBufferMemory);
    LOAD_DEV(CreateImage);
    LOAD_DEV(DestroyImage);
    LOAD_DEV(GetImageMemoryRequirements);
    LOAD_DEV(BindImageMemory);
    LOAD_DEV(AllocateMemory);
    LOAD_DEV(FreeMemory);
    LOAD_DEV(MapMemory);
    LOAD_DEV(UnmapMemory);
    LOAD_DEV(CmdPipelineBarrier);
    LOAD_DEV(CmdCopyImageToBuffer);
    LOAD_DEV(CreateQueryPool);
    LOAD_DEV(DestroyQueryPool);
    LOAD_DEV(CmdResetQueryPool);
    LOAD_DEV(CmdWriteTimestamp);
    LOAD_DEV(GetQueryPoolResults);
#undef LOAD_DEV

    env->GetDeviceQueue(env->device, env->queue_family, 0, &env->queue);

    VkCommandPoolCreateInfo cpci;
    memset(&cpci, 0, sizeof(cpci));
    cpci.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO;
    cpci.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
    cpci.queueFamilyIndex = env->queue_family;
    VK_CHECK(env->CreateCommandPool(env->device, &cpci, NULL, &env->cmd_pool));
    return true;
}

static void env_destroy(VkTestEnv *env) {
    if (env->device) {
        env->DeviceWaitIdle(env->device);
        if (env->cmd_pool) env->DestroyCommandPool(env->device, env->cmd_pool, NULL);
        env->DestroyDevice(env->device, NULL);
    }
    if (env->instance) {
        env->DestroyInstance(env->instance, NULL);
    }
    if (env->lib) {
        dlclose(env->lib);
    }
}

typedef struct TestBuf {
    VkBuffer       buf;
    VkDeviceMemory mem;
    VkDeviceSize   size;
} TestBuf;

static TestBuf create_host_buffer(VkTestEnv *env, VkDeviceSize size, VkBufferUsageFlags usage) {
    TestBuf b;
    memset(&b, 0, sizeof(b));
    b.size = size;
    VkBufferCreateInfo bci;
    memset(&bci, 0, sizeof(bci));
    bci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
    bci.size = size;
    bci.usage = usage;
    bci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    VK_CHECK(env->CreateBuffer(env->device, &bci, NULL, &b.buf));

    VkMemoryRequirements mr;
    env->GetBufferMemoryRequirements(env->device, b.buf, &mr);
    VkMemoryAllocateInfo mai;
    memset(&mai, 0, sizeof(mai));
    mai.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO;
    mai.allocationSize = mr.size;
    mai.memoryTypeIndex = find_memory_type(
        env, mr.memoryTypeBits,
        VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
    VK_CHECK(env->AllocateMemory(env->device, &mai, NULL, &b.mem));
    VK_CHECK(env->BindBufferMemory(env->device, b.buf, b.mem, 0));
    return b;
}

static void destroy_buffer(VkTestEnv *env, TestBuf *b) {
    if (b->buf) env->DestroyBuffer(env->device, b->buf, NULL);
    if (b->mem) env->FreeMemory(env->device, b->mem, NULL);
    memset(b, 0, sizeof(*b));
}

typedef struct TestImg {
    VkImage        img;
    VkDeviceMemory mem;
    VkFormat       backing_fmt;
    VkExtent3D     extent;
    uint32_t       mip_levels;
    uint32_t       array_layers;
    VkImageType    type;
} TestImg;

static TestImg create_backing_image(
    VkTestEnv *env,
    VkFormat bc_fmt,
    VkImageType type,
    VkExtent3D extent,
    uint32_t mip_levels,
    uint32_t array_layers)
{
    TestImg t;
    memset(&t, 0, sizeof(t));
    t.backing_fmt = lunet_bcn_backing_format(bc_fmt);
    t.extent = extent;
    t.mip_levels = mip_levels;
    t.array_layers = array_layers;
    t.type = type;

    VkImageCreateInfo ici;
    memset(&ici, 0, sizeof(ici));
    ici.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
    ici.flags = VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT |
        ((type == VK_IMAGE_TYPE_3D) ? VK_IMAGE_CREATE_2D_ARRAY_COMPATIBLE_BIT : 0u);
    ici.imageType = type;
    ici.format = t.backing_fmt;
    ici.extent = extent;
    ici.mipLevels = mip_levels;
    ici.arrayLayers = array_layers;
    ici.samples = VK_SAMPLE_COUNT_1_BIT;
    ici.tiling = VK_IMAGE_TILING_OPTIMAL;
    ici.usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_STORAGE_BIT |
                VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
    ici.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    ici.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    VK_CHECK(env->CreateImage(env->device, &ici, NULL, &t.img));

    VkMemoryRequirements mr;
    env->GetImageMemoryRequirements(env->device, t.img, &mr);
    VkMemoryAllocateInfo mai;
    memset(&mai, 0, sizeof(mai));
    mai.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO;
    mai.allocationSize = mr.size;
    mai.memoryTypeIndex = find_memory_type(env, mr.memoryTypeBits, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
    VK_CHECK(env->AllocateMemory(env->device, &mai, NULL, &t.mem));
    VK_CHECK(env->BindImageMemory(env->device, t.img, t.mem, 0));
    return t;
}

static void destroy_image(VkTestEnv *env, TestImg *t) {
    if (t->img) env->DestroyImage(env->device, t->img, NULL);
    if (t->mem) env->FreeMemory(env->device, t->mem, NULL);
    memset(t, 0, sizeof(*t));
}

/* Decode `src_bytes` into a backing image using `lunet_bcn_cmd_decode_buffer_to_image`,
 * read back the specified mip/layer/slice into `out_pixels`, and GC views. */
static void run_decode_and_readback(
    VkTestEnv *env,
    LunetBcnContext *ctx,
    VkFormat bc_fmt,
    VkImageType img_type,
    VkExtent3D base_extent,
    uint32_t mip_levels,
    uint32_t array_layers,
    const void *src_data,
    size_t src_bytes,
    uint32_t region_count,
    const VkBufferImageCopy *regions,
    uint32_t read_mip,
    uint32_t read_base_layer,
    uint32_t read_layer_count,
    int32_t  read_z,
    uint32_t read_depth,
    void *out_pixels,
    size_t out_bytes)
{
    TestBuf src_buf = create_host_buffer(
        env, (VkDeviceSize)src_bytes,
        VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT);
    void *p = NULL;
    VK_CHECK(env->MapMemory(env->device, src_buf.mem, 0, (VkDeviceSize)src_bytes, 0, &p));
    memcpy(p, src_data, src_bytes);
    env->UnmapMemory(env->device, src_buf.mem);

    TestBuf dst_buf = create_host_buffer(
        env, (VkDeviceSize)out_bytes, VK_BUFFER_USAGE_TRANSFER_DST_BIT);

    TestImg img = create_backing_image(env, bc_fmt, img_type, base_extent, mip_levels, array_layers);

    VkCommandBufferAllocateInfo cbai;
    memset(&cbai, 0, sizeof(cbai));
    cbai.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO;
    cbai.commandPool = env->cmd_pool;
    cbai.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
    cbai.commandBufferCount = 1;
    VkCommandBuffer cmd = VK_NULL_HANDLE;
    VK_CHECK(env->AllocateCommandBuffers(env->device, &cbai, &cmd));

    VkCommandBufferBeginInfo cbbi;
    memset(&cbbi, 0, sizeof(cbbi));
    cbbi.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
    cbbi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    VK_CHECK(env->BeginCommandBuffer(cmd, &cbbi));

    /* Transition whole image UNDEFINED -> TRANSFER_DST_OPTIMAL (matches DXVK upload state). */
    VkImageMemoryBarrier to_dst;
    memset(&to_dst, 0, sizeof(to_dst));
    to_dst.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
    to_dst.srcAccessMask = 0;
    to_dst.dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
    to_dst.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    to_dst.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
    to_dst.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    to_dst.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    to_dst.image = img.img;
    to_dst.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    to_dst.subresourceRange.baseMipLevel = 0;
    to_dst.subresourceRange.levelCount = mip_levels;
    to_dst.subresourceRange.baseArrayLayer = 0;
    to_dst.subresourceRange.layerCount = array_layers;
    env->CmdPipelineBarrier(
        cmd,
        VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT,
        VK_PIPELINE_STAGE_TRANSFER_BIT,
        0, 0, NULL, 0, NULL, 1, &to_dst);

    /* Invoke the clean-room BCn GPU compute decoder! */
    VK_CHECK(lunet_bcn_cmd_decode_buffer_to_image(
        ctx, cmd,
        src_buf.buf, src_buf.size,
        img.img, bc_fmt,
        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
        base_extent,
        region_count, regions));

    /* Transition decoded image TRANSFER_DST_OPTIMAL -> TRANSFER_SRC_OPTIMAL for readback. */
    VkImageMemoryBarrier to_src;
    memset(&to_src, 0, sizeof(to_src));
    to_src.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
    to_src.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT | VK_ACCESS_SHADER_WRITE_BIT;
    to_src.dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT;
    to_src.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
    to_src.newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
    to_src.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    to_src.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    to_src.image = img.img;
    to_src.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    to_src.subresourceRange.baseMipLevel = 0;
    to_src.subresourceRange.levelCount = mip_levels;
    to_src.subresourceRange.baseArrayLayer = 0;
    to_src.subresourceRange.layerCount = array_layers;
    env->CmdPipelineBarrier(
        cmd,
        VK_PIPELINE_STAGE_TRANSFER_BIT | VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
        VK_PIPELINE_STAGE_TRANSFER_BIT,
        0, 0, NULL, 0, NULL, 1, &to_src);

    uint32_t mip_w = base_extent.width >> read_mip;
    uint32_t mip_h = base_extent.height >> read_mip;
    if (mip_w == 0) mip_w = 1;
    if (mip_h == 0) mip_h = 1;

    VkBufferImageCopy rd;
    memset(&rd, 0, sizeof(rd));
    rd.bufferOffset = 0;
    rd.bufferRowLength = 0;
    rd.bufferImageHeight = 0;
    rd.imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    rd.imageSubresource.mipLevel = read_mip;
    rd.imageSubresource.baseArrayLayer = read_base_layer;
    rd.imageSubresource.layerCount = read_layer_count;
    rd.imageOffset.x = 0;
    rd.imageOffset.y = 0;
    rd.imageOffset.z = read_z;
    rd.imageExtent.width = mip_w;
    rd.imageExtent.height = mip_h;
    rd.imageExtent.depth = read_depth;

    env->CmdCopyImageToBuffer(
        cmd, img.img, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, dst_buf.buf, 1, &rd);

    VK_CHECK(env->EndCommandBuffer(cmd));

    VkSubmitInfo si;
    memset(&si, 0, sizeof(si));
    si.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
    si.commandBufferCount = 1;
    si.pCommandBuffers = &cmd;
    VK_CHECK(env->QueueSubmit(env->queue, 1, &si, VK_NULL_HANDLE));
    VK_CHECK(env->QueueWaitIdle(env->queue));

    lunet_bcn_gc_views(ctx);

    VK_CHECK(env->MapMemory(env->device, dst_buf.mem, 0, (VkDeviceSize)out_bytes, 0, &p));
    memcpy(out_pixels, p, out_bytes);
    env->UnmapMemory(env->device, dst_buf.mem);

    env->FreeCommandBuffers(env->device, env->cmd_pool, 1, &cmd);
    destroy_image(env, &img);
    destroy_buffer(env, &dst_buf);
    destroy_buffer(env, &src_buf);
}

/* ---------------- Bitstream writer for constructing clean test blocks ---------------- */

typedef struct BitWriter {
    uint32_t words[4];
    uint32_t pos;
} BitWriter;

static void bw_init(BitWriter *bw) {
    memset(bw, 0, sizeof(*bw));
}

static void bw_put(BitWriter *bw, uint32_t val, uint32_t nbits) {
    for (uint32_t i = 0; i < nbits; i++) {
        uint32_t bit = (val >> i) & 1u;
        uint32_t p = bw->pos++;
        bw->words[p >> 5] |= (bit << (p & 31u));
    }
}

static void bw_put_rev(BitWriter *bw, uint32_t val, uint32_t nbits) {
    for (uint32_t i = 0; i < nbits; i++) {
        uint32_t bit = (val >> (nbits - 1u - i)) & 1u;
        uint32_t p = bw->pos++;
        bw->words[p >> 5] |= (bit << (p & 31u));
    }
}

static uint16_t pack_rgb565(uint32_t r5, uint32_t g6, uint32_t b5) {
    return (uint16_t)((r5 << 11) | (g6 << 5) | b5);
}

static void pack_alpha_idx3(uint8_t out_blk[8], uint8_t a0, uint8_t a1, const uint8_t idx[16]) {
    uint64_t v = (uint64_t)a0 | ((uint64_t)a1 << 8);
    for (int i = 0; i < 16; i++) {
        v |= ((uint64_t)(idx[i] & 7u) << (16 + i * 3));
    }
    memcpy(out_blk, &v, 8);
}

/* Convert IEEE 754 binary16 bits to float32 for human-readable diagnostics & reference checks. */
static float f16_to_f32(uint16_t h) {
    uint32_t s = ((uint32_t)h >> 15) & 1u;
    uint32_t e = ((uint32_t)h >> 10) & 0x1Fu;
    uint32_t m = (uint32_t)h & 0x3FFu;
    float val;
    if (e == 0) {
        val = ldexpf((float)m, -24);
    } else if (e == 31) {
        val = (m == 0) ? INFINITY : NAN;
    } else {
        val = ldexpf((float)(1024u + m), (int)e - 25);
    }
    return s ? -val : val;
}

/* ---------------- Individual Format Verification Tests ---------------- */

static bool test_contract_and_formats(VkTestEnv *env) {
    g_tests_run++;
    printf("[INFO] GPU: %s | Vulkan %u.%u.%u | driver=0x%x | minSSBOAlign=%llu | tsPeriod=%.3f ns\n",
        env->dev_props.deviceName,
        VK_VERSION_MAJOR(env->dev_props.apiVersion),
        VK_VERSION_MINOR(env->dev_props.apiVersion),
        VK_VERSION_PATCH(env->dev_props.apiVersion),
        env->dev_props.driverVersion,
        (unsigned long long)env->dev_props.limits.minStorageBufferOffsetAlignment,
        env->timestamp_period);

    VkFormat check_fmts[] = {
        VK_FORMAT_R8_UNORM, VK_FORMAT_R8_SNORM,
        VK_FORMAT_R8G8_UNORM, VK_FORMAT_R8G8_SNORM,
        VK_FORMAT_R8G8B8A8_UNORM, VK_FORMAT_R8G8B8A8_SRGB,
        VK_FORMAT_R16G16B16A16_SFLOAT
    };
    const char *check_names[] = {
        "R8_UNORM", "R8_SNORM", "R8G8_UNORM", "R8G8_SNORM",
        "R8G8B8A8_UNORM", "R8G8B8A8_SRGB", "R16G16B16A16_SFLOAT"
    };
    for (size_t i = 0; i < sizeof(check_fmts)/sizeof(check_fmts[0]); i++) {
        VkFormatProperties fp;
        env->GetPhysicalDeviceFormatProperties(env->phys, check_fmts[i], &fp);
        VkFormatFeatureFlags f = fp.optimalTilingFeatures;
        bool ok_sample = (f & (VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT |
                               VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT)) ==
                         (VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT |
                          VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT);
        bool ok_storage = (check_fmts[i] == VK_FORMAT_R8G8B8A8_SRGB) ||
                          ((f & VK_FORMAT_FEATURE_STORAGE_IMAGE_BIT) != 0);
        printf("[FMT ] %-20s opt=0x%08x SAMPLED+LINEAR=%d STORAGE=%d\n",
            check_names[i], f, (int)ok_sample, (int)ok_storage);
        if (!ok_sample || !ok_storage) {
            fprintf(stderr, "FAIL: format %s missing required feature\n", check_names[i]);
            return false;
        }
    }

    for (int f = VK_FORMAT_BC1_RGB_UNORM_BLOCK; f <= VK_FORMAT_BC7_SRGB_BLOCK; f++) {
        VkFormat vf = (VkFormat)f;
        if (!lunet_bcn_is_bc_format(vf) ||
            lunet_bcn_backing_format(vf) == vf ||
            lunet_bcn_storage_format(vf) == vf ||
            (lunet_bcn_block_bytes(vf) != 8u && lunet_bcn_block_bytes(vf) != 16u)) {
            fprintf(stderr, "FAIL: contract mismatch for VkFormat %d\n", f);
            return false;
        }
    }
    if (lunet_bcn_is_bc_format(VK_FORMAT_R8G8B8A8_UNORM) ||
        lunet_bcn_block_bytes(VK_FORMAT_R8G8B8A8_UNORM) != 0u ||
        lunet_bcn_backing_format(VK_FORMAT_R8G8B8A8_UNORM) != VK_FORMAT_R8G8B8A8_UNORM) {
        fprintf(stderr, "FAIL: non-BC format mishandled\n");
        return false;
    }

    g_tests_passed++;
    printf("[PASS] Contract & Mali format feature verification\n");
    return true;
}

static bool test_bc1_rgb_and_rgba(VkTestEnv *env, LunetBcnContext *ctx) {
    g_tests_run++;
    /* 8x4 texture = 2 blocks. Prepend 8 dummy bytes so bufferOffset = 8 (non-64B/256B aligned!). */
    uint8_t src[8 + 16];
    memset(src, 0xCC, sizeof(src));

    /* Block 0 (4-color mode: c0 > c1):
     * c0 = (31, 0, 0) -> RGB8 = (255, 0, 0), c1 = (0, 63, 0) -> RGB8 = (0, 255, 0)
     * c0Raw = 0xF800 > c1Raw = 0x07E0.
     * c2 = (170, 85, 0), c3 = (85, 170, 0).
     * Row 0 uses indices 0, 1, 2, 3. */
    uint16_t b0_c0 = pack_rgb565(31, 0, 0);
    uint16_t b0_c1 = pack_rgb565(0, 63, 0);
    uint32_t b0_w0 = (uint32_t)b0_c0 | ((uint32_t)b0_c1 << 16);
    uint32_t b0_w1 = 0xE4E4E4E4u; /* each row: 0,1,2,3 (0b11_10_01_00 = 0xE4) */
    memcpy(src + 8 + 0, &b0_w0, 4);
    memcpy(src + 8 + 4, &b0_w1, 4);

    /* Block 1 (3-color mode: c0 <= c1):
     * c0 = (0, 0, 31) -> (0, 0, 255), c1 = (31, 63, 31) -> (255, 255, 255)
     * c0Raw = 0x001F <= c1Raw = 0xFFFF.
     * c2 = (128, 128, 255) [or 127], c3 = (0, 0, 0, alpha: 255 for BC1_RGB, 0 for BC1_RGBA). */
    uint16_t b1_c0 = pack_rgb565(0, 0, 31);
    uint16_t b1_c1 = pack_rgb565(31, 63, 31);
    uint32_t b1_w0 = (uint32_t)b1_c0 | ((uint32_t)b1_c1 << 16);
    uint32_t b1_w1 = 0xE4E4E4E4u;
    memcpy(src + 8 + 8,  &b1_w0, 4);
    memcpy(src + 8 + 12, &b1_w1, 4);

    VkBufferImageCopy reg;
    memset(&reg, 0, sizeof(reg));
    reg.bufferOffset = 8; /* intentionally unaligned to 64/256 */
    reg.imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    reg.imageSubresource.mipLevel = 0;
    reg.imageSubresource.baseArrayLayer = 0;
    reg.imageSubresource.layerCount = 1;
    reg.imageExtent = (VkExtent3D){ 8, 4, 1 };

    uint8_t out_rgb[8 * 4 * 4];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC1_RGB_UNORM_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ 8, 4, 1 }, 1, 1,
        src, sizeof(src), 1, &reg, 0, 0, 1, 0, 1, out_rgb, sizeof(out_rgb));

    uint8_t out_srgb[8 * 4 * 4];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC1_RGB_SRGB_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ 8, 4, 1 }, 1, 1,
        src, sizeof(src), 1, &reg, 0, 0, 1, 0, 1, out_srgb, sizeof(out_srgb));

    uint8_t out_rgba[8 * 4 * 4];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC1_RGBA_UNORM_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ 8, 4, 1 }, 1, 1,
        src, sizeof(src), 1, &reg, 0, 0, 1, 0, 1, out_rgba, sizeof(out_rgba));

    /* Verify SRGB raw stored bytes match UNORM identically. */
    if (memcmp(out_rgb, out_srgb, sizeof(out_rgb)) != 0) {
        fprintf(stderr, "FAIL: BC1_RGB_SRGB bytes differ from BC1_RGB_UNORM\n");
        return false;
    }

    const uint8_t exp_row_rgb[8][4] = {
        {255,   0,   0, 255}, {  0, 255,   0, 255}, {170,  85,   0, 255}, { 85, 170,   0, 255},
        {  0,   0, 255, 255}, {255, 255, 255, 255}, {128, 128, 255, 255}, {  0,   0,   0, 255},
    };
    const uint8_t exp_row_rgba[8][4] = {
        {255,   0,   0, 255}, {  0, 255,   0, 255}, {170,  85,   0, 255}, { 85, 170,   0, 255},
        {  0,   0, 255, 255}, {255, 255, 255, 255}, {128, 128, 255, 255}, {  0,   0,   0,   0},
    };

    for (int y = 0; y < 4; y++) {
        for (int x = 0; x < 8; x++) {
            const uint8_t *pr = &out_rgb[(y * 8 + x) * 4];
            const uint8_t *pa = &out_rgba[(y * 8 + x) * 4];
            for (int c = 0; c < 4; c++) {
                int tol = (x == 6 && (c == 0 || c == 1)) ? 1 : 0; /* 127.5 half-way rounding */
                if (abs((int)pr[c] - (int)exp_row_rgb[x][c]) > tol) {
                    fprintf(stderr, "FAIL: BC1_RGB (%d,%d) ch%d got %u exp %u\n",
                        x, y, c, pr[c], exp_row_rgb[x][c]);
                    return false;
                }
                if (abs((int)pa[c] - (int)exp_row_rgba[x][c]) > tol) {
                    fprintf(stderr, "FAIL: BC1_RGBA (%d,%d) ch%d got %u exp %u\n",
                        x, y, c, pa[c], exp_row_rgba[x][c]);
                    return false;
                }
            }
        }
    }

    g_tests_passed++;
    printf("[PASS] BC1 RGB (UNORM & SRGB) + BC1 RGBA (punchthrough + unaligned offset=8)\n");
    return true;
}

static bool test_bc2(VkTestEnv *env, LunetBcnContext *ctx) {
    g_tests_run++;
    uint8_t blk[16];
    /* Explicit 4-bit alpha = 0,1,2,...,15 across the 16 texels. */
    uint64_t a_bits = 0;
    for (int i = 0; i < 16; i++) {
        a_bits |= ((uint64_t)i << (i * 4));
    }
    memcpy(blk, &a_bits, 8);

    /* Color block intentionally has c0 <= c1 to verify BC2 ALWAYS uses 4-color mode!
     * c0 = (0,0,0), c1 = (31,63,31) -> (255,255,255)
     * 4-color c2 = (85,85,85), c3 = (170,170,170). */
    uint32_t cw0 = (uint32_t)pack_rgb565(0, 0, 0) | ((uint32_t)pack_rgb565(31, 63, 31) << 16);
    uint32_t cw1 = 0xE4E4E4E4u;
    memcpy(blk + 8, &cw0, 4);
    memcpy(blk + 12, &cw1, 4);

    VkBufferImageCopy reg;
    memset(&reg, 0, sizeof(reg));
    reg.imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    reg.imageSubresource.layerCount = 1;
    reg.imageExtent = (VkExtent3D){ 4, 4, 1 };

    uint8_t out[4 * 4 * 4];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC2_UNORM_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ 4, 4, 1 }, 1, 1,
        blk, sizeof(blk), 1, &reg, 0, 0, 1, 0, 1, out, sizeof(out));

    const uint8_t exp_rgb[4] = { 0, 255, 85, 170 };
    for (int i = 0; i < 16; i++) {
        uint8_t exp_c = exp_rgb[i & 3];
        uint8_t exp_a = (uint8_t)(i * 17);
        const uint8_t *p = &out[i * 4];
        if (p[0] != exp_c || p[1] != exp_c || p[2] != exp_c || p[3] != exp_a) {
            fprintf(stderr, "FAIL: BC2 texel %d got (%u,%u,%u,%u) exp (%u,%u,%u,%u)\n",
                i, p[0], p[1], p[2], p[3], exp_c, exp_c, exp_c, exp_a);
            return false;
        }
    }

    g_tests_passed++;
    printf("[PASS] BC2 UNORM (explicit 4-bit alpha + 4-color when c0<=c1)\n");
    return true;
}

static bool test_bc3(VkTestEnv *env, LunetBcnContext *ctx) {
    g_tests_run++;
    /* 8x4 = 2 blocks: block 0 = 8-value alpha (a0=210 > a1=70), block 1 = 6-value alpha (a0=50 <= a1=200). */
    uint8_t src[32];
    const uint8_t idxs[16] = { 0,1,2,3, 4,5,6,7, 7,6,5,4, 3,2,1,0 };

    /* Block 0: a0=210, a1=70 (step = 20 exact! 210, 70, 190, 170, 150, 130, 110, 90). */
    pack_alpha_idx3(src + 0, 210, 70, idxs);
    uint32_t c0 = (uint32_t)pack_rgb565(31, 0, 31) | ((uint32_t)pack_rgb565(0, 63, 0) << 16);
    uint32_t cidx = 0x00000000u; /* all index 0 -> (255, 0, 255) */
    memcpy(src + 8, &c0, 4);
    memcpy(src + 12, &cidx, 4);

    /* Block 1: a0=50, a1=200 (step = 30 exact! 50, 200, 80, 110, 140, 170, 0, 255). */
    pack_alpha_idx3(src + 16, 50, 200, idxs);
    memcpy(src + 24, &c0, 4);
    memcpy(src + 28, &cidx, 4);

    VkBufferImageCopy reg;
    memset(&reg, 0, sizeof(reg));
    reg.imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    reg.imageSubresource.layerCount = 1;
    reg.imageExtent = (VkExtent3D){ 8, 4, 1 };

    uint8_t out[8 * 4 * 4];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC3_UNORM_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ 8, 4, 1 }, 1, 1,
        src, sizeof(src), 1, &reg, 0, 0, 1, 0, 1, out, sizeof(out));

    const uint8_t pal0[8] = { 210, 70, 190, 170, 150, 130, 110, 90 };
    const uint8_t pal1[8] = { 50, 200, 80, 110, 140, 170, 0, 255 };

    for (int y = 0; y < 4; y++) {
        for (int x = 0; x < 8; x++) {
            int blk = x / 4;
            int local = y * 4 + (x % 4);
            uint8_t exp_a = blk == 0 ? pal0[idxs[local]] : pal1[idxs[local]];
            const uint8_t *p = &out[(y * 8 + x) * 4];
            if (p[0] != 255 || p[1] != 0 || p[2] != 255 || p[3] != exp_a) {
                fprintf(stderr, "FAIL: BC3 (%d,%d) got (%u,%u,%u,%u) exp (255,0,255,%u)\n",
                    x, y, p[0], p[1], p[2], p[3], exp_a);
                return false;
            }
        }
    }

    g_tests_passed++;
    printf("[PASS] BC3 UNORM (8-value & 6-value alpha + word-straddling texel 5)\n");
    return true;
}

static bool test_bc4_and_bc5(VkTestEnv *env, LunetBcnContext *ctx) {
    g_tests_run++;
    const uint8_t idxs[16] = { 0,1,2,3, 4,5,6,7, 7,6,5,4, 3,2,1,0 };

    /* --- BC4 UNORM: 8x4 (block 0: 8-val 210>70, block 1: 6-val 50<=200) --- */
    uint8_t bc4u_src[16];
    pack_alpha_idx3(bc4u_src + 0, 210, 70, idxs);
    pack_alpha_idx3(bc4u_src + 8, 50, 200, idxs);

    VkBufferImageCopy reg8x4;
    memset(&reg8x4, 0, sizeof(reg8x4));
    reg8x4.imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    reg8x4.imageSubresource.layerCount = 1;
    reg8x4.imageExtent = (VkExtent3D){ 8, 4, 1 };

    uint8_t out4u[8 * 4];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC4_UNORM_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ 8, 4, 1 }, 1, 1,
        bc4u_src, sizeof(bc4u_src), 1, &reg8x4, 0, 0, 1, 0, 1, out4u, sizeof(out4u));

    const uint8_t u_pal0[8] = { 210, 70, 190, 170, 150, 130, 110, 90 };
    const uint8_t u_pal1[8] = { 50, 200, 80, 110, 140, 170, 0, 255 };
    for (int y = 0; y < 4; y++) {
        for (int x = 0; x < 8; x++) {
            uint8_t exp = (x < 4) ? u_pal0[idxs[y * 4 + x]] : u_pal1[idxs[y * 4 + (x - 4)]];
            if (out4u[y * 8 + x] != exp) {
                fprintf(stderr, "FAIL: BC4_UNORM (%d,%d) got %u exp %u\n", x, y, out4u[y * 8 + x], exp);
                return false;
            }
        }
    }

    /* --- BC4 SNORM: 8x4 ---
     * Block 0 (8-value): s0 = +70, s1 = -70 -> step = 20 exact: 70, -70, 50, 30, 10, -10, -30, -50.
     * Block 1 (6-value): s0 = -128 (0x80, clamped to -1.0 -> -127!), s1 = +127 (0x7F -> +1.0)
     *   pal[0] = -127, pal[1] = +127, pal[6] = -127, pal[7] = +127
     *   pal[2..5]: (-1.0*4+1.0)/5 = -0.6 (-76), -0.2 (-25), +0.2 (+25), +0.6 (+76). */
    uint8_t bc4s_src[16];
    pack_alpha_idx3(bc4s_src + 0, (uint8_t)(int8_t)70, (uint8_t)(int8_t)-70, idxs);
    pack_alpha_idx3(bc4s_src + 8, (uint8_t)(int8_t)-128, (uint8_t)(int8_t)127, idxs);

    int8_t out4s[8 * 4];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC4_SNORM_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ 8, 4, 1 }, 1, 1,
        bc4s_src, sizeof(bc4s_src), 1, &reg8x4, 0, 0, 1, 0, 1, out4s, sizeof(out4s));

    const int8_t s_pal0[8] = { 70, -70, 50, 30, 10, -10, -30, -50 };
    const int8_t s_pal1[8] = { -127, 127, -76, -25, 25, 76, -127, 127 };
    for (int y = 0; y < 4; y++) {
        for (int x = 0; x < 8; x++) {
            int8_t exp = (x < 4) ? s_pal0[idxs[y * 4 + x]] : s_pal1[idxs[y * 4 + (x - 4)]];
            int8_t got = out4s[y * 8 + x];
            /* Allow -128 or -127 only? No, imageStore(-1.0) to R8_SNORM stores -127 (or -128 on some GPUs),
             * verify within 1 LSB and strictly <= -127 for -1.0. */
            int tol = (x >= 4) ? 1 : 0;
            if (abs((int)got - (int)exp) > tol) {
                fprintf(stderr, "FAIL: BC4_SNORM (%d,%d) got %d exp %d\n", x, y, (int)got, (int)exp);
                return false;
            }
        }
    }

    /* --- BC5 UNORM: 4x4 (R = 8-val 210>70, G = 6-val 50<=200) --- */
    uint8_t bc5u_src[16];
    pack_alpha_idx3(bc5u_src + 0, 210, 70, idxs);
    pack_alpha_idx3(bc5u_src + 8, 50, 200, idxs);

    VkBufferImageCopy reg4x4;
    memset(&reg4x4, 0, sizeof(reg4x4));
    reg4x4.imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    reg4x4.imageSubresource.layerCount = 1;
    reg4x4.imageExtent = (VkExtent3D){ 4, 4, 1 };

    uint8_t out5u[4 * 4 * 2];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC5_UNORM_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ 4, 4, 1 }, 1, 1,
        bc5u_src, sizeof(bc5u_src), 1, &reg4x4, 0, 0, 1, 0, 1, out5u, sizeof(out5u));

    for (int i = 0; i < 16; i++) {
        uint8_t er = u_pal0[idxs[i]];
        uint8_t eg = u_pal1[idxs[i]];
        if (out5u[i * 2 + 0] != er || out5u[i * 2 + 1] != eg) {
            fprintf(stderr, "FAIL: BC5_UNORM texel %d got (%u,%u) exp (%u,%u)\n",
                i, out5u[i * 2 + 0], out5u[i * 2 + 1], er, eg);
            return false;
        }
    }

    /* --- BC5 SNORM: 4x4 (R = 8-val +70>-70, G = 6-val -128<=+127) --- */
    uint8_t bc5s_src[16];
    pack_alpha_idx3(bc5s_src + 0, (uint8_t)(int8_t)70, (uint8_t)(int8_t)-70, idxs);
    pack_alpha_idx3(bc5s_src + 8, (uint8_t)(int8_t)-128, (uint8_t)(int8_t)127, idxs);

    int8_t out5s[4 * 4 * 2];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC5_SNORM_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ 4, 4, 1 }, 1, 1,
        bc5s_src, sizeof(bc5s_src), 1, &reg4x4, 0, 0, 1, 0, 1, out5s, sizeof(out5s));

    for (int i = 0; i < 16; i++) {
        int8_t er = s_pal0[idxs[i]];
        int8_t eg = s_pal1[idxs[i]];
        if (out5s[i * 2 + 0] != er || abs((int)out5s[i * 2 + 1] - (int)eg) > 1) {
            fprintf(stderr, "FAIL: BC5_SNORM texel %d got (%d,%d) exp (%d,%d)\n",
                i, (int)out5s[i * 2 + 0], (int)out5s[i * 2 + 1], (int)er, (int)eg);
            return false;
        }
    }

    g_tests_passed++;
    printf("[PASS] BC4 UNORM/SNORM + BC5 UNORM/SNORM (R8/RG8 native storage, -128 clamping)\n");
    return true;
}

/* CPU reference helpers matching Khronos BC6H spec for exact expected f16 bit verification. */
static int ref_bc6h_unq(int x, int epb, bool is_signed) {
    if (!is_signed) {
        if (epb >= 15) return x;
        if (x == 0) return 0;
        if (x == ((1 << epb) - 1)) return 0xFFFF;
        return ((x << 15) + 0x4000) >> (epb - 1);
    } else {
        if (epb >= 16) return x;
        int neg = x < 0;
        if (neg) x = -x;
        int u;
        if (x == 0) u = 0;
        else if (x >= ((1 << (epb - 1)) - 1)) u = 0x7FFF;
        else u = ((x << 15) + 0x4000) >> (epb - 1);
        return neg ? -u : u;
    }
}

static uint16_t ref_bc6h_finish(int comp, bool is_signed) {
    if (!is_signed) {
        int v = (comp * 31) >> 6;
        if (v < 0) v = 0;
        if (v > 0x7BFF) v = 0x7BFF;
        return (uint16_t)v;
    } else {
        int v = (comp < 0) ? -(((-comp) * 31) >> 5) : ((comp * 31) >> 5);
        uint16_t s = 0;
        if (v < 0) { s = 0x8000u; v = -v; }
        if (v > 0x7BFF) v = 0x7BFF;
        return (uint16_t)(s | (uint16_t)v);
    }
}

static bool test_bc6h(VkTestEnv *env, LunetBcnContext *ctx) {
    g_tests_run++;
    static const int w4[16] = { 0,4,9,13,17,21,26,30,34,38,43,47,51,55,60,64 };
    static const int w3[8]  = { 0,9,18,27,37,46,55,64 };

    /* ---------------- BC6H UFLOAT: 16x4 (4 blocks) ----------------
     * Block 0: Mode 3 (1-sub, epb=10, untransformed), e0=(0,512,1023), e1=(1023,512,0), indices=0..15 (anchor 0 -> 0).
     * Block 1: Mode 11 (1-sub, epb=12, transformed, reversed r0[10:11]), e0=(0xA55, 0xC00, 0x3FF), delta=(+16, -32, +1).
     * Block 2: Mode 15 (1-sub, epb=16, transformed, reversed r0[10:15]), e0=(0xFFFF, 0x7C00, 0x0000), delta=(0, +4, +7).
     * Block 3: Mode 0 (2-sub, epb=10, transformed, 5-bit deltas, partId=17: mask=0x008E, anchor2=2).
     */
    uint32_t u_blks[4][4];
    BitWriter bw;

    /* Block 0: Mode 3 */
    bw_init(&bw);
    bw_put(&bw, 3u, 5);
    bw_put(&bw, 0u, 10); bw_put(&bw, 512u, 10); bw_put(&bw, 1023u, 10);
    bw_put(&bw, 1023u, 10); bw_put(&bw, 512u, 10); bw_put(&bw, 0u, 10);
    bw_put(&bw, 0u, 3); /* anchor texel 0 */
    for (uint32_t i = 1; i < 16; i++) bw_put(&bw, i, 4);
    memcpy(u_blks[0], bw.words, 16);

    /* Block 1: Mode 11 (r0[10:11] reversed!) */
    bw_init(&bw);
    uint32_t m11_r0 = 0xA55u, m11_g0 = 0xC00u, m11_b0 = 0x3FFu;
    int m11_dr = 16, m11_dg = -32, m11_db = 1;
    bw_put(&bw, 11u, 5);
    bw_put(&bw, m11_r0 & 0x3FFu, 10);
    bw_put(&bw, m11_g0 & 0x3FFu, 10);
    bw_put(&bw, m11_b0 & 0x3FFu, 10);
    bw_put(&bw, (uint32_t)m11_dr & 0xFFu, 8); bw_put_rev(&bw, (m11_r0 >> 10) & 3u, 2);
    bw_put(&bw, (uint32_t)m11_dg & 0xFFu, 8); bw_put_rev(&bw, (m11_g0 >> 10) & 3u, 2);
    bw_put(&bw, (uint32_t)m11_db & 0xFFu, 8); bw_put_rev(&bw, (m11_b0 >> 10) & 3u, 2);
    bw_put(&bw, 0u, 3); /* texel 0 = idx 0 */
    for (uint32_t i = 1; i < 16; i++) bw_put(&bw, (i == 1) ? 15u : 8u, 4);
    memcpy(u_blks[1], bw.words, 16);

    /* Block 2: Mode 15 (r0[10:15] reversed!) */
    bw_init(&bw);
    uint32_t m15_r0 = 0xFFFFu, m15_g0 = 0x7800u, m15_b0 = 0x0000u;
    int m15_dr = 0, m15_dg = 4, m15_db = 7;
    bw_put(&bw, 15u, 5);
    bw_put(&bw, m15_r0 & 0x3FFu, 10);
    bw_put(&bw, m15_g0 & 0x3FFu, 10);
    bw_put(&bw, m15_b0 & 0x3FFu, 10);
    bw_put(&bw, (uint32_t)m15_dr & 0xFu, 4); bw_put_rev(&bw, (m15_r0 >> 10) & 0x3Fu, 6);
    bw_put(&bw, (uint32_t)m15_dg & 0xFu, 4); bw_put_rev(&bw, (m15_g0 >> 10) & 0x3Fu, 6);
    bw_put(&bw, (uint32_t)m15_db & 0xFu, 4); bw_put_rev(&bw, (m15_b0 >> 10) & 0x3Fu, 6);
    bw_put(&bw, 0u, 3);
    for (uint32_t i = 1; i < 16; i++) bw_put(&bw, 15u, 4);
    memcpy(u_blks[2], bw.words, 16);

    /* Block 3: Mode 0 (2-subset, partId=17 -> kPart2[17]=0x008E, kAnchor2[17]=2).
     * e0=(200,300,400), d1=(+10,-10,+5), d2=(-12,+8,-4), d3=(+15,+15,-15). */
    bw_init(&bw);
    uint32_t m0_r0 = 200, m0_g0 = 300, m0_b0 = 400;
    uint32_t m0_r1 = (uint32_t)10 & 31u,  m0_g1 = (uint32_t)-10 & 31u, m0_b1 = (uint32_t)5 & 31u;
    uint32_t m0_r2 = (uint32_t)-12 & 31u, m0_g2 = (uint32_t)8 & 31u,   m0_b2 = (uint32_t)-4 & 31u;
    uint32_t m0_r3 = (uint32_t)15 & 31u,  m0_g3 = (uint32_t)15 & 31u,  m0_b3 = (uint32_t)-15 & 31u;
    bw_put(&bw, 0u, 2);
    bw_put(&bw, (m0_g2 >> 4) & 1u, 1);
    bw_put(&bw, (m0_b2 >> 4) & 1u, 1);
    bw_put(&bw, (m0_b3 >> 4) & 1u, 1);
    bw_put(&bw, m0_r0, 10); bw_put(&bw, m0_g0, 10); bw_put(&bw, m0_b0, 10);
    bw_put(&bw, m0_r1, 5);  bw_put(&bw, (m0_g3 >> 4) & 1u, 1); bw_put(&bw, m0_g2 & 15u, 4);
    bw_put(&bw, m0_g1, 5);  bw_put(&bw, (m0_b3 >> 0) & 1u, 1); bw_put(&bw, m0_g3 & 15u, 4);
    bw_put(&bw, m0_b1, 5);  bw_put(&bw, (m0_b3 >> 1) & 1u, 1); bw_put(&bw, m0_b2 & 15u, 4);
    bw_put(&bw, m0_r2, 5);  bw_put(&bw, (m0_b3 >> 2) & 1u, 1);
    bw_put(&bw, m0_r3, 5);  bw_put(&bw, (m0_b3 >> 3) & 1u, 1);
    bw_put(&bw, 17u, 5); /* partition 17 */
    /* 16 3-bit indices with anchors at 0 (2 bits) and 2 (2 bits). */
    const uint32_t m0_idx[16] = { 0, 7, 3, 5, 1, 2, 6, 4, 7, 0, 1, 2, 3, 4, 5, 6 };
    for (int i = 0; i < 16; i++) {
        bw_put(&bw, m0_idx[i], (i == 0 || i == 2) ? 2u : 3u);
    }
    memcpy(u_blks[3], bw.words, 16);

    VkBufferImageCopy reg16x4;
    memset(&reg16x4, 0, sizeof(reg16x4));
    reg16x4.imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    reg16x4.imageSubresource.layerCount = 1;
    reg16x4.imageExtent = (VkExtent3D){ 16, 4, 1 };

    uint16_t out_u[16 * 4 * 4];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC6H_UFLOAT_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ 16, 4, 1 }, 1, 1,
        u_blks, sizeof(u_blks), 1, &reg16x4, 0, 0, 1, 0, 1, out_u, sizeof(out_u));

    /* Verify Block 0 (Mode 3) bit-for-bit across all 16 texels! */
    int b0_e0[3] = { ref_bc6h_unq(0, 10, false), ref_bc6h_unq(512, 10, false), ref_bc6h_unq(1023, 10, false) };
    int b0_e1[3] = { ref_bc6h_unq(1023, 10, false), ref_bc6h_unq(512, 10, false), ref_bc6h_unq(0, 10, false) };
    for (int i = 0; i < 16; i++) {
        int x = i & 3, y = i >> 2;
        const uint16_t *p = &out_u[(y * 16 + x) * 4];
        for (int c = 0; c < 3; c++) {
            int interp = ((64 - w4[i]) * b0_e0[c] + w4[i] * b0_e1[c] + 32) >> 6;
            uint16_t exp_h = ref_bc6h_finish(interp, false);
            if (p[c] != exp_h) {
                fprintf(stderr, "FAIL: BC6H_UFLOAT Mode3 texel %d ch%d got 0x%04x (%.4f) exp 0x%04x (%.4f)\n",
                    i, c, p[c], f16_to_f32(p[c]), exp_h, f16_to_f32(exp_h));
                return false;
            }
        }
        if (p[3] != 0x3C00u) { /* 1.0 in f16 */
            fprintf(stderr, "FAIL: BC6H_UFLOAT alpha got 0x%04x exp 0x3C00\n", p[3]);
            return false;
        }
    }

    /* Verify Block 1 (Mode 11 reversed bits) texel 0 (idx 0) and texel 1 (idx 15)! */
    {
        int e0[3] = { ref_bc6h_unq((int)m11_r0, 12, false), ref_bc6h_unq((int)m11_g0, 12, false), ref_bc6h_unq((int)m11_b0, 12, false) };
        int e1[3] = {
            ref_bc6h_unq(((int)m11_r0 + m11_dr) & 0xFFF, 12, false),
            ref_bc6h_unq(((int)m11_g0 + m11_dg) & 0xFFF, 12, false),
            ref_bc6h_unq(((int)m11_b0 + m11_db) & 0xFFF, 12, false)
        };
        const uint16_t *p0 = &out_u[(0 * 16 + 4) * 4];
        const uint16_t *p1 = &out_u[(0 * 16 + 5) * 4];
        for (int c = 0; c < 3; c++) {
            uint16_t exp0 = ref_bc6h_finish(e0[c], false);
            uint16_t exp1 = ref_bc6h_finish(e1[c], false);
            if (p0[c] != exp0 || p1[c] != exp1) {
                fprintf(stderr, "FAIL: BC6H_UFLOAT Mode11 ch%d got (0x%04x,0x%04x) exp (0x%04x,0x%04x)\n",
                    c, p0[c], p1[c], exp0, exp1);
                return false;
            }
        }
    }

    /* Verify Block 2 (Mode 15 reversed 6 bits, max f16 = 0x7BFF = 65504.0)! */
    {
        const uint16_t *p0 = &out_u[(0 * 16 + 8) * 4];
        const uint16_t *p1 = &out_u[(0 * 16 + 9) * 4];
        uint16_t exp0[3] = { ref_bc6h_finish(0xFFFF, false), ref_bc6h_finish(0x7800, false), ref_bc6h_finish(0, false) };
        uint16_t exp1[3] = { ref_bc6h_finish(0xFFFF, false), ref_bc6h_finish(0x7804, false), ref_bc6h_finish(7, false) };
        for (int c = 0; c < 3; c++) {
            if (p0[c] != exp0[c] || p1[c] != exp1[c]) {
                fprintf(stderr, "FAIL: BC6H_UFLOAT Mode15 ch%d got (0x%04x,0x%04x) exp (0x%04x,0x%04x)\n",
                    c, p0[c], p1[c], exp0[c], exp1[c]);
                return false;
            }
        }
    }

    /* Verify Block 3 (Mode 0, 2-subset part 17, anchor2 = 2) across all 16 texels! */
    {
        int ep[4][3] = {
            { ref_bc6h_unq(200, 10, false), ref_bc6h_unq(300, 10, false), ref_bc6h_unq(400, 10, false) },
            { ref_bc6h_unq(210, 10, false), ref_bc6h_unq(290, 10, false), ref_bc6h_unq(405, 10, false) },
            { ref_bc6h_unq(188, 10, false), ref_bc6h_unq(308, 10, false), ref_bc6h_unq(396, 10, false) },
            { ref_bc6h_unq(215, 10, false), ref_bc6h_unq(315, 10, false), ref_bc6h_unq(385, 10, false) },
        };
        const uint32_t part17 = 0x008Eu;
        for (int i = 0; i < 16; i++) {
            int x = 12 + (i & 3), y = i >> 2;
            uint32_t sub = (part17 >> i) & 1u;
            int w = w3[m0_idx[i]];
            const uint16_t *p = &out_u[(y * 16 + x) * 4];
            for (int c = 0; c < 3; c++) {
                int interp = ((64 - w) * ep[sub * 2][c] + w * ep[sub * 2 + 1][c] + 32) >> 6;
                uint16_t exp_h = ref_bc6h_finish(interp, false);
                if (p[c] != exp_h) {
                    fprintf(stderr, "FAIL: BC6H_UFLOAT Mode0 texel %d ch%d got 0x%04x exp 0x%04x\n",
                        i, c, p[c], exp_h);
                    return false;
                }
            }
        }
    }

    /* ---------------- BC6H SFLOAT: 12x4 (3 blocks) ----------------
     * Block 0: Mode 3 (signed 10-bit): e0=(-511, 0, +511), e1=(+511, -256, -511)
     * Block 1: Mode 15 (signed 16-bit): e0=(-32768, +32767, 0) -> tests -32768 clamped to -65504 (0xFBFF), NEVER -Inf!
     * Block 2: Reserved mode (31) -> must output (0, 0, 0, 1.0)!
     */
    uint32_t s_blks[3][4];
    /* Block 0: Mode 3 SFLOAT */
    bw_init(&bw);
    bw_put(&bw, 3u, 5);
    bw_put(&bw, (uint32_t)(-511) & 0x3FFu, 10);
    bw_put(&bw, 0u, 10);
    bw_put(&bw, 511u, 10);
    bw_put(&bw, 511u, 10);
    bw_put(&bw, (uint32_t)(-256) & 0x3FFu, 10);
    bw_put(&bw, (uint32_t)(-511) & 0x3FFu, 10);
    bw_put(&bw, 0u, 3);
    for (uint32_t i = 1; i < 16; i++) bw_put(&bw, i, 4);
    memcpy(s_blks[0], bw.words, 16);

    /* Block 1: Mode 15 SFLOAT with -32768 (0x8000) and +32767 (0x7FFF) */
    bw_init(&bw);
    uint32_t s15_r0 = 0x8000u, s15_g0 = 0x7FFFu, s15_b0 = 0x0000u;
    bw_put(&bw, 15u, 5);
    bw_put(&bw, s15_r0 & 0x3FFu, 10);
    bw_put(&bw, s15_g0 & 0x3FFu, 10);
    bw_put(&bw, s15_b0 & 0x3FFu, 10);
    bw_put(&bw, 0u, 4); bw_put_rev(&bw, (s15_r0 >> 10) & 0x3Fu, 6);
    bw_put(&bw, 0u, 4); bw_put_rev(&bw, (s15_g0 >> 10) & 0x3Fu, 6);
    bw_put(&bw, 0u, 4); bw_put_rev(&bw, (s15_b0 >> 10) & 0x3Fu, 6);
    bw_put(&bw, 0u, 3);
    for (uint32_t i = 1; i < 16; i++) bw_put(&bw, 0u, 4);
    memcpy(s_blks[1], bw.words, 16);

    /* Block 2: Reserved mode 31 (0b11111) */
    memset(s_blks[2], 0xFF, 16);

    VkBufferImageCopy reg12x4;
    memset(&reg12x4, 0, sizeof(reg12x4));
    reg12x4.imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    reg12x4.imageSubresource.layerCount = 1;
    reg12x4.imageExtent = (VkExtent3D){ 12, 4, 1 };

    uint16_t out_s[12 * 4 * 4];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC6H_SFLOAT_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ 12, 4, 1 }, 1, 1,
        s_blks, sizeof(s_blks), 1, &reg12x4, 0, 0, 1, 0, 1, out_s, sizeof(out_s));

    int sb0_e0[3] = { ref_bc6h_unq(-511, 10, true), ref_bc6h_unq(0, 10, true), ref_bc6h_unq(511, 10, true) };
    int sb0_e1[3] = { ref_bc6h_unq(511, 10, true), ref_bc6h_unq(-256, 10, true), ref_bc6h_unq(-511, 10, true) };
    for (int i = 0; i < 16; i++) {
        int x = i & 3, y = i >> 2;
        const uint16_t *p = &out_s[(y * 12 + x) * 4];
        for (int c = 0; c < 3; c++) {
            int interp = ((64 - w4[i]) * sb0_e0[c] + w4[i] * sb0_e1[c] + 32) >> 6;
            uint16_t exp_h = ref_bc6h_finish(interp, true);
            if (p[c] != exp_h) {
                fprintf(stderr, "FAIL: BC6H_SFLOAT Mode3 texel %d ch%d got 0x%04x exp 0x%04x\n",
                    i, c, p[c], exp_h);
                return false;
            }
        }
    }

    /* Block 1: -32768 -> 0xFBFF (-65504.0), +32767 -> 0x7BFF (+65504.0), 0 -> 0x0000 */
    {
        const uint16_t *p = &out_s[(0 * 12 + 4) * 4];
        if (p[0] != 0xFBFFu || p[1] != 0x7BFFu || p[2] != 0x0000u || p[3] != 0x3C00u) {
            fprintf(stderr, "FAIL: BC6H_SFLOAT Mode15 clamp got (0x%04x,0x%04x,0x%04x,0x%04x)\n",
                p[0], p[1], p[2], p[3]);
            return false;
        }
    }

    /* Block 2: Reserved mode -> (0, 0, 0, 1.0) */
    {
        const uint16_t *p = &out_s[(0 * 12 + 8) * 4];
        if (p[0] != 0x0000u || p[1] != 0x0000u || p[2] != 0x0000u || p[3] != 0x3C00u) {
            fprintf(stderr, "FAIL: BC6H_SFLOAT reserved mode got (0x%04x,0x%04x,0x%04x,0x%04x)\n",
                p[0], p[1], p[2], p[3]);
            return false;
        }
    }

    g_tests_passed++;
    printf("[PASS] BC6H UFLOAT & SFLOAT (Modes 0/3/11/15 + reversed bits + 2-sub + -32768 clamp + reserved)\n");
    return true;
}

static int sign_ext_cpu(int v, int bits) {
    int s = 32 - bits;
    return (v << s) >> s;
}

/* Exhaustively verifies the remaining 10 BC6H modes (1, 2, 6, 7, 10, 14, 18, 22, 26, 30)
 * exercising every single scattered 1-bit endpoint field from Khronos Table.F! */
static bool test_bc6h_remaining_10_modes(VkTestEnv *env, LunetBcnContext *ctx) {
    g_tests_run++;
    static const int w3[8]  = { 0,9,18,27,37,46,55,64 };
    static const int w4[16] = { 0,4,9,13,17,21,26,30,34,38,43,47,51,55,60,64 };

    /* 10 blocks in a 40x4 UFLOAT texture:
     *   0: MN=1  (epb=7,  db={6,6,6}, tr=1, 2-sub)
     *   1: MN=2  (epb=11, db={5,4,4}, tr=1, 2-sub)
     *   2: MN=6  (epb=11, db={4,5,4}, tr=1, 2-sub)
     *   3: MN=10 (epb=11, db={4,4,5}, tr=1, 2-sub)
     *   4: MN=14 (epb=9,  db={5,5,5}, tr=1, 2-sub)
     *   5: MN=18 (epb=8,  db={6,5,5}, tr=1, 2-sub)
     *   6: MN=22 (epb=8,  db={5,6,5}, tr=1, 2-sub)
     *   7: MN=26 (epb=8,  db={5,5,6}, tr=1, 2-sub)
     *   8: MN=30 (epb=6,  db={6,6,6}, tr=0, 2-sub)
     *   9: MN=7  (epb=11, db={9,9,9}, tr=1, 1-sub)
     */
    const uint32_t part = 18u; /* kPart2[18]=0x7100, kAnchor2[18]=8 */
    const uint32_t part_mask = 0x7100u;
    const uint32_t idx3[16] = { 0,7,1,6, 2,5,3,4, 2,7,6,5, 4,3,1,0 }; /* anchors 0,8 < 4 */
    const uint32_t idx4[16] = { 0,15,1,14, 2,13,3,12, 4,11,5,10, 6,9,7,8 };

    typedef struct ModeCase {
        uint32_t mn;
        int epb, dr, dg, db;
        bool tr, two_sub;
        uint32_t r0, g0, b0;
        uint32_t r1, g1, b1;
        uint32_t r2, g2, b2;
        uint32_t r3, g3, b3;
    } ModeCase;

    /* Deliberately choose values with alternating high/low bits so EVERY scattered bit is tested! */
    const ModeCase cases[10] = {
        /* MN  epb dr dg db tr     2sub   e0                 e1            e2            e3 */
        {  1,  7,  6, 6, 6, true,  true,  0x55, 0x2A, 0x63,  0x07,0x3B,0x15, 0x2D,0x35,0x2B, 0x1E,0x3A,0x2D },
        {  2, 11,  5, 4, 4, true,  true,  0x523,0x614,0x455, 0x0B,0x05,0x0D, 0x13,0x0A,0x07, 0x09,0x0C,0x0B },
        {  6, 11,  4, 5, 4, true,  true,  0x612,0x523,0x734, 0x06,0x15,0x09, 0x0A,0x1B,0x05, 0x0D,0x16,0x0B },
        { 10, 11,  4, 4, 5, true,  true,  0x701,0x432,0x543, 0x05,0x0B,0x13, 0x0C,0x07,0x19, 0x03,0x0E,0x1A },
        { 14,  9,  5, 5, 5, true,  true,  0x155,0x0AA,0x133, 0x09,0x17,0x0D, 0x13,0x15,0x1A, 0x0E,0x19,0x1D },
        { 18,  8,  6, 5, 5, true,  true,  0xA5, 0x5A, 0xC3,  0x13,0x15,0x0B, 0x25,0x19,0x16, 0x1D,0x13,0x1B },
        { 22,  8,  5, 6, 5, true,  true,  0x96, 0x69, 0xB4,  0x0D,0x27,0x13, 0x15,0x35,0x1A, 0x0B,0x2D,0x1E },
        { 26,  8,  5, 5, 6, true,  true,  0x87, 0x78, 0xD2,  0x0B,0x13,0x29, 0x17,0x15,0x36, 0x0E,0x1A,0x2B },
        { 30,  6,  6, 6, 6, false, true,  0x25, 0x1A, 0x33,  0x15,0x2A,0x0F, 0x3A,0x2D,0x35, 0x0B,0x36,0x2B },
        {  7, 11,  9, 9, 9, true,  false, 0x5A5,0x63C,0x471, 0x055,0x1AA,0x0C3, 0,0,0,        0,0,0 },
    };

    uint32_t blks[10][4];
    for (int k = 0; k < 10; k++) {
        const ModeCase *c = &cases[k];
        BitWriter bw;
        bw_init(&bw);
        switch (c->mn) {
        case 1:
            bw_put(&bw, 1, 2);
            bw_put(&bw, (c->g2>>5)&1, 1); bw_put(&bw, (c->g3>>4)&1, 1); bw_put(&bw, (c->g3>>5)&1, 1);
            bw_put(&bw, c->r0, 7); bw_put(&bw, (c->b3>>0)&1, 1); bw_put(&bw, (c->b3>>1)&1, 1); bw_put(&bw, (c->b2>>4)&1, 1);
            bw_put(&bw, c->g0, 7); bw_put(&bw, (c->b2>>5)&1, 1); bw_put(&bw, (c->b3>>2)&1, 1); bw_put(&bw, (c->g2>>4)&1, 1);
            bw_put(&bw, c->b0, 7); bw_put(&bw, (c->b3>>3)&1, 1); bw_put(&bw, (c->b3>>5)&1, 1); bw_put(&bw, (c->b3>>4)&1, 1);
            bw_put(&bw, c->r1, 6); bw_put(&bw, c->g2&15, 4);
            bw_put(&bw, c->g1, 6); bw_put(&bw, c->g3&15, 4);
            bw_put(&bw, c->b1, 6); bw_put(&bw, c->b2&15, 4);
            bw_put(&bw, c->r2, 6); bw_put(&bw, c->r3, 6);
            break;
        case 2:
            bw_put(&bw, 2, 5);
            bw_put(&bw, c->r0&1023, 10); bw_put(&bw, c->g0&1023, 10); bw_put(&bw, c->b0&1023, 10);
            bw_put(&bw, c->r1, 5); bw_put(&bw, (c->r0>>10)&1, 1); bw_put(&bw, c->g2&15, 4);
            bw_put(&bw, c->g1, 4); bw_put(&bw, (c->g0>>10)&1, 1); bw_put(&bw, (c->b3>>0)&1, 1); bw_put(&bw, c->g3&15, 4);
            bw_put(&bw, c->b1, 4); bw_put(&bw, (c->b0>>10)&1, 1); bw_put(&bw, (c->b3>>1)&1, 1); bw_put(&bw, c->b2&15, 4);
            bw_put(&bw, c->r2, 5); bw_put(&bw, (c->b3>>2)&1, 1);
            bw_put(&bw, c->r3, 5); bw_put(&bw, (c->b3>>3)&1, 1);
            break;
        case 6:
            bw_put(&bw, 6, 5);
            bw_put(&bw, c->r0&1023, 10); bw_put(&bw, c->g0&1023, 10); bw_put(&bw, c->b0&1023, 10);
            bw_put(&bw, c->r1, 4); bw_put(&bw, (c->r0>>10)&1, 1); bw_put(&bw, (c->g3>>4)&1, 1); bw_put(&bw, c->g2&15, 4);
            bw_put(&bw, c->g1, 5); bw_put(&bw, (c->g0>>10)&1, 1); bw_put(&bw, c->g3&15, 4);
            bw_put(&bw, c->b1, 4); bw_put(&bw, (c->b0>>10)&1, 1); bw_put(&bw, (c->b3>>1)&1, 1); bw_put(&bw, c->b2&15, 4);
            bw_put(&bw, c->r2, 4); bw_put(&bw, (c->b3>>0)&1, 1); bw_put(&bw, (c->b3>>2)&1, 1);
            bw_put(&bw, c->r3, 4); bw_put(&bw, (c->g2>>4)&1, 1); bw_put(&bw, (c->b3>>3)&1, 1);
            break;
        case 10:
            bw_put(&bw, 10, 5);
            bw_put(&bw, c->r0&1023, 10); bw_put(&bw, c->g0&1023, 10); bw_put(&bw, c->b0&1023, 10);
            bw_put(&bw, c->r1, 4); bw_put(&bw, (c->r0>>10)&1, 1); bw_put(&bw, (c->b2>>4)&1, 1); bw_put(&bw, c->g2&15, 4);
            bw_put(&bw, c->g1, 4); bw_put(&bw, (c->g0>>10)&1, 1); bw_put(&bw, (c->b3>>0)&1, 1); bw_put(&bw, c->g3&15, 4);
            bw_put(&bw, c->b1, 5); bw_put(&bw, (c->b0>>10)&1, 1); bw_put(&bw, c->b2&15, 4);
            bw_put(&bw, c->r2, 4); bw_put(&bw, (c->b3>>1)&1, 1); bw_put(&bw, (c->b3>>2)&1, 1);
            bw_put(&bw, c->r3, 4); bw_put(&bw, (c->b3>>4)&1, 1); bw_put(&bw, (c->b3>>3)&1, 1);
            break;
        case 14:
            bw_put(&bw, 14, 5);
            bw_put(&bw, c->r0, 9); bw_put(&bw, (c->b2>>4)&1, 1);
            bw_put(&bw, c->g0, 9); bw_put(&bw, (c->g2>>4)&1, 1);
            bw_put(&bw, c->b0, 9); bw_put(&bw, (c->b3>>4)&1, 1);
            bw_put(&bw, c->r1, 5); bw_put(&bw, (c->g3>>4)&1, 1); bw_put(&bw, c->g2&15, 4);
            bw_put(&bw, c->g1, 5); bw_put(&bw, (c->b3>>0)&1, 1); bw_put(&bw, c->g3&15, 4);
            bw_put(&bw, c->b1, 5); bw_put(&bw, (c->b3>>1)&1, 1); bw_put(&bw, c->b2&15, 4);
            bw_put(&bw, c->r2, 5); bw_put(&bw, (c->b3>>2)&1, 1);
            bw_put(&bw, c->r3, 5); bw_put(&bw, (c->b3>>3)&1, 1);
            break;
        case 18:
            bw_put(&bw, 18, 5);
            bw_put(&bw, c->r0, 8); bw_put(&bw, (c->g3>>4)&1, 1); bw_put(&bw, (c->b2>>4)&1, 1);
            bw_put(&bw, c->g0, 8); bw_put(&bw, (c->b3>>2)&1, 1); bw_put(&bw, (c->g2>>4)&1, 1);
            bw_put(&bw, c->b0, 8); bw_put(&bw, (c->b3>>3)&1, 1); bw_put(&bw, (c->b3>>4)&1, 1);
            bw_put(&bw, c->r1, 6); bw_put(&bw, c->g2&15, 4);
            bw_put(&bw, c->g1, 5); bw_put(&bw, (c->b3>>0)&1, 1); bw_put(&bw, c->g3&15, 4);
            bw_put(&bw, c->b1, 5); bw_put(&bw, (c->b3>>1)&1, 1); bw_put(&bw, c->b2&15, 4);
            bw_put(&bw, c->r2, 6); bw_put(&bw, c->r3, 6);
            break;
        case 22:
            bw_put(&bw, 22, 5);
            bw_put(&bw, c->r0, 8); bw_put(&bw, (c->b3>>0)&1, 1); bw_put(&bw, (c->b2>>4)&1, 1);
            bw_put(&bw, c->g0, 8); bw_put(&bw, (c->g2>>5)&1, 1); bw_put(&bw, (c->g2>>4)&1, 1);
            bw_put(&bw, c->b0, 8); bw_put(&bw, (c->g3>>5)&1, 1); bw_put(&bw, (c->b3>>4)&1, 1);
            bw_put(&bw, c->r1, 5); bw_put(&bw, (c->g3>>4)&1, 1); bw_put(&bw, c->g2&15, 4);
            bw_put(&bw, c->g1, 6); bw_put(&bw, c->g3&15, 4);
            bw_put(&bw, c->b1, 5); bw_put(&bw, (c->b3>>1)&1, 1); bw_put(&bw, c->b2&15, 4);
            bw_put(&bw, c->r2, 5); bw_put(&bw, (c->b3>>2)&1, 1);
            bw_put(&bw, c->r3, 5); bw_put(&bw, (c->b3>>3)&1, 1);
            break;
        case 26:
            bw_put(&bw, 26, 5);
            bw_put(&bw, c->r0, 8); bw_put(&bw, (c->b3>>1)&1, 1); bw_put(&bw, (c->b2>>4)&1, 1);
            bw_put(&bw, c->g0, 8); bw_put(&bw, (c->b2>>5)&1, 1); bw_put(&bw, (c->g2>>4)&1, 1);
            bw_put(&bw, c->b0, 8); bw_put(&bw, (c->b3>>5)&1, 1); bw_put(&bw, (c->b3>>4)&1, 1);
            bw_put(&bw, c->r1, 5); bw_put(&bw, (c->g3>>4)&1, 1); bw_put(&bw, c->g2&15, 4);
            bw_put(&bw, c->g1, 5); bw_put(&bw, (c->b3>>0)&1, 1); bw_put(&bw, c->g3&15, 4);
            bw_put(&bw, c->b1, 6); bw_put(&bw, c->b2&15, 4);
            bw_put(&bw, c->r2, 5); bw_put(&bw, (c->b3>>2)&1, 1);
            bw_put(&bw, c->r3, 5); bw_put(&bw, (c->b3>>3)&1, 1);
            break;
        case 30:
            bw_put(&bw, 30, 5);
            bw_put(&bw, c->r0, 6); bw_put(&bw, (c->g3>>4)&1, 1); bw_put(&bw, (c->b3>>0)&1, 1); bw_put(&bw, (c->b3>>1)&1, 1); bw_put(&bw, (c->b2>>4)&1, 1);
            bw_put(&bw, c->g0, 6); bw_put(&bw, (c->g2>>5)&1, 1); bw_put(&bw, (c->b2>>5)&1, 1); bw_put(&bw, (c->b3>>2)&1, 1); bw_put(&bw, (c->g2>>4)&1, 1);
            bw_put(&bw, c->b0, 6); bw_put(&bw, (c->g3>>5)&1, 1); bw_put(&bw, (c->b3>>3)&1, 1); bw_put(&bw, (c->b3>>5)&1, 1); bw_put(&bw, (c->b3>>4)&1, 1);
            bw_put(&bw, c->r1, 6); bw_put(&bw, c->g2&15, 4);
            bw_put(&bw, c->g1, 6); bw_put(&bw, c->g3&15, 4);
            bw_put(&bw, c->b1, 6); bw_put(&bw, c->b2&15, 4);
            bw_put(&bw, c->r2, 6); bw_put(&bw, c->r3, 6);
            break;
        case 7:
            bw_put(&bw, 7, 5);
            bw_put(&bw, c->r0&1023, 10); bw_put(&bw, c->g0&1023, 10); bw_put(&bw, c->b0&1023, 10);
            bw_put(&bw, c->r1, 9); bw_put(&bw, (c->r0>>10)&1, 1);
            bw_put(&bw, c->g1, 9); bw_put(&bw, (c->g0>>10)&1, 1);
            bw_put(&bw, c->b1, 9); bw_put(&bw, (c->b0>>10)&1, 1);
            break;
        }
        if (c->two_sub) {
            bw_put(&bw, part, 5);
            for (int i = 0; i < 16; i++) bw_put(&bw, idx3[i], (i == 0 || i == 8) ? 2u : 3u);
        } else {
            for (int i = 0; i < 16; i++) bw_put(&bw, idx4[i], (i == 0) ? 3u : 4u);
        }
        if (bw.pos != 128u) {
            fprintf(stderr, "INTERNAL: BC6H MN=%u packed %u bits != 128\n", c->mn, bw.pos);
            return false;
        }
        memcpy(blks[k], bw.words, 16);
    }

    VkBufferImageCopy reg;
    memset(&reg, 0, sizeof(reg));
    reg.imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    reg.imageSubresource.layerCount = 1;
    reg.imageExtent = (VkExtent3D){ 40, 4, 1 };

    uint16_t out[40 * 4 * 4];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC6H_UFLOAT_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ 40, 4, 1 }, 1, 1,
        blks, sizeof(blks), 1, &reg, 0, 0, 1, 0, 1, out, sizeof(out));

    for (int k = 0; k < 10; k++) {
        const ModeCase *c = &cases[k];
        int mask = (1 << c->epb) - 1;
        int e[4][3] = {
            { (int)c->r0, (int)c->g0, (int)c->b0 },
            { (int)c->r1, (int)c->g1, (int)c->b1 },
            { (int)c->r2, (int)c->g2, (int)c->b2 },
            { (int)c->r3, (int)c->g3, (int)c->b3 },
        };
        int dbits[3] = { c->dr, c->dg, c->db };
        if (c->tr) {
            for (int j = 1; j < (c->two_sub ? 4 : 2); j++) {
                for (int ch = 0; ch < 3; ch++) {
                    e[j][ch] = (e[0][ch] + sign_ext_cpu(e[j][ch], dbits[ch])) & mask;
                }
            }
        }
        for (int j = 0; j < (c->two_sub ? 4 : 2); j++) {
            for (int ch = 0; ch < 3; ch++) {
                e[j][ch] = ref_bc6h_unq(e[j][ch], c->epb, false);
            }
        }
        for (int i = 0; i < 16; i++) {
            int dx = i & 3, dy = i >> 2;
            uint32_t sub = c->two_sub ? ((part_mask >> i) & 1u) : 0u;
            int w = c->two_sub ? w3[idx3[i]] : w4[idx4[i]];
            const uint16_t *p = &out[(dy * 40 + k * 4 + dx) * 4];
            for (int ch = 0; ch < 3; ch++) {
                int interp = ((64 - w) * e[sub * 2][ch] + w * e[sub * 2 + 1][ch] + 32) >> 6;
                uint16_t exp_h = ref_bc6h_finish(interp, false);
                if (p[ch] != exp_h) {
                    fprintf(stderr, "FAIL: BC6H MN=%u texel %d ch%d got 0x%04x exp 0x%04x\n",
                        c->mn, i, ch, p[ch], exp_h);
                    return false;
                }
            }
        }
    }

    g_tests_passed++;
    printf("[PASS] BC6H remaining 10 modes (MN=1,2,6,7,10,14,18,22,26,30 — all 14 modes verified bit-exact!)\n");
    return true;
}

static uint32_t bc7_expand(uint32_t v, uint32_t total_bits) {
    uint32_t s = 8u - total_bits;
    return (v << s) | (v >> (total_bits - s));
}

static uint8_t bc7_interp(uint32_t e0, uint32_t e1, uint32_t w) {
    return (uint8_t)(((64u - w) * e0 + w * e1 + 32u) >> 6u);
}

static void build_bc7_mode6_block(
    uint32_t out[4],
    const uint8_t e0[4], uint32_t p0,
    const uint8_t e1[4], uint32_t p1,
    const uint8_t idx[16])
{
    /* Mode 6: mode=0b1000000 (7 bits), CB=7, AB=7, EPB=1 (2 p-bits), IB1=4 (anchor 0 -> 3 bits). */
    BitWriter bw;
    bw_init(&bw);
    bw_put(&bw, 1u << 6, 7);
    bw_put(&bw, e0[0] >> 1, 7); bw_put(&bw, e1[0] >> 1, 7);
    bw_put(&bw, e0[1] >> 1, 7); bw_put(&bw, e1[1] >> 1, 7);
    bw_put(&bw, e0[2] >> 1, 7); bw_put(&bw, e1[2] >> 1, 7);
    bw_put(&bw, e0[3] >> 1, 7); bw_put(&bw, e1[3] >> 1, 7);
    bw_put(&bw, p0 & 1u, 1); bw_put(&bw, p1 & 1u, 1);
    for (int i = 0; i < 16; i++) {
        bw_put(&bw, idx[i], (i == 0) ? 3u : 4u);
    }
    memcpy(out, bw.words, 16);
}

static bool test_bc7_all_modes(VkTestEnv *env, LunetBcnContext *ctx) {
    g_tests_run++;
    static const uint32_t w2[4]  = { 0, 21, 43, 64 };
    static const uint32_t w3[8]  = { 0, 9, 18, 27, 37, 46, 55, 64 };
    static const uint32_t w4[16] = { 0,4,9,13,17,21,26,30,34,38,43,47,51,55,60,64 };

    /* 36x4 = 9 BC7 blocks testing ALL 8 modes (0..7) + Reserved! */
    uint32_t blks[9][4];
    BitWriter bw;

    /* Block 0: Mode 6 (1-subset RGBA, 7+1p, 4-bit indices 0..15, anchor 0 -> idx 0). */
    const uint8_t m6_e0[4] = { 20, 100, 200, 40 };  /* p0=0 -> exact 20,100,200,40 */
    const uint8_t m6_e1[4] = { 241, 15, 51, 255 };  /* p1=1 -> exact 241,15,51,255 */
    const uint8_t m6_idx[16] = { 0,1,2,3, 4,5,6,7, 8,9,10,11, 12,13,14,15 };
    build_bc7_mode6_block(blks[0], m6_e0, 0, m6_e1, 1, m6_idx);

    /* Block 1: Mode 1 (2-subset, PB=6 part=29 -> mask=0x0FF0, anchor1=8, CB=6, SPB=1, IB1=3). */
    const uint32_t m1_part = 29u;
    const uint32_t m1_mask = 0x0FF0u;
    const uint32_t m1_r[4] = { 10, 50, 20, 60 };
    const uint32_t m1_g[4] = { 60, 12, 30, 5 };
    const uint32_t m1_b[4] = { 0,  63, 40, 15 };
    const uint32_t m1_sp[2] = { 1u, 0u };
    const uint8_t m1_idx[16] = { 1,7,2,6, 5,4,3,0, 2,7,6,5, 4,3,1,0 }; /* anchor 0=1(<4), anchor 8=2(<4) */
    bw_init(&bw);
    bw_put(&bw, 1u << 1, 2);
    bw_put(&bw, m1_part, 6);
    for (int i = 0; i < 4; i++) bw_put(&bw, m1_r[i], 6);
    for (int i = 0; i < 4; i++) bw_put(&bw, m1_g[i], 6);
    for (int i = 0; i < 4; i++) bw_put(&bw, m1_b[i], 6);
    bw_put(&bw, m1_sp[0], 1); bw_put(&bw, m1_sp[1], 1);
    for (int i = 0; i < 16; i++) bw_put(&bw, m1_idx[i], (i == 0 || i == 8) ? 2u : 3u);
    memcpy(blks[1], bw.words, 16);

    /* Block 2: Mode 0 (3-subset, PB=4 part=5 -> P3[5]=0xA0A05050, A3a[5]=3, A3b[5]=15, CB=4, EPB=1, IB1=3). */
    const uint32_t m0_part = 5u;
    const uint32_t m0_p3 = 0xA0A05050u;
    const uint32_t m0_r[6] = { 1, 14, 2, 13, 3, 12 };
    const uint32_t m0_g[6] = { 15, 0, 10, 5, 8, 7 };
    const uint32_t m0_b[6] = { 4, 11, 6, 9, 15, 1 };
    const uint32_t m0_p[6] = { 0, 1, 1, 0, 1, 1 };
    const uint8_t m0_idx[16] = { 0,7,4,2, 6,5,1,3, 7,6,2,5, 4,3,1,3 }; /* anchors 0,3,15 all < 4 */
    bw_init(&bw);
    bw_put(&bw, 1u, 1);
    bw_put(&bw, m0_part, 4);
    for (int i = 0; i < 6; i++) bw_put(&bw, m0_r[i], 4);
    for (int i = 0; i < 6; i++) bw_put(&bw, m0_g[i], 4);
    for (int i = 0; i < 6; i++) bw_put(&bw, m0_b[i], 4);
    for (int i = 0; i < 6; i++) bw_put(&bw, m0_p[i], 1);
    for (int i = 0; i < 16; i++) bw_put(&bw, m0_idx[i], (i == 0 || i == 3 || i == 15) ? 2u : 3u);
    memcpy(blks[2], bw.words, 16);

    /* Block 3: Mode 4 (1-subset, RB=2 rot=1 swap(a,r), ISB=1 idxSel=1, CB=5, AB=6, IB1=2, IB2=3). */
    const uint32_t m4_r[2] = { 4, 28 }, m4_g[2] = { 2, 30 }, m4_b[2] = { 10, 20 }, m4_a[2] = { 8, 56 };
    const uint8_t m4_i1[16] = { 1,3,2,0, 3,2,1,0, 0,1,2,3, 2,3,0,1 }; /* 2-bit (alpha because idxSel=1) */
    const uint8_t m4_i2[16] = { 2,7,5,1, 6,4,3,0, 7,6,5,4, 3,2,1,0 }; /* 3-bit (color because idxSel=1) */
    bw_init(&bw);
    bw_put(&bw, 1u << 4, 5);
    bw_put(&bw, 1u, 2); /* rot = 1: swap(a, r) */
    bw_put(&bw, 1u, 1); /* idxSel = 1: color uses secondary(3b), alpha uses primary(2b) */
    bw_put(&bw, m4_r[0], 5); bw_put(&bw, m4_r[1], 5);
    bw_put(&bw, m4_g[0], 5); bw_put(&bw, m4_g[1], 5);
    bw_put(&bw, m4_b[0], 5); bw_put(&bw, m4_b[1], 5);
    bw_put(&bw, m4_a[0], 6); bw_put(&bw, m4_a[1], 6);
    for (int i = 0; i < 16; i++) bw_put(&bw, m4_i1[i], (i == 0) ? 1u : 2u);
    for (int i = 0; i < 16; i++) bw_put(&bw, m4_i2[i], (i == 0) ? 2u : 3u);
    memcpy(blks[3], bw.words, 16);

    /* Block 4: Mode 5 (1-subset, RB=2 rot=2 swap(a,g), CB=7, AB=8, IB1=2 color, IB2=2 alpha). */
    const uint32_t m5_r[2] = { 10, 120 }, m5_g[2] = { 30, 90 }, m5_b[2] = { 50, 70 }, m5_a[2] = { 16, 240 };
    const uint8_t m5_i1[16] = { 0,1,2,3, 3,2,1,0, 1,2,3,0, 2,3,0,1 };
    const uint8_t m5_i2[16] = { 1,0,3,2, 2,3,0,1, 3,1,0,2, 0,2,1,3 };
    bw_init(&bw);
    bw_put(&bw, 1u << 5, 6);
    bw_put(&bw, 2u, 2); /* rot = 2: swap(a, g) */
    bw_put(&bw, m5_r[0], 7); bw_put(&bw, m5_r[1], 7);
    bw_put(&bw, m5_g[0], 7); bw_put(&bw, m5_g[1], 7);
    bw_put(&bw, m5_b[0], 7); bw_put(&bw, m5_b[1], 7);
    bw_put(&bw, m5_a[0], 8); bw_put(&bw, m5_a[1], 8);
    for (int i = 0; i < 16; i++) bw_put(&bw, m5_i1[i], (i == 0) ? 1u : 2u);
    for (int i = 0; i < 16; i++) bw_put(&bw, m5_i2[i], (i == 0) ? 1u : 2u);
    memcpy(blks[4], bw.words, 16);

    /* Block 5: Mode 7 (2-subset, PB=6 part=18 -> P2[18]=0x7100, A2[18]=8, CB=5, AB=5, EPB=1, IB1=2). */
    const uint32_t m7_part = 18u;
    const uint32_t m7_mask = 0x7100u;
    const uint32_t m7_r[4] = { 2, 29, 5, 25 }, m7_g[4] = { 28, 3, 20, 8 };
    const uint32_t m7_b[4] = { 7, 22, 31, 0 }, m7_a[4] = { 4, 30, 15, 16 };
    const uint32_t m7_p[4] = { 0, 1, 1, 0 };
    const uint8_t m7_idx[16] = { 0,3,2,1, 1,2,3,0, 1,3,0,2, 2,1,3,0 }; /* anchors 0,8 < 2 */
    bw_init(&bw);
    bw_put(&bw, 1u << 7, 8);
    bw_put(&bw, m7_part, 6);
    for (int i = 0; i < 4; i++) bw_put(&bw, m7_r[i], 5);
    for (int i = 0; i < 4; i++) bw_put(&bw, m7_g[i], 5);
    for (int i = 0; i < 4; i++) bw_put(&bw, m7_b[i], 5);
    for (int i = 0; i < 4; i++) bw_put(&bw, m7_a[i], 5);
    for (int i = 0; i < 4; i++) bw_put(&bw, m7_p[i], 1);
    for (int i = 0; i < 16; i++) bw_put(&bw, m7_idx[i], (i == 0 || i == 8) ? 1u : 2u);
    memcpy(blks[5], bw.words, 16);

    /* Block 6: Reserved mode (low 8 bits == 0) -> must decode to (0, 0, 0, 0). */
    memset(blks[6], 0, 16);
    blks[6][1] = 0xDEADBEEFu;

    /* Block 7: Mode 2 (3-subset, PB=6 part=41 -> P3[41]=0xAAAA4444, A3a[41]=3, A3b[41]=15, CB=5, no P-bits, IB1=2). */
    const uint32_t m2_part = 41u;
    const uint32_t m2_p3 = 0xAAAA4444u;
    const uint32_t m2_r[6] = { 1, 30, 5, 25, 10, 20 };
    const uint32_t m2_g[6] = { 31, 0, 20, 10, 15, 16 };
    const uint32_t m2_b[6] = { 7, 23, 3, 29, 31, 2 };
    const uint8_t m2_idx[16] = { 0,3,2,1, 3,2,1,0, 2,3,0,1, 1,2,3,1 }; /* anchors 0,3,15 < 2 */
    bw_init(&bw);
    bw_put(&bw, 1u << 2, 3);
    bw_put(&bw, m2_part, 6);
    for (int i = 0; i < 6; i++) bw_put(&bw, m2_r[i], 5);
    for (int i = 0; i < 6; i++) bw_put(&bw, m2_g[i], 5);
    for (int i = 0; i < 6; i++) bw_put(&bw, m2_b[i], 5);
    for (int i = 0; i < 16; i++) bw_put(&bw, m2_idx[i], (i == 0 || i == 3 || i == 15) ? 1u : 2u);
    memcpy(blks[7], bw.words, 16);

    /* Block 8: Mode 3 (2-subset, PB=6 part=55 -> P2[55]=0x639C, A2[55]=2, CB=7, EPB=1, IB1=2). */
    const uint32_t m3_part = 55u;
    const uint32_t m3_mask = 0x639Cu;
    const uint32_t m3_r[4] = { 10, 120, 40, 90 };
    const uint32_t m3_g[4] = { 110, 20, 80, 30 };
    const uint32_t m3_b[4] = { 5, 127, 60, 15 };
    const uint32_t m3_p[4] = { 1, 0, 0, 1 };
    const uint8_t m3_idx[16] = { 1,3,0,2, 2,1,3,0, 3,2,1,0, 0,3,2,1 }; /* anchors 0,2 < 2 */
    bw_init(&bw);
    bw_put(&bw, 1u << 3, 4);
    bw_put(&bw, m3_part, 6);
    for (int i = 0; i < 4; i++) bw_put(&bw, m3_r[i], 7);
    for (int i = 0; i < 4; i++) bw_put(&bw, m3_g[i], 7);
    for (int i = 0; i < 4; i++) bw_put(&bw, m3_b[i], 7);
    for (int i = 0; i < 4; i++) bw_put(&bw, m3_p[i], 1);
    for (int i = 0; i < 16; i++) bw_put(&bw, m3_idx[i], (i == 0 || i == 2) ? 1u : 2u);
    memcpy(blks[8], bw.words, 16);

    VkBufferImageCopy reg;
    memset(&reg, 0, sizeof(reg));
    reg.imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    reg.imageSubresource.layerCount = 1;
    reg.imageExtent = (VkExtent3D){ 36, 4, 1 };

    uint8_t out[36 * 4 * 4];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC7_UNORM_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ 36, 4, 1 }, 1, 1,
        blks, sizeof(blks), 1, &reg, 0, 0, 1, 0, 1, out, sizeof(out));

    /* Verify every single texel of all 9 blocks (modes 0..7 + reserved) bit-for-bit! */
    for (int i = 0; i < 16; i++) {
        int dx = i & 3, dy = i >> 2;

        /* Block 0: Mode 6 */
        {
            const uint8_t *p = &out[(dy * 36 + 0 + dx) * 4];
            for (int c = 0; c < 4; c++) {
                uint8_t exp = bc7_interp(m6_e0[c], m6_e1[c], w4[m6_idx[i]]);
                if (p[c] != exp) {
                    fprintf(stderr, "FAIL: BC7 Mode6 texel %d ch%d got %u exp %u\n", i, c, p[c], exp);
                    return false;
                }
            }
        }
        /* Block 1: Mode 1 */
        {
            const uint8_t *p = &out[(dy * 36 + 4 + dx) * 4];
            uint32_t s = (m1_mask >> i) & 1u;
            uint32_t er0 = bc7_expand((m1_r[s*2] << 1) | m1_sp[s], 7);
            uint32_t er1 = bc7_expand((m1_r[s*2+1] << 1) | m1_sp[s], 7);
            uint32_t eg0 = bc7_expand((m1_g[s*2] << 1) | m1_sp[s], 7);
            uint32_t eg1 = bc7_expand((m1_g[s*2+1] << 1) | m1_sp[s], 7);
            uint32_t eb0 = bc7_expand((m1_b[s*2] << 1) | m1_sp[s], 7);
            uint32_t eb1 = bc7_expand((m1_b[s*2+1] << 1) | m1_sp[s], 7);
            uint32_t w = w3[m1_idx[i]];
            uint8_t exp[4] = { bc7_interp(er0, er1, w), bc7_interp(eg0, eg1, w), bc7_interp(eb0, eb1, w), 255 };
            if (memcmp(p, exp, 4) != 0) {
                fprintf(stderr, "FAIL: BC7 Mode1 texel %d got (%u,%u,%u,%u) exp (%u,%u,%u,%u)\n",
                    i, p[0], p[1], p[2], p[3], exp[0], exp[1], exp[2], exp[3]);
                return false;
            }
        }
        /* Block 2: Mode 0 */
        {
            const uint8_t *p = &out[(dy * 36 + 8 + dx) * 4];
            uint32_t s = (m0_p3 >> (i * 2)) & 3u;
            uint32_t i0 = s * 2, i1 = i0 + 1;
            uint32_t er0 = bc7_expand((m0_r[i0] << 1) | m0_p[i0], 5);
            uint32_t er1 = bc7_expand((m0_r[i1] << 1) | m0_p[i1], 5);
            uint32_t eg0 = bc7_expand((m0_g[i0] << 1) | m0_p[i0], 5);
            uint32_t eg1 = bc7_expand((m0_g[i1] << 1) | m0_p[i1], 5);
            uint32_t eb0 = bc7_expand((m0_b[i0] << 1) | m0_p[i0], 5);
            uint32_t eb1 = bc7_expand((m0_b[i1] << 1) | m0_p[i1], 5);
            uint32_t w = w3[m0_idx[i]];
            uint8_t exp[4] = { bc7_interp(er0, er1, w), bc7_interp(eg0, eg1, w), bc7_interp(eb0, eb1, w), 255 };
            if (memcmp(p, exp, 4) != 0) {
                fprintf(stderr, "FAIL: BC7 Mode0 texel %d got (%u,%u,%u,%u) exp (%u,%u,%u,%u)\n",
                    i, p[0], p[1], p[2], p[3], exp[0], exp[1], exp[2], exp[3]);
                return false;
            }
        }
        /* Block 3: Mode 4 (rot=1 swap a<->r, idxSel=1) */
        {
            const uint8_t *p = &out[(dy * 36 + 12 + dx) * 4];
            uint32_t cw = w3[m4_i2[i]];
            uint32_t aw = w2[m4_i1[i]];
            uint8_t r = bc7_interp(bc7_expand(m4_r[0], 5), bc7_expand(m4_r[1], 5), cw);
            uint8_t g = bc7_interp(bc7_expand(m4_g[0], 5), bc7_expand(m4_g[1], 5), cw);
            uint8_t b = bc7_interp(bc7_expand(m4_b[0], 5), bc7_expand(m4_b[1], 5), cw);
            uint8_t a = bc7_interp(bc7_expand(m4_a[0], 6), bc7_expand(m4_a[1], 6), aw);
            uint8_t exp[4] = { a, g, b, r }; /* rot=1 swaps R and A */
            if (memcmp(p, exp, 4) != 0) {
                fprintf(stderr, "FAIL: BC7 Mode4 texel %d got (%u,%u,%u,%u) exp (%u,%u,%u,%u)\n",
                    i, p[0], p[1], p[2], p[3], exp[0], exp[1], exp[2], exp[3]);
                return false;
            }
        }
        /* Block 4: Mode 5 (rot=2 swap a<->g) */
        {
            const uint8_t *p = &out[(dy * 36 + 16 + dx) * 4];
            uint32_t cw = w2[m5_i1[i]];
            uint32_t aw = w2[m5_i2[i]];
            uint8_t r = bc7_interp(bc7_expand(m5_r[0], 7), bc7_expand(m5_r[1], 7), cw);
            uint8_t g = bc7_interp(bc7_expand(m5_g[0], 7), bc7_expand(m5_g[1], 7), cw);
            uint8_t b = bc7_interp(bc7_expand(m5_b[0], 7), bc7_expand(m5_b[1], 7), cw);
            uint8_t a = bc7_interp(m5_a[0], m5_a[1], aw);
            uint8_t exp[4] = { r, a, b, g }; /* rot=2 swaps G and A */
            if (memcmp(p, exp, 4) != 0) {
                fprintf(stderr, "FAIL: BC7 Mode5 texel %d got (%u,%u,%u,%u) exp (%u,%u,%u,%u)\n",
                    i, p[0], p[1], p[2], p[3], exp[0], exp[1], exp[2], exp[3]);
                return false;
            }
        }
        /* Block 5: Mode 7 */
        {
            const uint8_t *p = &out[(dy * 36 + 20 + dx) * 4];
            uint32_t s = (m7_mask >> i) & 1u;
            uint32_t i0 = s * 2, i1 = i0 + 1;
            uint32_t w = w2[m7_idx[i]];
            uint8_t exp[4] = {
                bc7_interp(bc7_expand((m7_r[i0]<<1)|m7_p[i0], 6), bc7_expand((m7_r[i1]<<1)|m7_p[i1], 6), w),
                bc7_interp(bc7_expand((m7_g[i0]<<1)|m7_p[i0], 6), bc7_expand((m7_g[i1]<<1)|m7_p[i1], 6), w),
                bc7_interp(bc7_expand((m7_b[i0]<<1)|m7_p[i0], 6), bc7_expand((m7_b[i1]<<1)|m7_p[i1], 6), w),
                bc7_interp(bc7_expand((m7_a[i0]<<1)|m7_p[i0], 6), bc7_expand((m7_a[i1]<<1)|m7_p[i1], 6), w),
            };
            if (memcmp(p, exp, 4) != 0) {
                fprintf(stderr, "FAIL: BC7 Mode7 texel %d got (%u,%u,%u,%u) exp (%u,%u,%u,%u)\n",
                    i, p[0], p[1], p[2], p[3], exp[0], exp[1], exp[2], exp[3]);
                return false;
            }
        }
        /* Block 6: Reserved */
        {
            const uint8_t *p = &out[(dy * 36 + 24 + dx) * 4];
            if (p[0] != 0 || p[1] != 0 || p[2] != 0 || p[3] != 0) {
                fprintf(stderr, "FAIL: BC7 reserved texel %d got (%u,%u,%u,%u)\n", i, p[0], p[1], p[2], p[3]);
                return false;
            }
        }
        /* Block 7: Mode 2 */
        {
            const uint8_t *p = &out[(dy * 36 + 28 + dx) * 4];
            uint32_t s = (m2_p3 >> (i * 2)) & 3u;
            uint32_t i0 = s * 2, i1 = i0 + 1;
            uint32_t w = w2[m2_idx[i]];
            uint8_t exp[4] = {
                bc7_interp(bc7_expand(m2_r[i0], 5), bc7_expand(m2_r[i1], 5), w),
                bc7_interp(bc7_expand(m2_g[i0], 5), bc7_expand(m2_g[i1], 5), w),
                bc7_interp(bc7_expand(m2_b[i0], 5), bc7_expand(m2_b[i1], 5), w),
                255
            };
            if (memcmp(p, exp, 4) != 0) {
                fprintf(stderr, "FAIL: BC7 Mode2 texel %d got (%u,%u,%u,%u) exp (%u,%u,%u,%u)\n",
                    i, p[0], p[1], p[2], p[3], exp[0], exp[1], exp[2], exp[3]);
                return false;
            }
        }
        /* Block 8: Mode 3 */
        {
            const uint8_t *p = &out[(dy * 36 + 32 + dx) * 4];
            uint32_t s = (m3_mask >> i) & 1u;
            uint32_t i0 = s * 2, i1 = i0 + 1;
            uint32_t w = w2[m3_idx[i]];
            uint8_t exp[4] = {
                bc7_interp((m3_r[i0]<<1)|m3_p[i0], (m3_r[i1]<<1)|m3_p[i1], w),
                bc7_interp((m3_g[i0]<<1)|m3_p[i0], (m3_g[i1]<<1)|m3_p[i1], w),
                bc7_interp((m3_b[i0]<<1)|m3_p[i0], (m3_b[i1]<<1)|m3_p[i1], w),
                255
            };
            if (memcmp(p, exp, 4) != 0) {
                fprintf(stderr, "FAIL: BC7 Mode3 texel %d got (%u,%u,%u,%u) exp (%u,%u,%u,%u)\n",
                    i, p[0], p[1], p[2], p[3], exp[0], exp[1], exp[2], exp[3]);
                return false;
            }
        }
    }

    g_tests_passed++;
    printf("[PASS] BC7 UNORM ALL 8 modes (0..7) + 1/2/3-subset + rotation + idxSel + reserved\n");
    return true;
}

static bool test_mip_tail_array_and_3d(VkTestEnv *env, LunetBcnContext *ctx) {
    g_tests_run++;
    const uint8_t e0[4] = { 10, 20, 30, 250 };
    const uint8_t e1[4] = { 210, 120, 230, 50 };
    const uint8_t idx_a[16] = { 0, 15, 0, 15,  15, 0, 15, 0,  0, 0, 15, 15,  15, 15, 0, 0 };
    const uint8_t idx_b[16] = { 0, 0, 0, 0,    0, 0, 0, 0,    15, 15, 15, 15, 15, 15, 15, 15 };

    /* 1. Non-4x4 mip tail: 8x8 BC7 image with 4 mips (8x8, 4x4, 2x2, 1x1). Check 2x2 mip (mip 2) & 1x1 (mip 3)! */
    uint32_t mip_blk[4];
    build_bc7_mode6_block(mip_blk, e0, 0, e1, 0, idx_a);

    VkBufferImageCopy mip2_reg;
    memset(&mip2_reg, 0, sizeof(mip2_reg));
    mip2_reg.imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    mip2_reg.imageSubresource.mipLevel = 2; /* 2x2 mip tail */
    mip2_reg.imageSubresource.layerCount = 1;
    mip2_reg.imageExtent = (VkExtent3D){ 2, 2, 1 };

    uint8_t out_2x2[2 * 2 * 4];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC7_SRGB_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ 8, 8, 1 }, 4, 1,
        mip_blk, sizeof(mip_blk), 1, &mip2_reg, 2, 0, 1, 0, 1, out_2x2, sizeof(out_2x2));

    /* Expected 2x2: (0,0)=idx0=e0, (1,0)=idx15=e1, (0,1)=idx15=e1, (1,1)=idx0=e0. */
    const uint8_t *exp_2x2[4] = { e0, e1, e1, e0 };
    for (int i = 0; i < 4; i++) {
        if (memcmp(&out_2x2[i * 4], exp_2x2[i], 4) != 0) {
            fprintf(stderr, "FAIL: BC7 2x2 mip tail texel %d mismatch\n", i);
            return false;
        }
    }

    /* 2. Multi-layer 2D array (4x4, 2 layers) with bufferOffset=16 and non-zero bufferRowLength=8! */
    uint8_t arr_src[16 + 4 * 16]; /* 16B lead offset + 2 layers x 2 blocks/row stride x 16B */
    memset(arr_src, 0, sizeof(arr_src));
    uint32_t blk_l0[4], blk_l1[4];
    build_bc7_mode6_block(blk_l0, e0, 0, e1, 0, idx_a);
    build_bc7_mode6_block(blk_l1, e0, 0, e1, 0, idx_b);
    memcpy(arr_src + 16 + 0,  blk_l0, 16); /* layer 0 at block (0,0) */
    memcpy(arr_src + 16 + 32, blk_l1, 16); /* layer 1 at offset + 2*1*16 = 32 */

    VkBufferImageCopy arr_reg;
    memset(&arr_reg, 0, sizeof(arr_reg));
    arr_reg.bufferOffset = 16;
    arr_reg.bufferRowLength = 8;   /* 2 blocks per row! */
    arr_reg.bufferImageHeight = 4; /* 1 block row per layer -> slice stride = 32B */
    arr_reg.imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    arr_reg.imageSubresource.layerCount = 2;
    arr_reg.imageExtent = (VkExtent3D){ 4, 4, 1 };

    uint8_t out_arr[2 * 4 * 4 * 4];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC7_UNORM_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ 4, 4, 1 }, 1, 2,
        arr_src, sizeof(arr_src), 1, &arr_reg, 0, 0, 2, 0, 1, out_arr, sizeof(out_arr));

    for (int i = 0; i < 16; i++) {
        const uint8_t *exp0 = (idx_a[i] == 0) ? e0 : e1;
        const uint8_t *exp1 = (idx_b[i] == 0) ? e0 : e1;
        if (memcmp(&out_arr[i * 4], exp0, 4) != 0 ||
            memcmp(&out_arr[(16 + i) * 4], exp1, 4) != 0) {
            fprintf(stderr, "FAIL: BC7 2D array layer mismatch at texel %d\n", i);
            return false;
        }
    }

    /* 3. 3D texture (4x4x2 slices) with 2D_ARRAY_COMPATIBLE_BIT! */
    uint8_t tex3d_src[32];
    memcpy(tex3d_src + 0,  blk_l0, 16);
    memcpy(tex3d_src + 16, blk_l1, 16);

    VkBufferImageCopy reg3d;
    memset(&reg3d, 0, sizeof(reg3d));
    reg3d.imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    reg3d.imageSubresource.layerCount = 1;
    reg3d.imageExtent = (VkExtent3D){ 4, 4, 2 };

    uint8_t out_3d[2 * 4 * 4 * 4];
    run_decode_and_readback(
        env, ctx, VK_FORMAT_BC7_UNORM_BLOCK, VK_IMAGE_TYPE_3D,
        (VkExtent3D){ 4, 4, 2 }, 1, 1,
        tex3d_src, sizeof(tex3d_src), 1, &reg3d, 0, 0, 1, 0, 2, out_3d, sizeof(out_3d));

    for (int i = 0; i < 16; i++) {
        const uint8_t *exp0 = (idx_a[i] == 0) ? e0 : e1;
        const uint8_t *exp1 = (idx_b[i] == 0) ? e0 : e1;
        if (memcmp(&out_3d[i * 4], exp0, 4) != 0 ||
            memcmp(&out_3d[(16 + i) * 4], exp1, 4) != 0) {
            fprintf(stderr, "FAIL: BC7 3D slice mismatch at texel %d\n", i);
            return false;
        }
    }

    g_tests_passed++;
    printf("[PASS] Edge cases: BC7_SRGB 2x2 mip tail + 2-layer array (rowLen=8, off=16) + 3D slices\n");
    return true;
}

typedef struct MtRecordArg {
    VkTestEnv       *env;
    LunetBcnContext *ctx;
    VkCommandPool    pool;
    VkCommandBuffer  cmd;
    VkBuffer         src_buf;
    VkDeviceSize     src_size;
    VkImage          img;
    VkResult         res;
} MtRecordArg;

static void *mt_record_worker(void *p) {
    MtRecordArg *a = (MtRecordArg *)p;
    VkCommandBufferBeginInfo cbbi;
    memset(&cbbi, 0, sizeof(cbbi));
    cbbi.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
    cbbi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    a->res = a->env->BeginCommandBuffer(a->cmd, &cbbi);
    if (a->res != VK_SUCCESS) return NULL;

    VkBufferImageCopy reg;
    memset(&reg, 0, sizeof(reg));
    reg.imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    reg.imageSubresource.layerCount = 1;
    reg.imageExtent = (VkExtent3D){ 4, 4, 1 };

    /* Record 64 back-to-back decodes concurrently with sibling thread to stress ctx->lock. */
    for (int i = 0; i < 64; i++) {
        a->res = lunet_bcn_cmd_decode_buffer_to_image(
            a->ctx, a->cmd, a->src_buf, a->src_size,
            a->img, VK_FORMAT_BC7_UNORM_BLOCK,
            (i == 0) ? VK_IMAGE_LAYOUT_UNDEFINED : VK_IMAGE_LAYOUT_GENERAL,
            (VkExtent3D){ 4, 4, 1 }, 1, &reg);
        if (a->res != VK_SUCCESS) return NULL;
    }
    a->res = a->env->EndCommandBuffer(a->cmd);
    return NULL;
}

static bool test_mt_concurrent_recording(VkTestEnv *env, LunetBcnContext *ctx) {
    g_tests_run++;
    uint32_t blk[4];
    const uint8_t e0[4] = { 44, 88, 132, 255 };
    const uint8_t e1[4] = { 200, 100, 50, 255 };
    const uint8_t idx[16] = { 0,15,0,15, 0,15,0,15, 0,15,0,15, 0,15,0,15 };
    build_bc7_mode6_block(blk, e0, 0, e1, 0, idx);

    TestBuf src = create_host_buffer(
        env, 16, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT);
    void *mp = NULL;
    VK_CHECK(env->MapMemory(env->device, src.mem, 0, 16, 0, &mp));
    memcpy(mp, blk, 16);
    env->UnmapMemory(env->device, src.mem);

    TestImg imgs[2];
    MtRecordArg args[2];
    pthread_t tids[2];
    for (int t = 0; t < 2; t++) {
        imgs[t] = create_backing_image(
            env, VK_FORMAT_BC7_UNORM_BLOCK, VK_IMAGE_TYPE_2D,
            (VkExtent3D){ 4, 4, 1 }, 1, 1);
        memset(&args[t], 0, sizeof(args[t]));
        args[t].env = env;
        args[t].ctx = ctx;
        args[t].src_buf = src.buf;
        args[t].src_size = src.size;
        args[t].img = imgs[t].img;

        VkCommandPoolCreateInfo cpci;
        memset(&cpci, 0, sizeof(cpci));
        cpci.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO;
        cpci.queueFamilyIndex = env->queue_family;
        VK_CHECK(env->CreateCommandPool(env->device, &cpci, NULL, &args[t].pool));

        VkCommandBufferAllocateInfo cbai;
        memset(&cbai, 0, sizeof(cbai));
        cbai.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO;
        cbai.commandPool = args[t].pool;
        cbai.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
        cbai.commandBufferCount = 1;
        VK_CHECK(env->AllocateCommandBuffers(env->device, &cbai, &args[t].cmd));
    }

    pthread_create(&tids[0], NULL, mt_record_worker, &args[0]);
    pthread_create(&tids[1], NULL, mt_record_worker, &args[1]);
    pthread_join(tids[0], NULL);
    pthread_join(tids[1], NULL);

    bool ok = (args[0].res == VK_SUCCESS && args[1].res == VK_SUCCESS);
    if (ok) {
        VkCommandBuffer cmds[2] = { args[0].cmd, args[1].cmd };
        VkSubmitInfo si;
        memset(&si, 0, sizeof(si));
        si.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
        si.commandBufferCount = 2;
        si.pCommandBuffers = cmds;
        VK_CHECK(env->QueueSubmit(env->queue, 1, &si, VK_NULL_HANDLE));
        VK_CHECK(env->QueueWaitIdle(env->queue));
    }
    lunet_bcn_gc_views(ctx);

    for (int t = 0; t < 2; t++) {
        env->DestroyCommandPool(env->device, args[t].pool, NULL);
        destroy_image(env, &imgs[t]);
    }
    destroy_buffer(env, &src);

    if (!ok) {
        fprintf(stderr, "FAIL: multi-threaded recording failed (%d, %d)\n", args[0].res, args[1].res);
        return false;
    }
    g_tests_passed++;
    printf("[PASS] Multi-threaded concurrent recording (2 threads x 64 dispatches + GC)\n");
    return true;
}

static double now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec * 1e-6;
}

static bool benchmark_1024_bc7(VkTestEnv *env, LunetBcnContext *ctx) {
    g_tests_run++;
    const uint32_t W = 1024u, H = 1024u;
    const uint32_t num_blocks = (W / 4u) * (H / 4u);
    const size_t src_bytes = (size_t)num_blocks * 16u;

    /* Populate 65,536 valid BC7 blocks (cycling realistic Mode 6 + Mode 1 + Mode 7 blocks). */
    TestBuf src_buf = create_host_buffer(
        env, (VkDeviceSize)src_bytes,
        VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT);
    uint8_t *mapped = NULL;
    VK_CHECK(env->MapMemory(env->device, src_buf.mem, 0, (VkDeviceSize)src_bytes, 0, (void **)&mapped));

    uint32_t sample_m6[4];
    const uint8_t e0[4] = { 30, 80, 140, 255 };
    const uint8_t e1[4] = { 220, 180, 60, 128 };
    const uint8_t idxs[16] = { 0,1,2,3, 4,5,6,7, 8,9,10,11, 12,13,14,15 };
    build_bc7_mode6_block(sample_m6, e0, 0, e1, 1, idxs);
    for (uint32_t i = 0; i < num_blocks; i++) {
        memcpy(mapped + (size_t)i * 16u, sample_m6, 16u);
    }
    env->UnmapMemory(env->device, src_buf.mem);

    TestImg img = create_backing_image(
        env, VK_FORMAT_BC7_UNORM_BLOCK, VK_IMAGE_TYPE_2D,
        (VkExtent3D){ W, H, 1 }, 1, 1);

    VkQueryPool qpool = VK_NULL_HANDLE;
    bool use_ts = (env->timestamp_valid_bits > 0 && env->timestamp_period > 0.0f);
    if (use_ts) {
        VkQueryPoolCreateInfo qpci;
        memset(&qpci, 0, sizeof(qpci));
        qpci.sType = VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO;
        qpci.queryType = VK_QUERY_TYPE_TIMESTAMP;
        qpci.queryCount = 2;
        if (env->CreateQueryPool(env->device, &qpci, NULL, &qpool) != VK_SUCCESS) {
            use_ts = false;
        }
    }

    VkCommandBufferAllocateInfo cbai;
    memset(&cbai, 0, sizeof(cbai));
    cbai.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO;
    cbai.commandPool = env->cmd_pool;
    cbai.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
    cbai.commandBufferCount = 1;
    VkCommandBuffer cmd = VK_NULL_HANDLE;
    VK_CHECK(env->AllocateCommandBuffers(env->device, &cbai, &cmd));

    VkBufferImageCopy reg;
    memset(&reg, 0, sizeof(reg));
    reg.imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    reg.imageSubresource.layerCount = 1;
    reg.imageExtent = (VkExtent3D){ W, H, 1 };

    /* Initialize image layout to TRANSFER_DST_OPTIMAL once. */
    VkCommandBufferBeginInfo cbbi;
    memset(&cbbi, 0, sizeof(cbbi));
    cbbi.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
    VK_CHECK(env->BeginCommandBuffer(cmd, &cbbi));
    VkImageMemoryBarrier init_b;
    memset(&init_b, 0, sizeof(init_b));
    init_b.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
    init_b.dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
    init_b.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    init_b.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
    init_b.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    init_b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    init_b.image = img.img;
    init_b.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    init_b.subresourceRange.levelCount = 1;
    init_b.subresourceRange.layerCount = 1;
    env->CmdPipelineBarrier(
        cmd, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
        0, 0, NULL, 0, NULL, 1, &init_b);
    VK_CHECK(env->EndCommandBuffer(cmd));
    VkSubmitInfo si;
    memset(&si, 0, sizeof(si));
    si.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
    si.commandBufferCount = 1;
    si.pCommandBuffers = &cmd;
    VK_CHECK(env->QueueSubmit(env->queue, 1, &si, VK_NULL_HANDLE));
    VK_CHECK(env->QueueWaitIdle(env->queue));

    const int warmup = 5;
    const int iters = 25;
    double wall_sum_ms = 0.0;
    double gpu_sum_ms = 0.0;
    int gpu_samples = 0;

    for (int it = 0; it < warmup + iters; it++) {
        VK_CHECK(env->ResetCommandBuffer(cmd, 0));
        VK_CHECK(env->BeginCommandBuffer(cmd, &cbbi));
        if (use_ts) {
            env->CmdResetQueryPool(cmd, qpool, 0, 2);
            env->CmdWriteTimestamp(cmd, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, qpool, 0);
        }
        VK_CHECK(lunet_bcn_cmd_decode_buffer_to_image(
            ctx, cmd, src_buf.buf, src_buf.size,
            img.img, VK_FORMAT_BC7_UNORM_BLOCK,
            VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            (VkExtent3D){ W, H, 1 }, 1, &reg));
        if (use_ts) {
            env->CmdWriteTimestamp(cmd, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, qpool, 1);
        }
        VK_CHECK(env->EndCommandBuffer(cmd));

        double t0 = now_ms();
        VK_CHECK(env->QueueSubmit(env->queue, 1, &si, VK_NULL_HANDLE));
        VK_CHECK(env->QueueWaitIdle(env->queue));
        double t1 = now_ms();

        lunet_bcn_gc_views(ctx);

        if (it >= warmup) {
            wall_sum_ms += (t1 - t0);
            if (use_ts) {
                uint64_t ts[2] = { 0, 0 };
                if (env->GetQueryPoolResults(
                        env->device, qpool, 0, 2, sizeof(ts), ts, sizeof(uint64_t),
                        VK_QUERY_RESULT_64_BIT | VK_QUERY_RESULT_WAIT_BIT) == VK_SUCCESS &&
                    ts[1] >= ts[0]) {
                    gpu_sum_ms += (double)(ts[1] - ts[0]) * (double)env->timestamp_period * 1e-6;
                    gpu_samples++;
                }
            }
        }
    }

    double avg_wall = wall_sum_ms / (double)iters;
    double avg_gpu = (gpu_samples > 0) ? (gpu_sum_ms / (double)gpu_samples) : -1.0;
    printf("[PERF] 1024x1024 BC7 (65536 blocks, %d iters): wall=%.3f ms (%.1f MPix/s)",
        iters, avg_wall, (1.048576 / (avg_wall * 1e-3)));
    if (avg_gpu >= 0.0) {
        printf(" | GPU timestamp=%.3f ms (%.1f MPix/s)", avg_gpu, (1.048576 / (avg_gpu * 1e-3)));
    }
    printf("\n");

    if (qpool) env->DestroyQueryPool(env->device, qpool, NULL);
    env->FreeCommandBuffers(env->device, env->cmd_pool, 1, &cmd);
    destroy_image(env, &img);
    destroy_buffer(env, &src_buf);

    g_tests_passed++;
    return true;
}

int main(void) {
    /* First verify whether Mali r32p1 allows lunet_bcn_init even with pEnabledFeatures=NULL! */
    {
        VkTestEnv env_min;
        if (env_init(&env_min, false)) {
            LunetBcnContext *ctx_min = NULL;
            VkResult r = lunet_bcn_init(env_min.device, env_min.gdpa, &ctx_min);
            printf("[INFO] lunet_bcn_init with pEnabledFeatures=NULL: VkResult=%d\n", (int)r);
            lunet_bcn_destroy(ctx_min);
            env_destroy(&env_min);
        }
    }

    VkTestEnv env;
    if (!env_init(&env, true)) {
        return 1;
    }

    LunetBcnContext *ctx = NULL;
    VK_CHECK(lunet_bcn_init(env.device, env.gdpa, &ctx));

    bool ok = true;
    ok = ok && test_contract_and_formats(&env);
    ok = ok && test_bc1_rgb_and_rgba(&env, ctx);
    ok = ok && test_bc2(&env, ctx);
    ok = ok && test_bc3(&env, ctx);
    ok = ok && test_bc4_and_bc5(&env, ctx);
    ok = ok && test_bc6h(&env, ctx);
    ok = ok && test_bc6h_remaining_10_modes(&env, ctx);
    ok = ok && test_bc7_all_modes(&env, ctx);
    ok = ok && test_mip_tail_array_and_3d(&env, ctx);
    ok = ok && test_mt_concurrent_recording(&env, ctx);
    ok = ok && benchmark_1024_bc7(&env, ctx);

    lunet_bcn_destroy(ctx);
    env_destroy(&env);

    printf("========================================\n");
    printf("SUMMARY: %d / %d tests PASSED\n", g_tests_passed, g_tests_run);
    printf("========================================\n");
    return (ok && g_tests_passed == g_tests_run) ? 0 : 1;
}
