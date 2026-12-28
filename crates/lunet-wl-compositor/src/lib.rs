//! Lunet Wayland compositor for Linux guests.
//!
//! The guest (under PRoot) connects to a Wayland socket in the app's runtime directory, which the
//! launcher binds at `/run/lunet`. [`server`] implements the protocol side with smithay
//! (`wl_compositor`, `wl_shm`, `xdg_shell`, `wl_seat`); [`android`] is the presentation glue that
//! turns an `ANativeWindow` into a Vulkan surface. Path selection, pacing and scaling contracts
//! are shared with the rest of the PC runtime through `lunet_pc_runtime::compositor`.

pub mod socket;
pub mod frame_limiter;
pub mod guest_output;
pub mod host_export_server;
#[cfg(any(test, target_os = "android"))]
mod adaptive_scanout;
pub mod frame_transfer;
pub mod frame_status;
pub mod dmabuf_admit;
pub mod shm_damage;
pub mod cas_sharpen;
pub mod framegen_policy;
pub mod session_effects;
#[cfg(test)]
mod framegen_bench;
pub mod frame_probe;

#[cfg(any(target_os = "linux", target_os = "android"))]
pub mod server;
#[cfg(any(target_os = "linux", target_os = "android"))]
mod sync_file;

#[cfg(any(test, target_os = "android"))]
mod ahb_blit;
pub mod vk_dmabuf_gpu_import;
#[cfg(any(test, target_os = "android"))]
mod present_fps;
#[cfg(any(test, target_os = "linux", target_os = "android"))]
mod cpu_shm_fixture;
pub mod present_cpu_stats;
#[cfg(any(target_os = "linux", target_os = "android"))]
mod diag_log;
pub mod ahb_direct_contract;
pub mod banner_ahb_v1;
pub mod banner_ahb_dispatch;
#[cfg(any(test, target_os = "linux", target_os = "android"))]
mod windowed_rate;

#[cfg(target_os = "android")]
pub mod android;

pub use lunet_pc_runtime::compositor::{PresentCaps, PresentPath, select_present_path};
