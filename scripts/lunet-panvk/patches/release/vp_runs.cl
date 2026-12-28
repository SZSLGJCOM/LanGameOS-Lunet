/* SPDX-License-Identifier: LicenseRef-Lunet-Source-Available-1.0 */
#include "poly/prim.h"

static inline void
panlib_vp_runs_n(global const uint32_t *indices, uint32_t count,
                 global const uint32_t *data, uint32_t stride, uint64_t mask,
                 uint32_t viewports, uint32_t mode, uint32_t last,
                 uint32_t capacity, uint32_t limit, global uint32_t *output,
                 global struct panlib_vp_run_header *header, uint32_t instances,
                 uint32_t pitch, uint32_t packed, uint32_t base)
{
   *header = (struct panlib_vp_run_header){0, 0, 1};
   if (count > PANLIB_VP_MAX_INPUT_INDICES ||
       capacity > PANLIB_VP_MAX_OUT_INDICES || limit > PANLIB_VP_MAX_RUNS ||
       !viewports || viewports > PANLIB_VP_MAX_VIEWPORTS ||
       (uint64_t)count * instances > PANLIB_VP_MAX_INPUT_INDICES)
      return;

   uint32_t width;
   switch (mode) {
   case MESA_PRIM_POINTS: width = 1; break;
   case MESA_PRIM_LINES:
   case MESA_PRIM_LINE_STRIP: width = 2; break;
   case MESA_PRIM_TRIANGLES:
   case MESA_PRIM_TRIANGLE_STRIP:
   case MESA_PRIM_TRIANGLE_FAN: width = 3; break;
   default: return;
   }

   const uint32_t step = mode == MESA_PRIM_LINES || mode == MESA_PRIM_TRIANGLES ? width : 1;
   const bool select_view = (mask & VARYING_BIT_VIEWPORT) != 0;
   const uint64_t before = mask & (VARYING_BIT_VIEWPORT - 1);
#ifdef PANLIB_VP_HOST
   const uint32_t offset = 4u * util_bitcount64(before);
#else
   const uint32_t offset = 4u * popcount(before);
#endif
   if (select_view && (!data || stride % 4 || stride / 4 <= offset))
      return;

   global struct panlib_vp_run *runs = (global struct panlib_vp_run *)(header + 1);
   uint32_t used = 0, groups = 0;
   for (uint32_t draw = 0; count && draw < instances; draw++) {
      const uint64_t bias = (uint64_t)draw * pitch;
      uint32_t serial = base;
      for (uint32_t begin = 0; begin < count;) {
         uint32_t end = begin;
         while (end < count && indices[end] != PANLIB_VP_RESTART)
            end++;
         uint32_t length = end - begin;
         uint32_t total = length < width ? 0 : 1 + (length - width) / step;
         for (uint32_t p = 0; p < total; p++, serial++) {
            if (capacity - used < width)
               return;
            uint32_t selected = 0;
            for (uint32_t k = 0; k < width; k++) {
               uint32_t src = poly_vertex_id_for_topology((enum mesa_prim)mode, !last, p, k, total);
               uint64_t record = indices[begin + src] + bias;
               if (record >= PANLIB_VP_RESTART || (packed && record > PANLIB_VP_PACKED_RECORD_MASK))
                  return;
               if (k == (last ? width - 1 : 0))
                  selected = (uint32_t)record;
               output[used + k] = (uint32_t)record | (packed ? serial << PANLIB_VP_PRIM_ID_SHIFT : 0);
            }

            uint32_t view = select_view ? data[(uint64_t)selected * (stride / 4) + offset] : 0;
            if (view >= viewports)
               view = viewports - 1;
            if (!groups || runs[groups - 1].viewport != view) {
               if (groups >= limit)
                  return;
               runs[groups++] = (struct panlib_vp_run){view, used, width};
            } else {
               runs[groups - 1].index_count += width;
            }
            used += width;
         }
         begin = end + 1;
      }
   }
   *header = (struct panlib_vp_run_header){used, groups, 0};
}

#ifdef PANLIB_VP_HOST
#define panlib_vp_runs(...) panlib_vp_runs_n(__VA_ARGS__, 1, 0, 0, 0)
#else
KERNEL(1)
panlib_vp_runs_launch(global const uint32_t *in_indices, global const uint32_t *records,
                      global uint32_t *out_indices, global struct panlib_vp_run_header *header,
                      uint64_t outputs_written, global const uint32_t *counts,
                      uint32_t record_stride, uint32_t viewport_count, uint32_t prim,
                      uint32_t provoking_last, uint32_t index_bound,
                      uint32_t index_capacity, uint32_t run_capacity,
                      uint32_t per_instance, uint32_t pack_prim_id, uint32_t prim_base)
{
   const uint32_t n = counts[0];
   const uint32_t draws = per_instance ? counts[1] : 1;
   if (n > index_bound || (uint64_t)n * draws > index_bound) {
      *header = (struct panlib_vp_run_header){0, 0, 1};
      return;
   }
   panlib_vp_runs_n(in_indices, n, records, record_stride, outputs_written,
                    viewport_count, prim, provoking_last, index_capacity,
                    run_capacity, out_indices, header, draws, n, pack_prim_id, prim_base);
}
#endif

