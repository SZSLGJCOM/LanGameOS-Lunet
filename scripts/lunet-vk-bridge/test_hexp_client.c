/* SPDX-License-Identifier: MIT */
/* Exercise the actual Vulkan fence export and HEXP socket path with a controlled peer. */
#include "lunet_hexp_client.c"
#include <assert.h>
#include <signal.h>
#include <sys/stat.h>

typedef struct {
    LunetHexpClient client;
    LunetHexpClient peer;
} Pair;

static void open_pair(Pair *p, bool modern) {
    memset(p, 0, sizeof(*p));
    int sockets[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, sockets) == 0);
    p->client.fd = sockets[0];
    p->peer.fd = sockets[1];
    p->client.pool_generation = 1;
    pthread_mutex_init(&p->client.lock, NULL);
    pthread_mutex_init(&p->client.send_lock, NULL);
    atomic_init(&p->client.failed, false);
    parse_caps(modern ? "{\"features\":[\"explicit_sync\",\"signaled_release\"]}"
                      : "{\"features\":[\"explicit_sync\"]}", &p->client.caps);
    assert(p->client.caps.signaled_release == modern);
}

static void close_pair(Pair *p) {
    close(p->client.fd);
    close(p->peer.fd);
    pthread_mutex_destroy(&p->client.lock);
    pthread_mutex_destroy(&p->client.send_lock);
}

typedef struct {
    LunetHexpClient *client;
    int result;
    uint32_t id;
    int fence_fd;
} Wait;

static void *wait_acquire(void *arg) {
    Wait *w = arg;
    w->result = lunet_hexp_wait_acquire(w->client, UINT64_MAX, &w->id, &w->fence_fd);
    return NULL;
}

static pthread_t start_blocked_wait(Wait *w, LunetHexpClient *c) {
    w->client = c;
    pthread_t thread;
    assert(pthread_create(&thread, NULL, wait_acquire, w) == 0);
    /* Make the ordering deterministic: the receiving worker already holds the RX lock. */
    while (pthread_mutex_trylock(&c->lock) == 0) {
        pthread_mutex_unlock(&c->lock);
        sched_yield();
    }
    return thread;
}

static int exported_fd;
static int fence_source = -1;
static VkResult export_result = VK_SUCCESS;

static VKAPI_ATTR VkResult VKAPI_CALL export_fence(VkDevice device, const VkFenceGetFdInfoKHR *info, int *fd) {
    (void)device;
    assert(info->sType == VK_STRUCTURE_TYPE_FENCE_GET_FD_INFO_KHR);
    assert(info->handleType == VK_EXTERNAL_FENCE_HANDLE_TYPE_SYNC_FD_BIT);
    if (export_result == VK_SUCCESS) {
        exported_fd = fence_source < 0 ? -1 : dup(fence_source);
        assert(fence_source < 0 || exported_fd >= 0);
        *fd = exported_fd;
    }
    return export_result;
}

static VkResult present(Pair *p, uint32_t id) {
    return lunet_hexp_present_fence(&p->client, id, VK_NULL_HANDLE, (VkFence)(uintptr_t)1,
                                    export_fence, LUNET_HEXP_DIRECT);
}

static void verify_present(Pair *p, uint32_t id, bool completed) {
    char *msg = NULL;
    int fds[HEXP_MAX_FDS];
    uint32_t n = 0;
    assert(hexp_frame_recv(&p->peer, 250, &msg, fds, &n) == 0);
    uint64_t wire_id, count;
    bool has_fd;
    assert(get_u64(msg, "buffer_id", &wire_id) && wire_id == id);
    assert(get_u64(msg, "fd_count", &count) && count == n && n == (uint32_t)!completed);
    assert(get_bool(msg, "has_release", &has_fd) && has_fd == !completed);
    assert(strstr(msg, "\"producer_copy\":\"direct\""));
    if (completed) {
        bool signaled = false;
        assert(get_bool(msg, "release_complete", &signaled) && signaled);
    } else {
        assert(!strstr(msg, "release_complete"));
        char mark;
        assert(read(fds[0], &mark, 1) == 1 && mark == 'F');
        close(fds[0]);
    }
    free(msg);
}

static void test_completed_ring_and_full_duplex(void) {
    Pair p;
    open_pair(&p, true);
    for (unsigned i = 0; i < 12; i++) {
        uint32_t id = i % 4 + 1;
        Wait w = {0};
        pthread_t thread = start_blocked_wait(&w, &p.client);
        assert(present(&p, id) == VK_SUCCESS);
        verify_present(&p, id, true);
        char release[160];
        int len = snprintf(release, sizeof(release),
            "{\"type\":\"acquire\",\"pool_generation\":1,\"buffer_id\":%u,\"has_acquire\":false,\"fd_count\":0}", id);
        assert(len > 0 && hexp_frame_send(p.peer.fd, release, (uint32_t)len, NULL, 0));
        assert(pthread_join(thread, NULL) == 0 && w.result == 0 && w.id == id && w.fence_fd == -1);
    }
    close_pair(&p);
}

static void test_legacy_fd_and_export_failure(void) {
    Pair p;
    open_pair(&p, false);
    int pipe_fds[2];
    assert(pipe(pipe_fds) == 0 && write(pipe_fds[1], "F", 1) == 1);
    fence_source = pipe_fds[0];
    assert(present(&p, 4) == VK_SUCCESS);
    assert(fcntl(exported_fd, F_GETFD) == -1 && errno == EBADF);
    verify_present(&p, 4, false);
    close(pipe_fds[0]);
    close(pipe_fds[1]);
    fence_source = -1;

    Wait w = {0};
    pthread_t thread = start_blocked_wait(&w, &p.client);
    export_result = VK_ERROR_TOO_MANY_OBJECTS;
    assert(present(&p, 4) == VK_ERROR_TOO_MANY_OBJECTS);
    assert(pthread_join(thread, NULL) == 0 && w.result == -1);
    char byte;
    assert(read(p.peer.fd, &byte, 1) == 0);
    close_pair(&p);
    export_result = VK_SUCCESS;

    open_pair(&p, false);
    assert(present(&p, 4) == VK_ERROR_SURFACE_LOST_KHR); /* No legacy sync_file provider. */
    assert(read(p.peer.fd, &byte, 1) == 0);
    close_pair(&p);
}

static void test_retirement_is_out_of_date(void) {
    Pair p;
    open_pair(&p, true);
    Wait w = {0};
    pthread_t thread = start_blocked_wait(&w, &p.client);
    const char bye[] = "{\"type\":\"bye\",\"reason\":\"swapchain_retired\"}";
    assert(hexp_frame_send(p.peer.fd, bye, sizeof(bye) - 1, NULL, 0));
    assert(pthread_join(thread, NULL) == 0 && w.result == 2 && w.fence_fd == -1);
    close_pair(&p);
}

static LunetHexpClient *request_windowless_pool(const char *socket_path) {
    LunetHexpClient *c = lunet_hexp_connect(socket_path, "wayland");
    assert(c);
    const LunetHexpCaps *caps = lunet_hexp_caps(c);
    assert(caps && caps->signaled_release && caps->max_buffers >= 3);
    assert(caps->n_fourccs && caps->n_modifiers);
    const uint32_t code = caps->fourccs[0];
    char fourcc[5] = {(char)code, (char)(code >> 8), (char)(code >> 16), (char)(code >> 24), 0};
    assert(!strcmp(fourcc, "AB24") || !strcmp(fourcc, "XB24") ||
           !strcmp(fourcc, "AR24") || !strcmp(fourcc, "XR24"));
    const char *format = fourcc[1] == 'B' ? "VK_FORMAT_R8G8B8A8_UNORM" : "VK_FORMAT_B8G8R8A8_UNORM";
    assert(lunet_hexp_request_pool(c, 640, 360, fourcc, format,
                                   caps->usage, 3, caps->modifiers, caps->n_modifiers,
                                   "wayland", false, 0));
    assert(lunet_hexp_buffer_count(c) == 3);
    return c;
}

/* Device test with a detached Surface. Recycle the exported slots, then
 * replace the swapchain while the first connection waits for another slot. */
static void test_windowless_pool(const char *socket_path) {
    LunetHexpClient *c = request_windowless_pool(socket_path);
    const LunetHexpCaps *caps = lunet_hexp_caps(c);
    struct stat planes[3];
    uint32_t ids[3];
    for (unsigned i = 0; i < 3; i++) {
        const LunetHexpBuffer *b = lunet_hexp_buffer_at(c, i);
        assert(b && b->width == 640 && b->height == 360 && b->fourcc == caps->fourccs[0]);
        assert(b->num_planes == 1 && b->strides[0] && b->alloc_size);
        assert(fstat(b->dmabuf_fd, &planes[i]) == 0);
        assert(fcntl(b->dmabuf_fd, F_GETFD) == FD_CLOEXEC);
        ids[i] = b->buffer_id;
        for (unsigned j = 0; j < i; j++) {
            assert(ids[j] != ids[i]);
            assert(planes[j].st_ino != planes[i].st_ino || planes[j].st_dev != planes[i].st_dev);
        }
    }
    for (unsigned round = 0; round < 4; round++) {
        unsigned seen = 0;
        for (unsigned i = 0; i < 3; i++) {
            uint32_t id;
            int fd;
            assert(lunet_hexp_wait_acquire(c, 1000000000ULL, &id, &fd) == 0);
            unsigned slot = 0;
            while (slot < 3 && ids[slot] != id) slot++;
            assert(slot < 3);
            seen |= 1u << slot;
            if (round == 2) {
                /* A detached Surface cannot consume the producer fence. Use
                 * tagged pipes to check the fd returns to the correct slot. */
                unsigned char marker;
                assert(fd >= 0 && fcntl(fd, F_GETFD) == FD_CLOEXEC);
                assert(read(fd, &marker, 1) == 1 && marker == slot);
                close(fd);
            } else {
                assert(fd == -1);
            }
        }
        assert(seen == 7);
        if (round == 3) break;
        for (unsigned i = 0; i < 3; i++) {
            if (round == 1) {
                int tag[2];
                unsigned char marker = (unsigned char)i;
                assert(pipe(tag) == 0 && write(tag[1], &marker, 1) == 1);
                close(tag[1]);
                fence_source = tag[0];
            }
            assert(lunet_hexp_present_fence(c, ids[i], VK_NULL_HANDLE, (VkFence)(uintptr_t)1,
                                            export_fence, LUNET_HEXP_DIRECT) == VK_SUCCESS);
            if (fence_source >= 0) close(fence_source);
            fence_source = -1;
        }
    }
    Wait retired = {0};
    pthread_t waiter = start_blocked_wait(&retired, c);
    LunetHexpClient *next = request_windowless_pool(socket_path);
    assert(pthread_join(waiter, NULL) == 0 && retired.result == 2 && retired.fence_fd == -1);
    lunet_hexp_destroy(c);
    unsigned acquired = 0;
    for (unsigned i = 0; i < 3; i++) {
        uint32_t id;
        int fd;
        assert(lunet_hexp_wait_acquire(next, 1000000000ULL, &id, &fd) == 0 && fd == -1);
        for (unsigned j = 0; j < 3; j++) {
            assert(id != ids[j]);
            if (lunet_hexp_buffer_at(next, j)->buffer_id == id) acquired |= 1u << j;
        }
    }
    assert(acquired == 7);
    lunet_hexp_destroy(next);
    puts("Host Export recycled three distinct DMA-BUFs and retired a blocked swapchain");
}

int main(int argc, char **argv) {
    alarm(8);
    if (argc == 2) {
        test_windowless_pool(argv[1]);
        return 0;
    }
    assert(argc == 1);
    test_completed_ring_and_full_duplex();
    test_legacy_fd_and_export_failure();
    test_retirement_is_out_of_date();
    puts("PASS: completed and descriptor releases, full-duplex acquire, failed export retires pool");
    return 0;
}
