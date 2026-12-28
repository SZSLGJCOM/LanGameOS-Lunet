//! Install and select runtime components for local guest sessions.
//!
//! [`manifest::Catalog`] describes the available builds. [`tier`] filters them for the
//! device GPU. [`download`] validates resumed transfers, and [`store::Store`] journals
//! installation changes so interrupted transactions can be recovered.
//!
//! [`session`] pins the selected builds for the lifetime of a guest session. [`extract`]
//! prepares their files, and [`wine_prefix`] installs the pinned graphics DLLs.
//! [`last_good_combo_store`] persists candidate and last-known-good selections.

pub mod consistency;
pub mod d3d12_detect;
pub mod desktop;
pub mod direct_history;
pub mod direct_launch;
pub mod download;
pub mod driver_update;
pub mod error;
pub mod extract;
pub mod fex_config;
pub mod game_config;
pub mod game_presets;
pub mod game_trial;
pub mod gog_library;
pub mod guest_scripts;
pub mod input_profile;
pub mod last_good_combo;
pub mod last_good_combo_store;
pub mod library;
pub mod maintenance;
pub mod manifest;
pub mod perf;
pub mod session;
pub mod setup_bundle;
pub mod signature;
pub mod steam_compat;
pub mod store;
pub mod tier;
pub mod title_library;
pub mod wine_fonts;
pub mod wine_prefix;

pub use error::ComponentError;

#[cfg(test)]
mod catalog_tests;
#[cfg(test)]
mod game_config_tests;
#[cfg(test)]
mod game_launch_tests;
#[cfg(test)]
mod guest_runtime_tests;
#[cfg(test)]
mod last_good_combo_store_tests;
#[cfg(test)]
mod last_good_combo_tests;
#[cfg(test)]
mod library_paths_tests;
#[cfg(test)]
mod perf_tests;
#[cfg(test)]
mod session_tests;
#[cfg(test)]
mod store_maintenance_tests;
#[cfg(test)]
mod test_fixtures;
#[cfg(test)]
mod tests;
