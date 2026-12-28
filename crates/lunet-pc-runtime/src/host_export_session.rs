//! Session state machine for `lunet-hexp-swapchain-v1`.
//!
//! Socket I/O and AHB allocation live in the compositor. This module is
//! platform-independent so the transitions can be tested on the host.

use crate::host_ahb_export::{MIN_POOL_BUFFERS, clamp_pool_count};
use crate::host_export_swapchain::{
    Acquire, Bye, Caps, ErrorMsg, FEATURE_SIGNALED_RELEASE, FrameCopy, Hello, Message,
    OfferedBuffer, PoolOffered, PoolRequest, Present, Resize, SurfaceKind, present_is_usable,
};

// Re-export for callers that only need enablement.
pub use crate::host_export_swapchain::{ENV_ENABLE, host_export_enabled as env_enabled};

use std::sync::atomic::{AtomicU64, Ordering};

/// Guest output extent (what the compositor configures guest toplevels to), published by the
/// compositor for the scanout surface gate. 0 = not known yet.
static GUEST_OUTPUT: AtomicU64 = AtomicU64::new(0);

/// Publish the current guest output extent; `None` (or an empty side) means unknown.
pub fn publish_guest_output(size: Option<(u32, u32)>) {
    let packed = match size {
        Some((w, h)) if w > 0 && h > 0 => (u64::from(w) << 32) | u64::from(h),
        _ => 0,
    };
    GUEST_OUTPUT.store(packed, Ordering::Release);
}

/// The last extent passed to [`publish_guest_output`], if known.
pub fn published_guest_output() -> Option<(u32, u32)> {
    match GUEST_OUTPUT.load(Ordering::Acquire) {
        0 => None,
        v => Some(((v >> 32) as u32, v as u32)),
    }
}

/// Error code sent to the guest when the surface gate refuses a pool_request. The guest WSI
/// treats every host error as "use the existing WSI".
pub const SURFACE_GATE_ERROR_CODE: &str = "unsupported_surface";

/// Why the host refuses to scan out a guest swapchain surface directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceGateReject {
    /// X11 window whose extent is not exactly the guest output (popups, tooltips, menus).
    X11NotFullscreen { width: u32, height: u32, output: (u32, u32) },
    /// X11 window while the guest output is not known yet.
    X11OutputUnknown { width: u32, height: u32 },
}

impl SurfaceGateReject {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::X11NotFullscreen { .. } => "x11_not_fullscreen",
            Self::X11OutputUnknown { .. } => "x11_output_unknown",
        }
    }

    pub fn describe(&self) -> String {
        match *self {
            Self::X11NotFullscreen { width, height, output } => format!(
                "surface gate reason={} x11 {width}x{height} != guest output {}x{}",
                self.reason(),
                output.0,
                output.1
            ),
            Self::X11OutputUnknown { width, height } => format!(
                "surface gate reason={} x11 {width}x{height} guest output unknown",
                self.reason()
            ),
        }
    }
}

/// Host-export scanout replaces the whole Android window, so only a surface that owns the
/// window may use it:
/// - Wayland: accepted. The protocol carries no wl_surface role, so a toplevel cannot be told
///   apart from a subsurface/popup here (Wine and gamescope put the swapchain on a subsurface).
/// - X11: accepted only when the window extent equals the guest output exactly; unknown
///   output refuses (conservative: a wrong refusal only costs the zero-copy path).
pub fn surface_gate(
    kind: SurfaceKind,
    width: u32,
    height: u32,
    guest_output: Option<(u32, u32)>,
) -> Result<(), SurfaceGateReject> {
    match kind {
        SurfaceKind::Wayland => Ok(()),
        SurfaceKind::X11 => match guest_output {
            None => Err(SurfaceGateReject::X11OutputUnknown { width, height }),
            Some(output) if output == (width, height) => Ok(()),
            Some(output) => Err(SurfaceGateReject::X11NotFullscreen { width, height, output }),
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPhase {
    Idle,
    CapsSent,
    PoolLive,
    Failed,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    Hello(Hello),
    PoolRequest(PoolRequest),
    Present(Present),
    Resize(Resize),
    Error(ErrorMsg),
    Bye(Bye),
    /// Unix socket EOF / short read / unknown type already mapped here.
    Disconnect,
}

impl Incoming {
    pub fn from_message(msg: Message) -> Result<Self, String> {
        match msg {
            Message::Hello(h) => Ok(Self::Hello(h)),
            Message::PoolRequest(r) => Ok(Self::PoolRequest(r)),
            Message::Present(p) => Ok(Self::Present(p)),
            Message::Resize(r) => Ok(Self::Resize(r)),
            Message::Error(e) => Ok(Self::Error(e)),
            Message::Bye(b) => Ok(Self::Bye(b)),
            Message::Caps(_) | Message::PoolOffered(_) | Message::Acquire(_) => {
                Err("host-to-guest message received from guest".into())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostAction {
    Send(Message),
    AllocPool {
        width: u32,
        height: u32,
        count: u32,
        generation: u32,
    },
    Present {
        buffer_id: u32,
        generation: u32,
        producer_copy: FrameCopy,
    },
    DropPool,
    ClearSticky,
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMachine {
    enabled: bool,
    /// Allocation measured at hello and used to check pool requests.
    caps: Caps,
    phase: SessionPhase,
    generation: u32,
    width: u32,
    height: u32,
    buffer_ids: Vec<u32>,
    surface_kind: Option<SurfaceKind>,
    x_window: Option<u32>,
    bypass: bool,
    signaled_release: bool,
    /// Last negotiated pool size, reused on resize.
    pool_count: u32,
    /// fourcc of the accepted pool_request; every offered buffer must carry it.
    format: String,
    /// Guest output extent for the surface gate (set by the compositor before pool_request).
    guest_output: Option<(u32, u32)>,
    /// Last surface gate refusal, taken by the compositor for (sampled) logging.
    surface_gate_rejection: Option<SurfaceGateReject>,
}

impl SessionMachine {
    pub fn new(enabled: bool, caps: Caps) -> Self {
        Self {
            enabled,
            caps,
            phase: SessionPhase::Idle,
            generation: 0,
            width: 0,
            height: 0,
            buffer_ids: Vec::new(),
            surface_kind: None,
            x_window: None,
            bypass: false,
            signaled_release: false,
            pool_count: 0,
            format: String::new(),
            guest_output: None,
            surface_gate_rejection: None,
        }
    }

    /// Guest output extent the surface gate compares X11 windows against.
    pub fn set_guest_output(&mut self, size: Option<(u32, u32)>) {
        self.guest_output = size.filter(|&(w, h)| w > 0 && h > 0);
    }

    /// The surface gate refusal of the last pool_request, if any (cleared on read).
    pub fn take_surface_gate_rejection(&mut self) -> Option<SurfaceGateReject> {
        self.surface_gate_rejection.take()
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn phase(&self) -> SessionPhase {
        self.phase
    }

    pub fn generation(&self) -> u32 {
        self.generation
    }

    pub fn surface_kind(&self) -> Option<SurfaceKind> {
        self.surface_kind
    }

    pub fn x_window(&self) -> Option<u32> {
        self.x_window
    }

    /// When true, the compositor must not blit or setBuffer the same AHB
    /// again from a wl_surface / Xwayland commit (JSON present owns scanout).
    pub fn bypass_active(&self) -> bool {
        self.bypass
    }

    pub fn should_skip_wl_scanout(&self, is_host_origin_buffer: bool) -> bool {
        self.bypass && is_host_origin_buffer
    }

    pub fn handle(&mut self, ev: Incoming) -> Vec<HostAction> {
        if !self.enabled {
            return self.fail("protocol", "LUNET_HOST_EXPORT=0");
        }
        if self.phase == SessionPhase::Failed || self.phase == SessionPhase::Closed {
            if matches!(ev, Incoming::Bye(_) | Incoming::Disconnect) {
                self.phase = SessionPhase::Closed;
            }
            return vec![HostAction::Close];
        }
        match ev {
            Incoming::Hello(h) => self.on_hello(h),
            Incoming::PoolRequest(r) => self.on_pool_request(r),
            Incoming::Present(p) => self.on_present(p),
            Incoming::Resize(r) => self.on_resize(r),
            Incoming::Error(e) => self.fail("protocol", &e.message),
            Incoming::Bye(_) | Incoming::Disconnect => self.shutdown(),
        }
    }

    /// After the compositor has allocated a live pool.
    pub fn complete_offer(&mut self, buffers: Vec<OfferedBuffer>) -> Vec<HostAction> {
        if !self.enabled || self.phase == SessionPhase::Closed {
            return vec![HostAction::Close];
        }
        if buffers.is_empty() || buffers.iter().any(|b| !b.metadata_ok()) {
            return self.fail("internal", "pool metadata missing header_align/body_offset");
        }
        if buffers.iter().any(|b| b.width != self.width || b.height != self.height) {
            return self.fail("size_mismatch", "offered extent does not match request");
        }
        if let Some(b) = buffers.iter().find(|b| b.drm_fourcc != self.format) {
            let message = format!(
                "offered fourcc {} does not match requested {}",
                b.drm_fourcc, self.format
            );
            return self.fail("unsupported_format", &message);
        }
        self.buffer_ids = buffers.iter().map(|b| b.buffer_id).collect();
        self.phase = SessionPhase::PoolLive;
        self.bypass = true;
        let mut out = vec![HostAction::Send(Message::PoolOffered(PoolOffered {
            pool_generation: self.generation,
            buffers,
        }))];
        // First-round acquire: slot is writable, no fence yet.
        for id in &self.buffer_ids {
            out.push(HostAction::Send(Message::Acquire(Acquire {
                pool_generation: self.generation,
                buffer_id: *id,
                has_acquire: false,
            })));
        }
        out
    }

    /// After SurfaceFlinger signals the previous release, hand the slot back.
    pub fn complete_sf_release(&self, buffer_id: u32) -> Option<HostAction> {
        if self.phase != SessionPhase::PoolLive || !self.buffer_ids.contains(&buffer_id) {
            return None;
        }
        Some(HostAction::Send(Message::Acquire(Acquire {
            pool_generation: self.generation,
            buffer_id,
            has_acquire: true,
        })))
    }

    /// Ids of the live offer; the host returns SurfaceFlinger releases only for these.
    /// Pool ids keep growing across rebuilds, so they are not a small fixed range.
    pub fn buffer_ids(&self) -> &[u32] {
        &self.buffer_ids
    }

    fn on_hello(&mut self, hello: Hello) -> Vec<HostAction> {
        if self.phase != SessionPhase::Idle {
            return self.fail("protocol", "duplicate hello");
        }
        self.surface_kind = Some(hello.surface_kind);
        self.signaled_release = hello.wanted_caps.iter().any(|cap| cap == FEATURE_SIGNALED_RELEASE);
        if self.caps.fourccs.is_empty() {
            self.phase = SessionPhase::Failed;
            return vec![
                HostAction::Send(Message::Caps(Caps::unavailable())),
                HostAction::Close,
            ];
        }
        self.phase = SessionPhase::CapsSent;
        let mut caps = self.caps.clone();
        if !self.signaled_release {
            caps.features.retain(|cap| cap != FEATURE_SIGNALED_RELEASE);
        }
        if !caps.supports_required() {
            return self.fail("protocol", "host caps missing required features");
        }
        vec![HostAction::Send(Message::Caps(caps))]
    }

    fn on_pool_request(&mut self, req: PoolRequest) -> Vec<HostAction> {
        if self.phase != SessionPhase::CapsSent && self.phase != SessionPhase::PoolLive {
            return self.fail("protocol", "pool_request before caps");
        }
        if req.width == 0 || req.height == 0 {
            return self.fail("size_mismatch", "empty pool extent");
        }
        if let Err(reject) = surface_gate(req.surface_kind, req.width, req.height, self.guest_output)
        {
            self.surface_gate_rejection = Some(reject);
            return self.refuse_surface(reject);
        }
        // caps.fourccs lists only what the allocator produced (AB24 AFBC on K50). Offering
        // that pool for another request (e.g. AR24 from VK_FORMAT_B8G8R8A8_*) would swap
        // channels in the guest import, so refuse and let the guest WSI fall back explicitly.
        if !pool_format_in_caps(&req.format, &self.caps) {
            return self.fail(
                "unsupported_format",
                &format!(
                    "pool_request format {} not in host caps [{}]",
                    req.format,
                    self.caps.fourccs.join(",")
                ),
            );
        }
        self.format = req.format.trim().to_string();
        self.surface_kind = Some(req.surface_kind);
        self.x_window = req.x_window;
        let count = clamp_pool_count(req.count);
        self.pool_count = count;
        let rebuild = self.phase == SessionPhase::PoolLive
            && (self.width != req.width || self.height != req.height);
        self.width = req.width;
        self.height = req.height;
        self.generation = self.generation.saturating_add(1);
        self.buffer_ids.clear();
        self.bypass = false; // no scanout until the new offer is complete
        let alloc = HostAction::AllocPool {
            width: req.width,
            height: req.height,
            count,
            generation: self.generation,
        };
        if rebuild {
            vec![HostAction::DropPool, alloc]
        } else {
            vec![alloc]
        }
    }

    fn on_present(&mut self, present: Present) -> Vec<HostAction> {
        if self.phase != SessionPhase::PoolLive {
            return self.fail("busy", "present before pool is live");
        }
        if !present.has_release && !self.signaled_release {
            return self.fail("protocol", "release_complete requires negotiated signaled_release");
        }
        if let Err(e) = present_is_usable(&present, self.generation) {
            let code = if e.contains("generation") {
                "size_mismatch"
            } else {
                "protocol"
            };
            return self.fail(code, e);
        }
        if !self.buffer_ids.contains(&present.buffer_id) {
            return self.fail("protocol", "unknown buffer_id");
        }
        vec![HostAction::Present {
            buffer_id: present.buffer_id,
            generation: present.pool_generation,
            producer_copy: present.producer_copy,
        }]
    }

    fn on_resize(&mut self, resize: Resize) -> Vec<HostAction> {
        if resize.width == 0 || resize.height == 0 {
            return self.fail("size_mismatch", "empty resize");
        }
        self.width = resize.width;
        self.height = resize.height;
        self.generation = self.generation.saturating_add(1);
        self.buffer_ids.clear();
        self.bypass = false;
        self.phase = SessionPhase::CapsSent;
        vec![
            HostAction::DropPool,
            HostAction::AllocPool {
                width: resize.width,
                height: resize.height,
                count: if self.pool_count == 0 {
                    MIN_POOL_BUFFERS as u32
                } else {
                    clamp_pool_count(self.pool_count)
                },
                generation: self.generation,
            },
        ]
    }

    /// Pool allocation/metadata failed. Close the host-export socket so the
    /// guest can use the ordinary WSI path, but do not ClearSticky: a new
    /// attempt in this session would just repeat the same failure.
    pub fn abandon_pool(&mut self, message: &str) -> Vec<HostAction> {
        self.phase = SessionPhase::Failed;
        self.bypass = false;
        self.buffer_ids.clear();
        vec![
            HostAction::Send(Message::Error(ErrorMsg {
                code: "internal".into(),
                message: message.into(),
                buffer_id: None,
                pool_generation: if self.generation == 0 {
                    None
                } else {
                    Some(self.generation)
                },
            })),
            HostAction::DropPool,
            HostAction::Close,
        ]
    }

    fn fail(&mut self, code: &str, message: &str) -> Vec<HostAction> {
        self.phase = SessionPhase::Failed;
        self.bypass = false;
        self.buffer_ids.clear();
        vec![
            HostAction::Send(Message::Error(ErrorMsg {
                code: code.into(),
                message: message.into(),
                buffer_id: None,
                pool_generation: if self.generation == 0 {
                    None
                } else {
                    Some(self.generation)
                },
            })),
            HostAction::DropPool,
            HostAction::ClearSticky,
            HostAction::Close,
        ]
    }

    /// Surface gate refusal. A connection that never owned a pool only gets the error and is
    /// closed: the pre-warmed pool and stickiness stay (no DropPool / ClearSticky churn per
    /// popup). A connection with a live pool (resize to a non-fullscreen extent) fails normally.
    fn refuse_surface(&mut self, reject: SurfaceGateReject) -> Vec<HostAction> {
        let message = reject.describe();
        if self.generation != 0 {
            return self.fail(SURFACE_GATE_ERROR_CODE, &message);
        }
        self.phase = SessionPhase::Failed;
        self.bypass = false;
        self.buffer_ids.clear();
        vec![
            HostAction::Send(Message::Error(ErrorMsg {
                code: SURFACE_GATE_ERROR_CODE.into(),
                message,
                buffer_id: None,
                pool_generation: None,
            })),
            HostAction::Close,
        ]
    }

    fn shutdown(&mut self) -> Vec<HostAction> {
        // A caps-only connection (the guest WSI reads caps.fourccs to order surface
        // formats) never owned a pool: leave the pre-warmed pool and stickiness alone.
        let owned_pool = self.generation != 0;
        self.phase = SessionPhase::Closed;
        self.bypass = false;
        self.buffer_ids.clear();
        // Bye and EOF are terminal. The guest closes without waiting for a
        // reply, so a failed write here would skip the pool cleanup actions.
        let mut out = Vec::new();
        if owned_pool {
            out.push(HostAction::DropPool);
            out.push(HostAction::ClearSticky);
        }
        out.push(HostAction::Close);
        out
    }
}

/// Whether a guest `pool_request.format` fourcc is one the host allocates (`caps.fourccs`).
fn pool_format_in_caps(format: &str, caps: &Caps) -> bool {
    let format = format.trim();
    caps.fourccs.iter().any(|f| f.as_str() == format)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_export_image::{AFBC_UNTILED_BODY_ALIGN, k50_scanout_sample};

    fn scanout_caps() -> Caps {
        let mut image = k50_scanout_sample();
        crate::host_ahb_export::prepare_scanout_layout(&mut image).unwrap();
        Caps::for_layout(&[image.drm_fourcc], image.modifier, image.header_align)
    }

    fn hello() -> Incoming {
        Incoming::Hello(Hello {
            client: "panvk-wsi".into(),
            surface_kind: SurfaceKind::Wayland,
            wanted_caps: vec![
                "header_align_explicit".into(),
                "body_offset_explicit".into(),
                "strict_import".into(),
            ],
        })
    }

    fn pool_req(kind: SurfaceKind, x_window: Option<u32>) -> Incoming {
        pool_req_count(kind, x_window, 3)
    }

    fn pool_req_count(kind: SurfaceKind, x_window: Option<u32>, count: u32) -> Incoming {
        Incoming::PoolRequest(PoolRequest {
            width: 2322,
            height: 1038,
            format: "AB24".into(),
            vk_format: "VK_FORMAT_R8G8B8A8_UNORM".into(),
            usage: 0xb00,
            count,
            modifiers: vec!["0x0800000000000072".into()],
            surface_kind: kind,
            x_window,
        })
    }

    fn offered(id: u32) -> OfferedBuffer {
        let img = k50_scanout_sample().with_reserved_afbc_layout(AFBC_UNTILED_BODY_ALIGN, 152_576);
        OfferedBuffer::from_image(id, &img)
    }

    #[test]
    fn pool_request_outside_caps_fourcc_is_refused_without_alloc() {
        let mut m = SessionMachine::new(true, scanout_caps());
        let _ = m.handle(hello());
        let acts = m.handle(Incoming::PoolRequest(PoolRequest {
            width: 2322,
            height: 1038,
            format: "AR24".into(),
            vk_format: "VK_FORMAT_B8G8R8A8_UNORM".into(),
            usage: 0xb00,
            count: 4,
            modifiers: vec!["0x0800000000000072".into()],
            surface_kind: SurfaceKind::Wayland,
            x_window: None,
        }));
        assert!(!acts.iter().any(|a| matches!(a, HostAction::AllocPool { .. })), "{acts:?}");
        match &acts[0] {
            HostAction::Send(Message::Error(e)) => {
                assert_eq!(e.code, "unsupported_format");
                assert!(e.message.contains("AR24"), "{}", e.message);
                assert!(e.message.contains("AB24"), "{}", e.message);
            }
            other => panic!("expected error, got {other:?}"),
        }
        assert_eq!(m.phase(), SessionPhase::Failed);
        assert!(!m.bypass_active());
    }

    #[test]
    fn pool_request_in_caps_fourcc_still_allocates() {
        assert!(pool_format_in_caps("AB24", &scanout_caps()));
        assert!(pool_format_in_caps(" AB24 ", &scanout_caps()));
        assert!(!pool_format_in_caps("XR24", &scanout_caps()));
        assert!(!pool_format_in_caps("", &scanout_caps()));
        assert!(!pool_format_in_caps("AB24", &Caps::unavailable()));
    }

    fn pool_req_format(format: &str, vk_format: &str) -> Incoming {
        Incoming::PoolRequest(PoolRequest {
            width: 2322,
            height: 1038,
            format: format.into(),
            vk_format: vk_format.into(),
            usage: 0xb00,
            count: 4,
            modifiers: vec!["0x0800000000000072".into()],
            surface_kind: SurfaceKind::Wayland,
            x_window: None,
        })
    }

    fn caps_of(acts: &[HostAction]) -> Caps {
        match &acts[0] {
            HostAction::Send(Message::Caps(c)) => c.clone(),
            other => panic!("expected caps, got {other:?}"),
        }
    }

    #[test]
    fn caps_declare_allocatable_fourccs_and_pool_request_uses_the_same_list() {
        // K50 today: only AB24 is allocated, so only AB24 is declared and AR24 is refused.
        let mut m = SessionMachine::new(true, scanout_caps());
        assert_eq!(caps_of(&m.handle(hello())).fourccs, vec!["AB24".to_string()]);
        let acts = m.handle(pool_req_format("AR24", "VK_FORMAT_B8G8R8A8_UNORM"));
        assert!(!acts.iter().any(|a| matches!(a, HostAction::AllocPool { .. })), "{acts:?}");
        assert!(acts.iter().any(|a| matches!(
            a,
            HostAction::Send(Message::Error(e)) if e.code == "unsupported_format"
        )));

        // A host that really allocates AR24 declares it and accepts the request.
        let mut m = SessionMachine::new(
            true,
            Caps::for_layout(
                &[
                    crate::host_export_image::FOURCC_AB24,
                    crate::host_export_image::FOURCC_AR24,
                ],
                0,
                0,
            ),
        );
        assert_eq!(caps_of(&m.handle(hello())).fourccs, vec!["AB24", "AR24"]);
        let acts = m.handle(pool_req_format("AR24", "VK_FORMAT_B8G8R8A8_UNORM"));
        assert!(matches!(acts[0], HostAction::AllocPool { count: 4, .. }), "{acts:?}");
    }

    #[test]
    fn nothing_allocatable_sends_unavailable_caps_without_alloc() {
        let mut m = SessionMachine::new(true, Caps::unavailable());
        let acts = m.handle(hello());
        let caps = caps_of(&acts);
        assert_eq!(caps, Caps::unavailable());
        assert!(!caps.supports_required());
        assert!(acts.iter().any(|a| matches!(a, HostAction::Close)));
        assert!(!acts.iter().any(|a| matches!(a, HostAction::AllocPool { .. })));
        assert_eq!(m.phase(), SessionPhase::Failed);
        assert!(!acts.iter().any(|a| matches!(a, HostAction::ClearSticky)));
        assert!(matches!(
            m.handle(Incoming::Disconnect).as_slice(),
            [HostAction::Close]
        ));
    }

    #[test]
    fn offer_in_another_fourcc_than_requested_is_refused() {
        let mut m = SessionMachine::new(
            true,
            Caps::for_layout(
                &[
                    crate::host_export_image::FOURCC_AB24,
                    crate::host_export_image::FOURCC_AR24,
                ],
                0,
                0,
            ),
        );
        m.handle(hello());
        let acts = m.handle(pool_req_format("AR24", "VK_FORMAT_B8G8R8A8_UNORM"));
        assert!(matches!(acts[0], HostAction::AllocPool { .. }));
        // The allocator produced AB24 buffers although AR24 was declared and requested.
        let acts = m.complete_offer(vec![offered(1), offered(2), offered(3), offered(4)]);
        match &acts[0] {
            HostAction::Send(Message::Error(e)) => {
                assert_eq!(e.code, "unsupported_format");
                assert!(e.message.contains("AB24") && e.message.contains("AR24"), "{}", e.message);
            }
            other => panic!("expected error, got {other:?}"),
        }
        assert!(!acts.iter().any(|a| matches!(a, HostAction::Send(Message::PoolOffered(_)))));
        assert_eq!(m.phase(), SessionPhase::Failed);
        assert!(!m.bypass_active());
    }

    #[test]
    fn caps_only_connection_leaves_pool_and_sticky_alone() {
        let mut m = SessionMachine::new(true, scanout_caps());
        m.handle(hello());
        let acts = m.handle(Incoming::Bye(Bye {
            reason: "caps_probe".into(),
        }));
        assert_eq!(m.phase(), SessionPhase::Closed);
        assert!(matches!(acts.as_slice(), [HostAction::Close]), "{acts:?}");
    }

    fn go_live(m: &mut SessionMachine) {
        let acts = m.handle(hello());
        assert!(matches!(&acts[0], HostAction::Send(Message::Caps(_))));
        let acts = m.handle(pool_req(SurfaceKind::Wayland, None));
        assert!(matches!(acts[0], HostAction::AllocPool { count: 3, generation: 1, .. }));
        let acts = m.complete_offer(vec![offered(1), offered(2), offered(3)]);
        assert!(matches!(&acts[0], HostAction::Send(Message::PoolOffered(_))));
        assert_eq!(acts.len(), 4); // offer + 3 first-round acquires
        assert!(m.bypass_active());
        assert_eq!(m.phase(), SessionPhase::PoolLive);
    }

    #[test]
    fn completed_release_is_accepted_only_after_negotiation() {
        for negotiated in [false, true] {
            let mut m = SessionMachine::new(true, scanout_caps());
            let Incoming::Hello(mut h) = hello() else { unreachable!() };
            if negotiated {
                h.wanted_caps.push(FEATURE_SIGNALED_RELEASE.into());
            }
            let caps = m.handle(Incoming::Hello(h));
            let HostAction::Send(Message::Caps(caps)) = &caps[0] else { panic!("missing caps") };
            assert_eq!(caps.features.iter().any(|c| c == FEATURE_SIGNALED_RELEASE), negotiated);
            m.handle(pool_req(SurfaceKind::Wayland, None));
            m.complete_offer(vec![offered(1), offered(2), offered(3)]);
            let actions = m.handle(Incoming::Present(Present {
                pool_generation: 1,
                buffer_id: 2,
                has_release: false,
                producer_copy: FrameCopy::Direct,
                damage: None,
            }));
            if negotiated {
                assert!(matches!(&actions[..], [HostAction::Present { buffer_id: 2, .. }]));
            } else {
                assert!(actions.iter().any(|a| matches!(a, HostAction::Send(Message::Error(_)))));
            }
        }
    }

    #[test]
    fn disabled_env_fails_hello_and_does_not_listen_contract() {
        let mut m = SessionMachine::new(env_enabled(Some("0")), scanout_caps());
        assert!(!m.enabled());
        let acts = m.handle(hello());
        assert!(m.phase() == SessionPhase::Failed);
        assert!(acts.iter().any(|a| matches!(a, HostAction::ClearSticky)));
        assert!(acts.iter().any(|a| matches!(a, HostAction::DropPool)));
        assert!(!m.bypass_active());
        assert!(SessionMachine::new(env_enabled(None), scanout_caps()).enabled());
    }

    #[test]
    fn present_and_generation_and_disconnect_recycle() {
        let mut m = SessionMachine::new(true, scanout_caps());
        go_live(&mut m);
        let acts = m.handle(Incoming::Present(Present {
            pool_generation: 1,
            buffer_id: 2,
            has_release: true,
            producer_copy: FrameCopy::GpuBlit("render_import_failed"),
            damage: None,
        }));
        assert_eq!(
            acts,
            vec![HostAction::Present {
                buffer_id: 2,
                generation: 1,
                producer_copy: FrameCopy::GpuBlit("render_import_failed"),
            }]
        );
        assert!(m.should_skip_wl_scanout(true));
        assert!(!m.should_skip_wl_scanout(false));

        let stale = m.handle(Incoming::Present(Present {
            pool_generation: 99,
            buffer_id: 2,
            has_release: true,
            producer_copy: FrameCopy::Direct,
            damage: None,
        }));
        assert!(stale.iter().any(|a| matches!(
            a,
            HostAction::Send(Message::Error(e)) if e.code == "size_mismatch"
        )));

        let mut m = SessionMachine::new(true, scanout_caps());
        go_live(&mut m);
        let acts = m.handle(Incoming::Disconnect);
        assert!(!acts.iter().any(|a| matches!(a, HostAction::Send(_))));
        assert_eq!(m.phase(), SessionPhase::Closed);
        assert!(!m.bypass_active());
        assert!(!m.should_skip_wl_scanout(true));
        assert!(acts.iter().any(|a| matches!(a, HostAction::DropPool)));
        assert!(acts.iter().any(|a| matches!(a, HostAction::ClearSticky)));
        assert!(acts.iter().any(|a| matches!(a, HostAction::Close)));
    }

    #[test]
    fn x11_and_wayland_bypass_mutex_against_double_scanout() {
        for kind in [SurfaceKind::Wayland, SurfaceKind::X11] {
            let mut m = SessionMachine::new(true, scanout_caps());
            m.set_guest_output(Some((2322, 1038)));
            m.handle(hello());
            let xw = if kind == SurfaceKind::X11 { Some(0x2a) } else { None };
            m.handle(pool_req(kind, xw));
            m.complete_offer(vec![offered(1), offered(2), offered(3)]);
            assert_eq!(m.surface_kind(), Some(kind));
            assert_eq!(m.x_window(), xw);
            // Host-origin commits must not setBuffer/blit again.
            assert!(m.should_skip_wl_scanout(true));
            // Other surfaces (cursor/menus) keep the old path.
            assert!(!m.should_skip_wl_scanout(false));
        }
    }

    #[test]
    fn resize_drops_old_generation_and_clears_bypass_until_reoffered() {
        let mut m = SessionMachine::new(true, scanout_caps());
        go_live(&mut m);
        let acts = m.handle(Incoming::Resize(Resize {
            width: 64,
            height: 64,
            reason: "output".into(),
        }));
        assert!(acts.iter().any(|a| matches!(a, HostAction::DropPool)));
        assert!(acts.iter().any(|a| matches!(
            a,
            HostAction::AllocPool { width: 64, height: 64, generation: 2, .. }
        )));
        assert!(!m.bypass_active());
        assert_eq!(m.generation(), 2);
    }

    #[test]
    fn pool_allocation_failure_closes_socket_without_clearing_sticky() {
        let mut m = SessionMachine::new(true, scanout_caps());
        let _ = m.handle(hello());
        let _ = m.handle(pool_req(SurfaceKind::Wayland, None));
        let acts = m.abandon_pool("Gralloc4 query missing modifier/fourcc/planes");
        assert_eq!(m.phase(), SessionPhase::Failed);
        assert!(!m.bypass_active());
        assert!(acts.iter().any(|a| matches!(
            a,
            HostAction::Send(Message::Error(e)) if e.code == "internal"
        )));
        assert!(acts.iter().any(|a| matches!(a, HostAction::DropPool)));
        assert!(acts.iter().any(|a| matches!(a, HostAction::Close)));
        assert!(!acts.iter().any(|a| matches!(a, HostAction::ClearSticky)));
    }

    #[test]
    fn pool_request_honors_guest_count_and_clamps_to_max() {
        let mut m = SessionMachine::new(true, scanout_caps());
        m.handle(hello());
        let acts = m.handle(pool_req_count(SurfaceKind::Wayland, None, 4));
        assert!(matches!(
            acts[0],
            HostAction::AllocPool {
                count: 4,
                generation: 1,
                ..
            }
        ));

        let mut m = SessionMachine::new(true, scanout_caps());
        m.handle(hello());
        let acts = m.handle(pool_req_count(SurfaceKind::Wayland, None, 8));
        assert!(matches!(
            acts[0],
            HostAction::AllocPool {
                count: 6,
                generation: 1,
                ..
            }
        ));

        let mut m = SessionMachine::new(true, scanout_caps());
        m.handle(hello());
        let acts = m.handle(pool_req_count(SurfaceKind::Wayland, None, 1));
        assert!(matches!(
            acts[0],
            HostAction::AllocPool {
                count: 3,
                generation: 1,
                ..
            }
        ));
    }

    #[test]
    fn resize_reuses_last_negotiated_pool_count() {
        let mut m = SessionMachine::new(true, scanout_caps());
        m.handle(hello());
        let acts = m.handle(pool_req_count(SurfaceKind::Wayland, None, 4));
        assert!(matches!(acts[0], HostAction::AllocPool { count: 4, .. }));
        let acts = m.complete_offer(vec![offered(1), offered(2), offered(3), offered(4)]);
        assert!(matches!(&acts[0], HostAction::Send(Message::PoolOffered(_))));
        assert_eq!(acts.len(), 5); // offer + 4 first-round acquires
        let acts = m.handle(Incoming::Resize(Resize {
            width: 64,
            height: 64,
            reason: "output".into(),
        }));
        assert!(acts.iter().any(|a| matches!(
            a,
            HostAction::AllocPool {
                width: 64,
                height: 64,
                count: 4,
                generation: 2,
                ..
            }
        )));
    }

    #[test]
    fn abandon_then_disconnect_keeps_session_sticky() {
        let mut m = SessionMachine::new(true, scanout_caps());
        let _ = m.handle(hello());
        let _ = m.handle(pool_req(SurfaceKind::Wayland, None));
        let _ = m.abandon_pool("Gralloc4 query missing modifier/fourcc/planes");
        let acts = m.handle(Incoming::Disconnect);
        assert_eq!(m.phase(), SessionPhase::Closed);
        assert!(!acts.iter().any(|a| matches!(a, HostAction::ClearSticky)));
    }

    #[test]
    fn sf_releases_follow_the_offered_ids_not_a_fixed_range() {
        let mut m = SessionMachine::new(true, scanout_caps());
        m.handle(hello());
        m.handle(pool_req(SurfaceKind::Wayland, None));
        let acts = m.complete_offer(vec![offered(40), offered(41), offered(42)]);
        assert_eq!(acts.len(), 4);
        assert_eq!(m.buffer_ids(), &[40, 41, 42]);
        for id in m.buffer_ids().to_vec() {
            assert!(matches!(
                m.complete_sf_release(id),
                Some(HostAction::Send(Message::Acquire(a))) if a.buffer_id == id && a.has_acquire
            ));
        }
        assert!(m.complete_sf_release(1).is_none(), "id from an earlier pool");
        m.handle(Incoming::Disconnect);
        assert!(m.buffer_ids().is_empty());
        assert!(m.complete_sf_release(40).is_none());
    }

    fn pool_req_sized(kind: SurfaceKind, width: u32, height: u32) -> Incoming {
        Incoming::PoolRequest(PoolRequest {
            width,
            height,
            format: "AB24".into(),
            vk_format: "VK_FORMAT_R8G8B8A8_UNORM".into(),
            usage: 0xb00,
            count: 3,
            modifiers: vec!["0x0800000000000072".into()],
            surface_kind: kind,
            x_window: if kind == SurfaceKind::X11 { Some(0x2a) } else { None },
        })
    }

    /// The gate refusal: one error with the gate code, close, and no pool side effects.
    fn assert_gate_refused(acts: &[HostAction], m: &mut SessionMachine, reason: &str) {
        assert!(!acts.iter().any(|a| matches!(a, HostAction::AllocPool { .. })), "{acts:?}");
        assert!(!acts.iter().any(|a| matches!(a, HostAction::DropPool | HostAction::ClearSticky)), "{acts:?}");
        match acts {
            [HostAction::Send(Message::Error(e)), HostAction::Close] => {
                assert_eq!(e.code, SURFACE_GATE_ERROR_CODE);
                assert!(e.message.contains(reason), "{}", e.message);
                assert_eq!(e.pool_generation, None);
            }
            other => panic!("expected error + close, got {other:?}"),
        }
        assert_eq!(m.phase(), SessionPhase::Failed);
        assert!(!m.bypass_active());
        assert_eq!(m.take_surface_gate_rejection().map(|r| r.reason()), Some(reason));
        assert_eq!(m.take_surface_gate_rejection(), None, "taken once");
    }

    #[test]
    fn surface_gate_accepts_wayland_with_or_without_known_output() {
        for output in [None, Some((1280, 800))] {
            let mut m = SessionMachine::new(true, scanout_caps());
            m.set_guest_output(output);
            m.handle(hello());
            let acts = m.handle(pool_req_sized(SurfaceKind::Wayland, 2322, 1038));
            assert!(acts.iter().any(|a| matches!(a, HostAction::AllocPool { .. })), "{acts:?}");
            assert_eq!(m.take_surface_gate_rejection(), None);
        }
    }

    #[test]
    fn surface_gate_accepts_x11_window_exactly_the_guest_output() {
        let mut m = SessionMachine::new(true, scanout_caps());
        m.set_guest_output(Some((1280, 800)));
        m.handle(hello());
        let acts = m.handle(pool_req_sized(SurfaceKind::X11, 1280, 800));
        assert!(
            acts.iter().any(|a| matches!(a, HostAction::AllocPool { width: 1280, height: 800, .. })),
            "{acts:?}"
        );
        assert_eq!(m.take_surface_gate_rejection(), None);
    }

    #[test]
    fn surface_gate_refuses_small_x11_popups_seen_on_k50() {
        for (w, h) in [(1, 1), (32, 32), (64, 24), (64, 64), (480, 176)] {
            let mut m = SessionMachine::new(true, scanout_caps());
            m.set_guest_output(Some((1280, 800)));
            m.handle(hello());
            let acts = m.handle(pool_req_sized(SurfaceKind::X11, w, h));
            assert_gate_refused(&acts, &mut m, "x11_not_fullscreen");
            if let HostAction::Send(Message::Error(e)) = &acts[0] {
                assert!(e.message.contains(&format!("{w}x{h}")), "{}", e.message);
                assert!(e.message.contains("1280x800"), "{}", e.message);
            }
        }
    }

    #[test]
    fn surface_gate_refuses_x11_one_pixel_off_the_guest_output() {
        for (w, h) in [(1279, 800), (1281, 800), (1280, 799), (1280, 801), (800, 1280)] {
            let mut m = SessionMachine::new(true, scanout_caps());
            m.set_guest_output(Some((1280, 800)));
            m.handle(hello());
            let acts = m.handle(pool_req_sized(SurfaceKind::X11, w, h));
            assert_gate_refused(&acts, &mut m, "x11_not_fullscreen");
        }
    }

    #[test]
    fn surface_gate_refuses_x11_while_guest_output_is_unknown() {
        // Conservative: without a known guest output no X11 window may take the Android window.
        for unknown in [None, Some((0, 800)), Some((1280, 0))] {
            let mut m = SessionMachine::new(true, scanout_caps());
            m.set_guest_output(unknown);
            m.handle(hello());
            let acts = m.handle(pool_req_sized(SurfaceKind::X11, 1280, 800));
            assert_gate_refused(&acts, &mut m, "x11_output_unknown");
        }
    }

    #[test]
    fn surface_gate_on_resize_of_a_live_x11_pool_fails_and_drops_its_own_pool() {
        let mut m = SessionMachine::new(true, scanout_caps());
        m.set_guest_output(Some((2322, 1038)));
        m.handle(hello());
        m.handle(pool_req(SurfaceKind::X11, Some(0x2a)));
        m.complete_offer(vec![offered(1), offered(2), offered(3)]);
        assert!(m.bypass_active());
        let acts = m.handle(pool_req_sized(SurfaceKind::X11, 480, 176));
        assert!(acts.iter().any(|a| matches!(a, HostAction::DropPool)), "{acts:?}");
        assert!(!m.bypass_active());
        assert_eq!(m.phase(), SessionPhase::Failed);
    }

    #[test]
    fn surface_gate_is_a_pure_function_of_kind_extent_and_output() {
        assert_eq!(surface_gate(SurfaceKind::Wayland, 1, 1, None), Ok(()));
        assert_eq!(surface_gate(SurfaceKind::X11, 1280, 800, Some((1280, 800))), Ok(()));
        assert_eq!(
            surface_gate(SurfaceKind::X11, 1, 1, Some((1280, 800))),
            Err(SurfaceGateReject::X11NotFullscreen { width: 1, height: 1, output: (1280, 800) })
        );
        assert_eq!(
            surface_gate(SurfaceKind::X11, 1280, 800, None),
            Err(SurfaceGateReject::X11OutputUnknown { width: 1280, height: 800 })
        );
    }

    #[test]
    fn published_guest_output_round_trips_and_unknown_is_none() {
        // Single test owns the process-wide value to stay independent of test order.
        publish_guest_output(Some((1280, 800)));
        assert_eq!(published_guest_output(), Some((1280, 800)));
        publish_guest_output(Some((0, 800)));
        assert_eq!(published_guest_output(), None);
        publish_guest_output(Some((u32::MAX, 1)));
        assert_eq!(published_guest_output(), Some((u32::MAX, 1)));
        publish_guest_output(None);
        assert_eq!(published_guest_output(), None);
    }
}
