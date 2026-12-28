//! Chooses the address `serve` advertises in the pairing string. With a wildcard bind the host
//! enumerates its IPv4 interfaces and prefers an up, private (RFC 1918) address on an adapter
//! with a default gateway; VPN, TUN-proxy and link-local addresses lose. `--advertise`
//! overrides the choice. Lunet-owned.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceAddress {
    pub interface: String,
    pub ip: Ipv4Addr,
    pub up: bool,
    pub has_gateway: bool,
    /// Ethernet or Wi-Fi adapter type (virtual switches can still report Ethernet).
    pub physical: bool,
}

fn private(ip: Ipv4Addr) -> bool {
    ip.is_private()
}

/// 198.18.0.0/15 is reserved for benchmarking and used by local TUN proxies.
fn benchmarking(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 198 && (b & 0xfe) == 18
}

fn score(candidate: &InterfaceAddress) -> Option<u8> {
    let ip = candidate.ip;
    if !candidate.up
        || ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || benchmarking(ip)
        || !(private(ip) || candidate.has_gateway)
    {
        return None;
    }
    Some(
        u8::from(private(ip)) * 4
            + u8::from(candidate.has_gateway) * 2
            + u8::from(candidate.physical),
    )
}

/// Usable candidates, best first; ties keep the operating system's order.
pub fn rank(candidates: &[InterfaceAddress]) -> Vec<&InterfaceAddress> {
    let mut scored: Vec<_> = candidates
        .iter()
        .filter_map(|candidate| score(candidate).map(|score| (score, candidate)))
        .collect();
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    scored.into_iter().map(|(_, candidate)| candidate).collect()
}

/// Parses `--advertise IP` or `--advertise IP:PORT`.
pub fn parse_advertise(text: &str) -> Result<(IpAddr, Option<u16>), String> {
    if let Ok(address) = text.parse::<SocketAddr>() {
        return Ok((address.ip(), Some(address.port())));
    }
    text.parse::<IpAddr>()
        .map(|ip| (ip, None))
        .map_err(|_| format!("invalid --advertise {text:?}: expected IP or IP:PORT"))
}

/// Addresses to advertise, best first: the `--advertise` override, a specific bind address,
/// or the ranked interface candidates for a wildcard bind.
pub fn advertised(
    listening: SocketAddr,
    advertise: Option<(IpAddr, Option<u16>)>,
    interfaces: impl FnOnce() -> Result<Vec<InterfaceAddress>, String>,
) -> Result<Vec<SocketAddr>, String> {
    if let Some((ip, port)) = advertise {
        return Ok(vec![SocketAddr::new(ip, port.unwrap_or(listening.port()))]);
    }
    if !listening.ip().is_unspecified() {
        return Ok(vec![listening]);
    }
    let candidates = interfaces()?;
    let ranked: Vec<SocketAddr> = rank(&candidates)
        .into_iter()
        .map(|candidate| SocketAddr::new(IpAddr::V4(candidate.ip), listening.port()))
        .collect();
    if ranked.is_empty() {
        return Err("no LAN IPv4 address found; pass --advertise IP".to_owned());
    }
    Ok(ranked)
}

#[cfg(windows)]
pub fn interfaces() -> Result<Vec<InterfaceAddress>, String> {
    use windows::Win32::{
        Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS},
        NetworkManagement::{
            IpHelper::{
                GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
                GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
            },
            Ndis::IfOperStatusUp,
        },
        Networking::WinSock::{AF_INET, IpDadStatePreferred, SOCKADDR, SOCKADDR_IN},
    };
    const IF_TYPE_ETHERNET_CSMACD: u32 = 6;
    const IF_TYPE_IEEE80211: u32 = 71;

    fn ipv4(sockaddr: *const SOCKADDR) -> Option<Ipv4Addr> {
        // SAFETY: the pointer comes from a live GetAdaptersAddresses list; AF_INET entries
        // are SOCKADDR_IN.
        unsafe {
            let header = sockaddr.as_ref()?;
            if header.sa_family != AF_INET {
                return None;
            }
            let address = &*sockaddr.cast::<SOCKADDR_IN>();
            Some(Ipv4Addr::from(address.sin_addr.S_un.S_addr.to_ne_bytes()))
        }
    }

    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size = 16 * 1024u32;
    for _ in 0..4 {
        // u64 storage keeps the adapter list 8-byte aligned.
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        let head = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: `buffer` holds `size` writable bytes for the duration of the call.
        let status = unsafe {
            GetAdaptersAddresses(u32::from(AF_INET.0), flags, None, Some(head), &mut size)
        };
        if status == ERROR_BUFFER_OVERFLOW.0 {
            continue;
        }
        if status != ERROR_SUCCESS.0 {
            return Err(format!("GetAdaptersAddresses failed with {status}"));
        }
        let mut found = Vec::new();
        let mut adapter = head.cast_const();
        // SAFETY: the linked lists live inside `buffer`, which outlives this loop.
        while let Some(current) = unsafe { adapter.as_ref() } {
            let interface = unsafe { current.FriendlyName.to_string() }.unwrap_or_default();
            let up = current.OperStatus == IfOperStatusUp;
            let has_gateway = !current.FirstGatewayAddress.is_null();
            let physical = matches!(current.IfType, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211);
            let mut unicast = current.FirstUnicastAddress.cast_const();
            while let Some(address) = unsafe { unicast.as_ref() } {
                if address.DadState == IpDadStatePreferred
                    && let Some(ip) = ipv4(address.Address.lpSockaddr)
                {
                    found.push(InterfaceAddress {
                        interface: interface.clone(),
                        ip,
                        up,
                        has_gateway,
                        physical,
                    });
                }
                unicast = address.Next;
            }
            adapter = current.Next;
        }
        return Ok(found);
    }
    Err("GetAdaptersAddresses kept asking for a larger buffer".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(interface: &str, ip: &str, has_gateway: bool, physical: bool) -> InterfaceAddress {
        InterfaceAddress {
            interface: interface.to_owned(),
            ip: ip.parse().unwrap(),
            up: true,
            has_gateway,
            physical,
        }
    }

    /// The PCOD interface set recorded in the 2026-11-11 e2e README.
    fn pcod() -> Vec<InterfaceAddress> {
        vec![
            candidate("Meta", "198.18.0.1", true, false),
            candidate("Radmin VPN", "26.221.202.108", false, true),
            candidate("vEthernet (WSL)", "172.31.64.1", false, true),
            candidate("slgj-admin-pcod", "10.88.0.4", false, false),
            candidate("WLAN", "169.254.236.253", false, true),
            InterfaceAddress {
                up: false,
                ..candidate("down", "192.168.50.2", true, true)
            },
            candidate("Ethernet", "192.168.31.150", true, true),
            candidate("Loopback", "127.0.0.1", false, false),
        ]
    }

    #[test]
    fn prefers_the_lan_adapter_with_a_gateway() {
        let interfaces = pcod();
        let ranked: Vec<_> = rank(&interfaces)
            .into_iter()
            .map(|c| c.interface.as_str())
            .collect();
        assert_eq!(ranked, ["Ethernet", "vEthernet (WSL)", "slgj-admin-pcod"]);
    }

    #[test]
    fn public_address_needs_a_gateway() {
        let interfaces = [
            candidate("cgnat", "100.64.1.2", true, false),
            candidate("radmin", "26.0.0.1", false, false),
        ];
        let ranked = rank(&interfaces);
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].interface, "cgnat");
    }

    #[test]
    fn advertise_override_and_specific_bind_win() {
        let wildcard: SocketAddr = "0.0.0.0:47990".parse().unwrap();
        let never = || -> Result<Vec<InterfaceAddress>, String> { panic!("not enumerated") };
        assert_eq!(
            advertised(wildcard, Some(parse_advertise("10.1.2.3").unwrap()), never).unwrap(),
            ["10.1.2.3:47990".parse::<SocketAddr>().unwrap()]
        );
        assert_eq!(
            advertised(
                wildcard,
                Some(parse_advertise("10.1.2.3:5000").unwrap()),
                never
            )
            .unwrap(),
            ["10.1.2.3:5000".parse::<SocketAddr>().unwrap()]
        );
        let specific: SocketAddr = "192.168.31.150:47990".parse().unwrap();
        assert_eq!(advertised(specific, None, never).unwrap(), [specific]);
        assert_eq!(
            advertised(wildcard, None, || Ok(pcod())).unwrap()[0],
            specific
        );
        assert!(advertised(wildcard, None, || Ok(Vec::new())).is_err());
        assert!(parse_advertise("pcod.local").is_err());
    }

    /// Exercises the real adapter walk; which address wins depends on the machine.
    #[cfg(windows)]
    #[test]
    fn enumerates_this_machine() {
        let interfaces = interfaces().unwrap();
        assert!(
            interfaces
                .iter()
                .all(|candidate| !candidate.ip.is_unspecified())
        );
        for candidate in rank(&interfaces) {
            println!("{} {}", candidate.interface, candidate.ip);
        }
    }
}
