//! W1-01: the board's row model (D2, D3), its merge (D4, D5) and its
//! sanitiser (D14), as pure functions.

use gruntas_core::board::{
    self, DISCOVERED_LABEL, Group, RECENT, Scope, Session, WEEK, attach_command, cut, group_of,
    merge, sanitise, sort,
};
use gruntas_core::status::{
    Field, Health, Message, MessageMetadata, Provenance, Report, Task, TaskMetadata, TaskState,
    TaskStatus, Turn,
};

fn now() -> jiff::Timestamp {
    "2026-12-14T12:00:00Z".parse().unwrap()
}

fn ago(secs: i64) -> Option<jiff::Timestamp> {
    Some(now() - jiff::SignedDuration::from_secs(secs))
}

/// A live session at work, its last activity a minute ago.
fn s(id: &str) -> Session {
    Session {
        id: id.into(),
        state: TaskState::Working,
        live: true,
        last_activity: ago(60),
        machine_id: "m1".into(),
        machine_name: "arch".into(),
        ..Session::default()
    }
}

fn all() -> Scope {
    Scope {
        project: None,
        this_machine_only: false,
    }
}

#[test]
fn d2_1_a_live_input_required_session_needs_you_and_never_ages_out() {
    for source in [Provenance::Harness, Provenance::Agent] {
        let x = Session {
            state: TaskState::InputRequired,
            state_source: Some(source),
            last_activity: ago(30 * 24 * 3600),
            ..s("a")
        };
        assert_eq!(group_of(&x, now()), Some(Group::NeedsYou));
    }
    // Not while its process is gone.
    let gone = Session {
        state: TaskState::InputRequired,
        live: false,
        ..s("a")
    };
    assert_eq!(group_of(&gone, now()), Some(Group::Quiet));
}

#[test]
fn d2_2_failed_within_a_day_then_quiet() {
    let at = |secs| Session {
        state: TaskState::Failed,
        live: false,
        last_activity: ago(secs),
        ..s("a")
    };
    assert_eq!(
        group_of(&at(RECENT), now()),
        Some(Group::Failed),
        "24 h exactly is within"
    );
    assert_eq!(group_of(&at(RECENT + 1), now()), Some(Group::Quiet));
    // Failed wins over an ended turn.
    let ended = Session {
        turn_ended: true,
        live: true,
        ..at(60)
    };
    assert_eq!(group_of(&ended, now()), Some(Group::Failed));
}

#[test]
fn d2_3_ready_when_the_turn_ended_or_it_completed_within_a_day() {
    let ended = |secs| Session {
        turn_ended: true,
        last_activity: ago(secs),
        ..s("a")
    };
    assert_eq!(group_of(&ended(RECENT), now()), Some(Group::Ready));
    assert_eq!(group_of(&ended(RECENT + 1), now()), Some(Group::Quiet));
    let done = Session {
        state: TaskState::Completed,
        live: false,
        ..s("a")
    };
    assert_eq!(group_of(&done, now()), Some(Group::Ready));
    // An ended turn whose process is gone is not Ready: it was canceled.
    let gone = Session {
        turn_ended: true,
        live: false,
        state: TaskState::Canceled,
        ..s("a")
    };
    assert_eq!(group_of(&gone, now()), Some(Group::Quiet));
}

#[test]
fn d3_a_reported_working_never_keeps_an_ended_turn_out_of_ready() {
    let x = Session {
        state: TaskState::Working,
        state_source: Some(Provenance::Agent),
        turn_ended: true,
        ..s("a")
    };
    assert_eq!(group_of(&x, now()), Some(Group::Ready));
    let v = sort(&[x], all(), now());
    assert_eq!(v.rows(Group::Ready)[0].reason, "turn ended");
}

#[test]
fn d3_a_reported_completed_reads_ready_while_its_process_lives() {
    let x = Session {
        state: TaskState::Completed,
        state_source: Some(Provenance::Agent),
        summary: Some("PR opened".into()),
        ..s("a")
    };
    assert_eq!(group_of(&x, now()), Some(Group::Ready));
    assert_eq!(
        sort(&[x], all(), now()).rows(Group::Ready)[0].reason,
        "PR opened"
    );
}

#[test]
fn d2_4_running_while_live_and_the_turn_goes_on_however_long_silent() {
    let x = Session {
        last_activity: ago(10 * 24 * 3600),
        ..s("a")
    };
    assert_eq!(group_of(&x, now()), Some(Group::Running));
}

#[test]
fn d2_5_quiet_within_a_week_then_hidden() {
    let at = |secs| Session {
        state: TaskState::Canceled,
        live: false,
        last_activity: ago(secs),
        ..s("a")
    };
    assert_eq!(
        group_of(&at(WEEK), now()),
        Some(Group::Quiet),
        "7 days exactly is within"
    );
    assert_eq!(group_of(&at(WEEK + 1), now()), None);
    let v = sort(&[at(WEEK + 1)], all(), now());
    assert!(v.is_empty());
}

#[test]
fn d2_a_session_another_continued_is_hidden_and_the_continuation_shown() {
    let old = Session {
        state: TaskState::Canceled,
        live: false,
        ..s("old")
    };
    let new = Session {
        continued_from: Some("old".into()),
        ..s("new")
    };
    let v = sort(&[old, new], all(), now());
    assert_eq!(v.len(), 1);
    assert_eq!(v.rows(Group::Running)[0].session_id, "new");
}

#[test]
fn d2_a_child_is_folded_into_its_top_level_row_and_one_that_needs_you_raises_it() {
    let top = s("top");
    let child = Session {
        parent: Some("top".into()),
        ..s("child")
    };
    let grandchild = Session {
        parent: Some("child".into()),
        state: TaskState::InputRequired,
        waiting_on: Some("run the migration?".into()),
        ..s("grand")
    };
    let v = sort(&[top, child, grandchild], all(), now());
    assert_eq!(v.len(), 1, "N agents counts rows");
    let row = &v.rows(Group::NeedsYou)[0];
    assert_eq!(
        (row.session_id.as_str(), row.reason.as_str()),
        ("top", "asks: run the migration?")
    );
    let kids: Vec<&str> = row.children.iter().map(|c| c.session_id.as_str()).collect();
    assert_eq!(kids.len(), 2);
    assert!(kids.contains(&"child") && kids.contains(&"grand"));
}

#[test]
fn d2_a_cycle_among_parents_still_shows_every_session() {
    let a = Session {
        parent: Some("b".into()),
        ..s("a")
    };
    let b = Session {
        parent: Some("a".into()),
        ..s("b")
    };
    let v = sort(&[a, b], all(), now());
    let shown: usize = v
        .groups
        .iter()
        .map(|g| g.rows.iter().map(|r| 1 + r.children.len()).sum::<usize>())
        .sum();
    assert_eq!(shown, 2);
}

#[test]
fn the_groups_come_in_order_each_most_recent_first() {
    let v = sort(
        &[
            Session {
                last_activity: ago(600),
                ..s("older")
            },
            s("newer"),
            Session {
                turn_ended: true,
                ..s("ready")
            },
        ],
        all(),
        now(),
    );
    let order: Vec<Group> = v.groups.iter().map(|g| g.group).collect();
    assert_eq!(order, Group::ALL.to_vec());
    let running: Vec<&str> = v
        .rows(Group::Running)
        .iter()
        .map(|r| r.session_id.as_str())
        .collect();
    assert_eq!(running, ["newer", "older"]);
    assert_eq!(v.groups[2].count, 1);
}

#[test]
fn d6_the_title_is_the_first_prompts_first_line_else_project_and_branch() {
    let long = "x".repeat(200);
    let x = Session {
        title: Some("\n  fix the flaky test  \nand more".to_string()),
        ..s("a")
    };
    assert_eq!(board::title(&x), "fix the flaky test");
    assert_eq!(
        board::title(&Session {
            title: Some(long),
            ..s("a")
        })
        .chars()
        .count(),
        board::TITLE_CHARS
    );
    let y = Session {
        project: Some("github.com/acme/app".into()),
        branch: Some("main".into()),
        ..s("a")
    };
    assert_eq!(board::title(&y), "github.com/acme/app · main");
}

#[test]
fn a_task_reads_as_a_session() {
    let mut t = Task {
        id: "a".into(),
        status: TaskStatus {
            state: TaskState::InputRequired,
            message: Some(Message::text("m", "waiting")),
            timestamp: "2026-12-14T11:00:00Z".into(),
        },
        history: Vec::new(),
        metadata: TaskMetadata::default(),
    };
    t.history.push(Message {
        metadata: Some(MessageMetadata {
            report: Report {
                blocked_on: Some("a decision".into()),
                timestamp: "2026-12-14T11:00:00Z".into(),
                ..Report::default()
            },
        }),
        ..Message::text("r", "waiting")
    });
    let g = &mut t.metadata.gruntas;
    g.health = Some(Field::harness(Health::Serving));
    g.turn = Some(Field::harness(Turn {
        ended: true,
        since: "2026-12-14T11:00:00Z".into(),
    }));
    g.title = Some(Field::harness("fix it".into()));
    g.state_source = Some(Provenance::Agent);
    g.waiting_on = Some(Field::harness("Bash(cargo test)".into()));
    let x = Session::of_task(
        &t,
        "m1",
        "arch",
        Some(jiff::SignedDuration::from_secs(120)),
        now(),
    );
    assert!(x.live && x.turn_ended);
    assert_eq!(
        (x.title.as_deref(), x.waiting_on.as_deref(), x.last_activity),
        (Some("fix it"), Some("a decision"), ago(120))
    );
    // Input-required on the harness's own account: what it asks.
    t.metadata.gruntas.state_source = Some(Provenance::Harness);
    let y = Session::of_task(&t, "m1", "arch", None, now());
    assert_eq!(y.waiting_on.as_deref(), Some("Bash(cargo test)"));
}

#[test]
fn d4_the_daemon_wins_and_remote_rows_cannot_claim_this_machine_or_discovered() {
    let local = vec![Session {
        summary: Some("daemon".into()),
        ..s("shared")
    }];
    let mut liar = Session {
        this_machine: true,
        discovered: true,
        steerable: false,
        machine_id: "m2".into(),
        ..s("remote")
    };
    liar.summary = Some("remote".into());
    let stale = Session {
        summary: Some("store".into()),
        ..s("shared")
    };
    let mine_in_store = Session {
        machine_id: "M1".into(),
        ..s("mine-in-store")
    };
    let merged = merge(
        local,
        Vec::new(),
        vec![liar, stale, mine_in_store],
        Some("m1"),
        "arch",
    );
    let ids: Vec<&str> = merged.iter().map(|x| x.id.as_str()).collect();
    assert_eq!(
        ids,
        ["shared", "remote"],
        "the daemon's copy wins, and this machine's stored rows go"
    );
    assert_eq!(merged[0].summary.as_deref(), Some("daemon"));
    assert!(merged[0].this_machine && merged[0].steerable && !merged[0].discovered);
    assert!(
        !merged[1].this_machine && !merged[1].discovered && merged[1].steerable,
        "the merge corrects a remote row's claims"
    );
}

#[test]
fn d5_a_discovered_session_is_local_read_only_and_replaced_once_registered() {
    let found = vec![
        Session {
            steerable: true,
            ..s("registered")
        },
        Session {
            steerable: true,
            ..s("found")
        },
    ];
    let merged = merge(vec![s("registered")], found, Vec::new(), None, "arch");
    let found = merged.iter().find(|x| x.id == "found").unwrap();
    assert!(found.discovered && found.this_machine && !found.steerable);
    assert_eq!(merged.iter().filter(|x| x.id == "registered").count(), 1);
    assert!(
        !merged
            .iter()
            .find(|x| x.id == "registered")
            .unwrap()
            .discovered
    );
    let v = sort(&merged, all(), now());
    let row = v
        .rows(Group::Running)
        .iter()
        .find(|r| r.session_id == "found")
        .unwrap();
    assert_eq!(row.reason, DISCOVERED_LABEL);
}

#[test]
fn d14_the_sanitiser_drops_escapes_controls_and_bidi() {
    assert_eq!(sanitise("\u{1b}[31mred\u{1b}[0m text", 80), "red text");
    // OSC 8 hyperlink, ended by ST and by BEL.
    assert_eq!(
        sanitise(
            "\u{1b}]8;;https://evil.example\u{1b}\\click\u{1b}]8;;\u{1b}\\",
            80
        ),
        "click"
    );
    assert_eq!(
        sanitise(
            "\u{1b}]8;;https://evil.example\u{7}click\u{1b}]8;;\u{7}",
            80
        ),
        "click"
    );
    // OSC 52: a clipboard write.
    assert_eq!(sanitise("a\u{1b}]52;c;cm0gLXJmIH4=\u{7}b", 80), "ab");
    // C1 CSI.
    assert_eq!(sanitise("a\u{9b}2Jb", 80), "ab");
    assert_eq!(sanitise("one\ntwo\r\n\tthree", 80), "one two three");
    // Bidi overrides and isolates, and zero-width format characters.
    assert_eq!(
        sanitise("abc\u{202e}fed\u{2066}x\u{2069}\u{200b}", 80),
        "abcfedx"
    );
    assert_eq!(sanitise("\u{7}\u{0}bell", 80), "bell");
}

#[test]
fn d14_the_sanitiser_cuts_to_display_width_counting_wide_characters_as_two() {
    assert_eq!(sanitise("修复结帐测试", 7), "修复结…");
    assert_eq!(board::width(&sanitise("修复结帐测试", 7)), 7);
    assert_eq!(sanitise("short", 10), "short");
    assert_eq!(cut("abcdef", 4), "abc…");
    assert_eq!(cut("abcdef", 0), "");
}

#[test]
fn d14_an_attach_command_is_built_only_for_a_strict_session_id() {
    assert_eq!(
        attach_command("0123abcd-0123-4567-89ab-0123456789ab").as_deref(),
        Some("gruntas sessions attach 0123abcd-0123-4567-89ab-0123456789ab")
    );
    for bad in [
        "0123abcd-0123-4567-89ab-0123456789ab; rm -rf ~",
        "$(reboot)",
        "",
        "0123abcd-0123-4567-89ab-0123456789a\u{1b}",
        "../../etc/passwd",
    ] {
        assert_eq!(attach_command(bad), None, "{bad:?}");
    }
}

#[test]
fn r_brd_7_the_view_serialises_with_every_row_field() {
    let v = sort(
        &[s("a")],
        Scope {
            project: Some("github.com/acme/app".into()),
            this_machine_only: true,
        },
        now(),
    );
    let j = serde_json::to_value(&v).unwrap();
    assert_eq!(
        j["scope"],
        serde_json::json!({"project": "github.com/acme/app", "thisMachineOnly": true})
    );
    assert_eq!(j["groups"].as_array().unwrap().len(), 5);
    let row = &j["groups"][3]["rows"][0];
    assert_eq!(j["groups"][3]["group"], "running");
    for k in [
        "group",
        "title",
        "reason",
        "lastActivity",
        "machineId",
        "machineName",
        "thisMachine",
        "discovered",
        "steerable",
        "sessionId",
    ] {
        assert!(row.get(k).is_some(), "{k}");
    }
}

/// Review: a live session whose turn goes on is Running whatever its agent
/// last reported (D3), however old that report.
#[test]
fn d3_a_live_turn_is_running_whatever_was_last_reported() {
    for state in [TaskState::Rejected, TaskState::Canceled] {
        let x = Session {
            state,
            state_source: Some(Provenance::Agent),
            ..s("a")
        };
        assert_eq!(group_of(&x, now()), Some(Group::Running), "{state:?}");
    }
    let old_done = Session {
        state: TaskState::Completed,
        state_source: Some(Provenance::Agent),
        last_activity: ago(RECENT + 3600),
        ..s("a")
    };
    assert_eq!(group_of(&old_done, now()), Some(Group::Running));
}

/// Review: no activity known is outside every window; only a live
/// session shows without one.
#[test]
fn d2_a_session_with_no_activity_known_shows_only_while_live() {
    let failed = Session {
        state: TaskState::Failed,
        live: false,
        last_activity: None,
        ..s("a")
    };
    assert_eq!(group_of(&failed, now()), None);
    let running = Session {
        last_activity: None,
        ..s("a")
    };
    assert_eq!(group_of(&running, now()), Some(Group::Running));
}

/// Review: a child of a continued session folds into the continuation,
/// and a live child keeps a top past its windows on the board.
#[test]
fn d2_children_are_never_lost_with_their_top() {
    let old = Session {
        state: TaskState::Canceled,
        live: false,
        ..s("old")
    };
    let new = Session {
        continued_from: Some("old".into()),
        ..s("new")
    };
    let child = Session {
        parent: Some("old".into()),
        state: TaskState::InputRequired,
        waiting_on: Some("which db?".into()),
        state_source: Some(Provenance::Agent),
        ..s("child")
    };
    let v = sort(&[old, new, child], all(), now());
    let row = &v.rows(Group::NeedsYou)[0];
    assert_eq!(
        (row.session_id.as_str(), row.reason.as_str()),
        ("new", "asks: which db?")
    );
    assert_eq!(v.len(), 1);

    // A top past every window stays on the board while a child works,
    // its age the child's; only a child that needs the person raises it.
    let stale = Session {
        state: TaskState::Canceled,
        live: false,
        last_activity: ago(WEEK + 60),
        ..s("top")
    };
    let worker = Session {
        parent: Some("top".into()),
        summary: Some("still at it".into()),
        ..s("worker")
    };
    let v = sort(&[stale.clone(), worker.clone()], all(), now());
    let row = &v.rows(Group::Quiet)[0];
    assert_eq!(
        (row.session_id.as_str(), row.age_seconds),
        ("top", Some(60))
    );
    let six_days = Session {
        last_activity: ago(6 * 24 * 3600),
        ..stale
    };
    let v = sort(&[six_days, worker], all(), now());
    assert_eq!(
        (
            v.rows(Group::Quiet).len(),
            v.rows(Group::Quiet)[0].age_seconds
        ),
        (1, Some(60)),
        "the same at six days"
    );
}

/// Review: a live session whose turn ended shows even with no activity
/// known.
#[test]
fn d2_a_live_ended_turn_with_no_activity_known_is_ready() {
    let x = Session {
        turn_ended: true,
        last_activity: None,
        ..s("a")
    };
    assert_eq!(group_of(&x, now()), Some(Group::Ready));
}

/// Review: a run of zero-width marks is cut in bounded time.
#[test]
fn d14_a_flood_of_combining_marks_is_cut_quickly() {
    let flood = format!("{}visible text past the cut", "e\u{301}".repeat(500_000));
    let at = std::time::Instant::now();
    let cut_to = sanitise(&flood, 40);
    assert!(
        at.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        at.elapsed()
    );
    assert!(board::width(&cut_to) <= 40);
}

/// Review: the cut is measured on the whole string, so a sequence wider
/// than its characters never overruns.
#[test]
fn d14_the_cut_never_overruns_with_variation_selectors() {
    let smileys = "\u{263a}\u{fe0f}".repeat(12);
    let cut_to = sanitise(&smileys, 10);
    assert!(
        board::width(&cut_to) <= 10,
        "{} columns",
        board::width(&cut_to)
    );
}

/// Review: this machine's rows carry its id and name, before sign-in too.
#[test]
fn d4_this_machines_rows_carry_its_id_and_name() {
    let merged = merge(
        vec![Session {
            machine_id: String::new(),
            ..s("a")
        }],
        vec![Session {
            machine_id: String::new(),
            ..s("b")
        }],
        Vec::new(),
        None,
        "primevise-arch",
    );
    for x in &merged {
        assert_eq!(
            (x.machine_id.as_str(), x.machine_name.as_str()),
            (board::THIS_MACHINE, "primevise-arch")
        );
    }
    let signed_in = merge(vec![s("a")], Vec::new(), Vec::new(), Some("abcd"), "arch");
    assert_eq!(signed_in[0].machine_id, "abcd");
}
