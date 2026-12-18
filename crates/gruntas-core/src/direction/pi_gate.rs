//! The pi gate's handshake: pi runs no call the daemon's permission check
//! did not allow. U04 builds the gate (the pi extension), U07 the engine
//! that runs pi.
//!
//! 1. **Loaded.** The engine starts pi with a fresh nonce in
//!    [`NONCE_ENV`]. The gate, as it loads, sends [`GateMessage::Loaded`]
//!    with that nonce. The engine runs no turn until [`proves_loaded`]
//!    holds: a pi without the gate, or with another's, never runs.
//! 2. **Each call.** The gate sends [`GateMessage::Ask`] for each tool
//!    call, before it runs, and the daemon answers with a [`GateAnswer`]
//!    from its [`PermissionCheck`].
//! 3. **Fail closed.** The gate runs a call only when [`allows`] holds: an
//!    answer to that call that allows it. No answer (a timeout, the daemon
//!    gone), an answer to another call, or a verdict this side does not
//!    know refuses.
//!
//! The messages are JSON lines in both directions; unknown fields are
//! ignored, so either side can add one.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The environment variable the engine puts the gate's nonce in.
pub const NONCE_ENV: &str = "GRUNTAS_PI_GATE_NONCE";

/// What the gate sends the daemon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum GateMessage {
    /// The gate loaded, echoing the nonce it was started with.
    Loaded { nonce: String },
    /// May this call run?
    Ask(CallAsk),
}

/// One tool call the gate asks about.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CallAsk {
    /// pi's id for the call, which the answer names.
    pub call: String,
    pub tool: String,
    #[serde(default)]
    pub input: serde_json::Value,
}

/// The daemon's answer to one call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateAnswer {
    pub call: String,
    pub verdict: Verdict,
}

/// Whether a call runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Verdict {
    Allow,
    /// Refused, with the line the agent is told.
    Deny { reason: String },
    /// One a newer side added: refuses.
    #[serde(other)]
    Unknown,
}

/// Whether the gate proved itself loaded: a `Loaded` with the nonce the
/// engine started it with. An empty nonce proves nothing.
pub fn proves_loaded(message: Option<&GateMessage>, nonce: &str) -> bool {
    matches!(message, Some(GateMessage::Loaded { nonce: n }) if !nonce.is_empty() && n == nonce)
}

/// Whether `call` runs: only on an answer to it that allows it.
pub fn allows(answer: Option<&GateAnswer>, call: &str) -> bool {
    matches!(answer, Some(GateAnswer { call: c, verdict: Verdict::Allow }) if c == call)
}

/// The daemon's permission check, asked once for each call of `session`'s
/// pi. None is no answer, which refuses.
pub trait PermissionCheck: Send + Sync {
    fn check(&self, session: &str, ask: &CallAsk) -> Option<Verdict>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allow(call: &str) -> GateAnswer {
        GateAnswer { call: call.into(), verdict: Verdict::Allow }
    }

    /// Only the nonce the engine started the gate with proves it loaded.
    #[test]
    fn the_gate_proves_itself_loaded_with_its_nonce() {
        let loaded = GateMessage::Loaded { nonce: "n1".into() };
        assert!(proves_loaded(Some(&loaded), "n1"));
        assert!(!proves_loaded(Some(&loaded), "n2"));
        assert!(!proves_loaded(None, "n1"));
        assert!(!proves_loaded(Some(&GateMessage::Loaded { nonce: String::new() }), ""));
        let ask = GateMessage::Ask(CallAsk { call: "c1".into(), tool: "bash".into(), input: serde_json::json!({"command": "ls"}) });
        assert!(!proves_loaded(Some(&ask), "n1"));
    }

    /// A missing answer, another call's, a denial or a verdict this side
    /// does not know: refused.
    #[test]
    fn a_call_runs_only_on_its_own_allow() {
        assert!(allows(Some(&allow("c1")), "c1"));
        assert!(!allows(None, "c1"));
        assert!(!allows(Some(&allow("c2")), "c1"));
        assert!(!allows(Some(&GateAnswer { call: "c1".into(), verdict: Verdict::Deny { reason: "not in the profile".into() } }), "c1"));
        let newer: GateAnswer = serde_json::from_str(r#"{"call":"c1","verdict":{"kind":"allowOnce","until":3}}"#).unwrap();
        assert_eq!(newer.verdict, Verdict::Unknown);
        assert!(!allows(Some(&newer), "c1"));
    }

    /// The JSON lines both sides speak.
    #[test]
    fn the_messages_wire_shape() {
        let loaded = serde_json::to_value(GateMessage::Loaded { nonce: "n1".into() }).unwrap();
        assert_eq!(loaded, serde_json::json!({"type": "loaded", "nonce": "n1"}));
        let ask: GateMessage = serde_json::from_str(r#"{"type":"ask","call":"c1","tool":"edit","input":{"path":"a"},"extra":true}"#).unwrap();
        assert_eq!(ask, GateMessage::Ask(CallAsk { call: "c1".into(), tool: "edit".into(), input: serde_json::json!({"path": "a"}) }));
        assert_eq!(serde_json::to_value(allow("c1")).unwrap(), serde_json::json!({"call": "c1", "verdict": {"kind": "allow"}}));
    }
}
