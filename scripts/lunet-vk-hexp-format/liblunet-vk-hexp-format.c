/*
 * Lunet Vulkan implicit layer:
 * 1. Aligns Vulkan surface formats with the host's Gralloc-verified host-export fourccs
 *    (read from ${XDG_RUNTIME_DIR}/host-export-fourccs or /run/lunet/host-export-fourccs).
 * 2. Hides VK_KHR_present_id[2] and VK_KHR_present_wait[2] whenever lunet-hexp host-export
 *    is active. Why: lunet-hexp queues host AHBs directly via ASurfaceTransaction_setBuffer
 *    and bypasses Wayland wp_presentation / X11 PresentComplete events, so Mesa's
 *    vkWaitForPresent[2]KHR never sees present_id advance. DXVK 3.x enables presentWait2 by
 *    default on FIFO/VSync swapchains, causing its dxvk-frame thread to spin at 100% CPU
 *    forever and deadlock the game after maxFrameLatency (2) frames.
 *
 * Opt-out:
 *   LUNET_HOST_EXPORT=0                 disables both format filter and present_wait filter
 *   LUNET_VK_HEXP_FORMAT_FILTER=0       disables format filter only
 *   LUNET_VK_HEXP_HIDE_PRESENT_WAIT=0   disables present_wait/present_id filter only
 */
#define _GNU_SOURCE
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <vulkan/vk_layer.h>
#include <vulkan/vulkan.h>
#include "host_timeline.h"

#define MAX_INSTANCES 32
#define MAX_DEVICES   32
#define MAX_REMAPPED_SWAPS  16
#define MAX_SWAP_IMAGES     16
#define MAX_DMAHEAP_ALLOCS  2048
#define FMT_MASK_RGBA8 (1u << 0) /* AB24 / XB24 -> R8G8B8A8_UNORM / R8G8B8A8_SRGB */
#define FMT_MASK_BGRA8 (1u << 1) /* AR24 / XR24 -> B8G8R8A8_UNORM / B8G8R8A8_SRGB */

/* Immutable Khronos VkStructureType values (portable across Vulkan header versions). */
#define LUNET_STYPE_PRESENT_WAIT_FEATURES_KHR       ((VkStructureType)1000248000)
#define LUNET_STYPE_PRESENT_ID_FEATURES_KHR         ((VkStructureType)1000294001)
#define LUNET_STYPE_SURFACE_CAPS_PRESENT_ID_2_KHR   ((VkStructureType)1000479000)
#define LUNET_STYPE_PRESENT_ID_2_FEATURES_KHR       ((VkStructureType)1000479002)
#define LUNET_STYPE_SURFACE_CAPS_PRESENT_WAIT_2_KHR ((VkStructureType)1000480000)
#define LUNET_STYPE_PRESENT_WAIT_2_FEATURES_KHR     ((VkStructureType)1000480001)
#define LUNET_STYPE_PHYSICAL_DEVICE_MEMORY_BUDGET_PROPERTIES_EXT ((VkStructureType)1000237000)
#define LUNET_STYPE_IMPORT_MEMORY_HOST_POINTER_INFO_EXT ((VkStructureType)1000178000)
#define LUNET_STYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID ((VkStructureType)1000129003)
#define LUNET_IMAGE_USAGE_HOST_TRANSFER_BIT ((VkImageUsageFlags)0x00400000u)

struct lunet_vk_device_image_mem_reqs {
    VkStructureType sType;
    const void *pNext;
    const VkImageCreateInfo *pCreateInfo;
    VkImageAspectFlagBits planeAspect;
};

typedef void (VKAPI_PTR *PFN_lunet_vkGetDeviceImageMemoryRequirements)(
    VkDevice device,
    const struct lunet_vk_device_image_mem_reqs *pInfo,
    VkMemoryRequirements2 *pMemoryRequirements);

struct lunet_vk_bool_pnext {
    VkStructureType sType;
    void *pNext;
    VkBool32 flag;
};

struct lunet_vk_memory_budget_ext {
    VkStructureType sType;
    void *pNext;
    VkDeviceSize heapBudget[VK_MAX_MEMORY_HEAPS];
    VkDeviceSize heapUsage[VK_MAX_MEMORY_HEAPS];
};

struct instance_entry {
    void *key;
    VkInstance instance;
    PFN_vkGetInstanceProcAddr next_gipa;
    PFN_GetPhysicalDeviceProcAddr next_gpdpa;
    PFN_vkDestroyInstance next_destroy;
    PFN_vkGetPhysicalDeviceSurfaceFormatsKHR next_get_formats;
    PFN_vkGetPhysicalDeviceSurfaceFormats2KHR next_get_formats2;
    PFN_vkEnumerateDeviceExtensionProperties next_enum_dev_exts;
    PFN_vkGetPhysicalDeviceFeatures2 next_get_features2;
    PFN_vkGetPhysicalDeviceFeatures2KHR next_get_features2_khr;
    PFN_vkGetPhysicalDeviceSurfaceCapabilities2KHR next_get_caps2;
    PFN_vkGetPhysicalDeviceMemoryProperties next_get_mem_props;
    PFN_vkGetPhysicalDeviceMemoryProperties2 next_get_mem_props2;
    PFN_vkGetPhysicalDeviceMemoryProperties2KHR next_get_mem_props2_khr;
    PFN_vkGetPhysicalDeviceProperties next_get_props;
    PFN_vkGetPhysicalDeviceProperties2 next_get_props2;
    PFN_vkGetPhysicalDeviceProperties2KHR next_get_props2_khr;
};

struct device_entry {
    void *key;
    PFN_vkGetDeviceProcAddr next_gdpa;
    struct timeline_dispatch timelines;
    PFN_vkDestroyDevice next_destroy_device;
    PFN_vkCreateSwapchainKHR next_create_swapchain;
    PFN_vkDestroySwapchainKHR next_destroy_swapchain;
    PFN_vkGetSwapchainImagesKHR next_get_swapchain_images;
    PFN_vkCreateImage next_create_image;
    PFN_lunet_vkGetDeviceImageMemoryRequirements next_get_dev_img_mem_reqs;
    PFN_lunet_vkGetDeviceImageMemoryRequirements next_get_dev_img_mem_reqs_khr;
    PFN_vkCreateImageView next_create_image_view;
    PFN_vkAllocateMemory next_allocate_memory;
    PFN_vkFreeMemory next_free_memory;
    PFN_vkResetCommandPool next_reset_command_pool;
    bool has_mem_props;
    VkPhysicalDeviceMemoryProperties mem_props;
};

struct remapped_swapchain {
    void *dev_key;
    VkSwapchainKHR swapchain;
    uint32_t image_count;
    VkImage images[MAX_SWAP_IMAGES];
};

struct dmaheap_alloc_entry {
    void *dev_key;
    VkDeviceMemory memory;
    VkDeviceSize size;
};

static pthread_mutex_t g_lock = PTHREAD_MUTEX_INITIALIZER;
static struct instance_entry g_instances[MAX_INSTANCES];
static struct device_entry g_devices[MAX_DEVICES];
static struct remapped_swapchain g_remapped_swaps[MAX_REMAPPED_SWAPS];
static struct dmaheap_alloc_entry g_dmaheap_allocs[MAX_DMAHEAP_ALLOCS];
static VkDeviceSize g_dmaheap_live_bytes = 0;

static inline void *dispatch_key(const void *obj) {
    return obj ? *(void *const *)obj : NULL;
}

static bool env_explicitly_off(const char *name) {
    const char *v = getenv(name);
    if (!v || !*v)
        return false;
    return strcmp(v, "0") == 0 || strcasecmp(v, "false") == 0 ||
           strcasecmp(v, "no") == 0 || strcasecmp(v, "off") == 0;
}

static uint32_t read_fourccs_file(const char *path) {
    FILE *fp = fopen(path, "r");
    if (!fp)
        return 0;
    uint32_t mask = 0;
    char line[64];
    while (fgets(line, sizeof(line), fp)) {
        size_t len = strlen(line);
        while (len > 0 && (line[len - 1] == '\n' || line[len - 1] == '\r' ||
                           line[len - 1] == ' ' || line[len - 1] == '\t')) {
            line[--len] = '\0';
        }
        if (strcmp(line, "AB24") == 0 || strcmp(line, "XB24") == 0) {
            mask |= FMT_MASK_RGBA8;
        } else if (strcmp(line, "AR24") == 0 || strcmp(line, "XR24") == 0) {
            mask |= FMT_MASK_BGRA8;
        }
    }
    fclose(fp);
    return mask;
}

static uint32_t load_allowed_format_mask(void) {
    if (env_explicitly_off("LUNET_HOST_EXPORT") ||
        env_explicitly_off("LUNET_VK_HEXP_FORMAT_FILTER")) {
        return 0;
    }
    /* When Mesa's software WSI (X11/Wayland CPU readback) is active, lunet-hexp AHB scanout
     * is bypassed and X11 expects native BGRA8 byte order; remapping BGRA8 -> RGBA8 swaps R/B. */
    const char *wsi = getenv("MESA_VK_WSI_DEBUG");
    if (wsi && strcmp(wsi, "sw") == 0) {
        return 0;
    }
    const char *rt = getenv("XDG_RUNTIME_DIR");
    if (rt && *rt) {
        char path[512];
        int n = snprintf(path, sizeof(path), "%s/host-export-fourccs", rt);
        if (n > 0 && (size_t)n < sizeof(path)) {
            uint32_t m = read_fourccs_file(path);
            if (m != 0)
                return m;
        }
    }
    return read_fourccs_file("/run/lunet/host-export-fourccs");
}

static bool runtime_file_exists(const char *name) {
    const char *rt = getenv("XDG_RUNTIME_DIR");
    if (rt && *rt) {
        char path[512];
        int n = snprintf(path, sizeof(path), "%s/%s", rt, name);
        if (n > 0 && (size_t)n < sizeof(path) && access(path, F_OK) == 0)
            return true;
    }
    char fallback[512];
    int n = snprintf(fallback, sizeof(fallback), "/run/lunet/%s", name);
    return n > 0 && (size_t)n < sizeof(fallback) && access(fallback, F_OK) == 0;
}

static bool should_hide_present_wait(void) {
    if (env_explicitly_off("LUNET_HOST_EXPORT") ||
        env_explicitly_off("LUNET_VK_HEXP_HIDE_PRESENT_WAIT")) {
        return false;
    }
    return runtime_file_exists("host-export.sock") ||
           runtime_file_exists("host-export-fourccs");
}

static bool is_blocked_present_ext(const char *ext_name) {
    return strcmp(ext_name, "VK_KHR_present_wait") == 0 ||
           strcmp(ext_name, "VK_KHR_present_wait2") == 0 ||
           strcmp(ext_name, "VK_KHR_present_id") == 0 ||
           strcmp(ext_name, "VK_KHR_present_id2") == 0;
}

/* On Android KGSL (Adreno/Turnip), vkGetCalibratedTimestampsEXT fails with
 * VK_ERROR_OUT_OF_HOST_MEMORY on every GL timer query under Mesa Zink, stalling frames
 * and spamming stderr. Hide by default (opt-out: LUNET_VK_HIDE_CALIBRATED_TIMESTAMPS=0). */
static bool should_hide_calibrated_timestamps(void) {
    return !env_explicitly_off("LUNET_VK_HIDE_CALIBRATED_TIMESTAMPS");
}

static bool is_blocked_calibrated_ts_ext(const char *ext_name) {
    return strcmp(ext_name, "VK_EXT_calibrated_timestamps") == 0 ||
           strcmp(ext_name, "VK_KHR_calibrated_timestamps") == 0;
}

static void clear_present_wait_features(void *pNext) {
    for (struct lunet_vk_bool_pnext *node = (struct lunet_vk_bool_pnext *)pNext;
         node != NULL;
         node = (struct lunet_vk_bool_pnext *)node->pNext) {
        if (node->sType == LUNET_STYPE_PRESENT_WAIT_FEATURES_KHR ||
            node->sType == LUNET_STYPE_PRESENT_ID_FEATURES_KHR ||
            node->sType == LUNET_STYPE_PRESENT_ID_2_FEATURES_KHR ||
            node->sType == LUNET_STYPE_PRESENT_WAIT_2_FEATURES_KHR) {
            node->flag = VK_FALSE;
        }
    }
}

static void clear_present_wait_surface_caps(void *pNext) {
    for (struct lunet_vk_bool_pnext *node = (struct lunet_vk_bool_pnext *)pNext;
         node != NULL;
         node = (struct lunet_vk_bool_pnext *)node->pNext) {
        if (node->sType == LUNET_STYPE_SURFACE_CAPS_PRESENT_ID_2_KHR ||
            node->sType == LUNET_STYPE_SURFACE_CAPS_PRESENT_WAIT_2_KHR) {
            node->flag = VK_FALSE;
        }
    }
}

static bool format_matches_mask(VkFormat fmt, uint32_t mask) {
    if ((mask & FMT_MASK_RGBA8) &&
        (fmt == VK_FORMAT_R8G8B8A8_UNORM || fmt == VK_FORMAT_R8G8B8A8_SRGB)) {
        return true;
    }
    if ((mask & FMT_MASK_BGRA8) &&
        (fmt == VK_FORMAT_B8G8R8A8_UNORM || fmt == VK_FORMAT_B8G8R8A8_SRGB)) {
        return true;
    }
    return false;
}

static VkFormat remap_bgra_to_rgba(VkFormat fmt) {
    if (fmt == VK_FORMAT_B8G8R8A8_UNORM)
        return VK_FORMAT_R8G8B8A8_UNORM;
    if (fmt == VK_FORMAT_B8G8R8A8_SRGB)
        return VK_FORMAT_R8G8B8A8_SRGB;
    return VK_FORMAT_UNDEFINED;
}

static struct instance_entry find_instance(void *key) {
    struct instance_entry out;
    memset(&out, 0, sizeof(out));
    pthread_mutex_lock(&g_lock);
    for (int i = 0; i < MAX_INSTANCES; i++) {
        if (g_instances[i].key == key) {
            out = g_instances[i];
            break;
        }
    }
    if (!out.key) {
        for (int i = 0; i < MAX_INSTANCES; i++) {
            if (g_instances[i].key != NULL) {
                out = g_instances[i];
                break;
            }
        }
    }
    pthread_mutex_unlock(&g_lock);
    return out;
}

static void save_instance(const struct instance_entry *entry) {
    pthread_mutex_lock(&g_lock);
    for (int i = 0; i < MAX_INSTANCES; i++) {
        if (g_instances[i].key == entry->key || g_instances[i].key == NULL) {
            g_instances[i] = *entry;
            break;
        }
    }
    pthread_mutex_unlock(&g_lock);
}

static void remove_instance(void *key) {
    pthread_mutex_lock(&g_lock);
    for (int i = 0; i < MAX_INSTANCES; i++) {
        if (g_instances[i].key == key) {
            memset(&g_instances[i], 0, sizeof(g_instances[i]));
            break;
        }
    }
    pthread_mutex_unlock(&g_lock);
}

static VkLayerInstanceCreateInfo *find_layer_instance_info(
    const VkInstanceCreateInfo *pCreateInfo) {
    VkLayerInstanceCreateInfo *chain =
        (VkLayerInstanceCreateInfo *)pCreateInfo->pNext;
    while (chain) {
        if (chain->sType == VK_STRUCTURE_TYPE_LOADER_INSTANCE_CREATE_INFO &&
            chain->function == VK_LAYER_LINK_INFO) {
            return chain;
        }
        chain = (VkLayerInstanceCreateInfo *)chain->pNext;
    }
    return NULL;
}

static VKAPI_ATTR VkResult VKAPI_CALL lunet_vkCreateInstance(
    const VkInstanceCreateInfo *pCreateInfo,
    const VkAllocationCallbacks *pAllocator,
    VkInstance *pInstance) {
    VkLayerInstanceCreateInfo *link = find_layer_instance_info(pCreateInfo);
    if (!link || !link->u.pLayerInfo)
        return VK_ERROR_INITIALIZATION_FAILED;
    PFN_vkGetInstanceProcAddr next_gipa =
        link->u.pLayerInfo->pfnNextGetInstanceProcAddr;
    PFN_GetPhysicalDeviceProcAddr next_gpdpa =
        link->u.pLayerInfo->pfnNextGetPhysicalDeviceProcAddr;
    link->u.pLayerInfo = link->u.pLayerInfo->pNext;

    PFN_vkCreateInstance next_create =
        (PFN_vkCreateInstance)next_gipa(VK_NULL_HANDLE, "vkCreateInstance");
    if (!next_create)
        return VK_ERROR_INITIALIZATION_FAILED;

    VkResult res = next_create(pCreateInfo, pAllocator, pInstance);
    if (res != VK_SUCCESS)
        return res;

    /* Complete the DRM-less Wayland Zink Kopper handshake started by liblunet-egl-hexp.so:
     * Mesa has already entered dri2_initialize_wayland_swrast() with kopper=true; clear the
     * temporary LIBGL_ALWAYS_SOFTWARE flag before zink_screen.c::choose_pdev() runs so Zink
     * selects the hardware Vulkan GPU (PanVK/Turnip) instead of rejecting non-CPU adapters. */
    const char *kopper_bypass = getenv("LUNET_ZINK_KOPPER_DRM_BYPASS");
    if (kopper_bypass && strcmp(kopper_bypass, "1") == 0) {
        unsetenv("LIBGL_ALWAYS_SOFTWARE");
        unsetenv("LUNET_ZINK_KOPPER_DRM_BYPASS");
    }

    struct instance_entry entry;
    memset(&entry, 0, sizeof(entry));
    entry.key = dispatch_key(*pInstance);
    entry.instance = *pInstance;
    entry.next_gipa = next_gipa;
    entry.next_gpdpa = next_gpdpa;
    entry.next_destroy =
        (PFN_vkDestroyInstance)next_gipa(*pInstance, "vkDestroyInstance");
    entry.next_get_formats =
        (PFN_vkGetPhysicalDeviceSurfaceFormatsKHR)next_gipa(
            *pInstance, "vkGetPhysicalDeviceSurfaceFormatsKHR");
    entry.next_get_formats2 =
        (PFN_vkGetPhysicalDeviceSurfaceFormats2KHR)next_gipa(
            *pInstance, "vkGetPhysicalDeviceSurfaceFormats2KHR");
    entry.next_enum_dev_exts =
        (PFN_vkEnumerateDeviceExtensionProperties)next_gipa(
            *pInstance, "vkEnumerateDeviceExtensionProperties");
    entry.next_get_features2 =
        (PFN_vkGetPhysicalDeviceFeatures2)next_gipa(
            *pInstance, "vkGetPhysicalDeviceFeatures2");
    entry.next_get_features2_khr =
        (PFN_vkGetPhysicalDeviceFeatures2KHR)next_gipa(
            *pInstance, "vkGetPhysicalDeviceFeatures2KHR");
    entry.next_get_caps2 =
        (PFN_vkGetPhysicalDeviceSurfaceCapabilities2KHR)next_gipa(
            *pInstance, "vkGetPhysicalDeviceSurfaceCapabilities2KHR");
    entry.next_get_mem_props =
        (PFN_vkGetPhysicalDeviceMemoryProperties)next_gipa(
            *pInstance, "vkGetPhysicalDeviceMemoryProperties");
    entry.next_get_mem_props2 =
        (PFN_vkGetPhysicalDeviceMemoryProperties2)next_gipa(
            *pInstance, "vkGetPhysicalDeviceMemoryProperties2");
    entry.next_get_mem_props2_khr =
        (PFN_vkGetPhysicalDeviceMemoryProperties2KHR)next_gipa(
            *pInstance, "vkGetPhysicalDeviceMemoryProperties2KHR");
    entry.next_get_props =
        (PFN_vkGetPhysicalDeviceProperties)next_gipa(
            *pInstance, "vkGetPhysicalDeviceProperties");
    entry.next_get_props2 =
        (PFN_vkGetPhysicalDeviceProperties2)next_gipa(
            *pInstance, "vkGetPhysicalDeviceProperties2");
    entry.next_get_props2_khr =
        (PFN_vkGetPhysicalDeviceProperties2KHR)next_gipa(
            *pInstance, "vkGetPhysicalDeviceProperties2KHR");
    save_instance(&entry);
    return VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL lunet_vkDestroyInstance(
    VkInstance instance,
    const VkAllocationCallbacks *pAllocator) {
    void *key = dispatch_key(instance);
    struct instance_entry entry = find_instance(key);
    remove_instance(key);
    if (entry.next_destroy)
        entry.next_destroy(instance, pAllocator);
}

static VKAPI_ATTR VkResult VKAPI_CALL lunet_vkGetPhysicalDeviceSurfaceFormatsKHR(
    VkPhysicalDevice physicalDevice,
    VkSurfaceKHR surface,
    uint32_t *pSurfaceFormatCount,
    VkSurfaceFormatKHR *pSurfaceFormats) {
    struct instance_entry entry = find_instance(dispatch_key(physicalDevice));
    if (!entry.next_get_formats)
        return VK_ERROR_INITIALIZATION_FAILED;

    uint32_t mask = load_allowed_format_mask();
    if (mask == 0 || !pSurfaceFormatCount)
        return entry.next_get_formats(physicalDevice, surface, pSurfaceFormatCount,
                                      pSurfaceFormats);

    uint32_t raw_count = 0;
    VkResult res = entry.next_get_formats(physicalDevice, surface, &raw_count, NULL);
    if (res != VK_SUCCESS || raw_count == 0)
        return entry.next_get_formats(physicalDevice, surface, pSurfaceFormatCount,
                                      pSurfaceFormats);

    VkSurfaceFormatKHR *raw =
        (VkSurfaceFormatKHR *)malloc(raw_count * sizeof(VkSurfaceFormatKHR));
    if (!raw)
        return entry.next_get_formats(physicalDevice, surface, pSurfaceFormatCount,
                                      pSurfaceFormats);

    res = entry.next_get_formats(physicalDevice, surface, &raw_count, raw);
    if (res != VK_SUCCESS && res != VK_INCOMPLETE) {
        free(raw);
        return res;
    }

    uint32_t kept = 0;
    for (uint32_t i = 0; i < raw_count; i++) {
        if (format_matches_mask(raw[i].format, mask)) {
            raw[kept++] = raw[i];
        }
    }
    if (kept == 0 && (mask & FMT_MASK_RGBA8) && !(mask & FMT_MASK_BGRA8)) {
        for (uint32_t i = 0; i < raw_count; i++) {
            VkFormat mapped = remap_bgra_to_rgba(raw[i].format);
            if (mapped != VK_FORMAT_UNDEFINED) {
                raw[kept] = raw[i];
                raw[kept].format = mapped;
                kept++;
            }
        }
    }
    if (kept == 0) {
        free(raw);
        return entry.next_get_formats(physicalDevice, surface, pSurfaceFormatCount,
                                      pSurfaceFormats);
    }

    if (!pSurfaceFormats) {
        *pSurfaceFormatCount = kept;
        free(raw);
        return VK_SUCCESS;
    }

    uint32_t cap = *pSurfaceFormatCount;
    uint32_t to_copy = cap < kept ? cap : kept;
    memcpy(pSurfaceFormats, raw, to_copy * sizeof(VkSurfaceFormatKHR));
    *pSurfaceFormatCount = to_copy;
    free(raw);
    return to_copy < kept ? VK_INCOMPLETE : VK_SUCCESS;
}

static VKAPI_ATTR VkResult VKAPI_CALL lunet_vkGetPhysicalDeviceSurfaceFormats2KHR(
    VkPhysicalDevice physicalDevice,
    const VkPhysicalDeviceSurfaceInfo2KHR *pSurfaceInfo,
    uint32_t *pSurfaceFormatCount,
    VkSurfaceFormat2KHR *pSurfaceFormats) {
    struct instance_entry entry = find_instance(dispatch_key(physicalDevice));
    if (!entry.next_get_formats2)
        return VK_ERROR_INITIALIZATION_FAILED;

    uint32_t mask = load_allowed_format_mask();
    if (mask == 0 || !pSurfaceFormatCount)
        return entry.next_get_formats2(physicalDevice, pSurfaceInfo,
                                       pSurfaceFormatCount, pSurfaceFormats);

    uint32_t raw_count = 0;
    VkResult res = entry.next_get_formats2(physicalDevice, pSurfaceInfo,
                                           &raw_count, NULL);
    if (res != VK_SUCCESS || raw_count == 0)
        return entry.next_get_formats2(physicalDevice, pSurfaceInfo,
                                       pSurfaceFormatCount, pSurfaceFormats);

    VkSurfaceFormat2KHR *raw =
        (VkSurfaceFormat2KHR *)calloc(raw_count, sizeof(VkSurfaceFormat2KHR));
    if (!raw)
        return entry.next_get_formats2(physicalDevice, pSurfaceInfo,
                                       pSurfaceFormatCount, pSurfaceFormats);
    for (uint32_t i = 0; i < raw_count; i++)
        raw[i].sType = VK_STRUCTURE_TYPE_SURFACE_FORMAT_2_KHR;

    res = entry.next_get_formats2(physicalDevice, pSurfaceInfo, &raw_count, raw);
    if (res != VK_SUCCESS && res != VK_INCOMPLETE) {
        free(raw);
        return res;
    }

    uint32_t kept = 0;
    for (uint32_t i = 0; i < raw_count; i++) {
        if (format_matches_mask(raw[i].surfaceFormat.format, mask)) {
            raw[kept++] = raw[i];
        }
    }
    if (kept == 0 && (mask & FMT_MASK_RGBA8) && !(mask & FMT_MASK_BGRA8)) {
        for (uint32_t i = 0; i < raw_count; i++) {
            VkFormat mapped = remap_bgra_to_rgba(raw[i].surfaceFormat.format);
            if (mapped != VK_FORMAT_UNDEFINED) {
                raw[kept] = raw[i];
                raw[kept].surfaceFormat.format = mapped;
                kept++;
            }
        }
    }
    if (kept == 0) {
        free(raw);
        return entry.next_get_formats2(physicalDevice, pSurfaceInfo,
                                       pSurfaceFormatCount, pSurfaceFormats);
    }

    if (!pSurfaceFormats) {
        *pSurfaceFormatCount = kept;
        free(raw);
        return VK_SUCCESS;
    }

    uint32_t cap = *pSurfaceFormatCount;
    uint32_t to_copy = cap < kept ? cap : kept;
    for (uint32_t i = 0; i < to_copy; i++) {
        pSurfaceFormats[i].surfaceFormat = raw[i].surfaceFormat;
    }
    *pSurfaceFormatCount = to_copy;
    free(raw);
    return to_copy < kept ? VK_INCOMPLETE : VK_SUCCESS;
}

static VKAPI_ATTR VkResult VKAPI_CALL lunet_vkEnumerateDeviceExtensionProperties(
    VkPhysicalDevice physicalDevice,
    const char *pLayerName,
    uint32_t *pPropertyCount,
    VkExtensionProperties *pProperties) {
    struct instance_entry entry = find_instance(dispatch_key(physicalDevice));
    if (!entry.next_enum_dev_exts)
        return VK_ERROR_INITIALIZATION_FAILED;

    bool hide_pw = should_hide_present_wait();
    bool hide_ts = should_hide_calibrated_timestamps();
    if (pLayerName != NULL || !pPropertyCount || (!hide_pw && !hide_ts)) {
        return entry.next_enum_dev_exts(physicalDevice, pLayerName,
                                        pPropertyCount, pProperties);
    }

    uint32_t raw_count = 0;
    VkResult res = entry.next_enum_dev_exts(physicalDevice, NULL, &raw_count, NULL);
    if (res != VK_SUCCESS || raw_count == 0)
        return entry.next_enum_dev_exts(physicalDevice, NULL, pPropertyCount, pProperties);

    VkExtensionProperties *raw =
        (VkExtensionProperties *)malloc(raw_count * sizeof(VkExtensionProperties));
    if (!raw)
        return entry.next_enum_dev_exts(physicalDevice, NULL, pPropertyCount, pProperties);

    res = entry.next_enum_dev_exts(physicalDevice, NULL, &raw_count, raw);
    if (res != VK_SUCCESS && res != VK_INCOMPLETE) {
        free(raw);
        return res;
    }

    uint32_t kept = 0;
    for (uint32_t i = 0; i < raw_count; i++) {
        if ((hide_pw && is_blocked_present_ext(raw[i].extensionName)) ||
            (hide_ts && is_blocked_calibrated_ts_ext(raw[i].extensionName))) {
            continue;
        }
        raw[kept++] = raw[i];
    }

    if (!pProperties) {
        *pPropertyCount = kept;
        free(raw);
        return VK_SUCCESS;
    }

    uint32_t cap = *pPropertyCount;
    uint32_t to_copy = cap < kept ? cap : kept;
    memcpy(pProperties, raw, to_copy * sizeof(VkExtensionProperties));
    *pPropertyCount = to_copy;
    free(raw);
    return to_copy < kept ? VK_INCOMPLETE : VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL lunet_vkGetPhysicalDeviceFeatures2(
    VkPhysicalDevice physicalDevice,
    VkPhysicalDeviceFeatures2 *pFeatures) {
    struct instance_entry entry = find_instance(dispatch_key(physicalDevice));
    if (!entry.next_get_features2)
        return;
    entry.next_get_features2(physicalDevice, pFeatures);
    if (pFeatures && should_hide_present_wait()) {
        clear_present_wait_features(pFeatures->pNext);
    }
}

static VKAPI_ATTR void VKAPI_CALL lunet_vkGetPhysicalDeviceFeatures2KHR(
    VkPhysicalDevice physicalDevice,
    VkPhysicalDeviceFeatures2 *pFeatures) {
    struct instance_entry entry = find_instance(dispatch_key(physicalDevice));
    PFN_vkGetPhysicalDeviceFeatures2KHR next = entry.next_get_features2_khr
        ? entry.next_get_features2_khr
        : entry.next_get_features2;
    if (!next)
        return;
    next(physicalDevice, pFeatures);
    if (pFeatures && should_hide_present_wait()) {
        clear_present_wait_features(pFeatures->pNext);
    }
}

static VKAPI_ATTR VkResult VKAPI_CALL lunet_vkGetPhysicalDeviceSurfaceCapabilities2KHR(
    VkPhysicalDevice physicalDevice,
    const VkPhysicalDeviceSurfaceInfo2KHR *pSurfaceInfo,
    VkSurfaceCapabilities2KHR *pSurfaceCapabilities) {
    struct instance_entry entry = find_instance(dispatch_key(physicalDevice));
    if (!entry.next_get_caps2)
        return VK_ERROR_INITIALIZATION_FAILED;
    VkResult res = entry.next_get_caps2(physicalDevice, pSurfaceInfo, pSurfaceCapabilities);
    if (res == VK_SUCCESS && pSurfaceCapabilities && should_hide_present_wait()) {
        clear_present_wait_surface_caps(pSurfaceCapabilities->pNext);
    }
    return res;
}

static VkDeviceSize load_max_vram_bytes(void) {
    const char *v = getenv("LUNET_VK_MAX_VRAM_MB");
    if (!v || !*v)
        return 0;
    char *end = NULL;
    long long mb = strtoll(v, &end, 10);
    if (end == v || mb <= 0)
        return 0;
    if (mb < 256)
        mb = 256;
    return (VkDeviceSize)mb * 1024ULL * 1024ULL;
}

static void clamp_memory_properties(
    VkPhysicalDeviceMemoryProperties *props,
    void *pNext,
    VkDeviceSize cap_bytes) {
    if (!props || cap_bytes == 0)
        return;
    uint32_t heaps = props->memoryHeapCount;
    if (heaps > VK_MAX_MEMORY_HEAPS)
        heaps = VK_MAX_MEMORY_HEAPS;
    for (uint32_t i = 0; i < heaps; i++) {
        if (props->memoryHeaps[i].size > cap_bytes) {
            props->memoryHeaps[i].size = cap_bytes;
        }
    }
    for (struct lunet_vk_bool_pnext *node = (struct lunet_vk_bool_pnext *)pNext;
         node != NULL;
         node = (struct lunet_vk_bool_pnext *)node->pNext) {
        if (node->sType == LUNET_STYPE_PHYSICAL_DEVICE_MEMORY_BUDGET_PROPERTIES_EXT) {
            struct lunet_vk_memory_budget_ext *budget =
                (struct lunet_vk_memory_budget_ext *)node;
            for (uint32_t i = 0; i < heaps; i++) {
                VkDeviceSize orig_budget = budget->heapBudget[i];
                if (orig_budget > cap_bytes) {
                    budget->heapBudget[i] = cap_bytes;
                    if (budget->heapUsage[i] > 0) {
                        VkDeviceSize scaled_usage = (VkDeviceSize)(
                            ((__uint128_t)budget->heapUsage[i] * (__uint128_t)cap_bytes) /
                            (__uint128_t)orig_budget);
                        budget->heapUsage[i] =
                            scaled_usage > cap_bytes ? cap_bytes : scaled_usage;
                    }
                } else if (budget->heapUsage[i] > budget->heapBudget[i]) {
                    budget->heapUsage[i] = budget->heapBudget[i];
                }
            }
        }
    }
    static int logged = 0;
    if (__sync_bool_compare_and_swap(&logged, 0, 1)) {
        fprintf(stderr,
                "lunet-vk-hexp-format: clamped Vulkan heap/budget to %llu MiB (LUNET_VK_MAX_VRAM_MB)\n",
                (unsigned long long)(cap_bytes / (1024ULL * 1024ULL)));
    }
}

static VKAPI_ATTR void VKAPI_CALL lunet_vkGetPhysicalDeviceMemoryProperties(
    VkPhysicalDevice physicalDevice,
    VkPhysicalDeviceMemoryProperties *pMemoryProperties) {
    struct instance_entry entry = find_instance(dispatch_key(physicalDevice));
    if (!entry.next_get_mem_props)
        return;
    entry.next_get_mem_props(physicalDevice, pMemoryProperties);
    VkDeviceSize cap = load_max_vram_bytes();
    if (cap > 0 && pMemoryProperties) {
        clamp_memory_properties(pMemoryProperties, NULL, cap);
    }
}

static VKAPI_ATTR void VKAPI_CALL lunet_vkGetPhysicalDeviceMemoryProperties2(
    VkPhysicalDevice physicalDevice,
    VkPhysicalDeviceMemoryProperties2 *pMemoryProperties) {
    struct instance_entry entry = find_instance(dispatch_key(physicalDevice));
    if (!entry.next_get_mem_props2)
        return;
    entry.next_get_mem_props2(physicalDevice, pMemoryProperties);
    VkDeviceSize cap = load_max_vram_bytes();
    if (cap > 0 && pMemoryProperties) {
        clamp_memory_properties(
            &pMemoryProperties->memoryProperties, pMemoryProperties->pNext, cap);
    }
}

static pthread_once_t g_vk_spoof_once = PTHREAD_ONCE_INIT;
static bool     g_vk_spoof_vendor_set = false;
static uint32_t g_vk_spoof_vendor_id = 0;
static bool     g_vk_spoof_device_set = false;
static uint32_t g_vk_spoof_device_id = 0;
static bool     g_vk_spoof_name_set = false;
static char     g_vk_spoof_device_name[VK_MAX_PHYSICAL_DEVICE_NAME_SIZE];

static void init_vk_spoof_env(void) {
    const char *v = getenv("LUNET_VK_SPOOF_VENDOR_ID");
    if (v && v[0]) {
        char *end = NULL;
        unsigned long parsed = strtoul(v, &end, 0);
        if (end && end != v && parsed > 0ul && parsed <= 0xFFFFFFFFul) {
            g_vk_spoof_vendor_id = (uint32_t)parsed;
            g_vk_spoof_vendor_set = true;
        }
    }
    const char *d = getenv("LUNET_VK_SPOOF_DEVICE_ID");
    if (d && d[0]) {
        char *end = NULL;
        unsigned long parsed = strtoul(d, &end, 0);
        if (end && end != d && parsed > 0ul && parsed <= 0xFFFFFFFFul) {
            g_vk_spoof_device_id = (uint32_t)parsed;
            g_vk_spoof_device_set = true;
        }
    }
    const char *n = getenv("LUNET_VK_SPOOF_DEVICE_NAME");
    if (n && n[0]) {
        snprintf(g_vk_spoof_device_name, sizeof(g_vk_spoof_device_name), "%s", n);
        g_vk_spoof_name_set = true;
    }
}

static void apply_vk_props_spoof(VkPhysicalDeviceProperties *props) {
    if (!props)
        return;
    pthread_once(&g_vk_spoof_once, init_vk_spoof_env);
    if (g_vk_spoof_vendor_set)
        props->vendorID = g_vk_spoof_vendor_id;
    if (g_vk_spoof_device_set)
        props->deviceID = g_vk_spoof_device_id;
    if (g_vk_spoof_name_set)
        snprintf(props->deviceName, sizeof(props->deviceName), "%s", g_vk_spoof_device_name);
}

static VKAPI_ATTR void VKAPI_CALL lunet_vkGetPhysicalDeviceProperties(
    VkPhysicalDevice physicalDevice,
    VkPhysicalDeviceProperties *pProperties) {
    struct instance_entry entry = find_instance(dispatch_key(physicalDevice));
    if (!entry.next_get_props)
        return;
    entry.next_get_props(physicalDevice, pProperties);
    apply_vk_props_spoof(pProperties);
}

static VKAPI_ATTR void VKAPI_CALL lunet_vkGetPhysicalDeviceProperties2(
    VkPhysicalDevice physicalDevice,
    VkPhysicalDeviceProperties2 *pProperties) {
    struct instance_entry entry = find_instance(dispatch_key(physicalDevice));
    if (!entry.next_get_props2)
        return;
    entry.next_get_props2(physicalDevice, pProperties);
    if (pProperties)
        apply_vk_props_spoof(&pProperties->properties);
}

static VKAPI_ATTR void VKAPI_CALL lunet_vkGetPhysicalDeviceProperties2KHR(
    VkPhysicalDevice physicalDevice,
    VkPhysicalDeviceProperties2 *pProperties) {
    struct instance_entry entry = find_instance(dispatch_key(physicalDevice));
    PFN_vkGetPhysicalDeviceProperties2KHR next = entry.next_get_props2_khr
        ? entry.next_get_props2_khr
        : entry.next_get_props2;
    if (!next)
        return;
    next(physicalDevice, pProperties);
    if (pProperties)
        apply_vk_props_spoof(&pProperties->properties);
}

static VKAPI_ATTR void VKAPI_CALL lunet_vkGetPhysicalDeviceMemoryProperties2KHR(
    VkPhysicalDevice physicalDevice,
    VkPhysicalDeviceMemoryProperties2 *pMemoryProperties) {
    struct instance_entry entry = find_instance(dispatch_key(physicalDevice));
    PFN_vkGetPhysicalDeviceMemoryProperties2KHR next = entry.next_get_mem_props2_khr
        ? entry.next_get_mem_props2_khr
        : entry.next_get_mem_props2;
    if (!next)
        return;
    next(physicalDevice, pMemoryProperties);
    VkDeviceSize cap = load_max_vram_bytes();
    if (cap > 0 && pMemoryProperties) {
        clamp_memory_properties(
            &pMemoryProperties->memoryProperties, pMemoryProperties->pNext, cap);
    }
}

static struct device_entry find_device(void *key) {
    struct device_entry out;
    memset(&out, 0, sizeof(out));
    pthread_mutex_lock(&g_lock);
    for (int i = 0; i < MAX_DEVICES; i++) {
        if (g_devices[i].key == key) {
            out = g_devices[i];
            break;
        }
    }
    if (!out.key) {
        for (int i = 0; i < MAX_DEVICES; i++) {
            if (g_devices[i].key != NULL) {
                out = g_devices[i];
                break;
            }
        }
    }
    pthread_mutex_unlock(&g_lock);
    return out;
}

struct timeline_dispatch timeline_device(VkDevice device) {
    return find_device(dispatch_key(device)).timelines;
}

PFN_vkGetPhysicalDeviceExternalSemaphoreProperties timeline_query(VkPhysicalDevice physical) {
    struct instance_entry entry = find_instance(dispatch_key(physical));
    if (!entry.next_gipa)
        return NULL;
    PFN_vkVoidFunction next = entry.next_gipa(entry.instance, "vkGetPhysicalDeviceExternalSemaphoreProperties");
    if (!next)
        next = entry.next_gipa(entry.instance, "vkGetPhysicalDeviceExternalSemaphorePropertiesKHR");
    return (PFN_vkGetPhysicalDeviceExternalSemaphoreProperties)next;
}

static void save_device(const struct device_entry *entry) {
    pthread_mutex_lock(&g_lock);
    for (int i = 0; i < MAX_DEVICES; i++) {
        if (g_devices[i].key == entry->key || g_devices[i].key == NULL) {
            g_devices[i] = *entry;
            break;
        }
    }
    pthread_mutex_unlock(&g_lock);
}

static void remove_device(void *key) {
    pthread_mutex_lock(&g_lock);
    for (int i = 0; i < MAX_DEVICES; i++) {
        if (g_devices[i].key == key) {
            memset(&g_devices[i], 0, sizeof(g_devices[i]));
            break;
        }
    }
    for (int i = 0; i < MAX_REMAPPED_SWAPS; i++) {
        if (g_remapped_swaps[i].dev_key == key) {
            memset(&g_remapped_swaps[i], 0, sizeof(g_remapped_swaps[i]));
        }
    }
    pthread_mutex_unlock(&g_lock);
}

static void register_remapped_swapchain(void *dev_key, VkSwapchainKHR swapchain,
                                        const VkImage *images, uint32_t count) {
    pthread_mutex_lock(&g_lock);
    int slot = -1;
    for (int i = 0; i < MAX_REMAPPED_SWAPS; i++) {
        if (g_remapped_swaps[i].dev_key == dev_key &&
            g_remapped_swaps[i].swapchain == swapchain) {
            slot = i;
            break;
        }
        if (slot < 0 && g_remapped_swaps[i].swapchain == VK_NULL_HANDLE)
            slot = i;
    }
    if (slot >= 0) {
        g_remapped_swaps[slot].dev_key = dev_key;
        g_remapped_swaps[slot].swapchain = swapchain;
        if (images && count > 0) {
            uint32_t n = count < MAX_SWAP_IMAGES ? count : MAX_SWAP_IMAGES;
            g_remapped_swaps[slot].image_count = n;
            memcpy(g_remapped_swaps[slot].images, images, n * sizeof(VkImage));
        } else {
            g_remapped_swaps[slot].image_count = 0;
        }
    }
    pthread_mutex_unlock(&g_lock);
}

static bool update_remapped_swapchain_images(void *dev_key, VkSwapchainKHR swapchain,
                                             const VkImage *images, uint32_t count) {
    bool found = false;
    pthread_mutex_lock(&g_lock);
    for (int i = 0; i < MAX_REMAPPED_SWAPS; i++) {
        if (g_remapped_swaps[i].dev_key == dev_key &&
            g_remapped_swaps[i].swapchain == swapchain) {
            found = true;
            if (images && count > 0) {
                uint32_t n = count < MAX_SWAP_IMAGES ? count : MAX_SWAP_IMAGES;
                g_remapped_swaps[i].image_count = n;
                memcpy(g_remapped_swaps[i].images, images, n * sizeof(VkImage));
            }
            break;
        }
    }
    pthread_mutex_unlock(&g_lock);
    return found;
}

static void unregister_remapped_swapchain(void *dev_key, VkSwapchainKHR swapchain) {
    pthread_mutex_lock(&g_lock);
    for (int i = 0; i < MAX_REMAPPED_SWAPS; i++) {
        if (g_remapped_swaps[i].dev_key == dev_key &&
            g_remapped_swaps[i].swapchain == swapchain) {
            memset(&g_remapped_swaps[i], 0, sizeof(g_remapped_swaps[i]));
            break;
        }
    }
    pthread_mutex_unlock(&g_lock);
}

static bool is_remapped_swapchain_image(void *dev_key, VkImage image) {
    bool found = false;
    pthread_mutex_lock(&g_lock);
    for (int i = 0; i < MAX_REMAPPED_SWAPS; i++) {
        if (g_remapped_swaps[i].dev_key != dev_key ||
            g_remapped_swaps[i].swapchain == VK_NULL_HANDLE)
            continue;
        for (uint32_t j = 0; j < g_remapped_swaps[i].image_count; j++) {
            if (g_remapped_swaps[i].images[j] == image) {
                found = true;
                break;
            }
        }
        if (found)
            break;
    }
    pthread_mutex_unlock(&g_lock);
    return found;
}

static VkLayerDeviceCreateInfo *find_layer_device_info(
    const VkDeviceCreateInfo *pCreateInfo) {
    VkLayerDeviceCreateInfo *chain =
        (VkLayerDeviceCreateInfo *)pCreateInfo->pNext;
    while (chain) {
        if (chain->sType == VK_STRUCTURE_TYPE_LOADER_DEVICE_CREATE_INFO &&
            chain->function == VK_LAYER_LINK_INFO) {
            return chain;
        }
        chain = (VkLayerDeviceCreateInfo *)chain->pNext;
    }
    return NULL;
}

static VKAPI_ATTR VkResult VKAPI_CALL lunet_vkCreateDevice(
    VkPhysicalDevice physicalDevice,
    const VkDeviceCreateInfo *pCreateInfo,
    const VkAllocationCallbacks *pAllocator,
    VkDevice *pDevice) {
    VkLayerDeviceCreateInfo *link = find_layer_device_info(pCreateInfo);
    if (!link || !link->u.pLayerInfo)
        return VK_ERROR_INITIALIZATION_FAILED;
    PFN_vkGetInstanceProcAddr next_gipa =
        link->u.pLayerInfo->pfnNextGetInstanceProcAddr;
    PFN_vkGetDeviceProcAddr next_gdpa =
        link->u.pLayerInfo->pfnNextGetDeviceProcAddr;
    link->u.pLayerInfo = link->u.pLayerInfo->pNext;

    struct instance_entry inst = find_instance(dispatch_key(physicalDevice));
    PFN_vkCreateDevice next_create =
        (PFN_vkCreateDevice)next_gipa(inst.instance, "vkCreateDevice");
    if (!next_create)
        next_create = (PFN_vkCreateDevice)next_gipa(VK_NULL_HANDLE, "vkCreateDevice");
    if (!next_create)
        return VK_ERROR_INITIALIZATION_FAILED;

    VkResult res = next_create(physicalDevice, pCreateInfo, pAllocator, pDevice);
    if (res != VK_SUCCESS)
        return res;

    struct device_entry entry;
    memset(&entry, 0, sizeof(entry));
    entry.key = dispatch_key(*pDevice);
    entry.next_gdpa = next_gdpa;
    timeline_init(&entry.timelines, physicalDevice, *pDevice, next_gdpa);
    entry.next_destroy_device =
        (PFN_vkDestroyDevice)next_gdpa(*pDevice, "vkDestroyDevice");
    entry.next_create_swapchain =
        (PFN_vkCreateSwapchainKHR)next_gdpa(*pDevice, "vkCreateSwapchainKHR");
    entry.next_destroy_swapchain =
        (PFN_vkDestroySwapchainKHR)next_gdpa(*pDevice, "vkDestroySwapchainKHR");
    entry.next_get_swapchain_images =
        (PFN_vkGetSwapchainImagesKHR)next_gdpa(*pDevice, "vkGetSwapchainImagesKHR");
    entry.next_create_image =
        (PFN_vkCreateImage)next_gdpa(*pDevice, "vkCreateImage");
    entry.next_get_dev_img_mem_reqs =
        (PFN_lunet_vkGetDeviceImageMemoryRequirements)next_gdpa(
            *pDevice, "vkGetDeviceImageMemoryRequirements");
    entry.next_get_dev_img_mem_reqs_khr =
        (PFN_lunet_vkGetDeviceImageMemoryRequirements)next_gdpa(
            *pDevice, "vkGetDeviceImageMemoryRequirementsKHR");
    entry.next_create_image_view =
        (PFN_vkCreateImageView)next_gdpa(*pDevice, "vkCreateImageView");
    entry.next_allocate_memory =
        (PFN_vkAllocateMemory)next_gdpa(*pDevice, "vkAllocateMemory");
    entry.next_free_memory =
        (PFN_vkFreeMemory)next_gdpa(*pDevice, "vkFreeMemory");
    entry.next_reset_command_pool =
        (PFN_vkResetCommandPool)next_gdpa(*pDevice, "vkResetCommandPool");
    if (inst.next_get_mem_props) {
        inst.next_get_mem_props(physicalDevice, &entry.mem_props);
        entry.has_mem_props = true;
    }
    save_device(&entry);
    return VK_SUCCESS;
}

/* Only opt in for games whose loading spikes leave large idle PanVK WLS
 * allocations. The caller still owns the reset and all GPU synchronization.
 * Never reset an extra pool or hold the layer lock across a driver call. */
static bool release_command_pools(void) {
    const char *value = getenv("LUNET_VK_RELEASE_COMMAND_POOLS");
    return value && strcmp(value, "1") == 0;
}

static VKAPI_ATTR VkResult VKAPI_CALL lunet_vkResetCommandPool(
    VkDevice device, VkCommandPool pool, VkCommandPoolResetFlags flags) {
    void *key = dispatch_key(device);
    struct device_entry entry = find_device(key);
    if (!entry.next_reset_command_pool || entry.key != key)
        return VK_ERROR_INITIALIZATION_FAILED;
    return entry.next_reset_command_pool(
        device, pool, flags | VK_COMMAND_POOL_RESET_RELEASE_RESOURCES_BIT);
}

static void clear_dmaheap_allocs_for_device(void *dev_key) {
    pthread_mutex_lock(&g_lock);
    for (int i = 0; i < MAX_DMAHEAP_ALLOCS; i++) {
        if (g_dmaheap_allocs[i].dev_key == dev_key &&
            g_dmaheap_allocs[i].memory != VK_NULL_HANDLE) {
            if (g_dmaheap_live_bytes >= g_dmaheap_allocs[i].size) {
                g_dmaheap_live_bytes -= g_dmaheap_allocs[i].size;
            } else {
                g_dmaheap_live_bytes = 0;
            }
            memset(&g_dmaheap_allocs[i], 0, sizeof(g_dmaheap_allocs[i]));
        }
    }
    pthread_mutex_unlock(&g_lock);
}

static VkDeviceSize parse_env_mib(const char *name, long long min_mib) {
    const char *v = getenv(name);
    if (!v || !*v)
        return 0;
    char *end = NULL;
    long long mb = strtoll(v, &end, 10);
    if (end == v || mb <= 0)
        return 0;
    if (mb < min_mib)
        mb = min_mib;
    return (VkDeviceSize)mb * 1024ULL * 1024ULL;
}

static bool pnext_has_external_memory_info(const void *pNext) {
    for (const VkBaseInStructure *node = (const VkBaseInStructure *)pNext;
         node != NULL;
         node = node->pNext) {
        if (node->sType == VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO ||
            node->sType == VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR ||
            node->sType == LUNET_STYPE_IMPORT_MEMORY_HOST_POINTER_INFO_EXT ||
            node->sType == LUNET_STYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID) {
            return true;
        }
    }
    return false;
}

static bool try_reserve_dmaheap_budget(VkDeviceSize alloc_size, VkDeviceSize max_bytes) {
    pthread_mutex_lock(&g_lock);
    bool ok = (max_bytes == 0) || (g_dmaheap_live_bytes + alloc_size <= max_bytes);
    if (ok) {
        g_dmaheap_live_bytes += alloc_size;
    }
    pthread_mutex_unlock(&g_lock);
    return ok;
}

static void release_dmaheap_budget(VkDeviceSize alloc_size) {
    pthread_mutex_lock(&g_lock);
    if (g_dmaheap_live_bytes >= alloc_size) {
        g_dmaheap_live_bytes -= alloc_size;
    } else {
        g_dmaheap_live_bytes = 0;
    }
    pthread_mutex_unlock(&g_lock);
}

static void record_dmaheap_alloc(void *dev_key, VkDeviceMemory memory, VkDeviceSize size) {
    pthread_mutex_lock(&g_lock);
    for (int i = 0; i < MAX_DMAHEAP_ALLOCS; i++) {
        if (g_dmaheap_allocs[i].memory == VK_NULL_HANDLE) {
            g_dmaheap_allocs[i].dev_key = dev_key;
            g_dmaheap_allocs[i].memory = memory;
            g_dmaheap_allocs[i].size = size;
            break;
        }
    }
    pthread_mutex_unlock(&g_lock);
}

static void forget_dmaheap_alloc(void *dev_key, VkDeviceMemory memory) {
    if (memory == VK_NULL_HANDLE)
        return;
    pthread_mutex_lock(&g_lock);
    for (int i = 0; i < MAX_DMAHEAP_ALLOCS; i++) {
        if (g_dmaheap_allocs[i].dev_key == dev_key &&
            g_dmaheap_allocs[i].memory == memory) {
            if (g_dmaheap_live_bytes >= g_dmaheap_allocs[i].size) {
                g_dmaheap_live_bytes -= g_dmaheap_allocs[i].size;
            } else {
                g_dmaheap_live_bytes = 0;
            }
            memset(&g_dmaheap_allocs[i], 0, sizeof(g_dmaheap_allocs[i]));
            break;
        }
    }
    pthread_mutex_unlock(&g_lock);
}

static bool dmaheap_memory_type_safe(const struct device_entry *entry, uint32_t memory_type_index) {
    if (!entry || !entry->has_mem_props ||
        memory_type_index >= entry->mem_props.memoryTypeCount) {
        return true;
    }
    VkMemoryPropertyFlags flags = entry->mem_props.memoryTypes[memory_type_index].propertyFlags;
    /* Never route HOST_CACHED readback heaps through an uncached dma-heap. */
    if (flags & VK_MEMORY_PROPERTY_HOST_CACHED_BIT) {
        return false;
    }
    /* Pure DEVICE_LOCAL heaps (never CPU-mapped) are always cache-safe on dma-heap. */
    if (!(flags & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT)) {
        return true;
    }
    /* HOST_VISIBLE without HOST_CACHED is only cache-coherent on Mali-G710/non-IO-coherent
     * kbase imports when backed by an accessible write-combined uncached dma-heap. */
    const char *heap_path = getenv("PANVK_KBASE_DMA_HEAP");
    return heap_path && strstr(heap_path, "uncached") != NULL && access(heap_path, R_OK) == 0;
}

/*
 * Opt-in Mali PanVK large-heap dma-heap offload (LUNET_VK_DMAHEAP_MIN_MB):
 * Routes large VkDeviceMemory allocations (>= min MiB) through standard Vulkan
 * VkExportMemoryAllocateInfo(DMA_BUF_BIT_EXT), which PanVK's kbase backend fulfills
 * from Android /dev/dma_heap/system-uncached + KBASE_IOCTL_MEM_IMPORT instead of raw
 * KBASE_IOCTL_MEM_ALLOC. Keeps Mali private kbase memory below MIUI/HyperOS
 * MIUIScout GPU OOM kill thresholds (~1.5 GiB per-app / ~2.5 GiB total) while
 * leaving small and HOST_CACHED buffers on native kbase. Transparently falls back on error.
 */
static VKAPI_ATTR VkResult VKAPI_CALL lunet_vkAllocateMemory(
    VkDevice device,
    const VkMemoryAllocateInfo *pAllocateInfo,
    const VkAllocationCallbacks *pAllocator,
    VkDeviceMemory *pMemory) {
    void *dev_key = dispatch_key(device);
    struct device_entry entry = find_device(dev_key);
    if (!entry.next_allocate_memory)
        return VK_ERROR_INITIALIZATION_FAILED;

    VkDeviceSize min_bytes = parse_env_mib("LUNET_VK_DMAHEAP_MIN_MB", 1);
    if (min_bytes > 0 && pAllocateInfo && pMemory &&
        pAllocateInfo->allocationSize >= min_bytes &&
        !pnext_has_external_memory_info(pAllocateInfo->pNext) &&
        dmaheap_memory_type_safe(&entry, pAllocateInfo->memoryTypeIndex)) {
        VkDeviceSize max_bytes = parse_env_mib("LUNET_VK_DMAHEAP_MAX_MB", 64);
        if (try_reserve_dmaheap_budget(pAllocateInfo->allocationSize, max_bytes)) {
            VkExportMemoryAllocateInfo export_info;
            memset(&export_info, 0, sizeof(export_info));
            export_info.sType = VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO;
            export_info.pNext = pAllocateInfo->pNext;
            export_info.handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT;

            VkMemoryAllocateInfo modified = *pAllocateInfo;
            modified.pNext = &export_info;

            VkResult res =
                entry.next_allocate_memory(device, &modified, pAllocator, pMemory);
            if (res == VK_SUCCESS) {
                record_dmaheap_alloc(dev_key, *pMemory, pAllocateInfo->allocationSize);
                static int logged_ok = 0;
                if (__sync_bool_compare_and_swap(&logged_ok, 0, 1)) {
                    fprintf(
                        stderr,
                        "lunet-vk-hexp-format: dma-heap offload active (min=%llu MiB max=%llu MiB first=%llu MiB)\n",
                        (unsigned long long)(min_bytes / (1024ULL * 1024ULL)),
                        (unsigned long long)(max_bytes / (1024ULL * 1024ULL)),
                        (unsigned long long)(pAllocateInfo->allocationSize / (1024ULL * 1024ULL)));
                }
                return VK_SUCCESS;
            }
            release_dmaheap_budget(pAllocateInfo->allocationSize);
            static int logged_fallback = 0;
            if (__sync_bool_compare_and_swap(&logged_fallback, 0, 1)) {
                fprintf(
                    stderr,
                    "lunet-vk-hexp-format: dma-heap offload returned %d for %llu MiB, falling back to kbase\n",
                    (int)res,
                    (unsigned long long)(pAllocateInfo->allocationSize / (1024ULL * 1024ULL)));
            }
        }
    }
    return entry.next_allocate_memory(device, pAllocateInfo, pAllocator, pMemory);
}

static VKAPI_ATTR void VKAPI_CALL lunet_vkFreeMemory(
    VkDevice device,
    VkDeviceMemory memory,
    const VkAllocationCallbacks *pAllocator) {
    void *dev_key = dispatch_key(device);
    struct device_entry entry = find_device(dev_key);
    forget_dmaheap_alloc(dev_key, memory);
    if (entry.next_free_memory)
        entry.next_free_memory(device, memory, pAllocator);
}

static VKAPI_ATTR void VKAPI_CALL lunet_vkDestroyDevice(
    VkDevice device,
    const VkAllocationCallbacks *pAllocator) {
    void *key = dispatch_key(device);
    struct device_entry entry = find_device(key);
    if (entry.timelines.emulate)
        timeline_cleanup(device);
    clear_dmaheap_allocs_for_device(key);
    remove_device(key);
    if (entry.next_destroy_device)
        entry.next_destroy_device(device, pAllocator);
}

/*
 * Remap BGRA8 swapchains to RGBA8 when the host's lunet-host-export caps only support AB24.
 * Needed for callers like Mesa Zink Kopper on Wayland (where kopper_loader_extensions omits
 * DRI_LOADER_CAP_RGBA_ORDERING so Mesa only creates BGRA8 EGLConfigs and calls
 * vkCreateSwapchainKHR(VK_FORMAT_B8G8R8A8_UNORM) directly without consulting
 * vkGetPhysicalDeviceSurfaceFormatsKHR). Matching swapchain VkImageViews are remapped in
 * lockstep so fragment shaders output logical (R,G,B,A) directly into AB24 zero-copy AHBs.
 */
static VKAPI_ATTR VkResult VKAPI_CALL lunet_vkCreateSwapchainKHR(
    VkDevice device,
    const VkSwapchainCreateInfoKHR *pCreateInfo,
    const VkAllocationCallbacks *pAllocator,
    VkSwapchainKHR *pSwapchain) {
    void *dev_key = dispatch_key(device);
    struct device_entry entry = find_device(dev_key);
    if (!entry.next_create_swapchain)
        return VK_ERROR_INITIALIZATION_FAILED;

    uint32_t mask = load_allowed_format_mask();
    VkFormat remapped = pCreateInfo ? remap_bgra_to_rgba(pCreateInfo->imageFormat)
                                    : VK_FORMAT_UNDEFINED;
    if (remapped != VK_FORMAT_UNDEFINED &&
        (mask & FMT_MASK_RGBA8) && !(mask & FMT_MASK_BGRA8)) {
        VkSwapchainCreateInfoKHR ci = *pCreateInfo;
        ci.imageFormat = remapped;

        VkImageFormatListCreateInfo fmt_list_copy;
        VkFormat fmt_buf[16];
        const VkBaseInStructure *head = (const VkBaseInStructure *)ci.pNext;
        if (head && head->sType == VK_STRUCTURE_TYPE_IMAGE_FORMAT_LIST_CREATE_INFO) {
            const VkImageFormatListCreateInfo *orig =
                (const VkImageFormatListCreateInfo *)head;
            fmt_list_copy = *orig;
            uint32_t out_n = 0;
            for (uint32_t i = 0; i < orig->viewFormatCount && out_n < 16; i++) {
                VkFormat f = orig->pViewFormats[i];
                VkFormat m = remap_bgra_to_rgba(f);
                if (m != VK_FORMAT_UNDEFINED)
                    f = m;
                bool dup = false;
                for (uint32_t j = 0; j < out_n; j++) {
                    if (fmt_buf[j] == f) {
                        dup = true;
                        break;
                    }
                }
                if (!dup)
                    fmt_buf[out_n++] = f;
            }
            fmt_list_copy.viewFormatCount = out_n;
            fmt_list_copy.pViewFormats = fmt_buf;
            ci.pNext = &fmt_list_copy;
        }

        VkResult res = entry.next_create_swapchain(device, &ci, pAllocator, pSwapchain);
        if (res == VK_SUCCESS && pSwapchain && *pSwapchain != VK_NULL_HANDLE) {
            VkImage imgs[MAX_SWAP_IMAGES];
            uint32_t cnt = MAX_SWAP_IMAGES;
            if (entry.next_get_swapchain_images &&
                entry.next_get_swapchain_images(device, *pSwapchain, &cnt, imgs) == VK_SUCCESS) {
                register_remapped_swapchain(dev_key, *pSwapchain, imgs, cnt);
            } else {
                register_remapped_swapchain(dev_key, *pSwapchain, NULL, 0);
            }
            fprintf(stderr,
                    "lunet-vk-hexp-format: remapped swapchain fmt %d -> %d (host AB24-only)\n",
                    (int)pCreateInfo->imageFormat, (int)remapped);
        }
        return res;
    }

    return entry.next_create_swapchain(device, pCreateInfo, pAllocator, pSwapchain);
}

static VKAPI_ATTR void VKAPI_CALL lunet_vkDestroySwapchainKHR(
    VkDevice device,
    VkSwapchainKHR swapchain,
    const VkAllocationCallbacks *pAllocator) {
    void *dev_key = dispatch_key(device);
    struct device_entry entry = find_device(dev_key);
    unregister_remapped_swapchain(dev_key, swapchain);
    if (entry.next_destroy_swapchain)
        entry.next_destroy_swapchain(device, swapchain, pAllocator);
}

static VKAPI_ATTR VkResult VKAPI_CALL lunet_vkGetSwapchainImagesKHR(
    VkDevice device,
    VkSwapchainKHR swapchain,
    uint32_t *pSwapchainImageCount,
    VkImage *pSwapchainImages) {
    void *dev_key = dispatch_key(device);
    struct device_entry entry = find_device(dev_key);
    if (!entry.next_get_swapchain_images)
        return VK_ERROR_INITIALIZATION_FAILED;
    VkResult res = entry.next_get_swapchain_images(
        device, swapchain, pSwapchainImageCount, pSwapchainImages);
    if ((res == VK_SUCCESS || res == VK_INCOMPLETE) &&
        pSwapchainImages && pSwapchainImageCount && *pSwapchainImageCount > 0) {
        update_remapped_swapchain_images(
            dev_key, swapchain, pSwapchainImages, *pSwapchainImageCount);
    }
    return res;
}

static int load_bc_lowmem_alias_mode(void) {
    const char *v = getenv("LUNET_VK_BC_LOWMEM_ALIAS");
    if (!v || !*v)
        v = getenv("PANVK_BC_LOWMEM_ALIAS");
    if (!v || !*v)
        return 0;
    if (strcmp(v, "2") == 0 || strcasecmp(v, "full") == 0)
        return 2;
    if (strcmp(v, "1") == 0 || strcasecmp(v, "alias") == 0 ||
        strcasecmp(v, "true") == 0 || strcasecmp(v, "on") == 0)
        return 1;
    return 0;
}

static bool is_bc_format(VkFormat fmt) {
    return fmt >= VK_FORMAT_BC1_RGB_UNORM_BLOCK && fmt <= VK_FORMAT_BC7_SRGB_BLOCK;
}

static bool is_bc4_bc5_format(VkFormat fmt) {
    return fmt >= VK_FORMAT_BC4_UNORM_BLOCK && fmt <= VK_FORMAT_BC5_SNORM_BLOCK;
}

static void record_bc_image_stats(const VkImageCreateInfo *ci, VkImageCreateFlags stripped_bits) {
    static uint64_t s_total = 0;
    static uint64_t s_bc1_5 = 0;
    static uint64_t s_bc6h = 0;
    static uint64_t s_bc7 = 0;
    static uint64_t s_alias = 0;
    static uint64_t s_btvc = 0;
    static uint64_t s_mut_bc45 = 0;
    static uint64_t s_xfer_src = 0;
    static uint64_t s_stripped_alias = 0;
    static uint64_t s_stripped_btvc = 0;
    static uint64_t s_stripped_mut = 0;

    pthread_mutex_lock(&g_lock);
    s_total++;
    if (ci->format <= VK_FORMAT_BC5_SNORM_BLOCK)
        s_bc1_5++;
    else if (ci->format <= VK_FORMAT_BC6H_SFLOAT_BLOCK)
        s_bc6h++;
    else
        s_bc7++;
    if (ci->flags & VK_IMAGE_CREATE_ALIAS_BIT)
        s_alias++;
    if (ci->flags & VK_IMAGE_CREATE_BLOCK_TEXEL_VIEW_COMPATIBLE_BIT)
        s_btvc++;
    if ((ci->flags & VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT) && is_bc4_bc5_format(ci->format))
        s_mut_bc45++;
    if (ci->usage & VK_IMAGE_USAGE_TRANSFER_SRC_BIT)
        s_xfer_src++;
    if (stripped_bits & VK_IMAGE_CREATE_ALIAS_BIT)
        s_stripped_alias++;
    if (stripped_bits & VK_IMAGE_CREATE_BLOCK_TEXEL_VIEW_COMPATIBLE_BIT)
        s_stripped_btvc++;
    if (stripped_bits & VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT)
        s_stripped_mut++;
    bool flush = (s_total == 1) || (s_total % 100 == 0);
    uint64_t t = s_total, c15 = s_bc1_5, c6 = s_bc6h, c7 = s_bc7;
    uint64_t al = s_alias, bt = s_btvc, mb = s_mut_bc45, xs = s_xfer_src;
    uint64_t sa = s_stripped_alias, sb = s_stripped_btvc, sm = s_stripped_mut;
    pthread_mutex_unlock(&g_lock);

    if (flush && (load_bc_lowmem_alias_mode() > 0 || getenv("LUNET_VK_BC_STATS"))) {
        const char *rt = getenv("XDG_RUNTIME_DIR");
        char path[512];
        int n = snprintf(path, sizeof(path), "%s/vk-bc-stats.log", (rt && *rt) ? rt : "/run/lunet");
        if (n > 0 && (size_t)n < sizeof(path)) {
            FILE *fp = fopen(path, "w");
            if (fp) {
                fprintf(
                    fp,
                    "bc_total=%llu bc1_5=%llu bc6h=%llu bc7=%llu alias=%llu btvc=%llu mut_bc45=%llu xfer_src=%llu stripped_alias=%llu stripped_btvc=%llu stripped_mut=%llu\n",
                    (unsigned long long)t, (unsigned long long)c15,
                    (unsigned long long)c6, (unsigned long long)c7,
                    (unsigned long long)al, (unsigned long long)bt,
                    (unsigned long long)mb, (unsigned long long)xs,
                    (unsigned long long)sa, (unsigned long long)sb,
                    (unsigned long long)sm);
                fclose(fp);
            }
        }
    }
}

/*
 * Enable PanVK's lowmem ETC2/EAC & BC6H->ASTC shadow paths for D3D12 (vkd3d-proton) placed
 * BC1-BC7 textures. vkd3d-proton conservatively sets VK_IMAGE_CREATE_ALIAS_BIT (and on typeless
 * textures VK_IMAGE_CREATE_BLOCK_TEXEL_VIEW_COMPATIBLE_BIT) on placed textures, which trips
 * PanVK's panvk_bc_lowmem_allowed() reject mask and expands every BC1/BC3/BC4/BC5/BC6H texture
 * 4x-8x into uncompressed RGBA8/RGBA16F shadows + raw plane. Applied identically to vkCreateImage
 * and vkGetDeviceImageMemoryRequirements[KHR] so placed-resource sizing stays consistent.
 */
static bool maybe_strip_bc_lowmem_flags(
    const VkImageCreateInfo *src,
    VkImageCreateInfo *dst,
    bool count_stats) {
    if (!src || !dst || !is_bc_format(src->format))
        return false;
    int mode = load_bc_lowmem_alias_mode();
    VkImageCreateFlags stripped = 0;
    if (mode > 0 &&
        src->imageType == VK_IMAGE_TYPE_2D &&
        src->tiling == VK_IMAGE_TILING_OPTIMAL &&
        !(src->flags & (VK_IMAGE_CREATE_SPARSE_BINDING_BIT |
                        VK_IMAGE_CREATE_SPARSE_RESIDENCY_BIT |
                        VK_IMAGE_CREATE_SPARSE_ALIASED_BIT |
                        VK_IMAGE_CREATE_DISJOINT_BIT)) &&
        !(src->usage & (VK_IMAGE_USAGE_STORAGE_BIT |
                        VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT |
                        VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT |
                        LUNET_IMAGE_USAGE_HOST_TRANSFER_BIT))) {
        VkImageCreateFlags clear_mask = VK_IMAGE_CREATE_ALIAS_BIT;
        if (mode >= 2) {
            clear_mask |= VK_IMAGE_CREATE_BLOCK_TEXEL_VIEW_COMPATIBLE_BIT;
            if (is_bc4_bc5_format(src->format)) {
                clear_mask |= VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT;
            }
        }
        stripped = src->flags & clear_mask;
    }
    if (count_stats) {
        record_bc_image_stats(src, stripped);
    }
    if (stripped == 0)
        return false;
    *dst = *src;
    dst->flags &= ~stripped;
    return true;
}

static VKAPI_ATTR VkResult VKAPI_CALL lunet_vkCreateImage(
    VkDevice device,
    const VkImageCreateInfo *pCreateInfo,
    const VkAllocationCallbacks *pAllocator,
    VkImage *pImage) {
    void *dev_key = dispatch_key(device);
    struct device_entry entry = find_device(dev_key);
    if (!entry.next_create_image)
        return VK_ERROR_INITIALIZATION_FAILED;
    VkImageCreateInfo mod_ci;
    if (maybe_strip_bc_lowmem_flags(pCreateInfo, &mod_ci, true)) {
        return entry.next_create_image(device, &mod_ci, pAllocator, pImage);
    }
    return entry.next_create_image(device, pCreateInfo, pAllocator, pImage);
}

static VKAPI_ATTR void VKAPI_CALL lunet_vkGetDeviceImageMemoryRequirements(
    VkDevice device,
    const struct lunet_vk_device_image_mem_reqs *pInfo,
    VkMemoryRequirements2 *pMemoryRequirements) {
    void *dev_key = dispatch_key(device);
    struct device_entry entry = find_device(dev_key);
    if (!entry.next_get_dev_img_mem_reqs)
        return;
    if (pInfo && pInfo->pCreateInfo) {
        VkImageCreateInfo mod_ci;
        if (maybe_strip_bc_lowmem_flags(pInfo->pCreateInfo, &mod_ci, false)) {
            struct lunet_vk_device_image_mem_reqs mod_req = *pInfo;
            mod_req.pCreateInfo = &mod_ci;
            entry.next_get_dev_img_mem_reqs(device, &mod_req, pMemoryRequirements);
            return;
        }
    }
    entry.next_get_dev_img_mem_reqs(device, pInfo, pMemoryRequirements);
}

static VKAPI_ATTR void VKAPI_CALL lunet_vkGetDeviceImageMemoryRequirementsKHR(
    VkDevice device,
    const struct lunet_vk_device_image_mem_reqs *pInfo,
    VkMemoryRequirements2 *pMemoryRequirements) {
    void *dev_key = dispatch_key(device);
    struct device_entry entry = find_device(dev_key);
    PFN_lunet_vkGetDeviceImageMemoryRequirements next = entry.next_get_dev_img_mem_reqs_khr
        ? entry.next_get_dev_img_mem_reqs_khr
        : entry.next_get_dev_img_mem_reqs;
    if (!next)
        return;
    if (pInfo && pInfo->pCreateInfo) {
        VkImageCreateInfo mod_ci;
        if (maybe_strip_bc_lowmem_flags(pInfo->pCreateInfo, &mod_ci, false)) {
            struct lunet_vk_device_image_mem_reqs mod_req = *pInfo;
            mod_req.pCreateInfo = &mod_ci;
            next(device, &mod_req, pMemoryRequirements);
            return;
        }
    }
    next(device, pInfo, pMemoryRequirements);
}

static VKAPI_ATTR VkResult VKAPI_CALL lunet_vkCreateImageView(
    VkDevice device,
    const VkImageViewCreateInfo *pCreateInfo,
    const VkAllocationCallbacks *pAllocator,
    VkImageView *pView) {
    void *dev_key = dispatch_key(device);
    struct device_entry entry = find_device(dev_key);
    if (!entry.next_create_image_view)
        return VK_ERROR_INITIALIZATION_FAILED;
    if (pCreateInfo) {
        VkFormat remapped = remap_bgra_to_rgba(pCreateInfo->format);
        if (remapped != VK_FORMAT_UNDEFINED &&
            is_remapped_swapchain_image(dev_key, pCreateInfo->image)) {
            VkImageViewCreateInfo vi = *pCreateInfo;
            vi.format = remapped;
            return entry.next_create_image_view(device, &vi, pAllocator, pView);
        }
    }
    return entry.next_create_image_view(device, pCreateInfo, pAllocator, pView);
}

__attribute__((visibility("default")))
VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL lunet_vkGetDeviceProcAddr(
    VkDevice device,
    const char *pName) {
    if (!pName)
        return NULL;
    if (strcmp(pName, "vkGetDeviceProcAddr") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetDeviceProcAddr;
    if (strcmp(pName, "vkDestroyDevice") == 0)
        return (PFN_vkVoidFunction)lunet_vkDestroyDevice;
    if (strcmp(pName, "vkCreateSwapchainKHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkCreateSwapchainKHR;
    if (strcmp(pName, "vkDestroySwapchainKHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkDestroySwapchainKHR;
    if (strcmp(pName, "vkGetSwapchainImagesKHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetSwapchainImagesKHR;
    if (strcmp(pName, "vkCreateImage") == 0)
        return (PFN_vkVoidFunction)lunet_vkCreateImage;
    if (strcmp(pName, "vkGetDeviceImageMemoryRequirements") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetDeviceImageMemoryRequirements;
    if (strcmp(pName, "vkGetDeviceImageMemoryRequirementsKHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetDeviceImageMemoryRequirementsKHR;
    if (strcmp(pName, "vkCreateImageView") == 0)
        return (PFN_vkVoidFunction)lunet_vkCreateImageView;
    if (strcmp(pName, "vkAllocateMemory") == 0)
        return (PFN_vkVoidFunction)lunet_vkAllocateMemory;
    if (strcmp(pName, "vkFreeMemory") == 0)
        return (PFN_vkVoidFunction)lunet_vkFreeMemory;
    if (strcmp(pName, "vkResetCommandPool") == 0 && device && release_command_pools())
        return (PFN_vkVoidFunction)lunet_vkResetCommandPool;
    if (device == VK_NULL_HANDLE)
        return NULL;
    struct device_entry entry = find_device(dispatch_key(device));
    if (entry.timelines.emulate) {
        PFN_vkVoidFunction hook = timeline_proc(pName, false, true);
        if (hook)
            return hook;
    }
    return entry.next_gdpa ? entry.next_gdpa(device, pName) : NULL;
}

__attribute__((visibility("default")))
VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL lunet_vkGetPhysicalDeviceProcAddr(
    VkInstance instance,
    const char *pName) {
    if (!pName)
        return NULL;
    if (strcmp(pName, "vkGetPhysicalDeviceSurfaceFormatsKHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceSurfaceFormatsKHR;
    if (strcmp(pName, "vkGetPhysicalDeviceSurfaceFormats2KHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceSurfaceFormats2KHR;
    if (strcmp(pName, "vkEnumerateDeviceExtensionProperties") == 0)
        return (PFN_vkVoidFunction)lunet_vkEnumerateDeviceExtensionProperties;
    if (strcmp(pName, "vkGetPhysicalDeviceFeatures2") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceFeatures2;
    if (strcmp(pName, "vkGetPhysicalDeviceFeatures2KHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceFeatures2KHR;
    if (strcmp(pName, "vkGetPhysicalDeviceSurfaceCapabilities2KHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceSurfaceCapabilities2KHR;
    if (strcmp(pName, "vkGetPhysicalDeviceMemoryProperties") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceMemoryProperties;
    if (strcmp(pName, "vkGetPhysicalDeviceMemoryProperties2") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceMemoryProperties2;
    if (strcmp(pName, "vkGetPhysicalDeviceMemoryProperties2KHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceMemoryProperties2KHR;
    if (strcmp(pName, "vkGetPhysicalDeviceProperties") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceProperties;
    if (strcmp(pName, "vkGetPhysicalDeviceProperties2") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceProperties2;
    if (strcmp(pName, "vkGetPhysicalDeviceProperties2KHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceProperties2KHR;
    if (instance == VK_NULL_HANDLE)
        return NULL;
    struct instance_entry entry = find_instance(dispatch_key(instance));
    PFN_vkVoidFunction hook = timeline_proc(pName, true, false);
    if (hook)
        return hook;
    return entry.next_gpdpa ? entry.next_gpdpa(instance, pName) : NULL;
}

__attribute__((visibility("default")))
VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL lunet_vkGetInstanceProcAddr(
    VkInstance instance,
    const char *pName) {
    if (!pName)
        return NULL;
    if (strcmp(pName, "vkGetInstanceProcAddr") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetInstanceProcAddr;
    if (strcmp(pName, "vkGetDeviceProcAddr") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetDeviceProcAddr;
    if (strcmp(pName, "vkCreateInstance") == 0)
        return (PFN_vkVoidFunction)lunet_vkCreateInstance;
    if (strcmp(pName, "vkDestroyInstance") == 0)
        return (PFN_vkVoidFunction)lunet_vkDestroyInstance;
    if (strcmp(pName, "vkCreateDevice") == 0)
        return (PFN_vkVoidFunction)lunet_vkCreateDevice;
    if (strcmp(pName, "vkDestroyDevice") == 0)
        return (PFN_vkVoidFunction)lunet_vkDestroyDevice;
    if (strcmp(pName, "vkCreateSwapchainKHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkCreateSwapchainKHR;
    if (strcmp(pName, "vkDestroySwapchainKHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkDestroySwapchainKHR;
    if (strcmp(pName, "vkGetSwapchainImagesKHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetSwapchainImagesKHR;
    if (strcmp(pName, "vkCreateImage") == 0)
        return (PFN_vkVoidFunction)lunet_vkCreateImage;
    if (strcmp(pName, "vkGetDeviceImageMemoryRequirements") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetDeviceImageMemoryRequirements;
    if (strcmp(pName, "vkGetDeviceImageMemoryRequirementsKHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetDeviceImageMemoryRequirementsKHR;
    if (strcmp(pName, "vkCreateImageView") == 0)
        return (PFN_vkVoidFunction)lunet_vkCreateImageView;
    if (strcmp(pName, "vkAllocateMemory") == 0)
        return (PFN_vkVoidFunction)lunet_vkAllocateMemory;
    if (strcmp(pName, "vkFreeMemory") == 0)
        return (PFN_vkVoidFunction)lunet_vkFreeMemory;
    if (strcmp(pName, "vkResetCommandPool") == 0 && instance && release_command_pools())
        return (PFN_vkVoidFunction)lunet_vkResetCommandPool;
    if (strcmp(pName, "vkGetPhysicalDeviceSurfaceFormatsKHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceSurfaceFormatsKHR;
    if (strcmp(pName, "vkGetPhysicalDeviceSurfaceFormats2KHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceSurfaceFormats2KHR;
    if (strcmp(pName, "vkEnumerateDeviceExtensionProperties") == 0)
        return (PFN_vkVoidFunction)lunet_vkEnumerateDeviceExtensionProperties;
    if (strcmp(pName, "vkGetPhysicalDeviceFeatures2") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceFeatures2;
    if (strcmp(pName, "vkGetPhysicalDeviceFeatures2KHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceFeatures2KHR;
    if (strcmp(pName, "vkGetPhysicalDeviceSurfaceCapabilities2KHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceSurfaceCapabilities2KHR;
    if (strcmp(pName, "vkGetPhysicalDeviceMemoryProperties") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceMemoryProperties;
    if (strcmp(pName, "vkGetPhysicalDeviceMemoryProperties2") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceMemoryProperties2;
    if (strcmp(pName, "vkGetPhysicalDeviceMemoryProperties2KHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceMemoryProperties2KHR;
    if (strcmp(pName, "vkGetPhysicalDeviceProperties") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceProperties;
    if (strcmp(pName, "vkGetPhysicalDeviceProperties2") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceProperties2;
    if (strcmp(pName, "vkGetPhysicalDeviceProperties2KHR") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceProperties2KHR;
    if (strcmp(pName, "vk_layerGetPhysicalDeviceProcAddr") == 0)
        return (PFN_vkVoidFunction)lunet_vkGetPhysicalDeviceProcAddr;

    if (instance == VK_NULL_HANDLE)
        return NULL;
    struct instance_entry entry = find_instance(dispatch_key(instance));
    PFN_vkVoidFunction next = entry.next_gipa ? entry.next_gipa(instance, pName) : NULL;
    PFN_vkVoidFunction hook = next ? timeline_proc(pName, true, true) : NULL;
    return hook ? hook : next;
}

__attribute__((visibility("default")))
VKAPI_ATTR VkResult VKAPI_CALL vkNegotiateLoaderLayerInterfaceVersion(
    VkNegotiateLayerInterface *pVersionStruct) {
    if (!pVersionStruct ||
        pVersionStruct->sType != LAYER_NEGOTIATE_INTERFACE_STRUCT) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    if (pVersionStruct->loaderLayerInterfaceVersion > 2)
        pVersionStruct->loaderLayerInterfaceVersion = 2;
    pVersionStruct->pfnGetInstanceProcAddr = lunet_vkGetInstanceProcAddr;
    pVersionStruct->pfnGetDeviceProcAddr = lunet_vkGetDeviceProcAddr;
    pVersionStruct->pfnGetPhysicalDeviceProcAddr = lunet_vkGetPhysicalDeviceProcAddr;
    return VK_SUCCESS;
}
