//! What `gruntas doctor` checks about the person's setup beyond the store, the
//! prices and the providers (D9, R-EASE-8): the gruntas account, this machine's
//! registration for sync, the server (`gruntas server`), repository trust, the
//! recovery kit, and the plan with its machine limit. Each is one line with
//! its state and, when it needs fixing, the visible command that fixes it.
//!
//! The decisions are plain functions of what was read, so each has a passing
//! and a failing test; reading is `Machine::here` and friends. The overview
//! bare `gruntas` prints asks for the one most important problem
//! (`top_problem`), from what is on disk alone: it never waits on the
//! registry.
//!
//! The recovery kit's line is the doctor's. In the overview the reminder is
//! its own line (`recovery::REMINDER`), so `top_problem` never names it: one
//! owner, never twice.

#![cfg_attr(not(feature = "harness"), allow(dead_code))]

use super::Ctx;
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Status {
    Pass,
    /// Worth knowing; nothing is broken, so the exit status is unchanged.
    Warn,
    /// Needs fixing: doctor exits non-zero.
    Fail,
    Skip,
}

impl Status {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Status::Pass => "pass",
            Status::Warn => "warn",
            Status::Fail => "fail",
            Status::Skip => "skip",
        }
    }
}

/// One line of the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Check {
    pub name: &'static str,
    pub status: Status,
    pub message: String,
    /// The command that fixes it, for anything but a pass.
    pub fix: Option<String>,
}

impl Check {
    fn new(
        name: &'static str,
        status: Status,
        message: impl Into<String>,
        fix: Option<&str>,
    ) -> Check {
        Check {
            name,
            status,
            message: message.into(),
            fix: fix.map(str::to_string),
        }
    }

    pub(super) fn json(&self) -> Value {
        let mut v =
            json!({ "name": self.name, "status": self.status.as_str(), "message": self.message });
        if let Some(fix) = &self.fix {
            v["fix"] = json!(fix);
        }
        v
    }

    /// "message: fix": what the overview and the doctor's lines say.
    pub(super) fn said(&self) -> String {
        match &self.fix {
            Some(fix) => format!("{}: {fix}", self.message),
            None => self.message.clone(),
        }
    }
}

/// What the key lookup said, when doctor asked the registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Lookup {
    /// Not asked: the overview reads the disk only.
    Unchecked,
    Ok {
        email: String,
        workspace: String,
    },
    /// The registry could not be reached, so the key is neither good nor bad.
    Offline,
    Rejected(String),
}

pub(super) fn account(signed_in: bool, local: bool, lookup: &Lookup) -> Check {
    const FIX: &str = "gruntas login";
    if !signed_in {
        return match local {
            true => Check::new(
                "account",
                Status::Skip,
                "Using gruntas locally, without an account",
                Some(FIX),
            ),
            false => Check::new(
                "account",
                Status::Fail,
                "Not signed in to gruntas",
                Some(FIX),
            ),
        };
    }
    match lookup {
        Lookup::Rejected(code) => Check::new(
            "account",
            Status::Fail,
            format!("The registry rejected this key ({code})"),
            Some(FIX),
        ),
        Lookup::Ok { email, .. } if !email.is_empty() => Check::new(
            "account",
            Status::Pass,
            format!("Signed in as {email}"),
            None,
        ),
        Lookup::Ok { workspace, .. } if !workspace.is_empty() => Check::new(
            "account",
            Status::Pass,
            format!("Signed in to {workspace}"),
            None,
        ),
        Lookup::Offline => Check::new(
            "account",
            Status::Pass,
            "Signed in (the registry did not confirm the key just now)",
            None,
        ),
        _ => Check::new("account", Status::Pass, "Signed in", None),
    }
}

/// What this machine's own files say of its place on the person's device
/// list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Machine {
    /// No registration to ask about, and why.
    NotApplicable(&'static str),
    /// Said without the reason, which can be a path.
    Unreadable,
    NotRegistered,
    /// A list is kept, and this machine is not on it.
    Removed,
    Registered {
        name: String,
        machines: usize,
        kit: bool,
    },
}

pub(super) fn registered(signed_in: bool, machine: &Machine) -> Check {
    const FIX: &str = "gruntas login";
    if !signed_in {
        return Check::new(
            "machine",
            Status::Skip,
            "This machine is not registered for sync: there is no account",
            None,
        );
    }
    match machine {
        Machine::NotApplicable(why) => Check::new("machine", Status::Skip, *why, None),
        Machine::Unreadable => Check::new(
            "machine",
            Status::Fail,
            "This machine's keys could not be read",
            Some(FIX),
        ),
        Machine::NotRegistered => Check::new(
            "machine",
            Status::Fail,
            "This machine is not registered for sync",
            Some(FIX),
        ),
        Machine::Removed => Check::new(
            "machine",
            Status::Fail,
            "This machine is no longer on your device list",
            Some(FIX),
        ),
        Machine::Registered { name, .. } => Check::new(
            "machine",
            Status::Pass,
            format!("This machine is registered as '{name}'"),
            None,
        ),
    }
}

/// What the `server` line is made from: the server record as `gruntas
/// server status` reads it, where there is one to read.
#[derive(Debug, Clone, PartialEq, Eq)]
// A build with the server reads the record, one without has no service.
#[allow(dead_code)]
pub(super) enum Served {
    /// No service to run the server on this platform, or in this build.
    NoService,
    /// The person said no to it (`server.declined`).
    Declined,
    /// The record's state, whether the person's other machines see this
    /// one, and its blockers' codes, messages and fixes, most fundamental
    /// first.
    Record {
        state: &'static str,
        reachable: bool,
        blockers: Vec<(&'static str, String, Option<String>)>,
    },
    /// The record could not be read: why, and whether the service file is
    /// installed.
    Unreadable(String, bool),
}

/// `server` (R-SRV-12): passes when this machine serves, or is held back
/// only by its battery; else fails with the first blocker's fix. Skipped
/// when the person declined the server, when the machine is not registered
/// for sync (it serves the person's other machines, so it needs to be one
/// of them), and where there is no service. Linger off is `linger`'s to say.
pub(super) fn server(machine: &Machine, served: &Served) -> Check {
    // Named `always_on` in `doctor --json` until 2026-12-11, as it was
    // before the server, so a script that reads it keeps working; then
    // `server` (announced in CHANGELOG.md under 2026.12.2, Deprecated).
    const NAME: &str = "always_on";
    match served {
        Served::NoService => {
            return Check::new(
                NAME,
                Status::Skip,
                "There is no service to run the server on this platform",
                None,
            );
        }
        Served::Declined => {
            return Check::new(
                NAME,
                Status::Skip,
                "You declined the server: gruntas server install sets it up",
                None,
            );
        }
        _ => {}
    }
    if !matches!(machine, Machine::Registered { .. }) {
        return Check::new(
            NAME,
            Status::Skip,
            "The server takes work from your other machines, which needs this machine registered for sync",
            None,
        );
    }
    let unlingering;
    let served = match served {
        Served::Record {
            state,
            reachable,
            blockers,
        } if blockers.iter().any(|(code, ..)| *code == "linger_off") => {
            let rest: Vec<_> = blockers
                .iter()
                .filter(|(code, ..)| *code != "linger_off")
                .cloned()
                .collect();
            let state = if rest.is_empty() && *reachable {
                "serving"
            } else {
                *state
            };
            unlingering = Served::Record {
                state,
                reachable: *reachable,
                blockers: rest,
            };
            &unlingering
        }
        s => s,
    };
    match served {
        Served::Record {
            state: "serving", ..
        } => Check::new(NAME, Status::Pass, "The server is on and taking work", None),
        // On battery passes only while the other machines see it: one whose
        // announcement lapsed is not limited by its battery alone.
        Served::Record {
            state: "limited",
            reachable: true,
            blockers,
        } if !blockers.is_empty() && blockers.iter().all(|(code, ..)| *code == "on_battery") => {
            Check::new(
                NAME,
                Status::Pass,
                "The server is on; on battery, it takes work again on mains power",
                None,
            )
        }
        Served::Record { blockers, .. }
            if blockers.iter().any(|(code, ..)| *code == "not_installed") =>
        {
            let fix = blockers
                .iter()
                .find(|(code, ..)| *code == "not_installed")
                .and_then(|(_, _, f)| f.clone());
            Check::new(
                NAME,
                Status::Fail,
                "The server is not installed",
                fix.as_deref(),
            )
        }
        // D15, R-ONB2-4: running, and unseen by the person's other machines:
        // a failure, with its one fix.
        Served::Record { blockers, .. }
            if blockers.iter().any(|(code, ..)| *code == "not_announced") =>
        {
            let (_, message, fix) = blockers
                .iter()
                .find(|(code, ..)| *code == "not_announced")
                .expect("found above");
            Check::new(NAME, Status::Fail, message.clone(), fix.as_deref())
        }
        // Installed: a pass, as `always_on` was for an installed service,
        // until 2026-12-11 (CHANGELOG.md, 2026.12.2, Deprecated); what
        // stands in the way is said, and from then on it fails.
        Served::Record { blockers, .. } => match blockers.first() {
            Some((_, message, fix)) => {
                let then = fix.as_deref().map(|f| format!(": {f}")).unwrap_or_default();
                Check::new(
                    NAME,
                    Status::Pass,
                    format!("The server is installed, but: {message}{then}"),
                    None,
                )
            }
            None => Check::new(
                NAME,
                Status::Pass,
                "The server is installed, but your other machines do not see it yet: gruntas server status",
                None,
            ),
        },
        // Installed, a pass until 2026-12-11, as above.
        Served::Unreadable(why, true) => Check::new(
            NAME,
            Status::Pass,
            format!(
                "The server is installed, but its state could not be read: {why}, gruntas server status"
            ),
            None,
        ),
        Served::Unreadable(why, false) => Check::new(
            NAME,
            Status::Fail,
            format!("The server's state could not be read: {why}"),
            Some("gruntas server status"),
        ),
        Served::NoService | Served::Declined => unreachable!("answered above"),
    }
}

/// `linger` (A14): a warning, with its one fix, when the installed server
/// stops as the person logs out; no line otherwise.
pub(super) fn linger(served: &Served) -> Option<Check> {
    let Served::Record { blockers, .. } = served else {
        return None;
    };
    let (_, _, fix) = blockers.iter().find(|(code, ..)| *code == "linger_off")?;
    Some(Check::new(
        "linger",
        Status::Warn,
        "The server stops when you log out, and doesn't start at boot",
        fix.as_deref(),
    ))
}

/// This directory's repository, against the trusted list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Trust {
    NotRepository,
    Trusted(String),
    Untrusted(String),
}

pub(super) fn trusted(t: &Trust) -> Check {
    match t {
        Trust::NotRepository => Check::new(
            "trust",
            Status::Skip,
            "This directory is not in a repository",
            None,
        ),
        Trust::Trusted(dir) => Check::new("trust", Status::Pass, format!("{dir} is trusted"), None),
        // Also what a repository reads as once something in it that can run
        // code has changed since it was trusted.
        Trust::Untrusted(dir) => Check::new(
            "trust",
            Status::Fail,
            format!("{dir} is not trusted, or something in it that can run code changed"),
            Some("gruntas trust"),
        ),
    }
}

/// Whether the heavy commands gruntas runs are capped in memory here
/// (FL15): `why` they are not, else the cap. Never a failure: uncapped is
/// how they ran before.
#[cfg(feature = "harness")]
pub(super) fn memory_cap(why: Option<String>, cap: Option<u64>) -> Check {
    match (why, cap) {
        (None, Some(bytes)) => Check::new(
            "memory_cap",
            Status::Pass,
            format!(
                "Heavy commands gruntas runs are capped at {} of memory in a systemd user scope",
                gruntas_harness::memcap::human(bytes)
            ),
            None,
        ),
        (None, None) => Check::new(
            "memory_cap",
            Status::Pass,
            "Heavy commands gruntas runs are capped in a systemd user scope",
            None,
        ),
        (Some(why), _) => Check::new(
            "memory_cap",
            Status::Skip,
            format!("Heavy commands gruntas runs are not memory-capped here: {why}"),
            None,
        ),
    }
}

/// D5's rule, the one place it is decided (`recovery::reminder_due` reads a
/// device list through it, for `gruntas machines` and the overview):
/// remind while there are fewer than two machines (phones are devices, not
/// machines) and no kit on the list.
pub(super) fn reminder_due(machines: usize, kit: bool) -> bool {
    !kit && machines < 2
}

pub(super) fn recovery_kit(machine: &Machine) -> Check {
    match machine {
        Machine::Registered { kit: true, .. } => Check::new(
            "recovery_kit",
            Status::Pass,
            "Recovery kit is on your device list",
            None,
        ),
        Machine::Registered { machines, kit, .. } if !reminder_due(*machines, *kit) => Check::new(
            "recovery_kit",
            Status::Pass,
            format!("No recovery kit, but you have {machines} machines to stand in for each other"),
            None,
        ),
        Machine::Registered { .. } => Check::new(
            "recovery_kit",
            Status::Fail,
            "One machine, no recovery kit: losing it loses your sessions",
            Some("gruntas machines recovery"),
        ),
        _ => Check::new(
            "recovery_kit",
            Status::Skip,
            "No device list here to hold a recovery kit",
            None,
        ),
    }
}

/// How many machines a plan syncs sessions from (R-SYNC-13); `None` is
/// unlimited.
fn machine_limit(plan: &str) -> Option<usize> {
    match plan {
        "free" => Some(2),
        "business" => None,
        _ => Some(10),
    }
}

/// The plan as the key names it, and the machines on the person's list. The
/// registry counts only machines that hosted in the last 30 days and says
/// so only to a machine it refuses, which keeps no record: a list longer
/// than the limit is a warning, not a failure.
pub(super) fn plan(plan: Option<&str>, machine: &Machine) -> Check {
    let Some(plan) = plan.filter(|p| !p.is_empty()) else {
        return Check::new(
            "plan",
            Status::Skip,
            "The plan is not known: the key was not checked",
            None,
        );
    };
    let name = crate::output::fix::capitalised(plan);
    let machines = match machine {
        Machine::Registered { machines, .. } => Some(*machines),
        _ => None,
    };
    match (machine_limit(plan), machines) {
        (Some(limit), Some(n)) if n > limit => Check::new(
            "plan",
            Status::Warn,
            format!(
                "{name} syncs sessions from {limit} machines, and your device list names {n}: the extra ones stay viewers"
            ),
            Some("gruntas billing"),
        ),
        (Some(limit), Some(n)) => Check::new(
            "plan",
            Status::Pass,
            format!("{name} plan: {n} of {limit} machines"),
            None,
        ),
        (Some(limit), None) => Check::new(
            "plan",
            Status::Pass,
            format!("{name} plan: up to {limit} machines"),
            None,
        ),
        (None, _) => Check::new(
            "plan",
            Status::Pass,
            format!("{name} plan: unlimited machines"),
            None,
        ),
    }
}

/// The checks that read the disk only, in the order of importance: what the
/// overview picks from, and the first part of the doctor's report.
/// `accounts_ready` is whether any account here is ready, as doctor read it
/// for its own `providers` line (`None` when that could not be read).
pub(super) fn local(
    ctx: &Ctx,
    signed_in: bool,
    lookup: &Lookup,
    accounts_ready: Option<bool>,
) -> (Vec<Check>, Machine) {
    let machine = Machine::here(ctx, signed_in);
    let served = served(ctx, &machine, accounts_ready);
    let mut checks = vec![
        account(signed_in, chose_local(ctx), lookup),
        registered(signed_in, &machine),
        server(&machine, &served),
    ];
    checks.extend(linger(&served));
    (checks, machine)
}

/// The most important problem with this setup, said for the overview bare
/// `gruntas` prints: from the disk alone, so it costs no wait. Only what is
/// broken counts, and only for a person who has an account: one who never
/// signed in is not nagged on every run (doctor says so, and the first run
/// asked), and a key the registry rejects is found by asking it, which is
/// doctor's. Left out on purpose: the recovery kit (the overview's own
/// reminder line), repository trust (`gruntas -p` asks it before it runs), and
/// the server (it reads the daemon and the accounts, which costs a wait).
pub(super) fn top_problem(ctx: &Ctx) -> Option<String> {
    let client = super::agent::new_client(ctx).ok()?;
    let signed_in = client.authenticated() && ctx.env("GRUNTAS_TOKEN").is_empty();
    if !signed_in {
        return None;
    }
    let machine = Machine::here(ctx, signed_in);
    [registered(signed_in, &machine)]
        .into_iter()
        .find(|c| c.status == Status::Fail)
        .map(|c| c.said())
}

/// D15's lead on a machine the person's other machines don't see.
pub(super) const NOT_VISIBLE: &str = "Not visible to your other machines yet";

/// Its one fix, which restarts the server, registers it again and re-arms
/// its announcing (D10).
pub(super) const REPAIR: &str = "gruntas doctor --fix";

/// D15 on bare `gruntas` and `gruntas status`: why this machine's daemon,
/// alive, is unseen by the person's other machines past its grace, as its
/// own `server.json` says (`daemon::state`). From the disk alone, so it
/// costs no wait.
#[cfg(all(feature = "harness", unix))]
pub(super) fn not_visible(ctx: &Ctx, now_ms: i64) -> Option<String> {
    let home = gruntas_api::home::dir(ctx.io.env).ok()?;
    unseen_why(
        gruntas_harness::daemon::state::read(&home).as_ref(),
        now_ms,
        gruntas_harness::daemon::registry::alive,
    )
}

#[cfg(all(feature = "harness", unix))]
fn unseen_why(
    state: Option<&gruntas_harness::daemon::state::ServerState>,
    now_ms: i64,
    alive: impl Fn(u32) -> bool,
) -> Option<String> {
    let s = state.filter(|s| s.pid.is_some_and(&alive))?;
    Some(s.unseen(now_ms)?.words())
}

/// D15's lead, as D18 lays a screen out: the line alone, why (wrapped to
/// the screen's width), and the one fix alone on its indented line. What
/// `gruntas server status`, `gruntas status` and bare `gruntas` start with.
pub(super) fn not_visible_lead(why: &str) -> Vec<String> {
    let mut out = vec![NOT_VISIBLE.to_string()];
    let mut line = String::from("Why:");
    for word in why.split_whitespace() {
        if line.chars().count() + 1 + word.chars().count() > crate::output::screen::WIDTH {
            out.push(std::mem::replace(&mut line, format!("  {word}")));
        } else {
            line.push(' ');
            line.push_str(word);
        }
    }
    out.push(line);
    out.push("Run this to fix it:".into());
    out.push(format!("  {REPAIR}"));
    out
}

#[cfg(feature = "harness")]
fn chose_local(ctx: &Ctx) -> bool {
    super::first_run::chose_local(ctx)
}

#[cfg(not(feature = "harness"))]
fn chose_local(_: &Ctx) -> bool {
    false
}

/// The server record, read only when the line asks for it: not for a
/// person who declined it, nor on a machine not registered for sync.
/// `accounts_ready` is doctor's own read of the accounts, not read again.
#[cfg(all(feature = "harness", unix))]
fn served(ctx: &Ctx, machine: &Machine, accounts_ready: Option<bool>) -> Served {
    use gruntas_harness::daemon::service;
    let installed = service::path(service::Platform::here(), ctx.io.env).is_ok_and(|p| p.is_file());
    let (asked, server_asked) = super::first_run::asked_server(ctx);
    if declined_before(super::server::declined(), asked, server_asked, installed) {
        return Served::Declined;
    }
    if !matches!(machine, Machine::Registered { .. }) {
        // `server` skips it whatever the record says.
        return Served::Record {
            state: "off",
            reachable: false,
            blockers: Vec::new(),
        };
    }
    match super::server::Inputs::with_accounts(ctx, accounts_ready) {
        Ok(inputs) => {
            let blockers = inputs.blockers();
            Served::Record {
                state: inputs.state(&blockers),
                reachable: inputs.reachable(),
                blockers: blockers
                    .into_iter()
                    .map(|b| (b.code, b.message, b.fix))
                    .collect(),
            }
        }
        Err(e) => Served::Unreadable(e.fix(), installed),
    }
}

#[cfg(not(all(feature = "harness", unix)))]
fn served(_: &Ctx, _: &Machine, _: Option<bool>) -> Served {
    Served::NoService
}

/// Whether the person declined the server: `server.declined`, or — a no
/// to an older gruntas, which did not record it — asked at that older first
/// run (`always_on_asked` without `server_asked`) with no service installed
/// since. This release's first run records its no, so its question left
/// unanswered, or a yes whose install failed, is no decline. Read so, never
/// written: the older answer stays theirs.
#[cfg_attr(not(all(feature = "harness", unix)), allow(dead_code))]
fn declined_before(
    declined: bool,
    always_on_asked: bool,
    server_asked: bool,
    installed: bool,
) -> bool {
    declined || (always_on_asked && !server_asked && !installed)
}

impl Machine {
    /// Read from the keys this machine keeps — never the network.
    #[cfg(feature = "harness")]
    pub(super) fn here(ctx: &Ctx, signed_in: bool) -> Machine {
        if !signed_in {
            return Machine::NotApplicable("no account");
        }
        if !ctx.env("GRUNTAS_TOKEN").is_empty() {
            return Machine::NotApplicable(
                "This machine uses the key in GRUNTAS_TOKEN, which does not register it for sync",
            );
        }
        let kept = (|| {
            let ks = super::sync::keystore(ctx).map_err(|e| e.fix())?;
            Ok::<_, String>((ks.device_list()?, ks.device()?))
        })();
        match kept {
            Err(_) => Machine::Unreadable,
            Ok((None, _)) => Machine::NotRegistered,
            Ok((Some(_), None)) => Machine::NotRegistered,
            Ok((Some(chain), Some(me))) => match chain.devices().iter().find(|d| d.id() == me.id())
            {
                None => Machine::Removed,
                Some(d) => Machine::Registered {
                    name: super::machine::printable(&d.name),
                    machines: super::recovery::machines_on(&chain),
                    kit: chain.recovery().is_some(),
                },
            },
        }
    }

    #[cfg(not(feature = "harness"))]
    pub(super) fn here(_: &Ctx, _: bool) -> Machine {
        Machine::NotApplicable("This build carries no sync")
    }
}

/// This directory's repository against the trusted list, by the trust
/// module's own lookup.
#[cfg(feature = "harness")]
pub(super) fn trust_here(ctx: &Ctx) -> Trust {
    use gruntas_harness::trust;
    let Ok(cwd) = std::env::current_dir() else {
        return Trust::NotRepository;
    };
    let root = trust::root(&cwd);
    let home = Some(ctx.env("HOME"))
        .filter(|h| !h.is_empty())
        .map(std::path::PathBuf::from);
    let Ok(dir) = gruntas_api::home::dir(ctx.io.env) else {
        return Trust::NotRepository;
    };
    let store = trust::Store::new(Some(dir.join(trust::FILE)), home);
    // The home directory and `/` are never trusted, and a directory with no
    // `.git` is no repository.
    if store.refuses(&root).is_some() || root.join(".git").symlink_metadata().is_err() {
        return Trust::NotRepository;
    }
    let shown = crate::home_relative(&root);
    if store.trusts(&root) {
        Trust::Trusted(shown)
    } else {
        Trust::Untrusted(shown)
    }
}

#[cfg(not(feature = "harness"))]
pub(super) fn trust_here(_: &Ctx) -> Trust {
    Trust::NotRepository
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registered_machine(name: &str, machines: usize, kit: bool) -> Machine {
        Machine::Registered {
            name: name.into(),
            machines,
            kit,
        }
    }

    fn assert_fixed_by_a_visible_command(c: &Check) {
        let fix = c
            .fix
            .as_deref()
            .unwrap_or_else(|| panic!("{c:?} names no fix"));
        for hidden in ["host enable", "sync init", "devices", "gruntas hosts"] {
            assert!(!fix.contains(hidden), "{fix} names the hidden `{hidden}`");
        }
        assert!(fix.contains("gruntas"), "{fix}");
    }

    #[test]
    fn the_account_line_passes_signed_in_and_fails_signed_out_with_gruntas_login() {
        let ok = Lookup::Ok {
            email: "you@example.com".into(),
            workspace: "ws_1".into(),
        };
        let pass = account(true, false, &ok);
        assert_eq!(
            (pass.status, pass.message.as_str(), pass.fix),
            (Status::Pass, "Signed in as you@example.com", None)
        );
        let fail = account(false, false, &Lookup::Unchecked);
        assert_eq!(
            (fail.status, fail.fix.as_deref()),
            (Status::Fail, Some("gruntas login"))
        );
        assert_fixed_by_a_visible_command(&fail);
        let rejected = account(true, false, &Lookup::Rejected("unauthorized".into()));
        assert_eq!(
            (rejected.status, rejected.fix.as_deref()),
            (Status::Fail, Some("gruntas login"))
        );
        // Offline, a key is neither good nor bad; and "locally" is a choice, not a fault.
        assert_eq!(account(true, false, &Lookup::Offline).status, Status::Pass);
        assert_eq!(
            account(false, true, &Lookup::Unchecked).status,
            Status::Skip
        );
    }

    #[test]
    fn the_machine_line_passes_when_registered_and_fails_otherwise_with_gruntas_login() {
        let pass = registered(true, &registered_machine("desk", 1, false));
        assert_eq!(
            (pass.status, pass.message.as_str()),
            (Status::Pass, "This machine is registered as 'desk'")
        );
        for m in [
            Machine::NotRegistered,
            Machine::Removed,
            Machine::Unreadable,
        ] {
            let c = registered(true, &m);
            assert_eq!(c.status, Status::Fail, "{m:?}");
            assert_fixed_by_a_visible_command(&c);
        }
        assert_eq!(
            registered(false, &Machine::NotApplicable("no account")).status,
            Status::Skip
        );
        assert_eq!(
            registered(true, &Machine::NotApplicable("a key")).status,
            Status::Skip
        );
    }

    fn record(state: &'static str, blockers: &[(&'static str, Option<&str>)]) -> Served {
        // Reachable, as a running server announced in time is.
        Served::Record {
            state,
            reachable: state != "off" && state != "stopped",
            blockers: blockers
                .iter()
                .map(|(code, fix)| (*code, format!("{code} says"), fix.map(str::to_string)))
                .collect(),
        }
    }

    /// R-SRV-12: the `server` line passes serving, and limited only by the
    /// battery.
    #[test]
    fn r_srv_12_the_server_line_passes_serving_and_on_battery() {
        let here = registered_machine("desk", 2, true);
        let serving = server(&here, &record("serving", &[]));
        assert_eq!(
            (serving.name, serving.status, serving.fix),
            ("always_on", Status::Pass, None)
        );
        let battery = server(&here, &record("limited", &[("on_battery", None)]));
        assert_eq!((battery.status, battery.fix), (Status::Pass, None));
        assert!(
            battery.message.contains("mains power"),
            "{}",
            battery.message
        );
    }

    /// R-SRV-12: otherwise it fails with the first blocker's fix.
    #[cfg(all(feature = "harness", unix))]
    #[test]
    fn r_onb2_4_not_visible_is_read_from_the_servers_own_record() {
        use gruntas_harness::daemon::state::{GRACE_MS, ServerState};
        let mut s = ServerState::default();
        s.started(9, "2026.12.27", true, 0);
        assert_eq!(
            unseen_why(Some(&s), GRACE_MS - 1, |_| true),
            None,
            "within the grace"
        );
        assert_eq!(
            unseen_why(Some(&s), GRACE_MS, |_| true).as_deref(),
            Some("it has not announced itself since it started")
        );
        // Its daemon gone: the board says it is not running instead.
        assert_eq!(unseen_why(Some(&s), GRACE_MS, |_| false), None);
        s.refused("unauthorized", "the registry refused this machine's key", 1);
        assert_eq!(
            unseen_why(Some(&s), GRACE_MS, |_| true).as_deref(),
            Some("the registry refused this machine's key")
        );
        s.refused(
            gruntas_harness::daemon::state::SYNC_OFF,
            "automatic sync is off here",
            2,
        );
        assert_eq!(
            unseen_why(Some(&s), GRACE_MS, |_| true),
            None,
            "sync off is the person's choice"
        );
        s.announced_at(3);
        assert_eq!(unseen_why(Some(&s), 4, |_| true), None);
        assert_eq!(unseen_why(None, 4, |_| true), None);
    }

    /// D15, D18: the lead is the line alone, why wrapped to the screen's
    /// width, and the one fix alone on its indented line.
    #[test]
    fn r_onb2_4_the_lead_keeps_to_d18() {
        let long = "the registry refused this machine's key because the key was rotated on another machine and this one still holds the old one";
        let lead = not_visible_lead(long);
        assert_eq!(
            (lead[0].as_str(), lead.last().unwrap().as_str()),
            (NOT_VISIBLE, "  gruntas doctor --fix")
        );
        assert!(lead[1].starts_with("Why: the registry refused"), "{lead:?}");
        assert_eq!(crate::output::screen::lint(&lead.join("\n")), []);
        assert_eq!(
            lead.iter()
                .skip(1)
                .map(|l| l.trim())
                .collect::<Vec<_>>()
                .join(" ")
                .replace("Run this to fix it: gruntas doctor --fix", "")
                .trim(),
            format!("Why: {long}")
        );
    }

    /// R-ONB2-4, D15: doctor fails on `not_announced`, with its one fix,
    /// and so exits non-zero.
    #[test]
    fn r_onb2_4_doctor_fails_on_not_announced() {
        let here = registered_machine("desk", 2, true);
        let why = "Not visible to your other machines yet: the registry refused this machine's key";
        let unseen = Served::Record {
            state: "limited",
            reachable: false,
            blockers: vec![(
                "not_announced",
                why.into(),
                Some("gruntas doctor --fix".into()),
            )],
        };
        let c = server(&here, &unseen);
        assert_eq!(
            (c.status, c.fix.as_deref()),
            (Status::Fail, Some("gruntas doctor --fix"))
        );
        assert!(c.message.starts_with(NOT_VISIBLE), "{}", c.message);
    }

    #[test]
    fn r_srv_12_the_server_line_fails_with_the_first_blockers_fix() {
        let here = registered_machine("desk", 2, true);
        let off = server(
            &here,
            &record("off", &[("not_installed", Some("gruntas server install"))]),
        );
        assert_eq!(
            (off.status, off.fix.as_deref(), off.message.as_str()),
            (
                Status::Fail,
                Some("gruntas server install"),
                "The server is not installed"
            )
        );
        assert_fixed_by_a_visible_command(&off);
        // Installed, it passes as `always_on` did until 2026-12-11, and
        // says what stands in the way and its fix.
        let stopped = server(
            &here,
            &record(
                "stopped",
                &[
                    ("not_running", Some("gruntas server start")),
                    ("accept_off", Some("gruntas server accept on")),
                ],
            ),
        );
        assert_eq!(
            (stopped.status, stopped.message.as_str()),
            (
                Status::Pass,
                "The server is installed, but: not_running says: gruntas server start"
            )
        );
        // Not announced yet has no blocker: the record says why.
        let unseen = server(&here, &record("limited", &[]));
        assert_eq!(unseen.status, Status::Pass);
        assert!(
            unseen.message.ends_with("gruntas server status"),
            "{}",
            unseen.message
        );
        // On battery and seen by no other machine is not held back by its
        // battery alone: it says so, still a pass while installed.
        let unseen_on_battery = server(
            &here,
            &Served::Record {
                state: "limited",
                reachable: false,
                blockers: vec![("on_battery", "On battery".into(), None)],
            },
        );
        assert_eq!(
            (unseen_on_battery.status, unseen_on_battery.message.as_str()),
            (Status::Pass, "The server is installed, but: On battery")
        );
        let unread = server(
            &here,
            &Served::Unreadable("the socket is not ours".into(), false),
        );
        assert_eq!(
            (unread.status, unread.fix.as_deref()),
            (Status::Fail, Some("gruntas server status"))
        );
        let unread_installed = server(
            &here,
            &Served::Unreadable("the socket is not ours".into(), true),
        );
        assert_eq!(
            (unread_installed.status, unread_installed.fix.as_deref()),
            (Status::Pass, None)
        );
    }

    /// A14: linger off is a line of its own, a warning with its one fix,
    /// and hides nothing else that is wrong with the server.
    #[test]
    fn a14_linger_off_warns_with_its_fix_beside_the_server_line() {
        let here = registered_machine("desk", 2, true);
        let off = ("linger_off", Some("sudo loginctl enable-linger ada"));
        let served = record("limited", &[off]);
        let c = linger(&served).expect("a line");
        assert_eq!(
            (c.status, c.fix.as_deref()),
            (Status::Warn, Some("sudo loginctl enable-linger ada"))
        );
        assert_eq!(
            (
                server(&here, &served).status,
                server(&here, &served).message.as_str()
            ),
            (Status::Pass, "The server is on and taking work")
        );
        let battery = server(&here, &record("limited", &[off, ("on_battery", None)]));
        assert!(
            battery.message.contains("mains power"),
            "{}",
            battery.message
        );
        let unseen = record("limited", &[off, ("not_announced", Some(REPAIR))]);
        assert_eq!(
            (server(&here, &unseen).status, linger(&unseen).is_some()),
            (Status::Fail, true)
        );
        for none in [record("serving", &[]), Served::Declined, Served::NoService] {
            assert_eq!(linger(&none), None);
        }
    }

    /// R-SRV-12: skipped when declined, when the machine is not registered
    /// for sync, and where there is no service.
    #[test]
    fn r_srv_12_the_server_line_skips_declined_unregistered_and_no_service() {
        let here = registered_machine("desk", 2, true);
        let declined = server(&here, &Served::Declined);
        assert_eq!((declined.status, declined.fix), (Status::Skip, None));
        assert!(
            declined.message.contains("declined"),
            "{}",
            declined.message
        );
        let off = record("off", &[("not_installed", Some("gruntas server install"))]);
        for m in [
            Machine::NotRegistered,
            Machine::NotApplicable("a key"),
            Machine::Removed,
            Machine::Unreadable,
        ] {
            assert_eq!(server(&m, &off).status, Status::Skip, "{m:?}");
        }
        assert_eq!(server(&here, &Served::NoService).status, Status::Skip);
        assert_eq!(
            server(&Machine::NotRegistered, &Served::Declined).status,
            Status::Skip
        );
    }

    /// R-SRV-12, D6: a no said to an older gruntas's first run, which did
    /// not record it (`always_on_asked` alone, no service, no
    /// `server.declined`), reads as declined; a service installed since, or
    /// never asked, does not. This release's step (`server_asked`) records
    /// its no, so its question left unanswered, or a yes whose install
    /// failed, is no decline.
    #[test]
    fn r_srv_12_only_a_recorded_no_or_an_older_no_reads_as_declined() {
        assert!(
            declined_before(false, true, false, false),
            "older first run asked, nothing installed"
        );
        assert!(
            declined_before(true, false, false, false),
            "server.declined"
        );
        assert!(
            declined_before(true, true, true, false),
            "no at this release's first run"
        );
        assert!(
            !declined_before(false, true, false, true),
            "older first run asked, and installed since"
        );
        assert!(!declined_before(false, false, false, false), "never asked");
        assert!(
            !declined_before(false, true, true, false),
            "asked by this release, left unanswered"
        );
        assert!(
            !declined_before(false, true, true, false),
            "said yes, and the install failed"
        );
    }

    #[test]
    fn the_trust_line_passes_a_trusted_repository_and_fails_an_untrusted_one() {
        assert_eq!(trusted(&Trust::Trusted("~/r".into())).status, Status::Pass);
        let c = trusted(&Trust::Untrusted("~/r".into()));
        assert_eq!(c.status, Status::Fail);
        assert_fixed_by_a_visible_command(&c);
        assert_eq!(trusted(&Trust::NotRepository).status, Status::Skip);
    }

    #[test]
    fn the_kit_line_fails_only_for_fewer_than_two_machines_and_no_kit() {
        let one = recovery_kit(&registered_machine("a", 1, false));
        assert_eq!(
            (one.status, one.fix.as_deref()),
            (Status::Fail, Some("gruntas machines recovery"))
        );
        assert_eq!(
            one.message,
            "One machine, no recovery kit: losing it loses your sessions"
        );
        assert_fixed_by_a_visible_command(&one);
        assert_eq!(
            recovery_kit(&registered_machine("a", 2, false)).status,
            Status::Pass
        );
        assert_eq!(
            recovery_kit(&registered_machine("a", 1, true)).status,
            Status::Pass
        );
        assert_eq!(recovery_kit(&Machine::NotRegistered).status, Status::Skip);
    }

    #[test]
    fn the_plan_line_warns_over_the_limit_with_gruntas_billing() {
        let pass = plan(Some("free"), &registered_machine("a", 2, true));
        assert_eq!(
            (pass.status, pass.message.as_str()),
            (Status::Pass, "Free plan: 2 of 2 machines")
        );
        let over = plan(Some("free"), &registered_machine("a", 3, true));
        assert_eq!(
            (over.status, over.fix.as_deref()),
            (Status::Warn, Some("gruntas billing"))
        );
        assert_fixed_by_a_visible_command(&over);
        assert_eq!(
            plan(Some("business"), &registered_machine("a", 40, true)).status,
            Status::Pass
        );
        assert_eq!(
            plan(Some("pro"), &registered_machine("a", 11, true)).status,
            Status::Warn
        );
        assert_eq!(plan(None, &Machine::NotRegistered).status, Status::Skip);
    }
}
