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
//! gets the line in that session's inbox: here, written there; on another
//! of the person's machines, sent there sealed, as `gruntas_send` sends a
//! message (`HostCommand::Message`, through `Forward`). Anything else (a
//! person at the terminal) waits at the top of `gruntas status` until seen
//! (`unseen`).
//!
//! **Across machines.** The chat is the registry's, so a chat's outcome
//! reaches it from whichever machine runs the session. A caller on another
//! machine is reached through `Forward` (`Ask`, which U11 builds with the
//! bridge's keys and the boards' view of which machine runs the caller);
//! one that can't be reached is kept on this machine's `status`, and said
//! so in the log, never dropped. A terminal start placed on another machine
//! is U11's: the held session does not name the machine the person typed
//! on, so its outcome waits on the running machine's `status` (the pending
//! `u11_` test in `tests`).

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
            Pr::NoSignIn { branch, command } => format!(
                "✓ {title} is done. {branch} is pushed; GitHub isn't signed in here. Open the PR:\n  {command}"
            ),
            Pr::Failed(r) => format!(
                "✓ {title} is done, with no PR: {}. {}:\n  {}",
                r.line, r.fix.label, r.fix.command
            ),
            Pr::NotDone | Pr::Unknown => format!("✓ {title} is done"),
        },
        End::Crashed => {
            let r = failure::crashed(&held.title);
            format!("✗ {}. {}:\n  {}", r.line, r.fix.label, r.fix.command)
        }
        End::Failed | End::Unknown => {
            let why = outcome
                .ended
                .reason
                .as_deref()
                .map(gruntas_client::lists::clean)
                .filter(|r| !r.is_empty())
                .unwrap_or_else(|| "its harness gave no reason".into());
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
    /// The daemon's directory, whose questions a session's end withdraws.
    questions: Option<PathBuf>,
    /// The daemon's directory, whose chat route lines a chat-started
    /// session's outcome edits (`chat_route::outcome`).
    chats: Option<PathBuf>,
}

impl Reporter {
    pub fn new(held: Arc<dyn HeldSessions>, say: Arc<dyn Say>) -> Reporter {
        Reporter {
            held,
            say,
            questions: None,
            chats: None,
        }
    }

    /// This reporter, withdrawing the questions held in `dir` for each
    /// session that ends (`questions::withdraw`).
    pub fn withdrawing(mut self, dir: PathBuf) -> Reporter {
        self.questions = Some(dir);
        self
    }

    /// This reporter, saying a chat-started session's outcome on its route
    /// line in `dir` (`chat_route::outcome`: Done with `[Open PR #N]`, or
    /// why not, and `[Follow up]`), the line edited in place. A stop is
    /// said only on a line there is (D19, one message per sentence: a
    /// `stop --all` sends no message per session; the entrance that
    /// stopped them said so).
    pub fn routing_chats(mut self, dir: PathBuf) -> Reporter {
        self.chats = Some(dir);
        self
    }
}

impl Outcomes for Reporter {
    fn report(&self, outcome: &Outcome) {
        if let Some(dir) = &self.questions
            && let Err(e) =
                super::questions::withdraw(dir, &outcome.ended.session, jiff::Timestamp::now())
        {
            eprintln!(
                "gruntas: session {}'s questions were not withdrawn as it ended: {e}",
                outcome.ended.session
            );
        }
        let Some(held) = self.held.get(&outcome.ended.session) else {
            return;
        };
        if let (Some(dir), Some(Origin::Chat { chat, .. })) = (&self.chats, &held.origin)
            && chat == gruntas_client::chat::VIA
        {
            let now = jiff::Timestamp::now();
            if outcome.ended.end == End::Stopped
                && !super::chat_route::has_line(dir, &held.session, now)
            {
                return;
            }
            if let Err(e) = super::chat_route::outcome(dir, outcome, &held, now) {
                eprintln!(
                    "gruntas: session {}'s outcome was not said in the chat: {e}",
                    held.session
                );
            }
            return;
        }
        if let Some(text) = said(&held, outcome) {
            self.say.say(&held, &text);
        }
    }
}

/// A message to a session another of the person's machines runs.
pub trait Forward: Send + Sync {
    /// `text` given to `session`, as from `from`: why not, when it did not
    /// reach it.
    fn message(&self, session: &str, text: &str, from: &From) -> Result<(), String>;

    /// `text` kept for `gruntas status` on `device`, the machine whose
    /// terminal asked for the work: why not, when it did not reach it.
    fn keep_on(&self, device: &str, text: &str) -> Result<(), String> {
        let _ = (device, text);
        Err("nothing forwards to another machine's status here".into())
    }
}

/// The daemon's `Forward`: `HostCommand::Message`, sealed to the machine
/// that runs the session, through the registry (`god::ask`), as an agent's
/// `gruntas_send` goes.
pub struct Ask {
    /// The bridge's keys.
    pub keys: super::announce::Keys,
    /// The machine that runs `session`, from the boards: its device, and
    /// its name to say.
    pub holder: Holder,
}

/// Which machine runs a session: its device and its name, or none.
pub type Holder =
    Box<dyn Fn(&str) -> Option<(gruntas_client::e2e::DeviceId, String)> + Send + Sync>;

impl Forward for Ask {
    fn message(&self, session: &str, text: &str, from: &From) -> Result<(), String> {
        use gruntas_client::host_command::{HostAnswer, HostCommand};
        let (to, name) =
            (self.holder)(session).ok_or_else(|| "no machine of yours runs it".to_string())?;
        let a = (self.keys)(false).map_err(|r| r.message)?;
        let command = HostCommand::Message {
            session: session.to_string(),
            text: text.to_string(),
            origin: from.clone(),
        };
        match super::god::ask(&a, &to, &name, &command, super::god::ASK_WAIT) {
            Ok(HostAnswer::Delivered { .. }) => Ok(()),
            Ok(HostAnswer::Refused { message, .. }) => Err(message),
            Ok(other) => Err(format!("{name} answered {other:?}")),
            Err((_, why)) => Err(why),
        }
    }

    fn keep_on(&self, device: &str, text: &str) -> Result<(), String> {
        use gruntas_client::host_command::{HostAnswer, HostCommand};
        let to = gruntas_client::e2e::DeviceId::parse(device)
            .ok_or_else(|| "its machine is not named by a device id".to_string())?;
        let a = (self.keys)(false).map_err(|r| r.message)?;
        let command = HostCommand::Outcome {
            text: text.to_string(),
        };
        match super::god::ask(
            &a,
            &to,
            "the machine it was asked on",
            &command,
            super::god::ASK_WAIT,
        ) {
            Ok(HostAnswer::Recorded) => Ok(()),
            Ok(HostAnswer::Refused { message, .. }) => Err(message),
            Ok(other) => Err(format!("it answered {other:?}")),
            Err((_, why)) => Err(why),
        }
    }
}

/// The daemon's `Say`, from its state in `dir` (the daemon's): the chat's
/// outbox, a session's inbox (here, or through `forward` on another
/// machine), or `FILE` for `gruntas status`.
pub struct Tell {
    pub dir: PathBuf,
    pub forward: Option<Arc<dyn Forward>>,
}

/// `text` to `caller`, the agent that asked for `held`: in its inbox when
/// this daemon runs it, else through `forward`. Kept for this machine's
/// `status` when neither reaches it, and said so.
fn to_caller(
    dir: &Path,
    forward: Option<&dyn Forward>,
    held: &HeldSession,
    caller: &str,
    text: &str,
) -> std::io::Result<()> {
    let from = From {
        kind: OriginKind::Agent,
        session_id: Some(held.session.clone()),
        device: Some(held.machine.clone()),
        attendance: None,
        via: None,
        role: None,
    };
    if super::lists::here(dir, caller) {
        return super::god::inbox::nudge(dir, caller, text, from);
    }
    let why = match forward {
        Some(f) => match f.message(caller, text, &from) {
            Ok(()) => return Ok(()),
            Err(why) => why,
        },
        None => "this machine does not run it, and nothing forwards here".to_string(),
    };
    eprintln!(
        "gruntas: session {}'s word to the session that asked for it did not reach it ({why}); kept for gruntas status here",
        held.session
    );
    keep(dir, text.strip_prefix("gruntas: ").unwrap_or(text))
}

impl Say for Tell {
    fn say(&self, held: &HeldSession, text: &str) {
        let now = jiff::Timestamp::now();
        let told = match &held.origin {
            Some(Origin::Chat { .. }) => {
                let label = Label {
                    machine: gruntas_client::ring::machine_name(&held.machine),
                    project: held
                        .project
                        .rsplit('/')
                        .next()
                        .map(str::to_string)
                        .filter(|p| !p.is_empty()),
                    session: None,
                    kind: "Session".into(),
                };
                let send = ChatSend::Message {
                    id: gruntas_store::new_id(),
                    label: Some(label),
                    text: text.to_string(),
                    buttons: Vec::new(),
                    item: Some(ChatItem::Session {
                        session: held.session.clone(),
                    }),
                    ring: None,
                };
                follow::say(&self.dir, send, now)
            }
            Some(Origin::Session { session }) => to_caller(
                &self.dir,
                self.forward.as_deref(),
                held,
                session,
                &format!("gruntas: {text}"),
            ),
            Some(Origin::Terminal { device }) => {
                to_terminal(&self.dir, self.forward.as_deref(), held, device, text)
            }
            _ => keep(&self.dir, text),
        };
        if let Err(e) = told {
            eprintln!(
                "gruntas: session {}'s outcome was not said: {e}",
                held.session
            );
        }
    }
}

/// Needs you, said to the agent that asked for `held` (an MCP caller, here
/// or through `forward`), in its inbox: the chat is rung and the terminal
/// shows it on `gruntas status`, so they are told nothing here.
pub fn needs_you(
    dir: &Path,
    forward: Option<&dyn Forward>,
    held: &HeldSession,
    question: &str,
) -> std::io::Result<()> {
    let question = gruntas_client::lists::clean(question);
    let line = format!("? \"{}\" needs you: {question}", held.title);
    match &held.origin {
        Some(Origin::Session { session }) => {
            to_caller(dir, forward, held, session, &format!("gruntas: {line}"))
        }
        // A person at another machine's terminal: there, on its status.
        Some(Origin::Terminal { device }) => to_terminal(dir, forward, held, device, &line),
        _ => Ok(()),
    }
}

/// `text` to the `gruntas status` of `device`, the machine whose terminal
/// asked for `held` (D14): through `forward`; kept on this machine's
/// `status` when it does not reach it, and said so.
fn to_terminal(
    dir: &Path,
    forward: Option<&dyn Forward>,
    held: &HeldSession,
    device: &str,
    text: &str,
) -> std::io::Result<()> {
    let why = match forward {
        Some(f) => match f.keep_on(device, text) {
            Ok(()) => return Ok(()),
            Err(why) => why,
        },
        None => "nothing forwards here".to_string(),
    };
    eprintln!(
        "gruntas: session {}'s word to the machine it was asked on did not reach it ({why}); kept for gruntas status here",
        held.session
    );
    keep(dir, text)
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    #[serde(default)]
    unseen: Vec<String>,
}

fn read(dir: &Path) -> Kept {
    std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// `text` kept for `gruntas status`.
pub fn keep(dir: &Path, text: &str) -> std::io::Result<()> {
    let _held = super::questions::locked(dir, LOCK)?;
    let mut k = read(dir);
    k.unseen.push(text.to_string());
    let over = k.unseen.len().saturating_sub(MOST);
    k.unseen.drain(..over);
    write_private_synced(
        dir,
        FILE,
        &serde_json::to_vec(&k).map_err(std::io::Error::other)?,
    )
}

/// The outcomes `gruntas status` has not shown yet, oldest first.
pub fn unseen(dir: &Path) -> Vec<String> {
    read(dir).unseen
}

/// `shown` seen: no longer shown. One kept meanwhile stays, the same
/// words as one shown too: only the oldest, which `unseen` gave, go.
pub fn seen(dir: &Path, shown: &[String]) {
    if shown.is_empty() {
        return;
    }
    let Ok(_held) = super::questions::locked_briefly(dir, LOCK) else {
        return;
    };
    let mut k = read(dir);
    // The oldest past `MOST` may have gone meanwhile: what is left of
    // `shown` is where the kept lines start.
    let from = (0..shown.len())
        .find(|&i| k.unseen.starts_with(&shown[i..]))
        .unwrap_or(shown.len());
    k.unseen.drain(..shown.len() - from);
    if let Ok(b) = serde_json::to_vec(&k) {
        let _ = write_private_synced(dir, FILE, &b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::chat::{ChatInput, ChatUpdate};
    use gruntas_client::direction::fake::{self, FakeHeld, FakeOutcomes, FakePrOpener, SESSION};
    use gruntas_client::direction::{Entrance, SessionEnded};
    use gruntas_client::host_command::HostAnswer;
    use std::sync::Mutex;

    const CALLER: &str = "0190f3c2-0000-7000-8000-00000000ca11";

    fn dir(name: &str) -> PathBuf {
        let home =
            std::env::temp_dir().join(format!("gruntas-u09-out-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let dir = home.join("daemon");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(home.join(gruntas_api::home::CONFIG), r#"{"remote":"full"}"#).unwrap();
        dir
    }

    fn ended(end: End, changed: bool) -> SessionEnded {
        SessionEnded {
            session: SESSION.into(),
            branch: fake::held_session().branch,
            changed,
            end,
            reason: None,
        }
    }

    /// What was said, each with the origin it went back to.
    #[derive(Default)]
    struct Heard(Mutex<Vec<(Option<Origin>, String)>>);

    impl Say for Heard {
        fn say(&self, held: &HeldSession, text: &str) {
            self.0
                .lock()
                .unwrap()
                .push((held.origin.clone(), text.to_string()));
        }
    }

    /// D14 (U01's pending test, un-pended): back to the chat message it
    /// came from, by its title, never its id; a stop has no PR.
    #[test]
    fn u09_an_outcome_goes_back_where_the_work_was_asked() {
        let h = fake::held_session();
        let heard = Arc::new(Heard::default());
        let outcomes = Reporter::new(Arc::new(FakeHeld::with(vec![h.clone()])), heard.clone());
        fake::end_session(
            &ended(End::Done, true),
            &h,
            &FakePrOpener::opened(),
            &outcomes,
        );
        let sent = heard.0.lock().unwrap();
        let (to, text) = &sent[0];
        assert_eq!(to, &h.origin, "D14: back to the chat message it came from");
        assert!(
            text.contains(&h.title) && !text.contains(SESSION),
            "D7, D19: {text}"
        );
        drop(sent);
        let o = fake::end_session(
            &ended(End::Stopped, true),
            &h,
            &FakePrOpener::opened(),
            &FakeOutcomes::default(),
        );
        assert_eq!(o.pr, Pr::NotDone);
    }

    /// D14, D15: Done carries the PR, or why there is none; failed says
    /// why; each with one fix, its command alone on its own line (D18).
    #[test]
    fn u09_done_carries_the_pr_or_why_there_is_none() {
        let h = fake::held_session();
        let say = |end, pr| {
            said(
                &h,
                &Outcome {
                    ended: SessionEnded {
                        reason: Some("the tests would not build".into()),
                        ..ended(end, true)
                    },
                    pr,
                },
            )
            .unwrap_or_default()
        };
        assert_eq!(
            say(
                End::Done,
                Pr::Opened {
                    url: "https://github.com/acme/shop/pull/7".into()
                }
            ),
            "✓ \"Fix the login test\" is done: https://github.com/acme/shop/pull/7"
        );
        assert_eq!(
            say(End::Done, Pr::NoChanges),
            "✓ \"Fix the login test\" is done, with no changes, so no PR"
        );
        let no_sign_in = say(
            End::Done,
            Pr::NoSignIn {
                branch: h.branch.clone(),
                command:
                    "gh pr create --head gruntas/fix-the-login-test --title 'Fix the login test'"
                        .into(),
            },
        );
        assert_eq!(
            no_sign_in.lines().last(),
            Some("  gh pr create --head gruntas/fix-the-login-test --title 'Fix the login test'"),
            "{no_sign_in}"
        );
        assert!(
            no_sign_in.contains(&h.branch) && no_sign_in.contains("GitHub isn't signed in"),
            "{no_sign_in}"
        );
        let failed_pr = say(End::Done, Pr::Failed(failure::crashed("x")));
        assert!(
            failed_pr.starts_with("✓ \"Fix the login test\" is done, with no PR:"),
            "{failed_pr}"
        );
        assert_eq!(
            say(End::Failed, Pr::NotDone),
            "✗ \"Fix the login test\" failed: the tests would not build. Pick it up again:\n  gruntas sessions attach 'Fix the login test'"
        );
        assert!(say(End::Crashed, Pr::NotDone).contains("Its work is kept"));
        assert_eq!(
            said(
                &h,
                &Outcome {
                    ended: ended(End::Stopped, true),
                    pr: Pr::NotDone
                }
            ),
            None,
            "a stop is the person's own: nothing said"
        );
        for text in [no_sign_in, failed_pr] {
            assert!(
                !text.contains(SESSION) && !text.contains(&h.worktree),
                "D19: no ids or paths: {text}"
            );
        }
    }

    /// One outcome per entrance (R-DIR-11, R-DIR-13): the chat, the MCP
    /// caller's inbox, the terminal's `status`.
    #[test]
    fn u09_one_outcome_per_entrance() {
        let dir = dir("entrances");
        let chat = fake::held_session();
        let caller = HeldSession {
            entrance: Entrance::Mcp,
            origin: Some(Origin::Session {
                session: CALLER.to_string(),
            }),
            ..chat.clone()
        };
        let terminal = HeldSession {
            entrance: Entrance::Terminal,
            origin: None,
            ..chat.clone()
        };
        // The caller is a session this daemon runs.
        {
            use crate::protocol::{Activity, PluginHarness, Registration};
            let mut r = crate::daemon::registry::Registry::default();
            r.apply(&Activity::Register(Registration {
                session_id: CALLER.to_string(),
                harness: PluginHarness::Claude,
                harness_pid: None,
                config_home: None,
                cwd: None,
                repository: None,
                transcript_path: None,
                attendance: None,
            }));
            r.save(&dir).unwrap();
        }
        let outcome = Outcome {
            ended: ended(End::Done, true),
            pr: Pr::Opened {
                url: "https://github.com/acme/shop/pull/7".into(),
            },
        };
        for held in [&chat, &caller, &terminal] {
            let outcomes = Reporter::new(
                Arc::new(FakeHeld::with(vec![held.clone()])),
                Arc::new(Tell {
                    dir: dir.clone(),
                    forward: None,
                }),
            );
            outcomes.report(&outcome);
        }
        // The chat: one message about the session.
        let follow: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join(follow::FILE)).unwrap()).unwrap();
        let waiting = follow["waiting"].as_array().unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0]["send"]["item"]["session"], SESSION);
        assert!(
            waiting[0]["send"]["text"]
                .as_str()
                .unwrap()
                .contains("pull/7")
        );
        // The MCP caller: one line in its inbox.
        let inbox = std::fs::read_to_string(super::super::god::inbox::path(&dir, CALLER)).unwrap();
        assert_eq!(inbox.lines().count(), 1);
        assert!(
            inbox.contains("is done: https://github.com/acme/shop/pull/7"),
            "{inbox}"
        );
        // Needs you reaches the caller's inbox too; the chat and the
        // terminal hear it from the ring and `status`.
        for held in [&chat, &caller, &terminal] {
            needs_you(&dir, None, held, "Merge it?").unwrap();
        }
        let inbox = std::fs::read_to_string(super::super::god::inbox::path(&dir, CALLER)).unwrap();
        assert_eq!(inbox.lines().count(), 2, "{inbox}");
        assert!(inbox.contains("needs you: Merge it?"), "{inbox}");
        // The terminal: once on `status`.
        let lines = unseen(&dir);
        assert_eq!(
            lines,
            ["✓ \"Fix the login test\" is done: https://github.com/acme/shop/pull/7"]
        );
        // The same words kept again before they were marked seen stay.
        keep(&dir, &lines[0]).unwrap();
        seen(&dir, &lines);
        assert_eq!(
            unseen(&dir),
            lines,
            "the second Done of the same words stays to be shown"
        );
        seen(&dir, &lines);
        assert!(unseen(&dir).is_empty(), "shown once");
    }

    /// A session's end, even a stop that says nothing, withdraws the
    /// question it held.
    #[test]
    fn u09_reporting_an_end_withdraws_the_sessions_question() {
        let dir = dir("end-withdraws");
        let h = fake::held_session();
        let sessions = Arc::new(FakeHeld::with(vec![h.clone()]));
        let hold = super::super::questions::Hold::new(dir.clone(), sessions.clone());
        let q = gruntas_client::protocol::Question {
            id: "q".into(),
            header: String::new(),
            question: "Merge it?".into(),
            options: Vec::new(),
            multi_select: false,
            secret: false,
        };
        gruntas_client::direction::QuestionHold::hold(
            &hold,
            gruntas_client::direction::HeldQuestion {
                session: SESSION.into(),
                title: h.title.clone(),
                request: "r1".into(),
                question: q,
            },
        );
        assert_eq!(
            super::super::questions::waiting(&dir, jiff::Timestamp::now()).len(),
            1
        );
        let heard = Arc::new(Heard::default());
        Reporter::new(sessions, heard.clone())
            .withdrawing(dir.clone())
            .report(&Outcome {
                ended: ended(End::Stopped, false),
                pr: Pr::NotDone,
            });
        assert!(super::super::questions::waiting(&dir, jiff::Timestamp::now()).is_empty());
        assert!(heard.0.lock().unwrap().is_empty(), "a stop says nothing");
    }

    /// The forwarded messages, each with the session it went to.
    #[derive(Default)]
    struct Sent(Mutex<Vec<(String, String)>>, bool);

    impl Forward for Sent {
        fn message(&self, session: &str, text: &str, from: &From) -> Result<(), String> {
            assert_eq!(
                (from.kind, from.session_id.as_deref()),
                (OriginKind::Agent, Some(SESSION)),
                "from the started session, as an agent"
            );
            if self.1 {
                return Err("laptop is asleep".into());
            }
            self.0
                .lock()
                .unwrap()
                .push((session.to_string(), text.to_string()));
            Ok(())
        }
    }

    /// R-DIR-11 across machines: a caller another machine runs gets its
    /// outcome and its question there, through `Forward` (the sealed
    /// `HostCommand::Message`), not on this machine's `status`; one that
    /// can't be reached is kept here rather than lost.
    #[test]
    fn u09_a_caller_on_another_machine_hears_through_the_sealed_path() {
        let dir = dir("remote-caller");
        let h = HeldSession {
            entrance: Entrance::Mcp,
            origin: Some(Origin::Session {
                session: CALLER.to_string(),
            }),
            ..fake::held_session()
        };
        let sent = Arc::new(Sent::default());
        let outcome = Outcome {
            ended: ended(End::Done, true),
            pr: Pr::Opened {
                url: "https://github.com/acme/shop/pull/7".into(),
            },
        };
        Reporter::new(
            Arc::new(FakeHeld::with(vec![h.clone()])),
            Arc::new(Tell {
                dir: dir.clone(),
                forward: Some(sent.clone()),
            }),
        )
        .report(&outcome);
        needs_you(&dir, Some(&*sent), &h, "Merge it?").unwrap();
        let sent_now = sent.0.lock().unwrap().clone();
        assert_eq!(sent_now.len(), 2, "{sent_now:?}");
        assert!(sent_now.iter().all(|(to, _)| to == CALLER));
        assert!(
            sent_now[0]
                .1
                .contains("is done: https://github.com/acme/shop/pull/7")
                && sent_now[1].1.contains("needs you: Merge it?"),
            "{sent_now:?}"
        );
        assert!(
            unseen(&dir).is_empty(),
            "not kept on the running machine's status"
        );
        assert!(
            !super::super::god::inbox::path(&dir, CALLER).exists(),
            "nor in a local inbox nobody reads"
        );
        // Unreachable: kept here, never lost.
        let asleep = Arc::new(Sent(Mutex::default(), true));
        Reporter::new(
            Arc::new(FakeHeld::with(vec![h])),
            Arc::new(Tell {
                dir: dir.clone(),
                forward: Some(asleep),
            }),
        )
        .report(&outcome);
        assert_eq!(
            unseen(&dir),
            ["✓ \"Fix the login test\" is done: https://github.com/acme/shop/pull/7"]
        );
    }

    /// U11: a terminal start placed on another machine (D8) has its outcome,
    /// and its held question, shown on the `status` of the machine the
    /// person typed on: the running machine holds it with that machine as
    /// its origin (`start::held_origin`, from the `direct`'s signer), and
    /// says both there (`Forward::keep_on`, the sealed `outcome` command,
    /// which that machine keeps for its `status`). Unreachable, they are
    /// kept here, never lost.
    #[test]
    fn u11_a_terminal_start_placed_elsewhere_reports_to_the_typing_machines_status() {
        use gruntas_client::direction::Request;
        const LAPTOP: &str = "0123456789abcdef0123456789abcdef";
        // The `direct` from the laptop's terminal, as this machine's entry
        // marks it: held with the laptop as its origin.
        let r = Request {
            remote: true,
            sent_from: Some(LAPTOP.into()),
            ..Request::new("fix the login test", Entrance::Terminal)
        };
        assert_eq!(
            super::super::start::held_origin(&r),
            Some(Origin::Terminal {
                device: LAPTOP.into()
            })
        );
        assert_eq!(
            super::super::start::held_origin(&Request {
                remote: false,
                ..r.clone()
            }),
            None,
            "typed here: this machine's status"
        );
        let sealed = Request {
            origin: Some(Origin::Terminal {
                device: LAPTOP.into(),
            }),
            ..Request::new("fix it", Entrance::Terminal)
        };
        assert!(sealed.unfit().is_some(), "never carried by a request");
        // The laptop keeps what the sealed command brings for its status.
        struct Laptop(PathBuf, bool);
        impl Forward for Laptop {
            fn message(&self, _: &str, _: &str, _: &From) -> Result<(), String> {
                panic!("no session asked for it")
            }
            fn keep_on(&self, device: &str, text: &str) -> Result<(), String> {
                assert_eq!(device, LAPTOP);
                if self.1 {
                    return Err("laptop is asleep".into());
                }
                keep(&self.0, text).map_err(|e| e.to_string())
            }
        }
        let (studio, laptop) = (dir("typed-elsewhere-studio"), dir("typed-elsewhere-laptop"));
        let h = HeldSession {
            entrance: Entrance::Terminal,
            origin: super::super::start::held_origin(&r),
            ..fake::held_session()
        };
        let forward = Arc::new(Laptop(laptop.clone(), false));
        let outcome = Outcome {
            ended: ended(End::Done, true),
            pr: Pr::Opened {
                url: "https://github.com/acme/shop/pull/7".into(),
            },
        };
        Reporter::new(
            Arc::new(FakeHeld::with(vec![h.clone()])),
            Arc::new(Tell {
                dir: studio.clone(),
                forward: Some(forward.clone()),
            }),
        )
        .report(&outcome);
        needs_you(&studio, Some(&*forward), &h, "Merge it?").unwrap();
        assert_eq!(
            unseen(&laptop),
            [
                "✓ \"Fix the login test\" is done: https://github.com/acme/shop/pull/7",
                "? \"Fix the login test\" needs you: Merge it?"
            ],
            "on the typing machine's status"
        );
        assert!(unseen(&studio).is_empty(), "not the running machine's");
        // Unreachable: kept here.
        let asleep = Arc::new(Laptop(laptop, true));
        Reporter::new(
            Arc::new(FakeHeld::with(vec![h])),
            Arc::new(Tell {
                dir: studio.clone(),
                forward: Some(asleep),
            }),
        )
        .report(&outcome);
        assert_eq!(unseen(&studio).len(), 1);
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
        Reporter::new(
            store.clone(),
            Arc::new(Tell {
                dir: dir.clone(),
                forward: None,
            }),
        )
        .report(&Outcome {
            ended: ended(End::Done, true),
            pr: Pr::Opened {
                url: "https://github.com/acme/shop/pull/7".into(),
            },
        });
        let follow: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join(follow::FILE)).unwrap()).unwrap();
        let item: ChatItem =
            serde_json::from_value(follow["waiting"][0]["send"]["item"].clone()).unwrap();
        let reply = ChatUpdate {
            id: "0190f3c2-0000-7000-8000-0000000000bb".into(),
            at: "2026-12-19T09:00:00Z".into(),
            input: ChatInput::Reply {
                message: 8,
                to: 7,
                text: "Also cover the logout path".into(),
                item: Some(item),
                quoted: None,
            },
        };
        let to = Mutex::new(Vec::new());
        let deliver = |s: &super::super::god::inbox::Steer| {
            to.lock().unwrap().push(s.clone());
            HostAnswer::Delivered {
                session: SESSION.into(),
            }
        };
        let m = follow::Machine {
            name: "studio",
            remote: gruntas_client::remote::Remote::Full,
            tasks: &[],
        };
        assert!(
            follow::reply(&dir, &m, &reply, &deliver, jiff::Timestamp::now()).unwrap(),
            "a reply to Done is a message to its session"
        );
        let to = to.lock().unwrap();
        assert!(
            matches!(&to[..], [super::super::god::inbox::Steer::Message { text, .. }] if text.contains("Also cover the logout path")),
            "{to:?}"
        );
        // Its branch and worktree are the held session's own: a message to
        // the same session runs there.
        assert!(
            store.get(SESSION).is_some(),
            "the session the reply reached is still held"
        );
    }
}
