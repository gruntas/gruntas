//! Direction's terminal entrance as a person reads it (R-DIR-12, R-DIR-18,
//! D3, D11, D12, D19): `gruntas sessions new`, `stop`, `stop --all` and
//! `message`, and each D18 failure, run against U01's fake action (a debug
//! build's `GRUNTAS_TEST_DIRECTION=fake`), inside a repository and outside
//! one. Each screen is a golden in tests/fixtures/screens, which
//! `cli_screens` holds to the CLI language's lint, as this file does too;
//! `GRUNTAS_BLESS=1` rewrites them. Every one says its route line within 2
//! seconds.
#![cfg(all(feature = "harness", unix))]

#[path = "common/device_list.rs"]
mod device_list;

use gruntas::output::screen::{Kind, lint_kind};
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
        let root =
            std::env::temp_dir().join(format!("gruntas-direction-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cwd = if in_repo {
            root.join("src/shop")
        } else {
            root.join("home")
        };
        for d in [root.join("home"), root.join("run"), cwd.clone()] {
            std::fs::create_dir_all(d).unwrap();
        }
        if in_repo {
            let git = Command::new("git")
                .args(["init", "-q"])
                .current_dir(&cwd)
                .status()
                .unwrap();
            assert!(git.success());
        }
        World { root, cwd }
    }

    /// `gruntas <args>` with no terminal and no colour, answering the
    /// inputs with `answers` (`|`-separated) when given: the screen opened
    /// by the line typed, stdout then stderr, and how long it took.
    fn run(&self, args: &[&str], answers: Option<&str>) -> (String, Duration, bool) {
        self.run_with(args, answers, &[])
    }

    /// [`World::run`] with `env` set too: what the fake answers (its
    /// `GRUNTAS_TEST_DIRECTION_*` knobs).
    fn run_with(
        &self,
        args: &[&str],
        answers: Option<&str>,
        env: &[(&str, &str)],
    ) -> (String, Duration, bool) {
        // The binary's first run on a machine is checked by the OS before it
        // starts: timed once that is done, as a person runs it.
        static WARM: std::sync::Once = std::sync::Once::new();
        WARM.call_once(|| {
            let _ = Command::new(env!("CARGO_BIN_EXE_gruntas"))
                .arg("--version")
                .output();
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
            .env(
                "GRUNTAS_TEST_DIRECTION_LOG",
                self.root.join("requests.jsonl"),
            )
            .envs(env.iter().copied())
            .current_dir(&self.cwd)
            .stdin(Stdio::null());
        if let Some(a) = answers {
            c.env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
                .env("GRUNTAS_TEST_ANSWERS", a);
        }
        let at = Instant::now();
        let out = c.output().unwrap();
        let took = at.elapsed();
        let typed: Vec<String> = args
            .iter()
            .map(|a| {
                if a.contains(' ') || a.is_empty() {
                    format!("'{a}'")
                } else {
                    a.to_string()
                }
            })
            .collect();
        let mut text = format!("$ gruntas {}\n", typed.join(" "));
        text.push_str(&String::from_utf8_lossy(&out.stdout));
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        if !text.ends_with('\n') {
            text.push('\n');
        }
        (text, took, out.status.success())
    }
}

impl World {
    /// The requests the fake action was sent since the last call, in order.
    fn sent(&self) -> Vec<serde_json::Value> {
        let file = self.root.join("requests.jsonl");
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_file(&file);
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

/// The choice `request` answers the question of `kind` with.
fn answered<'a>(request: &'a serde_json::Value, kind: &str) -> Option<&'a str> {
    request["answers"]
        .as_array()?
        .iter()
        .find(|a| a["kind"] == kind)?["choice"]
        .as_str()
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Held to its golden and to the lint, its route line said within 2 s.
fn golden(name: &str, (text, took, _): &(String, Duration, bool)) {
    assert!(
        *took < Duration::from_secs(2),
        "D19: {name} took {took:?} to say where it went"
    );
    let broken = lint_kind(text, Kind::of_file(name));
    assert!(
        broken.is_empty(),
        "{name} breaks the CLI language:\n{}\n{text}",
        broken
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    );
    for never in [
        "0190f3c2", "/home/", "/tmp/", "claude:", "opus", "sonnet", "m-0001",
    ] {
        assert!(!text.contains(never), "D19: {name} says {never}:\n{text}");
    }
    let file = dir().join(format!("{name}.txt"));
    if std::env::var_os("GRUNTAS_BLESS").is_some() {
        std::fs::write(&file, text).unwrap();
    }
    let want = std::fs::read_to_string(&file).unwrap_or_else(|_| {
        panic!(
            "no golden screen {}: run with GRUNTAS_BLESS=1",
            file.display()
        )
    });
    assert_eq!(
        *text, want,
        "the {name} screen changed (GRUNTAS_BLESS=1 rewrites it)"
    );
}

/// R-DIR-12, D19: a start inside a repository and outside one says the
/// title, the project and, in the after-line, the machine, and how to
/// follow it; a Go ahead start says how to stop it too.
#[test]
fn r_dir_12_new_inside_and_outside_a_repo() {
    for (name, in_repo) in [
        ("sessions-new-started", false),
        ("sessions-new-started-in-repo", true),
    ] {
        let w = World::new(name, in_repo);
        let r = w.run(&["sessions", "new", "fix the login test"], None);
        assert!(r.2, "{}", r.0);
        assert!(
            r.0.lines().nth(1).unwrap().contains("on studio"),
            "the after-line names the machine: {}",
            r.0
        );
        assert!(
            r.0.contains("gruntas sessions stop"),
            "Go ahead says how to stop it: {}",
            r.0
        );
        golden(name, &r);
    }
    let w = World::new("new-more", false);
    for (name, args) in [
        (
            "sessions-new-queued",
            &["sessions", "new", "bump serde queued"][..],
        ),
        (
            "sessions-new-cloning",
            &["sessions", "new", "bump serde cloning"],
        ),
        (
            "sessions-new-wait",
            &["sessions", "new", "fix the login test", "--wait"],
        ),
        (
            "sessions-new-project",
            &["sessions", "new", "fix it asked", "--project", "gruntas"],
        ),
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
    let yes = w.run(
        &["sessions", "new", "fix the login test confirm", "--yes"],
        None,
    );
    assert!(
        yes.2 && !yes.0.contains("Stop it with"),
        "asked first, so no Go ahead line: {}",
        yes.0
    );
    golden("sessions-new-asked-first-yes", &yes);
    let blocked = w.run(&["sessions", "new", "fix login confirm"], None);
    assert!(!blocked.2 && blocked.0.contains("--yes"), "{}", blocked.0);
    golden("error-sessions-new-needs-yes", &blocked);
    w.sent();
    let elsewhere = w.run(
        &["sessions", "new", "fix the login test confirm"],
        Some("n|2"),
    );
    assert!(elsewhere.2, "{}", elsewhere.0);
    golden("sessions-new-where-instead", &elsewhere);
    // n asked where instead: the action's next question was Where?, and
    // the start went where it was answered.
    let sent = w.sent();
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert_eq!(
        (
            answered(&sent[1], "confirmStart"),
            answered(&sent[1], "project")
        ),
        (Some("elsewhere"), None)
    );
    assert!(
        answered(&sent[2], "project").is_some(),
        "Where instead? was asked and answered: {sent:?}"
    );
    let fifth = w.run(
        &["sessions", "new", "fix the login test fifth", "--yes"],
        None,
    );
    assert!(fifth.2, "{}", fifth.0);
    w.sent();
    // From the fifth start, the pick-one: its second, Yes, and stop asking.
    let always = w.run(&["sessions", "new", "fix the login test fifth"], Some("2"));
    assert!(always.2, "{}", always.0);
    golden("sessions-new-fifth-always", &always);
    let sent = w.sent();
    assert_eq!(
        sent.last().and_then(|r| answered(r, "confirmStart")),
        Some("always"),
        "{sent:?}"
    );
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
    assert!(
        r.2 && r.0.contains("Gruntas asks before each start from now on"),
        "{}",
        r.0
    );
    golden("sessions-stop-after-go-ahead", &r);
    let again = w.run(&["sessions", "stop"], Some("y"));
    assert!(!again.0.contains("from now on"), "asked once: {}", again.0);
    let asked_first = World::new("sixty-asked", false);
    assert!(
        asked_first
            .run(
                &["sessions", "new", "fix the login test confirm", "--yes"],
                None
            )
            .2
    );
    assert!(
        !asked_first
            .run(&["sessions", "stop"], Some("y"))
            .0
            .contains("from now on"),
        "an Ask-first start is not Go ahead's"
    );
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
            (
                "sessions-stop",
                &["sessions", "stop", "the", "login", "one"][..],
            ),
            ("sessions-stop-focus", &["sessions", "stop"]),
            (
                "sessions-stop-picked",
                &["sessions", "stop", "checkout", "pick", "--session", "shop"],
            ),
            ("sessions-stop-all", &["sessions", "stop", "--all", "--yes"]),
            (
                "sessions-message",
                &["sessions", "message", "login", "use the fake clock"],
            ),
        ] {
            let r = w.run(args, None);
            assert!(r.2, "{name}: {}", r.0);
            golden(&format!("{name}{suffix}"), &r);
        }
        let all = w.run(&["sessions", "stop", "--all"], None);
        assert!(
            !all.2 && all.0.contains("Stop 1 session gruntas started?") && all.0.contains("--yes"),
            "{}",
            all.0
        );
        golden(&format!("error-sessions-stop-all-needs-yes{suffix}"), &all);
    }
    let w = World::new("stop-errors", false);
    for (name, args) in [
        (
            "error-sessions-stop-which",
            &["sessions", "stop", "checkout", "pick"][..],
        ),
        (
            "error-sessions-message-usage",
            &["sessions", "message", "checkout"],
        ),
    ] {
        let r = w.run(args, None);
        assert!(!r.2, "{}", r.0);
        golden(name, &r);
    }
    let all = w.run(&["sessions", "stop", "--all", "--yes"], None);
    assert!(all.0.contains("+ 2 of yours left running"), "{}", all.0);
}

/// U03: stop --all says the sessions gruntas started that it did not stop
/// (steer kept them, or their stop failed) and the machines it could not
/// reach, by name; with none stopped it does not say none is running.
#[test]
fn u03_stop_all_says_what_it_did_not_stop_and_where_it_could_not_ask() {
    let w = World::new("stop-all-short", false);
    let kept = w.run_with(
        &["sessions", "stop", "--all", "--yes"],
        None,
        &[("GRUNTAS_TEST_DIRECTION_STOP_ALL", "kept")],
    );
    assert!(
        kept.2
            && kept.0.contains("Stopped no session gruntas started")
            && kept.0.contains("still runs")
            && !kept.0.contains("is running\n"),
        "{}",
        kept.0
    );
    golden("sessions-stop-all-kept", &kept);
    let unreached = w.run_with(
        &["sessions", "stop", "--all", "--yes"],
        None,
        &[("GRUNTAS_TEST_DIRECTION_STOP_ALL", "unreached")],
    );
    assert!(
        unreached.2 && unreached.0.contains("Could not reach studio, laptop"),
        "{}",
        unreached.0
    );
    golden("sessions-stop-all-unreached", &unreached);
    // None stopped, six machines not asked: not "none is running", and the
    // names that fit in 72 columns, then the rest counted.
    let only = w.run_with(
        &["sessions", "stop", "--all", "--yes"],
        None,
        &[("GRUNTAS_TEST_DIRECTION_STOP_ALL", "unreached-only")],
    );
    assert!(
        only.2
            && only.0.contains("Stopped no session gruntas started")
            && only.0.contains(" and 4 more\n")
            && !only.0.contains("is running\n"),
        "{}",
        only.0
    );
    golden("sessions-stop-all-unreached-only", &only);
}

/// R-DIR-18, D18: each failure is one short line and its one fix, the
/// command alone on its own line.
#[test]
fn r_dir_18_each_failure_is_one_line_and_its_command() {
    let w = World::new("failures", false);
    for code in [
        "no_clone",
        "untrusted",
        "not_signed_in",
        "not_opted_in",
        "at_cap",
        "assistant_asleep",
        "crashed",
        "out_of_usage",
    ] {
        let r = w.run(
            &["sessions", "new", &format!("fix the login test {code}")],
            None,
        );
        assert!(!r.2, "{}", r.0);
        assert_eq!(r.0.matches('→').count(), 1, "{}", r.0);
        assert_eq!(
            r.0.lines()
                .filter(|l| l.starts_with("    gruntas "))
                .count(),
            1,
            "the command alone on its line: {}",
            r.0
        );
        golden(
            &format!("error-sessions-new-{}", code.replace('_', "-")),
            &r,
        );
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

/// R-DIR-19: a store holding 24 list records this machine cannot open
/// says so in one line on `gruntas status`, run in a repository of a
/// project, which reads the lists more than once.
#[test]
fn r_dir_19_status_says_24_refused_list_records_in_one_line() {
    use gruntas_api::state::{Hint, Kind, Put};
    use gruntas_client::e2e::AccountKey;
    use gruntas_client::keystore::Keystore;
    const TOKEN: &str = "krowk_sk_direction_refused_00000000000";
    let root = PathBuf::from("/tmp").join(format!("gruntas-dir19-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("run")).unwrap();
    let registry = gruntas_devregistry::start(
        std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let api_url = format!("{}/v1", registry.url());
    let home = root.join("laptop");
    std::fs::create_dir_all(&home).unwrap();
    let ks = Keystore::new(&home.join(".gruntas"));
    ks.recover(AccountKey::generate()).unwrap();
    let mut people = device_list::People::default();
    people.enlist(&ks, "laptop");
    people.publish(&api_url, TOKEN);
    // 24 list records sealed by nobody: none opens here.
    let api = people.client(&api_url, TOKEN, 0);
    for i in 1..=24_u32 {
        let id = format!("{i:064x}");
        api.put_state_record(&Put {
            id: &id,
            kind: Kind::List,
            version: 1,
            replaces: 0,
            hint: Hint::None,
            sealed: b"not sealed by anyone",
        })
        .unwrap();
    }
    let repo = home.join("src/shop");
    std::fs::create_dir_all(&repo).unwrap();
    for args in [
        &["init", "-q"][..],
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/someone/shop.git",
        ],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
    }
    let out = Command::new(env!("CARGO_BIN_EXE_gruntas"))
        .args(["status", "--format", "human"])
        .env_clear()
        .env("GRUNTAS_TEST_POWER", "ac")
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("GRUNTAS_NO_UPDATE_CHECK", "1")
        .env("GRUNTAS_API_URL", &api_url)
        .env("GRUNTAS_TOKEN", device_list::key(TOKEN, "laptop"))
        .env("NO_COLOR", "1")
        .current_dir(&repo)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    let said: Vec<&str> = err.lines().filter(|l| l.contains("list record")).collect();
    assert_eq!(
        said,
        [
            "gruntas: 24 list records in the store don't open (the first: the list record is 20 bytes, not padded to its size)"
        ],
        "stdout: {}\nstderr: {err}",
        String::from_utf8_lossy(&out.stdout)
    );
    let _ = std::fs::remove_dir_all(&root);
}
