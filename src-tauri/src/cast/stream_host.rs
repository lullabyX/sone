//! Names for this computer in the stream URL, for receivers that refuse an IP
//! literal: those running the receiver page in Android WebView block an http
//! `<audio>` source whose host is an IP address before connecting to it.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};

pub trait Resolver: Send + Sync {
    /// The name the system resolver gives `ip`.
    fn name_of(&self, ip: Ipv4Addr) -> Option<String>;
    /// The IPv4 addresses the system resolver gives `name`.
    fn ipv4_of(&self, name: &str) -> Vec<Ipv4Addr>;
}

/// The host each device last reached SONE through in place of the IP literal,
/// for this run of the app.
pub struct StreamHosts {
    working: Mutex<HashMap<String, (IpAddr, String)>>,
    resolver: Arc<dyn Resolver>,
}

impl Default for StreamHosts {
    fn default() -> Self {
        StreamHosts::new(Arc::new(SystemResolver))
    }
}

impl StreamHosts {
    pub fn new(resolver: Arc<dyn Resolver>) -> StreamHosts {
        StreamHosts {
            working: Mutex::default(),
            resolver,
        }
    }

    /// The host that worked for `device` while this computer was `local`.
    pub fn remembered(&self, device: &str, local: IpAddr) -> Option<String> {
        let working = self.working.lock().unwrap();
        working
            .get(device)
            .filter(|(at, _)| *at == local)
            .map(|(_, host)| host.clone())
    }

    pub fn remember(&self, device: &str, local: IpAddr, host: &str) {
        self.working
            .lock()
            .unwrap()
            .insert(device.to_owned(), (local, host.to_owned()));
    }

    /// Forgets `host` for `device`, if it is the one remembered.
    pub fn forget(&self, device: &str, host: &str) {
        let mut working = self.working.lock().unwrap();
        if working.get(device).is_some_and(|(_, known)| known == host) {
            working.remove(device);
        }
    }

    /// Every host to try for `local`, best first: the remembered one, the IP
    /// literal, then names checked here to lead back to `local`. Names are
    /// looked up only when asked for.
    pub fn walk(&self, device: &str, local: IpAddr) -> HostWalk {
        let remembered = self.remembered(device, local);
        HostWalk {
            first: remembered.iter().cloned().chain([literal(local)]).collect(),
            names: Names {
                resolver: Arc::clone(&self.resolver),
                local: match local {
                    IpAddr::V4(ip) => Some(ip),
                    IpAddr::V6(_) => None,
                },
                stage: 0,
                tried: remembered.into_iter().collect(),
                until: None,
            },
        }
    }
}

pub struct HostWalk {
    first: std::collections::VecDeque<String>,
    names: Names,
}

impl HostWalk {
    /// The next host, with no lookup started at or after `until`.
    pub fn next_until(&mut self, until: std::time::Instant) -> Option<String> {
        self.names.until = Some(until);
        self.next()
    }
}

impl Iterator for HostWalk {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        self.first.pop_front().or_else(|| self.names.next())
    }
}

pub fn literal(local: IpAddr) -> String {
    match local {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => format!("[{ip}]"),
    }
}

struct Names {
    resolver: Arc<dyn Resolver>,
    local: Option<Ipv4Addr>,
    stage: u8,
    tried: Vec<String>,
    until: Option<std::time::Instant>,
}

impl Iterator for Names {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        let local = self.local?;
        while self.stage < 3 {
            if self
                .until
                .is_some_and(|until| std::time::Instant::now() >= until)
            {
                return None;
            }
            self.stage += 1;
            let name = match self.stage {
                1 => self
                    .resolver
                    .name_of(local)
                    .and_then(|name| network_name(&name)),
                2 => Some(format!("{}.sslip.io", dashed(local))),
                _ => Some(format!("{}.nip.io", dashed(local))),
            };
            let Some(name) = name else {
                continue;
            };
            if self.tried.contains(&name) {
                continue;
            }
            let addresses = self.resolver.ipv4_of(&name);
            if addresses.is_empty() || addresses.iter().any(|ip| *ip != local) {
                log::debug!("[cast] {name} does not lead to {local} here ({addresses:?}); skipped");
                continue;
            }
            self.tried.push(name.clone());
            return Some(name);
        }
        None
    }
}

fn dashed(ip: Ipv4Addr) -> String {
    ip.to_string().replace('.', "-")
}

fn is_dns_name(name: &str) -> bool {
    !name.is_empty()
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// A name the network's DNS gives this computer. A bare hostname comes from
/// this computer itself, not the network, and devices don't search domains.
fn network_name(name: &str) -> Option<String> {
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    (name.contains('.') && !name.ends_with(".local") && is_dns_name(&name)).then_some(name)
}

pub struct SystemResolver;

impl Resolver for SystemResolver {
    fn name_of(&self, ip: Ipv4Addr) -> Option<String> {
        within_timeout(move || reverse_lookup(ip))
    }

    fn ipv4_of(&self, name: &str) -> Vec<Ipv4Addr> {
        use std::net::ToSocketAddrs;
        let target = format!("{name}:0");
        within_timeout(move || {
            let addresses = target.to_socket_addrs().ok()?;
            Some(
                addresses
                    .filter_map(|addr| match addr.ip() {
                        IpAddr::V4(ip) => Some(ip),
                        IpAddr::V6(_) => None,
                    })
                    .collect(),
            )
        })
        .unwrap_or_default()
    }
}

const LOOKUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

/// Runs a resolver call on a thread of its own: getaddrinfo can't be cancelled,
/// so one that overruns is left to finish unheard.
fn within_timeout<T: Send + 'static>(
    lookup: impl FnOnce() -> Option<T> + Send + 'static,
) -> Option<T> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    std::thread::Builder::new()
        .name("cast-lookup".into())
        .spawn(move || {
            let _ = tx.send(lookup());
        })
        .ok()?;
    rx.recv_timeout(LOOKUP_TIMEOUT).ok().flatten()
}

fn reverse_lookup(ip: Ipv4Addr) -> Option<String> {
    let addr = libc::sockaddr_in {
        sin_family: libc::AF_INET as libc::sa_family_t,
        sin_port: 0,
        sin_addr: libc::in_addr {
            s_addr: u32::from(ip).to_be(),
        },
        sin_zero: [0; 8],
    };
    let mut host = [0 as libc::c_char; libc::NI_MAXHOST as usize];
    // SAFETY: `addr` is a valid sockaddr_in of the given length, and `host` is
    // a writable buffer of the given length that getnameinfo NUL-terminates.
    let rc = unsafe {
        libc::getnameinfo(
            (&addr as *const libc::sockaddr_in).cast(),
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
            host.as_mut_ptr(),
            host.len() as libc::socklen_t,
            std::ptr::null_mut(),
            0,
            libc::NI_NAMEREQD,
        )
    };
    if rc != 0 {
        return None;
    }
    // SAFETY: getnameinfo succeeded, so `host` holds a NUL-terminated string.
    let name = unsafe { std::ffi::CStr::from_ptr(host.as_ptr()) };
    name.to_str().ok().map(str::to_owned)
}

#[cfg(test)]
pub mod fake {
    use super::*;

    /// Answers from fixed tables, and records every name asked about.
    #[derive(Default)]
    pub struct FakeResolver {
        pub reverse: Option<String>,
        pub names: HashMap<String, Vec<Ipv4Addr>>,
        pub asked: Mutex<Vec<String>>,
        /// How long each answer takes.
        pub delay: std::time::Duration,
    }

    impl FakeResolver {
        pub fn resolving(mut self, name: &str, ip: Ipv4Addr) -> FakeResolver {
            self.names.entry(name.to_owned()).or_default().push(ip);
            self
        }
    }

    impl Resolver for FakeResolver {
        fn name_of(&self, ip: Ipv4Addr) -> Option<String> {
            self.asked.lock().unwrap().push(format!("reverse {ip}"));
            std::thread::sleep(self.delay);
            self.reverse.clone()
        }

        fn ipv4_of(&self, name: &str) -> Vec<Ipv4Addr> {
            self.asked.lock().unwrap().push(name.to_owned());
            std::thread::sleep(self.delay);
            self.names.get(name).cloned().unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeResolver;
    use super::*;

    const LAN: Ipv4Addr = Ipv4Addr::new(192, 168, 0, 150);
    const DOCKER: Ipv4Addr = Ipv4Addr::new(172, 17, 0, 1);

    /// `studio.local` resolves too, as Avahi publishes it.
    fn everything_resolves() -> FakeResolver {
        FakeResolver {
            reverse: Some("studio.lan.".into()),
            ..FakeResolver::default()
        }
        .resolving("studio.lan", LAN)
        .resolving("studio.local", LAN)
        .resolving("192-168-0-150.sslip.io", LAN)
        .resolving("192-168-0-150.nip.io", LAN)
    }

    fn walk(resolver: FakeResolver, device: &str) -> Vec<String> {
        StreamHosts::new(Arc::new(resolver))
            .walk(device, IpAddr::V4(LAN))
            .collect()
    }

    #[test]
    fn literal_then_the_network_name_then_public_ones() {
        assert_eq!(
            walk(everything_resolves(), "d"),
            [
                "192.168.0.150",
                "studio.lan",
                "192-168-0-150.sslip.io",
                "192-168-0-150.nip.io"
            ]
        );
    }

    #[test]
    fn the_literal_is_offered_before_any_lookup() {
        let fake = Arc::new(everything_resolves());
        let hosts = StreamHosts::new(Arc::clone(&fake) as Arc<dyn Resolver>);
        let mut walk = hosts.walk("d", IpAddr::V4(LAN));
        assert_eq!(walk.next().as_deref(), Some("192.168.0.150"));
        assert!(fake.asked.lock().unwrap().is_empty());
        assert_eq!(walk.next().as_deref(), Some("studio.lan"));
        assert!(!fake
            .asked
            .lock()
            .unwrap()
            .contains(&"192-168-0-150.sslip.io".to_owned()));
    }

    #[test]
    fn the_mdns_name_is_never_looked_up() {
        let fake = Arc::new(everything_resolves());
        let hosts = StreamHosts::new(Arc::clone(&fake) as Arc<dyn Resolver>);
        hosts.walk("d", IpAddr::V4(LAN)).for_each(drop);
        let asked = fake.asked.lock().unwrap();
        assert!(
            asked.iter().all(|name| !name.ends_with(".local")),
            "{asked:?}"
        );
    }

    #[test]
    fn names_leading_elsewhere_or_nowhere_are_skipped() {
        let resolver = FakeResolver {
            reverse: Some("studio.lan".into()),
            ..FakeResolver::default()
        }
        .resolving("studio.lan", DOCKER)
        .resolving("192-168-0-150.sslip.io", LAN)
        .resolving("192-168-0-150.sslip.io", DOCKER)
        .resolving("192-168-0-150.nip.io", LAN);
        assert_eq!(
            walk(resolver, "d"),
            ["192.168.0.150", "192-168-0-150.nip.io"],
            "a name that also gives another address may send the device there"
        );
    }

    #[test]
    fn a_bare_or_mdns_reverse_name_is_not_a_network_name() {
        for reverse in ["studio", "studio.local", "bad name.lan", "-x.lan"] {
            let resolver = FakeResolver {
                reverse: Some(reverse.into()),
                ..FakeResolver::default()
            }
            .resolving(reverse, LAN);
            assert_eq!(walk(resolver, "d"), ["192.168.0.150"], "{reverse}");
        }
    }

    #[test]
    fn remembered_host_comes_first_and_only_once() {
        let hosts = StreamHosts::new(Arc::new(everything_resolves()));
        hosts.remember("d", IpAddr::V4(LAN), "192-168-0-150.sslip.io");
        let walk: Vec<String> = hosts.walk("d", IpAddr::V4(LAN)).collect();
        assert_eq!(
            walk,
            [
                "192-168-0-150.sslip.io",
                "192.168.0.150",
                "studio.lan",
                "192-168-0-150.nip.io"
            ]
        );
        assert_eq!(
            hosts.walk("other", IpAddr::V4(LAN)).next().as_deref(),
            Some("192.168.0.150"),
            "remembered per device"
        );
        assert_eq!(
            hosts
                .walk("d", IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)))
                .next()
                .as_deref(),
            Some("10.0.0.2"),
            "a host remembered for another address of this computer is not used"
        );
    }

    #[test]
    fn forget_drops_only_the_remembered_host() {
        let hosts = StreamHosts::new(Arc::new(FakeResolver::default()));
        let lan = IpAddr::V4(LAN);
        hosts.remember("d", lan, "studio.lan");
        hosts.forget("d", "192.168.0.150");
        assert_eq!(hosts.remembered("d", lan).as_deref(), Some("studio.lan"));
        hosts.forget("d", "studio.lan");
        assert_eq!(hosts.remembered("d", lan), None);
    }

    #[test]
    fn no_name_is_looked_up_past_the_deadline() {
        let resolver = Arc::new(
            FakeResolver {
                reverse: Some("studio.lan".into()),
                delay: std::time::Duration::from_millis(100),
                ..FakeResolver::default()
            }
            .resolving("192-168-0-150.sslip.io", LAN),
        );
        let hosts = StreamHosts::new(Arc::clone(&resolver) as _);
        let mut walk = hosts.walk("d", IpAddr::V4(LAN));
        assert_eq!(walk.next().as_deref(), Some("192.168.0.150"));
        let until = std::time::Instant::now() + std::time::Duration::from_millis(150);
        assert_eq!(walk.next_until(until), None);
        assert_eq!(
            *resolver.asked.lock().unwrap(),
            ["reverse 192.168.0.150", "studio.lan"]
        );
    }

    #[test]
    fn ipv6_gets_only_the_literal() {
        let hosts = StreamHosts::new(Arc::new(everything_resolves()));
        let walk: Vec<String> = hosts.walk("d", "fd00::5".parse().unwrap()).collect();
        assert_eq!(walk, ["[fd00::5]"]);
    }

    #[test]
    fn system_resolver_answers_loopback() {
        assert_eq!(SystemResolver.ipv4_of("localhost"), [Ipv4Addr::LOCALHOST]);
        assert!(SystemResolver.ipv4_of("nothing.invalid").is_empty());
    }
}
