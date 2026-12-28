//! Shared parsers for the Steam `lsof -P -F upnR -i TCP@host:port` contract.
//!
//! None of these helpers invent process or socket identity: they only decode
//! `/proc` table text and format fields that a later Linux walk already observed.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgsError {
    pub message: String,
}

impl fmt::Display for ArgsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "lsof: unsupported usage: {}", self.message)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpRow {
    pub local_ip: String,
    pub local_port: u16,
    pub remote_ip: String,
    pub remote_port: u16,
    pub state: String,
    pub inode: u64,
}

/// Parse the Steam-observed `lsof` flag set. Unknown switches fail closed.
pub fn parse_args<I, S>(args: I) -> Result<Query, ArgsError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut spec: Option<String> = None;
    let mut items = args.into_iter().peekable();
    while let Some(raw) = items.next() {
        let arg = raw.as_ref();
        match arg {
            "-P" | "-n" | "-l" | "-w" | "-b" | "-C" | "-N" | "-U" | "-R" | "-t" | "-v" | "-V"
            | "-h" | "--" => {}
            "-F" => {
                if let Some(next) = items.peek() {
                    let next = next.as_ref();
                    if !next.starts_with('-') {
                        items.next();
                    }
                }
            }
            flag if flag.starts_with("-F") && flag.len() > 2 => {}
            "-i" => {
                let value = items.next().ok_or_else(|| usage("missing -i address"))?;
                spec = Some(value.as_ref().to_string());
            }
            flag if flag.starts_with("-i") && flag.len() > 2 => {
                spec = Some(flag[2..].to_string());
            }
            other if other.starts_with('-') => return Err(usage(other)),
            other => return Err(usage(other)),
        }
    }
    let spec = spec.ok_or_else(|| usage("only -i TCP@host:port is implemented"))?;
    parse_internet_spec(&spec)
}

fn usage(message: impl Into<String>) -> ArgsError {
    ArgsError {
        message: message.into(),
    }
}

fn parse_internet_spec(spec: &str) -> Result<Query, ArgsError> {
    let (proto, rest) = spec
        .split_once('@')
        .ok_or_else(|| usage(spec.to_string()))?;
    if !proto.eq_ignore_ascii_case("tcp") {
        return Err(usage(spec.to_string()));
    }
    let (host, port) = rest
        .rsplit_once(':')
        .ok_or_else(|| usage(spec.to_string()))?;
    if host.is_empty() {
        return Err(usage(format!("bad host in {spec}")));
    }
    let port = port
        .parse::<u16>()
        .map_err(|_| usage(format!("bad port in {spec}")))?;
    Ok(Query {
        host: host.to_string(),
        port,
    })
}

/// Decode a `/proc/net/tcp` or `tcp6` address word into dotted IPv4 when possible.
///
/// IPv4 words are little-endian (`0100007F` -> `127.0.0.1`). IPv6 is four such
/// words; IPv4-mapped `::ffff:a.b.c.d` is accepted, other IPv6 forms are not
/// flattened into a fake IPv4 address.
pub fn decode_addr_hex(hex: &str) -> Option<String> {
    match hex.len() {
        8 => hex_to_ipv4(hex),
        32 => {
            if hex.chars().all(|c| c == '0') {
                return Some("0.0.0.0".to_string());
            }
            let word2 = &hex[16..24];
            let word3 = &hex[24..32];
            if word2.eq_ignore_ascii_case("FFFF0000") || word2.eq_ignore_ascii_case("0000FFFF") {
                hex_to_ipv4(word3)
            } else {
                None
            }
        }
        _ => None,
    }
}

pub fn decode_port_hex(hex: &str) -> Option<u16> {
    u16::from_str_radix(hex, 16).ok()
}

fn hex_to_ipv4(hex: &str) -> Option<String> {
    if hex.len() != 8 {
        return None;
    }
    let b0 = u8::from_str_radix(&hex[6..8], 16).ok()?;
    let b1 = u8::from_str_radix(&hex[4..6], 16).ok()?;
    let b2 = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b3 = u8::from_str_radix(&hex[0..2], 16).ok()?;
    Some(format!("{b0}.{b1}.{b2}.{b3}"))
}

/// Parse `/proc/net/tcp`/`tcp6` text, skipping the header and malformed rows.
pub fn parse_tcp_table(text: &str) -> Vec<TcpRow> {
    let mut rows = Vec::new();
    for line in text.lines() {
        if let Some(row) = parse_tcp_line(line) {
            rows.push(row);
        }
    }
    rows
}

fn parse_tcp_line(line: &str) -> Option<TcpRow> {
    let mut parts = line.split_whitespace();
    let _sl = parts.next()?;
    let laddr = parts.next()?;
    let raddr = parts.next()?;
    let state = parts.next()?;
    let _queue = parts.next()?;
    let _timer = parts.next()?;
    let _retransmit = parts.next()?;
    let _uid = parts.next()?;
    let _timeout = parts.next()?;
    let inode = parts.next()?;
    if !laddr.contains(':') {
        return None;
    }
    let (lip_hex, lport_hex) = laddr.rsplit_once(':')?;
    let (rip_hex, rport_hex) = raddr.rsplit_once(':')?;
    Some(TcpRow {
        local_ip: decode_addr_hex(lip_hex)?,
        local_port: decode_port_hex(lport_hex)?,
        remote_ip: decode_addr_hex(rip_hex)?,
        remote_port: decode_port_hex(rport_hex)?,
        state: state.to_string(),
        inode: inode.parse().ok()?,
    })
}

pub fn row_matches(row: &TcpRow, query: &Query) -> bool {
    (row.local_ip == query.host && row.local_port == query.port)
        || (row.remote_ip == query.host && row.remote_port == query.port)
}

pub fn socket_name(row: &TcpRow) -> String {
    if row.remote_port == 0 {
        format!("{}:{}", row.local_ip, row.local_port)
    } else {
        format!(
            "{}:{}->{}:{}",
            row.local_ip, row.local_port, row.remote_ip, row.remote_port
        )
    }
}

pub fn format_record(pid: u32, uid: u32, ppid: u32, fd: u32, name: &str) -> String {
    format!("p{pid}\nu{uid}\nR{ppid}\nf{fd}\nn{name}\n")
}

pub fn parse_socket_inode(target: &str) -> Option<u64> {
    let rest = target.strip_prefix("socket:[")?;
    let rest = rest.strip_suffix(']')?;
    let inode = rest.parse::<u64>().ok()?;
    (inode != 0).then_some(inode)
}

#[cfg(test)]
#[path = "parser_tests.rs"]
mod tests;

mod install;

pub mod diag;

#[cfg(test)]
#[path = "diag_tests.rs"]
mod diag_tests;

/// Clear failure when the transitional bash table helper cannot be started.
/// Callers must not invent p/u/R/f/n identity after this error.
pub fn missing_table_helper_error(helper: &str, error: &std::io::Error) -> String {
    format!(
        "lunet-lsof transitional: required table helper `{helper}` is missing or not executable ({error}); refusing to invent socket identity"
    )
}

pub use install::{
    GUEST_LSOF_REL, InstallError, InstallOutcome, install_lsof, install_transitional_bundle,
    sha256_hex,
};

#[cfg(test)]
#[path = "install_tests.rs"]
mod install_tests;
