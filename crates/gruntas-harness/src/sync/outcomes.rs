//! A started session's outcomes, said where the work was asked (the
//! Direction spec, D14, D15, D18, R-DIR-11, R-DIR-13): `direction::Outcomes`.
//!
//! The daemon reports each end of a held session (`hooks`, "As a session
//! ends"): the PR first, then this. What is said is one short line in the
//! CLI language, naming the session by its title and never by its id
//! (D7, D19):
//!
//! - **Done**: with the PR's link; with no changes, so no PR; with no `gh`
//!   sign-in, the branch pushed and the one command that opens the PR, alone
//!   on its own line; or with the PR failed, its line and its fix.
//! - **Failed**: why, in one line, and the one fix: pick it up again.
//! - **Crashed**: the catalog's line (`failure::crashed`), its work kept.
//! - **Stopped**: nothing. The person (or their undo) stopped it, and the
//!   entrance that did it said so.
//!
//! **Needs you** is the question hold's (`questions`): it rings the person
//! (the chat), waits at the top of `gruntas status` (the terminal), and is
//! said to an agent that asked in its inbox (`needs_you`).
//!
//! **Where** (`Say`, by the held session's origin): a chat's message gets a
//! message in the chat, about the session (`ChatItem::Session`), so a reply
//! to it is a message to that session (`follow::reply`): a reply to Done
//! continues the same session, on its branch, and its next end pushes to
//! the same PR (`PrOpener::open`). An agent's request (`Origin::Session`)
//! gets the line in that session's inbox. Anything else (a person at the
//! terminal) waits at the top of `gruntas status` until seen (`unseen`).

use super::follow;
use crate::daemon::registry::write_private_synced;
use gruntas_client::chat::{ChatItem, ChatSend, Label};
use gruntas_client::direction::failure;
use gruntas_client::direction::{End, HeldSession, HeldSessions, Origin, Outcome, Outcomes, Pr};
use gruntas_client::protocol::{Origin as From, OriginKind};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The outcomes waiting for this machine's `gruntas status`.
pub const FILE: &str = "outcomes.json";
/// The most kept; past it the oldest go.
const MOST: usize = 50;

/// Held while `FILE` is read and written: the daemon keeps outcomes, and
/// `gruntas status` marks them seen.
const LOCK: &str = "outcomes.lock";

/// What an outcome says, for `held`; none when nothing is said (a stop).
pub fn said(held: &HeldSession, outcome: &Outcome) -> Option<String> {
    let title = format!("\"{}\"", held.title);
    let attach = || failure::crashed(&held.title).fix.command;
    Some(match outcome.ended.end {
        End::Stopped => return None,
        End::Done => match &outcome.pr {
            Pr::Opened { url } => format!("✓ {title} is done: {url}"),
            Pr::NoChanges => format!("✓ {title} is done, with no changes, so no PR"),
            Pr::NoSignIn { branch, command } => format!("✓ {title} is done. {branch} is pushed; GitHub isn't signed in here. Open the PR:\n  {command}"),
            Pr::Failed(r) => format!("✓ {title} is done, with no PR: {}. {}:\n  {}", r.line, r.fix.label, r.fix.command),
            Pr::NotDone | Pr::Unknown => format!("✓ {title} is done"),
        },
        End::Crashed => {
            let r = failure::crashed(&held.title);
            format!("✗ {}. {}:\n  {}", r.line, r.fix.label, r.fix.command)
        }
        End::Failed | End::Unknown => {
            let why = outcome.ended.reason.as_deref().map(gruntas_client::lists::clean).filter(|r| !r.is_empty()).unwrap_or_else(|| "its harness gave no reason".into());
            format!("✗ {title} failed: {why}. Pick it up again:\n  {}", attach())
        }
    })
}

/// Where outcomes are said: by `held`'s origin.
pub trait Say: Send + Sync {
    fn say(&self, held: &HeldSession, text: &str);
}

/// Outcomes over the held sessions, said through `say`.
pub struct Reporter {
    held: Arc<dyn HeldSessions>,
    say: Arc<dyn Say>,
}

impl Reporter {
    pub fn new(held: Arc<dyn HeldSessions>, say: Arc<dyn Say>) -> Reporter {
        Reporter { held, say }
    }
}

impl Outcomes for Reporter {
    fn report(&self, outcome: &Outcome) {
        let Some(held) = self.held.get(&outcome.ended.session) else { return };
        if let Some(text) = said(&held, outcome) {
            self.say.say(&held, &text);
        }
    }
}

/// The daemon's `Say`, from its state in `dir` (the daemon's): the chat's
/// outbox, a session's inbox, or `FILE` for `gruntas status`.
pub struct Tell {
    pub dir: PathBuf,
}

impl Say for Tell {
    fn say(&self, held: &HeldSession, text: &str) {
        let now = jiff::Timestamp::now();
        let told = match &held.origin {
            Some(Origin::Chat { .. }) => {
                let label = Label { machine: gruntas_client::ring::machine_name(&held.machine), project: held.project.rsplit('/').next().map(str::to_string).filter(|p| !p.is_empty()), session: None, kind: "Session".into() };
                let send = ChatSend::Message { id: gruntas_store::new_id(), label: Some(label), text: text.to_string(), buttons: Vec::new(), item: Some(ChatItem::Session { session: held.session.clone() }), ring: None };
                follow::say(&self.dir, send, now)
            }
            Some(Origin::Session { session }) if super::lists::here(&self.dir, session) => {
                let from = From { kind: OriginKind::Agent, session_id: Some(held.session.clone()), device: Some(held.machine.clone()), attendance: None, via: None, role: None };
                super::god::inbox::nudge(&self.dir, session, &format!("gruntas: {text}"), from)
            }
            _ => keep(&self.dir, text),
        };
        if let Err(e) = told {
            eprintln!("gruntas: session {}'s outcome was not said: {e}", held.session);
        }
    }
}

/// Needs you, said to the agent that asked for `held` (an MCP caller this
/// daemon runs), in its inbox: the chat is rung and the terminal shows it
/// on `gruntas status`, so they are told nothing here.
pub fn needs_you(dir: &Path, held: &HeldSession, question: &str) -> std::io::Result<()> {
    let Some(Origin::Session { session }) = &held.origin else { return Ok(()) };
    if !super::lists::here(dir, session) {
        return Ok(());
    }
    let from = From { kind: OriginKind::Agent, session_id: Some(held.session.clone()), device: Some(held.machine.clone()), attendance: None, via: None, role: None };
    let question = gruntas_client::lists::clean(question);
    super::god::inbox::nudge(dir, session, &format!("gruntas: ? \"{}\" needs you: {question}", held.title), from)
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    #[serde(default)]
    unseen: Vec<String>,
}

fn read(dir: &Path) -> Kept {
    std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// `text` kept for `gruntas status`.
pub fn keep(dir: &Path, text: &str) -> std::io::Result<()> {
    let _held = super::questions::locked(dir, LOCK)?;
    let mut k = read(dir);
    k.unseen.push(text.to_string());
    let over = k.unseen.len().saturating_sub(MOST);
    k.unseen.drain(..over);
    write_private_synced(dir, FILE, &serde_json::to_vec(&k).map_err(std::io::Error::other)?)
}

/// The outcomes `gruntas status` has not shown yet, oldest first.
pub fn unseen(dir: &Path) -> Vec<String> {
    read(dir).unseen
}

/// `shown` seen: no longer shown. One kept meanwhile stays.
pub fn seen(dir: &Path, shown: &[String]) {
    if shown.is_empty() {
        return;
    }
    let Ok(_held) = super::questions::locked(dir, LOCK) else { return };
    let mut k = read(dir);
    k.unseen.retain(|l| !shown.contains(l));
    if let Ok(b) = serde_json::to_vec(&k) {
        let _ = write_private_synced(dir, FILE, &b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use gruntas_client::chat::{ChatInput, ChatUpdate};
    use gruntas_client::direction::fake::{self, FakeHeld, FakeOutcomes, FakePrOpener, SESSION};
    use gruntas_client::direction::{Entrance, SessionEnded};
    use gruntas_client::host_command::HostAnswer;

    const CALLER: &str = "0190f3c2-0000-7000-8000-00000000ca11";

    fn dir(name: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!("gruntas-u09-out-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let dir = home.join("daemon");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(home.join(gruntas_api::home::CONFIG), r#"{"remote":"full"}"#).unwrap();
        dir
    }

    fn ended(end: End, changed: bool) -> SessionEnded {
        SessionEnded { session: SESSION.into(), branch: fake::held_session().branch, changed, end, reason: None }
    }

    /// What was said, each with the origin it went back to.
    #[derive(Default)]
    struct Heard(Mutex<Vec<(Option<Origin>, String)>>);

    impl Say for Heard {
        fn say(&self, held: &HeldSession, text: &str) {
            self.0.lock().unwrap().push((held.origin.clone(), text.to_string()));
        }
    }

    /// D14 (U01's pending test, un-pended): back to the chat message it
    /// came from, by its title, never its id; a stop has no PR.
    #[test]
    fn u09_an_outcome_goes_back_where_the_work_was_asked() {
        let h = fake::held_session();
        let heard = Arc::new(Heard::default());
        let outcomes = Reporter::new(Arc::new(FakeHeld::with(vec![h.clone()])), heard.clone());
        fake::end_session(&ended(End::Done, true), &h, &FakePrOpener::opened(), &outcomes);
        let sent = heard.0.lock().unwrap();
        let (to, text) = &sent[0];
        assert_eq!(to, &h.origin, "D14: back to the chat message it came from");
        assert!(text.contains(&h.title) && !text.contains(SESSION), "D7, D19: {text}");
        drop(sent);
        let o = fake::end_session(&ended(End::Stopped, true), &h, &FakePrOpener::opened(), &FakeOutcomes::default());
        assert_eq!(o.pr, Pr::NotDone);
    }

    /// D14, D15: Done carries the PR, or why there is none; failed says
    /// why; each with one fix, its command alone on its own line (D18).
    #[test]
    fn u09_done_carries_the_pr_or_why_there_is_none() {
        let h = fake::held_session();
        let say = |end, pr| said(&h, &Outcome { ended: SessionEnded { reason: Some("the tests would not build".into()), ..ended(end, true) }, pr }).unwrap_or_default();
        assert_eq!(say(End::Done, Pr::Opened { url: "https://github.com/acme/shop/pull/7".into() }), "✓ \"Fix the login test\" is done: https://github.com/acme/shop/pull/7");
        assert_eq!(say(End::Done, Pr::NoChanges), "✓ \"Fix the login test\" is done, with no changes, so no PR");
        let no_sign_in = say(End::Done, Pr::NoSignIn { branch: h.branch.clone(), command: "gh pr create --head gruntas/fix-the-login-test --title 'Fix the login test'".into() });
        assert_eq!(no_sign_in.lines().last(), Some("  gh pr create --head gruntas/fix-the-login-test --title 'Fix the login test'"), "{no_sign_in}");
        assert!(no_sign_in.contains(&h.branch) && no_sign_in.contains("GitHub isn't signed in"), "{no_sign_in}");
        let failed_pr = say(End::Done, Pr::Failed(failure::crashed("x")));
        assert!(failed_pr.starts_with("✓ \"Fix the login test\" is done, with no PR:"), "{failed_pr}");
        assert_eq!(say(End::Failed, Pr::NotDone), "✗ \"Fix the login test\" failed: the tests would not build. Pick it up again:\n  gruntas sessions attach 'Fix the login test'");
        assert!(say(End::Crashed, Pr::NotDone).contains("Its work is kept"));
        assert_eq!(said(&h, &Outcome { ended: ended(End::Stopped, true), pr: Pr::NotDone }), None, "a stop is the person's own: nothing said");
        for text in [no_sign_in, failed_pr] {
            assert!(!text.contains(SESSION) && !text.contains(&h.worktree), "D19: no ids or paths: {text}");
        }
    }

    /// One outcome per entrance (R-DIR-11, R-DIR-13): the chat, the MCP
    /// caller's inbox, the terminal's `status`.
    #[test]
    fn u09_one_outcome_per_entrance() {
        let dir = dir("entrances");
        let tell = Tell { dir: dir.clone() };
        let chat = fake::held_session();
        let caller = HeldSession { entrance: Entrance::Mcp, origin: Some(Origin::Session { session: CALLER.to_string() }), ..chat.clone() };
        let terminal = HeldSession { entrance: Entrance::Terminal, origin: None, ..chat.clone() };
        // The caller is a session this daemon runs.
        {
            use crate::protocol::{Activity, PluginHarness, Registration};
            let mut r = crate::daemon::registry::Registry::default();
            r.apply(&Activity::Register(Registration { session_id: CALLER.to_string(), harness: PluginHarness::Claude, harness_pid: None, config_home: None, cwd: None, repository: None, transcript_path: None, attendance: None }));
            r.save(&dir).unwrap();
        }
        let outcome = Outcome { ended: ended(End::Done, true), pr: Pr::Opened { url: "https://github.com/acme/shop/pull/7".into() } };
        for held in [&chat, &caller, &terminal] {
            let outcomes = Reporter::new(Arc::new(FakeHeld::with(vec![held.clone()])), Arc::new(Tell { dir: dir.clone() }));
            outcomes.report(&outcome);
        }
        let _ = tell;
        // The chat: one message about the session.
        let follow: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join(follow::FILE)).unwrap()).unwrap();
        let waiting = follow["waiting"].as_array().unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0]["send"]["item"]["session"], SESSION);
        assert!(waiting[0]["send"]["text"].as_str().unwrap().contains("pull/7"));
        // The MCP caller: one line in its inbox.
        let inbox = std::fs::read_to_string(super::super::god::inbox::path(&dir, CALLER)).unwrap();
        assert_eq!(inbox.lines().count(), 1);
        assert!(inbox.contains("is done: https://github.com/acme/shop/pull/7"), "{inbox}");
        // Needs you reaches the caller's inbox too; the chat and the
        // terminal hear it from the ring and `status`.
        for held in [&chat, &caller, &terminal] {
            needs_you(&dir, held, "Merge it?").unwrap();
        }
        let inbox = std::fs::read_to_string(super::super::god::inbox::path(&dir, CALLER)).unwrap();
        assert_eq!(inbox.lines().count(), 2, "{inbox}");
        assert!(inbox.contains("needs you: Merge it?"), "{inbox}");
        // The terminal: once on `status`.
        let lines = unseen(&dir);
        assert_eq!(lines, ["✓ \"Fix the login test\" is done: https://github.com/acme/shop/pull/7"]);
        seen(&dir, &lines);
        assert!(unseen(&dir).is_empty(), "shown once");
    }

    /// D14: a reply to Done continues the same session: the Done message
    /// is about the session, so a reply to it reaches that session as a
    /// message (`follow::reply`), on its own worktree and branch; the held
    /// session is still held, and its PR is the same one (`PrOpener`).
    #[test]
    fn u09_a_reply_to_done_continues_the_same_session() {
        let dir = dir("reply");
        let h = fake::held_session();
        let store = Arc::new(FakeHeld::with(vec![h.clone()]));
        Reporter::new(store.clone(), Arc::new(Tell { dir: dir.clone() })).report(&Outcome { ended: ended(End::Done, true), pr: Pr::Opened { url: "https://github.com/acme/shop/pull/7".into() } });
        let follow: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join(follow::FILE)).unwrap()).unwrap();
        let item: ChatItem = serde_json::from_value(follow["waiting"][0]["send"]["item"].clone()).unwrap();
        let reply = ChatUpdate { id: "0190f3c2-0000-7000-8000-0000000000bb".into(), at: "2026-12-19T09:00:00Z".into(), input: ChatInput::Reply { message: 8, to: 7, text: "Also cover the logout path".into(), item: Some(item), quoted: None } };
        let to = Mutex::new(Vec::new());
        let deliver = |s: &super::super::god::inbox::Steer| {
            to.lock().unwrap().push(s.clone());
            HostAnswer::Delivered { session: SESSION.into() }
        };
        let m = follow::Machine { name: "studio", remote: gruntas_client::remote::Remote::Full, tasks: &[] };
        assert!(follow::reply(&dir, &m, &reply, &deliver, jiff::Timestamp::now()).unwrap(), "a reply to Done is a message to its session");
        let to = to.lock().unwrap();
        assert!(matches!(&to[..], [super::super::god::inbox::Steer::Message { text, .. }] if text.contains("Also cover the logout path")), "{to:?}");
        let still = store.get(SESSION).unwrap();
        assert_eq!((still.session, still.branch, still.worktree), (h.session, h.branch, h.worktree), "the same session, branch and worktree, still held");
    }
}
