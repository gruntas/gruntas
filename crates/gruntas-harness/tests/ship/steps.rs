//! The steps after a merge (OC13), over the same machine, chat and fake `gh`
//! as the ship's own tests. A step is a shell line that leaves a mark beside
//! the fake `gh`: nothing is released or deployed.

use super::*;

/// A line that keeps, in `gh/<name>`, the commit it runs on.
fn mark(w: &World, name: &str) -> String {
    format!("git rev-parse HEAD >> '{}'", w.at(name).display())
}

/// A line that waits for `file`, and for no longer than its directory is
/// there: a test that fails leaves nothing running.
fn until(file: &Path) -> String {
    format!("while [ -d '{}' ] && [ ! -f '{}' ]; do sleep 0.05; done", file.parent().unwrap().display(), file.display())
}

fn title(m: &ChatSend) -> &str {
    text(m).lines().next().unwrap_or_default()
}

impl World {
    fn set_step(&self, name: &str, command: &str) {
        ShipChecks::new(&self.base.join("home")).set_step(&self.base.join("clone"), name, command, AtTerminal::confirm(true, true, false).unwrap()).unwrap();
    }

    /// The session's PR shipped: the message that says it merged.
    fn merged(&self) -> ChatSend {
        self.signoff("success");
        let card = self.ask();
        self.answer(&card, "a");
        let m = self.one();
        assert!(text(&m).starts_with("Merged · "), "{m:?}");
        m
    }

    /// `main` on GitHub.
    fn main(&self) -> String {
        git(&self.base.join("origin.git"), &["rev-parse", "main"])
    }

    /// Something else merged on GitHub, in one commit.
    fn squashed(&self, subject: &str) -> String {
        let bare = self.base.join("origin.git");
        let new = git(&bare, &["commit-tree", "main^{tree}", "-p", "main", "-m", subject]);
        git(&bare, &["update-ref", "refs/heads/main", &new]);
        new
    }

    /// The step `name` asked for by its name: its approval's message.
    fn ask_for(&self, name: &str) -> ChatSend {
        self.typed(name);
        let card = self.one();
        assert!(text(&card).contains(&format!("Run {name} for gruntas/gruntas at commit ")), "{card:?}");
        card
    }

    /// Passes until a message starts with `with`: all that was said by then.
    fn until(&self, with: &str) -> Vec<ChatSend> {
        let mut said = Vec::new();
        for _ in 0..600 {
            said.extend(self.messages());
            if said.iter().any(|m| text(m).starts_with(with)) {
                return said;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("{with:?} was never said: {said:#?}")
    }

    /// Nothing said for a while, long enough for a step to be checked out
    /// and to run.
    fn quiet(&self) {
        for _ in 0..12 {
            self.later(15);
            std::thread::sleep(std::time::Duration::from_millis(150));
            let said = self.messages();
            assert!(said.is_empty(), "{said:#?}");
        }
    }
}

/// OC13, end to end: a message, its PR, "ship it" with Face ID, then [Deploy]
/// on the message that says it merged, with a Face ID of its own. It runs
/// once, on the approved commit of the default branch, in a clean checkout of
/// its own, and is said to start once and to end once. Nothing of it reaches
/// the session.
#[test]
fn oc13_message_pr_ship_deploy() {
    let w = World::new("steps-end-to-end");
    let gh = w.at("").display().to_string();
    w.set_step("deploy", &format!("{}; pwd >> '{gh}/where'; id -u >> '{gh}/who'; git status --porcelain >> '{gh}/dirty'", mark(&w, "deployed")));
    w.set_step("release", &mark(&w, "released"));
    w.pass();
    // The message, sent to the session, and its PR once it is done.
    w.typed("also cover the logout path");
    w.pass();
    assert_eq!(std::mem::take(&mut *w.chat.asked.lock().unwrap()).len(), 1);
    w.commit("cover the logout path");
    w.turn_ends();
    assert!(text(&w.one()).starts_with("✓ PR ready"));
    let merged = w.merged();
    assert_eq!(labels(&merged), ["Deploy", "Release"], "a button for each step");
    w.press(&merged, "Deploy");
    let card = w.one();
    let main = w.main();
    for say in [&format!("Run deploy for gruntas/gruntas at commit {}?", &main[..12]), "of main: #7 Fix the login test", "what was merged since isn't known", "It does not run until you approve it with Face ID"] {
        assert!(text(&card).contains(say), "{say}: {}", text(&card));
    }
    let ChatSend::Message { buttons, .. } = &card else { panic!() };
    assert!(matches!(&buttons[..], [Button::FaceId { .. }]), "Face ID, and no tap: {buttons:?}");
    w.quiet();
    assert_eq!(w.read("deployed"), "", "nothing runs before the approval");
    std::fs::write(w.base.join("clone/a.txt"), "not what was approved\n").unwrap();
    w.answer(&card, "a");
    let said = w.until("Deploy done");
    let on = format!("Commit {} of main", &main[..12]);
    assert_eq!(said.iter().map(text).collect::<Vec<_>>(), [format!("Deploy started · gruntas/gruntas\n{on}"), format!("Deploy done · gruntas/gruntas\n{on}, in under a minute")]);
    w.quiet();
    assert_eq!(w.read("deployed"), format!("{main}\n"), "once, on the approved commit");
    assert_eq!((w.read("dirty").as_str(), w.read("released").as_str()), ("", ""));
    assert_eq!(w.read("who").trim(), unsafe { libc::getuid() }.to_string(), "as the person");
    let at = w.read("where");
    assert!(at.starts_with(&w.base.join("home/ships").display().to_string()) && !Path::new(at.trim()).exists(), "{at}");
    assert_eq!(w.state(&decision(&card)), Some(DecisionState::Applied));
    assert!(w.chat.asked.lock().unwrap().is_empty(), "nothing was sent to the session");
    // Where the delivery stands says it.
    w.typed("why isn't it deployed?");
    let m = w.one();
    assert!(text(&m).contains(&format!("Deploy last ended well on 2026-12-29, on commit {}", &main[..12])) && text(&m).contains("Release has not ended well from here yet"), "{m:?}");
    assert_eq!(labels(&m), ["Deploy", "Release"]);
}

/// OC13: the button, "deploy it", "release it" and a step's own name, written
/// or in a reply, ask for the same, once; none reaches the session. A step
/// nobody set is said, with how to set it.
#[test]
fn oc13_every_way_to_ask_for_a_step_asks() {
    let w = World::new("steps-ways");
    for name in ["deploy", "release", "docs-site"] {
        w.set_step(name, &mark(&w, name));
    }
    w.pass();
    let merged = w.merged();
    let asks = |m: &ChatSend, step: &str| assert!(text(m).starts_with(&format!("**Run {step} for gruntas/gruntas at commit ")), "{step}: {m:?}");
    for (say, step) in [("deploy it", "deploy"), ("ok, release it please", "release"), ("docs-site", "docs-site"), ("Run the docs site", "docs-site"), ("deploy gruntas", "deploy"), ("release #7", "release")] {
        w.later(120);
        w.typed(say);
        asks(&w.one(), step);
        w.later(120);
        w.reply(&merged, say);
        asks(&w.one(), step);
    }
    // Two asks close together are one.
    w.press(&merged, "Docs-site");
    let card = w.one();
    asks(&card, "docs-site");
    w.press(&merged, "Docs-site");
    assert!(w.messages().is_empty());
    // One not set any more, and one that never was.
    ShipChecks::new(&w.base.join("home")).unset_step(&w.base.join("clone"), "release", AtTerminal::confirm(true, true, false).unwrap()).unwrap();
    w.press(&merged, "Release");
    w.typed("release it");
    for m in w.messages() {
        assert!(text(&m).starts_with("No step called release is set for gruntas/gruntas on this machine") && text(&m).ends_with("gruntas trust --ship-step release='<command>'"), "{m:?}");
        assert_eq!(labels(&m), ["Deploy", "Docs-site"]);
    }
    assert!(w.chat.asked.lock().unwrap().is_empty(), "nothing of it is work");
    // Work that only uses the word is the session's still.
    w.typed("deploy the new header");
    w.pass();
    assert_eq!(w.chat.asked.lock().unwrap().len(), 1);
    for name in ["deploy", "release", "docs-site"] {
        assert_eq!(w.read(name), "", "asking runs nothing");
    }
}

/// OC13: with no step set the merge is said as before, and "deploy it" with
/// nothing delivered here is no business of this one's.
#[test]
fn oc13_with_no_step_nothing_is_offered() {
    let w = World::new("steps-none");
    w.pass();
    let merged = w.merged();
    assert!(labels(&merged).is_empty());
    w.typed("nothing was deployed");
    assert!(text(&w.one()).contains("gruntas does not release or deploy it"));
    w.typed("deploy it");
    assert!(text(&w.one()).starts_with("No step called deploy is set for gruntas/gruntas"));
    assert!(w.chat.asked.lock().unwrap().is_empty());
    std::fs::remove_file(w.dir.join(ship::FILE)).unwrap();
    std::fs::remove_file(w.dir.join("chat-lines.json")).unwrap();
    w.typed("deploy it");
    w.pass();
    assert_eq!(w.chat.asked.lock().unwrap().len(), 1, "as any sentence");
}

/// OC13: only the person's own answer to the decision this daemon opened runs
/// a step: no agent, assistant, rule, typed word, tap or forged press, and no
/// decision opened under the same name.
#[test]
fn oc13_only_a_persons_own_answer_runs_a_step() {
    let w = World::new("steps-answers");
    w.set_step("deploy", &mark(&w, "deployed"));
    w.pass();
    let merged = w.merged();
    w.press(&merged, "Deploy");
    let card = w.one();
    let id = decision(&card);
    let d = Store::read(&w.dir, w.now()).unwrap().decision(&id).unwrap().clone();
    assert!(!d.reversible && ship::is_ship(&d), "{d:?}");
    let yes = || Choice::Option("a".into());
    let from = |kind, role, session: Option<&str>| From { role, kind, session_id: session.map(String::from), device: None, attendance: None, via: None };
    for origin in [from(OriginKind::Agent, None, None), from(OriginKind::Agent, None, Some(SESSION)), from(OriginKind::Agent, None, Some(OTHER)), from(OriginKind::Person, Some(OriginRole::Assistant), None)] {
        assert!(w.decide(&id, yes(), origin.clone()).is_err(), "{origin:?}");
    }
    assert!(w.decide(&id, Choice::Text("run it".into()), from(OriginKind::Person, None, None)).is_err(), "never in words");
    // From the chat: a tap forged for its option, and a yes typed to it.
    w.update(ChatInput::Button { to: 1, reference: "option:a".into(), item: ChatItem::Decision { decision: id.clone() } });
    w.reply(&card, "Run it");
    w.pass();
    assert_eq!(w.state(&id), Some(DecisionState::Open));
    // An agent's own, worded the same and answered by the person, is another.
    Store::update(&w.dir, w.now(), |s| {
        s.put("gruntas", "mine", Claim { title: "x".into(), reference: None, tasks: Vec::new(), holder: SESSION.into(), started_by: None }, w.now())?;
        s.ask("gruntas", "mine", NewDecision { key: "k".into(), kind: Some(ship::STEP_KIND.into()), question: d.question.clone(), context: d.context.clone(), options: vec![ship::RUN.into(), "Not now".into()], reversible: false, ..NewDecision::default() }, SESSION, w.now(), || "00000000-0000-4000-8000-0000000000aa".into()).map(drop)
    })
    .unwrap()
    .unwrap();
    w.decide("00000000-0000-4000-8000-0000000000aa", yes(), from(OriginKind::Person, None, None)).unwrap();
    w.pass();
    w.quiet();
    assert_eq!(w.read("deployed"), "");
    // "Not now" is the end of it.
    w.answer(&card, "b");
    assert!(w.messages().is_empty());
    w.quiet();
    assert_eq!((w.read("deployed").as_str(), w.state(&id)), ("", Some(DecisionState::Applied)));
}

/// OC13: the approval says what was merged since the step last ended well,
/// each merge once and none of what is inside it; a run that failed changes
/// nothing of that.
#[test]
fn oc13_the_approval_says_what_was_merged_since() {
    let w = World::new("steps-since");
    w.set_step("deploy", &format!("{}; test ! -f '{}'", mark(&w, "deployed"), w.at("broken").display()));
    w.pass();
    w.merged();
    let first = w.main();
    w.answer(&w.ask_for("deploy"), "a");
    w.until("Deploy done");
    let card = w.ask_for("deploy");
    assert!(text(&card).contains(&format!("Nothing was merged since it last ended well, on {}", &first[..12])), "{}", text(&card));
    let (one, two) = (w.squashed("Calmer hero (#8)"), w.squashed("Faster build (#9)"));
    let says = |card: &ChatSend| {
        let lines: Vec<&str> = text(card).lines().collect();
        let at = lines.iter().position(|l| *l == format!("Merged since it last ended well, on {}:", &first[..12])).unwrap_or_else(|| panic!("{lines:#?}"));
        assert_eq!(lines[at + 1..at + 3], [format!("{} Faster build (#9)", &two[..7]), format!("{} Calmer hero (#8)", &one[..7])]);
        assert!(lines[at + 3].starts_with("It does not run until"), "{lines:#?}");
    };
    w.write("broken", "");
    let card = w.ask_for("deploy");
    says(&card);
    w.answer(&card, "a");
    let failed = w.until("Deploy failed").pop().unwrap();
    w.press(&failed, "Try again");
    says(&w.one());
    // More than an approval holds is counted, never left out unsaid.
    for i in 0..40 {
        w.squashed(&format!("A change with a title that takes some room, number {i}"));
    }
    let card = w.ask_for("deploy");
    let last = w.main();
    assert!(text(&card).contains(" more, all at https://github.com/gruntas/gruntas/compare/") && text(&card).contains(&last[..7]), "{}", text(&card));
}

/// OC13: a step runs on the commit approved, whatever is merged after it, as
/// in a fresh clone: no tag or branch a run before left. One the branch no
/// longer has is not run on.
#[test]
fn oc13_it_runs_on_the_approved_commit_as_in_a_fresh_clone() {
    let w = World::new("steps-commit");
    w.set_step("release", &format!("{}; git tag v1 && git branch kept && git tag >> '{}'; git config user.name >> '{}'", mark(&w, "released"), w.at("tags").display(), w.at("name").display()));
    git(&w.base.join("clone"), &["config", "user.name", "Ada"]);
    w.pass();
    w.merged();
    git(&w.base.join("origin.git"), &["tag", "v0", "main"]);
    for n in 1..=2 {
        let card = w.ask_for("release");
        let approved = w.main();
        w.squashed("merged after it was asked");
        w.answer(&card, "a");
        let said = w.until("Release ");
        let said = if said.len() == 1 { [said, w.until("Release done")].concat() } else { said };
        assert_eq!(title(said.last().unwrap()), "Release done · gruntas/gruntas", "{n}: {said:?}");
        assert_eq!(w.read("released").lines().last(), Some(approved.as_str()));
    }
    assert_eq!((w.read("tags").as_str(), w.read("name").as_str()), ("v0\nv1\nv0\nv1\n", "Ada\nAda\n"));
    let card = w.ask_for("release");
    let bare = w.base.join("origin.git");
    git(&bare, &["update-ref", "refs/heads/main", "main~3"]);
    w.answer(&card, "a");
    let m = w.until("Release did not run").pop().unwrap();
    assert!(text(&m).contains("Nothing ran: the approved commit is no longer in main") && labels(&m) == ["Try again"], "{m:?}");
    assert_eq!(w.read("released").lines().count(), 2);
}

/// OC13: one step at a time for a repository, in the order they were
/// approved; one under way is not asked for again.
#[test]
fn oc13_one_step_at_a_time_for_a_repository() {
    let w = World::new("steps-turns");
    let go = w.at("go");
    w.set_step("release", &format!("{}; {}", mark(&w, "released"), until(&go)));
    w.set_step("deploy", &format!("{}; test -f '{}'", mark(&w, "deployed"), go.display()));
    w.pass();
    w.merged();
    let release = w.ask_for("release");
    let deploy = w.ask_for("deploy");
    w.answer(&release, "a");
    w.until("Release started");
    w.answer(&deploy, "a");
    let said = w.pass();
    assert!(matches!(&said[..], [ChatSend::Edit { .. }]) && text(&said[0]).ends_with("Approved. It runs once release is over"), "{said:?}");
    w.typed("release it");
    assert!(text(&w.one()).starts_with("Release is under way"));
    assert!(gruntas_harness::sync::commands::in_flight() >= 1, "no upgrade restarts the daemon under it");
    w.quiet();
    assert_eq!(w.read("deployed"), "", "it waits");
    std::fs::write(&go, "").unwrap();
    let said = w.until("Deploy done");
    assert_eq!(said.iter().map(title).collect::<Vec<_>>(), ["Release done · gruntas/gruntas", "Deploy started · gruntas/gruntas", "Deploy done · gruntas/gruntas"]);
    assert_eq!((w.read("released").lines().count(), w.read("deployed").lines().count()), (1, 1));
}

/// OC13: a daemon that starts again runs nothing twice for one approval: one
/// that still runs is followed to its end, one that ended meanwhile is said,
/// one that was killed is said so, and one cut short before it began did not
/// run.
#[test]
fn oc13_a_restart_never_runs_a_step_twice() {
    let mut w = World::new("steps-restart");
    let go = w.at("go");
    w.set_step("deploy", &format!("{}; echo $$ > '{}'; {}; echo out; exit 4", mark(&w, "deployed"), w.at("pid").display(), until(&go)));
    w.pass();
    w.merged();
    let card = w.ask_for("deploy");
    w.restarted();
    w.answer(&card, "a");
    w.until("Deploy started");
    w.restarted();
    w.quiet();
    std::fs::write(&go, "").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    w.restarted();
    let failed = w.one();
    assert!(title(&failed).starts_with("Deploy failed") && text(&failed).ends_with("Exit code 4\nout"), "it still wrote what it had to: {failed:?}");
    w.restarted();
    w.quiet();
    assert_eq!(w.read("deployed").lines().count(), 1);
    // Killed with the machine.
    std::fs::remove_file(&go).unwrap();
    w.answer(&w.ask_for("deploy"), "a");
    w.until("Deploy started");
    while w.read("pid").is_empty() || w.read("deployed").lines().count() < 2 {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let run = std::fs::read_dir(w.base.join("home/ships/runs")).unwrap().next().unwrap().unwrap().path();
    let leader: i32 = std::fs::read_to_string(run.join("pid")).unwrap().parse().unwrap();
    unsafe { libc::kill(-leader, libc::SIGKILL) };
    w.restarted();
    let m = w.until("Deploy failed").pop().unwrap();
    assert!(text(&m).contains("how far it got isn't known") && labels(&m) == ["Try again"], "{m:?}");
    // Cut short between what is kept and the start.
    w.answer(&w.ask_for("deploy"), "a");
    w.until("Deploy started");
    let file = w.dir.join(ship::FILE);
    let kept = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&go, "").unwrap();
    w.until("Deploy failed");
    std::fs::write(&file, kept).unwrap();
    w.restarted();
    let m = w.one();
    assert!(title(&m).starts_with("Deploy did not run") && text(&m).contains("gruntas restarted just before it"), "{m:?}");
    w.quiet();
    assert_eq!(w.read("deployed").lines().count(), 3, "once for each approval");
}

/// OC13: that a step starts is kept before it does: while it can't be, the
/// step waits, so no daemon after this one takes it for one not started.
#[test]
fn oc13_a_step_never_starts_before_that_is_kept() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::getuid() } == 0 {
        return; // Root writes anywhere.
    }
    let w = World::new("steps-kept");
    w.set_step("deploy", &mark(&w, "deployed"));
    w.pass();
    w.merged();
    w.answer(&w.ask_for("deploy"), "a");
    w.pass();
    let writes = |mode| std::fs::set_permissions(&w.dir, std::fs::Permissions::from_mode(mode)).unwrap();
    writes(0o500);
    let ready = (0..600).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        w.shipper.tick(w.now()).is_err()
    });
    let again = w.shipper.tick(w.now()).is_err();
    std::thread::sleep(std::time::Duration::from_millis(500));
    writes(0o700);
    assert!(ready && again, "it was ready to start");
    assert_eq!(w.read("deployed"), "", "nothing started");
    w.until("Deploy done");
    assert_eq!(w.read("deployed").lines().count(), 1);
}

/// OC13: a failure says its last lines, with known secrets taken out, and
/// [Try again], which asks for Face ID again.
#[test]
fn oc13_a_failure_says_its_last_lines_and_asks_again() {
    let w = World::new("steps-fails");
    let secret = format!("ghp_{}", "a1B2".repeat(9));
    w.set_step("deploy", &format!("{}; for i in $(seq 40); do echo line $i; done; echo 'token {secret}'; printf '\\033[31mno such host\\033[0m\\n' >&2; exit 7", mark(&w, "deployed")));
    w.pass();
    w.merged();
    w.answer(&w.ask_for("deploy"), "a");
    let said = w.until("Deploy failed");
    assert_eq!(said.iter().map(title).collect::<Vec<_>>(), ["Deploy started · gruntas/gruntas", "Deploy failed · gruntas/gruntas"]);
    let failed = &said[1];
    assert!(text(failed).contains(". Exit code 7\n") && text(failed).ends_with("\nno such host"), "{}", text(failed));
    assert!(!text(failed).contains(&secret) && text(failed).contains("[redacted: "), "{}", text(failed));
    assert!(text(failed).contains("line 40") && !text(failed).contains("line 20\n"), "the last ones: {}", text(failed));
    assert_eq!(labels(failed), ["Try again"]);
    w.quiet();
    w.press(failed, "Try again");
    let card = w.one();
    assert!(text(&card).contains("Run deploy for gruntas/gruntas"), "{card:?}");
    w.quiet();
    assert_eq!(w.read("deployed").lines().count(), 1, "it asks, and runs nothing by itself");
    assert!(!w.base.join("home/ships/runs").read_dir().unwrap().any(|_| true), "its output is not kept");
}

/// OC13: a step that prints the link of the workflow run it started ends when
/// that run does; until then no other step of the repository starts.
#[test]
fn oc13_a_step_that_starts_a_workflow_ends_with_it() {
    let mut w = World::new("steps-workflow");
    let link = "https://github.com/gruntas/gruntas/actions/runs/42";
    w.set_step("release", &format!("{}; echo see https://github.com/gruntas/gruntas/actions/runs/1 first; echo '{link}'; echo bye", mark(&w, "released")));
    w.set_step("deploy", &mark(&w, "deployed"));
    w.pass();
    w.merged();
    w.answer(&w.ask_for("release"), "a");
    w.until("Release started");
    let edited = (0..200).find_map(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        w.pass().into_iter().find(|m| matches!(m, ChatSend::Edit { .. }))
    });
    assert!(edited.as_ref().is_some_and(|m| text(m).ends_with(&format!("It goes on at GitHub:\n{link}"))), "{edited:?}");
    w.answer(&w.ask_for("deploy"), "a");
    w.quiet();
    w.restarted();
    w.quiet();
    assert!(w.read("gh.log").contains("repos/gruntas/gruntas/actions/runs/42") && !w.read("gh.log").contains("runs/1\n"));
    w.write("run", r#"{"status":"completed","conclusion":"failure"}"#);
    w.later(20);
    let failed = w.until("Release failed").into_iter().find(|m| title(m).starts_with("Release failed")).unwrap();
    assert!(text(&failed).ends_with(&format!("Its run on GitHub ended in failure\n{link}")) && labels(&failed) == ["Try again"], "{failed:?}");
    w.until("Deploy done");
    w.write("run", r#"{"status":"completed","conclusion":"success"}"#);
    w.press(&failed, "Try again");
    w.answer(&w.one(), "a");
    let done = w.until("Release done").pop().unwrap();
    assert!(text(&done).ends_with(link), "{done:?}");
    assert_eq!(w.read("released").lines().count(), 2);
}

/// OC13: what is run is the command that was asked about, in a clone still
/// trusted: changed, taken back or no longer trusted since, nothing runs. Nor
/// for an approval that waited too long, and a command that never ends is
/// stopped.
#[test]
fn oc13_a_step_changed_since_it_was_asked_about_does_not_run() {
    let mut w = World::new("steps-changed");
    w.set_step("deploy", &mark(&w, "deployed"));
    w.pass();
    w.merged();
    let not_run = |w: &World, why: &str| {
        let m = w.one();
        assert!(title(&m).starts_with("Deploy did not run") && text(&m).contains(why), "{m:?}");
    };
    let card = w.ask_for("deploy");
    w.set_step("deploy", "exit 0");
    w.answer(&card, "a");
    not_run(&w, "its command was changed after you were asked");
    let card = w.ask_for("deploy");
    w.shipper.trusted = Box::new(|_| false);
    w.answer(&card, "a");
    not_run(&w, "it is no longer set on this machine");
    w.typed("deploy it");
    assert!(text(&w.one()).starts_with("No step called deploy is set"), "nor asked for");
    w.shipper.trusted = Box::new(|_| true);
    w.set_step("release", "sleep 60");
    w.set_step("deploy", &mark(&w, "deployed"));
    let (release, deploy) = (w.ask_for("release"), w.ask_for("deploy"));
    w.answer(&release, "a");
    w.until("Release started");
    w.answer(&deploy, "a");
    w.pass();
    w.later(13 * 3600);
    let said = w.messages();
    assert_eq!(said.iter().map(title).collect::<Vec<_>>(), ["Release failed · gruntas/gruntas", "Deploy did not run · gruntas/gruntas"], "{said:?}");
    assert!(text(&said[0]).contains("It was stopped after 2 h"), "{said:?}");
    assert_eq!(w.read("deployed"), "");
}

/// OC13: "deploy it" while the PR in question is not merged says so, with
/// [Ship]; what is merged already is only a press away. After a merge into
/// another branch than the default one no step is offered.
#[test]
fn oc13_a_pr_not_merged_is_never_taken_for_deployed() {
    let w = World::new("steps-unmerged");
    w.set_step("deploy", &mark(&w, "deployed"));
    let done = w.one();
    w.typed("deploy it");
    let m = w.one();
    assert_eq!(text(&m), format!("PR #7 isn't merged yet, so deploy would run without it\n{PR}"));
    assert_eq!(labels(&m), ["Ship", "Deploy without it"]);
    w.reply(&done, "deploy it");
    assert_eq!(text(&w.one()), text(&m));
    w.press(&m, "Deploy without it");
    let card = w.one();
    assert!(text(&card).contains(&format!("at commit {}?", &w.main()[..12])) && !text(&card).contains("Fix the login test"), "{card:?}");
    assert!(w.chat.asked.lock().unwrap().is_empty());
    w.write("default", "develop");
    assert!(labels(&w.merged()).is_empty(), "main is not what a step runs on");
}

/// OC13: with a step of the same name in two repositories, the one a PR was
/// merged into lately is meant; with neither, it asks which.
#[test]
fn oc13_a_step_two_repositories_have_asks_which() {
    let w = World::new("steps-two");
    let other = w.base.join("cloud");
    std::fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q", "-b", "main"]);
    git(&other, &["remote", "add", "origin", "https://github.com/gruntas/cloud.git"]);
    let terminal = || AtTerminal::confirm(true, true, false).unwrap();
    ShipChecks::new(&w.base.join("home")).set_step(&other, "deploy", "exit 0", terminal()).unwrap();
    w.set_step("deploy", &mark(&w, "deployed"));
    w.pass();
    w.typed("deploy it");
    let which = w.one();
    assert_eq!((text(&which), labels(&which)), ("Which one?", vec!["Deploy gruntas/cloud", "Deploy gruntas/gruntas"]));
    w.press(&which, "Deploy gruntas/cloud");
    assert!(text(&w.one()).contains("Run deploy for gruntas/cloud at commit "));
    w.typed("deploy cloud");
    assert!(w.messages().is_empty(), "just asked");
    w.merged();
    w.typed("deploy it");
    assert!(text(&w.one()).contains("Run deploy for gruntas/gruntas at commit "));
}

/// OC13: what a step leaves running, as one that restarts a server does, goes
/// on once its end was said, however it ended.
#[test]
fn oc13_what_a_step_leaves_running_goes_on() {
    let w = World::new("steps-leaves");
    w.pass();
    w.merged();
    for (code, end) in [(0, "Deploy done"), (3, "Deploy failed")] {
        w.set_step("deploy", &format!("nohup sleep 30 & echo $! > '{}'; exit {code}", w.at("server").display()));
        w.answer(&w.ask_for("deploy"), "a");
        w.until(end);
        assert!(!w.base.join("home/ships/runs").read_dir().unwrap().any(|_| true), "nothing of it is kept");
        std::thread::sleep(std::time::Duration::from_millis(500));
        let server: i32 = w.read("server").trim().parse().unwrap();
        assert_eq!(unsafe { libc::kill(server, libc::SIGKILL) }, 0, "{end}: the server was still running");
    }
}

/// OC13: the link of a workflow's run is found with many lines after it.
#[test]
fn oc13_a_workflows_link_is_found_far_from_the_end() {
    let w = World::new("steps-link");
    let link = "https://github.com/gruntas/gruntas/actions/runs/42";
    w.set_step("release", &format!("printf '\\033[32m{link}\\033[0m\\n'; seq 150"));
    w.pass();
    w.merged();
    w.answer(&w.ask_for("release"), "a");
    w.until("Release started");
    w.quiet();
    w.write("run", r#"{"status":"completed","conclusion":"success"}"#);
    w.later(20);
    assert!(text(w.until("Release done").last().unwrap()).ends_with(link));
}

/// OC13: the steps set in two clones of one repository are all offered, and
/// each runs; one the person no longer trusts offers none of its own.
#[test]
fn oc13_the_steps_of_two_clones_are_all_offered() {
    let mut w = World::new("steps-clones");
    let second = w.base.join("second");
    git(&w.base, &["clone", "-q", &w.base.join("origin.git").display().to_string(), "second"]);
    git(&second, &["remote", "set-url", "origin", MAIN]);
    git(&second, &["config", &format!("url.{}.insteadOf", w.base.join("origin.git").display()), MAIN]);
    w.set_step("release", &mark(&w, "released"));
    let deploy = mark(&w, "deployed");
    ShipChecks::new(&w.base.join("home")).set_step(&second, "deploy", &deploy, AtTerminal::confirm(true, true, false).unwrap()).unwrap();
    w.pass();
    assert_eq!(labels(&w.merged()), ["Release", "Deploy"]);
    for (name, end, kept) in [("deploy", "Deploy done", "deployed"), ("release", "Release done", "released")] {
        w.answer(&w.ask_for(name), "a");
        w.until(end);
        assert_eq!(w.read(kept).lines().count(), 1, "{name}");
    }
    w.shipper.trusted = Box::new(|r| !r.ends_with("second"));
    w.typed("deploy it");
    let m = w.one();
    assert!(text(&m).starts_with("No step called deploy is set") && labels(&m) == ["Release"], "{m:?}");
}

/// OC13: a step set before its clone has an `origin` is known once it has
/// one, with no restart.
#[test]
fn oc13_a_step_set_before_the_origin_is_known_after_it() {
    let w = World::new("steps-origin");
    let clone = w.base.join("clone");
    git(&clone, &["remote", "rename", "origin", "later"]);
    w.set_step("deploy", &mark(&w, "deployed"));
    w.pass();
    git(&clone, &["remote", "rename", "later", "origin"]);
    w.pass();
    assert_eq!(labels(&w.merged()), ["Deploy"]);
}

/// OC13: a repository GitHub doesn't show is called one, and not a PR.
#[test]
fn oc13_a_repository_github_does_not_show_is_called_one() {
    let w = World::new("steps-hidden");
    w.set_step("deploy", &mark(&w, "deployed"));
    w.pass();
    let merged = w.merged();
    w.write("hidden", "");
    w.press(&merged, "Deploy");
    let m = w.one();
    assert!(text(&m).ends_with("Not asked: GitHub doesn't show that repository to this machine's sign-in") && labels(&m) == ["Deploy"], "{m:?}");
}
