/* SPDX-License-Identifier: MIT
 *
 * Clean-room SPIR-V 1.0-1.6 word-stream patcher for shaderClipDistance and
 * shaderCullDistance neutralization on Vulkan hosts lacking those features.
 */
#include "spirv_patch.h"

#include <stdlib.h>
#include <string.h>

/* Standard Khronos SPIR-V numeric constants */
enum {
    SPV_MAGIC = 0x07230203u,

    SPV_OP_MEMBER_NAME              = 6u,
    SPV_OP_ENTRY_POINT              = 15u,
    SPV_OP_CAPABILITY               = 17u,
    SPV_OP_TYPE_INT                 = 21u,
    SPV_OP_TYPE_VECTOR              = 23u,
    SPV_OP_TYPE_MATRIX              = 24u,
    SPV_OP_TYPE_ARRAY               = 28u,
    SPV_OP_TYPE_STRUCT              = 30u,
    SPV_OP_TYPE_POINTER             = 32u,
    SPV_OP_CONSTANT                 = 43u,
    SPV_OP_CONSTANT_COMPOSITE       = 44u,
    SPV_OP_FUNCTION                 = 54u,
    SPV_OP_FUNCTION_PARAMETER       = 55u,
    SPV_OP_FUNCTION_END             = 56u,
    SPV_OP_FUNCTION_CALL            = 57u,
    SPV_OP_VARIABLE                 = 59u,
    SPV_OP_LOAD                     = 61u,
    SPV_OP_STORE                    = 62u,
    SPV_OP_COPY_MEMORY              = 63u,
    SPV_OP_ACCESS_CHAIN             = 65u,
    SPV_OP_IN_BOUNDS_ACCESS_CHAIN   = 66u,
    SPV_OP_DECORATE                 = 71u,
    SPV_OP_MEMBER_DECORATE          = 72u,
    SPV_OP_VECTOR_SHUFFLE           = 79u,
    SPV_OP_COMPOSITE_CONSTRUCT      = 80u,
    SPV_OP_COMPOSITE_EXTRACT        = 81u,
    SPV_OP_COMPOSITE_INSERT         = 82u,
    SPV_OP_BITWISE_AND              = 199u,
    SPV_OP_SHIFT_RIGHT_ARITHMETIC   = 202u,
    SPV_OP_PHI                      = 245u,
    SPV_OP_LOOP_MERGE               = 246u,
    SPV_OP_SELECTION_MERGE          = 247u,
    SPV_OP_LABEL                    = 248u,
    SPV_OP_BRANCH                   = 249u,
    SPV_OP_BRANCH_CONDITIONAL       = 250u,
    SPV_OP_SWITCH                   = 251u,
    SPV_OP_KILL                     = 252u,
    SPV_OP_RETURN                   = 253u,
    SPV_OP_RETURN_VALUE             = 254u,
    SPV_OP_UNREACHABLE              = 255u,
    SPV_OP_EXT_INST                 = 12u,
    SPV_OP_LINE                     = 8u,
    SPV_OP_NO_LINE                  = 317u,
    SPV_OP_PTR_ACCESS_CHAIN         = 67u,

    SPV_CAP_CLIP_DISTANCE           = 32u,
    SPV_CAP_CULL_DISTANCE           = 33u,

    SPV_STORAGE_INPUT               = 1u,
    SPV_STORAGE_OUTPUT              = 3u,
    SPV_STORAGE_PRIVATE             = 6u,

    SPV_DEC_BLOCK                   = 2u,
    SPV_DEC_BUILTIN                 = 11u,

    SPV_BUILTIN_CLIP_DISTANCE       = 3u,
    SPV_BUILTIN_CULL_DISTANCE       = 4u,
};

typedef struct {
    uint32_t *words;
    size_t len;
    size_t cap;
    bool oom;
} SpvOut;

static void spv_out_push(SpvOut *o, uint32_t w) {
    if (o->oom) return;
    if (o->len == o->cap) {
        size_t ncap = o->cap ? o->cap * 2 : 1024;
        uint32_t *p = (uint32_t *)realloc(o->words, ncap * sizeof(uint32_t));
        if (!p) { o->oom = true; return; }
        o->words = p;
        o->cap = ncap;
    }
    o->words[o->len++] = w;
}

static void spv_out_inst(SpvOut *o, uint16_t op, uint16_t count, const uint32_t *operands) {
    spv_out_push(o, ((uint32_t)count << 16) | (uint32_t)op);
    for (uint16_t i = 1; i < count; i++) {
        spv_out_push(o, operands[i - 1]);
    }
}

static inline bool is_target_builtin(uint32_t bi, const LunetSpirvPatchOpts *opts) {
    return (opts->strip_clip_distance && bi == SPV_BUILTIN_CLIP_DISTANCE) ||
           (opts->strip_cull_distance && bi == SPV_BUILTIN_CULL_DISTANCE);
}

static inline bool is_target_cap(uint32_t cap, const LunetSpirvPatchOpts *opts) {
    return (opts->strip_clip_distance && cap == SPV_CAP_CLIP_DISTANCE) ||
           (opts->strip_cull_distance && cap == SPV_CAP_CULL_DISTANCE);
}

typedef struct {
    uint32_t struct_id;
    uint32_t member_count;
    uint32_t kept_count;
    uint32_t *member_types;     /* [member_count] */
    uint8_t  *member_stripped;  /* [member_count] 0/1 */
    uint32_t *member_remap;     /* [member_count] new index if kept */
    uint32_t *priv_ptr_ids;     /* [member_count] new Private OpTypePointer id */
    uint32_t *priv_var_ids;     /* [member_count] new Private OpVariable id */
    bool      demote_whole_struct;
} StrippedStruct;

typedef struct {
    uint32_t old_const_id;
    uint32_t int_type_id;
    uint32_t new_val;
    uint32_t new_const_id;
} RemapConst;

static StrippedStruct *find_sstruct(StrippedStruct *arr, size_t n, uint32_t sid) {
    for (size_t i = 0; i < n; i++) {
        if (arr[i].struct_id == sid) return &arr[i];
    }
    return NULL;
}

/*
 * Mali SPIR-V hardening pass: clamp the shift operand of 32-bit scalar/vector
 * OpShiftRightArithmetic to `& 31` (`0x1f`) so out-of-range shift counts (which
 * are undefined in SPIR-V and miscompile on some Mali Valhall/CSF drivers) match
 * DXVK / D3D11 masked-shift semantics cleanly.
 */
static bool spv_pass_mali_arith_shift(
    const uint32_t *in_words,
    size_t in_word_count,
    uint32_t **out_words,
    size_t *out_word_count,
    bool *out_patched)
{
    *out_words = NULL;
    *out_word_count = 0;
    *out_patched = false;

    if (!in_words || in_word_count < 5 || in_words[0] != SPV_MAGIC)
        return false;

    uint32_t bound = in_words[3];
    if (bound == 0 || bound > (1u << 22))
        return false;

    uint8_t  *id_is_i32      = (uint8_t  *)calloc(bound, 1);
    uint8_t  *id_vec_len     = (uint8_t  *)calloc(bound, 1);
    uint32_t *id_vec_elem    = (uint32_t *)calloc(bound, sizeof(uint32_t));
    uint32_t *vec_mask_id    = (uint32_t *)calloc(bound, sizeof(uint32_t));
    if (!id_is_i32 || !id_vec_len || !id_vec_elem || !vec_mask_id) {
        free(id_is_i32); free(id_vec_len); free(id_vec_elem); free(vec_mask_id);
        return false;
    }

    size_t first_func_pos = in_word_count;
    uint32_t any_i32_ty = 0;
    bool needs_patch = false;

    for (size_t pos = 5; pos < in_word_count; ) {
        uint32_t w0 = in_words[pos];
        uint16_t op = (uint16_t)(w0 & 0xFFFFu);
        uint16_t cnt = (uint16_t)(w0 >> 16);
        if (cnt == 0 || pos + cnt > in_word_count) {
            free(id_is_i32); free(id_vec_len); free(id_vec_elem); free(vec_mask_id);
            return false;
        }
        if (op == SPV_OP_FUNCTION && first_func_pos == in_word_count) {
            first_func_pos = pos;
        } else if (op == SPV_OP_TYPE_INT && cnt >= 4) {
            uint32_t tid = in_words[pos + 1];
            if (tid < bound && in_words[pos + 2] == 32u) {
                id_is_i32[tid] = 1;
                if (any_i32_ty == 0 || in_words[pos + 3] == 0u) {
                    any_i32_ty = tid;
                }
            }
        } else if (op == SPV_OP_TYPE_VECTOR && cnt >= 4) {
            uint32_t vid = in_words[pos + 1];
            uint32_t ety = in_words[pos + 2];
            uint32_t vlen = in_words[pos + 3];
            if (vid < bound && ety < bound && id_is_i32[ety] && vlen >= 2u && vlen <= 4u) {
                id_vec_len[vid] = (uint8_t)vlen;
                id_vec_elem[vid] = ety;
            }
        } else if (op == SPV_OP_SHIFT_RIGHT_ARITHMETIC && cnt == 5) {
            uint32_t rty = in_words[pos + 1];
            if (rty < bound && (id_is_i32[rty] || id_vec_len[rty] > 0)) {
                needs_patch = true;
            }
        }
        pos += cnt;
    }

    if (!needs_patch || any_i32_ty == 0) {
        free(id_is_i32); free(id_vec_len); free(id_vec_elem); free(vec_mask_id);
        return true;
    }

    uint32_t next_id = bound;
    uint32_t mask_scalar_id = next_id++;

    /* Pre-allocate one OpConstantComposite ID per distinct i32 vector type used. */
    for (size_t pos = first_func_pos; pos < in_word_count; ) {
        uint32_t w0 = in_words[pos];
        uint16_t op = (uint16_t)(w0 & 0xFFFFu);
        uint16_t cnt = (uint16_t)(w0 >> 16);
        if (op == SPV_OP_SHIFT_RIGHT_ARITHMETIC && cnt == 5) {
            uint32_t rty = in_words[pos + 1];
            if (rty < bound && id_vec_len[rty] > 0 && vec_mask_id[rty] == 0) {
                vec_mask_id[rty] = next_id++;
            }
        }
        pos += cnt;
    }

    SpvOut out = {0};
    for (size_t i = 0; i < 5; i++) spv_out_push(&out, in_words[i]);
    out.words[3] = next_id; /* patched below after final next_id */

    bool inserted_consts = false;
    for (size_t pos = 5; pos < in_word_count; ) {
        if (!inserted_consts && pos >= first_func_pos) {
            inserted_consts = true;
            uint32_t c_ops[3] = { any_i32_ty, mask_scalar_id, 31u };
            spv_out_inst(&out, SPV_OP_CONSTANT, 4, c_ops);
            for (uint32_t vid = 0; vid < bound; vid++) {
                if (vec_mask_id[vid] != 0) {
                    uint8_t vlen = id_vec_len[vid];
                    uint32_t vc_ops[6] = {
                        vid, vec_mask_id[vid],
                        mask_scalar_id, mask_scalar_id, mask_scalar_id, mask_scalar_id
                    };
                    spv_out_inst(&out, SPV_OP_CONSTANT_COMPOSITE, (uint16_t)(3u + vlen), vc_ops);
                }
            }
        }

        uint32_t w0 = in_words[pos];
        uint16_t op = (uint16_t)(w0 & 0xFFFFu);
        uint16_t cnt = (uint16_t)(w0 >> 16);

        if (op == SPV_OP_SHIFT_RIGHT_ARITHMETIC && cnt == 5) {
            uint32_t rty = in_words[pos + 1];
            uint32_t rid = in_words[pos + 2];
            uint32_t base = in_words[pos + 3];
            uint32_t shift = in_words[pos + 4];
            if (rty < bound && (id_is_i32[rty] || id_vec_len[rty] > 0)) {
                uint32_t mask_id = id_is_i32[rty] ? mask_scalar_id : vec_mask_id[rty];
                uint32_t clamped_id = next_id++;
                uint32_t and_ops[4] = { rty, clamped_id, shift, mask_id };
                spv_out_inst(&out, SPV_OP_BITWISE_AND, 5, and_ops);
                uint32_t sra_ops[4] = { rty, rid, base, clamped_id };
                spv_out_inst(&out, SPV_OP_SHIFT_RIGHT_ARITHMETIC, 5, sra_ops);
                pos += cnt;
                continue;
            }
        }

        for (uint16_t k = 0; k < cnt; k++) spv_out_push(&out, in_words[pos + k]);
        pos += cnt;
    }

    if (!inserted_consts) {
        uint32_t c_ops[3] = { any_i32_ty, mask_scalar_id, 31u };
        spv_out_inst(&out, SPV_OP_CONSTANT, 4, c_ops);
    }

    free(id_is_i32); free(id_vec_len); free(id_vec_elem); free(vec_mask_id);
    if (out.oom) {
        free(out.words);
        return false;
    }
    out.words[3] = next_id;
    *out_words = out.words;
    *out_word_count = out.len;
    *out_patched = true;
    return true;
}

typedef struct {
    const uint8_t  *id_is_agg_const;
    const uint32_t *const_pos;
    const uint32_t *const_cnt;
    const uint32_t *in_words;
    uint32_t        bound;
    uint32_t       *cur_ssa_id;
    uint32_t       *next_id;
    uint32_t       *mat_cids;
    uint32_t        mat_len;
    uint32_t        mat_cap;
    bool            failed;
} MaliCompCtx;

static void mali_comp_materialize(MaliCompCtx *m, uint32_t cid, int depth) {
    if (m->failed || depth > 16 || cid >= m->bound || !m->id_is_agg_const[cid])
        return;
    if (m->cur_ssa_id[cid] != 0)
        return;
    uint32_t pos = m->const_pos[cid];
    uint32_t cnt = m->const_cnt[cid];
    if (pos == 0 || cnt < 3) {
        m->failed = true;
        return;
    }
    for (uint32_t k = 3; k < cnt; k++) {
        uint32_t elem = m->in_words[pos + k];
        if (elem < m->bound && m->id_is_agg_const[elem]) {
            mali_comp_materialize(m, elem, depth + 1);
            if (m->failed) return;
        }
    }
    if (m->mat_len == m->mat_cap) {
        uint32_t nc = m->mat_cap ? m->mat_cap * 2u : 16u;
        uint32_t *p = (uint32_t *)realloc(m->mat_cids, (size_t)nc * sizeof(uint32_t));
        if (!p) { m->failed = true; return; }
        m->mat_cids = p;
        m->mat_cap = nc;
    }
    m->cur_ssa_id[cid] = (*m->next_id)++;
    m->mat_cids[m->mat_len++] = cid;
}

static void spv_walk_value_operands(
    uint32_t *inst,
    uint16_t cnt,
    uint16_t op,
    void (*cb)(void *ctx, uint32_t *wptr),
    void *ctx)
{
    switch (op) {
    case SPV_OP_FUNCTION:
    case SPV_OP_FUNCTION_PARAMETER:
    case SPV_OP_FUNCTION_END:
    case SPV_OP_LABEL:
    case SPV_OP_VARIABLE:
    case SPV_OP_LINE:
    case SPV_OP_NO_LINE:
    case SPV_OP_LOOP_MERGE:
    case SPV_OP_SELECTION_MERGE:
    case SPV_OP_BRANCH:
    case SPV_OP_BRANCH_CONDITIONAL:
    case SPV_OP_SWITCH:
    case SPV_OP_KILL:
    case SPV_OP_RETURN:
    case SPV_OP_UNREACHABLE:
    case SPV_OP_DECORATE:
    case SPV_OP_MEMBER_DECORATE:
        return;
    case SPV_OP_STORE:
    case SPV_OP_COPY_MEMORY:
        if (cnt > 1) cb(ctx, &inst[1]);
        if (cnt > 2) cb(ctx, &inst[2]);
        return;
    case SPV_OP_RETURN_VALUE:
        if (cnt > 1) cb(ctx, &inst[1]);
        return;
    case SPV_OP_LOAD:
    case SPV_OP_COMPOSITE_EXTRACT:
        if (cnt > 3) cb(ctx, &inst[3]);
        return;
    case SPV_OP_COMPOSITE_INSERT:
    case SPV_OP_VECTOR_SHUFFLE:
        if (cnt > 3) cb(ctx, &inst[3]);
        if (cnt > 4) cb(ctx, &inst[4]);
        return;
    case SPV_OP_EXT_INST:
        for (uint16_t k = 5; k < cnt; k++) cb(ctx, &inst[k]);
        return;
    case SPV_OP_PHI:
        for (uint16_t k = 3; k + 1 < cnt; k += 2) cb(ctx, &inst[k]);
        return;
    case SPV_OP_FUNCTION_CALL:
        for (uint16_t k = 4; k < cnt; k++) cb(ctx, &inst[k]);
        return;
    default:
        for (uint16_t k = 3; k < cnt; k++) cb(ctx, &inst[k]);
        return;
    }
}

static void mali_comp_scan_cb(void *vctx, uint32_t *wptr) {
    MaliCompCtx *m = (MaliCompCtx *)vctx;
    uint32_t id = *wptr;
    if (id < m->bound && m->id_is_agg_const[id]) {
        mali_comp_materialize(m, id, 0);
    }
}

typedef struct {
    uint32_t        bound;
    const uint32_t *cur_ssa_id;
} MaliCompRewriteCtx;

static void mali_comp_rewrite_cb(void *vctx, uint32_t *wptr) {
    MaliCompRewriteCtx *r = (MaliCompRewriteCtx *)vctx;
    uint32_t id = *wptr;
    if (id < r->bound && r->cur_ssa_id[id] != 0) {
        *wptr = r->cur_ssa_id[id];
    }
}

/*
 * Mali SPIR-V hardening pass: materialize aggregate OpConstantComposite
 * constants (OpTypeArray / OpTypeMatrix / OpTypeStruct) as local
 * OpCompositeConstruct SSA values inside functions that reference them so
 * Mali Valhall shader compilers do not fail or mis-index constant arrays/structs.
 * Global OpVariable initializers and OpConstantComposite declarations stay untouched.
 */
static bool spv_pass_mali_composite_const(
    const uint32_t *in_words,
    size_t in_word_count,
    uint32_t **out_words,
    size_t *out_word_count,
    bool *out_patched)
{
    *out_words = NULL;
    *out_word_count = 0;
    *out_patched = false;

    if (!in_words || in_word_count < 5 || in_words[0] != SPV_MAGIC)
        return false;

    uint32_t bound = in_words[3];
    if (bound == 0 || bound > (1u << 22))
        return false;

    uint8_t  *id_is_agg_type  = (uint8_t  *)calloc(bound, 1);
    uint8_t  *id_is_agg_const = (uint8_t  *)calloc(bound, 1);
    uint32_t *const_pos       = (uint32_t *)calloc(bound, sizeof(uint32_t));
    uint32_t *const_cnt       = (uint32_t *)calloc(bound, sizeof(uint32_t));
    uint32_t *cur_ssa_id      = (uint32_t *)calloc(bound, sizeof(uint32_t));
    if (!id_is_agg_type || !id_is_agg_const || !const_pos || !const_cnt || !cur_ssa_id) {
        free(id_is_agg_type); free(id_is_agg_const);
        free(const_pos); free(const_cnt); free(cur_ssa_id);
        return false;
    }

    size_t first_func_pos = in_word_count;
    bool has_agg_consts = false;
    for (size_t pos = 5; pos < in_word_count; ) {
        uint32_t w0 = in_words[pos];
        uint16_t op = (uint16_t)(w0 & 0xFFFFu);
        uint16_t cnt = (uint16_t)(w0 >> 16);
        if (cnt == 0 || pos + cnt > in_word_count) {
            free(id_is_agg_type); free(id_is_agg_const);
            free(const_pos); free(const_cnt); free(cur_ssa_id);
            return false;
        }
        if (op == SPV_OP_FUNCTION && first_func_pos == in_word_count) {
            first_func_pos = pos;
        } else if ((op == SPV_OP_TYPE_MATRIX || op == SPV_OP_TYPE_ARRAY || op == SPV_OP_TYPE_STRUCT) && cnt >= 2) {
            uint32_t tid = in_words[pos + 1];
            if (tid < bound) id_is_agg_type[tid] = 1;
        } else if (op == SPV_OP_CONSTANT_COMPOSITE && cnt >= 3) {
            uint32_t rty = in_words[pos + 1];
            uint32_t rid = in_words[pos + 2];
            if (rty < bound && rid < bound && id_is_agg_type[rty]) {
                id_is_agg_const[rid] = 1;
                const_pos[rid] = (uint32_t)pos;
                const_cnt[rid] = cnt;
                has_agg_consts = true;
            }
        }
        pos += cnt;
    }

    if (!has_agg_consts || first_func_pos >= in_word_count) {
        free(id_is_agg_type); free(id_is_agg_const);
        free(const_pos); free(const_cnt); free(cur_ssa_id);
        return true;
    }

    uint32_t next_id = bound;
    MaliCompCtx mctx = {
        .id_is_agg_const = id_is_agg_const,
        .const_pos = const_pos,
        .const_cnt = const_cnt,
        .in_words = in_words,
        .bound = bound,
        .cur_ssa_id = cur_ssa_id,
        .next_id = &next_id,
        .mat_cids = NULL,
        .mat_len = 0,
        .mat_cap = 0,
        .failed = false,
    };

    SpvOut out = {0};
    for (size_t i = 0; i < first_func_pos; i++) spv_out_push(&out, in_words[i]);

    bool patched_any = false;
    uint32_t inst_scratch[64];

    for (size_t pos = first_func_pos; pos < in_word_count; ) {
        uint32_t w0 = in_words[pos];
        uint16_t op = (uint16_t)(w0 & 0xFFFFu);
        uint16_t cnt = (uint16_t)(w0 >> 16);
        if (op != SPV_OP_FUNCTION) {
            for (uint16_t k = 0; k < cnt; k++) spv_out_push(&out, in_words[pos + k]);
            pos += cnt;
            continue;
        }

        size_t func_start = pos;
        size_t func_end = pos;
        size_t insert_pos = 0;
        bool in_entry_vars = false;
        mctx.mat_len = 0;

        for (size_t fp = func_start; fp < in_word_count; ) {
            uint32_t fw0 = in_words[fp];
            uint16_t fop = (uint16_t)(fw0 & 0xFFFFu);
            uint16_t fcnt = (uint16_t)(fw0 >> 16);
            if (insert_pos == 0 && fop == SPV_OP_LABEL) {
                insert_pos = fp + fcnt;
                in_entry_vars = true;
            } else if (in_entry_vars) {
                if (fop == SPV_OP_VARIABLE) {
                    insert_pos = fp + fcnt;
                } else {
                    in_entry_vars = false;
                }
            }
            if (fcnt <= 64u) {
                memcpy(inst_scratch, &in_words[fp], (size_t)fcnt * sizeof(uint32_t));
                spv_walk_value_operands(inst_scratch, fcnt, fop, mali_comp_scan_cb, &mctx);
            } else {
                uint32_t *dyn = (uint32_t *)malloc((size_t)fcnt * sizeof(uint32_t));
                if (!dyn) { mctx.failed = true; break; }
                memcpy(dyn, &in_words[fp], (size_t)fcnt * sizeof(uint32_t));
                spv_walk_value_operands(dyn, fcnt, fop, mali_comp_scan_cb, &mctx);
                free(dyn);
            }
            if (mctx.failed) break;
            fp += fcnt;
            if (fop == SPV_OP_FUNCTION_END) {
                func_end = fp;
                break;
            }
        }
        if (mctx.failed || func_end == func_start) {
            out.oom = true;
            break;
        }

        if (mctx.mat_len == 0 || insert_pos == 0) {
            for (size_t fp = func_start; fp < func_end; fp++) spv_out_push(&out, in_words[fp]);
        } else {
            patched_any = true;
            for (size_t fp = func_start; fp < insert_pos; fp++) spv_out_push(&out, in_words[fp]);

            /* Materialize bottom-up OpCompositeConstruct instructions cleanly after Function OpVariables. */
            for (uint32_t mi = 0; mi < mctx.mat_len; mi++) {
                uint32_t cid = mctx.mat_cids[mi];
                uint32_t cpos = const_pos[cid];
                uint16_t ccnt = (uint16_t)const_cnt[cid];
                uint32_t rty = in_words[cpos + 1];
                spv_out_push(&out, ((uint32_t)ccnt << 16) | SPV_OP_COMPOSITE_CONSTRUCT);
                spv_out_push(&out, rty);
                spv_out_push(&out, cur_ssa_id[cid]);
                for (uint16_t k = 3; k < ccnt; k++) {
                    uint32_t elem = in_words[cpos + k];
                    if (elem < bound && cur_ssa_id[elem] != 0) elem = cur_ssa_id[elem];
                    spv_out_push(&out, elem);
                }
            }

            MaliCompRewriteCtx rctx = { .bound = bound, .cur_ssa_id = cur_ssa_id };
            for (size_t fp = insert_pos; fp < func_end; ) {
                uint32_t fw0 = in_words[fp];
                uint16_t fop = (uint16_t)(fw0 & 0xFFFFu);
                uint16_t fcnt = (uint16_t)(fw0 >> 16);
                if (fcnt <= 64u) {
                    memcpy(inst_scratch, &in_words[fp], (size_t)fcnt * sizeof(uint32_t));
                    spv_walk_value_operands(inst_scratch, fcnt, fop, mali_comp_rewrite_cb, &rctx);
                    for (uint16_t k = 0; k < fcnt; k++) spv_out_push(&out, inst_scratch[k]);
                } else {
                    uint32_t *dyn = (uint32_t *)malloc((size_t)fcnt * sizeof(uint32_t));
                    if (!dyn) { out.oom = true; break; }
                    memcpy(dyn, &in_words[fp], (size_t)fcnt * sizeof(uint32_t));
                    spv_walk_value_operands(dyn, fcnt, fop, mali_comp_rewrite_cb, &rctx);
                    for (uint16_t k = 0; k < fcnt; k++) spv_out_push(&out, dyn[k]);
                    free(dyn);
                }
                fp += fcnt;
            }
        }

        for (uint32_t mi = 0; mi < mctx.mat_len; mi++) {
            cur_ssa_id[mctx.mat_cids[mi]] = 0;
        }
        if (out.oom) break;
        pos = func_end;
    }

    free(mctx.mat_cids);
    free(id_is_agg_type); free(id_is_agg_const);
    free(const_pos); free(const_cnt); free(cur_ssa_id);

    if (out.oom) {
        free(out.words);
        return false;
    }
    if (!patched_any) {
        free(out.words);
        return true;
    }
    out.words[3] = next_id;
    *out_words = out.words;
    *out_word_count = out.len;
    *out_patched = true;
    return true;
}

static bool spv_pass_clip_cull(
    const uint32_t *in_words,
    size_t in_word_count,
    const LunetSpirvPatchOpts *opts,
    uint32_t **out_words,
    size_t *out_word_count,
    bool *out_patched)
{
    if (!out_words || !out_word_count || !out_patched) return false;
    *out_words = NULL;
    *out_word_count = 0;
    *out_patched = false;

    if (!opts || (!opts->strip_clip_distance && !opts->strip_cull_distance))
        return true;
    if (!in_words || in_word_count < 5 || in_words[0] != SPV_MAGIC)
        return false;

    uint32_t bound = in_words[3];
    if (bound == 0 || bound > (1u << 22)) /* 4M ID sanity cap */
        return false;

    /* Quick scan: does this shader even touch ClipDistance / CullDistance? */
    bool needs_patch = false;
    for (size_t pos = 5; pos < in_word_count; ) {
        uint32_t w0 = in_words[pos];
        uint16_t op = (uint16_t)(w0 & 0xFFFFu);
        uint16_t cnt = (uint16_t)(w0 >> 16);
        if (cnt == 0 || pos + cnt > in_word_count) return false;

        if (op == SPV_OP_CAPABILITY && cnt >= 2 && is_target_cap(in_words[pos + 1], opts)) {
            needs_patch = true;
        } else if (op == SPV_OP_DECORATE && cnt >= 4 &&
                   in_words[pos + 2] == SPV_DEC_BUILTIN &&
                   is_target_builtin(in_words[pos + 3], opts)) {
            needs_patch = true;
        } else if (op == SPV_OP_MEMBER_DECORATE && cnt >= 5 &&
                   in_words[pos + 3] == SPV_DEC_BUILTIN &&
                   is_target_builtin(in_words[pos + 4], opts)) {
            needs_patch = true;
        }
        pos += cnt;
    }

    if (!needs_patch) return true;

    /* Per-ID metadata arrays indexed by [0..bound-1] */
    uint8_t  *id_is_ptr         = (uint8_t  *)calloc(bound, 1);
    uint32_t *ptr_storage       = (uint32_t *)calloc(bound, sizeof(uint32_t));
    uint32_t *ptr_pointee       = (uint32_t *)calloc(bound, sizeof(uint32_t));
    uint32_t *ptr_priv_clone    = (uint32_t *)calloc(bound, sizeof(uint32_t));

    uint8_t  *id_is_var         = (uint8_t  *)calloc(bound, 1);
    uint32_t *var_ptr_type      = (uint32_t *)calloc(bound, sizeof(uint32_t));
    uint32_t *var_storage       = (uint32_t *)calloc(bound, sizeof(uint32_t));

    uint8_t  *id_is_int_const   = (uint8_t  *)calloc(bound, 1);
    uint32_t *const_type        = (uint32_t *)calloc(bound, sizeof(uint32_t));
    uint32_t *const_val         = (uint32_t *)calloc(bound, sizeof(uint32_t));
    uint8_t  *id_is_int_type    = (uint8_t  *)calloc(bound, 1);

    uint8_t  *id_demoted_var    = (uint8_t  *)calloc(bound, 1);
    uint8_t  *id_demoted_ptrval = (uint8_t  *)calloc(bound, 1);

    StrippedStruct *sstructs = NULL;
    size_t n_sstructs = 0, cap_sstructs = 0;
    RemapConst *rconsts = NULL;
    size_t n_rconsts = 0, cap_rconsts = 0;
    SpvOut out = {0};
    bool ok = false;

    if (!id_is_ptr || !ptr_storage || !ptr_pointee || !ptr_priv_clone ||
        !id_is_var || !var_ptr_type || !var_storage ||
        !id_is_int_const || !const_type || !const_val || !id_is_int_type ||
        !id_demoted_var || !id_demoted_ptrval) {
        goto cleanup;
    }

    uint32_t next_id = bound;

    /* Pass 1A: Collect types, structs, pointers, variables, constants, decorations */
    for (size_t pos = 5; pos < in_word_count; ) {
        uint32_t w0 = in_words[pos];
        uint16_t op = (uint16_t)(w0 & 0xFFFFu);
        uint16_t cnt = (uint16_t)(w0 >> 16);

        if (op == SPV_OP_DECORATE && cnt >= 4) {
            uint32_t target = in_words[pos + 1];
            uint32_t dec = in_words[pos + 2];
            uint32_t val = in_words[pos + 3];
            if (dec == SPV_DEC_BUILTIN && is_target_builtin(val, opts) && target < bound) {
                id_demoted_var[target] = 1;
            }
        } else if (op == SPV_OP_MEMBER_DECORATE && cnt >= 5) {
            uint32_t sid = in_words[pos + 1];
            uint32_t dec = in_words[pos + 3];
            uint32_t val = in_words[pos + 4];
            if (dec == SPV_DEC_BUILTIN && is_target_builtin(val, opts) && sid < bound) {
                if (!find_sstruct(sstructs, n_sstructs, sid)) {
                    if (n_sstructs == cap_sstructs) {
                        size_t nc = cap_sstructs ? cap_sstructs * 2 : 4;
                        StrippedStruct *p = (StrippedStruct *)realloc(sstructs, nc * sizeof(*p));
                        if (!p) goto cleanup;
                        sstructs = p;
                        cap_sstructs = nc;
                    }
                    memset(&sstructs[n_sstructs], 0, sizeof(StrippedStruct));
                    sstructs[n_sstructs].struct_id = sid;
                    n_sstructs++;
                }
            }
        } else if (op == SPV_OP_TYPE_INT && cnt >= 4) {
            uint32_t tid = in_words[pos + 1];
            if (tid < bound && in_words[pos + 2] == 32u) {
                id_is_int_type[tid] = 1;
            }
        } else if (op == SPV_OP_TYPE_POINTER && cnt >= 4) {
            uint32_t pid = in_words[pos + 1];
            if (pid < bound) {
                id_is_ptr[pid] = 1;
                ptr_storage[pid] = in_words[pos + 2];
                ptr_pointee[pid] = in_words[pos + 3];
            }
        } else if (op == SPV_OP_CONSTANT && cnt >= 4) {
            uint32_t tid = in_words[pos + 1];
            uint32_t cid = in_words[pos + 2];
            if (tid < bound && cid < bound && id_is_int_type[tid]) {
                id_is_int_const[cid] = 1;
                const_type[cid] = tid;
                const_val[cid] = in_words[pos + 3];
            }
        } else if (op == SPV_OP_VARIABLE && cnt >= 4) {
            uint32_t ptid = in_words[pos + 1];
            uint32_t vid = in_words[pos + 2];
            uint32_t sc = in_words[pos + 3];
            if (vid < bound && ptid < bound) {
                id_is_var[vid] = 1;
                var_ptr_type[vid] = ptid;
                var_storage[vid] = sc;
            }
        }
        pos += cnt;
    }

    /* Pass 1B: Populate StrippedStruct member lists & mark stripped members */
    for (size_t pos = 5; pos < in_word_count; ) {
        uint32_t w0 = in_words[pos];
        uint16_t op = (uint16_t)(w0 & 0xFFFFu);
        uint16_t cnt = (uint16_t)(w0 >> 16);

        if (op == SPV_OP_TYPE_STRUCT && cnt >= 2) {
            uint32_t sid = in_words[pos + 1];
            StrippedStruct *ss = find_sstruct(sstructs, n_sstructs, sid);
            if (ss) {
                uint32_t mc = (uint32_t)(cnt - 2u);
                ss->member_count = mc;
                if (mc > 0) {
                    ss->member_types = (uint32_t *)calloc(mc, sizeof(uint32_t));
                    ss->member_stripped = (uint8_t *)calloc(mc, 1);
                    ss->member_remap = (uint32_t *)calloc(mc, sizeof(uint32_t));
                    ss->priv_ptr_ids = (uint32_t *)calloc(mc, sizeof(uint32_t));
                    ss->priv_var_ids = (uint32_t *)calloc(mc, sizeof(uint32_t));
                    if (!ss->member_types || !ss->member_stripped || !ss->member_remap ||
                        !ss->priv_ptr_ids || !ss->priv_var_ids) {
                        goto cleanup;
                    }
                    for (uint32_t m = 0; m < mc; m++) {
                        ss->member_types[m] = in_words[pos + 2 + m];
                    }
                }
            }
        }
        pos += cnt;
    }

    for (size_t pos = 5; pos < in_word_count; ) {
        uint32_t w0 = in_words[pos];
        uint16_t op = (uint16_t)(w0 & 0xFFFFu);
        uint16_t cnt = (uint16_t)(w0 >> 16);
        if (op == SPV_OP_MEMBER_DECORATE && cnt >= 5) {
            uint32_t sid = in_words[pos + 1];
            uint32_t midx = in_words[pos + 2];
            uint32_t dec = in_words[pos + 3];
            uint32_t val = in_words[pos + 4];
            if (dec == SPV_DEC_BUILTIN && is_target_builtin(val, opts)) {
                StrippedStruct *ss = find_sstruct(sstructs, n_sstructs, sid);
                if (ss && midx < ss->member_count) {
                    ss->member_stripped[midx] = 1;
                }
            }
        }
        pos += cnt;
    }

    /* Compute kept indices & allocate Private scratch vars for stripped struct members */
    for (size_t i = 0; i < n_sstructs; i++) {
        StrippedStruct *ss = &sstructs[i];
        uint32_t kept = 0;
        for (uint32_t m = 0; m < ss->member_count; m++) {
            if (!ss->member_stripped[m]) {
                ss->member_remap[m] = kept++;
            } else {
                ss->member_remap[m] = 0xFFFFFFFFu;
            }
        }
        ss->kept_count = kept;
        if (kept == 0) {
            /* Entire struct only contained Clip/Cull -> demote all vars of this struct */
            ss->demote_whole_struct = true;
            for (uint32_t vid = 0; vid < bound; vid++) {
                if (id_is_var[vid] && var_ptr_type[vid] < bound &&
                    id_is_ptr[var_ptr_type[vid]] &&
                    ptr_pointee[var_ptr_type[vid]] == ss->struct_id &&
                    (var_storage[vid] == SPV_STORAGE_INPUT ||
                     var_storage[vid] == SPV_STORAGE_OUTPUT)) {
                    id_demoted_var[vid] = 1;
                }
            }
        } else {
            for (uint32_t m = 0; m < ss->member_count; m++) {
                if (ss->member_stripped[m]) {
                    ss->priv_ptr_ids[m] = next_id++;
                    ss->priv_var_ids[m] = next_id++;
                }
            }
        }
    }

    /* Helper: request a Private OpTypePointer clone for an existing pointer type */
    for (uint32_t vid = 0; vid < bound; vid++) {
        if (id_demoted_var[vid] && id_is_var[vid]) {
            uint32_t pt = var_ptr_type[vid];
            if (pt < bound && id_is_ptr[pt] &&
                (ptr_storage[pt] == SPV_STORAGE_INPUT || ptr_storage[pt] == SPV_STORAGE_OUTPUT)) {
                if (ptr_priv_clone[pt] == 0) ptr_priv_clone[pt] = next_id++;
                id_demoted_ptrval[vid] = 1;
            }
        }
    }

    /* Pass 1C: Find all OpAccessChain instructions touching demoted vars or stripped structs */
    for (size_t pos = 5; pos < in_word_count; ) {
        uint32_t w0 = in_words[pos];
        uint16_t op = (uint16_t)(w0 & 0xFFFFu);
        uint16_t cnt = (uint16_t)(w0 >> 16);

        if ((op == SPV_OP_ACCESS_CHAIN || op == SPV_OP_IN_BOUNDS_ACCESS_CHAIN) && cnt >= 4) {
            uint32_t res_type = in_words[pos + 1];
            uint32_t res_id   = in_words[pos + 2];
            uint32_t base_id  = in_words[pos + 3];
            if (res_type < bound && res_id < bound && base_id < bound) {
                if (id_demoted_ptrval[base_id]) {
                    id_demoted_ptrval[res_id] = 1;
                    if (id_is_ptr[res_type] &&
                        ptr_storage[res_type] != SPV_STORAGE_PRIVATE &&
                        ptr_priv_clone[res_type] == 0) {
                        ptr_priv_clone[res_type] = next_id++;
                    }
                } else if (cnt >= 5 && id_is_var[base_id]) {
                    uint32_t pt = var_ptr_type[base_id];
                    uint32_t idx0 = in_words[pos + 4];
                    if (pt < bound && id_is_ptr[pt] && idx0 < bound && id_is_int_const[idx0]) {
                        StrippedStruct *ss = find_sstruct(sstructs, n_sstructs, ptr_pointee[pt]);
                        if (ss && !ss->demote_whole_struct) {
                            uint32_t midx = const_val[idx0];
                            if (midx < ss->member_count) {
                                if (ss->member_stripped[midx]) {
                                    id_demoted_ptrval[res_id] = 1;
                                    if (id_is_ptr[res_type] &&
                                        ptr_storage[res_type] != SPV_STORAGE_PRIVATE &&
                                        ptr_priv_clone[res_type] == 0) {
                                        ptr_priv_clone[res_type] = next_id++;
                                    }
                                } else if (ss->member_remap[midx] != midx) {
                                    uint32_t new_val = ss->member_remap[midx];
                                    bool found = false;
                                    for (size_t k = 0; k < n_rconsts; k++) {
                                        if (rconsts[k].old_const_id == idx0 &&
                                            rconsts[k].new_val == new_val) {
                                            found = true;
                                            break;
                                        }
                                    }
                                    if (!found) {
                                        if (n_rconsts == cap_rconsts) {
                                            size_t nc = cap_rconsts ? cap_rconsts * 2 : 8;
                                            RemapConst *p = (RemapConst *)realloc(rconsts, nc * sizeof(*p));
                                            if (!p) goto cleanup;
                                            rconsts = p;
                                            cap_rconsts = nc;
                                        }
                                        rconsts[n_rconsts].old_const_id = idx0;
                                        rconsts[n_rconsts].int_type_id = const_type[idx0];
                                        rconsts[n_rconsts].new_val = new_val;
                                        rconsts[n_rconsts].new_const_id = next_id++;
                                        n_rconsts++;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        pos += cnt;
    }

    /* Pass 2: Emit patched SPIR-V stream */
    spv_out_push(&out, in_words[0]);
    spv_out_push(&out, in_words[1]);
    spv_out_push(&out, in_words[2]);
    spv_out_push(&out, next_id); /* updated ID bound */
    spv_out_push(&out, in_words[4]);

    for (size_t pos = 5; pos < in_word_count; ) {
        uint32_t w0 = in_words[pos];
        uint16_t op = (uint16_t)(w0 & 0xFFFFu);
        uint16_t cnt = (uint16_t)(w0 >> 16);
        const uint32_t *inst = &in_words[pos];

        /* 1. Drop OpCapability ClipDistance / CullDistance */
        if (op == SPV_OP_CAPABILITY && cnt >= 2 && is_target_cap(inst[1], opts)) {
            pos += cnt;
            continue;
        }

        /* 2. Remove demoted standalone variables from OpEntryPoint interface list */
        if (op == SPV_OP_ENTRY_POINT && cnt >= 4) {
            /* Find end of NUL-terminated literal string starting at inst[3] */
            uint32_t name_end = 3;
            while (name_end < cnt) {
                uint32_t w = inst[name_end++];
                if ((w & 0xFFu) == 0 || ((w >> 8) & 0xFFu) == 0 ||
                    ((w >> 16) & 0xFFu) == 0 || ((w >> 24) & 0xFFu) == 0) {
                    break;
                }
            }
            uint32_t kept_iface = 0;
            for (uint32_t k = name_end; k < cnt; k++) {
                uint32_t vid = inst[k];
                if (!(vid < bound && id_demoted_var[vid])) kept_iface++;
            }
            uint16_t new_cnt = (uint16_t)(name_end + kept_iface);
            spv_out_push(&out, ((uint32_t)new_cnt << 16) | op);
            for (uint32_t k = 1; k < name_end; k++) spv_out_push(&out, inst[k]);
            for (uint32_t k = name_end; k < cnt; k++) {
                uint32_t vid = inst[k];
                if (!(vid < bound && id_demoted_var[vid])) spv_out_push(&out, vid);
            }
            pos += cnt;
            continue;
        }

        /* 3. Update/drop OpMemberName for shrunk structs */
        if (op == SPV_OP_MEMBER_NAME && cnt >= 4) {
            StrippedStruct *ss = find_sstruct(sstructs, n_sstructs, inst[1]);
            if (ss && !ss->demote_whole_struct && inst[2] < ss->member_count) {
                if (ss->member_stripped[inst[2]]) {
                    pos += cnt;
                    continue;
                }
                spv_out_push(&out, w0);
                spv_out_push(&out, inst[1]);
                spv_out_push(&out, ss->member_remap[inst[2]]);
                for (uint16_t k = 3; k < cnt; k++) spv_out_push(&out, inst[k]);
                pos += cnt;
                continue;
            }
        }

        /* 4. Drop OpDecorate BuiltIn ClipDistance/CullDistance, and Block on fully-demoted struct */
        if (op == SPV_OP_DECORATE && cnt >= 3) {
            uint32_t target = inst[1];
            uint32_t dec = inst[2];
            if (dec == SPV_DEC_BUILTIN && cnt >= 4 && is_target_builtin(inst[3], opts)) {
                pos += cnt;
                continue;
            }
            if (dec == SPV_DEC_BLOCK) {
                StrippedStruct *ss = find_sstruct(sstructs, n_sstructs, target);
                if (ss && ss->demote_whole_struct) {
                    pos += cnt;
                    continue;
                }
            }
        }

        /* 5. Update/drop OpMemberDecorate for stripped structs */
        if (op == SPV_OP_MEMBER_DECORATE && cnt >= 4) {
            uint32_t sid = inst[1];
            uint32_t midx = inst[2];
            uint32_t dec = inst[3];
            StrippedStruct *ss = find_sstruct(sstructs, n_sstructs, sid);
            if (ss && midx < ss->member_count) {
                if (ss->demote_whole_struct) {
                    if (dec == SPV_DEC_BUILTIN && cnt >= 5 && is_target_builtin(inst[4], opts)) {
                        pos += cnt;
                        continue;
                    }
                } else {
                    if (ss->member_stripped[midx]) {
                        pos += cnt;
                        continue;
                    }
                    spv_out_push(&out, w0);
                    spv_out_push(&out, sid);
                    spv_out_push(&out, ss->member_remap[midx]);
                    for (uint16_t k = 3; k < cnt; k++) spv_out_push(&out, inst[k]);
                    pos += cnt;
                    continue;
                }
            }
        }

        /* 6. Rewrite OpTypeStruct for shrunk structs + emit Private scratch member vars */
        if (op == SPV_OP_TYPE_STRUCT && cnt >= 2) {
            StrippedStruct *ss = find_sstruct(sstructs, n_sstructs, inst[1]);
            if (ss && !ss->demote_whole_struct) {
                uint16_t new_cnt = (uint16_t)(2u + ss->kept_count);
                spv_out_push(&out, ((uint32_t)new_cnt << 16) | op);
                spv_out_push(&out, inst[1]);
                for (uint32_t m = 0; m < ss->member_count; m++) {
                    if (!ss->member_stripped[m]) spv_out_push(&out, ss->member_types[m]);
                }
                /* Emit Private OpTypePointer + OpVariable for each stripped member */
                for (uint32_t m = 0; m < ss->member_count; m++) {
                    if (ss->member_stripped[m]) {
                        uint32_t tp_ops[3] = {
                            ss->priv_ptr_ids[m], SPV_STORAGE_PRIVATE, ss->member_types[m]
                        };
                        spv_out_inst(&out, SPV_OP_TYPE_POINTER, 4, tp_ops);
                        uint32_t var_ops[3] = {
                            ss->priv_ptr_ids[m], ss->priv_var_ids[m], SPV_STORAGE_PRIVATE
                        };
                        spv_out_inst(&out, SPV_OP_VARIABLE, 4, var_ops);
                    }
                }
                pos += cnt;
                continue;
            }
        }

        /* 7. Emit Private clone OpTypePointer immediately after original OpTypePointer */
        if (op == SPV_OP_TYPE_POINTER && cnt >= 4) {
            for (uint16_t k = 0; k < cnt; k++) spv_out_push(&out, inst[k]);
            uint32_t pid = inst[1];
            if (pid < bound && ptr_priv_clone[pid] != 0) {
                uint32_t tp_ops[3] = { ptr_priv_clone[pid], SPV_STORAGE_PRIVATE, inst[3] };
                spv_out_inst(&out, SPV_OP_TYPE_POINTER, 4, tp_ops);
            }
            pos += cnt;
            continue;
        }

        /* 8. Emit remapped OpConstant right after original OpConstant */
        if (op == SPV_OP_CONSTANT && cnt >= 4) {
            for (uint16_t k = 0; k < cnt; k++) spv_out_push(&out, inst[k]);
            uint32_t cid = inst[2];
            for (size_t k = 0; k < n_rconsts; k++) {
                if (rconsts[k].old_const_id == cid) {
                    uint32_t c_ops[3] = {
                        rconsts[k].int_type_id, rconsts[k].new_const_id, rconsts[k].new_val
                    };
                    spv_out_inst(&out, SPV_OP_CONSTANT, 4, c_ops);
                }
            }
            pos += cnt;
            continue;
        }

        /* 9. Rewrite demoted global OpVariable to Private storage class */
        if (op == SPV_OP_VARIABLE && cnt >= 4) {
            uint32_t ptid = inst[1];
            uint32_t vid  = inst[2];
            if (vid < bound && id_demoted_var[vid] && ptid < bound && ptr_priv_clone[ptid] != 0) {
                spv_out_push(&out, w0);
                spv_out_push(&out, ptr_priv_clone[ptid]);
                spv_out_push(&out, vid);
                spv_out_push(&out, SPV_STORAGE_PRIVATE);
                for (uint16_t k = 4; k < cnt; k++) spv_out_push(&out, inst[k]);
                pos += cnt;
                continue;
            }
        }

        /* 10. Rewrite OpAccessChain / OpInBoundsAccessChain */
        if ((op == SPV_OP_ACCESS_CHAIN || op == SPV_OP_IN_BOUNDS_ACCESS_CHAIN) && cnt >= 4) {
            uint32_t res_type = inst[1];
            uint32_t res_id   = inst[2];
            uint32_t base_id  = inst[3];
            if (res_type < bound && res_id < bound && base_id < bound) {
                /* Case A: base is already demoted -> update result type to Private clone */
                if (id_demoted_ptrval[base_id]) {
                    uint32_t new_rt = ptr_priv_clone[res_type] ? ptr_priv_clone[res_type] : res_type;
                    spv_out_push(&out, w0);
                    spv_out_push(&out, new_rt);
                    for (uint16_t k = 2; k < cnt; k++) spv_out_push(&out, inst[k]);
                    pos += cnt;
                    continue;
                }
                /* Case B: base is variable of a shrunk struct */
                if (cnt >= 5 && id_is_var[base_id]) {
                    uint32_t pt = var_ptr_type[base_id];
                    uint32_t idx0 = inst[4];
                    if (pt < bound && id_is_ptr[pt] && idx0 < bound && id_is_int_const[idx0]) {
                        StrippedStruct *ss = find_sstruct(sstructs, n_sstructs, ptr_pointee[pt]);
                        if (ss && !ss->demote_whole_struct) {
                            uint32_t midx = const_val[idx0];
                            if (midx < ss->member_count) {
                                if (ss->member_stripped[midx]) {
                                    /* Redirect to Private scratch var, dropping idx0 */
                                    uint32_t new_rt = ptr_priv_clone[res_type] ? ptr_priv_clone[res_type] : res_type;
                                    uint16_t new_cnt = (uint16_t)(cnt - 1u);
                                    spv_out_push(&out, ((uint32_t)new_cnt << 16) | op);
                                    spv_out_push(&out, new_rt);
                                    spv_out_push(&out, res_id);
                                    spv_out_push(&out, ss->priv_var_ids[midx]);
                                    for (uint16_t k = 5; k < cnt; k++) spv_out_push(&out, inst[k]);
                                    pos += cnt;
                                    continue;
                                } else if (ss->member_remap[midx] != midx) {
                                    uint32_t new_idx_const = idx0;
                                    for (size_t k = 0; k < n_rconsts; k++) {
                                        if (rconsts[k].old_const_id == idx0 &&
                                            rconsts[k].new_val == ss->member_remap[midx]) {
                                            new_idx_const = rconsts[k].new_const_id;
                                            break;
                                        }
                                    }
                                    spv_out_push(&out, w0);
                                    spv_out_push(&out, res_type);
                                    spv_out_push(&out, res_id);
                                    spv_out_push(&out, base_id);
                                    spv_out_push(&out, new_idx_const);
                                    for (uint16_t k = 5; k < cnt; k++) spv_out_push(&out, inst[k]);
                                    pos += cnt;
                                    continue;
                                }
                            }
                        }
                    }
                }
            }
        }

        /* Default: pass instruction verbatim */
        for (uint16_t k = 0; k < cnt; k++) spv_out_push(&out, inst[k]);
        pos += cnt;
    }

    if (out.oom) goto cleanup;

    *out_words = out.words;
    *out_word_count = out.len;
    *out_patched = true;
    out.words = NULL;
    ok = true;

cleanup:
    free(out.words);
    free(rconsts);
    for (size_t i = 0; i < n_sstructs; i++) {
        free(sstructs[i].member_types);
        free(sstructs[i].member_stripped);
        free(sstructs[i].member_remap);
        free(sstructs[i].priv_ptr_ids);
        free(sstructs[i].priv_var_ids);
    }
    free(sstructs);
    free(id_is_ptr);
    free(ptr_storage);
    free(ptr_pointee);
    free(ptr_priv_clone);
    free(id_is_var);
    free(var_ptr_type);
    free(var_storage);
    free(id_is_int_const);
    free(const_type);
    free(const_val);
    free(id_is_int_type);
    free(id_demoted_var);
    free(id_demoted_ptrval);
    return ok;
}

bool lunet_spirv_patch(
    const uint32_t *in_words,
    size_t in_word_count,
    const LunetSpirvPatchOpts *opts,
    uint32_t **out_words,
    size_t *out_word_count,
    bool *out_patched)
{
    if (!out_words || !out_word_count || !out_patched) return false;
    *out_words = NULL;
    *out_word_count = 0;
    *out_patched = false;
    if (!opts || (!opts->strip_clip_distance && !opts->strip_cull_distance &&
                  !opts->fix_mali_arith_shift && !opts->fix_mali_composite_const))
        return true;

    uint32_t *cur_words = NULL;
    size_t cur_cnt = 0;
    bool any_patched = false;

    if (opts->strip_clip_distance || opts->strip_cull_distance) {
        uint32_t *next_w = NULL;
        size_t next_cnt = 0;
        bool patched = false;
        if (!spv_pass_clip_cull(in_words, in_word_count, opts, &next_w, &next_cnt, &patched)) {
            return false;
        }
        if (patched) {
            cur_words = next_w;
            cur_cnt = next_cnt;
            any_patched = true;
        }
    }

    if (opts->fix_mali_arith_shift) {
        const uint32_t *src_w = any_patched ? cur_words : in_words;
        size_t src_cnt = any_patched ? cur_cnt : in_word_count;
        uint32_t *next_w = NULL;
        size_t next_cnt = 0;
        bool patched = false;
        if (!spv_pass_mali_arith_shift(src_w, src_cnt, &next_w, &next_cnt, &patched)) {
            free(cur_words);
            return false;
        }
        if (patched) {
            free(cur_words);
            cur_words = next_w;
            cur_cnt = next_cnt;
            any_patched = true;
        }
    }

    if (opts->fix_mali_composite_const) {
        const uint32_t *src_w = any_patched ? cur_words : in_words;
        size_t src_cnt = any_patched ? cur_cnt : in_word_count;
        uint32_t *next_w = NULL;
        size_t next_cnt = 0;
        bool patched = false;
        if (!spv_pass_mali_composite_const(src_w, src_cnt, &next_w, &next_cnt, &patched)) {
            free(cur_words);
            return false;
        }
        if (patched) {
            free(cur_words);
            cur_words = next_w;
            cur_cnt = next_cnt;
            any_patched = true;
        }
    }

    if (any_patched) {
        *out_words = cur_words;
        *out_word_count = cur_cnt;
        *out_patched = true;
    }
    return true;
}
