// Fake Vulkan only. Run both KHR wait variants with the real drain and queue code.
#define VK_NO_PROTOTYPES
#define VK_USE_64_BIT_PTR_DEFINES 0
#include <vulkan/vulkan_core.h>
#include <assert.h>
#include <stdbool.h>
#include <stddef.h>
#include <pthread.h>
#include <sched.h>

struct vkd3d_vk_device_procs {
    VkResult (*vkWaitForPresentKHR)(VkDevice, VkSwapchainKHR, uint64_t, uint64_t);
    VkResult (*vkWaitForPresent2KHR)(VkDevice, VkSwapchainKHR, const VkPresentWait2InfoKHR*);
};
#define VK_CALL(method) (vk_procs->method)
struct present_wait_entry {
    uint64_t id, present_count, begin_frame_time_ns;
    bool present_timing_enabled;
};
struct device {
    struct vkd3d_vk_device_procs vk_procs;
    VkDevice vk_device;
};
struct queue { struct device *device; };
struct dxgi_vk_swap_chain {
    struct queue *queue;
    struct {
        bool wait2;
        VkSwapchainKHR vk_swapchain;
    } present;
    struct {
        bool skip_waits;
        pthread_mutex_t lock;
        pthread_cond_t cond;
        struct present_wait_entry *wait_queue;
        size_t wait_queue_size, wait_queue_count;
    } wait_thread;
};
static void vkd3d_array_reserve(void **p, size_t *size, size_t n, size_t bytes) {
    assert(*p && n <= *size && bytes == sizeof(struct present_wait_entry));
}

#include "lunet-patched.inc"

static struct dxgi_vk_swap_chain chain;
enum { COMPLETE, SURFACE_LOST, STOP, DRAIN };
static int mode, calls;
static VkResult wait_khr(VkDevice dev, VkSwapchainKHR swapchain, uint64_t id, uint64_t timeout) {
    assert(swapchain == 23 && id == 42 && timeout > 0 && timeout <= 100000000ull);
    ++calls;
    if (mode == DRAIN) {
        // The queue lock must be available while the driver is waiting.
        for (;;) {
            pthread_mutex_lock(&chain.wait_thread.lock);
            bool skip = chain.wait_thread.skip_waits;
            pthread_mutex_unlock(&chain.wait_thread.lock);
            if (skip) return VK_TIMEOUT;
            sched_yield();
        }
    }
    assert(pthread_mutex_trylock(&chain.wait_thread.lock) == 0);
    pthread_mutex_unlock(&chain.wait_thread.lock);
    if (mode == SURFACE_LOST) return VK_ERROR_SURFACE_LOST_KHR;
    if (mode == STOP) dxgi_vk_swap_chain_push_present_id(&chain, 0, 0, 0, true);
    return calls == 3 ? VK_SUCCESS : VK_TIMEOUT;
}
static VkResult wait2_khr(VkDevice dev, VkSwapchainKHR swapchain, const VkPresentWait2InfoKHR *info) {
    assert(chain.present.wait2 && info->sType == VK_STRUCTURE_TYPE_PRESENT_WAIT_2_INFO_KHR);
    return wait_khr(dev, swapchain, info->presentId, info->timeout);
}
static void *consume(void *arg) {
    dxgi_vk_swap_chain_wait_for_present(&chain, 42);
    pthread_mutex_lock(&chain.wait_thread.lock);
    chain.wait_thread.wait_queue_count = 0;
    pthread_cond_signal(&chain.wait_thread.cond);
    pthread_mutex_unlock(&chain.wait_thread.lock);
    return NULL;
}
int main(void) {
    struct device device = {{wait_khr, wait2_khr}, 0};
    struct queue queue = {&device};
    struct present_wait_entry entries[3];
    chain.queue = &queue;
    chain.present.vk_swapchain = 23;
    chain.wait_thread.wait_queue = entries;
    chain.wait_thread.wait_queue_size = 3;
    assert(!pthread_mutex_init(&chain.wait_thread.lock, NULL));
    assert(!pthread_cond_init(&chain.wait_thread.cond, NULL));
    for (int variant = 0; variant < 2; ++variant) {
        chain.present.wait2 = variant;
        device.vk_procs.vkWaitForPresentKHR = variant ? NULL : wait_khr;
        for (mode = COMPLETE; mode <= DRAIN; ++mode) {
            calls = 0;
            chain.wait_thread.skip_waits = false;
            chain.wait_thread.wait_queue_count = 0;
            dxgi_vk_swap_chain_push_present_id(&chain, 1, 42, 0, false);
            assert(!chain.wait_thread.skip_waits);
            if (mode == DRAIN) {
                pthread_t worker;
                assert(!pthread_create(&worker, NULL, consume, NULL));
                dxgi_vk_swap_chain_drain_waiter(&chain);
                assert(!pthread_join(worker, NULL));
                assert(!chain.wait_thread.skip_waits);
            } else {
                dxgi_vk_swap_chain_wait_for_present(&chain, 42);
                assert(chain.wait_thread.skip_waits == (mode == STOP));
            }
            assert(calls == (mode == COMPLETE ? 3 : 1));
        }
    }
    pthread_cond_destroy(&chain.wait_thread.cond);
    pthread_mutex_destroy(&chain.wait_thread.lock);
}
