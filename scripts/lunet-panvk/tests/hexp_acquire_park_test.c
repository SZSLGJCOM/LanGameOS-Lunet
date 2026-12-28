/* SPDX-License-Identifier: MIT
 *
 * Offline check of lunet_hexp_park_acquire (hostexport/0001, used by 0002):
 * an acquire whose sync_fd did not signal within the caller's timeout is
 * handed back and returned by the next wait, instead of being dropped from
 * the ring. No Vulkan, no device, no socket.
 *
 *   python3 tests/verify_hostexport_series.py --mesa-tree <base> --destination <dest>
 *   sh tests/run_hexp_acquire_park_test.sh <dest>
 */
#define _GNU_SOURCE
#include "lunet_hexp_proto.h"

#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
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
quiet(void *ctx, enum lunet_hexp_log_level level, const char *msg)
{
   (void)ctx;
   (void)level;
   (void)msg;
}

static int
is_open(int fd)
{
   return fcntl(fd, F_GETFD) != -1;
}

static void
test_parked_acquire_comes_back_once(void)
{
   struct lunet_hexp_session *s = lunet_hexp_session_create(quiet, NULL);
   int p[2];
   uint32_t id = 0;
   int fd = -1;
   CHECK(s != NULL);
   CHECK(pipe(p) == 0);
   CHECK(lunet_hexp_park_acquire(s, 7, p[0]) == LUNET_HEXP_OK);
   /* Returned without touching the (unconnected) socket, fd still owned. */
   CHECK(lunet_hexp_wait_acquire(s, 0, &id, &fd) == LUNET_HEXP_OK);
   CHECK(id == 7);
   CHECK(fd == p[0]);
   CHECK(is_open(fd));
   /* Only once: the next wait reads the socket, which is not connected. */
   id = 0;
   CHECK(lunet_hexp_wait_acquire(s, 0, &id, &fd) == LUNET_HEXP_IO);
   CHECK(id == 0);
   close(p[0]);
   close(p[1]);
   lunet_hexp_session_destroy(s);
}

static void
test_second_park_and_zero_id_are_refused(void)
{
   struct lunet_hexp_session *s = lunet_hexp_session_create(quiet, NULL);
   int a[2], b[2], c[2];
   uint32_t id = 0;
   int fd = -1;
   CHECK(pipe(a) == 0 && pipe(b) == 0 && pipe(c) == 0);
   CHECK(lunet_hexp_park_acquire(s, 3, a[0]) == LUNET_HEXP_OK);
   CHECK(lunet_hexp_park_acquire(s, 4, b[0]) == LUNET_HEXP_PROTOCOL);
   CHECK(!is_open(b[0])); /* refused fd is closed, not leaked */
   CHECK(lunet_hexp_wait_acquire(s, 0, &id, &fd) == LUNET_HEXP_OK);
   CHECK(id == 3 && fd == a[0]);
   CHECK(lunet_hexp_park_acquire(s, 0, c[0]) == LUNET_HEXP_PROTOCOL);
   CHECK(!is_open(c[0]));
   /* has_acquire=false acquires have no fd; they can be parked as -1 too. */
   CHECK(lunet_hexp_park_acquire(s, 5, -1) == LUNET_HEXP_OK);
   CHECK(lunet_hexp_wait_acquire(s, 0, &id, &fd) == LUNET_HEXP_OK);
   CHECK(id == 5 && fd == -1);
   close(a[0]);
   close(a[1]);
   close(b[1]);
   close(c[1]);
   lunet_hexp_session_destroy(s);
}

static void
test_destroy_closes_a_parked_fd(void)
{
   struct lunet_hexp_session *s = lunet_hexp_session_create(quiet, NULL);
   int p[2];
   CHECK(pipe(p) == 0);
   CHECK(lunet_hexp_park_acquire(s, 9, p[0]) == LUNET_HEXP_OK);
   lunet_hexp_session_destroy(s);
   CHECK(!is_open(p[0]));
   close(p[1]);
   CHECK(lunet_hexp_park_acquire(NULL, 1, -1) == LUNET_HEXP_PROTOCOL);
}

int
main(void)
{
   test_parked_acquire_comes_back_once();
   test_second_park_and_zero_id_are_refused();
   test_destroy_closes_a_parked_fd();
   if (failures) {
      fprintf(stderr, "hexp_acquire_park_test: %d failure(s)\n", failures);
      return 1;
   }
   printf("hexp_acquire_park_test: ok\n");
   return 0;
}