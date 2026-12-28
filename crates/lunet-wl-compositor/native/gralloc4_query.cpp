#include "gralloc4_query.h"

#include <android/dlext.h>
#include <android/log.h>
#include <dlfcn.h>
#include <stdint.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>

#define LOG_TAG "lunet-present"
#define ALOGE(...) __android_log_print(ANDROID_LOG_ERROR, LOG_TAG, __VA_ARGS__)
#define ALOGI(...) __android_log_print(ANDROID_LOG_INFO, LOG_TAG, __VA_ARGS__)

/* libc++ std::vector is three pointers. libui is built against the platform
 * libc++.so; this translation unit is linked into liblunet_core with NDK
 * libc++_shared.so. Passing a real std::vector across that boundary is an ABI
 * break (the helper that worked on this phone was DT_NEEDED libc++.so). We
 * pass a 3-pointer pod and only read the documented PlaneLayout POD tail. */
struct LunetCppVec {
    void *begin;
    void *end;
    void *cap;
};

/* Size and field order measured on the same K50 Pro by lunet-ahb-probe-layouts
 * (sizeof PlaneLayout=88, vector=24). Components live in the leading vector
 * and are not read here. */
struct LunetPlaneLayoutView {
    unsigned char components_vec[24];
    int64_t offsetInBytes;
    int64_t sampleIncrementInBits;
    int64_t strideInBytes;
    int64_t widthInSamples;
    int64_t heightInSamples;
    int64_t totalSizeInBytes;
    int64_t horizontalSubsampling;
    int64_t verticalSubsampling;
};

static_assert(sizeof(LunetCppVec) == 24, "libc++ vector header");
static_assert(sizeof(LunetPlaneLayoutView) == 88, "PlaneLayout layout");
static_assert(offsetof(LunetPlaneLayoutView, offsetInBytes) == 24, "offset field");
static_assert(offsetof(LunetPlaneLayoutView, strideInBytes) == 40, "stride field");
static_assert(offsetof(LunetPlaneLayoutView, totalSizeInBytes) == 64, "size field");

static char g_last_error[256];

const char *lunet_gralloc4_last_error(void) { return g_last_error; }

static void set_err(const char *msg) {
    if (!msg)
        msg = "unknown";
    size_t n = strlen(msg);
    if (n >= sizeof(g_last_error))
        n = sizeof(g_last_error) - 1;
    memcpy(g_last_error, msg, n);
    g_last_error[n] = 0;
}

typedef void *(*fn_load_sphal)(const char *, int);
typedef struct android_namespace_t *(*fn_get_ns)(const char *);
typedef void *(*fn_dlopen_ext)(const char *, int, const android_dlextinfo *);

static void *try_dlopen_ext_ns(fn_dlopen_ext dlopen_ext, fn_get_ns get_ns, const char *ns_name) {
    if (!dlopen_ext || !get_ns || !ns_name)
        return nullptr;
    struct android_namespace_t *ns = get_ns(ns_name);
    if (!ns)
        return nullptr;
    android_dlextinfo info;
    memset(&info, 0, sizeof(info));
    info.flags = ANDROID_DLEXT_USE_NAMESPACE;
    info.library_namespace = ns;
    void *h = dlopen_ext("libui.so", RTLD_NOW, &info);
    if (h)
        ALOGI("host-export libui.so loaded via android_dlopen_ext ns=%s", ns_name);
    return h;
}

/* The shell helper (uid 2000) can dlopen("libui.so") directly. The product
 * runs in untrusted_app, whose linker namespace usually cannot see libui.
 * The same helper already falls back to android_load_sphal_library. */
static void *open_libui(void) {
    void *ui = dlopen("libui.so", RTLD_NOW);
    if (ui) {
        ALOGI("host-export libui.so loaded via dlopen");
        return ui;
    }
    const char *direct_err = dlerror();
    ALOGI("host-export dlopen(libui.so) failed: %s", direct_err ? direct_err : "unknown");

    void *vndk = dlopen("libvndksupport.so", RTLD_NOW);
    if (vndk) {
        auto load = (fn_load_sphal)dlsym(vndk, "android_load_sphal_library");
        if (load) {
            ui = load("libui.so", RTLD_NOW);
            if (ui) {
                ALOGI("host-export libui.so loaded via android_load_sphal_library");
                return ui;
            }
            ALOGI("host-export android_load_sphal_library(libui.so) failed");
        } else {
            ALOGI("host-export android_load_sphal_library symbol missing");
        }
    } else {
        const char *e = dlerror();
        ALOGI("host-export dlopen(libvndksupport.so) failed: %s", e ? e : "unknown");
    }

    auto get_ns = (fn_get_ns)dlsym(RTLD_DEFAULT, "android_get_exported_namespace");
    auto dlopen_ext = (fn_dlopen_ext)dlsym(RTLD_DEFAULT, "android_dlopen_ext");
    if (!get_ns || !dlopen_ext) {
        void *libdl = dlopen("libdl.so", RTLD_NOW);
        if (libdl) {
            if (!get_ns)
                get_ns = (fn_get_ns)dlsym(libdl, "android_get_exported_namespace");
            if (!dlopen_ext)
                dlopen_ext = (fn_dlopen_ext)dlsym(libdl, "android_dlopen_ext");
        }
    }
    const char *namespaces[] = {"sphal", "vndk", "system", "default", nullptr};
    for (int i = 0; namespaces[i]; i++) {
        ui = try_dlopen_ext_ns(dlopen_ext, get_ns, namespaces[i]);
        if (ui)
            return ui;
    }
    set_err("libui.so not loadable in this process (dlopen/sphal/dlext all failed)");
    return nullptr;
}

extern "C" int lunet_gralloc4_query(const void *native_handle, lunet_gralloc_meta *out) {
    g_last_error[0] = 0;
    if (!native_handle || !out) {
        set_err("null handle or out");
        return -1;
    }
    memset(out, 0, sizeof(*out));

    void *ui = open_libui();
    if (!ui)
        return -2;

    auto getInstance = (void *(*)())dlsym(
        ui, "_ZN7android9SingletonINS_19GraphicBufferMapperEE11getInstanceEv");
    auto sInstancePtr = (void **)dlsym(
        ui, "_ZN7android9SingletonINS_19GraphicBufferMapperEE9sInstanceE");
    auto preloadHal = (void (*)())dlsym(
        ui, "_ZN7android19GraphicBufferMapper10preloadHalEv");
    auto mapperCtor = (void (*)(void *))dlsym(
        ui, "_ZN7android19GraphicBufferMapperC1Ev");
    auto getFourcc = (int (*)(void *, const void *, uint32_t *))dlsym(
        ui, "_ZN7android19GraphicBufferMapper20getPixelFormatFourCCEPK13native_handlePj");
    auto getMod = (int (*)(void *, const void *, uint64_t *))dlsym(
        ui, "_ZN7android19GraphicBufferMapper22getPixelFormatModifierEPK13native_handlePm");
    auto getSz = (int (*)(void *, const void *, uint64_t *))dlsym(
        ui, "_ZN7android19GraphicBufferMapper17getAllocationSizeEPK13native_handlePm");
    auto getUsage = (int (*)(void *, const void *, uint64_t *))dlsym(
        ui, "_ZN7android19GraphicBufferMapper8getUsageEPK13native_handlePm");
    auto getW = (int (*)(void *, const void *, uint64_t *))dlsym(
        ui, "_ZN7android19GraphicBufferMapper8getWidthEPK13native_handlePm");
    auto getH = (int (*)(void *, const void *, uint64_t *))dlsym(
        ui, "_ZN7android19GraphicBufferMapper9getHeightEPK13native_handlePm");
    auto getPlanes = (int (*)(void *, const void *, LunetCppVec *))dlsym(
        ui,
        "_ZN7android19GraphicBufferMapper15getPlaneLayoutsEPK13native_handlePNSt3__16vectorIN4aidl7android8hardware8graphics6common11PlaneLayoutENS4_9allocatorISB_EEEE");
    auto importNV = (int (*)(void *, const void *, const void **))dlsym(
        ui, "_ZN7android19GraphicBufferMapper22importBufferNoValidateEPK13native_handlePS3_");
    auto freeBuf = (int (*)(void *, const void *))dlsym(
        ui, "_ZN7android19GraphicBufferMapper10freeBufferEPK13native_handle");
    bool haveInstanceSource = (getInstance != nullptr) || (sInstancePtr != nullptr) ||
                              (mapperCtor != nullptr);
    if (!haveInstanceSource || !getFourcc || !getMod || !getSz || !getPlanes) {
        set_err("GraphicBufferMapper required symbols missing");
        ALOGE("host-export libui symbols missing instance=%p sInstance=%p ctor=%p fourcc=%p "
              "mod=%p sz=%p planes=%p",
              (void *)getInstance, (void *)sInstancePtr, (void *)mapperCtor, (void *)getFourcc,
              (void *)getMod, (void *)getSz, (void *)getPlanes);
        return -3;
    }

    void *mapper = nullptr;
    if (getInstance) {
        mapper = getInstance();
    } else {
        if (sInstancePtr && *sInstancePtr) {
            mapper = *sInstancePtr;
            ALOGI("host-export GraphicBufferMapper resolved via sInstance=%p", mapper);
        }
        if (!mapper && preloadHal) {
            preloadHal();
            if (sInstancePtr && *sInstancePtr) {
                mapper = *sInstancePtr;
                ALOGI("host-export GraphicBufferMapper resolved via preloadHal+sInstance=%p",
                      mapper);
            }
        }
        if (!mapper && mapperCtor) {
            alignas(64) static unsigned char g_fallback_mapper[4096];
            static bool g_fallback_init = false;
            if (!g_fallback_init) {
                memset(g_fallback_mapper, 0, sizeof(g_fallback_mapper));
                mapperCtor(g_fallback_mapper);
                g_fallback_init = true;
            }
            mapper = g_fallback_mapper;
            ALOGI("host-export GraphicBufferMapper resolved via C1Ev fallback=%p", mapper);
        }
    }
    if (!mapper) {
        set_err("GraphicBufferMapper::getInstance returned null");
        return -4;
    }

    const void *handle = native_handle;
    const void *imported = nullptr;
    if (importNV) {
        int st = importNV(mapper, native_handle, &imported);
        ALOGI("host-export importBufferNoValidate status=%d imported=%p", st, imported);
        if (st == 0 && imported)
            handle = imported;
    } else {
        ALOGI("host-export importBufferNoValidate symbol missing; querying raw handle");
    }

    uint64_t w = 0, h = 0, usage = 0, alloc = 0, mod = 0;
    uint32_t fourcc = 0;
    if (getW)
        getW(mapper, handle, &w);
    if (getH)
        getH(mapper, handle, &h);
    if (getUsage)
        getUsage(mapper, handle, &usage);
    int st_fourcc = getFourcc(mapper, handle, &fourcc);
    int st_mod = getMod(mapper, handle, &mod);
    int st_sz = getSz(mapper, handle, &alloc);

    LunetCppVec planes = {nullptr, nullptr, nullptr};
    int st_planes = getPlanes(mapper, handle, &planes);
    size_t n_planes = 0;
    if (st_planes == 0 && planes.begin && planes.end && planes.end >= planes.begin)
        n_planes = (size_t)((char *)planes.end - (char *)planes.begin) / sizeof(LunetPlaneLayoutView);

    if (imported && freeBuf)
        freeBuf(mapper, imported);

    out->width = (uint32_t)w;
    out->height = (uint32_t)h;
    out->usage = usage;
    if (st_fourcc == 0 && fourcc != 0) {
        out->fourcc = fourcc;
        out->has_fourcc = 1;
    }
    /* A zero modifier would still be a successful query (LINEAR). The helper
     * on this device reported 0x0800000000000072 with status 0; we never invent. */
    if (st_mod == 0) {
        out->modifier = mod;
        out->has_modifier = 1;
    }
    if (st_sz == 0 && alloc != 0) {
        out->alloc_size = alloc;
        out->has_alloc_size = 1;
    }
    if (st_planes == 0 && n_planes > 0) {
        uint32_t n = (uint32_t)n_planes;
        if (n > LUNET_GRALLOC_MAX_PLANES)
            n = LUNET_GRALLOC_MAX_PLANES;
        out->num_planes = n;
        auto *rows = (const LunetPlaneLayoutView *)planes.begin;
        for (uint32_t i = 0; i < n; i++) {
            out->planes[i].offset_in_bytes = (uint64_t)rows[i].offsetInBytes;
            out->planes[i].stride_in_bytes = (uint64_t)rows[i].strideInBytes;
            out->planes[i].size_in_bytes = (uint64_t)rows[i].totalSizeInBytes;
            out->planes[i].width_in_samples = (uint64_t)rows[i].widthInSamples;
            out->planes[i].height_in_samples = (uint64_t)rows[i].heightInSamples;
        }
    }

    ALOGI(
        "host-export Gralloc4 query fourcc_st=%d fourcc=0x%x mod_st=%d modifier=0x%llx "
        "sz_st=%d alloc=%llu planes_st=%d n=%u stride0=%llu (no invented layout)",
        st_fourcc, fourcc, st_mod, (unsigned long long)mod, st_sz, (unsigned long long)alloc,
        st_planes, out->num_planes,
        out->num_planes ? (unsigned long long)out->planes[0].stride_in_bytes : 0ull);

    /* The plane vector was allocated by platform libc++ inside libui. Do not
     * run the NDK vector destructor on it; leak the small metadata allocation
     * for the lifetime of the process (a handful of buffers per session). */

    if (!out->has_modifier || !out->has_fourcc || !out->has_alloc_size || out->num_planes == 0) {
        char buf[240];
        snprintf(buf, sizeof(buf),
                 "missing fields fourcc_st=%d has_fourcc=%u mod_st=%d has_mod=%u sz_st=%d "
                 "has_sz=%u planes_st=%d n=%u",
                 st_fourcc, out->has_fourcc, st_mod, out->has_modifier, st_sz, out->has_alloc_size,
                 st_planes, out->num_planes);
        set_err(buf);
        return -5;
    }
    if (out->planes[0].stride_in_bytes == 0) {
        set_err("plane 0 stride is 0");
        return -6;
    }
    return 0;
}
