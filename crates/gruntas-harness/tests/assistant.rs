//! The assistant on the daemons (the assistant's spec): its records on
//! every device, its runs, triggers, ledger and caps, shadow mode, rules,
//! overrides, plans and repository reads. Each test is a later ticket's
//! acceptance criterion, landed ignored by AS01 and named with its ticket
//! (`asNN_`), for that ticket to fill in and un-ignore. They build on
//! `gruntas_client::assistant`: the records, `basis` (the check every
//! target runs), `TOOLS` (the allow-list), and `fake` (`Person`,
//! `MemoryRegistry`, `ScriptedRun`, `decision`), so none needs a real
//! run or registry.

use gruntas_client::assistant::fake::{MemoryClient, MemoryRegistry, Person};
use gruntas_client::assistant::{AssistantRecord, Fetched, FollowUp, FollowUpOn, Notebook, PreviousDesignation, PutError, RecordKind, RecordRefusal, RecordStore, Rule, Stored, StoreRefusal};
use gruntas_harness::sync::records::{Keeper, Problem, Reader};
use std::cell::RefCell;
use std::path::PathBuf;

const LEASE: &str = "2026-11-29T08:00:00Z";

fn reader(p: &Person) -> Reader<'_> {
    Reader { person: &p.id, keys: &p.keys, chain: &p.chain }
}

fn keeper(p: &Person, name: &str, home: Option<PathBuf>) -> Keeper {
    Keeper::new(p.device(name).id(), home)
}

fn store(p: &Person, r: &MemoryRegistry, name: &str) -> MemoryClient {
    r.as_device(p.device(name).id())
}

/// The assistant record written from `by`'s terminal: `laptop` designated.
fn turned_on(p: &Person, r: &MemoryRegistry, by: &str) {
    let on = p.designated("laptop", &["laptop", "desktop", "host"], LEASE);
    keeper(p, by, None).update_assistant(&store(p, r, by), &reader(p), &p.device(by).signing, |rec| *rec = on.clone()).unwrap();
}

fn home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gruntas-as03-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A store that runs `meanwhile` once, just before the first write it
/// passes on: another terminal's write landing between this one's read
/// and its write.
struct Racing<'a> {
    inner: MemoryClient,
    meanwhile: RefCell<Option<Box<dyn FnOnce() + 'a>>>,
}

impl RecordStore for Racing<'_> {
    fn put(&self, kind: RecordKind, sealed: &[u8], revision: u64, replaces: u64) -> Result<Stored, PutError> {
        if let Some(f) = self.meanwhile.borrow_mut().take() {
            f();
        }
        self.inner.put(kind, sealed, revision, replaces)
    }

    fn get(&self, kind: RecordKind, known: u64) -> Result<Fetched, StoreRefusal> {
        self.inner.get(kind, known)
    }
}

fn rule(id: &str) -> Rule {
    Rule {
        id: id.into(),
        project: "github.com/someone/billing".into(),
        kind: "merge-order".into(),
        list: None,
        labels: vec!["Merge".into(), "Wait".into()],
        answer: "Merge".into(),
        statement: "Merge billing's PRs as they go green.".into(),
        accepted_at: LEASE.into(),
    }
}

#[test]
fn as03_two_terminals_changing_the_focus_and_a_rule_at_once_both_land() {
    let p = Person::new("person-1", &["laptop", "desktop", "host"]);
    let r = MemoryRegistry::new();
    turned_on(&p, &r, "laptop");
    let (mut laptop, mut desktop) = (keeper(&p, "laptop", None), keeper(&p, "desktop", None));
    assert!(laptop.refresh(&store(&p, &r, "laptop"), &reader(&p)).is_empty());
    assert!(desktop.refresh(&store(&p, &r, "desktop"), &reader(&p)).is_empty());
    // The desktop reads revision 1 and, before its write lands, the laptop
    // writes the focus as revision 2: the desktop's write conflicts, reads
    // revision 2 and adds its rule to it.
    let laptop_signing = &p.device("laptop").signing;
    let racing = Racing {
        inner: store(&p, &r, "desktop"),
        meanwhile: RefCell::new(Some(Box::new(|| {
            let written = laptop.update_assistant(&store(&p, &r, "laptop"), &reader(&p), laptop_signing, |rec| rec.focus = Some("billing ships today".into()));
            assert_eq!(written, Ok(2));
        }))),
    };
    let mut applied = 0;
    let written = desktop.update_assistant(&racing, &reader(&p), &p.device("desktop").signing, |rec| {
        applied += 1;
        rec.rules.push(rule("r1"));
    });
    assert_eq!(written, Ok(3), "the second write landed after reading the first");
    assert_eq!(applied, 2, "the change was applied again to the record that moved on");
    drop(racing);
    let mut phone = keeper(&p, "host", None);
    assert!(phone.refresh(&store(&p, &r, "host"), &reader(&p)).is_empty());
    let held = phone.assistant().unwrap();
    assert_eq!((held.revision, held.signer), (3, p.device("desktop").id()));
    assert_eq!(held.record.focus.as_deref(), Some("billing ships today"), "the focus landed");
    assert_eq!(held.record.rules, [rule("r1")], "the rule landed");
    assert!(held.record.current().is_some(), "and the designation stayed");

    // A record that keeps moving on is reported, not overwritten.
    let p2 = &p;
    let always = RefCell::new(0);
    struct Busy<'a> {
        inner: MemoryClient,
        other: &'a dyn Fn(),
    }
    impl RecordStore for Busy<'_> {
        fn put(&self, kind: RecordKind, sealed: &[u8], revision: u64, replaces: u64) -> Result<Stored, PutError> {
            (self.other)();
            self.inner.put(kind, sealed, revision, replaces)
        }
        fn get(&self, kind: RecordKind, known: u64) -> Result<Fetched, StoreRefusal> {
            self.inner.get(kind, known)
        }
    }
    let mut laptop = keeper(p2, "laptop", None);
    let other = || {
        *always.borrow_mut() += 1;
        keeper(p2, "host", None).update_assistant(&store(p2, &r, "host"), &reader(p2), &p2.device("host").signing, |rec| rec.focus = Some(format!("focus {}", always.borrow()))).unwrap();
    };
    let busy = Busy { inner: store(&p, &r, "laptop"), other: &other };
    let written = laptop.update_assistant(&busy, &reader(&p), &p.device("laptop").signing, |rec| rec.focus = None);
    assert!(matches!(written, Err(Problem::Conflict { kind: RecordKind::Assistant, .. })), "{written:?}");
    assert!(written.unwrap_err().to_string().contains("kept changing"));
}

#[test]
fn as03_a_notebook_from_a_non_designated_device_and_a_lower_revision_are_refused_and_logged() {
    let p = Person::new("person-1", &["laptop", "desktop", "host"]);
    let r = MemoryRegistry::new();
    turned_on(&p, &r, "desktop");
    // The desktop is not the designated device: its notebook is refused,
    // by every reader, the designated one included.
    let forged = Notebook { epoch: 1, ledger_head: Some("ab".repeat(32)), ..Notebook::default() };
    r.set_row(RecordKind::Notebook, Stored { revision: 1, device: Some(p.device("desktop").id().to_string()), sealed: p.seal("desktop", &forged, 1).unwrap() });
    for name in ["laptop", "host"] {
        let mut k = keeper(&p, name, None);
        let problems = k.refresh(&store(&p, &r, name), &reader(&p));
        assert!(matches!(&problems[..], [Problem::Refused { kind: RecordKind::Notebook, revision: 1, why: RecordRefusal::WrongSigner { .. } }]), "{problems:?}");
        assert!(problems[0].to_string().contains("wrong_signer"), "the line host.log gets names why: {}", problems[0]);
        assert!(k.notebook().is_none());
        assert!(k.refresh(&store(&p, &r, name), &reader(&p)).is_empty(), "said once, not at every refresh");
    }
    // The designated device's own notebook may not be written by another.
    let written = keeper(&p, "host", None).update_notebook(&store(&p, &r, "host"), &reader(&p), &p.device("host").signing, |_| {});
    assert!(matches!(written, Err(Problem::NotWriter(_))), "{written:?}");

    // A lower revision than one seen is refused, remembered across a
    // restart.
    let dir = home("lower");
    let mut k = keeper(&p, "host", Some(dir.clone()));
    for focus in ["one", "two"] {
        k.update_assistant(&store(&p, &r, "host"), &reader(&p), &p.device("host").signing, |rec| rec.focus = Some(focus.into())).unwrap();
    }
    assert_eq!(k.assistant().unwrap().revision, 3);
    drop(k);
    // Even with the record it kept gone (a terminal's process shares the
    // home, not the memory), what it saw is kept.
    std::fs::remove_file(dir.join("assistant-assistant-record.json")).unwrap();
    let old = p.designated("laptop", &["laptop", "desktop", "host"], LEASE);
    r.set_row(RecordKind::Assistant, Stored { revision: 2, device: None, sealed: p.seal("laptop", &old, 2).unwrap() });
    let mut restarted = keeper(&p, "host", Some(dir.clone()));
    let problems = restarted.refresh(&store(&p, &r, "host"), &reader(&p));
    assert!(matches!(&problems[..], [Problem::Refused { kind: RecordKind::Assistant, revision: 2, why: RecordRefusal::LowerRevision { seen: 3, got: 2 } }, ..]), "{problems:?}");
    assert!(problems[0].to_string().contains("lower_revision"), "{}", problems[0]);
    assert!(restarted.assistant().is_none(), "nothing older than seen is taken");
    // A device with nothing seen takes it: the check is this device's memory.
    let fresh = home("fresh");
    let mut other = keeper(&p, "host", Some(fresh.clone()));
    other.refresh(&store(&p, &r, "host"), &reader(&p));
    assert_eq!(other.assistant().map(|o| o.revision), Some(2));
    let _ = std::fs::remove_dir_all(fresh);
    // What was seen is the person's: another account signed in on the same
    // home starts afresh.
    let q = Person::new("person-2", &["laptop", "desktop", "host"]);
    let rq = MemoryRegistry::new();
    turned_on(&q, &rq, "desktop");
    let mut theirs = Keeper::new(p.device("host").id(), Some(dir.clone()));
    let problems = theirs.refresh(&rq.as_device(p.device("host").id()), &reader(&q));
    assert!(!problems.iter().any(|p| matches!(p, Problem::Refused { kind: RecordKind::Assistant, .. })), "{problems:?}");
    assert_eq!(theirs.assistant().map(|o| o.revision), Some(1));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn as03_an_unchanged_record_costs_no_download_on_a_presence_refresh() {
    let p = Person::new("person-1", &["laptop", "desktop", "host"]);
    let r = MemoryRegistry::new();
    let mut host = keeper(&p, "host", None);
    assert!(host.refresh(&store(&p, &r, "host"), &reader(&p)).is_empty(), "no record yet is no problem");
    turned_on(&p, &r, "desktop");
    let mut laptop = keeper(&p, "laptop", None);
    laptop.refresh(&store(&p, &r, "laptop"), &reader(&p));
    laptop.update_notebook(&store(&p, &r, "laptop"), &reader(&p), &p.device("laptop").signing, |n| n.ledger_head = Some("cd".repeat(32))).unwrap();
    let before = r.downloads();
    assert!(host.refresh(&store(&p, &r, "host"), &reader(&p)).is_empty());
    assert_eq!(r.downloads(), before + 2, "both records come once");
    for _ in 0..5 {
        assert!(host.refresh(&store(&p, &r, "host"), &reader(&p)).is_empty());
    }
    assert_eq!(r.downloads(), before + 2, "five refreshes later, nothing more was downloaded");
    laptop.update_notebook(&store(&p, &r, "laptop"), &reader(&p), &p.device("laptop").signing, |n| n.ledger_head = Some("ef".repeat(32))).unwrap();
    host.refresh(&store(&p, &r, "host"), &reader(&p));
    assert_eq!(r.downloads(), before + 3, "a changed notebook comes, alone");
    keeper(&p, "desktop", None).update_assistant(&store(&p, &r, "desktop"), &reader(&p), &p.device("desktop").signing, |rec| rec.focus = Some("docs".into())).unwrap();
    let before = r.downloads();
    host.refresh(&store(&p, &r, "host"), &reader(&p));
    assert_eq!(r.downloads(), before + 1, "a new focus comes, alone: the notebook's writer did not change");
    assert_eq!(host.notebook().unwrap().record.ledger_head.as_deref(), Some("ef".repeat(32).as_str()));
}

#[test]
fn as03_after_a_move_the_new_machine_adopts_the_previous_notebook() {
    let p = Person::new("person-1", &["laptop", "desktop", "host"]);
    let r = MemoryRegistry::new();
    turned_on(&p, &r, "desktop");
    let follow_up = FollowUp { at: "2026-11-29T12:00:00Z".into(), on: FollowUpOn::List { project: "github.com/someone/billing".into(), key: "ship".into() }, kind: "check-in".into() };
    let mut laptop = keeper(&p, "laptop", None);
    laptop.refresh(&store(&p, &r, "laptop"), &reader(&p));
    let head = "12".repeat(32);
    laptop
        .update_notebook(&store(&p, &r, "laptop"), &reader(&p), &p.device("laptop").signing, |n| {
            n.follow_ups = vec![follow_up.clone()];
            n.ledger_head = Some(head.clone());
        })
        .unwrap();
    let dir = home("move");
    let mut host = keeper(&p, "host", Some(dir.clone()));
    host.refresh(&store(&p, &r, "host"), &reader(&p));
    assert_eq!(host.notebook().unwrap().signer, p.device("laptop").id(), "read as any reader reads it");

    // `move host` from the desktop's terminal: a new epoch, naming the one
    // before.
    let mut desktop = keeper(&p, "desktop", None);
    desktop
        .update_assistant(&store(&p, &r, "desktop"), &reader(&p), &p.device("desktop").signing, |rec: &mut AssistantRecord| {
            rec.epoch += 1;
            let d = rec.designation.as_mut().unwrap();
            d.previous = Some(PreviousDesignation { device: d.device.clone(), epoch: d.epoch });
            d.device = p.device("host").id().to_string();
            d.epoch = rec.epoch;
        })
        .unwrap();
    // Another reader refuses the old writer's notebook now; the new writer
    // adopts it, history and all, and writes it as its own.
    let problems = desktop.refresh(&store(&p, &r, "desktop"), &reader(&p));
    assert!(matches!(&problems[..], [Problem::Refused { kind: RecordKind::Notebook, .. }]), "{problems:?}");
    assert!(host.refresh(&store(&p, &r, "host"), &reader(&p)).is_empty());
    let adopted = host.notebook().unwrap();
    assert_eq!((adopted.signer, adopted.record.epoch), (p.device("laptop").id(), 1));
    let written = host.update_notebook(&store(&p, &r, "host"), &reader(&p), &p.device("host").signing, |_| {}).unwrap();
    assert_eq!(written, 2);
    let mut phone = keeper(&p, "desktop", None);
    assert!(phone.refresh(&store(&p, &r, "desktop"), &reader(&p)).is_empty());
    let nb = phone.notebook().unwrap();
    assert_eq!((nb.signer, nb.record.epoch), (p.device("host").id(), 2), "the new writer's, under the new epoch");
    assert_eq!((nb.record.follow_ups.clone(), nb.record.ledger_head.clone()), (vec![follow_up.clone()], Some(head.clone())), "the follow-ups and the ledger's hash carried over");

    // Once: the old writer, not yet aware of the move, writes again under
    // its epoch, and the new writer refuses it.
    let stale = Notebook { epoch: 1, ledger_head: Some("ff".repeat(32)), ..Notebook::default() };
    r.set_row(RecordKind::Notebook, Stored { revision: 3, device: None, sealed: p.seal("laptop", &stale, 3).unwrap() });
    let problems = host.refresh(&store(&p, &r, "host"), &reader(&p));
    assert!(matches!(&problems[..], [Problem::Refused { kind: RecordKind::Notebook, revision: 3, why: RecordRefusal::WrongSigner { .. } }]), "{problems:?}");
    // ...after a restart too.
    // The new writer writes over it from the notebook it holds.
    let written = host.update_notebook(&store(&p, &r, "host"), &reader(&p), &p.device("host").signing, |n| n.follow_ups.clear()).unwrap();
    assert_eq!(written, 4);
    assert!(phone.refresh(&store(&p, &r, "desktop"), &reader(&p)).is_empty());
    let nb = phone.notebook().unwrap();
    assert_eq!((nb.revision, nb.signer, nb.record.ledger_head.clone()), (4, p.device("host").id(), Some(head.clone())), "the stale write is gone, the history is not");
    // ...and after a restart the old writer's is still refused.
    r.set_row(RecordKind::Notebook, Stored { revision: 5, device: None, sealed: p.seal("laptop", &stale, 5).unwrap() });
    drop(host);
    let mut restarted = keeper(&p, "host", Some(dir.clone()));
    let problems = restarted.refresh(&store(&p, &r, "host"), &reader(&p));
    assert!(matches!(&problems[..], [Problem::Refused { kind: RecordKind::Notebook, revision: 5, .. }]), "{problems:?}");
    // The restarted writer holds what it wrote, kept sealed in its home,
    // and writes over the stale one from it.
    assert_eq!(restarted.notebook().map(|n| n.revision), Some(4));
    assert_eq!(restarted.update_notebook(&store(&p, &r, "host"), &reader(&p), &p.device("host").signing, |_| {}), Ok(6));
    assert_eq!(restarted.notebook().unwrap().record.ledger_head, Some(head.clone()));
    // With nothing held to write over it from, it is reported, not wiped.
    r.set_row(RecordKind::Notebook, Stored { revision: 7, device: None, sealed: p.seal("desktop", &stale, 7).unwrap() });
    let written = keeper(&p, "host", None).update_notebook(&store(&p, &r, "host"), &reader(&p), &p.device("host").signing, |_| {});
    assert!(matches!(written, Err(Problem::Refused { kind: RecordKind::Notebook, revision: 7, .. })), "{written:?}");
    // Nor over one a registry claims far past anything seen.
    r.set_row(RecordKind::Notebook, Stored { revision: 1 << 40, device: None, sealed: p.seal("laptop", &stale, 1 << 40).unwrap() });
    let written = restarted.update_notebook(&store(&p, &r, "host"), &reader(&p), &p.device("host").signing, |_| {});
    assert!(matches!(written, Err(Problem::Refused { kind: RecordKind::Notebook, .. })), "{written:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
#[ignore = "AS04: a Claude Code run's reported tools equal assistant::TOOLS exactly (assistant::exactly_allowed)"]
fn as04_a_claude_code_runs_tools_equal_the_allow_list() {
    unimplemented!("AS04")
}

#[test]
#[ignore = "AS04: runs queue one at a time; a run past 10 minutes is stopped; triage runs use Sonnet"]
fn as04_runs_queue_one_at_a_time_stop_after_10_minutes_and_triage_uses_sonnet() {
    unimplemented!("AS04")
}

#[test]
#[ignore = "AS04: a run can call each allowed tool and nothing else (fake::ScriptedRun)"]
fn as04_a_run_can_call_each_allowed_tool_and_nothing_else() {
    unimplemented!("AS04")
}

#[test]
#[ignore = "AS04: a brief run's output is stored as a brief with daemon-numbered decisions; a request run's output is returned as the reply"]
fn as04_a_brief_runs_output_is_stored_with_numbered_decisions_and_a_requests_is_the_reply() {
    unimplemented!("AS04")
}

#[test]
#[ignore = "AS05: a decision opened on another machine starts a run within 3 minutes; two changes 30 s apart start one run"]
fn as05_a_decision_opened_elsewhere_starts_a_run_within_3_minutes_and_changes_30_s_apart_start_one() {
    unimplemented!("AS05")
}

#[test]
#[ignore = "AS05: the brief run starts at the set time; a due follow-up starts a run"]
fn as05_the_brief_starts_at_its_time_and_a_due_follow_up_starts_a_run() {
    unimplemented!("AS05")
}

#[test]
#[ignore = "AS05: after 30 hours offline, the brief reports the gap past the change log's 24 hours"]
fn as05_after_30_hours_offline_the_brief_reports_the_gap() {
    unimplemented!("AS05")
}

#[test]
#[ignore = "AS06: Codex: a test asserts the run's tools equal the allow-list, or `gruntas assistant on` with a Codex account is refused naming why"]
fn as06_codex_runs_with_exactly_the_allow_list_or_is_refused_naming_why() {
    unimplemented!("AS06")
}

#[test]
#[ignore = "AS06: pi: a test asserts the run's tools equal the allow-list, or `gruntas assistant on` with a pi account is refused naming why"]
fn as06_pi_runs_with_exactly_the_allow_list_or_is_refused_naming_why() {
    unimplemented!("AS06")
}

#[test]
#[ignore = "AS06: a refused harness never starts a run, and never falls back to a weaker sandbox"]
fn as06_a_refused_harness_never_starts_a_run() {
    unimplemented!("AS06")
}

#[test]
#[ignore = "AS07: every tool call of a run is in the ledger; editing or dropping an entry breaks the chain check"]
fn as07_every_tool_call_is_in_the_ledger_and_an_edited_or_dropped_entry_breaks_the_chain() {
    unimplemented!("AS07")
}

#[test]
#[ignore = "AS07: another machine pages through the ledger (the ledger host command); why notes are framed as untrusted"]
fn as07_another_machine_pages_through_the_ledger_with_notes_framed() {
    unimplemented!("AS07")
}

#[test]
#[ignore = "AS07: the run and answer caps pause at their limits, the person's requests still run, and the pause lifts the next day or on `gruntas assistant resume`"]
fn as07_the_caps_pause_the_persons_requests_still_run_and_the_pause_lifts() {
    unimplemented!("AS07")
}

#[test]
#[ignore = "AS08: a machine refuses an action from a non-designated device, an older epoch and a lapsed lease, naming which, following the record within a presence refresh"]
fn as08_a_machine_refuses_a_non_designated_device_an_older_epoch_and_a_lapsed_lease() {
    unimplemented!("AS08")
}

#[test]
#[ignore = "AS08: the machine setting `assistant off` refuses the assistant's actions there, naming the setting"]
fn as08_assistant_off_on_a_machine_refuses_there() {
    unimplemented!("AS08")
}

#[test]
#[ignore = "AS09: a recommendation is stored per open decision; a person's option answer records a match or a miss"]
fn as09_a_recommendation_is_stored_per_open_decision_and_an_option_answer_records_a_match() {
    unimplemented!("AS09")
}

#[test]
#[ignore = "AS09: the match score counts only option answers in the last 30 days: free text and withdrawn decisions don't count"]
fn as09_the_score_counts_only_option_answers_in_the_last_30_days() {
    unimplemented!("AS09")
}

#[test]
#[ignore = "AS10: two same answers produce a rule proposal; a proposal whose fields don't match two recorded person answers is refused"]
fn as10_two_same_answers_produce_a_proposal_and_a_mismatched_one_is_refused() {
    unimplemented!("AS10")
}

#[test]
#[ignore = "AS10: a matching reversible decision is answered under the rule through the ruleAnswer host command, its basis checked on the owning machine"]
fn as10_a_matching_reversible_decision_is_answered_under_the_rule() {
    unimplemented!("AS10")
}

#[test]
#[ignore = "AS10: a different label set, a missing kind, a non-reversible decision and a deleted rule are each refused naming why"]
fn as10_a_rule_answer_is_refused_for_labels_kind_reversible_and_a_deleted_rule() {
    unimplemented!("AS10")
}

#[test]
#[ignore = "AS11: a person's answer replaces a rule answer before it is applied and reaches the holder; after, it is refused as already applied; an agent can't override"]
fn as11_a_persons_answer_replaces_a_rule_answer_until_applied_and_an_agent_cant_override() {
    unimplemented!("AS11")
}

#[test]
#[ignore = "AS12: an approved plan's message, interrupt and delegate steps run on their targets, once each"]
fn as12_an_approved_plans_steps_run_on_their_targets_once_each() {
    unimplemented!("AS12")
}

#[test]
#[ignore = "AS12: an unapproved, expired, altered or replayed step is refused by the target naming why; the 11th message to one session in a day is refused"]
fn as12_unapproved_expired_altered_and_replayed_steps_and_the_11th_message_are_refused() {
    unimplemented!("AS12")
}

#[test]
#[ignore = "AS12: a step replayed after the target restarts, and a step approved before an `off` then `on`, are refused"]
fn as12_a_step_replayed_after_a_restart_and_one_approved_before_off_then_on_are_refused() {
    unimplemented!("AS12")
}

#[test]
#[ignore = "AS13: a file, the log and a diff are read from another machine, redacted and framed"]
fn as13_a_file_the_log_and_a_diff_are_read_from_another_machine_redacted_and_framed() {
    unimplemented!("AS13")
}

#[test]
#[ignore = "AS13: a repository configured with an external diff, text conversion, file-system monitor, filter, include or alternate runs or reads none of them"]
fn as13_repository_configured_programs_never_run() {
    unimplemented!("AS13")
}

#[test]
#[ignore = "AS13: a path or revision shaped like an option is refused"]
fn as13_option_shaped_paths_and_revisions_are_refused() {
    unimplemented!("AS13")
}

#[test]
#[ignore = "AS13: paths outside the worktree, symlinks out, ignored files, each secret pattern (in files and in diff output) and reads over 32 KB are refused naming the limit"]
fn as13_paths_outside_symlinks_out_ignored_files_secrets_and_big_reads_are_refused_naming_the_limit() {
    unimplemented!("AS13")
}
