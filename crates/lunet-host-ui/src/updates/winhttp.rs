//! Blocking WinHTTP is confined to workers. Redirects are followed manually so every
//! connection, including a CDN hop, is checked against the embedded trust configuration.
use std::{
    ffi::c_void,
    io::{self, Read},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use url::{Position, Url};
use windows_sys::Win32::Networking::WinHttp::*;

use super::download::Response;
use crate::update_config::Config;

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn http_error() -> String {
    format!("连接更新源失败（{}）", io::Error::last_os_error())
}

fn handle(ptr: *mut c_void) -> Result<Handle, String> {
    if ptr.is_null() {
        Err(http_error())
    } else {
        Ok(Handle(ptr))
    }
}

fn check(value: i32) -> Result<(), String> {
    if value == 0 {
        Err(http_error())
    } else {
        Ok(())
    }
}

/// Rust drops these fields in declaration order. Close request before connection and session.
struct Request {
    request: Handle,
    _connection: Handle,
    _session: Handle,
    deadline: Instant,
}

impl Request {
    fn open(url: &Url, offset: u64, deadline: Instant) -> Result<Self, String> {
        let host = wide(url.domain().ok_or("下载地址缺少域名")?);
        let resource = wide(&url[Position::BeforePath..]);
        let mut headers = String::from("Accept-Encoding: identity\r\nCache-Control: no-cache\r\n");
        if offset > 0 {
            headers.push_str(&format!("Range: bytes={offset}-\r\n"));
        }
        let headers = wide(&headers);
        // Synchronous WinHTTP calls consume the UTF-16 buffers before returning. Every non-null
        // handle is owned by Handle immediately, including on all error paths.
        unsafe {
            let session = handle(WinHttpOpen(
                wide("LunetHost/1").as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                null(),
                null(),
                0,
            ))?;
            check(WinHttpSetTimeouts(session.0, 5_000, 8_000, 8_000, 15_000))?;
            let connection = handle(WinHttpConnect(session.0, host.as_ptr(), 443, 0))?;
            let request = handle(WinHttpOpenRequest(
                connection.0,
                null(),
                resource.as_ptr(),
                null(),
                null(),
                null(),
                WINHTTP_FLAG_SECURE
                    | WINHTTP_FLAG_REFRESH
                    | WINHTTP_FLAG_ESCAPE_DISABLE
                    | WINHTTP_FLAG_ESCAPE_DISABLE_QUERY,
            ))?;
            let disable = WINHTTP_DISABLE_REDIRECTS
                | WINHTTP_DISABLE_AUTHENTICATION
                | WINHTTP_DISABLE_COOKIES;
            check(WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&raw const disable).cast(),
                size_of_val(&disable) as u32,
            ))?;
            check(WinHttpSendRequest(
                request.0,
                headers.as_ptr(),
                (headers.len() - 1) as u32,
                null(),
                0,
                0,
                0,
            ))?;
            check(WinHttpReceiveResponse(request.0, null_mut()))?;
            Ok(Self {
                request,
                _connection: connection,
                _session: session,
                deadline,
            })
        }
    }

    fn header(&self, kind: u32) -> Result<Option<String>, String> {
        let mut units = vec![0u16; 8193];
        let mut length = (units.len() * 2) as u32;
        // length is in bytes and excludes the trailing NUL on success.
        let ok = unsafe {
            WinHttpQueryHeaders(
                self.request.0,
                kind,
                null(),
                units.as_mut_ptr().cast(),
                &mut length,
                null_mut(),
            )
        };
        if ok == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_WINHTTP_HEADER_NOT_FOUND as i32) {
                return Ok(None);
            }
            return Err(format!("无法读取更新源响应头（{err}）"));
        }
        String::from_utf16(&units[..length as usize / 2])
            .map(Some)
            .map_err(|_| "更新源响应头编码无效".into())
    }
}

impl Read for Request {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if Instant::now() >= self.deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "更新下载超时"));
        }
        let mut read = 0;
        // The synchronous API writes at most the supplied byte count.
        let ok = unsafe {
            WinHttpReadData(
                self.request.0,
                buf.as_mut_ptr().cast(),
                buf.len().min(u32::MAX as usize) as u32,
                &mut read,
            )
        };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(read as usize)
        }
    }
}

pub fn fetch(
    config: &Config,
    link: &str,
    offset: u64,
    timeout: Duration,
) -> Result<Response, String> {
    let deadline = Instant::now() + timeout;
    let mut url = config.url(link)?;
    for _ in 0..=5 {
        if Instant::now() >= deadline {
            return Err("更新下载超时".into());
        }
        let request = Request::open(&url, offset, deadline)?;
        let status: u16 = request
            .header(WINHTTP_QUERY_STATUS_CODE)?
            .and_then(|value| value.parse().ok())
            .ok_or("无效的 HTTP 状态码")?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let target = request
                .header(WINHTTP_QUERY_LOCATION)?
                .ok_or("重定向缺少地址")?;
            url = config.url(url.join(&target).map_err(|_| "重定向地址无效")?.as_str())?;
            continue;
        }
        return Ok(Response {
            status,
            length: request
                .header(WINHTTP_QUERY_CONTENT_LENGTH)?
                .map(|v| v.parse::<u64>().map_err(|_| "更新源长度无效"))
                .transpose()?,
            range: request.header(WINHTTP_QUERY_CONTENT_RANGE)?,
            body: Box::new(request),
        });
    }
    Err("更新来源重定向过多".into())
}
