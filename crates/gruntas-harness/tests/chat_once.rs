//! OC11: one message per event, each one answerable, saying what the agent
//! said. The owner's first two live runs from Telegram (2026-12-29) replayed
//! over the daemon's own action (the real routing, start path, end hook and
//! outcomes), a fake engine and a fake chat that shows what a phone does; and
//! a yes or a no typed for a start.

#![cfg(unix)]

use gruntas_client::chat::{AssistantFlag, Button, ChatInput, ChatItem, ChatSend, ChatUpdate};
use gruntas_client::direction::fake::{self, FakeHeld, FakeHold, FakePolicy, SESSION};
use gruntas_client::direction::hooks::{HeldSession, HeldSessions, Pr, PrOpener, Profile, SessionEnded, Stands};
use gruntas_client::direction::routing::Project;
use gruntas_client::direction::{Action, AskKind, Asked, Decision, Entrance, Request, SessionState};
use gruntas_client::host_command::{AssistantReply, HostAnswer};
use gruntas_client::remote::Remote;
use gruntas_harness::sync::chat::{Desk, Host, Link};
use gruntas_harness::sync::direction::{end_hook, said_last, Parts};
use gruntas_harness::sync::outcomes::{Reporter, Tell};
use gruntas_harness::sync::rings::Unsent;
use gruntas_harness::sync::start::fakes::{FakeEngine, FakePlace};
use gruntas_harness::sync::start::{Placement, StartPath};
use gruntas_harness::sync::{chat_route, follow};
use jiff::{SignedDuration, Timestamp};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn noon() -> Timestamp {
    "2026-12-29T12:00:00Z".parse().unwrap()
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gruntas-oc11-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A message as the phone shows it now: its id, text and buttons (text,
/// reference), and what a press or a reply goes to.
#[derive(Debug, Clone)]
struct Shown {
    id: String,
    text: String,
    buttons: Vec<(String, String)>,
    item: Option<ChatItem>,
}

/// The chat, as the registry and the relay make it: a message rings, an
/// edit rings nothing and shows no button, whatever it carries.
#[derive(Default)]
struct Phone {
    held: Mutex<Vec<ChatUpdate>>,
    shown: Mutex<Vec<Shown>>,
    edits: AtomicUsize,
    n: AtomicUsize,
    /// It answers nothing it is sent.
    down: AtomicBool,
}

impl Link for Phone {
    fn updates(&self) -> Result<Vec<ChatUpdate>, String> {
        Ok(self.held.lock().unwrap().clone())
    }
    fn ack(&self, id: &str) -> Result<(), String> {
        self.held.lock().unwrap().retain(|u| u.id != id);
        Ok(())
    }
    fn send(&self, s: &ChatSend) -> Result<(), Unsent> {
        assert_eq!(s.check(), Ok(()), "{s:?}");
        if self.down.load(Ordering::SeqCst) {
            return Err(Unsent::Later("the registry did not answer".into()));
        }
        let mut shown = self.shown.lock().unwrap();
        match s {
            // The pinned count is not part of the talk.
            ChatSend::Message { text, .. } | ChatSend::Edit { text, .. } if text.contains(" need you · ") => {}
            ChatSend::Message { id, text, buttons, item, .. } => {
                let buttons = buttons.iter().map(|b| match b {
                    Button::Press { text, reference } => (text.clone(), reference.clone()),
                    Button::FaceId { text, .. } => (text.clone(), "faceid".into()),
                });
                shown.push(Shown { id: id.clone(), text: text.clone(), buttons: buttons.collect(), item: item.clone() });
            }
            ChatSend::Edit { of, text, buttons, .. } => {
                assert!(buttons.is_empty(), "an edit with buttons, which nobody would see: {s:?}");
                let m = shown.iter_mut().find(|m| m.id == *of).expect("an edit of a message that was sent");
                (m.text, m.buttons) = (text.clone(), Vec::new());
                self.edits.fetch_add(1, Ordering::SeqCst);
            }
            ChatSend::Typing | ChatSend::Pin { .. } => {}
        }
        Ok(())
    }
    fn flag(&self, _: &AssistantFlag) -> Result<(), String> {
        Ok(())
    }
}

impl Phone {
    fn does(&self, at: Timestamp, input: impl FnOnce(i64) -> ChatInput) {
        let n = self.n.fetch_add(1, Ordering::SeqCst);
        let id = format!("00000000-0000-4000-8000-{n:012x}");
        self.held.lock().unwrap().push(ChatUpdate { id, at: at.to_string(), input: input(100 + n as i64) });
    }

    /// Every message, as it shows now.
    fn all(&self) -> Vec<(String, Vec<String>)> {
        self.shown.lock().unwrap().iter().map(|m| (m.text.clone(), m.buttons.iter().map(|b| b.0.clone()).collect())).collect()
    }

    fn count(&self) -> usize {
        self.shown.lock().unwrap().len()
    }

    fn last(&self) -> Shown {
        self.shown.lock().unwrap().last().cloned().expect("something said")
    }
}

/// `text` and `buttons` as `Phone::all` has them.
fn msg(text: &str, buttons: &[&str]) -> (String, Vec<String>) {
    (text.into(), buttons.iter().map(|b| b.to_string()).collect())
}

/// The assistant's machine, its action `direct`.
struct Machine {
    designated: bool,
    direct: Box<dyn Fn(Request) -> Decision + Send + Sync>,
    held: Arc<FakeHeld>,
    /// What reached the assistant.
    asked: Mutex<Vec<String>>,
    /// The person's other machines can't be read.
    unread: bool,
}

impl Host for Machine {
    fn designated(&self) -> bool {
        self.designated
    }
    fn routes_chats(&self) -> bool {
        true
    }
    fn name(&self) -> String {
        "studio".into()
    }
    fn account(&self) -> Option<String> {
        Some("acct_1".into())
    }
    fn remote(&self) -> Remote {
        Remote::Steer
    }
    fn ask(&self, text: &str, _: i64, take: &(dyn Fn() -> Result<(), String> + Sync)) -> HostAnswer {
        take().unwrap();
        self.asked.lock().unwrap().push(text.rsplit("writes in the chat: ").next().unwrap().into());
        HostAnswer::Reply(Box::new(AssistantReply { text: "the assistant's answer".into(), plan: None, brief: None }))
    }
    fn direct(&self, r: Request) -> Decision {
        (self.direct)(r)
    }
    fn sessions(&self) -> Option<Vec<HeldSession>> {
        Some(self.held.list())
    }
    fn asked_elsewhere(&self) -> Option<bool> {
        if self.unread { None } else { Some(self.held.list().iter().any(|h| h.worktree.is_empty() && h.state == SessionState::Waiting)) }
    }
}

/// The chat and the machine it talks to, and the time there.
struct Chat {
    phone: Phone,
    m: Machine,
    desk: Desk,
    now: Timestamp,
}

impl Chat {
    fn new(d: &Path, held: Arc<FakeHeld>, direct: impl Fn(Request) -> Decision + Send + Sync + 'static) -> Chat {
        let desk = Desk::new(d.to_path_buf()).paced(jiff::tz::TimeZone::UTC, Duration::from_millis(20), Duration::from_secs(10));
        Chat { phone: Phone::default(), m: Machine { designated: true, direct: Box::new(direct), held, asked: Mutex::default(), unread: false }, desk, now: noon() }
    }

    fn pass(&mut self) {
        self.desk.pass(&self.phone, &self.m, self.now);
    }

    /// Ten seconds later, `text` typed as a message of its own.
    fn types(&mut self, text: &str) {
        self.now += SignedDuration::from_secs(10);
        self.phone.does(self.now, |message| ChatInput::Text { message, text: text.into() });
        self.pass();
    }

    /// Ten seconds later, `text` typed in reply to the last message.
    fn replies(&mut self, text: &str) {
        self.now += SignedDuration::from_secs(10);
        let item = self.phone.last().item;
        self.phone.does(self.now, |message| ChatInput::Reply { message, to: 1, text: text.into(), item, quoted: None });
        self.pass();
    }

    /// Ten seconds later, the button `label` of the last message pressed: one
    /// the phone shows.
    fn presses(&mut self, label: &str) {
        self.now += SignedDuration::from_secs(10);
        let m = self.phone.last();
        let reference = m.buttons.iter().find(|b| b.0 == label).unwrap_or_else(|| panic!("no {label} to press on {m:?}")).1.clone();
        self.phone.does(self.now, |_| ChatInput::Button { to: 1, reference, item: m.item.unwrap() });
        self.pass();
    }

    fn assistant_heard(&self) -> Vec<String> {
        self.m.asked.lock().unwrap().clone()
    }
}

/// GitHub: what came of the PR at each end, in order, and where it stands;
/// and what each end had asked for its body.
#[derive(Default)]
struct GitHub(Mutex<VecDeque<(Pr, Stands)>>, Mutex<Vec<String>>);

impl PrOpener for GitHub {
    fn open(&self, ended: &SessionEnded, _: &HeldSession) -> Pr {
        self.1.lock().unwrap().push(ended.asked.clone().unwrap_or_default());
        self.0.lock().unwrap().front().expect("an end the test expects").0.clone()
    }
    fn stands(&self, _: &HeldSession) -> Stands {
        self.0.lock().unwrap().front().expect("an end the test expects").1.clone()
    }
}

/// The owner's machine: Ask first, and one session of theirs in the project,
/// waiting on them.
struct Live {
    chat: Chat,
    engine: Arc<FakeEngine>,
    path: StartPath,
    held: Arc<FakeHeld>,
    github: Arc<GitHub>,
}

impl Live {
    fn new(name: &str) -> Live {
        let d = dir(name);
        let theirs = HeldSession { entrance: Entrance::Terminal, origin: None, state: SessionState::Waiting, ..fake::held_session() };
        let held = Arc::new(FakeHeld::with(vec![theirs]));
        let (engine, github) = (Arc::new(FakeEngine::new(4)), Arc::new(GitHub::default()));
        let tell = Arc::new(Tell { dir: d.clone(), forward: None });
        let outcomes = Arc::new(Reporter::new(held.clone(), tell).withdrawing(d.clone()).routing_chats(d.clone()));
        let (action, path) = gruntas_harness::sync::direction::build(Parts {
            here: held.clone(),
            others: Box::new(Vec::new),
            projects: Box::new(|| vec![Project::named("gruntas"), Project::named("shop")]),
            policy: Arc::new(FakePolicy::allow(Profile::Chat)),
            hold: Arc::new(FakeHold::default()),
            engine: engine.clone(),
            place: Arc::new(FakePlace::new(Placement::Here)),
            ask_first: Box::new(|| true),
            on_end: end_hook(github.clone(), outcomes, |_| true, Arc::new(|| vec!["laptop".into()])),
        });
        Live { chat: Chat::new(&d, held.clone(), move |r| action.direct(r)), engine, path, held, github }
    }

    /// The session the chat started.
    fn started(&self) -> HeldSession {
        self.held.list().into_iter().find(|h| h.session != SESSION).expect("a session the chat started")
    }

    /// Two minutes later its turn ends: its agent said `said`, and `pr` came
    /// of it, which `stands` as said. It is one more message.
    fn turn_ends(&mut self, said: &str, pr: Pr, stands: Stands) {
        self.chat.now += SignedDuration::from_mins(2);
        let before = self.chat.phone.count();
        self.github.0.lock().unwrap().push_back((pr, stands));
        let session = self.started().session;
        said_last(&session, said);
        self.path.turn_ended(&session);
        // The end is told on a thread of its own.
        let since = Instant::now();
        while self.chat.phone.count() == before {
            assert!(since.elapsed() < Duration::from_secs(30), "never said: {:?}", self.chat.phone.all());
            self.chat.pass();
        }
        self.chat.pass();
        self.github.0.lock().unwrap().pop_front();
    }
}

const PR: &str = "https://github.com/gruntas/gruntas/pull/1018";

fn open() -> Stands {
    Stands::Open { url: PR.into() }
}

/// The first live run: a question after a question, a typed yes, the work,
/// and a turn that changed nothing. Then: an edit no one could answer, a yes
/// the assistant guessed at, Done twice with its link three times, and
/// "Nothing changed, so no PR" in place of the answer.
#[test]
fn oc11_the_first_live_run_replayed() {
    let mut r = Live::new("first");
    r.chat.types("add a line about Telegram to the README in gruntas");
    assert_eq!(r.chat.phone.all(), [msg("New work, or a reply to \"Fix the login test\"?", &["New work", "Reply"])]);

    r.chat.presses("New work");
    let first = msg("New work, or a reply to \"Fix the login test\"?\n→ New work", &[]);
    assert_eq!(r.chat.phone.all(), [first.clone(), msg("Start \"Add a line about Telegram to the README\" in gruntas?", &["Start", "Somewhere else"])]);
    assert!(r.engine.begun.lock().unwrap().is_empty(), "nothing before the yes");

    r.chat.types("yes");
    let second = msg("Start \"Add a line about Telegram to the README\" in gruntas?\n→ Start", &[]);
    assert_eq!(r.chat.phone.all(), [first.clone(), second.clone(), msg("Started in gruntas · Add a line about Telegram to the README", &["Stop", "Wrong place"])]);
    assert_eq!(r.engine.begun.lock().unwrap().len(), 1);
    assert!(r.chat.assistant_heard().is_empty(), "the yes never reached the assistant");

    r.turn_ends(&format!("I read the README first.\n\nAdded a line about Telegram under Install, in {}/README.md.", r.started().worktree), Pr::Opened { url: PR.into() }, open());
    let started = msg("Started in gruntas · Add a line about Telegram to the README", &[]);
    let ready = msg(&format!("✓ PR ready · Add a line about Telegram to the README · gruntas\nI read the README first.\nAdded a line about Telegram under Install, in README.md.\n{PR}"), &["Follow up"]);
    assert_eq!(r.chat.phone.all(), [first.clone(), second.clone(), started.clone(), ready.clone()]);

    r.chat.replies("is it released?");
    r.turn_ends("No. The PR is open, and nothing is released before it is merged.", Pr::NoChanges, open());
    let sent = msg("Sent to \"Add a line about Telegram to the README\"", &[]);
    let still = msg(&format!("✓ PR ready · Add a line about Telegram to the README · gruntas\nNo. The PR is open, and nothing is released before it is merged.\n{PR}"), &["Follow up"]);
    assert_eq!(r.chat.phone.all(), [first, second, started, ready, sent, still], "6 messages for 6 events");
    assert_eq!(r.chat.phone.edits.load(Ordering::SeqCst), 4, "each line closed once");
}

/// The second live run: work said to be new, and more of it on the same PR.
/// Then: "New work:" in the titles, and the same line and link again for a
/// changelog entry and a release commit; and Done, with the PR still open.
#[test]
fn oc11_the_second_live_run_replayed() {
    let mut r = Live::new("second");
    r.chat.types("new work: say in the README that it is free in gruntas");
    let title = "Say in the README that it is free";
    assert_eq!(r.chat.phone.all(), [msg(&format!("Start \"{title}\" in gruntas?"), &["Start", "Somewhere else"])]);
    r.chat.presses("Start");
    r.turn_ends("The README says it is free.", Pr::Opened { url: PR.into() }, open());
    r.chat.replies("release it");
    r.turn_ends("Added a changelog entry and a release commit. It is not released: that takes a merge.", Pr::Updated { url: PR.into() }, open());
    r.chat.presses("Follow up");
    r.chat.replies("ok, I merged it");
    r.turn_ends("Good.", Pr::NoChanges, Stands::Merged { url: PR.into() });
    let sent = msg(&format!("Sent to \"{title}\""), &[]);
    assert_eq!(
        r.chat.phone.all(),
        [
            msg(&format!("Start \"{title}\" in gruntas?\n→ Start"), &[]),
            msg(&format!("Started in gruntas · {title}"), &[]),
            msg(&format!("✓ PR ready · {title} · gruntas\nThe README says it is free.\n{PR}"), &["Follow up"]),
            sent.clone(),
            msg(&format!("✓ PR ready · {title} · gruntas\nUpdated PR #1018: Added a changelog entry and a release commit. It is not released: that takes a merge.\n{PR}"), &["Follow up"]),
            msg(&format!("What next for \"{title}\"? Reply to this message"), &[]),
            sent,
            msg(&format!("✓ Done · {title} · gruntas\nGood.\nIts PR is merged\n{PR}"), &["Follow up"]),
        ],
        "8 messages for 8 events"
    );
    // What was asked is kept through every turn, for the PR.
    assert_eq!(*r.github.1.lock().unwrap(), ["new work: say in the README that it is free in gruntas"; 3]);
    for (text, _) in r.chat.phone.all() {
        assert!(text.matches(PR).count() <= 1 && !text.to_lowercase().contains("new work"), "{text}");
        assert!(!text.contains("Done") || !text.contains("ready"), "{text}");
    }
}

/// GitHub could not be asked at a later end: what the last one knew counts,
/// so a task with an open PR is not called Done; and a branch pushed with no
/// PR is still to be delivered after a turn that changed nothing.
#[test]
fn oc11_what_stands_is_remembered_while_github_cannot_be_asked() {
    let mut r = Live::new("remembered");
    r.chat.types("new work: tidy the docs in gruntas");
    r.chat.presses("Start");
    r.turn_ends("Tidied.", Pr::Opened { url: PR.into() }, open());
    r.chat.replies("thanks");
    r.turn_ends("You're welcome.", Pr::NoChanges, Stands::Unknown);
    assert_eq!(r.chat.phone.last().text, format!("✓ PR ready · Tidy the docs · gruntas\nYou're welcome.\n{PR}"));

    let mut r = Live::new("undelivered");
    r.chat.types("new work: tidy the docs in gruntas");
    r.chat.presses("Start");
    let pushed = Pr::NoSignIn { branch: "gruntas/x".into(), command: "gh pr create --head gruntas/x".into() };
    r.turn_ends("Tidied.", pushed, Stands::Unknown);
    r.chat.replies("thanks");
    r.turn_ends("You're welcome.", Pr::NoChanges, Stands::Unknown);
    assert!(r.chat.phone.last().text.starts_with("✓ Branch ready"), "{:?}", r.chat.phone.last());
}

/// A chat whose action answers a start with its confirm, starts it on its
/// yes, asks where for "fix it", and leaves the rest to the assistant.
fn asking(name: &str) -> (Chat, PathBuf, Arc<AtomicUsize>) {
    let (d, starts) = (dir(name), Arc::new(AtomicUsize::new(0)));
    let begun = starts.clone();
    let chat = Chat::new(&d, Arc::default(), move |r: Request| match r.answer(AskKind::ConfirmStart) {
        Some("yes") => {
            begun.fetch_add(1, Ordering::SeqCst);
            fake::started()
        }
        _ if r.sentence.starts_with("fix the login") => fake::confirm(),
        _ if r.sentence == "fix it" => fake::asked(),
        _ => Decision::Unplaced,
    });
    (chat, d, starts)
}

/// A yes typed next starts it, a no does not, and either closes the
/// question.
#[test]
fn oc11_a_yes_typed_for_a_start_starts_it_and_a_no_does_not() {
    for (word, starts) in [("yes", 1), ("Sure!", 1), ("yep", 1), ("no", 0), ("Nope.", 0)] {
        let (mut c, _, begun) = asking(&format!("word-{starts}-{}", word.len()));
        c.types("fix the login test");
        c.types(word);
        assert_eq!(begun.load(Ordering::SeqCst), starts, "{word}");
        let question = "Start \"Fix the login test\" in gruntas?";
        let want = if starts == 1 { vec![msg(&format!("{question}\n→ Start"), &[]), msg("Started in gruntas · Fix the login test", &["Stop", "Wrong place"])] } else { vec![msg(&format!("{question}\n→ No. Nothing was started"), &[])] };
        assert_eq!(c.phone.all(), want, "{word}");
        assert!(c.assistant_heard().is_empty(), "{word}");
        // Said once more, it is about nothing gruntas asked.
        c.types(word);
        assert_eq!((begun.load(Ordering::SeqCst), c.assistant_heard()), (starts, vec![word.to_string()]));
    }
}

/// A yes answers only the start asked about that is the newest thing said,
/// was said within ten minutes, and is the only question open. Else it goes
/// where any sentence does, and starts nothing.
#[test]
fn oc11_a_yes_that_could_be_about_something_else_starts_nothing() {
    type Before = fn(&mut Chat, &Path);
    let cases: [(&str, Before); 9] = [
        ("late", |c, _| c.now += SignedDuration::from_mins(10)),
        // A decision that needs Face ID, rung since.
        ("rung", |c, d| follow::sent(d, "a-ring", c.now).unwrap()),
        ("answered", |c, _| c.types("why is the sky blue")),
        ("two-starts", |c, _| c.types("fix the login page")),
        ("older-question", |c, _| {
            c.types("fix it");
            c.types("fix the login page");
        }),
        ("another-kind", |c, _| c.types("fix it")),
        // Said, and never seen.
        ("unsent", |c, d| {
            c.phone.down.store(true, Ordering::SeqCst);
            chat_route::waiting(d, None, c.now).unwrap();
            c.pass();
        }),
        // Whether another machine's session asks here too is not known.
        ("unread", |c, _| c.m.unread = true),
        // One does.
        ("elsewhere", |c, _| c.m.held.put(HeldSession { state: SessionState::Waiting, worktree: String::new(), machine: "laptop".into(), ..fake::held_session() })),
    ];
    for (name, before) in cases {
        let (mut c, d, begun) = asking(&format!("not-{name}"));
        c.types("fix the login test");
        before(&mut c, &d);
        c.types("yes");
        assert_eq!(begun.load(Ordering::SeqCst), 0, "{name}: {:?}", c.phone.all());
        assert_eq!(c.assistant_heard().last().map(String::as_str), Some("yes"), "{name}: as any sentence");
    }
    // More than the word, and a yes sent before the question was said.
    let (mut c, _, begun) = asking("not-alone");
    c.types("fix the login test");
    c.types("yes please");
    c.types("fix the login test");
    c.phone.does(noon(), |message| ChatInput::Text { message, text: "yes".into() });
    c.pass();
    assert_eq!(begun.load(Ordering::SeqCst), 0);
    // A reply is no message of its own.
    let (mut c, _, begun) = asking("not-reply");
    c.types("fix the login test");
    c.replies("yes");
    assert_eq!(begun.load(Ordering::SeqCst), 0);
}

/// Within ten minutes, with a session here that asks nothing, and after the
/// first count was pinned: a yes starts it.
#[test]
fn oc11_a_yes_within_ten_minutes_starts_it() {
    let (mut c, _, begun) = asking("in-time");
    c.m.held.put(fake::held_session());
    c.types("fix the login test");
    c.now += SignedDuration::from_mins(9);
    c.types("yes");
    assert_eq!(begun.load(Ordering::SeqCst), 1);
}

/// A yes while anything else on this machine waits for an answer, said in the
/// chat before the start was asked about: it could be about that, so it
/// starts nothing. Once that is answered, it does.
#[test]
fn oc11_a_yes_while_another_question_is_open_starts_nothing() {
    use gruntas_client::direction::HeldQuestion;
    use gruntas_client::protocol::Question;
    use gruntas_client::status::{Field, Provenance, Task, TaskState, TaskStatus};
    use gruntas_harness::sync::{questions, rings};
    let hold = |d: &Path, secret: bool| {
        let question = Question { id: "q".into(), header: String::new(), question: "Merge it?".into(), options: Vec::new(), multi_select: false, secret };
        let held = HeldQuestion { session: SESSION.into(), title: "Fix the login test".into(), request: "req-1".into(), question };
        questions::Hold::new(d.to_path_buf(), Arc::new(FakeHeld::with(vec![fake::held_session()]))).hold_at(held, noon()).unwrap();
    };
    // A session's prompt at its terminal, which rang after five minutes.
    let prompt = |d: &Path, state: TaskState| {
        let mut task = Task { id: "s1".into(), status: TaskStatus { state, message: None, timestamp: noon().to_string() }, history: Vec::new(), metadata: Default::default() };
        let g = &mut task.metadata.gruntas;
        (g.state_source, g.waiting_on) = (Some(Provenance::Harness), Some(Field::harness("Bash(cargo test)".into())));
        for at in [noon(), noon() + SignedDuration::from_mins(6)] {
            rings::observe(d, std::slice::from_ref(&task), None, &gruntas_client::e2e::DeviceId([1; 16]), false, at).unwrap();
        }
    };
    for name in ["question", "secret", "prompt"] {
        let (mut c, d, begun) = asking(&format!("open-{name}"));
        match name {
            "prompt" => prompt(&d, TaskState::InputRequired),
            _ => hold(&d, name == "secret"),
        }
        c.types("fix the login test");
        c.types("yes");
        assert_eq!((begun.load(Ordering::SeqCst), c.assistant_heard()), (0, vec!["yes".to_string()]), "{name}: as any sentence");
        // Its button still does: that says which it is about.
        let line = c.phone.shown.lock().unwrap()[0].clone();
        assert_eq!(line.buttons[0].0, "Start", "{name}");

        let (mut c, d, begun) = asking(&format!("closed-{name}"));
        match name {
            "prompt" => {
                prompt(&d, TaskState::InputRequired);
                prompt(&d, TaskState::Working);
            }
            _ => {
                hold(&d, name == "secret");
                questions::withdraw(&d, SESSION, noon()).unwrap();
            }
        }
        c.types("fix the login test");
        c.types("yes");
        assert_eq!(begun.load(Ordering::SeqCst), 1, "{name}: nothing else is open");
    }
}

/// A session on another machine that asks in the middle of its turn, after
/// the start was asked about: it runs on in its own machine's record, and is
/// announced as waiting, so a yes could be about its question and starts
/// nothing. Once that is answered it runs again, and a yes starts the work.
#[test]
fn oc11_a_yes_while_another_machines_session_asks_starts_nothing() {
    use gruntas_client::direction::HeldQuestion;
    use gruntas_client::presence::Announcement;
    use gruntas_client::protocol::Question;
    use gruntas_harness::sync::direction::{announced_held, held_announced, held_to_announce, open_here, standing};
    use gruntas_harness::sync::questions;
    const BEFORE: &str = "0190f3c2-0000-7000-8000-00000000acce";
    // What it asks, and the id it asks under: its own, or the one its start
    // was accepted as.
    let cases = [("question", false, SESSION), ("secret", true, SESSION), ("accepted", false, BEFORE)];
    for ((name, secret, under), answered) in cases.into_iter().flat_map(|c| [(c, false), (c, true)]) {
        let laptop = dir(&format!("laptop-{name}-{answered}"));
        let theirs = Arc::new(FakeHeld::with(vec![HeldSession { machine: "laptop".into(), accepted_as: Some(BEFORE.into()), ..fake::held_session() }]));
        let announces = |c: &Chat| {
            let a = Announcement { name: "laptop".into(), held: held_to_announce(&standing(&*theirs, Some(&laptop))), ..Default::default() };
            held_announced(&a).into_iter().for_each(|h| c.m.held.put(h));
        };
        let (mut c, _, begun) = asking(&format!("studio-{name}-{answered}"));
        announces(&c);
        c.types("fix the login test");
        let question = Question { id: "q".into(), header: String::new(), question: "Merge it?".into(), options: Vec::new(), multi_select: false, secret };
        let held = HeldQuestion { session: under.into(), title: "Fix the login test".into(), request: "req-1".into(), question };
        questions::Hold::new(laptop.clone(), theirs.clone()).hold_at(held, c.now).unwrap();
        assert_eq!(theirs.get(SESSION).unwrap().state, SessionState::Running, "its own record runs on");
        announces(&c);
        if answered {
            questions::withdraw(&laptop, under, c.now).unwrap();
            announces(&c);
        }
        c.types("yes");
        let want = if answered { (1, vec![]) } else { (0, vec!["yes".to_string()]) };
        assert_eq!((begun.load(Ordering::SeqCst), c.assistant_heard()), want, "{name}, answered: {answered}");
    }
    // As the daemon announces its own store; and questions that can't be read
    // may be any running session's.
    let laptop = dir("laptop-daemon");
    let theirs = open_here(&laptop);
    theirs.put(fake::held_session());
    let announced = || announced_held().into_iter().map(|h| h.state).collect::<Vec<_>>();
    assert_eq!(announced(), [SessionState::Running]);
    let question = Question { id: "q".into(), header: String::new(), question: "Merge it?".into(), options: Vec::new(), multi_select: false, secret: false };
    let held = HeldQuestion { session: SESSION.into(), title: "Fix the login test".into(), request: "req-1".into(), question };
    questions::Hold::new(laptop.clone(), theirs).hold_at(held, noon()).unwrap();
    assert_eq!(announced(), [SessionState::Waiting]);
    questions::withdraw(&laptop, SESSION, noon()).unwrap();
    assert_eq!(announced(), [SessionState::Running]);
    std::fs::write(laptop.join(questions::FILE), "{nope").unwrap();
    assert_eq!(announced(), [SessionState::Waiting]);
}

/// Work another machine runs: that machine says its end, and the line that
/// started it here, and one that messaged it, keep their words and lose
/// their buttons once it announces the end, on a machine that only routes
/// chats too. Nothing more is said here.
#[test]
fn oc11_work_that_ended_on_another_machine_leaves_no_button_here() {
    const HARNESS_ID: &str = "0190f3c2-0000-7000-8000-00000000d1ff";
    for (designated, session, accepted_as) in [(true, SESSION, None), (false, HARNESS_ID, Some(SESSION.to_string()))] {
        let mut c = Chat::new(&dir(&format!("away-{designated}")), Arc::default(), |r: Request| if r.sentence.starts_with("also") { fake::sent() } else { fake::started() });
        c.m.designated = designated;
        let there = |state: SessionState, ended: Option<Timestamp>| HeldSession { session: session.into(), accepted_as: accepted_as.clone(), machine: "laptop".into(), worktree: String::new(), branch: String::new(), origin: None, state, ended_ms: ended.map(Timestamp::as_millisecond), ..fake::held_session() };
        let (started, sent) = ("Started in gruntas · Fix the login test", "Sent to \"Fix the login test\"");

        c.types("fix the login test");
        // Its machine has not said it holds it, or is away; then it runs.
        c.pass();
        c.m.held.put(there(SessionState::Running, None));
        c.pass();
        assert_eq!(c.phone.all(), [msg(started, &["Stop", "Wrong place"])]);

        let ended = c.now;
        c.m.held.put(there(SessionState::Idle, Some(ended)));
        c.pass();
        c.pass();
        assert_eq!(c.phone.all(), [msg(started, &[])]);
        assert_eq!(c.phone.edits.load(Ordering::SeqCst), 1, "closed once");

        // A message to it: the turn that ended before it is not its own.
        c.types("also the signup test");
        c.pass();
        assert_eq!(c.phone.all(), [msg(started, &[]), msg(sent, &["Not that one"])]);
        c.m.held.put(there(SessionState::Failed, Some(c.now + SignedDuration::from_secs(5))));
        c.pass();
        assert_eq!(c.phone.all(), [msg(started, &[]), msg(sent, &[])]);
    }
}

/// A start pressed and said yes to at once, on the daemon's two desks,
/// starts once.
#[test]
fn oc11_a_press_and_a_yes_at_once_start_once() {
    let (mut c, d, _) = asking("at-once");
    c.types("fix the login test");
    c.now += SignedDuration::from_secs(10);
    let line = c.phone.last();
    let press = ChatUpdate { id: "00000000-0000-4000-8000-0000000000aa".into(), at: c.now.to_string(), input: ChatInput::Button { to: 1, reference: "dir:start".into(), item: line.item.unwrap() } };
    let (reached, go, begun) = (AtomicBool::new(false), AtomicBool::new(false), AtomicUsize::new(0));
    let until = |b: &AtomicBool| {
        let since = Instant::now();
        while !b.load(Ordering::SeqCst) {
            assert!(since.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let direct = |_: Request| {
        begun.fetch_add(1, Ordering::SeqCst);
        reached.store(true, Ordering::SeqCst);
        until(&go);
        fake::started()
    };
    std::thread::scope(|s| {
        s.spawn(|| assert!(chat_route::press(&d, &press, &direct, true, c.now)));
        until(&reached);
        assert!(matches!(chat_route::word(&d, "yes", c.now, &direct, c.now), Some(Ok(()))), "the same answer, being carried out");
        assert!(chat_route::press(&d, &press, &direct, true, c.now));
        go.store(true, Ordering::SeqCst);
    });
    assert_eq!(begun.load(Ordering::SeqCst), 1);
    c.pass();
    assert_eq!(c.phone.count(), 2, "{:?}", c.phone.all());
}

/// A stop that was refused says why, and the line keeps its Stop: the work
/// still runs. It is never the sentence sent again.
#[test]
fn oc11_a_refused_stop_keeps_its_button() {
    let d = dir("refused-stop");
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    let mut c = Chat::new(&d, Arc::default(), move |r: Request| {
        log.lock().unwrap().push(r.sentence.clone());
        if r.sentence.is_empty() { fake::refused(gruntas_client::direction::failure::Failure::AssistantAsleep) } else { fake::started() }
    });
    c.types("fix the login test");
    let line = c.phone.last();
    for n in 2..4 {
        c.phone.does(c.now, |_| ChatInput::Button { to: 1, reference: "dir:stop".into(), item: line.item.clone().unwrap() });
        c.pass();
        let all = c.phone.all();
        assert_eq!((all.len(), &all[0]), (n, &msg("Started in gruntas · Fix the login test", &["Stop", "Wrong place"])));
        assert!(all[n - 1].1.is_empty(), "{all:?}");
    }
    assert_eq!(*asked.lock().unwrap(), ["fix the login test", "", ""]);
}

/// Stop everything, asked first: its No closes the question and says nothing
/// more; its Yes says what was stopped there, with nothing left to press.
#[test]
fn oc11_a_no_to_stop_everything_is_not_answered_back() {
    use gruntas_client::direction::action::{confirm_stop_all, declined};
    for (label, shows) in [("No", "Stop 2 sessions gruntas started?\n→ No"), ("Yes", "Stopped 1 session\n+ 2 of yours left running")] {
        let mut c = Chat::new(&dir(&format!("stop-all-{label}")), Arc::default(), |r: Request| match r.answer(AskKind::ConfirmStopAll) {
            None => Decision::Asked(confirm_stop_all(2)),
            Some("yes") => fake::stopped_all(),
            Some(_) => Decision::Refused(declined()),
        });
        c.types("stop everything");
        c.presses(label);
        assert_eq!(c.phone.all(), [msg(shows, &[])]);
    }
}

/// A question with no choices is answered in words, by a reply, and shows
/// them; what comes next is a message of its own.
#[test]
fn oc11_a_typed_answer_is_shown_on_its_question() {
    let mut c = Chat::new(&dir("typed-answer"), Arc::default(), |r: Request| if r.answers.is_empty() { Decision::Asked(Asked { kind: AskKind::Project, question: "Where?".into(), choices: Vec::new() }) } else { fake::confirm() });
    c.types("fix it");
    c.replies("in **gruntas** please");
    assert_eq!(c.phone.all(), [msg("Where?\nReply to this message with your answer\n→ in gruntas please", &[]), msg("Start \"Fix the login test\" in gruntas?", &["Start", "Somewhere else"])]);
}
