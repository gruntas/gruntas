//! The pi gate's handshake (D10): pi runs no call the daemon's permission
//! check did not allow. U04 builds the gate (the pi extension), U07 the
//! engine that runs pi.
//!
//! **The channel.** The engine makes a Unix domain socket for each pi it
//! starts, mode `0600`, in a directory only the person can read, and puts
//! its path in [`SOCKET_ENV`] and a fresh random nonce in [`NONCE_ENV`] in
//! pi's environment. The gate connects once, as it loads, and keeps that
//! one connection for pi's life. Both directions are JSON lines (one JSON
//! value per `\n`): the gate sends [`GateMessage`]s, the engine answers
//! [`GateAnswer`]s. Unknown fields are ignored, so either side can add one.
//!
//! 1. **Loaded.** As it loads, before pi runs any tool, the gate reads both
//!    variables, connects, and sends [`GateMessage::Loaded`] with the
//!    nonce. The engine takes the first connection whose first line
//!    [`proves_loaded`] and runs no turn until then.
//! 2. **One proven connection, for pi's life.** From then the engine
//!    accepts no other connection, with the right nonce or not: it closes
//!    each at once. When the proven one drops, it accepts none again;
//!    every call is refused from then (step 4) and the engine ends the
//!    session. This, not the environment, is what keeps a tool from
//!    answering for the gate: the gate removes both variables from pi's
//!    environment so no tool subprocess inherits them, but on Linux
//!    `/proc/<pi's pid>/environ` keeps the original block, readable by any
//!    process of the same user. By the time a tool can read it, the one
//!    connection is taken.
//! 3. **Each call.** For each tool call, before it runs, the gate sends
//!    [`GateMessage::Ask`] with an `ask` id it mints, never used twice on
//!    the connection, and waits. The daemon answers with a [`GateAnswer`]
//!    echoing that id, from its [`PermissionCheck`]. The check may take as
//!    long as the person does: a question can wait 30 minutes and more
//!    (D14), so neither side gives up on a clock.
//! 4. **Fail closed.** The gate runs a call only when [`allows`] holds: an
//!    answer echoing that call's own `ask` id, that allows it. The
//!    connection lost (the daemon or engine gone), an answer to another
//!    ask, or a verdict this side does not know refuses; once the
//!    connection is lost, every call after is refused.
//!
//! **What the proof proves.** That code in this pi process read the nonce
//! the engine gave it and reached the engine's socket first, before any
//! tool could run: the gate loaded. It does not prove that the gate runs
//! last (D10 asks that of pi's extension order, which U04 and U07 settle
//! and the live test checks), nor that no other extension is loaded. A
//! tool that reads the nonce later cannot replay it: the engine took its
//! one proven connection already (step 2).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The environment variable the engine puts the gate's nonce in. The gate
/// removes it as it loads, so no tool inherits it; what protects it is the
/// engine's one proven connection (the module doc, step 2).
pub const NONCE_ENV: &str = "GRUNTAS_PI_GATE_NONCE";
/// The environment variable the engine puts its socket's path in. Removed
/// as the nonce is.
pub const SOCKET_ENV: &str = "GRUNTAS_PI_GATE_SOCKET";

/// What the gate sends the daemon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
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
    /// The gate's own id for this ask, never used twice on its connection:
    /// the answer echoes it.
    pub ask: String,
    /// pi's id for the call, for the record.
    pub call: String,
    pub tool: String,
    #[serde(default)]
    pub input: serde_json::Value,
}

/// The daemon's answer to one ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateAnswer {
    /// The `ask` id it answers.
    pub ask: String,
    pub verdict: Verdict,
}

/// Whether a call runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Verdict {
    Allow,
    /// Refused, with the line the agent is told.
    Deny {
        reason: String,
    },
    /// One a newer side added: refuses.
    #[serde(other)]
    Unknown,
}

/// Whether the gate proved itself loaded: a `Loaded` with the nonce the
/// engine started it with. An empty nonce proves nothing.
pub fn proves_loaded(message: Option<&GateMessage>, nonce: &str) -> bool {
    matches!(message, Some(GateMessage::Loaded { nonce: n }) if !nonce.is_empty() && n == nonce)
}

/// Whether the call asked as `ask` runs: only on an answer echoing that
/// ask id that allows it. None is the connection lost: refused.
pub fn allows(answer: Option<&GateAnswer>, ask: &str) -> bool {
    matches!(answer, Some(GateAnswer { ask: a, verdict: Verdict::Allow }) if !ask.is_empty() && a == ask)
}

/// The daemon's permission check, asked once for each call of `session`'s
/// pi. It may block for as long as the person takes to answer. None is no
/// answer it can give (the daemon stopping), which refuses.
pub trait PermissionCheck: Send + Sync {
    fn check(&self, session: &str, ask: &CallAsk) -> Option<Verdict>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allow(ask: &str) -> GateAnswer {
        GateAnswer {
            ask: ask.into(),
            verdict: Verdict::Allow,
        }
    }

    /// Only the nonce the engine started the gate with proves it loaded.
    #[test]
    fn the_gate_proves_itself_loaded_with_its_nonce() {
        let loaded = GateMessage::Loaded { nonce: "n1".into() };
        assert!(proves_loaded(Some(&loaded), "n1"));
        assert!(!proves_loaded(Some(&loaded), "n2"));
        assert!(!proves_loaded(None, "n1"));
        assert!(!proves_loaded(
            Some(&GateMessage::Loaded {
                nonce: String::new()
            }),
            ""
        ));
        let ask = GateMessage::Ask(CallAsk {
            ask: "a1".into(),
            call: "c1".into(),
            tool: "bash".into(),
            input: serde_json::json!({"command": "ls"}),
        });
        assert!(!proves_loaded(Some(&ask), "n1"));
    }

    /// The connection lost, another ask's answer, a denial or a verdict
    /// this side does not know: refused.
    #[test]
    fn a_call_runs_only_on_its_own_allow() {
        assert!(allows(Some(&allow("a1")), "a1"));
        assert!(!allows(None, "a1"));
        assert!(!allows(Some(&allow("a2")), "a1"));
        assert!(!allows(Some(&allow("")), ""));
        assert!(!allows(
            Some(&GateAnswer {
                ask: "a1".into(),
                verdict: Verdict::Deny {
                    reason: "not in the profile".into()
                }
            }),
            "a1"
        ));
        let newer: GateAnswer =
            serde_json::from_str(r#"{"ask":"a1","verdict":{"kind":"allowOnce","until":3}}"#)
                .unwrap();
        assert_eq!(newer.verdict, Verdict::Unknown);
        assert!(!allows(Some(&newer), "a1"));
    }

    /// The JSON lines both sides speak.
    #[test]
    fn the_messages_wire_shape() {
        let loaded = serde_json::to_value(GateMessage::Loaded { nonce: "n1".into() }).unwrap();
        assert_eq!(loaded, serde_json::json!({"type": "loaded", "nonce": "n1"}));
        let ask: GateMessage = serde_json::from_str(r#"{"type":"ask","ask":"a1","call":"c1","tool":"edit","input":{"path":"a"},"extra":true}"#).unwrap();
        assert_eq!(
            ask,
            GateMessage::Ask(CallAsk {
                ask: "a1".into(),
                call: "c1".into(),
                tool: "edit".into(),
                input: serde_json::json!({"path": "a"})
            })
        );
        assert_eq!(
            serde_json::to_value(allow("a1")).unwrap(),
            serde_json::json!({"ask": "a1", "verdict": {"kind": "allow"}})
        );
    }
}
