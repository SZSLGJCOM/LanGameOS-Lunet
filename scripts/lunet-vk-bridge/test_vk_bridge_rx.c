/* SPDX-License-Identifier: MIT
 *
 * Host unit tests for lunet-vk-bridge buffered RX framing (`VkbRxBuf`)
 * and multi-threaded lock-free generation-tagged HandleTable semantics.
 */
#define _GNU_SOURCE
#include <assert.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#include "vk_bridge_proto.h"

/* ---- Test 1: VkbRxBuf coalesced small packets + huge (>64 KiB) payload ---- */
static void test_rx_buf_coalesced_and_large(void) {
    int sv[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    vkb_tune_socket(sv[0]);
    vkb_tune_socket(sv[1]);

    /* Send 100 small pipelined NO_REPLY packets back-to-back before reading any */
    for (uint32_t i = 0; i < 100u; i++) {
        uint8_t body[128];
        memset(body, (int)(i & 0xFFu), sizeof(body));
        VkBridgeReqHdr hdr = {
            .magic = VK_BRIDGE_MAGIC,
            .opcode = OP_QUEUE_SUBMIT,
            .payload_len = sizeof(body),
            .flags = VK_BRIDGE_FLAG_NO_REPLY,
        };
        assert(vkb_send_all(sv[0], &hdr, sizeof(hdr), body, sizeof(body), NULL, 0) == 0);
    }

    /* Send one large (>64 KiB) payload to exercise fallback_buf path */
    size_t big_len = 192u * 1024u + 17u;
    uint8_t *big = (uint8_t *)malloc(big_len);
    assert(big != NULL);
    for (size_t i = 0; i < big_len; i++) big[i] = (uint8_t)((i * 31u + 7u) & 0xFFu);
    VkBridgeReqHdr big_hdr = {
        .magic = VK_BRIDGE_MAGIC,
        .opcode = OP_CREATE_SHADER_MODULE,
        .payload_len = (uint32_t)big_len,
        .flags = 0u,
    };

    /* Spawn writer for big packet so socket buffer never deadlocks */
    pid_t pid = fork();
    assert(pid >= 0);
    if (pid == 0) {
        close(sv[1]);
        assert(vkb_send_all(sv[0], &big_hdr, sizeof(big_hdr), big, big_len, NULL, 0) == 0);
        /* Followed by one tiny trailing packet */
        uint32_t magic_tail = 0xDEADBEEFu;
        VkBridgeReqHdr tail_hdr = {
            .magic = VK_BRIDGE_MAGIC,
            .opcode = OP_PING,
            .payload_len = sizeof(magic_tail),
            .flags = 0u,
        };
        assert(vkb_send_all(sv[0], &tail_hdr, sizeof(tail_hdr), &magic_tail, sizeof(magic_tail), NULL, 0) == 0);
        close(sv[0]);
        _exit(0);
    }
    close(sv[0]);

    VkbRxBuf rx;
    assert(vkb_rx_init(&rx, VKB_RX_BUF_SIZE));
    uint8_t *fallback = NULL;
    size_t fallback_cap = 0u;

    for (uint32_t i = 0; i < 100u; i++) {
        VkBridgeReqHdr hdr;
        assert(vkb_rx_read_exact(sv[1], &rx, &hdr, sizeof(hdr)) == 0);
        assert(hdr.magic == VK_BRIDGE_MAGIC);
        assert(hdr.opcode == OP_QUEUE_SUBMIT);
        assert(hdr.payload_len == 128u);
        assert(hdr.flags == VK_BRIDGE_FLAG_NO_REPLY);
        const uint8_t *ptr = NULL;
        assert(vkb_rx_read_payload(sv[1], &rx, hdr.payload_len, &fallback, &fallback_cap, &ptr) == 0);
        assert(ptr != NULL);
        for (size_t k = 0; k < 128u; k++) assert(ptr[k] == (uint8_t)(i & 0xFFu));
    }

    VkBridgeReqHdr hdr2;
    assert(vkb_rx_read_exact(sv[1], &rx, &hdr2, sizeof(hdr2)) == 0);
    assert(hdr2.magic == VK_BRIDGE_MAGIC && hdr2.opcode == OP_CREATE_SHADER_MODULE);
    assert(hdr2.payload_len == (uint32_t)big_len);
    const uint8_t *big_ptr = NULL;
    assert(vkb_rx_read_payload(sv[1], &rx, hdr2.payload_len, &fallback, &fallback_cap, &big_ptr) == 0);
    assert(big_ptr != NULL);
    assert(memcmp(big_ptr, big, big_len) == 0);

    VkBridgeReqHdr hdr3;
    assert(vkb_rx_read_exact(sv[1], &rx, &hdr3, sizeof(hdr3)) == 0);
    assert(hdr3.opcode == OP_PING && hdr3.payload_len == 4u);
    const uint8_t *tail_ptr = NULL;
    assert(vkb_rx_read_payload(sv[1], &rx, hdr3.payload_len, &fallback, &fallback_cap, &tail_ptr) == 0);
    uint32_t got_tail = 0;
    memcpy(&got_tail, tail_ptr, 4u);
    assert(got_tail == 0xDEADBEEFu);

    free(fallback);
    free(big);
    vkb_rx_free(&rx);
    close(sv[1]);
}

/* ---- Test 2: Lock-free odd/even HandleTable concurrent stress ---- */
typedef struct {
    _Atomic uint32_t gen;
    _Atomic uint32_t type;
    _Atomic uint64_t vk_handle;
    _Atomic(void *)  aux;
    uint32_t         next_free;
} TestSlot;

#define T_CHUNK_BITS 6u
#define T_CHUNK_SIZE (1u << T_CHUNK_BITS)
#define T_MAX_CHUNKS 64u

typedef struct {
    pthread_mutex_t    write_lock;
    _Atomic(TestSlot *) chunks[T_MAX_CHUNKS];
    _Atomic uint32_t   n_chunks;
    uint32_t           next_unused;
    uint32_t           free_head;
} TestHT;

static uint64_t tht_alloc(TestHT *t, uint32_t type, uint64_t vk, void *aux) {
    pthread_mutex_lock(&t->write_lock);
    uint32_t idx;
    if (t->free_head != 0u) {
        idx = t->free_head;
        TestSlot *s = &atomic_load_explicit(&t->chunks[idx >> T_CHUNK_BITS], memory_order_relaxed)[idx & (T_CHUNK_SIZE - 1u)];
        t->free_head = s->next_free;
    } else {
        idx = t->next_unused++;
        uint32_t cidx = idx >> T_CHUNK_BITS;
        uint32_t nc = atomic_load_explicit(&t->n_chunks, memory_order_relaxed);
        while (nc <= cidx) {
            TestSlot *fresh = (TestSlot *)calloc(T_CHUNK_SIZE, sizeof(TestSlot));
            assert(fresh != NULL);
            atomic_store_explicit(&t->chunks[nc], fresh, memory_order_release);
            nc++;
            atomic_store_explicit(&t->n_chunks, nc, memory_order_release);
        }
    }
    TestSlot *s = &atomic_load_explicit(&t->chunks[idx >> T_CHUNK_BITS], memory_order_relaxed)[idx & (T_CHUNK_SIZE - 1u)];
    uint32_t cur = atomic_load_explicit(&s->gen, memory_order_relaxed);
    uint32_t ng = (cur + 1u) | 1u;
    atomic_store_explicit(&s->type, type, memory_order_relaxed);
    atomic_store_explicit(&s->vk_handle, vk, memory_order_relaxed);
    atomic_store_explicit(&s->aux, aux, memory_order_relaxed);
    s->next_free = 0u;
    atomic_store_explicit(&s->gen, ng, memory_order_release);
    pthread_mutex_unlock(&t->write_lock);
    return ((uint64_t)ng << 32) | (uint64_t)idx;
}

static bool tht_get(TestHT *t, uint64_t id, uint32_t expect_type, uint64_t *out_vk) {
    if (id == 0u) return false;
    uint32_t idx = (uint32_t)(id & 0xFFFFFFFFu);
    uint32_t gen = (uint32_t)(id >> 32);
    if (idx == 0u || (gen & 1u) == 0u) return false;
    uint32_t cidx = idx >> T_CHUNK_BITS;
    if (cidx >= atomic_load_explicit(&t->n_chunks, memory_order_acquire)) return false;
    TestSlot *chunk = atomic_load_explicit(&t->chunks[cidx], memory_order_acquire);
    if (!chunk) return false;
    TestSlot *s = &chunk[idx & (T_CHUNK_SIZE - 1u)];
    if (atomic_load_explicit(&s->gen, memory_order_acquire) != gen) return false;
    uint32_t ty = atomic_load_explicit(&s->type, memory_order_relaxed);
    uint64_t vk = atomic_load_explicit(&s->vk_handle, memory_order_relaxed);
    atomic_thread_fence(memory_order_acquire);
    if (atomic_load_explicit(&s->gen, memory_order_relaxed) != gen || ty != expect_type) return false;
    if (out_vk) *out_vk = vk;
    return true;
}

static bool tht_remove(TestHT *t, uint64_t id, uint32_t expect_type) {
    uint32_t idx = (uint32_t)(id & 0xFFFFFFFFu);
    uint32_t gen = (uint32_t)(id >> 32);
    pthread_mutex_lock(&t->write_lock);
    TestSlot *s = &atomic_load_explicit(&t->chunks[idx >> T_CHUNK_BITS], memory_order_relaxed)[idx & (T_CHUNK_SIZE - 1u)];
    if (atomic_load_explicit(&s->gen, memory_order_relaxed) != gen ||
        atomic_load_explicit(&s->type, memory_order_relaxed) != expect_type) {
        pthread_mutex_unlock(&t->write_lock);
        return false;
    }
    atomic_store_explicit(&s->gen, (gen + 1u) & ~1u, memory_order_release);
    atomic_store_explicit(&s->type, 0u, memory_order_relaxed);
    atomic_store_explicit(&s->vk_handle, 0ull, memory_order_relaxed);
    s->next_free = t->free_head;
    t->free_head = idx;
    pthread_mutex_unlock(&t->write_lock);
    return true;
}

typedef struct {
    TestHT *ht;
    _Atomic uint64_t *stable_ids;
    _Atomic uint64_t *churn_ids;
    _Atomic bool stop;
} StressCtx;

static void *reader_thread(void *arg) {
    StressCtx *ctx = (StressCtx *)arg;
    while (!atomic_load_explicit(&ctx->stop, memory_order_relaxed)) {
        for (uint32_t i = 0; i < 64u; i++) {
            uint64_t sid = atomic_load_explicit(&ctx->stable_ids[i], memory_order_acquire);
            uint64_t vk = 0;
            assert(tht_get(ctx->ht, sid, 7u, &vk));
            assert(vk == 0x10000ull + i);
            uint64_t cid = atomic_load_explicit(&ctx->churn_ids[i], memory_order_acquire);
            if (cid != 0ull && tht_get(ctx->ht, cid, 9u, &vk)) {
                /* Must never observe torn/mismatched vk value */
                assert((vk & 0xFFFFFFFF00000000ull) == 0xCAFE000000000000ull);
            }
        }
    }
    return NULL;
}

static void test_lockfree_handle_table_stress(void) {
    TestHT ht;
    memset(&ht, 0, sizeof(ht));
    pthread_mutex_init(&ht.write_lock, NULL);
    ht.next_unused = 1u;

    _Atomic uint64_t stable_ids[64];
    _Atomic uint64_t churn_ids[64];
    for (uint32_t i = 0; i < 64u; i++) {
        atomic_init(&stable_ids[i], tht_alloc(&ht, 7u, 0x10000ull + i, NULL));
        atomic_init(&churn_ids[i], 0ull);
    }

    StressCtx ctx = { .ht = &ht, .stable_ids = stable_ids, .churn_ids = churn_ids, .stop = false };
    pthread_t readers[4];
    for (int r = 0; r < 4; r++) assert(pthread_create(&readers[r], NULL, reader_thread, &ctx) == 0);

    for (uint32_t iter = 0; iter < 5000u; iter++) {
        uint32_t slot = iter & 63u;
        uint64_t old = atomic_load_explicit(&churn_ids[slot], memory_order_relaxed);
        if (old != 0ull) {
            assert(tht_remove(&ht, old, 9u));
            assert(!tht_get(&ht, old, 9u, NULL));
        }
        uint64_t nid = tht_alloc(&ht, 9u, 0xCAFE000000000000ull | iter, NULL);
        atomic_store_explicit(&churn_ids[slot], nid, memory_order_release);
    }

    atomic_store_explicit(&ctx.stop, true, memory_order_release);
    for (int r = 0; r < 4; r++) pthread_join(readers[r], NULL);

    uint32_t nc = atomic_load_explicit(&ht.n_chunks, memory_order_relaxed);
    for (uint32_t c = 0; c < nc; c++) free(atomic_load_explicit(&ht.chunks[c], memory_order_relaxed));
    pthread_mutex_destroy(&ht.write_lock);
}

/* ---- Test 3: VkbTxBuf coalescing + flush_now + oversized iov3 framing ---- */
static void test_tx_buf_coalescing_and_flush(void) {
    int sv[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    vkb_tune_socket(sv[0]);
    vkb_tune_socket(sv[1]);

    pid_t pid = fork();
    assert(pid >= 0);
    if (pid == 0) {
        close(sv[1]);
        VkbTxBuf tx;
        assert(vkb_tx_init(&tx, VKB_TX_BUF_SIZE));

        /* Enqueue 64 small NO_REPLY packets (buffered, zero immediate flushes until high-water) */
        for (uint32_t i = 0; i < 64u; i++) {
            uint8_t body[96];
            memset(body, (int)(0xA0u + (i & 0x3Fu)), sizeof(body));
            VkBridgeReqHdr hdr = {
                .magic = VK_BRIDGE_MAGIC,
                .opcode = OP_RESET_FENCES,
                .payload_len = sizeof(body),
                .flags = VK_BRIDGE_FLAG_NO_REPLY,
            };
            assert(vkb_tx_enqueue(sv[0], &tx, &hdr, body, sizeof(body), false) == 0);
        }
        assert(tx.len > 0u);

        /* Enqueue an oversized (>64 KiB) submit with flush_now=true: exercises iov3 combined send */
        size_t big_len = 80u * 1024u + 13u;
        uint8_t *big = (uint8_t *)malloc(big_len);
        assert(big != NULL);
        for (size_t i = 0; i < big_len; i++) big[i] = (uint8_t)((i * 17u + 3u) & 0xFFu);
        VkBridgeReqHdr shdr = {
            .magic = VK_BRIDGE_MAGIC,
            .opcode = OP_QUEUE_SUBMIT,
            .payload_len = (uint32_t)big_len,
            .flags = VK_BRIDGE_FLAG_NO_REPLY,
        };
        assert(vkb_tx_enqueue(sv[0], &tx, &shdr, big, big_len, true) == 0);
        assert(tx.len == 0u);

        /* Enqueue one trailing buffered packet followed by flush_now PING */
        uint64_t val = 0x1122334455667788ull;
        VkBridgeReqHdr dhdr = {
            .magic = VK_BRIDGE_MAGIC,
            .opcode = OP_FREE_MEMORY,
            .payload_len = sizeof(val),
            .flags = VK_BRIDGE_FLAG_NO_REPLY,
        };
        assert(vkb_tx_enqueue(sv[0], &tx, &dhdr, &val, sizeof(val), false) == 0);
        assert(tx.len == sizeof(dhdr) + sizeof(val));

        VkBridgeReqHdr phdr = {
            .magic = VK_BRIDGE_MAGIC,
            .opcode = OP_PING,
            .payload_len = 0u,
            .flags = 0u,
        };
        assert(vkb_tx_enqueue(sv[0], &tx, &phdr, NULL, 0u, true) == 0);
        assert(tx.len == 0u);

        free(big);
        vkb_tx_free(&tx);
        close(sv[0]);
        _exit(0);
    }
    close(sv[0]);

    VkbRxBuf rx;
    assert(vkb_rx_init(&rx, VKB_RX_BUF_SIZE));
    uint8_t *fallback = NULL;
    size_t fallback_cap = 0u;

    for (uint32_t i = 0; i < 64u; i++) {
        VkBridgeReqHdr hdr;
        assert(vkb_rx_read_exact(sv[1], &rx, &hdr, sizeof(hdr)) == 0);
        assert(hdr.magic == VK_BRIDGE_MAGIC && hdr.opcode == OP_RESET_FENCES && hdr.payload_len == 96u);
        const uint8_t *ptr = NULL;
        assert(vkb_rx_read_payload(sv[1], &rx, hdr.payload_len, &fallback, &fallback_cap, &ptr) == 0);
        for (size_t k = 0; k < 96u; k++) assert(ptr[k] == (uint8_t)(0xA0u + (i & 0x3Fu)));
    }

    size_t big_len = 80u * 1024u + 13u;
    VkBridgeReqHdr shdr;
    assert(vkb_rx_read_exact(sv[1], &rx, &shdr, sizeof(shdr)) == 0);
    assert(shdr.magic == VK_BRIDGE_MAGIC && shdr.opcode == OP_QUEUE_SUBMIT && shdr.payload_len == (uint32_t)big_len);
    const uint8_t *bptr = NULL;
    assert(vkb_rx_read_payload(sv[1], &rx, shdr.payload_len, &fallback, &fallback_cap, &bptr) == 0);
    for (size_t i = 0; i < big_len; i++) assert(bptr[i] == (uint8_t)((i * 17u + 3u) & 0xFFu));

    VkBridgeReqHdr dhdr;
    assert(vkb_rx_read_exact(sv[1], &rx, &dhdr, sizeof(dhdr)) == 0);
    assert(dhdr.opcode == OP_FREE_MEMORY && dhdr.payload_len == 8u);
    const uint8_t *dptr = NULL;
    assert(vkb_rx_read_payload(sv[1], &rx, dhdr.payload_len, &fallback, &fallback_cap, &dptr) == 0);
    uint64_t got_val = 0;
    memcpy(&got_val, dptr, 8u);
    assert(got_val == 0x1122334455667788ull);

    VkBridgeReqHdr phdr;
    assert(vkb_rx_read_exact(sv[1], &rx, &phdr, sizeof(phdr)) == 0);
    assert(phdr.opcode == OP_PING && phdr.payload_len == 0u && phdr.flags == 0u);

    free(fallback);
    vkb_rx_free(&rx);
    close(sv[1]);
}

/* ---- Test 4: VK_BRIDGE_FLAG_CLIENT_FDS SCM_RIGHTS handshake with VkbRxBuf ---- */
static void test_client_fds_handshake(void) {
    int sv[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);

    int pipefd[2];
    assert(pipe(pipefd) == 0);
    const char *msg = "lunet-extmem-fd-ok";
    assert(write(pipefd[1], msg, strlen(msg)) == (ssize_t)strlen(msg));
    close(pipefd[1]);

    pid_t pid = fork();
    assert(pid >= 0);
    if (pid == 0) {
        close(sv[1]);
        uint32_t payload = 0xCAFEBABEu;
        VkBridgeReqHdr hdr = {
            .magic = VK_BRIDGE_MAGIC,
            .opcode = OP_ALLOCATE_MEMORY,
            .payload_len = sizeof(payload),
            .flags = VK_BRIDGE_FLAG_CLIENT_FDS,
        };
        assert(vkb_send_all(sv[0], &hdr, sizeof(hdr), &payload, sizeof(payload), NULL, 0) == 0);
        uint32_t rdy = 0u;
        assert(vkb_recv_exact(sv[0], &rdy, sizeof(rdy), NULL, NULL, 0) == 0);
        assert(rdy == VK_BRIDGE_MAGIC);
        uint32_t ack = VK_BRIDGE_MAGIC;
        assert(vkb_send_all(sv[0], &ack, sizeof(ack), NULL, 0, &pipefd[0], 1u) == 0);
        close(pipefd[0]);
        VkBridgeRepHdr rep;
        assert(vkb_recv_exact(sv[0], &rep, sizeof(rep), NULL, NULL, 0) == 0);
        assert(rep.magic == VK_BRIDGE_MAGIC && rep.result == 0);
        /* Follow-up normal packet on the same connection verifies VkbRxBuf stays synchronized. */
        uint32_t ping_val = 0x13572468u;
        VkBridgeReqHdr phdr = {
            .magic = VK_BRIDGE_MAGIC,
            .opcode = OP_PING,
            .payload_len = sizeof(ping_val),
            .flags = 0u,
        };
        assert(vkb_send_all(sv[0], &phdr, sizeof(phdr), &ping_val, sizeof(ping_val), NULL, 0) == 0);
        close(sv[0]);
        _exit(0);
    }
    close(sv[0]);
    close(pipefd[0]);

    VkbRxBuf rx;
    assert(vkb_rx_init(&rx, VKB_RX_BUF_SIZE));
    uint8_t *fallback = NULL;
    size_t fallback_cap = 0u;

    VkBridgeReqHdr hdr;
    assert(vkb_rx_read_exact(sv[1], &rx, &hdr, sizeof(hdr)) == 0);
    assert(hdr.opcode == OP_ALLOCATE_MEMORY && (hdr.flags & VK_BRIDGE_FLAG_CLIENT_FDS) != 0u);
    const uint8_t *ptr = NULL;
    assert(vkb_rx_read_payload(sv[1], &rx, hdr.payload_len, &fallback, &fallback_cap, &ptr) == 0);
    uint32_t got_payload = 0u;
    memcpy(&got_payload, ptr, sizeof(got_payload));
    assert(got_payload == 0xCAFEBABEu);
    assert(rx.pos == rx.len);

    uint32_t rdy = VK_BRIDGE_MAGIC;
    assert(vkb_send_all(sv[1], &rdy, sizeof(rdy), NULL, 0, NULL, 0) == 0);
    uint32_t ack = 0u;
    int in_fds[VK_BRIDGE_MAX_FDS];
    uint32_t in_nfds = 0u;
    assert(vkb_recv_exact(sv[1], &ack, sizeof(ack), in_fds, &in_nfds, VK_BRIDGE_MAX_FDS) == 0);
    assert(ack == VK_BRIDGE_MAGIC && in_nfds == 1u && in_fds[0] >= 0);

    char buf[64];
    memset(buf, 0, sizeof(buf));
    ssize_t n = read(in_fds[0], buf, sizeof(buf) - 1u);
    close(in_fds[0]);
    assert(n == (ssize_t)strlen(msg) && strcmp(buf, msg) == 0);

    VkBridgeRepHdr rep = { .magic = VK_BRIDGE_MAGIC, .result = 0, .payload_len = 0u, .fd_count = 0u };
    assert(vkb_send_all(sv[1], &rep, sizeof(rep), NULL, 0, NULL, 0) == 0);

    VkBridgeReqHdr phdr;
    assert(vkb_rx_read_exact(sv[1], &rx, &phdr, sizeof(phdr)) == 0);
    assert(phdr.opcode == OP_PING && phdr.payload_len == 4u);
    assert(vkb_rx_read_payload(sv[1], &rx, phdr.payload_len, &fallback, &fallback_cap, &ptr) == 0);
    uint32_t got_ping = 0u;
    memcpy(&got_ping, ptr, 4u);
    assert(got_ping == 0x13572468u);

    free(fallback);
    vkb_rx_free(&rx);
    close(sv[1]);
}

int main(void) {
    test_rx_buf_coalesced_and_large();
    test_lockfree_handle_table_stress();
    test_tx_buf_coalescing_and_flush();
    test_client_fds_handshake();
    printf("test_vk_bridge_rx: ALL PASS\n");
    return 0;
}
