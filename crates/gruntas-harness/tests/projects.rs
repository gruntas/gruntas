//! The projects train's acceptance tests (the projects spec), landed
//! pending by its contract ticket, PJ01: one module per ticket, one test
//! per acceptance criterion, each ignored naming the ticket that makes it
//! pass. A ticket un-ignores its own module's tests and writes their
//! bodies, moving one to where its seam lives when that reads better (a
//! resolver table test beside the resolver, a golden case under
//! `tests/golden`), and says so; editing another ticket's test is a
//! deviation its PR names.
//!
//! The seams are the spec's Testing decisions: the resolver as a pure
//! function over fixture repositories built in a temporary directory
//! (`gruntas_client::project`); two people with two homes each against one
//! stand-in registry (gruntas-devregistry, which stores and misbehaves on
//! the `project` and `ledger` record kinds, `tests/projects.rs` there);
//! the hostile-registry cases, as CS10's; golden CLI output
//! (`tests/golden/cases`); and the MCP tools, tested as the god tools are.
//! The contract is `gruntas_client::store::project`,
//! `gruntas_client::store::ledger` and `gruntas_client::project`, whose
//! shared vectors are `crates/gruntas-core/tests/fixtures/project_vectors.json`.


/// PJ02 — Resolve every directory to one project, everywhere.
mod pj02 {
    #[test]
    #[ignore = "pending PJ02: Resolve every directory to one project, everywhere"]
    fn pj02_table_tests_over_fixture_repos_linked_worktrees_submodule_bare_with_worktrees_orphaned_several_remotes_no_remote_file_origin_includeif_insteadof_ssh_host_aliases() {
        unimplemented!("PJ02");
    }

    #[test]
    #[ignore = "pending PJ02: Resolve every directory to one project, everywhere"]
    fn pj02_github_work_alias_mixed_case_https_ssh_github_com_443_and_an_insteadof_shorthand_all_resolve_to_github_com_trip1_gruntas() {
        unimplemented!("PJ02");
    }

    #[test]
    #[ignore = "pending PJ02: Resolve every directory to one project, everywhere"]
    fn pj02_several_remotes_none_origin_the_session_runs_status_shows_unresolved_and_a_list_write_is_refused_with_the_pick_a_remote_line() {
        unimplemented!("PJ02");
    }

    #[test]
    #[ignore = "pending PJ02: Resolve every directory to one project, everywhere"]
    fn pj02_a_repo_with_no_remote_gets_local_id_moving_the_folder_keeps_it_and_its_list_works_and_never_syncs() {
        unimplemented!("PJ02");
    }

    #[test]
    #[ignore = "pending PJ02: Resolve every directory to one project, everywhere"]
    fn pj02_local_and_no_project_appear_nowhere_and_outside_git_status_shows_not_a_repo() {
        unimplemented!("PJ02");
    }

    #[test]
    #[ignore = "pending PJ02: Resolve every directory to one project, everywhere"]
    fn pj02_the_daemon_sees_a_remote_changed_mid_session_without_a_restart() {
        unimplemented!("PJ02");
    }
}

/// PJ03 — Name, alias and rename projects.
mod pj03 {
    #[test]
    #[ignore = "pending PJ03: Name, alias and rename projects"]
    fn pj03_every_d10_step_has_a_golden_test_including_both_error_lines() {
        unimplemented!("PJ03");
    }

    #[test]
    #[ignore = "pending PJ03: Name, alias and rename projects"]
    fn pj03_two_repos_named_app_get_app_and_parent_app_and_an_explicit_colliding_alias_is_refused_naming_the_holder() {
        unimplemented!("PJ03");
    }

    #[test]
    #[ignore = "pending PJ03: Name, alias and rename projects"]
    fn pj03_a_personal_rename_keeps_lists_and_rules_shows_the_notice_once_and_a_second_machine_on_the_old_url_resolves_with_doctor_printing_set_url() {
        unimplemented!("PJ03");
    }

    #[test]
    #[ignore = "pending PJ03: Name, alias and rename projects"]
    fn pj03_a_list_filed_under_github_work_trip1_gruntas_before_this_build_shows_under_gruntas_and_keeps_its_id() {
        unimplemented!("PJ03");
    }

    #[test]
    #[ignore = "pending PJ03: Name, alias and rename projects"]
    fn pj03_a_rolled_back_project_record_on_the_stand_in_is_refused_and_never_un_renames() {
        unimplemented!("PJ03");
    }
}

/// PJ04 — See a project whole: gruntas projects, gruntas project, gruntas_projects.
mod pj04 {
    #[test]
    #[ignore = "pending PJ04: See a project whole: gruntas projects, gruntas project, gruntas_projects"]
    fn pj04_projects_and_project_render_from_two_machines_records_on_the_stand_in_each_marked_as_last_reported() {
        unimplemented!("PJ04");
    }

    #[test]
    #[ignore = "pending PJ04: See a project whole: gruntas projects, gruntas project, gruntas_projects"]
    fn pj04_a_project_argument_goes_through_the_d10_resolver_and_an_unknown_one_gets_the_close_match_error() {
        unimplemented!("PJ04");
    }

    #[test]
    #[ignore = "pending PJ04: See a project whole: gruntas projects, gruntas project, gruntas_projects"]
    fn pj04_gruntas_projects_returns_the_overview_and_with_project_the_page_and_its_json_matches_json() {
        unimplemented!("PJ04");
    }

    #[test]
    #[ignore = "pending PJ04: See a project whole: gruntas projects, gruntas project, gruntas_projects"]
    fn pj04_golden_overview_a_page_with_a_blocked_task_and_an_open_decision_and_a_local_project() {
        unimplemented!("PJ04");
    }
}

/// PJ05 — Default to the project you're in, and add the project activity feed.
mod pj05 {
    #[test]
    #[ignore = "pending PJ05: Default to the project you're in, and add the project activity feed"]
    fn pj05_inside_a_repo_status_and_lists_show_only_that_project_with_the_hint_and_all_or_outside_a_repo_show_everything() {
        unimplemented!("PJ05");
    }

    #[test]
    #[ignore = "pending PJ05: Default to the project you're in, and add the project activity feed"]
    fn pj05_gruntas_lists_from_a_session_in_a_repo_defaults_to_its_project_and_gruntas_status_and_gruntas_changes_do_not() {
        unimplemented!("PJ05");
    }

    #[test]
    #[ignore = "pending PJ05: Default to the project you're in, and add the project activity feed"]
    fn pj05_project_activity_since_1d_prints_that_projects_changes_only_and_gruntas_changes_project_filters_alike() {
        unimplemented!("PJ05");
    }

    #[test]
    #[ignore = "pending PJ05: Default to the project you're in, and add the project activity feed"]
    fn pj05_golden_tests_for_each_default_and_the_header_line() {
        unimplemented!("PJ05");
    }
}

/// PJ06 — Record each project's day in the ledger, and find sessions by project.
mod pj06 {
    #[test]
    #[ignore = "pending PJ06: Record each project's day in the ledger, and find sessions by project"]
    fn pj06_two_machines_sessions_in_one_project_make_two_ledger_records_a_day_and_the_strip_sums_them_each_as_last_reported() {
        unimplemented!("PJ06");
    }

    #[test]
    #[ignore = "pending PJ06: Record each project's day in the ledger, and find sessions by project"]
    fn pj06_a_session_spanning_midnight_counts_each_turn_on_its_start_day() {
        unimplemented!("PJ06");
    }

    #[test]
    #[ignore = "pending PJ06: Record each project's day in the ledger, and find sessions by project"]
    fn pj06_records_older_than_90_days_are_deleted_by_their_writer() {
        unimplemented!("PJ06");
    }

    #[test]
    #[ignore = "pending PJ06: Record each project's day in the ledger, and find sessions by project"]
    fn pj06_sessions_project_gruntas_lists_sessions_from_every_worktree_including_ones_from_before_this_build() {
        unimplemented!("PJ06");
    }

    #[test]
    #[ignore = "pending PJ06: Record each project's day in the ledger, and find sessions by project"]
    fn pj06_a_stale_ledger_on_the_stand_in_shows_the_older_figure_as_last_reported_never_an_invented_one() {
        unimplemented!("PJ06");
    }
}

/// PJ07 — Group repos into one project without it feeling like a chore.
mod pj07 {
    #[test]
    #[ignore = "pending PJ07: Group repos into one project without it feeling like a chore"]
    fn pj07_add_repo_then_remove_repo_leaves_every_list_id_unchanged() {
        unimplemented!("PJ07");
    }

    #[test]
    #[ignore = "pending PJ07: Group repos into one project without it feeling like a chore"]
    fn pj07_same_key_lists_in_two_grouped_repos_render_as_one_row_with_two_repo_lines() {
        unimplemented!("PJ07");
    }

    #[test]
    #[ignore = "pending PJ07: Group repos into one project without it feeling like a chore"]
    fn pj07_a_session_working_in_a_second_repo_produces_a_suggestion_and_ignore_suppresses_it_for_good() {
        unimplemented!("PJ07");
    }

    #[test]
    #[ignore = "pending PJ07: Group repos into one project without it feeling like a chore"]
    fn pj07_an_agents_proposal_is_a_decision_answering_yes_applies_it_and_no_mcp_tool_applies_it_directly() {
        unimplemented!("PJ07");
    }

    #[test]
    #[ignore = "pending PJ07: Group repos into one project without it feeling like a chore"]
    fn pj07_a_session_in_packages_web_of_a_pnpm_workspace_shows_the_label_web() {
        unimplemented!("PJ07");
    }
}

/// PJ08 — Attach a cluster to a project and place work by it.
mod pj08 {
    #[test]
    #[ignore = "pending PJ08: Attach a cluster to a project and place work by it"]
    fn pj08_setting_and_clearing_the_cluster_round_trips_through_the_record_and_shows_in_projects_and_project() {
        unimplemented!("PJ08");
    }

    #[test]
    #[ignore = "pending PJ08: Attach a cluster to a project and place work by it"]
    fn pj08_two_projects_can_attach_the_same_cluster() {
        unimplemented!("PJ08");
    }

    #[test]
    #[ignore = "pending PJ08: Attach a cluster to a project and place work by it"]
    fn pj08_on_beats_the_committed_config_which_beats_the_projects_cluster_which_beats_unpinned_and_the_line_names_the_projects_cluster() {
        unimplemented!("PJ08");
    }
}

/// PJ09 — Share a project with its workspace.
mod pj09 {
    #[test]
    #[ignore = "pending PJ09: Share a project with its workspace"]
    fn pj09_two_people_two_homes_an_admin_shares_and_the_member_sees_lists_decisions_status_lines_and_the_strip_and_no_transcript() {
        unimplemented!("PJ09");
    }

    #[test]
    #[ignore = "pending PJ09: Share a project with its workspace"]
    fn pj09_a_members_share_lands_as_a_request_an_admin_approves_in_one_step() {
        unimplemented!("PJ09");
    }

    #[test]
    #[ignore = "pending PJ09: Share a project with its workspace"]
    fn pj09_a_second_share_of_one_origin_is_refused_already_shared_as_and_a_registry_injected_unsigned_share_is_refused() {
        unimplemented!("PJ09");
    }

    #[test]
    #[ignore = "pending PJ09: Share a project with its workspace"]
    fn pj09_free_a_second_shared_project_is_refused_with_the_upgrade_line() {
        unimplemented!("PJ09");
    }

    #[test]
    #[ignore = "pending PJ09: Share a project with its workspace"]
    fn pj09_the_notice_shows_once_per_machine_and_publish_off_keeps_that_machines_work_personal() {
        unimplemented!("PJ09");
    }

    #[test]
    #[ignore = "pending PJ09: Share a project with its workspace"]
    fn pj09_list_ids_after_sharing_are_project_scoped_and_no_personal_copy_of_an_unfinished_list_remains() {
        unimplemented!("PJ09");
    }
}

/// PJ10 — Restrict a project to a cluster, and remove people from it.
mod pj10 {
    #[test]
    #[ignore = "pending PJ10: Restrict a project to a cluster, and remove people from it"]
    fn pj10_restricted_to_a_named_cluster_a_member_outside_sees_the_name_not_the_content_and_gets_the_hint() {
        unimplemented!("PJ10");
    }

    #[test]
    #[ignore = "pending PJ10: Restrict a project to a cluster, and remove people from it"]
    fn pj10_removing_a_person_rotates_the_key_their_machines_stop_publishing_and_new_records_are_unreadable_to_them() {
        unimplemented!("PJ10");
    }

    #[test]
    #[ignore = "pending PJ10: Restrict a project to a cluster, and remove people from it"]
    fn pj10_project_leave_stops_locally_at_once_and_the_admins_next_device_signs_the_removal() {
        unimplemented!("PJ10");
    }

    #[test]
    #[ignore = "pending PJ10: Restrict a project to a cluster, and remove people from it"]
    fn pj10_adding_a_non_reader_moves_their_unfinished_lists_for_that_repo_into_the_project() {
        unimplemented!("PJ10");
    }

    #[test]
    #[ignore = "pending PJ10: Restrict a project to a cluster, and remove people from it"]
    fn pj10_a_withheld_removal_entry_is_bounded_by_the_staleness_rule_and_an_injected_unsigned_reader_is_refused() {
        unimplemented!("PJ10");
    }
}

/// PJ11 — Prove projects end to end against a hostile registry.
mod pj11 {
    #[test]
    #[ignore = "pending PJ11: Prove projects end to end against a hostile registry"]
    fn pj11_the_end_to_end_suite_passes_on_the_stand_in() {
        unimplemented!("PJ11");
    }

    #[test]
    #[ignore = "pending PJ11: Prove projects end to end against a hostile registry"]
    fn pj11_every_hostile_case_is_refused_or_shown_as_last_reported() {
        unimplemented!("PJ11");
    }
}
