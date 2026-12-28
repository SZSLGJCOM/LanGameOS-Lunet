fn main() {
    #[cfg(not(all(unix, feature = "x11")))]
    {
        eprintln!("lunet-xim-bridge requires unix + feature x11");
        std::process::exit(2);
    }
    #[cfg(all(unix, feature = "x11"))]
    {
        match std::env::args().nth(1).as_deref() {
            Some("client") => {
                if let Err(error) = lunet_xim_bridge::x11::run_client() {
                    eprintln!("lunet-xim client stop {error}");
                    std::process::exit(1);
                }
            }
            Some("server") | None => {
                if let Err(error) = lunet_xim_bridge::x11::run_server() {
                    eprintln!("lunet-xim server stop status={error}");
                    std::process::exit(1);
                }
            }
            Some(other) => {
                eprintln!("lunet-xim usage: lunet-xim-bridge [server|client] (unknown {other})");
                std::process::exit(2);
            }
        }
    }
}
