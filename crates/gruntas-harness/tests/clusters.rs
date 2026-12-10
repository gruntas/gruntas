//! The clusters train's acceptance tests (the clusters spec), landed
//! pending by its contract ticket, CL01: one module per ticket, one test
//! per acceptance criterion, each ignored naming the ticket that makes it
//! pass. A ticket un-ignores its own module's tests and writes their
//! bodies; editing another ticket's test is a deviation its PR names.
//!
//! The seams are the spec's Testing decisions: two people with two homes
//! each against one stand-in registry (gruntas-devregistry, whose
//! `clusters.rs` serves the people list and cluster records), driven
//! through `gruntas_api::clusters`; placement's pure function
//! (`gruntas_harness::sync::placement::choose`); and golden CLI output
//! (`tests/golden/cases`), named here and added there by the ticket. The
//! contract is `gruntas_client::people_list`, `gruntas_client::cluster` and
//! `presence::Teammates`, whose shared vectors are
//! `crates/gruntas-core/tests/fixtures/people_list_vectors.json`.

/// CL02 — Join a workspace once by a code from an admin.
mod cl02 {
    #[test]
    #[ignore = "pending CL02: join a workspace once by a code from an admin"]
    fn cl02_two_people_on_the_stand_in_invite_then_join_and_both_pin_the_same_head() {
        unimplemented!("CL02");
    }

    #[test]
    #[ignore = "pending CL02: join a workspace once by a code from an admin"]
    fn cl02_the_invitees_second_device_pins_the_same_head_with_no_code() {
        unimplemented!("CL02");
    }

    #[test]
    #[ignore = "pending CL02: join a workspace once by a code from an admin"]
    fn cl02_a_registry_injected_person_or_admin_entry_is_refused_by_every_reader() {
        unimplemented!("CL02");
    }

    #[test]
    #[ignore = "pending CL02: join a workspace once by a code from an admin"]
    fn cl02_entry_0_lists_only_its_signer_and_other_existing_members_read_not_joined_yet() {
        unimplemented!("CL02");
    }

    #[test]
    #[ignore = "pending CL02: join a workspace once by a code from an admin"]
    fn cl02_a_wrong_or_expired_code_or_a_second_attempt_leaves_the_pairing_dead() {
        unimplemented!("CL02");
    }

    #[test]
    #[ignore = "pending CL02: join a workspace once by a code from an admin"]
    fn cl02_a_list_head_7_days_stale_on_a_test_clock_refuses_teammates_work_with_the_staleness_line_and_a_re_sign_restores_it()
     {
        unimplemented!("CL02");
    }

    #[test]
    #[ignore = "pending CL02: join a workspace once by a code from an admin"]
    fn cl02_gruntas_invite_is_refused_unattended_and_for_a_non_admin() {
        unimplemented!("CL02");
    }
}

/// CL03 — Share a machine with a cluster. One person with two machines
/// (desk and laptop) and a stranger, against one stand-in; the command
/// line's own paths are its golden cases (`cluster-*`,
/// `instance-share-*`, `connect-shareable-*` in `tests/golden/cases-full`).
#[cfg(unix)]
mod cl03 {
    use gruntas_api::sync::ListPost;
    use gruntas_api::Client;
    use gruntas_client::cluster::{Record, SignedRecord, State};
    use gruntas_client::device_chain::{Chain, Change as ListChange, Kind, Subject};
    use gruntas_client::e2e::{hex, DeviceId, DeviceKey, DeviceSigner, SigningKey};
    use gruntas_client::people_list::{Change, PeopleList, Person, Signer};
    use gruntas_client::presence::{self, AnnouncedInstance, Announcement};
    use gruntas_harness::instances::{from_config_json, Registry};
    use gruntas_harness::sync::sharing::{self, view, Sharing};
    use std::collections::BTreeSet;
    use std::net::TcpListener;

    const T: u64 = 1_790_000_000;
    const WS: &str = "ws_acme";

    struct Machine {
        key: DeviceKey,
        signing: SigningKey,
    }

    impl Machine {
        fn new() -> Machine {
            Machine { key: DeviceKey::generate(), signing: SigningKey::generate() }
        }
        fn id(&self) -> DeviceId {
            self.key.id()
        }
        fn subject(&self, name: &str) -> Subject {
            Subject { kind: Kind::Device, name: name.into(), os: "linux".into(), device: self.key.public(), signing: self.signing.public() }
        }
        fn signing(&self) -> SigningKey {
            SigningKey::from_secret(&self.signing.secret_bytes()[..]).unwrap()
        }
    }

    /// A person with two machines, desk and laptop, on their device list on
    /// the stand-in; `token` names their plan (`business` in it is
    /// Business, else Pro).
    struct Owner {
        desk: Machine,
        laptop: Machine,
        chain: Chain,
        client: Client,
        name: &'static str,
    }

    fn owner(url: &str, token: &str, name: &'static str) -> Owner {
        let (desk, laptop) = (Machine::new(), Machine::new());
        let (chain, start) = Chain::start(desk.subject("desk"), &desk.signing, None, T).unwrap();
        let entries = |b: &[gruntas_client::device_chain::SignedEntry]| b.iter().map(|e| (hex(&e.bytes), hex(&e.signatures_bytes()))).collect();
        let client = Client::new(url, token).signed_by(DeviceSigner::new(desk.id(), desk.signing()).shared());
        client.init_device_list(&ListPost { entries: entries(&start.entries), links: Vec::new(), wraps: vec![(desk.id().to_string(), hex(&start.newest.wrap_to(&desk.key.public()).unwrap()))], start_over: false }).unwrap();
        let (chain, added) = chain.batch(&start.newest, vec![ListChange::Add(laptop.subject("laptop"))], desk.id(), &desk.signing, T + 1).unwrap();
        client.append_device_list(&ListPost { entries: entries(&added.entries), links: Vec::new(), wraps: vec![(laptop.id().to_string(), hex(&added.newest.wrap_to(&laptop.key.public()).unwrap()))], start_over: false }).unwrap();
        Owner { desk, laptop, chain, client, name }
    }

    impl Owner {
        fn person(&self) -> Person {
            Person { root: self.chain.root(), epoch: 1, device_seq: self.chain.head().seq, user: format!("user_{}", self.name), name: self.name.into() }
        }
        /// A record about desk, signed by `by` of this person's machines.
        fn record(&self, revision: u64, joined: bool, instances: &[&str], by: &Machine) -> SignedRecord {
            let instances: BTreeSet<String> = instances.iter().map(|s| s.to_string()).collect();
            sharing::record(revision - 1, WS, "default", joined, 2, &instances, &self.chain, self.desk.id(), by.id(), &by.signing(), T + 10).unwrap()
        }
        fn put(&self, r: &SignedRecord) -> u64 {
            self.client.put_cluster_record(WS, &r.bytes, &r.signature).unwrap()
        }
        fn served(&self) -> Vec<SignedRecord> {
            self.client.cluster_records(WS).unwrap().into_iter().map(|s| SignedRecord::from_parts(s.bytes, &s.signature).unwrap()).collect()
        }
    }

    fn stand_in() -> (gruntas_devregistry::Running, String) {
        let r = gruntas_devregistry::start(TcpListener::bind("127.0.0.1:0").unwrap(), gruntas_devregistry::Config::default()).unwrap();
        let url = format!("{}/v1", r.url());
        (r, url)
    }

    /// work-api (an API key), bedrock (Claude Code on Bedrock), the
    /// implicit claude and codex (subscriptions), and claude:personal.
    fn registry() -> Registry {
        let cfg = from_config_json(&serde_json::json!({"instances": {
            "work-api": {"kind": "anthropic-api", "apiKeyEnv": "WORK_KEY"},
            "bedrock": {"kind": "claude-code", "env": {"CLAUDE_CODE_USE_BEDROCK": "1"}},
            "not-bedrock": {"kind": "claude-code", "env": {"CLAUDE_CODE_USE_BEDROCK": "false"}},
            "claude:keyed": {"kind": "claude-code", "apiKeyEnv": "TEAM_KEY"},
            "claude:personal": {"kind": "claude-code"},
            "supergrok": {"kind": "xai-oauth"},
        }}))
        .unwrap();
        Registry::resolve(&cfg, &|_| String::new())
    }

    fn ready(name: &str) -> AnnouncedInstance {
        AnnouncedInstance { name: name.into(), kind: "anthropic-api".into(), ready: true, state: "ready".into(), fix: None, models: vec!["claude-opus-5-5".into()], limit: None }
    }

    fn announcement(teammates: Option<presence::Teammates>) -> Announcement {
        Announcement { device: "d".into(), name: "desk".into(), os: "linux".into(), version: "dev".into(), online_since_ms: 0, instances: vec![ready("work-api")], directories: Vec::new(), sessions: Vec::new(), capacity: None, repositories: Vec::new(), accepting: true, steer: None, form: None, not_accepting_reason: None, assistant_record: 0, capabilities: Vec::new(), teammates }
    }

    #[test]
    fn cl03_joining_and_leaving_are_signed_by_an_owner_device() {
        let (_r, url) = stand_in();
        let maya = owner(&url, "krowk_sk_cl03_maya#desk", "maya");
        let mut held = Sharing::default();
        // Join on desk itself: revision 1, in, signed by desk.
        let joined = held.record(WS, "default", true, 2, &BTreeSet::from(["work-api".to_string()]), &maya.chain, maya.desk.id(), maya.desk.id(), &maya.desk.signing(), T + 10).unwrap();
        assert_eq!(maya.put(&joined), 1);
        let served = maya.served();
        let r = served[0].verify(&maya.chain).unwrap();
        assert_eq!((r.state, r.revision, r.signer, r.machine, r.slots, r.instances.clone()), (State::In, 1, maya.desk.id(), maya.desk.id(), 2, vec!["work-api".to_string()]));
        held.set(WS, "default", 1, true);
        // Leave: revision 2, left, still signed by an owner device.
        let left = held.record(WS, "default", false, 2, &BTreeSet::new(), &maya.chain, maya.desk.id(), maya.desk.id(), &maya.desk.signing(), T + 11).unwrap();
        assert_eq!(maya.put(&left), 2);
        let r = maya.served()[0].verify(&maya.chain).unwrap();
        assert_eq!((r.state, r.revision, r.slots, r.instances.len()), (State::Left, 2, 0, 0));
        // From laptop, another of maya's machines: just as much hers.
        let back = maya.record(3, true, &["work-api"], &maya.laptop);
        assert_eq!(maya.put(&back), 3);
        assert_eq!(maya.served()[0].verify(&maya.chain).unwrap().signer, maya.laptop.id());
        // A device not on her list signs nothing she reads.
        let stranger = Machine::new();
        let forged = maya.record(4, false, &[], &stranger);
        assert_eq!(forged.verify(&maya.chain).unwrap_err().code, "unknown_signer");
    }

    #[test]
    fn cl03_a_registry_only_add_or_remove_has_no_effect_on_the_machine() {
        let (_r, url) = stand_in();
        let maya = owner(&url, "krowk_sk_cl03_maya#desk", "maya");
        let mallory = owner(&url, "krowk_sk_cl03_mallory#desk", "mallory");
        let reg = registry();
        let mut desk = Sharing::default();
        assert!(desk.take_up(&maya.record(1, true, &["work-api"], &maya.desk), &maya.chain, maya.desk.id(), &reg).unwrap());
        let before = desk.clone();
        let offer = |s: &Sharing| s.teammates(&maya.chain.root(), &["work-api".into()], 4, 0);
        assert!(offer(&before).is_some());

        // The registry withholds every record: desk holds its own.
        assert!(maya.client.cluster_records(WS).unwrap().is_empty());
        assert_eq!(offer(&desk), offer(&before));
        // A removal the registry makes up: signed by no device of maya's,
        // or by another person's device about maya's desk.
        let made_up = Record { workspace: WS.into(), cluster: "default".into(), machine: maya.desk.id(), revision: 2, state: State::Left, slots: 0, instances: Vec::new(), time: T + 20, owner: maya.chain.root(), signer: maya.desk.id() };
        let unsigned = SignedRecord { bytes: made_up.encode().unwrap(), signature: [7; 64] };
        assert_eq!(desk.take_up(&unsigned, &maya.chain, maya.desk.id(), &reg).unwrap_err(), "the cluster record is refused: its signature does not verify");
        let theirs = Record { owner: mallory.chain.root(), signer: mallory.desk.id(), ..made_up.clone() }.sign(&mallory.desk.signing).unwrap();
        assert!(desk.take_up(&theirs, &maya.chain, maya.desk.id(), &reg).is_err());
        assert_eq!(desk, before, "neither took desk out");
        // An add the registry makes up, for a machine in no cluster.
        let mut laptop = Sharing::default();
        let added = Record { machine: maya.laptop.id(), state: State::In, slots: 2, instances: vec!["work-api".into()], revision: 1, ..made_up.clone() };
        let added = SignedRecord { bytes: added.encode().unwrap(), signature: [7; 64] };
        assert!(laptop.take_up(&added, &maya.chain, maya.laptop.id(), &reg).is_err());
        assert!(laptop.private(), "nor put laptop in");
        // An old record replayed: older than desk holds, so nothing.
        let mut gone = desk.clone();
        gone.take_up(&maya.record(2, false, &[], &maya.laptop), &maya.chain, maya.desk.id(), &reg).unwrap();
        assert!(gone.private());
        assert!(!gone.take_up(&maya.record(1, true, &["work-api"], &maya.desk), &maya.chain, maya.desk.id(), &reg).unwrap());
        assert!(gone.private(), "a replayed join puts it back in no cluster");
    }

    #[test]
    fn cl03_marking_a_subscription_login_shareable_is_refused_by_cluster_join_connect_and_instance_share() {
        let reg = registry();
        for ok in ["work-api", "bedrock", "claude:keyed"] {
            assert_eq!(sharing::shareable(reg.get(ok).unwrap()), Ok(()), "{ok}");
        }
        for never in ["claude", "codex", "claude:personal", "supergrok", "not-bedrock"] {
            let why = sharing::shareable(reg.get(never).unwrap()).unwrap_err();
            assert!(why.starts_with(&format!("{never} is a subscription")) && why.contains("is never shared") && why.contains("terms forbid"), "{why}");
            // `instance share` and `connect --shareable` mark through this.
            let mut s = Sharing::default();
            assert_eq!(s.mark(reg.get(never).unwrap(), true), Err(why.clone()));
            assert!(s.shareable.is_empty());
        }
        // `cluster join` from another of the owner's machines: a record
        // naming a subscription is not taken up on the machine.
        let (_r, url) = stand_in();
        let maya = owner(&url, "krowk_sk_cl03_maya#desk", "maya");
        let mut desk = Sharing::default();
        let err = desk.take_up(&maya.record(1, true, &["claude:personal"], &maya.laptop), &maya.chain, maya.desk.id(), &reg).unwrap_err();
        assert!(err.contains("is never shared"), "{err}");
        assert!(desk.private() && desk.shareable.is_empty());
    }

    #[test]
    fn cl03_the_announcement_shows_owner_clusters_shareable_instances_and_teammate_slots() {
        let home = std::env::temp_dir().join(format!("gruntas-cl03-announce-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let mut s = Sharing::default();
        s.shareable.insert("work-api".into());
        s.set(WS, "default", 1, true);
        s.save(&home).unwrap();
        let mut a = announcement(None);
        a.capacity = Some(presence::Capacity { cores: 8, load_1m: 0.0, free_memory: 0, build_slots: presence::Slots::default(), agent_slots: presence::Slots { in_use: 1, total: 4 } });
        let owner = [9; 32];
        a.teammates = gruntas_harness::sync::announce::teammates_offer(&home, &owner, &a, &["work-api".to_string()]);
        let t = a.teammates.clone().unwrap();
        assert_eq!(t.owner, hex(&owner));
        assert_eq!(t.clusters, vec![presence::ClusterRef { workspace: WS.into(), cluster: "default".into() }]);
        assert_eq!(t.shareable, vec!["work-api".to_string()]);
        assert_eq!(t.slots, presence::Slots { in_use: 0, total: 2 }, "half of 4, rounded up");
        let json = serde_json::to_value(&a).unwrap();
        assert_eq!(json["teammates"]["slots"], serde_json::json!({"inUse": 0, "total": 2}));
        let back: Announcement = serde_json::from_value(json).unwrap();
        assert!(back.usable_by_teammates());
        assert_eq!(back.shareable_models().collect::<Vec<_>>(), ["claude-opus-5-5"]);
        // A mark on an instance that is no longer shareable offers nothing.
        assert_eq!(gruntas_harness::sync::announce::teammates_offer(&home, &owner, &a, &[]), None);
        // Private again: nothing offered.
        s.set(WS, "default", 2, false);
        s.save(&home).unwrap();
        assert_eq!(gruntas_harness::sync::announce::teammates_offer(&home, &owner, &a, &["work-api".to_string()]), None);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn cl03_an_older_daemons_announcement_is_never_usable_by_teammates() {
        let mut json = serde_json::to_value(announcement(None)).unwrap();
        json.as_object_mut().unwrap().remove("teammates");
        let older: Announcement = serde_json::from_value(json.clone()).unwrap();
        assert!(older.teammates.is_none() && !older.usable_by_teammates());
        // One that names teammates in a shape it can't read reads as none.
        json["teammates"] = serde_json::json!({"owner": 7});
        assert!(!serde_json::from_value::<Announcement>(json).unwrap().usable_by_teammates());
        // In a cluster, but its shareable instance isn't one it has ready.
        let t = presence::Teammates { owner: "aa".into(), clusters: vec![presence::ClusterRef { workspace: WS.into(), cluster: "default".into() }], shareable: vec!["gone".into()], slots: presence::Slots { in_use: 0, total: 2 } };
        assert!(!announcement(Some(t)).usable_by_teammates());
    }

    #[test]
    fn cl03_named_cluster_commands_are_refused_on_free_and_pro_and_a_frozen_cluster_says_why() {
        let (_r, url) = stand_in();
        let pro = owner(&url, "krowk_sk_cl03_maya#desk", "maya");
        let (list, e0) = PeopleList::start(WS, pro.person(), &pro.chain, pro.desk.id(), &pro.desk.signing, T).unwrap();
        pro.client.append_people(WS, &[(&e0.bytes, &e0.signature)]).unwrap();
        let signer = Signer { root: pro.chain.root(), device_seq: pro.chain.head().seq, device: pro.desk.id() };
        let create = list.next_entry(Change::CreateCluster("design".into()), signer, T + 1).sign(&pro.desk.signing).unwrap();
        let refused = pro.client.append_people(WS, &[(&create.bytes, &create.signature)]).unwrap_err();
        assert_eq!((refused.status, refused.code()), (402, "named_clusters_need_business".to_string()));
        assert_eq!(view::NAMED_ON_BUSINESS, "Named clusters are on Business — default works now: --on cluster:default");

        // On Business it is made, and listed unfrozen.
        let (_r2, url2) = stand_in();
        let biz = owner(&url2, "krowk_sk_business_cl03_ana#desk", "ana");
        let (list, e0) = PeopleList::start(WS, biz.person(), &biz.chain, biz.desk.id(), &biz.desk.signing, T).unwrap();
        let signer = Signer { root: biz.chain.root(), device_seq: biz.chain.head().seq, device: biz.desk.id() };
        let create = list.next_entry(Change::CreateCluster("design".into()), signer, T + 1).sign(&biz.desk.signing).unwrap();
        biz.client.append_people(WS, &[(&e0.bytes, &e0.signature), (&create.bytes, &create.signature)]).unwrap();
        let named = biz.client.named_clusters(WS).unwrap();
        assert_eq!((named[0].name.as_str(), named[0].frozen), ("design", false));
        // After a downgrade (the stand-in's plan is the key's): still
        // listed, frozen, and it says why.
        let downgraded = owner(&url2, "krowk_sk_cl03_ana_pro#desk", "ana");
        let named = downgraded.client.named_clusters(WS).unwrap();
        assert_eq!((named[0].name.as_str(), named[0].frozen), ("design", true));
        assert_eq!(view::frozen("design", "Acme", "pro"), "design is frozen: named clusters are on Business, and Acme is on Pro now — it takes no new tasks until an owner upgrades: gruntas billing");
        let c = view::Cluster { name: "design".into(), frozen: true, machines: Vec::new() };
        assert!(view::show("Acme", "pro", &c).contains("design is frozen: named clusters are on Business"));
    }

    #[test]
    fn cl03_golden_output_for_cluster_cluster_show_the_join_prompt_and_the_nudge() {
        let m = |name: &str, owner: &str, state: view::State| view::Machine { name: name.into(), owner: owner.into(), state };
        let room = view::State::Online { in_use: 0, total: 2 };
        let full = view::State::Online { in_use: 2, total: 2 };
        let default = view::Cluster { name: "default".into(), frozen: false, machines: vec![m("desk", "you", room), m("rig", "Maya", room), m("mini", "Maya", room), m("box", "Dana", full), m("old", "Dana", view::State::Offline)] };
        let design = view::Cluster { name: "design".into(), frozen: false, machines: vec![m("rig", "Maya", full), m("box", "Dana", full)] };
        assert_eq!(
            view::list("Acme", "business", &[default.clone(), design], &["laptop".into()]),
            "default  Acme's default cluster   5 machines · 3 have room\n\
             design                            2 machines · full\n\
             laptop  Private — only you\n"
        );
        assert_eq!(
            view::show("Acme", "business", &default),
            "Acme's default cluster — 5 machines\n\
             \x20 desk  you   online · 2 of 2 teammate slots free\n\
             \x20 rig   Maya  online · 2 of 2 teammate slots free\n\
             \x20 mini  Maya  online · 2 of 2 teammate slots free\n\
             \x20 box   Dana  online · full (2 of 2 teammate slots in use)\n\
             \x20 old   Dana  offline\n"
        );
        let account = |name: &str, what: &str| view::Account { name: name.into(), what: what.into() };
        assert_eq!(
            view::join_prompt("desk", &view::label("Acme", "default"), &[account("work-api", "API key")], &[account("claude:personal", "subscription")], 2, 4),
            "Share desk with Acme's default cluster? Teammates can run tasks here; you can't see their sessions.\n\
             \x20 Account for their tasks:  work-api (API key)   [claude:personal is a subscription and is never shared]\n\
             \x20 Teammate slots:           2 of 4\n"
        );
        assert_eq!(view::joined("desk", "default"), "desk is shared. Undo: gruntas cluster leave default");
        assert_eq!(view::nudge("desk", "Acme"), "desk is private. Share it with Acme: gruntas cluster join default");
        assert_eq!(view::install_question("Acme"), "Share this machine with Acme? Teammates can start agents on it. [y/N]");
        assert_eq!(view::not_yours("design"), "design isn't a cluster you're in — yours: gruntas cluster");
    }
}

/// CL04 — Admit and revoke teammates on a shared machine.
mod cl04 {
    #[test]
    #[ignore = "pending CL04: admit and revoke teammates on a shared machine"]
    fn cl04_a_teammates_delegated_task_runs_on_the_owners_shareable_instance_readable_by_the_teammate_not_the_owner()
     {
        unimplemented!("CL04");
    }

    #[test]
    #[ignore = "pending CL04: admit and revoke teammates on a shared machine"]
    fn cl04_each_failed_admission_condition_refuses_before_start_with_its_reason() {
        unimplemented!("CL04");
    }

    #[test]
    #[ignore = "pending CL04: admit and revoke teammates on a shared machine"]
    fn cl04_the_stand_in_asserting_a_non_member_or_a_device_not_on_their_list_is_refused() {
        unimplemented!("CL04");
    }

    #[test]
    #[ignore = "pending CL04: admit and revoke teammates on a shared machine"]
    fn cl04_the_teammate_steers_and_interrupts_their_own_session_and_nobody_elses_at_every_steer_setting()
     {
        unimplemented!("CL04");
    }

    #[test]
    #[ignore = "pending CL04: admit and revoke teammates on a shared machine"]
    fn cl04_on_removal_no_new_turn_starts_and_a_running_turn_stops_at_the_10_minute_window_on_a_test_clock_and_the_log_says_so()
     {
        unimplemented!("CL04");
    }
}

/// CL05 — Place work on teammates' machines with `--on cluster:`. The
/// placement tests run `placement::choose` on candidates alone.
mod cl05 {
    #[test]
    #[ignore = "pending CL05: place work on teammates' machines with --on cluster:"]
    fn cl05_placement_choose_takes_own_machines_first_and_teammates_only_when_own_are_busy() {
        unimplemented!("CL05");
    }

    #[test]
    #[ignore = "pending CL05: place work on teammates' machines with --on cluster:"]
    fn cl05_placement_choose_never_crosses_the_workspace_boundary_unpinned() {
        unimplemented!("CL05");
    }

    #[test]
    #[ignore = "pending CL05: place work on teammates' machines with --on cluster:"]
    fn cl05_placement_choose_narrows_teammates_to_the_configured_cluster_and_on_beats_it() {
        unimplemented!("CL05");
    }

    #[test]
    #[ignore = "pending CL05: place work on teammates' machines with --on cluster:"]
    fn cl05_placement_choose_skips_a_teammate_machine_with_each_reason() {
        unimplemented!("CL05");
    }

    #[test]
    #[ignore = "pending CL05: place work on teammates' machines with --on cluster:"]
    fn cl05_placement_choose_skips_an_over_limit_machine_and_strict_refuses() {
        unimplemented!("CL05");
    }

    #[test]
    #[ignore = "pending CL05: place work on teammates' machines with --on cluster:"]
    fn cl05_golden_output_for_the_placement_line_the_30_day_notice_and_every_refusal() {
        unimplemented!("CL05");
    }

    #[test]
    #[ignore = "pending CL05: place work on teammates' machines with --on cluster:"]
    fn cl05_gruntas_delegate_with_host_cluster_default_places_on_a_teammates_machine_on_the_stand_in()
     {
        unimplemented!("CL05");
    }
}

/// CL06 — Show owners what teammates spent on their shared keys.
///
/// The shared machine's ledger (`gruntas_harness::spend`), fed what the
/// budget metered of each teammate turn (`budget::Spend`), read as the
/// owner and as a teammate. The owner's `gruntas budget` is golden-tested
/// in `tests/golden/cases-full/budget-teammate-spend`.
mod cl06 {
    use gruntas_harness::budget::Spend;
    use gruntas_harness::host::Pricer;
    use gruntas_harness::protocol::Usage;
    use gruntas_harness::spend::{self, Reader, Turn};
    use std::path::PathBuf;
    use std::sync::Arc;

    const DANA: &str = "da";
    const LEE: &str = "1e";
    /// What a teammate's session said: it must never reach the ledger.
    const SECRET: &str = "the launch codes are 0000";

    fn home(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-cl06-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// $3 per million input tokens and $15 per million output, as one
    /// model is priced.
    fn pricer() -> Pricer {
        Arc::new(|_: &str, _: &str, u: &Usage| Some((u.input_tokens as f64 * 3.0 + u.output_tokens as f64 * 15.0) / 1e6))
    }

    /// One metered call of `input` and `output` tokens.
    fn turn(input: i64, output: i64) -> Spend {
        let mut s = Spend::default();
        s.add(&pricer(), "anthropic", "claude-sonnet-5-5", "claude-sonnet-5-5", &Usage { input_tokens: input, output_tokens: output, ..Usage::default() });
        s
    }

    /// Dana's session and Lee's, both on the owner's `work-api` key.
    fn two_teammates(home: &std::path::Path) {
        spend::record(home, &Turn::of(DANA, "Dana", "work-api", "s-dana", &turn(100_000, 10_000))).unwrap();
        spend::record(home, &Turn::of(DANA, "Dana", "work-api", "s-dana", &turn(20_000, 2_000))).unwrap();
        spend::record(home, &Turn::of(LEE, "Lee", "work-api", "s-lee", &turn(1_000_000, 0))).unwrap();
    }

    #[test]
    fn cl06_two_teammates_sessions_on_one_shared_key_show_as_two_rows_of_tokens_and_cost_in_gruntas_budget()
     {
        let home = home("rows");
        two_teammates(&home);
        let turns = spend::read(&home).unwrap();
        let rows = spend::totals(spend::seen_by(&turns, Reader::Owner));
        let got: Vec<_> = rows.iter().map(|r| (r.name.as_str(), r.instance.as_str(), r.sessions, r.tokens)).collect();
        assert_eq!(got, [("Dana", "work-api", 1, 132_000), ("Lee", "work-api", 1, 1_000_000)]);
        // Dana: 120k in at $3/M and 12k out at $15/M; Lee: 1M in.
        assert!((rows[0].usd - 0.54).abs() < 1e-9, "{}", rows[0].usd);
        assert!((rows[1].usd - 3.0).abs() < 1e-9, "{}", rows[1].usd);
        assert!(rows.iter().all(|r| !r.unpriced));
    }

    #[test]
    fn cl06_a_teammate_sees_only_their_own_totals_and_no_session_content_appears() {
        let home = home("own");
        two_teammates(&home);
        let turns = spend::read(&home).unwrap();
        let rows = spend::totals(spend::seen_by(&turns, Reader::Teammate(LEE)));
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].teammate.as_str(), rows[0].name.as_str()), (LEE, "Lee"));
        // Nothing a session said: the ledger's lines hold counts, a price
        // and the names they are grouped by, and no other field.
        let ledger = std::fs::read_to_string(spend::ledger(&home)).unwrap();
        assert!(!ledger.contains(SECRET));
        for line in ledger.lines() {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(keys, ["cacheRead", "cacheWrite", "input", "instance", "name", "output", "reasoning", "session", "teammate", "timeMs", "usd"]);
        }
        // And what the announcement publishes is the totals, no more.
        let published = serde_json::to_value(&rows[0]).unwrap();
        let mut keys: Vec<&str> = published.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["generated", "instance", "name", "sessions", "teammate", "tokens", "usd"]);
    }

    /// The owner's view's golden output is the CLI's, held by the golden
    /// case; here, that the case still exists and shows two teammates.
    #[test]
    fn cl06_golden_output_for_the_owners_view() {
        let case = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/cases-full/budget-teammate-spend/expected");
        let expected = std::fs::read_to_string(&case).unwrap();
        assert!(expected.contains("What teammates spent on this machine's shared keys:"));
        assert!(expected.contains("  Dana  work-api  2 sessions  57,400 tokens  $0.37"));
        assert!(expected.contains("  Lee   work-api  1 session    1,000 tokens  $0.01"));
    }
}

/// CL07 — Prove clusters end to end against a hostile registry; the
/// stand-in misbehaves as CS10's does (`state::hostile`).
mod cl07 {
    #[test]
    #[ignore = "pending CL07: prove clusters end to end against a hostile registry"]
    fn cl07_the_stand_in_adding_a_person_is_refused() {
        unimplemented!("CL07");
    }

    #[test]
    #[ignore = "pending CL07: prove clusters end to end against a hostile registry"]
    fn cl07_the_stand_in_rolling_back_or_forking_the_people_list_is_refused() {
        unimplemented!("CL07");
    }

    #[test]
    #[ignore = "pending CL07: prove clusters end to end against a hostile registry"]
    fn cl07_the_stand_in_withholding_a_removal_is_bounded_by_the_7_day_staleness() {
        unimplemented!("CL07");
    }

    #[test]
    #[ignore = "pending CL07: prove clusters end to end against a hostile registry"]
    fn cl07_the_stand_in_adding_a_machine_to_a_cluster_is_refused() {
        unimplemented!("CL07");
    }

    #[test]
    #[ignore = "pending CL07: prove clusters end to end against a hostile registry"]
    fn cl07_two_people_with_two_homes_each_invite_join_share_and_delegate_pinned_and_unpinned() {
        unimplemented!("CL07");
    }

    #[test]
    #[ignore = "pending CL07: prove clusters end to end against a hostile registry"]
    fn cl07_every_decline_path_subscription_only_slot_cap_over_limit_stale_list_passes_end_to_end()
    {
        unimplemented!("CL07");
    }
}
