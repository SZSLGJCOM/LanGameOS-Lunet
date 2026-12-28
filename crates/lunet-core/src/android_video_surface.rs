//! Metadata-only JNI for the enhancement worker's existing output Surface.
//! Pixels and producer ownership stay with Android EGL/MediaCodec.

use crate::android_jni::{native_entry, throw_state};
use jni::{
    Env, EnvUnowned,
    objects::{JClass, JObject},
    sys::jint,
};

/// Called after EGL window creation, which may reset the native window's dataspace.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_configureEnhancementOutputSrgb(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    surface: JObject<'_>,
) -> jint {
    native_entry(unowned_env, |env| native::configure_srgb(env, &surface))
}

fn fail(env: &mut Env<'_>, message: impl AsRef<str>) -> jint {
    // fromSurface may already have raised a Java exception; retain its cause.
    if !env.exception_check() {
        throw_state(env, message);
    }
    0
}

#[cfg(target_os = "android")]
mod native {
    use super::{Env, JObject, fail, jint};
    use jni::sys::{JNIEnv, jobject};
    use std::ptr::NonNull;

    // android/data_space.h: BT709 primaries | sRGB transfer | full range.
    const ADATASPACE_SRGB: jint = (1 << 16) | (2 << 22) | (1 << 27);

    #[repr(C)]
    struct ANativeWindow {
        _private: [u8; 0],
    }

    #[link(name = "android")]
    unsafe extern "C" {
        fn ANativeWindow_fromSurface(env: *mut JNIEnv, surface: jobject) -> *mut ANativeWindow;
    }

    // Dataspace APIs are exported by libnativewindow, not libandroid. An explicit
    // dependency is required for Android's runtime linker to resolve these symbols.
    #[link(name = "nativewindow")]
    unsafe extern "C" {
        fn ANativeWindow_setBuffersDataSpace(window: *mut ANativeWindow, data_space: jint) -> jint;
        fn ANativeWindow_getBuffersDataSpace(window: *mut ANativeWindow) -> jint;
        fn ANativeWindow_release(window: *mut ANativeWindow);
    }

    /// Owns only the reference acquired by fromSurface, never the producer connection.
    struct WindowRef(NonNull<ANativeWindow>);

    impl WindowRef {
        fn from_surface(env: &mut Env<'_>, surface: &JObject<'_>) -> Option<Self> {
            if env.exception_check() {
                return None;
            }
            if surface.as_raw().is_null() {
                fail(env, "Enhancement output Surface is null");
                return None;
            }
            // SAFETY: the Java method accepts android.view.Surface. Its local reference
            // and this thread's JNIEnv remain valid for this call. Success acquires one
            // native reference, immediately owned by WindowRef and released on every exit.
            let window = unsafe { ANativeWindow_fromSurface(env.get_raw(), surface.as_raw()) };
            let Some(window) = NonNull::new(window).map(Self) else {
                fail(env, "Enhancement output Surface has no native window");
                return None;
            };
            if env.exception_check() {
                return None;
            }
            Some(window)
        }

        fn data_space(&self) -> jint {
            // SAFETY: this reference keeps the native window alive for the NDK call.
            unsafe { ANativeWindow_getBuffersDataSpace(self.0.as_ptr()) }
        }
    }

    impl Drop for WindowRef {
        fn drop(&mut self) {
            // SAFETY: fromSurface acquired exactly this reference; Drop releases it once.
            unsafe { ANativeWindow_release(self.0.as_ptr()) };
        }
    }

    pub(super) fn configure_srgb(env: &mut Env<'_>, surface: &JObject<'_>) -> jint {
        let Some(window) = WindowRef::from_surface(env, surface) else {
            return 0;
        };
        // SAFETY: WindowRef holds a live window; this fixed dataspace is defined by
        // the NDK. Both dataspace APIs are available since API 28 (Lunet minSdk 29).
        let status =
            unsafe { ANativeWindow_setBuffersDataSpace(window.0.as_ptr(), ADATASPACE_SRGB) };
        if status != 0 {
            return fail(
                env,
                format!("Cannot set enhancement output sRGB dataspace: {status}"),
            );
        }
        let actual = window.data_space();
        if actual != ADATASPACE_SRGB {
            return fail(
                env,
                format!("Enhancement output sRGB dataspace readback mismatch: {actual}"),
            );
        }
        actual
    }
}

// Keep desktop android-jni feature checks linkable without an Android system library.
#[cfg(not(target_os = "android"))]
mod native {
    use super::{Env, JObject, fail, jint};

    pub(super) fn configure_srgb(env: &mut Env<'_>, _surface: &JObject<'_>) -> jint {
        fail(env, "Enhancement output dataspace requires Android")
    }
}
