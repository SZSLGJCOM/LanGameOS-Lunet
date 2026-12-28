/* Offline unit test for hostexport/0012:
 * 1. lunet_hexp_negotiate_image_count must NEVER grow want above image_count
 *    (which would overflow Mesa's already-allocated chain->images[] / fences[]).
 * 2. LUNET_HEXP_SURFACE_UNSUPPORTED has a distinct status string.
 */
#include <assert.h>
#include <stdio.h>
#include <string.h>

#include "lunet_hexp_proto.h"

int main(void)
{
   uint32_t want = 99;
   int clamped = 99;
   enum lunet_hexp_status st;

   /* App ignored minImageCount=3 and allocated only 2 images: MUST NOT grow to 3! */
   st = lunet_hexp_negotiate_image_count(2, 2, 6, &want, &clamped);
   assert(st == LUNET_HEXP_SIZE);

   /* Normal 3-buffer swapchain fits host [3..6] without clamping. */
   st = lunet_hexp_negotiate_image_count(3, 3, 6, &want, &clamped);
   assert(st == LUNET_HEXP_OK);
   assert(want == 3);
   assert(clamped == 0);

   /* App allocated 8 images with minImageCount=3: clamp down to host max_buffers=6. */
   st = lunet_hexp_negotiate_image_count(3, 8, 6, &want, &clamped);
   assert(st == LUNET_HEXP_OK);
   assert(want == 6);
   assert(clamped == 1);

   /* minImageCount > host max_buffers must fail cleanly with LUNET_HEXP_SIZE. */
   st = lunet_hexp_negotiate_image_count(7, 7, 6, &want, &clamped);
   assert(st == LUNET_HEXP_SIZE);

   /* Non-sticky surface-gate status string check. */
   assert(strcmp(lunet_hexp_status_str(LUNET_HEXP_SURFACE_UNSUPPORTED),
                 "surface_unsupported") == 0);

   puts("hexp_negotiate_count_test: PASS");
   return 0;
}
