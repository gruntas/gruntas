//! Shipping a PR from the chat (OC12), from the chat message to the merge:
//! the desk, the sessions' ends, the PR's opening, the decision and the ship
//! are the daemon's own, over a real git; GitHub is a `gh` script beside a
//! bare repository, which keeps what it was asked.

#![cfg(unix)]

use gruntas_client::add_machine::AtTerminal;
use gruntas_client::chat::{AssistantFlag, Button, ChatInput, ChatItem, ChatSend, ChatUpdate};
use gruntas_client::direction::fake::{self, FakeHeld, OTHER, SESSION};
use gruntas_client::direction::hooks::{End, HeldSession, HeldSessions, Outcome, Outcomes, Pr, PrOpener, SessionEnded};
use gruntas_client::direction::{Decision, Entrance, Origin, ReplyTo, Request, SessionState};
use gruntas_client::host_command::{DecideRequest, HostAnswer};
use gruntas_client::lists::{Choice, DecisionState, NewDecision};
use gruntas_client::protocol::{Origin as From, OriginKind, OriginRole};
use gruntas_client::remote::Remote;
use gruntas_harness::daemon::lists::{Claim, Store};
use gruntas_harness::pr::merge::Gh;
use gruntas_harness::pr::GhPrOpener;
use gruntas_harness::ship_checks::ShipChecks;
use gruntas_harness::sync::chat::{self, Desk, Handled, Host, Link, Machine};
use gruntas_harness::sync::outcomes::{Reporter, Tell};
use gruntas_harness::sync::rings::{self, Unsent};
use gruntas_harness::sync::ship::check::Job;
use gruntas_harness::sync::ship::flow::Shipper;
use gruntas_harness::sync::{lists, ship};
use jiff::{SignedDuration, Timestamp};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const PR: &str = "https://github.com/gruntas/gruntas/pull/7";
const MAIN: &str = "https://github.com/gruntas/gruntas.git";

/// The fake `gh`. Beside it: `bare`, the repository GitHub has; `state`,
/// `base`, `mergeable` and `view` (more fields of the PR); `protection` and
/// `rules`, the base's; `statuses/<commit>` and `runs/<commit>`; `down`, when
/// GitHub can't be reached; `lost`, when it merges and its answer is lost.
/// Every call is kept in `gh.log`, and each merge in `merges`.
const GH: &str = r#"#!/bin/sh
d=$(dirname "$0")
printf '%s\n' "$*" >> "$d/gh.log"
g() { git --git-dir="$(cat "$d/bare")" "$@"; }
or() { if [ -f "$d/$1" ]; then cat "$d/$1"; else printf '%s' "$2"; fi; }
if [ -f "$d/down" ]; then echo "error connecting to api.github.com" >&2; exit 1; fi
branch=$(cat "$d/branch")
head=$(g rev-parse "refs/heads/$branch" 2>/dev/null)
base=$(or base main)
case "$1 $2" in
  "auth status") ;;
  "pr list") if [ -f "$d/pr" ]; then printf '[{"url":"%s","isCrossRepository":false,"headRefOid":"%s"}]' "$(cat "$d/pr")" "$head"; else echo '[]'; fi ;;
  "pr create") echo "https://github.com/gruntas/gruntas/pull/7" | tee "$d/pr" ;;
  "pr view")
    commits=$(g log --reverse --format='{"oid":"%H","messageHeadline":"%s"}' "main..$head" | paste -sd, -)
    printf '{"title":"Fix the login test","state":"%s","isDraft":false,"baseRefName":"%s","headRefName":"%s","headRefOid":"%s","isCrossRepository":false,"additions":120,"deletions":8,"changedFiles":3,"mergeStateStatus":"%s","reviewDecision":"","commits":[%s]}' "$(or state OPEN)" "$base" "$branch" "$head" "$(or mergeable CLEAN)" "$commits" | sed "$(or view '')" ;;
  "repo view") or repo '{"mergeCommitAllowed":true,"squashMergeAllowed":true,"rebaseMergeAllowed":false,"viewerDefaultMergeMethod":"MERGE"}' ;;
  "api --hostname")
    sha=$(printf '%s' "$5" | sed -n 's|.*/commits/\([0-9a-f]*\)/.*|\1|p')
    case "$5" in
      */rules/branches/*) or rules '[]' ;;
      */branches/*) printf '{"name":"%s","protection":{"enabled":true,"required_status_checks":%s}}' "$base" "$(or protection '{"contexts":["signoff"],"checks":[]}')" ;;
      */status\?*) printf '{"statuses":%s}' "$(or "statuses/$sha" '[]')" ;;
      */check-runs\?*) printf '{"check_runs":%s}' "$(or "runs/$sha" '[]')" ;;
      *) echo "gh: Not Found (HTTP 404)" >&2; exit 1 ;;
    esac ;;
  "pr merge")
    if [ "$6" != --match-head-commit ] || [ "$7" != "$head" ]; then echo "Head branch was modified" >&2; exit 1; fi
    if [ -f "$d/refused" ]; then cat "$d/refused" >&2; exit 1; fi
    printf '%s %s %s\n' "$7" "$8" "$base" >> "$d/merges"
    echo MERGED > "$d/state"
    if [ -f "$d/lost" ]; then echo "connection reset" >&2; exit 1; fi ;;
  *) exit 2 ;;
esac
"#;

fn git(dir: &Path, args: &[&str]) -> String {
    let o = std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(args).current_dir(dir).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn t0() -> Timestamp {
    "2026-12-29T12:00:00Z".parse().unwrap()
}

/// The chat, as the registry carries it, and this machine as its host.
#[derive(Default)]
struct Chat {
    updates: Mutex<Vec<ChatUpdate>>,
    sent: Mutex<Vec<ChatSend>>,
    asked: Mutex<Vec<Request>>,
    count: Mutex<u64>,
    held: Mutex<Vec<HeldSession>>,
    dir: PathBuf,
}

/// What a tap or a reply on a decision says, sent as the desk's own.
impl rings::Ringer for Chat {
    fn ring(&self, _: &gruntas_client::ring::RingRequest) -> Result<(), Unsent> {
        Ok(())
    }
    fn chat(&self, m: &ChatSend) -> Result<(), Unsent> {
        self.send(m)
    }
}

impl Link for Chat {
    fn updates(&self) -> Result<Vec<ChatUpdate>, String> {
        Ok(self.updates.lock().unwrap().clone())
    }
    fn ack(&self, id: &str) -> Result<(), String> {
        self.updates.lock().unwrap().retain(|u| u.id != id);
        Ok(())
    }
    fn send(&self, m: &ChatSend) -> Result<(), Unsent> {
        // The registry shows a message sent again under its id once.
        let again = |s: &ChatSend| matches!((s, m), (ChatSend::Message { id: a, .. }, ChatSend::Message { id: b, .. }) if a == b);
        let mut sent = self.sent.lock().unwrap();
        if !sent.iter().any(again) {
            sent.push(m.clone());
        }
        Ok(())
    }
    fn flag(&self, _: &AssistantFlag) -> Result<(), String> {
        Ok(())
    }
}

impl Host for Chat {
    fn designated(&self) -> bool {
        true
    }
    fn name(&self) -> String {
        "studio".into()
    }
    fn account(&self) -> Option<String> {
        None
    }
    fn remote(&self) -> Remote {
        Remote::Full
    }
    fn routes_chats(&self) -> bool {
        true
    }
    fn ask(&self, _: &str, _: i64, _: &(dyn Fn() -> Result<(), String> + Sync)) -> HostAnswer {
        HostAnswer::refused("none", "none")
    }
    fn direct(&self, r: Request) -> Decision {
        self.asked.lock().unwrap().push(r);
        fake::sent()
    }
    fn item(&self, u: &ChatUpdate, now: Timestamp) -> Handled {
        let m = Machine { dir: &self.dir, sessions: &self.dir.with_file_name("sessions"), name: "studio", user: "user_1", device: &gruntas_client::e2e::DeviceId([7; 16]) };
        chat::handle(&m, u, self, now)
    }
    fn sessions(&self) -> Option<Vec<HeldSession>> {
        Some(self.held.lock().unwrap().clone())
    }
}

struct World {
    base: PathBuf,
    dir: PathBuf,
    held: Arc<FakeHeld>,
    chat: Chat,
    desk: Mutex<Desk>,
    shipper: Shipper,
    now: Mutex<Timestamp>,
}

impl World {
    /// A machine whose chat-started session is done, its PR opened and shown.
    fn new(name: &str) -> World {
        let base = std::env::temp_dir().join(format!("gruntas-ship-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["clone", "origin.git", "gh/statuses", "gh/runs", "home/daemon", "home/sessions"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let base = base.canonicalize().unwrap();
        let (clone, bare, gh, home) = (base.join("clone"), base.join("origin.git"), base.join("gh"), base.join("home"));
        std::fs::write(home.join("config.json"), r#"{"remote":"full","decide":"any"}"#).unwrap();
        git(&bare, &["init", "-q", "--bare", "-b", "main"]);
        git(&clone, &["init", "-q", "-b", "main"]);
        std::fs::write(clone.join("a.txt"), "a\n").unwrap();
        git(&clone, &["add", "a.txt"]);
        git(&clone, &["commit", "-q", "-m", "one"]);
        git(&clone, &["remote", "add", "origin", MAIN]);
        git(&clone, &["config", &format!("url.{}.insteadOf", bare.display()), MAIN]);
        git(&clone, &["push", "-q", "origin", "main"]);
        git(&clone, &["fetch", "-q", "origin"]);
        let branch = fake::held_session().branch;
        git(&clone, &["checkout", "-q", "-b", &branch]);
        std::fs::write(gh.join("gh"), GH).unwrap();
        std::fs::set_permissions(gh.join("gh"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        std::fs::write(gh.join("bare"), bare.display().to_string()).unwrap();
        std::fs::write(gh.join("branch"), branch).unwrap();
        let dir = home.join("daemon");
        let held = Arc::new(FakeHeld::with(vec![session(SESSION, &clone)]));
        let shipper = shipper(&base, &dir, held.clone());
        let w = World { desk: Mutex::new(Desk::new(dir.clone())), base, chat: Chat { dir: dir.clone(), ..Chat::default() }, dir, held, shipper, now: Mutex::new(t0()) };
        w.commit("fix the login test");
        w.turn_ends();
        w
    }

    /// The daemon started again: nothing kept but what is on disk.
    fn restarted(&mut self) {
        self.shipper = shipper(&self.base, &self.dir, self.held.clone());
        self.desk = Mutex::new(Desk::new(self.dir.clone()));
    }

    fn at(&self, file: &str) -> PathBuf {
        self.base.join("gh").join(file)
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.at(file), text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.at(file)).unwrap_or_default()
    }

    /// `state` posted as the status `signoff` of the branch's head.
    fn signoff(&self, state: &str) {
        self.write(&format!("statuses/{}", self.head()), &format!(r#"[{{"context":"signoff","state":"{state}","target_url":"https://ci.example/1"}}]"#));
    }

    fn head(&self) -> String {
        git(&self.base.join("clone"), &["rev-parse", "HEAD"])
    }

    fn commit(&self, subject: &str) {
        let clone = self.base.join("clone");
        std::fs::write(clone.join(subject.replace(' ', "-")), subject).unwrap();
        git(&clone, &["add", "-A"]);
        git(&clone, &["commit", "-q", "-m", subject]);
    }

    /// The session's turn ends done, as the daemon has it: its PR opened or
    /// updated, then said.
    fn turn_ends(&self) {
        let held = self.held.get(SESSION).unwrap();
        let ended = SessionEnded { session: SESSION.into(), branch: held.branch.clone(), changed: true, end: End::Done, reason: None, id: Some(gruntas_store::new_id()) };
        let pr = GhPrOpener::with_gh(self.at("gh")).open(&ended, &held);
        assert_eq!(pr, Pr::Opened { url: PR.into() });
        self.report(Outcome { ended, pr });
    }

    fn report(&self, o: Outcome) {
        let held: Arc<dyn HeldSessions> = self.held.clone();
        Reporter::new(held, Arc::new(Tell { dir: self.dir.clone(), forward: None })).routing_chats(self.dir.clone()).report(&o);
    }

    fn now(&self) -> Timestamp {
        *self.now.lock().unwrap()
    }

    fn later(&self, secs: i64) {
        *self.now.lock().unwrap() += SignedDuration::from_secs(secs);
    }

    fn update(&self, input: ChatInput) {
        let mut n = self.chat.count.lock().unwrap();
        *n += 1;
        self.chat.updates.lock().unwrap().push(ChatUpdate { id: format!("00000000-0000-4000-8000-{n:012}"), at: self.now().to_string(), input });
    }

    fn typed(&self, text: &str) {
        self.update(ChatInput::Text { message: 100, text: text.into() });
    }

    fn reply(&self, to: &ChatSend, text: &str) {
        let ChatSend::Message { item, .. } = to else { panic!("a message") };
        self.update(ChatInput::Reply { message: 101, to: 1, text: text.into(), item: item.clone(), quoted: None });
    }

    fn press(&self, on: &ChatSend, label: &str) {
        let ChatSend::Message { item: Some(item), buttons, .. } = on else { panic!("a message with an item: {on:?}") };
        let reference = buttons.iter().find_map(|b| matches!(b, Button::Press { text, .. } if text == label).then(|| b.clone())).unwrap_or_else(|| panic!("{label}: {on:?}"));
        let Button::Press { reference, .. } = reference else { unreachable!() };
        self.update(ChatInput::Button { to: 1, reference, item: item.clone() });
    }

    /// The chat's desk, the ship, then what they said sent: the messages
    /// that came, and the edits.
    fn pass(&self) -> Vec<ChatSend> {
        self.desk.lock().unwrap().pass(&self.chat, &self.chat, self.now());
        self.shipper.tick(self.now()).unwrap();
        self.desk.lock().unwrap().pass(&self.chat, &self.chat, self.now());
        std::mem::take(&mut *self.chat.sent.lock().unwrap()).into_iter().filter(|m| !matches!(m, ChatSend::Pin { .. } | ChatSend::Typing) && !text(m).contains("need you ·")).collect()
    }

    /// `pass`: the one new message.
    fn one(&self) -> ChatSend {
        let mut new = self.messages();
        assert_eq!(new.len(), 1, "{new:#?}");
        new.remove(0)
    }

    fn messages(&self) -> Vec<ChatSend> {
        self.pass().into_iter().filter(|m| matches!(m, ChatSend::Message { .. })).collect()
    }

    /// Asked to ship, and the approval's one message.
    fn ask(&self) -> ChatSend {
        self.pass();
        self.typed("ship it");
        let card = self.one();
        assert!(text(&card).contains("Ship PR #7"), "{card:?}");
        card
    }

    /// The person's answer to `card` with Face ID, or at a terminal.
    fn answer(&self, card: &ChatSend, option: &str) {
        self.decide(&decision(card), Choice::Option(option.into()), From { role: None, kind: OriginKind::Person, session_id: None, device: None, attendance: None, via: None }).unwrap();
    }

    fn decide(&self, id: &str, choice: Choice, origin: From) -> Result<(), String> {
        let request = DecideRequest { decision: id.into(), choice, origin, approval: None };
        lists::answer(&self.dir, &self.base.join("home/sessions"), "user_1", "device-1", &request, self.now()).unwrap().map(drop).map_err(|r| r.to_string())
    }

    fn state(&self, id: &str) -> Option<DecisionState> {
        Store::read(&self.dir, self.now()).unwrap().decision(id).map(|d| d.state)
    }

    fn merges(&self) -> Vec<String> {
        self.read("merges").lines().map(String::from).collect()
    }

    fn set_check(&self, command: &str) {
        ShipChecks::new(&self.base.join("home")).set(&self.base.join("clone"), command, AtTerminal::confirm(true, true, false).unwrap()).unwrap();
    }

    /// Passes until the check command run on its own thread is seen over.
    fn until_said(&self) -> Vec<ChatSend> {
        for _ in 0..600 {
            let said = self.messages();
            if !said.is_empty() {
                return said;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("nothing was said")
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn session(id: &str, clone: &Path) -> HeldSession {
    HeldSession { session: id.into(), worktree: clone.display().to_string(), origin: Some(Origin::Chat { chat: "telegram".into(), message: 10 }), state: SessionState::Idle, ..fake::held_session() }
}

fn shipper(base: &Path, dir: &Path, held: Arc<FakeHeld>) -> Shipper {
    let (home, clone) = (base.join("home"), base.join("clone"));
    let run = {
        let home = home.clone();
        Arc::new(move |job: &Job| job.run(&home, &Default::default()))
    };
    Shipper::new(dir.to_path_buf(), held, Gh::with_gh(base.join("gh/gh")), ShipChecks::new(&home), Box::new(move |_| Some(clone.clone())), run)
}

fn text(m: &ChatSend) -> &str {
    match m {
        ChatSend::Message { text, .. } | ChatSend::Edit { text, .. } => text,
        _ => "",
    }
}

fn labels(m: &ChatSend) -> Vec<&str> {
    let (ChatSend::Message { buttons, .. } | ChatSend::Edit { buttons, .. }) = m else { return Vec::new() };
    buttons.iter().map(|b| match b { Button::Press { text, .. } | Button::FaceId { text, .. } => text.as_str() }).collect()
}

fn decision(card: &ChatSend) -> String {
    match card {
        ChatSend::Message { item: Some(ChatItem::Decision { decision }), .. } => decision.clone(),
        m => panic!("{m:?}"),
    }
}

/// OC12, end to end: the session is done, its PR is ready to ship; "ship it"
/// asks for Face ID on one message that says what is merged; approved, it is
/// merged once, exactly that commit, and said once with its link. Nothing of
/// it reaches the session.
#[test]
fn oc12_ship_it_in_the_chat_merges_the_pr_once_it_is_approved() {
    let w = World::new("end-to-end");
    w.signoff("success");
    let done = w.one();
    assert_eq!(text(&done), format!("✓ PR ready · Fix the login test · gruntas\n{PR}"));
    assert_eq!(labels(&done), ["Ship", "Follow up"]);
    w.typed("ship it");
    let card = w.one();
    let head = w.head();
    for say in ["Ship PR #7 \"Fix the login test\" into main of gruntas/gruntas?", "3 files change, +120 −8", &format!("Head commit {}", &head[..12]), "Checks: signoff must pass", "Face ID"] {
        assert!(text(&card).contains(say), "{say}: {}", text(&card));
    }
    assert!(!text(&card).contains("since it was first shown"), "{}", text(&card));
    let ChatSend::Message { buttons, .. } = &card else { panic!() };
    assert!(matches!(&buttons[..], [Button::FaceId { .. }]), "Face ID, and no tap: {buttons:?}");
    w.later(30);
    assert!(w.pass().is_empty() && w.merges().is_empty(), "asked once, and nothing merged");
    w.answer(&card, "a");
    let said = w.pass();
    assert_eq!(w.merges(), [format!("{head} --merge main")]);
    assert!(matches!(&said[0], ChatSend::Edit { .. }) && text(&said[0]).ends_with("Approved. Shipping") && labels(&said[0]).is_empty(), "{said:?}");
    assert_eq!((said.len(), text(&said[1])), (2, format!("Merged · Fix the login test · gruntas\nPR #7 is in main\n{PR}").as_str()));
    assert_eq!(w.state(&decision(&card)), Some(DecisionState::Applied));
    for _ in 0..3 {
        w.later(60);
        assert!(w.pass().is_empty(), "said once");
    }
    assert_eq!(w.merges().len(), 1);
    assert!(w.chat.asked.lock().unwrap().is_empty(), "nothing was sent to the session");
    let log = w.read("gh.log");
    for never in ["--admin", "--auto", "--force", "--delete-branch", "-X", "PUT"] {
        assert!(!log.contains(never), "{never}: {log}");
    }
    // Asked again, it is merged already, and nothing more is done.
    w.typed("ship it");
    assert_eq!(text(&w.one()), "No PR is ready to ship");
    w.typed("nothing was released");
    let lately = w.one();
    assert!(text(&lately).starts_with("Merged · ") && text(&lately).contains(PR) && labels(&lately).is_empty(), "{lately:?}");
}

/// OC12: [Ship] pressed, a reply to the PR's message, and the ways to say it
/// each ask; none is ever sent to the session, and pressed twice it asks
/// once.
#[test]
fn oc12_every_way_to_ask_asks_and_none_reaches_the_session() {
    let w = World::new("ways");
    w.signoff("success");
    let done = w.one();
    w.press(&done, "Ship");
    w.press(&done, "Ship");
    let first = w.one();
    assert!(text(&first).contains("Ship PR #7"));
    // Asked anew a while later: the one before it is no longer open.
    for (i, say) in ["merge it", "Looks good. Land it!", "ship PR 7"].into_iter().enumerate() {
        w.later(120);
        if i == 0 { w.reply(&done, say) } else { w.typed(say) }
        let said = w.pass();
        assert_eq!(said.iter().filter(|m| matches!(m, ChatSend::Message { .. })).count(), 1, "{say}: {said:?}");
        assert!(said.iter().any(|m| matches!(m, ChatSend::Edit { .. }) && text(m).ends_with("Asked again below")), "{say}: {said:?}");
    }
    assert_eq!(w.state(&decision(&first)), Some(DecisionState::Withdrawn));
    assert!(w.chat.asked.lock().unwrap().is_empty() && w.merges().is_empty());
    // Work that only uses the word is work.
    w.typed("ship the new header");
    w.reply(&done, "merge the two login forms");
    w.pass();
    let asked: Vec<String> = w.chat.asked.lock().unwrap().iter().map(|r| r.sentence.clone()).collect();
    assert_eq!(asked, ["ship the new header", "merge the two login forms"]);
}

/// OC12: no tap, typed word, assistant, rule or agent approves it, whatever
/// the machine's `decide` setting; nor does a decision an agent opened under
/// the same name; nor a person's words, or their no.
#[test]
fn oc12_only_a_persons_own_answer_approves() {
    let w = World::new("who");
    w.signoff("success");
    let card = w.ask();
    let id = decision(&card);
    // The chat's: a press of an option no button offers, and words.
    w.update(ChatInput::Button { to: 1, reference: "option:a".into(), item: ChatItem::Decision { decision: id.clone() } });
    w.reply(&card, "yes");
    w.reply(&card, "ship it");
    let said = w.messages();
    assert!(said.len() == 3 && said.iter().all(|m| text(m).contains("takes Face ID")), "{said:?}");
    let agent = |role| From { role, kind: OriginKind::Agent, session_id: Some(OTHER.into()), device: None, attendance: None, via: None };
    let person = From { kind: OriginKind::Person, session_id: None, ..agent(None) };
    let yes = || Choice::Option("a".into());
    assert!(w.decide(&id, yes(), agent(None)).unwrap_err().contains("only a person"));
    assert!(w.decide(&id, yes(), From { role: Some(OriginRole::Assistant), ..person.clone() }).unwrap_err().contains("only a person"));
    assert!(w.decide(&id, Choice::Text("Ship it".into()), person.clone()).unwrap_err().contains("never in words"));
    // Under the check in `lists`: the store takes none of them either.
    let by = |kind, role| gruntas_client::lists::Answerer { user: "u".into(), device: "d".into(), kind, session: None, via: None, role };
    for by in [by(OriginKind::Agent, None), by(OriginKind::Agent, Some(OriginRole::Assistant)), by(OriginKind::Person, Some(OriginRole::Assistant))] {
        assert!(Store::update(&w.dir, w.now(), |s| s.answer(&id, &yes(), by, w.now()).cloned()).unwrap().is_err());
    }
    // An agent's own decision of the kind, answered yes, approves nothing.
    let other = Store::update(&w.dir, w.now(), |s| {
        s.put("github.com/a/b", "l", Claim { title: "x".into(), reference: None, tasks: vec![], holder: OTHER.into(), started_by: None }, w.now())?;
        s.ask("github.com/a/b", "l", NewDecision { key: "k".into(), kind: Some("ship".into()), question: "Ship PR #7?".into(), options: vec!["Ship it".into(), "Not now".into()], ..NewDecision::default() }, OTHER, w.now(), gruntas_store::new_id).map(|d| d.id.clone())
    });
    w.decide(&other.unwrap().unwrap(), yes(), person).unwrap();
    w.later(60);
    w.pass();
    assert_eq!((w.state(&id), w.merges().len()), (Some(DecisionState::Open), 0));
    // The person's no: nothing merged, said on the card alone.
    w.answer(&card, "b");
    let said = w.pass();
    assert!(said.len() == 1 && text(&said[0]).ends_with("\nNot shipped"), "{said:?}");
    w.later(60);
    assert!(w.pass().is_empty() && w.merges().is_empty());
}

/// OC12: the head approved is the one merged. A branch that moved, before or
/// as it merges, or a target that changed, is asked about again, and the old
/// approval merges nothing; what was added since the PR was first shown is
/// listed.
#[test]
fn oc12_a_branch_that_moved_is_asked_about_again_and_lists_what_was_added() {
    let w = World::new("moved");
    w.signoff("success");
    let card = w.ask();
    w.commit("add a changelog entry");
    w.commit("release 2026.12.38");
    w.turn_ends();
    w.signoff("success");
    w.answer(&card, "a");
    let said = w.messages();
    let again = said.iter().find(|m| text(m).contains("Ship PR #7")).unwrap_or_else(|| panic!("{said:?}"));
    for say in ["The branch moved from", "asked again", "Added since it was first shown:", "add a changelog entry", "release 2026.12.38", &w.head()[..12]] {
        assert!(text(again).contains(say), "{say}: {}", text(again));
    }
    assert!(!text(again).contains("fix the login test"), "only what was added: {}", text(again));
    w.later(60);
    assert!(w.messages().is_empty() && w.merges().is_empty());
    // Its target changed.
    w.answer(again, "a");
    w.write("base", "release");
    let retargeted = w.one();
    assert!(text(&retargeted).contains("into release of") && text(&retargeted).contains("Its target changed from main"), "{}", text(&retargeted));
    assert!(w.merges().is_empty());
    w.answer(&retargeted, "a");
    assert!(text(&w.one()).starts_with("Merged · "));
    assert_eq!(w.merges(), [format!("{} --merge release", w.head())]);
}

/// OC12: a PR a gruntas before this one showed is shipped too, with every
/// commit listed, as which were seen is not known.
#[test]
fn oc12_a_pr_shown_before_this_lists_every_commit() {
    let w = World::new("before");
    w.signoff("success");
    w.pass();
    std::fs::remove_file(w.dir.join(ship::FILE)).unwrap();
    w.typed("ship it");
    let card = w.one();
    assert!(text(&card).contains("Its commits:") && text(&card).contains("fix the login test"), "{}", text(&card));
}

/// OC12: checks that run are waited for, said once past a minute; one that
/// failed is named, with one button that sends it to the session, once.
#[test]
fn oc12_running_checks_are_waited_for_and_a_failed_one_goes_to_the_session() {
    let w = World::new("checks");
    w.signoff("pending");
    let card = w.ask();
    w.answer(&card, "a");
    assert!(w.messages().is_empty(), "nothing said in the first minute");
    w.later(61);
    let waits = w.one();
    assert!(text(&waits).starts_with("Shipping · Fix the login test") && text(&waits).contains("Waiting for signoff") && labels(&waits).is_empty(), "{waits:?}");
    w.typed("why isn't it merged?");
    assert!(text(&w.one()).contains("is on its way: these checks still run: signoff"));
    for _ in 0..3 {
        w.later(60);
        assert!(w.messages().is_empty(), "said once");
    }
    w.signoff("failure");
    w.later(20);
    let failed = w.one();
    assert_eq!(text(&failed), "PR ready · Fix the login test · gruntas\nNot shipped: signoff failed");
    assert_eq!(labels(&failed), ["Send to the session"]);
    assert!(w.merges().is_empty());
    w.press(&failed, "Send to the session");
    w.press(&failed, "Send to the session");
    w.pass();
    let asked = w.chat.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1, "once: {asked:?}");
    assert_eq!(asked[0].reply_to, Some(ReplyTo::Session { session: SESSION.into() }));
    for say in ["signoff failed", "#7", "https://ci.example/1", &w.head()[..12]] {
        assert!(asked[0].sentence.contains(say), "{say}: {}", asked[0].sentence);
    }
}

/// OC12: a missing check with the person's command set runs it on the
/// approved commit, in a checkout of gruntas's own, and merges once it posted
/// its status. What the session left in the clone is not what runs.
#[test]
fn oc12_a_missing_check_runs_the_persons_command_on_the_approved_commit() {
    let w = World::new("command");
    let post = format!(r#"sha=$(git rev-parse HEAD); pwd >> '{0}/ran'; git status --porcelain >> '{0}/dirty'; printf '[{{"context":"signoff","state":"success"}}]' > "{0}/statuses/$sha""#, w.base.join("gh").display());
    w.set_check(&post);
    let card = w.ask();
    assert!(text(&card).contains("run here if missing"), "{}", text(&card));
    assert_eq!(w.read("ran"), "", "nothing runs before the approval");
    std::fs::write(w.base.join("clone/a.txt"), "not what was approved\n").unwrap();
    w.answer(&card, "a");
    let said = w.until_said();
    assert!(text(&said[0]).starts_with("Merged · "), "{said:?}");
    assert_eq!(w.merges(), [format!("{} --merge main", w.head())]);
    let ran = w.read("ran");
    assert_eq!(ran.lines().count(), 1, "once: {ran}");
    assert!(ran.starts_with(&w.base.join("home/ships").display().to_string()), "{ran}");
    assert_eq!(w.read("dirty"), "");
    assert!(!Path::new(ran.trim()).exists(), "its worktree is gone");
}

/// OC12: the command takes one of the machine's build slots, as any build
/// does: while none is free it waits.
#[test]
fn oc12_the_check_waits_for_a_build_slot() {
    use gruntas_harness::builds::{Builds, Memory};
    use gruntas_harness::slots::Pool;
    let w = World::new("slot");
    let ran = w.at("ran");
    let pool = Pool::new(w.base.join("run"), "build-slots", 1);
    let held = pool.try_take().unwrap().expect("the one slot");
    let job = Job { ship: "s1".into(), clone: w.base.join("clone"), repo: "github.com/gruntas/gruntas".into(), oid: w.head(), base: "main".into(), command: format!("touch '{}'", ran.display()) };
    let other = Job { repo: "github.com/someone/else".into(), ..job.clone() };
    assert!(other.run(&w.base.join("home"), &Builds::default()).unwrap_err().contains("another repository"));
    let (home, builds) = (w.base.join("home"), Builds { pool: Some(pool), ..Builds::default() });
    let run = std::thread::spawn(move || job.run(&home, &builds));
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert!(!ran.exists() && !run.is_finished(), "it waits for a slot");
    drop(held);
    // On a machine short of memory it goes on waiting, for that.
    if Memory::now().short().is_none() {
        assert_eq!(run.join().unwrap(), Ok(()));
        assert!(ran.exists());
    }
}

/// OC12: the command that does not pass merges nothing: which check, and its
/// output for the session; one that passes and posts nothing says so. With no
/// command set, the one that sets it, at a terminal.
#[test]
fn oc12_a_check_that_does_not_pass_here_merges_nothing() {
    let w = World::new("no-pass");
    w.set_check("echo 'login test: expected 200, got 500'; exit 3");
    let card = w.ask();
    w.answer(&card, "a");
    let failed = w.until_said().remove(0);
    assert!(text(&failed).ends_with("Not shipped: signoff didn't pass when it ran here"), "{failed:?}");
    w.press(&failed, "Send to the session");
    w.pass();
    assert!(w.chat.asked.lock().unwrap()[0].sentence.contains("expected 200, got 500"));

    w.set_check("true");
    w.later(120);
    let card = w.ask();
    w.answer(&card, "a");
    for _ in 0..100 {
        w.pass();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    w.later(200);
    assert!(text(&w.until_said()[0]).contains("still isn't on GitHub"));

    ShipChecks::new(&w.base.join("home")).unset(&w.base.join("clone")).unwrap();
    w.later(120);
    let card = w.ask();
    w.answer(&card, "a");
    assert!(w.messages().is_empty(), "it may not be reported yet");
    w.later(200);
    let missing = w.messages().pop().unwrap();
    assert!(text(&missing).contains("signoff hasn't run") && text(&missing).ends_with("\ngruntas trust --ship-check '<command>'"), "{missing:?}");
    assert!(w.merges().is_empty());
}

/// OC12: with two PRs it asks which; a press, or a reply with a number, asks
/// to approve that one. One GitHub has closed is no longer in question.
#[test]
fn oc12_with_two_prs_it_asks_which() {
    let w = World::new("two");
    w.signoff("success");
    let other = HeldSession { title: "Calmer hero".into(), ..session(OTHER, &w.base.join("clone")) };
    w.held.put(other.clone());
    let ended = SessionEnded { session: OTHER.into(), branch: other.branch.clone(), changed: true, end: End::Done, reason: None, id: Some("end-2".into()) };
    let which_done = w.one();
    w.report(Outcome { ended, pr: Pr::Opened { url: "https://github.com/gruntas/gruntas/pull/8".into() } });
    w.pass();
    w.typed("ship it");
    let which = w.one();
    assert_eq!(text(&which), "Which one?");
    let mut both = labels(&which);
    both.sort();
    assert_eq!(both, ["#7 Fix the login test · gruntas", "#8 Calmer hero · gruntas"]);
    w.press(&which, "#8 Calmer hero · gruntas");
    assert!(text(&w.one()).contains("Ship PR #8"));
    w.reply(&which, "7");
    assert!(text(&w.one()).contains("Ship PR #7"));
    // Named on the other one's own message, it is the one named.
    w.later(120);
    w.reply(&which_done, "ship #8");
    assert!(text(&w.one()).contains("Ship PR #8"));
    w.typed("ship the hero pr");
    w.later(120);
    assert!(text(&w.one()).contains("Ship PR #8"));
    w.typed("nothing was released");
    let where_ = w.one();
    assert!(text(&where_).contains("none is merged") && labels(&where_).len() == 2, "{where_:?}");
    // A session on another machine: said, and never shipped from here.
    w.write("state", "CLOSED");
    let away = HeldSession { session: "s9".into(), worktree: String::new(), entrance: Entrance::Chat, ..other };
    w.chat.held.lock().unwrap().push(away);
    w.typed("ship it");
    assert_eq!(text(&w.one()), "No PR is ready to ship", "both are closed, and that one's PR isn't known");
    assert!(w.chat.asked.lock().unwrap().is_empty() && w.merges().is_empty());
}

/// OC12: a daemon that starts again goes on from where the ship was, and
/// merges once: approved and waiting, its check cut short, or the merge done
/// and its answer lost.
#[test]
fn oc12_a_ship_cut_short_goes_on_and_is_never_done_twice() {
    let mut w = World::new("restart");
    w.signoff("pending");
    let card = w.ask();
    w.restarted();
    w.answer(&card, "a");
    assert!(w.messages().is_empty());
    w.restarted();
    w.later(61);
    assert!(text(&w.one()).contains("Waiting for signoff"));
    w.restarted();
    w.later(61);
    assert!(w.messages().is_empty(), "said once, across a restart");
    // The merge happens, its answer never comes, and GitHub can't be asked.
    w.signoff("success");
    w.write("lost", "");
    std::fs::write(w.at("gh"), GH.replace("echo MERGED > \"$d/state\"", "echo MERGED > \"$d/state\"; touch \"$d/down\"")).unwrap();
    w.later(20);
    assert!(w.messages().is_empty());
    assert_eq!(w.merges().len(), 1);
    w.restarted();
    std::fs::remove_file(w.at("down")).unwrap();
    w.later(20);
    assert!(text(&w.one()).starts_with("Merged · "));
    w.restarted();
    w.later(60);
    assert!(w.pass().is_empty());
    assert_eq!(w.merges().len(), 1, "never twice");
}

/// OC12: a reboot empties the lists: the question still open is opened again
/// under the same id, so the button in the chat still answers it, and it is
/// not said twice.
#[test]
fn oc12_a_question_a_reboot_took_is_open_again_and_not_said_twice() {
    let mut w = World::new("reboot");
    w.signoff("success");
    let card = w.ask();
    std::fs::remove_file(w.dir.join("lists.json")).unwrap();
    w.restarted();
    // `said` holds what the registry already showed, as it does.
    w.chat.sent.lock().unwrap().push(card.clone());
    assert_eq!(w.pass(), std::slice::from_ref(&card));
    assert_eq!(w.state(&decision(&card)), Some(DecisionState::Open));
    w.answer(&card, "a");
    assert!(text(&w.one()).starts_with("Merged · "));
}

/// OC12: what gruntas never ships, whatever is approved: a fork's PR, another
/// branch's, a draft, a merge queue's; and what GitHub refuses says why, with
/// protection never bypassed.
#[test]
fn oc12_only_the_sessions_own_pr_ships_and_never_past_a_rule() {
    let w = World::new("never");
    w.signoff("success");
    w.pass();
    for (edit, why) in [
        (r#"s/"isCrossRepository":false/"isCrossRepository":true/"#, "isn't the one gruntas opened"),
        (r#"s/"headRefName":"[^"]*"/"headRefName":"someone-elses"/"#, "isn't the one gruntas opened"),
        (r#"s/"isDraft":false/"isDraft":true/"#, "it is a draft"),
    ] {
        w.write("view", edit);
        w.typed("ship it");
        assert!(text(&w.one()).contains(why), "{why}");
    }
    std::fs::remove_file(w.at("view")).unwrap();
    w.write("rules", r#"[{"type":"merge_queue","parameters":{}}]"#);
    w.typed("ship it");
    assert!(text(&w.one()).contains("merges through a queue"));
    w.write("rules", "[]");
    // Turned into a draft after the approval.
    let card = w.ask();
    w.write("view", r#"s/"isDraft":false/"isDraft":true/"#);
    w.answer(&card, "a");
    assert!(text(&w.one()).contains("it is a draft"));
    std::fs::remove_file(w.at("view")).unwrap();
    for (state, why, button) in [("DIRTY", "it conflicts with main", "Send to the session"), ("BEHIND", "only takes a branch that is up to date", "Send to the session"), ("BLOCKED", "a rule of main on GitHub blocks it", "Ship")] {
        w.write("mergeable", state);
        w.later(120);
        let card = w.ask();
        w.answer(&card, "a");
        let mut said = w.messages();
        if said.is_empty() {
            w.later(200);
            said = w.messages();
        }
        assert!(text(&said[0]).contains(why), "{state}: {said:?}");
        assert_eq!(labels(&said[0]), [button]);
    }
    w.write("mergeable", "CLEAN");
    w.write("refused", "X Pull request gruntas/gruntas#7 is not mergeable: the base branch policy prohibits the merge.");
    w.later(120);
    let card = w.ask();
    w.answer(&card, "a");
    assert!(text(&w.one()).contains("the base branch policy prohibits the merge"));
    // Its session is no longer held here.
    w.later(120);
    let card = w.ask();
    std::fs::remove_file(w.at("refused")).unwrap();
    w.held.remove(SESSION);
    w.answer(&card, "a");
    assert!(text(&w.one()).contains("no longer kept here"));
    assert!(w.merges().is_empty());
    assert!(!w.read("gh.log").contains("--admin"));
}

/// OC12: a message about delivery on an open PR answers where it stands, with
/// [Ship], and never reaches the session; with no PR it goes on as before.
#[test]
fn oc12_a_message_about_delivery_says_where_the_pr_stands() {
    let w = World::new("delivery");
    let done = w.one();
    for say in ["It's not done. Nothing was released", "why isn't it merged?"] {
        w.typed(say);
        let m = w.one();
        assert_eq!(text(&m), format!("PR ready · Fix the login test · gruntas\nPR #7 is open, and not merged: it still needs signoff\n{PR}"), "{say}");
        assert_eq!(labels(&m), ["Ship"]);
    }
    w.signoff("success");
    w.reply(&done, "nothing was released");
    let m = w.one();
    assert!(text(&m).contains("its checks pass"), "{m:?}");
    assert!(w.chat.asked.lock().unwrap().is_empty(), "nothing of it is work");
    w.press(&m, "Ship");
    assert!(text(&w.one()).contains("Ship PR #7"));
    // A reply that is work goes to the session, on this message too.
    w.reply(&m, "also cover the logout path");
    w.pass();
    let asked = w.chat.asked.lock().unwrap().clone();
    assert_eq!((asked.len(), asked[0].sentence.as_str(), asked[0].reply_to.clone()), (1, "also cover the logout path", Some(ReplyTo::Session { session: SESSION.into() })));
    // Merged on GitHub by someone: said, not shipped again.
    w.write("state", "MERGED");
    w.typed("why isn't it merged?");
    let m = w.one();
    assert!(text(&m).starts_with("Merged · ") && labels(&m).is_empty(), "{m:?}");
    // With no PR it is not this one's: the action's, as before.
    std::fs::remove_file(w.dir.join(ship::FILE)).unwrap();
    std::fs::remove_file(w.dir.join("chat-lines.json")).unwrap();
    w.typed("nothing was released");
    w.pass();
    assert_eq!(w.chat.asked.lock().unwrap().len(), 2);
}

/// OC12: GitHub not answering is waited out, and says so once when it does
/// not come back; no sign-in names the one command.
#[test]
fn oc12_github_away_is_waited_out_and_no_sign_in_says_its_fix() {
    let w = World::new("away");
    w.signoff("success");
    let card = w.ask();
    w.write("down", "");
    w.answer(&card, "a");
    assert!(w.messages().is_empty());
    w.later(60);
    assert!(w.messages().is_empty());
    std::fs::remove_file(w.at("down")).unwrap();
    w.later(20);
    assert!(text(&w.one()).starts_with("Merged · "), "it came back");

    let w = World::new("signed-out");
    w.pass();
    std::fs::write(w.at("gh"), "#!/bin/sh\necho 'To get started with GitHub CLI, please run:  gh auth login' >&2\nexit 4\n").unwrap();
    w.typed("ship it");
    let m = w.one();
    assert!(text(&m).ends_with("\ngh auth login --hostname github.com") && text(&m).starts_with("PR ready · "), "{m:?}");
}

/// OC12: the question is said by the ship alone: the watch of the lists,
/// which rings for a decision opened, rings nothing more for it, nor for its
/// list's end.
#[test]
fn oc12_a_ship_is_not_rung_a_second_time() {
    struct Rung(Mutex<Vec<ChatSend>>);
    impl rings::Ringer for Rung {
        fn ring(&self, _: &gruntas_client::ring::RingRequest) -> Result<(), Unsent> {
            Ok(())
        }
        fn chat(&self, m: &ChatSend) -> Result<(), Unsent> {
            self.0.lock().unwrap().push(m.clone());
            Ok(())
        }
    }
    let w = World::new("rings");
    w.signoff("success");
    let me = gruntas_client::e2e::DeviceId([7; 16]);
    let rung = Rung(Mutex::default());
    let look = || {
        rings::observe(&w.dir, &[], None, &me, false, w.now()).unwrap();
        rings::flush(&w.dir, &rung, "studio", &me, w.now()).unwrap();
    };
    look();
    let card = w.ask();
    w.later(5);
    look();
    w.answer(&card, "a");
    w.pass();
    w.later(5);
    look();
    let rung = rung.0.lock().unwrap();
    assert!(rung.is_empty(), "{rung:?}");
}
