/* SPDX-License-Identifier: MIT
 * Exercise the real guest ICD's submission path over a Unix stream, without a GPU. */
#include "vk_bridge_client.c"
#include <assert.h>

static const void *commands, *descriptors;
static bool saw_commands, saw_descriptors;
static unsigned send_calls;

ssize_t __real_sendmsg(int, const struct msghdr *, int);

ssize_t __wrap_sendmsg(int fd, const struct msghdr *msg, int flags) {
    for (size_t i = 0; i < msg->msg_iovlen; ++i) {
        saw_commands |= msg->msg_iov[i].iov_base == commands;
        saw_descriptors |= msg->msg_iov[i].iov_base == descriptors;
    }
    /* Interrupt once, then split inside the buffered prefix, header and payload. */
    if (++send_calls == 1) { errno = EINTR; return -1; }
    if (send_calls < 10) {
        struct iovec first = msg->msg_iov[0];
        if (first.iov_len > 7) first.iov_len = 7;
        struct msghdr limited = *msg;
        limited.msg_iov = &first;
        limited.msg_iovlen = 1;
        return __real_sendmsg(fd, &limited, flags);
    }
    return __real_sendmsg(fd, msg, flags);
}

static void test_submit(void) {
    int sv[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    BridgeDevice dev = { .host_id = 11, .stream_sock = sv[0],
                         .stream_lock = PTHREAD_MUTEX_INITIALIZER, .mem_lock = PTHREAD_MUTEX_INITIALIZER };
    assert(vkb_tx_init(&dev.stream_tx, 4096));
    BridgeQueue queue = { .device = &dev, .host_id = 22 };
    BridgeFence fence = { .device = &dev, .host_id = 33 };
    assert(bridge_dev_send_noreply(&dev, OP_PING, NULL) == VK_SUCCESS);

    /* More secondaries than the inline list and gather budget, plus a shared dependency. */
    enum { N = 24, SIZE = 2048 };
    uint8_t data[SIZE];
    BridgeCommandBuffer cb[N] = {0};
    BridgeCommandBuffer *deps[N];
    for (unsigned i = 0; i < N; ++i) {
        cb[i].host_id = 100 + i;
        cb[i].device = &dev;
        cb[i].dirty = true;
        cb[i].generation = 3;
        deps[i] = &cb[i];
        memset(data, i, SIZE);
        vbb_put_bytes(&cb[i].stream, data, SIZE);
    }
    cb[0].desc_write_count = 1;
    vbb_put_bytes(&cb[0].desc_writes, data, SIZE);
    commands = cb[0].stream.data;
    descriptors = cb[0].desc_writes.data;
    BridgeCommandBuffer *parent = &cb[N-1];
    deps[N-1] = &cb[0];
    parent->sec_deps = deps;
    parent->n_sec_deps = N;
    VkCommandBuffer primary = (VkCommandBuffer)parent;
    VkSubmitInfo info = { .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
                          .commandBufferCount = 1, .pCommandBuffers = &primary };
    VkFence f = (VkFence)ptr_to_u64(&fence);
    assert(cl_vkQueueSubmit((VkQueue)&queue, 1, &info, f) == VK_SUCCESS);
    assert(fence.last_seq == 2 && dev.flushed_seq == 2 && dev.stream_tx.len == 0);
    VkBridgeReqHdr hdr;
    assert(vkb_recv_exact(sv[1], &hdr, sizeof(hdr), NULL, NULL, 0) == 0);
    assert(hdr.opcode == OP_PING && hdr.payload_len == 0);
    assert(vkb_recv_exact(sv[1], &hdr, sizeof(hdr), NULL, NULL, 0) == 0);
    assert(hdr.opcode == OP_QUEUE_SUBMIT && hdr.flags == VK_BRIDGE_FLAG_NO_REPLY);
    uint8_t payload[(N+2)*SIZE];
    assert(hdr.payload_len <= sizeof(payload));
    assert(vkb_recv_exact(sv[1], payload, hdr.payload_len, NULL, NULL, 0) == 0);
    VkBridgeReader rd;
    vbr_init(&rd, payload, hdr.payload_len);
    assert(vbr_u64(&rd) == 11 && vbr_u64(&rd) == 22 && vbr_u64(&rd) == 33);
    assert(vbr_u32(&rd) == N);
    for (unsigned i = 0; i < N; ++i) {
        assert(vbr_u64(&rd) == 100 + i && vbr_u32(&rd) == 0 && vbr_u8(&rd) == 0);
        assert(vbr_u32(&rd) == (i == 0));
        if (!i) {
            assert(vbr_u32(&rd) == SIZE);
            assert(!memcmp(vbr_get_ptr(&rd, SIZE), data, SIZE));
        }
        assert(vbr_u32(&rd) == SIZE);
        assert(!memcmp(vbr_get_ptr(&rd, SIZE), cb[i].stream.data, SIZE));
        assert(!cb[i].dirty && cb[i].uploaded_gen == 3 && !cb[i].desc_write_count);
    }
    assert(vbr_u32(&rd) == 1 && vbr_u32(&rd) == 0 && vbr_u32(&rd) == 1);
    assert(vbr_u64(&rd) == parent->host_id && vbr_u32(&rd) == 0 && vbr_u8(&rd) == 0);
    assert(vbr_u64(&rd) == 2 && !rd.err && rd.pos == rd.len);
    assert(saw_commands && saw_descriptors);

    /* No dirty blocks on a resubmit. Reuse the small metadata allocation. */
    uint8_t *scratch = dev.submit_scratch.data;
    assert(cl_vkQueueSubmit((VkQueue)&queue, 1, &info, VK_NULL_HANDLE) == VK_SUCCESS);
    assert(scratch && dev.submit_scratch.data == scratch);
    assert(vkb_recv_exact(sv[1], &hdr, sizeof(hdr), NULL, NULL, 0) == 0);
    assert(hdr.payload_len == 61);
    assert(vkb_recv_exact(sv[1], payload, hdr.payload_len, NULL, NULL, 0) == 0);
    vbr_init(&rd, payload + 24, hdr.payload_len - 24);
    assert(vbr_u32(&rd) == 0);
    assert(dev.flushed_seq == 3);

    parent->dirty = true;
    parent->generation++;
    parent->desc_write_count = 1;
    vbb_put_bytes(&parent->desc_writes, data, SIZE);
    /* Reject the whole request before sending any bytes, then retry it via RPC. */
    parent->stream.len = VK_BRIDGE_MAX_PAYLOAD;
    assert(cl_vkQueueSubmit((VkQueue)&queue, 1, &info, f) == VK_ERROR_OUT_OF_HOST_MEMORY);
    assert(parent->dirty && parent->desc_write_count == 1 && dev.sent_seq == 3);
    parent->stream.len = SIZE;
    dev.stream_sock = -1;
    tls_sock = sv[0];
    VkBridgeRepHdr reply = { .magic = VK_BRIDGE_MAGIC, .result = VK_SUCCESS };
    assert(write(sv[1], &reply, sizeof(reply)) == sizeof(reply));
    assert(cl_vkQueueSubmit((VkQueue)&queue, 1, &info, VK_NULL_HANDLE) == VK_SUCCESS);
    assert(vkb_recv_exact(sv[1], &hdr, sizeof(hdr), NULL, NULL, 0) == 0);
    assert(hdr.opcode == OP_QUEUE_SUBMIT && hdr.flags == 0 && hdr.payload_len <= sizeof(payload));
    assert(vkb_recv_exact(sv[1], payload, hdr.payload_len, NULL, NULL, 0) == 0);
    vbr_init(&rd, payload + 24, hdr.payload_len - 24);
    assert(vbr_u32(&rd) == 1 && vbr_u64(&rd) == parent->host_id);
    assert(vbr_u32(&rd) == 0 && vbr_u8(&rd) == 0 && vbr_u32(&rd) == 1);
    for (int i = 0; i < 2; ++i) {
        assert(vbr_u32(&rd) == SIZE && !memcmp(vbr_get_ptr(&rd, SIZE), data, SIZE));
    }
    assert(!parent->dirty && parent->uploaded_gen == 4 && dev.sent_seq == 3);
    tls_sock = -1;
    dev.stream_sock = sv[0];

    close(sv[1]);
    parent->dirty = true;
    parent->generation++;
    parent->desc_write_count = 1;
    vbb_put_bytes(&parent->desc_writes, data, SIZE);
    assert(cl_vkQueueSubmit((VkQueue)&queue, 1, &info, f) == VK_ERROR_DEVICE_LOST);
    assert(parent->dirty && parent->uploaded_gen == 4);
    assert(parent->desc_write_count == 1 && parent->desc_writes.len == SIZE);
    assert(fence.last_seq == 2 && dev.flushed_seq == 3 && dev.sent_seq == 3);
    for (unsigned i = 0; i < N; ++i) {
        vbb_free(&cb[i].stream);
        vbb_free(&cb[i].desc_writes);
    }
    vkb_tx_free(&dev.stream_tx);
    vbb_free(&dev.submit_scratch);
    pthread_mutex_destroy(&dev.stream_lock);
    pthread_mutex_destroy(&dev.mem_lock);
    close(sv[0]);
}

/* A sequence wait can consume the entire host budget before an earlier
 * reset reached the driver. The retry must still carry that sequence. */
static void test_retry_keeps_sequence(void) {
    int sv[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    assert(tls_sock == -1);
    tls_sock = sv[0];
    BridgeDevice dev = {.host_id = 1, .stream_sock = sv[0], .flushed_seq = 42};
    BridgeSwapchain chain = {.host_id = 2};
    BridgeFence fence = {.device = &dev, .host_id = 3, .last_seq = 42};
    VkFence f = (VkFence)(uintptr_t)&fence;
    uint32_t image = UINT32_MAX;
    for (int i = 0; i < 4; i++) {
        VkResult result = i == 0 ? VK_NOT_READY : i == 3 ? VK_SUCCESS : VK_TIMEOUT;
        VkBridgeRepHdr reply = {.magic = VK_BRIDGE_MAGIC, .result = result,
                                .payload_len = i == 3 ? sizeof(uint32_t) : 0};
        uint32_t slot = 1;
        assert(vkb_send_all(sv[1], &reply, sizeof(reply), &slot, reply.payload_len, NULL, 0) == 0);
        if (i == 2) {
            assert(cl_vkWaitForFences((VkDevice)&dev, 1, &f, VK_TRUE, 1000) == result);
        } else {
            assert(cl_vkAcquireNextImageKHR((VkDevice)&dev, (VkSwapchainKHR)(uintptr_t)&chain,
                                            i ? 1000 : 0, VK_NULL_HANDLE, f, &image) == result);
        }
        VkBridgeReqHdr req;
        uint8_t bytes[64];
        assert(vkb_recv_exact(sv[1], &req, sizeof(req), NULL, NULL, 0) == 0);
        assert(req.opcode == (i == 2 ? OP_WAIT_FOR_FENCES : OP_ACQUIRE_NEXT_IMAGE));
        assert(req.payload_len >= sizeof(uint64_t) && req.payload_len <= sizeof(bytes));
        assert(vkb_recv_exact(sv[1], bytes, req.payload_len, NULL, NULL, 0) == 0);
        uint64_t seq;
        memcpy(&seq, bytes + req.payload_len - sizeof(seq), sizeof(seq));
        assert(seq == 42);
        assert(dev.acked_seq == (i == 3 ? 42u : 0u));
        assert(fence.last_seq == (i == 3 ? 0u : 42u));
        assert(image == (i == 3 ? slot : UINT32_MAX));
    }
    tls_sock = -1;
    close(sv[0]);
    close(sv[1]);
}

int main(void) {
    test_submit();
    test_retry_keeps_sequence();
    puts("Vulkan bridge client tests passed");
    return 0;
}
