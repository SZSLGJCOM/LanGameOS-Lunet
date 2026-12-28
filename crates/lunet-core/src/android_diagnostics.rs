//! Process-owned Android diagnostics. JNI callers use bounded background executors; only the
//! fatal callback waits briefly for the shared durable log acknowledgement.
use jni::{
    Env, EnvUnowned,
    objects::{JByteArray, JClass, JString},
    sys::{jboolean, jint, jstring},
};
use langameos_support::{
    DiagnosticCategory, DiagnosticLog, DiagnosticLogCategory, DiagnosticLogGuard,
    DiagnosticPanicHookGuard, DiagnosticProduct, DiagnosticReportDraft, DiagnosticSeverity,
    ReportIdentity, ReportOutbox,
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

mod evidence;

static OWNER: Mutex<Option<Arc<AndroidDiagnostics>>> = Mutex::new(None);
pub(crate) struct AndroidDiagnostics {
    pub(crate) outbox: ReportOutbox,
    pub(crate) log: DiagnosticLog,
    root: PathBuf,
    version: String,
    _guard: Mutex<DiagnosticLogGuard>,
    _panic: DiagnosticPanicHookGuard,
    evidence: tokio::sync::Mutex<()>,
}
/// Best-effort application event for native subsystems; silently skipped before diagnostics start.
pub(crate) fn record_application(event: Value) {
    if let Ok(owner) = current() {
        let _ = owner.log.record(DiagnosticLogCategory::Application, event);
    }
}

/// Queue an application event and wait for the log worker to fsync it.
pub(crate) fn record_application_persistent(event: Value, timeout: Duration) {
    if let Ok(owner) = current() {
        let _ = owner.log.record_persistent(DiagnosticLogCategory::Application, event, timeout);
    }
}

pub(crate) fn current() -> Result<Arc<AndroidDiagnostics>, String> {
    OWNER
        .lock()
        .map_err(|_| "诊断服务暂不可用")?
        .clone()
        .ok_or_else(|| "诊断服务正在准备，请稍后重试".into())
}

impl AndroidDiagnostics {
    async fn recover(&self) -> Result<(), String> {
        self.outbox.recover_panic_reports().await.map_err(display)?;
        let root = self.root.clone();
        let events = tokio::task::spawn_blocking(move || evidence::read_fatal_events(&root))
            .await
            .map_err(display)??;
        for event in events {
            let key = format!(
                "jvm:{}:{}",
                event["sessionId"].as_str().unwrap_or_default(),
                event["sequence"].as_u64().unwrap_or_default()
            );
            let draft = DiagnosticReportDraft {
                occurred_at_unix_ms: event["timestampUnixMs"].as_u64(),
                session_id: event["sessionId"].as_str().map(str::to_owned),
                category: DiagnosticCategory::ApplicationError,
                severity: DiagnosticSeverity::Fatal,
                component: "lunet.android".into(),
                message: event["data"]["message"]
                    .as_str()
                    .unwrap_or("Android uncaught exception")
                    .into(),
                stack_trace: event["data"]["stackTrace"].as_str().map(str::to_owned),
                user_description: None,
                runtime: json!({"capture":"android_uncaught_exception","sourceAppVersion":event["data"]["applicationVersion"]}),
            };
            self.import(draft, &key).await?;
        }
        Ok(())
    }

    async fn import(&self, mut draft: DiagnosticReportDraft, key: &str) -> Result<(), String> {
        if key.is_empty() || key.len() > 128 {
            return Err("诊断证据标识无效".into());
        }
        let _operation = self
            .evidence
            .try_lock()
            .map_err(|_| "诊断服务正忙，请稍后重试")?;
        let path = self.root.join("android-evidence.json");
        let cursor = path.clone();
        let mut consumed = tokio::task::spawn_blocking(move || evidence::read_cursor(&cursor))
            .await
            .map_err(display)??;
        if consumed.iter().any(|value| value == key) {
            return Ok(());
        }
        if !draft.runtime.is_object() {
            draft.runtime = json!({});
        }
        self.outbox
            .with_recovered_identity(
                draft.runtime["sourceAppVersion"]
                    .as_str()
                    .unwrap_or("unknown")
                    .into(),
                None,
            )
            .map_err(display)?
            .create_recovered(key, draft)
            .await
            .map_err(display)?;
        consumed.push(key.into());
        tokio::task::spawn_blocking(move || evidence::write_cursor(&path, &consumed))
            .await
            .map_err(display)?
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_DiagnosticNative_initialize(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    root: JString<'_>,
    version: JString<'_>,
) -> jboolean {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| -> Result<(), String> {
            let root: PathBuf = String::from(root.mutf8_chars(env).map_err(display)?).into();
            let version: String = version.mutf8_chars(env).map_err(display)?.into();
            let owner = {
                let mut slot = OWNER.lock().map_err(|_| "诊断服务所有者不可用")?;
                if let Some(owner) = slot.as_ref() {
                    owner.clone()
                } else {
                    let (log, guard) = DiagnosticLog::open(&root).map_err(display)?;
                    let root = root.canonicalize().map_err(display)?;
                    let panic = log.install_panic_hook().map_err(display)?;
                    if let Err(error) = log.install_tracing() {
                        let _ = log.record(
                            DiagnosticLogCategory::Startup,
                            json!({"event":"tracing_unavailable","reason":error.to_string()}),
                        );
                    }
                    let outbox = ReportOutbox::new(
                        &root,
                        ReportIdentity {
                            product: DiagnosticProduct::Lunet,
                            app_version: version.clone(),
                            build_id: None,
                        },
                    )
                    .map_err(display)?;
                    let owner = Arc::new(AndroidDiagnostics {
                        outbox,
                        log,
                        root,
                        version,
                        _guard: Mutex::new(guard),
                        _panic: panic,
                        evidence: tokio::sync::Mutex::new(()),
                    });
                    *slot = Some(owner.clone());
                    owner
                }
            };
            let _ = owner.log.record(
            DiagnosticLogCategory::Startup,
            json!({"event":"lunet_started","capture":"rust_and_android","applicationVersion":owner.version}),
        );
            Ok(())
        })();
        match result {
            Ok(()) => jni::sys::JNI_TRUE,
            Err(error) => {
                crate::android_jni::throw_state(env, error);
                jni::sys::JNI_FALSE
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_DiagnosticNative_capture(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    input: JByteArray<'_>,
    fatal: jboolean,
) -> jboolean {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| -> Result<(), String> {
            let payload = payload(env, &input, 32 * 1024)?;
            let owner = current()?;
            let mut draft: DiagnosticReportDraft =
                serde_json::from_slice(&payload).map_err(|_| "诊断事件格式无效")?;
            draft.session_id = Some(owner.log.session_id().into());
            if fatal == jni::sys::JNI_TRUE {
                // Keep serialized evidence inside the shared log's 3 KiB input budget.
                owner.log.record_persistent(DiagnosticLogCategory::Crash,json!({"event":"android_uncaught","applicationVersion":owner.version,"message":bounded(&draft.message,512),"stackTrace":bounded(draft.stack_trace.as_deref().unwrap_or_default(),768)}),Duration::from_millis(250)).map_err(display)?;
                return Ok(());
            }
            let _=owner.log.record(DiagnosticLogCategory::Application,json!({"event":"android_failure","component":draft.component,"message":bounded(&draft.message,1024)}));
            crate::android_session::runtime()?
                .block_on(owner.outbox.create(draft))
                .map_err(display)?;
            Ok(())
        })();
        match result {
            Ok(()) => jni::sys::JNI_TRUE,
            Err(error) => {
                crate::android_jni::throw_state(env, error);
                jni::sys::JNI_FALSE
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_DiagnosticNative_importExit(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    input: JByteArray<'_>,
    key: JString<'_>,
) -> jboolean {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| -> Result<(), String> {
            let bytes = payload(env, &input, 16 * 1024)?;
            let draft: DiagnosticReportDraft =
                serde_json::from_slice(&bytes).map_err(|_| "系统退出摘要格式无效")?;
            let key: String = key.mutf8_chars(env).map_err(display)?.into();
            crate::android_session::runtime()?.block_on(current()?.import(draft, &key))
        })();
        match result {
            Ok(()) => jni::sys::JNI_TRUE,
            Err(error) => {
                crate::android_jni::throw_state(env, error);
                jni::sys::JNI_FALSE
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_DiagnosticNative_status(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
) -> jstring {
    crate::android_jni::native_entry(unowned_env, |env| {
        let value = current()
            .map(|owner| json!({"ready":true,"log":owner.log.status()}))
            .unwrap_or_else(|_| json!({"ready":false}));
        match env.new_string(value.to_string()) {
            Ok(value) => value.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_DiagnosticNative_record(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    input: JByteArray<'_>,
) -> jboolean {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| -> Result<(), String> {
            let bytes = payload(env, &input, 3 * 1024)?;
            let event: Value = serde_json::from_slice(&bytes).map_err(|_| "诊断日志格式无效")?;
            current()?
                .log
                .record(DiagnosticLogCategory::Application, event)
                .map_err(display)
        })();
        match result {
            Ok(()) => jni::sys::JNI_TRUE,
            Err(error) => {
                crate::android_jni::throw_state(env, error);
                jni::sys::JNI_FALSE
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_DiagnosticNative_recover(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
) -> jboolean {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| -> Result<(), String> {
            crate::android_session::runtime()?.block_on(current()?.recover())
        })();
        match result {
            Ok(()) => jni::sys::JNI_TRUE,
            Err(error) => {
                crate::android_jni::throw_state(env, error);
                jni::sys::JNI_FALSE
            }
        }
    })
}

/// Device and settings report written before anything else in this log session.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_DiagnosticNative_recordStartup(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    input: JByteArray<'_>,
) -> jboolean {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| -> Result<(), String> {
            let bytes = payload(env, &input, 3 * 1024)?;
            let event: Value = serde_json::from_slice(&bytes).map_err(|_| "设备报告格式无效")?;
            current()?
                .log
                .record(DiagnosticLogCategory::Startup, event)
                .map_err(display)
        })();
        boolean_result(env, result)
    })
}

/// User-requested diagnostic package. Only the device-report category is accepted here; the
/// report stays in private storage until the user explicitly shares or exports it.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_DiagnosticNative_createPackage(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    input: JByteArray<'_>,
) -> jstring {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| -> Result<String, String> {
            let bytes = payload(env, &input, 32 * 1024)?;
            let owner = current()?;
            let mut draft: DiagnosticReportDraft =
                serde_json::from_slice(&bytes).map_err(|_| "诊断包内容格式无效")?;
            if draft.category != DiagnosticCategory::DeviceReport
                || draft.user_description.is_some()
            {
                return Err("诊断包内容格式无效".into());
            }
            draft.session_id = Some(owner.log.session_id().into());
            let summary = crate::android_session::runtime()?
                .block_on(owner.outbox.create(draft))
                .map_err(report_error)?;
            serde_json::to_string(&summary).map_err(display)
        })();
        string_result(env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_DiagnosticNative_list(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
) -> jstring {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| -> Result<String, String> {
            let reports = crate::android_session::runtime()?
                .block_on(current()?.outbox.list())
                .map_err(report_error)?;
            Ok(json!({
                "reports": reports,
                "maxReports": langameos_support::MAX_LOCAL_REPORTS,
                "retentionDays": langameos_support::LOCAL_REPORT_RETENTION_DAYS,
            })
            .to_string())
        })();
        string_result(env, result)
    })
}

/// Redacted report body; the same bytes the share and export paths package.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_DiagnosticNative_read(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    id: JString<'_>,
) -> jstring {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| -> Result<String, String> {
            let id: String = id.mutf8_chars(env).map_err(display)?.into();
            let report = crate::android_session::runtime()?
                .block_on(current()?.outbox.read(&id))
                .map_err(report_error)?;
            serde_json::to_string_pretty(&report).map_err(display)
        })();
        string_result(env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_DiagnosticNative_delete(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    id: JString<'_>,
) -> jboolean {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| -> Result<(), String> {
            let id: String = id.mutf8_chars(env).map_err(display)?.into();
            crate::android_session::runtime()?
                .block_on(current()?.outbox.delete(&id))
                .map_err(report_error)
        })();
        boolean_result(env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_DiagnosticNative_clear(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
) -> jint {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| -> Result<usize, String> {
            crate::android_session::runtime()?
                .block_on(current()?.outbox.clear())
                .map_err(report_error)
        })();
        match result {
            Ok(removed) => jint::try_from(removed).unwrap_or(jint::MAX),
            Err(error) => {
                crate::android_jni::throw_state(env, error);
                -1
            }
        }
    })
}

fn boolean_result(env: &mut Env<'_>, result: Result<(), String>) -> jboolean {
    match result {
        Ok(()) => jni::sys::JNI_TRUE,
        Err(error) => {
            crate::android_jni::throw_state(env, error);
            jni::sys::JNI_FALSE
        }
    }
}

fn string_result(env: &mut Env<'_>, result: Result<String, String>) -> jstring {
    let value = result.and_then(|value| env.new_string(value).map_err(display));
    match value {
        Ok(value) => value.into_raw(),
        Err(error) => {
            crate::android_jni::throw_state(env, error);
            std::ptr::null_mut()
        }
    }
}

/// User-facing wording for outbox failures; detailed causes stay in the sanitized log.
fn report_error(error: langameos_support::ReportError) -> String {
    use langameos_support::ReportError;
    match error {
        ReportError::NotFound => "这份报告已不在本机".into(),
        ReportError::Busy => "诊断服务正忙，请稍后重试".into(),
        ReportError::Capacity => "本机报告已满，请先清理不需要的报告".into(),
        ReportError::Conflict => "这份报告正在使用中，暂时不能删除".into(),
        ReportError::Invalid(_) => "本机报告文件已损坏，可清理后重新生成".into(),
        error => display(error),
    }
}

fn payload(env: &mut Env<'_>, value: &JByteArray<'_>, limit: usize) -> Result<Vec<u8>, String> {
    let size = value.len(env).map_err(display)?;
    if !(1..=limit).contains(&size) {
        return Err("诊断事件超过大小限制".into());
    }
    env.convert_byte_array(value).map_err(display)
}
fn bounded(value: &str, bytes: usize) -> String {
    let mut end = bytes.min(value.len());
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end]
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}
fn display(error: impl std::fmt::Display) -> String {
    langameos_support::sanitize_diagnostic_text(&error.to_string(), 1024)
}
