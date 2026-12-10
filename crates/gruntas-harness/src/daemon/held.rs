//! A Claude Code permission prompt held for the phone (the Telegram spec,
//! D12, R-TG-11).
//!
//! With this machine's `permissions` setting on (`deny` or `allow`, raised
//! on a terminal: `gruntas config set permissions`), the daemon takes a
//! `PermissionRequest` that carries its tool and input as a decision of
//! kind `permission` (`open`), filed on the session's own list or its
//! per-session permissions list, and answers the hook with its id. The
//! hook then waits for it (`wait`), outside its usual `GIVE_UP`, up to
//! `HOLD`:
//!
//! - answered Deny, it returns deny; answered Allow, which only a person's
//!   step-up passes (`sync::lists`), allow; never an updated input, nor an
//!   updated permission or any "always" rule;
//! - withdrawn — the session's own dialog said Yes first, so the daemon
//!   saw the end of that call (`permission::call_key`) or of the turn
//!   (`withdraw`) — or killed by Claude Code (a "No" in the dialog), or at
//!   `HOLD`, it withdraws the decision and returns nothing, and Claude
//!   Code's own handling stands. A hook gone without a word is outlived:
//!   the store withdraws a held prompt past the hook's 600 s timeout.
//!
//! **Used once** is the approval's signature, spent as the Allow lands:
//! Ed25519 signs the same prompt (session, tool, input) the same way, so a
//! second identical prompt in a session is only denied from the phone, or
//! answered in the session's own dialog.
//!
//! Checked against Claude Code 2.1.333: an interactive session shows its
//! dialog while the hook runs, the first answer wins, and a late one is
//! ignored (a "Yes" there leaves the hook running; a "No" sends it
//! SIGTERM). So attended sessions hold too, and ring only once the prompt
//! is 2 minutes open (`sync::rings`).

use super::lists::Store;
use crate::protocol::Attendance;
use gruntas_client::lists::{Choice, DecisionState, Resolution};
use gruntas_client::permission::{self, Prompt};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How long a hook holds a prompt: within the 600 s hooks.json gives it.
pub const HOLD: Duration = Duration::from_secs(540);
/// How often the waiting hook reads the decision.
pub const POLL: Duration = Duration::from_millis(250);
/// The project a per-session list is filed under when the session is in
/// no repository with an origin.
const NO_PROJECT: &str = "local";

/// The prompt `session` asks for `tool` with `input`, held when this
/// machine's `permissions` (in the config beside `sessions`) is on: the
/// decision's id; none when it is off or the tool is never held. `attendance`
/// and `repository` are the session's registration's.
#[allow(clippy::too_many_arguments)]
pub fn open(
    dir: &Path,
    sessions: &Path,
    session: &str,
    tool: &str,
    input: &Value,
    attendance: Option<Attendance>,
    repository: Option<&str>,
    now: jiff::Timestamp,
) -> Result<Option<String>, String> {
    if crate::sync::remote::permission_prompts(sessions) == "off" {
        return Ok(None);
    }
    let Some(prompt) = Prompt::new(
        session,
        tool,
        input,
        attendance != Some(Attendance::Unattended),
    ) else {
        return Ok(None);
    };
    let project = repository
        .and_then(gruntas_client::presence::normalise_origin)
        .unwrap_or_else(|| NO_PROJECT.into());
    let held = Store::update(dir, now, |s| {
        s.hold(session, &project, prompt, now, gruntas_store::new_id)
            .map(|d| d.id.clone())
    });
    match held {
        Ok(Ok(id)) => Ok(Some(id)),
        Ok(Err(r)) => Err(r.to_string()),
        Err(e) => Err(format!("the lists could not be written: {e}")),
    }
}

/// `session`'s open held prompts withdrawn, those for the call `call`
/// names (`permission::call_key`), or all: the session's own dialog
/// answered them. Their ids.
pub fn withdraw(
    dir: &Path,
    session: &str,
    call: Option<&str>,
    now: jiff::Timestamp,
) -> Vec<String> {
    // Read first: most calls' ends withdraw nothing, and write nothing.
    let any = Store::read(dir, now).map_or(true, |s| {
        s.decisions().iter().any(|d| {
            d.opened_by == session
                && d.state == DecisionState::Open
                && d.permission
                    .as_ref()
                    .is_some_and(|p| call.is_none_or(|c| p.call == c))
        })
    });
    if !any {
        return Vec::new();
    }
    Store::update(dir, now, |s| Ok(s.withdraw_held(session, call, now)))
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
}

/// What a held prompt's hook returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    Allow,
    Deny,
    /// Nothing: Claude Code's own handling stands.
    Nothing,
}

impl Held {
    /// The hook's stdout: the decision, and nothing else (no updated input
    /// or permissions); none for `Nothing`.
    pub fn output(&self) -> Option<String> {
        let behavior = match self {
            Held::Allow => json!({ "behavior": "allow" }),
            Held::Deny => json!({ "behavior": "deny", "message": "Denied from your phone." }),
            Held::Nothing => return None,
        };
        Some(json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": behavior } }).to_string())
    }
}

/// The hook's wait on decision `id` in `dir`'s store, read every `poll`
/// until `until` or `stop` (a signal): Allow or Deny once a person answered
/// it, the decision then applied; `Nothing` once it is withdrawn, gone or
/// unanswered by then, the decision withdrawn. The last look is taken under
/// the store's lock, so an answer that lands as time runs out still counts.
pub fn wait(dir: &Path, id: &str, until: Instant, poll: Duration, stop: &AtomicBool) -> Held {
    loop {
        let now = jiff::Timestamp::now();
        let last = stop.load(Ordering::Relaxed) || Instant::now() >= until;
        let look = |s: &mut Store| -> Result<Option<Held>, gruntas_client::lists::Refusal> {
            let Some(d) = s.decision(id) else {
                return Ok(Some(Held::Nothing));
            };
            let held = match (d.state, d.answer.as_ref().map(|a| &a.choice)) {
                (DecisionState::Answered, Some(Choice::Option(o)))
                    if o == permission::ALLOW
                        && d.permission.as_ref().is_some_and(|p| !p.deny_only) =>
                {
                    Held::Allow
                }
                (DecisionState::Answered, Some(Choice::Option(_))) => Held::Deny,
                (DecisionState::Open, _) if !last => return Ok(None),
                (DecisionState::Open, _) => {
                    s.release(id, Resolution::Withdrawn, now)?;
                    return Ok(Some(Held::Nothing));
                }
                _ => return Ok(Some(Held::Nothing)),
            };
            s.release(id, Resolution::Applied, now)?;
            Ok(Some(held))
        };
        // Read without the lock while nothing changes; written under it.
        let open = !last
            && Store::read(dir, now).is_ok_and(|s| {
                s.decision(id)
                    .is_some_and(|d| d.state == DecisionState::Open)
            });
        if !open {
            match Store::update(dir, now, look) {
                Ok(Ok(Some(held))) => return held,
                Ok(Ok(None)) => {}
                // A disk that does not read is read again, till the time is up.
                _ if last => return Held::Nothing,
                _ => {}
            }
        }
        std::thread::sleep(poll);
    }
}
