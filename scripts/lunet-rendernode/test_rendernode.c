/* Offline test for liblunet-rendernode.so.
 * Open a dummy node via LUNET_RENDERNODE_PATH, then drmGetVersion, GET_CAP,
 * and PRIME import/export around a memfd. Exit 0 on success.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <unistd.h>

#include <xf86drm.h>
#include <drm.h>

static int fail(const char *msg)
{
	fprintf(stderr, "FAIL %s: %s\n", msg, strerror(errno));
	return 1;
}

int main(void)
{
	const char *path = getenv("LUNET_RENDERNODE_PATH");
	if (!path || !path[0]) {
		fprintf(stderr, "FAIL LUNET_RENDERNODE_PATH unset\n");
		return 1;
	}
	int fd = open(path, O_RDWR);
	if (fd < 0)
		return fail("open");
	struct stat st;
	if (fstat(fd, &st) != 0)
		return fail("fstat");
	if (!S_ISCHR(st.st_mode) || major(st.st_rdev) != 226 || minor(st.st_rdev) != 128) {
		fprintf(stderr, "FAIL fstat expected c226:128 mode=0x%x rdev=%u:%u\n",
			st.st_mode, major(st.st_rdev), minor(st.st_rdev));
		return 1;
	}
	drmVersionPtr v = drmGetVersion(fd);
	if (!v) {
		fprintf(stderr, "FAIL drmGetVersion returned NULL\n");
		return 1;
	}
	printf("version name=%s major=%d minor=%d patch=%d date=%s\n",
	       v->name ? v->name : "?", v->version_major, v->version_minor,
	       v->version_patchlevel, v->date ? v->date : "?");
	if (!v->name || strcmp(v->name, "lunet") != 0) {
		fprintf(stderr, "FAIL expected name lunet\n");
		drmFreeVersion(v);
		return 1;
	}
	drmFreeVersion(v);

	uint64_t cap = 0;
	if (drmGetCap(fd, DRM_CAP_PRIME, &cap) != 0)
		return fail("drmGetCap PRIME");
	if ((cap & (DRM_PRIME_CAP_IMPORT | DRM_PRIME_CAP_EXPORT)) !=
	    (DRM_PRIME_CAP_IMPORT | DRM_PRIME_CAP_EXPORT)) {
		fprintf(stderr, "FAIL PRIME cap=0x%llx\n", (unsigned long long)cap);
		return 1;
	}
	uint64_t sync = 0xdead;
	if (drmGetCap(fd, DRM_CAP_SYNCOBJ, &sync) != 0)
		return fail("drmGetCap SYNCOBJ");
	if (sync != 0) {
		fprintf(stderr, "FAIL SYNCOBJ should be 0, got %llu\n",
			(unsigned long long)sync);
		return 1;
	}

	int mem = memfd_create("lunet-rn-test", MFD_CLOEXEC);
	if (mem < 0)
		return fail("memfd_create");
	if (ftruncate(mem, 4096) != 0)
		return fail("ftruncate");
	const char *msg = "prime";
	if (pwrite(mem, msg, 5, 0) != 5)
		return fail("pwrite");

	uint32_t handle = 0;
	if (drmPrimeFDToHandle(fd, mem, &handle) != 0)
		return fail("drmPrimeFDToHandle");
	if (handle == 0) {
		fprintf(stderr, "FAIL handle is 0\n");
		return 1;
	}
	int out = -1;
	if (drmPrimeHandleToFD(fd, handle, DRM_CLOEXEC, &out) != 0)
		return fail("drmPrimeHandleToFD");
	char buf[8] = {0};
	if (pread(out, buf, 5, 0) != 5 || memcmp(buf, msg, 5) != 0) {
		fprintf(stderr, "FAIL exported fd did not carry payload\n");
		return 1;
	}
	if (drmCloseBufferHandle(fd, handle) != 0)
		return fail("drmCloseBufferHandle");
	close(out);
	close(mem);
	close(fd);
	printf("PASS drmGetVersion GET_CAP PRIME\n");
	return 0;
}
