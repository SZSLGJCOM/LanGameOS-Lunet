/* Exercise the layer's actual dispatch table without a Vulkan device. */
#include <assert.h>
#include "liblunet-vk-hexp-format.c"

static int calls;
static VkCommandPoolResetFlags observed;

static VkResult VKAPI_CALL reset_pool(VkDevice device, VkCommandPool pool,
                                     VkCommandPoolResetFlags flags) {
    assert(device && pool == (VkCommandPool)(uintptr_t)9);
    calls++;
    observed = flags;
    return VK_ERROR_DEVICE_LOST;
}

static PFN_vkVoidFunction VKAPI_CALL get_proc(VkDevice device, const char *name) {
    assert(device && !strcmp(name, "vkResetCommandPool"));
    return (PFN_vkVoidFunction)reset_pool;
}

int main(void) {
    int dispatch;
    void *key = &dispatch;
    VkDevice device = (VkDevice)&key;
    VkCommandPool pool = (VkCommandPool)(uintptr_t)9;
    struct device_entry entry = {
        .key = key, .next_reset_command_pool = reset_pool, .next_gdpa = get_proc,
    };
    save_device(&entry);
    const char *name = "vkResetCommandPool";
    unsetenv("LUNET_VK_RELEASE_COMMAND_POOLS");
    assert(lunet_vkGetDeviceProcAddr(device, name) == (PFN_vkVoidFunction)reset_pool);
    setenv("LUNET_VK_RELEASE_COMMAND_POOLS", "0", 1);
    assert(lunet_vkGetDeviceProcAddr(device, name) == (PFN_vkVoidFunction)reset_pool);
    setenv("LUNET_VK_RELEASE_COMMAND_POOLS", "1", 1);
    assert(!lunet_vkGetDeviceProcAddr(VK_NULL_HANDLE, name));
    PFN_vkResetCommandPool proc = (PFN_vkResetCommandPool)lunet_vkGetDeviceProcAddr(device, name);
    assert(proc && proc != reset_pool);
    assert((PFN_vkVoidFunction)proc == lunet_vkGetInstanceProcAddr((VkInstance)device, name));
    assert(proc(device, pool, 0) == VK_ERROR_DEVICE_LOST);
    assert(calls == 1 && observed == VK_COMMAND_POOL_RESET_RELEASE_RESOURCES_BIT);
    assert(proc(device, pool, observed) == VK_ERROR_DEVICE_LOST);
    assert(calls == 2 && observed == VK_COMMAND_POOL_RESET_RELEASE_RESOURCES_BIT);
    return 0;
}
