use super::SESSION;
use jni::{
    EnvUnowned, JValue,
    objects::{JClass, JLongArray, JObject},
    sys::{jlong, jobject},
};
use std::sync::atomic::Ordering;

pub(super) fn next_audio(
    session: &super::AndroidSession,
) -> Result<Option<crate::LunetAudioFrame>, String> {
    session
        .sink
        .audio
        .as_ref()
        .ok_or("This session has no audio authorization")?
        .take()
        .map_err(|error| error.to_string())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_pollAudioFrame(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
) -> jobject {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| -> Result<Option<JObject<'_>>, String> {
            let slot = SESSION.lock().map_err(|_| "Lunet session lock poisoned")?;
            let session = slot
                .as_ref()
                .filter(|session| session.id == handle as u64)
                .ok_or("Lunet session is closed")?;
            let Some(frame) = next_audio(session)? else {
                return Ok(None);
            };
            drop(slot);
            let payload = env
                .byte_array_from_slice(&frame.packet.payload)
                .map_err(|error| error.to_string())?;
            env.new_object(
                jni::jni_str!("com/langame/lunet/CompressedAudioFrame"),
                jni::jni_sig!("([BJZ)V"),
                &[
                    JValue::Object(payload.as_ref()),
                    JValue::Long(frame.packet.timing.timestamp.media_time_us as jlong),
                    JValue::Bool(frame.discontinuity),
                ],
            )
            .map(Some)
            .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some(frame)) => frame.into_raw(),
            Ok(None) => std::ptr::null_mut(),
            Err(error) => {
                crate::android_jni::throw_state(env, error);
                std::ptr::null_mut()
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_recordAudioPlayback(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    values: JLongArray<'_>,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| -> Result<(), String> {
            if values.len(env).map_err(|error| error.to_string())? != 3 {
                return Err("Invalid audio playback receipt".to_owned());
            }
            let mut counts = [0i64; 3];
            values
                .get_region(env, 0, &mut counts)
                .map_err(|error| error.to_string())?;
            if counts.iter().any(|value| *value < 0) {
                return Err("Invalid negative audio playback receipt".to_owned());
            }
            let slot = SESSION.lock().map_err(|_| "Lunet session lock poisoned")?;
            if let Some(session) = slot.as_ref().filter(|session| session.id == handle as u64) {
                session
                    .sink
                    .audio_decoded_frames
                    .store(counts[0] as u64, Ordering::Relaxed);
                session
                    .sink
                    .audio_played_frames
                    .store(counts[1] as u64, Ordering::Relaxed);
                session
                    .sink
                    .audio_non_silent_samples
                    .store(counts[2] as u64, Ordering::Relaxed);
            }
            Ok(())
        })();
        if let Err(error) = result {
            crate::android_jni::throw_state(env, error);
        }
    })
}
