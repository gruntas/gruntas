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

/// CL03 — Share a machine with a cluster.
mod cl03 {
    #[test]
    #[ignore = "pending CL03: share a machine with a cluster"]
    fn cl03_joining_and_leaving_are_signed_by_an_owner_device() {
        unimplemented!("CL03");
    }

    #[test]
    #[ignore = "pending CL03: share a machine with a cluster"]
    fn cl03_a_registry_only_add_or_remove_has_no_effect_on_the_machine() {
        unimplemented!("CL03");
    }

    #[test]
    #[ignore = "pending CL03: share a machine with a cluster"]
    fn cl03_marking_a_subscription_login_shareable_is_refused_by_cluster_join_connect_and_instance_share()
     {
        unimplemented!("CL03");
    }

    #[test]
    #[ignore = "pending CL03: share a machine with a cluster"]
    fn cl03_the_announcement_shows_owner_clusters_shareable_instances_and_teammate_slots() {
        unimplemented!("CL03");
    }

    #[test]
    #[ignore = "pending CL03: share a machine with a cluster"]
    fn cl03_an_older_daemons_announcement_is_never_usable_by_teammates() {
        unimplemented!("CL03");
    }

    #[test]
    #[ignore = "pending CL03: share a machine with a cluster"]
    fn cl03_named_cluster_commands_are_refused_on_free_and_pro_and_a_frozen_cluster_says_why() {
        unimplemented!("CL03");
    }

    #[test]
    #[ignore = "pending CL03: share a machine with a cluster"]
    fn cl03_golden_output_for_cluster_cluster_show_the_join_prompt_and_the_nudge() {
        unimplemented!("CL03");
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
mod cl06 {
    #[test]
    #[ignore = "pending CL06: show owners what teammates spent on their shared keys"]
    fn cl06_two_teammates_sessions_on_one_shared_key_show_as_two_rows_of_tokens_and_cost_in_gruntas_budget()
     {
        unimplemented!("CL06");
    }

    #[test]
    #[ignore = "pending CL06: show owners what teammates spent on their shared keys"]
    fn cl06_a_teammate_sees_only_their_own_totals_and_no_session_content_appears() {
        unimplemented!("CL06");
    }

    #[test]
    #[ignore = "pending CL06: show owners what teammates spent on their shared keys"]
    fn cl06_golden_output_for_the_owners_view() {
        unimplemented!("CL06");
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
