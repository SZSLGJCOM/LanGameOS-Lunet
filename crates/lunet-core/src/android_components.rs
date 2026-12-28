//! `ComponentNative.call(request)`: JSON bridge to [`crate::components_api`].

use jni::EnvUnowned;
use jni::objects::{JClass, JString};
use jni::sys::jstring;
use lunet_components::tier::GpuTier;
use lunet_pc_runtime::gpu::classify;

use crate::android_guest_session::gpu_probe_input;
use crate::android_jni::{native_entry, throw_state};
use crate::components_api::handle;

/// Device tier from the same probe the route decision uses.
pub(crate) fn device_tier() -> GpuTier {
    crate::components_api::component_tier(&classify(&gpu_probe_input(None)))
}

/// Returns the JSON response, or throws `IllegalStateException` with a user-facing message.
/// Blocking (hashing, fsync): call from a worker thread only.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ComponentNative_call(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    request: JString<'_>,
) -> jstring {
    native_entry(unowned_env, |env| {
        let outcome = request
            .mutf8_chars(env)
            .map_err(|e| e.to_string())
            .and_then(|text| handle(&String::from(text), device_tier));
        match outcome.and_then(|text| env.new_string(text).map_err(|e| e.to_string())) {
            Ok(value) => value.into_raw(),
            Err(message) => {
                throw_state(env, message);
                std::ptr::null_mut()
            }
        }
    })
}
