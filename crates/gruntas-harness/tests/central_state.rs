//! The central state train's acceptance tests (central state spec), landed
//! pending by its contract ticket, CS01: one module per ticket, one test
//! per acceptance criterion, each ignored naming the ticket that makes it
//! pass. A ticket un-ignores its own module's tests and writes their
//! bodies; editing another ticket's test is a deviation its PR names.
//!
//! The seam is the stand-in registry (gruntas-devregistry) driven through
//! `gruntas_api::sync`, daemons two at a time against one stand-in, and
//! the store's records and fold from `gruntas_client::store` (CS01), whose
//! shared vectors are `crates/gruntas-core/tests/fixtures/store_vectors.json`.

/// CS03 — Read session status from the store.
mod cs03 {
    #[test]
    #[ignore = "pending CS03: read session status from the store"]
    fn cs03_gruntas_status_on_either_of_two_daemons_shows_both_machines_sessions_without_a_host_command_or_board_fetch() {
        unimplemented!("CS03");
    }

    #[test]
    #[ignore = "pending CS03: read session status from the store"]
    fn cs03_a_status_change_reaches_the_other_machines_reader_within_5_s_plus_one_feed_round() {
        unimplemented!("CS03");
    }

    #[test]
    #[ignore = "pending CS03: read session status from the store"]
    fn cs03_a_stopped_daemons_sessions_show_last_known_age_health_unknown_never_working() {
        unimplemented!("CS03");
    }

    #[test]
    #[ignore = "pending CS03: read session status from the store"]
    fn cs03_a_record_a_misbehaving_stand_in_withholds_is_caught_by_the_head_and_reported() {
        unimplemented!("CS03");
    }

    #[test]
    #[ignore = "pending CS03: read session status from the store"]
    fn cs03_an_older_daemon_still_shows_through_its_board_marked_as_needing_an_update() {
        unimplemented!("CS03");
    }
}

/// CS04 — Keep one list across machines.
mod cs04 {
    #[test]
    #[ignore = "pending CS04: keep one list across machines"]
    fn cs04_one_repository_over_ssh_on_one_machine_and_https_on_another_names_one_list() {
        unimplemented!("CS04");
    }

    #[test]
    #[ignore = "pending CS04: keep one list across machines"]
    fn cs04_two_machines_creating_one_key_at_once_leave_one_list_with_both_sets_of_tasks_merged_by_id() {
        unimplemented!("CS04");
    }

    #[test]
    #[ignore = "pending CS04: keep one list across machines"]
    fn cs04_a_session_taken_to_another_machine_keeps_its_list_and_the_take_writes_no_list_version() {
        unimplemented!("CS04");
    }

    #[test]
    #[ignore = "pending CS04: keep one list across machines"]
    fn cs04_a_new_session_after_a_rollover_takes_the_list_over_in_one_write() {
        unimplemented!("CS04");
    }

    #[test]
    #[ignore = "pending CS04: keep one list across machines"]
    fn cs04_a_holder_whose_heads_went_stale_can_be_claimed_and_one_with_a_fresh_head_cannot() {
        unimplemented!("CS04");
    }

    #[test]
    #[ignore = "pending CS04: keep one list across machines"]
    fn cs04_gruntas_lists_from_a_third_machine_shows_the_list_with_no_lists_command_sent() {
        unimplemented!("CS04");
    }
}

/// CS05 — Queue offline list edits and upload existing lists.
mod cs05 {
    #[test]
    #[ignore = "pending CS05: queue offline list edits and upload existing lists"]
    fn cs05_tasks_added_with_the_stand_in_down_land_on_reconnect_merged_with_another_machines() {
        unimplemented!("CS05");
    }

    #[test]
    #[ignore = "pending CS05: queue offline list edits and upload existing lists"]
    fn cs05_two_machines_with_one_key_in_their_lists_json_upload_one_list_with_both_sets_of_tasks() {
        unimplemented!("CS05");
    }

    #[test]
    #[ignore = "pending CS05: queue offline list edits and upload existing lists"]
    fn cs05_the_outbox_outlives_a_daemon_restart() {
        unimplemented!("CS05");
    }

    #[test]
    #[ignore = "pending CS05: queue offline list edits and upload existing lists"]
    fn cs05_a_replay_after_the_list_was_claimed_elsewhere_is_dropped_and_the_next_gruntas_list_says_so() {
        unimplemented!("CS05");
    }

    #[test]
    #[ignore = "pending CS05: queue offline list edits and upload existing lists"]
    fn cs05_an_older_devices_decide_to_a_new_daemon_is_judged_as_today_and_lands_in_the_list_record() {
        unimplemented!("CS05");
    }
}

/// CS06 — Answer decisions with signed intents and holder rulings.
mod cs06 {
    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_an_agents_answer_then_a_persons_before_apply_applies_the_persons_and_shows_the_agents_replaced() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_a_persons_answer_after_apply_reads_already_applied() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_the_asker_or_a_session_it_started_on_another_machine_is_refused() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_an_answer_while_the_holders_machine_is_down_shows_queued_and_is_applied_when_it_returns() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_free_text_from_a_remote_surface_without_the_fresh_verification_is_refused() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_a_person_answer_signed_by_another_machines_daemon_is_judged_as_an_agents() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_of_two_person_answers_before_apply_the_later_is_applied() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_a_retracted_intent_is_never_applied_and_an_expired_one_is_refused_with_its_reason() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_no_decide_host_command_is_sent_to_a_capable_machine() {
        unimplemented!("CS06");
    }
}

/// CS07 — Move the change log into the store.
mod cs07 {
    #[test]
    #[ignore = "pending CS07: move the change log into the store"]
    fn cs07_working_input_required_working_between_two_looks_shows_all_three_in_gruntas_changes() {
        unimplemented!("CS07");
    }

    #[test]
    #[ignore = "pending CS07: move the change log into the store"]
    fn cs07_the_designated_daemon_sends_no_lists_or_changes_command_to_a_capable_machine() {
        unimplemented!("CS07");
    }

    #[test]
    #[ignore = "pending CS07: move the change log into the store"]
    fn cs07_an_offline_machines_changes_up_to_its_last_head_are_listed_marked_last_known() {
        unimplemented!("CS07");
    }
}

/// CS08 — Deliver host commands over the daemon's long-poll.
mod cs08 {
    #[test]
    #[ignore = "pending CS08: deliver host commands over the daemon's long-poll"]
    fn cs08_gruntas_message_to_an_idle_session_on_another_online_machine_arrives_within_2_s() {
        unimplemented!("CS08");
    }

    #[test]
    #[ignore = "pending CS08: deliver host commands over the daemon's long-poll"]
    fn cs08_a_dropped_long_poll_reconnects_and_no_command_is_lost_or_run_twice() {
        unimplemented!("CS08");
    }
}

/// CS09 — Run the inbox and push from the store.
mod cs09 {
    #[test]
    #[ignore = "pending CS09: run the inbox and push from the store"]
    fn cs09_the_inbox_renders_from_cache_before_the_network_answers_then_catches_up_from_the_feed() {
        unimplemented!("CS09");
    }

    #[test]
    #[ignore = "pending CS09: run the inbox and push from the store"]
    fn cs09_an_inbox_answer_is_a_signed_intent_the_fold_accepts_and_shows_sent_queued_then_the_ruling() {
        unimplemented!("CS09");
    }

    #[test]
    #[ignore = "pending CS09: run the inbox and push from the store"]
    fn cs09_free_text_without_the_passkey_ceremony_cannot_be_sent() {
        unimplemented!("CS09");
    }

    #[test]
    #[ignore = "pending CS09: run the inbox and push from the store"]
    fn cs09_a_push_contains_no_record_content() {
        unimplemented!("CS09");
    }

    #[test]
    #[ignore = "pending CS09: run the inbox and push from the store"]
    fn cs09_continue_on_another_machine_with_the_holders_machine_off_moves_the_session_and_the_list_follows() {
        unimplemented!("CS09");
    }
}
