/* SPDX-License-Identifier: MIT
 *
 * Clean-room SPIR-V capability/decoration neutralizer for hosts lacking
 * Vulkan shaderClipDistance and/or shaderCullDistance.
 */
#ifndef LUNET_VK_BRIDGE_SPIRV_PATCH_H
#define LUNET_VK_BRIDGE_SPIRV_PATCH_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    bool strip_clip_distance;
    bool strip_cull_distance;
    bool fix_mali_arith_shift;
    bool fix_mali_composite_const;
} LunetSpirvPatchOpts;

/*
 * Inspects SPIR-V bytecode (`in_words`, `in_word_count`).
 * - If no patching is needed (or patching is disabled), sets `*out_words = NULL`,
 *   `*out_word_count = 0`, `*out_patched = false` and returns true.
 * - If patching is needed, allocates a new buffer via `malloc()` in `*out_words`
 *   with `*out_word_count` words, sets `*out_patched = true`, and returns true.
 *   Caller frees `*out_words`.
 * - Returns false only on malformed SPIR-V or OOM (caller may fall back to
 *   passing original SPIR-V to driver).
 */
bool lunet_spirv_patch(
    const uint32_t *in_words,
    size_t in_word_count,
    const LunetSpirvPatchOpts *opts,
    uint32_t **out_words,
    size_t *out_word_count,
    bool *out_patched);

#ifdef __cplusplus
}
#endif

#endif /* LUNET_VK_BRIDGE_SPIRV_PATCH_H */
