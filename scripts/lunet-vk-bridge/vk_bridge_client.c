/* SPDX-License-Identifier: MIT
 *
 * Lunet Zero-Copy Vendor-Vulkan Bridge — Guest glibc AArch64 Vulkan 1.1+ ICD
 * (`liblunet-vk-bridge.so`).
 *
 * Architecture:
 *  - Per-thread AF_UNIX socket (`__thread int tls_sock`) so DXVK worker threads
 *    (shader compilers, descriptor updates, fence waits) run with zero lock
 *    contention and zero deadlocks.
 *  - Dedicated FIFO socket per VkQueue so non-fenced vkQueueSubmit calls are
 *    safely pipelined (fire-and-forget) while preserving strict queue ordering.
 *  - Zero-syscall command buffer recording: vkReset/Begin/vkCmd* /End write
 *    compact binary opcodes locally and ship once inside OP_QUEUE_SUBMIT.
 *  - Zero-copy vkMapMemory via AHB FORMAT_BLOB dma-buf FD (with automatic
 *    shadow memfd fallback).
 *  - Full WSI (Wayland, XCB, Xlib) backed by host `lunet-hexp-swapchain-v1`
 *    (with headless offscreen fallback).
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <linux/dma-buf.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

/* Forward declarations so we do not require X11/Wayland dev packages or libs */
struct wl_display;
struct wl_surface;
typedef struct xcb_connection_t xcb_connection_t;
typedef uint32_t xcb_window_t;
typedef uint32_t xcb_visualid_t;
typedef struct _XDisplay Display;
typedef unsigned long Window;
typedef unsigned long VisualID;

#define VK_USE_PLATFORM_WAYLAND_KHR
#define VK_USE_PLATFORM_XCB_KHR
#define VK_USE_PLATFORM_XLIB_KHR
#define VK_NO_PROTOTYPES
#include <vulkan/vulkan_core.h>
#include <vulkan/vulkan_wayland.h>
#include <vulkan/vulkan_xcb.h>
#include <vulkan/vulkan_xlib.h>
#include <vulkan/vk_icd.h>

#include "vk_bridge_proto.h"

_Static_assert(sizeof(VkBaseOutStructure) == 16, "Expected 16-byte VkBaseOutStructure on AArch64");

#define EXPORT __attribute__((visibility("default")))

/* ---------- Connection & Session Management ---------- */

static pthread_once_t g_init_once = PTHREAD_ONCE_INIT;
static pthread_key_t  g_tls_sock_key;
static pthread_key_t  g_tls_desc_key;
static uint64_t       g_session_id = 0;

static pthread_mutex_t g_anchor_lock = PTHREAD_MUTEX_INITIALIZER;
static int             g_anchor_sock = -1;
static uint32_t        g_live_instances = 0;

typedef struct BridgePhysDev BridgePhysDev;
typedef struct BridgeDevice BridgeDevice;
typedef struct BridgeQueue BridgeQueue;
typedef struct BridgeFence BridgeFence;
typedef struct BridgeMemory BridgeMemory;
typedef struct BridgeCommandPool BridgeCommandPool;
typedef struct BridgeCommandBuffer BridgeCommandBuffer;

static __thread int      tls_sock = -1;
static __thread uint32_t tls_recording_depth = 0;
static __thread BridgeCommandBuffer *tls_active_cb = NULL;

typedef struct {
    VkBridgeBuf   buf;
    BridgeDevice *dev;
    uint64_t      dev_host_id;
    uint32_t      write_count;
} TlsDescBatch;

static __thread TlsDescBatch *tls_desc = NULL;

static VkResult bridge_dev_send_noreply(BridgeDevice *dev, uint32_t opcode, const VkBridgeBuf *req);
static void flush_all_queues(BridgeDevice *dev);
static void flush_cb_desc_updates(BridgeCommandBuffer *cb);

static const char *bridge_socket_path(void) {
    const char *p = getenv(VK_BRIDGE_ENV_SOCKET);
    return (p && p[0]) ? p : VK_BRIDGE_DEFAULT_SOCKET;
}

static void tls_sock_dtor(void *val) {
    int fd = (int)(intptr_t)val - 1;
    if (fd >= 0) close(fd);
}

static void tls_desc_dtor(void *val) {
    TlsDescBatch *b = (TlsDescBatch *)val;
    if (b) {
        vbb_free(&b->buf);
        free(b);
    }
}

static void bridge_init_once(void) {
    pthread_key_create(&g_tls_sock_key, tls_sock_dtor);
    pthread_key_create(&g_tls_desc_key, tls_desc_dtor);
    struct timespec ts = {0};
    clock_gettime(CLOCK_MONOTONIC, &ts);
    g_session_id = ((uint64_t)(uint32_t)getpid() << 32) ^
                   ((uint64_t)ts.tv_sec << 20) ^ (uint64_t)ts.tv_nsec ^
                   (uint64_t)(uintptr_t)&g_session_id;
    if (g_session_id == 0) g_session_id = 1;
}

static int bridge_connect_raw(void) {
    pthread_once(&g_init_once, bridge_init_once);
    const char *path = bridge_socket_path();
    struct sockaddr_un addr;
    if (!path || strlen(path) >= sizeof(addr.sun_path)) return -1;

    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    int fl = fcntl(fd, F_GETFD);
    if (fl >= 0) fcntl(fd, F_SETFD, fl | FD_CLOEXEC);

    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    snprintf(addr.sun_path, sizeof(addr.sun_path), "%s", path);
    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) < 0) {
        close(fd);
        return -1;
    }
    vkb_tune_socket(fd);

    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u32(&req, VK_BRIDGE_PROTO_VERSION);
    vbb_put_u64(&req, g_session_id);
    vbb_put_u32(&req, (uint32_t)getpid());

    VkBridgeReqHdr hdr = {
        .magic = VK_BRIDGE_MAGIC,
        .opcode = OP_HELLO,
        .payload_len = (uint32_t)req.len,
        .flags = 0,
    };
    int rc = vkb_send_all(fd, &hdr, sizeof(hdr), req.data, req.len, NULL, 0);
    vbb_free(&req);
    if (rc < 0) { close(fd); return -1; }

    VkBridgeRepHdr rep;
    if (vkb_recv_exact(fd, &rep, sizeof(rep), NULL, NULL, 0) < 0 ||
        rep.magic != VK_BRIDGE_MAGIC || rep.result != VK_SUCCESS) {
        close(fd);
        return -1;
    }
    if (rep.payload_len > 0) {
        uint8_t *tmp = (uint8_t *)malloc(rep.payload_len);
        if (!tmp || vkb_recv_exact(fd, tmp, rep.payload_len, NULL, NULL, 0) < 0) {
            free(tmp);
            close(fd);
            return -1;
        }
        free(tmp);
    }
    return fd;
}

static int bridge_get_tls_sock(void) {
    if (tls_sock >= 0) return tls_sock;
    int fd = bridge_connect_raw();
    if (fd < 0) return -1;
    tls_sock = fd;
    pthread_setspecific(g_tls_sock_key, (void *)(intptr_t)(fd + 1));
    return fd;
}

static void bridge_close_tls_sock(void) {
    if (tls_sock >= 0) {
        close(tls_sock);
        tls_sock = -1;
        pthread_setspecific(g_tls_sock_key, NULL);
    }
}

static void bridge_anchor_acquire(void) {
    pthread_mutex_lock(&g_anchor_lock);
    if (g_live_instances == 0 && g_anchor_sock < 0) {
        g_anchor_sock = bridge_connect_raw();
    }
    g_live_instances++;
    pthread_mutex_unlock(&g_anchor_lock);
}

static void bridge_anchor_release(void) {
    pthread_mutex_lock(&g_anchor_lock);
    if (g_live_instances > 0) g_live_instances--;
    if (g_live_instances == 0 && g_anchor_sock >= 0) {
        close(g_anchor_sock);
        g_anchor_sock = -1;
    }
    pthread_mutex_unlock(&g_anchor_lock);
}

static VkResult bridge_recv_reply_fast(int sock, uint8_t **out_rep, uint32_t *out_len) {
    VkBridgeRepHdr rep;
    uint8_t *buf = NULL;
    /* Single-syscall fast path for non-FD replies: read header + up to ~4 KiB payload in 1 recv(). */
    uint8_t fast[4096];
    size_t got = 0u;
    while (got < sizeof(rep)) {
        ssize_t n;
        do {
            n = recv(sock, fast + got, sizeof(fast) - got, 0);
        } while (n < 0 && errno == EINTR);
        if (n <= 0) return VK_ERROR_DEVICE_LOST;
        got += (size_t)n;
    }
    memcpy(&rep, fast, sizeof(rep));
    if (rep.magic != VK_BRIDGE_MAGIC || rep.payload_len > VK_BRIDGE_MAX_PAYLOAD) {
        return VK_ERROR_DEVICE_LOST;
    }
    if (rep.payload_len > 0u) {
        size_t extra = got - sizeof(rep);
        size_t have = extra < rep.payload_len ? extra : rep.payload_len;
        buf = (uint8_t *)malloc(rep.payload_len);
        if (!buf) return VK_ERROR_OUT_OF_HOST_MEMORY;
        if (have > 0u) memcpy(buf, fast + sizeof(rep), have);
        if (have < rep.payload_len) {
            if (vkb_recv_exact(sock, buf + have, rep.payload_len - have, NULL, NULL, 0) < 0) {
                free(buf);
                return VK_ERROR_DEVICE_LOST;
            }
        }
    }
    if (out_rep) *out_rep = buf;
    else free(buf);
    if (out_len) *out_len = rep.payload_len;
    return (VkResult)rep.result;
}

static VkResult bridge_rpc_fd_ex(int sock, uint32_t opcode, const VkBridgeBuf *req,
                                 uint32_t flags, const int *in_fds, uint32_t in_nfds,
                                 uint8_t **out_rep, uint32_t *out_len,
                                 int *out_fds, uint32_t *out_nfds, uint32_t max_fds) {
    if (out_rep) *out_rep = NULL;
    if (out_len) *out_len = 0;
    if (out_nfds) *out_nfds = 0;
    if (sock < 0) return VK_ERROR_INITIALIZATION_FAILED;
    if (req && req->oom) return VK_ERROR_OUT_OF_HOST_MEMORY;

    uint32_t hdr_flags = flags;
    if (in_fds && in_nfds > 0u) hdr_flags |= VK_BRIDGE_FLAG_CLIENT_FDS;

    VkBridgeReqHdr hdr = {
        .magic = VK_BRIDGE_MAGIC,
        .opcode = opcode,
        .payload_len = req ? (uint32_t)req->len : 0u,
        .flags = hdr_flags,
    };
    if (vkb_send_all(sock, &hdr, sizeof(hdr),
                     req ? req->data : NULL, req ? req->len : 0, NULL, 0) < 0) {
        return VK_ERROR_DEVICE_LOST;
    }
    if (in_fds && in_nfds > 0u) {
        uint32_t rdy = 0u;
        if (vkb_recv_exact(sock, &rdy, sizeof(rdy), NULL, NULL, 0) < 0 || rdy != VK_BRIDGE_MAGIC) {
            return VK_ERROR_DEVICE_LOST;
        }
        uint32_t ack = VK_BRIDGE_MAGIC;
        if (vkb_send_all(sock, &ack, sizeof(ack), NULL, 0, in_fds, in_nfds) < 0) {
            return VK_ERROR_DEVICE_LOST;
        }
    }
    if (flags & VK_BRIDGE_FLAG_NO_REPLY) return VK_SUCCESS;

    if (max_fds == 0u) {
        return bridge_recv_reply_fast(sock, out_rep, out_len);
    }

    VkBridgeRepHdr rep;
    uint32_t nfds = 0;
    uint8_t *buf = NULL;
    if (vkb_recv_exact(sock, &rep, sizeof(rep), out_fds, &nfds, max_fds) < 0 ||
        rep.magic != VK_BRIDGE_MAGIC || rep.payload_len > VK_BRIDGE_MAX_PAYLOAD) {
        for (uint32_t i = 0; i < nfds; i++) close(out_fds[i]);
        return VK_ERROR_DEVICE_LOST;
    }
    if (rep.payload_len > 0) {
        buf = (uint8_t *)malloc(rep.payload_len);
        if (!buf) {
            for (uint32_t i = 0; i < nfds; i++) close(out_fds[i]);
            return VK_ERROR_OUT_OF_HOST_MEMORY;
        }
        if (vkb_recv_exact(sock, buf, rep.payload_len, NULL, NULL, 0) < 0) {
            free(buf);
            for (uint32_t i = 0; i < nfds; i++) close(out_fds[i]);
            return VK_ERROR_DEVICE_LOST;
        }
    }
    if (out_rep) *out_rep = buf;
    else free(buf);
    if (out_len) *out_len = rep.payload_len;
    if (out_nfds) *out_nfds = nfds;
    return (VkResult)rep.result;
}

static VkResult bridge_rpc_fd(int sock, uint32_t opcode, const VkBridgeBuf *req,
                              uint32_t flags, uint8_t **out_rep, uint32_t *out_len,
                              int *out_fds, uint32_t *out_nfds, uint32_t max_fds) {
    return bridge_rpc_fd_ex(sock, opcode, req, flags, NULL, 0, out_rep, out_len, out_fds, out_nfds, max_fds);
}

static VkResult bridge_rpc(uint32_t opcode, const VkBridgeBuf *req,
                           uint8_t **out_rep, uint32_t *out_len) {
    int s = bridge_get_tls_sock();
    VkResult r = bridge_rpc_fd(s, opcode, req, 0, out_rep, out_len, NULL, NULL, 0);
    if (r == VK_ERROR_DEVICE_LOST) bridge_close_tls_sock();
    return r;
}

static VkResult bridge_rpc_with_fds(uint32_t opcode, const VkBridgeBuf *req,
                                    uint8_t **out_rep, uint32_t *out_len,
                                    int *out_fds, uint32_t *out_nfds, uint32_t max_fds) {
    int s = bridge_get_tls_sock();
    VkResult r = bridge_rpc_fd(s, opcode, req, 0, out_rep, out_len, out_fds, out_nfds, max_fds);
    if (r == VK_ERROR_DEVICE_LOST) bridge_close_tls_sock();
    return r;
}

static VkResult bridge_rpc_send_recv_fds(uint32_t opcode, const VkBridgeBuf *req,
                                         const int *in_fds, uint32_t in_nfds,
                                         uint8_t **out_rep, uint32_t *out_len,
                                         int *out_fds, uint32_t *out_nfds, uint32_t max_fds) {
    int s = bridge_get_tls_sock();
    VkResult r = bridge_rpc_fd_ex(s, opcode, req, 0, in_fds, in_nfds,
                                  out_rep, out_len, out_fds, out_nfds, max_fds);
    if (r == VK_ERROR_DEVICE_LOST) bridge_close_tls_sock();
    return r;
}

static void flush_tls_desc_updates(void) {
    if (tls_active_cb) {
        flush_cb_desc_updates(tls_active_cb);
    }
    TlsDescBatch *b = tls_desc;
    if (!b || b->write_count == 0u) return;
    if (!b->buf.oom && b->buf.len >= 12u) {
        memcpy(b->buf.data + 8, &b->write_count, 4u);
        vbb_put_u32(&b->buf, 0u); /* copyCount = 0 */
        if (!b->buf.oom) {
            if (b->dev) {
                bridge_dev_send_noreply(b->dev, OP_UPDATE_DESCRIPTOR_SETS, &b->buf);
            } else {
                bridge_rpc(OP_UPDATE_DESCRIPTOR_SETS, &b->buf, NULL, NULL);
            }
        }
    }
    vbb_reset(&b->buf);
    b->write_count = 0u;
    b->dev = NULL;
    b->dev_host_id = 0ull;
}

static TlsDescBatch *tls_desc_prepare(BridgeDevice *dev, uint64_t dev_host_id) {
    pthread_once(&g_init_once, bridge_init_once);
    TlsDescBatch *b = tls_desc;
    if (!b) {
        b = (TlsDescBatch *)calloc(1, sizeof(*b));
        if (!b) return NULL;
        vbb_init(&b->buf);
        tls_desc = b;
        pthread_setspecific(g_tls_desc_key, b);
    }
    if (b->write_count > 0u && b->dev_host_id != dev_host_id) {
        flush_tls_desc_updates();
    }
    if (b->write_count == 0u) {
        vbb_reset(&b->buf);
        vbb_put_u64(&b->buf, dev_host_id);
        vbb_put_u32(&b->buf, 0u); /* patched with write_count on flush */
        b->dev = dev;
        b->dev_host_id = dev_host_id;
    }
    return b;
}

/* ---------- Client Handle Structs ---------- */

typedef struct {
    VK_LOADER_DATA loader_data;
    uint64_t       host_id;
    BridgePhysDev *phys_devs;
    uint32_t       phys_dev_count;
    pthread_mutex_t lock;
} BridgeInstance;

struct BridgePhysDev {
    VK_LOADER_DATA loader_data;
    uint64_t       host_id;
    BridgeInstance *instance;
};

struct BridgeQueue {
    VK_LOADER_DATA  loader_data;
    uint64_t        host_id;
    BridgeDevice   *device;
    uint32_t        family_index;
    uint32_t        queue_index;
    struct BridgeQueue *next;
};

struct BridgeFence {
    uint64_t         host_id;
    BridgeDevice    *device;
    _Atomic uint64_t last_seq;
};

struct BridgeMemory {
    uint64_t      host_id;
    BridgeDevice *device;
    uint32_t      kind;        /* VK_BRIDGE_MEM_* */
    bool          is_coherent; /* host pages are HW coherent */
    bool          req_coherent;/* guest requested HOST_COHERENT */
    int           fd;
    VkDeviceSize  size;
    VkDeviceSize  map_size;
    void         *base_map;
    bool          currently_mapped;
    VkDeviceSize  mapped_offset;
    VkDeviceSize  mapped_size;
    struct BridgeMemory *next;
    struct BridgeMemory *prev;
};

struct BridgeDevice {
    VK_LOADER_DATA   loader_data;
    uint64_t         host_id;
    BridgePhysDev   *phys_dev;
    pthread_mutex_t  lock;
    BridgeQueue     *queues;
    /* Unified device FIFO submission stream shared across all queues of this VkDevice
     * (e.g. Mali-G710 graphics + transfer queues). Eliminates multi-queue OP_PING barriers
     * and keeps NO_REPLY TX coalescing active even when queue_count > 1. */
    pthread_mutex_t  stream_lock;
    int              stream_sock;
    VkbTxBuf         stream_tx;
    VkBridgeBuf      submit_scratch; /* protected by stream_lock, retained up to VKB_TX_BUF_SIZE */
    _Atomic uint64_t sent_seq;
    _Atomic uint64_t flushed_seq;
    _Atomic uint64_t acked_seq;
    _Atomic uint32_t layout_destroy_gen;
    pthread_mutex_t  mem_lock;
    BridgeMemory    *sync_mems; /* shadow-memfd or non-coherent dmabuf list */
};

struct BridgeCommandPool {
    uint64_t             host_id;
    BridgeDevice        *device;
    pthread_mutex_t      lock;
    BridgeCommandBuffer *cbs;
    _Atomic uint64_t     last_reset_seq;
};

struct BridgeCommandBuffer {
    VK_LOADER_DATA        loader_data;
    uint64_t              host_id;
    BridgeDevice         *device;
    BridgeCommandPool    *pool;
    VkCommandBufferLevel  level;
    VkBridgeBuf           stream;
    VkBridgeBuf           desc_writes;
    uint32_t              desc_write_count;
    uint32_t              begin_flags;
    bool                  has_inh;
    VkCommandBufferInheritanceInfo inh;
    bool                  dirty;
    bool                  recording;
    uint32_t              generation;
    uint32_t              uploaded_gen;
    BridgeCommandBuffer **sec_deps;
    uint32_t              n_sec_deps;
    uint32_t              cap_sec_deps;
    struct BridgeCommandBuffer *pool_next;
};

static inline void bridge_dev_note_acked(BridgeDevice *dev, uint64_t seq) {
    if (!dev || seq == 0ull) return;
    uint64_t cur = atomic_load_explicit(&dev->acked_seq, memory_order_relaxed);
    while (seq > cur &&
           !atomic_compare_exchange_weak_explicit(&dev->acked_seq, &cur, seq,
                                                  memory_order_release, memory_order_relaxed)) {
    }
}

/* Caller MUST hold dev->stream_lock. Flushes buffered NO_REPLY packets + sends RPC in 1 sendmsg(). */
static VkResult bridge_dev_stream_rpc_locked(BridgeDevice *dev, uint32_t opcode,
                                             const VkBridgeBuf *req,
                                             uint8_t **out_rep, uint32_t *out_len) {
    if (out_rep) *out_rep = NULL;
    if (out_len) *out_len = 0;
    if (!dev || dev->stream_sock < 0) return VK_ERROR_INITIALIZATION_FAILED;
    if (req && req->oom) return VK_ERROR_OUT_OF_HOST_MEMORY;

    VkBridgeReqHdr hdr = {
        .magic = VK_BRIDGE_MAGIC,
        .opcode = opcode,
        .payload_len = req ? (uint32_t)req->len : 0u,
        .flags = 0u,
    };
    if (vkb_tx_enqueue(dev->stream_sock, &dev->stream_tx, &hdr,
                       req ? req->data : NULL, req ? req->len : 0u, true) < 0) {
        return VK_ERROR_DEVICE_LOST;
    }
    uint64_t snap = atomic_load_explicit(&dev->sent_seq, memory_order_relaxed);
    atomic_store_explicit(&dev->flushed_seq, snap, memory_order_release);
    VkResult r = bridge_recv_reply_fast(dev->stream_sock, out_rep, out_len);
    if (r != VK_ERROR_DEVICE_LOST) {
        bridge_dev_note_acked(dev, snap);
    }
    return r;
}

static VkResult bridge_dev_stream_rpc(BridgeDevice *dev, uint32_t opcode,
                                      const VkBridgeBuf *req,
                                      uint8_t **out_rep, uint32_t *out_len) {
    if (!dev || dev->stream_sock < 0) {
        return bridge_rpc(opcode, req, out_rep, out_len);
    }
    pthread_mutex_lock(&dev->stream_lock);
    VkResult r = bridge_dev_stream_rpc_locked(dev, opcode, req, out_rep, out_len);
    pthread_mutex_unlock(&dev->stream_lock);
    return r;
}

/* Submit metadata can grow while encoding. Remember offsets, never pointers into
 * the growable request. Large recorded blocks stay owned by the command buffer
 * until the synchronous sendmsg loop returns. The wire format is unchanged. */
#define SUBMIT_MAX_BLOCKS 16u
typedef struct {
    struct {
        size_t offset;
        const VkBridgeBuf *buf;
    } blocks[SUBMIT_MAX_BLOCKS];
    size_t count;
    size_t bytes;
} SubmitBlocks;

static void submit_put_block(VkBridgeBuf *req, SubmitBlocks *parts, const VkBridgeBuf *buf) {
    size_t borrowed = parts ? parts->bytes : 0;
    if (buf->oom || buf->len > VK_BRIDGE_MAX_PAYLOAD - borrowed ||
        req->len > VK_BRIDGE_MAX_PAYLOAD - borrowed - buf->len) {
        req->oom = true;
        return;
    }
    vbb_put_u32(req, (uint32_t)buf->len);
    /* Keep small writes inline and fall back to packing once the vector is full. */
    if (parts && buf->len >= 1024u && parts->count < SUBMIT_MAX_BLOCKS) {
        parts->blocks[parts->count].offset = req->len;
        parts->blocks[parts->count++].buf = buf;
        parts->bytes += buf->len;
    } else {
        vbb_put_bytes(req, buf->data, buf->len);
    }
}

static int send_submit_blocks(BridgeDevice *dev, VkBridgeReqHdr *hdr, const VkBridgeBuf *req,
                              const SubmitBlocks *parts) {
    struct iovec iov[3 + 2 * SUBMIT_MAX_BLOCKS];
    size_t n = 0, pos = 0;
    if (dev->stream_tx.len) {
        iov[n++] = (struct iovec){ dev->stream_tx.buf, dev->stream_tx.len };
        dev->stream_tx.len = 0;
    }
    iov[n++] = (struct iovec){ hdr, sizeof(*hdr) };
    for (size_t i = 0; i < parts->count; ++i) {
        const VkBridgeBuf *buf = parts->blocks[i].buf;
        size_t end = parts->blocks[i].offset;
        iov[n++] = (struct iovec){ req->data + pos, end - pos };
        iov[n++] = (struct iovec){ buf->data, buf->len };
        pos = end;
    }
    iov[n++] = (struct iovec){ req->data + pos, req->len - pos };
    return vkb_send_iov(dev->stream_sock, iov, n);
}

/* Caller holds stream_lock. Borrowed blocks are only used for immediate submits. */
static VkResult bridge_dev_send_locked(BridgeDevice *dev, uint32_t opcode,
                                       VkBridgeBuf *req, size_t seq_offset,
                                       bool flush_now, uint64_t *out_seq,
                                       const SubmitBlocks *parts) {
    size_t extra = parts ? parts->bytes : 0;
    if (req && (req->oom || req->len > VK_BRIDGE_MAX_PAYLOAD - extra))
        return VK_ERROR_OUT_OF_HOST_MEMORY;
    if (dev && dev->stream_sock >= 0) {
        VkBridgeReqHdr hdr = {
            .magic = VK_BRIDGE_MAGIC,
            .opcode = opcode,
            .payload_len = req ? (uint32_t)(req->len + extra) : 0u,
            .flags = VK_BRIDGE_FLAG_NO_REPLY,
        };
        uint64_t seq = atomic_load_explicit(&dev->sent_seq, memory_order_relaxed) + 1ull;
        if (req && seq_offset != (size_t)-1 && seq_offset + 8u <= req->len) {
            memcpy(req->data + seq_offset, &seq, 8u);
        }
        int rc = extra ? send_submit_blocks(dev, &hdr, req, parts) :
            vkb_tx_enqueue(dev->stream_sock, &dev->stream_tx, &hdr,
                           req ? req->data : NULL, req ? req->len : 0u, flush_now);
        if (rc < 0) return VK_ERROR_DEVICE_LOST;
        atomic_store_explicit(&dev->sent_seq, seq, memory_order_release);
        if (dev->stream_tx.len == 0u) {
            atomic_store_explicit(&dev->flushed_seq, seq, memory_order_release);
        }
        if (out_seq) *out_seq = seq;
        return VK_SUCCESS;
    }
    if (out_seq) *out_seq = 0ull;
    return bridge_rpc(opcode, req, NULL, NULL);
}

static VkResult bridge_dev_send_noreply_seq(BridgeDevice *dev, uint32_t opcode,
                                            VkBridgeBuf *req, size_t seq_offset,
                                            bool flush_now, uint64_t *out_seq) {
    if (dev) pthread_mutex_lock(&dev->stream_lock);
    VkResult r = bridge_dev_send_locked(dev, opcode, req, seq_offset, flush_now, out_seq, NULL);
    if (dev) pthread_mutex_unlock(&dev->stream_lock);
    return r;
}

static VkResult bridge_dev_send_noreply_ex(BridgeDevice *dev, uint32_t opcode,
                                           const VkBridgeBuf *req, bool flush_now,
                                           uint64_t *out_seq) {
    return bridge_dev_send_noreply_seq(dev, opcode, (VkBridgeBuf *)req, (size_t)-1, flush_now, out_seq);
}

static VkResult bridge_dev_send_noreply(BridgeDevice *dev, uint32_t opcode,
                                        const VkBridgeBuf *req) {
    return bridge_dev_send_noreply_ex(dev, opcode, req, false, NULL);
}

/* Flush any buffered TX bytes up to `target_seq` onto the kernel socket without an OP_PING RTT. */
static void bridge_dev_flush_tx_to_seq(BridgeDevice *dev, uint64_t target_seq) {
    if (!dev || target_seq == 0ull || dev->stream_sock < 0) return;
    if (atomic_load_explicit(&dev->flushed_seq, memory_order_acquire) >= target_seq) return;
    pthread_mutex_lock(&dev->stream_lock);
    if (dev->stream_sock >= 0 &&
        atomic_load_explicit(&dev->flushed_seq, memory_order_relaxed) < target_seq) {
        if (vkb_tx_flush(dev->stream_sock, &dev->stream_tx) == 0) {
            uint64_t s = atomic_load_explicit(&dev->sent_seq, memory_order_relaxed);
            atomic_store_explicit(&dev->flushed_seq, s, memory_order_release);
        }
    }
    pthread_mutex_unlock(&dev->stream_lock);
}

static void flush_dev_to_seq(BridgeDevice *dev, uint64_t target_seq) {
    if (!dev || target_seq == 0ull) return;
    if (atomic_load_explicit(&dev->acked_seq, memory_order_acquire) >= target_seq) return;
    pthread_mutex_lock(&dev->stream_lock);
    uint64_t cur_acked = atomic_load_explicit(&dev->acked_seq, memory_order_relaxed);
    if (cur_acked < target_seq && dev->stream_sock >= 0) {
        (void)bridge_dev_stream_rpc_locked(dev, OP_PING, NULL, NULL, NULL);
    }
    pthread_mutex_unlock(&dev->stream_lock);
}

static void flush_cb_desc_updates(BridgeCommandBuffer *cb) {
    if (!cb || cb->desc_write_count == 0u) return;
    if (!cb->desc_writes.oom) {
        VkBridgeBuf req;
        vbb_init(&req);
        vbb_put_u64(&req, cb->device->host_id);
        vbb_put_u32(&req, cb->desc_write_count);
        vbb_put_bytes(&req, cb->desc_writes.data, cb->desc_writes.len);
        vbb_put_u32(&req, 0u); /* copyCount = 0 */
        if (!req.oom) {
            bridge_dev_send_noreply(cb->device, OP_UPDATE_DESCRIPTOR_SETS, &req);
        }
        vbb_free(&req);
    }
    vbb_reset(&cb->desc_writes);
    cb->desc_write_count = 0u;
}

#define DESC_POOL_CACHE_BUCKETS 128u
#define DESC_POOL_SLAB_MAX      32u
#define DESC_POOL_PREWARM_CAP   256u

typedef struct {
    uint64_t layout_id;
    uint64_t sets[DESC_POOL_SLAB_MAX];
    uint32_t avail;
    uint32_t misses;
    uint32_t used_this_cycle;
    uint32_t prev_used;
    uint32_t stale_cycles;
    uint32_t last_touch;
} DescLayoutBucket;

typedef struct {
    uint64_t         host_id;
    BridgeDevice    *device;
    uint32_t         flags;
    uint32_t         max_sets;
    pthread_mutex_t  lock;
    DescLayoutBucket buckets[DESC_POOL_CACHE_BUCKETS];
    bool             needs_prewarm;
    uint32_t         touch_clock;
    uint32_t         layout_gen;
    _Atomic uint64_t last_reset_seq;
} BridgeDescriptorPool;

typedef struct {
    char     surface_kind[16]; /* "wayland" or "x11" */
    bool     has_x_window;
    uint32_t x_window;
    uint32_t width;
    uint32_t height;
} BridgeSurface;

typedef struct {
    uint64_t host_id;
    uint32_t image_count;
    uint64_t image_ids[8];
} BridgeSwapchain;

typedef struct {
    VkDescriptorUpdateTemplateType    template_type;
    VkDescriptorUpdateTemplateEntry  *entries;
    uint32_t                          entry_count;
} BridgeDescUpdateTemplate;

/* Helpers to pack/unpack non-dispatchable handles cleanly */
static inline uint64_t h_u64(uint64_t h) { return h; }
static inline uint64_t ptr_to_u64(void *p) { return (uint64_t)(uintptr_t)p; }
static inline void *u64_to_ptr(uint64_t v) { return (void *)(uintptr_t)v; }

/* ---------- pNext Struct Size Table (Vulkan 1.1 + DXVK extensions) ---------- */

static size_t physdev_ext_struct_size(VkStructureType st) {
    switch (st) {
    /* Properties2 pNext */
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ID_PROPERTIES:
        return sizeof(VkPhysicalDeviceIDProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_PROPERTIES:
        return sizeof(VkPhysicalDeviceSubgroupProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MAINTENANCE_3_PROPERTIES:
        return sizeof(VkPhysicalDeviceMaintenance3Properties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_POINT_CLIPPING_PROPERTIES:
        return sizeof(VkPhysicalDevicePointClippingProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MULTIVIEW_PROPERTIES:
        return sizeof(VkPhysicalDeviceMultiviewProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES:
        return sizeof(VkPhysicalDeviceDriverProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FLOAT_CONTROLS_PROPERTIES:
        return sizeof(VkPhysicalDeviceFloatControlsProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DEPTH_STENCIL_RESOLVE_PROPERTIES:
        return sizeof(VkPhysicalDeviceDepthStencilResolveProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TIMELINE_SEMAPHORE_PROPERTIES:
        return sizeof(VkPhysicalDeviceTimelineSemaphoreProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DESCRIPTOR_INDEXING_PROPERTIES:
        return sizeof(VkPhysicalDeviceDescriptorIndexingProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SAMPLER_FILTER_MINMAX_PROPERTIES:
        return sizeof(VkPhysicalDeviceSamplerFilterMinmaxProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TRANSFORM_FEEDBACK_PROPERTIES_EXT:
        return sizeof(VkPhysicalDeviceTransformFeedbackPropertiesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_CUSTOM_BORDER_COLOR_PROPERTIES_EXT:
        return sizeof(VkPhysicalDeviceCustomBorderColorPropertiesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROVOKING_VERTEX_PROPERTIES_EXT:
        return sizeof(VkPhysicalDeviceProvokingVertexPropertiesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_LINE_RASTERIZATION_PROPERTIES_EXT:
        return sizeof(VkPhysicalDeviceLineRasterizationPropertiesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_INLINE_UNIFORM_BLOCK_PROPERTIES:
        return sizeof(VkPhysicalDeviceInlineUniformBlockProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_PROPERTIES:
        return sizeof(VkPhysicalDeviceSubgroupSizeControlProperties);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ROBUSTNESS_2_PROPERTIES_EXT:
        return sizeof(VkPhysicalDeviceRobustness2PropertiesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VERTEX_ATTRIBUTE_DIVISOR_PROPERTIES_EXT:
        return sizeof(VkPhysicalDeviceVertexAttributeDivisorPropertiesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_CONSERVATIVE_RASTERIZATION_PROPERTIES_EXT:
        return sizeof(VkPhysicalDeviceConservativeRasterizationPropertiesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PUSH_DESCRIPTOR_PROPERTIES_KHR:
        return sizeof(VkPhysicalDevicePushDescriptorPropertiesKHR);

    /* Features2 / CreateDevice pNext */
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_16BIT_STORAGE_FEATURES:
        return sizeof(VkPhysicalDevice16BitStorageFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_8BIT_STORAGE_FEATURES:
        return sizeof(VkPhysicalDevice8BitStorageFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_FLOAT16_INT8_FEATURES:
        return sizeof(VkPhysicalDeviceShaderFloat16Int8Features);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MULTIVIEW_FEATURES:
        return sizeof(VkPhysicalDeviceMultiviewFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VARIABLE_POINTERS_FEATURES:
        return sizeof(VkPhysicalDeviceVariablePointersFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SAMPLER_YCBCR_CONVERSION_FEATURES:
        return sizeof(VkPhysicalDeviceSamplerYcbcrConversionFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_DRAW_PARAMETERS_FEATURES:
        return sizeof(VkPhysicalDeviceShaderDrawParametersFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_UNIFORM_BUFFER_STANDARD_LAYOUT_FEATURES:
        return sizeof(VkPhysicalDeviceUniformBufferStandardLayoutFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SCALAR_BLOCK_LAYOUT_FEATURES:
        return sizeof(VkPhysicalDeviceScalarBlockLayoutFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TIMELINE_SEMAPHORE_FEATURES:
        return sizeof(VkPhysicalDeviceTimelineSemaphoreFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_BUFFER_DEVICE_ADDRESS_FEATURES:
        return sizeof(VkPhysicalDeviceBufferDeviceAddressFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DESCRIPTOR_INDEXING_FEATURES:
        return sizeof(VkPhysicalDeviceDescriptorIndexingFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGELESS_FRAMEBUFFER_FEATURES:
        return sizeof(VkPhysicalDeviceImagelessFramebufferFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SEPARATE_DEPTH_STENCIL_LAYOUTS_FEATURES:
        return sizeof(VkPhysicalDeviceSeparateDepthStencilLayoutsFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_HOST_QUERY_RESET_FEATURES:
        return sizeof(VkPhysicalDeviceHostQueryResetFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_MEMORY_MODEL_FEATURES:
        return sizeof(VkPhysicalDeviceVulkanMemoryModelFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_SUBGROUP_EXTENDED_TYPES_FEATURES:
        return sizeof(VkPhysicalDeviceShaderSubgroupExtendedTypesFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TRANSFORM_FEEDBACK_FEATURES_EXT:
        return sizeof(VkPhysicalDeviceTransformFeedbackFeaturesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_CUSTOM_BORDER_COLOR_FEATURES_EXT:
        return sizeof(VkPhysicalDeviceCustomBorderColorFeaturesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROVOKING_VERTEX_FEATURES_EXT:
        return sizeof(VkPhysicalDeviceProvokingVertexFeaturesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_4444_FORMATS_FEATURES_EXT:
        return sizeof(VkPhysicalDevice4444FormatsFeaturesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_INDEX_TYPE_UINT8_FEATURES_EXT:
        return sizeof(VkPhysicalDeviceIndexTypeUint8FeaturesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_LINE_RASTERIZATION_FEATURES_EXT:
        return sizeof(VkPhysicalDeviceLineRasterizationFeaturesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_INLINE_UNIFORM_BLOCK_FEATURES:
        return sizeof(VkPhysicalDeviceInlineUniformBlockFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_ROBUSTNESS_FEATURES:
        return sizeof(VkPhysicalDeviceImageRobustnessFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_FEATURES:
        return sizeof(VkPhysicalDeviceSubgroupSizeControlFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROTECTED_MEMORY_FEATURES:
        return sizeof(VkPhysicalDeviceProtectedMemoryFeatures);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ROBUSTNESS_2_FEATURES_EXT:
        return sizeof(VkPhysicalDeviceRobustness2FeaturesEXT);
    case VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VERTEX_ATTRIBUTE_DIVISOR_FEATURES_EXT:
        return sizeof(VkPhysicalDeviceVertexAttributeDivisorFeaturesEXT);
    default:
        return 0;
    }
}

static const void *find_pnext(const void *pNext, VkStructureType st) {
    const VkBaseInStructure *n = (const VkBaseInStructure *)pNext;
    while (n) {
        if (n->sType == st) return n;
        n = n->pNext;
    }
    return NULL;
}

static void *find_pnext_mut(void *pNext, VkStructureType st) {
    VkBaseOutStructure *n = (VkBaseOutStructure *)pNext;
    while (n) {
        if (n->sType == st) return n;
        n = n->pNext;
    }
    return NULL;
}

/* ---------- Instance & PhysicalDevice Implementation ---------- */

static bool str_contains_icase(const char *hay, const char *needle) {
    if (!hay || !needle || !needle[0]) return false;
    size_t nlen = strlen(needle);
    for (const char *p = hay; *p; p++) {
        size_t i = 0;
        while (i < nlen && p[i]) {
            unsigned char a = (unsigned char)p[i];
            unsigned char b = (unsigned char)needle[i];
            if (a >= 'A' && a <= 'Z') a = (unsigned char)(a + ('a' - 'A'));
            if (b >= 'A' && b <= 'Z') b = (unsigned char)(b + ('a' - 'A'));
            if (a != b) break;
            i++;
        }
        if (i == nlen) return true;
    }
    return false;
}

/*
 * Dual-ICD routing (`VK_ICD_FILENAMES=/run/lunet/vk-bridge/icd.json:<fallback_icd>`):
 * When a Vulkan 1.3/1.4 fallback ICD (e.g. Mesa PanVK) is registered alongside this
 * Vulkan 1.1 Vendor-Vulkan Bridge (`LUNET_VK_BRIDGE_HAS_FALLBACK_ICD=1`), defer callers
 * that require Vulkan 1.3+ features (Mesa Zink OpenGL-over-Vulkan, VKD3D-Proton D3D12,
 * DXVK 2.x/3.x, or non-Sarek apps requesting apiVersion >= 1.3) by returning
 * VK_ERROR_INCOMPATIBLE_DRIVER per Khronos LoaderDriverInterface.md.
 *
 * Note: Wine's winevulkan.so upgrades VkApplicationInfo::apiVersion to the host loader's
 * maximum (1.3/1.4) even when DXVK-Sarek requests Vulkan 1.1.0, while preserving
 * pEngineName ("DXVK") and engineVersion (1.x for Sarek vs >=2.x for upstream DXVK 2/3).
 * Checking DXVK engineVersion keeps DXVK-Sarek on VendorBridge GPU 0 (4.5x-5x faster 3D)
 * while routing Mesa Zink (OpenGL), VKD3D-Proton (D3D12), and DXVK >=2.x to PanVK 1.4.
 */
static bool should_defer_to_fallback_icd(const VkInstanceCreateInfo *pCreateInfo) {
    const char *has_fb = getenv("LUNET_VK_BRIDGE_HAS_FALLBACK_ICD");
    if (!has_fb || strcmp(has_fb, "1") != 0) return false;
    if (!pCreateInfo || !pCreateInfo->pApplicationInfo) return false;
    const VkApplicationInfo *ai = pCreateInfo->pApplicationInfo;
    if (str_contains_icase(ai->pEngineName, "zink") ||
        str_contains_icase(ai->pApplicationName, "zink")) {
        return true;
    }
    if (str_contains_icase(ai->pEngineName, "vkd3d")) return true;
    if (ai->pEngineName && strcmp(ai->pEngineName, "DXVK") == 0) {
        return VK_VERSION_MAJOR(ai->engineVersion) >= 2u;
    }
    if (ai->apiVersion >= VK_API_VERSION_1_3) return true;
    return false;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkEnumerateInstanceVersion(uint32_t *pApiVersion) {
    if (!pApiVersion) return VK_ERROR_INITIALIZATION_FAILED;
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_ENUMERATE_INSTANCE_VERSION, NULL, &rep, &rlen);
    if (r == VK_SUCCESS && rlen >= 4) {
        VkBridgeReader rd;
        vbr_init(&rd, rep, rlen);
        *pApiVersion = vbr_u32(&rd);
    } else {
        *pApiVersion = VK_API_VERSION_1_1;
        r = VK_SUCCESS;
    }
    free(rep);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkEnumerateInstanceLayerProperties(uint32_t *pPropertyCount, VkLayerProperties *pProperties) {
    (void)pProperties;
    if (pPropertyCount) *pPropertyCount = 0;
    return VK_SUCCESS;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkEnumerateInstanceExtensionProperties(const char *pLayerName,
                                          uint32_t *pPropertyCount,
                                          VkExtensionProperties *pProperties) {
    if (pLayerName && pLayerName[0]) {
        if (pPropertyCount) *pPropertyCount = 0;
        return VK_ERROR_LAYER_NOT_PRESENT;
    }
    static const VkExtensionProperties kBaseExts[] = {
        { VK_KHR_SURFACE_EXTENSION_NAME, VK_KHR_SURFACE_SPEC_VERSION },
        { VK_KHR_WAYLAND_SURFACE_EXTENSION_NAME, VK_KHR_WAYLAND_SURFACE_SPEC_VERSION },
        { VK_KHR_XCB_SURFACE_EXTENSION_NAME, VK_KHR_XCB_SURFACE_SPEC_VERSION },
        { VK_KHR_XLIB_SURFACE_EXTENSION_NAME, VK_KHR_XLIB_SURFACE_SPEC_VERSION },
        { VK_KHR_GET_SURFACE_CAPABILITIES_2_EXTENSION_NAME, VK_KHR_GET_SURFACE_CAPABILITIES_2_SPEC_VERSION },
        { VK_KHR_GET_PHYSICAL_DEVICE_PROPERTIES_2_EXTENSION_NAME, 2 },
        { VK_KHR_EXTERNAL_MEMORY_CAPABILITIES_EXTENSION_NAME, 1 },
        { VK_KHR_EXTERNAL_SEMAPHORE_CAPABILITIES_EXTENSION_NAME, 1 },
        { VK_KHR_EXTERNAL_FENCE_CAPABILITIES_EXTENSION_NAME, 1 },
        { VK_KHR_DEVICE_GROUP_CREATION_EXTENSION_NAME, 1 },
    };
    uint32_t total = (uint32_t)(sizeof(kBaseExts) / sizeof(kBaseExts[0]));
    if (!pProperties) {
        *pPropertyCount = total;
        return VK_SUCCESS;
    }
    uint32_t n = *pPropertyCount < total ? *pPropertyCount : total;
    memcpy(pProperties, kBaseExts, n * sizeof(VkExtensionProperties));
    *pPropertyCount = n;
    return n < total ? VK_INCOMPLETE : VK_SUCCESS;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateInstance(const VkInstanceCreateInfo *pCreateInfo,
                    const VkAllocationCallbacks *pAllocator,
                    VkInstance *pInstance) {
    (void)pAllocator;
    if (should_defer_to_fallback_icd(pCreateInfo)) {
        return VK_ERROR_INCOMPATIBLE_DRIVER;
    }
    bridge_anchor_acquire();

    VkBridgeBuf req;
    vbb_init(&req);
    const VkApplicationInfo *ai = pCreateInfo ? pCreateInfo->pApplicationInfo : NULL;
    vbb_put_u32(&req, ai && ai->apiVersion ? ai->apiVersion : VK_API_VERSION_1_1);
    vbb_put_str(&req, ai ? ai->pApplicationName : NULL);
    vbb_put_u32(&req, ai ? ai->applicationVersion : 0u);
    vbb_put_str(&req, ai ? ai->pEngineName : NULL);
    vbb_put_u32(&req, ai ? ai->engineVersion : 0u);
    uint32_t ec = pCreateInfo ? pCreateInfo->enabledExtensionCount : 0u;
    vbb_put_u32(&req, ec);
    for (uint32_t i = 0; i < ec; i++) {
        vbb_put_str(&req, pCreateInfo->ppEnabledExtensionNames[i]);
    }

    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_INSTANCE, &req, &rep, &rlen);
    vbb_free(&req);
    if (r != VK_SUCCESS) {
        free(rep);
        bridge_anchor_release();
        return r;
    }
    VkBridgeReader rd;
    vbr_init(&rd, rep, rlen);
    uint64_t host_id = vbr_u64(&rd);
    free(rep);
    if (rd.err || host_id == 0) {
        bridge_anchor_release();
        return VK_ERROR_INITIALIZATION_FAILED;
    }

    BridgeInstance *inst = (BridgeInstance *)calloc(1, sizeof(*inst));
    if (!inst) {
        bridge_anchor_release();
        return VK_ERROR_OUT_OF_HOST_MEMORY;
    }
    set_loader_magic_value(inst);
    inst->host_id = host_id;
    pthread_mutex_init(&inst->lock, NULL);
    *pInstance = (VkInstance)inst;
    return VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyInstance(VkInstance instance, const VkAllocationCallbacks *pAllocator) {
    (void)pAllocator;
    if (!instance) return;
    BridgeInstance *inst = (BridgeInstance *)instance;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, inst->host_id);
    bridge_rpc(OP_DESTROY_INSTANCE, &req, NULL, NULL);
    vbb_free(&req);
    pthread_mutex_destroy(&inst->lock);
    free(inst->phys_devs);
    free(inst);
    bridge_anchor_release();
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkEnumeratePhysicalDevices(VkInstance instance,
                              uint32_t *pPhysicalDeviceCount,
                              VkPhysicalDevice *pPhysicalDevices) {
    BridgeInstance *inst = (BridgeInstance *)instance;
    pthread_mutex_lock(&inst->lock);
    if (!inst->phys_devs) {
        VkBridgeBuf req;
        vbb_init(&req);
        vbb_put_u64(&req, inst->host_id);
        uint8_t *rep = NULL;
        uint32_t rlen = 0;
        VkResult r = bridge_rpc(OP_ENUMERATE_PHYSICAL_DEVICES, &req, &rep, &rlen);
        vbb_free(&req);
        if (r != VK_SUCCESS) {
            free(rep);
            pthread_mutex_unlock(&inst->lock);
            return r;
        }
        VkBridgeReader rd;
        vbr_init(&rd, rep, rlen);
        uint32_t cnt = vbr_u32(&rd);
        if (!rd.err && cnt > 0 && cnt <= 16) {
            inst->phys_devs = (BridgePhysDev *)calloc(cnt, sizeof(BridgePhysDev));
            if (inst->phys_devs) {
                for (uint32_t i = 0; i < cnt; i++) {
                    set_loader_magic_value(&inst->phys_devs[i]);
                    inst->phys_devs[i].host_id = vbr_u64(&rd);
                    inst->phys_devs[i].instance = inst;
                }
                inst->phys_dev_count = cnt;
            }
        }
        free(rep);
    }
    uint32_t total = inst->phys_dev_count;
    if (!pPhysicalDevices) {
        *pPhysicalDeviceCount = total;
        pthread_mutex_unlock(&inst->lock);
        return VK_SUCCESS;
    }
    uint32_t n = *pPhysicalDeviceCount < total ? *pPhysicalDeviceCount : total;
    for (uint32_t i = 0; i < n; i++) {
        pPhysicalDevices[i] = (VkPhysicalDevice)&inst->phys_devs[i];
    }
    *pPhysicalDeviceCount = n;
    pthread_mutex_unlock(&inst->lock);
    return n < total ? VK_INCOMPLETE : VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetPhysicalDeviceProperties(VkPhysicalDevice physicalDevice,
                                 VkPhysicalDeviceProperties *pProperties) {
    BridgePhysDev *pd = (BridgePhysDev *)physicalDevice;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, pd->host_id);
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    if (bridge_rpc(OP_GET_PHYSDEV_PROPS, &req, &rep, &rlen) == VK_SUCCESS &&
        rlen >= sizeof(*pProperties)) {
        memcpy(pProperties, rep, sizeof(*pProperties));
    }
    vbb_free(&req);
    free(rep);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetPhysicalDeviceProperties2(VkPhysicalDevice physicalDevice,
                                  VkPhysicalDeviceProperties2 *pProperties) {
    BridgePhysDev *pd = (BridgePhysDev *)physicalDevice;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, pd->host_id);
    uint32_t n_ext = 0;
    for (const VkBaseOutStructure *n = (const VkBaseOutStructure *)pProperties->pNext; n; n = n->pNext) {
        if (physdev_ext_struct_size(n->sType) > 16) n_ext++;
    }
    vbb_put_u32(&req, n_ext);
    for (const VkBaseOutStructure *n = (const VkBaseOutStructure *)pProperties->pNext; n; n = n->pNext) {
        if (physdev_ext_struct_size(n->sType) > 16) vbb_put_u32(&req, (uint32_t)n->sType);
    }

    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    if (bridge_rpc(OP_GET_PHYSDEV_PROPS2, &req, &rep, &rlen) == VK_SUCCESS && rep) {
        VkBridgeReader rd;
        vbr_init(&rd, rep, rlen);
        vbr_get_bytes(&rd, &pProperties->properties, sizeof(pProperties->properties));
        uint32_t n_out = vbr_u32(&rd);
        for (uint32_t i = 0; i < n_out && !rd.err; i++) {
            VkStructureType st = (VkStructureType)vbr_u32(&rd);
            uint32_t blen = vbr_u32(&rd);
            const void *body = vbr_get_ptr(&rd, blen);
            void *dst = find_pnext_mut(pProperties->pNext, st);
            size_t ssz = physdev_ext_struct_size(st);
            if (dst && body && ssz > 16 && blen == ssz - 16) {
                memcpy((uint8_t *)dst + 16, body, blen);
            }
        }
    }
    vbb_free(&req);
    free(rep);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetPhysicalDeviceFeatures(VkPhysicalDevice physicalDevice,
                               VkPhysicalDeviceFeatures *pFeatures) {
    BridgePhysDev *pd = (BridgePhysDev *)physicalDevice;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, pd->host_id);
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    if (bridge_rpc(OP_GET_PHYSDEV_FEATURES, &req, &rep, &rlen) == VK_SUCCESS &&
        rlen >= sizeof(*pFeatures)) {
        memcpy(pFeatures, rep, sizeof(*pFeatures));
    }
    vbb_free(&req);
    free(rep);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetPhysicalDeviceFeatures2(VkPhysicalDevice physicalDevice,
                                VkPhysicalDeviceFeatures2 *pFeatures) {
    BridgePhysDev *pd = (BridgePhysDev *)physicalDevice;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, pd->host_id);
    uint32_t n_ext = 0;
    for (const VkBaseOutStructure *n = (const VkBaseOutStructure *)pFeatures->pNext; n; n = n->pNext) {
        if (physdev_ext_struct_size(n->sType) > 16) n_ext++;
    }
    vbb_put_u32(&req, n_ext);
    for (const VkBaseOutStructure *n = (const VkBaseOutStructure *)pFeatures->pNext; n; n = n->pNext) {
        if (physdev_ext_struct_size(n->sType) > 16) vbb_put_u32(&req, (uint32_t)n->sType);
    }

    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    if (bridge_rpc(OP_GET_PHYSDEV_FEATURES2, &req, &rep, &rlen) == VK_SUCCESS && rep) {
        VkBridgeReader rd;
        vbr_init(&rd, rep, rlen);
        vbr_get_bytes(&rd, &pFeatures->features, sizeof(pFeatures->features));
        uint32_t n_out = vbr_u32(&rd);
        for (uint32_t i = 0; i < n_out && !rd.err; i++) {
            VkStructureType st = (VkStructureType)vbr_u32(&rd);
            uint32_t blen = vbr_u32(&rd);
            const void *body = vbr_get_ptr(&rd, blen);
            void *dst = find_pnext_mut(pFeatures->pNext, st);
            size_t ssz = physdev_ext_struct_size(st);
            if (dst && body && ssz > 16 && blen == ssz - 16) {
                memcpy((uint8_t *)dst + 16, body, blen);
            }
        }
    }
    vbb_free(&req);
    free(rep);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetPhysicalDeviceFormatProperties(VkPhysicalDevice physicalDevice,
                                       VkFormat format,
                                       VkFormatProperties *pFormatProperties) {
    BridgePhysDev *pd = (BridgePhysDev *)physicalDevice;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, pd->host_id);
    vbb_put_u32(&req, (uint32_t)format);
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    memset(pFormatProperties, 0, sizeof(*pFormatProperties));
    if (bridge_rpc(OP_GET_PHYSDEV_FORMAT_PROPS, &req, &rep, &rlen) == VK_SUCCESS &&
        rlen >= sizeof(*pFormatProperties)) {
        memcpy(pFormatProperties, rep, sizeof(*pFormatProperties));
    }
    vbb_free(&req);
    free(rep);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetPhysicalDeviceFormatProperties2(VkPhysicalDevice physicalDevice,
                                        VkFormat format,
                                        VkFormatProperties2 *pFormatProperties) {
    cl_vkGetPhysicalDeviceFormatProperties(physicalDevice, format, &pFormatProperties->formatProperties);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkGetPhysicalDeviceImageFormatProperties(VkPhysicalDevice physicalDevice,
                                            VkFormat format,
                                            VkImageType type,
                                            VkImageTiling tiling,
                                            VkImageUsageFlags usage,
                                            VkImageCreateFlags flags,
                                            VkImageFormatProperties *pImageFormatProperties) {
    BridgePhysDev *pd = (BridgePhysDev *)physicalDevice;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, pd->host_id);
    vbb_put_u32(&req, (uint32_t)format);
    vbb_put_u32(&req, (uint32_t)type);
    vbb_put_u32(&req, (uint32_t)tiling);
    vbb_put_u32(&req, (uint32_t)usage);
    vbb_put_u32(&req, (uint32_t)flags);
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_GET_PHYSDEV_IMAGE_FORMAT_PROPS, &req, &rep, &rlen);
    if (r == VK_SUCCESS && rlen >= sizeof(*pImageFormatProperties)) {
        memcpy(pImageFormatProperties, rep, sizeof(*pImageFormatProperties));
    }
    vbb_free(&req);
    free(rep);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkGetPhysicalDeviceImageFormatProperties2(VkPhysicalDevice physicalDevice,
                                             const VkPhysicalDeviceImageFormatInfo2 *pInfo,
                                             VkImageFormatProperties2 *pProps) {
    BridgePhysDev *pd = (BridgePhysDev *)physicalDevice;
    const VkPhysicalDeviceExternalImageFormatInfo *ext_in =
        (const VkPhysicalDeviceExternalImageFormatInfo *)
            find_pnext(pInfo->pNext, VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_IMAGE_FORMAT_INFO);
    VkExternalImageFormatProperties *ext_out =
        (VkExternalImageFormatProperties *)
            find_pnext_mut(pProps->pNext, VK_STRUCTURE_TYPE_EXTERNAL_IMAGE_FORMAT_PROPERTIES);
    uint32_t ext_handle_type = ext_in ? (uint32_t)ext_in->handleType : 0u;

    if (ext_handle_type == 0u) {
        if (ext_out) {
            memset(&ext_out->externalMemoryProperties, 0, sizeof(ext_out->externalMemoryProperties));
        }
        return cl_vkGetPhysicalDeviceImageFormatProperties(
            physicalDevice, pInfo->format, pInfo->type, pInfo->tiling,
            pInfo->usage, pInfo->flags, &pProps->imageFormatProperties);
    }

    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, pd->host_id);
    vbb_put_u32(&req, (uint32_t)pInfo->format);
    vbb_put_u32(&req, (uint32_t)pInfo->type);
    vbb_put_u32(&req, (uint32_t)pInfo->tiling);
    vbb_put_u32(&req, pInfo->usage);
    vbb_put_u32(&req, pInfo->flags);
    vbb_put_u32(&req, ext_handle_type);
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_GET_PHYSDEV_IMAGE_FORMAT_PROPS, &req, &rep, &rlen);
    if (r == VK_SUCCESS && rlen >= sizeof(pProps->imageFormatProperties)) {
        memcpy(&pProps->imageFormatProperties, rep, sizeof(pProps->imageFormatProperties));
        if (ext_out) {
            if (rlen >= sizeof(pProps->imageFormatProperties) + sizeof(ext_out->externalMemoryProperties)) {
                memcpy(&ext_out->externalMemoryProperties,
                       rep + sizeof(pProps->imageFormatProperties),
                       sizeof(ext_out->externalMemoryProperties));
            } else {
                memset(&ext_out->externalMemoryProperties, 0, sizeof(ext_out->externalMemoryProperties));
            }
        }
    }
    vbb_free(&req);
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetPhysicalDeviceQueueFamilyProperties(VkPhysicalDevice physicalDevice,
                                            uint32_t *pQueueFamilyPropertyCount,
                                            VkQueueFamilyProperties *pQueueFamilyProperties) {
    BridgePhysDev *pd = (BridgePhysDev *)physicalDevice;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, pd->host_id);
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    if (bridge_rpc(OP_GET_PHYSDEV_QUEUE_FAMILIES, &req, &rep, &rlen) == VK_SUCCESS && rep) {
        VkBridgeReader rd;
        vbr_init(&rd, rep, rlen);
        uint32_t cnt = vbr_u32(&rd);
        if (!pQueueFamilyProperties) {
            *pQueueFamilyPropertyCount = cnt;
        } else {
            uint32_t n = *pQueueFamilyPropertyCount < cnt ? *pQueueFamilyPropertyCount : cnt;
            vbr_get_bytes(&rd, pQueueFamilyProperties, n * sizeof(VkQueueFamilyProperties));
            *pQueueFamilyPropertyCount = n;
        }
    } else if (pQueueFamilyPropertyCount) {
        *pQueueFamilyPropertyCount = 0;
    }
    vbb_free(&req);
    free(rep);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetPhysicalDeviceQueueFamilyProperties2(VkPhysicalDevice physicalDevice,
                                             uint32_t *pQueueFamilyPropertyCount,
                                             VkQueueFamilyProperties2 *pQueueFamilyProperties) {
    if (!pQueueFamilyProperties) {
        cl_vkGetPhysicalDeviceQueueFamilyProperties(physicalDevice, pQueueFamilyPropertyCount, NULL);
        return;
    }
    uint32_t n = *pQueueFamilyPropertyCount;
    VkQueueFamilyProperties *tmp = (VkQueueFamilyProperties *)calloc(n ? n : 1, sizeof(*tmp));
    if (!tmp) return;
    cl_vkGetPhysicalDeviceQueueFamilyProperties(physicalDevice, &n, tmp);
    for (uint32_t i = 0; i < n; i++) pQueueFamilyProperties[i].queueFamilyProperties = tmp[i];
    *pQueueFamilyPropertyCount = n;
    free(tmp);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetPhysicalDeviceMemoryProperties(VkPhysicalDevice physicalDevice,
                                       VkPhysicalDeviceMemoryProperties *pMemoryProperties) {
    BridgePhysDev *pd = (BridgePhysDev *)physicalDevice;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, pd->host_id);
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    if (bridge_rpc(OP_GET_PHYSDEV_MEMORY_PROPS, &req, &rep, &rlen) == VK_SUCCESS &&
        rlen >= sizeof(*pMemoryProperties)) {
        memcpy(pMemoryProperties, rep, sizeof(*pMemoryProperties));
    }
    vbb_free(&req);
    free(rep);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetPhysicalDeviceMemoryProperties2(VkPhysicalDevice physicalDevice,
                                        VkPhysicalDeviceMemoryProperties2 *pMemoryProperties) {
    cl_vkGetPhysicalDeviceMemoryProperties(physicalDevice, &pMemoryProperties->memoryProperties);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkEnumerateDeviceLayerProperties(VkPhysicalDevice physicalDevice,
                                    uint32_t *pPropertyCount,
                                    VkLayerProperties *pProperties) {
    (void)physicalDevice; (void)pProperties;
    if (pPropertyCount) *pPropertyCount = 0;
    return VK_SUCCESS;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkEnumerateDeviceExtensionProperties(VkPhysicalDevice physicalDevice,
                                        const char *pLayerName,
                                        uint32_t *pPropertyCount,
                                        VkExtensionProperties *pProperties) {
    if (pLayerName && pLayerName[0]) {
        if (pPropertyCount) *pPropertyCount = 0;
        return VK_ERROR_LAYER_NOT_PRESENT;
    }
    BridgePhysDev *pd = (BridgePhysDev *)physicalDevice;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, pd->host_id);
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_ENUMERATE_DEVICE_EXTENSIONS, &req, &rep, &rlen);
    vbb_free(&req);
    if (r != VK_SUCCESS || !rep) { free(rep); return r; }

    VkBridgeReader rd;
    vbr_init(&rd, rep, rlen);
    uint32_t cnt = vbr_u32(&rd);
    if (!pProperties) {
        *pPropertyCount = cnt;
        free(rep);
        return VK_SUCCESS;
    }
    uint32_t n = *pPropertyCount < cnt ? *pPropertyCount : cnt;
    vbr_get_bytes(&rd, pProperties, n * sizeof(VkExtensionProperties));
    *pPropertyCount = n;
    free(rep);
    return n < cnt ? VK_INCOMPLETE : VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetPhysicalDeviceSparseImageFormatProperties(VkPhysicalDevice physicalDevice,
                                                  VkFormat format, VkImageType type,
                                                  VkSampleCountFlagBits samples,
                                                  VkImageUsageFlags usage,
                                                  VkImageTiling tiling,
                                                  uint32_t *pPropertyCount,
                                                  VkSparseImageFormatProperties *pProperties) {
    (void)physicalDevice; (void)format; (void)type; (void)samples; (void)usage; (void)tiling;
    (void)pProperties;
    if (pPropertyCount) *pPropertyCount = 0;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetPhysicalDeviceSparseImageFormatProperties2(VkPhysicalDevice physicalDevice,
                                                   const VkPhysicalDeviceSparseImageFormatInfo2 *pInfo,
                                                   uint32_t *pPropertyCount,
                                                   VkSparseImageFormatProperties2 *pProperties) {
    (void)physicalDevice; (void)pInfo; (void)pProperties;
    if (pPropertyCount) *pPropertyCount = 0;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetPhysicalDeviceExternalBufferProperties(VkPhysicalDevice physicalDevice,
                                               const VkPhysicalDeviceExternalBufferInfo *pInfo,
                                               VkExternalBufferProperties *pProps) {
    memset(&pProps->externalMemoryProperties, 0, sizeof(pProps->externalMemoryProperties));
    if (!pInfo || pInfo->handleType != VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT) return;
    BridgePhysDev *pd = (BridgePhysDev *)physicalDevice;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, pd->host_id);
    vbb_put_u32(&req, pInfo->flags);
    vbb_put_u32(&req, pInfo->usage);
    vbb_put_u32(&req, (uint32_t)pInfo->handleType);
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    if (bridge_rpc(OP_GET_PHYSDEV_EXTERNAL_BUF_PROPS, &req, &rep, &rlen) == VK_SUCCESS &&
        rlen >= sizeof(pProps->externalMemoryProperties)) {
        memcpy(&pProps->externalMemoryProperties, rep, sizeof(pProps->externalMemoryProperties));
    }
    vbb_free(&req);
    free(rep);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetPhysicalDeviceExternalSemaphoreProperties(VkPhysicalDevice physicalDevice,
                                                  const VkPhysicalDeviceExternalSemaphoreInfo *pInfo,
                                                  VkExternalSemaphoreProperties *pProps) {
    (void)physicalDevice; (void)pInfo;
    memset(&pProps->exportFromImportedHandleTypes, 0,
           sizeof(*pProps) - offsetof(VkExternalSemaphoreProperties, exportFromImportedHandleTypes));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetPhysicalDeviceExternalFenceProperties(VkPhysicalDevice physicalDevice,
                                              const VkPhysicalDeviceExternalFenceInfo *pInfo,
                                              VkExternalFenceProperties *pProps) {
    (void)physicalDevice; (void)pInfo;
    memset(&pProps->exportFromImportedHandleTypes, 0,
           sizeof(*pProps) - offsetof(VkExternalFenceProperties, exportFromImportedHandleTypes));
}

/* ---------- WSI Surface & Swapchain Implementation ---------- */

static void surface_default_extent(uint32_t *w, uint32_t *h) {
    const char *ew = getenv("LUNET_GUEST_OUTPUT_WIDTH");
    const char *eh = getenv("LUNET_GUEST_OUTPUT_HEIGHT");
    uint32_t dw = (ew && atoi(ew) > 0) ? (uint32_t)atoi(ew) : 1280u;
    uint32_t dh = (eh && atoi(eh) > 0) ? (uint32_t)atoi(eh) : 800u;
    *w = dw;
    *h = dh;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateWaylandSurfaceKHR(VkInstance instance,
                             const VkWaylandSurfaceCreateInfoKHR *pCreateInfo,
                             const VkAllocationCallbacks *pAllocator,
                             VkSurfaceKHR *pSurface) {
    (void)instance; (void)pCreateInfo; (void)pAllocator;
    BridgeSurface *s = (BridgeSurface *)calloc(1, sizeof(*s));
    if (!s) return VK_ERROR_OUT_OF_HOST_MEMORY;
    snprintf(s->surface_kind, sizeof(s->surface_kind), "wayland");
    surface_default_extent(&s->width, &s->height);
    *pSurface = (VkSurfaceKHR)ptr_to_u64(s);
    return VK_SUCCESS;
}

static VKAPI_ATTR VkBool32 VKAPI_CALL
cl_vkGetPhysicalDeviceWaylandPresentationSupportKHR(VkPhysicalDevice physicalDevice,
                                                    uint32_t queueFamilyIndex,
                                                    struct wl_display *display) {
    (void)physicalDevice; (void)queueFamilyIndex; (void)display;
    return VK_TRUE;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateXcbSurfaceKHR(VkInstance instance,
                         const VkXcbSurfaceCreateInfoKHR *pCreateInfo,
                         const VkAllocationCallbacks *pAllocator,
                         VkSurfaceKHR *pSurface) {
    (void)instance; (void)pAllocator;
    BridgeSurface *s = (BridgeSurface *)calloc(1, sizeof(*s));
    if (!s) return VK_ERROR_OUT_OF_HOST_MEMORY;
    snprintf(s->surface_kind, sizeof(s->surface_kind), "x11");
    if (pCreateInfo && pCreateInfo->window) {
        s->has_x_window = true;
        s->x_window = (uint32_t)pCreateInfo->window;
    }
    surface_default_extent(&s->width, &s->height);
    *pSurface = (VkSurfaceKHR)ptr_to_u64(s);
    return VK_SUCCESS;
}

static VKAPI_ATTR VkBool32 VKAPI_CALL
cl_vkGetPhysicalDeviceXcbPresentationSupportKHR(VkPhysicalDevice physicalDevice,
                                                uint32_t queueFamilyIndex,
                                                xcb_connection_t *connection,
                                                xcb_visualid_t visual_id) {
    (void)physicalDevice; (void)queueFamilyIndex; (void)connection; (void)visual_id;
    return VK_TRUE;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateXlibSurfaceKHR(VkInstance instance,
                          const VkXlibSurfaceCreateInfoKHR *pCreateInfo,
                          const VkAllocationCallbacks *pAllocator,
                          VkSurfaceKHR *pSurface) {
    (void)instance; (void)pAllocator;
    BridgeSurface *s = (BridgeSurface *)calloc(1, sizeof(*s));
    if (!s) return VK_ERROR_OUT_OF_HOST_MEMORY;
    snprintf(s->surface_kind, sizeof(s->surface_kind), "x11");
    if (pCreateInfo && pCreateInfo->window) {
        s->has_x_window = true;
        s->x_window = (uint32_t)pCreateInfo->window;
    }
    surface_default_extent(&s->width, &s->height);
    *pSurface = (VkSurfaceKHR)ptr_to_u64(s);
    return VK_SUCCESS;
}

static VKAPI_ATTR VkBool32 VKAPI_CALL
cl_vkGetPhysicalDeviceXlibPresentationSupportKHR(VkPhysicalDevice physicalDevice,
                                                 uint32_t queueFamilyIndex,
                                                 Display *dpy, VisualID visualID) {
    (void)physicalDevice; (void)queueFamilyIndex; (void)dpy; (void)visualID;
    return VK_TRUE;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroySurfaceKHR(VkInstance instance, VkSurfaceKHR surface,
                       const VkAllocationCallbacks *pAllocator) {
    (void)instance; (void)pAllocator;
    if (!surface) return;
    free(u64_to_ptr((uint64_t)surface));
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkGetPhysicalDeviceSurfaceSupportKHR(VkPhysicalDevice physicalDevice,
                                        uint32_t queueFamilyIndex,
                                        VkSurfaceKHR surface,
                                        VkBool32 *pSupported) {
    (void)physicalDevice; (void)queueFamilyIndex; (void)surface;
    if (pSupported) *pSupported = VK_TRUE;
    return VK_SUCCESS;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkGetPhysicalDeviceSurfaceCapabilitiesKHR(VkPhysicalDevice physicalDevice,
                                             VkSurfaceKHR surface,
                                             VkSurfaceCapabilitiesKHR *pCaps) {
    (void)physicalDevice;
    BridgeSurface *s = (BridgeSurface *)u64_to_ptr((uint64_t)surface);
    uint32_t w = 1280, h = 800;
    if (s) { w = s->width; h = s->height; }
    memset(pCaps, 0, sizeof(*pCaps));
    pCaps->minImageCount = 2;
    pCaps->maxImageCount = 8;
    if (s && strcmp(s->surface_kind, "wayland") == 0) {
        pCaps->currentExtent.width = 0xFFFFFFFFu;
        pCaps->currentExtent.height = 0xFFFFFFFFu;
    } else {
        pCaps->currentExtent.width = w;
        pCaps->currentExtent.height = h;
    }
    pCaps->minImageExtent.width = 1;
    pCaps->minImageExtent.height = 1;
    pCaps->maxImageExtent.width = 4096;
    pCaps->maxImageExtent.height = 4096;
    pCaps->maxImageArrayLayers = 1;
    pCaps->supportedTransforms = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR;
    pCaps->currentTransform = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR;
    pCaps->supportedCompositeAlpha =
        VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR | VK_COMPOSITE_ALPHA_INHERIT_BIT_KHR;
    pCaps->supportedUsageFlags =
        VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT |
        VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT;
    return VK_SUCCESS;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkGetPhysicalDeviceSurfaceCapabilities2KHR(VkPhysicalDevice physicalDevice,
                                              const VkPhysicalDeviceSurfaceInfo2KHR *pInfo,
                                              VkSurfaceCapabilities2KHR *pCaps) {
    return cl_vkGetPhysicalDeviceSurfaceCapabilitiesKHR(
        physicalDevice, pInfo->surface, &pCaps->surfaceCapabilities);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkGetPhysicalDeviceSurfaceFormatsKHR(VkPhysicalDevice physicalDevice,
                                        VkSurfaceKHR surface,
                                        uint32_t *pCount,
                                        VkSurfaceFormatKHR *pFormats) {
    (void)physicalDevice; (void)surface;
    /* Match Android AB24 / AFBC native scanout directly so DXVK-Sarek renders straight into
     * host-export AHardwareBuffers without triggering the host's full-screen BGRA->RGBA blit. */
    static const VkSurfaceFormatKHR kFmts[] = {
        { VK_FORMAT_R8G8B8A8_UNORM, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR },
        { VK_FORMAT_R8G8B8A8_SRGB,  VK_COLOR_SPACE_SRGB_NONLINEAR_KHR },
    };
    uint32_t total = (uint32_t)(sizeof(kFmts) / sizeof(kFmts[0]));
    if (!pFormats) { *pCount = total; return VK_SUCCESS; }
    uint32_t n = *pCount < total ? *pCount : total;
    memcpy(pFormats, kFmts, n * sizeof(VkSurfaceFormatKHR));
    *pCount = n;
    return n < total ? VK_INCOMPLETE : VK_SUCCESS;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkGetPhysicalDeviceSurfaceFormats2KHR(VkPhysicalDevice physicalDevice,
                                         const VkPhysicalDeviceSurfaceInfo2KHR *pInfo,
                                         uint32_t *pCount,
                                         VkSurfaceFormat2KHR *pFormats) {
    if (!pFormats) {
        return cl_vkGetPhysicalDeviceSurfaceFormatsKHR(physicalDevice, pInfo->surface, pCount, NULL);
    }
    VkSurfaceFormatKHR tmp[8];
    uint32_t n = *pCount < 8 ? *pCount : 8;
    VkResult r = cl_vkGetPhysicalDeviceSurfaceFormatsKHR(physicalDevice, pInfo->surface, &n, tmp);
    for (uint32_t i = 0; i < n; i++) pFormats[i].surfaceFormat = tmp[i];
    *pCount = n;
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkGetPhysicalDeviceSurfacePresentModesKHR(VkPhysicalDevice physicalDevice,
                                             VkSurfaceKHR surface,
                                             uint32_t *pCount,
                                             VkPresentModeKHR *pModes) {
    (void)physicalDevice; (void)surface;
    static const VkPresentModeKHR kModes[] = {
        VK_PRESENT_MODE_FIFO_KHR,
        VK_PRESENT_MODE_MAILBOX_KHR,
        VK_PRESENT_MODE_IMMEDIATE_KHR,
    };
    uint32_t total = (uint32_t)(sizeof(kModes) / sizeof(kModes[0]));
    if (!pModes) { *pCount = total; return VK_SUCCESS; }
    uint32_t n = *pCount < total ? *pCount : total;
    memcpy(pModes, kModes, n * sizeof(VkPresentModeKHR));
    *pCount = n;
    return n < total ? VK_INCOMPLETE : VK_SUCCESS;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateSwapchainKHR(VkDevice device,
                        const VkSwapchainCreateInfoKHR *pCI,
                        const VkAllocationCallbacks *pAllocator,
                        VkSwapchainKHR *pSwapchain) {
    (void)pAllocator;
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeSurface *surf = (BridgeSurface *)u64_to_ptr((uint64_t)pCI->surface);
    BridgeSwapchain *old_sw = pCI->oldSwapchain
                                  ? (BridgeSwapchain *)u64_to_ptr((uint64_t)pCI->oldSwapchain)
                                  : NULL;

    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI->imageExtent.width);
    vbb_put_u32(&req, pCI->imageExtent.height);
    vbb_put_u32(&req, (uint32_t)pCI->imageFormat);
    vbb_put_u32(&req, pCI->minImageCount);
    vbb_put_u32(&req, pCI->imageUsage);
    vbb_put_str(&req, surf ? surf->surface_kind : "wayland");
    vbb_put_u8(&req, (surf && surf->has_x_window) ? 1u : 0u);
    vbb_put_u32(&req, surf ? surf->x_window : 0u);
    vbb_put_u64(&req, old_sw ? old_sw->host_id : 0ull);
    vbb_put_str(&req, getenv("LUNET_HOST_EXPORT_SOCKET"));

    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_SWAPCHAIN, &req, &rep, &rlen);
    vbb_free(&req);
    if (r != VK_SUCCESS || !rep) { free(rep); return r; }

    VkBridgeReader rd;
    vbr_init(&rd, rep, rlen);
    BridgeSwapchain *sw = (BridgeSwapchain *)calloc(1, sizeof(*sw));
    if (!sw) { free(rep); return VK_ERROR_OUT_OF_HOST_MEMORY; }
    sw->host_id = vbr_u64(&rd);
    sw->image_count = vbr_u32(&rd);
    if (sw->image_count > 8) sw->image_count = 8;
    for (uint32_t i = 0; i < sw->image_count; i++) sw->image_ids[i] = vbr_u64(&rd);
    free(rep);
    if (rd.err || sw->host_id == 0) { free(sw); return VK_ERROR_INITIALIZATION_FAILED; }
    *pSwapchain = (VkSwapchainKHR)ptr_to_u64(sw);
    return VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroySwapchainKHR(VkDevice device, VkSwapchainKHR swapchain,
                         const VkAllocationCallbacks *pAllocator) {
    (void)pAllocator;
    if (!swapchain) return;
    BridgeDevice *dev = (BridgeDevice *)device;
    flush_all_queues(dev);
    BridgeSwapchain *sw = (BridgeSwapchain *)u64_to_ptr((uint64_t)swapchain);
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, sw->host_id);
    bridge_rpc(OP_DESTROY_SWAPCHAIN, &req, NULL, NULL);
    vbb_free(&req);
    free(sw);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkGetSwapchainImagesKHR(VkDevice device, VkSwapchainKHR swapchain,
                           uint32_t *pCount, VkImage *pImages) {
    (void)device;
    BridgeSwapchain *sw = (BridgeSwapchain *)u64_to_ptr((uint64_t)swapchain);
    if (!pImages) { *pCount = sw->image_count; return VK_SUCCESS; }
    uint32_t n = *pCount < sw->image_count ? *pCount : sw->image_count;
    for (uint32_t i = 0; i < n; i++) pImages[i] = (VkImage)sw->image_ids[i];
    *pCount = n;
    return n < sw->image_count ? VK_INCOMPLETE : VK_SUCCESS;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkAcquireNextImageKHR(VkDevice device, VkSwapchainKHR swapchain,
                         uint64_t timeout, VkSemaphore semaphore,
                         VkFence fence, uint32_t *pImageIndex) {
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeSwapchain *sw = (BridgeSwapchain *)u64_to_ptr((uint64_t)swapchain);
    BridgeFence *bf = fence ? (BridgeFence *)u64_to_ptr((uint64_t)fence) : NULL;
    uint64_t wait_seq = 0ull;
    if (bf) {
        uint64_t fseq = atomic_load_explicit(&bf->last_seq, memory_order_acquire);
        if (fseq > 0ull) {
            bridge_dev_flush_tx_to_seq(dev, fseq);
            if (dev->stream_sock >= 0 &&
                atomic_load_explicit(&dev->acked_seq, memory_order_acquire) < fseq) {
                wait_seq = fseq;
            }
        }
    }
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, sw->host_id);
    vbb_put_u64(&req, timeout);
    vbb_put_u64(&req, (uint64_t)semaphore);
    vbb_put_u64(&req, bf ? bf->host_id : 0ull);
    vbb_put_u64(&req, wait_seq);
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_ACQUIRE_NEXT_IMAGE, &req, &rep, &rlen);
    vbb_free(&req);
    if ((r == VK_SUCCESS || r == VK_SUBOPTIMAL_KHR) && wait_seq > 0ull) {
        bridge_dev_note_acked(dev, wait_seq);
    }
    if (bf && (r == VK_SUCCESS || r == VK_SUBOPTIMAL_KHR)) {
        atomic_store_explicit(&bf->last_seq, 0ull, memory_order_release);
    }
    if ((r == VK_SUCCESS || r == VK_SUBOPTIMAL_KHR) && rep && rlen >= 4) {
        VkBridgeReader rd;
        vbr_init(&rd, rep, rlen);
        *pImageIndex = vbr_u32(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkAcquireNextImage2KHR(VkDevice device,
                          const VkAcquireNextImageInfoKHR *pInfo,
                          uint32_t *pImageIndex) {
    return cl_vkAcquireNextImageKHR(device, pInfo->swapchain, pInfo->timeout,
                                    pInfo->semaphore, pInfo->fence, pImageIndex);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkQueuePresentKHR(VkQueue queue, const VkPresentInfoKHR *pPresentInfo) {
    BridgeQueue *q = (BridgeQueue *)queue;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, q->device->host_id);
    vbb_put_u64(&req, q->host_id);
    vbb_put_u32(&req, pPresentInfo->waitSemaphoreCount);
    for (uint32_t i = 0; i < pPresentInfo->waitSemaphoreCount; i++) {
        vbb_put_u64(&req, (uint64_t)pPresentInfo->pWaitSemaphores[i]);
    }
    vbb_put_u32(&req, pPresentInfo->swapchainCount);
    for (uint32_t i = 0; i < pPresentInfo->swapchainCount; i++) {
        BridgeSwapchain *sw = (BridgeSwapchain *)u64_to_ptr((uint64_t)pPresentInfo->pSwapchains[i]);
        vbb_put_u64(&req, sw->host_id);
        vbb_put_u32(&req, pPresentInfo->pImageIndices[i]);
    }

    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    VkResult r = bridge_dev_stream_rpc(q->device, OP_QUEUE_PRESENT, &req, &rep, &rlen);
    vbb_free(&req);
    if (pPresentInfo->pResults && rep && rlen >= pPresentInfo->swapchainCount * 4u) {
        VkBridgeReader rd;
        vbr_init(&rd, rep, rlen);
        for (uint32_t i = 0; i < pPresentInfo->swapchainCount; i++) {
            pPresentInfo->pResults[i] = (VkResult)vbr_i32(&rd);
        }
    }
    free(rep);
    return r;
}

/* ---------- Device, Queue, Sync Implementation ---------- */

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateDevice(VkPhysicalDevice physicalDevice,
                  const VkDeviceCreateInfo *pCreateInfo,
                  const VkAllocationCallbacks *pAllocator,
                  VkDevice *pDevice) {
    (void)pAllocator;
    BridgePhysDev *pd = (BridgePhysDev *)physicalDevice;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, pd->host_id);
    vbb_put_u32(&req, pCreateInfo->queueCreateInfoCount);
    for (uint32_t i = 0; i < pCreateInfo->queueCreateInfoCount; i++) {
        const VkDeviceQueueCreateInfo *qci = &pCreateInfo->pQueueCreateInfos[i];
        vbb_put_u32(&req, qci->flags);
        vbb_put_u32(&req, qci->queueFamilyIndex);
        vbb_put_u32(&req, qci->queueCount);
        for (uint32_t j = 0; j < qci->queueCount; j++) {
            vbb_put_f32(&req, qci->pQueuePriorities ? qci->pQueuePriorities[j] : 1.0f);
        }
    }
    vbb_put_u32(&req, pCreateInfo->enabledExtensionCount);
    for (uint32_t i = 0; i < pCreateInfo->enabledExtensionCount; i++) {
        vbb_put_str(&req, pCreateInfo->ppEnabledExtensionNames[i]);
    }

    const VkPhysicalDeviceFeatures *feats = pCreateInfo->pEnabledFeatures;
    const VkPhysicalDeviceFeatures2 *f2 = (const VkPhysicalDeviceFeatures2 *)
        find_pnext(pCreateInfo->pNext, VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2);
    if (!feats && f2) feats = &f2->features;
    vbb_put_u8(&req, feats ? 1u : 0u);
    if (feats) vbb_put_bytes(&req, feats, sizeof(*feats));

    /* Collect all recognized feature structs in pNext chain */
    uint32_t n_pf = 0;
    for (const VkBaseInStructure *n = (const VkBaseInStructure *)pCreateInfo->pNext; n; n = n->pNext) {
        if (physdev_ext_struct_size(n->sType) > 16) n_pf++;
    }
    vbb_put_u32(&req, n_pf);
    for (const VkBaseInStructure *n = (const VkBaseInStructure *)pCreateInfo->pNext; n; n = n->pNext) {
        size_t ssz = physdev_ext_struct_size(n->sType);
        if (ssz > 16) {
            vbb_put_u32(&req, (uint32_t)n->sType);
            vbb_put_u32(&req, (uint32_t)(ssz - 16));
            vbb_put_bytes(&req, (const uint8_t *)n + 16, ssz - 16);
        }
    }

    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_DEVICE, &req, &rep, &rlen);
    vbb_free(&req);
    if (r != VK_SUCCESS || !rep) { free(rep); return r; }

    VkBridgeReader rd;
    vbr_init(&rd, rep, rlen);
    uint64_t host_id = vbr_u64(&rd);
    free(rep);
    if (rd.err || host_id == 0) return VK_ERROR_INITIALIZATION_FAILED;

    BridgeDevice *dev = (BridgeDevice *)calloc(1, sizeof(*dev));
    if (!dev) return VK_ERROR_OUT_OF_HOST_MEMORY;
    set_loader_magic_value(dev);
    dev->host_id = host_id;
    dev->phys_dev = pd;
    pthread_mutex_init(&dev->lock, NULL);
    pthread_mutex_init(&dev->stream_lock, NULL);
    dev->stream_sock = bridge_connect_raw();
    (void)vkb_tx_init(&dev->stream_tx, VKB_TX_BUF_SIZE);
    atomic_init(&dev->sent_seq, 0ull);
    atomic_init(&dev->flushed_seq, 0ull);
    atomic_init(&dev->acked_seq, 0ull);
    atomic_init(&dev->layout_destroy_gen, 0u);
    pthread_mutex_init(&dev->mem_lock, NULL);
    *pDevice = (VkDevice)dev;
    return VK_SUCCESS;
}

static void flush_all_queues(BridgeDevice *dev) {
    if (!dev) return;
    flush_dev_to_seq(dev, atomic_load_explicit(&dev->sent_seq, memory_order_acquire));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyDevice(VkDevice device, const VkAllocationCallbacks *pAllocator) {
    (void)pAllocator;
    if (!device) return;
    flush_tls_desc_updates();
    BridgeDevice *dev = (BridgeDevice *)device;
    flush_all_queues(dev);

    pthread_mutex_lock(&dev->lock);
    BridgeQueue *q = dev->queues;
    dev->queues = NULL;
    pthread_mutex_unlock(&dev->lock);
    while (q) {
        BridgeQueue *nx = q->next;
        free(q);
        q = nx;
    }

    pthread_mutex_lock(&dev->stream_lock);
    if (dev->stream_sock >= 0) {
        close(dev->stream_sock);
        dev->stream_sock = -1;
    }
    vkb_tx_free(&dev->stream_tx);
    vbb_free(&dev->submit_scratch);
    pthread_mutex_unlock(&dev->stream_lock);

    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    bridge_rpc(OP_DESTROY_DEVICE, &req, NULL, NULL);
    vbb_free(&req);

    pthread_mutex_destroy(&dev->stream_lock);
    pthread_mutex_destroy(&dev->lock);
    pthread_mutex_destroy(&dev->mem_lock);
    free(dev);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetDeviceQueue2(VkDevice device, const VkDeviceQueueInfo2 *pInfo, VkQueue *pQueue) {
    BridgeDevice *dev = (BridgeDevice *)device;
    pthread_mutex_lock(&dev->lock);
    for (BridgeQueue *q = dev->queues; q; q = q->next) {
        if (q->family_index == pInfo->queueFamilyIndex && q->queue_index == pInfo->queueIndex) {
            *pQueue = (VkQueue)q;
            pthread_mutex_unlock(&dev->lock);
            return;
        }
    }
    pthread_mutex_unlock(&dev->lock);

    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pInfo->flags);
    vbb_put_u32(&req, pInfo->queueFamilyIndex);
    vbb_put_u32(&req, pInfo->queueIndex);
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_GET_DEVICE_QUEUE, &req, &rep, &rlen);
    vbb_free(&req);
    if (r != VK_SUCCESS || !rep || rlen < 8) { free(rep); *pQueue = VK_NULL_HANDLE; return; }

    VkBridgeReader rd;
    vbr_init(&rd, rep, rlen);
    uint64_t qid = vbr_u64(&rd);
    free(rep);

    BridgeQueue *q = (BridgeQueue *)calloc(1, sizeof(*q));
    if (!q) { *pQueue = VK_NULL_HANDLE; return; }
    set_loader_magic_value(q);
    q->host_id = qid;
    q->device = dev;
    q->family_index = pInfo->queueFamilyIndex;
    q->queue_index = pInfo->queueIndex;

    pthread_mutex_lock(&dev->lock);
    q->next = dev->queues;
    dev->queues = q;
    pthread_mutex_unlock(&dev->lock);
    *pQueue = (VkQueue)q;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetDeviceQueue(VkDevice device, uint32_t queueFamilyIndex,
                    uint32_t queueIndex, VkQueue *pQueue) {
    VkDeviceQueueInfo2 qi = {
        .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_INFO_2,
        .queueFamilyIndex = queueFamilyIndex,
        .queueIndex = queueIndex,
    };
    cl_vkGetDeviceQueue2(device, &qi, pQueue);
}

/* Flush any active shadow-memfd / non-coherent coherent-requested dmabufs prior to GPU submit */
static void flush_coherent_mapped_mems(BridgeDevice *dev) {
    VkBridgeBuf shadow_req;
    vbb_init(&shadow_req);
    uint32_t shadow_cnt = 0;

    pthread_mutex_lock(&dev->mem_lock);
    for (BridgeMemory *m = dev->sync_mems; m; m = m->next) {
        if (!m->currently_mapped) continue;
        if (m->kind == VK_BRIDGE_MEM_DMABUF && !m->is_coherent && m->req_coherent && m->fd >= 0) {
            struct dma_buf_sync s = { .flags = DMA_BUF_SYNC_END | DMA_BUF_SYNC_WRITE };
            ioctl(m->fd, DMA_BUF_IOCTL_SYNC, &s);
            s.flags = DMA_BUF_SYNC_START | DMA_BUF_SYNC_WRITE;
            ioctl(m->fd, DMA_BUF_IOCTL_SYNC, &s);
        } else if (m->kind == VK_BRIDGE_MEM_SHADOW_MEMFD && m->req_coherent) {
            if (shadow_cnt == 0) {
                vbb_put_u64(&shadow_req, dev->host_id);
                vbb_put_u32(&shadow_req, 0); /* patched below */
            }
            vbb_put_u64(&shadow_req, m->host_id);
            vbb_put_u64(&shadow_req, m->mapped_offset);
            vbb_put_u64(&shadow_req, m->mapped_size);
            shadow_cnt++;
        }
    }
    pthread_mutex_unlock(&dev->mem_lock);

    if (shadow_cnt > 0 && !shadow_req.oom) {
        memcpy(shadow_req.data + 8, &shadow_cnt, 4);
        bridge_rpc(OP_FLUSH_SHADOW_MEMORY, &shadow_req, NULL, NULL);
    }
    vbb_free(&shadow_req);
}

typedef struct {
    BridgeCommandBuffer *local[16];
    BridgeCommandBuffer **items;
    uint32_t count, capacity;
} DirtyCommands;

static bool collect_dirty_cb(BridgeCommandBuffer *cb, DirtyCommands *list) {
    if (!cb || !cb->dirty) return true;
    for (uint32_t i = 0; i < list->count; i++) {
        if (list->items[i] == cb) return true;
    }
    /* Secondary dependencies must be uploaded before primary */
    for (uint32_t i = 0; i < cb->n_sec_deps; i++) {
        if (!collect_dirty_cb(cb->sec_deps[i], list)) return false;
    }
    if (list->count == list->capacity) {
        if (list->capacity > UINT32_MAX / 2) return false;
        uint32_t nc = list->capacity * 2;
        bool local = list->items == list->local;
        BridgeCommandBuffer **p = realloc(local ? NULL : list->items, nc * sizeof(*p));
        if (!p) return false;
        if (local) memcpy(p, list->local, sizeof(list->local));
        list->items = p;
        list->capacity = nc;
    }
    list->items[list->count++] = cb;
    return true;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkQueueSubmit(VkQueue queue, uint32_t submitCount,
                 const VkSubmitInfo *pSubmits, VkFence fence) {
    flush_tls_desc_updates();
    BridgeQueue *q = (BridgeQueue *)queue;
    BridgeDevice *dev = q->device;
    BridgeFence *bf = fence ? (BridgeFence *)u64_to_ptr((uint64_t)fence) : NULL;
    flush_coherent_mapped_mems(dev);

    /* Gather all dirty command buffers (secondary deps first).
     * All queues of `dev` share one unified FIFO `dev->stream_sock`, so cross-queue
     * semaphore dependencies are inherently ordered on the wire with zero OP_PINGs! */
    DirtyCommands dirty;
    dirty.items = dirty.local;
    dirty.count = 0;
    dirty.capacity = sizeof(dirty.local) / sizeof(dirty.local[0]);
    SubmitBlocks blocks;
    blocks.count = blocks.bytes = 0;
    SubmitBlocks *parts = dev->stream_sock >= 0 ? &blocks : NULL;
    VkResult r = VK_ERROR_OUT_OF_HOST_MEMORY;
    /* A simultaneous-use CB may be submitted on different queues. Its upload
     * and the transition to clean must be ordered by the same device FIFO. */
    pthread_mutex_lock(&dev->stream_lock);
    VkBridgeBuf req = dev->submit_scratch;
    for (uint32_t i = 0; i < submitCount; i++) {
        for (uint32_t j = 0; j < pSubmits[i].commandBufferCount; j++) {
            BridgeCommandBuffer *cb = (BridgeCommandBuffer *)pSubmits[i].pCommandBuffers[j];
            if (!collect_dirty_cb(cb, &dirty)) goto done;
        }
    }

    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, q->host_id);
    vbb_put_u64(&req, bf ? bf->host_id : 0ull);

    vbb_put_u32(&req, dirty.count);
    for (uint32_t i = 0; i < dirty.count; i++) {
        BridgeCommandBuffer *cb = dirty.items[i];
        vbb_put_u64(&req, cb->host_id);
        vbb_put_u32(&req, cb->begin_flags);
        vbb_put_u8(&req, cb->has_inh ? 1u : 0u);
        if (cb->has_inh) {
            vbb_put_u64(&req, (uint64_t)cb->inh.renderPass);
            vbb_put_u32(&req, cb->inh.subpass);
            vbb_put_u64(&req, (uint64_t)cb->inh.framebuffer);
            vbb_put_u32(&req, cb->inh.occlusionQueryEnable);
            vbb_put_u32(&req, cb->inh.queryFlags);
            vbb_put_u32(&req, cb->inh.pipelineStatistics);
        }
        /* Piggyback inline descriptor updates recorded for this CB right before stream replay! */
        vbb_put_u32(&req, cb->desc_write_count);
        if (cb->desc_write_count > 0u) {
            submit_put_block(&req, parts, &cb->desc_writes);
        }
        submit_put_block(&req, parts, &cb->stream);
        if (req.oom) goto done;
    }

    vbb_put_u32(&req, submitCount);
    for (uint32_t i = 0; i < submitCount; i++) {
        const VkSubmitInfo *si = &pSubmits[i];
        vbb_put_u32(&req, si->waitSemaphoreCount);
        for (uint32_t j = 0; j < si->waitSemaphoreCount; j++) {
            vbb_put_u64(&req, (uint64_t)si->pWaitSemaphores[j]);
            vbb_put_u32(&req, si->pWaitDstStageMask[j]);
        }
        vbb_put_u32(&req, si->commandBufferCount);
        for (uint32_t j = 0; j < si->commandBufferCount; j++) {
            BridgeCommandBuffer *cb = (BridgeCommandBuffer *)si->pCommandBuffers[j];
            vbb_put_u64(&req, cb->host_id);
        }
        vbb_put_u32(&req, si->signalSemaphoreCount);
        for (uint32_t j = 0; j < si->signalSemaphoreCount; j++) {
            vbb_put_u64(&req, (uint64_t)si->pSignalSemaphores[j]);
        }
        const VkTimelineSemaphoreSubmitInfo *tsi = (const VkTimelineSemaphoreSubmitInfo *)
            find_pnext(si->pNext, VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO);
        vbb_put_u8(&req, tsi ? 1u : 0u);
        if (tsi) {
            vbb_put_u32(&req, tsi->waitSemaphoreValueCount);
            for (uint32_t j = 0; j < tsi->waitSemaphoreValueCount; j++)
                vbb_put_u64(&req, tsi->pWaitSemaphoreValues ? tsi->pWaitSemaphoreValues[j] : 0ull);
            vbb_put_u32(&req, tsi->signalSemaphoreValueCount);
            for (uint32_t j = 0; j < tsi->signalSemaphoreValueCount; j++)
                vbb_put_u64(&req, tsi->pSignalSemaphoreValues ? tsi->pSignalSemaphoreValues[j] : 0ull);
        }
    }

    /* Always pipeline OP_QUEUE_SUBMIT (NO_REPLY) on unified dev->stream_sock with flush_now=true
     * so preceding buffered NO_REPLY ops coalesce into the same sendmsg() and GPU starts immediately.
     * Trailing 8-byte stream_seq is patched under stream_lock so OP_WAIT_FOR_FENCES can sync
     * in-process on the host without an extra OP_PING round-trip. */
    size_t seq_off = req.len;
    vbb_put_u64(&req, 0ull);
    uint64_t seq = 0ull;
    r = bridge_dev_send_locked(dev, OP_QUEUE_SUBMIT, &req, seq_off, true, &seq, parts);
    if (r == VK_SUCCESS) {
        for (uint32_t i = 0; i < dirty.count; ++i) {
            BridgeCommandBuffer *cb = dirty.items[i];
            vbb_reset(&cb->desc_writes);
            cb->desc_write_count = 0u;
            cb->dirty = false;
            cb->uploaded_gen = cb->generation;
        }
        if (bf) atomic_store_explicit(&bf->last_seq, seq, memory_order_release);
    }
done:
    if (req.cap > VKB_TX_BUF_SIZE) vbb_free(&req);
    vbb_reset(&req);
    dev->submit_scratch = req;
    pthread_mutex_unlock(&dev->stream_lock);
    if (dirty.items != dirty.local) free(dirty.items);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkQueueWaitIdle(VkQueue queue) {
    flush_tls_desc_updates();
    BridgeQueue *q = (BridgeQueue *)queue;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, q->host_id);
    VkResult r = bridge_dev_stream_rpc(q->device, OP_QUEUE_WAIT_IDLE, &req, NULL, NULL);
    vbb_free(&req);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkDeviceWaitIdle(VkDevice device) {
    flush_tls_desc_updates();
    BridgeDevice *dev = (BridgeDevice *)device;
    flush_all_queues(dev);
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    VkResult r = bridge_rpc(OP_DEVICE_WAIT_IDLE, &req, NULL, NULL);
    vbb_free(&req);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateFence(VkDevice device, const VkFenceCreateInfo *pCI,
                 const VkAllocationCallbacks *pAlloc, VkFence *pFence) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI ? pCI->flags : 0u);
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_FENCE, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        uint64_t fid = vbr_u64(&rd);
        BridgeFence *bf = (BridgeFence *)calloc(1, sizeof(*bf));
        if (!bf) { free(rep); return VK_ERROR_OUT_OF_HOST_MEMORY; }
        bf->host_id = fid;
        bf->device = dev;
        atomic_init(&bf->last_seq, 0ull);
        *pFence = (VkFence)ptr_to_u64(bf);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyFence(VkDevice device, VkFence fence, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!fence) return;
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeFence *bf = (BridgeFence *)u64_to_ptr((uint64_t)fence);
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, bf->host_id);
    bridge_dev_send_noreply(dev, OP_DESTROY_FENCE, &req);
    vbb_free(&req);
    free(bf);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkResetFences(VkDevice device, uint32_t fenceCount, const VkFence *pFences) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, fenceCount);
    for (uint32_t i = 0; i < fenceCount; i++) {
        BridgeFence *bf = (BridgeFence *)u64_to_ptr((uint64_t)pFences[i]);
        vbb_put_u64(&req, bf ? bf->host_id : 0ull);
    }
    size_t seq_off = req.len;
    vbb_put_u64(&req, 0ull);
    uint64_t seq = 0ull;
    VkResult r = bridge_dev_send_noreply_seq(dev, OP_RESET_FENCES, &req, seq_off, false, &seq);
    for (uint32_t i = 0; i < fenceCount; i++) {
        BridgeFence *bf = (BridgeFence *)u64_to_ptr((uint64_t)pFences[i]);
        if (bf) atomic_store_explicit(&bf->last_seq, seq, memory_order_release);
    }
    vbb_free(&req);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkGetFenceStatus(VkDevice device, VkFence fence) {
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeFence *bf = (BridgeFence *)u64_to_ptr((uint64_t)fence);
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, bf ? bf->host_id : 0ull);
    uint64_t fseq = bf ? atomic_load_explicit(&bf->last_seq, memory_order_acquire) : 0ull;
    VkResult r;
    if (fseq > 0ull && atomic_load_explicit(&dev->acked_seq, memory_order_acquire) < fseq) {
        r = bridge_dev_stream_rpc(dev, OP_GET_FENCE_STATUS, &req, NULL, NULL);
    } else {
        r = bridge_rpc(OP_GET_FENCE_STATUS, &req, NULL, NULL);
    }
    vbb_free(&req);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkWaitForFences(VkDevice device, uint32_t fenceCount, const VkFence *pFences,
                   VkBool32 waitAll, uint64_t timeout) {
    BridgeDevice *dev = (BridgeDevice *)device;
    uint64_t max_seq = 0ull;
    for (uint32_t i = 0; i < fenceCount; i++) {
        BridgeFence *bf = (BridgeFence *)u64_to_ptr((uint64_t)pFences[i]);
        if (bf) {
            uint64_t s = atomic_load_explicit(&bf->last_seq, memory_order_acquire);
            if (s > max_seq) max_seq = s;
        }
    }
    uint64_t wait_seq = 0ull;
    if (max_seq > 0ull && dev->stream_sock >= 0) {
        /* Ensure bytes up to max_seq are flushed into the kernel socket (no-op for OP_QUEUE_SUBMIT),
         * then let the host wait in-process on stream_done_seq >= wait_seq (zero OP_PING RTT!). */
        bridge_dev_flush_tx_to_seq(dev, max_seq);
        if (atomic_load_explicit(&dev->acked_seq, memory_order_acquire) < max_seq) {
            wait_seq = max_seq;
        }
    }
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, fenceCount);
    for (uint32_t i = 0; i < fenceCount; i++) {
        BridgeFence *bf = (BridgeFence *)u64_to_ptr((uint64_t)pFences[i]);
        vbb_put_u64(&req, bf ? bf->host_id : 0ull);
    }
    vbb_put_u32(&req, waitAll);
    vbb_put_u64(&req, timeout);
    vbb_put_u64(&req, wait_seq);
    VkResult r = bridge_rpc(OP_WAIT_FOR_FENCES, &req, NULL, NULL);
    vbb_free(&req);
    if (r == VK_SUCCESS && wait_seq > 0ull) {
        bridge_dev_note_acked(dev, wait_seq);
    }
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateSemaphore(VkDevice device, const VkSemaphoreCreateInfo *pCI,
                     const VkAllocationCallbacks *pAlloc, VkSemaphore *pSemaphore) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    const VkSemaphoreTypeCreateInfo *stci = (const VkSemaphoreTypeCreateInfo *)
        (pCI ? find_pnext(pCI->pNext, VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO) : NULL);
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI ? pCI->flags : 0u);
    vbb_put_u32(&req, stci ? (uint32_t)stci->semaphoreType : (uint32_t)VK_SEMAPHORE_TYPE_BINARY);
    vbb_put_u64(&req, stci ? stci->initialValue : 0ull);
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_SEMAPHORE, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pSemaphore = (VkSemaphore)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroySemaphore(VkDevice device, VkSemaphore semaphore, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!semaphore) return;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, (uint64_t)semaphore);
    bridge_dev_send_noreply(dev, OP_DESTROY_SEMAPHORE, &req);
    vbb_free(&req);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkGetSemaphoreCounterValue(VkDevice device, VkSemaphore semaphore, uint64_t *pValue) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, (uint64_t)semaphore);
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    VkResult r;
    if (atomic_load_explicit(&dev->acked_seq, memory_order_acquire) <
        atomic_load_explicit(&dev->sent_seq, memory_order_acquire)) {
        r = bridge_dev_stream_rpc(dev, OP_GET_SEMAPHORE_COUNTER_VALUE, &req, &rep, &rlen);
    } else {
        r = bridge_rpc(OP_GET_SEMAPHORE_COUNTER_VALUE, &req, &rep, &rlen);
    }
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pValue = vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkWaitSemaphores(VkDevice device, const VkSemaphoreWaitInfo *pWaitInfo, uint64_t timeout) {
    BridgeDevice *dev = (BridgeDevice *)device;
    flush_all_queues(dev);
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pWaitInfo->flags);
    vbb_put_u32(&req, pWaitInfo->semaphoreCount);
    for (uint32_t i = 0; i < pWaitInfo->semaphoreCount; i++) {
        vbb_put_u64(&req, (uint64_t)pWaitInfo->pSemaphores[i]);
        vbb_put_u64(&req, pWaitInfo->pValues[i]);
    }
    vbb_put_u64(&req, timeout);
    VkResult r = bridge_rpc(OP_WAIT_SEMAPHORES, &req, NULL, NULL);
    vbb_free(&req);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkSignalSemaphore(VkDevice device, const VkSemaphoreSignalInfo *pSignalInfo) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, (uint64_t)pSignalInfo->semaphore);
    vbb_put_u64(&req, pSignalInfo->value);
    VkResult r = bridge_rpc(OP_SIGNAL_SEMAPHORE, &req, NULL, NULL);
    vbb_free(&req);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateEvent(VkDevice device, const VkEventCreateInfo *pCI,
                 const VkAllocationCallbacks *pAlloc, VkEvent *pEvent) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI ? pCI->flags : 0u);
    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_EVENT, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pEvent = (VkEvent)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyEvent(VkDevice device, VkEvent event, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!event) return;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)event);
    bridge_dev_send_noreply(dev, OP_DESTROY_EVENT, &req);
    vbb_free(&req);
}

static VKAPI_ATTR VkResult VKAPI_CALL cl_vkGetEventStatus(VkDevice device, VkEvent event) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)event);
    VkResult r;
    if (atomic_load_explicit(&dev->acked_seq, memory_order_acquire) <
        atomic_load_explicit(&dev->sent_seq, memory_order_acquire)) {
        r = bridge_dev_stream_rpc(dev, OP_GET_EVENT_STATUS, &req, NULL, NULL);
    } else {
        r = bridge_rpc(OP_GET_EVENT_STATUS, &req, NULL, NULL);
    }
    vbb_free(&req);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL cl_vkSetEvent(VkDevice device, VkEvent event) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)event);
    VkResult r = bridge_dev_send_noreply(dev, OP_SET_EVENT, &req);
    vbb_free(&req);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL cl_vkResetEvent(VkDevice device, VkEvent event) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)event);
    VkResult r = bridge_dev_send_noreply(dev, OP_RESET_EVENT, &req);
    vbb_free(&req);
    return r;
}

/* ---------- Memory & Resources Implementation ---------- */

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkAllocateMemory(VkDevice device, const VkMemoryAllocateInfo *pAI,
                    const VkAllocationCallbacks *pAlloc, VkDeviceMemory *pMemory) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    const VkMemoryDedicatedAllocateInfo *ded = (const VkMemoryDedicatedAllocateInfo *)
        find_pnext(pAI->pNext, VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO);
    const VkMemoryAllocateFlagsInfo *fi = (const VkMemoryAllocateFlagsInfo *)
        find_pnext(pAI->pNext, VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO);
    const VkExportMemoryAllocateInfo *exp_info = (const VkExportMemoryAllocateInfo *)
        find_pnext(pAI->pNext, VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO);
    const VkImportMemoryFdInfoKHR *imp_info = (const VkImportMemoryFdInfoKHR *)
        find_pnext(pAI->pNext, VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR);

    uint32_t export_handle_types = exp_info ? (uint32_t)exp_info->handleTypes : 0u;
    uint32_t import_handle_type = (imp_info && imp_info->handleType != 0)
                                      ? (uint32_t)imp_info->handleType
                                      : 0u;
    int import_fd = (import_handle_type != 0u) ? imp_info->fd : -1;
    if (export_handle_types != 0u &&
        (export_handle_types & ~VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT) != 0u) {
        return VK_ERROR_INVALID_EXTERNAL_HANDLE;
    }
    if (import_handle_type != 0u &&
        (import_handle_type != VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT || import_fd < 0)) {
        return VK_ERROR_INVALID_EXTERNAL_HANDLE;
    }

    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, pAI->allocationSize);
    vbb_put_u32(&req, pAI->memoryTypeIndex);
    vbb_put_u64(&req, ded ? (uint64_t)ded->image : 0ull);
    vbb_put_u64(&req, ded ? (uint64_t)ded->buffer : 0ull);
    vbb_put_u32(&req, fi ? fi->flags : 0u);
    vbb_put_u32(&req, export_handle_types);
    vbb_put_u32(&req, import_handle_type);

    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    int fds[VK_BRIDGE_MAX_FDS];
    uint32_t nfds = 0;
    const int *send_fds = (import_fd >= 0) ? &import_fd : NULL;
    uint32_t send_nfds = (import_fd >= 0) ? 1u : 0u;
    VkResult r = bridge_rpc_send_recv_fds(OP_ALLOCATE_MEMORY, &req, send_fds, send_nfds,
                                          &rep, &rlen, fds, &nfds, 1);
    if (r == VK_ERROR_OUT_OF_DEVICE_MEMORY || r == VK_ERROR_OUT_OF_HOST_MEMORY) {
        free(rep); rep = NULL; rlen = 0;
        for (uint32_t i = 0; i < nfds; i++) close(fds[i]);
        nfds = 0;
        flush_all_queues(dev);
        r = bridge_rpc_send_recv_fds(OP_ALLOCATE_MEMORY, &req, send_fds, send_nfds,
                                     &rep, &rlen, fds, &nfds, 1);
    }
    vbb_free(&req);
    if (r != VK_SUCCESS || !rep) {
        free(rep);
        for (uint32_t i = 0; i < nfds; i++) close(fds[i]);
        return r;
    }
    /* Per Vulkan spec, successful VkImportMemoryFdInfoKHR takes ownership of the caller's fd. */
    if (import_fd >= 0) {
        close(import_fd);
    }

    VkBridgeReader rd;
    vbr_init(&rd, rep, rlen);
    uint64_t mem_id = vbr_u64(&rd);
    uint32_t kind = vbr_u32(&rd);
    uint32_t is_coh = vbr_u32(&rd);
    uint32_t req_coh = vbr_u32(&rd);
    uint64_t map_size = vbr_u64(&rd);
    free(rep);

    BridgeMemory *m = (BridgeMemory *)calloc(1, sizeof(*m));
    if (!m) {
        for (uint32_t i = 0; i < nfds; i++) close(fds[i]);
        return VK_ERROR_OUT_OF_HOST_MEMORY;
    }
    m->host_id = mem_id;
    m->device = dev;
    m->kind = kind;
    m->is_coherent = is_coh != 0;
    m->req_coherent = req_coh != 0;
    m->fd = (nfds >= 1) ? fds[0] : -1;
    for (uint32_t i = 1; i < nfds; i++) close(fds[i]);
    m->size = pAI->allocationSize;
    m->map_size = map_size ? map_size : pAI->allocationSize;

    if (m->kind == VK_BRIDGE_MEM_SHADOW_MEMFD ||
        (m->kind == VK_BRIDGE_MEM_DMABUF && !m->is_coherent && m->req_coherent)) {
        pthread_mutex_lock(&dev->mem_lock);
        m->next = dev->sync_mems;
        if (dev->sync_mems) dev->sync_mems->prev = m;
        dev->sync_mems = m;
        pthread_mutex_unlock(&dev->mem_lock);
    }

    *pMemory = (VkDeviceMemory)ptr_to_u64(m);
    return VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkFreeMemory(VkDevice device, VkDeviceMemory memory, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!memory) return;
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeMemory *m = (BridgeMemory *)u64_to_ptr((uint64_t)memory);

    pthread_mutex_lock(&dev->mem_lock);
    if (m->prev) m->prev->next = m->next;
    else if (dev->sync_mems == m) dev->sync_mems = m->next;
    if (m->next) m->next->prev = m->prev;
    pthread_mutex_unlock(&dev->mem_lock);

    if (m->base_map) {
        munmap(m->base_map, (size_t)m->map_size);
        m->base_map = NULL;
    }
    if (m->fd >= 0) {
        close(m->fd);
        m->fd = -1;
    }

    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, m->host_id);
    bridge_dev_send_noreply(dev, OP_FREE_MEMORY, &req);
    vbb_free(&req);
    free(m);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkMapMemory(VkDevice device, VkDeviceMemory memory,
               VkDeviceSize offset, VkDeviceSize size,
               VkMemoryMapFlags flags, void **ppData) {
    (void)flags;
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeMemory *m = (BridgeMemory *)u64_to_ptr((uint64_t)memory);
    if (!m || m->kind == VK_BRIDGE_MEM_OPAQUE || m->fd < 0)
        return VK_ERROR_MEMORY_MAP_FAILED;

    VkDeviceSize actual = (size == VK_WHOLE_SIZE) ? (m->size - offset) : size;
    if (!m->base_map) {
        void *p = mmap(NULL, (size_t)m->map_size, PROT_READ | PROT_WRITE, MAP_SHARED, m->fd, 0);
        if (p == MAP_FAILED) return VK_ERROR_MEMORY_MAP_FAILED;
        m->base_map = p;
    }

    if (m->kind == VK_BRIDGE_MEM_DMABUF && !m->is_coherent) {
        struct dma_buf_sync s = { .flags = DMA_BUF_SYNC_START | DMA_BUF_SYNC_RW };
        ioctl(m->fd, DMA_BUF_IOCTL_SYNC, &s);
    } else if (m->kind == VK_BRIDGE_MEM_SHADOW_MEMFD) {
        VkBridgeBuf req;
        vbb_init(&req);
        vbb_put_u64(&req, dev->host_id);
        vbb_put_u32(&req, 1u);
        vbb_put_u64(&req, m->host_id);
        vbb_put_u64(&req, offset);
        vbb_put_u64(&req, actual);
        bridge_rpc(OP_INVALIDATE_SHADOW_MEMORY, &req, NULL, NULL);
        vbb_free(&req);
    }

    m->currently_mapped = true;
    m->mapped_offset = offset;
    m->mapped_size = actual;
    *ppData = (uint8_t *)m->base_map + offset;
    return VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkUnmapMemory(VkDevice device, VkDeviceMemory memory) {
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeMemory *m = (BridgeMemory *)u64_to_ptr((uint64_t)memory);
    if (!m || !m->currently_mapped) return;

    if (m->kind == VK_BRIDGE_MEM_DMABUF && !m->is_coherent && m->fd >= 0) {
        struct dma_buf_sync s = { .flags = DMA_BUF_SYNC_END | DMA_BUF_SYNC_RW };
        ioctl(m->fd, DMA_BUF_IOCTL_SYNC, &s);
    } else if (m->kind == VK_BRIDGE_MEM_SHADOW_MEMFD) {
        VkBridgeBuf req;
        vbb_init(&req);
        vbb_put_u64(&req, dev->host_id);
        vbb_put_u32(&req, 1u);
        vbb_put_u64(&req, m->host_id);
        vbb_put_u64(&req, m->mapped_offset);
        vbb_put_u64(&req, m->mapped_size);
        bridge_rpc(OP_FLUSH_SHADOW_MEMORY, &req, NULL, NULL);
        vbb_free(&req);
    }
    m->currently_mapped = false;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkFlushMappedMemoryRanges(VkDevice device, uint32_t rangeCount,
                             const VkMappedMemoryRange *pRanges) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf sreq;
    vbb_init(&sreq);
    uint32_t scnt = 0;

    for (uint32_t i = 0; i < rangeCount; i++) {
        BridgeMemory *m = (BridgeMemory *)u64_to_ptr((uint64_t)pRanges[i].memory);
        if (!m) continue;
        if (m->kind == VK_BRIDGE_MEM_DMABUF && !m->is_coherent && m->fd >= 0) {
            struct dma_buf_sync s = { .flags = DMA_BUF_SYNC_END | DMA_BUF_SYNC_WRITE };
            ioctl(m->fd, DMA_BUF_IOCTL_SYNC, &s);
            s.flags = DMA_BUF_SYNC_START | DMA_BUF_SYNC_WRITE;
            ioctl(m->fd, DMA_BUF_IOCTL_SYNC, &s);
        } else if (m->kind == VK_BRIDGE_MEM_SHADOW_MEMFD) {
            if (scnt == 0) { vbb_put_u64(&sreq, dev->host_id); vbb_put_u32(&sreq, 0); }
            VkDeviceSize sz = (pRanges[i].size == VK_WHOLE_SIZE)
                                  ? (m->size - pRanges[i].offset)
                                  : pRanges[i].size;
            vbb_put_u64(&sreq, m->host_id);
            vbb_put_u64(&sreq, pRanges[i].offset);
            vbb_put_u64(&sreq, sz);
            scnt++;
        }
    }
    VkResult r = VK_SUCCESS;
    if (scnt > 0 && !sreq.oom) {
        memcpy(sreq.data + 8, &scnt, 4);
        r = bridge_rpc(OP_FLUSH_SHADOW_MEMORY, &sreq, NULL, NULL);
    }
    vbb_free(&sreq);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkInvalidateMappedMemoryRanges(VkDevice device, uint32_t rangeCount,
                                  const VkMappedMemoryRange *pRanges) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf sreq;
    vbb_init(&sreq);
    uint32_t scnt = 0;

    for (uint32_t i = 0; i < rangeCount; i++) {
        BridgeMemory *m = (BridgeMemory *)u64_to_ptr((uint64_t)pRanges[i].memory);
        if (!m) continue;
        if (m->kind == VK_BRIDGE_MEM_DMABUF && !m->is_coherent && m->fd >= 0) {
            struct dma_buf_sync s = { .flags = DMA_BUF_SYNC_END | DMA_BUF_SYNC_READ };
            ioctl(m->fd, DMA_BUF_IOCTL_SYNC, &s);
            s.flags = DMA_BUF_SYNC_START | DMA_BUF_SYNC_READ;
            ioctl(m->fd, DMA_BUF_IOCTL_SYNC, &s);
        } else if (m->kind == VK_BRIDGE_MEM_SHADOW_MEMFD) {
            if (scnt == 0) { vbb_put_u64(&sreq, dev->host_id); vbb_put_u32(&sreq, 0); }
            VkDeviceSize sz = (pRanges[i].size == VK_WHOLE_SIZE)
                                  ? (m->size - pRanges[i].offset)
                                  : pRanges[i].size;
            vbb_put_u64(&sreq, m->host_id);
            vbb_put_u64(&sreq, pRanges[i].offset);
            vbb_put_u64(&sreq, sz);
            scnt++;
        }
    }
    VkResult r = VK_SUCCESS;
    if (scnt > 0 && !sreq.oom) {
        memcpy(sreq.data + 8, &scnt, 4);
        r = bridge_rpc(OP_INVALIDATE_SHADOW_MEMORY, &sreq, NULL, NULL);
    }
    vbb_free(&sreq);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetDeviceMemoryCommitment(VkDevice device, VkDeviceMemory memory,
                               VkDeviceSize *pCommittedMemoryInBytes) {
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeMemory *m = (BridgeMemory *)u64_to_ptr((uint64_t)memory);
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, m ? m->host_id : 0ull);
    uint8_t *rep = NULL; uint32_t rlen = 0;
    *pCommittedMemoryInBytes = 0;
    if (bridge_rpc(OP_GET_DEVICE_MEMORY_COMMITMENT, &req, &rep, &rlen) == VK_SUCCESS && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pCommittedMemoryInBytes = vbr_u64(&rd);
    }
    vbb_free(&req); free(rep);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkGetMemoryFdKHR(VkDevice device, const VkMemoryGetFdInfoKHR *pGetFdInfo, int *pFd) {
    if (!pGetFdInfo || !pFd) return VK_ERROR_INITIALIZATION_FAILED;
    *pFd = -1;
    if (pGetFdInfo->handleType != VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT) {
        return VK_ERROR_INVALID_EXTERNAL_HANDLE;
    }
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeMemory *m = (BridgeMemory *)u64_to_ptr((uint64_t)pGetFdInfo->memory);
    if (!m) return VK_ERROR_INVALID_EXTERNAL_HANDLE;

    VkBridgeBuf req;
    vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, m->host_id);
    vbb_put_u32(&req, (uint32_t)pGetFdInfo->handleType);

    uint8_t *rep = NULL;
    uint32_t rlen = 0;
    int fds[VK_BRIDGE_MAX_FDS];
    uint32_t nfds = 0;
    VkResult r = bridge_rpc_with_fds(OP_GET_MEMORY_FD, &req, &rep, &rlen, fds, &nfds, 1);
    vbb_free(&req);
    free(rep);
    if (r != VK_SUCCESS || nfds < 1u || fds[0] < 0) {
        for (uint32_t i = 0; i < nfds; i++) close(fds[i]);
        return r != VK_SUCCESS ? r : VK_ERROR_OUT_OF_HOST_MEMORY;
    }
    *pFd = fds[0];
    for (uint32_t i = 1; i < nfds; i++) close(fds[i]);
    return VK_SUCCESS;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkGetMemoryFdPropertiesKHR(VkDevice device, VkExternalMemoryHandleTypeFlagBits handleType,
                              int fd, VkMemoryFdPropertiesKHR *pMemoryFdProperties) {
    (void)device; (void)handleType; (void)fd;
    if (pMemoryFdProperties) pMemoryFdProperties->memoryTypeBits = 0u;
    return VK_ERROR_INVALID_EXTERNAL_HANDLE;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateBuffer(VkDevice device, const VkBufferCreateInfo *pCI,
                  const VkAllocationCallbacks *pAlloc, VkBuffer *pBuffer) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    const VkExternalMemoryBufferCreateInfo *em = (const VkExternalMemoryBufferCreateInfo *)
        find_pnext(pCI->pNext, VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_BUFFER_CREATE_INFO);
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI->flags);
    vbb_put_u64(&req, pCI->size);
    vbb_put_u32(&req, pCI->usage);
    vbb_put_u32(&req, (uint32_t)pCI->sharingMode);
    uint32_t qfc = (pCI->sharingMode == VK_SHARING_MODE_CONCURRENT) ? pCI->queueFamilyIndexCount : 0u;
    vbb_put_u32(&req, qfc);
    for (uint32_t i = 0; i < qfc; i++) vbb_put_u32(&req, pCI->pQueueFamilyIndices[i]);
    vbb_put_u32(&req, em ? (uint32_t)em->handleTypes : 0u);
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_BUFFER, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pBuffer = (VkBuffer)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyBuffer(VkDevice device, VkBuffer buffer, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!buffer) return;
    flush_tls_desc_updates();
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)buffer);
    bridge_dev_send_noreply(dev, OP_DESTROY_BUFFER, &req);
    vbb_free(&req);
}

static void get_buf_mem_reqs_common(VkDevice device, VkBuffer buffer,
                                    VkMemoryRequirements *pMR,
                                    VkMemoryDedicatedRequirements *pDed) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)buffer);
    uint8_t *rep = NULL; uint32_t rlen = 0;
    if (bridge_rpc(OP_GET_BUFFER_MEMORY_REQS, &req, &rep, &rlen) == VK_SUCCESS && rep) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        vbr_get_bytes(&rd, pMR, sizeof(*pMR));
        uint32_t pref = vbr_u32(&rd);
        uint32_t reqd = vbr_u32(&rd);
        if (pDed) {
            pDed->prefersDedicatedAllocation = pref;
            pDed->requiresDedicatedAllocation = reqd;
        }
    }
    vbb_free(&req); free(rep);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetBufferMemoryRequirements(VkDevice device, VkBuffer buffer, VkMemoryRequirements *pMR) {
    get_buf_mem_reqs_common(device, buffer, pMR, NULL);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetBufferMemoryRequirements2(VkDevice device,
                                  const VkBufferMemoryRequirementsInfo2 *pInfo,
                                  VkMemoryRequirements2 *pMR2) {
    VkMemoryDedicatedRequirements *ded = (VkMemoryDedicatedRequirements *)
        find_pnext_mut(pMR2->pNext, VK_STRUCTURE_TYPE_MEMORY_DEDICATED_REQUIREMENTS);
    get_buf_mem_reqs_common(device, pInfo->buffer, &pMR2->memoryRequirements, ded);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkBindBufferMemory2(VkDevice device, uint32_t bindInfoCount,
                       const VkBindBufferMemoryInfo *pBindInfos) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, bindInfoCount);
    for (uint32_t i = 0; i < bindInfoCount; i++) {
        BridgeMemory *m = (BridgeMemory *)u64_to_ptr((uint64_t)pBindInfos[i].memory);
        vbb_put_u64(&req, (uint64_t)pBindInfos[i].buffer);
        vbb_put_u64(&req, m ? m->host_id : 0ull);
        vbb_put_u64(&req, pBindInfos[i].memoryOffset);
    }
    VkResult r = bridge_rpc(OP_BIND_BUFFER_MEMORY, &req, NULL, NULL);
    vbb_free(&req);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkBindBufferMemory(VkDevice device, VkBuffer buffer, VkDeviceMemory memory, VkDeviceSize offset) {
    VkBindBufferMemoryInfo bi = {
        .sType = VK_STRUCTURE_TYPE_BIND_BUFFER_MEMORY_INFO,
        .buffer = buffer, .memory = memory, .memoryOffset = offset,
    };
    return cl_vkBindBufferMemory2(device, 1, &bi);
}

static VKAPI_ATTR VkDeviceAddress VKAPI_CALL
cl_vkGetBufferDeviceAddress(VkDevice device, const VkBufferDeviceAddressInfo *pInfo) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)pInfo->buffer);
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkDeviceAddress addr = 0;
    if (bridge_rpc(OP_GET_BUFFER_DEVICE_ADDRESS, &req, &rep, &rlen) == VK_SUCCESS && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        addr = vbr_u64(&rd);
    }
    vbb_free(&req); free(rep);
    return addr;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateBufferView(VkDevice device, const VkBufferViewCreateInfo *pCI,
                      const VkAllocationCallbacks *pAlloc, VkBufferView *pView) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI->flags);
    vbb_put_u64(&req, (uint64_t)pCI->buffer);
    vbb_put_u32(&req, (uint32_t)pCI->format);
    vbb_put_u64(&req, pCI->offset);
    vbb_put_u64(&req, pCI->range);
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_BUFFER_VIEW, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pView = (VkBufferView)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyBufferView(VkDevice device, VkBufferView view, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!view) return;
    flush_tls_desc_updates();
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)view);
    bridge_dev_send_noreply(dev, OP_DESTROY_BUFFER_VIEW, &req);
    vbb_free(&req);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateImage(VkDevice device, const VkImageCreateInfo *pCI,
                 const VkAllocationCallbacks *pAlloc, VkImage *pImage) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    const VkImageFormatListCreateInfo *fl = (const VkImageFormatListCreateInfo *)
        find_pnext(pCI->pNext, VK_STRUCTURE_TYPE_IMAGE_FORMAT_LIST_CREATE_INFO);
    const VkImageStencilUsageCreateInfo *su = (const VkImageStencilUsageCreateInfo *)
        find_pnext(pCI->pNext, VK_STRUCTURE_TYPE_IMAGE_STENCIL_USAGE_CREATE_INFO);
    const VkExternalMemoryImageCreateInfo *em = (const VkExternalMemoryImageCreateInfo *)
        find_pnext(pCI->pNext, VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO);

    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI->flags);
    vbb_put_u32(&req, (uint32_t)pCI->imageType);
    vbb_put_u32(&req, (uint32_t)pCI->format);
    vbb_put_bytes(&req, &pCI->extent, sizeof(pCI->extent));
    vbb_put_u32(&req, pCI->mipLevels);
    vbb_put_u32(&req, pCI->arrayLayers);
    vbb_put_u32(&req, (uint32_t)pCI->samples);
    vbb_put_u32(&req, (uint32_t)pCI->tiling);
    vbb_put_u32(&req, pCI->usage);
    vbb_put_u32(&req, (uint32_t)pCI->sharingMode);
    uint32_t qfc = (pCI->sharingMode == VK_SHARING_MODE_CONCURRENT) ? pCI->queueFamilyIndexCount : 0u;
    vbb_put_u32(&req, qfc);
    for (uint32_t i = 0; i < qfc; i++) vbb_put_u32(&req, pCI->pQueueFamilyIndices[i]);
    vbb_put_u32(&req, (uint32_t)pCI->initialLayout);
    vbb_put_u32(&req, fl ? fl->viewFormatCount : 0u);
    if (fl && fl->viewFormatCount) {
        for (uint32_t i = 0; i < fl->viewFormatCount; i++)
            vbb_put_u32(&req, (uint32_t)fl->pViewFormats[i]);
    }
    vbb_put_u8(&req, su ? 1u : 0u);
    vbb_put_u32(&req, su ? su->stencilUsage : 0u);
    vbb_put_u32(&req, em ? (uint32_t)em->handleTypes : 0u);

    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_IMAGE, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pImage = (VkImage)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyImage(VkDevice device, VkImage image, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!image) return;
    flush_tls_desc_updates();
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)image);
    bridge_dev_send_noreply(dev, OP_DESTROY_IMAGE, &req);
    vbb_free(&req);
}

static void get_img_mem_reqs_common(VkDevice device, VkImage image,
                                    VkMemoryRequirements *pMR,
                                    VkMemoryDedicatedRequirements *pDed) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)image);
    uint8_t *rep = NULL; uint32_t rlen = 0;
    if (bridge_rpc(OP_GET_IMAGE_MEMORY_REQS, &req, &rep, &rlen) == VK_SUCCESS && rep) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        vbr_get_bytes(&rd, pMR, sizeof(*pMR));
        uint32_t pref = vbr_u32(&rd);
        uint32_t reqd = vbr_u32(&rd);
        if (pDed) {
            pDed->prefersDedicatedAllocation = pref;
            pDed->requiresDedicatedAllocation = reqd;
        }
    }
    vbb_free(&req); free(rep);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetImageMemoryRequirements(VkDevice device, VkImage image, VkMemoryRequirements *pMR) {
    get_img_mem_reqs_common(device, image, pMR, NULL);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetImageMemoryRequirements2(VkDevice device,
                                 const VkImageMemoryRequirementsInfo2 *pInfo,
                                 VkMemoryRequirements2 *pMR2) {
    VkMemoryDedicatedRequirements *ded = (VkMemoryDedicatedRequirements *)
        find_pnext_mut(pMR2->pNext, VK_STRUCTURE_TYPE_MEMORY_DEDICATED_REQUIREMENTS);
    get_img_mem_reqs_common(device, pInfo->image, &pMR2->memoryRequirements, ded);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetImageSubresourceLayout(VkDevice device, VkImage image,
                               const VkImageSubresource *pSub,
                               VkSubresourceLayout *pLayout) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, (uint64_t)image);
    vbb_put_bytes(&req, pSub, sizeof(*pSub));
    uint8_t *rep = NULL; uint32_t rlen = 0;
    memset(pLayout, 0, sizeof(*pLayout));
    if (bridge_rpc(OP_GET_IMAGE_SUBRESOURCE_LAYOUT, &req, &rep, &rlen) == VK_SUCCESS &&
        rlen >= sizeof(*pLayout)) {
        memcpy(pLayout, rep, sizeof(*pLayout));
    }
    vbb_free(&req); free(rep);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkBindImageMemory2(VkDevice device, uint32_t bindInfoCount,
                      const VkBindImageMemoryInfo *pBindInfos) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, bindInfoCount);
    for (uint32_t i = 0; i < bindInfoCount; i++) {
        BridgeMemory *m = (BridgeMemory *)u64_to_ptr((uint64_t)pBindInfos[i].memory);
        vbb_put_u64(&req, (uint64_t)pBindInfos[i].image);
        vbb_put_u64(&req, m ? m->host_id : 0ull);
        vbb_put_u64(&req, pBindInfos[i].memoryOffset);
    }
    VkResult r = bridge_rpc(OP_BIND_IMAGE_MEMORY, &req, NULL, NULL);
    vbb_free(&req);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkBindImageMemory(VkDevice device, VkImage image, VkDeviceMemory memory, VkDeviceSize offset) {
    VkBindImageMemoryInfo bi = {
        .sType = VK_STRUCTURE_TYPE_BIND_IMAGE_MEMORY_INFO,
        .image = image, .memory = memory, .memoryOffset = offset,
    };
    return cl_vkBindImageMemory2(device, 1, &bi);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateImageView(VkDevice device, const VkImageViewCreateInfo *pCI,
                     const VkAllocationCallbacks *pAlloc, VkImageView *pView) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    const VkImageViewUsageCreateInfo *vu = (const VkImageViewUsageCreateInfo *)
        find_pnext(pCI->pNext, VK_STRUCTURE_TYPE_IMAGE_VIEW_USAGE_CREATE_INFO);
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI->flags);
    vbb_put_u64(&req, (uint64_t)pCI->image);
    vbb_put_u32(&req, (uint32_t)pCI->viewType);
    vbb_put_u32(&req, (uint32_t)pCI->format);
    vbb_put_bytes(&req, &pCI->components, sizeof(pCI->components));
    vbb_put_bytes(&req, &pCI->subresourceRange, sizeof(pCI->subresourceRange));
    vbb_put_u8(&req, vu ? 1u : 0u);
    vbb_put_u32(&req, vu ? vu->usage : 0u);
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_IMAGE_VIEW, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pView = (VkImageView)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyImageView(VkDevice device, VkImageView view, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!view) return;
    flush_tls_desc_updates();
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)view);
    bridge_dev_send_noreply(dev, OP_DESTROY_IMAGE_VIEW, &req);
    vbb_free(&req);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateSampler(VkDevice device, const VkSamplerCreateInfo *pCI,
                   const VkAllocationCallbacks *pAlloc, VkSampler *pSampler) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    const VkSamplerCustomBorderColorCreateInfoEXT *cbc = (const VkSamplerCustomBorderColorCreateInfoEXT *)
        find_pnext(pCI->pNext, VK_STRUCTURE_TYPE_SAMPLER_CUSTOM_BORDER_COLOR_CREATE_INFO_EXT);
    const VkSamplerReductionModeCreateInfo *red = (const VkSamplerReductionModeCreateInfo *)
        find_pnext(pCI->pNext, VK_STRUCTURE_TYPE_SAMPLER_REDUCTION_MODE_CREATE_INFO);

    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_bytes(&req, (const uint8_t *)pCI + 16, sizeof(*pCI) - 16);
    vbb_put_u8(&req, cbc ? 1u : 0u);
    if (cbc) {
        vbb_put_bytes(&req, &cbc->customBorderColor, sizeof(cbc->customBorderColor));
        vbb_put_u32(&req, (uint32_t)cbc->format);
    }
    vbb_put_u8(&req, red ? 1u : 0u);
    vbb_put_u32(&req, red ? (uint32_t)red->reductionMode : 0u);
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_SAMPLER, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pSampler = (VkSampler)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroySampler(VkDevice device, VkSampler sampler, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!sampler) return;
    flush_tls_desc_updates();
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)sampler);
    bridge_dev_send_noreply(dev, OP_DESTROY_SAMPLER, &req);
    vbb_free(&req);
}

/* ---------- Shaders, Pipelines, Descriptors, RenderPass, Queries ---------- */

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateShaderModule(VkDevice device, const VkShaderModuleCreateInfo *pCI,
                        const VkAllocationCallbacks *pAlloc, VkShaderModule *pMod) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI->flags);
    vbb_put_u32(&req, (uint32_t)pCI->codeSize);
    vbb_put_bytes(&req, pCI->pCode, pCI->codeSize);
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_SHADER_MODULE, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pMod = (VkShaderModule)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyShaderModule(VkDevice device, VkShaderModule mod, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!mod) return;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)mod);
    bridge_dev_send_noreply(dev, OP_DESTROY_SHADER_MODULE, &req);
    vbb_free(&req);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreatePipelineCache(VkDevice device, const VkPipelineCacheCreateInfo *pCI,
                         const VkAllocationCallbacks *pAlloc, VkPipelineCache *pCache) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI->flags);
    vbb_put_u32(&req, (uint32_t)pCI->initialDataSize);
    if (pCI->initialDataSize && pCI->pInitialData)
        vbb_put_bytes(&req, pCI->pInitialData, pCI->initialDataSize);
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_PIPELINE_CACHE, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pCache = (VkPipelineCache)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyPipelineCache(VkDevice device, VkPipelineCache cache, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!cache) return;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)cache);
    bridge_rpc(OP_DESTROY_PIPELINE_CACHE, &req, NULL, NULL);
    vbb_free(&req);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkGetPipelineCacheData(VkDevice device, VkPipelineCache cache,
                          size_t *pDataSize, void *pData) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, (uint64_t)cache);
    vbb_put_u32(&req, pData ? (uint32_t)*pDataSize : 0u);
    vbb_put_u8(&req, pData ? 1u : 0u);
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_GET_PIPELINE_CACHE_DATA, &req, &rep, &rlen);
    vbb_free(&req);
    if ((r == VK_SUCCESS || r == VK_INCOMPLETE) && rep && rlen >= 4) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        uint32_t sz = vbr_u32(&rd);
        if (!pData) {
            *pDataSize = sz;
        } else {
            uint32_t copy = sz < *pDataSize ? sz : (uint32_t)*pDataSize;
            vbr_get_bytes(&rd, pData, copy);
            *pDataSize = copy;
        }
    }
    free(rep);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkMergePipelineCaches(VkDevice device, VkPipelineCache dstCache,
                         uint32_t srcCount, const VkPipelineCache *pSrcCaches) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, (uint64_t)dstCache);
    vbb_put_u32(&req, srcCount);
    for (uint32_t i = 0; i < srcCount; i++) vbb_put_u64(&req, (uint64_t)pSrcCaches[i]);
    VkResult r = bridge_rpc(OP_MERGE_PIPELINE_CACHES, &req, NULL, NULL);
    vbb_free(&req);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreatePipelineLayout(VkDevice device, const VkPipelineLayoutCreateInfo *pCI,
                          const VkAllocationCallbacks *pAlloc, VkPipelineLayout *pLayout) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI->flags);
    vbb_put_u32(&req, pCI->setLayoutCount);
    for (uint32_t i = 0; i < pCI->setLayoutCount; i++)
        vbb_put_u64(&req, (uint64_t)pCI->pSetLayouts[i]);
    vbb_put_u32(&req, pCI->pushConstantRangeCount);
    if (pCI->pushConstantRangeCount) {
        vbb_put_bytes(&req, pCI->pPushConstantRanges,
                      pCI->pushConstantRangeCount * sizeof(VkPushConstantRange));
    }
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_PIPELINE_LAYOUT, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pLayout = (VkPipelineLayout)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyPipelineLayout(VkDevice device, VkPipelineLayout layout, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!layout) return;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)layout);
    bridge_dev_send_noreply(dev, OP_DESTROY_PIPELINE_LAYOUT, &req);
    vbb_free(&req);
}

static void pack_shader_stage(VkBridgeBuf *b, const VkPipelineShaderStageCreateInfo *s) {
    vbb_put_u32(b, s->flags);
    vbb_put_u32(b, (uint32_t)s->stage);
    vbb_put_u64(b, (uint64_t)s->module);
    vbb_put_str(b, s->pName);
    vbb_put_u8(b, s->pSpecializationInfo ? 1u : 0u);
    if (s->pSpecializationInfo) {
        const VkSpecializationInfo *sp = s->pSpecializationInfo;
        vbb_put_u32(b, sp->mapEntryCount);
        if (sp->mapEntryCount)
            vbb_put_bytes(b, sp->pMapEntries, sp->mapEntryCount * sizeof(VkSpecializationMapEntry));
        vbb_put_u32(b, (uint32_t)sp->dataSize);
        if (sp->dataSize && sp->pData) vbb_put_bytes(b, sp->pData, sp->dataSize);
    }
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateGraphicsPipelines(VkDevice device, VkPipelineCache cache,
                             uint32_t count, const VkGraphicsPipelineCreateInfo *pCIs,
                             const VkAllocationCallbacks *pAlloc, VkPipeline *pPipelines) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, (uint64_t)cache);
    vbb_put_u32(&req, count);

    for (uint32_t i = 0; i < count; i++) {
        const VkGraphicsPipelineCreateInfo *ci = &pCIs[i];
        vbb_put_u32(&req, ci->flags);
        vbb_put_u32(&req, ci->stageCount);
        for (uint32_t j = 0; j < ci->stageCount; j++) pack_shader_stage(&req, &ci->pStages[j]);

        /* VertexInput */
        vbb_put_u8(&req, ci->pVertexInputState ? 1u : 0u);
        if (ci->pVertexInputState) {
            const VkPipelineVertexInputStateCreateInfo *vi = ci->pVertexInputState;
            vbb_put_u32(&req, vi->flags);
            vbb_put_u32(&req, vi->vertexBindingDescriptionCount);
            if (vi->vertexBindingDescriptionCount)
                vbb_put_bytes(&req, vi->pVertexBindingDescriptions,
                              vi->vertexBindingDescriptionCount * sizeof(VkVertexInputBindingDescription));
            vbb_put_u32(&req, vi->vertexAttributeDescriptionCount);
            if (vi->vertexAttributeDescriptionCount)
                vbb_put_bytes(&req, vi->pVertexAttributeDescriptions,
                              vi->vertexAttributeDescriptionCount * sizeof(VkVertexInputAttributeDescription));
            const VkPipelineVertexInputDivisorStateCreateInfoEXT *div =
                (const VkPipelineVertexInputDivisorStateCreateInfoEXT *)
                find_pnext(vi->pNext, VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_DIVISOR_STATE_CREATE_INFO_EXT);
            vbb_put_u32(&req, div ? div->vertexBindingDivisorCount : 0u);
            if (div && div->vertexBindingDivisorCount)
                vbb_put_bytes(&req, div->pVertexBindingDivisors,
                              div->vertexBindingDivisorCount * sizeof(VkVertexInputBindingDivisorDescriptionEXT));
        }

        /* InputAssembly */
        vbb_put_u8(&req, ci->pInputAssemblyState ? 1u : 0u);
        if (ci->pInputAssemblyState) {
            vbb_put_bytes(&req, (const uint8_t *)ci->pInputAssemblyState + 16,
                          sizeof(VkPipelineInputAssemblyStateCreateInfo) - 16);
        }

        /* Tessellation */
        vbb_put_u8(&req, ci->pTessellationState ? 1u : 0u);
        if (ci->pTessellationState) {
            vbb_put_bytes(&req, (const uint8_t *)ci->pTessellationState + 16,
                          sizeof(VkPipelineTessellationStateCreateInfo) - 16);
        }

        /* Viewport */
        vbb_put_u8(&req, ci->pViewportState ? 1u : 0u);
        if (ci->pViewportState) {
            const VkPipelineViewportStateCreateInfo *vp = ci->pViewportState;
            vbb_put_u32(&req, vp->flags);
            vbb_put_u32(&req, vp->viewportCount);
            vbb_put_u8(&req, vp->pViewports ? 1u : 0u);
            if (vp->pViewports && vp->viewportCount)
                vbb_put_bytes(&req, vp->pViewports, vp->viewportCount * sizeof(VkViewport));
            vbb_put_u32(&req, vp->scissorCount);
            vbb_put_u8(&req, vp->pScissors ? 1u : 0u);
            if (vp->pScissors && vp->scissorCount)
                vbb_put_bytes(&req, vp->pScissors, vp->scissorCount * sizeof(VkRect2D));
        }

        /* Rasterization + provoking vertex / stream / line state exts */
        vbb_put_u8(&req, ci->pRasterizationState ? 1u : 0u);
        if (ci->pRasterizationState) {
            const VkPipelineRasterizationStateCreateInfo *rs = ci->pRasterizationState;
            vbb_put_bytes(&req, (const uint8_t *)rs + 16, sizeof(*rs) - 16);
            const VkPipelineRasterizationProvokingVertexStateCreateInfoEXT *pv =
                (const VkPipelineRasterizationProvokingVertexStateCreateInfoEXT *)
                find_pnext(rs->pNext, VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_PROVOKING_VERTEX_STATE_CREATE_INFO_EXT);
            vbb_put_u8(&req, pv ? 1u : 0u);
            vbb_put_u32(&req, pv ? (uint32_t)pv->provokingVertexMode : 0u);
            const VkPipelineRasterizationStateStreamCreateInfoEXT *st =
                (const VkPipelineRasterizationStateStreamCreateInfoEXT *)
                find_pnext(rs->pNext, VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_STREAM_CREATE_INFO_EXT);
            vbb_put_u8(&req, st ? 1u : 0u);
            vbb_put_u32(&req, st ? st->rasterizationStream : 0u);
            const VkPipelineRasterizationLineStateCreateInfoEXT *ls =
                (const VkPipelineRasterizationLineStateCreateInfoEXT *)
                find_pnext(rs->pNext, VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_LINE_STATE_CREATE_INFO_EXT);
            vbb_put_u8(&req, ls ? 1u : 0u);
            if (ls) vbb_put_bytes(&req, (const uint8_t *)ls + 16, sizeof(*ls) - 16);
        }

        /* Multisample */
        vbb_put_u8(&req, ci->pMultisampleState ? 1u : 0u);
        if (ci->pMultisampleState) {
            const VkPipelineMultisampleStateCreateInfo *ms = ci->pMultisampleState;
            vbb_put_u32(&req, ms->flags);
            vbb_put_u32(&req, (uint32_t)ms->rasterizationSamples);
            vbb_put_u32(&req, ms->sampleShadingEnable);
            vbb_put_f32(&req, ms->minSampleShading);
            uint32_t mask_words = ms->pSampleMask ? (((uint32_t)ms->rasterizationSamples + 31u) / 32u) : 0u;
            vbb_put_u32(&req, mask_words);
            if (mask_words) vbb_put_bytes(&req, ms->pSampleMask, mask_words * sizeof(VkSampleMask));
            vbb_put_u32(&req, ms->alphaToCoverageEnable);
            vbb_put_u32(&req, ms->alphaToOneEnable);
        }

        /* DepthStencil */
        vbb_put_u8(&req, ci->pDepthStencilState ? 1u : 0u);
        if (ci->pDepthStencilState) {
            vbb_put_bytes(&req, (const uint8_t *)ci->pDepthStencilState + 16,
                          sizeof(VkPipelineDepthStencilStateCreateInfo) - 16);
        }

        /* ColorBlend */
        vbb_put_u8(&req, ci->pColorBlendState ? 1u : 0u);
        if (ci->pColorBlendState) {
            const VkPipelineColorBlendStateCreateInfo *cb = ci->pColorBlendState;
            vbb_put_u32(&req, cb->flags);
            vbb_put_u32(&req, cb->logicOpEnable);
            vbb_put_u32(&req, (uint32_t)cb->logicOp);
            vbb_put_u32(&req, cb->attachmentCount);
            if (cb->attachmentCount)
                vbb_put_bytes(&req, cb->pAttachments,
                              cb->attachmentCount * sizeof(VkPipelineColorBlendAttachmentState));
            vbb_put_bytes(&req, cb->blendConstants, sizeof(cb->blendConstants));
        }

        /* DynamicState */
        vbb_put_u8(&req, ci->pDynamicState ? 1u : 0u);
        if (ci->pDynamicState) {
            vbb_put_u32(&req, ci->pDynamicState->flags);
            vbb_put_u32(&req, ci->pDynamicState->dynamicStateCount);
            if (ci->pDynamicState->dynamicStateCount)
                vbb_put_bytes(&req, ci->pDynamicState->pDynamicStates,
                              ci->pDynamicState->dynamicStateCount * sizeof(VkDynamicState));
        }

        vbb_put_u64(&req, (uint64_t)ci->layout);
        vbb_put_u64(&req, (uint64_t)ci->renderPass);
        vbb_put_u32(&req, ci->subpass);
        vbb_put_u64(&req, (uint64_t)ci->basePipelineHandle);
        vbb_put_i32(&req, ci->basePipelineIndex);
    }

    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_GRAPHICS_PIPELINES, &req, &rep, &rlen);
    vbb_free(&req);
    if (rep && rlen >= count * 8u) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        for (uint32_t i = 0; i < count; i++) pPipelines[i] = (VkPipeline)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateComputePipelines(VkDevice device, VkPipelineCache cache,
                            uint32_t count, const VkComputePipelineCreateInfo *pCIs,
                            const VkAllocationCallbacks *pAlloc, VkPipeline *pPipelines) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, (uint64_t)cache);
    vbb_put_u32(&req, count);
    for (uint32_t i = 0; i < count; i++) {
        vbb_put_u32(&req, pCIs[i].flags);
        pack_shader_stage(&req, &pCIs[i].stage);
        vbb_put_u64(&req, (uint64_t)pCIs[i].layout);
        vbb_put_u64(&req, (uint64_t)pCIs[i].basePipelineHandle);
        vbb_put_i32(&req, pCIs[i].basePipelineIndex);
    }
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_COMPUTE_PIPELINES, &req, &rep, &rlen);
    vbb_free(&req);
    if (rep && rlen >= count * 8u) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        for (uint32_t i = 0; i < count; i++) pPipelines[i] = (VkPipeline)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyPipeline(VkDevice device, VkPipeline pipe, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!pipe) return;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)pipe);
    bridge_dev_send_noreply(dev, OP_DESTROY_PIPELINE, &req);
    vbb_free(&req);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateDescriptorSetLayout(VkDevice device, const VkDescriptorSetLayoutCreateInfo *pCI,
                               const VkAllocationCallbacks *pAlloc, VkDescriptorSetLayout *pLayout) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    const VkDescriptorSetLayoutBindingFlagsCreateInfo *bf =
        (const VkDescriptorSetLayoutBindingFlagsCreateInfo *)
        find_pnext(pCI->pNext, VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_BINDING_FLAGS_CREATE_INFO);

    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI->flags);
    vbb_put_u32(&req, pCI->bindingCount);
    for (uint32_t i = 0; i < pCI->bindingCount; i++) {
        const VkDescriptorSetLayoutBinding *b = &pCI->pBindings[i];
        vbb_put_u32(&req, b->binding);
        vbb_put_u32(&req, (uint32_t)b->descriptorType);
        vbb_put_u32(&req, b->descriptorCount);
        vbb_put_u32(&req, b->stageFlags);
        bool has_imm = (b->pImmutableSamplers != NULL && b->descriptorCount > 0 &&
                        (b->descriptorType == VK_DESCRIPTOR_TYPE_SAMPLER ||
                         b->descriptorType == VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER));
        vbb_put_u8(&req, has_imm ? 1u : 0u);
        if (has_imm) {
            for (uint32_t j = 0; j < b->descriptorCount; j++)
                vbb_put_u64(&req, (uint64_t)b->pImmutableSamplers[j]);
        }
    }
    vbb_put_u32(&req, bf ? bf->bindingCount : 0u);
    if (bf && bf->bindingCount) {
        vbb_put_bytes(&req, bf->pBindingFlags, bf->bindingCount * sizeof(VkDescriptorBindingFlags));
    }
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_DESCRIPTOR_SET_LAYOUT, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pLayout = (VkDescriptorSetLayout)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyDescriptorSetLayout(VkDevice device, VkDescriptorSetLayout layout,
                                const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!layout) return;
    BridgeDevice *dev = (BridgeDevice *)device;
    atomic_fetch_add_explicit(&dev->layout_destroy_gen, 1u, memory_order_release);
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)layout);
    bridge_dev_send_noreply(dev, OP_DESTROY_DESCRIPTOR_SET_LAYOUT, &req);
    vbb_free(&req);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkGetDescriptorSetLayoutSupport(VkDevice device,
                                   const VkDescriptorSetLayoutCreateInfo *pCI,
                                   VkDescriptorSetLayoutSupport *pSupport) {
    (void)device; (void)pCI;
    if (pSupport) pSupport->supported = VK_TRUE;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateDescriptorPool(VkDevice device, const VkDescriptorPoolCreateInfo *pCI,
                          const VkAllocationCallbacks *pAlloc, VkDescriptorPool *pPool) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI->flags);
    vbb_put_u32(&req, pCI->maxSets);
    vbb_put_u32(&req, pCI->poolSizeCount);
    if (pCI->poolSizeCount)
        vbb_put_bytes(&req, pCI->pPoolSizes, pCI->poolSizeCount * sizeof(VkDescriptorPoolSize));
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_DESCRIPTOR_POOL, &req, &rep, &rlen);
    vbb_free(&req);
    if (r != VK_SUCCESS || !rep || rlen < 8) { free(rep); return r; }
    VkBridgeReader rd; vbr_init(&rd, rep, rlen);
    uint64_t pid = vbr_u64(&rd);
    free(rep);

    BridgeDescriptorPool *dp = (BridgeDescriptorPool *)calloc(1, sizeof(*dp));
    if (!dp) return VK_ERROR_OUT_OF_HOST_MEMORY;
    dp->host_id = pid;
    dp->device = dev;
    dp->flags = pCI->flags;
    dp->max_sets = pCI->maxSets;
    dp->layout_gen = atomic_load_explicit(&dev->layout_destroy_gen, memory_order_acquire);
    pthread_mutex_init(&dp->lock, NULL);
    atomic_init(&dp->last_reset_seq, 0ull);
    *pPool = (VkDescriptorPool)ptr_to_u64(dp);
    return VK_SUCCESS;
}

static VkResult bridge_dp_rpc(BridgeDescriptorPool *dp, uint32_t opcode,
                              const VkBridgeBuf *req, uint8_t **out_rep, uint32_t *out_len) {
    BridgeDevice *dev = dp->device;
    uint64_t rseq = atomic_load_explicit(&dp->last_reset_seq, memory_order_acquire);
    if (dev && rseq > 0ull && atomic_load_explicit(&dev->acked_seq, memory_order_acquire) < rseq) {
        return bridge_dev_stream_rpc(dev, opcode, req, out_rep, out_len);
    }
    return bridge_rpc(opcode, req, out_rep, out_len);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyDescriptorPool(VkDevice device, VkDescriptorPool pool, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!pool) return;
    flush_tls_desc_updates();
    BridgeDevice *dev = (BridgeDevice *)device;
    flush_all_queues(dev);
    BridgeDescriptorPool *dp = (BridgeDescriptorPool *)u64_to_ptr((uint64_t)pool);
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, dp->host_id);
    bridge_rpc(OP_DESTROY_DESCRIPTOR_POOL, &req, NULL, NULL);
    vbb_free(&req);
    pthread_mutex_destroy(&dp->lock);
    free(dp);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkResetDescriptorPool(VkDevice device, VkDescriptorPool pool, VkDescriptorPoolResetFlags flags) {
    flush_tls_desc_updates();
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeDescriptorPool *dp = (BridgeDescriptorPool *)u64_to_ptr((uint64_t)pool);
    uint32_t cur_gen = atomic_load_explicit(&dev->layout_destroy_gen, memory_order_acquire);
    pthread_mutex_lock(&dp->lock);
    if (dp->layout_gen != cur_gen) {
        memset(dp->buckets, 0, sizeof(dp->buckets));
        dp->layout_gen = cur_gen;
        dp->needs_prewarm = false;
    } else {
        bool any_hist = false;
        for (uint32_t i = 0; i < DESC_POOL_CACHE_BUCKETS; i++) {
            DescLayoutBucket *b = &dp->buckets[i];
            if (b->layout_id == 0ull) continue;
            if (b->used_this_cycle > 0u) {
                b->prev_used = b->used_this_cycle;
                b->stale_cycles = 0u;
                any_hist = true;
            } else {
                b->stale_cycles++;
                if (b->stale_cycles >= 3u) {
                    memset(b, 0, sizeof(*b));
                    continue;
                }
                if (b->prev_used > 0u) any_hist = true;
            }
            b->avail = 0u;
            b->used_this_cycle = 0u;
            b->misses = 0u;
        }
        dp->needs_prewarm = any_hist;
    }
    pthread_mutex_unlock(&dp->lock);
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, dp->host_id); vbb_put_u32(&req, flags);

    uint64_t seq = 0ull;
    VkResult r = bridge_dev_send_noreply_ex(dev, OP_RESET_DESCRIPTOR_POOL, &req, false, &seq);
    atomic_store_explicit(&dp->last_reset_seq, seq, memory_order_release);
    vbb_free(&req);
    return r;
}

static int desc_pool_pick_slot_locked(BridgeDescriptorPool *dp, uint64_t layout_id) {
    int empty_unused = -1;
    int empty_lru = -1;
    int any_lru = 0;
    for (uint32_t i = 0; i < DESC_POOL_CACHE_BUCKETS; i++) {
        DescLayoutBucket *b = &dp->buckets[i];
        if (b->layout_id == layout_id) return (int)i;
        if (b->layout_id == 0ull) {
            if (empty_unused < 0) empty_unused = (int)i;
        } else if (b->avail == 0u) {
            if (empty_lru < 0 || b->last_touch < dp->buckets[empty_lru].last_touch) {
                empty_lru = (int)i;
            }
        }
        if (b->last_touch < dp->buckets[any_lru].last_touch) {
            any_lru = (int)i;
        }
    }
    if (empty_unused >= 0) return empty_unused;
    if (empty_lru >= 0) return empty_lru;
    return any_lru;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkAllocateDescriptorSets(VkDevice device, const VkDescriptorSetAllocateInfo *pAI,
                            VkDescriptorSet *pSets) {
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeDescriptorPool *dp = (BridgeDescriptorPool *)u64_to_ptr((uint64_t)pAI->descriptorPool);
    const VkDescriptorSetVariableDescriptorCountAllocateInfo *vc =
        (const VkDescriptorSetVariableDescriptorCountAllocateInfo *)
        find_pnext(pAI->pNext, VK_STRUCTURE_TYPE_DESCRIPTOR_SET_VARIABLE_DESCRIPTOR_COUNT_ALLOCATE_INFO);

    /* Fast path: per-(pool, layout) 128-bucket adaptive slab cache + bulk post-reset prewarm. */
    if (pAI->descriptorSetCount == 1u && !vc && dp->max_sets >= 16u &&
        !(dp->flags & VK_DESCRIPTOR_POOL_CREATE_FREE_DESCRIPTOR_SET_BIT)) {
        uint64_t layout_id = (uint64_t)pAI->pSetLayouts[0];
        uint32_t cur_gen = atomic_load_explicit(&dev->layout_destroy_gen, memory_order_acquire);
        pthread_mutex_lock(&dp->lock);
        if (dp->layout_gen != cur_gen) {
            /* A VkDescriptorSetLayout was destroyed since last cycle; drop stale history safely. */
            for (uint32_t i = 0; i < DESC_POOL_CACHE_BUCKETS; i++) {
                if (dp->buckets[i].avail == 0u) {
                    memset(&dp->buckets[i], 0, sizeof(dp->buckets[i]));
                } else {
                    dp->buckets[i].prev_used = 0u;
                }
            }
            dp->needs_prewarm = false;
            dp->layout_gen = cur_gen;
        }

        /* Bulk post-reset prewarm: coalesce all active layouts from the prior cycle into 1 RPC. */
        if (dp->needs_prewarm) {
            dp->needs_prewarm = false;
            uint32_t budget = dp->max_sets / 3u;
            if (budget > DESC_POOL_PREWARM_CAP) budget = DESC_POOL_PREWARM_CAP;
            if (budget >= 4u) {
                int req_slot = desc_pool_pick_slot_locked(dp, layout_id);
                DescLayoutBucket *rb = &dp->buckets[req_slot];
                if (rb->layout_id != layout_id) {
                    memset(rb, 0, sizeof(*rb));
                    rb->layout_id = layout_id;
                }
                uint32_t pre_slots[DESC_POOL_CACHE_BUCKETS];
                uint32_t pre_counts[DESC_POOL_CACHE_BUCKETS];
                uint32_t n_pre = 0u;
                uint32_t total = 0u;

                uint32_t req_want = (rb->prev_used > 0u) ? rb->prev_used : 4u;
                if (req_want > DESC_POOL_SLAB_MAX) req_want = DESC_POOL_SLAB_MAX;
                if (req_want > budget) req_want = budget;
                if (req_want > 0u) {
                    pre_slots[n_pre] = (uint32_t)req_slot;
                    pre_counts[n_pre] = req_want;
                    n_pre++;
                    total += req_want;
                }
                for (uint32_t i = 0; i < DESC_POOL_CACHE_BUCKETS && total < budget; i++) {
                    if ((int)i == req_slot) continue;
                    DescLayoutBucket *b = &dp->buckets[i];
                    if (b->layout_id == 0ull || b->prev_used == 0u || b->avail > 0u) continue;
                    uint32_t want = b->prev_used;
                    if (want > DESC_POOL_SLAB_MAX) want = DESC_POOL_SLAB_MAX;
                    if (total + want > budget) want = budget - total;
                    if (want == 0u) break;
                    pre_slots[n_pre] = i;
                    pre_counts[n_pre] = want;
                    n_pre++;
                    total += want;
                }

                if (n_pre >= 2u && total > 1u) {
                    VkBridgeBuf preq; vbb_init(&preq);
                    vbb_put_u64(&preq, dev->host_id);
                    vbb_put_u64(&preq, dp->host_id);
                    vbb_put_u32(&preq, total);
                    for (uint32_t e = 0; e < n_pre; e++) {
                        uint64_t lid = dp->buckets[pre_slots[e]].layout_id;
                        for (uint32_t k = 0; k < pre_counts[e]; k++) vbb_put_u64(&preq, lid);
                    }
                    vbb_put_u32(&preq, 0u);
                    uint8_t *prep = NULL; uint32_t prlen = 0;
                    VkResult pr = bridge_dp_rpc(dp, OP_ALLOCATE_DESCRIPTOR_SETS, &preq, &prep, &prlen);
                    vbb_free(&preq);
                    if (pr == VK_SUCCESS && prep && prlen >= total * 8u) {
                        VkBridgeReader prd; vbr_init(&prd, prep, prlen);
                        uint32_t tick = ++dp->touch_clock;
                        for (uint32_t e = 0; e < n_pre; e++) {
                            DescLayoutBucket *b = &dp->buckets[pre_slots[e]];
                            uint32_t cnt = pre_counts[e];
                            b->avail = 0u;
                            if (e == 0u) {
                                pSets[0] = (VkDescriptorSet)vbr_u64(&prd);
                                for (uint32_t k = 1u; k < cnt; k++) {
                                    b->sets[b->avail++] = vbr_u64(&prd);
                                }
                                b->used_this_cycle++;
                                b->stale_cycles = 0u;
                                b->last_touch = tick;
                            } else {
                                for (uint32_t k = 0u; k < cnt; k++) {
                                    b->sets[b->avail++] = vbr_u64(&prd);
                                }
                            }
                        }
                        pthread_mutex_unlock(&dp->lock);
                        free(prep);
                        return VK_SUCCESS;
                    }
                    free(prep);
                }
            }
        }

        int slot = desc_pool_pick_slot_locked(dp, layout_id);
        DescLayoutBucket *b = &dp->buckets[slot];
        bool is_match = (b->layout_id == layout_id);
        if (is_match && b->avail > 0u) {
            pSets[0] = (VkDescriptorSet)b->sets[--b->avail];
            b->used_this_cycle++;
            b->stale_cycles = 0u;
            b->last_touch = ++dp->touch_clock;
            pthread_mutex_unlock(&dp->lock);
            return VK_SUCCESS;
        }

        uint32_t max_batch = dp->max_sets / 4u;
        if (max_batch < 1u) max_batch = 1u;
        if (max_batch > DESC_POOL_SLAB_MAX) max_batch = DESC_POOL_SLAB_MAX;

        uint32_t batch;
        if (is_match && b->used_this_cycle == 0u && b->prev_used > 0u) {
            batch = b->prev_used;
        } else {
            uint32_t misses = is_match ? b->misses : 0u;
            batch = (misses == 0u) ? 4u : ((misses == 1u) ? 8u : ((misses == 2u) ? 16u : DESC_POOL_SLAB_MAX));
        }
        if (batch > max_batch) batch = max_batch;
        if (batch < 1u) batch = 1u;

        VkResult r = VK_ERROR_OUT_OF_POOL_MEMORY;
        uint8_t *rep = NULL; uint32_t rlen = 0;
        for (;;) {
            VkBridgeBuf req; vbb_init(&req);
            vbb_put_u64(&req, dev->host_id);
            vbb_put_u64(&req, dp->host_id);
            vbb_put_u32(&req, batch);
            for (uint32_t i = 0; i < batch; i++) vbb_put_u64(&req, layout_id);
            vbb_put_u32(&req, 0u);
            r = bridge_dp_rpc(dp, OP_ALLOCATE_DESCRIPTOR_SETS, &req, &rep, &rlen);
            vbb_free(&req);
            if (r == VK_SUCCESS || batch == 1u ||
                (r != VK_ERROR_OUT_OF_POOL_MEMORY && r != VK_ERROR_FRAGMENTED_POOL)) {
                break;
            }
            free(rep); rep = NULL; rlen = 0;
            batch = 1u;
        }
        if (r == VK_SUCCESS && rep && rlen >= batch * 8u) {
            VkBridgeReader rd; vbr_init(&rd, rep, rlen);
            pSets[0] = (VkDescriptorSet)vbr_u64(&rd);
            if (!is_match) {
                memset(b, 0, sizeof(*b));
                b->layout_id = layout_id;
            }
            b->avail = 0u;
            for (uint32_t i = 1; i < batch; i++) {
                b->sets[b->avail++] = vbr_u64(&rd);
            }
            b->used_this_cycle++;
            b->stale_cycles = 0u;
            b->last_touch = ++dp->touch_clock;
            if (b->misses < 4u) b->misses++;
        }
        pthread_mutex_unlock(&dp->lock);
        free(rep);
        return r;
    }

    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, dp->host_id);
    vbb_put_u32(&req, pAI->descriptorSetCount);
    for (uint32_t i = 0; i < pAI->descriptorSetCount; i++)
        vbb_put_u64(&req, (uint64_t)pAI->pSetLayouts[i]);
    vbb_put_u32(&req, vc ? vc->descriptorSetCount : 0u);
    if (vc && vc->descriptorSetCount)
        vbb_put_bytes(&req, vc->pDescriptorCounts, vc->descriptorSetCount * sizeof(uint32_t));

    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_dp_rpc(dp, OP_ALLOCATE_DESCRIPTOR_SETS, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= pAI->descriptorSetCount * 8u) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        for (uint32_t i = 0; i < pAI->descriptorSetCount; i++)
            pSets[i] = (VkDescriptorSet)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkFreeDescriptorSets(VkDevice device, VkDescriptorPool pool,
                        uint32_t count, const VkDescriptorSet *pSets) {
    flush_tls_desc_updates();
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeDescriptorPool *dp = (BridgeDescriptorPool *)u64_to_ptr((uint64_t)pool);
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, dp->host_id);
    vbb_put_u32(&req, count);
    for (uint32_t i = 0; i < count; i++) vbb_put_u64(&req, (uint64_t)pSets[i]);
    VkResult r = bridge_dp_rpc(dp, OP_FREE_DESCRIPTOR_SETS, &req, NULL, NULL);
    vbb_free(&req);
    return r;
}

static uint8_t desc_type_kind(VkDescriptorType t) {
    switch (t) {
    case VK_DESCRIPTOR_TYPE_SAMPLER:
    case VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER:
    case VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE:
    case VK_DESCRIPTOR_TYPE_STORAGE_IMAGE:
    case VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT:
        return 1; /* image */
    case VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER:
    case VK_DESCRIPTOR_TYPE_STORAGE_BUFFER:
    case VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC:
    case VK_DESCRIPTOR_TYPE_STORAGE_BUFFER_DYNAMIC:
        return 2; /* buffer */
    case VK_DESCRIPTOR_TYPE_UNIFORM_TEXEL_BUFFER:
    case VK_DESCRIPTOR_TYPE_STORAGE_TEXEL_BUFFER:
        return 3; /* texel buffer view */
    case VK_DESCRIPTOR_TYPE_INLINE_UNIFORM_BLOCK:
        return 4; /* inline uniform block */
    default:
        return 0;
    }
}

static void pack_desc_write(VkBridgeBuf *req, const VkWriteDescriptorSet *w) {
    uint8_t k = desc_type_kind(w->descriptorType);
    vbb_put_u64(req, (uint64_t)w->dstSet);
    vbb_put_u32(req, w->dstBinding);
    vbb_put_u32(req, w->dstArrayElement);
    vbb_put_u32(req, w->descriptorCount);
    vbb_put_u32(req, (uint32_t)w->descriptorType);
    vbb_put_u8(req, k);
    if (k == 1 && w->pImageInfo) {
        for (uint32_t j = 0; j < w->descriptorCount; j++) {
            vbb_put_u64(req, (uint64_t)w->pImageInfo[j].sampler);
            vbb_put_u64(req, (uint64_t)w->pImageInfo[j].imageView);
            vbb_put_u32(req, (uint32_t)w->pImageInfo[j].imageLayout);
        }
    } else if (k == 2 && w->pBufferInfo) {
        for (uint32_t j = 0; j < w->descriptorCount; j++) {
            vbb_put_u64(req, (uint64_t)w->pBufferInfo[j].buffer);
            vbb_put_u64(req, w->pBufferInfo[j].offset);
            vbb_put_u64(req, w->pBufferInfo[j].range);
        }
    } else if (k == 3 && w->pTexelBufferView) {
        for (uint32_t j = 0; j < w->descriptorCount; j++) {
            vbb_put_u64(req, (uint64_t)w->pTexelBufferView[j]);
        }
    } else if (k == 4) {
        const VkWriteDescriptorSetInlineUniformBlock *iub =
            (const VkWriteDescriptorSetInlineUniformBlock *)
            find_pnext(w->pNext, VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET_INLINE_UNIFORM_BLOCK);
        uint32_t dsz = iub ? iub->dataSize : 0u;
        vbb_put_u32(req, dsz);
        if (dsz && iub->pData) vbb_put_bytes(req, iub->pData, dsz);
    }
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkUpdateDescriptorSets(VkDevice device, uint32_t writeCount,
                          const VkWriteDescriptorSet *pWrites,
                          uint32_t copyCount, const VkCopyDescriptorSet *pCopies) {
    BridgeDevice *dev = (BridgeDevice *)device;
    if (tls_recording_depth == 1u && tls_active_cb != NULL &&
        tls_active_cb->device == dev && copyCount == 0u && writeCount > 0u) {
        for (uint32_t i = 0; i < writeCount; i++) {
            pack_desc_write(&tls_active_cb->desc_writes, &pWrites[i]);
        }
        tls_active_cb->desc_write_count += writeCount;
        if (tls_active_cb->desc_writes.len >= (128u * 1024u) ||
            tls_active_cb->desc_write_count >= 2048u) {
            flush_cb_desc_updates(tls_active_cb);
        }
        return;
    }
    if (tls_recording_depth > 0u && copyCount == 0u && writeCount > 0u) {
        TlsDescBatch *b = tls_desc_prepare(dev, dev->host_id);
        if (b) {
            for (uint32_t i = 0; i < writeCount; i++) {
                pack_desc_write(&b->buf, &pWrites[i]);
            }
            b->write_count += writeCount;
            if (b->buf.len >= (128u * 1024u) || b->write_count >= 2048u) {
                flush_tls_desc_updates();
            }
            return;
        }
    }

    flush_tls_desc_updates();
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, writeCount);
    for (uint32_t i = 0; i < writeCount; i++) {
        pack_desc_write(&req, &pWrites[i]);
    }
    vbb_put_u32(&req, copyCount);
    for (uint32_t i = 0; i < copyCount; i++) {
        const VkCopyDescriptorSet *c = &pCopies[i];
        vbb_put_u64(&req, (uint64_t)c->srcSet);
        vbb_put_u32(&req, c->srcBinding);
        vbb_put_u32(&req, c->srcArrayElement);
        vbb_put_u64(&req, (uint64_t)c->dstSet);
        vbb_put_u32(&req, c->dstBinding);
        vbb_put_u32(&req, c->dstArrayElement);
        vbb_put_u32(&req, c->descriptorCount);
    }
    bridge_dev_send_noreply(dev, OP_UPDATE_DESCRIPTOR_SETS, &req);
    vbb_free(&req);
}

/* Client-side DescriptorUpdateTemplate expansion -> direct wire serialization (zero temp mallocs) */
static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateDescriptorUpdateTemplate(VkDevice device,
                                    const VkDescriptorUpdateTemplateCreateInfo *pCI,
                                    const VkAllocationCallbacks *pAlloc,
                                    VkDescriptorUpdateTemplate *pTemplate) {
    (void)device; (void)pAlloc;
    BridgeDescUpdateTemplate *t = (BridgeDescUpdateTemplate *)calloc(1, sizeof(*t));
    if (!t) return VK_ERROR_OUT_OF_HOST_MEMORY;
    t->template_type = pCI->templateType;
    t->entry_count = pCI->descriptorUpdateEntryCount;
    if (t->entry_count) {
        t->entries = (VkDescriptorUpdateTemplateEntry *)
            malloc(t->entry_count * sizeof(VkDescriptorUpdateTemplateEntry));
        if (!t->entries) { free(t); return VK_ERROR_OUT_OF_HOST_MEMORY; }
        memcpy(t->entries, pCI->pDescriptorUpdateEntries,
               t->entry_count * sizeof(VkDescriptorUpdateTemplateEntry));
    }
    *pTemplate = (VkDescriptorUpdateTemplate)ptr_to_u64(t);
    return VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyDescriptorUpdateTemplate(VkDevice device,
                                     VkDescriptorUpdateTemplate tmpl,
                                     const VkAllocationCallbacks *pAlloc) {
    (void)device; (void)pAlloc;
    if (!tmpl) return;
    BridgeDescUpdateTemplate *t = (BridgeDescUpdateTemplate *)u64_to_ptr((uint64_t)tmpl);
    free(t->entries);
    free(t);
}

static void pack_desc_template(VkBridgeBuf *req, VkDescriptorSet dstSet,
                               const BridgeDescUpdateTemplate *t, const uint8_t *base) {
    for (uint32_t i = 0; i < t->entry_count; i++) {
        const VkDescriptorUpdateTemplateEntry *e = &t->entries[i];
        uint8_t k = desc_type_kind(e->descriptorType);
        vbb_put_u64(req, (uint64_t)dstSet);
        vbb_put_u32(req, e->dstBinding);
        vbb_put_u32(req, e->dstArrayElement);
        vbb_put_u32(req, e->descriptorCount);
        vbb_put_u32(req, (uint32_t)e->descriptorType);
        vbb_put_u8(req, k);
        if (k == 1) {
            for (uint32_t j = 0; j < e->descriptorCount; j++) {
                VkDescriptorImageInfo ii;
                memcpy(&ii, base + e->offset + j * e->stride, sizeof(ii));
                vbb_put_u64(req, (uint64_t)ii.sampler);
                vbb_put_u64(req, (uint64_t)ii.imageView);
                vbb_put_u32(req, (uint32_t)ii.imageLayout);
            }
        } else if (k == 2) {
            for (uint32_t j = 0; j < e->descriptorCount; j++) {
                VkDescriptorBufferInfo bi;
                memcpy(&bi, base + e->offset + j * e->stride, sizeof(bi));
                vbb_put_u64(req, (uint64_t)bi.buffer);
                vbb_put_u64(req, bi.offset);
                vbb_put_u64(req, bi.range);
            }
        } else if (k == 3) {
            for (uint32_t j = 0; j < e->descriptorCount; j++) {
                VkBufferView bv;
                memcpy(&bv, base + e->offset + j * e->stride, sizeof(bv));
                vbb_put_u64(req, (uint64_t)bv);
            }
        } else if (k == 4) {
            vbb_put_u32(req, e->descriptorCount);
            if (e->descriptorCount) vbb_put_bytes(req, base + e->offset, e->descriptorCount);
        }
    }
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkUpdateDescriptorSetWithTemplate(VkDevice device, VkDescriptorSet dstSet,
                                     VkDescriptorUpdateTemplate tmpl, const void *pData) {
    BridgeDescUpdateTemplate *t = (BridgeDescUpdateTemplate *)u64_to_ptr((uint64_t)tmpl);
    if (!t || t->entry_count == 0) return;
    BridgeDevice *dev = (BridgeDevice *)device;
    const uint8_t *base = (const uint8_t *)pData;

    if (tls_recording_depth == 1u && tls_active_cb != NULL && tls_active_cb->device == dev) {
        pack_desc_template(&tls_active_cb->desc_writes, dstSet, t, base);
        tls_active_cb->desc_write_count += t->entry_count;
        if (tls_active_cb->desc_writes.len >= (128u * 1024u) ||
            tls_active_cb->desc_write_count >= 2048u) {
            flush_cb_desc_updates(tls_active_cb);
        }
        return;
    }

    if (tls_recording_depth > 0u) {
        TlsDescBatch *b = tls_desc_prepare(dev, dev->host_id);
        if (b) {
            pack_desc_template(&b->buf, dstSet, t, base);
            b->write_count += t->entry_count;
            if (b->buf.len >= (128u * 1024u) || b->write_count >= 2048u) {
                flush_tls_desc_updates();
            }
            return;
        }
    }

    flush_tls_desc_updates();
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, t->entry_count);
    pack_desc_template(&req, dstSet, t, base);
    vbb_put_u32(&req, 0u); /* copyCount = 0 */
    bridge_dev_send_noreply(dev, OP_UPDATE_DESCRIPTOR_SETS, &req);
    vbb_free(&req);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateRenderPass(VkDevice device, const VkRenderPassCreateInfo *pCI,
                      const VkAllocationCallbacks *pAlloc, VkRenderPass *pRP) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI->flags);
    vbb_put_u32(&req, pCI->attachmentCount);
    if (pCI->attachmentCount)
        vbb_put_bytes(&req, pCI->pAttachments, pCI->attachmentCount * sizeof(VkAttachmentDescription));
    vbb_put_u32(&req, pCI->subpassCount);
    for (uint32_t i = 0; i < pCI->subpassCount; i++) {
        const VkSubpassDescription *sp = &pCI->pSubpasses[i];
        vbb_put_u32(&req, sp->flags);
        vbb_put_u32(&req, (uint32_t)sp->pipelineBindPoint);
        vbb_put_u32(&req, sp->inputAttachmentCount);
        if (sp->inputAttachmentCount)
            vbb_put_bytes(&req, sp->pInputAttachments, sp->inputAttachmentCount * sizeof(VkAttachmentReference));
        vbb_put_u32(&req, sp->colorAttachmentCount);
        if (sp->colorAttachmentCount)
            vbb_put_bytes(&req, sp->pColorAttachments, sp->colorAttachmentCount * sizeof(VkAttachmentReference));
        vbb_put_u8(&req, (sp->pResolveAttachments && sp->colorAttachmentCount) ? 1u : 0u);
        if (sp->pResolveAttachments && sp->colorAttachmentCount)
            vbb_put_bytes(&req, sp->pResolveAttachments, sp->colorAttachmentCount * sizeof(VkAttachmentReference));
        vbb_put_u8(&req, sp->pDepthStencilAttachment ? 1u : 0u);
        if (sp->pDepthStencilAttachment)
            vbb_put_bytes(&req, sp->pDepthStencilAttachment, sizeof(VkAttachmentReference));
        vbb_put_u32(&req, sp->preserveAttachmentCount);
        if (sp->preserveAttachmentCount)
            vbb_put_bytes(&req, sp->pPreserveAttachments, sp->preserveAttachmentCount * sizeof(uint32_t));
    }
    vbb_put_u32(&req, pCI->dependencyCount);
    if (pCI->dependencyCount)
        vbb_put_bytes(&req, pCI->pDependencies, pCI->dependencyCount * sizeof(VkSubpassDependency));

    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_RENDER_PASS, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pRP = (VkRenderPass)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static void pack_att_ref2(VkBridgeBuf *b, const VkAttachmentReference2 *ref) {
    vbb_put_u32(b, ref->attachment);
    vbb_put_u32(b, (uint32_t)ref->layout);
    vbb_put_u32(b, ref->aspectMask);
    const VkAttachmentReferenceStencilLayout *sl = (const VkAttachmentReferenceStencilLayout *)
        find_pnext(ref->pNext, VK_STRUCTURE_TYPE_ATTACHMENT_REFERENCE_STENCIL_LAYOUT);
    vbb_put_u8(b, sl ? 1u : 0u);
    vbb_put_u32(b, sl ? (uint32_t)sl->stencilLayout : 0u);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateRenderPass2(VkDevice device, const VkRenderPassCreateInfo2 *pCI,
                       const VkAllocationCallbacks *pAlloc, VkRenderPass *pRP) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI->flags);
    vbb_put_u32(&req, pCI->attachmentCount);
    for (uint32_t i = 0; i < pCI->attachmentCount; i++) {
        const VkAttachmentDescription2 *a = &pCI->pAttachments[i];
        vbb_put_bytes(&req, (const uint8_t *)a + 16, sizeof(*a) - 16);
        const VkAttachmentDescriptionStencilLayout *sl = (const VkAttachmentDescriptionStencilLayout *)
            find_pnext(a->pNext, VK_STRUCTURE_TYPE_ATTACHMENT_DESCRIPTION_STENCIL_LAYOUT);
        vbb_put_u8(&req, sl ? 1u : 0u);
        if (sl) {
            vbb_put_u32(&req, (uint32_t)sl->stencilInitialLayout);
            vbb_put_u32(&req, (uint32_t)sl->stencilFinalLayout);
        }
    }
    vbb_put_u32(&req, pCI->subpassCount);
    for (uint32_t i = 0; i < pCI->subpassCount; i++) {
        const VkSubpassDescription2 *sp = &pCI->pSubpasses[i];
        vbb_put_u32(&req, sp->flags);
        vbb_put_u32(&req, (uint32_t)sp->pipelineBindPoint);
        vbb_put_u32(&req, sp->viewMask);
        vbb_put_u32(&req, sp->inputAttachmentCount);
        for (uint32_t j = 0; j < sp->inputAttachmentCount; j++) pack_att_ref2(&req, &sp->pInputAttachments[j]);
        vbb_put_u32(&req, sp->colorAttachmentCount);
        for (uint32_t j = 0; j < sp->colorAttachmentCount; j++) pack_att_ref2(&req, &sp->pColorAttachments[j]);
        vbb_put_u8(&req, (sp->pResolveAttachments && sp->colorAttachmentCount) ? 1u : 0u);
        if (sp->pResolveAttachments && sp->colorAttachmentCount) {
            for (uint32_t j = 0; j < sp->colorAttachmentCount; j++) pack_att_ref2(&req, &sp->pResolveAttachments[j]);
        }
        vbb_put_u8(&req, sp->pDepthStencilAttachment ? 1u : 0u);
        if (sp->pDepthStencilAttachment) pack_att_ref2(&req, sp->pDepthStencilAttachment);
        vbb_put_u32(&req, sp->preserveAttachmentCount);
        if (sp->preserveAttachmentCount)
            vbb_put_bytes(&req, sp->pPreserveAttachments, sp->preserveAttachmentCount * sizeof(uint32_t));
        const VkSubpassDescriptionDepthStencilResolve *dsr =
            (const VkSubpassDescriptionDepthStencilResolve *)
            find_pnext(sp->pNext, VK_STRUCTURE_TYPE_SUBPASS_DESCRIPTION_DEPTH_STENCIL_RESOLVE);
        vbb_put_u8(&req, dsr ? 1u : 0u);
        if (dsr) {
            vbb_put_u32(&req, (uint32_t)dsr->depthResolveMode);
            vbb_put_u32(&req, (uint32_t)dsr->stencilResolveMode);
            vbb_put_u8(&req, dsr->pDepthStencilResolveAttachment ? 1u : 0u);
            if (dsr->pDepthStencilResolveAttachment) pack_att_ref2(&req, dsr->pDepthStencilResolveAttachment);
        }
    }
    vbb_put_u32(&req, pCI->dependencyCount);
    for (uint32_t i = 0; i < pCI->dependencyCount; i++) {
        vbb_put_bytes(&req, (const uint8_t *)&pCI->pDependencies[i] + 16,
                      sizeof(VkSubpassDependency2) - 16);
    }
    vbb_put_u32(&req, pCI->correlatedViewMaskCount);
    if (pCI->correlatedViewMaskCount)
        vbb_put_bytes(&req, pCI->pCorrelatedViewMasks, pCI->correlatedViewMaskCount * sizeof(uint32_t));

    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_RENDER_PASS2, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pRP = (VkRenderPass)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyRenderPass(VkDevice device, VkRenderPass rp, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!rp) return;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)rp);
    bridge_dev_send_noreply(dev, OP_DESTROY_RENDER_PASS, &req);
    vbb_free(&req);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateFramebuffer(VkDevice device, const VkFramebufferCreateInfo *pCI,
                       const VkAllocationCallbacks *pAlloc, VkFramebuffer *pFB) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    const VkFramebufferAttachmentsCreateInfo *faci = (const VkFramebufferAttachmentsCreateInfo *)
        find_pnext(pCI->pNext, VK_STRUCTURE_TYPE_FRAMEBUFFER_ATTACHMENTS_CREATE_INFO);

    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI->flags);
    vbb_put_u64(&req, (uint64_t)pCI->renderPass);
    bool imageless = (pCI->flags & VK_FRAMEBUFFER_CREATE_IMAGELESS_BIT) != 0;
    vbb_put_u32(&req, pCI->attachmentCount);
    if (!imageless && pCI->pAttachments) {
        for (uint32_t i = 0; i < pCI->attachmentCount; i++)
            vbb_put_u64(&req, (uint64_t)pCI->pAttachments[i]);
    }
    vbb_put_u32(&req, pCI->width);
    vbb_put_u32(&req, pCI->height);
    vbb_put_u32(&req, pCI->layers);
    vbb_put_u32(&req, (imageless && faci) ? faci->attachmentImageInfoCount : 0u);
    if (imageless && faci) {
        for (uint32_t i = 0; i < faci->attachmentImageInfoCount; i++) {
            const VkFramebufferAttachmentImageInfo *ai = &faci->pAttachmentImageInfos[i];
            vbb_put_u32(&req, ai->flags);
            vbb_put_u32(&req, ai->usage);
            vbb_put_u32(&req, ai->width);
            vbb_put_u32(&req, ai->height);
            vbb_put_u32(&req, ai->layerCount);
            vbb_put_u32(&req, ai->viewFormatCount);
            for (uint32_t j = 0; j < ai->viewFormatCount; j++)
                vbb_put_u32(&req, (uint32_t)ai->pViewFormats[j]);
        }
    }
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_FRAMEBUFFER, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pFB = (VkFramebuffer)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyFramebuffer(VkDevice device, VkFramebuffer fb, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!fb) return;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)fb);
    bridge_dev_send_noreply(dev, OP_DESTROY_FRAMEBUFFER, &req);
    vbb_free(&req);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateQueryPool(VkDevice device, const VkQueryPoolCreateInfo *pCI,
                     const VkAllocationCallbacks *pAlloc, VkQueryPool *pPool) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI->flags);
    vbb_put_u32(&req, (uint32_t)pCI->queryType);
    vbb_put_u32(&req, pCI->queryCount);
    vbb_put_u32(&req, pCI->pipelineStatistics);
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_QUERY_POOL, &req, &rep, &rlen);
    vbb_free(&req);
    if (r == VK_SUCCESS && rep && rlen >= 8) {
        VkBridgeReader rd; vbr_init(&rd, rep, rlen);
        *pPool = (VkQueryPool)vbr_u64(&rd);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyQueryPool(VkDevice device, VkQueryPool pool, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!pool) return;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, (uint64_t)pool);
    bridge_dev_send_noreply(dev, OP_DESTROY_QUERY_POOL, &req);
    vbb_free(&req);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkGetQueryPoolResults(VkDevice device, VkQueryPool pool, uint32_t firstQuery,
                         uint32_t queryCount, size_t dataSize, void *pData,
                         VkDeviceSize stride, VkQueryResultFlags flags) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, (uint64_t)pool);
    vbb_put_u32(&req, firstQuery);
    vbb_put_u32(&req, queryCount);
    vbb_put_u32(&req, (uint32_t)dataSize);
    vbb_put_u64(&req, stride);
    vbb_put_u32(&req, flags);
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r;
    if (!(flags & VK_QUERY_RESULT_WAIT_BIT) &&
        atomic_load_explicit(&dev->acked_seq, memory_order_acquire) <
            atomic_load_explicit(&dev->sent_seq, memory_order_acquire)) {
        r = bridge_dev_stream_rpc(dev, OP_GET_QUERY_POOL_RESULTS, &req, &rep, &rlen);
    } else {
        flush_all_queues(dev);
        r = bridge_rpc(OP_GET_QUERY_POOL_RESULTS, &req, &rep, &rlen);
    }
    vbb_free(&req);
    if ((r == VK_SUCCESS || r == VK_NOT_READY) && rep && pData && rlen >= dataSize) {
        memcpy(pData, rep, dataSize);
    }
    free(rep);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkResetQueryPool(VkDevice device, VkQueryPool pool, uint32_t firstQuery, uint32_t queryCount) {
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, (uint64_t)pool);
    vbb_put_u32(&req, firstQuery);
    vbb_put_u32(&req, queryCount);
    bridge_dev_send_noreply(dev, OP_RESET_QUERY_POOL, &req);
    vbb_free(&req);
}

/* ---------- CommandPool, CommandBuffer & Zero-Syscall vkCmd* Recording ---------- */

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkCreateCommandPool(VkDevice device, const VkCommandPoolCreateInfo *pCI,
                       const VkAllocationCallbacks *pAlloc, VkCommandPool *pPool) {
    (void)pAlloc;
    BridgeDevice *dev = (BridgeDevice *)device;
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u32(&req, pCI->flags);
    vbb_put_u32(&req, pCI->queueFamilyIndex);
    uint8_t *rep = NULL; uint32_t rlen = 0;
    VkResult r = bridge_rpc(OP_CREATE_COMMAND_POOL, &req, &rep, &rlen);
    vbb_free(&req);
    if (r != VK_SUCCESS || !rep || rlen < 8) { free(rep); return r; }
    VkBridgeReader rd; vbr_init(&rd, rep, rlen);
    uint64_t pid = vbr_u64(&rd);
    free(rep);

    BridgeCommandPool *cp = (BridgeCommandPool *)calloc(1, sizeof(*cp));
    if (!cp) return VK_ERROR_OUT_OF_HOST_MEMORY;
    cp->host_id = pid;
    cp->device = dev;
    pthread_mutex_init(&cp->lock, NULL);
    atomic_init(&cp->last_reset_seq, 0ull);
    *pPool = (VkCommandPool)ptr_to_u64(cp);
    return VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkDestroyCommandPool(VkDevice device, VkCommandPool pool, const VkAllocationCallbacks *pAlloc) {
    (void)pAlloc;
    if (!pool) return;
    flush_tls_desc_updates();
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeCommandPool *cp = (BridgeCommandPool *)u64_to_ptr((uint64_t)pool);
    for (BridgeCommandBuffer *cb = cp->cbs; cb; cb = cb->pool_next) {
        flush_cb_desc_updates(cb);
    }
    flush_all_queues(dev);
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, cp->host_id);
    bridge_rpc(OP_DESTROY_COMMAND_POOL, &req, NULL, NULL);
    vbb_free(&req);

    BridgeCommandBuffer *cb = cp->cbs;
    while (cb) {
        BridgeCommandBuffer *nx = cb->pool_next;
        if (tls_active_cb == cb) tls_active_cb = NULL;
        if (cb->recording && tls_recording_depth > 0u) tls_recording_depth--;
        vbb_free(&cb->stream);
        vbb_free(&cb->desc_writes);
        free(cb->sec_deps);
        free(cb);
        cb = nx;
    }
    pthread_mutex_destroy(&cp->lock);
    free(cp);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkResetCommandPool(VkDevice device, VkCommandPool pool, VkCommandPoolResetFlags flags) {
    flush_tls_desc_updates();
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeCommandPool *cp = (BridgeCommandPool *)u64_to_ptr((uint64_t)pool);
    pthread_mutex_lock(&cp->lock);
    for (BridgeCommandBuffer *cb = cp->cbs; cb; cb = cb->pool_next) {
        flush_cb_desc_updates(cb);
        if (tls_active_cb == cb) tls_active_cb = NULL;
        if (cb->recording) {
            cb->recording = false;
            if (tls_recording_depth > 0u) tls_recording_depth--;
        }
        vbb_reset(&cb->stream);
        cb->n_sec_deps = 0;
        cb->dirty = false;
        cb->uploaded_gen = 0;
    }
    pthread_mutex_unlock(&cp->lock);

    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, cp->host_id); vbb_put_u32(&req, flags);
    uint64_t seq = 0ull;
    VkResult r = bridge_dev_send_noreply_ex(dev, OP_RESET_COMMAND_POOL, &req, false, &seq);
    atomic_store_explicit(&cp->last_reset_seq, seq, memory_order_release);
    vbb_free(&req);
    return r;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkTrimCommandPool(VkDevice device, VkCommandPool pool, VkCommandPoolTrimFlags flags) {
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeCommandPool *cp = (BridgeCommandPool *)u64_to_ptr((uint64_t)pool);
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id); vbb_put_u64(&req, cp->host_id); vbb_put_u32(&req, flags);
    bridge_dev_send_noreply(dev, OP_TRIM_COMMAND_POOL, &req);
    vbb_free(&req);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkAllocateCommandBuffers(VkDevice device, const VkCommandBufferAllocateInfo *pAI,
                            VkCommandBuffer *pCBs) {
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeCommandPool *cp = (BridgeCommandPool *)u64_to_ptr((uint64_t)pAI->commandPool);
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, cp->host_id);
    vbb_put_u32(&req, (uint32_t)pAI->level);
    vbb_put_u32(&req, pAI->commandBufferCount);
    uint8_t *rep = NULL; uint32_t rlen = 0;
    uint64_t rseq = atomic_load_explicit(&cp->last_reset_seq, memory_order_acquire);
    VkResult r;
    if (rseq > 0ull && atomic_load_explicit(&dev->acked_seq, memory_order_acquire) < rseq) {
        r = bridge_dev_stream_rpc(dev, OP_ALLOCATE_COMMAND_BUFFERS, &req, &rep, &rlen);
    } else {
        r = bridge_rpc(OP_ALLOCATE_COMMAND_BUFFERS, &req, &rep, &rlen);
    }
    vbb_free(&req);
    if (r != VK_SUCCESS || !rep || rlen < pAI->commandBufferCount * 8u) { free(rep); return r; }

    VkBridgeReader rd; vbr_init(&rd, rep, rlen);
    pthread_mutex_lock(&cp->lock);
    for (uint32_t i = 0; i < pAI->commandBufferCount; i++) {
        BridgeCommandBuffer *cb = (BridgeCommandBuffer *)calloc(1, sizeof(*cb));
        if (!cb) { pthread_mutex_unlock(&cp->lock); free(rep); return VK_ERROR_OUT_OF_HOST_MEMORY; }
        set_loader_magic_value(cb);
        cb->host_id = vbr_u64(&rd);
        cb->device = dev;
        cb->pool = cp;
        cb->level = pAI->level;
        vbb_init(&cb->stream);
        vbb_init(&cb->desc_writes);
        cb->desc_write_count = 0u;
        cb->pool_next = cp->cbs;
        cp->cbs = cb;
        pCBs[i] = (VkCommandBuffer)cb;
    }
    pthread_mutex_unlock(&cp->lock);
    free(rep);
    return VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkFreeCommandBuffers(VkDevice device, VkCommandPool pool,
                        uint32_t count, const VkCommandBuffer *pCBs) {
    if (!count || !pCBs) return;
    flush_tls_desc_updates();
    BridgeDevice *dev = (BridgeDevice *)device;
    BridgeCommandPool *cp = (BridgeCommandPool *)u64_to_ptr((uint64_t)pool);
    for (uint32_t i = 0; i < count; i++) {
        BridgeCommandBuffer *cb = (BridgeCommandBuffer *)pCBs[i];
        if (cb) flush_cb_desc_updates(cb);
    }
    flush_all_queues(dev);
    VkBridgeBuf req; vbb_init(&req);
    vbb_put_u64(&req, dev->host_id);
    vbb_put_u64(&req, cp->host_id);
    vbb_put_u32(&req, count);
    for (uint32_t i = 0; i < count; i++) {
        BridgeCommandBuffer *cb = (BridgeCommandBuffer *)pCBs[i];
        vbb_put_u64(&req, cb ? cb->host_id : 0ull);
    }
    bridge_rpc(OP_FREE_COMMAND_BUFFERS, &req, NULL, NULL);
    vbb_free(&req);

    pthread_mutex_lock(&cp->lock);
    for (uint32_t i = 0; i < count; i++) {
        BridgeCommandBuffer *cb = (BridgeCommandBuffer *)pCBs[i];
        if (!cb) continue;
        if (tls_active_cb == cb) tls_active_cb = NULL;
        if (cb->recording && tls_recording_depth > 0u) tls_recording_depth--;
        BridgeCommandBuffer **pp = &cp->cbs;
        while (*pp && *pp != cb) pp = &(*pp)->pool_next;
        if (*pp == cb) *pp = cb->pool_next;
        vbb_free(&cb->stream);
        vbb_free(&cb->desc_writes);
        free(cb->sec_deps);
        free(cb);
    }
    pthread_mutex_unlock(&cp->lock);
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkResetCommandBuffer(VkCommandBuffer commandBuffer, VkCommandBufferResetFlags flags) {
    (void)flags;
    BridgeCommandBuffer *cb = (BridgeCommandBuffer *)commandBuffer;
    flush_cb_desc_updates(cb);
    if (tls_active_cb == cb) tls_active_cb = NULL;
    if (cb->recording) {
        cb->recording = false;
        if (tls_recording_depth > 0u) tls_recording_depth--;
        flush_tls_desc_updates();
    }
    vbb_reset(&cb->stream);
    cb->n_sec_deps = 0;
    cb->dirty = false;
    return VK_SUCCESS;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkBeginCommandBuffer(VkCommandBuffer commandBuffer, const VkCommandBufferBeginInfo *pBI) {
    BridgeCommandBuffer *cb = (BridgeCommandBuffer *)commandBuffer;
    flush_cb_desc_updates(cb);
    vbb_reset(&cb->stream);
    cb->n_sec_deps = 0;
    cb->dirty = false;
    if (!cb->recording) {
        cb->recording = true;
        tls_recording_depth++;
        if (tls_recording_depth == 1u) {
            tls_active_cb = cb;
        } else {
            if (tls_active_cb) {
                flush_cb_desc_updates(tls_active_cb);
                tls_active_cb = NULL;
            }
        }
    }
    cb->begin_flags = pBI ? pBI->flags : 0u;
    if (pBI && pBI->pInheritanceInfo) {
        cb->has_inh = true;
        cb->inh = *pBI->pInheritanceInfo;
    } else {
        cb->has_inh = false;
    }
    return VK_SUCCESS;
}

static VKAPI_ATTR VkResult VKAPI_CALL
cl_vkEndCommandBuffer(VkCommandBuffer commandBuffer) {
    BridgeCommandBuffer *cb = (BridgeCommandBuffer *)commandBuffer;
    bool was_active = (tls_active_cb == cb);
    if (was_active) tls_active_cb = NULL;
    if (cb->recording) {
        cb->recording = false;
        if (tls_recording_depth > 0u) tls_recording_depth--;
    }
    /* Keep cb->desc_writes attached for inline delivery inside OP_QUEUE_SUBMIT! Only flush tls_desc. */
    if (!was_active || (tls_desc && tls_desc->write_count > 0u)) {
        flush_tls_desc_updates();
    }
    vbb_put_u8(&cb->stream, (uint8_t)CMD_END);
    if (cb->stream.oom) return VK_ERROR_OUT_OF_HOST_MEMORY;
    cb->dirty = true;
    cb->generation++;
    return VK_SUCCESS;
}

/* ---- Zero-syscall vkCmd* recorders ---- */

#define CB_STREAM(cmd) (&((BridgeCommandBuffer *)(cmd))->stream)

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdBindPipeline(VkCommandBuffer cmd, VkPipelineBindPoint bp, VkPipeline pipe) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_BIND_PIPELINE);
    vbb_put_u32(b, (uint32_t)bp);
    vbb_put_u64(b, (uint64_t)pipe);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdSetViewport(VkCommandBuffer cmd, uint32_t first, uint32_t count, const VkViewport *vps) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_SET_VIEWPORT);
    vbb_put_u32(b, first);
    vbb_put_u32(b, count);
    vbb_put_bytes(b, vps, count * sizeof(VkViewport));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdSetScissor(VkCommandBuffer cmd, uint32_t first, uint32_t count, const VkRect2D *scs) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_SET_SCISSOR);
    vbb_put_u32(b, first);
    vbb_put_u32(b, count);
    vbb_put_bytes(b, scs, count * sizeof(VkRect2D));
}

static VKAPI_ATTR void VKAPI_CALL cl_vkCmdSetLineWidth(VkCommandBuffer cmd, float w) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_SET_LINE_WIDTH); vbb_put_f32(b, w);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdSetDepthBias(VkCommandBuffer cmd, float cf, float clamp, float sf) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_SET_DEPTH_BIAS);
    vbb_put_f32(b, cf); vbb_put_f32(b, clamp); vbb_put_f32(b, sf);
}

static VKAPI_ATTR void VKAPI_CALL cl_vkCmdSetBlendConstants(VkCommandBuffer cmd, const float c[4]) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_SET_BLEND_CONSTANTS); vbb_put_bytes(b, c, 16);
}

static VKAPI_ATTR void VKAPI_CALL cl_vkCmdSetDepthBounds(VkCommandBuffer cmd, float mn, float mx) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_SET_DEPTH_BOUNDS); vbb_put_f32(b, mn); vbb_put_f32(b, mx);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdSetStencilCompareMask(VkCommandBuffer cmd, VkStencilFaceFlags face, uint32_t mask) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_SET_STENCIL_COMPARE_MASK); vbb_put_u32(b, face); vbb_put_u32(b, mask);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdSetStencilWriteMask(VkCommandBuffer cmd, VkStencilFaceFlags face, uint32_t mask) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_SET_STENCIL_WRITE_MASK); vbb_put_u32(b, face); vbb_put_u32(b, mask);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdSetStencilReference(VkCommandBuffer cmd, VkStencilFaceFlags face, uint32_t ref) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_SET_STENCIL_REFERENCE); vbb_put_u32(b, face); vbb_put_u32(b, ref);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdBindDescriptorSets(VkCommandBuffer cmd, VkPipelineBindPoint bp, VkPipelineLayout layout,
                           uint32_t firstSet, uint32_t setCount, const VkDescriptorSet *pSets,
                           uint32_t dynCount, const uint32_t *pDynOffsets) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_BIND_DESCRIPTOR_SETS);
    vbb_put_u32(b, (uint32_t)bp);
    vbb_put_u64(b, (uint64_t)layout);
    vbb_put_u32(b, firstSet);
    vbb_put_u32(b, setCount);
    for (uint32_t i = 0; i < setCount; i++) vbb_put_u64(b, (uint64_t)pSets[i]);
    vbb_put_u32(b, dynCount);
    if (dynCount) vbb_put_bytes(b, pDynOffsets, dynCount * sizeof(uint32_t));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdBindIndexBuffer(VkCommandBuffer cmd, VkBuffer buf, VkDeviceSize off, VkIndexType it) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_BIND_INDEX_BUFFER);
    vbb_put_u64(b, (uint64_t)buf); vbb_put_u64(b, off); vbb_put_u32(b, (uint32_t)it);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdBindVertexBuffers(VkCommandBuffer cmd, uint32_t first, uint32_t count,
                          const VkBuffer *pBufs, const VkDeviceSize *pOffs) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_BIND_VERTEX_BUFFERS);
    vbb_put_u32(b, first);
    vbb_put_u32(b, count);
    for (uint32_t i = 0; i < count; i++) vbb_put_u64(b, (uint64_t)pBufs[i]);
    vbb_put_bytes(b, pOffs, count * sizeof(VkDeviceSize));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdDraw(VkCommandBuffer cmd, uint32_t vc, uint32_t ic, uint32_t fv, uint32_t fi) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_DRAW);
    vbb_put_u32(b, vc); vbb_put_u32(b, ic); vbb_put_u32(b, fv); vbb_put_u32(b, fi);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdDrawIndexed(VkCommandBuffer cmd, uint32_t ic, uint32_t instc,
                    uint32_t fi, int32_t vo, uint32_t finst) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_DRAW_INDEXED);
    vbb_put_u32(b, ic); vbb_put_u32(b, instc); vbb_put_u32(b, fi);
    vbb_put_i32(b, vo); vbb_put_u32(b, finst);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdDrawIndirect(VkCommandBuffer cmd, VkBuffer buf, VkDeviceSize off, uint32_t cnt, uint32_t stride) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_DRAW_INDIRECT);
    vbb_put_u64(b, (uint64_t)buf); vbb_put_u64(b, off); vbb_put_u32(b, cnt); vbb_put_u32(b, stride);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdDrawIndexedIndirect(VkCommandBuffer cmd, VkBuffer buf, VkDeviceSize off, uint32_t cnt, uint32_t stride) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_DRAW_INDEXED_INDIRECT);
    vbb_put_u64(b, (uint64_t)buf); vbb_put_u64(b, off); vbb_put_u32(b, cnt); vbb_put_u32(b, stride);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdDrawIndirectCount(VkCommandBuffer cmd, VkBuffer buf, VkDeviceSize off,
                          VkBuffer cbuf, VkDeviceSize coff, uint32_t maxc, uint32_t stride) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_DRAW_INDIRECT_COUNT);
    vbb_put_u64(b, (uint64_t)buf); vbb_put_u64(b, off);
    vbb_put_u64(b, (uint64_t)cbuf); vbb_put_u64(b, coff);
    vbb_put_u32(b, maxc); vbb_put_u32(b, stride);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdDrawIndexedIndirectCount(VkCommandBuffer cmd, VkBuffer buf, VkDeviceSize off,
                                 VkBuffer cbuf, VkDeviceSize coff, uint32_t maxc, uint32_t stride) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_DRAW_INDEXED_INDIRECT_COUNT);
    vbb_put_u64(b, (uint64_t)buf); vbb_put_u64(b, off);
    vbb_put_u64(b, (uint64_t)cbuf); vbb_put_u64(b, coff);
    vbb_put_u32(b, maxc); vbb_put_u32(b, stride);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdDispatch(VkCommandBuffer cmd, uint32_t gx, uint32_t gy, uint32_t gz) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_DISPATCH);
    vbb_put_u32(b, gx); vbb_put_u32(b, gy); vbb_put_u32(b, gz);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdDispatchIndirect(VkCommandBuffer cmd, VkBuffer buf, VkDeviceSize off) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_DISPATCH_INDIRECT); vbb_put_u64(b, (uint64_t)buf); vbb_put_u64(b, off);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdCopyBuffer(VkCommandBuffer cmd, VkBuffer src, VkBuffer dst,
                   uint32_t cnt, const VkBufferCopy *regs) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_COPY_BUFFER);
    vbb_put_u64(b, (uint64_t)src); vbb_put_u64(b, (uint64_t)dst);
    vbb_put_u32(b, cnt); vbb_put_bytes(b, regs, cnt * sizeof(VkBufferCopy));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdCopyImage(VkCommandBuffer cmd, VkImage src, VkImageLayout sl,
                  VkImage dst, VkImageLayout dl, uint32_t cnt, const VkImageCopy *regs) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_COPY_IMAGE);
    vbb_put_u64(b, (uint64_t)src); vbb_put_u32(b, (uint32_t)sl);
    vbb_put_u64(b, (uint64_t)dst); vbb_put_u32(b, (uint32_t)dl);
    vbb_put_u32(b, cnt); vbb_put_bytes(b, regs, cnt * sizeof(VkImageCopy));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdBlitImage(VkCommandBuffer cmd, VkImage src, VkImageLayout sl,
                  VkImage dst, VkImageLayout dl, uint32_t cnt, const VkImageBlit *regs, VkFilter flt) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_BLIT_IMAGE);
    vbb_put_u64(b, (uint64_t)src); vbb_put_u32(b, (uint32_t)sl);
    vbb_put_u64(b, (uint64_t)dst); vbb_put_u32(b, (uint32_t)dl);
    vbb_put_u32(b, cnt); vbb_put_bytes(b, regs, cnt * sizeof(VkImageBlit));
    vbb_put_u32(b, (uint32_t)flt);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdCopyBufferToImage(VkCommandBuffer cmd, VkBuffer src, VkImage dst,
                          VkImageLayout dl, uint32_t cnt, const VkBufferImageCopy *regs) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_COPY_BUFFER_TO_IMAGE);
    vbb_put_u64(b, (uint64_t)src); vbb_put_u64(b, (uint64_t)dst);
    vbb_put_u32(b, (uint32_t)dl);
    vbb_put_u32(b, cnt); vbb_put_bytes(b, regs, cnt * sizeof(VkBufferImageCopy));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdCopyImageToBuffer(VkCommandBuffer cmd, VkImage src, VkImageLayout sl,
                          VkBuffer dst, uint32_t cnt, const VkBufferImageCopy *regs) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_COPY_IMAGE_TO_BUFFER);
    vbb_put_u64(b, (uint64_t)src); vbb_put_u32(b, (uint32_t)sl);
    vbb_put_u64(b, (uint64_t)dst);
    vbb_put_u32(b, cnt); vbb_put_bytes(b, regs, cnt * sizeof(VkBufferImageCopy));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdUpdateBuffer(VkCommandBuffer cmd, VkBuffer dst, VkDeviceSize off,
                     VkDeviceSize sz, const void *pData) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_UPDATE_BUFFER);
    vbb_put_u64(b, (uint64_t)dst); vbb_put_u64(b, off);
    vbb_put_u32(b, (uint32_t)sz); vbb_put_bytes(b, pData, (size_t)sz);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdFillBuffer(VkCommandBuffer cmd, VkBuffer dst, VkDeviceSize off, VkDeviceSize sz, uint32_t data) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_FILL_BUFFER);
    vbb_put_u64(b, (uint64_t)dst); vbb_put_u64(b, off); vbb_put_u64(b, sz); vbb_put_u32(b, data);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdClearColorImage(VkCommandBuffer cmd, VkImage img, VkImageLayout lay,
                        const VkClearColorValue *col, uint32_t cnt, const VkImageSubresourceRange *rngs) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_CLEAR_COLOR_IMAGE);
    vbb_put_u64(b, (uint64_t)img); vbb_put_u32(b, (uint32_t)lay);
    vbb_put_bytes(b, col, sizeof(*col));
    vbb_put_u32(b, cnt); vbb_put_bytes(b, rngs, cnt * sizeof(VkImageSubresourceRange));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdClearDepthStencilImage(VkCommandBuffer cmd, VkImage img, VkImageLayout lay,
                               const VkClearDepthStencilValue *ds,
                               uint32_t cnt, const VkImageSubresourceRange *rngs) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_CLEAR_DEPTH_STENCIL_IMAGE);
    vbb_put_u64(b, (uint64_t)img); vbb_put_u32(b, (uint32_t)lay);
    vbb_put_bytes(b, ds, sizeof(*ds));
    vbb_put_u32(b, cnt); vbb_put_bytes(b, rngs, cnt * sizeof(VkImageSubresourceRange));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdClearAttachments(VkCommandBuffer cmd, uint32_t ac, const VkClearAttachment *as,
                         uint32_t rc, const VkClearRect *rs) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_CLEAR_ATTACHMENTS);
    vbb_put_u32(b, ac); vbb_put_bytes(b, as, ac * sizeof(VkClearAttachment));
    vbb_put_u32(b, rc); vbb_put_bytes(b, rs, rc * sizeof(VkClearRect));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdResolveImage(VkCommandBuffer cmd, VkImage src, VkImageLayout sl,
                     VkImage dst, VkImageLayout dl, uint32_t cnt, const VkImageResolve *regs) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_RESOLVE_IMAGE);
    vbb_put_u64(b, (uint64_t)src); vbb_put_u32(b, (uint32_t)sl);
    vbb_put_u64(b, (uint64_t)dst); vbb_put_u32(b, (uint32_t)dl);
    vbb_put_u32(b, cnt); vbb_put_bytes(b, regs, cnt * sizeof(VkImageResolve));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdSetEvent(VkCommandBuffer cmd, VkEvent ev, VkPipelineStageFlags sm) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_SET_EVENT); vbb_put_u64(b, (uint64_t)ev); vbb_put_u32(b, sm);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdResetEvent(VkCommandBuffer cmd, VkEvent ev, VkPipelineStageFlags sm) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_RESET_EVENT); vbb_put_u64(b, (uint64_t)ev); vbb_put_u32(b, sm);
}

static void pack_barriers(VkBridgeBuf *b,
                          uint32_t mbc, const VkMemoryBarrier *mbs,
                          uint32_t bmbc, const VkBufferMemoryBarrier *bmbs,
                          uint32_t imbc, const VkImageMemoryBarrier *imbs) {
    vbb_put_u32(b, mbc);
    for (uint32_t i = 0; i < mbc; i++) {
        vbb_put_u32(b, mbs[i].srcAccessMask);
        vbb_put_u32(b, mbs[i].dstAccessMask);
    }
    vbb_put_u32(b, bmbc);
    for (uint32_t i = 0; i < bmbc; i++) {
        vbb_put_u32(b, bmbs[i].srcAccessMask);
        vbb_put_u32(b, bmbs[i].dstAccessMask);
        vbb_put_u32(b, bmbs[i].srcQueueFamilyIndex);
        vbb_put_u32(b, bmbs[i].dstQueueFamilyIndex);
        vbb_put_u64(b, (uint64_t)bmbs[i].buffer);
        vbb_put_u64(b, bmbs[i].offset);
        vbb_put_u64(b, bmbs[i].size);
    }
    vbb_put_u32(b, imbc);
    for (uint32_t i = 0; i < imbc; i++) {
        vbb_put_u32(b, imbs[i].srcAccessMask);
        vbb_put_u32(b, imbs[i].dstAccessMask);
        vbb_put_u32(b, (uint32_t)imbs[i].oldLayout);
        vbb_put_u32(b, (uint32_t)imbs[i].newLayout);
        vbb_put_u32(b, imbs[i].srcQueueFamilyIndex);
        vbb_put_u32(b, imbs[i].dstQueueFamilyIndex);
        vbb_put_u64(b, (uint64_t)imbs[i].image);
        vbb_put_bytes(b, &imbs[i].subresourceRange, sizeof(VkImageSubresourceRange));
    }
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdWaitEvents(VkCommandBuffer cmd, uint32_t ec, const VkEvent *evs,
                   VkPipelineStageFlags srcStage, VkPipelineStageFlags dstStage,
                   uint32_t mbc, const VkMemoryBarrier *mbs,
                   uint32_t bmbc, const VkBufferMemoryBarrier *bmbs,
                   uint32_t imbc, const VkImageMemoryBarrier *imbs) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_WAIT_EVENTS);
    vbb_put_u32(b, ec);
    for (uint32_t i = 0; i < ec; i++) vbb_put_u64(b, (uint64_t)evs[i]);
    vbb_put_u32(b, srcStage);
    vbb_put_u32(b, dstStage);
    pack_barriers(b, mbc, mbs, bmbc, bmbs, imbc, imbs);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdPipelineBarrier(VkCommandBuffer cmd,
                        VkPipelineStageFlags srcStage, VkPipelineStageFlags dstStage,
                        VkDependencyFlags depFlags,
                        uint32_t mbc, const VkMemoryBarrier *mbs,
                        uint32_t bmbc, const VkBufferMemoryBarrier *bmbs,
                        uint32_t imbc, const VkImageMemoryBarrier *imbs) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_PIPELINE_BARRIER);
    vbb_put_u32(b, srcStage);
    vbb_put_u32(b, dstStage);
    vbb_put_u32(b, depFlags);
    pack_barriers(b, mbc, mbs, bmbc, bmbs, imbc, imbs);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdBeginQuery(VkCommandBuffer cmd, VkQueryPool qp, uint32_t q, VkQueryControlFlags fl) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_BEGIN_QUERY);
    vbb_put_u64(b, (uint64_t)qp); vbb_put_u32(b, q); vbb_put_u32(b, fl);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdEndQuery(VkCommandBuffer cmd, VkQueryPool qp, uint32_t q) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_END_QUERY); vbb_put_u64(b, (uint64_t)qp); vbb_put_u32(b, q);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdResetQueryPool(VkCommandBuffer cmd, VkQueryPool qp, uint32_t fq, uint32_t qc) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_RESET_QUERY_POOL);
    vbb_put_u64(b, (uint64_t)qp); vbb_put_u32(b, fq); vbb_put_u32(b, qc);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdWriteTimestamp(VkCommandBuffer cmd, VkPipelineStageFlagBits ps, VkQueryPool qp, uint32_t q) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_WRITE_TIMESTAMP);
    vbb_put_u32(b, (uint32_t)ps); vbb_put_u64(b, (uint64_t)qp); vbb_put_u32(b, q);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdCopyQueryPoolResults(VkCommandBuffer cmd, VkQueryPool qp, uint32_t fq, uint32_t qc,
                             VkBuffer dst, VkDeviceSize off, VkDeviceSize stride, VkQueryResultFlags fl) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_COPY_QUERY_POOL_RESULTS);
    vbb_put_u64(b, (uint64_t)qp); vbb_put_u32(b, fq); vbb_put_u32(b, qc);
    vbb_put_u64(b, (uint64_t)dst); vbb_put_u64(b, off); vbb_put_u64(b, stride); vbb_put_u32(b, fl);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdPushConstants(VkCommandBuffer cmd, VkPipelineLayout layout, VkShaderStageFlags sf,
                      uint32_t off, uint32_t sz, const void *pVals) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_PUSH_CONSTANTS);
    vbb_put_u64(b, (uint64_t)layout); vbb_put_u32(b, sf);
    vbb_put_u32(b, off); vbb_put_u32(b, sz); vbb_put_bytes(b, pVals, sz);
}

static void pack_rp_begin(VkBridgeBuf *b, const VkRenderPassBeginInfo *rpbi) {
    vbb_put_u64(b, (uint64_t)rpbi->renderPass);
    vbb_put_u64(b, (uint64_t)rpbi->framebuffer);
    vbb_put_bytes(b, &rpbi->renderArea, sizeof(VkRect2D));
    vbb_put_u32(b, rpbi->clearValueCount);
    if (rpbi->clearValueCount && rpbi->pClearValues)
        vbb_put_bytes(b, rpbi->pClearValues, rpbi->clearValueCount * sizeof(VkClearValue));
    const VkRenderPassAttachmentBeginInfo *abi = (const VkRenderPassAttachmentBeginInfo *)
        find_pnext(rpbi->pNext, VK_STRUCTURE_TYPE_RENDER_PASS_ATTACHMENT_BEGIN_INFO);
    vbb_put_u32(b, abi ? abi->attachmentCount : 0u);
    if (abi && abi->attachmentCount) {
        for (uint32_t i = 0; i < abi->attachmentCount; i++)
            vbb_put_u64(b, (uint64_t)abi->pAttachments[i]);
    }
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdBeginRenderPass(VkCommandBuffer cmd, const VkRenderPassBeginInfo *rpbi, VkSubpassContents c) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_BEGIN_RENDER_PASS);
    pack_rp_begin(b, rpbi);
    vbb_put_u32(b, (uint32_t)c);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdBeginRenderPass2(VkCommandBuffer cmd, const VkRenderPassBeginInfo *rpbi,
                         const VkSubpassBeginInfo *sbi) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_BEGIN_RENDER_PASS2);
    pack_rp_begin(b, rpbi);
    vbb_put_u32(b, sbi ? (uint32_t)sbi->contents : 0u);
}

static VKAPI_ATTR void VKAPI_CALL cl_vkCmdNextSubpass(VkCommandBuffer cmd, VkSubpassContents c) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_NEXT_SUBPASS); vbb_put_u32(b, (uint32_t)c);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdNextSubpass2(VkCommandBuffer cmd, const VkSubpassBeginInfo *sbi, const VkSubpassEndInfo *sei) {
    (void)sei;
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_NEXT_SUBPASS2); vbb_put_u32(b, sbi ? (uint32_t)sbi->contents : 0u);
}

static VKAPI_ATTR void VKAPI_CALL cl_vkCmdEndRenderPass(VkCommandBuffer cmd) {
    vbb_put_u8(CB_STREAM(cmd), CMD_END_RENDER_PASS);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdEndRenderPass2(VkCommandBuffer cmd, const VkSubpassEndInfo *sei) {
    (void)sei;
    vbb_put_u8(CB_STREAM(cmd), CMD_END_RENDER_PASS2);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdExecuteCommands(VkCommandBuffer cmd, uint32_t cnt, const VkCommandBuffer *pCBs) {
    BridgeCommandBuffer *parent = (BridgeCommandBuffer *)cmd;
    VkBridgeBuf *b = &parent->stream;
    vbb_put_u8(b, CMD_EXECUTE_COMMANDS);
    vbb_put_u32(b, cnt);
    for (uint32_t i = 0; i < cnt; i++) {
        BridgeCommandBuffer *sec = (BridgeCommandBuffer *)pCBs[i];
        vbb_put_u64(b, sec->host_id);
        if (parent->n_sec_deps == parent->cap_sec_deps) {
            uint32_t nc = parent->cap_sec_deps ? parent->cap_sec_deps * 2 : 8;
            BridgeCommandBuffer **p = (BridgeCommandBuffer **)realloc(parent->sec_deps, nc * sizeof(*p));
            if (p) { parent->sec_deps = p; parent->cap_sec_deps = nc; }
        }
        if (parent->n_sec_deps < parent->cap_sec_deps) {
            parent->sec_deps[parent->n_sec_deps++] = sec;
        }
    }
}

/* VK_EXT_transform_feedback */
static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdBindTransformFeedbackBuffersEXT(VkCommandBuffer cmd, uint32_t first, uint32_t cnt,
                                        const VkBuffer *pBufs, const VkDeviceSize *pOffs,
                                        const VkDeviceSize *pSizes) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_BIND_TF_BUFFERS);
    vbb_put_u32(b, first); vbb_put_u32(b, cnt);
    for (uint32_t i = 0; i < cnt; i++) vbb_put_u64(b, (uint64_t)pBufs[i]);
    vbb_put_bytes(b, pOffs, cnt * sizeof(VkDeviceSize));
    vbb_put_u8(b, pSizes ? 1u : 0u);
    if (pSizes) vbb_put_bytes(b, pSizes, cnt * sizeof(VkDeviceSize));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdBeginTransformFeedbackEXT(VkCommandBuffer cmd, uint32_t first, uint32_t cnt,
                                  const VkBuffer *pCBufs, const VkDeviceSize *pCOffs) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_BEGIN_TF);
    vbb_put_u32(b, first); vbb_put_u32(b, cnt);
    vbb_put_u8(b, pCBufs ? 1u : 0u);
    if (pCBufs) { for (uint32_t i = 0; i < cnt; i++) vbb_put_u64(b, (uint64_t)pCBufs[i]); }
    vbb_put_u8(b, pCOffs ? 1u : 0u);
    if (pCOffs) vbb_put_bytes(b, pCOffs, cnt * sizeof(VkDeviceSize));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdEndTransformFeedbackEXT(VkCommandBuffer cmd, uint32_t first, uint32_t cnt,
                                const VkBuffer *pCBufs, const VkDeviceSize *pCOffs) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_END_TF);
    vbb_put_u32(b, first); vbb_put_u32(b, cnt);
    vbb_put_u8(b, pCBufs ? 1u : 0u);
    if (pCBufs) { for (uint32_t i = 0; i < cnt; i++) vbb_put_u64(b, (uint64_t)pCBufs[i]); }
    vbb_put_u8(b, pCOffs ? 1u : 0u);
    if (pCOffs) vbb_put_bytes(b, pCOffs, cnt * sizeof(VkDeviceSize));
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdBeginQueryIndexedEXT(VkCommandBuffer cmd, VkQueryPool qp, uint32_t q,
                             VkQueryControlFlags fl, uint32_t idx) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_BEGIN_QUERY_INDEXED);
    vbb_put_u64(b, (uint64_t)qp); vbb_put_u32(b, q); vbb_put_u32(b, fl); vbb_put_u32(b, idx);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdEndQueryIndexedEXT(VkCommandBuffer cmd, VkQueryPool qp, uint32_t q, uint32_t idx) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_END_QUERY_INDEXED);
    vbb_put_u64(b, (uint64_t)qp); vbb_put_u32(b, q); vbb_put_u32(b, idx);
}

static VKAPI_ATTR void VKAPI_CALL
cl_vkCmdDrawIndirectByteCountEXT(VkCommandBuffer cmd, uint32_t instCnt, uint32_t firstInst,
                                 VkBuffer cbuf, VkDeviceSize coff, uint32_t cOff, uint32_t stride) {
    VkBridgeBuf *b = CB_STREAM(cmd);
    vbb_put_u8(b, CMD_DRAW_INDIRECT_BYTE_COUNT);
    vbb_put_u32(b, instCnt); vbb_put_u32(b, firstInst);
    vbb_put_u64(b, (uint64_t)cbuf); vbb_put_u64(b, coff);
    vbb_put_u32(b, cOff); vbb_put_u32(b, stride);
}

/* ---------- Dispatch Tables & ICD Entrypoints ---------- */

typedef struct {
    const char *name;
    PFN_vkVoidFunction fn;
} ProcEntry;

static VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL cl_vkGetDeviceProcAddr(VkDevice, const char *);
static VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL cl_vkGetInstanceProcAddr(VkInstance, const char *);

static const ProcEntry kDeviceProcs[] = {
    { "vkGetDeviceProcAddr", (PFN_vkVoidFunction)cl_vkGetDeviceProcAddr },
    { "vkDestroyDevice", (PFN_vkVoidFunction)cl_vkDestroyDevice },
    { "vkGetDeviceQueue", (PFN_vkVoidFunction)cl_vkGetDeviceQueue },
    { "vkGetDeviceQueue2", (PFN_vkVoidFunction)cl_vkGetDeviceQueue2 },
    { "vkQueueSubmit", (PFN_vkVoidFunction)cl_vkQueueSubmit },
    { "vkQueueWaitIdle", (PFN_vkVoidFunction)cl_vkQueueWaitIdle },
    { "vkDeviceWaitIdle", (PFN_vkVoidFunction)cl_vkDeviceWaitIdle },
    { "vkCreateFence", (PFN_vkVoidFunction)cl_vkCreateFence },
    { "vkDestroyFence", (PFN_vkVoidFunction)cl_vkDestroyFence },
    { "vkResetFences", (PFN_vkVoidFunction)cl_vkResetFences },
    { "vkGetFenceStatus", (PFN_vkVoidFunction)cl_vkGetFenceStatus },
    { "vkWaitForFences", (PFN_vkVoidFunction)cl_vkWaitForFences },
    { "vkCreateSemaphore", (PFN_vkVoidFunction)cl_vkCreateSemaphore },
    { "vkDestroySemaphore", (PFN_vkVoidFunction)cl_vkDestroySemaphore },
    { "vkGetSemaphoreCounterValue", (PFN_vkVoidFunction)cl_vkGetSemaphoreCounterValue },
    { "vkGetSemaphoreCounterValueKHR", (PFN_vkVoidFunction)cl_vkGetSemaphoreCounterValue },
    { "vkWaitSemaphores", (PFN_vkVoidFunction)cl_vkWaitSemaphores },
    { "vkWaitSemaphoresKHR", (PFN_vkVoidFunction)cl_vkWaitSemaphores },
    { "vkSignalSemaphore", (PFN_vkVoidFunction)cl_vkSignalSemaphore },
    { "vkSignalSemaphoreKHR", (PFN_vkVoidFunction)cl_vkSignalSemaphore },
    { "vkCreateEvent", (PFN_vkVoidFunction)cl_vkCreateEvent },
    { "vkDestroyEvent", (PFN_vkVoidFunction)cl_vkDestroyEvent },
    { "vkGetEventStatus", (PFN_vkVoidFunction)cl_vkGetEventStatus },
    { "vkSetEvent", (PFN_vkVoidFunction)cl_vkSetEvent },
    { "vkResetEvent", (PFN_vkVoidFunction)cl_vkResetEvent },
    { "vkAllocateMemory", (PFN_vkVoidFunction)cl_vkAllocateMemory },
    { "vkFreeMemory", (PFN_vkVoidFunction)cl_vkFreeMemory },
    { "vkMapMemory", (PFN_vkVoidFunction)cl_vkMapMemory },
    { "vkUnmapMemory", (PFN_vkVoidFunction)cl_vkUnmapMemory },
    { "vkFlushMappedMemoryRanges", (PFN_vkVoidFunction)cl_vkFlushMappedMemoryRanges },
    { "vkInvalidateMappedMemoryRanges", (PFN_vkVoidFunction)cl_vkInvalidateMappedMemoryRanges },
    { "vkGetDeviceMemoryCommitment", (PFN_vkVoidFunction)cl_vkGetDeviceMemoryCommitment },
    { "vkGetMemoryFdKHR", (PFN_vkVoidFunction)cl_vkGetMemoryFdKHR },
    { "vkGetMemoryFdPropertiesKHR", (PFN_vkVoidFunction)cl_vkGetMemoryFdPropertiesKHR },
    { "vkCreateBuffer", (PFN_vkVoidFunction)cl_vkCreateBuffer },
    { "vkDestroyBuffer", (PFN_vkVoidFunction)cl_vkDestroyBuffer },
    { "vkGetBufferMemoryRequirements", (PFN_vkVoidFunction)cl_vkGetBufferMemoryRequirements },
    { "vkGetBufferMemoryRequirements2", (PFN_vkVoidFunction)cl_vkGetBufferMemoryRequirements2 },
    { "vkGetBufferMemoryRequirements2KHR", (PFN_vkVoidFunction)cl_vkGetBufferMemoryRequirements2 },
    { "vkBindBufferMemory", (PFN_vkVoidFunction)cl_vkBindBufferMemory },
    { "vkBindBufferMemory2", (PFN_vkVoidFunction)cl_vkBindBufferMemory2 },
    { "vkBindBufferMemory2KHR", (PFN_vkVoidFunction)cl_vkBindBufferMemory2 },
    { "vkGetBufferDeviceAddress", (PFN_vkVoidFunction)cl_vkGetBufferDeviceAddress },
    { "vkGetBufferDeviceAddressKHR", (PFN_vkVoidFunction)cl_vkGetBufferDeviceAddress },
    { "vkCreateBufferView", (PFN_vkVoidFunction)cl_vkCreateBufferView },
    { "vkDestroyBufferView", (PFN_vkVoidFunction)cl_vkDestroyBufferView },
    { "vkCreateImage", (PFN_vkVoidFunction)cl_vkCreateImage },
    { "vkDestroyImage", (PFN_vkVoidFunction)cl_vkDestroyImage },
    { "vkGetImageMemoryRequirements", (PFN_vkVoidFunction)cl_vkGetImageMemoryRequirements },
    { "vkGetImageMemoryRequirements2", (PFN_vkVoidFunction)cl_vkGetImageMemoryRequirements2 },
    { "vkGetImageMemoryRequirements2KHR", (PFN_vkVoidFunction)cl_vkGetImageMemoryRequirements2 },
    { "vkGetImageSubresourceLayout", (PFN_vkVoidFunction)cl_vkGetImageSubresourceLayout },
    { "vkBindImageMemory", (PFN_vkVoidFunction)cl_vkBindImageMemory },
    { "vkBindImageMemory2", (PFN_vkVoidFunction)cl_vkBindImageMemory2 },
    { "vkBindImageMemory2KHR", (PFN_vkVoidFunction)cl_vkBindImageMemory2 },
    { "vkCreateImageView", (PFN_vkVoidFunction)cl_vkCreateImageView },
    { "vkDestroyImageView", (PFN_vkVoidFunction)cl_vkDestroyImageView },
    { "vkCreateSampler", (PFN_vkVoidFunction)cl_vkCreateSampler },
    { "vkDestroySampler", (PFN_vkVoidFunction)cl_vkDestroySampler },
    { "vkCreateShaderModule", (PFN_vkVoidFunction)cl_vkCreateShaderModule },
    { "vkDestroyShaderModule", (PFN_vkVoidFunction)cl_vkDestroyShaderModule },
    { "vkCreatePipelineCache", (PFN_vkVoidFunction)cl_vkCreatePipelineCache },
    { "vkDestroyPipelineCache", (PFN_vkVoidFunction)cl_vkDestroyPipelineCache },
    { "vkGetPipelineCacheData", (PFN_vkVoidFunction)cl_vkGetPipelineCacheData },
    { "vkMergePipelineCaches", (PFN_vkVoidFunction)cl_vkMergePipelineCaches },
    { "vkCreatePipelineLayout", (PFN_vkVoidFunction)cl_vkCreatePipelineLayout },
    { "vkDestroyPipelineLayout", (PFN_vkVoidFunction)cl_vkDestroyPipelineLayout },
    { "vkCreateGraphicsPipelines", (PFN_vkVoidFunction)cl_vkCreateGraphicsPipelines },
    { "vkCreateComputePipelines", (PFN_vkVoidFunction)cl_vkCreateComputePipelines },
    { "vkDestroyPipeline", (PFN_vkVoidFunction)cl_vkDestroyPipeline },
    { "vkCreateDescriptorSetLayout", (PFN_vkVoidFunction)cl_vkCreateDescriptorSetLayout },
    { "vkDestroyDescriptorSetLayout", (PFN_vkVoidFunction)cl_vkDestroyDescriptorSetLayout },
    { "vkGetDescriptorSetLayoutSupport", (PFN_vkVoidFunction)cl_vkGetDescriptorSetLayoutSupport },
    { "vkGetDescriptorSetLayoutSupportKHR", (PFN_vkVoidFunction)cl_vkGetDescriptorSetLayoutSupport },
    { "vkCreateDescriptorPool", (PFN_vkVoidFunction)cl_vkCreateDescriptorPool },
    { "vkDestroyDescriptorPool", (PFN_vkVoidFunction)cl_vkDestroyDescriptorPool },
    { "vkResetDescriptorPool", (PFN_vkVoidFunction)cl_vkResetDescriptorPool },
    { "vkAllocateDescriptorSets", (PFN_vkVoidFunction)cl_vkAllocateDescriptorSets },
    { "vkFreeDescriptorSets", (PFN_vkVoidFunction)cl_vkFreeDescriptorSets },
    { "vkUpdateDescriptorSets", (PFN_vkVoidFunction)cl_vkUpdateDescriptorSets },
    { "vkCreateDescriptorUpdateTemplate", (PFN_vkVoidFunction)cl_vkCreateDescriptorUpdateTemplate },
    { "vkCreateDescriptorUpdateTemplateKHR", (PFN_vkVoidFunction)cl_vkCreateDescriptorUpdateTemplate },
    { "vkDestroyDescriptorUpdateTemplate", (PFN_vkVoidFunction)cl_vkDestroyDescriptorUpdateTemplate },
    { "vkDestroyDescriptorUpdateTemplateKHR", (PFN_vkVoidFunction)cl_vkDestroyDescriptorUpdateTemplate },
    { "vkUpdateDescriptorSetWithTemplate", (PFN_vkVoidFunction)cl_vkUpdateDescriptorSetWithTemplate },
    { "vkUpdateDescriptorSetWithTemplateKHR", (PFN_vkVoidFunction)cl_vkUpdateDescriptorSetWithTemplate },
    { "vkCreateRenderPass", (PFN_vkVoidFunction)cl_vkCreateRenderPass },
    { "vkCreateRenderPass2", (PFN_vkVoidFunction)cl_vkCreateRenderPass2 },
    { "vkCreateRenderPass2KHR", (PFN_vkVoidFunction)cl_vkCreateRenderPass2 },
    { "vkDestroyRenderPass", (PFN_vkVoidFunction)cl_vkDestroyRenderPass },
    { "vkCreateFramebuffer", (PFN_vkVoidFunction)cl_vkCreateFramebuffer },
    { "vkDestroyFramebuffer", (PFN_vkVoidFunction)cl_vkDestroyFramebuffer },
    { "vkCreateQueryPool", (PFN_vkVoidFunction)cl_vkCreateQueryPool },
    { "vkDestroyQueryPool", (PFN_vkVoidFunction)cl_vkDestroyQueryPool },
    { "vkGetQueryPoolResults", (PFN_vkVoidFunction)cl_vkGetQueryPoolResults },
    { "vkResetQueryPool", (PFN_vkVoidFunction)cl_vkResetQueryPool },
    { "vkResetQueryPoolEXT", (PFN_vkVoidFunction)cl_vkResetQueryPool },
    { "vkCreateCommandPool", (PFN_vkVoidFunction)cl_vkCreateCommandPool },
    { "vkDestroyCommandPool", (PFN_vkVoidFunction)cl_vkDestroyCommandPool },
    { "vkResetCommandPool", (PFN_vkVoidFunction)cl_vkResetCommandPool },
    { "vkTrimCommandPool", (PFN_vkVoidFunction)cl_vkTrimCommandPool },
    { "vkTrimCommandPoolKHR", (PFN_vkVoidFunction)cl_vkTrimCommandPool },
    { "vkAllocateCommandBuffers", (PFN_vkVoidFunction)cl_vkAllocateCommandBuffers },
    { "vkFreeCommandBuffers", (PFN_vkVoidFunction)cl_vkFreeCommandBuffers },
    { "vkBeginCommandBuffer", (PFN_vkVoidFunction)cl_vkBeginCommandBuffer },
    { "vkEndCommandBuffer", (PFN_vkVoidFunction)cl_vkEndCommandBuffer },
    { "vkResetCommandBuffer", (PFN_vkVoidFunction)cl_vkResetCommandBuffer },
    { "vkCmdBindPipeline", (PFN_vkVoidFunction)cl_vkCmdBindPipeline },
    { "vkCmdSetViewport", (PFN_vkVoidFunction)cl_vkCmdSetViewport },
    { "vkCmdSetScissor", (PFN_vkVoidFunction)cl_vkCmdSetScissor },
    { "vkCmdSetLineWidth", (PFN_vkVoidFunction)cl_vkCmdSetLineWidth },
    { "vkCmdSetDepthBias", (PFN_vkVoidFunction)cl_vkCmdSetDepthBias },
    { "vkCmdSetBlendConstants", (PFN_vkVoidFunction)cl_vkCmdSetBlendConstants },
    { "vkCmdSetDepthBounds", (PFN_vkVoidFunction)cl_vkCmdSetDepthBounds },
    { "vkCmdSetStencilCompareMask", (PFN_vkVoidFunction)cl_vkCmdSetStencilCompareMask },
    { "vkCmdSetStencilWriteMask", (PFN_vkVoidFunction)cl_vkCmdSetStencilWriteMask },
    { "vkCmdSetStencilReference", (PFN_vkVoidFunction)cl_vkCmdSetStencilReference },
    { "vkCmdBindDescriptorSets", (PFN_vkVoidFunction)cl_vkCmdBindDescriptorSets },
    { "vkCmdBindIndexBuffer", (PFN_vkVoidFunction)cl_vkCmdBindIndexBuffer },
    { "vkCmdBindVertexBuffers", (PFN_vkVoidFunction)cl_vkCmdBindVertexBuffers },
    { "vkCmdDraw", (PFN_vkVoidFunction)cl_vkCmdDraw },
    { "vkCmdDrawIndexed", (PFN_vkVoidFunction)cl_vkCmdDrawIndexed },
    { "vkCmdDrawIndirect", (PFN_vkVoidFunction)cl_vkCmdDrawIndirect },
    { "vkCmdDrawIndexedIndirect", (PFN_vkVoidFunction)cl_vkCmdDrawIndexedIndirect },
    { "vkCmdDrawIndirectCount", (PFN_vkVoidFunction)cl_vkCmdDrawIndirectCount },
    { "vkCmdDrawIndirectCountKHR", (PFN_vkVoidFunction)cl_vkCmdDrawIndirectCount },
    { "vkCmdDrawIndexedIndirectCount", (PFN_vkVoidFunction)cl_vkCmdDrawIndexedIndirectCount },
    { "vkCmdDrawIndexedIndirectCountKHR", (PFN_vkVoidFunction)cl_vkCmdDrawIndexedIndirectCount },
    { "vkCmdDispatch", (PFN_vkVoidFunction)cl_vkCmdDispatch },
    { "vkCmdDispatchIndirect", (PFN_vkVoidFunction)cl_vkCmdDispatchIndirect },
    { "vkCmdCopyBuffer", (PFN_vkVoidFunction)cl_vkCmdCopyBuffer },
    { "vkCmdCopyImage", (PFN_vkVoidFunction)cl_vkCmdCopyImage },
    { "vkCmdBlitImage", (PFN_vkVoidFunction)cl_vkCmdBlitImage },
    { "vkCmdCopyBufferToImage", (PFN_vkVoidFunction)cl_vkCmdCopyBufferToImage },
    { "vkCmdCopyImageToBuffer", (PFN_vkVoidFunction)cl_vkCmdCopyImageToBuffer },
    { "vkCmdUpdateBuffer", (PFN_vkVoidFunction)cl_vkCmdUpdateBuffer },
    { "vkCmdFillBuffer", (PFN_vkVoidFunction)cl_vkCmdFillBuffer },
    { "vkCmdClearColorImage", (PFN_vkVoidFunction)cl_vkCmdClearColorImage },
    { "vkCmdClearDepthStencilImage", (PFN_vkVoidFunction)cl_vkCmdClearDepthStencilImage },
    { "vkCmdClearAttachments", (PFN_vkVoidFunction)cl_vkCmdClearAttachments },
    { "vkCmdResolveImage", (PFN_vkVoidFunction)cl_vkCmdResolveImage },
    { "vkCmdSetEvent", (PFN_vkVoidFunction)cl_vkCmdSetEvent },
    { "vkCmdResetEvent", (PFN_vkVoidFunction)cl_vkCmdResetEvent },
    { "vkCmdWaitEvents", (PFN_vkVoidFunction)cl_vkCmdWaitEvents },
    { "vkCmdPipelineBarrier", (PFN_vkVoidFunction)cl_vkCmdPipelineBarrier },
    { "vkCmdBeginQuery", (PFN_vkVoidFunction)cl_vkCmdBeginQuery },
    { "vkCmdEndQuery", (PFN_vkVoidFunction)cl_vkCmdEndQuery },
    { "vkCmdResetQueryPool", (PFN_vkVoidFunction)cl_vkCmdResetQueryPool },
    { "vkCmdWriteTimestamp", (PFN_vkVoidFunction)cl_vkCmdWriteTimestamp },
    { "vkCmdCopyQueryPoolResults", (PFN_vkVoidFunction)cl_vkCmdCopyQueryPoolResults },
    { "vkCmdPushConstants", (PFN_vkVoidFunction)cl_vkCmdPushConstants },
    { "vkCmdBeginRenderPass", (PFN_vkVoidFunction)cl_vkCmdBeginRenderPass },
    { "vkCmdBeginRenderPass2", (PFN_vkVoidFunction)cl_vkCmdBeginRenderPass2 },
    { "vkCmdBeginRenderPass2KHR", (PFN_vkVoidFunction)cl_vkCmdBeginRenderPass2 },
    { "vkCmdNextSubpass", (PFN_vkVoidFunction)cl_vkCmdNextSubpass },
    { "vkCmdNextSubpass2", (PFN_vkVoidFunction)cl_vkCmdNextSubpass2 },
    { "vkCmdNextSubpass2KHR", (PFN_vkVoidFunction)cl_vkCmdNextSubpass2 },
    { "vkCmdEndRenderPass", (PFN_vkVoidFunction)cl_vkCmdEndRenderPass },
    { "vkCmdEndRenderPass2", (PFN_vkVoidFunction)cl_vkCmdEndRenderPass2 },
    { "vkCmdEndRenderPass2KHR", (PFN_vkVoidFunction)cl_vkCmdEndRenderPass2 },
    { "vkCmdExecuteCommands", (PFN_vkVoidFunction)cl_vkCmdExecuteCommands },
    { "vkCmdBindTransformFeedbackBuffersEXT", (PFN_vkVoidFunction)cl_vkCmdBindTransformFeedbackBuffersEXT },
    { "vkCmdBeginTransformFeedbackEXT", (PFN_vkVoidFunction)cl_vkCmdBeginTransformFeedbackEXT },
    { "vkCmdEndTransformFeedbackEXT", (PFN_vkVoidFunction)cl_vkCmdEndTransformFeedbackEXT },
    { "vkCmdBeginQueryIndexedEXT", (PFN_vkVoidFunction)cl_vkCmdBeginQueryIndexedEXT },
    { "vkCmdEndQueryIndexedEXT", (PFN_vkVoidFunction)cl_vkCmdEndQueryIndexedEXT },
    { "vkCmdDrawIndirectByteCountEXT", (PFN_vkVoidFunction)cl_vkCmdDrawIndirectByteCountEXT },
    { "vkCreateSwapchainKHR", (PFN_vkVoidFunction)cl_vkCreateSwapchainKHR },
    { "vkDestroySwapchainKHR", (PFN_vkVoidFunction)cl_vkDestroySwapchainKHR },
    { "vkGetSwapchainImagesKHR", (PFN_vkVoidFunction)cl_vkGetSwapchainImagesKHR },
    { "vkAcquireNextImageKHR", (PFN_vkVoidFunction)cl_vkAcquireNextImageKHR },
    { "vkAcquireNextImage2KHR", (PFN_vkVoidFunction)cl_vkAcquireNextImage2KHR },
    { "vkQueuePresentKHR", (PFN_vkVoidFunction)cl_vkQueuePresentKHR },
};

static const ProcEntry kInstanceProcs[] = {
    { "vkGetInstanceProcAddr", (PFN_vkVoidFunction)cl_vkGetInstanceProcAddr },
    { "vkCreateInstance", (PFN_vkVoidFunction)cl_vkCreateInstance },
    { "vkDestroyInstance", (PFN_vkVoidFunction)cl_vkDestroyInstance },
    { "vkEnumerateInstanceExtensionProperties", (PFN_vkVoidFunction)cl_vkEnumerateInstanceExtensionProperties },
    { "vkEnumerateInstanceLayerProperties", (PFN_vkVoidFunction)cl_vkEnumerateInstanceLayerProperties },
    { "vkEnumerateInstanceVersion", (PFN_vkVoidFunction)cl_vkEnumerateInstanceVersion },
    { "vkEnumeratePhysicalDevices", (PFN_vkVoidFunction)cl_vkEnumeratePhysicalDevices },
    { "vkGetPhysicalDeviceProperties", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceProperties },
    { "vkGetPhysicalDeviceProperties2", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceProperties2 },
    { "vkGetPhysicalDeviceProperties2KHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceProperties2 },
    { "vkGetPhysicalDeviceFeatures", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceFeatures },
    { "vkGetPhysicalDeviceFeatures2", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceFeatures2 },
    { "vkGetPhysicalDeviceFeatures2KHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceFeatures2 },
    { "vkGetPhysicalDeviceFormatProperties", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceFormatProperties },
    { "vkGetPhysicalDeviceFormatProperties2", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceFormatProperties2 },
    { "vkGetPhysicalDeviceFormatProperties2KHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceFormatProperties2 },
    { "vkGetPhysicalDeviceImageFormatProperties", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceImageFormatProperties },
    { "vkGetPhysicalDeviceImageFormatProperties2", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceImageFormatProperties2 },
    { "vkGetPhysicalDeviceImageFormatProperties2KHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceImageFormatProperties2 },
    { "vkGetPhysicalDeviceQueueFamilyProperties", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceQueueFamilyProperties },
    { "vkGetPhysicalDeviceQueueFamilyProperties2", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceQueueFamilyProperties2 },
    { "vkGetPhysicalDeviceQueueFamilyProperties2KHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceQueueFamilyProperties2 },
    { "vkGetPhysicalDeviceMemoryProperties", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceMemoryProperties },
    { "vkGetPhysicalDeviceMemoryProperties2", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceMemoryProperties2 },
    { "vkGetPhysicalDeviceMemoryProperties2KHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceMemoryProperties2 },
    { "vkEnumerateDeviceExtensionProperties", (PFN_vkVoidFunction)cl_vkEnumerateDeviceExtensionProperties },
    { "vkEnumerateDeviceLayerProperties", (PFN_vkVoidFunction)cl_vkEnumerateDeviceLayerProperties },
    { "vkGetPhysicalDeviceSparseImageFormatProperties", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceSparseImageFormatProperties },
    { "vkGetPhysicalDeviceSparseImageFormatProperties2", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceSparseImageFormatProperties2 },
    { "vkGetPhysicalDeviceSparseImageFormatProperties2KHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceSparseImageFormatProperties2 },
    { "vkGetPhysicalDeviceExternalBufferProperties", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceExternalBufferProperties },
    { "vkGetPhysicalDeviceExternalBufferPropertiesKHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceExternalBufferProperties },
    { "vkGetPhysicalDeviceExternalSemaphoreProperties", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceExternalSemaphoreProperties },
    { "vkGetPhysicalDeviceExternalSemaphorePropertiesKHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceExternalSemaphoreProperties },
    { "vkGetPhysicalDeviceExternalFenceProperties", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceExternalFenceProperties },
    { "vkGetPhysicalDeviceExternalFencePropertiesKHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceExternalFenceProperties },
    { "vkCreateDevice", (PFN_vkVoidFunction)cl_vkCreateDevice },
    { "vkCreateWaylandSurfaceKHR", (PFN_vkVoidFunction)cl_vkCreateWaylandSurfaceKHR },
    { "vkGetPhysicalDeviceWaylandPresentationSupportKHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceWaylandPresentationSupportKHR },
    { "vkCreateXcbSurfaceKHR", (PFN_vkVoidFunction)cl_vkCreateXcbSurfaceKHR },
    { "vkGetPhysicalDeviceXcbPresentationSupportKHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceXcbPresentationSupportKHR },
    { "vkCreateXlibSurfaceKHR", (PFN_vkVoidFunction)cl_vkCreateXlibSurfaceKHR },
    { "vkGetPhysicalDeviceXlibPresentationSupportKHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceXlibPresentationSupportKHR },
    { "vkDestroySurfaceKHR", (PFN_vkVoidFunction)cl_vkDestroySurfaceKHR },
    { "vkGetPhysicalDeviceSurfaceSupportKHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceSurfaceSupportKHR },
    { "vkGetPhysicalDeviceSurfaceCapabilitiesKHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceSurfaceCapabilitiesKHR },
    { "vkGetPhysicalDeviceSurfaceCapabilities2KHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceSurfaceCapabilities2KHR },
    { "vkGetPhysicalDeviceSurfaceFormatsKHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceSurfaceFormatsKHR },
    { "vkGetPhysicalDeviceSurfaceFormats2KHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceSurfaceFormats2KHR },
    { "vkGetPhysicalDeviceSurfacePresentModesKHR", (PFN_vkVoidFunction)cl_vkGetPhysicalDeviceSurfacePresentModesKHR },
};

static PFN_vkVoidFunction lookup_proc(const ProcEntry *tbl, size_t n, const char *name) {
    if (!name) return NULL;
    for (size_t i = 0; i < n; i++) {
        if (strcmp(tbl[i].name, name) == 0) return tbl[i].fn;
    }
    return NULL;
}

static VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL
cl_vkGetDeviceProcAddr(VkDevice device, const char *pName) {
    (void)device;
    return lookup_proc(kDeviceProcs, sizeof(kDeviceProcs) / sizeof(kDeviceProcs[0]), pName);
}

static VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL
cl_vkGetInstanceProcAddr(VkInstance instance, const char *pName) {
    (void)instance;
    PFN_vkVoidFunction fn = lookup_proc(kInstanceProcs, sizeof(kInstanceProcs) / sizeof(kInstanceProcs[0]), pName);
    if (fn) return fn;
    return lookup_proc(kDeviceProcs, sizeof(kDeviceProcs) / sizeof(kDeviceProcs[0]), pName);
}

EXPORT VKAPI_ATTR VkResult VKAPI_CALL
vk_icdNegotiateLoaderICDInterfaceVersion(uint32_t *pSupportedVersion) {
    if (!pSupportedVersion) return VK_ERROR_INITIALIZATION_FAILED;
    if (*pSupportedVersion > 5u) *pSupportedVersion = 5u;
    return VK_SUCCESS;
}

EXPORT VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL
vk_icdGetInstanceProcAddr(VkInstance instance, const char *pName) {
    return cl_vkGetInstanceProcAddr(instance, pName);
}

EXPORT VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL
vk_icdGetPhysicalDeviceProcAddr(VkInstance instance, const char *pName) {
    (void)instance;
    return lookup_proc(kInstanceProcs, sizeof(kInstanceProcs) / sizeof(kInstanceProcs[0]), pName);
}

EXPORT VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL
vkGetInstanceProcAddr(VkInstance instance, const char *pName) {
    return cl_vkGetInstanceProcAddr(instance, pName);
}

EXPORT VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL
vkGetDeviceProcAddr(VkDevice device, const char *pName) {
    return cl_vkGetDeviceProcAddr(device, pName);
}
