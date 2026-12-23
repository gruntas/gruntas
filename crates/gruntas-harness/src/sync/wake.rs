//! Waking one of the person's machines that sleeps (FL23): which awake
//! machine sends the magic packet, asking it, and waiting for the sleeper's
//! own announcement. `gruntas machines wake`, `gruntas_wake` and placement
//! (FL24) share it.
//!
//! A Wake-on-LAN packet crosses no router, so it is sent from a machine on
//! the sleeper's own subnet: this one first, else another of the person's
//! that is online, awake and announces the `wake` capability and that
//! subnet. Asking one is a host command like any other, sealed to the
//! person's devices (`HostCommand::Wake`), and the hardware address it
//! carries is the sleeper's announced one, which only the person's own
//! devices open. The host sends the packet to its own subnet's broadcast
//! address; the command never names where.
//!
//! The wake is done when the sleeper announces again (`woke`): online, not
//! `asleep`, and a record newer than the one it left behind. `wait` waits
//! for that, `WAIT` at most.

use super::hosts::Announced;
use crate::wake::{self, Wire};
use gruntas_client::device_chain::Chain;
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{HostAnswer, HostCommand};
use gruntas_client::presence::{self, Announcement};
use gruntas_client::user_key::UserKeys;
use std::time::Duration;

/// How long a woken machine has to announce itself.
pub const WAIT: Duration = Duration::from_secs(3 * 60);
/// How often the registry is looked at meanwhile.
pub const EVERY: Duration = Duration::from_secs(2);

/// Who sends the packet.
#[derive(Debug, Clone, Copy)]
pub enum Sender<'a> {
    /// The machine that asks.
    Here,
    /// Another of the person's machines, awake on the sleeper's subnet.
    Peer(&'a Announcement),
}

/// How a sleeper is woken: by whom, its hardware address and the subnet.
#[derive(Debug, Clone, Copy)]
pub struct Route<'a> {
    pub sender: Sender<'a>,
    pub mac: &'a str,
    pub subnet: &'a str,
}

/// Why no machine can wake one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unwakeable {
    /// It announces no interface that can wake it.
    NoInterface,
    /// No awake machine of the person's is on these subnets, its own.
    NoPeer(Vec<String>),
}

impl Unwakeable {
    /// The refusal's code.
    pub fn code(&self) -> &'static str {
        match self {
            Unwakeable::NoInterface => "no_wake_interface",
            Unwakeable::NoPeer(_) => "no_machine_on_its_network",
        }
    }

    /// Why, for the person, of the machine `name`.
    pub fn says(&self, name: &str) -> String {
        match self {
            Unwakeable::NoInterface => format!(
                "{name} has announced no way to be woken over the network: turn on Wake-on-LAN in its firmware and its network settings, and leave gruntas running while it is awake"
            ),
            Unwakeable::NoPeer(subnets) => format!(
                "no machine of yours is awake on {}, the network of {name}, to send the wake: wake it from one that is, or at its power button",
                subnets.join(", ")
            ),
        }
    }

    /// The words `gruntas machines` puts after `asleep`.
    pub fn shown(&self) -> &'static str {
        match self {
            Unwakeable::NoInterface => "no way to wake it announced",
            Unwakeable::NoPeer(_) => "no machine on its network can wake it",
        }
    }
}

/// How `target` can be woken: by this machine, whose own subnets are `here`,
/// else by one of `peers`, the machines online now. The target's verified
/// interfaces are tried first.
pub fn route<'a>(
    target: &'a Announcement,
    here: &[String],
    peers: &[&'a Announcement],
) -> Result<Route<'a>, Unwakeable> {
    let pairs: Vec<(&str, &str)> = target
        .wake
        .iter()
        .flat_map(|w| w.subnets.iter().map(move |s| (w.mac.as_str(), s.as_str())))
        .collect();
    if target.wake.is_empty() {
        return Err(Unwakeable::NoInterface);
    }
    if let Some((mac, subnet)) = pairs.iter().find(|(_, s)| here.iter().any(|h| h == s)) {
        return Ok(Route {
            sender: Sender::Here,
            mac,
            subnet,
        });
    }
    let able = |p: &&&Announcement| !p.asleep && p.can(presence::WAKE) && p.device != target.device;
    for (mac, subnet) in &pairs {
        if let Some(peer) = peers
            .iter()
            .filter(able)
            .find(|p| p.subnets.iter().any(|s| s == subnet))
        {
            return Ok(Route {
                sender: Sender::Peer(peer),
                mac,
                subnet,
            });
        }
    }
    let mut subnets: Vec<String> = pairs.iter().map(|(_, s)| s.to_string()).collect();
    subnets.dedup();
    Err(Unwakeable::NoPeer(subnets))
}

/// A host's answer to a `wake`: the packet sent on one of its own subnets,
/// or the refusal.
pub fn answer(wire: &dyn Wire, mac: &str, subnet: &str) -> HostAnswer {
    let Some(mac) = presence::mac_bytes(mac) else {
        return HostAnswer::refused(
            "bad_command",
            "the wake command names no hardware address this host takes",
        );
    };
    match wake::send(wire, wire, mac, subnet) {
        Ok(()) => HostAnswer::Woke {
            subnet: subnet.to_string(),
        },
        Err(wake::Refused::NoSuchSubnet) => HostAnswer::refused(
            "no_such_subnet",
            format!("none of this machine's interfaces is on {subnet}"),
        ),
        Err(wake::Refused::Failed(why)) => HostAnswer::refused(
            "wake_failed",
            format!("the wake packet could not be sent: {why}"),
        ),
    }
}

/// What a machine that asks holds: the registry client, the person's keys
/// and device list, and its own device.
pub struct Reach<'a> {
    pub api: &'a gruntas_api::Client,
    pub keys: &'a UserKeys,
    pub chain: &'a Chain,
    pub device: &'a DeviceId,
}

/// The packet sent by `route`'s sender, and who sent it: `this machine`, or
/// the peer's name. `Err` is `(code, message)`.
pub fn send(
    reach: &Reach<'_>,
    here: &dyn Wire,
    route: &Route<'_>,
) -> Result<String, (String, String)> {
    let Some(mac) = presence::mac_bytes(route.mac) else {
        return Err((
            "bad_command".into(),
            "the machine announced no hardware address this gruntas takes".into(),
        ));
    };
    match route.sender {
        Sender::Here => match wake::send(here, here, mac, route.subnet) {
            Ok(()) => Ok("this machine".into()),
            Err(wake::Refused::NoSuchSubnet) => Err((
                "no_such_subnet".into(),
                format!("none of this machine's interfaces is on {}", route.subnet),
            )),
            Err(wake::Refused::Failed(why)) => Err((
                "wake_failed".into(),
                format!("the wake packet could not be sent: {why}"),
            )),
        },
        Sender::Peer(peer) => {
            let to = DeviceId::parse(&peer.device).ok_or_else(|| {
                (
                    "bad_answer".to_string(),
                    format!("{} announces no device id this gruntas reads", peer.name),
                )
            })?;
            let command = HostCommand::Wake {
                mac: route.mac.to_string(),
                subnet: route.subnet.to_string(),
            };
            match super::god::ask_with(
                reach.api,
                reach.keys,
                reach.chain,
                reach.device,
                &to,
                &peer.name,
                &command,
                super::god::ASK_WAIT,
            )? {
                HostAnswer::Woke { .. } => Ok(peer.name.clone()),
                HostAnswer::Refused { code, message } => Err((code, message)),
                _ => Err((
                    "bad_answer".into(),
                    format!("{} answered the wake as another command", peer.name),
                )),
            }
        }
    }
}

/// Whether the machine has announced since the wake: online, not asleep, and
/// a record other than `before`, the time the one it left behind was made.
pub fn woke(before: &str, now: &Announced) -> bool {
    now.online && !now.announcement.asleep && now.updated_at != before
}

/// Looks, every `every`, until `up` says the machine is awake or `most` has
/// gone by on `clock` (the time since the wake): whether it woke. `pause`
/// waits `every`; both are a test's to make quick.
pub fn wait(
    most: Duration,
    every: Duration,
    clock: &dyn Fn() -> Duration,
    pause: &dyn Fn(Duration),
    up: &mut dyn FnMut() -> bool,
) -> bool {
    loop {
        if up() {
            return true;
        }
        let waited = clock();
        if waited >= most {
            return false;
        }
        pause(every.min(most - waited));
    }
}

/// What a wake that did not end in the machine announcing says: the reason,
/// for the person.
pub fn silent(name: &str, most: Duration) -> String {
    format!(
        "{name} did not announce itself within {} minutes of the wake packet: Wake-on-LAN may be off in its firmware or on its network card, or it is on another network than it announced",
        most.as_secs() / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::presence::WakeInterface;
    use std::cell::Cell;

    fn machine(device: &str, name: &str, subnets: &[&str]) -> Announcement {
        Announcement {
            device: device.into(),
            name: name.into(),
            subnets: subnets.iter().map(|s| s.to_string()).collect(),
            capabilities: vec![presence::WAKE.into()],
            ..Default::default()
        }
    }

    fn sleeper(wake: &[(&str, &[&str], bool)]) -> Announcement {
        Announcement {
            device: "ss".into(),
            name: "build-box".into(),
            asleep: true,
            wake: wake
                .iter()
                .map(|(mac, subnets, verified)| WakeInterface {
                    mac: mac.to_string(),
                    subnets: subnets.iter().map(|s| s.to_string()).collect(),
                    verified: *verified,
                })
                .collect(),
            ..Default::default()
        }
    }

    const LAN: &str = "192.168.1.0/24";

    #[test]
    fn fl23_this_machine_wakes_a_sleeper_on_its_own_subnet_before_any_peer() {
        let target = sleeper(&[("aa:bb:cc:00:00:01", &[LAN], true)]);
        let peer = machine("p1", "mac-mini", &[LAN]);
        let r = route(&target, &[LAN.into()], &[&peer]).unwrap();
        assert!(matches!(r.sender, Sender::Here));
        assert_eq!((r.mac, r.subnet), ("aa:bb:cc:00:00:01", LAN));
        let r = route(&target, &["10.0.0.0/8".into()], &[&peer]).unwrap();
        assert!(matches!(r.sender, Sender::Peer(p) if p.name == "mac-mini"));
    }

    #[test]
    fn fl23_a_peer_must_be_awake_know_the_command_and_share_the_subnet() {
        let target = sleeper(&[("aa:bb:cc:00:00:01", &[LAN], true)]);
        let mut asleep = machine("p1", "asleep-peer", &[LAN]);
        asleep.asleep = true;
        let mut old = machine("p2", "old-peer", &[LAN]);
        old.capabilities.clear();
        let elsewhere = machine("p3", "office", &["172.16.0.0/16"]);
        let err = route(
            &target,
            &["10.0.0.0/8".into()],
            &[&asleep, &old, &elsewhere],
        )
        .unwrap_err();
        assert_eq!(err, Unwakeable::NoPeer(vec![LAN.into()]));
        let said = err.says("build-box");
        assert!(
            said.contains("192.168.1.0/24") && said.contains("build-box"),
            "{said}"
        );
    }

    #[test]
    fn fl23_a_sleeper_with_no_interface_announced_says_so() {
        let target = sleeper(&[]);
        assert_eq!(
            route(&target, &[LAN.into()], &[]).unwrap_err(),
            Unwakeable::NoInterface
        );
    }

    #[test]
    fn fl23_an_interface_on_a_subnet_a_peer_shares_is_tried_in_the_order_announced() {
        // The verified interface (first) is on a network nobody else is on:
        // the second one's is used.
        let target = sleeper(&[
            ("aa:bb:cc:00:00:01", &["10.9.0.0/16"], true),
            ("aa:bb:cc:00:00:02", &[LAN], false),
        ]);
        let peer = machine("p1", "mac-mini", &[LAN]);
        let r = route(&target, &[], &[&peer]).unwrap();
        assert_eq!((r.mac, r.subnet), ("aa:bb:cc:00:00:02", LAN));
    }

    #[test]
    fn fl23_a_host_sends_the_packet_on_its_own_subnet_and_refuses_one_it_is_not_on() {
        // `Wire` is `Sync`: a test's record of what was sent is behind a lock.
        struct Locked(std::sync::Mutex<Vec<(std::net::SocketAddrV4, usize)>>);
        impl wake::Net for Locked {
            fn os(&self) -> &str {
                "linux"
            }
            fn addresses(&self) -> Vec<(String, std::net::Ipv4Addr, u8)> {
                vec![("eno1".into(), "192.168.1.20".parse().unwrap(), 24)]
            }
            fn mac(&self, _: &str) -> Option<String> {
                None
            }
            fn hardware(&self, _: &str) -> Option<bool> {
                Some(false)
            }
            fn ethtool(&self, _: &str) -> Option<String> {
                None
            }
            fn primary(&self) -> Option<String> {
                None
            }
        }
        impl wake::Socket for Locked {
            fn broadcast(
                &self,
                _: std::net::Ipv4Addr,
                to: std::net::SocketAddrV4,
                packet: &[u8],
            ) -> std::io::Result<()> {
                self.0.lock().unwrap().push((to, packet.len()));
                Ok(())
            }
        }
        let wire = Locked(Default::default());
        assert_eq!(
            answer(&wire, "aa:bb:cc:00:00:01", LAN),
            HostAnswer::Woke { subnet: LAN.into() }
        );
        assert_eq!(wire.0.lock().unwrap().len(), 2);
        let refused = answer(&wire, "aa:bb:cc:00:00:01", "10.0.0.0/8");
        assert!(
            matches!(&refused, HostAnswer::Refused { code, .. } if code == "no_such_subnet"),
            "{refused:?}"
        );
        assert!(
            matches!(answer(&wire, "not-a-mac", LAN), HostAnswer::Refused { code, .. } if code == "bad_command")
        );
        assert_eq!(wire.0.lock().unwrap().len(), 2, "nothing more was sent");
    }

    #[test]
    fn fl23_the_wait_ends_when_the_machine_announces_and_times_out_at_three_minutes() {
        let now = Cell::new(Duration::ZERO);
        let clock = || now.get();
        let pause = |d: Duration| now.set(now.get() + d);
        let mut looks = 0;
        let woke = wait(WAIT, EVERY, &clock, &pause, &mut || {
            looks += 1;
            looks == 5
        });
        assert!(woke);
        assert_eq!(now.get(), EVERY * 4);
        now.set(Duration::ZERO);
        let mut looks = 0;
        let woke = wait(WAIT, EVERY, &clock, &pause, &mut || {
            looks += 1;
            false
        });
        assert!(!woke);
        assert_eq!(
            now.get(),
            WAIT,
            "looks until the three minutes are up, and not after"
        );
        assert!(looks > 80);
        assert!(silent("build-box", WAIT).contains("within 3 minutes"));
    }

    #[test]
    fn fl23_a_machine_has_woken_when_it_announces_awake_with_a_newer_record() {
        let seen = |online: bool, asleep: bool, at: &str| Announced {
            online,
            updated_at: at.into(),
            announcement: Announcement {
                asleep,
                ..Default::default()
            },
        };
        let before = "2026-12-14T03:12:00Z";
        assert!(
            !woke(before, &seen(false, true, before)),
            "still the record it left"
        );
        assert!(
            !woke(before, &seen(true, true, "2026-12-14T03:12:10Z")),
            "a record that still says asleep"
        );
        assert!(!woke(before, &seen(true, false, before)), "the same record");
        assert!(woke(before, &seen(true, false, "2026-12-14T09:00:00Z")));
    }
}
