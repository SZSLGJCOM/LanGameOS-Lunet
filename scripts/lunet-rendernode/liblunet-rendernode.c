/* liblunet-rendernode.so
 *
 * aarch64 glibc LD_PRELOAD for the virtual /dev/dri/renderD128 node.
 * Intercepts only that path (and fds obtained from it). Every other
 * symbol is forwarded to RTLD_NEXT so liblunet-evdev.so still works
 * when this library is placed first in LD_PRELOAD.
 *
 * Implements a minimal DRM userspace stub: VERSION, GET_CAP, SET_VERSION,
 * GET_UNIQUE, GEM_CLOSE, PRIME HANDLE<->FD. drmGetVersion name is "lunet".
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <sys/types.h>
#include <unistd.h>

#include <drm.h>

#ifndef DRM_CAP_PRIME
#define DRM_CAP_PRIME 0x5
#endif
#ifndef DRM_PRIME_CAP_IMPORT
#define DRM_PRIME_CAP_IMPORT 0x1
#endif
#ifndef DRM_PRIME_CAP_EXPORT
#define DRM_PRIME_CAP_EXPORT 0x2
#endif
#ifndef DRM_CAP_DUMB_BUFFER
#define DRM_CAP_DUMB_BUFFER 0x1
#endif
#ifndef DRM_CAP_ADDFB2_MODIFIERS
#define DRM_CAP_ADDFB2_MODIFIERS 0x10
#endif
#ifndef DRM_CAP_SYNCOBJ
#define DRM_CAP_SYNCOBJ 0x13
#endif
#ifndef DRM_CAP_SYNCOBJ_TIMELINE
#define DRM_CAP_SYNCOBJ_TIMELINE 0x14
#endif
#ifndef DRM_CAP_TIMESTAMP_MONOTONIC
#define DRM_CAP_TIMESTAMP_MONOTONIC 0x6
#endif

#define DRIVER_NAME "lunet"
#define DRIVER_DATE "20261111"
#define DRIVER_DESC "Lunet virtual render node"
#define GUEST_NODE "/dev/dri/renderD128"
#define LOG_PATH "/run/lunet/lunet-rendernode.log"
#define RENDER_MAJOR 226
#define RENDER_MINOR 128
#define MAX_FDS 64
#define MAX_GEM 64

static int g_our_fds[MAX_FDS];
static int g_n_fds;
static int g_gem_fd[MAX_GEM]; /* 0 = free; index+1 is handle */
static int g_gem_inited;

static void rn_log(const char *fmt, ...)
{
	va_list ap;
	char buf[512];
	va_start(ap, fmt);
	vsnprintf(buf, sizeof(buf), fmt, ap);
	va_end(ap);
	fprintf(stderr, "lunet-rendernode: %s\n", buf);
	int fd = open(LOG_PATH, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644);
	if (fd >= 0) {
		dprintf(fd, "lunet-rendernode: %s\n", buf);
		close(fd);
	}
}

static void *(*real_dlsym)(void *, const char *);

static void *load_next(const char *name)
{
	if (!real_dlsym)
		real_dlsym = dlvsym(RTLD_NEXT, "dlsym", "GLIBC_2.17");
	if (!real_dlsym)
		real_dlsym = (void *(*)(void *, const char *))dlsym(RTLD_NEXT, "dlsym");
	/* Prefer RTLD_NEXT directly; avoid recursing into our dlsym. */
	return dlsym(RTLD_NEXT, name);
}

#define REAL(fn, name, typ) \
	static typ real_##fn; \
	if (!real_##fn) { \
		real_##fn = (typ)load_next(name); \
		if (!real_##fn) { errno = ENOSYS; return (int)(intptr_t)-1; } \
	}

static void gem_init(void)
{
	if (g_gem_inited)
		return;
	for (int i = 0; i < MAX_GEM; i++)
		g_gem_fd[i] = -1;
	g_gem_inited = 1;
}

static bool is_our_fd(int fd)
{
	if (fd < 0)
		return false;
	for (int i = 0; i < g_n_fds; i++) {
		if (g_our_fds[i] == fd)
			return true;
	}
	return false;
}

static void register_fd(int fd)
{
	if (fd < 0 || is_our_fd(fd))
		return;
	if (g_n_fds >= MAX_FDS) {
		rn_log("fd table full, dropping %d", fd);
		return;
	}
	g_our_fds[g_n_fds++] = fd;
}

static void unregister_fd(int fd)
{
	for (int i = 0; i < g_n_fds; i++) {
		if (g_our_fds[i] == fd) {
			g_our_fds[i] = g_our_fds[g_n_fds - 1];
			g_n_fds--;
			return;
		}
	}
}

static char *normalize_path(int dirfd, const char *path, char *out, size_t out_sz)
{
	if (!path)
		return NULL;
	if (path[0] == '/') {
		if (strlen(path) >= out_sz)
			return NULL;
		strcpy(out, path);
	} else {
		char base[PATH_MAX];
		if (dirfd == AT_FDCWD) {
			if (!getcwd(base, sizeof(base)))
				return NULL;
		} else {
			char link[64];
			snprintf(link, sizeof(link), "/proc/self/fd/%d", dirfd);
			ssize_t n = readlink(link, base, sizeof(base) - 1);
			if (n < 0)
				return NULL;
			base[n] = 0;
		}
		if (snprintf(out, out_sz, "%s/%s", base, path) >= (int)out_sz)
			return NULL;
	}
	/* collapse /./ and // ; a simplified resolve, enough for /dev/dri/../dri/renderD128 */
	char tmp[PATH_MAX];
	char *parts[64];
	int nparts = 0;
	strncpy(tmp, out, sizeof(tmp) - 1);
	tmp[sizeof(tmp) - 1] = 0;
	char *save = NULL;
	for (char *tok = strtok_r(tmp, "/", &save); tok; tok = strtok_r(NULL, "/", &save)) {
		if (strcmp(tok, ".") == 0)
			continue;
		if (strcmp(tok, "..") == 0) {
			if (nparts > 0)
				nparts--;
			continue;
		}
		if (nparts < 64)
			parts[nparts++] = tok;
	}
	char *w = out;
	*w++ = '/';
	*w = 0;
	for (int i = 0; i < nparts; i++) {
		if (i)
			*w++ = '/';
		size_t l = strlen(parts[i]);
		memcpy(w, parts[i], l);
		w += l;
	}
	*w = 0;
	return out;
}

static bool is_our_path(int dirfd, const char *path)
{
	char n[PATH_MAX];
	if (!normalize_path(dirfd, path, n, sizeof(n)))
		return false;
	const char *override = getenv("LUNET_RENDERNODE_PATH");
	if (override && override[0] && strcmp(n, override) == 0)
		return true;
	return strcmp(n, GUEST_NODE) == 0;
}

static void fill_chr_stat(struct stat *st)
{
	memset(st, 0, sizeof(*st));
	st->st_mode = S_IFCHR | 0666;
	st->st_rdev = makedev(RENDER_MAJOR, RENDER_MINOR);
	st->st_dev = 1;
	st->st_ino = 226128;
	st->st_nlink = 1;
	st->st_uid = 0;
	st->st_gid = 0;
	st->st_blksize = 4096;
}

static int copy_user(void *dst, const void *src, size_t len, size_t cap)
{
	if (!dst)
		return -EFAULT;
	size_t n = len < cap ? len : cap;
	memcpy(dst, src, n);
	return 0;
}

static int gem_alloc(int fd)
{
	gem_init();
	int duped = fcntl(fd, F_DUPFD_CLOEXEC, 0);
	if (duped < 0)
		return -errno;
	for (int i = 0; i < MAX_GEM; i++) {
		if (g_gem_fd[i] < 0) {
			g_gem_fd[i] = duped;
			return i + 1;
		}
	}
	close(duped);
	return -ENOSPC;
}

static int gem_lookup(uint32_t handle)
{
	gem_init();
	if (handle == 0 || handle > (uint32_t)MAX_GEM)
		return -EINVAL;
	int fd = g_gem_fd[handle - 1];
	return fd < 0 ? -ENOENT : fd;
}

static int gem_close_handle(uint32_t handle)
{
	gem_init();
	if (handle == 0 || handle > (uint32_t)MAX_GEM)
		return -EINVAL;
	int *slot = &g_gem_fd[handle - 1];
	if (*slot < 0)
		return -ENOENT;
	close(*slot);
	*slot = -1;
	return 0;
}

static int handle_drm_ioctl(int fd, unsigned long request, void *arg)
{
	(void)fd;
	switch (request) {
	case DRM_IOCTL_VERSION: {
		struct drm_version *v = arg;
		if (!v)
			return -EFAULT;
		v->version_major = 1;
		v->version_minor = 0;
		v->version_patchlevel = 0;
		const char *name = DRIVER_NAME, *date = DRIVER_DATE, *desc = DRIVER_DESC;
		if (v->name)
			copy_user(v->name, name, strlen(name), v->name_len);
		if (v->date)
			copy_user(v->date, date, strlen(date), v->date_len);
		if (v->desc)
			copy_user(v->desc, desc, strlen(desc), v->desc_len);
		v->name_len = strlen(name);
		v->date_len = strlen(date);
		v->desc_len = strlen(desc);
		return 0;
	}
	case DRM_IOCTL_GET_CAP: {
		struct drm_get_cap *c = arg;
		if (!c)
			return -EFAULT;
		switch (c->capability) {
		case DRM_CAP_PRIME:
			c->value = DRM_PRIME_CAP_IMPORT | DRM_PRIME_CAP_EXPORT;
			break;
		case DRM_CAP_TIMESTAMP_MONOTONIC:
			c->value = 1;
			break;
		case DRM_CAP_DUMB_BUFFER:
		case DRM_CAP_ADDFB2_MODIFIERS:
		case DRM_CAP_SYNCOBJ:
		case DRM_CAP_SYNCOBJ_TIMELINE:
		default:
			c->value = 0;
			break;
		}
		return 0;
	}
	case DRM_IOCTL_SET_VERSION: {
		struct drm_set_version *s = arg;
		if (!s)
			return -EFAULT;
		s->drm_di_major = 1;
		s->drm_di_minor = 4;
		s->drm_dd_major = 1;
		s->drm_dd_minor = 0;
		return 0;
	}
	case DRM_IOCTL_GET_UNIQUE: {
		struct drm_unique *u = arg;
		if (!u)
			return -EFAULT;
		const char *id = DRIVER_NAME;
		if (u->unique)
			copy_user(u->unique, id, strlen(id), u->unique_len);
		u->unique_len = strlen(id);
		return 0;
	}
	case DRM_IOCTL_GEM_CLOSE: {
		struct drm_gem_close *c = arg;
		if (!c)
			return -EFAULT;
		return gem_close_handle(c->handle);
	}
	case DRM_IOCTL_PRIME_HANDLE_TO_FD: {
		struct drm_prime_handle *p = arg;
		if (!p)
			return -EFAULT;
		int src = gem_lookup(p->handle);
		if (src < 0)
			return src;
		int flags = (p->flags & DRM_CLOEXEC) ? O_CLOEXEC : 0;
#ifdef DRM_RDWR
		(void)0;
#endif
		int out = fcntl(src, (flags & O_CLOEXEC) ? F_DUPFD_CLOEXEC : F_DUPFD, 0);
		if (out < 0)
			return -errno;
		p->fd = out;
		return 0;
	}
	case DRM_IOCTL_PRIME_FD_TO_HANDLE: {
		struct drm_prime_handle *p = arg;
		if (!p)
			return -EFAULT;
		int h = gem_alloc(p->fd);
		if (h < 0)
			return h;
		p->handle = (uint32_t)h;
		return 0;
	}
	default:
		rn_log("unhandled ioctl 0x%lx", request);
		return -ENOTTY;
	}
}

static int open_node(int dirfd, const char *path, int flags, mode_t mode, int (*real_openat)(int, const char *, int, ...))
{
	int fd = real_openat(dirfd, path, flags, mode);
	if (fd >= 0)
		register_fd(fd);
	else
		rn_log("open %s failed: %s", path ? path : "?", strerror(errno));
	return fd;
}

/* ---- hooks ---- */

int open(const char *path, int flags, ...)
{
	mode_t mode = 0;
	if (flags & O_CREAT) {
		va_list ap;
		va_start(ap, flags);
		mode = va_arg(ap, mode_t);
		va_end(ap);
	}
	typedef int (*fn)(const char *, int, ...);
	REAL(open, "open", fn);
	if (is_our_path(AT_FDCWD, path)) {
		typedef int (*fnat)(int, const char *, int, ...);
		static fnat real_openat;
		if (!real_openat)
			real_openat = (fnat)load_next("openat");
		if (!real_openat)
			return real_open(path, flags, mode);
		return open_node(AT_FDCWD, path, flags, mode, real_openat);
	}
	return real_open(path, flags, mode);
}

int open64(const char *path, int flags, ...)
{
	mode_t mode = 0;
	if (flags & O_CREAT) {
		va_list ap;
		va_start(ap, flags);
		mode = va_arg(ap, mode_t);
		va_end(ap);
	}
	typedef int (*fn)(const char *, int, ...);
	REAL(open64, "open64", fn);
	if (is_our_path(AT_FDCWD, path))
		return open(path, flags, mode);
	return real_open64(path, flags, mode);
}

int openat(int dirfd, const char *path, int flags, ...)
{
	mode_t mode = 0;
	if (flags & O_CREAT) {
		va_list ap;
		va_start(ap, flags);
		mode = va_arg(ap, mode_t);
		va_end(ap);
	}
	typedef int (*fn)(int, const char *, int, ...);
	REAL(openat, "openat", fn);
	if (is_our_path(dirfd, path))
		return open_node(dirfd, path, flags, mode, real_openat);
	return real_openat(dirfd, path, flags, mode);
}

int openat64(int dirfd, const char *path, int flags, ...)
{
	mode_t mode = 0;
	if (flags & O_CREAT) {
		va_list ap;
		va_start(ap, flags);
		mode = va_arg(ap, mode_t);
		va_end(ap);
	}
	return openat(dirfd, path, flags, mode);
}

int close(int fd)
{
	typedef int (*fn)(int);
	REAL(close, "close", fn);
	unregister_fd(fd);
	return real_close(fd);
}

int dup(int fd)
{
	typedef int (*fn)(int);
	REAL(dup, "dup", fn);
	int n = real_dup(fd);
	if (n >= 0 && is_our_fd(fd))
		register_fd(n);
	return n;
}

int dup2(int oldfd, int newfd)
{
	typedef int (*fn)(int, int);
	REAL(dup2, "dup2", fn);
	int n = real_dup2(oldfd, newfd);
	if (n >= 0) {
		unregister_fd(newfd);
		if (is_our_fd(oldfd))
			register_fd(n);
	}
	return n;
}

int dup3(int oldfd, int newfd, int flags)
{
	typedef int (*fn)(int, int, int);
	REAL(dup3, "dup3", fn);
	int n = real_dup3(oldfd, newfd, flags);
	if (n >= 0) {
		unregister_fd(newfd);
		if (is_our_fd(oldfd))
			register_fd(n);
	}
	return n;
}

int fcntl(int fd, int cmd, ...)
{
	va_list ap;
	va_start(ap, cmd);
	void *arg = va_arg(ap, void *);
	va_end(ap);
	typedef int (*fn)(int, int, ...);
	REAL(fcntl, "fcntl", fn);
	int n = real_fcntl(fd, cmd, arg);
	if (n >= 0 && is_our_fd(fd) &&
	    (cmd == F_DUPFD || cmd == F_DUPFD_CLOEXEC))
		register_fd(n);
	return n;
}

int ioctl(int fd, unsigned long request, ...)
{
	va_list ap;
	va_start(ap, request);
	void *arg = va_arg(ap, void *);
	va_end(ap);
	if (is_our_fd(fd)) {
		int r = handle_drm_ioctl(fd, request, arg);
		if (r < 0) {
			errno = -r;
			return -1;
		}
		return 0;
	}
	typedef int (*fn)(int, unsigned long, ...);
	REAL(ioctl, "ioctl", fn);
	return real_ioctl(fd, request, arg);
}

int stat(const char *path, struct stat *buf)
{
	typedef int (*fn)(const char *, struct stat *);
	REAL(stat, "stat", fn);
	if (is_our_path(AT_FDCWD, path) && buf) {
		fill_chr_stat(buf);
		return 0;
	}
	return real_stat(path, buf);
}

int lstat(const char *path, struct stat *buf)
{
	typedef int (*fn)(const char *, struct stat *);
	REAL(lstat, "lstat", fn);
	if (is_our_path(AT_FDCWD, path) && buf) {
		fill_chr_stat(buf);
		return 0;
	}
	return real_lstat(path, buf);
}

int fstat(int fd, struct stat *buf)
{
	typedef int (*fn)(int, struct stat *);
	REAL(fstat, "fstat", fn);
	if (is_our_fd(fd) && buf) {
		fill_chr_stat(buf);
		return 0;
	}
	return real_fstat(fd, buf);
}

int fstatat(int dirfd, const char *path, struct stat *buf, int flags)
{
	typedef int (*fn)(int, const char *, struct stat *, int);
	REAL(fstatat, "fstatat", fn);
	if (is_our_path(dirfd, path) && buf) {
		fill_chr_stat(buf);
		return 0;
	}
	return real_fstatat(dirfd, path, buf, flags);
}

int __xstat(int ver, const char *path, struct stat *buf)
{
	(void)ver;
	return stat(path, buf);
}

int __lxstat(int ver, const char *path, struct stat *buf)
{
	(void)ver;
	return lstat(path, buf);
}

int __fxstat(int ver, int fd, struct stat *buf)
{
	(void)ver;
	return fstat(fd, buf);
}

int __fxstatat(int ver, int dirfd, const char *path, struct stat *buf, int flags)
{
	(void)ver;
	return fstatat(dirfd, path, buf, flags);
}
