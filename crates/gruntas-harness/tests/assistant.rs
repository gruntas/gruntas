//! The assistant on the daemons (the assistant's spec): its records on
//! every device, its runs, triggers, ledger and caps, shadow mode, rules,
//! overrides, plans and repository reads. Each test is a later ticket's
//! acceptance criterion, landed ignored by AS01 and named with its ticket
//! (`asNN_`), for that ticket to fill in and un-ignore. They build on
//! `gruntas_client::assistant`: the records, `basis` (the check every
//! target runs), `TOOLS` (the allow-list), and `fake` (`Person`,
//! `MemoryRegistry`, `ScriptedRun`, `decision`), so none needs a real
//! run or registry.

#[test]
#[ignore = "AS03: two terminals changing the focus and a rule at once both land: the second write conflicts, re-reads and reapplies"]
fn as03_two_terminals_changing_the_focus_and_a_rule_at_once_both_land() {
    unimplemented!("AS03")
}

#[test]
#[ignore = "AS03: a notebook signed by a non-designated device, and any record at a lower revision than seen (remembered across restarts), are refused and logged"]
fn as03_a_notebook_from_a_non_designated_device_and_a_lower_revision_are_refused_and_logged() {
    unimplemented!("AS03")
}

#[test]
#[ignore = "AS03: an unchanged record costs no download on a presence refresh (MemoryRegistry::downloads)"]
fn as03_an_unchanged_record_costs_no_download_on_a_presence_refresh() {
    unimplemented!("AS03")
}

#[test]
#[ignore = "AS03: after a move, the new designated machine adopts the previous notebook once, with its history, follow-ups and ledger hash"]
fn as03_after_a_move_the_new_machine_adopts_the_previous_notebook() {
    unimplemented!("AS03")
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
