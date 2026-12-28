use crate::control::take_command_file;
use crate::paint::{opaque_pixel, sample_is_bright_opaque};
use crate::x11::{append_line, env_path, env_u64, write_identity_flag};
use crate::ximecho_feedback::{format_lines, FeedbackStats};
use std::path::PathBuf;
use std::thread;
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    BackingStore, ChangeGCAux, ConfigureWindowAux, ConnectionExt, CreateGCAux, CreateWindowAux,
    EventMask, ImageFormat, MapState, PropMode, Rectangle, StackMode, WindowClass,
};
use x11rb::protocol::Event;
use crate::x11::plain_stream::{connect_display, XConn};
use crate::transport_status::{self, TransportFailure};
use x11rb::errors::ConnectionError;
use xim::x11rb::X11rbClient;
use xim::{AttributeName, Client, ClientError, ClientHandler, InputStyle};

pub fn run_client() -> Result<(), String> {
    let session = env_u64("LUNET_XIM_SESSION", 0);
    let generation = env_u64("LUNET_XIM_GENERATION", 1);
    let ready = env_path("LUNET_XIM_CLIENT_READY", "/run/lunet/xim-client-ready");
    let cmd = env_path("LUNET_XIM_CLIENT_CMD", "/run/lunet/xim-client-cmd");
    let evidence = env_path("LUNET_XIM_EVIDENCE", "/run/lunet/xim-evidence.jsonl");
    let paint_probe = env_path("LUNET_XIM_PAINT_PROBE", "/run/lunet/xim-paint.json");
    let fixture_log = std::env::var("LUNET_XIM_FIXTURE_LOG").ok().as_deref() == Some("1");
    let quit = env_path("LUNET_X11_QUIT_PATH", "/run/lunet/x11-quit");
    let _ = std::fs::remove_file(&cmd);
    let _ = std::fs::remove_file(&ready);

    let (conn, screen_num) = connect_display()?;
    let screen = &conn.setup().roots[screen_num];
    let screen_w = u16::try_from(screen.width_in_pixels).unwrap_or(640).max(320);
    let screen_h = u16::try_from(screen.height_in_pixels).unwrap_or(360).max(200);
    let visual_id = screen.root_visual;
    let (red_mask, green_mask, blue_mask, visual_depth) = visual_masks(screen, visual_id);
    let depth = if visual_depth == 0 { 24 } else { visual_depth };
    let fill = opaque_pixel(depth, red_mask, green_mask, blue_mask, 8, 16, 40);
    let ink = opaque_pixel(depth, red_mask, green_mask, blue_mask, 255, 220, 0);
    let text = opaque_pixel(depth, red_mask, green_mask, blue_mask, 16, 16, 16);
    let window = conn.generate_id().map_err(|err| err.to_string())?;
    conn.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        window,
        screen.root,
        0,
        0,
        screen_w,
        screen_h,
        0,
        WindowClass::INPUT_OUTPUT,
        visual_id,
        &CreateWindowAux::new()
            .event_mask(EventMask::EXPOSURE | EventMask::STRUCTURE_NOTIFY)
            .background_pixel(fill)
            .border_pixel(fill)
            .colormap(screen.default_colormap)
            .override_redirect(1)
            .backing_store(BackingStore::WHEN_MAPPED),
    )
    .map_err(|err| err.to_string())?
    .check()
    .map_err(|err| format!("CreateWindow: {err}"))?;
    let attrs = conn
        .get_window_attributes(window)
        .map_err(|err| err.to_string())?
        .reply()
        .map_err(|err| format!("GetWindowAttributes: {err}"))?;
    let geom = conn
        .get_geometry(window)
        .map_err(|err| err.to_string())?
        .reply()
        .map_err(|err| format!("GetGeometry: {err}"))?;
    eprintln!(
        "lunet-xim client window id={window:#x} parent={:#x} x={} y={} w={} h={} depth={} visual={:#x} map={:?} class={:?} rgb={red_mask:#x}/{green_mask:#x}/{blue_mask:#x} fill={fill:#x} ink={ink:#x}",
        geom.root,
        geom.x,
        geom.y,
        geom.width,
        geom.height,
        geom.depth,
        attrs.visual,
        attrs.map_state,
        attrs.class
    );
    let gc = conn.generate_id().map_err(|err| err.to_string())?;
    conn.create_gc(
        gc,
        window,
        &CreateGCAux::new()
            .foreground(ink)
            .background(fill)
            .graphics_exposures(0),
    )
    .map_err(|err| err.to_string())?
    .check()
    .map_err(|err| format!("CreateGC: {err}"))?;
    let font = conn.generate_id().map_err(|err| err.to_string())?;
    match conn
        .open_font(font, b"fixed")
        .map_err(|err| err.to_string())
        .and_then(|cookie| cookie.check().map_err(|err| format!("OpenFont sequence {err}")))
    {
        Ok(()) => {
            if let Err(err) = conn
                .change_gc(gc, &ChangeGCAux::new().font(font))
                .map_err(|e| e.to_string())
                .and_then(|c| c.check().map_err(|e| e.to_string()))
            {
                eprintln!("lunet-xim client font status=error stage=ChangeGC detail={err}");
            } else {
                eprintln!("lunet-xim client font status=ok name=fixed id={font:#x}");
            }
        }
        Err(err) => eprintln!("lunet-xim client font status=error name=fixed detail={err}"),
    }
    set_wm_name(&conn, window, b"lunet ximecho ready");
    conn.map_window(window)
        .map_err(|err| err.to_string())?
        .check()
        .map_err(|err| format!("MapWindow: {err}"))?;
    let _ = conn
        .configure_window(window, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))
        .map_err(|err| err.to_string())
        .and_then(|c| c.check().map_err(|err| err.to_string()));
    conn.flush().map_err(|err| err.to_string())?;
    let saw_map = wait_map_notify(&conn, window)?;
    let mapped_attrs = conn
        .get_window_attributes(window)
        .ok()
        .and_then(|c| c.reply().ok());
    let mapped = mapped_attrs
        .as_ref()
        .map(|a| a.map_state)
        .unwrap_or(MapState::UNMAPPED);
    let over = mapped_attrs.as_ref().map(|a| a.override_redirect).unwrap_or(false);
    let tree = conn
        .query_tree(screen.root)
        .ok()
        .and_then(|c| c.reply().ok());
    let kids = tree.as_ref().map(|t| t.children.clone()).unwrap_or_default();
    let stack = kids.iter().position(|id| *id == window);
    eprintln!(
        "lunet-xim client map_state={mapped:?} map_notify={saw_map} override_redirect={over} root={:#x} stack={stack:?} children={} screen={screen_w}x{screen_h}",
        screen.root,
        kids.len()
    );

    let mut handler = EchoHandler {
        window,
        root: screen.root,
        gc,
        width: screen_w,
        height: screen_h,
        fill,
        ink,
        text,
        ic: None,
        session,
        generation,
        ready,
        evidence,
        paint_probe,
        fixture_log,
        stop: false,
        needs_paint: true,
        stats: FeedbackStats::new(),
    };
    handler.paint(&conn)?;

    let mut client = X11rbClient::init(&conn, screen_num, Some("lunet"))
        .map_err(|err| format!("xim client init: {err}"))?;

    eprintln!("lunet-xim client status=connecting im=lunet transport=read-write");
    let mut input =
        super::InputWait::new(&[cmd.parent().unwrap_or(&cmd), quit.parent().unwrap_or(&quit)]);
    loop {
        let mut busy = false;
        match take_command_file(&cmd) {
            Ok(Some(body)) => {
                busy = true;
                if let Err(err) = handler.apply_cmd(&mut client, &body) {
                    eprintln!("lunet-xim client cmd status=error detail={err}");
                }
            }
            Ok(None) => {}
            Err(err) => eprintln!("lunet-xim client cmd status=error detail={err:?}"),
        }
        if let Some(source) = transport_status::explicit_quit_source(handler.stop, quit.exists()) {
            eprintln!("lunet-xim client event=explicit-quit source={source}");
            let close_note = orderly_disconnect(&conn);
            eprintln!(
                "lunet-xim client {}",
                transport_status::explicit_quit_closed_status(source, &close_note)
            );
            return Ok(());
        }
        while let Some(event) = match conn.poll_for_event() {
            Ok(event) => event,
            Err(err) => return Err(classify_read_event(&conn, err)),
        } {
            busy = true;
            match &event {
                Event::Error(err) => {
                    eprintln!(
                        "lunet-xim client xerror error={:?} code={} major={} minor={} bad={} sequence={}",
                        err.error_kind, err.error_code, err.major_opcode, err.minor_opcode, err.bad_value, err.sequence
                    );
                }
                Event::Expose(_) | Event::MapNotify(_) => handler.needs_paint = true,
                Event::ConfigureNotify(cfg) => {
                    handler.width = cfg.width;
                    handler.height = cfg.height;
                    handler.needs_paint = true;
                }
                _ => {}
            }
            client
                .filter_event(&event, &mut handler)
                .map_err(|err| client_io_status("filter", err))?;
        }
        if handler.needs_paint {
            busy = true;
            handler.paint(&conn).map_err(|err| client_io_status("paint", err))?;
            handler.needs_paint = false;
        }
        conn.flush().map_err(|err| client_io_status("flush", err))?;
        if !busy {
            input
                .wait(conn.stream())
                .map_err(|err| client_io_status("poll", err))?;
        }
    }
}

fn client_io_status(stage: &str, err: impl ToString) -> String {
    transport_status::format_simple_failure(stage, &err.to_string())
}

fn orderly_disconnect(conn: &XConn) -> String {
    let fd_note = conn.stream().fd_note();
    match conn.flush() {
        Ok(()) => format!("close=flush-ok transport=x11-flush-then-close {fd_note}"),
        Err(err) => format!("close=flush-err detail={err} transport=x11-flush-then-close {fd_note}"),
    }
}

fn classify_read_event(conn: &XConn, err: ConnectionError) -> String {
    transport_status::format_transport_failure(&connection_failure(
        "read-event",
        "read",
        conn.stream().fd_note(),
        &err,
    ))
}

fn connection_failure(
    stage: &str,
    syscall: &str,
    fd_note: String,
    err: &ConnectionError,
) -> TransportFailure {
    let variant = match err {
        ConnectionError::UnknownError => "UnknownError",
        ConnectionError::UnsupportedExtension => "UnsupportedExtension",
        ConnectionError::MaximumRequestLengthExceeded => "MaximumRequestLengthExceeded",
        ConnectionError::FdPassingFailed => "FdPassingFailed",
        ConnectionError::ParseError(_) => "ParseError",
        ConnectionError::InsufficientMemory => "InsufficientMemory",
        ConnectionError::IoError(_) => "IoError",
        _ => "Other",
    };
    let (raw_os, kind, source_chain) = match err {
        ConnectionError::IoError(io) => (
            io.raw_os_error(),
            Some(io.kind()),
            format!(
                "ConnectionError::IoError -> std::io::Error kind={:?} raw_os={:?}",
                io.kind(),
                io.raw_os_error()
            ),
        ),
        ConnectionError::ParseError(parse) => (None, None, parse.to_string()),
        _ => (None, None, "none".into()),
    };
    TransportFailure {
        stage: stage.into(),
        variant: variant.into(),
        display: err.to_string(),
        debug: format!("{err:?}"),
        source_chain,
        raw_os,
        kind,
        syscall: syscall.into(),
        fd_note,
    }
}

struct EchoHandler {
    window: u32,
    root: u32,
    gc: u32,
    width: u16,
    height: u16,
    fill: u32,
    ink: u32,
    text: u32,
    ic: Option<(u16, u16)>,
    session: u64,
    generation: u64,
    ready: PathBuf,
    evidence: PathBuf,
    paint_probe: PathBuf,
    fixture_log: bool,
    stop: bool,
    needs_paint: bool,
    stats: FeedbackStats,
}

impl EchoHandler {
    fn paint(&self, conn: &XConn) -> Result<(), String> {
        if self.width == 0 || self.height == 0 {
            return Ok(());
        }
        let banner_x: i16 = 16;
        let banner_y: i16 = 56;
        let banner_w = self.width.saturating_sub(32).max(80);
        let banner_h: u16 = 72;
        checked(conn.change_gc(self.gc, &ChangeGCAux::new().foreground(self.fill)))?;
        checked(conn.poly_fill_rectangle(
            self.window,
            self.gc,
            &[Rectangle {
                x: 0,
                y: 0,
                width: self.width,
                height: self.height,
            }],
        ))?;
        checked(conn.change_gc(self.gc, &ChangeGCAux::new().foreground(self.ink)))?;
        checked(conn.poly_fill_rectangle(
            self.window,
            self.gc,
            &[Rectangle {
                x: banner_x,
                y: banner_y,
                width: banner_w,
                height: banner_h,
            }],
        ))?;
        checked(conn.change_gc(self.gc, &ChangeGCAux::new().foreground(self.text)))?;
        let mut y = banner_y.saturating_add(28);
        for line in format_lines(&self.stats) {
            for chunk in wrap_ascii(&line, 72) {
                match conn.image_text8(self.window, self.gc, banner_x.saturating_add(12), y, chunk.as_bytes()) {
                    Ok(cookie) => {
                        if let Err(err) = cookie.check() {
                            eprintln!("lunet-xim client draw status=error op=ImageText8 sequence={err}");
                        }
                    }
                    Err(err) => eprintln!("lunet-xim client draw status=error op=ImageText8 send={err}"),
                }
                y = y.saturating_add(22);
                if y as u16 + 16 > self.height {
                    break;
                }
            }
        }
        conn.flush().map_err(|err| err.to_string())?;
        self.probe_get_image(conn, banner_x, banner_y, banner_w.min(16), banner_h.min(8))?;
        Ok(())
    }

    fn probe_get_image(
        &self,
        conn: &XConn,
        x: i16,
        y: i16,
        w: u16,
        h: u16,
    ) -> Result<(), String> {
        let win = sample_drawable(conn, self.window, x, y, w, h);
        let (rx, ry) = match conn
            .translate_coordinates(self.window, self.root, x, y)
            .ok()
            .and_then(|c| c.reply().ok())
        {
            Some(tr) => (tr.dst_x, tr.dst_y),
            None => (x, y),
        };
        let root = sample_drawable(conn, self.root, rx, ry, w, h);
        let same = match (&win, &root) {
            (Ok(a), Ok(b)) => a.hex == b.hex,
            _ => false,
        };
        let win_s = win.as_ref().ok();
        let root_s = root.as_ref().ok();
        let body = format!(
            "window={} root={} geom={}x{} fill={} ink={} commits={} wx={} wy={} rx={} ry={} win_sample={} win_bright={} win_a0={} root_sample={} root_bright={} root_a0={} same={} win_err={} root_err={}",
            self.window,
            self.root,
            self.width,
            self.height,
            self.fill,
            self.ink,
            self.stats.commits,
            x,
            y,
            rx,
            ry,
            win_s.map(|s| s.hex.as_str()).unwrap_or(""),
            win_s.map(|s| s.bright).unwrap_or(false),
            win_s.map(|s| s.a0).unwrap_or(0),
            root_s.map(|s| s.hex.as_str()).unwrap_or(""),
            root_s.map(|s| s.bright).unwrap_or(false),
            root_s.map(|s| s.a0).unwrap_or(0),
            same,
            win.as_ref().err().map(|e| e.as_str()).unwrap_or(""),
            root.as_ref().err().map(|e| e.as_str()).unwrap_or(""),
        );
        let _ = std::fs::write(&self.paint_probe, &body);
        if self.fixture_log {
            eprintln!("lunet-xim client getimage {body}");
        }
        Ok(())
    }

    fn apply_cmd<C: Client>(&mut self, client: &mut C, cmd: &str) -> Result<(), String> {
        match cmd {
            "unset" => {
                if let Some((im, ic)) = self.ic {
                    client.unset_focus(im, ic).map_err(|err| err.to_string())?;
                    eprintln!("lunet-xim client event=unset-ic-focus im={im} ic={ic}");
                }
            }
            "set" => {
                if let Some((im, ic)) = self.ic {
                    client.set_focus(im, ic).map_err(|err| err.to_string())?;
                    eprintln!("lunet-xim client event=set-ic-focus im={im} ic={ic}");
                }
            }
            "quit" => self.stop = true,
            _ => eprintln!("lunet-xim client cmd status=ignored"),
        }
        Ok(())
    }
}

fn checked(
    result: Result<x11rb::cookie::VoidCookie<'_, x11rb::rust_connection::RustConnection<crate::x11::plain_stream::PlainIoStream>>, x11rb::errors::ConnectionError>,
) -> Result<(), String> {
    result
        .map_err(|err| err.to_string())?
        .check()
        .map_err(|err| format!("X11 request sequence {err}"))
}

fn visual_masks(screen: &x11rb::protocol::xproto::Screen, visual_id: u32) -> (u32, u32, u32, u8) {
    for depth in &screen.allowed_depths {
        for vis in &depth.visuals {
            if vis.visual_id == visual_id {
                return (vis.red_mask, vis.green_mask, vis.blue_mask, depth.depth);
            }
        }
    }
    (0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 24)
}

struct ImageSample {
    hex: String,
    bright: bool,
    a0: u8,
}

fn sample_drawable(
    conn: &XConn,
    drawable: u32,
    x: i16,
    y: i16,
    w: u16,
    h: u16,
) -> Result<ImageSample, String> {
    let img = conn
        .get_image(ImageFormat::Z_PIXMAP, drawable, x, y, w, h, u32::MAX)
        .map_err(|err| err.to_string())?
        .reply()
        .map_err(|err| format!("GetImage sequence {err}"))?;
    let hex: String = img.data.iter().take(16).map(|b| format!("{b:02x}")).collect();
    let bright = img.data.chunks(4).any(sample_is_bright_opaque);
    let a0 = img
        .data
        .chunks(4)
        .next()
        .map(|px| px.get(3).copied().unwrap_or(0))
        .unwrap_or(0);
    Ok(ImageSample { hex, bright, a0 })
}

fn wait_map_notify(conn: &XConn, window: u32) -> Result<bool, String> {
    for _ in 0..50 {
        while let Some(event) = conn.poll_for_event().map_err(|err| err.to_string())? {
            if let Event::MapNotify(map) = event {
                if map.window == window {
                    return Ok(true);
                }
            }
        }
        conn.flush().map_err(|err| err.to_string())?;
        thread::sleep(Duration::from_millis(10));
    }
    Ok(false)
}

fn wrap_ascii(line: &str, width: usize) -> Vec<&str> {
    if line.len() <= width {
        return vec![line];
    }
    line.as_bytes()
        .chunks(width)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or(""))
        .filter(|s| !s.is_empty())
        .collect()
}

fn set_wm_name(conn: &XConn, window: u32, name: &[u8]) {
    let _ = conn.change_property(
        PropMode::REPLACE,
        window,
        x11rb::protocol::xproto::AtomEnum::WM_NAME,
        x11rb::protocol::xproto::AtomEnum::STRING,
        8,
        name.len() as u32,
        name,
    );
}

impl ClientHandler<X11rbClient<&XConn>> for EchoHandler {
    fn handle_connect(
        &mut self,
        client: &mut X11rbClient<&XConn>,
    ) -> Result<(), ClientError> {
        eprintln!("lunet-xim client event=connect");
        client.open("C")
    }

    fn handle_open(
        &mut self,
        client: &mut X11rbClient<&XConn>,
        input_method_id: u16,
    ) -> Result<(), ClientError> {
        eprintln!("lunet-xim client event=open im={input_method_id}");
        let attrs = client
            .build_ic_attributes()
            .push(
                AttributeName::InputStyle,
                InputStyle::PREEDIT_NOTHING | InputStyle::STATUS_NOTHING,
            )
            .push(AttributeName::ClientWindow, self.window)
            .push(AttributeName::FocusWindow, self.window)
            .build();
        client.create_ic(input_method_id, attrs)
    }

    fn handle_create_ic(
        &mut self,
        client: &mut X11rbClient<&XConn>,
        input_method_id: u16,
        input_context_id: u16,
    ) -> Result<(), ClientError> {
        client.set_focus(input_method_id, input_context_id)?;
        self.ic.replace((input_method_id, input_context_id));
        if let Err(err) = write_identity_flag(&self.ready, self.session, self.generation) {
            eprintln!("lunet-xim client {err}");
        }
        eprintln!(
            "lunet-xim client event=create-ic-focus im={input_method_id} ic={input_context_id}"
        );
        self.needs_paint = true;
        Ok(())
    }

    fn handle_commit(
        &mut self,
        _client: &mut X11rbClient<&XConn>,
        input_method_id: u16,
        input_context_id: u16,
        text: &str,
    ) -> Result<(), ClientError> {
        self.stats.on_commit(text);
        self.needs_paint = true;
        eprintln!(
            "lunet-xim client commit im={input_method_id} ic={input_context_id} utf8_len={} scalars={}",
            text.len(),
            text.chars().count()
        );
        if self.fixture_log {
            let points: Vec<String> = text.chars().map(|ch| format!("U+{:04X}", ch as u32)).collect();
            append_line(
                &self.evidence,
                &format!(
                    "{{\"source\":\"XIM_COMMIT\",\"im\":{input_method_id},\"ic\":{input_context_id},\"utf8_len\":{},\"scalars\":{},\"codepoints\":[{}],\"utf8\":{}}}",
                    text.len(),
                    text.chars().count(),
                    points
                        .iter()
                        .map(|p| format!("\"{p}\""))
                        .collect::<Vec<_>>()
                        .join(","),
                    serde_json_escape(text)
                ),
            );
        }
        Ok(())
    }
}

fn serde_json_escape(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if u32::from(c) >= 32 => out.push(c),
            c => out.push_str(&format!("\\u{:04x}", u32::from(c))),
        }
    }
    out.push('"');
    out
}
