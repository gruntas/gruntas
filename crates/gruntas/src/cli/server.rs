//! `gruntas server`: this machine's host daemon, as the person and their
//! agents name it (D2). `status` (and bare `server`) prints the server
//! record (R-SRV-1): whether this machine serves the person's other
//! machines, and for each thing in the way one blocker with the command
//! that fixes it. `--check` turns the state into the exit status (R-SRV-2).
//! `accept on|off` is `accept::accept`. `install [--login]` sets the
//! service to start at boot (R-SRV-3, R-SRV-4) and `uninstall` takes it
//! away, recording that the person declined the server (R-SRV-5); the
//! service file and the commands are `service::install`'s.
//!
//! The daemon's own record of itself, `server.json` (`daemon::state`), is
//! one of the inputs: why its announcements fail, whether the service
//! manager has it loaded, and the person's own off, which `decline` writes
//! beside config.json's `server.declined`.
//!
//! The record is a pure function of what was read (`Inputs`), so each state
//! and each blocker is tested from its inputs; reading is `Inputs::here`,
//! which never starts a daemon.

use super::Ctx;
use super::health::Machine;
use super::power::Power;
use crate::output::Format;
use gruntas_api::{Error, fail};
use gruntas_harness::daemon::state::{self as server_state, Off, ServerState, Unseen};
use gruntas_harness::daemon::{self, service};
use gruntas_harness::protocol::HostStatus;
use serde_json::{Value, json};

/// An announcement older than its TTL is gone from the registry: other
/// machines no longer see this one.
const FRESH_MS: u64 = gruntas_harness::sync::announce::TTL * 1000;

/// What the record is made from.
#[derive(Debug, Clone)]
pub(super) struct Inputs {
    pub platform: service::Platform,
    /// The service file, when it is installed.
    pub service_file: Option<std::path::PathBuf>,
    /// The service was installed with `--login`: linger is none of its
    /// business.
    pub login: bool,
    /// The user's linger, on Linux; None when it was not read.
    pub linger: Option<bool>,
    /// The login name `sudo loginctl enable-linger` takes.
    pub user: String,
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
    /// Which process read them: `server` or `shell` (`status::seen`).
    pub accounts_seen_by: &'static str,
    /// One line, when this shell reads them otherwise than the server.
    pub accounts_note: Option<String>,
    /// This machine's name, as the device list has it when it is on one.
    pub name: String,
    /// How long an on-demand daemon stays up idle.
    pub idle_minutes: u64,
    /// What this machine draws from now: on battery it takes no one
    /// else's work (R-SRV-8).
    pub power: Power,
    /// This machine's auto-upgrade as its daemon announces it, and the
    /// line that says it (R-AUP-17); none where it could not be read.
    pub auto_upgrade: Option<(gruntas_client::presence::AutoUpgrade, String)>,
    /// `server.json`, the daemon's record of itself; none when absent.
    pub state: Option<ServerState>,
    /// Now, in milliseconds since the Unix epoch: what `state` is read at.
    pub now_ms: i64,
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
    /// `not_announced`'s last refusal, as `server.json` has it (R-ONB2-4).
    pub last_error: Option<server_state::LastError>,
}

impl Blocker {
    fn new(
        code: &'static str,
        blocks: &'static str,
        message: impl Into<String>,
        fix: Option<&str>,
    ) -> Blocker {
        Blocker {
            code,
            blocks,
            message: message.into(),
            fix: fix.map(str::to_string),
            last_error: None,
        }
    }

    fn json(&self) -> Value {
        let mut v = json!({ "code": self.code, "blocks": self.blocks, "message": self.message });
        if let Some(fix) = &self.fix {
            v["fix"] = json!(fix);
        }
        if let Some(e) = &self.last_error {
            v["lastError"] = json!(e);
        }
        v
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
        self.daemon
            .as_ref()
            .and_then(|d| d.last_announced_ms)
            .is_some_and(|ms| ms < FRESH_MS)
    }

    /// Whether it takes tasks other machines hand it, as they see it: none
    /// when no account here can run one, whatever `sync.accept` says.
    pub fn accepting(&self) -> bool {
        self.reachable()
            && self.accept_setting
            && self.accounts_ready != Some(false)
            && self.power != Power::Battery
    }

    /// A systemd user unit starts at boot when the user lingers, unless it
    /// was installed with `--login`; a launchd agent at login.
    pub fn starts_at_boot(&self) -> bool {
        self.installed()
            && self.platform == service::Platform::Systemd
            && !self.login
            && self.linger == Some(true)
    }

    /// Whether the service manager has the service loaded: a daemon it
    /// started says so, else `server.json` as last seen; none not known.
    pub fn loaded(&self) -> Option<bool> {
        if self
            .daemon
            .as_ref()
            .is_some_and(|d| d.mode.as_deref() == Some("service"))
        {
            return Some(true);
        }
        self.state.as_ref().and_then(|s| s.loaded)
    }

    /// When the service starts it by itself: `boot` for a lingering
    /// systemd unit; `login` for a loaded launchd agent (D15), and for a
    /// unit installed with `--login`; none otherwise.
    pub fn starts_at(&self) -> Option<&'static str> {
        match self.platform {
            _ if self.starts_at_boot() => Some("boot"),
            service::Platform::Launchd if self.installed() && self.loaded() == Some(true) => {
                Some("login")
            }
            service::Platform::Systemd if self.installed() && self.login => Some("login"),
            _ => None,
        }
    }

    /// D15, R-ONB2-4: running, with nothing else in the way of being seen
    /// (`explained`), and not seen past `server_state::GRACE_MS` of its
    /// start, or refused: why, in words, and the refusal when there is one.
    fn not_announced(&self, explained: bool) -> Option<(String, Option<server_state::LastError>)> {
        let d = self.daemon.as_ref()?;
        if explained || self.reachable() {
            return None;
        }
        // This daemon's own refusal; a record another daemon left says nothing of it.
        let state = self
            .state
            .as_ref()
            .filter(|s| s.answering && s.pid == Some(d.pid));
        // Sync off is the person's choice, not a fault.
        if state.is_some_and(ServerState::sync_off) {
            return None;
        }
        if let Some(Unseen::Refused(e)) = state.and_then(|s| s.unseen(self.now_ms)) {
            return Some((e.message.clone(), Some(e)));
        }
        if (d.uptime_ms as i64) < server_state::GRACE_MS {
            return None;
        }
        let unseen = if d.last_announced_ms.is_some() {
            Unseen::Lapsed
        } else {
            Unseen::NotYet
        };
        Some((unseen.words(), None))
    }

    /// Installed to start at boot, but linger is off: it starts at login
    /// and stops at logout (R-SRV-4).
    fn linger_off(&self) -> bool {
        self.installed()
            && self.platform == service::Platform::Systemd
            && !self.login
            && self.linger == Some(false)
    }

    /// Everything in the way, most fundamental first.
    pub fn blockers(&self) -> Vec<Blocker> {
        let mut out = Vec::new();
        if !self.installed() {
            out.push(Blocker::new("not_installed", "boot", format!("Not installed: it runs only while gruntas runs here, and for {} idle minutes after", self.idle_minutes), Some("gruntas server install")));
        } else if !self.running() {
            out.push(Blocker::new(
                "not_running",
                "reachable",
                "Installed, but not running",
                Some("gruntas server start"),
            ));
        }
        // Installed while a turn ran in a daemon gruntas started: it hands
        // over once its turns finish (R-SRV-6), and nothing hurries it.
        if self.daemon.as_ref().is_some_and(|d| d.takeover_pending) {
            out.push(Blocker::new(
                "takeover_pending",
                "boot",
                "The server takes over when the running turns finish",
                None,
            ));
        }
        if self.linger_off() {
            out.push(Blocker::new(
                "linger_off",
                "boot",
                "Linger is off",
                Some(&format!("sudo loginctl enable-linger {}", self.user)),
            ));
        }
        if let Some(d) = &self.daemon
            && d.gruntas_version != self.version
        {
            out.push(Blocker::new(
                "stale_daemon",
                "reachable",
                format!(
                    "It runs gruntas {}, and this is {}: a restart puts it on this one",
                    d.gruntas_version, self.version
                ),
                Some(super::health::REPAIR),
            ));
        }
        // An announcement other machines see proves both, whatever this
        // machine's files say (a key in GRUNTAS_TOKEN reads as no
        // registration).
        if self.reachable() {
        } else if !self.signed_in {
            out.push(Blocker::new(
                "not_signed_in",
                "reachable",
                "Not signed in to gruntas",
                Some("gruntas login"),
            ));
        } else {
            match &self.machine {
                Machine::Registered { .. } => {
                    let explained = out.iter().any(|b| b.blocks == "reachable");
                    if let Some((why, last_error)) = self.not_announced(explained) {
                        out.push(Blocker {
                            last_error,
                            ..Blocker::new(
                                "not_announced",
                                "reachable",
                                format!("{}: {why}", super::health::NOT_VISIBLE),
                                Some("gruntas doctor --fix"),
                            )
                        });
                    }
                }
                Machine::NotApplicable(why) => {
                    out.push(Blocker::new("not_registered", "reachable", *why, None))
                }
                Machine::Unreadable => out.push(Blocker::new(
                    "not_registered",
                    "reachable",
                    "This machine's keys could not be read",
                    Some("gruntas login"),
                )),
                Machine::NotRegistered => out.push(Blocker::new(
                    "not_registered",
                    "reachable",
                    "This machine is not registered for sync",
                    Some("gruntas login"),
                )),
                Machine::Removed => out.push(Blocker::new(
                    "not_registered",
                    "reachable",
                    "This machine is no longer on your device list",
                    Some("gruntas login"),
                )),
            }
        }
        if self.accounts_ready == Some(false) {
            out.push(Blocker::new(
                "no_account_ready",
                "accepting",
                "No account here can run a task",
                Some("gruntas connect"),
            ));
        }
        if self.config_unreadable {
            out.push(Blocker::new(
                "accept_off",
                "accepting",
                "gruntas's config.json cannot be read, so it takes no work until it is fixed",
                None,
            ));
        } else if !self.accept_setting {
            out.push(Blocker::new(
                "accept_off",
                "accepting",
                "Set not to take work from your other machines",
                Some("gruntas server accept on"),
            ));
        } else if self.power == Power::Battery {
            // `accept_off` wins, as the announcement's reason does: set not
            // to take work, the battery is not what is in the way.
            out.push(Blocker::new(
                "on_battery",
                "accepting",
                "On battery: it takes work again on mains power",
                None,
            ));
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
            "startsAt": self.starts_at(),
            "loaded": self.loaded(),
            "off": self.state.as_ref().and_then(|s| s.off),
            "reachable": self.reachable(),
            "accepting": self.accepting(),
            "acceptSetting": self.accept_setting,
            "power": match self.power {
                Power::Ac => "ac",
                Power::Battery => "battery",
                Power::Unknown => "unknown",
            },
            "machine": self.name,
            "accountsSeenBy": self.accounts_seen_by,
            "blockers": blockers.iter().map(Blocker::json).collect::<Vec<_>>(),
            "service": { "platform": file, "file": self.service_file, "unit": unit },
            "socket": socket,
            "daemon": daemon,
            "autoUpgrade": self.auto_upgrade.as_ref().map(|(u, _)| u),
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

    /// The screen's line 1: what state it is in, in words.
    fn headline(&self, state: &str, stale: bool, blockers: &[Blocker], colour: bool) -> String {
        use crate::output::ui::{Glyph, facts};
        let linger_off = blockers.iter().any(|b| b.code == "linger_off");
        let on_battery = blockers.iter().any(|b| b.code == "on_battery");
        match state {
            _ if stale => format!(
                "{} Server is on, a version behind",
                Glyph::Warn.paint(colour)
            ),
            "serving" => format!(
                "{} {}",
                Glyph::Ok.paint(colour),
                facts(
                    colour,
                    &[
                        "Server on".to_string(),
                        "taking work from your other machines".to_string()
                    ]
                )
            ),
            "stopped" => format!("{} Server stopped", Glyph::Fail.paint(colour)),
            "off" => format!("{} Server off", Glyph::Fail.paint(colour)),
            _ if linger_off => {
                format!("{} Server on, until you log out", Glyph::Warn.paint(colour))
            }
            _ if !self.reachable() => format!(
                "{} Server on, not reachable from your other machines",
                Glyph::Warn.paint(colour)
            ),
            _ if on_battery => format!(
                "{} Server on, not taking work on battery",
                Glyph::Warn.paint(colour)
            ),
            _ if !self.accepting() => {
                format!("{} Server on, not taking work", Glyph::Warn.paint(colour))
            }
            _ => format!("{} Server on", Glyph::Warn.paint(colour)),
        }
    }

    /// The one next action, where there is one: none when the not-visible
    /// lead said its own.
    fn hint(
        &self,
        state: &str,
        stale: bool,
        newer: bool,
        lead: bool,
        linger_off: bool,
        blockers: &[Blocker],
    ) -> Option<(String, String)> {
        if lead {
            None
        } else if stale {
            Some((
                format!("Restart it on {}", self.version),
                "gruntas server restart".into(),
            ))
        } else if newer {
            Some(("Upgrade this CLI".into(), "gruntas upgrade".into()))
        } else {
            match state {
                "off" => Some(("Turn it on".into(), "gruntas server install".into())),
                "serving" => None,
                _ => blockers.iter().find_map(|b| {
                    b.fix.clone().map(|f| {
                        (
                            if linger_off {
                                "Fix it, then gruntas server install".into()
                            } else {
                                "Fix it".to_string()
                            },
                            f,
                        )
                    })
                }),
            }
        }
    }

    /// The human lines (CLI language D11): what is in the way of being
    /// seen, first (onboarding D15); a headline; the machine, how long it
    /// has been up, its version and when it starts, as key and value; each
    /// blocker on a `!` line; and one `→`.
    #[cfg(test)]
    pub fn lines(&self) -> Vec<String> {
        self.lines_in(false)
    }

    /// `lines`, with colour on the glyphs where the terminal has it.
    pub fn lines_in(&self, colour: bool) -> Vec<String> {
        use crate::output::ui::{Block, Glyph, hint_lines};
        let blockers = self.blockers();
        let state = self.state(&blockers);
        let mut out = Vec::new();
        let lead = blockers.iter().find(|b| b.code == "not_announced");
        if let Some(b) = lead {
            let why = b
                .message
                .strip_prefix(super::health::NOT_VISIBLE)
                .map_or(b.message.as_str(), |w| {
                    w.trim_start_matches(':').trim_start()
                });
            out.extend(super::health::not_visible_lead(why));
            out.push(String::new());
        }
        // A version behind: said in the headline, and restarted in the hint.
        // A newer server is no restart onto this older one.
        let stale = blockers.iter().any(|b| b.code == "stale_daemon")
            && self
                .daemon
                .as_ref()
                .is_some_and(|d| daemon::older(&d.gruntas_version, &self.version));
        let linger_off = blockers.iter().any(|b| b.code == "linger_off");
        out.push(self.headline(state, stale, &blockers, colour));
        out.push(String::new());
        let mut kv: Vec<(String, String)> = vec![("Machine".into(), self.name.clone())];
        if let Some(d) = &self.daemon {
            kv.push(("Up".into(), super::host::uptime(d.uptime_ms)));
            kv.push((
                "Version".into(),
                if d.gruntas_version == self.version {
                    d.gruntas_version.clone()
                } else {
                    format!("{}, this CLI is {}", d.gruntas_version, self.version)
                },
            ));
            match (d.last_announced_ms, &d.mode) {
                (Some(ms), _) => kv.push((
                    "Announced".into(),
                    format!("{} ago", super::host::uptime(ms)),
                )),
                // The line below says it, unless a blocker says why.
                (None, Some(_)) if !self.reachability_unexplained(&blockers) => {
                    kv.push(("Announced".into(), "not yet".into()))
                }
                _ => {}
            }
        }
        kv.push((
            "Starts".into(),
            match self.starts_at() {
                Some("boot") => "at boot".into(),
                Some(_) => "at login".into(),
                // A systemd unit with linger off starts at login, and stops at logout.
                None if self.installed() && self.linger == Some(false) => {
                    "at login, until you log out".into()
                }
                None if self.installed() => "when its service is loaded".into(),
                None if self
                    .daemon
                    .as_ref()
                    .is_some_and(|d| d.idle_exit_ms.is_none()) =>
                {
                    "by gruntas server start, until it stops".into()
                }
                None => format!(
                    "with gruntas, and stops {} idle minutes after",
                    self.idle_minutes
                ),
            },
        ));
        if let Some((_, line)) = &self.auto_upgrade {
            kv.push(("Upgrades".into(), line.clone()));
        }
        out.extend(Block::kv(kv).human(colour));
        let mut looks: Vec<String> = Vec::new();
        if self.reachability_unexplained(&blockers) {
            let every = gruntas_harness::sync::announce::EVERY.as_secs();
            looks.push(
                match self.daemon.as_ref().and_then(|d| d.last_announced_ms) {
                    None => format!("It has not announced itself yet. It does every {every}s"),
                    Some(_) => format!("Its last announcement lapsed. It announces every {every}s"),
                },
            );
        }
        if self.platform == service::Platform::Launchd && self.installed() {
            looks.push("A Mac that should serve after a restart needs automatic login".into());
        }
        // A newer server than this CLI: no restart onto the older one.
        let newer = blockers.iter().any(|b| b.code == "stale_daemon") && !stale;
        if newer && let Some(d) = &self.daemon {
            looks.push(format!(
                "It runs a newer gruntas ({}) than this CLI ({})",
                d.gruntas_version, self.version
            ));
        }
        if state != "off" {
            looks.extend(
                blockers
                    .iter()
                    .filter(|b| lead.is_none_or(|l| l.code != b.code) && b.code != "stale_daemon")
                    .map(|b| match b.code {
                        "on_battery" => "It takes work again on mains power".to_string(),
                        _ => crate::output::fix::capitalised(&b.message),
                    }),
            );
        }
        if !looks.is_empty() {
            out.push(String::new());
            out.extend(
                looks
                    .iter()
                    .map(|l| format!("{} {l}", Glyph::Warn.paint(colour))),
            );
        }
        let hint = self.hint(state, stale, newer, lead.is_some(), linger_off, &blockers);
        if let Some((label, cmd)) = hint {
            out.push(String::new());
            out.extend(hint_lines(colour, &label, &cmd));
        }
        out
    }
}

impl Inputs {
    /// Read now: the service file, the daemon if one answers (never
    /// started), config.json, the account and this machine's keys, and the
    /// accounts' readiness.
    pub fn here(ctx: &Ctx) -> Result<Inputs, Error> {
        let seen = super::status::reports(ctx)
            .ok()
            .map(|(_, registry, own)| super::status::seen(ctx, &registry, own));
        let accounts_ready = seen.as_ref().map(|s| s.ready);
        let mut inputs = Self::with_accounts(ctx, accounts_ready)?;
        if let Some(s) = seen {
            (inputs.accounts_seen_by, inputs.accounts_note) = (s.by, s.note);
        }
        Ok(inputs)
    }

    /// As `here`, with the accounts' readiness already read (doctor's, so
    /// no vendor CLI is asked twice).
    pub fn with_accounts(ctx: &Ctx, accounts_ready: Option<bool>) -> Result<Inputs, Error> {
        let platform = service::Platform::here();
        let service_file = service::path(platform, ctx.io.env)
            .ok()
            .filter(|p| p.is_file());
        let login = service_file
            .as_ref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .is_some_and(|t| service::for_login(&t));
        let user = super::host::user_name(ctx);
        // Asked only of a unit it is a question for, so status runs
        // `loginctl` nowhere else.
        let linger = (service_file.is_some() && platform == service::Platform::Systemd && !login)
            .then(|| super::host::lingers(&user))
            .flatten();
        let daemon = daemon::status(ctx.io.env, super::VERSION)
            .map_err(|e| super::prompt::engine_error(&e.code, &e.message, e.status))?;
        // A config.json that cannot be read still prints the record (`host
        // status` never read it), as not accepting: the daemon refuses every
        // run then. The other settings take their defaults.
        let config = super::prompt::config_json();
        let config_unreadable = config.is_err();
        let config = config.unwrap_or_else(|_| json!({}));
        let accept_setting = !config_unreadable
            && gruntas_harness::sync::auto::policy(&gruntas_api::home::process_env, Some(&config))
                .is_ok_and(|p| p.accepting);
        let signed_in = super::agent::new_client(ctx).is_ok_and(|c| c.authenticated());
        let machine = Machine::here(ctx, signed_in);
        let name = match &machine {
            Machine::Registered { name, .. } => name.clone(),
            _ => super::machine::name(ctx),
        };
        let idle_minutes = daemon::idle_window(ctx.io.env, Some(&config))
            .ok()
            .flatten()
            .unwrap_or(daemon::DEFAULT_IDLE)
            .as_secs()
            / 60;
        let power = super::power::power_unless_pinned(&ctx.env("GRUNTAS_TEST_POWER"));
        // The daemon's mode decides when its restart is due; a daemon not
        // running starts as the service, when there is one, or on demand.
        let run_mode = gruntas_harness::daemon::upgrade::RunMode::of(
            daemon
                .as_ref()
                .and_then(|d| d.mode.as_deref())
                .or(service_file.as_ref().map(|_| "service")),
        );
        let auto_upgrade = super::upgrade::shown_here(ctx.io.env, run_mode).map(|s| {
            let u = s.read();
            let line = gruntas_harness::sync::upgrades::line(
                &u,
                s.opts.seams.clock.now(),
                &s.opts.seams.clock.zone(),
            );
            (u, line)
        });
        let state = gruntas_api::home::dir(ctx.io.env)
            .ok()
            .and_then(|h| server_state::read(&h));
        Ok(Inputs {
            platform,
            service_file,
            login,
            linger,
            user,
            daemon,
            version: super::running_version(),
            accept_setting,
            config_unreadable,
            signed_in,
            machine,
            accounts_ready,
            accounts_seen_by: "shell",
            accounts_note: None,
            name,
            idle_minutes,
            power,
            auto_upgrade,
            state,
            now_ms: jiff::Timestamp::now().as_millisecond(),
        })
    }
}

/// `gruntas server [status] [--check]`.
pub(super) fn status(ctx: &mut Ctx) -> Result<(), Error> {
    let inputs = Inputs::here(ctx)?;
    let socket = daemon::socket(ctx.io.env)
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    emit(ctx, &inputs, &socket)
}

/// `gruntas host` and `host status`, the old names: the record as
/// `server status` prints it, but with `service` the service file's path
/// (or null), as `host status --json` had it, until 2026-12-11 (announced
/// in CHANGELOG.md under 2026.12.2, Deprecated).
pub(super) fn host_status(ctx: &mut Ctx) -> Result<(), Error> {
    let inputs = Inputs::here(ctx)?;
    let socket = daemon::socket(ctx.io.env)
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let mut record = inputs.record(&socket);
    record["service"] = json!(inputs.service_file);
    emit_record(ctx, &inputs, record)
}

/// Prints the record, and with `--check` answers its state as the exit
/// status: 0 serving, 4 limited, 6 stopped or off (R-SRV-2).
pub(super) fn emit(ctx: &mut Ctx, inputs: &Inputs, socket: &str) -> Result<(), Error> {
    emit_record(ctx, inputs, inputs.record(socket))
}

/// `emit`, of a record already made.
fn emit_record(ctx: &mut Ctx, inputs: &Inputs, record: Value) -> Result<(), Error> {
    let state = record["state"].as_str().unwrap_or_default().to_string();
    let failure = if ctx.f.check {
        checked(&state, &inputs.name)
    } else {
        None
    };
    if ctx.format != Format::Human {
        if let Some(mut err) = failure {
            // The record rides on the failure, so a script reads it either way.
            err.body.insert("details".into(), record);
            return Err(err);
        }
        let summary = format!("the server is {state}");
        return super::sessions::emit_data(ctx, record, summary);
    }
    for line in inputs.lines_in(ctx.colour) {
        let _ = writeln!(ctx.io.stdout, "{line}");
    }
    if let Some(n) = &inputs.accounts_note {
        let _ = writeln!(
            ctx.io.stdout,
            "{}",
            crate::output::paint(ctx.colour, crate::output::DIM, &format!("  {n}"))
        );
    }
    failure.map_or(Ok(()), Err)
}

/// `--check`'s answer to a state: none when serving, else the failure whose
/// code the exit table makes 4 (limited) or 6 (stopped or off).
fn checked(state: &str, name: &str) -> Option<Error> {
    match state {
        "serving" => None,
        "limited" => Some(fail(
            "server_limited",
            format!("'{name}' serves, but not fully: each blocker's fix says what is missing"),
        )),
        _ => Some(crate::output::errors::server_down(name)),
    }
}

/// `gruntas server install [--login]` (R-SRV-3, R-SRV-4): the service
/// written, enabled and started, linger on (not with `--login`), each
/// command said before it runs; run again, only what is missing. A daemon
/// gruntas started that runs a turn keeps running, and starts the service
/// once its turns finish: the record says `takeover_pending` (R-SRV-6). A
/// declined server is no longer declined. It ends with the record, so a
/// refused linger is its `linger_off`, and the exit 0.
pub(super) fn install(ctx: &mut Ctx) -> Result<(), Error> {
    let login = ctx.f.login;
    let (_, handed) = super::host::apply_service(ctx, true, login, true)?;
    decline(false)?;
    // The person turned it on: a stop of theirs no longer holds (D3).
    note(ctx, |s| s.off = None);
    super::server_on::note_loaded(ctx);
    super::cluster::note_workspace(ctx);
    if ctx.format == Format::Human {
        match handed {
            Some(super::host::Handed::Stopped(pid)) => {
                let _ = writeln!(
                    ctx.io.stdout,
                    "stopped the host daemon gruntas had started (pid {pid}); the service runs it from now on"
                );
            }
            Some(super::host::Handed::Pending(pid)) => {
                let _ = writeln!(
                    ctx.io.stdout,
                    "the host daemon gruntas had started (pid {pid}) is running a turn: it carries on, and hands over to the service once its turns finish"
                );
            }
            Some(super::host::Handed::Stale) => {
                let _ = writeln!(
                    ctx.io.stdout,
                    "the host daemon gruntas had started is running a turn, and is of an earlier release that cannot hand over: the service is enabled, and starts at the next boot or login, or with gruntas server install again once the turn ends"
                );
            }
            Some(super::host::Handed::Gone) | None => {}
        }
    }
    status(ctx)
}

/// `gruntas server uninstall` (R-SRV-5): the service stopped and its file
/// removed, linger left alone, and the person's no recorded.
pub(super) fn uninstall(ctx: &mut Ctx) -> Result<(), Error> {
    let (file, _) = super::host::apply_service(ctx, false, false, true)?;
    decline(true)?;
    note(ctx, |s| s.loaded = Some(false));
    let summary = format!(
        "the server is stopped and {} removed; it runs again while gruntas runs here, and gruntas server install sets it to start on its own",
        file.display()
    );
    if ctx.format != Format::Human {
        return super::sessions::emit_data(
            ctx,
            json!({ "installed": false, "service": file, "declined": true }),
            summary,
        );
    }
    let _ = writeln!(ctx.io.stdout, "{summary}");
    Ok(())
}

/// Records that the person declined the server, or clears it:
/// `server.declined` in config.json, absent unless true. config.json is
/// written only when that changes it, so `install` with nothing declined
/// leaves it as it was, or absent. First run's "no" records it too.
pub(super) fn decline(declined: bool) -> Result<(), Error> {
    let path = super::providers::config_path()?;
    crate::config::edit_if(&path, |raw| declined_set(raw, declined)).map_err(|e| {
        fail(
            "config_unwritable",
            format!("could not write {}: {e}", path.display()),
        )
    })?;
    // And in the server's own record (`daemon::state`), which its readers
    // read; a stop is not undone by a decline's clearing.
    if let Ok(home) = gruntas_api::home::dir(&gruntas_api::home::process_env) {
        server_state::note(&home, |s| match (declined, s.off) {
            (true, _) => s.off = Some(Off::Declined),
            (false, Some(Off::Declined)) => s.off = None,
            _ => {}
        });
    }
    Ok(())
}

/// Whether the person declined the server: `doctor` then does not ask for
/// it, and first run does not ask again. A config.json that cannot be read
/// declined nothing.
pub(super) fn declined() -> bool {
    super::prompt::config_json().is_ok_and(|c| c["server"]["declined"] == true)
}

/// Sets or clears `server.declined`; whether that changed anything.
fn declined_set(raw: &mut serde_json::Map<String, Value>, declined: bool) -> bool {
    let was = raw.get("server").and_then(|s| s.get("declined")).cloned();
    if was == declined.then_some(Value::Bool(true)) {
        return false;
    }
    let mut server = match raw.remove("server") {
        Some(Value::Object(m)) => m,
        _ => serde_json::Map::new(),
    };
    if declined {
        server.insert("declined".into(), Value::Bool(true));
    } else {
        server.remove("declined");
    }
    if !server.is_empty() {
        raw.insert("server".into(), Value::Object(server));
    }
    true
}

/// `server.json` changed by the CLI (`daemon::state`): unwritten is said
/// in the daemon's way, never a failure of the command.
fn note(ctx: &Ctx, f: impl FnOnce(&mut ServerState)) {
    if let Ok(home) = gruntas_api::home::dir(ctx.io.env) {
        server_state::note(&home, f);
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
    let said = start_quiet(ctx, false)?;
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{said}");
    }
    status(ctx)
}

/// `start`, saying nothing: what it did, in a sentence.
fn start_quiet(ctx: &mut Ctx, quiet: bool) -> Result<String, Error> {
    // The person turned it on: their stop no longer holds (D3).
    note(ctx, |s| s.off = s.off.filter(|o| *o != Off::Stopped));
    let platform = service::Platform::here();
    let installed = service::path(platform, ctx.io.env).is_ok_and(|p| p.is_file());
    let said = match daemon::status(ctx.io.env, super::VERSION).map_err(engine)? {
        // Started already, or the service's: there is no idle exit to drop.
        // One on demand with no idle window (`GRUNTAS_HOST_IDLE` 0) is still
        // told to stay, so its mode reads `started`, or handed over.
        Some(d) if d.idle_exit_ms.is_none() && d.mode.as_deref() != Some("on_demand") => {
            format!("The server already runs (pid {}), with no idle exit", d.pid)
        }
        // On demand, of this release or an older one: the service takes over.
        Some(d) if installed => {
            const LEFT: &str = "it was left running on demand, not handed to the service. Once it is idle, run gruntas server start";
            if let Some(err) = in_use(&d, LEFT) {
                return Err(err);
            }
            match daemon::stop(ctx.io.env, super::VERSION, false).map_err(engine) {
                Err(e) if refused(&e) => return Err(in_use_now(ctx, e, LEFT)?),
                r => r?,
            };
            start_service(ctx, platform, quiet)?;
            format!(
                "Stopped the daemon started on demand (pid {}) and started the server's service: it runs until gruntas server stop",
                d.pid
            )
        }
        None if installed => {
            start_service(ctx, platform, quiet)?;
            "Started the server's service: it runs until gruntas server stop".into()
        }
        running => {
            let spawn = super::host::spawner(ctx)?;
            let d = daemon::stay(ctx.io.env, super::VERSION, &spawn).map_err(engine)?;
            let how = if running.is_some() {
                "Kept the server running"
            } else {
                "Started the server"
            };
            format!(
                "{how} (pid {}) with no idle exit: it runs until gruntas server stop or a restart",
                d.pid
            )
        }
    };
    Ok(said)
}

/// `gruntas server restart` (CLI language D11): waits for running turns to
/// end, saying which, as `server stop` would not stop under them; then
/// stops the server and starts it again, on this gruntas. One line.
pub(super) fn restart(ctx: &mut Ctx) -> Result<(), Error> {
    let env = ctx.io.env;
    let running = || -> Result<Vec<String>, Error> {
        Ok(daemon::status(env, super::VERSION)
            .map_err(engine)?
            .map(|d| {
                d.sessions
                    .iter()
                    .filter(|s| s.running)
                    .map(|s| s.session_id.clone())
                    .collect()
            })
            .unwrap_or_default())
    };
    // From inside a turn the server runs, the wait would be for itself.
    let mine: Vec<String> = ["GRUNTAS_SESSION", "CLAUDE_CODE_SESSION_ID"]
        .iter()
        .map(|k| ctx.env(k))
        .filter(|v| !v.is_empty())
        .collect();
    let server_pid = daemon::status(env, super::VERSION)
        .ok()
        .flatten()
        .map(|d| d.pid);
    let under_it = server_pid.is_some_and(|pid| ancestors().contains(&pid));
    if under_it || running()?.iter().any(|s| mine.contains(s)) {
        return Err(crate::output::problem::Problem::new(
            "restart_from_a_turn",
            "Can't restart the server from inside a turn it runs",
        )
        .why("The restart would wait for this turn to end")
        .fix("Run it from a terminal", "gruntas server restart")
        .into());
    }
    // Wait, then stop; a turn that started in between: wait again. A
    // forced stop lets other clients go, never a running turn.
    let mut tries = 0;
    loop {
        let mut said = |line: String| {
            let _ = writeln!(ctx.io.stderr, "{line}");
        };
        wait_for_turns(
            || running().unwrap_or_default(),
            &mut said,
            std::time::Duration::from_secs(2),
        );
        match super::host::stop_quiet(ctx, true) {
            Err(e) if refused(&e) && tries < 5 => tries += 1,
            r => {
                r?;
                break;
            }
        }
    }
    start_quiet(ctx, true)?;
    // The version it came back on: the service starts the binary it names.
    let now = daemon::status(env, super::VERSION)
        .map_err(engine)?
        .map(|d| d.gruntas_version);
    let on = now.clone().unwrap_or_else(|| super::VERSION.to_string());
    if ctx.format != Format::Human {
        return super::sessions::emit_data(
            ctx,
            json!({ "restarted": true, "version": on }),
            format!("restarted the server on {on}"),
        );
    }
    let _ = writeln!(
        ctx.io.stdout,
        "{} Restarted the server on {on}",
        crate::output::ui::Glyph::Ok.paint(ctx.colour)
    );
    if now.is_some_and(|v| v != super::VERSION) {
        let _ = writeln!(
            ctx.io.stdout,
            "{} Its service runs another gruntas than this one: gruntas server install points it here",
            crate::output::ui::Glyph::Warn.paint(ctx.colour)
        );
    }
    Ok(())
}

/// This process's parents, up to init: whether it runs under the server
/// (a turn the server runs), read with `ps`.
fn ancestors() -> Vec<u32> {
    let mut out = Vec::new();
    let mut pid = std::process::id();
    for _ in 0..64 {
        let Ok(o) = std::process::Command::new("ps")
            .args(["-o", "ppid=", "-p", &pid.to_string()])
            .output()
        else {
            break;
        };
        match String::from_utf8_lossy(&o.stdout).trim().parse::<u32>() {
            Ok(parent) if parent > 1 && !out.contains(&parent) => {
                out.push(parent);
                pid = parent;
            }
            _ => break,
        }
    }
    out
}

/// Until `running` names no session: the sessions it waits for, said once
/// when they change, then a look every `every`.
fn wait_for_turns(
    mut running: impl FnMut() -> Vec<String>,
    said: &mut dyn FnMut(String),
    every: std::time::Duration,
) {
    let mut last: Vec<String> = Vec::new();
    loop {
        let now = running();
        if now.is_empty() {
            return;
        }
        if now != last {
            let n = now.len();
            said(format!(
                "Waiting for {} to end: {}",
                if n == 1 {
                    "1 running turn".to_string()
                } else {
                    format!("{n} running turns")
                },
                now.join(", ")
            ));
            last = now;
        }
        std::thread::sleep(every);
    }
}

/// The installed service started through its manager, then waited for:
/// its daemon answers within five seconds, or the start failed. One the
/// manager has not loaded is registered again (R-ONB2-2), since a start
/// by name cannot start it.
fn start_service(ctx: &mut Ctx, platform: service::Platform, quiet: bool) -> Result<(), Error> {
    if !super::server_on::loaded(ctx) {
        if ctx.format == Format::Human && !quiet {
            let _ = writeln!(
                ctx.io.stdout,
                "The service was not loaded: registering it again"
            );
        }
        let registered = super::server_on::register(ctx);
        super::server_on::note_loaded(ctx);
        registered.map_err(|e| {
            fail(
                "service_failed",
                format!("{}: gruntas server install repairs the service", e.fix()),
            )
        })?;
    } else {
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        let env = ctx.io.env;
        let run = |c: &[String]| service::output(c, env);
        let mut c = service::start(platform, uid);
        if ctx.format == Format::Human && !quiet {
            let _ = writeln!(ctx.io.stdout, "$ {}", c.join(" "));
        }
        let mut ran = run(&c);
        // `gruntas server stop` boots launchd's agent out (`service::stop`):
        // one no longer loaded (`kickstart` exits 113, "Could not find
        // service") is loaded again, which starts it.
        if platform == service::Platform::Launchd
            && ran.as_ref().is_ok_and(|o| o.status.code() == Some(113))
            && let Ok(file) = service::path(platform, ctx.io.env)
        {
            c = service::handover_start(platform, &file, uid);
            if ctx.format == Format::Human && !quiet {
                let _ = writeln!(ctx.io.stdout, "$ {}", c.join(" "));
            }
            ran = run(&c);
        }
        match ran {
            Ok(o) if o.status.success() => {}
            Ok(o) => {
                return Err(fail(
                    "service_failed",
                    format!(
                        "{} failed: {}, gruntas server install repairs the service",
                        c.join(" "),
                        String::from_utf8_lossy(&o.stderr).trim()
                    ),
                ));
            }
            Err(e) => {
                return Err(fail(
                    "service_failed",
                    format!("{} could not run: {e}", c.join(" ")),
                ));
            }
        }
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while daemon::status(ctx.io.env, super::VERSION)
        .map_err(engine)?
        .is_none()
    {
        if std::time::Instant::now() >= deadline {
            let log = super::host::log_path(ctx)
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            return Err(fail(
                "service_failed",
                format!(
                    "the service started, but its daemon did not answer within 5 s: its log says why: gruntas server logs ({log})"
                ),
            ));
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
    let stopped = match super::host::stop(ctx) {
        // A turn or a client that came since: the daemon refused it, and its
        // own message suggests `--force`, which `--if-idle` is not.
        Err(e) if ctx.f.if_idle && refused(&e) => Err(in_use_now(ctx, e, NOT_STOPPED)?),
        r => r,
    };
    // The person's own off: no other command restarts it (D3). A decline
    // already said more.
    if stopped.is_ok() {
        note(ctx, |s| s.off = s.off.or(Some(Off::Stopped)));
    }
    stopped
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
    let turns: Vec<&str> = d
        .sessions
        .iter()
        .filter(|s| s.running)
        .map(|s| s.session_id.as_str())
        .collect();
    // The status was asked on a connection of its own.
    let others = d.clients.saturating_sub(1);
    let mut what = Vec::new();
    if !turns.is_empty() {
        what.push(format!(
            "a turn runs in {} {}",
            if turns.len() == 1 {
                "session"
            } else {
                "sessions"
            },
            turns.join(", ")
        ));
    }
    if others > 0 {
        what.push(format!(
            "{others} other {} connected (an open gruntas, say)",
            if others == 1 {
                "client is"
            } else {
                "clients are"
            }
        ));
    }
    if what.is_empty() {
        return None;
    }
    let mut err = fail(
        "server_in_use",
        format!("the server is in use, so {so}: {}", what.join("; ")),
    );
    err.body.insert(
        "details".into(),
        json!({ "sessions": turns, "clients": others }),
    );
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
        return Err(fail(
            "bad_flag",
            "--follow prints the log as it is written, which is no JSON: drop --json, or --follow",
        ));
    }
    let path = super::host::log_path(ctx)?;
    let n = if ctx.f.given.contains("lines") {
        ctx.f.lines as usize
    } else {
        LOG_LINES
    };
    let unreadable = |e: std::io::Error| {
        fail(
            "read_failed",
            format!("{} cannot be read: {e}", path.display()),
        )
    };
    let mut file = loop {
        match std::fs::File::open(&path) {
            Ok(f) => break f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && ctx.f.follow => {
                std::thread::sleep(FOLLOW_EVERY)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(fail(
                    "no_log",
                    format!(
                        "{} is not there yet: the server writes it once it runs (gruntas server start)",
                        path.display()
                    ),
                ));
            }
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

    /// R-CLI-10: a restart waits for a running turn, says which, then goes on.
    #[test]
    fn r_cli_10_restart_waits_for_running_turns_saying_which() {
        let mut reads = vec![
            vec![],
            vec!["s1".to_string()],
            vec!["s1".to_string()],
            vec!["s1".to_string(), "s2".to_string()],
        ];
        let mut said = Vec::new();
        wait_for_turns(
            || reads.pop().unwrap_or_default(),
            &mut |l| said.push(l),
            std::time::Duration::ZERO,
        );
        assert_eq!(
            said,
            [
                "Waiting for 2 running turns to end: s1, s2",
                "Waiting for 1 running turn to end: s1"
            ]
        );
        let mut none = Vec::new();
        wait_for_turns(Vec::new, &mut |l| none.push(l), std::time::Duration::ZERO);
        assert!(none.is_empty(), "nothing running: no wait, nothing said");
    }
    use gruntas_harness::protocol::HostSession;

    #[test]
    fn r_srv_7_logs_start_at_the_last_n_lines() {
        let at = |text: &str, n| {
            let start = tail_start(&mut std::io::Cursor::new(text.as_bytes()), n).unwrap() as usize;
            text[start..].to_string()
        };
        assert_eq!(at("a\nb\nc\n", 2), "b\nc\n");
        assert_eq!(
            at("a\nb\nc", 2),
            "b\nc",
            "a last line with no newline is a line"
        );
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
        assert!(
            in_use(&idle, "it was not stopped").is_none(),
            "the one asking is no other client"
        );
        let mut busy = daemon("2026.12.2", None);
        busy.clients = 3;
        busy.sessions = vec![
            HostSession {
                session_id: "s-1".into(),
                running: true,
                clients: 1,
                answering: 0,
            },
            HostSession {
                session_id: "s-2".into(),
                running: false,
                clients: 0,
                answering: 0,
            },
        ];
        let err = in_use(&busy, "it was not stopped").unwrap();
        assert_eq!(super::super::exit::code_for(&err), 4);
        assert_eq!(
            err.fix(),
            "the server is in use, so it was not stopped: a turn runs in session s-1; 2 other clients are connected (an open gruntas, say)"
        );
        assert_eq!(
            err.body["details"],
            json!({ "sessions": ["s-1"], "clients": 2 })
        );
    }

    #[test]
    fn r_srv_2_check_exits_0_serving_4_limited_6_stopped_or_off() {
        let code = |state| checked(state, "desk").map_or(0, |e| super::super::exit::code_for(&e));
        assert_eq!(
            ["serving", "limited", "stopped", "off"].map(code),
            [0, 4, 6, 6]
        );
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
            takeover_pending: false,
            sessions: Vec::new(),
        }
    }

    /// A machine that serves: installed on Linux, running this version,
    /// announced 4 s ago, signed in, registered, an account ready, accepting.
    fn serving() -> Inputs {
        Inputs {
            platform: service::Platform::Systemd,
            service_file: Some("/home/ada/.config/systemd/user/gruntas-host.service".into()),
            login: false,
            linger: Some(true),
            user: "ada".into(),
            daemon: Some(daemon("2026.12.2", Some(4_000))),
            version: "2026.12.2".into(),
            accept_setting: true,
            config_unreadable: false,
            signed_in: true,
            machine: Machine::Registered {
                name: "desk".into(),
                machines: 2,
                kit: true,
            },
            accounts_ready: Some(true),
            accounts_seen_by: "server",
            accounts_note: None,
            name: "desk".into(),
            idle_minutes: 10,
            power: Power::Ac,
            auto_upgrade: None,
            state: None,
            now_ms: 1_000_000_000,
        }
    }

    fn codes(i: &Inputs) -> Vec<&'static str> {
        i.blockers().iter().map(|b| b.code).collect()
    }

    #[test]
    fn r_srv_1_a_serving_machine_has_no_blocker_and_says_so() {
        let i = serving();
        assert_eq!(
            (
                i.state(&i.blockers()),
                i.reachable(),
                i.accepting(),
                i.starts_at_boot()
            ),
            ("serving", true, true, true)
        );
        assert_eq!(
            i.lines(),
            [
                "✓ Server on · taking work from your other machines",
                "",
                "  Machine     desk",
                "  Up          3d02h",
                "  Version     2026.12.2",
                "  Announced   4s ago",
                "  Starts      at boot"
            ]
        );
        let r = i.record("/run/gruntas/host.sock");
        assert_eq!(
            (
                r["state"].as_str(),
                r["daemon"]["mode"].as_str(),
                r["daemon"]["lastAnnouncedMs"].as_u64()
            ),
            (Some("serving"), Some("service"), Some(4_000))
        );
        assert_eq!(r["blockers"], json!([]));
        assert_eq!(r["service"]["unit"], "gruntas-host.service");
        for k in [
            "pid",
            "version",
            "stale",
            "uptimeMs",
            "lastAnnouncedMs",
            "idleWindow",
            "mode",
            "sessions",
        ] {
            assert!(r["daemon"].get(k).is_some(), "daemon.{k}: {r}");
        }
    }

    /// R-SRV-13: every field `gruntas host status --json` had, where it had
    /// it; the service file's path is `service.file`.
    #[test]
    fn r_srv_13_the_record_carries_what_host_status_printed() {
        let r = serving().record("/run/gruntas/host.sock");
        for k in [
            "running",
            "socket",
            "pid",
            "version",
            "stale",
            "uptimeMs",
            "clients",
            "idleExitMs",
            "websocket",
            "queuedBytes",
            "caughtUp",
            "sessions",
            "service",
        ] {
            assert!(r.get(k).is_some(), "{k}: {r}");
        }
        assert_eq!(
            (r["pid"].as_u64(), r["clients"].as_u64()),
            (Some(42), Some(0))
        );
        let stopped = Inputs {
            daemon: None,
            ..serving()
        }
        .record("/run/gruntas/host.sock");
        assert_eq!(
            (stopped["running"].as_bool(), stopped["socket"].as_str()),
            (Some(false), Some("/run/gruntas/host.sock"))
        );
        assert_eq!(
            stopped["service"]["file"],
            "/home/ada/.config/systemd/user/gruntas-host.service"
        );
    }

    #[test]
    fn r_srv_2_off_is_neither_installed_nor_running_and_names_install() {
        let i = Inputs {
            service_file: None,
            daemon: None,
            ..serving()
        };
        assert_eq!(i.state(&i.blockers()), "off");
        assert_eq!(codes(&i), ["not_installed"]);
        assert_eq!(
            i.lines(),
            [
                "✗ Server off",
                "",
                "  Machine   desk",
                "  Starts    with gruntas, and stops 10 idle minutes after",
                "",
                "→ Turn it on:",
                "    gruntas server install"
            ]
        );
        assert_eq!(i.record("")["daemon"], Value::Null);
    }

    /// R-CLI-11: serving, a version behind, stopped and not announced, as
    /// goldens the lint holds (tests/cli_screens.rs).
    #[test]
    fn r_cli_11_server_status_screens_as_goldens() {
        let golden = |name: &str, i: &Inputs| {
            let file = std::path::PathBuf::from(format!(
                "{}/tests/fixtures/screens/{name}.txt",
                env!("CARGO_MANIFEST_DIR")
            ));
            let text = format!("$ gruntas server status\n{}\n", i.lines().join("\n"));
            if std::env::var_os("GRUNTAS_BLESS").is_some() {
                std::fs::write(&file, &text).unwrap();
            }
            assert_eq!(
                text,
                std::fs::read_to_string(&file).unwrap_or_default(),
                "{name} changed (GRUNTAS_BLESS=1 rewrites it)"
            );
        };
        golden("server-serving", &serving());
        let file = std::path::PathBuf::from(format!(
            "{}/tests/fixtures/screens/server-serving.colour.txt",
            env!("CARGO_MANIFEST_DIR")
        ));
        let text = format!(
            "$ gruntas server status\n{}\n",
            serving().lines_in(true).join("\n")
        );
        if std::env::var_os("GRUNTAS_BLESS").is_some() {
            std::fs::write(&file, &text).unwrap();
        }
        assert_eq!(
            text,
            std::fs::read_to_string(&file).unwrap_or_default(),
            "server-serving.colour changed (GRUNTAS_BLESS=1 rewrites it)"
        );
        let file = std::path::PathBuf::from(format!(
            "{}/tests/fixtures/screens/server-stale.colour.txt",
            env!("CARGO_MANIFEST_DIR")
        ));
        let text = format!(
            "$ gruntas server status\n{}\n",
            Inputs {
                version: "2026.12.26".into(),
                ..serving()
            }
            .lines_in(true)
            .join("\n")
        );
        if std::env::var_os("GRUNTAS_BLESS").is_some() {
            std::fs::write(&file, &text).unwrap();
        }
        assert_eq!(
            text,
            std::fs::read_to_string(&file).unwrap_or_default(),
            "server-stale.colour changed (GRUNTAS_BLESS=1 rewrites it)"
        );
        let stale = Inputs {
            version: "2026.12.26".into(),
            ..serving()
        };
        golden("server-stale", &stale);
        assert!(
            stale
                .lines()
                .contains(&"    gruntas server restart".to_string()),
            "{:?}",
            stale.lines()
        );
        golden(
            "server-stopped",
            &Inputs {
                daemon: None,
                ..serving()
            },
        );
        golden(
            "server-not-announced",
            &Inputs {
                daemon: Some(daemon("2026.12.2", None)),
                ..serving()
            },
        );
    }

    #[test]
    fn r_srv_2_stopped_is_installed_and_not_running() {
        let i = Inputs {
            daemon: None,
            ..serving()
        };
        assert_eq!(
            (i.state(&i.blockers()), codes(&i)),
            ("stopped", vec!["not_running"])
        );
        assert_eq!(i.blockers()[0].fix.as_deref(), Some("gruntas server start"));
    }

    #[test]
    fn r_srv_2_an_on_demand_daemon_not_installed_is_limited() {
        let i = Inputs {
            service_file: None,
            ..serving()
        };
        assert_eq!(
            (i.state(&i.blockers()), codes(&i)),
            ("limited", vec!["not_installed"])
        );
        assert!(!i.starts_at_boot());
        assert_eq!(i.lines()[0], "! Server on", "{:?}", i.lines());
    }

    #[test]
    fn r_srv_1_each_blocker_comes_from_its_input() {
        let stale = Inputs {
            daemon: Some(daemon("2026.11.1", Some(4_000))),
            ..serving()
        };
        assert_eq!(codes(&stale), ["stale_daemon"]);
        assert_eq!(stale.state(&stale.blockers()), "limited");
        let unannounced = || daemon("2026.12.2", None);
        let out = Inputs {
            signed_in: false,
            daemon: Some(unannounced()),
            ..serving()
        };
        assert_eq!(codes(&out), ["not_signed_in"]);
        let unregistered = Inputs {
            machine: Machine::NotRegistered,
            daemon: Some(unannounced()),
            ..serving()
        };
        assert_eq!(codes(&unregistered), ["not_registered"]);
        let token = Inputs {
            machine: Machine::NotApplicable(
                "This machine uses the key in GRUNTAS_TOKEN, which does not register it for sync",
            ),
            daemon: Some(unannounced()),
            ..serving()
        };
        assert_eq!(
            (codes(&token), token.blockers()[0].fix.clone()),
            (vec!["not_registered"], None)
        );
        // Announced, it is signed in and registered, whatever the files say.
        let announced = Inputs {
            machine: Machine::NotRegistered,
            signed_in: false,
            ..serving()
        };
        assert_eq!(codes(&announced), Vec::<&str>::new());
        let none_ready = Inputs {
            accounts_ready: Some(false),
            ..serving()
        };
        assert_eq!(
            (codes(&none_ready), none_ready.accepting()),
            (vec!["no_account_ready"], false)
        );
        assert_eq!(none_ready.record("")["accepting"], false);
        assert_eq!(none_ready.lines()[0], "! Server on, not taking work");
        let unread = Inputs {
            accounts_ready: None,
            ..serving()
        };
        assert_eq!(codes(&unread), Vec::<&str>::new());
        let declined = Inputs {
            accept_setting: false,
            ..serving()
        };
        assert_eq!(
            (codes(&declined), declined.accepting()),
            (vec!["accept_off"], false)
        );
        assert_eq!(
            declined.blockers()[0].fix.as_deref(),
            Some("gruntas server accept on")
        );
        assert_eq!(declined.lines()[0], "! Server on, not taking work");
    }

    /// R-SRV-6: installed while a turn runs in a daemon gruntas started,
    /// the record says `takeover_pending`, blocking boot, with no fix.
    #[test]
    fn r_srv_6_a_pending_handover_blocks_boot_with_no_fix() {
        let pending = Inputs {
            daemon: Some(HostStatus {
                mode: Some("on_demand".into()),
                takeover_pending: true,
                ..daemon("2026.12.2", Some(4_000))
            }),
            ..serving()
        };
        let b = pending.blockers();
        assert_eq!(codes(&pending), ["takeover_pending"]);
        assert_eq!(
            (b[0].blocks, b[0].fix.as_deref(), pending.state(&b)),
            ("boot", None, "limited")
        );
        assert_eq!(
            pending.record("")["blockers"][0],
            json!({ "code": "takeover_pending", "blocks": "boot", "message": "The server takes over when the running turns finish" })
        );
        assert!(
            pending
                .lines()
                .contains(&"! The server takes over when the running turns finish".to_string()),
            "{:?}",
            pending.lines()
        );
    }

    #[test]
    fn r_srv_1_an_announcement_past_its_ttl_is_not_reachable() {
        let lapsed = Inputs {
            daemon: Some(daemon("2026.12.2", Some(FRESH_MS))),
            ..serving()
        };
        assert_eq!(
            (lapsed.reachable(), lapsed.state(&lapsed.blockers())),
            (false, "limited")
        );
        let never = Inputs {
            daemon: Some(HostStatus {
                uptime_ms: 5_000,
                ..daemon("2026.12.2", None)
            }),
            ..serving()
        };
        assert_eq!((never.reachable(), never.accepting()), (false, false));
        // Said once: the line after says it, so the daemon's line doesn't.
        assert!(
            never
                .lines()
                .iter()
                .any(|l| l.trim_start().starts_with("Up ") && l.ends_with(" 5s")),
            "{:?}",
            never.lines()
        );
    }

    /// A config.json that cannot be read: not accepting, as the daemon
    /// refuses every run then, and no command to fix it.
    #[test]
    fn r_srv_1_an_unreadable_config_takes_no_work() {
        let broken = Inputs {
            accept_setting: false,
            config_unreadable: true,
            ..serving()
        };
        let blocker = broken
            .blockers()
            .into_iter()
            .find(|b| b.code == "accept_off")
            .unwrap();
        assert_eq!(
            (blocker.blocks, blocker.fix.as_deref()),
            ("accepting", None)
        );
        assert!(
            blocker.message.contains("config.json"),
            "{}",
            blocker.message
        );
        assert_eq!(
            (broken.accepting(), broken.state(&broken.blockers())),
            (false, "limited")
        );
    }

    /// Running, signed in and registered, but not announced yet, within
    /// the grace after its start: limited with no blocker, and the human
    /// output says why in one line.
    #[test]
    fn r_srv_1_a_daemon_not_announced_yet_says_so_with_no_blocker() {
        let young = |announced| HostStatus {
            uptime_ms: 5_000,
            ..daemon("2026.12.2", announced)
        };
        let never = Inputs {
            daemon: Some(young(None)),
            ..serving()
        };
        assert_eq!(
            (never.state(&never.blockers()), codes(&never)),
            ("limited", vec![])
        );
        assert_eq!(never.record("")["blockers"], json!([]));
        assert!(
            never
                .lines()
                .contains(&"! It has not announced itself yet. It does every 10s".to_string()),
            "{:?}",
            never.lines()
        );
        let lapsed = Inputs {
            daemon: Some(young(Some(FRESH_MS + 5_000))),
            ..serving()
        };
        assert_eq!(
            (lapsed.state(&lapsed.blockers()), codes(&lapsed)),
            ("limited", vec![])
        );
        assert!(
            lapsed
                .lines()
                .contains(&"! Its last announcement lapsed. It announces every 10s".to_string()),
            "{:?}",
            lapsed.lines()
        );
        // A blocker in the way of being reachable says it instead.
        let out = Inputs {
            signed_in: false,
            ..never
        };
        assert!(
            !out.lines().iter().any(|l| l.contains("it does every")),
            "{:?}",
            out.lines()
        );
        assert!(
            out.lines()
                .iter()
                .any(|l| l.trim_start().starts_with("Announced") && l.ends_with("not yet")),
            "{:?}",
            out.lines()
        );
    }

    /// R-ONB2-4, D15: past the grace, or refused, a running machine its
    /// other machines don't see has the `not_announced` blocker, with the
    /// last error `server.json` holds and the one fix.
    #[test]
    fn r_onb2_4_not_announced_is_a_blocker_with_its_last_error_and_fix() {
        let never = Inputs {
            daemon: Some(daemon("2026.12.2", None)),
            ..serving()
        };
        let b = never.blockers();
        assert_eq!(
            (codes(&never), never.state(&b)),
            (vec!["not_announced"], "limited")
        );
        assert_eq!(
            never.record("")["blockers"][0],
            json!({ "code": "not_announced", "blocks": "reachable", "message": "Not visible to your other machines yet: it has not announced itself since it started", "fix": "gruntas doctor --fix" })
        );
        assert_eq!(
            never.lines()[..4],
            [
                "Not visible to your other machines yet",
                "Why: it has not announced itself since it started",
                "Run this to fix it:",
                "  gruntas doctor --fix"
            ]
        );
        assert!(
            !never
                .lines()
                .iter()
                .any(|l| l.starts_with("  ✗ Not visible")),
            "said once: {:?}",
            never.lines()
        );
        let lapsed = Inputs {
            daemon: Some(daemon("2026.12.2", Some(FRESH_MS + 5_000))),
            ..serving()
        };
        assert_eq!(
            lapsed.blockers()[0].message,
            "Not visible to your other machines yet: its last announcement lapsed"
        );
        // Refused: with the refusal.
        let mut state = ServerState::default();
        state.started(42, "2026.12.2", true, serving().now_ms - 40_000);
        state.refused(
            "unauthorized",
            "the registry refused this machine's key",
            serving().now_ms - 1_000,
        );
        let refused = Inputs {
            daemon: Some(HostStatus {
                uptime_ms: 40_000,
                ..daemon("2026.12.2", None)
            }),
            state: Some(state.clone()),
            ..serving()
        };
        let r = refused.record("");
        assert_eq!(
            r["blockers"][0]["message"],
            "Not visible to your other machines yet: the registry refused this machine's key"
        );
        assert_eq!(
            r["blockers"][0]["lastError"],
            json!({ "code": "unauthorized", "message": "the registry refused this machine's key", "atMs": serving().now_ms - 1_000 })
        );
        assert_eq!(r["blockers"][0]["fix"], "gruntas doctor --fix");
        // Another daemon's record says nothing of this one's.
        let other = Inputs {
            daemon: Some(HostStatus {
                pid: 7,
                uptime_ms: 5_000,
                ..daemon("2026.12.2", None)
            }),
            state: Some(state.clone()),
            ..serving()
        };
        assert_eq!(codes(&other), Vec::<&str>::new());
        // Automatic sync off is the person's choice: no blocker.
        state.refused(
            server_state::SYNC_OFF,
            "automatic sync is off here",
            serving().now_ms,
        );
        let off = Inputs {
            daemon: Some(daemon("2026.12.2", None)),
            state: Some(state),
            ..serving()
        };
        assert_eq!(codes(&off), Vec::<&str>::new());
        // Seen, or held back by what says so already: no such blocker.
        assert_eq!(codes(&serving()), Vec::<&str>::new());
        let out = Inputs {
            signed_in: false,
            daemon: Some(daemon("2026.12.2", None)),
            ..serving()
        };
        assert_eq!(codes(&out), ["not_signed_in"]);
        let stale = Inputs {
            daemon: Some(daemon("2026.11.1", None)),
            ..serving()
        };
        assert_eq!(codes(&stale), ["stale_daemon"]);
        // Not running: `not_running` says it.
        assert_eq!(
            codes(&Inputs {
                daemon: None,
                ..serving()
            }),
            ["not_running"]
        );
    }

    /// R-ONB2-4, D15: on a joined machine its other machines don't see,
    /// `server status` leads with D15's line, then why, then the one fix
    /// alone on its line, and passes D18's lint.
    #[test]
    fn r_onb2_4_server_status_leads_with_d15s_line() {
        let never = Inputs {
            daemon: Some(daemon("2026.12.2", None)),
            ..serving()
        };
        let lines = never.lines();
        assert_eq!(lines[0], super::super::health::NOT_VISIBLE, "{lines:?}");
        assert!(
            lines.iter().any(|l| l.contains(server_state::NOT_YET)),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.trim() == "gruntas doctor --fix"),
            "{lines:?}"
        );
        assert_eq!(crate::output::screen::lint(&lines.join("\n")), []);
    }

    /// R-ONB2-8, D16: a daemon of another version is fixed by a restart,
    /// never by `gruntas server stop`.
    #[test]
    fn r_onb2_8_the_stale_daemon_fix_is_a_restart() {
        let stale = Inputs {
            daemon: Some(daemon("2026.11.1", Some(4_000))),
            ..serving()
        };
        let fix = stale
            .blockers()
            .into_iter()
            .find(|b| b.code == "stale_daemon")
            .and_then(|b| b.fix)
            .unwrap();
        assert!(!fix.contains("server stop"), "{fix}");
        assert!(
            fix.contains("restart") || fix == "gruntas doctor --fix",
            "{fix}"
        );
    }

    /// D15: a loaded launchd agent starts at login, never at boot; the
    /// record says so in `startsAt`, with `loaded` and the person's `off`.
    #[test]
    fn r_onb2_4_a_loaded_launchd_agent_starts_at_login() {
        let mac = Inputs {
            platform: service::Platform::Launchd,
            linger: None,
            ..serving()
        };
        let r = mac.record("");
        assert_eq!(
            (
                r["startsAt"].as_str(),
                r["loaded"].as_bool(),
                r["startsAtBoot"].as_bool()
            ),
            (Some("login"), Some(true), Some(false))
        );
        assert!(
            mac.lines()
                .iter()
                .any(|l| l.trim_start().starts_with("Starts") && l.ends_with("at login")),
            "{:?}",
            mac.lines()
        );
        // Loaded is the service manager's word: a daemon it did not start,
        // with no record saying it is loaded, starts at nothing known.
        let on_demand = Inputs {
            daemon: Some(HostStatus {
                mode: Some("on_demand".into()),
                ..daemon("2026.12.2", Some(4_000))
            }),
            ..mac.clone()
        };
        assert_eq!(on_demand.record("")["startsAt"], Value::Null);
        let recorded = Inputs {
            daemon: None,
            state: Some(ServerState {
                loaded: Some(true),
                off: Some(Off::Stopped),
                ..Default::default()
            }),
            ..mac
        };
        let r = recorded.record("");
        assert_eq!(
            (r["startsAt"].as_str(), r["off"].as_str()),
            (Some("login"), Some("stopped"))
        );
        // systemd: at boot when it lingers, at login with `--login`.
        assert_eq!(serving().record("")["startsAt"], "boot");
        let login = Inputs {
            login: true,
            ..serving()
        };
        assert_eq!(login.record("")["startsAt"], "login");
        assert!(
            login
                .lines()
                .iter()
                .any(|l| l.trim_start().starts_with("Starts") && l.ends_with("at login")),
            "{:?}",
            login.lines()
        );
    }

    #[test]
    fn r_srv_1_a_launchd_agent_starts_at_login_and_says_how_to_serve_after_a_restart() {
        let mac = Inputs {
            platform: service::Platform::Launchd,
            ..serving()
        };
        assert_eq!(
            (mac.state(&mac.blockers()), mac.starts_at_boot()),
            ("serving", false)
        );
        assert!(
            mac.lines()[0].starts_with("✓ Server on")
                && mac.lines().iter().any(|l| l.ends_with("at login")),
            "{:?}",
            mac.lines()
        );
        assert!(
            mac.lines()
                .iter()
                .any(|l| l.contains("needs automatic login"))
        );
        assert_eq!(mac.record("")["service"]["unit"], "com.gruntas.host");
    }

    /// R-SRV-4: linger refused leaves the service running with a
    /// `linger_off` blocker and its one fix; linger on, or `--login`, none.
    #[test]
    fn r_srv_4_linger_off_blocks_boot_with_its_fix() {
        let off = Inputs {
            linger: Some(false),
            name: "box".into(),
            ..serving()
        };
        let b = off.blockers();
        assert_eq!(codes(&off), ["linger_off"]);
        assert_eq!(
            (b[0].blocks, b[0].fix.as_deref()),
            ("boot", Some("sudo loginctl enable-linger ada"))
        );
        assert_eq!(
            (off.state(&b), off.starts_at_boot(), off.reachable()),
            ("limited", false, true)
        );
        let lines = off.lines();
        assert_eq!(lines[0], "! Server on, until you log out");
        for want in [
            "! Linger is off",
            "→ Fix it, then gruntas server install:",
            "    sudo loginctl enable-linger ada",
        ] {
            assert!(lines.contains(&want.to_string()), "{want}: {lines:?}");
        }
        assert_eq!(
            off.record("")["blockers"][0],
            json!({ "code": "linger_off", "blocks": "boot", "message": "Linger is off", "fix": "sudo loginctl enable-linger ada" })
        );
        let on = serving();
        assert_eq!((codes(&on), on.starts_at_boot()), (vec![], true));
        let login = Inputs {
            login: true,
            linger: Some(false),
            ..serving()
        };
        assert_eq!(
            (
                codes(&login),
                login.starts_at_boot(),
                login.state(&login.blockers())
            ),
            (vec![], false, "serving")
        );
        // Not installed, linger is not what is in the way.
        let bare = Inputs {
            service_file: None,
            linger: Some(false),
            ..serving()
        };
        assert_eq!(codes(&bare), ["not_installed"]);
        // A Mac never lingers: it starts at login, which is no blocker.
        let mac = Inputs {
            platform: service::Platform::Launchd,
            linger: None,
            ..serving()
        };
        assert_eq!((codes(&mac), mac.starts_at_boot()), (vec![], false));
    }

    /// R-SRV-1, R-SRV-8: on battery the machine is reachable and takes no
    /// work, with a blocker that has no fix; set not to take work, that is
    /// what is in the way instead.
    #[test]
    fn r_srv_8_on_battery_blocks_accepting_with_no_fix() {
        let laptop = Inputs {
            power: Power::Battery,
            name: "laptop".into(),
            ..serving()
        };
        let b = laptop.blockers();
        assert_eq!(codes(&laptop), ["on_battery"]);
        assert_eq!((b[0].blocks, b[0].fix.as_deref()), ("accepting", None));
        assert_eq!(
            (laptop.state(&b), laptop.reachable(), laptop.accepting()),
            ("limited", true, false)
        );
        let r = laptop.record("");
        assert_eq!(
            (
                r["power"].as_str(),
                r["accepting"].as_bool(),
                r["acceptSetting"].as_bool()
            ),
            (Some("battery"), Some(false), Some(true))
        );
        assert_eq!(
            r["blockers"][0],
            json!({ "code": "on_battery", "blocks": "accepting", "message": "On battery: it takes work again on mains power" })
        );
        let lines = laptop.lines();
        assert_eq!(lines[0], "! Server on, not taking work on battery");
        assert!(
            lines.contains(&"! It takes work again on mains power".to_string())
                && !lines.iter().any(|l| l.contains('→')),
            "{lines:?}"
        );
        let off = Inputs {
            accept_setting: false,
            ..laptop
        };
        assert_eq!(codes(&off), ["accept_off"]);
        assert_eq!(off.record("")["power"], "battery");
        assert_eq!(
            Inputs {
                power: Power::Unknown,
                ..serving()
            }
            .record("")["power"],
            "unknown"
        );
        assert_eq!(serving().record("")["power"], "ac");
    }

    /// R-SRV-5: `uninstall` records the decline, `install` clears it, and
    /// nothing else in config.json moves.
    #[test]
    fn r_srv_5_uninstall_records_the_decline_and_install_clears_it() {
        let mut raw = serde_json::from_value::<serde_json::Map<String, Value>>(
            json!({ "sync": { "accept": false } }),
        )
        .unwrap();
        assert!(declined_set(&mut raw, true));
        assert_eq!(
            Value::Object(raw.clone()),
            json!({ "sync": { "accept": false }, "server": { "declined": true } })
        );
        assert!(!declined_set(&mut raw, true));
        assert!(declined_set(&mut raw, false));
        assert_eq!(
            Value::Object(raw.clone()),
            json!({ "sync": { "accept": false } })
        );
        // Nothing declined, nothing changed: config.json is not written.
        assert!(!declined_set(&mut raw, false));
        assert_eq!(Value::Object(raw), json!({ "sync": { "accept": false } }));
    }
}
