use super::*;

const TCP_TABLE: &str = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:AF33 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 54165785 1 0000000000000000 100 0 0 10 0
   1: 0100007F:E01E 0100007F:AF33 01 00000000:00000000 00:00000000 00000000  1000        0 54165790 1 0000000000000000 100 0 0 10 0
   2: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 0 1 0000000000000000 100 0 0 10 0
";

const TCP6_TABLE: &str = "\
  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0000000000000000FFFF00000100007F:1F90 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 99 1 0000000000000000 100 0 0 10 0
";

#[test]
fn parses_steam_argv() {
    let query = parse_args(["-P", "-F", "upnR", "-i", "TCP@127.0.0.1:44851"]).unwrap();
    assert_eq!(
        query,
        Query {
            host: "127.0.0.1".into(),
            port: 44851,
        }
    );
}

#[test]
fn parses_attached_internet_and_field_flags() {
    let query = parse_args(["-P", "-FupnR", "-iTCP@127.0.0.1:27060"]).unwrap();
    assert_eq!(query.port, 27060);
    assert_eq!(query.host, "127.0.0.1");
}

#[test]
fn rejects_unsupported_usage() {
    assert!(parse_args(["-P", "-F", "upnR"]).is_err());
    assert!(parse_args(["-i", "UDP@127.0.0.1:1"]).is_err());
    assert!(parse_args(["-x"]).is_err());
    assert!(parse_args(["upnR"]).is_err());
}

#[test]
fn decodes_little_endian_ipv4_and_mapped_ipv6() {
    assert_eq!(decode_addr_hex("0100007F").as_deref(), Some("127.0.0.1"));
    assert_eq!(decode_port_hex("AF33"), Some(44851));
    assert_eq!(
        decode_addr_hex("0000000000000000FFFF00000100007F").as_deref(),
        Some("127.0.0.1")
    );
    assert_eq!(
        decode_addr_hex("00000000000000000000000000000000").as_deref(),
        Some("0.0.0.0")
    );
    assert_eq!(decode_addr_hex("20010db8000000000000000000000001"), None);
}

#[test]
fn matches_listen_and_established_rows() {
    let rows = parse_tcp_table(TCP_TABLE);
    assert_eq!(rows.len(), 3);
    let listen = parse_args(["-i", "TCP@127.0.0.1:44851"]).unwrap();
    let hits: Vec<_> = rows
        .iter()
        .filter(|row| row_matches(row, &listen))
        .collect();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].inode, 54165785);
    assert_eq!(socket_name(hits[0]), "127.0.0.1:44851");
    assert_eq!(socket_name(hits[1]), "127.0.0.1:57374->127.0.0.1:44851");

    let unused = parse_args(["-i", "TCP@127.0.0.1:9"]).unwrap();
    assert!(rows.iter().all(|row| !row_matches(row, &unused)));
    assert_eq!(rows[2].inode, 0);
}

#[test]
fn matches_ipv4_mapped_tcp6_listen() {
    let rows = parse_tcp_table(TCP6_TABLE);
    let query = parse_args(["-i", "TCP@127.0.0.1:8080"]).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(row_matches(&rows[0], &query));
    assert_eq!(rows[0].inode, 99);
}

#[test]
fn formats_requested_fields_without_inventing_identity() {
    let text = format_record(27724, 10286, 123, 8, "127.0.0.1:44851");
    assert_eq!(text, "p27724\nu10286\nR123\nf8\nn127.0.0.1:44851\n");
}

#[test]
fn parses_socket_symlink_inodes() {
    assert_eq!(parse_socket_inode("socket:[54165785]"), Some(54165785));
    assert_eq!(parse_socket_inode("socket:[0]"), None);
    assert_eq!(parse_socket_inode("/dev/null"), None);
}
