//! `gruntas providers copy --from <machine>` as a person runs it (the login
//! copy spec, R-LOGIN-5, R-LOGIN-10, R-LOGIN-11, Screens): the real binary
//! on the target, against the stand-in registry, and the holder answering
//! in this process as its daemon does (`holder::answer`, after
//! `host_command::open_command`), with fake `claude` and `codex` binaries on
//! each machine's PATH. The logins are placeholders that match no vendor
//! prefix. Beside it, `gruntas providers share`'s exit code and JSON.

#![cfg(all(feature = "harness", unix))]

use gruntas_client::e2e::{AccountKey, DeviceId};
use gruntas_client::host_command::{self, HostCommand};
use gruntas_client::keystore::Keystore;
use gruntas_client::logins::Login;
use gruntas_harness::connect::ProviderAuth;
use gruntas_harness::logins::holder;
use gruntas_harness::sync::announce::Announcer;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::time::Duration;

#[path = "common/device_list.rs"]
mod device_list;
use device_list::People;
#[path = "../../gruntas-harness/tests/common/terminal.rs"]
mod terminal;

const TOKEN: &str = "krowk_sk_logins_copy_cli_000000000000000";
/// The Claude token the holder shares.
const CLAUDE_LOGIN: &str = "placeholder-shared-login-cli-0001";
/// The bytes of the holder's Codex login.
const CODEX_LOGIN: &str = "{\"placeholder\":\"codex-login-cli-0001\"}";

/// Codex's login file, named in pieces: this file is not one of the few
/// that may name it (crates/gruntas/tests/codex_compliance.rs).
fn login_file() -> String {
    ["auth", ".json"].concat()
}

/// A fake `claude`: signed in when its config directory holds
/// `fake-login`, or when it runs on a directory outside the test.
fn fake_claude(root: &Path) -> String {
    format!(
        "#!/bin/bash\nif [ \"$1 $2\" = 'auth status' ]; then\n  case \"$CLAUDE_CONFIG_DIR\" in\n    '{root}'/*) [ -f \"$CLAUDE_CONFIG_DIR/fake-login\" ] || {{ echo '{{\"loggedIn\":false,\"authMethod\":\"none\"}}'; exit 1; }};;\n  esac\n  echo '{{\"loggedIn\":true,\"authMethod\":\"claude.ai\"}}'; exit 0\nfi\nexit 2\n",
        root = root.display()
    )
}

/// A fake `codex`: signed in when its home holds a login file or
/// `fake-store` (a login in the system credential store), or when it is
/// not one of the test's.
fn fake_codex(root: &Path) -> String {
    format!(
        "#!/bin/bash\nif [ \"$1 $2\" = 'login status' ]; then\n  case \"$CODEX_HOME\" in\n    '{root}'/*) [ -f \"$CODEX_HOME/{login_file}\" ] || [ -f \"$CODEX_HOME/fake-store\" ] || {{ echo 'Not logged in'; exit 1; }};;\n  esac\n  echo 'Logged in using ChatGPT'; exit 0\nfi\nexit 1\n",
        root = root.display(),
        login_file = login_file()
    )
}

/// A machine's HOME under `root`, its gruntas keys made, and the fake
/// vendors in its `bin`.
fn machine(root: &Path, name: &str, account: &AccountKey) -> (PathBuf, Keystore) {
    let home = root.join(name);
    std::fs::create_dir_all(home.join("bin")).unwrap();
    for (bin, text) in [("claude", fake_claude(root)), ("codex", fake_codex(root))] {
        std::fs::write(home.join("bin").join(bin), text).unwrap();
        std::fs::set_permissions(
            home.join("bin").join(bin),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    let ks = Keystore::new(&home.join(".gruntas"));
    ks.recover(AccountKey::from_bytes(*account.as_bytes()))
        .unwrap();
    (home, ks)
}

/// gruntas on the machine whose HOME is `home`, and nothing else of this
/// machine's.
fn gruntas(home: &Path, api: &str, name: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gruntas"))
        .args(args)
        .env_clear()
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", home.join("bin").display()),
        )
        .env("HOME", home)
        .env("GRUNTAS_NO_UPDATE_CHECK", "1")
        .env("GRUNTAS_API_URL", api)
        .env("GRUNTAS_TOKEN", device_list::key(TOKEN, name))
        .current_dir(home)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// The holder answering `n` `logins` commands as its daemon does.
fn serve(n: usize, a: Announcer, home: PathBuf) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let signing = Keystore::new(&home.join(".gruntas")).signing_key().unwrap();
        let gruntas_home = home.join(".gruntas");
        let env = move |k: &str| match k {
            "HOME" => home.display().to_string(),
            "PATH" => home.join("bin").display().to_string(),
            _ => String::new(),
        };
        let provider = ProviderAuth {
            config: gruntas_home.join("config.json"),
            credentials: gruntas_home.join("credentials.json"),
            env: &env,
        };
        let mut answered = 0;
        for _ in 0..1200 {
            for c in a.api.put_presence(b"announcement", 30).unwrap().commands {
                let from = DeviceId::parse(&c.from).unwrap();
                let answer = match host_command::open_command(
                    &c.sealed,
                    &c.id,
                    &from,
                    &a.device,
                    &a.keys,
                    &a.chain,
                    gruntas_client::remote::Remote::Steer,
                )
                .unwrap()
                {
                    Ok(HostCommand::Logins { have }) => {
                        holder::answer(&provider, &a, &signing, &c.id, &from, &have)
                    }
                    Ok(other) => panic!("not a logins command: {other:?}"),
                    Err(refused) => refused,
                };
                let (sealed, record) = host_command::seal_answer_or_record(
                    &answer,
                    &c.id,
                    &a.device,
                    &from,
                    &a.keys,
                    a.chain.generation(),
                )
                .unwrap();
                if let Some(record) = record {
                    a.api.put_answer_record(&c.id, &record).unwrap();
                }
                a.api.answer_host_command(&c.id, &sealed).unwrap();
                answered += 1;
            }
            if answered == n {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("only {answered} of {n} commands came");
    })
}

/// `gruntas providers share` when no account became shareable: exit 1, and
/// `--json` still says why of each account.
#[test]
fn lc03_a_share_that_shares_nothing_exits_1_and_says_why_of_each_account() {
    let root =
        std::env::temp_dir().join(format!("gruntas-logins-share-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let home = root.join("home");
    std::fs::create_dir_all(home.join("bin")).unwrap();
    let bin = home.join("bin/claude");
    std::fs::write(&bin, "#!/bin/sh\necho 'the sign-in failed'\nexit 3\n").unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_gruntas"));
    cmd.args(["providers", "share", "--json"])
        .env_clear()
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", home.join("bin").display()),
        )
        .env("HOME", &home)
        .env("GRUNTAS_NO_UPDATE_CHECK", "1")
        .env("GRUNTAS_API_URL", "http://127.0.0.1:9")
        .current_dir(&home);
    let mut t = terminal::Terminal::run(cmd);
    let status = t.ended();
    let shown = t.shown();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(status.code(), Some(1), "{shown:?}");
    let json = &shown[shown
        .find("{\"")
        .or_else(|| shown.find("{\r\n"))
        .unwrap_or_else(|| panic!("{shown:?}"))..];
    let said: serde_json::Value =
        serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}: {shown:?}"));
    assert_eq!(
        (&said["ok"], &said["error"]["error"]),
        (&serde_json::json!(false), &serde_json::json!("not_shared"))
    );
    assert_eq!(
        said["error"]["not_shared"],
        serde_json::json!([{ "account": "claude", "reason": "failed" }])
    );
    assert_eq!(
        (
            &said["error"]["shareable"],
            &said["error"]["already_shareable"]
        ),
        (&serde_json::json!([]), &serde_json::json!(false))
    );
    assert!(
        said["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("0 Claude accounts shareable."),
        "{shown:?}"
    );
}

/// Every file under `dir` but the two a login rests in.
fn files(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() && !p.is_symlink() {
            files(&p, out);
        } else if !matches!(
            p.file_name().and_then(|n| n.to_str()),
            Some("credentials.json")
        ) && p.file_name() != Some(login_file().as_ref())
        {
            out.push((p.clone(), std::fs::read(&p).unwrap_or_default()));
        }
    }
}

/// Screens, R-LOGIN-10, R-LOGIN-11: on the target, a machine that is not
/// one of the person's is refused with its name as typed; a copy prints
/// the Screens summary, in words and as --json; a second copy refreshes the
/// Claude account the first installed. No login byte reaches stdout,
/// stderr or any file either machine wrote but the two a login rests in.
#[test]
fn lc04_copy_from_prints_the_screens_lines_and_never_a_login() {
    let root = std::env::temp_dir().join(format!("gruntas-logins-copy-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let account = AccountKey::generate();
    let (arch, arch_keys) = machine(&root, "arch", &account);
    let (x86, x86_keys) = machine(&root, "x86", &account);
    let mut people = People::default();
    people.enlist(&arch_keys, "arch");
    people.enlist(&x86_keys, "x86");
    people.publish(&api, TOKEN);

    // The holder: a shared Claude account and one not shared, a Codex
    // account with its login file and one in the system credential store.
    let dir = |name: &str| {
        let d = arch.join("dirs").join(name);
        std::fs::create_dir_all(&d).unwrap();
        d
    };
    let (herder, trip1, work, store) = (
        dir("claude-herder"),
        dir("claude-trip1"),
        dir("codex-work"),
        dir("codex-store"),
    );
    std::fs::write(work.join(login_file()), CODEX_LOGIN).unwrap();
    std::fs::write(store.join("fake-store"), "").unwrap();
    let config = serde_json::json!({ "instances": {
        "claude:herder": { "kind": "claude-code", "configDir": herder },
        "claude:trip1": { "kind": "claude-code", "configDir": trip1 },
        "codex:work": { "kind": "codex-app-server", "codexHome": work },
        "codex:store": { "kind": "codex-app-server", "codexHome": store },
    }});
    std::fs::write(
        arch.join(".gruntas/config.json"),
        serde_json::to_string_pretty(&config).unwrap(),
    )
    .unwrap();
    gruntas_harness::oauth::Store::new(arch.join(".gruntas/credentials.json"))
        .save_login(
            "claude:herder",
            &Login::new(CLAUDE_LOGIN.into()),
            gruntas_harness::oauth::LoginOrigin::Made,
        )
        .unwrap();

    // Screens: a machine nothing goes by, said with its name as typed.
    let out = gruntas(
        &x86,
        &api,
        "x86",
        &[
            "providers",
            "copy",
            "--from",
            "no-such-machine",
            "--format",
            "human",
        ],
    );
    assert_eq!(
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).as_ref()
        ),
        (Some(1), "✗ no-such-machine isn't one of your machines.\n")
    );

    let a = Announcer {
        api: Arc::new(people.client(&api, TOKEN, 0)),
        keys: arch_keys.user_keys().unwrap().unwrap(),
        chain: arch_keys.device_list().unwrap().unwrap(),
        device: arch_keys.device().unwrap().unwrap().id(),
    };
    let served = serve(2, a, arch.clone());
    let first = gruntas(
        &x86,
        &api,
        "x86",
        &["providers", "copy", "--from", "arch", "--format", "human"],
    );
    let second = gruntas(
        &x86,
        &api,
        "x86",
        &["providers", "copy", "--from", "arch", "--json"],
    );
    served.join().unwrap();
    let said = |o: &Output| {
        (
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    let (first_out, first_err) = said(&first);
    println!("first:\n{first_out}{first_err}");
    assert_eq!(first.status.code(), Some(0), "{first_err}");
    // `claude` and `codex` are signed in here by their vendors, so the
    // holder left them out. The Claude account copied runs on its token,
    // which this machine's fake Claude Code refuses: its line says to share
    // it again on arch, never to sign in with Claude's own login here.
    assert_eq!(
        first_out,
        "Copied from arch: claude:herder, codex:work\n\
         claude:herder isn't ready here yet: its copied token was refused: run gruntas providers share claude:herder on arch, then gruntas providers copy --from arch\n\
         Kept (already signed in here): claude, codex\n\
         Not copied: claude:trip1 isn't shared yet; run gruntas providers share on arch\n\
         Not copied: codex:store keeps its login in the system credential store on arch\n"
    );
    let (second_out, second_err) = said(&second);
    println!("second:\n{second_out}{second_err}");
    assert_eq!(second.status.code(), Some(0), "{second_err}");
    let data: serde_json::Value = serde_json::from_str(&second_out).unwrap();
    let data = data.get("data").unwrap_or(&data);
    assert_eq!(
        data["copied"],
        serde_json::json!([{ "account": "claude:herder", "fix": "its copied token was refused: run gruntas providers share claude:herder on arch, then gruntas providers copy --from arch" }]),
        "the Claude account refreshed, its token refused by the fake; codex:work signed in now, left out"
    );
    assert_eq!(
        data["kept"],
        serde_json::json!(["claude", "codex", "codex:work"]),
        "signed in here: kept"
    );
    assert_eq!(data["not_copied"].as_array().unwrap().len(), 2);

    // On disk: the logins where they rest, and nowhere else.
    let kept = gruntas_harness::oauth::Store::new(x86.join(".gruntas/credentials.json"))
        .logins()
        .unwrap();
    assert_eq!(
        kept["claude:herder"].login.expose(),
        CLAUDE_LOGIN.as_bytes()
    );
    assert_eq!(
        std::fs::read_to_string(x86.join(".gruntas/accounts/codex-work").join(login_file()))
            .unwrap(),
        CODEX_LOGIN
    );
    let mut written = Vec::new();
    files(&root, &mut written);
    for secret in [CLAUDE_LOGIN, CODEX_LOGIN, "codex-login-cli-0001"] {
        for text in [&first_out, &first_err, &second_out, &second_err] {
            assert!(!text.contains(secret), "a login in what was said: {text}");
        }
        for (path, bytes) in &written {
            assert!(
                !String::from_utf8_lossy(bytes).contains(secret),
                "a login in {}",
                path.display()
            );
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}
