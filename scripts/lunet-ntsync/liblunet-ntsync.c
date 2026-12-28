/*
 * liblunet-ntsync.so — Clean-room userspace /dev/ntsync accelerator for Wine 10/11+
 * on Linux kernels lacking the 6.14+ kernel ntsync driver (e.g. Android 14 / Linux 5.10).
 *
 * Design:
 * - If the host kernel already exposes a working /dev/ntsync and LUNET_NTSYNC_FORCE_USERSPACE
 *   is not set, opens/ioctls pass straight through to the kernel driver (future-proof for
 *   Android 16+ / Linux 6.14+).
 * - Otherwise, open("/dev/ntsync") creates a shared memory pool file (in $LUNET_NTSYNC_SHM_DIR,
 *   /dev/shm, $XDG_RUNTIME_DIR, or /tmp) backed by sparse pages and returns a real kernel fd
 *   positioned at file offset 0 (device sentinel).
 * - Each NTSYNC_IOC_CREATE_{SEM,MUTEX,EVENT} allocates a cacheline-aligned slot in the shared
 *   pool and returns a freshly opened real kernel fd pointing to the SAME pool inode with
 *   lseek() offset = slot_id * 64.
 * - Because every ntsync handle is a real Linux kernel file descriptor whose open file
 *   description carries the slot offset, wineserver can pass both inproc_device_fd and object
 *   fds to any Wine client process via standard Unix socket SCM_RIGHTS with zero sendmsg/recvmsg
 *   interposition!
 * - Client processes lazily resolve unknown fds once via fstat() + lseek(0, SEEK_CUR), mmap the
 *   shared pool on first sight, and cache fd -> (pool_idx, slot_id) in an O(1) lock-free table.
 * - All wait/signal/mutex/semaphore operations execute in-process via shared-memory atomics and
 *   cross-process Linux SYS_futex (FUTEX_WAIT_BITSET / FUTEX_WAKE), eliminating wineserver socket
 *   IPC round-trips on every synchronization call.
 *
 * Environment controls:
 *   LUNET_NO_USERSPACE_NTSYNC=1     disable userspace fallback completely
 *   LUNET_NTSYNC_FORCE_USERSPACE=1  use userspace engine even if /dev/ntsync exists (for tests)
 *   LUNET_NTSYNC_SHM_DIR=<dir>      override shared pool directory
 *   LUNET_NTSYNC_LOG=1              emit minimal init/diagnostic lines to stderr
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <linux/futex.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

#include "lunet_ntsync_uapi.h"

#define LUNET_NTSYNC_MAGIC      0x4C4E54534E433031ULL /* "LNTSNC01" */
#define LUNET_NTSYNC_VERSION    1U

/*
 * Pool capacity: 65,536 sync slots (4 MiB) + 4,096 concurrent cross-process waiters (1 MiB).
 * Backed by a sparse file in tmpfs / app storage; Linux faults only pages actually touched.
 */
#define MAX_SLOTS               65536U
#define MAX_WAITERS             4096U
#define SLOT_OFFSET_SHIFT       6U /* 64 bytes per slot id in lseek offset */
#define MAX_POOLS               8U
#define FD_CACHE_SIZE           16384U

#define OBJ_FREE                0U
#define OBJ_SEM                 1U
#define OBJ_MUTEX               2U
#define OBJ_EVENT               3U

#define SLOT_FLAG_ABANDONED     (1U << 0)
#define SLOT_FLAG_DELETED       (1U << 1)

#define WAITER_NONE             0U
#define WAITER_IDLE             0U
#define WAITER_SLEEPING         1U
#define WAITER_WOKEN            2U
#define WAITER_PULSED           3U

#ifndef FUTEX_BITSET_MATCH_ANY
#define FUTEX_BITSET_MATCH_ANY  0xffffffffU
#endif

/* 64-byte cacheline-aligned sync object slot. */
struct ntsync_slot {
	_Atomic uint32_t lock;
	_Atomic uint32_t type;
	_Atomic uint32_t generation;
	uint32_t state;        /* sem: count, mutex: lock_count, event: signaled */
	uint32_t aux;          /* sem: max,   mutex: owner_tid,  event: manual */
	uint32_t flags;        /* SLOT_FLAG_* */
	uint32_t waiter_count; /* active linked waiters */
	uint32_t waiter_head;  /* 1-based index into pool->waiters, 0 = empty */
	int32_t  creator_pid;  /* PID that created this slot */
	uint32_t _pad[7];
};
_Static_assert(sizeof(struct ntsync_slot) == 64, "ntsync_slot must be 64 bytes");

/*
 * Cross-process waiter node. Each sleeping WAIT_ANY / WAIT_ALL thread checks out one node
 * from pool->waiters[1..MAX_WAITERS-1], links its wait_entries into every target slot's
 * doubly-linked waiter list, and sleeps on node->futex.
 */
struct ntsync_wait_link {
	uint32_t slot_id;
	uint32_t prev_waiter; /* 1-based waiter idx; 0 = head */
	uint32_t next_waiter; /* 1-based waiter idx; 0 = tail */
	uint32_t obj_index;   /* index in caller's objs[] (or count for alert) */
};

struct ntsync_waiter {
	_Atomic uint32_t in_use;
	_Atomic uint32_t status;      /* WAITER_SLEEPING / WAITER_WOKEN / WAITER_PULSED */
	uint32_t pulsed_index;        /* obj_index satisfied directly by NTSYNC_IOC_EVENT_PULSE */
	uint32_t is_wait_all;         /* 0 = WAIT_ANY, 1 = WAIT_ALL */
	uint32_t link_count;
	uint32_t _pad[3];
	struct ntsync_wait_link links[NTSYNC_MAX_WAIT_COUNT + 1];
};

struct ntsync_pool_header {
	uint64_t magic;
	uint32_t version;
	uint32_t max_slots;
	uint32_t max_waiters;
	_Atomic uint32_t alloc_lock;
	_Atomic uint32_t slot_cursor;
	_Atomic uint32_t waiter_cursor;
	int32_t  creator_pid;
	char     pool_path[256];
	uint8_t  _pad[4096 - 296];
};
_Static_assert(sizeof(struct ntsync_pool_header) == 4096, "header must be 4096 bytes");

struct ntsync_pool {
	struct ntsync_pool_header hdr;
	struct ntsync_slot slots[MAX_SLOTS];       /* slot 0 reserved (device sentinel) */
	struct ntsync_waiter waiters[MAX_WAITERS]; /* waiter 0 reserved (WAITER_NONE) */
};

/* Per-process pool mapping registry. */
struct mapped_pool {
	dev_t dev;
	ino_t ino;
	struct ntsync_pool *mem;
	size_t mem_size;
	int dir_fd;
	char pool_path[256];
	bool owned_by_us;
};

/*
 * Lock-free per-process fd cache entry:
 *   0 = unknown
 *   bit 63 = valid
 *   bit 62 = is_not_ntsync (negative cache so normal ioctls pay 0 syscalls)
 *   bits 48..55 = pool_idx (0..MAX_POOLS-1)
 *   bits 0..31  = slot_id (0 = device fd, 1..MAX_SLOTS-1 = object fd)
 */
#define FDC_VALID       (1ULL << 63)
#define FDC_NOT_NTSYNC  (1ULL << 62)
#define FDC_POOL_SHIFT  48U
#define FDC_POOL_MASK   0xFFULL
#define FDC_SLOT_MASK   0xFFFFFFFFULL

static _Atomic uint64_t g_fd_cache[FD_CACHE_SIZE];
static pthread_mutex_t g_pool_mu = PTHREAD_MUTEX_INITIALIZER;
static struct mapped_pool g_pools[MAX_POOLS];
static uint32_t g_pool_count = 0;
static _Atomic uint32_t g_pool_seq = 0;

/* Real libc symbols resolved once via RTLD_NEXT. */
typedef int (*open_fn_t)(const char *, int, ...);
typedef int (*openat_fn_t)(int, const char *, int, ...);
typedef int (*ioctl_fn_t)(int, unsigned long, ...);
typedef int (*close_fn_t)(int);
typedef int (*dup_fn_t)(int);
typedef int (*dup2_fn_t)(int, int);
typedef int (*dup3_fn_t)(int, int, int);
typedef int (*fcntl_fn_t)(int, int, ...);

static open_fn_t   g_real_open;
static open_fn_t   g_real_open64;
static openat_fn_t g_real_openat;
static openat_fn_t g_real_openat64;
static ioctl_fn_t  g_real_ioctl;
static close_fn_t  g_real_close;
static dup_fn_t    g_real_dup;
static dup2_fn_t   g_real_dup2;
static dup3_fn_t   g_real_dup3;
static fcntl_fn_t  g_real_fcntl;
static pthread_once_t g_syms_once = PTHREAD_ONCE_INIT;

static void resolve_syms(void)
{
	g_real_open     = (open_fn_t)dlsym(RTLD_NEXT, "open");
	g_real_open64   = (open_fn_t)dlsym(RTLD_NEXT, "open64");
	g_real_openat   = (openat_fn_t)dlsym(RTLD_NEXT, "openat");
	g_real_openat64 = (openat_fn_t)dlsym(RTLD_NEXT, "openat64");
	g_real_ioctl    = (ioctl_fn_t)dlsym(RTLD_NEXT, "ioctl");
	g_real_close    = (close_fn_t)dlsym(RTLD_NEXT, "close");
	g_real_dup      = (dup_fn_t)dlsym(RTLD_NEXT, "dup");
	g_real_dup2     = (dup2_fn_t)dlsym(RTLD_NEXT, "dup2");
	g_real_dup3     = (dup3_fn_t)dlsym(RTLD_NEXT, "dup3");
	g_real_fcntl    = (fcntl_fn_t)dlsym(RTLD_NEXT, "fcntl");
}

static inline void ensure_syms(void)
{
	pthread_once(&g_syms_once, resolve_syms);
}

static bool env_is_1(const char *name)
{
	const char *v = getenv(name);
	return v && (v[0] == '1' || strcmp(v, "true") == 0 || strcmp(v, "yes") == 0);
}

static bool env_is_0(const char *name)
{
	const char *v = getenv(name);
	return v && (strcmp(v, "0") == 0 || strcmp(v, "false") == 0 || strcmp(v, "no") == 0);
}

static void ntsync_log(const char *fmt, ...)
{
	if (!env_is_1("LUNET_NTSYNC_LOG"))
		return;
	va_list ap;
	char buf[256];
	va_start(ap, fmt);
	vsnprintf(buf, sizeof(buf), fmt, ap);
	va_end(ap);
	fprintf(stderr, "lunet-ntsync[pid=%d]: %s\n", (int)getpid(), buf);
}

/* ---- Cross-process futex helpers ---- */

static inline int futex_wait_shared(_Atomic uint32_t *addr, uint32_t val,
				    const struct timespec *abs_ts, bool realtime)
{
	int op = FUTEX_WAIT_BITSET | (realtime ? FUTEX_CLOCK_REALTIME : 0);
	return (int)syscall(SYS_futex, (uint32_t *)addr, op, val, abs_ts,
			    NULL, FUTEX_BITSET_MATCH_ANY);
}

static inline int futex_wake_shared(_Atomic uint32_t *addr, int count)
{
	return (int)syscall(SYS_futex, (uint32_t *)addr, FUTEX_WAKE, count, NULL, NULL, 0);
}

/*
 * Fast 3-state cross-process futex mutex (0 = unlocked, 1 = locked uncontended, 2 = contended).
 * Uncontended lock/unlock is a single atomic CAS/exchange with zero syscalls.
 */
static inline void shm_lock(_Atomic uint32_t *m)
{
	uint32_t expected = 0;
	if (__builtin_expect(atomic_compare_exchange_strong_explicit(
				     m, &expected, 1, memory_order_acquire, memory_order_relaxed), 1))
		return;
	for (int spin = 0; spin < 40; spin++) {
		if (atomic_load_explicit(m, memory_order_relaxed) == 0) {
			expected = 0;
			if (atomic_compare_exchange_strong_explicit(
				    m, &expected, 1, memory_order_acquire, memory_order_relaxed))
				return;
		}
#if defined(__aarch64__)
		__asm__ volatile("yield" ::: "memory");
#elif defined(__x86_64__)
		__asm__ volatile("pause" ::: "memory");
#endif
	}
	do {
		if (expected == 2 ||
		    atomic_compare_exchange_strong_explicit(
			    m, &expected, 2, memory_order_acquire, memory_order_relaxed)) {
			syscall(SYS_futex, (uint32_t *)m, FUTEX_WAIT, 2, NULL, NULL, 0);
		}
		expected = 0;
	} while (!atomic_compare_exchange_strong_explicit(
			 m, &expected, 2, memory_order_acquire, memory_order_relaxed));
}

static inline void shm_unlock(_Atomic uint32_t *m)
{
	if (__builtin_expect(atomic_fetch_sub_explicit(m, 1, memory_order_release) != 1, 0)) {
		atomic_store_explicit(m, 0, memory_order_release);
		futex_wake_shared(m, 1);
	}
}

/* ---- Process-local fd cache ---- */

static inline void fd_cache_clear(int fd)
{
	if (fd >= 0 && (uint32_t)fd < FD_CACHE_SIZE)
		atomic_store_explicit(&g_fd_cache[fd], 0, memory_order_release);
}

static inline void fd_cache_set(int fd, uint32_t pool_idx, uint32_t slot_id)
{
	if (fd >= 0 && (uint32_t)fd < FD_CACHE_SIZE) {
		uint64_t val = FDC_VALID |
			       (((uint64_t)pool_idx & FDC_POOL_MASK) << FDC_POOL_SHIFT) |
			       ((uint64_t)slot_id & FDC_SLOT_MASK);
		atomic_store_explicit(&g_fd_cache[fd], val, memory_order_release);
	}
}

static inline void fd_cache_set_negative(int fd)
{
	if (fd >= 0 && (uint32_t)fd < FD_CACHE_SIZE) {
		atomic_store_explicit(&g_fd_cache[fd], FDC_VALID | FDC_NOT_NTSYNC,
				      memory_order_release);
	}
}

static int find_or_map_pool_locked(int fd, const struct stat *st)
{
	for (uint32_t i = 0; i < g_pool_count; i++) {
		if (g_pools[i].dev == st->st_dev && g_pools[i].ino == st->st_ino)
			return (int)i;
	}
	if (g_pool_count >= MAX_POOLS)
		return -1;
	if (!S_ISREG(st->st_mode) || (size_t)st->st_size < sizeof(struct ntsync_pool))
		return -1;

	uint64_t magic = 0;
	if (pread(fd, &magic, sizeof(magic), 0) != (ssize_t)sizeof(magic) ||
	    magic != LUNET_NTSYNC_MAGIC)
		return -1;

	void *mem = mmap(NULL, sizeof(struct ntsync_pool), PROT_READ | PROT_WRITE,
			 MAP_SHARED, fd, 0);
	if (mem == MAP_FAILED)
		return -1;

	struct ntsync_pool *pool = (struct ntsync_pool *)mem;
	if (pool->hdr.magic != LUNET_NTSYNC_MAGIC || pool->hdr.version != LUNET_NTSYNC_VERSION) {
		munmap(mem, sizeof(struct ntsync_pool));
		return -1;
	}

	uint32_t idx = g_pool_count;
	g_pools[idx].dev = st->st_dev;
	g_pools[idx].ino = st->st_ino;
	g_pools[idx].mem = pool;
	g_pools[idx].mem_size = sizeof(struct ntsync_pool);
	g_pools[idx].dir_fd = -1;
	snprintf(g_pools[idx].pool_path, sizeof(g_pools[idx].pool_path), "%s", pool->hdr.pool_path);
	g_pools[idx].owned_by_us = false;
	atomic_thread_fence(memory_order_release);
	g_pool_count = idx + 1;
	return (int)idx;
}

static bool resolve_ntsync_fd(int fd, uint32_t *out_pool_idx, uint32_t *out_slot_id)
{
	if (fd < 0)
		return false;
	if ((uint32_t)fd < FD_CACHE_SIZE) {
		uint64_t cached = atomic_load_explicit(&g_fd_cache[fd], memory_order_acquire);
		if (cached & FDC_VALID) {
			if (cached & FDC_NOT_NTSYNC)
				return false;
			*out_pool_idx = (uint32_t)((cached >> FDC_POOL_SHIFT) & FDC_POOL_MASK);
			*out_slot_id = (uint32_t)(cached & FDC_SLOT_MASK);
			return true;
		}
	}

	struct stat st;
	if (fstat(fd, &st) != 0)
		return false;
	if (!S_ISREG(st.st_mode) || (size_t)st.st_size != sizeof(struct ntsync_pool)) {
		fd_cache_set_negative(fd);
		return false;
	}

	pthread_mutex_lock(&g_pool_mu);
	int pool_idx = find_or_map_pool_locked(fd, &st);
	pthread_mutex_unlock(&g_pool_mu);
	if (pool_idx < 0) {
		fd_cache_set_negative(fd);
		return false;
	}

	off_t off = lseek(fd, 0, SEEK_CUR);
	if (off < 0 || (off & ((1LL << SLOT_OFFSET_SHIFT) - 1)) != 0) {
		fd_cache_set_negative(fd);
		return false;
	}
	uint64_t slot_id = (uint64_t)off >> SLOT_OFFSET_SHIFT;
	if (slot_id >= MAX_SLOTS) {
		fd_cache_set_negative(fd);
		return false;
	}

	fd_cache_set(fd, (uint32_t)pool_idx, (uint32_t)slot_id);
	*out_pool_idx = (uint32_t)pool_idx;
	*out_slot_id = (uint32_t)slot_id;
	return true;
}

/* ---- Pool creation & cleanup ---- */

static int open_pool_file_in(const char *dir, char *out_path, size_t out_sz)
{
	if (!dir || !dir[0])
		return -1;
	uint32_t seq = atomic_fetch_add(&g_pool_seq, 1);
	int n = snprintf(out_path, out_sz, "%s/lunet-ntsync-%u-%u-%u.shm",
			 dir, (unsigned)getuid(), (unsigned)getpid(), seq);
	if (n <= 0 || (size_t)n >= out_sz)
		return -1;
	return g_real_openat(AT_FDCWD, out_path,
			     O_RDWR | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
}

static int create_userspace_device_fd(int open_flags)
{
	char path[256];
	int fd = open_pool_file_in(getenv("LUNET_NTSYNC_SHM_DIR"), path, sizeof(path));
	if (fd < 0)
		fd = open_pool_file_in("/dev/shm", path, sizeof(path));
	if (fd < 0)
		fd = open_pool_file_in(getenv("XDG_RUNTIME_DIR"), path, sizeof(path));
	if (fd < 0)
		fd = open_pool_file_in("/tmp", path, sizeof(path));
	if (fd < 0)
		return -1;

	if (ftruncate(fd, (off_t)sizeof(struct ntsync_pool)) != 0) {
		int saved = errno;
		g_real_close(fd);
		unlink(path);
		errno = saved;
		return -1;
	}

	void *mem = mmap(NULL, sizeof(struct ntsync_pool), PROT_READ | PROT_WRITE,
			 MAP_SHARED, fd, 0);
	if (mem == MAP_FAILED) {
		int saved = errno;
		g_real_close(fd);
		unlink(path);
		errno = saved;
		return -1;
	}

	struct ntsync_pool *pool = (struct ntsync_pool *)mem;
	pool->hdr.version = LUNET_NTSYNC_VERSION;
	pool->hdr.max_slots = MAX_SLOTS;
	pool->hdr.max_waiters = MAX_WAITERS;
	atomic_store(&pool->hdr.alloc_lock, 0);
	atomic_store(&pool->hdr.slot_cursor, 1);
	atomic_store(&pool->hdr.waiter_cursor, 1);
	pool->hdr.creator_pid = (int32_t)getpid();
	snprintf(pool->hdr.pool_path, sizeof(pool->hdr.pool_path), "%s", path);
	atomic_thread_fence(memory_order_release);
	pool->hdr.magic = LUNET_NTSYNC_MAGIC;

	struct stat st;
	if (fstat(fd, &st) != 0) {
		int saved = errno;
		munmap(mem, sizeof(struct ntsync_pool));
		g_real_close(fd);
		unlink(path);
		errno = saved;
		return -1;
	}

	if (!(open_flags & O_CLOEXEC)) {
		int cur = g_real_fcntl(fd, F_GETFD, 0);
		if (cur >= 0)
			g_real_fcntl(fd, F_SETFD, cur & ~FD_CLOEXEC);
	}

	pthread_mutex_lock(&g_pool_mu);
	if (g_pool_count >= MAX_POOLS) {
		pthread_mutex_unlock(&g_pool_mu);
		munmap(mem, sizeof(struct ntsync_pool));
		g_real_close(fd);
		unlink(path);
		errno = EMFILE;
		return -1;
	}
	uint32_t idx = g_pool_count;
	g_pools[idx].dev = st.st_dev;
	g_pools[idx].ino = st.st_ino;
	g_pools[idx].mem = pool;
	g_pools[idx].mem_size = sizeof(struct ntsync_pool);
	g_pools[idx].dir_fd = -1;
	snprintf(g_pools[idx].pool_path, sizeof(g_pools[idx].pool_path), "%s", path);
	g_pools[idx].owned_by_us = true;
	atomic_thread_fence(memory_order_release);
	g_pool_count = idx + 1;
	pthread_mutex_unlock(&g_pool_mu);

	(void)lseek(fd, 0, SEEK_SET);
	fd_cache_set(fd, idx, 0);
	ntsync_log("created userspace /dev/ntsync pool=%s fd=%d", path, fd);
	return fd;
}

__attribute__((destructor))
static void lunet_ntsync_cleanup_pools(void)
{
	pid_t me = getpid();
	for (uint32_t i = 0; i < g_pool_count; i++) {
		if (g_pools[i].owned_by_us && g_pools[i].mem &&
		    g_pools[i].mem->hdr.creator_pid == (int32_t)me &&
		    g_pools[i].pool_path[0]) {
			unlink(g_pools[i].pool_path);
		}
	}
}

/* ---- Slot & waiter allocation ---- */

static uint32_t alloc_slot(struct ntsync_pool *pool, uint32_t type,
			   uint32_t state, uint32_t aux)
{
	shm_lock(&pool->hdr.alloc_lock);
	uint32_t start = atomic_load_explicit(&pool->hdr.slot_cursor, memory_order_relaxed);
	if (start == 0 || start >= MAX_SLOTS)
		start = 1;
	uint32_t chosen = 0;
	for (uint32_t step = 0; step < MAX_SLOTS - 1; step++) {
		uint32_t id = start + step;
		if (id >= MAX_SLOTS)
			id -= (MAX_SLOTS - 1);
		if (atomic_load_explicit(&pool->slots[id].type, memory_order_acquire) == OBJ_FREE) {
			chosen = id;
			uint32_t next = id + 1;
			if (next >= MAX_SLOTS)
				next = 1;
			atomic_store_explicit(&pool->hdr.slot_cursor, next, memory_order_relaxed);
			break;
		}
	}
	if (chosen != 0) {
		struct ntsync_slot *s = &pool->slots[chosen];
		shm_lock(&s->lock);
		s->state = state;
		s->aux = aux;
		s->flags = 0;
		s->waiter_count = 0;
		s->waiter_head = WAITER_NONE;
		s->creator_pid = (int32_t)getpid();
		atomic_fetch_add_explicit(&s->generation, 1, memory_order_relaxed);
		atomic_store_explicit(&s->type, type, memory_order_release);
		shm_unlock(&s->lock);
	}
	shm_unlock(&pool->hdr.alloc_lock);
	return chosen;
}

static void release_slot_if_unused_locked(struct ntsync_slot *s)
{
	if ((s->flags & SLOT_FLAG_DELETED) && s->waiter_count == 0) {
		s->state = 0;
		s->aux = 0;
		s->flags = 0;
		s->waiter_head = WAITER_NONE;
		s->creator_pid = 0;
		atomic_fetch_add_explicit(&s->generation, 1, memory_order_relaxed);
		atomic_store_explicit(&s->type, OBJ_FREE, memory_order_release);
	}
}

static void destroy_slot_if_creator(uint32_t pool_idx, uint32_t slot_id)
{
	if (pool_idx >= g_pool_count || slot_id == 0 || slot_id >= MAX_SLOTS)
		return;
	struct ntsync_pool *pool = g_pools[pool_idx].mem;
	struct ntsync_slot *s = &pool->slots[slot_id];
	pid_t me = getpid();
	shm_lock(&s->lock);
	if (atomic_load_explicit(&s->type, memory_order_relaxed) != OBJ_FREE &&
	    s->creator_pid == (int32_t)me) {
		s->flags |= SLOT_FLAG_DELETED;
		release_slot_if_unused_locked(s);
	}
	shm_unlock(&s->lock);
}

static uint32_t alloc_waiter(struct ntsync_pool *pool)
{
	uint32_t start = atomic_fetch_add_explicit(&pool->hdr.waiter_cursor, 1, memory_order_relaxed);
	start = (start % (MAX_WAITERS - 1)) + 1;
	for (uint32_t step = 0; step < MAX_WAITERS - 1; step++) {
		uint32_t id = start + step;
		if (id >= MAX_WAITERS)
			id -= (MAX_WAITERS - 1);
		uint32_t expected = 0;
		if (atomic_compare_exchange_strong_explicit(
			    &pool->waiters[id].in_use, &expected, 1,
			    memory_order_acquire, memory_order_relaxed)) {
			return id;
		}
	}
	return WAITER_NONE;
}

static void free_waiter(struct ntsync_pool *pool, uint32_t wid)
{
	if (wid == WAITER_NONE || wid >= MAX_WAITERS)
		return;
	atomic_store_explicit(&pool->waiters[wid].status, WAITER_IDLE, memory_order_relaxed);
	atomic_store_explicit(&pool->waiters[wid].in_use, 0, memory_order_release);
}

static struct ntsync_wait_link *find_waiter_link(struct ntsync_waiter *w, uint32_t slot_id)
{
	for (uint32_t i = 0; i < w->link_count; i++) {
		if (w->links[i].slot_id == slot_id)
			return &w->links[i];
	}
	return NULL;
}

/* Caller MUST hold s->lock. */
static void slot_link_waiter_locked(struct ntsync_pool *pool, uint32_t slot_id,
				    uint32_t wid, uint32_t link_idx)
{
	struct ntsync_slot *s = &pool->slots[slot_id];
	struct ntsync_waiter *w = &pool->waiters[wid];
	struct ntsync_wait_link *lnk = &w->links[link_idx];
	uint32_t old_head = s->waiter_head;
	lnk->prev_waiter = WAITER_NONE;
	lnk->next_waiter = old_head;
	if (old_head != WAITER_NONE) {
		struct ntsync_wait_link *head_lnk = find_waiter_link(&pool->waiters[old_head], slot_id);
		if (head_lnk)
			head_lnk->prev_waiter = wid;
	}
	s->waiter_head = wid;
	s->waiter_count++;
}

/* Caller MUST hold s->lock. */
static void slot_unlink_waiter_locked(struct ntsync_pool *pool, uint32_t slot_id,
				      uint32_t wid, uint32_t link_idx)
{
	struct ntsync_slot *s = &pool->slots[slot_id];
	struct ntsync_waiter *w = &pool->waiters[wid];
	struct ntsync_wait_link *lnk = &w->links[link_idx];
	uint32_t prev = lnk->prev_waiter;
	uint32_t next = lnk->next_waiter;
	if (prev != WAITER_NONE) {
		struct ntsync_wait_link *prev_lnk = find_waiter_link(&pool->waiters[prev], slot_id);
		if (prev_lnk)
			prev_lnk->next_waiter = next;
	} else if (s->waiter_head == wid) {
		s->waiter_head = next;
	}
	if (next != WAITER_NONE) {
		struct ntsync_wait_link *next_lnk = find_waiter_link(&pool->waiters[next], slot_id);
		if (next_lnk)
			next_lnk->prev_waiter = prev;
	}
	lnk->prev_waiter = WAITER_NONE;
	lnk->next_waiter = WAITER_NONE;
	if (s->waiter_count > 0)
		s->waiter_count--;
	release_slot_if_unused_locked(s);
}

/*
 * Wake waiters linked on slot `slot_id`. Caller MUST hold s->lock.
 * - wake_all = true: wake every linked waiter (e.g. manual-reset event or WAIT_ALL participants).
 * - wake_all = false: wake up to `budget` waiters (note: we wake WAIT_ALL waiters without
 *   consuming budget, or conservatively wake all sleeping waiters on auto-reset/sem if needed
 *   so no WAIT_ANY/WAIT_ALL waiter is starved; waking all contending waiters is completely safe
 *   because each re-acquires the slot lock atomically upon wakeup).
 */
static void slot_wake_waiters_locked(struct ntsync_pool *pool, uint32_t slot_id,
				     bool wake_all, uint32_t budget, bool is_pulse)
{
	struct ntsync_slot *s = &pool->slots[slot_id];
	uint32_t wid = s->waiter_head;
	uint32_t woken = 0;

	while (wid != WAITER_NONE) {
		struct ntsync_waiter *w = &pool->waiters[wid];
		struct ntsync_wait_link *lnk = find_waiter_link(w, slot_id);
		uint32_t next = lnk ? lnk->next_waiter : WAITER_NONE;

		if (is_pulse) {
			/* PulseEvent wakes only WAIT_ANY waiters currently blocked on this event. */
			if (!w->is_wait_all) {
				uint32_t expected = WAITER_SLEEPING;
				if (atomic_compare_exchange_strong_explicit(
					    &w->status, &expected, WAITER_PULSED,
					    memory_order_acq_rel, memory_order_relaxed)) {
					w->pulsed_index = lnk ? lnk->obj_index : 0;
					futex_wake_shared(&w->status, 1);
					woken++;
					if (!wake_all && woken >= budget)
						break;
				}
			}
		} else {
			uint32_t expected = WAITER_SLEEPING;
			if (atomic_compare_exchange_strong_explicit(
				    &w->status, &expected, WAITER_WOKEN,
				    memory_order_acq_rel, memory_order_relaxed)) {
				futex_wake_shared(&w->status, 1);
				if (!w->is_wait_all)
					woken++;
				if (!wake_all && woken >= budget)
					break;
			}
		}
		wid = next;
	}
}

/* ---- Single-object predicates & state transitions (caller holds s->lock) ---- */

static bool slot_is_signaled_locked(const struct ntsync_slot *s, uint32_t owner)
{
	switch (atomic_load_explicit(&s->type, memory_order_relaxed)) {
	case OBJ_SEM:
		return s->state > 0;
	case OBJ_EVENT:
		return s->state != 0;
	case OBJ_MUTEX:
		if (s->flags & SLOT_FLAG_ABANDONED)
			return true;
		if (s->state == 0)
			return true;
		return (owner != 0 && s->aux == owner && s->state < UINT32_MAX);
	default:
		return false;
	}
}

/* Returns 0 on normal acquire, 1 on EOWNERDEAD acquire. Caller already verified signaled. */
static int slot_consume_locked(struct ntsync_slot *s, uint32_t owner)
{
	switch (atomic_load_explicit(&s->type, memory_order_relaxed)) {
	case OBJ_SEM:
		s->state--;
		return 0;
	case OBJ_EVENT:
		if (!s->aux) /* auto-reset */
			s->state = 0;
		return 0;
	case OBJ_MUTEX: {
		int abandoned = (s->flags & SLOT_FLAG_ABANDONED) ? 1 : 0;
		s->flags &= ~SLOT_FLAG_ABANDONED;
		if (s->state == 0 || abandoned) {
			s->aux = owner;
			s->state = 1;
		} else {
			s->state++;
		}
		return abandoned;
	}
	default:
		return 0;
	}
}

/* ---- Object creation ---- */

static int open_slot_fd(uint32_t pool_idx, uint32_t slot_id)
{
	const char *path = g_pools[pool_idx].pool_path;
	int fd = g_real_openat(AT_FDCWD, path, O_RDWR | O_CLOEXEC, 0);
	if (fd < 0)
		return -1;
	off_t target = (off_t)((uint64_t)slot_id << SLOT_OFFSET_SHIFT);
	if (lseek(fd, target, SEEK_SET) != target) {
		int saved = errno;
		g_real_close(fd);
		errno = saved;
		return -1;
	}
	fd_cache_set(fd, pool_idx, slot_id);
	return fd;
}

static int handle_create_sem(uint32_t pool_idx, const struct ntsync_sem_args *args)
{
	if (!args || args->max == 0 || args->count > args->max) {
		errno = EINVAL;
		return -1;
	}
	uint32_t slot_id = alloc_slot(g_pools[pool_idx].mem, OBJ_SEM, args->count, args->max);
	if (slot_id == 0) {
		errno = ENOMEM;
		return -1;
	}
	int fd = open_slot_fd(pool_idx, slot_id);
	if (fd < 0) {
		int saved = errno;
		destroy_slot_if_creator(pool_idx, slot_id);
		errno = saved;
		return -1;
	}
	return fd;
}

static int handle_create_mutex(uint32_t pool_idx, const struct ntsync_mutex_args *args)
{
	if (!args) {
		errno = EINVAL;
		return -1;
	}
	if ((args->owner == 0) != (args->count == 0)) {
		errno = EINVAL;
		return -1;
	}
	uint32_t slot_id = alloc_slot(g_pools[pool_idx].mem, OBJ_MUTEX, args->count, args->owner);
	if (slot_id == 0) {
		errno = ENOMEM;
		return -1;
	}
	int fd = open_slot_fd(pool_idx, slot_id);
	if (fd < 0) {
		int saved = errno;
		destroy_slot_if_creator(pool_idx, slot_id);
		errno = saved;
		return -1;
	}
	return fd;
}

static int handle_create_event(uint32_t pool_idx, const struct ntsync_event_args *args)
{
	if (!args) {
		errno = EINVAL;
		return -1;
	}
	uint32_t slot_id = alloc_slot(g_pools[pool_idx].mem, OBJ_EVENT,
				      args->signaled ? 1U : 0U, args->manual ? 1U : 0U);
	if (slot_id == 0) {
		errno = ENOMEM;
		return -1;
	}
	int fd = open_slot_fd(pool_idx, slot_id);
	if (fd < 0) {
		int saved = errno;
		destroy_slot_if_creator(pool_idx, slot_id);
		errno = saved;
		return -1;
	}
	return fd;
}

/* ---- Object operations ---- */

static int handle_sem_release(struct ntsync_pool *pool, uint32_t slot_id, uint32_t *count_ptr)
{
	if (!count_ptr) {
		errno = EFAULT;
		return -1;
	}
	uint32_t add = *count_ptr;
	struct ntsync_slot *s = &pool->slots[slot_id];
	shm_lock(&s->lock);
	if (atomic_load_explicit(&s->type, memory_order_relaxed) != OBJ_SEM) {
		shm_unlock(&s->lock);
		errno = EINVAL;
		return -1;
	}
	uint32_t prev = s->state;
	if (add > s->aux || prev > s->aux - add) {
		shm_unlock(&s->lock);
		errno = EOVERFLOW;
		return -1;
	}
	s->state = prev + add;
	if (add > 0 && s->waiter_count > 0)
		slot_wake_waiters_locked(pool, slot_id, false, add, false);
	shm_unlock(&s->lock);
	*count_ptr = prev;
	return 0;
}

static int handle_sem_read(struct ntsync_pool *pool, uint32_t slot_id, struct ntsync_sem_args *out)
{
	if (!out) {
		errno = EFAULT;
		return -1;
	}
	struct ntsync_slot *s = &pool->slots[slot_id];
	shm_lock(&s->lock);
	if (atomic_load_explicit(&s->type, memory_order_relaxed) != OBJ_SEM) {
		shm_unlock(&s->lock);
		errno = EINVAL;
		return -1;
	}
	out->count = s->state;
	out->max = s->aux;
	shm_unlock(&s->lock);
	return 0;
}

static int handle_mutex_unlock(struct ntsync_pool *pool, uint32_t slot_id,
			       struct ntsync_mutex_args *args)
{
	if (!args || args->owner == 0) {
		errno = EINVAL;
		return -1;
	}
	struct ntsync_slot *s = &pool->slots[slot_id];
	shm_lock(&s->lock);
	if (atomic_load_explicit(&s->type, memory_order_relaxed) != OBJ_MUTEX) {
		shm_unlock(&s->lock);
		errno = EINVAL;
		return -1;
	}
	if (s->state == 0 || s->aux != args->owner) {
		shm_unlock(&s->lock);
		errno = EPERM;
		return -1;
	}
	uint32_t prev_count = s->state;
	s->state--;
	if (s->state == 0) {
		s->aux = 0;
		if (s->waiter_count > 0)
			slot_wake_waiters_locked(pool, slot_id, false, 1, false);
	}
	shm_unlock(&s->lock);
	args->count = prev_count;
	return 0;
}

static int handle_mutex_kill(struct ntsync_pool *pool, uint32_t slot_id, const uint32_t *owner_ptr)
{
	if (!owner_ptr || *owner_ptr == 0) {
		errno = EINVAL;
		return -1;
	}
	uint32_t tid = *owner_ptr;
	struct ntsync_slot *s = &pool->slots[slot_id];
	shm_lock(&s->lock);
	if (atomic_load_explicit(&s->type, memory_order_relaxed) != OBJ_MUTEX) {
		shm_unlock(&s->lock);
		errno = EINVAL;
		return -1;
	}
	if (s->state == 0 || s->aux != tid) {
		shm_unlock(&s->lock);
		errno = EPERM;
		return -1;
	}
	s->state = 0;
	s->aux = 0;
	s->flags |= SLOT_FLAG_ABANDONED;
	if (s->waiter_count > 0)
		slot_wake_waiters_locked(pool, slot_id, false, 1, false);
	shm_unlock(&s->lock);
	return 0;
}

static int handle_mutex_read(struct ntsync_pool *pool, uint32_t slot_id,
			     struct ntsync_mutex_args *out)
{
	if (!out) {
		errno = EFAULT;
		return -1;
	}
	struct ntsync_slot *s = &pool->slots[slot_id];
	shm_lock(&s->lock);
	if (atomic_load_explicit(&s->type, memory_order_relaxed) != OBJ_MUTEX) {
		shm_unlock(&s->lock);
		errno = EINVAL;
		return -1;
	}
	if (s->flags & SLOT_FLAG_ABANDONED) {
		shm_unlock(&s->lock);
		errno = EOWNERDEAD;
		return -1;
	}
	out->owner = s->aux;
	out->count = s->state;
	shm_unlock(&s->lock);
	return 0;
}

static int handle_event_set(struct ntsync_pool *pool, uint32_t slot_id, uint32_t *prev_ptr)
{
	struct ntsync_slot *s = &pool->slots[slot_id];
	shm_lock(&s->lock);
	if (atomic_load_explicit(&s->type, memory_order_relaxed) != OBJ_EVENT) {
		shm_unlock(&s->lock);
		errno = EINVAL;
		return -1;
	}
	uint32_t prev = s->state;
	s->state = 1;
	if (s->waiter_count > 0) {
		bool manual = (s->aux != 0);
		slot_wake_waiters_locked(pool, slot_id, manual, 1, false);
	}
	shm_unlock(&s->lock);
	if (prev_ptr)
		*prev_ptr = prev;
	return 0;
}

static int handle_event_reset(struct ntsync_pool *pool, uint32_t slot_id, uint32_t *prev_ptr)
{
	struct ntsync_slot *s = &pool->slots[slot_id];
	shm_lock(&s->lock);
	if (atomic_load_explicit(&s->type, memory_order_relaxed) != OBJ_EVENT) {
		shm_unlock(&s->lock);
		errno = EINVAL;
		return -1;
	}
	uint32_t prev = s->state;
	s->state = 0;
	shm_unlock(&s->lock);
	if (prev_ptr)
		*prev_ptr = prev;
	return 0;
}

static int handle_event_pulse(struct ntsync_pool *pool, uint32_t slot_id, uint32_t *prev_ptr)
{
	struct ntsync_slot *s = &pool->slots[slot_id];
	shm_lock(&s->lock);
	if (atomic_load_explicit(&s->type, memory_order_relaxed) != OBJ_EVENT) {
		shm_unlock(&s->lock);
		errno = EINVAL;
		return -1;
	}
	uint32_t prev = s->state;
	if (s->waiter_count > 0) {
		bool manual = (s->aux != 0);
		slot_wake_waiters_locked(pool, slot_id, manual, 1, true);
	}
	s->state = 0;
	shm_unlock(&s->lock);
	if (prev_ptr)
		*prev_ptr = prev;
	return 0;
}

static int handle_event_read(struct ntsync_pool *pool, uint32_t slot_id,
			     struct ntsync_event_args *out)
{
	if (!out) {
		errno = EFAULT;
		return -1;
	}
	struct ntsync_slot *s = &pool->slots[slot_id];
	shm_lock(&s->lock);
	if (atomic_load_explicit(&s->type, memory_order_relaxed) != OBJ_EVENT) {
		shm_unlock(&s->lock);
		errno = EINVAL;
		return -1;
	}
	out->manual = s->aux;
	out->signaled = s->state;
	shm_unlock(&s->lock);
	return 0;
}

/* ---- Wait operations (WAIT_ANY / WAIT_ALL) ---- */

static inline uint64_t now_ns(bool realtime)
{
	struct timespec ts;
	clock_gettime(realtime ? CLOCK_REALTIME : CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static inline void ns_to_timespec(uint64_t ns, struct timespec *ts)
{
	ts->tv_sec = (time_t)(ns / 1000000000ULL);
	ts->tv_nsec = (long)(ns % 1000000000ULL);
}

/* Sort slot_ids ascending and deduplicate for deadlock-free multi-lock acquisition. */
static uint32_t build_sorted_unique_slots(const uint32_t *slots, uint32_t n, uint32_t *out)
{
	uint32_t m = 0;
	for (uint32_t i = 0; i < n; i++) {
		uint32_t v = slots[i];
		uint32_t pos = m;
		bool dup = false;
		for (uint32_t j = 0; j < m; j++) {
			if (out[j] == v) {
				dup = true;
				break;
			}
			if (out[j] > v) {
				pos = j;
				break;
			}
		}
		if (dup)
			continue;
		for (uint32_t j = m; j > pos; j--)
			out[j] = out[j - 1];
		out[pos] = v;
		m++;
	}
	return m;
}

static bool try_acquire_any(struct ntsync_pool *pool, const uint32_t *slots,
			    uint32_t count, uint32_t alert_slot, uint32_t owner,
			    uint32_t *out_index, bool *out_ownerdead)
{
	for (uint32_t i = 0; i < count; i++) {
		struct ntsync_slot *s = &pool->slots[slots[i]];
		shm_lock(&s->lock);
		if (slot_is_signaled_locked(s, owner)) {
			int dead = slot_consume_locked(s, owner);
			shm_unlock(&s->lock);
			*out_index = i;
			*out_ownerdead = (dead != 0);
			return true;
		}
		shm_unlock(&s->lock);
	}
	if (alert_slot != 0) {
		struct ntsync_slot *a = &pool->slots[alert_slot];
		shm_lock(&a->lock);
		if (slot_is_signaled_locked(a, owner)) {
			(void)slot_consume_locked(a, owner);
			shm_unlock(&a->lock);
			*out_index = count;
			*out_ownerdead = false;
			return true;
		}
		shm_unlock(&a->lock);
	}
	return false;
}

static bool try_acquire_all(struct ntsync_pool *pool, const uint32_t *slots,
			    uint32_t count, const uint32_t *sorted_slots,
			    uint32_t alert_slot, uint32_t owner,
			    uint32_t *out_index, bool *out_ownerdead)
{
	/* Lock all waited slots in strictly ascending slot_id order to guarantee zero AB-BA deadlocks. */
	for (uint32_t i = 0; i < count; i++)
		shm_lock(&pool->slots[sorted_slots[i]].lock);

	bool all_ready = true;
	for (uint32_t i = 0; i < count; i++) {
		if (!slot_is_signaled_locked(&pool->slots[slots[i]], owner)) {
			all_ready = false;
			break;
		}
	}

	if (all_ready) {
		bool any_dead = false;
		for (uint32_t i = 0; i < count; i++) {
			if (slot_consume_locked(&pool->slots[slots[i]], owner))
				any_dead = true;
		}
		for (uint32_t i = count; i > 0; i--)
			shm_unlock(&pool->slots[sorted_slots[i - 1]].lock);
		*out_index = 0;
		*out_ownerdead = any_dead;
		return true;
	}

	for (uint32_t i = count; i > 0; i--)
		shm_unlock(&pool->slots[sorted_slots[i - 1]].lock);

	/* Check alert event if WAIT_ALL could not be satisfied immediately. */
	if (alert_slot != 0) {
		struct ntsync_slot *a = &pool->slots[alert_slot];
		shm_lock(&a->lock);
		if (slot_is_signaled_locked(a, owner)) {
			(void)slot_consume_locked(a, owner);
			shm_unlock(&a->lock);
			*out_index = count;
			*out_ownerdead = false;
			return true;
		}
		shm_unlock(&a->lock);
	}
	return false;
}

static int handle_wait(uint32_t dev_pool_idx, struct ntsync_wait_args *args, bool wait_all)
{
	if (!args || args->pad != 0 || (args->flags & ~NTSYNC_WAIT_REALTIME) != 0) {
		errno = EINVAL;
		return -1;
	}
	if (args->count > NTSYNC_MAX_WAIT_COUNT) {
		errno = EINVAL;
		return -1;
	}
	if (args->count > 0 && args->objs == 0) {
		errno = EFAULT;
		return -1;
	}

	struct ntsync_pool *pool = g_pools[dev_pool_idx].mem;
	const uint32_t *fds = (const uint32_t *)(uintptr_t)args->objs;
	uint32_t slots[NTSYNC_MAX_WAIT_COUNT];
	uint32_t alert_slot = 0;
	bool has_mutex = false;

	for (uint32_t i = 0; i < args->count; i++) {
		uint32_t p_idx = 0, s_id = 0;
		if (!resolve_ntsync_fd((int)fds[i], &p_idx, &s_id) ||
		    p_idx != dev_pool_idx || s_id == 0) {
			errno = EINVAL;
			return -1;
		}
		if (atomic_load_explicit(&pool->slots[s_id].type, memory_order_acquire) == OBJ_MUTEX)
			has_mutex = true;
		slots[i] = s_id;
	}

	if (has_mutex && args->owner == 0) {
		errno = EINVAL;
		return -1;
	}

	if (args->alert != 0) {
		uint32_t p_idx = 0, s_id = 0;
		if (!resolve_ntsync_fd((int)args->alert, &p_idx, &s_id) ||
		    p_idx != dev_pool_idx || s_id == 0 ||
		    atomic_load_explicit(&pool->slots[s_id].type, memory_order_acquire) != OBJ_EVENT) {
			errno = EINVAL;
			return -1;
		}
		alert_slot = s_id;
	}

	uint32_t sorted_wait_all[NTSYNC_MAX_WAIT_COUNT];
	if (wait_all && args->count > 0) {
		uint32_t uniq = build_sorted_unique_slots(slots, args->count, sorted_wait_all);
		if (uniq != args->count) {
			/* Linux ntsync kernel driver rejects duplicate objects in WAIT_ALL with EINVAL. */
			errno = EINVAL;
			return -1;
		}
	}

	/* 1. Fast path: try acquiring without allocating a waiter node or entering futex. */
	uint32_t got_idx = 0;
	bool ownerdead = false;
	if (args->count > 0 || alert_slot != 0) {
		bool ok = wait_all
			? try_acquire_all(pool, slots, args->count, sorted_wait_all,
					  alert_slot, args->owner, &got_idx, &ownerdead)
			: try_acquire_any(pool, slots, args->count,
					  alert_slot, args->owner, &got_idx, &ownerdead);
		if (ok) {
			args->index = got_idx;
			if (ownerdead) {
				errno = EOWNERDEAD;
				return -1;
			}
			return 0;
		}
	}

	bool infinite = (args->timeout == ~0ULL);
	bool realtime = (args->flags & NTSYNC_WAIT_REALTIME) != 0;
	if (!infinite && args->timeout <= now_ns(realtime)) {
		errno = ETIMEDOUT;
		return -1;
	}

	/* Special case: waiting on 0 objects and no alert (pure timed sleep). */
	if (args->count == 0 && alert_slot == 0) {
		if (infinite) {
			/* Sleep until interrupted by signal. */
			_Atomic uint32_t dummy = 0;
			int r = futex_wait_shared(&dummy, 0, NULL, false);
			if (r < 0 && errno == EINTR)
				return -1;
			errno = EINTR;
			return -1;
		}
		struct timespec abs_ts;
		ns_to_timespec(args->timeout, &abs_ts);
		_Atomic uint32_t dummy = 0;
		int r = futex_wait_shared(&dummy, 0, &abs_ts, realtime);
		if (r < 0 && errno == EINTR)
			return -1;
		errno = ETIMEDOUT;
		return -1;
	}

	/* 2. Slow path: allocate cross-process waiter node and link into all unique watched slots. */
	uint32_t wid = alloc_waiter(pool);
	if (wid == WAITER_NONE) {
		errno = ENOMEM;
		return -1;
	}
	struct ntsync_waiter *w = &pool->waiters[wid];
	w->is_wait_all = wait_all ? 1U : 0U;
	w->pulsed_index = 0;

	/* Deduplicate watched slots (keep earliest obj_index for each slot). */
	uint32_t link_count = 0;
	for (uint32_t i = 0; i < args->count; i++) {
		bool seen = false;
		for (uint32_t j = 0; j < link_count; j++) {
			if (w->links[j].slot_id == slots[i]) {
				seen = true;
				break;
			}
		}
		if (!seen) {
			w->links[link_count].slot_id = slots[i];
			w->links[link_count].obj_index = i;
			w->links[link_count].prev_waiter = WAITER_NONE;
			w->links[link_count].next_waiter = WAITER_NONE;
			link_count++;
		}
	}
	if (alert_slot != 0) {
		bool seen = false;
		for (uint32_t j = 0; j < link_count; j++) {
			if (w->links[j].slot_id == alert_slot) {
				seen = true;
				break;
			}
		}
		if (!seen) {
			w->links[link_count].slot_id = alert_slot;
			w->links[link_count].obj_index = args->count;
			w->links[link_count].prev_waiter = WAITER_NONE;
			w->links[link_count].next_waiter = WAITER_NONE;
			link_count++;
		}
	}
	w->link_count = link_count;

	for (uint32_t i = 0; i < link_count; i++) {
		uint32_t sid = w->links[i].slot_id;
		shm_lock(&pool->slots[sid].lock);
		slot_link_waiter_locked(pool, sid, wid, i);
		shm_unlock(&pool->slots[sid].lock);
	}

	int result = 0;
	int saved_errno = 0;

	for (;;) {
		/* Mark SLEEPING *before* re-checking slots so no concurrent signal can be lost. */
		atomic_store_explicit(&w->status, WAITER_SLEEPING, memory_order_seq_cst);

		bool ok = wait_all
			? try_acquire_all(pool, slots, args->count, sorted_wait_all,
					  alert_slot, args->owner, &got_idx, &ownerdead)
			: try_acquire_any(pool, slots, args->count,
					  alert_slot, args->owner, &got_idx, &ownerdead);
		if (ok) {
			args->index = got_idx;
			if (ownerdead) {
				result = -1;
				saved_errno = EOWNERDEAD;
			} else {
				result = 0;
			}
			break;
		}

		/* Check if an event pulse already satisfied us while we were re-checking. */
		uint32_t st = atomic_load_explicit(&w->status, memory_order_acquire);
		if (st == WAITER_PULSED) {
			args->index = w->pulsed_index;
			result = 0;
			break;
		}
		if (st == WAITER_WOKEN)
			continue;

		struct timespec abs_ts;
		const struct timespec *ts_ptr = NULL;
		if (!infinite) {
			if (args->timeout <= now_ns(realtime)) {
				result = -1;
				saved_errno = ETIMEDOUT;
				break;
			}
			ns_to_timespec(args->timeout, &abs_ts);
			ts_ptr = &abs_ts;
		}

		int fr = futex_wait_shared(&w->status, WAITER_SLEEPING, ts_ptr, realtime);
		int ferr = errno;

		st = atomic_load_explicit(&w->status, memory_order_acquire);
		if (st == WAITER_PULSED) {
			args->index = w->pulsed_index;
			result = 0;
			break;
		}
		if (fr < 0) {
			if (ferr == ETIMEDOUT) {
				/* Final re-check in case signaled right as timeout expired. */
				bool last_ok = wait_all
					? try_acquire_all(pool, slots, args->count, sorted_wait_all,
							  alert_slot, args->owner, &got_idx, &ownerdead)
					: try_acquire_any(pool, slots, args->count,
							  alert_slot, args->owner, &got_idx, &ownerdead);
				if (last_ok) {
					args->index = got_idx;
					if (ownerdead) {
						result = -1;
						saved_errno = EOWNERDEAD;
					} else {
						result = 0;
					}
					break;
				}
				result = -1;
				saved_errno = ETIMEDOUT;
				break;
			}
			if (ferr == EINTR) {
				result = -1;
				saved_errno = EINTR;
				break;
			}
		}
	}

	/* Unlink waiter from all watched slots before releasing waiter node. */
	for (uint32_t i = 0; i < link_count; i++) {
		uint32_t sid = w->links[i].slot_id;
		shm_lock(&pool->slots[sid].lock);
		slot_unlink_waiter_locked(pool, sid, wid, i);
		shm_unlock(&pool->slots[sid].lock);
	}
	free_waiter(pool, wid);

	if (result < 0)
		errno = saved_errno;
	return result;
}

/* ---- Interposed libc entrypoints ---- */

static inline bool is_ntsync_dev_path(const char *path)
{
	return path && (strcmp(path, "/dev/ntsync") == 0);
}

static inline bool is_ntsync_ioctl(unsigned long req)
{
	return _IOC_TYPE(req) == 'N' && _IOC_NR(req) >= 0x80 && _IOC_NR(req) <= 0x8d;
}

static int maybe_open_ntsync(int dirfd, const char *path, int flags, mode_t mode,
			     int (*real_fn)(int, const char *, int, ...))
{
	if (!is_ntsync_dev_path(path) || env_is_1("LUNET_NO_USERSPACE_NTSYNC") ||
	    env_is_0("PROTON_USE_NTSYNC"))
		return real_fn(dirfd, path, flags, mode);

	/* Future-proof: if host kernel has real /dev/ntsync and userspace isn't forced, use it. */
	if (!env_is_1("LUNET_NTSYNC_FORCE_USERSPACE")) {
		int kfd = real_fn(dirfd, path, flags, mode);
		if (kfd >= 0) {
			fd_cache_set_negative(kfd);
			return kfd;
		}
	}

	return create_userspace_device_fd(flags);
}

int open(const char *path, int flags, ...)
{
	ensure_syms();
	mode_t mode = 0;
	if (flags & (O_CREAT | O_TMPFILE)) {
		va_list ap;
		va_start(ap, flags);
		mode = (mode_t)va_arg(ap, int);
		va_end(ap);
	}
	if (is_ntsync_dev_path(path))
		return maybe_open_ntsync(AT_FDCWD, path, flags, mode, g_real_openat);
	int fd = g_real_open(path, flags, mode);
	if (fd >= 0)
		fd_cache_clear(fd);
	return fd;
}

int open64(const char *path, int flags, ...)
{
	ensure_syms();
	mode_t mode = 0;
	if (flags & (O_CREAT | O_TMPFILE)) {
		va_list ap;
		va_start(ap, flags);
		mode = (mode_t)va_arg(ap, int);
		va_end(ap);
	}
	if (is_ntsync_dev_path(path))
		return maybe_open_ntsync(AT_FDCWD, path, flags, mode,
					 g_real_openat64 ? g_real_openat64 : g_real_openat);
	open_fn_t fn = g_real_open64 ? g_real_open64 : g_real_open;
	int fd = fn(path, flags, mode);
	if (fd >= 0)
		fd_cache_clear(fd);
	return fd;
}

int openat(int dirfd, const char *path, int flags, ...)
{
	ensure_syms();
	mode_t mode = 0;
	if (flags & (O_CREAT | O_TMPFILE)) {
		va_list ap;
		va_start(ap, flags);
		mode = (mode_t)va_arg(ap, int);
		va_end(ap);
	}
	if (is_ntsync_dev_path(path))
		return maybe_open_ntsync(dirfd, path, flags, mode, g_real_openat);
	int fd = g_real_openat(dirfd, path, flags, mode);
	if (fd >= 0)
		fd_cache_clear(fd);
	return fd;
}

int openat64(int dirfd, const char *path, int flags, ...)
{
	ensure_syms();
	mode_t mode = 0;
	if (flags & (O_CREAT | O_TMPFILE)) {
		va_list ap;
		va_start(ap, flags);
		mode = (mode_t)va_arg(ap, int);
		va_end(ap);
	}
	openat_fn_t fn = g_real_openat64 ? g_real_openat64 : g_real_openat;
	if (is_ntsync_dev_path(path))
		return maybe_open_ntsync(dirfd, path, flags, mode, fn);
	int fd = fn(dirfd, path, flags, mode);
	if (fd >= 0)
		fd_cache_clear(fd);
	return fd;
}

int ioctl(int fd, unsigned long request, ...)
{
	ensure_syms();
	va_list ap;
	va_start(ap, request);
	void *arg = va_arg(ap, void *);
	va_end(ap);

	if (__builtin_expect(!is_ntsync_ioctl(request), 1))
		return g_real_ioctl(fd, request, arg);

	uint32_t pool_idx = 0, slot_id = 0;
	if (!resolve_ntsync_fd(fd, &pool_idx, &slot_id))
		return g_real_ioctl(fd, request, arg);

	struct ntsync_pool *pool = g_pools[pool_idx].mem;

	/* Device-fd ioctls (slot_id == 0). */
	if (slot_id == 0) {
		switch (request) {
		case NTSYNC_IOC_CREATE_SEM:
			return handle_create_sem(pool_idx, (const struct ntsync_sem_args *)arg);
		case NTSYNC_IOC_CREATE_MUTEX:
			return handle_create_mutex(pool_idx, (const struct ntsync_mutex_args *)arg);
		case NTSYNC_IOC_CREATE_EVENT:
			return handle_create_event(pool_idx, (const struct ntsync_event_args *)arg);
		case NTSYNC_IOC_WAIT_ANY:
			return handle_wait(pool_idx, (struct ntsync_wait_args *)arg, false);
		case NTSYNC_IOC_WAIT_ALL:
			return handle_wait(pool_idx, (struct ntsync_wait_args *)arg, true);
		default:
			errno = ENOTTY;
			return -1;
		}
	}

	/* Object-fd ioctls (slot_id >= 1). */
	switch (request) {
	case NTSYNC_IOC_SEM_RELEASE:
		return handle_sem_release(pool, slot_id, (uint32_t *)arg);
	case NTSYNC_IOC_SEM_READ:
		return handle_sem_read(pool, slot_id, (struct ntsync_sem_args *)arg);
	case NTSYNC_IOC_MUTEX_UNLOCK:
		return handle_mutex_unlock(pool, slot_id, (struct ntsync_mutex_args *)arg);
	case NTSYNC_IOC_MUTEX_KILL:
		return handle_mutex_kill(pool, slot_id, (const uint32_t *)arg);
	case NTSYNC_IOC_MUTEX_READ:
		return handle_mutex_read(pool, slot_id, (struct ntsync_mutex_args *)arg);
	case NTSYNC_IOC_EVENT_SET:
		return handle_event_set(pool, slot_id, (uint32_t *)arg);
	case NTSYNC_IOC_EVENT_RESET:
		return handle_event_reset(pool, slot_id, (uint32_t *)arg);
	case NTSYNC_IOC_EVENT_PULSE:
		return handle_event_pulse(pool, slot_id, (uint32_t *)arg);
	case NTSYNC_IOC_EVENT_READ:
		return handle_event_read(pool, slot_id, (struct ntsync_event_args *)arg);
	default:
		errno = ENOTTY;
		return -1;
	}
}

int close(int fd)
{
	ensure_syms();
	if (fd >= 0 && (uint32_t)fd < FD_CACHE_SIZE) {
		uint64_t cached = atomic_exchange_explicit(&g_fd_cache[fd], 0, memory_order_acq_rel);
		if ((cached & FDC_VALID) && !(cached & FDC_NOT_NTSYNC)) {
			uint32_t pool_idx = (uint32_t)((cached >> FDC_POOL_SHIFT) & FDC_POOL_MASK);
			uint32_t slot_id = (uint32_t)(cached & FDC_SLOT_MASK);
			if (slot_id != 0)
				destroy_slot_if_creator(pool_idx, slot_id);
		}
	}
	return g_real_close(fd);
}

int dup(int oldfd)
{
	ensure_syms();
	int n = g_real_dup(oldfd);
	if (n >= 0) {
		fd_cache_clear(n);
		if (oldfd >= 0 && (uint32_t)oldfd < FD_CACHE_SIZE) {
			uint64_t c = atomic_load_explicit(&g_fd_cache[oldfd], memory_order_acquire);
			if ((c & FDC_VALID) && (uint32_t)n < FD_CACHE_SIZE)
				atomic_store_explicit(&g_fd_cache[n], c, memory_order_release);
		}
	}
	return n;
}

int dup2(int oldfd, int newfd)
{
	ensure_syms();
	if (oldfd != newfd)
		fd_cache_clear(newfd);
	int n = g_real_dup2(oldfd, newfd);
	if (n >= 0 && oldfd != newfd) {
		if (oldfd >= 0 && (uint32_t)oldfd < FD_CACHE_SIZE) {
			uint64_t c = atomic_load_explicit(&g_fd_cache[oldfd], memory_order_acquire);
			if ((c & FDC_VALID) && (uint32_t)n < FD_CACHE_SIZE)
				atomic_store_explicit(&g_fd_cache[n], c, memory_order_release);
		}
	}
	return n;
}

int dup3(int oldfd, int newfd, int flags)
{
	ensure_syms();
	if (oldfd != newfd)
		fd_cache_clear(newfd);
	int n = g_real_dup3(oldfd, newfd, flags);
	if (n >= 0 && oldfd != newfd) {
		if (oldfd >= 0 && (uint32_t)oldfd < FD_CACHE_SIZE) {
			uint64_t c = atomic_load_explicit(&g_fd_cache[oldfd], memory_order_acquire);
			if ((c & FDC_VALID) && (uint32_t)n < FD_CACHE_SIZE)
				atomic_store_explicit(&g_fd_cache[n], c, memory_order_release);
		}
	}
	return n;
}

int fcntl(int fd, int cmd, ...)
{
	ensure_syms();
	va_list ap;
	va_start(ap, cmd);
	void *arg = va_arg(ap, void *);
	va_end(ap);
	int n = g_real_fcntl(fd, cmd, arg);
	if (n >= 0 && (cmd == F_DUPFD || cmd == F_DUPFD_CLOEXEC)) {
		fd_cache_clear(n);
		if (fd >= 0 && (uint32_t)fd < FD_CACHE_SIZE) {
			uint64_t c = atomic_load_explicit(&g_fd_cache[fd], memory_order_acquire);
			if ((c & FDC_VALID) && (uint32_t)n < FD_CACHE_SIZE)
				atomic_store_explicit(&g_fd_cache[n], c, memory_order_release);
		}
	}
	return n;
}
