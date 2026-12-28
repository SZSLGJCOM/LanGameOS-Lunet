/*
 * sysvipc.c — Clean-room cross-process System V IPC (SHM + SEM) and POSIX shm_open/ftok
 * VFS translation for liblunet-vfs.so on Android kernels (CONFIG_SYSVIPC=n).
 *
 * Design:
 *   - POSIX shm_open()/shm_unlink() route "/name" to the VFS-translated "/dev/shm/name"
 *     (glibc's internal shm_open bypasses PLT open(), so it must be interposed directly).
 *   - ftok() uses VFS-translated stat() so guest paths hash identically across processes.
 *   - SysV SHM (shmget/shmat/shmdt/shmctl) and SysV SEM (semget/semctl/semop/semtimedop)
 *     activate automatically when kernel SYS_semget returns ENOSYS (Android) or when
 *     LUNET_VFS_SYSVIPC=1 (host unit tests).
 *   - Shared metadata lives in a fixed-size MAP_SHARED file under /run/lunet/sysvipc/state.shm
 *     protected by per-process flock() (auto-released by the kernel on SIGKILL) + local mutex.
 *   - Blocking semop/semtimedop sleeps on a cross-process shared futex (no FUTEX_PRIVATE_FLAG).
 *   - SEM_UNDO is tracked in shared memory and automatically reaped on exit or dead PID (ESRCH).
 */
#define _GNU_SOURCE
#include "vfs_internal.h"

#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <linux/futex.h>
#include <pthread.h>
#include <signal.h>
#include <stdarg.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/ipc.h>
#include <sys/mman.h>
#include <sys/sem.h>
#include <sys/shm.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

#define LSVI_MAGIC             0x4C535649u /* "LSVI" */
#define LSVI_VERSION           1u
#define SYSV_MAX_SHM           256
#define SYSV_MAX_SEM_SETS      256
#define SYSV_MAX_SEMS_PER_SET  32
#define SYSV_MAX_UNDOS         1024
#define SYSV_SEMVMX            32767
#define SYSV_MAX_LOCAL_ATTACH  256
#define SYSV_IPC_64_FLAG       0x100

#ifndef SHM_REMAP
#define SHM_REMAP 040000
#endif

union lunet_semun {
	int val;
	struct semid_ds *buf;
	unsigned short *array;
	struct seminfo *__buf;
};

struct sysv_shm_slot {
	uint32_t in_use;      /* 0=free, 1=active */
	uint32_t marked_rmid; /* 1=unlinked from key lookup; reap when nattch==0 */
	int32_t id;
	int32_t key;
	uint64_t segsz;       /* requested size */
	uint64_t map_size;    /* page-aligned backing file size */
	uint32_t mode;
	uint32_t nattch;
	int32_t cpid;
	int32_t lpid;
	uint64_t ctime;
	uint64_t atime;
	uint64_t dtime;
};

struct sysv_sem_set {
	uint32_t in_use;
	int32_t id;
	int32_t key;
	uint16_t nsems;
	uint16_t mode;
	int32_t cpid;
	uint32_t _pad;
	uint64_t ctime;
	uint64_t otime;
	_Atomic uint32_t seq; /* cross-process shared futex word */
	int32_t vals[SYSV_MAX_SEMS_PER_SET];
	int32_t last_pid[SYSV_MAX_SEMS_PER_SET];
	uint32_t ncnt[SYSV_MAX_SEMS_PER_SET];
	uint32_t zcnt[SYSV_MAX_SEMS_PER_SET];
};

struct sysv_sem_undo {
	int32_t pid; /* 0 = free */
	int32_t semid;
	uint16_t semnum;
	int16_t adj;
};

struct sysv_shared_state {
	uint32_t magic;
	uint32_t version;
	uint64_t session_ino;
	uint64_t session_mtime_ns;
	int32_t next_id;
	uint32_t _pad;
	struct sysv_shm_slot shms[SYSV_MAX_SHM];
	struct sysv_sem_set sems[SYSV_MAX_SEM_SETS];
	struct sysv_sem_undo undos[SYSV_MAX_UNDOS];
};

struct local_shm_attach {
	void *addr;
	size_t map_size;
	int32_t shmid;
};

/* Real libc fallbacks when kernel natively supports SysV IPC (e.g. non-Android Linux). */
static int (*r_shmget)(key_t, size_t, int);
static void *(*r_shmat)(int, const void *, int);
static int (*r_shmdt)(const void *);
static int (*r_shmctl)(int, int, struct shmid_ds *);
static int (*r_semget)(key_t, int, int);
static int (*r_semctl)(int, int, int, ...);
static int (*r_semop)(int, struct sembuf *, size_t);
static int (*r_semtimedop)(int, struct sembuf *, size_t, const struct timespec *);
static int (*r_shm_open)(const char *, int, mode_t);
static int (*r_shm_unlink)(const char *);
static key_t (*r_ftok)(const char *, int);

static pthread_once_t g_sysv_probe_once = PTHREAD_ONCE_INIT;
static bool g_sysv_emulate = false;
static pthread_mutex_t g_local_mtx = PTHREAD_MUTEX_INITIALIZER;
static pid_t g_owner_pid = 0;
static int g_lock_fd = -1;
static struct sysv_shared_state *g_state = NULL;
static char g_sysv_dir[PATH_MAX - 64];
static struct local_shm_attach g_attaches[SYSV_MAX_LOCAL_ATTACH];
static int g_attach_count = 0;

static uint64_t now_epoch_sec(void)
{
	struct timespec ts;
	if (clock_gettime(CLOCK_REALTIME, &ts) == 0 && ts.tv_sec > 0)
		return (uint64_t)ts.tv_sec;
	return 0;
}

static uint64_t now_mono_ns(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static size_t page_align_up(size_t sz)
{
	long ps = sysconf(_SC_PAGESIZE);
	size_t p = (ps > 0) ? (size_t)ps : 4096u;
	if (sz == 0)
		return p;
	return (sz + p - 1u) & ~(p - 1u);
}

static void futex_wake_shared(_Atomic uint32_t *word)
{
	(void)syscall(SYS_futex, (uint32_t *)word, FUTEX_WAKE, INT_MAX, NULL, NULL, 0);
}

static int futex_wait_shared(_Atomic uint32_t *word, uint32_t expected, const struct timespec *rel_timeout)
{
	return (int)syscall(SYS_futex, (uint32_t *)word, FUTEX_WAIT, expected, rel_timeout, NULL, 0);
}

static bool pid_is_dead(int32_t pid)
{
	if (pid <= 0)
		return true;
	if (kill((pid_t)pid, 0) == 0)
		return false;
	return errno == ESRCH;
}

static void read_session_tag(uint64_t *ino_out, uint64_t *mtime_ns_out)
{
	*ino_out = 0;
	*mtime_ns_out = 0;
	char host[PATH_MAX];
	struct stat st;
	if (lunet_vfs_translate_guest(AT_FDCWD, "/run/lunet/wayland-lunet", false, host, sizeof(host)) &&
	    lunet_vfs_raw_fstatat(AT_FDCWD, host, &st, AT_SYMLINK_NOFOLLOW) == 0) {
		*ino_out = (uint64_t)st.st_ino;
		*mtime_ns_out = (uint64_t)st.st_mtim.tv_sec * 1000000000ULL + (uint64_t)st.st_mtim.tv_nsec;
	}
}

static void cleanup_stale_shm_files(const char *dir)
{
	DIR *d = opendir(dir);
	if (!d)
		return;
	struct dirent *de;
	while ((de = readdir(d)) != NULL) {
		if (strncmp(de->d_name, "shm-", 4) == 0) {
			char full[PATH_MAX];
			int n = snprintf(full, sizeof(full), "%s/%s", dir, de->d_name);
			if (n > 0 && (size_t)n < sizeof(full))
				(void)lunet_vfs_raw_unlinkat(AT_FDCWD, full, 0);
		}
	}
	closedir(d);
}

static void sysv_prefork(void)
{
	pthread_mutex_lock(&g_local_mtx);
}

static void sysv_postfork_parent(void)
{
	pthread_mutex_unlock(&g_local_mtx);
}

static void sysv_postfork_child(void)
{
	/* Child gets its own lock fd so flock() is independent of parent's open file description. */
	if (g_lock_fd >= 0) {
		close(g_lock_fd);
		g_lock_fd = -1;
	}
	g_owner_pid = 0;
	pthread_mutex_unlock(&g_local_mtx);
}

static void sysv_probe_once(void)
{
	r_shmget     = dlsym(RTLD_NEXT, "shmget");
	r_shmat      = dlsym(RTLD_NEXT, "shmat");
	r_shmdt      = dlsym(RTLD_NEXT, "shmdt");
	r_shmctl     = dlsym(RTLD_NEXT, "shmctl");
	r_semget     = dlsym(RTLD_NEXT, "semget");
	r_semctl     = dlsym(RTLD_NEXT, "semctl");
	r_semop      = dlsym(RTLD_NEXT, "semop");
	r_semtimedop = dlsym(RTLD_NEXT, "semtimedop");
	r_shm_open   = dlsym(RTLD_NEXT, "shm_open");
	r_shm_unlink = dlsym(RTLD_NEXT, "shm_unlink");
	r_ftok       = dlsym(RTLD_NEXT, "ftok");

	pthread_atfork(sysv_prefork, sysv_postfork_parent, sysv_postfork_child);

	const char *force = getenv("LUNET_VFS_SYSVIPC");
	if (force && force[0] == '1') {
		g_sysv_emulate = true;
		return;
	}
	if (force && force[0] == '0') {
		g_sysv_emulate = false;
		return;
	}
	/* Probe whether the host kernel implements SysV IPC.
	 * On Linux with CONFIG_SYSVIPC=y, semget(IPC_PRIVATE, 0, 0) fails with EINVAL.
	 * On Android kernels (CONFIG_SYSVIPC=n) or seccomp-trapped environments, it returns ENOSYS. */
	int saved = errno;
	errno = 0;
	long rc = syscall(__NR_semget, IPC_PRIVATE, 0, 0);
	int probe_err = errno;
	errno = saved;
	if (rc == -1 && probe_err == ENOSYS)
		g_sysv_emulate = true;
}

static bool sysv_should_emulate(void)
{
	if (!lunet_vfs_is_active())
		return false;
	pthread_once(&g_sysv_probe_once, sysv_probe_once);
	return g_sysv_emulate;
}

/* Acquire local mutex + cross-process flock and ensure g_state is mapped and valid. */
static struct sysv_shared_state *sysv_lock(void)
{
	pthread_mutex_lock(&g_local_mtx);
	pid_t me = getpid();
	if (g_lock_fd >= 0 && g_owner_pid != me) {
		close(g_lock_fd);
		g_lock_fd = -1;
	}
	if (!g_sysv_dir[0]) {
		char host_dir[PATH_MAX];
		if (!lunet_vfs_translate_guest(AT_FDCWD, "/run/lunet/sysvipc", false, host_dir, sizeof(host_dir))) {
			pthread_mutex_unlock(&g_local_mtx);
			errno = ENOENT;
			return NULL;
		}
		(void)lunet_vfs_raw_mkdirat(AT_FDCWD, host_dir, 0700);
		size_t hlen = strlen(host_dir);
		if (hlen >= sizeof(g_sysv_dir)) {
			pthread_mutex_unlock(&g_local_mtx);
			errno = ENAMETOOLONG;
			return NULL;
		}
		memcpy(g_sysv_dir, host_dir, hlen + 1);
	}
	if (g_lock_fd < 0) {
		char lock_path[PATH_MAX];
		int n = snprintf(lock_path, sizeof(lock_path), "%s/state.lock", g_sysv_dir);
		if (n <= 0 || (size_t)n >= sizeof(lock_path)) {
			pthread_mutex_unlock(&g_local_mtx);
			errno = ENAMETOOLONG;
			return NULL;
		}
		int fd = lunet_vfs_raw_openat(AT_FDCWD, lock_path, O_CREAT | O_RDWR | O_CLOEXEC, 0600);
		if (fd < 0) {
			int saved = errno;
			pthread_mutex_unlock(&g_local_mtx);
			errno = saved;
			return NULL;
		}
		g_lock_fd = fd;
		g_owner_pid = me;
	}
	while (flock(g_lock_fd, LOCK_EX) != 0) {
		if (errno != EINTR) {
			int saved = errno;
			pthread_mutex_unlock(&g_local_mtx);
			errno = saved;
			return NULL;
		}
	}
	if (!g_state) {
		char state_path[PATH_MAX];
		int n = snprintf(state_path, sizeof(state_path), "%s/state.shm", g_sysv_dir);
		if (n <= 0 || (size_t)n >= sizeof(state_path)) {
			flock(g_lock_fd, LOCK_UN);
			pthread_mutex_unlock(&g_local_mtx);
			errno = ENAMETOOLONG;
			return NULL;
		}
		int sfd = lunet_vfs_raw_openat(AT_FDCWD, state_path, O_CREAT | O_RDWR | O_CLOEXEC, 0600);
		if (sfd < 0) {
			int saved = errno;
			flock(g_lock_fd, LOCK_UN);
			pthread_mutex_unlock(&g_local_mtx);
			errno = saved;
			return NULL;
		}
		struct stat st;
		size_t need = sizeof(struct sysv_shared_state);
		if (fstat(sfd, &st) != 0 || (size_t)st.st_size < need) {
			if (ftruncate(sfd, (off_t)need) != 0) {
				int saved = errno;
				close(sfd);
				flock(g_lock_fd, LOCK_UN);
				pthread_mutex_unlock(&g_local_mtx);
				errno = saved;
				return NULL;
			}
		}
		void *map = mmap(NULL, need, PROT_READ | PROT_WRITE, MAP_SHARED, sfd, 0);
		close(sfd);
		if (map == MAP_FAILED) {
			int saved = errno;
			flock(g_lock_fd, LOCK_UN);
			pthread_mutex_unlock(&g_local_mtx);
			errno = saved;
			return NULL;
		}
		g_state = (struct sysv_shared_state *)map;
	}

	uint64_t sess_ino = 0, sess_mtime = 0;
	read_session_tag(&sess_ino, &sess_mtime);
	bool need_reset = (g_state->magic != LSVI_MAGIC || g_state->version != LSVI_VERSION);
	if (!need_reset && sess_ino != 0 &&
	    (g_state->session_ino != sess_ino || g_state->session_mtime_ns != sess_mtime))
		need_reset = true;
	if (need_reset) {
		cleanup_stale_shm_files(g_sysv_dir);
		memset(g_state, 0, sizeof(*g_state));
		g_state->magic = LSVI_MAGIC;
		g_state->version = LSVI_VERSION;
		g_state->session_ino = sess_ino;
		g_state->session_mtime_ns = sess_mtime;
		g_state->next_id = 1;
	}
	return g_state;
}

static void sysv_unlock(void)
{
	if (g_lock_fd >= 0)
		(void)flock(g_lock_fd, LOCK_UN);
	pthread_mutex_unlock(&g_local_mtx);
}

static int32_t alloc_next_id(struct sysv_shared_state *st)
{
	int32_t id = st->next_id;
	if (id <= 0 || id > 0x70000000)
		id = 1;
	st->next_id = id + 1;
	return id;
}

/* ---- POSIX shm_open / shm_unlink & ftok ---- */

static bool build_posix_shm_host_path(const char *name, char *host_out, size_t out_sz)
{
	if (!name) {
		errno = EINVAL;
		return false;
	}
	while (*name == '/')
		name++;
	if (!*name || strcmp(name, ".") == 0 || strcmp(name, "..") == 0 || strchr(name, '/') != NULL) {
		errno = EINVAL;
		return false;
	}
	char guest[PATH_MAX];
	int n = snprintf(guest, sizeof(guest), "/dev/shm/%s", name);
	if (n <= 0 || (size_t)n >= sizeof(guest)) {
		errno = ENAMETOOLONG;
		return false;
	}
	if (!lunet_vfs_translate_guest(AT_FDCWD, guest, false, host_out, out_sz)) {
		errno = ENOENT;
		return false;
	}
	return true;
}

int shm_open(const char *name, int oflag, mode_t mode)
{
	pthread_once(&g_sysv_probe_once, sysv_probe_once);
	if (!lunet_vfs_is_active()) {
		if (r_shm_open)
			return r_shm_open(name, oflag, mode);
		errno = ENOSYS;
		return -1;
	}
	char host[PATH_MAX];
	if (!build_posix_shm_host_path(name, host, sizeof(host)))
		return -1;
	int flags = oflag | O_NOFOLLOW | O_CLOEXEC;
	return lunet_vfs_raw_openat(AT_FDCWD, host, flags, mode);
}

int shm_unlink(const char *name)
{
	pthread_once(&g_sysv_probe_once, sysv_probe_once);
	if (!lunet_vfs_is_active()) {
		if (r_shm_unlink)
			return r_shm_unlink(name);
		errno = ENOSYS;
		return -1;
	}
	char host[PATH_MAX];
	if (!build_posix_shm_host_path(name, host, sizeof(host)))
		return -1;
	return lunet_vfs_raw_unlinkat(AT_FDCWD, host, 0);
}

key_t ftok(const char *pathname, int proj_id)
{
	pthread_once(&g_sysv_probe_once, sysv_probe_once);
	if (!lunet_vfs_is_active()) {
		if (r_ftok)
			return r_ftok(pathname, proj_id);
		errno = ENOSYS;
		return (key_t)-1;
	}
	struct stat st;
	if (stat(pathname, &st) < 0)
		return (key_t)-1;
	return (key_t)(((st.st_ino & 0xffffu) | ((st.st_dev & 0xffu) << 16) |
			(((unsigned int)proj_id & 0xffu) << 24)));
}

/* ---- SysV Shared Memory ---- */

static void shm_file_path(int32_t id, char *out, size_t out_sz)
{
	(void)snprintf(out, out_sz, "%s/shm-%d.dat", g_sysv_dir, id);
}

static struct sysv_shm_slot *find_shm_by_id(struct sysv_shared_state *st, int32_t id)
{
	if (id <= 0)
		return NULL;
	for (int i = 0; i < SYSV_MAX_SHM; i++) {
		if (st->shms[i].in_use && st->shms[i].id == id)
			return &st->shms[i];
	}
	return NULL;
}

static struct sysv_shm_slot *find_shm_by_key(struct sysv_shared_state *st, key_t key)
{
	if (key == IPC_PRIVATE)
		return NULL;
	for (int i = 0; i < SYSV_MAX_SHM; i++) {
		if (st->shms[i].in_use && !st->shms[i].marked_rmid && st->shms[i].key == (int32_t)key)
			return &st->shms[i];
	}
	return NULL;
}

static void shm_maybe_reap(struct sysv_shm_slot *slot)
{
	if (!slot->in_use || !slot->marked_rmid || slot->nattch > 0)
		return;
	char path[PATH_MAX];
	shm_file_path(slot->id, path, sizeof(path));
	(void)lunet_vfs_raw_unlinkat(AT_FDCWD, path, 0);
	memset(slot, 0, sizeof(*slot));
}

int shmget(key_t key, size_t size, int shmflg)
{
	if (!sysv_should_emulate()) {
		if (r_shmget)
			return r_shmget(key, size, shmflg);
		errno = ENOSYS;
		return -1;
	}
	struct sysv_shared_state *st = sysv_lock();
	if (!st)
		return -1;

	struct sysv_shm_slot *existing = find_shm_by_key(st, key);
	if (existing) {
		if ((shmflg & (IPC_CREAT | IPC_EXCL)) == (IPC_CREAT | IPC_EXCL)) {
			sysv_unlock();
			errno = EEXIST;
			return -1;
		}
		if (size > 0 && (uint64_t)size > existing->segsz) {
			sysv_unlock();
			errno = EINVAL;
			return -1;
		}
		int32_t id = existing->id;
		sysv_unlock();
		return id;
	}

	if (key != IPC_PRIVATE && !(shmflg & IPC_CREAT)) {
		sysv_unlock();
		errno = ENOENT;
		return -1;
	}
	if (size == 0) {
		sysv_unlock();
		errno = EINVAL;
		return -1;
	}

	struct sysv_shm_slot *free_slot = NULL;
	for (int i = 0; i < SYSV_MAX_SHM; i++) {
		if (!st->shms[i].in_use) {
			free_slot = &st->shms[i];
			break;
		}
	}
	if (!free_slot) {
		/* Reap any marked_rmid slots whose last attacher has died. */
		for (int i = 0; i < SYSV_MAX_SHM; i++) {
			if (st->shms[i].in_use && st->shms[i].marked_rmid &&
			    pid_is_dead(st->shms[i].lpid) && pid_is_dead(st->shms[i].cpid)) {
				st->shms[i].nattch = 0;
				shm_maybe_reap(&st->shms[i]);
				if (!free_slot)
					free_slot = &st->shms[i];
			}
		}
	}
	if (!free_slot) {
		sysv_unlock();
		errno = ENOSPC;
		return -1;
	}

	int32_t id = alloc_next_id(st);
	size_t aligned = page_align_up(size);
	char path[PATH_MAX];
	shm_file_path(id, path, sizeof(path));
	int fd = lunet_vfs_raw_openat(AT_FDCWD, path, O_CREAT | O_RDWR | O_TRUNC | O_CLOEXEC, 0600);
	if (fd < 0) {
		int saved = errno;
		sysv_unlock();
		errno = saved;
		return -1;
	}
	if (ftruncate(fd, (off_t)aligned) != 0) {
		int saved = errno;
		close(fd);
		(void)lunet_vfs_raw_unlinkat(AT_FDCWD, path, 0);
		sysv_unlock();
		errno = saved;
		return -1;
	}
	close(fd);

	memset(free_slot, 0, sizeof(*free_slot));
	free_slot->in_use = 1;
	free_slot->id = id;
	free_slot->key = (int32_t)key;
	free_slot->segsz = (uint64_t)size;
	free_slot->map_size = (uint64_t)aligned;
	free_slot->mode = (uint32_t)(shmflg & 0777);
	free_slot->cpid = (int32_t)getpid();
	free_slot->ctime = now_epoch_sec();

	sysv_unlock();
	return id;
}

void *shmat(int shmid, const void *shmaddr, int shmflg)
{
	if (!sysv_should_emulate()) {
		if (r_shmat)
			return r_shmat(shmid, shmaddr, shmflg);
		errno = ENOSYS;
		return (void *)-1;
	}
	struct sysv_shared_state *st = sysv_lock();
	if (!st)
		return (void *)-1;

	struct sysv_shm_slot *slot = find_shm_by_id(st, shmid);
	if (!slot) {
		sysv_unlock();
		errno = EINVAL;
		return (void *)-1;
	}
	if (g_attach_count >= SYSV_MAX_LOCAL_ATTACH) {
		sysv_unlock();
		errno = EMFILE;
		return (void *)-1;
	}

	char path[PATH_MAX];
	shm_file_path(slot->id, path, sizeof(path));
	int oflags = ((shmflg & SHM_RDONLY) ? O_RDONLY : O_RDWR) | O_CLOEXEC;
	int fd = lunet_vfs_raw_openat(AT_FDCWD, path, oflags, 0);
	if (fd < 0) {
		int saved = errno;
		sysv_unlock();
		errno = saved;
		return (void *)-1;
	}

	void *req_addr = (void *)shmaddr;
	if (req_addr && (shmflg & SHM_RND)) {
		long ps = sysconf(_SC_PAGESIZE);
		uintptr_t mask = (ps > 0) ? (uintptr_t)(ps - 1) : 4095u;
		req_addr = (void *)((uintptr_t)req_addr & ~mask);
	}
	int prot = (shmflg & SHM_RDONLY) ? PROT_READ : (PROT_READ | PROT_WRITE);
	int mflags = MAP_SHARED;
	if (req_addr && (shmflg & SHM_REMAP))
		mflags |= MAP_FIXED;

	size_t map_sz = (size_t)slot->map_size;
	void *ptr = mmap(req_addr, map_sz, prot, mflags, fd, 0);
	int saved = errno;
	close(fd);
	if (ptr == MAP_FAILED) {
		sysv_unlock();
		errno = saved;
		return (void *)-1;
	}

	g_attaches[g_attach_count].addr = ptr;
	g_attaches[g_attach_count].map_size = map_sz;
	g_attaches[g_attach_count].shmid = slot->id;
	g_attach_count++;

	slot->nattch++;
	slot->lpid = (int32_t)getpid();
	slot->atime = now_epoch_sec();

	sysv_unlock();
	return ptr;
}

int shmdt(const void *shmaddr)
{
	if (!sysv_should_emulate()) {
		if (r_shmdt)
			return r_shmdt(shmaddr);
		errno = ENOSYS;
		return -1;
	}
	if (!shmaddr) {
		errno = EINVAL;
		return -1;
	}
	struct sysv_shared_state *st = sysv_lock();
	if (!st)
		return -1;

	int idx = -1;
	for (int i = 0; i < g_attach_count; i++) {
		if (g_attaches[i].addr == shmaddr) {
			idx = i;
			break;
		}
	}
	if (idx < 0) {
		sysv_unlock();
		errno = EINVAL;
		return -1;
	}

	void *ptr = g_attaches[idx].addr;
	size_t map_sz = g_attaches[idx].map_size;
	int32_t shmid = g_attaches[idx].shmid;
	g_attaches[idx] = g_attaches[--g_attach_count];

	(void)munmap(ptr, map_sz);
	struct sysv_shm_slot *slot = find_shm_by_id(st, shmid);
	if (slot) {
		if (slot->nattch > 0)
			slot->nattch--;
		slot->lpid = (int32_t)getpid();
		slot->dtime = now_epoch_sec();
		shm_maybe_reap(slot);
	}

	sysv_unlock();
	return 0;
}

int shmctl(int shmid, int cmd, struct shmid_ds *buf)
{
	if (!sysv_should_emulate()) {
		if (r_shmctl)
			return r_shmctl(shmid, cmd, buf);
		errno = ENOSYS;
		return -1;
	}
	int base_cmd = cmd & ~SYSV_IPC_64_FLAG;
	struct sysv_shared_state *st = sysv_lock();
	if (!st)
		return -1;

	if (base_cmd == IPC_INFO || base_cmd == SHM_INFO) {
		sysv_unlock();
		if (buf)
			memset(buf, 0, sizeof(*buf));
		return 0;
	}

	struct sysv_shm_slot *slot = find_shm_by_id(st, shmid);
	if (!slot) {
		sysv_unlock();
		errno = EINVAL;
		return -1;
	}

	switch (base_cmd) {
	case IPC_STAT:
	case SHM_STAT:
		if (!buf) {
			sysv_unlock();
			errno = EFAULT;
			return -1;
		}
		memset(buf, 0, sizeof(*buf));
		buf->shm_perm.__key = slot->key;
		buf->shm_perm.uid = geteuid();
		buf->shm_perm.gid = getegid();
		buf->shm_perm.cuid = geteuid();
		buf->shm_perm.cgid = getegid();
		buf->shm_perm.mode = (unsigned short)(slot->mode & 0777u);
		buf->shm_segsz = (size_t)slot->segsz;
		buf->shm_atime = (time_t)slot->atime;
		buf->shm_dtime = (time_t)slot->dtime;
		buf->shm_ctime = (time_t)slot->ctime;
		buf->shm_cpid = (pid_t)slot->cpid;
		buf->shm_lpid = (pid_t)slot->lpid;
		buf->shm_nattch = (shmatt_t)slot->nattch;
		sysv_unlock();
		return (base_cmd == SHM_STAT) ? slot->id : 0;

	case IPC_SET:
		if (!buf) {
			sysv_unlock();
			errno = EFAULT;
			return -1;
		}
		slot->mode = (uint32_t)(buf->shm_perm.mode & 0777u);
		slot->ctime = now_epoch_sec();
		sysv_unlock();
		return 0;

	case IPC_RMID:
		slot->marked_rmid = 1;
		slot->key = IPC_PRIVATE;
		shm_maybe_reap(slot);
		sysv_unlock();
		return 0;

	case SHM_LOCK:
	case SHM_UNLOCK:
		sysv_unlock();
		return 0;

	default:
		sysv_unlock();
		errno = EINVAL;
		return -1;
	}
}

/* ---- SysV Semaphores ---- */

static struct sysv_sem_set *find_sem_by_id(struct sysv_shared_state *st, int32_t id)
{
	if (id <= 0)
		return NULL;
	for (int i = 0; i < SYSV_MAX_SEM_SETS; i++) {
		if (st->sems[i].in_use && st->sems[i].id == id)
			return &st->sems[i];
	}
	return NULL;
}

static struct sysv_sem_set *find_sem_by_key(struct sysv_shared_state *st, key_t key)
{
	if (key == IPC_PRIVATE)
		return NULL;
	for (int i = 0; i < SYSV_MAX_SEM_SETS; i++) {
		if (st->sems[i].in_use && st->sems[i].key == (int32_t)key)
			return &st->sems[i];
	}
	return NULL;
}

static void clear_undos_for_sem(struct sysv_shared_state *st, int32_t semid, int semnum)
{
	for (int i = 0; i < SYSV_MAX_UNDOS; i++) {
		if (st->undos[i].pid != 0 && st->undos[i].semid == semid &&
		    (semnum < 0 || st->undos[i].semnum == (uint16_t)semnum)) {
			st->undos[i].pid = 0;
			st->undos[i].adj = 0;
		}
	}
}

static bool reap_dead_undos_for_set(struct sysv_shared_state *st, struct sysv_sem_set *set)
{
	bool changed = false;
	for (int i = 0; i < SYSV_MAX_UNDOS; i++) {
		struct sysv_sem_undo *u = &st->undos[i];
		if (u->pid == 0 || u->semid != set->id)
			continue;
		if (!pid_is_dead(u->pid))
			continue;
		if (u->semnum < set->nsems && u->adj != 0) {
			int32_t nv = set->vals[u->semnum] + (int32_t)u->adj;
			if (nv < 0)
				nv = 0;
			if (nv > SYSV_SEMVMX)
				nv = SYSV_SEMVMX;
			set->vals[u->semnum] = nv;
			changed = true;
		}
		u->pid = 0;
		u->adj = 0;
	}
	if (changed) {
		atomic_fetch_add_explicit(&set->seq, 1u, memory_order_release);
		futex_wake_shared(&set->seq);
	}
	return changed;
}

static void record_sem_undo(struct sysv_shared_state *st, int32_t pid, int32_t semid,
			    uint16_t semnum, int32_t delta)
{
	int free_idx = -1;
	for (int i = 0; i < SYSV_MAX_UNDOS; i++) {
		struct sysv_sem_undo *u = &st->undos[i];
		if (u->pid == pid && u->semid == semid && u->semnum == semnum) {
			int32_t na = (int32_t)u->adj + delta;
			if (na == 0) {
				u->pid = 0;
				u->adj = 0;
			} else {
				if (na > SYSV_SEMVMX) na = SYSV_SEMVMX;
				if (na < -SYSV_SEMVMX) na = -SYSV_SEMVMX;
				u->adj = (int16_t)na;
			}
			return;
		}
		if (u->pid == 0 && free_idx < 0)
			free_idx = i;
	}
	if (free_idx < 0) {
		for (int i = 0; i < SYSV_MAX_UNDOS; i++) {
			if (st->undos[i].pid != 0 && pid_is_dead(st->undos[i].pid)) {
				struct sysv_sem_set *set = find_sem_by_id(st, st->undos[i].semid);
				if (set)
					reap_dead_undos_for_set(st, set);
				else {
					st->undos[i].pid = 0;
					st->undos[i].adj = 0;
				}
				if (st->undos[i].pid == 0 && free_idx < 0)
					free_idx = i;
			}
		}
	}
	if (free_idx >= 0 && delta != 0) {
		st->undos[free_idx].pid = pid;
		st->undos[free_idx].semid = semid;
		st->undos[free_idx].semnum = semnum;
		st->undos[free_idx].adj = (int16_t)delta;
	}
}

int semget(key_t key, int nsems, int semflg)
{
	if (!sysv_should_emulate()) {
		if (r_semget)
			return r_semget(key, nsems, semflg);
		errno = ENOSYS;
		return -1;
	}
	if (nsems < 0 || nsems > SYSV_MAX_SEMS_PER_SET) {
		errno = EINVAL;
		return -1;
	}
	struct sysv_shared_state *st = sysv_lock();
	if (!st)
		return -1;

	struct sysv_sem_set *existing = find_sem_by_key(st, key);
	if (existing) {
		if ((semflg & (IPC_CREAT | IPC_EXCL)) == (IPC_CREAT | IPC_EXCL)) {
			sysv_unlock();
			errno = EEXIST;
			return -1;
		}
		if (nsems > (int)existing->nsems) {
			sysv_unlock();
			errno = EINVAL;
			return -1;
		}
		int32_t id = existing->id;
		sysv_unlock();
		return id;
	}

	if (key != IPC_PRIVATE && !(semflg & IPC_CREAT)) {
		sysv_unlock();
		errno = ENOENT;
		return -1;
	}
	if (nsems <= 0) {
		sysv_unlock();
		errno = EINVAL;
		return -1;
	}

	struct sysv_sem_set *free_set = NULL;
	for (int i = 0; i < SYSV_MAX_SEM_SETS; i++) {
		if (!st->sems[i].in_use) {
			free_set = &st->sems[i];
			break;
		}
	}
	if (!free_set) {
		sysv_unlock();
		errno = ENOSPC;
		return -1;
	}

	int32_t id = alloc_next_id(st);
	memset(free_set, 0, sizeof(*free_set));
	free_set->in_use = 1;
	free_set->id = id;
	free_set->key = (int32_t)key;
	free_set->nsems = (uint16_t)nsems;
	free_set->mode = (uint16_t)(semflg & 0777);
	free_set->cpid = (int32_t)getpid();
	free_set->ctime = now_epoch_sec();
	atomic_store_explicit(&free_set->seq, 1u, memory_order_release);

	sysv_unlock();
	return id;
}

int semctl(int semid, int semnum, int cmd, ...)
{
	int base_cmd = cmd & ~SYSV_IPC_64_FLAG;
	bool has_arg = (base_cmd == SETVAL || base_cmd == GETALL || base_cmd == SETALL ||
			base_cmd == IPC_STAT || base_cmd == IPC_SET ||
			base_cmd == IPC_INFO || base_cmd == SEM_INFO || base_cmd == SEM_STAT);
	union lunet_semun arg;
	memset(&arg, 0, sizeof(arg));
	if (has_arg) {
		va_list ap;
		va_start(ap, cmd);
		arg = va_arg(ap, union lunet_semun);
		va_end(ap);
	}

	if (!sysv_should_emulate()) {
		if (!r_semctl) {
			errno = ENOSYS;
			return -1;
		}
		return has_arg ? r_semctl(semid, semnum, cmd, arg) : r_semctl(semid, semnum, cmd);
	}

	struct sysv_shared_state *st = sysv_lock();
	if (!st)
		return -1;

	if (base_cmd == IPC_INFO || base_cmd == SEM_INFO) {
		sysv_unlock();
		if (arg.__buf) {
			memset(arg.__buf, 0, sizeof(*arg.__buf));
			arg.__buf->semmni = SYSV_MAX_SEM_SETS;
			arg.__buf->semmsl = SYSV_MAX_SEMS_PER_SET;
			arg.__buf->semvmx = SYSV_SEMVMX;
		}
		return 0;
	}

	struct sysv_sem_set *set = find_sem_by_id(st, semid);
	if (!set) {
		sysv_unlock();
		errno = EINVAL;
		return -1;
	}

	switch (base_cmd) {
	case IPC_RMID:
		set->in_use = 0;
		set->key = IPC_PRIVATE;
		clear_undos_for_sem(st, semid, -1);
		atomic_fetch_add_explicit(&set->seq, 1u, memory_order_release);
		futex_wake_shared(&set->seq);
		sysv_unlock();
		return 0;

	case GETVAL:
		if (semnum < 0 || semnum >= (int)set->nsems) {
			sysv_unlock();
			errno = EINVAL;
			return -1;
		}
		{
			int val = set->vals[semnum];
			sysv_unlock();
			return val;
		}

	case SETVAL:
		if (semnum < 0 || semnum >= (int)set->nsems) {
			sysv_unlock();
			errno = EINVAL;
			return -1;
		}
		if (arg.val < 0 || arg.val > SYSV_SEMVMX) {
			sysv_unlock();
			errno = ERANGE;
			return -1;
		}
		set->vals[semnum] = arg.val;
		set->ctime = now_epoch_sec();
		clear_undos_for_sem(st, semid, semnum);
		atomic_fetch_add_explicit(&set->seq, 1u, memory_order_release);
		futex_wake_shared(&set->seq);
		sysv_unlock();
		return 0;

	case GETPID:
		if (semnum < 0 || semnum >= (int)set->nsems) {
			sysv_unlock();
			errno = EINVAL;
			return -1;
		}
		{
			int p = set->last_pid[semnum];
			sysv_unlock();
			return p;
		}

	case GETNCNT:
		if (semnum < 0 || semnum >= (int)set->nsems) {
			sysv_unlock();
			errno = EINVAL;
			return -1;
		}
		{
			int c = (int)set->ncnt[semnum];
			sysv_unlock();
			return c;
		}

	case GETZCNT:
		if (semnum < 0 || semnum >= (int)set->nsems) {
			sysv_unlock();
			errno = EINVAL;
			return -1;
		}
		{
			int c = (int)set->zcnt[semnum];
			sysv_unlock();
			return c;
		}

	case GETALL:
		if (!arg.array) {
			sysv_unlock();
			errno = EFAULT;
			return -1;
		}
		for (uint16_t i = 0; i < set->nsems; i++)
			arg.array[i] = (unsigned short)set->vals[i];
		sysv_unlock();
		return 0;

	case SETALL:
		if (!arg.array) {
			sysv_unlock();
			errno = EFAULT;
			return -1;
		}
		for (uint16_t i = 0; i < set->nsems; i++) {
			if (arg.array[i] > SYSV_SEMVMX) {
				sysv_unlock();
				errno = ERANGE;
				return -1;
			}
		}
		for (uint16_t i = 0; i < set->nsems; i++)
			set->vals[i] = (int32_t)arg.array[i];
		set->ctime = now_epoch_sec();
		clear_undos_for_sem(st, semid, -1);
		atomic_fetch_add_explicit(&set->seq, 1u, memory_order_release);
		futex_wake_shared(&set->seq);
		sysv_unlock();
		return 0;

	case IPC_STAT:
	case SEM_STAT:
		if (!arg.buf) {
			sysv_unlock();
			errno = EFAULT;
			return -1;
		}
		memset(arg.buf, 0, sizeof(*arg.buf));
		arg.buf->sem_perm.__key = set->key;
		arg.buf->sem_perm.uid = geteuid();
		arg.buf->sem_perm.gid = getegid();
		arg.buf->sem_perm.cuid = geteuid();
		arg.buf->sem_perm.cgid = getegid();
		arg.buf->sem_perm.mode = (unsigned short)(set->mode & 0777u);
		arg.buf->sem_otime = (time_t)set->otime;
		arg.buf->sem_ctime = (time_t)set->ctime;
		arg.buf->sem_nsems = set->nsems;
		sysv_unlock();
		return (base_cmd == SEM_STAT) ? set->id : 0;

	case IPC_SET:
		if (!arg.buf) {
			sysv_unlock();
			errno = EFAULT;
			return -1;
		}
		set->mode = (uint16_t)(arg.buf->sem_perm.mode & 0777u);
		set->ctime = now_epoch_sec();
		sysv_unlock();
		return 0;

	default:
		sysv_unlock();
		errno = EINVAL;
		return -1;
	}
}

int semtimedop(int semid, struct sembuf *sops, size_t nsops, const struct timespec *timeout)
{
	if (!sysv_should_emulate()) {
		if (r_semtimedop)
			return r_semtimedop(semid, sops, nsops, timeout);
		errno = ENOSYS;
		return -1;
	}
	if (!sops || nsops == 0) {
		errno = EINVAL;
		return -1;
	}
	uint64_t deadline_ns = 0;
	bool has_deadline = false;
	if (timeout) {
		if (timeout->tv_sec < 0 || timeout->tv_nsec < 0 || timeout->tv_nsec >= 1000000000L) {
			errno = EINVAL;
			return -1;
		}
		has_deadline = true;
		deadline_ns = now_mono_ns() +
			      (uint64_t)timeout->tv_sec * 1000000000ULL +
			      (uint64_t)timeout->tv_nsec;
	}

	bool seen_valid = false;
	pid_t me = getpid();

	for (;;) {
		struct sysv_shared_state *st = sysv_lock();
		if (!st)
			return -1;

		struct sysv_sem_set *set = find_sem_by_id(st, semid);
		if (!set) {
			sysv_unlock();
			errno = seen_valid ? EIDRM : EINVAL;
			return -1;
		}
		seen_valid = true;

		/* Validate all semaphore indices before evaluating atomicity. */
		for (size_t i = 0; i < nsops; i++) {
			if (sops[i].sem_num >= set->nsems) {
				sysv_unlock();
				errno = EFBIG;
				return -1;
			}
		}

		/* Simulate all nsops atomically on a local copy. */
		int32_t sim[SYSV_MAX_SEMS_PER_SET];
		memcpy(sim, set->vals, sizeof(int32_t) * set->nsems);
		bool blocked = false;
		bool nowait_blocked = false;
		int wait_sem = -1;
		bool wait_zero = false;
		int range_err = 0;

		for (size_t i = 0; i < nsops; i++) {
			uint16_t sn = sops[i].sem_num;
			short op = sops[i].sem_op;
			if (op > 0) {
				if (sim[sn] + (int32_t)op > SYSV_SEMVMX) {
					range_err = ERANGE;
					break;
				}
				sim[sn] += (int32_t)op;
			} else if (op == 0) {
				if (sim[sn] != 0) {
					blocked = true;
					wait_sem = sn;
					wait_zero = true;
					if (sops[i].sem_flg & IPC_NOWAIT)
						nowait_blocked = true;
					break;
				}
			} else {
				if (sim[sn] + (int32_t)op < 0) {
					blocked = true;
					wait_sem = sn;
					wait_zero = false;
					if (sops[i].sem_flg & IPC_NOWAIT)
						nowait_blocked = true;
					break;
				}
				sim[sn] += (int32_t)op;
			}
		}

		if (range_err) {
			sysv_unlock();
			errno = range_err;
			return -1;
		}

		if (!blocked) {
			bool should_wake = false;
			for (uint16_t i = 0; i < set->nsems; i++) {
				if (sim[i] > set->vals[i] || (sim[i] == 0 && set->vals[i] != 0))
					should_wake = true;
				set->vals[i] = sim[i];
			}
			uint64_t ts = now_epoch_sec();
			set->otime = ts;
			for (size_t i = 0; i < nsops; i++) {
				uint16_t sn = sops[i].sem_num;
				set->last_pid[sn] = (int32_t)me;
				if ((sops[i].sem_flg & SEM_UNDO) && sops[i].sem_op != 0)
					record_sem_undo(st, (int32_t)me, semid, sn, -(int32_t)sops[i].sem_op);
			}
			if (should_wake) {
				atomic_fetch_add_explicit(&set->seq, 1u, memory_order_release);
				futex_wake_shared(&set->seq);
			}
			sysv_unlock();
			return 0;
		}

		/* Reap any dead-PID SEM_UNDO adjustments before blocking or returning EAGAIN. */
		if (reap_dead_undos_for_set(st, set)) {
			sysv_unlock();
			continue;
		}

		if (nowait_blocked) {
			sysv_unlock();
			errno = EAGAIN;
			return -1;
		}

		struct timespec rel;
		const struct timespec *rel_ptr = NULL;
		if (has_deadline) {
			uint64_t now = now_mono_ns();
			if (now >= deadline_ns) {
				sysv_unlock();
				errno = EAGAIN;
				return -1;
			}
			uint64_t rem = deadline_ns - now;
			rel.tv_sec = (time_t)(rem / 1000000000ULL);
			rel.tv_nsec = (long)(rem % 1000000000ULL);
			rel_ptr = &rel;
		}

		uint32_t cur_seq = atomic_load_explicit(&set->seq, memory_order_acquire);
		if (wait_sem >= 0) {
			if (wait_zero)
				set->zcnt[wait_sem]++;
			else
				set->ncnt[wait_sem]++;
		}
		_Atomic uint32_t *seq_ptr = &set->seq;
		sysv_unlock();

		int wrc = futex_wait_shared(seq_ptr, cur_seq, rel_ptr);
		int werr = (wrc < 0) ? errno : 0;

		st = sysv_lock();
		if (st) {
			set = find_sem_by_id(st, semid);
			if (set && wait_sem >= 0 && wait_sem < (int)set->nsems) {
				if (wait_zero && set->zcnt[wait_sem] > 0)
					set->zcnt[wait_sem]--;
				else if (!wait_zero && set->ncnt[wait_sem] > 0)
					set->ncnt[wait_sem]--;
			}
			sysv_unlock();
		}

		if (werr == EINTR) {
			errno = EINTR;
			return -1;
		}
		if (werr == ETIMEDOUT) {
			errno = EAGAIN;
			return -1;
		}
	}
}

int semop(int semid, struct sembuf *sops, size_t nsops)
{
	if (!sysv_should_emulate()) {
		if (r_semop)
			return r_semop(semid, sops, nsops);
		errno = ENOSYS;
		return -1;
	}
	return semtimedop(semid, sops, nsops, NULL);
}

/* Apply SEM_UNDO entries for this process on normal exit. */
__attribute__((destructor))
static void sysv_process_exit_cleanup(void)
{
	if (!g_sysv_emulate || !g_state || g_owner_pid != getpid())
		return;
	struct sysv_shared_state *st = sysv_lock();
	if (!st)
		return;
	int32_t me = (int32_t)getpid();
	for (int i = 0; i < SYSV_MAX_UNDOS; i++) {
		struct sysv_sem_undo *u = &st->undos[i];
		if (u->pid != me)
			continue;
		struct sysv_sem_set *set = find_sem_by_id(st, u->semid);
		if (set && u->semnum < set->nsems && u->adj != 0) {
			int32_t nv = set->vals[u->semnum] + (int32_t)u->adj;
			if (nv < 0) nv = 0;
			if (nv > SYSV_SEMVMX) nv = SYSV_SEMVMX;
			set->vals[u->semnum] = nv;
			atomic_fetch_add_explicit(&set->seq, 1u, memory_order_release);
			futex_wake_shared(&set->seq);
		}
		u->pid = 0;
		u->adj = 0;
	}
	for (int i = 0; i < g_attach_count; i++) {
		struct sysv_shm_slot *slot = find_shm_by_id(st, g_attaches[i].shmid);
		if (slot) {
			if (slot->nattch > 0)
				slot->nattch--;
			shm_maybe_reap(slot);
		}
	}
	g_attach_count = 0;
	sysv_unlock();
}
