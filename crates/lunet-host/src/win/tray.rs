//! Notification-area icon of a host started in the background (`serve --tray`). It runs on its
//! own thread inside the host process, so it disappears when the host exits. The model (texts,
//! menu, icon pixels) is in `tray_model.rs`; this file only talks to Win32.
//!
//! The icon shows the host status, a balloon announces each new pairing request, and the menu
//! approves or rejects it after the operator compared the full confirmation code, shows the
//! pairing QR code, copies the pairing string, opens the state directory and stops the host.
//! 「打开 LanGameOS Lunet」 starts `lunet-host-ui.exe`. Without WebView2 the existing MessageBox,
//! settings window (`settings.rs`) and pairing QR window remain as the fallback.

use std::{
    cell::RefCell,
    collections::HashSet,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use windows::{
    Win32::{
        Foundation::{GlobalFree, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLACK_BRUSH, BeginPaint, CreateBitmap,
            CreateDIBSection, DEFAULT_GUI_FONT, DIB_RGB_COLORS, DT_CENTER, DT_EDITCONTROL,
            DT_NOPREFIX, DT_WORDBREAK, DeleteObject, DrawTextW, EndPaint, FillRect, GetStockObject,
            HBRUSH, PAINTSTRUCT, SelectObject, SetBkMode, TRANSPARENT, WHITE_BRUSH,
        },
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            LibraryLoader::GetModuleHandleW,
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
        },
        UI::{
            Shell::{
                NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIM_ADD,
                NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_BALLOONUSERCLICK, NIN_SELECT,
                NOTIFY_ICON_DATA_FLAGS, NOTIFY_ICON_MESSAGE, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
                Shell_NotifyIconW, ShellExecuteW,
            },
            WindowsAndMessaging::{
                AdjustWindowRectEx, AppendMenuW, CW_USEDEFAULT, CreateIconIndirect,
                CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
                DestroyWindow, DispatchMessageW, GetClientRect, GetCursorPos, GetMessageW,
                GetSystemMetrics, HICON, ICONINFO, IDNO, IDOK, IDYES, MB_DEFBUTTON2, MB_DEFBUTTON3,
                MB_ICONERROR, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_OKCANCEL,
                MB_SETFOREGROUND, MB_TOPMOST, MB_YESNOCANCEL, MESSAGEBOX_RESULT, MESSAGEBOX_STYLE,
                MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, MessageBoxW, PostMessageW,
                PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SW_SHOW,
                SW_SHOWNORMAL, SetForegroundWindow, SetMenuDefaultItem, SetTimer, ShowWindow,
                TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
                TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY,
                WM_NULL, WM_PAINT, WM_TIMER, WNDCLASSW, WS_CAPTION, WS_EX_APPWINDOW,
                WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
            },
        },
    },
    core::{PCWSTR, w},
};

use crate::{
    control, pairing_qr,
    tray_model::{
        self, APPROVAL_TITLE, Command, MenuEntry, STOP_PROMPT, Snapshot, Status, TrayHost,
    },
};

const TRAY_MESSAGE: u32 = WM_APP + 1;
const ICON_ID: u32 = 1;
const REFRESH_TIMER: usize = 1;
const REFRESH_MS: u32 = 1000;
/// `NIN_SELECT | NINF_KEY`: the icon was activated with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const CF_UNICODETEXT: u32 = 13;
const QR_MODULE_PIXELS: i32 = 6;
const QR_MARGIN: i32 = 4 * QR_MODULE_PIXELS;
const QR_TEXT_HEIGHT: i32 = 120;
const TITLE: &str = "LanGameOS Lunet";

/// Registered "TaskbarCreated" message: Explorer restarted and lost every icon.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

/// The running tray; dropping it removes the icon and ends its thread.
pub struct Tray {
    window: usize,
    thread: Option<JoinHandle<()>>,
}

impl Tray {
    pub fn show(host: Arc<dyn TrayHost>, state_dir: PathBuf) -> Result<Self, String> {
        let (ready, started) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("lunet-tray".to_owned())
            .spawn(move || run(host, state_dir, ready))
            .map_err(|error| format!("tray thread: {error}"))?;
        match started.recv() {
            Ok(Ok(window)) => Ok(Self {
                window,
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                let _ = thread.join();
                Err("tray thread ended during startup".to_owned())
            }
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // WM_CLOSE also ends an open menu or dialog, because they are owned by this window.
        let window = HWND(self.window as *mut _);
        let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Context {
    host: Arc<dyn TrayHost>,
    state_dir: PathBuf,
    window: HWND,
    icons: Vec<HICON>,
    added: bool,
    closing: bool,
    /// A menu or dialog is open; its own message loop keeps the timer running.
    busy: bool,
    shown: Option<(Status, String)>,
    notified: HashSet<String>,
}

struct QrView {
    window: HWND,
    side: usize,
    dark: Vec<bool>,
    text: String,
}

thread_local! {
    static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
    static QR_VIEW: RefCell<Option<QrView>> = const { RefCell::new(None) };
}

/// Runs `action` on the tray context unless it is missing or already borrowed (reentrant
/// window messages while a modal loop runs never hold it).
fn with_context<T>(action: impl FnOnce(&mut Context) -> T) -> Option<T> {
    CONTEXT.with(|context| {
        context
            .try_borrow_mut()
            .ok()
            .and_then(|mut context| context.as_mut().map(action))
    })
}

pub(super) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn copy_wide(target: &mut [u16], text: &str) {
    let text = tray_model::truncate_utf16(text, target.len() - 1);
    let units: Vec<u16> = text.encode_utf16().collect();
    target[..units.len()].copy_from_slice(&units);
    target[units.len()] = 0;
}

fn run(host: Arc<dyn TrayHost>, state_dir: PathBuf, ready: mpsc::Sender<Result<usize, String>>) {
    let window = match create_window(w!("LunetHostTray"), tray_proc, None, TITLE, (0, 0)) {
        Ok(window) => window,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
    let icons: Result<Vec<HICON>, String> = tray_model::tray_symbol().and_then(|symbol| {
        Status::ALL
            .iter()
            .map(|status| create_icon(size, *status, &symbol))
            .collect()
    });
    let icons = match icons {
        Ok(icons) => icons,
        Err(error) => {
            let _ = unsafe { DestroyWindow(window) };
            let _ = ready.send(Err(error));
            return;
        }
    };
    CONTEXT.with(|context| {
        *context.borrow_mut() = Some(Context {
            host,
            state_dir,
            window,
            icons,
            added: false,
            closing: false,
            busy: false,
            shown: None,
            notified: HashSet::new(),
        })
    });
    refresh();
    unsafe { SetTimer(Some(window), REFRESH_TIMER, REFRESH_MS, None) };
    let _ = ready.send(Ok(window.0 as usize));
    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        if super::settings::dialog_message(&message) {
            continue;
        }
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    if let Some(context) = CONTEXT.with(|context| context.borrow_mut().take()) {
        for icon in context.icons {
            let _ = unsafe { DestroyIcon(icon) };
        }
    }
}

type WindowProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

/// The hidden tray window (`owner: None`) or a visible window owned by it, sized to `client`.
fn create_window(
    class: PCWSTR,
    proc: WindowProc,
    owner: Option<HWND>,
    title: &str,
    client: (i32, i32),
) -> Result<HWND, String> {
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|error| format!("tray: {error}"))?;
        if TASKBAR_CREATED.load(Ordering::Relaxed) == 0 {
            TASKBAR_CREATED.store(
                RegisterWindowMessageW(w!("TaskbarCreated")),
                Ordering::Relaxed,
            );
        }
        let class_info = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        };
        // Registering twice in one process fails harmlessly; window creation reports real errors.
        RegisterClassW(&class_info);
        let (style, extended) = if owner.is_some() {
            (
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                WS_EX_APPWINDOW,
            )
        } else {
            // A hidden top-level window (not message-only) so it receives TaskbarCreated.
            (WS_OVERLAPPED, WINDOW_EX_STYLE(0))
        };
        let mut frame = RECT {
            left: 0,
            top: 0,
            right: client.0,
            bottom: client.1,
        };
        let _ = AdjustWindowRectEx(&mut frame, style, false, extended);
        let title = wide(title);
        CreateWindowExW(
            extended,
            class,
            PCWSTR(title.as_ptr()),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            frame.right - frame.left,
            frame.bottom - frame.top,
            owner,
            None,
            Some(instance.into()),
            None,
        )
        .map_err(|error| format!("tray window: {error}"))
    }
}

fn create_icon(size: i32, status: Status, symbol: &ico::IconImage) -> Result<HICON, String> {
    let pixels = tray_model::icon_pixels(size as usize, status, symbol);
    unsafe {
        let header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(None, &header, DIB_RGB_COLORS, &mut bits, None, 0)
            .map_err(|error| format!("tray icon: {error}"))?;
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());
        // The alpha channel decides transparency; the AND mask stays empty.
        let mask_bits = vec![0u8; (size as usize).div_ceil(16) * 2 * size as usize];
        let mask = CreateBitmap(size, size, 1, 1, Some(mask_bits.as_ptr().cast()));
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info);
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon.map_err(|error| format!("tray icon: {error}"))
    }
}

fn icon_data(context: &Context, flags: NOTIFY_ICON_DATA_FLAGS) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: context.window,
        uID: ICON_ID,
        uFlags: flags,
        uCallbackMessage: TRAY_MESSAGE,
        ..Default::default()
    }
}

fn notify(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
    unsafe { Shell_NotifyIconW(message, data) }.as_bool()
}

/// Polls the host, keeps the icon and tooltip current and announces new pairing requests.
fn refresh() {
    with_context(|context| {
        if context.closing {
            return;
        }
        let snapshot = context.host.snapshot();
        let status = Status::of(&snapshot);
        let tip = tray_model::tooltip(&snapshot);
        if !context.added || context.shown.as_ref() != Some(&(status, tip.clone())) {
            let mut data = icon_data(context, NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP);
            data.hIcon = context.icons[status.index()];
            copy_wide(&mut data.szTip, &tip);
            if context.added {
                notify(NIM_MODIFY, &data);
            } else if notify(NIM_ADD, &data) {
                // Explorer may not be ready right after sign-in; the timer retries until it is.
                context.added = true;
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                notify(NIM_SETVERSION, &data);
            }
            context.shown = Some((status, tip));
        }
        if !context.added {
            return;
        }
        if let Some(request) = tray_model::new_requests(&context.notified, &snapshot).first() {
            let (title, text) = tray_model::request_notice(request);
            let mut data = icon_data(context, NIF_INFO);
            copy_wide(&mut data.szInfoTitle, &title);
            copy_wide(&mut data.szInfo, &text);
            data.dwInfoFlags = NIIF_INFO;
            notify(NIM_MODIFY, &data);
        }
        context.notified = snapshot
            .pending
            .iter()
            .map(|request| request.request_id.clone())
            .collect();
    });
}

pub(super) fn message_box(owner: HWND, text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let (text, title) = (wide(text), wide(TITLE));
    unsafe {
        MessageBoxW(
            Some(owner),
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            style | MB_SETFOREGROUND | MB_TOPMOST,
        )
    }
}

/// The host and the hidden tray window, for the settings window on this thread.
pub(super) fn tray_host() -> Option<(Arc<dyn TrayHost>, HWND)> {
    with_context(|context| (!context.closing).then(|| (context.host.clone(), context.window)))
        .flatten()
}

/// Claims the tray for one modal interaction; `None` while another one is open.
pub(super) fn begin_modal() -> Option<(Arc<dyn TrayHost>, HWND, Snapshot, PathBuf)> {
    with_context(|context| {
        if context.busy || context.closing {
            return None;
        }
        context.busy = true;
        Some((
            context.host.clone(),
            context.window,
            context.host.snapshot(),
            context.state_dir.clone(),
        ))
    })
    .flatten()
}

pub(super) fn end_modal() {
    with_context(|context| context.busy = false);
    refresh();
}

fn activate() {
    let waiting = with_context(|context| {
        context
            .host
            .snapshot()
            .first_waiting()
            .map(|request| request.request_id.clone())
    })
    .flatten();
    match waiting {
        Some(request_id) => review(&request_id),
        None if super::host_ui::available() => { let _ = open_window(None, None); },
        None => show_menu(),
    }
}

/// Starts or focuses `lunet-host-ui`. On failure the caller may fall back to a Win32 window.
fn open_window(page: Option<&str>, approve: Option<&str>) -> bool {
    let Some((_, window, _, state_dir)) = begin_modal() else {
        return false;
    };
    let result = super::host_ui::launch(&state_dir, page, approve);
    end_modal();
    if let Err(error) = result {
        message_box(
            window,
            &format!("{error}\n\n仍可从托盘菜单显示配对二维码或确认配对请求。"),
            MB_OK | MB_ICONWARNING,
        );
        return false;
    }
    true
}

/// Shows the full confirmation code and approves or rejects that request.
fn review(request_id: &str) {
    // With WebView2, the dedicated approval window is used; MessageBox remains the fallback.
    if super::host_ui::available() && open_window(None, Some(request_id)) {
        return;
    }
    let Some((host, window, snapshot, _)) = begin_modal() else {
        return;
    };
    let request = snapshot
        .pending
        .into_iter()
        .find(|request| request.request_id == request_id && !request.approved);
    if let Some(request) = request {
        let (text, title) = (
            wide(&tray_model::approval_prompt(&request)),
            wide(APPROVAL_TITLE),
        );
        let answer = unsafe {
            MessageBoxW(
                Some(window),
                PCWSTR(text.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_YESNOCANCEL | MB_ICONQUESTION | MB_DEFBUTTON3 | MB_SETFOREGROUND | MB_TOPMOST,
            )
        };
        let name = &request.client_name;
        if answer == IDYES {
            if host.approve(&request.code) > 0 {
                eprintln!("lunet-host: tray approved the pairing request from {name:?}");
            } else {
                message_box(
                    window,
                    "这个配对请求已经失效（可能已在别处处理，或手机已取消）。请在手机上重新发起配对。",
                    MB_OK | MB_ICONWARNING,
                );
            }
        } else if answer == IDNO && host.reject(&request.code) > 0 {
            eprintln!("lunet-host: tray rejected the pairing request from {name:?}");
        }
    }
    end_modal();
}

fn show_menu() {
    let Some((_, window, snapshot, _)) = begin_modal() else {
        return;
    };
    let entries = tray_model::menu_entries(&snapshot);
    let chosen = track_menu(window, &entries);
    end_modal();
    if let Some(command) = chosen {
        run_command(command);
    }
}

fn track_menu(window: HWND, entries: &[MenuEntry]) -> Option<Command> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (index, entry) in entries.iter().enumerate() {
            let id = index + 1;
            let _ = match entry {
                MenuEntry::Separator => AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()),
                MenuEntry::Label(label) => AppendMenuW(
                    menu,
                    MF_STRING | MF_GRAYED,
                    id,
                    PCWSTR(wide(label).as_ptr()),
                ),
                MenuEntry::Item {
                    label,
                    enabled,
                    default,
                    ..
                } => {
                    let flags = if *enabled {
                        MF_STRING
                    } else {
                        MF_STRING | MF_GRAYED
                    };
                    let appended = AppendMenuW(menu, flags, id, PCWSTR(wide(label).as_ptr()));
                    if *default {
                        let _ = SetMenuDefaultItem(menu, id as u32, 0);
                    }
                    appended
                }
            };
        }
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        // Required for the menu to close when the user clicks elsewhere.
        let _ = SetForegroundWindow(window);
        let selected = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
            point.x,
            point.y,
            None,
            window,
            None,
        );
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        match entries.get((selected.0 as usize).checked_sub(1)?)? {
            MenuEntry::Item {
                command,
                enabled: true,
                ..
            } => Some(command.clone()),
            _ => None,
        }
    }
}

pub(super) fn run_command(command: Command) {
    match command {
        Command::Review(request_id) => review(&request_id),
        Command::OpenWindow => {
            let outcome = tray_model::open_window_or_settings(super::host_ui::available(), || {
                open_window(None, None)
            });
            if outcome == tray_model::WindowOpen::SettingsFallback {
                super::settings::open();
            }
        }
        Command::ShowPairing => {
            if !super::host_ui::available() || !open_window(None, None) {
                show_pairing_qr();
            }
        }
        Command::DisconnectCurrent => {
            let Some((host, window, snapshot, _)) = begin_modal() else {
                return;
            };
            if snapshot.receivers.is_empty() {
                end_modal();
                return;
            }
            let names = snapshot
                .receivers
                .iter()
                .map(|name| tray_model::display_name(name))
                .collect::<Vec<_>>()
                .join("、");
            let answer = message_box(
                window,
                &format!("断开与 {names} 的当前会话？

设备仍保持信任，可以再次连接。"),
                MB_OKCANCEL | MB_ICONQUESTION | MB_DEFBUTTON2,
            );
            if answer == IDOK {
                let closed = host.disconnect_current();
                eprintln!("lunet-host: tray disconnected {closed} session(s)");
            }
            end_modal();
        }
        Command::CopyPairing => {
            let Some((_, window, snapshot, _)) = begin_modal() else {
                return;
            };
            if let Some(uri) = &snapshot.pairing_uri
                && let Err(error) = copy_text(window, uri)
            {
                message_box(
                    window,
                    &format!("无法复制配对串：{error}"),
                    MB_OK | MB_ICONERROR,
                );
            }
            end_modal();
        }
        Command::OpenFolder => {
            let Some((_, window, _, state_dir)) = begin_modal() else {
                return;
            };
            let path = wide(&state_dir.to_string_lossy());
            let opened = unsafe {
                ShellExecuteW(
                    Some(window),
                    w!("open"),
                    PCWSTR(path.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                )
            };
            if opened.0 as isize <= 32 {
                message_box(
                    window,
                    &format!(
                        "无法打开 {}；日志是其中的 {}",
                        state_dir.display(),
                        control::LOG_FILE
                    ),
                    MB_OK | MB_ICONERROR,
                );
            }
            end_modal();
        }
        Command::Stop => {
            let Some((host, window, _, _)) = begin_modal() else {
                return;
            };
            let answer = message_box(
                window,
                STOP_PROMPT,
                MB_OKCANCEL | MB_ICONQUESTION | MB_DEFBUTTON2,
            );
            if answer == IDOK {
                eprintln!("lunet-host: stop requested from the tray");
                host.stop();
            }
            end_modal();
        }
    }
}

fn copy_text(window: HWND, text: &str) -> Result<(), String> {
    let units = wide(text);
    unsafe {
        OpenClipboard(Some(window)).map_err(|error| error.to_string())?;
        let result = (|| {
            EmptyClipboard().map_err(|error| error.to_string())?;
            let memory =
                GlobalAlloc(GMEM_MOVEABLE, units.len() * 2).map_err(|error| error.to_string())?;
            let target = GlobalLock(memory).cast::<u16>();
            if target.is_null() {
                let _ = GlobalFree(Some(memory));
                return Err("GlobalLock failed".to_owned());
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), target, units.len());
            let _ = GlobalUnlock(memory);
            // On success the clipboard owns the memory.
            if let Err(error) = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(memory.0))) {
                let _ = GlobalFree(Some(memory));
                return Err(error.to_string());
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}

/// A small window with the pairing QR code and string; one at a time.
fn show_pairing_qr() {
    if let Some(window) = QR_VIEW.with(|view| view.borrow().as_ref().map(|view| view.window)) {
        let _ = unsafe { SetForegroundWindow(window) };
        return;
    }
    let Some((owner, uri)) =
        with_context(|context| (context.window, context.host.snapshot().pairing_uri))
    else {
        return;
    };
    let Some(uri) = uri else {
        return;
    };
    let (side, dark) = match pairing_qr::modules(&uri) {
        Ok(modules) => modules,
        Err(error) => {
            message_box(owner, &error, MB_OK | MB_ICONERROR);
            return;
        }
    };
    let qr = side as i32 * QR_MODULE_PIXELS;
    let client = (
        (qr + 2 * QR_MARGIN).max(360),
        qr + 2 * QR_MARGIN + QR_TEXT_HEIGHT,
    );
    let window = match create_window(
        w!("LunetHostPairingQr"),
        qr_proc,
        Some(owner),
        "LanGameOS Lunet · 配对二维码",
        client,
    ) {
        Ok(window) => window,
        Err(error) => {
            message_box(owner, &error, MB_OK | MB_ICONERROR);
            return;
        }
    };
    QR_VIEW.with(|view| {
        *view.borrow_mut() = Some(QrView {
            window,
            side,
            dark,
            text: format!(
                "在 Lunet「串流 > 添加设备」中扫描此二维码。\n\
                 扫码只确定地址和主机证书；手机显示核验码后，还要在托盘里确认。\n\n{uri}"
            ),
        })
    });
    unsafe {
        let _ = ShowWindow(window, SW_SHOW);
        let _ = SetForegroundWindow(window);
    }
}

fn paint_qr(window: HWND) {
    QR_VIEW.with(|view| {
        let view = view.borrow();
        let Some(view) = view.as_ref() else {
            return;
        };
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(window, &mut paint);
            let mut client = RECT::default();
            let _ = GetClientRect(window, &mut client);
            FillRect(dc, &client, HBRUSH(GetStockObject(WHITE_BRUSH).0));
            let black = HBRUSH(GetStockObject(BLACK_BRUSH).0);
            let qr = view.side as i32 * QR_MODULE_PIXELS;
            let left = (client.right - qr) / 2;
            for (index, _) in view.dark.iter().enumerate().filter(|(_, dark)| **dark) {
                let (x, y) = ((index % view.side) as i32, (index / view.side) as i32);
                let module = RECT {
                    left: left + x * QR_MODULE_PIXELS,
                    top: QR_MARGIN + y * QR_MODULE_PIXELS,
                    right: left + (x + 1) * QR_MODULE_PIXELS,
                    bottom: QR_MARGIN + (y + 1) * QR_MODULE_PIXELS,
                };
                FillRect(dc, &module, black);
            }
            let previous = SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
            SetBkMode(dc, TRANSPARENT);
            let mut text: Vec<u16> = view.text.encode_utf16().collect();
            let mut area = RECT {
                left: 12,
                top: qr + 2 * QR_MARGIN - 8,
                right: client.right - 12,
                bottom: client.bottom - 8,
            };
            DrawTextW(
                dc,
                &mut text,
                &mut area,
                DT_CENTER | DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX,
            );
            SelectObject(dc, previous);
            let _ = EndPaint(window, &paint);
        }
    });
}

unsafe extern "system" fn qr_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_PAINT => {
            paint_qr(window);
            LRESULT(0)
        }
        WM_DESTROY => {
            QR_VIEW.with(|view| view.borrow_mut().take());
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

unsafe extern "system" fn tray_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        TRAY_MESSAGE => {
            match (lparam.0 as u32) & 0xffff {
                NIN_SELECT | NIN_KEYSELECT | NIN_BALLOONUSERCLICK => activate(),
                WM_CONTEXTMENU => show_menu(),
                _ => {}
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
            with_context(|context| {
                context.closing = true;
                if context.added {
                    notify(NIM_DELETE, &icon_data(context, NOTIFY_ICON_DATA_FLAGS(0)));
                    context.added = false;
                }
            });
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        message if message != 0 && message == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            with_context(|context| context.added = false);
            refresh();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}
