//! A host's announcement of itself to the person's other devices
//! (R-HOST-3): its name, OS and gruntas version, its instances and their
//! models, the directories it starts sessions in, and the ids of the
//! sessions it runs. The registry carries it, and what the registry lists
//! for a session is content, so the record is sealed to the person's
//! devices (`e2e::seal_to_person`) and bound to the device it is about.
//!
//! Since automatic allocation (R-ALLOC-1) it also says how loaded the
//! machine is (`Capacity`), which trusted repositories it has and their
//! origins (`AnnouncedRepository`), and whether it takes tasks another
//! machine hands it (`accepting`): what a supervisor places work by
//! (`gruntas_harness::sync::placement`).
//!
//! Pure code: the endpoint that carries it and the daemon that publishes
//! it are elsewhere.

use crate::device_chain::{refused_in_name, Chain, Kind};
use crate::e2e::{self, DeviceId, Label};
use crate::pairing::{MAX_NAME, MAX_OS};
use crate::protocol::{LimitState, LimitStatus};
use crate::user_key::UserKeys;
use serde::{Deserialize, Serialize};

/// The most instances one record lists.
pub const MAX_INSTANCES: usize = 32;
/// The most models one instance lists, newest first.
pub const MAX_MODELS: usize = 20;
/// The most directories one record lists.
pub const MAX_DIRECTORIES: usize = 64;
/// The most session ids one record lists.
pub const MAX_SESSIONS: usize = 256;
/// The most repositories one record lists.
pub const MAX_REPOSITORIES: usize = 64;
/// The most clusters one record lists.
pub const MAX_CLUSTERS: usize = 64;
/// The most usage windows one instance lists, newest first (FL18).
pub const MAX_WINDOWS: usize = 4;
/// The most bytes an instance's login key takes (`AnnouncedInstance::login`).
pub const MAX_LOGIN: usize = 64;
/// The most capabilities one record names.
pub const MAX_CAPABILITIES: usize = 16;
/// The most interfaces one record lists to be woken by (`Announcement::wake`).
pub const MAX_WAKE: usize = 8;
/// The most subnets one interface, or one record, lists.
pub const MAX_SUBNETS: usize = 8;
/// The most teammate spend rows (`Teammates::spend`): the largest bills
/// are kept when there are more.
pub const MAX_SPEND: usize = 32;
/// The most bytes an auto-upgrade reason takes (`AutoUpgrade::reason`).
pub const MAX_UPGRADE_REASON: usize = 256;
/// The most held sessions one record names (`Announcement::held`).
pub const MAX_HELD: usize = 32;
/// The most bytes a held session's title or project takes there.
pub const MAX_HELD_TEXT: usize = 160;
/// The longest of a tailnet node's names, in bytes: DNS's bound.
pub const MAX_TAILNET_TEXT: usize = 255;
/// Tailscale gives a node two addresses.
pub const MAX_TAILNET_IPS: usize = 8;
/// The most bytes a record's JSON takes, before padding.
pub const MAX_JSON: usize = 12 * 1024;
/// The JSON is padded with spaces to a multiple of this before it is
/// sealed, so a record's length says little about what it lists.
pub const PAD: usize = 1024;

/// What a host says about itself. Every field past the first release's is
/// `#[serde(default)]`, and unknown fields are ignored, so a newer host's
/// record still opens on an older device.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Announcement {
    /// This device's id, in hex (`DeviceId`'s display form).
    pub device: String,
    /// The device's name, as on the device list. On open it is the list's.
    pub name: String,
    /// Its OS, as on the device list. On open it is the list's.
    pub os: String,
    /// gruntas's version: "0.31.0", or "dev".
    pub version: String,
    /// When the daemon started, in milliseconds since the Unix epoch.
    pub online_since_ms: i64,
    #[serde(default)]
    pub instances: Vec<AnnouncedInstance>,
    /// Absolute paths the host will start a session in.
    #[serde(default)]
    pub directories: Vec<String>,
    /// The ids of the sessions the daemon holds now. Never a title.
    #[serde(default)]
    pub sessions: Vec<String>,
    /// How loaded the machine is now (R-ALLOC-1). None from a host older
    /// than automatic allocation, and kept last when the record must shrink.
    /// One an older device cannot read (a shape added since) reads as none,
    /// rather than refusing the whole record.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub capacity: Option<Capacity>,
    /// The trusted repositories it takes handed-over tasks in, each with
    /// its origin normalised (`normalise_origin`), so a supervisor finds
    /// the machines with a clone of its own (D7).
    #[serde(default)]
    pub repositories: Vec<AnnouncedRepository>,
    /// Whether it takes tasks a supervisor hands it (D14, R-ALLOC-12). A
    /// record without it reads as not accepting: a host that does not say
    /// so does not know the `run` command either.
    #[serde(default)]
    pub accepting: bool,
    /// Why it is not accepting (R-SRV-8), None while it accepts. Read it
    /// through `not_accepting`: a record without it reads as `AcceptOff`.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub not_accepting_reason: Option<NotAccepting>,
    /// Its `steer` setting (the assistant's D13): `gruntas assistant on`
    /// leaves a machine set to `children` out of the assistant's reach
    /// unless the person names it. None from a host older than the
    /// assistant; one this device cannot read reads as none.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub steer: Option<Steer>,
    /// What kind of machine it is, where the OS says so: a dashboard draws
    /// its glyph from it (IC01). None where it is not known, from a host
    /// older than it, and for a value this device does not know.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub form: Option<Form>,
    /// What it serves beyond the first release's paths (central state
    /// D22): `STATE` once it publishes its sessions' status to the store,
    /// so a reader reads it there rather than through its board. Empty from
    /// a host older than it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// Its signed word that its head in the central store is at the version
    /// it names, as of now (`store::head::Beat`). None from a host older
    /// than it, whose head is fresh only as it was just written; one this
    /// device cannot read reads as none.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub head_beat: Option<crate::store::head::Beat>,
    /// The assistant record's format it reads (`assistant::attributed::
    /// FORMAT`, the Telegram spec's D14). 0 from a host older than the
    /// attributed record, which refuses the assistant's actions:
    /// `gruntas assistant on` names it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub assistant_record: u32,
    /// What it offers teammates (the clusters spec, R-CLU-10). None from a
    /// host older than clusters, and from a machine in no cluster: neither
    /// is ever usable by teammates (`usable_by_teammates`). One this device
    /// cannot read reads as none.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub teammates: Option<Teammates>,
    /// Its auto-upgrade state, the release it has staged and when its
    /// restart onto it is due (auto-upgrade R-AUP-17). None from a host
    /// older than auto-upgrade, which a reader shows as older than
    /// auto-upgrade with what to run on it (AU12), never as off; one this
    /// device cannot read reads as none, and is shown as nothing.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub auto_upgrade: Option<AutoUpgrade>,
    /// It is about to sleep (FL10): its last word before the OS suspends
    /// it, cleared by its first announcement awake. Placement passes it by,
    /// and a supervisor following a child on it takes the child as lost at
    /// once. False from a host older than it, and from one awake; a reader
    /// older than it ignores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asleep: bool,
    /// It runs a task, a backlog task or a turn now (OC09), so that one that
    /// goes silent is known to have been at work. False from a host older
    /// than it; a reader older than it ignores it. The registry reads the
    /// same bit in the clear beside this record
    /// (`gruntas_api::sync::Client::put_presence_working`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub working: bool,
    /// What it can run, as short tags (FL12): its OS and processor
    /// (`linux`, `arm64`) and the tools it has (`xcode`, `cuda`, `gpu`,
    /// `docker`, `browser`, `android`), so a task names what it needs and
    /// never a machine (FL13). Empty from a host older than it; a reader
    /// older than it ignores it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    /// A person used it in the last few minutes (FL14): its capacity
    /// already holds back their reserve, and placement prefers a machine
    /// nobody is at. False from a host older than it; a reader older than
    /// it ignores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attended: bool,
    /// The memory a task can book here now (FL17): what is available less
    /// what the heavy commands and tasks running here are learned to need
    /// (`sizes`), never below zero. None from a host older than it.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub bookable_memory: Option<u64>,
    /// What a task of each of its repositories is learned to need here
    /// (FL16, FL17), by normalised origin. Empty from a host older than it,
    /// and for a repository it has run none of.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub task_sizes: std::collections::BTreeMap<String, u64>,
    /// Whether its person let tasks from their own machines run commands
    /// there with nobody to ask (`gruntas server commands on`, OC07): a task
    /// that will run them is not sent where they did not. None from a host
    /// older than the setting, which refuses each command.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub commands: Option<bool>,
    /// It takes a task for a repository it has no clone of, by cloning it
    /// into gruntas's own store (FL21): placement no longer rules it out
    /// for "no clone", and ranks it after a machine with a warm clone.
    /// Said only while it accepts work. False from a host older than it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clones_on_demand: bool,
    /// The normalised origins gruntas's own store holds a clone of (FL21),
    /// at most `MAX_REPOSITORIES`: a warm clone for placement, and what
    /// `gruntas machines` shows. Empty from a host older than it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cloned: Vec<String>,
    /// The interfaces a magic packet can wake it by (FL23), each with the
    /// subnets it is on: on Linux those `ethtool` shows Wake-on `g` or
    /// cannot read, elsewhere the primary interface, flagged unverified.
    /// The last announcement before it sleeps keeps them. Sealed like the
    /// rest of the record, and never copied for teammates. Empty from a
    /// host older than it, and from one with nothing that can wake it.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_list")]
    pub wake: Vec<WakeInterface>,
    /// The subnets of its LAN interfaces (FL23), `192.168.1.0/24`: which
    /// machines share a network with it, so one can send another's magic
    /// packet. Empty from a host older than it.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_list")]
    pub subnets: Vec<String>,
    /// Where its first trusted repositories are cloned from, for a machine
    /// that joins through it to check it can fetch them (Onboarding A15).
    /// Never copied for teammates. None from a host older than it, and from
    /// one that trusts no repository with an origin.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub fetch_from: Option<FetchFrom>,
    /// The normalised origins it was asked to fetch and can't yet (A15), at
    /// most `MAX_FETCH_FROM`. Empty from a host older than it.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_list")]
    pub cant_fetch: Vec<String>,
    /// It routes the person's chats (Direction, U06; gruntas/cloud's
    /// U12): the machine a chat's sentence is sent to as a `direct`
    /// command. False from a host older than it; a reader older than it
    /// ignores it. Sealed here, for the person's devices only: the
    /// registry reads the same bit in the clear from
    /// `direction::RoutesChatsFlag`, which says the disclosure.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub routes_chats: bool,
    /// The sessions it started from a sentence and holds (Direction, D5):
    /// each one's title, project and state, so the person's other machines
    /// route and name across machines ("the checkout one"), at most
    /// `MAX_HELD`. Sealed here, for the person's devices only, and never
    /// copied for teammates: a title is content. Empty from a host older
    /// than it; a reader older than it ignores it.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_list")]
    pub held: Vec<AnnouncedHeld>,
    /// Its tailnet node (R-NET-4), by which the person's other machines
    /// find it on the tailnet whatever sessions it hosts. It lets no device
    /// in (R-NET-3). Sealed like the rest of the record, and never copied
    /// for teammates. None from a host older than it, and while its
    /// Tailscale is down or absent; one this device cannot read reads as
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub tailnet: Option<Tailnet>,
}

/// A machine's tailnet node, as it announces it (`Announcement::tailnet`)
/// and as its host keeps it in a session's sealed index, for `gruntas
/// machines` to find on the tailnet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tailnet {
    /// Tailscale's name for it.
    pub name: String,
    /// Its MagicDNS name, without the root's dot; empty without MagicDNS.
    #[serde(default)]
    pub dns_name: String,
    pub ips: Vec<std::net::IpAddr>,
}

/// A session a machine holds, as it announces it to the person's own
/// devices (`Announcement::held`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnouncedHeld {
    pub session: String,
    pub title: String,
    pub project: String,
    /// One this device cannot read reads as unknown, never as ended.
    #[serde(default = "unknown_state", deserialize_with = "lenient_state")]
    pub state: crate::direction::SessionState,
    /// When it started, in milliseconds since the Unix epoch.
    #[serde(default)]
    pub started_ms: i64,
    /// The entrance it was started from: a chat's follow-up goes to a
    /// session a chat started (D5, rule 3). None from a host older than it,
    /// which routing asks about rather than guess.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entrance: Option<crate::direction::Entrance>,
    /// `HeldSession::ended_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    /// `HeldSession::accepted_as`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_as: Option<String>,
}

fn unknown_state() -> crate::direction::SessionState {
    crate::direction::SessionState::Unknown
}

fn lenient_state<'de, D: serde::Deserializer<'de>>(d: D) -> Result<crate::direction::SessionState, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or(crate::direction::SessionState::Unknown))
}

/// How many of a machine's trusted repositories another checks it can
/// fetch.
pub const MAX_FETCH_FROM: usize = 5;

/// Where a machine's trusted repositories are fetched from (A15): the URLs a
/// task it hands over is cloned from, with no password or token in them
/// (an ssh one keeps its user, `git@`), at most `MAX_FETCH_FROM`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FetchFrom {
    pub urls: Vec<String>,
    /// Its tailnet addresses: a machine that reaches one of them is sent the
    /// history directly when it can't fetch it (FL22), so nothing is amiss.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub direct: Vec<std::net::IpAddr>,
}

/// One interface that can wake a sleeping machine (`Announcement::wake`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WakeInterface {
    /// Its hardware address, `aa:bb:cc:dd:ee:ff`: what a magic packet names.
    pub mac: String,
    /// The subnets it is on: the network a packet must be sent from.
    #[serde(default)]
    pub subnets: Vec<String>,
    /// Wake-on-LAN was read as on (`g`) for it. False where it could not be
    /// read: the person's firmware may still wake it.
    #[serde(default)]
    pub verified: bool,
}

/// A machine's auto-upgrade as it announces it (`Announcement::auto_upgrade`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoUpgrade {
    pub state: UpgradeState,
    /// Why it is blocked (the error) or unsupported, in words. The host
    /// trims it to `MAX_UPGRADE_REASON` bytes before it seals; a longer one
    /// opened (a newer peer's) is read all the same, the record's own size
    /// bound holding it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The release staged beside its binaries, waiting for a restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<String>,
    /// When the restart onto `staged` is due at the earliest, in
    /// milliseconds since the Unix epoch: the window's start, or now for a
    /// security fix or after three missed windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart_due_ms: Option<i64>,
}

/// What a machine's auto-upgrade is doing (R-AUP-17). One this build does
/// not know reads as `other`, rather than refusing the record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpgradeState {
    /// It takes each release a day after it is out (`autoUpgrade on`).
    #[default]
    On,
    /// It takes each release as soon as it is out.
    Asap,
    /// `autoUpgrade off`.
    Off,
    /// Two failed trials in a row: `gruntas upgrade` there resumes it.
    Paused,
    /// A release it cannot verify; `reason` says what failed.
    Blocked,
    /// An install auto-upgrade does not touch (npm, a source build, a
    /// directory it does not own); `reason` says which.
    Unsupported,
    #[serde(other)]
    Other,
}

/// A shared machine's offer to teammates, as it announces it
/// (`Announcement::teammates`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Teammates {
    /// The machine's owner: their device list's root, in hex.
    pub owner: String,
    /// The clusters it is in.
    #[serde(default)]
    pub clusters: Vec<ClusterRef>,
    /// The names of its shareable instances, as on `instances`: what a
    /// teammate's task may run on, with those instances' models.
    #[serde(default)]
    pub shareable: Vec<String>,
    /// Its teammate slots, in use and the cap.
    #[serde(default)]
    pub slots: Slots,
    /// What each teammate's sessions here have spent, per shareable
    /// instance (R-CLU-24): tokens and priced cost, never content. Sealed,
    /// like the whole record, to the owner's devices, which is where the
    /// owner's `gruntas machines` and the dashboard's cluster page read it.
    /// A list this device cannot read reads as empty, so it never costs
    /// the machine its offer.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_list")]
    pub spend: Vec<TeammateSpend>,
    /// When the machine's pinned people list for the workspace this copy
    /// is for was last signed, in seconds since the Unix epoch: a teammate
    /// rules the machine out once it is `people_list::STALE_AFTER` old
    /// (R-CLU-18), as the machine itself refuses then (R-CLU-4). Only on
    /// the teammates' copy (`for_teammates`); none reads as stale.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub people_list_at: u64,
}

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

/// One teammate's spend on one shareable instance of a shared machine
/// (`Teammates::spend`, R-CLU-24): counts and a price, nothing a session
/// said.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeammateSpend {
    /// The teammate: their device list's root, in hex.
    pub teammate: String,
    /// What the people list calls them.
    pub name: String,
    /// The shareable instance their sessions ran on.
    pub instance: String,
    /// How many of their sessions ran on it.
    pub sessions: u32,
    /// Every metered token: input, output, reasoning and cache.
    pub tokens: i64,
    /// Output and reasoning: what a token cap would hold to its limit.
    pub generated: i64,
    /// The priced cost in USD; when `unpriced`, the part that has a price.
    pub usd: f64,
    /// Some of it has no price, so `usd` is a lower bound.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unpriced: bool,
}

/// A cluster, by its workspace and name (`default` or a named one).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClusterRef {
    pub workspace: String,
    pub cluster: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The capability of a host that publishes its sessions' status to the
/// central store, with a head on each presence refresh (central state D22).
pub const STATE: &str = "state";

/// A hardware address as six bytes: `aa:bb:cc:dd:ee:ff`, in either case. A
/// unicast address only: the zero address, a broadcast or a multicast one
/// (the low bit of its first byte) names no machine.
pub fn mac_bytes(mac: &str) -> Option<[u8; 6]> {
    let mut out = [0u8; 6];
    let mut parts = mac.split(':');
    for byte in &mut out {
        let part = parts.next().filter(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))?;
        *byte = u8::from_str_radix(part, 16).ok()?;
    }
    (parts.next().is_none() && out != [0; 6] && out[0] & 1 == 0).then_some(out)
}

/// A hardware address as an announcement writes it: lower case, colons.
pub fn mac_text(mac: [u8; 6]) -> String {
    mac.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":")
}

/// A subnet as its network address and prefix length: `192.168.1.0/24`.
/// Written as the network, not a host in it, with a prefix of 8 to 30 bits:
/// a wider one is no LAN, a narrower one has no broadcast to send to.
pub fn subnet_of(subnet: &str) -> Option<(std::net::Ipv4Addr, u8)> {
    let (ip, bits) = subnet.split_once('/')?;
    let ip: std::net::Ipv4Addr = ip.parse().ok()?;
    let bits: u8 = bits.parse().ok().filter(|b| (8..=30).contains(b))?;
    (u32::from(ip) & !prefix_mask(bits) == 0).then_some((ip, bits))
}

/// `bits` leading ones, as a netmask.
pub fn prefix_mask(bits: u8) -> u32 {
    u32::MAX.checked_shl(32 - u32::from(bits)).unwrap_or(0)
}

/// The directed broadcast address of `subnet` (`subnet_of`'s reading).
pub fn broadcast_of(network: std::net::Ipv4Addr, bits: u8) -> std::net::Ipv4Addr {
    std::net::Ipv4Addr::from(u32::from(network) | !prefix_mask(bits))
}

/// A Wake-on-LAN magic packet for `mac`: six bytes of `0xff`, then the
/// address sixteen times.
pub fn magic_packet(mac: [u8; 6]) -> [u8; 102] {
    let mut packet = [0xff; 102];
    for n in 0..16 {
        packet[6 + n * 6..12 + n * 6].copy_from_slice(&mac);
    }
    packet
}

/// A host that answers a `wake` command (FL23): it sends a magic packet on
/// its own network for a machine of the person's that sleeps there.
pub const WAKE: &str = "wake";

/// The shape of a machine as it announces it (`Announcement::form`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Form {
    Desktop,
    Laptop,
    Mini,
}

/// Why a machine takes no task another hands it
/// (`Announcement::not_accepting_reason`, R-SRV-8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotAccepting {
    /// `sync.accept` is false: `gruntas machines accept on` turns it on.
    AcceptOff,
    /// It draws from its battery: it takes work again on mains power.
    OnBattery,
    /// A reason this device does not know.
    #[serde(other)]
    Other,
}

impl NotAccepting {
    pub fn code(self) -> &'static str {
        match self {
            NotAccepting::AcceptOff => "accept_off",
            NotAccepting::OnBattery => "on_battery",
            NotAccepting::Other => "other",
        }
    }
}

impl Announcement {
    /// Why it is not accepting; None when it accepts. A record that says
    /// no reason (from a host older than R-SRV-8) reads as `AcceptOff`.
    pub fn not_accepting(&self) -> Option<NotAccepting> {
        (!self.accepting).then(|| self.not_accepting_reason.unwrap_or(NotAccepting::AcceptOff))
    }

    /// Whether a teammate's task could run here at all: it announces at
    /// least one cluster, a shareable instance that is ready and a teammate
    /// slot cap. A record without `teammates`, from a host older than
    /// clusters, never is. Room, freshness and admission are the target's
    /// to judge (R-CLU-12).
    pub fn usable_by_teammates(&self) -> bool {
        self.teammates.as_ref().is_some_and(|t| !t.clusters.is_empty() && t.slots.total > 0 && t.shareable.iter().any(|n| self.instances.iter().any(|i| i.name == *n && i.ready)))
    }

    /// The models a teammate's task may ask for: those of the shareable
    /// instances.
    pub fn shareable_models(&self) -> impl Iterator<Item = &str> {
        let shared = self.teammates.as_ref().map_or(&[][..], |t| &t.shareable[..]);
        self.instances.iter().filter(move |i| shared.contains(&i.name)).flat_map(|i| i.models.iter().map(String::as_str))
    }

    /// The copy a shared machine seals to its teammates (the clusters
    /// spec, R-CLU-10, R-CLU-18): what placement needs and no more — its
    /// shareable instances alone, its repositories' origins without their
    /// directories, its capacity, whether it accepts or is asleep (FL10),
    /// and its offer with the people list's time and no spend. None for a
    /// machine that offers teammates nothing.
    pub fn for_teammates(&self, people_list_at: u64) -> Option<Announcement> {
        let t = self.teammates.as_ref()?;
        let offer = Teammates { owner: t.owner.clone(), clusters: t.clusters.clone(), shareable: t.shareable.clone(), slots: t.slots, spend: Vec::new(), people_list_at };
        Some(Announcement {
            device: self.device.clone(),
            name: self.name.clone(),
            os: self.os.clone(),
            version: self.version.clone(),
            online_since_ms: self.online_since_ms,
            // A teammate places by readiness and models: the owner's
            // accounts and their usage stay the owner's (FL18).
            instances: self.instances.iter().filter(|i| t.shareable.contains(&i.name)).map(|i| AnnouncedInstance { login: None, windows: Vec::new(), ..i.clone() }).collect(),
            directories: Vec::new(),
            sessions: Vec::new(),
            capacity: self.capacity,
            repositories: self.repositories.iter().map(|r| AnnouncedRepository { directory: String::new(), origin: r.origin.clone() }).collect(),
            accepting: self.accepting,
            steer: None,
            form: None,
            not_accepting_reason: self.not_accepting_reason,
            assistant_record: 0,
            capabilities: Vec::new(),
            // About the person's own store.
            head_beat: None,
            teammates: Some(offer),
            auto_upgrade: None,
            asleep: self.asleep,
            // The owner's other machines act on it (OC09), never a
            // teammate's.
            working: false,
            features: self.features.clone(),
            attended: self.attended,
            bookable_memory: self.bookable_memory,
            task_sizes: self.task_sizes.clone(),
            // Let for the person's own tasks alone (OC07), so never said to
            // a teammate, whose task runs in a sandbox instead.
            commands: None,
            // A teammate never wakes the owner's machines: no addresses
            // leave the owner's own devices (FL23).
            wake: Vec::new(),
            subnets: Vec::new(),
            // Trust travels only among the person's own machines (FL21): a
            // teammate's task needs a clone its owner trusted.
            clones_on_demand: false,
            cloned: Vec::new(),
            // A teammate's chats are routed by their own machines.
            routes_chats: false,
            // A title is content: the owner's own devices alone read it.
            held: Vec::new(),
            fetch_from: None,
            cant_fetch: Vec::new(),
            // An address, as `wake`'s are.
            tailnet: None,
        })
    }

    /// Whether it has a clone of `origin` to start from (FL21): a trusted
    /// repository of the person's, or one gruntas's store cloned.
    pub fn has_clone(&self, origin: &str) -> bool {
        self.repositories.iter().any(|r| r.origin == origin) || self.cloned.iter().any(|o| o == origin)
    }

    /// Whether it names the capability `c` (`STATE`).
    pub fn can(&self, c: &str) -> bool {
        self.capabilities.iter().any(|x| x == c)
    }
}

/// A machine's `steer` setting as it announces it (`Announcement::steer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Steer {
    Children,
    Attended,
    Any,
    #[serde(other)]
    Other,
}

/// How loaded a machine is (R-ALLOC-1, D5). Build and agent slots are the
/// machine-wide pools of `gruntas_harness::slots`, counted without taking
/// one; load and memory are read from the OS, since build slots see only
/// the build commands gruntas itself runs.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capacity {
    /// Logical cores.
    pub cores: u32,
    /// The 1-minute load average.
    pub load_1m: f64,
    /// Memory free for new work (available, not merely unused), in bytes.
    pub free_memory: u64,
    /// Linux's memory pressure, `/proc/pressure/memory`'s `some avg10`: the
    /// percentage of the last 10 s some task stalled waiting for memory.
    /// Absent where the OS has none, and from a machine older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_pressure: Option<f64>,
    pub build_slots: Slots,
    pub agent_slots: Slots,
}

/// A slot pool's occupancy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Slots {
    pub in_use: u32,
    pub total: u32,
}

/// One trusted repository a machine offers: the directory, as on
/// `directories`, and its git origin, normalised.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnouncedRepository {
    pub directory: String,
    /// `normalise_origin` of its `origin` remote: `github.com/acme/app`.
    pub origin: String,
}

/// A git remote URL as one string for every way of writing it (D7): the
/// scheme, the user and any password or token, and a `.git` suffix
/// stripped and the host lower-cased, so no credential is ever announced:
/// `git@github.com:Acme/app.git` and `https://github.com/Acme/app` are
/// both `github.com/Acme/app`. None for a URL that names no host (a local
/// path), which no other machine has. A port is dropped too: ssh and https
/// name one repository on different ports.
pub fn normalise_origin(url: &str) -> Option<String> {
    let url = url.trim();
    if url.contains('\\') {
        return None;
    }
    let (host, path) = if let Some((scheme, rest)) = url.split_once("://") {
        if scheme.is_empty() || scheme.eq_ignore_ascii_case("file") {
            return None;
        }
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        // A bracketed IPv6 address ends at its bracket, a port after it
        // dropped; otherwise `host:port`.
        let host = match host.strip_prefix('[') {
            Some(v6) => &host[..v6.find(']')? + 2],
            None => host.rsplit_once(':').filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit())).map_or(host, |(h, _)| h),
        };
        (host, path)
    } else {
        // scp-like: `[user[:secret]@]host:path`, the colon before any slash.
        let head = url.split('/').next().unwrap_or("");
        let rest = head.rfind('@').map_or(url, |i| &url[i + 1..]);
        let (host, path) = rest.split_once(':')?;
        if host.len() < 2 {
            return None;
        }
        (host, path)
    };
    let path = path.split(['?', '#']).next().unwrap_or("").trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path).trim_end_matches('/');
    let origin = format!("{}/{path}", host.to_ascii_lowercase());
    // Fails closed: a secret that broke the reading (one with a `/`, `#`
    // or `:` in it) leaves an `@` or a bare `:` behind, and a real origin
    // has neither in its host.
    let bare = host.strip_prefix('[').map_or(host, |_| "");
    if host.is_empty() || path.is_empty() || bare.contains([':', '@']) || origin.contains('@') || origin.contains(char::is_whitespace) {
        return None;
    }
    Some(origin)
}

/// One of the host's instances, and whether it is ready.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnouncedInstance {
    /// The instance's name: "anthropic".
    pub name: String,
    /// Its readiness report's kind.
    pub kind: String,
    pub ready: bool,
    /// Its readiness state: "ready", "keyNotSet".
    pub state: String,
    /// The readiness report's fix line, when it is not ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    /// Model ids, newest first.
    #[serde(default)]
    pub models: Vec<String>,
    /// The last limits frame seen for it, if any. One an older device
    /// cannot read (a state added since) reads as none, rather than
    /// refusing the whole record.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub limit: Option<LimitStatus>,
    /// The login it is signed in as, as an opaque key (FL18): instances
    /// on one account, on any of the person's machines, share it, and it
    /// never spells the account. None from a host older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
    /// Every usage window its login last reported and that is not stale
    /// yet, newest first, `MAX_WINDOWS` at most (FL18): what spending
    /// tokens before a reset reads. Beside `limit`, which older devices
    /// read. Empty from a host older than it; a list this device cannot
    /// read reads as empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_list")]
    pub windows: Vec<AnnouncedWindow>,
}

impl AnnouncedInstance {
    /// Its account is at a usage limit at `now_ms` (A15): a window, or the
    /// last limits frame, says so and has not reset since.
    pub fn limited(&self, now_ms: i64) -> bool {
        let spent = |status: LimitState, resets_at_ms: Option<i64>| status == LimitState::Limited && resets_at_ms.is_none_or(|at| at > now_ms);
        self.limit.as_ref().is_some_and(|l| spent(l.status, l.resets_at_ms)) || self.windows.iter().any(|w| spent(w.status, w.resets_at_ms))
    }
}

/// One usage window of an instance's login, as last reported (FL18).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnouncedWindow {
    /// The window as the provider names it: `five_hour`, `seven_day`.
    pub window: String,
    pub status: LimitState,
    /// How much of it is used, 0–100, when the provider said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<f64>,
    /// When it resets, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_ms: Option<i64>,
    /// When the reading was taken, in milliseconds since the Unix epoch:
    /// a reader holds it to the window's length.
    pub seen_at_ms: i64,
}

/// A list that does not read reads as empty.
fn lenient_list<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(d: D) -> Result<Vec<T>, D::Error> {
    Ok(lenient(d)?.unwrap_or_default())
}

fn lenient<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(d: D) -> Result<Option<T>, D::Error> {
    let v = Option::<serde_json::Value>::deserialize(d)?;
    Ok(v.and_then(|v| serde_json::from_value(v).ok()))
}

impl Announcement {
    /// The record's bounds, held on seal (the host trims before it seals)
    /// and on open.
    pub fn check(&self) -> Result<(), String> {
        // First, so nothing the host wrote reaches an error below unchecked.
        // The device list's rule for a name: no control, format or
        // separator characters, so a path cannot be spoofed by a bidi
        // override either.
        if self.strings().any(|s| s.chars().any(refused_in_name)) {
            return Err("the announcement has a control character in it".into());
        }
        if self.name.len() > MAX_NAME {
            return Err(format!("the announcement's name is longer than {MAX_NAME} bytes"));
        }
        if self.os.len() > MAX_OS {
            return Err(format!("the announcement's OS is longer than {MAX_OS} bytes"));
        }
        if self.instances.len() > MAX_INSTANCES {
            return Err(format!("the announcement lists more than {MAX_INSTANCES} instances"));
        }
        if let Some(i) = self.instances.iter().find(|i| i.models.len() > MAX_MODELS) {
            return Err(format!("the announcement lists more than {MAX_MODELS} models for {}", i.name));
        }
        if let Some(i) = self.instances.iter().find(|i| i.windows.len() > MAX_WINDOWS || i.login.as_ref().is_some_and(|l| l.len() > MAX_LOGIN)) {
            return Err(format!("the announcement lists more than {MAX_WINDOWS} usage windows, or a login key longer than {MAX_LOGIN} bytes, for {}", i.name));
        }
        if self.instances.iter().flat_map(|i| &i.windows).any(|w| w.used_percent.is_some_and(|u| !u.is_finite() || !(0.0..=100.0).contains(&u))) {
            return Err("the announcement has a usage window whose use is not a percentage".into());
        }
        if self.directories.len() > MAX_DIRECTORIES {
            return Err(format!("the announcement lists more than {MAX_DIRECTORIES} directories"));
        }
        if self.sessions.len() > MAX_SESSIONS {
            return Err(format!("the announcement lists more than {MAX_SESSIONS} sessions"));
        }
        if self.held.len() > MAX_HELD || self.held.iter().any(|h| h.title.len() > MAX_HELD_TEXT || h.project.len() > MAX_HELD_TEXT) {
            return Err(format!("the announcement lists more than {MAX_HELD} held sessions, or a title or project longer than {MAX_HELD_TEXT} bytes"));
        }
        if self.capabilities.len() > MAX_CAPABILITIES {
            return Err(format!("the announcement names more than {MAX_CAPABILITIES} capabilities"));
        }
        if let Some(t) = &self.teammates {
            if t.clusters.len() > MAX_CLUSTERS || t.shareable.len() > MAX_INSTANCES {
                return Err(format!("the announcement lists more than {MAX_CLUSTERS} clusters or {MAX_INSTANCES} shareable instances"));
            }
            if t.spend.len() > MAX_SPEND || t.spend.iter().any(|s| !s.usd.is_finite()) {
                return Err(format!("the announcement lists more than {MAX_SPEND} teammate spend rows, or a cost that is not a number"));
            }
            if t.slots.in_use > t.slots.total {
                return Err("the announcement has more teammate slots in use than it has".into());
            }
        }
        if self.wake.len() > MAX_WAKE || self.subnets.len() > MAX_SUBNETS || self.wake.iter().any(|w| w.subnets.len() > MAX_SUBNETS) {
            return Err(format!("the announcement lists more than {MAX_WAKE} interfaces to wake it by, or more than {MAX_SUBNETS} subnets"));
        }
        if self.repositories.len() > MAX_REPOSITORIES || self.cloned.len() > MAX_REPOSITORIES {
            return Err(format!("the announcement lists more than {MAX_REPOSITORIES} repositories"));
        }
        if self.cant_fetch.len() > MAX_FETCH_FROM || self.fetch_from.as_ref().is_some_and(|f| f.urls.len() > MAX_FETCH_FROM || f.direct.len() > MAX_FETCH_FROM) {
            return Err(format!("the announcement names more than {MAX_FETCH_FROM} repositories to fetch"));
        }
        if self.tailnet.as_ref().is_some_and(|t| t.name.len() > MAX_TAILNET_TEXT || t.dns_name.len() > MAX_TAILNET_TEXT || t.ips.len() > MAX_TAILNET_IPS) {
            return Err(format!("the announcement's tailnet node has a name longer than {MAX_TAILNET_TEXT} bytes, or more than {MAX_TAILNET_IPS} addresses"));
        }
        if self.capacity.is_some_and(|c| !c.load_1m.is_finite() || c.load_1m < 0.0) {
            return Err("the announcement's load is not a number of zero or more".into());
        }
        // Strict on purpose: a capacity no machine could have is a host's
        // bug or a forgery, and the whole record is refused rather than
        // placed on.
        if self.capacity.is_some_and(|c| c.cores == 0 || c.build_slots.in_use > c.build_slots.total || c.agent_slots.in_use > c.agent_slots.total) {
            return Err("the announcement's capacity has no cores, or more slots in use than it has".into());
        }
        let json = serde_json::to_vec(self).map_err(|e| format!("the announcement does not encode: {e}"))?;
        if json.len() > MAX_JSON {
            return Err(format!("the announcement is {} bytes, more than {MAX_JSON}", json.len()));
        }
        Ok(())
    }

    fn strings(&self) -> impl Iterator<Item = &str> {
        let top = [&self.device, &self.name, &self.os, &self.version].into_iter().map(String::as_str);
        let instances = self.instances.iter().flat_map(|i| {
            let own = [&i.name, &i.kind, &i.state].into_iter().chain(&i.fix).chain(&i.models).chain(i.limit.as_ref().and_then(|l| l.window.as_ref())).chain(&i.login).chain(i.windows.iter().map(|w| &w.window));
            own.map(String::as_str)
        });
        let repositories = self.repositories.iter().flat_map(|r| [r.directory.as_str(), r.origin.as_str()]);
        let teammates = self.teammates.iter().flat_map(|t| std::iter::once(t.owner.as_str()).chain(t.shareable.iter().map(String::as_str)).chain(t.clusters.iter().flat_map(|c| [c.workspace.as_str(), c.cluster.as_str()])).chain(t.spend.iter().flat_map(|s| [s.teammate.as_str(), s.name.as_str(), s.instance.as_str()])));
        let upgrade = self.auto_upgrade.iter().flat_map(|u| u.reason.iter().chain(&u.staged)).map(String::as_str);
        let wake = self.wake.iter().flat_map(|w| std::iter::once(w.mac.as_str()).chain(w.subnets.iter().map(String::as_str))).chain(self.subnets.iter().map(String::as_str));
        let tailnet = self.tailnet.iter().flat_map(|t| [t.name.as_str(), t.dns_name.as_str()]);
        top.chain(instances).chain(wake).chain(tailnet).chain(self.directories.iter().map(String::as_str)).chain(self.sessions.iter().map(String::as_str)).chain(self.held.iter().flat_map(|h| [h.session.as_str(), h.title.as_str(), h.project.as_str()].into_iter().chain(h.accepted_as.as_deref()))).chain(repositories).chain(self.cloned.iter().chain(&self.cant_fetch).chain(self.fetch_from.iter().flat_map(|f| &f.urls)).map(String::as_str)).chain(self.capabilities.iter().map(String::as_str)).chain(teammates).chain(upgrade)
    }
}

/// `a` sealed to the person's devices, bound to `me`, this device: the
/// record must be within its bounds and about `me`, and is padded with
/// spaces to a multiple of `PAD` bytes first.
pub fn seal(a: &Announcement, keys: &UserKeys, current_generation: u32, me: &DeviceId) -> Result<Vec<u8>, String> {
    a.check()?;
    if a.device != me.to_string() {
        return Err(format!("the announcement is about device {}, not this one ({me})", a.device));
    }
    let mut json = serde_json::to_vec(a).map_err(|e| format!("the announcement does not encode: {e}"))?;
    json.resize(json.len().div_ceil(PAD) * PAD, b' ');
    e2e::seal_to_person(keys, current_generation, Label::Presence, &me.0, &json).map_err(|e| e.0)
}

/// `a`'s teammates' copy (`for_teammates`) sealed to `to`, the devices of
/// each person on the machine's pinned people list who shares a cluster
/// with it, and signed by `signer`, this device's (`me`) signing key
/// (`e2e::seal_to_devices`): teammates share no user key with the owner.
/// Padded as `seal` pads.
pub fn seal_for_teammates(a: &Announcement, me: &DeviceId, signer: &e2e::SigningKey, to: &[e2e::DevicePublic]) -> Result<Vec<u8>, String> {
    a.check()?;
    if a.device != me.to_string() {
        return Err(format!("the announcement is about device {}, not this one ({me})", a.device));
    }
    if a.teammates.is_none() {
        return Err("the announcement offers teammates nothing".into());
    }
    let mut json = serde_json::to_vec(a).map_err(|e| format!("the announcement does not encode: {e}"))?;
    json.resize(json.len().div_ceil(PAD) * PAD, b' ');
    e2e::seal_to_devices(e2e::LABEL_TEAMMATE_PRESENCE_V1, e2e::LABEL_TEAMMATE_PRESENCE_V1_KEY, me, signer, to, &json).map_err(|e| e.0)
}

/// A teammate's machine's announcement (`seal_for_teammates`), opened with
/// this device's key `me`. `owner` is the machine's owner's device list,
/// verified, whose root the people list this device pins names: the
/// record must come from a device on it (not the recovery device), carry
/// that device's signature, be about it, offer teammates something, name
/// that root as its owner, and be within its bounds. The name and OS are
/// the list's, as `open` takes them.
pub fn open_from_teammate(sealed: &[u8], device: &DeviceId, owner: &Chain, me: &e2e::DeviceKey) -> Result<Announcement, String> {
    let listed = owner.devices().iter().find(|d| d.id() == *device).ok_or_else(|| format!("device {device} is not on its owner's device list"))?;
    if listed.kind == Kind::Recovery {
        return Err(format!("device {device} is a recovery kit, which announces nothing"));
    }
    if sealed.len() > e2e::DEVICES_OVERHEAD + e2e::MAX_DEVICE_RECIPIENTS * e2e::DEVICE_RECIPIENT + MAX_JSON.div_ceil(PAD) * PAD {
        return Err(format!("the announcement from {device} is longer than gruntas reads"));
    }
    let json = e2e::open_from_devices(sealed, e2e::LABEL_TEAMMATE_PRESENCE_V1, e2e::LABEL_TEAMMATE_PRESENCE_V1_KEY, device, &listed.signing, me).map_err(|e| e.0)?;
    let mut a: Announcement = serde_json::from_slice(&json).map_err(|e| format!("the announcement from {device} does not decode: {}", e.to_string().escape_debug()))?;
    a.check()?;
    if a.device != device.to_string() {
        return Err(format!("the announcement from {device} is about another device ({})", a.device));
    }
    match &a.teammates {
        Some(t) if t.owner.eq_ignore_ascii_case(&e2e::hex(&owner.root())) => {}
        Some(_) => return Err(format!("the announcement from {device} names another owner")),
        None => return Err(format!("the announcement from {device} offers teammates nothing")),
    }
    a.name = listed.name.clone();
    a.os = listed.os.clone();
    Ok(a)
}

/// The announcement `device` sealed, opened. It must come from a device on
/// the verified list `chain` (not the recovery device, which runs nothing),
/// open bound to `device`, be about `device` and be within its bounds. The
/// name and OS returned are the list's: the record's copy is the host's
/// claim, and the list is the word on what a device is called.
pub fn open(sealed: &[u8], device: &DeviceId, keys: &UserKeys, chain: &Chain) -> Result<Announcement, String> {
    let listed = chain.devices().iter().find(|d| d.id() == *device).ok_or_else(|| format!("device {device} is not on your device list"))?;
    if listed.kind == Kind::Recovery {
        return Err(format!("device {device} is your recovery kit, which announces nothing"));
    }
    let generation = e2e::person_generation(sealed).map_err(|e| e.0)?;
    if sealed.len() > e2e::PERSON_OVERHEAD + MAX_JSON.div_ceil(PAD) * PAD {
        return Err(format!("the announcement from {device} is longer than {MAX_JSON} bytes"));
    }
    // Any device that ever held an older generation could have sealed one
    // under it, a device removed since included.
    if generation < chain.generation() {
        return Err(format!("the announcement from {device} is sealed under user key generation {generation}, older than the generation {} your machine list names current. It opens once {device} catches up with the machine list (gruntas machines) and announces itself again", chain.generation()));
    }
    let json = e2e::open_from_person(sealed, Label::Presence, &device.0, keys).map_err(|e| e.0)?;
    // serde's message can quote what the host wrote, so it is escaped.
    let mut a: Announcement = serde_json::from_slice(&json).map_err(|e| format!("the announcement from {device} does not decode: {}", e.to_string().escape_debug()))?;
    a.check()?;
    if a.device != device.to_string() {
        return Err(format!("the announcement from {device} is about another device ({})", a.device));
    }
    a.name = listed.name.clone();
    a.os = listed.os.clone();
    Ok(a)
}
