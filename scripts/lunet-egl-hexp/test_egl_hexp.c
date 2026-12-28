#define _GNU_SOURCE
#include <assert.h>
#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

typedef int32_t EGLint;
typedef unsigned int EGLBoolean;
typedef void *EGLDisplay;
typedef void *EGLConfig;
typedef void (*egl_fn)(void);

#define EGL_NATIVE_VISUAL_ID 0x302E
#define EGL_SURFACE_TYPE     0x3033
#define EGL_WINDOW_BIT       0x0004
#define DRM_FOURCC_AR24      0x34325241u
#define DRM_FOURCC_XR24      0x34325258u
#define DRM_FOURCC_AB24      0x34324241u
#define DRM_FOURCC_XB24      0x34324258u

int main(void)
{
	char tmpdir[] = "/tmp/lunet-egl-hexp-test-XXXXXX";
	assert(mkdtemp(tmpdir) != NULL);
	char fpath[256];
	snprintf(fpath, sizeof(fpath), "%s/host-export-fourccs", tmpdir);
	FILE *fp = fopen(fpath, "w");
	assert(fp != NULL);
	fputs("AB24\n", fp);
	fclose(fp);

	setenv("XDG_RUNTIME_DIR", tmpdir, 1);
	setenv("LUNET_REAL_LIBEGL", "./libmock-egl.so", 1);

	void *h = dlopen("./liblunet-egl-hexp-host.so", RTLD_NOW | RTLD_LOCAL);
	assert(h != NULL);

	egl_fn (*gpa)(const char *) = dlsym(h, "eglGetProcAddress");
	assert(gpa != NULL);
	EGLBoolean (*get_cfgs)(EGLDisplay, EGLConfig *, EGLint, EGLint *) =
		(EGLBoolean (*)(EGLDisplay, EGLConfig *, EGLint, EGLint *))gpa("eglGetConfigs");
	EGLBoolean (*choose_cfg)(EGLDisplay, const EGLint *, EGLConfig *, EGLint, EGLint *) =
		(EGLBoolean (*)(EGLDisplay, const EGLint *, EGLConfig *, EGLint, EGLint *))gpa("eglChooseConfig");
	EGLBoolean (*get_attr)(EGLDisplay, EGLConfig, EGLint, EGLint *) = dlsym(h, "eglGetConfigAttrib");
	assert(get_cfgs && choose_cfg && get_attr);

	EGLConfig out[8];
	EGLint n = 0;
	assert(get_cfgs((EGLDisplay)1, out, 8, &n) == 1);
	assert(n == 4);
	EGLint v0 = 0, v1 = 0, v2 = 0, v3 = 0;
	get_attr((EGLDisplay)1, out[0], EGL_NATIVE_VISUAL_ID, &v0);
	get_attr((EGLDisplay)1, out[1], EGL_NATIVE_VISUAL_ID, &v1);
	get_attr((EGLDisplay)1, out[2], EGL_NATIVE_VISUAL_ID, &v2);
	get_attr((EGLDisplay)1, out[3], EGL_NATIVE_VISUAL_ID, &v3);
	/* Mock exposes AR24, XR24, AB24, XB24; AB24/XB24 must float ahead of AR24/XR24. */
	assert((uint32_t)v0 == DRM_FOURCC_AB24);
	assert((uint32_t)v1 == DRM_FOURCC_XB24);
	assert((uint32_t)v2 == DRM_FOURCC_AR24);
	assert((uint32_t)v3 == DRM_FOURCC_XR24);

	/* Asking for just 1 config via eglChooseConfig must still return AB24 first. */
	EGLConfig one = NULL;
	EGLint n1 = 0;
	assert(choose_cfg((EGLDisplay)1, NULL, &one, 1, &n1) == 1);
	assert(n1 == 1);
	EGLint v_one = 0;
	get_attr((EGLDisplay)1, one, EGL_NATIVE_VISUAL_ID, &v_one);
	assert((uint32_t)v_one == DRM_FOURCC_AB24);

	/* Opt-out restores original mock order (AR24 first). */
	setenv("LUNET_EGL_HEXP_FORMAT_FILTER", "0", 1);
	assert(get_cfgs((EGLDisplay)1, out, 4, &n) == 1);
	get_attr((EGLDisplay)1, out[0], EGL_NATIVE_VISUAL_ID, &v0);
	assert((uint32_t)v0 == DRM_FOURCC_AR24);

	unlink(fpath);
	rmdir(tmpdir);
	dlclose(h);
	puts("ALL LUNET EGL HEXP TESTS PASSED");
	return 0;
}
