//! `gruntas server`: this machine's host daemon, as the person and their
//! agents name it (D2). `status` (and bare `server`) prints the server
//! record (R-SRV-1): whether this machine serves the person's other
//! machines, and for each thing in the way one blocker with the command
//! that fixes it. `--check` turns the state into the exit status (R-SRV-2).
//! `accept on|off` is `accept::accept`.
//!
//! The record is a pure function of what was read (`Inputs`), so each state
//! and each blocker is tested from its inputs; reading is `Inputs::here`,
//! which never starts a daemon.

use super::health::Machine;
use super::Ctx;
use crate::output::Format;
use gruntas_api::{fail, Error};
use gruntas_harness::daemon::{self, service};
use gruntas_harness::protocol::HostStatus;
use serde_json::{json, Value};

/// An announcement older than its TTL is gone from the registry: other
/// machines no longer see this one.
const FRESH_MS: u64 = gruntas_harness::sync::announce::TTL * 1000;

/// What the record is made from.
#[derive(Debug, Clone)]
pub(super) struct Inputs {
    pub platform: service::Platform,
    /// The service file, when it is installed.
    pub service_file: Option<std::path::PathBuf>,
    pub daemon: Option<HostStatus>,
    /// This gruntas's version: a daemon of another is stale.
    pub version: String,
    /// `sync.accept` in config.json.
    pub accept_setting: bool,
    /// config.json could not be read: the daemon then takes its
    /// announcement down and refuses every run, so nothing is accepted.
    pub config_unreadable: bool,
    pub signed_in: bool,
    pub machine: Machine,
    /// Whether any account here can run a task; None when it was not read.
    pub accounts_ready: Option<bool>,
    /// This machine's name, as the device list has it when it is on one.
    pub name: String,
    /// How long an on-demand daemon stays up idle.
    pub idle_minutes: u64,
}

/// One thing keeping this machine from serving.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Blocker {
    pub code: &'static str,
    /// What it stands in the way of: `boot`, `reachable` or `accepting`.
    pub blocks: &'static str,
    pub message: String,
    /// One command that fixes it; none when no command does.
    pub fix: Option<String>,
}

impl Blocker {
    fn new(code: &'static str, blocks: &'static str, message: impl Into<String>, fix: Option<&str>) -> Blocker {
        Blocker { code, blocks, message: message.into(), fix: fix.map(str::to_string) }
    }

    fn json(&self) -> Value {
        let mut v = json!({ "code": self.code, "blocks": self.blocks, "message": self.message });
        if let Some(fix) = &self.fix {
            v["fix"] = json!(fix);
        }
        v
    }

    fn said(&self) -> String {
        match &self.fix {
            Some(fix) => format!("{} — {fix}", self.message),
            None => self.message.clone(),
        }
    }
}

impl Inputs {
    pub fn installed(&self) -> bool {
        self.service_file.is_some()
    }

    pub fn running(&self) -> bool {
        self.daemon.is_some()
    }

    /// Other machines see this one: its daemon announced it within the
    /// announcement's TTL.
    pub fn reachable(&self) -> bool {
        self.daemon.as_ref().and_then(|d| d.last_announced_ms).is_some_and(|ms| ms < FRESH_MS)
    }

    /// Whether it takes tasks other machines hand it, as they see it: none
    /// when no account here can run one, whatever `sync.accept` says.
    pub fn accepting(&self) -> bool {
        self.reachable() && self.accept_setting && self.accounts_ready != Some(false)
    }

    /// A systemd user unit starts at boot (linger is SV02's to check); a
    /// launchd agent at login.
    pub fn starts_at_boot(&self) -> bool {
        self.installed() && self.platform == service::Platform::Systemd
    }

    /// Everything in the way, most fundamental first.
    pub fn blockers(&self) -> Vec<Blocker> {
        let mut out = Vec::new();
        if !self.installed() {
            out.push(Blocker::new("not_installed", "boot", format!("Not installed: it runs only while gruntas runs here, and for {} idle minutes after", self.idle_minutes), Some("gruntas server install")));
        } else if !self.running() {
            out.push(Blocker::new("not_running", "reachable", "Installed, but not running", Some("gruntas server start")));
        }
        if let Some(d) = &self.daemon
            && d.gruntas_version != self.version
        {
            out.push(Blocker::new("stale_daemon", "reachable", format!("It runs gruntas {}, and this is {}", d.gruntas_version, self.version), Some("gruntas server stop")));
        }
        // An announcement other machines see proves both, whatever this
        // machine's files say (a key in GRUNTAS_TOKEN reads as no
        // registration).
        if self.reachable() {
        } else if !self.signed_in {
            out.push(Blocker::new("not_signed_in", "reachable", "Not signed in to gruntas", Some("gruntas login")));
        } else {
            match &self.machine {
                Machine::Registered { .. } => {}
                Machine::NotApplicable(why) => out.push(Blocker::new("not_registered", "reachable", *why, None)),
                Machine::Unreadable => out.push(Blocker::new("not_registered", "reachable", "This machine's keys could not be read", Some("gruntas login"))),
                Machine::NotRegistered => out.push(Blocker::new("not_registered", "reachable", "This machine is not registered for sync", Some("gruntas login"))),
                Machine::Removed => out.push(Blocker::new("not_registered", "reachable", "This machine is no longer on your device list", Some("gruntas login"))),
            }
        }
        if self.accounts_ready == Some(false) {
            out.push(Blocker::new("no_account_ready", "accepting", "No account here can run a task", Some("gruntas connect")));
        }
        if self.config_unreadable {
            out.push(Blocker::new("accept_off", "accepting", "gruntas's config.json cannot be read, so it takes no work until it is fixed", None));
        } else if !self.accept_setting {
            out.push(Blocker::new("accept_off", "accepting", "Set not to take work from your other machines", Some("gruntas server accept on")));
        }
        out
    }

    /// Running, signed in and registered, but not seen: it has not
    /// announced yet, or its announcements stopped. The stable blocker
    /// codes have none for it, so only the human output says so.
    fn reachability_unexplained(&self, blockers: &[Blocker]) -> bool {
        self.running() && !self.reachable() && !blockers.iter().any(|b| b.blocks == "reachable")
    }

    /// `serving`, `limited`, `stopped` or `off` (R-SRV-2).
    pub fn state(&self, blockers: &[Blocker]) -> &'static str {
        match (self.running(), self.installed()) {
            (true, _) if blockers.is_empty() && self.reachable() => "serving",
            (true, _) => "limited",
            (false, true) => "stopped",
            (false, false) => "off",
        }
    }

    /// The record, as `--json` prints it.
    pub fn record(&self, socket: &str) -> Value {
        let blockers = self.blockers();
        let (file, unit) = match self.platform {
            service::Platform::Systemd => ("systemd", service::UNIT),
            service::Platform::Launchd => ("launchd", service::LABEL),
        };
        let daemon = self.daemon.as_ref().map(|d| {
            json!({
                "pid": d.pid,
                "version": d.gruntas_version,
                "stale": d.gruntas_version != self.version,
                "uptimeMs": d.uptime_ms,
                "lastAnnouncedMs": d.last_announced_ms,
                // In milliseconds; null when it never exits by itself.
                "idleWindow": d.idle_exit_ms,
                "mode": d.mode,
                "sessions": d.sessions,
            })
        });
        let mut record = json!({
            "state": self.state(&blockers),
            "installed": self.installed(),
            "running": self.running(),
            "startsAtBoot": self.starts_at_boot(),
            "reachable": self.reachable(),
            "accepting": self.accepting(),
            "acceptSetting": self.accept_setting,
            "power": "unknown",
            "machine": self.name,
            "blockers": blockers.iter().map(Blocker::json).collect::<Vec<_>>(),
            "service": { "platform": file, "file": self.service_file, "unit": unit },
            "socket": socket,
            "daemon": daemon,
        });
        // What `gruntas host status --json` printed, where it printed it,
        // so a script written against it still reads it (R-SRV-13). Its
        // `service`, the file's path, is now `service.file`.
        if let Some(d) = &self.daemon {
            let legacy = json!({
                "socket": d.socket,
                "pid": d.pid,
                "version": d.gruntas_version,
                "stale": d.gruntas_version != self.version,
                "uptimeMs": d.uptime_ms,
                "clients": d.clients.saturating_sub(1),
                "idleExitMs": d.idle_exit_ms,
                "websocket": d.websocket,
                "queuedBytes": d.queued_bytes,
                "caughtUp": d.caught_up,
                "sessions": d.sessions,
            });
            if let (Value::Object(r), Value::Object(l)) = (&mut record, legacy) {
                r.extend(l);
            }
        }
        record
    }

    /// The human lines.
    pub fn lines(&self) -> Vec<String> {
        let blockers = self.blockers();
        let name = &self.name;
        let starts = if self.platform == service::Platform::Launchd { "starts at login" } else { "starts at boot" };
        let mut out = Vec::new();
        match self.state(&blockers) {
            "serving" => out.push(format!("✓ Server on — '{name}' {starts}, reachable, taking work from your other machines")),
            "stopped" => out.push(format!("✗ Server stopped — '{name}' is installed, but not running")),
            "off" => {
                out.push(format!("✗ Server off — '{name}' is reachable only while gruntas runs here, and for {} idle minutes after", self.idle_minutes));
                out.push("  Turn it on: gruntas server install".into());
            }
            _ => {
                let reach = if self.reachable() { "is reachable" } else { "is not reachable from your other machines" };
                let work = if self.accepting() { "taking work" } else if self.reachable() { "but not taking work" } else { "" };
                let head = [reach, work].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(", ");
                out.push(format!("! Server on — '{name}' {head}"));
            }
        }
        if let Some(d) = &self.daemon {
            // A daemon older than the server reports neither its mode nor its
            // announcements: nothing is said of what it cannot tell.
            let announced = match (d.last_announced_ms, &d.mode) {
                (Some(ms), _) => format!(", announced {} ago", super::host::uptime(ms)),
                // The line below says it, unless a blocker says why.
                (None, Some(_)) if self.reachability_unexplained(&blockers) => String::new(),
                (None, Some(_)) => ", not announced yet".into(),
                (None, None) => String::new(),
            };
            out.push(format!("  up {}, gruntas {}{announced}", super::host::uptime(d.uptime_ms), d.gruntas_version));
        }
        if self.reachability_unexplained(&blockers) {
            let every = gruntas_harness::sync::announce::EVERY.as_secs();
            let said = match self.daemon.as_ref().and_then(|d| d.last_announced_ms) {
                None => format!("  It has not announced itself to your other machines yet; it does every {every}s"),
                Some(_) => format!("  Its last announcement has lapsed, so your other machines no longer see it; it announces every {every}s"),
            };
            out.push(said);
        }
        if self.platform == service::Platform::Launchd && self.installed() {
            out.push("  For a Mac that should serve after a restart, turn on automatic login.".into());
        }
        // `off` already said its one fix.
        if self.state(&blockers) != "off" {
            out.extend(blockers.iter().map(|b| format!("  ✗ {}", b.said())));
        }
        out
    }
}

impl Inputs {
    /// Read now: the service file, the daemon if one answers (never
    /// started), config.json, the account and this machine's keys, and the
    /// accounts' readiness.
    pub fn here(ctx: &Ctx) -> Result<Inputs, Error> {
        let platform = service::Platform::here();
        let service_file = service::path(platform, ctx.io.env).ok().filter(|p| p.is_file());
        let daemon = daemon::status(ctx.io.env, super::VERSION).map_err(|e| super::prompt::engine_error(&e.code, &e.message, e.status))?;
        // A config.json that cannot be read still prints the record (`host
        // status` never read it), as not accepting: the daemon refuses every
        // run then. The other settings take their defaults.
        let config = super::prompt::config_json();
        let config_unreadable = config.is_err();
        let config = config.unwrap_or_else(|_| json!({}));
        let accept_setting = !config_unreadable && gruntas_harness::sync::auto::policy(&gruntas_api::home::process_env, Some(&config)).is_ok_and(|p| p.accepting);
        let signed_in = super::agent::new_client(ctx).is_ok_and(|c| c.authenticated());
        let machine = Machine::here(ctx, signed_in);
        let accounts_ready = super::status::reports(ctx).ok().map(|(_, _, reports)| reports.iter().any(|r| r.readiness.is_ready()));
        let name = match &machine {
            Machine::Registered { name, .. } => name.clone(),
            _ => super::machine::name(ctx),
        };
        let idle_minutes = daemon::idle_window(ctx.io.env, Some(&config)).ok().flatten().unwrap_or(daemon::DEFAULT_IDLE).as_secs() / 60;
        Ok(Inputs { platform, service_file, daemon, version: super::VERSION.into(), accept_setting, config_unreadable, signed_in, machine, accounts_ready, name, idle_minutes })
    }
}

/// `gruntas server [status] [--check]`.
pub(super) fn status(ctx: &mut Ctx) -> Result<(), Error> {
    let inputs = Inputs::here(ctx)?;
    let socket = daemon::socket(ctx.io.env).map(|p| p.display().to_string()).unwrap_or_default();
    emit(ctx, &inputs, &socket)
}

/// Prints the record, and with `--check` answers its state as the exit
/// status: 0 serving, 4 limited, 6 stopped or off (R-SRV-2).
pub(super) fn emit(ctx: &mut Ctx, inputs: &Inputs, socket: &str) -> Result<(), Error> {
    let record = inputs.record(socket);
    let state = record["state"].as_str().unwrap_or_default().to_string();
    let failure = if ctx.f.check { checked(&state, &inputs.name) } else { None };
    if ctx.format != Format::Human {
        if let Some(mut err) = failure {
            // The record rides on the failure, so a script reads it either way.
            err.body.insert("details".into(), record);
            return Err(err);
        }
        let summary = format!("the server is {state}");
        return super::sessions::emit_data(ctx, record, summary);
    }
    for line in inputs.lines() {
        let _ = writeln!(ctx.io.stdout, "{line}");
    }
    failure.map_or(Ok(()), Err)
}

/// `--check`'s answer to a state: none when serving, else the failure whose
/// code the exit table makes 4 (limited) or 6 (stopped or off).
fn checked(state: &str, name: &str) -> Option<Error> {
    match state {
        "serving" => None,
        "limited" => Some(fail("server_limited", format!("'{name}' serves, but not fully: each blocker's fix says what is missing"))),
        _ => Some(fail("server_down", format!("'{name}' is not serving: gruntas server install"))),
    }
}

fn engine(e: gruntas_harness::engine::EngineError) -> Error {
    super::prompt::engine_error(&e.code, &e.message, e.status)
}

/// `gruntas server start`: a daemon left running with no idle exit until
/// `stop` or a restart (R-SRV-7). Installed, the service manager starts it,
/// once an on-demand daemon that is idle is stopped (one in use is left, and
/// that said); else the one running — or one started now — is told to drop
/// its idle exit, and its mode reads `started`. Run again, it changes
/// nothing. Ends by printing the record.
pub(super) fn start(ctx: &mut Ctx) -> Result<(), Error> {
    let platform = service::Platform::here();
    let installed = service::path(platform, ctx.io.env).is_ok_and(|p| p.is_file());
    let said = match daemon::status(ctx.io.env, super::VERSION).map_err(engine)? {
        // Started already, or the service's: there is no idle exit to drop.
        // One on demand with no idle window (`GRUNTAS_HOST_IDLE` 0) is still
        // told to stay, so its mode reads `started`, or handed over.
        Some(d) if d.idle_exit_ms.is_none() && d.mode.as_deref() != Some("on_demand") => format!("The server already runs (pid {}), with no idle exit", d.pid),
        // On demand, of this release or an older one: the service takes over.
        Some(d) if installed => {
            const LEFT: &str = "it was left running on demand, not handed to the service — `gruntas server start` again once it is idle";
            if let Some(err) = in_use(&d, LEFT) {
                return Err(err);
            }
            match daemon::stop(ctx.io.env, super::VERSION, false).map_err(engine) {
                Err(e) if refused(&e) => return Err(in_use_now(ctx, e, LEFT)?),
                r => r?,
            };
            start_service(ctx, platform)?;
            format!("Stopped the daemon started on demand (pid {}) and started the server's service: it runs until `gruntas server stop`", d.pid)
        }
        None if installed => {
            start_service(ctx, platform)?;
            "Started the server's service: it runs until `gruntas server stop`".into()
        }
        running => {
            let spawn = super::host::spawner(ctx)?;
            let d = daemon::stay(ctx.io.env, super::VERSION, &spawn).map_err(engine)?;
            let how = if running.is_some() { "Kept the server running" } else { "Started the server" };
            format!("{how} (pid {}) with no idle exit: it runs until `gruntas server stop` or a restart", d.pid)
        }
    };
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{said}");
    }
    status(ctx)
}

/// The installed service started through its manager, then waited for:
/// its daemon answers within five seconds, or the start failed.
fn start_service(ctx: &mut Ctx, platform: service::Platform) -> Result<(), Error> {
    // SAFETY: getuid has no preconditions and cannot fail.
    let c = service::start(platform, unsafe { libc::getuid() });
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "$ {}", c.join(" "));
    }
    match std::process::Command::new(&c[0]).args(&c[1..]).stdin(std::process::Stdio::null()).output() {
        Ok(o) if o.status.success() => {}
        Ok(o) => return Err(fail("service_failed", format!("`{}` failed: {} — `gruntas server install` repairs the service", c.join(" "), String::from_utf8_lossy(&o.stderr).trim()))),
        Err(e) => return Err(fail("service_failed", format!("`{}` could not run: {e}", c.join(" ")))),
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while daemon::status(ctx.io.env, super::VERSION).map_err(engine)?.is_none() {
        if std::time::Instant::now() >= deadline {
            let log = super::host::log_path(ctx).map(|p| p.display().to_string()).unwrap_or_default();
            return Err(fail("service_failed", format!("the service started, but its daemon did not answer within 5 s — its log says why: gruntas server logs ({log})")));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Ok(())
}

/// `gruntas server stop`: as `host stop` (refused while a turn runs, and
/// while another client is connected unless `--force`). `--if-idle`: only
/// when nothing uses it, else exit 4 naming what does (R-SRV-7).
pub(super) fn stop(ctx: &mut Ctx) -> Result<(), Error> {
    const NOT_STOPPED: &str = "it was not stopped";
    if ctx.f.if_idle
        && let Some(d) = daemon::status(ctx.io.env, super::VERSION).map_err(engine)?
        && let Some(err) = in_use(&d, NOT_STOPPED)
    {
        return Err(err);
    }
    match super::host::stop(ctx) {
        // A turn or a client that came since: the daemon refused it, and its
        // own message suggests `--force`, which `--if-idle` is not.
        Err(e) if ctx.f.if_idle && refused(&e) => Err(in_use_now(ctx, e, NOT_STOPPED)?),
        r => r,
    }
}

/// The daemon refused to stop: a turn runs, or another client is connected.
fn refused(e: &Error) -> bool {
    matches!(e.code().as_str(), "host_busy" | "host_in_use")
}

/// `in_use` from a fresh status, for a refusal that came after the check:
/// what uses it now; else the refusal as it came (a daemon that took the
/// stop and did not exit says so, with its own fix).
fn in_use_now(ctx: &Ctx, refusal: Error, so: &str) -> Result<Error, Error> {
    let now = daemon::status(ctx.io.env, super::VERSION).map_err(engine)?;
    Ok(now.and_then(|d| in_use(&d, so)).unwrap_or(refusal))
}

/// What keeps `stop --if-idle` (or `start`'s handover) from stopping the
/// daemon: the sessions a turn runs in, and the clients connected besides
/// the one asking. `so` says what was not done.
fn in_use(d: &HostStatus, so: &str) -> Option<Error> {
    let turns: Vec<&str> = d.sessions.iter().filter(|s| s.running).map(|s| s.session_id.as_str()).collect();
    // The status was asked on a connection of its own.
    let others = d.clients.saturating_sub(1);
    let mut what = Vec::new();
    if !turns.is_empty() {
        what.push(format!("a turn runs in {} {}", if turns.len() == 1 { "session" } else { "sessions" }, turns.join(", ")));
    }
    if others > 0 {
        what.push(format!("{others} other {} connected (an open gruntas, say)", if others == 1 { "client is" } else { "clients are" }));
    }
    if what.is_empty() {
        return None;
    }
    let mut err = fail("server_in_use", format!("the server is in use, so {so}: {}", what.join("; ")));
    err.body.insert("details".into(), json!({ "sessions": turns, "clients": others }));
    Some(err)
}

/// How many of the log's last lines `server logs` prints with no `-n`.
const LOG_LINES: usize = 200;

/// `gruntas server logs [--follow] [-n N]`: the last lines of `host.log`,
/// which the service and an on-demand daemon both write, as they are,
/// whatever their format; `--follow` then prints what is written after,
/// until interrupted. `--json` prints them as `lines`, and takes no
/// `--follow`.
pub(super) fn logs(ctx: &mut Ctx) -> Result<(), Error> {
    use std::io::{Read, Seek, SeekFrom};
    // Asked for by name, as help is: piped, the log stays its own lines.
    let json = ctx.f.json || ctx.filter.is_some() || ctx.f.format == "json";
    if json && ctx.f.follow {
        return Err(fail("bad_flag", "`--follow` prints the log as it is written, which is no JSON: drop `--json`, or `--follow`"));
    }
    let path = super::host::log_path(ctx)?;
    let n = if ctx.f.given.contains("lines") { ctx.f.lines as usize } else { LOG_LINES };
    let unreadable = |e: std::io::Error| fail("read_failed", format!("{} cannot be read: {e}", path.display()));
    let mut file = loop {
        match std::fs::File::open(&path) {
            Ok(f) => break f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && ctx.f.follow => std::thread::sleep(FOLLOW_EVERY),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(fail("no_log", format!("{} is not there yet: the server writes it once it runs (`gruntas server start`)", path.display()))),
            Err(e) => return Err(unreadable(e)),
        }
    };
    let mut at = tail_start(&mut file, n).map_err(unreadable)?;
    loop {
        file.seek(SeekFrom::Start(at)).map_err(unreadable)?;
        let mut new = Vec::new();
        at += file.read_to_end(&mut new).map_err(unreadable)? as u64;
        if json {
            let text = String::from_utf8_lossy(&new);
            let lines: Vec<&str> = text.lines().collect();
            let summary = format!("the last {} lines of {}", lines.len(), path.display());
            return super::sessions::emit_data(ctx, json!({ "lines": lines }), summary);
        }
        let _ = ctx.io.stdout.write_all(&new);
        let _ = ctx.io.stdout.flush();
        if !ctx.f.follow {
            return Ok(());
        }
        std::thread::sleep(FOLLOW_EVERY);
        // Emptied or replaced by something shorter: read it from its start.
        if std::fs::metadata(&path).is_ok_and(|m| m.len() < at) {
            file = std::fs::File::open(&path).map_err(unreadable)?;
            at = 0;
        }
    }
}

const FOLLOW_EVERY: std::time::Duration = std::time::Duration::from_millis(200);

/// Where the last `n` lines of `f` start, read from its end: `host.log` is
/// never rotated, so it is not read whole. A last line's own newline ends
/// it and starts no line after it.
fn tail_start(f: &mut (impl std::io::Read + std::io::Seek), n: usize) -> std::io::Result<u64> {
    use std::io::SeekFrom;
    let len = f.seek(SeekFrom::End(0))?;
    if n == 0 {
        return Ok(len);
    }
    let (mut end, mut seen) = (len, 0);
    let mut buf = vec![0u8; 64 * 1024];
    while end > 0 {
        let start = end.saturating_sub(buf.len() as u64);
        let chunk = &mut buf[..(end - start) as usize];
        f.seek(SeekFrom::Start(start))?;
        f.read_exact(chunk)?;
        for (i, b) in chunk.iter().enumerate().rev() {
            let at = start + i as u64;
            if *b == b'\n' && at + 1 != len {
                seen += 1;
                if seen == n {
                    return Ok(at + 1);
                }
            }
        }
        end = start;
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_harness::protocol::HostSession;

    #[test]
    fn r_srv_7_logs_start_at_the_last_n_lines() {
        let at = |text: &str, n| {
            let start = tail_start(&mut std::io::Cursor::new(text.as_bytes()), n).unwrap() as usize;
            text[start..].to_string()
        };
        assert_eq!(at("a\nb\nc\n", 2), "b\nc\n");
        assert_eq!(at("a\nb\nc", 2), "b\nc", "a last line with no newline is a line");
        assert_eq!(at("a\nb\nc\n", 5), "a\nb\nc\n");
        assert_eq!((at("a\nb\n", 0), at("", 3)), (String::new(), String::new()));
        // Across the read's 64 KiB blocks.
        let long: String = (0..20_000).map(|i| format!("line {i}\n")).collect();
        assert_eq!(at(&long, 3), "line 19997\nline 19998\nline 19999\n");
        assert_eq!(at(&long, 20_000), long);
    }

    #[test]
    fn r_srv_7_stop_if_idle_names_the_turns_and_the_other_clients() {
        let idle = daemon("2026.12.2", None);
        assert!(in_use(&idle, "it was not stopped").is_none(), "the one asking is no other client");
        let mut busy = daemon("2026.12.2", None);
        busy.clients = 3;
        busy.sessions = vec![HostSession { session_id: "s-1".into(), running: true, clients: 1, answering: 0 }, HostSession { session_id: "s-2".into(), running: false, clients: 0, answering: 0 }];
        let err = in_use(&busy, "it was not stopped").unwrap();
        assert_eq!(super::super::exit::code_for(&err), 4);
        assert_eq!(err.fix(), "the server is in use, so it was not stopped: a turn runs in session s-1; 2 other clients are connected (an open gruntas, say)");
        assert_eq!(err.body["details"], json!({ "sessions": ["s-1"], "clients": 2 }));
    }

    #[test]
    fn r_srv_2_check_exits_0_serving_4_limited_6_stopped_or_off() {
        let code = |state| checked(state, "desk").map_or(0, |e| super::super::exit::code_for(&e));
        assert_eq!(["serving", "limited", "stopped", "off"].map(code), [0, 4, 6, 6]);
    }

    fn daemon(version: &str, announced: Option<u64>) -> HostStatus {
        HostStatus {
            pid: 42,
            gruntas_version: version.into(),
            protocol_version: 1,
            socket: "/run/gruntas/host.sock".into(),
            uptime_ms: 3 * 86_400_000 + 2 * 3_600_000,
            clients: 1,
            idle_exit_ms: None,
            websocket: None,
            queued_bytes: 0,
            caught_up: 0,
            background: None,
            background_sessions: None,
            bridged: None,
            mode: Some("service".into()),
            last_announced_ms: announced,
            sessions: Vec::new(),
        }
    }

    /// A machine that serves: installed on Linux, running this version,
    /// announced 4 s ago, signed in, registered, an account ready, accepting.
    fn serving() -> Inputs {
        Inputs {
            platform: service::Platform::Systemd,
            service_file: Some("/home/ada/.config/systemd/user/gruntas-host.service".into()),
            daemon: Some(daemon("2026.12.2", Some(4_000))),
            version: "2026.12.2".into(),
            accept_setting: true,
            config_unreadable: false,
            signed_in: true,
            machine: Machine::Registered { name: "desk".into(), machines: 2, kit: true },
            accounts_ready: Some(true),
            name: "desk".into(),
            idle_minutes: 10,
        }
    }

    fn codes(i: &Inputs) -> Vec<&'static str> {
        i.blockers().iter().map(|b| b.code).collect()
    }

    #[test]
    fn r_srv_1_a_serving_machine_has_no_blocker_and_says_so() {
        let i = serving();
        assert_eq!((i.state(&i.blockers()), i.reachable(), i.accepting(), i.starts_at_boot()), ("serving", true, true, true));
        assert_eq!(i.lines(), ["✓ Server on — 'desk' starts at boot, reachable, taking work from your other machines", "  up 3d02h, gruntas 2026.12.2, announced 4s ago"]);
        let r = i.record("/run/gruntas/host.sock");
        assert_eq!((r["state"].as_str(), r["daemon"]["mode"].as_str(), r["daemon"]["lastAnnouncedMs"].as_u64()), (Some("serving"), Some("service"), Some(4_000)));
        assert_eq!(r["blockers"], json!([]));
        assert_eq!(r["service"]["unit"], "gruntas-host.service");
        for k in ["pid", "version", "stale", "uptimeMs", "lastAnnouncedMs", "idleWindow", "mode", "sessions"] {
            assert!(r["daemon"].get(k).is_some(), "daemon.{k}: {r}");
        }
    }

    /// R-SRV-13: every field `gruntas host status --json` had, where it had
    /// it; the service file's path is `service.file`.
    #[test]
    fn r_srv_13_the_record_carries_what_host_status_printed() {
        let r = serving().record("/run/gruntas/host.sock");
        for k in ["running", "socket", "pid", "version", "stale", "uptimeMs", "clients", "idleExitMs", "websocket", "queuedBytes", "caughtUp", "sessions", "service"] {
            assert!(r.get(k).is_some(), "{k}: {r}");
        }
        assert_eq!((r["pid"].as_u64(), r["clients"].as_u64()), (Some(42), Some(0)));
        let stopped = Inputs { daemon: None, ..serving() }.record("/run/gruntas/host.sock");
        assert_eq!((stopped["running"].as_bool(), stopped["socket"].as_str()), (Some(false), Some("/run/gruntas/host.sock")));
        assert_eq!(stopped["service"]["file"], "/home/ada/.config/systemd/user/gruntas-host.service");
    }

    #[test]
    fn r_srv_2_off_is_neither_installed_nor_running_and_names_install() {
        let i = Inputs { service_file: None, daemon: None, ..serving() };
        assert_eq!(i.state(&i.blockers()), "off");
        assert_eq!(codes(&i), ["not_installed"]);
        assert_eq!(i.lines(), ["✗ Server off — 'desk' is reachable only while gruntas runs here, and for 10 idle minutes after", "  Turn it on: gruntas server install"]);
        assert_eq!(i.record("")["daemon"], Value::Null);
    }

    #[test]
    fn r_srv_2_stopped_is_installed_and_not_running() {
        let i = Inputs { daemon: None, ..serving() };
        assert_eq!((i.state(&i.blockers()), codes(&i)), ("stopped", vec!["not_running"]));
        assert_eq!(i.blockers()[0].fix.as_deref(), Some("gruntas server start"));
    }

    #[test]
    fn r_srv_2_an_on_demand_daemon_not_installed_is_limited() {
        let i = Inputs { service_file: None, ..serving() };
        assert_eq!((i.state(&i.blockers()), codes(&i)), ("limited", vec!["not_installed"]));
        assert!(!i.starts_at_boot());
        assert!(i.lines()[0].starts_with("! Server on — 'desk' is reachable, taking work"), "{:?}", i.lines());
    }

    #[test]
    fn r_srv_1_each_blocker_comes_from_its_input() {
        let stale = Inputs { daemon: Some(daemon("2026.11.1", Some(4_000))), ..serving() };
        assert_eq!(codes(&stale), ["stale_daemon"]);
        assert_eq!(stale.state(&stale.blockers()), "limited");
        let unannounced = || daemon("2026.12.2", None);
        let out = Inputs { signed_in: false, daemon: Some(unannounced()), ..serving() };
        assert_eq!(codes(&out), ["not_signed_in"]);
        let unregistered = Inputs { machine: Machine::NotRegistered, daemon: Some(unannounced()), ..serving() };
        assert_eq!(codes(&unregistered), ["not_registered"]);
        let token = Inputs { machine: Machine::NotApplicable("This machine uses the key in GRUNTAS_TOKEN, which does not register it for sync"), daemon: Some(unannounced()), ..serving() };
        assert_eq!((codes(&token), token.blockers()[0].fix.clone()), (vec!["not_registered"], None));
        // Announced, it is signed in and registered, whatever the files say.
        let announced = Inputs { machine: Machine::NotRegistered, signed_in: false, ..serving() };
        assert_eq!(codes(&announced), Vec::<&str>::new());
        let none_ready = Inputs { accounts_ready: Some(false), ..serving() };
        assert_eq!((codes(&none_ready), none_ready.accepting()), (vec!["no_account_ready"], false));
        assert_eq!(none_ready.record("")["accepting"], false);
        assert_eq!(none_ready.lines()[0], "! Server on — 'desk' is reachable, but not taking work");
        let unread = Inputs { accounts_ready: None, ..serving() };
        assert_eq!(codes(&unread), Vec::<&str>::new());
        let declined = Inputs { accept_setting: false, ..serving() };
        assert_eq!((codes(&declined), declined.accepting()), (vec!["accept_off"], false));
        assert_eq!(declined.blockers()[0].fix.as_deref(), Some("gruntas server accept on"));
        assert_eq!(declined.lines()[0], "! Server on — 'desk' is reachable, but not taking work");
    }

    #[test]
    fn r_srv_1_an_announcement_past_its_ttl_is_not_reachable() {
        let lapsed = Inputs { daemon: Some(daemon("2026.12.2", Some(FRESH_MS))), ..serving() };
        assert_eq!((lapsed.reachable(), lapsed.state(&lapsed.blockers())), (false, "limited"));
        let never = Inputs { daemon: Some(daemon("2026.12.2", None)), ..serving() };
        assert_eq!((never.reachable(), never.accepting()), (false, false));
        // Said once: the line after says it, so the daemon's line doesn't.
        assert_eq!(never.lines()[1], "  up 3d02h, gruntas 2026.12.2", "{:?}", never.lines());
    }

    /// A config.json that cannot be read: not accepting, as the daemon
    /// refuses every run then, and no command to fix it.
    #[test]
    fn r_srv_1_an_unreadable_config_takes_no_work() {
        let broken = Inputs { accept_setting: false, config_unreadable: true, ..serving() };
        let blocker = broken.blockers().into_iter().find(|b| b.code == "accept_off").unwrap();
        assert_eq!((blocker.blocks, blocker.fix.as_deref()), ("accepting", None));
        assert!(blocker.message.contains("config.json"), "{}", blocker.message);
        assert_eq!((broken.accepting(), broken.state(&broken.blockers())), (false, "limited"));
    }

    /// Running, signed in and registered, but not announced yet or no
    /// longer: limited with no blocker (the stable codes have none for it),
    /// and the human output says why in one line.
    #[test]
    fn r_srv_1_a_daemon_not_announced_says_so_with_no_blocker() {
        let never = Inputs { daemon: Some(daemon("2026.12.2", None)), ..serving() };
        assert_eq!((never.state(&never.blockers()), codes(&never)), ("limited", vec![]));
        assert_eq!(never.record("")["blockers"], json!([]));
        assert_eq!(never.lines()[2], "  It has not announced itself to your other machines yet; it does every 10s");
        let lapsed = Inputs { daemon: Some(daemon("2026.12.2", Some(FRESH_MS + 5_000))), ..serving() };
        assert_eq!((lapsed.state(&lapsed.blockers()), codes(&lapsed)), ("limited", vec![]));
        assert_eq!(lapsed.lines()[2], "  Its last announcement has lapsed, so your other machines no longer see it; it announces every 10s");
        // A blocker in the way of being reachable says it instead.
        let out = Inputs { signed_in: false, ..never };
        assert!(!out.lines().iter().any(|l| l.contains("it does every")), "{:?}", out.lines());
        assert!(out.lines()[1].ends_with(", not announced yet"), "{:?}", out.lines());
    }

    #[test]
    fn r_srv_1_a_launchd_agent_starts_at_login_and_says_how_to_serve_after_a_restart() {
        let mac = Inputs { platform: service::Platform::Launchd, ..serving() };
        assert_eq!((mac.state(&mac.blockers()), mac.starts_at_boot()), ("serving", false));
        assert!(mac.lines()[0].contains("'desk' starts at login, reachable"), "{:?}", mac.lines());
        assert!(mac.lines().iter().any(|l| l.contains("turn on automatic login")));
        assert_eq!(mac.record("")["service"]["unit"], "com.gruntas.host");
    }
}
