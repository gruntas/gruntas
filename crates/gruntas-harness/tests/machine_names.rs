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
/// setting.
mod mn04 {
    #[test]
    #[ignore = "pending MN04: rename and alias machines from the CLI and MCP"]
    fn mn04_rename_clear_undo_and_alias_add_remove_work_from_the_cli_and_mcp_and_print_the_handle() {
        unimplemented!("MN04");
    }

    #[test]
    #[ignore = "pending MN04: rename and alias machines from the CLI and MCP"]
    fn mn04_from_an_unattended_session_the_person_did_not_start_a_rename_opens_a_decision_and_changes_nothing_until_answered() {
        unimplemented!("MN04");
    }

    #[test]
    #[ignore = "pending MN04: rename and alias machines from the CLI and MCP"]
    fn mn04_from_an_attended_or_started_session_a_rename_applies_at_once_and_at_a_terminal_it_is_never_asked() {
        unimplemented!("MN04");
    }

    #[test]
    #[ignore = "pending MN04: rename and alias machines from the CLI and MCP"]
    fn mn04_the_rename_setting_reads_and_writes_like_steer_with_its_default_documented() {
        unimplemented!("MN04");
    }

    #[test]
    #[ignore = "pending MN04: rename and alias machines from the CLI and MCP"]
    fn mn04_each_change_rings_with_who_and_before_and_after_and_the_old_handle_resolves_for_7_days_then_not() {
        unimplemented!("MN04");
    }

    #[test]
    #[ignore = "pending MN04: rename and alias machines from the CLI and MCP"]
    fn mn04_undo_restores_the_previous_names_once() {
        unimplemented!("MN04");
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
