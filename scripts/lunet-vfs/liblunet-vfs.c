/*
 * Path translation and process launch for the native Linux guest.
 *
 * Resolve absolute paths and symlinks against the guest root and bind map.
 * Child processes inherit the translated library paths. Unix-domain sockets
 * follow the same map for Wayland, X11, D-Bus and Wine. For glibc calls that
 * Android does not provide, the SIGSYS handler supplies a fallback or ENOSYS.
 *
 * Environment contract:
 *   LUNET_VFS_ROOTFS        absolute host path of guest rootfs (required to activate)
 *   LUNET_VFS_BINDS         semicolon-separated "host=guest" bind entries (longest guest prefix wins)
 *   LUNET_VFS_LDSO          optional override for guest ld-linux-aarch64.so.1 host path
 *   LUNET_VFS_DISABLE=1     pass through without rewriting
 *   LUNET_VFS_LOG=1         emit minimal diagnostics to stderr
 *   LUNET_VFS_STATS=1       report aggregate lookup counts on normal exit (no paths)
 */
#define _GNU_SOURCE
#include "vfs_internal.h"
#include <ctype.h>
#include <dirent.h>
#include <dlfcn.h>
#include <elf.h>
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <limits.h>
#include <pthread.h>
#include <pwd.h>
#include <sched.h>
#include <signal.h>
#include <spawn.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/inotify.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/statfs.h>
#include <sys/statvfs.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <ucontext.h>
#include <unistd.h>
#include <utime.h>

#define MAX_BINDS       128
#define MAX_SYMLINKS    24
#define VFS_PATH_MAX    PATH_MAX

struct vfs_bind {
	char host[VFS_PATH_MAX];
	char guest[VFS_PATH_MAX];
	size_t host_len;
	size_t guest_len;
	bool passthrough; /* host == guest (e.g. /dev, /proc, /sys) */
};

static bool g_vfs_active = false;
static bool g_vfs_log = false;
static bool g_sigall_patched = false;
static uintptr_t g_sigall_addr = 0;
static char g_vfs_trace_path[VFS_PATH_MAX];
static char g_rootfs[VFS_PATH_MAX];
static size_t g_rootfs_len = 0;
static char g_ldso[VFS_PATH_MAX];
static char g_exec_helper[VFS_PATH_MAX];
static char g_self_exe[VFS_PATH_MAX];
static char g_vfs_so[VFS_PATH_MAX];
static char *g_orig_binds = NULL;
static char *g_orig_preload = NULL;
static struct vfs_bind g_binds[MAX_BINDS];
static int g_bind_count = 0;
static pthread_once_t g_init_once = PTHREAD_ONCE_INIT;

static bool g_count_lookups;
static struct lookup_counts {
	unsigned long paths, root_walks, bind_walks, readlinks, redirects, leaf_stats;
} g_lookups;

#define COUNT_LOOKUP(field) do { \
	if (__builtin_expect(g_count_lookups, 0)) \
		__atomic_fetch_add(&g_lookups.field, 1UL, __ATOMIC_RELAXED); \
} while (0)

static void reset_child_counts(void)
{
	g_lookups = (struct lookup_counts){0};
}

__attribute__((destructor))
static void report_lookup_counts(void)
{
	if (!g_count_lookups)
		return;
	int saved_errno = errno;
	char line[256];
#define LOAD_COUNT(field) __atomic_load_n(&g_lookups.field, __ATOMIC_RELAXED)
	int n = snprintf(line, sizeof(line),
			 "lunet-vfs-stats pid=%d paths=%lu root_walks=%lu bind_walks=%lu readlinks=%lu redirects=%lu leaf_stats=%lu\n",
			 (int)getpid(), LOAD_COUNT(paths), LOAD_COUNT(root_walks), LOAD_COUNT(bind_walks), LOAD_COUNT(readlinks),
			 LOAD_COUNT(redirects), LOAD_COUNT(leaf_stats));
#undef LOAD_COUNT
	if (n > 0 && (size_t)n < sizeof(line))
		(void)syscall(__NR_write, STDERR_FILENO, line, (size_t)n);
	errno = saved_errno;
}

static bool g_has_cpu_mask = false;
static bool g_virtual_cpu_count = true;
static cpu_set_t g_cpu_mask;
static int g_cpu_mask_count = 0;
static char g_cpu_mask_env[32];
static char g_virtual_cpu_online[32];

/* Proactive zRAM MemoryGuard signal (RT signal 62: outside glibc/Bionic NPTL 32-36, Wine, V8). */
#define LUNET_MEMGUARD_SIGNAL 62
#ifndef MADV_PAGEOUT
#define MADV_PAGEOUT 21
#endif
static bool g_memguard_armed = false;
static char g_memguard_runtime[VFS_PATH_MAX];
static volatile sig_atomic_t g_memguard_busy = 0;

#define MAX_LONG_UNIX_BINDS 64
struct long_unix_bind {
	char proc_path[sizeof(((struct sockaddr_un *)0)->sun_path)];
	char guest_path[VFS_PATH_MAX];
};
static pthread_mutex_t g_long_unix_mtx = PTHREAD_MUTEX_INITIALIZER;
static struct long_unix_bind g_long_unix_binds[MAX_LONG_UNIX_BINDS];
static int g_long_unix_next = 0;

/* Real libc function pointers resolved via RTLD_NEXT. */
static int (*r_open)(const char *, int, ...);
static int (*r_open64)(const char *, int, ...);
static int (*r_openat)(int, const char *, int, ...);
static int (*r_openat64)(int, const char *, int, ...);
static int (*r_flock)(int, int);
static FILE *(*r_fopen)(const char *, const char *);
static FILE *(*r_fopen64)(const char *, const char *);
static FILE *(*r_freopen)(const char *, const char *, FILE *);
static FILE *(*r_freopen64)(const char *, const char *, FILE *);
static int (*r_stat)(const char *, struct stat *);
static int (*r_lstat)(const char *, struct stat *);
static int (*r_fstatat)(int, const char *, struct stat *, int);
static int (*r_stat64)(const char *, struct stat64 *);
static int (*r_lstat64)(const char *, struct stat64 *);
static int (*r_fstatat64)(int, const char *, struct stat64 *, int);
static int (*r_statx)(int, const char *, int, unsigned int, struct statx *);
static int (*r_access)(const char *, int);
static int (*r_faccessat)(int, const char *, int, int);
static ssize_t (*r_readlink)(const char *, char *, size_t);
static ssize_t (*r_readlinkat)(int, const char *, char *, size_t);
static char *(*r_realpath)(const char *, char *);
static DIR *(*r_opendir)(const char *);
static int (*r_scandir)(const char *, struct dirent ***,
			int (*)(const struct dirent *),
			int (*)(const struct dirent **, const struct dirent **));
static int (*r_scandir64)(const char *, struct dirent64 ***,
			  int (*)(const struct dirent64 *),
			  int (*)(const struct dirent64 **, const struct dirent64 **));
static int (*r_scandirat)(int, const char *, struct dirent ***,
			  int (*)(const struct dirent *),
			  int (*)(const struct dirent **, const struct dirent **));
static int (*r_scandirat64)(int, const char *, struct dirent64 ***,
			    int (*)(const struct dirent64 *),
			    int (*)(const struct dirent64 **, const struct dirent64 **));
static int (*r_mkdir)(const char *, mode_t);
static int (*r_mkdirat)(int, const char *, mode_t);
static int (*r_rmdir)(const char *);
static int (*r_unlink)(const char *);
static int (*r_unlinkat)(int, const char *, int);
static int (*r_rename)(const char *, const char *);
static int (*r_renameat)(int, const char *, int, const char *);
static int (*r_renameat2)(int, const char *, int, const char *, unsigned int);
static int (*r_link)(const char *, const char *);
static int (*r_linkat)(int, const char *, int, const char *, int);
static int (*r_symlink)(const char *, const char *);
static int (*r_symlinkat)(const char *, int, const char *);
static int (*r_chmod)(const char *, mode_t);
static int (*r_fchmodat)(int, const char *, mode_t, int);
static int (*r_chown)(const char *, uid_t, gid_t);
static int (*r_lchown)(const char *, uid_t, gid_t);
static int (*r_fchownat)(int, const char *, uid_t, gid_t, int);
static int (*r_utimensat)(int, const char *, const struct timespec[2], int);
static int (*r_utime)(const char *, const struct utimbuf *);
static int (*r_utimes)(const char *, const struct timeval[2]);
static int (*r_lutimes)(const char *, const struct timeval[2]);
static int (*r_mkfifo)(const char *, mode_t);
static int (*r_mkfifoat)(int, const char *, mode_t);
static int (*r_mknod)(const char *, mode_t, dev_t);
static int (*r_mknodat)(int, const char *, mode_t, dev_t);
static int (*r_xmknod)(int, const char *, mode_t, dev_t *);
static int (*r_xmknodat)(int, int, const char *, mode_t, dev_t *);
static int (*r_inotify_add_watch)(int, const char *, uint32_t);
static int (*r_truncate)(const char *, off_t);
static int (*r_truncate64)(const char *, off64_t);
static int (*r_chdir)(const char *);
static char *(*r_getcwd)(char *, size_t);
static int (*r_statfs)(const char *, struct statfs *);
static int (*r_statfs64)(const char *, struct statfs64 *);
static int (*r_statvfs)(const char *, struct statvfs *);
static int (*r_statvfs64)(const char *, struct statvfs64 *);
static int (*r_connect)(int, const struct sockaddr *, socklen_t);
static int (*r_bind)(int, const struct sockaddr *, socklen_t);
static int (*r_accept4)(int, struct sockaddr *, socklen_t *, int);
static int (*r_getsockname)(int, struct sockaddr *, socklen_t *);
static int (*r_getpeername)(int, struct sockaddr *, socklen_t *);
static ssize_t (*r_sendto)(int, const void *, size_t, int, const struct sockaddr *, socklen_t);
static ssize_t (*r_recvfrom)(int, void *, size_t, int, struct sockaddr *, socklen_t *);
static ssize_t (*r_sendmsg)(int, const struct msghdr *, int);
static ssize_t (*r_recvmsg)(int, struct msghdr *, int);
static struct passwd *(*r_getpwuid)(uid_t);
static int (*r_getpwuid_r)(uid_t, struct passwd *, char *, size_t, struct passwd **);
static struct passwd *(*r_getpwnam)(const char *);
static int (*r_getpwnam_r)(const char *, struct passwd *, char *, size_t, struct passwd **);
static struct group *(*r_getgrgid)(gid_t);
static int (*r_getgrgid_r)(gid_t, struct group *, char *, size_t, struct group **);
static struct group *(*r_getgrnam)(const char *);
static int (*r_getgrnam_r)(const char *, struct group *, char *, size_t, struct group **);
static int (*r_execve)(const char *, char *const[], char *const[]);
static int (*r_execveat)(int, const char *, char *const[], char *const[], int);
static int (*r_posix_spawn)(pid_t *, const char *, const posix_spawn_file_actions_t *,
			    const posix_spawnattr_t *, char *const[], char *const[]);
static int (*r_posix_spawnp)(pid_t *, const char *, const posix_spawn_file_actions_t *,
			     const posix_spawnattr_t *, char *const[], char *const[]);
static char *(*r_mkdtemp)(char *);
static int (*r_mkstemp)(char *);
static int (*r_mkostemps)(char *, int, int);
static int (*r_system)(const char *);
static FILE *(*r_popen)(const char *, const char *);
static int (*r_pclose)(FILE *);
static void *(*r_dlopen)(const char *, int);
static void *(*r_dlmopen)(Lmid_t, const char *, int);
static int (*r_sigprocmask)(int, const sigset_t *, sigset_t *);
static int (*r_pthread_sigmask)(int, const sigset_t *, sigset_t *);
static int (*r_sigaction)(int, const struct sigaction *, struct sigaction *);
static long (*r_sysconf)(int);
static int (*r_sched_setaffinity)(pid_t, size_t, const cpu_set_t *);

static void vfs_trace_write_raw(const char *buf, size_t len)
{
	if (g_vfs_trace_path[0]) {
		long fd = syscall(__NR_openat, AT_FDCWD, g_vfs_trace_path,
				  O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644);
		if (fd >= 0) {
			(void)syscall(__NR_write, (int)fd, buf, len);
			(void)syscall(__NR_close, (int)fd);
			return;
		}
	}
	(void)syscall(__NR_write, 2, buf, len);
}

static void vfs_log(const char *fmt, ...)
{
	if (!g_vfs_log)
		return;
	va_list ap;
	char msg[512];
	va_start(ap, fmt);
	vsnprintf(msg, sizeof(msg), fmt, ap);
	va_end(ap);
	char line[600];
	int n = snprintf(line, sizeof(line), "lunet-vfs[pid=%d]: %s\n", (int)getpid(), msg);
	if (n > 0)
		vfs_trace_write_raw(line, (size_t)n < sizeof(line) ? (size_t)n : sizeof(line) - 1);
}

/* ---- Path utilities ---- */

static size_t trim_trailing_slashes(char *p)
{
	size_t len = strlen(p);
	while (len > 1 && p[len - 1] == '/')
		p[--len] = '\0';
	return len;
}

static bool has_prefix_boundary(const char *path, size_t path_len,
				const char *prefix, size_t prefix_len)
{
	if (prefix_len == 1 && prefix[0] == '/')
		return path_len >= 1 && path[0] == '/';
	if (path_len < prefix_len)
		return false;
	if (memcmp(path, prefix, prefix_len) != 0)
		return false;
	return path_len == prefix_len || path[prefix_len] == '/';
}

/* Lexically normalize an absolute path (collapse //, /./, and /..). */
static bool normalize_abs_path(const char *in, char *out, size_t out_sz)
{
	if (!in || in[0] != '/')
		return false;
	const char *seg_starts[128];
	size_t seg_lens[128];
	int depth = 0;

	const char *p = in;
	while (*p) {
		while (*p == '/')
			p++;
		if (!*p)
			break;
		const char *start = p;
		while (*p && *p != '/')
			p++;
		size_t len = (size_t)(p - start);
		if (len == 1 && start[0] == '.')
			continue;
		if (len == 2 && start[0] == '.' && start[1] == '.') {
			if (depth > 0)
				depth--;
			continue;
		}
		if (depth >= 128)
			return false;
		seg_starts[depth] = start;
		seg_lens[depth] = len;
		depth++;
	}

	if (depth == 0) {
		if (out_sz < 2)
			return false;
		out[0] = '/';
		out[1] = '\0';
		return true;
	}

	size_t pos = 0;
	for (int i = 0; i < depth; i++) {
		if (pos + 1 + seg_lens[i] >= out_sz)
			return false;
		out[pos++] = '/';
		memcpy(out + pos, seg_starts[i], seg_lens[i]);
		pos += seg_lens[i];
	}
	out[pos] = '\0';
	return true;
}

/* Map a normalized host path back to a guest path (longest host prefix wins). */
static bool canonicalize_android_alias(const char *in, char *out, size_t out_sz)
{
	/* Android bind-mounts /data/data/<pkg> and /data/user/0/<pkg> to the same directory.
	 * Kernel getcwd() / readlink(/proc/self/fd/N) can return /data/data/... even when
	 * LUNET_VFS_ROOTFS / LUNET_VFS_BINDS use /data/user/0/... (or vice versa). */
	if (strncmp(g_rootfs, "/data/user/0/", 13) == 0 &&
	    strncmp(in, "/data/data/", 11) == 0) {
		int n = snprintf(out, out_sz, "/data/user/0/%s", in + 11);
		return n > 0 && (size_t)n < out_sz;
	}
	if (strncmp(g_rootfs, "/data/data/", 11) == 0 &&
	    strncmp(in, "/data/user/0/", 13) == 0) {
		int n = snprintf(out, out_sz, "/data/data/%s", in + 13);
		return n > 0 && (size_t)n < out_sz;
	}
	return false;
}

static bool host_to_guest_path(const char *host, char *guest_out, size_t out_sz)
{
	if (!g_vfs_active || !host || host[0] != '/')
		return false;
	char alias_buf[VFS_PATH_MAX];
	if (canonicalize_android_alias(host, alias_buf, sizeof(alias_buf)))
		host = alias_buf;
	size_t hlen = strlen(host);

	int best = -1;
	size_t best_len = 0;
	for (int i = 0; i < g_bind_count; i++) {
		if (has_prefix_boundary(host, hlen, g_binds[i].host, g_binds[i].host_len) &&
		    g_binds[i].host_len > best_len) {
			best = i;
			best_len = g_binds[i].host_len;
		}
	}
	if (best >= 0) {
		const char *rest = host + g_binds[best].host_len;
		int n = snprintf(guest_out, out_sz, "%s%s", g_binds[best].guest, rest);
		if (n > 0 && (size_t)n < out_sz) {
			trim_trailing_slashes(guest_out);
			return true;
		}
		return false;
	}
	if (has_prefix_boundary(host, hlen, g_rootfs, g_rootfs_len)) {
		const char *rest = host + g_rootfs_len;
		if (!*rest) {
			if (out_sz < 2)
				return false;
			guest_out[0] = '/';
			guest_out[1] = '\0';
			return true;
		}
		int n = snprintf(guest_out, out_sz, "%s", rest);
		return n > 0 && (size_t)n < out_sz;
	}
	/* Already outside rootfs/binds: return unchanged. */
	int n = snprintf(guest_out, out_sz, "%s", host);
	return n > 0 && (size_t)n < out_sz;
}

/* Return true if path is already an explicit host path rooted under g_rootfs or a non-passthrough bind host dir. */
static bool is_explicit_host_path(const char *path)
{
	if (!path || path[0] != '/')
		return false;
	char alias_buf[VFS_PATH_MAX];
	if (canonicalize_android_alias(path, alias_buf, sizeof(alias_buf)))
		path = alias_buf;
	size_t len = strlen(path);
	if (has_prefix_boundary(path, len, g_rootfs, g_rootfs_len))
		return true;
	for (int i = 0; i < g_bind_count; i++) {
		if (!g_binds[i].passthrough &&
		    has_prefix_boundary(path, len, g_binds[i].host, g_binds[i].host_len))
			return true;
	}
	return false;
}

/* Direct single-step guest -> host translation (without following symlinks). */
static bool guest_to_host_direct(const char *guest_norm, char *host_out, size_t out_sz)
{
	size_t glen = strlen(guest_norm);

	/* If caller already passed a host path rooted under g_rootfs or a bound host dir, keep it. */
	if (is_explicit_host_path(guest_norm)) {
		int n = snprintf(host_out, out_sz, "%s", guest_norm);
		return n > 0 && (size_t)n < out_sz;
	}

	/* Binds are sorted descending by guest_len, so first match is longest prefix. */
	for (int i = 0; i < g_bind_count; i++) {
		if (has_prefix_boundary(guest_norm, glen, g_binds[i].guest, g_binds[i].guest_len)) {
			const char *rest = guest_norm + g_binds[i].guest_len;
			int n = snprintf(host_out, out_sz, "%s%s", g_binds[i].host, rest);
			if (n > 0 && (size_t)n < out_sz) {
				trim_trailing_slashes(host_out);
				return true;
			}
			return false;
		}
	}

	/* Default: prefix with g_rootfs. */
	if (glen == 1 && guest_norm[0] == '/') {
		int n = snprintf(host_out, out_sz, "%s", g_rootfs);
		return n > 0 && (size_t)n < out_sz;
	}
	int n = snprintf(host_out, out_sz, "%s%s", g_rootfs, guest_norm);
	return n > 0 && (size_t)n < out_sz;
}

static bool get_base_guest_dir(int dirfd, char *out, size_t out_sz)
{
	char raw_host[VFS_PATH_MAX];
	if (dirfd == AT_FDCWD) {
		if (!r_getcwd(raw_host, sizeof(raw_host)))
			return false;
	} else {
		char fd_link[64];
		snprintf(fd_link, sizeof(fd_link), "/proc/self/fd/%d", dirfd);
		ssize_t n = r_readlink(fd_link, raw_host, sizeof(raw_host) - 1);
		if (n < 0)
			return false;
		raw_host[n] = '\0';
	}
	return host_to_guest_path(raw_host, out, out_sz);
}

/*
 * Translate (dirfd, path) into a host path, following in-guest symlinks safely so absolute
 * symlink targets (e.g. /lib/aarch64-linux-gnu/libc.so.6 or /usr/bin/dash) stay inside the
 * guest namespace. If follow_last == false, the final path component's symlink is not followed
 * (for lstat / readlink / unlink / rename / symlink).
 */
static bool parse_proc_exe_path(const char *norm_path, pid_t *pid_out, bool *is_self_out);
static int resolve_proc_exe_for_pid(pid_t pid, bool is_self, char *guest_out, size_t out_sz,
				    bool *from_virtual_out);

/* For a following metadata query the kernel can both inspect the final entry
 * and return its metadata. A final symlink still needs guest resolution. */
struct metadata_query {
	enum { META_STAT, META_STAT64, META_STATX, META_TRANSLATE_ONLY } kind;
	void *buf;
	unsigned mask;
	int result; /* 1 until the query has a final answer, then 0 or -1. */
};

/* Keep lookup errors even when flags or the statx mask require the original
 * syscall for the final entry. Leave invalid arguments to libc/the kernel,
 * which validates them before following any symlinks. */
static struct metadata_query *at_metadata_query(struct metadata_query *query, int flags)
{
	int allowed = AT_EMPTY_PATH | AT_SYMLINK_NOFOLLOW | AT_NO_AUTOMOUNT;
	if (query->kind == META_STATX) {
		allowed |= AT_STATX_SYNC_TYPE;
		if ((flags & AT_STATX_SYNC_TYPE) == AT_STATX_SYNC_TYPE || (query->mask & STATX__RESERVED))
			return NULL;
		if (!(query->mask & STATX_TYPE))
			query->kind = META_TRANSLATE_ONLY;
	}
	if (flags & ~allowed)
		return NULL;
	if (flags)
		query->kind = META_TRANSLATE_ONLY;
	return query;
}

static bool query_leaf(struct metadata_query *query, const char *host)
{
	COUNT_LOOKUP(leaf_stats);
	int rc;
	if (query->kind == META_STATX) {
		struct statx *st = query->buf;
		rc = r_statx(AT_FDCWD, host, AT_SYMLINK_NOFOLLOW, query->mask, st);
		if (!rc && !(st->stx_mask & STATX_TYPE)) {
			query->kind = META_TRANSLATE_ONLY;
			return false;
		}
		if (!rc && S_ISLNK(st->stx_mode))
			return false;
	} else if (query->kind == META_STAT64 && r_lstat64) {
		struct stat64 *st = query->buf;
		rc = r_lstat64(host, st);
		if (!rc && S_ISLNK(st->st_mode))
			return false;
	} else {
		struct stat *st = query->buf;
		rc = r_lstat(host, st);
		if (!rc && S_ISLNK(st->st_mode))
			return false;
	}
	query->result = rc;
	return true;
}

static bool translate_lookup(int dirfd, const char *path, bool follow_last,
			     char *host_out, size_t out_sz, struct metadata_query *query)
{
	/* Only an actually empty name uses the original dirfd with AT_EMPTY_PATH. */
	if (!g_vfs_active || !path || !path[0])
		return false;
	/* "." always refers to the real kernel CWD or dirfd directly; avoid unnecessary
	 * getcwd/readlink + guest round-trip (fixes Wine server.c stat(".")). */
	if (path[0] == '.' && path[1] == '\0')
		return false;
	COUNT_LOOKUP(paths);

	char guest_cur[VFS_PATH_MAX];
	if (path[0] == '/') {
		/* Already an explicit host path inside rootfs or a bound host dir? Pass straight through. */
		if (is_explicit_host_path(path)) {
			int n = snprintf(host_out, out_sz, "%s", path);
			return n > 0 && (size_t)n < out_sz;
		}
		if (!normalize_abs_path(path, guest_cur, sizeof(guest_cur)))
			return false;
	} else {
		char base[VFS_PATH_MAX];
		if (!get_base_guest_dir(dirfd, base, sizeof(base)))
			return false;
		char joined[VFS_PATH_MAX];
		int n = snprintf(joined, sizeof(joined), "%s/%s",
				 (strcmp(base, "/") == 0) ? "" : base, path);
		if (n <= 0 || (size_t)n >= sizeof(joined))
			return false;
		if (!normalize_abs_path(joined, guest_cur, sizeof(guest_cur)))
			return false;
	}

	if (follow_last) {
		pid_t proc_pid = 0;
		bool is_self = false;
		if (parse_proc_exe_path(guest_cur, &proc_pid, &is_self)) {
			char exe_guest[VFS_PATH_MAX];
			bool from_virtual = false;
			int saved_errno = errno;
			if (resolve_proc_exe_for_pid(proc_pid, is_self, exe_guest, sizeof(exe_guest),
						     &from_virtual) == 0 &&
			    from_virtual && exe_guest[0] == '/') {
				(void)normalize_abs_path(exe_guest, guest_cur, sizeof(guest_cur));
			}
			errno = saved_errno;
		}
	}

	/*
	 * Walk guest components and redirect any symlink encountered (especially absolute ones
	 * inside rootfs) within guest space. Passthrough mounts (/proc, /sys, /dev) are handed
	 * directly to the kernel without walking.
	 */
	int symlinks_followed = 0;
	for (;;) {
		size_t glen = strlen(guest_cur);
		/* g_binds is sorted descending by guest_len: the first matching prefix wins.
		 * Only short-circuit to passthrough when the winning (longest) bind is passthrough;
		 * longer non-passthrough binds under /dev or /sys (e.g. /dev/shm, /dev/input,
		 * /sys/bus/usb) must NEVER be shadowed by /dev or /sys passthrough! */
		const struct vfs_bind *mount = NULL;
		for (int i = 0; i < g_bind_count; i++) {
			if (has_prefix_boundary(guest_cur, glen, g_binds[i].guest, g_binds[i].guest_len)) {
				if (g_binds[i].passthrough) {
					int n = snprintf(host_out, out_sz, "%s", guest_cur);
					return n > 0 && (size_t)n < out_sz;
				}
				mount = &g_binds[i];
				break;
			}
		}

		/* Below the longest matching bind, all component prefixes have
		 * the same mapping. Ancestors still need separate translations.
		 * Rebuild after each link and on every lookup, even for misses. */
		size_t guest_base = mount ? mount->guest_len : 0;
		size_t host_base = mount ? mount->host_len : g_rootfs_len;
		bool prepared = glen > 1 && guest_base != 1 && host_base + glen - guest_base < out_sz &&
				!is_explicit_host_path(guest_cur);
		if (mount)
			COUNT_LOOKUP(bind_walks);
		else
			COUNT_LOOKUP(root_walks);
		if (prepared) {
			memcpy(host_out, mount ? mount->host : g_rootfs, host_base);
			memcpy(host_out + host_base, guest_cur + guest_base, glen - guest_base + 1);
		}
		bool restarted = false;
		char *p = guest_cur;

		while (*p) {
			while (*p == '/')
				p++;
			if (!*p)
				break;
			const char *seg = p;
			while (*p && *p != '/')
				p++;
			size_t slen = (size_t)(p - seg);
			bool is_last = (*p == '\0');

			size_t plen = (size_t)(p - guest_cur);

			if (is_last && !follow_last)
				break;

			char htmp[VFS_PATH_MAX];
			bool reuse = prepared && plen >= guest_base;
			const char *mapped = reuse ? host_out : htmp;
			if (reuse) {
				host_out[host_base + plen - guest_base] = '\0';
			} else {
				*p = '\0';
				bool ok = guest_to_host_direct(guest_cur, htmp, sizeof(htmp));
				*p = is_last ? '\0' : '/';
				if (!ok)
					return false;
			}
			char linkbuf[VFS_PATH_MAX];
			ssize_t llen;
			bool inspect = is_last && query && query->kind != META_TRANSLATE_ONLY;
			for (unsigned retry = 0;; ++retry) {
				if (inspect && query_leaf(query, mapped))
					return true;
				COUNT_LOOKUP(readlinks);
				llen = r_readlink(mapped, linkbuf, sizeof(linkbuf) - 1);
				if (llen >= 0 || !inspect || query->kind == META_TRANSLATE_ONLY)
					break;
				/* An atomic rename may replace the observed link with a file.
				 * Recheck without following a new link in the host namespace. */
				if (errno == EINVAL) {
					if (retry < MAX_SYMLINKS)
						continue;
					errno = EAGAIN;
				}
				query->result = -1;
				return true;
			}
			if (reuse && !is_last)
				host_out[host_base + plen - guest_base] = '/';
			if (llen > 0) {
				COUNT_LOOKUP(redirects);
				if (++symlinks_followed > MAX_SYMLINKS) {
					errno = ELOOP;
					/* The guest path failed. Retrying a stat against the
					 * original host spelling would discard that error. */
					if (query) {
						query->result = -1;
						return true;
					}
					return false;
				}
				linkbuf[llen] = '\0';
				char next_guest[VFS_PATH_MAX];
				if (linkbuf[0] == '/') {
					int n = snprintf(next_guest, sizeof(next_guest), "%s%s",
							 linkbuf, p);
					if (n <= 0 || (size_t)n >= sizeof(next_guest))
						return false;
				} else {
					/* Parent directory of current segment in guest space. */
					size_t parent_len = plen - slen;
					while (parent_len > 1 && guest_cur[parent_len - 1] == '/')
						parent_len--;
					int n = snprintf(next_guest, sizeof(next_guest), "%.*s/%s%s",
							 (int)parent_len,
							 parent_len == 0 ? "" : guest_cur,
							 linkbuf, p);
					if (n <= 0 || (size_t)n >= sizeof(next_guest))
						return false;
				}
				if (!normalize_abs_path(next_guest, guest_cur, sizeof(guest_cur)))
					return false;
				restarted = true;
				break;
			}
		}

		if (!restarted)
			return prepared || guest_to_host_direct(guest_cur, host_out, out_sz);
	}
}

static bool vfs_translate(int dirfd, const char *path, bool follow_last,
			  char *host_out, size_t out_sz)
{
	return translate_lookup(dirfd, path, follow_last, host_out, out_sz, NULL);
}

/* ---- Android seccomp SIGSYS handler ---- */

/* Async-signal-safe raw syscall returning raw kernel value (-errno on error, never touching errno). */
#if defined(__aarch64__)
static inline long raw_syscall6(long nr, long a0, long a1, long a2, long a3, long a4, long a5)
{
	register long x8 __asm__("x8") = nr;
	register long x0 __asm__("x0") = a0;
	register long x1 __asm__("x1") = a1;
	register long x2 __asm__("x2") = a2;
	register long x3 __asm__("x3") = a3;
	register long x4 __asm__("x4") = a4;
	register long x5 __asm__("x5") = a5;
	__asm__ volatile("svc #0"
			 : "+r"(x0)
			 : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x5)
			 : "memory", "cc");
	return x0;
}
#endif

static void lunet_sigsys_handler(int sig, siginfo_t *info, void *ucontext)
{
	(void)sig;
	if (!info || !ucontext)
		_exit(159);
	ucontext_t *uc = (ucontext_t *)ucontext;
	int nr = info->si_syscall;
	long ret = -ENOSYS;

	if (g_vfs_log) {
		char msg[64];
		int pos = 0;
		const char pfx[] = "lunet-vfs: caught SIGSYS nr=";
		memcpy(msg, pfx, sizeof(pfx) - 1);
		pos = (int)(sizeof(pfx) - 1);
		int v = nr;
		if (v < 0) {
			msg[pos++] = '-';
			v = -v;
		}
		char rev[16];
		int rn = 0;
		do {
			rev[rn++] = (char)('0' + (v % 10));
			v /= 10;
		} while (v > 0 && rn < 16);
		while (rn > 0)
			msg[pos++] = rev[--rn];
		msg[pos++] = '\n';
		vfs_trace_write_raw(msg, (size_t)pos);
	}

	/* Emulate or no-op syscalls that Android untrusted_app seccomp denies. */
	switch (nr) {
#if defined(__aarch64__) && defined(__NR_accept) && defined(__NR_accept4)
	case __NR_accept:
		/* Android bionic seccomp allows accept4(242) but traps legacy accept(202). */
		ret = raw_syscall6(__NR_accept4,
				   (long)uc->uc_mcontext.regs[0],
				   (long)uc->uc_mcontext.regs[1],
				   (long)uc->uc_mcontext.regs[2],
				   0, 0, 0);
		break;
#endif
#if defined(__aarch64__) && defined(__NR_faccessat2) && defined(__NR_faccessat)
	case __NR_faccessat2:
		if (uc->uc_mcontext.regs[3] == 0)
			ret = raw_syscall6(__NR_faccessat,
					   (long)uc->uc_mcontext.regs[0],
					   (long)uc->uc_mcontext.regs[1],
					   (long)uc->uc_mcontext.regs[2],
					   0, 0, 0);
		else
			ret = -ENOSYS;
		break;
#endif
#if defined(__aarch64__) && defined(__NR_fchmodat2) && defined(__NR_fchmodat)
	case __NR_fchmodat2:
		if (uc->uc_mcontext.regs[3] == 0)
			ret = raw_syscall6(__NR_fchmodat,
					   (long)uc->uc_mcontext.regs[0],
					   (long)uc->uc_mcontext.regs[1],
					   (long)uc->uc_mcontext.regs[2],
					   0, 0, 0);
		else
			ret = -ENOSYS;
		break;
#endif
#if defined(__aarch64__) && defined(__NR_renameat2) && defined(__NR_renameat)
	case __NR_renameat2:
		if (uc->uc_mcontext.regs[4] == 0)
			ret = raw_syscall6(__NR_renameat,
					   (long)uc->uc_mcontext.regs[0],
					   (long)uc->uc_mcontext.regs[1],
					   (long)uc->uc_mcontext.regs[2],
					   (long)uc->uc_mcontext.regs[3],
					   0, 0);
		else
			ret = -ENOSYS;
		break;
#endif
#ifdef __NR_setuid
	case __NR_setuid:
#endif
#ifdef __NR_setgid
	case __NR_setgid:
#endif
#ifdef __NR_setreuid
	case __NR_setreuid:
#endif
#ifdef __NR_setregid
	case __NR_setregid:
#endif
#ifdef __NR_setresuid
	case __NR_setresuid:
#endif
#ifdef __NR_setresgid
	case __NR_setresgid:
#endif
#ifdef __NR_setgroups
	case __NR_setgroups:
#endif
#ifdef __NR_set_robust_list
	case __NR_set_robust_list:
#endif
		ret = 0;
		break;
	default:
		/* rseq, epoll_pwait2, openat2, clone3, close_range, futex_waitv, etc. -> -ENOSYS */
		ret = -ENOSYS;
		break;
	}

#if defined(__aarch64__)
	uc->uc_mcontext.regs[0] = (uint64_t)ret;
#elif defined(__x86_64__)
	uc->uc_mcontext.gregs[REG_RAX] = (greg_t)ret;
#else
	(void)uc;
	(void)ret;
#endif
}

#if defined(__aarch64__)
static bool is_rodata_page_safe(uintptr_t libc_base, uintptr_t pg, uintptr_t pg_sz)
{
	const Elf64_Ehdr *eh = (const Elf64_Ehdr *)libc_base;
	if (memcmp(eh->e_ident, ELFMAG, SELFMAG) != 0 || eh->e_ident[EI_CLASS] != ELFCLASS64)
		return false;
	const Elf64_Phdr *ph = (const Elf64_Phdr *)(libc_base + eh->e_phoff);
	uintptr_t off = pg - libc_base;
	bool found_seg = false;
	bool seg_is_exec = false;
	uintptr_t eh_frame_off = 0;
	for (uint16_t i = 0; i < eh->e_phnum; i++) {
		if (ph[i].p_type == PT_LOAD &&
		    off >= ph[i].p_vaddr && off < ph[i].p_vaddr + ph[i].p_memsz) {
			found_seg = true;
			seg_is_exec = (ph[i].p_flags & PF_X) != 0;
		}
		if (ph[i].p_type == PT_GNU_EH_FRAME)
			eh_frame_off = ph[i].p_vaddr;
	}
	if (!found_seg)
		return false;
	if (!seg_is_exec)
		return true;
	/* Combined RX PT_LOAD (e.g. SteamOS glibc 2.43): sigall_set resides near the end of
	 * .rodata immediately before PT_GNU_EH_FRAME, well past .text so restoring PROT_READ
	 * never removes exec permission from any code page and avoids SELinux execmod. */
	return eh_frame_off > 0 && off <= eh_frame_off &&
	       off + pg_sz <= eh_frame_off + pg_sz &&
	       off + 0x20000U >= eh_frame_off;
}

static uint64_t *scan_aarch64_sigall_ref(const uint32_t *code, size_t max_insns,
					 uintptr_t libc_base)
{
	for (size_t i = 0; i < max_insns; i++) {
		/* Match: mov x8, #135 (__NR_rt_sigprocmask) followed shortly by svc #0. */
		if (code[i] != 0xd28010e8U)
			continue;
		bool has_svc = false;
		for (size_t k = 1; k <= 3 && i + k < max_insns; k++) {
			if (code[i + k] == 0xd4000001U) {
				has_svc = true;
				break;
			}
		}
		if (!has_svc)
			continue;
		bool saw_sig_block = false;
		const uint32_t *adrp_pc = NULL;
		uint32_t adrp_insn = 0;
		uint32_t add_insn = 0;
		size_t start = i > 8 ? i - 8 : 0;
		for (size_t j = start; j < i; j++) {
			uint32_t ins = code[j];
			if (ins == 0xd2800000U) /* mov x0, #0 (SIG_BLOCK) */
				saw_sig_block = true;
			else if ((ins & 0x9f00001fU) == 0x90000001U) { /* adrp x1, ... */
				adrp_pc = &code[j];
				adrp_insn = ins;
				add_insn = 0;
			} else if (adrp_pc && (ins & 0xffc003ffU) == 0x91000021U) { /* add x1, x1, #imm12 */
				add_insn = ins;
			}
		}
		if (!saw_sig_block || !adrp_pc || !add_insn)
			continue;
		int64_t immlo = (adrp_insn >> 29) & 3;
		int64_t immhi = (adrp_insn >> 5) & 0x7ffff;
		int64_t imm = (immhi << 2) | immlo;
		if (imm & (1LL << 20))
			imm |= ~((1LL << 21) - 1);
		uintptr_t page_addr = ((uintptr_t)adrp_pc & ~(uintptr_t)0xfffU) +
				      (uintptr_t)(imm << 12);
		uint32_t imm12 = (add_insn >> 10) & 0xfffU;
		uintptr_t target = page_addr + imm12;
		if ((target & 7U) != 0)
			continue;
		if (target <= libc_base || target >= libc_base + (16ULL << 20))
			continue;
		uint64_t *p = (uint64_t *)target;
		if ((*p & 0xffffULL) == 0xffffULL)
			return p;
	}
	return NULL;
}

/*
 * Glibc 2.34+/2.43 internally masks ALL 64 signals (via a shared `.rodata` constant
 * `sigall_set = 0xffffffffffffffff`) around `_Fork()`, `posix_spawn()`, and `pthread_create()`
 * using direct `svc #0` `rt_sigprocmask` syscalls that bypass PLT interposition. On Android
 * `untrusted_app` seccomp (`SECCOMP_RET_TRAP`), executing `set_robust_list(99)` or `clone3(435)`
 * while `SIGSYS` is blocked causes the kernel (`force_sig_seccomp`) to immediately kill the
 * process/child with `SIGSYS (159)` before our handler can run.
 *
 * Clearing ONLY the `SIGSYS` bit from glibc's in-memory `sigall_set` keeps `SIGSYS` deliverable
 * across `_Fork`, `fork`, `posix_spawn`, `pthread_create`, and `start_thread` while keeping all
 * other signals blocked as glibc expects.
 */
static void unmask_glibc_sigall_set(void)
{
	if (g_sigall_patched)
		return;
	void *fn = dlsym(RTLD_NEXT, "pthread_create");
	if (!fn)
		fn = dlsym(RTLD_NEXT, "_Fork");
	if (!fn)
		return;
	Dl_info dli;
	if (!dladdr(fn, &dli) || !dli.dli_fbase)
		return;
	uintptr_t libc_base = (uintptr_t)dli.dli_fbase;
	uint64_t *sigall = NULL;

	void *pc_fn = dlsym(RTLD_NEXT, "pthread_create");
	if (pc_fn)
		sigall = scan_aarch64_sigall_ref((const uint32_t *)pc_fn, 768, libc_base);

	if (!sigall) {
		void *fork_fn = dlsym(RTLD_NEXT, "_Fork");
		if (fork_fn) {
			const uint32_t *fc = (const uint32_t *)fork_fn;
			sigall = scan_aarch64_sigall_ref(fc, 64, libc_base);
			for (size_t i = 0; !sigall && i < 48; i++) {
				if ((fc[i] & 0xfc000000U) == 0x94000000U) { /* bl target */
					int32_t imm26 = (int32_t)(fc[i] << 6) >> 6;
					uintptr_t callee = (uintptr_t)&fc[i] + ((intptr_t)imm26 << 2);
					if (callee > libc_base && callee < libc_base + (16ULL << 20))
						sigall = scan_aarch64_sigall_ref((const uint32_t *)callee, 32, libc_base);
				}
			}
		}
	}
	if (!sigall)
		return;

	uint64_t sigsys_bit = 1ULL << (SIGSYS - 1);
	if ((*sigall & sigsys_bit) == 0) {
		g_sigall_patched = true;
		g_sigall_addr = (uintptr_t)sigall;
		return;
	}

	long pg_raw = sysconf(_SC_PAGESIZE);
	uintptr_t pg_sz = pg_raw > 0 ? (uintptr_t)pg_raw : 4096U;
	uintptr_t pg = (uintptr_t)sigall & ~(pg_sz - 1U);
	if (!is_rodata_page_safe(libc_base, pg, pg_sz))
		return;
	if (mprotect((void *)pg, pg_sz, PROT_READ | PROT_WRITE) != 0)
		return;
	*sigall &= ~sigsys_bit;
	(void)mprotect((void *)pg, pg_sz, PROT_READ);
	g_sigall_patched = true;
	g_sigall_addr = (uintptr_t)sigall;
}
#else
static void unmask_glibc_sigall_set(void) {}
#endif

static void install_sigsys_handler(void)
{
	struct sigaction sa;
	memset(&sa, 0, sizeof(sa));
	sa.sa_sigaction = lunet_sigsys_handler;
	sa.sa_flags = SA_SIGINFO | SA_RESTART | SA_NODEFER;
	sigemptyset(&sa.sa_mask);
	if (r_sigaction)
		(void)r_sigaction(SIGSYS, &sa, NULL);
	else
		(void)sigaction(SIGSYS, &sa, NULL);
	sigset_t unblock;
	sigemptyset(&unblock);
	sigaddset(&unblock, SIGSYS);
	if (r_sigprocmask)
		(void)r_sigprocmask(SIG_UNBLOCK, &unblock, NULL);
	else
		(void)sigprocmask(SIG_UNBLOCK, &unblock, NULL);
	unmask_glibc_sigall_set();
}

/* ---- Async-signal-safe proactive zRAM MemoryGuard (MADV_PAGEOUT / MADV_WILLNEED) ---- */

static void mg_append_str(char *dst, size_t cap, size_t *pos, const char *s)
{
	while (*s && *pos + 1 < cap) {
		dst[*pos] = *s++;
		(*pos)++;
	}
	if (*pos < cap)
		dst[*pos] = '\0';
}

static void mg_append_u64(char *dst, size_t cap, size_t *pos, uint64_t v)
{
	char rev[24];
	size_t n = 0;
	if (v == 0) {
		rev[n++] = '0';
	} else {
		while (v > 0 && n < sizeof(rev)) {
			rev[n++] = (char)('0' + (v % 10U));
			v /= 10U;
		}
	}
	while (n > 0 && *pos + 1 < cap) {
		dst[*pos] = rev[--n];
		(*pos)++;
	}
	if (*pos < cap)
		dst[*pos] = '\0';
}

static bool mg_parse_hex(const char **pp, uint64_t *out)
{
	const char *p = *pp;
	uint64_t v = 0;
	size_t digits = 0;
	while (*p) {
		unsigned d;
		if (*p >= '0' && *p <= '9')
			d = (unsigned)(*p - '0');
		else if (*p >= 'a' && *p <= 'f')
			d = (unsigned)(*p - 'a' + 10);
		else if (*p >= 'A' && *p <= 'F')
			d = (unsigned)(*p - 'A' + 10);
		else
			break;
		v = (v << 4) | d;
		digits++;
		p++;
	}
	if (digits == 0)
		return false;
	*pp = p;
	*out = v;
	return true;
}

static bool mg_parse_u64(const char **pp, uint64_t *out)
{
	const char *p = *pp;
	uint64_t v = 0;
	size_t digits = 0;
	while (*p >= '0' && *p <= '9') {
		v = v * 10U + (uint64_t)(*p - '0');
		digits++;
		p++;
	}
	if (digits == 0)
		return false;
	*pp = p;
	*out = v;
	return true;
}

static bool mg_contains_substr(const char *hay, const char *needle)
{
	size_t nlen = 0;
	while (needle[nlen])
		nlen++;
	if (nlen == 0)
		return true;
	for (size_t i = 0; hay[i]; i++) {
		size_t j = 0;
		while (j < nlen && hay[i + j] == needle[j])
			j++;
		if (j == nlen)
			return true;
	}
	return false;
}

static bool mg_parse_reclaimable_map(const char *line, uintptr_t sp_addr,
				     uintptr_t *out_start, uintptr_t *out_end)
{
	const char *p = line;
	uint64_t start = 0, end = 0;
	if (!mg_parse_hex(&p, &start) || *p != '-')
		return false;
	p++;
	if (!mg_parse_hex(&p, &end) || *p != ' ')
		return false;
	while (*p == ' ')
		p++;
	/* Require private writable non-exec anonymous memory ("rw-p"). */
	if (p[0] != 'r' || p[1] != 'w' || p[2] != '-' || p[3] != 'p' || p[4] != ' ')
		return false;
	p += 5;
	/* Skip offset, dev, parse inode. */
	while (*p == ' ') p++;
	while (*p && *p != ' ') p++;
	while (*p == ' ') p++;
	while (*p && *p != ' ') p++;
	while (*p == ' ') p++;
	uint64_t inode = 1;
	if (!mg_parse_u64(&p, &inode) || inode != 0)
		return false;
	while (*p == ' ' || *p == '\t')
		p++;
	/* Trim trailing CR/LF from optional pathname. */
	size_t plen = 0;
	while (p[plen] && p[plen] != '\n' && p[plen] != '\r')
		plen++;
	/* Allow unnamed anonymous, [heap], or [anon:...] (excluding stack/signal arenas). */
	if (plen > 0) {
		bool is_heap = (plen == 6 && p[0] == '[' && p[1] == 'h' && p[2] == 'e' &&
				p[3] == 'a' && p[4] == 'p' && p[5] == ']');
		bool is_anon = (plen > 6 && p[0] == '[' && p[1] == 'a' && p[2] == 'n' &&
				p[3] == 'o' && p[4] == 'n' && p[5] == ':');
		if (!is_heap && !is_anon)
			return false;
		if (is_anon && (mg_contains_substr(p, "stack") || mg_contains_substr(p, "signal")))
			return false;
	}
	if (end <= start)
		return false;
	uint64_t len = end - start;
	if (len < 65536ULL || (start & 4095ULL) != 0 || (end & 4095ULL) != 0)
		return false;
	if (sp_addr >= (uintptr_t)start && sp_addr < (uintptr_t)end)
		return false;
	*out_start = (uintptr_t)start;
	*out_end = (uintptr_t)end;
	return true;
}

static void mg_write_ack(const char *ack_path, const char *status, const char *op, uint64_t val)
{
	char out[96];
	size_t pos = 0;
	mg_append_str(out, sizeof(out), &pos, status);
	if (op && op[0]) {
		mg_append_str(out, sizeof(out), &pos, " ");
		mg_append_str(out, sizeof(out), &pos, op);
	}
	mg_append_str(out, sizeof(out), &pos, " ");
	mg_append_u64(out, sizeof(out), &pos, val);
	mg_append_str(out, sizeof(out), &pos, "\n");
	long fd = syscall(__NR_openat, AT_FDCWD, ack_path,
			  O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
	if (fd >= 0) {
		(void)syscall(__NR_write, (int)fd, out, pos);
		(void)syscall(__NR_close, (int)fd);
	}
}

static void lunet_memguard_handler(int sig, siginfo_t *info, void *ucontext)
{
	(void)sig;
	(void)info;
	(void)ucontext;
	int saved_errno = errno;
	if (!g_memguard_armed || !g_memguard_runtime[0] || g_memguard_busy) {
		errno = saved_errno;
		return;
	}
	g_memguard_busy = 1;

	uint64_t pid = (uint64_t)syscall(__NR_getpid);
	char cmd_path[VFS_PATH_MAX];
	char ack_path[VFS_PATH_MAX];
	size_t p1 = 0, p2 = 0;
	mg_append_str(cmd_path, sizeof(cmd_path), &p1, g_memguard_runtime);
	mg_append_str(cmd_path, sizeof(cmd_path), &p1, "/memguard.");
	mg_append_u64(cmd_path, sizeof(cmd_path), &p1, pid);
	mg_append_str(cmd_path, sizeof(cmd_path), &p1, ".cmd");

	mg_append_str(ack_path, sizeof(ack_path), &p2, g_memguard_runtime);
	mg_append_str(ack_path, sizeof(ack_path), &p2, "/memguard.");
	mg_append_u64(ack_path, sizeof(ack_path), &p2, pid);
	mg_append_str(ack_path, sizeof(ack_path), &p2, ".ack");

	long cfd = syscall(__NR_openat, AT_FDCWD, cmd_path, O_RDONLY | O_CLOEXEC, 0);
	if (cfd < 0) {
		g_memguard_busy = 0;
		errno = saved_errno;
		return;
	}
	char cmd[128];
	long cn = syscall(__NR_read, (int)cfd, cmd, sizeof(cmd) - 1);
	(void)syscall(__NR_close, (int)cfd);
	(void)syscall(__NR_unlinkat, AT_FDCWD, cmd_path, 0);
	if (cn <= 0) {
		g_memguard_busy = 0;
		errno = saved_errno;
		return;
	}
	cmd[cn] = '\0';

	const char *cp = cmd;
	while (*cp == ' ' || *cp == '\t' || *cp == '\r' || *cp == '\n')
		cp++;
	int advice = -1;
	const char *op_name = NULL;
	if (cp[0] == 'p' && cp[1] == 'a' && cp[2] == 'g' && cp[3] == 'e' &&
	    cp[4] == 'o' && cp[5] == 'u' && cp[6] == 't' &&
	    (cp[7] == '\0' || cp[7] == ' ' || cp[7] == '\t' || cp[7] == '\n' || cp[7] == '\r')) {
		advice = MADV_PAGEOUT;
		op_name = "pageout";
		cp += 7;
	} else if (cp[0] == 'w' && cp[1] == 'i' && cp[2] == 'l' && cp[3] == 'l' &&
		   cp[4] == 'n' && cp[5] == 'e' && cp[6] == 'e' && cp[7] == 'd' &&
		   (cp[8] == '\0' || cp[8] == ' ' || cp[8] == '\t' || cp[8] == '\n' || cp[8] == '\r')) {
		advice = MADV_WILLNEED;
		op_name = "willneed";
		cp += 8;
	} else {
		mg_write_ack(ack_path, "err", "bad_cmd", 0);
		g_memguard_busy = 0;
		errno = saved_errno;
		return;
	}

	while (*cp == ' ' || *cp == '\t')
		cp++;
	uint64_t budget_kb = 524288ULL; /* 512 MiB default */
	uint64_t parsed_kb = 0;
	if (mg_parse_u64(&cp, &parsed_kb) && parsed_kb > 0)
		budget_kb = parsed_kb;
	if (budget_kb < 4096ULL)
		budget_kb = 4096ULL;
	if (budget_kb > 2097152ULL)
		budget_kb = 2097152ULL;
	uint64_t budget_bytes = budget_kb * 1024ULL;

	long mfd = syscall(__NR_openat, AT_FDCWD, "/proc/self/maps", O_RDONLY | O_CLOEXEC, 0);
	if (mfd < 0) {
		mg_write_ack(ack_path, "err", "maps", (uint64_t)(errno > 0 ? errno : 1));
		g_memguard_busy = 0;
		errno = saved_errno;
		return;
	}

	char rbuf[4096];
	char line[512];
	size_t lpos = 0;
	bool skip_eol = false;
	uintptr_t sp_addr = (uintptr_t)&line[0];
	uint64_t processed_bytes = 0;
	uint64_t reclaimed_bytes = 0;
	int fatal_err = 0;

	while (processed_bytes < budget_bytes && fatal_err == 0) {
		long n = syscall(__NR_read, (int)mfd, rbuf, sizeof(rbuf));
		if (n <= 0)
			break;
		for (long i = 0; i < n && processed_bytes < budget_bytes && fatal_err == 0; i++) {
			char c = rbuf[i];
			if (c == '\n') {
				if (!skip_eol && lpos > 0) {
					line[lpos] = '\0';
					uintptr_t s = 0, e = 0;
					if (mg_parse_reclaimable_map(line, sp_addr, &s, &e)) {
						uintptr_t cur = s;
						while (cur < e && processed_bytes < budget_bytes) {
							uint64_t rem_map = (uint64_t)(e - cur);
							uint64_t rem_bud = budget_bytes - processed_bytes;
							uint64_t chunk = rem_map < rem_bud ? rem_map : rem_bud;
							if (chunk > 1048576ULL)
								chunk = 1048576ULL;
							chunk &= ~4095ULL;
							if (chunk == 0)
								break;
							long mrc = syscall(__NR_madvise, (void *)cur, (size_t)chunk, advice);
							if (mrc == 0) {
								reclaimed_bytes += chunk;
								processed_bytes += chunk;
								cur += (uintptr_t)chunk;
							} else {
								int me = errno;
								if (me == EINVAL || me == ENOSYS) {
									fatal_err = me;
								}
								break;
							}
						}
					}
				}
				lpos = 0;
				skip_eol = false;
			} else if (!skip_eol) {
				if (lpos + 1 < sizeof(line))
					line[lpos++] = c;
				else
					skip_eol = true;
			}
		}
	}
	(void)syscall(__NR_close, (int)mfd);

	if (fatal_err != 0)
		mg_write_ack(ack_path, "err", op_name, (uint64_t)fatal_err);
	else
		mg_write_ack(ack_path, "ok", op_name, reclaimed_bytes / 1024ULL);

	g_memguard_busy = 0;
	errno = saved_errno;
}

static bool memguard_process_eligible(void)
{
	const char *dis = getenv("LUNET_MEMGUARD_DISABLE");
	if (dis && dis[0] == '1')
		return false;
	const char *force = getenv("LUNET_MEMGUARD_FORCE");
	if (force && force[0] == '1')
		return true;
	const char *base = NULL;
	if (g_self_exe[0]) {
		const char *sl = strrchr(g_self_exe, '/');
		base = (sl && sl[1]) ? sl + 1 : g_self_exe;
	}
	char comm[32] = {0};
	if (!base || !base[0]) {
		long fd = syscall(__NR_openat, AT_FDCWD, "/proc/self/comm", O_RDONLY | O_CLOEXEC, 0);
		if (fd >= 0) {
			long n = syscall(__NR_read, (int)fd, comm, sizeof(comm) - 1);
			(void)syscall(__NR_close, (int)fd);
			if (n > 0) {
				while (n > 0 && (comm[n - 1] == '\n' || comm[n - 1] == '\r'))
					comm[--n] = '\0';
				base = comm;
			}
		}
	}
	if (!base || !base[0])
		return false;
	return (strcmp(base, "steam") == 0 ||
		strcmp(base, "steamwebhelper") == 0 ||
		strncmp(base, "steamweb", 8) == 0);
}

static void install_memguard_handler(void)
{
	if (!memguard_process_eligible())
		return;
	char rt[VFS_PATH_MAX];
	if (!vfs_translate(AT_FDCWD, "/run/lunet", true, rt, sizeof(rt)) || rt[0] != '/')
		return;
	snprintf(g_memguard_runtime, sizeof(g_memguard_runtime), "%s", rt);
	trim_trailing_slashes(g_memguard_runtime);
	struct sigaction sa;
	memset(&sa, 0, sizeof(sa));
	sa.sa_sigaction = lunet_memguard_handler;
	sa.sa_flags = SA_SIGINFO | SA_RESTART;
	sigemptyset(&sa.sa_mask);
	int rc = r_sigaction ? r_sigaction(LUNET_MEMGUARD_SIGNAL, &sa, NULL)
			     : sigaction(LUNET_MEMGUARD_SIGNAL, &sa, NULL);
	if (rc == 0) {
		sigset_t unblock;
		sigemptyset(&unblock);
		sigaddset(&unblock, LUNET_MEMGUARD_SIGNAL);
		if (r_sigprocmask)
			(void)r_sigprocmask(SIG_UNBLOCK, &unblock, NULL);
		else
			(void)sigprocmask(SIG_UNBLOCK, &unblock, NULL);
		g_memguard_armed = true;
	}
}

/* Prevent guest libraries (bash, Wine, glibc, SDL) from masking SIGSYS or resetting it to
 * SIG_DFL/SIG_IGN, because Android untrusted_app seccomp uses SECCOMP_RET_TRAP and the Linux
 * kernel force-kills the process if SIGSYS is blocked when a trapped syscall executes. */
int sigprocmask(int how, const sigset_t *set, sigset_t *oldset)
{
	if (!r_sigprocmask)
		r_sigprocmask = dlsym(RTLD_NEXT, "sigprocmask");
	if (!r_sigprocmask)
		return -1;
	if (set && (how == SIG_BLOCK || how == SIG_SETMASK) &&
	    (sigismember(set, SIGSYS) || (g_memguard_armed && sigismember(set, LUNET_MEMGUARD_SIGNAL)))) {
		sigset_t filtered = *set;
		sigdelset(&filtered, SIGSYS);
		if (g_memguard_armed)
			sigdelset(&filtered, LUNET_MEMGUARD_SIGNAL);
		return r_sigprocmask(how, &filtered, oldset);
	}
	return r_sigprocmask(how, set, oldset);
}

int pthread_sigmask(int how, const sigset_t *set, sigset_t *oldset)
{
	if (!r_pthread_sigmask)
		r_pthread_sigmask = dlsym(RTLD_NEXT, "pthread_sigmask");
	if (!r_pthread_sigmask)
		return sigprocmask(how, set, oldset) == 0 ? 0 : errno;
	if (set && (how == SIG_BLOCK || how == SIG_SETMASK) &&
	    (sigismember(set, SIGSYS) || (g_memguard_armed && sigismember(set, LUNET_MEMGUARD_SIGNAL)))) {
		sigset_t filtered = *set;
		sigdelset(&filtered, SIGSYS);
		if (g_memguard_armed)
			sigdelset(&filtered, LUNET_MEMGUARD_SIGNAL);
		return r_pthread_sigmask(how, &filtered, oldset);
	}
	return r_pthread_sigmask(how, set, oldset);
}

int sigaction(int signum, const struct sigaction *act, struct sigaction *oldact)
{
	if (!r_sigaction)
		r_sigaction = dlsym(RTLD_NEXT, "sigaction");
	if (!r_sigaction)
		return -1;
	/* Never let guest crash reporters (Xwayland OsSigHandler, Steam breakpad, Chromium)
	 * overwrite our Android SECCOMP_RET_TRAP SIGSYS compatibility handler. */
	if (signum == SIGSYS && act &&
	    (act->sa_sigaction != lunet_sigsys_handler)) {
		if (oldact)
			(void)r_sigaction(SIGSYS, NULL, oldact);
		return 0;
	}
	if (g_memguard_armed && signum == LUNET_MEMGUARD_SIGNAL && act &&
	    (act->sa_sigaction != lunet_memguard_handler)) {
		if (oldact)
			(void)r_sigaction(LUNET_MEMGUARD_SIGNAL, NULL, oldact);
		return 0;
	}
	return r_sigaction(signum, act, oldact);
}

typedef void (*sighandler_fn_t)(int);
static sighandler_fn_t (*r_signal)(int, sighandler_fn_t);

sighandler_fn_t signal(int signum, sighandler_fn_t handler)
{
	if (!r_signal)
		r_signal = dlsym(RTLD_NEXT, "signal");
	if (signum == SIGSYS || (g_memguard_armed && signum == LUNET_MEMGUARD_SIGNAL))
		return SIG_DFL;
	return r_signal ? r_signal(signum, handler) : SIG_ERR;
}

sighandler_fn_t bsd_signal(int signum, sighandler_fn_t handler)
{
	return signal(signum, handler);
}

/* ---- Initialization ---- */

static void add_bind(const char *host, const char *guest)
{
	if (g_bind_count >= MAX_BINDS || !host || !guest || host[0] != '/' || guest[0] != '/')
		return;
	struct vfs_bind *b = &g_binds[g_bind_count];
	snprintf(b->host, sizeof(b->host), "%s", host);
	snprintf(b->guest, sizeof(b->guest), "%s", guest);
	b->host_len = trim_trailing_slashes(b->host);
	b->guest_len = trim_trailing_slashes(b->guest);
	b->passthrough = (strcmp(b->host, b->guest) == 0);
	g_bind_count++;
}

static int cmp_binds_desc(const void *a, const void *b)
{
	const struct vfs_bind *ba = (const struct vfs_bind *)a;
	const struct vfs_bind *bb = (const struct vfs_bind *)b;
	if (bb->guest_len != ba->guest_len)
		return (bb->guest_len > ba->guest_len) ? 1 : -1;
	return strcmp(ba->guest, bb->guest);
}

static int raw_faccessat(int dirfd, const char *path, int mode);

static void vfs_init_once(void)
{
	r_open         = dlsym(RTLD_NEXT, "open");
	r_open64       = dlsym(RTLD_NEXT, "open64");
	r_openat       = dlsym(RTLD_NEXT, "openat");
	r_openat64     = dlsym(RTLD_NEXT, "openat64");
	r_flock        = dlsym(RTLD_NEXT, "flock");
	r_fopen        = dlsym(RTLD_NEXT, "fopen");
	r_fopen64      = dlsym(RTLD_NEXT, "fopen64");
	r_freopen      = dlsym(RTLD_NEXT, "freopen");
	r_freopen64    = dlsym(RTLD_NEXT, "freopen64");
	r_stat         = dlsym(RTLD_NEXT, "stat");
	r_lstat        = dlsym(RTLD_NEXT, "lstat");
	r_fstatat      = dlsym(RTLD_NEXT, "fstatat");
	r_stat64       = dlsym(RTLD_NEXT, "stat64");
	r_lstat64      = dlsym(RTLD_NEXT, "lstat64");
	r_fstatat64    = dlsym(RTLD_NEXT, "fstatat64");
	r_statx        = dlsym(RTLD_NEXT, "statx");
	r_access       = dlsym(RTLD_NEXT, "access");
	r_faccessat    = dlsym(RTLD_NEXT, "faccessat");
	r_readlink     = dlsym(RTLD_NEXT, "readlink");
	r_readlinkat   = dlsym(RTLD_NEXT, "readlinkat");
	r_realpath     = dlsym(RTLD_NEXT, "realpath");
	r_opendir      = dlsym(RTLD_NEXT, "opendir");
	r_scandir      = dlsym(RTLD_NEXT, "scandir");
	r_scandir64    = dlsym(RTLD_NEXT, "scandir64");
	r_scandirat    = dlsym(RTLD_NEXT, "scandirat");
	r_scandirat64  = dlsym(RTLD_NEXT, "scandirat64");
	r_mkdir        = dlsym(RTLD_NEXT, "mkdir");
	r_mkdirat      = dlsym(RTLD_NEXT, "mkdirat");
	r_rmdir        = dlsym(RTLD_NEXT, "rmdir");
	r_unlink       = dlsym(RTLD_NEXT, "unlink");
	r_unlinkat     = dlsym(RTLD_NEXT, "unlinkat");
	r_rename       = dlsym(RTLD_NEXT, "rename");
	r_renameat     = dlsym(RTLD_NEXT, "renameat");
	r_renameat2    = dlsym(RTLD_NEXT, "renameat2");
	r_link         = dlsym(RTLD_NEXT, "link");
	r_linkat       = dlsym(RTLD_NEXT, "linkat");
	r_symlink      = dlsym(RTLD_NEXT, "symlink");
	r_symlinkat    = dlsym(RTLD_NEXT, "symlinkat");
	r_chmod        = dlsym(RTLD_NEXT, "chmod");
	r_fchmodat     = dlsym(RTLD_NEXT, "fchmodat");
	r_chown        = dlsym(RTLD_NEXT, "chown");
	r_lchown       = dlsym(RTLD_NEXT, "lchown");
	r_fchownat     = dlsym(RTLD_NEXT, "fchownat");
	r_utimensat    = dlsym(RTLD_NEXT, "utimensat");
	r_utime        = dlsym(RTLD_NEXT, "utime");
	r_utimes       = dlsym(RTLD_NEXT, "utimes");
	r_lutimes      = dlsym(RTLD_NEXT, "lutimes");
	r_mkfifo       = dlsym(RTLD_NEXT, "mkfifo");
	r_mkfifoat     = dlsym(RTLD_NEXT, "mkfifoat");
	r_mknod        = dlsym(RTLD_NEXT, "mknod");
	r_mknodat      = dlsym(RTLD_NEXT, "mknodat");
	r_xmknod       = dlsym(RTLD_NEXT, "__xmknod");
	r_xmknodat     = dlsym(RTLD_NEXT, "__xmknodat");
	r_inotify_add_watch = dlsym(RTLD_NEXT, "inotify_add_watch");
	r_truncate     = dlsym(RTLD_NEXT, "truncate");
	r_truncate64   = dlsym(RTLD_NEXT, "truncate64");
	r_chdir        = dlsym(RTLD_NEXT, "chdir");
	r_getcwd       = dlsym(RTLD_NEXT, "getcwd");
	r_statfs       = dlsym(RTLD_NEXT, "statfs");
	r_statfs64     = dlsym(RTLD_NEXT, "statfs64");
	r_statvfs      = dlsym(RTLD_NEXT, "statvfs");
	r_statvfs64    = dlsym(RTLD_NEXT, "statvfs64");
	r_connect      = dlsym(RTLD_NEXT, "connect");
	r_bind         = dlsym(RTLD_NEXT, "bind");
	r_accept4      = dlsym(RTLD_NEXT, "accept4");
	r_getsockname  = dlsym(RTLD_NEXT, "getsockname");
	r_getpeername  = dlsym(RTLD_NEXT, "getpeername");
	r_sendto       = dlsym(RTLD_NEXT, "sendto");
	r_recvfrom     = dlsym(RTLD_NEXT, "recvfrom");
	r_sendmsg      = dlsym(RTLD_NEXT, "sendmsg");
	r_recvmsg      = dlsym(RTLD_NEXT, "recvmsg");
	r_getpwuid     = dlsym(RTLD_NEXT, "getpwuid");
	r_getpwuid_r   = dlsym(RTLD_NEXT, "getpwuid_r");
	r_getpwnam     = dlsym(RTLD_NEXT, "getpwnam");
	r_getpwnam_r   = dlsym(RTLD_NEXT, "getpwnam_r");
	r_getgrgid     = dlsym(RTLD_NEXT, "getgrgid");
	r_getgrgid_r   = dlsym(RTLD_NEXT, "getgrgid_r");
	r_getgrnam     = dlsym(RTLD_NEXT, "getgrnam");
	r_getgrnam_r   = dlsym(RTLD_NEXT, "getgrnam_r");
	r_execve       = dlsym(RTLD_NEXT, "execve");
	r_execveat     = dlsym(RTLD_NEXT, "execveat");
	r_posix_spawn  = dlsym(RTLD_NEXT, "posix_spawn");
	r_posix_spawnp = dlsym(RTLD_NEXT, "posix_spawnp");
	r_mkdtemp      = dlsym(RTLD_NEXT, "mkdtemp");
	r_mkstemp      = dlsym(RTLD_NEXT, "mkstemp");
	r_mkostemps    = dlsym(RTLD_NEXT, "mkostemps");
	r_system       = dlsym(RTLD_NEXT, "system");
	r_popen        = dlsym(RTLD_NEXT, "popen");
	r_pclose       = dlsym(RTLD_NEXT, "pclose");
	r_dlopen       = dlsym(RTLD_NEXT, "dlopen");
	r_dlmopen      = dlsym(RTLD_NEXT, "dlmopen");
	r_sigprocmask  = dlsym(RTLD_NEXT, "sigprocmask");
	r_pthread_sigmask = dlsym(RTLD_NEXT, "pthread_sigmask");
	r_sigaction    = dlsym(RTLD_NEXT, "sigaction");
	r_sysconf      = dlsym(RTLD_NEXT, "sysconf");
	r_sched_setaffinity = dlsym(RTLD_NEXT, "sched_setaffinity");

	/* Enforce Prime+Big CPU affinity when requested (e.g. LUNET_VFS_CPU_MASK=0xf0). */
	const char *cpu_mask_env = getenv("LUNET_VFS_CPU_MASK");
	if (cpu_mask_env && cpu_mask_env[0]) {
		const char *p = cpu_mask_env;
		while (*p == ' ' || *p == '\t')
			p++;
		if (p[0] == '0' && (p[1] == 'x' || p[1] == 'X'))
			p += 2;
		char *end = NULL;
		unsigned long long bits = strtoull(p, &end, 16);
		if (end && end != p && bits != 0ull) {
			cpu_set_t mask;
			CPU_ZERO(&mask);
			for (int cpu = 0; cpu < 64 && cpu < CPU_SETSIZE; cpu++) {
				if (bits & (1ull << cpu))
					CPU_SET(cpu, &mask);
			}
			int cnt = CPU_COUNT(&mask);
			if (cnt > 0) {
				int rc = r_sched_setaffinity
					? r_sched_setaffinity(0, sizeof(mask), &mask)
					: (int)syscall(__NR_sched_setaffinity, 0, sizeof(mask), &mask);
				if (rc == 0) {
					g_cpu_mask = mask;
					g_cpu_mask_count = cnt;
					g_has_cpu_mask = true;
					snprintf(g_cpu_mask_env, sizeof(g_cpu_mask_env), "%s", cpu_mask_env);
					if (cnt > 1)
						snprintf(g_virtual_cpu_online, sizeof(g_virtual_cpu_online),
							 "0-%d\n", cnt - 1);
					else
						snprintf(g_virtual_cpu_online, sizeof(g_virtual_cpu_online),
							 "0\n");
					const char *vc = getenv("LUNET_VFS_VIRTUAL_CPU_COUNT");
					if (vc && vc[0] == '0')
						g_virtual_cpu_count = false;
				}
			}
		}
	}

	const char *log_env = getenv("LUNET_VFS_LOG");
	g_vfs_log = (log_env && log_env[0] == '1');

	const char *dis = getenv("LUNET_VFS_DISABLE");
	if (dis && dis[0] == '1')
		return;

	const char *rootfs = getenv("LUNET_VFS_ROOTFS");
	if (!rootfs || rootfs[0] != '/')
		return;

	snprintf(g_rootfs, sizeof(g_rootfs), "%s", rootfs);
	g_rootfs_len = trim_trailing_slashes(g_rootfs);

	/* Default kernel virtual filesystem passthroughs (overridable by more specific binds). */
	add_bind("/dev", "/dev");
	add_bind("/proc", "/proc");
	add_bind("/sys", "/sys");

	/* Parse LUNET_VFS_BINDS: semicolon- or newline-separated "host=guest" entries. */
	const char *binds = getenv("LUNET_VFS_BINDS");
	if (binds && binds[0]) {
		g_orig_binds = strdup(binds);
		const char *p = binds;
		while (*p) {
			while (*p == ';' || *p == '\n')
				p++;
			if (!*p)
				break;
			const char *end = p;
			while (*end && *end != ';' && *end != '\n')
				end++;
			const char *eq = NULL;
			/* Match the rightmost "=/" separator so Android 11+ /data/app/~~<b64>==/
			 * host paths containing '=' padding split cleanly into host and guest. */
			for (const char *s = end; s > p; s--) {
				if (s[-1] == '=' && s < end && s[0] == '/') {
					eq = s - 1;
					break;
				}
			}
			if (eq && eq > p && eq + 1 < end) {
				char h[VFS_PATH_MAX], g[VFS_PATH_MAX];
				size_t hl = (size_t)(eq - p);
				size_t gl = (size_t)(end - (eq + 1));
				if (hl < sizeof(h) && gl < sizeof(g)) {
					memcpy(h, p, hl);
					h[hl] = '\0';
					memcpy(g, eq + 1, gl);
					g[gl] = '\0';
					add_bind(h, g);
				}
			}
			p = end;
		}
	}

	if (g_bind_count > 1)
		qsort(g_binds, (size_t)g_bind_count, sizeof(g_binds[0]), cmp_binds_desc);

	const char *ldso = getenv("LUNET_VFS_LDSO");
	if (ldso && ldso[0] == '/') {
		snprintf(g_ldso, sizeof(g_ldso), "%s", ldso);
	} else {
		snprintf(g_ldso, sizeof(g_ldso), "%s/lib/ld-linux-aarch64.so.1", g_rootfs);
		if (raw_faccessat(AT_FDCWD, g_ldso, R_OK) != 0)
			snprintf(g_ldso, sizeof(g_ldso), "%s/usr/lib/aarch64-linux-gnu/ld-linux-aarch64.so.1", g_rootfs);
	}

	const char *exec_helper = getenv("LUNET_VFS_EXEC_HELPER");
	if (exec_helper && exec_helper[0] == '/')
		snprintf(g_exec_helper, sizeof(g_exec_helper), "%s", exec_helper);

	const char *self_exe = getenv("LUNET_VFS_SELF_EXE");
	if (self_exe && self_exe[0] == '/') {
		snprintf(g_self_exe, sizeof(g_self_exe), "%s", self_exe);
		const char *base = strrchr(g_self_exe, '/');
		base = (base && base[1]) ? base + 1 : g_self_exe;
		char comm[16];
		snprintf(comm, sizeof(comm), "%.15s", base);
		(void)prctl(PR_SET_NAME, (unsigned long)comm, 0UL, 0UL, 0UL);
	}

	const char *orig_preload = getenv("LD_PRELOAD");
	if (orig_preload && orig_preload[0])
		g_orig_preload = strdup(orig_preload);

	Dl_info dli;
	if (dladdr((void *)vfs_init_once, &dli) && dli.dli_fname && dli.dli_fname[0] == '/')
		snprintf(g_vfs_so, sizeof(g_vfs_so), "%s", dli.dli_fname);

	install_sigsys_handler();
	const char *stats = getenv("LUNET_VFS_STATS");
	g_count_lookups = stats && !strcmp(stats, "1");
	if (g_count_lookups)
		(void)pthread_atfork(NULL, NULL, reset_child_counts);
	g_vfs_active = true;
	install_memguard_handler();
	if (!g_vfs_log) {
		char vlog[VFS_PATH_MAX];
		if (vfs_translate(AT_FDCWD, "/run/lunet/vfs-log", true, vlog, sizeof(vlog)) &&
		    raw_faccessat(AT_FDCWD, vlog, F_OK) == 0) {
			g_vfs_log = true;
			(void)vfs_translate(AT_FDCWD, "/run/lunet/vfs.trace", false,
					    g_vfs_trace_path, sizeof(g_vfs_trace_path));
		}
	}
	vfs_log("active rootfs=%s binds=%d ldso=%s helper=%s self_exe=%s sigall_patched=%d addr=%#lx",
		g_rootfs, g_bind_count, g_ldso, g_exec_helper, g_self_exe,
		g_sigall_patched ? 1 : 0, (unsigned long)g_sigall_addr);
}

/* Apply compatibility defaults to the actual Proton child, never the parent
 * Steam client (which can launch several different titles in one session). */
static void configure_proton_child(void)
{
	const char *id = getenv("SteamAppId");
	const char *arm = getenv("PROTON_USE_ARM64");
	if (!id || !arm || strcmp(arm, "1"))
		return;

	/* ThumbPlayer shares video frames via D3D11 keyed mutexes. The first
	 * game plays video on startup, the sequel after login. */
	bool first_game = !strcmp(id, "3478050");
	if (!first_game && strcmp(id, "4148240"))
		return;
	setenv("LUNET_DXVK_HOST_TIMELINES", "1", 0);
	if (!first_game)
		return;

	/* The game reserves 256 GiB of contiguous VA after playing its intro.
	 * Keep Wine's worker count low enough on 39-bit Android. Preserve the
	 * first two host CPUs selected by Lunet, and any explicit user choice. */
	const char *automatic = getenv("LUNET_WINE_AUTO_TOPOLOGY");
	const char *current = getenv("WINE_CPU_TOPOLOGY");
	unsigned count, first, second;
	if (automatic && current && !strcmp(automatic, current) &&
	    sscanf(current, "%u:%u,%u", &count, &first, &second) == 3 && count > 2) {
		char value[32];
		snprintf(value, sizeof(value), "2:%u,%u", first, second);
		setenv("WINE_CPU_TOPOLOGY", value, 1);
	}
}

__attribute__((constructor))
static void lunet_vfs_ctor(void)
{
	pthread_once(&g_init_once, vfs_init_once);
	if (g_vfs_active)
		configure_proton_child();
}

static inline void ensure_init(void)
{
	pthread_once(&g_init_once, vfs_init_once);
}

/* ---- Child execution helpers (ELF / shebang via guest ld.so) ---- */

/* Read PT_INTERP string from an ELF64 executable (returns true if PT_INTERP found). */
static bool elf_read_pt_interp(const char *host_path, char *out, size_t out_sz)
{
	if (out_sz > 0)
		out[0] = '\0';
	int fd = r_openat(AT_FDCWD, host_path, O_RDONLY | O_CLOEXEC, 0);
	if (fd < 0)
		return false;
	Elf64_Ehdr eh;
	bool has_interp = false;
	if (read(fd, &eh, sizeof(eh)) == (ssize_t)sizeof(eh) &&
	    memcmp(eh.e_ident, ELFMAG, SELFMAG) == 0 &&
	    eh.e_ident[EI_CLASS] == ELFCLASS64 &&
	    eh.e_phnum > 0 && eh.e_phnum <= 64 &&
	    eh.e_phentsize == sizeof(Elf64_Phdr)) {
		for (uint16_t i = 0; i < eh.e_phnum; i++) {
			Elf64_Phdr ph;
			if (pread(fd, &ph, sizeof(ph), (off_t)(eh.e_phoff + i * sizeof(ph))) !=
			    (ssize_t)sizeof(ph))
				break;
			if (ph.p_type == PT_INTERP && ph.p_filesz > 0 && ph.p_filesz < out_sz) {
				ssize_t n = pread(fd, out, ph.p_filesz, (off_t)ph.p_offset);
				if (n > 0) {
					out[n < (ssize_t)out_sz ? n : (ssize_t)(out_sz - 1)] = '\0';
					has_interp = true;
				}
				break;
			}
		}
	}
	close(fd);
	return has_interp;
}

/* Return true if host_path is a static AArch64 ELF64 executable (ET_EXEC or ET_DYN without PT_INTERP). */
static bool elf_is_aarch64_static(const char *host_path)
{
	int fd = r_openat(AT_FDCWD, host_path, O_RDONLY | O_CLOEXEC, 0);
	if (fd < 0)
		return false;
	Elf64_Ehdr eh;
	bool is_static = false;
	if (read(fd, &eh, sizeof(eh)) == (ssize_t)sizeof(eh) &&
	    memcmp(eh.e_ident, ELFMAG, SELFMAG) == 0 &&
	    eh.e_ident[EI_CLASS] == ELFCLASS64 &&
	    eh.e_machine == EM_AARCH64 &&
	    (eh.e_type == ET_EXEC || eh.e_type == ET_DYN) &&
	    eh.e_entry != 0 &&
	    eh.e_phnum > 0 && eh.e_phnum <= 64 &&
	    eh.e_phentsize == sizeof(Elf64_Phdr)) {
		bool has_load = false;
		bool has_interp = false;
		for (uint16_t i = 0; i < eh.e_phnum; i++) {
			Elf64_Phdr ph;
			if (pread(fd, &ph, sizeof(ph), (off_t)(eh.e_phoff + i * sizeof(ph))) !=
			    (ssize_t)sizeof(ph)) {
				has_load = false;
				break;
			}
			if (ph.p_type == PT_INTERP) {
				has_interp = true;
				break;
			}
			if (ph.p_type == PT_LOAD)
				has_load = true;
		}
		is_static = has_load && !has_interp;
	}
	close(fd);
	return is_static;
}

static char *build_preload_env_entry(const char *val)
{
	char rebuilt[VFS_PATH_MAX * 2];
	size_t pos = 0;
	rebuilt[0] = '\0';
	bool has_vfs = false;
	const char *p = val ? val : "";
	while (*p) {
		while (*p == ':' || *p == ' ')
			p++;
		if (!*p)
			break;
		const char *end = p;
		while (*end && *end != ':' && *end != ' ')
			end++;
		size_t len = (size_t)(end - p);
		if (len > 0 && len < VFS_PATH_MAX) {
			char seg[VFS_PATH_MAX], host_seg[VFS_PATH_MAX];
			memcpy(seg, p, len);
			seg[len] = '\0';
			if (strstr(seg, "liblunet-vfs.so") != NULL ||
			    (g_vfs_so[0] && strcmp(seg, g_vfs_so) == 0))
				has_vfs = true;
			const char *use = seg;
			if (seg[0] == '/' && raw_faccessat(AT_FDCWD, seg, R_OK) != 0 &&
			    vfs_translate(AT_FDCWD, seg, true, host_seg, sizeof(host_seg)))
				use = host_seg;
			/* Skip exact duplicates (e.g. wrapper scripts prepending liblunet-ntsync.so). */
			bool dup = false;
			size_t ulen = strlen(use);
			const char *scan = rebuilt;
			while (*scan) {
				const char *c = strchr(scan, ':');
				size_t slen = c ? (size_t)(c - scan) : strlen(scan);
				if (slen == ulen && memcmp(scan, use, ulen) == 0) {
					dup = true;
					break;
				}
				if (!c)
					break;
				scan = c + 1;
			}
			if (!dup) {
				int w = snprintf(rebuilt + pos, sizeof(rebuilt) - pos, "%s%s", pos ? ":" : "", use);
				if (w > 0 && pos + (size_t)w < sizeof(rebuilt))
					pos += (size_t)w;
			}
		}
		p = end;
	}
	size_t need = 11 + (has_vfs ? 0 : strlen(g_vfs_so) + 1) + pos + 1;
	char *full = malloc(need);
	if (!full)
		return NULL;
	/* Always append g_vfs_so at the END when absent so virtual-device shims (evdev/ntsync)
	 * remain ahead of VFS and still intercept guest paths like /dev/input/event64. */
	if (!has_vfs && g_vfs_so[0])
		snprintf(full, need, "LD_PRELOAD=%s%s%s", rebuilt, pos ? ":" : "", g_vfs_so);
	else
		snprintf(full, need, "LD_PRELOAD=%s", rebuilt);
	return full;
}

static void append_env_kv(char **out, int *k, const char *key, const char *val)
{
	if (!val || !val[0])
		return;
	size_t kl = strlen(key);
	size_t vl = strlen(val);
	char *entry = malloc(kl + 1 + vl + 1);
	if (!entry)
		return;
	memcpy(entry, key, kl);
	entry[kl] = '=';
	memcpy(entry + kl + 1, val, vl + 1);
	out[(*k)++] = entry;
}

/* Clone envp while preserving VFS configuration, injecting LUNET_VFS_SELF_EXE, and
 * translating (or stripping for bionic/static) LD_PRELOAD. */
static char **build_child_envp(char *const envp[], const char *guest_exe, bool strip_glibc_preload)
{
	int count = 0;
	while (envp && envp[count])
		count++;
	char **out = calloc((size_t)count + 12, sizeof(char *));
	if (!out)
		return NULL;
	int k = 0;
	bool saw_preload = false;
	bool saw_rootfs = false;
	bool saw_binds = false;
	bool saw_ldso = false;
	bool saw_exec_helper = false;
	bool saw_cpu_mask = false;

	for (int i = 0; i < count; i++) {
		if (strncmp(envp[i], "LUNET_VFS_SELF_EXE=", 19) == 0)
			continue;
		if (strncmp(envp[i], "LUNET_VFS_ROOTFS=", 17) == 0)
			saw_rootfs = true;
		else if (strncmp(envp[i], "LUNET_VFS_BINDS=", 16) == 0)
			saw_binds = true;
		else if (strncmp(envp[i], "LUNET_VFS_LDSO=", 15) == 0)
			saw_ldso = true;
		else if (strncmp(envp[i], "LUNET_VFS_EXEC_HELPER=", 22) == 0)
			saw_exec_helper = true;
		else if (strncmp(envp[i], "LUNET_VFS_CPU_MASK=", 19) == 0)
			saw_cpu_mask = true;
		if (strncmp(envp[i], "LD_PRELOAD=", 11) == 0) {
			saw_preload = true;
			if (strip_glibc_preload)
				continue;
			char *entry = build_preload_env_entry(envp[i] + 11);
			if (entry)
				out[k++] = entry;
			continue;
		}
		char *dup = strdup(envp[i]);
		if (dup)
			out[k++] = dup;
	}
	if (!saw_preload && !strip_glibc_preload) {
		const char *parent_preload = getenv("LD_PRELOAD");
		if (!parent_preload || !parent_preload[0])
			parent_preload = g_orig_preload;
		if (parent_preload && parent_preload[0]) {
			char *entry = build_preload_env_entry(parent_preload);
			if (entry)
				out[k++] = entry;
		} else if (g_vfs_so[0]) {
			append_env_kv(out, &k, "LD_PRELOAD", g_vfs_so);
		}
	}
	if (!saw_rootfs) {
		const char *v = getenv("LUNET_VFS_ROOTFS");
		if (!v || !v[0])
			v = g_rootfs;
		append_env_kv(out, &k, "LUNET_VFS_ROOTFS", v);
	}
	if (!saw_binds) {
		const char *v = getenv("LUNET_VFS_BINDS");
		if (!v || !v[0])
			v = g_orig_binds;
		append_env_kv(out, &k, "LUNET_VFS_BINDS", v);
	}
	if (!saw_ldso) {
		const char *v = getenv("LUNET_VFS_LDSO");
		if (!v || !v[0])
			v = g_ldso;
		append_env_kv(out, &k, "LUNET_VFS_LDSO", v);
	}
	if (!saw_exec_helper) {
		const char *v = getenv("LUNET_VFS_EXEC_HELPER");
		if (!v || !v[0])
			v = g_exec_helper;
		append_env_kv(out, &k, "LUNET_VFS_EXEC_HELPER", v);
	}
	if (!saw_cpu_mask && g_has_cpu_mask && g_cpu_mask_env[0]) {
		const char *v = getenv("LUNET_VFS_CPU_MASK");
		if (!v || !v[0])
			v = g_cpu_mask_env;
		append_env_kv(out, &k, "LUNET_VFS_CPU_MASK", v);
	}
	if (!strip_glibc_preload && guest_exe && guest_exe[0] == '/')
		append_env_kv(out, &k, "LUNET_VFS_SELF_EXE", guest_exe);
	out[k] = NULL;
	return out;
}

static void free_child_envp(char **envp)
{
	if (!envp)
		return;
	for (int i = 0; envp[i]; i++)
		free(envp[i]);
	free(envp);
}

static bool parse_shebang(const char *host_path, char *interp, size_t interp_sz,
			  char *optarg, size_t optarg_sz)
{
	int fd = r_openat(AT_FDCWD, host_path, O_RDONLY | O_CLOEXEC, 0);
	if (fd < 0)
		return false;
	char line[256];
	ssize_t n = read(fd, line, sizeof(line) - 1);
	close(fd);
	if (n < 3 || line[0] != '#' || line[1] != '!')
		return false;
	line[n] = '\0';
	char *nl = strchr(line, '\n');
	if (nl)
		*nl = '\0';
	char *p = line + 2;
	while (*p == ' ' || *p == '\t')
		p++;
	if (!*p)
		return false;
	char *i_start = p;
	while (*p && *p != ' ' && *p != '\t' && *p != '\r')
		p++;
	size_t ilen = (size_t)(p - i_start);
	if (ilen == 0 || ilen >= interp_sz)
		return false;
	memcpy(interp, i_start, ilen);
	interp[ilen] = '\0';

	optarg[0] = '\0';
	while (*p == ' ' || *p == '\t')
		p++;
	if (*p && *p != '\r') {
		char *a_end = p + strlen(p);
		while (a_end > p && (a_end[-1] == ' ' || a_end[-1] == '\t' || a_end[-1] == '\r'))
			a_end--;
		size_t alen = (size_t)(a_end - p);
		if (alen > 0 && alen < optarg_sz) {
			memcpy(optarg, p, alen);
			optarg[alen] = '\0';
		}
	}
	return true;
}

/* Build host-translated library path for guest ld.so. */
static void build_ld_library_path(char *const envp[], char *out, size_t out_sz)
{
	const char *guest_ldp = NULL;
	if (envp) {
		for (int i = 0; envp[i]; i++) {
			if (strncmp(envp[i], "LD_LIBRARY_PATH=", 16) == 0) {
				guest_ldp = envp[i] + 16;
				break;
			}
		}
	}
	size_t pos = 0;
	out[0] = '\0';
	if (guest_ldp && guest_ldp[0]) {
		const char *p = guest_ldp;
		while (*p) {
			const char *colon = strchr(p, ':');
			size_t len = colon ? (size_t)(colon - p) : strlen(p);
			if (len > 0 && len < VFS_PATH_MAX) {
				char seg[VFS_PATH_MAX], host_seg[VFS_PATH_MAX];
				memcpy(seg, p, len);
				seg[len] = '\0';
				const char *use = seg;
				if (seg[0] == '/' && vfs_translate(AT_FDCWD, seg, true, host_seg, sizeof(host_seg)))
					use = host_seg;
				int w = snprintf(out + pos, out_sz - pos, "%s%s", pos ? ":" : "", use);
				if (w > 0 && pos + (size_t)w < out_sz)
					pos += (size_t)w;
			}
			if (!colon)
				break;
			p = colon + 1;
		}
	}
	static const char *const default_dirs[] = {
		"/usr/lib/aarch64-linux-gnu",
		"/lib/aarch64-linux-gnu",
		"/usr/lib",
		"/lib",
		"/usr/lib/pulseaudio",
		"/usr/lib/aarch64-linux-gnu/pulseaudio",
		"/usr/lib/pipewire-0.3",
		"/usr/lib/wireplumber-0.5",
	};
	for (size_t i = 0; i < sizeof(default_dirs) / sizeof(default_dirs[0]); i++) {
		char h[VFS_PATH_MAX];
		if (guest_to_host_direct(default_dirs[i], h, sizeof(h)) &&
		    raw_faccessat(AT_FDCWD, h, F_OK) == 0) {
			int w = snprintf(out + pos, out_sz - pos, "%s%s", pos ? ":" : "", h);
			if (w > 0 && pos + (size_t)w < out_sz)
				pos += (size_t)w;
		}
	}
}

/* Raw Linux syscalls that bypass glibc 2.33+/2.39+ faccessat2 (439) and fchmodat2 (452),
 * which Android 14 untrusted_app seccomp kills with uncatchable SECCOMP_RET_KILL_PROCESS. */
static int raw_faccessat(int dirfd, const char *path, int mode)
{
#ifdef __NR_faccessat
	return (int)syscall(__NR_faccessat, dirfd, path, mode);
#else
	return r_access ? r_access(path, mode) : -1;
#endif
}

static int raw_fchmodat(int dirfd, const char *path, mode_t mode)
{
#ifdef __NR_fchmodat
	return (int)syscall(__NR_fchmodat, dirfd, path, mode);
#else
	return r_chmod ? r_chmod(path, mode) : -1;
#endif
}

static bool ldso_launchable(void)
{
	if (!g_ldso[0])
		return false;
	if (g_exec_helper[0])
		return raw_faccessat(AT_FDCWD, g_exec_helper, X_OK) == 0 &&
		       raw_faccessat(AT_FDCWD, g_ldso, R_OK) == 0;
	return raw_faccessat(AT_FDCWD, g_ldso, X_OK) == 0;
}

/* Android 10+ (targetSdk >= 29) SELinux denies faccessat(X_OK) on app_data_file even when the
 * mode bits are 0755 and liblunet-native-exec.so can launch the file via ld.so. Emulate X_OK
 * from stat mode bits when raw faccessat fails with EACCES on a translated guest path. Also
 * never call glibc's faccessat() because it emits seccomp-killed __NR_faccessat2 (439). */
static int vfs_access_host(int dirfd, const char *host, int mode, int flags)
{
	vfs_log("vfs_access_host dirfd=%d host=%s mode=%d flags=%d", dirfd, host ? host : "(null)", mode, flags);
	if (flags & AT_SYMLINK_NOFOLLOW) {
		struct stat st;
		if (r_fstatat(dirfd, host, &st, AT_SYMLINK_NOFOLLOW) != 0)
			return -1;
		if (mode == F_OK)
			return 0;
		if (S_ISLNK(st.st_mode))
			return 0;
	}
	int rc = raw_faccessat(dirfd, host, mode);
	if (rc == 0 || errno != EACCES || !(mode & X_OK) || !g_exec_helper[0])
		return rc;
	struct stat st;
	int st_rc = r_fstatat(dirfd, host, &st, (flags & AT_SYMLINK_NOFOLLOW) ? AT_SYMLINK_NOFOLLOW : 0);
	if (st_rc != 0)
		return rc;
	if (!S_ISDIR(st.st_mode) && (st.st_mode & 0111) == 0) {
		errno = EACCES;
		return -1;
	}
	int rest = mode & ~X_OK;
	if (rest == 0)
		return 0;
	return raw_faccessat(dirfd, host, rest);
}

static bool is_wine_preloader_path(const char *path)
{
	if (!path)
		return false;
	const char *base = strrchr(path, '/');
	base = base ? base + 1 : path;
	return strcmp(base, "wine-preloader") == 0 || strcmp(base, "wine64-preloader") == 0;
}

static int exec_via_vfs(const char *orig_path, char *const argv[], char *const envp[])
{
	vfs_log("exec_via_vfs orig=%s argv0=%s", orig_path ? orig_path : "(null)", (argv && argv[0]) ? argv[0] : "(null)");
	/* Wine's wine-preloader is a static no-libc binary that issues raw syscalls and
	 * bypasses LD_PRELOAD VFS translation. Returning ENOENT lets Wine's preloader_exec()
	 * fall through to execv(argv[1], argv + 1) on the normal dynamic wine loader. */
	if (is_wine_preloader_path(orig_path)) {
		errno = ENOENT;
		return -1;
	}
	char host_path[VFS_PATH_MAX];
	if (!vfs_translate(AT_FDCWD, orig_path, true, host_path, sizeof(host_path)))
		return r_execve(orig_path, argv, envp);

	/* 1. Handle #! shebang scripts in guest space. */
	char interp[256], optarg[256];
	if (parse_shebang(host_path, interp, sizeof(interp), optarg, sizeof(optarg))) {
		int argc = 0;
		while (argv && argv[argc])
			argc++;
		char **nargv = calloc((size_t)argc + 4, sizeof(char *));
		if (!nargv) {
			errno = ENOMEM;
			return -1;
		}
		int k = 0;
		nargv[k++] = interp;
		if (optarg[0])
			nargv[k++] = optarg;
		nargv[k++] = (char *)orig_path;
		for (int i = 1; i < argc; i++)
			nargv[k++] = argv[i];
		nargv[k] = NULL;
		int rc = exec_via_vfs(interp, nargv, envp);
		int saved = errno;
		free(nargv);
		errno = saved;
		return rc;
	}

	/* 2. Dynamic ELF: handle Android bionic vs guest glibc/musl interpreter cleanly. */
	char pt_interp[256];
	if (elf_read_pt_interp(host_path, pt_interp, sizeof(pt_interp))) {
		if (strncmp(pt_interp, "/system/bin/linker", 18) == 0 ||
		    strncmp(pt_interp, "/apex/", 6) == 0) {
			/* Android bionic binary: strip glibc LD_PRELOAD and exec natively. */
			char **bionic_env = build_child_envp(envp, NULL, true);
			int rc = r_execve(host_path, argv, bionic_env ? bionic_env : envp);
			int saved = errno;
			free_child_envp(bionic_env);
			errno = saved;
			return rc;
		}
		if (ldso_launchable()) {
			char lib_path[VFS_PATH_MAX * 2];
			build_ld_library_path(envp, lib_path, sizeof(lib_path));

			char guest_exe[VFS_PATH_MAX];
			if (!host_to_guest_path(host_path, guest_exe, sizeof(guest_exe)))
				snprintf(guest_exe, sizeof(guest_exe), "%s", orig_path);
			char **cenv = build_child_envp(envp, guest_exe, false);

			int argc = 0;
			while (argv && argv[argc])
				argc++;
			char **nargv = calloc((size_t)argc + 10, sizeof(char *));
			if (!nargv) {
				free_child_envp(cenv);
				errno = ENOMEM;
				return -1;
			}
			int k = 0;
			const char *exec_target = g_exec_helper[0] ? g_exec_helper : g_ldso;
			if (g_exec_helper[0])
				nargv[k++] = g_exec_helper;
			nargv[k++] = g_ldso;
			if (lib_path[0]) {
				nargv[k++] = "--library-path";
				nargv[k++] = lib_path;
			}
			if (argc > 0 && argv[0]) {
				nargv[k++] = "--argv0";
				nargv[k++] = argv[0];
			}
			nargv[k++] = host_path;
			for (int i = 1; i < argc; i++)
				nargv[k++] = argv[i];
			nargv[k] = NULL;

			int rc = r_execve(exec_target, nargv, cenv ? cenv : envp);
			int saved = errno;
			free(nargv);
			free_child_envp(cenv);
			errno = saved;
			return rc;
		}
	} else if (g_exec_helper[0] && strcmp(host_path, g_exec_helper) != 0 &&
		   elf_is_aarch64_static(host_path) &&
		   raw_faccessat(AT_FDCWD, g_exec_helper, X_OK) == 0) {
		char **senv = build_child_envp(envp, NULL, true);
		int argc = 0;
		while (argv && argv[argc])
			argc++;
		char **nargv = calloc((size_t)argc + 5, sizeof(char *));
		if (!nargv) {
			free_child_envp(senv);
			errno = ENOMEM;
			return -1;
		}
		int k = 0;
		nargv[k++] = g_exec_helper;
		nargv[k++] = "--static";
		nargv[k++] = host_path;
		nargv[k++] = (char *)((argc > 0 && argv[0]) ? argv[0] : orig_path);
		for (int i = 1; i < argc; i++)
			nargv[k++] = argv[i];
		nargv[k] = NULL;

		int rc = r_execve(g_exec_helper, nargv, senv ? senv : envp);
		int saved = errno;
		free(nargv);
		free_child_envp(senv);
		errno = saved;
		return rc;
	}

	return r_execve(host_path, argv, envp);
}

/* Search PATH in guest space for a bare command name (for execvp/execvpe/posix_spawnp). */
static bool resolve_in_guest_path(const char *file, char *const envp[], char *out, size_t out_sz)
{
	if (!file || !file[0] || strchr(file, '/') != NULL)
		return false;
	const char *path_env = NULL;
	if (envp) {
		for (int i = 0; envp[i]; i++) {
			if (strncmp(envp[i], "PATH=", 5) == 0) {
				path_env = envp[i] + 5;
				break;
			}
		}
	}
	if (!path_env)
		path_env = getenv("PATH");
	if (!path_env || !path_env[0])
		path_env = "/usr/local/bin:/usr/bin:/bin";

	const char *p = path_env;
	while (*p) {
		const char *colon = strchr(p, ':');
		size_t dlen = colon ? (size_t)(colon - p) : strlen(p);
		char cand[VFS_PATH_MAX], host[VFS_PATH_MAX];
		int n;
		if (dlen == 0)
			n = snprintf(cand, sizeof(cand), "./%s", file);
		else
			n = snprintf(cand, sizeof(cand), "%.*s/%s", (int)dlen, p, file);
		if (n > 0 && (size_t)n < sizeof(cand)) {
			if (vfs_translate(AT_FDCWD, cand, true, host, sizeof(host)) &&
			    vfs_access_host(AT_FDCWD, host, X_OK, 0) == 0) {
				struct stat st;
				if (r_stat && r_stat(host, &st) == 0 && !S_ISDIR(st.st_mode)) {
					snprintf(out, out_sz, "%s", cand);
					return true;
				}
			}
		}
		if (!colon)
			break;
		p = colon + 1;
	}
	return false;
}

/*
 * POSIX-compliant fork()+execve() implementation of posix_spawn for simple launches
 * (file_actions == NULL && attrp == NULL, used by Wine's start_server / wineserver).
 * Why: glibc 2.34+/2.43's internal __spawni() blocks all signals (including SIGSYS) via
 * internal __sigprocmask before calling clone3(435); on Android 14 untrusted_app seccomp
 * (SECCOMP_RET_TRAP), a blocked SIGSYS causes an immediate uncatchable kernel kill (159).
 * fork() uses allowed clone(220) without masking SIGSYS.
 */
static int fork_exec_spawn(pid_t *pid, const char *exec_target,
			   char *const argv[], char *const envp[])
{
	int pfd[2];
	if (pipe2(pfd, O_CLOEXEC) != 0)
		return errno;
	pid_t child = fork();
	if (child < 0) {
		int err = errno;
		close(pfd[0]);
		close(pfd[1]);
		return err;
	}
	if (child == 0) {
		close(pfd[0]);
		r_execve(exec_target, argv, envp);
		int err = errno ? errno : ENOENT;
		(void)syscall(__NR_write, pfd[1], &err, sizeof(err));
		_exit(127);
	}
	close(pfd[1]);
	int child_err = 0;
	ssize_t n;
	do {
		n = read(pfd[0], &child_err, sizeof(child_err));
	} while (n < 0 && errno == EINTR);
	close(pfd[0]);
	if (n == (ssize_t)sizeof(child_err)) {
		while (waitpid(child, NULL, 0) < 0 && errno == EINTR) {}
		return child_err;
	}
	if (pid)
		*pid = child;
	return 0;
}

static int spawn_via_vfs(pid_t *pid, const char *orig_path,
			 const posix_spawn_file_actions_t *file_actions,
			 const posix_spawnattr_t *attrp,
			 char *const argv[], char *const envp[])
{
	vfs_log("spawn_via_vfs orig=%s fa=%p attr=%p", orig_path ? orig_path : "(null)",
		(const void *)file_actions, (const void *)attrp);
	bool use_fork = (file_actions == NULL && attrp == NULL);
	if (is_wine_preloader_path(orig_path))
		return ENOENT;
	char host_path[VFS_PATH_MAX];
	if (!vfs_translate(AT_FDCWD, orig_path, true, host_path, sizeof(host_path))) {
		if (use_fork)
			return fork_exec_spawn(pid, orig_path, argv, envp);
		return r_posix_spawn(pid, orig_path, file_actions, attrp, argv, envp);
	}

	char interp[256], optarg[256];
	if (parse_shebang(host_path, interp, sizeof(interp), optarg, sizeof(optarg))) {
		int argc = 0;
		while (argv && argv[argc])
			argc++;
		char **nargv = calloc((size_t)argc + 4, sizeof(char *));
		if (!nargv)
			return ENOMEM;
		int k = 0;
		nargv[k++] = interp;
		if (optarg[0])
			nargv[k++] = optarg;
		nargv[k++] = (char *)orig_path;
		for (int i = 1; i < argc; i++)
			nargv[k++] = argv[i];
		nargv[k] = NULL;
		int rc = spawn_via_vfs(pid, interp, file_actions, attrp, nargv, envp);
		free(nargv);
		return rc;
	}

	char pt_interp[256];
	if (elf_read_pt_interp(host_path, pt_interp, sizeof(pt_interp))) {
		if (strncmp(pt_interp, "/system/bin/linker", 18) == 0 ||
		    strncmp(pt_interp, "/apex/", 6) == 0) {
			char **bionic_env = build_child_envp(envp, NULL, true);
			int rc = use_fork
				? fork_exec_spawn(pid, host_path, argv, bionic_env ? bionic_env : envp)
				: r_posix_spawn(pid, host_path, file_actions, attrp,
						argv, bionic_env ? bionic_env : envp);
			free_child_envp(bionic_env);
			return rc;
		}
		if (ldso_launchable()) {
			char lib_path[VFS_PATH_MAX * 2];
			build_ld_library_path(envp, lib_path, sizeof(lib_path));
			char guest_exe[VFS_PATH_MAX];
			if (!host_to_guest_path(host_path, guest_exe, sizeof(guest_exe)))
				snprintf(guest_exe, sizeof(guest_exe), "%s", orig_path);
			char **cenv = build_child_envp(envp, guest_exe, false);

			int argc = 0;
			while (argv && argv[argc])
				argc++;
			char **nargv = calloc((size_t)argc + 10, sizeof(char *));
			if (!nargv) {
				free_child_envp(cenv);
				return ENOMEM;
			}
			int k = 0;
			const char *exec_target = g_exec_helper[0] ? g_exec_helper : g_ldso;
			if (g_exec_helper[0])
				nargv[k++] = g_exec_helper;
			nargv[k++] = g_ldso;
			if (lib_path[0]) {
				nargv[k++] = "--library-path";
				nargv[k++] = lib_path;
			}
			if (argc > 0 && argv[0]) {
				nargv[k++] = "--argv0";
				nargv[k++] = argv[0];
			}
			nargv[k++] = host_path;
			for (int i = 1; i < argc; i++)
				nargv[k++] = argv[i];
			nargv[k] = NULL;

			int rc = use_fork
				? fork_exec_spawn(pid, exec_target, nargv, cenv ? cenv : envp)
				: r_posix_spawn(pid, exec_target, file_actions, attrp,
						nargv, cenv ? cenv : envp);
			free(nargv);
			free_child_envp(cenv);
			return rc;
		}
	} else if (g_exec_helper[0] && strcmp(host_path, g_exec_helper) != 0 &&
		   elf_is_aarch64_static(host_path) &&
		   raw_faccessat(AT_FDCWD, g_exec_helper, X_OK) == 0) {
		char **senv = build_child_envp(envp, NULL, true);
		int argc = 0;
		while (argv && argv[argc])
			argc++;
		char **nargv = calloc((size_t)argc + 5, sizeof(char *));
		if (!nargv) {
			free_child_envp(senv);
			return ENOMEM;
		}
		int k = 0;
		nargv[k++] = g_exec_helper;
		nargv[k++] = "--static";
		nargv[k++] = host_path;
		nargv[k++] = (char *)((argc > 0 && argv[0]) ? argv[0] : orig_path);
		for (int i = 1; i < argc; i++)
			nargv[k++] = argv[i];
		nargv[k] = NULL;

		int rc = use_fork
			? fork_exec_spawn(pid, g_exec_helper, nargv, senv ? senv : envp)
			: r_posix_spawn(pid, g_exec_helper, file_actions, attrp,
					nargv, senv ? senv : envp);
		free(nargv);
		free_child_envp(senv);
		return rc;
	}

	if (use_fork)
		return fork_exec_spawn(pid, host_path, argv, envp);
	return r_posix_spawn(pid, host_path, file_actions, attrp, argv, envp);
}

/* ---- Interposed POSIX / glibc wrappers ---- */

/* When LUNET_VFS_CPU_MASK pins Wine/games to performance cores on big.LITTLE SoCs, report the
 * pinned performance core count via sysconf and /sys/devices/system/cpu/{online,present} so
 * Wine 11.x ntdll / Unity / Unreal do not oversubscribe 30+ threads across LITTLE cores. */
static int maybe_open_virtual_cpu_file(const char *path, int flags)
{
	if (!g_has_cpu_mask || !g_virtual_cpu_count || !path)
		return -1;
	if ((flags & O_ACCMODE) != O_RDONLY)
		return -1;
	if (path[0] != '/' || path[1] != 's')
		return -1;
	if (strcmp(path, "/sys/devices/system/cpu/online") != 0 &&
	    strcmp(path, "/sys/devices/system/cpu/present") != 0)
		return -1;
#ifdef __NR_memfd_create
	unsigned int mflags = (flags & O_CLOEXEC) ? 1u /* MFD_CLOEXEC */ : 0u;
	int fd = (int)syscall(__NR_memfd_create, "lunet-cpu-online", mflags);
	if (fd < 0)
		return -1;
	size_t len = strlen(g_virtual_cpu_online);
	ssize_t wr = write(fd, g_virtual_cpu_online, len);
	if (wr != (ssize_t)len || lseek(fd, 0, SEEK_SET) != 0) {
		close(fd);
		return -1;
	}
	return fd;
#else
	return -1;
#endif
}

long sysconf(int name)
{
	if (name == _SC_NPROCESSORS_ONLN || name == _SC_NPROCESSORS_CONF) {
		ensure_init();
		if (g_has_cpu_mask && g_virtual_cpu_count && g_cpu_mask_count > 0)
			return (long)g_cpu_mask_count;
	}
	if (!r_sysconf)
		r_sysconf = dlsym(RTLD_NEXT, "sysconf");
	return r_sysconf ? r_sysconf(name) : -1;
}

int sched_setaffinity(pid_t pid, size_t cpusetsize, const cpu_set_t *mask)
{
	ensure_init();
	if (!r_sched_setaffinity)
		r_sched_setaffinity = dlsym(RTLD_NEXT, "sched_setaffinity");
	if (g_has_cpu_mask && mask && cpusetsize >= sizeof(cpu_set_t)) {
		cpu_set_t clamped;
		CPU_ZERO(&clamped);
		CPU_AND(&clamped, mask, &g_cpu_mask);
		const cpu_set_t *use = (CPU_COUNT(&clamped) > 0) ? &clamped : &g_cpu_mask;
		return r_sched_setaffinity
			? r_sched_setaffinity(pid, sizeof(*use), use)
			: (int)syscall(__NR_sched_setaffinity, pid, sizeof(*use), use);
	}
	return r_sched_setaffinity
		? r_sched_setaffinity(pid, cpusetsize, mask)
		: (int)syscall(__NR_sched_setaffinity, pid, cpusetsize, mask);
}

int open(const char *path, int flags, ...)
{
	ensure_init();
	mode_t mode = 0;
	if (flags & (O_CREAT | O_TMPFILE)) {
		va_list ap;
		va_start(ap, flags);
		mode = (mode_t)va_arg(ap, int);
		va_end(ap);
	}
	int vfd = maybe_open_virtual_cpu_file(path, flags);
	if (vfd >= 0)
		return vfd;
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, !(flags & O_NOFOLLOW), host, sizeof(host)))
		return r_open(host, flags, mode);
	return r_open(path, flags, mode);
}

int open64(const char *path, int flags, ...)
{
	ensure_init();
	mode_t mode = 0;
	if (flags & (O_CREAT | O_TMPFILE)) {
		va_list ap;
		va_start(ap, flags);
		mode = (mode_t)va_arg(ap, int);
		va_end(ap);
	}
	int vfd = maybe_open_virtual_cpu_file(path, flags);
	if (vfd >= 0)
		return vfd;
	int (*fn)(const char *, int, ...) = r_open64 ? r_open64 : r_open;
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, !(flags & O_NOFOLLOW), host, sizeof(host)))
		return fn(host, flags, mode);
	return fn(path, flags, mode);
}

int openat(int dirfd, const char *path, int flags, ...)
{
	ensure_init();
	mode_t mode = 0;
	if (flags & (O_CREAT | O_TMPFILE)) {
		va_list ap;
		va_start(ap, flags);
		mode = (mode_t)va_arg(ap, int);
		va_end(ap);
	}
	int vfd = maybe_open_virtual_cpu_file(path, flags);
	if (vfd >= 0)
		return vfd;
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(dirfd, path, !(flags & O_NOFOLLOW), host, sizeof(host)))
		return r_openat(AT_FDCWD, host, flags, mode);
	return r_openat(dirfd, path, flags, mode);
}

int openat64(int dirfd, const char *path, int flags, ...)
{
	ensure_init();
	mode_t mode = 0;
	if (flags & (O_CREAT | O_TMPFILE)) {
		va_list ap;
		va_start(ap, flags);
		mode = (mode_t)va_arg(ap, int);
		va_end(ap);
	}
	int vfd = maybe_open_virtual_cpu_file(path, flags);
	if (vfd >= 0)
		return vfd;
	int (*fn)(int, const char *, int, ...) = r_openat64 ? r_openat64 : r_openat;
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(dirfd, path, !(flags & O_NOFOLLOW), host, sizeof(host)))
		return fn(AT_FDCWD, host, flags, mode);
	return fn(dirfd, path, flags, mode);
}

int creat(const char *path, mode_t mode)
{
	return open(path, O_CREAT | O_WRONLY | O_TRUNC, mode);
}

int creat64(const char *path, mode_t mode)
{
	return open64(path, O_CREAT | O_WRONLY | O_TRUNC, mode);
}

FILE *fopen(const char *path, const char *mode)
{
	ensure_init();
	if (mode && mode[0] == 'r' && !strchr(mode, '+')) {
		int vfd = maybe_open_virtual_cpu_file(path, O_RDONLY | (strchr(mode, 'e') ? O_CLOEXEC : 0));
		if (vfd >= 0) {
			FILE *fp = fdopen(vfd, mode);
			if (fp)
				return fp;
			close(vfd);
		}
	}
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, true, host, sizeof(host)))
		return r_fopen(host, mode);
	return r_fopen(path, mode);
}

FILE *fopen64(const char *path, const char *mode)
{
	ensure_init();
	if (mode && mode[0] == 'r' && !strchr(mode, '+')) {
		int vfd = maybe_open_virtual_cpu_file(path, O_RDONLY | (strchr(mode, 'e') ? O_CLOEXEC : 0));
		if (vfd >= 0) {
			FILE *fp = fdopen(vfd, mode);
			if (fp)
				return fp;
			close(vfd);
		}
	}
	FILE *(*fn)(const char *, const char *) = r_fopen64 ? r_fopen64 : r_fopen;
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, true, host, sizeof(host)))
		return fn(host, mode);
	return fn(path, mode);
}

FILE *freopen(const char *path, const char *mode, FILE *stream)
{
	ensure_init();
	if (!r_freopen)
		return NULL;
	char host[VFS_PATH_MAX];
	if (path && g_vfs_active && vfs_translate(AT_FDCWD, path, true, host, sizeof(host)))
		return r_freopen(host, mode, stream);
	return r_freopen(path, mode, stream);
}

FILE *freopen64(const char *path, const char *mode, FILE *stream)
{
	ensure_init();
	FILE *(*fn)(const char *, const char *, FILE *) = r_freopen64 ? r_freopen64 : r_freopen;
	if (!fn)
		return NULL;
	char host[VFS_PATH_MAX];
	if (path && g_vfs_active && vfs_translate(AT_FDCWD, path, true, host, sizeof(host)))
		return fn(host, mode, stream);
	return fn(path, mode, stream);
}

int stat(const char *path, struct stat *buf)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	struct metadata_query query = { META_STAT, buf, 0, 1 };
	if (g_vfs_active && translate_lookup(AT_FDCWD, path, true, host, sizeof(host), &query))
		return query.result == 1 ? r_stat(host, buf) : query.result;
	return r_stat(path, buf);
}

int lstat(const char *path, struct stat *buf)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	struct metadata_query query = { META_TRANSLATE_ONLY, buf, 0, 1 };
	if (g_vfs_active && translate_lookup(AT_FDCWD, path, false, host, sizeof(host), &query))
		return query.result == 1 ? r_lstat(host, buf) : query.result;
	return r_lstat(path, buf);
}

int fstatat(int dirfd, const char *path, struct stat *buf, int flags)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	bool follow = !(flags & AT_SYMLINK_NOFOLLOW);
	struct metadata_query query = { META_STAT, buf, 0, 1 };
	if (g_vfs_active && translate_lookup(dirfd, path, follow, host, sizeof(host), at_metadata_query(&query, flags)))
		return query.result == 1 ? r_fstatat(AT_FDCWD, host, buf, flags) : query.result;
	return r_fstatat(dirfd, path, buf, flags);
}

int stat64(const char *path, struct stat64 *buf)
{
	ensure_init();
	int (*fn)(const char *, struct stat64 *) = r_stat64 ? r_stat64 : (int (*)(const char *, struct stat64 *))r_stat;
	char host[VFS_PATH_MAX];
	struct metadata_query query = { META_STAT64, buf, 0, 1 };
	if (g_vfs_active && translate_lookup(AT_FDCWD, path, true, host, sizeof(host), &query))
		return query.result == 1 ? fn(host, buf) : query.result;
	return fn(path, buf);
}

int lstat64(const char *path, struct stat64 *buf)
{
	ensure_init();
	int (*fn)(const char *, struct stat64 *) = r_lstat64 ? r_lstat64 : (int (*)(const char *, struct stat64 *))r_lstat;
	char host[VFS_PATH_MAX];
	struct metadata_query query = { META_TRANSLATE_ONLY, buf, 0, 1 };
	if (g_vfs_active && translate_lookup(AT_FDCWD, path, false, host, sizeof(host), &query))
		return query.result == 1 ? fn(host, buf) : query.result;
	return fn(path, buf);
}

int fstatat64(int dirfd, const char *path, struct stat64 *buf, int flags)
{
	ensure_init();
	int (*fn)(int, const char *, struct stat64 *, int) =
		r_fstatat64 ? r_fstatat64 : (int (*)(int, const char *, struct stat64 *, int))r_fstatat;
	char host[VFS_PATH_MAX];
	bool follow = !(flags & AT_SYMLINK_NOFOLLOW);
	struct metadata_query query = { META_STAT64, buf, 0, 1 };
	if (g_vfs_active && translate_lookup(dirfd, path, follow, host, sizeof(host), at_metadata_query(&query, flags)))
		return query.result == 1 ? fn(AT_FDCWD, host, buf, flags) : query.result;
	return fn(dirfd, path, buf, flags);
}

int __xstat(int ver, const char *path, struct stat *buf)
{
	(void)ver;
	return stat(path, buf);
}

int __xstat64(int ver, const char *path, struct stat64 *buf)
{
	(void)ver;
	return stat64(path, buf);
}

int __lxstat(int ver, const char *path, struct stat *buf)
{
	(void)ver;
	return lstat(path, buf);
}

int __lxstat64(int ver, const char *path, struct stat64 *buf)
{
	(void)ver;
	return lstat64(path, buf);
}

int __fxstatat(int ver, int dirfd, const char *path, struct stat *buf, int flags)
{
	(void)ver;
	return fstatat(dirfd, path, buf, flags);
}

int __fxstatat64(int ver, int dirfd, const char *path, struct stat64 *buf, int flags)
{
	(void)ver;
	return fstatat64(dirfd, path, buf, flags);
}

int statx(int dirfd, const char *path, int flags, unsigned int mask, struct statx *buf)
{
	ensure_init();
	if (!r_statx) {
		errno = ENOSYS;
		return -1;
	}
	char host[VFS_PATH_MAX];
	bool follow = !(flags & AT_SYMLINK_NOFOLLOW);
	struct metadata_query query = { META_STATX, buf, mask, 1 };
	if (g_vfs_active && translate_lookup(dirfd, path, follow, host, sizeof(host), at_metadata_query(&query, flags)))
		return query.result == 1 ? r_statx(AT_FDCWD, host, flags, mask, buf) : query.result;
	return r_statx(dirfd, path, flags, mask, buf);
}

int access(const char *path, int mode)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, true, host, sizeof(host)))
		return vfs_access_host(AT_FDCWD, host, mode, 0);
	return vfs_access_host(AT_FDCWD, path, mode, 0);
}

/* GNU bash [ -r / -w / -x ] invokes eaccess()/euidaccess() directly; interpose both so
 * shell file tests resolve through the guest VFS instead of Android's host root. */
int eaccess(const char *path, int mode)
{
	return access(path, mode);
}

int euidaccess(const char *path, int mode)
{
	return access(path, mode);
}

int faccessat(int dirfd, const char *path, int mode, int flags)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	bool follow = !(flags & AT_SYMLINK_NOFOLLOW);
	if (g_vfs_active && vfs_translate(dirfd, path, follow, host, sizeof(host)))
		return vfs_access_host(AT_FDCWD, host, mode, flags);
	return vfs_access_host(dirfd, path, mode, flags);
}

int faccessat2(int dirfd, const char *path, int mode, int flags)
{
	return faccessat(dirfd, path, mode, flags);
}

static bool parse_proc_exe_path(const char *norm_path, pid_t *pid_out, bool *is_self_out)
{
	if (!norm_path || strncmp(norm_path, "/proc/", 6) != 0)
		return false;
	const char *p = norm_path + 6;
	if (strcmp(p, "self/exe") == 0 || strcmp(p, "thread-self/exe") == 0) {
		if (pid_out)
			*pid_out = getpid();
		if (is_self_out)
			*is_self_out = true;
		return true;
	}
	if (!isdigit((unsigned char)*p))
		return false;
	char *end = NULL;
	unsigned long pid_val = strtoul(p, &end, 10);
	if (!end || end == p || pid_val == 0 || pid_val > (unsigned long)INT_MAX)
		return false;
	bool matched = false;
	if (strcmp(end, "/exe") == 0) {
		matched = true;
	} else if (strncmp(end, "/task/", 6) == 0 && isdigit((unsigned char)end[6])) {
		char *tend = NULL;
		unsigned long tid_val = strtoul(end + 6, &tend, 10);
		if (tend && tid_val > 0 && strcmp(tend, "/exe") == 0)
			matched = true;
	}
	if (!matched)
		return false;
	if (pid_out)
		*pid_out = (pid_t)pid_val;
	if (is_self_out)
		*is_self_out = ((pid_t)pid_val == getpid());
	return true;
}

static bool is_proc_fd_path(const char *norm_path)
{
	if (!norm_path || strncmp(norm_path, "/proc/", 6) != 0)
		return false;
	const char *p = norm_path + 6;
	if (strncmp(p, "self/fd/", 8) == 0 && p[8] != '\0')
		return true;
	if (strncmp(p, "thread-self/fd/", 15) == 0 && p[15] != '\0')
		return true;
	if (!isdigit((unsigned char)*p))
		return false;
	while (isdigit((unsigned char)*p))
		p++;
	if (strncmp(p, "/fd/", 4) == 0 && p[4] != '\0')
		return true;
	if (strncmp(p, "/task/", 6) == 0 && isdigit((unsigned char)p[6])) {
		p += 6;
		while (isdigit((unsigned char)*p))
			p++;
		if (strncmp(p, "/fd/", 4) == 0 && p[4] != '\0')
			return true;
	}
	return false;
}

static bool read_proc_pid_environ_self_exe(pid_t pid, char *out, size_t out_sz)
{
	char env_path[64];
	snprintf(env_path, sizeof(env_path), "/proc/%d/environ", (int)pid);
	int fd = r_openat(AT_FDCWD, env_path, O_RDONLY | O_CLOEXEC, 0);
	if (fd < 0)
		return false;

	char chunk[4096];
	char entry[VFS_PATH_MAX + 32];
	size_t elen = 0;
	bool overflow = false;
	bool found = false;

	for (;;) {
		ssize_t n = read(fd, chunk, sizeof(chunk));
		if (n < 0) {
			if (errno == EINTR)
				continue;
			break;
		}
		if (n == 0) {
			if (elen > 19 && !overflow) {
				entry[elen] = '\0';
				if (strncmp(entry, "LUNET_VFS_SELF_EXE=", 19) == 0 &&
				    entry[19] == '/') {
					int w = snprintf(out, out_sz, "%s", entry + 19);
					found = (w > 0 && (size_t)w < out_sz);
				}
			}
			break;
		}
		for (ssize_t i = 0; i < n; i++) {
			char c = chunk[i];
			if (c == '\0') {
				if (elen > 19 && !overflow) {
					entry[elen] = '\0';
					if (strncmp(entry, "LUNET_VFS_SELF_EXE=", 19) == 0 &&
					    entry[19] == '/') {
						int w = snprintf(out, out_sz, "%s", entry + 19);
						found = (w > 0 && (size_t)w < out_sz);
						if (found)
							break;
					}
				}
				elen = 0;
				overflow = false;
			} else if (!overflow) {
				if (elen + 1 < sizeof(entry))
					entry[elen++] = c;
				else
					overflow = true;
			}
		}
		if (found)
			break;
	}
	close(fd);
	return found;
}

static bool read_proc_pid_cmdline_exe(pid_t pid, char *out, size_t out_sz)
{
	char cmd_path[64];
	snprintf(cmd_path, sizeof(cmd_path), "/proc/%d/cmdline", (int)pid);
	int fd = r_openat(AT_FDCWD, cmd_path, O_RDONLY | O_CLOEXEC, 0);
	if (fd < 0)
		return false;

	char buf[16384];
	size_t total = 0;
	while (total + 1 < sizeof(buf)) {
		ssize_t n = read(fd, buf + total, sizeof(buf) - 1 - total);
		if (n > 0)
			total += (size_t)n;
		else if (n < 0 && errno == EINTR)
			continue;
		else
			break;
	}
	close(fd);
	if (total == 0)
		return false;
	buf[total] = '\0';

	const char *toks[64];
	int ntok = 0;
	size_t pos = 0;
	while (pos < total && ntok < 64) {
		toks[ntok++] = buf + pos;
		size_t l = strlen(buf + pos);
		pos += l + 1;
	}

	/* Scan for guest ld-linux-aarch64.so.1 invocation and extract target binary path. */
	for (int i = 0; i < ntok; i++) {
		if (strstr(toks[i], "ld-linux-aarch64.so.1") == NULL)
			continue;
		int j = i + 1;
		while (j < ntok) {
			if (strcmp(toks[j], "--library-path") == 0 ||
			    strcmp(toks[j], "--argv0") == 0 ||
			    strcmp(toks[j], "--preload") == 0 ||
			    strcmp(toks[j], "--audit") == 0 ||
			    strcmp(toks[j], "--inhibit-rpath") == 0 ||
			    strcmp(toks[j], "--glibc-hwcaps-prepend") == 0 ||
			    strcmp(toks[j], "--glibc-hwcaps-mask") == 0) {
				j += 2;
				continue;
			}
			if (strcmp(toks[j], "--") == 0) {
				j++;
				break;
			}
			if (toks[j][0] == '-') {
				j++;
				continue;
			}
			break;
		}
		if (j < ntok && toks[j][0] == '/') {
			if (!host_to_guest_path(toks[j], out, out_sz))
				snprintf(out, out_sz, "%s", toks[j]);
			return true;
		}
		break;
	}

	/* Also handle static ELF wrapper: [helper, "--static", host_elf_path, orig_argv0, ...]. */
	if (ntok >= 3 && strcmp(toks[1], "--static") == 0 && toks[2][0] == '/') {
		if (!host_to_guest_path(toks[2], out, out_sz))
			snprintf(out, out_sz, "%s", toks[2]);
		return true;
	}
	return false;
}

static int resolve_proc_exe_for_pid(pid_t pid, bool is_self, char *guest_out, size_t out_sz,
				    bool *from_virtual_out)
{
	if (from_virtual_out)
		*from_virtual_out = false;
	if (is_self && g_self_exe[0]) {
		snprintf(guest_out, out_sz, "%s", g_self_exe);
		if (from_virtual_out)
			*from_virtual_out = true;
		return 0;
	}
	char proc_exe[64];
	if (is_self)
		snprintf(proc_exe, sizeof(proc_exe), "/proc/self/exe");
	else
		snprintf(proc_exe, sizeof(proc_exe), "/proc/%d/exe", (int)pid);

	char raw_exe[VFS_PATH_MAX];
	ssize_t n = r_readlink(proc_exe, raw_exe, sizeof(raw_exe) - 1);
	if (n < 0)
		return -1;
	raw_exe[n] = '\0';

	int saved_errno = errno;
	if (read_proc_pid_environ_self_exe(pid, guest_out, out_sz) ||
	    read_proc_pid_cmdline_exe(pid, guest_out, out_sz)) {
		if (from_virtual_out)
			*from_virtual_out = true;
		errno = saved_errno;
		return 0;
	}
	errno = saved_errno;

	if (!host_to_guest_path(raw_exe, guest_out, out_sz))
		snprintf(guest_out, out_sz, "%s", raw_exe);
	return 0;
}

static bool build_norm_guest_path(int dirfd, const char *path, char *norm_out, size_t out_sz)
{
	if (!path || !path[0])
		return false;
	if (path[0] == '/')
		return normalize_abs_path(path, norm_out, out_sz);
	char base[VFS_PATH_MAX];
	if (dirfd == AT_FDCWD) {
		if (!get_base_guest_dir(AT_FDCWD, base, sizeof(base)))
			return false;
	} else {
		char fd_link[64], base_host[VFS_PATH_MAX];
		snprintf(fd_link, sizeof(fd_link), "/proc/self/fd/%d", dirfd);
		ssize_t bn = r_readlink(fd_link, base_host, sizeof(base_host) - 1);
		if (bn <= 0)
			return false;
		base_host[bn] = '\0';
		if (!host_to_guest_path(base_host, base, sizeof(base)))
			snprintf(base, sizeof(base), "%s", base_host);
	}
	char joined[VFS_PATH_MAX];
	int jn = snprintf(joined, sizeof(joined), "%s/%s",
			  strcmp(base, "/") == 0 ? "" : base, path);
	if (jn <= 0 || (size_t)jn >= sizeof(joined))
		return false;
	return normalize_abs_path(joined, norm_out, out_sz);
}

ssize_t readlink(const char *path, char *buf, size_t bufsiz)
{
	ensure_init();
	if (g_vfs_active && path && path[0]) {
		char norm[VFS_PATH_MAX];
		if (build_norm_guest_path(AT_FDCWD, path, norm, sizeof(norm))) {
			pid_t pid = 0;
			bool is_self = false;
			if (parse_proc_exe_path(norm, &pid, &is_self)) {
				char exe_guest[VFS_PATH_MAX];
				if (resolve_proc_exe_for_pid(pid, is_self, exe_guest,
							     sizeof(exe_guest), NULL) != 0)
					return -1;
				size_t gl = strlen(exe_guest);
				size_t cp = gl < bufsiz ? gl : bufsiz;
				memcpy(buf, exe_guest, cp);
				/* Steam's ARM64 launch wrapper uses its own exe link as a C
				 * string when locating pw-audio-namespace. A stale suffix can
				 * make it exit 255 before Proton starts. Keep readlink's byte
				 * count and leave truncated and unrelated reads untouched. */
				if (is_self && cp < bufsiz &&
				    !strcmp(g_self_exe, "/opt/steam/linuxarm64/steam-launch-wrapper"))
					buf[cp] = '\0';
				return (ssize_t)cp;
			}
			if (is_proc_fd_path(norm)) {
				char raw[VFS_PATH_MAX];
				ssize_t n = r_readlink(norm, raw, sizeof(raw) - 1);
				if (n < 0)
					return n;
				raw[n] = '\0';
				char g[VFS_PATH_MAX];
				if (host_to_guest_path(raw, g, sizeof(g))) {
					size_t gl = strlen(g);
					size_t cp = gl < bufsiz ? gl : bufsiz;
					memcpy(buf, g, cp);
					return (ssize_t)cp;
				}
				size_t cp = (size_t)n < bufsiz ? (size_t)n : bufsiz;
				memcpy(buf, raw, cp);
				return (ssize_t)cp;
			}
		}
	}
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, false, host, sizeof(host)))
		return r_readlink(host, buf, bufsiz);
	return r_readlink(path, buf, bufsiz);
}

ssize_t readlinkat(int dirfd, const char *path, char *buf, size_t bufsiz)
{
	ensure_init();
	if (!g_vfs_active || !path)
		return r_readlinkat(dirfd, path, buf, bufsiz);
	if (dirfd == AT_FDCWD || path[0] == '/')
		return readlink(path, buf, bufsiz);
	if (path[0] == '\0')
		return r_readlinkat(dirfd, path, buf, bufsiz);
	char full_norm[VFS_PATH_MAX];
	if (build_norm_guest_path(dirfd, path, full_norm, sizeof(full_norm)))
		return readlink(full_norm, buf, bufsiz);
	char host[VFS_PATH_MAX];
	if (vfs_translate(dirfd, path, false, host, sizeof(host)))
		return r_readlinkat(AT_FDCWD, host, buf, bufsiz);
	return r_readlinkat(dirfd, path, buf, bufsiz);
}

ssize_t __readlink_chk(const char *path, char *buf, size_t len, size_t buflen)
{
	(void)buflen;
	return readlink(path, buf, len);
}

ssize_t __readlinkat_chk(int dirfd, const char *path, char *buf, size_t len, size_t buflen)
{
	(void)buflen;
	return readlinkat(dirfd, path, buf, len);
}

char *realpath(const char *path, char *resolved_path)
{
	ensure_init();
	if (!g_vfs_active || !path)
		return r_realpath ? r_realpath(path, resolved_path) : NULL;

	char norm[VFS_PATH_MAX];
	if (build_norm_guest_path(AT_FDCWD, path, norm, sizeof(norm))) {
		pid_t pid = 0;
		bool is_self = false;
		if (parse_proc_exe_path(norm, &pid, &is_self)) {
			char exe_guest[VFS_PATH_MAX];
			if (resolve_proc_exe_for_pid(pid, is_self, exe_guest,
						     sizeof(exe_guest), NULL) != 0)
				return NULL;
			char *out = resolved_path ? resolved_path : malloc(VFS_PATH_MAX);
			if (!out) {
				errno = ENOMEM;
				return NULL;
			}
			snprintf(out, VFS_PATH_MAX, "%s", exe_guest);
			return out;
		}
	}

	char host[VFS_PATH_MAX];
	const char *target_host = path;
	if (vfs_translate(AT_FDCWD, path, true, host, sizeof(host)))
		target_host = host;

	/* Verify target exists on host via lstat/realpath, then return normalized guest path. */
	char canon_host[VFS_PATH_MAX];
	if (r_realpath) {
		if (!r_realpath(target_host, canon_host))
			return NULL;
	} else {
		struct stat st;
		if (!r_stat || r_stat(target_host, &st) != 0)
			return NULL;
		snprintf(canon_host, sizeof(canon_host), "%s", target_host);
	}

	char guest[VFS_PATH_MAX];
	if (!host_to_guest_path(canon_host, guest, sizeof(guest)))
		snprintf(guest, sizeof(guest), "%s", canon_host);

	char *out = resolved_path ? resolved_path : malloc(VFS_PATH_MAX);
	if (!out) {
		errno = ENOMEM;
		return NULL;
	}
	snprintf(out, VFS_PATH_MAX, "%s", guest);
	return out;
}

char *canonicalize_file_name(const char *path)
{
	return realpath(path, NULL);
}

char *__realpath_chk(const char *path, char *resolved_path, size_t resolved_len)
{
	(void)resolved_len;
	return realpath(path, resolved_path);
}

int __open_2(const char *path, int oflag)
{
	return open(path, oflag);
}

int __open64_2(const char *path, int oflag)
{
	return open64(path, oflag);
}

int __openat_2(int fd, const char *path, int oflag)
{
	return openat(fd, path, oflag);
}

int __openat64_2(int fd, const char *path, int oflag)
{
	return openat64(fd, path, oflag);
}

DIR *opendir(const char *name)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, name, true, host, sizeof(host)))
		return r_opendir(host);
	return r_opendir(name);
}

int scandir(const char *dirp, struct dirent ***namelist,
	    int (*filter)(const struct dirent *),
	    int (*compar)(const struct dirent **, const struct dirent **))
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, dirp, true, host, sizeof(host)))
		return r_scandir(host, namelist, filter, compar);
	return r_scandir(dirp, namelist, filter, compar);
}

int scandir64(const char *dirp, struct dirent64 ***namelist,
	      int (*filter)(const struct dirent64 *),
	      int (*compar)(const struct dirent64 **, const struct dirent64 **))
{
	ensure_init();
	int (*fn)(const char *, struct dirent64 ***,
		  int (*)(const struct dirent64 *),
		  int (*)(const struct dirent64 **, const struct dirent64 **)) =
		r_scandir64 ? r_scandir64
			    : (int (*)(const char *, struct dirent64 ***,
				       int (*)(const struct dirent64 *),
				       int (*)(const struct dirent64 **, const struct dirent64 **)))r_scandir;
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, dirp, true, host, sizeof(host)))
		return fn(host, namelist, filter, compar);
	return fn(dirp, namelist, filter, compar);
}

int scandirat(int dirfd, const char *dirp, struct dirent ***namelist,
	      int (*filter)(const struct dirent *),
	      int (*compar)(const struct dirent **, const struct dirent **))
{
	ensure_init();
	if (!r_scandirat) {
		errno = ENOSYS;
		return -1;
	}
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(dirfd, dirp, true, host, sizeof(host)))
		return r_scandirat(AT_FDCWD, host, namelist, filter, compar);
	return r_scandirat(dirfd, dirp, namelist, filter, compar);
}

int scandirat64(int dirfd, const char *dirp, struct dirent64 ***namelist,
		int (*filter)(const struct dirent64 *),
		int (*compar)(const struct dirent64 **, const struct dirent64 **))
{
	ensure_init();
	int (*fn)(int, const char *, struct dirent64 ***,
		  int (*)(const struct dirent64 *),
		  int (*)(const struct dirent64 **, const struct dirent64 **)) =
		r_scandirat64 ? r_scandirat64
			      : (int (*)(int, const char *, struct dirent64 ***,
					 int (*)(const struct dirent64 *),
					 int (*)(const struct dirent64 **, const struct dirent64 **)))r_scandirat;
	if (!fn) {
		errno = ENOSYS;
		return -1;
	}
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(dirfd, dirp, true, host, sizeof(host)))
		return fn(AT_FDCWD, host, namelist, filter, compar);
	return fn(dirfd, dirp, namelist, filter, compar);
}

int mkdir(const char *path, mode_t mode)
{
	ensure_init();
	vfs_log("mkdir path=%s", path ? path : "(null)");
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, false, host, sizeof(host)))
		return r_mkdir(host, mode);
	return r_mkdir(path, mode);
}

int mkdirat(int dirfd, const char *path, mode_t mode)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(dirfd, path, false, host, sizeof(host)))
		return r_mkdirat(AT_FDCWD, host, mode);
	return r_mkdirat(dirfd, path, mode);
}

int rmdir(const char *path)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, false, host, sizeof(host)))
		return r_rmdir(host);
	return r_rmdir(path);
}

int unlink(const char *path)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, false, host, sizeof(host)))
		return r_unlink(host);
	return r_unlink(path);
}

int unlinkat(int dirfd, const char *path, int flags)
{
	ensure_init();
	vfs_log("unlinkat dirfd=%d path=%s flags=%d", dirfd, path ? path : "(null)", flags);
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(dirfd, path, false, host, sizeof(host)))
		return r_unlinkat(AT_FDCWD, host, flags);
	return r_unlinkat(dirfd, path, flags);
}

int rename(const char *oldp, const char *newp)
{
	ensure_init();
	char ho[VFS_PATH_MAX], hn[VFS_PATH_MAX];
	const char *o = (g_vfs_active && vfs_translate(AT_FDCWD, oldp, false, ho, sizeof(ho))) ? ho : oldp;
	const char *n = (g_vfs_active && vfs_translate(AT_FDCWD, newp, false, hn, sizeof(hn))) ? hn : newp;
	return r_rename(o, n);
}

int renameat(int odir, const char *oldp, int ndir, const char *newp)
{
	ensure_init();
	char ho[VFS_PATH_MAX], hn[VFS_PATH_MAX];
	if (g_vfs_active) {
		bool mo = vfs_translate(odir, oldp, false, ho, sizeof(ho));
		bool mn = vfs_translate(ndir, newp, false, hn, sizeof(hn));
		return r_renameat(mo ? AT_FDCWD : odir, mo ? ho : oldp,
				  mn ? AT_FDCWD : ndir, mn ? hn : newp);
	}
	return r_renameat(odir, oldp, ndir, newp);
}

int renameat2(int odir, const char *oldp, int ndir, const char *newp, unsigned int flags)
{
	ensure_init();
	if (!r_renameat2) {
		errno = ENOSYS;
		return -1;
	}
	char ho[VFS_PATH_MAX], hn[VFS_PATH_MAX];
	if (g_vfs_active) {
		bool mo = vfs_translate(odir, oldp, false, ho, sizeof(ho));
		bool mn = vfs_translate(ndir, newp, false, hn, sizeof(hn));
		return r_renameat2(mo ? AT_FDCWD : odir, mo ? ho : oldp,
				   mn ? AT_FDCWD : ndir, mn ? hn : newp, flags);
	}
	return r_renameat2(odir, oldp, ndir, newp, flags);
}

int link(const char *oldp, const char *newp)
{
	ensure_init();
	char ho[VFS_PATH_MAX], hn[VFS_PATH_MAX];
	const char *o = (g_vfs_active && vfs_translate(AT_FDCWD, oldp, false, ho, sizeof(ho))) ? ho : oldp;
	const char *n = (g_vfs_active && vfs_translate(AT_FDCWD, newp, false, hn, sizeof(hn))) ? hn : newp;
	int rc = r_link(o, n);
	/* Android untrusted_app SELinux denies hard links on app storage; degrade to symlink. */
	if (rc < 0 && g_vfs_active && (errno == EACCES || errno == EPERM || errno == EXDEV))
		return r_symlink(oldp, n);
	return rc;
}

int linkat(int odir, const char *oldp, int ndir, const char *newp, int flags)
{
	ensure_init();
	char ho[VFS_PATH_MAX], hn[VFS_PATH_MAX];
	if (g_vfs_active) {
		bool mo = vfs_translate(odir, oldp, (flags & AT_SYMLINK_FOLLOW) != 0, ho, sizeof(ho));
		bool mn = vfs_translate(ndir, newp, false, hn, sizeof(hn));
		int rc = r_linkat(mo ? AT_FDCWD : odir, mo ? ho : oldp,
				  mn ? AT_FDCWD : ndir, mn ? hn : newp, flags);
		if (rc < 0 && (errno == EACCES || errno == EPERM || errno == EXDEV))
			return r_symlinkat(oldp, mn ? AT_FDCWD : ndir, mn ? hn : newp);
		return rc;
	}
	return r_linkat(odir, oldp, ndir, newp, flags);
}

int symlink(const char *target, const char *linkpath)
{
	ensure_init();
	char hn[VFS_PATH_MAX];
	/* Keep symlink target in guest space; translate only the link location. */
	if (g_vfs_active && vfs_translate(AT_FDCWD, linkpath, false, hn, sizeof(hn)))
		return r_symlink(target, hn);
	return r_symlink(target, linkpath);
}

int symlinkat(const char *target, int ndir, const char *linkpath)
{
	ensure_init();
	char hn[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(ndir, linkpath, false, hn, sizeof(hn)))
		return r_symlinkat(target, AT_FDCWD, hn);
	return r_symlinkat(target, ndir, linkpath);
}

static int vfs_chmod_host(int dirfd, const char *path, mode_t mode, int flags)
{
	vfs_log("vfs_chmod_host dirfd=%d path=%s mode=%o flags=%d", dirfd, path ? path : "(null)", (unsigned)mode, flags);
	if (flags & AT_SYMLINK_NOFOLLOW) {
		struct stat st;
		if (r_fstatat(dirfd, path, &st, AT_SYMLINK_NOFOLLOW) != 0)
			return -1;
		if (S_ISLNK(st.st_mode)) {
			errno = EOPNOTSUPP;
			return -1;
		}
	}
	return raw_fchmodat(dirfd, path, mode);
}

int chmod(const char *path, mode_t mode)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, true, host, sizeof(host)))
		return vfs_chmod_host(AT_FDCWD, host, mode, 0);
	return vfs_chmod_host(AT_FDCWD, path, mode, 0);
}

int lchmod(const char *path, mode_t mode)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, false, host, sizeof(host)))
		return vfs_chmod_host(AT_FDCWD, host, mode, AT_SYMLINK_NOFOLLOW);
	return vfs_chmod_host(AT_FDCWD, path, mode, AT_SYMLINK_NOFOLLOW);
}

int fchmodat(int dirfd, const char *path, mode_t mode, int flags)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(dirfd, path, !(flags & AT_SYMLINK_NOFOLLOW), host, sizeof(host)))
		return vfs_chmod_host(AT_FDCWD, host, mode, flags);
	return vfs_chmod_host(dirfd, path, mode, flags);
}

int fchmodat2(int dirfd, const char *path, mode_t mode, int flags)
{
	return fchmodat(dirfd, path, mode, flags);
}

/* Android 14 untrusted_app seccomp kills close_range(436) with SECCOMP_RET_KILL_PROCESS;
 * return -ENOSYS so glibc / Python / coreutils fall back cleanly to fd iteration. */
int close_range(unsigned int first, unsigned int last, int flags)
{
	(void)first;
	(void)last;
	(void)flags;
	errno = ENOSYS;
	return -1;
}

int chown(const char *path, uid_t owner, gid_t group)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, true, host, sizeof(host)))
		return r_chown(host, owner, group);
	return r_chown(path, owner, group);
}

int lchown(const char *path, uid_t owner, gid_t group)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, false, host, sizeof(host)))
		return r_lchown(host, owner, group);
	return r_lchown(path, owner, group);
}

int fchownat(int dirfd, const char *path, uid_t owner, gid_t group, int flags)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(dirfd, path, !(flags & AT_SYMLINK_NOFOLLOW), host, sizeof(host)))
		return r_fchownat(AT_FDCWD, host, owner, group, flags);
	return r_fchownat(dirfd, path, owner, group, flags);
}

int utimensat(int dirfd, const char *path, const struct timespec times[2], int flags)
{
	ensure_init();
	if (!path)
		return r_utimensat(dirfd, path, times, flags);
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(dirfd, path, !(flags & AT_SYMLINK_NOFOLLOW), host, sizeof(host)))
		return r_utimensat(AT_FDCWD, host, times, flags);
	return r_utimensat(dirfd, path, times, flags);
}

int utime(const char *filename, const struct utimbuf *times)
{
	ensure_init();
	if (!r_utime) {
		errno = ENOSYS;
		return -1;
	}
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, filename, true, host, sizeof(host)))
		return r_utime(host, times);
	return r_utime(filename, times);
}

int utimes(const char *filename, const struct timeval times[2])
{
	ensure_init();
	if (!r_utimes) {
		errno = ENOSYS;
		return -1;
	}
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, filename, true, host, sizeof(host)))
		return r_utimes(host, times);
	return r_utimes(filename, times);
}

int lutimes(const char *filename, const struct timeval tv[2])
{
	ensure_init();
	if (!r_lutimes) {
		errno = ENOSYS;
		return -1;
	}
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, filename, false, host, sizeof(host)))
		return r_lutimes(host, tv);
	return r_lutimes(filename, tv);
}

int mkfifo(const char *pathname, mode_t mode)
{
	ensure_init();
	if (!r_mkfifo) {
		errno = ENOSYS;
		return -1;
	}
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, pathname, false, host, sizeof(host)))
		return r_mkfifo(host, mode);
	return r_mkfifo(pathname, mode);
}

int mkfifoat(int dirfd, const char *pathname, mode_t mode)
{
	ensure_init();
	if (!r_mkfifoat) {
		errno = ENOSYS;
		return -1;
	}
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(dirfd, pathname, false, host, sizeof(host)))
		return r_mkfifoat(AT_FDCWD, host, mode);
	return r_mkfifoat(dirfd, pathname, mode);
}

int mknod(const char *pathname, mode_t mode, dev_t dev)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	const char *use = (g_vfs_active && vfs_translate(AT_FDCWD, pathname, false, host, sizeof(host)))
		? host : pathname;
	if (r_mknod)
		return r_mknod(use, mode, dev);
	if (r_xmknod)
		return r_xmknod(0, use, mode, &dev);
#ifdef __NR_mknodat
	return (int)syscall(__NR_mknodat, AT_FDCWD, use, mode, dev);
#else
	errno = ENOSYS;
	return -1;
#endif
}

int mknodat(int dirfd, const char *pathname, mode_t mode, dev_t dev)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	bool translated = g_vfs_active && vfs_translate(dirfd, pathname, false, host, sizeof(host));
	int use_dirfd = translated ? AT_FDCWD : dirfd;
	const char *use_path = translated ? host : pathname;
	if (r_mknodat)
		return r_mknodat(use_dirfd, use_path, mode, dev);
	if (r_xmknodat)
		return r_xmknodat(0, use_dirfd, use_path, mode, &dev);
#ifdef __NR_mknodat
	return (int)syscall(__NR_mknodat, use_dirfd, use_path, mode, dev);
#else
	errno = ENOSYS;
	return -1;
#endif
}

int __xmknod(int ver, const char *path, mode_t mode, dev_t *dev)
{
	(void)ver;
	return mknod(path, mode, dev ? *dev : (dev_t)0);
}

int __xmknodat(int ver, int dirfd, const char *path, mode_t mode, dev_t *dev)
{
	(void)ver;
	return mknodat(dirfd, path, mode, dev ? *dev : (dev_t)0);
}

int inotify_add_watch(int fd, const char *pathname, uint32_t mask)
{
	ensure_init();
	if (!r_inotify_add_watch) {
		errno = ENOSYS;
		return -1;
	}
	char host[VFS_PATH_MAX];
	bool follow = !(mask & IN_DONT_FOLLOW);
	if (g_vfs_active && vfs_translate(AT_FDCWD, pathname, follow, host, sizeof(host)))
		return r_inotify_add_watch(fd, host, mask);
	return r_inotify_add_watch(fd, pathname, mask);
}

int truncate(const char *path, off_t length)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, true, host, sizeof(host)))
		return r_truncate(host, length);
	return r_truncate(path, length);
}

int truncate64(const char *path, off64_t length)
{
	ensure_init();
	int (*fn)(const char *, off64_t) = r_truncate64 ? r_truncate64 : (int (*)(const char *, off64_t))r_truncate;
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, true, host, sizeof(host)))
		return fn(host, length);
	return fn(path, length);
}

int chdir(const char *path)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, true, host, sizeof(host)))
		return r_chdir(host);
	return r_chdir(path);
}

char *getcwd(char *buf, size_t size)
{
	ensure_init();
	if (!g_vfs_active)
		return r_getcwd(buf, size);
	char raw[VFS_PATH_MAX];
	if (!r_getcwd(raw, sizeof(raw)))
		return NULL;
	char guest[VFS_PATH_MAX];
	if (!host_to_guest_path(raw, guest, sizeof(guest)))
		snprintf(guest, sizeof(guest), "%s", raw);
	size_t need = strlen(guest) + 1;
	if (!buf) {
		size_t alloc_sz = size > need ? size : need;
		char *p = malloc(alloc_sz);
		if (!p) {
			errno = ENOMEM;
			return NULL;
		}
		memcpy(p, guest, need);
		return p;
	}
	if (size < need) {
		errno = ERANGE;
		return NULL;
	}
	memcpy(buf, guest, need);
	return buf;
}

char *__getcwd_chk(char *buf, size_t size, size_t buflen)
{
	(void)buflen;
	return getcwd(buf, size);
}

int statfs(const char *path, struct statfs *buf)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, true, host, sizeof(host)))
		return r_statfs(host, buf);
	return r_statfs(path, buf);
}

int statfs64(const char *path, struct statfs64 *buf)
{
	ensure_init();
	int (*fn)(const char *, struct statfs64 *) =
		r_statfs64 ? r_statfs64 : (int (*)(const char *, struct statfs64 *))r_statfs;
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, true, host, sizeof(host)))
		return fn(host, buf);
	return fn(path, buf);
}

int statvfs(const char *path, struct statvfs *buf)
{
	ensure_init();
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, true, host, sizeof(host)))
		return r_statvfs(host, buf);
	return r_statvfs(path, buf);
}

int statvfs64(const char *path, struct statvfs64 *buf)
{
	ensure_init();
	int (*fn)(const char *, struct statvfs64 *) =
		r_statvfs64 ? r_statvfs64 : (int (*)(const char *, struct statvfs64 *))r_statvfs;
	char host[VFS_PATH_MAX];
	if (g_vfs_active && vfs_translate(AT_FDCWD, path, true, host, sizeof(host)))
		return fn(host, buf);
	return fn(path, buf);
}

static void record_long_unix_bind(const char *proc_path, const char *guest_path)
{
	if (!proc_path || !proc_path[0] || !guest_path || !guest_path[0])
		return;
	pthread_mutex_lock(&g_long_unix_mtx);
	struct long_unix_bind *slot = &g_long_unix_binds[g_long_unix_next];
	snprintf(slot->proc_path, sizeof(slot->proc_path), "%s", proc_path);
	snprintf(slot->guest_path, sizeof(slot->guest_path), "%s", guest_path);
	g_long_unix_next = (g_long_unix_next + 1) % MAX_LONG_UNIX_BINDS;
	pthread_mutex_unlock(&g_long_unix_mtx);
}

static bool lookup_long_unix_bind(const char *proc_path, char *guest_out, size_t out_sz)
{
	if (!proc_path || !proc_path[0])
		return false;
	bool found = false;
	pthread_mutex_lock(&g_long_unix_mtx);
	for (int n = 0; n < MAX_LONG_UNIX_BINDS; n++) {
		int idx = (g_long_unix_next - 1 - n + MAX_LONG_UNIX_BINDS) % MAX_LONG_UNIX_BINDS;
		if (g_long_unix_binds[idx].proc_path[0] &&
		    strcmp(g_long_unix_binds[idx].proc_path, proc_path) == 0) {
			int w = snprintf(guest_out, out_sz, "%s", g_long_unix_binds[idx].guest_path);
			found = (w > 0 && (size_t)w < out_sz);
			break;
		}
	}
	pthread_mutex_unlock(&g_long_unix_mtx);
	return found;
}

static bool rewrite_unix_sockaddr(const struct sockaddr *addr, socklen_t addrlen,
				  bool follow_last,
				  struct sockaddr_un *out_un, socklen_t *out_len,
				  int *keep_dirfd_out,
				  char *guest_norm_out, size_t guest_norm_sz)
{
	if (keep_dirfd_out)
		*keep_dirfd_out = -1;
	if (guest_norm_out && guest_norm_sz > 0)
		guest_norm_out[0] = '\0';
	if (!g_vfs_active || !addr || addr->sa_family != AF_UNIX ||
	    addrlen <= (socklen_t)offsetof(struct sockaddr_un, sun_path))
		return false;
	const struct sockaddr_un *in_un = (const struct sockaddr_un *)addr;
	/* Abstract sockets start with NUL byte -> untouched. */
	if (in_un->sun_path[0] == '\0')
		return false;
	size_t max_in = (size_t)addrlen - offsetof(struct sockaddr_un, sun_path);
	if (max_in > sizeof(in_un->sun_path))
		max_in = sizeof(in_un->sun_path);
	char sun_in[sizeof(in_un->sun_path) + 1];
	size_t plen = strnlen(in_un->sun_path, max_in);
	if (plen == 0 || plen >= sizeof(sun_in))
		return false;
	memcpy(sun_in, in_un->sun_path, plen);
	sun_in[plen] = '\0';

	char host[VFS_PATH_MAX];
	if (!vfs_translate(AT_FDCWD, sun_in, follow_last, host, sizeof(host)))
		return false;
	size_t hlen = strlen(host);
	if (hlen < sizeof(out_un->sun_path)) {
		memset(out_un, 0, sizeof(*out_un));
		out_un->sun_family = AF_UNIX;
		memcpy(out_un->sun_path, host, hlen + 1);
		*out_len = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + hlen + 1);
		return true;
	}

	/* Translated host sun_path >= 108 bytes: open parent directory with O_PATH and bind/connect
	 * via /proc/self/fd/<dirfd>/<base> so long Android app storage prefixes never overflow sun_path. */
	const char *slash = strrchr(host, '/');
	if (!slash || !slash[1])
		return false;
	const char *base = slash + 1;
	char parent[VFS_PATH_MAX];
	size_t parent_len = (size_t)(slash - host);
	if (parent_len == 0) {
		parent[0] = '/';
		parent[1] = '\0';
	} else if (parent_len < sizeof(parent)) {
		memcpy(parent, host, parent_len);
		parent[parent_len] = '\0';
	} else {
		return false;
	}
	int dirfd = r_openat(AT_FDCWD, parent, O_PATH | O_DIRECTORY | O_CLOEXEC, 0);
	if (dirfd < 0)
		return false;
	char fd_path[sizeof(out_un->sun_path)];
	int n = snprintf(fd_path, sizeof(fd_path), "/proc/self/fd/%d/%s", dirfd, base);
	if (n <= 0 || (size_t)n >= sizeof(out_un->sun_path)) {
		int saved = errno;
		close(dirfd);
		errno = saved;
		return false;
	}
	if (guest_norm_out && guest_norm_sz > 0) {
		if (!host_to_guest_path(host, guest_norm_out, guest_norm_sz))
			snprintf(guest_norm_out, guest_norm_sz, "%s", sun_in);
	}
	memset(out_un, 0, sizeof(*out_un));
	out_un->sun_family = AF_UNIX;
	memcpy(out_un->sun_path, fd_path, (size_t)n + 1);
	*out_len = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + (size_t)n + 1);
	if (keep_dirfd_out)
		*keep_dirfd_out = dirfd;
	else
		close(dirfd);
	return true;
}

static void write_translated_sockaddr(const struct sockaddr_storage *ss, socklen_t sslen,
				      struct sockaddr *dst_addr, socklen_t *dst_len,
				      socklen_t orig_cap)
{
	const void *src = ss;
	socklen_t full_len = sslen;
	struct sockaddr_un guest_un;

	if (g_vfs_active && ss->ss_family == AF_UNIX &&
	    sslen > (socklen_t)offsetof(struct sockaddr_un, sun_path)) {
		const struct sockaddr_un *in_un = (const struct sockaddr_un *)ss;
		if (in_un->sun_path[0] != '\0') {
			size_t max_in = (size_t)sslen - offsetof(struct sockaddr_un, sun_path);
			if (max_in > sizeof(in_un->sun_path))
				max_in = sizeof(in_un->sun_path);
			char raw_path[sizeof(in_un->sun_path) + 1];
			size_t plen = strnlen(in_un->sun_path, max_in);
			memcpy(raw_path, in_un->sun_path, plen);
			raw_path[plen] = '\0';

			char guest[VFS_PATH_MAX];
			bool translated = false;
			if (strncmp(raw_path, "/proc/self/fd/", 14) == 0)
				translated = lookup_long_unix_bind(raw_path, guest, sizeof(guest));
			if (!translated && raw_path[0] == '/')
				translated = host_to_guest_path(raw_path, guest, sizeof(guest));
			if (translated) {
				memset(&guest_un, 0, sizeof(guest_un));
				guest_un.sun_family = AF_UNIX;
				size_t glen = strlen(guest);
				if (glen >= sizeof(guest_un.sun_path))
					glen = sizeof(guest_un.sun_path) - 1;
				memcpy(guest_un.sun_path, guest, glen);
				guest_un.sun_path[glen] = '\0';
				full_len = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + glen + 1);
				src = &guest_un;
			}
		}
	}

	socklen_t copy_len = orig_cap < full_len ? orig_cap : full_len;
	if (copy_len > 0)
		memcpy(dst_addr, src, copy_len);
	*dst_len = full_len;
}

static void translate_sockaddr_inplace(struct sockaddr *addr, socklen_t *addrlen, socklen_t orig_cap)
{
	if (!g_vfs_active || !addr || !addrlen || addr->sa_family != AF_UNIX ||
	    *addrlen <= (socklen_t)offsetof(struct sockaddr_un, sun_path))
		return;
	struct sockaddr_storage ss;
	memset(&ss, 0, sizeof(ss));
	socklen_t sslen = *addrlen < (socklen_t)sizeof(ss) ? *addrlen : (socklen_t)sizeof(ss);
	memcpy(&ss, addr, sslen);
	write_translated_sockaddr(&ss, sslen, addr, addrlen, orig_cap);
}

/* The guest runs a D-Bus for the Steam UI, but Android owns networking. libnm can
 * successfully create a client on that bus without a NetworkManager daemon. In
 * this case Steam waits for a state change that cannot arrive, even when its own
 * connection test succeeded. Report the absent service to the launcher only.
 * Keep normal libnm behaviour for an actual daemon, web helpers and games. */
void *nm_client_new_finish(void *result, void **error)
{
	/* steamclient may load libnm in a local scope. Resolve against its existing
	 * handle without adding a dependency or loading libnm into other programs. */
	void *nm = dlopen("libnm.so.0", RTLD_LAZY | RTLD_NOLOAD);
	void *(*finish)(void *, void **) = dlsym(nm ? nm : RTLD_NEXT, "nm_client_new_finish");
	void *client = finish ? finish(result, error) : NULL;
	if (nm && client && lunet_vfs_is_steam()) {
		int (*running)(void *) = dlsym(nm, "nm_client_get_nm_running");
		void (*unref)(void *) = dlsym(nm, "g_object_unref");
		uint32_t (*domain)(void) = dlsym(nm, "nm_client_error_quark");
		void (*set_error)(void **, uint32_t, int, const char *) = dlsym(nm, "g_set_error_literal");
		if (running && unref && domain && set_error && !running(client)) {
			enum { NM_CLIENT_ERROR_MANAGER_NOT_RUNNING = 1 };
			set_error(error, domain(), NM_CLIENT_ERROR_MANAGER_NOT_RUNNING,
				  "NetworkManager is not running in the Lunet guest");
			unref(client);
			client = NULL;
		}
	}
	if (nm)
		dlclose(nm);
	return client;
}

int connect(int sockfd, const struct sockaddr *addr, socklen_t addrlen)
{
	ensure_init();
	struct sockaddr_un tmp;
	socklen_t tmplen = 0;
	int dirfd = -1;
	if (rewrite_unix_sockaddr(addr, addrlen, true, &tmp, &tmplen, &dirfd, NULL, 0)) {
		int rc = r_connect(sockfd, (const struct sockaddr *)&tmp, tmplen);
		if (dirfd >= 0) {
			int saved = errno;
			close(dirfd);
			errno = saved;
		}
		return rc;
	}
	return r_connect(sockfd, addr, addrlen);
}

int bind(int sockfd, const struct sockaddr *addr, socklen_t addrlen)
{
	ensure_init();
	struct sockaddr_un tmp;
	socklen_t tmplen = 0;
	int dirfd = -1;
	char guest_norm[VFS_PATH_MAX];
	if (rewrite_unix_sockaddr(addr, addrlen, false, &tmp, &tmplen, &dirfd,
				  guest_norm, sizeof(guest_norm))) {
		int rc = r_bind(sockfd, (const struct sockaddr *)&tmp, tmplen);
		int saved = errno;
		if (rc == 0 && dirfd >= 0 && guest_norm[0])
			record_long_unix_bind(tmp.sun_path, guest_norm);
		if (dirfd >= 0)
			close(dirfd);
		errno = saved;
		return rc;
	}
	return r_bind(sockfd, addr, addrlen);
}

static int raw_accept4_call(int sockfd, struct sockaddr *addr, socklen_t *addrlen, int flags)
{
	if (r_accept4)
		return r_accept4(sockfd, addr, addrlen, flags);
#ifdef __NR_accept4
	return (int)syscall(__NR_accept4, sockfd, addr, addrlen, flags);
#else
	(void)sockfd;
	(void)addr;
	(void)addrlen;
	(void)flags;
	errno = ENOSYS;
	return -1;
#endif
}

static int vfs_accept4(int sockfd, struct sockaddr *addr, socklen_t *addrlen, int flags)
{
	if (!g_vfs_active || !addr || !addrlen || (int)*addrlen < 0)
		return raw_accept4_call(sockfd, addr, addrlen, flags);
	socklen_t orig_cap = *addrlen;
	if (orig_cap <= (socklen_t)sizeof(struct sockaddr_storage)) {
		struct sockaddr_storage ss;
		memset(&ss, 0, sizeof(ss));
		socklen_t sslen = sizeof(ss);
		int rc = raw_accept4_call(sockfd, (struct sockaddr *)&ss, &sslen, flags);
		if (rc >= 0)
			write_translated_sockaddr(&ss, sslen, addr, addrlen, orig_cap);
		return rc;
	}
	int rc = raw_accept4_call(sockfd, addr, addrlen, flags);
	if (rc >= 0)
		translate_sockaddr_inplace(addr, addrlen, orig_cap);
	return rc;
}

/* Android untrusted_app seccomp traps legacy __NR_accept(202) and only allows __NR_accept4(242).
 * Route accept() directly to accept4(..., 0) to eliminate SIGSYS trap overhead on socket loops. */
int accept(int sockfd, struct sockaddr *addr, socklen_t *addrlen)
{
	ensure_init();
	return vfs_accept4(sockfd, addr, addrlen, 0);
}

int accept4(int sockfd, struct sockaddr *addr, socklen_t *addrlen, int flags)
{
	ensure_init();
	return vfs_accept4(sockfd, addr, addrlen, flags);
}

int getsockname(int sockfd, struct sockaddr *addr, socklen_t *addrlen)
{
	ensure_init();
	if (!r_getsockname) {
		errno = ENOSYS;
		return -1;
	}
	if (!g_vfs_active || !addr || !addrlen || (int)*addrlen < 0)
		return r_getsockname(sockfd, addr, addrlen);
	socklen_t orig_cap = *addrlen;
	if (orig_cap <= (socklen_t)sizeof(struct sockaddr_storage)) {
		struct sockaddr_storage ss;
		memset(&ss, 0, sizeof(ss));
		socklen_t sslen = sizeof(ss);
		int rc = r_getsockname(sockfd, (struct sockaddr *)&ss, &sslen);
		if (rc == 0)
			write_translated_sockaddr(&ss, sslen, addr, addrlen, orig_cap);
		return rc;
	}
	int rc = r_getsockname(sockfd, addr, addrlen);
	if (rc == 0)
		translate_sockaddr_inplace(addr, addrlen, orig_cap);
	return rc;
}

int getpeername(int sockfd, struct sockaddr *addr, socklen_t *addrlen)
{
	ensure_init();
	if (!r_getpeername) {
		errno = ENOSYS;
		return -1;
	}
	if (!g_vfs_active || !addr || !addrlen || (int)*addrlen < 0)
		return r_getpeername(sockfd, addr, addrlen);
	socklen_t orig_cap = *addrlen;
	if (orig_cap <= (socklen_t)sizeof(struct sockaddr_storage)) {
		struct sockaddr_storage ss;
		memset(&ss, 0, sizeof(ss));
		socklen_t sslen = sizeof(ss);
		int rc = r_getpeername(sockfd, (struct sockaddr *)&ss, &sslen);
		if (rc == 0)
			write_translated_sockaddr(&ss, sslen, addr, addrlen, orig_cap);
		return rc;
	}
	int rc = r_getpeername(sockfd, addr, addrlen);
	if (rc == 0)
		translate_sockaddr_inplace(addr, addrlen, orig_cap);
	return rc;
}

ssize_t sendto(int sockfd, const void *buf, size_t len, int flags,
	       const struct sockaddr *dest_addr, socklen_t addrlen)
{
	ensure_init();
	if (!r_sendto) {
		errno = ENOSYS;
		return -1;
	}
	struct sockaddr_un tmp;
	socklen_t tmplen = 0;
	int dirfd = -1;
	if (dest_addr && rewrite_unix_sockaddr(dest_addr, addrlen, true, &tmp, &tmplen,
					       &dirfd, NULL, 0)) {
		ssize_t rc = r_sendto(sockfd, buf, len, flags, (const struct sockaddr *)&tmp, tmplen);
		if (dirfd >= 0) {
			int saved = errno;
			close(dirfd);
			errno = saved;
		}
		return rc;
	}
	return r_sendto(sockfd, buf, len, flags, dest_addr, addrlen);
}

ssize_t recvfrom(int sockfd, void *buf, size_t len, int flags,
		 struct sockaddr *src_addr, socklen_t *addrlen)
{
	ensure_init();
	if (!r_recvfrom) {
		errno = ENOSYS;
		return -1;
	}
	if (!g_vfs_active || !src_addr || !addrlen || (int)*addrlen < 0)
		return r_recvfrom(sockfd, buf, len, flags, src_addr, addrlen);
	socklen_t orig_cap = *addrlen;
	if (orig_cap <= (socklen_t)sizeof(struct sockaddr_storage)) {
		struct sockaddr_storage ss;
		memset(&ss, 0, sizeof(ss));
		socklen_t sslen = sizeof(ss);
		ssize_t rc = r_recvfrom(sockfd, buf, len, flags, (struct sockaddr *)&ss, &sslen);
		if (rc >= 0)
			write_translated_sockaddr(&ss, sslen, src_addr, addrlen, orig_cap);
		return rc;
	}
	ssize_t rc = r_recvfrom(sockfd, buf, len, flags, src_addr, addrlen);
	if (rc >= 0)
		translate_sockaddr_inplace(src_addr, addrlen, orig_cap);
	return rc;
}

ssize_t sendmsg(int sockfd, const struct msghdr *msg, int flags)
{
	ensure_init();
	if (!r_sendmsg) {
		errno = ENOSYS;
		return -1;
	}
	if (g_vfs_active && msg && msg->msg_name &&
	    msg->msg_namelen > (socklen_t)offsetof(struct sockaddr_un, sun_path)) {
		struct sockaddr_un tmp;
		socklen_t tmplen = 0;
		int dirfd = -1;
		if (rewrite_unix_sockaddr((const struct sockaddr *)msg->msg_name,
					  msg->msg_namelen, true, &tmp, &tmplen,
					  &dirfd, NULL, 0)) {
			struct msghdr local_msg = *msg;
			local_msg.msg_name = &tmp;
			local_msg.msg_namelen = tmplen;
			ssize_t rc = r_sendmsg(sockfd, &local_msg, flags);
			if (dirfd >= 0) {
				int saved = errno;
				close(dirfd);
				errno = saved;
			}
			return rc;
		}
	}
	return r_sendmsg(sockfd, msg, flags);
}

ssize_t recvmsg(int sockfd, struct msghdr *msg, int flags)
{
	ensure_init();
	if (!r_recvmsg) {
		errno = ENOSYS;
		return -1;
	}
	if (!g_vfs_active || !msg || !msg->msg_name || msg->msg_namelen == 0)
		return r_recvmsg(sockfd, msg, flags);
	socklen_t orig_cap = msg->msg_namelen;
	if (orig_cap <= (socklen_t)sizeof(struct sockaddr_storage)) {
		struct msghdr local_msg = *msg;
		struct sockaddr_storage ss;
		memset(&ss, 0, sizeof(ss));
		local_msg.msg_name = &ss;
		local_msg.msg_namelen = sizeof(ss);
		ssize_t rc = r_recvmsg(sockfd, &local_msg, flags);
		msg->msg_controllen = local_msg.msg_controllen;
		msg->msg_flags = local_msg.msg_flags;
		if (rc >= 0)
			write_translated_sockaddr(&ss, local_msg.msg_namelen,
						  (struct sockaddr *)msg->msg_name,
						  &msg->msg_namelen, orig_cap);
		return rc;
	}
	ssize_t rc = r_recvmsg(sockfd, msg, flags);
	if (rc >= 0)
		translate_sockaddr_inplace((struct sockaddr *)msg->msg_name,
					   &msg->msg_namelen, orig_cap);
	return rc;
}

int execve(const char *pathname, char *const argv[], char *const envp[])
{
	ensure_init();
	if (!g_vfs_active)
		return r_execve(pathname, argv, envp);
	return exec_via_vfs(pathname, argv, envp);
}

int execveat(int dirfd, const char *pathname, char *const argv[], char *const envp[], int flags)
{
	ensure_init();
	if (!g_vfs_active || (flags & AT_EMPTY_PATH))
		return r_execveat(dirfd, pathname, argv, envp, flags);
	char guest_path[VFS_PATH_MAX];
	if (pathname && pathname[0] != '/') {
		char base[VFS_PATH_MAX];
		if (get_base_guest_dir(dirfd, base, sizeof(base)) &&
		    snprintf(guest_path, sizeof(guest_path), "%s/%s",
			     (strcmp(base, "/") == 0) ? "" : base, pathname) < (int)sizeof(guest_path)) {
			return exec_via_vfs(guest_path, argv, envp);
		}
	}
	return exec_via_vfs(pathname, argv, envp);
}

static bool resolve_soname_in_ld_path(const char *soname, char *host_out, size_t out_sz)
{
	if (!soname || !soname[0] || strchr(soname, '/') != NULL)
		return false;
	const char *ldp = getenv("LD_LIBRARY_PATH");
	if (!ldp || !ldp[0])
		return false;
	const char *p = ldp;
	while (*p) {
		const char *colon = strchr(p, ':');
		size_t dlen = colon ? (size_t)(colon - p) : strlen(p);
		if (dlen > 0 && dlen < VFS_PATH_MAX) {
			char cand[VFS_PATH_MAX];
			int n = snprintf(cand, sizeof(cand), "%.*s/%s", (int)dlen, p, soname);
			if (n > 0 && (size_t)n < sizeof(cand) &&
			    vfs_translate(AT_FDCWD, cand, true, host_out, out_sz) &&
			    raw_faccessat(AT_FDCWD, host_out, R_OK) == 0)
				return true;
		}
		if (!colon)
			break;
		p = colon + 1;
	}
	return false;
}

/* Fallback only after r_dlopen(bare_soname) fails: NativeDirect relies on
 * ld.so --library-path (e.g. /run/lunet/egl-hexp, /opt/steam/steamrtarm64) and
 * DT_RUNPATH/$ORIGIN, which MUST take precedence over /usr/lib. */
static bool resolve_soname_in_std_dirs(const char *soname, char *host_out, size_t out_sz)
{
	if (!soname || !soname[0] || strchr(soname, '/') != NULL)
		return false;
	static const char *const k_std_lib_dirs[] = {
		"/usr/lib/aarch64-linux-gnu",
		"/lib/aarch64-linux-gnu",
		"/usr/lib",
		"/lib",
	};
	for (size_t i = 0; i < sizeof(k_std_lib_dirs) / sizeof(k_std_lib_dirs[0]); i++) {
		char cand[VFS_PATH_MAX];
		int n = snprintf(cand, sizeof(cand), "%s/%s", k_std_lib_dirs[i], soname);
		if (n > 0 && (size_t)n < sizeof(cand) &&
		    vfs_translate(AT_FDCWD, cand, true, host_out, out_sz) &&
		    raw_faccessat(AT_FDCWD, host_out, R_OK) == 0)
			return true;
	}
	return false;
}

void *dlopen(const char *filename, int flags)
{
	ensure_init();
	if (g_vfs_active && filename && filename[0]) {
		char host[VFS_PATH_MAX];
		if (strchr(filename, '/') != NULL) {
			if (vfs_translate(AT_FDCWD, filename, true, host, sizeof(host)))
				return r_dlopen(host, flags);
		} else {
			if (flags & RTLD_NOLOAD) {
				void *loaded = r_dlopen(filename, flags);
				if (loaded)
					return loaded;
			}
			if (resolve_soname_in_ld_path(filename, host, sizeof(host)))
				return r_dlopen(host, flags);
			void *h = r_dlopen(filename, flags);
			if (h)
				return h;
			if (resolve_soname_in_std_dirs(filename, host, sizeof(host)))
				return r_dlopen(host, flags);
			return NULL;
		}
	}
	return r_dlopen(filename, flags);
}

void *dlmopen(Lmid_t lmid, const char *filename, int flags)
{
	ensure_init();
	if (!r_dlmopen)
		return NULL;
	if (g_vfs_active && filename && filename[0]) {
		char host[VFS_PATH_MAX];
		if (strchr(filename, '/') != NULL) {
			if (vfs_translate(AT_FDCWD, filename, true, host, sizeof(host)))
				return r_dlmopen(lmid, host, flags);
		} else {
			if (flags & RTLD_NOLOAD) {
				void *loaded = r_dlmopen(lmid, filename, flags);
				if (loaded)
					return loaded;
			}
			if (resolve_soname_in_ld_path(filename, host, sizeof(host)))
				return r_dlmopen(lmid, host, flags);
			void *h = r_dlmopen(lmid, filename, flags);
			if (h)
				return h;
			if (resolve_soname_in_std_dirs(filename, host, sizeof(host)))
				return r_dlmopen(lmid, host, flags);
			return NULL;
		}
	}
	return r_dlmopen(lmid, filename, flags);
}

extern char **environ;

int execv(const char *pathname, char *const argv[])
{
	return execve(pathname, argv, environ);
}

int execvpe(const char *file, char *const argv[], char *const envp[])
{
	ensure_init();
	if (!g_vfs_active)
		return r_execve(file, argv, envp);
	if (file && strchr(file, '/') != NULL)
		return exec_via_vfs(file, argv, envp);
	char resolved[VFS_PATH_MAX];
	if (resolve_in_guest_path(file, envp, resolved, sizeof(resolved)))
		return exec_via_vfs(resolved, argv, envp);
	errno = ENOENT;
	return -1;
}

int execvp(const char *file, char *const argv[])
{
	return execvpe(file, argv, environ);
}

int execl(const char *pathname, const char *arg, ...)
{
	va_list ap;
	size_t cap = 16, n = 0;
	char **argv = calloc(cap, sizeof(char *));
	if (!argv) {
		errno = ENOMEM;
		return -1;
	}
	argv[n++] = (char *)arg;
	va_start(ap, arg);
	while (arg) {
		char *next = va_arg(ap, char *);
		if (n + 1 >= cap) {
			cap *= 2;
			char **tmp = realloc(argv, cap * sizeof(char *));
			if (!tmp) {
				va_end(ap);
				free(argv);
				errno = ENOMEM;
				return -1;
			}
			argv = tmp;
		}
		argv[n++] = next;
		if (!next)
			break;
	}
	va_end(ap);
	int rc = execve(pathname, argv, environ);
	int saved = errno;
	free(argv);
	errno = saved;
	return rc;
}

int execlp(const char *file, const char *arg, ...)
{
	va_list ap;
	size_t cap = 16, n = 0;
	char **argv = calloc(cap, sizeof(char *));
	if (!argv) {
		errno = ENOMEM;
		return -1;
	}
	argv[n++] = (char *)arg;
	va_start(ap, arg);
	while (arg) {
		char *next = va_arg(ap, char *);
		if (n + 1 >= cap) {
			cap *= 2;
			char **tmp = realloc(argv, cap * sizeof(char *));
			if (!tmp) {
				va_end(ap);
				free(argv);
				errno = ENOMEM;
				return -1;
			}
			argv = tmp;
		}
		argv[n++] = next;
		if (!next)
			break;
	}
	va_end(ap);
	int rc = execvpe(file, argv, environ);
	int saved = errno;
	free(argv);
	errno = saved;
	return rc;
}

int execle(const char *pathname, const char *arg, ...)
{
	va_list ap;
	size_t cap = 16, n = 0;
	char **argv = calloc(cap, sizeof(char *));
	if (!argv) {
		errno = ENOMEM;
		return -1;
	}
	argv[n++] = (char *)arg;
	va_start(ap, arg);
	if (arg) {
		for (;;) {
			char *next = va_arg(ap, char *);
			if (n + 1 >= cap) {
				cap *= 2;
				char **tmp = realloc(argv, cap * sizeof(char *));
				if (!tmp) {
					va_end(ap);
					free(argv);
					errno = ENOMEM;
					return -1;
				}
				argv = tmp;
			}
			argv[n++] = next;
			if (!next)
				break;
		}
	}
	char *const *envp = va_arg(ap, char *const *);
	va_end(ap);
	int rc = execve(pathname, argv, envp);
	int saved = errno;
	free(argv);
	errno = saved;
	return rc;
}

int posix_spawn(pid_t *pid, const char *path,
		const posix_spawn_file_actions_t *file_actions,
		const posix_spawnattr_t *attrp,
		char *const argv[], char *const envp[])
{
	ensure_init();
	if (!g_vfs_active)
		return r_posix_spawn(pid, path, file_actions, attrp, argv, envp);
	return spawn_via_vfs(pid, path, file_actions, attrp, argv, envp);
}

int posix_spawnp(pid_t *pid, const char *file,
		 const posix_spawn_file_actions_t *file_actions,
		 const posix_spawnattr_t *attrp,
		 char *const argv[], char *const envp[])
{
	ensure_init();
	if (!g_vfs_active)
		return r_posix_spawnp(pid, file, file_actions, attrp, argv, envp);
	if (file && strchr(file, '/') != NULL)
		return spawn_via_vfs(pid, file, file_actions, attrp, argv, envp);
	char resolved[VFS_PATH_MAX];
	if (resolve_in_guest_path(file, envp, resolved, sizeof(resolved)))
		return spawn_via_vfs(pid, resolved, file_actions, attrp, argv, envp);
	return ENOENT;
}

/* ---- Temp dir/file creation (mkdtemp / mkstemp* / mkostemp*) ----
 * glibc's __gen_tempname uses internal non-PLT __mkdir/__open, bypassing LD_PRELOAD.
 * Translate the template to host space, invoke real mkdtemp/mkostemps, then copy the
 * 6 generated random characters back into the caller's guest template buffer. */

char *mkdtemp(char *tmpl)
{
	ensure_init();
	if (!g_vfs_active || !tmpl)
		return r_mkdtemp ? r_mkdtemp(tmpl) : NULL;
	size_t tlen = strlen(tmpl);
	if (tlen < 6 || strcmp(tmpl + tlen - 6, "XXXXXX") != 0) {
		errno = EINVAL;
		return NULL;
	}
	char host[VFS_PATH_MAX];
	if (!vfs_translate(AT_FDCWD, tmpl, false, host, sizeof(host)))
		return r_mkdtemp ? r_mkdtemp(tmpl) : NULL;
	size_t hlen = strlen(host);
	if (hlen < 6 || strcmp(host + hlen - 6, "XXXXXX") != 0)
		return r_mkdtemp ? r_mkdtemp(tmpl) : NULL;
	if (!r_mkdtemp || !r_mkdtemp(host))
		return NULL;
	memcpy(tmpl + tlen - 6, host + hlen - 6, 6);
	return tmpl;
}

static int vfs_mkostemps(char *tmpl, int suffixlen, int flags)
{
	ensure_init();
	if (!g_vfs_active || !tmpl) {
		if (r_mkostemps)
			return r_mkostemps(tmpl, suffixlen, flags);
		if (suffixlen == 0 && flags == 0 && r_mkstemp)
			return r_mkstemp(tmpl);
		errno = ENOSYS;
		return -1;
	}
	size_t tlen = strlen(tmpl);
	if (suffixlen < 0 || (size_t)suffixlen + 6u > tlen ||
	    memcmp(tmpl + tlen - (size_t)suffixlen - 6u, "XXXXXX", 6) != 0) {
		errno = EINVAL;
		return -1;
	}
	char host[VFS_PATH_MAX];
	if (!vfs_translate(AT_FDCWD, tmpl, false, host, sizeof(host)))
		return r_mkostemps ? r_mkostemps(tmpl, suffixlen, flags) : -1;
	size_t hlen = strlen(host);
	if ((size_t)suffixlen + 6u > hlen ||
	    memcmp(host + hlen - (size_t)suffixlen - 6u, "XXXXXX", 6) != 0)
		return r_mkostemps ? r_mkostemps(tmpl, suffixlen, flags) : -1;
	int fd = r_mkostemps ? r_mkostemps(host, suffixlen, flags) : -1;
	if (fd >= 0)
		memcpy(tmpl + tlen - (size_t)suffixlen - 6u,
		       host + hlen - (size_t)suffixlen - 6u, 6);
	return fd;
}

int mkstemp(char *tmpl) { return vfs_mkostemps(tmpl, 0, 0); }
int mkstemp64(char *tmpl) { return vfs_mkostemps(tmpl, 0, 0); }
int mkostemp(char *tmpl, int flags) { return vfs_mkostemps(tmpl, 0, flags); }
int mkostemp64(char *tmpl, int flags) { return vfs_mkostemps(tmpl, 0, flags); }
int mkstemps(char *tmpl, int suffixlen) { return vfs_mkostemps(tmpl, suffixlen, 0); }
int mkstemps64(char *tmpl, int suffixlen) { return vfs_mkostemps(tmpl, suffixlen, 0); }
int mkostemps(char *tmpl, int suffixlen, int flags) { return vfs_mkostemps(tmpl, suffixlen, flags); }
int mkostemps64(char *tmpl, int suffixlen, int flags) { return vfs_mkostemps(tmpl, suffixlen, flags); }

/* ---- Shell execution (system / popen / pclose) ----
 * glibc's system()/popen() invoke internal non-PLT __posix_spawn("/bin/sh", ...),
 * which on Android executes host bionic /system/bin/sh with glibc LD_PRELOAD and crashes.
 * Route through guest /bin/sh via spawn_via_vfs/exec_via_vfs instead. */

#define VFS_MAX_POPEN 64
struct vfs_popen_entry {
	FILE *fp;
	pid_t pid;
};
static pthread_mutex_t g_popen_mtx = PTHREAD_MUTEX_INITIALIZER;
static struct vfs_popen_entry g_popens[VFS_MAX_POPEN];

int system(const char *command)
{
	ensure_init();
	if (!g_vfs_active)
		return r_system ? r_system(command) : -1;
	if (!command)
		return 1;
	char *argv[] = { "sh", "-c", (char *)command, NULL };
	pid_t pid = -1;
	int err = spawn_via_vfs(&pid, "/bin/sh", NULL, NULL, argv, environ);
	if (err != 0) {
		errno = err;
		return -1;
	}
	int status = 0;
	while (waitpid(pid, &status, 0) < 0) {
		if (errno != EINTR)
			return -1;
	}
	return status;
}

FILE *popen(const char *command, const char *type)
{
	ensure_init();
	if (!g_vfs_active)
		return r_popen ? r_popen(command, type) : NULL;
	if (!command || !type || (type[0] != 'r' && type[0] != 'w')) {
		errno = EINVAL;
		return NULL;
	}
	bool reading = (type[0] == 'r');
	bool cloexec = (strchr(type, 'e') != NULL);
	int pfd[2];
	if (pipe2(pfd, O_CLOEXEC) != 0)
		return NULL;

	pid_t pid = fork();
	if (pid < 0) {
		int saved = errno;
		close(pfd[0]);
		close(pfd[1]);
		errno = saved;
		return NULL;
	}
	if (pid == 0) {
		if (reading) {
			dup2(pfd[1], STDOUT_FILENO);
		} else {
			dup2(pfd[0], STDIN_FILENO);
		}
		close(pfd[0]);
		close(pfd[1]);
		char *argv[] = { "sh", "-c", (char *)command, NULL };
		exec_via_vfs("/bin/sh", argv, environ);
		_exit(127);
	}

	int keep_fd = reading ? pfd[0] : pfd[1];
	close(reading ? pfd[1] : pfd[0]);
	if (!cloexec) {
		int fl = fcntl(keep_fd, F_GETFD);
		if (fl >= 0)
			(void)fcntl(keep_fd, F_SETFD, fl & ~FD_CLOEXEC);
	}
	FILE *fp = fdopen(keep_fd, reading ? "r" : "w");
	if (!fp) {
		int saved = errno;
		close(keep_fd);
		while (waitpid(pid, NULL, 0) < 0 && errno == EINTR) {}
		errno = saved;
		return NULL;
	}

	pthread_mutex_lock(&g_popen_mtx);
	for (int i = 0; i < VFS_MAX_POPEN; i++) {
		if (!g_popens[i].fp) {
			g_popens[i].fp = fp;
			g_popens[i].pid = pid;
			break;
		}
	}
	pthread_mutex_unlock(&g_popen_mtx);
	return fp;
}

int pclose(FILE *stream)
{
	ensure_init();
	if (!g_vfs_active)
		return r_pclose ? r_pclose(stream) : -1;
	pid_t pid = -1;
	pthread_mutex_lock(&g_popen_mtx);
	for (int i = 0; i < VFS_MAX_POPEN; i++) {
		if (g_popens[i].fp == stream) {
			pid = g_popens[i].pid;
			g_popens[i].fp = NULL;
			g_popens[i].pid = 0;
			break;
		}
	}
	pthread_mutex_unlock(&g_popen_mtx);
	if (pid <= 0)
		return r_pclose ? r_pclose(stream) : -1;
	fclose(stream);
	int status = 0;
	while (waitpid(pid, &status, 0) < 0) {
		if (errno != EINTR)
			return -1;
	}
	return status;
}

/* ---- Clean-room VFS-backed NSS (/etc/passwd and /etc/group) ----
 * glibc's NSS files backend opens /etc/passwd and /etc/group via internal non-PLT syscalls,
 * bypassing LD_PRELOAD VFS translation. Reading VFS-translated /etc/passwd and /etc/group
 * directly ensures getpw*()/getgr*() resolve guest accounts without Android host leakage. */

static bool copy_nss_str(char *buf, size_t buflen, size_t *pos, const char *src, char **dst_out)
{
	size_t len = strlen(src);
	if (len + 1u > buflen - *pos)
		return false;
	*dst_out = buf + *pos;
	memcpy(*dst_out, src, len + 1u);
	*pos += len + 1u;
	return true;
}

static bool parse_u32_id(const char *s, unsigned long *out)
{
	if (!s || !s[0] || !isdigit((unsigned char)s[0]))
		return false;
	char *end = NULL;
	errno = 0;
	unsigned long v = strtoul(s, &end, 10);
	if (errno != 0 || !end || *end != '\0')
		return false;
	*out = v;
	return true;
}

static int vfs_lookup_passwd(bool by_uid, uid_t want_uid, const char *want_name,
			     struct passwd *pwd, char *buf, size_t buflen,
			     struct passwd **result, bool *file_opened)
{
	*file_opened = false;
	if (result)
		*result = NULL;
	if (!pwd || (!buf && buflen > 0) || !result)
		return EINVAL;
	if (!by_uid && !want_name) {
		*file_opened = true;
		return 0;
	}
	char host[VFS_PATH_MAX];
	if (!vfs_translate(AT_FDCWD, "/etc/passwd", true, host, sizeof(host)))
		return 0;
	FILE *fp = r_fopen ? r_fopen(host, "re") : NULL;
	if (!fp)
		return 0;
	*file_opened = true;

	char *line = NULL;
	size_t cap = 0;
	ssize_t nread;
	int ret = 0;
	while ((nread = getline(&line, &cap, fp)) != -1) {
		while (nread > 0 && (line[nread - 1] == '\n' || line[nread - 1] == '\r'))
			line[--nread] = '\0';
		char *p = line;
		while (*p == ' ' || *p == '\t')
			p++;
		if (!*p || *p == '#')
			continue;

		char *fields[7];
		int nf = 0;
		fields[nf++] = p;
		for (char *q = p; *q && nf < 7; q++) {
			if (*q == ':') {
				*q = '\0';
				fields[nf++] = q + 1;
			}
		}
		if (nf < 7)
			continue;

		unsigned long uid_val = 0, gid_val = 0;
		if (!parse_u32_id(fields[2], &uid_val) || !parse_u32_id(fields[3], &gid_val))
			continue;

		bool match = by_uid ? ((uid_t)uid_val == want_uid)
				    : (strcmp(fields[0], want_name) == 0);
		if (!match)
			continue;

		size_t pos = 0;
		if (!copy_nss_str(buf, buflen, &pos, fields[0], &pwd->pw_name) ||
		    !copy_nss_str(buf, buflen, &pos, fields[1], &pwd->pw_passwd) ||
		    !copy_nss_str(buf, buflen, &pos, fields[4], &pwd->pw_gecos) ||
		    !copy_nss_str(buf, buflen, &pos, fields[5], &pwd->pw_dir) ||
		    !copy_nss_str(buf, buflen, &pos, fields[6], &pwd->pw_shell)) {
			ret = ERANGE;
			break;
		}
		pwd->pw_uid = (uid_t)uid_val;
		pwd->pw_gid = (gid_t)gid_val;
		*result = pwd;
		ret = 0;
		break;
	}
	free(line);
	fclose(fp);
	return ret;
}

static int vfs_lookup_group(bool by_gid, gid_t want_gid, const char *want_name,
			    struct group *grp, char *buf, size_t buflen,
			    struct group **result, bool *file_opened)
{
	*file_opened = false;
	if (result)
		*result = NULL;
	if (!grp || (!buf && buflen > 0) || !result)
		return EINVAL;
	if (!by_gid && !want_name) {
		*file_opened = true;
		return 0;
	}
	char host[VFS_PATH_MAX];
	if (!vfs_translate(AT_FDCWD, "/etc/group", true, host, sizeof(host)))
		return 0;
	FILE *fp = r_fopen ? r_fopen(host, "re") : NULL;
	if (!fp)
		return 0;
	*file_opened = true;

	char *line = NULL;
	size_t cap = 0;
	ssize_t nread;
	int ret = 0;
	while ((nread = getline(&line, &cap, fp)) != -1) {
		while (nread > 0 && (line[nread - 1] == '\n' || line[nread - 1] == '\r'))
			line[--nread] = '\0';
		char *p = line;
		while (*p == ' ' || *p == '\t')
			p++;
		if (!*p || *p == '#')
			continue;

		char *fields[4];
		int nf = 0;
		fields[nf++] = p;
		for (char *q = p; *q && nf < 4; q++) {
			if (*q == ':') {
				*q = '\0';
				fields[nf++] = q + 1;
			}
		}
		if (nf < 4)
			continue;

		unsigned long gid_val = 0;
		if (!parse_u32_id(fields[2], &gid_val))
			continue;

		bool match = by_gid ? ((gid_t)gid_val == want_gid)
				    : (strcmp(fields[0], want_name) == 0);
		if (!match)
			continue;

		/* Count non-empty comma-separated members. */
		size_t nmem = 0;
		for (const char *m = fields[3]; *m; ) {
			while (*m == ',' || *m == ' ' || *m == '\t')
				m++;
			if (!*m)
				break;
			nmem++;
			while (*m && *m != ',')
				m++;
		}

		uintptr_t base = (uintptr_t)buf;
		uintptr_t aligned = (base + sizeof(char *) - 1u) & ~(uintptr_t)(sizeof(char *) - 1u);
		size_t pad = (size_t)(aligned - base);
		size_t ptrs_sz = (nmem + 1u) * sizeof(char *);
		if (pad > buflen || ptrs_sz > buflen - pad) {
			ret = ERANGE;
			break;
		}
		char **mem_arr = (char **)aligned;
		size_t pos = pad + ptrs_sz;

		if (!copy_nss_str(buf, buflen, &pos, fields[0], &grp->gr_name) ||
		    !copy_nss_str(buf, buflen, &pos, fields[1], &grp->gr_passwd)) {
			ret = ERANGE;
			break;
		}
		size_t mi = 0;
		char *m = fields[3];
		bool mem_oom = false;
		while (*m) {
			while (*m == ',' || *m == ' ' || *m == '\t')
				m++;
			if (!*m)
				break;
			char *ms = m;
			while (*m && *m != ',')
				m++;
			char *me = m;
			if (*m == ',')
				*m++ = '\0';
			while (me > ms && (me[-1] == ' ' || me[-1] == '\t'))
				*--me = '\0';
			if (!*ms)
				continue;
			if (!copy_nss_str(buf, buflen, &pos, ms, &mem_arr[mi])) {
				mem_oom = true;
				break;
			}
			mi++;
		}
		if (mem_oom) {
			ret = ERANGE;
			break;
		}
		mem_arr[mi] = NULL;
		grp->gr_gid = (gid_t)gid_val;
		grp->gr_mem = mem_arr;
		*result = grp;
		ret = 0;
		break;
	}
	free(line);
	fclose(fp);
	return ret;
}

int getpwuid_r(uid_t uid, struct passwd *pwd, char *buf, size_t buflen, struct passwd **result)
{
	ensure_init();
	if (g_vfs_active) {
		bool opened = false;
		int rc = vfs_lookup_passwd(true, uid, NULL, pwd, buf, buflen, result, &opened);
		if (opened)
			return rc;
	}
	return r_getpwuid_r ? r_getpwuid_r(uid, pwd, buf, buflen, result) : ENOSYS;
}

int getpwnam_r(const char *name, struct passwd *pwd, char *buf, size_t buflen, struct passwd **result)
{
	ensure_init();
	if (g_vfs_active) {
		bool opened = false;
		int rc = vfs_lookup_passwd(false, 0, name, pwd, buf, buflen, result, &opened);
		if (opened)
			return rc;
	}
	return r_getpwnam_r ? r_getpwnam_r(name, pwd, buf, buflen, result) : ENOSYS;
}

struct passwd *getpwuid(uid_t uid)
{
	ensure_init();
	if (g_vfs_active) {
		static _Thread_local struct passwd tl_pwd;
		static _Thread_local char tl_buf[4096];
		struct passwd *res = NULL;
		bool opened = false;
		int rc = vfs_lookup_passwd(true, uid, NULL, &tl_pwd, tl_buf, sizeof(tl_buf),
					   &res, &opened);
		if (opened) {
			if (rc != 0) {
				errno = rc;
				return NULL;
			}
			return res;
		}
	}
	return r_getpwuid ? r_getpwuid(uid) : NULL;
}

struct passwd *getpwnam(const char *name)
{
	ensure_init();
	if (g_vfs_active) {
		static _Thread_local struct passwd tl_pwd;
		static _Thread_local char tl_buf[4096];
		struct passwd *res = NULL;
		bool opened = false;
		int rc = vfs_lookup_passwd(false, 0, name, &tl_pwd, tl_buf, sizeof(tl_buf),
					   &res, &opened);
		if (opened) {
			if (rc != 0) {
				errno = rc;
				return NULL;
			}
			return res;
		}
	}
	return r_getpwnam ? r_getpwnam(name) : NULL;
}

int getgrgid_r(gid_t gid, struct group *grp, char *buf, size_t buflen, struct group **result)
{
	ensure_init();
	if (g_vfs_active) {
		bool opened = false;
		int rc = vfs_lookup_group(true, gid, NULL, grp, buf, buflen, result, &opened);
		if (opened)
			return rc;
	}
	return r_getgrgid_r ? r_getgrgid_r(gid, grp, buf, buflen, result) : ENOSYS;
}

int getgrnam_r(const char *name, struct group *grp, char *buf, size_t buflen, struct group **result)
{
	ensure_init();
	if (g_vfs_active) {
		bool opened = false;
		int rc = vfs_lookup_group(false, 0, name, grp, buf, buflen, result, &opened);
		if (opened)
			return rc;
	}
	return r_getgrnam_r ? r_getgrnam_r(name, grp, buf, buflen, result) : ENOSYS;
}

struct group *getgrgid(gid_t gid)
{
	ensure_init();
	if (g_vfs_active) {
		static _Thread_local struct group tl_grp;
		static _Thread_local char tl_buf[8192];
		struct group *res = NULL;
		bool opened = false;
		int rc = vfs_lookup_group(true, gid, NULL, &tl_grp, tl_buf, sizeof(tl_buf),
					  &res, &opened);
		if (opened) {
			if (rc != 0) {
				errno = rc;
				return NULL;
			}
			return res;
		}
	}
	return r_getgrgid ? r_getgrgid(gid) : NULL;
}

struct group *getgrnam(const char *name)
{
	ensure_init();
	if (g_vfs_active) {
		static _Thread_local struct group tl_grp;
		static _Thread_local char tl_buf[8192];
		struct group *res = NULL;
		bool opened = false;
		int rc = vfs_lookup_group(false, 0, name, &tl_grp, tl_buf, sizeof(tl_buf),
					  &res, &opened);
		if (opened) {
			if (rc != 0) {
				errno = rc;
				return NULL;
			}
			return res;
		}
	}
	return r_getgrnam ? r_getgrnam(name) : NULL;
}

/* ---- Internal helpers shared with sysvipc.c and dns_vfs.c ---- */

bool lunet_vfs_is_active(void)
{
	ensure_init();
	return g_vfs_active;
}

bool lunet_vfs_is_steam(void)
{
	return lunet_vfs_is_active() && !strcmp(g_self_exe, "/opt/steam/steamrtarm64/steam");
}

bool lunet_vfs_translate_guest(int dirfd, const char *path, bool follow_last,
			       char *host_out, size_t out_sz)
{
	ensure_init();
	return vfs_translate(dirfd, path, follow_last, host_out, out_sz);
}

int lunet_vfs_raw_openat(int dirfd, const char *host_path, int flags, mode_t mode)
{
	ensure_init();
	return r_openat(dirfd, host_path, flags, mode);
}

FILE *lunet_vfs_raw_fopen(const char *host_path, const char *mode)
{
	ensure_init();
	return r_fopen ? r_fopen(host_path, mode) : NULL;
}

int lunet_vfs_raw_unlinkat(int dirfd, const char *host_path, int flags)
{
	ensure_init();
	return r_unlinkat(dirfd, host_path, flags);
}

int lunet_vfs_raw_mkdirat(int dirfd, const char *host_path, mode_t mode)
{
	ensure_init();
	return r_mkdirat(dirfd, host_path, mode);
}

int lunet_vfs_raw_fstatat(int dirfd, const char *host_path, struct stat *st, int flags)
{
	ensure_init();
	return r_fstatat(dirfd, host_path, st, flags);
}

/* Android /system/fonts read-only bind-mounts deny flock(LOCK_SH) under SELinux with EACCES
 * (errno 13), spamming Wine/fontconfig. Only downgrade LOCK_SH / LOCK_UN EACCES|EPERM; LOCK_EX
 * errors continue to propagate faithfully. */
int flock(int fd, int operation)
{
	ensure_init();
	int rc = r_flock ? r_flock(fd, operation) : (int)syscall(__NR_flock, fd, operation);
	if (rc < 0) {
		int saved = errno;
		int lock_kind = operation & (LOCK_SH | LOCK_EX | LOCK_UN);
		if ((saved == EACCES || saved == EPERM) &&
		    (lock_kind == LOCK_SH || lock_kind == LOCK_UN)) {
			errno = 0;
			return 0;
		}
		errno = saved;
	}
	return rc;
}
