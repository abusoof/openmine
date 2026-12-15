//! What kind of internet this PC has (lesson 2): a real public IP or CGNAT. The router is asked
//! through UPnP (SSDP, then `GetExternalIPAddress`); without UPnP, `tracert` looks for a
//! 100.64.0.0/10 hop. UPnP also opens a world's port on a router with a real IP.
//! Addresses found here are shown to the owner, never written to the log.

use crate::error::{Error, Result};
use crate::net::{Http, Request};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

const IPIFY: &str = "https://api.ipify.org";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetKind {
    /// The router's WAN address is this PC's public address: ports can be opened.
    Public,
    /// Behind carrier-grade NAT: only a tunnel (playit) works.
    Cgnat,
    Unknown,
}

impl NetKind {
    pub fn word(self) -> &'static str {
        match self {
            NetKind::Public => "public",
            NetKind::Cgnat => "cgnat",
            NetKind::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug)]
pub struct NetReport {
    pub kind: NetKind,
    pub public_ip: Option<Ipv4Addr>,
    pub wan_ip: Option<Ipv4Addr>,
    pub upnp: bool,
    pub why: String,
}

/// 100.64.0.0/10, the CGNAT range.
pub fn is_shared(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 100 && (64..128).contains(&o[1])
}

/// Addresses that are not on the internet: private, CGNAT, link-local, loopback.
pub fn is_inside(ip: Ipv4Addr) -> bool {
    ip.is_private() || is_shared(ip) || ip.is_link_local() || ip.is_loopback() || ip.is_unspecified()
}

pub fn public_ip(http: &dyn Http) -> Result<Ipv4Addr> {
    let mut request = Request::new("GET", IPIFY);
    request.timeout_ms = 10_000;
    let text = String::from_utf8_lossy(&http.send(&request)?.ok()?.body).into_owned();
    text.trim().parse().map_err(|_| Error::Protocol("ipify did not answer with an address".into()))
}

/// The router's UPnP control address for its WAN connection: `(host:port, path, service type)`.
#[derive(Clone, Debug)]
pub struct Gateway {
    pub addr: SocketAddr,
    pub path: String,
    pub service: String,
}

/// Finds the router through SSDP. `None` when no router answers within 3 seconds.
pub fn find_gateway() -> Option<Gateway> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.set_read_timeout(Some(Duration::from_millis(500))).ok()?;
    let search = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\n\r\n";
    let _ = socket.send_to(search.as_bytes(), "239.255.255.250:1900");
    let start = Instant::now();
    let mut buffer = [0u8; 2048];
    while start.elapsed() < Duration::from_secs(3) {
        let Ok((read, from)) = socket.recv_from(&mut buffer) else { continue };
        let answer = String::from_utf8_lossy(&buffer[..read]);
        let Some(location) = answer.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("location")).map(|(_, v)| v.trim().to_string())) else { continue };
        // Only a device on this network, at the address that answered.
        let SocketAddr::V4(from) = from else { continue };
        if !is_inside(*from.ip()) {
            continue;
        }
        if let Some(gateway) = describe(&location, *from.ip()) {
            return Some(gateway);
        }
    }
    None
}

/// `http://host:port/path` to its parts. Only plain http on the router's own address.
fn split_http(url: &str, router: Ipv4Addr) -> Option<(SocketAddr, String)> {
    let rest = url.strip_prefix("http://")?;
    let (host, path) = rest.split_once('/').map_or((rest, "/".to_string()), |(h, p)| (h, format!("/{p}")));
    let (ip, port) = host.split_once(':').map_or((host, 80), |(h, p)| (h, p.parse().unwrap_or(80)));
    let ip: Ipv4Addr = ip.parse().ok()?;
    (ip == router).then(|| (SocketAddr::from((ip, port)), path))
}

fn http_call(addr: SocketAddr, head: &str, body: &str) -> Option<String> {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    stream.write_all(format!("{head}Host: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).ok()?;
    let mut answer = Vec::new();
    let _ = stream.take(1 << 20).read_to_end(&mut answer);
    let text = String::from_utf8_lossy(&answer).into_owned();
    let status_ok = text.split_whitespace().nth(1) == Some("200");
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string())?;
    status_ok.then_some(body)
}

fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let start = xml.find(&format!("<{name}>"))? + name.len() + 2;
    let end = xml[start..].find(&format!("</{name}>"))? + start;
    Some(xml[start..end].trim())
}

fn describe(location: &str, router: Ipv4Addr) -> Option<Gateway> {
    let (addr, path) = split_http(location, router)?;
    let xml = http_call(addr, &format!("GET {path} HTTP/1.1\r\n"), "")?;
    for block in xml.split("<service>").skip(1) {
        let service = tag(block, "serviceType")?;
        if !(service.contains("WANIPConnection") || service.contains("WANPPPConnection")) {
            continue;
        }
        let control = tag(block, "controlURL")?;
        let path = if let Some(full) = control.strip_prefix("http://") {
            split_http(&format!("http://{full}"), router)?.1
        } else if control.starts_with('/') {
            control.to_string()
        } else {
            format!("/{control}")
        };
        return Some(Gateway { addr, path, service: service.to_string() });
    }
    None
}

fn soap(gateway: &Gateway, action: &str, args: &[(&str, String)]) -> Option<String> {
    let fields: String = args.iter().map(|(k, v)| format!("<{k}>{v}</{k}>")).collect();
    let body = format!(
        "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{action} xmlns:u=\"{}\">{fields}</u:{action}></s:Body></s:Envelope>",
        gateway.service
    );
    let head = format!("POST {} HTTP/1.1\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nSOAPAction: \"{}#{action}\"\r\n", gateway.path, gateway.service);
    http_call(gateway.addr, &head, &body)
}

pub fn external_ip(gateway: &Gateway) -> Option<Ipv4Addr> {
    tag(&soap(gateway, "GetExternalIPAddress", &[])?, "NewExternalIPAddress")?.parse().ok()
}

/// This PC's address on the router's network.
fn local_ip(router: SocketAddr) -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect(router).ok()?;
    match socket.local_addr().ok()? {
        SocketAddr::V4(a) => Some(*a.ip()),
        SocketAddr::V6(_) => None,
    }
}

/// Opens `port` (UDP and TCP) on the router to this PC. Mappings that fail are named.
pub fn open_port(gateway: &Gateway, port: u16, name: &str) -> Result<()> {
    let me = local_ip(gateway.addr).ok_or_else(|| Error::Net("this PC's address on the network is unknown".into()))?;
    let mut failed = Vec::new();
    for protocol in ["UDP", "TCP"] {
        let args = [
            ("NewRemoteHost", String::new()),
            ("NewExternalPort", port.to_string()),
            ("NewProtocol", protocol.to_string()),
            ("NewInternalPort", port.to_string()),
            ("NewInternalClient", me.to_string()),
            ("NewEnabled", "1".to_string()),
            ("NewPortMappingDescription", format!("One Click 24 {name}").chars().filter(|c| c.is_ascii_alphanumeric() || *c == ' ').collect()),
            ("NewLeaseDuration", "0".to_string()),
        ];
        if soap(gateway, "AddPortMapping", &args).is_none() {
            failed.push(protocol);
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Error::Net(format!("the router refused to open {} port {port}", failed.join(" and "))))
    }
}

/// Whether `tracert` passes a 100.64.0.0/10 hop in the first four.
fn tracert_shows_cgnat() -> Option<bool> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("tracert").args(["-d", "-h", "4", "-w", "1500", "8.8.8.8"]).creation_flags(CREATE_NO_WINDOW).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let hops: Vec<Ipv4Addr> = text.split_whitespace().filter_map(|w| w.trim_matches(|c| c == '[' || c == ']').parse().ok()).filter(|ip: &Ipv4Addr| *ip != Ipv4Addr::new(8, 8, 8, 8)).collect();
    if hops.is_empty() {
        return None;
    }
    Some(hops.iter().any(|ip| is_shared(*ip)))
}

pub fn classify(public: Option<Ipv4Addr>, wan: Option<Ipv4Addr>) -> (NetKind, String) {
    match (public, wan) {
        (_, Some(wan)) if is_inside(wan) => (NetKind::Cgnat, "Your router's internet address is not a public one: your provider shares it (CGNAT). Friends need a tunnel.".into()),
        (Some(public), Some(wan)) if public == wan => (NetKind::Public, "Your router has a real public address. Opening the world's port lets friends in.".into()),
        (Some(_), Some(_)) => (NetKind::Cgnat, "Your router's address differs from the one the internet sees: your provider shares it (CGNAT). Friends need a tunnel.".into()),
        _ => (NetKind::Unknown, "The router did not say its address.".into()),
    }
}

/// The whole check. Takes up to about 25 seconds without UPnP (tracert).
pub fn check(http: &dyn Http) -> NetReport {
    let public = public_ip(http).ok();
    let gateway = find_gateway();
    let wan = gateway.as_ref().and_then(external_ip);
    let (mut kind, mut why) = classify(public, wan);
    if kind == NetKind::Unknown {
        match tracert_shows_cgnat() {
            Some(true) => {
                kind = NetKind::Cgnat;
                why = "The route to the internet passes your provider's shared addresses (CGNAT). Friends need a tunnel.".into();
            }
            Some(false) => {
                why = "UPnP is off on the router, and the route looks direct: you probably have a real address. Forward the world's port on the router by hand, or use a tunnel.".into();
            }
            None => why = "The router does not answer UPnP and the route could not be traced. A tunnel works either way.".into(),
        }
    }
    if public.is_none() {
        why = format!("{why} (The internet could not be reached to read your public address.)");
    }
    NetReport { kind, public_ip: public, wan_ip: wan, upnp: wan.is_some(), why }
}
