//! Host-side zero-dependency X11 focus keeper for bare Xwayland (`:1`).
//!
//! Xwayland does not run a window manager, so Steam (`steamwebhelper` CEF) and Wine X11
//! clients never receive `XSetInputFocus` or `_NET_ACTIVE_WINDOW` after mapping. This module
//! connects to the guest's `tmp_dir/.X11-unix/X1` socket, watches `SubstructureNotify` events
//! on the root window, and focuses the topmost viewable non-override-redirect window `>= 200x150`
//! so keyboard input reaches Big Picture and game windows without 1x1 helpers stealing focus.

use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

const X11_CW_EVENT_MASK: u32 = 0x0000_0800;
const X11_SUBSTRUCTURE_NOTIFY_MASK: u32 = 0x0008_0000;
const X11_PROP_MODE_REPLACE: u8 = 0;
const X11_XA_ATOM: u32 = 4;
const X11_XA_WINDOW: u32 = 33;
const X11_CLIENT_MESSAGE: u8 = 33;
const X11_REVERT_TO_POINTER_ROOT: u8 = 1;
const X11_MAP_STATE_VIEWABLE: u8 = 2;

const MIN_FOCUS_WIDTH: u16 = 200;
const MIN_FOCUS_HEIGHT: u16 = 150;

pub(crate) struct X11FocusGuard {
    stop: Arc<AtomicBool>,
    desired_refresh_hz: Arc<AtomicU32>,
    panel_refresh_hz: u32,
    #[cfg(unix)]
    join: Option<std::thread::JoinHandle<()>>,
}

impl X11FocusGuard {
    #[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
    pub(crate) fn spawn(tmp_dir: PathBuf) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let panel_refresh_hz =
            parse_panel_refresh_hz(std::env::var("LUNET_DISPLAY_REFRESH_HZ").ok().as_deref());
        let desired_refresh_hz = Arc::new(AtomicU32::new(panel_refresh_hz));
        #[cfg(unix)]
        let join = {
            let stop_flag = Arc::clone(&stop);
            let hz_flag = Arc::clone(&desired_refresh_hz);
            std::thread::Builder::new()
                .name("lunet-x11-focus".into())
                .spawn(move || focus_loop(tmp_dir, hz_flag, &stop_flag))
                .ok()
        };
        #[cfg(not(unix))]
        let _ = tmp_dir;
        Self {
            stop,
            desired_refresh_hz,
            panel_refresh_hz,
            #[cfg(unix)]
            join,
        }
    }

    /// Dynamically align Xwayland's active XRandR refresh rate with the compositor/ADPF FPS
    /// ceiling (e.g. 120 -> 60 -> 40 on thermal throttle, and 60 -> 120 on recovery) so Chromium
    /// CEF never submits 120 FPS into a 60 FPS-capped compositor.
    #[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
    pub(crate) fn set_refresh_hz(&self, fps_cap: Option<u32>) {
        let target = resolve_randr_refresh_hz(self.panel_refresh_hz, fps_cap);
        self.desired_refresh_hz.store(target, Ordering::Release);
    }
}

impl Drop for X11FocusGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        #[cfg(unix)]
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

#[inline]
pub(crate) fn window_qualifies(
    map_state: u8,
    override_redirect: u8,
    width: u16,
    height: u16,
) -> bool {
    map_state == X11_MAP_STATE_VIEWABLE
        && override_redirect == 0
        && width >= MIN_FOCUS_WIDTH
        && height >= MIN_FOCUS_HEIGHT
}

#[inline]
pub(crate) fn parse_setup_root_window(body: &[u8]) -> Option<u32> {
    // Setup body starts right after the 8-byte connection setup header.
    if body.len() < 32 {
        return None;
    }
    let vendor_len = u16::from_le_bytes([body[16], body[17]]) as usize;
    let num_formats = body[21] as usize;
    let padded_vendor = (vendor_len + 3) & !3;
    let screen_off = 32 + padded_vendor + 8 * num_formats;
    let root_bytes = body.get(screen_off..screen_off + 4)?;
    Some(u32::from_le_bytes([
        root_bytes[0],
        root_bytes[1],
        root_bytes[2],
        root_bytes[3],
    ]))
}

pub(crate) fn build_intern_atom_req(name: &str, only_if_exists: bool) -> Vec<u8> {
    let name_bytes = name.as_bytes();
    let padded_len = (name_bytes.len() + 3) & !3;
    let words = ((8 + padded_len) / 4) as u16;
    let mut pkt = vec![0u8; 8 + padded_len];
    pkt[0] = 16; // InternAtom
    pkt[1] = if only_if_exists { 1 } else { 0 };
    pkt[2..4].copy_from_slice(&words.to_le_bytes());
    pkt[4..6].copy_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    pkt[8..8 + name_bytes.len()].copy_from_slice(name_bytes);
    pkt
}

pub(crate) fn build_change_root_event_mask_req(root: u32) -> [u8; 16] {
    let mut pkt = [0u8; 16];
    pkt[0] = 2; // ChangeWindowAttributes
    pkt[2..4].copy_from_slice(&4u16.to_le_bytes());
    pkt[4..8].copy_from_slice(&root.to_le_bytes());
    pkt[8..12].copy_from_slice(&X11_CW_EVENT_MASK.to_le_bytes());
    pkt[12..16].copy_from_slice(&X11_SUBSTRUCTURE_NOTIFY_MASK.to_le_bytes());
    pkt
}

pub(crate) fn build_set_input_focus_req(win: u32) -> [u8; 12] {
    let mut pkt = [0u8; 12];
    pkt[0] = 42; // SetInputFocus
    pkt[1] = X11_REVERT_TO_POINTER_ROOT;
    pkt[2..4].copy_from_slice(&3u16.to_le_bytes());
    pkt[4..8].copy_from_slice(&win.to_le_bytes());
    // time = 0 (CurrentTime)
    pkt
}

pub(crate) fn build_change_net_active_window_req(
    root: u32,
    net_active_atom: u32,
    win: u32,
) -> [u8; 28] {
    let mut pkt = [0u8; 28];
    pkt[0] = 18; // ChangeProperty
    pkt[1] = X11_PROP_MODE_REPLACE;
    pkt[2..4].copy_from_slice(&7u16.to_le_bytes());
    pkt[4..8].copy_from_slice(&root.to_le_bytes());
    pkt[8..12].copy_from_slice(&net_active_atom.to_le_bytes());
    pkt[12..16].copy_from_slice(&X11_XA_WINDOW.to_le_bytes());
    pkt[16] = 32; // format = 32-bit
    pkt[20..24].copy_from_slice(&1u32.to_le_bytes());
    pkt[24..28].copy_from_slice(&win.to_le_bytes());
    pkt
}

pub(crate) fn build_change_atom_list_prop_req(win: u32, prop_atom: u32, atoms: &[u32]) -> Vec<u8> {
    let words = (6 + atoms.len()) as u16;
    let mut pkt = Vec::with_capacity(24 + atoms.len() * 4);
    pkt.push(18); // ChangeProperty
    pkt.push(X11_PROP_MODE_REPLACE);
    pkt.extend_from_slice(&words.to_le_bytes());
    pkt.extend_from_slice(&win.to_le_bytes());
    pkt.extend_from_slice(&prop_atom.to_le_bytes());
    pkt.extend_from_slice(&X11_XA_ATOM.to_le_bytes());
    pkt.push(32); // format = 32-bit
    pkt.extend_from_slice(&[0u8; 3]);
    pkt.extend_from_slice(&(atoms.len() as u32).to_le_bytes());
    for &atom in atoms {
        pkt.extend_from_slice(&atom.to_le_bytes());
    }
    pkt
}

pub(crate) fn build_wm_take_focus_send_event_req(
    win: u32,
    wm_protocols_atom: u32,
    wm_take_focus_atom: u32,
) -> [u8; 44] {
    let mut pkt = [0u8; 44];
    pkt[0] = 25; // SendEvent
    pkt[1] = 0; // propagate = false
    pkt[2..4].copy_from_slice(&11u16.to_le_bytes());
    pkt[4..8].copy_from_slice(&win.to_le_bytes());
    // ClientMessage starts at offset 12 (32 bytes)
    pkt[12] = X11_CLIENT_MESSAGE;
    pkt[13] = 32; // format = 32-bit
    pkt[16..20].copy_from_slice(&win.to_le_bytes());
    pkt[20..24].copy_from_slice(&wm_protocols_atom.to_le_bytes());
    pkt[24..28].copy_from_slice(&wm_take_focus_atom.to_le_bytes());
    // time = 0 (CurrentTime) at bytes 28..32
    pkt
}

#[inline]
pub(crate) fn parse_get_input_focus_reply(pkt: &[u8; 32]) -> u32 {
    u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]])
}

pub(crate) fn parse_panel_refresh_hz(raw: Option<&str>) -> u32 {
    raw.and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&hz| (30..=240).contains(&hz))
        .unwrap_or(60)
}

pub(crate) fn resolve_randr_refresh_hz(panel_hz: u32, fps_cap: Option<u32>) -> u32 {
    let base = panel_hz.clamp(30, 240);
    match fps_cap {
        Some(cap) => cap.clamp(30, base),
        None => base,
    }
}

pub(crate) fn build_query_extension_req(name: &str) -> Vec<u8> {
    let bytes = name.as_bytes();
    let padded = (bytes.len() + 3) & !3;
    let words = ((8 + padded) / 4) as u16;
    let mut pkt = vec![0u8; 8 + padded];
    pkt[0] = 98; // QueryExtension
    pkt[2..4].copy_from_slice(&words.to_le_bytes());
    pkt[4..6].copy_from_slice(&(bytes.len() as u16).to_le_bytes());
    pkt[8..8 + bytes.len()].copy_from_slice(bytes);
    pkt
}

pub(crate) fn build_rr_create_mode_req(
    randr_op: u8,
    root: u32,
    width: u16,
    height: u16,
    hz: u32,
) -> Vec<u8> {
    let h_sync_start = width.saturating_add(48);
    let h_sync_end = width.saturating_add(80);
    let h_total = width.saturating_add(160);
    let v_sync_start = height.saturating_add(3);
    let v_sync_end = height.saturating_add(9);
    let v_total = height.saturating_add(30);
    let dot_clock = ((h_total as u64) * (v_total as u64) * (hz as u64)).min(u32::MAX as u64) as u32;
    let name = format!("{width}x{height}_{hz}");
    let name_bytes = name.as_bytes();
    let padded = (name_bytes.len() + 3) & !3;
    let words = ((40 + padded) / 4) as u16;
    let mut pkt = vec![0u8; 40 + padded];
    pkt[0] = randr_op;
    pkt[1] = 16; // RRCreateMode
    pkt[2..4].copy_from_slice(&words.to_le_bytes());
    pkt[4..8].copy_from_slice(&root.to_le_bytes());
    // xRRModeInfo (32 bytes at offset 8..40)
    pkt[12..14].copy_from_slice(&width.to_le_bytes());
    pkt[14..16].copy_from_slice(&height.to_le_bytes());
    pkt[16..20].copy_from_slice(&dot_clock.to_le_bytes());
    pkt[20..22].copy_from_slice(&h_sync_start.to_le_bytes());
    pkt[22..24].copy_from_slice(&h_sync_end.to_le_bytes());
    pkt[24..26].copy_from_slice(&h_total.to_le_bytes());
    pkt[28..30].copy_from_slice(&v_sync_start.to_le_bytes());
    pkt[30..32].copy_from_slice(&v_sync_end.to_le_bytes());
    pkt[32..34].copy_from_slice(&v_total.to_le_bytes());
    pkt[34..36].copy_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    pkt[40..40 + name_bytes.len()].copy_from_slice(name_bytes);
    pkt
}

pub(crate) fn build_rr_set_crtc_config_req(
    randr_op: u8,
    crtc: u32,
    crtc_info: &[u8; 32],
    config_timestamp: u32,
    mode: u32,
    output: u32,
) -> [u8; 32] {
    let mut pkt = [0u8; 32];
    pkt[0] = randr_op;
    pkt[1] = 21; // RRSetCrtcConfig
    pkt[2..4].copy_from_slice(&8u16.to_le_bytes());
    pkt[4..8].copy_from_slice(&crtc.to_le_bytes());
    // Keep the timestamp, position and rotation from the RRGetCrtcInfo reply.
    pkt[8..12].copy_from_slice(&crtc_info[8..12]);
    pkt[12..16].copy_from_slice(&config_timestamp.to_le_bytes());
    pkt[16..20].copy_from_slice(&crtc_info[12..16]);
    pkt[20..24].copy_from_slice(&mode.to_le_bytes());
    pkt[24..26].copy_from_slice(&crtc_info[24..26]);
    pkt[28..32].copy_from_slice(&output.to_le_bytes());
    pkt
}

struct ScreenResources {
    config_ts: u32,
    outputs: Vec<u32>,
    modes: Vec<ScreenMode>,
}

struct ScreenMode {
    id: u32,
    width: u16,
    height: u16,
    hz: f64,
}

fn parse_rr_screen_resources(pkt: &[u8; 32], extra: &[u8]) -> Option<ScreenResources> {
    let config_ts = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
    let n_crtcs = u16::from_le_bytes([pkt[16], pkt[17]]) as usize;
    let n_outputs = u16::from_le_bytes([pkt[18], pkt[19]]) as usize;
    let n_modes = u16::from_le_bytes([pkt[20], pkt[21]]) as usize;
    let out_off = n_crtcs.checked_mul(4)?;
    let modes_off = out_off.checked_add(n_outputs.checked_mul(4)?)?;
    let modes_end = modes_off.checked_add(n_modes.checked_mul(32)?)?;
    if extra.len() < modes_end {
        return None;
    }
    let outputs = randr_ids(&extra[out_off..modes_off]);
    let mut modes = Vec::with_capacity(n_modes);
    for m in extra[modes_off..modes_end].as_chunks::<32>().0 {
        let id = u32::from_le_bytes([m[0], m[1], m[2], m[3]]);
        let width = u16::from_le_bytes([m[4], m[5]]);
        let height = u16::from_le_bytes([m[6], m[7]]);
        let dot_clock = u32::from_le_bytes([m[8], m[9], m[10], m[11]]) as f64;
        let h_total = u16::from_le_bytes([m[16], m[17]]) as f64;
        let v_total = u16::from_le_bytes([m[24], m[25]]) as f64;
        let hz = if h_total > 0.0 && v_total > 0.0 {
            dot_clock / (h_total * v_total)
        } else {
            0.0
        };
        modes.push(ScreenMode { id, width, height, hz });
    }
    Some(ScreenResources { config_ts, outputs, modes })
}

fn randr_ids(bytes: &[u8]) -> Vec<u32> {
    bytes.as_chunks::<4>().0.iter().copied().map(u32::from_le_bytes).collect()
}

/// Parse the mode IDs already attached to an output from an `RRGetOutputInfo` reply.
/// `xRRGetOutputInfoReply` is 36 bytes: `nCrtcs` at `pkt[26..28]`, `nModes` at `pkt[28..30]`,
/// followed in `extra` by `nClones` + `nameLength` (4 bytes), then `nCrtcs` CRTC IDs, then
/// `nModes` Mode IDs.
pub(crate) fn parse_rr_output_modes(pkt: &[u8; 32], extra: &[u8]) -> Option<Vec<u32>> {
    let n_crtcs = u16::from_le_bytes([pkt[26], pkt[27]]) as usize;
    let n_modes = u16::from_le_bytes([pkt[28], pkt[29]]) as usize;
    let modes_off = 4usize.checked_add(n_crtcs.checked_mul(4)?)?;
    let modes_end = modes_off.checked_add(n_modes.checked_mul(4)?)?;
    if extra.len() < modes_end {
        return None;
    }
    Some(randr_ids(&extra[modes_off..modes_end]))
}

#[cfg(unix)]
mod unix_wire {
    use super::*;
    use std::io::{self, ErrorKind, Read, Write};
    use std::os::unix::net::UnixStream;
    use std::path::Path;
    use std::time::{Duration, Instant};

    #[inline]
    fn setup_handshake_packet() -> [u8; 12] {
        let mut buf = [0u8; 12];
        buf[0] = b'l';
        buf[2..4].copy_from_slice(&11u16.to_le_bytes());
        buf
    }

    fn build_rr_get_screen_resources_req(randr_op: u8, root: u32) -> [u8; 8] {
        let mut pkt = [0u8; 8];
        pkt[0] = randr_op;
        pkt[1] = 8; // RRGetScreenResources
        pkt[2..4].copy_from_slice(&2u16.to_le_bytes());
        pkt[4..8].copy_from_slice(&root.to_le_bytes());
        pkt
    }

    // These RandR requests have the same two CARD32 payload fields.
    const RR_QUERY_VERSION: u8 = 0;
    const RR_GET_OUTPUT_INFO: u8 = 9;
    const RR_ADD_OUTPUT_MODE: u8 = 18;
    const RR_GET_CRTC_INFO: u8 = 20;

    fn randr_request(op: u8, request: u8, first: u32, second: u32) -> [u8; 12] {
        let mut pkt = [op, request, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        pkt[4..8].copy_from_slice(&first.to_le_bytes());
        pkt[8..12].copy_from_slice(&second.to_le_bytes());
        pkt
    }

    fn log_info(msg: &str) {
        #[cfg(target_os = "android")]
        lunet_wl_compositor::android::log::info(msg);
        #[cfg(not(target_os = "android"))]
        let _ = msg;
    }

    pub(super) fn focus_loop(
        tmp_dir: PathBuf,
        desired_refresh_hz: Arc<AtomicU32>,
        stop: &AtomicBool,
    ) {
        let sock_path = tmp_dir.join(".X11-unix").join("X1");
        while !stop.load(Ordering::Acquire) {
            if !sock_path.exists() {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            if run_connection(&sock_path, &desired_refresh_hz, stop).is_err()
                && !stop.load(Ordering::Acquire)
            {
                std::thread::sleep(Duration::from_millis(150));
            }
        }
    }

    fn connect_and_setup(sock_path: &Path) -> io::Result<(UnixStream, u32)> {
        let mut stream = UnixStream::connect(sock_path)?;
        stream.set_read_timeout(Some(Duration::from_millis(250)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        stream.write_all(&setup_handshake_packet())?;

        let mut hdr = [0u8; 8];
        stream.read_exact(&mut hdr)?;
        if hdr[0] != 1 {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "X11 setup refused",
            ));
        }
        let add_words = u16::from_le_bytes([hdr[6], hdr[7]]) as usize;
        let mut body = vec![0u8; add_words * 4];
        stream.read_exact(&mut body)?;
        let root = parse_setup_root_window(&body)
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "X11 setup root missing"))?;
        Ok((stream, root))
    }

    /// Read next X11 Reply (`byte[0] == 1`), skipping interleaved X11 events (`byte[0] >= 2`).
    fn read_reply(stream: &mut UnixStream) -> io::Result<([u8; 32], Vec<u8>)> {
        loop {
            let mut pkt = [0u8; 32];
            stream.read_exact(&mut pkt)?;
            match pkt[0] {
                0 => {
                    return Err(io::Error::new(
                        ErrorKind::Other,
                        format!("X11 error code={} op={}", pkt[1], pkt[10]),
                    ));
                }
                1 => {
                    let extra_words =
                        u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]) as usize;
                    let mut extra = vec![0u8; extra_words.min(16384) * 4];
                    if !extra.is_empty() {
                        stream.read_exact(&mut extra)?;
                    }
                    return Ok((pkt, extra));
                }
                _ => continue,
            }
        }
    }

    fn intern_atom(stream: &mut UnixStream, name: &str) -> io::Result<u32> {
        stream.write_all(&build_intern_atom_req(name, false))?;
        let (pkt, _) = read_reply(stream)?;
        Ok(u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]))
    }

    fn query_tree(stream: &mut UnixStream, root: u32) -> io::Result<Vec<u32>> {
        let mut req = [0u8; 8];
        req[0] = 15; // QueryTree
        req[2..4].copy_from_slice(&2u16.to_le_bytes());
        req[4..8].copy_from_slice(&root.to_le_bytes());
        stream.write_all(&req)?;
        let (pkt, extra) = read_reply(stream)?;
        let count = u16::from_le_bytes([pkt[16], pkt[17]]) as usize;
        let mut children = Vec::with_capacity(count.min(extra.len() / 4));
        for chunk in extra.chunks_exact(4).take(count) {
            children.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        Ok(children)
    }

    fn window_info(stream: &mut UnixStream, win: u32) -> io::Result<(u8, u8, u16, u16)> {
        let mut attr_req = [0u8; 8];
        attr_req[0] = 3; // GetWindowAttributes
        attr_req[2..4].copy_from_slice(&2u16.to_le_bytes());
        attr_req[4..8].copy_from_slice(&win.to_le_bytes());
        stream.write_all(&attr_req)?;
        let (attr_pkt, _) = read_reply(stream)?;

        let mut geom_req = [0u8; 8];
        geom_req[0] = 14; // GetGeometry
        geom_req[2..4].copy_from_slice(&2u16.to_le_bytes());
        geom_req[4..8].copy_from_slice(&win.to_le_bytes());
        stream.write_all(&geom_req)?;
        let (geom_pkt, _) = read_reply(stream)?;

        let map_state = attr_pkt[26];
        let override_redirect = attr_pkt[27];
        let width = u16::from_le_bytes([geom_pkt[16], geom_pkt[17]]);
        let height = u16::from_le_bytes([geom_pkt[18], geom_pkt[19]]);
        Ok((map_state, override_redirect, width, height))
    }

    struct FocusAtoms {
        net_active: u32,
        net_wm_state: u32,
        net_wm_state_focused: u32,
        net_supported: u32,
        wm_protocols: u32,
        wm_take_focus: u32,
    }

    fn get_input_focus(stream: &mut UnixStream) -> io::Result<u32> {
        let req = [43u8, 0, 1, 0]; // GetInputFocus
        stream.write_all(&req)?;
        let (pkt, _) = read_reply(stream)?;
        Ok(parse_get_input_focus_reply(&pkt))
    }

    fn focus_best_toplevel(
        stream: &mut UnixStream,
        root: u32,
        atoms: &FocusAtoms,
        last_focused: &mut u32,
        force: bool,
    ) -> io::Result<()> {
        let children = query_tree(stream, root)?;
        for &win in children.iter().rev() {
            let Ok((map_state, override_redirect, w, h)) = window_info(stream, win) else {
                continue;
            };
            if window_qualifies(map_state, override_redirect, w, h) {
                stream.write_all(&build_set_input_focus_req(win))?;
                if atoms.net_active != 0 {
                    stream.write_all(&build_change_net_active_window_req(
                        root,
                        atoms.net_active,
                        win,
                    ))?;
                }
                if atoms.net_wm_state != 0 && atoms.net_wm_state_focused != 0 {
                    stream.write_all(&build_change_atom_list_prop_req(
                        win,
                        atoms.net_wm_state,
                        &[atoms.net_wm_state_focused],
                    ))?;
                }
                if atoms.wm_protocols != 0 && atoms.wm_take_focus != 0 {
                    stream.write_all(&build_wm_take_focus_send_event_req(
                        win,
                        atoms.wm_protocols,
                        atoms.wm_take_focus,
                    ))?;
                }
                if *last_focused != win || force {
                    *last_focused = win;
                    log_info(&format!(
                        "lunet-x11-focus: focused win=0x{win:x} size={w}x{h} (ewmh+take_focus)"
                    ));
                }
                break;
            }
        }
        Ok(())
    }

    /// Align rootful Xwayland's synthetic `XWAYLAND0` RandR mode with the active Android/ADPF
    /// refresh ceiling (e.g. 120/144/165/185 Hz when cool, stepping down cleanly to 60/40 Hz on
    /// thermal throttle and back up on recovery) so Chromium CEF (`steamwebhelper`) and games
    /// drive their BeginFrame/VSync clocks in 1:1 lockstep with the compositor.
    ///
    /// Returns `Ok(true)` when a connected CRTC was confirmed or updated to `target_hz`, or
    /// `Ok(false)` when no connected CRTC was ready yet.
    fn sync_randr_refresh_rate(
        stream: &mut UnixStream,
        root: u32,
        target_hz: u32,
    ) -> io::Result<bool> {
        stream.write_all(&build_query_extension_req("RANDR"))?;
        let (ext_pkt, _) = read_reply(stream)?;
        if ext_pkt[8] == 0 {
            return Err(io::Error::new(ErrorKind::Unsupported, "RANDR absent"));
        }
        let randr_op = ext_pkt[9];

        stream.write_all(&randr_request(randr_op, RR_QUERY_VERSION, 1, 2))?;
        let _ = read_reply(stream)?;

        stream.write_all(&build_rr_get_screen_resources_req(randr_op, root))?;
        let (res_pkt, res_extra) = read_reply(stream)?;
        let ScreenResources { config_ts, outputs, modes } = parse_rr_screen_resources(&res_pkt, &res_extra)
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "bad RRGetScreenResources"))?;

        for output in outputs {
            stream.write_all(&randr_request(randr_op, RR_GET_OUTPUT_INFO, output, config_ts))?;
            let (oi_pkt, oi_extra) = read_reply(stream)?;
            if oi_pkt[1] != 0 || oi_pkt[24] != 0 {
                continue; // Not Success or not RR_Connected
            }
            let crtc = u32::from_le_bytes([oi_pkt[12], oi_pkt[13], oi_pkt[14], oi_pkt[15]]);
            if crtc == 0 {
                continue;
            }
            let attached_modes = parse_rr_output_modes(&oi_pkt, &oi_extra).unwrap_or_default();

            stream.write_all(&randr_request(randr_op, RR_GET_CRTC_INFO, crtc, config_ts))?;
            let (ci_pkt, _) = read_reply(stream)?;
            if ci_pkt[1] != 0 {
                continue;
            }
            let width = u16::from_le_bytes([ci_pkt[16], ci_pkt[17]]);
            let height = u16::from_le_bytes([ci_pkt[18], ci_pkt[19]]);
            let cur_mode = u32::from_le_bytes([ci_pkt[20], ci_pkt[21], ci_pkt[22], ci_pkt[23]]);
            if width == 0 || height == 0 {
                continue;
            }
            if let Some(current) = modes.iter().find(|m| m.id == cur_mode)
                && (current.hz - f64::from(target_hz)).abs() <= 1.5
            {
                log_info(&format!(
                    "lunet-x11-focus: randr already {width}x{height}@{:.2}Hz (target={target_hz}Hz)", current.hz
                ));
                return Ok(true);
            }

            // Reuse an existing matching mode (e.g. built-in 59.81Hz on thermal step-down or a
            // previously created 120Hz mode on thermal recovery) instead of creating duplicates.
            let existing_mode = modes
                .iter()
                .find(|m| {
                    m.width == width && m.height == height && (m.hz - f64::from(target_hz)).abs() <= 1.5
                })
                .map(|m| m.id);

            let (chosen_mode, reused) = if let Some(id) = existing_mode {
                (id, true)
            } else {
                stream.write_all(&build_rr_create_mode_req(
                    randr_op, root, width, height, target_hz,
                ))?;
                let (cm_pkt, _) = read_reply(stream)?;
                let created = u32::from_le_bytes([cm_pkt[8], cm_pkt[9], cm_pkt[10], cm_pkt[11]]);
                if created == 0 {
                    return Err(io::Error::new(ErrorKind::Other, "RRCreateMode returned 0"));
                }
                (created, false)
            };

            if !attached_modes.contains(&chosen_mode) {
                stream.write_all(&randr_request(randr_op, RR_ADD_OUTPUT_MODE, output, chosen_mode))?;
            }
            stream.write_all(&build_rr_set_crtc_config_req(
                randr_op,
                crtc,
                &ci_pkt,
                config_ts,
                chosen_mode,
                output,
            ))?;
            let (sc_pkt, _) = read_reply(stream)?;
            if sc_pkt[1] != 0 {
                return Err(io::Error::new(
                    ErrorKind::Other,
                    format!("RRSetCrtcConfig status={}", sc_pkt[1]),
                ));
            }
            log_info(&format!(
                "lunet-x11-focus: randr mode set {width}x{height}@{target_hz}Hz output=0x{output:x} crtc=0x{crtc:x} mode=0x{chosen_mode:x} reused={reused}"
            ));
            return Ok(true);
        }
        Ok(false)
    }

    fn run_connection(
        sock_path: &Path,
        desired_refresh_hz: &AtomicU32,
        stop: &AtomicBool,
    ) -> io::Result<()> {
        let (mut stream, root) = connect_and_setup(sock_path)?;
        let mut applied_hz = 0u32;
        let mut last_randr_retry = Instant::now() - Duration::from_secs(2);
        let initial_hz = desired_refresh_hz.load(Ordering::Acquire);
        if (30..=240).contains(&initial_hz) {
            match sync_randr_refresh_rate(&mut stream, root, initial_hz) {
                Ok(true) => applied_hz = initial_hz,
                Ok(false) => {
                    last_randr_retry = Instant::now();
                }
                Err(e) => {
                    log_info(&format!(
                        "lunet-x11-focus: randr {initial_hz}Hz sync skipped ({e})"
                    ));
                    last_randr_retry = Instant::now();
                }
            }
        }
        let atoms = FocusAtoms {
            net_active: intern_atom(&mut stream, "_NET_ACTIVE_WINDOW").unwrap_or(0),
            net_wm_state: intern_atom(&mut stream, "_NET_WM_STATE").unwrap_or(0),
            net_wm_state_focused: intern_atom(&mut stream, "_NET_WM_STATE_FOCUSED").unwrap_or(0),
            net_supported: intern_atom(&mut stream, "_NET_SUPPORTED").unwrap_or(0),
            wm_protocols: intern_atom(&mut stream, "WM_PROTOCOLS").unwrap_or(0),
            wm_take_focus: intern_atom(&mut stream, "WM_TAKE_FOCUS").unwrap_or(0),
        };
        if atoms.net_supported != 0 {
            let supported: Vec<u32> = [
                atoms.net_active,
                atoms.net_wm_state,
                atoms.net_wm_state_focused,
            ]
            .into_iter()
            .filter(|&a| a != 0)
            .collect();
            if !supported.is_empty() {
                let _ = stream.write_all(&build_change_atom_list_prop_req(
                    root,
                    atoms.net_supported,
                    &supported,
                ));
            }
        }
        stream.write_all(&build_change_root_event_mask_req(root))?;

        let mut last_focused = 0u32;
        focus_best_toplevel(&mut stream, root, &atoms, &mut last_focused, false)?;
        let mut last_poll = Instant::now();

        while !stop.load(Ordering::Acquire) {
            let want_hz = desired_refresh_hz.load(Ordering::Acquire);
            if want_hz != applied_hz
                && (30..=240).contains(&want_hz)
                && (applied_hz != 0 || last_randr_retry.elapsed() >= Duration::from_secs(1))
            {
                match sync_randr_refresh_rate(&mut stream, root, want_hz) {
                    Ok(true) => applied_hz = want_hz,
                    Ok(false) => last_randr_retry = Instant::now(),
                    Err(e) => {
                        log_info(&format!(
                            "lunet-x11-focus: randr {want_hz}Hz sync deferred ({e})"
                        ));
                        if matches!(
                            e.kind(),
                            ErrorKind::WouldBlock
                                | ErrorKind::TimedOut
                                | ErrorKind::UnexpectedEof
                                | ErrorKind::BrokenPipe
                        ) {
                            return Err(e);
                        }
                        // Framing is intact (e.g. RandR error or unsupported); back off 1s before
                        // retrying rather than hammering Xwayland every 250ms.
                        applied_hz = 0;
                        last_randr_retry = Instant::now();
                    }
                }
            }

            let mut ev = [0u8; 32];
            match stream.read_exact(&mut ev) {
                Ok(()) => {
                    let code = ev[0] & 0x7f;
                    // Drain any coalesced events already buffered before querying tree.
                    if matches!(code, 17 | 18 | 19 | 22) {
                        focus_best_toplevel(&mut stream, root, &atoms, &mut last_focused, false)?;
                        last_poll = Instant::now();
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if last_poll.elapsed() >= Duration::from_secs(1) {
                        let drifted = match get_input_focus(&mut stream) {
                            Ok(cur) => cur == 0 || cur == 1 || cur == root,
                            Err(_) => false,
                        };
                        if last_focused == 0 || drifted {
                            focus_best_toplevel(
                                &mut stream,
                                root,
                                &atoms,
                                &mut last_focused,
                                drifted,
                            )?;
                        }
                        last_poll = Instant::now();
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
use unix_wire::focus_loop;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_x11_setup_root_window() {
        // vendor_len = 6 (padded to 8), num_formats = 2 -> screen starts at 32 + 8 + 16 = 56
        let mut body = vec![0u8; 64];
        body[16..18].copy_from_slice(&6u16.to_le_bytes());
        body[21] = 2;
        body[56..60].copy_from_slice(&0x0000_029au32.to_le_bytes());
        assert_eq!(parse_setup_root_window(&body), Some(0x0000_029a));
        assert_eq!(parse_setup_root_window(&body[..10]), None);
    }

    #[test]
    fn encodes_x11_focus_and_property_requests() {
        let intern = build_intern_atom_req("_NET_ACTIVE_WINDOW", false);
        assert_eq!(intern[0], 16);
        assert_eq!(intern.len(), 28);
        assert_eq!(u16::from_le_bytes([intern[2], intern[3]]), 7);
        assert_eq!(u16::from_le_bytes([intern[4], intern[5]]), 18);

        let mask = build_change_root_event_mask_req(0x100);
        assert_eq!(mask[0], 2);
        assert_eq!(u32::from_le_bytes(mask[8..12].try_into().unwrap()), 0x0800);
        assert_eq!(u32::from_le_bytes(mask[12..16].try_into().unwrap()), 0x0008_0000);

        let focus = build_set_input_focus_req(0x2000_0005);
        assert_eq!(focus[0], 42);
        assert_eq!(focus[1], X11_REVERT_TO_POINTER_ROOT);
        assert_eq!(u32::from_le_bytes(focus[4..8].try_into().unwrap()), 0x2000_0005);

        let prop = build_change_net_active_window_req(0x100, 345, 0x2000_0005);
        assert_eq!(prop[0], 18);
        assert_eq!(prop[16], 32);
        assert_eq!(u32::from_le_bytes(prop[24..28].try_into().unwrap()), 0x2000_0005);

        let atom_list = build_change_atom_list_prop_req(0x100, 400, &[345, 346, 347]);
        assert_eq!(atom_list[0], 18);
        assert_eq!(atom_list[1], X11_PROP_MODE_REPLACE);
        assert_eq!(u16::from_le_bytes([atom_list[2], atom_list[3]]), 9);
        assert_eq!(u32::from_le_bytes(atom_list[12..16].try_into().unwrap()), X11_XA_ATOM);
        assert_eq!(atom_list[16], 32);
        assert_eq!(u32::from_le_bytes(atom_list[20..24].try_into().unwrap()), 3);
        assert_eq!(u32::from_le_bytes(atom_list[24..28].try_into().unwrap()), 345);
        assert_eq!(u32::from_le_bytes(atom_list[28..32].try_into().unwrap()), 346);
        assert_eq!(u32::from_le_bytes(atom_list[32..36].try_into().unwrap()), 347);

        let take_focus = build_wm_take_focus_send_event_req(0x2000_0005, 501, 502);
        assert_eq!(take_focus[0], 25);
        assert_eq!(take_focus[1], 0);
        assert_eq!(u16::from_le_bytes([take_focus[2], take_focus[3]]), 11);
        assert_eq!(u32::from_le_bytes(take_focus[4..8].try_into().unwrap()), 0x2000_0005);
        assert_eq!(take_focus[12], X11_CLIENT_MESSAGE);
        assert_eq!(take_focus[13], 32);
        assert_eq!(u32::from_le_bytes(take_focus[16..20].try_into().unwrap()), 0x2000_0005);
        assert_eq!(u32::from_le_bytes(take_focus[20..24].try_into().unwrap()), 501);
        assert_eq!(u32::from_le_bytes(take_focus[24..28].try_into().unwrap()), 502);
        assert_eq!(u32::from_le_bytes(take_focus[28..32].try_into().unwrap()), 0);

        let mut focus_reply = [0u8; 32];
        focus_reply[0] = 1;
        focus_reply[8..12].copy_from_slice(&0x1000_0016u32.to_le_bytes());
        assert_eq!(parse_get_input_focus_reply(&focus_reply), 0x1000_0016);
    }

    #[test]
    fn filters_helper_and_override_redirect_windows() {
        assert!(!window_qualifies(0, 0, 1280, 800));
        assert!(!window_qualifies(2, 1, 1280, 800));
        assert!(!window_qualifies(2, 0, 1, 1));
        assert!(!window_qualifies(2, 0, 199, 800));
        assert!(!window_qualifies(2, 0, 1280, 149));
        assert!(window_qualifies(2, 0, 1280, 800));
    }

    #[test]
    fn encodes_and_parses_randr_high_refresh_packets() {
        assert_eq!(parse_panel_refresh_hz(None), 60);
        assert_eq!(parse_panel_refresh_hz(Some("60")), 60);
        assert_eq!(parse_panel_refresh_hz(Some("120")), 120);
        assert_eq!(parse_panel_refresh_hz(Some(" 185\n")), 185);
        assert_eq!(parse_panel_refresh_hz(Some("300")), 60);
        assert_eq!(parse_panel_refresh_hz(Some("15")), 60);

        assert_eq!(resolve_randr_refresh_hz(120, None), 120);
        assert_eq!(resolve_randr_refresh_hz(120, Some(60)), 60);
        assert_eq!(resolve_randr_refresh_hz(120, Some(40)), 40);
        assert_eq!(resolve_randr_refresh_hz(120, Some(185)), 120);
        assert_eq!(resolve_randr_refresh_hz(185, Some(144)), 144);
        assert_eq!(resolve_randr_refresh_hz(120, Some(15)), 30);

        let qe = build_query_extension_req("RANDR");
        assert_eq!(qe[0], 98);
        assert_eq!(qe.len(), 16);
        assert_eq!(u16::from_le_bytes([qe[2], qe[3]]), 4);
        assert_eq!(u16::from_le_bytes([qe[4], qe[5]]), 5);
        assert_eq!(&qe[8..13], b"RANDR");

        let cm = build_rr_create_mode_req(140, 0x29a, 1280, 800, 185);
        assert_eq!(cm[0], 140);
        assert_eq!(cm[1], 16);
        assert_eq!(u16::from_le_bytes([cm[12], cm[13]]), 1280);
        assert_eq!(u16::from_le_bytes([cm[14], cm[15]]), 800);
        let dot = u32::from_le_bytes(cm[16..20].try_into().unwrap());
        let ht = u16::from_le_bytes([cm[24], cm[25]]) as u32;
        let vt = u16::from_le_bytes([cm[32], cm[33]]) as u32;
        assert_eq!(dot, ht * vt * 185);
        assert_eq!(u16::from_le_bytes([cm[34], cm[35]]), 12);
        assert_eq!(&cm[40..52], b"1280x800_185");
        assert_eq!(cm.len(), 52);

        let mut current = [0u8; 32];
        current[8..12].copy_from_slice(&100u32.to_le_bytes());
        current[12..14].copy_from_slice(&(-12i16).to_le_bytes());
        current[14..16].copy_from_slice(&34i16.to_le_bytes());
        current[24..26].copy_from_slice(&2u16.to_le_bytes());
        let sc = build_rr_set_crtc_config_req(140, 33, &current, 200, 607, 34);
        assert_eq!(u32::from_le_bytes(sc[8..12].try_into().unwrap()), 100);
        assert_eq!(u32::from_le_bytes(sc[12..16].try_into().unwrap()), 200);
        assert_eq!(&sc[16..20], &[244, 255, 34, 0]);
        assert_eq!(u16::from_le_bytes([sc[24], sc[25]]), 2);
        assert_eq!(sc.len(), 32);
        assert_eq!(sc[0], 140);
        assert_eq!(sc[1], 21);
        assert_eq!(u16::from_le_bytes([sc[2], sc[3]]), 8);
        assert_eq!(u32::from_le_bytes(sc[4..8].try_into().unwrap()), 33);
        assert_eq!(u32::from_le_bytes(sc[20..24].try_into().unwrap()), 607);
        assert_eq!(u32::from_le_bytes(sc[28..32].try_into().unwrap()), 34);

        let mut res_pkt = [0u8; 32];
        res_pkt[12..16].copy_from_slice(&0x1234u32.to_le_bytes());
        res_pkt[16..18].copy_from_slice(&1u16.to_le_bytes()); // 1 crtc
        res_pkt[18..20].copy_from_slice(&1u16.to_le_bytes()); // 1 output
        res_pkt[20..22].copy_from_slice(&1u16.to_le_bytes()); // 1 mode
        let mut extra = vec![0u8; 4 + 4 + 32];
        extra[0..4].copy_from_slice(&33u32.to_le_bytes());
        extra[4..8].copy_from_slice(&34u32.to_le_bytes());
        extra[8..12].copy_from_slice(&607u32.to_le_bytes());
        extra[12..14].copy_from_slice(&1280u16.to_le_bytes());
        extra[14..16].copy_from_slice(&800u16.to_le_bytes());
        extra[16..20].copy_from_slice(&(1440u32 * 830 * 120).to_le_bytes());
        extra[24..26].copy_from_slice(&1440u16.to_le_bytes());
        extra[32..34].copy_from_slice(&830u16.to_le_bytes());
        let ScreenResources { config_ts: ts, outputs: outs, modes } = parse_rr_screen_resources(&res_pkt, &extra).expect("parse res");
        assert_eq!(ts, 0x1234);
        assert_eq!(outs, vec![34]);
        assert_eq!(modes.len(), 1);
        assert_eq!(modes[0].id, 607);
        assert_eq!(modes[0].width, 1280);
        assert_eq!(modes[0].height, 800);
        assert!((modes[0].hz - 120.0).abs() < 0.01);

        let mut oi_pkt = [0u8; 32];
        oi_pkt[26..28].copy_from_slice(&1u16.to_le_bytes()); // 1 crtc
        oi_pkt[28..30].copy_from_slice(&2u16.to_le_bytes()); // 2 modes
        let mut oi_extra = vec![0u8; 4 + 4 + 8];
        // oi_extra[0..4] = nClones (0) + nameLength (0)
        oi_extra[4..8].copy_from_slice(&33u32.to_le_bytes());
        oi_extra[8..12].copy_from_slice(&606u32.to_le_bytes());
        oi_extra[12..16].copy_from_slice(&607u32.to_le_bytes());
        assert_eq!(parse_rr_output_modes(&oi_pkt, &oi_extra), Some(vec![606, 607]));
        assert_eq!(parse_rr_output_modes(&oi_pkt, &oi_extra[..8]), None);
    }
}
