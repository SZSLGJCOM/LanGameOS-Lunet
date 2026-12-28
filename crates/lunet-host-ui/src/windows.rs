//! The two windows: `main` (288×360 client, min 264×328) and `approval` (344×320, on top, fixed
//! size). Both load the embedded frontend over Tauri's custom protocol, cannot navigate away
//! from it, cannot open new windows, and keep their WebView2 profile in
//! `%LOCALAPPDATA%\Lunet\HostUI\WebView2`.

use tauri::{
    AppHandle, Manager, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    webview::NewWindowResponse,
};

use crate::{args::Page, platform};

const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection";

/// Only the app's own pages: Tauri's protocol host, or the dev server under `tauri dev`.
pub fn is_app_url(url: &Url) -> bool {
    match (url.scheme(), url.host_str()) {
        ("tauri", _) => true,
        ("http" | "https", Some("tauri.localhost")) => true,
        ("http", Some("127.0.0.1")) => cfg!(not(feature = "custom-protocol")) && url.port() == Some(5173),
        _ => false,
    }
}

fn builder<'a>(
    handle: &'a AppHandle,
    label: &'a str,
    url: String,
) -> WebviewWindowBuilder<'a, tauri::Wry, AppHandle> {
    WebviewWindowBuilder::new(handle, label, WebviewUrl::App(url.into()))
        .decorations(false)
        .shadow(true)
        .theme(Some(tauri::Theme::Dark))
        .background_color(tauri::window::Color(8, 8, 8, 255))
        .data_directory(platform::data_directory().join("WebView2"))
        .additional_browser_args(BROWSER_ARGS)
        .on_navigation(is_app_url)
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .disable_drag_drop_handler()
}

fn focus(window: &WebviewWindow) {
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

pub fn open_main(handle: &AppHandle, page: Option<Page>) -> tauri::Result<()> {
    if let Some(window) = handle.get_webview_window("main") {
        focus(&window);
        return Ok(());
    }
    let page = page.unwrap_or(Page::Overview).id();
    let window = builder(handle, "main", format!("index.html?window=main&page={page}"))
        .title("LanGameOS Lunet")
        .inner_size(288.0, 360.0)
        .min_inner_size(264.0, 328.0)
        .resizable(true)
        .visible(true)
        .build()?;
    focus(&window);
    Ok(())
}

/// `request_id` is already checked (a hyphenated UUID); nothing else reaches the page URL.
pub fn open_approval(handle: &AppHandle, request_id: &str) -> tauri::Result<()> {
    if let Some(window) = handle.get_webview_window("approval") {
        let _ = window.close();
    }
    let window = builder(
        handle,
        "approval",
        format!("index.html?window=approval&request={request_id}"),
    )
    .title("确认配对请求 · LanGameOS Lunet")
    .inner_size(344.0, 320.0)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .always_on_top(true)
    .build()?;
    focus(&window);
    Ok(())
}
