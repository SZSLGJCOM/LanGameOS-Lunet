#pragma once

#include <stdbool.h>
#include <vulkan/vulkan.h>

struct timeline_dispatch {
    PFN_vkCreateSemaphore create;
    PFN_vkDestroySemaphore destroy;
    PFN_vkGetSemaphoreFdKHR get_fd;
    PFN_vkImportSemaphoreFdKHR import_fd;
    PFN_vkSignalSemaphore signal;
    bool emulate;
};

/* Dispatch to the driver below this layer, including on a second VkDevice. */
struct timeline_dispatch timeline_device(VkDevice device);
PFN_vkGetPhysicalDeviceExternalSemaphoreProperties timeline_query(VkPhysicalDevice physical);

void timeline_init(struct timeline_dispatch *table, VkPhysicalDevice physical,
                   VkDevice device, PFN_vkGetDeviceProcAddr next);
void timeline_cleanup(VkDevice device);
PFN_vkVoidFunction timeline_proc(const char *name, bool physical, bool device);
