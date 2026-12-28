/* SPDX-License-Identifier: MIT
 *
 * Offline check of host-export formats, buffer layouts and present metadata against
 * the patched lunet_hexp_proto.c. No Vulkan, no device, no socket.
 *
 *   python3 tests/verify_hostexport_series.py --mesa-tree <base> --destination <dest>
 *   sh tests/run_hexp_format_order_test.sh <dest>
 */
#include "lunet_hexp_proto.h"

#include <stdio.h>
#include <string.h>

#define FCC(a, b, c, d) \
   ((uint32_t)(a) | ((uint32_t)(b) << 8) | ((uint32_t)(c) << 16) | ((uint32_t)(d) << 24))

static const uint32_t AB24 = FCC('A', 'B', '2', '4');
static const uint32_t AR24 = FCC('A', 'R', '2', '4');
static const uint32_t XR24 = FCC('X', 'R', '2', '4');
static const uint32_t XB24 = FCC('X', 'B', '2', '4');

static int failures;

#define CHECK(x)                                                              \
   do {                                                                       \
      if (!(x)) {                                                             \
         fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); \
         failures++;                                                          \
      }                                                                       \
   } while (0)

/* Same shape as lunet-pc-runtime Message::Caps::encode_json. */
static int
decode_caps(const char *fourccs_json, struct lunet_hexp_caps *out)
{
   char json[1024];
   struct lunet_hexp_msg msg;

   snprintf(json, sizeof(json),
            "{\"protocol\":\"lunet-hexp-swapchain-v1\",\"proto_version\":1,"
            "\"type\":\"caps\",\"features\":[\"header_align_explicit\","
            "\"body_offset_explicit\",\"strict_import\",\"damage\","
            "\"explicit_sync\"],\"wire_meta\":[\"json\"],\"max_buffers\":6,"
            "\"usage\":\"0xb00\",\"modifiers\":[\"0x0800000000000072\"],"
            "\"fourccs\":%s,\"header_align_default\":1024}",
            fourccs_json);
   lunet_hexp_msg_init(&msg);
   if (lunet_hexp_msg_decode(json, &msg) != LUNET_HEXP_OK ||
       msg.type != LUNET_HEXP_MSG_CAPS)
      return 0;
   *out = msg.caps;
   return 1;
}

/* Surface formats as Mesa Wayland lists them for a compositor advertising
 * ARGB8888 before ABGR8888: B8G8R8A8_SRGB, B8G8R8A8_UNORM, R8G8B8A8_SRGB,
 * R8G8B8A8_UNORM. Host-export maps them to AR24, AR24, AB24, AB24. */
static void
fill_wl_list(uint32_t *l)
{
   l[0] = AR24; /* B8G8R8A8_SRGB */
   l[1] = AR24; /* B8G8R8A8_UNORM */
   l[2] = AB24; /* R8G8B8A8_SRGB */
   l[3] = AB24; /* R8G8B8A8_UNORM */
}

static void
check_layouts(void)
{
   struct lunet_hexp_buffer b = {
      .has_buffer_id = true, .buffer_id = 1, .has_pool_generation = true,
      .width = 64, .height = 64, .alloc_size = 16384,
      .num_planes = 1, .strides = {256},
   };
   char error[128];
   const uint64_t k50_afbc = UINT64_C(0x0800000000000072);
   const uint64_t arm_misc = UINT64_C(0x0810000000000001);
   const uint64_t arm_afrc = UINT64_C(0x0820000000000001);
   CHECK(lunet_hexp_validate_buffer(&b, 64, 64, error, sizeof(error)) == LUNET_HEXP_OK);
   b.strides[0] = 0;
   CHECK(lunet_hexp_validate_buffer(&b, 64, 64, error, sizeof(error)) == LUNET_HEXP_PROTOCOL);
   b.strides[0] = 256;
   b.modifier = arm_misc;
   CHECK(!lunet_hexp_is_arm_afbc(arm_misc));
   CHECK(lunet_hexp_validate_buffer(&b, 64, 64, error, sizeof(error)) == LUNET_HEXP_OK);
   b.modifier = arm_afrc;
   CHECK(!lunet_hexp_is_arm_afbc(arm_afrc));
   CHECK(lunet_hexp_validate_buffer(&b, 64, 64, error, sizeof(error)) == LUNET_HEXP_OK);

   b.modifier = k50_afbc;
   CHECK(lunet_hexp_is_arm_afbc(k50_afbc));
   CHECK(lunet_hexp_validate_buffer(&b, 64, 64, error, sizeof(error)) == LUNET_HEXP_PROTOCOL);
   b.has_header_align = true;
   b.has_body_offset = true;
   b.body_offset = 1024;
   b.header_align = 1024;
   CHECK(lunet_hexp_validate_buffer(&b, 64, 64, error, sizeof(error)) == LUNET_HEXP_OK);
   b.body_offset = 2048;
   CHECK(lunet_hexp_validate_buffer(&b, 64, 64, error, sizeof(error)) == LUNET_HEXP_SIZE);
   b.modifier = 0;
   CHECK(lunet_hexp_validate_buffer(&b, 64, 64, error, sizeof(error)) == LUNET_HEXP_PROTOCOL);
}

static void
check_wire_fields(void)
{
   char json[512];
   struct lunet_hexp_msg msg, decoded;
   const char *offers[] = {"", "\"modifier\":\"junk\",", "\"modifier\":\"0x0junk\",",
                           "\"modifier\":\"0xffffffffffffff\",", "\"modifier\":0,",
                           "\"modifier\":\"0x0800000000000072\","};
   for (unsigned i = 0; i < sizeof(offers) / sizeof(offers[0]); i++) {
      snprintf(json, sizeof(json),
               "{\"protocol\":\"lunet-hexp-swapchain-v1\",\"proto_version\":1,"
               "\"type\":\"pool_offered\",\"fd_count\":1,\"buffers\":[{%s\"buffer_id\":1}]}",
               offers[i]);
      CHECK(lunet_hexp_msg_decode(json, &decoded) ==
            (i < 4 ? LUNET_HEXP_PROTOCOL : LUNET_HEXP_OK));
   }
   lunet_hexp_msg_init(&msg);
   msg.type = LUNET_HEXP_MSG_PRESENT;
   msg.has_release = true;
   msg.has_buffer_id = true;
   msg.buffer_id = 1;
   CHECK(lunet_hexp_msg_encode(&msg, json, sizeof(json)) > 0);
   CHECK(strstr(json, "producer_copy") == NULL);
   CHECK(lunet_hexp_msg_decode(json, &decoded) == LUNET_HEXP_OK && !decoded.producer_direct);
   msg.producer_direct = true;
   CHECK(lunet_hexp_msg_encode(&msg, json, sizeof(json)) > 0);
   CHECK(strstr(json, "\"producer_copy\":\"direct\"") != NULL);
   CHECK(lunet_hexp_msg_decode(json, &decoded) == LUNET_HEXP_OK && decoded.producer_direct);
}

int
main(void)
{
   struct lunet_hexp_caps caps;
   uint32_t list[5], order[5];
   uint32_t n;

   check_layouts();
   check_wire_fields();
   /* K50 today: the host declares AB24 only. */
   CHECK(decode_caps("[\"AB24\"]", &caps));
   CHECK(caps.n_fourccs == 1);
   CHECK(lunet_hexp_caps_has_fourcc(&caps, AB24));
   CHECK(!lunet_hexp_caps_has_fourcc(&caps, AR24));
   CHECK(!lunet_hexp_caps_has_fourcc(&caps, XR24));
   CHECK(!lunet_hexp_caps_has_fourcc(&caps, 0));
   CHECK(!lunet_hexp_caps_has_fourcc(NULL, AB24));

   /* Only AB24 in caps: the R8G8B8A8 entries move first, so a client that
    * takes the first R8G8B8A8_UNORM/B8G8R8A8_UNORM it sees (vkcube) picks
    * R8G8B8A8_UNORM = AB24 instead of AR24. */
   fill_wl_list(list);
   n = lunet_hexp_order_by_caps(&caps, list, 4, order);
   CHECK(n == 2);
   CHECK(order[0] == 2 && order[1] == 3 && order[2] == 0 && order[3] == 1);

   /* AB24 and AR24 both allocatable: nothing moves, the driver's own order
    * (compositor advertisement order) still decides. */
   CHECK(decode_caps("[\"AB24\",\"AR24\"]", &caps));
   fill_wl_list(list);
   n = lunet_hexp_order_by_caps(&caps, list, 4, order);
   CHECK(n == 4);
   CHECK(order[0] == 0 && order[1] == 1 && order[2] == 2 && order[3] == 3);

   /* Unmapped formats (fourcc 0) and XB24 stay behind the host group in
    * their original relative order. */
   CHECK(decode_caps("[\"AB24\"]", &caps));
   list[0] = 0; list[1] = XB24; list[2] = AR24; list[3] = AB24; list[4] = 0;
   n = lunet_hexp_order_by_caps(&caps, list, 5, order);
   CHECK(n == 1);
   CHECK(order[0] == 3 && order[1] == 0 && order[2] == 1 && order[3] == 2 &&
         order[4] == 4);

   /* No intersection: identity order, 0 returned; try_bind then refuses
    * locally instead of sending a pool_request the host would reject. */
   list[0] = AR24; list[1] = XR24;
   n = lunet_hexp_order_by_caps(&caps, list, 2, order);
   CHECK(n == 0);
   CHECK(order[0] == 0 && order[1] == 1);
   n = lunet_hexp_order_by_caps(NULL, list, 2, order);
   CHECK(n == 0 && order[0] == 0 && order[1] == 1);

   /* Unavailable caps (empty list) intersect nothing. */
   CHECK(decode_caps("[]", &caps));
   CHECK(caps.n_fourccs == 0);
   CHECK(!lunet_hexp_caps_has_fourcc(&caps, AB24));

   if (failures) {
      fprintf(stderr, "hexp_format_order_test: %d failure(s)\n", failures);
      return 1;
   }
   printf("hexp_format_order_test: ok\n");
   return 0;
}
