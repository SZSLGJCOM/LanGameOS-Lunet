/*
 * Minimal stand-in for Samba's lib/replace "replace.h", written for Lunet's PRoot build
 * (scripts/lunet-proot/build-proot.ps1). talloc.c only needs standard headers plus a few
 * helper macros; Android bionic (API 29+) provides every libc function it calls, so no
 * replacement implementations are compiled.
 */
#ifndef LUNET_TALLOC_REPLACE_SHIM_H
#define LUNET_TALLOC_REPLACE_SHIM_H

#include <errno.h>
#include <limits.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <unistd.h>

#define HAVE_VA_COPY 1
#define HAVE_CONSTRUCTOR_ATTRIBUTE 1
#define HAVE_DESTRUCTOR_ATTRIBUTE 1
#define HAVE_INTPTR_T 1
#define HAVE_UINTPTR_T 1
#define HAVE_STRNLEN 1
#define HAVE_STRNDUP 1
#define HAVE_GETAUXVAL 1
#define HAVE_SYS_AUXV_H 1

#ifndef _PUBLIC_
#define _PUBLIC_ __attribute__((visibility("default")))
#endif
#ifndef _PRIVATE_
#define _PRIVATE_ __attribute__((visibility("hidden")))
#endif
#ifndef likely
#define likely(x) __builtin_expect(!!(x), 1)
#endif
#ifndef unlikely
#define unlikely(x) __builtin_expect(!!(x), 0)
#endif
#ifndef MIN
#define MIN(a, b) ((a) < (b) ? (a) : (b))
#endif
#ifndef MAX
#define MAX(a, b) ((a) > (b) ? (a) : (b))
#endif
#ifndef discard_const
#define discard_const(ptr) ((void *)((uintptr_t)(ptr)))
#endif
#ifndef discard_const_p
#define discard_const_p(type, ptr) ((type *)discard_const(ptr))
#endif
#ifndef ARRAY_SIZE
#define ARRAY_SIZE(a) (sizeof(a) / sizeof((a)[0]))
#endif
#ifndef PRINTF_ATTRIBUTE
#define PRINTF_ATTRIBUTE(a1, a2) __attribute__((format(__printf__, a1, a2)))
#endif
#ifndef FALL_THROUGH
#define FALL_THROUGH __attribute__((fallthrough))
#endif

/* C23 memset_explicit (bionic lacks it): a memset the optimiser may not drop. */
static inline void *lunet_memset_explicit(void *s, int c, size_t n)
{
	memset(s, c, n);
	__asm__ __volatile__("" : : "r"(s) : "memory");
	return s;
}
#define memset_explicit lunet_memset_explicit

#endif /* LUNET_TALLOC_REPLACE_SHIM_H */
