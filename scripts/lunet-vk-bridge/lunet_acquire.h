/* SPDX-License-Identifier: MIT
 * Also embedded in Mesa hostexport/0001. run_acquire_deadline.sh checks parity.
 */
#ifndef LUNET_ACQUIRE_H
#define LUNET_ACQUIRE_H
#include <errno.h>
#include <poll.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static inline uint64_t lunet_now_ns(void) {
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (uint64_t)now.tv_sec * 1000000000ull + (uint64_t)now.tv_nsec;
}

/* UINT64_MAX alone denotes infinity. Never wrap a large finite budget to zero. */
static inline uint64_t lunet_deadline(uint64_t timeout_ns) {
    if (timeout_ns == UINT64_MAX || timeout_ns == 0) return timeout_ns;
    uint64_t now = lunet_now_ns();
    return timeout_ns >= UINT64_MAX - now ? UINT64_MAX - 1 : now + timeout_ns;
}

static inline uint64_t lunet_remaining(uint64_t deadline) {
    if (deadline == UINT64_MAX || deadline == 0) return deadline;
    uint64_t now = lunet_now_ns();
    return deadline > now ? deadline - now : 0;
}

static inline struct timespec lunet_timespec(uint64_t ns) {
    struct timespec ts = {(time_t)(ns / 1000000000ull), (long)(ns % 1000000000ull)};
    return ts;
}

/* Even with no remaining time, check readiness once. Use a bounded slice for
 * very long waits to avoid kernel ktime overflow on huge finite timeouts. */
static inline int lunet_poll_until(struct pollfd *fds, nfds_t n, uint64_t deadline) {
    const uint64_t slice = 3600ull * 1000000000ull;
    for (;;) {
        uint64_t left = lunet_remaining(deadline);
        struct timespec ts = lunet_timespec(left > slice ? slice : left);
        int r = ppoll(fds, n, deadline == UINT64_MAX ? NULL : &ts, NULL);
        if (r < 0 && errno == EINTR) {
            if (!lunet_remaining(deadline)) return 0;
            continue;
        }
        if (r != 0 || left <= slice) return r;
    }
}

/* A resize/retirement can arrive behind other slots while the display holds
 * our fence. Keep those slots in wire order until the next acquire. */
struct lunet_pending_slot { uint32_t id; int fd; };
struct lunet_pending_slots {
    struct lunet_pending_slot slots[8];
    unsigned count;
};

static inline int lunet_defer_slot(struct lunet_pending_slots *q, uint32_t id, int fd) {
    if (q->count == sizeof(q->slots) / sizeof(q->slots[0])) {
        if (fd >= 0) close(fd);
        return -1;
    }
    q->slots[q->count++] = (struct lunet_pending_slot){id, fd};
    return 0;
}

static inline bool lunet_next_slot(struct lunet_pending_slots *q, uint32_t *id, int *fd) {
    if (!q->count) return false;
    *id = q->slots[0].id;
    *fd = q->slots[0].fd;
    memmove(q->slots, q->slots + 1, --q->count * sizeof(q->slots[0]));
    return true;
}

static inline void lunet_clear_slots(struct lunet_pending_slots *q) {
    while (q->count) {
        int fd = q->slots[--q->count].fd;
        if (fd >= 0) close(fd);
    }
}

/* Returns 0 signaled, 1 timeout, 2 out of date, -1 error. The caller owns fd.
 * receive() consumes one immediately available message, preserving partial
 * reads and queuing other acquisitions. Never block on the socket alone here. */
static inline int lunet_wait_sync_until(int fd, int sock, uint64_t deadline,
                                        int (*receive)(void *), void *context,
                                        bool buffered) {
    struct pollfd p[2] = {{fd, POLLIN, 0}, {sock, POLLIN, 0}};
    for (;;) {
        if (buffered) {
            int status = receive(context);
            if (status < 0 || status == 2) return status;
            buffered = status == 0;
            if (buffered) continue;
        }
        int r = lunet_poll_until(p, 2, deadline);
        if (r < 0 || (p[0].revents & (POLLERR | POLLNVAL))) return -1;
        if (!r) return 1;
        if (p[0].revents & POLLIN) return 0;
        if (p[0].revents & POLLHUP) return -1;
        if (!(p[1].revents & POLLIN)) return -1;
        buffered = true;
    }
}
#endif
