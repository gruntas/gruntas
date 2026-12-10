//! The `remote` setting (Telegram spec, D10, D11, R-TG-8): how much a
//! browser device may do on this machine, and the `lower` command's
//! settings, each from narrowest to widest.
//!
//! - `off`: `ping`.
//! - `answer`: adds `lists` and `decide`.
//! - `steer` (the default, the browser device's allowance before it): adds
//!   `message`, `interrupt` and `assistantRequest` (a request to Gruntas,
//!   moved from `full` by the chat-first Telegram spec, D6).
//! - `full`: adds `read`, `changes` and `ledger`.
//!
//! A chat act (`chat::ChatAct`) is held to the level of the command it does
//! as the Mini App sends it, though no device signs it (D6).
//!
//! `lower` is taken from a browser at every level, `off` included: it only
//! ever narrows (`narrows`). Every other command is never a browser's
//! (`not_for_browser`). A host checks the level by the kind of the sending
//! device on its verified list, never by what the command says
//! (`host_command::open_command`). Only a person at a terminal raises it
//! (`gruntas remote <level>`, `gruntas config set remote <level>`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The setting's key in the global config.
pub const KEY: &str = "remote";

/// The global config's key for the `permissions` setting (D12): off, deny
/// or allow. Not `permissions`, which holds Claude Code's rules object.
pub const PERMISSION_PROMPTS_KEY: &str = "permissionPrompts";

/// How much a browser device may do on a machine, narrowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Remote {
    Off,
    Answer,
    #[default]
    Steer,
    Full,
}

/// Each level and the commands it adds to the one below.
const ADDS: [(Remote, &[&str]); 4] = [
    (Remote::Off, &["ping", "lower"]),
    (Remote::Answer, &["lists", "decide", "ring", "showDecision"]),
    // `continue`: a `take` from the synced log, its host asleep (central
    // state D18).
    (
        Remote::Steer,
        &["message", "interrupt", "continue", "assistantRequest"],
    ),
    (Remote::Full, &["read", "changes", "ledger"]),
];

impl Remote {
    pub const ALL: [Remote; 4] = [Remote::Off, Remote::Answer, Remote::Steer, Remote::Full];
    pub const NAMES: [&'static str; 4] = ["off", "answer", "steer", "full"];

    pub fn name(self) -> &'static str {
        Remote::NAMES[self as usize]
    }

    pub fn parse(s: &str) -> Result<Remote, String> {
        let s = s.trim();
        Remote::ALL
            .into_iter()
            .find(|r| r.name() == s)
            .ok_or_else(|| {
                format!(
                    "{:?} is not a remote setting — use {}",
                    s.escape_debug().to_string(),
                    Remote::NAMES.join(", ")
                )
            })
    }

    /// The lowest level that takes `command` from a browser; none for a
    /// command a browser never sends.
    pub fn needed(command: &str) -> Option<Remote> {
        ADDS.iter()
            .find(|(_, adds)| adds.contains(&command))
            .map(|(r, _)| *r)
    }

    /// Whether a browser may send `command` here.
    pub fn takes(self, command: &str) -> bool {
        Remote::needed(command).is_some_and(|n| n <= self)
    }

    /// Every command a browser may send here, in level order.
    pub fn commands(self) -> Vec<&'static str> {
        ADDS.iter()
            .filter(|(r, _)| *r <= self)
            .flat_map(|(_, adds)| adds.iter().copied())
            .collect()
    }
}

/// A setting the `lower` command narrows (D10, D11): any of them, from
/// any device, at every remote level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Lowered {
    Remote,
    Steer,
    Decide,
    Permissions,
}

impl Lowered {
    pub const ALL: [Lowered; 4] = [
        Lowered::Remote,
        Lowered::Steer,
        Lowered::Decide,
        Lowered::Permissions,
    ];

    /// Its name, as the `lower` command and the spec say it.
    pub fn name(self) -> &'static str {
        match self {
            Lowered::Remote => KEY,
            Lowered::Steer => "steer",
            Lowered::Decide => "decide",
            Lowered::Permissions => "permissions",
        }
    }

    /// Its key in the global config. `permissions` (D12) is kept under
    /// `permissionPrompts`: the config's `permissions` is Claude Code's
    /// rules object (`allow`, `deny`, `defaultMode`), which a value of this
    /// setting must never be written over.
    pub fn key(self) -> &'static str {
        match self {
            Lowered::Permissions => PERMISSION_PROMPTS_KEY,
            other => other.name(),
        }
    }

    /// Its values, narrowest first: `steer` and `decide` as the `steer`
    /// setting names them, `permissions` as the spec's D12 does.
    pub fn values(self) -> &'static [&'static str] {
        match self {
            Lowered::Remote => &Remote::NAMES,
            Lowered::Steer | Lowered::Decide => &["children", "attended", "any"],
            Lowered::Permissions => &["off", "deny", "allow"],
        }
    }

    /// Where `value` stands, narrowest 0; none for no value of this setting.
    pub fn rank(self, value: &str) -> Option<usize> {
        self.values().iter().position(|v| *v == value)
    }

    /// Whether `value` is no wider than `current`: what `lower` applies.
    /// A current value the setting does not know is taken as its
    /// narrowest, so nothing but the narrowest value is applied over it.
    pub fn narrows(self, value: &str, current: &str) -> bool {
        let current = self.rank(current).unwrap_or(0);
        self.rank(value).is_some_and(|v| v <= current)
    }

    /// The command a person runs on a terminal to set `value`.
    pub fn raise_with(self, value: &str) -> Option<String> {
        match self {
            Lowered::Remote => Some(format!("gruntas remote {value}")),
            Lowered::Steer | Lowered::Decide | Lowered::Permissions => {
                Some(format!("gruntas config set {} {value}", self.name()))
            }
        }
    }
}
