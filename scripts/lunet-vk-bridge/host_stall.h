/* SPDX-License-Identifier: MIT */
#ifndef LUNET_HOST_STALL_H
#define LUNET_HOST_STALL_H

#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <unistd.h>

enum HostStallReason {
    STALL_BCN_QUEUE_LOCK, STALL_BCN_IDLE, STALL_BCN_RECLAIM,
    STALL_SUBMIT_LOCK, STALL_SUBMIT_QUEUE_LOCK, STALL_SUBMIT_DRIVER,
    STALL_ACQUIRE_SEQ, STALL_FENCE_SEQ, STALL_ACQUIRE_BUFFER, STALL_ACQUIRE_FENCE,
    STALL_QUEUE_IDLE, STALL_DEVICE_IDLE, STALL_GRAPHICS_PIPELINE, STALL_COMPUTE_PIPELINE,
    STALL_PIPELINE_CACHE, STALL_REASON_COUNT
};

typedef struct {
    uint64_t begin_us, end_us;
    enum HostStallReason reason;
} HostStallEvent;

typedef struct {
    HostStallEvent peak;
    uint64_t next_report_us;
    unsigned count, long_count;
    bool last_report_was_long;
} HostStallWindow;

typedef struct {
    int pipe_fd[2];
    _Atomic unsigned dropped;
    /* Only the listener thread accesses the windows. No worker waits on logging. */
    HostStallWindow windows[STALL_REASON_COUNT];
} HostStallObserver;

#define HOST_STALL_THRESHOLD_US UINT64_C(32000)
#define HOST_STALL_LONG_US UINT64_C(250000)
#define HOST_STALL_WINDOW_US UINT64_C(1000000)

static bool host_stall_open(HostStallObserver *observer) {
    return pipe2(observer->pipe_fd, O_CLOEXEC | O_NONBLOCK) == 0;
}

static inline void host_stall_record(HostStallObserver *observer, enum HostStallReason reason,
                                     uint64_t begin_us, uint64_t end_us) {
    if (end_us - begin_us < HOST_STALL_THRESHOLD_US || observer->pipe_fd[1] < 0) return;
    const HostStallEvent event = { .begin_us = begin_us, .end_us = end_us, .reason = reason };
    /* A single record fits in PIPE_BUF. A full pipe drops an observation, never a frame. */
    if (write(observer->pipe_fd[1], &event, sizeof(event)) != (ssize_t)sizeof(event))
        atomic_fetch_add_explicit(&observer->dropped, 1u, memory_order_relaxed);
}

static void host_stall_collect(HostStallObserver *observer, uint64_t now_us, bool force, FILE *log) {
    static const char *const names[STALL_REASON_COUNT] = {
        "bcn-queue-lock", "bcn-device-idle", "bcn-reclaim",
        "submit-lock", "submit-queue-lock", "submit-driver",
        "acquire-sequence", "fence-sequence", "acquire-buffer", "acquire-cpu-fence",
        "guest-queue-idle", "guest-device-idle", "graphics-pipeline", "compute-pipeline",
        "pipeline-cache-snapshot"
    };
    if (observer->pipe_fd[0] < 0) return;
    HostStallEvent events[32];
    for (;;) {
        ssize_t bytes = read(observer->pipe_fd[0], events, sizeof(events));
        if (bytes < 0 && errno == EINTR) continue;
        if (bytes <= 0) break;
        for (size_t i = 0; i < (size_t)bytes / sizeof(events[0]); ++i) {
            const HostStallEvent *event = &events[i];
            HostStallWindow *window = &observer->windows[event->reason];
            const uint64_t elapsed = event->end_us - event->begin_us;
            if (!window->count || elapsed > window->peak.end_us - window->peak.begin_us)
                window->peak = *event;
            ++window->count;
            if (elapsed >= HOST_STALL_LONG_US) ++window->long_count;
        }
    }
    for (unsigned i = 0; i < STALL_REASON_COUNT; ++i) {
        HostStallWindow *window = &observer->windows[i];
        if (!window->count) continue;
        /* Escalate the first quarter-second wait immediately, even after a shorter
         * report. For a burst keep the largest interval and the actual counts. */
        if (!force && now_us < window->next_report_us &&
            (!window->long_count || window->last_report_was_long)) continue;
        fprintf(log, "[vk-host] stall reason=%s begin_us=%" PRIu64 " end_us=%" PRIu64
                " elapsed_us=%" PRIu64 " count=%u long_count=%u\n", names[i],
                window->peak.begin_us, window->peak.end_us, window->peak.end_us - window->peak.begin_us,
                window->count, window->long_count);
        window->next_report_us = now_us + HOST_STALL_WINDOW_US;
        window->last_report_was_long = window->long_count != 0;
        window->count = window->long_count = 0;
    }
    unsigned lost = atomic_exchange_explicit(&observer->dropped, 0, memory_order_relaxed);
    if (lost) fprintf(log, "[vk-host] stall observations_dropped=%u\n", lost);
}

#endif
