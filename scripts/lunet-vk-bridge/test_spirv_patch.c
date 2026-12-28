/* SPDX-License-Identifier: MIT
 *
 * Host unit test for `spirv_patch.c` (ClipDistance / CullDistance neutralizer).
 */
#include "spirv_patch.h"

#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static bool has_cap(const uint32_t *w, size_t n, uint32_t cap) {
    for (size_t p = 5; p < n; ) {
        uint16_t op = (uint16_t)(w[p] & 0xFFFFu);
        uint16_t cnt = (uint16_t)(w[p] >> 16);
        assert(cnt > 0 && p + cnt <= n);
        if (op == 17u && cnt >= 2 && w[p + 1] == cap) return true;
        p += cnt;
    }
    return false;
}

static bool has_builtin(const uint32_t *w, size_t n, uint32_t bi) {
    for (size_t p = 5; p < n; ) {
        uint16_t op = (uint16_t)(w[p] & 0xFFFFu);
        uint16_t cnt = (uint16_t)(w[p] >> 16);
        assert(cnt > 0 && p + cnt <= n);
        if (op == 71u && cnt >= 4 && w[p + 2] == 11u && w[p + 3] == bi) return true;
        if (op == 72u && cnt >= 5 && w[p + 3] == 11u && w[p + 4] == bi) return true;
        p += cnt;
    }
    return false;
}

static void verify_well_formed(const uint32_t *w, size_t n) {
    assert(n >= 5);
    assert(w[0] == 0x07230203u);
    uint32_t bound = w[3];
    size_t p = 5;
    while (p < n) {
        uint16_t cnt = (uint16_t)(w[p] >> 16);
        assert(cnt > 0 && p + cnt <= n);
        uint16_t op = (uint16_t)(w[p] & 0xFFFFu);
        if (op == 32u || op == 30u) assert(w[p + 1] < bound);
        if (op == 59u || op == 43u || op == 65u) assert(w[p + 2] < bound);
        p += cnt;
    }
    assert(p == n);
}

static uint32_t *read_file_u32(const char *path, size_t *out_words) {
    FILE *f = fopen(path, "rb");
    if (!f) return NULL;
    fseek(f, 0, SEEK_END);
    long sz = ftell(f);
    fseek(f, 0, SEEK_SET);
    if (sz <= 0 || (sz % 4) != 0) { fclose(f); return NULL; }
    uint32_t *buf = (uint32_t *)malloc((size_t)sz);
    assert(buf && fread(buf, 1, (size_t)sz, f) == (size_t)sz);
    fclose(f);
    *out_words = (size_t)sz / 4;
    return buf;
}

static void write_file_u32(const char *path, const uint32_t *w, size_t n) {
    FILE *f = fopen(path, "wb");
    assert(f != NULL);
    assert(fwrite(w, 4, n, f) == n);
    fclose(f);
}

/* Test 1: Synthetic standalone Output BuiltIn ClipDistance */
static void test_standalone(void) {
    const uint32_t mod[] = {
        0x07230203u, 0x00010000u, 0, 12, 0,
        (2u << 16) | 17u, 1u,                    /* OpCapability Shader */
        (2u << 16) | 17u, 32u,                   /* OpCapability ClipDistance */
        (3u << 16) | 14u, 0u, 1u,                /* OpMemoryModel Logical GLSL450 */
        (6u << 16) | 15u, 0u, 1u, 0x6E69616Du, 0u, 8u, /* OpEntryPoint Vertex %1 "main" %8 */
        (4u << 16) | 71u, 8u, 11u, 3u,           /* OpDecorate %8 BuiltIn ClipDistance */
        (2u << 16) | 19u, 2u,                    /* OpTypeVoid %2 */
        (3u << 16) | 33u, 3u, 2u,                /* OpTypeFunction %3 %2 */
        (3u << 16) | 22u, 4u, 32u,               /* OpTypeFloat %4 32 */
        (4u << 16) | 21u, 5u, 32u, 0u,           /* OpTypeInt %5 32 0 */
        (4u << 16) | 43u, 5u, 6u, 2u,            /* OpConstant %5 %6 2 */
        (4u << 16) | 28u, 7u, 4u, 6u,            /* OpTypeArray %7 %4 %6 */
        (4u << 16) | 32u, 9u, 3u, 7u,            /* OpTypePointer %9 Output %7 */
        (4u << 16) | 59u, 9u, 8u, 3u,            /* OpVariable %9 %8 Output */
        (4u << 16) | 32u, 10u, 3u, 4u,           /* OpTypePointer %10 Output %4 */
        (4u << 16) | 43u, 5u, 11u, 0u,           /* OpConstant %5 %11 0 */
        (5u << 16) | 54u, 2u, 1u, 0u, 3u,        /* OpFunction %2 %1 None %3 */
        (2u << 16) | 248u, 11u,                  /* dummy label skipped? use valid id */
        (1u << 16) | 253u,                       /* OpReturn */
        (1u << 16) | 56u                         /* OpFunctionEnd */
    };
    LunetSpirvPatchOpts opts = { .strip_clip_distance = true, .strip_cull_distance = true };
    uint32_t *out = NULL;
    size_t out_n = 0;
    bool patched = false;
    assert(lunet_spirv_patch(mod, sizeof(mod) / 4, &opts, &out, &out_n, &patched));
    assert(patched && out != NULL);
    verify_well_formed(out, out_n);
    assert(!has_cap(out, out_n, 32u));
    assert(!has_builtin(out, out_n, 3u));
    /* Check OpEntryPoint no longer lists %8 */
    bool found_ep = false;
    for (size_t p = 5; p < out_n; ) {
        uint16_t op = (uint16_t)(out[p] & 0xFFFFu);
        uint16_t cnt = (uint16_t)(out[p] >> 16);
        if (op == 15u) {
            found_ep = true;
            assert(cnt == 5u); /* %8 removed from interface list */
        }
        p += cnt;
    }
    assert(found_ep);
    free(out);
    printf("PASS: test_standalone\n");
}

/* Test 2: Passthrough when shader has no Clip/Cull */
static void test_passthrough(void) {
    const uint32_t mod[] = {
        0x07230203u, 0x00010000u, 0, 5, 0,
        (2u << 16) | 17u, 1u,
        (3u << 16) | 14u, 0u, 1u,
    };
    LunetSpirvPatchOpts opts = { .strip_clip_distance = true, .strip_cull_distance = true };
    uint32_t *out = NULL;
    size_t out_n = 0;
    bool patched = true;
    assert(lunet_spirv_patch(mod, sizeof(mod) / 4, &opts, &out, &out_n, &patched));
    assert(!patched && out == NULL && out_n == 0);
    printf("PASS: test_passthrough\n");
}

/* Test 3: Real glslangValidator-compiled shader with gl_PerVertex ClipDistance + CullDistance */
static void test_real_spv(const char *in_path, const char *out_path) {
    size_t n = 0;
    uint32_t *in_w = read_file_u32(in_path, &n);
    assert(in_w != NULL);
    assert(has_cap(in_w, n, 32u) || has_cap(in_w, n, 33u));

    LunetSpirvPatchOpts opts = { .strip_clip_distance = true, .strip_cull_distance = true };
    uint32_t *out = NULL;
    size_t out_n = 0;
    bool patched = false;
    assert(lunet_spirv_patch(in_w, n, &opts, &out, &out_n, &patched));
    assert(patched && out != NULL);
    verify_well_formed(out, out_n);
    assert(!has_cap(out, out_n, 32u));
    assert(!has_cap(out, out_n, 33u));
    assert(!has_builtin(out, out_n, 3u));
    assert(!has_builtin(out, out_n, 4u));
    if (out_path) write_file_u32(out_path, out, out_n);
    free(out);
    free(in_w);
    printf("PASS: test_real_spv (%s -> %zu words)\n", in_path, out_n);
}

static void test_mali_arith_shift(void) {
    const uint32_t mod[] = {
        0x07230203u, 0x00010000u, 0, 12, 0,
        (2u << 16) | 17u, 1u,                    /* OpCapability Shader */
        (3u << 16) | 14u, 0u, 1u,                /* OpMemoryModel Logical GLSL450 */
        (5u << 16) | 15u, 0u, 1u, 0x6E69616Du, 0u,
        (2u << 16) | 19u, 2u,                    /* OpTypeVoid %2 */
        (3u << 16) | 33u, 3u, 2u,                /* OpTypeFunction %3 %2 */
        (4u << 16) | 21u, 4u, 32u, 1u,           /* OpTypeInt %4 32 1 */
        (4u << 16) | 23u, 5u, 4u, 4u,            /* OpTypeVector %5 %4 4 */
        (4u << 16) | 43u, 4u, 6u, 0x80000000u,   /* OpConstant %4 %6 */
        (4u << 16) | 43u, 4u, 7u, 35u,           /* OpConstant %4 %7 (oob shift) */
        (7u << 16) | 44u, 5u, 8u, 6u, 6u, 6u, 6u,/* OpConstantComposite %5 %8 */
        (7u << 16) | 44u, 5u, 9u, 7u, 7u, 7u, 7u,/* OpConstantComposite %5 %9 */
        (5u << 16) | 54u, 2u, 1u, 0u, 3u,        /* OpFunction %2 %1 None %3 */
        (2u << 16) | 248u, 10u,                  /* OpLabel %10 */
        (5u << 16) | 202u, 4u, 10u, 6u, 7u,      /* OpShiftRightArithmetic %4 %10 %6 %7 */
        (5u << 16) | 202u, 5u, 11u, 8u, 9u,      /* OpShiftRightArithmetic %5 %11 %8 %9 */
        (1u << 16) | 253u,                       /* OpReturn */
        (1u << 16) | 56u                         /* OpFunctionEnd */
    };
    /* Disabled -> no-op */
    LunetSpirvPatchOpts off = { .fix_mali_arith_shift = false };
    uint32_t *out = NULL;
    size_t out_n = 0;
    bool patched = true;
    assert(lunet_spirv_patch(mod, sizeof(mod) / 4, &off, &out, &out_n, &patched));
    assert(!patched && out == NULL);

    /* Enabled -> inserts OpConstant 31, OpConstantComposite, and 2x OpBitwiseAnd */
    LunetSpirvPatchOpts on = { .fix_mali_arith_shift = true };
    assert(lunet_spirv_patch(mod, sizeof(mod) / 4, &on, &out, &out_n, &patched));
    assert(patched && out != NULL);
    verify_well_formed(out, out_n);
    assert(out[3] > 12u);
    int bitwise_and_count = 0;
    for (size_t p = 5; p < out_n; ) {
        uint16_t op = (uint16_t)(out[p] & 0xFFFFu);
        uint16_t cnt = (uint16_t)(out[p] >> 16);
        if (op == 199u) bitwise_and_count++;
        p += cnt;
    }
    assert(bitwise_and_count == 2);
    free(out);
    printf("PASS: test_mali_arith_shift\n");
}

static void test_mali_composite_const(void) {
    /*
     * Nested aggregate constant test:
     *   %1  = main function          %11 = OpConstantComposite %7 %10 %10 (nested mat2[2])
     *   %2  = f32                    %12 = OpTypePointer Private %7
     *   %3  = vec2                   %13 = OpVariable Private %12 %11 (initializer MUST keep %11)
     *   %4  = mat2                   %14 = OpTypePointer Function %7
     *   %5  = u32                    %15 = OpTypeVoid
     *   %6  = const u32 2            %16 = OpTypeFunction %15
     *   %7  = OpTypeArray %4 %6      %17 = OpLabel (entry)
     *   %8  = const f32 1.0          %18 = OpVariable Function %14 (must stay before Construct)
     *   %9  = OpConstantComposite vec2
     *   %10 = OpConstantComposite mat2
     */
    const uint32_t mod[] = {
        0x07230203u, 0x00010000u, 0, 20, 0,
        (2u << 16) | 17u, 1u,                    /* OpCapability Shader */
        (3u << 16) | 14u, 0u, 1u,                /* OpMemoryModel Logical GLSL450 */
        (5u << 16) | 15u, 0u, 1u, 0x6E69616Du, 0u,
        (2u << 16) | 19u, 15u,                   /* OpTypeVoid %15 */
        (3u << 16) | 33u, 16u, 15u,              /* OpTypeFunction %16 %15 */
        (3u << 16) | 22u, 2u, 32u,               /* OpTypeFloat %2 32 */
        (4u << 16) | 23u, 3u, 2u, 2u,            /* OpTypeVector %3 %2 2 */
        (4u << 16) | 24u, 4u, 3u, 2u,            /* OpTypeMatrix %4 %3 2 */
        (4u << 16) | 21u, 5u, 32u, 0u,           /* OpTypeInt %5 32 0 */
        (4u << 16) | 43u, 5u, 6u, 2u,            /* OpConstant %5 %6 2 */
        (4u << 16) | 28u, 7u, 4u, 6u,            /* OpTypeArray %7 %4 %6 */
        (4u << 16) | 43u, 2u, 8u, 0x3F800000u,   /* OpConstant %2 %8 1.0 */
        (5u << 16) | 44u, 3u, 9u, 8u, 8u,        /* OpConstantComposite vec2 %9 */
        (5u << 16) | 44u, 4u, 10u, 9u, 9u,       /* OpConstantComposite mat2 %10 */
        (5u << 16) | 44u, 7u, 11u, 10u, 10u,     /* OpConstantComposite array %11 */
        (4u << 16) | 32u, 12u, 6u, 7u,           /* OpTypePointer %12 Private %7 */
        (5u << 16) | 59u, 12u, 13u, 6u, 11u,     /* Global OpVariable %13 Private init=%11 */
        (4u << 16) | 32u, 14u, 7u, 7u,           /* OpTypePointer %14 Function %7 */
        (5u << 16) | 54u, 15u, 1u, 0u, 16u,      /* OpFunction %15 %1 None %16 */
        (2u << 16) | 248u, 17u,                  /* OpLabel %17 */
        (4u << 16) | 59u, 14u, 18u, 7u,          /* Local OpVariable %18 Function */
        (3u << 16) | 62u, 18u, 11u,              /* OpStore %18 %11 */
        (1u << 16) | 253u,                       /* OpReturn */
        (1u << 16) | 56u                         /* OpFunctionEnd */
    };

    /* Disabled -> no-op */
    LunetSpirvPatchOpts off = { .fix_mali_composite_const = false };
    uint32_t *out = NULL;
    size_t out_n = 0;
    bool patched = true;
    assert(lunet_spirv_patch(mod, sizeof(mod) / 4, &off, &out, &out_n, &patched));
    assert(!patched && out == NULL);

    /* Enabled -> materializes mat2 (%10) then mat2[2] (%11) AFTER Local OpVariable %18 */
    LunetSpirvPatchOpts on = { .fix_mali_composite_const = true };
    assert(lunet_spirv_patch(mod, sizeof(mod) / 4, &on, &out, &out_n, &patched));
    assert(patched && out != NULL);
    verify_well_formed(out, out_n);
    assert(out[3] == 22u); /* 2 new IDs: %20 (mat2) and %21 (array) */

    bool saw_global_init_11 = false;
    bool saw_func_var_before_construct = false;
    bool saw_func_var = false;
    int construct_count = 0;
    uint32_t construct_ids[4] = {0};
    uint32_t store_val = 0;
    bool in_func = false;
    for (size_t p = 5; p < out_n; ) {
        uint16_t op = (uint16_t)(out[p] & 0xFFFFu);
        uint16_t cnt = (uint16_t)(out[p] >> 16);
        if (op == 54u) in_func = true;
        if (!in_func && op == 59u && out[p + 2] == 13u && out[p + 4] == 11u) {
            saw_global_init_11 = true;
        }
        if (in_func && op == 59u && out[p + 2] == 18u) {
            saw_func_var = true;
            if (construct_count == 0) saw_func_var_before_construct = true;
        }
        if (in_func && op == 80u) {
            assert(cnt == 5u);
            construct_ids[construct_count++] = out[p + 2];
            if (construct_count == 1) {
                assert(out[p + 1] == 4u && out[p + 3] == 9u && out[p + 4] == 9u);
            } else if (construct_count == 2) {
                assert(out[p + 1] == 7u && out[p + 3] == construct_ids[0] && out[p + 4] == construct_ids[0]);
            }
        }
        if (in_func && op == 62u) {
            assert(saw_func_var);
            store_val = out[p + 2];
        }
        p += cnt;
    }
    assert(saw_global_init_11);
    assert(saw_func_var_before_construct);
    assert(construct_count == 2);
    assert(store_val == construct_ids[1] && store_val != 11u);
    free(out);
    printf("PASS: test_mali_composite_const\n");
}

int main(int argc, char **argv) {
    test_standalone();
    test_passthrough();
    test_mali_arith_shift();
    test_mali_composite_const();
    if (argc >= 2) {
        test_real_spv(argv[1], argc >= 3 ? argv[2] : NULL);
    }
    printf("ALL SPIRV_PATCH TESTS PASSED\n");
    return 0;
}
