/* SPDX-License-Identifier: MIT
 *
 * Offline check of lunet_hexp_frame_recv (hostexport/0001) on a socketpair:
 * several frames that land in one recvmsg must all be delivered in order,
 * and SCM_RIGHTS must stay with the frame that carried them. No Vulkan,
 * no device.
 *
 *   python3 tests/verify_hostexport_series.py --mesa-tree <base> --destination <dest>
 *   sh tests/run_hexp_frame_coalesce_test.sh <dest>
 */
#define _GNU_SOURCE
#include "lunet_hexp_frame.h"

#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

static int failures;

#define CHECK(x)                                                              \
   do {                                                                       \
      if (!(x)) {                                                             \
         fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); \
         failures++;                                                          \
      }                                                                       \
   } while (0)

static void
pair(int sv[2])
{
   if (socketpair(AF_UNIX, SOCK_STREAM, 0, sv) != 0) {
      perror("socketpair");
      exit(2);
   }
}

static void
expect(int fd, struct lunet_hexp_frame_rx *rx, const char *body, uint32_t want_fds)
{
   uint8_t *got = NULL;
   uint32_t len = 0, n = 0, i;
   int fds[LUNET_HEXP_FRAME_MAX_FDS];
   enum lunet_hexp_frame_status st =
      lunet_hexp_frame_recv(fd, rx, 500, &got, &len, fds, &n, LUNET_HEXP_FRAME_MAX_FDS);
   if (st != LUNET_HEXP_FRAME_OK) {
      fprintf(stderr, "want \"%.40s\": %s\n", body, lunet_hexp_frame_status_str(st));
      failures++;
      return;
   }
   CHECK(len == strlen(body));
   CHECK(got && memcmp(got, body, len) == 0);
   CHECK(n == want_fds);
   for (i = 0; i < n; i++) {
      CHECK(fcntl(fds[i], F_GETFD) != -1);
      close(fds[i]);
   }
   free(got);
}

static void
send_frame(int fd, const char *body, const int *fds, uint32_t n)
{
   CHECK(lunet_hexp_frame_send(fd, body, (uint32_t)strlen(body), fds, n) ==
         LUNET_HEXP_FRAME_OK);
}

/* pool_offered (fds) followed by four first-round acquires sent back to back,
 * as host_export_server does after AllocPool. */
static void
test_offer_then_acquires(void)
{
   int sv[2], p[2];
   struct lunet_hexp_frame_rx rx;
   pair(sv);
   if (pipe(p) != 0)
      exit(2);
   lunet_hexp_frame_rx_init(&rx);
   send_frame(sv[0], "{\"type\":\"pool_offered\"}", p, 2);
   send_frame(sv[0], "{\"type\":\"acquire\",\"buffer_id\":1}", NULL, 0);
   send_frame(sv[0], "{\"type\":\"acquire\",\"buffer_id\":2}", NULL, 0);
   send_frame(sv[0], "{\"type\":\"acquire\",\"buffer_id\":3}", NULL, 0);
   send_frame(sv[0], "{\"type\":\"acquire\",\"buffer_id\":4}", NULL, 0);
   close(p[0]);
   close(p[1]);
   expect(sv[1], &rx, "{\"type\":\"pool_offered\"}", 2);
   expect(sv[1], &rx, "{\"type\":\"acquire\",\"buffer_id\":1}", 0);
   expect(sv[1], &rx, "{\"type\":\"acquire\",\"buffer_id\":2}", 0);
   expect(sv[1], &rx, "{\"type\":\"acquire\",\"buffer_id\":3}", 0);
   expect(sv[1], &rx, "{\"type\":\"acquire\",\"buffer_id\":4}", 0);
   lunet_hexp_frame_rx_reset(&rx);
   close(sv[0]);
   close(sv[1]);
}

/* Many frames written with one write(): more than one 4 KiB read, frame
 * edges at arbitrary offsets. */
static void
test_one_write_many_frames(void)
{
   int sv[2];
   struct lunet_hexp_frame_rx rx;
   char bodies[12][700];
   uint8_t *wire = malloc(12 * 704);
   size_t off = 0;
   int i;
   pair(sv);
   lunet_hexp_frame_rx_init(&rx);
   for (i = 0; i < 12; i++) {
      uint32_t len;
      memset(bodies[i], 'a' + i, sizeof(bodies[i]));
      bodies[i][100 + i * 37] = 0;
      len = (uint32_t)strlen(bodies[i]);
      wire[off++] = (uint8_t)len;
      wire[off++] = (uint8_t)(len >> 8);
      wire[off++] = (uint8_t)(len >> 16);
      wire[off++] = (uint8_t)(len >> 24);
      memcpy(wire + off, bodies[i], len);
      off += len;
   }
   CHECK(write(sv[0], wire, off) == (ssize_t)off);
   for (i = 0; i < 12; i++)
      expect(sv[1], &rx, bodies[i], 0);
   free(wire);
   lunet_hexp_frame_rx_reset(&rx);
   close(sv[0]);
   close(sv[1]);
}

/* A frame split across writes, with the next prefix split too. */
static void
test_split_prefix(void)
{
   int sv[2];
   struct lunet_hexp_frame_rx rx;
   const uint8_t a[] = { 3, 0, 0, 0, 'a', 'b', 'c', 2, 0 };
   const uint8_t b[] = { 0, 0, 'x', 'y', 1, 0, 0, 0, 'z' };
   pair(sv);
   lunet_hexp_frame_rx_init(&rx);
   CHECK(write(sv[0], a, sizeof(a)) == (ssize_t)sizeof(a));
   expect(sv[1], &rx, "abc", 0);
   CHECK(write(sv[0], b, sizeof(b)) == (ssize_t)sizeof(b));
   expect(sv[1], &rx, "xy", 0);
   expect(sv[1], &rx, "z", 0);
   lunet_hexp_frame_rx_reset(&rx);
   close(sv[0]);
   close(sv[1]);
}

/* fd-less frames queued before a frame with fds: the fds belong to the
 * later frame even if one recvmsg returns both. */
static void
test_fds_follow_their_frame(void)
{
   int sv[2], p[2];
   struct lunet_hexp_frame_rx rx;
   pair(sv);
   if (pipe(p) != 0)
      exit(2);
   lunet_hexp_frame_rx_init(&rx);
   send_frame(sv[0], "{\"type\":\"acquire\",\"buffer_id\":7}", NULL, 0);
   send_frame(sv[0], "{\"type\":\"pool_offered\"}", p, 2);
   send_frame(sv[0], "{\"type\":\"acquire\",\"buffer_id\":8}", NULL, 0);
   close(p[0]);
   close(p[1]);
   expect(sv[1], &rx, "{\"type\":\"acquire\",\"buffer_id\":7}", 0);
   expect(sv[1], &rx, "{\"type\":\"pool_offered\"}", 2);
   expect(sv[1], &rx, "{\"type\":\"acquire\",\"buffer_id\":8}", 0);
   lunet_hexp_frame_rx_reset(&rx);
   close(sv[0]);
   close(sv[1]);
}

/* After the queued frames are drained, an empty socket times out and a
 * reset releases any bytes still held. */
static void
test_timeout_and_reset(void)
{
   int sv[2];
   struct lunet_hexp_frame_rx rx;
   const uint8_t w[] = { 1, 0, 0, 0, 'q', 5, 0, 0, 0, 'r' };
   uint8_t *got = NULL;
   uint32_t len = 0, n = 0;
   pair(sv);
   lunet_hexp_frame_rx_init(&rx);
   CHECK(write(sv[0], w, sizeof(w)) == (ssize_t)sizeof(w));
   expect(sv[1], &rx, "q", 0);
   CHECK(lunet_hexp_frame_recv(sv[1], &rx, 50, &got, &len, NULL, &n, 0) ==
         LUNET_HEXP_FRAME_TIMEOUT);
   CHECK(got == NULL);
   lunet_hexp_frame_rx_reset(&rx);
   close(sv[0]);
   close(sv[1]);
}

int
main(void)
{
   test_offer_then_acquires();
   test_one_write_many_frames();
   test_split_prefix();
   test_fds_follow_their_frame();
   test_timeout_and_reset();
   if (failures) {
      fprintf(stderr, "hexp_frame_coalesce_test: %d failure(s)\n", failures);
      return 1;
   }
   printf("hexp_frame_coalesce_test: ok\n");
   return 0;
}