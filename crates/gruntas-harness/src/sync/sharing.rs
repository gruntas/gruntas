//! Sharing this machine with a cluster (the clusters spec, D9–D16, D25,
//! R-CLU-8 – R-CLU-10): what the machine's owner said it offers teammates,
//! kept on the machine itself in `sharing.json` in gruntas's home.
//!
//! Only the owner's device or terminal changes it. `gruntas cluster join`
//! and `leave` on this machine sign a cluster record
//! (`gruntas_client::cluster`) with this device's key and write it here and
//! to the registry; from another of the owner's machines they write the
//! record to the registry, and this machine takes it up (`take_up`) only
//! once it verifies against the owner's own device list and is newer than
//! what it holds. So a registry row can neither put this machine in a
//! cluster nor take it out: a forged record is refused, an older one is
//! ignored, and one withheld changes nothing.
//!
//! A shareable instance is one the owner marked, and only an API-key or
//! gateway instance can be (`shareable`): a subscription login, or any
//! interactive login, never, with no override. A shareable instance is
//! shared to every cluster the machine is in (D13). One teammate slot cap
//! holds across every cluster and workspace, counted out of the agent
//! slots: half of them, rounded up, unless the owner set it (D16).

use crate::instances::Resolved;
use gruntas_client::cluster::{Record, SignedRecord, State};
use gruntas_client::device_chain::Chain;
use gruntas_client::e2e::{DeviceId, SigningKey};
use gruntas_client::presence::{ClusterRef, Slots, Teammates};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

/// The file in gruntas's home.
pub const FILE: &str = "sharing.json";

/// What this machine offers teammates, as its owner set it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sharing {
    /// The instances marked shareable, by name.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub shareable: BTreeSet<String>,
    /// The teammate slot cap the owner set; half the agent slots, rounded
    /// up, when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub teammate_slots: Option<u32>,
    /// Every cluster record this machine holds about itself: the newest
    /// revision of each, in or left.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clusters: Vec<Membership>,
    /// The workspace this machine was last asked about, for `gruntas
    /// status`'s nudge to name without asking the registry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<Workspace>,
    /// An older `gruntas server install` asked whether to share, once; none
    /// asks now (R-ONB-33). Kept so its file still reads.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
    /// `gruntas status` nudged, once.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nudged: bool,
}

/// One cluster this machine has a record for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Membership {
    pub workspace: String,
    pub cluster: String,
    pub revision: u64,
    #[serde(rename = "in")]
    pub joined: bool,
}

/// A workspace as the registry named it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: String,
    pub name: String,
    /// More than one member, as far as this machine knows.
    #[serde(default)]
    pub shared: bool,
}

impl Sharing {
    /// The file in `home`; none there is nothing shared. One that cannot be
    /// read shares nothing either, and says why.
    pub fn load(home: &Path) -> Result<Sharing, String> {
        match std::fs::read(home.join(FILE)) {
            Ok(b) => serde_json::from_slice(&b)
                .map_err(|e| format!("{} could not be read: {e}", home.join(FILE).display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Sharing::default()),
            Err(e) => Err(format!(
                "{} could not be read: {e}",
                home.join(FILE).display()
            )),
        }
    }

    pub fn save(&self, home: &Path) -> Result<(), String> {
        std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        crate::daemon::registry::write_private(home, FILE, &bytes)
            .map_err(|e| format!("{} could not be written: {e}", home.join(FILE).display()))
    }

    /// The clusters it is in.
    pub fn joined(&self) -> impl Iterator<Item = &Membership> {
        self.clusters.iter().filter(|m| m.joined)
    }

    /// Private: in no cluster (D10).
    pub fn private(&self) -> bool {
        self.joined().next().is_none()
    }

    pub fn membership(&self, workspace: &str, cluster: &str) -> Option<&Membership> {
        self.clusters
            .iter()
            .find(|m| m.workspace == workspace && m.cluster == cluster)
    }

    /// The teammate slot cap with `agent_slots` on the machine.
    pub fn cap(&self, agent_slots: u32) -> u32 {
        self.teammate_slots
            .unwrap_or_else(|| default_slots(agent_slots))
            .min(agent_slots)
    }

    /// Marks `instance` shareable or not. Marking is refused for an
    /// instance `shareable` refuses, whatever path asks.
    pub fn mark(&mut self, instance: &Resolved, on: bool) -> Result<(), String> {
        if on {
            shareable(instance)?;
            self.shareable.insert(instance.name.clone());
        } else {
            self.shareable.remove(&instance.name);
        }
        Ok(())
    }

    /// The next record for this machine in `cluster` of `workspace`, signed
    /// by `key`, this machine's own: in with `slots` and the shareable
    /// instances, or left. `owner` is the owner's device list; `machine`
    /// the device the record is about, `signer` the one signing it.
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        workspace: &str,
        cluster: &str,
        joined: bool,
        slots: u32,
        instances: &BTreeSet<String>,
        owner: &Chain,
        machine: DeviceId,
        signer: DeviceId,
        key: &SigningKey,
        now: u64,
    ) -> Result<SignedRecord, String> {
        record(
            self.membership(workspace, cluster)
                .map_or(0, |m| m.revision),
            workspace,
            cluster,
            joined,
            slots,
            instances,
            owner,
            machine,
            signer,
            key,
            now,
        )
    }

    /// Takes up `record` about this machine as the owner's word: kept when
    /// it verifies against `owner`, the machine's own device list, names
    /// `me`, and is newer than the one held. Its instances are marked
    /// shareable (each still held to `shareable` through `registry`) and its
    /// slots become the cap. Whether it changed anything; why it was
    /// refused otherwise.
    pub fn take_up(
        &mut self,
        record: &SignedRecord,
        owner: &Chain,
        me: DeviceId,
        registry: &crate::instances::Registry,
    ) -> Result<bool, String> {
        let r = record.verify(owner).map_err(|e| e.to_string())?;
        if r.machine != me {
            return Err("the cluster record is about another machine".into());
        }
        if self
            .membership(&r.workspace, &r.cluster)
            .is_some_and(|m| m.revision >= r.revision)
        {
            return Ok(false);
        }
        if r.state == State::In {
            for name in &r.instances {
                let inst = registry.get(name)?;
                shareable(inst)?;
            }
            self.shareable.extend(r.instances.iter().cloned());
            self.teammate_slots = Some(r.slots);
        }
        self.set(&r.workspace, &r.cluster, r.revision, r.state == State::In);
        Ok(true)
    }

    /// Holds `revision` of the record for `cluster` of `workspace`.
    pub fn set(&mut self, workspace: &str, cluster: &str, revision: u64, joined: bool) {
        let m = Membership {
            workspace: workspace.into(),
            cluster: cluster.into(),
            revision,
            joined,
        };
        match self
            .clusters
            .iter_mut()
            .find(|m| m.workspace == workspace && m.cluster == cluster)
        {
            Some(held) => *held = m,
            None => self.clusters.push(m),
        }
    }

    /// What the announcement says to teammates (R-CLU-10): none while the
    /// machine is in no cluster or shares no instance it has. `owner` is the
    /// owner's device list root, `in_use` the teammate slots taken.
    pub fn teammates(
        &self,
        owner: &[u8; 32],
        present: &[String],
        agent_slots: u32,
        in_use: u32,
    ) -> Option<Teammates> {
        let shareable: Vec<String> = self
            .shareable
            .iter()
            .filter(|n| present.contains(n))
            .take(gruntas_client::presence::MAX_INSTANCES)
            .cloned()
            .collect();
        if self.private() || shareable.is_empty() {
            return None;
        }
        let total = self.cap(agent_slots);
        Some(Teammates {
            owner: gruntas_client::e2e::hex(owner),
            clusters: self
                .joined()
                .take(gruntas_client::presence::MAX_CLUSTERS)
                .map(|m| ClusterRef {
                    workspace: m.workspace.clone(),
                    cluster: m.cluster.clone(),
                })
                .collect(),
            shareable,
            slots: Slots {
                in_use: in_use.min(total),
                total,
            },
            spend: Vec::new(),
            people_list_at: 0,
        })
    }
}

/// The next record after `revision` (0: none yet), signed.
#[allow(clippy::too_many_arguments)]
pub fn record(
    revision: u64,
    workspace: &str,
    cluster: &str,
    joined: bool,
    slots: u32,
    instances: &BTreeSet<String>,
    owner: &Chain,
    machine: DeviceId,
    signer: DeviceId,
    key: &SigningKey,
    now: u64,
) -> Result<SignedRecord, String> {
    let r = Record {
        workspace: workspace.into(),
        cluster: cluster.into(),
        machine,
        revision: revision + 1,
        state: if joined { State::In } else { State::Left },
        slots: if joined { slots } else { 0 },
        instances: if joined {
            instances.iter().cloned().collect()
        } else {
            Vec::new()
        },
        time: now,
        owner: owner.root(),
        signer,
    };
    r.sign(key).map_err(|e| e.to_string())
}

/// Half the agent slots, rounded up (D16).
pub fn default_slots(agent_slots: u32) -> u32 {
    agent_slots.div_ceil(2)
}

/// Whether `inst` may be marked shareable: an API-key or gateway instance
/// (Bedrock and Vertex included). A subscription login, or any interactive
/// login, never may, with no override (D12) — and the refusal says why.
pub fn shareable(inst: &Resolved) -> Result<(), String> {
    let keyed = !inst.api_key_env.is_empty();
    let gateway = inst.backend.as_ref().is_some_and(|b| {
        ["CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_USE_VERTEX"]
            .iter()
            .any(|k| {
                b.env.get(*k).is_some_and(|v| {
                    matches!(
                        v.trim().to_ascii_lowercase().as_str(),
                        "1" | "true" | "yes" | "on"
                    )
                })
            })
    });
    let ok = match inst.kind {
        "claude-code" | "codex-app-server" => keyed || gateway,
        "xai-oauth" => false,
        _ => true,
    };
    if ok {
        return Ok(());
    }
    Err(format!(
        "{} is a {} and is never shared: Anthropic's and OpenAI's terms forbid making a personal account available to others. Share an API key instead: gruntas connect {} --method api-key --shareable",
        inst.name,
        login_word(inst.kind),
        crate::instances::kind_connect(inst.kind).map_or("anthropic", |(vendor, _)| vendor),
    ))
}

/// What a login that is never shared is, in a person's words.
pub fn login_word(kind: &str) -> &'static str {
    match kind {
        "xai-oauth" => "subscription login (SuperGrok)",
        _ => "subscription",
    }
}

/// What the command line says about clusters, as pure functions of what
/// it read (R-CLU-7, R-CLU-11): golden-tested (`tests/clusters.rs`).
pub mod view {
    /// Refused on Free and Pro (R-CLU-7).
    pub const NAMED_ON_BUSINESS: &str =
        "Named clusters are on Business. The default one works now: --on cluster:default";

    /// `default`, as a person sees it: "Acme's default cluster".
    pub fn label(workspace: &str, cluster: &str) -> String {
        format!("{workspace}'s {cluster} cluster")
    }

    /// Why a frozen cluster takes no new tasks (D14).
    pub fn frozen(cluster: &str, workspace: &str, plan: &str) -> String {
        let plan = match plan {
            "free" => "Free",
            "pro" => "Pro",
            "" => "another plan",
            other => other,
        };
        format!(
            "{cluster} is frozen: named clusters are on Business, and {workspace} is on {plan} now. It takes no new tasks until an owner upgrades: gruntas billing"
        )
    }

    /// A cluster the person may not use, or that does not exist.
    pub fn not_yours(cluster: &str) -> String {
        format!("{cluster} isn't a cluster you're in. gruntas cluster lists yours")
    }

    /// A cluster's machines, as `cluster` and `cluster show` list them.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Cluster {
        pub name: String,
        pub frozen: bool,
        pub machines: Vec<Machine>,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Machine {
        pub name: String,
        /// `you`, or the owner's name on the people list.
        pub owner: String,
        pub state: State,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum State {
        /// Announced, with its teammate slots.
        Online {
            in_use: u32,
            total: u32,
        },
        Offline,
        /// In the cluster by its owner's record; nothing announced here yet.
        Shared,
    }

    impl Machine {
        /// Whether it has room for a teammate: none when this device can't
        /// tell.
        pub fn room(&self) -> Option<bool> {
            match self.state {
                State::Online { in_use, total } => Some(in_use < total),
                State::Offline => Some(false),
                State::Shared => None,
            }
        }

        fn state_words(&self) -> String {
            match self.state {
                State::Online { in_use, total } if in_use >= total => {
                    format!("online · full ({in_use} of {total} teammate slots in use)")
                }
                State::Online { in_use, total } => {
                    format!("online · {} of {total} teammate slots free", total - in_use)
                }
                State::Offline => "offline".into(),
                State::Shared => "shared".into(),
            }
        }
    }

    fn machines(n: usize) -> String {
        if n == 1 {
            "1 machine".into()
        } else {
            format!("{n} machines")
        }
    }

    fn summary(c: &Cluster, workspace: &str, plan: &str) -> String {
        if c.frozen {
            return format!(
                "{} · {}",
                machines(c.machines.len()),
                frozen(&c.name, workspace, plan)
            );
        }
        let room = c.machines.iter().filter(|m| m.room() == Some(true)).count();
        let known = c.machines.iter().all(|m| m.room().is_some());
        match (c.machines.len(), room) {
            (0, _) => "no machines yet. Share one: gruntas cluster join ".to_string() + &c.name,
            (n, 0) if known => format!("{} · full", machines(n)),
            (n, 0) => machines(n),
            (n, 1) => format!("{} · 1 has room", machines(n)),
            (n, k) => format!("{} · {k} have room", machines(n)),
        }
    }

    /// `gruntas cluster`: each cluster the person can use, its machine
    /// count and how many have room, then this person's machines in no
    /// cluster.
    pub fn list(workspace: &str, plan: &str, clusters: &[Cluster], private: &[String]) -> String {
        let label_of = |c: &Cluster| {
            if c.name == gruntas_client::people_list::DEFAULT_CLUSTER {
                label(workspace, &c.name)
            } else {
                String::new()
            }
        };
        let name_w = clusters
            .iter()
            .map(|c| c.name.chars().count())
            .max()
            .unwrap_or(0);
        let label_w = clusters
            .iter()
            .map(|c| label_of(c).chars().count())
            .max()
            .unwrap_or(0);
        let mut out = String::new();
        for c in clusters {
            out += &format!(
                "{:name_w$}  {:label_w$}   {}\n",
                c.name,
                label_of(c),
                summary(c, workspace, plan)
            );
        }
        let w = private.iter().map(|n| n.chars().count()).max().unwrap_or(0);
        for name in private {
            out += &format!("{name:w$}  Private (only you)\n");
        }
        out
    }

    /// `gruntas cluster show <c>`: its machines with their owners and states.
    pub fn show(workspace: &str, plan: &str, c: &Cluster) -> String {
        let title = if c.name == gruntas_client::people_list::DEFAULT_CLUSTER {
            label(workspace, &c.name)
        } else {
            c.name.clone()
        };
        let mut out = format!("{title} · {}\n", machines(c.machines.len()));
        if c.frozen {
            out += &format!("{}\n", frozen(&c.name, workspace, plan));
        }
        let name_w = c
            .machines
            .iter()
            .map(|m| m.name.chars().count())
            .max()
            .unwrap_or(0);
        let owner_w = c
            .machines
            .iter()
            .map(|m| m.owner.chars().count())
            .max()
            .unwrap_or(0);
        for m in &c.machines {
            out += &format!(
                "  {:name_w$}  {:owner_w$}  {}\n",
                m.name,
                m.owner,
                m.state_words()
            );
        }
        out
    }

    /// An account offered to teammates, or one never shared, with what it is.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Account {
        pub name: String,
        /// "API key", "gateway", or for one never shared, "subscription".
        pub what: String,
    }

    /// `gruntas cluster join`'s question (D25).
    pub fn join_prompt(
        machine: &str,
        cluster_label: &str,
        accounts: &[Account],
        never: &[Account],
        slots: u32,
        agent_slots: u32,
    ) -> String {
        let offered = accounts
            .iter()
            .map(|a| format!("{} ({})", a.name, a.what))
            .collect::<Vec<_>>()
            .join(", ");
        let never = never
            .iter()
            .map(|a| format!("   [{} is a {} and is never shared]", a.name, a.what))
            .collect::<String>();
        format!(
            "Share {machine} with {cluster_label}? Teammates can run tasks here; you can't see their sessions.\n  Account for their tasks:  {offered}{never}\n  Teammate slots:           {slots} of {agent_slots}\n"
        )
    }

    /// What `cluster join` says once the record is written.
    pub fn joined(machine: &str, cluster: &str) -> String {
        format!("{machine} is shared. Undo: gruntas cluster leave {cluster}")
    }

    /// What `cluster leave` says.
    pub fn left(machine: &str, cluster_label: &str, private: bool) -> String {
        if private {
            format!("{machine} left {cluster_label}. It's private now (only you)")
        } else {
            format!("{machine} left {cluster_label}.")
        }
    }

    /// `gruntas status`'s nudge, once (R-CLU-11).
    pub fn nudge(machine: &str, workspace: &str) -> String {
        format!("{machine} is private. Share it with {workspace}: gruntas cluster join default")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_cap_is_half_the_agent_slots_rounded_up() {
        assert_eq!(
            (
                default_slots(4),
                default_slots(5),
                default_slots(1),
                default_slots(0)
            ),
            (2, 3, 1, 0)
        );
        let s = Sharing {
            teammate_slots: Some(9),
            ..Sharing::default()
        };
        assert_eq!(s.cap(4), 4, "never more than the machine has");
    }

    #[test]
    fn a_machine_in_no_cluster_is_private_and_announces_nothing() {
        let mut s = Sharing::default();
        s.shareable.insert("work-api".into());
        assert!(s.private());
        assert_eq!(s.teammates(&[1; 32], &["work-api".into()], 4, 0), None);
        s.set("ws", "default", 1, true);
        let t = s.teammates(&[1; 32], &["work-api".into()], 4, 0).unwrap();
        assert_eq!(
            (t.slots.total, t.clusters.len(), t.shareable.len()),
            (2, 1, 1)
        );
        assert_eq!(
            s.teammates(&[1; 32], &[], 4, 0),
            None,
            "a shareable instance it no longer has shares nothing"
        );
        s.set("ws", "default", 2, false);
        assert!(s.private());
    }
}
