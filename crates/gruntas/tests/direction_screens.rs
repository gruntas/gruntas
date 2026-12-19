//! Direction's terminal entrance as a person reads it (R-DIR-12, R-DIR-18,
//! D3, D11, D12, D19): `gruntas sessions new`, `stop`, `stop --all` and
//! `message`, and each D18 failure, run against U01's fake action (a debug
//! build's `GRUNTAS_TEST_DIRECTION=fake`), inside a repository and outside
//! one. Each screen is a golden in tests/fixtures/screens, which
//! `cli_screens` holds to the CLI language's lint, as this file does too;
//! `GRUNTAS_BLESS=1` rewrites them. Every one says its route line within 2
//! seconds.
#![cfg(all(feature = "harness", unix))]

use gruntas::output::screen::{lint_kind, Kind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/screens")
}

/// A home, a runtime directory, and a folder to run in: a repository or not.
struct World {
    root: PathBuf,
    cwd: PathBuf,
}

impl World {
    fn new(name: &str, in_repo: bool) -> World {
        let root = std::env::temp_dir().join(format!("gruntas-direction-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cwd = if in_repo { root.join("src/shop") } else { root.join("home") };
        for d in [root.join("home"), root.join("run"), cwd.clone()] {
            std::fs::create_dir_all(d).unwrap();
        }
        if in_repo {
            let git = Command::new("git").args(["init", "-q"]).current_dir(&cwd).status().unwrap();
            assert!(git.success());
        }
        World { root, cwd }
    }

    /// `gruntas <args>` with no terminal and no colour, answering the
    /// inputs with `answers` (`|`-separated) when given: the screen opened
    /// by the line typed, stdout then stderr, and how long it took.
    fn run(&self, args: &[&str], answers: Option<&str>) -> (String, Duration, bool) {
        // The binary's first run on a machine is checked by the OS before it
        // starts: timed once that is done, as a person runs it.
        static WARM: std::sync::Once = std::sync::Once::new();
        WARM.call_once(|| {
            let _ = Command::new(env!("CARGO_BIN_EXE_gruntas")).arg("--version").output();
        });
        let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
        c.args(["--format", "human"])
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.root.join("home"))
            .env("GRUNTAS_HOME", self.root.join("home/.gruntas"))
            .env("XDG_RUNTIME_DIR", self.root.join("run"))
            .env("NO_COLOR", "1")
            .env("GRUNTAS_REGISTRY_URL", "http://127.0.0.1:9")
            .env("GRUNTAS_TEST_DIRECTION", "fake")
            .current_dir(&self.cwd)
            .stdin(Stdio::null());
        if let Some(a) = answers {
            c.env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1").env("GRUNTAS_TEST_ANSWERS", a);
        }
        let at = Instant::now();
        let out = c.output().unwrap();
        let took = at.elapsed();
        let typed: Vec<String> = args.iter().map(|a| if a.contains(' ') || a.is_empty() { format!("'{a}'") } else { a.to_string() }).collect();
        let mut text = format!("$ gruntas {}\n", typed.join(" "));
        text.push_str(&String::from_utf8_lossy(&out.stdout));
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        if !text.ends_with('\n') {
            text.push('\n');
        }
        (text, took, out.status.success())
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Held to its golden and to the lint, its route line said within 2 s.
fn golden(name: &str, (text, took, _): &(String, Duration, bool)) {
    assert!(*took < Duration::from_secs(2), "D19: {name} took {took:?} to say where it went");
    let broken = lint_kind(text, Kind::of_file(name));
    assert!(broken.is_empty(), "{name} breaks the CLI language:\n{}\n{text}", broken.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"));
    for never in ["0190f3c2", "/home/", "/tmp/", "claude:", "opus", "sonnet", "m-0001"] {
        assert!(!text.contains(never), "D19: {name} says {never}:\n{text}");
    }
    let file = dir().join(format!("{name}.txt"));
    if std::env::var_os("GRUNTAS_BLESS").is_some() {
        std::fs::write(&file, text).unwrap();
    }
    let want = std::fs::read_to_string(&file).unwrap_or_else(|_| panic!("no golden screen {}: run with GRUNTAS_BLESS=1", file.display()));
    assert_eq!(*text, want, "the {name} screen changed (GRUNTAS_BLESS=1 rewrites it)");
}

/// R-DIR-12, D19: a start inside a repository and outside one says the
/// title, the project and, in the after-line, the machine, and how to
/// follow it; a Go ahead start says how to stop it too.
#[test]
fn r_dir_12_new_inside_and_outside_a_repo() {
    for (name, in_repo) in [("sessions-new-started", false), ("sessions-new-started-in-repo", true)] {
        let w = World::new(name, in_repo);
        let r = w.run(&["sessions", "new", "fix the login test"], None);
        assert!(r.2, "{}", r.0);
        assert!(r.0.lines().nth(1).unwrap().contains("on studio"), "the after-line names the machine: {}", r.0);
        assert!(r.0.contains("gruntas sessions stop"), "Go ahead says how to stop it: {}", r.0);
        golden(name, &r);
    }
    let w = World::new("new-more", false);
    for (name, args) in [
        ("sessions-new-queued", &["sessions", "new", "bump serde queued"][..]),
        ("sessions-new-cloning", &["sessions", "new", "bump serde cloning"]),
        ("sessions-new-wait", &["sessions", "new", "fix the login test", "--wait"]),
        ("sessions-new-project", &["sessions", "new", "fix it asked", "--project", "gruntas"]),
    ] {
        let r = w.run(args, None);
        assert!(r.2, "{}", r.0);
        golden(name, &r);
    }
}

/// D3: Ask first. --yes starts it; with no terminal and no flag the
/// question fails needs_answer naming --yes, so it never blocks an agent;
/// n asks Where instead? and a pick starts it there.
#[test]
fn d3_ask_first() {
    let w = World::new("ask-first", true);
    let yes = w.run(&["sessions", "new", "fix the login test confirm", "--yes"], None);
    assert!(yes.2 && !yes.0.contains("Stop it with"), "asked first, so no Go ahead line: {}", yes.0);
    golden("sessions-new-asked-first-yes", &yes);
    let blocked = w.run(&["sessions", "new", "fix login confirm"], None);
    assert!(!blocked.2 && blocked.0.contains("--yes"), "{}", blocked.0);
    golden("error-sessions-new-needs-yes", &blocked);
    let elsewhere = w.run(&["sessions", "new", "fix the login test confirm"], Some("n|2"));
    assert!(elsewhere.2, "{}", elsewhere.0);
    golden("sessions-new-where-instead", &elsewhere);
    let fifth = w.run(&["sessions", "new", "fix the login test fifth", "--yes"], None);
    assert!(fifth.2, "{}", fifth.0);
    let where_ = w.run(&["sessions", "new", "fix it asked"], None);
    assert!(!where_.2 && where_.0.contains("--project"), "{}", where_.0);
    golden("error-sessions-new-where", &where_);
}

/// D3: a stop within 60 seconds of a Go ahead start asks `Ask before
/// starting from now on? [y/N]`; a yes says so. A stop with no Go ahead
/// start before it does not ask.
#[test]
fn d3_a_stop_within_60_seconds_of_a_go_ahead_start_asks() {
    let w = World::new("sixty", false);
    assert!(w.run(&["sessions", "new", "fix the login test"], None).2);
    let r = w.run(&["sessions", "stop"], Some("y"));
    assert!(r.2 && r.0.contains("Gruntas asks before each start from now on"), "{}", r.0);
    golden("sessions-stop-after-go-ahead", &r);
    let again = w.run(&["sessions", "stop"], Some("y"));
    assert!(!again.0.contains("from now on"), "asked once: {}", again.0);
    let asked_first = World::new("sixty-asked", false);
    assert!(asked_first.run(&["sessions", "new", "fix the login test confirm", "--yes"], None).2);
    assert!(!asked_first.run(&["sessions", "stop"], Some("y")).0.contains("from now on"), "an Ask-first start is not Go ahead's");
}

/// D11, D12: stop by words, stop the focus with no words (its title
/// said), a pick-one answered by --session, stop --all's one yes/no naming
/// the count and `+ N of yours left running`, and message by words.
#[test]
fn d11_stop_and_message_by_words() {
    for in_repo in [false, true] {
        let w = World::new(&format!("stop-{in_repo}"), in_repo);
        let suffix = if in_repo { "-in-repo" } else { "" };
        for (name, args) in [
            ("sessions-stop", &["sessions", "stop", "the", "login", "one"][..]),
            ("sessions-stop-focus", &["sessions", "stop"]),
            ("sessions-stop-picked", &["sessions", "stop", "checkout", "pick", "--session", "shop"]),
            ("sessions-stop-all", &["sessions", "stop", "--all", "--yes"]),
            ("sessions-message", &["sessions", "message", "login", "use the fake clock"]),
        ] {
            let r = w.run(args, None);
            assert!(r.2, "{name}: {}", r.0);
            golden(&format!("{name}{suffix}"), &r);
        }
        let all = w.run(&["sessions", "stop", "--all"], None);
        assert!(!all.2 && all.0.contains("Stop 1 session gruntas started?") && all.0.contains("--yes"), "{}", all.0);
        golden(&format!("error-sessions-stop-all-needs-yes{suffix}"), &all);
    }
    let w = World::new("stop-errors", false);
    for (name, args) in [("error-sessions-stop-which", &["sessions", "stop", "checkout", "pick"][..]), ("error-sessions-message-usage", &["sessions", "message", "checkout"])] {
        let r = w.run(args, None);
        assert!(!r.2, "{}", r.0);
        golden(name, &r);
    }
    let all = w.run(&["sessions", "stop", "--all", "--yes"], None);
    assert!(all.0.contains("+ 2 of yours left running"), "{}", all.0);
}

/// R-DIR-18, D18: each failure is one short line and its one fix, the
/// command alone on its own line.
#[test]
fn r_dir_18_each_failure_is_one_line_and_its_command() {
    let w = World::new("failures", false);
    for code in ["no_clone", "untrusted", "not_signed_in", "not_opted_in", "at_cap", "assistant_asleep", "crashed", "out_of_usage"] {
        let r = w.run(&["sessions", "new", &format!("fix the login test {code}")], None);
        assert!(!r.2, "{}", r.0);
        assert_eq!(r.0.matches('→').count(), 1, "{}", r.0);
        assert_eq!(r.0.lines().filter(|l| l.starts_with("    gruntas ")).count(), 1, "the command alone on its line: {}", r.0);
        golden(&format!("error-sessions-new-{}", code.replace('_', "-")), &r);
    }
}

/// D7, D11: attach and take name a session by words, and a pick-one is
/// answered by --session; with none fitting they say so in one line.
#[test]
fn d11_attach_and_take_take_words() {
    let w = World::new("attach", false);
    let none = w.run(&["sessions", "attach", "nothing"], None);
    assert!(!none.2, "{}", none.0);
    golden("error-sessions-attach-nothing", &none);
    let which = w.run(&["sessions", "take", "checkout", "pick"], None);
    assert!(!which.2 && which.0.contains("--session"), "{}", which.0);
}
