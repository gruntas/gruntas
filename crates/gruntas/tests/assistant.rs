//! The assistant at the terminal and in a session (the assistant's spec,
//! D13, D15): `gruntas assistant on|off|move|resume`, `rules`, `ok`,
//! `brief`, `focus`, `decide --brief`, the status line's segment and
//! `/gruntas`. Each test is a later ticket's acceptance criterion, landed
//! ignored by AS01 and named with its ticket (`asNN_`), for that ticket to
//! fill in and un-ignore.

#[cfg(all(feature = "harness", unix))]
#[allow(dead_code)]
#[path = "common/device_list.rs"]
mod device_list;
#[cfg(all(feature = "harness", unix))]
#[path = "common/pty.rs"]
mod pty;

/// AS08's world: the stand-in registry, and three machines of one person's
/// on its device list, each a home of its own that announced its `steer`
/// setting (the laptop `attended`, the desktop `any`, the server
/// `children`). The assistant record lives on the registry stand-in
/// (the person-scoped records AS03 serves).
#[cfg(all(feature = "harness", unix))]
mod as08 {
    use super::device_list::{self, People};
    use super::pty::Pty;
    use gruntas_client::assistant::basis::{
        self, Basis, BasisRefusal, Cites, Sent, Setting, Target,
    };
    use gruntas_client::assistant::{AssistantRecord, OpenRecord};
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
            World::with_outdated(name, &[])
        }

        /// A world in which the machines named `outdated` announce a build
        /// older than the attributed assistant record (Telegram spec D14).
        pub fn with_outdated(name: &str, outdated: &[&str]) -> World {
            let registry = gruntas_devregistry::start(
                std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
                gruntas_devregistry::Config::default(),
            )
            .unwrap();
            let api = format!("{}/v1", registry.url());
            let root =
                std::env::temp_dir().join(format!("gruntas-as08-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let mut people = People::default();
            let machines = [
                ("laptop", Steer::Attended),
                ("desktop", Steer::Any),
                ("server", Steer::Children),
            ];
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
                let a = Announcement {
                    device: device.to_string(),
                    name: machine.into(),
                    os: "linux".into(),
                    version: "test".into(),
                    online_since_ms: 0,
                    instances: announced(machine),
                    directories: Vec::new(),
                    sessions: Vec::new(),
                    capacity: None,
                    repositories: Vec::new(),
                    accepting: false,
                    steer: Some(steer),
                    form: None,
                    not_accepting_reason: None,
                    assistant_record: if outdated.contains(&machine) {
                        0
                    } else {
                        gruntas_client::assistant::attributed::FORMAT
                    },
                    capabilities: Vec::new(),
                    teammates: None,
                    auto_upgrade: None,
                    ..Default::default()
                };
                let keys = ks.user_keys().unwrap().unwrap();
                let sealed =
                    presence::seal(&a, &keys, people.chain().generation(), &device).unwrap();
                people
                    .client(&api, TOKEN, i)
                    .put_presence(&sealed, 120)
                    .unwrap();
            }
            let laptop = people.client(&api, TOKEN, 0);
            let person = laptop.user_id().unwrap();
            World {
                _registry: registry,
                api,
                root,
                person,
                laptop,
            }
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
                .env("GRUNTAS_TEST_POWER", "ac")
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
        pub fn on_terminal(
            &self,
            machine: &str,
            args: &[&str],
            asked: &str,
            answer: &str,
        ) -> (String, bool) {
            let mut t = Pty::spawn(self.gruntas(machine, args), 160, 50);
            assert!(
                t.wait_for(asked, WAIT).is_some(),
                "{args:?} never asked {asked:?}: {:?}",
                t.text()
            );
            t.write(format!("{answer}\r").as_bytes());
            let status = t
                .wait(WAIT)
                .unwrap_or_else(|| panic!("{args:?} did not end: {:?}", t.text()));
            (t.text(), status.success())
        }

        pub fn device(&self, machine: &str) -> gruntas_client::e2e::DeviceId {
            Keystore::new(&self.home(machine).join(".gruntas"))
                .device()
                .unwrap()
                .unwrap()
                .id()
        }

        /// The assistant record as the registry stand-in holds it, opened
        /// on the laptop; none before one was written.
        pub fn record(&self) -> Option<(AssistantRecord, u64)> {
            let ks = Keystore::new(&self.home("laptop").join(".gruntas"));
            let (keys, chain) = (
                ks.user_keys().unwrap().unwrap(),
                ks.device_list().unwrap().unwrap(),
            );
            let at = OpenRecord {
                person: &self.person,
                keys: &keys,
                chain: &chain,
                seen: None,
                pins: &[],
                epoch: 0,
                attributed: false,
                floors: gruntas_client::assistant::attributed::Floors::NONE,
            };
            let followed = gruntas_client::assistant::attributed::follow(
                &gruntas_harness::sync::records::Registry(&self.laptop),
                &at,
            )
            .unwrap()?;
            Some((followed.opened.record, followed.opened.revision))
        }

        pub fn names(&self, devices: &[String]) -> Vec<&'static str> {
            ["laptop", "desktop", "server"]
                .into_iter()
                .filter(|m| devices.contains(&self.device(m).to_string()))
                .collect()
        }

        /// A rule answer the assistant sends from `from` under the
        /// record's epoch, as `machine` judges it.
        pub fn judged(&self, machine: &str, from: &str) -> Result<(), BasisRefusal> {
            let (record, _) = self.record().unwrap();
            let mut record = record;
            record.rules.push(gruntas_client::assistant::Rule {
                id: "r1".into(),
                project: "github.com/acme/app".into(),
                kind: "merge-order".into(),
                list: None,
                labels: vec!["merge".into(), "wait".into()],
                answer: "merge".into(),
                statement: "Merge when green.".into(),
                accepted_at: "2026-11-29T09:00:00Z".into(),
            });
            let d = gruntas_client::lists::Decision {
                id: "0190f3c2-0000-7000-8000-000000000001".into(),
                key: "k".into(),
                project: "github.com/acme/app".into(),
                list: "train".into(),
                task: None,
                kind: Some("merge-order".into()),
                question: "Which one?".into(),
                context: None,
                options: vec![
                    gruntas_client::lists::DecisionOption {
                        id: "a".into(),
                        label: "merge".into(),
                    },
                    gruntas_client::lists::DecisionOption {
                        id: "b".into(),
                        label: "wait".into(),
                    },
                ],
                recommendation: None,
                reversible: true,
                evidence: Vec::new(),
                blocks: Vec::new(),
                opened_by: "0190f3c2-0000-7000-8000-0000000000aa".into(),
                opened_at: "2026-11-29T08:00:00Z".into(),
                state: gruntas_client::lists::DecisionState::Open,
                answer: None,
                permission: None,
                group: None,
                resolved_at: None,
                asked_again: None,
            };
            let origin = Origin {
                kind: OriginKind::Agent,
                session_id: None,
                device: None,
                attendance: None,
                via: None,
                role: Some(OriginRole::Assistant),
            };
            let b = Basis {
                epoch: record.epoch,
                cites: Cites::Rule { rule: "r1".into() },
            };
            let target = Target {
                record: &record,
                machine: self.device(machine),
                setting: Setting::On,
                now: jiff::Timestamp::now(),
            };
            basis::rule_answer(
                &target,
                &Sent {
                    from: &self.device(from),
                    origin: &origin,
                    basis: &b,
                },
                &d,
                &gruntas_client::lists::Choice::Option("a".into()),
            )
            .map(|_| ())
        }

        /// The registry as `machine` calls it, signed by its device.
        pub fn client(&self, machine: &str) -> gruntas_api::Client {
            let ks = Keystore::new(&self.home(machine).join(".gruntas"));
            let signer = gruntas_client::e2e::DeviceSigner::new(
                ks.device().unwrap().unwrap().id(),
                ks.signing_key().unwrap(),
            )
            .shared();
            gruntas_api::Client::new(&self.api, &device_list::key(TOKEN, machine)).signed_by(signer)
        }

        /// `sealed` written as the notebook at revision 1 by the laptop, as
        /// its daemon writes it when designated.
        pub fn put_notebook(&self, sealed: &[u8]) {
            use gruntas_client::assistant::{RecordKind, RecordStore};
            gruntas_harness::sync::records::Registry(&self.laptop)
                .put(RecordKind::Notebook, sealed, 1, 0)
                .unwrap();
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

    /// The accounts a machine announces: the desktop has a Codex one.
    fn announced(machine: &str) -> Vec<presence::AnnouncedInstance> {
        match machine {
            "desktop" => vec![presence::AnnouncedInstance {
                name: "codex:desk".into(),
                kind: "codex-app-server".into(),
                ready: true,
                state: "ready".into(),
                fix: None,
                models: Vec::new(),
                limit: None,
                login: None,
                windows: Vec::new(),
            }],
            _ => Vec::new(),
        }
    }

    pub fn refused_off_a_terminal(w: &World, machine: &str, args: &[&str]) {
        let out = w.gruntas(machine, args).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && err.contains("needs a person at a terminal"),
            "{args:?}: {err}"
        );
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
    for args in [
        &["assistant", "on", "--account", "claude:work"][..],
        &["assistant", "off"],
        &["assistant", "move", "desktop"],
        &["assistant", "resume"],
        &["config", "set", "assistant", "off"],
    ] {
        as08::refused_off_a_terminal(&w, "laptop", args);
    }
    assert!(w.record().is_none(), "nothing was written");
    assert!(!as08::exists(&w.global("laptop")), "nor the setting");

    let (said, ok) = w.on_terminal(
        "laptop",
        &["assistant", "on", "--account", "claude:work"],
        "Turn the assistant on? [y/N]",
        "n",
    );
    assert!(!ok && w.record().is_none(), "a no writes nothing: {said}");
    for line in [
        "Gruntas will be able to act on these machines:",
        "laptop  (designated, this machine)",
        "desktop",
        "Left out",
        "server  its steer setting is children; add it with --include server",
        "Runs use the usage of account claude:work on laptop.",
        "shadow mode",
    ] {
        assert!(said.contains(line), "{line:?} in {said}");
    }
    let (said, ok) = w.on_terminal(
        "laptop",
        &["assistant", "on", "--account", "claude:work"],
        "Turn the assistant on? [y/N]",
        "y",
    );
    assert!(ok, "{said}");
    let (r, _) = w.record().unwrap();
    let d = r.current().unwrap();
    assert_eq!(
        (
            r.epoch,
            d.device.clone(),
            d.account.as_str(),
            d.brief.as_str()
        ),
        (1, w.device("laptop").to_string(), "claude:work", "08:30")
    );
    assert_eq!(w.names(&d.reach), ["laptop", "desktop"]);
    assert!(
        said.contains("The assistant is on laptop (epoch 1)"),
        "{said}"
    );

    // `move` lists and asks too; a no leaves it where it is.
    let (said, ok) = w.on_terminal(
        "server",
        &["assistant", "move", "desktop"],
        "Move the assistant from laptop to desktop? Plans in flight are cancelled. [y/N]",
        "n",
    );
    assert!(!ok && w.record().unwrap().0.epoch == 1, "{said}");
    let (said, ok) = w.on_terminal("server", &["assistant", "move", "desktop"], "[y/N]", "y");
    assert!(ok, "{said}");
    let (r, _) = w.record().unwrap();
    assert_eq!(
        (r.epoch, r.current().unwrap().device.clone()),
        (2, w.device("desktop").to_string())
    );

    // The machine setting, on a terminal.
    let (said, ok) = w.on_terminal(
        "desktop",
        &["config", "set", "assistant", "off"],
        "Set assistant to off? [y/N]",
        "y",
    );
    assert!(
        ok && said.contains("refuse every answer and plan step"),
        "{said}"
    );
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(w.global("desktop")).unwrap()).unwrap();
    assert_eq!(config["assistant"], "off");
    let got = w
        .gruntas("desktop", &["config", "get", "assistant", "--json"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&got.stdout).contains("off"),
        "{got:?}"
    );
}

/// D13, D14: nothing renews the lease without a yes on a terminal: off one
/// `on` is refused, and a no on one leaves the lease. A yes on the
/// designated machine renews it, keeping the epoch; so does `resume`;
/// `off` from another machine raises it, and `gruntas assistant` says so.
#[test]
#[cfg(all(feature = "harness", unix))]
fn as08_nothing_renews_the_lease_without_a_yes_and_renewal_and_resume_keep_the_epoch() {
    let w = as08::World::new("lease");
    let (said, ok) = w.on_terminal(
        "laptop",
        &[
            "assistant",
            "on",
            "--account",
            "claude:work",
            "--brief",
            "07:15",
            "--include",
            "server",
        ],
        "Turn the assistant on? [y/N]",
        "y",
    );
    assert!(ok, "{said}");
    let (first, revision) = w.record().unwrap();
    let start = first.current().unwrap().lease_start.clone();

    as08::refused_off_a_terminal(&w, "laptop", &["assistant", "on"]);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let (said, ok) = w.on_terminal(
        "laptop",
        &["assistant", "on"],
        "Keep it on for 30 more days? [y/N]",
        "",
    );
    assert!(!ok, "the prompt defaults to no: {said}");
    assert!(
        said.contains("The assistant has been on since") && said.contains("on laptop"),
        "{said}"
    );
    assert_eq!(
        w.record().unwrap().1,
        revision,
        "nothing renewed without a yes"
    );
    // On another machine, `on` is no renewal: it points at the designated one.
    let other = w
        .gruntas("desktop", &["assistant", "on"])
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .env("GRUNTAS_TEST_ANSWERS", "y")
        .output()
        .unwrap();
    assert!(
        !other.status.success()
            && String::from_utf8_lossy(&other.stderr).contains("The assistant is on laptop"),
        "{other:?}"
    );

    let (said, ok) = w.on_terminal(
        "laptop",
        &["assistant", "on"],
        "Keep it on for 30 more days? [y/N]",
        "y",
    );
    assert!(ok && said.contains("The epoch is unchanged (1)"), "{said}");
    let (renewed, _) = w.record().unwrap();
    let d = renewed.current().unwrap();
    assert_eq!(
        (renewed.epoch, d.account.as_str(), d.brief.as_str()),
        (1, "claude:work", "07:15"),
        "the epoch, account and brief kept"
    );
    assert!(
        d.lease_start > start,
        "the lease restarted: {} after {start}",
        d.lease_start
    );

    // From another terminal, naming the designated machine: a renewal too.
    let from_desktop = w
        .gruntas("desktop", &["assistant", "on", "--host", "laptop"])
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .env("GRUNTAS_TEST_ANSWERS", "y")
        .output()
        .unwrap();
    assert!(
        from_desktop.status.success()
            && String::from_utf8_lossy(&from_desktop.stdout).contains("The epoch is unchanged (1)"),
        "{from_desktop:?}"
    );
    assert_eq!(
        w.names(&w.record().unwrap().0.current().unwrap().reach),
        ["laptop", "desktop", "server"],
        "a renewal keeps the reach, the server named at `on` too"
    );

    let resumed = w
        .gruntas("desktop", &["assistant", "resume"])
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .output()
        .unwrap();
    assert!(resumed.status.success(), "{resumed:?}");
    let (r, _) = w.record().unwrap();
    assert!(
        r.epoch == 1 && r.resumed_at.is_some(),
        "resume keeps the epoch: {r:?}"
    );

    let status = w.gruntas("server", &["assistant"]).output().unwrap();
    let line = String::from_utf8_lossy(&status.stdout);
    assert!(
        line.contains("The assistant: on laptop · claude:work · shadow mode · lease to"),
        "{status:?}"
    );

    let off = w
        .gruntas("server", &["assistant", "off"])
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .output()
        .unwrap();
    assert!(off.status.success(), "{off:?}");
    let (r, _) = w.record().unwrap();
    assert!(
        r.epoch == 2 && r.current().is_none(),
        "off raises the epoch: {r:?}"
    );
    assert_eq!(
        w.judged("desktop", "laptop"),
        Err(gruntas_client::assistant::basis::BasisRefusal::Off)
    );
    let status = w.gruntas("server", &["assistant"]).output().unwrap();
    assert!(
        String::from_utf8_lossy(&status.stdout).contains("The assistant: off"),
        "{status:?}"
    );

    // A machine that accepted a later revision than the registry now holds
    // (rolled back) refuses to build on it, and says so, rather than
    // writing a revision its daemons would never take.
    // The laptop already follows the attributed record (TG04), so its
    // floor is that kind's own.
    let seen = serde_json::json!({ "person": w.person(), "device": w.device("laptop").to_string(), "assistant": 99, "assistantV2": 99 });
    std::fs::write(
        w.home("laptop")
            .join(".gruntas")
            .join(gruntas_harness::sync::records::SEEN_FILE),
        seen.to_string(),
    )
    .unwrap();
    let stale = w
        .gruntas("laptop", &["assistant", "on"])
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .env("GRUNTAS_TEST_ANSWERS", "y")
        .output()
        .unwrap();
    assert!(
        !stale.status.success()
            && String::from_utf8_lossy(&stale.stderr).contains("lower than revision 99"),
        "{stale:?}"
    );
    assert_eq!(w.record().unwrap().0.epoch, 2, "nothing was written");
}

/// TG04 (Telegram spec D14): `gruntas assistant on` and `gruntas
/// assistant` name each machine in the reach that announced a build older
/// than the attributed record; one outside the reach is not named.
#[test]
#[cfg(all(feature = "harness", unix))]
fn tg04_assistant_on_names_machines_in_reach_that_need_updating() {
    let w = as08::World::with_outdated("outdated", &["desktop", "server"]);
    let (said, ok) = w.on_terminal(
        "laptop",
        &["assistant", "on", "--account", "claude:work"],
        "Turn the assistant on? [y/N]",
        "y",
    );
    assert!(ok, "{said}");
    assert!(
        said.contains("desktop needs updating before it takes the assistant's actions."),
        "{said}"
    );
    assert!(
        !said.contains("server needs updating"),
        "the server is not in the reach: {said}"
    );
    let got = w.gruntas("laptop", &["assistant"]).output().unwrap();
    let out = format!(
        "{}{}",
        String::from_utf8_lossy(&got.stdout),
        String::from_utf8_lossy(&got.stderr)
    );
    assert!(
        out.contains("desktop needs updating before it takes the assistant's actions."),
        "{out}"
    );
    let got = w
        .gruntas("laptop", &["assistant", "--json"])
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&got.stdout).unwrap();
    assert_eq!(v["data"]["outdated"], serde_json::json!(["desktop"]), "{v}");
}

/// TG07 (the Telegram spec, D13): the wrap is off by default; `on --wrap`
/// sets its time and `--wrap off` clears it, both as the record's own
/// fields, and `gruntas assistant` shows the brief's and the wrap's times.
/// A time that is not `HH:MM` is refused before anything is written.
#[test]
#[cfg(all(feature = "harness", unix))]
fn tg07_wrap_sets_and_clears_the_time_and_gruntas_assistant_shows_it() {
    let w = as08::World::new("wrap");
    let shown = |machine: &str| {
        String::from_utf8_lossy(&w.gruntas(machine, &["assistant"]).output().unwrap().stdout)
            .to_string()
    };
    let (said, ok) = w.on_terminal(
        "laptop",
        &["assistant", "on", "--account", "claude:work"],
        "Turn the assistant on? [y/N]",
        "y",
    );
    assert!(ok, "{said}");
    let (r, _) = w.record().unwrap();
    assert_eq!(
        (r.brief_at.as_deref(), r.wrap_at.as_deref(), r.brief_time()),
        (None, None, Some("08:30")),
        "the wrap is off by default"
    );
    assert!(
        shown("desktop").contains("· brief 08:30 · wrap off"),
        "{}",
        shown("desktop")
    );

    let bad = w
        .gruntas("laptop", &["assistant", "on", "--wrap", "25:00"])
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .env("GRUNTAS_TEST_ANSWERS", "y")
        .output()
        .unwrap();
    assert!(
        !bad.status.success() && String::from_utf8_lossy(&bad.stderr).contains("not a wrap time"),
        "{bad:?}"
    );
    let off_flag = w
        .gruntas("laptop", &["assistant", "off", "--wrap", "18:30"])
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .output()
        .unwrap();
    assert!(
        !off_flag.status.success()
            && String::from_utf8_lossy(&off_flag.stderr)
                .contains("--wrap is only a flag of gruntas assistant on"),
        "{off_flag:?}"
    );
    assert_eq!(w.record().unwrap().0.wrap_at, None, "nothing was written");

    let (said, ok) = w.on_terminal(
        "laptop",
        &["assistant", "on", "--wrap", "18:30", "--brief", "07:15"],
        "Keep it on for 30 more days? [y/N]",
        "y",
    );
    assert!(ok, "{said}");
    let (r, _) = w.record().unwrap();
    assert_eq!(
        (
            r.wrap_at.as_deref(),
            r.brief_at.as_deref(),
            r.current().unwrap().brief.as_str()
        ),
        (Some("18:30"), Some("07:15"), "07:15")
    );
    assert!(
        shown("server").contains("· brief 07:15 · wrap 18:30"),
        "{}",
        shown("server")
    );
    let json: serde_json::Value = serde_json::from_slice(
        &w.gruntas("server", &["assistant", "--json"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(
        (
            json["data"]["brief"].as_str(),
            json["data"]["wrap"].as_str()
        ),
        (Some("07:15"), Some("18:30")),
        "{json}"
    );

    // A renewal without --wrap keeps it; --wrap off clears it.
    let (said, ok) = w.on_terminal(
        "laptop",
        &["assistant", "on"],
        "Keep it on for 30 more days? [y/N]",
        "y",
    );
    assert!(
        ok && w.record().unwrap().0.wrap_at.as_deref() == Some("18:30"),
        "{said}"
    );
    let (said, ok) = w.on_terminal(
        "laptop",
        &["assistant", "on", "--wrap", "off"],
        "Keep it on for 30 more days? [y/N]",
        "y",
    );
    assert!(ok, "{said}");
    let (r, _) = w.record().unwrap();
    assert_eq!(
        (r.wrap_at.as_deref(), r.brief_time()),
        (None, Some("07:15"))
    );
    assert!(
        shown("desktop").contains("· wrap off"),
        "{}",
        shown("desktop")
    );
}

/// D13: the server, set to `steer: children` and not named at `on`, is
/// left out of the reach and refuses the assistant's actions while the
/// desktop takes them; named with `--include`, it is in the reach.
#[test]
#[cfg(all(feature = "harness", unix))]
fn as08_a_steer_children_machine_not_named_at_on_refuses() {
    use gruntas_client::assistant::basis::BasisRefusal;
    let w = as08::World::new("children");
    let (said, ok) = w.on_terminal(
        "laptop",
        &["assistant", "on", "--account", "claude:work"],
        "Turn the assistant on? [y/N]",
        "y",
    );
    assert!(ok, "{said}");
    assert_eq!(w.judged("server", "laptop"), Err(BasisRefusal::NotInReach));
    w.judged("desktop", "laptop")
        .expect("the desktop is in the reach");

    let off = w
        .gruntas("laptop", &["assistant", "off"])
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .output()
        .unwrap();
    assert!(off.status.success(), "{off:?}");
    let (said, ok) = w.on_terminal(
        "laptop",
        &["assistant", "on", "--include", "server"],
        "Turn the assistant on? [y/N]",
        "y",
    );
    assert!(ok && !said.contains("Left out"), "{said}");
    let (r, _) = w.record().unwrap();
    assert_eq!(
        w.names(&r.current().unwrap().reach),
        ["laptop", "desktop", "server"]
    );
    w.judged("server", "laptop")
        .expect("named, the server is in the reach");

    // A move keeps every machine in the reach, the server named at `on` too.
    let moved = w
        .gruntas("laptop", &["assistant", "move", "desktop"])
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .env("GRUNTAS_TEST_ANSWERS", "y")
        .output()
        .unwrap();
    assert!(moved.status.success(), "{moved:?}");
    let (r, _) = w.record().unwrap();
    assert_eq!(
        w.names(&r.current().unwrap().reach),
        ["laptop", "desktop", "server"]
    );
    w.judged("server", "desktop")
        .expect("the moved assistant still reaches the server");
}

/// D2 (AS08b, AS06b): `on` and `move` refuse an account whose harness
/// can't run the assistant (a Codex account, or pi named on one), naming
/// why, before they list the reach or ask, and write nothing; pi named on
/// a Claude Code account is designated, the designation saying so.
#[test]
#[cfg(all(feature = "harness", unix))]
fn as08b_on_and_move_refuse_a_harness_that_cant_run_the_assistant_naming_why() {
    use gruntas_harness::assistant::Harness;
    let w = as08::World::new("harness");
    std::fs::write(
        w.global("laptop"),
        r#"{"instances": {"codex:team": {"kind": "codex-app-server"}}}"#,
    )
    .unwrap();
    let answered = |machine: &str, args: &[&str]| {
        w.gruntas(machine, args)
            .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
            .env("GRUNTAS_TEST_ANSWERS", "y")
            .output()
            .unwrap()
    };
    let refused = |machine: &str, args: &[&str], why: &str| {
        let out = answered(machine, args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success()
                && err.contains("the assistant can't run on account")
                && err.contains(why),
            "{args:?}: {err}"
        );
        assert!(
            !err.contains("Gruntas will be able to act") && !err.contains("[y/N]"),
            "refused before the reach or the question: {err}"
        );
    };
    let codex = Harness::Codex.refusal().unwrap();
    refused(
        "laptop",
        &["assistant", "on", "--account", "codex:team"],
        codex,
    );
    assert_eq!(Harness::Pi.refusal(), None);
    refused(
        "laptop",
        &[
            "assistant",
            "on",
            "--account",
            "codex:team",
            "--harness",
            "pi",
        ],
        "not a Claude Code account",
    );
    refused(
        "laptop",
        &[
            "assistant",
            "on",
            "--account",
            "codex:team",
            "--harness",
            "claude",
        ],
        "not a Claude Code account",
    );
    assert!(w.record().is_none(), "nothing was written");

    let on = answered(
        "laptop",
        &[
            "assistant",
            "on",
            "--account",
            "claude:work",
            "--harness",
            "pi",
        ],
    );
    assert!(on.status.success(), "{on:?}");
    assert!(
        String::from_utf8_lossy(&on.stderr)
            .contains("Runs use pi, on the usage of account claude:work"),
        "{on:?}"
    );
    let d = w.record().unwrap().0.designation.unwrap();
    assert_eq!(
        (d.account.as_str(), d.harness.as_deref()),
        ("claude:work", Some("pi")),
        "the daemon starts pi, not Claude Code"
    );
    refused(
        "laptop",
        &["assistant", "move", "desktop", "--harness", "codex"],
        codex,
    );
    // The desktop's own Codex account, known from what it announced.
    refused(
        "laptop",
        &["assistant", "move", "desktop", "--account", "codex:desk"],
        codex,
    );
    assert_eq!(w.record().unwrap().0.epoch, 1, "nothing was moved");
}

/// AS10 (D8, R-AST-7): `gruntas rules` against the stand-in registry, as
/// the person's laptop, the designated machine, whose daemon proposed a
/// rule in the notebook.
#[cfg(all(feature = "harness", unix))]
#[test]
fn as10_gruntas_rules_shows_fields_and_accepts_and_deletes_on_a_terminal_only() {
    use gruntas_client::assistant::{AssistantRecord, Designation, Rule, RuleProposal};
    use gruntas_client::e2e::AccountKey;
    use gruntas_client::keystore::Keystore;
    use gruntas_harness::sync::records::{Keeper, Reader, Registry};
    use std::process::{Command, Stdio};
    use std::time::Duration;

    const TOKEN: &str = "krowk_sk_assistant_rules_0000000000000000";
    let root = std::env::temp_dir().join(format!("gruntas-as10-rules-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let registry = gruntas_devregistry::start(
        std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let api_url = format!("{}/v1", registry.url());
    let account = AccountKey::generate();
    let mut people = device_list::People::default();
    let home = |name: &str| {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let ks = Keystore::new(&dir.join(".gruntas"));
        ks.recover(AccountKey::from_bytes(*account.as_bytes()))
            .unwrap();
        (dir, ks)
    };
    let (laptop_home, laptop) = home("laptop");
    people.enlist(&laptop, "laptop");
    let (_, desktop) = home("desktop");
    people.enlist(&desktop, "desktop");
    people.publish(&api_url, TOKEN);

    // The assistant on, the laptop designated, with one rule; its daemon
    // proposed another in the notebook.
    let api = people.client(&api_url, TOKEN, 0);
    let person = api.user_id().unwrap();
    let (keys, chain) = (
        laptop.user_keys().unwrap().unwrap(),
        laptop.device_list().unwrap().unwrap(),
    );
    let keys = keys.verified_by(&chain).unwrap();
    let reader = || Reader {
        person: &person,
        keys: &keys,
        chain: &chain,
    };
    let me = laptop.device().unwrap().unwrap().id();
    let signing = laptop.signing_key().unwrap();
    let project = "github.com/someone/billing";
    let kept = Rule {
        id: "r-old".into(),
        project: project.into(),
        kind: "deploy".into(),
        list: Some("ship".into()),
        labels: vec!["Later".into(), "Now".into()],
        answer: "Later".into(),
        statement: "Deploys wait for the morning.".into(),
        accepted_at: "2026-11-20T08:00:00Z".into(),
    };
    let record = AssistantRecord {
        epoch: 1,
        designation: Some(Designation {
            device: me.to_string(),
            account: "claude:work".into(),
            harness: None,
            epoch: 1,
            previous: None,
            reach: vec![me.to_string()],
            lease_start: jiff::Timestamp::now().to_string(),
            brief: "08:30".into(),
        }),
        rules: vec![kept.clone()],
        ..AssistantRecord::default()
    };
    let mut k = Keeper::new(me, None);
    k.update_assistant(&Registry(&api), &reader(), &signing, |r| {
        *r = record.clone()
    })
    .unwrap();
    let proposal = RuleProposal {
        id: "p1".into(),
        project: project.into(),
        kind: "merge-order".into(),
        labels: vec!["Merge".into(), "Wait".into()],
        answer: "Merge".into(),
        statement: "Merge billing's PRs as they go green.".into(),
        from: vec!["d-2".into(), "d-1".into()],
        proposed_at: "2026-11-29T09:00:00Z".into(),
    };
    k.update_notebook(&Registry(&api), &reader(), &signing, |n| {
        n.rule_proposals = vec![proposal.clone()]
    })
    .unwrap();
    let rules_now = || {
        let mut k = Keeper::new(me, None);
        assert!(k.refresh(&Registry(&api), &reader()).is_empty());
        k.assistant().unwrap().record.rules.clone()
    };

    let command = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
        c.args(args)
            .env_clear()
            .env("GRUNTAS_TEST_POWER", "ac")
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &laptop_home)
            .env("GRUNTAS_NO_UPDATE_CHECK", "1")
            .env("GRUNTAS_API_URL", &api_url)
            .env("GRUNTAS_TOKEN", device_list::key(TOKEN, "laptop"))
            .current_dir(&laptop_home);
        c
    };
    let run = |args: &[&str]| command(args).stdin(Stdio::null()).output().unwrap();
    let said = |o: &std::process::Output| {
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    };

    // Listed off a terminal too: each with its fields and its statement.
    let out = run(&["rules", "--format", "human"]);
    assert!(out.status.success(), "{}", said(&out));
    let shown = String::from_utf8_lossy(&out.stdout).to_string();
    for want in [
        "rule r-old: Deploys wait for the morning.",
        "  kind deploy\n  list ship\n  options \"Later\", \"Now\"\n  answers \"Later\"",
        "proposed p1: Merge billing's PRs as they go green.",
        "  project github.com/someone/billing\n  kind merge-order\n  list any\n  options \"Merge\", \"Wait\"\n  answers \"Merge\"",
        "learned from decisions d-2, d-1",
        "gruntas rules accept p1",
    ] {
        assert!(shown.contains(want), "{want:?} in {shown}");
    }
    let out = run(&["rules"]);
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{}", said(&out)));
    let data = v.get("data").unwrap_or(&v);
    assert_eq!(
        (
            data["rules"][0]["id"].as_str(),
            data["proposals"][0]["kind"].as_str()
        ),
        (Some("r-old"), Some("merge-order")),
        "{v}"
    );

    // Off a terminal, accepting and deleting are refused and write nothing,
    // a stand-in answer in the environment included.
    for args in [
        &["rules", "accept", "p1"][..],
        &["rules", "delete", "r-old"],
    ] {
        let out = run(args);
        assert!(
            !out.status.success() && said(&out).contains("terminal"),
            "{args:?}: {}",
            said(&out)
        );
        let out = command(args)
            .env("GRUNTAS_TEST_ANSWERS", "y")
            .stdin(Stdio::piped())
            .output()
            .unwrap();
        assert!(
            !out.status.success() && said(&out).contains("terminal"),
            "{args:?}: {}",
            said(&out)
        );
    }
    assert_eq!(rules_now(), vec![kept.clone()], "nothing was written");

    // On a terminal: a no changes nothing; a yes accepts it, narrowed to
    // the list the person names.
    let mut t = pty::Pty::spawn(command(&["rules", "accept", "p1", "ship"]), 120, 40);
    assert!(
        t.wait_for("Accept this rule? [y/N]", Duration::from_secs(30))
            .is_some(),
        "{:?}",
        t.text()
    );
    t.write(b"n\r");
    assert!(
        t.wait(Duration::from_secs(30))
            .is_some_and(|s| !s.success()),
        "{:?}",
        t.text()
    );
    assert_eq!(rules_now(), vec![kept.clone()]);
    let mut t = pty::Pty::spawn(command(&["rules", "accept", "p1", "ship"]), 120, 40);
    assert!(
        t.wait_for("Accept this rule? [y/N]", Duration::from_secs(30))
            .is_some(),
        "{:?}",
        t.text()
    );
    assert!(
        t.text().contains("list ship") && t.text().contains("answers \"Merge\""),
        "the fields shown before the yes: {:?}",
        t.text()
    );
    t.write(b"y\r");
    assert!(
        t.wait(Duration::from_secs(30)).is_some_and(|s| s.success()),
        "{:?}",
        t.text()
    );
    let rules = rules_now();
    let [old, new] = &rules[..] else {
        panic!("two rules: {rules:?}")
    };
    assert_eq!(old, &kept);
    assert_eq!(
        (
            new.project.as_str(),
            new.kind.as_str(),
            new.list.as_deref(),
            new.labels.clone(),
            new.answer.as_str(),
            new.statement.as_str()
        ),
        (
            project,
            "merge-order",
            Some("ship"),
            vec!["Merge".to_string(), "Wait".to_string()],
            "Merge",
            "Merge billing's PRs as they go green."
        )
    );
    let out = run(&["rules", "--format", "human"]);
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains("proposed p1"),
        "an accepted proposal is no longer offered: {}",
        said(&out)
    );
    let mut t = pty::Pty::spawn(command(&["rules", "accept", "p1"]), 120, 40);
    assert!(
        t.wait(Duration::from_secs(30))
            .is_some_and(|s| !s.success()),
        "{:?}",
        t.text()
    );
    assert!(
        t.text().contains("No open proposal") && !t.text().contains("[y/N]"),
        "{:?}",
        t.text()
    );

    // And deletes, after a yes.
    let mut t = pty::Pty::spawn(command(&["rules", "delete", "r-old"]), 120, 40);
    assert!(
        t.wait_for("Delete this rule? [y/N]", Duration::from_secs(30))
            .is_some(),
        "{:?}",
        t.text()
    );
    t.write(b"y\r");
    assert!(
        t.wait(Duration::from_secs(30)).is_some_and(|s| s.success()),
        "{:?}",
        t.text()
    );
    assert_eq!(rules_now(), vec![new.clone()]);
    let _ = std::fs::remove_dir_all(&root);
}

/// AS11 (D15): `gruntas decide --brief` against the stand-in registry, as
/// the person on the laptop, the designated machine, whose notebook keeps a
/// brief (AS14's, written here as its fixture) numbering four decisions on
/// the laptop and one on the desktop.
#[cfg(all(feature = "harness", unix))]
#[test]
fn as11_decide_brief_answers_in_order_skips_dashes_and_names_changed_decisions() {
    use gruntas_client::assistant::{AssistantRecord, Brief, BriefItem, Designation, fingerprint};
    use gruntas_client::e2e::AccountKey;
    use gruntas_client::keystore::Keystore;
    use gruntas_client::lists::{Choice, DecisionState, NewDecision};
    use gruntas_harness::daemon::lists::{Claim, Store};
    use gruntas_harness::sync::records::{Keeper, Reader, Registry};
    use std::process::{Command, Stdio};

    const TOKEN: &str = "krowk_sk_assistant_brief_0000000000000000";
    let root =
        std::path::PathBuf::from("/tmp").join(format!("gruntas-as11-brief-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("run")).unwrap();
    let registry = gruntas_devregistry::start(
        std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let api_url = format!("{}/v1", registry.url());
    let account = AccountKey::generate();
    let mut people = device_list::People::default();
    let home = |name: &str| {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let ks = Keystore::new(&dir.join(".gruntas"));
        ks.recover(AccountKey::from_bytes(*account.as_bytes()))
            .unwrap();
        (dir, ks)
    };
    let (laptop_home, laptop) = home("laptop");
    people.enlist(&laptop, "laptop");
    let (_, desktop) = home("desktop");
    people.enlist(&desktop, "desktop");
    people.publish(&api_url, TOKEN);

    // The laptop's decisions, as its daemon keeps them.
    let env = |k: &str| match k {
        "HOME" => laptop_home.display().to_string(),
        "XDG_RUNTIME_DIR" => root.join("run").display().to_string(),
        _ => String::new(),
    };
    let dir = gruntas_harness::daemon::dir(&env).unwrap();
    let ids: Vec<String> = (1..=6)
        .map(|n| format!("0190f3c2-0000-4000-8000-00000000000{n}"))
        .collect();
    let now = jiff::Timestamp::now();
    Store::update(&dir, now, |s| {
        s.put(
            "github.com/someone/billing",
            "train",
            Claim {
                title: "Train".into(),
                holder: "01a0ec7b-0000-7000-8000-0000000000b2".into(),
                ..Claim::default()
            },
            now,
        )?;
        for (n, id) in ids.iter().enumerate().filter(|(n, _)| *n != 4) {
            let ask = NewDecision {
                key: format!("q{n}"),
                question: format!("Question {n}?"),
                options: vec!["Merge".into(), "Wait".into()],
                ..NewDecision::default()
            };
            s.ask(
                "github.com/someone/billing",
                "train",
                ask,
                "01a0ec7b-0000-7000-8000-0000000000b2",
                now,
                || id.clone(),
            )?;
        }
        // The sixth, in no brief, answered under a rule (AS10's, as its fixture).
        let rule = gruntas_client::lists::Answerer {
            user: "p".into(),
            device: "00".into(),
            kind: gruntas_client::protocol::OriginKind::Agent,
            session: None,
            via: None,
            role: Some(gruntas_client::protocol::OriginRole::Assistant),
        };
        s.answer(&ids[5], &Choice::Option("a".into()), rule, now)
            .map(drop)
    })
    .unwrap()
    .unwrap();
    let held = || Store::read(&dir, jiff::Timestamp::now()).unwrap();
    let store = held();
    let api = people.client(&api_url, TOKEN, 0);
    let person = api.user_id().unwrap();
    let (keys, chain) = (
        laptop.user_keys().unwrap().unwrap(),
        laptop.device_list().unwrap().unwrap(),
    );
    let keys = keys.verified_by(&chain).unwrap();
    let reader = Reader {
        person: &person,
        keys: &keys,
        chain: &chain,
    };
    let me = laptop.device().unwrap().unwrap().id();
    let there = desktop.device().unwrap().unwrap().id();
    let signing = laptop.signing_key().unwrap();
    let mut items: Vec<BriefItem> = ids
        .iter()
        .take(4)
        .enumerate()
        .map(|(n, id)| BriefItem {
            number: n as u32 + 1,
            machine: me.to_string(),
            decision: id.clone(),
            fingerprint: fingerprint(store.decision(id).unwrap()),
            ..BriefItem::default()
        })
        .collect();
    items.push(BriefItem {
        number: 5,
        machine: there.to_string(),
        decision: ids[4].clone(),
        fingerprint: "00".repeat(32),
        ..BriefItem::default()
    });
    let record = AssistantRecord {
        epoch: 1,
        designation: Some(Designation {
            device: me.to_string(),
            account: "claude:work".into(),
            harness: None,
            epoch: 1,
            previous: None,
            reach: vec![me.to_string(), there.to_string()],
            lease_start: now.to_string(),
            brief: "08:30".into(),
        }),
        ..AssistantRecord::default()
    };
    let mut k = Keeper::new(me, None);
    k.update_assistant(&Registry(&api), &reader, &signing, |r| *r = record.clone())
        .unwrap();
    let brief = Brief {
        id: "b-1".into(),
        at: now.to_string(),
        text: "Five decisions wait on you.".into(),
        decisions: items,
        ..Brief::default()
    };
    k.update_notebook(&Registry(&api), &reader, &signing, |n| {
        n.briefs = vec![brief.clone()]
    })
    .unwrap();
    // The fourth changed after the brief showed it.
    let mut changed: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("lists.json")).unwrap()).unwrap();
    changed["decisions"][3]["question"] = "Question 3, reworded?".into();
    std::fs::write(
        dir.join("lists.json"),
        serde_json::to_vec(&changed).unwrap(),
    )
    .unwrap();

    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_gruntas"))
            .args(args)
            .env_clear()
            .env("GRUNTAS_TEST_POWER", "ac")
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &laptop_home)
            .env("XDG_RUNTIME_DIR", root.join("run"))
            .env("GRUNTAS_NO_UPDATE_CHECK", "1")
            .env("GRUNTAS_API_URL", &api_url)
            .env("GRUNTAS_TOKEN", device_list::key(TOKEN, "laptop"))
            // The person at a terminal, as the debug build's suite stands in.
            .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
            .current_dir(&laptop_home)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let said = |o: &std::process::Output| {
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    };

    let out = run(&[
        "decide", "--brief", "b-1", "a", "-", "b", "a", "a", "--format", "human",
    ]);
    assert!(out.status.success(), "{}", said(&out));
    let shown = String::from_utf8_lossy(&out.stdout).to_string();
    for want in [
        "Brief b-1: 2 answered, 3 skipped",
        &format!("1. decision {} answered option a (Merge)", ids[0]),
        &format!("2. decision {} skipped: as you asked", ids[1]),
        &format!("3. decision {} answered option b (Wait)", ids[2]),
        &format!("4. decision {} skipped: it changed since the brief", ids[3]),
        "5. decision 0190f3c2-0000-4000-8000-000000000005 skipped: it is on desktop, which takes your answer on its own terminal",
    ] {
        assert!(shown.contains(want), "{want:?} in {shown}");
    }
    let s = held();
    let state = |i: usize| {
        (
            s.decision(&ids[i]).unwrap().state,
            s.decision(&ids[i])
                .unwrap()
                .answer
                .as_ref()
                .map(|a| (a.choice.clone(), a.by.kind)),
        )
    };
    use gruntas_client::protocol::OriginKind::Person;
    assert_eq!(
        state(0),
        (
            DecisionState::Answered,
            Some((Choice::Option("a".into()), Person))
        )
    );
    assert_eq!(state(1), (DecisionState::Open, None));
    assert_eq!(
        state(2),
        (
            DecisionState::Answered,
            Some((Choice::Option("b".into()), Person))
        )
    );
    assert_eq!(
        state(3),
        (DecisionState::Open, None),
        "the changed one is left open"
    );

    // Again: what is no longer open is skipped and named, as JSON too.
    let out = run(&["decide", "--brief", "b-1", "b", "a"]);
    assert!(out.status.success(), "{}", said(&out));
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{}", said(&out)));
    let data = v.get("data").unwrap_or(&v);
    assert_eq!(
        data["decisions"][0]["skipped"], "it is answered already",
        "{v}"
    );
    assert_eq!(data["decisions"][1]["answered"], "option a (Merge)", "{v}");
    assert_eq!(
        data["decisions"][2]["skipped"], "no answer given",
        "the rest are named too: {v}"
    );
    assert_eq!(
        held()
            .decision(&ids[0])
            .unwrap()
            .answer
            .as_ref()
            .unwrap()
            .choice,
        Choice::Option("a".into())
    );

    // The person replaces the sixth's answer under a rule, and is told so.
    let out = run(&["decide", &ids[5], "b", "--format", "human"]);
    assert!(out.status.success(), "{}", said(&out));
    assert!(said(&out).contains("is answered: option b (Wait), replacing Gruntas's answer under a rule (option a): the agent is handed yours to apply instead"), "{}", said(&out));
    // Applied, the same answer again says no more that it will be handed.
    // Through the store, which now holds the list (central state D4):
    // `lists.json` is its cache.
    let shared = gruntas_harness::sync::shared_lists::Shared::connect(
        gruntas_harness::sync::shared_lists::Keys {
            api: std::sync::Arc::new(people.client(&api_url, TOKEN, 0)),
            device: me,
            signing: laptop.signing_key().unwrap(),
            keys: laptop
                .user_keys()
                .unwrap()
                .unwrap()
                .verified_by(&chain)
                .unwrap(),
            chain: chain.clone(),
        },
    )
    .unwrap();
    let project = held().decision(&ids[5]).unwrap().project.clone();
    gruntas_harness::sync::shared_lists::update(
        &dir,
        jiff::Timestamp::now(),
        Some(&shared),
        Some(&project),
        |s, _| {
            s.resolve(
                &ids[5],
                gruntas_client::lists::Resolution::Applied,
                None,
                jiff::Timestamp::now(),
            )
            .map(drop)
        },
    )
    .unwrap()
    .unwrap();
    let out = run(&["decide", &ids[5], "b", "--format", "human"]);
    assert!(
        out.status.success() && !said(&out).contains("replacing"),
        "{}",
        said(&out)
    );

    // Wrong words, too many answers and an unknown brief are refused, answering nothing.
    for (args, code) in [
        (&["decide", "--brief", "b-1", "c", "x"][..], "bad_arguments"),
        (
            &["decide", "--brief", "b-1", "-", "-", "-", "-", "-", "-"],
            "bad_arguments",
        ),
        (&["decide", "--brief", "b-9", "a"], "unknown_brief"),
    ] {
        let out = run(args);
        assert!(
            !out.status.success() && said(&out).contains(code),
            "{args:?}: {}",
            said(&out)
        );
    }
    assert_eq!(state(3), (DecisionState::Open, None));
    let _ = std::fs::remove_dir_all(&root);
}

/// AS11 (D10, the skill's changes): the skill installed into every harness
/// tells workflows to give decisions a kind and to apply a rule answer as the
/// person's standing answer, a replacement of it instead.
#[test]
fn as11_the_skill_covers_rule_answers_and_decision_kinds() {
    let skill = include_str!("../../../skills/gruntas/SKILL.md");
    let section = skill
        .split_once("\n## Lists and decisions\n")
        .expect("the section")
        .1;
    let section = section.split_once("\n## ").map_or(section, |(s, _)| s);
    let words = section.split_whitespace().collect::<Vec<_>>().join(" ");
    for says in [
        "Give every decision a `kind`",
        "the same each time you ask one alike",
        "Set `reversible` only when the choice is easy to undo",
        "An answer Gruntas gave under a rule",
        "is the person's standing answer: apply it as theirs",
        "the person may replace it",
        "it is the one to apply",
        "gruntas decide --brief",
    ] {
        assert!(words.contains(says), "{says}");
    }
}

/// D11, R-AST-10: `gruntas ok <plan>` refuses off a terminal before it
/// reads anything; on one it prints the plan's stored steps, control and
/// bidirectional characters removed (when stored, and again when printed),
/// asks, writes nothing on a no, and on a yes writes the steps' hashes, the
/// time and the current epoch into the assistant record, signed there.
#[test]
#[cfg(all(feature = "harness", unix))]
fn as12_gruntas_ok_shows_the_stored_steps_cleaned_and_refuses_off_a_terminal() {
    use gruntas_client::assistant::{Notebook, Step, plans, seal_record};
    use gruntas_client::keystore::Keystore;
    let w = as08::World::new("ok");
    let (said, ok) = w.on_terminal(
        "laptop",
        &["assistant", "on", "--account", "claude:work"],
        "Turn the assistant on? [y/N]",
        "y",
    );
    assert!(ok, "{said}");
    let (record, _) = w.record().unwrap();
    // The designated laptop's daemon stores the plan a run proposed, with
    // a text that would reorder the line and colour the terminal.
    let desktop = w.device("desktop").to_string();
    let steps = vec![
        Step::Message {
            machine: desktop.clone(),
            session: "01a0ec7b-0000-7000-8000-0000000000a1".into(),
            text: "Ship billing\u{202e}gnillib pihs\u{202c} today\x1b[31m; the rest waits.".into(),
        },
        Step::Interrupt {
            machine: desktop.clone(),
            session: "01a0ec7b-0000-7000-8000-0000000000a2".into(),
        },
        Step::Delegate {
            machine: desktop,
            repository: "github.com/acme/app".into(),
            directory: "/src/app".into(),
            harness: "claude".into(),
            account: "claude:work".into(),
            model: "claude-opus-5-5".into(),
            text: "Write the release notes.\u{200b}".into(),
        },
    ];
    let mut notebook = Notebook {
        epoch: record.epoch,
        ..Notebook::default()
    };
    let plan = plans::propose(&mut notebook, &record, "p1", steps, jiff::Timestamp::now()).unwrap();
    let ks = Keystore::new(&w.home("laptop").join(".gruntas"));
    let (keys, chain) = (
        ks.user_keys().unwrap().unwrap(),
        ks.device_list().unwrap().unwrap(),
    );
    let sealed = seal_record(
        &notebook,
        w.person(),
        1,
        &w.device("laptop"),
        &ks.signing_key().unwrap(),
        &keys,
        chain.generation(),
    )
    .unwrap();
    w.put_notebook(&sealed);

    as08::refused_off_a_terminal(&w, "desktop", &["ok", "p1"]);
    let (said, ok) = w.on_terminal(
        "desktop",
        &["ok", "p1"],
        "Run these steps? Each runs once, within 30 minutes. [y/N]",
        "n",
    );
    assert!(
        !ok && w.record().unwrap().0.plans.is_empty(),
        "a no approves nothing: {said}"
    );
    let on = format!("on desktop ({})", &w.device("desktop").to_string()[..8]);
    let lines: [&str; 9] = [
        "Plan p1 · 3 steps:",
        &format!("1. Message session 01a0ec7b-0000-7000-8000-0000000000a1 {on}:"),
        "Ship billinggnillib pihs today[31m; the rest waits.",
        &format!("2. Interrupt session 01a0ec7b-0000-7000-8000-0000000000a2 {on}"),
        &format!("3. Start new work {on}"),
        "repository github.com/acme/app",
        "directory  /src/app",
        "harness claude, account claude:work, model claude-opus-5-5",
        "prompt: Write the release notes.",
    ];
    for line in lines {
        assert!(said.contains(line), "{line:?} in {said}");
    }
    // The plan as printed, up to the question, which the input draws.
    let end = said.find("prompt: Write the release notes.").unwrap()
        + "prompt: Write the release notes.".len();
    let shown = &said[..end];
    for c in ['\u{202e}', '\u{202c}', '\x1b', '\u{200b}'] {
        assert!(!shown.contains(c), "{c:?} printed: {shown:?}");
    }
    let (said, ok) = w.on_terminal("desktop", &["ok", "p1"], "[y/N]", "y");
    assert!(
        ok && said.contains("Plan p1 is approved: Gruntas runs its 3 steps once each"),
        "{said}"
    );
    let (r, _) = w.record().unwrap();
    let [a] = r.plans.as_slice() else {
        panic!("one approval: {r:?}")
    };
    assert_eq!(
        (a.plan.as_str(), &a.steps, a.epoch, a.device.clone()),
        ("p1", &plan.hashes(), 1, w.device("desktop").to_string())
    );
    assert!(plans::in_force(&r, "p1", jiff::Timestamp::now()).is_some());

    // A plan Gruntas never proposed is refused, naming it.
    let (said, ok) = w.on_terminal("desktop", &["ok", "p2"], "", "");
    assert!(
        !ok && said.contains("Gruntas proposed no plan \"p2\""),
        "{said}"
    );
}

/// AS14's world: AS08's, with the assistant on the laptop, and the
/// laptop's daemon writing the notebook as the designated machine does.
#[cfg(all(feature = "harness", unix))]
mod as14 {
    use super::as08::World;
    use super::pty::Pty;
    use gruntas_client::assistant::{Notebook, StoredRecommendation};
    use gruntas_client::keystore::Keystore;
    use gruntas_client::lists::{Decision, DecisionOption, DecisionState};
    use gruntas_harness::assistant::{Inputs, OpenDecision, RunKind, keep};
    use gruntas_harness::sync::records::{Keeper, Reader, Registry};
    use std::time::Duration;

    pub fn on(name: &str) -> World {
        let w = World::new(name);
        let (said, ok) = w.on_terminal(
            "laptop",
            &["assistant", "on", "--account", "claude:work"],
            "Turn the assistant on? [y/N]",
            "y",
        );
        assert!(ok, "{said}");
        w
    }

    /// `machine`'s keeper of the records, read through the registry as
    /// that machine, and what it signs with: `f` given them.
    pub fn as_machine<T>(
        w: &World,
        machine: &str,
        f: impl FnOnce(&mut Keeper, &Registry<'_>, &Reader<'_>, &gruntas_client::e2e::SigningKey) -> T,
    ) -> T {
        let ks = Keystore::new(&w.home(machine).join(".gruntas"));
        let (keys, chain, signing) = (
            ks.user_keys().unwrap().unwrap(),
            ks.device_list().unwrap().unwrap(),
            ks.signing_key().unwrap(),
        );
        let client = w.client(machine);
        let mut k = Keeper::new(w.device(machine), None);
        let reader = Reader {
            person: w.person(),
            keys: &keys,
            chain: &chain,
        };
        f(&mut k, &Registry(&client), &reader, &signing)
    }

    /// The notebook changed by `change`, written by the designated laptop.
    pub fn notebook(w: &World, change: impl FnMut(&mut Notebook)) {
        as_machine(w, "laptop", |k, store, reader, signing| {
            k.update_notebook(store, reader, signing, change).unwrap()
        });
    }

    pub fn decision(id: &str, question: &str, labels: &[&str]) -> Decision {
        Decision {
            id: id.into(),
            key: "k".into(),
            project: "github.com/acme/app".into(),
            list: "train".into(),
            task: None,
            kind: Some("merge-order".into()),
            question: question.into(),
            context: None,
            options: labels
                .iter()
                .zip(["a", "b", "c"])
                .map(|(l, id)| DecisionOption {
                    id: id.into(),
                    label: (*l).into(),
                })
                .collect(),
            recommendation: None,
            reversible: true,
            evidence: Vec::new(),
            blocks: Vec::new(),
            opened_by: "0190f3c2-0000-7000-8000-0000000000aa".into(),
            opened_at: "2026-11-29T08:00:00Z".into(),
            state: DecisionState::Open,
            answer: None,
            permission: None,
            group: None,
            resolved_at: None,
            asked_again: None,
        }
    }

    /// A brief run's output kept as brief `id`, the way the designated
    /// daemon keeps it (`assistant::keep`), over two open decisions, one
    /// on the laptop and one on the desktop, the first recommended on.
    pub fn brief(w: &World, id: &str, text: &str) {
        let decisions = vec![
            OpenDecision {
                machine: w.device("laptop").to_string(),
                decision: decision(
                    "0190f3c2-0000-7000-8000-000000000001",
                    "Which merge order?",
                    &["merge", "wait"],
                ),
            },
            OpenDecision {
                machine: w.device("desktop").to_string(),
                decision: decision(
                    "0190f3c2-0000-7000-8000-000000000002",
                    "Ship billing today?",
                    &["ship", "hold"],
                ),
            },
        ];
        let inputs = Inputs {
            decisions,
            ..Inputs::default()
        };
        let (laptop, now) = (
            w.device("laptop").to_string(),
            jiff::Timestamp::now().to_string(),
        );
        notebook(w, |n| {
            keep(RunKind::Brief, &inputs, text, id, &now, n);
            n.recommendations = vec![StoredRecommendation {
                machine: laptop.clone(),
                decision: "0190f3c2-0000-7000-8000-000000000001".into(),
                option: "a".into(),
                why: "Both are green and reviewed.".into(),
                evidence: Vec::new(),
            }];
            n.matches = (0..4)
                .map(|i| gruntas_client::assistant::Match {
                    decision: format!("d{i}"),
                    at: now.clone(),
                    matched: i < 3,
                })
                .collect();
        });
    }

    /// `gruntas <args>` on `machine`'s terminal, asking nothing: what it
    /// showed, and whether it succeeded.
    pub fn at_terminal(w: &World, machine: &str, args: &[&str]) -> (String, bool) {
        let mut t = Pty::spawn(w.gruntas(machine, args), 160, 50);
        let status = t
            .wait(Duration::from_secs(30))
            .unwrap_or_else(|| panic!("{args:?} did not end: {:?}", t.text()));
        (t.text(), status.success())
    }

    /// `gruntas <args>` off a terminal, in human words unless it asks for
    /// JSON: its stdout, its stderr, and whether it succeeded.
    pub fn out(w: &World, machine: &str, args: &[&str]) -> (String, String, bool) {
        let mut c = w.gruntas(machine, args);
        if !args.contains(&"--json") {
            c.args(["--format", "human"]);
        }
        let o = c.output().unwrap();
        (
            String::from_utf8_lossy(&o.stdout).into(),
            String::from_utf8_lossy(&o.stderr).into(),
            o.status.success(),
        )
    }
}

/// D15, R-AST-13: `gruntas brief` shows the latest brief: its id, what
/// Gruntas wrote, the open decisions numbered with its recommendations and
/// the match score, and how to answer them in one line. `--refresh` asks
/// for a new one through the assistant record, on a terminal only; the
/// designated daemon starts one brief run for the ask, whose brief
/// `gruntas brief` then shows.
#[test]
#[cfg(all(feature = "harness", unix))]
fn as14_gruntas_brief_shows_numbered_decisions_the_score_and_its_id_and_refresh_makes_one() {
    use gruntas_harness::sync::triggers::{Starter, Trigger, Triggers};
    let w = as14::on("brief");
    let (said, _, ok) = as14::out(&w, "desktop", &["brief"]);
    assert!(
        ok && said.contains("No brief yet: Gruntas writes the first at 08:30 on laptop"),
        "{said}"
    );

    as14::brief(
        &w,
        "b-1",
        "Gruntas answered 4 overnight.\nBilling is waiting on you.",
    );
    let (said, err, ok) = as14::out(&w, "desktop", &["brief"]);
    assert!(ok, "{err}");
    for line in [
        "Brief b-1 · ",
        "Gruntas answered 4 overnight.\nBilling is waiting on you.",
        "Waiting on you:",
        "  1. Which merge order?  (on laptop)",
        "     a) merge   b) wait",
        "     Gruntas recommends a (merge): Both are green and reviewed.",
        "  2. Ship billing today?  (on desktop)",
        "Answer them in one line: gruntas decide --brief b-1 <a-f|-> <a-f|->",
        "Gruntas recommended what you chose 3 of 4 times in the last 30 days.",
    ] {
        assert!(said.contains(line), "{line:?} in {said}");
    }
    assert!(
        !said.contains("offline") && !err.contains("Keep it on"),
        "{said}{err}"
    );
    let (json, _, _) = as14::out(&w, "desktop", &["brief", "--json"]);
    let v: serde_json::Value =
        serde_json::from_str::<serde_json::Value>(&json).unwrap()["data"].clone();
    assert_eq!(
        (
            v["brief"]["id"].as_str(),
            v["brief"]["decisions"][0]["recommendation"]["option"].as_str(),
            v["score"]["matched"].as_u64()
        ),
        (Some("b-1"), Some("a"), Some(3)),
        "{json}"
    );

    // --refresh writes the record: off a terminal, refused before anything.
    as08::refused_off_a_terminal(&w, "desktop", &["brief", "--refresh"]);
    assert!(w.record().unwrap().0.brief_asked.is_none());
    let (said, ok) = as14::at_terminal(&w, "desktop", &["brief", "--refresh"]);
    assert!(
        ok && said.contains("Asked laptop for a new brief"),
        "{said}"
    );
    let (record, _) = w.record().unwrap();
    let asked = record
        .brief_asked
        .clone()
        .expect("the ask is in the record");
    assert_eq!(record.epoch, 1, "an ask keeps the epoch");

    // The designated daemon starts one brief for the ask, once.
    #[derive(Default)]
    struct Runs(Vec<Trigger>);
    impl Starter for Runs {
        fn start(&mut self, t: Trigger) {
            self.0.push(t);
        }
    }
    let dir = w.home("laptop").join("daemon");
    std::fs::create_dir_all(&dir).unwrap();
    let mut triggers = Triggers::load(&dir, jiff::tz::TimeZone::UTC);
    let mut runs = Runs::default();
    for _ in 0..2 {
        triggers.asked(jiff::Timestamp::now(), Some(&asked), &mut runs);
    }
    assert_eq!(
        runs.0,
        [Trigger::Asked { gaps: Vec::new() }],
        "one brief for one ask"
    );
    // Asks are told apart, not ordered (another device's clock may be
    // behind); one older than a day starts nothing.
    let behind = jiff::Timestamp::now()
        .checked_sub(jiff::SignedDuration::from_mins(30))
        .unwrap()
        .to_string();
    triggers.asked(jiff::Timestamp::now(), Some(&behind), &mut runs);
    assert_eq!(
        runs.0.len(),
        2,
        "a second ask, from a clock behind, starts a second brief"
    );
    triggers.asked(
        jiff::Timestamp::now(),
        Some("2026-01-01T00:00:00Z"),
        &mut runs,
    );
    assert_eq!(runs.0.len(), 2, "a stale ask starts none");
    as14::brief(&w, "b-2", "Nothing new since this morning.");
    let (said, _, ok) = as14::out(&w, "desktop", &["brief"]);
    assert!(
        ok && said.contains("Brief b-2 · ")
            && said.contains("Nothing new since this morning.")
            && !said.contains("b-1"),
        "{said}"
    );

    // With the designated machine offline, it still shows, and says runs wait.
    w.client("laptop").delete_presence().unwrap();
    let (said, _, ok) = as14::out(&w, "desktop", &["brief"]);
    assert!(
        ok && said.contains("Brief b-2")
            && said.contains("laptop is offline: Gruntas's runs wait until it is back."),
        "{said}"
    );
}

/// D13: `gruntas brief` asks to keep the assistant on only in the lease's
/// last 3 days and only on a terminal; Enter is a no and renews nothing,
/// a yes renews the lease and keeps the epoch.
#[test]
#[cfg(all(feature = "harness", unix))]
fn as14_the_lease_prompt_appears_only_in_the_last_3_days_and_only_on_a_terminal() {
    let w = as14::on("lease-prompt");
    let (said, ok) = as14::at_terminal(&w, "laptop", &["brief"]);
    assert!(
        ok && !said.contains("Keep it on"),
        "a fresh lease asks nothing: {said}"
    );

    let lease_started = |days: i64| {
        let started = jiff::Timestamp::now()
            .checked_sub(jiff::SignedDuration::from_hours(days * 24))
            .unwrap()
            .to_string();
        as14::as_machine(&w, "laptop", |k, store, reader, signing| {
            // Under a new epoch: within one, a lease start only moves
            // forward (TG04, D14), so a lease aged in place would be held
            // to the one before it.
            k.update_assistant(store, reader, signing, |r| {
                r.epoch += 1;
                let d = r.designation.as_mut().unwrap();
                d.epoch = r.epoch;
                d.lease_start = started.clone();
            })
            .unwrap()
        });
        started
    };
    // 26 days in: 4 days left, no question yet.
    lease_started(26);
    let (said, ok) = as14::at_terminal(&w, "laptop", &["brief"]);
    assert!(
        ok && !said.contains("Keep it on"),
        "before the last 3 days it asks nothing: {said}"
    );
    // 28 days in.
    let started = lease_started(28);
    let (_, revision) = w.record().unwrap();
    let (said, err, ok) = as14::out(&w, "laptop", &["brief"]);
    assert!(
        ok && !said.contains("Keep it on") && !err.contains("Keep it on"),
        "off a terminal it never asks: {said}{err}"
    );

    let (said, ok) = w.on_terminal(
        "desktop",
        &["brief"],
        "Keep it on for 30 more days? [y/N]",
        "",
    );
    assert!(
        ok && said.contains("The assistant has been on since")
            && said.contains("on laptop")
            && said.contains("Not renewed"),
        "{said}"
    );
    assert_eq!(w.record().unwrap().1, revision, "Enter is a no");

    let epoch = w.record().unwrap().0.epoch;
    let (said, ok) = w.on_terminal(
        "desktop",
        &["brief"],
        "Keep it on for 30 more days? [y/N]",
        "y",
    );
    assert!(
        ok && said.contains(&format!("The epoch is unchanged ({epoch})")),
        "{said}"
    );
    let (r, _) = w.record().unwrap();
    let d = r.current().unwrap();
    assert!(
        r.epoch == epoch && d.lease_start > started,
        "renewed, the epoch kept: {r:?}"
    );
    let (said, ok) = as14::at_terminal(&w, "laptop", &["brief"]);
    assert!(
        ok && !said.contains("Keep it on"),
        "renewed, it asks no more: {said}"
    );
}

/// D15: `gruntas focus` writes the record on a terminal only, and says when
/// the designated machine is offline; bare, it says the focus anywhere.
/// The status line's segment is the notebook's counts, with `paused` until
/// a `resume`.
#[test]
#[cfg(all(feature = "harness", unix))]
fn as14_focus_writes_on_a_terminal_only_and_the_status_line_shows_the_segment_and_paused() {
    use gruntas_client::assistant::{Pause, PauseReason, StatusCounts};
    use gruntas_harness::assistant::status;
    let w = as14::on("focus");
    as08::refused_off_a_terminal(&w, "desktop", &["focus", "billing ships today"]);
    assert_eq!(w.record().unwrap().0.focus, None);
    let (said, ok) = as14::at_terminal(&w, "desktop", &["focus", "billing", "ships", "today"]);
    assert!(
        ok && said.contains("Gruntas's focus is now: billing ships today")
            && !said.contains("offline"),
        "{said}"
    );
    assert_eq!(
        w.record().unwrap().0.focus.as_deref(),
        Some("billing ships today")
    );
    let (said, _, ok) = as14::out(&w, "server", &["focus"]);
    assert!(
        ok && said.contains("Gruntas's focus: billing ships today"),
        "{said}"
    );

    w.client("laptop").delete_presence().unwrap();
    let (said, ok) = as14::at_terminal(&w, "desktop", &["focus", "the rest waits"]);
    assert!(
        ok && said.contains("laptop is offline: Gruntas's runs wait until it is back"),
        "{said}"
    );
    assert_eq!(
        w.record().unwrap().0.focus.as_deref(),
        Some("the rest waits")
    );

    // The status line: what each machine's daemon keeps for the plugin.
    as14::notebook(&w, |n| {
        n.counts = StatusCounts {
            open_decisions: 2,
            rule_answers: 3,
            failed_lists: 0,
            at: None,
        };
        n.pause = Some(Pause {
            reason: PauseReason::RuleAnswers,
            since: jiff::Timestamp::now().to_string(),
        });
    });
    let segment = |w: &as08::World| {
        as14::as_machine(w, "desktop", |k, store, reader, _| {
            // Off, the notebook is refused as the designated machine's no more.
            let _ = k.refresh(store, reader);
            status::segment(
                k.assistant().map(|o| &o.record),
                k.notebook().map(|o| &o.record),
            )
        })
    };
    let s = segment(&w).expect("a segment while the assistant is on");
    assert_eq!(
        (s.text.as_str(), s.tone),
        (
            "2 waiting on you · 3 answered by rules · paused",
            status::Tone::Warning
        )
    );
    let dir = w.home("desktop").join("daemon");
    std::fs::create_dir_all(&dir).unwrap();
    status::keep(&dir, Some(&s), jiff::Timestamp::now());
    let held: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join(status::FILE)).unwrap()).unwrap();
    assert_eq!(
        (&held["text"], &held["tone"]),
        (
            &serde_json::json!("2 waiting on you · 3 answered by rules · paused"),
            &serde_json::json!("warning")
        )
    );

    let resumed = w
        .gruntas("desktop", &["assistant", "resume"])
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .output()
        .unwrap();
    assert!(resumed.status.success(), "{resumed:?}");
    assert_eq!(
        segment(&w).unwrap().text,
        "2 waiting on you · 3 answered by rules",
        "a resume lifts the pause"
    );

    let off = w
        .gruntas("server", &["assistant", "off"])
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .output()
        .unwrap();
    assert!(off.status.success(), "{off:?}");
    assert_eq!(segment(&w), None, "off, no segment");
}

/// AS15's world: the stand-in registry and the person's machines, each a
/// home of its own with its `gruntas host serve` up, as `/gruntas` meets
/// them. The desk is the assistant's machine, its account `claude:work`
/// the fake `claude` (gruntas-harness's `fake-claude-assistant`) playing
/// `script`; the laptop is where the person asks, from an attended
/// session this test stands in for (the session's harness is this test).
#[cfg(all(feature = "harness", unix))]
mod as15 {
    use super::device_list::{self, People};
    use gruntas_client::assistant::{AssistantRecord, Designation, Notebook};
    use gruntas_client::keystore::Keystore;
    use gruntas_client::protocol::Attendance;
    use gruntas_harness::sync::records::{Keeper, Reader, Registry};
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    pub const TOKEN: &str = "krowk_sk_assistant_ask_000000000000000";
    pub const DESK: usize = 0;
    pub const LAPTOP: usize = 1;
    /// A third machine, on the list and never up.
    pub const GONE: usize = 2;
    pub const SESSION: &str = "01a0ec7b-0000-7000-8000-0000000000e1";
    pub const DECISION: &str = "0190f3c2-0000-4000-8000-0000000000e1";

    pub struct Home {
        pub home: PathBuf,
        run: PathBuf,
        serve: Option<Child>,
    }

    pub struct World {
        _registry: gruntas_devregistry::Running,
        pub api: String,
        root: PathBuf,
        pub people: People,
        pub homes: Vec<Home>,
    }

    impl World {
        /// The machines, the desk's account playing `script`.
        pub fn new(name: &str, script: &str) -> World {
            let registry = gruntas_devregistry::start(
                std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
                Default::default(),
            )
            .unwrap();
            let api = format!("{}/v1", registry.url());
            let root =
                std::env::temp_dir().join(format!("gruntas-as15-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let account = gruntas_client::e2e::AccountKey::generate();
            let mut w = World {
                _registry: registry,
                api,
                root,
                people: People::default(),
                homes: Vec::new(),
            };
            for machine in ["desk", "laptop", "gone"] {
                let home = w.root.join(machine);
                std::fs::create_dir_all(home.join(".gruntas")).unwrap();
                let ks = Keystore::new(&home.join(".gruntas"));
                ks.recover(gruntas_client::e2e::AccountKey::from_bytes(
                    *account.as_bytes(),
                ))
                .unwrap();
                w.people.enlist(&ks, machine);
                // Short, for the daemon's socket.
                let run = PathBuf::from(format!(
                    "/tmp/gruntas-as15-{name}-{machine}-{}",
                    std::process::id()
                ));
                let _ = std::fs::remove_dir_all(&run);
                std::fs::create_dir_all(&run).unwrap();
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
                w.homes.push(Home {
                    home,
                    run,
                    serve: None,
                });
            }
            w.people.publish(&w.api.clone(), TOKEN);
            w.account(script);
            std::fs::write(w.homes[LAPTOP].home.join(".gruntas/config.json"), "{}").unwrap();
            w
        }

        /// The desk's account `claude:work`, the fake playing `script`.
        pub fn account(&self, script: &str) {
            let fake = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../gruntas-harness/tests/fixtures/claude/fake-claude-assistant");
            let config = serde_json::json!({ "instances": { "claude:work": {
                "kind": "claude-code",
                "binary": fake.display().to_string(),
                "configDir": self.root.join("desk/claude-work").display().to_string(),
                "env": { "FAKE_ASSISTANT_SCRIPT": script, "FAKE_ASSISTANT_LOG": self.root.join("fake.log").display().to_string() },
            } } });
            std::fs::write(
                self.homes[DESK].home.join(".gruntas/config.json"),
                config.to_string(),
            )
            .unwrap();
        }

        pub fn env(&self, i: usize) -> Vec<(String, String)> {
            let h = &self.homes[i];
            vec![
                ("HOME".into(), h.home.display().to_string()),
                ("XDG_RUNTIME_DIR".into(), h.run.display().to_string()),
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("GRUNTAS_NO_UPDATE_CHECK".into(), "1".into()),
                ("GRUNTAS_HOST_IDLE".into(), "0".into()),
                ("GRUNTAS_TEST_POWER".into(), "ac".into()),
                ("GRUNTAS_API_URL".into(), self.api.clone()),
                (
                    "GRUNTAS_TOKEN".into(),
                    device_list::key(TOKEN, ["desk", "laptop", "gone"][i]),
                ),
                ("GRUNTAS_RELAY_URL".into(), "ws://127.0.0.1:9".into()),
                (
                    "GRUNTAS_TAILSCALE_SOCKET".into(),
                    h.run.join("no-tailscaled.sock").display().to_string(),
                ),
                // The day the requests are counted in, the test's `today` too:
                // a `TZ` of the runner's, which the cleared environment
                // drops, would put the test and the machines on two days.
                ("TZ".into(), "UTC".into()),
            ]
        }

        pub fn command(&self, i: usize, args: &[&str]) -> Command {
            let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
            c.args(args)
                .env_clear()
                .envs(self.env(i))
                .current_dir(&self.homes[i].home);
            c
        }

        /// `gruntas <args>` on machine `i`, off a terminal: its code, stdout and stderr.
        pub fn run(&self, i: usize, args: &[&str]) -> (i32, String, String) {
            let out = self.command(i, args).stdin(Stdio::null()).output().unwrap();
            (
                out.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&out.stdout).into(),
                String::from_utf8_lossy(&out.stderr).into(),
            )
        }

        pub fn device(&self, i: usize) -> String {
            self.people.chain().devices()[i].id().to_string()
        }

        /// Machine `i`'s host daemon up, and announced.
        pub fn serve(&mut self, i: usize) {
            let log = std::fs::File::create(self.homes[i].run.join("serve.log")).unwrap();
            let c = self
                .command(i, &["host", "serve"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(log)
                .spawn()
                .unwrap();
            self.homes[i].serve = Some(c);
            let device = self.device(i);
            self.until(&format!("machine {i} announced"), i, || {
                self.people
                    .client(&self.api, TOKEN, LAPTOP)
                    .list_presences()
                    .is_ok_and(|p| {
                        p.iter()
                            .any(|p| p.online && p.device.eq_ignore_ascii_case(&device))
                    })
            });
        }

        pub fn until(&self, what: &str, i: usize, mut done: impl FnMut() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(60);
            while !done() {
                assert!(Instant::now() < deadline, "{what}: never\n{}", self.logs(i));
                std::thread::sleep(Duration::from_millis(200));
            }
        }

        pub fn logs(&self, i: usize) -> String {
            let mut out =
                std::fs::read_to_string(self.homes[i].run.join("serve.log")).unwrap_or_default();
            out += &std::fs::read_to_string(self.homes[i].home.join(".gruntas/host.log"))
                .unwrap_or_default();
            out + &std::fs::read_to_string(self.root.join("fake.log")).unwrap_or_default()
        }

        /// A session on machine `i` whose harness is this test, registered
        /// with its daemon as `attendance` says.
        pub fn session(&self, i: usize, attendance: Option<Attendance>) {
            use gruntas_harness::protocol::{Activity, PluginHarness, Registration};
            let env: std::collections::HashMap<String, String> = self.env(i).into_iter().collect();
            let socket =
                gruntas_harness::daemon::socket(&|k| env.get(k).cloned().unwrap_or_default())
                    .unwrap();
            let reg = Registration {
                session_id: SESSION.into(),
                harness: PluginHarness::Claude,
                harness_pid: Some(std::process::id()),
                config_home: None,
                cwd: Some(self.homes[i].home.display().to_string()),
                repository: None,
                transcript_path: None,
                attendance,
            };
            gruntas_harness::hook::send(
                &socket,
                &self.homes[i].home.display().to_string(),
                "test",
                Activity::Register(reg.clone()),
            )
            .unwrap();
            // The daemon answers a registration before its registry file is
            // written (off its loop, `registry_changed`), and `assistant ask`
            // reads that file: a hook registers long before the person types
            // `/gruntas`, so wait, as that time would, for the file to say it.
            let dir =
                gruntas_harness::daemon::dir(&|k| env.get(k).cloned().unwrap_or_default()).unwrap();
            self.until(
                &format!("the session registered on machine {i} as {attendance:?}"),
                i,
                || {
                    gruntas_harness::daemon::registry::Registry::read(&dir).get(SESSION)
                        == Some(&reg)
                },
            );
        }

        /// An open decision in the desk's lists.
        pub fn decision(&self) {
            use gruntas_client::lists::NewDecision;
            use gruntas_harness::daemon::lists::{Claim, Store};
            let env: std::collections::HashMap<String, String> =
                self.env(DESK).into_iter().collect();
            let dir =
                gruntas_harness::daemon::dir(&|k| env.get(k).cloned().unwrap_or_default()).unwrap();
            let now = jiff::Timestamp::now();
            Store::update(&dir, now, |s| {
                s.put(
                    "github.com/someone/billing",
                    "train",
                    Claim {
                        title: "Train".into(),
                        holder: "01a0ec7b-0000-7000-8000-0000000000b2".into(),
                        ..Claim::default()
                    },
                    now,
                )?;
                let ask = NewDecision {
                    key: "q".into(),
                    question: "Merge billing now?".into(),
                    options: vec!["Merge".into(), "Wait".into()],
                    ..NewDecision::default()
                };
                s.ask(
                    "github.com/someone/billing",
                    "train",
                    ask,
                    "01a0ec7b-0000-7000-8000-0000000000b2",
                    now,
                    || DECISION.into(),
                )
                .map(drop)
            })
            .unwrap()
            .unwrap();
        }

        /// Waits until machine `i`'s lists hold the desk's decision: the
        /// desk's own, or the store's copy another machine took up.
        pub fn holds_decision(&self, i: usize) {
            use gruntas_client::host_command::ListsQuery;
            let env: std::collections::HashMap<String, String> = self.env(i).into_iter().collect();
            let dir =
                gruntas_harness::daemon::dir(&|k| env.get(k).cloned().unwrap_or_default()).unwrap();
            self.until(&format!("machine {i} holds the decision"), i, || {
                gruntas_harness::daemon::lists::read_page(
                    &dir,
                    &ListsQuery::default(),
                    jiff::Timestamp::now(),
                )
                .is_ok_and(|p| p.decisions.iter().any(|d| d.id == DECISION))
            });
        }

        fn keeper(
            &self,
            i: usize,
            change: impl FnOnce(
                &mut Keeper,
                &Registry<'_>,
                &Reader<'_>,
                &gruntas_client::e2e::SigningKey,
            ),
        ) {
            let ks = Keystore::new(&self.homes[i].home.join(".gruntas"));
            let api = self.people.client(&self.api, TOKEN, i);
            let person = api.user_id().unwrap();
            let chain = ks.device_list().unwrap().unwrap();
            let keys = ks
                .user_keys()
                .unwrap()
                .unwrap()
                .verified_by(&chain)
                .unwrap();
            let reader = Reader {
                person: &person,
                keys: &keys,
                chain: &chain,
            };
            let mut k = Keeper::new(ks.device().unwrap().unwrap().id(), None);
            change(&mut k, &Registry(&api), &reader, &ks.signing_key().unwrap());
        }

        /// The assistant on machine `on`, reaching the desk and the laptop,
        /// its lease started now; `notebook` its notebook to start from, if any.
        pub fn designate(&self, on: usize, notebook: Option<Notebook>) {
            let now = jiff::Timestamp::now();
            let record = AssistantRecord {
                epoch: 1,
                designation: Some(Designation {
                    device: self.device(on),
                    account: "claude:work".into(),
                    harness: None,
                    epoch: 1,
                    previous: None,
                    reach: vec![self.device(DESK), self.device(LAPTOP)],
                    lease_start: now.to_string(),
                    brief: "08:30".into(),
                }),
                ..AssistantRecord::default()
            };
            // Written from the laptop's terminal; the notebook by the
            // designated machine, as only it may.
            self.keeper(LAPTOP, |k, store, reader, signing| {
                k.update_assistant(store, reader, signing, |r| *r = record.clone())
                    .unwrap();
            });
            if let Some(notebook) = notebook {
                self.keeper(on, |k, store, reader, signing| {
                    k.update_notebook(store, reader, signing, |n| *n = notebook.clone())
                        .unwrap();
                });
            }
        }

        /// The notebook as the laptop reads it.
        pub fn notebook(&self) -> Notebook {
            let mut held = None;
            self.keeper(LAPTOP, |k, store, reader, _| {
                assert!(k.refresh(store, reader).is_empty());
                held = k.notebook().map(|o| o.record.clone());
            });
            held.unwrap_or_default()
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            for i in 0..self.homes.len() {
                let _ = self
                    .command(i, &["host", "stop", "--force"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                if let Some(mut c) = self.homes[i].serve.take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                let _ = std::fs::remove_dir_all(&self.homes[i].run);
            }
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

/// AS15 (D15, R-AST-13): `/gruntas brief me` (the mod's
/// `gruntas assistant ask brief me`) in an attended session on the laptop
/// returns the brief a run on the desk wrote, with the desk's open
/// decision numbered and the command that answers it; the brief is the
/// notebook's newest, and the request is counted.
#[cfg(all(feature = "harness", unix))]
#[test]
fn as15_gruntas_brief_me_on_another_machine_returns_a_brief_from_the_designated_one() {
    use as15::{DECISION, DESK, LAPTOP, World};
    let mut w = World::new(
        "brief",
        "say Morning. Billing waits on you; the rest moves.",
    );
    w.decision();
    w.serve(DESK);
    w.serve(LAPTOP);
    w.designate(DESK, Some(Default::default()));
    w.session(LAPTOP, None);
    // The laptop holds the store's copy of the desk's list before the ask,
    // so its answer repeats the decision every time, not only when its
    // sync wins the race: the brief still numbers it once.
    w.holds_decision(LAPTOP);

    let (code, out, err) = w.run(
        LAPTOP,
        &["assistant", "ask", "brief", "me", "--format", "human"],
    );
    assert_eq!(code, 0, "{out}{err}\n{}", w.logs(DESK));
    assert!(
        !err.contains("asked Gruntas"),
        "the progress line is for a terminal: {err}"
    );
    let nb = w.notebook();
    let brief = nb.briefs.last().expect("the brief is kept in the notebook");
    assert_eq!(
        (brief.text.as_str(), brief.decisions.len()),
        ("Morning. Billing waits on you; the rest moves.", 1)
    );
    assert_eq!(brief.decisions[0].decision, DECISION);
    assert!(
        out.starts_with("Morning. Billing waits on you; the rest moves.\n"),
        "{out}"
    );
    assert!(
        out.contains("1. Merge billing now?\na Merge · b Wait"),
        "{out}"
    );
    assert!(
        out.contains(&format!("gruntas decide --brief {} <option|-…>", brief.id)),
        "{out}"
    );
    assert_eq!(nb.caps.requests, 1, "the request is counted");
    // The run was a brief run on the desk, on the account's default model.
    let log = w.logs(DESK);
    assert!(
        log.contains("This is the brief run.") && log.contains("Merge billing now?"),
        "{log}"
    );

    // JSON says which brief.
    let (code, out, err) = w.run(LAPTOP, &["assistant", "ask", "brief", "--json"]);
    assert_eq!(code, 0, "{out}{err}\n{}", w.logs(DESK));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["data"]["machine"], "desk");
    assert_eq!(
        v["data"]["brief"].as_str(),
        w.notebook().briefs.last().map(|b| b.id.as_str())
    );
}

/// AS15 (D11, D15): an intent comes back with the plan the run proposed,
/// its id and the `gruntas ok` command that approves it; the plan is kept
/// in the notebook, proposed, and nothing is approved.
#[cfg(all(feature = "harness", unix))]
#[test]
fn as15_an_intent_returns_a_plan_id_and_its_gruntas_ok_command() {
    use as15::{DESK, LAPTOP, World};
    let mut w = World::new("plan", "");
    // The fake's script names the desk by its device id.
    let step = serde_json::json!({ "steps": [{ "type": "message", "machine": w.device(DESK), "session": "01a0ec7b-0000-7000-8000-0000000000b2", "text": "Ship billing first; the rest waits." }] });
    w.account(&format!("call mcp__gruntas-assistant__assistant_propose_plan {step}\nsay Billing ships today; I would tell its session so."));
    w.serve(DESK);
    w.serve(LAPTOP);
    w.designate(DESK, Some(Default::default()));
    w.session(LAPTOP, None);

    let (code, out, err) = w.run(
        LAPTOP,
        &[
            "assistant",
            "ask",
            "billing",
            "ships",
            "today,",
            "the",
            "rest",
            "waits",
            "--json",
        ],
    );
    assert_eq!(code, 0, "{out}{err}\n{}", w.logs(DESK));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let plan = v["data"]["plan"].as_str().expect("a plan id").to_string();
    let text = v["data"]["text"].as_str().unwrap();
    assert!(
        text.starts_with("Billing ships today; I would tell its session so."),
        "{text}"
    );
    assert!(
        text.ends_with(&format!("approve it on a terminal with gruntas ok {plan}")),
        "{text}"
    );
    let nb = w.notebook();
    let kept = nb
        .plans
        .iter()
        .find(|p| p.id == plan)
        .expect("the plan is kept, proposed");
    assert_eq!(kept.steps.len(), 1);
    assert!(
        w.logs(DESK).contains("This is a request run"),
        "a request run, not a brief"
    );
    assert_eq!(nb.caps.requests, 1);
}

/// AS15 (D15): Codex has no `/gruntas` — its plugin carries no slash
/// commands — and the help says so; `/gruntas` is Claude Code's, answered
/// by the plugin's mod as the skill's command.
#[test]
fn as15_codex_runs_gruntas_or_the_limitation_is_documented() {
    let codex: serde_json::Value =
        serde_json::from_str(include_str!("../../../.codex-plugin/plugin.json")).unwrap();
    assert!(
        codex.get("commands").is_none(),
        "Codex's plugin declares no commands: {codex}"
    );
    let module = include_str!("../../../hooks/usage.ts");
    assert!(
        module.contains("export const ASK_COMMAND = 'gruntas:gruntas'")
            && module.contains("'gruntas', 'assistant', 'ask', '--format', 'human', '--', words"),
        "the mod answers /gruntas"
    );
    #[cfg(all(feature = "harness", unix))]
    {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_gruntas"))
            .args(["help", "assistant", "--all"])
            .env("GRUNTAS_NO_UPDATE_CHECK", "1")
            .output()
            .unwrap();
        let help = String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(help.contains("Codex has no /gruntas: its plugins carry no slash commands, so ask from Claude Code"), "{help}");
        assert!(
            help.contains("ask <words…> Ask Gruntas, as /gruntas <words> in Claude Code does"),
            "{help}"
        );
    }
}

/// AS15 (D15): a request from an unattended session is refused, by the
/// asking machine and by the designated one; the 31st of the day is
/// refused; and a designated machine that is offline is said at once.
#[cfg(all(feature = "harness", unix))]
#[test]
fn as15_an_unattended_request_and_the_31st_in_a_day_are_refused() {
    use as15::{DESK, GONE, LAPTOP, World};
    use gruntas_client::assistant::{CapCounters, Notebook};
    use gruntas_client::host_command::{AssistantAsk, HostAnswer, HostCommand};
    use gruntas_client::protocol::{Attendance, Origin, OriginKind};
    let mut w = World::new("refused", "say nothing");
    w.serve(DESK);
    w.serve(LAPTOP);
    let today =
        gruntas_harness::assistant::caps::day(jiff::Timestamp::now(), &jiff::tz::TimeZone::UTC);
    w.designate(
        DESK,
        Some(Notebook {
            caps: CapCounters {
                day: today,
                requests: 29,
                ..CapCounters::default()
            },
            ..Notebook::default()
        }),
    );

    // Not from a session at all (a script), nor from an unattended one.
    let (code, _, err) = w.run(LAPTOP, &["assistant", "ask", "brief", "me"]);
    assert!(
        code != 0 && err.contains("unattended") && err.contains("/gruntas <words>"),
        "{err}"
    );
    w.session(LAPTOP, Some(Attendance::Unattended));
    let (code, _, err) = w.run(LAPTOP, &["assistant", "ask", "brief", "me"]);
    assert!(
        code != 0 && err.contains("unattended") && err.contains("runs unattended"),
        "{err}"
    );
    // The designated machine refuses one that says so itself.
    let laptop = w.people.chain().devices()[LAPTOP].id();
    let a = gruntas_harness::sync::announce::Announcer {
        api: std::sync::Arc::new(w.people.client(&w.api, as15::TOKEN, LAPTOP)),
        keys: gruntas_client::user_key::UserKeys::new(w.people.user().clone(), []).unwrap(),
        chain: w.people.chain().clone(),
        device: laptop,
    };
    let origin = Origin {
        role: None,
        kind: OriginKind::Agent,
        session_id: Some(as15::SESSION.into()),
        device: None,
        attendance: Some(Attendance::Unattended),
        via: None,
    };
    let desk = w.people.chain().devices()[DESK].id();
    let answer = gruntas_harness::sync::god::ask(
        &a,
        &desk,
        "desk",
        &HostCommand::AssistantRequest(AssistantAsk {
            text: "brief me".into(),
            origin,
        }),
        std::time::Duration::from_secs(60),
    )
    .unwrap();
    assert!(
        matches!(&answer, HostAnswer::Refused { code, .. } if code == "unattended"),
        "{answer:?}"
    );
    assert_eq!(w.notebook().caps.requests, 29, "nothing counted");

    // The 30th runs; the 31st is refused, saying why.
    w.session(LAPTOP, None);
    let (code, out, err) = w.run(LAPTOP, &["assistant", "ask", "brief", "me"]);
    assert_eq!(code, 0, "{out}{err}\n{}", w.logs(DESK));
    assert_eq!(w.notebook().caps.requests, 30);
    let (code, _, err) = w.run(LAPTOP, &["assistant", "ask", "what", "did", "you", "do?"]);
    assert!(
        code != 0
            && err.contains("requests_used")
            && err.contains("today's 30 requests to Gruntas are used"),
        "{err}"
    );
    assert_eq!(w.notebook().caps.requests, 30);

    // The assistant on a machine that is not up: said at once, nothing sent.
    w.designate(GONE, None);
    let at = std::time::Instant::now();
    let (code, _, err) = w.run(LAPTOP, &["assistant", "ask", "brief", "me"]);
    assert!(at.elapsed() < std::time::Duration::from_secs(10), "at once");
    assert!(
        code != 0
            && err.contains("assistant_offline")
            && err.contains("gone, the assistant's machine, is offline, so nothing was sent"),
        "{err}"
    );

    // Turned off, the record keeps its last designation under the old
    // epoch: off is said, and nothing is sent.
    let mut t = pty::Pty::spawn(w.command(LAPTOP, &["assistant", "off"]), 120, 40);
    assert!(
        t.wait(std::time::Duration::from_secs(30))
            .is_some_and(|s| s.success()),
        "{:?}",
        t.text()
    );
    let (code, _, err) = w.run(LAPTOP, &["assistant", "ask", "brief", "me"]);
    assert!(
        code != 0 && err.contains("assistant_off") && err.contains("The assistant is off"),
        "{err}"
    );
}
