/* SPDX-License-Identifier: MIT */
/* Real HEXP messages and SCM_RIGHTS. Only device dispatch and logging are stubbed. */
#define _GNU_SOURCE
#include <assert.h>
#include <dirent.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>
#include <vulkan/vulkan_core.h>

static uint64_t now_ns(void) {
    struct timespec t;
    assert(clock_gettime(CLOCK_MONOTONIC, &t) == 0);
    return (uint64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}

#ifdef MESA_TEST
#include "lunet_hexp_proto.c"
#define PATH_NAME "Mesa"
struct wsi_lunet_hexp { struct lunet_hexp_session *session; };
struct wsi_swapchain { struct wsi_lunet_hexp *lunet_hexp; uint32_t image_count; };
static enum lunet_hexp_status wsi_lunet_hexp_wait_or_session(
    struct wsi_lunet_hexp *, uint64_t, uint32_t *, uint32_t *, int *);
#define mesa_loge(...) ((void)0)
#define wsi_lunet_hexp_process_mark_sticky_ex(...) ((void)0)
#include "mesa_acquire.inc"
static struct wsi_lunet_hexp owner;
static struct wsi_swapchain chain = {&owner, 2};
static void setup(int fd) {
    struct lunet_hexp_session *s = lunet_hexp_session_create(NULL, NULL);
    assert(s);
    owner.session = s;
    s->fd = fd;
    s->pool_generation = 7;
    s->n_buffers = 2;
    for (int i = 0; i < 2; ++i) {
        s->buffers[i].buffer_id = 11 + i;
        s->buffers[i].dmabuf_fd = -1;
    }
}
static VkResult acquire(uint64_t timeout, uint32_t *index) {
    return wsi_lunet_hexp_acquire(&chain, timeout, index);
}
static void teardown(void) { lunet_hexp_session_destroy(owner.session); }
#else
#include "lunet_hexp_client.c"
#include "vk_bridge_proto.h"
#define PATH_NAME "Bridge"
typedef struct {
    _Atomic uint64_t stream_done_seq;
    atomic_uint stream_seq_waiters, closing;
    pthread_mutex_t stream_seq_mu;
    pthread_cond_t stream_seq_cv;
    VkDevice vk_dev;
    VkQueue internal_queue;
    pthread_mutex_t internal_q_lock;
    PFN_vkImportSemaphoreFdKHR vkImportSemaphoreFdKHR;
    PFN_vkQueueSubmit vkQueueSubmit;
    atomic_uint prof_acquires, prof_acquire_us;
} HostDevice;
typedef struct {
    LunetHexpClient *hexp;
    uint32_t image_count, next_headless_idx, buffer_ids[2];
    VkSemaphore acquire_sems[2];
} HostSwapchain;
typedef struct { HostDevice dev; HostSwapchain sw; } HostSession;
static HostSession host;
#define HT_DEVICE 1
#define HT_SWAPCHAIN 2
#define ht_get(ht, id, type, raw, out) \
    ((void)sess, (void)(id), *(out) = (type) == HT_DEVICE ? (void *)&host.dev : (void *)&host.sw, 1)
#define ht_vk(ht, id, type) ((uintptr_t)(id))
#define host_stall_record(log, reason, a, b) ((void)(reason), (void)(a), (void)(b))
#define host_now_us() (now_ns() / 1000)
enum HostStallReason { STALL_ACQUIRE_SEQ, STALL_ACQUIRE_BUFFER, STALL_ACQUIRE_FENCE };
static int g_stop;
static uint64_t wait_seq;
#include "bridge_acquire.inc"
static void setup(int fd) {
    pthread_mutex_init(&host.dev.stream_seq_mu, NULL);
    pthread_mutex_init(&host.dev.internal_q_lock, NULL);
    pthread_condattr_t attr;
    pthread_condattr_init(&attr);
    pthread_condattr_setclock(&attr, CLOCK_MONOTONIC);
    pthread_cond_init(&host.dev.stream_seq_cv, &attr);
    pthread_condattr_destroy(&attr);
    host.sw = (HostSwapchain){.image_count = 2, .buffer_ids = {11, 12}};
    LunetHexpClient *s = calloc(1, sizeof(*s));
    assert(s);
    host.sw.hexp = s;
    s->fd = fd;
    s->pool_generation = 7;
    pthread_mutex_init(&s->lock, NULL);
    pthread_mutex_init(&s->send_lock, NULL);
    atomic_init(&s->failed, false);
}
static VkResult acquire(uint64_t timeout, uint32_t *index) {
    uint64_t request[] = {1, 2, timeout, 0, 0, wait_seq};
    VkBridgeReader r;
    VkBridgeBuf rep;
    vbr_init(&r, request, sizeof(request));
    vbb_init(&rep);
    VkResult result = handle_acquire_next_image(&host, &r, &rep);
    if (result == VK_SUCCESS) {
        assert(rep.len == sizeof(*index));
        memcpy(index, rep.data, sizeof(*index));
    } else assert(rep.len == 0);
    vbb_free(&rep);
    return result;
}
static void teardown(void) {
    lunet_hexp_destroy(host.sw.hexp);
    pthread_mutex_destroy(&host.dev.internal_q_lock);
    pthread_cond_destroy(&host.dev.stream_seq_cv);
    pthread_mutex_destroy(&host.dev.stream_seq_mu);
}
static unsigned import_count, submit_count;
static VkResult import_result, submit_result;
static VKAPI_ATTR VkResult VKAPI_CALL fake_import(
        VkDevice dev, const VkImportSemaphoreFdInfoKHR *info) {
    (void)dev;
    assert(info->handleType == VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_SYNC_FD_BIT);
    assert(info->flags == VK_SEMAPHORE_IMPORT_TEMPORARY_BIT && info->fd >= 0);
    assert(fcntl(info->fd, F_GETFD) != -1);
    import_count++;
    if (import_result == VK_SUCCESS) close(info->fd); /* driver takes ownership */
    return import_result;
}
static VKAPI_ATTR VkResult VKAPI_CALL fake_submit(
        VkQueue queue, uint32_t count, const VkSubmitInfo *info, VkFence fence) {
    (void)queue;
    assert(!fence && count == 1 && info->waitSemaphoreCount == 1);
    assert(info->pWaitSemaphores[0] == host.sw.acquire_sems[0]);
    submit_count++;
    return submit_result;
}
static void enable_import(VkResult imported, VkResult submitted) {
    import_result = imported;
    submit_result = submitted;
    import_count = submit_count = 0;
    host.sw.acquire_sems[0] = (VkSemaphore)(uintptr_t)1;
    host.dev.internal_queue = (VkQueue)(uintptr_t)2;
    host.dev.vkImportSemaphoreFdKHR = fake_import;
    host.dev.vkQueueSubmit = fake_submit;
}
#endif

#define MS 1000000ull
static int peer, sync_pipe[2], failures;
static void open_session(void) {
    int s[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, s) == 0);
    assert(pipe(sync_pipe) == 0);
    peer = s[1];
    setup(s[0]);
}
static void close_session(void) {
    teardown();
    close(peer);
    close(sync_pipe[0]);
    if (sync_pipe[1] >= 0) close(sync_pipe[1]);
}
static void send_wire(const char *body, int fd, int split_ms) {
    char frame[512];
    int n = snprintf(frame + 4, sizeof(frame) - 4,
        "{\"protocol\":\"lunet-hexp-swapchain-v1\",\"proto_version\":1,%s}", body);
    assert(n > 0 && n < (int)sizeof(frame) - 4);
    memcpy(frame, &n, 4);
    struct iovec part = {frame, split_ms ? 2u : (size_t)n + 4};
    struct msghdr msg = {.msg_iov = &part, .msg_iovlen = 1};
    char control[CMSG_SPACE(sizeof(fd))] = {0};
    if (fd >= 0) {
        msg.msg_control = control;
        msg.msg_controllen = sizeof(control);
        struct cmsghdr *cm = CMSG_FIRSTHDR(&msg);
        cm->cmsg_level = SOL_SOCKET;
        cm->cmsg_type = SCM_RIGHTS;
        cm->cmsg_len = CMSG_LEN(sizeof(fd));
        memcpy(CMSG_DATA(cm), &fd, sizeof(fd));
    }
    assert(sendmsg(peer, &msg, 0) == (ssize_t)part.iov_len);
    if (split_ms) {
        usleep(split_ms * 1000);
        assert(write(peer, frame + 2, n + 2) == n + 2);
    }
}
static void send_slot(int split_ms) {
    send_wire("\"type\":\"acquire\",\"pool_generation\":7,\"buffer_id\":11,"
              "\"has_acquire\":true,\"fd_count\":1", sync_pipe[0], split_ms);
}
static void send_next(void) {
    send_wire("\"type\":\"acquire\",\"pool_generation\":7,\"buffer_id\":12,"
              "\"has_acquire\":false,\"fd_count\":0", -1, 0);
}
static void signal_fd(void) { assert(write(sync_pipe[1], "f", 1) == 1); }
static void expect(const char *label, uint64_t ns, VkResult want, uint32_t idx, int max_ms) {
    uint32_t image = UINT32_MAX;
    uint64_t start = now_ns();
    VkResult got = acquire(ns, &image);
    double ms = (now_ns() - start) / 1e6;
    int ok = got == want && image == (want == VK_SUCCESS ? idx : UINT32_MAX) &&
             ms <= max_ms && (want != VK_TIMEOUT || ms + 0.25 >= ns / 1e6);
    failures += !ok;
    printf("%s %-23s %.3fms result=%d want=%d index=%u %s\n", PATH_NAME, label,
           ms, got, want, image, ok ? "PASS" : "FAIL");
}
static pthread_t waiter;
static void ignore(int sig) { (void)sig; }
static void *interrupt_wait(void *arg) {
    (void)arg;
    for (int i = 0; i < 10; ++i) {
        usleep(10000);
        assert(pthread_kill(waiter, SIGUSR1) == 0);
    }
    return NULL;
}
static void *slow_slot(void *arg) {
    int split = arg ? 60 : 0;
    usleep(50000);
    send_slot(split);
    usleep(55000);
    signal_fd();
    return NULL;
}
static void *delayed_signal(void *arg) {
    usleep(arg ? 1050000 : 40000);
    signal_fd();
    return NULL;
}
static void *retire(void *arg) {
    usleep(15000);
    send_next();
    send_wire(arg ? "\"type\":\"resize\",\"width\":960,\"height\":540" :
                    "\"type\":\"bye\",\"reason\":\"swapchain_retired\"", -1, 0);
    return NULL;
}
static int fd_count(void) {
    DIR *d = opendir("/proc/self/fd");
    assert(d);
    int count = 0;
    while (readdir(d)) count++;
    closedir(d);
    return count;
}
int main(void) {
    alarm(12);
    setbuf(stdout, NULL);
    signal(SIGUSR1, ignore);
    signal(SIGPIPE, SIG_IGN);
    waiter = pthread_self();
    int before = fd_count();
    pthread_t thread;
    open_session();
    expect("empty poll", 0, VK_NOT_READY, 0, 20);
#ifndef MESA_TEST
    wait_seq = 1;
    expect("pending sequence poll", 0, VK_NOT_READY, 0, 20);
    expect("pending sequence", 30 * MS, VK_TIMEOUT, 0, 60);
    wait_seq = 0;
#endif
    assert(!pthread_create(&thread, NULL, interrupt_wait, NULL));
    expect("socket EINTR", 60 * MS, VK_TIMEOUT, 0, 125);
    pthread_join(thread, NULL);
    close_session();

    open_session();
    send_slot(0);
    assert(!pthread_create(&thread, NULL, delayed_signal, NULL));
    expect("fence poll", 0, VK_NOT_READY, 0, 20);
    pthread_join(thread, NULL);
    expect("reacquire", 0, VK_SUCCESS, 0, 20);
    expect("no duplicate", 0, VK_NOT_READY, 0, 20);
    close_session();

    for (int split = 0; split <= 1; split++) {
        open_session();
        assert(!pthread_create(&thread, NULL, slow_slot, split ? &split : NULL));
        expect(split ? "fragment timeout" : "shared budget", 80 * MS, VK_TIMEOUT, 0, 140);
        pthread_join(thread, NULL);
        expect("retry same slot", 0, VK_SUCCESS, 0, 20);
        close_session();
    }

    open_session();
    send_slot(0);
    close(sync_pipe[1]);
    sync_pipe[1] = -1;
    expect("fence hangup", 20 * MS, VK_ERROR_SURFACE_LOST_KHR, 0, 50);
    close_session();

    open_session();
    send_slot(0);
    assert(!pthread_create(&thread, NULL, delayed_signal, &before));
    expect("infinite >1s", UINT64_MAX, VK_SUCCESS, 0, 1600);
    pthread_join(thread, NULL);
    close_session();
    open_session();
    send_wire("\"type\":\"resize\",\"width\":1280,\"height\":720", -1, 0);
    expect("resize", 30 * MS, VK_ERROR_OUT_OF_DATE_KHR, 0, 60);
    close_session();

    open_session();
    send_slot(0);
    assert(!pthread_create(&thread, NULL, interrupt_wait, NULL));
    expect("fence EINTR", 60 * MS, VK_TIMEOUT, 0, 125);
    pthread_join(thread, NULL);
    send_next();
    expect("parked, later slot", 0, VK_NOT_READY, 0, 20);
    expect("repeat finite timeout", 2 * MS, VK_TIMEOUT, 0, 50);
    signal_fd();
    expect("first slot once", 0, VK_SUCCESS, 0, 20);
    expect("deferred slot once", 0, VK_SUCCESS, 1, 20);
    expect("queue drained", 0, VK_NOT_READY, 0, 20);
    close_session();

    open_session();
    assert(!pthread_create(&thread, NULL, slow_slot, NULL));
    expect("saturating finite", UINT64_MAX - 1, VK_SUCCESS, 0, 500);
    pthread_join(thread, NULL);
    close_session();

    for (int i = 0; i < 2; ++i) {
        open_session();
        send_slot(0);
        assert(!pthread_create(&thread, NULL, retire, i ? &i : NULL));
        expect(i ? "resize during fence" : "retire during fence",
               UINT64_MAX, VK_ERROR_OUT_OF_DATE_KHR, 0, 250);
        pthread_join(thread, NULL);
        close_session();
    }

    open_session();
    send_slot(0);
    send_next();
    expect("destroy while parked", 0, VK_NOT_READY, 0, 20);
    close_session();

#ifdef MESA_TEST
    open_session();
    send_next();
    assert(!lunet_hexp_poll_resize(owner.session, NULL, NULL));
    expect("resize poll keeps slot", 0, VK_SUCCESS, 1, 20);
    close_session();
#else
    open_session();
    enable_import(VK_ERROR_INVALID_EXTERNAL_HANDLE, VK_SUCCESS);
    send_slot(0);
    expect("import fallback poll", 0, VK_NOT_READY, 0, 20);
    signal_fd();
    expect("retry after import", 0, VK_SUCCESS, 0, 20);
    assert(import_count == 2 && submit_count == 0);
    close_session();

    for (int i = 0; i < 2; ++i) {
        open_session();
        enable_import(VK_SUCCESS, i ? VK_ERROR_DEVICE_LOST : VK_SUCCESS);
        send_slot(0);
        expect(i ? "queue error" : "GPU wait transfer", 0, submit_result, 0, 20);
        assert(import_count == 1 && submit_count == 1);
        if (i) expect("pool retired", 0, VK_ERROR_SURFACE_LOST_KHR, 0, 20);
        close_session();
    }
#endif
    assert(before == fd_count());
    return failures != 0;
}
