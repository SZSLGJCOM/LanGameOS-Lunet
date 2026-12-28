//! Where the compositor listens and how the guest finds it.

use std::path::{Path, PathBuf};

/// Wayland socket name used for every Lunet guest session.
pub const DISPLAY_NAME: &str = "wayland-lunet";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SocketError {
    RelativeRuntimeDir(PathBuf),
    /// `sockaddr_un.sun_path` holds 108 bytes including the terminator.
    PathTooLong(usize),
}

/// Maximum socket path length accepted by the kernel (excluding the NUL).
pub const SUN_PATH_MAX: usize = 107;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocketPlan {
    pub runtime_dir: PathBuf,
    pub display: &'static str,
}

impl SocketPlan {
    pub fn new(runtime_dir: &Path) -> Result<Self, SocketError> {
        if !runtime_dir.is_absolute() && !runtime_dir.starts_with("/") {
            return Err(SocketError::RelativeRuntimeDir(runtime_dir.to_path_buf()));
        }
        let plan = Self {
            runtime_dir: runtime_dir.to_path_buf(),
            display: DISPLAY_NAME,
        };
        let len = plan.socket_path().as_os_str().len();
        if len > SUN_PATH_MAX {
            return Err(SocketError::PathTooLong(len));
        }
        Ok(plan)
    }

    pub fn socket_path(&self) -> PathBuf {
        self.runtime_dir.join(self.display)
    }

    /// Product host-export session socket (`INTERFACE.md` §12.2.4).
    /// Same inode as guest `/run/lunet/host-export.sock`. Never `/data/local/tmp`.
    pub fn host_export_path(&self) -> PathBuf {
        self.runtime_dir.join(lunet_pc_runtime::host_export_swapchain::SOCKET_NAME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_lives_in_the_runtime_dir() {
        let plan = SocketPlan::new(Path::new("/data/user/0/com.langame.lunet/files/run"))
            .expect("plan");
        assert_eq!(plan.display, DISPLAY_NAME);
        assert!(plan.socket_path().ends_with(DISPLAY_NAME));
        assert!(plan.host_export_path().ends_with("host-export.sock"));
    }

    #[test]
    fn relative_and_overlong_dirs_are_rejected() {
        assert!(matches!(
            SocketPlan::new(Path::new("run")),
            Err(SocketError::RelativeRuntimeDir(_))
        ));
        let long = format!("/{}", "d".repeat(120));
        assert!(matches!(
            SocketPlan::new(Path::new(&long)),
            Err(SocketError::PathTooLong(_))
        ));
    }
}
