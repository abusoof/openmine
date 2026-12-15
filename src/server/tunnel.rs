//! A playit UDP tunnel: its address, and what BDS must advertise for friends outside to reach it
//! (CLAUDE.md lesson 2).

use crate::error::{Error, Result};
use crate::server::properties::Properties;
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs};

/// The playit agent's Windows service.
pub const PLAYIT_SERVICE: &str = "playitd";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tunnel {
    pub host: String,
    pub port: u16,
}

/// `host:port`, as playit shows it, for example `ab-example.tun.ply.gg:40123`.
pub fn parse_tunnel(text: &str) -> Result<Tunnel> {
    let bad = || Error::Invalid(format!("\"{}\" is not a tunnel address. Copy it from playit, like name.tun.ply.gg:40123.", text.trim()));
    let (host, port) = text.trim().split_once(':').ok_or_else(bad)?;
    let host_ok = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    let port: u16 = port.parse().map_err(|_| bad())?;
    if !host_ok || port == 0 {
        return Err(bad());
    }
    Ok(Tunnel { host: host.to_string(), port })
}

/// The tunnel's IPv4 address, from DNS.
pub fn resolve_v4(tunnel: &Tunnel) -> Result<Ipv4Addr> {
    let addresses = (tunnel.host.as_str(), tunnel.port).to_socket_addrs().map_err(|e| Error::Net(format!("{} could not be looked up: {e}", tunnel.host)))?;
    addresses
        .filter_map(|a| if let SocketAddr::V4(v4) = a { Some(*v4.ip()) } else { None })
        .next()
        .ok_or_else(|| Error::Net(format!("{} has no IPv4 address", tunnel.host)))
}

/// Tells BDS to advertise the tunnel: `server-public-ip` (a raw IPv4 only) and
/// `server-udp-ports=<public>:<local>`, public port first. Returns whether anything changed.
pub fn apply(props: &mut Properties, ip: Ipv4Addr, tunnel: &Tunnel, local_port: u16) -> bool {
    let (ip, ports) = (ip.to_string(), format!("{}:{local_port}", tunnel.port));
    let changed = props.get("server-public-ip") != Some(ip.as_str()) || props.get("server-udp-ports") != Some(ports.as_str());
    if changed {
        props.set("server-public-ip", &ip);
        props.set("server-udp-ports", &ports);
    }
    changed
}

/// The address to advertise now, and a line for the log when there is something to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub ip: Option<Ipv4Addr>,
    pub note: Option<String>,
}

/// Looks the tunnel up. When DNS fails, the last known address is used, so a start is never held up.
pub fn current_ip(tunnel: &Tunnel, last: Option<&str>, resolve: &dyn Fn(&Tunnel) -> Result<Ipv4Addr>) -> Resolved {
    let last_ip = last.and_then(|l| l.parse::<Ipv4Addr>().ok());
    match resolve(tunnel) {
        Ok(ip) => {
            let note = match last_ip {
                Some(old) if old != ip => Some(format!("The tunnel {} now has the address {ip} (it was {old}).", tunnel.host)),
                _ => None,
            };
            Resolved { ip: Some(ip), note }
        }
        Err(e) => match last_ip {
            Some(old) => Resolved { ip: Some(old), note: Some(format!("{e}. Using the last known address {old}.")) },
            None => Resolved { ip: None, note: Some(format!("{e}. Friends outside cannot join until it can be looked up.")) },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props() -> Properties {
        Properties::parse("server-port=19132\nserver-public-ip=1.2.3.4\n")
    }

    /// `OC24_TUNNEL=<host:port>`: looks the tunnel up and reads the playit service. Changes nothing.
    #[test]
    #[ignore = "uses DNS and this PC's services"]
    fn a_real_tunnel_and_playit() {
        let tunnel = parse_tunnel(&std::env::var("OC24_TUNNEL").expect("set OC24_TUNNEL")).unwrap();
        println!("address {:?}", resolve_v4(&tunnel));
        println!("playit {:?}", crate::win::service::service_state(PLAYIT_SERVICE));
    }

    #[test]
    fn parses_host_and_port() {
        assert_eq!(parse_tunnel(" ab-example.tun.ply.gg:40123 ").unwrap(), Tunnel { host: "ab-example.tun.ply.gg".into(), port: 40123 });
        assert_eq!(parse_tunnel("203.0.113.10:40123").unwrap().host, "203.0.113.10");
        for bad in ["ab-example.tun.ply.gg", "h:0", "h:70000", "a b:1", ":1", "[::1]:5", "::1:5", "h:x", "h:1:2"] {
            assert!(parse_tunnel(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn apply_writes_ip_and_public_port_first() {
        let mut p = props();
        let tunnel = parse_tunnel("ab-example.tun.ply.gg:40123").unwrap();
        assert!(apply(&mut p, Ipv4Addr::new(147, 185, 221, 215), &tunnel, 19132));
        assert_eq!(p.get("server-public-ip"), Some("203.0.113.10"));
        assert_eq!(p.get("server-udp-ports"), Some("40123:19132"));
    }

    #[test]
    fn apply_twice_reports_no_change() {
        let mut p = props();
        let tunnel = parse_tunnel("h.ply.gg:5").unwrap();
        assert!(apply(&mut p, Ipv4Addr::new(9, 9, 9, 9), &tunnel, 19132));
        assert!(!apply(&mut p, Ipv4Addr::new(9, 9, 9, 9), &tunnel, 19132));
        assert!(apply(&mut p, Ipv4Addr::new(9, 9, 9, 8), &tunnel, 19132));
    }

    #[test]
    fn dns_failure_keeps_the_last_ip() {
        let tunnel = parse_tunnel("h.ply.gg:5").unwrap();
        let down = |_: &Tunnel| Err(Error::Net("no DNS".into()));
        let kept = current_ip(&tunnel, Some("203.0.113.10"), &down);
        assert_eq!(kept.ip, Some(Ipv4Addr::new(147, 185, 221, 215)));
        assert!(kept.note.unwrap().contains("last known"));
        let none = current_ip(&tunnel, None, &down);
        assert_eq!(none.ip, None);
        assert!(none.note.unwrap().contains("cannot join"));
        let up = |_: &Tunnel| Ok(Ipv4Addr::new(147, 185, 221, 9));
        let moved = current_ip(&tunnel, Some("203.0.113.10"), &up);
        assert_eq!(moved.ip, Some(Ipv4Addr::new(147, 185, 221, 9)));
        assert!(moved.note.unwrap().contains("203.0.113.10"));
        assert_eq!(current_ip(&tunnel, Some("203.0.113.20"), &up).note, None, "no change, nothing to say");
    }
}
