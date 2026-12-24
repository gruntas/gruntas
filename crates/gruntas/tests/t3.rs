//! T3 Code on the person's accounts (T3 Code D12–D18), the built binary in a
//! stand-in home with a T3 Code settings file and fake `claude` and `codex`.

#![cfg(all(feature = "harness", unix))]

use serde_json::{json, Value};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    /// `claude:work` and `codex:team` connected, and T3 Code with `settings`.
    fn new(name: &str, settings: &Value) -> Sandbox {
        let b = Sandbox::without_t3(name);
        b.install_t3();
        b.write(settings);
        b
    }

    fn without_t3(name: &str) -> Sandbox {
        // Under /tmp, not the temporary directory: the server's socket,
        // `run/gruntas/<home>/host.sock` in it, must fit `sun_path` (103
        // bytes), which macOS's /private/var/folders/… leaves no room for.
        let root = PathBuf::from(format!("/tmp/gruntas-t3-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home/.gruntas", "data", "bin", "run", "accounts/claude-work", "accounts/codex-team"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let b = Sandbox { root: root.canonicalize().unwrap() };
        for bin in ["claude", "codex", "npm", "bwrap", "socat"] {
            let path = b.root.join("bin").join(bin);
            std::fs::write(&path, format!("#!/bin/sh\necho {bin} \"$@\"\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        b.accounts(&[("claude:work", "claude-work"), ("codex:team", "codex-team")]);
        b
    }

    fn install_t3(&self) {
        std::fs::create_dir_all(self.root.join("home/.t3/userdata")).unwrap();
    }

    /// config.json with these accounts, each on its home under `accounts`.
    fn accounts(&self, accounts: &[(&str, &str)]) {
        let instances: serde_json::Map<String, Value> = accounts
            .iter()
            .map(|(name, dir)| {
                let (kind, bin, key) = if name.starts_with("claude") { ("claude-code", "claude", "configDir") } else { ("codex-app-server", "codex", "codexHome") };
                (name.to_string(), json!({ "kind": kind, "binary": self.root.join("bin").join(bin), key: self.root.join("accounts").join(dir) }))
            })
            .collect();
        std::fs::write(self.root.join("home/.gruntas/config.json"), json!({ "instances": instances }).to_string()).unwrap();
    }

    fn file(&self) -> PathBuf {
        self.root.join("home/.t3/userdata/settings.json")
    }

    fn write(&self, settings: &Value) {
        std::fs::write(self.file(), format!("{settings:#}\n")).unwrap();
    }

    fn settings(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.file()).unwrap()).unwrap()
    }

    /// The person's own edit in T3 Code.
    fn edit(&self, change: impl FnOnce(&mut Value)) {
        let mut s = self.settings();
        change(&mut s["providerInstances"]);
        self.write(&s);
    }

    fn launcher(&self, name: &str) -> String {
        self.root.join("data/gruntas/t3").join(name).display().to_string()
    }

    fn home(&self, account: &str) -> String {
        self.root.join("accounts").join(account).display().to_string()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
        c.args(args)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", self.root.join("bin").display()))
            .env("HOME", self.root.join("home"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("XDG_RUNTIME_DIR", self.root.join("run"))
            .env("GRUNTAS_NO_UPDATE_CHECK", "1")
            .env("GRUNTAS_API_URL", "http://127.0.0.1:9/v1")
            .env("GRUNTAS_TEST_POWER", "ac")
            .env("GRUNTAS_TEST_SETUP_WAIT_SECS", "0")
            // Setup starts no server of its own here.
            .env("GRUNTAS_TEST_CONTAINER", "1")
            .current_dir(&self.root)
            .stdin(Stdio::null());
        c
    }

    fn gruntas(&self, args: &[&str]) -> String {
        let o: Output = self.command(args).output().unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
    }

    fn setup(&self) -> String {
        self.gruntas(&["setup", "--no-plugins"])
    }

    fn status(&self) -> String {
        let said = self.gruntas(&["setup", "status"]);
        said.lines().find(|l| l.starts_with("T3 Code")).unwrap_or_default().to_string()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// A settings file with fields gruntas does not know, a Codex entry turned
/// off, and no Claude entry but in the older map.
fn stock() -> Value {
    json!({
        "zeta": { "b": [1, 2.5, null], "a": "é" },
        "providers": { "claudeAgent": { "enabled": false, "binaryPath": "claude", "launchArgs": "--x" }, "cursor": { "binaryPath": "/c" } },
        "providerInstances": {
            "cursor": { "driver": "cursor", "config": { "binaryPath": "/c" } },
            "codex": { "driver": "codex", "displayName": "My Codex", "enabled": false, "accentColor": "#123", "usageAccess": "x", "config": { "homePath": "/h", "customModels": ["m"] } },
        },
        "alpha": true,
    })
}

/// R-T3-7, R-T3-8, R-T3-9, R-T3-13: setup takes over T3 Code's own entries,
/// adds the other accounts, changes nothing else, and says so in one line; a
/// rerun writes nothing; `setup remove` puts the file back and stays out of
/// it until setup is run again.
#[test]
fn r_t3_7_setup_connects_t3_code_and_remove_restores_it() {
    let b = Sandbox::new("setup", &stock());
    std::fs::set_permissions(b.file(), std::fs::Permissions::from_mode(0o640)).unwrap();
    assert!(b.status().starts_with("T3 Code       missing   (gruntas setup connects it"), "{}", b.status());
    assert_eq!(b.settings(), stock(), "status writes nothing");
    let said = b.setup();
    assert!(said.lines().any(|l| l == "  T3 Code       runs through gruntas (4 accounts)"), "{said}");
    let mut want = stock();
    want["providerInstances"]["codex"]["config"]["binaryPath"] = json!(b.launcher("codex-codex.sh"));
    want["providerInstances"]["claudeAgent"] = json!({ "driver": "claudeAgent", "enabled": false, "config": { "binaryPath": b.launcher("claude-claude.sh"), "launchArgs": "--x" } });
    want["providerInstances"]["claude_work"] = json!({ "driver": "claudeAgent", "displayName": "work", "config": { "binaryPath": b.launcher("claude-work.sh"), "homePath": b.home("claude-work") } });
    want["providerInstances"]["codex_team"] = json!({ "driver": "codex", "displayName": "team", "config": { "binaryPath": b.launcher("codex-team.sh"), "homePath": b.home("codex-team") } });
    assert_eq!(b.settings(), want);
    let keys: Vec<String> = b.settings().as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["zeta", "providers", "providerInstances", "alpha"], "in the order they were");
    assert_eq!(b.status(), "T3 Code       current");
    // Nothing differs, nothing is written; by rename, with the file's mode.
    let stamp = |p: PathBuf| std::fs::metadata(p).map(|m| (m.ino(), m.mtime(), m.mtime_nsec(), m.mode() & 0o777)).unwrap();
    let all = || (stamp(b.file()), stamp(b.launcher("claude-work.sh").into()), stamp(b.root.join("home/.gruntas/t3.json")));
    let before = all();
    assert_eq!((before.0.3, before.1.3), (0o640, 0o700));
    b.setup();
    assert_eq!(all(), before);
    let said = b.gruntas(&["setup", "remove"]);
    assert!(said.contains("T3 Code       restored"), "{said}");
    assert_eq!(b.settings(), stock());
    assert!(!b.root.join("data/gruntas/t3").exists());
    b.gruntas(&["providers", "rename", "claude:work", "claude:job"]);
    assert_eq!(b.settings(), stock(), "removed, an account change leaves it");
    b.setup();
    assert_eq!(b.settings()["providerInstances"]["claude_job"]["displayName"], "job");
}

/// R-T3-8, R-T3-12: an account renamed keeps its entry, one removed takes
/// its entry with it, and one connected has one, each at once.
#[test]
fn r_t3_8_entries_follow_the_accounts() {
    let b = Sandbox::new("follow", &json!({}));
    b.setup();
    let said = b.gruntas(&["providers", "rename", "claude:work", "claude:job"]);
    let entries = b.settings()["providerInstances"].clone();
    assert_eq!(entries["claude_work"], json!({ "driver": "claudeAgent", "displayName": "job", "config": { "binaryPath": b.launcher("claude-job.sh"), "homePath": b.home("claude-work") } }), "{said}");
    assert!(entries.get("claude_job").is_none() && !PathBuf::from(b.launcher("claude-work.sh")).exists());
    let said = b.gruntas(&["providers", "remove", "codex:team"]);
    assert!(b.settings()["providerInstances"].get("codex_team").is_none(), "{said}");
    std::fs::write(b.root.join("bin/claude"), "#!/bin/sh\necho '{\"loggedIn\":true,\"authMethod\":\"claude.ai\"}'\n").unwrap();
    let said = b.gruntas(&["connect", "anthropic", "--method", "subscription", "--name", "second"]);
    assert_eq!(b.settings()["providerInstances"]["claude_second"]["displayName"], "second", "{said}");
}

/// R-T3-10: what the person changed in T3 Code stays theirs, through setup
/// too, and status names what was left alone.
#[test]
fn r_t3_10_the_persons_changes_stay() {
    let own = json!({ "driver": "claudeAgent", "config": { "binaryPath": "/opt/my-claude" } });
    let b = Sandbox::new("theirs", &json!({ "providerInstances": { "claudeAgent": own }, "providers": { "codex": { "binaryPath": "/opt/my-codex" } } }));
    b.accounts(&[("claude:work", "claude-work"), ("claude:gone", "claude-work"), ("claude:own", "claude-work"), ("codex:team", "codex-team")]);
    b.setup();
    assert_eq!(b.settings()["providerInstances"]["claudeAgent"], own);
    assert!(b.settings()["providerInstances"].get("codex").is_none(), "a custom path in the older map");
    b.edit(|e| {
        e["claude_work"]["displayName"] = json!("Day job");
        e["codex_team"]["enabled"] = json!(false);
        e["claude_own"]["config"]["binaryPath"] = json!("claude");
        e.as_object_mut().unwrap().remove("claude_gone");
    });
    let theirs = b.settings();
    b.setup();
    assert_eq!(b.settings(), theirs);
    let status = b.status();
    assert!(status.starts_with("T3 Code       current   (left alone: "), "{status}");
    for said in ["Claude, which runs a binary of yours", "Codex, which runs a binary of yours", "gone, which you removed in T3 Code", "own, which you changed in T3 Code"] {
        assert!(status.contains(said), "{said}: {status}");
    }
    // Renamed by the person, it still follows its account.
    b.gruntas(&["providers", "rename", "claude:work", "claude:job"]);
    let work = b.settings()["providerInstances"]["claude_work"].clone();
    assert_eq!((&work["displayName"], &work["config"]["binaryPath"]), (&json!("Day job"), &json!(b.launcher("claude-job.sh"))));
    // An own entry put back on the plain harness stays there.
    b.write(&json!({}));
    b.gruntas(&["setup", "remove"]);
    b.setup();
    b.edit(|e| e["claudeAgent"]["config"]["binaryPath"] = json!("claude"));
    let theirs = b.settings();
    b.setup();
    assert_eq!(b.settings(), theirs);
    // Removed and set up again, it is taken over again.
    b.gruntas(&["setup", "remove"]);
    b.setup();
    assert_eq!(b.settings()["providerInstances"]["claudeAgent"]["config"]["binaryPath"], b.launcher("claude-claude.sh"));
}

/// R-T3-11: entries added by hand from what `gruntas t3` said are moved to
/// the new launchers, not added again, and so are those a gruntas whose home
/// was deleted left.
#[test]
fn r_t3_11_entries_on_a_launcher_are_adopted() {
    let b = Sandbox::new("adopt", &json!({}));
    let old = b.root.join("home/.gruntas/t3");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("claude-work"), "#!/bin/sh\n# Written by gruntas t3 for T3 Code. Rerun it to update, as edits are overwritten.\n").unwrap();
    b.write(&json!({ "providerInstances": { "claude_x1": { "driver": "claudeAgent", "displayName": "Claude · work", "accentColor": "#1", "config": { "binaryPath": old.join("claude-work"), "homePath": b.home("claude-work") } } } }));
    b.setup();
    let entries = b.settings()["providerInstances"].clone();
    assert_eq!(entries["claude_x1"], json!({ "driver": "claudeAgent", "displayName": "work", "accentColor": "#1", "config": { "binaryPath": b.launcher("claude-work.sh"), "homePath": b.home("claude-work") } }));
    assert_eq!(entries.as_object().unwrap().len(), 4, "{entries}");
    assert!(!old.exists());
    std::fs::remove_file(b.root.join("home/.gruntas/t3.json")).unwrap();
    b.setup();
    assert_eq!(b.settings()["providerInstances"], entries);
}

/// R-T3-9, R-T3-13: a file that isn't JSON is left alone and named; without
/// T3 Code, nothing is said or made.
#[test]
fn r_t3_9_broken_settings_are_left_alone_and_no_t3_code_says_nothing() {
    let b = Sandbox::new("broken", &json!({}));
    std::fs::write(b.file(), "{ \"a\": 1, // mine\n").unwrap();
    b.setup();
    assert_eq!(std::fs::read_to_string(b.file()).unwrap(), "{ \"a\": 1, // mine\n");
    assert_eq!(b.status(), format!("T3 Code       missing   (left alone, as {} isn't valid JSON)", b.file().display()));
    let b = Sandbox::without_t3("none");
    let said = b.setup() + &b.gruntas(&["setup", "status"]) + &b.gruntas(&["setup", "remove"]);
    assert!(!said.contains("T3 Code"), "{said}");
    assert!(!b.root.join("home/.t3").exists() && !b.root.join("data/gruntas/t3").exists());
}

/// R-T3-16: `gruntas t3` is setup, under its older name.
#[test]
fn r_t3_16_gruntas_t3_is_setup() {
    let b = Sandbox::new("older", &json!({}));
    let said = b.gruntas(&["t3", "--no-plugins"]);
    assert!(said.contains("Found on this machine") && said.contains("  T3 Code       runs through gruntas (4 accounts)"), "{said}");
    assert!(!b.gruntas(&["help"]).contains("t3"));
    let all = b.gruntas(&["help", "--all"]);
    assert!(all.lines().any(|l| l.trim_start().starts_with("t3 ") && l.ends_with("older name for gruntas setup")), "{all}");
}

/// R-T3-14, D15: a launcher, run as T3 Code runs it, reaches the account
/// through gruntas; with gruntas gone, it starts the plain harness with the
/// same arguments on the home it is given, never itself.
#[test]
fn r_t3_14_a_launcher_outlives_gruntas() {
    let b = Sandbox::new("launcher", &json!({}));
    // This gruntas by a link on the PATH, as a package manager has it.
    let link = b.root.join("bin/gruntas");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_gruntas"), &link).unwrap();
    for (bin, var) in [("claude", "CLAUDE_CONFIG_DIR"), ("codex", "CODEX_HOME")] {
        std::fs::write(b.root.join("bin").join(bin), format!("#!/bin/sh\necho \"${var}|$GRUNTAS_ATTENDED_PID\"\nprintf '%s|' \"$@\"\n")).unwrap();
    }
    b.setup();
    let run = |name: &str, var: &str| {
        // The launchers' directory first on the PATH: still never itself.
        let path = format!("{}:{}:/usr/bin:/bin", b.root.join("data/gruntas/t3").display(), b.root.join("bin").display());
        let o = Command::new(b.launcher(name)).args(["app-server", "a b", ""]).env_clear().env("PATH", path).env("HOME", b.root.join("home")).env("XDG_RUNTIME_DIR", b.root.join("run")).env("XDG_DATA_HOME", b.root.join("data")).env(var, "/given").stdin(Stdio::null()).output().unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    for (name, var, home) in [("claude-work.sh", "CLAUDE_CONFIG_DIR", "claude-work"), ("codex-team.sh", "CODEX_HOME", "codex-team")] {
        let said = run(name, var);
        assert!(said.starts_with(&format!("{}|", b.home(home))) && !said.contains("|\n") && said.ends_with("|a b||"), "{said}");
    }
    std::fs::remove_file(&link).unwrap();
    std::fs::remove_dir_all(b.root.join("home/.gruntas")).unwrap();
    for (name, var) in [("claude-claude.sh", "CLAUDE_CONFIG_DIR"), ("claude-work.sh", "CLAUDE_CONFIG_DIR"), ("codex-codex.sh", "CODEX_HOME")] {
        assert_eq!(run(name, var), "/given|\napp-server|a b||", "{name}");
    }
}

/// R-T3-14: a gruntas a passthrough session started (the server, by its
/// hooks) has passthrough's link in the runtime directory first on its PATH.
/// The launchers never name it: it goes at logout, and they would run the
/// plain harness from then on. One noted before is let go.
#[test]
fn a_launcher_never_runs_gruntas_from_the_runtime_directory() {
    let b = Sandbox::new("runtime-link", &json!({}));
    let stable = b.root.join("bin/gruntas");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_gruntas"), &stable).unwrap();
    // As passthrough makes it: `<runtime>/gruntas/<home>/bin/<key>/gruntas`.
    let session = b.root.join("run/gruntas/0123456789ab/bin/ba9876543210");
    std::fs::create_dir_all(&session).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_gruntas"), session.join("gruntas")).unwrap();
    let ephemeral = session.join("gruntas").display().to_string();
    let named = |b: &Sandbox| std::fs::read_to_string(b.launcher("claude-work.sh")).unwrap();
    let path = format!("{}:{}:/usr/bin:/bin", session.display(), b.root.join("bin").display());
    b.command(&["setup", "--no-plugins"]).env("PATH", &path).output().unwrap();
    let said = named(&b);
    assert!(said.contains(&format!("exec {} run claude", stable.display())) && !said.contains(&ephemeral), "{said}");
    // Only that link on the PATH: this binary by its own path.
    std::fs::remove_file(&stable).unwrap();
    b.command(&["setup", "--no-plugins"]).env("PATH", format!("{}:/usr/bin:/bin", session.display())).output().unwrap();
    let said = named(&b);
    let own = std::fs::canonicalize(env!("CARGO_BIN_EXE_gruntas")).unwrap();
    assert!(said.contains(&format!("exec {} run claude", own.display())) && !said.contains(&ephemeral), "{said}");
    // Noted by an earlier gruntas: let go.
    let notes = b.root.join("home/.gruntas/t3.json");
    let mut n: Value = serde_json::from_slice(&std::fs::read(&notes).unwrap()).unwrap();
    n["gruntas"] = json!(ephemeral);
    std::fs::write(&notes, n.to_string()).unwrap();
    b.command(&["setup", "--no-plugins"]).env("PATH", format!("{}:/usr/bin:/bin", session.display())).output().unwrap();
    assert!(!named(&b).contains(&ephemeral), "{}", named(&b));
}

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// R-T3-12: T3 Code installed while the server runs is connected by its
/// minute check, with no command run; the minute is two seconds here
/// (`GRUNTAS_TEST_MINUTE_SECS`).
#[test]
fn r_t3_12_the_server_connects_a_t3_code_installed_after_gruntas() {
    let b = Sandbox::without_t3("daemon");
    let _d = Daemon(b.command(&["host", "serve"]).env("GRUNTAS_HOST_IDLE", "0").env("GRUNTAS_TEST_MINUTE_SECS", "2").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let until = |secs: u64, done: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(secs);
        while !done() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(100));
        }
        done()
    };
    // Past the check it makes as it starts.
    assert!(until(20, &|| b.root.join("home/.gruntas/server.json").exists()), "the server answers");
    std::thread::sleep(Duration::from_secs(1));
    b.install_t3();
    assert!(until(20, &|| b.file().exists()), "connected within a minute");
    let entries = b.settings()["providerInstances"].clone();
    assert_eq!(entries["claudeAgent"]["config"]["binaryPath"], b.launcher("claude-claude.sh"));
    assert_eq!(entries["claude_work"]["displayName"], "work");
}

impl Sandbox {
    /// `gruntas <args>`, which must end within `secs`.
    fn within(&self, secs: u64, args: &[&str]) -> String {
        let mut c = self.command(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let end = Instant::now() + Duration::from_secs(secs);
        while c.try_wait().unwrap().is_none() {
            if Instant::now() > end {
                let _ = c.kill();
                panic!("gruntas {args:?} still running after {secs}s");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let o = c.wait_with_output().unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
    }
}

fn mkfifo(p: &std::path::Path) {
    assert!(Command::new("mkfifo").arg(p).status().unwrap().success());
}

/// A FIFO, or a link to an endless file, in the launchers' directory or at a
/// launcher's own path never holds setup, status or an account change; the
/// launcher is put back, and a check another holds is not waited on.
#[test]
fn nothing_in_the_launchers_directory_holds_a_command() {
    let b = Sandbox::new("fifo", &json!({}));
    let dir = b.root.join("data/gruntas/t3");
    std::fs::create_dir_all(&dir).unwrap();
    mkfifo(&dir.join("x"));
    mkfifo(&dir.join("claude-work.sh"));
    std::os::unix::fs::symlink("/dev/zero", dir.join("codex-team.sh")).unwrap();
    std::os::unix::fs::symlink("/dev/zero", dir.join("y")).unwrap();
    assert!(b.within(30, &["setup", "--no-plugins"]).contains("runs through gruntas (4 accounts)"));
    for name in ["claude-work.sh", "codex-team.sh"] {
        let m = std::fs::symlink_metadata(b.launcher(name)).unwrap();
        assert!(m.is_file() && m.mode() & 0o7777 == 0o700, "{name}");
    }
    assert!(dir.join("x").exists() && dir.join("y").is_symlink(), "not ours: left");
    std::fs::remove_file(b.launcher("claude-work.sh")).unwrap();
    mkfifo(&PathBuf::from(b.launcher("claude-work.sh")));
    assert!(b.within(30, &["setup", "status"]).contains("T3 Code       missing"));
    b.within(30, &["providers", "rename", "claude:work", "claude:job"]);
    assert_eq!(b.settings()["providerInstances"]["claude_work"]["displayName"], "job");
    // Another check under way: an account change goes on without it, and
    // setup says to run it again.
    let lock = std::fs::File::create(b.root.join("home/.gruntas/t3.lock")).unwrap();
    lock.lock().unwrap();
    b.within(30, &["providers", "rename", "claude:job", "claude:day"]);
    assert_eq!(b.settings()["providerInstances"]["claude_work"]["displayName"], "job");
    assert!(b.within(30, &["setup", "--no-plugins"]).contains("another gruntas is changing T3 Code's settings"));
    drop(lock);
    b.setup();
    assert_eq!(b.settings()["providerInstances"]["claude_work"]["displayName"], "day");
    // A special bit on a launcher is put right.
    std::fs::set_permissions(b.launcher("claude-day.sh"), std::fs::Permissions::from_mode(0o4700)).unwrap();
    b.setup();
    assert_eq!(std::fs::metadata(b.launcher("claude-day.sh")).unwrap().mode() & 0o7777, 0o700);
    // Nor does a FIFO at t3.json or t3.lock, or a t3.json that is a link to
    // an endless file.
    let (notes, lock) = (b.root.join("home/.gruntas/t3.json"), b.root.join("home/.gruntas/t3.lock"));
    std::fs::remove_file(&notes).unwrap();
    mkfifo(&notes);
    assert!(b.within(30, &["setup", "--no-plugins"]).contains("t3.json"));
    assert!(b.within(30, &["setup", "status"]).contains("t3.json"));
    b.within(30, &["setup", "remove"]);
    b.within(30, &["providers", "rename", "claude:day", "claude:eve"]);
    std::fs::remove_file(&notes).unwrap();
    std::os::unix::fs::symlink("/dev/zero", &notes).unwrap();
    assert!(b.within(30, &["setup", "status"]).contains("t3.json"));
    std::fs::remove_file(&notes).unwrap();
    std::fs::remove_file(&lock).unwrap();
    mkfifo(&lock);
    b.within(30, &["setup", "--no-plugins"]);
    b.within(30, &["providers", "rename", "claude:eve", "claude:day"]);
    assert!(std::fs::symlink_metadata(&lock).unwrap().file_type().is_fifo(), "not ours: left");
}

/// What gruntas can't read safely is left alone and said: settings that are
/// a link to nothing, a launchers' directory that is a link, and a t3.json
/// that isn't JSON.
#[test]
fn links_and_a_broken_note_are_left_alone() {
    let b = Sandbox::new("links", &json!({}));
    std::fs::remove_file(b.file()).unwrap();
    std::os::unix::fs::symlink(b.root.join("nowhere.json"), b.file()).unwrap();
    assert!(b.setup().contains("is a link to nothing, so it was left alone"));
    assert!(b.file().is_symlink() && !b.root.join("nowhere.json").exists());
    assert!(b.status().contains("is a link to nothing"), "{}", b.status());
    std::fs::remove_file(b.file()).unwrap();
    b.write(&json!({}));
    // The launchers' directory a link: nothing written or removed through it.
    let elsewhere = b.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("claude-gone.sh"), "#!/bin/sh\n# Written by gruntas for T3 Code. Edits are overwritten.\n").unwrap();
    std::fs::create_dir_all(b.root.join("data/gruntas")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, b.root.join("data/gruntas/t3")).unwrap();
    assert!(b.setup().contains("is not a directory"));
    assert_eq!(b.settings(), json!({}));
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 1);
    std::fs::remove_file(b.root.join("data/gruntas/t3")).unwrap();
    // A t3.json that isn't JSON: nothing the person deleted is put back.
    b.setup();
    b.edit(|e| {
        e.as_object_mut().unwrap().remove("claude_work");
    });
    let theirs = b.settings();
    std::fs::write(b.root.join("home/.gruntas/t3.json"), "{ not json").unwrap();
    assert!(b.setup().contains("t3.json can't be read"));
    assert_eq!(b.settings(), theirs);
}

/// R-T3-7, R-T3-8: T3 Code's own entry, found on another account's
/// launcher, follows the plain harness's account; an entry on a launcher
/// with a driver of the person's is not added again; a config home that is
/// `~/.claude` however spelled is written as none.
#[test]
fn own_entries_and_odd_ones_follow_the_right_account() {
    let b = Sandbox::new("own", &json!({}));
    std::fs::create_dir_all(b.root.join("home/.claude")).unwrap();
    std::os::unix::fs::symlink(b.root.join("home/.claude"), b.root.join("accounts/claude-mine")).unwrap();
    b.accounts(&[("claude:work", "claude-work"), ("claude:mine", "claude-mine"), ("codex:team", "codex-team")]);
    b.write(&json!({ "providerInstances": {
        "claudeAgent": { "driver": "claudeAgent", "config": { "binaryPath": b.launcher("claude-work.sh") } },
        "mine": { "driver": "cursor", "config": { "binaryPath": b.launcher("codex-team.sh") } },
    } }));
    b.setup();
    let entries = b.settings()["providerInstances"].clone();
    assert_eq!(entries["claudeAgent"]["config"]["binaryPath"], b.launcher("claude-claude.sh"));
    assert!(entries.get("codex_team").is_none(), "{entries}");
    assert_eq!(entries["claude_mine"]["config"], json!({ "binaryPath": b.launcher("claude-mine.sh") }));
    assert_eq!(entries["claude_work"]["config"]["homePath"], b.home("claude-work"));
}

/// R-T3-12, R-T3-13: `setup remove` without T3 Code is
/// remembered, so a T3 Code installed later is left alone until setup.
#[test]
fn a_remove_without_t3_code_is_remembered() {
    let b = Sandbox::without_t3("remembered");
    b.gruntas(&["setup", "remove"]);
    b.install_t3();
    b.gruntas(&["providers", "rename", "claude:work", "claude:job"]);
    assert!(!b.file().exists(), "left alone");
    b.setup();
    assert_eq!(b.settings()["providerInstances"]["claude_job"]["displayName"], "job");
}
