#define _GNU_SOURCE
#include "host_timeline.h"

#include <assert.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static struct timeline_dispatch dispatch;
static VkExternalSemaphoreFeatureFlags features;
static uint64_t counters[8];
static unsigned created, destroyed, native_exports;
static bool fail_signal;

struct timeline_dispatch timeline_device(VkDevice device) {
    assert(device);
    return dispatch;
}

static void VKAPI_CALL properties(VkPhysicalDevice physical,
        const VkPhysicalDeviceExternalSemaphoreInfo *info, VkExternalSemaphoreProperties *out) {
    (void)physical;
    (void)info;
    out->externalSemaphoreFeatures = features;
}

PFN_vkGetPhysicalDeviceExternalSemaphoreProperties timeline_query(VkPhysicalDevice physical) {
    (void)physical;
    return properties;
}

static VkResult VKAPI_CALL create(VkDevice device, const VkSemaphoreCreateInfo *info,
        const VkAllocationCallbacks *alloc, VkSemaphore *sem) {
    (void)device;
    (void)alloc;
    const VkSemaphoreTypeCreateInfo *type = info->pNext;
    assert(type->sType == VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO);
    if (type->pNext)
        native_exports++;
    assert(created < 8);
    counters[created] = type->initialValue;
    *sem = (VkSemaphore)&counters[created++];
    return VK_SUCCESS;
}

static void VKAPI_CALL destroy(VkDevice device, VkSemaphore sem, const VkAllocationCallbacks *alloc) {
    (void)device;
    (void)alloc;
    if (sem)
        destroyed++;
}

static VkResult VKAPI_CALL signal_value(VkDevice device, const VkSemaphoreSignalInfo *info) {
    assert(device);
    if (fail_signal)
        return VK_ERROR_DEVICE_LOST;
    uint64_t *value = (uint64_t *)info->semaphore;
    assert(info->value > *value);
    *value = info->value;
    return VK_SUCCESS;
}

static VkResult VKAPI_CALL get_fd(VkDevice d, const VkSemaphoreGetFdInfoKHR *info, int *fd) {
    (void)d; (void)info; (void)fd;
    return VK_ERROR_INVALID_EXTERNAL_HANDLE;
}

static VkResult VKAPI_CALL import_fd(VkDevice d, const VkImportSemaphoreFdInfoKHR *info) {
    (void)d; (void)info;
    return VK_ERROR_INVALID_EXTERNAL_HANDLE;
}

static PFN_vkVoidFunction VKAPI_CALL get_proc(VkDevice device, const char *name) {
    (void)device;
    if (!strcmp(name, "vkCreateSemaphore")) return (PFN_vkVoidFunction)create;
    if (!strcmp(name, "vkDestroySemaphore")) return (PFN_vkVoidFunction)destroy;
    if (!strcmp(name, "vkSignalSemaphore")) return (PFN_vkVoidFunction)signal_value;
    if (!strcmp(name, "vkGetSemaphoreFdKHR")) return (PFN_vkVoidFunction)get_fd;
    if (!strcmp(name, "vkImportSemaphoreFdKHR")) return (PFN_vkVoidFunction)import_fd;
    return NULL;
}

#define HOOK(name) ((PFN_##name)timeline_proc(#name, false, true))

int main(void) {
    VkDevice a = (VkDevice)1, b = (VkDevice)2;
    VkPhysicalDevice physical = (VkPhysicalDevice)3;
    unsetenv("LUNET_DXVK_HOST_TIMELINES");
    assert(!HOOK(vkCreateSemaphore));
    setenv("LUNET_DXVK_HOST_TIMELINES", "1", 1);
    assert(!HOOK(vkGetPhysicalDeviceExternalSemaphoreProperties));
    assert(!timeline_proc("vkSignalSemaphore", true, false));
    assert(HOOK(vkSignalSemaphoreKHR) == HOOK(vkSignalSemaphore));

    VkExportSemaphoreCreateInfo ex = {
        .sType = VK_STRUCTURE_TYPE_EXPORT_SEMAPHORE_CREATE_INFO,
        .handleTypes = VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_OPAQUE_FD_BIT,
    };
    VkSemaphoreTypeCreateInfo type = {
        .sType = VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO,
        .semaphoreType = VK_SEMAPHORE_TYPE_TIMELINE,
    };
    VkPhysicalDeviceExternalSemaphoreInfo query = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_SEMAPHORE_INFO,
        .handleType = ex.handleTypes,
    };
    VkExternalSemaphoreProperties props = {.sType = VK_STRUCTURE_TYPE_EXTERNAL_SEMAPHORE_PROPERTIES};
    PFN_vkGetPhysicalDeviceExternalSemaphoreProperties probe =
        (PFN_vkGetPhysicalDeviceExternalSemaphoreProperties)
            timeline_proc("vkGetPhysicalDeviceExternalSemaphoreProperties", true, false);
    probe(physical, &query, &props);
    assert(!props.externalSemaphoreFeatures); /* binary */
    query.pNext = &type;
    probe(physical, &query, &props);
    assert(props.externalSemaphoreFeatures == (VK_EXTERNAL_SEMAPHORE_FEATURE_IMPORTABLE_BIT |
                                               VK_EXTERNAL_SEMAPHORE_FEATURE_EXPORTABLE_BIT));
    features = VK_EXTERNAL_SEMAPHORE_FEATURE_EXPORTABLE_BIT;
    probe(physical, &query, &props);
    assert(props.externalSemaphoreFeatures == features);

    VkSemaphoreCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, .pNext = &type};
    type.pNext = &ex;
    VkSemaphore native, src, dst, late;
    timeline_init(&dispatch, physical, a, get_proc);
    assert(!dispatch.emulate);
    assert(HOOK(vkCreateSemaphore)(a, &ci, NULL, &native) == VK_SUCCESS && native_exports == 1);
    HOOK(vkDestroySemaphore)(a, native, NULL);

    features = 0;
    timeline_init(&dispatch, physical, a, get_proc);
    assert(dispatch.emulate);
    assert(HOOK(vkCreateSemaphore)(a, &ci, NULL, &src) == VK_SUCCESS);
    assert(HOOK(vkCreateSemaphore)(b, &ci, NULL, &dst) == VK_SUCCESS);
    type.pNext = NULL;
    assert(HOOK(vkCreateSemaphore)(b, &ci, NULL, &late) == VK_SUCCESS && native_exports == 1);
    VkSemaphoreGetFdInfoKHR ei = {
        .sType = VK_STRUCTURE_TYPE_SEMAPHORE_GET_FD_INFO_KHR,
        .semaphore = src, .handleType = ex.handleTypes,
    };
    int fd;
    assert(HOOK(vkGetSemaphoreFdKHR)(a, &ei, &fd) == VK_SUCCESS);
    assert(fcntl(fd, F_GETFD) == FD_CLOEXEC);
    VkImportSemaphoreFdInfoKHR ii = {
        .sType = VK_STRUCTURE_TYPE_IMPORT_SEMAPHORE_FD_INFO_KHR,
        .semaphore = dst, .handleType = ex.handleTypes, .fd = dup(fd),
        .flags = VK_SEMAPHORE_IMPORT_TEMPORARY_BIT,
    };
    assert(HOOK(vkImportSemaphoreFdKHR)(b, &ii) == VK_ERROR_INVALID_EXTERNAL_HANDLE);
    assert(fcntl(ii.fd, F_GETFD) >= 0);
    ii.flags = 0;
    assert(HOOK(vkImportSemaphoreFdKHR)(b, &ii) == VK_SUCCESS && fcntl(ii.fd, F_GETFD) < 0);
    VkSemaphoreSignalInfo si = {
        .sType = VK_STRUCTURE_TYPE_SEMAPHORE_SIGNAL_INFO, .semaphore = src, .value = 7,
    };
    assert(HOOK(vkSignalSemaphore)(a, &si) == VK_SUCCESS);
    assert(counters[1] == 7 && counters[2] == 7 && !counters[3]);
    ii.fd = dup(fd);
    assert(HOOK(vkImportSemaphoreFdKHR)(b, &ii) == VK_SUCCESS); /* repeated import */
    ii.semaphore = late;
    ii.fd = dup(fd);
    fail_signal = true;
    assert(HOOK(vkImportSemaphoreFdKHR)(b, &ii) == VK_ERROR_DEVICE_LOST);
    assert(fcntl(ii.fd, F_GETFD) >= 0);
    fail_signal = false;
    assert(HOOK(vkImportSemaphoreFdKHR)(b, &ii) == VK_SUCCESS && counters[3] == 7);
    HOOK(vkDestroySemaphore)(a, VK_NULL_HANDLE, NULL);
    si.semaphore = dst;
    si.value = 9;
    assert(HOOK(vkSignalSemaphore)(b, &si) == VK_SUCCESS);
    assert(counters[1] == 9 && counters[2] == 9 && counters[3] == 9);
    HOOK(vkDestroySemaphore)(a, src, NULL);
    HOOK(vkDestroySemaphore)(b, dst, NULL);
    assert(destroyed == 3);
    timeline_cleanup(b);
    ii.fd = fd;
    assert(HOOK(vkImportSemaphoreFdKHR)(b, &ii) == VK_ERROR_INVALID_EXTERNAL_HANDLE);
    close(fd);
    puts("PASS host timeline dispatch, fd ownership, sharing and cleanup");
}
