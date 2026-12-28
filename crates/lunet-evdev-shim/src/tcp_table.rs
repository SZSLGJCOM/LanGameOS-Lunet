//! `/proc/net/tcp` text in the kernel's format, for the rows the shim can reconstruct.
//!
//! Android denies app processes `/proc/net/tcp` (EACCES). The Steam client reads it to map the
//! peer port of a loopback WebSocket to the socket inode and from there to the owning process.
//! The shim rebuilds the table from the guest's own connected IPv4 sockets; see `compat.rs`.

/// One connected IPv4 socket. Ports are host order; addresses are network order (as stored in
/// `sockaddr_in`), which the kernel prints as little-endian hex on aarch64.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpRow {
    pub local_addr: u32,
    pub local_port: u16,
    pub remote_addr: u32,
    pub remote_port: u16,
    pub uid: u32,
    pub inode: u64,
}

/// TCP_ESTABLISHED in the kernel's `st` column.
const ESTABLISHED: u8 = 1;

pub const HEADER: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";

/// The address as the kernel prints it: the raw 32-bit value of the network-order bytes, in hex.
fn addr_hex(network_order: u32) -> String {
    format!("{:08X}", u32::from_le_bytes(network_order.to_ne_bytes()))
}

/// Header plus one line per row, in the column layout of `net/ipv4/tcp_ipv4.c` `get_tcp4_sock`.
pub fn render(rows: &[TcpRow]) -> String {
    let mut out = String::from(HEADER);
    for (sl, row) in rows.iter().enumerate() {
        out.push_str(&format!(
            "{sl:4}: {}:{:04X} {}:{:04X} {ESTABLISHED:02X} 00000000:00000000 00:00000000 00000000 {:5}        0 {} 1 0000000000000000 20 4 30 10 -1\n",
            addr_hex(row.local_addr),
            row.local_port,
            addr_hex(row.remote_addr),
            row.remote_port,
            row.uid,
            row.inode,
        ));
    }
    out
}

/// `socket:[12345]` (the `/proc/<pid>/fd/<n>` link target of a socket) to its inode.
pub fn socket_inode(link: &str) -> Option<u64> {
    link.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok()
}

/// Paths the shim answers when the real open is denied.
pub fn is_tcp_table(path: &[u8]) -> bool {
    matches!(path, b"/proc/net/tcp" | b"/proc/self/net/tcp")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loopback() -> u32 {
        u32::from_ne_bytes([127, 0, 0, 1])
    }

    #[test]
    fn rows_use_the_kernel_column_layout() {
        let text = render(&[TcpRow {
            local_addr: loopback(),
            local_port: 0x88E0,
            remote_addr: loopback(),
            remote_port: 27060,
            uid: 10284,
            inode: 4242,
        }]);
        let mut lines = text.lines();
        assert_eq!(Some(HEADER.trim_end_matches('\n')), lines.next());
        let row = lines.next().expect("row");
        assert!(row.starts_with("   0: 0100007F:88E0 0100007F:69B4 01 "), "{row}");
        let cols: Vec<&str> = row.split_whitespace().collect();
        assert_eq!(cols[7], "10284");
        assert_eq!(cols[9], "4242");
        assert_eq!(None, lines.next());
    }

    #[test]
    fn empty_table_is_only_the_header() {
        assert_eq!(HEADER, render(&[]));
    }

    #[test]
    fn socket_links_parse_and_others_do_not() {
        assert_eq!(Some(77), socket_inode("socket:[77]"));
        assert_eq!(None, socket_inode("pipe:[77]"));
        assert_eq!(None, socket_inode("socket:[x]"));
    }

    #[test]
    fn only_the_ipv4_tcp_table_is_answered() {
        assert!(is_tcp_table(b"/proc/net/tcp"));
        assert!(is_tcp_table(b"/proc/self/net/tcp"));
        assert!(!is_tcp_table(b"/proc/net/tcp6"));
        assert!(!is_tcp_table(b"/proc/net/udp"));
    }
}
