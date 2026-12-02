//! Rings (the Telegram spec, D7, R-TG-5): what a machine asks the registry
//! to ring the person's phone with, and what a ring's nonce opens.
//!
//! A ring is content-free. It carries a class from the fixed list
//! (`Class`), a count, the machine's name (`machine_name`) and fingerprint
//! (its device id), a nonce of 128 random bits and a deduplication digest
//! (`digest`) of the machine's own id for the event; never anything an agent
//! wrote. The ringing machine keeps each nonce for `NONCE_KEPT` beside what
//! it rang for (`Item`), and answers the `ring` host command with it, so the
//! Mini App opens the right item; an unknown or expired nonce is refused
//! `UNKNOWN_RING`. A nonce is a hint, never authority.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// How long a ringing machine keeps a nonce (D7).
pub const NONCE_KEPT: jiff::SignedDuration = jiff::SignedDuration::from_hours(7 * 24);
/// The refusal of a nonce the machine does not hold, or no longer does.
pub const UNKNOWN_RING: &str = "unknown_ring";
/// The longest machine name a ring carries (D3).
pub const MAX_MACHINE_NAME: usize = 32;

/// What a ring is about: the fixed list the ring relay takes (D3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    /// A decision opened that no rule answered.
    Decision,
    /// A decision answered under one of the person's rules: off by default
    /// at the registry (D8).
    RuleAnswer,
    /// A list finished: off by default at the registry (D8).
    ListFinished,
    ListFailed,
    /// An unfinished list's holder session gone, rung by the list's machine.
    HolderGone,
    /// A session input-required for over 5 minutes, once per stall.
    Stalled,
    /// A tool-permission prompt held for the phone (D12).
    Permission,
    /// The brief is ready (the designated machine).
    Brief,
    /// The evening wrap is ready (the designated machine, D13).
    Wrap,
    /// A step of an approved plan failed (the designated machine).
    PlanFailed,
}

impl Class {
    pub const ALL: [Class; 10] = [Class::Decision, Class::RuleAnswer, Class::ListFinished, Class::ListFailed, Class::HolderGone, Class::Stalled, Class::Permission, Class::Brief, Class::Wrap, Class::PlanFailed];

    /// Its name on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            Class::Decision => "decision",
            Class::RuleAnswer => "rule_answer",
            Class::ListFinished => "list_finished",
            Class::ListFailed => "list_failed",
            Class::HolderGone => "holder_gone",
            Class::Stalled => "stalled",
            Class::Permission => "permission",
            Class::Brief => "brief",
            Class::Wrap => "wrap",
            Class::PlanFailed => "plan_failed",
        }
    }
}

/// What a ring was for, as the ringing machine keeps it beside the nonce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "what", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Item {
    /// One of this machine's decisions, on its list.
    Decision { decision: String, project: String, list: String },
    /// One of this machine's lists.
    List { project: String, list: String },
    /// One of this machine's sessions.
    Session { session: String },
    /// A brief kept in the notebook, by its id.
    Brief { brief: String },
    /// An evening wrap kept with the briefs, by its id.
    Wrap { wrap: String },
    /// A step of an approved plan, from 0.
    PlanStep { plan: String, step: u32 },
}

/// What a `ring` host command asks: the nonce a ring carried.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RingQuery {
    pub nonce: String,
}

/// The answer to a `ring`: what the nonce names, and when it was rung
/// (RFC 3339, the machine's clock).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Rang {
    pub class: Class,
    pub item: Item,
    pub at: String,
}

/// One ring as a machine asks the registry for it (D7, D15): the whole of
/// what leaves the machine. `machine` is `machine_name`'s; `fingerprint`
/// the machine's device id, hex; `nonce` 32 hex digits; `digest` 64.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RingRequest {
    pub class: Class,
    pub count: u32,
    pub machine: String,
    pub fingerprint: String,
    pub nonce: String,
    pub digest: String,
}

/// A fresh nonce: 128 random bits, 32 lower-case hex digits.
pub fn nonce() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("the operating system's random number generator failed");
    crate::e2e::hex(&b)
}

/// Whether `s` is shaped as a nonce: 32 lower-case hex digits.
pub fn nonce_shaped(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The deduplication digest of the machine's own id for an event:
/// HMAC-SHA-256 under `key`, a secret the machine keeps, hex. Keyed, so a
/// registry that guesses an event's id (a project, a list key and a time)
/// cannot confirm the guess; deduplication needs it stable on this machine
/// only.
pub fn digest(key: &[u8], event: &str) -> String {
    use chacha20poly1305::aead::KeyInit as _;
    use hmac::Mac as _;
    let mut m = hmac::Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes any key length");
    m.update(event.as_bytes());
    crate::e2e::hex(&m.finalize().into_bytes())
}

/// A machine's name as a ring carries it (D3): letters, digits, `.`, `_`
/// and `-`, each other character a `-`, at most `MAX_MACHINE_NAME`; `machine`
/// for a name with none of them.
pub fn machine_name(name: &str) -> String {
    let n: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' }).take(MAX_MACHINE_NAME).collect();
    if n.chars().all(|c| c == '-') { "machine".into() } else { n }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_name_is_cut_to_what_the_relay_takes() {
        assert_eq!(machine_name("build-box"), "build-box");
        assert_eq!(machine_name("Ada’s MacBook Pro"), "Ada-s-MacBook-Pro");
        assert_eq!(machine_name(&"a".repeat(40)).len(), MAX_MACHINE_NAME);
        assert_eq!(machine_name("  "), "machine");
    }

    #[test]
    fn a_nonce_is_128_random_bits() {
        let (a, b) = (nonce(), nonce());
        assert!(nonce_shaped(&a) && nonce_shaped(&b));
        assert_ne!(a, b);
        assert!(!nonce_shaped("ABCDEF0123456789abcdef0123456789"));
    }

    #[test]
    fn a_digest_is_keyed_by_the_machine() {
        let event = "list_failed:github.com/acme/app\u{0}train\u{0}2026-12-02T10:00:00Z";
        assert_eq!(digest(b"k1", event), digest(b"k1", event));
        assert_ne!(digest(b"k1", event), digest(b"k2", event));
        assert_eq!(digest(b"k1", event).len(), 64);
    }

    #[test]
    fn every_class_names_itself_on_the_wire() {
        for c in Class::ALL {
            assert_eq!(serde_json::to_value(c).unwrap(), serde_json::json!(c.as_str()));
        }
    }
}
