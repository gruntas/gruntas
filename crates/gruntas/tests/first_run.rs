//! The first machine's setup from bare `gruntas` and `gruntas setup` (D4,
//! D5, D13, D14, R-EASE-1..6, R-ONB-20..22), the built binary on a
//! pseudo-terminal or on pipes against the in-process stand-in registry and
//! the fake `claude`: what is found first, the server question, a model
//! connected with `gruntas connect`'s pickers, then sign-in last — live at a
//! terminal, printed and returned from off one — and the recovery kit;
//! resumed by running setup again; an account that already has machines
//! joining them with a code; and the lines the overview adds (D9, D5).

#![cfg(all(feature = "harness", unix))]

#[path = "common/plugins.rs"]
mod plugins;
#[path = "common/pty.rs"]
mod pty;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(20);
const REMINDER: &str =
    "One machine, no recovery kit: losing it loses your sessions. gruntas machines recovery.";

struct Sandbox {
    root: PathBuf,
    /// The second home (way B's, and way A's remote), off the quota'd
    /// temporary directory: way A installs a full pair of binaries into it.
    home2: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        // A Mac's own temporary directory is too long for the server's socket.
        let tmp = if cfg!(target_os = "macos") {
            PathBuf::from("/private/tmp")
        } else {
            std::env::temp_dir()
        };
        let root = tmp.join(format!("gruntas-firstrun-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("repo/.git")).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        // The fake `claude` and `codex`, signed in to nothing, and a service
        // manager that only logs: nothing real is reached or installed.
        for (dir, bin, to) in [
            ("claude", "fake-claude", "claude"),
            ("codex", "fake-codex", "codex"),
        ] {
            let at = root.join("bin").join(to);
            std::os::unix::fs::symlink(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../gruntas-harness/tests/fixtures")
                    .join(dir)
                    .join(bin),
                &at,
            )
            .unwrap();
            std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // The fake `pi` and the fake `ssh` (setup's fixtures), and a notifier
        // that only records what it was asked to show.
        for (bin, to) in [("fake-pi", "pi"), ("fake-ssh", "ssh")] {
            let at = root.join("bin").join(to);
            std::os::unix::fs::symlink(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/setup")
                    .join(bin),
                &at,
            )
            .unwrap();
        }
        let notifier = root.join("bin/notify-send");
        std::fs::write(
            &notifier,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {}\n",
                root.join("notifications.log").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&notifier, std::fs::Permissions::from_mode(0o755)).unwrap();
        // It says the unit is enabled, or running, only once it was told
        // to be, and a start runs the service file's `server run` as the
        // service manager would, its pid kept in `daemons.pids` for `Drop`;
        // and a `loginctl` that only logs, whose user has no linger.
        let log = root.join("systemctl.log");
        let (pids, daemon_log) = (root.join("daemons.pids"), root.join("daemons.log"));
        // The tools it calls are found wherever the test's PATH leaves them,
        // before a unit's own PATH replaces it. `detach` runs a server in a
        // session of its own, as a service manager would: with `setsid`, or
        // on macOS, which has none, with perl's.
        let serve = format!(
            "PATH=\"$PATH:/usr/bin:/bin\"\nsetsid=$(command -v setsid)\nperl=$(command -v perl)\ndetach() {{\n  if [ -n \"$setsid\" ]; then exec \"$setsid\" \"$@\"; fi\n  exec \"$perl\" -MPOSIX -e 'POSIX::setsid(); exec @ARGV or die' \"$@\"\n}}\nserve() {{\n  cmd=$(sed -n 's/^ExecStart=//p' \"$unit\" 2>/dev/null)\n  [ -n \"$cmd\" ] || return 0\n  vars=$(sed -n 's/^Environment=//p' \"$unit\" | tr '\\n' ' ')\n  ( eval \"export $vars\"; eval \"set -- $cmd\"; detach \"$@\" ) </dev/null >>{0} 2>&1 &\n  echo $! >> {1}\n}}\nunserve() {{\n  [ -f {1} ] && kill $(cat {1}) 2>/dev/null\n  : > {1}\n}}\n",
            daemon_log.display(),
            pids.display()
        );
        let systemctl = format!(
            "#!/bin/sh\necho \"$@\" >> {0}\nunit=\"$HOME/.config/systemd/user/gruntas-host.service\"\n{serve}case \"$2\" in\n  is-enabled) grep -q -- '--user enable ' {0} ;;\n  is-active) grep -q -e '--user enable --now ' -e '--user start ' -e '--user restart ' {0} ;;\n  start|restart) serve ;;\n  enable) if [ \"$3\" = --now ]; then serve; fi ;;\n  stop) unserve ;;\n  disable) if [ \"$3\" = --now ]; then unserve; fi ;;\nesac\n",
            log.display()
        );
        let loginctl = format!(
            "#!/bin/sh\necho \"$@\" >> {}\n[ \"$1\" = show-user ] && echo Linger=no\nexit 0\n",
            root.join("loginctl.log").display()
        );
        // No password-free sudo and no crontab, so the ladder stops at its
        // last line; neither the real sudo nor the real crontab is reached.
        // Each logs what it was asked to refused.log, and sudo to sudo.log too.
        let refuses = |also: &str| {
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {}{also}\necho 'cannot' >&2\nexit 1\n",
                root.join("refused.log").display()
            )
        };
        let sudo = refuses(&format!(
            "\nprintf '%s\\n' \"$*\" >> {}",
            root.join("sudo.log").display()
        ));
        // macOS's server step is launchd's: a `launchctl` that logs, says the
        // agent is loaded once it was bootstrapped, and then runs its
        // `server run`, kept alive as `KeepAlive` keeps it: started again
        // after any exit until it is booted out (`keepalive`, whose stop
        // stops the server too). One kept alive already is not started
        // twice. Without it the real one would boot out the person's own
        // server agent. It keeps on only while the sandbox does (its own
        // file is in it), so one whose pid a race lost ends with the test.
        let keepalive = "#!/bin/sh\ntrap 'kill \"$s\" 2>/dev/null; exit 0' TERM INT\nwhile [ -e \"$0\" ]; do \"$@\" & s=$!; wait \"$s\"; sleep 1; done\n".to_string();
        let launchctl = format!(
            "#!/bin/sh\necho \"$@\" >> {0}\nunit=\"$HOME/Library/LaunchAgents/com.gruntas.host.plist\"\n{serve}kept() {{\n  for p in $(cat {2} 2>/dev/null); do kill -0 \"$p\" 2>/dev/null && return 0; done\n  return 1\n}}\ncase \"$1\" in\n  print) grep -q '^bootstrap ' {0} ;;\n  bootstrap|kickstart) [ -f \"$unit\" ] || exit 0\n    kept && exit 0\n    exe=$(awk '/<key>ProgramArguments/{{on=1;next}} on&&/<string>/{{sub(/.*<string>/,\"\");sub(/<\\/string>.*/,\"\");print;exit}}' \"$unit\")\n    ( export GRUNTAS_HOST_IDLE=0 GRUNTAS_HOST_SERVICE=1; detach {3} \"$exe\" server run ) </dev/null >>{1} 2>&1 &\n    echo $! >> {2} ;;\n  bootout) unserve ;;\nesac\n",
            root.join("launchctl.log").display(),
            daemon_log.display(),
            pids.display(),
            root.join("bin/keepalive").display()
        );
        for (name, text) in [
            ("systemctl", systemctl),
            ("loginctl", loginctl),
            ("launchctl", launchctl),
            ("keepalive", keepalive),
            ("sudo", sudo),
            ("crontab", refuses("")),
        ] {
            let stub = root.join("bin").join(name);
            std::fs::write(&stub, text).unwrap();
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // The gruntas plugin current in both agents, so setup at a terminal
        // has nothing to offer: `without_plugins` takes it away.
        plugins::install_current(&root.join("home"));
        static SECOND: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SECOND.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let home2 = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("fr-{}-{n}", std::process::id()))
            .join("home2");
        let _ = std::fs::remove_dir_all(home2.parent().unwrap());
        std::fs::create_dir_all(home2.parent().unwrap()).unwrap();
        Sandbox {
            root: root.canonicalize().unwrap(),
            home2: home2
                .parent()
                .unwrap()
                .canonicalize()
                .unwrap()
                .join("home2"),
        }
    }

    /// No gruntas plugin in this home's Claude Code or Codex (FL08).
    fn without_plugins(&self) {
        for dir in [".claude", ".codex"] {
            std::fs::remove_dir_all(self.root.join("home").join(dir)).unwrap();
        }
    }

    /// `gruntas args…` on this home, signing in at the stand-in registry
    /// `api`; headless, so no real browser opens.
    fn command(&self, api: &str, args: &[&str]) -> Command {
        // `gruntas setup` on a machine not signed in adds it by link (the
        // onboarding-link spec, B04), a first-ever machine signing in
        // through it (B08, `by_link`). These are the sign-in's own tests,
        // off a terminal, whose screens and waits are the code flow's:
        // `--code` keeps them on it.
        let sign_in = args.first() == Some(&"setup")
            && !args
                .iter()
                .any(|a| matches!(*a, "status" | "remove" | "--code-stdin"));
        let mut c = self.by_link(api, args);
        c.args(sign_in.then_some("--code"));
        c
    }

    /// `gruntas args…` as `command`, a plain `gruntas setup` adding this
    /// machine by link.
    fn by_link(&self, api: &str, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
        c.args(args)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.join("bin").display()),
            )
            .env("HOME", self.root.join("home"))
            .env("TERM", "xterm-256color")
            .env("GRUNTAS_NO_UPDATE_CHECK", "1")
            .env("GRUNTAS_API_URL", api)
            .env("SSH_CONNECTION", "x 1 y 2")
            .env("GRUNTAS_DEVICE_NAME", "first")
            // No test reads the tailnet of the machine it runs on.
            .env(
                "GRUNTAS_TAILSCALE_SOCKET",
                self.root.join("no-tailscale.sock"),
            )
            // Off a terminal, setup waits on a sign-in for a second, not 90.
            .env("GRUNTAS_TEST_SETUP_WAIT_SECS", "1")
            // A machine added copies its accounts from the one that added it
            // (the login copy spec, D7), which no test machine here answers:
            // a second's wait, not a minute.
            .env("GRUNTAS_TEST_COPY_WAIT", "1")
            .env("FAKE_CLAUDE_LOG", self.root.join("fake.log"))
            // The fake's login waits for a line on the terminal, as the
            // real one waits on a person.
            .env("FAKE_CLAUDE_LOGIN", "ask")
            // Neither root nor a container, wherever the suite runs (D2's
            // edge cases ask before starting the server).
            .env("GRUNTAS_TEST_ROOT", "0")
            .env("GRUNTAS_TEST_CONTAINER", "0")
            .current_dir(self.root.join("repo"));
        c
    }

    /// A second home on the same machine, for way B: `home2`, with its own
    /// device name, in the same sandbox.
    fn second_home(&self, api: &str, args: &[&str]) -> Command {
        std::fs::create_dir_all(self.home2.clone()).unwrap();
        plugins::install_current(&self.home2);
        let mut c = self.command(api, args);
        c.env("HOME", self.home2.clone())
            .env("GRUNTAS_DEVICE_NAME", "second");
        c
    }

    /// No terminal: stdin, stdout and stderr are pipes, as under `ssh box '…'`.
    fn without_terminal(&self, api: &str, args: &[&str]) -> Command {
        let mut c = self.command(api, args);
        c.stdin(std::process::Stdio::null());
        c
    }

    /// A harness marker, as an agent's shell has: `CLAUDECODE` is set.
    fn under_a_harness(&self, api: &str, args: &[&str]) -> Command {
        let mut c = self.without_terminal(api, args);
        c.env("CLAUDECODE", "1");
        c
    }

    /// Turns the journey log on, and says where it is.
    fn journey_log(&self, c: &mut Command) -> PathBuf {
        let log = self.root.join("journey.log");
        c.env("GRUNTAS_TEST_JOURNEY_LOG", &log);
        log
    }

    /// The notifications the fake notifier was asked to show.
    fn notifications(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.join("notifications.log"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }

    /// The fake `claude` signed in, as Claude Code is once a person has
    /// logged in: a model ready here.
    fn claude_signed_in(&self) {
        std::fs::create_dir_all(self.root.join("home/.claude")).unwrap();
        std::fs::write(self.root.join("home/.claude/fake-login"), "").unwrap();
    }

    fn state(&self) -> serde_json::Value {
        serde_json::from_str(
            &std::fs::read_to_string(self.root.join("home/.gruntas/first-run.json"))
                .unwrap_or_else(|_| "{}".into()),
        )
        .unwrap()
    }

    /// The person declined the server here (`server.declined`): setup
    /// starts none, for a test whose subject is not the server, or which
    /// holds the socket itself (`local_daemon`).
    fn declines_server(&self) {
        std::fs::create_dir_all(self.root.join("home/.gruntas")).unwrap();
        std::fs::write(
            self.root.join("home/.gruntas/config.json"),
            "{\"server\": {\"declined\": true}}\n",
        )
        .unwrap();
    }

    /// Setup begun under an earlier flow: `first-run.json` as it left it.
    fn begun(&self, state: &str) {
        std::fs::create_dir_all(self.root.join("home/.gruntas")).unwrap();
        std::fs::write(self.root.join("home/.gruntas/first-run.json"), state).unwrap();
    }

    /// The kept sign-in, if any.
    fn pending(&self) -> Option<serde_json::Value> {
        std::fs::read_to_string(self.root.join("home/.gruntas/setup-pending.json"))
            .ok()
            .map(|t| serde_json::from_str(&t).unwrap())
    }

    fn keystore(&self) -> gruntas_client::keystore::Keystore {
        gruntas_client::keystore::Keystore::new(&self.root.join("home/.gruntas"))
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // The servers the fake service managers started, in either home.
        let pids: Vec<String> = std::fs::read_to_string(self.root.join("daemons.pids"))
            .unwrap_or_default()
            .split_whitespace()
            .map(String::from)
            .collect();
        if !pids.is_empty() {
            let _ = Command::new("kill")
                .args(&pids)
                .stderr(std::process::Stdio::null())
                .status();
        }
        let _ = std::fs::remove_dir_all(short_run(self));
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(self.home2.parent().unwrap());
    }
}

fn registry(config: gruntas_devregistry::Config) -> (gruntas_devregistry::Running, String) {
    let r = gruntas_devregistry::start(TcpListener::bind("127.0.0.1:0").unwrap(), config).unwrap();
    let api = format!("{}/v1", r.url());
    (r, api)
}

/// The person at the browser: approves the login whose page the terminal
/// shows.
fn signs_in(r: &gruntas_devregistry::Running, t: &pty::Pty) {
    decides(r, t, "approval");
}

/// The person at the browser, approving the sign-in whose page shows `code`.
fn approves(r: &gruntas_devregistry::Running, code: &str) {
    let mut s = TcpStream::connect(r.addr()).unwrap();
    write!(s, "POST /_approve/cli/authorizations/{code}/approval HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
    let mut answer = String::new();
    s.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
}

/// One request to the stand-in, as `bearer` (a key that speaks for no
/// device: the stand-in's signed-in session): its status and body.
fn session_call(
    r: &gruntas_devregistry::Running,
    method: &str,
    path: &str,
    bearer: &str,
) -> (u16, serde_json::Value) {
    session_send(r, method, path, bearer, "")
}

/// `session_call` with a JSON body.
fn session_send(
    r: &gruntas_devregistry::Running,
    method: &str,
    path: &str,
    bearer: &str,
    body: &str,
) -> (u16, serde_json::Value) {
    let mut s = TcpStream::connect(r.addr()).unwrap();
    write!(s, "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {bearer}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut answer = String::new();
    s.read_to_string(&mut answer).unwrap();
    let status = answer.get(9..12).and_then(|c| c.parse().ok()).unwrap_or(0);
    let body = answer.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    (
        status,
        serde_json::from_str(body).unwrap_or(serde_json::Value::Null),
    )
}

/// The add link's fragment, as the terminal printed it: its route, code
/// and key hash.
fn fragment_shown(t: &pty::Pty) -> (String, String, String) {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(at) = t.text().find("/add#") {
            let f: String = t.text()[at + 5..]
                .chars()
                .take(13 + 1 + 8 + 1 + 16)
                .collect();
            let parts: Vec<&str> = f.split('-').collect();
            if let [route, code, key] = parts[..]
                && (route.len(), code.len(), key.len()) == (13, 8, 16)
            {
                return (route.into(), code.into(), key.into());
            }
        }
        assert!(
            Instant::now() < deadline,
            "no add link shown: {:?}",
            t.text()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn route_shown(t: &pty::Pty) -> String {
    fragment_shown(t).0
}

/// The /add page, signed in on `session` with no machine yet (the
/// stand-in's session, as the fake identity provider leaves them): reads
/// the request, which says it would be a first machine, then claims it,
/// saying whether this browser will pair as the approver. The claim's
/// answer.
fn claims_first(
    r: &gruntas_devregistry::Running,
    route: &str,
    session: &str,
    approver: bool,
) -> serde_json::Value {
    let (status, read) = session_call(r, "GET", &format!("/v1/pairing_links/{route}"), session);
    assert_eq!(
        (status, read["pairing_link"]["first_machine"].as_bool()),
        (200, Some(true)),
        "told before the claim: {read}"
    );
    let body = format!("{{\"claim\": {{\"approver\": {approver}}}}}");
    let (status, claimed) = session_send(
        r,
        "POST",
        &format!("/v1/pairing_links/{route}/claim"),
        session,
        &body,
    );
    assert_eq!(
        (status, claimed["pairing_link"]["first_machine"].as_bool()),
        (200, Some(true)),
        "{claimed}"
    );
    claimed
}

/// The browser's side of the first machine's pairing (D12), as /add's
/// worker runs it through the page on the person's session: the pairing B
/// opened found, joined under the link's `code`, carrying the approval
/// key's fingerprint `fp`, checked and acknowledged. Its device id.
fn pairs_as_first_browser(
    api: &str,
    session: &str,
    user: &str,
    code: &str,
    fp: [u8; 16],
) -> gruntas_client::e2e::DeviceId {
    use gruntas_api::sync::PairingStep;
    use gruntas_client::device_chain::Kind;
    use gruntas_client::pairing::{Binding, NewDevice, PairB, PairingCode, PeerKind};
    let c = gruntas_api::Client::new(api, session);
    let deadline = Instant::now() + WAIT;
    let open = loop {
        match c.find_open_pairing() {
            Ok(p) => break p,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => panic!("B opened no pairing for its first browser: {e:?}"),
        }
    };
    let (key, signing) = (
        gruntas_client::e2e::DeviceKey::generate(),
        gruntas_client::e2e::SigningKey::generate(),
    );
    let me = NewDevice {
        kind: Kind::Browser,
        device: key.public(),
        signing: signing.public(),
        name: "Chrome on Linux".into(),
        os: "Linux".into(),
    };
    let a_id = gruntas_client::e2e::DeviceId::parse(&open.initiator_device.id).unwrap();
    let binding = Binding {
        kind: PeerKind::SamePersonDevice,
        user_id: user.into(),
        a_device: a_id,
        b_device: key.id(),
        b_kind: Kind::Browser,
    };
    let (pb, hello) =
        PairB::start_with_approval(binding, PairingCode::parse(code).unwrap(), me.clone(), fp)
            .unwrap();
    c.pairing_step(PairingStep::Join, &hello).unwrap();
    let field = |f: fn(&gruntas_api::sync::Pairing) -> &String| loop {
        let p = c.show_pairing(&open.id).unwrap();
        if !f(&p).is_empty() {
            break gruntas_client::e2e::unhex(f(&p)).unwrap();
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let (await_reply, confirm) = pb.receive_spake(&field(|p| &p.initiator_message)).unwrap();
    c.pairing_step(PairingStep::Confirmation, &confirm).unwrap();
    let received = await_reply
        .receive_reply(&field(|p| &p.sealed_reply))
        .unwrap();
    gruntas_client::pairing_payload::check(received.payload(), a_id, &me, &key)
        .expect("the browser's own check");
    let (_, ack) = received.acknowledge();
    c.pairing_step(PairingStep::Acknowledgement, &ack).unwrap();
    key.id()
}

/// The signed approver pins `home`'s global config keeps.
fn approver_pins(home: &Path) -> Vec<gruntas_client::add_machine::Pin> {
    let raw: serde_json::Value = std::fs::read(home.join(".gruntas/config.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    gruntas_client::add_machine::Pin::read(raw.get(gruntas_client::add_machine::SIGNED_PINS_KEY))
}

/// R-ONB2-16, D12: a first-ever machine's plain `gruntas setup` prints the
/// add link, and the person, signed in at the registry with no machine yet
/// (the stand-in's session, as the identity provider would leave them),
/// is told it would be their first, and claims it, with a passkey made for
/// this browser. B is told it is their first, says to sign in, and once the
/// person approves its sign-in it registers as the first machine of the
/// account that claimed it, names that account, and pairs the browser as
/// the person's first approver under the link's code: the browser listed,
/// and its approval key pinned on B with the pairing as witness (D9).
#[test]
fn b08_a_first_ever_machine_signs_in_through_the_add_link_and_pairs_its_browser() {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("b08-first");
    b.claude_signed_in();
    let mut t = wide(b.by_link(&api, &["setup"]));
    says(&t, "Add this machine to your gruntas.");
    let (route, code, _) = fragment_shown(&t);
    let session = "krowk_sk_b08fresh#browser";
    let claimed = claims_first(&r, &route, session, true);
    let user = claimed["pairing_link"]["user_id"]
        .as_str()
        .expect("the claimer's id, for the pairing")
        .to_string();
    says(
        &t,
        "Sign in or create your account in that browser to finish.",
    );
    assert!(
        !t.text().contains("Signed in"),
        "✓ only once true: {:?}",
        t.text()
    );
    assert_eq!(
        t.text().matches("/add#").count(),
        1,
        "the link once: {:?}",
        t.text()
    );
    let sign_in = claimed["pairing_link"]["sign_in"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, _) = session_call(
        &r,
        "POST",
        &format!("/_approve/cli/authorizations/{sign_in}/approval"),
        session,
    );
    assert_eq!(status, 200);
    // The account is the claimer's, by the email the registry gives it.
    let (_, key) = session_call(&r, "GET", "/v1/key", session);
    assert_eq!(key["user_id"].as_str(), Some(user.as_str()));
    let email = key["email"].as_str().unwrap().to_string();
    says(&t, &format!("Signed in as {email}."));
    let fp = [0x42u8; 16];
    let browser = pairs_as_first_browser(&api, session, &user, &code, fp);
    says(&t, "'Chrome on Linux' can approve your new machines.");
    ends(&mut t);
    first_screen(
        "setup-link-first-browser-paired",
        &t.text(),
        "can approve your new machines.",
        &email,
    );
    let list = b.keystore().device_list().unwrap().expect("registered");
    let me = b.keystore().device().unwrap().unwrap().id();
    assert_eq!(
        list.devices().len(),
        2,
        "the first machine and its first browser"
    );
    assert!(
        list.devices()
            .iter()
            .any(|d| d.id() == browser && d.kind == gruntas_client::device_chain::Kind::Browser)
    );
    let pins = approver_pins(&b.root.join("home"));
    assert_eq!(pins.len(), 1, "{pins:?}");
    assert_eq!(
        (
            pins[0].machine.as_str(),
            pins[0].device.as_str(),
            pins[0].fingerprint.as_str()
        ),
        (
            me.to_string().as_str(),
            browser.to_string().as_str(),
            "42".repeat(16).as_str()
        )
    );
    assert!(
        !b.root.join("home/.gruntas/add-link.json").exists(),
        "the wait is gone once signed in"
    );
    assert!(!t.text().contains("Nobody approved"), "{:?}", t.text());
}

/// D12: skipping the passkey still completes. The browser claims saying it
/// won't pair; B signs in, registers as the first machine, opens no
/// pairing, and setup ends with nothing more to wait for.
#[test]
fn b08_skipping_the_passkey_still_completes() {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("b08-skip");
    b.claude_signed_in();
    let mut t = wide(b.by_link(&api, &["setup"]));
    let route = route_shown(&t);
    let session = "krowk_sk_b08skip#browser";
    let claimed = claims_first(&r, &route, session, false);
    assert_eq!(claimed["pairing_link"]["approver"].as_bool(), Some(false));
    says(
        &t,
        "Sign in or create your account in that browser to finish.",
    );
    let sign_in = claimed["pairing_link"]["sign_in"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        session_call(
            &r,
            "POST",
            &format!("/_approve/cli/authorizations/{sign_in}/approval"),
            session
        )
        .0,
        200
    );
    says(&t, "Signed in as ");
    ends(&mut t);
    let list = b.keystore().device_list().unwrap().expect("registered");
    assert_eq!(list.devices().len(), 1, "the first machine on a new list");
    assert!(
        gruntas_api::Client::new(&api, session)
            .find_open_pairing()
            .is_err(),
        "no pairing waits for a browser"
    );
    assert!(!t.text().contains("can approve"), "{:?}", t.text());
    assert!(approver_pins(&b.root.join("home")).is_empty());
}

/// D12 with D14: setup stopped once B has said to sign in leaves the wait
/// to the server, which holds it there: the sign-in approved, it keeps the
/// key, registers this machine as the first on a new list, and pairs the
/// browser that claimed the link as the first approver, pinned; the kept
/// wait is gone.
#[test]
fn b08_the_server_finishes_a_first_machines_sign_in_and_pairs_its_browser() {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("b08-server");
    b.claude_signed_in();
    let mut t = wide(b.by_link(&api, &["setup"]));
    says(&t, SERVER_ON);
    let (route, code, _) = fragment_shown(&t);
    let session = "krowk_sk_b08server#browser";
    let claimed = claims_first(&r, &route, session, true);
    says(
        &t,
        "Sign in or create your account in that browser to finish.",
    );
    interrupts(&mut t);
    let kept = b.root.join("home/.gruntas/add-link.json");
    assert!(kept.exists(), "the wait is kept for the server");
    let sign_in = claimed["pairing_link"]["sign_in"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        session_call(
            &r,
            "POST",
            &format!("/_approve/cli/authorizations/{sign_in}/approval"),
            session
        )
        .0,
        200
    );
    let user = claimed["pairing_link"]["user_id"]
        .as_str()
        .unwrap()
        .to_string();
    let browser = pairs_as_first_browser(&api, session, &user, &code, [0x24u8; 16]);
    let deadline = Instant::now() + WAIT;
    let pins = loop {
        let pins = approver_pins(&b.root.join("home"));
        if !pins.is_empty() || Instant::now() > deadline {
            break pins;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(pins.len(), 1, "the server pinned the browser: {pins:?}");
    assert_eq!(pins[0].device, browser.to_string());
    let list = b
        .keystore()
        .device_list()
        .unwrap()
        .expect("registered by the server");
    assert_eq!(
        list.devices().len(),
        2,
        "the first machine and its first browser"
    );
    assert!(
        std::fs::read_to_string(b.root.join("home/.gruntas/credentials.json"))
            .is_ok_and(|c| c.contains("token")),
        "the key kept"
    );
    assert!(!kept.exists(), "the wait is gone");
}

/// A first machine's sign-in cancelled in the browser says so, not that
/// nobody approved it, and keeps nothing.
#[test]
fn b08_a_cancelled_first_sign_in_says_so() {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("b08-denied");
    b.claude_signed_in();
    let mut t = wide(b.by_link(&api, &["setup"]));
    let route = route_shown(&t);
    let session = "krowk_sk_b08deny#browser";
    let claimed = claims_first(&r, &route, session, true);
    says(
        &t,
        "Sign in or create your account in that browser to finish.",
    );
    let sign_in = claimed["pairing_link"]["sign_in"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        session_call(
            &r,
            "POST",
            &format!("/_approve/cli/authorizations/{sign_in}/denial"),
            session
        )
        .0,
        200
    );
    says(&t, "The sign-in was cancelled in the browser. Start again:");
    let _ = t.wait(WAIT).expect("setup ends");
    assert!(!t.text().contains("Nobody approved"), "{:?}", t.text());
    assert!(
        b.keystore().device_list().unwrap().is_none(),
        "nothing kept"
    );
    assert!(!b.root.join("home/.gruntas/add-link.json").exists());
}

/// A first machine's screen from the add line through the line holding
/// `last`, held to its golden in tests/fixtures/screens, where the screens
/// lint reads it (cli_screens.rs): colour, the link's random parts, a QR
/// of it and the account hidden.
fn first_screen(name: &str, said: &str, last: &str, account: &str) {
    let mut plain = String::new();
    let mut chars = said
        .replace('\r', "")
        .chars()
        .collect::<Vec<_>>()
        .into_iter();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            chars.by_ref().find(|c| c.is_ascii_alphabetic());
        } else {
            plain.push(c);
        }
    }
    let from = plain.find("Add this machine").expect("the add line");
    let mut text = String::from("$ gruntas setup\n");
    for line in plain[from..].lines() {
        if line.contains(['█', '▀', '▄']) {
            continue;
        }
        let line = match line.find("/add#") {
            Some(at) => format!("{}/add#<route>-<code>-<key>", &line[..at]),
            None => line.to_owned(),
        };
        let line = if account.is_empty() {
            line
        } else {
            line.replace(account, "<account>")
        };
        text.push_str(line.trim_end());
        text.push('\n');
        if line.contains(last) {
            break;
        }
    }
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/screens")
        .join(format!("{name}.txt"));
    held(&file, name, &text);
}

/// The keyless sign-in's slug B keeps while it waits: its own, a secret
/// the page never sees.
fn kept_sign_in(b: &Sandbox) -> String {
    let deadline = Instant::now() + WAIT;
    loop {
        let kept: serde_json::Value = std::fs::read(b.root.join("home/.gruntas/add-link.json"))
            .ok()
            .and_then(|k| serde_json::from_slice(&k).ok())
            .unwrap_or_default();
        if let Some(slug) = kept["sign_in"].as_str().filter(|s| !s.is_empty()) {
            return slug.to_string();
        }
        assert!(Instant::now() < deadline, "no wait kept");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// D12, CLI language D1: a browser that claimed saying it would pair and
/// never does (its tab closed after the claim) is waited for on one line
/// saying how long is left, not for the link's ten minutes; then one
/// honest line and one next action. B stands registered alone, with no
/// pin, and the pairing it opened is ended.
#[test]
fn b08_a_browser_that_never_pairs_is_waited_for_briefly_and_said() {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("b08-gone");
    b.claude_signed_in();
    let mut c = b.by_link(&api, &["setup"]);
    c.env("GRUNTAS_TEST_ADD_LINK_SECS", "8");
    let mut t = wide(c);
    let route = route_shown(&t);
    let session = "krowk_sk_b08gone#browser";
    let claimed = claims_first(&r, &route, session, true);
    says(
        &t,
        "Sign in or create your account in that browser to finish.",
    );
    let sign_in = claimed["pairing_link"]["sign_in"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        session_call(
            &r,
            "POST",
            &format!("/_approve/cli/authorizations/{sign_in}/approval"),
            session
        )
        .0,
        200
    );
    says(
        &t,
        "Waiting for that browser to become an approver… up to 1 minute.",
    );
    says(
        &t,
        "The browser didn't finish, so it can't approve new machines yet.",
    );
    says(&t, "gruntas machines add");
    ends(&mut t);
    let email = session_call(&r, "GET", "/v1/key", session).1["email"]
        .as_str()
        .unwrap()
        .to_string();
    first_screen(
        "setup-link-first-browser-gone",
        &t.text(),
        "gruntas machines add",
        &email,
    );
    let list = b.keystore().device_list().unwrap().expect("registered");
    assert_eq!(list.devices().len(), 1, "the first machine alone");
    assert!(approver_pins(&b.root.join("home")).is_empty());
    assert!(
        gruntas_api::Client::new(&api, session)
            .find_open_pairing()
            .is_err(),
        "the pairing it opened is ended"
    );
    assert!(
        !t.text().contains("can approve your new machines"),
        "{:?}",
        t.text()
    );
}

/// R-ONB2-19, D20 (B08 security r2 #2): a registry that says `approver`
/// and then has a browser's hello join under a code that isn't the link's
/// gets nothing. The first machine's one confirmation fails, the pairing
/// ends, nothing is listed but B, no pin is kept, and the screen says the
/// browser didn't finish, with the one way on.
#[test]
fn b11_hostile_a_first_browsers_hello_under_a_wrong_code() {
    use gruntas_api::sync::PairingStep;
    use gruntas_client::device_chain::Kind;
    use gruntas_client::pairing::{Binding, NewDevice, PairB, PairingCode, PeerKind};
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("b11-wrong-code");
    b.claude_signed_in();
    let mut t = wide(b.by_link(&api, &["setup"]));
    let (route, code, _) = fragment_shown(&t);
    let session = "krowk_sk_b11wrong#browser";
    let claimed = claims_first(&r, &route, session, true);
    let user = claimed["pairing_link"]["user_id"]
        .as_str()
        .unwrap()
        .to_string();
    says(
        &t,
        "Sign in or create your account in that browser to finish.",
    );
    let sign_in = claimed["pairing_link"]["sign_in"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        session_call(
            &r,
            "POST",
            &format!("/_approve/cli/authorizations/{sign_in}/approval"),
            session
        )
        .0,
        200
    );
    says(&t, "Waiting for that browser to become an approver");
    // Another code of the same shape: one symbol changed.
    let wrong: String = code
        .chars()
        .enumerate()
        .map(|(i, c)| {
            if i == 0 {
                if c == 'a' { 'b' } else { 'a' }
            } else {
                c
            }
        })
        .collect();
    assert_ne!(wrong, code);
    let c = gruntas_api::Client::new(&api, session);
    let deadline = Instant::now() + WAIT;
    let open = loop {
        match c.find_open_pairing() {
            Ok(p) => break p,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => panic!("B opened no pairing for its first browser: {e:?}"),
        }
    };
    let (key, signing) = (
        gruntas_client::e2e::DeviceKey::generate(),
        gruntas_client::e2e::SigningKey::generate(),
    );
    let me = NewDevice {
        kind: Kind::Browser,
        device: key.public(),
        signing: signing.public(),
        name: "Chrome on Linux".into(),
        os: "Linux".into(),
    };
    let a_id = gruntas_client::e2e::DeviceId::parse(&open.initiator_device.id).unwrap();
    let binding = Binding {
        kind: PeerKind::SamePersonDevice,
        user_id: user,
        a_device: a_id,
        b_device: key.id(),
        b_kind: Kind::Browser,
    };
    let (pb, hello) = PairB::start_with_approval(
        binding,
        PairingCode::parse(&wrong).unwrap(),
        me,
        [0x66u8; 16],
    )
    .unwrap();
    c.pairing_step(PairingStep::Join, &hello).unwrap();
    let spake = loop {
        let p = c.show_pairing(&open.id).unwrap();
        if !p.initiator_message.is_empty() {
            break gruntas_client::e2e::unhex(&p.initiator_message).unwrap();
        }
        assert!(Instant::now() < deadline, "B never answered the hello");
        std::thread::sleep(Duration::from_millis(100));
    };
    if let Ok((_, confirm)) = pb.receive_spake(&spake) {
        let _ = c.pairing_step(PairingStep::Confirmation, &confirm);
    }
    says(
        &t,
        "The browser didn't finish, so it can't approve new machines yet.",
    );
    ends(&mut t);
    let list = b.keystore().device_list().unwrap().expect("registered");
    assert_eq!(list.devices().len(), 1, "the first machine alone");
    assert!(approver_pins(&b.root.join("home")).is_empty(), "no pin");
    assert!(c.find_open_pairing().is_err(), "the pairing is ended");
    assert!(
        c.show_pairing(&open.id)
            .map_or(true, |p| p.sealed_reply.is_empty()),
        "no reply sealed"
    );
    assert!(
        !t.text().contains("can approve your new machines"),
        "{:?}",
        t.text()
    );
}

/// A first machine's sign-in collected by another reader before B reads
/// it (or lapsed) says so, and keeps nothing.
#[test]
fn b08_a_first_sign_in_used_elsewhere_says_so() {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("b08-spent");
    b.claude_signed_in();
    let mut c = b.by_link(&api, &["setup"]);
    // B reads every 3 seconds, so the sign-in is collected here between two.
    c.env("GRUNTAS_TEST_ADD_LINK_POLL_MS", "3000");
    let mut t = wide(c);
    let route = route_shown(&t);
    let session = "krowk_sk_b08spent#browser";
    let claimed = claims_first(&r, &route, session, false);
    says(
        &t,
        "Sign in or create your account in that browser to finish.",
    );
    let slug = kept_sign_in(&b);
    let sign_in = claimed["pairing_link"]["sign_in"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        session_call(
            &r,
            "POST",
            &format!("/_approve/cli/authorizations/{sign_in}/approval"),
            session
        )
        .0,
        200
    );
    let taken: serde_json::Value = serde_json::from_str(&stand_in(
        &r,
        "GET",
        &format!("/v1/cli/authorizations/{slug}"),
        "",
    ))
    .unwrap();
    assert!(
        taken["token"].as_str().is_some_and(|t| !t.is_empty()),
        "collected here first: {taken}"
    );
    says(
        &t,
        "This link's sign-in was used or has lapsed. Start again:",
    );
    let _ = t.wait(WAIT).expect("setup ends");
    first_screen(
        "setup-link-first-sign-in-spent",
        &t.text(),
        "gruntas setup",
        "",
    );
    assert!(!t.text().contains("Signed in"), "{:?}", t.text());
    assert!(
        b.keystore().device_list().unwrap().is_none(),
        "nothing kept"
    );
    assert!(!b.root.join("home/.gruntas/add-link.json").exists());
    assert!(
        !std::fs::read_to_string(b.root.join("home/.gruntas/credentials.json"))
            .is_ok_and(|c| c.contains("token")),
        "no key kept"
    );
}

/// Security r1 #4: a registry that says `first_machine` (and `approver`)
/// for an account that has machines gets no approver. B, signed in, finds
/// the list holds another machine and goes to today's hand-off: it opens
/// no first browser's pairing, waits for no browser, and pins nothing.
#[test]
fn b08_a_registry_that_lies_about_first_machine_gets_no_approver() {
    let (r, api) = registry(Default::default());
    let _laptop = first_machine("b08-lie-laptop", &api);
    stand_in(&r, "POST", "/_pairing_links/hostile?first_machine=1", "");
    let b = Sandbox::new("b08-lie");
    b.claude_signed_in();
    let mut t = wide(b.by_link(&api, &["setup"]));
    let route = route_shown(&t);
    // The laptop's person, at a browser: a session of theirs.
    let session = "krowk_sk_first#browser";
    let claimed = claims_first(&r, &route, session, true);
    assert_eq!(
        claimed["pairing_link"]["approver"].as_bool(),
        Some(true),
        "the lie: {claimed}"
    );
    says(
        &t,
        "Sign in or create your account in that browser to finish.",
    );
    let sign_in = claimed["pairing_link"]["sign_in"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        session_call(
            &r,
            "POST",
            &format!("/_approve/cli/authorizations/{sign_in}/approval"),
            session
        )
        .0,
        200
    );
    // Setup or, once it hands the wait over (the laptop is offline), the
    // server collects the sign-in: the wait is gone once it has.
    let deadline = Instant::now() + WAIT;
    while b.root.join("home/.gruntas/add-link.json").exists() {
        assert!(
            Instant::now() < deadline,
            "the sign-in never collected: {:?}",
            t.text()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        std::fs::read_to_string(b.root.join("home/.gruntas/credentials.json"))
            .is_ok_and(|c| c.contains("token")),
        "signed in"
    );
    std::thread::sleep(Duration::from_secs(3));
    let said = t.text();
    assert!(!said.contains("Waiting for that browser"), "{said:?}");
    assert!(!said.contains("can approve your new machines"), "{said:?}");
    assert!(
        gruntas_api::Client::new(&api, session)
            .find_open_pairing()
            .is_err(),
        "no pairing opened for a browser"
    );
    assert!(approver_pins(&b.root.join("home")).is_empty());
    assert!(
        b.keystore().device_list().unwrap().is_none_or(|l| l
            .devices()
            .iter()
            .all(|d| d.kind != gruntas_client::device_chain::Kind::Browser)),
        "no browser listed by B"
    );
    if t.wait(Duration::from_millis(10)).is_none() {
        interrupts(&mut t);
    }
}

/// Stops a run at a terminal as a person does: Ctrl-C.
fn interrupts(t: &mut pty::Pty) {
    types(t, b"\x03");
    let status = t.wait(WAIT).expect("gruntas stopped");
    assert!(!status.success(), "{:?}", t.text());
}

/// Answers the login whose page the terminal shows: `approval` or `denial`.
fn decides(r: &gruntas_devregistry::Running, t: &pty::Pty, decision: &str) {
    let deadline = Instant::now() + WAIT;
    let code = loop {
        let text = t.text();
        if let Some(at) = text.find("authorizations/new?code=") {
            let code: String = text[at + "authorizations/new?code=".len()..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect();
            if code.len() >= 4 {
                break code;
            }
        }
        assert!(
            Instant::now() < deadline,
            "no sign-in page shown: {:?}",
            t.text()
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut s = TcpStream::connect(r.addr()).unwrap();
    write!(s, "POST /_approve/cli/authorizations/{code}/{decision} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
    let mut answer = String::new();
    s.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
}

fn says(t: &pty::Pty, needle: &str) {
    assert!(
        t.wait_for(needle, WAIT).is_some(),
        "{needle:?} not shown: {:?}",
        t.text()
    );
}

/// Types `keys` once what came before has settled.
fn types(t: &mut pty::Pty, keys: &[u8]) {
    std::thread::sleep(Duration::from_millis(300));
    t.write(keys);
}

/// A join at a terminal ends with the offer to copy the accounts of the
/// machine that added it (the login copy spec, D7): no, here.
fn declines_the_copy(t: &mut pty::Pty) {
    says(t, "Copy your accounts from laptop to this machine? [Y/n]");
    types(t, b"n\r");
}

fn ends(t: &mut pty::Pty) {
    let status = t.wait(WAIT).expect("gruntas ended");
    assert!(status.success(), "{status:?}: {:?}", t.text());
}

/// What the server step says here: Linux's stand-in has no linger, so it
/// stops at logout; launchd's agent stays on.
#[cfg(target_os = "linux")]
const SERVER_ON: &str = "✓ Running in the background, until you log out. Keep it on:";
#[cfg(target_os = "macos")]
const SERVER_ON: &str = "✓ Running in the background. It stays on after you log out.";

/// The service file the server step installs in `home`.
fn service_file(home: &Path) -> std::path::PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/LaunchAgents/com.gruntas.host.plist")
    } else {
        home.join(".config/systemd/user/gruntas-host.service")
    }
}

/// `gruntas connect`'s pickers, through to the fake Claude's login.
fn connects_claude(t: &mut pty::Pty) {
    says(t, "Connect a model");
    for (question, keys) in [
        ("Connect which provider?", &b"\r"[..]),
        ("How do you connect anthropic?", b"\r"),
        ("not signed in, reconnect", b"\r"),
        ("Press Enter to sign in to Claude", b"\r"),
    ] {
        says(t, question);
        types(t, keys);
    }
    says(t, "Connected claude");
}

fn wide(c: Command) -> pty::Pty {
    pty::Pty::spawn(c, 200, 40)
}

/// A fresh home goes found, the server (installed unasked),
/// the model, then sign-in last — registered for sync with a workspace key —
/// and ends on the end screen, with no recovery kit (R-ONB-10). Setup has
/// then run to its end: the next `gruntas` is the end screen alone.
#[test]
fn a_fresh_home_sets_up_locally_first_and_signs_in_last() {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("fresh");
    b.without_plugins();
    let mut t = wide(b.command(&api, &[]));
    says(&t, "Found on this machine");
    says(&t, "0 sessions in 0 projects");
    // W1 D10: the plugin in every agent home, without a question.
    says(&t, "Claude Code   ~/.claude: plugin installed");
    says(
        &t,
        "Codex         ~/.codex: plugin installed · hooks approved",
    );
    assert_eq!(
        std::fs::read_to_string(b.root.join("fake.log"))
            .unwrap_or_default()
            .matches("argv plugin install gruntas@gruntas")
            .count(),
        1
    );
    // D2: no question; the line says what is true (no sudo, no crontab here).
    says(&t, SERVER_ON);
    connects_claude(&mut t);
    says(&t, "Sign in to see these from every machine:");
    signs_in(&r, &t);
    says(&t, "Signed in. 'first' is set up to sync.");
    assert!(
        b.keystore()
            .device_list()
            .unwrap()
            .is_some_and(|c| c.devices().len() == 1),
        "registered on a list of one"
    );
    says(&t, "gruntas help --all");
    ends(&mut t);
    let text = t.text();
    assert!(
        text.find("Found on this machine") < text.find("Running in the background")
            && text.find("Connected claude") < text.find("Sign in to see these"),
        "{text:?}"
    );
    assert!(
        !t.text().contains("12 words") && !t.text().contains("[s] later"),
        "setup does not show the kit: {:?}",
        t.text()
    );
    assert!(
        !t.text().contains("Install or update the gruntas plugin"),
        "no plugin question: {:?}",
        t.text()
    );
    assert!(
        b.keystore()
            .device_list()
            .unwrap()
            .is_some_and(|c| c.recovery().is_none()),
        "no kit was made"
    );
    let state = b.state();
    assert!(
        state["always_on_asked"] == true
            && state["server_asked"] == true
            && state["completed"] == true
            && state["pending"] == false,
        "{state}"
    );
    assert!(b.pending().is_none(), "the sign-in is not kept once done");
    assert!(
        service_file(&b.root.join("home")).exists(),
        "installed without asking"
    );
    assert!(
        !flat(&t.text()).contains(REMINDER),
        "no reminder before a session is published"
    );

    // Set up: the overview alone.
    let mut t = wide(b.command(&api, &[]));
    says(&t, "gruntas help --all");
    ends(&mut t);
    assert!(
        !t.text().contains("Found on this machine") && !t.text().contains("Sign in to see"),
        "{:?}",
        t.text()
    );

    // The answer is kept where `server uninstall` keeps it: a setup that
    // forgot it asked does not ask again.
    b.begun("{\"kit_offered\": true}\n");
    // The fakes keep no plugin files: in place, as the agents would have them.
    plugins::install_current(&b.root.join("home"));
    let mut t = wide(b.command(&api, &[]));
    says(&t, "gruntas help --all");
    ends(&mut t);
    assert!(!t.text().contains("Keep this machine"), "{:?}", t.text());
    assert_eq!(b.state()["always_on_asked"], true);
}

/// Text read as words: what a screen wraps reads the same.
fn flat(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The server step installs the service unasked (the service manager
/// here only logs): on Linux only, where that stand-in is `systemctl`. Setup
/// never offers the kit; the end screen's reminder waits for this machine's
/// first published session, and then shows while it is the person's only
/// machine and has no kit (R-ONB-10, D3).
#[cfg(target_os = "linux")]
#[test]
fn kit_after_first_publish() {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("later");
    let mut t = wide(b.command(&api, &[]));
    // No question (D2): the ladder runs, and says what it reached.
    says(
        &t,
        "✓ Running in the background, until you log out. Keep it on:",
    );
    connects_claude(&mut t);
    signs_in(&r, &t);
    says(&t, "gruntas help --all");
    ends(&mut t);
    assert!(
        !flat(&t.text()).contains(REMINDER) && !t.text().contains("12 words"),
        "setup holds the kit back: {:?}",
        t.text()
    );
    let unit = std::fs::read_to_string(
        b.root
            .join("home/.config/systemd/user/gruntas-host.service"),
    )
    .unwrap_or_default();
    assert!(
        unit.contains("GRUNTAS_HOST_IDLE=0"),
        "a yes installs the service: {unit}"
    );
    let log = std::fs::read_to_string(b.root.join("systemctl.log")).unwrap_or_default();
    assert!(
        log.contains("--user daemon-reload\n--user enable --now gruntas-host.service\n"),
        "{log}"
    );
    let linger = std::fs::read_to_string(b.root.join("loginctl.log")).unwrap_or_default();
    assert!(
        linger.contains("--no-ask-password enable-linger "),
        "linger is tried: {linger}"
    );
    let refused = std::fs::read_to_string(b.root.join("refused.log")).unwrap_or_default();
    assert!(
        refused.contains("-n loginctl enable-linger ") && refused.lines().any(|l| l == "-l"),
        "sudo -n, then the crontab: {refused}"
    );
    assert!(
        b.keystore()
            .device_list()
            .unwrap()
            .is_some_and(|c| c.recovery().is_none()),
        "no kit"
    );

    // Bare `gruntas`, piped too: no reminder while nothing is synced.
    let out = b.command(&api, &[]).output().unwrap();
    assert!(
        !flat(&String::from_utf8_lossy(&out.stdout)).contains(REMINDER),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );

    // This machine publishes its first session — the host records it in its
    // home — and the reminder follows, setup not offering the kit again.
    std::fs::write(
        b.root
            .join("home/.gruntas")
            .join(gruntas_harness::sync::status_store::FIRST_PUBLISH_FILE),
        b"",
    )
    .unwrap();
    let out = b.command(&api, &[]).output().unwrap();
    // Wrapped within the line: read as words.
    let said = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        said.contains(REMINDER) && !said.contains("12 words"),
        "{said}"
    );
    let out = b
        .command(&api, &["machines", "--format", "human"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && said.contains(REMINDER),
        "{said} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // `gruntas help` is the catalog, not the end screen: no reminder there.
    let out = b.command(&api, &["help"]).output().unwrap();
    assert!(!flat(&String::from_utf8_lossy(&out.stdout)).contains(REMINDER));
}

/// There is no "use locally" choice any more (D13), but a home that
/// recorded it keeps it: setup is ready there and offers no sign-in, until
/// `gruntas login` runs the account step: signed in, and registered.
#[test]
fn a_home_that_chose_local_keeps_it_until_gruntas_login() {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("locally");
    b.begun("{\"local\": true, \"always_on_asked\": true}\n");
    b.claude_signed_in();
    let mut t = wide(b.command(&api, &[]));
    says(&t, "Found on this machine");
    says(&t, "gruntas help --all");
    ends(&mut t);
    assert!(
        !t.text().contains("Sign in to see") && !t.text().contains("Connect which provider?"),
        "{:?}",
        t.text()
    );
    assert_eq!(
        b.without_terminal(&api, &["setup"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(0)
    );
    // `gruntas login`: the account step from the top.
    let mut t = wide(b.command(&api, &["login"]));
    signs_in(&r, &t);
    says(&t, "is set up to sync");
    ends(&mut t);
    assert_eq!(b.state()["local"], false);
    assert!(b.keystore().device_list().unwrap().is_some());
}

/// The first machine of an account, set up as `gruntas sync init` does, its
/// key `krowk_sk_first#laptop`.
fn first_machine(name: &str, api: &str) -> Sandbox {
    let other = Sandbox::new(name);
    let out = Command::new(env!("CARGO_BIN_EXE_gruntas"))
        .args(["sync", "init", "--save"])
        .arg(other.root.join("kit"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", other.root.join("home"))
        .env("GRUNTAS_NO_UPDATE_CHECK", "1")
        .env("GRUNTAS_API_URL", api)
        .env("GRUNTAS_TOKEN", "krowk_sk_first#laptop")
        .env("GRUNTAS_DEVICE_NAME", "laptop")
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .current_dir(&other.root)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    other
}

/// A machine signed in to the laptop's account — the browser's sign-in
/// stands in as a key of that person's — with its registration owed, as
/// the sign-in step leaves it: the next `gruntas` takes it up.
fn signed_in_owing(name: &str, api: &str) -> Sandbox {
    let b = Sandbox::new(name);
    let login = b
        .command(api, &["login", "--token", "krowk_sk_first#second"])
        .output()
        .unwrap();
    assert!(
        login.status.success(),
        "{}",
        String::from_utf8_lossy(&login.stderr)
    );
    // The steps before sign-in done: the server answered, a model ready.
    std::fs::write(
        b.root.join("home/.gruntas/first-run.json"),
        "{\"pending\": true, \"always_on_asked\": true}\n",
    )
    .unwrap();
    b.claude_signed_in();
    b
}

/// What the new machine says while the laptop shows its code (R-ONB-12).
const SHOWING: &str = "'laptop' is showing a code for this machine";
/// The same, as setup says it off a terminal.
const SHOWING_OFF: &str = "→ Pipe in the code 'laptop' shows in its notification:";

/// An account that already has machines is not given a device list of its
/// own: this machine asks the others for a pairing (R-EASE-5, D6), the
/// laptop's host opens it and shows the code, the code is typed here, the
/// laptop adds it with nothing asked (D5). Nothing is owed after.
#[test]
fn an_account_with_machines_goes_to_the_add_a_machine_flow() {
    use gruntas_client::device_chain::SignedEntry;
    use gruntas_client::e2e::{DeviceSigner, SigningKey, unhex};
    use gruntas_client::protocol::OfferStage;
    use gruntas_client::user_key::UserKeys;
    use gruntas_harness::sync::introduce::{Introducer, Introductions, Timing};
    let (_r, api) = registry(Default::default());
    let other = first_machine("laptop-joins", &api);
    // The laptop's host, as its daemon is: keys and list read, presence
    // refreshed, each request handed to its introductions.
    let store = other.keystore();
    let device_key = store.device().unwrap().unwrap();
    let device = device_key.id();
    let secret = store.signing_key().unwrap().secret_bytes().to_vec();
    let signing = move || SigningKey::from_secret(&secret).unwrap();
    let laptop = {
        let (api, signing) = (api.clone(), signing.clone());
        move || {
            gruntas_api::Client::new(&api, "krowk_sk_first#laptop")
                .signed_by(DeviceSigner::new(device, signing()).shared())
        }
    };
    let entries: Vec<SignedEntry> = laptop()
        .device_list_all()
        .unwrap()
        .entries
        .iter()
        .map(|e| {
            SignedEntry::from_parts(unhex(&e.entry).unwrap(), &unhex(&e.signatures).unwrap())
                .unwrap()
        })
        .collect();
    let (chain, user) = (
        store.device_list().unwrap().unwrap(),
        store.user_keys().unwrap().unwrap().newest().clone(),
    );
    let host = {
        let (laptop, signing) = (laptop.clone(), signing.clone());
        Introductions::with_timing(
            Box::new(move || {
                Ok(Introducer {
                    api: Arc::new(laptop()),
                    keys: UserKeys::new(user.clone(), []).unwrap(),
                    chain: chain.clone(),
                    entries: entries.clone(),
                    device,
                    key: gruntas_client::e2e::DeviceKey::from_secret(&*device_key.secret_bytes())
                        .unwrap(),
                    signing: signing(),
                    keep: None,
                    home: None,
                })
            }),
            Timing {
                poll: Duration::from_millis(50),
                wait: Duration::from_secs(60),
            },
        )
    };
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let refresher = {
        let (host, stop) = (host.clone(), stop.clone());
        std::thread::spawn(move || {
            let c = laptop();
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                if let Ok(put) = c.put_presence(b"laptop", 30) {
                    host.deliver(&put.pairing_requests);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };

    let b = signed_in_owing("second", &api);
    let mut t = wide(b.command(&api, &[]));
    says(&t, "Your account already has machines.");
    says(&t, SHOWING);
    assert_eq!(b.state()["pending"], true, "owed until it has joined");
    let code = {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(o) = host.offer().filter(|o| o.stage == OfferStage::Waiting) {
                break o.code;
            }
            assert!(
                Instant::now() < deadline,
                "the laptop's host showed no code: {:?}",
                t.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    types(&mut t, format!("{code}\r").as_bytes());
    says(&t, "Joined as 'first'");
    assert!(
        b.keystore()
            .device_list()
            .unwrap()
            .is_some_and(|c| ["laptop", "first"]
                .iter()
                .all(|n| c.devices().iter().any(|d| d.name == *n))),
        "on the laptop's list, not one of its own"
    );
    declines_the_copy(&mut t);
    ends(&mut t);
    // Saved just after the line is shown: read once the run has ended.
    assert_eq!(b.state()["pending"], false, "nothing owed once joined");
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = refresher.join();
}

/// No machine of the person's answers: the new machine says so, and still
/// owes the join (`gruntas setup` asks again).
#[test]
fn a_new_machine_with_no_host_online_says_so_and_keeps_the_join_owed() {
    let (_r, api) = registry(Default::default());
    let _other = first_machine("laptop-nohost", &api);
    let b = signed_in_owing("nohost", &api);
    let mut cmd = b.command(&api, &[]);
    cmd.env("GRUNTAS_TEST_NO_HOST_SECS", "2");
    let mut t = wide(cmd);
    assert!(t.wait_for("None of your machines is online to show a code. Wake one, or run gruntas on it. Then: gruntas setup", Duration::from_secs(60)).is_some(), "{:?}", t.text());
    ends(&mut t);
    assert_eq!(b.state()["pending"], true, "still owed");
    assert!(
        b.keystore().device_list().unwrap().is_none(),
        "no list of its own"
    );
}

/// A registration left owed — signed in, then stopped or failed — is taken
/// up by the next `gruntas` at a terminal, and by the next `gruntas setup`
/// off one: a first machine needs no person to register.
#[test]
fn a_registration_left_owed_is_finished_by_the_next_run_on_a_terminal_or_off_one() {
    let (_r, api) = registry(Default::default());
    let owing = |name: &str| {
        let b = Sandbox::new(name);
        let login = b
            .command(&api, &["login", "--token", &format!("krowk_sk_{name}#a")])
            .output()
            .unwrap();
        assert!(
            login.status.success(),
            "{}",
            String::from_utf8_lossy(&login.stderr)
        );
        b.begun("{\"pending\": true, \"always_on_asked\": true, \"kit_offered\": true}\n");
        assert!(b.keystore().device_list().unwrap().is_none());
        b.claude_signed_in();
        b
    };
    let b = owing("owed");
    let mut t = wide(b.command(&api, &[]));
    says(&t, "is set up to sync");
    says(&t, "gruntas help --all");
    ends(&mut t);
    assert!(!t.text().contains("Sign in to see"), "{:?}", t.text());
    assert!(b.keystore().device_list().unwrap().is_some());
    assert_eq!(b.state()["pending"], false);

    let b = owing("owedpiped");
    let out = b
        .under_a_harness(&api, &["setup", "--json"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("\"state\":\"ready\""));
    assert!(b.keystore().device_list().unwrap().is_some());
    assert_eq!(b.state()["pending"], false);
}

/// A sign-in denied in the browser is said, and nothing after it is
/// offered. Setup has run to its end, so bare `gruntas` shows the overview
/// from then on, never sign-in again (R-ONB-20); `gruntas setup` opens a
/// new link.
#[test]
fn a_failed_sign_in_is_offered_again_and_nothing_after_it_is() {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("denied");
    b.begun("{\"always_on_asked\": true}\n");
    b.claude_signed_in();
    let mut t = wide(b.command(&api, &[]));
    says(&t, "Sign in to see these from every machine:");
    decides(&r, &t, "denial");
    says(&t, "To try again:");
    says(&t, "gruntas help --all");
    ends(&mut t);
    assert!(!t.text().contains("12 words"), "{:?}", t.text());
    assert!(b.pending().is_none(), "a denied link is not resumed");
    assert_eq!(b.state()["completed"], true);
    let mut t = wide(b.command(&api, &[]));
    says(&t, "gruntas help --all");
    ends(&mut t);
    assert!(!t.text().contains("Sign in to see"), "{:?}", t.text());
    let mut t = wide(b.command(&api, &["setup"]));
    says(&t, "Sign in to see these from every machine:");
    interrupts(&mut t);
}

/// D9, R-EASE-8: the overview bare `gruntas` prints names the most important
/// problem with the setup and its fix; a machine with nothing wrong says
/// nothing. Read from the disk, so it is there piped too.
#[test]
fn the_overview_shows_the_top_problem_and_nothing_when_nothing_is_wrong() {
    let (_r, api) = registry(Default::default());
    // Signed in with a key, and never registered for sync.
    let b = Sandbox::new("top-problem");
    let login = b
        .command(&api, &["login", "--token", "krowk_sk_top#a"])
        .output()
        .unwrap();
    assert!(
        login.status.success(),
        "{}",
        String::from_utf8_lossy(&login.stderr)
    );
    let out = b.command(&api, &[]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success()
            && said
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .contains("This machine is not registered for sync: gruntas login"),
        "{said}"
    );
    // Not in `gruntas help`, which is the same page without the setup's state.
    let out = b.command(&api, &["help"]).output().unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).contains("not registered"));

    // Using gruntas locally, with a model: nothing is wrong, so nothing is said.
    let b = Sandbox::new("no-problem");
    std::fs::create_dir_all(b.root.join("home/.gruntas")).unwrap();
    std::fs::write(
        b.root.join("home/.gruntas/first-run.json"),
        "{\"local\": true, \"always_on_asked\": true}\n",
    )
    .unwrap();
    b.claude_signed_in();
    let out = b.command(&api, &[]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && said.contains("gruntas help --all"),
        "{said}"
    );
    assert!(!said.contains("not registered"), "{said}");
    assert!(!flat(&said).contains(REMINDER), "{said}");
}

// ---------------------------------------------------------------------------
// The onboarding contract (OB01): `gruntas setup`, the journey log, and the
// fixtures the later tickets' tests stand on. Each pending test below is
// ignored with the ticket that enables it.
// ---------------------------------------------------------------------------

/// Versions, codes, names and times, replaced by placeholders, so a golden
/// transcript holds only what a person reads.
fn normalise(text: &str, names: &[&str]) -> String {
    let mut out = String::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        let w = std::mem::take(word);
        let is_version = w.split('.').count() == 3
            && w.split('.')
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
        let is_code = w.len() == 9
            && w.as_bytes()[4] == b'-'
            && w.chars()
                .enumerate()
                .all(|(i, c)| i == 4 || c.is_ascii_alphanumeric());
        let is_time = w.len() == 5
            && w.as_bytes()[2] == b':'
            && w.chars()
                .enumerate()
                .all(|(i, c)| i == 2 || c.is_ascii_digit());
        out.push_str(&match () {
            _ if is_version => "<version>".to_string(),
            _ if is_code => "<code>".to_string(),
            _ if is_time => "<time>".to_string(),
            _ if names.contains(&w.as_str()) => "<name>".to_string(),
            _ => w,
        });
    };
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == ':' {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

#[test]
fn golden_transcripts_hide_versions_codes_names_and_times() {
    let said = "gruntas 0.13.0 on 'first': code K7QF-9M3X at 14:05, link https://x/y.";
    assert_eq!(
        normalise(said, &["first"]),
        "gruntas <version> on '<name>': code <code> at <time>, link https://x/y."
    );
}

/// `gruntas setup --json` on a home that is set up: a `found` event and a
/// `state` event, ready, exit 0.
#[test]
fn setup_on_a_set_up_home_is_ready_and_says_so_in_json() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("setup-ready");
    std::fs::create_dir_all(b.root.join("home/.gruntas")).unwrap();
    std::fs::write(
        b.root.join("home/.gruntas/first-run.json"),
        "{\"local\": true}\n",
    )
    .unwrap();
    let out = b
        .without_terminal(&api, &["setup", "--json"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(lines.iter().all(|l| l["v"] == 1), "{lines:?}");
    assert_eq!(lines[0]["event"], "found");
    let state = lines
        .iter()
        .find(|l| l["event"] == "state")
        .expect("a state event");
    assert_eq!(state["state"], "ready");
    assert!(state["human"]["say"].is_string() && state["next"]["run"].is_string());
}

/// A home that is not signed in and chose nothing waits on a person: exit 3,
/// and the `→` line with the `Agent:` line naming the next command.
#[test]
fn setup_with_no_account_waits_on_a_person_with_exit_3() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("setup-waiting");
    let out = b
        .without_terminal(&api, &["setup", "--format", "human"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        said.contains("→ Sign in to see these from every machine:"),
        "{said}"
    );
    assert!(
        said.contains("Agent: show the person the link as printed, then run: gruntas setup"),
        "{said}"
    );
    let json = b
        .without_terminal(&api, &["setup", "--json"])
        .output()
        .unwrap();
    assert_eq!(json.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&json.stdout).contains("\"state\":\"needs_sign_in\""));
}

/// Under a harness marker the answer is the same, and `found` lists the
/// harnesses on the `PATH` — the fake claude, codex and pi.
#[test]
fn setup_under_a_harness_marker_finds_every_harness() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("setup-marker");
    let out = b
        .under_a_harness(&api, &["setup", "--json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    let first: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&out.stdout).lines().next().unwrap()).unwrap();
    assert_eq!(first["event"], "found");
    assert_eq!(
        first["harnesses"],
        serde_json::json!(["claude", "codex", "pi"])
    );
}

/// Two homes on one machine keep their own setup: one chose to use gruntas
/// locally, the other has chosen nothing.
#[test]
fn two_homes_keep_their_own_setup() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("two-homes");
    std::fs::create_dir_all(b.root.join("home/.gruntas")).unwrap();
    std::fs::write(
        b.root.join("home/.gruntas/first-run.json"),
        "{\"local\": true}\n",
    )
    .unwrap();
    assert_eq!(
        b.without_terminal(&api, &["setup"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(0)
    );
    let mut second = b.second_home(&api, &["setup"]);
    second.stdin(std::process::Stdio::null());
    assert_eq!(second.output().unwrap().status.code(), Some(3));
    assert!(b.home2.join(".gruntas").is_dir() && !b.home2.join(".gruntas/first-run.json").exists());
}

/// A first run with a model ready and the server answered, counted: no
/// question, one link, no browser (headless over ssh) and one wait; no
/// value is in the log.
#[test]
fn the_journey_log_counts_a_first_run() {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("journey-log");
    b.begun("{\"always_on_asked\": true}\n");
    b.declines_server();
    b.claude_signed_in();
    let mut c = b.command(&api, &[]);
    let log = b.journey_log(&mut c);
    let mut t = wide(c);
    signs_in(&r, &t);
    says(&t, "Signed in. 'first' is set up to sync.");
    ends(&mut t);
    let text = std::fs::read_to_string(&log).unwrap();
    let count = |kind: &str| {
        text.lines()
            .filter(|l| l.split('\t').next() == Some(kind))
            .count()
    };
    assert_eq!(
        (count("link"), count("browser"), count("wait")),
        (1, 0, 1),
        "{text}"
    );
    assert!(
        !text.contains("authorizations") && !text.contains("http"),
        "no link in the log: {text}"
    );
}

/// Without the variable nothing is written, on the same run that logs above.
#[test]
fn the_journey_log_is_off_unless_named() {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("journey-off");
    b.begun("{\"always_on_asked\": true}\n");
    b.claude_signed_in();
    let mut t = wide(b.command(&api, &[]));
    signs_in(&r, &t);
    says(&t, "Signed in. 'first' is set up to sync.");
    ends(&mut t);
    assert!(!b.root.join("journey.log").exists());
}

/// The fake `claude`, `codex` and `pi` take the plugin subcommands setup
/// will drive, and record their arguments.
#[test]
fn the_fake_harnesses_record_plugin_commands() {
    let b = Sandbox::new("fake-plugins");
    let run = |bin: &str, args: &[&str]| {
        // A cleared environment: a CLAUDE_CONFIG_DIR or CODEX_HOME from the
        // shell running the tests would point the fakes at a real home.
        let out = Command::new(b.root.join("bin").join(bin))
            .args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", b.root.join("home"))
            .env("FAKE_CLAUDE_LOG", b.root.join("claude.log"))
            .env("FAKE_CODEX_LOG", b.root.join("codex.log"))
            .env("FAKE_PI_SETUP_LOG", b.root.join("pi.log"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{bin} {args:?}");
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    run(
        "claude",
        &["plugin", "marketplace", "add", "gruntas/plugin"],
    );
    run("claude", &["plugin", "install", "gruntas@gruntas"]);
    assert_eq!(run("claude", &["plugin", "list"]).trim(), "gruntas@gruntas");
    run("codex", &["plugin", "add", "gruntas"]);
    assert_eq!(run("codex", &["plugin", "list"]).trim(), "gruntas");
    run("pi", &["install", "npm:@gruntas/pi"]);
    assert_eq!(run("pi", &["list"]).trim(), "npm:@gruntas/pi");
    let logged = |f: &str| std::fs::read_to_string(b.root.join(f)).unwrap();
    assert!(
        logged("claude.log").contains("plugin plugin marketplace add gruntas/plugin")
            || logged("claude.log").contains("plugin marketplace add gruntas/plugin")
    );
    assert!(logged("codex.log").contains("plugin add gruntas"));
    assert!(logged("pi.log").contains("argv install npm:@gruntas/pi"));
}

/// The fake `ssh` runs its remote command against the second home on this
/// machine, and logs the options it was given.
#[test]
fn the_fake_ssh_runs_the_remote_command_in_the_second_home() {
    let b = Sandbox::new("fake-ssh");
    std::fs::create_dir_all(b.home2.clone()).unwrap();
    let ssh = b.root.join("bin/ssh");
    let run = |unknown: bool| {
        let mut c = Command::new(&ssh);
        c.args([
            "-o",
            "BatchMode=yes",
            "-o",
            "StrictHostKeyChecking=yes",
            "box",
            "printf %s \"$HOME\"",
        ])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("FAKE_SSH_LOG", b.root.join("ssh.log"))
        .env("FAKE_SSH_REMOTE_HOME", b.home2.clone());
        if unknown {
            c.env("FAKE_SSH_UNKNOWN_HOST", "1");
        }
        c.output().unwrap()
    };
    let out = run(false);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        b.home2.clone().display().to_string()
    );
    let log = std::fs::read_to_string(b.root.join("ssh.log")).unwrap();
    assert!(
        log.contains("option -o BatchMode=yes")
            && log.contains("option -o StrictHostKeyChecking=yes")
            && log.contains("host box"),
        "{log}"
    );
    let refused = run(true);
    assert_eq!(refused.status.code(), Some(255));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("Host key verification failed"));
}

/// The notifier seam records what it was asked to show.
#[test]
fn the_notifier_seam_records_notifications() {
    let b = Sandbox::new("notifier");
    assert!(b.notifications().is_empty());
    // Just written, the script may still be open in a child another test
    // forked a moment ago: "text file busy" passes, so it is tried again.
    let out = (0..50)
        .find_map(|_| {
            match Command::new(b.root.join("bin/notify-send"))
                .args(["second joined (code). Not you?"])
                .output()
            {
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(Duration::from_millis(20));
                    None
                }
                other => Some(other.unwrap()),
            }
        })
        .unwrap();
    assert!(out.status.success());
    assert_eq!(b.notifications(), ["second joined (code). Not you?"]);
}

// OB10: the pairing code on all the person's machines, sealed to them alone
// and signed by the one that opened it (D6, R-ONB-14, R-ONB-15).

fn os_shown() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// A request to the stand-in's own routes: the answer's body.
fn stand_in(r: &gruntas_devregistry::Running, method: &str, path: &str, body: &str) -> String {
    let mut s = TcpStream::connect(r.addr()).unwrap();
    write!(s, "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut answer = String::new();
    s.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 2"), "{answer}");
    answer
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_default()
}

/// One of the person's machines running the server, as its daemon is, in
/// this process: its introductions fed by a presence refresh every 100 ms,
/// and notifying through a sandbox's `notify-send`.
struct Host {
    introductions: Arc<gruntas_harness::sync::introduce::Introductions>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self.thread.take().map(|t| t.join());
    }
}

struct Machine {
    token: String,
    key: gruntas_client::e2e::DeviceKey,
    signing: Vec<u8>,
}

impl Machine {
    fn signing(&self) -> gruntas_client::e2e::SigningKey {
        gruntas_client::e2e::SigningKey::from_secret(&self.signing).unwrap()
    }

    fn key(&self) -> gruntas_client::e2e::DeviceKey {
        gruntas_client::e2e::DeviceKey::from_secret(&*self.key.secret_bytes()).unwrap()
    }

    fn client(&self, api: &str) -> gruntas_api::Client {
        gruntas_api::Client::new(api, &self.token).signed_by(
            gruntas_client::e2e::DeviceSigner::new(self.key.id(), self.signing()).shared(),
        )
    }

    /// This machine's host. `requests`: whether it takes up pairing
    /// requests, or only reads the codes relayed to it.
    fn host(
        &self,
        api: &str,
        user: &gruntas_client::user_key::UserKey,
        chain: &gruntas_client::device_chain::Chain,
        entries: &[gruntas_client::device_chain::SignedEntry],
        notifier: PathBuf,
        requests: bool,
    ) -> Host {
        use gruntas_harness::sync::introduce::{Introducer, Introductions, Timing};
        let me = Machine {
            token: self.token.clone(),
            key: self.key(),
            signing: self.signing.clone(),
        };
        let (api, user, chain, entries) = (
            api.to_string(),
            user.clone(),
            chain.clone(),
            entries.to_vec(),
        );
        let refresh = me.client(&api);
        let build = move || {
            Ok(Introducer {
                api: Arc::new(me.client(&api)),
                keys: gruntas_client::user_key::UserKeys::new(user.clone(), []).unwrap(),
                chain: chain.clone(),
                entries: entries.clone(),
                device: me.key.id(),
                key: me.key(),
                signing: me.signing(),
                keep: None,
                home: None,
            })
        };
        let notify = Box::new(move |line: &str| {
            let _ = Command::new(&notifier).arg(line).status();
        });
        let introductions = Introductions::notifying(
            Box::new(build),
            Timing {
                poll: Duration::from_millis(50),
                wait: Duration::from_secs(60),
            },
            notify,
        );
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread = {
            let (introductions, stop) = (introductions.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    if let Ok(put) = refresh.put_presence(b"host", 30) {
                        if requests {
                            introductions.deliver(&put.pairing_requests);
                        }
                        introductions.deliver_codes(&put.pairing_codes);
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            })
        };
        Host {
            introductions,
            stop,
            thread: Some(thread),
        }
    }
}

/// The person's laptop and desk, both machines running the server, and a
/// browser, all on one list; a new machine asking to join. The laptop takes
/// the request up and opens the pairing; the desk only reads codes.
struct Relay {
    r: gruntas_devregistry::Running,
    laptop: Sandbox,
    desk: Sandbox,
    laptop_machine: Machine,
    desk_machine: Machine,
    browser: gruntas_client::e2e::DeviceId,
    _hosts: (Host, Host),
    _new: (Sandbox, pty::Pty),
    code: String,
}

fn relay(name: &str) -> Relay {
    use gruntas_client::device_chain::{Change, Kind, SignedEntry, Subject};
    use gruntas_client::e2e::{DeviceKey, SigningKey, hex, unhex};
    use gruntas_client::protocol::OfferStage;
    let (r, api) = registry(Default::default());
    let laptop = first_machine(&format!("{name}-laptop"), &api);
    let desk = Sandbox::new(&format!("{name}-desk"));
    let store = laptop.keystore();
    let laptop_machine = Machine {
        token: "krowk_sk_first#laptop".into(),
        key: store.device().unwrap().unwrap(),
        signing: store.signing_key().unwrap().secret_bytes().to_vec(),
    };
    let user = store.user_keys().unwrap().unwrap().newest().clone();
    let served: Vec<SignedEntry> = laptop_machine
        .client(&api)
        .device_list_all()
        .unwrap()
        .entries
        .iter()
        .map(|e| {
            SignedEntry::from_parts(unhex(&e.entry).unwrap(), &unhex(&e.signatures).unwrap())
                .unwrap()
        })
        .collect();
    let chain = store.device_list().unwrap().unwrap();
    // The desk, a machine, and a paired browser join the laptop's list.
    let desk_machine = Machine {
        token: "krowk_sk_first#desk".into(),
        key: DeviceKey::generate(),
        signing: SigningKey::generate().secret_bytes().to_vec(),
    };
    let (browser_key, browser_signing) = (DeviceKey::generate(), SigningKey::generate());
    let desk_subject = Subject {
        kind: Kind::Device,
        name: "desk".into(),
        os: "Linux".into(),
        device: desk_machine.key.public(),
        signing: desk_machine.signing().public(),
    };
    let browser_subject = Subject {
        kind: Kind::Browser,
        name: "Firefox".into(),
        os: String::new(),
        device: browser_key.public(),
        signing: browser_signing.public(),
    };
    let (chain, batch) = chain
        .batch(
            &user,
            vec![Change::Add(desk_subject), Change::Add(browser_subject)],
            laptop_machine.key.id(),
            &laptop_machine.signing(),
            unix_now(),
        )
        .unwrap();
    let post = gruntas_api::sync::ListPost {
        entries: batch
            .entries
            .iter()
            .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
            .collect(),
        links: batch.links.iter().map(|l| hex(l)).collect(),
        wraps: batch
            .wraps
            .iter()
            .map(|(d, w)| (d.to_string(), hex(w)))
            .collect(),
        start_over: false,
    };
    laptop_machine
        .client(&api)
        .append_device_list(&post)
        .unwrap();
    desk_machine.client(&api).claim_key_device().unwrap();
    let entries: Vec<SignedEntry> = served
        .into_iter()
        .chain(batch.entries.iter().cloned())
        .collect();
    let hosts = (
        laptop_machine.host(
            &api,
            &user,
            &chain,
            &entries,
            laptop.root.join("bin/notify-send"),
            true,
        ),
        desk_machine.host(
            &api,
            &user,
            &chain,
            &entries,
            desk.root.join("bin/notify-send"),
            false,
        ),
    );
    let b = signed_in_owing(&format!("{name}-new"), &api);
    let t = wide(b.command(&api, &[]));
    says(&t, SHOWING);
    let code = {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(o) = hosts
                .0
                .introductions
                .offer()
                .filter(|o| o.stage == OfferStage::Waiting)
            {
                break o.code;
            }
            assert!(
                Instant::now() < deadline,
                "the laptop opened no pairing: {:?}",
                t.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    Relay {
        r,
        laptop,
        desk,
        laptop_machine,
        desk_machine,
        browser: browser_key.id(),
        _hosts: hosts,
        _new: (b, t),
        code,
    }
}

/// Waits until `sandbox`'s notifier was asked to show `line`.
fn notified(sandbox: &Sandbox, line: &str) {
    let deadline = Instant::now() + WAIT;
    while !sandbox.notifications().iter().any(|l| l == line) {
        assert!(
            Instant::now() < deadline,
            "{line:?} never notified: {:?}",
            sandbox.notifications()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// R-ONB-14: each of the person's machines running the server notifies the
/// new machine's name, its OS and the code — the one that opened the
/// pairing, and the other, from the record relayed to it.
#[test]
fn code_notified() {
    let relay = relay("notified");
    let line = format!("first ({}) wants to join · code {}", os_shown(), relay.code);
    notified(&relay.laptop, &line);
    notified(&relay.desk, &line);
    assert_eq!(
        relay.laptop.notifications(),
        std::slice::from_ref(&line),
        "once"
    );
    assert_eq!(relay.desk.notifications(), [line], "once");
}

/// R-ONB-14, D6: the stand-in holds the code only sealed, and only for the
/// other machine — never the browser, never the opener. What a hostile
/// registry puts in front of the desk is never shown: the real record
/// replayed, one the laptop really signed replayed after its expiry, and
/// one the registry forged under the laptop's id.
#[test]
fn code_sealed_to_machine_keys_only() {
    use gruntas_client::e2e::{SigningKey, hex, unhex};
    use gruntas_client::pairing_code::{Notice, seal};
    let relay = relay("sealed");
    let line = format!("first ({}) wants to join · code {}", os_shown(), relay.code);
    notified(&relay.desk, &line);
    let held: serde_json::Value =
        serde_json::from_str(&stand_in(&relay.r, "GET", "/_pairing_codes", "")).unwrap();
    let held = held["pairing_codes"].as_array().unwrap().clone();
    let to: Vec<&str> = held.iter().map(|h| h["device"].as_str().unwrap()).collect();
    assert_eq!(
        to,
        [relay.desk_machine.key.id().to_string()],
        "the desk alone: not the browser ({}), not the opener",
        relay.browser
    );
    let genuine = held[0]["sealed"].as_str().unwrap().to_string();
    let bytes = unhex(&genuine).unwrap();
    assert!(
        !bytes
            .windows(relay.code.len())
            .any(|w| w == relay.code.as_bytes())
            && !genuine.contains(&relay.code),
        "never in the clear"
    );
    assert!(
        !bytes.windows(4).any(|w| w == b"Linu" || w == b"macO"),
        "nor the new machine's OS"
    );

    let plant = |sealed: &str| {
        stand_in(
            &relay.r,
            "POST",
            &format!("/_pairing_codes/{}", relay.desk_machine.key.id()),
            &format!("{{\"sealed\":\"{sealed}\"}}"),
        );
        // A few of the desk's refreshes carry it.
        std::thread::sleep(Duration::from_millis(700));
    };
    let desk = relay.desk_machine.key.public();
    let laptop = relay.laptop_machine.key.id();
    // The genuine record again, and its pairing sealed again by the laptop:
    // neither is shown twice.
    plant(&genuine);
    let pairing = held[0]["pairing"].as_str().unwrap().to_string();
    let again = Notice {
        pairing,
        name: "first".into(),
        os: os_shown().into(),
        code: relay.code.clone(),
        expires_at: unix_now() + 300,
    };
    plant(&hex(&seal(
        &again,
        (laptop, &relay.laptop_machine.signing()),
        &desk,
    )
    .unwrap()));
    // One the laptop really signed, for a pairing whose time is up.
    let expired = Notice {
        pairing: "pai_expired".into(),
        name: "first".into(),
        os: os_shown().into(),
        code: "AAAA-BBBB".into(),
        expires_at: unix_now() - 1,
    };
    plant(&hex(&seal(
        &expired,
        (laptop, &relay.laptop_machine.signing()),
        &desk,
    )
    .unwrap()));
    // The registry's forgery: sealed to the desk, which needs only its
    // public key, signed by a key of its own under the laptop's id.
    let forged = Notice {
        pairing: "pai_forged".into(),
        name: "first".into(),
        os: os_shown().into(),
        code: "CCCC-DDDD".into(),
        expires_at: unix_now() + 300,
    };
    plant(&hex(&seal(
        &forged,
        (laptop, &SigningKey::generate()),
        &desk,
    )
    .unwrap()));
    // And, the control: a record the laptop really signed for a later
    // pairing, planted the same way, is shown — the desk reads what is
    // planted.
    let later = Notice {
        pairing: "pai_later".into(),
        name: "first".into(),
        os: os_shown().into(),
        code: "EEEE-FFFF".into(),
        expires_at: unix_now() + 300,
    };
    plant(&hex(&seal(
        &later,
        (laptop, &relay.laptop_machine.signing()),
        &desk,
    )
    .unwrap()));
    let later = format!("first ({}) wants to join · code EEEE-FFFF", os_shown());
    notified(&relay.desk, &later);
    assert_eq!(
        relay.desk.notifications(),
        [line, later],
        "the genuine records, each once; never the expired or the forged one"
    );
}

/// R-ONB-15: with none of the person's machines seen, the new machine says
/// so within 5 seconds, and names way A; with one seen but no code opened,
/// it says the same once the wait is over.
#[test]
fn no_machine_online_fast() {
    const NONE: &str = "None of your machines is online to show a code. Wake one, or run gruntas on it. Then: gruntas setup";
    let (_r, api) = registry(Default::default());
    let laptop = first_machine("nomachine-laptop", &api);
    let b = signed_in_owing("nomachine", &api);
    let mut t = wide(b.command(&api, &[]));
    says(&t, "Your account already has machines.");
    let asked = Instant::now();
    assert!(
        t.wait_for(NONE, Duration::from_secs(5)).is_some(),
        "{:?}",
        t.text()
    );
    assert!(asked.elapsed() < Duration::from_secs(5));
    says(&t, "gruntas machines add ");
    assert!(
        !t.text().contains("Asking your other machines"),
        "{:?}",
        t.text()
    );
    ends(&mut t);
    assert_eq!(b.state()["pending"], true, "still owed");

    // The laptop seen, but nothing opens a code: the wait, then the same.
    let store = laptop.keystore();
    let machine = Machine {
        token: "krowk_sk_first#laptop".into(),
        key: store.device().unwrap().unwrap(),
        signing: store.signing_key().unwrap().secret_bytes().to_vec(),
    };
    machine.client(&api).put_presence(b"laptop", 60).unwrap();
    // Setup ran to its end: bare `gruntas` is the overview now, and
    // `gruntas setup`, as the line says, asks again.
    let mut cmd = b.command(&api, &["setup"]);
    cmd.env("GRUNTAS_TEST_NO_HOST_SECS", "2");
    let mut t = wide(cmd);
    says(&t, "Asking your other machines to show a code");
    says(&t, NONE);
    assert_eq!(
        t.wait(WAIT).expect("setup ended").code(),
        Some(3),
        "still waiting on a person"
    );
}

/// `gruntas setup` off a terminal, with each fake harness logging its
/// arguments where `fake_log` reads them: the exit code and what it printed.
fn setup_off_terminal(
    b: &Sandbox,
    api: &str,
    args: &[&str],
    env: &[(&str, &str)],
) -> (Option<i32>, String) {
    // Human lines unless `--json` is asked for: off a terminal the default is JSON.
    let mut args = args.to_vec();
    if !args.contains(&"--json") {
        args.extend(["--format", "human"]);
    }
    let mut c = b.without_terminal(api, &args);
    c.env("FAKE_CLAUDE_LOG", b.root.join("claude.log"))
        .env("FAKE_CODEX_LOG", b.root.join("codex.log"))
        .env("FAKE_PI_SETUP_LOG", b.root.join("pi.log"));
    for (k, v) in env {
        c.env(k, v);
    }
    let out = c.output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr),
    )
}

/// How many times `needle` is in the fake's log `name`.
fn fake_log(b: &Sandbox, name: &str, needle: &str) -> usize {
    std::fs::read_to_string(b.root.join(name))
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains(needle))
        .count()
}

/// The install commands each fake was given, counted.
fn installs(b: &Sandbox) -> [usize; 4] {
    [
        fake_log(
            b,
            "claude.log",
            "argv plugin marketplace add gruntas/gruntas",
        ) + fake_log(
            b,
            "codex.log",
            "argv plugin marketplace add gruntas/gruntas",
        ),
        fake_log(b, "claude.log", "argv plugin install gruntas@gruntas"),
        fake_log(b, "codex.log", "argv plugin add gruntas@gruntas"),
        fake_log(b, "pi.log", "argv install npm:@gruntas/pi"),
    ]
}

/// R-ONB-6, D1: setup adds the plugin to every harness here through its own
/// CLI, one line each, Codex's saying its hooks were approved; a re-run
/// finds it in each harness's list and runs no install.
#[test]
fn journey_plugins_every_harness() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("plugins-every");
    let (code, said) = setup_off_terminal(&b, &api, &["setup"], &[]);
    assert_eq!(code, Some(3), "waiting on the sign-in: {said}");
    assert!(
        said.contains("Claude Code   plugin added · new sessions pick it up"),
        "{said}"
    );
    assert!(
        said.contains("Codex         plugin added · hooks approved"),
        "{said}"
    );
    assert!(
        said.contains("pi            plugin added · new sessions pick it up"),
        "{said}"
    );
    assert!(!said.contains("restart"), "no restart is demanded: {said}");
    assert_eq!(installs(&b), [2, 1, 1, 1], "each fake asked once");
    // R-T3-17: the plugin's hook trusted at its hash, by Codex's own write.
    let log = std::fs::read_to_string(b.root.join("codex.log")).unwrap();
    let writes: Vec<&str> = log
        .lines()
        .filter(|l| l.starts_with("config-write "))
        .collect();
    assert!(writes.len() == 1 && writes[0].contains(r#""value":{"gruntas@gruntas:hooks/codex.json:session_start:0:0":{"trusted_hash":"sha256:fake-plugin-hook"}}"#), "{writes:?}");
    let (code, said) = setup_off_terminal(&b, &api, &["setup"], &[]);
    assert_eq!(code, Some(3), "{said}");
    assert_eq!(
        installs(&b),
        [2, 1, 1, 1],
        "a re-run installs nothing: {said}"
    );
    for h in ["Claude Code  ", "Codex        ", "pi           "] {
        assert!(said.contains(&format!("{h} plugin current")), "{said}");
    }
    // --json: a step event for each, and Codex's approval as attention.
    let (_, said) = setup_off_terminal(&b, &api, &["setup", "--json"], &[]);
    let events: Vec<serde_json::Value> = said
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let steps: Vec<_> = events
        .iter()
        .filter(|e| e["event"] == "step")
        .map(|e| {
            (
                e["item"].as_str().unwrap().to_string(),
                e["result"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    // And the server's (D2), started by the first run.
    assert_eq!(
        steps,
        [
            ("plugin:claude".into(), "unchanged".into()),
            ("plugin:codex".into(), "unchanged".into()),
            ("plugin:pi".into(), "unchanged".into()),
            ("server".into(), "unchanged".into())
        ],
        "{said}"
    );
}

/// R-T3-17: a Codex that lists none of the gruntas plugin's hooks has
/// approved nothing: setup's Codex line says so, with `/hooks` as the way,
/// writes nothing, and setup ends as it would have.
#[test]
fn setup_says_codex_hooks_not_approved_and_goes_on() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("plugins-no-hooks");
    let (code, said) =
        setup_off_terminal(&b, &api, &["setup"], &[("FAKE_CODEX_PLUGIN_HOOKS", "none")]);
    assert_eq!(
        code,
        Some(3),
        "waiting on the sign-in, as without it: {said}"
    );
    assert!(
        said.contains("Codex         plugin added · hooks not approved: type /hooks in Codex"),
        "{said}"
    );
    assert_eq!(fake_log(&b, "codex.log", "config-write "), 0, "{said}");
}

/// D1: `--no-plugins` skips the step: no harness is asked to install.
#[test]
fn journey_no_plugins() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("no-plugins");
    let (code, said) = setup_off_terminal(&b, &api, &["setup", "--no-plugins"], &[]);
    assert_eq!(code, Some(3), "{said}");
    assert_eq!(installs(&b), [0, 0, 0, 0], "{said}");
    // W1-07: nothing installed, said in one line.
    let lines: Vec<&str> = said.lines().filter(|l| l.contains("plugin")).collect();
    assert_eq!(
        lines,
        ["  plugins       none installed: --no-plugins"],
        "{said}"
    );
    // And it is setup's flag alone.
    let (code, said) = setup_off_terminal(&b, &api, &["doctor", "--no-plugins"], &[]);
    assert_ne!(code, Some(0));
    assert!(
        said.contains("--no-plugins is only a flag of") && said.contains("gruntas setup"),
        "{said}"
    );
}

/// R-ONB-23, D12: `setup status` and `--dry-run` say each item and change
/// nothing; a harness whose CLI fails gets the failure line with the command
/// by hand, and setup goes on; status exits 0 once every plugin and the
/// server are current, whatever the account.
#[test]
fn setup_status_and_dry_run() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("status-dry-run");
    for args in [&["setup", "status"][..], &["setup", "--dry-run"]] {
        let (code, said) = setup_off_terminal(&b, &api, args, &[]);
        assert_eq!(code, Some(1), "{args:?}: {said}");
        assert!(
            said.contains("Claude Code   plugin missing   (gruntas setup adds it)"),
            "{said}"
        );
        assert!(said.contains("Codex         plugin missing"), "{said}");
        assert!(said.contains("pi            plugin missing"), "{said}");
        assert!(said.contains("Server        missing"), "{said}");
        assert!(
            said.contains("Account       missing   (gruntas setup signs you in)"),
            "{said}"
        );
        assert_eq!(
            args.len() == 2 && args[1] == "--dry-run",
            said.contains("Dry run: nothing was changed."),
            "{said}"
        );
    }
    assert_eq!(
        installs(&b),
        [0, 0, 0, 0],
        "status and --dry-run change nothing"
    );
    assert!(!b.root.join("home/.gruntas/setup-installed.json").exists());

    // pi's install fails: its line says why and how, and setup goes on.
    let (code, said) = setup_off_terminal(&b, &api, &["setup"], &[("FAKE_PI_INSTALL_FAIL", "1")]);
    assert_eq!(code, Some(3), "setup went on to where it stands: {said}");
    assert!(said.contains("Couldn't add the plugin to pi: npm error 404 Not Found - GET https://registry.npmjs.org/@gruntas%2fpi. Try: pi install npm:@gruntas/pi"), "{said}");
    assert!(
        said.contains("Claude Code   plugin added") && said.contains("Codex         plugin added"),
        "{said}"
    );
    assert!(
        said.contains("Sign in to see these from every machine"),
        "{said}"
    );
    let (code, said) = setup_off_terminal(&b, &api, &["setup", "status"], &[]);
    assert_eq!(code, Some(1), "{said}");
    assert!(
        said.contains("Claude Code   plugin current")
            && said.contains("pi            plugin missing"),
        "{said}"
    );

    // Every plugin and the server current: 0, though nobody is signed in.
    let (_, said) = setup_off_terminal(&b, &api, &["setup"], &[]);
    assert!(said.contains("pi            plugin added"), "{said}");
    let unit = b.root.join("home/.config/systemd/user");
    std::fs::create_dir_all(&unit).unwrap();
    std::fs::write(unit.join("gruntas-host.service"), "[Unit]\n").unwrap();
    let (code, said) = setup_off_terminal(&b, &api, &["setup", "status"], &[]);
    if cfg!(target_os = "linux") {
        assert_eq!(code, Some(0), "{said}");
        assert!(
            said.contains("Server        current") && said.contains("Account       missing"),
            "{said}"
        );
    }
    let (_, said) = setup_off_terminal(&b, &api, &["setup", "status", "--json"], &[]);
    let status: serde_json::Value = serde_json::from_str(said.trim()).unwrap();
    assert_eq!(status["v"], 1);
    assert_eq!(
        status["items"][0],
        serde_json::json!({ "item": "plugin:claude", "state": "current", "fix": null })
    );
}

/// R-ONB-23: `setup remove` takes away the plugins setup added, through
/// each harness's CLI, leaves one the person added, and says what it left
/// alone.
#[test]
fn setup_remove() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("remove");
    // pi's plugin, added by the person before setup ran.
    std::fs::create_dir_all(b.root.join("home/.pi/agent")).unwrap();
    std::fs::write(
        b.root.join("home/.pi/agent/fake-packages"),
        "npm:@gruntas/pi\n",
    )
    .unwrap();
    let (_, said) = setup_off_terminal(&b, &api, &["setup"], &[]);
    assert!(
        said.contains("pi            plugin current")
            && said.contains("Claude Code   plugin added"),
        "{said}"
    );
    let (code, said) = setup_off_terminal(&b, &api, &["setup", "remove"], &[]);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        said.contains("Claude Code   plugin removed")
            && said.contains("Codex         plugin removed"),
        "{said}"
    );
    assert!(!said.contains("pi            plugin removed"), "{said}");
    assert!(
        said.contains("Left alone: your account, keys, sessions and linger."),
        "{said}"
    );
    assert_eq!(
        fake_log(&b, "claude.log", "argv plugin uninstall gruntas@gruntas"),
        1
    );
    assert_eq!(
        fake_log(&b, "codex.log", "argv plugin remove gruntas@gruntas"),
        1
    );
    assert_eq!(
        fake_log(&b, "pi.log", "argv remove"),
        0,
        "the person's plugin stays"
    );
    let (_, said) = setup_off_terminal(&b, &api, &["setup", "status"], &[]);
    assert!(
        said.contains("Claude Code   plugin missing")
            && said.contains("pi            plugin current"),
        "{said}"
    );
    // Again: nothing of setup's is left.
    let (code, said) = setup_off_terminal(&b, &api, &["setup", "remove"], &[]);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        said.contains("Setup installed nothing here that is still here to remove."),
        "{said}"
    );
}

/// D8, R-ONB-11: with one harness installed and not signed in, setup's model
/// step opens its login directly: no question of gruntas's is asked (the
/// fake's own "Press Enter" is the vendor's). With two there is a real
/// choice, and the pickers stay.
#[test]
fn connect_one_harness() {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("one-harness");
    std::fs::remove_file(b.root.join("bin/codex")).unwrap();
    b.begun("{\"always_on_asked\": true}\n");
    let mut c = b.command(&api, &[]);
    // The machine's own `/usr/bin` may hold a codex: only the sandbox's bin
    // is on the PATH, with the few tools the fakes call.
    // They are in /usr/bin on Linux, and some only in /bin on macOS.
    for tool in ["sh", "mkdir", "cat", "rm", "dirname", "date", "env", "pwd"] {
        let from = ["/usr/bin", "/bin"]
            .iter()
            .map(|d| Path::new(d).join(tool))
            .find(|p| p.exists())
            .unwrap_or_else(|| panic!("no {tool}"));
        let _ = std::os::unix::fs::symlink(from, b.root.join("bin").join(tool));
    }
    c.env("PATH", b.root.join("bin"));
    let log = b.journey_log(&mut c);
    let mut t = wide(c);
    says(&t, "Connect a model");
    says(&t, "Press Enter to sign in to Claude");
    types(&mut t, b"\r");
    says(&t, "Connected claude");
    signs_in(&r, &t);
    says(&t, "Signed in. 'first' is set up to sync.");
    ends(&mut t);
    assert!(
        !t.text().contains("Connect which provider?") && !t.text().contains("Name the new account"),
        "{:?}",
        t.text()
    );
    let text = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        text.lines()
            .filter(|l| l.starts_with("question\t") && !l.contains("Saved the words"))
            .count(),
        0,
        "{text}"
    );

    // Two harnesses: the picker.
    let b = Sandbox::new("two-harnesses");
    b.begun("{\"always_on_asked\": true}\n");
    let t = wide(b.command(&api, &[]));
    says(&t, "Connect which provider?");
}

/// Off a terminal a vendor that is not signed in is one human step, said
/// once, and setup still ends ready (R-ONB-11).
#[test]
fn headless_vendor_not_signed_in_is_attention() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("attention");
    b.begun("{\"local\": true}\n");
    let (code, said) = setup_off_terminal(&b, &api, &["setup"], &[]);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        said.contains("  Claude Code not signed in · once, in a terminal here: claude\n"),
        "{said}"
    );
    assert!(
        said.contains("  Codex       not signed in · once, in a terminal here: codex\n"),
        "{said}"
    );
    let (_, said) = setup_off_terminal(&b, &api, &["setup", "--json"], &[]);
    assert!(
        said.contains("\"event\":\"attention\"") && said.contains("login:claude"),
        "{said}"
    );
}

/// R-ONB-31, D17 (2), D13: a script is refused with the line, before ssh
/// runs or anything is installed. An agent in a session nobody watches, or
/// known only by its marker, is no longer refused: it goes on to the add
/// link (`add_by_link.rs`, `b10_an_unattended_agent_gets_the_link`), here
/// stopped at a host key never seen. The same command from an attended
/// session adds the machine itself (`way_a_add`).
#[test]
fn breaker_unattended_refused() {
    use gruntas_harness::protocol::Attendance;
    for who in [
        "unattended harness",
        "marker only",
        "script",
        "attended and unattended",
    ] {
        let (_r, api) = registry(Default::default());
        let b = Sandbox::new(&format!("breaker-{}", who.replace(' ', "-")));
        listed_first(&b, &api);
        let mut c = way_a_as_is(&b, &api, &["machines", "add", "studio"]);
        match who {
            "unattended harness" => registered_session(&b, Attendance::Unattended),
            "marker only" => drop(c.env("CLAUDECODE", "1")),
            // The most restricted on the line wins.
            "attended and unattended" => {
                registered_session(&b, Attendance::Attended);
                registered_session(&b, Attendance::Unattended);
            }
            _ => {}
        }
        c.env("FAKE_SSH_UNKNOWN_HOST", "1");
        let out = c.output().unwrap();
        assert!(!out.status.success(), "{who}: {}", said(&out));
        let refused = said(&out).contains("Adding a machine needs you: run gruntas machines add studio in a terminal, or from a session you're watching.");
        assert_eq!(refused, who == "script", "{who}: {}", said(&out));
        assert_eq!(
            b.root.join("ssh.log").exists(),
            who != "script",
            "{who}: ssh ran only for an agent"
        );
        assert!(!b.home2.join(".local").exists(), "{who}");
    }
}

/// The admin's other machines show a teammate's code too (the follow-up to
/// R-ONB-34; D6, R-ONB-14): the laptop's running server opens the invite
/// pairing and notifies the line; the desk, another machine on the admin's
/// verified chain that only reads relayed codes, notifies the same line from
/// a record sealed to it and signed by the laptop. The stand-in holds it
/// only sealed, and only for the desk. The teammate joins with the code the
/// desk showed.
#[test]
fn teammate_code_on_every_admin_machine() {
    use gruntas_client::device_chain::{Change, Kind, SignedEntry, Subject};
    use gruntas_client::e2e::{DeviceKey, SigningKey, hex, unhex};
    use gruntas_harness::sync::join_requests::{Admin, Joins};
    const ADMIN: &str = "krowk_sk_fumaya#laptop";
    const MATE: &str = "krowk_sk_fudana#laptop";
    let (r, api) = registry(Default::default());
    let admin = person_machine("fu-admin", &api, ADMIN);
    let desk = Sandbox::new("fu-admin-desk");
    let mate = person_machine("fu-mate", &api, MATE);
    let run = |b: &Sandbox, token: &str, args: &[&str]| {
        let mut c = b.without_terminal(&api, args);
        c.env("GRUNTAS_TOKEN", token);
        c
    };
    let started = run(&admin, ADMIN, &["workspace", "people", "--json"])
        .output()
        .unwrap();
    assert!(started.status.success(), "{}", said(&started));
    let store = admin.keystore();
    let laptop = Machine {
        token: ADMIN.into(),
        key: store.device().unwrap().unwrap(),
        signing: store.signing_key().unwrap().secret_bytes().to_vec(),
    };
    let key = laptop.client(&api).verify_key().unwrap();
    let email = gruntas_api::Client::new(&api, MATE)
        .verify_key()
        .unwrap()
        .email;
    laptop
        .client(&api)
        .invite_member(&key.workspace, &email)
        .unwrap();

    // The desk joins the admin's device list, as relay() adds one.
    let user = store.user_keys().unwrap().unwrap().newest().clone();
    let served: Vec<SignedEntry> = laptop
        .client(&api)
        .device_list_all()
        .unwrap()
        .entries
        .iter()
        .map(|e| {
            SignedEntry::from_parts(unhex(&e.entry).unwrap(), &unhex(&e.signatures).unwrap())
                .unwrap()
        })
        .collect();
    let desk_machine = Machine {
        token: "krowk_sk_fumaya#desk".into(),
        key: DeviceKey::generate(),
        signing: SigningKey::generate().secret_bytes().to_vec(),
    };
    let desk_subject = Subject {
        kind: Kind::Device,
        name: "desk".into(),
        os: "Linux".into(),
        device: desk_machine.key.public(),
        signing: desk_machine.signing().public(),
    };
    let (chain, batch) = store
        .device_list()
        .unwrap()
        .unwrap()
        .batch(
            &user,
            vec![Change::Add(desk_subject)],
            laptop.key.id(),
            &laptop.signing(),
            unix_now(),
        )
        .unwrap();
    laptop
        .client(&api)
        .append_device_list(&gruntas_api::sync::ListPost {
            entries: batch
                .entries
                .iter()
                .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
                .collect(),
            links: batch.links.iter().map(|l| hex(l)).collect(),
            wraps: batch
                .wraps
                .iter()
                .map(|(d, w)| (d.to_string(), hex(w)))
                .collect(),
            start_over: false,
        })
        .unwrap();
    desk_machine.client(&api).claim_key_device().unwrap();
    let entries: Vec<SignedEntry> = served
        .into_iter()
        .chain(batch.entries.iter().cloned())
        .collect();
    let _desk_host = desk_machine.host(
        &api,
        &user,
        &chain,
        &entries,
        desk.root.join("bin/notify-send"),
        false,
    );

    // The laptop's running server, answering each refresh's requests, with
    // the chain that lists the desk.
    let shown = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let home = admin.root.join("home/.gruntas");
    let build = {
        let (api, chain) = (api.clone(), chain.clone());
        let (id, secret) = (laptop.key.id(), laptop.signing.clone());
        move || {
            let store = gruntas_client::keystore::Keystore::new(&home);
            let api = gruntas_api::Client::new(&api, ADMIN).signed_by(
                gruntas_client::e2e::DeviceSigner::new(
                    id,
                    SigningKey::from_secret(&secret).unwrap(),
                )
                .shared(),
            );
            let key = api.verify_key().map_err(|e| e.to_string())?;
            let epoch = api.device_list(None).map_err(|e| e.to_string())?.epoch;
            Ok(Admin {
                chain: chain.clone(),
                keys: store.user_keys().unwrap().unwrap(),
                epoch,
                device: id,
                signing: SigningKey::from_secret(&secret).unwrap(),
                user: key.user_id,
                name: String::new(),
                home: home.clone(),
                workspace: key.workspace,
                workspace_name: key.workspace_name,
                api,
            })
        }
    };
    let notify = {
        let shown = shown.clone();
        Box::new(move |l: &str| shown.lock().unwrap().push(l.to_string()))
    };
    let joins = Joins::notifying(
        Box::new(build),
        gruntas_harness::sync::people::Timing {
            poll: Duration::from_millis(50),
            wait: Duration::from_secs(60),
        },
        notify,
    );
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let host = {
        let (joins, stop, refresh) = (joins.clone(), stop.clone(), laptop.client(&api));
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                if let Ok(put) = refresh.put_presence(b"host", 30) {
                    joins.deliver(&put.join_requests);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };

    let mut join = run(&mate, MATE, &["workspace", "join", "--format", "human"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + WAIT;
    let line = loop {
        if let Some(l) = shown.lock().unwrap().first() {
            break l.clone();
        }
        assert!(Instant::now() < deadline, "the laptop showed no code");
        std::thread::sleep(Duration::from_millis(20));
    };
    // The screen's line is the harness's, the notification gruntas-core's: the same words.
    notified(&desk, &line);
    let code = line.rsplit_once(": ").unwrap().1.to_string();

    // Held sealed, for the desk alone.
    let held: serde_json::Value =
        serde_json::from_str(&stand_in(&r, "GET", "/_pairing_codes", "")).unwrap();
    let held = held["pairing_codes"].as_array().unwrap();
    assert_eq!(
        held.iter()
            .map(|h| h["device"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [desk_machine.key.id().to_string()],
        "the desk alone, never the laptop"
    );
    assert!(
        held[0]["pairing"].as_str().unwrap().starts_with("inv_"),
        "the invite pairing's code: {held:?}"
    );
    let bytes = unhex(held[0]["sealed"].as_str().unwrap()).unwrap();
    assert!(
        !bytes.windows(code.len()).any(|w| w == code.as_bytes())
            && !bytes.windows(email.len()).any(|w| w == email.as_bytes()),
        "never in the clear"
    );

    // The teammate types the code the desk showed.
    join.stdin
        .take()
        .unwrap()
        .write_all(format!("{code}\n").as_bytes())
        .unwrap();
    let out = join.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", said(&out));
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    host.join().unwrap();
    assert_eq!(desk.notifications(), std::slice::from_ref(&line), "once");
}

/// A person's first machine, set up as `gruntas sync init` does, under
/// `token`; every command below passes the same key.
fn person_machine(name: &str, api: &str, token: &str) -> Sandbox {
    let b = Sandbox::new(name);
    let out = b
        .without_terminal(
            api,
            &[
                "sync",
                "init",
                "--save",
                b.root.join("kit").to_str().unwrap(),
            ],
        )
        .env("GRUNTAS_TOKEN", token)
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    b
}

/// R-ONB-33, R-ONB-34, D18, against the stand-in with CL02's people list:
/// an admin's list started and a teammate invited by email. The teammate's
/// end screen says whom to ask; a code as an argument is refused with the
/// stdin form; `gruntas workspace join` asks, the admin's running server
/// opens the invite pairing and notifies `<person> (<email>) wants to join
/// <workspace>. Tell them: <code>`, and the code piped in joins the list.
#[test]
fn teammate_join_line() {
    use gruntas_harness::sync::join_requests::{Admin, Joins};
    const ADMIN: &str = "krowk_sk_ob14maya#desk";
    const MATE: &str = "krowk_sk_ob14dana#laptop";
    let (_r, api) = registry(Default::default());
    let admin = person_machine("ob14-admin", &api, ADMIN);
    let mate = person_machine("ob14-mate", &api, MATE);
    let run = |b: &Sandbox, token: &str, args: &[&str]| {
        let mut c = b.without_terminal(&api, args);
        c.env("GRUNTAS_TOKEN", token);
        c
    };
    // The admin's list, started at entry 0 on first open (CL02), and the
    // teammate invited by email, as the dashboard's invite does.
    let started = run(&admin, ADMIN, &["workspace", "people", "--json"])
        .output()
        .unwrap();
    assert!(started.status.success(), "{}", said(&started));
    let store = admin.keystore();
    let (device, signing) = (
        store.device().unwrap().unwrap(),
        store.signing_key().unwrap(),
    );
    let signed = {
        let (api, id, secret) = (api.clone(), device.id(), signing.secret_bytes().to_vec());
        move || {
            gruntas_api::Client::new(&api, ADMIN).signed_by(
                gruntas_client::e2e::DeviceSigner::new(
                    id,
                    gruntas_client::e2e::SigningKey::from_secret(&secret).unwrap(),
                )
                .shared(),
            )
        }
    };
    let key = signed().verify_key().unwrap();
    let email = gruntas_api::Client::new(&api, MATE)
        .verify_key()
        .unwrap()
        .email;
    signed().invite_member(&key.workspace, &email).unwrap();
    // The stand-in's names: an email's local part, capitalized.
    let named = |email: &str| {
        let l = email.split('@').next().unwrap();
        l[..1].to_uppercase() + &l[1..]
    };

    // The teammate's end screen, once setup has run: whom to ask.
    mate.begun("{\"completed\": true}\n");
    let screen = run(&mate, MATE, &[]).output().unwrap();
    let line = format!(
        "→ Local workspace: ask {} for the code their gruntas is showing, then: gruntas workspace join",
        named(&key.email)
    );
    // Wrapped within the line: read as words.
    assert!(
        flat(&said(&screen)).contains(flat(&line).as_str()),
        "{}",
        said(&screen)
    );
    let line = line.as_str();

    // A code is never an argument.
    let refused = run(&mate, MATE, &["workspace", "join", "K7Q2-M9XD"])
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(said(&refused).contains("a code is never an argument. Run gruntas workspace join and type it when asked, or pipe it in: echo <code> | gruntas workspace join"), "{}", said(&refused));

    // The admin's running server: it answers each refresh's requests.
    let shown = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let home = admin.root.join("home/.gruntas");
    let build = {
        let signed = signed.clone();
        move || {
            let store = gruntas_client::keystore::Keystore::new(&home);
            let api = signed();
            let key = api.verify_key().map_err(|e| e.to_string())?;
            let epoch = api.device_list(None).map_err(|e| e.to_string())?.epoch;
            Ok(Admin {
                chain: store.device_list().unwrap().unwrap(),
                keys: store.user_keys().unwrap().unwrap(),
                epoch,
                device: store.device().unwrap().unwrap().id(),
                signing: store.signing_key().unwrap(),
                user: key.user_id,
                name: String::new(),
                home: home.clone(),
                workspace: key.workspace,
                workspace_name: key.workspace_name,
                api,
            })
        }
    };
    let notify = {
        let shown = shown.clone();
        Box::new(move |l: &str| shown.lock().unwrap().push(l.to_string()))
    };
    let joins = Joins::notifying(
        Box::new(build),
        gruntas_harness::sync::people::Timing {
            poll: Duration::from_millis(50),
            wait: Duration::from_secs(60),
        },
        notify,
    );
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let host = {
        let (joins, stop, refresh) = (joins.clone(), stop.clone(), signed());
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                if let Ok(put) = refresh.put_presence(b"host", 30) {
                    joins.deliver(&put.join_requests);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };

    // The teammate asks; the admin's machine shows the line with the code;
    // the teammate pipes in what they were told. The first time they get it
    // wrong: the code is spent, and asking again shows a new one.
    let attempt = |nth: usize, wrong: bool| {
        let mut join = run(&mate, MATE, &["workspace", "join", "--format", "human"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + WAIT;
        let shown_line = loop {
            if let Some(l) = shown.lock().unwrap().get(nth) {
                break l.clone();
            }
            assert!(
                Instant::now() < deadline,
                "the admin's machine showed no code {nth}: {:?}",
                shown.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        let (person, code) = shown_line
            .split_once(" wants to join Local workspace. Tell them: ")
            .unwrap_or_else(|| panic!("{shown_line}"));
        assert_eq!(person, format!("{} ({email})", named(&email)));
        let typed = if wrong {
            if code == "K7Q2-M9XD" {
                "K7Q2-M9XF"
            } else {
                "K7Q2-M9XD"
            }
        } else {
            code
        };
        join.stdin
            .take()
            .unwrap()
            .write_all(format!("{typed}\n").as_bytes())
            .unwrap();
        let out = join.wait_with_output().unwrap();
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(line),
            "{}",
            said(&out)
        );
        out
    };
    let mistyped = attempt(0, true);
    assert!(!mistyped.status.success(), "{}", said(&mistyped));
    let joined = attempt(1, false);
    assert!(joined.status.success(), "{}", said(&joined));
    assert!(
        String::from_utf8_lossy(&joined.stdout).starts_with("You're in Local workspace."),
        "{}",
        said(&joined)
    );
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    host.join().unwrap();

    // Both read the teammate on the list; the end screen asks no more.
    let after = run(&admin, ADMIN, &["workspace", "people", "--json"])
        .output()
        .unwrap();
    let after: serde_json::Value = serde_json::from_slice(&after.stdout).unwrap();
    assert_eq!(
        after["data"]["people"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["joined"] == true)
            .count(),
        2,
        "{after}"
    );
    let screen = run(&mate, MATE, &[]).output().unwrap();
    assert!(
        !said(&screen).contains("for the code their gruntas is showing"),
        "{}",
        said(&screen)
    );

    // R-ONB-33: in a workspace of two, `gruntas server install` at a
    // terminal asks nothing, and `gruntas status` says once that the machine
    // is private.
    let mut c = admin.command(&api, &["server", "install"]);
    c.env("GRUNTAS_TOKEN", ADMIN);
    let mut t = wide(c);
    ends(&mut t);
    assert!(
        !t.text().contains("Share this machine") && !t.text().contains("[y/N]"),
        "{:?}",
        t.text()
    );
    let status = run(&admin, ADMIN, &["status", "--format", "human"])
        .output()
        .unwrap();
    assert!(
        said(&status)
            .contains("is private. Share it with Local workspace: gruntas cluster join default"),
        "{}",
        said(&status)
    );
}

// ---------------------------------------------------------------------------
// The end screen (OB07; R-ONB-16, R-ONB-35, D19): setup, and bare `gruntas`
// after it, end on at most 15 lines of the person's own sessions.
// ---------------------------------------------------------------------------

/// A Task as the daemon publishes it: `harness` running `summary` in
/// `project`, last active `ago` seconds back.
fn running_task(
    id: &str,
    state: gruntas_client::status::TaskState,
    project: &str,
    harness: &str,
    summary: &str,
    ago: i64,
) -> gruntas_client::status::Task {
    use gruntas_client::status::{Field, Health, Message, Task, TaskMetadata, TaskStatus};
    let at = (jiff::Timestamp::now() - jiff::SignedDuration::from_secs(ago)).to_string();
    let mut t = Task {
        id: id.into(),
        status: TaskStatus {
            state,
            message: Some(Message::text(format!("{id}-m"), summary)),
            timestamp: at.clone(),
        },
        history: Vec::new(),
        metadata: TaskMetadata::default(),
    };
    let g = &mut t.metadata.gruntas;
    g.health = Some(Field::harness(Health::Serving));
    g.project = Some(Field::harness(project.into()));
    g.harness = Some(Field::harness(harness.into()));
    g.last_activity = Some(Field::harness(at));
    t
}

/// A set-up first machine with a model, setup run to its end.
fn set_up(name: &str, api: &str) -> Sandbox {
    let b = Sandbox::new(name);
    listed_first(&b, api);
    b.begun("{\"always_on_asked\": true, \"server_asked\": true, \"completed\": true}\n");
    b.claude_signed_in();
    b
}

/// This machine's sessions as its daemon keeps them (W1 D4): `tasks`
/// written where the sandbox's daemon keeps its status, and its socket
/// held open, as a daemon running there would. The listener is the
/// daemon: dropped, it is gone.
fn local_daemon(
    b: &Sandbox,
    tasks: &[gruntas_client::status::Task],
) -> std::os::unix::net::UnixListener {
    let (home, run) = (b.root.join("home"), short_run(b));
    std::fs::create_dir_all(&run).unwrap();
    let env = move |k: &str| match k {
        "HOME" => home.display().to_string(),
        "XDG_RUNTIME_DIR" => run.display().to_string(),
        _ => String::new(),
    };
    let socket = gruntas_harness::daemon::socket(&env).unwrap();
    let entries: serde_json::Map<String, serde_json::Value> = tasks
        .iter()
        .map(|t| (t.id.clone(), serde_json::json!({"task": t})))
        .collect();
    std::fs::write(
        socket.parent().unwrap().join("status.json"),
        serde_json::json!({"tasks": entries}).to_string(),
    )
    .unwrap();
    let _ = std::fs::remove_file(&socket);
    std::os::unix::net::UnixListener::bind(&socket).unwrap()
}

/// The sandbox's runtime directory for `local_daemon`, under `/tmp`: a
/// socket's path must fit `sun_path` (103 bytes), which macOS's temporary
/// directory, long, would not leave room for.
fn short_run(b: &Sandbox) -> std::path::PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.root.hash(&mut h);
    let run = std::path::PathBuf::from(format!("/tmp/gfr-{:x}", h.finish()));
    std::fs::create_dir_all(&run).unwrap();
    run
}

/// Way A's runtime directory, both ends': short as `short_run` is, since
/// the remote end's server binds its socket there.
fn ssh_run(b: &Sandbox) -> std::path::PathBuf {
    let run = short_run(b).join("a");
    std::fs::create_dir_all(&run).unwrap();
    run
}

/// `b`'s command, with the sandbox's runtime directory: where
/// `local_daemon` keeps this machine's daemon.
fn with_daemon(b: &Sandbox, api: &str, args: &[&str]) -> Command {
    let mut c = b.command(api, args);
    c.env("XDG_RUNTIME_DIR", short_run(b));
    c
}

/// Setup's end, and bare `gruntas` after it, is the end screen: at most 15
/// lines, who is signed in, the compact board (W1 D11) and the two next
/// commands, and no catalog; `gruntas help` still shows the catalog.
#[test]
fn journey_end_screen() {
    use gruntas_client::status::TaskState;
    let (r, api) = registry(Default::default());
    // A fresh home signs in, and setup ends on the screen: nothing running.
    // The server declined, so none serves.
    let b = Sandbox::new("end-screen");
    b.declines_server();
    let mut t = wide(b.command(&api, &[]));
    connects_claude(&mut t);
    signs_in(&r, &t);
    // No daemon serves in the sandbox: said, not "nothing here" (W1-04).
    says(&t, "the gruntas daemon is not running here");
    says(&t, "gruntas help --all");
    says(&t, "gruntas help --all");
    ends(&mut t);
    let text = t.text();
    assert!(
        text.contains("first") && text.contains("signed in") && !text.contains("Running now"),
        "{text:?}"
    );

    // Later, with sessions here: bare `gruntas`, at a terminal and piped.
    let b = set_up("end-screen-running", &api);
    let _daemon = local_daemon(
        &b,
        &[
            running_task(
                "s1",
                TaskState::Working,
                "github.com/acme/app",
                "claude",
                "splitting the train",
                90,
            ),
            running_task(
                "s2",
                TaskState::InputRequired,
                "github.com/acme/site",
                "codex",
                "waiting on a permission",
                300,
            ),
            running_task(
                "s3",
                TaskState::Completed,
                "github.com/acme/old",
                "claude",
                "shipped",
                10,
            ),
        ],
    );
    let mut t = wide(with_daemon(&b, &api, &[]));
    says(&t, "gruntas help --all");
    ends(&mut t);
    let out = with_daemon(&b, &api, &[]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.lines().count() <= 15, "{said}");
    assert!(
        said.contains("1 needs you · 1 ready · 1 running") && said.contains("gruntas help --all"),
        "{said}"
    );
    // What needs the person is listed; what is ready is counted (D8).
    assert!(
        said.lines().any(|l| l.contains("waiting on a permissi")) && !said.contains("shipped"),
        "{said}"
    );
    assert!(
        !said.contains("splitting the train"),
        "a running session is counted, not listed: {said}"
    );
    assert!(
        said.lines().any(|l| l.contains("waiting on a permissi")
            && l.contains("5m")
            && l.ends_with("first")),
        "{said}"
    );
    // The catalog is `gruntas help`.
    let out = b.command(&api, &["help"]).output().unwrap();
    let catalog = String::from_utf8_lossy(&out.stdout);
    assert!(
        catalog.lines().count() > 15 && !catalog.contains("Needs you 1"),
        "{catalog}"
    );
}

/// W1-07 (D11, R-ONB-16): with many sessions the end screen still keeps
/// to 15 lines, what needs the person first and how many more after.
#[test]
fn end_screen_never_passes_fifteen_lines() {
    use gruntas_client::status::TaskState;
    let (_r, api) = registry(Default::default());
    let b = set_up("end-many", &api);
    let mut tasks: Vec<_> = (0..30)
        .map(|i| {
            running_task(
                &format!("r{i}"),
                TaskState::Completed,
                "github.com/acme/app",
                "claude",
                &format!("done {i}"),
                60 + i,
            )
        })
        .collect();
    tasks.extend((0..20).map(|i| {
        running_task(
            &format!("w{i}"),
            TaskState::Working,
            "github.com/acme/site",
            "codex",
            "site work",
            10 + i,
        )
    }));
    tasks.push(running_task(
        "n0",
        TaskState::InputRequired,
        "gitlab.com/acme/api",
        "claude",
        "which database?",
        900,
    ));
    let _daemon = local_daemon(&b, &tasks);
    let out = with_daemon(&b, &api, &[]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.lines().count() <= 15, "{said}");
    assert!(
        said.contains("1 needs you · 30 ready · 20 running"),
        "{said}"
    );
    let lines: Vec<&str> = said.lines().collect();
    let first_row = lines
        .iter()
        .position(|l| l.contains("which database?"))
        .unwrap_or_else(|| panic!("{said}"));
    assert!(lines[first_row - 2].contains("1 needs you"), "{said}");
    assert!(
        said.contains("1 needs you · 30 ready · 20 running") && said.contains("gruntas help --all"),
        "{said}"
    );
}

// ---------------------------------------------------------------------------
// Way A (OB12; D15, R-ONB-24..29): `gruntas machines add <host>` on a machine
// already listed ("first", in `home`) adds the one at the host over the fake
// ssh, which runs it in `home2` ("studio").
// ---------------------------------------------------------------------------

const WAY_A_KEY: &str = "krowk_sk_waya#first";

/// `home` signed in and listed as `sync init` lists a machine: its keys, the
/// chain's seq 0 with a recovery kit, the user key and the pin.
fn listed_first(b: &Sandbox, api: &str) {
    use gruntas_client::device_chain::{Chain, Kind, Subject};
    use gruntas_client::e2e::{self, DeviceSigner};
    let login = b
        .command(api, &["login", "--token", WAY_A_KEY])
        .output()
        .unwrap();
    assert!(
        login.status.success(),
        "{}",
        String::from_utf8_lossy(&login.stderr)
    );
    let store = b.keystore();
    let (device, signing) = (store.device_key().unwrap(), store.signing_key().unwrap());
    let kit = gruntas_client::recovery::RecoveryKit::generate().device();
    let me = Subject {
        kind: Kind::Device,
        name: "first".into(),
        os: "Linux".into(),
        device: device.public(),
        signing: signing.public(),
    };
    let recovery = Subject {
        kind: Kind::Recovery,
        name: "recovery kit".into(),
        os: String::new(),
        device: kit.key.public(),
        signing: kit.signing.public(),
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let (_, batch) = Chain::start(me, &signing, Some((recovery, &kit.signing)), now).unwrap();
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
    let signer = DeviceSigner::new(device.id(), store.signing_key().unwrap()).shared();
    gruntas_api::Client::new(api, WAY_A_KEY)
        .signed_by(signer)
        .init_device_list(&post)
        .unwrap();
    store
        .save_user_keys(&gruntas_client::user_key::UserKeys::new(batch.newest.clone(), []).unwrap())
        .unwrap();
    store.save_device_list(&batch.entries).unwrap();
}

/// `gruntas machines add <host>` on `home`, off a terminal, through the fake
/// ssh into `home2`, at a stand-in release version.
fn add_over_ssh(b: &Sandbox, api: &str, host: &str) -> Command {
    way_a(b, api, &["machines", "add", host, "--format", "human"])
}

/// Way A off a terminal, run from the shell of a session the plugin
/// registered as attended (R-ONB-30): what lets an agent past D17's gate.
fn way_a(b: &Sandbox, api: &str, args: &[&str]) -> Command {
    registered_session(b, gruntas_harness::protocol::Attendance::Attended);
    way_a_as_is(b, api, args)
}

/// Way A off a terminal, with no session registered: a script.
fn way_a_as_is(b: &Sandbox, api: &str, args: &[&str]) -> Command {
    std::fs::create_dir_all(b.home2.clone()).unwrap();
    let run = ssh_run(b);
    let mut c = b.without_terminal(api, args);
    c.env("FAKE_SSH_LOG", b.root.join("ssh.log"))
        .env("FAKE_SSH_REMOTE_HOME", b.home2.clone())
        .env("FAKE_SSH_REMOTE_NAME", "studio")
        .env("XDG_RUNTIME_DIR", run)
        .env("GRUNTAS_TEST_VERSION", "2026.12.14");
    c
}

/// The plugin's registration of a session, `attendance` as the harness
/// registered it, whose harness process is this test: the parent of every
/// command it runs, as a harness is of the commands its agent runs.
fn registered_session(b: &Sandbox, attendance: gruntas_harness::protocol::Attendance) {
    use gruntas_harness::daemon::registry::Registry;
    use gruntas_harness::protocol::{Activity, PluginHarness, Registration};
    let (home, run) = (b.root.join("home"), ssh_run(b));
    let env = move |k: &str| match k {
        "HOME" => home.display().to_string(),
        "XDG_RUNTIME_DIR" => run.display().to_string(),
        _ => String::new(),
    };
    let dir = gruntas_harness::daemon::dir(&env).unwrap();
    let mut registry = Registry::read(&dir);
    registry.apply(&Activity::Register(Registration {
        session_id: format!("s-{attendance:?}"),
        harness: PluginHarness::Claude,
        harness_pid: Some(std::process::id()),
        config_home: None,
        cwd: None,
        repository: None,
        transcript_path: None,
        attendance: Some(attendance),
    }));
    registry.save(&dir).unwrap();
}

fn said(out: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The registry's list: each device's name and kind.
fn served_names(api: &str) -> Vec<(String, gruntas_client::device_chain::Kind)> {
    use gruntas_client::device_chain::{Chain, SignedEntry};
    use gruntas_client::e2e;
    let list = gruntas_api::Client::new(api, WAY_A_KEY)
        .device_list_all()
        .unwrap();
    let entries: Vec<SignedEntry> = list
        .entries
        .iter()
        .map(|e| {
            SignedEntry::from_parts(
                e2e::unhex(&e.entry).unwrap(),
                &e2e::unhex(&e.signatures).unwrap(),
            )
            .unwrap()
        })
        .collect();
    Chain::verify(&entries, None)
        .unwrap()
        .devices()
        .iter()
        .map(|d| (d.name.clone(), d.kind))
        .collect()
}

/// B is listed once, as a machine, signed in and set up: `gruntas setup` there
/// says ready.
fn studio_ready(b: &Sandbox, api: &str) {
    let names = served_names(api);
    assert_eq!(
        names
            .iter()
            .filter(|(n, k)| n.starts_with("studio")
                && *k == gruntas_client::device_chain::Kind::Device)
            .count(),
        1,
        "{names:?}"
    );
    assert!(names.iter().any(|(n, _)| n == "studio"), "{names:?}");
    // Under way A's runtime directory (`ssh_run`): the same server, not a
    // second one on this home.
    let mut setup = b.second_home(api, &["setup", "--json"]);
    setup
        .env("XDG_RUNTIME_DIR", ssh_run(b))
        .stdin(std::process::Stdio::null());
    let out = setup.output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("\"state\":\"ready\""),
        "{}",
        said(&out)
    );
    assert!(b.home2.join(".gruntas/user-keys.json").exists());
}

/// R-ONB-24..28: one command, and B is listed and ready — with no link, no
/// code and no question on the way. ssh never forwards, and the host comes
/// after `--`; B's profile gets the installer's PATH line.
#[test]
fn way_a_add() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("way-a-add");
    listed_first(&b, &api);
    let mut c = add_over_ssh(&b, &api, "studio");
    let log = b.journey_log(&mut c);
    let out = c.output().unwrap();
    assert!(out.status.success(), "{}", said(&out));
    let text = said(&out);
    // D13, B10: installed and running, joined through ssh, and whether it
    // takes work (A15) last; no list, no remove line.
    assert!(text.starts_with("✓ gruntas installed on studio · running\n✓ 'studio' joined your machines. It came through your ssh.\n"), "{text}");
    assert!(!text.contains("Remove:"), "{text}");
    let journey = std::fs::read_to_string(&log).unwrap_or_default();
    for kind in ["link", "code", "question"] {
        assert_eq!(
            journey
                .lines()
                .filter(|l| l.split('\t').next() == Some(kind))
                .count(),
            0,
            "{kind} in {journey}"
        );
    }
    studio_ready(&b, &api);
    assert!(b.home2.join(".local/bin/gruntas").is_file());
    // Auto-upgrade R-AUP-2: the receipt beside what it installed, as
    // `machines add`'s; nothing there before, so nothing kept.
    let record = gruntas_api::autoupgrade::state::read(&b.home2.join(".local/bin")).unwrap();
    let receipt = record
        .receipt
        .as_ref()
        .expect("machines add writes the receipt");
    assert_eq!(
        (receipt.by.clone(), receipt.version.as_str()),
        (
            gruntas_api::autoupgrade::state::Installer::MachinesAdd,
            "2026.12.14"
        )
    );
    assert!(
        record.confirmed.is_none() && record.staged.is_none(),
        "{record:?}"
    );
    // The profile the installer would pick for the remote shell.
    let profile: String = [".profile", ".bashrc", ".zshrc"]
        .iter()
        .filter_map(|f| std::fs::read_to_string(b.home2.clone().join(f)).ok())
        .collect();
    assert!(
        profile.contains(&format!(
            "export PATH=\"{}:$PATH\"",
            b.home2.join(".local/bin").display()
        )),
        "{profile}"
    );
    let ssh = std::fs::read_to_string(b.root.join("ssh.log")).unwrap();
    assert!(
        ssh.contains("option -o ForwardAgent=no")
            && ssh.contains("option -o ClearAllForwardings=yes"),
        "{ssh}"
    );
    assert!(ssh.contains("-- studio"), "the host after --: {ssh}");
    assert!(
        ssh.contains(&format!(
            "ControlPath={}",
            ssh_run(&b).join("gruntas").display()
        )),
        "{ssh}"
    );
    assert!(
        ssh.contains("control exit"),
        "the shared connection is closed: {ssh}"
    );
}

/// D13, B10: `machines add <address> --json` once B joined, in its schema:
/// every field and no other.
#[test]
fn b10_way_a_answers_json_in_its_schema() {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Envelope {
        ok: bool,
        data: Added,
        summary: String,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    #[allow(dead_code)]
    struct Added {
        name: String,
        os: String,
        host: String,
        address: String,
        version: String,
        running: bool,
        seq: u64,
        relisted: bool,
        lines: Vec<String>,
        ready: Option<bool>,
        #[serde(default)]
        ready_reason: Option<String>,
        cant_fetch: Vec<String>,
    }
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("way-a-json");
    listed_first(&b, &api);
    let out = way_a(&b, &api, &["machines", "add", "ssh://studio", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", said(&out));
    let e: Envelope =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|err| panic!("{err}: {}", said(&out)));
    let d = e.data;
    assert_eq!(
        (
            d.name.as_str(),
            d.host.as_str(),
            d.address.as_str(),
            d.version.as_str()
        ),
        ("studio", "studio", "studio", "2026.12.14"),
        "{}",
        said(&out)
    );
    assert!(d.running && !d.relisted && d.seq > 0, "{}", said(&out));
    assert!(
        d.ready.is_some(),
        "B said whether it can take work: {}",
        said(&out)
    );
    assert!(
        !d.os.is_empty() && d.cant_fetch.is_empty(),
        "{}",
        said(&out)
    );
}

/// R-ONB-27: way A broken at each step, then run again, completes; a break
/// before B is listed takes back what was pushed. A test a step, so the
/// four run side by side.
#[test]
fn way_a_rerun_idempotent_after_hello() {
    way_a_rerun_idempotent("hello");
}

#[test]
fn way_a_rerun_idempotent_after_confirm_code() {
    way_a_rerun_idempotent("confirm_code");
}

#[test]
fn way_a_rerun_idempotent_after_signed_in() {
    way_a_rerun_idempotent("signed_in");
}

#[test]
fn way_a_rerun_idempotent_after_joined() {
    way_a_rerun_idempotent("joined");
}

fn way_a_rerun_idempotent(drop: &str) {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new(&format!("way-a-rerun-{drop}"));
    listed_first(&b, &api);
    let mut broken = way_a(&b, &api, &["machines", "add", "studio"]);
    broken.env("GRUNTAS_TEST_ENROL_DROP", drop);
    let out = broken.output().unwrap();
    assert!(!out.status.success(), "{drop}: {}", said(&out));
    if drop == "hello" {
        assert!(
            said(&out).contains("studio could not be added, and gruntas was removed from it"),
            "{drop}: {}",
            said(&out)
        );
        assert!(
            !b.home2.join(".local/bin/gruntas").exists(),
            "{drop}: the push was taken back"
        );
    } else {
        assert!(
            said(&out).contains("studio is on your machines, but its setup did not finish")
                && said(&out).contains("\"fix_command\": \"gruntas machines add studio\""),
            "{drop}: {}",
            said(&out)
        );
    }
    let again = add_over_ssh(&b, &api, "studio").output().unwrap();
    assert!(
        again.status.success(),
        "{drop}, run again: {}",
        said(&again)
    );
    studio_ready(&b, &api);
    // And once more, with nothing left to do.
    let third = add_over_ssh(&b, &api, "studio").output().unwrap();
    assert!(
        third.status.success(),
        "{drop}, a third time: {}",
        said(&third)
    );
    assert!(
        said(&third).contains("is on your machines already"),
        "{}",
        said(&third)
    );
    studio_ready(&b, &api);
}

/// R-ONB-24: a native Windows host is refused before anything is installed.
#[test]
fn way_a_windows_refused() {
    use std::os::unix::fs::PermissionsExt;
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("way-a-windows");
    listed_first(&b, &api);
    let bin = b.root.join("windows-bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(
        bin.join("uname"),
        "#!/bin/sh\necho 'MINGW64_NT-10.0-19045 x86_64'\n",
    )
    .unwrap();
    std::fs::set_permissions(bin.join("uname"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut c = way_a(&b, &api, &["machines", "add", "studio"]);
    c.env(
        "FAKE_SSH_REMOTE_PATH",
        format!("{}:/usr/bin:/bin", bin.display()),
    );
    let out = c.output().unwrap();
    assert!(!out.status.success());
    assert!(said(&out).contains("studio runs Windows"), "{}", said(&out));
    assert!(
        said(&out).contains("Nothing was installed on studio."),
        "{}",
        said(&out)
    );
    assert!(!b.home2.join(".local").exists());
}

/// R-ONB-24, R-ONB-31, D17: run by an agent (attended, so let through),
/// ssh runs in batch mode with strict host keys, so a host never connected
/// to is refused, not asked about.
#[test]
fn way_a_unknown_host_key_no_tty() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("way-a-hostkey");
    listed_first(&b, &api);
    let mut c = way_a(&b, &api, &["machines", "add", "studio"]);
    c.env("FAKE_SSH_UNKNOWN_HOST", "1");
    let out = c.output().unwrap();
    assert!(!out.status.success());
    assert!(said(&out).contains("This machine has never connected to studio, so its identity is unchecked. Run ssh studio once yourself, then try again. Nothing was installed."), "{}", said(&out));
    let ssh = std::fs::read_to_string(b.root.join("ssh.log")).unwrap();
    assert!(
        ssh.contains("option -o BatchMode=yes")
            && ssh.contains("option -o StrictHostKeyChecking=yes"),
        "{ssh}"
    );
    assert!(!b.home2.join(".local").exists());
}

/// R-ONB-24: a host that ssh would read as an option is refused, and ssh
/// never runs.
#[test]
fn way_a_host_starting_with_a_dash_is_refused() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("way-a-dash");
    listed_first(&b, &api);
    for args in [
        &["machines", "add", "-oProxyCommand=touch pwned"][..],
        &["machines", "add", "--", "-oProxyCommand=touch pwned"],
    ] {
        let out = way_a(&b, &api, args).output().unwrap();
        assert!(!out.status.success(), "{args:?}: {}", said(&out));
        assert!(
            !b.root.join("ssh.log").exists(),
            "{args:?}: ssh ran: {}",
            said(&out)
        );
        assert!(!b.root.join("repo/pwned").exists());
    }
}

/// R-ONB-27: a host signed in to another person is refused, naming that
/// account, before it is listed or sent anything.
#[test]
fn way_a_host_signed_in_to_another_person_is_refused() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("way-a-other");
    listed_first(&b, &api);
    let login = b
        .second_home(&api, &["login", "--token", "krowk_sk_someone#else"])
        .output()
        .unwrap();
    assert!(login.status.success(), "{}", said(&login));
    let out = way_a(&b, &api, &["machines", "add", "studio"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        said(&out).contains("signed in to another account"),
        "{}",
        said(&out)
    );
    assert!(
        !served_names(&api)
            .iter()
            .any(|(n, _)| n.starts_with("studio")),
        "listed: {:?}",
        served_names(&api)
    );
    assert!(
        std::fs::read_to_string(b.home2.join(".gruntas/credentials.json"))
            .unwrap()
            .contains("krowk_sk_someone#else")
    );
}

// OB09: way B with one code, and nothing to answer on the machine that
// shows it (D5, D16, R-ONB-12, R-ONB-13).

/// The person's laptop, a machine running the server, taking up pairing
/// requests and notifying through its sandbox's notifier.
struct Laptop {
    _r: gruntas_devregistry::Running,
    api: String,
    sandbox: Sandbox,
    machine: Machine,
    host: Host,
}

fn laptop(name: &str) -> Laptop {
    use gruntas_client::device_chain::SignedEntry;
    use gruntas_client::e2e::unhex;
    let (r, api) = registry(Default::default());
    let sandbox = first_machine(&format!("{name}-laptop"), &api);
    let store = sandbox.keystore();
    let machine = Machine {
        token: "krowk_sk_first#laptop".into(),
        key: store.device().unwrap().unwrap(),
        signing: store.signing_key().unwrap().secret_bytes().to_vec(),
    };
    let user = store.user_keys().unwrap().unwrap().newest().clone();
    let entries: Vec<SignedEntry> = machine
        .client(&api)
        .device_list_all()
        .unwrap()
        .entries
        .iter()
        .map(|e| {
            SignedEntry::from_parts(unhex(&e.entry).unwrap(), &unhex(&e.signatures).unwrap())
                .unwrap()
        })
        .collect();
    let chain = store.device_list().unwrap().unwrap();
    let host = machine.host(
        &api,
        &user,
        &chain,
        &entries,
        sandbox.root.join("bin/notify-send"),
        true,
    );
    Laptop {
        _r: r,
        api,
        sandbox,
        machine,
        host,
    }
}

impl Laptop {
    /// The code the laptop shows for a pairing other than `not`, and every
    /// stage its offer went through meanwhile.
    fn code(
        &self,
        not: Option<&str>,
        stages: &mut Vec<gruntas_client::protocol::OfferStage>,
    ) -> (String, String) {
        use gruntas_client::protocol::OfferStage;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(o) = self.host.introductions.offer() {
                stages.push(o.stage);
                if o.stage == OfferStage::Waiting && Some(o.pairing.as_str()) != not {
                    return (o.pairing, o.code);
                }
            }
            assert!(Instant::now() < deadline, "the laptop showed no code");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The laptop's offer once it is over, every stage seen on the way.
    fn over(
        &self,
        stages: &mut Vec<gruntas_client::protocol::OfferStage>,
    ) -> gruntas_client::protocol::PairingOffer {
        use gruntas_client::protocol::OfferStage;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(o) = self.host.introductions.offer() {
                stages.push(o.stage);
                if matches!(o.stage, OfferStage::Added | OfferStage::Failed) {
                    return o;
                }
            }
            assert!(
                Instant::now() < deadline,
                "the laptop's pairing never ended"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn listed(&self) -> Vec<String> {
        let served = self.machine.client(&self.api).device_list_all().unwrap();
        let entries: Vec<gruntas_client::device_chain::SignedEntry> = served
            .entries
            .iter()
            .map(|e| {
                gruntas_client::device_chain::SignedEntry::from_parts(
                    gruntas_client::e2e::unhex(&e.entry).unwrap(),
                    &gruntas_client::e2e::unhex(&e.signatures).unwrap(),
                )
                .unwrap()
            })
            .collect();
        let chain = gruntas_client::device_chain::Chain::verify(&entries, None).unwrap();
        chain.devices().iter().map(|d| d.name.clone()).collect()
    }
}

/// D16, R-ONB-12, R-ONB-13: off a terminal, `gruntas setup` on the new
/// machine asks the person's machines for a code and names the one showing
/// it, with the line an agent follows, and waits on the person (exit 3).
/// The laptop notifies the new machine's name and OS beside the code. Piped
/// on stdin, the code joins: one code entered on the new machine, and the
/// laptop adds it asking nothing.
#[test]
fn way_b_one_code() {
    use gruntas_client::protocol::OfferStage;
    let laptop = laptop("onecode");
    let b = signed_in_owing("onecode", &laptop.api);
    let mut first = b.without_terminal(&laptop.api, &["setup", "--format", "human"]);
    let log = b.journey_log(&mut first);
    let out = first.output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(3),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.contains(SHOWING_OFF), "{said}");
    assert!(said.contains("→ Pipe in the code 'laptop' shows in its notification:\n    gruntas setup --code-stdin\nAgent: ask the person for the code, then pipe it to the command above"), "{said}");
    let mut stages = Vec::new();
    let (_, code) = laptop.code(None, &mut stages);
    assert!(
        !said.contains(&code) && !String::from_utf8_lossy(&out.stderr).contains(&code),
        "the new machine never shows the code"
    );
    notified(
        &laptop.sandbox,
        &format!("first ({}) wants to join · code {code}", os_shown()),
    );

    let mut second = b.command(&laptop.api, &["setup", "--code-stdin", "--format", "human"]);
    second
        .env("GRUNTAS_TEST_JOURNEY_LOG", &log)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = second.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{code}\n").as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{said}");
    assert!(said.contains("Joined as 'first'"), "{said}");
    let added = laptop.over(&mut stages);
    assert_eq!(added.stage, OfferStage::Added, "{added:?}");
    assert!(
        !stages.contains(&OfferStage::Confirm),
        "the laptop asked nothing: {stages:?}"
    );
    assert!(laptop.listed().iter().any(|n| n == "first"));
    assert_eq!(b.state()["pending"], false, "nothing owed once joined");
    let text = std::fs::read_to_string(&log).unwrap();
    let count = |kind: &str| {
        text.lines()
            .filter(|l| l.split('\t').next() == Some(kind))
            .count()
    };
    assert_eq!((count("code"), count("question")), (1, 0), "{text}");
}

/// The same code, its first symbol changed.
fn wrong(code: &str) -> String {
    match code.strip_prefix('K') {
        Some(rest) => format!("7{rest}"),
        None => format!("K{}", &code[1..]),
    }
}

/// R-ONB-12, D16: a wrong code piped in is spent, and setup waits on the
/// person again; the next run asks the laptop for a new code, and gets one.
#[test]
fn a_wrong_piped_code_is_spent_and_the_next_run_asks_again() {
    let laptop = laptop("wrongpiped");
    let b = signed_in_owing("wrongpiped", &laptop.api);
    let run = |code: Option<&str>| {
        let mut c = b.command(&laptop.api, &["setup", "--format", "human"]);
        if code.is_some() {
            c.arg("--code-stdin");
        }
        c.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = c.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        if let Some(code) = code {
            stdin.write_all(format!("{code}\n").as_bytes()).unwrap();
        }
        drop(stdin);
        let out = child.wait_with_output().unwrap();
        (
            out.status.code(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    };
    let (status, said) = run(None);
    assert!(status == Some(3) && said.contains(SHOWING_OFF), "{said}");
    // What is no code at all is said in the language (B12): one next
    // action, 72 columns, and nothing sent.
    let (status, said) = run(Some("not a code"));
    assert_eq!(status, Some(3), "{said}");
    assert!(
        said.contains("✗ That is not a code, nothing was sent"),
        "{said}"
    );
    assert_eq!(said.matches('→').count(), 1, "{said}");
    assert!(said.lines().all(|l| l.chars().count() <= 72), "{said}");
    let mut stages = Vec::new();
    let (pairing, code) = laptop.code(None, &mut stages);
    let (status, said) = run(Some(&wrong(&code)));
    assert_eq!(status, Some(3), "a spent code waits on the person: {said}");
    // In setup's words, with setup's one next action.
    assert!(
        said.contains("✗ That code did not work, nothing was kept"),
        "{said}"
    );
    assert_eq!(said.matches('→').count(), 1, "{said}");
    assert!(said.lines().all(|l| l.chars().count() <= 72), "{said}");
    let (status, said) = run(None);
    assert!(
        status == Some(3) && said.contains(SHOWING_OFF),
        "the next run asks again: {said}"
    );
    let (_, again) = laptop.code(Some(&pairing), &mut stages);
    let (status, said) = run(Some(&again));
    assert_eq!(status, Some(0), "{said}");
    assert!(laptop.listed().iter().any(|n| n == "first"));
}

/// R-ONB-12: a wrong code is spent. The new machine asks again, the laptop
/// opens a new pairing with a new code, and that one joins.
#[test]
fn way_b_wrong_code_new_code() {
    let laptop = laptop("wrongcode");
    let b = signed_in_owing("wrongcode", &laptop.api);
    let mut t = wide(b.command(&laptop.api, &[]));
    says(&t, SHOWING);
    let mut stages = Vec::new();
    let (pairing, code) = laptop.code(None, &mut stages);
    types(&mut t, format!("{}\r", wrong(&code)).as_bytes());
    says(
        &t,
        "That code didn't work, and a code works once. Asking laptop for a new one…",
    );
    let (_, again) = laptop.code(Some(&pairing), &mut stages);
    assert_ne!(again, code, "a new code");
    // Typed at the second prompt: what is typed before a question is asked
    // is not its answer (CLI language D3).
    let asked = Instant::now() + WAIT;
    while t
        .screen()
        .lines()
        .filter(|l| l.trim_start().starts_with("? Code:"))
        .count()
        < 2
    {
        assert!(Instant::now() < asked, "asked once: {}", t.screen());
        std::thread::sleep(Duration::from_millis(20));
    }
    types(&mut t, format!("{again}\r").as_bytes());
    says(&t, "Joined as 'first'");
    declines_the_copy(&mut t);
    ends(&mut t);
    assert!(laptop.listed().iter().any(|n| n == "first"));
    assert_eq!(b.state()["pending"], false);
}

/// R-ONB-13: the code typed by a machine other than the one it was shown
/// for — the request said 'studio', the confirmation's MAC covers 'first' —
/// is stopped on the laptop, which says why, and adds nothing. The new
/// machine is told only that the code didn't work.
#[test]
fn pairing_name_mismatch_aborts() {
    let laptop = laptop("mismatch");
    let b = signed_in_owing("mismatch", &laptop.api);
    // The request the laptop shows names 'studio'; the machine that types
    // the code is 'first'.
    gruntas_api::Client::new(&laptop.api, "krowk_sk_first#second")
        .request_pairing("studio", os_shown())
        .unwrap();
    // The laptop's pairing is open before the new machine looks for one.
    let mut stages = Vec::new();
    let (_, code) = laptop.code(None, &mut stages);
    let mut t = wide(b.command(&laptop.api, &[]));
    notified(
        &laptop.sandbox,
        &format!("studio ({}) wants to join · code {code}", os_shown()),
    );
    says(&t, SHOWING);
    types(&mut t, format!("{code}\r").as_bytes());
    let stopped = format!(
        "Pairing stopped: the machine that typed the code isn't 'studio ({})'. Nothing was added.",
        os_shown()
    );
    let over = laptop.over(&mut stages);
    assert_eq!(over.note, stopped, "{over:?}");
    notified(&laptop.sandbox, &stopped);
    says(&t, "A code works once");
    assert!(
        !t.text().contains("Pairing stopped") && !t.text().contains("studio"),
        "the new machine hears only that it failed: {:?}",
        t.text()
    );
    assert!(
        !laptop
            .listed()
            .iter()
            .any(|n| n == "first" || n == "studio"),
        "nothing added"
    );
    assert!(b.keystore().device_list().unwrap().is_none());
}

/// R-ONB-13: a browser still gets the warning and the question on the
/// machine adding it; only a machine is added on the code alone.
#[test]
fn browser_pairing_still_asks() {
    use gruntas_client::device_chain::Kind;
    use gruntas_client::e2e::{DeviceId, DeviceKey, SigningKey, unhex};
    use gruntas_client::pairing::{Binding, NewDevice, PairB, PairingCode, PeerKind};
    use std::io::BufRead as _;
    let (_r, api) = registry(Default::default());
    let laptop = first_machine("browser-laptop", &api);
    let log = laptop.root.join("journey.log");
    let mut a = Command::new(env!("CARGO_BIN_EXE_gruntas"))
        .args(["machines", "add"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", laptop.root.join("home"))
        .env("GRUNTAS_NO_UPDATE_CHECK", "1")
        .env("GRUNTAS_API_URL", &api)
        .env("GRUNTAS_TOKEN", "krowk_sk_first#laptop")
        .env("GRUNTAS_DEVICE_NAME", "laptop")
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        // The person's yes: only a typed one adds a client (B13).
        .env("GRUNTAS_TEST_ANSWERS", "y")
        .env("GRUNTAS_TEST_JOURNEY_LOG", &log)
        .current_dir(&laptop.root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let err = a.stderr.take().unwrap();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(err).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let mut said = String::new();
    let code = loop {
        let line = rx
            .recv_timeout(WAIT)
            .unwrap_or_else(|_| panic!("no code shown: {said}"));
        said.push_str(&line);
        said.push('\n');
        if let Some(code) = line.trim().strip_prefix("Code: ") {
            break PairingCode::parse(code.split_whitespace().next().unwrap()).unwrap();
        }
    };
    // The browser, by hand, through to its acknowledgement.
    let b = gruntas_api::Client::new(&api, "krowk_sk_first#browser");
    let user = b.verify_key().unwrap().user_id;
    let open = b.find_open_pairing().unwrap();
    let (key, signing) = (DeviceKey::generate(), SigningKey::generate());
    let me = NewDevice {
        kind: Kind::Browser,
        device: key.public(),
        signing: signing.public(),
        name: "Firefox on Linux".into(),
        os: "Linux".into(),
    };
    let binding = Binding {
        kind: PeerKind::SamePersonDevice,
        user_id: user,
        a_device: DeviceId::parse(&open.initiator_device.id).unwrap(),
        b_device: key.id(),
        b_kind: Kind::Browser,
    };
    let (pb, hello) = PairB::start(binding, code, me).unwrap();
    b.pairing_step(gruntas_api::sync::PairingStep::Join, &hello)
        .unwrap();
    let field = |f: fn(&gruntas_api::sync::Pairing) -> &String| loop {
        let p = b.show_pairing(&open.id).unwrap();
        if !f(&p).is_empty() {
            break unhex(f(&p)).unwrap();
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let (await_reply, confirm) = pb.receive_spake(&field(|p| &p.initiator_message)).unwrap();
    b.pairing_step(gruntas_api::sync::PairingStep::Confirmation, &confirm)
        .unwrap();
    let (_, ack) = await_reply
        .receive_reply(&field(|p| &p.sealed_reply))
        .unwrap()
        .acknowledge();
    b.pairing_step(gruntas_api::sync::PairingStep::Acknowledgement, &ack)
        .unwrap();
    let out = a.wait_with_output().unwrap();
    said.extend(rx.try_iter().map(|l| l + "\n"));
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("? Add the client 'Firefox on Linux' (Linux)? [y/n] yes"),
        "{said}"
    );
    let text = std::fs::read_to_string(&log).unwrap();
    let questions: Vec<&str> = text
        .lines()
        .filter(|l| l.starts_with("question\t"))
        .collect();
    assert_eq!(
        questions,
        ["question\tAdd the client 'Firefox on Linux' (Linux)?"],
        "{text}"
    );
}

// OB04: set up locally first, sign in last, and never block an agent (D13,
// D14, R-ONB-3, R-ONB-20..22).

/// What a run off a terminal printed, how it ended, and how long it took.
fn piped(mut c: Command) -> (String, String, Option<i32>, Duration) {
    let start = Instant::now();
    let out = c.output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into(),
        String::from_utf8_lossy(&out.stderr).into(),
        out.status.code(),
        start.elapsed(),
    )
}

/// The confirm code a printed sign-in names: `(the page shows K7QF)`.
fn page_code(said: &str) -> String {
    let at = said
        .find("(the page shows ")
        .unwrap_or_else(|| panic!("no sign-in shown: {said}"))
        + "(the page shows ".len();
    said[at..].chars().take_while(|c| *c != ')').collect()
}

/// The sign-in's link, as printed under its → line.
fn link_of(said: &str) -> String {
    let at = said
        .find("from every machine:\n")
        .unwrap_or_else(|| panic!("no sign-in shown: {said}"))
        + "from every machine:\n".len();
    said[at..].split_whitespace().next().unwrap().to_string()
}

/// R-ONB-3: what is found is shown before anything asks the registry. The
/// stand-in here holds its first request unanswered: setup, waiting on it,
/// can only have shown what it shows by then before asking.
#[test]
fn journey_found_first() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let api = format!("http://{}/v1", listener.local_addr().unwrap());
    let b = Sandbox::new("found-first");
    b.claude_signed_in();
    let mut c = b.under_a_harness(&api, &["setup"]);
    c.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = c.spawn().unwrap();
    let said = Arc::new(std::sync::Mutex::new(String::new()));
    let reader = {
        let (said, mut out) = (said.clone(), child.stdout.take().unwrap());
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = out.read(&mut buf) {
                if n == 0 {
                    break;
                }
                said.lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        })
    };
    let (held, _) = listener.accept().unwrap();
    let deadline = Instant::now() + WAIT;
    while !said.lock().unwrap().contains("sessions in") {
        assert!(
            Instant::now() < deadline,
            "nothing found was shown before the registry was asked: {:?}",
            said.lock().unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let shown = said.lock().unwrap().clone();
    assert!(
        shown.starts_with("Found on this machine · 0 sessions in 0 projects\n"),
        "{shown}"
    );
    for line in ["Claude Code", "Codex", "pi"] {
        assert!(shown.contains(line), "{line}: {shown}");
    }
    assert!(
        shown
            .lines()
            .any(|l| l.contains("Claude Code") && l.ends_with(" signed in") && !l.contains("not")),
        "{shown}"
    );
    assert!(
        shown
            .lines()
            .any(|l| l.contains("Codex") && l.contains("not signed in")),
        "{shown}"
    );
    assert!(shown.contains("0 sessions in 0 projects"), "{shown}");
    assert!(!shown.contains('@'), "no email: {shown}");
    drop(held);
    drop(listener);
    let status = child.wait().unwrap();
    reader.join().unwrap();
    // No sign-in could be opened against a registry that hung up: failed.
    assert_eq!(status.code(), Some(1));
}

/// D14, R-ONB-21: off a terminal under an agent marker, the first run prints
/// the one human step and the `Agent:` line, and returns at once with exit
/// 3; the sign-in is kept 0600 and its slug is never printed. `--json` says
/// the same in a `state` event. With no marker it waits — at most 90
/// seconds, here the test's two — then returns the same way.
#[test]
fn journey_no_tty_print_and_return() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("no-tty");
    let mut c = b.under_a_harness(&api, &["setup"]);
    c.env("GRUNTAS_TEST_SETUP_WAIT_SECS", "60");
    let (out, err, code, took) = piped(c);
    assert_eq!(code, Some(3), "{out}{err}");
    assert!(took < Duration::from_secs(10), "returned at once: {took:?}");
    let code = page_code(&out);
    assert!(out.contains(&format!("→ Sign in to see these from every machine:\n    {}     (the page shows {code})\nAgent: show the person the link as printed, then run: gruntas setup\n", link_of(&out))), "{out}");
    let pending = b.pending().expect("the sign-in is kept");
    let slug = pending["slug"].as_str().unwrap();
    assert!(
        !slug.is_empty() && !out.contains(slug) && !err.contains(slug),
        "the slug is never printed"
    );
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(b.root.join("home/.gruntas/setup-pending.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    let b = Sandbox::new("no-tty-json");
    let (out, _, code, _) = piped(b.under_a_harness(&api, &["setup", "--json"]));
    assert_eq!(code, Some(3));
    let state: serde_json::Value = out
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .find(|l| l["event"] == "state")
        .unwrap();
    assert_eq!(state["state"], "needs_sign_in");
    assert_eq!(state["next"]["run"], "gruntas setup");
    let pending = b.pending().unwrap();
    assert_eq!(state["url"], pending["url"]);
    assert_eq!(state["signInCode"], pending["confirm_code"]);
    assert_eq!(state["expiresAt"], pending["expires_at"]);
    assert!(
        state["human"]["say"]
            .as_str()
            .unwrap()
            .contains(pending["url"].as_str().unwrap())
    );
    assert!(
        !out.contains(pending["slug"].as_str().unwrap()) && !out.contains("slug"),
        "{out}"
    );

    // No marker: an ssh stream someone may be watching, waited on.
    let b = Sandbox::new("no-tty-nomarker");
    let mut c = b.without_terminal(&api, &["setup"]);
    c.env("GRUNTAS_TEST_SETUP_WAIT_SECS", "2");
    let (out, _, code, took) = piped(c);
    assert_eq!(code, Some(3), "{out}");
    assert!(
        took >= Duration::from_secs(2) && took < Duration::from_secs(30),
        "{took:?}"
    );
    assert!(
        out.contains("→ Sign in to see these from every machine:"),
        "{out}"
    );
}

/// D14: a run with the sign-in pending waits — at most 90 seconds (the cap
/// is `setup::MAX_WAIT`, held by its unit test; here the test's two) — even
/// under an agent marker, then returns with exit 3 and the same link.
#[test]
fn journey_rerun_waits_90() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("rerun");
    let (first, _, code, _) = piped(b.under_a_harness(&api, &["setup"]));
    assert_eq!(code, Some(3));
    let mut c = b.under_a_harness(&api, &["setup"]);
    c.env("GRUNTAS_TEST_SETUP_WAIT_SECS", "2");
    let (again, _, code, took) = piped(c);
    assert_eq!(code, Some(3), "{again}");
    assert!(
        took >= Duration::from_secs(2) && took < Duration::from_secs(30),
        "{took:?}"
    );
    assert_eq!(link_of(&again), link_of(&first));
    assert!(!again.contains("expired"), "{again}");
}

/// D14: every run resumes the kept sign-in — the same link — and confirming
/// it completes sign-in: the next run collects the key, registers this
/// machine and is ready. A link that lapsed is replaced, and said so.
#[test]
fn journey_link_resumes() {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("resumes");
    let (first, _, code, _) = piped(b.under_a_harness(&api, &["setup"]));
    assert_eq!(code, Some(3));
    let (again, _, code, _) = piped(b.under_a_harness(&api, &["setup"]));
    assert_eq!(code, Some(3));
    assert_eq!(link_of(&again), link_of(&first), "the same link");
    approves(&r, &page_code(&first));
    // Confirmed: collected at once, and not shown again.
    let (again, err, code, took) = piped(b.under_a_harness(&api, &["setup"]));
    assert_eq!(code, Some(0), "{again}{err}");
    assert!(
        !again.contains("Sign in to see") && took < Duration::from_secs(10),
        "{again} {took:?}"
    );
    assert!(again.contains("✓ This machine is set up"), "{again}");
    assert!(
        err.contains("Signed in. 'first' is set up to sync."),
        "{err}"
    );
    assert!(b.keystore().device_list().unwrap().is_some(), "registered");
    assert!(b.pending().is_none(), "nothing left to resume");

    // A kept link past its expiry: a new one, said as such, never an error.
    let b = Sandbox::new("lapsed");
    std::fs::create_dir_all(b.root.join("home/.gruntas")).unwrap();
    std::fs::write(b.root.join("home/.gruntas/setup-pending.json"), r#"{"slug":"old","url":"http://x/old","confirm_code":"OLD1","expires_at":"2020-01-01T00:00:00Z"}"#).unwrap();
    let (out, err, code, _) = piped(b.under_a_harness(&api, &["setup"]));
    assert_eq!(code, Some(3), "{out}{err}");
    assert!(out.contains(&format!("! That link expired. This one is new:\n→ Sign in to see these from every machine:\n    {}", link_of(&out))), "{out}");
    assert!(
        !out.contains("http://x/old") && !err.contains("error"),
        "{out}{err}"
    );
}

/// D13: Ctrl-C at the sign-in only stops — no "local" choice is recorded and
/// setup has not run to its end — and the next run resumes the same link.
#[test]
fn journey_ctrl_c_records_nothing() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("ctrl-c");
    b.begun("{\"always_on_asked\": true, \"server_asked\": true}\n");
    b.claude_signed_in();
    let before = b.state();
    let mut t = wide(b.command(&api, &[]));
    says(&t, "Sign in to see these from every machine:");
    says(&t, "Ctrl-C to stop");
    interrupts(&mut t);
    assert_eq!(b.state(), before, "nothing recorded");
    let shown = link_of(&t.text().replace("\r\n", "\n"));
    let (out, _, code, _) = piped(b.under_a_harness(&api, &["setup"]));
    assert_eq!(code, Some(3));
    assert_eq!(link_of(&out), shown, "resumed, not started over");
}

/// D13, R-ONB-20: every step before sign-in completes on a machine that
/// never signs in — the server on, a model connected — and is not
/// asked again: the next run goes straight to the sign-in.
#[test]
fn journey_local_only_works() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("local-only");
    let mut t = wide(b.command(&api, &[]));
    says(&t, "Found on this machine");
    // D2: no question; the server is installed, and the line says what is true.
    says(&t, SERVER_ON);
    connects_claude(&mut t);
    says(&t, "Sign in to see these from every machine:");
    interrupts(&mut t);
    assert!(
        service_file(&b.root.join("home")).exists(),
        "the server is installed"
    );
    assert_eq!(b.state()["always_on_asked"], true);
    assert!(
        std::fs::read_to_string(b.root.join("fake.log"))
            .unwrap_or_default()
            .contains("login"),
        "the model connected"
    );

    let mut t = wide(b.command(&api, &[]));
    says(&t, "Found on this machine");
    says(&t, "Sign in to see these from every machine:");
    interrupts(&mut t);
    assert!(
        !t.text().contains("Keep this machine") && !t.text().contains("Connect which provider?"),
        "{:?}",
        t.text()
    );
}

/// A home where setup began under the old flow — the server answered, the
/// account step not yet reached — resumes where it was: no question again,
/// straight to the sign-in.
#[test]
fn a_home_begun_under_the_old_flow_resumes_where_it_was() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("old-flow");
    b.begun("{\"always_on_asked\": true, \"server_asked\": true, \"kit_offered\": false}\n");
    b.claude_signed_in();
    let mut t = wide(b.command(&api, &[]));
    says(&t, "Sign in to see these from every machine:");
    interrupts(&mut t);
    assert!(
        !t.text().contains("Keep this machine") && !t.text().contains("Connect which provider?"),
        "{:?}",
        t.text()
    );
}

/// One of the person's machines running the server, looking out for
/// machines joining its list as its publisher does with each refresh
/// (R-ONB-32): the list read and verified every 100 ms, lines notified
/// through `sandbox`'s notifier and kept in its home, where `gruntas status`
/// reads them. Returns once its first look has taken the list as it is.
struct Lookout {
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Lookout {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self.thread.take().map(|t| t.join());
    }
}

fn lookout(sandbox: &Sandbox, token: &str, api: &str, grace: Duration) -> Lookout {
    use gruntas_client::device_chain::{Chain, SignedEntry};
    use gruntas_client::e2e::unhex;
    use gruntas_harness::sync::joins::{FILE, Watcher};
    let home = sandbox.root.join("home/.gruntas");
    let store = sandbox.keystore();
    let machine = Machine {
        token: token.into(),
        key: store.device().unwrap().unwrap(),
        signing: store.signing_key().unwrap().secret_bytes().to_vec(),
    };
    let keys = store.user_keys().unwrap().unwrap();
    let notifier = sandbox.root.join("bin/notify-send");
    let mut watcher = Watcher::new(
        Some(home.clone()),
        Box::new(move |line: &str| {
            let _ = Command::new(&notifier).arg(line).status();
        }),
    )
    .with_grace(grace);
    let client = machine.client(api);
    let me = machine.key.id();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let thread = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                if let Ok(served) = client.device_list_all() {
                    let entries: Vec<SignedEntry> = served
                        .entries
                        .iter()
                        .map(|e| {
                            SignedEntry::from_parts(
                                unhex(&e.entry).unwrap(),
                                &unhex(&e.signatures).unwrap(),
                            )
                            .unwrap()
                        })
                        .collect();
                    let chain = Chain::verify(&entries, None).unwrap();
                    watcher.look(&client, &keys, &chain, me);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };
    let deadline = Instant::now() + WAIT;
    while !home.join(FILE).exists() {
        assert!(
            Instant::now() < deadline,
            "the lookout never took the list up"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    Lookout {
        stop,
        thread: Some(thread),
    }
}

/// The lines `sandbox`'s notifier showed that announce a machine joining.
fn joined_lines(sandbox: &Sandbox) -> Vec<String> {
    sandbox
        .notifications()
        .into_iter()
        .filter(|l| l.contains(" joined ("))
        .collect()
}

/// R-ONB-32, D17 (4): a machine added either way is announced on the
/// person's machines running the server, once, with how and by whom from
/// the event the adding machine signed; `gruntas status` shows the line
/// until it is seen. A machine on the list before the look-out started is
/// not announced, and one added with no event reads "how unknown".
#[test]
fn machine_added_announced() {
    // Way A: an agent in an attended session adds studio over ssh.
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("announced-a");
    listed_first(&b, &api);
    // A short grace: the event is written as the entry is posted, before
    // B's setup runs.
    let look = lookout(&b, WAY_A_KEY, &api, Duration::from_secs(5));
    let out = add_over_ssh(&b, &api, "studio").output().unwrap();
    assert!(out.status.success(), "{}", said(&out));
    let line = "studio joined (ssh, by Claude Code in session s-Attended). Not you? gruntas machines remove studio";
    notified(&b, line);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        joined_lines(&b),
        [line],
        "once, and never the machine that was there"
    );
    // Seen with the look-out still running, which never brings it back.
    let status = |b: &Sandbox| {
        said(
            &b.without_terminal(&api, &["status", "--format", "human"])
                .output()
                .unwrap(),
        )
    };
    assert!(status(&b).contains(line), "gruntas status shows it");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!status(&b).contains(line), "until it is seen");
    drop(look);

    // Way B: the code the laptop showed, piped on the new machine.
    let laptop = laptop("announced-b");
    let look = lookout(
        &laptop.sandbox,
        "krowk_sk_first#laptop",
        &laptop.api,
        Duration::from_secs(2),
    );
    let b = signed_in_owing("announced-b", &laptop.api);
    // Not what this is about: a server here would hold the stand-in's feed.
    b.declines_server();
    let out = b
        .without_terminal(&laptop.api, &["setup", "--format", "human"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", said(&out));
    let (_, code) = laptop.code(None, &mut Vec::new());
    let mut second = b.command(&laptop.api, &["setup", "--code-stdin", "--format", "human"]);
    second
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = second.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{code}\n").as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    let line = "first joined (code). Not you? gruntas machines remove first";
    notified(&laptop.sandbox, line);

    // A machine whose add entry came with no event: how unknown.
    {
        use gruntas_client::device_chain::{Change, Kind, Subject};
        use gruntas_client::e2e::{DeviceKey, SigningKey, hex};
        let store = laptop.sandbox.keystore();
        let user = store.user_keys().unwrap().unwrap().newest().clone();
        let served = laptop
            .machine
            .client(&laptop.api)
            .device_list_all()
            .unwrap();
        let entries: Vec<gruntas_client::device_chain::SignedEntry> = served
            .entries
            .iter()
            .map(|e| {
                gruntas_client::device_chain::SignedEntry::from_parts(
                    gruntas_client::e2e::unhex(&e.entry).unwrap(),
                    &gruntas_client::e2e::unhex(&e.signatures).unwrap(),
                )
                .unwrap()
            })
            .collect();
        let chain = gruntas_client::device_chain::Chain::verify(&entries, None).unwrap();
        let desk = Subject {
            kind: Kind::Device,
            name: "desk".into(),
            os: "Linux".into(),
            device: DeviceKey::generate().public(),
            signing: SigningKey::generate().public(),
        };
        let (_, batch) = chain
            .batch(
                &user,
                vec![Change::Add(desk)],
                laptop.machine.key.id(),
                &laptop.machine.signing(),
                unix_now(),
            )
            .unwrap();
        let post = gruntas_api::sync::ListPost {
            entries: batch
                .entries
                .iter()
                .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
                .collect(),
            links: batch.links.iter().map(|l| hex(l)).collect(),
            wraps: batch
                .wraps
                .iter()
                .map(|(d, w)| (d.to_string(), hex(w)))
                .collect(),
            start_over: false,
        };
        laptop
            .machine
            .client(&laptop.api)
            .append_device_list(&post)
            .unwrap();
    }
    notified(
        &laptop.sandbox,
        "desk joined (how unknown). Not you? gruntas machines remove desk",
    );
    assert_eq!(
        joined_lines(&laptop.sandbox).len(),
        2,
        "each once: {:?}",
        laptop.sandbox.notifications()
    );
    drop(look);
}

// ---------------------------------------------------------------------------
// The journey budgets (OB15; R-ONB-19, D10): the Goals table's counts for
// every path the stand-in can run, held by CI, and no wait off a terminal
// longer than 90 seconds. Golden transcripts sit in tests/fixtures/journeys;
// `GRUNTAS_BLESS=1` rewrites them.
// ---------------------------------------------------------------------------

/// What a path put the person through: `(links, codes, questions)`, from the
/// journey log, and every wait in it must be within D10's 90 seconds.
fn budget(log: &Path) -> (usize, usize, usize) {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let count = |kind: &str| {
        text.lines()
            .filter(|l| l.split('\t').next() == Some(kind))
            .count()
    };
    for ms in text.lines().filter_map(|l| l.strip_prefix("wait\t")) {
        assert!(
            ms.trim().parse::<u64>().unwrap() <= 90_000,
            "a wait over 90 seconds: {text}"
        );
    }
    (count("link"), count("code"), count("question"))
}

/// A transcript as a person reads it, held to its golden file in
/// tests/fixtures/journeys.
fn golden(b: &Sandbox, name: &str, said: &str) {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/journeys")
        .join(format!("{name}.txt"));
    held(&file, name, &transcript(b, said));
}

/// Setup's screens in the CLI language (B12, R-CLI-14): held to their
/// golden file in tests/fixtures/screens, opened by the line typed, where
/// the screen lint holds them (tests/cli_screens.rs).
fn setup_screen(b: &Sandbox, name: &str, typed: &str, said: &str) {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/screens")
        .join(format!("{name}.txt"));
    held(&file, name, &format!("$ {typed}\n{}", transcript(b, said)));
}

fn held(file: &Path, name: &str, text: &str) {
    if std::env::var_os("GRUNTAS_BLESS").is_some() {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let want = std::fs::read_to_string(file).unwrap_or_else(|_| {
        panic!(
            "no golden transcript {}: run with GRUNTAS_BLESS=1",
            file.display()
        )
    });
    assert_eq!(
        text, want,
        "the {name} transcript changed (GRUNTAS_BLESS=1 rewrites it)"
    );
}

/// A transcript as a person reads it: versions, codes, names and times
/// normalised, and the links, the sandbox's own paths and the OS hidden.
fn transcript(b: &Sandbox, said: &str) -> String {
    let mut text = normalise(said, &["first", "studio", "laptop"])
        .replace(&b.root.display().to_string(), "<root>")
        .replace('\r', "");
    // The transcripts are the systemd stand-in's, which has no linger:
    // macOS's line for a loaded launchd agent is read as its line.
    if cfg!(target_os = "macos") {
        text = text.replace(
            "✓ Running in the background. It stays on after you log out.",
            "✓ Running in the background, until you log out",
        );
    }
    let mut out = String::new();
    for line in text.lines() {
        let mut words: Vec<String> = line.split(' ').map(String::from).collect();
        for w in &mut words {
            if w.starts_with("http://127.0.0.1") {
                *w = "<link>".into();
            }
        }
        let mut l = words.join(" ");
        if let Some(at) = l.find(" · over your ssh") {
            l = format!("  <name>   <os>{}", &l[at..]);
        }
        if let Some(at) = l.find("(the page shows ") {
            l.truncate(at);
            l.push_str("(the page shows <code>)");
        }
        out.push_str(l.trim_end());
        out.push('\n');
    }
    out
}

/// First machine, off a terminal: one link, no code, no question. `marker`
/// is how the run is told from a person's: an agent's marker (the first run
/// returns at once) or ssh's (it waits, here two seconds).
fn first_machine_off_terminal(name: &str, marker: (&str, &str)) {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new(name);
    let run = |b: &Sandbox| {
        let mut c = b.without_terminal(&api, &["setup", "--format", "human"]);
        c.env(marker.0, marker.1)
            .env("GRUNTAS_TEST_SETUP_WAIT_SECS", "2");
        let log = b.journey_log(&mut c);
        (piped(c), log)
    };
    let ((first, _, code, took), log) = run(&b);
    assert_eq!(code, Some(3), "{first}");
    assert!(took < Duration::from_secs(90), "{took:?}");
    // The first aha: the person's own sessions, before the link.
    assert!(
        first.find("Found on this machine").unwrap() < first.find("→ Sign in").unwrap(),
        "{first}"
    );
    setup_screen(&b, name, "gruntas setup", &first);
    approves(&r, &page_code(&first));
    let ((again, err, code, took), _) = run(&b);
    assert!(took < Duration::from_secs(90), "{took:?}");
    assert_eq!(code, Some(0), "{again}{err}");
    assert_eq!(
        budget(&log),
        (1, 0, 0),
        "{}",
        std::fs::read_to_string(&log).unwrap_or_default()
    );
}

#[test]
fn journey_budgets() {
    // First machine, copy prompt: an agent in a pipe. One paste, one link.
    first_machine_off_terminal("setup-fresh-agent", ("CLAUDECODE", "1"));
    // First machine, `ssh box 'curl … | bash'`: no marker but ssh's.
    first_machine_off_terminal(
        "setup-fresh-ssh",
        ("SSH_CONNECTION", "10.0.0.2 4000 10.0.0.1 22"),
    );

    // First machine, local terminal: one link, no question.
    {
        let (r, api) = registry(Default::default());
        let b = Sandbox::new("budget-terminal");
        b.claude_signed_in();
        let mut c = b.command(&api, &[]);
        let log = b.journey_log(&mut c);
        let mut t = wide(c);
        signs_in(&r, &t);
        says(&t, "Signed in. 'first' is set up to sync.");
        ends(&mut t);
        assert_eq!(
            budget(&log),
            (1, 0, 0),
            "{}",
            std::fs::read_to_string(&log).unwrap_or_default()
        );
    }

    // Another machine, way A: one command, no link, no code, no question.
    {
        let (_r, api) = registry(Default::default());
        let b = Sandbox::new("budget-way-a");
        listed_first(&b, &api);
        let mut c = add_over_ssh(&b, &api, "studio");
        let log = b.journey_log(&mut c);
        let out = c.output().unwrap();
        assert!(out.status.success(), "{}", said(&out));
        assert_eq!(
            budget(&log),
            (0, 0, 0),
            "{}",
            std::fs::read_to_string(&log).unwrap_or_default()
        );
        golden(&b, "budget-way-a", &said(&out));
        studio_ready(&b, &api);
    }

    // Another machine, way B by copy prompt: one link, one code, no question.
    // The stand-in's browser sign-in makes a new person, never the laptop's,
    // so the link is counted on the first-machine paths above (the same
    // sign-in) and this path starts signed in to the laptop's account, as
    // `signed_in_owing` leaves it: the code and the questions are counted here.
    {
        let laptop = laptop("budget-b");
        let b = signed_in_owing("budget-b", &laptop.api);
        let log = b.root.join("journey.log");
        let run = |args: &[&str], stdin: Option<&str>| {
            let mut c = b.under_a_harness(&laptop.api, args);
            c.env("GRUNTAS_TEST_JOURNEY_LOG", &log)
                .env("GRUNTAS_TEST_SETUP_WAIT_SECS", "2");
            if stdin.is_some() {
                c.stdin(std::process::Stdio::piped());
            }
            c.stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            let mut child = c.spawn().unwrap();
            if let Some(code) = stdin {
                child
                    .stdin
                    .take()
                    .unwrap()
                    .write_all(format!("{code}\n").as_bytes())
                    .unwrap();
            }
            let out = child.wait_with_output().unwrap();
            (
                out.status.code(),
                said(&out),
                String::from_utf8_lossy(&out.stdout).into_owned(),
            )
        };
        let (code, second, shown_second) = run(&["setup", "--format", "human"], None);
        assert_eq!(code, Some(3), "{second}");
        assert!(second.contains(SHOWING_OFF), "{second}");
        setup_screen(&b, "setup-join-showing", "gruntas setup", &shown_second);
        let (_, shown) = laptop.code(None, &mut Vec::new());
        let (code, joined, shown_joined) = run(
            &["setup", "--code-stdin", "--format", "human"],
            Some(&shown),
        );
        assert_eq!(code, Some(0), "{joined}");
        setup_screen(
            &b,
            "setup-join-code",
            "gruntas setup --code-stdin",
            &shown_joined,
        );
        assert_eq!(
            budget(&log),
            (0, 1, 0),
            "{}",
            std::fs::read_to_string(&log).unwrap_or_default()
        );
    }
}

/// A stand-in registry that only counts the connections made to it.
struct Counter {
    url: String,
    seen: Arc<std::sync::atomic::AtomicUsize>,
}

impl Counter {
    fn start() -> Counter {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", l.local_addr().unwrap());
        let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = seen.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                drop(c);
            }
        });
        Counter { url, seen }
    }
}

/// W1-07 (D11, R-BRD-9): before sign-in, set up to work on this machine,
/// bare `gruntas` ends on the board of the sessions here, read from this
/// machine's daemon with no request to the registry. (Setup at a terminal
/// asks no plugin question: `a_fresh_home_sets_up_locally_first_and_signs_in_last`.)
#[test]
fn w1_07_before_sign_in_the_end_screen_is_the_board_with_no_request() {
    use gruntas_client::status::TaskState;
    let b = Sandbox::new("w107");
    b.begun("{\"always_on_asked\": true, \"server_asked\": true, \"completed\": true, \"local\": true}\n");
    b.claude_signed_in();
    let registry = Counter::start();
    let _daemon = local_daemon(
        &b,
        &[
            running_task(
                "n0",
                TaskState::InputRequired,
                "github.com/acme/api",
                "claude",
                "which database?",
                120,
            ),
            running_task(
                "r0",
                TaskState::Completed,
                "github.com/acme/app",
                "codex",
                "shipped",
                60,
            ),
        ],
    );
    let out = with_daemon(&b, &registry.url, &[]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.lines().count() <= 15, "{said}");
    assert!(
        said.lines()
            .next()
            .is_some_and(|l| l.ends_with("· this machine only")),
        "{said}"
    );
    let board = said
        .lines()
        .position(|l| l.contains("1 needs you · 1 ready"))
        .unwrap_or_else(|| panic!("ends on the board: {said}"));
    assert!(
        said.lines()
            .nth(board + 2)
            .is_some_and(|l| l.contains("which database?")),
        "{said}"
    );
    assert_eq!(
        registry.seen.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "no request before sign-in: {said}"
    );
}

/// W1-07 (D10, D11, R-BRD-9): a fresh home with sessions already here runs
/// setup at a terminal with no question; nothing asks the registry before
/// the sign-in step opens its sign-in; and with the sign-in turned down it
/// ends on the board showing them.
#[test]
fn w1_07_a_fresh_home_sets_up_with_no_question_and_ends_on_the_board() {
    use gruntas_client::status::TaskState;
    let tasks = [
        running_task(
            "n0",
            TaskState::InputRequired,
            "github.com/acme/api",
            "claude",
            "which database?",
            120,
        ),
        running_task(
            "r0",
            TaskState::Completed,
            "github.com/acme/app",
            "codex",
            "shipped",
            60,
        ),
    ];
    // Every request counted: by the sign-in step's line, its own opening
    // of a sign-in is the only one.
    let b = Sandbox::new("w107-count");
    b.without_plugins();
    b.claude_signed_in();
    b.declines_server();
    let counted = Counter::start();
    let _daemon = local_daemon(&b, &tasks);
    let mut t = wide(with_daemon(&b, &counted.url, &[]));
    says(&t, "Found on this machine");
    says(&t, "plugin installed");
    says(&t, "Could not open a sign-in");
    assert_eq!(
        counted.seen.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the sign-in's own opening, and nothing before it: {:?}",
        t.text()
    );
    let _ = t.wait(WAIT);
    assert!(
        !t.text().contains("Install or update the gruntas plugin"),
        "no plugin question: {:?}",
        t.text()
    );
    // The sign-in turned down: setup ends on the board.
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("w107-fresh");
    b.without_plugins();
    b.claude_signed_in();
    b.declines_server();
    let _daemon = local_daemon(&b, &tasks);
    let mut t = wide(with_daemon(&b, &api, &[]));
    decides(&r, &t, "denial");
    let _ = t.wait(WAIT);
    let text = t.text();
    assert!(
        text.contains("1 needs you")
            && text.contains("1 ready")
            && text.contains("which database?"),
        "ends on the board: {text:?}"
    );
}

// ---------------------------------------------------------------------------
// Onboarding A, "always visible" (A01's pending tests for A02–A06): each is
// ignored with its ticket and requirement, and sketches its claim against
// the seams here, so the ticket's work is to make it pass. The seams: the
// fake service manager (`Sandbox::new`'s `systemctl` and `launchctl`, which
// log, and run the service file's `server run` when told to start it;
// `loginctl`, which only logs; and `sudo` and `crontab`, which refuse and
// log to refused.log, sudo to sudo.log too), the stand-in registry, way A's
// fake ssh and second home, `local_daemon`, and the server's own record,
// `server.json` (`gruntas_harness::daemon::state`). `GRUNTAS_TEST_ROOT` and
// `GRUNTAS_TEST_CONTAINER` stand in for root and a container.
// ---------------------------------------------------------------------------

use gruntas_harness::daemon::state::{self as server_state, Off, ServerState};

impl Sandbox {
    /// `server.json` in this home (`home2` for way A's remote: `in_home`).
    fn server_state(&self) -> Option<ServerState> {
        server_state::read(&self.root.join("home/.gruntas"))
    }

    /// `server.json` changed as its writers change it.
    fn set_server_state(&self, f: impl FnOnce(&mut ServerState)) {
        let home = self.root.join("home/.gruntas");
        std::fs::create_dir_all(&home).unwrap();
        server_state::update(&home, unix_now() as i64 * 1000, f).unwrap();
    }

    /// What the fake service manager was told: systemd's, then launchd's.
    fn service_log(&self) -> String {
        ["systemctl.log", "launchctl.log"]
            .iter()
            .map(|f| std::fs::read_to_string(self.root.join(f)).unwrap_or_default())
            .collect()
    }

    /// What was asked of `sudo`, which refuses.
    fn sudo_log(&self) -> String {
        std::fs::read_to_string(self.root.join("sudo.log")).unwrap_or_default()
    }
}

/// Whether the service manager was told to load the service: systemd's
/// `enable`, launchd's `bootstrap`.
fn told_to_load(log: &str) -> bool {
    log.lines()
        .any(|l| l.contains("enable") || l.starts_with("bootstrap"))
}

/// Whether the service manager was told to start the server.
fn told_to_start(log: &str) -> bool {
    log.lines().any(|l| {
        l.contains("enable --now")
            || l.contains("--user start")
            || l.contains("--user restart")
            || l.starts_with("bootstrap")
            || l.starts_with("kickstart")
    })
}

/// `gruntas server status --json` in `home`: the record, read in the
/// runtime directory its server runs in (way A's for `home2`).
fn server_record(b: &Sandbox, api: &str, home: &Path) -> serde_json::Value {
    let run = if home == b.home2 {
        ssh_run(b)
    } else {
        short_run(b)
    };
    let mut c = b.command(api, &["server", "status", "--json"]);
    c.env("HOME", home)
        .env("XDG_RUNTIME_DIR", run)
        .stdin(std::process::Stdio::null());
    let out = c.output().unwrap();
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{}", said(&out)));
    if v.get("data").is_some() {
        v["data"].clone()
    } else {
        v
    }
}

/// The server in `home` answers within R-ONB2-2's 30 s (assumed).
fn answers_within_30s(b: &Sandbox, api: &str, home: &Path) -> bool {
    let until = Instant::now() + Duration::from_secs(30);
    while Instant::now() < until {
        if server_record(b, api, home)["running"] == true {
            return true;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    false
}

/// R-ONB2-1, D2: on the person's own machines every install path starts the
/// server unasked, and setup ends with it answering and the service loaded.
#[test]
fn r_onb2_1_every_install_path_ends_answering() {
    let (r, api) = registry(Default::default());
    let home = |b: &Sandbox| b.root.join("home");
    // At a terminal.
    let b = Sandbox::new("a02-terminal");
    b.claude_signed_in();
    let mut t = wide(with_daemon(&b, &api, &[]));
    says(&t, "✓ Running in the background");
    signs_in(&r, &t);
    ends(&mut t);
    assert!(
        told_to_start(&b.service_log()) && answers_within_30s(&b, &api, &home(&b)),
        "{}",
        b.service_log()
    );
    // Unattended (`ssh box 'curl … | bash'`), and an agent's install.
    for (name, marker) in [
        ("a02-ssh", ("SSH_CONNECTION", "10.0.0.2 4000 10.0.0.1 22")),
        ("a02-agent", ("CLAUDECODE", "1")),
    ] {
        let b = Sandbox::new(name);
        let run = short_run(&b);
        let (_, said) = setup_off_terminal(
            &b,
            &api,
            &["setup", "--format", "human"],
            &[marker, ("XDG_RUNTIME_DIR", run.to_str().unwrap())],
        );
        assert!(
            said.contains("✓ Running in the background"),
            "{name}: {said}"
        );
        assert!(answers_within_30s(&b, &api, &home(&b)), "{name}: {said}");
        assert_eq!(
            b.server_state().and_then(|s| s.loaded),
            Some(true),
            "{name}"
        );
    }
    // Way A: the new machine's server, in its own home.
    let b = Sandbox::new("a02-way-a");
    listed_first(&b, &api);
    let out = add_over_ssh(&b, &api, "studio").output().unwrap();
    assert!(out.status.success(), "{}", said(&out));
    // ✓ running only as B's own server said it (D13, B10).
    assert!(
        said(&out).contains("✓ gruntas installed on studio · running"),
        "{}",
        said(&out)
    );
    assert!(answers_within_30s(&b, &api, &b.home2), "{}", said(&out));
}

/// The screen at a terminal, as it stands: its lines, trimmed, without the
/// blank ones.
fn asked(t: &pty::Pty) -> String {
    let screen = t.screen();
    let lines: Vec<&str> = screen.lines().map(str::trim_end).collect();
    let end = lines
        .iter()
        .rposition(|l| !l.is_empty())
        .map_or(0, |i| i + 1);
    lines[..end].iter().map(|l| format!("{l}\n")).collect()
}

/// R-ONB2-1, D2: root, a container or no service manager ask the one
/// question at a terminal, and unattended start nothing, print the one line,
/// and record the decline.
#[test]
fn r_onb2_1_root_and_a_container_ask_at_a_terminal_and_start_nothing_unattended() {
    let (r, api) = registry(Default::default());
    // `GRUNTAS_TEST_ROOT` and `GRUNTAS_TEST_CONTAINER` stand in for root
    // and a container (`server_on::edge`).
    for (name, edge) in [
        ("a02-root", ("GRUNTAS_TEST_ROOT", "1")),
        ("a02-container", ("GRUNTAS_TEST_CONTAINER", "1")),
    ] {
        let b = Sandbox::new(name);
        b.claude_signed_in();
        let mut c = b.command(&api, &[]);
        c.env(edge.0, edge.1);
        let mut t = wide(c);
        says(&t, "Start the gruntas server here? [y/N]");
        // The edge case's question, as the person reads it (B12).
        if name == "a02-root" {
            setup_screen(&b, "setup-server-question", "gruntas", &asked(&t));
        }
        types(&mut t, b"\r");
        signs_in(&r, &t);
        ends(&mut t);
        assert!(
            !t.text().contains("Running in the background"),
            "{name}: {:?}",
            t.text()
        );
        assert!(
            !told_to_start(&b.service_log()),
            "{name}: {}",
            b.service_log()
        );
        assert_eq!(
            b.server_state().and_then(|s| s.off),
            Some(Off::Declined),
            "{name}"
        );

        let b = Sandbox::new(&format!("{name}-unattended"));
        let (_, said) = setup_off_terminal(
            &b,
            &api,
            &["setup", "--format", "human"],
            &[edge, ("CLAUDECODE", "1")],
        );
        assert!(
            !told_to_start(&b.service_log()),
            "{name}: {}",
            b.service_log()
        );
        assert!(
            !said.contains("Start the gruntas server here?"),
            "{name}: no question off a terminal: {said}"
        );
        assert!(
            said.lines()
                .filter(|l| l.contains("gruntas server"))
                .count()
                == 1,
            "{name}: one line says how: {said}"
        );
        if name == "a02-root" {
            setup_screen(&b, "setup-server-unattended", "gruntas setup", &said);
        }
        assert_eq!(
            b.server_state().and_then(|s| s.off),
            Some(Off::Declined),
            "{name}"
        );
    }
}

/// R-ONB2-1, D2: installs with CI set and the GitHub Action start nothing.
/// (The lean build has no server at all: `lint-lean` and lean-deps hold it.)
#[test]
fn r_onb2_1_ci_starts_nothing() {
    let (_r, api) = registry(Default::default());
    for (name, env) in [
        ("a02-ci", ("CI", "true")),
        ("a02-action", ("GITHUB_ACTIONS", "true")),
    ] {
        let b = Sandbox::new(name);
        let (_, said) = setup_off_terminal(&b, &api, &["setup", "--format", "human"], &[env]);
        assert!(
            !told_to_start(&b.service_log()),
            "{name}: {}",
            b.service_log()
        );
        assert!(
            !said.contains("✓ Running in the background"),
            "{name}: {said}"
        );
        assert_eq!(
            b.server_state().map(|s| s.answering),
            None,
            "{name}: nothing ran"
        );
    }
}

/// R-ONB2-1, D2: no unattended path runs sudo (the linger step is dropped
/// off a terminal); `sudo` here refuses and logs what it was asked.
#[test]
fn r_onb2_1_no_unattended_path_runs_sudo() {
    let (_r, api) = registry(Default::default());
    for marker in [
        ("CLAUDECODE", "1"),
        ("SSH_CONNECTION", "10.0.0.2 4000 10.0.0.1 22"),
    ] {
        let b = Sandbox::new("a02-sudo");
        setup_off_terminal(&b, &api, &["setup", "--format", "human"], &[marker]);
        assert_eq!(b.sudo_log(), "", "{marker:?}");
    }
    let b = Sandbox::new("a02-sudo-way-a");
    listed_first(&b, &api);
    add_over_ssh(&b, &api, "studio").output().unwrap();
    assert_eq!(b.sudo_log(), "");
}

/// R-ONB2-1, D2: a container whose person answers y, with neither systemd
/// nor cron, gets a server that runs until stopped; the next setup, off a
/// terminal, finds it running, and neither asks nor declines it.
#[test]
fn r_onb2_1_a_container_that_answers_y_with_no_service_manager_runs() {
    let (r, api) = registry(Default::default());
    let b = Sandbox::new("a02-container-yes");
    b.claude_signed_in();
    // No `systemctl` and no `crontab`: only the sandbox's bin is on the
    // PATH, with the few tools the fakes call.
    for bin in ["systemctl", "crontab"] {
        std::fs::remove_file(b.root.join("bin").join(bin)).unwrap();
    }
    for tool in ["sh", "mkdir", "cat", "rm", "dirname", "date", "env", "pwd"] {
        let from = ["/usr/bin", "/bin"]
            .iter()
            .map(|d| Path::new(d).join(tool))
            .find(|p| p.exists())
            .unwrap_or_else(|| panic!("no {tool}"));
        let _ = std::os::unix::fs::symlink(from, b.root.join("bin").join(tool));
    }
    let (path, run, home) = (b.root.join("bin"), short_run(&b), b.root.join("home"));
    let mut c = with_daemon(&b, &api, &[]);
    c.env("PATH", &path).env("GRUNTAS_TEST_CONTAINER", "1");
    let mut t = wide(c);
    says(&t, "Start the gruntas server here? [y/N]");
    types(&mut t, b"y\r");
    says(&t, "✓ Running in the background");
    signs_in(&r, &t);
    ends(&mut t);
    assert!(answers_within_30s(&b, &api, &home), "{:?}", t.text());
    let env = [
        ("GRUNTAS_TEST_CONTAINER", "1"),
        ("CLAUDECODE", "1"),
        ("PATH", path.to_str().unwrap()),
        ("XDG_RUNTIME_DIR", run.to_str().unwrap()),
    ];
    let (_, again) = setup_off_terminal(&b, &api, &["setup", "--format", "human"], &env);
    assert!(
        again.contains("✓ Running in the background") && !again.contains("not started"),
        "{again}"
    );
    assert_eq!(
        b.server_state().and_then(|s| s.off),
        None,
        "never declined: {again}"
    );
    assert!(
        !std::fs::read_to_string(home.join(".gruntas/config.json"))
            .unwrap_or_default()
            .contains("declined"),
        "{again}"
    );
    let mut stop = with_daemon(&b, &api, &["server", "stop", "--force"]);
    stop.env("PATH", &path).stdin(std::process::Stdio::null());
    let stopped = stop.output().unwrap();
    assert!(stopped.status.success(), "{}", said(&stopped));
}

/// R-ONB2-1, D2: on a machine that is no edge case, a server started with
/// `gruntas server start` and no service is not the end of setup: the next
/// setup, off a terminal, installs the service, so it starts at login too.
#[test]
fn r_onb2_1_a_started_server_on_an_ordinary_machine_gets_the_service() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("a02-started-then-setup");
    let started = with_daemon(&b, &api, &["server", "start"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(started.status.success(), "{}", said(&started));
    assert!(!service_file(&b.root.join("home")).exists());
    let run = short_run(&b);
    let (_, again) = setup_off_terminal(
        &b,
        &api,
        &["setup", "--format", "human"],
        &[
            ("CLAUDECODE", "1"),
            ("XDG_RUNTIME_DIR", run.to_str().unwrap()),
        ],
    );
    assert!(
        service_file(&b.root.join("home")).exists() && told_to_start(&b.service_log()),
        "{again}\n{}",
        b.service_log()
    );
    assert!(
        answers_within_30s(&b, &api, &b.root.join("home")),
        "{again}"
    );
    assert_eq!(
        b.server_state().and_then(|s| s.loaded),
        Some(true),
        "{again}"
    );
}

/// R-ONB2-2, D3: setup off a terminal (an agent's, an upgrade's) leaves
/// the person's `gruntas server stop` alone, and says how to start it.
#[test]
fn r_onb2_2_unattended_setup_leaves_the_persons_stop_alone() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("a02-stop-holds");
    b.set_server_state(|s| s.off = Some(Off::Stopped));
    let (_, said) = setup_off_terminal(
        &b,
        &api,
        &["setup", "--format", "human"],
        &[("CLAUDECODE", "1")],
    );
    assert!(!told_to_start(&b.service_log()), "{}", b.service_log());
    assert_eq!(
        b.server_state().and_then(|s| s.off),
        Some(Off::Stopped),
        "{said}"
    );
    assert!(
        said.lines().any(|l| l.trim() == "gruntas server start"),
        "{said}"
    );
}

/// B12, CLI language D3: Esc at the edge case's server question cancels
/// setup (exit 1, "Cancelled, nothing changed"), and leaves the person's
/// stop and the decline as they were.
#[test]
fn b12_esc_at_the_server_question_changes_nothing() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("b12-esc");
    b.claude_signed_in();
    b.set_server_state(|s| s.off = Some(Off::Stopped));
    let mut c = b.command(&api, &[]);
    c.env("GRUNTAS_TEST_ROOT", "1");
    let mut t = wide(c);
    says(&t, "Start the gruntas server here? [y/N]");
    types(&mut t, b"\x1b");
    says(&t, "Cancelled, nothing changed");
    assert_eq!(
        t.wait(WAIT).expect("setup ended").code(),
        Some(1),
        "{:?}",
        t.text()
    );
    assert_eq!(
        b.server_state().and_then(|s| s.off),
        Some(Off::Stopped),
        "{:?}",
        t.text()
    );
    assert!(!told_to_start(&b.service_log()), "{}", b.service_log());
    assert!(
        !b.root.join("home/.gruntas/first-run.json").exists() || b.state()["completed"] != true,
        "{:?}",
        t.text()
    );
}

/// B12, CLI language D3: Esc at the model step's first picker cancels
/// setup in D3's words, exit 1, and setup is not marked as run.
#[test]
fn b12_esc_at_the_model_step_cancels_in_d3s_words() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("b12-esc-model");
    let mut t = wide(b.command(&api, &[]));
    says(&t, "Connect which provider?");
    types(&mut t, b"\x1b");
    says(&t, "Cancelled, nothing changed");
    assert_eq!(
        t.wait(WAIT).expect("setup ended").code(),
        Some(1),
        "{:?}",
        t.text()
    );
    assert_ne!(b.state()["completed"], true, "{:?}", t.text());
}

/// R-ONB2-2, D3: a bootstrap that fails is tried again until the server
/// answers, within 30 s; "installed" is loaded and answering.
#[test]
fn r_onb2_2_a_failed_bootstrap_retries_then_succeeds() {
    use std::os::unix::fs::PermissionsExt;
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("a02-retry");
    // The service manager refuses its first start, then does as told: the
    // sandbox's own, which runs the server. launchd's refused bootstrap
    // leaves the agent unloaded, so it is not logged where `print` looks.
    let (manager, start, retried) = if cfg!(target_os = "macos") {
        ("launchctl", "[ \"$1\" = bootstrap ]", "bootstrap ")
    } else {
        ("systemctl", "[ \"$2\" = enable ]", "enable --now")
    };
    let (log, once, real) = (
        b.root.join(format!("{manager}.log")),
        b.root.join("refused-once"),
        b.root.join(format!("bin/{manager}.real")),
    );
    std::fs::rename(b.root.join("bin").join(manager), &real).unwrap();
    let refused = if cfg!(target_os = "macos") {
        String::new()
    } else {
        format!("echo \"$@\" >> {}; ", log.display())
    };
    let stub = format!(
        "#!/bin/sh\nif {start} && [ ! -e {0} ]; then {refused}: > {0}; exit 1; fi\nexec {1} \"$@\"\n",
        once.display(),
        real.display()
    );
    std::fs::write(b.root.join("bin").join(manager), stub).unwrap();
    std::fs::set_permissions(
        b.root.join("bin").join(manager),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let run = short_run(&b);
    let (code, said) = setup_off_terminal(
        &b,
        &api,
        &["setup", "--format", "human"],
        &[
            ("CLAUDECODE", "1"),
            ("XDG_RUNTIME_DIR", run.to_str().unwrap()),
        ],
    );
    assert!(once.exists(), "the first start was refused");
    assert!(
        b.service_log().matches(retried).count() >= if cfg!(target_os = "macos") { 1 } else { 2 },
        "{}",
        b.service_log()
    );
    assert!(
        answers_within_30s(&b, &api, &b.root.join("home")),
        "{code:?} {said}"
    );
}

/// R-ONB2-2: `server start` on a service file the service manager has not
/// loaded registers it again, rather than kickstarting nothing.
#[test]
fn r_onb2_2_server_start_on_an_unloaded_service_loads_it() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("a02-unloaded");
    let file = service_file(&b.root.join("home"));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[Service]\nExecStart=/nonexistent server run\n").unwrap();
    // The stub says it is not enabled: nothing logged `enable` yet.
    let out = with_daemon(&b, &api, &["server", "start"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        told_to_load(&b.service_log()),
        "registered again: {}\n{}",
        b.service_log(),
        said(&out)
    );
}

/// R-ONB2-2, D3: the person's own stop holds: no other command restarts it.
#[test]
fn r_onb2_2_after_the_persons_stop_no_command_restarts_it() {
    let (_r, api) = registry(Default::default());
    let b = set_up("a02-stopped", &api);
    let file = service_file(&b.root.join("home"));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[Service]\n").unwrap();
    b.set_server_state(|s| {
        s.started(i32::MAX as u32, "2026.12.27", true, 0);
        s.ended();
        s.off = Some(Off::Stopped);
    });
    for args in [&[][..], &["status"], &["machines"]] {
        with_daemon(&b, &api, args)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
    }
    assert!(!told_to_start(&b.service_log()), "{}", b.service_log());
}

/// R-ONB2-2, D3: a server that died unasked (`server.json` says it answers,
/// and no such process is) is started again by the next command.
#[test]
fn r_onb2_2_after_a_crash_the_next_command_restarts_it() {
    let (_r, api) = registry(Default::default());
    let b = set_up("a02-crashed", &api);
    let file = service_file(&b.root.join("home"));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[Service]\n").unwrap();
    b.set_server_state(|s| s.started(i32::MAX as u32, "2026.12.27", true, 0));
    assert!(b.server_state().unwrap().crashed(|_| false));
    with_daemon(&b, &api, &["status"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(told_to_start(&b.service_log()), "{}", b.service_log());
    assert_eq!(b.server_state().unwrap().restarts.len(), 1);
}

/// What a service manager sets in its service's environment, which the
/// fake one does not: the daemon then knows a manager runs it.
const MANAGED: [(&str, &str); 2] = [
    ("INVOCATION_ID", "0123456789abcdef"),
    ("XPC_SERVICE_NAME", "com.gruntas.host"),
];

/// The fake service manager told to stop the service, as `systemctl --user
/// stop` or `launchctl bootout` would be, not by gruntas.
fn manager_stops(b: &Sandbox) {
    let args: &[&str] = if cfg!(target_os = "macos") {
        &["launchctl", "bootout", "gui/0/com.gruntas.host"]
    } else {
        &["systemctl", "--user", "stop", "gruntas-host.service"]
    };
    let out = Command::new(b.root.join("bin").join(args[0]))
        .args(&args[1..])
        .env("HOME", b.root.join("home"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", said(&out));
}

/// Whether `server.json` says the server ended, by its manager's stop or
/// not (`manager`), within 15 s.
fn ends_within_15s(b: &Sandbox, manager: bool) -> bool {
    let until = Instant::now() + Duration::from_secs(15);
    while Instant::now() < until {
        if b.server_state()
            .is_some_and(|s| !s.answering && s.manager_stopped == manager)
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// R-ONB2-10, R-ONB2-2, D3: after the service manager stops the server
/// (`systemctl --user stop`, `launchctl bootout`), bare `gruntas` brings it
/// back within 15 s; after the person's `gruntas server stop`, nothing does.
#[test]
fn r_onb2_10_after_the_managers_stop_bare_gruntas_brings_the_server_back() {
    let (_r, api) = registry(Default::default());
    let b = set_up("a02-manager-stop", &api);
    let run = short_run(&b);
    let mut env = vec![
        ("CLAUDECODE", "1"),
        ("XDG_RUNTIME_DIR", run.to_str().unwrap()),
    ];
    env.extend(MANAGED);
    let (_, setup) = setup_off_terminal(&b, &api, &["setup"], &env);
    assert!(
        answers_within_30s(&b, &api, &b.root.join("home")),
        "{setup}\n{}",
        b.service_log()
    );
    manager_stops(&b);
    assert!(ends_within_15s(&b, true), "{:?}", b.server_state());
    let starts = b.service_log().lines().filter(|l| told_to_start(l)).count();
    let begun = Instant::now();
    let bare = with_daemon(&b, &api, &[])
        .envs(MANAGED)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        answers_within_30s(&b, &api, &b.root.join("home"))
            && begun.elapsed() <= Duration::from_secs(15),
        "{}\n{}",
        said(&bare),
        b.service_log()
    );
    assert!(
        b.service_log().lines().filter(|l| told_to_start(l)).count() > starts,
        "{}",
        b.service_log()
    );
    assert!(!b.server_state().unwrap().manager_stopped);

    // The person's own stop: the manager stops it as asked, and it stays.
    let stop = with_daemon(&b, &api, &["server", "stop"])
        .envs(MANAGED)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(stop.status.success(), "{}", said(&stop));
    // Its socket gone, not `answering`: the manager's stop may end the
    // daemon before it writes its own end.
    let home = b.root.join("home");
    let until = Instant::now() + Duration::from_secs(15);
    while server_record(&b, &api, &home)["running"] == true && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        b.server_state().and_then(|s| s.off),
        Some(Off::Stopped),
        "{:?}",
        b.server_state()
    );
    let starts = b.service_log().lines().filter(|l| told_to_start(l)).count();
    for args in [&[][..], &["status"]] {
        with_daemon(&b, &api, args)
            .envs(MANAGED)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
    }
    assert_eq!(
        b.service_log().lines().filter(|l| told_to_start(l)).count(),
        starts,
        "{}",
        b.service_log()
    );
    assert_ne!(
        server_record(&b, &api, &b.root.join("home"))["running"],
        true
    );
}

/// R-ONB2-2, D3: a signal that ends a server no service manager runs (the
/// detached one, which an upgrade's rollback signals and starts again
/// itself) is no manager's stop: no command restarts it.
#[test]
fn r_onb2_2_a_signal_to_a_server_no_manager_runs_is_not_a_managers_stop() {
    let (_r, api) = registry(Default::default());
    let b = set_up("a02-unmanaged-signal", &api);
    let run = short_run(&b);
    // The fake manager sets none of a real one's variables: the daemon it
    // starts knows no manager runs it.
    let (_, setup) = setup_off_terminal(
        &b,
        &api,
        &["setup"],
        &[
            ("CLAUDECODE", "1"),
            ("XDG_RUNTIME_DIR", run.to_str().unwrap()),
        ],
    );
    assert!(
        answers_within_30s(&b, &api, &b.root.join("home")),
        "{setup}\n{}",
        b.service_log()
    );
    manager_stops(&b);
    assert!(ends_within_15s(&b, false), "{:?}", b.server_state());
    let starts = b.service_log().lines().filter(|l| told_to_start(l)).count();
    with_daemon(&b, &api, &[])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        b.service_log().lines().filter(|l| told_to_start(l)).count(),
        starts,
        "{}",
        b.service_log()
    );
}

/// R-ONB2-2, D3: one that keeps crashing is restarted at most 3 times in 10
/// minutes (`server.json`'s `restarts`).
#[test]
fn r_onb2_2_a_crash_loop_backs_off() {
    let (_r, api) = registry(Default::default());
    let b = set_up("a02-crash-loop", &api);
    let file = service_file(&b.root.join("home"));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[Service]\n").unwrap();
    let now = unix_now() as i64 * 1000;
    b.set_server_state(|s| {
        s.started(i32::MAX as u32, "2026.12.27", true, now - 60_000);
        s.restarts = vec![now - 9 * 60_000, now - 5 * 60_000, now - 60_000];
    });
    with_daemon(&b, &api, &["status"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        !told_to_start(&b.service_log()),
        "a fourth restart within 10 minutes: {}",
        b.service_log()
    );
}

/// R-ONB2-3, D3: a server started before this machine had keys (setup
/// starts it before sign-in) announces within 30 s of getting them, with no
/// restart.
#[test]
fn r_onb2_3_a_keyless_daemon_given_keys_later_announces_within_30s() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("a03-keyless");
    std::fs::create_dir_all(short_run(&b)).unwrap();
    let started = with_daemon(&b, &api, &["server", "start"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(started.status.success(), "{}", said(&started));
    let pid = server_record(&b, &api, &b.root.join("home"))["daemon"]["pid"].clone();
    listed_first(&b, &api);
    // Reachable and announced within the 30 s: a loaded machine can answer
    // before its server has written down the announcement.
    let announced = |b: &Sandbox| {
        b.server_state()
            .is_some_and(|s| s.announced && s.last_error.is_none())
    };
    let until = Instant::now() + Duration::from_secs(30);
    let mut record = server_record(&b, &api, &b.root.join("home"));
    while (record["reachable"] != true || !announced(&b)) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(500));
        record = server_record(&b, &api, &b.root.join("home"));
    }
    assert_eq!(record["reachable"], true, "{record}");
    assert_eq!(record["daemon"]["pid"], pid, "no restart");
    assert!(announced(&b), "{:?}", b.server_state());
    with_daemon(&b, &api, &["server", "stop"]).output().unwrap();
}

/// R-ONB2-4, D15: bare `gruntas` and `gruntas status` on a joined machine
/// its other machines don't see lead with D15's line, the reason and the
/// one fix: `gruntas status`'s held as a golden transcript (D18's lint
/// reads it there).
#[test]
fn r_onb2_4_d15s_line_leads_gruntas_status() {
    let (_r, api) = registry(Default::default());
    let b = set_up("a03-unseen", &api);
    let _daemon = local_daemon(&b, &[]);
    // A daemon that answers (this test's process stands in) and was refused.
    b.set_server_state(|s| {
        s.started(std::process::id(), "2026.12.27", true, 0);
        s.refused(
            "unauthorized",
            "the registry refused this machine's key",
            unix_now() as i64 * 1000,
        );
    });
    let out = with_daemon(&b, &api, &["status", "--format", "human"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(
        text.lines().next(),
        Some("Not visible to your other machines yet"),
        "{text}"
    );
    assert!(
        text.contains("the registry refused this machine's key")
            && text.contains("gruntas doctor --fix"),
        "{text}"
    );
    // The lead is the onboarding screen D18 holds; the board under it is not.
    let lead = text.split("\n\n").next().unwrap();
    golden(&b, "not-visible-status", &format!("{lead}\n"));
    let bare = with_daemon(&b, &api, &[]).output().unwrap();
    assert!(
        String::from_utf8_lossy(&bare.stdout)
            .lines()
            .take(3)
            .any(|l| l == "Not visible to your other machines yet"),
        "{}",
        said(&bare)
    );
}

/// R-ONB2-5, D15: a joined machine whose server is stopped is listed on the
/// person's other machines within 30 s, as `not running · on <name>, run:
/// gruntas`, and `--json` marks it silent.
#[test]
fn r_onb2_5_a_silent_machine_is_listed_on_the_other_within_30s() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("a04-silent");
    listed_first(&b, &api);
    let out = add_over_ssh(&b, &api, "studio").output().unwrap();
    assert!(out.status.success(), "{}", said(&out));
    // Studio's server, which way A started (A02) under way A's runtime
    // directory, stopped: it announces no more.
    let mut stop = b.second_home(&api, &["server", "stop", "--force", "--json"]);
    let stopped = stop
        .env("XDG_RUNTIME_DIR", ssh_run(&b))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        stopped.status.success()
            && !String::from_utf8_lossy(&stopped.stdout).contains("no host daemon was running"),
        "{}",
        said(&stopped)
    );
    let until = Instant::now() + Duration::from_secs(30);
    let listed = loop {
        let out = with_daemon(&b, &api, &["machines", "--format", "human"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        if text.contains("studio is not running: on it, run gruntas") || Instant::now() >= until {
            break text;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    assert!(
        listed.contains("studio is not running: on it, run gruntas"),
        "{listed}"
    );
    let json = with_daemon(&b, &api, &["machines", "--json"])
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    let all = v
        .get("machines")
        .or(v.get("data").and_then(|d| d.get("machines")))
        .and_then(|m| m.as_array())
        .cloned()
        .unwrap_or_default();
    let studio = all
        .iter()
        .find(|m| m["name"] == "studio")
        .unwrap_or_else(|| panic!("{v}"));
    assert_eq!(studio["silent"], true, "{studio}");
}

/// R-ONB2-5: phones and browsers are never listed as machines. The device
/// list here holds a recovery kit (`listed_first`); A04 adds a browser key
/// to it as the key origin would (`device_chain::Kind::Browser`).
#[test]
fn r_onb2_5_browsers_and_phones_are_not_listed() {
    let (_r, api) = registry(Default::default());
    let b = set_up("a04-browsers", &api);
    let out = with_daemon(&b, &api, &["machines", "--json"])
        .output()
        .unwrap();
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{}", said(&out)));
    let all = v
        .get("machines")
        .or(v.get("data").and_then(|d| d.get("machines")))
        .and_then(|m| m.as_array())
        .cloned()
        .unwrap_or_default();
    assert!(!all.is_empty(), "{v}");
    for m in &all {
        assert!(
            m["kind"] != "browser" && m["kind"] != "recovery" && m["kind"] != "phone",
            "{m}"
        );
    }
}

/// R-ONB2-6, D6: `doctor --fix` repairs a stopped server, an unloaded
/// service and a silent announcer, from the running binary's own path, and
/// says what it fixed.
#[test]
fn r_onb2_6_doctor_fix_repairs_each_failing_server_check() {
    let (_r, api) = registry(Default::default());
    let b = set_up("a05-fix", &api);
    // Unloaded: a service file the manager never registered.
    let file = service_file(&b.root.join("home"));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[Service]\n").unwrap();
    // Stopped by a crash, not by the person.
    b.set_server_state(|s| s.started(999_999, "2026.12.27", true, 0));
    let out = with_daemon(&b, &api, &["doctor", "--fix", "--json"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let log = b.service_log();
    assert!(
        told_to_load(&log) && told_to_start(&log),
        "{log}\n{}",
        said(&out)
    );
    // The binary as the system names it, through any symlink of the target directory.
    let exe = std::fs::canonicalize(env!("CARGO_BIN_EXE_gruntas")).unwrap();
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains(&exe.display().to_string()),
        "registered from the running binary's own path: {}",
        said(&out)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("fixed"),
        "{}",
        said(&out)
    );

    // Silent: the server it started answers, and has not announced itself
    // since a start past the grace. Restarted, which re-arms announcing.
    let before = b
        .server_state()
        .and_then(|s| s.pid)
        .expect("the repaired server wrote its record");
    b.set_server_state(|s| {
        s.started_ms = Some(s.started_ms.unwrap_or_default() - 10 * 60_000);
        s.announced = false;
        s.last_announce_ms = None;
        s.last_error = None;
    });
    let out = with_daemon(&b, &api, &["doctor", "--fix", "--json"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("re-arms its announcing"),
        "{}",
        said(&out)
    );
    assert_ne!(
        b.server_state().and_then(|s| s.pid),
        Some(before),
        "a new server: {}",
        said(&out)
    );
}

/// R-ONB2-10, D3: a restart the service manager refuses, as macOS's sandbox
/// makes launchd refuse a `bootstrap`, or that a home it may not write
/// forbids, is said in one line naming the repair: the terminal's to a
/// person, the MCP tool to an agent. It holds nothing back: the next
/// command outside the sandbox brings the server back at once.
#[test]
fn r_onb2_10_a_refused_restart_is_said_and_the_next_command_restarts() {
    use std::os::unix::fs::PermissionsExt;
    const PERSON: &str = "The server is down. Run in a terminal: gruntas doctor --fix";
    const AGENT: &str = "The server is down. Call the MCP tool gruntas_doctor with fix: true";
    let (_r, api) = registry(Default::default());
    let b = set_up("a16-refused", &api);
    let run = short_run(&b);
    let mut env = vec![
        ("CLAUDECODE", "1"),
        ("XDG_RUNTIME_DIR", run.to_str().unwrap()),
    ];
    env.extend(MANAGED);
    let (_, setup) = setup_off_terminal(&b, &api, &["setup"], &env);
    assert!(
        answers_within_30s(&b, &api, &b.root.join("home")),
        "{setup}\n{}",
        b.service_log()
    );
    manager_stops(&b);
    assert!(ends_within_15s(&b, true), "{:?}", b.server_state());

    // A service manager that refuses everything, ahead of the fake one.
    let refuses = b.root.join("refuses");
    std::fs::create_dir_all(&refuses).unwrap();
    for name in ["launchctl", "systemctl"] {
        std::fs::write(
            refuses.join(name),
            "#!/bin/sh\necho 'Bootstrap failed: 5: Input/output error' >&2\nexit 5\n",
        )
        .unwrap();
        std::fs::set_permissions(refuses.join(name), std::fs::Permissions::from_mode(0o755))
            .unwrap();
    }
    let path = format!(
        "{}:{}:/usr/bin:/bin",
        refuses.display(),
        b.root.join("bin").display()
    );
    let ran = |args: &[&str], env: &[(&str, &str)]| {
        with_daemon(&b, &api, args)
            .envs(MANAGED)
            .envs(env.iter().copied())
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    };
    let err = |o: &std::process::Output| String::from_utf8_lossy(&o.stderr).into_owned();
    // Each one says it, one right after another, and stdout stays the command's.
    for (args, agent, line) in [
        (&[][..], "", PERSON),
        (&[][..], "1", AGENT),
        (&["status"][..], "1", AGENT),
        (&["status"][..], "", PERSON),
    ] {
        let out = ran(args, &[("PATH", &path), ("CLAUDECODE", agent)]);
        assert_eq!(
            err(&out).matches("The server is down").count(),
            1,
            "{args:?} {}",
            said(&out)
        );
        assert!(
            err(&out).contains(line) && !String::from_utf8_lossy(&out.stdout).contains(line),
            "{args:?} {}",
            said(&out)
        );
    }
    // `doctor` speaks of the server itself.
    let doctor = ran(&["doctor"], &[("PATH", &path)]);
    assert!(
        !err(&doctor).contains("The server is down"),
        "{}",
        said(&doctor)
    );
    assert_eq!(
        b.server_state().unwrap().restarts,
        Vec::<i64>::new(),
        "a refused restart started nothing"
    );

    // A home it may not write, as in Claude Code's sandbox.
    let home = b.root.join("home/.gruntas");
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o500)).unwrap();
    let starts = b.service_log().lines().filter(|l| told_to_start(l)).count();
    let shut = ran(&["status"], &[("CLAUDECODE", "1")]);
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(err(&shut).contains(AGENT), "{}", said(&shut));
    assert_eq!(
        b.service_log().lines().filter(|l| told_to_start(l)).count(),
        starts,
        "{}",
        b.service_log()
    );

    // Outside the sandbox, the next command has it back, and says nothing.
    let begun = Instant::now();
    let bare = ran(&[], &[]);
    assert!(
        answers_within_30s(&b, &api, &b.root.join("home"))
            && begun.elapsed() <= Duration::from_secs(15),
        "{}\n{}",
        said(&bare),
        b.service_log()
    );
    assert!(
        !err(&bare).contains("The server is down"),
        "{}",
        said(&bare)
    );
}

/// R-ONB2-10: what Seatbelt refuses, with the real launchd and a throwaway
/// label: `bootstrap` needs `job-creation`, which `(allow default)` leaves
/// out, so a sandboxed `gruntas` cannot load the server's service again.
/// Ignored, since it loads a job in the login session of whoever runs it:
/// `cargo nextest run -p gruntas --test first_run --run-ignored only seatbelt`.
#[test]
#[ignore = "loads a throwaway job in the real launchd"]
#[cfg(target_os = "macos")]
fn r_onb2_10_seatbelt_refuses_a_bootstrap_without_job_creation() {
    struct Loaded(String);
    impl Drop for Loaded {
        fn drop(&mut self) {
            let _ = Command::new("/bin/launchctl")
                .args(["bootout", &self.0])
                .output();
        }
    }
    let dir = std::env::temp_dir().join(format!("gruntas-a16-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let label = format!("com.gruntas.test-a16.{}", std::process::id());
    let plist = dir.join("job.plist");
    std::fs::write(&plist, format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>Label</key><string>{label}</string><key>ProgramArguments</key><array><string>/bin/sleep</string><string>60</string></array><key>RunAtLoad</key><true/></dict></plist>\n")).unwrap();
    // SAFETY: getuid has no preconditions and cannot fail.
    let domain = format!("gui/{}", unsafe { libc::getuid() });
    let _loaded = Loaded(format!("{domain}/{label}"));
    let bootstrap = |profile: &str| {
        Command::new("/usr/bin/sandbox-exec")
            .args(["-p", profile, "/bin/launchctl", "bootstrap", &domain])
            .arg(&plist)
            .output()
            .unwrap()
    };
    let refused = bootstrap("(version 1)(allow default)");
    let taken = bootstrap("(version 1)(allow default)(allow job-creation)");
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(refused.status.code(), Some(5), "{}", said(&refused));
    assert!(taken.status.success(), "{}", said(&taken));
}

/// R-ONB2-6: a doctor that cannot write gruntas's home, as in Claude Code's
/// sandbox, repairs nothing and sends the person to a terminal.
#[test]
fn r_onb2_6_a_doctor_that_cannot_fix_says_run_in_a_terminal() {
    use std::os::unix::fs::PermissionsExt;
    let (_r, api) = registry(Default::default());
    let b = set_up("a05-sandboxed", &api);
    let home = b.root.join("home/.gruntas");
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o500)).unwrap();
    let plain = with_daemon(&b, &api, &["doctor", "--format", "human"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let fix = with_daemon(&b, &api, &["doctor", "--fix"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    for out in [plain, fix] {
        assert!(
            String::from_utf8_lossy(&out.stdout)
                .contains("Run in a terminal: gruntas doctor --fix"),
            "{}",
            said(&out)
        );
    }
    assert!(!told_to_start(&b.service_log()), "{}", b.service_log());
}

/// R-ONB2-6, D6: a unit the person installed with `--login` is repaired as
/// one: it still starts at login, and linger is never turned on.
#[test]
#[cfg(target_os = "linux")]
fn r_onb2_6_doctor_fix_keeps_a_login_unit_and_asks_no_linger() {
    let (_r, api) = registry(Default::default());
    let b = set_up("a05-login", &api);
    let out = with_daemon(&b, &api, &["server", "install", "--login"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let file = service_file(&b.root.join("home"));
    let installed = std::fs::read_to_string(&file).unwrap_or_else(|_| panic!("{}", said(&out)));
    assert!(
        gruntas_harness::daemon::service::for_login(&installed),
        "{installed}"
    );
    // As an earlier release wrote it.
    std::fs::write(
        &file,
        installed.replace("Restart=always", "Restart=on-failure"),
    )
    .unwrap();
    let _ = std::fs::remove_file(b.root.join("loginctl.log"));
    let out = with_daemon(&b, &api, &["doctor", "--fix", "--json"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let now = std::fs::read_to_string(&file).unwrap();
    assert!(
        gruntas_harness::daemon::service::for_login(&now) && now.contains("Restart=always"),
        "{now}\n{}",
        said(&out)
    );
    let linger = std::fs::read_to_string(b.root.join("loginctl.log")).unwrap_or_default();
    assert!(!linger.contains("enable-linger"), "{linger}");
}

/// R-ONB2-6, D6: an old server on another protocol answers nothing, and may
/// never have written `server.json`; its sessions' turns, as `status.json`
/// keeps them, still hold it.
#[test]
fn r_onb2_6_doctor_fix_leaves_an_old_protocols_server_with_running_turns() {
    use gruntas_client::status::TaskState;
    let (_r, api) = registry(Default::default());
    let b = set_up("a05-mismatch", &api);
    let file = service_file(&b.root.join("home"));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[Service]\n").unwrap();
    let _ = std::fs::remove_file(b.root.join("home/.gruntas/server.json"));
    // The old daemon: it refuses this release's hello.
    let listener = local_daemon(
        &b,
        &[running_task(
            "t0",
            TaskState::Working,
            "github.com/acme/api",
            "claude",
            "building",
            5,
        )],
    );
    std::thread::spawn(move || {
        let refused = serde_json::to_string(&gruntas_harness::protocol::ServerFrame::Refused {
            code: "protocol_mismatch".into(),
            message: "an older protocol".into(),
            fix: "kill it".into(),
        })
        .unwrap();
        for mut conn in listener.incoming().flatten() {
            let mut hello = String::new();
            let _ = std::io::BufRead::read_line(&mut std::io::BufReader::new(&conn), &mut hello);
            let _ = writeln!(conn, "{refused}");
        }
    });
    let out = with_daemon(&b, &api, &["doctor", "--fix", "--json"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let log = b.service_log();
    assert!(
        !log.lines()
            .any(|l| l.contains("stop") || l.contains("bootout"))
            && !told_to_start(&log),
        "{log}\n{}",
        said(&out)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("running turns"),
        "{}",
        said(&out)
    );
}

/// R-ONB2-6, D6: a service that runs another gruntas still there and no
/// older than this one is not pointed at this binary.
#[test]
fn r_onb2_6_doctor_fix_leaves_a_unit_naming_a_newer_gruntas() {
    use std::os::unix::fs::PermissionsExt;
    let (_r, api) = registry(Default::default());
    let b = set_up("a05-kept", &api);
    let other = b.root.join("other/gruntas");
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    std::fs::write(&other, "#!/bin/sh\necho 2099.1.0\n").unwrap();
    std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Run once before doctor asks it, within 3 s: macOS assesses a new
    // executable on its first run, which on a busy Mac takes longer.
    assert!(
        Command::new(&other)
            .arg("--version")
            .output()
            .unwrap()
            .status
            .success()
    );
    let home = b.root.join("home");
    let env = |k: &str| {
        if k == "HOME" {
            home.display().to_string()
        } else {
            String::new()
        }
    };
    let platform = gruntas_harness::daemon::service::Platform::here();
    let unit = gruntas_harness::daemon::service::render(
        platform,
        &other,
        &home.join(".gruntas/host.log"),
        &env,
        false,
    )
    .replace("Restart=always", "Restart=on-failure");
    let file = service_file(&home);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, &unit).unwrap();
    let out = with_daemon(&b, &api, &["doctor", "--fix", "--json"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        unit,
        "{}",
        said(&out)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("was not pointed at this one"),
        "{}",
        said(&out)
    );
}

/// R-ONB2-6, D6: the person's off is left alone, and so is a server that
/// runs turns.
#[test]
fn r_onb2_6_doctor_fix_leaves_the_persons_off_and_running_turns_alone() {
    for off in [Off::Stopped, Off::Declined] {
        let (_r, api) = registry(Default::default());
        let b = set_up("a05-off", &api);
        b.set_server_state(|s| s.off = Some(off));
        with_daemon(&b, &api, &["doctor", "--fix"])
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(
            !told_to_start(&b.service_log()),
            "{off:?}: {}",
            b.service_log()
        );
        assert_eq!(b.server_state().unwrap().off, Some(off));
    }
    // A server running a turn (the daemon here stands in, its task working).
    use gruntas_client::status::TaskState;
    let (_r, api) = registry(Default::default());
    let b = set_up("a05-turns", &api);
    let _daemon = local_daemon(
        &b,
        &[running_task(
            "t0",
            TaskState::Working,
            "github.com/acme/api",
            "claude",
            "building",
            5,
        )],
    );
    b.set_server_state(|s| s.started(std::process::id(), "2026.12.27", true, 0));
    with_daemon(&b, &api, &["doctor", "--fix"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        !b.service_log()
            .lines()
            .any(|l| l.contains("restart") || l.contains("stop")),
        "{}",
        b.service_log()
    );
}

/// R-ONB2-7, D4: a joining machine's name that another of the person's
/// machines holds gets `-2`, on way A and by a code (the link is list B's),
/// and the new machine says the name it joined as.
#[test]
fn r_onb2_7_a_name_clash_gets_a_suffix_on_every_join_path() {
    // Way A: `first` is listed; the new machine proposes `first` too.
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("a06-way-a");
    listed_first(&b, &api);
    let mut c = add_over_ssh(&b, &api, "studio");
    c.env("FAKE_SSH_REMOTE_NAME", "first");
    let out = c.output().unwrap();
    assert!(out.status.success(), "{}", said(&out));
    assert!(
        served_names(&api).iter().any(|(n, _)| n == "first-2"),
        "{:?}",
        served_names(&api)
    );
    // A code: the laptop is `laptop`, and so is the new machine, which the
    // laptop's server signs on (the same seam as `way_b_one_code`).
    let laptop = laptop("a06-code");
    let b = signed_in_owing("a06-code", &laptop.api);
    let mut first = b.without_terminal(&laptop.api, &["setup", "--format", "human"]);
    first.env("GRUNTAS_DEVICE_NAME", "laptop");
    let out = first.output().unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", said(&out));
    let (_, code) = laptop.code(None, &mut Vec::new());
    let mut join = b.command(&laptop.api, &["setup", "--code-stdin", "--format", "human"]);
    join.env("GRUNTAS_DEVICE_NAME", "laptop")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = join.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{code}\n").as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", said(&out));
    assert!(
        said(&out).contains("Joined as 'laptop-2'"),
        "{}",
        said(&out)
    );
    assert!(
        laptop.listed().iter().any(|n| n == "laptop-2"),
        "{:?}",
        laptop.listed()
    );
}

/// R-ONB2-7, D5: a rename onto one's own machine's former name succeeds,
/// and onto another of the person's machines' former name takes it, which
/// that machine then stops answering to; a clash with another's alias is
/// refused naming the holder and why.
#[test]
fn r_onb2_7_a_rename_takes_ones_own_former_name_and_a_refusal_names_the_holder() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("a06-rename");
    listed_first(&b, &api);
    let added = add_over_ssh(&b, &api, "studio").output().unwrap();
    assert!(added.status.success(), "{}", said(&added));
    let _daemon = local_daemon(&b, &[]);
    // The person at a terminal, as the debug build lets the suite stand in.
    let run = |args: &[&str]| {
        with_daemon(&b, &api, args)
            .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    };
    let ok = |args: &[&str]| {
        let out = run(args);
        assert!(out.status.success(), "{args:?}: {}", said(&out));
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    // One's own former name, back (the name a machine joined with always
    // answers, so a former name is a chosen one).
    ok(&["machines", "rename", "first", "desk"]);
    ok(&["machines", "rename", "desk", "lap"]);
    ok(&["machines", "rename", "lap", "desk"]);
    // Another machine's former name: studio takes `lap`, which the first
    // machine (now `desk`) no longer answers to.
    ok(&["machines", "rename", "studio", "lap"]);
    let took: serde_json::Value =
        serde_json::from_str(&ok(&["machines", "alias", "add", "lap", "build", "--json"])).unwrap();
    let took = took.get("data").unwrap_or(&took);
    assert_eq!(took["chainName"], "studio", "{took}");
    // An alias another machine holds: refused, naming it and why.
    let refused = run(&["machines", "rename", "desk", "build", "--format", "human"]);
    let text = said(&refused);
    assert!(
        !refused.status.success() && text.contains("\"build\" is already an alias of lap."),
        "{text}"
    );
    assert!(!text.contains("sudo") && !text.contains("chain"), "{text}");
}

// ---------------------------------------------------------------------------
// A14: status asks the server.
// ---------------------------------------------------------------------------

/// A14: a login the server can read and this shell can't (macOS closes the
/// Keychain to ssh) is ready in `server status`, `doctor` and `providers
/// list --check`, each with one line on the difference; JSON says who read
/// the accounts. With no server answering, this shell's reading is said.
#[test]
fn a14_a_login_only_the_server_can_read_is_ready() {
    use std::os::unix::fs::PermissionsExt;
    let (_r, api) = registry(Default::default());
    let b = set_up("a14-seen", &api);
    // Claude Code, whose login is closed to a process with FAKE_KEYCHAIN=shut.
    let claude = b.root.join("bin/claude");
    let fake = std::fs::canonicalize(&claude).unwrap();
    std::fs::remove_file(&claude).unwrap();
    std::fs::write(&claude, format!("#!/bin/sh\nif [ \"$FAKE_KEYCHAIN\" = shut ] && [ \"$1 $2\" = 'auth status' ]; then\n  echo '{{\"loggedIn\":false,\"authMethod\":\"none\",\"apiProvider\":\"firstParty\"}}'\n  exit 1\nfi\nexec '{}' \"$@\"\n", fake.display())).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let shut = |args: &[&str]| {
        with_daemon(&b, &api, args)
            .env("FAKE_KEYCHAIN", "shut")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    };
    let json = |args: &[&str]| -> serde_json::Value {
        let out = shut(args);
        // Refused (`doctor`, with another check failing), it is on stdout too.
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("{args:?}: {}", said(&out)));
        if v.get("data").is_some() {
            v["data"].clone()
        } else {
            v
        }
    };
    let alone = shut(&["providers", "list", "--check", "--json"]);
    assert_eq!(
        alone.status.code(),
        Some(3),
        "no server, and this shell reads none: {}",
        said(&alone)
    );
    assert!(
        said(&alone).contains("\"accountsSeenBy\": \"shell\"")
            || said(&alone).contains("\"accountsSeenBy\":\"shell\""),
        "{}",
        said(&alone)
    );

    let started = with_daemon(&b, &api, &["server", "start"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(started.status.success(), "{}", said(&started));
    // Past its second read, a minute on: on a busy machine the first may
    // run out of time.
    let until = Instant::now() + Duration::from_secs(90);
    while !b
        .server_state()
        .is_some_and(|s| s.answering && s.accounts.iter().any(|a| a.name == "claude" && a.ready))
    {
        assert!(
            Instant::now() < until,
            "the server did not see it ready: {:?}",
            b.server_state()
        );
        std::thread::sleep(Duration::from_millis(250));
    }
    let seen = b.server_state().unwrap().accounts;
    assert!(
        seen.iter()
            .any(|a| a.name == "claude" && a.ready && a.state == "ready"),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|a| a.name == "codex" && !a.ready && a.state == "not_signed_in"),
        "{seen:?}"
    );

    let line = if cfg!(target_os = "macos") {
        "This shell can't read the Keychain · the server can"
    } else {
        "This shell doesn't see claude as ready · the server does"
    };
    let status = json(&["server", "status", "--json"]);
    assert_eq!(status["accountsSeenBy"], "server", "{status}");
    assert!(
        !status["blockers"].to_string().contains("no_account_ready"),
        "{status}"
    );
    let listed = json(&["providers", "list", "--check", "--json"]);
    assert_eq!(
        (listed["accountsSeenBy"].as_str(), listed["ready"].as_i64()),
        (Some("server"), Some(1)),
        "{listed}"
    );
    let doctor = json(&["doctor", "--json"]);
    assert_eq!(
        (
            doctor["accountsSeenBy"].as_str(),
            doctor["providers"]["status"].as_str(),
            doctor["providers"]["instances"]["claude"].as_str()
        ),
        (Some("server"), Some("pass"), Some("ready")),
        "{doctor}"
    );
    for args in [
        &["server", "status", "--format", "human"][..],
        &["providers", "list", "--check", "--format", "human"],
        &["doctor", "--format", "human"],
    ] {
        let text = String::from_utf8_lossy(&shut(args).stdout).to_string();
        assert_eq!(
            text.lines().filter(|l| l.trim() == line).count(),
            1,
            "{args:?}: {text}"
        );
    }
    // A shell that reads what the server reads is told nothing more.
    let open = with_daemon(
        &b,
        &api,
        &["providers", "list", "--check", "--format", "human"],
    )
    .output()
    .unwrap();
    assert!(
        open.status.success() && !said(&open).contains("This shell"),
        "{}",
        said(&open)
    );
    // Signed out with gruntas: the server reads them again at its next
    // tick, not a minute on, and no longer believes the old login.
    let gone = with_daemon(&b, &api, &["disconnect", "claude", "--sign-out-vendor"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(gone.status.success(), "{}", said(&gone));
    let until = Instant::now() + Duration::from_secs(30);
    while !b.server_state().is_some_and(|s| {
        s.accounts
            .iter()
            .any(|a| a.name == "claude" && a.state == "not_signed_in")
    }) {
        assert!(Instant::now() < until, "{:?}", b.server_state());
        std::thread::sleep(Duration::from_millis(250));
    }
    with_daemon(&b, &api, &["server", "stop", "--force"])
        .output()
        .unwrap();
}

/// A14: linger off is doctor's `!`; in full, its one fix alone on its line.
#[test]
#[cfg(target_os = "linux")]
fn a14_doctor_flags_linger_off_with_its_fix_on_its_own_line() {
    let (_r, api) = registry(Default::default());
    let b = set_up("a14-linger", &api);
    // The fake service manager runs it, and its `loginctl` says no linger.
    let out = with_daemon(&b, &api, &["server", "install"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", said(&out));
    let out = with_daemon(&b, &api, &["doctor", "--format", "human"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        text.lines()
            .any(|l| l == "! The server stops when you log out, and doesn't start at boot"),
        "{text}"
    );
    let out = with_daemon(&b, &api, &["doctor", "--detail", "--format", "human"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let at = text
        .lines()
        .position(|l| l == "! The server stops when you log out, and doesn't start at boot")
        .unwrap_or_else(|| panic!("{text}"));
    assert!(
        text.lines()
            .nth(at + 1)
            .is_some_and(|l| l.starts_with("    sudo loginctl enable-linger ")),
        "{text}"
    );
    assert_eq!(text.matches("enable-linger").count(), 1, "{text}");
}

// ---------------------------------------------------------------------------
// A15: "Ready for work" is a signed-in account as the new machine's server
// sees it; a repository it can't fetch is said, and never in the join's way.
// ---------------------------------------------------------------------------

/// A repository trusted in `b`'s first home whose origin refuses every
/// fetch: nothing listens on port 1.
fn trusts_an_unfetchable(b: &Sandbox, api: &str) {
    let repo = b.root.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    for args in [
        &["init", "-q"][..],
        &[
            "remote",
            "add",
            "origin",
            "http://ada:secret@127.0.0.1:1/acme/app.git",
        ],
    ] {
        let ok = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(ok.success());
    }
    let out = b
        .command(api, &["trust"])
        .current_dir(&repo)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", said(&out));
}

/// The lines of `text` from the one that starts `from`, trimmed at the left,
/// `n` of them.
fn lines_from(text: &str, from: &str, n: usize) -> Vec<String> {
    let all: Vec<&str> = text.lines().map(str::trim).collect();
    let at = all
        .iter()
        .position(|l| l.starts_with(from))
        .unwrap_or_else(|| panic!("no {from:?} in {text}"));
    all[at..].iter().take(n).map(|l| l.to_string()).collect()
}

/// `gruntas machines --json` on the first home: `name`'s row, once
/// `settled` holds of it, within 30 s.
fn machine_row(
    b: &Sandbox,
    api: &str,
    name: &str,
    settled: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        let out = with_daemon(b, api, &["machines", "--json"])
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let v: serde_json::Value =
            serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{}", said(&out)));
        let v = if v.get("data").is_some() {
            v["data"].clone()
        } else {
            v
        };
        let row = v["machines"]
            .as_array()
            .and_then(|m| m.iter().find(|m| m["name"] == name))
            .cloned()
            .unwrap_or_default();
        if settled(&row) {
            return row;
        }
        assert!(Instant::now() < until, "{name} never settled: {row}");
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// A join with a signed-in account says so on its second line, though a
/// repository can't be fetched there: that is a line of its own, on the
/// join and in `gruntas machines`.
#[test]
fn a15_a_signed_in_join_is_ready_and_says_what_it_cant_fetch() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("a15-ready");
    listed_first(&b, &api);
    trusts_an_unfetchable(&b, &api);
    std::fs::create_dir_all(b.home2.join(".claude")).unwrap();
    std::fs::write(b.home2.join(".claude/fake-login"), "").unwrap();
    let out = add_over_ssh(&b, &api, "studio").output().unwrap();
    let text = said(&out);
    assert!(out.status.success(), "the join still succeeds: {text}");
    assert_eq!(
        lines_from(&text, "✓ 'studio' joined", 3),
        [
            "✓ 'studio' joined your machines. It came through your ssh.",
            "✓ Ready for work · Claude Code signed in",
            "! studio can't fetch acme/app yet"
        ]
    );
    assert!(!text.contains("secret"), "{text}");
    golden(&b, "way-a-cant-fetch", &text);
    let asked = std::fs::read_to_string(b.home2.join(".gruntas/fetchable.json")).unwrap();
    assert!(
        asked.contains("http://127.0.0.1:1/acme/app.git") && !asked.contains("secret"),
        "no credential travels: {asked}"
    );

    let row = machine_row(&b, &api, "studio", |m| {
        m["cantFetch"].as_array().is_some_and(|c| !c.is_empty())
    });
    assert_eq!(
        (&row["ready"], &row["readyReason"], &row["cantFetch"]),
        (
            &serde_json::json!(true),
            &serde_json::Value::Null,
            &serde_json::json!(["127.0.0.1/acme/app"])
        ),
        "{row}"
    );
    let listed = with_daemon(&b, &api, &["machines", "--format", "human"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        said(&listed)
            .lines()
            .any(|l| l == "! studio can't fetch acme/app yet"),
        "{}",
        said(&listed)
    );
    // `machines show` says it after the name, as it says each thing to look at.
    let shown = with_daemon(
        &b,
        &api,
        &["machines", "show", "studio", "--format", "human"],
    )
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert!(
        said(&shown)
            .lines()
            .any(|l| l == "! can't fetch acme/app yet"),
        "{}",
        said(&shown)
    );
}

/// With no account signed in, `!` and the one fix, run from here; signed in
/// since, a re-run says ✓. A login this shell alone could read is not asked.
#[test]
fn a15_a_join_with_no_account_says_the_one_fix() {
    let (_r, api) = registry(Default::default());
    let b = Sandbox::new("a15-no-account");
    listed_first(&b, &api);
    let out = add_over_ssh(&b, &api, "studio").output().unwrap();
    let text = said(&out);
    assert!(out.status.success(), "{text}");
    assert_eq!(
        lines_from(&text, "✓ 'studio' joined", 4)[1..],
        [
            "! No account is signed in on studio",
            "→ Sign one in:",
            "ssh -t studio .local/bin/gruntas connect"
        ]
    );
    assert!(
        !text.contains("Ready for work") && !text.contains("can't fetch"),
        "{text}"
    );
    let row = machine_row(&b, &api, "studio", |m| m["announced"] == true);
    assert_eq!(
        (&row["ready"], &row["readyReason"]),
        (&serde_json::json!(false), &serde_json::json!("no_account")),
        "{row}"
    );

    std::fs::create_dir_all(b.home2.join(".claude")).unwrap();
    std::fs::write(b.home2.join(".claude/fake-login"), "").unwrap();
    let again = add_over_ssh(&b, &api, "studio").output().unwrap();
    assert!(
        again.status.success() && said(&again).contains("✓ Ready for work · Claude Code signed in"),
        "{}",
        said(&again)
    );
}

/// An account at its usage limit takes no work; nor does a machine whose
/// server is declined, or that is on battery: each `!`, and its own fix,
/// and the join succeeds.
#[test]
fn a15_a_join_says_why_a_signed_in_machine_is_not_ready() {
    use gruntas_harness::protocol::{LimitState, LimitStatus};
    let join = |name: &str, prepare: &dyn Fn(&Sandbox, &mut Command)| {
        let (_r, api) = registry(Default::default());
        let b = Sandbox::new(name);
        listed_first(&b, &api);
        std::fs::create_dir_all(b.home2.join(".claude")).unwrap();
        std::fs::write(b.home2.join(".claude/fake-login"), "").unwrap();
        std::fs::create_dir_all(b.home2.join(".gruntas")).unwrap();
        let mut add = add_over_ssh(&b, &api, "studio");
        prepare(&b, &mut add);
        let out = add.output().unwrap();
        let text = said(&out);
        assert!(
            out.status.success() && !text.contains("Ready for work"),
            "{text}"
        );
        lines_from(&text, "! Not ready", 3)
    };
    let limited = join("a15-limited", &|b, _| {
        let in_an_hour = jiff::Timestamp::now().as_millisecond() + 3_600_000;
        let limit = LimitStatus {
            status: LimitState::Limited,
            window: Some("five_hour".into()),
            used_percent: Some(100.0),
            resets_at_ms: Some(in_an_hour),
        };
        gruntas_harness::usage::Usage::in_home(&b.home2.join(".gruntas"))
            .record_limit("claude", &limit, in_an_hour - 3_600_000)
            .unwrap();
    });
    assert_eq!(
        limited,
        [
            "! Not ready for work yet: its account is at its usage limit",
            "→ Sign another in:",
            "ssh -t studio .local/bin/gruntas connect"
        ]
    );
    let declined = join("a15-declined", &|b, _| {
        std::fs::write(
            b.home2.join(".gruntas/config.json"),
            "{\"server\": {\"declined\": true}}\n",
        )
        .unwrap()
    });
    assert_eq!(
        declined,
        [
            "! Not ready for work yet: its server isn't running",
            "→ Start it:",
            "ssh -t studio .local/bin/gruntas server install"
        ]
    );
    let battery = join("a15-battery", &|_, add| {
        add.env("GRUNTAS_TEST_POWER", "battery");
    });
    assert_eq!(
        battery[..2],
        [
            "! Not ready for work yet: it is on battery",
            "→ Plug it in: it takes work on mains power"
        ]
    );
}

/// The code fallback says the same at the new machine, with what the
/// machine that showed the code announces of its repositories.
#[test]
fn a15_a_join_with_a_code_says_whether_it_is_ready() {
    use std::io::BufRead as _;
    let (_r, api) = registry(Default::default());
    let laptop = first_machine("a15-code-laptop", &api);
    trusts_an_unfetchable(&laptop, &api);
    // Its sign-in stored, as its server reads it.
    let login = laptop
        .command(&api, &["login", "--token", "krowk_sk_first#laptop"])
        .output()
        .unwrap();
    assert!(login.status.success(), "{}", said(&login));
    let started = with_daemon(&laptop, &api, &["server", "start"])
        .env("GRUNTAS_DEVICE_NAME", "laptop")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(started.status.success(), "{}", said(&started));
    let until = Instant::now() + Duration::from_secs(30);
    while !laptop.server_state().is_some_and(|s| s.announced) {
        assert!(
            Instant::now() < until,
            "the laptop never announced: {:?}",
            laptop.server_state()
        );
        std::thread::sleep(Duration::from_millis(250));
    }

    let b = signed_in_owing("a15-code", &api);
    let mut add = with_daemon(&laptop, &api, &["machines", "add"]);
    add.env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .env("GRUNTAS_DEVICE_NAME", "laptop");
    let mut add = add
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut err = std::io::BufReader::new(add.stderr.take().unwrap()).lines();
    let code = loop {
        let line = err.next().expect("a code").unwrap();
        if let Some(code) = line.trim().strip_prefix("Code: ") {
            break code.split_whitespace().next().unwrap().to_string();
        }
    };
    let drained = std::thread::spawn(move || err.map_while(Result::ok).collect::<Vec<_>>());
    let mut c = with_daemon(&b, &api, &["setup", "--code-stdin", "--format", "human"]);
    let mut child = c
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{code}\n").as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", said(&out));
    assert!(add.wait().unwrap().success(), "{:?}", drained.join());
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(
        lines_from(&text, "✓ Joined as", 3),
        [
            "✓ Joined as 'first'",
            "✓ Ready for work · Claude Code signed in",
            "! first can't fetch acme/app yet"
        ]
    );
    // Nothing after the verdict to act on.
    assert!(
        !text
            .split("Ready for work")
            .nth(1)
            .unwrap_or_default()
            .contains('→'),
        "{text}"
    );
}
