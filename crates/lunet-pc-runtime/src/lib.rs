//! Platform-independent contracts for Lunet on-device Linux game sessions.
//!
//! Describes guest components, session state and local and streaming launch decisions.
//! Process execution and Android presentation are owned by the guest launcher and JNI host.
//! See `docs/lunet-pc-runtime.md`. This crate only holds platform-independent contracts;
//! It does not provide a Linux distribution, Steam client or Windows streaming host.

pub mod audio;
pub mod backend;
pub mod compositor;
pub mod present_pipeline;
pub mod present_transfer;
pub mod host_ahb_export;
pub mod host_export_image;
pub mod host_export_swapchain;
pub mod host_export_frame;
pub mod host_export_session;
pub mod host_export_helper;
pub mod container;
pub mod driver_plan;
pub mod engineering_guest_env;
pub mod gamepad;
pub mod gpu;
pub mod health;
pub mod icd_report;
pub mod launcher;
pub mod manifest;
pub mod overlay;
pub mod panvk_assemble;
pub mod panvk_collect;
pub mod perf_governor;
pub mod turnip_assemble;
pub mod turnip_collect;
pub mod profile;
pub mod ringbuf;
pub mod route;
pub mod session;
pub mod present_watchdog_policy;
#[cfg(test)]
mod present_watchdog_policy_tests;
pub mod steam_library;
pub mod version;
pub mod wine_dxvk;
pub mod wine_dxvk_log;

