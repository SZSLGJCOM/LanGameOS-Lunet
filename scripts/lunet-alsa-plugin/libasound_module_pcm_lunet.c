/*
 * libasound_module_pcm_lunet.c — Clean-room zero-subprocess ALSA ioplug PCM plugin
 * for Lunet Android Linux guest runtime.
 *
 * Eliminates ALSA `type file` + `popen("/bin/sh -c lunet-audio-export")` subprocess
 * spawning, pipe copies, and per-stream helper processes. Writes S16_LE PCM directly
 * from the guest process (e.g. Wine's `winealsa.drv`) to:
 *   1. Host multi-client AudioMixerServer Unix socket (`$LUNET_AUDIO_SOCK`, `LNAM` v1), or
 *   2. Direct shared-memory SPSC audio ring (`$LUNET_AUDIO_RING`, `LNRG` v1 + futex wake).
 *
 * Resolves `snd_pcm_ioplug_*` symbols at runtime via `dlsym` so `DT_NEEDED` contains
 * only `libc.so.6` (no `libasound.so.2` DT_NEEDED dependency).
 */

#define _GNU_SOURCE

#include <alsa/asoundlib.h>
#include <alsa/pcm_external.h>

#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/futex.h>
#include <poll.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/timerfd.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

/* ---- lunet-ipc-ring LNRG v1 binary layout (crates/lunet-ipc-ring/src/lib.rs) ---- */
#define LNRG_MAGIC_0 'L'
#define LNRG_MAGIC_1 'N'
#define LNRG_MAGIC_2 'R'
#define LNRG_MAGIC_3 'G'
#define LNRG_VERSION 1u
#define LNRG_WAITERS_OFFSET 16u
#define LNRG_HEAD_OFFSET 64u
#define LNRG_TAIL_OFFSET 128u
#define LNRG_DATA_OFFSET 192u

/* ---- lunet-audio-relay LNAM v1 socket handshake (crates/lunet-audio-relay/src/mixer.rs) ---- */
#define LNAM_HEADER_LEN 12u
#define LNAM_VERSION 1u

/* ---- Dynamic libasound symbol resolution (avoids DT_NEEDED: libasound.so.2) ---- */
typedef int (*fn_ioplug_create)(snd_pcm_ioplug_t *, const char *, snd_pcm_stream_t, int);
typedef int (*fn_ioplug_delete)(snd_pcm_ioplug_t *);
typedef int (*fn_ioplug_set_param_list)(snd_pcm_ioplug_t *, int, unsigned int, const unsigned int *);
typedef int (*fn_ioplug_set_param_minmax)(snd_pcm_ioplug_t *, int, unsigned int, unsigned int);
typedef const snd_pcm_channel_area_t *(*fn_ioplug_mmap_areas)(const snd_pcm_ioplug_t *);

static fn_ioplug_create p_ioplug_create = NULL;
static fn_ioplug_delete p_ioplug_delete = NULL;
static fn_ioplug_set_param_list p_ioplug_set_param_list = NULL;
static fn_ioplug_set_param_minmax p_ioplug_set_param_minmax = NULL;
static fn_ioplug_mmap_areas p_ioplug_mmap_areas = NULL;

static void *resolve_alsa_sym(const char *name) {
    void *sym = dlsym(RTLD_DEFAULT, name);
    if (sym) {
        return sym;
    }
    static const char *const k_alsa_libs[] = {
        "libasound.so.2",
        "/usr/lib/libasound.so.2",
        "/usr/lib/aarch64-linux-gnu/libasound.so.2",
        "/lib/libasound.so.2",
        "/lib/aarch64-linux-gnu/libasound.so.2",
    };
    for (size_t i = 0; i < sizeof(k_alsa_libs) / sizeof(k_alsa_libs[0]); i++) {
        void *h = dlopen(k_alsa_libs[i], RTLD_LAZY | RTLD_NOLOAD);
        if (h) {
            sym = dlsym(h, name);
            if (sym) {
                return sym;
            }
        }
    }
    for (size_t i = 0; i < sizeof(k_alsa_libs) / sizeof(k_alsa_libs[0]); i++) {
        void *h = dlopen(k_alsa_libs[i], RTLD_LAZY | RTLD_LOCAL);
        if (h) {
            sym = dlsym(h, name);
            if (sym) {
                return sym;
            }
        }
    }
    return NULL;
}

static int ensure_alsa_syms(void) {
    if (p_ioplug_create && p_ioplug_delete &&
        p_ioplug_set_param_list && p_ioplug_set_param_minmax &&
        p_ioplug_mmap_areas) {
        return 0;
    }
    p_ioplug_create = (fn_ioplug_create)resolve_alsa_sym("snd_pcm_ioplug_create");
    p_ioplug_delete = (fn_ioplug_delete)resolve_alsa_sym("snd_pcm_ioplug_delete");
    p_ioplug_set_param_list = (fn_ioplug_set_param_list)resolve_alsa_sym("snd_pcm_ioplug_set_param_list");
    p_ioplug_set_param_minmax = (fn_ioplug_set_param_minmax)resolve_alsa_sym("snd_pcm_ioplug_set_param_minmax");
    p_ioplug_mmap_areas = (fn_ioplug_mmap_areas)resolve_alsa_sym("snd_pcm_ioplug_mmap_areas");
    return (p_ioplug_create && p_ioplug_delete &&
            p_ioplug_set_param_list && p_ioplug_set_param_minmax &&
            p_ioplug_mmap_areas) ? 0 : -ENOSYS;
}

/* ---- Helpers ---- */
static uint64_t monotonic_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static uint32_t read_u32_le(const uint8_t *p) {
    return (uint32_t)p[0] |
           ((uint32_t)p[1] << 8) |
           ((uint32_t)p[2] << 16) |
           ((uint32_t)p[3] << 24);
}

static uint64_t read_u64_le(const uint8_t *p) {
    return (uint64_t)read_u32_le(p) | ((uint64_t)read_u32_le(p + 4) << 32);
}

static void write_u32_le(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)(v & 0xffu);
    p[1] = (uint8_t)((v >> 8) & 0xffu);
    p[2] = (uint8_t)((v >> 16) & 0xffu);
    p[3] = (uint8_t)((v >> 24) & 0xffu);
}

typedef enum {
    BACKEND_NONE = 0,
    BACKEND_SOCKET = 1,
    BACKEND_RING = 2
} lunet_backend_t;

typedef struct {
    snd_pcm_ioplug_t io;
    lunet_backend_t backend;

    /* Socket backend (`$LUNET_AUDIO_SOCK`) */
    char sock_path[sizeof(((struct sockaddr_un *)0)->sun_path)];
    int sock_fd;
    unsigned int handshake_rate;
    unsigned int handshake_channels;

    /* Direct SPSC ring backend (`$LUNET_AUDIO_RING`) */
    uint8_t *ring_base;
    size_t ring_map_len;
    size_t ring_capacity;
    unsigned int device_rate;

    /* Pacing & ALSA virtual DMA pointer */
    int timer_fd;
    int started;
    uint64_t start_ns;
    uint64_t hw_base_frames;
    uint64_t hw_total_frames;
    uint64_t written_frames;
    snd_pcm_uframes_t last_appl_ptr;
    snd_pcm_uframes_t hw_ptr_mod;

    /* Scratch buffer for non-packed channel areas */
    uint8_t *scratch;
    size_t scratch_cap;
} lunet_pcm_t;

/* ---- Direct LNRG v1 shared-memory ring producer ---- */
static int ring_attach(lunet_pcm_t *lp, const char *path) {
    int fd = open(path, O_RDWR | O_CLOEXEC);
    if (fd < 0) {
        return -errno;
    }
    struct stat st;
    if (fstat(fd, &st) != 0 || st.st_size < (off_t)LNRG_DATA_OFFSET) {
        int err = errno ? -errno : -EINVAL;
        close(fd);
        return err;
    }
    size_t map_len = (size_t)st.st_size;
    void *base = mmap(NULL, map_len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    close(fd);
    if (base == MAP_FAILED) {
        return -errno;
    }
    const uint8_t *hdr = (const uint8_t *)base;
    if (hdr[0] != LNRG_MAGIC_0 || hdr[1] != LNRG_MAGIC_1 ||
        hdr[2] != LNRG_MAGIC_2 || hdr[3] != LNRG_MAGIC_3) {
        munmap(base, map_len);
        return -EINVAL;
    }
    if (read_u32_le(hdr + 4) != LNRG_VERSION) {
        munmap(base, map_len);
        return -EINVAL;
    }
    uint64_t cap = read_u64_le(hdr + 8);
    if (cap == 0 || (cap & (cap - 1)) != 0 || cap > (uint64_t)(map_len - LNRG_DATA_OFFSET) ||
        LNRG_DATA_OFFSET + (size_t)cap != map_len) {
        munmap(base, map_len);
        return -EINVAL;
    }
    lp->ring_base = (uint8_t *)base;
    lp->ring_map_len = map_len;
    lp->ring_capacity = (size_t)cap;
    return 0;
}

static void ring_detach(lunet_pcm_t *lp) {
    if (lp->ring_base) {
        munmap(lp->ring_base, lp->ring_map_len);
        lp->ring_base = NULL;
        lp->ring_map_len = 0;
        lp->ring_capacity = 0;
    }
}

static size_t ring_write_frames(lunet_pcm_t *lp, const uint8_t *data, size_t bytes, size_t frame_bytes) {
    if (!lp->ring_base || bytes < frame_bytes) {
        return 0;
    }
    _Atomic uint64_t *head_ptr = (_Atomic uint64_t *)(lp->ring_base + LNRG_HEAD_OFFSET);
    _Atomic uint64_t *tail_ptr = (_Atomic uint64_t *)(lp->ring_base + LNRG_TAIL_OFFSET);
    _Atomic uint32_t *waiters_ptr = (_Atomic uint32_t *)(lp->ring_base + LNRG_WAITERS_OFFSET);
    uint8_t *ring_data = lp->ring_base + LNRG_DATA_OFFSET;
    size_t cap = lp->ring_capacity;

    uint64_t head = atomic_load_explicit(head_ptr, memory_order_relaxed);
    uint64_t tail = atomic_load_explicit(tail_ptr, memory_order_acquire);
    uint64_t diff = head - tail;
    size_t used = (diff >= (uint64_t)cap) ? cap : (size_t)diff;
    size_t free_bytes = cap - used;

    size_t want = bytes < free_bytes ? bytes : free_bytes;
    want = (want / frame_bytes) * frame_bytes;
    if (want == 0) {
        return 0;
    }

    size_t start = (size_t)(head & (uint64_t)(cap - 1));
    size_t first = want < (cap - start) ? want : (cap - start);
    memcpy(ring_data + start, data, first);
    if (want > first) {
        memcpy(ring_data, data + first, want - first);
    }

    atomic_store_explicit(head_ptr, head + (uint64_t)want, memory_order_release);
    /* Pairs with SeqCst fence in lunet-ipc-ring Consumer::wait_for_data. */
    atomic_thread_fence(memory_order_seq_cst);
    if (atomic_load_explicit(waiters_ptr, memory_order_relaxed) != 0) {
        /* Shared futex (no FUTEX_PRIVATE_FLAG) on low 32 bits of little-endian `head`. */
        uint32_t *wake_word = (uint32_t *)(lp->ring_base + LNRG_HEAD_OFFSET);
        (void)syscall(SYS_futex, wake_word, FUTEX_WAKE, 1, NULL, NULL, 0);
    }
    return want;
}

/* ---- Unix socket LNAM v1 mixer client ---- */
static void sock_close(lunet_pcm_t *lp) {
    if (lp->sock_fd >= 0) {
        close(lp->sock_fd);
        lp->sock_fd = -1;
    }
    lp->handshake_rate = 0;
    lp->handshake_channels = 0;
}

static int send_all(int fd, const uint8_t *buf, size_t len) {
    size_t off = 0;
    while (off < len) {
        ssize_t n = send(fd, buf + off, len - off, MSG_NOSIGNAL);
        if (n > 0) {
            off += (size_t)n;
        } else if (n < 0 && errno == EINTR) {
            continue;
        } else {
            return -1;
        }
    }
    return 0;
}

static int sock_ensure_connected(lunet_pcm_t *lp, unsigned int rate, unsigned int channels) {
    if (lp->sock_fd >= 0 &&
        lp->handshake_rate == rate &&
        lp->handshake_channels == channels) {
        return 0;
    }
    sock_close(lp);
    if (lp->sock_path[0] == '\0' || channels == 0 || channels > 8 || rate == 0) {
        return -EINVAL;
    }
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) {
        return -errno;
    }
    struct timeval tv;
    tv.tv_sec = 0;
    tv.tv_usec = 50000; /* 50 ms bounded send timeout prevents audio-thread deadlock */
    (void)setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));

    struct sockaddr_un addr;
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    memcpy(addr.sun_path, lp->sock_path, sizeof(addr.sun_path));
    addr.sun_path[sizeof(addr.sun_path) - 1] = '\0';

    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0) {
        int err = -errno;
        close(fd);
        return err;
    }

    uint8_t hdr[LNAM_HEADER_LEN];
    hdr[0] = 'L';
    hdr[1] = 'N';
    hdr[2] = 'A';
    hdr[3] = 'M';
    hdr[4] = LNAM_VERSION;
    hdr[5] = (uint8_t)channels;
    hdr[6] = 0;
    hdr[7] = 0;
    write_u32_le(hdr + 8, (uint32_t)rate);

    if (send_all(fd, hdr, sizeof(hdr)) != 0) {
        int err = errno ? -errno : -EPIPE;
        close(fd);
        return err;
    }
    lp->sock_fd = fd;
    lp->handshake_rate = rate;
    lp->handshake_channels = channels;
    return 0;
}

static void timer_arm(lunet_pcm_t *lp, unsigned int period_frames, unsigned int rate) {
    if (lp->timer_fd < 0 || rate == 0) {
        return;
    }
    uint64_t period_ns = ((uint64_t)period_frames * 1000000000ULL) / (uint64_t)rate;
    uint64_t tick_ns = period_ns / 2;
    if (tick_ns < 2000000ULL) {
        tick_ns = 2000000ULL; /* >= 2 ms */
    }
    if (tick_ns > 20000000ULL) {
        tick_ns = 20000000ULL; /* <= 20 ms */
    }
    struct itimerspec its;
    memset(&its, 0, sizeof(its));
    its.it_value.tv_sec = (time_t)(tick_ns / 1000000000ULL);
    its.it_value.tv_nsec = (long)(tick_ns % 1000000000ULL);
    its.it_interval = its.it_value;
    (void)timerfd_settime(lp->timer_fd, 0, &its, NULL);
}

static void timer_disarm(lunet_pcm_t *lp) {
    if (lp->timer_fd < 0) {
        return;
    }
    struct itimerspec its;
    memset(&its, 0, sizeof(its));
    (void)timerfd_settime(lp->timer_fd, 0, &its, NULL);
}

static snd_pcm_sframes_t lunet_emit_areas(lunet_pcm_t *lp,
                                          snd_pcm_ioplug_t *io,
                                          const snd_pcm_channel_area_t *areas,
                                          snd_pcm_uframes_t offset,
                                          snd_pcm_uframes_t size);

static void lunet_flush_mmap(lunet_pcm_t *lp, snd_pcm_ioplug_t *io) {
    if (!lp || !io || !io->mmap_rw || io->buffer_size == 0 || io->channels == 0 ||
        !p_ioplug_mmap_areas) {
        return;
    }
    const snd_pcm_channel_area_t *areas = p_ioplug_mmap_areas(io);
    if (!areas || !areas[0].addr) {
        return;
    }
    snd_pcm_uframes_t cur_appl = io->appl_ptr;
    if (cur_appl == lp->last_appl_ptr) {
        return;
    }
    snd_pcm_uframes_t pending = 0;
    if (cur_appl > lp->last_appl_ptr) {
        pending = cur_appl - lp->last_appl_ptr;
    } else if (cur_appl == 0) {
        /* Stream reset to 0 without prepare. */
        lp->last_appl_ptr = 0;
        return;
    } else {
        /* Boundary wraparound: compute modulo-buffer_size distance safely. */
        snd_pcm_uframes_t prev_mod = lp->last_appl_ptr % io->buffer_size;
        snd_pcm_uframes_t cur_mod = cur_appl % io->buffer_size;
        pending = (cur_mod >= prev_mod)
                      ? (cur_mod - prev_mod)
                      : (io->buffer_size - prev_mod + cur_mod);
    }
    if (pending > io->buffer_size) {
        /* Clamp against stale/rewound pointers so we never read past ring capacity. */
        lp->last_appl_ptr = cur_appl - io->buffer_size;
        pending = io->buffer_size;
    }
    snd_pcm_uframes_t cursor = lp->last_appl_ptr % io->buffer_size;
    while (pending > 0) {
        snd_pcm_uframes_t chunk = io->buffer_size - cursor;
        if (chunk > pending) {
            chunk = pending;
        }
        (void)lunet_emit_areas(lp, io, areas, cursor, chunk);
        cursor = (cursor + chunk) % io->buffer_size;
        pending -= chunk;
    }
    lp->last_appl_ptr = cur_appl;
}

/* ---- ALSA ioplug callbacks ---- */
static int lunet_prepare(snd_pcm_ioplug_t *io) {
    lunet_pcm_t *lp = (lunet_pcm_t *)io->private_data;
    lp->started = 0;
    lp->start_ns = 0;
    lp->hw_base_frames = 0;
    lp->hw_total_frames = 0;
    lp->written_frames = 0;
    lp->last_appl_ptr = 0;
    lp->hw_ptr_mod = 0;
    timer_disarm(lp);

    if (lp->backend == BACKEND_SOCKET) {
        if (sock_ensure_connected(lp, io->rate, io->channels) != 0) {
            /* Graceful fallback to direct shared-memory ring if mixer socket went away. */
            const char *ring_env = getenv("LUNET_AUDIO_RING");
            if (ring_env && ring_env[0] != '\0' && ring_attach(lp, ring_env) == 0) {
                lp->backend = BACKEND_RING;
            }
        }
    }
    return 0;
}

static int lunet_start(snd_pcm_ioplug_t *io) {
    lunet_pcm_t *lp = (lunet_pcm_t *)io->private_data;
    lunet_flush_mmap(lp, io);
    if (!lp->started) {
        lp->started = 1;
        lp->start_ns = monotonic_ns();
        lp->hw_base_frames = lp->hw_total_frames;
        timer_arm(lp, (unsigned int)io->period_size, io->rate);
    }
    return 0;
}

static int lunet_stop(snd_pcm_ioplug_t *io) {
    lunet_pcm_t *lp = (lunet_pcm_t *)io->private_data;
    lunet_flush_mmap(lp, io);
    lp->started = 0;
    timer_disarm(lp);
    return 0;
}

static void lunet_advance_clock(lunet_pcm_t *lp, snd_pcm_ioplug_t *io) {
    lunet_flush_mmap(lp, io);
    if (!lp->started || io->rate == 0 || io->buffer_size == 0) {
        return;
    }
    uint64_t now = monotonic_ns();
    uint64_t elapsed_ns = (now > lp->start_ns) ? (now - lp->start_ns) : 0;
    uint64_t target = lp->hw_base_frames + (elapsed_ns * (uint64_t)io->rate) / 1000000000ULL;

    /* Clamp playback cursor to written audio so momentary loading pauses do not trigger
     * spurious XRUN teardown storms; re-anchor clock when caught up. */
    if (target > lp->written_frames) {
        target = lp->written_frames;
        lp->start_ns = now;
        lp->hw_base_frames = target;
    }
    if (target > lp->hw_total_frames) {
        uint64_t step = target - lp->hw_total_frames;
        /* Never step by >= buffer_size in one update (prevents mod buffer_size wrap aliasing). */
        uint64_t max_step = (io->buffer_size > 1) ? (uint64_t)(io->buffer_size - 1) : 1;
        if (step > max_step) {
            step = max_step;
        }
        lp->hw_total_frames += step;
        lp->hw_ptr_mod = (snd_pcm_uframes_t)(lp->hw_total_frames % (uint64_t)io->buffer_size);
    }
}

static snd_pcm_sframes_t lunet_pointer(snd_pcm_ioplug_t *io) {
    lunet_pcm_t *lp = (lunet_pcm_t *)io->private_data;
    lunet_advance_clock(lp, io);
    return (snd_pcm_sframes_t)lp->hw_ptr_mod;
}

static int lunet_delay(snd_pcm_ioplug_t *io, snd_pcm_sframes_t *delayp) {
    lunet_pcm_t *lp = (lunet_pcm_t *)io->private_data;
    lunet_advance_clock(lp, io);
    uint64_t queued = (lp->written_frames > lp->hw_total_frames)
                          ? (lp->written_frames - lp->hw_total_frames)
                          : 0;
    *delayp = (snd_pcm_sframes_t)queued;
    return 0;
}

static snd_pcm_sframes_t lunet_emit_areas(lunet_pcm_t *lp,
                                          snd_pcm_ioplug_t *io,
                                          const snd_pcm_channel_area_t *areas,
                                          snd_pcm_uframes_t offset,
                                          snd_pcm_uframes_t size) {
    if (size == 0) {
        return 0;
    }

    size_t ch = (size_t)io->channels;
    size_t frame_bytes = ch * 2u; /* S16_LE */
    size_t total_bytes = (size_t)size * frame_bytes;
    const uint8_t *src = NULL;

    /* Fast path: tightly packed interleaved S16_LE. */
    if (areas[0].first == 0 && areas[0].step == (unsigned int)(frame_bytes * 8u)) {
        int packed = 1;
        for (size_t c = 1; c < ch; c++) {
            if (areas[c].addr != areas[0].addr ||
                areas[c].step != areas[0].step ||
                areas[c].first != (unsigned int)(c * 16u)) {
                packed = 0;
                break;
            }
        }
        if (packed) {
            src = (const uint8_t *)areas[0].addr + (size_t)offset * frame_bytes;
        }
    }

    if (!src) {
        if (lp->scratch_cap < total_bytes) {
            uint8_t *nb = (uint8_t *)realloc(lp->scratch, total_bytes);
            if (!nb) {
                return -ENOMEM;
            }
            lp->scratch = nb;
            lp->scratch_cap = total_bytes;
        }
        for (snd_pcm_uframes_t f = 0; f < size; f++) {
            for (size_t c = 0; c < ch; c++) {
                size_t byte_off = (areas[c].first + (offset + f) * areas[c].step) / 8u;
                const uint8_t *sample = (const uint8_t *)areas[c].addr + byte_off;
                uint8_t *dst = lp->scratch + (size_t)f * frame_bytes + c * 2u;
                dst[0] = sample[0];
                dst[1] = sample[1];
            }
        }
        src = lp->scratch;
    }

    if (lp->backend == BACKEND_SOCKET) {
        if (lp->sock_fd < 0) {
            (void)sock_ensure_connected(lp, io->rate, io->channels);
        }
        if (lp->sock_fd >= 0) {
            if (send_all(lp->sock_fd, src, total_bytes) != 0) {
                /* Reconnect lazily on next transfer; do not crash or stall game audio. */
                sock_close(lp);
            }
        }
    } else if (lp->backend == BACKEND_RING) {
        (void)ring_write_frames(lp, src, total_bytes, frame_bytes);
    }

    lp->written_frames += (uint64_t)size;
    return (snd_pcm_sframes_t)size;
}

static snd_pcm_sframes_t lunet_transfer(snd_pcm_ioplug_t *io,
                                        const snd_pcm_channel_area_t *areas,
                                        snd_pcm_uframes_t offset,
                                        snd_pcm_uframes_t size) {
    lunet_pcm_t *lp = (lunet_pcm_t *)io->private_data;
    snd_pcm_sframes_t n = lunet_emit_areas(lp, io, areas, offset, size);
    if (n > 0) {
        lp->last_appl_ptr = io->appl_ptr + (snd_pcm_uframes_t)n;
    }
    return n;
}

static int lunet_drain(snd_pcm_ioplug_t *io) {
    lunet_pcm_t *lp = (lunet_pcm_t *)io->private_data;
    if (lp->started && io->rate > 0) {
        lunet_advance_clock(lp, io);
        if (lp->written_frames > lp->hw_total_frames) {
            uint64_t rem = lp->written_frames - lp->hw_total_frames;
            if (rem > io->buffer_size) {
                rem = io->buffer_size;
            }
            uint64_t ns = (rem * 1000000000ULL) / (uint64_t)io->rate;
            if (ns > 250000000ULL) {
                ns = 250000000ULL;
            }
            struct timespec ts;
            ts.tv_sec = (time_t)(ns / 1000000000ULL);
            ts.tv_nsec = (long)(ns % 1000000000ULL);
            nanosleep(&ts, NULL);
        }
    }
    return lunet_stop(io);
}

static int lunet_poll_revents(snd_pcm_ioplug_t *io, struct pollfd *pfd,
                              unsigned int nfds, unsigned short *revents) {
    lunet_pcm_t *lp = (lunet_pcm_t *)io->private_data;
    *revents = 0;
    if (nfds > 0 && (pfd[0].revents & POLLIN)) {
        uint64_t exp = 0;
        ssize_t ignored = read(pfd[0].fd, &exp, sizeof(exp));
        (void)ignored;
    }
    lunet_advance_clock(lp, io);
    uint64_t queued = (lp->written_frames > lp->hw_total_frames)
                          ? (lp->written_frames - lp->hw_total_frames)
                          : 0;
    if (!lp->started || queued + io->period_size <= io->buffer_size || queued < io->buffer_size) {
        *revents = POLLOUT;
    }
    return 0;
}

static int lunet_close(snd_pcm_ioplug_t *io) {
    lunet_pcm_t *lp = (lunet_pcm_t *)io->private_data;
    if (!lp) {
        return 0;
    }
    lunet_flush_mmap(lp, io);
    timer_disarm(lp);
    if (lp->timer_fd >= 0) {
        close(lp->timer_fd);
        lp->timer_fd = -1;
    }
    sock_close(lp);
    ring_detach(lp);
    free(lp->scratch);
    lp->scratch = NULL;
    free(lp);
    io->private_data = NULL;
    return 0;
}

static const snd_pcm_ioplug_callback_t lunet_callback = {
    .start = lunet_start,
    .stop = lunet_stop,
    .pointer = lunet_pointer,
    .transfer = lunet_transfer,
    .close = lunet_close,
    .prepare = lunet_prepare,
    .drain = lunet_drain,
    .poll_revents = lunet_poll_revents,
    .delay = lunet_delay,
};

static int set_hw_constraints(lunet_pcm_t *lp) {
    /* Native ioplug mmap_rw=1 exposes both MMAP_INTERLEAVED (Wine winealsa.drv / OpenAL WASAPI)
     * and RW_INTERLEAVED (Chromium / SteamOS / SDL) directly without ALSA's `type mmap_emul`
     * (whose pcm_mmap_emul.c fails to advance appl_ptr on snd_pcm_writei, causing avail_update
     * to grow past buffer_size and trigger tight error loops in Chromium alsa_output.cc). */
    static const unsigned int access_list[] = {
        SND_PCM_ACCESS_MMAP_INTERLEAVED,
        SND_PCM_ACCESS_RW_INTERLEAVED,
    };
    static const unsigned int format_list[] = {
        SND_PCM_FORMAT_S16_LE,
    };
    int err;

    err = p_ioplug_set_param_list(&lp->io, SND_PCM_IOPLUG_HW_ACCESS, 2, access_list);
    if (err < 0) return err;
    err = p_ioplug_set_param_list(&lp->io, SND_PCM_IOPLUG_HW_FORMAT, 1, format_list);
    if (err < 0) return err;

    if (lp->backend == BACKEND_SOCKET) {
        err = p_ioplug_set_param_minmax(&lp->io, SND_PCM_IOPLUG_HW_CHANNELS, 1, 8);
        if (err < 0) return err;
        err = p_ioplug_set_param_minmax(&lp->io, SND_PCM_IOPLUG_HW_RATE, 8000, 192000);
        if (err < 0) return err;
    } else {
        unsigned int rate = lp->device_rate ? lp->device_rate : 48000u;
        err = p_ioplug_set_param_minmax(&lp->io, SND_PCM_IOPLUG_HW_CHANNELS, 2, 2);
        if (err < 0) return err;
        err = p_ioplug_set_param_minmax(&lp->io, SND_PCM_IOPLUG_HW_RATE, rate, rate);
        if (err < 0) return err;
    }

    err = p_ioplug_set_param_minmax(&lp->io, SND_PCM_IOPLUG_HW_PERIOD_BYTES, 128, 131072);
    if (err < 0) return err;
    err = p_ioplug_set_param_minmax(&lp->io, SND_PCM_IOPLUG_HW_PERIODS, 2, 64);
    if (err < 0) return err;
    err = p_ioplug_set_param_minmax(&lp->io, SND_PCM_IOPLUG_HW_BUFFER_BYTES, 512, 524288);
    return err;
}

SND_PCM_PLUGIN_DEFINE_FUNC(lunet) {
    (void)root;
    (void)conf;
    if (stream != SND_PCM_STREAM_PLAYBACK) {
        return -EINVAL;
    }
    int err = ensure_alsa_syms();
    if (err < 0) {
        fprintf(stderr, "lunet-alsa-ioplug: open failed: could not resolve libasound ioplug symbols (err=%d)\n", err);
        return err;
    }

    lunet_pcm_t *lp = (lunet_pcm_t *)calloc(1, sizeof(*lp));
    if (!lp) {
        return -ENOMEM;
    }
    lp->sock_fd = -1;
    lp->timer_fd = -1;
    lp->device_rate = 48000u;

    const char *rate_env = getenv("LUNET_AUDIO_RATE");
    if (rate_env && rate_env[0] != '\0') {
        unsigned long parsed = strtoul(rate_env, NULL, 10);
        if (parsed >= 8000ul && parsed <= 192000ul) {
            lp->device_rate = (unsigned int)parsed;
        }
    }

    const char *sock_env = getenv("LUNET_AUDIO_SOCK");
    const char *ring_env = getenv("LUNET_AUDIO_RING");
    int sock_probe_err = 0;
    int ring_attach_err = 0;

    if (sock_env && sock_env[0] != '\0' && strlen(sock_env) < sizeof(lp->sock_path)) {
        strncpy(lp->sock_path, sock_env, sizeof(lp->sock_path) - 1);
        /* Verify socket is connectable up-front; fall back cleanly to ring if unavailable. */
        int probe = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
        if (probe >= 0) {
            struct sockaddr_un addr;
            memset(&addr, 0, sizeof(addr));
            addr.sun_family = AF_UNIX;
            memcpy(addr.sun_path, lp->sock_path, sizeof(addr.sun_path));
            addr.sun_path[sizeof(addr.sun_path) - 1] = '\0';
            if (connect(probe, (struct sockaddr *)&addr, sizeof(addr)) == 0) {
                lp->backend = BACKEND_SOCKET;
            } else {
                sock_probe_err = errno;
            }
            close(probe);
        } else {
            sock_probe_err = errno;
        }
    }

    if (lp->backend == BACKEND_NONE && ring_env && ring_env[0] != '\0') {
        ring_attach_err = ring_attach(lp, ring_env);
        if (ring_attach_err == 0) {
            lp->backend = BACKEND_RING;
        }
    }

    if (lp->backend == BACKEND_NONE) {
        fprintf(stderr,
                "lunet-alsa-ioplug: open failed: no audio backend (sock=%s err=%d, ring=%s err=%d)\n",
                sock_env ? sock_env : "(unset)", sock_probe_err,
                ring_env ? ring_env : "(unset)", ring_attach_err);
        free(lp);
        return -ENOENT;
    }

    lp->timer_fd = timerfd_create(CLOCK_MONOTONIC, TFD_NONBLOCK | TFD_CLOEXEC);
    if (lp->timer_fd < 0) {
        err = -errno;
        fprintf(stderr, "lunet-alsa-ioplug: open failed: timerfd_create err=%d\n", err);
        ring_detach(lp);
        free(lp);
        return err;
    }

    lp->io.version = SND_PCM_IOPLUG_VERSION;
    lp->io.name = "Lunet Direct Audio";
    lp->io.flags = SND_PCM_IOPLUG_FLAG_MONOTONIC;
    lp->io.mmap_rw = 1;
    lp->io.poll_fd = lp->timer_fd;
    lp->io.poll_events = POLLIN;
    lp->io.callback = &lunet_callback;
    lp->io.private_data = lp;

    err = p_ioplug_create(&lp->io, name, stream, mode);
    if (err < 0) {
        fprintf(stderr, "lunet-alsa-ioplug: open failed: snd_pcm_ioplug_create err=%d\n", err);
        close(lp->timer_fd);
        ring_detach(lp);
        free(lp);
        return err;
    }

    err = set_hw_constraints(lp);
    if (err < 0) {
        fprintf(stderr, "lunet-alsa-ioplug: open failed: set_hw_constraints err=%d\n", err);
        p_ioplug_delete(&lp->io);
        return err;
    }

    *pcmp = lp->io.pcm;
    return 0;
}

SND_PCM_PLUGIN_SYMBOL(lunet);
