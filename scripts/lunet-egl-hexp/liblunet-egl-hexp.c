/*
 * Prefer EGL window configs that can be presented through Android hardware buffers.
 * Wine picks the first 8-bit RGBA config. On devices that accept AB24 but not
 * AR24, Mesa's default order can select a format that requires a copy.
 *
 * Preserve all configs and their relative order within each group. Move formats
 * listed in XDG_RUNTIME_DIR/host-export-fourccs to the front of eglGetConfigs
 * and eglChooseConfig results when host export is enabled.
 *
 * Opt-out:
 *   LUNET_HOST_EXPORT=0
 *   LUNET_EGL_HEXP_FORMAT_FILTER=0
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <unistd.h>

typedef int32_t EGLint;
typedef unsigned int EGLBoolean;
typedef unsigned int EGLenum;
typedef intptr_t EGLAttrib;
typedef void *EGLDisplay;
typedef void *EGLConfig;
typedef void *EGLSurface;
typedef void *EGLContext;
typedef void *EGLClientBuffer;
typedef void *EGLSync;
typedef void *EGLImage;
typedef void *EGLNativeDisplayType;
typedef uintptr_t EGLNativeWindowType;
typedef uintptr_t EGLNativePixmapType;
typedef uint64_t EGLTime;
typedef void (*__eglMustCastToProperFunctionPointerType)(void);

#define EGL_FALSE                0
#define EGL_TRUE                 1
#define EGL_NATIVE_VISUAL_ID     0x302E
#define EGL_SURFACE_TYPE         0x3033
#define EGL_WINDOW_BIT           0x0004

#define DRM_FOURCC_AR24          0x34325241u /* 'A','R','2','4' = ARGB8888 (BGRA8) */
#define DRM_FOURCC_XR24          0x34325258u /* 'X','R','2','4' = XRGB8888 (BGRX8) */
#define DRM_FOURCC_AB24          0x34324241u /* 'A','B','2','4' = ABGR8888 (RGBA8) */
#define DRM_FOURCC_XB24          0x34324258u /* 'X','B','2','4' = XBGR8888 (RGBX8) */

#define FMT_MASK_RGBA8           (1u << 0)
#define FMT_MASK_BGRA8           (1u << 1)

static pthread_once_t g_init_once = PTHREAD_ONCE_INIT;
static pthread_mutex_t g_init_env_lock = PTHREAD_MUTEX_INITIALIZER;
static void *g_real_egl = NULL;

static __eglMustCastToProperFunctionPointerType (*r_eglGetProcAddress)(const char *);
static EGLBoolean (*r_eglInitialize)(EGLDisplay, EGLint *, EGLint *);
static EGLBoolean (*r_eglGetConfigs)(EGLDisplay, EGLConfig *, EGLint, EGLint *);
static EGLBoolean (*r_eglChooseConfig)(EGLDisplay, const EGLint *, EGLConfig *, EGLint, EGLint *);
static EGLBoolean (*r_eglGetConfigAttrib)(EGLDisplay, EGLConfig, EGLint, EGLint *);

EGLBoolean eglInitialize(EGLDisplay dpy, EGLint *major, EGLint *minor);
EGLBoolean eglGetConfigs(EGLDisplay dpy, EGLConfig *configs, EGLint config_size, EGLint *num_config);

static void *try_open_real_egl(const char *path)
{
	if (!path || !path[0] || access(path, R_OK) != 0)
		return NULL;
	void *h = dlopen(path, RTLD_NOW | RTLD_LOCAL);
	if (!h)
		return NULL;
	void *init_sym = dlsym(h, "eglInitialize");
	void *cfg_sym = dlsym(h, "eglGetConfigs");
	/* Guard against glibc SONAME matching returning our own wrapper handle. */
	if (init_sym == (void *)eglInitialize || cfg_sym == (void *)eglGetConfigs ||
	    (!init_sym && !cfg_sym)) {
		dlclose(h);
		return NULL;
	}
	return h;
}

static void load_real_egl_once(void)
{
	const char *override = getenv("LUNET_REAL_LIBEGL");
	if (override && override[0]) {
		g_real_egl = try_open_real_egl(override);
	}
	if (!g_real_egl) {
		static const char *const candidates[] = {
			"/usr/lib/libEGL.so.1.1.0",
			"/usr/lib/aarch64-linux-gnu/libEGL.so.1.1.0",
			"/usr/lib/libEGL.so.1",
			"/usr/lib/aarch64-linux-gnu/libEGL.so.1",
			"/lib/aarch64-linux-gnu/libEGL.so.1",
			"/usr/lib64/libEGL.so.1",
			"/usr/lib/libEGL_mesa.so.0",
		};
		for (size_t i = 0; i < sizeof(candidates) / sizeof(candidates[0]); i++) {
			g_real_egl = try_open_real_egl(candidates[i]);
			if (g_real_egl)
				break;
		}
	}
	if (!g_real_egl)
		return;
	r_eglGetProcAddress = dlsym(g_real_egl, "eglGetProcAddress");
	r_eglInitialize = dlsym(g_real_egl, "eglInitialize");
	r_eglGetConfigs = dlsym(g_real_egl, "eglGetConfigs");
	r_eglChooseConfig = dlsym(g_real_egl, "eglChooseConfig");
	r_eglGetConfigAttrib = dlsym(g_real_egl, "eglGetConfigAttrib");
}

static inline void ensure_egl(void)
{
	pthread_once(&g_init_once, load_real_egl_once);
}

static void *real_sym(const char *name)
{
	ensure_egl();
	if (!g_real_egl)
		return NULL;
	void *p = dlsym(g_real_egl, name);
	if (!p && r_eglGetProcAddress)
		p = (void *)r_eglGetProcAddress(name);
	return p;
}

static bool env_off(const char *name)
{
	const char *v = getenv(name);
	if (!v || !*v)
		return false;
	return strcmp(v, "0") == 0 || strcasecmp(v, "false") == 0 ||
	       strcasecmp(v, "no") == 0 || strcasecmp(v, "off") == 0;
}

static uint32_t read_fourccs_file(const char *path)
{
	FILE *fp = fopen(path, "r");
	if (!fp)
		return 0;
	uint32_t mask = 0;
	char line[64];
	while (fgets(line, sizeof(line), fp)) {
		size_t len = strlen(line);
		while (len > 0 && (line[len - 1] == '\n' || line[len - 1] == '\r' ||
				   line[len - 1] == ' ' || line[len - 1] == '\t'))
			line[--len] = '\0';
		if (strcmp(line, "AB24") == 0 || strcmp(line, "XB24") == 0)
			mask |= FMT_MASK_RGBA8;
		else if (strcmp(line, "AR24") == 0 || strcmp(line, "XR24") == 0)
			mask |= FMT_MASK_BGRA8;
	}
	fclose(fp);
	return mask;
}

static uint32_t allowed_mask(void)
{
	if (env_off("LUNET_HOST_EXPORT") || env_off("LUNET_EGL_HEXP_FORMAT_FILTER"))
		return 0;
	const char *rt = getenv("XDG_RUNTIME_DIR");
	if (rt && rt[0]) {
		char path[512];
		int n = snprintf(path, sizeof(path), "%s/host-export-fourccs", rt);
		if (n > 0 && (size_t)n < sizeof(path)) {
			uint32_t m = read_fourccs_file(path);
			if (m != 0)
				return m;
		}
	}
	return read_fourccs_file("/run/lunet/host-export-fourccs");
}

static bool config_preferred(EGLDisplay dpy, EGLConfig cfg, uint32_t mask)
{
	if (!r_eglGetConfigAttrib)
		return false;
	EGLint surf_type = 0;
	if (!r_eglGetConfigAttrib(dpy, cfg, EGL_SURFACE_TYPE, &surf_type) ||
	    !(surf_type & EGL_WINDOW_BIT))
		return false;
	EGLint vis = 0;
	if (!r_eglGetConfigAttrib(dpy, cfg, EGL_NATIVE_VISUAL_ID, &vis))
		return false;
	uint32_t fourcc = (uint32_t)vis;
	if ((mask & FMT_MASK_RGBA8) && (fourcc == DRM_FOURCC_AB24 || fourcc == DRM_FOURCC_XB24))
		return true;
	if ((mask & FMT_MASK_BGRA8) && (fourcc == DRM_FOURCC_AR24 || fourcc == DRM_FOURCC_XR24))
		return true;
	return false;
}

static void reorder_configs(EGLDisplay dpy, EGLConfig *configs, EGLint count)
{
	if (!configs || count <= 1)
		return;
	uint32_t mask = allowed_mask();
	/* Only reorder when host restricts to one channel order (e.g. AB24-only on Mali). */
	if (mask == 0 || mask == (FMT_MASK_RGBA8 | FMT_MASK_BGRA8))
		return;

	EGLConfig *tmp = (EGLConfig *)malloc((size_t)count * sizeof(EGLConfig));
	if (!tmp)
		return;
	EGLint k = 0;
	for (EGLint i = 0; i < count; i++) {
		if (config_preferred(dpy, configs[i], mask))
			tmp[k++] = configs[i];
	}
	if (k == 0 || k == count) {
		free(tmp);
		return;
	}
	for (EGLint i = 0; i < count; i++) {
		if (!config_preferred(dpy, configs[i], mask))
			tmp[k++] = configs[i];
	}
	memcpy(configs, tmp, (size_t)count * sizeof(EGLConfig));
	free(tmp);
}

__attribute__((visibility("default")))
EGLBoolean eglGetConfigs(EGLDisplay dpy, EGLConfig *configs, EGLint config_size, EGLint *num_config)
{
	ensure_egl();
	if (!r_eglGetConfigs)
		return EGL_FALSE;
	if (!configs || config_size <= 0)
		return r_eglGetConfigs(dpy, configs, config_size, num_config);

	uint32_t mask = allowed_mask();
	if (mask == 0 || mask == (FMT_MASK_RGBA8 | FMT_MASK_BGRA8))
		return r_eglGetConfigs(dpy, configs, config_size, num_config);

	EGLint total = 0;
	if (!r_eglGetConfigs(dpy, NULL, 0, &total) || total <= 0)
		return r_eglGetConfigs(dpy, configs, config_size, num_config);

	EGLConfig *all = (EGLConfig *)malloc((size_t)total * sizeof(EGLConfig));
	if (!all)
		return r_eglGetConfigs(dpy, configs, config_size, num_config);

	EGLint got = 0;
	EGLBoolean ok = r_eglGetConfigs(dpy, all, total, &got);
	if (!ok) {
		free(all);
		return EGL_FALSE;
	}
	reorder_configs(dpy, all, got);
	EGLint out_n = got < config_size ? got : config_size;
	memcpy(configs, all, (size_t)out_n * sizeof(EGLConfig));
	if (num_config)
		*num_config = out_n;
	free(all);
	return EGL_TRUE;
}

__attribute__((visibility("default")))
EGLBoolean eglChooseConfig(EGLDisplay dpy, const EGLint *attrib_list,
			   EGLConfig *configs, EGLint config_size, EGLint *num_config)
{
	ensure_egl();
	if (!r_eglChooseConfig)
		return EGL_FALSE;
	if (!configs || config_size <= 0)
		return r_eglChooseConfig(dpy, attrib_list, configs, config_size, num_config);

	uint32_t mask = allowed_mask();
	if (mask == 0 || mask == (FMT_MASK_RGBA8 | FMT_MASK_BGRA8))
		return r_eglChooseConfig(dpy, attrib_list, configs, config_size, num_config);

	EGLint total = 0;
	if (!r_eglChooseConfig(dpy, attrib_list, NULL, 0, &total) || total <= 0)
		return r_eglChooseConfig(dpy, attrib_list, configs, config_size, num_config);

	EGLConfig *all = (EGLConfig *)malloc((size_t)total * sizeof(EGLConfig));
	if (!all)
		return r_eglChooseConfig(dpy, attrib_list, configs, config_size, num_config);

	EGLint got = 0;
	EGLBoolean ok = r_eglChooseConfig(dpy, attrib_list, all, total, &got);
	if (!ok) {
		free(all);
		return EGL_FALSE;
	}
	reorder_configs(dpy, all, got);
	EGLint out_n = got < config_size ? got : config_size;
	memcpy(configs, all, (size_t)out_n * sizeof(EGLConfig));
	if (num_config)
		*num_config = out_n;
	free(all);
	return EGL_TRUE;
}

/*
 * Upstream Mesa eglapi.c:697-710 fails dri2_initialize_wayland_drm() on DRM-less Android
 * hosts (no /dev/dri/renderD128) and then wipes disp->Options.Zink = EGL_FALSE before
 * retrying dri2_initialize_wayland_swrast(), which disables Zink Kopper and drops back to
 * drisw wl_shm CPU readback.
 *
 * When MESA_LOADER_DRIVER_OVERRIDE=zink is requested on a DRM-less Wayland session (and the
 * caller did not explicitly ask for CPU rendering via LIBGL_ALWAYS_SOFTWARE), temporarily
 * set LIBGL_ALWAYS_SOFTWARE=1 + LUNET_ZINK_KOPPER_DRM_BYPASS=1 across eglInitialize().
 * Mesa's dri2_initialize_wayland() enters dri2_initialize_wayland_swrast() with
 * disp->Options.Zink = EGL_TRUE -> dri2_dpy->kopper = true -> kopper_loader_extensions, and
 * liblunet-vk-hexp-format.so clears LIBGL_ALWAYS_SOFTWARE inside vkCreateInstance() right
 * before zink_screen.c::choose_pdev() runs so Zink binds the real hardware Vulkan GPU.
 */
__attribute__((visibility("default")))
EGLBoolean eglInitialize(EGLDisplay dpy, EGLint *major, EGLint *minor)
{
	ensure_egl();
	if (!r_eglInitialize)
		return EGL_FALSE;

	const char *override = getenv("MESA_LOADER_DRIVER_OVERRIDE");
	const char *existing_sw = getenv("LIBGL_ALWAYS_SOFTWARE");
	bool want_kopper_bypass = override && strcmp(override, "zink") == 0 &&
				  (!existing_sw || !existing_sw[0]) &&
				  !env_off("LUNET_WAYLAND_ZINK_DRM_BYPASS") &&
				  access("/dev/dri/renderD128", R_OK) != 0;

	if (!want_kopper_bypass)
		return r_eglInitialize(dpy, major, minor);

	pthread_mutex_lock(&g_init_env_lock);
	setenv("LIBGL_ALWAYS_SOFTWARE", "1", 1);
	setenv("LUNET_ZINK_KOPPER_DRM_BYPASS", "1", 1);
	EGLBoolean ok = r_eglInitialize(dpy, major, minor);
	unsetenv("LUNET_ZINK_KOPPER_DRM_BYPASS");
	unsetenv("LIBGL_ALWAYS_SOFTWARE");
	pthread_mutex_unlock(&g_init_env_lock);
	return ok;
}

__attribute__((visibility("default")))
__eglMustCastToProperFunctionPointerType eglGetProcAddress(const char *procname)
{
	ensure_egl();
	if (procname) {
		if (strcmp(procname, "eglInitialize") == 0)
			return (__eglMustCastToProperFunctionPointerType)eglInitialize;
		if (strcmp(procname, "eglGetConfigs") == 0)
			return (__eglMustCastToProperFunctionPointerType)eglGetConfigs;
		if (strcmp(procname, "eglChooseConfig") == 0)
			return (__eglMustCastToProperFunctionPointerType)eglChooseConfig;
		if (strcmp(procname, "eglGetProcAddress") == 0)
			return (__eglMustCastToProperFunctionPointerType)eglGetProcAddress;
	}
	return r_eglGetProcAddress ? r_eglGetProcAddress(procname) : NULL;
}

/* ---- Direct passthrough wrappers for standard EGL 1.0 - 1.5 entry points ---- */

#define FWD0(ret, name, defret) \
__attribute__((visibility("default"))) ret name(void) { \
	ret (*fn)(void) = real_sym(#name); return fn ? fn() : (defret); }
#define FWD1(ret, name, t1, defret) \
__attribute__((visibility("default"))) ret name(t1 a1) { \
	ret (*fn)(t1) = real_sym(#name); return fn ? fn(a1) : (defret); }
#define FWD2(ret, name, t1, t2, defret) \
__attribute__((visibility("default"))) ret name(t1 a1, t2 a2) { \
	ret (*fn)(t1, t2) = real_sym(#name); return fn ? fn(a1, a2) : (defret); }
#define FWD3(ret, name, t1, t2, t3, defret) \
__attribute__((visibility("default"))) ret name(t1 a1, t2 a2, t3 a3) { \
	ret (*fn)(t1, t2, t3) = real_sym(#name); return fn ? fn(a1, a2, a3) : (defret); }
#define FWD4(ret, name, t1, t2, t3, t4, defret) \
__attribute__((visibility("default"))) ret name(t1 a1, t2 a2, t3 a3, t4 a4) { \
	ret (*fn)(t1, t2, t3, t4) = real_sym(#name); return fn ? fn(a1, a2, a3, a4) : (defret); }
#define FWD5(ret, name, t1, t2, t3, t4, t5, defret) \
__attribute__((visibility("default"))) ret name(t1 a1, t2 a2, t3 a3, t4 a4, t5 a5) { \
	ret (*fn)(t1, t2, t3, t4, t5) = real_sym(#name); return fn ? fn(a1, a2, a3, a4, a5) : (defret); }

FWD0(EGLint, eglGetError, 0x3001)
FWD0(EGLenum, eglQueryAPI, 0x3038)
FWD0(EGLBoolean, eglWaitClient, EGL_FALSE)
FWD0(EGLBoolean, eglReleaseThread, EGL_FALSE)
FWD0(EGLBoolean, eglWaitGL, EGL_FALSE)
FWD0(EGLContext, eglGetCurrentContext, NULL)
FWD0(EGLDisplay, eglGetCurrentDisplay, NULL)
FWD1(EGLDisplay, eglGetDisplay, EGLNativeDisplayType, NULL)
FWD1(EGLBoolean, eglTerminate, EGLDisplay, EGL_FALSE)
FWD1(EGLBoolean, eglBindAPI, EGLenum, EGL_FALSE)
FWD1(EGLBoolean, eglWaitNative, EGLint, EGL_FALSE)
FWD1(EGLSurface, eglGetCurrentSurface, EGLint, NULL)
FWD2(const char *, eglQueryString, EGLDisplay, EGLint, NULL)
FWD2(EGLBoolean, eglDestroySurface, EGLDisplay, EGLSurface, EGL_FALSE)
FWD2(EGLBoolean, eglDestroyContext, EGLDisplay, EGLContext, EGL_FALSE)
FWD2(EGLBoolean, eglSwapInterval, EGLDisplay, EGLint, EGL_FALSE)
FWD2(EGLBoolean, eglSwapBuffers, EGLDisplay, EGLSurface, EGL_FALSE)
FWD2(EGLBoolean, eglDestroySync, EGLDisplay, EGLSync, EGL_FALSE)
FWD2(EGLBoolean, eglDestroyImage, EGLDisplay, EGLImage, EGL_FALSE)
FWD3(EGLDisplay, eglGetPlatformDisplay, EGLenum, void *, const EGLAttrib *, NULL)
FWD3(EGLSurface, eglCreatePbufferSurface, EGLDisplay, EGLConfig, const EGLint *, NULL)
FWD3(EGLBoolean, eglBindTexImage, EGLDisplay, EGLSurface, EGLint, EGL_FALSE)
FWD3(EGLBoolean, eglReleaseTexImage, EGLDisplay, EGLSurface, EGLint, EGL_FALSE)
FWD3(EGLBoolean, eglCopyBuffers, EGLDisplay, EGLSurface, EGLNativePixmapType, EGL_FALSE)
FWD3(EGLSync, eglCreateSync, EGLDisplay, EGLenum, const EGLAttrib *, NULL)
FWD3(EGLBoolean, eglWaitSync, EGLDisplay, EGLSync, EGLint, EGL_FALSE)
FWD4(EGLBoolean, eglGetConfigAttrib, EGLDisplay, EGLConfig, EGLint, EGLint *, EGL_FALSE)
FWD4(EGLSurface, eglCreateWindowSurface, EGLDisplay, EGLConfig, EGLNativeWindowType, const EGLint *, NULL)
FWD4(EGLSurface, eglCreatePlatformWindowSurface, EGLDisplay, EGLConfig, void *, const EGLAttrib *, NULL)
FWD4(EGLSurface, eglCreatePixmapSurface, EGLDisplay, EGLConfig, EGLNativePixmapType, const EGLint *, NULL)
FWD4(EGLSurface, eglCreatePlatformPixmapSurface, EGLDisplay, EGLConfig, void *, const EGLAttrib *, NULL)
FWD4(EGLBoolean, eglQuerySurface, EGLDisplay, EGLSurface, EGLint, EGLint *, EGL_FALSE)
FWD4(EGLBoolean, eglSurfaceAttrib, EGLDisplay, EGLSurface, EGLint, EGLint, EGL_FALSE)
FWD4(EGLContext, eglCreateContext, EGLDisplay, EGLConfig, EGLContext, const EGLint *, NULL)
FWD4(EGLBoolean, eglMakeCurrent, EGLDisplay, EGLSurface, EGLSurface, EGLContext, EGL_FALSE)
FWD4(EGLBoolean, eglQueryContext, EGLDisplay, EGLContext, EGLint, EGLint *, EGL_FALSE)
FWD4(EGLint, eglClientWaitSync, EGLDisplay, EGLSync, EGLint, EGLTime, 0)
FWD4(EGLBoolean, eglGetSyncAttrib, EGLDisplay, EGLSync, EGLint, EGLAttrib *, EGL_FALSE)
FWD5(EGLSurface, eglCreatePbufferFromClientBuffer, EGLDisplay, EGLenum, EGLClientBuffer, EGLConfig, const EGLint *, NULL)
FWD5(EGLImage, eglCreateImage, EGLDisplay, EGLContext, EGLenum, EGLClientBuffer, const EGLAttrib *, NULL)
