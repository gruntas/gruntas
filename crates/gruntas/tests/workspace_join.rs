//! Joining a workspace's people list by an admin's code, end to end on two
//! people's scratch homes against the stand-in (the clusters spec, R-CLU-2,
//! R-CLU-3, R-CLU-5, CL02): Maya, who owns the workspace, runs `gruntas
//! workspace invite` and is shown a code; Dana runs `gruntas workspace join`
//! and pipes it in on stdin, never as an argument (R-ONB-34); `gruntas
//! workspace people` then reads the same list on both.
//! Each person's device list is made here with gruntas-client, as `gruntas
//! sync init` makes it, so this tests joining alone.

#![cfg(all(feature = "harness", unix))]

use gruntas_client::device_chain::{Chain, Kind, Subject};
use gruntas_client::e2e::{self, DeviceSigner};
use gruntas_client::keystore::Keystore;
use gruntas_client::user_key::UserKeys;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MAYA: &str = "krowk_sk_cl02maya#desk";
const DANA: &str = "krowk_sk_cl02dana#laptop";

fn root() -> PathBuf {
    let root = std::env::temp_dir().join(format!("gruntas-cl02-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for d in ["maya", "dana"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    root.canonicalize().unwrap()
}

fn gruntas(home: &Path, api: &str, token: &str, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
    c.args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("GRUNTAS_NO_UPDATE_CHECK", "1")
        .env("GRUNTAS_API_URL", api)
        .env("GRUNTAS_TOKEN", token)
        .env("GRUNTAS_DEVICE_NAME", home.file_name().unwrap())
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .env("GRUNTAS_TEST_NO_HOST_SECS", "3")
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

/// A machine set up as `sync init` sets one up: its keys, its device list
/// and the user key.
fn set_up(home: &Path, api: &str, token: &str) {
    let store = Keystore::new(&home.join(".gruntas"));
    let device = store.device_key().unwrap();
    let signing = store.signing_key().unwrap();
    let me = Subject {
        kind: Kind::Device,
        name: home.file_name().unwrap().to_string_lossy().into(),
        os: "Linux".into(),
        device: device.public(),
        signing: signing.public(),
    };
    let (_, batch) = Chain::start(
        me,
        &signing,
        None,
        jiff::Timestamp::now().as_second() as u64,
    )
    .unwrap();
    let post = gruntas_api::sync::ListPost {
        entries: batch
            .entries
            .iter()
            .map(|e| (e2e::hex(&e.bytes), e2e::hex(&e.signatures_bytes())))
            .collect(),
        links: vec![],
        wraps: batch
            .wraps
            .iter()
            .map(|(d, w)| (d.to_string(), e2e::hex(w)))
            .collect(),
        start_over: false,
    };
    let client = gruntas_api::Client::new(api, token)
        .signed_by(DeviceSigner::new(device.id(), store.signing_key().unwrap()).shared());
    client.init_device_list(&post).unwrap();
    store
        .save_user_keys(&UserKeys::new(batch.newest.clone(), []).unwrap())
        .unwrap();
    store.save_device_list(&batch.entries).unwrap();
}

/// `c` run with `code` as one line on its stdin.
fn piped(mut c: Command, code: &str) -> std::process::Output {
    let mut child = c.stdin(Stdio::piped()).spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{code}\n").as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn json(out: &std::process::Output) -> Value {
    assert!(
        out.status.success(),
        "stdout {}\nstderr {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn cl02_invite_join_and_people_from_the_command_line() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let root = root();
    let (maya, dana) = (root.join("maya"), root.join("dana"));
    set_up(&maya, &api, MAYA);
    set_up(&dana, &api, DANA);
    let email = gruntas_api::Client::new(&api, DANA)
        .verify_key()
        .unwrap()
        .email;

    // Before: Maya's people list is started on first open, with her alone.
    let before = json(
        &gruntas(&maya, &api, MAYA, &["workspace", "people", "--json"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        before["data"]["people"].as_array().unwrap().len(),
        1,
        "{before}"
    );
    // Dana, not a member, is refused a join: nobody invited her.
    let none = gruntas(&dana, &api, DANA, &["workspace", "join"])
        .output()
        .unwrap();
    assert!(!none.status.success());
    assert!(
        String::from_utf8_lossy(&none.stderr)
            .contains("no workspace you haven't joined has invited you"),
        "{}",
        String::from_utf8_lossy(&none.stderr)
    );
    // A code is never an argument (R-ONB-34).
    let argued = gruntas(&dana, &api, DANA, &["workspace", "join", "K7Q2-M9XD"])
        .output()
        .unwrap();
    assert!(!argued.status.success());
    assert!(
        String::from_utf8_lossy(&argued.stderr).contains("echo <code> | gruntas workspace join"),
        "{}",
        String::from_utf8_lossy(&argued.stderr)
    );

    let mut invite = gruntas(
        &maya,
        &api,
        MAYA,
        &["workspace", "invite", &email, "--json"],
    )
    .spawn()
    .unwrap();
    let mut err = BufReader::new(invite.stderr.take().unwrap());
    let mut line = String::new();
    err.read_line(&mut line).unwrap();
    assert!(
        line.starts_with("Tell ") && line.contains("(10 minutes). Admins of "),
        "{line}"
    );
    let code = line
        .split("code: ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned();

    let joined = piped(
        gruntas(
            &dana,
            &api,
            DANA,
            &["workspace", "join", "--format", "human"],
        ),
        &code,
    );
    let said = String::from_utf8_lossy(&joined.stdout).into_owned();
    assert!(
        joined.status.success(),
        "{said}\n{}",
        String::from_utf8_lossy(&joined.stderr)
    );
    assert!(
        said.starts_with("You're in ")
            && said
                .contains("See them: gruntas machines · Share yours: gruntas cluster join default"),
        "{said}"
    );
    let invited = invite.wait_with_output().unwrap();
    assert!(invited.status.success());
    let invited: Value = serde_json::from_slice(&invited.stdout).unwrap();

    // After: Maya reads Dana on the list, and Dana's machine pins the head
    // Maya's add made. (A stand-in key's workspace is its person's own, so
    // `people` on Dana's machine reads her workspace, not Maya's: that read
    // is the harness tests'.)
    let after = json(
        &gruntas(&maya, &api, MAYA, &["workspace", "people", "--json"])
            .output()
            .unwrap(),
    );
    let people = after["data"]["people"].as_array().unwrap();
    assert_eq!(people.len(), 2, "{after}");
    assert!(people.iter().all(|p| p["joined"] == true), "{after}");
    assert!(
        people
            .iter()
            .any(|p| p["owner"] == true && p["admin"] == true),
        "{after}"
    );
    let ws = after["data"]["workspace"].as_str().unwrap();
    let pins: Value =
        serde_json::from_slice(&std::fs::read(dana.join(".gruntas/people/pins.json")).unwrap())
            .unwrap();
    let maya_pins: Value =
        serde_json::from_slice(&std::fs::read(maya.join(".gruntas/people/pins.json")).unwrap())
            .unwrap();
    assert_eq!(
        pins["pins"][ws], maya_pins["pins"][ws],
        "both pin the same head"
    );
    assert_eq!(pins["pins"][ws]["seq"], 1);
    assert_eq!(invited["data"]["seq"], 1);
    // Joined: a second join finds nothing to join (the code was spent,
    // and her pin says she is in).
    let again = piped(gruntas(&dana, &api, DANA, &["workspace", "join"]), &code);
    assert!(!again.status.success());
    // The owner makes Dana an admin, and is never unmade herself.
    // By the names the signed list holds (the stand-in's: the email's
    // local part, capitalized).
    let named = |email: &str| {
        let l = email.split('@').next().unwrap();
        l[..1].to_uppercase() + &l[1..]
    };
    let made = json(
        &gruntas(
            &maya,
            &api,
            MAYA,
            &["workspace", "admin", &named(&email), "on", "--json"],
        )
        .output()
        .unwrap(),
    );
    assert_eq!(made["data"]["seq"], 2, "{made}");
    let me = gruntas_api::Client::new(&api, MAYA)
        .verify_key()
        .unwrap()
        .email;
    let last = gruntas(
        &maya,
        &api,
        MAYA,
        &["workspace", "admin", &named(&me), "off"],
    )
    .output()
    .unwrap();
    assert!(
        String::from_utf8_lossy(&last.stderr).contains("the owner is always an admin"),
        "{}",
        String::from_utf8_lossy(&last.stderr)
    );
    // The transcript a person reads, for `--nocapture`.
    let human = gruntas(
        &maya,
        &api,
        MAYA,
        &["workspace", "people", "--format", "human"],
    )
    .output()
    .unwrap();
    eprintln!(
        "$ gruntas workspace invite {email}\n{line}$ echo {code} | gruntas workspace join\n{said}$ gruntas workspace people\n{}",
        String::from_utf8_lossy(&human.stdout)
    );
    let _ = std::fs::remove_dir_all(&root);
}
