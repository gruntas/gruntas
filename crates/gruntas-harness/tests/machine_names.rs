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
    use gruntas_client::assistant::fake::{MemoryRegistry, Person};
    use gruntas_client::machine_names::{Change, ChangedBy, Machine};
    use gruntas_client::presence::{AnnouncedInstance, AnnouncedRepository, Announcement, Capacity, Slots};
    use gruntas_client::protocol::ModelRef;
    use gruntas_harness::sync::hosts::Host;
    use gruntas_harness::sync::machine_names::{self as names, label, Me, Named};
    use gruntas_harness::sync::placement::{choose_with, resolve_pin, Ask, Candidate, HostPin, Pick, Team};
    use gruntas_harness::sync::tailscale::{Status, Tailnet};
    use std::path::PathBuf;

    const ORIGIN: &str = "github.com/acme/app";

    /// A fresh gruntas home for one machine of a test.
    fn home(test: &str, machine: &str) -> PathBuf {
        let h = std::env::temp_dir().join(format!("gruntas-mn03-{test}-{machine}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&h);
        h
    }

    /// The person's machines as the chain has them, with no Tailscale.
    fn roster(p: &Person) -> Vec<Machine> {
        names::roster_of(&p.chain, "", &Default::default(), None)
    }

    /// The machine `name` of `p` renamed to `chosen` and given `aliases`
    /// from `from`, through the registry `reg`.
    fn named_by(p: &Person, reg: &MemoryRegistry, from: &str, home: &std::path::Path, name: &str, chosen: &str, aliases: &[&str]) {
        let d = p.device(from);
        let client = reg.as_device(d.id());
        let me = Me { store: &client, user: &p.id, chain: &p.chain, keys: &p.keys, device: d.id(), signing: &d.signing, home };
        let machines = roster(p);
        let device = p.device(name).id().to_string();
        let by = ChangedBy::Person { device: d.id().to_string() };
        names::write(&me, &device, &Change::Rename { name: chosen.into() }, by.clone(), &machines).unwrap();
        for a in aliases {
            names::write(&me, &device, &Change::AliasAdd { alias: (*a).into() }, by.clone(), &machines).unwrap();
        }
    }

    /// The names as the machine `at` of `p` reads them now, from `reg`.
    fn read(p: &Person, reg: &MemoryRegistry, at: &str, home: &std::path::Path, status: Option<&Status>) -> Named {
        let d = p.device(at);
        Named::read(&reg.as_device(d.id()), &p.id, &p.keys, &p.chain, &d.id().to_string(), home, status)
    }

    /// The machine `device`, as placement sees it: online, accepting, with
    /// a clone of the repository and a ready account, announcing the name
    /// it was added with — all an older client knows of itself.
    fn candidate(device: &str, name: &str) -> Candidate {
        let instance = AnnouncedInstance { name: "claude".into(), kind: "claude".into(), ready: true, state: "ready".into(), fix: None, models: vec!["opus".into()], limit: None };
        let capacity = Capacity { cores: 8, load_1m: 0.1, free_memory: 16 << 30, memory_pressure: None, build_slots: Slots { in_use: 0, total: 2 }, agent_slots: Slots { in_use: 0, total: 2 } };
        let announcement = Announcement { device: device.into(), name: name.into(), os: "linux".into(), version: "0.31.0".into(), online_since_ms: 0, instances: vec![instance], directories: vec!["/w/app".into()], sessions: Vec::new(), capacity: Some(capacity), repositories: vec![AnnouncedRepository { directory: "/w/app".into(), origin: ORIGIN.into() }], accepting: true, steer: None, form: None, not_accepting_reason: None, assistant_record: 0, capabilities: Vec::new(), teammates: None, auto_upgrade: None };
        Candidate { announcement, online: true, here: false, placed_recently: 0, teammate: None }
    }

    /// Where a task pinned to `host` goes among `candidates`, resolved by
    /// `named` as the `Placer` resolves it: the device picked, or why not.
    fn placed(named: &Named, host: &str, candidates: &[Candidate]) -> Result<String, String> {
        let model = ModelRef { instance: "claude".into(), model: "opus".into() };
        let pin = resolve_pin(named, HostPin::parse(host)?, &[])?;
        let ask = Ask { origin: ORIGIN, clone_url: "https://github.com/acme/app.git", model: &model, host: Some(&pin) };
        let choice = choose_with(candidates, &ask, &Team::default())?;
        match choice.picks[0] {
            Pick::There(i) => Ok(candidates[i].announcement.device.clone()),
            Pick::Here => Ok("here".into()),
        }
    }

    /// Tailscale's status here, with `peers` (host name, MagicDNS name,
    /// address) on the tailnet.
    fn tailscale(peers: &[(&str, &str, &str)]) -> Status {
        let peer: serde_json::Map<String, serde_json::Value> = peers.iter().map(|(h, dns, ip)| (h.to_string(), serde_json::json!({"HostName": h, "DNSName": format!("{dns}."), "TailscaleIPs": [ip], "Online": true}))).collect();
        serde_json::from_value(serde_json::json!({"BackendState": "Running", "Self": {"HostName": "laptop", "DNSName": "laptop.tail1.ts.net.", "TailscaleIPs": ["100.64.0.1"]}, "Peer": peer})).unwrap()
    }

    fn host(device: &str, name: &str, dns: &str, ip: &str) -> Host {
        let tailnet = Tailnet { name: name.into(), dns_name: dns.into(), ips: vec![ip.parse().unwrap()] };
        Host { device: device.into(), name: name.into(), os: "linux".into(), this_machine: false, hosting: true, sessions: 1, tailnet: Some(tailnet), peer: None, announced: None }
    }

    /// R-NAME-4: with a names record, the machine shows its display name
    /// with its handle beside it on another machine, which reads the
    /// record itself; and lists its aliases, chain name and Tailscale
    /// default, what `--json` carries.
    #[test]
    fn mn03_with_a_names_record_every_surface_shows_display_name_and_handle_and_json_lists_aliases_chain_name_and_tailscale_default()
     {
        let p = Person::new("u_1", &["primevise-arch-machine-1", "MacBook-Pro.local"]);
        let reg = MemoryRegistry::new();
        let (a_home, b_home) = (home("show", "a"), home("show", "b"));
        named_by(&p, &reg, "MacBook-Pro.local", &b_home, "primevise-arch-machine-1", "Elvinas' Arch", &["arch"]);
        let arch = p.device("primevise-arch-machine-1").id().to_string();
        // The Tailscale default from the node `gruntas machines` kept.
        names::keep_nodes(&a_home, &[host(&arch, "primevise-arch-machine-1", "primevise-arch.tail1.ts.net", "100.64.0.2")]);

        let named = read(&p, &reg, "primevise-arch-machine-1", &a_home, None);
        let v = named.view(&arch).unwrap();
        assert_eq!(label(&v), "Elvinas' Arch (elvinas-arch)");
        assert_eq!(named.shown(&arch).as_deref(), Some("Elvinas' Arch (elvinas-arch)"));
        assert!(v.chosen);
        assert_eq!(v.aliases, ["arch"]);
        assert_eq!(v.chain_name, "primevise-arch-machine-1");
        assert_eq!(v.tailscale.as_deref(), Some("primevise-arch"));
        // The record was kept: a surface that must not wait shows the same.
        assert_eq!(Named::kept(&a_home, &p.id, &p.chain, "", None).shown(&arch).as_deref(), Some("Elvinas' Arch (elvinas-arch)"));
        // A machine with no chosen name shows its default, its own handle.
        let mac = p.device("MacBook-Pro.local").id().to_string();
        assert_eq!(named.shown(&mac).as_deref(), Some("MacBook-Pro.local (macbook-pro-local)"));
    }

    /// R-NAME-5, D8: a task pinned by the handle, an alias or the chain
    /// name goes to the same machine; a reference two machines answer to
    /// and one none does are refused with D8's words.
    #[test]
    fn mn03_host_by_handle_alias_and_chain_name_delegates_to_the_same_machine_and_ambiguous_or_unknown_give_d8s_errors() {
        let p = Person::new("u_1", &["primevise-arch-machine-1", "MacBook-Pro.local", "mac-mini"]);
        let reg = MemoryRegistry::new();
        let b_home = home("host", "b");
        named_by(&p, &reg, "MacBook-Pro.local", &b_home, "primevise-arch-machine-1", "Elvinas' Arch", &["arch"]);
        named_by(&p, &reg, "MacBook-Pro.local", &b_home, "mac-mini", "Mini", &["studio"]);
        let named = read(&p, &reg, "MacBook-Pro.local", &b_home, None);
        let candidates: Vec<Candidate> = p.devices.iter().map(|d| candidate(&d.id().to_string(), &d.name)).collect();
        let arch = p.device("primevise-arch-machine-1").id().to_string();
        for host in ["elvinas-arch", "ELVINAS-ARCH", "arch", "primevise-arch-machine-1"] {
            assert_eq!(placed(&named, host, &candidates), Ok(arch.clone()), "{host}");
        }
        assert_eq!(placed(&named, "studio", &candidates), Ok(p.device("mac-mini").id().to_string()));
        assert_eq!(placed(&named, "nobody", &candidates).unwrap_err(), "No machine answers to \"nobody\". Name one of: elvinas-arch, macbook-pro-local, mini.");
        // `any`, `any:<os>` and `cluster:` keep their meaning.
        assert!(placed(&named, "any", &candidates).is_ok());

        // Two machines answer to "mac": left by concurrent writes, it is
        // refused naming both, never guessed.
        let mut both = named.clone();
        for m in ["MacBook-Pro.local", "mac-mini"] {
            both.names.machines.entry(p.device(m).id().to_string()).or_default().aliases.push("mac".into());
        }
        assert_eq!(placed(&both, "mac", &candidates).unwrap_err(), "\"mac\" names two machines: MacBook-Pro.local and Mini. Name one by its handle.");
    }

    /// D7, R-NAME-6: with no chosen name a machine shows its MagicDNS
    /// name's first label, live — a Tailscale rename followed by its kept
    /// address — and with no Tailscale, its chain name.
    #[test]
    fn mn03_with_no_chosen_name_a_tailscale_machine_shows_its_magicdns_label_and_follows_a_change_else_its_chain_name() {
        let p = Person::new("u_1", &["laptop", "primevise-arch-machine-1", "desk"]);
        let h = home("tailscale", "a");
        let arch = p.device("primevise-arch-machine-1").id().to_string();
        names::keep_nodes(&h, &[host(&arch, "primevise-arch-machine-1", "primevise-arch.tail1.ts.net", "100.64.0.2")]);
        let laptop = p.device("laptop").id().to_string();
        let shown = |status: Option<&Status>| Named::kept(&h, &p.id, &p.chain, &laptop, status);

        let now = tailscale(&[("primevise-arch", "primevise-arch.tail1.ts.net", "100.64.0.2")]);
        let n = shown(Some(&now));
        assert_eq!(n.shown(&arch).as_deref(), Some("primevise-arch"));
        assert_eq!(n.resolve("primevise-arch").map(|m| m.device.as_str()), Ok(arch.as_str()), "the default resolves (D8)");
        assert_eq!(n.shown(&laptop).as_deref(), Some("laptop"), "this machine's own MagicDNS name");

        let renamed = tailscale(&[("arch-box", "arch-box.tail1.ts.net", "100.64.0.2")]);
        assert_eq!(shown(Some(&renamed)).shown(&arch).as_deref(), Some("arch-box"), "the rename is followed");
        assert_eq!(shown(Some(&renamed)).resolve("arch-box").map(|m| m.device.as_str()), Ok(arch.as_str()));

        let desk = p.device("desk").id().to_string();
        assert_eq!(shown(Some(&now)).shown(&desk).as_deref(), Some("desk"), "no Tailscale node known: the chain name");
        assert_eq!(Named::kept(&home("tailscale", "none"), &p.id, &p.chain, &laptop, None).shown(&arch).as_deref(), Some("primevise-arch-machine-1"), "no Tailscale: the chain name");
    }

    /// R-NAME-12: a machine on an older client reads no names record and
    /// announces only its chain name; a newer machine still reaches it by
    /// the handle the person gave it, resolving it itself to its device.
    #[test]
    fn mn03_a_machine_on_an_older_client_is_reachable_by_its_handle_from_a_new_one() {
        let p = Person::new("u_1", &["old-box", "new-laptop"]);
        let reg = MemoryRegistry::new();
        let new_home = home("older", "new");
        named_by(&p, &reg, "new-laptop", &new_home, "old-box", "Garage Server", &[]);
        let old = p.device("old-box").id().to_string();
        // What the older client announces of itself: its chain name.
        let candidates = vec![candidate(&old, "old-box"), candidate(&p.device("new-laptop").id().to_string(), "new-laptop")];
        let named = read(&p, &reg, "new-laptop", &new_home, None);
        assert_eq!(placed(&named, "garage-server", &candidates), Ok(old.clone()));
        assert_eq!(placed(&named, "old-box", &candidates), Ok(old), "its chain name still reaches it");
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
            let a = Asking { me: &me, origin, machines: &self.machines, dir: &dir, sessions: &sessions };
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
