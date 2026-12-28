//! Kept as the fallback when WebView2 is not installed: the host window (`lunet-host-ui`)
//! cannot open, but the operator can still view and change settings from the tray.
//! The background host's settings window, opened from the tray menu (「打开设置…」). It is a
//! view over the same `TrayHost` as the tray: status, the waiting pairing request, pairing
//! information, trusted receivers and the options the host started with. Every button reuses
//! an existing path: the tray's full-code review dialog, pairing QR window, copy, folder and
//! stop commands, and `HostState::revoke` for a trusted receiver.
//!
//! It runs on the tray thread and is owned by the hidden tray window, so it closes with the
//! host. Closing it only destroys this window; the host and its icon keep running.

use std::{cell::RefCell, ffi::c_void};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{
            COLOR_BTNFACE, CreateFontIndirectW, DEFAULT_GUI_FONT, DeleteObject, GetStockObject,
            HBRUSH, HFONT,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::EnableWindow,
            WindowsAndMessaging::{
                AdjustWindowRectEx, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow,
                HMENU, IDC_ARROW, IDCANCEL, IDOK, IsDialogMessageW, IsIconic, KillTimer,
                LB_ADDSTRING, LB_ERR, LB_GETCURSEL, LB_RESETCONTENT, LB_SETCURSEL, LoadCursorW,
                MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK,
                MB_OKCANCEL, MSG, NONCLIENTMETRICSW, RegisterClassW, SPI_GETNONCLIENTMETRICS,
                SW_RESTORE, SW_SHOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageW,
                SetForegroundWindow, SetTimer, SetWindowTextW, ShowWindow, SystemParametersInfoW,
                WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_SETFONT,
                WM_TIMER, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_APPWINDOW,
                WS_EX_CLIENTEDGE, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP,
                WS_VISIBLE, WS_VSCROLL,
            },
        },
    },
    core::{PCWSTR, w},
};

use super::{autostart, tray};
use crate::{
    settings_model::{self, Autostart, SettingsView, WINDOW_TITLE},
    tray_model::Command,
};

const REFRESH_TIMER: usize = 1;
const REFRESH_MS: u32 = 1000;
const CLIENT: (i32, i32) = (520, 666);

// Win32 control styles (WinUser.h), as plain bits.
const SS_NOPREFIX: u32 = 0x80;
const ES_MULTILINE: u32 = 0x4;
const ES_AUTOVSCROLL: u32 = 0x40;
const ES_READONLY: u32 = 0x800;
const LBS_NOINTEGRALHEIGHT: u32 = 0x100;
const BN_CLICKED: usize = 0;

const ID_STATUS: i32 = 100;
const ID_REQUEST: i32 = 101;
const ID_REVIEW: i32 = 102;
const ID_PAIRING: i32 = 103;
const ID_SHOW_QR: i32 = 104;
const ID_COPY: i32 = 105;
const ID_DEVICES: i32 = 106;
const ID_DEVICES_NOTE: i32 = 107;
const ID_REVOKE: i32 = 108;
const ID_START: i32 = 109;
const ID_FOLDER: i32 = 110;
const ID_STOP: i32 = 111;
/// Esc and the close button both send `IDCANCEL`.
const ID_CLOSE: i32 = IDCANCEL.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Heading,
    Text,
    Field,
    List,
    Button,
}

struct Control {
    id: i32,
    kind: Kind,
    text: &'static str,
    rect: (i32, i32, i32, i32),
}

const fn control(id: i32, kind: Kind, text: &'static str, rect: (i32, i32, i32, i32)) -> Control {
    Control {
        id,
        kind,
        text,
        rect,
    }
}

/// Fixed layout in client pixels (left, top, width, height).
const LAYOUT: &[Control] = &[
    control(0, Kind::Heading, "状态", (16, 14, 488, 20)),
    control(ID_STATUS, Kind::Text, "", (16, 38, 488, 20)),
    control(ID_REQUEST, Kind::Text, "", (16, 60, 488, 36)),
    control(ID_REVIEW, Kind::Button, "核对配对请求…", (16, 100, 180, 28)),
    control(0, Kind::Heading, "配对信息", (16, 142, 488, 20)),
    control(ID_PAIRING, Kind::Field, "", (16, 166, 488, 44)),
    control(
        ID_SHOW_QR,
        Kind::Button,
        "显示配对二维码…",
        (16, 218, 150, 28),
    ),
    control(ID_COPY, Kind::Button, "复制配对串", (174, 218, 120, 28)),
    control(0, Kind::Heading, "已配对设备", (16, 260, 488, 20)),
    control(ID_DEVICES, Kind::List, "", (16, 284, 488, 92)),
    control(ID_DEVICES_NOTE, Kind::Text, "", (16, 386, 340, 36)),
    control(
        ID_REVOKE,
        Kind::Button,
        "撤销所选设备…",
        (368, 384, 136, 28),
    ),
    control(0, Kind::Heading, "启动参数（只读）", (16, 428, 488, 20)),
    control(ID_START, Kind::Text, "", (16, 452, 488, 160)),
    control(
        ID_FOLDER,
        Kind::Button,
        "打开主机文件夹（日志）",
        (16, 622, 190, 28),
    ),
    control(ID_STOP, Kind::Button, "停止主机…", (214, 622, 110, 28)),
    control(ID_CLOSE, Kind::Button, "关闭", (424, 622, 80, 28)),
];

struct SettingsWindow {
    window: HWND,
    controls: Vec<(i32, HWND)>,
    /// Fonts this window created and must delete; empty when it fell back to the stock font.
    fonts: Vec<HFONT>,
    shown: Option<SettingsView>,
}

impl SettingsWindow {
    fn control(&self, id: i32) -> Option<HWND> {
        self.controls
            .iter()
            .find(|(control, _)| *control == id)
            .map(|(_, window)| *window)
    }
}

thread_local! {
    static SETTINGS: RefCell<Option<SettingsWindow>> = const { RefCell::new(None) };
}

fn settings_window() -> Option<HWND> {
    SETTINGS.with(|settings| {
        settings
            .try_borrow()
            .ok()
            .and_then(|settings| settings.as_ref().map(|settings| settings.window))
    })
}

/// Opens the window, or brings the open one to the front.
pub fn open() {
    if let Some(window) = settings_window() {
        unsafe {
            if IsIconic(window).as_bool() {
                let _ = ShowWindow(window, SW_RESTORE);
            }
            let _ = SetForegroundWindow(window);
        }
        return;
    }
    let Some((_, owner)) = tray::tray_host() else {
        return;
    };
    if let Err(error) = create(owner) {
        tray::message_box(
            owner,
            &format!("无法打开设置窗口：{error}"),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// Keyboard navigation (Tab, Enter, Esc) for the settings window; called by the tray's loop.
pub fn dialog_message(message: &MSG) -> bool {
    match settings_window() {
        Some(window) => unsafe { IsDialogMessageW(window, message) }.as_bool(),
        None => false,
    }
}

fn message_fonts() -> Vec<HFONT> {
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    unsafe {
        if SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            metrics.cbSize,
            Some((&mut metrics as *mut NONCLIENTMETRICSW).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_err()
        {
            return Vec::new();
        }
        let normal = CreateFontIndirectW(&metrics.lfMessageFont);
        let mut heading = metrics.lfMessageFont;
        heading.lfWeight = 600;
        let bold = CreateFontIndirectW(&heading);
        if normal.is_invalid() || bold.is_invalid() {
            for font in [normal, bold] {
                if !font.is_invalid() {
                    let _ = DeleteObject(font.into());
                }
            }
            return Vec::new();
        }
        vec![normal, bold]
    }
}

fn create(owner: HWND) -> Result<(), String> {
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let extended = WS_EX_APPWINDOW;
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|error| error.to_string())?;
        let class = w!("LunetHostSettings");
        let class_info = WNDCLASSW {
            lpfnWndProc: Some(settings_proc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 as usize + 1) as *mut c_void),
            lpszClassName: class,
            ..Default::default()
        };
        // Registering twice in one process fails harmlessly; window creation reports real errors.
        RegisterClassW(&class_info);
        let mut frame = RECT {
            left: 0,
            top: 0,
            right: CLIENT.0,
            bottom: CLIENT.1,
        };
        let _ = AdjustWindowRectEx(&mut frame, style, false, extended);
        let title: Vec<u16> = tray::wide(WINDOW_TITLE);
        let window = CreateWindowExW(
            extended,
            class,
            PCWSTR(title.as_ptr()),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            frame.right - frame.left,
            frame.bottom - frame.top,
            Some(owner),
            None,
            Some(instance.into()),
            None,
        )
        .map_err(|error| error.to_string())?;
        let fonts = message_fonts();
        let stock = HFONT(GetStockObject(DEFAULT_GUI_FONT).0);
        let (normal, bold) = match fonts.as_slice() {
            [normal, bold] => (*normal, *bold),
            _ => (stock, stock),
        };
        let mut controls = Vec::new();
        for item in LAYOUT {
            let (class, bits, extended) = match item.kind {
                Kind::Heading | Kind::Text => (w!("STATIC"), SS_NOPREFIX, WINDOW_EX_STYLE(0)),
                Kind::Field => (
                    w!("EDIT"),
                    ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY | WS_TABSTOP.0,
                    WS_EX_CLIENTEDGE,
                ),
                Kind::List => (
                    w!("LISTBOX"),
                    LBS_NOINTEGRALHEIGHT | WS_BORDER.0 | WS_VSCROLL.0 | WS_TABSTOP.0,
                    WINDOW_EX_STYLE(0),
                ),
                Kind::Button => (w!("BUTTON"), WS_TABSTOP.0, WINDOW_EX_STYLE(0)),
            };
            let text = tray::wide(item.text);
            let (left, top, width, height) = item.rect;
            let child = match CreateWindowExW(
                extended,
                class,
                PCWSTR(text.as_ptr()),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(bits),
                left,
                top,
                width,
                height,
                Some(window),
                Some(HMENU(item.id as isize as *mut c_void)),
                Some(instance.into()),
                None,
            ) {
                Ok(child) => child,
                Err(error) => {
                    let _ = DestroyWindow(window);
                    for font in fonts {
                        let _ = DeleteObject(font.into());
                    }
                    return Err(error.to_string());
                }
            };
            let font = if item.kind == Kind::Heading {
                bold
            } else {
                normal
            };
            SendMessageW(
                child,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
            if item.id != 0 {
                controls.push((item.id, child));
            }
        }
        SETTINGS.with(|settings| {
            *settings.borrow_mut() = Some(SettingsWindow {
                window,
                controls,
                fonts,
                shown: None,
            })
        });
        refresh();
        SetTimer(Some(window), REFRESH_TIMER, REFRESH_MS, None);
        let _ = ShowWindow(window, SW_SHOW);
        let _ = SetForegroundWindow(window);
    }
    Ok(())
}

fn set_text(control: Option<HWND>, text: &str) {
    if let Some(control) = control {
        let text = tray::wide(text);
        let _ = unsafe { SetWindowTextW(control, PCWSTR(text.as_ptr())) };
    }
}

fn enable(control: Option<HWND>, enabled: bool) {
    if let Some(control) = control {
        let _ = unsafe { EnableWindow(control, enabled) };
    }
}

fn texts(view: &SettingsView) -> [(i32, &str); 5] {
    [
        (ID_STATUS, &view.status),
        (ID_REQUEST, &view.request),
        (ID_PAIRING, &view.pairing),
        (ID_DEVICES_NOTE, &view.devices_note),
        (ID_START, &view.start_settings),
    ]
}

/// Re-reads the host and updates only what changed, so the list keeps its selection.
fn refresh() {
    let Some((host, _)) = tray::tray_host() else {
        return;
    };
    let view = settings_model::view(
        &host.snapshot(),
        host.devices(),
        host.start_settings().as_ref(),
        &Autostart::from_value(autostart::RUN_VALUE.read()),
    );
    SETTINGS.with(|settings| {
        let Ok(mut settings) = settings.try_borrow_mut() else {
            return;
        };
        let Some(settings) = settings.as_mut() else {
            return;
        };
        if settings.shown.as_ref() == Some(&view) {
            return;
        }
        let old = settings.shown.take();
        let old_texts = old.as_ref().map(texts);
        for (index, (id, text)) in texts(&view).into_iter().enumerate() {
            if old_texts.is_none_or(|old| old[index].1 != text) {
                set_text(settings.control(id), text);
            }
        }
        if old.as_ref().is_none_or(|old| old.devices != view.devices)
            && let Some(list) = settings.control(ID_DEVICES)
        {
            unsafe {
                let selected = SendMessageW(list, LB_GETCURSEL, None, None).0;
                let selected = old.as_ref().and_then(|old| {
                    usize::try_from(selected)
                        .ok()
                        .and_then(|index| old.devices.get(index))
                });
                SendMessageW(list, LB_RESETCONTENT, None, None);
                for label in &view.device_labels {
                    let label = tray::wide(label);
                    SendMessageW(
                        list,
                        LB_ADDSTRING,
                        None,
                        Some(LPARAM(label.as_ptr() as isize)),
                    );
                }
                if let Some(index) = selected.and_then(|selected| {
                    view.devices
                        .iter()
                        .position(|device| device.fingerprint == selected.fingerprint)
                }) {
                    SendMessageW(list, LB_SETCURSEL, Some(WPARAM(index)), None);
                }
            }
        }
        enable(settings.control(ID_REVIEW), view.review.is_some());
        enable(settings.control(ID_SHOW_QR), view.pairing_available);
        enable(settings.control(ID_COPY), view.pairing_available);
        enable(settings.control(ID_REVOKE), view.can_revoke);
        settings.shown = Some(view);
    });
}

/// Asks for confirmation, then revokes the selected receiver like the console `revoke`.
fn revoke_selected() {
    let Some((window, device)) = SETTINGS.with(|settings| {
        let settings = settings.try_borrow().ok()?;
        let settings = settings.as_ref()?;
        let list = settings.control(ID_DEVICES)?;
        let index = unsafe { SendMessageW(list, LB_GETCURSEL, None, None) }.0;
        let device = (index != LB_ERR as isize)
            .then(|| usize::try_from(index).ok())
            .flatten()
            .and_then(|index| settings.shown.as_ref()?.devices.get(index).cloned());
        Some((settings.window, device))
    }) else {
        return;
    };
    let Some(device) = device else {
        tray::message_box(
            window,
            "请先在列表中选择要撤销的设备。",
            MB_OK | MB_ICONINFORMATION,
        );
        return;
    };
    let Some((host, _, _, _)) = tray::begin_modal() else {
        return;
    };
    let answer = tray::message_box(
        window,
        &settings_model::revoke_prompt(&device),
        MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2,
    );
    if answer == IDOK {
        match host.revoke(&device.fingerprint) {
            Ok(true) => eprintln!(
                "lunet-host: settings window revoked {:?} ({})",
                device.name, device.fingerprint
            ),
            Ok(false) => {
                tray::message_box(window, "这台设备已不在已配对列表中。", MB_OK);
            }
            Err(error) => {
                tray::message_box(window, &format!("撤销失败：{error}"), MB_OK | MB_ICONERROR);
            }
        }
    }
    tray::end_modal();
    refresh();
}

fn on_command(window: HWND, id: i32) {
    let command = match id {
        ID_CLOSE => {
            let _ = unsafe { DestroyWindow(window) };
            return;
        }
        ID_REVOKE => {
            revoke_selected();
            return;
        }
        ID_REVIEW => {
            let review = SETTINGS.with(|settings| {
                settings
                    .try_borrow()
                    .ok()?
                    .as_ref()?
                    .shown
                    .as_ref()?
                    .review
                    .clone()
            });
            match review {
                Some(request_id) => Command::Review(request_id),
                None => return,
            }
        }
        ID_SHOW_QR => Command::ShowPairing,
        ID_COPY => Command::CopyPairing,
        ID_FOLDER => Command::OpenFolder,
        ID_STOP => Command::Stop,
        _ => return,
    };
    tray::run_command(command);
    refresh();
}

unsafe extern "system" fn settings_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_COMMAND => {
            let (id, notification) = ((wparam.0 & 0xffff) as i32, (wparam.0 >> 16) & 0xffff);
            // Enter outside a button arrives as IDOK; nothing here is a default action.
            if notification == BN_CLICKED && id != IDOK.0 {
                on_command(window, id);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            refresh();
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = unsafe { DestroyWindow(window) };
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = unsafe { KillTimer(Some(window), REFRESH_TIMER) };
            if let Some(settings) = SETTINGS.with(|settings| settings.borrow_mut().take()) {
                for font in settings.fonts {
                    let _ = unsafe { DeleteObject(font.into()) };
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}
