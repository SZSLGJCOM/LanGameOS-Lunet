/* SPDX-License-Identifier: MIT
 *
 * Lunet Zero-Copy Vendor-Vulkan Bridge — Android Bionic Host Server
 * (`liblunet-vk-host.so`, built as PIE executable).
 *
 * Bridges guest glibc AArch64 Vulkan 1.1+ calls onto Android's official
 * `/system/lib64/libvulkan.so` (Vendor ARM Mali / Xclipse / PowerVR / Adreno)
 * with:
 *  - Multi-threaded per-connection workers & refcounted per-process HostSession
 *  - Zero-copy vkMapMemory via AHB FORMAT_BLOB -> dma-buf FD (+ memfd fallback)
 *  - A device-local memory type for optimal-tiled images that do not require
 *    export through Android hardware buffers
 *  - In-stream GPU compute BC1-BC7 decode via `bcn/bcn_decode.h`
 *  - Clean-room capability shims + SPIR-V Clip/CullDistance neutralizer
 *  - Zero-copy SurfaceFlinger WSI via `lunet-hexp-swapchain-v1` (+ headless mode)
 */
#define _GNU_SOURCE
#include <android/hardware_buffer.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <poll.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#define VK_NO_PROTOTYPES
#include <vulkan/vulkan.h>
#include <vulkan/vulkan_android.h>

#include "bcn/bcn_decode.h"
#include "host_stall.h"
#include "lunet_hexp_client.h"
#include "lunet_acquire.h"
#include "spirv_patch.h"
#include "vk_bridge_proto.h"

_Static_assert(sizeof(VkBaseOutStructure) == 16, "Expected 16-byte VkBaseOutStructure on AArch64");

/* Optional compile-time BCn stub when building before bcn/bcn_decode.c exists */
#ifdef LUNET_VK_HOST_STUB_BCN
bool lunet_bcn_is_bc_format(VkFormat fmt) {
    return (int)fmt >= (int)VK_FORMAT_BC1_RGB_UNORM_BLOCK &&
           (int)fmt <= (int)VK_FORMAT_BC7_SRGB_BLOCK;
}
VkFormat lunet_bcn_backing_format(VkFormat fmt) {
    switch (fmt) {
    case VK_FORMAT_BC1_RGB_SRGB_BLOCK:
    case VK_FORMAT_BC1_RGBA_SRGB_BLOCK:
    case VK_FORMAT_BC2_SRGB_BLOCK:
    case VK_FORMAT_BC3_SRGB_BLOCK:
    case VK_FORMAT_BC7_SRGB_BLOCK:
        return VK_FORMAT_R8G8B8A8_SRGB;
    case VK_FORMAT_BC1_RGB_UNORM_BLOCK:
    case VK_FORMAT_BC1_RGBA_UNORM_BLOCK:
    case VK_FORMAT_BC2_UNORM_BLOCK:
    case VK_FORMAT_BC3_UNORM_BLOCK:
    case VK_FORMAT_BC7_UNORM_BLOCK:
        return VK_FORMAT_R8G8B8A8_UNORM;
    case VK_FORMAT_BC4_UNORM_BLOCK: return VK_FORMAT_R8_UNORM;
    case VK_FORMAT_BC4_SNORM_BLOCK: return VK_FORMAT_R8_SNORM;
    case VK_FORMAT_BC5_UNORM_BLOCK: return VK_FORMAT_R8G8_UNORM;
    case VK_FORMAT_BC5_SNORM_BLOCK: return VK_FORMAT_R8G8_SNORM;
    case VK_FORMAT_BC6H_UFLOAT_BLOCK:
    case VK_FORMAT_BC6H_SFLOAT_BLOCK:
        return VK_FORMAT_R16G16B16A16_SFLOAT;
    default: return fmt;
    }
}
VkFormat lunet_bcn_storage_format(VkFormat fmt) {
    VkFormat b = lunet_bcn_backing_format(fmt);
    return (b == VK_FORMAT_R8G8B8A8_SRGB) ? VK_FORMAT_R8G8B8A8_UNORM : b;
}
uint32_t lunet_bcn_block_bytes(VkFormat fmt) {
    if (!lunet_bcn_is_bc_format(fmt)) return 0;
    if (fmt <= VK_FORMAT_BC1_RGBA_SRGB_BLOCK ||
        fmt == VK_FORMAT_BC4_UNORM_BLOCK || fmt == VK_FORMAT_BC4_SNORM_BLOCK) return 8;
    return 16;
}
VkResult lunet_bcn_init(VkDevice d, PFN_vkGetDeviceProcAddr g, LunetBcnContext **o) {
    (void)d; (void)g; *o = NULL; return VK_SUCCESS;
}
void lunet_bcn_destroy(LunetBcnContext *c) { (void)c; }
static bool lunet_bcn_supports_staging(const LunetBcnContext *c) { (void)c; return false; }
static void lunet_bcn_enable_staging(LunetBcnContext *c, const VkPhysicalDeviceMemoryProperties *m) {
    (void)c; (void)m;
}
VkResult lunet_bcn_cmd_decode_buffer_to_image_ex(LunetBcnContext *c, VkCommandBuffer cmd,
    VkBuffer sb, VkDeviceSize ss, VkImage di, VkFormat bf, VkImageLayout dl,
    VkExtent3D be, uint32_t rc, const VkBufferImageCopy *r, bool us) {
    (void)c; (void)cmd; (void)sb; (void)ss; (void)di; (void)bf;
    (void)dl; (void)be; (void)rc; (void)r; (void)us;
    return VK_SUCCESS;
}
VkResult lunet_bcn_cmd_decode_buffer_to_image(LunetBcnContext *c, VkCommandBuffer cmd,
    VkBuffer sb, VkDeviceSize ss, VkImage di, VkFormat bf, VkImageLayout dl,
    VkExtent3D be, uint32_t rc, const VkBufferImageCopy *r) {
    return lunet_bcn_cmd_decode_buffer_to_image_ex(c, cmd, sb, ss, di, bf, dl, be, rc, r, false);
}
void lunet_bcn_gc_views(LunetBcnContext *c) { (void)c; }
size_t lunet_bcn_pool_count(const LunetBcnContext *c) { (void)c; return 0u; }
size_t lunet_bcn_pending_view_count(const LunetBcnContext *c) { (void)c; return 0u; }
#endif

/* Android native_handle_t layout (stable Android ABI) */
typedef struct {
    int version;
    int numFds;
    int numInts;
    int data[0];
} bridge_native_handle_t;

typedef const bridge_native_handle_t *(*PFN_AHB_getNativeHandle)(const AHardwareBuffer *);

static PFN_vkGetInstanceProcAddr g_vk_gipa = NULL;
static PFN_AHB_getNativeHandle   g_ahb_get_native_handle = NULL;
static volatile sig_atomic_t     g_stop = 0;
static bool                      g_verbose = false;
static HostStallObserver         g_stalls = { .pipe_fd = {-1, -1} };
static bool                      g_has_perf_cpu_mask = false;
static cpu_set_t                 g_perf_cpu_mask;
static __thread int              tls_worker_role = 0; /* 0=init, 1=render, 2=compiler */

static uint64_t host_now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000ull + (uint64_t)ts.tv_nsec / 1000000ull;
}

static uint64_t host_now_us(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000ull + (uint64_t)ts.tv_nsec / 1000ull;
}

static bool parse_cpu_hex_mask(const char *s, cpu_set_t *out) {
    if (!s || !s[0]) return false;
    while (*s == ' ' || *s == '\t') s++;
    if (s[0] == '0' && (s[1] == 'x' || s[1] == 'X')) s += 2;
    char *end = NULL;
    unsigned long long mask = strtoull(s, &end, 16);
    if (!end || end == s || mask == 0ull) return false;
    CPU_ZERO(out);
    for (int cpu = 0; cpu < 64 && cpu < CPU_SETSIZE; cpu++) {
        if (mask & (1ull << cpu)) CPU_SET(cpu, out);
    }
    return CPU_COUNT(out) > 0;
}

static void worker_set_role(int role) {
    if (tls_worker_role == role) return;
    tls_worker_role = role;
    if (role == 1) {
        /* Render / submit / present worker: pin to performance cores and boost priority. */
        if (g_has_perf_cpu_mask) {
            (void)sched_setaffinity(0, sizeof(g_perf_cpu_mask), &g_perf_cpu_mask);
        }
        (void)setpriority(PRIO_PROCESS, 0, -8);
    } else if (role == 2) {
        /* Pipeline / shader compiler worker: yield CPU weight to active frame submission. */
        (void)setpriority(PRIO_PROCESS, 0, 8);
    }
}

static int create_memfd_cloexec(const char *name) {
#ifdef __NR_memfd_create
    return (int)syscall(__NR_memfd_create, name, 1u /* MFD_CLOEXEC */);
#else
    (void)name;
    errno = ENOSYS;
    return -1;
#endif
}

/* Optional Vulkan physical device identity spoofing for games blacklisting mobile PCI IDs. */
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
    if (!props) return;
    pthread_once(&g_vk_spoof_once, init_vk_spoof_env);
    if (g_vk_spoof_vendor_set) props->vendorID = g_vk_spoof_vendor_id;
    if (g_vk_spoof_device_set) props->deviceID = g_vk_spoof_device_id;
    if (g_vk_spoof_name_set) {
        snprintf(props->deviceName, sizeof(props->deviceName), "%s", g_vk_spoof_device_name);
    }
}

/* ---------- Handle Table (O(1) segmented generation-tagged table) ---------- */

typedef enum {
    HT_FREE = 0,
    HT_INSTANCE,
    HT_PHYSDEV,
    HT_DEVICE,
    HT_QUEUE,
    HT_MEMORY,
    HT_BUFFER,
    HT_BUFFER_VIEW,
    HT_IMAGE,
    HT_IMAGE_VIEW,
    HT_SAMPLER,
    HT_SHADER,
    HT_PIPELINE_CACHE,
    HT_PIPELINE_LAYOUT,
    HT_PIPELINE,
    HT_DESC_SET_LAYOUT,
    HT_DESC_POOL,
    HT_DESC_SET,
    HT_RENDER_PASS,
    HT_FRAMEBUFFER,
    HT_QUERY_POOL,
    HT_CMD_POOL,
    HT_CMD_BUF,
    HT_FENCE,
    HT_SEMAPHORE,
    HT_EVENT,
    HT_SWAPCHAIN,
} HandleType;

typedef struct {
    _Atomic uint32_t gen;      /* odd = live, even = free/updating */
    _Atomic uint32_t type;
    _Atomic uint64_t vk_handle;
    _Atomic(void *)  aux;
    uint32_t         next_free;
} HandleSlot;

#define HT_CHUNK_BITS 10u
#define HT_CHUNK_SIZE (1u << HT_CHUNK_BITS)
#define HT_MAX_CHUNKS 2048u /* up to 2,097,152 concurrent live handles per process */

typedef struct {
    pthread_mutex_t       write_lock;
    _Atomic(HandleSlot *) chunks[HT_MAX_CHUNKS];
    _Atomic uint32_t      n_chunks;
    uint32_t              next_unused; /* starts at 1 (0 is VK_NULL_HANDLE) */
    uint32_t              free_head;   /* 0 = empty */
} HandleTable;

static void ht_init(HandleTable *t) {
    memset(t, 0, sizeof(*t));
    pthread_mutex_init(&t->write_lock, NULL);
    atomic_init(&t->n_chunks, 0u);
    for (uint32_t i = 0; i < HT_MAX_CHUNKS; i++) {
        atomic_init(&t->chunks[i], NULL);
    }
    t->next_unused = 1;
}

static void ht_destroy(HandleTable *t) {
    uint32_t nc = atomic_load_explicit(&t->n_chunks, memory_order_relaxed);
    for (uint32_t i = 0; i < nc; i++) {
        free(atomic_load_explicit(&t->chunks[i], memory_order_relaxed));
    }
    pthread_mutex_destroy(&t->write_lock);
}

static uint64_t ht_alloc(HandleTable *t, HandleType type, uint64_t vk_handle, void *aux) {
    pthread_mutex_lock(&t->write_lock);
    uint32_t idx = 0;
    if (t->free_head != 0) {
        idx = t->free_head;
        HandleSlot *chunk = atomic_load_explicit(&t->chunks[idx >> HT_CHUNK_BITS], memory_order_relaxed);
        HandleSlot *s = &chunk[idx & (HT_CHUNK_SIZE - 1u)];
        t->free_head = s->next_free;
    } else {
        idx = t->next_unused;
        uint32_t cidx = idx >> HT_CHUNK_BITS;
        if (cidx >= HT_MAX_CHUNKS) {
            pthread_mutex_unlock(&t->write_lock);
            return 0;
        }
        uint32_t nc = atomic_load_explicit(&t->n_chunks, memory_order_relaxed);
        while (nc <= cidx) {
            HandleSlot *fresh = (HandleSlot *)calloc(HT_CHUNK_SIZE, sizeof(HandleSlot));
            if (!fresh) {
                pthread_mutex_unlock(&t->write_lock);
                return 0;
            }
            atomic_store_explicit(&t->chunks[nc], fresh, memory_order_release);
            nc++;
            atomic_store_explicit(&t->n_chunks, nc, memory_order_release);
        }
        t->next_unused++;
    }
    HandleSlot *chunk = atomic_load_explicit(&t->chunks[idx >> HT_CHUNK_BITS], memory_order_relaxed);
    HandleSlot *s = &chunk[idx & (HT_CHUNK_SIZE - 1u)];
    uint32_t cur_gen = atomic_load_explicit(&s->gen, memory_order_relaxed);
    /* Always publish an ODD non-zero generation when slot becomes live. */
    uint32_t new_gen = (cur_gen + 1u) | 1u;
    atomic_store_explicit(&s->type, (uint32_t)type, memory_order_relaxed);
    atomic_store_explicit(&s->vk_handle, vk_handle, memory_order_relaxed);
    atomic_store_explicit(&s->aux, aux, memory_order_relaxed);
    s->next_free = 0;
    atomic_store_explicit(&s->gen, new_gen, memory_order_release);
    uint64_t id = ((uint64_t)new_gen << 32) | (uint64_t)idx;
    pthread_mutex_unlock(&t->write_lock);
    return id;
}

/* 100% lock-free O(1) lookup with seqlock-style odd/even generation validation. */
static inline bool ht_get(HandleTable *t, uint64_t id, HandleType expect_type,
                          uint64_t *out_vk, void **out_aux) {
    if (id == 0) return false;
    uint32_t idx = (uint32_t)(id & 0xFFFFFFFFu);
    uint32_t gen = (uint32_t)(id >> 32);
    if (idx == 0 || (gen & 1u) == 0u) return false;
    uint32_t cidx = idx >> HT_CHUNK_BITS;
    if (cidx >= atomic_load_explicit(&t->n_chunks, memory_order_acquire)) return false;
    HandleSlot *chunk = atomic_load_explicit(&t->chunks[cidx], memory_order_acquire);
    if (!chunk) return false;
    HandleSlot *s = &chunk[idx & (HT_CHUNK_SIZE - 1u)];
    uint32_t g1 = atomic_load_explicit(&s->gen, memory_order_acquire);
    if (g1 != gen) return false;
    uint32_t ty = atomic_load_explicit(&s->type, memory_order_relaxed);
    uint64_t vk = atomic_load_explicit(&s->vk_handle, memory_order_relaxed);
    void    *ax = atomic_load_explicit(&s->aux, memory_order_relaxed);
    atomic_thread_fence(memory_order_acquire);
    uint32_t g2 = atomic_load_explicit(&s->gen, memory_order_relaxed);
    if (g2 != gen || ty == HT_FREE ||
        (expect_type != HT_FREE && ty != (uint32_t)expect_type)) {
        return false;
    }
    if (out_vk) *out_vk = vk;
    if (out_aux) *out_aux = ax;
    return true;
}

static bool ht_remove(HandleTable *t, uint64_t id, HandleType expect_type,
                      uint64_t *out_vk, void **out_aux) {
    if (id == 0) return false;
    uint32_t idx = (uint32_t)(id & 0xFFFFFFFFu);
    uint32_t gen = (uint32_t)(id >> 32);
    if (idx == 0 || (gen & 1u) == 0u) return false;
    uint32_t cidx = idx >> HT_CHUNK_BITS;
    pthread_mutex_lock(&t->write_lock);
    uint32_t nc = atomic_load_explicit(&t->n_chunks, memory_order_relaxed);
    if (cidx >= nc) {
        pthread_mutex_unlock(&t->write_lock);
        return false;
    }
    HandleSlot *chunk = atomic_load_explicit(&t->chunks[cidx], memory_order_relaxed);
    HandleSlot *s = &chunk[idx & (HT_CHUNK_SIZE - 1u)];
    uint32_t cur_gen = atomic_load_explicit(&s->gen, memory_order_relaxed);
    uint32_t cur_ty = atomic_load_explicit(&s->type, memory_order_relaxed);
    if (cur_gen != gen || cur_ty == HT_FREE ||
        (expect_type != HT_FREE && cur_ty != (uint32_t)expect_type)) {
        pthread_mutex_unlock(&t->write_lock);
        return false;
    }
    if (out_vk) *out_vk = atomic_load_explicit(&s->vk_handle, memory_order_relaxed);
    if (out_aux) *out_aux = atomic_load_explicit(&s->aux, memory_order_relaxed);
    /* Invalidate with EVEN generation first so concurrent lock-free readers reject immediately. */
    uint32_t next_even = (cur_gen + 1u) & ~1u;
    atomic_store_explicit(&s->gen, next_even, memory_order_release);
    atomic_store_explicit(&s->type, HT_FREE, memory_order_relaxed);
    atomic_store_explicit(&s->vk_handle, 0ull, memory_order_relaxed);
    atomic_store_explicit(&s->aux, NULL, memory_order_relaxed);
    s->next_free = t->free_head;
    t->free_head = idx;
    pthread_mutex_unlock(&t->write_lock);
    return true;
}

static inline uint64_t ht_vk(HandleTable *t, uint64_t id, HandleType expect) {
    uint64_t v = 0;
    return ht_get(t, id, expect, &v, NULL) ? v : 0;
}

/* ---------- Host Vulkan Object Metadata Structs ---------- */

typedef struct HostInstance HostInstance;
typedef struct HostPhysDev  HostPhysDev;
typedef struct HostDevice   HostDevice;
typedef struct HostSession  HostSession;

struct HostInstance {
    VkInstance vk_inst;
    PFN_vkDestroyInstance                          vkDestroyInstance;
    PFN_vkEnumeratePhysicalDevices                 vkEnumeratePhysicalDevices;
    PFN_vkGetPhysicalDeviceProperties              vkGetPhysicalDeviceProperties;
    PFN_vkGetPhysicalDeviceProperties2             vkGetPhysicalDeviceProperties2;
    PFN_vkGetPhysicalDeviceFeatures                vkGetPhysicalDeviceFeatures;
    PFN_vkGetPhysicalDeviceFeatures2               vkGetPhysicalDeviceFeatures2;
    PFN_vkGetPhysicalDeviceFormatProperties        vkGetPhysicalDeviceFormatProperties;
    PFN_vkGetPhysicalDeviceFormatProperties2       vkGetPhysicalDeviceFormatProperties2;
    PFN_vkGetPhysicalDeviceImageFormatProperties   vkGetPhysicalDeviceImageFormatProperties;
    PFN_vkGetPhysicalDeviceImageFormatProperties2  vkGetPhysicalDeviceImageFormatProperties2;
    PFN_vkGetPhysicalDeviceExternalBufferProperties vkGetPhysicalDeviceExternalBufferProperties;
    PFN_vkGetPhysicalDeviceQueueFamilyProperties   vkGetPhysicalDeviceQueueFamilyProperties;
    PFN_vkGetPhysicalDeviceMemoryProperties        vkGetPhysicalDeviceMemoryProperties;
    PFN_vkEnumerateDeviceExtensionProperties       vkEnumerateDeviceExtensionProperties;
    PFN_vkCreateDevice                             vkCreateDevice;
    PFN_vkGetDeviceProcAddr                        vkGetDeviceProcAddr;
};

struct HostPhysDev {
    VkPhysicalDevice                 vk_pd;
    HostInstance                    *inst;
    VkPhysicalDeviceProperties       host_props;
    VkPhysicalDeviceFeatures         host_features;
    VkPhysicalDeviceMemoryProperties host_mem_props;
    VkPhysicalDeviceMemoryProperties guest_mem_props;
    bool                             has_synth_dev_local;
    uint32_t                         synth_host_mtype;
    VkExtensionProperties           *host_exts;
    uint32_t                         host_ext_count;
    bool                             host_has_bc;
    bool                             host_has_clip;
    bool                             host_has_cull;
    bool                             host_has_fill_nonsolid;
    bool                             host_has_dual_src;
    bool                             host_has_depth_bounds;
    bool                             host_has_logic_op;
    bool                             host_has_wide_lines;
    bool                             host_has_multi_vp;
    bool                             host_has_aniso;
    float                            host_max_aniso;
    bool                             has_ahb_ext;
    bool                             host_native_opaque_fd;
    uint64_t                         rgba_mods[64];
    uint32_t                         n_rgba_mods;
};

typedef struct SubmitSummary {
    uint64_t submit_idx;
    uint32_t draws;
    uint32_t dispatches;
    uint32_t render_passes;
    uint32_t copy_imgs;
    uint32_t bcn_afbc;
    uint32_t bcn_direct;
    uint32_t bcn_3d;
    uint32_t bcn_fmt_mask;
    uint32_t max_bcn_w;
    uint32_t max_bcn_h;
    uint32_t replay_us;
} SubmitSummary;

struct HostDevice {
    VkDevice         vk_dev;
    HostPhysDev     *pd;
    LunetBcnContext *bcn_ctx;
    bool             has_ahb_ext;
    bool             has_dmabuf_ext;
    bool             has_ext_mem_fd;
    bool             use_ahb_opaque_fd;
    bool             has_drm_mod_ext;
    bool             has_ext_fence_fd;
    bool             has_ext_sem_fd;
    uint32_t         graphics_qfam;
    VkQueue          internal_queue;
    pthread_mutex_t  internal_q_lock;
    /* Serializes BCn recording/GC/submission and wait-idle GC (order: bcn_submit_lock -> internal_q_lock -> bcn_ctx->lock). */
    pthread_mutex_t  bcn_submit_lock;

    /* Host-side FIFO stream sequence barrier: lets OP_WAIT_FOR_FENCES / OP_ACQUIRE_NEXT_IMAGE
     * wait in-process (<1 us) for preceding OP_QUEUE_SUBMIT / OP_RESET_FENCES packets on
     * dev->stream_sock without an extra client->host OP_PING round-trip. */
    _Atomic uint64_t stream_done_seq;
    _Atomic uint32_t stream_seq_waiters;
    _Atomic uint32_t closing;
    pthread_mutex_t  stream_seq_mu;
    pthread_cond_t   stream_seq_cv;

    /* Persistent on-disk Vendor VkPipelineCache (eliminates cold Mali pipeline compile stutters) */
    VkPipelineCache  disk_cache;
    char             disk_cache_path[512];
    pthread_mutex_t  disk_cache_lock;
    size_t           disk_cache_saved_size;
    uint64_t         disk_cache_last_save_ms;
    _Atomic uint32_t pipelines_since_save;

    /* Device dispatch table */
    PFN_vkDestroyDevice                       vkDestroyDevice;
    PFN_vkGetDeviceQueue                      vkGetDeviceQueue;
    PFN_vkGetDeviceQueue2                     vkGetDeviceQueue2;
    PFN_vkQueueSubmit                         vkQueueSubmit;
    PFN_vkQueueWaitIdle                       vkQueueWaitIdle;
    PFN_vkDeviceWaitIdle                      vkDeviceWaitIdle;
    PFN_vkCreateFence                         vkCreateFence;
    PFN_vkDestroyFence                        vkDestroyFence;
    PFN_vkResetFences                         vkResetFences;
    PFN_vkGetFenceStatus                      vkGetFenceStatus;
    PFN_vkWaitForFences                       vkWaitForFences;
    PFN_vkGetFenceFdKHR                       vkGetFenceFdKHR;
    PFN_vkCreateSemaphore                     vkCreateSemaphore;
    PFN_vkDestroySemaphore                    vkDestroySemaphore;
    PFN_vkGetSemaphoreCounterValue            vkGetSemaphoreCounterValue;
    PFN_vkWaitSemaphores                      vkWaitSemaphores;
    PFN_vkSignalSemaphore                     vkSignalSemaphore;
    PFN_vkImportSemaphoreFdKHR                vkImportSemaphoreFdKHR;
    PFN_vkCreateEvent                         vkCreateEvent;
    PFN_vkDestroyEvent                        vkDestroyEvent;
    PFN_vkGetEventStatus                      vkGetEventStatus;
    PFN_vkSetEvent                            vkSetEvent;
    PFN_vkResetEvent                          vkResetEvent;
    PFN_vkAllocateMemory                      vkAllocateMemory;
    PFN_vkFreeMemory                          vkFreeMemory;
    PFN_vkMapMemory                           vkMapMemory;
    PFN_vkUnmapMemory                         vkUnmapMemory;
    PFN_vkFlushMappedMemoryRanges             vkFlushMappedMemoryRanges;
    PFN_vkInvalidateMappedMemoryRanges        vkInvalidateMappedMemoryRanges;
    PFN_vkGetDeviceMemoryCommitment           vkGetDeviceMemoryCommitment;
    PFN_vkGetMemoryFdKHR                      vkGetMemoryFdKHR;
    PFN_vkGetAndroidHardwareBufferPropertiesANDROID vkGetAhbProps;
    PFN_vkGetMemoryAndroidHardwareBufferANDROID vkGetMemoryAhb;
    _Atomic uint32_t                          coherent_ahb_allocs;
    _Atomic uint32_t                          blob_ahb_allocs;
    _Atomic uint32_t                          shadow_memfd_allocs;
    _Atomic uint64_t                          prof_submits;
    _Atomic uint64_t                          prof_submit_replay_us;
    _Atomic uint64_t                          prof_submit_vk_us;
    _Atomic uint64_t                          prof_presents;
    _Atomic uint64_t                          prof_present_us;
    _Atomic uint64_t                          prof_acquires;
    _Atomic uint64_t                          prof_acquire_us;
    _Atomic uint64_t                          prof_wait_fences;
    _Atomic uint64_t                          prof_wait_fences_us;
    _Atomic uint64_t                          prof_get_fence;
    _Atomic uint64_t                          prof_desc_upd;
    _Atomic uint64_t                          prof_desc_alloc;
    _Atomic uint64_t                          prof_query_results;
    _Atomic uint64_t                          prof_bcn_afbc;
    _Atomic uint64_t                          prof_bcn_direct;
    _Atomic uint64_t                          prof_stats_logged;
    _Atomic uint64_t                          prof_bcn_gc_runs;
    _Atomic uint32_t                          err_log_count;
    _Atomic uint64_t                          live_dl_bytes;
    _Atomic uint64_t                          live_hv_bytes;
    _Atomic uint64_t                          alloc_total_bytes;
    _Atomic uint64_t                          free_total_bytes;
    _Atomic uint32_t                          live_mem_count;
    _Atomic uint32_t                          live_img_count;
    _Atomic uint32_t                          live_bc_img_count;
    _Atomic uint32_t                          bc_img_1k;
    _Atomic uint32_t                          bc_img_2k;
    _Atomic uint32_t                          bc_img_4k;
    _Atomic uint32_t                          bc_img_capped;
    _Atomic uint32_t                          live_pipe_count;
    _Atomic uint64_t                          next_mem_log_bytes;
    uint32_t                                  bcn_max_dim;
    SubmitSummary                             recent_submits[4];
    uint32_t                                  recent_submit_pos;
    PFN_vkCreateBuffer                        vkCreateBuffer;
    PFN_vkDestroyBuffer                       vkDestroyBuffer;
    PFN_vkGetBufferMemoryRequirements         vkGetBufferMemoryRequirements;
    PFN_vkGetBufferMemoryRequirements2        vkGetBufferMemoryRequirements2;
    PFN_vkBindBufferMemory                    vkBindBufferMemory;
    PFN_vkBindBufferMemory2                   vkBindBufferMemory2;
    PFN_vkGetBufferDeviceAddress              vkGetBufferDeviceAddress;
    PFN_vkCreateBufferView                    vkCreateBufferView;
    PFN_vkDestroyBufferView                   vkDestroyBufferView;
    PFN_vkCreateImage                         vkCreateImage;
    PFN_vkDestroyImage                        vkDestroyImage;
    PFN_vkGetImageMemoryRequirements          vkGetImageMemoryRequirements;
    PFN_vkGetImageMemoryRequirements2         vkGetImageMemoryRequirements2;
    PFN_vkGetImageSubresourceLayout           vkGetImageSubresourceLayout;
    PFN_vkBindImageMemory                     vkBindImageMemory;
    PFN_vkBindImageMemory2                    vkBindImageMemory2;
    PFN_vkCreateImageView                     vkCreateImageView;
    PFN_vkDestroyImageView                    vkDestroyImageView;
    PFN_vkCreateSampler                       vkCreateSampler;
    PFN_vkDestroySampler                      vkDestroySampler;
    PFN_vkCreateShaderModule                  vkCreateShaderModule;
    PFN_vkDestroyShaderModule                 vkDestroyShaderModule;
    PFN_vkCreatePipelineCache                 vkCreatePipelineCache;
    PFN_vkDestroyPipelineCache                vkDestroyPipelineCache;
    PFN_vkGetPipelineCacheData                vkGetPipelineCacheData;
    PFN_vkMergePipelineCaches                 vkMergePipelineCaches;
    PFN_vkCreatePipelineLayout                vkCreatePipelineLayout;
    PFN_vkDestroyPipelineLayout               vkDestroyPipelineLayout;
    PFN_vkCreateGraphicsPipelines             vkCreateGraphicsPipelines;
    PFN_vkCreateComputePipelines              vkCreateComputePipelines;
    PFN_vkDestroyPipeline                     vkDestroyPipeline;
    PFN_vkCreateDescriptorSetLayout           vkCreateDescriptorSetLayout;
    PFN_vkDestroyDescriptorSetLayout          vkDestroyDescriptorSetLayout;
    PFN_vkCreateDescriptorPool                vkCreateDescriptorPool;
    PFN_vkDestroyDescriptorPool               vkDestroyDescriptorPool;
    PFN_vkResetDescriptorPool                 vkResetDescriptorPool;
    PFN_vkAllocateDescriptorSets              vkAllocateDescriptorSets;
    PFN_vkFreeDescriptorSets                  vkFreeDescriptorSets;
    PFN_vkUpdateDescriptorSets                vkUpdateDescriptorSets;
    PFN_vkCreateRenderPass                    vkCreateRenderPass;
    PFN_vkCreateRenderPass2                   vkCreateRenderPass2;
    PFN_vkDestroyRenderPass                   vkDestroyRenderPass;
    PFN_vkCreateFramebuffer                   vkCreateFramebuffer;
    PFN_vkDestroyFramebuffer                  vkDestroyFramebuffer;
    PFN_vkCreateQueryPool                     vkCreateQueryPool;
    PFN_vkDestroyQueryPool                    vkDestroyQueryPool;
    PFN_vkGetQueryPoolResults                 vkGetQueryPoolResults;
    PFN_vkResetQueryPool                      vkResetQueryPool;
    PFN_vkCreateCommandPool                   vkCreateCommandPool;
    PFN_vkDestroyCommandPool                  vkDestroyCommandPool;
    PFN_vkResetCommandPool                    vkResetCommandPool;
    PFN_vkTrimCommandPool                     vkTrimCommandPool;
    PFN_vkAllocateCommandBuffers              vkAllocateCommandBuffers;
    PFN_vkFreeCommandBuffers                  vkFreeCommandBuffers;
    PFN_vkBeginCommandBuffer                  vkBeginCommandBuffer;
    PFN_vkEndCommandBuffer                    vkEndCommandBuffer;
    PFN_vkResetCommandBuffer                  vkResetCommandBuffer;
    PFN_vkCmdBindPipeline                     vkCmdBindPipeline;
    PFN_vkCmdSetViewport                      vkCmdSetViewport;
    PFN_vkCmdSetScissor                       vkCmdSetScissor;
    PFN_vkCmdSetLineWidth                     vkCmdSetLineWidth;
    PFN_vkCmdSetDepthBias                     vkCmdSetDepthBias;
    PFN_vkCmdSetBlendConstants                vkCmdSetBlendConstants;
    PFN_vkCmdSetDepthBounds                   vkCmdSetDepthBounds;
    PFN_vkCmdSetStencilCompareMask            vkCmdSetStencilCompareMask;
    PFN_vkCmdSetStencilWriteMask              vkCmdSetStencilWriteMask;
    PFN_vkCmdSetStencilReference              vkCmdSetStencilReference;
    PFN_vkCmdBindDescriptorSets               vkCmdBindDescriptorSets;
    PFN_vkCmdBindIndexBuffer                  vkCmdBindIndexBuffer;
    PFN_vkCmdBindVertexBuffers                vkCmdBindVertexBuffers;
    PFN_vkCmdDraw                             vkCmdDraw;
    PFN_vkCmdDrawIndexed                      vkCmdDrawIndexed;
    PFN_vkCmdDrawIndirect                     vkCmdDrawIndirect;
    PFN_vkCmdDrawIndexedIndirect              vkCmdDrawIndexedIndirect;
    PFN_vkCmdDrawIndirectCount                vkCmdDrawIndirectCount;
    PFN_vkCmdDrawIndexedIndirectCount         vkCmdDrawIndexedIndirectCount;
    PFN_vkCmdDispatch                         vkCmdDispatch;
    PFN_vkCmdDispatchIndirect                 vkCmdDispatchIndirect;
    PFN_vkCmdCopyBuffer                       vkCmdCopyBuffer;
    PFN_vkCmdCopyImage                        vkCmdCopyImage;
    PFN_vkCmdBlitImage                        vkCmdBlitImage;
    PFN_vkCmdCopyBufferToImage                vkCmdCopyBufferToImage;
    PFN_vkCmdCopyImageToBuffer                vkCmdCopyImageToBuffer;
    PFN_vkCmdUpdateBuffer                     vkCmdUpdateBuffer;
    PFN_vkCmdFillBuffer                       vkCmdFillBuffer;
    PFN_vkCmdClearColorImage                  vkCmdClearColorImage;
    PFN_vkCmdClearDepthStencilImage           vkCmdClearDepthStencilImage;
    PFN_vkCmdClearAttachments                 vkCmdClearAttachments;
    PFN_vkCmdResolveImage                     vkCmdResolveImage;
    PFN_vkCmdSetEvent                         vkCmdSetEvent;
    PFN_vkCmdResetEvent                       vkCmdResetEvent;
    PFN_vkCmdWaitEvents                       vkCmdWaitEvents;
    PFN_vkCmdPipelineBarrier                  vkCmdPipelineBarrier;
    PFN_vkCmdBeginQuery                       vkCmdBeginQuery;
    PFN_vkCmdEndQuery                         vkCmdEndQuery;
    PFN_vkCmdResetQueryPool                   vkCmdResetQueryPool;
    PFN_vkCmdWriteTimestamp                   vkCmdWriteTimestamp;
    PFN_vkCmdCopyQueryPoolResults             vkCmdCopyQueryPoolResults;
    PFN_vkCmdPushConstants                    vkCmdPushConstants;
    PFN_vkCmdBeginRenderPass                  vkCmdBeginRenderPass;
    PFN_vkCmdBeginRenderPass2                 vkCmdBeginRenderPass2;
    PFN_vkCmdNextSubpass                      vkCmdNextSubpass;
    PFN_vkCmdNextSubpass2                     vkCmdNextSubpass2;
    PFN_vkCmdEndRenderPass                    vkCmdEndRenderPass;
    PFN_vkCmdEndRenderPass2                   vkCmdEndRenderPass2;
    PFN_vkCmdExecuteCommands                  vkCmdExecuteCommands;
    PFN_vkCmdBindTransformFeedbackBuffersEXT  vkCmdBindTransformFeedbackBuffersEXT;
    PFN_vkCmdBeginTransformFeedbackEXT        vkCmdBeginTransformFeedbackEXT;
    PFN_vkCmdEndTransformFeedbackEXT          vkCmdEndTransformFeedbackEXT;
    PFN_vkCmdBeginQueryIndexedEXT             vkCmdBeginQueryIndexedEXT;
    PFN_vkCmdEndQueryIndexedEXT               vkCmdEndQueryIndexedEXT;
    PFN_vkCmdDrawIndirectByteCountEXT         vkCmdDrawIndirectByteCountEXT;
};

typedef struct {
    uint32_t         kind;
    AHardwareBuffer *ahb;
    int              shadow_fd;
    void            *shadow_map;
    void            *vk_map;
    VkDeviceSize     size;
    VkDeviceSize     map_size;
    bool             is_coherent;
    bool             is_host_vis;
    bool             ext_exportable_ahb;
    VkDeviceMemory   vk_mem;
    HostDevice      *hdev;
} HostMemory;

/* Global AHB-backed OPAQUE_FD registry for Android Vulkan drivers (e.g. Arm Mali) that
 * do not support OPAQUE_FD_BIT on TILING_OPTIMAL images or return fd=-1 from vkGetMemoryFdKHR.
 * Each exported OPAQUE_FD is the write-end of an O_CLOEXEC pipe; its (st_dev, st_ino) uniquely
 * identifies the backing AHardwareBuffer across dup()/SCM_RIGHTS/Wine processes, and POLLHUP on
 * watch_fd automatically reaps the registry ref once all guest copies of the FD are closed. */
#define EXT_AHB_MAX_ENTRIES 1024u

typedef struct {
    bool             in_use;
    dev_t            dev;
    ino_t            ino;
    int              watch_fd;
    AHardwareBuffer *ahb;
    VkDeviceSize     size;
} ExtAhbEntry;

static pthread_mutex_t g_ext_ahb_lock = PTHREAD_MUTEX_INITIALIZER;
static ExtAhbEntry     g_ext_ahb_table[EXT_AHB_MAX_ENTRIES];

static void ext_ahb_reap_locked(void) {
    for (uint32_t i = 0; i < EXT_AHB_MAX_ENTRIES; i++) {
        if (!g_ext_ahb_table[i].in_use) continue;
        struct pollfd p = { .fd = g_ext_ahb_table[i].watch_fd, .events = POLLHUP };
        if (poll(&p, 1, 0) > 0 && (p.revents & (POLLHUP | POLLERR | POLLNVAL))) {
            close(g_ext_ahb_table[i].watch_fd);
            if (g_ext_ahb_table[i].ahb) AHardwareBuffer_release(g_ext_ahb_table[i].ahb);
            memset(&g_ext_ahb_table[i], 0, sizeof(g_ext_ahb_table[i]));
            g_ext_ahb_table[i].watch_fd = -1;
        }
    }
}

static int ext_ahb_export_fd(AHardwareBuffer *ahb, VkDeviceSize size) {
    if (!ahb) return -1;
    int pfd[2] = { -1, -1 };
    if (pipe2(pfd, O_CLOEXEC) != 0) return -1;
    struct stat st;
    if (fstat(pfd[1], &st) != 0) {
        close(pfd[0]);
        close(pfd[1]);
        return -1;
    }
    pthread_mutex_lock(&g_ext_ahb_lock);
    ext_ahb_reap_locked();
    int slot = -1;
    for (uint32_t i = 0; i < EXT_AHB_MAX_ENTRIES; i++) {
        if (!g_ext_ahb_table[i].in_use) { slot = (int)i; break; }
    }
    if (slot < 0) {
        pthread_mutex_unlock(&g_ext_ahb_lock);
        close(pfd[0]);
        close(pfd[1]);
        return -1;
    }
    AHardwareBuffer_acquire(ahb);
    g_ext_ahb_table[slot].in_use = true;
    g_ext_ahb_table[slot].dev = st.st_dev;
    g_ext_ahb_table[slot].ino = st.st_ino;
    g_ext_ahb_table[slot].watch_fd = pfd[0];
    g_ext_ahb_table[slot].ahb = ahb;
    g_ext_ahb_table[slot].size = size;
    pthread_mutex_unlock(&g_ext_ahb_lock);
    return pfd[1];
}

static AHardwareBuffer *ext_ahb_lookup_fd(int fd, VkDeviceSize *out_size) {
    if (fd < 0) return NULL;
    struct stat st;
    if (fstat(fd, &st) != 0) return NULL;
    pthread_mutex_lock(&g_ext_ahb_lock);
    ext_ahb_reap_locked();
    AHardwareBuffer *found = NULL;
    for (uint32_t i = 0; i < EXT_AHB_MAX_ENTRIES; i++) {
        if (g_ext_ahb_table[i].in_use &&
            g_ext_ahb_table[i].dev == st.st_dev &&
            g_ext_ahb_table[i].ino == st.st_ino) {
            found = g_ext_ahb_table[i].ahb;
            if (found) AHardwareBuffer_acquire(found);
            if (out_size) *out_size = g_ext_ahb_table[i].size;
            break;
        }
    }
    pthread_mutex_unlock(&g_ext_ahb_lock);
    return found;
}

static uint32_t pick_ahb_mtype(const HostPhysDev *pd, uint32_t ahb_type_bits, uint32_t preferred_host_mtype) {
    if (ahb_type_bits == 0u) return UINT32_MAX;
    if (preferred_host_mtype < pd->host_mem_props.memoryTypeCount &&
        (ahb_type_bits & (1u << preferred_host_mtype))) {
        return preferred_host_mtype;
    }
    for (uint32_t m = 0; m < pd->host_mem_props.memoryTypeCount; m++) {
        if ((ahb_type_bits & (1u << m)) &&
            (pd->host_mem_props.memoryTypes[m].propertyFlags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)) {
            return m;
        }
    }
    for (uint32_t m = 0; m < pd->host_mem_props.memoryTypeCount; m++) {
        if (ahb_type_bits & (1u << m)) return m;
    }
    return UINT32_MAX;
}

typedef struct {
    VkDeviceSize       size;
    VkBufferUsageFlags usage;
} HostBuffer;

typedef struct {
    pthread_mutex_t lock;
    uint64_t       *child_ids;
    uint32_t        count;
    uint32_t        cap;
} HostPoolTrack;

static HostPoolTrack *pool_track_create(void) {
    HostPoolTrack *pt = (HostPoolTrack *)calloc(1, sizeof(*pt));
    if (pt) pthread_mutex_init(&pt->lock, NULL);
    return pt;
}

static void pool_track_add(HostPoolTrack *pt, uint64_t id) {
    if (!pt || id == 0) return;
    pthread_mutex_lock(&pt->lock);
    if (pt->count == pt->cap) {
        uint32_t ncap = pt->cap ? pt->cap * 2u : 64u;
        uint64_t *nids = (uint64_t *)realloc(pt->child_ids, (size_t)ncap * sizeof(uint64_t));
        if (nids) {
            pt->child_ids = nids;
            pt->cap = ncap;
        }
    }
    if (pt->count < pt->cap) pt->child_ids[pt->count++] = id;
    pthread_mutex_unlock(&pt->lock);
}

static void pool_track_add_batch(HostPoolTrack *pt, const uint64_t *ids, uint32_t n) {
    if (!pt || !ids || n == 0u) return;
    pthread_mutex_lock(&pt->lock);
    if (pt->count + n > pt->cap) {
        uint32_t ncap = pt->cap ? pt->cap : 64u;
        while (ncap < pt->count + n) ncap *= 2u;
        uint64_t *nids = (uint64_t *)realloc(pt->child_ids, (size_t)ncap * sizeof(uint64_t));
        if (nids) {
            pt->child_ids = nids;
            pt->cap = ncap;
        }
    }
    for (uint32_t i = 0; i < n && pt->count < pt->cap; i++) {
        if (ids[i] != 0ull) pt->child_ids[pt->count++] = ids[i];
    }
    pthread_mutex_unlock(&pt->lock);
}

static void pool_track_reclaim_all(HandleTable *ht, HostPoolTrack *pt, HandleType child_type) {
    if (!pt) return;
    pthread_mutex_lock(&pt->lock);
    for (uint32_t i = 0; i < pt->count; i++) {
        ht_remove(ht, pt->child_ids[i], child_type, NULL, NULL);
    }
    pt->count = 0;
    pthread_mutex_unlock(&pt->lock);
}

static void pool_track_destroy(HandleTable *ht, HostPoolTrack *pt, HandleType child_type) {
    if (!pt) return;
    if (ht) pool_track_reclaim_all(ht, pt, child_type);
    pthread_mutex_destroy(&pt->lock);
    free(pt->child_ids);
    free(pt);
}

typedef struct {
    bool              is_bc;
    bool              bcn_use_staging;
    VkFormat          orig_bc_format;
    VkImageUsageFlags orig_usage;
    VkExtent3D        extent;
    uint32_t          mip_levels;
    uint32_t          mip_drop;
    uint32_t          array_layers;
    VkImageTiling     tiling;
    bool              is_swapchain_img;
} HostImage;

typedef struct {
    HostDevice     *hdev;
    LunetHexpClient *hexp;
    bool            headless;
    bool            use_blit_fallback;
    LunetHexpCopy   blit_reason;
    uint32_t        width;
    uint32_t        height;
    uint32_t        image_count;
    uint32_t        next_headless_idx;
    uint32_t        buffer_ids[LUNET_HEXP_MAX_BUFS];
    VkImage         export_imgs[LUNET_HEXP_MAX_BUFS];
    VkDeviceMemory  export_mems[LUNET_HEXP_MAX_BUFS];
    VkImage         render_imgs[LUNET_HEXP_MAX_BUFS];
    VkDeviceMemory  render_mems[LUNET_HEXP_MAX_BUFS];
    uint64_t        guest_img_ids[LUNET_HEXP_MAX_BUFS];
    VkFence         present_fences[LUNET_HEXP_MAX_BUFS];
    VkCommandPool   blit_pool;
    VkCommandBuffer blit_cmds[LUNET_HEXP_MAX_BUFS];
    VkSemaphore     acquire_sems[LUNET_HEXP_MAX_BUFS];
} HostSwapchain;

struct HostSession {
    uint64_t     session_id;
    uint32_t     pid;
    uint32_t     conn_count;
    HandleTable  ht;
    HostSession *next;
};

static pthread_mutex_t g_sessions_lock = PTHREAD_MUTEX_INITIALIZER;
static HostSession    *g_sessions = NULL;

static HostSession *session_acquire(uint64_t sid, uint32_t pid) {
    pthread_mutex_lock(&g_sessions_lock);
    for (HostSession *s = g_sessions; s; s = s->next) {
        if (s->session_id == sid) {
            s->conn_count++;
            pthread_mutex_unlock(&g_sessions_lock);
            return s;
        }
    }
    HostSession *s = (HostSession *)calloc(1, sizeof(*s));
    if (s) {
        s->session_id = sid;
        s->pid = pid;
        s->conn_count = 1;
        ht_init(&s->ht);
        s->next = g_sessions;
        g_sessions = s;
    }
    pthread_mutex_unlock(&g_sessions_lock);
    return s;
}

static void destroy_host_swapchain(HostSession *sess, HostSwapchain *sw);
static void destroy_host_device(HostDevice *hdev);

static void session_cleanup_all(HostSession *s) {
    uint32_t nc = atomic_load_explicit(&s->ht.n_chunks, memory_order_relaxed);
    /* First clean swapchains, memories, devices, then instances & physdevs */
    for (uint32_t c = 0; c < nc; c++) {
        HandleSlot *chunk = atomic_load_explicit(&s->ht.chunks[c], memory_order_relaxed);
        if (!chunk) continue;
        for (uint32_t i = 0; i < HT_CHUNK_SIZE; i++) {
            HandleSlot *sl = &chunk[i];
            uint32_t ty = atomic_load_explicit(&sl->type, memory_order_relaxed);
            void *ax = atomic_load_explicit(&sl->aux, memory_order_relaxed);
            if (ty == HT_SWAPCHAIN && ax) {
                destroy_host_swapchain(s, (HostSwapchain *)ax);
                atomic_store_explicit(&sl->type, HT_FREE, memory_order_relaxed);
                atomic_store_explicit(&sl->aux, NULL, memory_order_relaxed);
            }
        }
    }
    for (uint32_t c = 0; c < nc; c++) {
        HandleSlot *chunk = atomic_load_explicit(&s->ht.chunks[c], memory_order_relaxed);
        if (!chunk) continue;
        for (uint32_t i = 0; i < HT_CHUNK_SIZE; i++) {
            HandleSlot *sl = &chunk[i];
            uint32_t ty = atomic_load_explicit(&sl->type, memory_order_relaxed);
            void *ax = atomic_load_explicit(&sl->aux, memory_order_relaxed);
            if (ty == HT_MEMORY && ax) {
                HostMemory *hm = (HostMemory *)ax;
                if (hm->shadow_map) munmap(hm->shadow_map, (size_t)hm->map_size);
                if (hm->shadow_fd >= 0) close(hm->shadow_fd);
                if (hm->ahb) AHardwareBuffer_release(hm->ahb);
                free(hm);
                atomic_store_explicit(&sl->aux, NULL, memory_order_relaxed);
            } else if ((ty == HT_BUFFER || ty == HT_IMAGE) && ax) {
                free(ax);
                atomic_store_explicit(&sl->aux, NULL, memory_order_relaxed);
            } else if ((ty == HT_DESC_POOL || ty == HT_CMD_POOL) && ax) {
                pool_track_destroy(NULL, (HostPoolTrack *)ax, HT_FREE);
                atomic_store_explicit(&sl->aux, NULL, memory_order_relaxed);
            }
        }
    }
    for (uint32_t c = 0; c < nc; c++) {
        HandleSlot *chunk = atomic_load_explicit(&s->ht.chunks[c], memory_order_relaxed);
        if (!chunk) continue;
        for (uint32_t i = 0; i < HT_CHUNK_SIZE; i++) {
            HandleSlot *sl = &chunk[i];
            uint32_t ty = atomic_load_explicit(&sl->type, memory_order_relaxed);
            void *ax = atomic_load_explicit(&sl->aux, memory_order_relaxed);
            if (ty == HT_DEVICE && ax) {
                destroy_host_device((HostDevice *)ax);
                atomic_store_explicit(&sl->type, HT_FREE, memory_order_relaxed);
                atomic_store_explicit(&sl->aux, NULL, memory_order_relaxed);
            }
        }
    }
    for (uint32_t c = 0; c < nc; c++) {
        HandleSlot *chunk = atomic_load_explicit(&s->ht.chunks[c], memory_order_relaxed);
        if (!chunk) continue;
        for (uint32_t i = 0; i < HT_CHUNK_SIZE; i++) {
            HandleSlot *sl = &chunk[i];
            uint32_t ty = atomic_load_explicit(&sl->type, memory_order_relaxed);
            void *ax = atomic_load_explicit(&sl->aux, memory_order_relaxed);
            if (ty == HT_PHYSDEV && ax) {
                HostPhysDev *pd = (HostPhysDev *)ax;
                free(pd->host_exts);
                free(pd);
                atomic_store_explicit(&sl->type, HT_FREE, memory_order_relaxed);
                atomic_store_explicit(&sl->aux, NULL, memory_order_relaxed);
            }
        }
    }
    for (uint32_t c = 0; c < nc; c++) {
        HandleSlot *chunk = atomic_load_explicit(&s->ht.chunks[c], memory_order_relaxed);
        if (!chunk) continue;
        for (uint32_t i = 0; i < HT_CHUNK_SIZE; i++) {
            HandleSlot *sl = &chunk[i];
            uint32_t ty = atomic_load_explicit(&sl->type, memory_order_relaxed);
            void *ax = atomic_load_explicit(&sl->aux, memory_order_relaxed);
            if (ty == HT_INSTANCE && ax) {
                HostInstance *hi = (HostInstance *)ax;
                if (hi->vkDestroyInstance && hi->vk_inst) hi->vkDestroyInstance(hi->vk_inst, NULL);
                free(hi);
                atomic_store_explicit(&sl->type, HT_FREE, memory_order_relaxed);
                atomic_store_explicit(&sl->aux, NULL, memory_order_relaxed);
            }
        }
    }
}

static void session_release(HostSession *s) {
    if (!s) return;
    bool dead = false;
    pthread_mutex_lock(&g_sessions_lock);
    if (s->conn_count > 0) s->conn_count--;
    if (s->conn_count == 0) {
        HostSession **pp = &g_sessions;
        while (*pp && *pp != s) pp = &(*pp)->next;
        if (*pp == s) *pp = s->next;
        dead = true;
    }
    pthread_mutex_unlock(&g_sessions_lock);
    if (dead) {
        if (g_verbose) fprintf(stderr, "[vk-host] session %" PRIx64 " (pid=%u) closed, cleaning up\n", s->session_id, s->pid);
        session_cleanup_all(s);
        ht_destroy(&s->ht);
        free(s);
    }
}

/* ---------- pNext Struct Size Table (must match vk_bridge_client.c) ---------- */

static size_t physdev_ext_struct_size(VkStructureType st) {
    switch (st) {
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ID_PROPERTIES: return sizeof(VkPhysicalDeviceIDProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_PROPERTIES: return sizeof(VkPhysicalDeviceSubgroupProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MAINTENANCE_3_PROPERTIES: return sizeof(VkPhysicalDeviceMaintenance3Properties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_POINT_CLIPPING_PROPERTIES: return sizeof(VkPhysicalDevicePointClippingProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MULTIVIEW_PROPERTIES: return sizeof(VkPhysicalDeviceMultiviewProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES: return sizeof(VkPhysicalDeviceDriverProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FLOAT_CONTROLS_PROPERTIES: return sizeof(VkPhysicalDeviceFloatControlsProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DEPTH_STENCIL_RESOLVE_PROPERTIES: return sizeof(VkPhysicalDeviceDepthStencilResolveProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TIMELINE_SEMAPHORE_PROPERTIES: return sizeof(VkPhysicalDeviceTimelineSemaphoreProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DESCRIPTOR_INDEXING_PROPERTIES: return sizeof(VkPhysicalDeviceDescriptorIndexingProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SAMPLER_FILTER_MINMAX_PROPERTIES: return sizeof(VkPhysicalDeviceSamplerFilterMinmaxProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TRANSFORM_FEEDBACK_PROPERTIES_EXT: return sizeof(VkPhysicalDeviceTransformFeedbackPropertiesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_CUSTOM_BORDER_COLOR_PROPERTIES_EXT: return sizeof(VkPhysicalDeviceCustomBorderColorPropertiesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROVOKING_VERTEX_PROPERTIES_EXT: return sizeof(VkPhysicalDeviceProvokingVertexPropertiesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_LINE_RASTERIZATION_PROPERTIES_EXT: return sizeof(VkPhysicalDeviceLineRasterizationPropertiesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_INLINE_UNIFORM_BLOCK_PROPERTIES: return sizeof(VkPhysicalDeviceInlineUniformBlockProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_PROPERTIES: return sizeof(VkPhysicalDeviceSubgroupSizeControlProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ROBUSTNESS_2_PROPERTIES_EXT: return sizeof(VkPhysicalDeviceRobustness2PropertiesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VERTEX_ATTRIBUTE_DIVISOR_PROPERTIES_EXT: return sizeof(VkPhysicalDeviceVertexAttributeDivisorPropertiesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_CONSERVATIVE_RASTERIZATION_PROPERTIES_EXT: return sizeof(VkPhysicalDeviceConservativeRasterizationPropertiesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PUSH_DESCRIPTOR_PROPERTIES_KHR: return sizeof(VkPhysicalDevicePushDescriptorPropertiesKHR);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_16BIT_STORAGE_FEATURES: return sizeof(VkPhysicalDevice16BitStorageFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_8BIT_STORAGE_FEATURES: return sizeof(VkPhysicalDevice8BitStorageFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_FLOAT16_INT8_FEATURES: return sizeof(VkPhysicalDeviceShaderFloat16Int8Features);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MULTIVIEW_FEATURES: return sizeof(VkPhysicalDeviceMultiviewFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VARIABLE_POINTERS_FEATURES: return sizeof(VkPhysicalDeviceVariablePointersFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SAMPLER_YCBCR_CONVERSION_FEATURES: return sizeof(VkPhysicalDeviceSamplerYcbcrConversionFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_DRAW_PARAMETERS_FEATURES: return sizeof(VkPhysicalDeviceShaderDrawParametersFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_UNIFORM_BUFFER_STANDARD_LAYOUT_FEATURES: return sizeof(VkPhysicalDeviceUniformBufferStandardLayoutFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SCALAR_BLOCK_LAYOUT_FEATURES: return sizeof(VkPhysicalDeviceScalarBlockLayoutFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TIMELINE_SEMAPHORE_FEATURES: return sizeof(VkPhysicalDeviceTimelineSemaphoreFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_BUFFER_DEVICE_ADDRESS_FEATURES: return sizeof(VkPhysicalDeviceBufferDeviceAddressFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DESCRIPTOR_INDEXING_FEATURES: return sizeof(VkPhysicalDeviceDescriptorIndexingFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGELESS_FRAMEBUFFER_FEATURES: return sizeof(VkPhysicalDeviceImagelessFramebufferFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SEPARATE_DEPTH_STENCIL_LAYOUTS_FEATURES: return sizeof(VkPhysicalDeviceSeparateDepthStencilLayoutsFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_HOST_QUERY_RESET_FEATURES: return sizeof(VkPhysicalDeviceHostQueryResetFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_MEMORY_MODEL_FEATURES: return sizeof(VkPhysicalDeviceVulkanMemoryModelFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_SUBGROUP_EXTENDED_TYPES_FEATURES: return sizeof(VkPhysicalDeviceShaderSubgroupExtendedTypesFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TRANSFORM_FEEDBACK_FEATURES_EXT: return sizeof(VkPhysicalDeviceTransformFeedbackFeaturesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_CUSTOM_BORDER_COLOR_FEATURES_EXT: return sizeof(VkPhysicalDeviceCustomBorderColorFeaturesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROVOKING_VERTEX_FEATURES_EXT: return sizeof(VkPhysicalDeviceProvokingVertexFeaturesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_4444_FORMATS_FEATURES_EXT: return sizeof(VkPhysicalDevice4444FormatsFeaturesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_INDEX_TYPE_UINT8_FEATURES_EXT: return sizeof(VkPhysicalDeviceIndexTypeUint8FeaturesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_LINE_RASTERIZATION_FEATURES_EXT: return sizeof(VkPhysicalDeviceLineRasterizationFeaturesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_INLINE_UNIFORM_BLOCK_FEATURES: return sizeof(VkPhysicalDeviceInlineUniformBlockFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_ROBUSTNESS_FEATURES: return sizeof(VkPhysicalDeviceImageRobustnessFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_FEATURES: return sizeof(VkPhysicalDeviceSubgroupSizeControlFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROTECTED_MEMORY_FEATURES: return sizeof(VkPhysicalDeviceProtectedMemoryFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ROBUSTNESS_2_FEATURES_EXT: return sizeof(VkPhysicalDeviceRobustness2FeaturesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VERTEX_ATTRIBUTE_DIVISOR_FEATURES_EXT: return sizeof(VkPhysicalDeviceVertexAttributeDivisorFeaturesEXT);
    default: return 0;
    }
}

static bool pd_has_ext(const HostPhysDev *pd, const char *name) {
    for (uint32_t i = 0; i < pd->host_ext_count; i++) {
        if (strcmp(pd->host_exts[i].extensionName, name) == 0) return true;
    }
    return false;
}

static uint32_t remap_mem_type_bits(const HostPhysDev *pd, uint32_t host_bits, bool allow_host_vis) {
    if (!pd->has_synth_dev_local) return host_bits;
    uint32_t out = 0;
    if (host_bits & (1u << pd->synth_host_mtype)) out |= 1u; /* Guest MTYPE 0: pure DEVICE_LOCAL */
    if (allow_host_vis) {
        out |= (host_bits << 1);
    } else {
        for (uint32_t i = 0; i < pd->host_mem_props.memoryTypeCount; i++) {
            if ((host_bits & (1u << i)) &&
                !(pd->host_mem_props.memoryTypes[i].propertyFlags & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT)) {
                out |= (1u << (i + 1u));
            }
        }
        if (out == 0 && host_bits != 0) out = 1u;
    }
    return out;
}

static void apply_guest_features(const HostPhysDev *pd, VkPhysicalDeviceFeatures *f) {
    *f = pd->host_features;
    /* Advertise BC compression (hardware or in-stream compute) + safe pipeline-clamped features */
    f->textureCompressionBC = VK_TRUE;
    f->fillModeNonSolid = VK_TRUE;
    f->dualSrcBlend = VK_TRUE;
    /* Preserve truthful shaderClipDistance / shaderCullDistance for DXVK-Sarek gating
     * (spirv_patch.c remains active in vkCreateShaderModule as defense-in-depth). */
}

static void mask_device_features(const HostPhysDev *pd, VkPhysicalDeviceFeatures *f) {
    const VkBool32 *h = (const VkBool32 *)&pd->host_features;
    VkBool32 *g = (VkBool32 *)f;
    size_t n = sizeof(VkPhysicalDeviceFeatures) / sizeof(VkBool32);
    for (size_t i = 0; i < n; i++) {
        if (!h[i]) g[i] = VK_FALSE;
    }
}

static VkBlendFactor clamp_dual_src_factor(VkBlendFactor f) {
    switch (f) {
    case VK_BLEND_FACTOR_SRC1_COLOR: return VK_BLEND_FACTOR_SRC_COLOR;
    case VK_BLEND_FACTOR_ONE_MINUS_SRC1_COLOR: return VK_BLEND_FACTOR_ONE_MINUS_SRC_COLOR;
    case VK_BLEND_FACTOR_SRC1_ALPHA: return VK_BLEND_FACTOR_SRC_ALPHA;
    case VK_BLEND_FACTOR_ONE_MINUS_SRC1_ALPHA: return VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA;
    default: return f;
    }
}

#define VKB_PIPELINE_CACHE_MAX_BYTES (64u * 1024u * 1024u)

static void host_pipeline_cache_load(HostDevice *hdev) {
    if (!hdev || !hdev->vkCreatePipelineCache) return;
    const char *path = getenv("LUNET_VK_PIPELINE_CACHE_PATH");
    if (!path || !path[0] || strlen(path) >= sizeof(hdev->disk_cache_path)) return;
    snprintf(hdev->disk_cache_path, sizeof(hdev->disk_cache_path), "%s", path);

    void *init_data = NULL;
    size_t init_sz = 0;
    FILE *fp = fopen(path, "rb");
    if (fp) {
        if (fseek(fp, 0, SEEK_END) == 0) {
            long fsz = ftell(fp);
            if (fsz > 0 && (size_t)fsz <= VKB_PIPELINE_CACHE_MAX_BYTES && fseek(fp, 0, SEEK_SET) == 0) {
                init_data = malloc((size_t)fsz);
                if (init_data) {
                    size_t nr = fread(init_data, 1, (size_t)fsz, fp);
                    if (nr == (size_t)fsz) {
                        init_sz = nr;
                    } else {
                        free(init_data);
                        init_data = NULL;
                    }
                }
            }
        }
        fclose(fp);
    }

    VkPipelineCacheCreateInfo ci = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO,
        .initialDataSize = init_sz,
        .pInitialData = init_data,
    };
    VkResult r = hdev->vkCreatePipelineCache(hdev->vk_dev, &ci, NULL, &hdev->disk_cache);
    if (r != VK_SUCCESS && init_sz > 0) {
        /* Fallback to empty cache if driver rejected stale/corrupted data. */
        ci.initialDataSize = 0;
        ci.pInitialData = NULL;
        r = hdev->vkCreatePipelineCache(hdev->vk_dev, &ci, NULL, &hdev->disk_cache);
        init_sz = 0;
    }
    free(init_data);
    if (r == VK_SUCCESS) {
        hdev->disk_cache_saved_size = init_sz;
        hdev->disk_cache_last_save_ms = host_now_ms();
        fprintf(stderr, "[vk-host] persistent VkPipelineCache ready: loaded=%zu bytes path=%s\n",
                init_sz, hdev->disk_cache_path);
        fflush(stderr);
    }
}

static void host_pipeline_cache_save(HostDevice *hdev, bool force) {
    static pthread_mutex_t g_cache_file_lock = PTHREAD_MUTEX_INITIALIZER;
    if (!hdev || !hdev->disk_cache || !hdev->disk_cache_path[0] || !hdev->vkGetPipelineCacheData) {
        return;
    }
    uint32_t pending = atomic_load_explicit(&hdev->pipelines_since_save, memory_order_relaxed);
    /* Never write from a probe/dummy VkDevice that compiled zero pipelines — otherwise an empty
     * 32-byte header on shutdown can clobber the main device's multi-MB compiled Mali cache. */
    if (pending == 0u) return;
    if (!force && pending < 24u) return;

    uint64_t now = host_now_ms();
    if (!force && (now - hdev->disk_cache_last_save_ms) < 8000ull) return;

    if (force) {
        pthread_mutex_lock(&hdev->disk_cache_lock);
    } else if (pthread_mutex_trylock(&hdev->disk_cache_lock) != 0) {
        return;
    }
    pending = atomic_load_explicit(&hdev->pipelines_since_save, memory_order_relaxed);
    if (pending == 0u || (!force && (pending < 24u || (now - hdev->disk_cache_last_save_ms) < 8000ull))) {
        pthread_mutex_unlock(&hdev->disk_cache_lock);
        return;
    }

    size_t sz = 0;
    uint64_t snapshot_start = host_now_us();
    VkResult r = hdev->vkGetPipelineCacheData(hdev->vk_dev, hdev->disk_cache, &sz, NULL);
    if (r == VK_SUCCESS && sz > 0 && sz <= VKB_PIPELINE_CACHE_MAX_BYTES &&
        (sz != hdev->disk_cache_saved_size || (force && pending > 0u))) {
        void *buf = malloc(sz);
        if (buf) {
            size_t got = sz;
            r = hdev->vkGetPipelineCacheData(hdev->vk_dev, hdev->disk_cache, &got, buf);
            if ((r == VK_SUCCESS || r == VK_INCOMPLETE) && got > 0) {
                pthread_mutex_lock(&g_cache_file_lock);
                struct stat st;
                bool smaller_than_disk =
                    (stat(hdev->disk_cache_path, &st) == 0 &&
                     st.st_size > 0 &&
                     (size_t)st.st_size > got &&
                     (size_t)st.st_size <= VKB_PIPELINE_CACHE_MAX_BYTES);
                if (!smaller_than_disk) {
                    char tmp_path[576];
                    snprintf(tmp_path, sizeof(tmp_path), "%s.tmp.%d.%llu",
                             hdev->disk_cache_path, (int)getpid(),
                             (unsigned long long)(uintptr_t)hdev);
                    FILE *fp = fopen(tmp_path, "wb");
                    if (fp) {
                        bool wrote = (fwrite(buf, 1, got, fp) == got);
                        int closed = fclose(fp);
                        if (wrote && closed == 0 && rename(tmp_path, hdev->disk_cache_path) == 0) {
                            hdev->disk_cache_saved_size = got;
                            hdev->disk_cache_last_save_ms = host_now_ms();
                            atomic_store_explicit(&hdev->pipelines_since_save, 0u, memory_order_relaxed);
                            fprintf(stderr, "[vk-host] persistent VkPipelineCache saved: %zu bytes (%s)\n",
                                    got, force ? "final" : "periodic");
                            fflush(stderr);
                        } else {
                            unlink(tmp_path);
                        }
                    }
                } else {
                    hdev->disk_cache_last_save_ms = host_now_ms();
                    atomic_store_explicit(&hdev->pipelines_since_save, 0u, memory_order_relaxed);
                }
                pthread_mutex_unlock(&g_cache_file_lock);
            }
            free(buf);
        }
    } else {
        hdev->disk_cache_last_save_ms = now;
    }
    pthread_mutex_unlock(&hdev->disk_cache_lock);
    host_stall_record(&g_stalls, STALL_PIPELINE_CACHE, snapshot_start, host_now_us());
}

static _Atomic uint64_t g_prof_pings = 0;

static inline void host_dev_advance_seq(HostDevice *hdev, uint64_t seq) {
    if (!hdev || seq == 0ull) return;
    uint64_t cur = atomic_load_explicit(&hdev->stream_done_seq, memory_order_relaxed);
    while (seq > cur &&
           !atomic_compare_exchange_weak_explicit(&hdev->stream_done_seq, &cur, seq,
                                                  memory_order_seq_cst, memory_order_relaxed)) {
    }
    if (atomic_load_explicit(&hdev->stream_seq_waiters, memory_order_seq_cst) > 0u) {
        pthread_mutex_lock(&hdev->stream_seq_mu);
        pthread_cond_broadcast(&hdev->stream_seq_cv);
        pthread_mutex_unlock(&hdev->stream_seq_mu);
    }
}

static VkResult host_dev_wait_seq(HostDevice *hdev, uint64_t wait_seq, enum HostStallReason reason,
                                  uint64_t deadline) {
    if (!wait_seq || atomic_load_explicit(&hdev->stream_done_seq, memory_order_acquire) >= wait_seq)
        return VK_SUCCESS;
    uint64_t seq_start = host_now_us();
    VkResult result = VK_SUCCESS;
    pthread_mutex_lock(&hdev->stream_seq_mu);
    atomic_fetch_add_explicit(&hdev->stream_seq_waiters, 1u, memory_order_seq_cst);
    while (atomic_load_explicit(&hdev->stream_done_seq, memory_order_seq_cst) < wait_seq) {
        if (atomic_load_explicit(&hdev->closing, memory_order_acquire) || g_stop) {
            result = VK_ERROR_DEVICE_LOST;
            break;
        }
        /* Keep observing shutdown on infinite waits. A sequence not yet
         * completed must never be acknowledged as if it had been submitted. */
        uint64_t now = lunet_now_ns();
        if (now >= deadline) {
            result = VK_TIMEOUT;
            break;
        }
        uint64_t wake = now + 50000000;
        struct timespec ts = lunet_timespec(wake < deadline ? wake : deadline);
        int rc = pthread_cond_timedwait(&hdev->stream_seq_cv, &hdev->stream_seq_mu, &ts);
        if (rc && rc != ETIMEDOUT) {
            result = VK_ERROR_DEVICE_LOST;
            break;
        }
    }
    atomic_fetch_sub_explicit(&hdev->stream_seq_waiters, 1u, memory_order_relaxed);
    pthread_mutex_unlock(&hdev->stream_seq_mu);
    host_stall_record(&g_stalls, reason, seq_start, host_now_us());
    return result;
}

static uint64_t host_read_self_rss_mib(void) {
    FILE *fp = fopen("/proc/self/status", "r");
    if (!fp) return 0ull;
    char line[256];
    uint64_t kb = 0ull;
    while (fgets(line, sizeof(line), fp)) {
        if (strncmp(line, "VmRSS:", 6) == 0) {
            const char *p = line + 6;
            while (*p == ' ' || *p == '\t') p++;
            kb = strtoull(p, NULL, 10);
            break;
        }
    }
    fclose(fp);
    return kb / 1024ull;
}

static uint32_t host_parse_bcn_max_dim(bool host_has_bc) {
    if (host_has_bc) return 0u;
    const char *s = getenv("LUNET_VK_BCN_MAX_DIM");
    if (!s || !s[0]) return 512u;
    char *end = NULL;
    unsigned long val = strtoul(s, &end, 10);
    if (!end || end == s || *end != '\0') return 512u;
    if (val == 0ul) return 0u;
    if (val < 64ul) return 64u;
    if (val > 16384ul) return 16384u;
    return (uint32_t)val;
}

static uint32_t host_bcn_compute_mip_drop(uint32_t w, uint32_t h, uint32_t mips, uint32_t max_dim) {
    if (max_dim == 0u || mips <= 1u) return 0u;
    uint32_t drop = 0u;
    while (mips - drop > 1u) {
        uint32_t cw = w >> drop;
        uint32_t ch = h >> drop;
        uint32_t md = (cw > ch) ? cw : ch;
        if (md <= max_dim) break;
        if ((w >> (drop + 1u)) < 4u || (h >> (drop + 1u)) < 4u) break;
        drop++;
    }
    return drop;
}

static bool host_img_adjust_range(const HostImage *hi, VkImageSubresourceRange *rng, bool clamp_empty) {
    if (!hi || hi->mip_drop == 0u || !rng) return true;
    uint32_t drop = hi->mip_drop;
    uint32_t host_mips = hi->mip_levels;
    if (host_mips == 0u) return false;
    uint32_t base = rng->baseMipLevel;
    uint32_t cnt = rng->levelCount;
    if (cnt == VK_REMAINING_MIP_LEVELS) {
        if (base >= drop) {
            uint32_t nb = base - drop;
            if (nb >= host_mips) {
                if (!clamp_empty) return false;
                rng->baseMipLevel = host_mips - 1u;
                rng->levelCount = 1u;
                return true;
            }
            rng->baseMipLevel = nb;
            rng->levelCount = VK_REMAINING_MIP_LEVELS;
            return true;
        }
        rng->baseMipLevel = 0u;
        rng->levelCount = VK_REMAINING_MIP_LEVELS;
        return true;
    }
    if (cnt == 0u) return false;
    uint64_t end = (uint64_t)base + (uint64_t)cnt;
    if (end <= (uint64_t)drop) {
        if (!clamp_empty) return false;
        rng->baseMipLevel = 0u;
        rng->levelCount = 1u;
        return true;
    }
    uint64_t adj_base = (base > drop) ? (uint64_t)(base - drop) : 0ull;
    uint64_t adj_end = end - (uint64_t)drop;
    if (adj_base >= (uint64_t)host_mips) {
        if (!clamp_empty) return false;
        rng->baseMipLevel = host_mips - 1u;
        rng->levelCount = 1u;
        return true;
    }
    if (adj_end > (uint64_t)host_mips) adj_end = (uint64_t)host_mips;
    uint64_t adj_cnt = adj_end - adj_base;
    if (adj_cnt == 0ull) {
        if (!clamp_empty) return false;
        adj_cnt = 1ull;
    }
    rng->baseMipLevel = (uint32_t)adj_base;
    rng->levelCount = (uint32_t)adj_cnt;
    return true;
}

static void host_maybe_log_mem_watermark(HostDevice *hdev, const char *tag, bool force) {
    if (!hdev) return;
    uint64_t dl = atomic_load_explicit(&hdev->live_dl_bytes, memory_order_relaxed);
    uint64_t hv = atomic_load_explicit(&hdev->live_hv_bytes, memory_order_relaxed);
    uint64_t live = dl + hv;
    if (!force) {
        uint64_t next = atomic_load_explicit(&hdev->next_mem_log_bytes, memory_order_relaxed);
        if (live < next) return;
        uint64_t step = 256ull * 1024ull * 1024ull;
        uint64_t new_next = ((live / step) + 1ull) * step;
        if (!atomic_compare_exchange_strong_explicit(
                &hdev->next_mem_log_bytes, &next, new_next,
                memory_order_relaxed, memory_order_relaxed)) {
            return;
        }
    }
    uint64_t alloc_tot = atomic_load_explicit(&hdev->alloc_total_bytes, memory_order_relaxed);
    uint64_t free_tot = atomic_load_explicit(&hdev->free_total_bytes, memory_order_relaxed);
    uint32_t mems = atomic_load_explicit(&hdev->live_mem_count, memory_order_relaxed);
    uint32_t imgs = atomic_load_explicit(&hdev->live_img_count, memory_order_relaxed);
    uint32_t bcs = atomic_load_explicit(&hdev->live_bc_img_count, memory_order_relaxed);
    uint32_t b1 = atomic_load_explicit(&hdev->bc_img_1k, memory_order_relaxed);
    uint32_t b2 = atomic_load_explicit(&hdev->bc_img_2k, memory_order_relaxed);
    uint32_t b4 = atomic_load_explicit(&hdev->bc_img_4k, memory_order_relaxed);
    uint32_t bcap = atomic_load_explicit(&hdev->bc_img_capped, memory_order_relaxed);
    uint32_t pipes = atomic_load_explicit(&hdev->live_pipe_count, memory_order_relaxed);
    uint64_t rss_mib = host_read_self_rss_mib();
    fprintf(stderr,
            "[vk-host] mem(%s): live_dl=%lluMiB live_hv=%lluMiB alloc_tot=%lluMiB free_tot=%lluMiB "
            "mems=%u imgs=%u bc=%u(1k=%u 2k=%u 4k=%u cap=%u) pipes=%u rss=%lluMiB\n",
            tag,
            (unsigned long long)(dl / (1024ull * 1024ull)),
            (unsigned long long)(hv / (1024ull * 1024ull)),
            (unsigned long long)(alloc_tot / (1024ull * 1024ull)),
            (unsigned long long)(free_tot / (1024ull * 1024ull)),
            (unsigned)mems, (unsigned)imgs, (unsigned)bcs,
            (unsigned)b1, (unsigned)b2, (unsigned)b4, (unsigned)bcap, (unsigned)pipes,
            (unsigned long long)rss_mib);
    fflush(stderr);
}

static void host_device_log_stats(HostDevice *hdev) {
    if (!hdev) return;
    if (atomic_exchange_explicit(&hdev->prof_stats_logged, 1u, memory_order_relaxed) != 0u) return;
    uint64_t sub = atomic_load_explicit(&hdev->prof_submits, memory_order_relaxed);
    uint64_t prs = atomic_load_explicit(&hdev->prof_presents, memory_order_relaxed);
    uint64_t acq = atomic_load_explicit(&hdev->prof_acquires, memory_order_relaxed);
    uint64_t wf  = atomic_load_explicit(&hdev->prof_wait_fences, memory_order_relaxed);
    uint32_t c_ahb = atomic_load_explicit(&hdev->coherent_ahb_allocs, memory_order_relaxed);
    uint32_t b_ahb = atomic_load_explicit(&hdev->blob_ahb_allocs, memory_order_relaxed);
    uint32_t s_mfd = atomic_load_explicit(&hdev->shadow_memfd_allocs, memory_order_relaxed);
    if (sub == 0u && prs == 0u && c_ahb == 0u && b_ahb == 0u && s_mfd == 0u) return;
    fprintf(stderr,
            "[vk-host] device stats: submits=%" PRIu64 " (replay=%.1fms vk=%.1fms) "
            "presents=%" PRIu64 " (%.1fms) acquires=%" PRIu64 " (%.1fms) "
            "waitFences=%" PRIu64 " (%.1fms) getFence=%" PRIu64 " "
            "descUpd=%" PRIu64 " descAlloc=%" PRIu64 " queryRes=%" PRIu64 " pings=%" PRIu64 " "
            "bcn(afbc=%" PRIu64 " direct=%" PRIu64 " gc=%" PRIu64 ") "
            "mem(coh_ahb=%u blob_ahb=%u shadow=%u)\n",
            sub,
            (double)atomic_load_explicit(&hdev->prof_submit_replay_us, memory_order_relaxed) / 1000.0,
            (double)atomic_load_explicit(&hdev->prof_submit_vk_us, memory_order_relaxed) / 1000.0,
            prs,
            (double)atomic_load_explicit(&hdev->prof_present_us, memory_order_relaxed) / 1000.0,
            acq,
            (double)atomic_load_explicit(&hdev->prof_acquire_us, memory_order_relaxed) / 1000.0,
            wf,
            (double)atomic_load_explicit(&hdev->prof_wait_fences_us, memory_order_relaxed) / 1000.0,
            atomic_load_explicit(&hdev->prof_get_fence, memory_order_relaxed),
            atomic_load_explicit(&hdev->prof_desc_upd, memory_order_relaxed),
            atomic_load_explicit(&hdev->prof_desc_alloc, memory_order_relaxed),
            atomic_load_explicit(&hdev->prof_query_results, memory_order_relaxed),
            atomic_load_explicit(&g_prof_pings, memory_order_relaxed),
            atomic_load_explicit(&hdev->prof_bcn_afbc, memory_order_relaxed),
            atomic_load_explicit(&hdev->prof_bcn_direct, memory_order_relaxed),
            atomic_load_explicit(&hdev->prof_bcn_gc_runs, memory_order_relaxed),
            c_ahb, b_ahb, s_mfd);
    fflush(stderr);
}

static void host_maybe_gc_bcn(HostDevice *hdev) {
    if (!hdev || !hdev->bcn_ctx || !hdev->vkDeviceWaitIdle) return;
    if (lunet_bcn_pool_count(hdev->bcn_ctx) <= 4u &&
        lunet_bcn_pending_view_count(hdev->bcn_ctx) <= 4096u) {
        return;
    }
    uint64_t lock_start = host_now_us();
    pthread_mutex_lock(&hdev->internal_q_lock);
    uint64_t idle_start = host_now_us();
    VkResult ir = hdev->vkDeviceWaitIdle(hdev->vk_dev);
    uint64_t idle_end = host_now_us();
    pthread_mutex_unlock(&hdev->internal_q_lock);
    host_stall_record(&g_stalls, STALL_BCN_QUEUE_LOCK, lock_start, idle_start);
    host_stall_record(&g_stalls, STALL_BCN_IDLE, idle_start, idle_end);
    if (ir == VK_SUCCESS) {
        uint64_t reclaim_start = host_now_us();
        lunet_bcn_gc_views(hdev->bcn_ctx);
        host_stall_record(&g_stalls, STALL_BCN_RECLAIM, reclaim_start, host_now_us());
        atomic_fetch_add_explicit(&hdev->prof_bcn_gc_runs, 1u, memory_order_relaxed);
    } else if (atomic_fetch_add_explicit(&hdev->err_log_count, 1u, memory_order_relaxed) < 16u) {
        fprintf(stderr, "[vk-host] ERROR bcn_gc vkDeviceWaitIdle r=%d pools=%zu views=%zu\n",
                (int)ir, lunet_bcn_pool_count(hdev->bcn_ctx),
                lunet_bcn_pending_view_count(hdev->bcn_ctx));
        fflush(stderr);
    }
}

static void host_log_recent_submits(HostDevice *hdev) {
    if (!hdev) return;
    for (uint32_t k = 0u; k < 4u; k++) {
        uint32_t idx = (hdev->recent_submit_pos + k) & 3u;
        const SubmitSummary *s = &hdev->recent_submits[idx];
        if (s->submit_idx == 0ull) continue;
        fprintf(stderr,
                "[vk-host] RECENT submit=#%" PRIu64 " draws=%u disp=%u rp=%u copyImg=%u "
                "bcn(afbc=%u dir=%u 3d=%u fmts=0x%x max=%ux%u) replay=%.1fms\n",
                s->submit_idx, s->draws, s->dispatches, s->render_passes, s->copy_imgs,
                s->bcn_afbc, s->bcn_direct, s->bcn_3d, s->bcn_fmt_mask,
                s->max_bcn_w, s->max_bcn_h, (double)s->replay_us / 1000.0);
    }
    fflush(stderr);
}

static void flush_all_session_pipeline_caches(void) {
    pthread_mutex_lock(&g_sessions_lock);
    for (HostSession *s = g_sessions; s; s = s->next) {
        uint32_t nc = atomic_load_explicit(&s->ht.n_chunks, memory_order_acquire);
        for (uint32_t c = 0; c < nc; c++) {
            HandleSlot *chunk = atomic_load_explicit(&s->ht.chunks[c], memory_order_acquire);
            if (!chunk) continue;
            for (uint32_t i = 0; i < HT_CHUNK_SIZE; i++) {
                uint32_t g1 = atomic_load_explicit(&chunk[i].gen, memory_order_acquire);
                if ((g1 & 1u) == 0u) continue;
                uint32_t ty = atomic_load_explicit(&chunk[i].type, memory_order_relaxed);
                void *ax = atomic_load_explicit(&chunk[i].aux, memory_order_relaxed);
                if (ty == HT_DEVICE && ax) {
                    host_device_log_stats((HostDevice *)ax);
                    host_pipeline_cache_save((HostDevice *)ax, true);
                }
            }
        }
    }
    pthread_mutex_unlock(&g_sessions_lock);
}

static void destroy_host_device(HostDevice *hdev) {
    if (!hdev) return;
    atomic_store_explicit(&hdev->closing, 1u, memory_order_release);
    pthread_mutex_lock(&hdev->stream_seq_mu);
    pthread_cond_broadcast(&hdev->stream_seq_cv);
    pthread_mutex_unlock(&hdev->stream_seq_mu);
    host_device_log_stats(hdev);
    if (hdev->vkDeviceWaitIdle && hdev->vk_dev) hdev->vkDeviceWaitIdle(hdev->vk_dev);
    if (hdev->disk_cache) {
        host_pipeline_cache_save(hdev, true);
        if (hdev->vkDestroyPipelineCache && hdev->vk_dev) {
            hdev->vkDestroyPipelineCache(hdev->vk_dev, hdev->disk_cache, NULL);
        }
        hdev->disk_cache = VK_NULL_HANDLE;
    }
    if (hdev->bcn_ctx) {
        lunet_bcn_destroy(hdev->bcn_ctx);
        hdev->bcn_ctx = NULL;
    }
    if (hdev->vkDestroyDevice && hdev->vk_dev) hdev->vkDestroyDevice(hdev->vk_dev, NULL);
    pthread_cond_destroy(&hdev->stream_seq_cv);
    pthread_mutex_destroy(&hdev->stream_seq_mu);
    pthread_mutex_destroy(&hdev->disk_cache_lock);
    pthread_mutex_destroy(&hdev->bcn_submit_lock);
    pthread_mutex_destroy(&hdev->internal_q_lock);
    free(hdev);
}

/* ---------- Host Command Stream Replayer ---------- */

#define BARRIER_STACK_MB  8u
#define BARRIER_STACK_BMB 16u
#define BARRIER_STACK_IMB 16u

static void replay_barriers(HostSession *sess, VkBridgeReader *rd,
                            VkMemoryBarrier *stack_mb,
                            VkBufferMemoryBarrier *stack_bmb,
                            VkImageMemoryBarrier *stack_imb,
                            uint32_t *out_mbc, VkMemoryBarrier **out_mbs,
                            uint32_t *out_bmbc, VkBufferMemoryBarrier **out_bmbs,
                            uint32_t *out_imbc, VkImageMemoryBarrier **out_imbs) {
    uint32_t mbc = vbr_u32(rd);
    VkMemoryBarrier *mbs = NULL;
    if (mbc > 0u) {
        mbs = (mbc <= BARRIER_STACK_MB) ? stack_mb : (VkMemoryBarrier *)malloc(mbc * sizeof(*mbs));
        if (mbs) memset(mbs, 0, mbc * sizeof(*mbs));
    }
    for (uint32_t i = 0; i < mbc && mbs; i++) {
        mbs[i].sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER;
        mbs[i].srcAccessMask = vbr_u32(rd);
        mbs[i].dstAccessMask = vbr_u32(rd);
    }
    uint32_t bmbc = vbr_u32(rd);
    VkBufferMemoryBarrier *bmbs = NULL;
    if (bmbc > 0u) {
        bmbs = (bmbc <= BARRIER_STACK_BMB) ? stack_bmb : (VkBufferMemoryBarrier *)malloc(bmbc * sizeof(*bmbs));
        if (bmbs) memset(bmbs, 0, bmbc * sizeof(*bmbs));
    }
    for (uint32_t i = 0; i < bmbc && bmbs; i++) {
        bmbs[i].sType = VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER;
        bmbs[i].srcAccessMask = vbr_u32(rd);
        bmbs[i].dstAccessMask = vbr_u32(rd);
        bmbs[i].srcQueueFamilyIndex = vbr_u32(rd);
        bmbs[i].dstQueueFamilyIndex = vbr_u32(rd);
        bmbs[i].buffer = (VkBuffer)ht_vk(&sess->ht, vbr_u64(rd), HT_BUFFER);
        bmbs[i].offset = vbr_u64(rd);
        bmbs[i].size = vbr_u64(rd);
    }
    uint32_t imbc = vbr_u32(rd);
    VkImageMemoryBarrier *imbs = NULL;
    uint32_t kept_imbc = 0u;
    if (imbc > 0u) {
        imbs = (imbc <= BARRIER_STACK_IMB) ? stack_imb : (VkImageMemoryBarrier *)malloc(imbc * sizeof(*imbs));
        if (imbs) memset(imbs, 0, imbc * sizeof(*imbs));
    }
    for (uint32_t i = 0; i < imbc && imbs; i++) {
        VkImageMemoryBarrier cur;
        memset(&cur, 0, sizeof(cur));
        cur.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
        cur.srcAccessMask = vbr_u32(rd);
        cur.dstAccessMask = vbr_u32(rd);
        cur.oldLayout = (VkImageLayout)vbr_u32(rd);
        cur.newLayout = (VkImageLayout)vbr_u32(rd);
        cur.srcQueueFamilyIndex = vbr_u32(rd);
        cur.dstQueueFamilyIndex = vbr_u32(rd);
        uint64_t vk_img = 0;
        void *iaux = NULL;
        (void)ht_get(&sess->ht, vbr_u64(rd), HT_IMAGE, &vk_img, &iaux);
        cur.image = (VkImage)vk_img;
        vbr_get_bytes(rd, &cur.subresourceRange, sizeof(VkImageSubresourceRange));
        const HostImage *hi = (const HostImage *)iaux;
        if (hi && hi->mip_drop > 0u && !host_img_adjust_range(hi, &cur.subresourceRange, false)) {
            continue;
        }
        imbs[kept_imbc++] = cur;
    }
    *out_mbc = mbc; *out_mbs = mbs;
    *out_bmbc = bmbc; *out_bmbs = bmbs;
    *out_imbc = kept_imbc; *out_imbs = imbs;
}

static VkResult replay_command_buffer(HostSession *sess, HostDevice *hdev,
                                      VkCommandBuffer vk_cmd, uint32_t begin_flags,
                                      bool has_inh, const VkCommandBufferInheritanceInfo *inh,
                                      const uint8_t *stream, uint32_t stream_len,
                                      SubmitSummary *sum) {
    VkCommandBufferBeginInfo bi = {
        .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
        .flags = begin_flags,
        .pInheritanceInfo = has_inh ? inh : NULL,
    };
    VkResult r = hdev->vkBeginCommandBuffer(vk_cmd, &bi);
    if (r != VK_SUCCESS) return r;

    VkBridgeReader rd;
    vbr_init(&rd, stream, stream_len);

    while (!rd.err && rd.pos < rd.len) {
        uint8_t op = vbr_u8(&rd);
        if (rd.err || op == CMD_END) break;

        switch (op) {
        case CMD_BIND_PIPELINE: {
            VkPipelineBindPoint bp = (VkPipelineBindPoint)vbr_u32(&rd);
            VkPipeline p = (VkPipeline)ht_vk(&sess->ht, vbr_u64(&rd), HT_PIPELINE);
            if (p) hdev->vkCmdBindPipeline(vk_cmd, bp, p);
            break;
        }
        case CMD_SET_VIEWPORT: {
            uint32_t first = vbr_u32(&rd), cnt = vbr_u32(&rd);
            const VkViewport *vps = (const VkViewport *)vbr_get_ptr(&rd, cnt * sizeof(VkViewport));
            if (vps && cnt) {
                uint32_t use = (!hdev->pd->host_has_multi_vp && cnt > 1) ? 1u : cnt;
                if (!hdev->pd->host_has_multi_vp && first > 0) break;
                hdev->vkCmdSetViewport(vk_cmd, first, use, vps);
            }
            break;
        }
        case CMD_SET_SCISSOR: {
            uint32_t first = vbr_u32(&rd), cnt = vbr_u32(&rd);
            const VkRect2D *scs = (const VkRect2D *)vbr_get_ptr(&rd, cnt * sizeof(VkRect2D));
            if (scs && cnt) {
                uint32_t use = (!hdev->pd->host_has_multi_vp && cnt > 1) ? 1u : cnt;
                if (!hdev->pd->host_has_multi_vp && first > 0) break;
                hdev->vkCmdSetScissor(vk_cmd, first, use, scs);
            }
            break;
        }
        case CMD_SET_LINE_WIDTH: {
            float w = vbr_f32(&rd);
            if (!hdev->pd->host_has_wide_lines) w = 1.0f;
            hdev->vkCmdSetLineWidth(vk_cmd, w);
            break;
        }
        case CMD_SET_DEPTH_BIAS: {
            float cf = vbr_f32(&rd), cl = vbr_f32(&rd), sf = vbr_f32(&rd);
            hdev->vkCmdSetDepthBias(vk_cmd, cf, cl, sf);
            break;
        }
        case CMD_SET_BLEND_CONSTANTS: {
            float c[4];
            if (vbr_get_bytes(&rd, c, 16)) hdev->vkCmdSetBlendConstants(vk_cmd, c);
            break;
        }
        case CMD_SET_DEPTH_BOUNDS: {
            float mn = vbr_f32(&rd), mx = vbr_f32(&rd);
            if (hdev->pd->host_has_depth_bounds) hdev->vkCmdSetDepthBounds(vk_cmd, mn, mx);
            break;
        }
        case CMD_SET_STENCIL_COMPARE_MASK: {
            uint32_t f = vbr_u32(&rd), m = vbr_u32(&rd);
            hdev->vkCmdSetStencilCompareMask(vk_cmd, f, m);
            break;
        }
        case CMD_SET_STENCIL_WRITE_MASK: {
            uint32_t f = vbr_u32(&rd), m = vbr_u32(&rd);
            hdev->vkCmdSetStencilWriteMask(vk_cmd, f, m);
            break;
        }
        case CMD_SET_STENCIL_REFERENCE: {
            uint32_t f = vbr_u32(&rd), rf = vbr_u32(&rd);
            hdev->vkCmdSetStencilReference(vk_cmd, f, rf);
            break;
        }
        case CMD_BIND_DESCRIPTOR_SETS: {
            VkPipelineBindPoint bp = (VkPipelineBindPoint)vbr_u32(&rd);
            VkPipelineLayout pl = (VkPipelineLayout)ht_vk(&sess->ht, vbr_u64(&rd), HT_PIPELINE_LAYOUT);
            uint32_t first = vbr_u32(&rd), sc = vbr_u32(&rd);
            VkDescriptorSet stack_sets[16];
            VkDescriptorSet *sets = (sc <= 16) ? stack_sets : (VkDescriptorSet *)malloc(sc * sizeof(*sets));
            for (uint32_t i = 0; i < sc; i++) sets[i] = (VkDescriptorSet)ht_vk(&sess->ht, vbr_u64(&rd), HT_DESC_SET);
            uint32_t dc = vbr_u32(&rd);
            const uint32_t *doffs = dc ? (const uint32_t *)vbr_get_ptr(&rd, dc * 4u) : NULL;
            if (!rd.err && pl) hdev->vkCmdBindDescriptorSets(vk_cmd, bp, pl, first, sc, sets, dc, doffs);
            if (sets != stack_sets) free(sets);
            break;
        }
        case CMD_BIND_INDEX_BUFFER: {
            VkBuffer buf = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            VkDeviceSize off = vbr_u64(&rd);
            VkIndexType it = (VkIndexType)vbr_u32(&rd);
            if (buf) hdev->vkCmdBindIndexBuffer(vk_cmd, buf, off, it);
            break;
        }
        case CMD_BIND_VERTEX_BUFFERS: {
            uint32_t first = vbr_u32(&rd), cnt = vbr_u32(&rd);
            VkBuffer stack_b[16];
            VkBuffer *bufs = (cnt <= 16) ? stack_b : (VkBuffer *)malloc(cnt * sizeof(*bufs));
            for (uint32_t i = 0; i < cnt; i++) bufs[i] = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            const VkDeviceSize *offs = (const VkDeviceSize *)vbr_get_ptr(&rd, cnt * sizeof(VkDeviceSize));
            if (!rd.err && cnt && offs) hdev->vkCmdBindVertexBuffers(vk_cmd, first, cnt, bufs, offs);
            if (bufs != stack_b) free(bufs);
            break;
        }
        case CMD_DRAW: {
            uint32_t vc = vbr_u32(&rd), ic = vbr_u32(&rd), fv = vbr_u32(&rd), fi = vbr_u32(&rd);
            hdev->vkCmdDraw(vk_cmd, vc, ic, fv, fi);
            if (sum) sum->draws++;
            break;
        }
        case CMD_DRAW_INDEXED: {
            uint32_t ic = vbr_u32(&rd), inst = vbr_u32(&rd), fi = vbr_u32(&rd);
            int32_t vo = vbr_i32(&rd);
            uint32_t finst = vbr_u32(&rd);
            hdev->vkCmdDrawIndexed(vk_cmd, ic, inst, fi, vo, finst);
            if (sum) sum->draws++;
            break;
        }
        case CMD_DRAW_INDIRECT: {
            VkBuffer buf = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            VkDeviceSize off = vbr_u64(&rd);
            uint32_t cnt = vbr_u32(&rd), st = vbr_u32(&rd);
            if (buf) hdev->vkCmdDrawIndirect(vk_cmd, buf, off, cnt, st);
            if (sum) sum->draws++;
            break;
        }
        case CMD_DRAW_INDEXED_INDIRECT: {
            VkBuffer buf = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            VkDeviceSize off = vbr_u64(&rd);
            uint32_t cnt = vbr_u32(&rd), st = vbr_u32(&rd);
            if (buf) hdev->vkCmdDrawIndexedIndirect(vk_cmd, buf, off, cnt, st);
            if (sum) sum->draws++;
            break;
        }
        case CMD_DRAW_INDIRECT_COUNT: {
            VkBuffer buf = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            VkDeviceSize off = vbr_u64(&rd);
            VkBuffer cbuf = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            VkDeviceSize coff = vbr_u64(&rd);
            uint32_t mc = vbr_u32(&rd), st = vbr_u32(&rd);
            if (buf && cbuf && hdev->vkCmdDrawIndirectCount)
                hdev->vkCmdDrawIndirectCount(vk_cmd, buf, off, cbuf, coff, mc, st);
            if (sum) sum->draws++;
            break;
        }
        case CMD_DRAW_INDEXED_INDIRECT_COUNT: {
            VkBuffer buf = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            VkDeviceSize off = vbr_u64(&rd);
            VkBuffer cbuf = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            VkDeviceSize coff = vbr_u64(&rd);
            uint32_t mc = vbr_u32(&rd), st = vbr_u32(&rd);
            if (buf && cbuf && hdev->vkCmdDrawIndexedIndirectCount)
                hdev->vkCmdDrawIndexedIndirectCount(vk_cmd, buf, off, cbuf, coff, mc, st);
            if (sum) sum->draws++;
            break;
        }
        case CMD_DISPATCH: {
            uint32_t x = vbr_u32(&rd), y = vbr_u32(&rd), z = vbr_u32(&rd);
            hdev->vkCmdDispatch(vk_cmd, x, y, z);
            if (sum) sum->dispatches++;
            break;
        }
        case CMD_DISPATCH_INDIRECT: {
            VkBuffer buf = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            VkDeviceSize off = vbr_u64(&rd);
            if (buf) hdev->vkCmdDispatchIndirect(vk_cmd, buf, off);
            if (sum) sum->dispatches++;
            break;
        }
        case CMD_COPY_BUFFER: {
            VkBuffer s = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            VkBuffer d = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            uint32_t cnt = vbr_u32(&rd);
            const VkBufferCopy *regs = (const VkBufferCopy *)vbr_get_ptr(&rd, cnt * sizeof(VkBufferCopy));
            if (s && d && regs && cnt) hdev->vkCmdCopyBuffer(vk_cmd, s, d, cnt, regs);
            break;
        }
        case CMD_COPY_IMAGE: {
            uint64_t sid = vbr_u64(&rd);
            VkImageLayout sl = (VkImageLayout)vbr_u32(&rd);
            uint64_t did = vbr_u64(&rd);
            VkImageLayout dl = (VkImageLayout)vbr_u32(&rd);
            uint32_t cnt = vbr_u32(&rd);
            const VkImageCopy *regs = (const VkImageCopy *)vbr_get_ptr(&rd, cnt * sizeof(VkImageCopy));
            uint64_t vk_s = 0, vk_d = 0;
            void *s_aux = NULL, *d_aux = NULL;
            ht_get(&sess->ht, sid, HT_IMAGE, &vk_s, &s_aux);
            ht_get(&sess->ht, did, HT_IMAGE, &vk_d, &d_aux);
            if (vk_s && vk_d && regs && cnt) {
                const HostImage *hs = (const HostImage *)s_aux;
                const HostImage *hd = (const HostImage *)d_aux;
                uint32_t sd = hs ? hs->mip_drop : 0u;
                uint32_t dd = hd ? hd->mip_drop : 0u;
                if (sd == 0u && dd == 0u) {
                    hdev->vkCmdCopyImage(vk_cmd, (VkImage)vk_s, sl, (VkImage)vk_d, dl, cnt, regs);
                } else {
                    VkImageCopy stack_adj[32];
                    VkImageCopy *adj = (cnt <= 32u) ? stack_adj : (VkImageCopy *)malloc(cnt * sizeof(*adj));
                    uint32_t out_n = 0u;
                    for (uint32_t i = 0u; adj && i < cnt; i++) {
                        uint32_t smip = regs[i].srcSubresource.mipLevel;
                        uint32_t dmip = regs[i].dstSubresource.mipLevel;
                        if (smip < sd || dmip < dd) continue;
                        uint32_t ns = smip - sd, nd = dmip - dd;
                        if ((hs && ns >= hs->mip_levels) || (hd && nd >= hd->mip_levels)) continue;
                        adj[out_n] = regs[i];
                        adj[out_n].srcSubresource.mipLevel = ns;
                        adj[out_n].dstSubresource.mipLevel = nd;
                        out_n++;
                    }
                    if (out_n > 0u) {
                        hdev->vkCmdCopyImage(vk_cmd, (VkImage)vk_s, sl, (VkImage)vk_d, dl, out_n, adj);
                    }
                    if (adj != stack_adj) free(adj);
                }
            }
            if (sum) sum->copy_imgs++;
            break;
        }
        case CMD_BLIT_IMAGE: {
            uint64_t sid = vbr_u64(&rd);
            VkImageLayout sl = (VkImageLayout)vbr_u32(&rd);
            uint64_t did = vbr_u64(&rd);
            VkImageLayout dl = (VkImageLayout)vbr_u32(&rd);
            uint32_t cnt = vbr_u32(&rd);
            const VkImageBlit *regs = (const VkImageBlit *)vbr_get_ptr(&rd, cnt * sizeof(VkImageBlit));
            VkFilter flt = (VkFilter)vbr_u32(&rd);
            uint64_t vk_s = 0, vk_d = 0;
            void *s_aux = NULL, *d_aux = NULL;
            ht_get(&sess->ht, sid, HT_IMAGE, &vk_s, &s_aux);
            ht_get(&sess->ht, did, HT_IMAGE, &vk_d, &d_aux);
            if (vk_s && vk_d && regs && cnt) {
                const HostImage *hs = (const HostImage *)s_aux;
                const HostImage *hd = (const HostImage *)d_aux;
                uint32_t sd = hs ? hs->mip_drop : 0u;
                uint32_t dd = hd ? hd->mip_drop : 0u;
                if (sd == 0u && dd == 0u) {
                    hdev->vkCmdBlitImage(vk_cmd, (VkImage)vk_s, sl, (VkImage)vk_d, dl, cnt, regs, flt);
                } else {
                    VkImageBlit stack_adj[32];
                    VkImageBlit *adj = (cnt <= 32u) ? stack_adj : (VkImageBlit *)malloc(cnt * sizeof(*adj));
                    uint32_t out_n = 0u;
                    for (uint32_t i = 0u; adj && i < cnt; i++) {
                        uint32_t smip = regs[i].srcSubresource.mipLevel;
                        uint32_t dmip = regs[i].dstSubresource.mipLevel;
                        if (smip < sd || dmip < dd) continue;
                        uint32_t ns = smip - sd, nd = dmip - dd;
                        if ((hs && ns >= hs->mip_levels) || (hd && nd >= hd->mip_levels)) continue;
                        adj[out_n] = regs[i];
                        adj[out_n].srcSubresource.mipLevel = ns;
                        adj[out_n].dstSubresource.mipLevel = nd;
                        out_n++;
                    }
                    if (out_n > 0u) {
                        hdev->vkCmdBlitImage(vk_cmd, (VkImage)vk_s, sl, (VkImage)vk_d, dl, out_n, adj, flt);
                    }
                    if (adj != stack_adj) free(adj);
                }
            }
            break;
        }
        case CMD_COPY_BUFFER_TO_IMAGE: {
            uint64_t src_id = vbr_u64(&rd);
            uint64_t dst_id = vbr_u64(&rd);
            VkImageLayout dl = (VkImageLayout)vbr_u32(&rd);
            uint32_t cnt = vbr_u32(&rd);
            const VkBufferImageCopy *regs = (const VkBufferImageCopy *)vbr_get_ptr(&rd, cnt * sizeof(VkBufferImageCopy));
            uint64_t vk_src = 0, vk_dst = 0;
            void *buf_aux = NULL, *img_aux = NULL;
            ht_get(&sess->ht, src_id, HT_BUFFER, &vk_src, &buf_aux);
            ht_get(&sess->ht, dst_id, HT_IMAGE, &vk_dst, &img_aux);
            if (vk_src && vk_dst && regs && cnt) {
                HostImage *himg = (HostImage *)img_aux;
                HostBuffer *hbuf = (HostBuffer *)buf_aux;
                if (himg && himg->is_bc && hdev->bcn_ctx) {
                    VkBufferImageCopy stack_adj[32];
                    VkBufferImageCopy *heap_adj = NULL;
                    const VkBufferImageCopy *use_regs = regs;
                    uint32_t use_cnt = cnt;
                    if (himg->mip_drop > 0u) {
                        VkBufferImageCopy *adj = (cnt <= 32u)
                            ? stack_adj
                            : (VkBufferImageCopy *)malloc(cnt * sizeof(*adj));
                        if (adj != stack_adj) heap_adj = adj;
                        if (!adj) {
                            hdev->vkEndCommandBuffer(vk_cmd);
                            return VK_ERROR_OUT_OF_HOST_MEMORY;
                        }
                        uint32_t out_n = 0u;
                        for (uint32_t i = 0u; adj && i < cnt; i++) {
                            uint32_t gm = regs[i].imageSubresource.mipLevel;
                            if (gm < himg->mip_drop) continue;
                            uint32_t hm = gm - himg->mip_drop;
                            if (hm >= himg->mip_levels) continue;
                            adj[out_n] = regs[i];
                            adj[out_n].imageSubresource.mipLevel = hm;
                            out_n++;
                        }
                        use_regs = adj;
                        use_cnt = out_n;
                    }
                    if (use_cnt > 0u) {
                        VkResult br = lunet_bcn_cmd_decode_buffer_to_image_ex(
                            hdev->bcn_ctx, vk_cmd,
                            (VkBuffer)vk_src, hbuf ? hbuf->size : 0,
                            (VkImage)vk_dst, himg->orig_bc_format,
                            dl, himg->extent, use_cnt, use_regs,
                            himg->bcn_use_staging);
                        if (br != VK_SUCCESS &&
                            atomic_fetch_add_explicit(&hdev->err_log_count, 1u, memory_order_relaxed) < 16u) {
                            fprintf(stderr, "[vk-host] ERROR bcn_decode r=%d fmt=%d staging=%d cnt=%u\n",
                                    (int)br, (int)himg->orig_bc_format, (int)himg->bcn_use_staging, use_cnt);
                            fflush(stderr);
                        }
                        if (br != VK_SUCCESS) {
                            free(heap_adj);
                            hdev->vkEndCommandBuffer(vk_cmd);
                            return br;
                        }
                        if (himg->bcn_use_staging) {
                            atomic_fetch_add_explicit(&hdev->prof_bcn_afbc, 1u, memory_order_relaxed);
                        } else {
                            atomic_fetch_add_explicit(&hdev->prof_bcn_direct, 1u, memory_order_relaxed);
                        }
                        if (sum) {
                            if (himg->bcn_use_staging) sum->bcn_afbc++;
                            else sum->bcn_direct++;
                            if (himg->extent.depth > 1u) sum->bcn_3d++;
                            if ((uint32_t)himg->orig_bc_format >= 131u && (uint32_t)himg->orig_bc_format <= 146u) {
                                sum->bcn_fmt_mask |= 1u << ((uint32_t)himg->orig_bc_format - 131u);
                            }
                            if (himg->extent.width > sum->max_bcn_w) sum->max_bcn_w = himg->extent.width;
                            if (himg->extent.height > sum->max_bcn_h) sum->max_bcn_h = himg->extent.height;
                        }
                    }
                    free(heap_adj);
                } else {
                    hdev->vkCmdCopyBufferToImage(vk_cmd, (VkBuffer)vk_src, (VkImage)vk_dst, dl, cnt, regs);
                }
            }
            break;
        }
        case CMD_COPY_IMAGE_TO_BUFFER: {
            uint64_t sid = vbr_u64(&rd);
            VkImageLayout sl = (VkImageLayout)vbr_u32(&rd);
            VkBuffer d = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            uint32_t cnt = vbr_u32(&rd);
            const VkBufferImageCopy *regs = (const VkBufferImageCopy *)vbr_get_ptr(&rd, cnt * sizeof(VkBufferImageCopy));
            uint64_t vk_s = 0; void *s_aux = NULL;
            ht_get(&sess->ht, sid, HT_IMAGE, &vk_s, &s_aux);
            if (vk_s && d && regs && cnt) {
                const HostImage *hs = (const HostImage *)s_aux;
                if (hs && hs->mip_drop > 0u) {
                    VkBufferImageCopy stack_adj[32];
                    VkBufferImageCopy *adj = (cnt <= 32u) ? stack_adj : (VkBufferImageCopy *)malloc(cnt * sizeof(*adj));
                    uint32_t out_n = 0u;
                    for (uint32_t i = 0u; adj && i < cnt; i++) {
                        uint32_t gm = regs[i].imageSubresource.mipLevel;
                        if (gm < hs->mip_drop) continue;
                        uint32_t hm = gm - hs->mip_drop;
                        if (hm >= hs->mip_levels) continue;
                        adj[out_n] = regs[i];
                        adj[out_n].imageSubresource.mipLevel = hm;
                        out_n++;
                    }
                    if (out_n > 0u) {
                        hdev->vkCmdCopyImageToBuffer(vk_cmd, (VkImage)vk_s, sl, d, out_n, adj);
                    }
                    if (adj != stack_adj) free(adj);
                } else {
                    hdev->vkCmdCopyImageToBuffer(vk_cmd, (VkImage)vk_s, sl, d, cnt, regs);
                }
            }
            break;
        }
        case CMD_UPDATE_BUFFER: {
            VkBuffer d = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            VkDeviceSize off = vbr_u64(&rd);
            uint32_t sz = vbr_u32(&rd);
            const void *p = vbr_get_ptr(&rd, sz);
            if (d && p && sz) hdev->vkCmdUpdateBuffer(vk_cmd, d, off, sz, p);
            break;
        }
        case CMD_FILL_BUFFER: {
            VkBuffer d = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            VkDeviceSize off = vbr_u64(&rd), sz = vbr_u64(&rd);
            uint32_t val = vbr_u32(&rd);
            if (d) hdev->vkCmdFillBuffer(vk_cmd, d, off, sz, val);
            break;
        }
        case CMD_CLEAR_COLOR_IMAGE: {
            uint64_t iid = vbr_u64(&rd);
            VkImageLayout lay = (VkImageLayout)vbr_u32(&rd);
            VkClearColorValue col;
            vbr_get_bytes(&rd, &col, sizeof(col));
            uint32_t cnt = vbr_u32(&rd);
            const VkImageSubresourceRange *rngs = (const VkImageSubresourceRange *)
                vbr_get_ptr(&rd, cnt * sizeof(VkImageSubresourceRange));
            uint64_t vk_img = 0; void *iaux = NULL;
            ht_get(&sess->ht, iid, HT_IMAGE, &vk_img, &iaux);
            if (vk_img && rngs && cnt) {
                const HostImage *hi = (const HostImage *)iaux;
                if (hi && hi->mip_drop > 0u) {
                    VkImageSubresourceRange stack_adj[16];
                    VkImageSubresourceRange *adj = (cnt <= 16u)
                        ? stack_adj
                        : (VkImageSubresourceRange *)malloc(cnt * sizeof(*adj));
                    uint32_t out_n = 0u;
                    for (uint32_t i = 0u; adj && i < cnt; i++) {
                        VkImageSubresourceRange cur = rngs[i];
                        if (host_img_adjust_range(hi, &cur, false)) adj[out_n++] = cur;
                    }
                    if (out_n > 0u) {
                        hdev->vkCmdClearColorImage(vk_cmd, (VkImage)vk_img, lay, &col, out_n, adj);
                    }
                    if (adj != stack_adj) free(adj);
                } else {
                    hdev->vkCmdClearColorImage(vk_cmd, (VkImage)vk_img, lay, &col, cnt, rngs);
                }
            }
            break;
        }
        case CMD_CLEAR_DEPTH_STENCIL_IMAGE: {
            VkImage img = (VkImage)ht_vk(&sess->ht, vbr_u64(&rd), HT_IMAGE);
            VkImageLayout lay = (VkImageLayout)vbr_u32(&rd);
            VkClearDepthStencilValue ds;
            vbr_get_bytes(&rd, &ds, sizeof(ds));
            uint32_t cnt = vbr_u32(&rd);
            const VkImageSubresourceRange *rngs = (const VkImageSubresourceRange *)
                vbr_get_ptr(&rd, cnt * sizeof(VkImageSubresourceRange));
            if (img && rngs && cnt) hdev->vkCmdClearDepthStencilImage(vk_cmd, img, lay, &ds, cnt, rngs);
            break;
        }
        case CMD_CLEAR_ATTACHMENTS: {
            uint32_t ac = vbr_u32(&rd);
            const VkClearAttachment *as = (const VkClearAttachment *)vbr_get_ptr(&rd, ac * sizeof(VkClearAttachment));
            uint32_t rc = vbr_u32(&rd);
            const VkClearRect *rs = (const VkClearRect *)vbr_get_ptr(&rd, rc * sizeof(VkClearRect));
            if (as && rs && ac && rc) hdev->vkCmdClearAttachments(vk_cmd, ac, as, rc, rs);
            break;
        }
        case CMD_RESOLVE_IMAGE: {
            VkImage s = (VkImage)ht_vk(&sess->ht, vbr_u64(&rd), HT_IMAGE);
            VkImageLayout sl = (VkImageLayout)vbr_u32(&rd);
            VkImage d = (VkImage)ht_vk(&sess->ht, vbr_u64(&rd), HT_IMAGE);
            VkImageLayout dl = (VkImageLayout)vbr_u32(&rd);
            uint32_t cnt = vbr_u32(&rd);
            const VkImageResolve *regs = (const VkImageResolve *)vbr_get_ptr(&rd, cnt * sizeof(VkImageResolve));
            if (s && d && regs && cnt) hdev->vkCmdResolveImage(vk_cmd, s, sl, d, dl, cnt, regs);
            break;
        }
        case CMD_SET_EVENT: {
            VkEvent ev = (VkEvent)ht_vk(&sess->ht, vbr_u64(&rd), HT_EVENT);
            VkPipelineStageFlags sm = vbr_u32(&rd);
            if (ev) hdev->vkCmdSetEvent(vk_cmd, ev, sm);
            break;
        }
        case CMD_RESET_EVENT: {
            VkEvent ev = (VkEvent)ht_vk(&sess->ht, vbr_u64(&rd), HT_EVENT);
            VkPipelineStageFlags sm = vbr_u32(&rd);
            if (ev) hdev->vkCmdResetEvent(vk_cmd, ev, sm);
            break;
        }
        case CMD_WAIT_EVENTS: {
            uint32_t ec = vbr_u32(&rd);
            VkEvent stack_evs[8];
            VkEvent *evs = ec ? ((ec <= 8u) ? stack_evs : (VkEvent *)malloc(ec * sizeof(*evs))) : NULL;
            for (uint32_t i = 0; i < ec && evs; i++) evs[i] = (VkEvent)ht_vk(&sess->ht, vbr_u64(&rd), HT_EVENT);
            uint32_t ss = vbr_u32(&rd), ds = vbr_u32(&rd);
            uint32_t mbc = 0, bmbc = 0, imbc = 0;
            VkMemoryBarrier stack_mb[BARRIER_STACK_MB];
            VkBufferMemoryBarrier stack_bmb[BARRIER_STACK_BMB];
            VkImageMemoryBarrier stack_imb[BARRIER_STACK_IMB];
            VkMemoryBarrier *mbs = NULL; VkBufferMemoryBarrier *bmbs = NULL; VkImageMemoryBarrier *imbs = NULL;
            replay_barriers(sess, &rd, stack_mb, stack_bmb, stack_imb,
                            &mbc, &mbs, &bmbc, &bmbs, &imbc, &imbs);
            if (!rd.err && evs && ec)
                hdev->vkCmdWaitEvents(vk_cmd, ec, evs, ss, ds,
                                      mbc, mbc ? mbs : NULL,
                                      bmbc, bmbc ? bmbs : NULL,
                                      imbc, imbc ? imbs : NULL);
            if (evs != stack_evs) free(evs);
            if (mbs != stack_mb) free(mbs);
            if (bmbs != stack_bmb) free(bmbs);
            if (imbs != stack_imb) free(imbs);
            break;
        }
        case CMD_PIPELINE_BARRIER: {
            uint32_t ss = vbr_u32(&rd), ds = vbr_u32(&rd), df = vbr_u32(&rd);
            uint32_t mbc = 0, bmbc = 0, imbc = 0;
            VkMemoryBarrier stack_mb[BARRIER_STACK_MB];
            VkBufferMemoryBarrier stack_bmb[BARRIER_STACK_BMB];
            VkImageMemoryBarrier stack_imb[BARRIER_STACK_IMB];
            VkMemoryBarrier *mbs = NULL; VkBufferMemoryBarrier *bmbs = NULL; VkImageMemoryBarrier *imbs = NULL;
            replay_barriers(sess, &rd, stack_mb, stack_bmb, stack_imb,
                            &mbc, &mbs, &bmbc, &bmbs, &imbc, &imbs);
            if (!rd.err && (mbc || bmbc || imbc))
                hdev->vkCmdPipelineBarrier(vk_cmd, ss, ds, df,
                                           mbc, mbc ? mbs : NULL,
                                           bmbc, bmbc ? bmbs : NULL,
                                           imbc, imbc ? imbs : NULL);
            if (mbs != stack_mb) free(mbs);
            if (bmbs != stack_bmb) free(bmbs);
            if (imbs != stack_imb) free(imbs);
            break;
        }
        case CMD_BEGIN_QUERY: {
            VkQueryPool qp = (VkQueryPool)ht_vk(&sess->ht, vbr_u64(&rd), HT_QUERY_POOL);
            uint32_t q = vbr_u32(&rd), fl = vbr_u32(&rd);
            if (qp) hdev->vkCmdBeginQuery(vk_cmd, qp, q, fl);
            break;
        }
        case CMD_END_QUERY: {
            VkQueryPool qp = (VkQueryPool)ht_vk(&sess->ht, vbr_u64(&rd), HT_QUERY_POOL);
            uint32_t q = vbr_u32(&rd);
            if (qp) hdev->vkCmdEndQuery(vk_cmd, qp, q);
            break;
        }
        case CMD_RESET_QUERY_POOL: {
            VkQueryPool qp = (VkQueryPool)ht_vk(&sess->ht, vbr_u64(&rd), HT_QUERY_POOL);
            uint32_t fq = vbr_u32(&rd), qc = vbr_u32(&rd);
            if (qp) hdev->vkCmdResetQueryPool(vk_cmd, qp, fq, qc);
            break;
        }
        case CMD_WRITE_TIMESTAMP: {
            VkPipelineStageFlagBits ps = (VkPipelineStageFlagBits)vbr_u32(&rd);
            VkQueryPool qp = (VkQueryPool)ht_vk(&sess->ht, vbr_u64(&rd), HT_QUERY_POOL);
            uint32_t q = vbr_u32(&rd);
            if (qp) hdev->vkCmdWriteTimestamp(vk_cmd, ps, qp, q);
            break;
        }
        case CMD_COPY_QUERY_POOL_RESULTS: {
            VkQueryPool qp = (VkQueryPool)ht_vk(&sess->ht, vbr_u64(&rd), HT_QUERY_POOL);
            uint32_t fq = vbr_u32(&rd), qc = vbr_u32(&rd);
            VkBuffer dst = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            VkDeviceSize off = vbr_u64(&rd), st = vbr_u64(&rd);
            uint32_t fl = vbr_u32(&rd);
            if (qp && dst) hdev->vkCmdCopyQueryPoolResults(vk_cmd, qp, fq, qc, dst, off, st, fl);
            break;
        }
        case CMD_PUSH_CONSTANTS: {
            VkPipelineLayout pl = (VkPipelineLayout)ht_vk(&sess->ht, vbr_u64(&rd), HT_PIPELINE_LAYOUT);
            uint32_t sf = vbr_u32(&rd), off = vbr_u32(&rd), sz = vbr_u32(&rd);
            const void *vals = vbr_get_ptr(&rd, sz);
            if (pl && vals && sz) hdev->vkCmdPushConstants(vk_cmd, pl, sf, off, sz, vals);
            break;
        }
        case CMD_BEGIN_RENDER_PASS:
        case CMD_BEGIN_RENDER_PASS2: {
            VkRenderPass rp = (VkRenderPass)ht_vk(&sess->ht, vbr_u64(&rd), HT_RENDER_PASS);
            VkFramebuffer fb = (VkFramebuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_FRAMEBUFFER);
            VkRect2D area;
            vbr_get_bytes(&rd, &area, sizeof(area));
            uint32_t cvc = vbr_u32(&rd);
            const VkClearValue *cvs = cvc ? (const VkClearValue *)vbr_get_ptr(&rd, cvc * sizeof(VkClearValue)) : NULL;
            uint32_t ac = vbr_u32(&rd);
            VkImageView stack_ivs[16];
            VkImageView *ivs = (ac <= 16) ? stack_ivs : (VkImageView *)malloc(ac * sizeof(*ivs));
            for (uint32_t i = 0; i < ac; i++) ivs[i] = (VkImageView)ht_vk(&sess->ht, vbr_u64(&rd), HT_IMAGE_VIEW);
            VkSubpassContents cont = (VkSubpassContents)vbr_u32(&rd);

            VkRenderPassAttachmentBeginInfo abi = {
                .sType = VK_STRUCTURE_TYPE_RENDER_PASS_ATTACHMENT_BEGIN_INFO,
                .attachmentCount = ac,
                .pAttachments = ac ? ivs : NULL,
            };
            VkRenderPassBeginInfo rpbi = {
                .sType = VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO,
                .pNext = ac ? &abi : NULL,
                .renderPass = rp,
                .framebuffer = fb,
                .renderArea = area,
                .clearValueCount = cvc,
                .pClearValues = cvs,
            };
            if (!rd.err && rp && fb) {
                if (op == CMD_BEGIN_RENDER_PASS2 && hdev->vkCmdBeginRenderPass2) {
                    VkSubpassBeginInfo sbi = { .sType = VK_STRUCTURE_TYPE_SUBPASS_BEGIN_INFO, .contents = cont };
                    hdev->vkCmdBeginRenderPass2(vk_cmd, &rpbi, &sbi);
                } else {
                    hdev->vkCmdBeginRenderPass(vk_cmd, &rpbi, cont);
                }
                if (sum) sum->render_passes++;
            }
            if (ivs != stack_ivs) free(ivs);
            break;
        }
        case CMD_NEXT_SUBPASS: {
            VkSubpassContents c = (VkSubpassContents)vbr_u32(&rd);
            hdev->vkCmdNextSubpass(vk_cmd, c);
            break;
        }
        case CMD_NEXT_SUBPASS2: {
            VkSubpassContents c = (VkSubpassContents)vbr_u32(&rd);
            if (hdev->vkCmdNextSubpass2) {
                VkSubpassBeginInfo sbi = { .sType = VK_STRUCTURE_TYPE_SUBPASS_BEGIN_INFO, .contents = c };
                VkSubpassEndInfo sei = { .sType = VK_STRUCTURE_TYPE_SUBPASS_END_INFO };
                hdev->vkCmdNextSubpass2(vk_cmd, &sbi, &sei);
            } else {
                hdev->vkCmdNextSubpass(vk_cmd, c);
            }
            break;
        }
        case CMD_END_RENDER_PASS:
            hdev->vkCmdEndRenderPass(vk_cmd);
            break;
        case CMD_END_RENDER_PASS2:
            if (hdev->vkCmdEndRenderPass2) {
                VkSubpassEndInfo sei = { .sType = VK_STRUCTURE_TYPE_SUBPASS_END_INFO };
                hdev->vkCmdEndRenderPass2(vk_cmd, &sei);
            } else {
                hdev->vkCmdEndRenderPass(vk_cmd);
            }
            break;
        case CMD_EXECUTE_COMMANDS: {
            uint32_t cnt = vbr_u32(&rd);
            VkCommandBuffer *cbs = cnt ? (VkCommandBuffer *)malloc(cnt * sizeof(*cbs)) : NULL;
            for (uint32_t i = 0; i < cnt && cbs; i++)
                cbs[i] = (VkCommandBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_CMD_BUF);
            if (!rd.err && cbs && cnt) hdev->vkCmdExecuteCommands(vk_cmd, cnt, cbs);
            free(cbs);
            break;
        }
        case CMD_BIND_TF_BUFFERS: {
            uint32_t first = vbr_u32(&rd), cnt = vbr_u32(&rd);
            VkBuffer *bufs = cnt ? (VkBuffer *)malloc(cnt * sizeof(*bufs)) : NULL;
            for (uint32_t i = 0; i < cnt && bufs; i++) bufs[i] = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            const VkDeviceSize *offs = (const VkDeviceSize *)vbr_get_ptr(&rd, cnt * sizeof(VkDeviceSize));
            uint8_t has_sz = vbr_u8(&rd);
            const VkDeviceSize *szs = has_sz ? (const VkDeviceSize *)vbr_get_ptr(&rd, cnt * sizeof(VkDeviceSize)) : NULL;
            if (!rd.err && bufs && cnt && hdev->vkCmdBindTransformFeedbackBuffersEXT)
                hdev->vkCmdBindTransformFeedbackBuffersEXT(vk_cmd, first, cnt, bufs, offs, szs);
            free(bufs);
            break;
        }
        case CMD_BEGIN_TF:
        case CMD_END_TF: {
            uint32_t first = vbr_u32(&rd), cnt = vbr_u32(&rd);
            uint8_t has_b = vbr_u8(&rd);
            VkBuffer *cbufs = (has_b && cnt) ? (VkBuffer *)malloc(cnt * sizeof(*cbufs)) : NULL;
            if (has_b) {
                for (uint32_t i = 0; i < cnt && cbufs; i++)
                    cbufs[i] = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            }
            uint8_t has_o = vbr_u8(&rd);
            const VkDeviceSize *coffs = (has_o && cnt) ? (const VkDeviceSize *)vbr_get_ptr(&rd, cnt * sizeof(VkDeviceSize)) : NULL;
            if (!rd.err) {
                if (op == CMD_BEGIN_TF && hdev->vkCmdBeginTransformFeedbackEXT)
                    hdev->vkCmdBeginTransformFeedbackEXT(vk_cmd, first, cnt, cbufs, coffs);
                else if (op == CMD_END_TF && hdev->vkCmdEndTransformFeedbackEXT)
                    hdev->vkCmdEndTransformFeedbackEXT(vk_cmd, first, cnt, cbufs, coffs);
            }
            free(cbufs);
            break;
        }
        case CMD_BEGIN_QUERY_INDEXED: {
            VkQueryPool qp = (VkQueryPool)ht_vk(&sess->ht, vbr_u64(&rd), HT_QUERY_POOL);
            uint32_t q = vbr_u32(&rd), fl = vbr_u32(&rd), idx = vbr_u32(&rd);
            if (qp && hdev->vkCmdBeginQueryIndexedEXT)
                hdev->vkCmdBeginQueryIndexedEXT(vk_cmd, qp, q, fl, idx);
            break;
        }
        case CMD_END_QUERY_INDEXED: {
            VkQueryPool qp = (VkQueryPool)ht_vk(&sess->ht, vbr_u64(&rd), HT_QUERY_POOL);
            uint32_t q = vbr_u32(&rd), idx = vbr_u32(&rd);
            if (qp && hdev->vkCmdEndQueryIndexedEXT)
                hdev->vkCmdEndQueryIndexedEXT(vk_cmd, qp, q, idx);
            break;
        }
        case CMD_DRAW_INDIRECT_BYTE_COUNT: {
            uint32_t ic = vbr_u32(&rd), fi = vbr_u32(&rd);
            VkBuffer cb = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            VkDeviceSize coff = vbr_u64(&rd);
            uint32_t co = vbr_u32(&rd), st = vbr_u32(&rd);
            if (cb && hdev->vkCmdDrawIndirectByteCountEXT)
                hdev->vkCmdDrawIndirectByteCountEXT(vk_cmd, ic, fi, cb, coff, co, st);
            if (sum) sum->draws++;
            break;
        }
        default:
            rd.err = true;
            break;
        }
    }
    r = hdev->vkEndCommandBuffer(vk_cmd);
    return rd.err ? VK_ERROR_DEVICE_LOST : r;
}

/* ---------- WSI Swapchain (lunet-hexp + headless fallback) ---------- */

static void destroy_host_swapchain(HostSession *sess, HostSwapchain *sw) {
    if (!sw) return;
    HostDevice *hdev = sw->hdev;
    if (hdev && hdev->vkDeviceWaitIdle) hdev->vkDeviceWaitIdle(hdev->vk_dev);
    for (uint32_t i = 0; i < sw->image_count; i++) {
        if (sw->guest_img_ids[i]) {
            void *aux = NULL;
            ht_remove(&sess->ht, sw->guest_img_ids[i], HT_IMAGE, NULL, &aux);
            free(aux);
        }
        if (hdev) {
            if (sw->present_fences[i]) hdev->vkDestroyFence(hdev->vk_dev, sw->present_fences[i], NULL);
            if (sw->acquire_sems[i]) hdev->vkDestroySemaphore(hdev->vk_dev, sw->acquire_sems[i], NULL);
            if (sw->render_imgs[i]) hdev->vkDestroyImage(hdev->vk_dev, sw->render_imgs[i], NULL);
            if (sw->render_mems[i]) hdev->vkFreeMemory(hdev->vk_dev, sw->render_mems[i], NULL);
            if (sw->export_imgs[i]) hdev->vkDestroyImage(hdev->vk_dev, sw->export_imgs[i], NULL);
            if (sw->export_mems[i]) hdev->vkFreeMemory(hdev->vk_dev, sw->export_mems[i], NULL);
        }
    }
    if (hdev) {
        if (sw->blit_pool) hdev->vkDestroyCommandPool(hdev->vk_dev, sw->blit_pool, NULL);
    }
    if (sw->hexp) lunet_hexp_destroy(sw->hexp);
    free(sw);
}

static bool create_native_swapchain_image(HostDevice *hdev, uint32_t w, uint32_t h,
                                          VkFormat fmt, VkImageUsageFlags usage,
                                          VkImage *out_img, VkDeviceMemory *out_mem) {
    VkImageCreateInfo ici = {
        .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
        .imageType = VK_IMAGE_TYPE_2D,
        .format = fmt,
        .extent = { w, h, 1 },
        .mipLevels = 1,
        .arrayLayers = 1,
        .samples = VK_SAMPLE_COUNT_1_BIT,
        .tiling = VK_IMAGE_TILING_OPTIMAL,
        .usage = usage | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT,
        .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
    };
    if (hdev->vkCreateImage(hdev->vk_dev, &ici, NULL, out_img) != VK_SUCCESS) return false;
    VkMemoryRequirements mr;
    hdev->vkGetImageMemoryRequirements(hdev->vk_dev, *out_img, &mr);
    uint32_t mtype = 0;
    for (uint32_t i = 0; i < hdev->pd->host_mem_props.memoryTypeCount; i++) {
        if ((mr.memoryTypeBits & (1u << i)) &&
            (hdev->pd->host_mem_props.memoryTypes[i].propertyFlags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)) {
            mtype = i; break;
        }
    }
    VkMemoryAllocateInfo mai = {
        .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        .allocationSize = mr.size,
        .memoryTypeIndex = mtype,
    };
    if (hdev->vkAllocateMemory(hdev->vk_dev, &mai, NULL, out_mem) != VK_SUCCESS) {
        hdev->vkDestroyImage(hdev->vk_dev, *out_img, NULL);
        *out_img = VK_NULL_HANDLE;
        return false;
    }
    if (hdev->vkBindImageMemory(hdev->vk_dev, *out_img, *out_mem, 0) != VK_SUCCESS) {
        hdev->vkFreeMemory(hdev->vk_dev, *out_mem, NULL);
        hdev->vkDestroyImage(hdev->vk_dev, *out_img, NULL);
        *out_img = VK_NULL_HANDLE; *out_mem = VK_NULL_HANDLE;
        return false;
    }
    return true;
}

static bool import_hexp_dmabuf_image(HostDevice *hdev, const LunetHexpBuffer *b,
                                     VkFormat fmt, VkImageUsageFlags usage,
                                     VkImage *out_img, VkDeviceMemory *out_mem) {
    if (!hdev->has_dmabuf_ext || !hdev->has_drm_mod_ext || b->dmabuf_fd < 0) return false;

    VkSubresourceLayout plane = {
        .offset = b->offsets[0],
        .size = 0,
        .rowPitch = b->strides[0],
        .arrayPitch = 0,
        .depthPitch = 0,
    };
    VkImageDrmFormatModifierExplicitCreateInfoEXT mod_ci = {
        .sType = VK_STRUCTURE_TYPE_IMAGE_DRM_FORMAT_MODIFIER_EXPLICIT_CREATE_INFO_EXT,
        .drmFormatModifier = b->modifier,
        .drmFormatModifierPlaneCount = 1,
        .pPlaneLayouts = &plane,
    };
    VkExternalMemoryImageCreateInfo emi = {
        .sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO,
        .pNext = &mod_ci,
        .handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
    };
    VkImageCreateInfo ici = {
        .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
        .pNext = &emi,
        .imageType = VK_IMAGE_TYPE_2D,
        .format = fmt,
        .extent = { b->width, b->height, 1 },
        .mipLevels = 1,
        .arrayLayers = 1,
        .samples = VK_SAMPLE_COUNT_1_BIT,
        .tiling = VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT,
        .usage = usage,
        .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
    };
    if (hdev->vkCreateImage(hdev->vk_dev, &ici, NULL, out_img) != VK_SUCCESS) return false;

    VkMemoryRequirements mr;
    hdev->vkGetImageMemoryRequirements(hdev->vk_dev, *out_img, &mr);
    int dup_fd = dup(b->dmabuf_fd);
    if (dup_fd < 0) {
        hdev->vkDestroyImage(hdev->vk_dev, *out_img, NULL);
        *out_img = VK_NULL_HANDLE;
        return false;
    }
    VkMemoryDedicatedAllocateInfo ded = {
        .sType = VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,
        .image = *out_img,
    };
    VkImportMemoryFdInfoKHR imp = {
        .sType = VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR,
        .pNext = &ded,
        .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
        .fd = dup_fd,
    };
    uint32_t mtype = mr.memoryTypeBits ? (uint32_t)__builtin_ctz(mr.memoryTypeBits) : 0u;
    VkMemoryAllocateInfo mai = {
        .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        .pNext = &imp,
        .allocationSize = b->alloc_size > mr.size ? b->alloc_size : mr.size,
        .memoryTypeIndex = mtype,
    };
    if (hdev->vkAllocateMemory(hdev->vk_dev, &mai, NULL, out_mem) != VK_SUCCESS) {
        close(dup_fd);
        hdev->vkDestroyImage(hdev->vk_dev, *out_img, NULL);
        *out_img = VK_NULL_HANDLE;
        return false;
    }
    if (hdev->vkBindImageMemory(hdev->vk_dev, *out_img, *out_mem, 0) != VK_SUCCESS) {
        hdev->vkFreeMemory(hdev->vk_dev, *out_mem, NULL);
        hdev->vkDestroyImage(hdev->vk_dev, *out_img, NULL);
        *out_img = VK_NULL_HANDLE; *out_mem = VK_NULL_HANDLE;
        return false;
    }
    return true;
}

static VkResult handle_create_swapchain(HostSession *sess, VkBridgeReader *rd, VkBridgeBuf *rep) {
    uint64_t dev_id = vbr_u64(rd);
    uint32_t width = vbr_u32(rd), height = vbr_u32(rd);
    VkFormat req_fmt = (VkFormat)vbr_u32(rd);
    uint32_t count = vbr_u32(rd);
    VkImageUsageFlags usage = vbr_u32(rd);
    char surf_kind[32] = "wayland";
    vbr_str_copy(rd, surf_kind, sizeof(surf_kind));
    bool has_xwin = vbr_u8(rd) != 0;
    uint32_t xwin = vbr_u32(rd);
    uint64_t old_sw_id = vbr_u64(rd);
    char hexp_sock[256] = "";
    const char *hs = vbr_str_copy(rd, hexp_sock, sizeof(hexp_sock));
    (void)old_sw_id;

    void *dev_aux = NULL;
    if (!ht_get(&sess->ht, dev_id, HT_DEVICE, NULL, &dev_aux) || !dev_aux)
        return VK_ERROR_DEVICE_LOST;
    HostDevice *hdev = (HostDevice *)dev_aux;

    if (width == 0) width = 1280;
    if (height == 0) height = 800;
    if (count < 2) count = 2;
    if (count > 4) count = 4;

    HostSwapchain *sw = (HostSwapchain *)calloc(1, sizeof(*sw));
    if (!sw) return VK_ERROR_OUT_OF_HOST_MEMORY;
    sw->hdev = hdev;
    sw->width = width;
    sw->height = height;

    /* Try connecting to lunet-hexp for zero-copy SurfaceFlinger presentation */
    bool hexp_is_bgra = false;
    LunetHexpClient *hc = lunet_hexp_connect(hs, surf_kind);
    if (hc) {
        const LunetHexpCaps *caps = lunet_hexp_caps(hc);
        uint32_t req_cnt = count;
        /* Prefer 4 swapchain buffers when host-export allows so SurfaceFlinger holding 2 buffers
         * never stalls GPU rendering or acquire latency. */
        if (req_cnt < 4u && caps && caps->max_buffers >= 4u)
            req_cnt = 4u;
        if (caps && caps->max_buffers > 0 && req_cnt > caps->max_buffers)
            req_cnt = caps->max_buffers;
        const uint32_t FCC_AB24 = (uint32_t)'A' | ((uint32_t)'B' << 8) | ((uint32_t)'2' << 16) | ((uint32_t)'4' << 24);
        const uint32_t FCC_AR24 = (uint32_t)'A' | ((uint32_t)'R' << 8) | ((uint32_t)'2' << 16) | ((uint32_t)'4' << 24);
        bool has_ab24 = false, has_ar24 = false;
        if (caps) {
            for (uint32_t ci = 0; ci < caps->n_fourccs && ci < 8u; ci++) {
                if (caps->fourccs[ci] == FCC_AB24) has_ab24 = true;
                if (caps->fourccs[ci] == FCC_AR24) has_ar24 = true;
            }
        }
        bool req_bgra = (req_fmt == VK_FORMAT_B8G8R8A8_UNORM || req_fmt == VK_FORMAT_B8G8R8A8_SRGB);
        hexp_is_bgra = has_ar24 && (req_bgra || !has_ab24);
        const char *pool_fourcc = hexp_is_bgra ? "AR24" : "AB24";
        const char *pool_vkfmt  = hexp_is_bgra ? "VK_FORMAT_B8G8R8A8_UNORM" : "VK_FORMAT_R8G8B8A8_UNORM";
        if (lunet_hexp_request_pool(
                hc, width, height, pool_fourcc, pool_vkfmt,
                caps ? caps->usage : 0, req_cnt,
                caps ? caps->modifiers : NULL, caps ? caps->n_modifiers : 0,
                surf_kind, has_xwin, xwin)) {
            sw->hexp = hc;
            sw->image_count = lunet_hexp_buffer_count(hc);
        } else {
            lunet_hexp_destroy(hc);
        }
    }

    if (sw->hexp) {
        VkFormat export_base_fmt = hexp_is_bgra ? VK_FORMAT_B8G8R8A8_UNORM : VK_FORMAT_R8G8B8A8_UNORM;
        bool direct_ok = hexp_is_bgra
            ? (req_fmt == VK_FORMAT_B8G8R8A8_UNORM || req_fmt == VK_FORMAT_B8G8R8A8_SRGB)
            : (req_fmt == VK_FORMAT_R8G8B8A8_UNORM || req_fmt == VK_FORMAT_R8G8B8A8_SRGB);
        sw->blit_reason = direct_ok ? LUNET_HEXP_BLIT_RENDER_IMPORT_FAILED : LUNET_HEXP_BLIT_FORMAT_MISMATCH;
        if (direct_ok) {
            for (uint32_t i = 0; i < sw->image_count; i++) {
                const LunetHexpBuffer *b = lunet_hexp_buffer_at(sw->hexp, i);
                sw->buffer_ids[i] = b->buffer_id;
                if (!import_hexp_dmabuf_image(hdev, b, req_fmt,
                                              usage | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
                                              &sw->export_imgs[i], &sw->export_mems[i])) {
                    direct_ok = false;
                    break;
                }
            }
            if (!direct_ok) {
                for (uint32_t i = 0; i < sw->image_count; i++) {
                    if (sw->export_imgs[i]) hdev->vkDestroyImage(hdev->vk_dev, sw->export_imgs[i], NULL);
                    if (sw->export_mems[i]) hdev->vkFreeMemory(hdev->vk_dev, sw->export_mems[i], NULL);
                    sw->export_imgs[i] = VK_NULL_HANDLE;
                    sw->export_mems[i] = VK_NULL_HANDLE;
                }
            }
        }
        if (!direct_ok) {
            /* Blit fallback: import dma-buf with TRANSFER_DST + render into native GPU image */
            sw->use_blit_fallback = true;
            bool all_ok = true;
            for (uint32_t i = 0; i < sw->image_count; i++) {
                const LunetHexpBuffer *b = lunet_hexp_buffer_at(sw->hexp, i);
                sw->buffer_ids[i] = b->buffer_id;
                if (!import_hexp_dmabuf_image(hdev, b, export_base_fmt,
                                              VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
                                              &sw->export_imgs[i], &sw->export_mems[i]) ||
                    !create_native_swapchain_image(hdev, width, height, req_fmt, usage,
                                                   &sw->render_imgs[i], &sw->render_mems[i])) {
                    all_ok = false;
                    break;
                }
            }
            if (all_ok) {
                VkCommandPoolCreateInfo cpci = {
                    .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
                    .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
                    .queueFamilyIndex = hdev->graphics_qfam,
                };
                hdev->vkCreateCommandPool(hdev->vk_dev, &cpci, NULL, &sw->blit_pool);
                VkCommandBufferAllocateInfo cbai = {
                    .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
                    .commandPool = sw->blit_pool,
                    .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY,
                    .commandBufferCount = sw->image_count,
                };
                hdev->vkAllocateCommandBuffers(hdev->vk_dev, &cbai, sw->blit_cmds);
            } else {
                lunet_hexp_destroy(sw->hexp);
                sw->hexp = NULL;
                sw->use_blit_fallback = false;
            }
        }
    }

    if (!sw->hexp) {
        /* Headless / offscreen fallback */
        sw->headless = true;
        sw->image_count = count;
        for (uint32_t i = 0; i < sw->image_count; i++) {
            if (!create_native_swapchain_image(hdev, width, height, req_fmt, usage,
                                               &sw->render_imgs[i], &sw->render_mems[i])) {
                destroy_host_swapchain(sess, sw);
                return VK_ERROR_OUT_OF_DEVICE_MEMORY;
            }
        }
    }

    /* Create SYNC_FD exportable fences for present release */
    for (uint32_t i = 0; i < sw->image_count; i++) {
        VkExportFenceCreateInfo efci = {
            .sType = VK_STRUCTURE_TYPE_EXPORT_FENCE_CREATE_INFO,
            .handleTypes = VK_EXTERNAL_FENCE_HANDLE_TYPE_SYNC_FD_BIT,
        };
        VkFenceCreateInfo fci = {
            .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO,
            .pNext = hdev->has_ext_fence_fd ? &efci : NULL,
        };
        VkResult r = hdev->vkCreateFence(hdev->vk_dev, &fci, NULL, &sw->present_fences[i]);
        if (r == VK_SUCCESS && sw->hexp && hdev->has_ext_sem_fd && hdev->vkImportSemaphoreFdKHR) {
            VkSemaphoreCreateInfo sci = { .sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO };
            r = hdev->vkCreateSemaphore(hdev->vk_dev, &sci, NULL, &sw->acquire_sems[i]);
        }
        if (r != VK_SUCCESS) {
            destroy_host_swapchain(sess, sw);
            return r;
        }
    }

    for (uint32_t i = 0; i < sw->image_count; i++) {
        VkImage exposed = (sw->hexp && !sw->use_blit_fallback) ? sw->export_imgs[i] : sw->render_imgs[i];
        HostImage *hi = (HostImage *)calloc(1, sizeof(*hi));
        if (hi) {
            hi->extent.width = width; hi->extent.height = height; hi->extent.depth = 1;
            hi->mip_levels = 1; hi->array_layers = 1;
            hi->tiling = VK_IMAGE_TILING_OPTIMAL;
            hi->is_swapchain_img = true;
        }
        sw->guest_img_ids[i] = ht_alloc(&sess->ht, HT_IMAGE, (uint64_t)exposed, hi);
    }

    uint64_t sw_id = ht_alloc(&sess->ht, HT_SWAPCHAIN, (uint64_t)(uintptr_t)sw, sw);
    fprintf(stderr, "[vk-host] swapchain created %ux%u fmt=%u usage=0x%x imgs=%u mode=%s\n",
            width, height, (unsigned)req_fmt, (unsigned)usage, sw->image_count,
            sw->headless ? "headless" : (sw->use_blit_fallback ? "blit_fallback" : "direct"));
    fflush(stderr);
    vbb_put_u64(rep, sw_id);
    vbb_put_u32(rep, sw->image_count);
    for (uint32_t i = 0; i < sw->image_count; i++) vbb_put_u64(rep, sw->guest_img_ids[i]);
    return VK_SUCCESS;
}

static VkResult handle_acquire_next_image(HostSession *sess, VkBridgeReader *rd, VkBridgeBuf *rep) {
    uint64_t dev_id = vbr_u64(rd);
    uint64_t sw_id = vbr_u64(rd);
    uint64_t timeout = vbr_u64(rd);
    uint64_t sem_id = vbr_u64(rd);
    uint64_t fence_id = vbr_u64(rd);
    uint64_t wait_seq = (rd->pos + 8u <= rd->len) ? vbr_u64(rd) : 0ull;

    void *dev_aux = NULL, *sw_aux = NULL;
    if (!ht_get(&sess->ht, dev_id, HT_DEVICE, NULL, &dev_aux) ||
        !ht_get(&sess->ht, sw_id, HT_SWAPCHAIN, NULL, &sw_aux))
        return VK_ERROR_OUT_OF_DATE_KHR;
    HostDevice *hdev = (HostDevice *)dev_aux;
    HostSwapchain *sw = (HostSwapchain *)sw_aux;
    uint64_t deadline = lunet_deadline(timeout);
    VkResult seq = host_dev_wait_seq(hdev, wait_seq, STALL_ACQUIRE_SEQ, deadline);
    if (seq != VK_SUCCESS) return seq == VK_TIMEOUT && !timeout ? VK_NOT_READY : seq;
    uint64_t acq_t0 = host_now_us();

    uint32_t idx = 0;
    int acquire_fd = -1;
    VkResult ret = VK_SUCCESS;

    if (sw->hexp) {
        uint32_t bid = 0;
        int rc = lunet_hexp_wait_acquire_until(sw->hexp, deadline, &bid, &acquire_fd);
        host_stall_record(&g_stalls, STALL_ACQUIRE_BUFFER, acq_t0, host_now_us());
        if (rc == 1) return (timeout == 0) ? VK_NOT_READY : VK_TIMEOUT;
        if (rc == 2) return VK_ERROR_OUT_OF_DATE_KHR;
        if (rc < 0) return lunet_hexp_fail(sw->hexp, 0, "receive_acquire", VK_ERROR_SURFACE_LOST_KHR);
        bool found = false;
        for (uint32_t i = 0; i < sw->image_count; i++) {
            if (sw->buffer_ids[i] == bid) { idx = i; found = true; break; }
        }
        if (!found) {
            if (acquire_fd >= 0) close(acquire_fd);
            return lunet_hexp_fail(sw->hexp, bid, "unknown_acquire", VK_ERROR_OUT_OF_DATE_KHR);
        }
        if (lunet_hexp_poll_resize(sw->hexp, NULL, NULL)) ret = VK_SUBOPTIMAL_KHR;
    } else {
        idx = sw->next_headless_idx++ % sw->image_count;
    }

    VkSemaphore guest_sem = (VkSemaphore)ht_vk(&sess->ht, sem_id, HT_SEMAPHORE);
    VkFence guest_fence = (VkFence)ht_vk(&sess->ht, fence_id, HT_FENCE);

    bool wait_acq = false;
    VkSemaphore acquire_sem = sw->acquire_sems[idx];
    if (acquire_fd >= 0) {
        if (acquire_sem) {
            VkImportSemaphoreFdInfoKHR isfi = {
                .sType = VK_STRUCTURE_TYPE_IMPORT_SEMAPHORE_FD_INFO_KHR,
                .semaphore = acquire_sem,
                .flags = VK_SEMAPHORE_IMPORT_TEMPORARY_BIT,
                .handleType = VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_SYNC_FD_BIT,
                .fd = acquire_fd,
            };
            if (hdev->vkImportSemaphoreFdKHR(hdev->vk_dev, &isfi) == VK_SUCCESS) {
                wait_acq = true;
                acquire_fd = -1; /* ownership transferred */
            }
        }
        if (acquire_fd >= 0) {
            uint64_t poll_start = host_now_us();
            int rc = lunet_hexp_wait_fence_until(sw->hexp, sw->buffer_ids[idx], acquire_fd, deadline);
            host_stall_record(&g_stalls, STALL_ACQUIRE_FENCE, poll_start, host_now_us());
            if (rc == 1) return timeout ? VK_TIMEOUT : VK_NOT_READY;
            if (rc == 2) return VK_ERROR_OUT_OF_DATE_KHR;
            if (rc < 0)
                return lunet_hexp_fail(sw->hexp, sw->buffer_ids[idx], "wait_acquire_fence", VK_ERROR_SURFACE_LOST_KHR);
        }
    }

    if (guest_sem || guest_fence || wait_acq) {
        if (!hdev->internal_queue)
            return lunet_hexp_fail(sw->hexp, sw->buffer_ids[idx], "missing_acquire_queue", VK_ERROR_DEVICE_LOST);
        VkPipelineStageFlags stage = VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT;
        VkSubmitInfo si = {
            .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
            .waitSemaphoreCount = wait_acq ? 1u : 0u,
            .pWaitSemaphores = wait_acq ? &acquire_sem : NULL,
            .pWaitDstStageMask = wait_acq ? &stage : NULL,
            .signalSemaphoreCount = guest_sem ? 1u : 0u,
            .pSignalSemaphores = guest_sem ? &guest_sem : NULL,
        };
        pthread_mutex_lock(&hdev->internal_q_lock);
        VkResult submit = hdev->vkQueueSubmit(hdev->internal_queue, 1, &si, guest_fence);
        pthread_mutex_unlock(&hdev->internal_q_lock);
        if (submit != VK_SUCCESS)
            return lunet_hexp_fail(sw->hexp, sw->buffer_ids[idx], "submit_acquire", submit);
    }

    atomic_fetch_add_explicit(&hdev->prof_acquires, 1u, memory_order_relaxed);
    atomic_fetch_add_explicit(&hdev->prof_acquire_us, host_now_us() - acq_t0, memory_order_relaxed);
    vbb_put_u32(rep, idx);
    return ret;
}

static VkResult handle_queue_present(HostSession *sess, VkBridgeReader *rd, VkBridgeBuf *rep) {
    uint64_t prs_t0 = host_now_us();
    uint64_t dev_id = vbr_u64(rd);
    uint64_t q_id = vbr_u64(rd);
    uint32_t wc = vbr_u32(rd);
    VkSemaphore stack_ws[16];
    VkSemaphore *ws = (wc <= 16) ? stack_ws : (VkSemaphore *)malloc(wc * sizeof(*ws));
    VkPipelineStageFlags stack_st[16];
    VkPipelineStageFlags *wst = (wc <= 16) ? stack_st : (VkPipelineStageFlags *)malloc(wc * sizeof(*wst));
    for (uint32_t i = 0; i < wc; i++) {
        ws[i] = (VkSemaphore)ht_vk(&sess->ht, vbr_u64(rd), HT_SEMAPHORE);
        wst[i] = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT | VK_PIPELINE_STAGE_TRANSFER_BIT;
    }
    uint32_t swc = vbr_u32(rd);

    void *dev_aux = NULL;
    uint64_t vk_q_u64 = 0;
    if (!ht_get(&sess->ht, dev_id, HT_DEVICE, NULL, &dev_aux) ||
        !ht_get(&sess->ht, q_id, HT_QUEUE, &vk_q_u64, NULL)) {
        if (ws != stack_ws) free(ws);
        if (wst != stack_st) free(wst);
        return VK_ERROR_DEVICE_LOST;
    }
    HostDevice *hdev = (HostDevice *)dev_aux;
    VkQueue vk_q = (VkQueue)vk_q_u64;
    VkResult overall = VK_SUCCESS;

    for (uint32_t i = 0; i < swc; i++) {
        uint64_t sw_id = vbr_u64(rd);
        uint32_t idx = vbr_u32(rd);
        void *sw_aux = NULL;
        VkResult sr = VK_SUCCESS;
        if (!ht_get(&sess->ht, sw_id, HT_SWAPCHAIN, NULL, &sw_aux) || !sw_aux) {
            sr = VK_ERROR_OUT_OF_DATE_KHR;
        } else {
            HostSwapchain *sw = (HostSwapchain *)sw_aux;
            if (idx >= sw->image_count) {
                sr = VK_ERROR_OUT_OF_DATE_KHR;
            } else {
                VkCommandBuffer blit_cb = VK_NULL_HANDLE;
                if (sw->hexp && sw->use_blit_fallback && sw->blit_cmds[idx]) {
                    blit_cb = sw->blit_cmds[idx];
                    VkCommandBufferBeginInfo bi = {
                        .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
                        .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
                    };
                    sr = hdev->vkBeginCommandBuffer(blit_cb, &bi);
                    if (sr != VK_SUCCESS) goto present_result;
                    VkImageMemoryBarrier bars[2] = {
                        {
                            .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
                            .srcAccessMask = VK_ACCESS_MEMORY_WRITE_BIT,
                            .dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT,
                            .oldLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
                            .newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                            .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
                            .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
                            .image = sw->render_imgs[idx],
                            .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
                        },
                        {
                            .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
                            .srcAccessMask = 0,
                            .dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT,
                            .oldLayout = VK_IMAGE_LAYOUT_UNDEFINED,
                            .newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                            .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
                            .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
                            .image = sw->export_imgs[idx],
                            .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
                        },
                    };
                    hdev->vkCmdPipelineBarrier(blit_cb,
                        VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT | VK_PIPELINE_STAGE_TRANSFER_BIT,
                        VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, NULL, 0, NULL, 2, bars);
                    VkImageBlit bl = {
                        .srcSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1 },
                        .srcOffsets = { {0, 0, 0}, {(int32_t)sw->width, (int32_t)sw->height, 1} },
                        .dstSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1 },
                        .dstOffsets = { {0, 0, 0}, {(int32_t)sw->width, (int32_t)sw->height, 1} },
                    };
                    hdev->vkCmdBlitImage(blit_cb, sw->render_imgs[idx], VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                        sw->export_imgs[idx], VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &bl, VK_FILTER_NEAREST);
                    VkImageMemoryBarrier post = {
                        .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
                        .srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT,
                        .dstAccessMask = 0,
                        .oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                        .newLayout = VK_IMAGE_LAYOUT_GENERAL,
                        .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
                        .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
                        .image = sw->export_imgs[idx],
                        .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
                    };
                    hdev->vkCmdPipelineBarrier(blit_cb, VK_PIPELINE_STAGE_TRANSFER_BIT,
                        VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, 0, 0, NULL, 0, NULL, 1, &post);
                    sr = hdev->vkEndCommandBuffer(blit_cb);
                    if (sr != VK_SUCCESS) goto present_result;
                }

                VkFence pf = sw->present_fences[idx];
                if (pf) {
                    sr = hdev->vkResetFences(hdev->vk_dev, 1, &pf);
                    if (sr != VK_SUCCESS) goto present_result;
                }
                VkSubmitInfo si = {
                    .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
                    .waitSemaphoreCount = (i == 0) ? wc : 0u,
                    .pWaitSemaphores = (i == 0 && wc) ? ws : NULL,
                    .pWaitDstStageMask = (i == 0 && wc) ? wst : NULL,
                    .commandBufferCount = blit_cb ? 1u : 0u,
                    .pCommandBuffers = blit_cb ? &blit_cb : NULL,
                };
                bool lock_q = (vk_q == hdev->internal_queue);
                if (lock_q) pthread_mutex_lock(&hdev->internal_q_lock);
                sr = sw->use_blit_fallback && !blit_cb ? VK_ERROR_INITIALIZATION_FAILED
                     : hdev->vkQueueSubmit(vk_q, 1, &si, pf);
                if (lock_q) pthread_mutex_unlock(&hdev->internal_q_lock);

                if (sr == VK_SUCCESS && sw->hexp) {
                    sr = lunet_hexp_present_fence(sw->hexp, sw->buffer_ids[idx], hdev->vk_dev, pf,
                        hdev->has_ext_fence_fd ? hdev->vkGetFenceFdKHR : NULL,
                        blit_cb ? sw->blit_reason : LUNET_HEXP_DIRECT);
                }
            }
        }
present_result:
        if (sr != VK_SUCCESS && sw_aux) {
            HostSwapchain *failed = (HostSwapchain *)sw_aux;
            if (failed->hexp)
                lunet_hexp_fail(failed->hexp, idx < failed->image_count ? failed->buffer_ids[idx] : 0,
                                "queue_present", sr);
        }
        vbb_put_i32(rep, (int32_t)sr);
        if (sr != VK_SUCCESS && overall == VK_SUCCESS) overall = sr;
    }

    uint64_t np = atomic_fetch_add_explicit(&hdev->prof_presents, 1u, memory_order_relaxed) + 1ull;
    atomic_fetch_add_explicit(&hdev->prof_present_us, host_now_us() - prs_t0, memory_order_relaxed);
    if ((np % 120ull) == 0ull) host_maybe_log_mem_watermark(hdev, "present", true);
    if (ws != stack_ws) free(ws);
    if (wst != stack_st) free(wst);
    return overall;
}

/* ---------- Main RPC Request Dispatcher ---------- */

static VkResult apply_descriptor_updates(HostSession *sess, HostDevice *hdev,
                                         VkBridgeReader *rd, uint32_t wc, bool read_copies) {
    /* Flat per-batch scratch arenas: eliminates O(wc) calloc/free churn on large batches. */
    VkWriteDescriptorSet stack_ws[64];
    uint8_t              stack_kind[64];
    uint32_t             stack_off[64];
    VkWriteDescriptorSet *ws = (wc <= 64u) ? stack_ws : (VkWriteDescriptorSet *)calloc(wc, sizeof(*ws));
    uint8_t *w_kind = (wc <= 64u) ? stack_kind : (uint8_t *)malloc(wc);
    uint32_t *w_off = (wc <= 64u) ? stack_off : (uint32_t *)malloc(wc * sizeof(uint32_t));
    if (wc > 0u && (!ws || !w_kind || !w_off)) {
        if (ws != stack_ws) free(ws);
        if (w_kind != stack_kind) free(w_kind);
        if (w_off != stack_off) free(w_off);
        return VK_ERROR_OUT_OF_HOST_MEMORY;
    }
    if (wc <= 64u && wc > 0u) memset(ws, 0, wc * sizeof(*ws));

    VkDescriptorImageInfo  stack_ii[64];
    VkDescriptorBufferInfo stack_bi[64];
    VkBufferView           stack_bv[32];
    VkWriteDescriptorSetInlineUniformBlock stack_iub[16];
    VkDescriptorImageInfo  *all_ii = stack_ii;  uint32_t n_ii = 0, cap_ii = 64u;
    VkDescriptorBufferInfo *all_bi = stack_bi;  uint32_t n_bi = 0, cap_bi = 64u;
    VkBufferView           *all_bv = stack_bv;  uint32_t n_bv = 0, cap_bv = 32u;
    VkWriteDescriptorSetInlineUniformBlock *all_iub = stack_iub; uint32_t n_iub = 0, cap_iub = 16u;
    bool oom = false;

    #define GROW_ARENA(ptr, stack_arr, n, cap, add, T) do { \
        if ((n) + (add) > (cap)) { \
            uint32_t _nc = (cap) ? (cap) * 2u : 64u; \
            while (_nc < (n) + (add)) _nc *= 2u; \
            T *_np = (T *)malloc((size_t)_nc * sizeof(T)); \
            if (!_np) { oom = true; break; } \
            if (n) memcpy(_np, (ptr), (size_t)(n) * sizeof(T)); \
            if ((ptr) != (stack_arr)) free(ptr); \
            (ptr) = _np; (cap) = _nc; \
        } \
    } while (0)

    for (uint32_t i = 0; i < wc && !rd->err && !oom; i++) {
        ws[i].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
        ws[i].dstSet = (VkDescriptorSet)ht_vk(&sess->ht, vbr_u64(rd), HT_DESC_SET);
        ws[i].dstBinding = vbr_u32(rd);
        ws[i].dstArrayElement = vbr_u32(rd);
        ws[i].descriptorCount = vbr_u32(rd);
        ws[i].descriptorType = (VkDescriptorType)vbr_u32(rd);
        uint8_t k = vbr_u8(rd);
        w_kind[i] = k;
        w_off[i] = 0u;
        uint32_t dc = ws[i].descriptorCount;
        if (k == 1 && dc) {
            GROW_ARENA(all_ii, stack_ii, n_ii, cap_ii, dc, VkDescriptorImageInfo);
            if (oom) break;
            w_off[i] = n_ii;
            for (uint32_t j = 0; j < dc; j++) {
                all_ii[n_ii].sampler = (VkSampler)ht_vk(&sess->ht, vbr_u64(rd), HT_SAMPLER);
                all_ii[n_ii].imageView = (VkImageView)ht_vk(&sess->ht, vbr_u64(rd), HT_IMAGE_VIEW);
                all_ii[n_ii].imageLayout = (VkImageLayout)vbr_u32(rd);
                n_ii++;
            }
        } else if (k == 2 && dc) {
            GROW_ARENA(all_bi, stack_bi, n_bi, cap_bi, dc, VkDescriptorBufferInfo);
            if (oom) break;
            w_off[i] = n_bi;
            for (uint32_t j = 0; j < dc; j++) {
                all_bi[n_bi].buffer = (VkBuffer)ht_vk(&sess->ht, vbr_u64(rd), HT_BUFFER);
                all_bi[n_bi].offset = vbr_u64(rd);
                all_bi[n_bi].range = vbr_u64(rd);
                n_bi++;
            }
        } else if (k == 3 && dc) {
            GROW_ARENA(all_bv, stack_bv, n_bv, cap_bv, dc, VkBufferView);
            if (oom) break;
            w_off[i] = n_bv;
            for (uint32_t j = 0; j < dc; j++) {
                all_bv[n_bv++] = (VkBufferView)ht_vk(&sess->ht, vbr_u64(rd), HT_BUFFER_VIEW);
            }
        } else if (k == 4) {
            uint32_t dsz = vbr_u32(rd);
            const void *p = dsz ? vbr_get_ptr(rd, dsz) : NULL;
            GROW_ARENA(all_iub, stack_iub, n_iub, cap_iub, 1u, VkWriteDescriptorSetInlineUniformBlock);
            if (oom) break;
            w_off[i] = n_iub;
            memset(&all_iub[n_iub], 0, sizeof(all_iub[n_iub]));
            all_iub[n_iub].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET_INLINE_UNIFORM_BLOCK;
            all_iub[n_iub].dataSize = dsz;
            all_iub[n_iub].pData = p;
            n_iub++;
        }
    }
    #undef GROW_ARENA

    if (!rd->err && !oom) {
        for (uint32_t i = 0; i < wc; i++) {
            uint8_t k = w_kind[i];
            if (k == 1 && ws[i].descriptorCount) ws[i].pImageInfo = &all_ii[w_off[i]];
            else if (k == 2 && ws[i].descriptorCount) ws[i].pBufferInfo = &all_bi[w_off[i]];
            else if (k == 3 && ws[i].descriptorCount) ws[i].pTexelBufferView = &all_bv[w_off[i]];
            else if (k == 4) ws[i].pNext = &all_iub[w_off[i]];
        }
    }

    uint32_t cc = (read_copies && !rd->err && !oom) ? vbr_u32(rd) : 0u;
    VkCopyDescriptorSet stack_cs[16];
    VkCopyDescriptorSet *cs = (cc <= 16u) ? stack_cs : (VkCopyDescriptorSet *)calloc(cc, sizeof(*cs));
    if (cc <= 16u && cc > 0u) memset(cs, 0, cc * sizeof(*cs));
    if (cc > 0u && !cs) oom = true;
    for (uint32_t i = 0; i < cc && !rd->err && !oom; i++) {
        cs[i].sType = VK_STRUCTURE_TYPE_COPY_DESCRIPTOR_SET;
        cs[i].srcSet = (VkDescriptorSet)ht_vk(&sess->ht, vbr_u64(rd), HT_DESC_SET);
        cs[i].srcBinding = vbr_u32(rd);
        cs[i].srcArrayElement = vbr_u32(rd);
        cs[i].dstSet = (VkDescriptorSet)ht_vk(&sess->ht, vbr_u64(rd), HT_DESC_SET);
        cs[i].dstBinding = vbr_u32(rd);
        cs[i].dstArrayElement = vbr_u32(rd);
        cs[i].descriptorCount = vbr_u32(rd);
    }
    if (!rd->err && !oom) {
        uint32_t valid_wc = 0;
        for (uint32_t i = 0; i < wc; i++) {
            if (ws[i].dstSet != VK_NULL_HANDLE) {
                if (valid_wc != i) ws[valid_wc] = ws[i];
                valid_wc++;
            }
        }
        uint32_t valid_cc = 0;
        for (uint32_t i = 0; i < cc; i++) {
            if (cs[i].srcSet != VK_NULL_HANDLE && cs[i].dstSet != VK_NULL_HANDLE) {
                if (valid_cc != i) cs[valid_cc] = cs[i];
                valid_cc++;
            }
        }
        if (valid_wc > 0 || valid_cc > 0) {
            hdev->vkUpdateDescriptorSets(hdev->vk_dev, valid_wc, valid_wc ? ws : NULL,
                                         valid_cc, valid_cc ? cs : NULL);
        }
    }
    if (all_ii != stack_ii) free(all_ii);
    if (all_bi != stack_bi) free(all_bi);
    if (all_bv != stack_bv) free(all_bv);
    if (all_iub != stack_iub) free(all_iub);
    if (ws != stack_ws) free(ws);
    if (w_kind != stack_kind) free(w_kind);
    if (w_off != stack_off) free(w_off);
    if (cs != stack_cs) free(cs);
    return oom ? VK_ERROR_OUT_OF_HOST_MEMORY : VK_SUCCESS;
}

static void unpack_shader_stage(HostSession *sess, VkBridgeReader *rd,
                                VkPipelineShaderStageCreateInfo *st,
                                char **out_name,
                                VkSpecializationInfo **out_spec,
                                VkSpecializationMapEntry **out_entries,
                                void **out_data) {
    memset(st, 0, sizeof(*st));
    st->sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    st->flags = vbr_u32(rd);
    st->stage = (VkShaderStageFlagBits)vbr_u32(rd);
    st->module = (VkShaderModule)ht_vk(&sess->ht, vbr_u64(rd), HT_SHADER);
    *out_name = vbr_str_dup(rd);
    st->pName = *out_name ? *out_name : "main";
    *out_spec = NULL; *out_entries = NULL; *out_data = NULL;
    if (vbr_u8(rd)) {
        VkSpecializationInfo *sp = (VkSpecializationInfo *)calloc(1, sizeof(*sp));
        uint32_t mc = vbr_u32(rd);
        if (mc) {
            *out_entries = (VkSpecializationMapEntry *)malloc(mc * sizeof(VkSpecializationMapEntry));
            vbr_get_bytes(rd, *out_entries, mc * sizeof(VkSpecializationMapEntry));
        }
        uint32_t dsz = vbr_u32(rd);
        if (dsz) {
            *out_data = malloc(dsz);
            vbr_get_bytes(rd, *out_data, dsz);
        }
        if (sp) {
            sp->mapEntryCount = mc;
            sp->pMapEntries = *out_entries;
            sp->dataSize = dsz;
            sp->pData = *out_data;
            st->pSpecializationInfo = sp;
            *out_spec = sp;
        }
    }
}

static VkResult dispatch_op(HostSession *sess, uint32_t opcode,
                            const uint8_t *payload, uint32_t payload_len,
                            int *in_fds, uint32_t in_nfds,
                            VkBridgeBuf *rep, int *out_fds, uint32_t *out_nfds) {
    VkBridgeReader rd;
    vbr_init(&rd, payload, payload_len);
    *out_nfds = 0;

    switch (opcode) {
    case OP_PING:
        atomic_fetch_add_explicit(&g_prof_pings, 1u, memory_order_relaxed);
        return VK_SUCCESS;

    case OP_ENUMERATE_INSTANCE_VERSION: {
        PFN_vkEnumerateInstanceVersion fn =
            (PFN_vkEnumerateInstanceVersion)g_vk_gipa(VK_NULL_HANDLE, "vkEnumerateInstanceVersion");
        uint32_t ver = VK_API_VERSION_1_1;
        if (fn) fn(&ver);
        vbb_put_u32(rep, ver);
        return VK_SUCCESS;
    }

    case OP_CREATE_INSTANCE: {
        uint32_t api_ver = vbr_u32(&rd);
        char *app_name = vbr_str_dup(&rd);
        uint32_t app_ver = vbr_u32(&rd);
        char *eng_name = vbr_str_dup(&rd);
        uint32_t eng_ver = vbr_u32(&rd);
        uint32_t ec = vbr_u32(&rd);
        for (uint32_t i = 0; i < ec; i++) { char *e = vbr_str_dup(&rd); free(e); }

        /* Query host instance extensions so we only enable supported ones */
        PFN_vkEnumerateInstanceExtensionProperties eie =
            (PFN_vkEnumerateInstanceExtensionProperties)g_vk_gipa(VK_NULL_HANDLE, "vkEnumerateInstanceExtensionProperties");
        uint32_t hec = 0;
        VkExtensionProperties *hexts = NULL;
        if (eie && eie(NULL, &hec, NULL) == VK_SUCCESS && hec > 0) {
            hexts = (VkExtensionProperties *)calloc(hec, sizeof(*hexts));
            if (hexts) eie(NULL, &hec, hexts);
        }
        const char *want_iexts[] = {
            "VK_KHR_get_physical_device_properties2",
            "VK_KHR_external_memory_capabilities",
            "VK_KHR_external_semaphore_capabilities",
            "VK_KHR_external_fence_capabilities",
        };
        const char *en_iexts[8];
        uint32_t n_en = 0;
        for (size_t w = 0; w < sizeof(want_iexts) / sizeof(want_iexts[0]); w++) {
            for (uint32_t j = 0; j < hec; j++) {
                if (strcmp(hexts[j].extensionName, want_iexts[w]) == 0) {
                    en_iexts[n_en++] = want_iexts[w];
                    break;
                }
            }
        }
        free(hexts);

        PFN_vkCreateInstance ci_fn = (PFN_vkCreateInstance)g_vk_gipa(VK_NULL_HANDLE, "vkCreateInstance");
        if (!ci_fn) { free(app_name); free(eng_name); return VK_ERROR_INITIALIZATION_FAILED; }

        VkApplicationInfo ai = {
            .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
            .pApplicationName = app_name ? app_name : "lunet-vk-bridge",
            .applicationVersion = app_ver,
            .pEngineName = eng_name ? eng_name : "lunet",
            .engineVersion = eng_ver,
            .apiVersion = api_ver ? api_ver : VK_API_VERSION_1_1,
        };
        VkInstanceCreateInfo ici = {
            .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
            .pApplicationInfo = &ai,
            .enabledExtensionCount = n_en,
            .ppEnabledExtensionNames = n_en ? en_iexts : NULL,
        };
        VkInstance vk_inst = VK_NULL_HANDLE;
        VkResult r = ci_fn(&ici, NULL, &vk_inst);
        if (r == VK_ERROR_INCOMPATIBLE_DRIVER && ai.apiVersion > VK_API_VERSION_1_1) {
            ai.apiVersion = VK_API_VERSION_1_1;
            r = ci_fn(&ici, NULL, &vk_inst);
        }
        free(app_name); free(eng_name);
        if (r != VK_SUCCESS) return r;

        HostInstance *hi = (HostInstance *)calloc(1, sizeof(*hi));
        if (!hi) return VK_ERROR_OUT_OF_HOST_MEMORY;
        hi->vk_inst = vk_inst;
        #define LI(f) hi->f = (PFN_##f)g_vk_gipa(vk_inst, #f)
        LI(vkDestroyInstance); LI(vkEnumeratePhysicalDevices);
        LI(vkGetPhysicalDeviceProperties); LI(vkGetPhysicalDeviceProperties2);
        LI(vkGetPhysicalDeviceFeatures); LI(vkGetPhysicalDeviceFeatures2);
        LI(vkGetPhysicalDeviceFormatProperties); LI(vkGetPhysicalDeviceFormatProperties2);
        LI(vkGetPhysicalDeviceImageFormatProperties);
        LI(vkGetPhysicalDeviceImageFormatProperties2);
        LI(vkGetPhysicalDeviceExternalBufferProperties);
        LI(vkGetPhysicalDeviceQueueFamilyProperties);
        LI(vkGetPhysicalDeviceMemoryProperties);
        LI(vkEnumerateDeviceExtensionProperties);
        LI(vkCreateDevice); LI(vkGetDeviceProcAddr);
        #undef LI
        if (!hi->vkGetPhysicalDeviceProperties2)
            hi->vkGetPhysicalDeviceProperties2 = (PFN_vkGetPhysicalDeviceProperties2)g_vk_gipa(vk_inst, "vkGetPhysicalDeviceProperties2KHR");
        if (!hi->vkGetPhysicalDeviceFeatures2)
            hi->vkGetPhysicalDeviceFeatures2 = (PFN_vkGetPhysicalDeviceFeatures2)g_vk_gipa(vk_inst, "vkGetPhysicalDeviceFeatures2KHR");
        if (!hi->vkGetPhysicalDeviceFormatProperties2)
            hi->vkGetPhysicalDeviceFormatProperties2 = (PFN_vkGetPhysicalDeviceFormatProperties2)g_vk_gipa(vk_inst, "vkGetPhysicalDeviceFormatProperties2KHR");
        if (!hi->vkGetPhysicalDeviceImageFormatProperties2)
            hi->vkGetPhysicalDeviceImageFormatProperties2 = (PFN_vkGetPhysicalDeviceImageFormatProperties2)g_vk_gipa(vk_inst, "vkGetPhysicalDeviceImageFormatProperties2KHR");
        if (!hi->vkGetPhysicalDeviceExternalBufferProperties)
            hi->vkGetPhysicalDeviceExternalBufferProperties = (PFN_vkGetPhysicalDeviceExternalBufferProperties)g_vk_gipa(vk_inst, "vkGetPhysicalDeviceExternalBufferPropertiesKHR");

        uint64_t id = ht_alloc(&sess->ht, HT_INSTANCE, (uint64_t)vk_inst, hi);
        vbb_put_u64(rep, id);
        return VK_SUCCESS;
    }

    case OP_DESTROY_INSTANCE: {
        uint64_t id = vbr_u64(&rd);
        void *aux = NULL;
        if (ht_remove(&sess->ht, id, HT_INSTANCE, NULL, &aux) && aux) {
            HostInstance *hi = (HostInstance *)aux;
            if (hi->vkDestroyInstance && hi->vk_inst) hi->vkDestroyInstance(hi->vk_inst, NULL);
            free(hi);
        }
        return VK_SUCCESS;
    }

    case OP_ENUMERATE_PHYSICAL_DEVICES: {
        uint64_t inst_id = vbr_u64(&rd);
        void *aux = NULL;
        if (!ht_get(&sess->ht, inst_id, HT_INSTANCE, NULL, &aux) || !aux)
            return VK_ERROR_INITIALIZATION_FAILED;
        HostInstance *hi = (HostInstance *)aux;
        uint32_t cnt = 0;
        VkResult r = hi->vkEnumeratePhysicalDevices(hi->vk_inst, &cnt, NULL);
        if (r != VK_SUCCESS) return r;
        if (cnt > 16) cnt = 16;
        VkPhysicalDevice pds[16];
        r = hi->vkEnumeratePhysicalDevices(hi->vk_inst, &cnt, pds);
        if (r != VK_SUCCESS && r != VK_INCOMPLETE) return r;

        vbb_put_u32(rep, cnt);
        for (uint32_t i = 0; i < cnt; i++) {
            HostPhysDev *pd = (HostPhysDev *)calloc(1, sizeof(*pd));
            pd->vk_pd = pds[i];
            pd->inst = hi;
            hi->vkGetPhysicalDeviceProperties(pds[i], &pd->host_props);
            hi->vkGetPhysicalDeviceFeatures(pds[i], &pd->host_features);
            hi->vkGetPhysicalDeviceMemoryProperties(pds[i], &pd->host_mem_props);

            /* Query supported device extensions */
            uint32_t nec = 0;
            if (hi->vkEnumerateDeviceExtensionProperties(pds[i], NULL, &nec, NULL) == VK_SUCCESS && nec > 0) {
                pd->host_exts = (VkExtensionProperties *)calloc(nec, sizeof(VkExtensionProperties));
                if (pd->host_exts) {
                    hi->vkEnumerateDeviceExtensionProperties(pds[i], NULL, &nec, pd->host_exts);
                    pd->host_ext_count = nec;
                }
            }

            /* Cache real host caps */
            pd->host_has_bc = pd->host_features.textureCompressionBC != 0;
            pd->host_has_clip = pd->host_features.shaderClipDistance != 0;
            pd->host_has_cull = pd->host_features.shaderCullDistance != 0;
            pd->host_has_fill_nonsolid = pd->host_features.fillModeNonSolid != 0;
            pd->host_has_dual_src = pd->host_features.dualSrcBlend != 0;
            pd->host_has_depth_bounds = pd->host_features.depthBounds != 0;
            pd->host_has_logic_op = pd->host_features.logicOp != 0;
            pd->host_has_wide_lines = pd->host_features.wideLines != 0;
            pd->host_has_multi_vp = pd->host_features.multiViewport != 0;
            pd->host_has_aniso = pd->host_features.samplerAnisotropy != 0;
            pd->host_max_aniso = pd->host_props.limits.maxSamplerAnisotropy;
            pd->has_ahb_ext = pd_has_ext(pd, "VK_ANDROID_external_memory_android_hardware_buffer");
            pd->host_native_opaque_fd = false;
            if (pd_has_ext(pd, "VK_KHR_external_memory_fd") &&
                pd->inst->vkGetPhysicalDeviceImageFormatProperties2) {
                VkPhysicalDeviceExternalImageFormatInfo probe_ext = {
                    .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_IMAGE_FORMAT_INFO,
                    .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT,
                };
                VkPhysicalDeviceImageFormatInfo2 probe_info = {
                    .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_FORMAT_INFO_2,
                    .pNext = &probe_ext,
                    .format = VK_FORMAT_B8G8R8A8_UNORM,
                    .type = VK_IMAGE_TYPE_2D,
                    .tiling = VK_IMAGE_TILING_OPTIMAL,
                    .usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT |
                             VK_IMAGE_USAGE_TRANSFER_DST_BIT,
                };
                VkExternalImageFormatProperties probe_eifp = {
                    .sType = VK_STRUCTURE_TYPE_EXTERNAL_IMAGE_FORMAT_PROPERTIES,
                };
                VkImageFormatProperties2 probe_out = {
                    .sType = VK_STRUCTURE_TYPE_IMAGE_FORMAT_PROPERTIES_2,
                    .pNext = &probe_eifp,
                };
                if (pd->inst->vkGetPhysicalDeviceImageFormatProperties2(
                        pd->vk_pd, &probe_info, &probe_out) == VK_SUCCESS) {
                    VkExternalMemoryFeatureFlags ff =
                        probe_eifp.externalMemoryProperties.externalMemoryFeatures;
                    if ((ff & (VK_EXTERNAL_MEMORY_FEATURE_EXPORTABLE_BIT |
                               VK_EXTERNAL_MEMORY_FEATURE_IMPORTABLE_BIT)) ==
                        (VK_EXTERNAL_MEMORY_FEATURE_EXPORTABLE_BIT |
                         VK_EXTERNAL_MEMORY_FEATURE_IMPORTABLE_BIT)) {
                        pd->host_native_opaque_fd = true;
                    }
                }
            }

            /* Build guest memory properties: synthesize pure DEVICE_LOCAL MTYPE 0 if UMA host lacks one */
            bool has_pure_dl = false;
            int first_dl_nonlazy = -1;
            for (uint32_t m = 0; m < pd->host_mem_props.memoryTypeCount; m++) {
                VkMemoryPropertyFlags pf = pd->host_mem_props.memoryTypes[m].propertyFlags;
                if ((pf & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT) &&
                    !(pf & VK_MEMORY_PROPERTY_LAZILY_ALLOCATED_BIT)) {
                    if (first_dl_nonlazy < 0) first_dl_nonlazy = (int)m;
                    if (!(pf & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT)) has_pure_dl = true;
                }
            }
            if (!has_pure_dl && first_dl_nonlazy >= 0 &&
                pd->host_mem_props.memoryTypeCount < VK_MAX_MEMORY_TYPES) {
                pd->has_synth_dev_local = true;
                pd->synth_host_mtype = (uint32_t)first_dl_nonlazy;
                pd->guest_mem_props = pd->host_mem_props;
                pd->guest_mem_props.memoryTypeCount = pd->host_mem_props.memoryTypeCount + 1;
                pd->guest_mem_props.memoryTypes[0].propertyFlags = VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT;
                pd->guest_mem_props.memoryTypes[0].heapIndex =
                    pd->host_mem_props.memoryTypes[first_dl_nonlazy].heapIndex;
                for (uint32_t m = 0; m < pd->host_mem_props.memoryTypeCount; m++) {
                    pd->guest_mem_props.memoryTypes[m + 1] = pd->host_mem_props.memoryTypes[m];
                }
            } else {
                pd->guest_mem_props = pd->host_mem_props;
            }
            if (!pd->host_has_bc) {
                const VkDeviceSize min_heap = 1024ull * 1024ull * 1024ull;
                const VkDeviceSize max_heap = 4096ull * 1024ull * 1024ull;
                for (uint32_t h = 0; h < pd->guest_mem_props.memoryHeapCount; h++) {
                    if (pd->guest_mem_props.memoryHeaps[h].flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT) {
                        VkDeviceSize raw = pd->guest_mem_props.memoryHeaps[h].size;
                        VkDeviceSize capped = raw / 4ull;
                        if (capped < min_heap) capped = min_heap;
                        if (capped > max_heap) capped = max_heap;
                        if (capped < raw) pd->guest_mem_props.memoryHeaps[h].size = capped;
                    }
                }
            }

            if (g_verbose) {
                fprintf(stderr, "[vk-host] GPU[%u]: %s api=%u.%u.%u vendor=0x%04x bc=%d clip=%d synth_dl=%d\n",
                        i, pd->host_props.deviceName,
                        VK_VERSION_MAJOR(pd->host_props.apiVersion),
                        VK_VERSION_MINOR(pd->host_props.apiVersion),
                        VK_VERSION_PATCH(pd->host_props.apiVersion),
                        pd->host_props.vendorID, pd->host_has_bc, pd->host_has_clip, pd->has_synth_dev_local);
            }

            uint64_t pd_id = ht_alloc(&sess->ht, HT_PHYSDEV, (uint64_t)pds[i], pd);
            vbb_put_u64(rep, pd_id);
        }
        return VK_SUCCESS;
    }

    case OP_GET_PHYSDEV_PROPS: {
        void *aux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_PHYSDEV, NULL, &aux) || !aux)
            return VK_ERROR_INITIALIZATION_FAILED;
        HostPhysDev *pd = (HostPhysDev *)aux;
        VkPhysicalDeviceProperties out_props = pd->host_props;
        apply_vk_props_spoof(&out_props);
        vbb_put_bytes(rep, &out_props, sizeof(out_props));
        return VK_SUCCESS;
    }

    case OP_GET_PHYSDEV_PROPS2: {
        void *aux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_PHYSDEV, NULL, &aux) || !aux)
            return VK_ERROR_INITIALIZATION_FAILED;
        HostPhysDev *pd = (HostPhysDev *)aux;
        uint32_t n_ext = vbr_u32(&rd);
        if (n_ext > 64) n_ext = 64;

        void *nodes[64] = {0};
        size_t sizes[64] = {0};
        VkStructureType stypes[64] = {0};
        uint32_t n_valid = 0;

        VkPhysicalDeviceProperties2 p2 = { .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2 };
        VkBaseOutStructure *tail = (VkBaseOutStructure *)&p2;

        for (uint32_t i = 0; i < n_ext; i++) {
            VkStructureType st = (VkStructureType)vbr_u32(&rd);
            size_t sz = physdev_ext_struct_size(st);
            if (sz > 16) {
                void *node = calloc(1, sz);
                if (node) {
                    VkBaseOutStructure *b = (VkBaseOutStructure *)node;
                    b->sType = st;
                    tail->pNext = b;
                    tail = b;
                    nodes[n_valid] = node;
                    sizes[n_valid] = sz;
                    stypes[n_valid] = st;
                    n_valid++;
                }
            }
        }
        if (pd->inst->vkGetPhysicalDeviceProperties2) {
            pd->inst->vkGetPhysicalDeviceProperties2(pd->vk_pd, &p2);
        } else {
            p2.properties = pd->host_props;
        }
        apply_vk_props_spoof(&p2.properties);
        vbb_put_bytes(rep, &p2.properties, sizeof(p2.properties));
        vbb_put_u32(rep, n_valid);
        for (uint32_t i = 0; i < n_valid; i++) {
            vbb_put_u32(rep, (uint32_t)stypes[i]);
            vbb_put_u32(rep, (uint32_t)(sizes[i] - 16));
            vbb_put_bytes(rep, (const uint8_t *)nodes[i] + 16, sizes[i] - 16);
            free(nodes[i]);
        }
        return VK_SUCCESS;
    }

    case OP_GET_PHYSDEV_FEATURES: {
        void *aux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_PHYSDEV, NULL, &aux) || !aux)
            return VK_ERROR_INITIALIZATION_FAILED;
        HostPhysDev *pd = (HostPhysDev *)aux;
        VkPhysicalDeviceFeatures f;
        apply_guest_features(pd, &f);
        vbb_put_bytes(rep, &f, sizeof(f));
        return VK_SUCCESS;
    }

    case OP_GET_PHYSDEV_FEATURES2: {
        void *aux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_PHYSDEV, NULL, &aux) || !aux)
            return VK_ERROR_INITIALIZATION_FAILED;
        HostPhysDev *pd = (HostPhysDev *)aux;
        uint32_t n_ext = vbr_u32(&rd);
        if (n_ext > 64) n_ext = 64;

        void *nodes[64] = {0};
        size_t sizes[64] = {0};
        VkStructureType stypes[64] = {0};
        uint32_t n_valid = 0;

        VkPhysicalDeviceFeatures2 f2 = { .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2 };
        VkBaseOutStructure *tail = (VkBaseOutStructure *)&f2;

        for (uint32_t i = 0; i < n_ext; i++) {
            VkStructureType st = (VkStructureType)vbr_u32(&rd);
            size_t sz = physdev_ext_struct_size(st);
            if (sz > 16) {
                void *node = calloc(1, sz);
                if (node) {
                    VkBaseOutStructure *b = (VkBaseOutStructure *)node;
                    b->sType = st;
                    tail->pNext = b;
                    tail = b;
                    nodes[n_valid] = node;
                    sizes[n_valid] = sz;
                    stypes[n_valid] = st;
                    n_valid++;
                }
            }
        }
        if (pd->inst->vkGetPhysicalDeviceFeatures2) {
            pd->inst->vkGetPhysicalDeviceFeatures2(pd->vk_pd, &f2);
        } else {
            f2.features = pd->host_features;
        }
        apply_guest_features(pd, &f2.features);
        vbb_put_bytes(rep, &f2.features, sizeof(f2.features));
        vbb_put_u32(rep, n_valid);
        for (uint32_t i = 0; i < n_valid; i++) {
            vbb_put_u32(rep, (uint32_t)stypes[i]);
            vbb_put_u32(rep, (uint32_t)(sizes[i] - 16));
            vbb_put_bytes(rep, (const uint8_t *)nodes[i] + 16, sizes[i] - 16);
            free(nodes[i]);
        }
        return VK_SUCCESS;
    }

    case OP_GET_PHYSDEV_FORMAT_PROPS: {
        void *aux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_PHYSDEV, NULL, &aux) || !aux)
            return VK_ERROR_INITIALIZATION_FAILED;
        HostPhysDev *pd = (HostPhysDev *)aux;
        VkFormat fmt = (VkFormat)vbr_u32(&rd);
        VkFormatProperties fp;
        memset(&fp, 0, sizeof(fp));
        if (!pd->host_has_bc && lunet_bcn_is_bc_format(fmt)) {
            fp.optimalTilingFeatures =
                VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT |
                VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT |
                VK_FORMAT_FEATURE_TRANSFER_SRC_BIT |
                VK_FORMAT_FEATURE_TRANSFER_DST_BIT |
                VK_FORMAT_FEATURE_BLIT_SRC_BIT;
        } else {
            pd->inst->vkGetPhysicalDeviceFormatProperties(pd->vk_pd, fmt, &fp);
        }
        vbb_put_bytes(rep, &fp, sizeof(fp));
        return VK_SUCCESS;
    }

    case OP_GET_PHYSDEV_IMAGE_FORMAT_PROPS: {
        void *aux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_PHYSDEV, NULL, &aux) || !aux)
            return VK_ERROR_INITIALIZATION_FAILED;
        HostPhysDev *pd = (HostPhysDev *)aux;
        VkFormat fmt = (VkFormat)vbr_u32(&rd);
        VkImageType type = (VkImageType)vbr_u32(&rd);
        VkImageTiling tiling = (VkImageTiling)vbr_u32(&rd);
        VkImageUsageFlags usage = vbr_u32(&rd);
        VkImageCreateFlags flags = vbr_u32(&rd);
        uint32_t ext_handle_type = (rd.pos + 4u <= rd.len) ? vbr_u32(&rd) : 0u;

        if (!pd->host_has_bc && lunet_bcn_is_bc_format(fmt)) {
            if (tiling != VK_IMAGE_TILING_OPTIMAL) return VK_ERROR_FORMAT_NOT_SUPPORTED;
            fmt = lunet_bcn_backing_format(fmt);
            flags &= ~(VkImageCreateFlags)VK_IMAGE_CREATE_BLOCK_TEXEL_VIEW_COMPATIBLE_BIT;
            if (type == VK_IMAGE_TYPE_2D && !(usage & VK_IMAGE_USAGE_STORAGE_BIT)) {
                usage |= VK_IMAGE_USAGE_TRANSFER_DST_BIT;
            } else {
                flags |= VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT | VK_IMAGE_CREATE_EXTENDED_USAGE_BIT;
                if (type == VK_IMAGE_TYPE_3D) flags |= VK_IMAGE_CREATE_2D_ARRAY_COMPATIBLE_BIT;
                usage |= VK_IMAGE_USAGE_STORAGE_BIT;
            }
        }
        if (ext_handle_type != 0u) {
            if (ext_handle_type != VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT) {
                return VK_ERROR_FORMAT_NOT_SUPPORTED;
            }
            if (pd->host_native_opaque_fd && pd->inst->vkGetPhysicalDeviceImageFormatProperties2) {
                VkPhysicalDeviceExternalImageFormatInfo eifi = {
                    .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_IMAGE_FORMAT_INFO,
                    .pNext = NULL,
                    .handleType = (VkExternalMemoryHandleTypeFlagBits)ext_handle_type,
                };
                VkPhysicalDeviceImageFormatInfo2 ifi2 = {
                    .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_FORMAT_INFO_2,
                    .pNext = &eifi,
                    .format = fmt,
                    .type = type,
                    .tiling = tiling,
                    .usage = usage,
                    .flags = flags,
                };
                VkExternalImageFormatProperties eifp = {
                    .sType = VK_STRUCTURE_TYPE_EXTERNAL_IMAGE_FORMAT_PROPERTIES,
                    .pNext = NULL,
                };
                VkImageFormatProperties2 ifp2 = {
                    .sType = VK_STRUCTURE_TYPE_IMAGE_FORMAT_PROPERTIES_2,
                    .pNext = &eifp,
                };
                VkResult r = pd->inst->vkGetPhysicalDeviceImageFormatProperties2(pd->vk_pd, &ifi2, &ifp2);
                if (r == VK_SUCCESS) {
                    VkExternalMemoryFeatureFlags ff =
                        eifp.externalMemoryProperties.externalMemoryFeatures;
                    if ((ff & (VK_EXTERNAL_MEMORY_FEATURE_EXPORTABLE_BIT |
                               VK_EXTERNAL_MEMORY_FEATURE_IMPORTABLE_BIT)) ==
                        (VK_EXTERNAL_MEMORY_FEATURE_EXPORTABLE_BIT |
                         VK_EXTERNAL_MEMORY_FEATURE_IMPORTABLE_BIT)) {
                        eifp.externalMemoryProperties.exportFromImportedHandleTypes &=
                            VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT;
                        eifp.externalMemoryProperties.compatibleHandleTypes &=
                            VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT;
                        vbb_put_bytes(rep, &ifp2.imageFormatProperties, sizeof(ifp2.imageFormatProperties));
                        vbb_put_bytes(rep, &eifp.externalMemoryProperties, sizeof(eifp.externalMemoryProperties));
                        return VK_SUCCESS;
                    }
                }
            }
            if (pd->has_ahb_ext) {
                VkImageFormatProperties ifp;
                memset(&ifp, 0, sizeof(ifp));
                VkResult r = pd->inst->vkGetPhysicalDeviceImageFormatProperties(
                    pd->vk_pd, fmt, type, tiling, usage, flags, &ifp);
                if (r == VK_SUCCESS) {
                    VkExternalMemoryProperties emp = {
                        .externalMemoryFeatures =
                            VK_EXTERNAL_MEMORY_FEATURE_EXPORTABLE_BIT |
                            VK_EXTERNAL_MEMORY_FEATURE_IMPORTABLE_BIT,
                        .exportFromImportedHandleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT,
                        .compatibleHandleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT,
                    };
                    vbb_put_bytes(rep, &ifp, sizeof(ifp));
                    vbb_put_bytes(rep, &emp, sizeof(emp));
                }
                return r;
            }
            return VK_ERROR_FORMAT_NOT_SUPPORTED;
        }
        VkImageFormatProperties ifp;
        memset(&ifp, 0, sizeof(ifp));
        VkResult r = pd->inst->vkGetPhysicalDeviceImageFormatProperties(
            pd->vk_pd, fmt, type, tiling, usage, flags, &ifp);
        if (r == VK_SUCCESS) vbb_put_bytes(rep, &ifp, sizeof(ifp));
        return r;
    }

    case OP_GET_PHYSDEV_EXTERNAL_BUF_PROPS: {
        void *aux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_PHYSDEV, NULL, &aux) || !aux)
            return VK_ERROR_INITIALIZATION_FAILED;
        HostPhysDev *pd = (HostPhysDev *)aux;
        VkPhysicalDeviceExternalBufferInfo ebi = {
            .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_BUFFER_INFO,
            .pNext = NULL,
            .flags = vbr_u32(&rd),
            .usage = vbr_u32(&rd),
            .handleType = (VkExternalMemoryHandleTypeFlagBits)vbr_u32(&rd),
        };
        VkExternalBufferProperties ebp = {
            .sType = VK_STRUCTURE_TYPE_EXTERNAL_BUFFER_PROPERTIES,
            .pNext = NULL,
        };
        if (ebi.handleType == VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT) {
            bool got_native = false;
            if (pd->host_native_opaque_fd && pd->inst->vkGetPhysicalDeviceExternalBufferProperties) {
                pd->inst->vkGetPhysicalDeviceExternalBufferProperties(pd->vk_pd, &ebi, &ebp);
                VkExternalMemoryFeatureFlags ff =
                    ebp.externalMemoryProperties.externalMemoryFeatures;
                if ((ff & (VK_EXTERNAL_MEMORY_FEATURE_EXPORTABLE_BIT |
                           VK_EXTERNAL_MEMORY_FEATURE_IMPORTABLE_BIT)) ==
                    (VK_EXTERNAL_MEMORY_FEATURE_EXPORTABLE_BIT |
                     VK_EXTERNAL_MEMORY_FEATURE_IMPORTABLE_BIT)) {
                    ebp.externalMemoryProperties.exportFromImportedHandleTypes &=
                        VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT;
                    ebp.externalMemoryProperties.compatibleHandleTypes &=
                        VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT;
                    got_native = true;
                }
            }
            if (!got_native && pd->has_ahb_ext) {
                ebp.externalMemoryProperties.externalMemoryFeatures =
                    VK_EXTERNAL_MEMORY_FEATURE_EXPORTABLE_BIT |
                    VK_EXTERNAL_MEMORY_FEATURE_IMPORTABLE_BIT;
                ebp.externalMemoryProperties.exportFromImportedHandleTypes =
                    VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT;
                ebp.externalMemoryProperties.compatibleHandleTypes =
                    VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT;
            }
        }
        vbb_put_bytes(rep, &ebp.externalMemoryProperties, sizeof(ebp.externalMemoryProperties));
        return VK_SUCCESS;
    }

    case OP_GET_PHYSDEV_QUEUE_FAMILIES: {
        void *aux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_PHYSDEV, NULL, &aux) || !aux)
            return VK_ERROR_INITIALIZATION_FAILED;
        HostPhysDev *pd = (HostPhysDev *)aux;
        uint32_t cnt = 0;
        pd->inst->vkGetPhysicalDeviceQueueFamilyProperties(pd->vk_pd, &cnt, NULL);
        VkQueueFamilyProperties *qps = cnt ? (VkQueueFamilyProperties *)calloc(cnt, sizeof(*qps)) : NULL;
        if (qps) pd->inst->vkGetPhysicalDeviceQueueFamilyProperties(pd->vk_pd, &cnt, qps);
        vbb_put_u32(rep, cnt);
        if (qps && cnt) vbb_put_bytes(rep, qps, cnt * sizeof(*qps));
        free(qps);
        return VK_SUCCESS;
    }

    case OP_GET_PHYSDEV_MEMORY_PROPS: {
        void *aux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_PHYSDEV, NULL, &aux) || !aux)
            return VK_ERROR_INITIALIZATION_FAILED;
        HostPhysDev *pd = (HostPhysDev *)aux;
        vbb_put_bytes(rep, &pd->guest_mem_props, sizeof(pd->guest_mem_props));
        return VK_SUCCESS;
    }

    case OP_ENUMERATE_DEVICE_EXTENSIONS: {
        void *aux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_PHYSDEV, NULL, &aux) || !aux)
            return VK_ERROR_INITIALIZATION_FAILED;
        HostPhysDev *pd = (HostPhysDev *)aux;
        /* Advertise VK_KHR_swapchain + safe passthrough host extensions (filter Android-private ones) */
        VkExtensionProperties *out = (VkExtensionProperties *)calloc(pd->host_ext_count + 4, sizeof(*out));
        uint32_t n = 0;
        bool has_sw = false;
        bool has_ext_mem = false;
        bool has_ext_mem_fd = false;
        for (uint32_t i = 0; i < pd->host_ext_count; i++) {
            const char *en = pd->host_exts[i].extensionName;
            if (strncmp(en, "VK_ANDROID_", 11) == 0 ||
                strncmp(en, "VK_GOOGLE_", 10) == 0 ||
                strcmp(en, "VK_KHR_shared_presentable_image") == 0 ||
                strcmp(en, "VK_KHR_incremental_present") == 0 ||
                strcmp(en, "VK_EXT_swapchain_maintenance1") == 0 ||
                strcmp(en, "VK_EXT_external_memory_dma_buf") == 0 ||
                strcmp(en, "VK_EXT_image_drm_format_modifier") == 0 ||
                strcmp(en, "VK_KHR_external_semaphore_fd") == 0 ||
                strcmp(en, "VK_KHR_external_fence_fd") == 0 ||
                strcmp(en, "VK_EXT_memory_budget") == 0) {
                continue;
            }
            if (strcmp(en, VK_KHR_SWAPCHAIN_EXTENSION_NAME) == 0) has_sw = true;
            if (strcmp(en, VK_KHR_EXTERNAL_MEMORY_EXTENSION_NAME) == 0) has_ext_mem = true;
            if (strcmp(en, VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME) == 0) has_ext_mem_fd = true;
            out[n++] = pd->host_exts[i];
        }
        if (!has_sw) {
            snprintf(out[n].extensionName, VK_MAX_EXTENSION_NAME_SIZE, "%s", VK_KHR_SWAPCHAIN_EXTENSION_NAME);
            out[n].specVersion = 70;
            n++;
        }
        if (pd->has_ahb_ext && !has_ext_mem) {
            snprintf(out[n].extensionName, VK_MAX_EXTENSION_NAME_SIZE, "%s", VK_KHR_EXTERNAL_MEMORY_EXTENSION_NAME);
            out[n].specVersion = 1;
            n++;
        }
        if (pd->has_ahb_ext && !has_ext_mem_fd) {
            snprintf(out[n].extensionName, VK_MAX_EXTENSION_NAME_SIZE, "%s", VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME);
            out[n].specVersion = 1;
            n++;
        }
        vbb_put_u32(rep, n);
        if (n) vbb_put_bytes(rep, out, n * sizeof(*out));
        free(out);
        return VK_SUCCESS;
    }

    case OP_CREATE_DEVICE: {
        void *aux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_PHYSDEV, NULL, &aux) || !aux)
            return VK_ERROR_INITIALIZATION_FAILED;
        HostPhysDev *pd = (HostPhysDev *)aux;

        uint32_t qci_cnt = vbr_u32(&rd);
        VkDeviceQueueCreateInfo *qcis = qci_cnt ? (VkDeviceQueueCreateInfo *)calloc(qci_cnt, sizeof(*qcis)) : NULL;
        float **prios = qci_cnt ? (float **)calloc(qci_cnt, sizeof(float *)) : NULL;
        uint32_t first_qfam = 0;
        for (uint32_t i = 0; i < qci_cnt; i++) {
            qcis[i].sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO;
            qcis[i].flags = vbr_u32(&rd);
            qcis[i].queueFamilyIndex = vbr_u32(&rd);
            qcis[i].queueCount = vbr_u32(&rd);
            if (i == 0) first_qfam = qcis[i].queueFamilyIndex;
            prios[i] = (float *)malloc((qcis[i].queueCount ? qcis[i].queueCount : 1) * sizeof(float));
            for (uint32_t j = 0; j < qcis[i].queueCount; j++) prios[i][j] = vbr_f32(&rd);
            qcis[i].pQueuePriorities = prios[i];
        }

        uint32_t req_ec = vbr_u32(&rd);
        const char **en_exts = (const char **)calloc(req_ec + 24, sizeof(const char *));
        char **owned_exts = req_ec ? (char **)calloc(req_ec, sizeof(char *)) : NULL;
        uint32_t n_en = 0;

        for (uint32_t i = 0; i < req_ec; i++) {
            char *s = vbr_str_dup(&rd);
            owned_exts[i] = s;
            if (!s) continue;
            if (strcmp(s, VK_KHR_SWAPCHAIN_EXTENSION_NAME) == 0) continue;
            if (!pd_has_ext(pd, s)) continue;
            bool dup_e = false;
            for (uint32_t k = 0; k < n_en; k++) if (strcmp(en_exts[k], s) == 0) { dup_e = true; break; }
            if (!dup_e) en_exts[n_en++] = s;
        }

        /* Auto-enable host internal zero-copy AHB + WSI + sync + GPU queue priority extensions */
        static const char *kAutoExts[] = {
            "VK_KHR_external_memory",
            "VK_KHR_external_memory_fd",
            "VK_EXT_external_memory_dma_buf",
            "VK_ANDROID_external_memory_android_hardware_buffer",
            "VK_KHR_dedicated_allocation",
            "VK_KHR_get_memory_requirements2",
            "VK_KHR_bind_memory2",
            "VK_KHR_sampler_ycbcr_conversion",
            "VK_EXT_queue_family_foreign",
            "VK_EXT_image_drm_format_modifier",
            "VK_KHR_image_format_list",
            "VK_KHR_external_semaphore",
            "VK_KHR_external_semaphore_fd",
            "VK_KHR_external_fence",
            "VK_KHR_external_fence_fd",
            "VK_EXT_global_priority",
        };
        for (size_t a = 0; a < sizeof(kAutoExts) / sizeof(kAutoExts[0]); a++) {
            if (!pd_has_ext(pd, kAutoExts[a])) continue;
            bool dup_e = false;
            for (uint32_t k = 0; k < n_en; k++) if (strcmp(en_exts[k], kAutoExts[a]) == 0) { dup_e = true; break; }
            if (!dup_e) en_exts[n_en++] = kAutoExts[a];
        }

        bool has_feats = vbr_u8(&rd) != 0;
        VkPhysicalDeviceFeatures feats;
        memset(&feats, 0, sizeof(feats));
        if (has_feats) {
            vbr_get_bytes(&rd, &feats, sizeof(feats));
            mask_device_features(pd, &feats);
        }
        /* Required by BC4/BC5 storage image compute decompression on hosts lacking HW BC */
        if (!pd->host_has_bc && pd->host_features.shaderStorageImageExtendedFormats) {
            feats.shaderStorageImageExtendedFormats = VK_TRUE;
            has_feats = true;
        }

        uint32_t n_pf = vbr_u32(&rd);
        void *pf_nodes[64] = {0};
        uint32_t n_pf_valid = 0;
        void *pnext_head = NULL;
        VkBaseOutStructure *pnext_tail = NULL;
        for (uint32_t i = 0; i < n_pf; i++) {
            VkStructureType st = (VkStructureType)vbr_u32(&rd);
            uint32_t blen = vbr_u32(&rd);
            const void *body = vbr_get_ptr(&rd, blen);
            size_t ssz = physdev_ext_struct_size(st);
            if (body && ssz > 16 && blen == ssz - 16 && n_pf_valid < 64) {
                void *node = calloc(1, ssz);
                if (node) {
                    VkBaseOutStructure *b = (VkBaseOutStructure *)node;
                    b->sType = st;
                    memcpy((uint8_t *)node + 16, body, blen);
                    if (!pnext_head) pnext_head = node;
                    else pnext_tail->pNext = b;
                    pnext_tail = b;
                    pf_nodes[n_pf_valid++] = node;
                }
            }
        }

        /* Request HIGH global GPU queue priority on Mali/mobile drivers that permit it
         * (verified VK_SUCCESS on Dimensity/Mali-G710), retrying cleanly without it if denied. */
        bool has_global_prio = pd_has_ext(pd, "VK_EXT_global_priority");
        VkDeviceQueueGlobalPriorityCreateInfoEXT qprio_ci = {
            .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_GLOBAL_PRIORITY_CREATE_INFO_EXT,
            .pNext = NULL,
            .globalPriority = VK_QUEUE_GLOBAL_PRIORITY_HIGH_EXT,
        };
        bool used_high_prio = false;
        if (has_global_prio && qci_cnt > 0u) {
            for (uint32_t i = 0; i < qci_cnt; i++) qcis[i].pNext = &qprio_ci;
            used_high_prio = true;
        }

        VkDeviceCreateInfo dci = {
            .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
            .pNext = pnext_head,
            .queueCreateInfoCount = qci_cnt,
            .pQueueCreateInfos = qcis,
            .enabledExtensionCount = n_en,
            .ppEnabledExtensionNames = n_en ? en_exts : NULL,
            .pEnabledFeatures = has_feats ? &feats : NULL,
        };
        VkDevice vk_dev = VK_NULL_HANDLE;
        VkResult r = pd->inst->vkCreateDevice(pd->vk_pd, &dci, NULL, &vk_dev);
        if (r != VK_SUCCESS && used_high_prio) {
            for (uint32_t i = 0; i < qci_cnt; i++) qcis[i].pNext = NULL;
            used_high_prio = false;
            r = pd->inst->vkCreateDevice(pd->vk_pd, &dci, NULL, &vk_dev);
        }

        uint32_t total_queues = 0u;
        for (uint32_t i = 0; i < qci_cnt; i++) total_queues += qcis[i].queueCount;

        for (uint32_t i = 0; i < n_pf_valid; i++) free(pf_nodes[i]);
        for (uint32_t i = 0; i < req_ec; i++) free(owned_exts[i]);
        free(owned_exts);
        free(en_exts);
        for (uint32_t i = 0; i < qci_cnt; i++) free(prios[i]);
        free(prios);
        free(qcis);
        if (r != VK_SUCCESS) return r;

        HostDevice *hdev = (HostDevice *)calloc(1, sizeof(*hdev));
        if (!hdev) return VK_ERROR_OUT_OF_HOST_MEMORY;
        hdev->vk_dev = vk_dev;
        hdev->pd = pd;
        hdev->graphics_qfam = first_qfam;
        hdev->has_ahb_ext = pd_has_ext(pd, "VK_ANDROID_external_memory_android_hardware_buffer");
        hdev->has_dmabuf_ext = pd_has_ext(pd, "VK_EXT_external_memory_dma_buf");
        hdev->has_ext_mem_fd = pd_has_ext(pd, "VK_KHR_external_memory_fd") || hdev->has_ahb_ext;
        hdev->use_ahb_opaque_fd = !pd->host_native_opaque_fd && hdev->has_ahb_ext;
        hdev->has_drm_mod_ext = pd_has_ext(pd, "VK_EXT_image_drm_format_modifier");
        hdev->has_ext_fence_fd = pd_has_ext(pd, "VK_KHR_external_fence_fd");
        hdev->has_ext_sem_fd = pd_has_ext(pd, "VK_KHR_external_semaphore_fd");
        pthread_mutex_init(&hdev->internal_q_lock, NULL);
        pthread_mutex_init(&hdev->bcn_submit_lock, NULL);
        pthread_mutex_init(&hdev->stream_seq_mu, NULL);
        pthread_condattr_t seq_attr;
        pthread_condattr_init(&seq_attr);
        pthread_condattr_setclock(&seq_attr, CLOCK_MONOTONIC);
        pthread_cond_init(&hdev->stream_seq_cv, &seq_attr);
        pthread_condattr_destroy(&seq_attr);
        atomic_init(&hdev->stream_done_seq, 0ull);
        atomic_init(&hdev->stream_seq_waiters, 0u);
        atomic_init(&hdev->closing, 0u);
        pthread_mutex_init(&hdev->disk_cache_lock, NULL);
        atomic_init(&hdev->pipelines_since_save, 0u);
        atomic_init(&hdev->coherent_ahb_allocs, 0u);
        atomic_init(&hdev->blob_ahb_allocs, 0u);
        atomic_init(&hdev->shadow_memfd_allocs, 0u);
        atomic_init(&hdev->next_mem_log_bytes, 256ull * 1024ull * 1024ull);
        atomic_init(&hdev->bc_img_capped, 0u);
        hdev->bcn_max_dim = host_parse_bcn_max_dim(pd->host_has_bc);

        PFN_vkGetDeviceProcAddr gdpa = pd->inst->vkGetDeviceProcAddr;
        #define LD(f) hdev->f = (PFN_##f)gdpa(vk_dev, #f)
        LD(vkDestroyDevice); LD(vkGetDeviceQueue); LD(vkGetDeviceQueue2);
        LD(vkQueueSubmit); LD(vkQueueWaitIdle); LD(vkDeviceWaitIdle);
        LD(vkCreateFence); LD(vkDestroyFence); LD(vkResetFences); LD(vkGetFenceStatus); LD(vkWaitForFences);
        LD(vkGetFenceFdKHR);
        LD(vkCreateSemaphore); LD(vkDestroySemaphore);
        LD(vkGetSemaphoreCounterValue); LD(vkWaitSemaphores); LD(vkSignalSemaphore);
        LD(vkImportSemaphoreFdKHR);
        LD(vkCreateEvent); LD(vkDestroyEvent); LD(vkGetEventStatus); LD(vkSetEvent); LD(vkResetEvent);
        LD(vkAllocateMemory); LD(vkFreeMemory); LD(vkMapMemory); LD(vkUnmapMemory);
        LD(vkFlushMappedMemoryRanges); LD(vkInvalidateMappedMemoryRanges); LD(vkGetDeviceMemoryCommitment);
        LD(vkGetMemoryFdKHR);
        hdev->vkGetAhbProps = (PFN_vkGetAndroidHardwareBufferPropertiesANDROID)gdpa(vk_dev, "vkGetAndroidHardwareBufferPropertiesANDROID");
        hdev->vkGetMemoryAhb = (PFN_vkGetMemoryAndroidHardwareBufferANDROID)gdpa(vk_dev, "vkGetMemoryAndroidHardwareBufferANDROID");
        unsigned long long guest_dl_mib = 0ull;
        for (uint32_t h = 0; h < pd->guest_mem_props.memoryHeapCount; h++) {
            if (pd->guest_mem_props.memoryHeaps[h].flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT) {
                unsigned long long mib = (unsigned long long)(pd->guest_mem_props.memoryHeaps[h].size / (1024ull * 1024ull));
                if (mib > guest_dl_mib) guest_dl_mib = mib;
            }
        }
        fprintf(stderr, "[vk-host] VkDevice ready on %s (queues=%u global_prio=%s export_ahb=%s dl_heap=%lluMiB bcn_max_dim=%u)\n",
                pd->host_props.deviceName, total_queues,
                used_high_prio ? "HIGH" : "default",
                (hdev->has_ahb_ext && hdev->vkGetMemoryAhb && g_ahb_get_native_handle) ? "yes" : "no",
                guest_dl_mib, (unsigned)hdev->bcn_max_dim);
        fflush(stderr);
        LD(vkCreateBuffer); LD(vkDestroyBuffer); LD(vkGetBufferMemoryRequirements); LD(vkGetBufferMemoryRequirements2);
        LD(vkBindBufferMemory); LD(vkBindBufferMemory2); LD(vkGetBufferDeviceAddress);
        LD(vkCreateBufferView); LD(vkDestroyBufferView);
        LD(vkCreateImage); LD(vkDestroyImage); LD(vkGetImageMemoryRequirements); LD(vkGetImageMemoryRequirements2);
        LD(vkGetImageSubresourceLayout); LD(vkBindImageMemory); LD(vkBindImageMemory2);
        LD(vkCreateImageView); LD(vkDestroyImageView); LD(vkCreateSampler); LD(vkDestroySampler);
        LD(vkCreateShaderModule); LD(vkDestroyShaderModule);
        LD(vkCreatePipelineCache); LD(vkDestroyPipelineCache); LD(vkGetPipelineCacheData); LD(vkMergePipelineCaches);
        LD(vkCreatePipelineLayout); LD(vkDestroyPipelineLayout);
        LD(vkCreateGraphicsPipelines); LD(vkCreateComputePipelines); LD(vkDestroyPipeline);
        LD(vkCreateDescriptorSetLayout); LD(vkDestroyDescriptorSetLayout);
        LD(vkCreateDescriptorPool); LD(vkDestroyDescriptorPool); LD(vkResetDescriptorPool);
        LD(vkAllocateDescriptorSets); LD(vkFreeDescriptorSets); LD(vkUpdateDescriptorSets);
        LD(vkCreateRenderPass); LD(vkCreateRenderPass2); LD(vkDestroyRenderPass);
        LD(vkCreateFramebuffer); LD(vkDestroyFramebuffer);
        LD(vkCreateQueryPool); LD(vkDestroyQueryPool); LD(vkGetQueryPoolResults); LD(vkResetQueryPool);
        LD(vkCreateCommandPool); LD(vkDestroyCommandPool); LD(vkResetCommandPool); LD(vkTrimCommandPool);
        LD(vkAllocateCommandBuffers); LD(vkFreeCommandBuffers);
        LD(vkBeginCommandBuffer); LD(vkEndCommandBuffer); LD(vkResetCommandBuffer);
        LD(vkCmdBindPipeline); LD(vkCmdSetViewport); LD(vkCmdSetScissor);
        LD(vkCmdSetLineWidth); LD(vkCmdSetDepthBias); LD(vkCmdSetBlendConstants); LD(vkCmdSetDepthBounds);
        LD(vkCmdSetStencilCompareMask); LD(vkCmdSetStencilWriteMask); LD(vkCmdSetStencilReference);
        LD(vkCmdBindDescriptorSets); LD(vkCmdBindIndexBuffer); LD(vkCmdBindVertexBuffers);
        LD(vkCmdDraw); LD(vkCmdDrawIndexed); LD(vkCmdDrawIndirect); LD(vkCmdDrawIndexedIndirect);
        LD(vkCmdDrawIndirectCount); LD(vkCmdDrawIndexedIndirectCount);
        LD(vkCmdDispatch); LD(vkCmdDispatchIndirect);
        LD(vkCmdCopyBuffer); LD(vkCmdCopyImage); LD(vkCmdBlitImage);
        LD(vkCmdCopyBufferToImage); LD(vkCmdCopyImageToBuffer);
        LD(vkCmdUpdateBuffer); LD(vkCmdFillBuffer);
        LD(vkCmdClearColorImage); LD(vkCmdClearDepthStencilImage); LD(vkCmdClearAttachments);
        LD(vkCmdResolveImage); LD(vkCmdSetEvent); LD(vkCmdResetEvent); LD(vkCmdWaitEvents);
        LD(vkCmdPipelineBarrier); LD(vkCmdBeginQuery); LD(vkCmdEndQuery); LD(vkCmdResetQueryPool);
        LD(vkCmdWriteTimestamp); LD(vkCmdCopyQueryPoolResults); LD(vkCmdPushConstants);
        LD(vkCmdBeginRenderPass); LD(vkCmdBeginRenderPass2);
        LD(vkCmdNextSubpass); LD(vkCmdNextSubpass2);
        LD(vkCmdEndRenderPass); LD(vkCmdEndRenderPass2); LD(vkCmdExecuteCommands);
        LD(vkCmdBindTransformFeedbackBuffersEXT); LD(vkCmdBeginTransformFeedbackEXT); LD(vkCmdEndTransformFeedbackEXT);
        LD(vkCmdBeginQueryIndexedEXT); LD(vkCmdEndQueryIndexedEXT); LD(vkCmdDrawIndirectByteCountEXT);
        #undef LD

        /* KHR/EXT fallbacks for Vulkan 1.1 drivers exposing them via extension names */
        if (!hdev->vkGetSemaphoreCounterValue) hdev->vkGetSemaphoreCounterValue = (PFN_vkGetSemaphoreCounterValue)gdpa(vk_dev, "vkGetSemaphoreCounterValueKHR");
        if (!hdev->vkWaitSemaphores) hdev->vkWaitSemaphores = (PFN_vkWaitSemaphores)gdpa(vk_dev, "vkWaitSemaphoresKHR");
        if (!hdev->vkSignalSemaphore) hdev->vkSignalSemaphore = (PFN_vkSignalSemaphore)gdpa(vk_dev, "vkSignalSemaphoreKHR");
        if (!hdev->vkGetBufferDeviceAddress) hdev->vkGetBufferDeviceAddress = (PFN_vkGetBufferDeviceAddress)gdpa(vk_dev, "vkGetBufferDeviceAddressKHR");
        if (!hdev->vkCreateRenderPass2) hdev->vkCreateRenderPass2 = (PFN_vkCreateRenderPass2)gdpa(vk_dev, "vkCreateRenderPass2KHR");
        if (!hdev->vkCmdBeginRenderPass2) hdev->vkCmdBeginRenderPass2 = (PFN_vkCmdBeginRenderPass2)gdpa(vk_dev, "vkCmdBeginRenderPass2KHR");
        if (!hdev->vkCmdNextSubpass2) hdev->vkCmdNextSubpass2 = (PFN_vkCmdNextSubpass2)gdpa(vk_dev, "vkCmdNextSubpass2KHR");
        if (!hdev->vkCmdEndRenderPass2) hdev->vkCmdEndRenderPass2 = (PFN_vkCmdEndRenderPass2)gdpa(vk_dev, "vkCmdEndRenderPass2KHR");
        if (!hdev->vkCmdDrawIndirectCount) hdev->vkCmdDrawIndirectCount = (PFN_vkCmdDrawIndirectCount)gdpa(vk_dev, "vkCmdDrawIndirectCountKHR");
        if (!hdev->vkCmdDrawIndexedIndirectCount) hdev->vkCmdDrawIndexedIndirectCount = (PFN_vkCmdDrawIndexedIndirectCount)gdpa(vk_dev, "vkCmdDrawIndexedIndirectCountKHR");
        if (!hdev->vkResetQueryPool) hdev->vkResetQueryPool = (PFN_vkResetQueryPool)gdpa(vk_dev, "vkResetQueryPoolEXT");

        if (hdev->vkGetDeviceQueue) hdev->vkGetDeviceQueue(vk_dev, first_qfam, 0, &hdev->internal_queue);
        if (!pd->host_has_bc) {
            /* A failed compute decoder must never send raw BC blocks into an expanded
             * RGBA image. The guest has already been promised textureCompressionBC. */
            VkResult bc_result = lunet_bcn_init(vk_dev, gdpa, &hdev->bcn_ctx);
            if (bc_result != VK_SUCCESS || !hdev->bcn_ctx) {
                fprintf(stderr, "[vk-host] BCn compute initialization failed r=%d\n", (int)bc_result);
                destroy_host_device(hdev);
                return bc_result != VK_SUCCESS ? bc_result : VK_ERROR_FEATURE_NOT_PRESENT;
            }
            if (!getenv("LUNET_VK_BRIDGE_BCN_NO_STAGING")) {
                lunet_bcn_enable_staging(hdev->bcn_ctx, &pd->host_mem_props);
            }
        }
        host_pipeline_cache_load(hdev);

        uint64_t dev_id = ht_alloc(&sess->ht, HT_DEVICE, (uint64_t)vk_dev, hdev);
        vbb_put_u64(rep, dev_id);
        return VK_SUCCESS;
    }

    case OP_DESTROY_DEVICE: {
        void *aux = NULL;
        if (ht_remove(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &aux) && aux) {
            destroy_host_device((HostDevice *)aux);
        }
        return VK_SUCCESS;
    }

    case OP_GET_DEVICE_QUEUE: {
        void *aux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &aux) || !aux) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)aux;
        uint32_t fl = vbr_u32(&rd), qf = vbr_u32(&rd), qi = vbr_u32(&rd);
        VkQueue q = VK_NULL_HANDLE;
        if (fl && hdev->vkGetDeviceQueue2) {
            VkDeviceQueueInfo2 info = { VK_STRUCTURE_TYPE_DEVICE_QUEUE_INFO_2, NULL, fl, qf, qi };
            hdev->vkGetDeviceQueue2(hdev->vk_dev, &info, &q);
        } else {
            hdev->vkGetDeviceQueue(hdev->vk_dev, qf, qi, &q);
        }
        uint64_t qid = ht_alloc(&sess->ht, HT_QUEUE, (uint64_t)q, hdev);
        vbb_put_u64(rep, qid);
        return VK_SUCCESS;
    }

    case OP_QUEUE_SUBMIT: {
        worker_set_role(1);
        void *daux = NULL;
        uint64_t vk_q = 0;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) ||
            !ht_get(&sess->ht, vbr_u64(&rd), HT_QUEUE, &vk_q, NULL))
            return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkFence vk_fence = (VkFence)ht_vk(&sess->ht, vbr_u64(&rd), HT_FENCE);
        uint64_t submit_lock_start = host_now_us();
        pthread_mutex_lock(&hdev->bcn_submit_lock);
        uint64_t submit_locked = host_now_us();
        host_stall_record(&g_stalls, STALL_SUBMIT_LOCK, submit_lock_start, submit_locked);
        host_maybe_gc_bcn(hdev);
        uint64_t bcn_before = atomic_load_explicit(&hdev->prof_bcn_afbc, memory_order_relaxed) +
                              atomic_load_explicit(&hdev->prof_bcn_direct, memory_order_relaxed);

        /* 1. Replay any inline descriptor updates + dirty command buffers */
        uint64_t sub_t0 = host_now_us();
        SubmitSummary cur_sum = {0};
        VkResult replay_result = VK_SUCCESS;
        uint32_t n_dirty = vbr_u32(&rd);
        for (uint32_t i = 0; i < n_dirty && !rd.err; i++) {
            VkCommandBuffer vk_cb = (VkCommandBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_CMD_BUF);
            uint32_t bfl = vbr_u32(&rd);
            bool has_inh = vbr_u8(&rd) != 0;
            VkCommandBufferInheritanceInfo inh;
            memset(&inh, 0, sizeof(inh));
            if (has_inh) {
                inh.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_INHERITANCE_INFO;
                inh.renderPass = (VkRenderPass)ht_vk(&sess->ht, vbr_u64(&rd), HT_RENDER_PASS);
                inh.subpass = vbr_u32(&rd);
                inh.framebuffer = (VkFramebuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_FRAMEBUFFER);
                inh.occlusionQueryEnable = vbr_u32(&rd);
                inh.queryFlags = vbr_u32(&rd);
                inh.pipelineStatistics = vbr_u32(&rd);
            }
            uint32_t desc_wc = vbr_u32(&rd);
            if (desc_wc > 0u) {
                uint32_t desc_blen = vbr_u32(&rd);
                const uint8_t *desc_ptr = (const uint8_t *)vbr_get_ptr(&rd, desc_blen);
                if (desc_ptr && !rd.err) {
                    VkBridgeReader drd;
                    vbr_init(&drd, desc_ptr, desc_blen);
                    apply_descriptor_updates(sess, hdev, &drd, desc_wc, false);
                }
            }
            uint32_t slen = vbr_u32(&rd);
            const uint8_t *sptr = (const uint8_t *)vbr_get_ptr(&rd, slen);
            if (replay_result == VK_SUCCESS) {
                replay_result = vk_cb && sptr
                    ? replay_command_buffer(sess, hdev, vk_cb, bfl, has_inh, &inh, sptr, slen, &cur_sum)
                    : VK_ERROR_DEVICE_LOST;
            }
        }
        uint64_t sub_t1 = host_now_us();
        cur_sum.submit_idx = atomic_load_explicit(&hdev->prof_submits, memory_order_relaxed) + 1u;
        cur_sum.replay_us = (uint32_t)(sub_t1 - sub_t0);
        hdev->recent_submits[hdev->recent_submit_pos++ & 3u] = cur_sum;

        /* 2. Build VkSubmitInfo array (stack fast path eliminates per-submit heap churn) */
        uint32_t scnt = vbr_u32(&rd);
        VkSubmitInfo stack_sis[4];
        VkTimelineSemaphoreSubmitInfo stack_tsis[4];
        VkSemaphore stack_ws[16], stack_ss[16];
        VkPipelineStageFlags stack_wm[16];
        VkCommandBuffer stack_cbs[16];
        uint64_t stack_wv[16], stack_sv[16];
        uint32_t used_w = 0, used_cb = 0, used_s = 0, used_wv = 0, used_sv = 0;

        VkSubmitInfo *sis = (scnt <= 4u) ? stack_sis : (VkSubmitInfo *)calloc(scnt, sizeof(*sis));
        VkTimelineSemaphoreSubmitInfo *tsis = (scnt <= 4u) ? stack_tsis : (VkTimelineSemaphoreSubmitInfo *)calloc(scnt, sizeof(*tsis));
        if (scnt > 0u && scnt <= 4u) {
            memset(sis, 0, scnt * sizeof(*sis));
            memset(tsis, 0, scnt * sizeof(*tsis));
        }
        void *stack_free[16];
        void **to_free = (scnt <= 2u) ? stack_free : (void **)calloc(scnt * 6u, sizeof(void *));
        uint32_t n_free = 0;

        for (uint32_t i = 0; i < scnt && !rd.err; i++) {
            sis[i].sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
            uint32_t wc = vbr_u32(&rd);
            if (wc) {
                VkSemaphore *ws;
                VkPipelineStageFlags *wm;
                if (used_w + wc <= 16u) {
                    ws = &stack_ws[used_w];
                    wm = &stack_wm[used_w];
                    used_w += wc;
                } else {
                    ws = (VkSemaphore *)malloc(wc * sizeof(*ws));
                    wm = (VkPipelineStageFlags *)malloc(wc * sizeof(*wm));
                    to_free[n_free++] = ws; to_free[n_free++] = wm;
                }
                for (uint32_t j = 0; j < wc; j++) {
                    ws[j] = (VkSemaphore)ht_vk(&sess->ht, vbr_u64(&rd), HT_SEMAPHORE);
                    wm[j] = vbr_u32(&rd);
                }
                sis[i].waitSemaphoreCount = wc;
                sis[i].pWaitSemaphores = ws;
                sis[i].pWaitDstStageMask = wm;
            }
            uint32_t cbc = vbr_u32(&rd);
            if (cbc) {
                VkCommandBuffer *cbs;
                if (used_cb + cbc <= 16u) {
                    cbs = &stack_cbs[used_cb];
                    used_cb += cbc;
                } else {
                    cbs = (VkCommandBuffer *)malloc(cbc * sizeof(*cbs));
                    to_free[n_free++] = cbs;
                }
                for (uint32_t j = 0; j < cbc; j++)
                    cbs[j] = (VkCommandBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_CMD_BUF);
                sis[i].commandBufferCount = cbc;
                sis[i].pCommandBuffers = cbs;
            }
            uint32_t sigc = vbr_u32(&rd);
            if (sigc) {
                VkSemaphore *ss;
                if (used_s + sigc <= 16u) {
                    ss = &stack_ss[used_s];
                    used_s += sigc;
                } else {
                    ss = (VkSemaphore *)malloc(sigc * sizeof(*ss));
                    to_free[n_free++] = ss;
                }
                for (uint32_t j = 0; j < sigc; j++)
                    ss[j] = (VkSemaphore)ht_vk(&sess->ht, vbr_u64(&rd), HT_SEMAPHORE);
                sis[i].signalSemaphoreCount = sigc;
                sis[i].pSignalSemaphores = ss;
            }
            if (vbr_u8(&rd)) {
                tsis[i].sType = VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO;
                uint32_t wvc = vbr_u32(&rd);
                if (wvc) {
                    uint64_t *wv;
                    if (used_wv + wvc <= 16u) {
                        wv = &stack_wv[used_wv];
                        used_wv += wvc;
                    } else {
                        wv = (uint64_t *)malloc(wvc * 8u);
                        to_free[n_free++] = wv;
                    }
                    vbr_get_bytes(&rd, wv, wvc * 8u);
                    tsis[i].waitSemaphoreValueCount = wvc;
                    tsis[i].pWaitSemaphoreValues = wv;
                }
                uint32_t svc = vbr_u32(&rd);
                if (svc) {
                    uint64_t *sv;
                    if (used_sv + svc <= 16u) {
                        sv = &stack_sv[used_sv];
                        used_sv += svc;
                    } else {
                        sv = (uint64_t *)malloc(svc * 8u);
                        to_free[n_free++] = sv;
                    }
                    vbr_get_bytes(&rd, sv, svc * 8u);
                    tsis[i].signalSemaphoreValueCount = svc;
                    tsis[i].pSignalSemaphoreValues = sv;
                }
                sis[i].pNext = &tsis[i];
            }
        }
        uint64_t submit_seq = (!rd.err && rd.pos + 8u <= rd.len) ? vbr_u64(&rd) : 0ull;
        uint64_t sub_t2 = host_now_us();
        bool lock_q = ((VkQueue)vk_q == hdev->internal_queue);
        if (lock_q) pthread_mutex_lock(&hdev->internal_q_lock);
        uint64_t driver_start = lock_q ? host_now_us() : sub_t2;
        /* Finish the normal cleanup and sequence notification on a failed replay too. */
        VkResult r = rd.err ? VK_ERROR_DEVICE_LOST : replay_result;
        if (r == VK_SUCCESS) {
            r = hdev->vkQueueSubmit((VkQueue)vk_q, scnt, scnt ? sis : NULL, vk_fence);
        }
        uint64_t driver_end = host_now_us();
        if (lock_q) pthread_mutex_unlock(&hdev->internal_q_lock);
        pthread_mutex_unlock(&hdev->bcn_submit_lock);
        uint64_t sub_t3 = host_now_us();
        if (lock_q) host_stall_record(&g_stalls, STALL_SUBMIT_QUEUE_LOCK, sub_t2, driver_start);
        host_stall_record(&g_stalls, STALL_SUBMIT_DRIVER, driver_start, driver_end);
        uint64_t bcn_after = atomic_load_explicit(&hdev->prof_bcn_afbc, memory_order_relaxed) +
                             atomic_load_explicit(&hdev->prof_bcn_direct, memory_order_relaxed);
        if (r != VK_SUCCESS &&
            atomic_fetch_add_explicit(&hdev->err_log_count, 1u, memory_order_relaxed) < 16u) {
            fprintf(stderr,
                    "[vk-host] ERROR vkQueueSubmit r=%d submit=#%" PRIu64 " bcn_in_submit=%" PRIu64
                    " total_bcn=%" PRIu64 " pools=%zu views=%zu replay=%.1fms vk=%.1fms\n",
                    (int)r,
                    atomic_load_explicit(&hdev->prof_submits, memory_order_relaxed) + 1u,
                    bcn_after - bcn_before, bcn_after,
                    hdev->bcn_ctx ? lunet_bcn_pool_count(hdev->bcn_ctx) : 0u,
                    hdev->bcn_ctx ? lunet_bcn_pending_view_count(hdev->bcn_ctx) : 0u,
                    (double)(sub_t1 - sub_t0) / 1000.0,
                    (double)(sub_t3 - sub_t2) / 1000.0);
            fflush(stderr);
            if (r == VK_ERROR_DEVICE_LOST &&
                atomic_load_explicit(&hdev->err_log_count, memory_order_relaxed) == 1u) {
                host_log_recent_submits(hdev);
            }
        }
        host_dev_advance_seq(hdev, submit_seq);
        atomic_fetch_add_explicit(&hdev->prof_submits, 1u, memory_order_relaxed);
        atomic_fetch_add_explicit(&hdev->prof_submit_replay_us, sub_t1 - sub_t0, memory_order_relaxed);
        atomic_fetch_add_explicit(&hdev->prof_submit_vk_us, sub_t3 - sub_t2, memory_order_relaxed);
        for (uint32_t i = 0; i < n_free; i++) free(to_free[i]);
        if (to_free != stack_free) free(to_free);
        if (tsis != stack_tsis) free(tsis);
        if (sis != stack_sis) free(sis);
        return r;
    }

    case OP_QUEUE_WAIT_IDLE: {
        uint64_t vk_q = 0; void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_QUEUE, &vk_q, &daux) || !daux) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        pthread_mutex_lock(&hdev->bcn_submit_lock);
        bool lock_q = ((VkQueue)vk_q == hdev->internal_queue);
        if (lock_q) pthread_mutex_lock(&hdev->internal_q_lock);
        uint64_t idle_start = host_now_us();
        VkResult r = hdev->vkQueueWaitIdle((VkQueue)vk_q);
        uint64_t idle_end = host_now_us();
        if (lock_q) pthread_mutex_unlock(&hdev->internal_q_lock);
        if (r == VK_SUCCESS && hdev->bcn_ctx) lunet_bcn_gc_views(hdev->bcn_ctx);
        pthread_mutex_unlock(&hdev->bcn_submit_lock);
        host_stall_record(&g_stalls, STALL_QUEUE_IDLE, idle_start, idle_end);
        return r;
    }

    case OP_DEVICE_WAIT_IDLE: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) || !daux) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        pthread_mutex_lock(&hdev->bcn_submit_lock);
        pthread_mutex_lock(&hdev->internal_q_lock);
        uint64_t idle_start = host_now_us();
        VkResult r = hdev->vkDeviceWaitIdle(hdev->vk_dev);
        uint64_t idle_end = host_now_us();
        pthread_mutex_unlock(&hdev->internal_q_lock);
        if (r == VK_SUCCESS && hdev->bcn_ctx) lunet_bcn_gc_views(hdev->bcn_ctx);
        pthread_mutex_unlock(&hdev->bcn_submit_lock);
        host_stall_record(&g_stalls, STALL_DEVICE_IDLE, idle_start, idle_end);
        return r;
    }

    case OP_CREATE_FENCE: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkFenceCreateInfo fci = { VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, NULL, vbr_u32(&rd) };
        VkFence f = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateFence(hdev->vk_dev, &fci, NULL, &f);
        if (r == VK_SUCCESS) vbb_put_u64(rep, ht_alloc(&sess->ht, HT_FENCE, (uint64_t)f, NULL));
        return r;
    }

    case OP_DESTROY_FENCE: {
        void *daux = NULL; uint64_t vk_f = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_FENCE, &vk_f, NULL)) {
            ((HostDevice *)daux)->vkDestroyFence(((HostDevice *)daux)->vk_dev, (VkFence)vk_f, NULL);
        }
        return VK_SUCCESS;
    }

    case OP_RESET_FENCES: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        uint32_t cnt = vbr_u32(&rd);
        VkFence stack_f[16];
        VkFence *fs = (cnt <= 16) ? stack_f : (VkFence *)malloc(cnt * sizeof(*fs));
        for (uint32_t i = 0; i < cnt; i++) fs[i] = (VkFence)ht_vk(&sess->ht, vbr_u64(&rd), HT_FENCE);
        uint64_t reset_seq = (!rd.err && rd.pos + 8u <= rd.len) ? vbr_u64(&rd) : 0ull;
        VkResult r = hdev->vkResetFences(hdev->vk_dev, cnt, fs);
        host_dev_advance_seq(hdev, reset_seq);
        if (fs != stack_f) free(fs);
        return r;
    }

    case OP_GET_FENCE_STATUS: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkFence f = (VkFence)ht_vk(&sess->ht, vbr_u64(&rd), HT_FENCE);
        atomic_fetch_add_explicit(&hdev->prof_get_fence, 1u, memory_order_relaxed);
        return hdev->vkGetFenceStatus(hdev->vk_dev, f);
    }

    case OP_WAIT_FOR_FENCES: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        uint32_t cnt = vbr_u32(&rd);
        VkFence stack_f[16];
        VkFence *fs = (cnt <= 16) ? stack_f : (VkFence *)malloc(cnt * sizeof(*fs));
        for (uint32_t i = 0; i < cnt; i++) fs[i] = (VkFence)ht_vk(&sess->ht, vbr_u64(&rd), HT_FENCE);
        VkBool32 waitAll = vbr_u32(&rd);
        uint64_t timeout = vbr_u64(&rd);
        uint64_t wait_seq = (!rd.err && rd.pos + 8u <= rd.len) ? vbr_u64(&rd) : 0ull;
        uint64_t deadline = lunet_deadline(timeout);
        VkResult r = host_dev_wait_seq(hdev, wait_seq, STALL_FENCE_SEQ, deadline);
        uint64_t wf_t0 = host_now_us();
        if (r == VK_SUCCESS)
            r = hdev->vkWaitForFences(hdev->vk_dev, cnt, fs, waitAll, lunet_remaining(deadline));
        uint64_t wf_elapsed_us = host_now_us() - wf_t0;
        atomic_fetch_add_explicit(&hdev->prof_wait_fences, 1u, memory_order_relaxed);
        atomic_fetch_add_explicit(&hdev->prof_wait_fences_us, wf_elapsed_us, memory_order_relaxed);
        if (r != VK_SUCCESS && r != VK_TIMEOUT) {
            uint32_t err_n = atomic_fetch_add_explicit(&hdev->err_log_count, 1u, memory_order_relaxed);
            if (err_n < 16u) {
                uint64_t total_bcn = atomic_load_explicit(&hdev->prof_bcn_afbc, memory_order_relaxed) +
                                     atomic_load_explicit(&hdev->prof_bcn_direct, memory_order_relaxed);
                fprintf(stderr,
                        "[vk-host] ERROR vkWaitForFences r=%d submits=%" PRIu64 " waitFences=%" PRIu64
                        " wait_ms=%.1f total_bcn=%" PRIu64 " pools=%zu views=%zu\n",
                        (int)r,
                        atomic_load_explicit(&hdev->prof_submits, memory_order_relaxed),
                        atomic_load_explicit(&hdev->prof_wait_fences, memory_order_relaxed),
                        (double)wf_elapsed_us / 1000.0,
                        total_bcn,
                        hdev->bcn_ctx ? lunet_bcn_pool_count(hdev->bcn_ctx) : 0u,
                        hdev->bcn_ctx ? lunet_bcn_pending_view_count(hdev->bcn_ctx) : 0u);
                fflush(stderr);
                if (err_n == 0u && r == VK_ERROR_DEVICE_LOST) {
                    host_log_recent_submits(hdev);
                }
            }
        }
        if (fs != stack_f) free(fs);
        return r;
    }

    case OP_CREATE_SEMAPHORE: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        uint32_t flags = vbr_u32(&rd);
        VkSemaphoreType st = (VkSemaphoreType)vbr_u32(&rd);
        uint64_t init_v = vbr_u64(&rd);
        VkSemaphoreTypeCreateInfo stci = { VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO, NULL, st, init_v };
        VkSemaphoreCreateInfo sci = {
            VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO,
            (st == VK_SEMAPHORE_TYPE_TIMELINE) ? &stci : NULL,
            flags,
        };
        VkSemaphore s = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateSemaphore(hdev->vk_dev, &sci, NULL, &s);
        if (r == VK_SUCCESS) vbb_put_u64(rep, ht_alloc(&sess->ht, HT_SEMAPHORE, (uint64_t)s, NULL));
        return r;
    }

    case OP_DESTROY_SEMAPHORE: {
        void *daux = NULL; uint64_t vk_s = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_SEMAPHORE, &vk_s, NULL)) {
            ((HostDevice *)daux)->vkDestroySemaphore(((HostDevice *)daux)->vk_dev, (VkSemaphore)vk_s, NULL);
        }
        return VK_SUCCESS;
    }

    case OP_GET_SEMAPHORE_COUNTER_VALUE: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkSemaphore s = (VkSemaphore)ht_vk(&sess->ht, vbr_u64(&rd), HT_SEMAPHORE);
        uint64_t val = 0;
        VkResult r = hdev->vkGetSemaphoreCounterValue
                         ? hdev->vkGetSemaphoreCounterValue(hdev->vk_dev, s, &val)
                         : VK_ERROR_FEATURE_NOT_PRESENT;
        if (r == VK_SUCCESS) vbb_put_u64(rep, val);
        return r;
    }

    case OP_WAIT_SEMAPHORES: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        uint32_t fl = vbr_u32(&rd), cnt = vbr_u32(&rd);
        VkSemaphore *ss = cnt ? (VkSemaphore *)malloc(cnt * sizeof(*ss)) : NULL;
        uint64_t *vs = cnt ? (uint64_t *)malloc(cnt * 8u) : NULL;
        for (uint32_t i = 0; i < cnt; i++) {
            ss[i] = (VkSemaphore)ht_vk(&sess->ht, vbr_u64(&rd), HT_SEMAPHORE);
            vs[i] = vbr_u64(&rd);
        }
        uint64_t timeout = vbr_u64(&rd);
        VkSemaphoreWaitInfo wi = { VK_STRUCTURE_TYPE_SEMAPHORE_WAIT_INFO, NULL, fl, cnt, ss, vs };
        VkResult r = hdev->vkWaitSemaphores ? hdev->vkWaitSemaphores(hdev->vk_dev, &wi, timeout) : VK_ERROR_FEATURE_NOT_PRESENT;
        free(ss); free(vs);
        return r;
    }

    case OP_SIGNAL_SEMAPHORE: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkSemaphoreSignalInfo si = {
            VK_STRUCTURE_TYPE_SEMAPHORE_SIGNAL_INFO, NULL,
            (VkSemaphore)ht_vk(&sess->ht, vbr_u64(&rd), HT_SEMAPHORE), vbr_u64(&rd)
        };
        return hdev->vkSignalSemaphore ? hdev->vkSignalSemaphore(hdev->vk_dev, &si) : VK_ERROR_FEATURE_NOT_PRESENT;
    }

    case OP_CREATE_EVENT: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkEventCreateInfo eci = { VK_STRUCTURE_TYPE_EVENT_CREATE_INFO, NULL, vbr_u32(&rd) };
        VkEvent ev = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateEvent(hdev->vk_dev, &eci, NULL, &ev);
        if (r == VK_SUCCESS) vbb_put_u64(rep, ht_alloc(&sess->ht, HT_EVENT, (uint64_t)ev, NULL));
        return r;
    }

    case OP_DESTROY_EVENT: {
        void *daux = NULL; uint64_t vk_e = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_EVENT, &vk_e, NULL)) {
            ((HostDevice *)daux)->vkDestroyEvent(((HostDevice *)daux)->vk_dev, (VkEvent)vk_e, NULL);
        }
        return VK_SUCCESS;
    }

    case OP_GET_EVENT_STATUS:
    case OP_SET_EVENT:
    case OP_RESET_EVENT: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkEvent ev = (VkEvent)ht_vk(&sess->ht, vbr_u64(&rd), HT_EVENT);
        if (opcode == OP_GET_EVENT_STATUS) return hdev->vkGetEventStatus(hdev->vk_dev, ev);
        if (opcode == OP_SET_EVENT) return hdev->vkSetEvent(hdev->vk_dev, ev);
        return hdev->vkResetEvent(hdev->vk_dev, ev);
    }

    /* ---------- Zero-Copy Memory Allocation (AHB BLOB + memfd fallback) ---------- */
    case OP_ALLOCATE_MEMORY: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) || !daux) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        HostPhysDev *pd = hdev->pd;

        VkDeviceSize alloc_size = vbr_u64(&rd);
        uint32_t guest_mtype = vbr_u32(&rd);
        uint64_t ded_img_id = vbr_u64(&rd);
        uint64_t ded_buf_id = vbr_u64(&rd);
        uint32_t alloc_flags = vbr_u32(&rd);
        uint32_t export_handle_types = (rd.pos + 4u <= rd.len) ? vbr_u32(&rd) : 0u;
        uint32_t import_handle_type  = (rd.pos + 4u <= rd.len) ? vbr_u32(&rd) : 0u;
        bool is_ext_mem = (export_handle_types != 0u || import_handle_type != 0u);
        if (export_handle_types != 0u) {
            if ((export_handle_types & ~VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT) != 0u ||
                !hdev->has_ext_mem_fd) {
                return VK_ERROR_INVALID_EXTERNAL_HANDLE;
            }
        }
        if (import_handle_type != 0u) {
            if (import_handle_type != VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT ||
                !hdev->has_ext_mem_fd || in_nfds < 1u || !in_fds || in_fds[0] < 0) {
                return VK_ERROR_INVALID_EXTERNAL_HANDLE;
            }
        }

        if (guest_mtype >= pd->guest_mem_props.memoryTypeCount) return VK_ERROR_OUT_OF_DEVICE_MEMORY;
        VkMemoryPropertyFlags gflags = pd->guest_mem_props.memoryTypes[guest_mtype].propertyFlags;
        uint32_t host_mtype = pd->has_synth_dev_local
                                  ? (guest_mtype == 0 ? pd->synth_host_mtype : guest_mtype - 1u)
                                  : guest_mtype;
        bool want_host_vis = (gflags & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT) != 0;
        bool want_coherent = (gflags & VK_MEMORY_PROPERTY_HOST_COHERENT_BIT) != 0;
        bool want_cached   = (gflags & VK_MEMORY_PROPERTY_HOST_CACHED_BIT) != 0;

        HostMemory *hm = (HostMemory *)calloc(1, sizeof(*hm));
        if (!hm) return VK_ERROR_OUT_OF_HOST_MEMORY;
        hm->shadow_fd = -1;
        hm->size = alloc_size;
        hm->hdev = hdev;

        VkDeviceMemory vk_mem = VK_NULL_HANDLE;
        int export_fd = -1;

        /* Path 0: Hardware-coherent native allocation exported as AHB (e.g. Mali mtype[0]).
         * Avoids AHB BLOB import landing on non-coherent mtype[1] and eliminates per-submit
         * DMA_BUF_IOCTL_SYNC overhead on the guest. */
        bool host_mtype_coherent = (pd->host_mem_props.memoryTypes[host_mtype].propertyFlags &
                                    VK_MEMORY_PROPERTY_HOST_COHERENT_BIT) != 0;
        if (!is_ext_mem && want_host_vis && want_coherent && !want_cached && host_mtype_coherent &&
            ded_img_id == 0 && ded_buf_id == 0 && hdev->has_ahb_ext && hdev->vkGetMemoryAhb &&
            g_ahb_get_native_handle && alloc_size > 0 && alloc_size <= 0x7FFFF000ull) {
            VkMemoryAllocateFlagsInfo afi = {
                .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO,
                .flags = alloc_flags,
            };
            VkExportMemoryAllocateInfo emai = {
                .sType = VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO,
                .pNext = alloc_flags ? &afi : NULL,
                .handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_ANDROID_HARDWARE_BUFFER_BIT_ANDROID,
            };
            VkMemoryAllocateInfo mai = {
                .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                .pNext = &emai,
                .allocationSize = alloc_size,
                .memoryTypeIndex = host_mtype,
            };
            if (hdev->vkAllocateMemory(hdev->vk_dev, &mai, NULL, &vk_mem) == VK_SUCCESS) {
                VkMemoryGetAndroidHardwareBufferInfoANDROID get_info = {
                    .sType = VK_STRUCTURE_TYPE_MEMORY_GET_ANDROID_HARDWARE_BUFFER_INFO_ANDROID,
                    .memory = vk_mem,
                };
                AHardwareBuffer *ahb = NULL;
                if (hdev->vkGetMemoryAhb(hdev->vk_dev, &get_info, &ahb) == VK_SUCCESS && ahb) {
                    const bridge_native_handle_t *nh = g_ahb_get_native_handle(ahb);
                    int data_fd = -1;
                    off_t data_sz = 0;
                    if (nh && nh->numFds > 0) {
                        for (int fi = 0; fi < nh->numFds; fi++) {
                            off_t sz = lseek(nh->data[fi], 0, SEEK_END);
                            if (sz >= (off_t)alloc_size) {
                                data_fd = nh->data[fi];
                                data_sz = sz;
                                break;
                            }
                        }
                    }
                    if (data_fd >= 0) {
                        export_fd = dup(data_fd);
                        if (export_fd >= 0) {
                            hm->kind = VK_BRIDGE_MEM_DMABUF;
                            hm->ahb = ahb;
                            hm->vk_mem = vk_mem;
                            hm->map_size = (VkDeviceSize)data_sz;
                            hm->is_coherent = true;
                            atomic_fetch_add_explicit(&hdev->coherent_ahb_allocs, 1u, memory_order_relaxed);
                        }
                    }
                    if (export_fd < 0) {
                        AHardwareBuffer_release(ahb);
                    }
                }
                if (export_fd < 0) {
                    hdev->vkFreeMemory(hdev->vk_dev, vk_mem, NULL);
                    vk_mem = VK_NULL_HANDLE;
                }
            }
        }

        /* Path 1: Zero-copy AHB FORMAT_BLOB -> dma-buf FD for host-visible allocations */
        if (!is_ext_mem && !vk_mem && want_host_vis && ded_img_id == 0 && hdev->has_ahb_ext && hdev->vkGetAhbProps &&
            g_ahb_get_native_handle && alloc_size > 0 && alloc_size <= 0x7FFFF000ull) {
            VkDeviceSize ahb_sz = (alloc_size + 4095ull) & ~4095ull;
            AHardwareBuffer *ahb = NULL;
            uint64_t usage_try[2];
            int n_try = 1;
            if (want_coherent && !want_cached) {
                usage_try[0] = AHARDWAREBUFFER_USAGE_CPU_WRITE_RARELY | AHARDWAREBUFFER_USAGE_CPU_READ_RARELY |
                               AHARDWAREBUFFER_USAGE_GPU_DATA_BUFFER;
                usage_try[1] = AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN | AHARDWAREBUFFER_USAGE_CPU_READ_OFTEN |
                               AHARDWAREBUFFER_USAGE_GPU_DATA_BUFFER;
                n_try = 2;
            } else {
                usage_try[0] = AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN | AHARDWAREBUFFER_USAGE_CPU_READ_OFTEN |
                               AHARDWAREBUFFER_USAGE_GPU_DATA_BUFFER;
            }

            for (int t = 0; t < n_try && !vk_mem; t++) {
                AHardwareBuffer_Desc desc = {
                    .width = (uint32_t)ahb_sz,
                    .height = 1,
                    .layers = 1,
                    .format = AHARDWAREBUFFER_FORMAT_BLOB,
                    .usage = usage_try[t],
                };
                if (AHardwareBuffer_allocate(&desc, &ahb) != 0 || !ahb) continue;

                const bridge_native_handle_t *nh = g_ahb_get_native_handle(ahb);
                int data_fd = -1;
                off_t data_sz = 0;
                if (nh && nh->numFds > 0) {
                    for (int fi = 0; fi < nh->numFds; fi++) {
                        off_t sz = lseek(nh->data[fi], 0, SEEK_END);
                        if (sz >= (off_t)ahb_sz) {
                            data_fd = nh->data[fi];
                            data_sz = sz;
                            break;
                        }
                    }
                }
                if (data_fd < 0) {
                    AHardwareBuffer_release(ahb);
                    ahb = NULL;
                    continue;
                }

                VkAndroidHardwareBufferPropertiesANDROID ahbp = {
                    .sType = VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_PROPERTIES_ANDROID,
                };
                if (hdev->vkGetAhbProps(hdev->vk_dev, ahb, &ahbp) != VK_SUCCESS || ahbp.memoryTypeBits == 0) {
                    AHardwareBuffer_release(ahb);
                    ahb = NULL;
                    continue;
                }
                uint32_t ahb_mtype = (uint32_t)__builtin_ctz(ahbp.memoryTypeBits);
                if (want_coherent) {
                    for (uint32_t m = 0; m < pd->host_mem_props.memoryTypeCount; m++) {
                        if ((ahbp.memoryTypeBits & (1u << m)) &&
                            (pd->host_mem_props.memoryTypes[m].propertyFlags & VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)) {
                            ahb_mtype = m;
                            break;
                        }
                    }
                }

                VkMemoryAllocateFlagsInfo afi = {
                    .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO,
                    .flags = alloc_flags,
                };
                VkImportAndroidHardwareBufferInfoANDROID imp = {
                    .sType = VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID,
                    .pNext = alloc_flags ? &afi : NULL,
                    .buffer = ahb,
                };
                VkMemoryAllocateInfo mai = {
                    .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                    .pNext = &imp,
                    .allocationSize = ahbp.allocationSize,
                    .memoryTypeIndex = ahb_mtype,
                };
                if (hdev->vkAllocateMemory(hdev->vk_dev, &mai, NULL, &vk_mem) == VK_SUCCESS) {
                    export_fd = dup(data_fd);
                    if (export_fd >= 0) {
                        hm->kind = VK_BRIDGE_MEM_DMABUF;
                        hm->ahb = ahb;
                        hm->vk_mem = vk_mem;
                        hm->map_size = (VkDeviceSize)data_sz;
                        hm->is_coherent = (pd->host_mem_props.memoryTypes[ahb_mtype].propertyFlags &
                                           VK_MEMORY_PROPERTY_HOST_COHERENT_BIT) != 0;
                        atomic_fetch_add_explicit(&hdev->blob_ahb_allocs, 1u, memory_order_relaxed);
                        break;
                    }
                    hdev->vkFreeMemory(hdev->vk_dev, vk_mem, NULL);
                    vk_mem = VK_NULL_HANDLE;
                }
                AHardwareBuffer_release(ahb);
                ahb = NULL;
            }
        }

        /* Path E: AHB-backed OPAQUE_FD external memory for Android drivers (e.g. Arm Mali)
         * whose native VK_KHR_external_memory_fd rejects TILING_OPTIMAL images or returns fd=-1. */
        if (is_ext_mem && hdev->use_ahb_opaque_fd) {
            if (import_handle_type != 0u) {
                AHardwareBuffer *ahb = ext_ahb_lookup_fd(in_fds[0], NULL);
                if (!ahb || !hdev->vkGetAhbProps) {
                    if (ahb) AHardwareBuffer_release(ahb);
                    if (atomic_fetch_add_explicit(&hdev->err_log_count, 1u, memory_order_relaxed) < 32u) {
                        fprintf(stderr,
                                "[vk-host] AHB-backed external_memory_fd import lookup FAILED fd=%d size=%llu\n",
                                in_fds[0], (unsigned long long)alloc_size);
                        fflush(stderr);
                    }
                    free(hm);
                    return VK_ERROR_INVALID_EXTERNAL_HANDLE;
                }
                VkAndroidHardwareBufferPropertiesANDROID ahbp = {
                    .sType = VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_PROPERTIES_ANDROID,
                };
                VkResult r = hdev->vkGetAhbProps(hdev->vk_dev, ahb, &ahbp);
                uint32_t ahb_mtype = (r == VK_SUCCESS)
                                         ? pick_ahb_mtype(pd, ahbp.memoryTypeBits, host_mtype)
                                         : UINT32_MAX;
                if (r == VK_SUCCESS && ahb_mtype != UINT32_MAX) {
                    VkMemoryAllocateFlagsInfo afi = {
                        .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO,
                        .flags = alloc_flags,
                    };
                    VkImportAndroidHardwareBufferInfoANDROID imp = {
                        .sType = VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID,
                        .pNext = alloc_flags ? &afi : NULL,
                        .buffer = ahb,
                    };
                    VkMemoryAllocateInfo mai = {
                        .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                        .pNext = &imp,
                        .allocationSize = ahbp.allocationSize,
                        .memoryTypeIndex = ahb_mtype,
                    };
                    r = hdev->vkAllocateMemory(hdev->vk_dev, &mai, NULL, &vk_mem);
                } else if (r == VK_SUCCESS) {
                    r = VK_ERROR_INVALID_EXTERNAL_HANDLE;
                }
                if (r != VK_SUCCESS) {
                    if (atomic_fetch_add_explicit(&hdev->err_log_count, 1u, memory_order_relaxed) < 32u) {
                        fprintf(stderr,
                                "[vk-host] AHB-backed external_memory_fd import FAILED r=%d ahb_sz=%llu bits=0x%x host_mtype=%u\n",
                                (int)r, (unsigned long long)ahbp.allocationSize,
                                (unsigned)ahbp.memoryTypeBits, (unsigned)host_mtype);
                        fflush(stderr);
                    }
                    AHardwareBuffer_release(ahb);
                    free(hm);
                    return r;
                }
                close(in_fds[0]);
                in_fds[0] = -1;
                hm->vk_mem = vk_mem;
                hm->ahb = ahb;
                hm->ext_exportable_ahb = true;
                hm->kind = VK_BRIDGE_MEM_OPAQUE;
                hm->map_size = ahbp.allocationSize;
                hm->is_coherent = (pd->host_mem_props.memoryTypes[ahb_mtype].propertyFlags &
                                   VK_MEMORY_PROPERTY_HOST_COHERENT_BIT) != 0;
                if (want_host_vis && g_ahb_get_native_handle) {
                    const bridge_native_handle_t *nh = g_ahb_get_native_handle(ahb);
                    if (nh && nh->numFds > 0) {
                        for (int fi = 0; fi < nh->numFds; fi++) {
                            off_t sz = lseek(nh->data[fi], 0, SEEK_END);
                            if (sz >= (off_t)alloc_size) {
                                export_fd = dup(nh->data[fi]);
                                if (export_fd >= 0) {
                                    hm->kind = VK_BRIDGE_MEM_DMABUF;
                                    hm->map_size = (VkDeviceSize)sz;
                                }
                                break;
                            }
                        }
                    }
                }
                static _Atomic uint32_t s_ahb_imp_log = 0u;
                if (atomic_fetch_add_explicit(&s_ahb_imp_log, 1u, memory_order_relaxed) == 0u) {
                    fprintf(stderr, "[vk-host] external_memory_fd import active (AHB-backed OPAQUE_FD_BIT)\n");
                    fflush(stderr);
                }
            } else {
                /* Export path: prefer symmetric AHB FORMAT_BLOB (identical memoryType & layout
                 * on exporter and importer), falling back to native Vulkan AHB export. */
                VkDeviceSize ahb_sz = (alloc_size + 4095ull) & ~4095ull;
                if (ahb_sz == 0ull) ahb_sz = 4096ull;
                if (hdev->vkGetAhbProps && ahb_sz <= 0x7FFFF000ull) {
                    AHardwareBuffer_Desc desc = {
                        .width = (uint32_t)ahb_sz,
                        .height = 1,
                        .layers = 1,
                        .format = AHARDWAREBUFFER_FORMAT_BLOB,
                        .usage = AHARDWAREBUFFER_USAGE_GPU_DATA_BUFFER |
                                 AHARDWAREBUFFER_USAGE_CPU_READ_OFTEN |
                                 AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN,
                    };
                    AHardwareBuffer *ahb = NULL;
                    if (AHardwareBuffer_allocate(&desc, &ahb) == 0 && ahb) {
                        VkAndroidHardwareBufferPropertiesANDROID ahbp = {
                            .sType = VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_PROPERTIES_ANDROID,
                        };
                        VkResult pr = hdev->vkGetAhbProps(hdev->vk_dev, ahb, &ahbp);
                        uint32_t ahb_mtype = (pr == VK_SUCCESS)
                                                 ? pick_ahb_mtype(pd, ahbp.memoryTypeBits, host_mtype)
                                                 : UINT32_MAX;
                        if (pr == VK_SUCCESS && ahb_mtype != UINT32_MAX) {
                            VkMemoryAllocateFlagsInfo afi = {
                                .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO,
                                .flags = alloc_flags,
                            };
                            VkImportAndroidHardwareBufferInfoANDROID imp = {
                                .sType = VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID,
                                .pNext = alloc_flags ? &afi : NULL,
                                .buffer = ahb,
                            };
                            VkMemoryAllocateInfo mai = {
                                .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                                .pNext = &imp,
                                .allocationSize = ahbp.allocationSize,
                                .memoryTypeIndex = ahb_mtype,
                            };
                            if (hdev->vkAllocateMemory(hdev->vk_dev, &mai, NULL, &vk_mem) == VK_SUCCESS) {
                                hm->vk_mem = vk_mem;
                                hm->ahb = ahb;
                                hm->ext_exportable_ahb = true;
                                hm->kind = VK_BRIDGE_MEM_OPAQUE;
                                hm->map_size = ahbp.allocationSize;
                                hm->is_coherent = (pd->host_mem_props.memoryTypes[ahb_mtype].propertyFlags &
                                                   VK_MEMORY_PROPERTY_HOST_COHERENT_BIT) != 0;
                                if (want_host_vis && g_ahb_get_native_handle) {
                                    const bridge_native_handle_t *nh = g_ahb_get_native_handle(ahb);
                                    if (nh && nh->numFds > 0) {
                                        for (int fi = 0; fi < nh->numFds; fi++) {
                                            off_t sz = lseek(nh->data[fi], 0, SEEK_END);
                                            if (sz >= (off_t)alloc_size) {
                                                export_fd = dup(nh->data[fi]);
                                                if (export_fd >= 0) {
                                                    hm->kind = VK_BRIDGE_MEM_DMABUF;
                                                    hm->map_size = (VkDeviceSize)sz;
                                                }
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if (!vk_mem) AHardwareBuffer_release(ahb);
                    }
                }
                if (!vk_mem && hdev->vkGetMemoryAhb && alloc_size > 0 && alloc_size <= 0x7FFFF000ull) {
                    VkMemoryAllocateFlagsInfo afi = {
                        .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO,
                        .flags = alloc_flags,
                    };
                    VkExportMemoryAllocateInfo emai = {
                        .sType = VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO,
                        .pNext = alloc_flags ? &afi : NULL,
                        .handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_ANDROID_HARDWARE_BUFFER_BIT_ANDROID,
                    };
                    VkMemoryAllocateInfo mai = {
                        .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                        .pNext = &emai,
                        .allocationSize = alloc_size,
                        .memoryTypeIndex = host_mtype,
                    };
                    if (hdev->vkAllocateMemory(hdev->vk_dev, &mai, NULL, &vk_mem) == VK_SUCCESS) {
                        VkMemoryGetAndroidHardwareBufferInfoANDROID gi = {
                            .sType = VK_STRUCTURE_TYPE_MEMORY_GET_ANDROID_HARDWARE_BUFFER_INFO_ANDROID,
                            .memory = vk_mem,
                        };
                        AHardwareBuffer *ahb = NULL;
                        if (hdev->vkGetMemoryAhb(hdev->vk_dev, &gi, &ahb) == VK_SUCCESS && ahb) {
                            hm->vk_mem = vk_mem;
                            hm->ahb = ahb;
                            hm->ext_exportable_ahb = true;
                            hm->kind = VK_BRIDGE_MEM_OPAQUE;
                            hm->map_size = alloc_size;
                            hm->is_coherent = host_mtype_coherent;
                            if (want_host_vis && g_ahb_get_native_handle) {
                                const bridge_native_handle_t *nh = g_ahb_get_native_handle(ahb);
                                if (nh && nh->numFds > 0) {
                                    for (int fi = 0; fi < nh->numFds; fi++) {
                                        off_t sz = lseek(nh->data[fi], 0, SEEK_END);
                                        if (sz >= (off_t)alloc_size) {
                                            export_fd = dup(nh->data[fi]);
                                            if (export_fd >= 0) {
                                                hm->kind = VK_BRIDGE_MEM_DMABUF;
                                                hm->map_size = (VkDeviceSize)sz;
                                            }
                                            break;
                                        }
                                    }
                                }
                            }
                        } else {
                            if (ahb) AHardwareBuffer_release(ahb);
                            hdev->vkFreeMemory(hdev->vk_dev, vk_mem, NULL);
                            vk_mem = VK_NULL_HANDLE;
                        }
                    }
                }
                if (!vk_mem) {
                    if (atomic_fetch_add_explicit(&hdev->err_log_count, 1u, memory_order_relaxed) < 32u) {
                        fprintf(stderr,
                                "[vk-host] AHB-backed external_memory_fd export FAILED size=%llu host_mtype=%u\n",
                                (unsigned long long)alloc_size, (unsigned)host_mtype);
                        fflush(stderr);
                    }
                    free(hm);
                    return VK_ERROR_OUT_OF_DEVICE_MEMORY;
                }
            }
        }

        /* Path 2: Native vkAllocateMemory (for GPU-only images/buffers, external_memory_fd, or shadow-memfd fallback) */
        if (!vk_mem) {
            void *pnext = NULL;
            VkMemoryAllocateFlagsInfo afi = {
                .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO,
                .pNext = NULL,
                .flags = alloc_flags,
            };
            if (alloc_flags) {
                afi.pNext = pnext;
                pnext = &afi;
            }
            VkMemoryDedicatedAllocateInfo ded = {
                .sType = VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,
                .pNext = NULL,
                .image = (VkImage)ht_vk(&sess->ht, ded_img_id, HT_IMAGE),
                .buffer = (VkBuffer)ht_vk(&sess->ht, ded_buf_id, HT_BUFFER),
            };
            if (ded.image || ded.buffer) {
                ded.pNext = pnext;
                pnext = &ded;
            }
            VkExportMemoryAllocateInfo emai = {
                .sType = VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO,
                .pNext = NULL,
                .handleTypes = export_handle_types,
            };
            if (export_handle_types) {
                emai.pNext = pnext;
                pnext = &emai;
            }
            VkImportMemoryFdInfoKHR imfi = {
                .sType = VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR,
                .pNext = NULL,
                .handleType = (VkExternalMemoryHandleTypeFlagBits)import_handle_type,
                .fd = (import_handle_type && in_nfds >= 1u && in_fds) ? in_fds[0] : -1,
            };
            if (import_handle_type) {
                imfi.pNext = pnext;
                pnext = &imfi;
            }
            VkMemoryAllocateInfo mai = {
                .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                .pNext = pnext,
                .allocationSize = alloc_size,
                .memoryTypeIndex = host_mtype,
            };
            VkResult r = hdev->vkAllocateMemory(hdev->vk_dev, &mai, NULL, &vk_mem);
            if (r == VK_SUCCESS && import_handle_type && in_nfds >= 1u && in_fds) {
                /* Per Vulkan spec, successful VkImportMemoryFdInfoKHR takes ownership of fd. */
                in_fds[0] = -1;
                static _Atomic uint32_t s_imp_log = 0u;
                if (atomic_fetch_add_explicit(&s_imp_log, 1u, memory_order_relaxed) == 0u) {
                    fprintf(stderr, "[vk-host] external_memory_fd import active (OPAQUE_FD_BIT)\n");
                    fflush(stderr);
                }
            }
            if (r != VK_SUCCESS) {
                if (atomic_fetch_add_explicit(&hdev->err_log_count, 1u, memory_order_relaxed) < 32u) {
                    fprintf(stderr,
                            "[vk-host] vkAllocateMemory FAILED r=%d size=%llu guest_mtype=%u host_mtype=%u ded_img=%d ded_buf=%d exp=0x%x imp=0x%x\n",
                            (int)r, (unsigned long long)alloc_size, (unsigned)guest_mtype, (unsigned)host_mtype,
                            (int)(ded_img_id != 0), (int)(ded_buf_id != 0),
                            (unsigned)export_handle_types, (unsigned)import_handle_type);
                    fflush(stderr);
                }
                free(hm);
                return r;
            }
            hm->vk_mem = vk_mem;
            hm->kind = VK_BRIDGE_MEM_OPAQUE;
            hm->map_size = alloc_size;

            if (want_host_vis && alloc_size > 0) {
                VkDeviceSize msz = (alloc_size + 4095ull) & ~4095ull;
                int mfd = create_memfd_cloexec("lunet-vk-shadow");
                if (mfd >= 0 && ftruncate(mfd, (off_t)msz) == 0) {
                    void *sm = mmap(NULL, (size_t)msz, PROT_READ | PROT_WRITE, MAP_SHARED, mfd, 0);
                    void *vm = NULL;
                    if (sm != MAP_FAILED &&
                        hdev->vkMapMemory(hdev->vk_dev, vk_mem, 0, alloc_size, 0, &vm) == VK_SUCCESS) {
                        hm->kind = VK_BRIDGE_MEM_SHADOW_MEMFD;
                        hm->shadow_fd = mfd;
                        hm->shadow_map = sm;
                        hm->vk_map = vm;
                        hm->map_size = msz;
                        hm->is_coherent = false;
                        export_fd = dup(mfd);
                        atomic_fetch_add_explicit(&hdev->shadow_memfd_allocs, 1u, memory_order_relaxed);
                    } else {
                        if (sm != MAP_FAILED) munmap(sm, (size_t)msz);
                        close(mfd);
                    }
                } else if (mfd >= 0) {
                    close(mfd);
                }
            }
        }

        hm->is_host_vis = want_host_vis;
        if (want_host_vis) {
            atomic_fetch_add_explicit(&hdev->live_hv_bytes, alloc_size, memory_order_relaxed);
        } else {
            atomic_fetch_add_explicit(&hdev->live_dl_bytes, alloc_size, memory_order_relaxed);
        }
        atomic_fetch_add_explicit(&hdev->alloc_total_bytes, alloc_size, memory_order_relaxed);
        atomic_fetch_add_explicit(&hdev->live_mem_count, 1u, memory_order_relaxed);
        host_maybe_log_mem_watermark(hdev, "alloc", false);

        uint64_t mem_id = ht_alloc(&sess->ht, HT_MEMORY, (uint64_t)vk_mem, hm);
        vbb_put_u64(rep, mem_id);
        vbb_put_u32(rep, hm->kind);
        vbb_put_u32(rep, hm->is_coherent ? 1u : 0u);
        vbb_put_u32(rep, want_coherent ? 1u : 0u);
        vbb_put_u64(rep, hm->map_size);
        if (export_fd >= 0) {
            out_fds[0] = export_fd;
            *out_nfds = 1;
        }
        return VK_SUCCESS;
    }

    case OP_FREE_MEMORY: {
        void *daux = NULL, *maux = NULL;
        uint64_t vk_m = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_MEMORY, &vk_m, &maux)) {
            HostDevice *hdev = (HostDevice *)daux;
            HostMemory *hm = (HostMemory *)maux;
            if (hm) {
                if (hm->is_host_vis) {
                    atomic_fetch_sub_explicit(&hdev->live_hv_bytes, hm->size, memory_order_relaxed);
                } else {
                    atomic_fetch_sub_explicit(&hdev->live_dl_bytes, hm->size, memory_order_relaxed);
                }
                atomic_fetch_add_explicit(&hdev->free_total_bytes, hm->size, memory_order_relaxed);
                atomic_fetch_sub_explicit(&hdev->live_mem_count, 1u, memory_order_relaxed);
                if (hm->vk_map) hdev->vkUnmapMemory(hdev->vk_dev, (VkDeviceMemory)vk_m);
                if (hm->shadow_map) munmap(hm->shadow_map, (size_t)hm->map_size);
                if (hm->shadow_fd >= 0) close(hm->shadow_fd);
            }
            hdev->vkFreeMemory(hdev->vk_dev, (VkDeviceMemory)vk_m, NULL);
            if (hm) {
                if (hm->ahb) AHardwareBuffer_release(hm->ahb);
                free(hm);
            }
        }
        return VK_SUCCESS;
    }

    case OP_GET_MEMORY_FD: {
        void *daux = NULL, *maux = NULL;
        uint64_t vk_m = 0;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) || !daux)
            return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_MEMORY, &vk_m, &maux))
            return VK_ERROR_INVALID_EXTERNAL_HANDLE;
        HostMemory *hm = (HostMemory *)maux;
        uint32_t handle_type = vbr_u32(&rd);
        if (handle_type != VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT ||
            !hdev->has_ext_mem_fd) {
            return VK_ERROR_FEATURE_NOT_PRESENT;
        }
        if (hm && hm->ext_exportable_ahb && hm->ahb) {
            int exp_fd = ext_ahb_export_fd(hm->ahb, hm->size);
            if (exp_fd < 0) return VK_ERROR_OUT_OF_HOST_MEMORY;
            static _Atomic uint32_t s_ahb_exp_log = 0u;
            if (atomic_fetch_add_explicit(&s_ahb_exp_log, 1u, memory_order_relaxed) == 0u) {
                fprintf(stderr, "[vk-host] external_memory_fd export active (AHB-backed OPAQUE_FD_BIT)\n");
                fflush(stderr);
            }
            out_fds[0] = exp_fd;
            *out_nfds = 1;
            return VK_SUCCESS;
        }
        if (!hdev->vkGetMemoryFdKHR) {
            return VK_ERROR_FEATURE_NOT_PRESENT;
        }
        VkMemoryGetFdInfoKHR gfi = {
            .sType = VK_STRUCTURE_TYPE_MEMORY_GET_FD_INFO_KHR,
            .pNext = NULL,
            .memory = (VkDeviceMemory)vk_m,
            .handleType = (VkExternalMemoryHandleTypeFlagBits)handle_type,
        };
        int exp_fd = -1;
        VkResult r = hdev->vkGetMemoryFdKHR(hdev->vk_dev, &gfi, &exp_fd);
        if (r != VK_SUCCESS || exp_fd < 0) {
            if (exp_fd >= 0) close(exp_fd);
            return r != VK_SUCCESS ? r : VK_ERROR_OUT_OF_HOST_MEMORY;
        }
        static _Atomic uint32_t s_exp_log = 0u;
        if (atomic_fetch_add_explicit(&s_exp_log, 1u, memory_order_relaxed) == 0u) {
            fprintf(stderr, "[vk-host] external_memory_fd export active (OPAQUE_FD_BIT)\n");
            fflush(stderr);
        }
        out_fds[0] = exp_fd;
        *out_nfds = 1;
        return VK_SUCCESS;
    }

    case OP_FLUSH_SHADOW_MEMORY:
    case OP_INVALIDATE_SHADOW_MEMORY: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        uint32_t cnt = vbr_u32(&rd);
        for (uint32_t i = 0; i < cnt; i++) {
            uint64_t mid = vbr_u64(&rd);
            VkDeviceSize off = vbr_u64(&rd), sz = vbr_u64(&rd);
            void *maux = NULL;
            if (!ht_get(&sess->ht, mid, HT_MEMORY, NULL, &maux) || !maux) continue;
            HostMemory *hm = (HostMemory *)maux;
            if (hm->kind != VK_BRIDGE_MEM_SHADOW_MEMFD || !hm->shadow_map || !hm->vk_map) continue;
            if (off >= hm->size) continue;
            if (sz > hm->size - off) sz = hm->size - off;
            VkMappedMemoryRange mr = {
                .sType = VK_STRUCTURE_TYPE_MAPPED_MEMORY_RANGE,
                .memory = hm->vk_mem,
                .offset = 0,
                .size = VK_WHOLE_SIZE,
            };
            if (opcode == OP_FLUSH_SHADOW_MEMORY) {
                memcpy((uint8_t *)hm->vk_map + off, (const uint8_t *)hm->shadow_map + off, (size_t)sz);
                hdev->vkFlushMappedMemoryRanges(hdev->vk_dev, 1, &mr);
            } else {
                hdev->vkInvalidateMappedMemoryRanges(hdev->vk_dev, 1, &mr);
                memcpy((uint8_t *)hm->shadow_map + off, (const uint8_t *)hm->vk_map + off, (size_t)sz);
            }
        }
        return VK_SUCCESS;
    }

    case OP_GET_DEVICE_MEMORY_COMMITMENT: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkDeviceMemory m = (VkDeviceMemory)ht_vk(&sess->ht, vbr_u64(&rd), HT_MEMORY);
        VkDeviceSize b = 0;
        hdev->vkGetDeviceMemoryCommitment(hdev->vk_dev, m, &b);
        vbb_put_u64(rep, b);
        return VK_SUCCESS;
    }

    case OP_CREATE_BUFFER: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkBufferCreateInfo bci = { .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO };
        bci.flags = vbr_u32(&rd);
        bci.size = vbr_u64(&rd);
        bci.usage = vbr_u32(&rd);
        bci.sharingMode = (VkSharingMode)vbr_u32(&rd);
        bci.queueFamilyIndexCount = vbr_u32(&rd);
        uint32_t *qfs = bci.queueFamilyIndexCount ? (uint32_t *)malloc(bci.queueFamilyIndexCount * 4u) : NULL;
        if (qfs) vbr_get_bytes(&rd, qfs, bci.queueFamilyIndexCount * 4u);
        bci.pQueueFamilyIndices = qfs;
        uint32_t ext_handle_types = (rd.pos + 4u <= rd.len) ? vbr_u32(&rd) : 0u;
        ext_handle_types &= VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT;

        /* For BCn GPU compute decode, any TRANSFER_SRC buffer must be readable as SSBO! */
        if (!hdev->pd->host_has_bc && (bci.usage & VK_BUFFER_USAGE_TRANSFER_SRC_BIT)) {
            bci.usage |= VK_BUFFER_USAGE_STORAGE_BUFFER_BIT;
        }
        bool use_native_ext_buf = (ext_handle_types != 0u && !hdev->use_ahb_opaque_fd);
        VkExternalMemoryBufferCreateInfo emb = {
            .sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_BUFFER_CREATE_INFO,
            .handleTypes = use_native_ext_buf
                               ? ext_handle_types
                               : VK_EXTERNAL_MEMORY_HANDLE_TYPE_ANDROID_HARDWARE_BUFFER_BIT_ANDROID,
        };
        if (use_native_ext_buf || hdev->has_ahb_ext) bci.pNext = &emb;

        VkBuffer buf = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateBuffer(hdev->vk_dev, &bci, NULL, &buf);
        if (r != VK_SUCCESS && bci.pNext && !use_native_ext_buf) {
            bci.pNext = NULL;
            r = hdev->vkCreateBuffer(hdev->vk_dev, &bci, NULL, &buf);
        }
        free(qfs);
        if (r != VK_SUCCESS) return r;

        HostBuffer *hb = (HostBuffer *)calloc(1, sizeof(*hb));
        if (hb) { hb->size = bci.size; hb->usage = bci.usage; }
        vbb_put_u64(rep, ht_alloc(&sess->ht, HT_BUFFER, (uint64_t)buf, hb));
        return VK_SUCCESS;
    }

    case OP_DESTROY_BUFFER: {
        void *daux = NULL, *baux = NULL; uint64_t vk_b = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_BUFFER, &vk_b, &baux)) {
            ((HostDevice *)daux)->vkDestroyBuffer(((HostDevice *)daux)->vk_dev, (VkBuffer)vk_b, NULL);
            free(baux);
        }
        return VK_SUCCESS;
    }

    case OP_GET_BUFFER_MEMORY_REQS: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkBuffer buf = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
        VkMemoryRequirements mr = {0};
        VkMemoryDedicatedRequirements ded = { .sType = VK_STRUCTURE_TYPE_MEMORY_DEDICATED_REQUIREMENTS };
        if (hdev->vkGetBufferMemoryRequirements2) {
            VkBufferMemoryRequirementsInfo2 bi = { VK_STRUCTURE_TYPE_BUFFER_MEMORY_REQUIREMENTS_INFO_2, NULL, buf };
            VkMemoryRequirements2 mr2 = { VK_STRUCTURE_TYPE_MEMORY_REQUIREMENTS_2, &ded, {0} };
            hdev->vkGetBufferMemoryRequirements2(hdev->vk_dev, &bi, &mr2);
            mr = mr2.memoryRequirements;
        } else {
            hdev->vkGetBufferMemoryRequirements(hdev->vk_dev, buf, &mr);
        }
        mr.memoryTypeBits = remap_mem_type_bits(hdev->pd, mr.memoryTypeBits, true);
        vbb_put_bytes(rep, &mr, sizeof(mr));
        vbb_put_u32(rep, ded.prefersDedicatedAllocation);
        vbb_put_u32(rep, ded.requiresDedicatedAllocation);
        return VK_SUCCESS;
    }

    case OP_BIND_BUFFER_MEMORY: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        uint32_t cnt = vbr_u32(&rd);
        VkResult r = VK_SUCCESS;
        for (uint32_t i = 0; i < cnt; i++) {
            VkBuffer b = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
            VkDeviceMemory m = (VkDeviceMemory)ht_vk(&sess->ht, vbr_u64(&rd), HT_MEMORY);
            VkDeviceSize off = vbr_u64(&rd);
            VkResult br = hdev->vkBindBufferMemory(hdev->vk_dev, b, m, off);
            if (br != VK_SUCCESS && r == VK_SUCCESS) r = br;
        }
        return r;
    }

    case OP_GET_BUFFER_DEVICE_ADDRESS: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkBuffer b = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
        VkBufferDeviceAddressInfo ai = { VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO, NULL, b };
        VkDeviceAddress a = hdev->vkGetBufferDeviceAddress ? hdev->vkGetBufferDeviceAddress(hdev->vk_dev, &ai) : 0;
        vbb_put_u64(rep, a);
        return VK_SUCCESS;
    }

    case OP_CREATE_BUFFER_VIEW: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkBufferViewCreateInfo ci = { .sType = VK_STRUCTURE_TYPE_BUFFER_VIEW_CREATE_INFO };
        ci.flags = vbr_u32(&rd);
        ci.buffer = (VkBuffer)ht_vk(&sess->ht, vbr_u64(&rd), HT_BUFFER);
        ci.format = (VkFormat)vbr_u32(&rd);
        ci.offset = vbr_u64(&rd);
        ci.range = vbr_u64(&rd);
        VkBufferView bv = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateBufferView(hdev->vk_dev, &ci, NULL, &bv);
        if (r == VK_SUCCESS) vbb_put_u64(rep, ht_alloc(&sess->ht, HT_BUFFER_VIEW, (uint64_t)bv, NULL));
        return r;
    }

    case OP_DESTROY_BUFFER_VIEW: {
        void *daux = NULL; uint64_t vk_bv = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_BUFFER_VIEW, &vk_bv, NULL)) {
            ((HostDevice *)daux)->vkDestroyBufferView(((HostDevice *)daux)->vk_dev, (VkBufferView)vk_bv, NULL);
        }
        return VK_SUCCESS;
    }

    case OP_CREATE_IMAGE: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkImageCreateInfo ci = { .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO };
        ci.flags = vbr_u32(&rd);
        ci.imageType = (VkImageType)vbr_u32(&rd);
        VkFormat orig_fmt = (VkFormat)vbr_u32(&rd);
        ci.format = orig_fmt;
        vbr_get_bytes(&rd, &ci.extent, sizeof(ci.extent));
        ci.mipLevels = vbr_u32(&rd);
        ci.arrayLayers = vbr_u32(&rd);
        ci.samples = (VkSampleCountFlagBits)vbr_u32(&rd);
        ci.tiling = (VkImageTiling)vbr_u32(&rd);
        ci.usage = vbr_u32(&rd);
        VkImageUsageFlags orig_usage = ci.usage;
        ci.sharingMode = (VkSharingMode)vbr_u32(&rd);
        ci.queueFamilyIndexCount = vbr_u32(&rd);
        uint32_t *qfs = ci.queueFamilyIndexCount ? (uint32_t *)malloc(ci.queueFamilyIndexCount * 4u) : NULL;
        if (qfs) vbr_get_bytes(&rd, qfs, ci.queueFamilyIndexCount * 4u);
        ci.pQueueFamilyIndices = qfs;
        ci.initialLayout = (VkImageLayout)vbr_u32(&rd);

        uint32_t flc = vbr_u32(&rd);
        VkFormat *fl_fmts = (flc > 0) ? (VkFormat *)malloc((flc + 2) * sizeof(VkFormat)) : NULL;
        for (uint32_t i = 0; i < flc; i++) fl_fmts[i] = (VkFormat)vbr_u32(&rd);
        bool has_su = vbr_u8(&rd) != 0;
        uint32_t su_val = vbr_u32(&rd);
        uint32_t ext_handle_types = (rd.pos + 4u <= rd.len) ? vbr_u32(&rd) : 0u;
        ext_handle_types &= VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT;

        bool is_bc = !hdev->pd->host_has_bc && lunet_bcn_is_bc_format(orig_fmt);
        bool bcn_use_staging = false;
        if (is_bc) {
            ci.format = lunet_bcn_backing_format(orig_fmt);
            ci.flags &= ~(VkImageCreateFlags)VK_IMAGE_CREATE_BLOCK_TEXEL_VIEW_COMPATIBLE_BIT;
            if (ci.imageType == VK_IMAGE_TYPE_2D &&
                (ci.extent.width > 64u || ci.extent.height > 64u) &&
                !(ci.usage & VK_IMAGE_USAGE_STORAGE_BIT) &&
                hdev->bcn_ctx && lunet_bcn_supports_staging(hdev->bcn_ctx)) {
                /* AFBC-preserving 2D BCn texture: omit STORAGE_BIT and forced MUTABLE_FORMAT_BIT
                 * so Arm Mali keeps hardware AFBC compression on all sampled 3D game textures. */
                bcn_use_staging = true;
                ci.usage |= VK_IMAGE_USAGE_TRANSFER_DST_BIT;
                if (fl_fmts && flc > 0u) {
                    uint32_t out_n = 0u;
                    for (uint32_t i = 0; i < flc; i++) {
                        VkFormat tf = lunet_bcn_is_bc_format(fl_fmts[i])
                                          ? lunet_bcn_backing_format(fl_fmts[i])
                                          : fl_fmts[i];
                        bool dup_f = false;
                        for (uint32_t k = 0; k < out_n; k++) {
                            if (fl_fmts[k] == tf) { dup_f = true; break; }
                        }
                        if (!dup_f) fl_fmts[out_n++] = tf;
                    }
                    flc = out_n;
                    if (flc == 1u && fl_fmts[0] == ci.format) {
                        ci.flags &= ~(VkImageCreateFlags)VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT;
                        flc = 0u;
                    }
                }
            } else {
                ci.flags |= VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT | VK_IMAGE_CREATE_EXTENDED_USAGE_BIT;
                if (ci.imageType == VK_IMAGE_TYPE_3D) ci.flags |= VK_IMAGE_CREATE_2D_ARRAY_COMPATIBLE_BIT;
                ci.usage |= VK_IMAGE_USAGE_STORAGE_BIT;
                if (fl_fmts) {
                    VkFormat stor = lunet_bcn_storage_format(orig_fmt);
                    bool has_stor = false;
                    uint32_t out_n = 0u;
                    for (uint32_t i = 0; i < flc; i++) {
                        VkFormat tf = lunet_bcn_is_bc_format(fl_fmts[i])
                                          ? lunet_bcn_backing_format(fl_fmts[i])
                                          : fl_fmts[i];
                        bool dup_f = false;
                        for (uint32_t k = 0; k < out_n; k++) {
                            if (fl_fmts[k] == tf) { dup_f = true; break; }
                        }
                        if (!dup_f) fl_fmts[out_n++] = tf;
                        if (tf == stor) has_stor = true;
                    }
                    if (!has_stor) fl_fmts[out_n++] = stor;
                    flc = out_n;
                }
            }
        }

        uint32_t mip_drop = 0u;
        if (!ext_handle_types && is_bc && bcn_use_staging && hdev->bcn_max_dim > 0u &&
            ci.imageType == VK_IMAGE_TYPE_2D && ci.extent.depth == 1u &&
            ci.tiling == VK_IMAGE_TILING_OPTIMAL && ci.samples == VK_SAMPLE_COUNT_1_BIT &&
            ci.mipLevels > 1u &&
            !(orig_usage & (VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT |
                            VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT |
                            VK_IMAGE_USAGE_STORAGE_BIT |
                            VK_IMAGE_USAGE_INPUT_ATTACHMENT_BIT))) {
            mip_drop = host_bcn_compute_mip_drop(ci.extent.width, ci.extent.height,
                                                 ci.mipLevels, hdev->bcn_max_dim);
            if (mip_drop > 0u) {
                ci.extent.width >>= mip_drop;
                ci.extent.height >>= mip_drop;
                ci.mipLevels -= mip_drop;
            }
        }

        VkImageFormatListCreateInfo flci = {
            .sType = VK_STRUCTURE_TYPE_IMAGE_FORMAT_LIST_CREATE_INFO,
            .viewFormatCount = flc,
            .pViewFormats = fl_fmts,
        };
        VkImageStencilUsageCreateInfo suci = {
            .sType = VK_STRUCTURE_TYPE_IMAGE_STENCIL_USAGE_CREATE_INFO,
            .stencilUsage = su_val,
        };
        VkExternalMemoryImageCreateInfo emci = {
            .sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO,
            .handleTypes = ext_handle_types,
        };
        if (flc > 0) { flci.pNext = ci.pNext; ci.pNext = &flci; }
        if (has_su) { suci.pNext = ci.pNext; ci.pNext = &suci; }
        if (ext_handle_types != 0u && !hdev->use_ahb_opaque_fd) { emci.pNext = ci.pNext; ci.pNext = &emci; }

        VkImage img = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateImage(hdev->vk_dev, &ci, NULL, &img);
        if (r != VK_SUCCESS) {
            if (atomic_fetch_add_explicit(&hdev->err_log_count, 1u, memory_order_relaxed) < 32u) {
                fprintf(stderr,
                        "[vk-host] vkCreateImage FAILED r=%d orig_fmt=%d fmt=%d %ux%ux%u mips=%u layers=%u usage=0x%x flags=0x%x flc=%u bc=%d staging=%d\n",
                        (int)r, (int)orig_fmt, (int)ci.format,
                        (unsigned)ci.extent.width, (unsigned)ci.extent.height, (unsigned)ci.extent.depth,
                        (unsigned)ci.mipLevels, (unsigned)ci.arrayLayers,
                        (unsigned)ci.usage, (unsigned)ci.flags, (unsigned)flc,
                        (int)is_bc, (int)bcn_use_staging);
                fflush(stderr);
            }
        }
        free(fl_fmts);
        free(qfs);
        if (r != VK_SUCCESS) return r;

        HostImage *hi = (HostImage *)calloc(1, sizeof(*hi));
        if (hi) {
            hi->is_bc = is_bc;
            hi->bcn_use_staging = bcn_use_staging;
            hi->orig_bc_format = orig_fmt;
            hi->orig_usage = orig_usage;
            hi->extent = ci.extent;
            hi->mip_levels = ci.mipLevels;
            hi->mip_drop = mip_drop;
            hi->array_layers = ci.arrayLayers;
            hi->tiling = ci.tiling;
        }
        atomic_fetch_add_explicit(&hdev->live_img_count, 1u, memory_order_relaxed);
        if (is_bc) {
            atomic_fetch_add_explicit(&hdev->live_bc_img_count, 1u, memory_order_relaxed);
            if (mip_drop > 0u) atomic_fetch_add_explicit(&hdev->bc_img_capped, 1u, memory_order_relaxed);
            uint32_t md = (ci.extent.width > ci.extent.height) ? ci.extent.width : ci.extent.height;
            if (md >= 4096u) atomic_fetch_add_explicit(&hdev->bc_img_4k, 1u, memory_order_relaxed);
            else if (md >= 2048u) atomic_fetch_add_explicit(&hdev->bc_img_2k, 1u, memory_order_relaxed);
            else if (md >= 1024u) atomic_fetch_add_explicit(&hdev->bc_img_1k, 1u, memory_order_relaxed);
        }
        vbb_put_u64(rep, ht_alloc(&sess->ht, HT_IMAGE, (uint64_t)img, hi));
        return VK_SUCCESS;
    }

    case OP_DESTROY_IMAGE: {
        void *daux = NULL, *iaux = NULL; uint64_t vk_i = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_IMAGE, &vk_i, &iaux)) {
            HostDevice *hdev = (HostDevice *)daux;
            HostImage *hi = (HostImage *)iaux;
            if (!hi || !hi->is_swapchain_img) {
                hdev->vkDestroyImage(hdev->vk_dev, (VkImage)vk_i, NULL);
                atomic_fetch_sub_explicit(&hdev->live_img_count, 1u, memory_order_relaxed);
                if (hi && hi->is_bc) {
                    atomic_fetch_sub_explicit(&hdev->live_bc_img_count, 1u, memory_order_relaxed);
                }
            }
            free(hi);
        }
        return VK_SUCCESS;
    }

    case OP_GET_IMAGE_MEMORY_REQS: {
        void *daux = NULL, *iaux = NULL; uint64_t vk_i = 0;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) ||
            !ht_get(&sess->ht, vbr_u64(&rd), HT_IMAGE, &vk_i, &iaux))
            return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        HostImage *hi = (HostImage *)iaux;
        VkMemoryRequirements mr = {0};
        VkMemoryDedicatedRequirements ded = { .sType = VK_STRUCTURE_TYPE_MEMORY_DEDICATED_REQUIREMENTS };
        if (hdev->vkGetImageMemoryRequirements2) {
            VkImageMemoryRequirementsInfo2 ii = { VK_STRUCTURE_TYPE_IMAGE_MEMORY_REQUIREMENTS_INFO_2, NULL, (VkImage)vk_i };
            VkMemoryRequirements2 mr2 = { VK_STRUCTURE_TYPE_MEMORY_REQUIREMENTS_2, &ded, {0} };
            hdev->vkGetImageMemoryRequirements2(hdev->vk_dev, &ii, &mr2);
            mr = mr2.memoryRequirements;
        } else {
            hdev->vkGetImageMemoryRequirements(hdev->vk_dev, (VkImage)vk_i, &mr);
        }
        bool allow_hv = (hi && hi->tiling == VK_IMAGE_TILING_LINEAR);
        mr.memoryTypeBits = remap_mem_type_bits(hdev->pd, mr.memoryTypeBits, allow_hv);
        vbb_put_bytes(rep, &mr, sizeof(mr));
        vbb_put_u32(rep, ded.prefersDedicatedAllocation);
        vbb_put_u32(rep, ded.requiresDedicatedAllocation);
        return VK_SUCCESS;
    }

    case OP_GET_IMAGE_SUBRESOURCE_LAYOUT: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkImage img = (VkImage)ht_vk(&sess->ht, vbr_u64(&rd), HT_IMAGE);
        VkImageSubresource sub;
        vbr_get_bytes(&rd, &sub, sizeof(sub));
        VkSubresourceLayout lay = {0};
        hdev->vkGetImageSubresourceLayout(hdev->vk_dev, img, &sub, &lay);
        vbb_put_bytes(rep, &lay, sizeof(lay));
        return VK_SUCCESS;
    }

    case OP_BIND_IMAGE_MEMORY: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        uint32_t cnt = vbr_u32(&rd);
        VkResult r = VK_SUCCESS;
        for (uint32_t i = 0; i < cnt; i++) {
            VkImage img = (VkImage)ht_vk(&sess->ht, vbr_u64(&rd), HT_IMAGE);
            VkDeviceMemory m = (VkDeviceMemory)ht_vk(&sess->ht, vbr_u64(&rd), HT_MEMORY);
            VkDeviceSize off = vbr_u64(&rd);
            VkResult br = hdev->vkBindImageMemory(hdev->vk_dev, img, m, off);
            if (br != VK_SUCCESS && r == VK_SUCCESS) r = br;
        }
        if (r != VK_SUCCESS &&
            atomic_fetch_add_explicit(&hdev->err_log_count, 1u, memory_order_relaxed) < 32u) {
            fprintf(stderr, "[vk-host] vkBindImageMemory FAILED r=%d cnt=%u\n",
                    (int)r, (unsigned)cnt);
            fflush(stderr);
        }
        return r;
    }

    case OP_CREATE_IMAGE_VIEW: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkImageViewCreateInfo ci = { .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO };
        ci.flags = vbr_u32(&rd);
        uint64_t img_id = vbr_u64(&rd);
        uint64_t vk_img = 0; void *iaux = NULL;
        ht_get(&sess->ht, img_id, HT_IMAGE, &vk_img, &iaux);
        HostImage *hi = (HostImage *)iaux;
        ci.image = (VkImage)vk_img;
        ci.viewType = (VkImageViewType)vbr_u32(&rd);
        ci.format = (VkFormat)vbr_u32(&rd);
        vbr_get_bytes(&rd, &ci.components, sizeof(ci.components));
        vbr_get_bytes(&rd, &ci.subresourceRange, sizeof(ci.subresourceRange));
        if (hi && hi->mip_drop > 0u) {
            (void)host_img_adjust_range(hi, &ci.subresourceRange, true);
        }
        bool has_u = vbr_u8(&rd) != 0;
        uint32_t uval = vbr_u32(&rd);
        if (!hdev->pd->host_has_bc && lunet_bcn_is_bc_format(ci.format)) {
            ci.format = lunet_bcn_backing_format(ci.format);
        }
        if (!hdev->pd->host_has_bc && hi && hi->is_bc && !hi->bcn_use_staging &&
            !has_u && ci.format == VK_FORMAT_R8G8B8A8_SRGB) {
            has_u = true;
            uval = hi->orig_usage & ~(uint32_t)VK_IMAGE_USAGE_STORAGE_BIT;
        }
        VkImageViewUsageCreateInfo vuci = { VK_STRUCTURE_TYPE_IMAGE_VIEW_USAGE_CREATE_INFO, NULL, uval };
        if (has_u) ci.pNext = &vuci;

        VkImageView iv = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateImageView(hdev->vk_dev, &ci, NULL, &iv);
        if (r == VK_SUCCESS) {
            vbb_put_u64(rep, ht_alloc(&sess->ht, HT_IMAGE_VIEW, (uint64_t)iv, NULL));
        } else if (atomic_fetch_add_explicit(&hdev->err_log_count, 1u, memory_order_relaxed) < 32u) {
            fprintf(stderr,
                    "[vk-host] vkCreateImageView FAILED r=%d fmt=%d viewType=%d has_u=%d uval=0x%x\n",
                    (int)r, (int)ci.format, (int)ci.viewType, (int)has_u, (unsigned)uval);
            fflush(stderr);
        }
        return r;
    }

    case OP_DESTROY_IMAGE_VIEW: {
        void *daux = NULL; uint64_t vk_iv = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_IMAGE_VIEW, &vk_iv, NULL)) {
            ((HostDevice *)daux)->vkDestroyImageView(((HostDevice *)daux)->vk_dev, (VkImageView)vk_iv, NULL);
        }
        return VK_SUCCESS;
    }

    case OP_CREATE_SAMPLER: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkSamplerCreateInfo ci = { .sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO };
        vbr_get_bytes(&rd, (uint8_t *)&ci + 16, sizeof(ci) - 16);
        VkSamplerCustomBorderColorCreateInfoEXT cbc = { .sType = VK_STRUCTURE_TYPE_SAMPLER_CUSTOM_BORDER_COLOR_CREATE_INFO_EXT };
        bool has_cbc = vbr_u8(&rd) != 0;
        if (has_cbc) {
            vbr_get_bytes(&rd, &cbc.customBorderColor, sizeof(cbc.customBorderColor));
            cbc.format = (VkFormat)vbr_u32(&rd);
            cbc.pNext = ci.pNext;
            ci.pNext = &cbc;
        }
        VkSamplerReductionModeCreateInfo red = { .sType = VK_STRUCTURE_TYPE_SAMPLER_REDUCTION_MODE_CREATE_INFO };
        bool has_red = vbr_u8(&rd) != 0;
        red.reductionMode = (VkSamplerReductionMode)vbr_u32(&rd);
        if (has_red) {
            red.pNext = ci.pNext;
            ci.pNext = &red;
        }
        /* Clamp anisotropy to host limits */
        if (!hdev->pd->host_has_aniso) {
            ci.anisotropyEnable = VK_FALSE;
            ci.maxAnisotropy = 1.0f;
        } else if (ci.maxAnisotropy > hdev->pd->host_max_aniso) {
            ci.maxAnisotropy = hdev->pd->host_max_aniso;
        }
        VkSampler s = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateSampler(hdev->vk_dev, &ci, NULL, &s);
        if (r == VK_SUCCESS) vbb_put_u64(rep, ht_alloc(&sess->ht, HT_SAMPLER, (uint64_t)s, NULL));
        return r;
    }

    case OP_DESTROY_SAMPLER: {
        void *daux = NULL; uint64_t vk_s = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_SAMPLER, &vk_s, NULL)) {
            ((HostDevice *)daux)->vkDestroySampler(((HostDevice *)daux)->vk_dev, (VkSampler)vk_s, NULL);
        }
        return VK_SUCCESS;
    }

    case OP_CREATE_SHADER_MODULE: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        uint32_t flags = vbr_u32(&rd);
        uint32_t csz = vbr_u32(&rd);
        const void *code = vbr_get_ptr(&rd, csz);
        if (!code || csz == 0 || (csz & 3u)) return VK_ERROR_INVALID_SHADER_NV;

        /* Copy into aligned buffer + run spirv_patch defense-in-depth if host lacks clip/cull */
        uint32_t *aligned = (uint32_t *)malloc(csz);
        if (!aligned) return VK_ERROR_OUT_OF_HOST_MEMORY;
        memcpy(aligned, code, csz);
        uint32_t *use_words = aligned;
        size_t use_bytes = csz;
        uint32_t *patched_words = NULL;

        bool is_mali = (hdev->pd->host_props.vendorID == 0x13B5u);
        const char *no_mali_spv_env = getenv("LUNET_VK_NO_MALI_SPV_FIX");
        bool fix_mali_shift = is_mali && !(no_mali_spv_env && strcmp(no_mali_spv_env, "1") == 0);
        if (!hdev->pd->host_has_clip || !hdev->pd->host_has_cull || fix_mali_shift) {
            LunetSpirvPatchOpts opts = {
                .strip_clip_distance = !hdev->pd->host_has_clip,
                .strip_cull_distance = !hdev->pd->host_has_cull,
                .fix_mali_arith_shift = fix_mali_shift,
                .fix_mali_composite_const = fix_mali_shift,
            };
            size_t pw_cnt = 0;
            bool was_patched = false;
            if (lunet_spirv_patch(aligned, csz / 4u, &opts, &patched_words, &pw_cnt, &was_patched) &&
                was_patched && patched_words) {
                use_words = patched_words;
                use_bytes = pw_cnt * 4u;
            }
        }
        VkShaderModuleCreateInfo ci = {
            .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
            .flags = flags,
            .codeSize = use_bytes,
            .pCode = use_words,
        };
        VkShaderModule sm = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateShaderModule(hdev->vk_dev, &ci, NULL, &sm);
        free(patched_words);
        free(aligned);
        if (r == VK_SUCCESS) vbb_put_u64(rep, ht_alloc(&sess->ht, HT_SHADER, (uint64_t)sm, NULL));
        return r;
    }

    case OP_DESTROY_SHADER_MODULE: {
        void *daux = NULL; uint64_t vk_sm = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_SHADER, &vk_sm, NULL)) {
            ((HostDevice *)daux)->vkDestroyShaderModule(((HostDevice *)daux)->vk_dev, (VkShaderModule)vk_sm, NULL);
        }
        return VK_SUCCESS;
    }

    case OP_CREATE_PIPELINE_CACHE: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        uint32_t fl = vbr_u32(&rd), sz = vbr_u32(&rd);
        const void *data = sz ? vbr_get_ptr(&rd, sz) : NULL;
        VkPipelineCacheCreateInfo ci = { VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO, NULL, fl, sz, data };
        VkPipelineCache pc = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreatePipelineCache(hdev->vk_dev, &ci, NULL, &pc);
        if (r == VK_SUCCESS) vbb_put_u64(rep, ht_alloc(&sess->ht, HT_PIPELINE_CACHE, (uint64_t)pc, NULL));
        return r;
    }

    case OP_DESTROY_PIPELINE_CACHE: {
        void *daux = NULL; uint64_t vk_pc = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_PIPELINE_CACHE, &vk_pc, NULL)) {
            ((HostDevice *)daux)->vkDestroyPipelineCache(((HostDevice *)daux)->vk_dev, (VkPipelineCache)vk_pc, NULL);
        }
        return VK_SUCCESS;
    }

    case OP_GET_PIPELINE_CACHE_DATA: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkPipelineCache pc = (VkPipelineCache)ht_vk(&sess->ht, vbr_u64(&rd), HT_PIPELINE_CACHE);
        uint32_t req_sz = vbr_u32(&rd);
        bool want_data = vbr_u8(&rd) != 0;
        size_t sz = want_data ? req_sz : 0;
        void *buf = (want_data && sz) ? malloc(sz) : NULL;
        VkResult r = hdev->vkGetPipelineCacheData(hdev->vk_dev, pc, &sz, want_data ? buf : NULL);
        if (r == VK_SUCCESS || r == VK_INCOMPLETE) {
            vbb_put_u32(rep, (uint32_t)sz);
            if (want_data && buf && sz) vbb_put_bytes(rep, buf, sz);
        }
        free(buf);
        return r;
    }

    case OP_MERGE_PIPELINE_CACHES: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkPipelineCache dst = (VkPipelineCache)ht_vk(&sess->ht, vbr_u64(&rd), HT_PIPELINE_CACHE);
        uint32_t cnt = vbr_u32(&rd);
        VkPipelineCache *srcs = cnt ? (VkPipelineCache *)malloc(cnt * sizeof(*srcs)) : NULL;
        for (uint32_t i = 0; i < cnt; i++) srcs[i] = (VkPipelineCache)ht_vk(&sess->ht, vbr_u64(&rd), HT_PIPELINE_CACHE);
        VkResult r = hdev->vkMergePipelineCaches(hdev->vk_dev, dst, cnt, srcs);
        free(srcs);
        return r;
    }

    case OP_CREATE_PIPELINE_LAYOUT: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkPipelineLayoutCreateInfo ci = { .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO };
        ci.flags = vbr_u32(&rd);
        ci.setLayoutCount = vbr_u32(&rd);
        VkDescriptorSetLayout *sls = ci.setLayoutCount ? (VkDescriptorSetLayout *)malloc(ci.setLayoutCount * sizeof(*sls)) : NULL;
        for (uint32_t i = 0; i < ci.setLayoutCount; i++)
            sls[i] = (VkDescriptorSetLayout)ht_vk(&sess->ht, vbr_u64(&rd), HT_DESC_SET_LAYOUT);
        ci.pSetLayouts = sls;
        ci.pushConstantRangeCount = vbr_u32(&rd);
        ci.pPushConstantRanges = ci.pushConstantRangeCount
            ? (const VkPushConstantRange *)vbr_get_ptr(&rd, ci.pushConstantRangeCount * sizeof(VkPushConstantRange))
            : NULL;
        VkPipelineLayout pl = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreatePipelineLayout(hdev->vk_dev, &ci, NULL, &pl);
        free(sls);
        if (r == VK_SUCCESS) vbb_put_u64(rep, ht_alloc(&sess->ht, HT_PIPELINE_LAYOUT, (uint64_t)pl, NULL));
        return r;
    }

    case OP_DESTROY_PIPELINE_LAYOUT: {
        void *daux = NULL; uint64_t vk_pl = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_PIPELINE_LAYOUT, &vk_pl, NULL)) {
            ((HostDevice *)daux)->vkDestroyPipelineLayout(((HostDevice *)daux)->vk_dev, (VkPipelineLayout)vk_pl, NULL);
        }
        return VK_SUCCESS;
    }

    case OP_CREATE_GRAPHICS_PIPELINES: {
        worker_set_role(2);
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkPipelineCache pc = (VkPipelineCache)ht_vk(&sess->ht, vbr_u64(&rd), HT_PIPELINE_CACHE);
        VkPipelineCache use_pc = hdev->disk_cache ? hdev->disk_cache : pc;
        uint32_t cnt = vbr_u32(&rd);
        if (cnt == 0 || cnt > 256) return VK_ERROR_OUT_OF_HOST_MEMORY;

        VkGraphicsPipelineCreateInfo *cis = (VkGraphicsPipelineCreateInfo *)calloc(cnt, sizeof(*cis));
        VkPipeline *pipes = (VkPipeline *)calloc(cnt, sizeof(*pipes));
        void **allocs = NULL; uint32_t n_allocs = 0, cap_allocs = 0;
        #define TRACK_ALLOC(p) do { if (p) { if (n_allocs == cap_allocs) { cap_allocs = cap_allocs ? cap_allocs*2 : 64; allocs = (void**)realloc(allocs, cap_allocs*sizeof(void*)); } allocs[n_allocs++] = (p); } } while (0)

        for (uint32_t i = 0; i < cnt && !rd.err; i++) {
            VkGraphicsPipelineCreateInfo *ci = &cis[i];
            ci->sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO;
            ci->flags = vbr_u32(&rd);
            ci->stageCount = vbr_u32(&rd);
            if (ci->stageCount) {
                VkPipelineShaderStageCreateInfo *sts = (VkPipelineShaderStageCreateInfo *)calloc(ci->stageCount, sizeof(*sts));
                TRACK_ALLOC(sts);
                for (uint32_t j = 0; j < ci->stageCount; j++) {
                    char *nm = NULL; VkSpecializationInfo *sp = NULL; VkSpecializationMapEntry *me = NULL; void *sd = NULL;
                    unpack_shader_stage(sess, &rd, &sts[j], &nm, &sp, &me, &sd);
                    TRACK_ALLOC(nm); TRACK_ALLOC(sp); TRACK_ALLOC(me); TRACK_ALLOC(sd);
                }
                ci->pStages = sts;
            }
            if (vbr_u8(&rd)) {
                VkPipelineVertexInputStateCreateInfo *vi = (VkPipelineVertexInputStateCreateInfo *)calloc(1, sizeof(*vi));
                TRACK_ALLOC(vi);
                vi->sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO;
                vi->flags = vbr_u32(&rd);
                vi->vertexBindingDescriptionCount = vbr_u32(&rd);
                if (vi->vertexBindingDescriptionCount)
                    vi->pVertexBindingDescriptions = (const VkVertexInputBindingDescription *)
                        vbr_get_ptr(&rd, vi->vertexBindingDescriptionCount * sizeof(VkVertexInputBindingDescription));
                vi->vertexAttributeDescriptionCount = vbr_u32(&rd);
                if (vi->vertexAttributeDescriptionCount)
                    vi->pVertexAttributeDescriptions = (const VkVertexInputAttributeDescription *)
                        vbr_get_ptr(&rd, vi->vertexAttributeDescriptionCount * sizeof(VkVertexInputAttributeDescription));
                uint32_t divc = vbr_u32(&rd);
                if (divc) {
                    VkPipelineVertexInputDivisorStateCreateInfoEXT *div =
                        (VkPipelineVertexInputDivisorStateCreateInfoEXT *)calloc(1, sizeof(*div));
                    TRACK_ALLOC(div);
                    div->sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_DIVISOR_STATE_CREATE_INFO_EXT;
                    div->vertexBindingDivisorCount = divc;
                    div->pVertexBindingDivisors = (const VkVertexInputBindingDivisorDescriptionEXT *)
                        vbr_get_ptr(&rd, divc * sizeof(VkVertexInputBindingDivisorDescriptionEXT));
                    vi->pNext = div;
                }
                ci->pVertexInputState = vi;
            }
            if (vbr_u8(&rd)) {
                VkPipelineInputAssemblyStateCreateInfo *ia = (VkPipelineInputAssemblyStateCreateInfo *)calloc(1, sizeof(*ia));
                TRACK_ALLOC(ia);
                ia->sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO;
                vbr_get_bytes(&rd, (uint8_t *)ia + 16, sizeof(*ia) - 16);
                ci->pInputAssemblyState = ia;
            }
            if (vbr_u8(&rd)) {
                VkPipelineTessellationStateCreateInfo *ts = (VkPipelineTessellationStateCreateInfo *)calloc(1, sizeof(*ts));
                TRACK_ALLOC(ts);
                ts->sType = VK_STRUCTURE_TYPE_PIPELINE_TESSELLATION_STATE_CREATE_INFO;
                vbr_get_bytes(&rd, (uint8_t *)ts + 16, sizeof(*ts) - 16);
                ci->pTessellationState = ts;
            }
            if (vbr_u8(&rd)) {
                VkPipelineViewportStateCreateInfo *vp = (VkPipelineViewportStateCreateInfo *)calloc(1, sizeof(*vp));
                TRACK_ALLOC(vp);
                vp->sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO;
                vp->flags = vbr_u32(&rd);
                vp->viewportCount = vbr_u32(&rd);
                if (vbr_u8(&rd) && vp->viewportCount)
                    vp->pViewports = (const VkViewport *)vbr_get_ptr(&rd, vp->viewportCount * sizeof(VkViewport));
                vp->scissorCount = vbr_u32(&rd);
                if (vbr_u8(&rd) && vp->scissorCount)
                    vp->pScissors = (const VkRect2D *)vbr_get_ptr(&rd, vp->scissorCount * sizeof(VkRect2D));
                if (!hdev->pd->host_has_multi_vp) {
                    if (vp->viewportCount > 1) vp->viewportCount = 1;
                    if (vp->scissorCount > 1) vp->scissorCount = 1;
                }
                ci->pViewportState = vp;
            }
            if (vbr_u8(&rd)) {
                VkPipelineRasterizationStateCreateInfo *rs = (VkPipelineRasterizationStateCreateInfo *)calloc(1, sizeof(*rs));
                TRACK_ALLOC(rs);
                rs->sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO;
                vbr_get_bytes(&rd, (uint8_t *)rs + 16, sizeof(*rs) - 16);
                if (!hdev->pd->host_has_fill_nonsolid) rs->polygonMode = VK_POLYGON_MODE_FILL;
                if (!hdev->pd->host_has_wide_lines) rs->lineWidth = 1.0f;
                bool has_pv = vbr_u8(&rd) != 0;
                VkProvokingVertexModeEXT pvm = (VkProvokingVertexModeEXT)vbr_u32(&rd);
                if (has_pv) {
                    VkPipelineRasterizationProvokingVertexStateCreateInfoEXT *pv =
                        (VkPipelineRasterizationProvokingVertexStateCreateInfoEXT *)calloc(1, sizeof(*pv));
                    TRACK_ALLOC(pv);
                    pv->sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_PROVOKING_VERTEX_STATE_CREATE_INFO_EXT;
                    pv->provokingVertexMode = pvm;
                    pv->pNext = rs->pNext; rs->pNext = pv;
                }
                bool has_st = vbr_u8(&rd) != 0;
                uint32_t rstream = vbr_u32(&rd);
                if (has_st) {
                    VkPipelineRasterizationStateStreamCreateInfoEXT *st =
                        (VkPipelineRasterizationStateStreamCreateInfoEXT *)calloc(1, sizeof(*st));
                    TRACK_ALLOC(st);
                    st->sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_STREAM_CREATE_INFO_EXT;
                    st->rasterizationStream = rstream;
                    st->pNext = rs->pNext; rs->pNext = st;
                }
                if (vbr_u8(&rd)) {
                    VkPipelineRasterizationLineStateCreateInfoEXT *ls =
                        (VkPipelineRasterizationLineStateCreateInfoEXT *)calloc(1, sizeof(*ls));
                    TRACK_ALLOC(ls);
                    ls->sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_LINE_STATE_CREATE_INFO_EXT;
                    vbr_get_bytes(&rd, (uint8_t *)ls + 16, sizeof(*ls) - 16);
                    ls->pNext = rs->pNext; rs->pNext = ls;
                }
                ci->pRasterizationState = rs;
            }
            if (vbr_u8(&rd)) {
                VkPipelineMultisampleStateCreateInfo *ms = (VkPipelineMultisampleStateCreateInfo *)calloc(1, sizeof(*ms));
                TRACK_ALLOC(ms);
                ms->sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO;
                ms->flags = vbr_u32(&rd);
                ms->rasterizationSamples = (VkSampleCountFlagBits)vbr_u32(&rd);
                ms->sampleShadingEnable = vbr_u32(&rd);
                ms->minSampleShading = vbr_f32(&rd);
                uint32_t mw = vbr_u32(&rd);
                if (mw) ms->pSampleMask = (const VkSampleMask *)vbr_get_ptr(&rd, mw * sizeof(VkSampleMask));
                ms->alphaToCoverageEnable = vbr_u32(&rd);
                ms->alphaToOneEnable = vbr_u32(&rd);
                ci->pMultisampleState = ms;
            }
            if (vbr_u8(&rd)) {
                VkPipelineDepthStencilStateCreateInfo *ds = (VkPipelineDepthStencilStateCreateInfo *)calloc(1, sizeof(*ds));
                TRACK_ALLOC(ds);
                ds->sType = VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO;
                vbr_get_bytes(&rd, (uint8_t *)ds + 16, sizeof(*ds) - 16);
                if (!hdev->pd->host_has_depth_bounds) ds->depthBoundsTestEnable = VK_FALSE;
                ci->pDepthStencilState = ds;
            }
            if (vbr_u8(&rd)) {
                VkPipelineColorBlendStateCreateInfo *cb = (VkPipelineColorBlendStateCreateInfo *)calloc(1, sizeof(*cb));
                TRACK_ALLOC(cb);
                cb->sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO;
                cb->flags = vbr_u32(&rd);
                cb->logicOpEnable = vbr_u32(&rd);
                cb->logicOp = (VkLogicOp)vbr_u32(&rd);
                if (!hdev->pd->host_has_logic_op) cb->logicOpEnable = VK_FALSE;
                cb->attachmentCount = vbr_u32(&rd);
                if (cb->attachmentCount) {
                    VkPipelineColorBlendAttachmentState *atts =
                        (VkPipelineColorBlendAttachmentState *)malloc(cb->attachmentCount * sizeof(*atts));
                    TRACK_ALLOC(atts);
                    vbr_get_bytes(&rd, atts, cb->attachmentCount * sizeof(*atts));
                    if (!hdev->pd->host_has_dual_src) {
                        for (uint32_t a = 0; a < cb->attachmentCount; a++) {
                            atts[a].srcColorBlendFactor = clamp_dual_src_factor(atts[a].srcColorBlendFactor);
                            atts[a].dstColorBlendFactor = clamp_dual_src_factor(atts[a].dstColorBlendFactor);
                            atts[a].srcAlphaBlendFactor = clamp_dual_src_factor(atts[a].srcAlphaBlendFactor);
                            atts[a].dstAlphaBlendFactor = clamp_dual_src_factor(atts[a].dstAlphaBlendFactor);
                        }
                    }
                    cb->pAttachments = atts;
                }
                vbr_get_bytes(&rd, cb->blendConstants, sizeof(cb->blendConstants));
                ci->pColorBlendState = cb;
            }
            if (vbr_u8(&rd)) {
                VkPipelineDynamicStateCreateInfo *dy = (VkPipelineDynamicStateCreateInfo *)calloc(1, sizeof(*dy));
                TRACK_ALLOC(dy);
                dy->sType = VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO;
                dy->flags = vbr_u32(&rd);
                dy->dynamicStateCount = vbr_u32(&rd);
                if (dy->dynamicStateCount)
                    dy->pDynamicStates = (const VkDynamicState *)vbr_get_ptr(&rd, dy->dynamicStateCount * sizeof(VkDynamicState));
                ci->pDynamicState = dy;
            }
            ci->layout = (VkPipelineLayout)ht_vk(&sess->ht, vbr_u64(&rd), HT_PIPELINE_LAYOUT);
            ci->renderPass = (VkRenderPass)ht_vk(&sess->ht, vbr_u64(&rd), HT_RENDER_PASS);
            ci->subpass = vbr_u32(&rd);
            ci->basePipelineHandle = (VkPipeline)ht_vk(&sess->ht, vbr_u64(&rd), HT_PIPELINE);
            ci->basePipelineIndex = vbr_i32(&rd);
        }

        uint64_t compile_start = host_now_us();
        VkResult r = hdev->vkCreateGraphicsPipelines(hdev->vk_dev, use_pc, cnt, cis, NULL, pipes);
        host_stall_record(&g_stalls, STALL_GRAPHICS_PIPELINE, compile_start, host_now_us());
        if (r == VK_SUCCESS && hdev->disk_cache) {
            atomic_fetch_add_explicit(&hdev->pipelines_since_save, cnt, memory_order_relaxed);
            host_pipeline_cache_save(hdev, false);
        }
        uint32_t created_pipes = 0u;
        for (uint32_t i = 0; i < cnt; i++) {
            if (pipes[i]) created_pipes++;
            vbb_put_u64(rep, pipes[i] ? ht_alloc(&sess->ht, HT_PIPELINE, (uint64_t)pipes[i], NULL) : 0ull);
        }
        if (created_pipes) atomic_fetch_add_explicit(&hdev->live_pipe_count, created_pipes, memory_order_relaxed);
        for (uint32_t i = 0; i < n_allocs; i++) free(allocs[i]);
        free(allocs); free(pipes); free(cis);
        #undef TRACK_ALLOC
        return r;
    }

    case OP_CREATE_COMPUTE_PIPELINES: {
        worker_set_role(2);
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkPipelineCache pc = (VkPipelineCache)ht_vk(&sess->ht, vbr_u64(&rd), HT_PIPELINE_CACHE);
        VkPipelineCache use_pc = hdev->disk_cache ? hdev->disk_cache : pc;
        uint32_t cnt = vbr_u32(&rd);
        if (cnt == 0 || cnt > 256) return VK_ERROR_OUT_OF_HOST_MEMORY;
        VkComputePipelineCreateInfo *cis = (VkComputePipelineCreateInfo *)calloc(cnt, sizeof(*cis));
        VkPipeline *pipes = (VkPipeline *)calloc(cnt, sizeof(*pipes));
        void **allocs = (void **)calloc(cnt * 4u, sizeof(void *));
        uint32_t n_allocs = 0;

        for (uint32_t i = 0; i < cnt && !rd.err; i++) {
            cis[i].sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO;
            cis[i].flags = vbr_u32(&rd);
            char *nm = NULL; VkSpecializationInfo *sp = NULL; VkSpecializationMapEntry *me = NULL; void *sd = NULL;
            unpack_shader_stage(sess, &rd, &cis[i].stage, &nm, &sp, &me, &sd);
            if (nm) allocs[n_allocs++] = nm;
            if (sp) allocs[n_allocs++] = sp;
            if (me) allocs[n_allocs++] = me;
            if (sd) allocs[n_allocs++] = sd;
            cis[i].layout = (VkPipelineLayout)ht_vk(&sess->ht, vbr_u64(&rd), HT_PIPELINE_LAYOUT);
            cis[i].basePipelineHandle = (VkPipeline)ht_vk(&sess->ht, vbr_u64(&rd), HT_PIPELINE);
            cis[i].basePipelineIndex = vbr_i32(&rd);
        }
        uint64_t compile_start = host_now_us();
        VkResult r = hdev->vkCreateComputePipelines(hdev->vk_dev, use_pc, cnt, cis, NULL, pipes);
        host_stall_record(&g_stalls, STALL_COMPUTE_PIPELINE, compile_start, host_now_us());
        if (r == VK_SUCCESS && hdev->disk_cache) {
            atomic_fetch_add_explicit(&hdev->pipelines_since_save, cnt, memory_order_relaxed);
            host_pipeline_cache_save(hdev, false);
        }
        uint32_t created_pipes = 0u;
        for (uint32_t i = 0; i < cnt; i++) {
            if (pipes[i]) created_pipes++;
            vbb_put_u64(rep, pipes[i] ? ht_alloc(&sess->ht, HT_PIPELINE, (uint64_t)pipes[i], NULL) : 0ull);
        }
        if (created_pipes) atomic_fetch_add_explicit(&hdev->live_pipe_count, created_pipes, memory_order_relaxed);
        for (uint32_t i = 0; i < n_allocs; i++) free(allocs[i]);
        free(allocs); free(pipes); free(cis);
        return r;
    }

    case OP_DESTROY_PIPELINE: {
        void *daux = NULL; uint64_t vk_p = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_PIPELINE, &vk_p, NULL)) {
            HostDevice *hdev = (HostDevice *)daux;
            hdev->vkDestroyPipeline(hdev->vk_dev, (VkPipeline)vk_p, NULL);
            atomic_fetch_sub_explicit(&hdev->live_pipe_count, 1u, memory_order_relaxed);
        }
        return VK_SUCCESS;
    }

    case OP_CREATE_DESCRIPTOR_SET_LAYOUT: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkDescriptorSetLayoutCreateInfo ci = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO };
        ci.flags = vbr_u32(&rd);
        ci.bindingCount = vbr_u32(&rd);
        VkDescriptorSetLayoutBinding *bs = ci.bindingCount ? (VkDescriptorSetLayoutBinding *)calloc(ci.bindingCount, sizeof(*bs)) : NULL;
        VkSampler **imm_arrs = ci.bindingCount ? (VkSampler **)calloc(ci.bindingCount, sizeof(VkSampler *)) : NULL;
        for (uint32_t i = 0; i < ci.bindingCount; i++) {
            bs[i].binding = vbr_u32(&rd);
            bs[i].descriptorType = (VkDescriptorType)vbr_u32(&rd);
            bs[i].descriptorCount = vbr_u32(&rd);
            bs[i].stageFlags = vbr_u32(&rd);
            if (vbr_u8(&rd) && bs[i].descriptorCount) {
                imm_arrs[i] = (VkSampler *)malloc(bs[i].descriptorCount * sizeof(VkSampler));
                for (uint32_t j = 0; j < bs[i].descriptorCount; j++)
                    imm_arrs[i][j] = (VkSampler)ht_vk(&sess->ht, vbr_u64(&rd), HT_SAMPLER);
                bs[i].pImmutableSamplers = imm_arrs[i];
            }
        }
        ci.pBindings = bs;
        uint32_t bfc = vbr_u32(&rd);
        VkDescriptorSetLayoutBindingFlagsCreateInfo bfci = {
            .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_BINDING_FLAGS_CREATE_INFO,
            .bindingCount = bfc,
            .pBindingFlags = bfc ? (const VkDescriptorBindingFlags *)vbr_get_ptr(&rd, bfc * 4u) : NULL,
        };
        if (bfc) ci.pNext = &bfci;

        VkDescriptorSetLayout dsl = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateDescriptorSetLayout(hdev->vk_dev, &ci, NULL, &dsl);
        if (imm_arrs) { for (uint32_t i = 0; i < ci.bindingCount; i++) free(imm_arrs[i]); free(imm_arrs); }
        free(bs);
        if (r == VK_SUCCESS) vbb_put_u64(rep, ht_alloc(&sess->ht, HT_DESC_SET_LAYOUT, (uint64_t)dsl, NULL));
        return r;
    }

    case OP_DESTROY_DESCRIPTOR_SET_LAYOUT: {
        void *daux = NULL; uint64_t vk_d = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_DESC_SET_LAYOUT, &vk_d, NULL)) {
            ((HostDevice *)daux)->vkDestroyDescriptorSetLayout(((HostDevice *)daux)->vk_dev, (VkDescriptorSetLayout)vk_d, NULL);
        }
        return VK_SUCCESS;
    }

    case OP_CREATE_DESCRIPTOR_POOL: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkDescriptorPoolCreateInfo ci = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO };
        ci.flags = vbr_u32(&rd);
        ci.maxSets = vbr_u32(&rd);
        ci.poolSizeCount = vbr_u32(&rd);
        ci.pPoolSizes = ci.poolSizeCount
            ? (const VkDescriptorPoolSize *)vbr_get_ptr(&rd, ci.poolSizeCount * sizeof(VkDescriptorPoolSize))
            : NULL;
        VkDescriptorPool dp = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateDescriptorPool(hdev->vk_dev, &ci, NULL, &dp);
        if (r == VK_SUCCESS) {
            HostPoolTrack *pt = pool_track_create();
            vbb_put_u64(rep, ht_alloc(&sess->ht, HT_DESC_POOL, (uint64_t)dp, pt));
        }
        return r;
    }

    case OP_DESTROY_DESCRIPTOR_POOL: {
        void *daux = NULL, *paux = NULL; uint64_t vk_dp = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_DESC_POOL, &vk_dp, &paux)) {
            pool_track_destroy(&sess->ht, (HostPoolTrack *)paux, HT_DESC_SET);
            ((HostDevice *)daux)->vkDestroyDescriptorPool(((HostDevice *)daux)->vk_dev, (VkDescriptorPool)vk_dp, NULL);
        }
        return VK_SUCCESS;
    }

    case OP_RESET_DESCRIPTOR_POOL: {
        void *daux = NULL, *paux = NULL; uint64_t vk_dp = 0;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DESC_POOL, &vk_dp, &paux)) return VK_ERROR_DEVICE_LOST;
        uint32_t fl = vbr_u32(&rd);
        VkResult r = hdev->vkResetDescriptorPool(hdev->vk_dev, (VkDescriptorPool)vk_dp, fl);
        if (r == VK_SUCCESS && paux) {
            pool_track_reclaim_all(&sess->ht, (HostPoolTrack *)paux, HT_DESC_SET);
        }
        return r;
    }

    case OP_ALLOCATE_DESCRIPTOR_SETS: {
        void *daux = NULL, *paux = NULL; uint64_t vk_dp = 0;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        atomic_fetch_add_explicit(&hdev->prof_desc_alloc, 1u, memory_order_relaxed);
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DESC_POOL, &vk_dp, &paux)) return VK_ERROR_OUT_OF_POOL_MEMORY;
        VkDescriptorPool dp = (VkDescriptorPool)vk_dp;
        HostPoolTrack *pt = (HostPoolTrack *)paux;
        uint32_t cnt = vbr_u32(&rd);
        VkDescriptorSetLayout stack_sls[256];
        VkDescriptorSet       stack_sets[256];
        uint64_t              stack_ids[256];
        VkDescriptorSetLayout *sls = (cnt <= 256u) ? stack_sls : (VkDescriptorSetLayout *)malloc(cnt * sizeof(*sls));
        VkDescriptorSet *sets = (cnt <= 256u) ? stack_sets : (VkDescriptorSet *)calloc(cnt, sizeof(*sets));
        uint64_t *ids = (cnt <= 256u) ? stack_ids : (uint64_t *)malloc(cnt * sizeof(*ids));
        if (cnt > 0u && (!sls || !sets || !ids)) {
            if (sls != stack_sls) free(sls);
            if (sets != stack_sets) free(sets);
            if (ids != stack_ids) free(ids);
            return VK_ERROR_OUT_OF_HOST_MEMORY;
        }
        bool bad_layout = false;
        for (uint32_t i = 0; i < cnt; i++) {
            sls[i] = (VkDescriptorSetLayout)ht_vk(&sess->ht, vbr_u64(&rd), HT_DESC_SET_LAYOUT);
            if (sls[i] == VK_NULL_HANDLE) bad_layout = true;
        }
        uint32_t vcc = vbr_u32(&rd);
        const uint32_t *vc_ptr = vcc ? (const uint32_t *)vbr_get_ptr(&rd, vcc * 4u) : NULL;
        VkResult r = VK_ERROR_OUT_OF_POOL_MEMORY;
        if (!bad_layout && !rd.err) {
            VkDescriptorSetVariableDescriptorCountAllocateInfo vc = {
                .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_VARIABLE_DESCRIPTOR_COUNT_ALLOCATE_INFO,
                .descriptorSetCount = vcc,
                .pDescriptorCounts = vc_ptr,
            };
            VkDescriptorSetAllocateInfo ai = {
                .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
                .pNext = vcc ? &vc : NULL,
                .descriptorPool = dp,
                .descriptorSetCount = cnt,
                .pSetLayouts = sls,
            };
            r = hdev->vkAllocateDescriptorSets(hdev->vk_dev, &ai, sets);
            if (r == VK_SUCCESS) {
                for (uint32_t i = 0; i < cnt; i++) {
                    ids[i] = ht_alloc(&sess->ht, HT_DESC_SET, (uint64_t)sets[i], NULL);
                    vbb_put_u64(rep, ids[i]);
                }
                if (pt && cnt > 0u) pool_track_add_batch(pt, ids, cnt);
            }
        }
        if (sls != stack_sls) free(sls);
        if (sets != stack_sets) free(sets);
        if (ids != stack_ids) free(ids);
        return r;
    }

    case OP_FREE_DESCRIPTOR_SETS: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkDescriptorPool dp = (VkDescriptorPool)ht_vk(&sess->ht, vbr_u64(&rd), HT_DESC_POOL);
        uint32_t cnt = vbr_u32(&rd);
        VkDescriptorSet *sets = cnt ? (VkDescriptorSet *)malloc(cnt * sizeof(*sets)) : NULL;
        for (uint32_t i = 0; i < cnt; i++) {
            uint64_t vk_s = 0;
            ht_remove(&sess->ht, vbr_u64(&rd), HT_DESC_SET, &vk_s, NULL);
            sets[i] = (VkDescriptorSet)vk_s;
        }
        VkResult r = hdev->vkFreeDescriptorSets(hdev->vk_dev, dp, cnt, sets);
        free(sets);
        return r;
    }

    case OP_UPDATE_DESCRIPTOR_SETS: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        atomic_fetch_add_explicit(&hdev->prof_desc_upd, 1u, memory_order_relaxed);
        uint32_t wc = vbr_u32(&rd);
        return apply_descriptor_updates(sess, hdev, &rd, wc, true);
    }

    case OP_CREATE_RENDER_PASS: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkRenderPassCreateInfo ci = { .sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO };
        ci.flags = vbr_u32(&rd);
        ci.attachmentCount = vbr_u32(&rd);
        ci.pAttachments = ci.attachmentCount
            ? (const VkAttachmentDescription *)vbr_get_ptr(&rd, ci.attachmentCount * sizeof(VkAttachmentDescription))
            : NULL;
        ci.subpassCount = vbr_u32(&rd);
        VkSubpassDescription *sps = ci.subpassCount ? (VkSubpassDescription *)calloc(ci.subpassCount, sizeof(*sps)) : NULL;
        for (uint32_t i = 0; i < ci.subpassCount && !rd.err; i++) {
            sps[i].flags = vbr_u32(&rd);
            sps[i].pipelineBindPoint = (VkPipelineBindPoint)vbr_u32(&rd);
            sps[i].inputAttachmentCount = vbr_u32(&rd);
            if (sps[i].inputAttachmentCount)
                sps[i].pInputAttachments = (const VkAttachmentReference *)vbr_get_ptr(&rd, sps[i].inputAttachmentCount * sizeof(VkAttachmentReference));
            sps[i].colorAttachmentCount = vbr_u32(&rd);
            if (sps[i].colorAttachmentCount)
                sps[i].pColorAttachments = (const VkAttachmentReference *)vbr_get_ptr(&rd, sps[i].colorAttachmentCount * sizeof(VkAttachmentReference));
            if (vbr_u8(&rd) && sps[i].colorAttachmentCount)
                sps[i].pResolveAttachments = (const VkAttachmentReference *)vbr_get_ptr(&rd, sps[i].colorAttachmentCount * sizeof(VkAttachmentReference));
            if (vbr_u8(&rd))
                sps[i].pDepthStencilAttachment = (const VkAttachmentReference *)vbr_get_ptr(&rd, sizeof(VkAttachmentReference));
            sps[i].preserveAttachmentCount = vbr_u32(&rd);
            if (sps[i].preserveAttachmentCount)
                sps[i].pPreserveAttachments = (const uint32_t *)vbr_get_ptr(&rd, sps[i].preserveAttachmentCount * 4u);
        }
        ci.pSubpasses = sps;
        ci.dependencyCount = vbr_u32(&rd);
        ci.pDependencies = ci.dependencyCount
            ? (const VkSubpassDependency *)vbr_get_ptr(&rd, ci.dependencyCount * sizeof(VkSubpassDependency))
            : NULL;
        VkRenderPass rp = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateRenderPass(hdev->vk_dev, &ci, NULL, &rp);
        free(sps);
        if (r == VK_SUCCESS) vbb_put_u64(rep, ht_alloc(&sess->ht, HT_RENDER_PASS, (uint64_t)rp, NULL));
        return r;
    }

    case OP_CREATE_RENDER_PASS2: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        if (!hdev->vkCreateRenderPass2) return VK_ERROR_FEATURE_NOT_PRESENT;

        void **allocs = NULL; uint32_t na = 0, ca = 0;
        #define RP2_ALLOC(sz) ({ void *_p = calloc(1, (sz)); if (_p) { if (na == ca) { ca = ca ? ca*2 : 32; allocs = (void**)realloc(allocs, ca*sizeof(void*)); } allocs[na++] = _p; } _p; })

        VkRenderPassCreateInfo2 ci = { .sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO_2 };
        ci.flags = vbr_u32(&rd);
        ci.attachmentCount = vbr_u32(&rd);
        VkAttachmentDescription2 *atts = ci.attachmentCount ? (VkAttachmentDescription2 *)RP2_ALLOC(ci.attachmentCount * sizeof(*atts)) : NULL;
        for (uint32_t i = 0; i < ci.attachmentCount; i++) {
            atts[i].sType = VK_STRUCTURE_TYPE_ATTACHMENT_DESCRIPTION_2;
            vbr_get_bytes(&rd, (uint8_t *)&atts[i] + 16, sizeof(VkAttachmentDescription2) - 16);
            if (vbr_u8(&rd)) {
                VkAttachmentDescriptionStencilLayout *sl = (VkAttachmentDescriptionStencilLayout *)RP2_ALLOC(sizeof(*sl));
                sl->sType = VK_STRUCTURE_TYPE_ATTACHMENT_DESCRIPTION_STENCIL_LAYOUT;
                sl->stencilInitialLayout = (VkImageLayout)vbr_u32(&rd);
                sl->stencilFinalLayout = (VkImageLayout)vbr_u32(&rd);
                atts[i].pNext = sl;
            }
        }
        ci.pAttachments = atts;

        ci.subpassCount = vbr_u32(&rd);
        VkSubpassDescription2 *sps = ci.subpassCount ? (VkSubpassDescription2 *)RP2_ALLOC(ci.subpassCount * sizeof(*sps)) : NULL;
        for (uint32_t i = 0; i < ci.subpassCount; i++) {
            sps[i].sType = VK_STRUCTURE_TYPE_SUBPASS_DESCRIPTION_2;
            sps[i].flags = vbr_u32(&rd);
            sps[i].pipelineBindPoint = (VkPipelineBindPoint)vbr_u32(&rd);
            sps[i].viewMask = vbr_u32(&rd);
            #define READ_REF2(dst) do { \
                (dst)->sType = VK_STRUCTURE_TYPE_ATTACHMENT_REFERENCE_2; \
                (dst)->attachment = vbr_u32(&rd); \
                (dst)->layout = (VkImageLayout)vbr_u32(&rd); \
                (dst)->aspectMask = vbr_u32(&rd); \
                uint8_t _hsl = vbr_u8(&rd); uint32_t _slv = vbr_u32(&rd); \
                if (_hsl) { \
                    VkAttachmentReferenceStencilLayout *_s = (VkAttachmentReferenceStencilLayout *)RP2_ALLOC(sizeof(*_s)); \
                    _s->sType = VK_STRUCTURE_TYPE_ATTACHMENT_REFERENCE_STENCIL_LAYOUT; \
                    _s->stencilLayout = (VkImageLayout)_slv; \
                    (dst)->pNext = _s; \
                } \
            } while (0)

            sps[i].inputAttachmentCount = vbr_u32(&rd);
            if (sps[i].inputAttachmentCount) {
                VkAttachmentReference2 *r2 = (VkAttachmentReference2 *)RP2_ALLOC(sps[i].inputAttachmentCount * sizeof(*r2));
                for (uint32_t j = 0; j < sps[i].inputAttachmentCount; j++) READ_REF2(&r2[j]);
                sps[i].pInputAttachments = r2;
            }
            sps[i].colorAttachmentCount = vbr_u32(&rd);
            if (sps[i].colorAttachmentCount) {
                VkAttachmentReference2 *r2 = (VkAttachmentReference2 *)RP2_ALLOC(sps[i].colorAttachmentCount * sizeof(*r2));
                for (uint32_t j = 0; j < sps[i].colorAttachmentCount; j++) READ_REF2(&r2[j]);
                sps[i].pColorAttachments = r2;
            }
            if (vbr_u8(&rd) && sps[i].colorAttachmentCount) {
                VkAttachmentReference2 *r2 = (VkAttachmentReference2 *)RP2_ALLOC(sps[i].colorAttachmentCount * sizeof(*r2));
                for (uint32_t j = 0; j < sps[i].colorAttachmentCount; j++) READ_REF2(&r2[j]);
                sps[i].pResolveAttachments = r2;
            }
            if (vbr_u8(&rd)) {
                VkAttachmentReference2 *r2 = (VkAttachmentReference2 *)RP2_ALLOC(sizeof(*r2));
                READ_REF2(r2);
                sps[i].pDepthStencilAttachment = r2;
            }
            sps[i].preserveAttachmentCount = vbr_u32(&rd);
            if (sps[i].preserveAttachmentCount)
                sps[i].pPreserveAttachments = (const uint32_t *)vbr_get_ptr(&rd, sps[i].preserveAttachmentCount * 4u);
            if (vbr_u8(&rd)) {
                VkSubpassDescriptionDepthStencilResolve *dsr = (VkSubpassDescriptionDepthStencilResolve *)RP2_ALLOC(sizeof(*dsr));
                dsr->sType = VK_STRUCTURE_TYPE_SUBPASS_DESCRIPTION_DEPTH_STENCIL_RESOLVE;
                dsr->depthResolveMode = (VkResolveModeFlagBits)vbr_u32(&rd);
                dsr->stencilResolveMode = (VkResolveModeFlagBits)vbr_u32(&rd);
                if (vbr_u8(&rd)) {
                    VkAttachmentReference2 *r2 = (VkAttachmentReference2 *)RP2_ALLOC(sizeof(*r2));
                    READ_REF2(r2);
                    dsr->pDepthStencilResolveAttachment = r2;
                }
                sps[i].pNext = dsr;
            }
            #undef READ_REF2
        }
        ci.pSubpasses = sps;

        ci.dependencyCount = vbr_u32(&rd);
        VkSubpassDependency2 *deps = ci.dependencyCount ? (VkSubpassDependency2 *)RP2_ALLOC(ci.dependencyCount * sizeof(*deps)) : NULL;
        for (uint32_t i = 0; i < ci.dependencyCount; i++) {
            deps[i].sType = VK_STRUCTURE_TYPE_SUBPASS_DEPENDENCY_2;
            vbr_get_bytes(&rd, (uint8_t *)&deps[i] + 16, sizeof(VkSubpassDependency2) - 16);
        }
        ci.pDependencies = deps;
        ci.correlatedViewMaskCount = vbr_u32(&rd);
        if (ci.correlatedViewMaskCount)
            ci.pCorrelatedViewMasks = (const uint32_t *)vbr_get_ptr(&rd, ci.correlatedViewMaskCount * 4u);

        VkRenderPass rp = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateRenderPass2(hdev->vk_dev, &ci, NULL, &rp);
        for (uint32_t i = 0; i < na; i++) free(allocs[i]);
        free(allocs);
        #undef RP2_ALLOC
        if (r == VK_SUCCESS) vbb_put_u64(rep, ht_alloc(&sess->ht, HT_RENDER_PASS, (uint64_t)rp, NULL));
        return r;
    }

    case OP_DESTROY_RENDER_PASS: {
        void *daux = NULL; uint64_t vk_rp = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_RENDER_PASS, &vk_rp, NULL)) {
            ((HostDevice *)daux)->vkDestroyRenderPass(((HostDevice *)daux)->vk_dev, (VkRenderPass)vk_rp, NULL);
        }
        return VK_SUCCESS;
    }

    case OP_CREATE_FRAMEBUFFER: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkFramebufferCreateInfo ci = { .sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO };
        ci.flags = vbr_u32(&rd);
        ci.renderPass = (VkRenderPass)ht_vk(&sess->ht, vbr_u64(&rd), HT_RENDER_PASS);
        bool imageless = (ci.flags & VK_FRAMEBUFFER_CREATE_IMAGELESS_BIT) != 0;
        ci.attachmentCount = vbr_u32(&rd);
        VkImageView *ivs = (!imageless && ci.attachmentCount)
                               ? (VkImageView *)malloc(ci.attachmentCount * sizeof(*ivs))
                               : NULL;
        if (ivs) {
            for (uint32_t i = 0; i < ci.attachmentCount; i++)
                ivs[i] = (VkImageView)ht_vk(&sess->ht, vbr_u64(&rd), HT_IMAGE_VIEW);
        }
        ci.pAttachments = ivs;
        ci.width = vbr_u32(&rd);
        ci.height = vbr_u32(&rd);
        ci.layers = vbr_u32(&rd);
        uint32_t aic = vbr_u32(&rd);
        VkFramebufferAttachmentImageInfo *ais = aic ? (VkFramebufferAttachmentImageInfo *)calloc(aic, sizeof(*ais)) : NULL;
        VkFormat **fmts = aic ? (VkFormat **)calloc(aic, sizeof(VkFormat *)) : NULL;
        for (uint32_t i = 0; i < aic; i++) {
            ais[i].sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_ATTACHMENT_IMAGE_INFO;
            ais[i].flags = vbr_u32(&rd);
            ais[i].usage = vbr_u32(&rd);
            ais[i].width = vbr_u32(&rd);
            ais[i].height = vbr_u32(&rd);
            ais[i].layerCount = vbr_u32(&rd);
            ais[i].viewFormatCount = vbr_u32(&rd);
            if (ais[i].viewFormatCount) {
                fmts[i] = (VkFormat *)malloc(ais[i].viewFormatCount * sizeof(VkFormat));
                for (uint32_t j = 0; j < ais[i].viewFormatCount; j++) {
                    VkFormat f = (VkFormat)vbr_u32(&rd);
                    if (!hdev->pd->host_has_bc && lunet_bcn_is_bc_format(f)) f = lunet_bcn_backing_format(f);
                    fmts[i][j] = f;
                }
                ais[i].pViewFormats = fmts[i];
            }
        }
        VkFramebufferAttachmentsCreateInfo faci = {
            .sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_ATTACHMENTS_CREATE_INFO,
            .attachmentImageInfoCount = aic,
            .pAttachmentImageInfos = ais,
        };
        if (imageless && aic) ci.pNext = &faci;
        VkFramebuffer fb = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateFramebuffer(hdev->vk_dev, &ci, NULL, &fb);
        if (fmts) { for (uint32_t i = 0; i < aic; i++) free(fmts[i]); free(fmts); }
        free(ais); free(ivs);
        if (r == VK_SUCCESS) vbb_put_u64(rep, ht_alloc(&sess->ht, HT_FRAMEBUFFER, (uint64_t)fb, NULL));
        return r;
    }

    case OP_DESTROY_FRAMEBUFFER: {
        void *daux = NULL; uint64_t vk_fb = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_FRAMEBUFFER, &vk_fb, NULL)) {
            ((HostDevice *)daux)->vkDestroyFramebuffer(((HostDevice *)daux)->vk_dev, (VkFramebuffer)vk_fb, NULL);
        }
        return VK_SUCCESS;
    }

    case OP_CREATE_QUERY_POOL: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkQueryPoolCreateInfo ci = {
            VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO, NULL,
            vbr_u32(&rd), (VkQueryType)vbr_u32(&rd), vbr_u32(&rd), vbr_u32(&rd)
        };
        VkQueryPool qp = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateQueryPool(hdev->vk_dev, &ci, NULL, &qp);
        if (r == VK_SUCCESS) {
            vbb_put_u64(rep, ht_alloc(&sess->ht, HT_QUERY_POOL, (uint64_t)qp, NULL));
        } else if (atomic_fetch_add_explicit(&hdev->err_log_count, 1u, memory_order_relaxed) < 32u) {
            fprintf(stderr, "[vk-host] vkCreateQueryPool FAILED r=%d type=%d count=%u\n",
                    (int)r, (int)ci.queryType, (unsigned)ci.queryCount);
            fflush(stderr);
        }
        return r;
    }

    case OP_DESTROY_QUERY_POOL: {
        void *daux = NULL; uint64_t vk_qp = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_QUERY_POOL, &vk_qp, NULL)) {
            ((HostDevice *)daux)->vkDestroyQueryPool(((HostDevice *)daux)->vk_dev, (VkQueryPool)vk_qp, NULL);
        }
        return VK_SUCCESS;
    }

    case OP_GET_QUERY_POOL_RESULTS: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        atomic_fetch_add_explicit(&hdev->prof_query_results, 1u, memory_order_relaxed);
        VkQueryPool qp = (VkQueryPool)ht_vk(&sess->ht, vbr_u64(&rd), HT_QUERY_POOL);
        uint32_t fq = vbr_u32(&rd), qc = vbr_u32(&rd), dsz = vbr_u32(&rd);
        VkDeviceSize st = vbr_u64(&rd);
        VkQueryResultFlags fl = vbr_u32(&rd);
        void *buf = dsz ? calloc(1, dsz) : NULL;
        VkResult r = hdev->vkGetQueryPoolResults(hdev->vk_dev, qp, fq, qc, dsz, buf, st, fl);
        if ((r == VK_SUCCESS || r == VK_NOT_READY) && buf && dsz) {
            vbb_put_bytes(rep, buf, dsz);
        } else if (r != VK_SUCCESS && r != VK_NOT_READY &&
                   atomic_fetch_add_explicit(&hdev->err_log_count, 1u, memory_order_relaxed) < 32u) {
            fprintf(stderr, "[vk-host] vkGetQueryPoolResults FAILED r=%d fq=%u qc=%u fl=0x%x\n",
                    (int)r, (unsigned)fq, (unsigned)qc, (unsigned)fl);
            fflush(stderr);
        }
        free(buf);
        return r;
    }

    case OP_RESET_QUERY_POOL: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkQueryPool qp = (VkQueryPool)ht_vk(&sess->ht, vbr_u64(&rd), HT_QUERY_POOL);
        uint32_t fq = vbr_u32(&rd), qc = vbr_u32(&rd);
        if (hdev->vkResetQueryPool) hdev->vkResetQueryPool(hdev->vk_dev, qp, fq, qc);
        return VK_SUCCESS;
    }

    case OP_CREATE_COMMAND_POOL: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkCommandPoolCreateInfo ci = {
            VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, NULL,
            vbr_u32(&rd) | VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
            vbr_u32(&rd)
        };
        VkCommandPool cp = VK_NULL_HANDLE;
        VkResult r = hdev->vkCreateCommandPool(hdev->vk_dev, &ci, NULL, &cp);
        if (r == VK_SUCCESS) {
            HostPoolTrack *pt = pool_track_create();
            vbb_put_u64(rep, ht_alloc(&sess->ht, HT_CMD_POOL, (uint64_t)cp, pt));
        }
        return r;
    }

    case OP_DESTROY_COMMAND_POOL: {
        void *daux = NULL, *paux = NULL; uint64_t vk_cp = 0;
        if (ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux) &&
            ht_remove(&sess->ht, vbr_u64(&rd), HT_CMD_POOL, &vk_cp, &paux)) {
            pool_track_destroy(&sess->ht, (HostPoolTrack *)paux, HT_CMD_BUF);
            ((HostDevice *)daux)->vkDestroyCommandPool(((HostDevice *)daux)->vk_dev, (VkCommandPool)vk_cp, NULL);
        }
        return VK_SUCCESS;
    }

    case OP_RESET_COMMAND_POOL: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkCommandPool cp = (VkCommandPool)ht_vk(&sess->ht, vbr_u64(&rd), HT_CMD_POOL);
        return hdev->vkResetCommandPool(hdev->vk_dev, cp, vbr_u32(&rd));
    }

    case OP_TRIM_COMMAND_POOL: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkCommandPool cp = (VkCommandPool)ht_vk(&sess->ht, vbr_u64(&rd), HT_CMD_POOL);
        uint32_t fl = vbr_u32(&rd);
        if (hdev->vkTrimCommandPool) hdev->vkTrimCommandPool(hdev->vk_dev, cp, fl);
        return VK_SUCCESS;
    }

    case OP_ALLOCATE_COMMAND_BUFFERS: {
        void *daux = NULL, *paux = NULL; uint64_t vk_cp = 0;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_CMD_POOL, &vk_cp, &paux)) return VK_ERROR_DEVICE_LOST;
        VkCommandPool cp = (VkCommandPool)vk_cp;
        HostPoolTrack *pt = (HostPoolTrack *)paux;
        VkCommandBufferLevel lvl = (VkCommandBufferLevel)vbr_u32(&rd);
        uint32_t cnt = vbr_u32(&rd);
        VkCommandBuffer *cbs = cnt ? (VkCommandBuffer *)calloc(cnt, sizeof(*cbs)) : NULL;
        VkCommandBufferAllocateInfo ai = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, NULL, cp, lvl, cnt };
        VkResult r = hdev->vkAllocateCommandBuffers(hdev->vk_dev, &ai, cbs);
        if (r == VK_SUCCESS) {
            for (uint32_t i = 0; i < cnt; i++) {
                uint64_t id = ht_alloc(&sess->ht, HT_CMD_BUF, (uint64_t)cbs[i], NULL);
                if (pt) pool_track_add(pt, id);
                vbb_put_u64(rep, id);
            }
        }
        free(cbs);
        return r;
    }

    case OP_FREE_COMMAND_BUFFERS: {
        void *daux = NULL;
        if (!ht_get(&sess->ht, vbr_u64(&rd), HT_DEVICE, NULL, &daux)) return VK_ERROR_DEVICE_LOST;
        HostDevice *hdev = (HostDevice *)daux;
        VkCommandPool cp = (VkCommandPool)ht_vk(&sess->ht, vbr_u64(&rd), HT_CMD_POOL);
        uint32_t cnt = vbr_u32(&rd);
        VkCommandBuffer *cbs = cnt ? (VkCommandBuffer *)malloc(cnt * sizeof(*cbs)) : NULL;
        for (uint32_t i = 0; i < cnt; i++) {
            uint64_t vk_c = 0;
            ht_remove(&sess->ht, vbr_u64(&rd), HT_CMD_BUF, &vk_c, NULL);
            cbs[i] = (VkCommandBuffer)vk_c;
        }
        if (cbs && cnt) hdev->vkFreeCommandBuffers(hdev->vk_dev, cp, cnt, cbs);
        free(cbs);
        return VK_SUCCESS;
    }

    case OP_CREATE_SWAPCHAIN:
        return handle_create_swapchain(sess, &rd, rep);

    case OP_DESTROY_SWAPCHAIN: {
        (void)vbr_u64(&rd); /* dev_id */
        void *sw_aux = NULL;
        if (ht_remove(&sess->ht, vbr_u64(&rd), HT_SWAPCHAIN, NULL, &sw_aux) && sw_aux) {
            destroy_host_swapchain(sess, (HostSwapchain *)sw_aux);
        }
        return VK_SUCCESS;
    }

    case OP_ACQUIRE_NEXT_IMAGE:
        return handle_acquire_next_image(sess, &rd, rep);

    case OP_QUEUE_PRESENT:
        worker_set_role(1);
        return handle_queue_present(sess, &rd, rep);

    default:
        return VK_ERROR_FEATURE_NOT_PRESENT;
    }
}

/* ---------- Per-Connection Worker Thread ---------- */

static void *conn_worker(void *arg) {
    int fd = (int)(intptr_t)arg;
    HostSession *sess = NULL;
    VkBridgeBuf rep;
    vbb_init(&rep);

    VkbRxBuf rx;
    if (!vkb_rx_init(&rx, VKB_RX_BUF_SIZE)) {
        close(fd);
        return NULL;
    }

    uint8_t *req_buf = NULL;
    size_t req_cap = 0;

    for (;;) {
        VkBridgeReqHdr hdr;
        if (vkb_rx_read_exact(fd, &rx, &hdr, sizeof(hdr)) < 0) break;
        if (hdr.magic != VK_BRIDGE_MAGIC || hdr.payload_len > VK_BRIDGE_MAX_PAYLOAD) break;

        const uint8_t *payload_ptr = NULL;
        if (hdr.payload_len > 0) {
            if (vkb_rx_read_payload(fd, &rx, hdr.payload_len, &req_buf, &req_cap, &payload_ptr) < 0) break;
        }

        vbb_reset(&rep);
        int in_fds[VK_BRIDGE_MAX_FDS];
        uint32_t in_nfds = 0;
        for (uint32_t i = 0; i < VK_BRIDGE_MAX_FDS; i++) in_fds[i] = -1;
        if (hdr.flags & VK_BRIDGE_FLAG_CLIENT_FDS) {
            uint32_t rdy = VK_BRIDGE_MAGIC;
            if (rx.pos != rx.len || vkb_send_all(fd, &rdy, sizeof(rdy), NULL, 0, NULL, 0) < 0) break;
            uint32_t ack = 0u;
            if (vkb_recv_exact(fd, &ack, sizeof(ack), in_fds, &in_nfds, VK_BRIDGE_MAX_FDS) < 0 ||
                ack != VK_BRIDGE_MAGIC) {
                for (uint32_t i = 0; i < in_nfds; i++) {
                    if (in_fds[i] >= 0) close(in_fds[i]);
                }
                break;
            }
        }
        int out_fds[VK_BRIDGE_MAX_FDS];
        uint32_t out_nfds = 0;
        VkResult res = VK_SUCCESS;

        if (hdr.opcode == OP_HELLO) {
            VkBridgeReader rd;
            vbr_init(&rd, payload_ptr, hdr.payload_len);
            uint32_t ver = vbr_u32(&rd);
            uint64_t sid = vbr_u64(&rd);
            uint32_t pid = vbr_u32(&rd);
            if (rd.err || ver != VK_BRIDGE_PROTO_VERSION || sid == 0) {
                res = VK_ERROR_INCOMPATIBLE_DRIVER;
            } else {
                if (sess) session_release(sess);
                sess = session_acquire(sid, pid);
                res = sess ? VK_SUCCESS : VK_ERROR_OUT_OF_HOST_MEMORY;
                vbb_put_u32(&rep, VK_BRIDGE_PROTO_VERSION);
            }
        } else if (!sess) {
            res = VK_ERROR_INITIALIZATION_FAILED;
        } else {
            res = dispatch_op(sess, hdr.opcode, payload_ptr, hdr.payload_len,
                              in_fds, in_nfds, &rep, out_fds, &out_nfds);
        }
        for (uint32_t i = 0; i < in_nfds; i++) {
            if (in_fds[i] >= 0) close(in_fds[i]);
        }

        if (!(hdr.flags & VK_BRIDGE_FLAG_NO_REPLY)) {
            VkBridgeRepHdr rh = {
                .magic = VK_BRIDGE_MAGIC,
                .result = (int32_t)res,
                .payload_len = (uint32_t)rep.len,
                .fd_count = out_nfds,
            };
            int rc = vkb_send_all(fd, &rh, sizeof(rh), rep.data, rep.len, out_fds, out_nfds);
            for (uint32_t i = 0; i < out_nfds; i++) close(out_fds[i]);
            if (rc < 0) break;
        } else {
            for (uint32_t i = 0; i < out_nfds; i++) close(out_fds[i]);
        }
    }

    vkb_rx_free(&rx);
    free(req_buf);
    vbb_free(&rep);
    close(fd);
    if (sess) session_release(sess);
    return NULL;
}

static void on_signal(int sig) {
    (void)sig;
    g_stop = 1;
}

int main(int argc, char **argv) {
    const char *sock_path = getenv(VK_BRIDGE_ENV_SOCKET);
    if (!sock_path || !sock_path[0]) sock_path = VK_BRIDGE_DEFAULT_SOCKET;

    for (int i = 1; i < argc; i++) {
        if ((strcmp(argv[i], "-s") == 0 || strcmp(argv[i], "--socket") == 0) && i + 1 < argc) {
            sock_path = argv[++i];
        } else if (strcmp(argv[i], "-v") == 0 || strcmp(argv[i], "--verbose") == 0) {
            g_verbose = true;
        }
    }
    if (getenv("LUNET_VK_BRIDGE_VERBOSE")) g_verbose = true;

    const char *cpu_mask_env = getenv("LUNET_VK_HOST_CPU_MASK");
    if (parse_cpu_hex_mask(cpu_mask_env, &g_perf_cpu_mask)) {
        g_has_perf_cpu_mask = true;
        (void)sched_setaffinity(0, sizeof(g_perf_cpu_mask), &g_perf_cpu_mask);
    }

    signal(SIGPIPE, SIG_IGN);
    signal(SIGINT, on_signal);
    signal(SIGTERM, on_signal);

    void *vklib = dlopen("/system/lib64/libvulkan.so", RTLD_NOW | RTLD_LOCAL);
    if (!vklib) vklib = dlopen("libvulkan.so.1", RTLD_NOW | RTLD_LOCAL);
    if (!vklib) {
        fprintf(stderr, "[vk-host] dlopen libvulkan failed: %s\n", dlerror());
        return 1;
    }
    g_vk_gipa = (PFN_vkGetInstanceProcAddr)dlsym(vklib, "vkGetInstanceProcAddr");
    if (!g_vk_gipa) {
        fprintf(stderr, "[vk-host] missing vkGetInstanceProcAddr\n");
        return 1;
    }

    void *alib = dlopen("libandroid.so", RTLD_NOW | RTLD_LOCAL);
    if (alib) {
        g_ahb_get_native_handle = (PFN_AHB_getNativeHandle)dlsym(alib, "AHardwareBuffer_getNativeHandle");
    }

    struct sockaddr_un addr;
    if (strlen(sock_path) >= sizeof(addr.sun_path)) {
        fprintf(stderr, "[vk-host] socket path too long: %s\n", sock_path);
        return 1;
    }
    int lfd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (lfd < 0) { perror("socket"); return 1; }

    unlink(sock_path);
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    snprintf(addr.sun_path, sizeof(addr.sun_path), "%s", sock_path);
    if (bind(lfd, (struct sockaddr *)&addr, sizeof(addr)) < 0) {
        perror("bind");
        close(lfd);
        return 1;
    }
    chmod(sock_path, 0666);
    if (listen(lfd, 64) < 0) {
        perror("listen");
        close(lfd);
        return 1;
    }

    if (!host_stall_open(&g_stalls)) perror("[vk-host] stall observer unavailable");
    fprintf(stderr, "[vk-host] listening on %s (proto=%u ahb_nh=%s cpu_mask=%s)\n",
            sock_path, VK_BRIDGE_PROTO_VERSION,
            g_ahb_get_native_handle ? "yes" : "no",
            g_has_perf_cpu_mask ? cpu_mask_env : "default");
    fflush(stderr);

    while (!g_stop) {
        struct pollfd pfd = { .fd = lfd, .events = POLLIN };
        int pr = poll(&pfd, 1, 250);
        host_stall_collect(&g_stalls, host_now_us(), false, stderr);
        if (pr <= 0) continue;
        int cfd = accept(lfd, NULL, NULL);
        if (cfd < 0) continue;
        int fl = fcntl(cfd, F_GETFD);
        if (fl >= 0) fcntl(cfd, F_SETFD, fl | FD_CLOEXEC);
        vkb_tune_socket(cfd);

        pthread_t th;
        pthread_attr_t attr;
        pthread_attr_init(&attr);
        pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
        if (pthread_create(&th, &attr, conn_worker, (void *)(intptr_t)cfd) != 0) {
            close(cfd);
        }
        pthread_attr_destroy(&attr);
    }

    flush_all_session_pipeline_caches();
    host_stall_collect(&g_stalls, host_now_us(), true, stderr);
    close(lfd);
    unlink(sock_path);
    fprintf(stderr, "[vk-host] shutdown cleanly\n");
    return 0;
}
