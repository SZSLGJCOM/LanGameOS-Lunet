/* SPDX-License-Identifier: MIT
 *
 * Clean-room client for Lunet's `lunet-hexp-swapchain-v1` zero-copy
 * SurfaceFlinger swapchain protocol (le32 length prefix + JSON + SCM_RIGHTS).
 */
#ifndef LUNET_VK_BRIDGE_HEXP_CLIENT_H
#define LUNET_VK_BRIDGE_HEXP_CLIENT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <vulkan/vulkan_core.h>

#ifdef __cplusplus
extern "C" {
#endif

#define LUNET_HEXP_MAX_BUFS   8u
#define LUNET_HEXP_MAX_PLANES 4u
#define LUNET_HEXP_MAX_MODS   8u

typedef struct {
    uint32_t buffer_id;
    uint32_t width;
    uint32_t height;
    uint32_t layers;
    uint32_t fourcc;
    uint64_t modifier;
    uint64_t alloc_size;
    uint32_t num_planes;
    uint32_t offsets[LUNET_HEXP_MAX_PLANES];
    uint32_t strides[LUNET_HEXP_MAX_PLANES];
    uint32_t sizes[LUNET_HEXP_MAX_PLANES];
    char     vk_format[64];
    uint32_t ahb_format;
    uint64_t usage;
    uint32_t header_align;
    uint64_t body_offset;
    int      dmabuf_fd;
} LunetHexpBuffer;

typedef struct {
    bool     header_align_explicit;
    bool     body_offset_explicit;
    bool     strict_import;
    bool     damage;
    bool     explicit_sync;
    bool     signaled_release;
    bool     wire_json;
    uint32_t max_buffers;
    uint64_t usage;
    uint32_t header_align_default;
    uint64_t modifiers[LUNET_HEXP_MAX_MODS];
    uint32_t n_modifiers;
    uint32_t fourccs[8];
    uint32_t n_fourccs;
} LunetHexpCaps;

typedef struct LunetHexpClient LunetHexpClient;

bool lunet_hexp_is_enabled(void);

LunetHexpClient *lunet_hexp_connect(const char *sock_path_override,
                                    const char *surface_kind);

void lunet_hexp_destroy(LunetHexpClient *c);

const LunetHexpCaps *lunet_hexp_caps(const LunetHexpClient *c);

bool lunet_hexp_request_pool(LunetHexpClient *c,
                             uint32_t width, uint32_t height,
                             const char *fourcc_str,
                             const char *vk_format_str,
                             uint64_t usage,
                             uint32_t count,
                             const uint64_t *modifiers, uint32_t n_modifiers,
                             const char *surface_kind,
                             bool has_x_window, uint32_t x_window);

uint32_t lunet_hexp_buffer_count(const LunetHexpClient *c);
const LunetHexpBuffer *lunet_hexp_buffer_at(const LunetHexpClient *c, uint32_t idx);

/*
 * Returns:
 *   0  = acquired (`*out_buffer_id`, `*out_acquire_fd` >= 0 or -1)
 *   1  = timeout
 *   2  = swapchain out of date (resize or handover)
 *  -1  = fatal I/O / protocol error
 */
int lunet_hexp_wait_acquire(LunetHexpClient *c, uint64_t timeout_ns,
                            uint32_t *out_buffer_id, int *out_acquire_fd);

/* Both stages share the absolute CLOCK_MONOTONIC deadline. The fence call
 * takes fd ownership and parks it with id on timeout for the next acquire. */
int lunet_hexp_wait_acquire_until(LunetHexpClient *c, uint64_t deadline,
                                  uint32_t *id, int *fd);
int lunet_hexp_wait_fence_until(LunetHexpClient *c, uint32_t id, int fd, uint64_t deadline);

typedef enum {
    LUNET_HEXP_DIRECT,
    LUNET_HEXP_BLIT_FORMAT_MISMATCH,
    LUNET_HEXP_BLIT_RENDER_IMPORT_FAILED,
} LunetHexpCopy;

/* A fatal result retires the socket and wakes any acquire waiting for this pool. */
VkResult lunet_hexp_fail(LunetHexpClient *c, uint32_t buffer_id, const char *operation, VkResult result);
VkResult lunet_hexp_present_fence(LunetHexpClient *c, uint32_t buffer_id, VkDevice device,
                                  VkFence fence, PFN_vkGetFenceFdKHR get_fd, LunetHexpCopy copy);

bool lunet_hexp_poll_resize(LunetHexpClient *c, uint32_t *out_w, uint32_t *out_h);

#ifdef __cplusplus
}
#endif

#endif /* LUNET_VK_BRIDGE_HEXP_CLIENT_H */
