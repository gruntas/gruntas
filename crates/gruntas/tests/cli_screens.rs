//! The CLI language's golden screens (R-CLI-1, D13): each file in
//! tests/fixtures/screens is one screen as a person reads it, opened by the
//! `$ gruntas …` line that made it. `GRUNTAS_BLESS=1` rewrites the ones
//! this file makes. Every file is held to `screen::lint_kind`: 72 columns,
//! the banned characters and words outside commands, flags and echoed
//! input, one `→`, no `✓ … but`, and, for an error or one-thing screen, 12
//! lines. A file's kind is its name's first word: `error-`, `list-`,
//! `help-`, else one thing.

use gruntas::output::screen::{Kind, lint_kind};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/screens")
}

fn screens() -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .collect();
    all.sort();
    all
}

/// `gruntas <args>` as a person at a terminal reads it with no colour: a
/// home of its own, `--format human`, stdout then stderr, opened by the
/// line that was typed.
fn run(name: &str, args: &[&str]) -> String {
    let home = std::env::temp_dir().join(format!("gruntas-screens-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_gruntas"))
        .args(["--format", "human"])
        .args(args)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", &home)
        .env("GRUNTAS_HOME", home.join(".gruntas"))
        .env("NO_COLOR", "1")
        .env("GRUNTAS_REGISTRY_URL", "http://127.0.0.1:9")
        // Not in this checkout: no repository's project leaks into a screen.
        .current_dir(&home)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&home);
    let mut text = format!("$ gruntas {}\n", args.join(" "));
    text.push_str(&String::from_utf8_lossy(&out.stdout));
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// Held to its golden file, which `GRUNTAS_BLESS=1` rewrites.
fn golden(name: &str, text: &str) {
    let file = dir().join(format!("{name}.txt"));
    if std::env::var_os("GRUNTAS_BLESS").is_some() {
        std::fs::create_dir_all(dir()).unwrap();
        std::fs::write(&file, text).unwrap();
    }
    let want = std::fs::read_to_string(&file).unwrap_or_else(|_| {
        panic!(
            "no golden screen {}: run with GRUNTAS_BLESS=1",
            file.display()
        )
    });
    assert_eq!(
        text, want,
        "the {name} screen changed (GRUNTAS_BLESS=1 rewrites it)"
    );
}

/// R-CLI-13: every golden screen passes the lint.
#[test]
fn r_cli_13_every_screen_passes_the_lint() {
    let mut failed = Vec::new();
    for file in screens() {
        let name = file.file_stem().unwrap().to_string_lossy().into_owned();
        // A `.colour` screen is linted as it reads: its colour codes away.
        let text = plain(&std::fs::read_to_string(&file).unwrap());
        for b in lint_kind(&text, Kind::of_file(&name)) {
            failed.push(format!("{name}: {b}"));
        }
    }
    assert!(
        failed.is_empty(),
        "the CLI language:\n{}",
        failed.join("\n")
    );
}

/// A screen without its colour codes.
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut esc = false;
    for c in s.chars() {
        match (esc, c) {
            (false, '\x1b') => esc = true,
            (true, 'm') => esc = false,
            (true, _) => {}
            (false, c) => out.push(c),
        }
    }
    out
}

/// R-CLI-1, L16: every screen in colour has its twin without, and reads
/// the same with the colour taken away (NO_COLOR): colour is on glyphs.
#[test]
fn r_cli_1_every_colour_screen_reads_the_same_without_colour() {
    for file in screens() {
        let name = file.file_stem().unwrap().to_string_lossy().into_owned();
        let Some(base) = name.strip_suffix(".colour") else {
            continue;
        };
        let coloured = std::fs::read_to_string(&file).unwrap();
        assert!(coloured.contains('\x1b'), "{name} has no colour");
        let twin = std::fs::read_to_string(dir().join(format!("{base}.txt")))
            .unwrap_or_else(|_| panic!("{name} has no twin {base}.txt"));
        assert_eq!(
            plain(&coloured),
            twin,
            "{name} reads differently without colour"
        );
    }
    for want in [
        "legend",
        "list-status",
        "help-bare-needs-you",
        "list-machines",
        "list-machines-show",
        "doctor",
        "server-stale",
        "server-serving",
        "error-not-signed-in",
    ] {
        assert!(
            dir().join(format!("{want}.colour.txt")).is_file(),
            "{want} has no colour twin"
        );
    }
}

/// R-CLI-4, L16: with no terminal, machines add with no address asks an
/// attended agent for one, as data; a script gets the refusal it had (D17).
#[test]
#[cfg(all(feature = "harness", unix))]
fn r_cli_4_machines_add_with_no_address_off_a_terminal_is_needs_answer() {
    let root = std::env::temp_dir().join(format!("gruntas-add-needs-{}", std::process::id()));
    let (home, run) = (root.join("home"), root.join("run"));
    std::fs::create_dir_all(&run).unwrap();
    let add = || {
        let out = Command::new(env!("CARGO_BIN_EXE_gruntas"))
            .args(["machines", "add"])
            .env_clear()
            .env("HOME", &home)
            .env("XDG_RUNTIME_DIR", &run)
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(!out.status.success());
        serde_json::from_slice::<serde_json::Value>(&out.stderr).unwrap()
    };
    // A script: a person is needed, as before.
    assert_eq!(add()["error"]["error"], "confirmation_required");
    // An attended agent: this test, registered as Claude's session.
    {
        use gruntas_harness::daemon::registry::Registry;
        use gruntas_harness::protocol::{Activity, Attendance, PluginHarness, Registration};
        let (h, r) = (home.clone(), run.clone());
        let env = move |k: &str| match k {
            "HOME" => h.display().to_string(),
            "XDG_RUNTIME_DIR" => r.display().to_string(),
            _ => String::new(),
        };
        let dir = gruntas_harness::daemon::dir(&env).unwrap();
        let mut registry = Registry::read(&dir);
        registry.apply(&Activity::Register(Registration {
            session_id: "s-attended".into(),
            harness: PluginHarness::Claude,
            harness_pid: Some(std::process::id()),
            config_home: None,
            cwd: None,
            repository: None,
            transcript_path: None,
            attendance: Some(Attendance::Attended),
        }));
        registry.save(&dir).unwrap();
    }
    let e = add();
    assert_eq!(
        (
            e["error"]["error"].as_str(),
            e["error"]["question"]["id"].as_str(),
            e["error"]["question"]["flag"].as_str()
        ),
        (Some("needs_answer"), Some("host"), Some("<host>")),
        "{e}"
    );
    assert!(
        e["error"]["fix_command"].is_null(),
        "a placeholder is no command to run: {e}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// R-CLI-6, L16: `machines add --agents`, the mockup's brief, as a golden.
#[test]
fn r_cli_6_the_machines_add_brief_as_a_golden() {
    if !cfg!(all(feature = "harness", unix)) {
        return;
    }
    let b = serde_json::to_string_pretty(&brief("machines add")).unwrap() + "\n";
    let file = dir().join("agents-machines-add.json");
    if std::env::var_os("GRUNTAS_BLESS").is_some() {
        std::fs::write(&file, &b).unwrap();
    }
    assert_eq!(
        b,
        std::fs::read_to_string(&file).unwrap_or_default(),
        "the brief changed (GRUNTAS_BLESS=1 rewrites it)"
    );
}

/// R-CLI-12, L10: an unknown command is one line and one suggestion, old
/// words first, spelling after.
#[test]
fn r_cli_12_an_unknown_command_is_one_line_and_one_suggestion() {
    let machines = cfg!(all(feature = "harness", unix));
    for (name, args) in [
        ("error-unknown-pairing", &["pairing"][..]),
        ("error-unknown-device", &["device"][..]),
        ("error-unknown-krowk", &["krowk", "push", "shot.png"][..]),
        ("error-unknown-typo", &["pussh"][..]),
        ("error-unknown-nonsense", &["zzzqqq"][..]),
    ] {
        // Old words map to `machines add` only where the build has it.
        if !machines && matches!(name, "error-unknown-pairing" | "error-unknown-device") {
            continue;
        }
        let text = run(name, args);
        assert!(
            text.lines()
                .nth(1)
                .is_some_and(|l| l.starts_with("✗ No command called ")),
            "{text}"
        );
        assert_eq!(text.matches('→').count(), 1, "{text}");
        golden(name, &text);
    }
}

/// R-CLI-2, L03: the common errors a fresh machine can meet, as the
/// binary prints them, in four parts. The rest of the twenty are held to
/// the lint in `output::errors`'s own test.
#[test]
fn r_cli_2_the_common_errors_as_goldens() {
    let mut cases = vec![
        ("error-unknown-flag", &["push", "--nope"][..]),
        ("error-not-signed-in", &["whoami"][..]),
        ("error-not-signed-in-billing", &["billing"][..]),
    ];
    if cfg!(feature = "sessions") {
        cases.extend([
            ("error-session-needed", &["sessions", "show"][..]),
            ("error-no-session", &["sessions", "show", "abc123"][..]),
        ]);
    }
    if cfg!(all(feature = "harness", unix)) {
        cases.extend([
            ("error-unknown-subcommand", &["machines", "frob"][..]),
            ("error-no-project", &["project", "grunt"][..]),
            ("error-not-set-up", &["sync", "status"][..]),
            (
                "error-no-worktree",
                &["worktrees", "remove", "feature-x"][..],
            ),
        ]);
    }
    for (name, args) in cases {
        let text = run(name, args);
        assert!(
            !text.contains("Code:") && text.lines().nth(1).is_some_and(|l| l.starts_with("✗ ")),
            "{text}"
        );
        golden(name, &text);
    }
}

/// R-CLI-7, L08: the default help, every command, and three commands' own
/// help, as goldens.
#[test]
fn r_cli_7_help_screens() {
    for (name, args) in [
        ("help", &["help"][..]),
        ("help-all", &["help", "--all"][..]),
        ("help-push", &["help", "push"][..]),
        ("help-machines", &["help", "machines"][..]),
        ("help-run", &["help", "run"][..]),
    ] {
        golden(name, &run(name, args));
    }
}

/// The catalog as `gruntas help --json` gives it.
fn catalog() -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_gruntas"))
        .args(["help", "--json"])
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    v.get("data").cloned().unwrap_or(v)
}

/// `gruntas <words> --agents`, parsed.
fn brief(words: &str) -> serde_json::Value {
    let home = std::env::temp_dir().join(format!("gruntas-brief-{}", std::process::id()));
    let out = Command::new(env!("CARGO_BIN_EXE_gruntas"))
        .args(words.split(' '))
        .arg("--agents")
        .env("GRUNTAS_HOME", home.join(".gruntas"))
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{words} --agents: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{words} --agents is no JSON: {e}"))
}

/// A brief has its keys, each of its type (D6).
fn schema_valid(words: &str, b: &serde_json::Value) {
    assert_eq!(b["command"], words, "{b}");
    for key in ["usage", "summary"] {
        assert!(b[key].is_string(), "{words}: {key}");
    }
    for key in [
        "args",
        "flags",
        "global_flags",
        "questions",
        "notes",
        "errors",
    ] {
        assert!(b[key].is_array(), "{words}: {key} in {b}");
    }
    assert!(
        b["exit"].is_object() && b["exit"]["0"].is_string(),
        "{words}: exit"
    );
    for q in b["questions"].as_array().unwrap() {
        assert!(
            q["id"].is_string()
                && q["message"].is_string()
                && ["text", "boolean", "select"].contains(&q["kind"].as_str().unwrap_or_default()),
            "{words}: {q}"
        );
        assert!(
            ["flag", "person"].contains(&q["answered_by"].as_str().unwrap_or_default()),
            "{words}: {q}"
        );
    }
    for e in b["errors"].as_array().unwrap() {
        assert!(
            e["error"].is_string() && e["retryable"].is_boolean() && e["exit"].is_i64(),
            "{words}: {e}"
        );
        assert!(
            b["exit"][e["exit"].to_string()].is_string(),
            "{words}: exit {} unexplained",
            e["exit"]
        );
    }
}

/// R-CLI-6, L07: every catalog command answers --agents with a brief.
#[test]
fn r_cli_6_every_command_answers_agents_with_a_brief() {
    // Every command, at every depth: `machines recovery new` too.
    fn walk(cmd: &serde_json::Value, prefix: &str, n: &mut usize) {
        let words = format!("{prefix}{}", cmd["name"].as_str().unwrap())
            .trim()
            .to_string();
        schema_valid(&words, &brief(&words));
        *n += 1;
        for sub in cmd["subcommands"].as_array().into_iter().flatten() {
            walk(sub, &format!("{words} "), n);
        }
    }
    let c = catalog();
    let mut n = 0;
    for cmd in c["commands"].as_array().unwrap() {
        walk(cmd, "", &mut n);
    }
    assert!(n > 30, "{n} commands");
}

/// R-CLI-6: the twelve default commands carry notes, errors and exit codes.
#[test]
fn r_cli_6_the_twelve_have_notes_errors_and_exit_codes() {
    let c = catalog();
    for name in [
        "run", "status", "sessions", "projects", "machines", "server", "setup", "login", "connect",
        "push", "doctor", "upgrade",
    ] {
        if !c["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|cmd| cmd["name"] == name)
        {
            continue;
        }
        let b = brief(name);
        assert!(
            !b["notes"].as_array().unwrap().is_empty()
                && !b["errors"].as_array().unwrap().is_empty()
                && b["exit"].as_object().unwrap().len() > 1,
            "{name}: {b}"
        );
    }
}

/// R-CLI-6: --agents runs nothing. An upload of a file that is not there
/// would fail; a setup would write to its home; neither does.
#[test]
fn r_cli_6_agents_runs_nothing() {
    let home =
        std::env::temp_dir().join(format!("gruntas-agents-run-nothing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    for args in [
        &["push", "/nonexistent/shot.png", "--agents"][..],
        &["setup", "--agents"][..],
        &["logout", "--agents"][..],
        &["upgrade", "--agents"][..],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_gruntas"))
            .args(args)
            .env_clear()
            .env("HOME", &home)
            .env("GRUNTAS_HOME", home.join(".gruntas"))
            .env("GRUNTAS_REGISTRY_URL", "http://127.0.0.1:9")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let b: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(b["command"], args[0]);
    }
    assert_eq!(
        std::fs::read_dir(&home).unwrap().count(),
        0,
        "nothing was written"
    );
    let _ = std::fs::remove_dir_all(&home);
}

/// R-CLI-9: ratatui is gone; the board is drawn with plain lines.
#[test]
fn r_cli_9_ratatui_is_gone() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for file in ["Cargo.lock", "crates/gruntas/Cargo.toml"] {
        assert!(
            !std::fs::read_to_string(root.join(file))
                .unwrap()
                .contains("ratatui"),
            "{file} names ratatui"
        );
    }
}

/// R-CLI-7: every example a command's help shows runs: its flags are the
/// command's or global ones, and the twelve show theirs.
#[test]
fn r_cli_7_every_example_names_real_flags_and_the_twelve_show_theirs() {
    let c = catalog();
    let global: Vec<String> = c["global_flags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap().to_string())
        .collect();
    for name in [
        "run", "status", "sessions", "projects", "machines", "server", "setup", "login", "connect",
        "push", "doctor", "upgrade",
    ] {
        let Some(cmd) = c["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|cmd| cmd["name"] == name)
        else {
            continue;
        };
        let page = run(&format!("help-{name}-examples"), &["help", name]);
        let examples: Vec<&str> = page
            .lines()
            .skip_while(|l| *l != "Examples")
            .skip(1)
            .take_while(|l| l.starts_with("  "))
            .map(str::trim)
            .collect();
        assert!(!examples.is_empty(), "{name} shows no examples:\n{page}");
        let flags = |cmd: &serde_json::Value| -> Vec<String> {
            let mut all: Vec<String> = cmd["flags"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|f| f["name"].as_str().unwrap().to_string())
                .collect();
            for sub in cmd["subcommands"].as_array().into_iter().flatten() {
                all.extend(
                    sub["flags"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|f| f["name"].as_str().unwrap().to_string()),
                );
            }
            all
        };
        let known = flags(cmd);
        for e in examples {
            for word in e.split_whitespace().filter(|w| w.starts_with("--")) {
                let flag = word.trim_start_matches('-').split('=').next().unwrap();
                assert!(
                    known.iter().chain(&global).any(|k| k == flag),
                    "{e}: --{flag} is no flag of gruntas {name}"
                );
            }
        }
    }
}

/// R-CLI-15, L15: where agents read about gruntas, the contract is said:
/// the terminal decides, --agents, needs_answer, fix_command.
#[test]
fn r_cli_15_the_agent_contract_is_documented_where_agents_read_it() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |p: &str| std::fs::read_to_string(root.join(p)).unwrap();
    let help = String::from_utf8(
        Command::new(env!("CARGO_BIN_EXE_gruntas"))
            .args(["help", "agents", "--format", "human"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    for (name, text) in [
        ("skills/gruntas/SKILL.md", read("skills/gruntas/SKILL.md")),
        ("README.md", read("README.md")),
        ("gruntas help agents", help),
    ] {
        for said in ["--agents", "needs_answer", "fix_command"] {
            assert!(text.contains(said), "{name} does not say {said}");
        }
        assert!(
            text.to_lowercase().contains("terminal"),
            "{name} does not say the terminal decides"
        );
    }
    let changelog = read("CHANGELOG.md");
    // The newest section that names the contract: Unreleased, or once it is
    // cut, the release it went out in, with later entries above it. It says
    // all of it in that one section.
    let section = changelog
        .split("\n## [")
        .skip(1)
        .find(|s| s.contains("--agents"))
        .unwrap_or_default();
    for said in [
        "fix` values changed",
        "--agents",
        "needs_answer",
        "gruntas help",
        "--watch",
        "Code:",
    ] {
        assert!(
            section.contains(said),
            "the changelog's section with the agent contract does not say {said}"
        );
    }
}
