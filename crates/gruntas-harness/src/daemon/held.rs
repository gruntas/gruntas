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
//! - withdrawn — the session's own dialog answered first, so the daemon
//!   saw its next activity (`withdraw`) — or killed by Claude Code (a "No"
//!   in the dialog), or at `HOLD`, it withdraws the decision and returns
//!   nothing, and Claude Code's own handling stands.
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
use serde_json::{json, Value};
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
pub fn open(dir: &Path, sessions: &Path, session: &str, tool: &str, input: &Value, attendance: Option<Attendance>, repository: Option<&str>, now: jiff::Timestamp) -> Result<Option<String>, String> {
    if crate::sync::remote::permission_prompts(sessions) == "off" {
        return Ok(None);
    }
    let Some(prompt) = Prompt::new(tool, input, attendance != Some(Attendance::Unattended)) else { return Ok(None) };
    let project = repository.and_then(gruntas_client::presence::normalise_origin).unwrap_or_else(|| NO_PROJECT.into());
    let held = Store::update(dir, now, |s| s.hold(session, &project, prompt, now, gruntas_store::new_id).map(|d| d.id.clone()));
    match held {
        Ok(Ok(id)) => Ok(Some(id)),
        Ok(Err(r)) => Err(r.to_string()),
        Err(e) => Err(format!("the lists could not be written: {e}")),
    }
}

/// `session`'s held prompts withdrawn: it did something after its prompt,
/// so the prompt was answered in its own dialog. Their ids.
pub fn withdraw(dir: &Path, session: &str, now: jiff::Timestamp) -> Vec<String> {
    Store::update(dir, now, |s| Ok(s.withdraw_held(session, now))).ok().and_then(Result::ok).unwrap_or_default()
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
/// until `until` or `stop` (a SIGTERM): Allow or Deny once a person answered
/// it, the decision then applied; `Nothing` once it is withdrawn, gone or
/// unanswered by then, the decision withdrawn.
pub fn wait(dir: &Path, id: &str, until: Instant, poll: Duration, stop: &AtomicBool) -> Held {
    loop {
        let now = jiff::Timestamp::now();
        // A store that does not read is read again: a disk that comes back.
        let read = match Store::read(dir, now) {
            Ok(s) => match s.decision(id) {
                Some(d) => Some(d.clone()),
                None => return Held::Nothing,
            },
            Err(_) => None,
        };
        if let Some(d) = read {
            let answer = d.answer.as_ref().filter(|_| d.state == DecisionState::Answered && d.permission.is_some());
            let held = match answer.map(|a| &a.choice) {
                Some(Choice::Option(o)) if o == permission::ALLOW && !d.permission.as_ref().is_some_and(|p| p.deny_only) => Some(Held::Allow),
                Some(Choice::Option(_)) => Some(Held::Deny),
                _ if d.state != DecisionState::Open => return Held::Nothing,
                _ => None,
            };
            if let Some(held) = held {
                let _ = Store::update(dir, now, |s| s.release(id, Resolution::Applied, now));
                return held;
            }
        }
        if stop.load(Ordering::Relaxed) || Instant::now() >= until {
            let _ = Store::update(dir, now, |s| s.release(id, Resolution::Withdrawn, now));
            return Held::Nothing;
        }
        std::thread::sleep(poll);
    }
}
