//! Wire protocol for the APK-shipped Gralloc4 helper (`liblunet_gralloc4_helper.so`).
//!
//! The app process cannot dlopen `libui.so` in its classloader linker namespace, so it
//! fork/execs this helper, sends the `AHardwareBuffer` over a Unix socket, and reads one
//! JSON line back. Parsed with the same no-serde JSON reader as the host-export control plane.

use crate::host_export_swapchain::JsonObj;

/// On-disk / argv name packed into `jniLibs` (`extractNativeLibs` places it in `nativeLibraryDir`).
pub const GRALLOC4_HELPER_NAME: &str = "liblunet_gralloc4_helper.so";

/// Default timeout for the helper process (socket I/O + wait).
pub const GRALLOC4_HELPER_TIMEOUT_MS: u64 = 1_500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperPlane {
    pub offset: u64,
    pub stride: u64,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperSuccess {
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub modifier: u64,
    pub alloc_size: u64,
    pub usage: u64,
    pub planes: Vec<HelperPlane>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperFailure {
    pub rc: i32,
    pub error: String,
    pub stderr: String,
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperReply {
    Ok(HelperSuccess),
    Err(HelperFailure),
}

fn json_escape(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

impl HelperReply {
    pub fn parse_line(line: &str) -> Result<Self, String> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Err("empty helper reply".into());
        }
        let obj = JsonObj::parse(trimmed).map_err(|e| format!("helper json: {e}"))?;
        if obj.bool("ok")? {
            let planes = obj
                .arr_objs("planes")
                .unwrap_or_default()
                .into_iter()
                .map(|p| {
                    Ok(HelperPlane {
                        offset: p.u64("offset")?,
                        stride: p.u64("stride")?,
                        size: p.u64("size").unwrap_or(0),
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            if obj.u64_or("fourcc", 0) == 0 {
                return Err("helper ok reply missing fourcc (refusing to guess)".into());
            }
            if planes.is_empty() || planes.iter().any(|p| p.stride == 0) {
                return Err("helper ok reply missing plane stride".into());
            }
            Ok(Self::Ok(HelperSuccess {
                width: obj.u64_or("width", 0) as u32,
                height: obj.u64_or("height", 0) as u32,
                fourcc: obj.u64("fourcc")? as u32,
                modifier: obj.u64("modifier")?,
                alloc_size: obj.u64("alloc_size")?,
                usage: obj.u64_or("usage", 0),
                planes,
            }))
        } else {
            Ok(Self::Err(HelperFailure {
                rc: obj.i64_or("rc", 0) as i32,
                error: obj.str("error").unwrap_or("").to_string(),
                stderr: String::new(),
                exit_code: None,
            }))
        }
    }

    pub fn encode_ok(ok: &HelperSuccess) -> String {
        let planes: Vec<String> = ok
            .planes
            .iter()
            .map(|p| {
                format!(
                    "{{\"offset\":{},\"stride\":{},\"size\":{}}}",
                    p.offset, p.stride, p.size
                )
            })
            .collect();
        format!(
            "{{\"ok\":true,\"width\":{},\"height\":{},\"fourcc\":{},\"modifier\":{},\"alloc_size\":{},\"usage\":{},\"planes\":[{}]}}\n",
            ok.width,
            ok.height,
            ok.fourcc,
            ok.modifier,
            ok.alloc_size,
            ok.usage,
            planes.join(",")
        )
    }

    pub fn encode_err(rc: i32, error: &str) -> String {
        format!("{{\"ok\":false,\"rc\":{},\"error\":{}}}\n", rc, json_escape(error))
    }

    pub fn with_process_status(self, stderr: String, exit_code: Option<i32>) -> Self {
        match self {
            Self::Ok(ok) => Self::Ok(ok),
            Self::Err(mut err) => {
                err.stderr = stderr;
                err.exit_code = exit_code;
                Self::Err(err)
            }
        }
    }

    pub fn format_error(&self) -> String {
        match self {
            Self::Ok(_) => "helper query succeeded".into(),
            Self::Err(err) => {
                let stderr = err.stderr.trim();
                let rc_part = match err.exit_code {
                    Some(code) => format!(" exit={code}"),
                    None => String::new(),
                };
                if stderr.is_empty() {
                    format!("helper rc={}{rc_part} error={}", err.rc, err.error)
                } else {
                    format!(
                        "helper rc={}{rc_part} error={} stderr={}",
                        err.rc, err.error, stderr
                    )
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_ok_roundtrip_keeps_modifier_and_planes() {
        let ok = HelperSuccess {
            width: 2322,
            height: 1038,
            fourcc: 0x3432_4241,
            modifier: 0x0800_0000_0000_0072,
            alloc_size: 9_870_336,
            usage: 0xb00,
            planes: vec![HelperPlane {
                offset: 0,
                stride: 9344,
                size: 9_870_336,
            }],
        };
        let line = HelperReply::encode_ok(&ok);
        let parsed = HelperReply::parse_line(&line).expect("parse");
        assert_eq!(parsed, HelperReply::Ok(ok));
    }

    #[test]
    fn helper_err_roundtrip_preserves_rc_and_error() {
        let line = HelperReply::encode_err(-2, "libui.so not loadable in this process");
        let parsed = HelperReply::parse_line(&line).expect("parse");
        match parsed {
            HelperReply::Err(err) => {
                assert_eq!(err.rc, -2);
                assert_eq!(err.error, "libui.so not loadable in this process");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn helper_error_includes_stderr_and_exit_code() {
        let reply = HelperReply::parse_line("{\"ok\":false,\"rc\":-2,\"error\":\"dlopen failed\"}")
            .unwrap()
            .with_process_status("dlopen failed: library \"libui.so\" not found\n".into(), Some(1));
        let text = reply.format_error();
        assert!(text.contains("rc=-2"), "{text}");
        assert!(text.contains("exit=1"), "{text}");
        assert!(text.contains("libui.so"), "{text}");
    }

    #[test]
    fn helper_ok_without_planes_is_refused() {
        let err = HelperReply::parse_line(
            "{\"ok\":true,\"width\":1,\"height\":1,\"fourcc\":1,\"modifier\":1,\"alloc_size\":1,\"usage\":1,\"planes\":[]}",
        )
        .unwrap_err();
        assert!(err.contains("plane"), "{err}");
    }
}