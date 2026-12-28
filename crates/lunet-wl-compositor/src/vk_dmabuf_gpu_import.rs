//! Vulkan dma-buf import is opt-in. The failure switch exercises CPU fallback.

use std::ffi::OsStr;

fn enabled(value: Option<&OsStr>) -> bool {
    value.is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

pub fn vk_dmabuf_gpu_import_enabled() -> bool {
    enabled(std::env::var_os("LUNET_VK_DMABUF_GPU_IMPORT").as_deref())
}

pub fn vk_dmabuf_gpu_import_force_fail() -> bool {
    enabled(std::env::var_os("LUNET_VK_DMABUF_GPU_IMPORT_FORCE_FAIL").as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_requires_an_explicit_request() {
        assert!(!enabled(None));
        for value in ["1", "true", "TRUE"] {
            assert!(enabled(Some(OsStr::new(value))));
        }
        for value in ["0", "false", "yes", " 1 ", ""] {
            assert!(!enabled(Some(OsStr::new(value))));
        }
    }
}
