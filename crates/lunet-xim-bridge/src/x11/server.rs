use crate::control::{
    take_request_file, write_reply_file, ControlOp, ControlReply, ControlRequest, ControlStatus,
};
use crate::control::{format_closed, format_focus_json, format_focus_line, FocusHostEvent};
use crate::x11::{append_line, env_path, env_u64, write_identity_flag};
use std::path::PathBuf;
use x11rb::connection::Connection;
use x11rb::rust_connection::RustConnection;
use xim::x11rb::{HasConnection, X11rbServer};
use xim::{InputContext, InputStyle, Server, ServerError, ServerHandler, UserInputContext, XimConnections};

pub fn run_server() -> Result<(), String> {
    let runtime = env_path("LUNET_XIM_RUNTIME", "/run/lunet");
    let session = env_u64("LUNET_XIM_SESSION", 0);
    let generation = env_u64("LUNET_XIM_GENERATION", 1);
    let ready = env_path("LUNET_XIM_READY", "/run/lunet/xim-ready");
    let closed = env_path("LUNET_XIM_CLOSED", "/run/lunet/xim-closed");
    let focus_log = env_path("LUNET_XIM_FOCUS_LOG", "/run/lunet/xim-focus.jsonl");
    std::fs::create_dir_all(&runtime).map_err(|err| err.to_string())?;
    let _ = std::fs::remove_file(runtime.join(crate::INBOX_NAME));
    let _ = std::fs::remove_file(runtime.join(crate::OUTBOX_NAME));
    let _ = std::fs::remove_file(&closed);

    let (conn, screen_num) = RustConnection::connect(None).map_err(|err| err.to_string())?;
    let mut server = X11rbServer::init(conn, screen_num, "lunet", xim::ALL_LOCALES)
        .map_err(|err| format!("xim server init: {err}"))?;
    let mut connections = XimConnections::default();
    let mut handler = BridgeHandler {
        session,
        generation,
        runtime: runtime.clone(),
        focus_log,
        focused: None,
        focus_seq: 0,
        stop: false,
    };
    let mut input = super::InputWait::new(&[&runtime]);
    write_identity_flag(&ready, session, generation)?;
    eprintln!(
        "lunet-xim server ready session={session} generation={generation} status=listening"
    );

    while !handler.stop {
        let mut busy = false;
        while let Some(event) = server
            .conn()
            .poll_for_event()
            .map_err(|err| err.to_string())?
        {
            busy = true;
            server
                .filter_event(&event, &mut connections, &mut handler)
                .map_err(|err| format!("xim filter: {err}"))?;
        }
        match take_request_file(&runtime) {
            Ok(Some(request)) => {
                busy = true;
                if let Err(err) = handle_control(&mut server, &mut handler, request) {
                    eprintln!("lunet-xim server control status=io detail={err}");
                }
            }
            Ok(None) => {}
            Err(err) => eprintln!("lunet-xim server inbox status=error detail={err:?}"),
        }
        server.conn().flush().map_err(|err| err.to_string())?;
        // A reply or a flush may have queued more events inside x11rb.
        if !busy {
            input
                .wait(server.conn().stream())
                .map_err(|err| err.to_string())?;
        }
    }

    // The host reads the shutdown reply after this loop. It owns mailbox
    // cleanup, even when the guest exits before the host is scheduled.
    if crate::file_identity_matches(&ready, session, generation) {
        let _ = std::fs::remove_file(&ready);
        crate::control::atomic_write(
            closed,
            format_closed("guest-server", session, generation).as_bytes(),
        )
        .map_err(|err| format!("xim close: {err:?}"))?;
    }
    eprintln!("lunet-xim server status=closed leftover_focus=false writer=guest-server");
    Ok(())
}

fn handle_control(
    server: &mut X11rbServer<RustConnection>,
    handler: &mut BridgeHandler,
    request: ControlRequest,
) -> Result<(), String> {
    eprintln!(
        "lunet-xim server control op={:?} session={} generation={} utf8_len={} scalars={}",
        request.op,
        request.session,
        request.generation,
        request.text.len(),
        request.text.chars().count()
    );
    if request.session != handler.session {
        return write_reply_file(&handler.runtime, &ControlReply::reject(ControlStatus::SessionMismatch))
            .map_err(|err| format!("{err:?}"));
    }
    if request.generation != handler.generation {
        return write_reply_file(
            &handler.runtime,
            &ControlReply::reject(ControlStatus::GenerationMismatch),
        )
        .map_err(|err| format!("{err:?}"));
    }
    match request.op {
        ControlOp::Query => {
            let (im, ic) = handler.focused_ids();
            let status = if handler.focused.is_some() {
                ControlStatus::Ok
            } else {
                ControlStatus::NoFocusedIc
            };
            write_reply_file(
                &handler.runtime,
                &ControlReply {
                    status,
                    im,
                    ic,
                    utf8_len: 0,
                    scalars: 0,
                },
            )
            .map_err(|err| format!("{err:?}"))
        }
        ControlOp::Shutdown => {
            handler.stop = true;
            handler.focused = None;
            write_reply_file(&handler.runtime, &ControlReply::ok(0, 0, 0, 0))
                .map_err(|err| format!("{err:?}"))
        }
        ControlOp::Commit => {
            let Some(ic) = handler.focused.as_ref() else {
                return write_reply_file(
                    &handler.runtime,
                    &ControlReply::reject(ControlStatus::NoFocusedIc),
                )
                .map_err(|err| format!("{err:?}"));
            };
            server
                .commit(ic, &request.text)
                .map_err(|err| format!("xim commit: {err}"))?;
            let (im_id, ic_id) = handler.focused_ids();
            eprintln!(
                "lunet-xim commit im={} ic={} utf8_len={} scalars={}",
                im_id,
                ic_id,
                request.text.len(),
                request.text.chars().count()
            );
            write_reply_file(
                &handler.runtime,
                &ControlReply::ok(
                    im_id,
                    ic_id,
                    request.text.len() as u32,
                    request.text.chars().count() as u32,
                ),
            )
            .map_err(|err| format!("{err:?}"))
        }
    }
}

struct BridgeHandler {
    session: u64,
    generation: u64,
    runtime: PathBuf,
    focus_log: PathBuf,
    focused: Option<InputContext>,
    focus_seq: u64,
    stop: bool,
}

impl BridgeHandler {
    fn focused_ids(&self) -> (u16, u16) {
        match &self.focused {
            Some(ic) => (ic.input_method_id().get(), ic.input_context_id().get()),
            None => (0, 0),
        }
    }

    fn emit_focus(&mut self, event: &str, ic: &InputContext) {
        let im = ic.input_method_id().get();
        let ic_id = ic.input_context_id().get();
        self.focus_seq = self.focus_seq.saturating_add(1);
        let host = FocusHostEvent {
            session: self.session,
            generation: self.generation,
            seq: self.focus_seq,
            event: event.to_string(),
            im,
            ic: ic_id,
        };
        append_line(&self.focus_log, &format_focus_json(&host));
        let event_path = self.runtime.join("xim-focus-event");
        let _ = std::fs::write(&event_path, format!("{}
", format_focus_line(&host)));
        eprintln!(
            "lunet-xim focus event={event} im={im} ic={ic_id} session={} generation={} seq={}",
            self.session, self.generation, self.focus_seq
        );
    }
}

impl ServerHandler<X11rbServer<RustConnection>> for BridgeHandler {
    type InputStyleArray = [InputStyle; 1];
    type InputContextData = ();

    fn new_ic_data(
        &mut self,
        _server: &mut X11rbServer<RustConnection>,
        _input_style: InputStyle,
    ) -> Result<Self::InputContextData, ServerError> {
        Ok(())
    }

    fn input_styles(&self) -> Self::InputStyleArray {
        [InputStyle::PREEDIT_NOTHING | InputStyle::STATUS_NOTHING]
    }

    fn filter_events(&self) -> u32 {
        0
    }

    fn handle_connect(
        &mut self,
        _server: &mut X11rbServer<RustConnection>,
    ) -> Result<(), ServerError> {
        eprintln!("lunet-xim server event=connect");
        Ok(())
    }

    fn handle_create_ic(
        &mut self,
        _server: &mut X11rbServer<RustConnection>,
        user_ic: &mut UserInputContext<Self::InputContextData>,
    ) -> Result<(), ServerError> {
        eprintln!(
            "lunet-xim server event=create-ic im={} ic={}",
            user_ic.ic.input_method_id().get(),
            user_ic.ic.input_context_id().get()
        );
        Ok(())
    }

    fn handle_destroy_ic(
        &mut self,
        _server: &mut X11rbServer<RustConnection>,
        user_ic: UserInputContext<Self::InputContextData>,
    ) -> Result<(), ServerError> {
        if self
            .focused
            .as_ref()
            .is_some_and(|ic| ic.input_context_id() == user_ic.ic.input_context_id())
        {
            self.focused = None;
        }
        eprintln!(
            "lunet-xim server event=destroy-ic im={} ic={}",
            user_ic.ic.input_method_id().get(),
            user_ic.ic.input_context_id().get()
        );
        Ok(())
    }

    fn handle_reset_ic(
        &mut self,
        _server: &mut X11rbServer<RustConnection>,
        _user_ic: &mut UserInputContext<Self::InputContextData>,
    ) -> Result<String, ServerError> {
        Ok(String::new())
    }

    fn handle_set_focus(
        &mut self,
        _server: &mut X11rbServer<RustConnection>,
        user_ic: &mut UserInputContext<Self::InputContextData>,
    ) -> Result<(), ServerError> {
        self.emit_focus("focused", &user_ic.ic);
        self.focused = Some(InputContext::new(
            user_ic.ic.client_win(),
            user_ic.ic.input_method_id(),
            user_ic.ic.input_context_id(),
            user_ic.ic.locale().to_string(),
        ));
        Ok(())
    }

    fn handle_unset_focus(
        &mut self,
        _server: &mut X11rbServer<RustConnection>,
        user_ic: &mut UserInputContext<Self::InputContextData>,
    ) -> Result<(), ServerError> {
        self.emit_focus("unfocused", &user_ic.ic);
        if self
            .focused
            .as_ref()
            .is_some_and(|ic| ic.input_context_id() == user_ic.ic.input_context_id())
        {
            self.focused = None;
        }
        Ok(())
    }

    fn handle_set_ic_values(
        &mut self,
        _server: &mut X11rbServer<RustConnection>,
        _user_ic: &mut UserInputContext<Self::InputContextData>,
    ) -> Result<(), ServerError> {
        Ok(())
    }

    fn handle_forward_event(
        &mut self,
        _server: &mut X11rbServer<RustConnection>,
        _user_ic: &mut UserInputContext<Self::InputContextData>,
        _xev: &<X11rbServer<RustConnection> as xim::ServerCore>::XEvent,
    ) -> Result<bool, ServerError> {
        Ok(false)
    }
}
