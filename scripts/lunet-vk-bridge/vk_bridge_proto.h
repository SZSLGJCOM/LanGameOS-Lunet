/* SPDX-License-Identifier: MIT
 *
 * Lunet Zero-Copy Vendor-Vulkan Bridge wire protocol & binary stream helpers.
 * Shared between guest glibc ICD (`vk_bridge_client.c`) and Android Bionic
 * Vendor-Vulkan host (`vk_bridge_host.c`).
 */
#ifndef LUNET_VK_BRIDGE_PROTO_H
#define LUNET_VK_BRIDGE_PROTO_H

#include <errno.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <unistd.h>

#ifdef __cplusplus
extern "C" {
#endif

#define VK_BRIDGE_MAGIC          0x4B564E4Cu /* 'LNVK' */
#define VK_BRIDGE_PROTO_VERSION  2u
#define VK_BRIDGE_DEFAULT_SOCKET "/run/lunet/vk-bridge.sock"
#define VK_BRIDGE_ENV_SOCKET     "LUNET_VK_BRIDGE_SOCKET"
#define VK_BRIDGE_MAX_FDS        8u
#define VK_BRIDGE_MAX_PAYLOAD    (64u * 1024u * 1024u) /* 64 MiB safety cap */

/* Request flags */
#define VK_BRIDGE_FLAG_NO_REPLY   (1u << 0)
#define VK_BRIDGE_FLAG_CLIENT_FDS (1u << 1) /* Sync RPC followed by READY ack + SCM_RIGHTS FDs */

/* Memory allocation backing kinds returned by OP_ALLOCATE_MEMORY */
#define VK_BRIDGE_MEM_OPAQUE       0u /* GPU-only / non-host-visible */
#define VK_BRIDGE_MEM_DMABUF       1u /* Zero-copy AHB FORMAT_BLOB dma-buf FD */
#define VK_BRIDGE_MEM_SHADOW_MEMFD 2u /* memfd shadow fallback */

typedef struct {
    uint32_t magic;
    uint32_t opcode;
    uint32_t payload_len;
    uint32_t flags;
} VkBridgeReqHdr;

typedef struct {
    uint32_t magic;
    int32_t  result;      /* VkResult */
    uint32_t payload_len;
    uint32_t fd_count;
} VkBridgeRepHdr;

typedef enum {
    OP_HELLO = 1,
    OP_PING  = 2,

    /* Instance & PhysicalDevice */
    OP_ENUMERATE_INSTANCE_VERSION    = 10,
    OP_ENUMERATE_INSTANCE_EXTENSIONS = 11,
    OP_CREATE_INSTANCE               = 12,
    OP_DESTROY_INSTANCE              = 13,
    OP_ENUMERATE_PHYSICAL_DEVICES    = 14,
    OP_GET_PHYSDEV_PROPS             = 15,
    OP_GET_PHYSDEV_PROPS2            = 16,
    OP_GET_PHYSDEV_FEATURES          = 17,
    OP_GET_PHYSDEV_FEATURES2         = 18,
    OP_GET_PHYSDEV_FORMAT_PROPS      = 19,
    OP_GET_PHYSDEV_IMAGE_FORMAT_PROPS = 20,
    OP_GET_PHYSDEV_QUEUE_FAMILIES    = 21,
    OP_GET_PHYSDEV_MEMORY_PROPS      = 22,
    OP_ENUMERATE_DEVICE_EXTENSIONS   = 23,
    OP_GET_PHYSDEV_SPARSE_IMAGE_PROPS = 24,
    OP_GET_PHYSDEV_EXTERNAL_BUF_PROPS = 25,
    OP_GET_PHYSDEV_EXTERNAL_SEM_PROPS = 26,
    OP_GET_PHYSDEV_EXTERNAL_FENCE_PROPS = 27,

    /* Device, Queue, Sync */
    OP_CREATE_DEVICE                 = 40,
    OP_DESTROY_DEVICE                = 41,
    OP_GET_DEVICE_QUEUE              = 42,
    OP_QUEUE_SUBMIT                  = 43,
    OP_QUEUE_WAIT_IDLE               = 44,
    OP_DEVICE_WAIT_IDLE              = 45,
    OP_CREATE_FENCE                  = 46,
    OP_DESTROY_FENCE                 = 47,
    OP_RESET_FENCES                  = 48,
    OP_GET_FENCE_STATUS              = 49,
    OP_WAIT_FOR_FENCES               = 50,
    OP_CREATE_SEMAPHORE              = 51,
    OP_DESTROY_SEMAPHORE             = 52,
    OP_GET_SEMAPHORE_COUNTER_VALUE   = 53,
    OP_WAIT_SEMAPHORES               = 54,
    OP_SIGNAL_SEMAPHORE              = 55,
    OP_CREATE_EVENT                  = 56,
    OP_DESTROY_EVENT                 = 57,
    OP_GET_EVENT_STATUS              = 58,
    OP_SET_EVENT                     = 59,
    OP_RESET_EVENT                   = 60,

    /* Memory & Resources */
    OP_ALLOCATE_MEMORY               = 70,
    OP_FREE_MEMORY                   = 71,
    OP_FLUSH_SHADOW_MEMORY           = 72,
    OP_INVALIDATE_SHADOW_MEMORY      = 73,
    OP_GET_DEVICE_MEMORY_COMMITMENT  = 74,
    OP_CREATE_BUFFER                 = 75,
    OP_DESTROY_BUFFER                = 76,
    OP_GET_BUFFER_MEMORY_REQS        = 77,
    OP_BIND_BUFFER_MEMORY            = 78,
    OP_GET_BUFFER_DEVICE_ADDRESS     = 79,
    OP_CREATE_BUFFER_VIEW            = 80,
    OP_DESTROY_BUFFER_VIEW           = 81,
    OP_CREATE_IMAGE                  = 82,
    OP_DESTROY_IMAGE                 = 83,
    OP_GET_IMAGE_MEMORY_REQS         = 84,
    OP_GET_IMAGE_SUBRESOURCE_LAYOUT  = 85,
    OP_BIND_IMAGE_MEMORY             = 86,
    OP_CREATE_IMAGE_VIEW             = 87,
    OP_DESTROY_IMAGE_VIEW            = 88,
    OP_CREATE_SAMPLER                = 89,
    OP_DESTROY_SAMPLER               = 90,
    OP_GET_MEMORY_FD                 = 91,

    /* Pipelines, Descriptors, RenderPass, Queries */
    OP_CREATE_SHADER_MODULE          = 100,
    OP_DESTROY_SHADER_MODULE         = 101,
    OP_CREATE_PIPELINE_CACHE         = 102,
    OP_DESTROY_PIPELINE_CACHE        = 103,
    OP_GET_PIPELINE_CACHE_DATA       = 104,
    OP_MERGE_PIPELINE_CACHES         = 105,
    OP_CREATE_PIPELINE_LAYOUT        = 106,
    OP_DESTROY_PIPELINE_LAYOUT       = 107,
    OP_CREATE_GRAPHICS_PIPELINES     = 108,
    OP_CREATE_COMPUTE_PIPELINES      = 109,
    OP_DESTROY_PIPELINE              = 110,
    OP_CREATE_DESCRIPTOR_SET_LAYOUT  = 111,
    OP_DESTROY_DESCRIPTOR_SET_LAYOUT = 112,
    OP_GET_DESC_SET_LAYOUT_SUPPORT   = 113,
    OP_CREATE_DESCRIPTOR_POOL        = 114,
    OP_DESTROY_DESCRIPTOR_POOL       = 115,
    OP_RESET_DESCRIPTOR_POOL         = 116,
    OP_ALLOCATE_DESCRIPTOR_SETS      = 117,
    OP_FREE_DESCRIPTOR_SETS          = 118,
    OP_UPDATE_DESCRIPTOR_SETS        = 119,
    OP_CREATE_RENDER_PASS            = 120,
    OP_CREATE_RENDER_PASS2           = 121,
    OP_DESTROY_RENDER_PASS           = 122,
    OP_CREATE_FRAMEBUFFER            = 123,
    OP_DESTROY_FRAMEBUFFER           = 124,
    OP_CREATE_QUERY_POOL             = 125,
    OP_DESTROY_QUERY_POOL            = 126,
    OP_GET_QUERY_POOL_RESULTS        = 127,
    OP_RESET_QUERY_POOL              = 128,

    /* Command Pool & Command Buffers */
    OP_CREATE_COMMAND_POOL           = 140,
    OP_DESTROY_COMMAND_POOL          = 141,
    OP_RESET_COMMAND_POOL            = 142,
    OP_TRIM_COMMAND_POOL             = 143,
    OP_ALLOCATE_COMMAND_BUFFERS      = 144,
    OP_FREE_COMMAND_BUFFERS          = 145,
    OP_UPLOAD_COMMAND_BUFFER         = 146,

    /* WSI Swapchain (lunet-hexp + headless fallback) */
    OP_CREATE_SWAPCHAIN              = 160,
    OP_DESTROY_SWAPCHAIN             = 161,
    OP_ACQUIRE_NEXT_IMAGE            = 162,
    OP_QUEUE_PRESENT                 = 163,
} VkBridgeOpcode;

/* Compact binary command stream opcodes recorded locally on guest */
typedef enum {
    CMD_END = 0,
    CMD_BIND_PIPELINE = 1,
    CMD_SET_VIEWPORT = 2,
    CMD_SET_SCISSOR = 3,
    CMD_SET_LINE_WIDTH = 4,
    CMD_SET_DEPTH_BIAS = 5,
    CMD_SET_BLEND_CONSTANTS = 6,
    CMD_SET_DEPTH_BOUNDS = 7,
    CMD_SET_STENCIL_COMPARE_MASK = 8,
    CMD_SET_STENCIL_WRITE_MASK = 9,
    CMD_SET_STENCIL_REFERENCE = 10,
    CMD_BIND_DESCRIPTOR_SETS = 11,
    CMD_BIND_INDEX_BUFFER = 12,
    CMD_BIND_VERTEX_BUFFERS = 13,
    CMD_DRAW = 14,
    CMD_DRAW_INDEXED = 15,
    CMD_DRAW_INDIRECT = 16,
    CMD_DRAW_INDEXED_INDIRECT = 17,
    CMD_DRAW_INDIRECT_COUNT = 18,
    CMD_DRAW_INDEXED_INDIRECT_COUNT = 19,
    CMD_DISPATCH = 20,
    CMD_DISPATCH_INDIRECT = 21,
    CMD_COPY_BUFFER = 22,
    CMD_COPY_IMAGE = 23,
    CMD_BLIT_IMAGE = 24,
    CMD_COPY_BUFFER_TO_IMAGE = 25,
    CMD_COPY_IMAGE_TO_BUFFER = 26,
    CMD_UPDATE_BUFFER = 27,
    CMD_FILL_BUFFER = 28,
    CMD_CLEAR_COLOR_IMAGE = 29,
    CMD_CLEAR_DEPTH_STENCIL_IMAGE = 30,
    CMD_CLEAR_ATTACHMENTS = 31,
    CMD_RESOLVE_IMAGE = 32,
    CMD_SET_EVENT = 33,
    CMD_RESET_EVENT = 34,
    CMD_WAIT_EVENTS = 35,
    CMD_PIPELINE_BARRIER = 36,
    CMD_BEGIN_QUERY = 37,
    CMD_END_QUERY = 38,
    CMD_RESET_QUERY_POOL = 39,
    CMD_WRITE_TIMESTAMP = 40,
    CMD_COPY_QUERY_POOL_RESULTS = 41,
    CMD_PUSH_CONSTANTS = 42,
    CMD_BEGIN_RENDER_PASS = 43,
    CMD_BEGIN_RENDER_PASS2 = 44,
    CMD_NEXT_SUBPASS = 45,
    CMD_NEXT_SUBPASS2 = 46,
    CMD_END_RENDER_PASS = 47,
    CMD_END_RENDER_PASS2 = 48,
    CMD_EXECUTE_COMMANDS = 49,
    /* VK_EXT_transform_feedback */
    CMD_BIND_TF_BUFFERS = 50,
    CMD_BEGIN_TF = 51,
    CMD_END_TF = 52,
    CMD_BEGIN_QUERY_INDEXED = 53,
    CMD_END_QUERY_INDEXED = 54,
    CMD_DRAW_INDIRECT_BYTE_COUNT = 55,
} VkBridgeCmdOp;

/* ---------- Growable binary writer ---------- */

typedef struct {
    uint8_t *data;
    size_t   len;
    size_t   cap;
    bool     oom;
} VkBridgeBuf;

static inline void vbb_init(VkBridgeBuf *b) {
    b->data = NULL;
    b->len = 0;
    b->cap = 0;
    b->oom = false;
}

static inline void vbb_reset(VkBridgeBuf *b) {
    b->len = 0;
    b->oom = false;
}

static inline void vbb_free(VkBridgeBuf *b) {
    free(b->data);
    b->data = NULL;
    b->len = 0;
    b->cap = 0;
    b->oom = false;
}

static inline bool vbb_reserve(VkBridgeBuf *b, size_t extra) {
    if (b->oom) return false;
    if (extra > SIZE_MAX - b->len) { b->oom = true; return false; }
    size_t need = b->len + extra;
    if (need <= b->cap) return true;
    size_t ncap = b->cap ? b->cap : 1024;
    while (ncap < need) {
        if (ncap > SIZE_MAX / 2) { ncap = need; break; }
        ncap *= 2;
    }
    uint8_t *p = (uint8_t *)realloc(b->data, ncap);
    if (!p) { b->oom = true; return false; }
    b->data = p;
    b->cap = ncap;
    return true;
}

static inline void vbb_put_bytes(VkBridgeBuf *b, const void *src, size_t n) {
    if (n == 0) return;
    if (!vbb_reserve(b, n)) return;
    memcpy(b->data + b->len, src, n);
    b->len += n;
}

static inline void vbb_put_u8(VkBridgeBuf *b, uint8_t v)   { vbb_put_bytes(b, &v, 1); }
static inline void vbb_put_u32(VkBridgeBuf *b, uint32_t v) { vbb_put_bytes(b, &v, 4); }
static inline void vbb_put_i32(VkBridgeBuf *b, int32_t v)  { vbb_put_bytes(b, &v, 4); }
static inline void vbb_put_u64(VkBridgeBuf *b, uint64_t v) { vbb_put_bytes(b, &v, 8); }
static inline void vbb_put_f32(VkBridgeBuf *b, float v)    { vbb_put_bytes(b, &v, 4); }

static inline void vbb_put_str(VkBridgeBuf *b, const char *s) {
    if (!s) {
        vbb_put_u32(b, 0xFFFFFFFFu);
        return;
    }
    uint32_t n = (uint32_t)strlen(s);
    vbb_put_u32(b, n);
    if (n) vbb_put_bytes(b, s, n);
}

/* ---------- Bounds-checked binary reader ---------- */

typedef struct {
    const uint8_t *data;
    size_t         len;
    size_t         pos;
    bool           err;
} VkBridgeReader;

static inline void vbr_init(VkBridgeReader *r, const void *data, size_t len) {
    r->data = (const uint8_t *)data;
    r->len = len;
    r->pos = 0;
    r->err = false;
}

static inline bool vbr_get_bytes(VkBridgeReader *r, void *dst, size_t n) {
    if (r->err || n > r->len - r->pos) { r->err = true; return false; }
    if (n) memcpy(dst, r->data + r->pos, n);
    r->pos += n;
    return true;
}

static inline const void *vbr_get_ptr(VkBridgeReader *r, size_t n) {
    if (r->err || n > r->len - r->pos) { r->err = true; return NULL; }
    const void *p = r->data + r->pos;
    r->pos += n;
    return p;
}

static inline uint8_t vbr_u8(VkBridgeReader *r) {
    uint8_t v = 0; vbr_get_bytes(r, &v, 1); return v;
}
static inline uint32_t vbr_u32(VkBridgeReader *r) {
    uint32_t v = 0; vbr_get_bytes(r, &v, 4); return v;
}
static inline int32_t vbr_i32(VkBridgeReader *r) {
    int32_t v = 0; vbr_get_bytes(r, &v, 4); return v;
}
static inline uint64_t vbr_u64(VkBridgeReader *r) {
    uint64_t v = 0; vbr_get_bytes(r, &v, 8); return v;
}
static inline float vbr_f32(VkBridgeReader *r) {
    float v = 0.0f; vbr_get_bytes(r, &v, 4); return v;
}

/* Reads string into caller buffer; returns NULL if wire string was NULL sentinel. */
static inline const char *vbr_str_copy(VkBridgeReader *r, char *buf, size_t bufsz) {
    uint32_t n = vbr_u32(r);
    if (r->err) return NULL;
    if (n == 0xFFFFFFFFu) return NULL;
    const void *p = vbr_get_ptr(r, n);
    if (!p && n > 0) return NULL;
    if (buf && bufsz > 0) {
        size_t c = n < bufsz - 1 ? n : bufsz - 1;
        if (c) memcpy(buf, p, c);
        buf[c] = '\0';
        return buf;
    }
    return NULL;
}

static inline char *vbr_str_dup(VkBridgeReader *r) {
    uint32_t n = vbr_u32(r);
    if (r->err || n == 0xFFFFFFFFu) return NULL;
    if (n > 65536u) { r->err = true; return NULL; }
    const void *p = vbr_get_ptr(r, n);
    if (!p && n > 0) return NULL;
    char *s = (char *)malloc((size_t)n + 1u);
    if (!s) { r->err = true; return NULL; }
    if (n) memcpy(s, p, n);
    s[n] = '\0';
    return s;
}

/* ---------- Socket framed transport with SCM_RIGHTS ---------- */

static inline int vkb_send_all(int fd, const void *hdr, size_t hdr_len,
                               const void *payload, size_t payload_len,
                               const int *fds, uint32_t nfds) {
    struct iovec iov[2];
    int iovcnt = 1;
    iov[0].iov_base = (void *)hdr;
    iov[0].iov_len = hdr_len;
    if (payload && payload_len > 0) {
        iov[1].iov_base = (void *)payload;
        iov[1].iov_len = payload_len;
        iovcnt = 2;
    }

    char cbuf[CMSG_SPACE(sizeof(int) * VK_BRIDGE_MAX_FDS)];
    bool first = true;
    int idx = 0;

    while (idx < iovcnt) {
        struct msghdr mh;
        memset(&mh, 0, sizeof(mh));
        mh.msg_iov = &iov[idx];
        mh.msg_iovlen = (size_t)(iovcnt - idx);
        if (first && fds && nfds > 0) {
            uint32_t use = nfds <= VK_BRIDGE_MAX_FDS ? nfds : VK_BRIDGE_MAX_FDS;
            memset(cbuf, 0, sizeof(cbuf));
            mh.msg_control = cbuf;
            mh.msg_controllen = CMSG_SPACE(sizeof(int) * use);
            struct cmsghdr *cm = CMSG_FIRSTHDR(&mh);
            cm->cmsg_level = SOL_SOCKET;
            cm->cmsg_type = SCM_RIGHTS;
            cm->cmsg_len = CMSG_LEN(sizeof(int) * use);
            memcpy(CMSG_DATA(cm), fds, sizeof(int) * use);
        }
        ssize_t n;
        do {
            n = sendmsg(fd, &mh, MSG_NOSIGNAL);
        } while (n < 0 && errno == EINTR);
        if (n <= 0) return -1;
        first = false;
        size_t rem = (size_t)n;
        while (idx < iovcnt && rem > 0) {
            if (rem >= iov[idx].iov_len) {
                rem -= iov[idx].iov_len;
                idx++;
            } else {
                iov[idx].iov_base = (uint8_t *)iov[idx].iov_base + rem;
                iov[idx].iov_len -= rem;
                rem = 0;
            }
        }
    }
    return 0;
}

static inline int vkb_recv_exact(int fd, void *buf, size_t len,
                                 int *out_fds, uint32_t *out_nfds, uint32_t max_fds) {
    uint8_t *dst = (uint8_t *)buf;
    size_t got = 0;
    if (out_nfds) *out_nfds = 0;

    while (got < len) {
        struct iovec iov;
        iov.iov_base = dst + got;
        iov.iov_len = len - got;
        struct msghdr mh;
        char cbuf[CMSG_SPACE(sizeof(int) * VK_BRIDGE_MAX_FDS)];
        memset(&mh, 0, sizeof(mh));
        mh.msg_iov = &iov;
        mh.msg_iovlen = 1;
        mh.msg_control = cbuf;
        mh.msg_controllen = sizeof(cbuf);

        int flags = 0;
#ifdef MSG_CMSG_CLOEXEC
        flags |= MSG_CMSG_CLOEXEC;
#endif
        ssize_t n;
        do {
            n = recvmsg(fd, &mh, flags);
        } while (n < 0 && errno == EINTR);
        if (n <= 0) {
            if (out_fds && out_nfds) {
                for (uint32_t i = 0; i < *out_nfds; i++) {
                    if (out_fds[i] >= 0) close(out_fds[i]);
                }
                *out_nfds = 0;
            }
            return -1;
        }
        for (struct cmsghdr *cm = CMSG_FIRSTHDR(&mh); cm; cm = CMSG_NXTHDR(&mh, cm)) {
            if (cm->cmsg_level == SOL_SOCKET && cm->cmsg_type == SCM_RIGHTS) {
                uint32_t nfd = (uint32_t)((cm->cmsg_len - CMSG_LEN(0)) / sizeof(int));
                int *p = (int *)CMSG_DATA(cm);
                for (uint32_t i = 0; i < nfd; i++) {
                    if (out_fds && out_nfds && *out_nfds < max_fds) {
                        out_fds[(*out_nfds)++] = p[i];
                    } else if (p[i] >= 0) {
                        close(p[i]);
                    }
                }
            }
        }
        got += (size_t)n;
    }
    return 0;
}

/* ---------- Buffered stream receiver (no SCM_RIGHTS; coalesces pipelined RPCs) ---------- */

#define VKB_RX_BUF_SIZE (64u * 1024u)

typedef struct {
    uint8_t *buf;
    size_t   cap;
    size_t   pos;
    size_t   len;
} VkbRxBuf;

static inline bool vkb_rx_init(VkbRxBuf *rx, size_t cap) {
    if (cap < 4096u) cap = VKB_RX_BUF_SIZE;
    rx->buf = (uint8_t *)malloc(cap);
    rx->cap = rx->buf ? cap : 0u;
    rx->pos = 0u;
    rx->len = 0u;
    return rx->buf != NULL;
}

static inline void vkb_rx_free(VkbRxBuf *rx) {
    free(rx->buf);
    rx->buf = NULL;
    rx->cap = 0u;
    rx->pos = 0u;
    rx->len = 0u;
}

static inline int vkb_rx_read_exact(int fd, VkbRxBuf *rx, void *dst, size_t need) {
    uint8_t *out = (uint8_t *)dst;
    size_t got = 0u;
    while (got < need) {
        size_t avail = rx->len - rx->pos;
        if (avail > 0u) {
            size_t take = need - got;
            if (take > avail) take = avail;
            memcpy(out + got, rx->buf + rx->pos, take);
            rx->pos += take;
            got += take;
            if (rx->pos == rx->len) {
                rx->pos = 0u;
                rx->len = 0u;
            }
            continue;
        }
        /* Large tail read directly into destination without intermediate copy */
        if (need - got >= rx->cap / 2u) {
            ssize_t n;
            do {
                n = recv(fd, out + got, need - got, 0);
            } while (n < 0 && errno == EINTR);
            if (n <= 0) return -1;
            got += (size_t)n;
            continue;
        }
        ssize_t n;
        do {
            n = recv(fd, rx->buf, rx->cap, 0);
        } while (n < 0 && errno == EINTR);
        if (n <= 0) return -1;
        rx->pos = 0u;
        rx->len = (size_t)n;
    }
    return 0;
}

/* Zero-copy view into rx->buf when payload fits; otherwise fills caller's *fallback_buf. */
static inline int vkb_rx_read_payload(int fd, VkbRxBuf *rx, size_t need,
                                      uint8_t **fallback_buf, size_t *fallback_cap,
                                      const uint8_t **out_ptr) {
    if (need == 0u) {
        *out_ptr = NULL;
        return 0;
    }
    if (need <= rx->cap) {
        size_t avail = rx->len - rx->pos;
        if (avail >= need) {
            *out_ptr = rx->buf + rx->pos;
            rx->pos += need;
            if (rx->pos == rx->len) {
                rx->pos = 0u;
                rx->len = 0u;
            }
            return 0;
        }
        /* Compact remaining tail to front and fill until >= need */
        if (avail > 0u && rx->pos > 0u) {
            memmove(rx->buf, rx->buf + rx->pos, avail);
        }
        rx->pos = 0u;
        rx->len = avail;
        while (rx->len < need) {
            ssize_t n;
            do {
                n = recv(fd, rx->buf + rx->len, rx->cap - rx->len, 0);
            } while (n < 0 && errno == EINTR);
            if (n <= 0) return -1;
            rx->len += (size_t)n;
        }
        *out_ptr = rx->buf;
        rx->pos = need;
        if (rx->pos == rx->len) {
            rx->pos = 0u;
            rx->len = 0u;
        }
        return 0;
    }
    if (need > *fallback_cap) {
        size_t nc = need < 4096u ? 4096u : need;
        uint8_t *nb = (uint8_t *)realloc(*fallback_buf, nc);
        if (!nb) return -1;
        *fallback_buf = nb;
        *fallback_cap = nc;
    }
    if (vkb_rx_read_exact(fd, rx, *fallback_buf, need) < 0) return -1;
    *out_ptr = *fallback_buf;
    return 0;
}

/* Consumes the caller's temporary vector in place on short writes. */
static inline int vkb_send_iov(int fd, struct iovec *iov, size_t iovcnt) {
    size_t idx = 0;
    while (idx < iovcnt) {
        struct msghdr mh;
        memset(&mh, 0, sizeof(mh));
        mh.msg_iov = &iov[idx];
        mh.msg_iovlen = (size_t)(iovcnt - idx);
        ssize_t n;
        do {
            n = sendmsg(fd, &mh, MSG_NOSIGNAL);
        } while (n < 0 && errno == EINTR);
        if (n <= 0) return -1;
        size_t rem = (size_t)n;
        while (idx < iovcnt && rem > 0u) {
            if (rem >= iov[idx].iov_len) {
                rem -= iov[idx].iov_len;
                idx++;
            } else {
                iov[idx].iov_base = (uint8_t *)iov[idx].iov_base + rem;
                iov[idx].iov_len -= rem;
                rem = 0u;
            }
        }
    }
    return 0;
}

/* ---------- Buffered TX coalescer (packs NO_REPLY ops + submit/present into 1 sendmsg) ---------- */

#define VKB_TX_BUF_SIZE   (64u * 1024u)
#define VKB_TX_HIGH_WATER (48u * 1024u)

typedef struct {
    uint8_t *buf;
    size_t   cap;
    size_t   len;
} VkbTxBuf;

static inline bool vkb_tx_init(VkbTxBuf *tx, size_t cap) {
    if (cap < 4096u) cap = VKB_TX_BUF_SIZE;
    tx->buf = (uint8_t *)malloc(cap);
    tx->cap = tx->buf ? cap : 0u;
    tx->len = 0u;
    return tx->buf != NULL;
}

static inline void vkb_tx_free(VkbTxBuf *tx) {
    free(tx->buf);
    tx->buf = NULL;
    tx->cap = 0u;
    tx->len = 0u;
}

static inline int vkb_tx_flush(int fd, VkbTxBuf *tx) {
    if (!tx || tx->len == 0u) return 0;
    int rc = vkb_send_all(fd, tx->buf, tx->len, NULL, 0u, NULL, 0u);
    tx->len = 0u;
    return rc;
}

static inline int vkb_tx_enqueue(int fd, VkbTxBuf *tx,
                                 const VkBridgeReqHdr *hdr,
                                 const void *payload, size_t payload_len,
                                 bool flush_now) {
    size_t pkt_len = sizeof(*hdr) + payload_len;
    if (tx && tx->buf && !flush_now && pkt_len <= tx->cap) {
        if (tx->len + pkt_len > tx->cap) {
            if (vkb_tx_flush(fd, tx) < 0) return -1;
        }
        memcpy(tx->buf + tx->len, hdr, sizeof(*hdr));
        tx->len += sizeof(*hdr);
        if (payload && payload_len > 0u) {
            memcpy(tx->buf + tx->len, payload, payload_len);
            tx->len += payload_len;
        }
        if (tx->len >= VKB_TX_HIGH_WATER) {
            return vkb_tx_flush(fd, tx);
        }
        return 0;
    }
    if (tx && tx->len > 0u) {
        struct iovec iov[] = {
            { tx->buf, tx->len }, { (void *)hdr, sizeof(*hdr) }, { (void *)payload, payload_len },
        };
        tx->len = 0u;
        return vkb_send_iov(fd, iov, payload_len ? 3u : 2u);
    }
    return vkb_send_all(fd, hdr, sizeof(*hdr), payload, payload_len, NULL, 0u);
}

static inline void vkb_tune_socket(int fd) {
    int buf_sz = 1024 * 1024;
    (void)setsockopt(fd, SOL_SOCKET, SO_SNDBUF, &buf_sz, sizeof(buf_sz));
    (void)setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &buf_sz, sizeof(buf_sz));
}

#ifdef __cplusplus
}
#endif

#endif /* LUNET_VK_BRIDGE_PROTO_H */
