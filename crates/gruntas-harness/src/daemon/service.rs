//! `gruntas server install`: the daemon as a service of the user's own — a
//! systemd user unit on Linux, a launchd agent on macOS (R-HOST-2,
//! R-SRV-3). Run that way it has no idle window (`GRUNTAS_HOST_IDLE=0`): the
//! service manager starts it and again if it dies, and it stays. On Linux
//! the user's linger makes their service manager, and so the unit, start at
//! boot and stay while they are logged out; `--login` leaves linger alone
//! and starts it at login, as the launchd agent always does.
//!
//! What is written is a pure function of the binary's path and the
//! environment it needs, so the files are tested as text; so is what
//! `install` runs, from what it found (`Found`). The service manager and
//! `loginctl` are only ever run by the caller.
//!
//! A service does not start from a shell, so it has none of the shell's
//! variables: a provider's key the daemon is to use is one `gruntas connect`
//! stored, not one exported in a shell profile. `GRUNTAS_HOME`, when set, is
//! carried into the unit so the daemon keeps the same home, and so is the
//! `PATH` of the shell that installs it: the agents' CLIs (Claude Code,
//! Codex) live where that shell finds them, and a service manager's own
//! `PATH` — launchd's always, systemd's at boot before anyone logs in —
//! has none of the places they install to.

use std::path::{Path, PathBuf};

pub const UNIT: &str = "gruntas-host.service";
pub const LABEL: &str = "com.gruntas.host";
/// Set in the service's environment, so the daemon it starts reports its
/// mode as `service` (R-SRV-1) rather than `started`.
pub const SERVICE_MARK: &str = "GRUNTAS_HOST_SERVICE";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Systemd,
    Launchd,
}

impl Platform {
    pub fn here() -> Platform {
        if cfg!(target_os = "macos") {
            Platform::Launchd
        } else {
            Platform::Systemd
        }
    }
}

/// Where the service file goes: `$XDG_CONFIG_HOME/systemd/user/` (else
/// `~/.config/systemd/user/`), or `~/Library/LaunchAgents/`.
pub fn path(platform: Platform, env: &dyn Fn(&str) -> String) -> Result<PathBuf, String> {
    let home = env("HOME");
    if home.is_empty() || !Path::new(&home).is_absolute() {
        return Err("there is no home directory to install the service in. Set HOME".into());
    }
    Ok(match platform {
        Platform::Systemd => {
            let config = env("XDG_CONFIG_HOME");
            let base = if !config.is_empty() && Path::new(&config).is_absolute() {
                PathBuf::from(config)
            } else {
                Path::new(&home).join(".config")
            };
            base.join("systemd/user").join(UNIT)
        }
        Platform::Launchd => Path::new(&home)
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist")),
    })
}

/// The variables the service runs with: no idle exit, the mark that says
/// the service started it (`SERVICE_MARK`), gruntas's home when it is not
/// the default, and the installing shell's `PATH`.
fn environment(env: &dyn Fn(&str) -> String) -> Vec<(&'static str, String)> {
    let mut vars = vec![
        ("GRUNTAS_HOST_IDLE", "0".to_string()),
        (SERVICE_MARK, "1".to_string()),
    ];
    let home = env("GRUNTAS_HOME");
    if !home.is_empty() {
        vars.push(("GRUNTAS_HOME", home));
    }
    let path = absolute_path(&env("PATH"));
    if !path.is_empty() {
        vars.push(("PATH", path));
    }
    vars
}

/// `path`'s absolute entries, each once, in order. An empty or relative
/// entry is the current directory, which an always-on daemon whose agents
/// work in cloned repositories is not to search; one with a control
/// character would break the service file's line.
fn absolute_path(path: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for p in path
        .split(':')
        .filter(|p| Path::new(p).is_absolute() && !p.chars().any(char::is_control))
    {
        if !kept.contains(&p) {
            kept.push(p);
        }
    }
    kept.join(":")
}

/// The service file's text. `login`: installed with `--login`, which the
/// unit says in its first line (`for_login` reads it back), so `status`
/// knows linger is none of its business.
pub fn render(
    platform: Platform,
    exe: &Path,
    log: &Path,
    env: &dyn Fn(&str) -> String,
    login: bool,
) -> String {
    match platform {
        Platform::Systemd => systemd(exe, log, env, login),
        Platform::Launchd => launchd(exe, log, env),
    }
}

/// What the unit's first line says when it was installed with `--login`.
const LOGIN_MARK: &str = "gruntas server install --login";

/// Whether a service file was installed to start at login only.
pub fn for_login(text: &str) -> bool {
    text.lines().next().is_some_and(|l| l.contains(LOGIN_MARK))
}

/// The binary a service file runs: systemd's `ExecStart`, its first word
/// unquoted, or launchd's first `ProgramArguments` string; none when the
/// file names none.
pub fn named_exe(text: &str) -> Option<PathBuf> {
    if let Some(line) = text.lines().find_map(|l| l.strip_prefix("ExecStart=")) {
        let word = match line.strip_prefix('"') {
            Some(rest) => {
                let mut out = String::new();
                let mut chars = rest.chars();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => out.extend(chars.next()),
                        '"' => break,
                        c => out.push(c),
                    }
                }
                out.replace("%%", "%")
            }
            None => line.split_whitespace().next()?.to_string(),
        };
        return Some(PathBuf::from(word));
    }
    let mut lines = text
        .lines()
        .skip_while(|l| l.trim() != "<key>ProgramArguments</key>");
    let first = lines.find_map(|l| {
        l.trim()
            .strip_prefix("<string>")?
            .strip_suffix("</string>")
            .map(str::to_string)
    })?;
    Some(PathBuf::from(
        first
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&amp;", "&"),
    ))
}

/// A systemd word, quoted: `\` and `"` escaped, and `%` doubled, which
/// systemd would read as a specifier.
fn quote(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
    )
}

/// The unit. Its output is appended to `host.log`, where the launchd agent
/// and a daemon started on demand write theirs; `append:` takes the rest of
/// the line as the path, so only its `%` is doubled.
fn systemd(exe: &Path, log: &Path, env: &dyn Fn(&str) -> String, login: bool) -> String {
    let vars: String = environment(env)
        .iter()
        .map(|(k, v)| format!("Environment={}\n", quote(&format!("{k}={v}"))))
        .collect();
    let written = if login {
        format!("# Written by {LOGIN_MARK}: it starts at login")
    } else {
        "# Written by gruntas server install: it starts at boot, with linger".to_string()
    };
    let log = log.display().to_string().replace('%', "%%");
    format!(
        "{written}. gruntas server uninstall removes it.\n\
         [Unit]\n\
         Description=gruntas server: agent sessions that outlive the terminal\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={} server run\n\
         {vars}\
         StandardOutput=append:{log}\n\
         StandardError=append:{log}\n\
         Restart=always\n\
         RestartSec=2\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        quote(&exe.display().to_string())
    )
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn launchd(exe: &Path, log: &Path, env: &dyn Fn(&str) -> String) -> String {
    let vars: String = environment(env)
        .iter()
        .map(|(k, v)| {
            format!(
                "\t\t<key>{}</key>\n\t\t<string>{}</string>\n",
                xml(k),
                xml(v)
            )
        })
        .collect();
    let (exe, log) = (
        xml(&exe.display().to_string()),
        xml(&log.display().to_string()),
    );
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <!-- Written by gruntas server install: it starts at login. gruntas server uninstall removes it. -->\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \t<key>Label</key>\n\
         \t<string>{LABEL}</string>\n\
         \t<key>ProgramArguments</key>\n\
         \t<array>\n\
         \t\t<string>{exe}</string>\n\
         \t\t<string>server</string>\n\
         \t\t<string>run</string>\n\
         \t</array>\n\
         \t<key>EnvironmentVariables</key>\n\
         \t<dict>\n\
         {vars}\
         \t</dict>\n\
         \t<key>RunAtLoad</key>\n\
         \t<true/>\n\
         \t<key>KeepAlive</key>\n\
         \t<true/>\n\
         \t<key>StandardOutPath</key>\n\
         \t<string>{log}</string>\n\
         \t<key>StandardErrorPath</key>\n\
         \t<string>{log}</string>\n\
         </dict>\n\
         </plist>\n"
    )
}

fn words(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// What `allowed` guards: the service managers, whose label (`LABEL`,
/// `UNIT`) is one per user account whatever `HOME` a gruntas runs with,
/// and the account's linger and crontab, which the ladder's rungs change.
const MANAGERS: [&str; 4] = ["launchctl", "systemctl", "loginctl", "crontab"];

/// Where a system's own programs live; a program found anywhere else is a
/// stand-in (a test's fake), which may be told anything.
const SYSTEM_DIRS: [&str; 11] = [
    "/bin/",
    "/sbin/",
    "/usr/",
    "/lib/",
    "/lib64/",
    "/nix/",
    "/run/current-system/",
    "/System/",
    "/opt/",
    "/snap/",
    "/etc/",
];

/// A service manager command run for its output, with no input, once
/// `allowed` lets it; refused, it is an error that says why. The program
/// run is the one `allowed` looked at.
pub fn output(
    argv: &[String],
    env: &dyn Fn(&str) -> String,
) -> std::io::Result<std::process::Output> {
    let program = allowed(argv, env).map_err(std::io::Error::other)?;
    std::process::Command::new(program)
        .args(&argv[1..])
        .stdin(std::process::Stdio::null())
        .output()
}

/// Whether this gruntas may run `argv`, and the program to run: the real
/// service manager only from the account's own home. Its agent or unit
/// is the account's one (`gui/<uid>/com.gruntas.host`,
/// `gruntas-host.service`), so a gruntas on any other `HOME` (a test's
/// scratch home), or a debug build on another `GRUNTAS_HOME`, that told
/// it to boot out or bootstrap would stop the person's own server, or
/// replace it with its own. A stand-in found on `PATH` before the real
/// one is let through: tests fake the manager that way. `env` is the
/// command's; the process's own is asked too, as the program is found on
/// its `PATH`.
pub fn allowed(argv: &[String], env: &dyn Fn(&str) -> String) -> Result<PathBuf, String> {
    let Some(program) = argv.first() else {
        return Err("nothing to run".into());
    };
    // `sudo` runs the command it names (the ladder's `sudo -n loginctl
    // enable-linger`) from its own secure path: guarded as that command,
    // judged by where `sudo` itself is found.
    let named = if program == "sudo" {
        argv[1..]
            .iter()
            .find(|a| !a.starts_with('-'))
            .unwrap_or(program)
    } else {
        program
    };
    if !MANAGERS.contains(&named.as_str()) {
        return Ok(PathBuf::from(program));
    }
    // An unset PATH is searched as execvp searches it.
    let path = std::env::var_os("PATH").map_or_else(
        || "/usr/bin:/bin:/usr/sbin:/sbin".to_string(),
        |p| p.to_string_lossy().into_owned(),
    );
    let Some(found) = on_path(program, &path) else {
        return Ok(PathBuf::from(program));
    };
    let process = |k: &str| std::env::var(k).unwrap_or_default();
    let account = account_home();
    let debug = cfg!(debug_assertions);
    [env, &process as &dyn Fn(&str) -> String]
        .into_iter()
        .try_for_each(|e| {
            foreign(
                &found,
                &e("HOME"),
                &e("GRUNTAS_HOME"),
                account.as_deref(),
                debug,
            )
            .map_or(Ok(()), Err)
        })
        .map(|()| found)
        .map_err(|why| format!("refused: {why}"))
}

/// Why the real service manager at `found` is not this gruntas's to
/// command, if it is not: `home` (and in a debug build `gruntas_home`)
/// is not `account`'s. None when `found` is a stand-in, or when nothing
/// says the home is another's (no account home known, no `HOME`).
pub fn foreign(
    found: &Path,
    home: &str,
    gruntas_home: &str,
    account: Option<&Path>,
    debug: bool,
) -> Option<String> {
    let real = std::fs::canonicalize(found).unwrap_or_else(|_| found.to_path_buf());
    let real = real.to_string_lossy();
    if !SYSTEM_DIRS.iter().any(|d| real.starts_with(d)) {
        return None;
    }
    let account = account?;
    if !home.is_empty() && !same(Path::new(home), account) {
        return Some(format!(
            "this gruntas runs on another home ({home}) than the account's ({}), and the service is the account's own",
            account.display()
        ));
    }
    if debug
        && !gruntas_home.is_empty()
        && !same(Path::new(gruntas_home), &account.join(".gruntas"))
    {
        return Some(format!(
            "this test build runs on another gruntas home ({gruntas_home}) than the account's, and the service is the account's own"
        ));
    }
    None
}

/// The same directory: both resolved when they exist, else as written.
fn same(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.components().eq(b.components()),
    }
}

/// `program`'s first file on `path`'s absolute entries.
fn on_path(program: &str, path: &str) -> Option<PathBuf> {
    if program.contains('/') {
        return Some(PathBuf::from(program));
    }
    path.split(':')
        .filter(|d| Path::new(d).is_absolute())
        .map(|d| Path::new(d).join(program))
        .find(|p| p.is_file())
}

/// This account's home, as the system's user database has it (not `HOME`).
fn account_home() -> Option<PathBuf> {
    // SAFETY: getpwuid_r writes only into `pw`, `buf` and `out`, all valid
    // for its call; `buf` outlives every read of what `pw` points into.
    unsafe {
        let mut pw: libc::passwd = std::mem::zeroed();
        let mut buf = vec![0 as libc::c_char; 16 * 1024];
        let mut out: *mut libc::passwd = std::ptr::null_mut();
        if libc::getpwuid_r(
            libc::getuid(),
            &mut pw,
            buf.as_mut_ptr(),
            buf.len(),
            &mut out,
        ) != 0
            || out.is_null()
            || pw.pw_dir.is_null()
        {
            return None;
        }
        let dir = std::ffi::CStr::from_ptr(pw.pw_dir)
            .to_string_lossy()
            .into_owned();
        (!dir.is_empty()).then(|| PathBuf::from(dir))
    }
}

/// The command that stops the running service through its manager, as the
/// person's `gruntas server stop` does once its daemon has exited (D16):
/// the service restarts after any exit it was not told of (`Restart=always`,
/// `KeepAlive`), so the manager is told. launchd's agent is booted out,
/// since `KeepAlive` brings back a stopped one; `gruntas server start`
/// bootstraps it again when its `kickstart` finds it not loaded.
pub fn stop(platform: Platform, uid: u32) -> Vec<String> {
    match platform {
        Platform::Systemd => words(&["systemctl", "--user", "stop", UNIT]),
        Platform::Launchd => words(&["launchctl", "bootout", &format!("gui/{uid}/{LABEL}")]),
    }
}

/// The service manager's commands that stop the service and unload it,
/// before its file is removed. `uid` is launchd's domain, `gui/<uid>`.
pub fn uninstall(platform: Platform, file: &Path, uid: u32) -> Vec<Vec<String>> {
    match platform {
        Platform::Systemd => vec![words(&["systemctl", "--user", "disable", "--now", UNIT])],
        Platform::Launchd => vec![words(&[
            "launchctl",
            "bootout",
            &format!("gui/{uid}"),
            &file.display().to_string(),
        ])],
    }
}

/// What `install` found in place before it changed anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The service file's text, when there is one.
    pub text: Option<String>,
    /// Set to start on its own: `systemctl --user is-enabled`; launchd's
    /// agent is whenever it is loaded.
    pub enabled: bool,
    /// Running now (`active`).
    pub active: bool,
    /// The user's linger, on Linux; None when it was not read.
    pub linger: Option<bool>,
    /// A daemon gruntas started on demand runs a turn and holds the socket
    /// the service would bind: the service is enabled, not started, and
    /// that daemon starts it once its turns finish (R-SRV-6, `handover_start`).
    pub held: bool,
}

/// One command `install` runs. One that need not succeed is said and run,
/// and its failure is no failure: an agent not loaded is already booted
/// out, and linger refused is the record's `linger_off`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub argv: Vec<String>,
    pub needed: bool,
}

/// What `install` does: whether it writes the file, the commands it runs in
/// order, and whether one of them starts the service, which the caller then
/// waits to see up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub write: bool,
    pub steps: Vec<Step>,
    pub starts: bool,
}

/// A service file without its comments: what the service manager reads.
/// Only the marker line moved (`--login`, or a file an older gruntas
/// wrote), the service has not changed.
fn body(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.starts_with("<!--"))
        .collect()
}

/// A service file's body without its `PATH`: what decides whether a loaded
/// launchd agent is reloaded. The `PATH` follows the shell `install` runs
/// from, and a different one is no reason to cut a running turn short; it
/// applies when the agent next loads.
fn program(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut lines = body(text).into_iter();
    while let Some(l) = lines.next() {
        if l.trim() == "<key>PATH</key>" {
            lines.next();
        } else if !l.starts_with("Environment=\"PATH=") {
            out.push(l);
        }
    }
    out
}

/// What `install` does, from what it found: write the file when its text
/// differs (a moved binary, a new gruntas, `--login` or not), then each
/// command still missing, in order. Everything in place, it does nothing.
///
/// A running systemd service is never restarted: `daemon-reload` reads the
/// new unit and `enable --now` starts it only when it is not running, so a
/// running daemon's turns go on and the new unit applies at its next start.
/// Neither is a daemon gruntas started that runs a turn (`Found::held`):
/// the unit is only enabled, and a launchd agent left to load at login.
pub fn install(
    platform: Platform,
    file: &Path,
    uid: u32,
    user: &str,
    login: bool,
    text: &str,
    found: &Found,
) -> Plan {
    let write = found.text.as_deref() != Some(text);
    let changed = found.text.as_deref().is_none_or(|t| body(t) != body(text));
    let step = |v: &[&str], needed| Step {
        argv: words(v),
        needed,
    };
    let mut steps = Vec::new();
    let starts = match platform {
        Platform::Systemd => {
            if changed {
                steps.push(step(&["systemctl", "--user", "daemon-reload"], true));
            }
            if found.held && !found.enabled {
                steps.push(step(&["systemctl", "--user", "enable", UNIT], true));
            } else if !found.held && (!found.enabled || !found.active) {
                steps.push(step(
                    &["systemctl", "--user", "enable", "--now", UNIT],
                    true,
                ));
            }
            // `--no-ask-password`: where linger needs root, it is refused at
            // once rather than asking for a password nobody may be there to
            // give.
            if !login && found.linger != Some(true) {
                steps.push(step(
                    &["loginctl", "--no-ask-password", "enable-linger", user],
                    false,
                ));
            }
            !found.active && !found.held
        }
        Platform::Launchd if found.held => false,
        Platform::Launchd => {
            let (domain, file) = (format!("gui/{uid}"), file.display().to_string());
            // A loaded agent is booted out before it is bootstrapped again,
            // since a second `bootstrap` of a loaded agent fails; one whose
            // file differs only in its `PATH` is left running.
            let reload = found
                .text
                .as_deref()
                .is_none_or(|t| program(t) != program(text));
            if found.active && reload {
                steps.push(step(&["launchctl", "bootout", &domain, &file], false));
            }
            let starts = !found.active || reload;
            if starts {
                steps.push(step(&["launchctl", "bootstrap", &domain, &file], true));
            }
            starts
        }
    };
    Plan {
        write,
        steps,
        starts,
    }
}

/// The command a daemon that handed over runs to start the service, once
/// it has stopped listening: the unit started, or the agent loaded, which
/// starts it.
pub fn handover_start(platform: Platform, file: &Path, uid: u32) -> Vec<String> {
    match platform {
        Platform::Systemd => words(&["systemctl", "--user", "start", UNIT]),
        Platform::Launchd => words(&[
            "launchctl",
            "bootstrap",
            &format!("gui/{uid}"),
            &file.display().to_string(),
        ]),
    }
}

/// The command that succeeds when the service is set to start on its own.
pub fn enabled(platform: Platform, uid: u32) -> Vec<String> {
    match platform {
        Platform::Systemd => words(&["systemctl", "--user", "is-enabled", UNIT]),
        Platform::Launchd => active(platform, uid),
    }
}

/// The command that says whether `user` lingers, and its answer read:
/// `Linger=yes` or `Linger=no`, else None.
pub fn linger_query(user: &str) -> Vec<String> {
    words(&["loginctl", "show-user", user, "--property=Linger"])
}

pub fn linger(stdout: &str) -> Option<bool> {
    match stdout.trim() {
        "Linger=yes" => Some(true),
        "Linger=no" => Some(false),
        _ => None,
    }
}

/// The command that starts the installed service now, as `gruntas server
/// start` does when no daemon runs (R-SRV-7). A daemon that exited cleanly
/// is not restarted by either manager, so it is started by name.
pub fn start(platform: Platform, uid: u32) -> Vec<String> {
    match platform {
        Platform::Systemd => vec![
            "systemctl".into(),
            "--user".into(),
            "start".into(),
            UNIT.into(),
        ],
        Platform::Launchd => vec![
            "launchctl".into(),
            "kickstart".into(),
            format!("gui/{uid}/{LABEL}"),
        ],
    }
}

/// The commands that register the service with its manager again and start
/// it (R-ONB2-2): for a service file the manager has not loaded, which
/// `start` cannot start. systemd reads the unit again and enables it;
/// launchd bootstraps the agent, which starts it (`RunAtLoad`).
pub fn register(platform: Platform, file: &Path, uid: u32) -> Vec<Vec<String>> {
    match platform {
        Platform::Systemd => vec![
            words(&["systemctl", "--user", "daemon-reload"]),
            words(&["systemctl", "--user", "enable", "--now", UNIT]),
        ],
        Platform::Launchd => vec![words(&[
            "launchctl",
            "bootstrap",
            &format!("gui/{uid}"),
            &file.display().to_string(),
        ])],
    }
}

/// The command that succeeds only once the service is up: `enable` asks
/// it before saying so, since `systemctl enable --now` succeeds for a unit
/// that fails a moment later.
pub fn active(platform: Platform, uid: u32) -> Vec<String> {
    match platform {
        Platform::Systemd => vec![
            "systemctl".into(),
            "--user".into(),
            "is-active".into(),
            UNIT.into(),
        ],
        Platform::Launchd => vec![
            "launchctl".into(),
            "print".into(),
            format!("gui/{uid}/{LABEL}"),
        ],
    }
}

/// The rungs setup climbs to keep the server on after logout (D2, R-ONB-9),
/// each tried only when the one before did not hold, none asking anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rung {
    /// The user service, with the user's own linger.
    Linger,
    /// `sudo -n loginctl enable-linger`: a passwordless sudo, or nothing.
    SudoLinger,
    /// A `setsid` server and one `@reboot` crontab line.
    Detached,
}

/// Where the ladder ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reached {
    /// The rung that held: the server stays on after logout.
    Stays(Rung),
    /// No rung held; `fix` is the one command that keeps it on.
    UntilLogout { fix: String },
}

/// Climbs the ladder: `holds` tries a rung and says whether it held.
pub fn climb(user: &str, mut holds: impl FnMut(Rung) -> bool) -> Reached {
    for rung in [Rung::Linger, Rung::SudoLinger, Rung::Detached] {
        if holds(rung) {
            return Reached::Stays(rung);
        }
    }
    Reached::UntilLogout {
        fix: format!("sudo loginctl enable-linger {user}"),
    }
}

impl Reached {
    /// The lines setup prints once the server answers (D3: ✓ only once
    /// true): what is true, and for the short case, with a person at the
    /// terminal, the command that fixes it, alone on its own line (D18).
    /// Off a terminal the fix is not printed: it needs sudo, which no
    /// unattended install runs (D2).
    pub fn lines(&self, person: bool) -> Vec<String> {
        match self {
            Reached::Stays(_) => {
                vec!["✓ Running in the background. It stays on after you log out.".into()]
            }
            Reached::UntilLogout { fix } if person => vec![
                "✓ Running in the background, until you log out. Keep it on:".into(),
                format!("  {fix}"),
            ],
            Reached::UntilLogout { .. } => {
                vec!["✓ Running in the background, until you log out".into()]
            }
        }
    }
}

/// `sudo -n loginctl enable-linger user`: never asks for a password.
pub fn sudo_linger(user: &str) -> Vec<String> {
    words(&["sudo", "-n", "loginctl", "enable-linger", user])
}

/// The marker on the crontab line setup adds.
pub const CRON_MARK: &str = "# gruntas server";

/// The `@reboot` line that starts the detached server; None when a value in
/// it has a control character, which would break the line. Cron reads an
/// unescaped `%` as a newline, so each is escaped.
pub fn cron_line(exe: &Path, env: &dyn Fn(&str) -> String) -> Option<String> {
    let vars: Vec<String> = environment(env)
        .iter()
        .map(|(k, v)| format!("{k}={}", shell_quote(v)))
        .collect();
    let line = format!(
        "@reboot env {} setsid {} server run >/dev/null 2>&1 {CRON_MARK}",
        vars.join(" "),
        shell_quote(&exe.display().to_string())
    );
    (!line.chars().any(char::is_control)).then(|| line.replace('%', "\\%"))
}

/// `crontab` text with `line` added once; None when it is already there.
pub fn cron_with(existing: &str, line: &str) -> Option<String> {
    if existing.lines().any(|l| l.trim_end().ends_with(CRON_MARK)) {
        return None;
    }
    let mut out = existing.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(line);
    out.push('\n');
    Some(out)
}

/// `crontab` text without setup's line; None when it was not there.
pub fn cron_without(existing: &str) -> Option<String> {
    let kept: Vec<&str> = existing
        .lines()
        .filter(|l| !l.trim_end().ends_with(CRON_MARK))
        .collect();
    (kept.len() != existing.lines().count()).then(|| {
        if kept.is_empty() {
            String::new()
        } else {
            kept.join("\n") + "\n"
        }
    })
}

/// The arguments of `/usr/bin/env` that start the detached server: the
/// service's variables, then the server.
pub fn detached(exe: &Path, env: &dyn Fn(&str) -> String) -> Vec<String> {
    let mut v: Vec<String> = environment(env)
        .iter()
        .map(|(k, x)| format!("{k}={x}"))
        .collect();
    v.extend([exe.display().to_string(), "server".into(), "run".into()]);
    v
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The directories harnesses install to, that a non-interactive shell's
/// `PATH` often lacks.
fn harness_dirs(home: &str) -> Vec<String> {
    let mut dirs = vec![
        format!("{home}/.local/bin"),
        format!("{home}/.cargo/bin"),
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
        "/home/linuxbrew/.linuxbrew/bin".into(),
    ];
    // The nvm default alias names a version directory, when one is installed.
    if let Ok(v) = std::fs::read_to_string(format!("{home}/.nvm/alias/default"))
        && let v = v.trim().trim_start_matches('v')
        && !v.is_empty()
        && v.chars().all(|c| c.is_ascii_digit() || c == '.')
        && let Ok(rd) = std::fs::read_dir(format!("{home}/.nvm/versions/node"))
    {
        let mut found: Vec<String> = rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.trim_start_matches('v').starts_with(v))
            .collect();
        found.sort();
        if let Some(n) = found.pop() {
            dirs.push(format!("{home}/.nvm/versions/node/{n}/bin"));
        }
    }
    dirs
}

/// The server's `PATH`: the login shell's (`$SHELL -lc 'echo $PATH'`, read
/// by the caller within 5 seconds) when it said one, else the current
/// `PATH`, then the harness directories not already in it.
pub fn merged_path(login_shell: Option<&str>, current: &str, home: &str) -> String {
    let base = login_shell
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or(current);
    let mut out: Vec<String> = base.split(':').map(str::to_string).collect();
    out.extend(harness_dirs(home));
    absolute_path(&out.join(":"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-ONB2-8, D16: the service is restarted after any exit the person
    /// didn't ask for, exit 0 included: systemd's `Restart=always`, launchd's
    /// `KeepAlive` true. The person's own stop goes through the service
    /// manager (`systemctl stop`, `launchctl bootout`), which no restart
    /// undoes.
    #[test]
    fn r_onb2_8_the_service_restarts_after_any_unrequested_exit() {
        let env = |k: &str| {
            if k == "HOME" {
                "/home/ada".to_string()
            } else {
                String::new()
            }
        };
        let (exe, log) = (
            Path::new("/usr/local/bin/gruntas"),
            Path::new("/home/ada/.gruntas/host.log"),
        );
        let unit = render(Platform::Systemd, exe, log, &env, false);
        assert!(
            unit.contains("\nRestart=always\n") && !unit.contains("Restart=on-failure"),
            "{unit}"
        );
        let plist = render(Platform::Launchd, exe, log, &env, false);
        assert!(
            plist.contains("<key>KeepAlive</key>\n\t<true/>") && !plist.contains("SuccessfulExit"),
            "{plist}"
        );
        assert_eq!(
            stop(Platform::Systemd, 501),
            ["systemctl", "--user", "stop", "gruntas-host.service"]
        );
        assert_eq!(
            stop(Platform::Launchd, 501),
            ["launchctl", "bootout", "gui/501/com.gruntas.host"]
        );
    }

    /// R-ONB2-6: the binary a service file names, as `render` writes it.
    #[test]
    fn r_onb2_6_a_service_file_names_its_binary() {
        let env = |k: &str| {
            if k == "HOME" {
                "/home/ada".to_string()
            } else {
                String::new()
            }
        };
        let log = Path::new("/home/ada/.gruntas/host.log");
        for exe in [
            "/usr/local/bin/gruntas",
            "/opt/my \"odd\" 100% & <dir>/gruntas",
        ] {
            for platform in [Platform::Systemd, Platform::Launchd] {
                assert_eq!(
                    named_exe(&render(platform, Path::new(exe), log, &env, false)).as_deref(),
                    Some(Path::new(exe)),
                    "{platform:?}"
                );
            }
        }
        assert_eq!(named_exe("[Service]\n"), None);
        assert_eq!(
            named_exe("ExecStart=/old/gruntas host serve\n").as_deref(),
            Some(Path::new("/old/gruntas"))
        );
    }

    fn env(k: &str) -> String {
        match k {
            "HOME" => "/home/ada".into(),
            "GRUNTAS_HOME" => "/srv/gruntas 100%".into(),
            "PATH" => "/home/ada/.local/bin:/usr/bin".into(),
            _ => String::new(),
        }
    }

    #[test]
    fn r_host_2_a_systemd_user_unit_runs_the_daemon_with_no_idle_exit() {
        assert_eq!(
            path(Platform::Systemd, &env).unwrap(),
            Path::new("/home/ada/.config/systemd/user/gruntas-host.service")
        );
        let unit = render(
            Platform::Systemd,
            Path::new("/opt/my gruntas/gruntas"),
            Path::new("/srv/gruntas 100%/host.log"),
            &env,
            false,
        );
        assert!(
            unit.contains("\nExecStart=\"/opt/my gruntas/gruntas\" server run\n"),
            "{unit}"
        );
        assert!(
            unit.contains("\nEnvironment=\"GRUNTAS_HOST_IDLE=0\"\n"),
            "{unit}"
        );
        assert!(
            unit.contains("\nEnvironment=\"GRUNTAS_HOST_SERVICE=1\"\n"),
            "{unit}"
        );
        // A `%` is a specifier to systemd: doubled, it is a `%`.
        assert!(
            unit.contains("\nEnvironment=\"GRUNTAS_HOME=/srv/gruntas 100%%\"\n"),
            "{unit}"
        );
        // The installing shell's PATH, so the agents' CLIs are found at boot.
        assert!(
            unit.contains("\nEnvironment=\"PATH=/home/ada/.local/bin:/usr/bin\"\n"),
            "{unit}"
        );
        let bare = |k: &str| if k == "PATH" { String::new() } else { env(k) };
        assert!(
            !render(
                Platform::Systemd,
                Path::new("/usr/bin/gruntas"),
                Path::new("/x.log"),
                &bare,
                false
            )
            .contains("PATH=")
        );
        assert!(unit.contains("\nWantedBy=default.target\n"), "{unit}");
        assert_eq!(
            start(Platform::Systemd, 501),
            ["systemctl", "--user", "start", "gruntas-host.service"]
        );
        let xdg = |k: &str| {
            if k == "XDG_CONFIG_HOME" {
                "/cfg".into()
            } else {
                env(k)
            }
        };
        assert_eq!(
            path(Platform::Systemd, &xdg).unwrap(),
            Path::new("/cfg/systemd/user/gruntas-host.service")
        );
    }

    /// R-SRV-3, R-SRV-7: the unit says how it was installed, and appends
    /// the daemon's output to the `host.log` the launchd agent writes.
    #[test]
    fn r_srv_3_the_unit_with_linger_and_with_login() {
        let boot = render(
            Platform::Systemd,
            Path::new("/usr/bin/gruntas"),
            Path::new("/srv/gruntas 100%/host.log"),
            &env,
            false,
        );
        assert!(boot.starts_with("# Written by gruntas server install: it starts at boot, with linger. gruntas server uninstall removes it.\n[Unit]\n"), "{boot}");
        assert!(boot.contains("\nStandardOutput=append:/srv/gruntas 100%%/host.log\nStandardError=append:/srv/gruntas 100%%/host.log\n"), "{boot}");
        assert!(!for_login(&boot));
        let login = render(
            Platform::Systemd,
            Path::new("/usr/bin/gruntas"),
            Path::new("/srv/gruntas 100%/host.log"),
            &env,
            true,
        );
        assert!(login.starts_with("# Written by gruntas server install --login: it starts at login. gruntas server uninstall removes it.\n[Unit]\n"), "{login}");
        assert!(for_login(&login));
        assert!(
            for_login("# Written by `gruntas server install --login`: it starts at login"),
            "a unit an older gruntas wrote"
        );
        // The rest is the same unit: what differs is linger, not the file.
        assert_eq!(
            boot.lines().skip(1).collect::<Vec<_>>(),
            login.lines().skip(1).collect::<Vec<_>>()
        );
    }

    #[test]
    fn r_host_2_a_launchd_agent_runs_the_daemon_with_no_idle_exit() {
        let file = path(Platform::Launchd, &env).unwrap();
        assert_eq!(
            file,
            Path::new("/home/ada/Library/LaunchAgents/com.gruntas.host.plist")
        );
        let plist = render(
            Platform::Launchd,
            Path::new("/opt/k&k/gruntas"),
            Path::new("/home/ada/.gruntas/host.log"),
            &env,
            false,
        );
        assert!(plist.contains("\n<!-- Written by gruntas server install: it starts at login. gruntas server uninstall removes it. -->\n"), "{plist}");
        assert!(
            plist.contains("<string>com.gruntas.host</string>"),
            "{plist}"
        );
        assert!(plist.contains("<string>/opt/k&amp;k/gruntas</string>\n\t\t<string>server</string>\n\t\t<string>run</string>"), "{plist}");
        assert!(
            plist.contains("<key>GRUNTAS_HOST_IDLE</key>\n\t\t<string>0</string>"),
            "{plist}"
        );
        assert!(
            plist.contains("<key>GRUNTAS_HOST_SERVICE</key>\n\t\t<string>1</string>"),
            "{plist}"
        );
        // launchd's own PATH is /usr/bin:/bin:/usr/sbin:/sbin: the shell's is carried.
        assert!(
            plist.contains("<key>PATH</key>\n\t\t<string>/home/ada/.local/bin:/usr/bin</string>"),
            "{plist}"
        );
        assert!(
            plist.contains(
                "<key>StandardErrorPath</key>\n\t<string>/home/ada/.gruntas/host.log</string>"
            ),
            "{plist}"
        );
        // A Mac's agent starts at login either way.
        assert_eq!(
            plist,
            render(
                Platform::Launchd,
                Path::new("/opt/k&k/gruntas"),
                Path::new("/home/ada/.gruntas/host.log"),
                &env,
                true
            )
        );
        assert_eq!(
            uninstall(Platform::Launchd, &file, 501),
            [["launchctl", "bootout", "gui/501", file.to_str().unwrap()]]
        );
        assert_eq!(
            uninstall(Platform::Systemd, &file, 501),
            [[
                "systemctl",
                "--user",
                "disable",
                "--now",
                "gruntas-host.service"
            ]]
        );
        assert_eq!(
            active(Platform::Launchd, 501),
            ["launchctl", "print", "gui/501/com.gruntas.host"]
        );
        assert_eq!(
            start(Platform::Launchd, 501),
            ["launchctl", "kickstart", "gui/501/com.gruntas.host"]
        );
        // R-ONB2-2: one not loaded is registered again, which `kickstart` cannot do.
        let plist = Path::new("/Users/ada/Library/LaunchAgents/com.gruntas.host.plist");
        assert_eq!(
            register(Platform::Launchd, plist, 501),
            [words(&[
                "launchctl",
                "bootstrap",
                "gui/501",
                "/Users/ada/Library/LaunchAgents/com.gruntas.host.plist"
            ])]
        );
        assert_eq!(
            register(Platform::Systemd, plist, 501),
            [
                words(&["systemctl", "--user", "daemon-reload"]),
                words(&["systemctl", "--user", "enable", "--now", UNIT])
            ]
        );
        assert_eq!(
            active(Platform::Systemd, 501),
            ["systemctl", "--user", "is-active", "gruntas-host.service"]
        );
        assert_eq!(
            enabled(Platform::Systemd, 501),
            ["systemctl", "--user", "is-enabled", "gruntas-host.service"]
        );
    }

    /// A22: the account's service manager is commanded only from the
    /// account's own home. A gruntas on a scratch `HOME` (a test's), or a
    /// debug build on a scratch `GRUNTAS_HOME`, is refused the real
    /// `launchctl` or `systemctl`, which would boot out the person's own
    /// agent; a stand-in found first on `PATH` (a test's fake) is not.
    #[test]
    fn a22_only_the_accounts_own_home_commands_its_service_manager() {
        let account = Path::new("/Users/ada");
        let real = Path::new("/bin/launchctl");
        assert_eq!(foreign(real, "/Users/ada", "", Some(account), true), None);
        assert_eq!(
            foreign(
                real,
                "/Users/ada/",
                "/Users/ada/.gruntas",
                Some(account),
                true
            ),
            None
        );
        let scratch = foreign(real, "/tmp/enrol-pipe/desktop", "", Some(account), false)
            .expect("a scratch HOME is refused");
        assert!(
            scratch.contains("/tmp/enrol-pipe/desktop") && scratch.contains("/Users/ada"),
            "{scratch}"
        );
        assert!(
            foreign(
                Path::new("/usr/bin/systemctl"),
                "/tmp/x",
                "",
                Some(account),
                false
            )
            .is_some()
        );
        // A debug build on another gruntas home; a release's person may keep theirs elsewhere.
        assert!(foreign(real, "/Users/ada", "/tmp/x/.gruntas", Some(account), true).is_some());
        assert_eq!(
            foreign(real, "/Users/ada", "/data/gruntas", Some(account), false),
            None
        );
        // A test's fake, wherever its home is.
        let dir =
            std::env::temp_dir().join(format!("gruntas-service-guard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("launchctl");
        std::fs::write(&fake, "#!/bin/sh\n").unwrap();
        assert_eq!(
            foreign(&fake, "/tmp/x", "/tmp/x/.gruntas", Some(account), true),
            None
        );
        // A link to a system program is that program.
        let link = dir.join("systemctl");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink("/usr/bin/true", &link).unwrap();
        assert!(foreign(&link, "/tmp/x", "", Some(account), false).is_some());
        // Nothing says the home is another's: no account home, no HOME.
        assert_eq!(foreign(real, "/tmp/x", "", None, true), None);
        assert_eq!(foreign(real, "", "", Some(account), false), None);
        // Found on PATH as the system finds it.
        assert_eq!(
            on_path("launchctl", &format!("rel:{}", dir.display())),
            Some(fake.clone())
        );
        assert_eq!(on_path("nothing-here", &dir.display().to_string()), None);
        // What it does not guard runs as named.
        let scratch_env = |k: &str| {
            if k == "HOME" {
                "/tmp/x".to_string()
            } else {
                String::new()
            }
        };
        assert_eq!(
            allowed(&words(&["sudo", "-n", "true"]), &scratch_env),
            Ok(PathBuf::from("sudo"))
        );
        // What `sudo` runs for the ladder is guarded as itself, where this
        // machine's `sudo` is the real one and its account has a home.
        let sudo = on_path("sudo", &std::env::var("PATH").unwrap_or_default());
        if sudo
            .is_some_and(|s| foreign(&s, "/tmp/x", "", account_home().as_deref(), false).is_some())
        {
            assert!(allowed(&sudo_linger("ada"), &scratch_env).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn argv(steps: &[Step]) -> Vec<String> {
        steps.iter().map(|s| s.argv.join(" ")).collect()
    }

    const NOTHING: Found = Found {
        text: None,
        enabled: false,
        active: false,
        linger: Some(false),
        held: false,
    };

    /// R-SRV-3: the commands in order, from nothing in place; then each
    /// missing piece alone; then nothing at all.
    #[test]
    fn r_srv_3_install_runs_what_is_missing_in_order() {
        let file = Path::new("/home/ada/.config/systemd/user/gruntas-host.service");
        let unit = "# Written at boot\nthe unit";
        let plan = install(Platform::Systemd, file, 1000, "ada", false, unit, &NOTHING);
        assert!(plan.write && plan.starts);
        assert_eq!(
            argv(&plan.steps),
            [
                "systemctl --user daemon-reload",
                "systemctl --user enable --now gruntas-host.service",
                "loginctl --no-ask-password enable-linger ada"
            ]
        );
        // Linger refused is the record's to say, not a failure.
        assert_eq!(
            plan.steps.iter().map(|s| s.needed).collect::<Vec<_>>(),
            [true, true, false]
        );
        let in_place = Found {
            text: Some(unit.into()),
            enabled: true,
            active: true,
            linger: Some(true),
            held: false,
        };
        let nothing = Plan {
            write: false,
            steps: vec![],
            starts: false,
        };
        assert_eq!(
            install(Platform::Systemd, file, 1000, "ada", false, unit, &in_place),
            nothing
        );
        // `--login` leaves linger alone, off or on.
        assert_eq!(
            install(
                Platform::Systemd,
                file,
                1000,
                "ada",
                true,
                unit,
                &Found {
                    linger: Some(false),
                    ..in_place.clone()
                }
            ),
            nothing
        );
        let login = install(Platform::Systemd, file, 1000, "ada", true, unit, &NOTHING);
        assert!(
            !argv(&login.steps).iter().any(|c| c.starts_with("loginctl")),
            "{login:?}"
        );
        let only =
            |found: Found| install(Platform::Systemd, file, 1000, "ada", false, unit, &found);
        assert_eq!(
            argv(
                &only(Found {
                    linger: Some(false),
                    ..in_place.clone()
                })
                .steps
            ),
            ["loginctl --no-ask-password enable-linger ada"]
        );
        let disabled = only(Found {
            enabled: false,
            ..in_place.clone()
        });
        assert_eq!(
            (argv(&disabled.steps), disabled.starts),
            (
                vec!["systemctl --user enable --now gruntas-host.service".to_string()],
                false
            )
        );
        let stopped = only(Found {
            active: false,
            ..in_place.clone()
        });
        assert_eq!(
            (argv(&stopped.steps), stopped.starts),
            (
                vec!["systemctl --user enable --now gruntas-host.service".to_string()],
                true
            )
        );
    }

    /// A running service is never restarted by `install`: a restart would
    /// interrupt its turns. A changed unit is written and read, and applies
    /// at the service's next start; a changed marker line alone is written,
    /// and nothing is run.
    #[test]
    fn r_srv_3_install_never_restarts_a_running_unit() {
        let file = Path::new("/home/ada/.config/systemd/user/gruntas-host.service");
        let unit = "# Written at boot\nExecStart=/usr/bin/gruntas host serve";
        let running = Found {
            text: Some("# Written by an older gruntas\nExecStart=/opt/gruntas host serve".into()),
            enabled: true,
            active: true,
            linger: Some(true),
            held: false,
        };
        let moved = install(Platform::Systemd, file, 1000, "ada", false, unit, &running);
        assert_eq!(
            (moved.write, argv(&moved.steps), moved.starts),
            (
                true,
                vec!["systemctl --user daemon-reload".to_string()],
                false
            )
        );
        assert!(
            !argv(&moved.steps)
                .iter()
                .any(|c| c.contains("restart") || c.contains(" start ") || c.contains("stop")),
            "{moved:?}"
        );
        // Off, the new unit is read, then started.
        let off = install(
            Platform::Systemd,
            file,
            1000,
            "ada",
            false,
            unit,
            &Found {
                active: false,
                ..running.clone()
            },
        );
        assert_eq!(
            (argv(&off.steps), off.starts),
            (
                vec![
                    "systemctl --user daemon-reload".to_string(),
                    "systemctl --user enable --now gruntas-host.service".to_string()
                ],
                true
            )
        );
        let marker = Found { text: Some("# Written by `gruntas machines always-on on`\nExecStart=/usr/bin/gruntas host serve".into()), ..running };
        assert_eq!(
            install(Platform::Systemd, file, 1000, "ada", false, unit, &marker),
            Plan {
                write: true,
                steps: vec![],
                starts: false
            }
        );
    }

    #[test]
    fn r_srv_3_install_bootstraps_a_launchd_agent_once() {
        let file = Path::new("/Users/ada/Library/LaunchAgents/com.gruntas.host.plist");
        let none = Found {
            linger: None,
            ..NOTHING
        };
        let plan = install(
            Platform::Launchd,
            file,
            501,
            "ada",
            false,
            "the plist",
            &none,
        );
        assert!(plan.write && plan.starts);
        assert_eq!(
            argv(&plan.steps),
            ["launchctl bootstrap gui/501 /Users/ada/Library/LaunchAgents/com.gruntas.host.plist"]
        );
        let loaded = Found {
            text: Some("<!-- old -->\nthe plist".into()),
            enabled: true,
            active: true,
            linger: None,
            held: false,
        };
        assert_eq!(
            install(
                Platform::Launchd,
                file,
                501,
                "ada",
                false,
                "<!-- old -->\nthe plist",
                &loaded
            ),
            Plan {
                write: false,
                steps: vec![],
                starts: false
            }
        );
        // Its comment alone moved: written, not reloaded.
        assert_eq!(
            install(
                Platform::Launchd,
                file,
                501,
                "ada",
                false,
                "<!-- new -->\nthe plist",
                &loaded
            ),
            Plan {
                write: true,
                steps: vec![],
                starts: false
            }
        );
        let moved = install(
            Platform::Launchd,
            file,
            501,
            "ada",
            false,
            "<!-- old -->\nthe new plist",
            &loaded,
        );
        assert_eq!(
            argv(&moved.steps),
            [
                "launchctl bootout gui/501 /Users/ada/Library/LaunchAgents/com.gruntas.host.plist",
                "launchctl bootstrap gui/501 /Users/ada/Library/LaunchAgents/com.gruntas.host.plist"
            ]
        );
        assert!(!moved.steps[0].needed && moved.starts);
        // Its PATH alone differs (another shell): written, not reloaded, so a
        // running turn goes on; the new PATH applies when the agent next loads.
        let env_of = |path: &'static str| {
            move |k: &str| {
                if k == "PATH" {
                    path.to_string()
                } else {
                    String::new()
                }
            }
        };
        let old = render(
            Platform::Launchd,
            Path::new("/opt/gruntas"),
            Path::new("/h/host.log"),
            &env_of("/usr/bin"),
            false,
        );
        let new = render(
            Platform::Launchd,
            Path::new("/opt/gruntas"),
            Path::new("/h/host.log"),
            &env_of("/venv/bin:/usr/bin"),
            false,
        );
        let running = Found {
            text: Some(old),
            ..loaded.clone()
        };
        assert_eq!(
            install(Platform::Launchd, file, 501, "ada", false, &new, &running),
            Plan {
                write: true,
                steps: vec![],
                starts: false
            }
        );
    }

    /// The PATH carried is its absolute entries, each once: an empty or a
    /// relative entry is the current directory.
    #[test]
    fn the_service_path_keeps_absolute_entries_once() {
        assert_eq!(absolute_path(":.:/a::b:/c:/a:"), "/a:/c");
        assert_eq!(absolute_path(".:bin"), "");
        assert_eq!(absolute_path("/a\n/b:/c"), "/c");
        let relative = |k: &str| {
            if k == "PATH" {
                ".:bin".to_string()
            } else {
                String::new()
            }
        };
        assert!(
            !render(
                Platform::Systemd,
                Path::new("/usr/bin/gruntas"),
                Path::new("/x.log"),
                &relative,
                false
            )
            .contains("PATH=")
        );
    }

    /// R-SRV-6: a daemon gruntas started that runs a turn holds the socket:
    /// the unit is enabled, not started, and the agent not loaded; the
    /// daemon runs `handover_start` once its turns finish.
    #[test]
    fn r_srv_6_install_enables_without_starting_while_a_turn_holds_the_socket() {
        let file = Path::new("/home/ada/.config/systemd/user/gruntas-host.service");
        let held = Found {
            held: true,
            ..NOTHING
        };
        let plan = install(
            Platform::Systemd,
            file,
            1000,
            "ada",
            false,
            "the unit",
            &held,
        );
        assert_eq!((plan.write, plan.starts), (true, false));
        assert_eq!(
            argv(&plan.steps),
            [
                "systemctl --user daemon-reload",
                "systemctl --user enable gruntas-host.service",
                "loginctl --no-ask-password enable-linger ada"
            ]
        );
        // Enabled already: nothing more to run.
        let enabled = install(
            Platform::Systemd,
            file,
            1000,
            "ada",
            false,
            "the unit",
            &Found {
                text: Some("the unit".into()),
                enabled: true,
                linger: Some(true),
                ..held.clone()
            },
        );
        assert_eq!(
            enabled,
            Plan {
                write: false,
                steps: vec![],
                starts: false
            }
        );
        assert_eq!(
            handover_start(Platform::Systemd, file, 1000),
            ["systemctl", "--user", "start", "gruntas-host.service"]
        );
        let plist = Path::new("/Users/ada/Library/LaunchAgents/com.gruntas.host.plist");
        let agent = install(
            Platform::Launchd,
            plist,
            501,
            "ada",
            false,
            "the plist",
            &Found {
                linger: None,
                ..held
            },
        );
        assert_eq!(
            (agent.write, agent.steps.len(), agent.starts),
            (true, 0, false)
        );
        assert_eq!(
            handover_start(Platform::Launchd, plist, 501),
            [
                "launchctl",
                "bootstrap",
                "gui/501",
                "/Users/ada/Library/LaunchAgents/com.gruntas.host.plist"
            ]
        );
    }

    #[test]
    fn r_srv_4_linger_is_read_from_loginctl() {
        assert_eq!(
            linger_query("ada"),
            ["loginctl", "show-user", "ada", "--property=Linger"]
        );
        assert_eq!(
            [linger("Linger=yes\n"), linger("Linger=no\n"), linger("")],
            [Some(true), Some(false), None]
        );
    }

    /// D2: each rung failing in turn, and the line printed is the true one.
    #[test]
    fn server_ladder() {
        let tried = std::cell::RefCell::new(Vec::new());
        let run = |works: &'static [Rung]| {
            tried.borrow_mut().clear();
            let r = climb("ada", |rung| {
                tried.borrow_mut().push(rung);
                works.contains(&rung)
            });
            (r, tried.borrow().clone())
        };
        let on = vec!["✓ Running in the background. It stays on after you log out.".to_string()];
        let (r, t) = run(&[Rung::Linger, Rung::SudoLinger, Rung::Detached]);
        assert_eq!((r.lines(true), t), (on.clone(), vec![Rung::Linger]));
        let (r, t) = run(&[Rung::SudoLinger, Rung::Detached]);
        assert_eq!(
            (r.clone(), t),
            (
                Reached::Stays(Rung::SudoLinger),
                vec![Rung::Linger, Rung::SudoLinger]
            )
        );
        assert_eq!(r.lines(false), on);
        let (r, t) = run(&[Rung::Detached]);
        assert_eq!(
            (r.lines(true), t),
            (on, vec![Rung::Linger, Rung::SudoLinger, Rung::Detached])
        );
        let (r, _) = run(&[]);
        assert_eq!(
            r.lines(true),
            [
                "✓ Running in the background, until you log out. Keep it on:",
                "  sudo loginctl enable-linger ada"
            ]
        );
        // Off a terminal, no sudo is suggested (D2).
        assert_eq!(
            r.lines(false),
            ["✓ Running in the background, until you log out"]
        );
        // Rung commands: never a password prompt; one crontab line, once.
        assert_eq!(
            sudo_linger("ada"),
            ["sudo", "-n", "loginctl", "enable-linger", "ada"]
        );
        let line = cron_line(Path::new("/home/ada/.local/bin/gruntas"), &env).unwrap();
        assert_eq!(cron_line(Path::new("/x\ny/gruntas"), &env), None);
        assert!(
            cron_line(Path::new("/x%y/gruntas"), &env)
                .unwrap()
                .contains("'/x\\%y/gruntas'")
        );
        assert!(
            line.starts_with("@reboot env ")
                && line.contains("setsid '/home/ada/.local/bin/gruntas' server run")
                && line.ends_with(CRON_MARK),
            "{line}"
        );
        let once = cron_with("MAILTO=\"\"", &line).unwrap();
        assert_eq!(once, format!("MAILTO=\"\"\n{line}\n"));
        assert_eq!(cron_with(&once, &line), None);
        assert_eq!(cron_without(&once).as_deref(), Some("MAILTO=\"\"\n"));
        assert_eq!(cron_without("MAILTO=\"\"\n"), None);
        let d = detached(Path::new("/x/gruntas"), &env);
        assert_eq!(d[d.len() - 3..], ["/x/gruntas", "server", "run"]);
        assert!(d.contains(&"GRUNTAS_HOST_IDLE=0".to_string()));
    }

    /// D2: the server's PATH is the login shell's, plus the harness
    /// directories; the current PATH stands in when the shell said none.
    #[test]
    fn server_path_from_login_shell() {
        let p = merged_path(Some("/usr/bin:/bin\n"), "/ignored", "/home/ada");
        assert!(p.starts_with("/usr/bin:/bin:/home/ada/.local/bin:"), "{p}");
        assert!(
            p.contains(":/opt/homebrew/bin") && !p.contains("ignored"),
            "{p}"
        );
        // Once each, absolute only.
        let q = merged_path(Some("/home/ada/.local/bin:rel:/usr/bin"), "", "/home/ada");
        assert_eq!(q.matches("/home/ada/.local/bin").count(), 1);
        assert!(!q.contains("rel"), "{q}");
        // No answer from the shell: the current PATH.
        for none in [None, Some("  ")] {
            assert!(
                merged_path(none, "/usr/bin:/sbin", "/home/ada")
                    .starts_with("/usr/bin:/sbin:/home/ada/.local/bin")
            );
        }
    }
}
