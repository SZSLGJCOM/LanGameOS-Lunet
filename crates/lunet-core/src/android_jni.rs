use crate::{
    LunetDecoderProbe, LunetDecoderProbeOutcome, LunetDeviceClass, LunetPlaybackCapabilities,
    LunetPlaybackTarget,
};
use jni::{
    Env, EnvUnowned,
    objects::{JClass, JString},
    sys::{JNI_FALSE, JNI_TRUE, jboolean, jint},
};
use lunet_stream_transport::MediaFrameCadence;

/// The platform calls this only after a rendered-frame callback for the active
/// Surface. Enumeration, configure(), and decoded output alone are insufficient.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)] // Fixed Java native method signature.
pub extern "system" fn Java_com_langame_lunet_NativeBridge_acceptSurfaceProbe(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    mime: JString<'_>,
    width: jint,
    height: jint,
    numerator: jint,
    denominator: jint,
    hardware: jboolean,
    rendered_frames: jint,
) -> jboolean {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| {
            let mime: String = mime.mutf8_chars(env).ok()?.into();
            let codec = crate::android_decoder_codec(&mime)?;
            let cadence = MediaFrameCadence::new(
                u32::try_from(numerator).ok()?,
                u32::try_from(denominator).ok()?,
            )
            .ok()?;
            let target = LunetPlaybackTarget::new(
                u32::try_from(width).ok()?,
                u32::try_from(height).ok()?,
                cadence,
            )
            .ok()?;
            if hardware != JNI_TRUE || rendered_frames < 1 {
                return None;
            }
            LunetPlaybackCapabilities::from_probes(
                LunetDeviceClass::Phone,
                target,
                [LunetDecoderProbe {
                    target,
                    codec,
                    outcome: LunetDecoderProbeOutcome::HardwareSurfaceReady,
                }],
            )
            .ok()
        })();
        if result.is_some() {
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    })
}

/// Every exported native call initializes JNI and contains panics within the Java boundary.
pub(crate) fn native_entry<'local, T: Default>(
    mut env: EnvUnowned<'local>,
    call: impl FnOnce(&mut Env<'local>) -> T,
) -> T {
    env.with_env(|env| Ok::<_, jni::errors::Error>(call(env)))
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

/// A pending exception is returned to Java when the exported method leaves its JNI frame.
pub(crate) fn throw_state(env: &mut Env<'_>, message: impl AsRef<str>) {
    let _ = env.throw_new(
        jni::jni_str!("java/lang/IllegalStateException"),
        jni::strings::JNIString::new(message),
    );
}
