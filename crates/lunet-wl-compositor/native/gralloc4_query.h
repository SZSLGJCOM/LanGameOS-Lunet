#ifndef LUNET_GRALLOC4_QUERY_H
#define LUNET_GRALLOC4_QUERY_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define LUNET_GRALLOC_MAX_PLANES 4

typedef struct lunet_gralloc_plane {
    uint64_t offset_in_bytes;
    uint64_t stride_in_bytes;
    uint64_t size_in_bytes;
    uint64_t width_in_samples;
    uint64_t height_in_samples;
} lunet_gralloc_plane;

typedef struct lunet_gralloc_meta {
    uint32_t width;
    uint32_t height;
    uint32_t fourcc;
    uint32_t _pad;
    uint64_t modifier;
    uint64_t alloc_size;
    uint64_t usage;
    uint32_t num_planes;
    uint32_t has_fourcc;
    uint32_t has_modifier;
    uint32_t has_alloc_size;
    lunet_gralloc_plane planes[LUNET_GRALLOC_MAX_PLANES];
} lunet_gralloc_meta;

/* Query GraphicBufferMapper / Gralloc4. native_handle is the live
 * AHardwareBuffer_getNativeHandle pointer. Returns 0 on success with
 * fourcc+modifier+alloc_size+at least one plane. Does not invent
 * modifiers or rewrite strides. */
int lunet_gralloc4_query(const void *native_handle, lunet_gralloc_meta *out);
const char *lunet_gralloc4_last_error(void);

#ifdef __cplusplus
}
#endif

#endif
