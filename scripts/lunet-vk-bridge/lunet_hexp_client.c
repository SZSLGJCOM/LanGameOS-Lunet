/* SPDX-License-Identifier: MIT
 *
 * Clean-room `lunet-hexp-swapchain-v1` protocol client for `lunet-vk-host`.
 */
#define _GNU_SOURCE
#include "lunet_hexp_client.h"
#include "lunet_acquire.h"

#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <linux/dma-buf.h>
#include <poll.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#define HEXP_PROTO_NAME     "lunet-hexp-swapchain-v1"
#define HEXP_PROTO_VERSION  1u
#define HEXP_DEFAULT_SOCK   "/run/lunet/host-export.sock"
#define HEXP_MAX_BODY       65536u
#define HEXP_MAX_FDS        8u

/* UAPI is available at runtime on kernels with DMA_BUF_IOCTL_EXPORT_SYNC_FILE backports. */
#ifndef DMA_BUF_IOCTL_EXPORT_SYNC_FILE
struct dma_buf_export_sync_file { uint32_t flags; int32_t fd; };
#define DMA_BUF_IOCTL_EXPORT_SYNC_FILE _IOWR(DMA_BUF_BASE, 2, struct dma_buf_export_sync_file)
#endif

struct LunetHexpClient {
    int             fd;
    pthread_mutex_t lock;
    pthread_mutex_t send_lock;
    atomic_bool     failed;
    LunetHexpCaps   caps;
    bool            have_caps;
    uint32_t        pool_generation;
    LunetHexpBuffer bufs[LUNET_HEXP_MAX_BUFS];
    uint32_t        n_bufs;
    bool            have_resize;
    uint32_t        resize_w, resize_h;

    /* A partial frame and its descriptors survive a short acquire timeout. */
    uint8_t         prefix[4];
    char           *body;
    size_t          prefix_got, body_got, body_len;
    struct lunet_pending_slots deferred;
    struct lunet_pending_slot parked;
    int             pend_fds[HEXP_MAX_FDS];
    uint32_t        pend_nfds;
};

bool lunet_hexp_is_enabled(void) {
    const char *v = getenv("LUNET_HOST_EXPORT");
    if (!v || !v[0]) return true;
    if (strcmp(v, "0") == 0 || strcasecmp(v, "false") == 0 || strcasecmp(v, "off") == 0)
        return false;
    return true;
}

static const char *resolve_sock_path(const char *override_path) {
    if (override_path && override_path[0]) return override_path;
    const char *env = getenv("LUNET_HOST_EXPORT_SOCKET");
    if (env && env[0]) return env;
    return HEXP_DEFAULT_SOCK;
}

/* ---------- Framing: le32 length + JSON + SCM_RIGHTS ---------- */

static bool hexp_frame_send(int fd, const char *json, uint32_t len,
                            const int *fds, uint32_t nfds) {
    if (fd < 0 || !json || len == 0 || len > HEXP_MAX_BODY) return false;
    uint8_t pfx[4] = {
        (uint8_t)(len), (uint8_t)(len >> 8),
        (uint8_t)(len >> 16), (uint8_t)(len >> 24)
    };
    struct iovec iov[2] = {
        { .iov_base = pfx, .iov_len = 4 },
        { .iov_base = (void *)json, .iov_len = len },
    };
    int idx = 0;
    bool first = true;
    char cbuf[CMSG_SPACE(sizeof(int) * HEXP_MAX_FDS)];

    while (idx < 2) {
        struct msghdr mh;
        memset(&mh, 0, sizeof(mh));
        mh.msg_iov = &iov[idx];
        mh.msg_iovlen = (size_t)(2 - idx);
        if (first && fds && nfds > 0) {
            uint32_t use = nfds <= HEXP_MAX_FDS ? nfds : HEXP_MAX_FDS;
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
        if (n <= 0) return false;
        first = false;
        size_t rem = (size_t)n;
        while (idx < 2 && rem > 0) {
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
    return true;
}

static void reset_rx(LunetHexpClient *c) {
    free(c->body);
    c->body = NULL;
    c->prefix_got = c->body_got = c->body_len = 0;
    while (c->pend_nfds) close(c->pend_fds[--c->pend_nfds]);
}

/* Limit recvmsg to this prefix/body so coalesced SCM_RIGHTS remain attached
 * to the correct frame. Timeout leaves the unfinished frame owned by c. */
static int hexp_frame_recv_until(LunetHexpClient *c, uint64_t deadline,
                                 char **out_json, int *out_fds, uint32_t *out_nfds) {
    *out_json = NULL;
    *out_nfds = 0;
    while (!c->body || c->body_got < c->body_len) {
        struct pollfd pfd = {.fd = c->fd, .events = POLLIN};
        int r = lunet_poll_until(&pfd, 1, deadline);
        if (r == 0) return 1;
        if (r < 0 || !(pfd.revents & POLLIN)) goto failed;
        struct iovec iov;
        if (c->body) {
            iov.iov_base = c->body + c->body_got;
            iov.iov_len = c->body_len - c->body_got;
        } else {
            iov.iov_base = c->prefix + c->prefix_got;
            iov.iov_len = sizeof(c->prefix) - c->prefix_got;
        }
        char ctl[CMSG_SPACE(sizeof(int) * HEXP_MAX_FDS)];
        struct msghdr mh = {.msg_iov = &iov, .msg_iovlen = 1,
                            .msg_control = ctl, .msg_controllen = sizeof(ctl)};
        ssize_t n = recvmsg(c->fd, &mh, MSG_DONTWAIT | MSG_CMSG_CLOEXEC);
        if (n < 0 && (errno == EINTR || errno == EAGAIN)) {
            if (!lunet_remaining(deadline)) return 1;
            continue;
        }
        if (n <= 0) goto failed;
        bool overflow = (mh.msg_flags & MSG_CTRUNC) != 0;
        for (struct cmsghdr *cm = CMSG_FIRSTHDR(&mh); cm; cm = CMSG_NXTHDR(&mh, cm)) {
            if (cm->cmsg_level != SOL_SOCKET || cm->cmsg_type != SCM_RIGHTS) continue;
            size_t count = (cm->cmsg_len - CMSG_LEN(0)) / sizeof(int);
            int *p = (int *)CMSG_DATA(cm);
            for (size_t i = 0; i < count; i++) {
                if (c->pend_nfds < HEXP_MAX_FDS) c->pend_fds[c->pend_nfds++] = p[i];
                else { close(p[i]); overflow = true; }
            }
        }
        if (overflow) goto failed;
        if (c->body) {
            c->body_got += (size_t)n;
        } else {
            c->prefix_got += (size_t)n;
            if (c->prefix_got < sizeof(c->prefix)) continue;
            const uint8_t *p = c->prefix;
            c->body_len = p[0] | ((uint32_t)p[1] << 8) |
                          ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
            if (!c->body_len || c->body_len > HEXP_MAX_BODY) goto failed;
            c->body = malloc(c->body_len + 1);
            if (!c->body) goto failed;
        }
    }
    c->body[c->body_len] = '\0';
    *out_json = c->body;
    c->body = NULL;
    *out_nfds = c->pend_nfds;
    memcpy(out_fds, c->pend_fds, c->pend_nfds * sizeof(int));
    c->pend_nfds = 0;
    reset_rx(c);
    return 0;
failed:
    reset_rx(c);
    return -1;
}

static int hexp_frame_recv(LunetHexpClient *c, int timeout_ms,
                           char **out_json, int *out_fds, uint32_t *out_nfds) {
    return hexp_frame_recv_until(c, lunet_deadline((uint64_t)timeout_ms * 1000000),
                                 out_json, out_fds, out_nfds);
}

/* ---------- Minimal JSON parser for lunet-hexp-swapchain-v1 ---------- */

static const char *skip_ws(const char *s) {
    while (s && (*s == ' ' || *s == '\t' || *s == '\r' || *s == '\n')) s++;
    return s;
}

static const char *find_key(const char *s, const char *key) {
    char pat[80];
    snprintf(pat, sizeof(pat), "\"%s\"", key);
    size_t klen = strlen(pat);
    const char *p = s;
    while (p && (p = strstr(p, pat)) != NULL) {
        const char *after = skip_ws(p + klen);
        if (*after == ':') return skip_ws(after + 1);
        p += klen;
    }
    return NULL;
}

static bool parse_str(const char *s, char *out, size_t out_sz, const char **end) {
    s = skip_ws(s);
    if (!s || *s != '"') return false;
    s++;
    size_t o = 0;
    while (*s && *s != '"') {
        if (*s == '\\' && s[1]) {
            s++;
            if (o + 1 < out_sz) out[o++] = *s;
            s++;
            continue;
        }
        if (o + 1 < out_sz) out[o++] = *s;
        s++;
    }
    if (*s != '"') return false;
    if (out_sz) out[o] = '\0';
    if (end) *end = s + 1;
    return true;
}

static bool parse_u64(const char *s, uint64_t *out, const char **end) {
    s = skip_ws(s);
    if (!s || !*s) return false;
    if (*s == '"') {
        char tmp[128];
        const char *e = NULL;
        if (!parse_str(s, tmp, sizeof(tmp), &e)) return false;
        *out = (tmp[0] == '0' && (tmp[1] == 'x' || tmp[1] == 'X'))
                   ? strtoull(tmp + 2, NULL, 16)
                   : strtoull(tmp, NULL, 10);
        if (end) *end = e;
        return true;
    }
    char *e = NULL;
    if (s[0] == '0' && (s[1] == 'x' || s[1] == 'X')) {
        *out = strtoull(s + 2, &e, 16);
        if (end) *end = e;
        return e != s + 2;
    }
    *out = strtoull(s, &e, 10);
    if (end) *end = e;
    return e != s;
}

static bool get_str(const char *j, const char *k, char *out, size_t sz) {
    const char *v = find_key(j, k);
    return v && parse_str(v, out, sz, NULL);
}

static bool get_u64(const char *j, const char *k, uint64_t *out) {
    const char *v = find_key(j, k);
    return v && parse_u64(v, out, NULL);
}

static bool get_bool(const char *j, const char *k, bool *out) {
    const char *v = find_key(j, k);
    if (!v) return false;
    v = skip_ws(v);
    if (strncmp(v, "true", 4) == 0) { *out = true; return true; }
    if (strncmp(v, "false", 5) == 0) { *out = false; return true; }
    return false;
}

static uint32_t parse_fourcc(const char *s) {
    if (!s || !s[0]) return 0;
    if (s[0] == '0' && (s[1] == 'x' || s[1] == 'X')) return (uint32_t)strtoul(s + 2, NULL, 16);
    if (strlen(s) == 4) {
        return (uint32_t)(uint8_t)s[0] | ((uint32_t)(uint8_t)s[1] << 8) |
               ((uint32_t)(uint8_t)s[2] << 16) | ((uint32_t)(uint8_t)s[3] << 24);
    }
    return (uint32_t)strtoul(s, NULL, 0);
}

static int find_matching_brace(const char *s) {
    int depth = 0;
    bool in_str = false, esc = false;
    s = skip_ws(s);
    if (!s || *s != '{') return -1;
    for (const char *p = s; *p; p++) {
        if (in_str) {
            if (esc) esc = false;
            else if (*p == '\\') esc = true;
            else if (*p == '"') in_str = false;
            continue;
        }
        if (*p == '"') in_str = true;
        else if (*p == '{') depth++;
        else if (*p == '}') {
            if (--depth == 0) return (int)(p - s);
        }
    }
    return -1;
}

static void parse_u32_arr(const char *obj, const char *key, uint32_t *arr, uint32_t maxn) {
    const char *p = find_key(obj, key);
    if (!p) return;
    p = skip_ws(p);
    if (*p != '[') return;
    p++;
    uint32_t i = 0;
    while (i < maxn) {
        p = skip_ws(p);
        if (*p == ']' || !*p) break;
        uint64_t u = 0;
        const char *e = NULL;
        if (!parse_u64(p, &u, &e)) break;
        arr[i++] = (uint32_t)u;
        p = skip_ws(e);
        if (*p == ',') p++;
    }
}

static void parse_caps(const char *json, LunetHexpCaps *caps) {
    memset(caps, 0, sizeof(*caps));
    const char *p, *e;
    char tmp[128];

    p = find_key(json, "features");
    if (p && *skip_ws(p) == '[') {
        p = skip_ws(p) + 1;
        while (*p && *p != ']') {
            p = skip_ws(p);
            if (*p == ']') break;
            if (!parse_str(p, tmp, sizeof(tmp), &e)) break;
            if (strcmp(tmp, "header_align_explicit") == 0) caps->header_align_explicit = true;
            else if (strcmp(tmp, "body_offset_explicit") == 0) caps->body_offset_explicit = true;
            else if (strcmp(tmp, "strict_import") == 0) caps->strict_import = true;
            else if (strcmp(tmp, "damage") == 0) caps->damage = true;
            else if (strcmp(tmp, "explicit_sync") == 0) caps->explicit_sync = true;
            else if (strcmp(tmp, "signaled_release") == 0) caps->signaled_release = true;
            p = skip_ws(e);
            if (*p == ',') p++;
        }
    }
    p = find_key(json, "wire_meta");
    if (p && *skip_ws(p) == '[') {
        p = skip_ws(p) + 1;
        while (*p && *p != ']') {
            p = skip_ws(p);
            if (*p == ']') break;
            if (!parse_str(p, tmp, sizeof(tmp), &e)) break;
            if (strcmp(tmp, "json") == 0) caps->wire_json = true;
            p = skip_ws(e);
            if (*p == ',') p++;
        }
    }
    p = find_key(json, "modifiers");
    if (p && *skip_ws(p) == '[') {
        p = skip_ws(p) + 1;
        while (caps->n_modifiers < LUNET_HEXP_MAX_MODS && *p && *p != ']') {
            p = skip_ws(p);
            if (*p == ']') break;
            uint64_t u = 0;
            if (!parse_u64(p, &u, &e)) break;
            caps->modifiers[caps->n_modifiers++] = u;
            p = skip_ws(e);
            if (*p == ',') p++;
        }
    }
    p = find_key(json, "fourccs");
    if (p && *skip_ws(p) == '[') {
        p = skip_ws(p) + 1;
        while (caps->n_fourccs < 8 && *p && *p != ']') {
            p = skip_ws(p);
            if (*p == ']') break;
            if (!parse_str(p, tmp, sizeof(tmp), &e)) break;
            caps->fourccs[caps->n_fourccs++] = parse_fourcc(tmp);
            p = skip_ws(e);
            if (*p == ',') p++;
        }
    }
    uint64_t u = 0;
    if (get_u64(json, "max_buffers", &u)) caps->max_buffers = (uint32_t)u;
    if (get_u64(json, "usage", &u)) caps->usage = u;
    if (get_u64(json, "header_align_default", &u)) caps->header_align_default = (uint32_t)u;
}

static void reset_pool_locked(LunetHexpClient *c) {
    if (c->parked.id && c->parked.fd >= 0) close(c->parked.fd);
    c->parked.id = 0;
    lunet_clear_slots(&c->deferred);
    for (uint32_t i = 0; i < c->n_bufs; i++) {
        if (c->bufs[i].dmabuf_fd >= 0) close(c->bufs[i].dmabuf_fd);
        c->bufs[i].dmabuf_fd = -1;
    }
    c->n_bufs = 0;
    c->pool_generation = 0;
}

/* ---------- Public API ---------- */

LunetHexpClient *lunet_hexp_connect(const char *sock_path_override,
                                    const char *surface_kind) {
    if (!lunet_hexp_is_enabled()) return NULL;
    const char *path = resolve_sock_path(sock_path_override);
    struct sockaddr_un addr;
    if (!path || strlen(path) >= sizeof(addr.sun_path)) return NULL;

    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return NULL;
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    snprintf(addr.sun_path, sizeof(addr.sun_path), "%s", path);
    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) < 0) {
        close(fd);
        return NULL;
    }
    int fl = fcntl(fd, F_GETFD);
    if (fl >= 0) fcntl(fd, F_SETFD, fl | FD_CLOEXEC);

    LunetHexpClient *c = (LunetHexpClient *)calloc(1, sizeof(*c));
    if (!c) { close(fd); return NULL; }
    c->fd = fd;
    pthread_mutex_init(&c->lock, NULL);
    pthread_mutex_init(&c->send_lock, NULL);
    atomic_init(&c->failed, false);
    for (uint32_t i = 0; i < LUNET_HEXP_MAX_BUFS; i++) c->bufs[i].dmabuf_fd = -1;

    char hello[512];
    int n = snprintf(
        hello, sizeof(hello),
        "{\"protocol\":\"%s\",\"proto_version\":%u,\"type\":\"hello\","
        "\"client\":\"lunet-vk-bridge\",\"surface_kind\":\"%s\","
        "\"wanted_caps\":[\"header_align_explicit\",\"body_offset_explicit\","
        "\"strict_import\",\"damage\",\"explicit_sync\",\"signaled_release\"]}",
        HEXP_PROTO_NAME, HEXP_PROTO_VERSION,
        (surface_kind && surface_kind[0]) ? surface_kind : "wayland");
    if (n <= 0 || !hexp_frame_send(c->fd, hello, (uint32_t)n, NULL, 0)) {
        lunet_hexp_destroy(c);
        return NULL;
    }

    char *reply = NULL;
    int fds[HEXP_MAX_FDS];
    uint32_t nfds = 0;
    int rc = hexp_frame_recv(c, 3000, &reply, fds, &nfds);
    for (uint32_t i = 0; i < nfds; i++) close(fds[i]);
    if (rc != 0 || !reply) {
        free(reply);
        lunet_hexp_destroy(c);
        return NULL;
    }

    char typ[32] = {0};
    bool ok = get_str(reply, "type", typ, sizeof(typ)) && strcmp(typ, "caps") == 0;
    if (ok) {
        parse_caps(reply, &c->caps);
        ok = c->caps.header_align_explicit && c->caps.body_offset_explicit &&
             c->caps.strict_import && c->caps.wire_json;
    }
    free(reply);
    if (!ok) {
        lunet_hexp_destroy(c);
        return NULL;
    }
    c->have_caps = true;
    return c;
}

void lunet_hexp_destroy(LunetHexpClient *c) {
    if (!c) return;
    pthread_mutex_lock(&c->lock);
    if (c->fd >= 0) {
        const char *bye =
            "{\"protocol\":\"lunet-hexp-swapchain-v1\",\"proto_version\":1,"
            "\"type\":\"bye\",\"reason\":\"swapchain_destroy\"}";
        hexp_frame_send(c->fd, bye, (uint32_t)strlen(bye), NULL, 0);
        close(c->fd);
        c->fd = -1;
    }
    reset_pool_locked(c);
    reset_rx(c);
    pthread_mutex_unlock(&c->lock);
    pthread_mutex_destroy(&c->lock);
    pthread_mutex_destroy(&c->send_lock);
    free(c);
}

const LunetHexpCaps *lunet_hexp_caps(const LunetHexpClient *c) {
    return (c && c->have_caps) ? &c->caps : NULL;
}

bool lunet_hexp_request_pool(LunetHexpClient *c,
                             uint32_t width, uint32_t height,
                             const char *fourcc_str,
                             const char *vk_format_str,
                             uint64_t usage,
                             uint32_t count,
                             const uint64_t *modifiers, uint32_t n_modifiers,
                             const char *surface_kind,
                             bool has_x_window, uint32_t x_window) {
    if (!c || c->fd < 0 || !c->have_caps) return false;
    pthread_mutex_lock(&c->lock);

    char mods_json[512];
    size_t mo = 0;
    mods_json[0] = '\0';
    for (uint32_t i = 0; i < n_modifiers && i < LUNET_HEXP_MAX_MODS; i++) {
        mo += (size_t)snprintf(mods_json + mo, sizeof(mods_json) - mo,
                               "%s\"0x%016" PRIx64 "\"", i ? "," : "", modifiers[i]);
    }
    char xwin_json[64] = "";
    if (has_x_window) {
        snprintf(xwin_json, sizeof(xwin_json), ",\"x_window\":%u", x_window);
    }

    char req[2048];
    int n = snprintf(
        req, sizeof(req),
        "{\"protocol\":\"%s\",\"proto_version\":%u,\"type\":\"pool_request\","
        "\"width\":%u,\"height\":%u,\"format\":\"%s\",\"vk_format\":\"%s\","
        "\"usage\":\"0x%" PRIx64 "\",\"count\":%u,\"modifiers\":[%s],"
        "\"surface_kind\":\"%s\"%s}",
        HEXP_PROTO_NAME, HEXP_PROTO_VERSION,
        width, height,
        fourcc_str ? fourcc_str : "AB24",
        vk_format_str ? vk_format_str : "VK_FORMAT_R8G8B8A8_UNORM",
        usage ? usage : c->caps.usage,
        count, mods_json,
        (surface_kind && surface_kind[0]) ? surface_kind : "wayland",
        xwin_json);
    if (n <= 0 || !hexp_frame_send(c->fd, req, (uint32_t)n, NULL, 0)) {
        pthread_mutex_unlock(&c->lock);
        return false;
    }

    char *reply = NULL;
    int fds[HEXP_MAX_FDS];
    uint32_t nfds = 0;
    int rc = hexp_frame_recv(c, 5000, &reply, fds, &nfds);
    if (rc != 0 || !reply) {
        free(reply);
        for (uint32_t i = 0; i < nfds; i++) close(fds[i]);
        pthread_mutex_unlock(&c->lock);
        return false;
    }

    char typ[32] = {0};
    if (!get_str(reply, "type", typ, sizeof(typ)) || strcmp(typ, "pool_offered") != 0) {
        free(reply);
        for (uint32_t i = 0; i < nfds; i++) close(fds[i]);
        pthread_mutex_unlock(&c->lock);
        return false;
    }

    uint64_t gen = 0, fd_count = 0;
    get_u64(reply, "pool_generation", &gen);
    get_u64(reply, "fd_count", &fd_count);

    const char *bufs_p = find_key(reply, "buffers");
    if (!bufs_p || *skip_ws(bufs_p) != '[') {
        free(reply);
        for (uint32_t i = 0; i < nfds; i++) close(fds[i]);
        pthread_mutex_unlock(&c->lock);
        return false;
    }

    LunetHexpBuffer parsed[LUNET_HEXP_MAX_BUFS];
    uint32_t nparsed = 0;
    const char *p = skip_ws(bufs_p) + 1;
    while (nparsed < LUNET_HEXP_MAX_BUFS) {
        p = skip_ws(p);
        if (*p == ']' || !*p) break;
        int end = find_matching_brace(p);
        if (end < 0) break;
        char *obj = (char *)malloc((size_t)end + 2u);
        if (!obj) break;
        memcpy(obj, p, (size_t)end + 1u);
        obj[end + 1] = '\0';

        LunetHexpBuffer *b = &parsed[nparsed];
        memset(b, 0, sizeof(*b));
        b->dmabuf_fd = -1;
        b->layers = 1;
        b->num_planes = 1;
        uint64_t u = 0;
        char tmp[128] = {0};
        if (get_u64(obj, "buffer_id", &u)) b->buffer_id = (uint32_t)u;
        if (get_u64(obj, "width", &u)) b->width = (uint32_t)u;
        if (get_u64(obj, "height", &u)) b->height = (uint32_t)u;
        if (get_u64(obj, "layers", &u)) b->layers = (uint32_t)u;
        if (get_u64(obj, "alloc_size", &u)) b->alloc_size = u;
        if (get_u64(obj, "num_planes", &u) && u > 0) b->num_planes = (uint32_t)u;
        if (get_u64(obj, "ahb_format", &u)) b->ahb_format = (uint32_t)u;
        if (get_u64(obj, "usage", &u)) b->usage = u;
        if (get_u64(obj, "header_align", &u)) b->header_align = (uint32_t)u;
        if (get_u64(obj, "body_offset", &u)) b->body_offset = u;
        if (get_u64(obj, "modifier", &u)) b->modifier = u;
        if (get_str(obj, "drm_fourcc", tmp, sizeof(tmp))) b->fourcc = parse_fourcc(tmp);
        get_str(obj, "vk_format", b->vk_format, sizeof(b->vk_format));
        parse_u32_arr(obj, "offsets", b->offsets, LUNET_HEXP_MAX_PLANES);
        parse_u32_arr(obj, "strides", b->strides, LUNET_HEXP_MAX_PLANES);
        parse_u32_arr(obj, "sizes", b->sizes, LUNET_HEXP_MAX_PLANES);
        free(obj);
        nparsed++;
        p = skip_ws(p + end + 1);
        if (*p == ',') p++;
    }
    free(reply);

    if (nparsed == 0 || nparsed != nfds || fd_count != nparsed) {
        for (uint32_t i = 0; i < nfds; i++) close(fds[i]);
        pthread_mutex_unlock(&c->lock);
        return false;
    }

    reset_pool_locked(c);
    c->pool_generation = (uint32_t)gen;
    for (uint32_t i = 0; i < nparsed; i++) {
        c->bufs[i] = parsed[i];
        c->bufs[i].dmabuf_fd = fds[i];
    }
    c->n_bufs = nparsed;
    pthread_mutex_unlock(&c->lock);
    return true;
}

uint32_t lunet_hexp_buffer_count(const LunetHexpClient *c) {
    return c ? c->n_bufs : 0;
}

const LunetHexpBuffer *lunet_hexp_buffer_at(const LunetHexpClient *c, uint32_t idx) {
    if (!c || idx >= c->n_bufs) return NULL;
    return &c->bufs[idx];
}

/* The RX mutex protects both the partial frame and the pending slot queues. */
static int receive_slot_locked(LunetHexpClient *c, uint64_t deadline,
                               uint32_t *id, int *fd) {
    for (;;) {
        char *body = NULL;
        int fds[HEXP_MAX_FDS];
        uint32_t nfds = 0;
        int rc = hexp_frame_recv_until(c, deadline, &body, fds, &nfds);
        if (rc != 0) return rc;
        char typ[32] = {0};
        get_str(body, "type", typ, sizeof(typ));
        if (strcmp(typ, "acquire") == 0) {
            uint64_t gen = 0, bid = 0;
            bool has = false;
            bool valid = get_u64(body, "pool_generation", &gen) && gen == c->pool_generation &&
                         get_u64(body, "buffer_id", &bid) && bid && bid <= UINT32_MAX &&
                         get_bool(body, "has_acquire", &has) && nfds == (uint32_t)has;
            free(body);
            if (!valid) {
                for (uint32_t i = 0; i < nfds; i++) close(fds[i]);
                return -1;
            }
            *id = (uint32_t)bid;
            *fd = has ? fds[0] : -1;
            return 0;
        }
        for (uint32_t i = 0; i < nfds; i++) close(fds[i]);
        if (strcmp(typ, "resize") == 0) {
            uint64_t rw = 0, rh = 0;
            get_u64(body, "width", &rw);
            get_u64(body, "height", &rh);
            c->have_resize = true;
            c->resize_w = (uint32_t)rw;
            c->resize_h = (uint32_t)rh;
            free(body);
            return 2;
        }
        bool fatal = strcmp(typ, "error") == 0 || strcmp(typ, "bye") == 0;
        char reason[40] = {0};
        bool retired = strcmp(typ, "bye") == 0 && get_str(body, "reason", reason, sizeof(reason)) &&
                       strcmp(reason, "swapchain_retired") == 0;
        free(body);
        if (fatal) return retired ? 2 : -1;
        if (!lunet_remaining(deadline)) return 1;
    }
}

int lunet_hexp_wait_acquire_until(LunetHexpClient *c, uint64_t deadline,
                                  uint32_t *id, int *fd) {
    if (!c || c->fd < 0 || atomic_load(&c->failed) || !id || !fd) return -1;
    *fd = -1;
    pthread_mutex_lock(&c->lock);
    int rc = 0;
    if (c->parked.id) {
        *id = c->parked.id;
        *fd = c->parked.fd;
        c->parked.id = 0;
    } else if (!lunet_next_slot(&c->deferred, id, fd)) {
        rc = receive_slot_locked(c, deadline, id, fd);
    }
    pthread_mutex_unlock(&c->lock);
    return rc;
}

int lunet_hexp_wait_acquire(LunetHexpClient *c, uint64_t timeout_ns, uint32_t *id, int *fd) {
    return lunet_hexp_wait_acquire_until(c, lunet_deadline(timeout_ns), id, fd);
}

static int receive_during_sync(void *context) {
    LunetHexpClient *c = context;
    uint32_t id;
    int fd;
    int rc = receive_slot_locked(c, 0, &id, &fd);
    return rc == 0 ? lunet_defer_slot(&c->deferred, id, fd) : rc;
}

int lunet_hexp_wait_fence_until(LunetHexpClient *c, uint32_t id, int fd, uint64_t deadline) {
    pthread_mutex_lock(&c->lock);
    int rc = lunet_wait_sync_until(fd, c->fd, deadline, receive_during_sync, c, false);
    if (rc == 1 && !c->parked.id) {
        c->parked = (struct lunet_pending_slot){id, fd};
    } else {
        if (rc == 1) rc = -1; /* misordered concurrent acquire */
        close(fd);
    }
    pthread_mutex_unlock(&c->lock);
    return rc;
}

static bool send_present(LunetHexpClient *c, uint32_t buffer_id, int release_fd, LunetHexpCopy copy) {
    const char *transfer;
    switch (copy) {
        case LUNET_HEXP_DIRECT: transfer = "\"producer_copy\":\"direct\""; break;
        case LUNET_HEXP_BLIT_FORMAT_MISMATCH:
            transfer = "\"producer_copy\":\"gpu_blit\",\"producer_copy_reason\":\"format_mismatch\"";
            break;
        case LUNET_HEXP_BLIT_RENDER_IMPORT_FAILED:
            transfer = "\"producer_copy\":\"gpu_blit\",\"producer_copy_reason\":\"render_import_failed\"";
            break;
        default: transfer = "\"producer_copy\":\"unknown\""; break;
    }
    /* The read side may be waiting for a release that only this present can produce. */
    pthread_mutex_lock(&c->send_lock);
    char msg[256];
    int n = snprintf(
        msg, sizeof(msg),
        "{\"protocol\":\"%s\",\"proto_version\":%u,\"type\":\"present\","
        "\"pool_generation\":%u,\"buffer_id\":%u,%s,%s}",
        HEXP_PROTO_NAME, HEXP_PROTO_VERSION, c->pool_generation, buffer_id,
        release_fd >= 0 ? "\"has_release\":true,\"fd_count\":1"
                        : "\"has_release\":false,\"release_complete\":true,\"fd_count\":0", transfer);
    bool ok = n > 0 && (size_t)n < sizeof(msg) &&
        hexp_frame_send(c->fd, msg, (uint32_t)n, &release_fd, release_fd >= 0);
    pthread_mutex_unlock(&c->send_lock);
    return ok;
}

VkResult lunet_hexp_fail(LunetHexpClient *c, uint32_t id, const char *op, VkResult result) {
    if (c && !atomic_exchange(&c->failed, true)) {
        static atomic_uint failures;
        unsigned n = atomic_fetch_add(&failures, 1) + 1;
        if (n <= 8 || n % 128 == 0)
            fprintf(stderr, "[vk-host] HEXP retire op=%s result=%d pool=%u buffer=%u socket=%d count=%u\n",
                    op, (int)result, c->pool_generation, id, c->fd, n);
        shutdown(c->fd, SHUT_RDWR);
    }
    return result;
}

VkResult lunet_hexp_present_fence(LunetHexpClient *c, uint32_t id, VkDevice device,
                                  VkFence fence, PFN_vkGetFenceFdKHR get_fd, LunetHexpCopy copy) {
    if (atomic_load(&c->failed)) return VK_ERROR_SURFACE_LOST_KHR;
    if (!fence || !get_fd)
        return lunet_hexp_fail(c, id, "missing_export_fence", VK_ERROR_SURFACE_LOST_KHR);
    VkFenceGetFdInfoKHR info = {
        .sType = VK_STRUCTURE_TYPE_FENCE_GET_FD_INFO_KHR,
        .fence = fence, .handleType = VK_EXTERNAL_FENCE_HANDLE_TYPE_SYNC_FD_BIT,
    };
    int fd = -1;
    VkResult result = get_fd(device, &info, &fd);
    if (result != VK_SUCCESS)
        return lunet_hexp_fail(c, id, "vkGetFenceFdKHR", result);
    if (fd == -1) {
        /* Vulkan SYNC_FD exports may return -1 when the producer has already finished. */
        static atomic_uint signaled;
        unsigned n = atomic_fetch_add(&signaled, 1) + 1;
        if (n <= 4 || n % 4096 == 0)
            fprintf(stderr, "[vk-host] HEXP completed SYNC_FD pool=%u buffer=%u negotiated=%d count=%u\n",
                    c->pool_generation, id, c->caps.signaled_release, n);
        if (!c->caps.signaled_release) {
            /* Older v1 peers require an actual sync_file. Snapshot the slot's read
             * dependencies; vkGetFenceFdKHR already certified the producer's completion. */
            for (uint32_t i = 0; i < c->n_bufs; i++) {
                if (c->bufs[i].buffer_id != id) continue;
                struct dma_buf_export_sync_file export = { .flags = DMA_BUF_SYNC_READ, .fd = -1 };
                if (ioctl(c->bufs[i].dmabuf_fd, DMA_BUF_IOCTL_EXPORT_SYNC_FILE, &export) == 0)
                    fd = export.fd;
                break;
            }
            if (fd < 0)
                return lunet_hexp_fail(c, id, "legacy_completed_sync_file", VK_ERROR_SURFACE_LOST_KHR);
        }
    } else if (fd < 0) {
        return lunet_hexp_fail(c, id, "invalid_sync_file", VK_ERROR_SURFACE_LOST_KHR);
    }
    bool sent = send_present(c, id, fd, copy);
    if (fd >= 0) close(fd);
    return sent ? VK_SUCCESS : lunet_hexp_fail(c, id, "send_present", VK_ERROR_SURFACE_LOST_KHR);
}

bool lunet_hexp_poll_resize(LunetHexpClient *c, uint32_t *out_w, uint32_t *out_h) {
    if (!c) return false;
    pthread_mutex_lock(&c->lock);
    bool has = c->have_resize;
    if (has) {
        if (out_w) *out_w = c->resize_w;
        if (out_h) *out_h = c->resize_h;
        c->have_resize = false;
    }
    pthread_mutex_unlock(&c->lock);
    return has;
}
