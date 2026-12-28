use std::ffi::OsStr;
use std::path::{Component, Path};

pub const MAX_WINDOWS_PORTABLE_PATH_COMPONENT_BYTES: usize = 255;

/// Validate one filesystem component using the strictest portable Windows rules.
///
/// Save metadata is portable, so components that Win32 aliases, treats as a device,
/// or cannot represent are rejected on every host platform.
pub fn validate_windows_portable_path_component(component: &str) -> Result<(), String> {
    if component.len() > MAX_WINDOWS_PORTABLE_PATH_COMPONENT_BYTES {
        return Err(format!(
            "Portable path component cannot exceed {MAX_WINDOWS_PORTABLE_PATH_COMPONENT_BYTES} bytes"
        ));
    }
    let mut components = Path::new(component).components();
    if !matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(value)), None) if value == OsStr::new(component)
    ) {
        return Err(format!(
            "Save rule path component is not a normal component: {component:?}"
        ));
    }
    if component.ends_with(['.', ' ']) {
        return Err(format!(
            "Save rule path component cannot end with a dot or space: {component:?}"
        ));
    }
    if component.chars().any(char::is_control) {
        return Err(format!(
            "Save rule path component contains a control character: {component:?}"
        ));
    }
    if component.chars().any(|character| {
        matches!(
            character,
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
        )
    }) {
        return Err(format!(
            "Save rule path component contains a Windows-reserved character: {component:?}"
        ));
    }

    let device_stem = component
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    let numbered_device = |prefix: &str| {
        device_stem.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    };
    if matches!(
        device_stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
    ) || numbered_device("COM")
        || numbered_device("LPT")
    {
        return Err(format!(
            "Save rule path component uses a Windows-reserved device name: {component:?}"
        ));
    }
    Ok(())
}
