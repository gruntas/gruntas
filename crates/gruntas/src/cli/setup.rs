//! `gruntas setup`, the one setup verb (D12, R-ONB-20..22): where this
//! machine's setup stands, read from disk each time, and the steps still to
//! do. This is the contract the later tickets fill in: the state enum, the
//! exit codes, the `--json` events, and the file that keeps a pending sign-in
//! and pairing between runs. The steps themselves are today's first-run steps
//! (`first_run`), moved behind it unchanged.
//!
//! Exit codes (D14): 0 ready, 3 waiting on a person, 1 failed.

// The events, the pending file and the states past `ready` are the contract the
// later tickets (OB04..) fill in; until they do, the tests are what use them.
#![allow(dead_code)]

use super::{first_run, origin, Ctx};
use crate::output::Format;
use gruntas_api::{creds, Error};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Where setup stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Not signed in, and no local choice recorded.
    NeedsSignIn,
    /// Signed in, and a code from the person's other machine is owed.
    NeedsCode,
    /// A pairing waits for one of the person's other machines to be online.
    NeedsMachineOnline,
    Ready,
    Failed,
}

/// Exit code for a setup that is waiting on a person.
pub const EXIT_WAITING: i32 = 3;
/// Exit code for a setup that failed.
pub const EXIT_FAILED: i32 = 1;

impl State {
    pub fn exit_code(self) -> i32 {
        match self {
            State::Ready => 0,
            State::Failed => EXIT_FAILED,
            State::NeedsSignIn | State::NeedsCode | State::NeedsMachineOnline => EXIT_WAITING,
        }
    }
}

/// The `--json` lines. Every one carries `"v":1`.
#[derive(Debug, Serialize, PartialEq)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// What setup found: the harnesses on this machine; sessions and projects
    /// are counted once the steps that find them move here.
    Found {
        v: u8,
        harnesses: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        sessions: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        projects: Option<u32>,
    },
    /// One item setup looked at: `result` is created, unchanged, outdated or failed.
    Step {
        v: u8,
        item: String,
        result: StepResult,
        #[serde(skip_serializing_if = "Option::is_none")]
        fix: Option<String>,
    },
    /// Where setup stands, and the exact words for the person. A pairing code
    /// is never emitted; `signInCode` is the sign-in page's confirm code.
    State {
        v: u8,
        state: State,
        human: Human,
        #[serde(skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(rename = "signInCode", skip_serializing_if = "Option::is_none")]
        sign_in_code: Option<String>,
        #[serde(rename = "expiresAt", skip_serializing_if = "Option::is_none")]
        expires_at: Option<String>,
        next: Next,
    },
    /// Something the person does that never blocks `ready` (a vendor login,
    /// Codex's approval).
    Attention { v: u8, item: String, human: Human },
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum StepResult {
    Created,
    Unchanged,
    Outdated,
    Failed,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Human {
    pub say: String,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Next {
    pub run: String,
}

/// The pending sign-in and pairing request, kept between runs so every run
/// resumes them. `0600`, beside `first-run.json`. The slug is a secret of the
/// sign-in: it is never printed or emitted.
#[derive(Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Pending {
    pub slug: String,
    pub url: String,
    pub confirm_code: String,
    pub expires_at: String,
    /// The pairing request, as its kind keeps it; empty when none is open.
    pub pairing: String,
}

// By hand, so a `{:?}` never prints the slug or the pairing request.
impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pending")
            .field("url", &self.url)
            .field("confirm_code", &self.confirm_code)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

fn pending_path(ctx: &Ctx) -> Result<PathBuf, Error> {
    Ok(gruntas_api::home::dir(ctx.io.env)?.join("setup-pending.json"))
}

pub fn load_pending(ctx: &Ctx) -> Pending {
    pending_path(ctx)
        .ok()
        .and_then(|p| creds::read(&p).ok())
        .unwrap_or_default()
}

pub fn save_pending(ctx: &Ctx, pending: &Pending) -> Result<(), Error> {
    let path = pending_path(ctx)?;
    creds::write(&path, pending).map_err(|e| gruntas_api::fail("first_run_unwritable", e))
}

/// Where setup stands, from disk.
pub fn state(ctx: &Ctx) -> State {
    let account = first_run::account(ctx);
    if account.pending {
        State::NeedsCode
    } else if account.signed_in || account.local {
        State::Ready
    } else {
        State::NeedsSignIn
    }
}

/// The words for the person, the command that goes on, and the agent's
/// line, for `state`.
fn say(state: State) -> (String, String, String) {
    let (said, next) = match state {
        State::Ready => ("This machine is set up.", ""),
        State::NeedsSignIn => (
            "Sign in to gruntas: run gruntas login, open the link it prints, then run gruntas setup again.",
            "gruntas setup",
        ),
        State::NeedsCode => (
            "This machine is not added to your others yet: run gruntas setup again to finish it.",
            "gruntas setup",
        ),
        State::NeedsMachineOnline => (
            "One of your other machines needs to be online: bring it online, then run gruntas setup again.",
            "gruntas setup",
        ),
        State::Failed => (
            "Setup did not finish: run gruntas doctor to see why.",
            "gruntas doctor",
        ),
    };
    (said.into(), next.into(), format!("run: {next}"))
}

/// What the agent is told while another machine shows a code (D16): the
/// person reads it, and the agent pipes it in.
const PIPE_THE_CODE: &str = "ask the person for that code, then run: gruntas setup --code-stdin, with the code on standard input";

/// Off a terminal, a machine owing its join (D14, D16, R-ONB-12): asks the
/// person's machines to show a code and names the one that does, or, with
/// `--code-stdin`, joins with the line piped in. The state it leaves, and
/// the words for it when they are its own.
fn join_off_terminal(ctx: &mut Ctx) -> (State, Option<(String, String, String)>) {
    use super::pairing::{self, OffTerminal};
    let code = if ctx.f.code_stdin {
        super::journey::record(super::journey::Event::Code);
        // Room for the whole read up front, so no copy of the code is left
        // behind by a reallocation.
        let mut line = gruntas_client::Zeroizing::new(String::with_capacity(257));
        // One line, and no more than a line's worth.
        use std::io::{BufRead as _, Read as _};
        let _ = std::io::stdin().lock().take(256).read_line(&mut line);
        match gruntas_client::pairing::PairingCode::parse(&line) {
            Some(code) => Some(code),
            None => return failed(ctx, State::NeedsCode, gruntas_api::fail("bad_pairing_code", "that is not a pairing code — it is the eight characters your other machine shows, like K7QF-9M3X, as one line on stdin; nothing was sent")),
        }
    } else {
        None
    };
    let client = match super::agent::new_client(ctx) {
        Ok(c) => c,
        Err(e) => return failed(ctx, State::Failed, e),
    };
    match pairing::join_off_terminal(ctx, client, code) {
        Ok(OffTerminal::Joined) => {
            first_run::joined(ctx);
            (State::Ready, None)
        }
        Ok(OffTerminal::Showing(from)) => {
            let said = pairing::showing(&from);
            let said = said.trim_start_matches("→ ").to_string();
            (State::NeedsCode, Some((said, "gruntas setup --code-stdin".into(), PIPE_THE_CODE.into())))
        }
        Err(e) if e.code() == "already_joined" => {
            first_run::joined(ctx);
            (State::Ready, None)
        }
        Err(e) if e.code() == "no_host_online" => {
            let said = e.fix();
            (State::NeedsMachineOnline, Some((said, "gruntas setup".into(), "run: gruntas setup once one of the person's machines is online".into())))
        }
        // A code spent or lapsed waits on the person for a new one.
        Err(e) if matches!(e.code().as_str(), "pairing_failed" | "no_pairing" | "pairing_gone" | "pairing_busy" | "bad_pairing_code") => failed(ctx, State::NeedsCode, e),
        Err(e) => failed(ctx, State::Failed, e),
    }
}

/// `e` printed as any failure is; setup then stands at `state`.
fn failed(ctx: &mut Ctx, state: State, e: Error) -> (State, Option<(String, String, String)>) {
    let colour = crate::output::colour_for(ctx.io.err_tty, ctx.io.env);
    super::report(ctx.io, &e, Format::Human, ctx.f.quiet, colour, None);
    (state, None)
}

/// The harnesses on this machine's `PATH`.
fn harnesses(ctx: &Ctx) -> Vec<String> {
    let path = ctx.env("PATH");
    ["claude", "codex", "pi"]
        .into_iter()
        .filter(|name| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
        .map(String::from)
        .collect()
}

/// What setup says of this machine, one line each, for way A to stream
/// back to the machine that added it (R-ONB-28): the harnesses it found,
/// then where it stands. Run with no sign-in step: a machine way A added
/// holds its key already.
pub(super) fn lines(ctx: &Ctx) -> Vec<String> {
    let mut lines: Vec<String> = harnesses(ctx).into_iter().map(|h| format!("✓ {h} found")).collect();
    lines.push(say(state(ctx)).0.to_string());
    lines
}

/// Today's steps, when a person is at the terminal: bare `gruntas` and
/// `gruntas setup` both run them here.
pub(super) fn steps(ctx: &mut Ctx) {
    first_run::bare(ctx);
}

/// Bare `gruntas` on a terminal.
pub(super) fn bare(ctx: &mut Ctx) {
    steps(ctx);
}

/// `gruntas setup`: the steps (only with a person at a terminal, as today),
/// then where setup stands. Answers with the exit code.
pub(super) fn run(ctx: &mut Ctx, args: &[String]) -> i32 {
    if let Some(extra) = args.first() {
        let e = gruntas_api::fail(
            "bad_flag",
            format!("`gruntas setup {extra}` is not a setup command — run `gruntas setup`"),
        );
        let colour = crate::output::colour_for(ctx.io.err_tty, ctx.io.env);
        // Printed as any failure is, but answered with setup's own code:
        // the installer branches on 0, 3 and 1 only.
        super::report(ctx.io, &e, ctx.format, ctx.f.quiet, colour, None);
        return EXIT_FAILED;
    }
    let mut now = None;
    if origin::of(ctx) == origin::Origin::Person && super::interactive(ctx) && !ctx.f.code_stdin {
        steps(ctx);
    } else if state(ctx) == State::NeedsCode {
        now = Some(join_off_terminal(ctx));
    }
    let (now, own) = now.unwrap_or_else(|| (state(ctx), None));
    let (said, next, agent) = own.unwrap_or_else(|| say(now));
    if ctx.format == Format::Json {
        let found = Event::Found {
            v: 1,
            harnesses: harnesses(ctx),
            sessions: None,
            projects: None,
        };
        let state_event = Event::State {
            v: 1,
            state: now,
            human: Human { say: said.clone() },
            url: None,
            sign_in_code: None,
            expires_at: None,
            next: Next { run: next.clone() },
        };
        for e in [found, state_event] {
            let _ = writeln!(
                ctx.io.stdout,
                "{}",
                serde_json::to_string(&e).expect("events serialize")
            );
        }
    } else if now == State::Ready {
        let _ = writeln!(ctx.io.stdout, "{said}");
    } else {
        let _ = writeln!(ctx.io.stdout, "→ {said}");
        if !next.is_empty() {
            let _ = writeln!(ctx.io.stdout, "Agent: {agent}");
        }
    }
    now.exit_code()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exit_codes_are_the_contract() {
        assert_eq!(State::Ready.exit_code(), 0);
        assert_eq!(State::NeedsSignIn.exit_code(), 3);
        assert_eq!(State::NeedsCode.exit_code(), 3);
        assert_eq!(State::NeedsMachineOnline.exit_code(), 3);
        assert_eq!(State::Failed.exit_code(), 1);
    }

    #[test]
    fn a_state_event_has_the_contract_shape_and_never_a_slug() {
        let e = Event::State {
            v: 1,
            state: State::NeedsSignIn,
            human: Human {
                say: "Sign in".into(),
            },
            url: Some("https://x/y".into()),
            sign_in_code: Some("AB12".into()),
            expires_at: Some("2026-01-01T00:00:00Z".into()),
            next: Next {
                run: "gruntas setup".into(),
            },
        };
        let v: serde_json::Value = serde_json::to_value(&e).unwrap();
        assert_eq!(v["v"], 1);
        assert_eq!(v["event"], "state");
        assert_eq!(v["state"], "needs_sign_in");
        assert_eq!(v["human"]["say"], "Sign in");
        assert_eq!(v["signInCode"], "AB12");
        assert_eq!(v["expiresAt"], "2026-01-01T00:00:00Z");
        assert_eq!(v["next"]["run"], "gruntas setup");
        assert!(v.get("slug").is_none());
    }

    #[test]
    fn every_event_type_carries_v_1() {
        let events = [
            Event::Found {
                v: 1,
                harnesses: vec!["claude".into()],
                sessions: None,
                projects: None,
            },
            Event::Step {
                v: 1,
                item: "server".into(),
                result: StepResult::Created,
                fix: None,
            },
            Event::Attention {
                v: 1,
                item: "claude".into(),
                human: Human {
                    say: "Sign in to Claude".into(),
                },
            },
        ];
        let names: Vec<String> = events
            .iter()
            .map(|e| {
                serde_json::to_value(e).unwrap()["event"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(names, ["found", "step", "attention"]);
        assert!(
            events
                .iter()
                .all(|e| serde_json::to_value(e).unwrap()["v"] == 1)
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_pending_file_is_kept_0600_and_read_back() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("gruntas-setup-pending-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("setup-pending.json");
        let p = Pending {
            slug: "s3cret".into(),
            url: "https://x".into(),
            confirm_code: "AB12".into(),
            expires_at: "t".into(),
            pairing: String::new(),
        };
        creds::write(&path, &p).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(creds::read::<Pending>(&path).unwrap(), p);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
