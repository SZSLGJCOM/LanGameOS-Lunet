#include <stdint.h>
#include <stddef.h>
#include <string.h>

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

static const uint32_t g_visuals[4] = {
	DRM_FOURCC_AR24,
	DRM_FOURCC_XR24,
	DRM_FOURCC_AB24,
	DRM_FOURCC_XB24,
};

EGLBoolean eglGetConfigs(EGLDisplay dpy, EGLConfig *configs, EGLint config_size, EGLint *num_config)
{
	(void)dpy;
	if (!configs) {
		if (num_config)
			*num_config = 4;
		return 1;
	}
	EGLint n = config_size < 4 ? config_size : 4;
	for (EGLint i = 0; i < n; i++)
		configs[i] = (EGLConfig)(uintptr_t)(i + 1);
	if (num_config)
		*num_config = n;
	return 1;
}

EGLBoolean eglChooseConfig(EGLDisplay dpy, const EGLint *attrib_list,
			   EGLConfig *configs, EGLint config_size, EGLint *num_config)
{
	(void)attrib_list;
	return eglGetConfigs(dpy, configs, config_size, num_config);
}

EGLBoolean eglGetConfigAttrib(EGLDisplay dpy, EGLConfig cfg, EGLint attr, EGLint *val)
{
	(void)dpy;
	uintptr_t idx = (uintptr_t)cfg;
	if (idx < 1 || idx > 4 || !val)
		return 0;
	if (attr == EGL_SURFACE_TYPE) {
		*val = EGL_WINDOW_BIT;
		return 1;
	}
	if (attr == EGL_NATIVE_VISUAL_ID) {
		*val = (EGLint)g_visuals[idx - 1];
		return 1;
	}
	return 0;
}

egl_fn eglGetProcAddress(const char *name)
{
	if (!name)
		return NULL;
	if (strcmp(name, "eglGetConfigs") == 0)
		return (egl_fn)eglGetConfigs;
	if (strcmp(name, "eglChooseConfig") == 0)
		return (egl_fn)eglChooseConfig;
	if (strcmp(name, "eglGetConfigAttrib") == 0)
		return (egl_fn)eglGetConfigAttrib;
	return NULL;
}
