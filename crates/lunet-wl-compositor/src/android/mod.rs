//! Android presentation glue: the `ANativeWindow` handed over from the app's `SurfaceView` and
//! the Vulkan/EGL presenters that import guest LINEAR dma-buf frames (AHB path preferred).

#[cfg(target_os = "android")]
pub mod ahb;
#[cfg(target_os = "android")]
pub mod log;
#[cfg(target_os = "android")]
pub mod vk_present;
#[cfg(target_os = "android")]
mod vk_ahb;
#[cfg(target_os = "android")]
mod vk_sync;
#[cfg(target_os = "android")]
pub mod vk_import_probe;
#[cfg(target_os = "android")]
pub mod egl_present;
#[cfg(target_os = "android")]
pub mod ahb_direct_layer;
#[cfg(target_os = "android")]
pub mod ahb_gpu_host;
#[cfg(target_os = "android")]
pub mod guest_ahb_scanout;
#[cfg(target_os = "android")]
pub mod host_ahb_pool;
#[cfg(target_os = "android")]
pub mod framegen;
#[cfg(target_os = "android")]
mod framegen_spv;
#[cfg(target_os = "android")]
mod framegen_vk;
#[cfg(target_os = "android")]
mod gralloc_mapper;
pub mod gralloc_helper;

use ash::khr::android_surface;
use ash::prelude::VkResult;
use ash::vk;
use ndk::native_window::NativeWindow;

/// The app window the compositor presents into.
pub struct PresentWindow {
    window: NativeWindow,
}

impl PresentWindow {
    pub fn new(window: NativeWindow) -> Self {
        Self { window }
    }

    pub fn size(&self) -> (u32, u32) {
        (
            u32::try_from(self.window.width()).unwrap_or(0),
            u32::try_from(self.window.height()).unwrap_or(0),
        )
    }

    /// Borrow the underlying `ANativeWindow` pointer (reference counted by `NativeWindow`).
    pub fn as_native_ptr(&self) -> *mut std::ffi::c_void {
        self.window.ptr().as_ptr().cast()
    }

    /// Create a `VkSurfaceKHR` for this window.
    ///
    /// # Safety
    /// `instance` must have been created from `entry` with `VK_KHR_android_surface` enabled, and
    /// the returned surface must be destroyed before `instance` and before this window is dropped.
    pub unsafe fn create_vk_surface(
        &self,
        entry: &ash::Entry,
        instance: &ash::Instance,
    ) -> VkResult<vk::SurfaceKHR> {
        let loader = android_surface::Instance::new(entry, instance);
        let info = vk::AndroidSurfaceCreateInfoKHR::default()
            .window(self.window.ptr().as_ptr().cast());
        // SAFETY: the caller upholds the instance/lifetime contract above; the window pointer is
        // a live `ANativeWindow` owned (and reference counted) by `self.window`.
        unsafe { loader.create_android_surface(&info, None) }
    }
}
