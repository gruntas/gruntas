//! The machine names train's acceptance tests (the machine names spec),
//! landed pending by its contract ticket, MN01: one module per ticket, one
//! test per acceptance criterion, each ignored naming the ticket that makes
//! it pass. A ticket un-ignores its own module's tests and writes their
//! bodies; editing another ticket's test is a deviation its PR names.
//!
//! The seams are the spec's Testing decisions: two machines of one person
//! against one stand-in registry (gruntas-devregistry, which serves the
//! `machine_names` person record and misbehaves on it through
//! `POST /_records/hostile`), driven through the harness's
//! `sync::records::Registry`; the rename setting tested as steer is
//! (attended, started, neither); golden CLI output (`tests/golden/cases`),
//! named here and added there by the ticket. The contract is
//! `gruntas_client::machine_names` — the record, `seal`/`open`/`read`/
//! `write`, `Names::apply`, `Names::view` and `Names::resolve` — whose
//! shared vectors are
//! `crates/gruntas-core/tests/fixtures/machine_names_vectors.json`.

/// MN03 — Show and find machines by their chosen name, with the Tailscale
/// default.
mod mn03 {
    #[test]
    #[ignore = "pending MN03: show and find machines by their chosen name"]
    fn mn03_with_a_names_record_every_surface_shows_display_name_and_handle_and_json_lists_aliases_chain_name_and_tailscale_default()
     {
        unimplemented!("MN03");
    }

    #[test]
    #[ignore = "pending MN03: show and find machines by their chosen name"]
    fn mn03_host_by_handle_alias_and_chain_name_delegates_to_the_same_machine_and_ambiguous_or_unknown_give_d8s_errors() {
        unimplemented!("MN03");
    }

    #[test]
    #[ignore = "pending MN03: show and find machines by their chosen name"]
    fn mn03_with_no_chosen_name_a_tailscale_machine_shows_its_magicdns_label_and_follows_a_change_else_its_chain_name() {
        unimplemented!("MN03");
    }

    #[test]
    #[ignore = "pending MN03: show and find machines by their chosen name"]
    fn mn03_a_machine_on_an_older_client_is_reachable_by_its_handle_from_a_new_one() {
        unimplemented!("MN03");
    }
}

/// MN04 — Rename and alias machines from the CLI and MCP, behind the rename
/// setting. `sync::renames::change` is what `gruntas machines rename|alias`
/// and gruntas_rename/gruntas_alias both run (the command as a person at a
/// terminal, the tool as its session): driven here as each would, against
/// the person's records in memory (`assistant::fake`), with the sessions'
/// start records in a scratch home, as the steer setting's tests have them.
mod mn04 {
    use gruntas_client::assistant::fake::{MemoryClient, MemoryRegistry, Person};
    use gruntas_client::chat::ChatSend;
    use gruntas_client::lists::{Answerer, Choice, DecisionState, ListState};
    use gruntas_client::machine_names::{Change, Machine, Matched, ResolveError, RETIRED_SECONDS};
    use gruntas_client::protocol::{Attendance, LogBody, LogEvent, Origin, OriginKind};
    use gruntas_harness::daemon::lists::Store;
    use gruntas_harness::steer::Setting;
    use gruntas_harness::sync::machine_names::{self as names, Me};
    use gruntas_harness::sync::renames::{self, Asking, Outcome, RenameError};
    use gruntas_harness::sync::rings::{self, Ringer, Unsent};
    use jiff::{SignedDuration, Timestamp};
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    /// Attended, started by nobody (the person at a terminal).
    const MINE: &str = "01a0ec7b-0000-7000-8000-0000000000a1";
    /// Unattended, started by the person (a headless start they ran).
    const STARTED: &str = "01a0ec7b-0000-7000-8000-0000000000a2";
    /// Attended, started by `MINE`.
    const ATTENDED: &str = "01a0ec7b-0000-7000-8000-0000000000b1";
    /// Unattended, started by `MINE`: a delegated task.
    const UNATTENDED: &str = "01a0ec7b-0000-7000-8000-0000000000b2";

    struct World {
        p: Person,
        reg: MemoryRegistry,
        client: MemoryClient,
        home: PathBuf,
        machines: Vec<Machine>,
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.home);
        }
    }

    fn start(sessions: &Path, id: &str, parent: Option<&str>, attendance: Attendance) {
        let dir = sessions.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let e = LogEvent { id: id.into(), parent_id: None, session_id: id.into(), time_ms: 1, body: LogBody::SessionStarted { cwd: "/r".into(), gruntas_version: "t".into(), protocol_version: 1, parent_session_id: None, agent: None, attendance: Some(attendance), started_by_session_id: parent.map(String::from), fenced: false } };
        std::fs::write(dir.join(gruntas_harness::log::EVENTS_FILE), format!("{}\n", serde_json::to_string(&e).unwrap())).unwrap();
    }

    /// A person with a laptop (this machine) and a desk, the four sessions
    /// above on the laptop, and the rename setting `setting` (none: the
    /// default).
    fn world(name: &str, setting: Option<&str>) -> World {
        let home = std::env::temp_dir().join(format!("gruntas-mn04-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let sessions = home.join("sessions");
        start(&sessions, MINE, None, Attendance::Attended);
        start(&sessions, STARTED, None, Attendance::Unattended);
        start(&sessions, ATTENDED, Some(MINE), Attendance::Attended);
        start(&sessions, UNATTENDED, Some(MINE), Attendance::Unattended);
        std::fs::create_dir_all(home.join("daemon")).unwrap();
        if let Some(s) = setting {
            std::fs::write(home.join("config.json"), format!(r#"{{"rename":"{s}"}}"#)).unwrap();
        }
        let p = Person::new("u_1", &["laptop", "desk"]);
        let reg = MemoryRegistry::new();
        let client = reg.as_device(p.device("laptop").id());
        let machines = p.devices.iter().map(|d| Machine { device: d.id().to_string(), chain_name: d.name.clone(), tailscale: None }).collect();
        World { p, reg, client, home, machines }
    }

    impl World {
        fn me(&self) -> Me<'_> {
            let d = self.p.device("laptop");
            Me { store: &self.client, user: &self.p.id, chain: &self.p.chain, keys: &self.p.keys, device: d.id(), signing: &d.signing, home: &self.home }
        }

        fn dir(&self) -> PathBuf {
            self.home.join("daemon")
        }

        /// `change` to `machine`, asked for from `origin`.
        fn ask(&self, origin: &Origin, machine: &str, change: Change) -> Result<Outcome, RenameError> {
            let me = self.me();
            let (dir, sessions) = (self.dir(), self.home.join("sessions"));
            let none = || None;
            let a = Asking { me: &me, origin, machines: &self.machines, dir: &dir, sessions: &sessions, project: None, shared: &none };
            renames::change(&a, machine, &change, Timestamp::now())
        }

        /// The handle `machine` (its device, by chain name) shows now.
        fn handle(&self, chain_name: &str) -> Option<String> {
            let m = self.machines.iter().find(|m| m.chain_name == chain_name).unwrap();
            names::refresh(&self.me()).names().view(m, Timestamp::now()).handle
        }

        fn resolves(&self, reference: &str, at: Timestamp) -> Result<(String, Matched), ResolveError> {
            names::refresh(&self.me()).names().resolve(reference, &self.machines, at).map(|(m, how)| (m.chain_name.clone(), how))
        }

        /// The rings waiting, sent: what each says in the chat.
        fn rung(&self) -> Vec<String> {
            let heard = Heard::default();
            rings::flush(&self.dir(), &heard, "laptop", &self.p.device("laptop").id(), Timestamp::now()).unwrap();
            heard.0.into_inner().unwrap()
        }
    }

    #[derive(Default)]
    struct Heard(Mutex<Vec<String>>);

    impl Ringer for Heard {
        fn ring(&self, _: &gruntas_client::ring::RingRequest) -> Result<(), Unsent> {
            Ok(())
        }

        fn chat(&self, m: &ChatSend) -> Result<(), Unsent> {
            if let ChatSend::Message { text, ring: Some(gruntas_client::ring::Class::MachineName), .. } = m {
                self.0.lock().unwrap().push(text.clone());
            }
            Ok(())
        }
    }

    fn person() -> Origin {
        Origin { role: None, kind: OriginKind::Person, session_id: None, device: None, attendance: None, via: None }
    }

    fn agent(session: &str) -> Origin {
        Origin { role: None, kind: OriginKind::Agent, session_id: Some(session.into()), device: None, attendance: None, via: None }
    }

    fn applied(o: Result<Outcome, RenameError>) -> String {
        match o {
            Ok(o @ Outcome::Applied(_)) => o.message(),
            other => panic!("not applied: {other:?}"),
        }
    }

    fn asked(o: Result<Outcome, RenameError>) -> String {
        match o {
            Ok(Outcome::Asked { decision, .. }) => decision,
            other => panic!("not asked: {other:?}"),
        }
    }

    /// R-NAME-7: each change, as the command (a person) and the tool (an
    /// attended session) make it, says the handle the name became.
    #[test]
    fn mn04_rename_clear_undo_and_alias_add_remove_work_from_the_cli_and_mcp_and_print_the_handle() {
        let w = world("forms", None);
        assert_eq!(applied(w.ask(&person(), "desk", Change::Rename { name: "Elvinas' Arch".into() })), r#"Renamed desk to "Elvinas' Arch" (elvinas-arch)."#);
        assert_eq!(w.handle("desk").as_deref(), Some("elvinas-arch"));
        assert_eq!(applied(w.ask(&agent(ATTENDED), "elvinas-arch", Change::AliasAdd { alias: "Studio".into() })), r#"Elvinas' Arch (elvinas-arch) now also answers to "studio"."#);
        assert_eq!(w.resolves("STUDIO", Timestamp::now()).unwrap(), ("desk".into(), Matched::Alias));
        assert_eq!(applied(w.ask(&person(), "studio", Change::AliasRemove { alias: "studio".into() })), r#"Elvinas' Arch (elvinas-arch) no longer answers to "studio"."#);
        assert_eq!(applied(w.ask(&agent(ATTENDED), "desk", Change::Clear)), "Cleared Elvinas' Arch's name: it shows as desk (desk) again.");
        assert_eq!(applied(w.ask(&person(), "desk", Change::Undo)), r#"Restored desk to "Elvinas' Arch" (elvinas-arch)."#);
        // D6 and D8's words, as the command and the tool say them.
        let taken = w.ask(&person(), "laptop", Change::AliasAdd { alias: "elvinas-arch".into() }).unwrap_err();
        assert_eq!((taken.code(), taken.to_string()), ("name_taken", r#""elvinas-arch" already names Elvinas' Arch."#.to_string()));
        let unknown = w.ask(&person(), "nowhere", Change::Clear).unwrap_err();
        assert_eq!(unknown.code(), "unknown_machine", "{unknown}");
        assert!(unknown.to_string().contains("elvinas-arch") && unknown.to_string().contains("laptop"), "{unknown}");
    }

    /// D10, R-NAME-8: an unattended session the person did not start asks;
    /// nothing changes until the person answers, which no agent may; a yes
    /// applies it, by that session, and a no changes nothing.
    #[test]
    fn mn04_from_an_unattended_session_the_person_did_not_start_a_rename_opens_a_decision_and_changes_nothing_until_answered() {
        let w = world("asked", None);
        let id = asked(w.ask(&agent(UNATTENDED), "desk", Change::Rename { name: "Studio".into() }));
        assert_eq!(w.handle("desk").as_deref(), Some("desk"), "nothing changed");
        assert!(w.reg.row(gruntas_client::assistant::RecordKind::MachineNames).is_none(), "nothing was written");
        let now = Timestamp::now();
        let d = Store::read(&w.dir(), now).unwrap().decision(&id).cloned().unwrap();
        assert_eq!((d.kind.as_deref(), d.state, d.opened_by.as_str(), d.list.as_str()), (Some(renames::KIND), DecisionState::Open, UNATTENDED, "machine-names/01a0ec7b-0000-7000-8000-0000000000b2"));
        assert!(d.question.contains(r#"rename desk to "Studio" (studio)"#) && d.question.contains("Session 01a0…"), "{}", d.question);
        assert!(d.context.as_deref().unwrap_or_default().contains("rename setting is attended"), "{:?}", d.context);
        // A name that can't be had is refused at once, never asked.
        assert_eq!(w.ask(&agent(UNATTENDED), "desk", Change::Rename { name: "any".into() }).unwrap_err().code(), "reserved_handle");

        let by = |kind: OriginKind, session: Option<&str>| Answerer { user: w.p.id.clone(), device: "d35c".into(), kind, session: session.map(String::from), via: None, role: None };
        let yes = Choice::Option(d.options[0].id.clone());
        let refused = Store::update(&w.dir(), now, |s| s.answer(&id, &yes, by(OriginKind::Agent, Some(ATTENDED)), now).cloned()).unwrap().unwrap_err();
        assert_eq!(refused.code(), "not_permitted", "only a person allows it: {refused}");
        let d = Store::update(&w.dir(), now, |s| s.answer(&id, &yes, by(OriginKind::Person, None), now).cloned()).unwrap().unwrap();
        assert!(renames::apply(&w.dir(), &d, Some(&w.me()), None, now));
        assert_eq!(w.handle("desk").as_deref(), Some("studio"), "the yes applied it");
        let after = Store::read(&w.dir(), now).unwrap();
        assert_eq!(after.decision(&id).unwrap().state, DecisionState::Applied);
        assert_eq!(after.list(&d.project, &d.list).unwrap().state, ListState::Completed);
        assert_eq!(w.rung(), ["desk is now studio (renamed by session 01a0…)"]);
        assert!(!renames::apply(&w.dir(), &d, Some(&w.me()), None, now), "applied once");

        let id = asked(w.ask(&agent(UNATTENDED), "studio", Change::Rename { name: "Elsewhere".into() }));
        let no = Choice::Option("b".into());
        let d = Store::update(&w.dir(), now, |s| s.answer(&id, &no, by(OriginKind::Person, None), now).cloned()).unwrap().unwrap();
        assert!(renames::apply(&w.dir(), &d, Some(&w.me()), None, now));
        assert_eq!(w.handle("desk").as_deref(), Some("studio"), "a no changes nothing");
        assert_eq!(Store::read(&w.dir(), now).unwrap().decision(&id).unwrap().state, DecisionState::Applied);
    }

    /// D10: attended, or started by the person, it applies at once; a
    /// person is never asked, whatever the setting; `children` asks an
    /// attended session the person did not start; `any` asks no one.
    #[test]
    fn mn04_from_an_attended_or_started_session_a_rename_applies_at_once_and_at_a_terminal_it_is_never_asked() {
        let w = world("at-once", None);
        for (n, origin) in [agent(ATTENDED), agent(STARTED), agent(MINE), person()].into_iter().enumerate() {
            applied(w.ask(&origin, "desk", Change::Rename { name: format!("Desk {n}") }));
        }
        let w = world("children", Some("children"));
        asked(w.ask(&agent(ATTENDED), "desk", Change::Rename { name: "Desk".into() }));
        applied(w.ask(&agent(STARTED), "desk", Change::Rename { name: "Desk".into() }));
        applied(w.ask(&person(), "desk", Change::Rename { name: "Desk 2".into() }));
        let script = Origin { session_id: None, ..agent(ATTENDED) };
        let refused = w.ask(&script, "desk", Change::Clear).unwrap_err();
        assert!(refused.code() == "not_permitted" && refused.to_string().contains("gruntas config set rename"), "{refused}");
        let w = world("any", Some("any"));
        applied(w.ask(&agent(UNATTENDED), "desk", Change::Rename { name: "Desk".into() }));
    }

    /// D10: read as `steer` is, from the global config beside the sessions:
    /// none named is `attended`, a value that can't be read `children`; and
    /// the default is documented where `steer`'s and `decide`'s are.
    #[test]
    fn mn04_the_rename_setting_reads_and_writes_like_steer_with_its_default_documented() {
        let w = world("setting", None);
        let sessions = w.home.join("sessions");
        assert_eq!(renames::setting(&sessions), Setting::Attended, "none named");
        for (text, want) in [(r#"{"rename":"any"}"#, Setting::Any), (r#"{"rename":"children"}"#, Setting::Children), (r#"{"rename":null}"#, Setting::Attended), (r#"{"steer":"any"}"#, Setting::Attended), (r#"{"rename":"everyone"}"#, Setting::Children), ("not json", Setting::Children)] {
            std::fs::write(w.home.join("config.json"), text).unwrap();
            assert_eq!(renames::setting(&sessions), want, "{text}");
        }
        let doc = include_str!("../../../docs/security/threat-model.md");
        assert!(doc.contains("`gruntas config set rename`") && doc.contains("`rename`, with `steer`'s values and default (`attended`)"), "the threat model documents the setting and its default");
    }

    /// D11, R-NAME-9: each change rings, naming who made it and before and
    /// after; the replaced handle answers for 7 days, then not.
    #[test]
    fn mn04_each_change_rings_with_who_and_before_and_after_and_the_old_handle_resolves_for_7_days_then_not() {
        let w = world("rings", None);
        applied(w.ask(&agent(ATTENDED), "desk", Change::Rename { name: "Studio Mac".into() }));
        applied(w.ask(&person(), "studio-mac", Change::Rename { name: "Elvinas' Arch".into() }));
        applied(w.ask(&person(), "elvinas-arch", Change::AliasAdd { alias: "box".into() }));
        assert_eq!(w.rung(), ["desk is now studio-mac (renamed by session 01a0…)", "Studio Mac is now elvinas-arch (renamed by you)", "elvinas-arch now also answers to box (alias added by you)"]);
        assert!(w.rung().is_empty(), "each rings once");
        applied(w.ask(&person(), "elvinas-arch", Change::AliasAdd { alias: "box".into() }));
        assert!(w.rung().is_empty(), "a change that changes nothing rings nothing");
        let now = Timestamp::now();
        assert_eq!(w.resolves("studio-mac", now).unwrap(), ("desk".into(), Matched::Alias), "the old handle still answers");
        let later = now + SignedDuration::from_secs(RETIRED_SECONDS + 60);
        assert!(matches!(w.resolves("studio-mac", later), Err(ResolveError::Unknown { .. })), "and 7 days on, no longer");
        assert_eq!(w.resolves("elvinas-arch", later).unwrap(), ("desk".into(), Matched::Handle));
    }

    /// D11: --undo restores the names before the last change, once.
    #[test]
    fn mn04_undo_restores_the_previous_names_once() {
        let w = world("undo", None);
        applied(w.ask(&person(), "desk", Change::Rename { name: "First".into() }));
        applied(w.ask(&person(), "first", Change::AliasAdd { alias: "box".into() }));
        applied(w.ask(&person(), "first", Change::Rename { name: "Second".into() }));
        assert_eq!(applied(w.ask(&person(), "second", Change::Undo)), r#"Restored Second to "First" (first)."#);
        assert_eq!(w.handle("desk").as_deref(), Some("first"));
        assert_eq!(w.resolves("box", Timestamp::now()).unwrap(), ("desk".into(), Matched::Alias), "the aliases as they were");
        let again = w.ask(&person(), "first", Change::Undo).unwrap_err();
        assert_eq!((again.code(), again.to_string()), ("nothing_to_undo", "First has no change to undo.".to_string()));
    }
}

/// MN07 — End-to-end: rename here, delegate by handle there, hostile names
/// record refused.
mod mn07 {
    #[test]
    #[ignore = "pending MN07: end-to-end on the stand-in with two machines"]
    fn mn07_rename_on_b_then_delegate_to_a_by_handle_alias_and_chain_name_all_land_on_a() {
        unimplemented!("MN07");
    }

    #[test]
    #[ignore = "pending MN07: end-to-end on the stand-in with two machines"]
    fn mn07_concurrent_renames_one_wins_and_the_other_retries_and_is_refused_on_collision_or_applies() {
        unimplemented!("MN07");
    }

    #[test]
    #[ignore = "pending MN07: end-to-end on the stand-in with two machines"]
    fn mn07_a_rolled_back_forked_or_withheld_names_record_is_refused_or_kept_last_good() {
        unimplemented!("MN07");
    }
}
