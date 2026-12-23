//! Waking a sleeping machine over the LAN (FL23): what this machine
//! announces so another can wake it, and the magic packet it sends for
//! another that sleeps on its own network. A Wake-on-LAN packet crosses no
//! router, so it is always sent from an awake machine on the sleeper's
//! subnet (`super::sync::wake` picks which).
//!
//! **What it announces** (`detect`): the hardware addresses of the
//! interfaces that can wake it, each with its subnets, and the subnets of
//! its LAN interfaces. On Linux that is every wired interface `ethtool`
//! shows Wake-on `g` for, or cannot read (it needs root on most systems, so
//! the interface is listed unverified), and every Wi-Fi one, unverified;
//! interfaces Linux gives no device (bridges, veth, tunnels, a tailnet) are
//! no LAN. Elsewhere only the primary interface, unverified. The addresses
//! only ever go into the sealed announcement: nothing here logs or prints
//! one.
//!
//! **What it sends** (`send`): the magic packet for an address, to the
//! broadcast address of one subnet of its own, from its own address on it,
//! and to the limited broadcast from the same address. The destination is
//! computed here from the subnet, never named by the command.

use crate::features::Probe;
use gruntas_client::presence::{self, MAX_SUBNETS, MAX_WAKE, WakeInterface};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

/// How often the daemon looks at its interfaces again: a laptop that moves
/// networks announces the new one within this.
pub const EVERY: Duration = Duration::from_secs(5 * 60);

/// The UDP port a magic packet is sent to (the discard port, as usual).
pub const PORT: u16 = 9;

/// What a machine announces of its network (`detect`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lan {
    /// The interfaces a magic packet can wake it by.
    pub wake: Vec<WakeInterface>,
    /// The subnets of its LAN interfaces.
    pub subnets: Vec<String>,
}

/// What the interface probes look at: the machine itself, or a test's.
pub trait Net {
    fn os(&self) -> &str;
    /// Every interface's IPv4 addresses, loopback left out: its name, the
    /// address and its prefix length.
    fn addresses(&self) -> Vec<(String, Ipv4Addr, u8)>;
    /// An interface's hardware address, as the OS prints it.
    fn mac(&self, interface: &str) -> Option<String>;
    /// Linux: whether the interface is a Wi-Fi one (`Some(true)`) or a
    /// wired one (`Some(false)`) of a device, and none for a virtual one.
    fn hardware(&self, interface: &str) -> Option<bool>;
    /// What `ethtool <interface>` prints, where it runs.
    fn ethtool(&self, interface: &str) -> Option<String>;
    /// Elsewhere than Linux: the interface the default route leaves by.
    fn primary(&self) -> Option<String>;
}

/// A socket a magic packet is sent through: a test's captures it.
pub trait Socket {
    /// `packet` broadcast to `to`, from the local address `from`.
    fn broadcast(&self, from: Ipv4Addr, to: SocketAddrV4, packet: &[u8]) -> std::io::Result<()>;
}

/// The two together, which a host's `wake` command runs against.
pub trait Wire: Net + Socket + Send + Sync {}
impl<T: Net + Socket + Send + Sync> Wire for T {}

/// Whether an interface of this name may be a LAN one: a plain name, and
/// not one a container or a VM host makes (`mdns::virtual_bridge`).
fn lan_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':' | b'@'))
        && !crate::sync::mdns::virtual_bridge(name)
}

/// `a.b.c.d/n`: the network `ip` is in, if it is a subnet a LAN can be.
fn network(ip: Ipv4Addr, bits: u8) -> Option<String> {
    if ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
    {
        return None;
    }
    let net = Ipv4Addr::from(u32::from(ip) & presence::prefix_mask(bits));
    presence::subnet_of(&format!("{net}/{bits}")).map(|_| format!("{net}/{bits}"))
}

/// Whether `ethtool`'s output says the interface wakes on a magic packet:
/// `Some(false)` when it cannot, or reads as off; none where the setting is
/// not shown, which is what a user without root gets.
fn wakes_on_magic(ethtool: &str) -> Option<bool> {
    let value = |key: &str| {
        ethtool
            .lines()
            .find_map(|l| l.trim().strip_prefix(key))
            .map(str::trim)
    };
    const FLAGS: &str = "pumbagsfdo";
    if value("Supports Wake-on:")
        .filter(|v| !v.is_empty() && v.chars().all(|c| FLAGS.contains(c)))
        .is_some_and(|v| !v.contains('g'))
    {
        return Some(false);
    }
    value("Wake-on:")
        .filter(|v| !v.is_empty() && v.chars().all(|c| FLAGS.contains(c)))
        .map(|v| v.contains('g'))
}

/// The LAN interfaces `net` shows: each one's name, its subnets (sorted)
/// and whether it is a Wi-Fi one. On Linux the interfaces of a device; where
/// that is not known, the primary one alone.
fn interfaces(net: &dyn Net) -> Vec<(String, Vec<String>, bool)> {
    let linux = net.os() == "linux";
    let primary = if linux { None } else { net.primary() };
    // An interface's subnets, in the order the OS lists them.
    let mut names: Vec<(String, Vec<String>)> = Vec::new();
    for (name, ip, bits) in net.addresses() {
        let Some(subnet) = network(ip, bits).filter(|_| lan_name(&name)) else {
            continue;
        };
        match names.iter_mut().find(|(n, _)| *n == name) {
            Some((_, subnets)) => subnets.push(subnet),
            None => names.push((name, vec![subnet])),
        }
    }
    names
        .into_iter()
        .filter_map(|(name, mut subnets)| {
            let wifi = if linux {
                net.hardware(&name)
            } else {
                (primary.as_deref() == Some(name.as_str())).then_some(false)
            }?;
            subnets.sort();
            subnets.dedup();
            Some((name, subnets, wifi))
        })
        .collect()
}

/// What `net` shows of this machine's network: the interfaces that can wake
/// it, and its subnets, at most `MAX_WAKE` and `MAX_SUBNETS`.
pub fn detect(net: &dyn Net) -> Lan {
    let linux = net.os() == "linux";
    let mut lan = Lan::default();
    for (name, subnets, wifi) in interfaces(net) {
        for s in &subnets {
            if !lan.subnets.contains(s) {
                lan.subnets.push(s.clone());
            }
        }
        let Some(mac) = net
            .mac(&name)
            .as_deref()
            .and_then(presence::mac_bytes)
            .map(presence::mac_text)
        else {
            continue;
        };
        // Wi-Fi and non-Linux interfaces are never verified; a wired Linux
        // one is, where ethtool shows its Wake-on setting.
        let on = if linux && !wifi {
            net.ethtool(&name).as_deref().and_then(wakes_on_magic)
        } else {
            None
        };
        if on == Some(false) {
            continue;
        }
        match lan.wake.iter_mut().find(|w| w.mac == mac) {
            Some(w) => {
                w.verified |= on == Some(true);
                for s in subnets {
                    if !w.subnets.contains(&s) {
                        w.subnets.push(s);
                    }
                }
            }
            None => lan.wake.push(WakeInterface {
                mac,
                subnets,
                verified: on == Some(true),
            }),
        }
    }
    lan.wake.truncate(MAX_WAKE);
    lan.subnets.truncate(MAX_SUBNETS);
    for w in &mut lan.wake {
        w.subnets.truncate(MAX_SUBNETS);
    }
    // Verified interfaces first: the ones a wake is tried by first.
    lan.wake.sort_by_key(|w| !w.verified);
    lan
}

/// Why a magic packet was not sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// None of this machine's interfaces is on the subnet.
    NoSuchSubnet,
    /// The packet could not be sent: the OS's words.
    Failed(String),
}

/// Sends the magic packet for `mac` on `subnet`, one of this machine's: to
/// the subnet's broadcast address and to the limited broadcast, from this
/// machine's address on it. Ok once either went.
pub fn send(net: &dyn Net, socket: &dyn Socket, mac: [u8; 6], subnet: &str) -> Result<(), Refused> {
    let (network, bits) = presence::subnet_of(subnet).ok_or(Refused::NoSuchSubnet)?;
    let from = net
        .addresses()
        .into_iter()
        .filter(|(name, _, _)| lan_name(name))
        .map(|(_, ip, _)| ip)
        .find(|ip| u32::from(*ip) & presence::prefix_mask(bits) == u32::from(network))
        .ok_or(Refused::NoSuchSubnet)?;
    let packet = presence::magic_packet(mac);
    let sent = [presence::broadcast_of(network, bits), Ipv4Addr::BROADCAST]
        .map(|to| socket.broadcast(from, SocketAddrV4::new(to, PORT), &packet));
    match sent {
        [Err(e), Err(_)] => Err(Refused::Failed(e.to_string())),
        _ => Ok(()),
    }
}

/// This machine's own subnets now, as `detect` finds them, without the
/// probes that read each interface's wake setting: what a machine asking
/// another to wake a third compares first.
pub fn subnets(net: &dyn Net) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for (_, subnets, _) in interfaces(net) {
        for s in subnets {
            if !all.contains(&s) {
                all.push(s);
            }
        }
    }
    all.truncate(MAX_SUBNETS);
    all
}

/// This machine, as the probes see it.
pub struct System;

impl System {
    fn sys(interface: &str, file: &str) -> Option<String> {
        std::fs::read_to_string(format!("/sys/class/net/{interface}/{file}"))
            .ok()
            .map(|s| s.trim().to_string())
    }
}

impl Net for System {
    fn os(&self) -> &str {
        std::env::consts::OS
    }

    fn addresses(&self) -> Vec<(String, Ipv4Addr, u8)> {
        if_addrs::get_if_addrs()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|i| match i.addr {
                if_addrs::IfAddr::V4(v4) if !v4.ip.is_loopback() => {
                    Some((i.name, v4.ip, u32::from(v4.netmask).count_ones() as u8))
                }
                _ => None,
            })
            .collect()
    }

    fn mac(&self, interface: &str) -> Option<String> {
        if !lan_name(interface) {
            return None;
        }
        if let Some(mac) = System::sys(interface, "address") {
            return Some(mac);
        }
        let out = crate::features::System.run(&["ifconfig", interface])?;
        out.lines()
            .find_map(|l| l.trim().strip_prefix("ether "))
            .and_then(|r| r.split_whitespace().next())
            .map(str::to_string)
    }

    fn hardware(&self, interface: &str) -> Option<bool> {
        let dir = std::path::PathBuf::from(format!("/sys/class/net/{interface}"));
        dir.join("device")
            .exists()
            .then(|| dir.join("wireless").exists() || dir.join("phy80211").exists())
    }

    fn ethtool(&self, interface: &str) -> Option<String> {
        lan_name(interface)
            .then(|| crate::features::System.run(&["ethtool", interface]))
            .flatten()
    }

    fn primary(&self) -> Option<String> {
        let out = crate::features::System.run(&["route", "-n", "get", "default"])?;
        out.lines()
            .find_map(|l| l.trim().strip_prefix("interface:"))
            .map(|i| i.trim().to_string())
    }
}

impl Socket for System {
    fn broadcast(&self, from: Ipv4Addr, to: SocketAddrV4, packet: &[u8]) -> std::io::Result<()> {
        let socket = std::net::UdpSocket::bind((from, 0))?;
        socket.set_broadcast(true)?;
        socket.send_to(packet, to).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// A machine's interfaces as a test has them.
    #[derive(Default)]
    struct Fake {
        os: &'static str,
        addresses: Vec<(String, Ipv4Addr, u8)>,
        macs: HashMap<&'static str, &'static str>,
        /// Linux: `Some(wifi)` for a device's interface.
        hardware: HashMap<&'static str, bool>,
        ethtool: HashMap<&'static str, &'static str>,
        primary: Option<&'static str>,
        sent: RefCell<Vec<(Ipv4Addr, SocketAddrV4, Vec<u8>)>>,
        fail: bool,
    }

    impl Fake {
        fn linux(addresses: &[(&str, &str, u8)]) -> Fake {
            Fake {
                os: "linux",
                addresses: addresses
                    .iter()
                    .map(|(n, ip, b)| (n.to_string(), ip.parse().unwrap(), *b))
                    .collect(),
                ..Default::default()
            }
        }
    }

    impl Net for Fake {
        fn os(&self) -> &str {
            self.os
        }
        fn addresses(&self) -> Vec<(String, Ipv4Addr, u8)> {
            self.addresses.clone()
        }
        fn mac(&self, interface: &str) -> Option<String> {
            self.macs.get(interface).map(|m| m.to_string())
        }
        fn hardware(&self, interface: &str) -> Option<bool> {
            self.hardware.get(interface).copied()
        }
        fn ethtool(&self, interface: &str) -> Option<String> {
            self.ethtool.get(interface).map(|e| e.to_string())
        }
        fn primary(&self) -> Option<String> {
            self.primary.map(str::to_string)
        }
    }

    impl Socket for Fake {
        fn broadcast(
            &self,
            from: Ipv4Addr,
            to: SocketAddrV4,
            packet: &[u8],
        ) -> std::io::Result<()> {
            if self.fail {
                return Err(std::io::Error::other("network is unreachable"));
            }
            self.sent.borrow_mut().push((from, to, packet.to_vec()));
            Ok(())
        }
    }

    const ON: &str = "Settings for eno1:\n\tSupports Wake-on: pumbg\n\tWake-on: g\n";
    const OFF: &str = "Settings for eno1:\n\tSupports Wake-on: pumbg\n\tWake-on: d\n";
    const NOT_SHOWN: &str = "Settings for eno1:\n\tSupports Wake-on: pumbg\n";
    const CANNOT: &str = "Settings for eno1:\n\tSupports Wake-on: d\n\tWake-on: d\n";

    #[test]
    fn fl23_ethtool_reads_wake_on_g_only_where_it_is_shown() {
        assert_eq!(wakes_on_magic(ON), Some(true));
        assert_eq!(wakes_on_magic(OFF), Some(false));
        assert_eq!(wakes_on_magic(CANNOT), Some(false));
        assert_eq!(wakes_on_magic(NOT_SHOWN), None);
        assert_eq!(wakes_on_magic("Wake-on: Unknown! (not permitted)\n"), None);
        assert_eq!(wakes_on_magic(""), None);
    }

    #[test]
    fn fl23_a_linux_machine_lists_the_interfaces_that_can_wake_it_with_their_subnets() {
        let mut m = Fake::linux(&[
            ("lo", "127.0.0.1", 8),
            ("eno1", "192.168.1.20", 24),
            ("wlp2s0", "192.168.1.21", 24),
            ("docker0", "172.17.0.1", 16),
            ("tailscale0", "100.64.0.7", 10),
            ("enp3s0", "10.0.0.5", 8),
            ("eno9", "169.254.3.4", 16),
        ]);
        m.macs = HashMap::from([
            ("eno1", "AA:BB:CC:00:00:01"),
            ("wlp2s0", "aa:bb:cc:00:00:02"),
            ("docker0", "02:42:00:00:00:03"),
            ("enp3s0", "aa:bb:cc:00:00:04"),
            ("eno9", "aa:bb:cc:00:00:09"),
        ]);
        m.hardware = HashMap::from([
            ("eno1", false),
            ("wlp2s0", true),
            ("enp3s0", false),
            ("eno9", false),
        ]);
        m.ethtool = HashMap::from([("eno1", ON), ("enp3s0", OFF), ("eno9", NOT_SHOWN)]);
        let lan = detect(&m);
        // eno1 verified; the Wi-Fi one unverified; enp3s0 reads off, so it is
        // not listed; docker0 and the tailnet are no LAN; eno9 has only a
        // link-local address.
        assert_eq!(
            lan.wake,
            [
                WakeInterface {
                    mac: "aa:bb:cc:00:00:01".into(),
                    subnets: vec!["192.168.1.0/24".into()],
                    verified: true
                },
                WakeInterface {
                    mac: "aa:bb:cc:00:00:02".into(),
                    subnets: vec!["192.168.1.0/24".into()],
                    verified: false
                }
            ]
        );
        assert_eq!(lan.subnets, ["192.168.1.0/24", "10.0.0.0/8"]);
    }

    #[test]
    fn fl23_a_wired_interface_ethtool_cannot_read_is_listed_unverified() {
        let mut m = Fake::linux(&[("eno1", "192.168.1.20", 24)]);
        m.macs = HashMap::from([("eno1", "aa:bb:cc:00:00:01")]);
        m.hardware = HashMap::from([("eno1", false)]);
        assert!(!detect(&m).wake[0].verified);
        m.ethtool = HashMap::from([("eno1", NOT_SHOWN)]);
        assert_eq!(detect(&m).wake.len(), 1, "not shown is not off");
    }

    #[test]
    fn fl23_elsewhere_only_the_primary_interface_is_listed_unverified() {
        let mut m = Fake {
            os: "macos",
            addresses: vec![
                ("en0".into(), "192.168.7.30".parse().unwrap(), 24),
                ("en1".into(), "10.1.1.2".parse().unwrap(), 24),
                ("utun3".into(), "100.64.1.1".parse().unwrap(), 32),
            ],
            primary: Some("en0"),
            ..Default::default()
        };
        m.macs = HashMap::from([("en0", "f0:18:98:00:00:01"), ("en1", "f0:18:98:00:00:02")]);
        let lan = detect(&m);
        assert_eq!(
            lan.wake,
            [WakeInterface {
                mac: "f0:18:98:00:00:01".into(),
                subnets: vec!["192.168.7.0/24".into()],
                verified: false
            }]
        );
        assert_eq!(lan.subnets, ["192.168.7.0/24"]);
    }

    #[test]
    fn fl23_an_address_that_is_no_unicast_hardware_address_is_not_announced() {
        let mut m = Fake::linux(&[("eno1", "192.168.1.20", 24), ("eno2", "192.168.2.20", 24)]);
        m.macs = HashMap::from([("eno1", "00:00:00:00:00:00"), ("eno2", "01:00:5e:00:00:01")]);
        m.hardware = HashMap::from([("eno1", false), ("eno2", false)]);
        let lan = detect(&m);
        assert!(lan.wake.is_empty());
        assert_eq!(lan.subnets.len(), 2, "its subnets are still its own");
    }

    #[test]
    fn fl23_the_magic_packet_is_six_ff_and_sixteen_copies_of_the_address() {
        let mut m = Fake::linux(&[("docker0", "192.168.1.9", 24), ("eno1", "192.168.1.20", 24)]);
        m.os = "linux";
        let mac = presence::mac_bytes("aa:bb:cc:00:11:22").unwrap();
        send(&m, &m, mac, "192.168.1.0/24").unwrap();
        let sent = m.sent.borrow();
        assert_eq!(sent.len(), 2);
        // From its own address on the subnet, never a bridge's.
        let to: Vec<SocketAddrV4> = sent
            .iter()
            .map(|(from, to, _)| {
                assert_eq!(*from, "192.168.1.20".parse::<Ipv4Addr>().unwrap());
                *to
            })
            .collect();
        assert_eq!(
            to,
            [
                "192.168.1.255:9".parse().unwrap(),
                "255.255.255.255:9".parse().unwrap()
            ]
        );
        let packet = &sent[0].2;
        assert_eq!(packet.len(), 102);
        assert_eq!(packet[..6], [0xff; 6]);
        assert!(
            packet[6..]
                .chunks(6)
                .all(|c| c == [0xaa, 0xbb, 0xcc, 0x00, 0x11, 0x22])
        );
        assert_eq!(
            packet.chunks(6).count(),
            17,
            "6 × FF, then 16 × the address"
        );
    }

    #[test]
    fn fl23_a_subnet_none_of_its_interfaces_is_on_is_refused_and_a_failed_send_says_why() {
        let m = Fake::linux(&[("eno1", "192.168.1.20", 24)]);
        let mac = [0xaa, 0xbb, 0xcc, 0, 0, 1];
        assert_eq!(send(&m, &m, mac, "10.0.0.0/8"), Err(Refused::NoSuchSubnet));
        // Not a network address, and no LAN-sized prefix: nothing is sent.
        assert_eq!(
            send(&m, &m, mac, "192.168.1.7/24"),
            Err(Refused::NoSuchSubnet)
        );
        assert_eq!(
            send(&m, &m, mac, "192.168.1.0/31"),
            Err(Refused::NoSuchSubnet)
        );
        assert!(m.sent.borrow().is_empty());
        let failing = Fake {
            fail: true,
            ..Fake::linux(&[("eno1", "192.168.1.20", 24)])
        };
        assert_eq!(
            send(&failing, &failing, mac, "192.168.1.0/24"),
            Err(Refused::Failed("network is unreachable".into()))
        );
    }
}
