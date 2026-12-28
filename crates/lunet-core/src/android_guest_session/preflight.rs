//! Measure the selected Linux driver before the first game, using the same rootfs and PRoot.
use super::{Shared, WorkerFailure, invalid};
use crate::guest_evdev_shim::{GPU_PROBE_GUEST_PATH, GPU_PROBE_SHIPPED_NAME};
use lunet_guest_launcher::{
    Bind, GUEST_RUNTIME_DIR, GuestExit, GuestProcess, SHM_DIR_NAME, SessionDirs, build, session_spec,
};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

pub(super) fn measure(
    dirs: &SessionDirs,
    shared: &Shared,
    store: &Path,
    driver: &Path,
    report: &str,
) -> Result<bool, WorkerFailure> {
    let run = store.join("run");
    std::fs::create_dir_all(run.join(SHM_DIR_NAME))
        .and_then(|_| std::fs::create_dir_all(&dirs.tmp_dir))
        .map_err(|e| invalid(format!("GPU probe directory: {e}")))?;
    let executable = Path::new(&dirs.native_lib_dir).join(GPU_PROBE_SHIPPED_NAME);
    if !executable.is_file() {
        return Err(invalid("缺少图形检测程序，请更新应用。".into()));
    }
    let test_dirs = SessionDirs {
        runtime_dir: run.to_string_lossy().into_owned(),
        ..dirs.clone()
    };
    let manifest = "/opt/lunet/vulkan/icd.json";
    let spec = session_spec(
        &test_dirs,
        "wayland-0",
        vec![
            GPU_PROBE_GUEST_PATH.into(),
            "vkcollect".into(),
            manifest.into(),
            format!("{GUEST_RUNTIME_DIR}/{report}"),
        ],
        vec![
            Bind { host: executable.to_string_lossy().into_owned(), guest: GPU_PROBE_GUEST_PATH.into() },
            Bind { host: driver.to_string_lossy().into_owned(), guest: "/opt/lunet/vulkan".into() },
        ],
        vec![("VK_DRIVER_FILES".into(), manifest.into()), ("VK_ICD_FILENAMES".into(), manifest.into())],
        None,
    );
    let plan = build(&spec).map_err(|e| invalid(format!("GPU probe plan: {e:?}")))?;
    shared.set_status("checking graphics");
    let mut child = GuestProcess::spawn(&plan)
        .map_err(|e| invalid(format!("GPU probe launch: {e}")))?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if shared.stop.load(Ordering::Acquire) {
            return Ok(false);
        }
        if let Some(status) = child.poll().map_err(|e| invalid(format!("GPU probe wait: {e}")))? {
            if status != GuestExit::Clean {
                crate::android_diagnostics::record_application(serde_json::json!({
                    "event": "guest_gpu_probe", "status": format!("{status:?}"),
                    "stderr": child.stderr_tail(),
                }));
                return Err(invalid("图形驱动未通过运行测试，请检查驱动更新。".into()));
            }
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Err(invalid("图形驱动检测超时，请重试。".into()));
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}
