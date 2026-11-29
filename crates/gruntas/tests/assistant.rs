//! The assistant at the terminal and in a session (the assistant's spec,
//! D13, D15): `gruntas assistant on|off|move|resume`, `rules`, `ok`,
//! `brief`, `focus`, `decide --brief`, the status line's segment and
//! `/gruntas`. Each test is a later ticket's acceptance criterion, landed
//! ignored by AS01 and named with its ticket (`asNN_`), for that ticket to
//! fill in and un-ignore.

#[cfg(all(feature = "harness", unix))]
#[path = "common/pty.rs"]
mod pty;
#[cfg(all(feature = "harness", unix))]
#[allow(dead_code)]
#[path = "common/device_list.rs"]
mod device_list;

/// AS08's world: the stand-in registry, and three machines of one person's
/// on its device list, each a home of its own that announced its `steer`
/// setting (the laptop `attended`, the desktop `any`, the server
/// `children`). The assistant record lives on the registry stand-in
/// (the person-scoped records AS03 serves).
#[cfg(all(feature = "harness", unix))]
mod as08 {
    use super::device_list::{self, People};
    use super::pty::Pty;
    use gruntas_client::assistant::basis::{self, Basis, BasisRefusal, Cites, Sent, Setting, Target};
    use gruntas_client::assistant::{open_record, AssistantRecord, OpenRecord};
    use gruntas_client::keystore::Keystore;
    use gruntas_client::presence::{self, Announcement, Steer};
    use gruntas_client::protocol::{Origin, OriginKind, OriginRole};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::Duration;

    const TOKEN: &str = "krowk_sk_assistant_cli";
    const WAIT: Duration = Duration::from_secs(30);

    pub struct World {
        _registry: gruntas_devregistry::Running,
        api: String,
        root: PathBuf,
        person: String,
        /// The registry as the laptop calls it, signed by its device.
        laptop: gruntas_api::Client,
    }

    impl World {
        pub fn new(name: &str) -> World {
            let registry = gruntas_devregistry::start(std::net::TcpListener::bind("127.0.0.1:0").unwrap(), gruntas_devregistry::Config::default()).unwrap();
            let api = format!("{}/v1", registry.url());
            let root = std::env::temp_dir().join(format!("gruntas-as08-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let mut people = People::default();
            let machines = [("laptop", Steer::Attended), ("desktop", Steer::Any), ("server", Steer::Children)];
            for (machine, _) in machines {
                std::fs::create_dir_all(root.join(machine)).unwrap();
                let ks = Keystore::new(&root.join(machine).join(".gruntas"));
                ks.device_key().unwrap();
                people.enlist(&ks, machine);
                people.publish(&api, TOKEN);
            }
            for (i, (machine, steer)) in machines.into_iter().enumerate() {
                let ks = Keystore::new(&root.join(machine).join(".gruntas"));
                let device = ks.device().unwrap().unwrap().id();
                let a = Announcement { device: device.to_string(), name: machine.into(), os: "linux".into(), version: "test".into(), online_since_ms: 0, instances: Vec::new(), directories: Vec::new(), sessions: Vec::new(), capacity: None, repositories: Vec::new(), accepting: false, steer: Some(steer) };
                let keys = ks.user_keys().unwrap().unwrap();
                let sealed = presence::seal(&a, &keys, people.chain().generation(), &device).unwrap();
                people.client(&api, TOKEN, i).put_presence(&sealed, 120).unwrap();
            }
            let laptop = people.client(&api, TOKEN, 0);
            let person = laptop.user_id().unwrap();
            World { _registry: registry, api, root, person, laptop }
        }

        pub fn person(&self) -> &str {
            &self.person
        }

        pub fn home(&self, machine: &str) -> PathBuf {
            self.root.join(machine)
        }

        /// `gruntas <args>` on `machine`, with nothing of this machine's.
        pub fn gruntas(&self, machine: &str, args: &[&str]) -> Command {
            let home = self.home(machine);
            let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
            c.args(args)
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", &home)
                .env("GRUNTAS_NO_UPDATE_CHECK", "1")
                .env("GRUNTAS_API_URL", &self.api)
                .env("GRUNTAS_TOKEN", device_list::key(TOKEN, machine))
                .current_dir(&home)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            c
        }

        /// `gruntas <args>` on `machine`'s terminal, answering `answer` to
        /// the question `asked`: what the terminal showed, and whether it
        /// succeeded.
        pub fn on_terminal(&self, machine: &str, args: &[&str], asked: &str, answer: &str) -> (String, bool) {
            let mut t = Pty::spawn(self.gruntas(machine, args), 160, 50);
            assert!(t.wait_for(asked, WAIT).is_some(), "{args:?} never asked {asked:?}: {:?}", t.text());
            t.write(format!("{answer}\r").as_bytes());
            let status = t.wait(WAIT).unwrap_or_else(|| panic!("{args:?} did not end: {:?}", t.text()));
            (t.text(), status.success())
        }

        pub fn device(&self, machine: &str) -> gruntas_client::e2e::DeviceId {
            Keystore::new(&self.home(machine).join(".gruntas")).device().unwrap().unwrap().id()
        }

        /// The assistant record as the registry stand-in holds it, opened
        /// on the laptop; none before one was written.
        pub fn record(&self) -> Option<(AssistantRecord, u64)> {
            use gruntas_client::assistant::{Fetched, RecordKind, RecordStore};
            let Fetched::Record(row) = gruntas_harness::sync::records::Registry(&self.laptop).get(RecordKind::Assistant, 0).unwrap() else { return None };
            let sealed = row.sealed;
            let ks = Keystore::new(&self.home("laptop").join(".gruntas"));
            let (keys, chain) = (ks.user_keys().unwrap().unwrap(), ks.device_list().unwrap().unwrap());
            let opened = open_record::<AssistantRecord>(&sealed, &OpenRecord { person: &self.person, keys: &keys, chain: &chain, seen: None }).unwrap();
            Some((opened.record, opened.revision))
        }

        pub fn names(&self, devices: &[String]) -> Vec<&'static str> {
            ["laptop", "desktop", "server"].into_iter().filter(|m| devices.contains(&self.device(m).to_string())).collect()
        }

        /// A rule answer the assistant sends from `from` under the
        /// record's epoch, as `machine` judges it.
        pub fn judged(&self, machine: &str, from: &str) -> Result<(), BasisRefusal> {
            let (record, _) = self.record().unwrap();
            let mut record = record;
            record.rules.push(gruntas_client::assistant::Rule { id: "r1".into(), project: "github.com/acme/app".into(), kind: "merge-order".into(), list: None, labels: vec!["merge".into(), "wait".into()], answer: "merge".into(), statement: "Merge when green.".into(), accepted_at: "2026-11-29T09:00:00Z".into() });
            let d = gruntas_client::lists::Decision {
                id: "0190f3c2-0000-7000-8000-000000000001".into(),
                key: "k".into(),
                project: "github.com/acme/app".into(),
                list: "train".into(),
                task: None,
                kind: Some("merge-order".into()),
                question: "Which one?".into(),
                context: None,
                options: vec![gruntas_client::lists::DecisionOption { id: "a".into(), label: "merge".into() }, gruntas_client::lists::DecisionOption { id: "b".into(), label: "wait".into() }],
                recommendation: None,
                reversible: true,
                evidence: Vec::new(),
                blocks: Vec::new(),
                opened_by: "0190f3c2-0000-7000-8000-0000000000aa".into(),
                opened_at: "2026-11-29T08:00:00Z".into(),
                state: gruntas_client::lists::DecisionState::Open,
                answer: None,
                resolved_at: None,
                asked_again: None,
            };
            let origin = Origin { kind: OriginKind::Agent, session_id: None, device: None, attendance: None, via: None, role: Some(OriginRole::Assistant) };
            let b = Basis { epoch: record.epoch, cites: Cites::Rule { rule: "r1".into() } };
            let target = Target { record: &record, machine: self.device(machine), setting: Setting::On, now: jiff::Timestamp::now() };
            basis::rule_answer(&target, &Sent { from: &self.device(from), origin: &origin, basis: &b }, &d, &gruntas_client::lists::Choice::Option("a".into())).map(|_| ())
        }

        pub fn global(&self, machine: &str) -> PathBuf {
            self.home(machine).join(".gruntas").join("config.json")
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    pub fn refused_off_a_terminal(w: &World, machine: &str, args: &[&str]) {
        let out = w.gruntas(machine, args).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && err.contains("needs a person at a terminal"), "{args:?}: {err}");
    }

    pub fn exists(p: &Path) -> bool {
        p.exists()
    }
}

/// D13, R-AST-1, R-AST-11: off a terminal `assistant on`, `off`, `move`,
/// `resume` and `config set assistant` are refused before anything is read
/// or written. On one, `on` lists the machines it will reach and those
/// left out, says whose usage runs use, and asks; a no writes nothing, a
/// yes writes the record under epoch 1. `config set assistant` asks too.
#[test]
#[cfg(all(feature = "harness", unix))]
fn as08_on_off_move_and_the_setting_refuse_off_a_terminal_and_on_lists_the_reach_and_asks() {
    let w = as08::World::new("terminal");
    for args in [&["assistant", "on", "--account", "claude:work"][..], &["assistant", "off"], &["assistant", "move", "desktop"], &["assistant", "resume"], &["config", "set", "assistant", "off"]] {
        as08::refused_off_a_terminal(&w, "laptop", args);
    }
    assert!(w.record().is_none(), "nothing was written");
    assert!(!as08::exists(&w.global("laptop")), "nor the setting");

    let (said, ok) = w.on_terminal("laptop", &["assistant", "on", "--account", "claude:work"], "Turn the assistant on? [y/N]", "n");
    assert!(!ok && w.record().is_none(), "a no writes nothing: {said}");
    for line in ["Gruntas will be able to act on these machines:", "laptop  (designated, this machine)", "desktop", "Left out", "server  its steer setting is children; add it with --include server", "Runs use the usage of account claude:work on laptop.", "shadow mode"] {
        assert!(said.contains(line), "{line:?} in {said}");
    }
    let (said, ok) = w.on_terminal("laptop", &["assistant", "on", "--account", "claude:work"], "Turn the assistant on? [y/N]", "y");
    assert!(ok, "{said}");
    let (r, _) = w.record().unwrap();
    let d = r.current().unwrap();
    assert_eq!((r.epoch, d.device.clone(), d.account.as_str(), d.brief.as_str()), (1, w.device("laptop").to_string(), "claude:work", "08:30"));
    assert_eq!(w.names(&d.reach), ["laptop", "desktop"]);
    assert!(said.contains("The assistant is on laptop (epoch 1)"), "{said}");

    // `move` lists and asks too; a no leaves it where it is.
    let (said, ok) = w.on_terminal("server", &["assistant", "move", "desktop"], "Move the assistant from laptop to desktop? Plans in flight are cancelled. [y/N]", "n");
    assert!(!ok && w.record().unwrap().0.epoch == 1, "{said}");
    let (said, ok) = w.on_terminal("server", &["assistant", "move", "desktop"], "[y/N]", "y");
    assert!(ok, "{said}");
    let (r, _) = w.record().unwrap();
    assert_eq!((r.epoch, r.current().unwrap().device.clone()), (2, w.device("desktop").to_string()));

    // The machine setting, on a terminal.
    let (said, ok) = w.on_terminal("desktop", &["config", "set", "assistant", "off"], "Set assistant to off? [y/N]", "y");
    assert!(ok && said.contains("refuse every answer and plan step"), "{said}");
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(w.global("desktop")).unwrap()).unwrap();
    assert_eq!(config["assistant"], "off");
    let got = w.gruntas("desktop", &["config", "get", "assistant", "--json"]).output().unwrap();
    assert!(String::from_utf8_lossy(&got.stdout).contains("off"), "{got:?}");
}

/// D13, D14: nothing renews the lease without a yes on a terminal: off one
/// `on` is refused, and a no on one leaves the lease. A yes on the
/// designated machine renews it, keeping the epoch; so does `resume`;
/// `off` from another machine raises it, and `gruntas assistant` says so.
#[test]
#[cfg(all(feature = "harness", unix))]
fn as08_nothing_renews_the_lease_without_a_yes_and_renewal_and_resume_keep_the_epoch() {
    let w = as08::World::new("lease");
    let (said, ok) = w.on_terminal("laptop", &["assistant", "on", "--account", "claude:work", "--brief", "07:15", "--include", "server"], "Turn the assistant on? [y/N]", "y");
    assert!(ok, "{said}");
    let (first, revision) = w.record().unwrap();
    let start = first.current().unwrap().lease_start.clone();

    as08::refused_off_a_terminal(&w, "laptop", &["assistant", "on"]);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let (said, ok) = w.on_terminal("laptop", &["assistant", "on"], "Keep it on for 30 more days? [y/N]", "");
    assert!(!ok, "the prompt defaults to no: {said}");
    assert!(said.contains("The assistant has been on since") && said.contains("on laptop"), "{said}");
    assert_eq!(w.record().unwrap().1, revision, "nothing renewed without a yes");
    // On another machine, `on` is no renewal: it points at the designated one.
    let other = w.gruntas("desktop", &["assistant", "on"]).env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1").env("GRUNTAS_TEST_ANSWERS", "y").output().unwrap();
    assert!(!other.status.success() && String::from_utf8_lossy(&other.stderr).contains("the assistant is on laptop"), "{other:?}");

    let (said, ok) = w.on_terminal("laptop", &["assistant", "on"], "Keep it on for 30 more days? [y/N]", "y");
    assert!(ok && said.contains("The epoch is unchanged (1)"), "{said}");
    let (renewed, _) = w.record().unwrap();
    let d = renewed.current().unwrap();
    assert_eq!((renewed.epoch, d.account.as_str(), d.brief.as_str()), (1, "claude:work", "07:15"), "the epoch, account and brief kept");
    assert!(d.lease_start > start, "the lease restarted: {} after {start}", d.lease_start);

    // From another terminal, naming the designated machine: a renewal too.
    let from_desktop = w.gruntas("desktop", &["assistant", "on", "--host", "laptop"]).env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1").env("GRUNTAS_TEST_ANSWERS", "y").output().unwrap();
    assert!(from_desktop.status.success() && String::from_utf8_lossy(&from_desktop.stdout).contains("The epoch is unchanged (1)"), "{from_desktop:?}");
    assert_eq!(w.names(&w.record().unwrap().0.current().unwrap().reach), ["laptop", "desktop", "server"], "a renewal keeps the reach, the server named at `on` too");

    let resumed = w.gruntas("desktop", &["assistant", "resume"]).env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1").output().unwrap();
    assert!(resumed.status.success(), "{resumed:?}");
    let (r, _) = w.record().unwrap();
    assert!(r.epoch == 1 && r.resumed_at.is_some(), "resume keeps the epoch: {r:?}");

    let status = w.gruntas("server", &["assistant"]).output().unwrap();
    let line = String::from_utf8_lossy(&status.stdout);
    assert!(line.contains("The assistant: on laptop · claude:work · shadow mode · lease to"), "{status:?}");

    let off = w.gruntas("server", &["assistant", "off"]).env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1").output().unwrap();
    assert!(off.status.success(), "{off:?}");
    let (r, _) = w.record().unwrap();
    assert!(r.epoch == 2 && r.current().is_none(), "off raises the epoch: {r:?}");
    assert_eq!(w.judged("desktop", "laptop"), Err(gruntas_client::assistant::basis::BasisRefusal::Off));
    let status = w.gruntas("server", &["assistant"]).output().unwrap();
    assert!(String::from_utf8_lossy(&status.stdout).contains("The assistant: off"), "{status:?}");

    // A machine that accepted a later revision than the registry now holds
    // (rolled back) refuses to build on it, and says so, rather than
    // writing a revision its daemons would never take.
    let seen = serde_json::json!({ "person": w.person(), "device": w.device("laptop").to_string(), "assistant": 99 });
    std::fs::write(w.home("laptop").join(".gruntas").join(gruntas_harness::sync::records::SEEN_FILE), seen.to_string()).unwrap();
    let stale = w.gruntas("laptop", &["assistant", "on"]).env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1").env("GRUNTAS_TEST_ANSWERS", "y").output().unwrap();
    assert!(!stale.status.success() && String::from_utf8_lossy(&stale.stderr).contains("lower than revision 99"), "{stale:?}");
    assert_eq!(w.record().unwrap().0.epoch, 2, "nothing was written");
}

/// D13: the server, set to `steer: children` and not named at `on`, is
/// left out of the reach and refuses the assistant's actions while the
/// desktop takes them; named with `--include`, it is in the reach.
#[test]
#[cfg(all(feature = "harness", unix))]
fn as08_a_steer_children_machine_not_named_at_on_refuses() {
    use gruntas_client::assistant::basis::BasisRefusal;
    let w = as08::World::new("children");
    let (said, ok) = w.on_terminal("laptop", &["assistant", "on", "--account", "claude:work"], "Turn the assistant on? [y/N]", "y");
    assert!(ok, "{said}");
    assert_eq!(w.judged("server", "laptop"), Err(BasisRefusal::NotInReach));
    w.judged("desktop", "laptop").expect("the desktop is in the reach");

    let off = w.gruntas("laptop", &["assistant", "off"]).env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1").output().unwrap();
    assert!(off.status.success(), "{off:?}");
    let (said, ok) = w.on_terminal("laptop", &["assistant", "on", "--include", "server"], "Turn the assistant on? [y/N]", "y");
    assert!(ok && !said.contains("Left out"), "{said}");
    let (r, _) = w.record().unwrap();
    assert_eq!(w.names(&r.current().unwrap().reach), ["laptop", "desktop", "server"]);
    w.judged("server", "laptop").expect("named, the server is in the reach");

    // A move keeps every machine in the reach, the server named at `on` too.
    let moved = w.gruntas("laptop", &["assistant", "move", "desktop"]).env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1").env("GRUNTAS_TEST_ANSWERS", "y").output().unwrap();
    assert!(moved.status.success(), "{moved:?}");
    let (r, _) = w.record().unwrap();
    assert_eq!(w.names(&r.current().unwrap().reach), ["laptop", "desktop", "server"]);
    w.judged("server", "desktop").expect("the moved assistant still reaches the server");
}

#[test]
#[ignore = "AS10: `gruntas rules` shows each rule's and proposal's fields as well as its statement, and accepts and deletes on a terminal only"]
fn as10_gruntas_rules_shows_fields_and_accepts_and_deletes_on_a_terminal_only() {
    unimplemented!("AS10")
}

#[test]
#[ignore = "AS11: `gruntas decide --brief <id> a - b` answers the first and third and reports the skip; a changed decision is skipped and named"]
fn as11_decide_brief_answers_in_order_skips_dashes_and_names_changed_decisions() {
    unimplemented!("AS11")
}

#[test]
#[ignore = "AS11: the gruntas skill tells workflows to treat a rule answer as the person's standing answer and to give decisions a kind"]
fn as11_the_skill_covers_rule_answers_and_decision_kinds() {
    unimplemented!("AS11")
}

#[test]
#[ignore = "AS12: `gruntas ok <plan>` shows the stored steps with control and bidirectional characters removed and refuses off a terminal"]
fn as12_gruntas_ok_shows_the_stored_steps_cleaned_and_refuses_off_a_terminal() {
    unimplemented!("AS12")
}

#[test]
#[ignore = "AS14: `gruntas brief` shows changes, numbered decisions with recommendations, the score and its id; `--refresh` produces a new brief"]
fn as14_gruntas_brief_shows_numbered_decisions_the_score_and_its_id_and_refresh_makes_one() {
    unimplemented!("AS14")
}

#[test]
#[ignore = "AS14: the lease prompt appears only in the lease's last 3 days and only on a terminal, defaulting to no"]
fn as14_the_lease_prompt_appears_only_in_the_last_3_days_and_only_on_a_terminal() {
    unimplemented!("AS14")
}

#[test]
#[ignore = "AS14: `gruntas focus` writes on a terminal only; the status line shows `N waiting on you · M answered by rules` and `paused`"]
fn as14_focus_writes_on_a_terminal_only_and_the_status_line_shows_the_segment_and_paused() {
    unimplemented!("AS14")
}

#[test]
#[ignore = "AS15: `/gruntas brief me` in Claude Code on a non-designated machine returns a brief from a run on the designated one"]
fn as15_gruntas_brief_me_on_another_machine_returns_a_brief_from_the_designated_one() {
    unimplemented!("AS15")
}

#[test]
#[ignore = "AS15: an intent returns a plan id and its `gruntas ok` command"]
fn as15_an_intent_returns_a_plan_id_and_its_gruntas_ok_command() {
    unimplemented!("AS15")
}

#[test]
#[ignore = "AS15: Codex either runs `/gruntas` the same way or the limitation is documented and refused cleanly"]
fn as15_codex_runs_gruntas_or_the_limitation_is_documented() {
    unimplemented!("AS15")
}

#[test]
#[ignore = "AS15: a request from an unattended session is refused; the 31st request in a day is refused"]
fn as15_an_unattended_request_and_the_31st_in_a_day_are_refused() {
    unimplemented!("AS15")
}
