//! Windows GDI display enumeration and RAII temporary resolution/refresh-rate switching.

use windows::{
    Win32::Foundation::RECT,
    Win32::Graphics::Gdi::{
        CDS_FULLSCREEN, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
        DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICE_PRIMARY_DEVICE, DISPLAY_DEVICEW,
        ENUM_CURRENT_SETTINGS, EnumDisplayDevicesW, EnumDisplaySettingsExW,
    },
    core::PCWSTR,
};

use crate::display_model::{DisplayDescriptor, DisplayModeSpec, is_virtual_display_adapter};

fn wide_str(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn desktop_adapters() -> impl Iterator<Item = DISPLAY_DEVICEW> {
    (0..)
        .map_while(|index| {
            let mut adapter = DISPLAY_DEVICEW {
                cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            unsafe { EnumDisplayDevicesW(PCWSTR::null(), index, &mut adapter, 0) }
                .as_bool()
                .then_some(adapter)
        })
        .filter(|adapter| adapter.StateFlags.0 & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP.0 != 0)
}

fn current_mode(device: PCWSTR) -> Option<DEVMODEW> {
    let mut mode = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    unsafe { EnumDisplaySettingsExW(device, ENUM_CURRENT_SETTINGS, &mut mode, Default::default()) }
        .as_bool()
        .then_some(mode)
}

#[derive(Clone, Copy, Debug)]
pub enum PointerTarget {
    Primary,
    Virtual { display: RECT, desktop: RECT },
}

/// Query after matching the display mode. Use physical pixels from the same GDI snapshot
/// for both rectangles, including monitors left of or above the primary screen.
pub fn pointer_target(device: Option<&str>) -> Option<PointerTarget> {
    let Some(device) = device else {
        return Some(PointerTarget::Primary);
    };
    let mut display = None;
    let mut desktop = RECT::default();
    for adapter in desktop_adapters() {
        let selected = wide_str(&adapter.DeviceName).eq_ignore_ascii_case(device);
        if selected && adapter.StateFlags.0 & DISPLAY_DEVICE_PRIMARY_DEVICE.0 != 0 {
            return Some(PointerTarget::Primary);
        }
        let mode = current_mode(PCWSTR(adapter.DeviceName.as_ptr()))?;
        let origin = unsafe { mode.Anonymous1.Anonymous2.dmPosition };
        if mode.dmPelsWidth == 0 || mode.dmPelsHeight == 0 {
            return None;
        }
        let rect = RECT {
            left: origin.x,
            top: origin.y,
            right: origin.x.checked_add_unsigned(mode.dmPelsWidth)?,
            bottom: origin.y.checked_add_unsigned(mode.dmPelsHeight)?,
        };
        if selected {
            display = Some(rect);
        }
        desktop.left = desktop.left.min(rect.left);
        desktop.top = desktop.top.min(rect.top);
        desktop.right = desktop.right.max(rect.right);
        desktop.bottom = desktop.bottom.max(rect.bottom);
    }
    // Beyond the 16-bit address space an edge pixel could resolve to a different screen.
    if desktop.left.abs_diff(desktop.right) > 65536 || desktop.top.abs_diff(desktop.bottom) > 65536
    {
        return None;
    }
    Some(PointerTarget::Virtual {
        display: display?,
        desktop,
    })
}

/// Enumerates all desktop-attached Windows displays and their supported display modes.
pub fn list_displays() -> Vec<DisplayDescriptor> {
    let mut displays = Vec::new();
    for adapter in desktop_adapters() {
        let device_name = wide_str(&adapter.DeviceName);
        let adapter_name = wide_str(&adapter.DeviceString);
        let primary = (adapter.StateFlags.0 & DISPLAY_DEVICE_PRIMARY_DEVICE.0) != 0;

        let device_wide = to_wide_null(&device_name);
        let mut monitor = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        let monitor_name = if unsafe {
            EnumDisplayDevicesW(PCWSTR(device_wide.as_ptr()), 0, &mut monitor, 0)
        }
        .as_bool()
        {
            wide_str(&monitor.DeviceString)
        } else {
            String::new()
        };

        let Some(current) = current_mode(PCWSTR(device_wide.as_ptr())) else {
            continue;
        };

        let mut modes = Vec::new();
        let mut mode_index = 0u32;
        loop {
            let mut mode = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            if !unsafe {
                EnumDisplaySettingsExW(
                    PCWSTR(device_wide.as_ptr()),
                    windows::Win32::Graphics::Gdi::ENUM_DISPLAY_SETTINGS_MODE(mode_index),
                    &mut mode,
                    Default::default(),
                )
            }
            .as_bool()
            {
                break;
            }
            mode_index += 1;
            if mode.dmBitsPerPel >= 32
                && mode.dmPelsWidth >= 320
                && mode.dmPelsHeight >= 240
                && mode.dmDisplayFrequency >= 1
            {
                let spec = DisplayModeSpec {
                    width: mode.dmPelsWidth,
                    height: mode.dmPelsHeight,
                    refresh_hz: mode.dmDisplayFrequency,
                };
                if !modes.contains(&spec) {
                    modes.push(spec);
                }
            }
        }
        let virtual_display = is_virtual_display_adapter(&adapter_name, &monitor_name);
        displays.push(DisplayDescriptor {
            device_name,
            adapter_name,
            monitor_name,
            primary,
            virtual_display,
            width: current.dmPelsWidth,
            height: current.dmPelsHeight,
            refresh_hz: current.dmDisplayFrequency,
            modes,
        });
    }
    displays
}

/// Temporarily applies a display mode to `device_name` and unconditionally restores the original
/// `DEVMODEW` on drop.
pub struct DisplayModeGuard {
    device_wide: Vec<u16>,
    original: DEVMODEW,
}

impl DisplayModeGuard {
    pub fn apply(device_name: &str, target: &DisplayModeSpec) -> Result<Self, String> {
        let device_wide = to_wide_null(device_name);
        let original = current_mode(PCWSTR(device_wide.as_ptr()))
            .ok_or_else(|| format!("EnumDisplaySettingsExW failed for {device_name}"))?;
        if original.dmPelsWidth == target.width
            && original.dmPelsHeight == target.height
            && original.dmDisplayFrequency == target.refresh_hz
        {
            return Ok(Self {
                device_wide,
                original,
            });
        }

        let mut next = original;
        next.dmPelsWidth = target.width;
        next.dmPelsHeight = target.height;
        next.dmDisplayFrequency = target.refresh_hz;
        let rc = unsafe {
            ChangeDisplaySettingsExW(
                PCWSTR(device_wide.as_ptr()),
                Some(&next),
                None,
                CDS_FULLSCREEN,
                None,
            )
        };
        if rc != DISP_CHANGE_SUCCESSFUL {
            return Err(format!(
                "ChangeDisplaySettingsExW({device_name}, {}x{}@{}) returned {}",
                target.width, target.height, target.refresh_hz, rc.0
            ));
        }
        Ok(Self {
            device_wide,
            original,
        })
    }
}

impl Drop for DisplayModeGuard {
    fn drop(&mut self) {
        let _ = unsafe {
            ChangeDisplaySettingsExW(
                PCWSTR(self.device_wide.as_ptr()),
                Some(&self.original),
                None,
                CDS_FULLSCREEN,
                None,
            )
        };
    }
}
