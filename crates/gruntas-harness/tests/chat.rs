//! The chat on the daemons (the chat-first Telegram spec): rings that carry
//! their content and buttons, replies and presses answering decisions and
//! messaging sessions, follow-ups, Gruntas answering and acting on what the
//! person writes. Each test is a later ticket's acceptance criterion, landed
//! ignored by TC01 and named with its ticket (`tcNN_`), for that ticket to
//! fill in and un-ignore. They build on `gruntas_client::chat`: the wire
//! shapes (`ChatUpdate`, `ChatSend`, `AssistantFlag`), `ChatUpdate::act`
//! (what an update asks, D2), `ChatAct::admit` (the `remote` and
//! reversibility check, D3, D6, D16) and `assistant::basis::Cites::Chat`
//! (D14). The relay's (TC02) are in web/ring/src/relay.test.ts, the Mini
//! App's (TC07) in web/keys/test/e2e.test.mjs.

// TC03 — Ring with the question and its options, answer by a tap or a reply.

#[test]
#[ignore = "TC03: tapping an option on a reversible decision's ring answers it on its machine, via telegram, and the message becomes \"Answered: <option>.\" with no buttons"]
fn tc03_a_tapped_option_answers_a_reversible_decision_and_the_ring_shows_the_answer() {
    unimplemented!("TC03")
}

#[test]
#[ignore = "TC03: replying to a reversible decision's ring in own words answers it with those words"]
fn tc03_a_reply_in_own_words_answers_a_reversible_decision() {
    unimplemented!("TC03")
}

#[test]
#[ignore = "TC03: a decision not marked reversible rings with only \"Approve with Face ID\""]
fn tc03_a_decision_not_marked_reversible_shows_only_approve_with_face_id() {
    unimplemented!("TC03")
}

#[test]
#[ignore = "TC03: a machine at remote off refuses the tap in words naming the command that raises it"]
fn tc03_a_machine_at_remote_off_refuses_the_tap_naming_the_command() {
    unimplemented!("TC03")
}

#[test]
#[ignore = "TC03: a digest has one labelled line and button per folded item, and each sends that item in full"]
fn tc03_a_digest_has_one_button_per_folded_item_that_sends_it_in_full() {
    unimplemented!("TC03")
}

// TC04 — Message a session by replying, and report back what it did.

#[test]
#[ignore = "TC04: replying to a session's follow-up delivers the text to it, recorded with via telegram and the chat message's id"]
fn tc04_a_reply_to_a_sessions_follow_up_delivers_to_it_with_the_chat_message_id() {
    unimplemented!("TC04")
}

#[test]
#[ignore = "TC04: after that message the session's finish posts one follow-up with its status summary; a later finish posts nothing unless messaged again"]
fn tc04_a_messaged_session_reports_its_first_finish_once() {
    unimplemented!("TC04")
}

#[test]
#[ignore = "TC04: a session that asks a decision after the message posts the follow-up with the decision's buttons, and no separate ring"]
fn tc04_a_decision_asked_after_the_message_comes_as_the_follow_up_not_a_ring() {
    unimplemented!("TC04")
}

#[test]
#[ignore = "TC04: a Codex session answers in one line why it can't be steered"]
fn tc04_a_codex_session_says_in_one_line_why_it_cant_be_steered() {
    unimplemented!("TC04")
}

// TC05 — Have Gruntas answer what the person writes in the chat.

#[cfg(unix)]
mod tc05 {
    use gruntas_client::chat::{AssistantFlag, ChatInput, ChatSend, ChatUpdate};
    use gruntas_client::host_command::{AssistantReply, HostAnswer};
    use gruntas_client::remote::Remote;
    use gruntas_harness::assistant::chat::{CHAT_REQUESTS, Gated};
    use gruntas_harness::assistant::Tools;
    use gruntas_harness::sync::chat::{Desk, Host, Link};
    use jiff::Timestamp;
    use serde_json::json;
    use std::sync::Mutex;
    use std::time::Duration;

    const NOW: &str = "2026-12-06T12:00:00Z";

    /// The registry's side: updates held, and everything a machine sent.
    #[derive(Default)]
    struct Registry {
        held: Mutex<Vec<ChatUpdate>>,
        acked: Mutex<Vec<String>>,
        sent: Mutex<Vec<ChatSend>>,
        flags: Mutex<Vec<AssistantFlag>>,
    }

    impl Link for Registry {
        fn updates(&self) -> Result<Vec<ChatUpdate>, String> {
            let acked = self.acked.lock().unwrap().clone();
            Ok(self.held.lock().unwrap().iter().filter(|u| !acked.contains(&u.id)).cloned().collect())
        }
        fn ack(&self, id: &str) -> Result<(), String> {
            self.acked.lock().unwrap().push(id.into());
            Ok(())
        }
        fn send(&self, s: &ChatSend) -> Result<(), String> {
            self.sent.lock().unwrap().push(s.clone());
            Ok(())
        }
        fn flag(&self, f: &AssistantFlag) -> Result<(), String> {
            self.flags.lock().unwrap().push(f.clone());
            Ok(())
        }
    }

    impl Registry {
        fn text(&self, n: u8, message: i64, text: &str) {
            let id = format!("00000000-0000-4000-8000-0000000000{n:02x}");
            self.held.lock().unwrap().push(ChatUpdate { id, at: NOW.into(), input: ChatInput::Text { message, text: text.into() } });
        }
        /// What the person saw, in order: "typing", or the message's text.
        fn seen(&self) -> Vec<String> {
            self.sent
                .lock()
                .unwrap()
                .iter()
                .map(|s| match s {
                    ChatSend::Typing => "typing".to_string(),
                    ChatSend::Message { text, label, .. } => format!("{}: {text}", label.as_ref().map_or(String::new(), |l| l.kind.clone())),
                    ChatSend::Edit { text, .. } => format!("edit: {text}"),
                })
                .collect()
        }
    }

    struct Machine {
        designated: Mutex<bool>,
        remote: Remote,
        takes: Duration,
        asked: Mutex<Vec<String>>,
        replies: Mutex<Vec<String>>,
        /// The run is refused before it starts (busy, paused): not counted.
        refuses: Mutex<bool>,
        /// The run panics.
        panics: Mutex<bool>,
    }

    impl Machine {
        fn new() -> Machine {
            Machine { designated: Mutex::new(true), remote: Remote::Steer, takes: Duration::ZERO, asked: Mutex::default(), replies: Mutex::default(), refuses: Mutex::new(false), panics: Mutex::new(false) }
        }
    }

    impl Host for Machine {
        fn designated(&self) -> bool {
            *self.designated.lock().unwrap()
        }
        fn name(&self) -> String {
            "studio".into()
        }
        fn account(&self) -> Option<String> {
            Some("acct_1".into())
        }
        fn remote(&self) -> Remote {
            self.remote
        }
        fn ask(&self, text: &str, _message: i64, take: &(dyn Fn() -> Result<(), String> + Sync)) -> HostAnswer {
            if *self.refuses.lock().unwrap() {
                return HostAnswer::refused("busy", "too little of this request's time is left to run it (this one was not counted)");
            }
            assert!(!*self.panics.lock().unwrap(), "the run panicked");
            // Sure to start: counted, as the daemon's run counts it.
            if let Err(used) = take() {
                return HostAnswer::refused("chat_requests_used", used);
            }
            std::thread::sleep(self.takes);
            let mut asked = self.asked.lock().unwrap();
            asked.push(text.into());
            let reply = self.replies.lock().unwrap().get(asked.len() - 1).cloned().unwrap_or_else(|| "ok".into());
            HostAnswer::Reply(Box::new(AssistantReply { text: reply, plan: None, brief: None }))
        }
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-tc05-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn desk(d: &std::path::Path, typing: u64, working: u64) -> Desk {
        Desk::new(d.to_path_buf()).paced(jiff::tz::TimeZone::UTC, Duration::from_millis(typing), Duration::from_millis(working))
    }

    fn now() -> Timestamp {
        NOW.parse().unwrap()
    }

    #[test]
    fn tc05_free_text_gets_typing_then_a_reply_or_working_on_it() {
        let (r, m, d) = (Registry::default(), Machine::new(), dir("typing"));
        m.replies.lock().unwrap().push("studio's checkout list is stuck".into());
        r.text(1, 10, "what's stuck?");
        desk(&d, 20, 10_000).pass(&r, &m, now());
        assert_eq!(r.seen(), ["typing", "Gruntas: studio's checkout list is stuck"], "an idle machine: typing, then the reply, labelled as Gruntas");
        assert_eq!(r.acked.lock().unwrap().len(), 1);
        // A second delivery of the same update is the same update.
        r.acked.lock().unwrap().clear();
        desk(&d, 20, 10_000).pass(&r, &m, now());
        assert_eq!(m.asked.lock().unwrap().len(), 2, "a desk of its own has no memory of it");
        // A run that takes longer: "Working on it…" first, typing kept up, then the answer.
        let (r, mut m, d) = (Registry::default(), Machine::new(), dir("working"));
        m.takes = Duration::from_millis(400);
        r.text(2, 11, "summarise everything");
        desk(&d, 50, 120).pass(&r, &m, now());
        let seen = r.seen();
        assert!(seen.iter().filter(|s| *s == "typing").count() >= 3, "{seen:?}");
        let working = seen.iter().position(|s| s == "Gruntas: Working on it…").expect("Working on it…");
        assert_eq!(seen.iter().filter(|s| s.contains("Working on it")).count(), 1, "said once");
        assert_eq!(seen.last().unwrap(), "Gruntas: ok");
        assert!(working < seen.len() - 1);
        // Not at `steer`: refused in words naming the command, nothing run.
        let (r, mut m, d) = (Registry::default(), Machine::new(), dir("refused"));
        m.remote = Remote::Answer;
        r.text(3, 12, "hello");
        desk(&d, 20, 1000).pass(&r, &m, now());
        assert!(m.asked.lock().unwrap().is_empty());
        assert_eq!(r.seen(), ["Gruntas: studio doesn't take this from your phone. On studio, run `gruntas remote steer`."]);
    }

    /// In a build that unwinds (tests, dev builds), a run that panics is a
    /// refusal and the desk goes on; a release build aborts (`panic = "abort"`).
    #[test]
    fn tc05_a_run_that_panics_is_refused_and_the_desk_goes_on() {
        let (r, m, d) = (Registry::default(), Machine::new(), dir("panics"));
        let mut desk = desk(&d, 20, 10_000);
        *m.panics.lock().unwrap() = true;
        r.text(1, 10, "what's stuck?");
        desk.pass(&r, &m, now());
        assert_eq!(r.seen().last().unwrap(), "Gruntas: Gruntas's run failed");
        assert_eq!(r.acked.lock().unwrap().len(), 1, "answered, so taken");
        *m.panics.lock().unwrap() = false;
        r.text(2, 11, "and now?");
        desk.pass(&r, &m, now());
        assert_eq!(r.seen().last().unwrap(), "Gruntas: ok");
    }

    struct Inner;
    impl Tools for Inner {
        fn call<'a>(&'a self, name: &'a str, _: &'a serde_json::Value) -> gruntas_harness::engine::BoxFuture<'a, Result<serde_json::Value, String>> {
            Box::pin(async move { Ok(json!({ "inner": name })) })
        }
    }

    #[tokio::test]
    async fn tc05_status_is_answered_and_transcripts_read_only_at_remote_full() {
        use gruntas_client::assistant::tool;
        let read = |s: &str, _: Option<&str>| Ok(json!({ "session": s, "text": "[you] hi" }));
        let t = json!({ "machine": "studio", "session": "01a0ec7b-0000-7000-8000-0000000000b2" });
        let ask = |_: &str, _: &gruntas_client::host_command::HostCommand| Err(("none".to_string(), "no machine".to_string()));
        let gated = |remote| Gated { inner: &Inner, remote, me: vec!["ab".into(), "studio".into()], status: json!({ "machines": [{ "name": "studio", "online": true }, { "name": "laptop", "online": false }] }), read: &read, acts: gruntas_harness::assistant::chat::Acts::new(1, 1, Vec::new(), Vec::new(), Vec::new(), &ask) };
        for remote in [Remote::Answer, Remote::Steer] {
            let g = gated(remote);
            assert_eq!(g.call(tool::STATUS, &json!({})).await.unwrap()["machines"].as_array().unwrap().len(), 2, "status needs no more than steer");
            assert!(g.call(tool::TRANSCRIPT, &t).await.unwrap_err().contains("gruntas remote full"));
            assert!(g.call(tool::LEDGER, &json!({})).await.unwrap_err().contains("gruntas remote full"));
        }
        let g = gated(Remote::Full);
        assert_eq!(g.call(tool::TRANSCRIPT, &t).await.unwrap()["text"], "[you] hi");
        assert_eq!(g.call(tool::LEDGER, &json!({})).await.unwrap()["inner"], tool::LEDGER);
        let elsewhere = json!({ "machine": "laptop", "session": "01a0ec7b-0000-7000-8000-0000000000b2" });
        assert!(g.call(tool::TRANSCRIPT, &elsewhere).await.is_err(), "a machine whose level is not known here is never read");
    }

    #[test]
    fn tc05_a_follow_up_question_has_the_last_24_hours_as_context() {
        let (r, m, d) = (Registry::default(), Machine::new(), dir("context"));
        m.replies.lock().unwrap().push("The checkout list and the billing list.".into());
        r.text(1, 10, "which lists are stuck?");
        let mut desk = desk(&d, 20, 10_000);
        desk.pass(&r, &m, now());
        r.text(2, 11, "and the other one?");
        desk.pass(&r, &m, now() + jiff::SignedDuration::from_mins(3));
        let asked = m.asked.lock().unwrap();
        assert!(!asked[0].contains("The chat so far"), "{}", asked[0]);
        assert!(asked[1].contains("[person] which lists are stuck?") && asked[1].contains("[gruntas] The checkout list and the billing list.") && asked[1].ends_with("and the other one?"), "{}", asked[1]);
        // A day later it is forgotten.
        drop(asked);
        r.text(3, 12, "and the other one?");
        desk.pass(&r, &m, now() + jiff::SignedDuration::from_hours(25));
        assert!(!m.asked.lock().unwrap()[2].contains("which lists are stuck?"));
    }

    #[test]
    fn tc05_the_designation_flag_follows_on_off_and_move() {
        let (r, studio, laptop) = (Registry::default(), Machine::new(), Machine::new());
        *laptop.designated.lock().unwrap() = false;
        let (ds, dl) = (dir("flag-studio"), dir("flag-laptop"));
        let (mut s, mut l) = (desk(&ds, 20, 1000), desk(&dl, 20, 1000));
        // `gruntas assistant on` on studio: announced once, not on every pass.
        s.pass(&r, &studio, now());
        s.pass(&r, &studio, now());
        l.pass(&r, &laptop, now());
        assert_eq!(*r.flags.lock().unwrap(), [AssistantFlag { account: "acct_1".into(), runs: true }]);
        // `move` to laptop: studio withdraws, laptop announces. A fresh desk (a restart) withdraws too.
        *studio.designated.lock().unwrap() = false;
        *laptop.designated.lock().unwrap() = true;
        desk(&ds, 20, 1000).pass(&r, &studio, now());
        l.pass(&r, &laptop, now());
        let flags = r.flags.lock().unwrap().iter().map(|f| f.runs).collect::<Vec<_>>();
        assert_eq!(flags, [true, false, true]);
        // `gruntas assistant off`: withdrawn; and a machine never designated sends nothing.
        *laptop.designated.lock().unwrap() = false;
        l.pass(&r, &laptop, now());
        assert!(!r.flags.lock().unwrap().last().unwrap().runs);
        let before = r.flags.lock().unwrap().len();
        desk(&dir("flag-never"), 20, 1000).pass(&r, &studio, now());
        assert_eq!(r.flags.lock().unwrap().len(), before);
        // Not designated: free text is left where it is, for the machine that is.
        r.text(9, 1, "hello");
        l.pass(&r, &laptop, now());
        assert!(r.acked.lock().unwrap().is_empty() && laptop.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn tc05_the_201st_request_in_a_day_says_the_cap_and_when_it_resets() {
        let (r, m, d) = (Registry::default(), Machine::new(), dir("cap"));
        let mut desk = desk(&d, 20, 10_000);
        // A request refused before its run starts (busy, paused, the
        // designation) is not counted: all 200 still run after it.
        *m.refuses.lock().unwrap() = true;
        r.text(251, 1, "busy?");
        r.held.lock().unwrap().last_mut().unwrap().id = "eeeeeeee-0000-4000-8000-000000000000".into();
        desk.pass(&r, &m, now());
        assert!(r.seen().last().unwrap().contains("not counted"));
        *m.refuses.lock().unwrap() = false;
        for n in 0..CHAT_REQUESTS {
            r.text((n % 250) as u8, i64::from(n), "hi");
            // Distinct ids: the id's last byte repeats, so each is told apart by its first.
            let mut held = r.held.lock().unwrap();
            let last = held.last_mut().unwrap();
            last.id = format!("{n:08x}-0000-4000-8000-000000000000");
        }
        desk.pass(&r, &m, now());
        assert_eq!(m.asked.lock().unwrap().len(), CHAT_REQUESTS as usize);
        let before = r.sent.lock().unwrap().len();
        r.held.lock().unwrap().push(ChatUpdate { id: "ffffffff-0000-4000-8000-000000000000".into(), at: NOW.into(), input: ChatInput::Text { message: 999, text: "one more".into() } });
        desk.pass(&r, &m, now());
        assert_eq!(m.asked.lock().unwrap().len(), CHAT_REQUESTS as usize, "the 201st never ran");
        let sent = r.seen();
        let line = &sent[before..];
        assert_eq!(line.len(), 1, "{line:?}");
        assert!(line[0].contains("200 requests") && line[0].contains("2026-12-07 00:00 UTC"), "{line:?}");
        // The next day counts again.
        r.held.lock().unwrap().push(ChatUpdate { id: "ffffffff-0000-4000-8000-000000000001".into(), at: NOW.into(), input: ChatInput::Text { message: 1000, text: "again".into() } });
        desk.pass(&r, &m, now() + jiff::SignedDuration::from_hours(13));
        assert_eq!(m.asked.lock().unwrap().len(), CHAT_REQUESTS as usize + 1);
    }
}

// TC06 — Let Gruntas act on what the person writes: message, interrupt, answer.
//
// A chat run's acting tools (`assistant::chat::Acts`, through `Gated` and the
// ledger) on the designated machine, studio, each act sent to the machine
// that holds its target and judged there by the target's own code
// (`sync::acts::act`), with the registry's transport stood in by a call.

#[cfg(unix)]
mod tc06 {
    use gruntas_client::assistant::basis::{Cites, Setting, Target};
    use gruntas_client::assistant::fake::Person;
    use gruntas_client::assistant::{tool, AssistantRecord};
    use gruntas_client::host_command::{HostAnswer, HostCommand};
    use gruntas_client::lists::{DecisionState, NewDecision};
    use gruntas_client::protocol::OriginKind;
    use gruntas_client::remote::Remote;
    use gruntas_harness::assistant::chat::{run_name, Acts, Gated, Known};
    use gruntas_harness::assistant::ledger::{Ledger, Ledgered};
    use gruntas_harness::assistant::{OpenDecision, Tools};
    use gruntas_harness::daemon::lists::{Claim, Store};
    use gruntas_harness::sync::acts::{act, Here};
    use gruntas_harness::sync::god::inbox::Steer;
    use jiff::Timestamp;
    use serde_json::{json, Value};
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    const NOW: &str = "2026-12-06T12:00:00Z";
    /// Long before: a chat act needs no running lease.
    const LEASE: &str = "2026-10-01T08:00:00Z";
    const PROJECT: &str = "github.com/acme/storefront";
    const HOLDER: &str = "0190f3c2-0000-7000-8000-0000000000bb";
    const CHECKOUT: &str = "0190f3c2-0000-7000-8000-0000000000c1";
    const BILLING: &str = "0190f3c2-0000-7000-8000-0000000000c2";
    const ELSEWHERE: &str = "0190f3c2-0000-7000-8000-0000000000c3";
    /// The chat message the person wrote, as the desk took it.
    const MESSAGE: i64 = 812;

    fn now() -> Timestamp {
        NOW.parse().unwrap()
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-tc06-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A target machine as its daemon holds it: its lists and rings, its
    /// settings, and what it delivered to its sessions.
    struct Machine {
        name: &'static str,
        dir: PathBuf,
        remote: Remote,
        setting: Setting,
        running: bool,
        /// Its sessions can't be steered (no mod, say).
        unsteerable: bool,
        steers: Mutex<Vec<(String, Steer)>>,
    }

    impl Machine {
        fn new(name: &'static str) -> Machine {
            Machine { name, dir: dir(name), remote: Remote::Steer, setting: Setting::On, running: true, unsteerable: false, steers: Mutex::default() }
        }

        /// A decision opened in its lists: its id.
        fn decision(&self, n: u8, question: &str, reversible: bool) -> String {
            Store::update(&self.dir, now(), |s| {
                if s.list(PROJECT, "ship").is_none() {
                    s.put(PROJECT, "ship", Claim { title: "Ship checkout".into(), holder: HOLDER.into(), ..Claim::default() }, now())?;
                }
                let new = NewDecision { key: format!("k{n}"), question: question.into(), options: vec!["Stripe".into(), "PayPal".into()], reversible, ..NewDecision::default() };
                s.ask(PROJECT, "ship", new, HOLDER, now(), || format!("0190f3c2-0000-4000-8000-0000000000{n:02x}")).map(|d| d.id.clone())
            })
            .unwrap()
            .unwrap()
        }

        fn open(&self) -> Vec<OpenDecision> {
            let s = Store::read(&self.dir, now()).unwrap();
            s.decisions().iter().filter(|d| d.state == DecisionState::Open).map(|d| OpenDecision { machine: String::new(), decision: d.clone() }).collect()
        }
    }

    /// The person's machines: studio designated, reaching itself and
    /// laptop; desk outside its reach.
    struct World {
        p: Person,
        record: AssistantRecord,
        machines: Vec<Machine>,
        /// Every command studio sent, to which machine.
        sent: Mutex<Vec<(String, HostCommand)>>,
    }

    impl World {
        fn new(machines: Vec<Machine>) -> World {
            let p = Person::new("person-1", &["studio", "laptop", "desk"]);
            let record = p.designated("studio", &["studio", "laptop"], LEASE);
            World { p, record, machines, sent: Mutex::default() }
        }

        fn id(&self, name: &str) -> String {
            self.p.device(name).id().to_string()
        }

        fn machine(&self, name: &str) -> &Machine {
            self.machines.iter().find(|m| m.name == name).unwrap()
        }

        fn session(&self, on: &str, session: &str, branch: &str, summary: &str) -> Known {
            Known { machine: self.id(on), name: on.into(), online: true, session: session.into(), project: Some(PROJECT.into()), branch: Some(branch.into()), summary: Some(summary.into()) }
        }

        /// What the target does with a command studio sent: its own judge.
        fn ask(&self, to: &str, command: &HostCommand) -> Result<HostAnswer, (String, String)> {
            self.sent.lock().unwrap().push((to.to_string(), command.clone()));
            let Some(m) = self.machines.iter().find(|m| self.id(m.name) == to) else { return Err(("host_silent".into(), "no answer".into())) };
            let t = Target { record: &self.record, machine: self.p.device(m.name).id(), setting: m.setting, now: now() };
            let used = m.dir.join("assistant");
            let steerable = |session: &str| if m.unsteerable { Err(HostAnswer::refused("cant_steer", format!("can't steer session {session} yet: no mod reads its inbox"))) } else { Ok(()) };
            let here = Here { target: &t, remote: m.remote, name: m.name, dir: &m.dir, user: &self.p.id, used: &used, steerable: &steerable };
            let deliver = |session: &str, s: &Steer| {
                if matches!(s, Steer::Interrupt { .. }) && !m.running {
                    return HostAnswer::refused("nothing_running", format!("nothing is running in session {session}"));
                }
                m.steers.lock().unwrap().push((session.to_string(), s.clone()));
                HostAnswer::Delivered { session: session.into() }
            };
            Ok(act(&here, &self.p.device("studio").id(), "00000000-0000-4000-8000-00000000c0de", command.clone(), &deliver))
        }
    }

    struct Inner;
    impl Tools for Inner {
        fn call<'a>(&'a self, name: &'a str, _: &'a Value) -> gruntas_harness::engine::BoxFuture<'a, Result<Value, String>> {
            Box::pin(async move { Err(format!("{name} is not one of a request run's tools")) })
        }
    }

    /// One tool call of a chat run carrying out `MESSAGE`, through the
    /// ledger in `ledger_dir`, as the run on studio makes it.
    async fn call(w: &World, sessions: Vec<Known>, decisions: Vec<OpenDecision>, ledger_dir: &Path, name: &str, args: Value) -> Result<Value, String> {
        let ask = |to: &str, c: &HostCommand| w.ask(to, c);
        let names = ["studio", "laptop", "desk"].iter().map(|n| (w.id(n), n.to_string())).collect();
        let read = |_: &str, _: Option<&str>| Err("not read here".to_string());
        let acts = Acts::new(MESSAGE, w.record.epoch, sessions, decisions, names, &ask);
        let gated = Gated { inner: &Inner, remote: Remote::Steer, me: vec![w.id("studio"), "studio".into()], status: json!({}), read: &read, acts };
        let ledger = Ledger::open(ledger_dir, now()).unwrap();
        let ledgered = Ledgered { ledger: &ledger, run: run_name(MESSAGE, "a1b2c3d4"), tools: &gated };
        ledgered.call(name, &args).await
    }

    fn entries(ledger_dir: &Path) -> Vec<gruntas_client::assistant::LedgerEntry> {
        Ledger::read(ledger_dir).unwrap().page(None, now()).unwrap().entries
    }

    #[tokio::test]
    async fn tc06_tell_a_session_delivers_and_the_ledger_has_the_chat_message_id() {
        let w = World::new(vec![Machine::new("laptop")]);
        let ledger = dir("tell-ledger");
        let sessions = vec![w.session("laptop", CHECKOUT, "feature/checkout", "wiring the checkout page"), w.session("laptop", BILLING, "fix/invoices", "billing emails")];
        // The run claims another message: the act cites the desk's.
        let done = call(&w, sessions, Vec::new(), &ledger, tool::MESSAGE, json!({ "session": "the checkout one", "text": "use Stripe", "chatMessage": 999 })).await.unwrap();
        assert_eq!((done["sent"].as_str(), done["to"].as_str()), (Some("use Stripe"), Some("laptop · storefront · feature/checkout · Session")), "{done}");
        // Delivered to that session, as the person's message via telegram.
        let steers = w.machine("laptop").steers.lock().unwrap();
        let [(session, Steer::Message { text, origin, .. })] = steers.as_slice() else { panic!("one message: {steers:?}") };
        assert_eq!((session.as_str(), text.as_str(), origin.kind, origin.via.as_deref(), origin.role), (CHECKOUT, "use Stripe", OriginKind::Person, Some("telegram"), None));
        let sent = w.sent.lock().unwrap();
        let [(to, HostCommand::PlanStep(p))] = sent.as_slice() else { panic!("{sent:?}") };
        assert_eq!((to.as_str(), &p.basis.cites), (w.id("laptop").as_str(), &Cites::Chat { message: MESSAGE }));
        // In the ledger, its run naming the chat message.
        let e = entries(&ledger);
        assert_eq!((e.len(), e[0].tool.as_str(), e[0].outcome.as_str()), (1, tool::MESSAGE, "ok"));
        assert!(e[0].run.starts_with(&format!("chat-{MESSAGE}-")) && e[0].summary.contains("use Stripe"), "{:?}", e[0]);
    }

    #[tokio::test]
    async fn tc06_stop_a_session_interrupts_it_or_says_nothing_runs() {
        let w = World::new(vec![Machine::new("laptop")]);
        let sessions = vec![w.session("laptop", CHECKOUT, "feature/orders", "migrating the orders table")];
        let ledger = dir("stop-ledger");
        let done = call(&w, sessions.clone(), Vec::new(), &ledger, tool::INTERRUPT, json!({ "session": "the orders migration" })).await;
        assert!(done.unwrap_err().contains("No session matches"), "\"migration\" is not in its words: nothing is guessed");
        let done = call(&w, sessions.clone(), Vec::new(), &ledger, tool::INTERRUPT, json!({ "session": "orders" })).await.unwrap();
        assert_eq!(done["interrupted"], "laptop · storefront · feature/orders · Session");
        assert!(matches!(w.machine("laptop").steers.lock().unwrap().as_slice(), [(s, Steer::Interrupt { origin, .. })] if s == CHECKOUT && origin.via.as_deref() == Some("telegram")));
        // Nothing running: said so, and nothing was delivered.
        let mut idle = Machine::new("laptop");
        idle.running = false;
        let w = World { machines: vec![idle], ..w };
        let e = call(&w, sessions, Vec::new(), &ledger, tool::INTERRUPT, json!({ "session": "orders" })).await.unwrap_err();
        assert!(e.contains("laptop refused") && e.contains("nothing is running"), "{e}");
        assert!(w.machine("laptop").steers.lock().unwrap().is_empty());
        assert_eq!(entries(&ledger).last().unwrap().outcome, "refused");
    }

    #[tokio::test]
    async fn tc06_answer_a_reversible_decision_or_send_the_face_id_button() {
        let w = World::new(vec![Machine::new("laptop")]);
        let laptop = w.machine("laptop");
        let reversible = laptop.decision(1, "Which payment provider?", true);
        let fixed = laptop.decision(2, "Drop the old orders table?", false);
        let decisions: Vec<OpenDecision> = laptop.open().into_iter().map(|o| OpenDecision { machine: w.id("laptop"), ..o }).collect();
        let ledger = dir("answer-ledger");
        let done = call(&w, Vec::new(), decisions.clone(), &ledger, tool::DECIDE, json!({ "decision": "payment provider", "option": "stripe" })).await.unwrap();
        assert_eq!((done["answered"].as_str(), done["to"].as_str()), (Some("Stripe"), Some("laptop · storefront · Decision")), "{done}");
        let s = Store::read(&laptop.dir, now()).unwrap();
        let a = s.decision(&reversible).unwrap().answer.clone().unwrap();
        assert_eq!((a.choice, a.by.kind, a.by.via.as_deref(), a.by.role, a.by.device), (gruntas_client::lists::Choice::Option("a".into()), OriginKind::Person, Some("telegram"), None, w.id("studio")));
        // Not marked reversible: not answered, rung again with its Face ID button.
        let e = call(&w, Vec::new(), decisions, &ledger, tool::DECIDE, json!({ "decision": "drop the old orders table", "option": "a" })).await.unwrap_err();
        assert!(e.contains("isn't marked reversible") && e.contains("Face ID"), "{e}");
        assert_eq!(Store::read(&laptop.dir, now()).unwrap().decision(&fixed).unwrap().state, DecisionState::Open);
        let nonces = std::fs::read_to_string(laptop.dir.join(gruntas_harness::sync::rings::NONCES)).unwrap();
        assert!(nonces.contains(&fixed), "its ring is queued: {nonces}");
        assert!(entries(&ledger).iter().all(|e| e.run.starts_with(&format!("chat-{MESSAGE}-"))));
        // Once answered (by the person, with Face ID), it is closed: said so, never rung again.
        Store::update(&laptop.dir, now(), |s| s.answer(&fixed, &gruntas_client::lists::Choice::Option("b".into()), gruntas_client::lists::Answerer { user: "person-1".into(), device: "phone".into(), kind: OriginKind::Person, session: None, via: None, role: None }, now()).map(|_| ())).unwrap().unwrap();
        let before = std::fs::read_to_string(laptop.dir.join(gruntas_harness::sync::rings::NONCES)).unwrap();
        let t = Target { record: &w.record, machine: w.p.device("laptop").id(), setting: Setting::On, now: now() };
        let (used, steerable) = (laptop.dir.join("assistant"), |_: &str| Ok(()));
        let here = Here { target: &t, remote: Remote::Steer, name: "laptop", dir: &laptop.dir, user: "person-1", used: &used, steerable: &steerable };
        let answer = gruntas_client::host_command::RuleAnswerRequest { decision: fixed.clone(), choice: gruntas_client::lists::Choice::Option("a".into()), origin: gruntas_harness::sync::plans::origin(), basis: gruntas_client::assistant::basis::Basis { epoch: 1, cites: Cites::Chat { message: MESSAGE + 1 } } };
        let refused = act(&here, &w.p.device("studio").id(), "00000000-0000-4000-8000-00000000c0df", HostCommand::RuleAnswer(answer), &|_, _| unreachable!());
        assert!(matches!(&refused, HostAnswer::Refused { code, message } if code == "already_answered" && !message.contains("Face ID") && !message.contains("withdrawn")), "{refused:?}");
        assert_eq!(std::fs::read_to_string(laptop.dir.join(gruntas_harness::sync::rings::NONCES)).unwrap(), before, "not rung again");
    }

    #[tokio::test]
    async fn tc06_an_ambiguous_target_gets_a_question_back() {
        let w = World::new(vec![Machine::new("studio"), Machine::new("laptop")]);
        let sessions = vec![w.session("studio", CHECKOUT, "feature/checkout", "checkout page"), w.session("laptop", ELSEWHERE, "fix/checkout-tax", "checkout taxes")];
        let ledger = dir("ambiguous-ledger");
        let e = call(&w, sessions.clone(), Vec::new(), &ledger, tool::MESSAGE, json!({ "session": "checkout", "text": "use Stripe" })).await.unwrap_err();
        assert!(e.starts_with("2 sessions match") && e.contains("studio · storefront · feature/checkout") && e.contains("laptop · storefront · fix/checkout-tax") && e.contains("Ask the person which one"), "{e}");
        assert!(w.sent.lock().unwrap().is_empty(), "nothing was sent");
        // An id is no way around it: the person's words say which one.
        let e = call(&w, sessions.clone(), Vec::new(), &ledger, tool::MESSAGE, json!({ "session": ELSEWHERE, "text": "use Stripe" })).await.unwrap_err();
        assert!(e.contains("in the person's words"), "{e}");
        // Nor do an agent's own words: its summary is never matched.
        let e = call(&w, sessions.clone(), Vec::new(), &ledger, tool::MESSAGE, json!({ "session": "taxes", "text": "use Stripe" })).await.unwrap_err();
        assert!(e.starts_with("No session matches"), "{e}");
        assert!(w.sent.lock().unwrap().is_empty(), "nothing was sent");
        // The person's next words tell them apart.
        call(&w, sessions.clone(), Vec::new(), &ledger, tool::MESSAGE, json!({ "session": "checkout tax", "text": "use Stripe" })).await.unwrap();
        assert_eq!(w.machine("laptop").steers.lock().unwrap().len(), 1);
        assert!(w.machine("studio").steers.lock().unwrap().is_empty());
        // A machine that is offline is said so, nothing sent.
        let mut asleep = sessions;
        asleep[1].online = false;
        let e = call(&w, asleep, Vec::new(), &ledger, tool::MESSAGE, json!({ "session": "the checkout one on laptop", "text": "again" })).await.unwrap_err();
        assert!(e.contains("laptop is offline"), "{e}");
        assert_eq!(w.sent.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn tc06_a_target_that_refuses_is_relayed_in_words() {
        let mut off = Machine::new("laptop");
        off.setting = Setting::Off;
        let mut answer = Machine::new("studio");
        answer.remote = Remote::Answer;
        let w = World::new(vec![off, answer, Machine::new("desk")]);
        let sessions = vec![w.session("laptop", CHECKOUT, "feature/checkout", "checkout"), w.session("studio", BILLING, "fix/invoices", "invoices"), w.session("desk", ELSEWHERE, "spike/search", "search")];
        let ledger = dir("refused-ledger");
        let tell = |s: &str| json!({ "session": s, "text": "use Stripe" });
        let e = call(&w, sessions.clone(), Vec::new(), &ledger, tool::MESSAGE, tell("checkout")).await.unwrap_err();
        assert!(e.contains("laptop refused") && e.contains("assistant setting is off"), "{e}");
        let e = call(&w, sessions.clone(), Vec::new(), &ledger, tool::MESSAGE, tell("search")).await.unwrap_err();
        assert!(e.contains("desk refused") && e.contains("not one the assistant reaches"), "{e}");
        let e = call(&w, sessions, Vec::new(), &ledger, tool::MESSAGE, tell("invoices")).await.unwrap_err();
        assert!(e.contains("studio doesn't take this from your phone. On studio, run `gruntas remote steer`."), "{e}");
        assert!(w.machines.iter().all(|m| m.steers.lock().unwrap().is_empty()), "none delivered");
        assert!(entries(&ledger).iter().all(|e| e.outcome == "refused"));
    }

    /// A second delivery of an act, or the same act asked again for the
    /// same chat message, never acts twice; nor does one that names another
    /// machine than the one it reached.
    #[test]
    fn tc06_an_act_is_done_once_and_only_on_the_machine_it_names() {
        use gruntas_client::assistant::basis::Basis;
        use gruntas_client::assistant::Step;
        use gruntas_client::host_command::PlanStepRequest;
        let w = World::new(vec![Machine::new("laptop")]);
        let step = |machine: String, message: i64| HostCommand::PlanStep(PlanStepRequest {
            step: Step::Message { machine, session: CHECKOUT.into(), text: "use Stripe".into() },
            origin: gruntas_harness::sync::plans::origin(),
            basis: Basis { epoch: 1, cites: Cites::Chat { message } },
        });
        let laptop = w.id("laptop");
        assert!(matches!(w.ask(&laptop, &step(laptop.clone(), MESSAGE)), Ok(HostAnswer::Delivered { .. })));
        let again = w.ask(&laptop, &step(laptop.clone(), MESSAGE)).unwrap();
        assert!(matches!(&again, HostAnswer::Refused { code, message } if code == "chat_act_used" && message.contains("already")), "{again:?}");
        // Another chat message asking the same is another act.
        assert!(matches!(w.ask(&laptop, &step(laptop.clone(), MESSAGE + 1)), Ok(HostAnswer::Delivered { .. })));
        let elsewhere = w.ask(&laptop, &step(w.id("studio"), MESSAGE + 2)).unwrap();
        assert!(matches!(&elsewhere, HostAnswer::Refused { code, .. } if code == "step_not_here"), "{elsewhere:?}");
        assert_eq!(w.machine("laptop").steers.lock().unwrap().len(), 2);
        // An act refused for its session is not used up: asked again once it can be steered, it is done.
        let mut stuck = Machine::new("laptop");
        stuck.unsteerable = true;
        let w = World { machines: vec![stuck], ..w };
        let first = w.ask(&laptop, &step(laptop.clone(), MESSAGE)).unwrap();
        assert!(matches!(&first, HostAnswer::Refused { code, .. } if code == "cant_steer"), "{first:?}");
        let w = World { machines: vec![Machine { unsteerable: false, ..w.machines.into_iter().next().unwrap() }], ..w };
        assert!(matches!(w.ask(&laptop, &step(laptop.clone(), MESSAGE)), Ok(HostAnswer::Delivered { .. })));
    }
}
