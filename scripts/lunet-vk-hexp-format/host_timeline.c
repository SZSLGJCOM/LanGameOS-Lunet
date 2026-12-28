/*
 * DXVK's D3D11 keyed mutex advances a timeline on the CPU. On KGSL a driver
 * can support timeline semaphores and fd import independently, but not the
 * combination. Keep native semaphores (including their waits) on each device
 * and mirror CPU signals within this process. Wine may dup the KMT fd, so
 * identify each live payload by its kernel object, never by the fd number.
 *
 * This does not implement GPU-queue signals or interprocess synchronization.
 * Only opt in for a verified host-signalled video path.
 */
#define _GNU_SOURCE
#include "host_timeline.h"

#include <fcntl.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

static bool enabled(void) {
    const char *value = getenv("LUNET_DXVK_HOST_TIMELINES");
    return value && !strcmp(value, "1");
}

static const VkSemaphoreTypeCreateInfo *timeline_type(const void *chain) {
    for (const VkBaseInStructure *n = chain; n; n = n->pNext) {
        if (n->sType == VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO) {
            const VkSemaphoreTypeCreateInfo *type = (const VkSemaphoreTypeCreateInfo *)n;
            return type->semaphoreType == VK_SEMAPHORE_TYPE_TIMELINE ? type : NULL;
        }
    }
    return NULL;
}

static void VKAPI_CALL get_properties(VkPhysicalDevice physical,
        const VkPhysicalDeviceExternalSemaphoreInfo *info, VkExternalSemaphoreProperties *out) {
    PFN_vkGetPhysicalDeviceExternalSemaphoreProperties next = timeline_query(physical);
    if (!next)
        return;
    next(physical, info, out);
    if (info->handleType != VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_OPAQUE_FD_BIT ||
        !timeline_type(info->pNext) || out->externalSemaphoreFeatures)
        return;
    out->externalSemaphoreFeatures = VK_EXTERNAL_SEMAPHORE_FEATURE_IMPORTABLE_BIT |
                                     VK_EXTERNAL_SEMAPHORE_FEATURE_EXPORTABLE_BIT;
    out->compatibleHandleTypes = info->handleType;
    out->exportFromImportedHandleTypes = info->handleType;
}

void timeline_init(struct timeline_dispatch *table, VkPhysicalDevice physical,
                   VkDevice device, PFN_vkGetDeviceProcAddr next) {
    if (!enabled())
        return;
    table->create = (PFN_vkCreateSemaphore)next(device, "vkCreateSemaphore");
    table->destroy = (PFN_vkDestroySemaphore)next(device, "vkDestroySemaphore");
    table->get_fd = (PFN_vkGetSemaphoreFdKHR)next(device, "vkGetSemaphoreFdKHR");
    table->import_fd = (PFN_vkImportSemaphoreFdKHR)next(device, "vkImportSemaphoreFdKHR");
    table->signal = (PFN_vkSignalSemaphore)next(device, "vkSignalSemaphore");
    if (!table->signal)
        table->signal = (PFN_vkSignalSemaphore)next(device, "vkSignalSemaphoreKHR");

    PFN_vkGetPhysicalDeviceExternalSemaphoreProperties query = timeline_query(physical);
    if (!query || !table->get_fd || !table->import_fd || !table->signal)
        return;
    VkSemaphoreTypeCreateInfo type = {
        .sType = VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO,
        .semaphoreType = VK_SEMAPHORE_TYPE_TIMELINE,
    };
    VkPhysicalDeviceExternalSemaphoreInfo info = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_SEMAPHORE_INFO,
        .pNext = &type,
        .handleType = VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_OPAQUE_FD_BIT,
    };
    VkExternalSemaphoreProperties props = {.sType = VK_STRUCTURE_TYPE_EXTERNAL_SEMAPHORE_PROPERTIES};
    query(physical, &info, &props);
    table->emulate = !props.externalSemaphoreFeatures;
}

struct payload {
    int fd;
    dev_t fs;
    ino_t inode;
    uint64_t value;
    unsigned refs;
    VkResult error;
};

struct member {
    VkDevice device;
    VkSemaphore sem;
    PFN_vkSignalSemaphore signal;
    struct payload *payload;
    struct member *next;
};

/* Serialize lifetime and counter changes. Never hold this lock over a wait. */
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static struct member *members;

static struct member *lookup(VkDevice device, VkSemaphore sem) {
    for (struct member *m = members; m; m = m->next)
        if (m->device == device && m->sem == sem)
            return m;
    return NULL;
}

static void release(struct payload *p) {
    if (--p->refs == 0) {
        close(p->fd);
        free(p);
    }
}

static void detach(VkDevice device, VkSemaphore sem) {
    pthread_mutex_lock(&lock);
    for (struct member **link = &members; *link; ) {
        struct member *m = *link;
        if (m->device == device && (!sem || m->sem == sem)) {
            *link = m->next;
            release(m->payload);
            free(m);
        } else {
            link = &m->next;
        }
    }
    pthread_mutex_unlock(&lock);
}

void timeline_cleanup(VkDevice device) {
    detach(device, VK_NULL_HANDLE);
}

static void VKAPI_CALL destroy_semaphore(VkDevice device, VkSemaphore sem,
                                          const VkAllocationCallbacks *alloc) {
    struct timeline_dispatch table = timeline_device(device);
    if (sem && table.emulate)
        detach(device, sem);
    table.destroy(device, sem, alloc);
}

static VkResult VKAPI_CALL create_semaphore(VkDevice device, const VkSemaphoreCreateInfo *info,
        const VkAllocationCallbacks *alloc, VkSemaphore *sem) {
    struct timeline_dispatch table = timeline_device(device);
    const VkSemaphoreTypeCreateInfo *type = timeline_type(info->pNext);
    if (!table.emulate || !type)
        return table.create(device, info, alloc, sem);

    const VkExportSemaphoreCreateInfo *ex = NULL;
    for (const VkBaseInStructure *n = info->pNext; n; n = n->pNext) {
        if (n->sType == VK_STRUCTURE_TYPE_EXPORT_SEMAPHORE_CREATE_INFO)
            ex = (const VkExportSemaphoreCreateInfo *)n;
        else if (n->sType != VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO)
            return table.create(device, info, alloc, sem);
    }
    if (!ex || ex->handleTypes != VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_OPAQUE_FD_BIT)
        return table.create(device, info, alloc, sem);

    struct member *m = calloc(1, sizeof(*m));
    struct payload *p = calloc(1, sizeof(*p));
    if (!m || !p) {
        free(m);
        free(p);
        return VK_ERROR_OUT_OF_HOST_MEMORY;
    }

    VkSemaphoreTypeCreateInfo native_type = *type;
    native_type.pNext = NULL;
    VkSemaphoreCreateInfo local = *info;
    local.pNext = &native_type;
    struct stat st;
    p->fd = memfd_create("lunet-kmt", MFD_CLOEXEC);
    VkResult rc = VK_ERROR_TOO_MANY_OBJECTS;
    if (p->fd >= 0 && !fstat(p->fd, &st))
        rc = table.create(device, &local, alloc, sem);
    if (rc != VK_SUCCESS) {
        if (p->fd >= 0)
            close(p->fd);
        free(p);
        free(m);
        return rc;
    }
    p->fs = st.st_dev;
    p->inode = st.st_ino;
    p->value = type->initialValue;
    p->refs = 1;
    pthread_mutex_lock(&lock);
    *m = (struct member){device, *sem, table.signal, p, members};
    members = m;
    pthread_mutex_unlock(&lock);
    return VK_SUCCESS;
}

static VkResult VKAPI_CALL export_fd(VkDevice device, const VkSemaphoreGetFdInfoKHR *info, int *fd) {
    struct timeline_dispatch table = timeline_device(device);
    if (table.emulate && info->handleType == VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_OPAQUE_FD_BIT) {
        pthread_mutex_lock(&lock);
        struct member *m = lookup(device, info->semaphore);
        if (m) {
            *fd = fcntl(m->payload->fd, F_DUPFD_CLOEXEC, 0);
            pthread_mutex_unlock(&lock);
            return *fd < 0 ? VK_ERROR_TOO_MANY_OBJECTS : VK_SUCCESS;
        }
        pthread_mutex_unlock(&lock);
    }
    return table.get_fd ? table.get_fd(device, info, fd) : VK_ERROR_EXTENSION_NOT_PRESENT;
}

static VkResult attach(VkDevice device, VkSemaphore sem, PFN_vkSignalSemaphore signal,
                       struct payload *p) {
    if (p->error != VK_SUCCESS)
        return p->error;
    struct member *dst = lookup(device, sem);
    if (dst && dst->payload == p)
        return VK_SUCCESS;
    /* DXVK may first create an exportable timeline at zero for an import.
     * A native counter already ahead of the incoming payload cannot be reset. */
    uint64_t previous = dst ? dst->payload->value : 0;
    if (previous > p->value)
        return VK_ERROR_INVALID_EXTERNAL_HANDLE;
    struct member *m = dst ? dst : calloc(1, sizeof(*m));
    if (!m)
        return VK_ERROR_OUT_OF_HOST_MEMORY;
    if (previous < p->value) {
        VkSemaphoreSignalInfo sync = {
            .sType = VK_STRUCTURE_TYPE_SEMAPHORE_SIGNAL_INFO,
            .semaphore = sem, .value = p->value,
        };
        VkResult rc = signal(device, &sync);
        if (rc != VK_SUCCESS) {
            if (!dst)
                free(m);
            return rc;
        }
    }
    if (dst) {
        release(dst->payload);
        dst->payload = p;
    } else {
        *m = (struct member){device, sem, signal, p, members};
        members = m;
    }
    p->refs++;
    return VK_SUCCESS;
}

static VkResult VKAPI_CALL import_fd(VkDevice device, const VkImportSemaphoreFdInfoKHR *info) {
    struct timeline_dispatch table = timeline_device(device);
    struct stat st;
    if (table.emulate && info->handleType == VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_OPAQUE_FD_BIT &&
        !info->flags && !fstat(info->fd, &st)) {
        pthread_mutex_lock(&lock);
        for (struct member *m = members; m; m = m->next) {
            struct payload *p = m->payload;
            if (p->fs != st.st_dev || p->inode != st.st_ino)
                continue;
            VkResult rc = attach(device, info->semaphore, table.signal, p);
            pthread_mutex_unlock(&lock);
            if (rc == VK_SUCCESS)
                close(info->fd); /* Only a successful import consumes the caller's fd. */
            return rc;
        }
        pthread_mutex_unlock(&lock);
    }
    return table.import_fd ? table.import_fd(device, info) : VK_ERROR_EXTENSION_NOT_PRESENT;
}

static VkResult VKAPI_CALL signal_semaphore(VkDevice device, const VkSemaphoreSignalInfo *info) {
    struct timeline_dispatch table = timeline_device(device);
    if (table.emulate) {
        pthread_mutex_lock(&lock);
        struct member *source = lookup(device, info->semaphore);
        if (source) {
            struct payload *p = source->payload;
            VkResult rc = p->error;
            for (struct member *m = members; m && rc == VK_SUCCESS; m = m->next) {
                if (m->payload != p)
                    continue;
                VkSemaphoreSignalInfo copy = *info;
                copy.semaphore = m->sem;
                rc = m->signal(m->device, &copy);
            }
            if (rc == VK_SUCCESS)
                p->value = info->value;
            else
                p->error = rc; /* A partially advanced group can no longer be used. */
            pthread_mutex_unlock(&lock);
            return rc;
        }
        pthread_mutex_unlock(&lock);
    }
    return table.signal ? table.signal(device, info) : VK_ERROR_FEATURE_NOT_PRESENT;
}

PFN_vkVoidFunction timeline_proc(const char *name, bool physical, bool device) {
    if (!enabled())
        return NULL;
    if (physical && (!strcmp(name, "vkGetPhysicalDeviceExternalSemaphoreProperties") ||
                     !strcmp(name, "vkGetPhysicalDeviceExternalSemaphorePropertiesKHR")))
        return (PFN_vkVoidFunction)get_properties;
    if (!device)
        return NULL;
    if (!strcmp(name, "vkCreateSemaphore")) return (PFN_vkVoidFunction)create_semaphore;
    if (!strcmp(name, "vkDestroySemaphore")) return (PFN_vkVoidFunction)destroy_semaphore;
    if (!strcmp(name, "vkGetSemaphoreFdKHR")) return (PFN_vkVoidFunction)export_fd;
    if (!strcmp(name, "vkImportSemaphoreFdKHR")) return (PFN_vkVoidFunction)import_fd;
    if (!strcmp(name, "vkSignalSemaphore") || !strcmp(name, "vkSignalSemaphoreKHR"))
        return (PFN_vkVoidFunction)signal_semaphore;
    return NULL;
}
