//! The assistant at the terminal and in a session (the assistant's spec,
//! D13, D15): `gruntas assistant on|off|move|resume`, `rules`, `ok`,
//! `brief`, `focus`, `decide --brief`, the status line's segment and
//! `/gruntas`. Each test is a later ticket's acceptance criterion, landed
//! ignored by AS01 and named with its ticket (`asNN_`), for that ticket to
//! fill in and un-ignore.

#[test]
#[ignore = "AS08: `gruntas assistant on`, `off`, `move` and `config set assistant` refuse off a terminal; `on` lists the machines it reaches and asks for a yes"]
fn as08_on_off_move_and_the_setting_refuse_off_a_terminal_and_on_lists_the_reach_and_asks() {
    unimplemented!("AS08")
}

#[test]
#[ignore = "AS08: nothing renews the lease without a yes on a terminal; renewal and `gruntas assistant resume` keep the epoch"]
fn as08_nothing_renews_the_lease_without_a_yes_and_renewal_and_resume_keep_the_epoch() {
    unimplemented!("AS08")
}

#[test]
#[ignore = "AS08: a machine set to `steer: children` and not named at `on` is left out of the reach and refuses the assistant's actions"]
fn as08_a_steer_children_machine_not_named_at_on_refuses() {
    unimplemented!("AS08")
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
