use super::gamepad::PAD_SLOT;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// RAII owner of the Android Bionic `liblunet-vk-host.so` Vendor-Vulkan Bridge server process.
pub(super) struct VkBridgeHostGuard {
    child: std::process::Child,
    sock_path: PathBuf,
}

impl VkBridgeHostGuard {
    pub(super) fn spawn(
        host_bin: &str,
        runtime_dir: &Path,
        host_export_sock: &Path,
        pipeline_cache_path: Option<&Path>,
        cpu_mask: Option<&str>,
        verbose: bool,
    ) -> Result<Self, String> {
        let sock_path = runtime_dir.join(crate::guest_evdev_shim::VK_BRIDGE_SOCK_NAME);
        let _ = std::fs::remove_file(&sock_path);
        let log_path = runtime_dir.join("vk-bridge-host.log");
        let log_file = std::fs::File::create(&log_path)
            .map_err(|e| format!("create vk-bridge-host.log: {e}"))?;
        let stderr_cfg = std::process::Stdio::from(log_file);
        let mut cmd = std::process::Command::new(host_bin);
        cmd.arg("--socket")
            .arg(&sock_path)
            .env("LUNET_HOST_EXPORT_SOCKET", host_export_sock)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(stderr_cfg);
        if let Some(cache_path) = pipeline_cache_path {
            if let Some(parent) = cache_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            cmd.env("LUNET_VK_PIPELINE_CACHE_PATH", cache_path);
        }
        if let Some(mask) = cpu_mask.filter(|m| !m.trim().is_empty()) {
            cmd.env("LUNET_VK_HOST_CPU_MASK", mask.trim());
        }
        if verbose {
            cmd.arg("--verbose");
        }
        let mut child = cmd.spawn().map_err(|e| format!("spawn {host_bin}: {e}"))?;
        // Wait up to 2 s for the listening Unix socket to appear.
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if sock_path.exists() {
                return Ok(Self { child, sock_path });
            }
            if let Ok(Some(status)) = child.try_wait() {
                let tail = std::fs::read_to_string(&log_path).unwrap_or_default();
                return Err(format!(
                    "vk-bridge-host exited early ({status}): {}",
                    tail.trim()
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        let _ = child.wait();
        let tail = std::fs::read_to_string(&log_path).unwrap_or_default();
        Err(format!(
            "vk-bridge-host did not bind {} within 2s: {}",
            sock_path.display(),
            tail.trim()
        ))
    }

    pub(super) fn pid(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for VkBridgeHostGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            unsafe extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            const SIGTERM: i32 = 15;
            unsafe {
                kill(self.child.id() as i32, SIGTERM);
            }
        }
        reap(&mut self.child, Duration::from_millis(400));
        let _ = std::fs::remove_file(&self.sock_path);
    }
}

/// RAII owner of the Android host sidecar `liblunet-evdevd.so` process used in PRoot-free
/// `GuestRuntimeMode::NativeDirect` mode (where static musl `lunet-evdevd` cannot wrap the
/// guest via `ld-linux-aarch64.so.1`, so it serves `<runtime_dir>/evdev/<slot>.sock` directly
/// from `<runtime_dir>/input.ring`).
pub(super) struct EvdevdHostGuard {
    child: std::process::Child,
    socket_dir: PathBuf,
}

impl EvdevdHostGuard {
    pub(super) fn spawn(
        evdevd_bin: &str,
        runtime_dir: &Path,
        rootfs: &str,
        ldso: &str,
        exec_helper: Option<&str>,
    ) -> Result<Self, String> {
        use std::os::unix::fs::FileTypeExt;

        let ring_path = runtime_dir.join(lunet_guest_launcher::INPUT_RING_NAME);
        let socket_dir = runtime_dir.join("evdev");
        std::fs::create_dir_all(&socket_dir)
            .map_err(|e| format!("create evdev socket dir: {e}"))?;
        // Remove any stale slot sockets from earlier sessions so guests never connect to dead paths.
        remove_slot_sockets(&socket_dir);
        let slot = socket_dir.join(format!("{PAD_SLOT}.sock"));
        if slot
            .try_exists()
            .map_err(|e| format!("check evdev slot: {e}"))?
        {
            return Err(format!("stale evdev socket: {}", slot.display()));
        }
        let log_path = runtime_dir.join("evdevd.log");
        let spawn = |mut cmd: std::process::Command| {
            let stderr = std::fs::File::create(&log_path)
                .map(std::process::Stdio::from)
                .unwrap_or_else(|_| std::process::Stdio::null());
            cmd.env("LUNET_INPUT_RING", &ring_path)
                .env("LUNET_EVDEV_SOCKET_DIR", &socket_dir)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(stderr)
                .spawn()
        };
        // Static musl helpers run directly. For a shipped glibc helper Android
        // returns ENOENT for its Linux PT_INTERP even though the APK file exists.
        let child = match spawn(std::process::Command::new(evdevd_bin)) {
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound && Path::new(evdevd_bin).is_file() =>
            {
                spawn(lunet_guest_launcher::native_guest::glibc_sidecar(
                    evdevd_bin,
                    rootfs,
                    ldso,
                    exec_helper,
                ))
            }
            result => result,
        }
        .map_err(|e| format!("spawn {evdevd_bin}: {e}"))?;
        // The daemon can stay alive after a failed ATTACH. Wait for its actual
        // slot listener before Wine starts enumerating controllers.
        let mut guard = Self { child, socket_dir };
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(status) = guard.child.try_wait().map_err(|e| format!("evdevd: {e}"))? {
                let tail = std::fs::read_to_string(&log_path).unwrap_or_default();
                return Err(format!(
                    "lunet-evdevd exited early ({status}): {}",
                    tail.trim()
                ));
            }
            if std::fs::symlink_metadata(&slot).is_ok_and(|m| m.file_type().is_socket()) {
                return Ok(guard);
            }
            if Instant::now() >= deadline {
                return Err(format!("evdev socket not ready: {}", slot.display()));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub(super) fn pid(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for EvdevdHostGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            unsafe extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            const SIGTERM: i32 = 15;
            // A startup error may already have reaped this PID.
            if matches!(self.child.try_wait(), Ok(None)) {
                unsafe {
                    kill(self.child.id() as i32, SIGTERM);
                }
            }
        }
        reap(&mut self.child, Duration::from_millis(300));
        remove_slot_sockets(&self.socket_dir);
    }
}

fn reap(child: &mut std::process::Child, grace: Duration) {
    let deadline = Instant::now() + grace;
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn remove_slot_sockets(socket_dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(socket_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) == Some("sock") {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}
