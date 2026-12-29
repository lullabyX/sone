use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4, UdpSocket};
use std::os::fd::{AsRawFd, FromRawFd};
use std::time::{Duration, Instant};

use serde::Serialize;

pub const SERVICE: &str = "_googlecast._tcp.local";

const MDNS_ADDR: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);
const QUERY_INTERVAL: Duration = Duration::from_secs(1);
const RECV_POLL: Duration = Duration::from_millis(20);
const MAX_PACKETS_PER_PASS: usize = 64;
const MAX_PARTS: usize = 512;
const DEFAULT_PORT: u16 = 8009;
const MAX_POINTER_JUMPS: usize = 16;

const TYPE_A: u16 = 1;
const TYPE_PTR: u16 = 12;
const TYPE_TXT: u16 = 16;
const TYPE_SRV: u16 = 33;

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CastDeviceInfo {
    pub id: String,
    pub name: String,
    pub model: Option<String>,
    pub host: IpAddr,
    pub port: u16,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PartialDevice {
    pub instance: String,
    pub id: Option<String>,
    pub name: Option<String>,
    pub model: Option<String>,
    pub target: Option<String>,
    pub port: Option<u16>,
    pub addr: Option<Ipv4Addr>,
}

impl PartialDevice {
    fn absorb(&mut self, other: PartialDevice) {
        self.id = self.id.take().or(other.id);
        self.name = self.name.take().or(other.name);
        self.model = self.model.take().or(other.model);
        self.target = self.target.take().or(other.target);
        self.port = self.port.or(other.port);
        self.addr = self.addr.or(other.addr);
    }
}

pub fn build_query() -> Vec<u8> {
    let mut out = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in SERVICE.split('.') {
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    out.extend_from_slice(&TYPE_PTR.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out
}

struct Record<'a> {
    name: String,
    rtype: u16,
    rdata_at: usize,
    rdata: &'a [u8],
}

fn read_u16(packet: &[u8], at: usize) -> Option<u16> {
    let bytes = packet.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn read_name(packet: &[u8], start: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut pos = start;
    let mut end = None;
    let mut jumps = 0;
    loop {
        let len = *packet.get(pos)? as usize;
        match len & 0xC0 {
            0x00 if len == 0 => {
                end.get_or_insert(pos + 1);
                break;
            }
            0x00 => {
                let label = packet.get(pos + 1..pos + 1 + len)?;
                labels.push(String::from_utf8_lossy(label).into_owned());
                pos += 1 + len;
            }
            0xC0 => {
                jumps += 1;
                if jumps > MAX_POINTER_JUMPS {
                    return None;
                }
                let target = (read_u16(packet, pos)? & 0x3FFF) as usize;
                end.get_or_insert(pos + 2);
                pos = target;
            }
            _ => return None,
        }
    }
    Some((labels.join("."), end?))
}

fn read_records(packet: &[u8]) -> Option<Vec<Record<'_>>> {
    let flags = read_u16(packet, 2)?;
    if flags & 0x8000 == 0 {
        return None;
    }
    let questions = read_u16(packet, 4)?;
    let records = read_u16(packet, 6)? as usize
        + read_u16(packet, 8)? as usize
        + read_u16(packet, 10)? as usize;
    let mut pos = 12;
    for _ in 0..questions {
        pos = read_name(packet, pos)?.1 + 4;
    }
    let mut out = Vec::with_capacity(records.min(64));
    for _ in 0..records {
        let (name, after) = read_name(packet, pos)?;
        let rtype = read_u16(packet, after)?;
        let len = read_u16(packet, after + 8)? as usize;
        let rdata_at = after + 10;
        let rdata = packet.get(rdata_at..rdata_at + len)?;
        out.push(Record {
            name,
            rtype,
            rdata_at,
            rdata,
        });
        pos = rdata_at + len;
    }
    Some(out)
}

fn is_cast_instance(name: &str) -> bool {
    let suffix = format!(".{SERVICE}");
    name.len() > suffix.len()
        && name.is_char_boundary(name.len() - suffix.len())
        && name[name.len() - suffix.len()..].eq_ignore_ascii_case(&suffix)
}

fn instance_label(instance: &str) -> String {
    if is_cast_instance(instance) {
        instance[..instance.len() - SERVICE.len() - 1].to_string()
    } else {
        instance.to_string()
    }
}

fn parse_txt(rdata: &[u8], device: &mut PartialDevice) {
    let mut pos = 0;
    while let Some(&len) = rdata.get(pos) {
        let Some(entry) = rdata.get(pos + 1..pos + 1 + len as usize) else {
            return;
        };
        pos += 1 + len as usize;
        let entry = String::from_utf8_lossy(entry);
        let Some((key, value)) = entry.split_once('=') else {
            continue;
        };
        let slot = match key.to_ascii_lowercase().as_str() {
            "id" => &mut device.id,
            "fn" => &mut device.name,
            "md" => &mut device.model,
            _ => continue,
        };
        if !value.is_empty() {
            *slot = Some(value.to_string());
        }
    }
}

fn parse_records(packet: &[u8]) -> Option<Vec<PartialDevice>> {
    let records = read_records(packet)?;
    let mut devices: Vec<PartialDevice> = Vec::new();
    let mut addrs: HashMap<String, Ipv4Addr> = HashMap::new();

    fn entry<'d>(devices: &'d mut Vec<PartialDevice>, instance: &str) -> &'d mut PartialDevice {
        let found = devices
            .iter()
            .position(|d| d.instance.eq_ignore_ascii_case(instance));
        let idx = found.unwrap_or_else(|| {
            devices.push(PartialDevice {
                instance: instance.to_string(),
                ..Default::default()
            });
            devices.len() - 1
        });
        &mut devices[idx]
    }

    for r in &records {
        match r.rtype {
            TYPE_PTR if r.name.eq_ignore_ascii_case(SERVICE) => {
                let (instance, _) = read_name(packet, r.rdata_at)?;
                if is_cast_instance(&instance) {
                    entry(&mut devices, &instance);
                }
            }
            TYPE_SRV if is_cast_instance(&r.name) => {
                let port = read_u16(r.rdata, 4)?;
                let (target, _) = read_name(packet, r.rdata_at + 6)?;
                let device = entry(&mut devices, &r.name);
                device.port = Some(port);
                device.target = Some(target);
            }
            TYPE_TXT if is_cast_instance(&r.name) => {
                parse_txt(r.rdata, entry(&mut devices, &r.name));
            }
            TYPE_A if r.rdata.len() == 4 => {
                let addr = Ipv4Addr::new(r.rdata[0], r.rdata[1], r.rdata[2], r.rdata[3]);
                addrs.insert(r.name.to_ascii_lowercase(), addr);
            }
            _ => {}
        }
    }

    for device in &mut devices {
        if let Some(target) = &device.target {
            device.addr = addrs.get(&target.to_ascii_lowercase()).copied();
        }
    }
    Some(devices)
}

pub fn parse_response(packet: &[u8]) -> Vec<PartialDevice> {
    parse_records(packet).unwrap_or_default()
}

pub fn merge(parts: Vec<PartialDevice>, sources: &HashMap<String, IpAddr>) -> Vec<CastDeviceInfo> {
    let mut by_instance: Vec<PartialDevice> = Vec::new();
    for part in parts {
        match by_instance
            .iter_mut()
            .find(|d| d.instance.eq_ignore_ascii_case(&part.instance))
        {
            Some(existing) => existing.absorb(part),
            None => by_instance.push(part),
        }
    }

    let target_addrs: HashMap<String, Ipv4Addr> = by_instance
        .iter()
        .filter_map(|d| Some((d.target.as_ref()?.to_ascii_lowercase(), d.addr?)))
        .collect();

    let mut devices: Vec<CastDeviceInfo> = Vec::new();
    for part in by_instance {
        let Some(id) = part.id else { continue };
        if devices.iter().any(|d| d.id == id) {
            continue;
        }
        let resolved = part.addr.or_else(|| {
            let target = part.target.as_ref()?.to_ascii_lowercase();
            target_addrs.get(&target).copied()
        });
        let host = match resolved {
            Some(addr) => IpAddr::V4(addr),
            None => match sources.get(&part.instance) {
                Some(addr) => *addr,
                None => continue,
            },
        };
        let name = part.name.unwrap_or_else(|| instance_label(&part.instance));
        devices.push(CastDeviceInfo {
            id,
            name,
            model: part.model,
            host,
            port: part.port.unwrap_or(DEFAULT_PORT),
        });
    }
    devices.sort_by_key(|d| d.name.to_lowercase());
    devices
}

fn usable_ipv4(interfaces: impl IntoIterator<Item = (Ipv4Addr, libc::c_uint)>) -> Vec<Ipv4Addr> {
    let wanted = libc::IFF_UP as libc::c_uint;
    let loopback = libc::IFF_LOOPBACK as libc::c_uint;
    let mut out: Vec<Ipv4Addr> = Vec::new();
    for (addr, flags) in interfaces {
        let usable = flags & wanted != 0 && flags & loopback == 0 && !addr.is_loopback();
        if usable && !out.contains(&addr) {
            out.push(addr);
        }
    }
    out
}

fn ipv4_interface_addrs() -> Vec<Ipv4Addr> {
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        log::warn!(
            "[cast] listing network interfaces failed: {}",
            std::io::Error::last_os_error()
        );
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut cur = head;
    while !cur.is_null() {
        let ifa = unsafe { &*cur };
        if !ifa.ifa_addr.is_null()
            && unsafe { (*ifa.ifa_addr).sa_family } as libc::c_int == libc::AF_INET
        {
            let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
            let addr = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
            found.push((addr, ifa.ifa_flags));
        }
        cur = ifa.ifa_next;
    }
    unsafe { libc::freeifaddrs(head) };
    usable_ipv4(found)
}

fn set_multicast_if(socket: &UdpSocket, iface: Ipv4Addr) -> std::io::Result<()> {
    if iface.is_unspecified() {
        return Ok(());
    }
    let addr = libc::in_addr {
        s_addr: u32::from(iface).to_be(),
    };
    let rc = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_IP,
            libc::IP_MULTICAST_IF,
            &addr as *const libc::in_addr as *const libc::c_void,
            std::mem::size_of::<libc::in_addr>() as libc::socklen_t,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn query_socket(iface: Ipv4Addr) -> std::io::Result<UdpSocket> {
    let socket = UdpSocket::bind((iface, 0))?;
    socket.set_multicast_ttl_v4(255)?;
    set_multicast_if(&socket, iface)?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

/// A UDP socket other programs can bind as well, as avahi and
/// systemd-resolved do with 5353.
fn bind_shared(addr: SocketAddrV4) -> std::io::Result<UdpSocket> {
    bind_reusable(addr, &[libc::SO_REUSEADDR, libc::SO_REUSEPORT])
}

fn bind_reusable(addr: SocketAddrV4, options: &[libc::c_int]) -> std::io::Result<UdpSocket> {
    let fd = unsafe {
        libc::socket(
            libc::AF_INET,
            libc::SOCK_DGRAM | libc::SOCK_CLOEXEC,
            libc::IPPROTO_UDP,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let socket = unsafe { UdpSocket::from_raw_fd(fd) };
    let on: libc::c_int = 1;
    for &option in options {
        let rc = unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                option,
                &on as *const libc::c_int as *const libc::c_void,
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        if rc != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    let sin = libc::sockaddr_in {
        sin_family: libc::AF_INET as libc::sa_family_t,
        sin_port: addr.port().to_be(),
        sin_addr: libc::in_addr {
            s_addr: u32::from(*addr.ip()).to_be(),
        },
        sin_zero: [0; 8],
    };
    let rc = unsafe {
        libc::bind(
            fd,
            &sin as *const libc::sockaddr_in as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    socket.set_nonblocking(true)?;
    Ok(socket)
}

/// Bound to 5353 and joined to the mDNS group: receives answers sent by
/// multicast, which some receivers send only to a query from this port.
fn mdns_listener(ifaces: &[Ipv4Addr]) -> std::io::Result<UdpSocket> {
    listener_on(MDNS_ADDR.port(), ifaces)
}

/// Bound to the group address, not 0.0.0.0: unicast to 5353 is for avahi
/// and the like, and still reaches them while SONE scans.
fn listener_on(port: u16, ifaces: &[Ipv4Addr]) -> std::io::Result<UdpSocket> {
    let socket = bind_shared(SocketAddrV4::new(*MDNS_ADDR.ip(), port))?;
    socket.set_multicast_ttl_v4(255)?;
    let mut joined = 0;
    for iface in ifaces {
        match socket.join_multicast_v4(MDNS_ADDR.ip(), iface) {
            Ok(()) => joined += 1,
            Err(e) => log::debug!("[cast] joining mDNS on {iface} failed: {e}"),
        }
    }
    if joined == 0 {
        return Err(std::io::Error::other(
            "joined the mDNS group on no interface",
        ));
    }
    Ok(socket)
}

/// Sends a standard query from 5353 out of each interface.
fn query_from_listener(listener: &UdpSocket, ifaces: &[Ipv4Addr], query: &[u8]) {
    for &iface in ifaces {
        let sent =
            set_multicast_if(listener, iface).and_then(|()| listener.send_to(query, MDNS_ADDR));
        if let Err(e) = sent {
            log::debug!("[cast] mDNS query on {iface} failed: {e}");
        }
    }
}

pub fn discover(timeout: Duration) -> Vec<CastDeviceInfo> {
    let mut ifaces = ipv4_interface_addrs();
    if ifaces.is_empty() {
        ifaces.push(Ipv4Addr::UNSPECIFIED);
    }
    let sockets: Vec<UdpSocket> = ifaces
        .iter()
        .filter_map(|&iface| match query_socket(iface) {
            Ok(s) => Some(s),
            Err(e) => {
                log::warn!("[cast] discovery socket on {iface} failed: {e}");
                None
            }
        })
        .collect();
    let listener = match mdns_listener(&ifaces) {
        Ok(listener) => Some(listener),
        Err(e) => {
            log::warn!("[cast] can't listen on mDNS port 5353 ({e}); unicast answers only");
            None
        }
    };
    if sockets.is_empty() && listener.is_none() {
        return Vec::new();
    }
    collect(
        &sockets,
        listener.as_ref().map(|l| (l, ifaces.as_slice())),
        timeout,
    )
}

/// Queries from every socket until `timeout`, gathering the answers that
/// arrive on any of them.
fn collect(
    sockets: &[UdpSocket],
    listener: Option<(&UdpSocket, &[Ipv4Addr])>,
    timeout: Duration,
) -> Vec<CastDeviceInfo> {
    let query = build_query();
    let deadline = Instant::now() + timeout;
    let mut next_query = Instant::now();
    let mut collector = Collector::default();
    let mut buf = [0u8; 9000];
    let receivers: Vec<&UdpSocket> = sockets.iter().chain(listener.map(|(l, _)| l)).collect();

    while Instant::now() < deadline {
        if Instant::now() >= next_query {
            for socket in sockets {
                if let Err(e) = socket.send_to(&query, MDNS_ADDR) {
                    log::debug!("[cast] discovery query failed: {e}");
                }
            }
            if let Some((listener, ifaces)) = listener {
                query_from_listener(listener, ifaces, &query);
            }
            next_query = Instant::now() + QUERY_INTERVAL;
        }
        let mut received = false;
        for socket in &receivers {
            for _ in 0..MAX_PACKETS_PER_PASS {
                if Instant::now() >= deadline {
                    break;
                }
                let Ok((len, from)) = socket.recv_from(&mut buf) else {
                    break;
                };
                received = true;
                if !collector.is_full() {
                    collector.accept(parse_response(&buf[..len]), from.ip());
                }
            }
        }
        if !received {
            std::thread::sleep(RECV_POLL);
        }
    }
    merge(collector.parts, &collector.sources)
}

#[derive(Default)]
struct Collector {
    parts: Vec<PartialDevice>,
    sources: HashMap<String, IpAddr>,
}

impl Collector {
    fn is_full(&self) -> bool {
        self.parts.len() >= MAX_PARTS
    }

    fn accept(&mut self, parts: Vec<PartialDevice>, from: IpAddr) -> bool {
        for part in parts {
            if self.is_full() {
                return false;
            }
            self.sources.insert(part.instance.clone(), from);
            self.parts.push(part);
        }
        !self.is_full()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INSTANCE: &str = "Chromecast-123._googlecast._tcp.local";

    fn encode_name(name: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for label in name.split('.') {
            out.push(label.len() as u8);
            out.extend_from_slice(label.as_bytes());
        }
        out.push(0);
        out
    }

    fn pointer(offset: usize) -> Vec<u8> {
        vec![0xC0 | (offset >> 8) as u8, offset as u8]
    }

    struct Packet {
        buf: Vec<u8>,
        answers: u16,
        additionals: u16,
        in_additional: bool,
    }

    impl Packet {
        fn new() -> Self {
            Packet {
                buf: vec![0, 0, 0x84, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                answers: 0,
                additionals: 0,
                in_additional: false,
            }
        }

        fn additional(&mut self) {
            self.in_additional = true;
        }

        fn record(&mut self, owner: &[u8], rtype: u16, rdata: &[u8]) -> usize {
            self.buf.extend_from_slice(owner);
            self.buf.extend_from_slice(&rtype.to_be_bytes());
            self.buf.extend_from_slice(&0x8001u16.to_be_bytes());
            self.buf.extend_from_slice(&120u32.to_be_bytes());
            self.buf
                .extend_from_slice(&(rdata.len() as u16).to_be_bytes());
            let offset = self.buf.len();
            self.buf.extend_from_slice(rdata);
            if self.in_additional {
                self.additionals += 1;
            } else {
                self.answers += 1;
            }
            offset
        }

        fn finish(mut self) -> Vec<u8> {
            self.buf[6..8].copy_from_slice(&self.answers.to_be_bytes());
            self.buf[10..12].copy_from_slice(&self.additionals.to_be_bytes());
            self.buf
        }
    }

    fn srv_rdata(port: u16, target: &[u8]) -> Vec<u8> {
        let mut out = vec![0, 0, 0, 0];
        out.extend_from_slice(&port.to_be_bytes());
        out.extend_from_slice(target);
        out
    }

    fn txt_rdata(entries: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for e in entries {
            out.push(e.len() as u8);
            out.extend_from_slice(e.as_bytes());
        }
        out
    }

    fn device_packet(compressed: bool, with_a: bool) -> Vec<u8> {
        let mut p = Packet::new();
        let instance_at = p.record(&encode_name(SERVICE), 12, &encode_name(INSTANCE));
        p.additional();
        let owner = if compressed {
            pointer(instance_at)
        } else {
            encode_name(INSTANCE)
        };
        p.record(&owner, 33, &srv_rdata(8009, &encode_name("abc.local")));
        p.record(
            &owner,
            16,
            &txt_rdata(&["id=123", "cd=XYZ", "md=Chromecast", "fn=Living Room TV"]),
        );
        if with_a {
            p.record(&encode_name("abc.local"), 1, &[192, 168, 1, 50]);
        }
        p.finish()
    }

    fn living_room(host: IpAddr) -> CastDeviceInfo {
        CastDeviceInfo {
            id: "123".into(),
            name: "Living Room TV".into(),
            model: Some("Chromecast".into()),
            host,
            port: 8009,
        }
    }

    #[test]
    fn parses_ptr_srv_txt_a() {
        let parts = parse_response(&device_packet(false, true));
        let devices = merge(parts, &HashMap::new());
        assert_eq!(
            devices,
            vec![living_room(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)))]
        );
    }

    #[test]
    fn follows_name_compression() {
        let parts = parse_response(&device_packet(true, true));
        let devices = merge(parts, &HashMap::new());
        assert_eq!(
            devices,
            vec![living_room(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)))]
        );
    }

    #[test]
    fn falls_back_to_source_address() {
        let parts = parse_response(&device_packet(false, false));
        let source = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 7));
        let sources = HashMap::from([(INSTANCE.to_string(), source)]);
        assert_eq!(merge(parts, &sources), vec![living_room(source)]);
    }

    #[test]
    fn ignores_other_services() {
        let mut p = Packet::new();
        p.record(
            &encode_name("_spotify-connect._tcp.local"),
            12,
            &encode_name("Speaker._spotify-connect._tcp.local"),
        );
        p.additional();
        p.record(
            &encode_name("Speaker._spotify-connect._tcp.local"),
            16,
            &txt_rdata(&["id=999", "fn=Speaker"]),
        );
        let parts = parse_response(&p.finish());
        assert!(parts.is_empty());
        assert!(merge(parts, &HashMap::new()).is_empty());
    }

    #[test]
    fn malformed_packet_yields_nothing() {
        let packet = device_packet(true, true);
        for len in 0..packet.len() {
            assert!(parse_response(&packet[..len]).is_empty(), "len {len}");
        }
        let mut looping = Packet::new();
        looping.buf.extend_from_slice(&pointer(12));
        looping
            .buf
            .extend_from_slice(&[0, 12, 0, 1, 0, 0, 0, 0, 0, 0]);
        looping.answers = 1;
        assert!(parse_response(&looping.finish()).is_empty());
    }

    #[test]
    fn query_is_ptr_for_googlecast() {
        let query = build_query();
        let qname = encode_name(SERVICE);
        assert_eq!(&query[4..6], &[0, 1]);
        assert_eq!(&query[12..12 + qname.len()], qname.as_slice());
        assert!(qname.windows(12).any(|w| w == b"\x0b_googlecast"));
        let tail = &query[12 + qname.len()..];
        assert_eq!(tail, &[0, 12, 0, 1]);
    }

    #[test]
    fn interface_list_skips_loopback_and_down() {
        let up = (libc::IFF_UP | libc::IFF_MULTICAST) as libc::c_uint;
        let lo = (libc::IFF_UP | libc::IFF_LOOPBACK) as libc::c_uint;
        let lan = Ipv4Addr::new(192, 168, 1, 10);
        let vpn = Ipv4Addr::new(10, 8, 0, 2);
        let link_local = Ipv4Addr::new(169, 254, 3, 4);
        let addrs = usable_ipv4([
            (Ipv4Addr::LOCALHOST, lo),
            (lan, up),
            (Ipv4Addr::new(172, 17, 0, 1), 0),
            (vpn, up),
            (lan, up),
            (Ipv4Addr::new(127, 0, 0, 2), up),
            (link_local, up),
        ]);
        assert_eq!(addrs, vec![lan, vpn, link_local]);
    }

    #[test]
    fn the_mdns_port_can_be_shared() {
        let port = UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port);
        let first = bind_shared(addr).unwrap();
        let second = bind_shared(addr).expect("a second program binds the same port");
        assert_eq!(first.local_addr().unwrap().port(), port);
        assert_eq!(second.local_addr().unwrap().port(), port);
    }

    fn free_port() -> u16 {
        UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    /// Sends to the mDNS group on `port`, over loopback.
    fn group_sender() -> UdpSocket {
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        set_multicast_if(&sender, Ipv4Addr::LOCALHOST).unwrap();
        sender
    }

    fn drain(socket: &UdpSocket) -> Vec<Vec<u8>> {
        let mut buf = [0u8; 64];
        std::iter::from_fn(|| socket.recv(&mut buf).ok().map(|n| buf[..n].to_vec())).collect()
    }

    #[test]
    fn the_listener_hears_multicast_and_leaves_unicast_to_others() {
        let port = free_port();
        // avahi runs as another user: it shares the port, not a reuseport group.
        let avahi = bind_reusable(
            SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port),
            &[libc::SO_REUSEADDR],
        )
        .unwrap();
        let listener = listener_on(port, &[Ipv4Addr::LOCALHOST]).unwrap();
        let sender = group_sender();
        for _ in 0..20 {
            sender.send_to(b"u", (Ipv4Addr::LOCALHOST, port)).unwrap();
        }
        sender
            .send_to(b"m", SocketAddrV4::new(*MDNS_ADDR.ip(), port))
            .unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(drain(&listener), vec![b"m".to_vec()]);
        let to_avahi = drain(&avahi);
        assert_eq!(to_avahi.iter().filter(|d| d.as_slice() == b"u").count(), 20);
    }

    #[test]
    fn answers_on_the_listener_are_collected() {
        let port = free_port();
        let listener = listener_on(port, &[Ipv4Addr::LOCALHOST]).unwrap();
        group_sender()
            .send_to(
                &device_packet(false, true),
                SocketAddrV4::new(*MDNS_ADDR.ip(), port),
            )
            .unwrap();
        let devices = collect(&[], Some((&listener, &[])), Duration::from_millis(300));
        assert_eq!(
            devices,
            vec![living_room(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)))]
        );
    }

    #[test]
    fn collector_stops_at_part_cap() {
        let from = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 9));
        let batch = |start: usize| -> Vec<PartialDevice> {
            (start..start + 100)
                .map(|i| PartialDevice {
                    instance: format!("Device-{i}.{SERVICE}"),
                    ..Default::default()
                })
                .collect()
        };
        let mut collector = Collector::default();
        let mut accepted = 0;
        for round in 0..10 {
            if collector.accept(batch(round * 100), from) {
                accepted += 1;
            }
        }
        assert_eq!(accepted, 5);
        assert!(collector.is_full());
        assert_eq!(collector.parts.len(), MAX_PARTS);
        assert_eq!(collector.sources.len(), MAX_PARTS);
        assert!(!collector.accept(batch(5000), from));
        assert_eq!(collector.parts.len(), MAX_PARTS);
    }
}
