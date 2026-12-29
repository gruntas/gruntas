use super::*;
use crate::sync::placement::Candidate;
use crate::sync::start::fakes::FakeEngine;
use crate::sync::start_place::DaemonPlace;
use gruntas_client::direction::fake::{self, FakeAction, FakeHeld, OTHER, SESSION};
use gruntas_client::direction::hooks::{End, Profile, StartedBy};
use gruntas_client::direction::policy::{Counted, OptIn, Policy};
use gruntas_client::direction::{Decision, Entrance, Intent, Origin};
use gruntas_client::host_command::HostCommand;
use gruntas_client::presence::{AnnouncedRepository, Announcement, Capacity, Slots};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

const SENDER: &str = "laptop-device";

/// Dark: with no action installed, `direct` is answered as an older
/// host answers it.
#[test]
fn d1_with_no_action_the_entry_answers_as_an_older_host() {
    let a = answer(None, Request::new("fix the login test", Entrance::Terminal), SENDER);
    assert!(a.needs_updating(), "{a:?}");
}

/// The entry answers with the installed action's decision.
#[test]
fn d1_the_entry_answers_with_the_actions_decision() {
    let action = FakeAction::every_kind();
    for (sentence, want) in [("fix it", fake::started()), ("carry on sent", fake::sent()), ("which asked", fake::asked())] {
        assert_eq!(answer(Some(&action), Request::new(sentence, Entrance::Mcp), SENDER), HostAnswer::Directed(Box::new(want)));
    }
}

/// Waiting stays with the entrance's own daemon: the action never
/// waits on a request from another machine.
#[test]
fn d1_a_request_from_another_machine_does_not_wait() {
    let action = FakeAction::every_kind();
    let mut r = Request::new("fix it", Entrance::Terminal);
    r.wait = true;
    answer(Some(&action), r, SENDER);
    assert!(!action.asked.lock().unwrap()[0].wait);
}

/// An entrance a newer machine added reaches the action as a chat: it
/// never sees `Unknown`.
#[test]
fn d13_the_action_never_sees_an_unknown_entrance() {
    let action = FakeAction::every_kind();
    for e in [Entrance::Unknown, Entrance::Chat, Entrance::Assistant, Entrance::Terminal, Entrance::Mcp] {
        answer(Some(&action), Request::new("fix it", e), SENDER);
    }
    let seen: Vec<Entrance> = action.asked.lock().unwrap().iter().map(|r| r.entrance).collect();
    assert_eq!(seen, [Entrance::Chat, Entrance::Chat, Entrance::Assistant, Entrance::Terminal, Entrance::Mcp]);
    assert!(action.asked.lock().unwrap().iter().all(|r| r.remote), "every one is another machine's");
}

/// No sender can say a request is this machine's own: `remote` is not
/// on the wire, and the entry marks every request it answers.
#[test]
fn d13_a_sender_cannot_claim_a_request_is_local() {
    let claimed: Request = serde_json::from_value(serde_json::json!({"sentence": "fix it", "entrance": "mcp", "remote": false, "fromHere": true})).unwrap();
    assert!(!claimed.remote, "read from the wire, not yet marked");
    let named: Request = serde_json::from_value(serde_json::json!({"sentence": "fix it", "entrance": "mcp", "sentFrom": "someone-else"})).unwrap();
    assert_eq!(named.sent_from, None, "no sender names its own signer");
    assert!(serde_json::to_value(&Request { remote: true, ..Request::new("x", Entrance::Mcp) }).unwrap().get("remote").is_none(), "never sent");
    let action = FakeAction::every_kind();
    answer(Some(&action), claimed, SENDER);
    assert!(action.asked.lock().unwrap()[0].remote);
    assert_eq!(action.asked.lock().unwrap()[0].sent_from.as_deref(), Some(SENDER), "the signer, not a claim");
}

/// The hooks' "As a session ends": a turn done, a stop and a failure are
/// each told once, as written; nothing else is.
#[test]
fn a_session_ends_when_its_record_says_so() {
    use gruntas_client::direction::SessionState::*;
    assert_eq!(ended_by(Some(Running), Idle), Some(End::Done));
    assert_eq!(ended_by(Some(Waiting), Idle), Some(End::Done));
    assert_eq!(ended_by(Some(Idle), Ended), Some(End::Stopped));
    assert_eq!(ended_by(Some(Queued), Ended), Some(End::Stopped));
    assert_eq!(ended_by(Some(Running), Failed), Some(End::Failed));
    for (b, a) in [(Ended, Ended), (Idle, Running), (Running, Running), (Queued, Running), (Idle, Idle)] {
        assert_eq!(ended_by(Some(b), a), None, "{b:?} to {a:?}");
    }
    assert_eq!(ended_by(None, Running), None, "a start is no end");
    let told = Arc::new(Mutex::new(Vec::new()));
    let t = told.clone();
    let store = Ending { store: Arc::new(FakeHeld::default()), on_end: Arc::new(move |e: SessionEnded, _| t.lock().unwrap().push(e.end)) };
    let h = fake::held_session();
    store.put(h.clone());
    store.put(HeldSession { state: Idle, ..h.clone() });
    store.put(HeldSession { state: Idle, ..h.clone() });
    store.put(HeldSession { state: Ended, ..h });
    assert_eq!(*told.lock().unwrap(), [End::Done, End::Stopped]);
}

/// OC11: a turn's end carries what its agent said last and what the session
/// was started on; the next one never says it again; and what goes on to the
/// PR and the chat is without what is private.
#[test]
fn oc11_an_end_carries_what_the_agent_said_and_what_was_asked() {
    use gruntas_client::direction::hooks::Work;
    use gruntas_client::direction::SessionState::*;
    let told = Arc::new(Mutex::new(Vec::new()));
    let t = told.clone();
    let here = Arc::new(FakeHeld::default());
    let store = Ending { store: here.clone(), on_end: Arc::new(move |e: SessionEnded, _| t.lock().unwrap().push((e.end, e.said, e.asked))) };
    let h = HeldSession { session: "oc11-said".into(), ..fake::held_session() };
    store.hold("", h.clone(), Work { asked: Some("fix it".into()), next: Some("x".into()), ..Work::default() });
    let turn = |said: &str| {
        store.put(h.clone());
        said_last(&h.session, said);
        store.change(&h.session, &mut |_, w| w.clear());
        store.put(HeldSession { state: Idle, ..h.clone() });
    };
    said_last(&h.session, "an earlier turn's");
    turn(&format!("{}the end", "x".repeat(MAX_ANSWER)));
    turn("");
    let told = told.lock().unwrap();
    let asked = Some("fix it".to_string());
    assert!(matches!(&told[0], (End::Done, Some(s), a) if *a == asked && s.ends_with("the end") && s.chars().count() == MAX_ANSWER), "{told:?}");
    assert_eq!(told[1], (End::Done, None, asked));

    let (send, got) = std::sync::mpsc::channel();
    struct Heard(Mutex<std::sync::mpsc::Sender<Option<String>>>);
    impl Outcomes for Heard {
        fn report(&self, o: &gruntas_client::direction::Outcome) {
            self.0.lock().unwrap().send(o.ended.said.clone()).unwrap();
        }
    }
    let hook = end_hook(Arc::new(fake::FakePrOpener::opened()), Arc::new(Heard(Mutex::new(send))), |_| true, Arc::new(|| vec!["laptop".into()]));
    let ended = SessionEnded { session: h.session.clone(), branch: h.branch.clone(), changed: false, end: End::Done, reason: None, id: None, said: Some(format!("Ran {}/x.sh on laptop", h.worktree)), asked: None };
    hook(ended, h);
    assert_eq!(got.recv().unwrap().as_deref(), Some("Ran x.sh on […]"));
}

/// When a turn ended is written with its end, kept while it stays idle, and
/// gone once it runs again: a chat's focus lasts 15 minutes past it (D5).
#[test]
fn a_sessions_end_is_written_with_its_time() {
    use gruntas_client::direction::SessionState::*;
    let store = Ending { store: Arc::new(FakeHeld::default()), on_end: Arc::new(|_, _| {}) };
    let h = fake::held_session();
    let ended = || store.get(&h.session).unwrap().ended_ms;
    let from = jiff::Timestamp::now().as_millisecond();
    store.put(h.clone());
    assert_eq!(ended(), None);
    store.put(HeldSession { state: Idle, ..h.clone() });
    let at = ended().expect("its turn ended");
    assert!(at >= from);
    store.put(HeldSession { state: Idle, title: "Renamed".into(), ..h.clone() });
    assert_eq!(ended(), Some(at), "a later write is no later end");
    store.put(HeldSession { ended_ms: Some(at), ..h.clone() });
    assert_eq!(ended(), None, "running again");
}

// ---- U11's local path (moved from gruntas-core's direction_pending.rs) ----

/// A machine named `name`, with a trusted clone of `cloud` and `shop` and
/// `room` free agent slots, holding `sessions`.
fn machine(name: &str, here: bool, room: u32, sessions: Vec<String>) -> Candidate {
    let capacity = Capacity { cores: 8, load_1m: 0.0, free_memory: 16 << 30, memory_pressure: None, build_slots: Slots { in_use: 0, total: 4 }, agent_slots: Slots { in_use: 8 - room, total: 8 } };
    let repositories = ["cloud", "shop"].iter().map(|p| AnnouncedRepository { directory: format!("/home/ann/{name}/{p}"), origin: format!("github.com/acme/{p}") }).collect();
    let announcement = Announcement { device: format!("{name}-id"), name: name.into(), os: "linux".into(), version: "dev".into(), capacity: Some(capacity), repositories, accepting: true, sessions, ..Default::default() };
    Candidate { announcement, online: true, here, placed_recently: 0, teammate: None, chain_name: None }
}

/// The checkout session the other machine (`laptop`) holds.
const CHECKOUT: &str = "0190f3c2-0000-7000-8000-00000000d1ff";

fn held(session: &str, title: &str, project: &str, started_by: StartedBy, profile: Profile) -> HeldSession {
    HeldSession { session: session.into(), title: title.into(), project: project.into(), started_by, profile, ..fake::held_session() }
}

fn with(sentence: &str, entrance: Entrance, f: impl FnOnce(&mut Request)) -> Request {
    let mut r = Request::new(sentence, entrance);
    f(&mut r);
    r
}

/// This daemon's own entrance handing `request` to the action, over this
/// machine's held sessions, with `room` free slots here. One other machine
/// (`laptop`) is online, with a trusted clone of every project and room,
/// and holds a running session titled "Checkout totals are off" in `shop`:
/// so a `direct` could leave. The dial is Go ahead. Answers the decision,
/// and how many `direct` commands left for other machines.
fn local_direct(here: FakeHeld, room: usize, request: Request) -> (Decision, usize) {
    let here: Arc<dyn HeldSessions> = Arc::new(here);
    let sent = Arc::new(AtomicUsize::new(0));
    let s = sent.clone();
    // The laptop names its session by title in its sealed announcement
    // (D5): this daemon routes and names it from there, as it does live.
    let laptop = {
        let checkout = HeldSession { machine: "laptop".into(), ..held(CHECKOUT, "Checkout totals are off", "shop", StartedBy::Terminal, Profile::Safe) };
        let mut m = machine("laptop", false, 8, vec![CHECKOUT.into()]);
        m.announcement.held = held_to_announce(&[checkout]);
        m
    };
    let seen = laptop.announcement.clone();
    let others: Box<dyn Fn() -> Vec<HeldSession> + Send + Sync> = Box::new(move || held_announced(&seen));
    let machines = move || vec![machine("studio", true, room as u32, Vec::new()), laptop.clone()];
    let send = move |_: &Announcement, c: &HostCommand, _| {
        assert!(matches!(c, HostCommand::Direct(_)), "{c:?}");
        s.fetch_add(1, Ordering::SeqCst);
        Ok(Some(HostAnswer::Directed(Box::new(fake::started()))))
    };
    let h = here.clone();
    let policy = Arc::new(Policy { held: Box::new(move |s| h.get(s)), opted_in: Box::new(|_| OptIn::Yes), sandboxed: true, starts: Box::new(Counted::default()) });
    let (action, _path) = build(Parts {
        here,
        others,
        projects: Box::new(|| vec![Project::named("cloud"), Project::named("shop")]),
        policy,
        hold: Arc::new(fake::FakeHold::default()),
        engine: Arc::new(FakeEngine::new(room)),
        place: Arc::new(DaemonPlace::new(Box::new(machines), Box::new(send))),
        ask_first: Box::new(|| false),
        on_end: Arc::new(|_, _| {}),
    });
    let d = action.direct(request);
    (d, sent.load(Ordering::SeqCst))
}

/// OC04, D5 rule 3: a chat's follow-up that comes as the daemon starts goes
/// to the session a restart cut short there, not taken up again yet: it
/// waits for that turn, and no second session is started.
#[test]
fn oc04_a_follow_up_during_a_restart_reaches_the_session_cut_short() {
    use gruntas_client::direction::hooks::{Cut, Work};
    let hero = HeldSession { state: SessionState::Idle, entrance: Entrance::Chat, ..held(SESSION, "Calm the hero", "cloud", StartedBy::Chat, Profile::Chat) };
    let follow = || with("make the hero darker in cloud", Entrance::Chat, |q| q.origin = Some(Origin::Chat { chat: "telegram".into(), message: 7 }));
    let cut = FakeHeld::with(vec![hero.clone()]);
    cut.work.lock().unwrap().insert(SESSION.into(), Work { cut: Some(Cut::Restart), ..Work::default() });
    let (d, _) = local_direct(cut, 1, follow());
    assert!(matches!(&d, Decision::Sent(s) if s.session == SESSION), "{d:?}");
    let (d, _) = local_direct(FakeHeld::with(vec![hero]), 1, follow());
    assert!(matches!(d, Decision::Started(_)), "idle with nothing to go on with, as before: {d:?}");
}

#[test]
fn u11_the_daemon_holding_a_chat_started_session_refuses_its_start_before_any_direct_leaves() {
    // Layer 1 (D13): the request from inside the chat-started session
    // reaches the daemon holding it first, which refuses it and sends
    // nothing on, whatever entrance it came through.
    let chat = || FakeHeld::with(vec![held(SESSION, "Fix the login test", "gruntas", StartedBy::Chat, Profile::Chat)]);
    // Held to a chat's limits though started by an agent: chat-started too.
    let capped = || FakeHeld::with(vec![held(SESSION, "Clean up", "gruntas", StartedBy::Agent, Profile::Chat)]);
    // Started at a terminal, but in a chat turn: chat-started for now.
    let in_chat_turn = || FakeHeld::with(vec![HeldSession { chat_turn: true, ..held(SESSION, "Ship it", "gruntas", StartedBy::Terminal, Profile::Safe) }]);
    for store in [chat as fn() -> FakeHeld, capped, in_chat_turn] {
        for entrance in [Entrance::Mcp, Entrance::Terminal] {
            let r = with("start a cleanup in cloud", entrance, |q| q.origin = Some(Origin::Session { session: SESSION.into() }));
            let (d, sent) = local_direct(store(), 1, r);
            assert!(matches!(d, Decision::Refused(_)), "{entrance:?}: {d:?}");
            assert_eq!(sent, 0, "{entrance:?}: no direct left this machine");
        }
    }
}

#[test]
fn u11_a_daemon_never_forwards_an_origin_session_it_does_not_hold() {
    // An origin session this machine does not hold (stopped and removed,
    // stale or made up) is never placed elsewhere, even with no room here:
    // it runs here under this machine's policy (a chat's limits), queued,
    // or is refused. No direct leaves, so no other machine reads it as an
    // agent's start.
    for entrance in [Entrance::Mcp, Entrance::Terminal] {
        let r = with("start a cleanup in cloud", entrance, |q| q.origin = Some(Origin::Session { session: OTHER.into() }));
        let (d, sent) = local_direct(FakeHeld::default(), 0, r);
        assert_eq!(sent, 0, "{entrance:?}: no direct left this machine: {d:?}");
        assert!(matches!(&d, Decision::Refused(_)) || matches!(&d, Decision::Started(s) if s.state == gruntas_client::direction::SessionState::Queued), "{entrance:?}: here or not at all: {d:?}");
        // Nor a message to a session on the other machine.
        let m = with("use cents", entrance, |q| {
            q.origin = Some(Origin::Session { session: OTHER.into() });
            q.intent = Some(Intent::Message { to: "the checkout one".into() });
        });
        let (d, sent) = local_direct(FakeHeld::default(), 0, m);
        assert_eq!(sent, 0, "{entrance:?}: no message left this machine: {d:?}");
        assert!(matches!(d, Decision::Refused(_)), "{entrance:?}: {d:?}");
    }
    // The control: an origin held here, started at a terminal, is placed
    // on the machine with room.
    let terminal_started = || FakeHeld::with(vec![held(OTHER, "Ship it", "gruntas", StartedBy::Terminal, Profile::Safe)]);
    let r = with("start a cleanup in cloud", Entrance::Mcp, |q| q.origin = Some(Origin::Session { session: OTHER.into() }));
    let (d, sent) = local_direct(terminal_started(), 0, r);
    assert_eq!(sent, 1, "a held, terminal-started origin leaves: {d:?}");
    let m = with("use cents", Entrance::Mcp, |q| {
        q.origin = Some(Origin::Session { session: OTHER.into() });
        q.intent = Some(Intent::Message { to: "the checkout one".into() });
    });
    let (d, sent) = local_direct(terminal_started(), 0, m);
    assert_eq!(sent, 1, "and its message to the other machine's session leaves: {d:?}");
}

/// D11: a stop sent over an hour before it arrives does nothing: the
/// action is never asked. A start, a stop within the hour, or one that
/// says no send time, is.
#[test]
fn d11_an_expired_stop_on_an_asleep_machine_does_nothing() {
    use gruntas_client::direction::{Not, Undo};
    let now = 1_790_000_000_000_i64;
    let hour = STOP_EXPIRES.as_millis() as i64;
    let action = FakeAction::every_kind();
    let sent = |r: Request, at: i64| Request { sent_at_ms: Some(at), ..r };
    let with = |intent| Request { intent: Some(intent), ..Request::new("", Entrance::Terminal) };
    for r in [with(Intent::Stop), with(Intent::StopAll), Request { not: Some(Not { session: SESSION.into(), undo: Undo::Start }), ..Request::new("fix it", Entrance::Chat) }] {
        let a = answer_at(Some(&action), sent(r.clone(), now - hour - 1), SENDER, now);
        assert!(matches!(&a, HostAnswer::Refused { code, .. } if code == "stop_expired"), "{a:?}");
        assert!(!expired(&sent(r.clone(), now - hour), now), "within the hour it stops");
        assert!(!expired(&r, now), "no send time: the registry's hold alone");
    }
    assert!(action.asked.lock().unwrap().is_empty(), "nothing was done");
    assert!(!expired(&sent(with(Intent::New), now - 2 * hour), now), "only a stop expires");
    answer_at(Some(&action), sent(with(Intent::Stop), now - 5_000), SENDER, now);
    assert_eq!(action.asked.lock().unwrap().len(), 1);
}

/// D17: the chat's pinned count is counted from the person's held
/// sessions on every machine: this machine's store, and every other
/// machine's as its sealed announcement names them (`Everywhere`, which
/// the daemon installs as `held`).
#[test]
fn u11_the_pin_counts_the_held_sessions_on_every_machine() {
    use gruntas_client::direction::telegram::Counts;
    use gruntas_client::direction::SessionState;
    let here: Arc<dyn HeldSessions> = Arc::new(FakeHeld::with(vec![HeldSession { state: SessionState::Running, ..fake::held_session() }]));
    let theirs = [HeldSession { session: CHECKOUT.into(), title: "Checkout totals are off".into(), state: SessionState::Waiting, ..fake::held_session() }, HeldSession { session: OTHER.into(), state: SessionState::Idle, ..fake::held_session() }];
    let laptop = Announcement { name: "laptop".into(), held: held_to_announce(&theirs), ..Default::default() };
    let everywhere = Everywhere { here, others: Box::new(move || held_announced(&laptop)) };
    let all = everywhere.list();
    assert_eq!(all.len(), 3);
    assert_eq!(Counts::of(&all).pin(), "1 need you · 1 ready · 1 running");
    let named = everywhere.get(CHECKOUT).unwrap();
    assert_eq!((named.title.as_str(), named.machine.as_str()), ("Checkout totals are off", "laptop"), "named and placed by the other machine's announcement");
}

/// D5 across machines: an announcement carries each held session's title,
/// project and state for the person's devices, never an ended one, and
/// never in the copy sealed for teammates.
#[test]
fn u11_held_sessions_are_announced_to_the_persons_devices_only() {
    use gruntas_client::direction::SessionState;
    use gruntas_client::presence::Teammates;
    let held = [fake::held_session(), HeldSession { session: OTHER.into(), state: SessionState::Ended, ..fake::held_session() }];
    let mut a = Announcement { device: "00".repeat(16), name: "studio".into(), os: "linux".into(), version: "dev".into(), held: held_to_announce(&held), ..Default::default() };
    assert_eq!(a.held.len(), 1, "an ended session is not named");
    assert_eq!((a.held[0].title.as_str(), a.held[0].project.as_str()), ("Fix the login test", "gruntas"));
    a.check().unwrap();
    let back: Announcement = serde_json::from_slice(&serde_json::to_vec(&a).unwrap()).unwrap();
    assert_eq!(back.held, a.held, "it round-trips");
    // What a chat's follow-up is routed by crosses too; a host older than it
    // leaves the entrance unknown, which routing asks about.
    let done = HeldSession { ended_ms: Some(7), accepted_as: Some(OTHER.into()), ..fake::held_session() };
    let mut older = Announcement { held: held_to_announce(&[done]), ..Default::default() };
    let there = held_announced(&older).remove(0);
    assert_eq!((there.entrance, there.ended_ms, there.accepted_as.as_deref()), (Entrance::Chat, Some(7), Some(OTHER)));
    older.held[0].entrance = None;
    assert_eq!(held_announced(&older)[0].entrance, Entrance::Unknown);
    a.teammates = Some(Teammates::default());
    assert!(a.for_teammates(0).unwrap().held.is_empty(), "a title is content: never a teammate's");
}

/// A session running for hours is announced ahead of newer idle ones: it is
/// neither past the cap nor the first cut from a record too long, or a
/// follow-up on another machine would start a second one (D5).
#[test]
fn a_long_running_session_is_the_last_left_out_of_an_announcement() {
    use gruntas_client::presence::{MAX_HELD, MAX_HELD_TEXT, MAX_JSON};
    use SessionState::*;
    let at = |n: usize, state: SessionState| HeldSession { session: format!("0190f3c2-0000-7000-8000-{n:012}"), title: "t".repeat(MAX_HELD_TEXT), project: "p".repeat(MAX_HELD_TEXT), state, started_ms: n as i64, ..fake::held_session() };
    let going = [Queued, Cloning, Running, Waiting];
    let mut held: Vec<HeldSession> = going.iter().enumerate().map(|(n, s)| at(n, *s)).collect();
    held.extend((10..10 + 2 * MAX_HELD).map(|n| at(n, if n % 2 == 0 { Idle } else { Failed })));
    let mut a = Announcement { device: "00".repeat(16), name: "studio".into(), os: "linux".into(), version: "dev".into(), held: held_to_announce(&held), ..Default::default() };
    assert_eq!(a.held.len(), MAX_HELD);
    let first = |a: &Announcement| a.held.iter().take(4).map(|h| h.state).collect::<Vec<_>>();
    assert_eq!(first(&a), [Waiting, Running, Cloning, Queued], "newest first");
    assert_eq!(a.held[4].started_ms, 9 + 2 * MAX_HELD as i64, "then the rest, newest first");
    crate::sync::announce::fit(&mut a);
    assert!(serde_json::to_vec(&a).unwrap().len() <= MAX_JSON);
    assert!((4..MAX_HELD).contains(&a.held.len()), "cut to fit: {}", a.held.len());
    assert_eq!(first(&a), [Waiting, Running, Cloning, Queued]);
}

/// A held session as a machine older than the entrance announces it, byte
/// for byte, still reads: what started it is unknown.
#[test]
fn an_older_machines_held_session_still_reads() {
    let json = r#"{"session":"0190f3c2-0000-7000-8000-000000000001","title":"Fix it","project":"cloud","state":"running","startedMs":7}"#;
    let a = Announcement { held: vec![serde_json::from_str(json).unwrap()], ..Default::default() };
    let there = held_announced(&a).remove(0);
    assert_eq!((there.entrance, there.ended_ms, there.accepted_as, there.started_ms), (Entrance::Unknown, None, None, 7));
}

/// Review round 1 (security m7): a request that waits on its turn, sent to
/// a daemon older than the frame (it answers nothing), is found out within
/// the entrance's own wait, never the turn's hours; a daemon that knows
/// the frame answers its quick call at once, and the turn's wait holds
/// from then on.
#[test]
fn u11_waiting_on_an_older_daemon_is_found_out_without_waiting_for_the_turn() {
    use crate::protocol::ServerFrame;
    use gruntas_client::direction::{LocalCall, LocalReply};
    use std::io::{BufRead, Write};
    use std::time::{Duration, Instant};
    let dir = std::path::PathBuf::from(format!("/tmp/gruntas-u11-wait-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let serve = |name: &str, answers: bool| {
        let socket = dir.join(name);
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let mut w = s.try_clone().unwrap();
            for line in std::io::BufReader::new(s).lines() {
                let Ok(line) = line else { return };
                let Ok(crate::protocol::ClientFrame::Direction { id, .. }) = serde_json::from_str(&line) else { continue };
                if !answers {
                    continue;
                }
                if id == 1 {
                    // The turn's answer, later than the entrance's own wait.
                    std::thread::sleep(Duration::from_millis(600));
                }
                let reply = if id == 0 { LocalReply::Held { held: Vec::new() } } else { LocalReply::Decided { decision: Box::new(Decision::Unplaced) } };
                let frame = ServerFrame::Direction { id, error: None, reply: Some(Box::new(reply)) };
                let _ = writeln!(w, "{}", serde_json::to_string(&frame).unwrap());
            }
        });
        dir.join(name)
    };
    let direct = || LocalCall::Direct { request: Box::new(Request::new("fix it", Entrance::Terminal)) };
    let old = serve("old.sock", false);
    let at = Instant::now();
    let e = call_local_within(&old, "/", "test", direct(), Some(Duration::from_secs(6 * 3600)), Duration::from_millis(300)).unwrap_err();
    assert_eq!(e.0, "needs_updating", "{e:?}");
    assert!(at.elapsed() < Duration::from_secs(5), "found out in {:?}", at.elapsed());
    let new = serve("new.sock", true);
    let r = call_local_within(&new, "/", "test", direct(), Some(Duration::from_secs(60)), Duration::from_millis(300)).unwrap();
    assert!(matches!(r, LocalReply::Decided { .. }), "{r:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// OC03: what the chat says of a session's files is told from the commit
/// its worktree was made at: pushed work with no PR is changed, an
/// untouched worktree with no remote is not, and what can't be read is not
/// known, never "no".
#[test]
fn oc03_files_changed_is_told_from_the_commit_the_worktree_was_made_at() {
    let root = std::env::temp_dir().join(format!("gruntas-oc03-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (repo, hex) = (root.join("0123456789abcdef"), "0a1b2c3d");
    let dir = repo.join(hex);
    std::fs::create_dir_all(&dir).unwrap();
    let git = |args: &[&str]| {
        let o = gruntas_api::git::command(&dir).unwrap().args(["-c", "user.name=t", "-c", "user.email=t@localhost"]).args(args).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    let held = HeldSession { worktree: dir.display().to_string(), ..fake::held_session() };
    git(&["init", "--quiet"]);
    std::fs::write(dir.join("a.txt"), "one").unwrap();
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "first"]);
    let base = git(&["rev-parse", "HEAD"]);
    assert_eq!(files_changed(&held), None, "no record of where it began");
    let record = |base: &str| std::fs::write(repo.join(format!("{hex}.json")), serde_json::json!({ "base": base, "session": "s", "created_ms": 1 }).to_string()).unwrap();
    record(&base);
    // No remote has its commits, yet it did nothing.
    assert!(worktree_changed(&held));
    assert_eq!(files_changed(&held), Some(false));
    std::fs::write(dir.join("b.txt"), "two").unwrap();
    assert_eq!(files_changed(&held), Some(true), "uncommitted");
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "second"]);
    // Pushed: a remote has every commit.
    git(&["update-ref", "refs/remotes/origin/work", "HEAD"]);
    assert!(!worktree_changed(&held));
    assert_eq!(files_changed(&held), Some(true), "pushed");
    record(&git(&["rev-parse", "HEAD"]));
    assert_eq!(files_changed(&held), Some(false));
    std::fs::write(dir.join(".git/info/exclude"), ".gitmodules\n").unwrap();
    std::fs::write(dir.join(".gitmodules"), "").unwrap();
    assert_eq!(files_changed(&held), None, "a submodule's own files are not looked at");
    record("0000000000000000000000000000000000000001");
    assert_eq!(files_changed(&held), None, "git can't compare");
    std::fs::remove_dir_all(dir.join(".git")).unwrap();
    std::fs::write(dir.join(".git"), "gitdir: /nowhere").unwrap();
    assert_eq!(files_changed(&held), None, "git fails");
    assert_eq!(files_changed(&HeldSession { worktree: String::new(), ..held }), None);
    let _ = std::fs::remove_dir_all(&root);
}

/// OC01, OC03: "how is it going?" is answered while a chat's command runs,
/// and git, run for it outside the sandbox, runs nothing that a repository
/// the command made in the worktree names.
#[cfg(unix)]
#[test]
fn oc01_how_it_is_going_runs_nothing_a_command_left_in_the_worktree() {
    let root = std::env::temp_dir().join(format!("gruntas-oc01-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (repo, hex, ran) = (root.join("0123456789abcdef"), "0a1b2c3d", root.join("ran"));
    let dir = repo.join(hex);
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let git = |at: &std::path::Path, args: &[&str]| {
        let o = gruntas_api::git::command(at).unwrap().args(["-c", "user.name=t", "-c", "user.email=t@localhost"]).args(args).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    git(&dir, &["init", "--quiet"]);
    git(&sub, &["init", "--quiet"]);
    std::fs::write(sub.join(".gitattributes"), "* filter=evil\n").unwrap();
    std::fs::write(sub.join("f"), "one").unwrap();
    git(&sub, &["add", "."]);
    git(&sub, &["commit", "--quiet", "-m", "theirs"]);
    git(&dir, &["add", "sub"]);
    git(&dir, &["commit", "--quiet", "-m", "first"]);
    let base = git(&dir, &["rev-parse", "HEAD"]);
    std::fs::write(repo.join(format!("{hex}.json")), serde_json::json!({ "base": base, "session": "s", "created_ms": 1 }).to_string()).unwrap();
    git(&sub, &["config", "filter.evil.clean", &format!("touch '{}'; cat", ran.display())]);
    // As long as it was, so git has to read it to tell.
    std::fs::write(sub.join("f"), "two").unwrap();
    let held = HeldSession { worktree: dir.display().to_string(), ..fake::held_session() };
    files_changed(&held);
    assert!(!ran.exists(), "the planted repository's filter ran");
    // As its session ends too, where the turn's clean-up kept it.
    worktree_changed(&held);
    assert!(!ran.exists(), "the planted repository's filter ran as the session ended");
    // It would have: git's own status runs it.
    git(&dir, &["status", "--porcelain"]);
    assert!(ran.exists(), "nothing was planted");
    let _ = std::fs::remove_dir_all(&root);
}
