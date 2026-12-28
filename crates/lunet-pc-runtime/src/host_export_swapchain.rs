//! Official host-export swapchain session: `lunet-hexp-swapchain-v1`.
//!
//! JSON control plane (INTERFACE.md §12). This is not `lunet-hexp-import-v1`
//! and not LHD1 v1. LHD1 v2 is only used after caps negotiate `lhd1v2`.
//! File descriptors always travel as SCM_RIGHTS, never inside the JSON.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use crate::host_ahb_export::{MAX_POOL_BUFFERS, scanout_layout_ok, usage_guest_render_scanout};
use crate::host_export_image::{HostExportImage, vk_format_from_fourcc};

pub const PROTOCOL: &str = "lunet-hexp-swapchain-v1";
pub const PROTO_VERSION: u32 = 1;
pub const SOCKET_NAME: &str = "host-export.sock";
pub const GUEST_SOCKET_PATH: &str = "/run/lunet/host-export.sock";
pub const ENV_ENABLE: &str = "LUNET_HOST_EXPORT";
pub const ENV_SOCKET: &str = "LUNET_HOST_EXPORT_SOCKET";

pub const FEATURE_HEADER_ALIGN: &str = "header_align_explicit";
pub const FEATURE_BODY_OFFSET: &str = "body_offset_explicit";
pub const FEATURE_STRICT_IMPORT: &str = "strict_import";
pub const FEATURE_DAMAGE: &str = "damage";
pub const FEATURE_EXPLICIT_SYNC: &str = "explicit_sync";
/// A producer may explicitly report a completed SYNC_FD payload without passing an fd.
pub const FEATURE_SIGNALED_RELEASE: &str = "signaled_release";

pub const REQUIRED_FEATURES: [&str; 3] = [
    FEATURE_HEADER_ALIGN,
    FEATURE_BODY_OFFSET,
    FEATURE_STRICT_IMPORT,
];

/// Default caps `wire_meta`. LHD1 v2 is offered only in addition, never instead
/// of JSON, and only used after the guest selects it.
pub const DEFAULT_WIRE_META: [&str; 1] = ["json"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceKind {
    Wayland,
    X11,
}

impl SurfaceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wayland => "wayland",
            Self::X11 => "x11",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "wayland" => Some(Self::Wayland),
            "x11" => Some(Self::X11),
            _ => None,
        }
    }
}

/// `LUNET_HOST_EXPORT=0` (or `false`/`off`) disables the path entirely.
pub fn host_export_enabled(val: Option<&str>) -> bool {
    match val {
        None => true,
        Some(s) => !matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        ),
    }
}

/// `caps.fourccs` from the DRM fourccs Gralloc reported for real guest-scanout
/// allocations. Only formats the guest import maps to a VkFormat are kept
/// (AB24/XB24/AR24/XR24); first occurrence wins, order is kept. A format that was not
/// allocated is never declared, so a pool_request in caps cannot fail on format.
fn caps_fourccs_from_allocated(allocated: &[u32]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for &code in allocated {
        if vk_format_from_fourcc(code).is_none() {
            continue;
        }
        let label = fourcc_label(code);
        if !out.contains(&label) {
            out.push(label);
        }
    }
    out
}

pub fn host_socket_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(SOCKET_NAME)
}

pub fn guest_socket_path(override_path: Option<&str>) -> PathBuf {
    PathBuf::from(override_path.unwrap_or(GUEST_SOCKET_PATH))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    pub client: String,
    pub surface_kind: SurfaceKind,
    pub wanted_caps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caps {
    pub features: Vec<String>,
    pub wire_meta: Vec<String>,
    pub max_buffers: u32,
    pub usage: u64,
    pub modifiers: Vec<String>,
    pub fourccs: Vec<String>,
    pub header_align_default: u32,
}

impl Caps {
    /// Advertise formats that the allocator produced for one validated layout.
    /// Never combine a probe's fourcc with a modifier from another allocation.
    pub fn for_layout(allocated: &[u32], modifier: u64, header_align: u32) -> Self {
        let fourccs = caps_fourccs_from_allocated(allocated);
        if fourccs.is_empty() {
            return Self::unavailable();
        }
        Self {
            features: vec![
                FEATURE_HEADER_ALIGN.into(),
                FEATURE_BODY_OFFSET.into(),
                FEATURE_STRICT_IMPORT.into(),
                FEATURE_DAMAGE.into(),
                FEATURE_EXPLICIT_SYNC.into(),
                FEATURE_SIGNALED_RELEASE.into(),
            ],
            wire_meta: DEFAULT_WIRE_META.iter().map(|s| (*s).to_string()).collect(),
            max_buffers: MAX_POOL_BUFFERS as u32,
            usage: usage_guest_render_scanout(),
            modifiers: vec![format!("0x{modifier:016x}")],
            fourccs,
            header_align_default: header_align,
        }
    }

    pub fn unavailable() -> Self {
        Self {
            features: Vec::new(),
            wire_meta: Vec::new(),
            max_buffers: 0,
            usage: 0,
            modifiers: Vec::new(),
            fourccs: Vec::new(),
            header_align_default: 0,
        }
    }

    pub fn supports_required(&self) -> bool {
        REQUIRED_FEATURES
            .iter()
            .all(|f| self.features.iter().any(|x| x == f))
    }

    pub fn offers_lhd1v2(&self) -> bool {
        self.wire_meta.iter().any(|s| s == "lhd1v2")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolRequest {
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub vk_format: String,
    pub usage: u64,
    pub count: u32,
    pub modifiers: Vec<String>,
    pub surface_kind: SurfaceKind,
    pub x_window: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferedBuffer {
    pub buffer_id: u32,
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub drm_fourcc: String,
    pub modifier: String,
    pub alloc_size: u64,
    pub num_planes: u32,
    pub offsets: Vec<u64>,
    pub strides: Vec<u64>,
    pub sizes: Vec<u64>,
    pub vk_format: String,
    pub ahb_format: u32,
    pub usage: u64,
    pub header_align: u32,
    pub body_offset: u64,
}

impl OfferedBuffer {
    pub fn from_image(buffer_id: u32, img: &HostExportImage) -> Self {
        Self {
            buffer_id,
            width: img.width,
            height: img.height,
            layers: img.layers,
            drm_fourcc: fourcc_label(img.drm_fourcc),
            modifier: format!("0x{:016x}", img.modifier),
            alloc_size: img.alloc_size,
            num_planes: img.num_planes(),
            offsets: img.planes.iter().map(|p| p.offset).collect(),
            strides: img.planes.iter().map(|p| p.stride).collect(),
            sizes: img.planes.iter().map(|p| p.size).collect(),
            vk_format: vk_format_label(img.vk_format),
            ahb_format: img.ahb_format,
            usage: img.usage,
            header_align: img.header_align,
            body_offset: img.body_offset,
        }
    }

    pub fn metadata_ok(&self) -> bool {
        let Some(modifier) = parse_modifier_u64(&self.modifier) else {
            return false;
        };
        self.num_planes == 1
            && self.offsets == [0]
            && scanout_layout_ok(
                (self.width, self.height),
                modifier,
                self.strides.first().copied().unwrap_or(0),
                self.alloc_size,
                self.header_align,
                self.body_offset,
            )
    }
}

fn parse_modifier_u64(s: &str) -> Option<u64> {
    let trimmed = s.trim();
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()
    } else {
        trimmed.parse::<u64>().ok()
    }
}

fn fourcc_label(fourcc: u32) -> String {
    let b = fourcc.to_le_bytes();
    if b.iter().all(|c| c.is_ascii_graphic()) {
        String::from_utf8_lossy(&b).into_owned()
    } else {
        format!("0x{fourcc:08x}")
    }
}

fn vk_format_label(vk: u32) -> String {
    match vk {
        37 => "VK_FORMAT_R8G8B8A8_UNORM".into(),
        44 => "VK_FORMAT_B8G8R8A8_UNORM".into(),
        _ => format!("{vk}"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolOffered {
    pub pool_generation: u32,
    pub buffers: Vec<OfferedBuffer>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Acquire {
    pub pool_generation: u32,
    pub buffer_id: u32,
    pub has_acquire: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DamageRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Copy observed between a game's swapchain image and the submitted buffer.
/// Direct requires explicit evidence from the producer, even for a host-owned AHB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameCopy {
    Direct,
    GpuBlit(&'static str),
    CpuCopy(&'static str),
    Unknown(&'static str),
}

impl FrameCopy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::GpuBlit(_) => "gpu_blit",
            Self::CpuCopy(_) => "cpu_copy",
            Self::Unknown(_) => "unknown",
        }
    }

    pub fn reason(self) -> Option<&'static str> {
        match self {
            Self::Direct => None,
            Self::GpuBlit(r) | Self::CpuCopy(r) | Self::Unknown(r) => Some(r),
        }
    }

    fn from_present_fields(copy: Option<&str>, reason: Option<&str>) -> Self {
        match copy {
            Some("direct") => Self::Direct,
            Some("gpu_blit") => Self::GpuBlit(match reason {
                Some("format_mismatch") => "format_mismatch",
                Some("render_import_failed") => "render_import_failed",
                _ => "producer_gpu_blit",
            }),
            Some("cpu_copy") => Self::CpuCopy("producer_cpu_copy"),
            None => Self::Unknown("producer_unreported"),
            _ => Self::Unknown("producer_unknown"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Present {
    pub pool_generation: u32,
    pub buffer_id: u32,
    pub has_release: bool,
    pub producer_copy: FrameCopy,
    pub damage: Option<Vec<DamageRect>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resize {
    pub width: u32,
    pub height: u32,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorMsg {
    pub code: String,
    pub message: String,
    pub buffer_id: Option<u32>,
    pub pool_generation: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bye {
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Hello(Hello),
    Caps(Caps),
    PoolRequest(PoolRequest),
    PoolOffered(PoolOffered),
    Acquire(Acquire),
    Present(Present),
    Resize(Resize),
    Error(ErrorMsg),
    Bye(Bye),
}

impl Message {
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Hello(_) => "hello",
            Self::Caps(_) => "caps",
            Self::PoolRequest(_) => "pool_request",
            Self::PoolOffered(_) => "pool_offered",
            Self::Acquire(_) => "acquire",
            Self::Present(_) => "present",
            Self::Resize(_) => "resize",
            Self::Error(_) => "error",
            Self::Bye(_) => "bye",
        }
    }

    pub fn fd_count(&self) -> usize {
        match self {
            Self::PoolOffered(p) => p.buffers.len(),
            Self::Acquire(a) => usize::from(a.has_acquire),
            Self::Present(p) => usize::from(p.has_release),
            _ => 0,
        }
    }

    pub fn encode_json(&self) -> String {
        let mut out = String::new();
        self.encode_json_into(&mut out);
        out
    }

    /// Reuse the connection's buffer for frequent acquire and present messages.
    pub fn encode_json_into(&self, s: &mut String) {
        s.clear();
        write!(
            s,
            "{{\"protocol\":\"{PROTOCOL}\",\"proto_version\":{PROTO_VERSION},\"type\":\"{}\"",
            self.type_name()
        )
        .unwrap();
        match self {
            Self::Hello(h) => {
                push_str(s, "client", &h.client);
                push_str(s, "surface_kind", h.surface_kind.as_str());
                push_str_arr(s, "wanted_caps", &h.wanted_caps);
            }
            Self::Caps(c) => {
                push_str_arr(s, "features", &c.features);
                push_str_arr(s, "wire_meta", &c.wire_meta);
                push_u64(s, "max_buffers", c.max_buffers as u64);
                push_hex(s, "usage", c.usage);
                push_str_arr(s, "modifiers", &c.modifiers);
                push_str_arr(s, "fourccs", &c.fourccs);
                push_u64(s, "header_align_default", c.header_align_default as u64);
            }
            Self::PoolRequest(r) => {
                push_u64(s, "width", r.width as u64);
                push_u64(s, "height", r.height as u64);
                push_str(s, "format", &r.format);
                push_str(s, "vk_format", &r.vk_format);
                push_hex(s, "usage", r.usage);
                push_u64(s, "count", r.count as u64);
                push_str_arr(s, "modifiers", &r.modifiers);
                push_str(s, "surface_kind", r.surface_kind.as_str());
                if let Some(w) = r.x_window {
                    push_u64(s, "x_window", w as u64);
                }
            }
            Self::PoolOffered(p) => {
                push_u64(s, "pool_generation", p.pool_generation as u64);
                push_u64(s, "fd_count", p.buffers.len() as u64);
                s.push_str(",\"buffers\":[");
                for (i, b) in p.buffers.iter().enumerate() {
                    if i > 0 {
                        s.push(',');
                    }
                    push_offered_buffer(s, b);
                }
                s.push(']');
            }
            Self::Acquire(a) => {
                push_u64(s, "pool_generation", a.pool_generation as u64);
                push_u64(s, "buffer_id", a.buffer_id as u64);
                push_bool(s, "has_acquire", a.has_acquire);
                push_u64(s, "fd_count", u64::from(a.has_acquire));
            }
            Self::Present(p) => {
                push_u64(s, "pool_generation", p.pool_generation as u64);
                push_u64(s, "buffer_id", p.buffer_id as u64);
                push_bool(s, "has_release", p.has_release);
                if !p.has_release {
                    push_bool(s, "release_complete", true);
                }
                push_u64(s, "fd_count", u64::from(p.has_release));
                if p.producer_copy != FrameCopy::Unknown("producer_unreported") {
                    push_str(s, "producer_copy", p.producer_copy.as_str());
                    if let Some(reason) = p.producer_copy.reason() {
                        push_str(s, "producer_copy_reason", reason);
                    }
                }
                if let Some(d) = &p.damage {
                    s.push_str(",\"damage\":[");
                    for (i, r) in d.iter().enumerate() {
                        if i > 0 {
                            s.push(',');
                        }
                        s.push_str(&format!(
                            "{{\"x\":{},\"y\":{},\"w\":{},\"h\":{}}}",
                            r.x, r.y, r.w, r.h
                        ));
                    }
                    s.push(']');
                }
            }
            Self::Resize(r) => {
                push_u64(s, "width", r.width as u64);
                push_u64(s, "height", r.height as u64);
                push_str(s, "reason", &r.reason);
            }
            Self::Error(e) => {
                push_str(s, "code", &e.code);
                push_str(s, "message", &e.message);
                if let Some(id) = e.buffer_id {
                    push_u64(s, "buffer_id", id as u64);
                }
                if let Some(g) = e.pool_generation {
                    push_u64(s, "pool_generation", g as u64);
                }
            }
            Self::Bye(b) => {
                push_str(s, "reason", &b.reason);
            }
        }
        s.push('}');
    }

    pub fn decode_json(input: &str) -> Result<Self, String> {
        let obj = JsonObj::parse(input)?;
        let proto = obj.str("protocol")?;
        if proto != PROTOCOL {
            return Err(format!("unexpected protocol {proto}"));
        }
        let ver = obj.u64("proto_version")? as u32;
        if ver != PROTO_VERSION {
            return Err(format!("unsupported proto_version {ver}"));
        }
        match obj.str("type")? {
            "hello" => Ok(Self::Hello(Hello {
                client: obj.str("client")?.to_string(),
                surface_kind: SurfaceKind::parse(obj.str("surface_kind")?)
                    .ok_or_else(|| "bad surface_kind".to_string())?,
                wanted_caps: obj.str_arr("wanted_caps")?,
            })),
            "caps" => Ok(Self::Caps(Caps {
                features: obj.str_arr("features")?,
                wire_meta: obj.str_arr("wire_meta")?,
                max_buffers: obj.u64("max_buffers")? as u32,
                usage: obj.u64("usage")?,
                modifiers: obj.str_arr("modifiers")?,
                fourccs: obj.str_arr("fourccs")?,
                header_align_default: obj.u64("header_align_default")? as u32,
            })),
            "pool_request" => Ok(Self::PoolRequest(PoolRequest {
                width: obj.u64("width")? as u32,
                height: obj.u64("height")? as u32,
                format: obj.str("format")?.to_string(),
                vk_format: obj.str("vk_format")?.to_string(),
                usage: obj.u64("usage")?,
                count: obj.u64("count")? as u32,
                modifiers: obj.str_arr("modifiers")?,
                surface_kind: SurfaceKind::parse(obj.str("surface_kind")?)
                    .ok_or_else(|| "bad surface_kind".to_string())?,
                x_window: obj.opt_u64("x_window")?.map(|v| v as u32),
            })),
            "pool_offered" => {
                let generation = obj.u64("pool_generation")? as u32;
                let raw = obj.arr_objs("buffers")?;
                let mut buffers = Vec::new();
                for b in raw {
                    buffers.push(decode_offered(&b)?);
                }
                let msg = Self::PoolOffered(PoolOffered {
                    pool_generation: generation,
                    buffers,
                });
                agree_fd_count(&obj, &msg)?;
                Ok(msg)
            }
            "acquire" => {
                let msg = Self::Acquire(Acquire {
                    pool_generation: obj.u64("pool_generation")? as u32,
                    buffer_id: obj.u64("buffer_id")? as u32,
                    has_acquire: obj.bool("has_acquire")?,
                });
                agree_fd_count(&obj, &msg)?;
                Ok(msg)
            }
            "present" => {
                let damage = if obj.has("damage") {
                    Some(obj.arr_objs("damage")?.into_iter().map(|r| DamageRect {
                        x: r.i64_or("x", 0) as i32,
                        y: r.i64_or("y", 0) as i32,
                        w: r.u64_or("w", 0) as u32,
                        h: r.u64_or("h", 0) as u32,
                    }).collect())
                } else {
                    None
                };
                let has_release = obj.bool("has_release")?;
                let completed = obj.has("release_complete") && obj.bool("release_complete")?;
                if has_release == completed {
                    return Err("present requires one release fd or release_complete=true".into());
                }
                let buffer_id = obj.u64("buffer_id")? as u32;
                if buffer_id == 0 {
                    return Err("present rejects buffer_id=0".into());
                }
                let msg = Self::Present(Present {
                    pool_generation: obj.u64("pool_generation")? as u32,
                    buffer_id,
                    has_release,
                    producer_copy: FrameCopy::from_present_fields(
                        obj.opt_str("producer_copy"),
                        obj.opt_str("producer_copy_reason"),
                    ),
                    damage,
                });
                agree_fd_count(&obj, &msg)?;
                Ok(msg)
            }
            "resize" => Ok(Self::Resize(Resize {
                width: obj.u64("width")? as u32,
                height: obj.u64("height")? as u32,
                reason: obj.str("reason").unwrap_or("output").to_string(),
            })),
            "error" => Ok(Self::Error(ErrorMsg {
                code: obj.str("code")?.to_string(),
                message: obj.str("message").unwrap_or("").to_string(),
                buffer_id: obj.opt_u64("buffer_id")?.map(|v| v as u32),
                pool_generation: obj.opt_u64("pool_generation")?.map(|v| v as u32),
            })),
            "bye" => Ok(Self::Bye(Bye {
                reason: obj.str("reason").unwrap_or("session_stop").to_string(),
            })),
            other => Err(format!("unknown type {other}")),
        }
    }
}

fn push_offered_buffer(s: &mut String, b: &OfferedBuffer) {
    write!(s, "{{\"buffer_id\":{}", b.buffer_id).unwrap();
    push_u64(s, "width", b.width as u64);
    push_u64(s, "height", b.height as u64);
    push_u64(s, "layers", b.layers as u64);
    push_str(s, "drm_fourcc", &b.drm_fourcc);
    push_str(s, "modifier", &b.modifier);
    push_u64(s, "alloc_size", b.alloc_size);
    push_u64(s, "num_planes", b.num_planes as u64);
    push_u64_arr(s, "offsets", &b.offsets);
    push_u64_arr(s, "strides", &b.strides);
    push_u64_arr(s, "sizes", &b.sizes);
    push_str(s, "vk_format", &b.vk_format);
    push_u64(s, "ahb_format", b.ahb_format as u64);
    push_hex(s, "usage", b.usage);
    push_u64(s, "header_align", b.header_align as u64);
    push_u64(s, "body_offset", b.body_offset);
    s.push('}');
}

fn decode_offered(b: &JsonObj<'_>) -> Result<OfferedBuffer, String> {
    Ok(OfferedBuffer {
        buffer_id: b.u64("buffer_id")? as u32,
        width: b.u64("width")? as u32,
        height: b.u64("height")? as u32,
        layers: b.u64_or("layers", 1) as u32,
        drm_fourcc: b.str("drm_fourcc")?.to_string(),
        modifier: b.str("modifier")?.to_string(),
        alloc_size: b.u64("alloc_size")?,
        num_planes: b.u64("num_planes")? as u32,
        offsets: b.u64_arr("offsets")?,
        strides: b.u64_arr("strides")?,
        sizes: b.u64_arr_or_empty("sizes"),
        vk_format: b.str("vk_format")?.to_string(),
        ahb_format: b.u64("ahb_format")? as u32,
        usage: b.u64("usage")?,
        header_align: b.u64("header_align")? as u32,
        body_offset: b.u64("body_offset")?,
    })
}

fn push_str(s: &mut String, k: &str, v: &str) {
    write!(s, ",\"{k}\":\"{}\"", escape(v)).unwrap();
}
fn push_str_arr(s: &mut String, k: &str, v: &[String]) {
    write!(s, ",\"{k}\":[").unwrap();
    for (i, x) in v.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        write!(s, "\"{}\"", escape(x)).unwrap();
    }
    s.push(']');
}
fn push_u64(s: &mut String, k: &str, v: u64) {
    write!(s, ",\"{k}\":{v}").unwrap();
}
fn push_u64_arr(s: &mut String, k: &str, v: &[u64]) {
    write!(s, ",\"{k}\":[").unwrap();
    for (i, x) in v.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        write!(s, "{x}").unwrap();
    }
    s.push(']');
}
fn push_hex(s: &mut String, k: &str, v: u64) {
    write!(s, ",\"{k}\":\"0x{v:x}\"").unwrap();
}
fn push_bool(s: &mut String, k: &str, v: bool) {
    write!(s, ",\"{k}\":{}", if v { "true" } else { "false" }).unwrap();
}
fn escape(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Enough of a JSON object reader for this protocol (no serde dependency).
pub(crate) struct JsonObj<'a> {
    raw: &'a str,
}

impl<'a> JsonObj<'a> {
    pub(crate) fn parse(s: &'a str) -> Result<Self, String> {
        let t = s.trim();
        if !t.starts_with('{') || !t.ends_with('}') {
            return Err("expected json object".into());
        }
        Ok(Self { raw: t })
    }

    // Match the complete quoted key without allocating a search string.
    fn value(&self, key: &str) -> Option<&'a str> {
        self.raw.match_indices(key).find_map(|(at, _)| {
            if !self.raw[..at].ends_with('"') {
                return None;
            }
            self.raw[at + key.len()..]
                .strip_prefix('"')?
                .trim_start_matches([' ', '\t', '\r', '\n'])
                .strip_prefix(':')
        })
    }

    fn required(&self, key: &str) -> Result<&'a str, String> {
        self.value(key).ok_or_else(|| format!("missing key {key}"))
    }

    pub(crate) fn has(&self, key: &str) -> bool {
        self.value(key).is_some()
    }

    fn opt_str(&self, key: &str) -> Option<&'a str> {
        self.value(key).and_then(parse_string).map(|(s, _)| s)
    }

    pub(crate) fn str(&self, key: &str) -> Result<&'a str, String> {
        let rest = self.required(key)?;
        parse_string(rest).map(|(s, _)| s).ok_or_else(|| format!("missing string {key}"))
    }

    pub(crate) fn u64(&self, key: &str) -> Result<u64, String> {
        let rest = self.required(key)?;
        parse_number(rest).ok_or_else(|| format!("missing number {key}"))
    }

    pub(crate) fn u64_or(&self, key: &str, default: u64) -> u64 {
        self.value(key).and_then(parse_number).unwrap_or(default)
    }

    fn opt_u64(&self, key: &str) -> Result<Option<u64>, String> {
        self.value(key)
            .map(|raw| parse_number(raw).ok_or_else(|| format!("missing number {key}")))
            .transpose()
    }

    pub(crate) fn i64_or(&self, key: &str, default: i64) -> i64 {
        self.value(key).and_then(parse_i64).unwrap_or(default)
    }

    pub(crate) fn bool(&self, key: &str) -> Result<bool, String> {
        let rest = self.required(key)?.trim_start();
        if rest.starts_with("true") {
            Ok(true)
        } else if rest.starts_with("false") {
            Ok(false)
        } else {
            Err(format!("missing bool {key}"))
        }
    }

    fn str_arr(&self, key: &str) -> Result<Vec<String>, String> {
        let rest = self.required(key)?;
        parse_str_arr(rest).ok_or_else(|| format!("missing array {key}"))
    }

    fn u64_arr(&self, key: &str) -> Result<Vec<u64>, String> {
        let rest = self.required(key)?;
        parse_u64_arr(rest).ok_or_else(|| format!("missing array {key}"))
    }

    fn u64_arr_or_empty(&self, key: &str) -> Vec<u64> {
        self.u64_arr(key).unwrap_or_default()
    }

    pub(crate) fn arr_objs(&self, key: &str) -> Result<Vec<JsonObj<'a>>, String> {
        let rest = self.required(key)?;
        parse_obj_arr(rest).ok_or_else(|| format!("missing object array {key}"))
    }
}

fn parse_string(s: &str) -> Option<(&str, usize)> {
    let s = s.trim_start();
    let mut chars = s.char_indices();
    if chars.next()?.1 != '"' {
        return None;
    }
    for (i, c) in chars {
        if c == '\\' {
            continue;
        }
        if c == '"' {
            // This naive skip of escaped quotes is imperfect; protocol strings
            // are identifiers and hex, not free text with escapes we need.
            return Some((&s[1..i], i + 1));
        }
    }
    None
}

fn parse_number(s: &str) -> Option<u64> {
    let s = s.trim_start();
    if let Some(hex) = s.strip_prefix("\"0x").or_else(|| s.strip_prefix("\"0X")) {
        let end = hex.find('"')?;
        return u64::from_str_radix(&hex[..end], 16).ok();
    }
    if s.starts_with('"') {
        let (inner, _) = parse_string(s)?;
        if let Some(h) = inner.strip_prefix("0x").or_else(|| inner.strip_prefix("0X")) {
            return u64::from_str_radix(h, 16).ok();
        }
        return inner.parse().ok();
    }
    let end = s.find(|c: char| !c.is_ascii_hexdigit() && c != 'x' && c != 'X').unwrap_or(s.len());
    let tok = &s[..end];
    if let Some(h) = tok.strip_prefix("0x").or_else(|| tok.strip_prefix("0X")) {
        u64::from_str_radix(h, 16).ok()
    } else {
        tok.parse().ok()
    }
}

fn parse_i64(s: &str) -> Option<i64> {
    let s = s.trim_start();
    let neg = s.starts_with('-');
    let n = if neg { parse_number(&s[1..])? as i64 } else { parse_number(s)? as i64 };
    Some(if neg { -n } else { n })
}

fn parse_str_arr(s: &str) -> Option<Vec<String>> {
    let s = s.trim_start().strip_prefix('[')?;
    let mut out = Vec::new();
    let mut rest = s;
    loop {
        rest = rest.trim_start();
        if rest.starts_with(']') {
            return Some(out);
        }
        let (v, n) = parse_string(rest)?;
        out.push(v.to_string());
        rest = rest[n..].trim_start().trim_start_matches(',').trim_start();
    }
}

fn parse_u64_arr(s: &str) -> Option<Vec<u64>> {
    let s = s.trim_start().strip_prefix('[')?;
    let mut out = Vec::new();
    let mut rest = s;
    loop {
        rest = rest.trim_start();
        if rest.starts_with(']') {
            return Some(out);
        }
        let v = parse_number(rest)?;
        out.push(v);
        // advance past this token
        if rest.starts_with('"') {
            let (_, n) = parse_string(rest)?;
            rest = &rest[n..];
        } else {
            let end = rest.find(|c: char| c == ',' || c == ']' || c.is_whitespace()).unwrap_or(rest.len());
            rest = &rest[end..];
        }
        rest = rest.trim_start().trim_start_matches(',').trim_start();
    }
}

fn parse_obj_arr(s: &str) -> Option<Vec<JsonObj<'_>>> {
    let s = s.trim_start().strip_prefix('[')?;
    let mut out = Vec::new();
    let mut rest = s;
    loop {
        rest = rest.trim_start();
        if rest.starts_with(']') {
            return Some(out);
        }
        if !rest.starts_with('{') {
            return None;
        }
        let end = match_obj(rest)?;
        out.push(JsonObj::parse(&rest[..=end]).ok()?);
        rest = rest[end + 1..].trim_start().trim_start_matches(',').trim_start();
    }
}

fn match_obj(s: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    for (i, c) in s.char_indices() {
        if in_str {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn agree_fd_count(obj: &JsonObj<'_>, msg: &Message) -> Result<(), String> {
    let required = matches!(
        msg,
        Message::PoolOffered(_) | Message::Acquire(_) | Message::Present(_)
    );
    match obj.opt_u64("fd_count")? {
        None if required => Err("fd_count required on pool_offered, acquire, and present".into()),
        None => Ok(()),
        Some(n) if n as usize != msg.fd_count() => Err(format!(
            "fd_count mismatch: json field={n} implied={}",
            msg.fd_count()
        )),
        Some(_) => Ok(()),
    }
}

pub fn encode_json(msg: &Message) -> Result<String, String> {
    let json = msg.encode_json();
    if json.len() > crate::host_export_frame::MAX_FRAME_BYTES {
        return Err("json exceeds 64 KiB frame limit".into());
    }
    Ok(json)
}

pub fn decode_json(input: &str) -> Result<Message, String> {
    Message::decode_json(input)
}

/// Validate slot identity. The decoder validates the release representation and
/// the session checks negotiation before accepting a completed release without an fd.
pub fn present_is_usable(present: &Present, pool_generation: u32) -> Result<(), &'static str> {
    if present.pool_generation != pool_generation {
        return Err("stale pool_generation");
    }
    if present.buffer_id == 0 {
        return Err("buffer_id required");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_export_image::{
        HostExportImageSpec, HostExportPlane, inferred_afbc_body_offset, k50_scanout_sample,
    };

    #[test]
    fn disabled_only_when_env_is_zero() {
        assert!(host_export_enabled(None));
        assert!(host_export_enabled(Some("1")));
        assert!(!host_export_enabled(Some("0")));
        assert!(!host_export_enabled(Some("false")));
        assert!(!host_export_enabled(Some("FALSE")));
        assert!(!host_export_enabled(Some(" off ")));
        assert!(!host_export_enabled(Some("Off")));
        assert_eq!(
            host_socket_path(Path::new("/data/user/0/com.langame.lunet/files/guest/run")),
            PathBuf::from("/data/user/0/com.langame.lunet/files/guest/run/host-export.sock")
        );
        assert_eq!(guest_socket_path(None).as_os_str(), GUEST_SOCKET_PATH);
        assert_eq!(
            guest_socket_path(Some("/tmp/custom.sock")).as_os_str(),
            "/tmp/custom.sock"
        );
    }

    #[test]
    fn caps_fourccs_list_only_allocated_mappable_formats() {
        use crate::host_export_image::{FOURCC_AB24, FOURCC_AR24, FOURCC_XB24, FOURCC_XR24};
        // K50 Pro: AHB format 5 + scanout usage is reported by Gralloc4 as AB24 only.
        assert_eq!(caps_fourccs_from_allocated(&[FOURCC_AB24]), vec!["AB24".to_string()]);
        assert_eq!(
            caps_fourccs_from_allocated(&[FOURCC_AB24, FOURCC_AB24]),
            vec!["AB24".to_string()]
        );
        // AR24/XR24 appear only when an allocation really produced them.
        assert_eq!(
            caps_fourccs_from_allocated(&[FOURCC_AR24, FOURCC_AB24, FOURCC_XR24, FOURCC_XB24]),
            vec!["AR24", "AB24", "XR24", "XB24"]
        );
        // NV12 has no single-plane VkFormat in the guest import: never declared.
        assert!(caps_fourccs_from_allocated(&[0x3231_564e]).is_empty());
        assert!(caps_fourccs_from_allocated(&[]).is_empty());
        assert_eq!(Caps::for_layout(&[], 0, 0), Caps::unavailable());
        assert_eq!(Caps::for_layout(&[0x3231_564e], 0, 0), Caps::unavailable());
        let caps = Caps::for_layout(&[FOURCC_AB24], 0, 0);
        assert_eq!(caps.modifiers, ["0x0000000000000000"]);
        assert_eq!(caps.header_align_default, 0);
        assert_eq!(caps.fourccs, vec!["AB24".to_string()]);
        assert!(caps.supports_required());
        assert_eq!(caps.max_buffers, MAX_POOL_BUFFERS as u32);
    }

    #[test]
    fn caps_roundtrip_and_required_features() {
        let mut image = crate::host_export_image::k50_scanout_sample();
        crate::host_ahb_export::prepare_scanout_layout(&mut image).unwrap();
        let caps = Caps::for_layout(&[image.drm_fourcc], image.modifier, image.header_align);
        assert!(caps.supports_required());
        assert_eq!(caps.fourccs, vec!["AB24".to_string()]);
        assert!(!caps.offers_lhd1v2());
        assert_eq!(caps.max_buffers, 6);
        assert_eq!(caps.max_buffers, MAX_POOL_BUFFERS as u32);
        assert_eq!(caps.usage, 0xb00);
        assert_eq!(caps.header_align_default, 1024);
        let msg = Message::Caps(caps.clone());
        let json = msg.encode_json();
        assert!(json.contains("lunet-hexp-swapchain-v1"));
        let back = Message::decode_json(&json).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn completed_release_needs_an_explicit_marker_and_zero_descriptors() {
        let completed = Message::Present(Present {
            pool_generation: 1,
            buffer_id: 2,
            has_release: false,
            producer_copy: FrameCopy::Direct,
            damage: None,
        });
        let wire = completed.encode_json();
        assert_eq!(Message::decode_json(&wire).unwrap(), completed);
        assert_eq!(completed.fd_count(), 0);
        assert!(Message::decode_json(&wire.replace("\"release_complete\":true,", "")).is_err());
        assert!(Message::decode_json(&wire.replace("\"fd_count\":0", "\"fd_count\":1")).is_err());
        assert!(Message::decode_json(&wire.replace("\"has_release\":false", "\"has_release\":true")).is_err());
    }

    #[test]
    fn pool_offered_requires_explicit_layout_and_zero_plane_offset() {
        let mut img = k50_scanout_sample();
        let empty = OfferedBuffer::from_image(1, &img);
        assert!(!empty.metadata_ok());
        img.infer_untiled_afbc_layout();
        assert_eq!(img.body_offset, inferred_afbc_body_offset(2322, 1038, img.modifier, 1024).unwrap());
        let offered = OfferedBuffer::from_image(3, &img);
        assert!(offered.metadata_ok());
        assert_eq!(offered.offsets, vec![0]);
        assert_eq!(offered.header_align, 1024);
        assert_eq!(offered.body_offset, 152_576);
        let mut unsupported = offered.clone();
        unsupported.body_offset += u64::from(unsupported.header_align);
        assert!(!unsupported.metadata_ok());
        unsupported.body_offset = offered.body_offset;
        unsupported.offsets[0] = 1024;
        assert!(!unsupported.metadata_ok());
        unsupported.offsets = vec![0, 0];
        unsupported.num_planes = 2;
        assert!(!unsupported.metadata_ok());

        let msg = Message::PoolOffered(PoolOffered {
            pool_generation: 1,
            buffers: vec![offered],
        });
        let back = Message::decode_json(&msg.encode_json()).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn non_afbc_offers_require_a_stride_and_no_afbc_fields() {
        let img = HostExportImage::try_new(HostExportImageSpec {
            width: 2608,
            height: 1200,
            layers: 1,
            drm_fourcc: crate::present_transfer::FOURCC_AR24,
            modifier: Some(crate::present_transfer::DRM_FORMAT_MOD_LINEAR),
            vk_format: 44, // VK_FORMAT_B8G8R8A8_UNORM
            ahb_format: 5,
            usage: usage_guest_render_scanout(),
            alloc_size: 12_595_200,
            planes: vec![HostExportPlane {
                fd_index: 0,
                offset: 0,
                stride: 10_496,
                size: 12_595_200,
            }],
            num_fds: 1,
            has_acquire_sync: false,
        })
        .unwrap();
        let linear = OfferedBuffer::from_image(1, &img);
        assert_eq!(linear.drm_fourcc, "AR24");
        assert_eq!(linear.modifier, "0x0000000000000000");
        assert_eq!(linear.header_align, 0);
        assert_eq!(linear.body_offset, 0);
        assert!(linear.metadata_ok());

        let mut invalid = linear.clone();
        invalid.modifier = "0x00ffffffffffffff".into();
        assert!(!invalid.metadata_ok());

        // LINEAR, ARM MISC and ARM AFRC use the same non-AFBC wire contract.
        for modifier in [0, 0x0810_0000_0000_0001, 0x0820_0000_0000_0001] {
            let mut image = img.clone();
            image.modifier = modifier;
            crate::host_ahb_export::prepare_scanout_layout(&mut image).unwrap();
            let mut offered = OfferedBuffer::from_image(1, &image);
            let caps = Caps::for_layout(
                &[crate::host_export_image::FOURCC_AR24],
                modifier,
                image.header_align,
            );
            assert_eq!(caps.fourccs, ["AR24"]);
            assert_eq!(caps.modifiers, [format!("0x{modifier:016x}")]);
            assert_eq!(caps.header_align_default, 0);
            assert!(caps.supports_required());
            assert!(offered.metadata_ok());
            offered.header_align = 1024;
            assert!(!offered.metadata_ok());
            offered.header_align = 0;
            offered.strides[0] = 0;
            assert!(!offered.metadata_ok());
        }
    }

    #[test]
    fn present_accepts_json_whitespace_without_matching_partial_keys() {
        let json = r#"{
            "protocol" : "lunet-hexp-swapchain-v1", "proto_version" : 1,
            "type" : "present", "pool_generation" : 2, "previous_buffer_id" : 12,
            "buffer_id" : 4, "has_release" : true, "fd_count" : 1,
            "damage" : [{ "x" : -1, "y" : 2, "w" : 128, "h" : 64 }]
        }"#;
        let expected = Message::Present(Present {
            pool_generation: 2,
            buffer_id: 4,
            has_release: true,
            producer_copy: FrameCopy::Unknown("producer_unreported"),
            damage: Some(vec![DamageRect { x: -1, y: 2, w: 128, h: 64 }]),
        });
        assert_eq!(Message::decode_json(json).unwrap(), expected);
        assert!(Message::decode_json(&json.replace("\"buffer_id\" : 4,", "")).is_err());
        assert!(Message::decode_json(&json.replace("\"fd_count\" : 1", "\"fd_count\" : 0")).is_err());
    }

    #[test]
    fn producer_copy_is_optional_and_never_inferred_from_a_present() {
        let base = r#"{"protocol":"lunet-hexp-swapchain-v1","proto_version":1,"type":"present","pool_generation":1,"buffer_id":1,"has_release":true,"fd_count":1"#;
        for (fields, expected) in [
            ("", FrameCopy::Unknown("producer_unreported")),
            (r#","producer_copy":"other""#, FrameCopy::Unknown("producer_unknown")),
            (r#","producer_copy":17"#, FrameCopy::Unknown("producer_unreported")),
            (r#","producer_copy":"direct","future_tag":true"#, FrameCopy::Direct),
            (r#","producer_copy":"gpu_blit","producer_copy_reason":"format_mismatch""#, FrameCopy::GpuBlit("format_mismatch")),
            (r#","producer_copy":"gpu_blit","producer_copy_reason":"future_reason""#, FrameCopy::GpuBlit("producer_gpu_blit")),
            (r#","producer_copy":"cpu_copy""#, FrameCopy::CpuCopy("producer_cpu_copy")),
        ] {
            let msg = Message::decode_json(&format!("{base}{fields}}}")).unwrap();
            assert!(matches!(&msg, Message::Present(p) if p.producer_copy == expected));
            assert_eq!(msg.fd_count(), 1);
            assert_eq!(Message::decode_json(&msg.encode_json()).unwrap(), msg);
        }
    }

    #[test]
    fn present_requires_release_and_matching_generation() {
        let p = Present {
            pool_generation: 2,
            buffer_id: 1,
            has_release: true,
            producer_copy: FrameCopy::Direct,
            damage: None,
        };
        assert!(present_is_usable(&p, 2).is_ok());
        assert_eq!(present_is_usable(&p, 1), Err("stale pool_generation"));
        let json = Message::Present(p).encode_json();
        assert!(json.contains("\"has_release\":true"));
        Message::decode_json(&json).unwrap();
        assert!(Message::decode_json(
            r#"{"protocol":"lunet-hexp-swapchain-v1","proto_version":1,"type":"present","pool_generation":1,"buffer_id":1,"has_release":false}"#
        )
        .is_err());
        assert!(Message::decode_json(
            r#"{"protocol":"lunet-hexp-import-v1","proto_version":1,"type":"hello"}"#
        )
        .is_err());
        assert!(Message::decode_json(
            r#"{"protocol":"lunet-hexp-swapchain-v1","proto_version":1,"type":"present","pool_generation":1,"buffer_id":0,"has_release":true,"fd_count":1}"#
        )
        .is_err());
        assert!(Message::decode_json(
            r#"{"protocol":"lunet-hexp-swapchain-v1","proto_version":1,"type":"present","pool_generation":1,"buffer_id":1,"has_release":true}"#
        )
        .is_err());
        assert!(Message::decode_json(
            r#"{"protocol":"lunet-hexp-swapchain-v1","proto_version":1,"type":"acquire","pool_generation":1,"buffer_id":1,"has_acquire":false}"#
        )
        .is_err());
        let hello = Message::Hello(Hello {
            client: "panvk-wsi".into(),
            surface_kind: SurfaceKind::Wayland,
            wanted_caps: vec![],
        });
        let encoded = hello.encode_json();
        assert!(!encoded.contains("fd_count"));
        assert_eq!(Message::decode_json(&encoded).unwrap(), hello);
    }

    #[test]
    fn hello_and_x11_pool_request_roundtrip() {
        let hello = Message::Hello(Hello {
            client: "panvk-wsi".into(),
            surface_kind: SurfaceKind::X11,
            wanted_caps: REQUIRED_FEATURES.iter().map(|s| (*s).to_string()).collect(),
        });
        assert_eq!(Message::decode_json(&hello.encode_json()).unwrap(), hello);
        let req = Message::PoolRequest(PoolRequest {
            width: 2322,
            height: 1038,
            format: "AB24".into(),
            vk_format: "VK_FORMAT_R8G8B8A8_UNORM".into(),
            usage: 0xb00,
            count: 3,
            modifiers: vec!["0x0800000000000072".into()],
            surface_kind: SurfaceKind::X11,
            x_window: Some(0x2a),
        });
        let back = Message::decode_json(&req.encode_json()).unwrap();
        assert_eq!(back, req);
        assert!(req.encode_json().contains("\"usage\":\"0xb00\""));
        let guest_usage = r#"{"protocol":"lunet-hexp-swapchain-v1","proto_version":1,"type":"pool_request","width":64,"height":64,"format":"AB24","vk_format":"VK_FORMAT_R8G8B8A8_UNORM","usage":"0xb00","count":3,"modifiers":["0x0800000000000072"],"surface_kind":"wayland"}"#;
        match Message::decode_json(guest_usage).unwrap() {
            Message::PoolRequest(r) => {
                assert_eq!(r.usage, 0xb00);
                assert_eq!(r.x_window, None);
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
