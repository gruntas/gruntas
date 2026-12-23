//! W1-10 (R-BRD-10, T1): on the seeded machine, with no account, `gruntas
//! status --all` and setup's end screen put exactly the two sessions that
//! need the person in the first group, show no quiet or ended session as
//! running, label the discovered rows, and ask the registry nothing.
#![cfg(all(feature = "harness", unix))]

#[path = "common/board_fixture.rs"]
mod board_fixture;

use serde_json::Value;

/// A stand-in registry that only counts the connections made to it.
fn counter() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", l.local_addr().unwrap());
    let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = seen.clone();
    std::thread::spawn(move || {
        for c in l.incoming() {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            drop(c);
        }
    });
    (url, seen)
}

fn gruntas(f: &board_fixture::Fixture, api: &str, args: &[&str]) -> std::process::Output {
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_gruntas"));
    c.args(args)
        .env_clear()
        .envs(f.env())
        .env("GRUNTAS_API_URL", api)
        .current_dir(&f.home)
        .stdin(std::process::Stdio::null());
    c.output().unwrap()
}

#[test]
fn w1_10_what_needs_you_on_a_seeded_machine_before_sign_in() {
    let root = std::path::PathBuf::from(format!("/tmp/gruntas-w110-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let f = board_fixture::build(&root);
    let _daemon = f.hold();
    let (api, seen) = counter();

    let out = gruntas(&f, &api, &["status", "--all", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let groups = v["data"]["board"]["groups"].as_array().unwrap();
    let ids = |g: &str| -> Vec<String> {
        groups.iter().find(|x| x["group"] == g).unwrap()["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["sessionId"].as_str().unwrap().to_string())
            .collect()
    };
    let count = |g: &str| {
        groups.iter().find(|x| x["group"] == g).unwrap()["count"]
            .as_u64()
            .unwrap()
    };
    // T1: the first group is exactly the two that need the person.
    let mut needs = ids("needs-you");
    needs.sort();
    assert_eq!(needs, board_fixture::NEEDS_YOU, "{v}");
    assert_eq!(groups[0]["group"], "needs-you");
    assert_eq!(
        (count("failed"), count("ready"), count("quiet")),
        (1, 1, 3),
        "{v}"
    );
    // Running: the six working, and the two discovered; nothing quiet or
    // ended among them.
    let running = ids("running");
    assert_eq!(running.len(), 8, "{v}");
    assert!(
        running
            .iter()
            .all(|id| id.starts_with("0b") || id.starts_with("0d")),
        "no quiet or ended session runs: {running:?}"
    );
    let rows: Vec<&Value> = groups
        .iter()
        .flat_map(|g| g["rows"].as_array().unwrap())
        .collect();
    for id in board_fixture::DISCOVERED {
        let r = rows
            .iter()
            .find(|r| r["sessionId"] == id)
            .unwrap_or_else(|| panic!("{id} discovered: {v}"));
        assert_eq!(
            (
                r["discovered"].as_bool(),
                r["steerable"].as_bool(),
                r["reason"].as_str()
            ),
            (
                Some(true),
                Some(false),
                Some("started before gruntas · restart it to steer")
            ),
            "{r}"
        );
    }
    assert_eq!(v["data"]["board"]["scope"]["thisMachineOnly"], true);

    // The printed board: its first group the two, by their questions.
    let out = gruntas(&f, &api, &["status", "--all", "--format", "human"]);
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].ends_with(" sessions · 1 machine"), "{text}");
    let first = lines
        .iter()
        .position(|l| *l == "Needs you 2")
        .unwrap_or_else(|| panic!("{text}"));
    assert!(
        lines[first + 1].contains("asks: run the migration")
            && lines[first + 2].contains("permission: Bash(cargo test"),
        "{text}"
    );
    let detail = String::from_utf8_lossy(
        &gruntas(
            &f,
            &api,
            &["status", "--all", "--detail", "--format", "human"],
        )
        .stdout,
    )
    .into_owned();
    assert!(
        detail.contains("started before gruntas · restart it to steer"),
        "{detail}"
    );

    // Setup's end screen, set up to work on this machine: the same first.
    std::fs::write(
        f.home.join(".gruntas/first-run.json"),
        r#"{"always_on_asked": true, "server_asked": true, "completed": true, "local": true}"#,
    )
    .unwrap();
    let out = gruntas(&f, &api, &[]);
    let screen = String::from_utf8_lossy(&out.stdout);
    assert!(screen.lines().count() <= 15, "{screen}");
    let first = screen
        .lines()
        .position(|l| l.contains("need you"))
        .unwrap_or_else(|| panic!("{screen}"));
    assert!(
        screen
            .lines()
            .nth(first + 2)
            .is_some_and(|l| l.contains("asks: run the migrati")),
        "{screen}"
    );
    assert!(
        screen
            .lines()
            .nth(first + 3)
            .is_some_and(|l| l.contains("permission: Bash(carg")),
        "{screen}"
    );

    // A connection not yet accepted is counted once it is: given time.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(
        seen.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "no request to the registry"
    );
    let _ = std::fs::remove_dir_all(&root);
}
