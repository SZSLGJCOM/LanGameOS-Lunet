/*
 * End-to-end test for libasound_module_pcm_lunet.so loaded by real libasound.so.2.
 * Verifies:
 *   1. Path A: LNAM v1 handshake + exact PCM frames over Unix socket (`LUNET_AUDIO_SOCK`).
 *   2. Path B: Direct LNRG v1 shared-memory ring (`LUNET_AUDIO_RING`) including wrap-around
 *      and futex waiter wakeup.
 */

#define _GNU_SOURCE

#include <alsa/asoundlib.h>
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/futex.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <sys/un.h>
#include <unistd.h>

#define LNRG_WAITERS_OFFSET 16u
#define LNRG_HEAD_OFFSET 64u
#define LNRG_TAIL_OFFSET 128u
#define LNRG_DATA_OFFSET 192u

static void write_conf(const char *conf_path, const char *plugin_dir) {
    FILE *f = fopen(conf_path, "w");
    assert(f != NULL);
    fprintf(f,
        "pcm.lunet_ring {\n"
        "    type lunet\n"
        "}\n"
        "pcm.!default {\n"
        "    type plug\n"
        "    slave {\n"
        "        pcm \"lunet_ring\"\n"
        "        format S16_LE\n"
        "        rate 48000\n"
        "        channels 2\n"
        "    }\n"
        "}\n");
    fclose(f);
    assert(setenv("ALSA_CONFIG_PATH", conf_path, 1) == 0);
    assert(setenv("ALSA_PLUGIN_DIR", plugin_dir, 1) == 0);
}

typedef struct {
    int listen_fd;
    uint8_t header[12];
    int16_t received[4096];
    size_t received_samples;
} sock_srv_t;

static void *sock_server_thread(void *arg) {
    sock_srv_t *s = (sock_srv_t *)arg;
    /* First connection is the plugin open() probe; second is the real stream in prepare(). */
    for (int iter = 0; iter < 4; iter++) {
        int cfd = accept(s->listen_fd, NULL, NULL);
        if (cfd < 0) break;
        size_t got = 0;
        while (got < sizeof(s->header)) {
            ssize_t n = recv(cfd, s->header + got, sizeof(s->header) - got, 0);
            if (n <= 0) break;
            got += (size_t)n;
        }
        if (got == sizeof(s->header)) {
            uint8_t *dst = (uint8_t *)s->received;
            size_t cap = sizeof(s->received);
            size_t total = 0;
            while (total < cap) {
                ssize_t n = recv(cfd, dst + total, cap - total, 0);
                if (n <= 0) break;
                total += (size_t)n;
            }
            s->received_samples = total / sizeof(int16_t);
            close(cfd);
            break;
        }
        close(cfd);
    }
    return NULL;
}

static void test_socket_mixer_path(const char *tmpdir, const char *plugin_dir) {
    char sock_path[128];
    char conf_path[256];
    snprintf(sock_path, sizeof(sock_path), "%s/audio.sock", tmpdir);
    snprintf(conf_path, sizeof(conf_path), "%s/alsa.conf", tmpdir);
    unlink(sock_path);

    int lfd = socket(AF_UNIX, SOCK_STREAM, 0);
    assert(lfd >= 0);
    struct sockaddr_un addr;
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    assert(strlen(sock_path) < sizeof(addr.sun_path));
    memcpy(addr.sun_path, sock_path, strlen(sock_path) + 1);
    assert(bind(lfd, (struct sockaddr *)&addr, sizeof(addr)) == 0);
    assert(listen(lfd, 8) == 0);

    sock_srv_t srv;
    memset(&srv, 0, sizeof(srv));
    srv.listen_fd = lfd;
    pthread_t th;
    assert(pthread_create(&th, NULL, sock_server_thread, &srv) == 0);

    write_conf(conf_path, plugin_dir);
    assert(setenv("LUNET_AUDIO_SOCK", sock_path, 1) == 0);
    unsetenv("LUNET_AUDIO_RING");

    snd_pcm_t *pcm = NULL;
    int err = snd_pcm_open(&pcm, "default", SND_PCM_STREAM_PLAYBACK, 0);
    assert(err == 0 && pcm != NULL);
    err = snd_pcm_set_params(pcm, SND_PCM_FORMAT_S16_LE, SND_PCM_ACCESS_RW_INTERLEAVED,
                             2, 48000, 0, 40000);
    assert(err == 0);

    int16_t frames[1024 * 2];
    for (int i = 0; i < 1024; i++) {
        frames[i * 2] = (int16_t)(i - 512);
        frames[i * 2 + 1] = (int16_t)(1000 - i);
    }
    snd_pcm_sframes_t written = snd_pcm_writei(pcm, frames, 1024);
    assert(written == 1024);
    snd_pcm_close(pcm);

    pthread_join(th, NULL);
    close(lfd);

    assert(memcmp(srv.header, "LNAM", 4) == 0);
    assert(srv.header[4] == 1);
    assert(srv.header[5] == 2);
    uint32_t rate = (uint32_t)srv.header[8] | ((uint32_t)srv.header[9] << 8) |
                    ((uint32_t)srv.header[10] << 16) | ((uint32_t)srv.header[11] << 24);
    assert(rate == 48000u);
    if (srv.received_samples != 1024 * 2) {
        fprintf(stderr, "FAIL test_socket_mixer_path: received_samples=%zu expected=%d\n",
                srv.received_samples, 1024 * 2);
    }
    assert(srv.received_samples == 1024 * 2);
    assert(memcmp(srv.received, frames, sizeof(frames)) == 0);
    printf("PASS test_socket_mixer_path\n");
}

typedef struct {
    uint8_t *base;
    int woke;
} futex_waiter_t;

static void *ring_waiter_thread(void *arg) {
    futex_waiter_t *w = (futex_waiter_t *)arg;
    _Atomic uint32_t *waiters = (_Atomic uint32_t *)(w->base + LNRG_WAITERS_OFFSET);
    _Atomic uint64_t *head = (_Atomic uint64_t *)(w->base + LNRG_HEAD_OFFSET);
    uint32_t *wake_word = (uint32_t *)(w->base + LNRG_HEAD_OFFSET);

    uint32_t cur = (uint32_t)atomic_load_explicit(head, memory_order_acquire);
    atomic_store_explicit(waiters, 1, memory_order_relaxed);
    atomic_thread_fence(memory_order_seq_cst);
    if ((uint32_t)atomic_load_explicit(head, memory_order_acquire) == cur) {
        struct timespec ts = { .tv_sec = 2, .tv_nsec = 0 };
        (void)syscall(SYS_futex, wake_word, FUTEX_WAIT, cur, &ts, NULL, 0);
    }
    atomic_store_explicit(waiters, 0, memory_order_relaxed);
    if (atomic_load_explicit(head, memory_order_acquire) > cur) {
        w->woke = 1;
    }
    return NULL;
}

static void test_direct_ring_path(const char *tmpdir, const char *plugin_dir) {
    char ring_path[256];
    char conf_path[256];
    snprintf(ring_path, sizeof(ring_path), "%s/audio.ring", tmpdir);
    snprintf(conf_path, sizeof(conf_path), "%s/alsa-ring.conf", tmpdir);

    const size_t cap = 4096; /* Small ring to force wrap-around */
    const size_t map_len = LNRG_DATA_OFFSET + cap;
    int fd = open(ring_path, O_RDWR | O_CREAT | O_TRUNC, 0600);
    assert(fd >= 0);
    assert(ftruncate(fd, (off_t)map_len) == 0);
    uint8_t *base = (uint8_t *)mmap(NULL, map_len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    assert(base != MAP_FAILED);
    close(fd);

    memset(base, 0, map_len);
    memcpy(base, "LNRG", 4);
    uint32_t ver = 1;
    uint64_t cap64 = cap;
    memcpy(base + 4, &ver, 4);
    memcpy(base + 8, &cap64, 8);
    /* Start near the end of the ring so the write wraps across the boundary. */
    uint64_t initial_pos = cap - 256;
    atomic_store_explicit((_Atomic uint64_t *)(base + LNRG_HEAD_OFFSET), initial_pos, memory_order_relaxed);
    atomic_store_explicit((_Atomic uint64_t *)(base + LNRG_TAIL_OFFSET), initial_pos, memory_order_relaxed);

    futex_waiter_t waiter = { .base = base, .woke = 0 };
    pthread_t wth;
    assert(pthread_create(&wth, NULL, ring_waiter_thread, &waiter) == 0);
    usleep(20000);

    write_conf(conf_path, plugin_dir);
    unsetenv("LUNET_AUDIO_SOCK");
    assert(setenv("LUNET_AUDIO_RING", ring_path, 1) == 0);
    assert(setenv("LUNET_AUDIO_RATE", "48000", 1) == 0);

    snd_pcm_t *pcm = NULL;
    assert(snd_pcm_open(&pcm, "default", SND_PCM_STREAM_PLAYBACK, 0) == 0);
    assert(snd_pcm_set_params(pcm, SND_PCM_FORMAT_S16_LE, SND_PCM_ACCESS_RW_INTERLEAVED,
                              2, 48000, 0, 20000) == 0);

    int16_t frames[256 * 2]; /* 1024 bytes -> crosses 256 bytes remaining at end of 4096 ring */
    for (int i = 0; i < 256; i++) {
        frames[i * 2] = (int16_t)(i * 7 - 900);
        frames[i * 2 + 1] = (int16_t)(900 - i * 5);
    }
    assert(snd_pcm_writei(pcm, frames, 256) == 256);
    snd_pcm_close(pcm);

    pthread_join(wth, NULL);
    assert(waiter.woke == 1);

    uint64_t head = atomic_load_explicit((_Atomic uint64_t *)(base + LNRG_HEAD_OFFSET), memory_order_acquire);
    assert(head == initial_pos + sizeof(frames));

    uint8_t out[sizeof(frames)];
    uint8_t *data = base + LNRG_DATA_OFFSET;
    memcpy(out, data + (cap - 256), 256);
    memcpy(out + 256, data, sizeof(frames) - 256);
    assert(memcmp(out, frames, sizeof(frames)) == 0);

    munmap(base, map_len);
    printf("PASS test_direct_ring_path\n");
}

static void test_mmap_wasapi_path(const char *tmpdir, const char *plugin_dir) {
    char ring_path[256];
    char conf_path[256];
    snprintf(ring_path, sizeof(ring_path), "%s/audio-mmap.ring", tmpdir);
    snprintf(conf_path, sizeof(conf_path), "%s/alsa-mmap.conf", tmpdir);

    const size_t cap = 65536;
    const size_t map_len = LNRG_DATA_OFFSET + cap;
    int fd = open(ring_path, O_RDWR | O_CREAT | O_TRUNC, 0600);
    assert(fd >= 0);
    assert(ftruncate(fd, (off_t)map_len) == 0);
    uint8_t *base = (uint8_t *)mmap(NULL, map_len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    assert(base != MAP_FAILED);
    close(fd);

    memset(base, 0, map_len);
    memcpy(base, "LNRG", 4);
    uint32_t ver = 1;
    uint64_t cap64 = cap;
    memcpy(base + 4, &ver, 4);
    memcpy(base + 8, &cap64, 8);

    write_conf(conf_path, plugin_dir);
    unsetenv("LUNET_AUDIO_SOCK");
    assert(setenv("LUNET_AUDIO_RING", ring_path, 1) == 0);
    assert(setenv("LUNET_AUDIO_RATE", "48000", 1) == 0);

    /* Negotiate MMAP_INTERLEAVED with WASAPI-like 10 ms period (480 frames @ 48 kHz) */
    snd_pcm_t *pcm = NULL;
    assert(snd_pcm_open(&pcm, "default", SND_PCM_STREAM_PLAYBACK, 0) == 0);
    snd_pcm_hw_params_t *hw = NULL;
    snd_pcm_hw_params_alloca(&hw);
    assert(snd_pcm_hw_params_any(pcm, hw) >= 0);
    assert(snd_pcm_hw_params_set_access(pcm, hw, SND_PCM_ACCESS_MMAP_INTERLEAVED) == 0);
    assert(snd_pcm_hw_params_set_format(pcm, hw, SND_PCM_FORMAT_S16_LE) == 0);
    unsigned int rate = 48000;
    assert(snd_pcm_hw_params_set_rate_near(pcm, hw, &rate, 0) == 0 && rate == 48000);
    assert(snd_pcm_hw_params_set_channels(pcm, hw, 2) == 0);
    unsigned int period_us = 10000; /* 10 ms WASAPI default */
    assert(snd_pcm_hw_params_set_period_time_near(pcm, hw, &period_us, 0) == 0);
    unsigned int periods = 4;
    assert(snd_pcm_hw_params_set_periods_near(pcm, hw, &periods, 0) == 0);
    assert(snd_pcm_hw_params(pcm, hw) == 0);
    assert(snd_pcm_prepare(pcm) == 0);

    int16_t frames[480 * 2];
    for (int i = 0; i < 480; i++) {
        frames[i * 2] = (int16_t)(i * 11 - 2000);
        frames[i * 2 + 1] = (int16_t)(2000 - i * 9);
    }
    snd_pcm_sframes_t written = snd_pcm_mmap_writei(pcm, frames, 480);
    assert(written == 480);
    snd_pcm_close(pcm);

    uint64_t head = atomic_load_explicit((_Atomic uint64_t *)(base + LNRG_HEAD_OFFSET), memory_order_acquire);
    assert(head == sizeof(frames));
    assert(memcmp(base + LNRG_DATA_OFFSET, frames, sizeof(frames)) == 0);

    munmap(base, map_len);
    printf("PASS test_mmap_wasapi_path\n");
}

static void test_chromium_rw_avail_bounds(const char *tmpdir, const char *plugin_dir) {
    char ring_path[256];
    char conf_path[256];
    snprintf(ring_path, sizeof(ring_path), "%s/audio-chromium.ring", tmpdir);
    snprintf(conf_path, sizeof(conf_path), "%s/alsa-chromium.conf", tmpdir);

    const size_t cap = 131072;
    const size_t map_len = LNRG_DATA_OFFSET + cap;
    int fd = open(ring_path, O_RDWR | O_CREAT | O_TRUNC, 0600);
    assert(fd >= 0 && ftruncate(fd, (off_t)map_len) == 0);
    uint8_t *base = (uint8_t *)mmap(NULL, map_len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    assert(base != MAP_FAILED);
    close(fd);

    memset(base, 0, map_len);
    memcpy(base, "LNRG", 4);
    uint32_t ver = 1;
    uint64_t cap64 = cap;
    memcpy(base + 4, &ver, 4);
    memcpy(base + 8, &cap64, 8);

    write_conf(conf_path, plugin_dir);
    unsetenv("LUNET_AUDIO_SOCK");
    assert(setenv("LUNET_AUDIO_RING", ring_path, 1) == 0);
    assert(setenv("LUNET_AUDIO_RATE", "48000", 1) == 0);

    /* Mimic Chromium media/audio/alsa/alsa_output.cc: NONBLOCK, RW_INTERLEAVED, bs=2048,
     * stop_threshold=boundary, repeated snd_pcm_avail_update() across active + idle periods. */
    snd_pcm_t *pcm = NULL;
    assert(snd_pcm_open(&pcm, "default", SND_PCM_STREAM_PLAYBACK, SND_PCM_NONBLOCK) == 0);
    snd_pcm_hw_params_t *hw = NULL;
    snd_pcm_hw_params_alloca(&hw);
    assert(snd_pcm_hw_params_any(pcm, hw) >= 0);
    assert(snd_pcm_hw_params_set_access(pcm, hw, SND_PCM_ACCESS_RW_INTERLEAVED) == 0);
    assert(snd_pcm_hw_params_set_format(pcm, hw, SND_PCM_FORMAT_S16_LE) == 0);
    assert(snd_pcm_hw_params_set_channels(pcm, hw, 2) == 0);
    unsigned int rate = 48000;
    assert(snd_pcm_hw_params_set_rate_near(pcm, hw, &rate, 0) == 0);
    snd_pcm_uframes_t bs = 2048, ps = 512;
    assert(snd_pcm_hw_params_set_buffer_size_near(pcm, hw, &bs) == 0);
    assert(snd_pcm_hw_params_set_period_size_near(pcm, hw, &ps, 0) == 0);
    assert(snd_pcm_hw_params(pcm, hw) == 0);

    snd_pcm_sw_params_t *sw = NULL;
    snd_pcm_sw_params_alloca(&sw);
    assert(snd_pcm_sw_params_current(pcm, sw) == 0);
    snd_pcm_uframes_t boundary = 0;
    assert(snd_pcm_sw_params_get_boundary(sw, &boundary) == 0);
    assert(snd_pcm_sw_params_set_start_threshold(pcm, sw, 1) == 0);
    assert(snd_pcm_sw_params_set_stop_threshold(pcm, sw, boundary) == 0);
    assert(snd_pcm_sw_params(pcm, sw) == 0);

    int16_t frames[2048 * 2];
    for (int i = 0; i < 2048; i++) {
        frames[i * 2] = (int16_t)(i - 1024);
        frames[i * 2 + 1] = (int16_t)(1024 - i);
    }

    size_t total_written_frames = 0;
    for (int i = 0; i < 8; i++) {
        snd_pcm_sframes_t av1 = snd_pcm_avail_update(pcm);
        assert(av1 >= 0 && av1 <= (snd_pcm_sframes_t)bs);
        snd_pcm_uframes_t want = (i == 0) ? bs : 512;
        if (want > (snd_pcm_uframes_t)av1) want = (snd_pcm_uframes_t)av1;
        if (want > 0) {
            snd_pcm_sframes_t wr = snd_pcm_writei(pcm, frames, want);
            assert(wr == (snd_pcm_sframes_t)want);
            total_written_frames += (size_t)wr;
        }
        snd_pcm_sframes_t av2 = snd_pcm_avail_update(pcm);
        assert(av2 >= 0 && av2 <= (snd_pcm_sframes_t)bs);
        usleep(i == 0 ? 50000 : 15000);
    }
    for (int i = 0; i < 5; i++) {
        usleep(20000);
        snd_pcm_sframes_t av = snd_pcm_avail_update(pcm);
        assert(av >= 0 && av <= (snd_pcm_sframes_t)bs);
    }
    snd_pcm_close(pcm);

    uint64_t head = atomic_load_explicit((_Atomic uint64_t *)(base + LNRG_HEAD_OFFSET), memory_order_acquire);
    assert(head == total_written_frames * 4u);
    assert(memcmp(base + LNRG_DATA_OFFSET, frames, 512 * 4u) == 0);

    munmap(base, map_len);
    printf("PASS test_chromium_rw_avail_bounds\n");
}

int main(int argc, char **argv) {
    assert(argc >= 2);
    const char *plugin_dir = argv[1];
    char tmpl[] = "/tmp/lunet-alsa-test-XXXXXX";
    char *tmpdir = mkdtemp(tmpl);
    assert(tmpdir != NULL);

    test_socket_mixer_path(tmpdir, plugin_dir);
    test_direct_ring_path(tmpdir, plugin_dir);
    test_mmap_wasapi_path(tmpdir, plugin_dir);
    test_chromium_rw_avail_bounds(tmpdir, plugin_dir);

    printf("ALL LUNET ALSA IOPLUG TESTS PASSED\n");
    return 0;
}
