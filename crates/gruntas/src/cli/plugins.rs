//! The gruntas plugin in each harness on this machine (D1, R-ONB-6, R-ONB-7,
//! R-ONB-23): added, judged, updated and removed through each vendor's own
//! CLI, never by editing a harness's files, and every call under a timeout.
//! Setup records which plugins it added, so `gruntas setup remove` takes
//! away only those.

use super::journey::{self, Event};
use super::plugin_state::{Row, State as PluginState};
use super::Ctx;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long a plugin list may take, and an add, update or removal (which
/// may fetch a marketplace or an npm package).
const LIST_TIMEOUT: Duration = Duration::from_secs(15);
const CHANGE_TIMEOUT: Duration = Duration::from_secs(60);
/// The whole plugin step, every harness together: setup off a terminal
/// waits on nothing longer than 90 seconds (D10).
const STEP_BUDGET: Duration = Duration::from_secs(75);

/// One harness, and the commands its own CLI takes for the gruntas plugin
/// (pinned from each CLI's `--help`: Claude Code 2.1, Codex 0.154, pi 1.7).
pub(super) struct Harness {
    /// The binary on the `PATH`, and the name setup's lines use.
    pub bin: &'static str,
    pub name: &'static str,
    /// The plugin as the harness's own list names it.
    id: &'static str,
    list: &'static [&'static str],
    add: &'static [&'static [&'static str]],
    remove: &'static [&'static str],
    update: &'static [&'static [&'static str]],
    /// What setup says once the plugin is added.
    added: &'static str,
}

pub(super) const HARNESSES: [Harness; 3] = [
    Harness {
        bin: "claude",
        name: "Claude Code",
        id: "gruntas@gruntas",
        list: &["plugin", "list"],
        add: &[&["plugin", "marketplace", "add", "gruntas/gruntas"], &["plugin", "install", "gruntas@gruntas"]],
        remove: &["plugin", "uninstall", "gruntas@gruntas"],
        update: &[&["plugin", "marketplace", "update", "gruntas"], &["plugin", "update", "gruntas@gruntas"]],
        added: "plugin added · new sessions pick it up",
    },
    Harness {
        bin: "codex",
        name: "Codex",
        id: "gruntas@gruntas",
        list: &["plugin", "list"],
        add: &[&["plugin", "marketplace", "add", "gruntas/gruntas"], &["plugin", "add", "gruntas@gruntas"]],
        remove: &["plugin", "remove", "gruntas@gruntas"],
        update: &[&["plugin", "marketplace", "upgrade", "gruntas"]],
        added: "plugin added · approve once: type /hooks in Codex",
    },
    Harness {
        bin: "pi",
        name: "pi",
        id: "npm:@gruntas/pi",
        list: &["list"],
        add: &[&["install", "npm:@gruntas/pi"]],
        remove: &["remove", "npm:@gruntas/pi"],
        update: &[&["update", "npm:@gruntas/pi"]],
        added: "plugin added · new sessions pick it up",
    },
];

/// Where a harness's plugin stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Standing {
    /// The harness is not on this machine.
    NoHarness,
    Current,
    Missing,
    /// Its list could not be read: neither added nor removed on a guess.
    Unknown,
}

impl Harness {
    /// The command a person runs to add the plugin by hand.
    pub fn by_hand(&self) -> String {
        self.by_hand_in("")
    }

    /// The same, each command after `on` (a config home's `VAR=dir `).
    pub fn by_hand_in(&self, on: &str) -> String {
        commands(on, self.bin, self.add)
    }

    /// The commands that update the plugin, each after `on`.
    pub fn update_in(&self, on: &str) -> String {
        commands(on, self.bin, self.update)
    }

    /// The command that removes the plugin, after `on`.
    pub fn remove_in(&self, on: &str) -> String {
        commands(on, self.bin, &[self.remove])
    }

    /// The harness's binary on this machine's `PATH`.
    pub fn found(&self, ctx: &Ctx) -> Option<PathBuf> {
        let path = ctx.env("PATH");
        std::env::split_paths(&path).filter(|dir| dir.is_absolute()).map(|dir| dir.join(self.bin)).find(|p| executable(p))
    }

    /// Whether the harness's own plugin list holds the gruntas plugin.
    pub fn standing(&self, ctx: &Ctx) -> Standing {
        self.standing_within(ctx, LIST_TIMEOUT)
    }

    fn standing_within(&self, ctx: &Ctx, timeout: Duration) -> Standing {
        let Some(bin) = self.found(ctx) else { return Standing::NoHarness };
        match run(&ctx.env("HOME"), &bin, self.bin, self.list, timeout) {
            Ok(out) if listed(&out, self.id) => Standing::Current,
            Ok(_) => Standing::Missing,
            Err(_) => Standing::Unknown,
        }
    }
}

fn commands(on: &str, bin: &str, each: &[&[&str]]) -> String {
    each.iter().map(|args| format!("{on}{bin} {}", args.join(" "))).collect::<Vec<_>>().join(" && ")
}

#[cfg(unix)]
fn executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(p: &Path) -> bool {
    p.is_file()
}

/// Whether a plugin list names `id` as installed: a line with `id` as a
/// word of its own, and not marked `not installed` (Codex lists what its
/// marketplaces offer beside what is installed).
fn listed(out: &str, id: &str) -> bool {
    out.lines().filter(|l| !l.contains("not installed")).any(|l| {
        l.split_whitespace().any(|w| w.trim_matches(|c: char| !(c.is_alphanumeric() || "@:/-_.".contains(c))) == id)
    })
}

/// The words `run` fails with when the CLI ran out of time.
const NO_ANSWER: &str = "did not answer within";

/// `bin args…` from the home directory (so a project's own plugin settings
/// are not taken for the person's), with no stdin, and killed with every
/// process it started at `timeout`: its stdout, or why it failed, in a few
/// words.
fn run(home: &str, bin: &Path, name: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    run_on(home, None, bin, name, args, timeout)
}

/// `run`, with `on` (a config home's variable and directory) set for it.
fn run_on(home: &str, on: Option<(&str, &Path)>, bin: &Path, name: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    journey::record(Event::Command(&format!("{name} {}", args.join(" "))));
    let mut c = Command::new(bin);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some((var, dir)) = on {
        c.env(var, dir);
    }
    if !home.is_empty() && Path::new(home).is_dir() {
        c.current_dir(home);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    let mut child = c.spawn().map_err(|e| format!("could not run {name}: {e}"))?;
    // Read on threads of their own, and given up on after the deadline: a
    // process the CLI leaves behind may hold the pipes open.
    let drain = |mut r: Box<dyn std::io::Read + Send>| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut s = Vec::new();
            let _ = r.read_to_end(&mut s);
            let _ = tx.send(String::from_utf8_lossy(&s).into_owned());
        });
        rx
    };
    let out = drain(Box::new(child.stdout.take().expect("piped")));
    let err = drain(Box::new(child.stderr.take().expect("piped")));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            Ok(None) => {
                // Not yet reaped, so the group is still the child's own: an
                // npm or git it started goes with it.
                kill_group(&child);
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{name} {NO_ANSWER} {}s", timeout.as_secs()));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("could not wait for {name}: {e}"));
            }
        }
    };
    // Output that never ends (a process left holding the pipe) is no answer:
    // an empty list read from it would be taken for a missing plugin.
    let collect = |rx: std::sync::mpsc::Receiver<String>| rx.recv_timeout(deadline.saturating_duration_since(Instant::now()).max(Duration::from_secs(1)));
    let (Ok(out), Ok(err)) = (collect(out), collect(err)) else {
        // What it left holding the pipe is still in its group, so the group
        // id cannot have been reused.
        kill_group(&child);
        return Err(format!("{name}'s output did not end"));
    };
    if status.success() {
        return Ok(out);
    }
    let said = err.lines().chain(out.lines()).map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("").chars().take(200).collect::<String>();
    Err(match (said.is_empty(), status.code()) {
        (false, _) => said,
        (true, Some(code)) => format!("{name} exited with {code}"),
        (true, None) => format!("{name} was stopped by a signal"),
    })
}

/// SIGKILL to the child's process group (its own, from `process_group(0)`).
fn kill_group(child: &std::process::Child) {
    #[cfg(unix)]
    // SAFETY: kill has no memory preconditions; the group is the child's own.
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = child;
}

/// One deadline for a whole step over the harnesses (D10): each command
/// gets what is left, up to its own cap, and none starts with too little
/// left to finish.
struct Budget(Instant);

impl Budget {
    fn new() -> Budget {
        Budget(Instant::now() + STEP_BUDGET)
    }

    fn left(&self, cap: Duration) -> Option<Duration> {
        Some(self.0.saturating_duration_since(Instant::now()).min(cap)).filter(|d| *d >= Duration::from_secs(5))
    }
}

const OUT_OF_TIME: &str = "gruntas ran out of time for it";

/// One harness's line, and what setup did there.
pub(super) struct Outcome {
    pub harness: &'static Harness,
    pub result: super::setup::StepResult,
    pub line: String,
    pub fix: Option<String>,
}

/// Setup's plugin step (R-ONB-6): for each harness of `bins` here lacking
/// the plugin, its CLI adds it. A failure is a line, never the end of setup.
pub(super) fn add(ctx: &Ctx, bins: &[&str]) -> Vec<Outcome> {
    use super::setup::StepResult;
    let budget = Budget::new();
    let home = ctx.env("HOME");
    let mut outcomes = Vec::new();
    for h in HARNESSES.iter().filter(|h| bins.contains(&h.bin)) {
        let Some(bin) = h.found(ctx) else { continue };
        let failed = |reason: &str| {
            let reason = reason.trim_end_matches('.');
            (StepResult::Failed, format!("Couldn't add the plugin to {}: {reason}. Try: {}", h.name, h.by_hand()), Some(h.by_hand()))
        };
        let standing = budget.left(LIST_TIMEOUT).map(|t| h.standing_within(ctx, t));
        let (result, line, fix) = match standing {
            None => failed(OUT_OF_TIME),
            Some(Standing::Current) => (StepResult::Unchanged, "plugin current".to_string(), None),
            Some(Standing::Unknown | Standing::NoHarness) => failed(&format!("{} did not list its plugins", h.bin)),
            Some(Standing::Missing) => {
                // The marketplace may be there already, which some CLIs
                // refuse: the last command, the plugin's own, is the one
                // that says whether it was added. One that ran out of time
                // ends the harness's turn.
                let (last, before) = h.add.split_last().expect("a harness has an add command");
                let step = |args: &[&str]| budget.left(CHANGE_TIMEOUT).map_or_else(|| Err(OUT_OF_TIME.to_string()), |t| run(&home, &bin, h.bin, args, t));
                let stuck = before.iter().find_map(|args| step(args).err().filter(|e| e.contains(NO_ANSWER) || e == OUT_OF_TIME));
                match stuck.map_or_else(|| step(last), Err) {
                    Ok(_) => {
                        record(ctx, h.bin, true);
                        (StepResult::Created, h.added.to_string(), None)
                    }
                    Err(reason) => failed(&reason),
                }
            }
        };
        outcomes.push(Outcome { harness: h, result, line, fix });
    }
    outcomes
}

/// `gruntas upgrade`'s plugin lines (R-ONB-7): the plugin updated in each
/// harness of `bins` that has it, within one budget.
pub(super) fn update(ctx: &Ctx, bins: &[&str]) -> Vec<String> {
    let budget = Budget::new();
    let home = ctx.env("HOME");
    let mut lines = Vec::new();
    for h in HARNESSES.iter().filter(|h| bins.contains(&h.bin)) {
        let Some(bin) = h.found(ctx) else { continue };
        let Some(t) = budget.left(LIST_TIMEOUT) else {
            lines.push(format!("Couldn't update the plugin in {}, if it has it: {OUT_OF_TIME}. Try: {}", h.name, h.update.iter().map(|a| format!("{} {}", h.bin, a.join(" "))).collect::<Vec<_>>().join(" && ")));
            continue;
        };
        if h.standing_within(ctx, t) != Standing::Current {
            continue;
        }
        let failed = h.update.iter().find_map(|args| budget.left(CHANGE_TIMEOUT).map_or_else(|| Err(OUT_OF_TIME.to_string()), |t| run(&home, &bin, h.bin, args, t)).err().map(|e| (args, e)));
        lines.push(match failed {
            None => format!("{}: plugin updated", h.name),
            Some((args, reason)) => format!("Couldn't update the plugin in {}: {}. Try: {} {}", h.name, reason.trim_end_matches('.'), h.bin, args.join(" ")),
        });
    }
    lines
}

/// What the offer (FL08) does in one agent home.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Install,
    Update,
    Current,
    /// Something else sits where the plugin goes: left alone.
    Foreign,
}

/// What a home needs: the plugin added when missing, updated when it is
/// older than `latest` (or, without one, than this gruntas's), else nothing:
/// one the agent already moved past it is left as it is.
fn act(row: &Row, latest: Option<&str>) -> Act {
    let target = latest.map_or_else(|| row.agent.ours(), str::to_string);
    match (row.plugin, row.version.as_deref()) {
        (PluginState::Missing, _) => Act::Install,
        (PluginState::Foreign, _) => Act::Foreign,
        (_, Some(v)) if super::upgrade::version_less(v, &target) => Act::Update,
        _ => Act::Current,
    }
}

/// First run's and `gruntas upgrade`'s plugin step (FL08): the gruntas
/// plugin installed or updated in every Claude Code and Codex config home
/// gruntas knows, through each agent's own CLI run against that home, after
/// one question whose default is yes. With nobody to ask, it says what it
/// would do and does nothing. Answers one line per home, and Codex's
/// `/hooks` once.
pub(super) fn offer(ctx: &mut Ctx, latest: Option<&str>) -> Vec<String> {
    let rows = super::plugin_state::rows(ctx);
    if super::interactive(ctx) && ctx.io.stdin_tty {
        offer_to(ctx, &rows, latest, Some(&mut |ctx: &mut Ctx, q: &str| super::chain::ask_yes(ctx, q)))
    } else {
        offer_to(ctx, &rows, latest, None)
    }
}

type Ask<'a> = &'a mut dyn FnMut(&mut Ctx, &str) -> bool;

fn offer_to(ctx: &mut Ctx, rows: &[Row], latest: Option<&str>, ask: Option<Ask>) -> Vec<String> {
    let user_home = ctx.env("HOME");
    let place = |row: &Row| {
        let home = row.home.strip_prefix(&user_home).ok().filter(|_| !user_home.is_empty()).map_or_else(|| row.home.display().to_string(), |rest| format!("~/{}", rest.display()));
        let accounts = if row.accounts.is_empty() { String::new() } else { format!(" ({})", row.accounts.join(", ")) };
        format!("{:<13} {home}{accounts}", row.agent.harness().name)
    };
    let command = |row: &Row, act: Act| {
        let h = row.agent.harness();
        let on = row.on(&user_home, ctx.io.env).map_or_else(String::new, |(var, home)| format!("{var}={} ", gruntas_harness::worktree::manage::quote(home)));
        match act {
            Act::Update => h.update_in(&on),
            Act::Foreign => format!("{} && {}", h.remove_in(&on), h.by_hand_in(&on)),
            _ => h.by_hand_in(&on),
        }
    };
    let acts: Vec<Act> = rows.iter().map(|r| act(r, latest)).collect();
    let to_do = acts.iter().filter(|a| matches!(a, Act::Install | Act::Update)).count();
    let mut lines = Vec::new();
    let leave = |row: &Row, act: Act| match act {
        Act::Foreign => format!("{}: left alone, something else is installed as gruntas@gruntas. To replace it: {}", place(row), command(row, act)),
        _ => format!("{}: plugin already current", place(row)),
    };
    let codex = |acts: &[Act]| rows.iter().zip(acts).any(|(r, a)| r.agent.harness().bin == "codex" && (matches!(a, Act::Install | Act::Update) || r.hooks == PluginState::Untrusted));
    let trust = "Codex runs the plugin's hooks only once you trust them: start codex (with CODEX_HOME=<home> for an account's home), type /hooks and trust the gruntas hooks.";
    let Some(ask) = ask.filter(|_| to_do > 0) else {
        // Nothing to do, or nobody to ask: each home as it stands, and what
        // would be run.
        for (row, act) in rows.iter().zip(&acts) {
            lines.push(match act {
                Act::Install => format!("{}: would install the plugin · {}", place(row), command(row, *act)),
                Act::Update => format!("{}: would update the plugin · {}", place(row), command(row, *act)),
                _ => leave(row, *act),
            });
        }
        if to_do > 0 {
            lines.push("Nothing was changed: run gruntas at a terminal to do this, or each command above.".into());
        }
        if codex(&acts) {
            lines.push(trust.into());
        }
        return lines;
    };
    let _ = writeln!(ctx.io.stderr, "\nThe gruntas plugin");
    for (row, act) in rows.iter().zip(&acts) {
        let said = match act {
            Act::Install => "missing",
            Act::Update => "outdated",
            Act::Current => "current",
            Act::Foreign => "something else",
        };
        let _ = writeln!(ctx.io.stderr, "  {}: {said}", place(row));
    }
    let homes = if to_do == 1 { "1 agent home".to_string() } else { format!("{to_do} agent homes") };
    if !ask(ctx, &format!("Install or update the gruntas plugin in {homes}?")) {
        for (row, act) in rows.iter().zip(&acts).filter(|(_, a)| matches!(a, Act::Install | Act::Update)) {
            lines.push(format!("{}: left as it is. Later: {}", place(row), command(row, *act)));
        }
        return lines;
    }
    let budget = Budget::new();
    let mut done = acts.clone();
    for (i, (row, act)) in rows.iter().zip(&acts).enumerate() {
        if !matches!(act, Act::Install | Act::Update) {
            lines.push(leave(row, *act));
            continue;
        }
        let h = row.agent.harness();
        let on = row.on(&user_home, ctx.io.env);
        let result = match h.found(ctx) {
            None => Err(format!("{} is not on the PATH", h.bin)),
            Some(bin) => {
                // As setup's add: an earlier command may fail on what is
                // already there (the marketplace); the last says whether it
                // worked. One that ran out of time ends the home's turn.
                let (last, before) = if *act == Act::Install { h.add } else { h.update }.split_last().expect("a harness has its commands");
                let step = |args: &[&str]| budget.left(CHANGE_TIMEOUT).map_or_else(|| Err(OUT_OF_TIME.to_string()), |t| run_on(&user_home, on, &bin, h.bin, args, t));
                let stuck = before.iter().find_map(|args| step(args).err().filter(|e| e.contains(NO_ANSWER) || e == OUT_OF_TIME));
                stuck.map_or_else(|| step(last), Err)
            }
        };
        lines.push(match result {
            Ok(_) if *act == Act::Install => {
                if on.is_none() {
                    record(ctx, h.bin, true);
                }
                format!("{}: plugin installed", place(row))
            }
            Ok(_) => format!("{}: plugin updated", place(row)),
            Err(reason) => {
                done[i] = Act::Current;
                format!("{}: failed, {}. Try: {}", place(row), reason.trim_end_matches('.'), command(row, *act))
            }
        });
    }
    if codex(&done) {
        lines.push(trust.into());
    }
    lines
}

/// `gruntas setup remove`'s plugin lines: each plugin setup added, taken
/// out again through the harness's CLI, within one budget.
pub(super) fn remove(ctx: &Ctx) -> Vec<String> {
    let budget = Budget::new();
    let home = ctx.env("HOME");
    let mut lines = Vec::new();
    for h in HARNESSES.iter().filter(|h| installed_by_setup(ctx, &format!("plugin:{}", h.bin))) {
        let couldnt = |reason: &str| format!("Couldn't remove the plugin from {}: {}. Try: {} {}", h.name, reason.trim_end_matches('.'), h.bin, h.remove.join(" "));
        // Forgotten only once its own list says it is gone; a harness not
        // here now, or not answering, keeps its record for the next remove.
        let Some(bin) = h.found(ctx) else { continue };
        match budget.left(LIST_TIMEOUT).map(|t| h.standing_within(ctx, t)) {
            None => {
                lines.push(couldnt(OUT_OF_TIME));
                continue;
            }
            Some(Standing::Current) => {}
            Some(Standing::Missing) => {
                record(ctx, h.bin, false);
                continue;
            }
            Some(Standing::Unknown | Standing::NoHarness) => {
                lines.push(couldnt(&format!("{} did not list its plugins", h.bin)));
                continue;
            }
        }
        lines.push(match budget.left(CHANGE_TIMEOUT).map_or_else(|| Err(OUT_OF_TIME.to_string()), |t| run(&home, &bin, h.bin, h.remove, t)) {
            Ok(_) => {
                record(ctx, h.bin, false);
                format!("{:<13} plugin removed", h.name)
            }
            Err(reason) => couldnt(&reason),
        });
    }
    lines
}

/// Where setup keeps what it installed (`plugin:<harness>`, `server`), so
/// `remove` takes only that away.
fn record_path(ctx: &Ctx) -> Option<PathBuf> {
    gruntas_api::home::dir(ctx.io.env).ok().map(|d| d.join("setup-installed.json"))
}

fn installed(ctx: &Ctx) -> Vec<String> {
    let read: Option<serde_json::Value> = record_path(ctx).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok());
    read.and_then(|v| v["installed"].as_array().cloned()).into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect()
}

/// Whether setup installed `item` here.
pub(super) fn installed_by_setup(ctx: &Ctx, item: &str) -> bool {
    installed(ctx).iter().any(|i| i == item)
}

/// Notes that setup installed `item`, or that it is gone.
pub(super) fn note_installed(ctx: &Ctx, item: &str, now: bool) {
    let Some(path) = record_path(ctx) else { return };
    let mut items = installed(ctx);
    if items.iter().any(|i| i == item) == now {
        return;
    }
    items.retain(|i| i != item);
    if now {
        items.push(item.into());
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, format!("{:#}\n", serde_json::json!({ "installed": items })));
}

fn record(ctx: &Ctx, bin: &str, added: bool) {
    note_installed(ctx, &format!("plugin:{bin}"), added);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_is_listed_as_a_word_and_never_when_not_installed() {
        assert!(listed("gruntas@gruntas\n", "gruntas@gruntas"));
        assert!(listed("Installed plugins:\n\n  ❯ gruntas@gruntas\n    Version: 2026.12.11\n", "gruntas@gruntas"));
        assert!(listed("PLUGIN  STATUS\ngruntas@gruntas  installed  2026.12.11\n", "gruntas@gruntas"));
        assert!(!listed("gruntas@gruntas  not installed\n", "gruntas@gruntas"));
        assert!(!listed("gruntas@gruntas-dev\nother@gruntas\n", "gruntas@gruntas"));
        assert!(listed("User packages:\n  npm:@gruntas/pi\n", "npm:@gruntas/pi"));
        assert!(!listed("No packages installed.\n", "npm:@gruntas/pi"));
    }

    #[test]
    fn the_command_by_hand_is_every_add_command_in_order() {
        assert_eq!(HARNESSES[0].by_hand(), "claude plugin marketplace add gruntas/gruntas && claude plugin install gruntas@gruntas");
        assert_eq!(HARNESSES[1].by_hand(), "codex plugin marketplace add gruntas/gruntas && codex plugin add gruntas@gruntas");
        assert_eq!(HARNESSES[2].by_hand(), "pi install npm:@gruntas/pi");
    }

    #[cfg(unix)]
    #[test]
    fn a_harness_that_does_not_answer_in_time_is_stopped_with_what_it_started_and_said_so() {
        let home = std::env::temp_dir().display().to_string();
        let started = Instant::now();
        // A grandchild holding the pipe is killed with the group.
        let e = run(&home, Path::new("/bin/sh"), "sh", &["-c", "sleep 30 & sleep 30"], Duration::from_secs(1)).unwrap_err();
        assert_eq!(e, "sh did not answer within 1s");
        assert!(started.elapsed() < Duration::from_secs(10));
        let e = run(&home, Path::new("/bin/sh"), "sh", &["-c", "echo nope >&2; exit 2"], LIST_TIMEOUT).unwrap_err();
        assert_eq!(e, "nope");
        // A clean exit whose output never ends is no answer either.
        let started = Instant::now();
        let e = run(&home, Path::new("/bin/sh"), "sh", &["-c", "(sleep 30 &) ; echo listed"], Duration::from_secs(1)).unwrap_err();
        assert_eq!(e, "sh's output did not end");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    /// FL08's stand-in `claude` and `codex`: each logs its config home and
    /// arguments, fails in a home holding a `fail` file, and on an add or
    /// update writes the plugin at `version` as the agent would, so the next
    /// read finds it.
    #[cfg(unix)]
    fn fake_agents(dir: &Path, version: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let log = dir.join("agents.log");
        let claude = format!(
            r#"#!/bin/sh
d="${{CLAUDE_CONFIG_DIR:-/nowhere}}"
echo "claude $d $*" >> {log}
[ -f "$d/fail" ] && {{ echo "the marketplace could not be reached." >&2; exit 1; }}
case "$*" in "plugin install gruntas@gruntas"|"plugin update gruntas@gruntas")
  p="$d/plugins/cache/gruntas/gruntas/{version}"; mkdir -p "$p/.claude-plugin" "$p/hooks"
  echo '{{"name":"gruntas","version":"{version}","mcpServers":{{"gruntas":{{}}}}}}' > "$p/.claude-plugin/plugin.json"; echo '{{}}' > "$p/hooks/hooks.json"
  echo "{{\"plugins\":{{\"gruntas@gruntas\":[{{\"scope\":\"user\",\"installPath\":\"$p\"}}]}}}}" > "$d/plugins/installed_plugins.json";;
esac
"#,
            log = log.display()
        );
        let codex = format!(
            r#"#!/bin/sh
d="${{CODEX_HOME:-/nowhere}}"
echo "codex $d $*" >> {log}
[ -f "$d/fail" ] && {{ echo "the marketplace could not be reached." >&2; exit 1; }}
case "$*" in "plugin add gruntas@gruntas"|"plugin marketplace upgrade gruntas")
  p="$d/plugins/cache/gruntas/gruntas/{version}"; mkdir -p "$p/.codex-plugin"
  echo '{{"name":"gruntas","version":"{version}","hooks":"./hooks/codex.json","mcpServers":{{"gruntas":{{}}}}}}' > "$p/.codex-plugin/plugin.json"
  printf '[plugins."gruntas@gruntas"]\nenabled = true\n' > "$d/config.toml";;
esac
"#,
            log = log.display()
        );
        for (name, text) in [("claude", claude), ("codex", codex)] {
            std::fs::write(bin.join(name), text).unwrap();
            std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        bin
    }

    /// The offer over `homes` (agent, home), on a machine whose `HOME` is
    /// none of them: its lines, the questions asked, and the agents' log.
    #[cfg(unix)]
    fn offered(dir: &Path, homes: &[(super::super::plugin_state::Agent, &str)], latest: Option<&str>, answer: Option<bool>) -> (Vec<String>, Vec<String>, String) {
        let bin = dir.join("bin");
        let path = bin.display().to_string();
        let env = move |k: &str| match k {
            "PATH" => path.clone(),
            "HOME" => "/home/nobody-here".to_string(),
            _ => String::new(),
        };
        let rows: Vec<Row> = homes.iter().map(|(agent, h)| Row::read(*agent, &dir.join(h), if *h == "claude-work" { vec!["claude:work".into()] } else { vec![] })).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut io = super::super::Io { stdout: &mut out, stderr: &mut err, env: &env, tty: false, err_tty: false, stdin_tty: false };
        let mut ctx = Ctx { io: &mut io, f: Default::default(), format: crate::output::Format::Human, colour: false, filter: None };
        let mut asked = Vec::new();
        let mut ask = |_: &mut Ctx, q: &str| {
            asked.push(q.to_string());
            answer.unwrap_or(false)
        };
        let lines = offer_to(&mut ctx, &rows, latest, answer.map(|_| &mut ask as Ask));
        (lines, asked, std::fs::read_to_string(dir.join("agents.log")).unwrap_or_default())
    }

    #[cfg(unix)]
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gruntas-fl08-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for h in ["claude-own", "claude-work", "codex-own"] {
            std::fs::create_dir_all(dir.join(h)).unwrap();
        }
        dir
    }

    #[cfg(unix)]
    const THREE: [(super::super::plugin_state::Agent, &str); 3] =
        [(super::super::plugin_state::Agent::Claude, "claude-own"), (super::super::plugin_state::Agent::Claude, "claude-work"), (super::super::plugin_state::Agent::Codex, "codex-own")];

    #[cfg(unix)]
    #[test]
    fn fl08_first_run_installs_the_plugin_in_every_home_after_one_question_and_a_rerun_changes_nothing() {
        let dir = scratch("install");
        fake_agents(&dir, &super::super::plugin_state::Agent::Claude.ours());
        let (lines, asked, log) = offered(&dir, &THREE, None, Some(true));
        assert_eq!(asked, ["Install or update the gruntas plugin in 3 agent homes?"]);
        let d = dir.display();
        // Each agent's own commands, run against each home.
        assert_eq!(log.lines().collect::<Vec<_>>(), [
            format!("claude {d}/claude-own plugin marketplace add gruntas/gruntas"),
            format!("claude {d}/claude-own plugin install gruntas@gruntas"),
            format!("claude {d}/claude-work plugin marketplace add gruntas/gruntas"),
            format!("claude {d}/claude-work plugin install gruntas@gruntas"),
            format!("codex {d}/codex-own plugin marketplace add gruntas/gruntas"),
            format!("codex {d}/codex-own plugin add gruntas@gruntas"),
        ]);
        assert_eq!(lines[..3], [
            format!("Claude Code   {d}/claude-own: plugin installed"),
            format!("Claude Code   {d}/claude-work (claude:work): plugin installed"),
            format!("Codex         {d}/codex-own: plugin installed"),
        ]);
        assert!(lines[3].contains("type /hooks"), "Codex's hooks, said once: {lines:?}");
        assert_eq!(lines.len(), 4);
        // Again: everything is current, nothing is asked or run, and it says so.
        let (lines, asked, again) = offered(&dir, &THREE, None, Some(true));
        assert!(asked.is_empty() && again == log, "{asked:?}");
        assert!(lines.iter().all(|l| l.ends_with("plugin already current")) && lines.len() == 3, "{lines:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn fl08_a_failing_home_is_said_with_its_command_and_the_others_go_on() {
        let dir = scratch("fail");
        fake_agents(&dir, &super::super::plugin_state::Agent::Claude.ours());
        std::fs::write(dir.join("claude-own/fail"), "").unwrap();
        let (lines, _, _) = offered(&dir, &THREE, None, Some(true));
        let d = dir.display();
        assert_eq!(lines[0], format!("Claude Code   {d}/claude-own: failed, the marketplace could not be reached. Try: CLAUDE_CONFIG_DIR={d}/claude-own claude plugin marketplace add gruntas/gruntas && CLAUDE_CONFIG_DIR={d}/claude-own claude plugin install gruntas@gruntas"));
        assert!(lines[1].ends_with("(claude:work): plugin installed") && lines[2].ends_with("codex-own: plugin installed"), "{lines:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn fl08_with_nobody_to_ask_nothing_is_run_and_what_would_be_is_said() {
        let dir = scratch("unasked");
        fake_agents(&dir, "2026.1.1");
        let (lines, asked, log) = offered(&dir, &THREE, None, None);
        assert!(asked.is_empty() && log.is_empty(), "{log}");
        let d = dir.display();
        assert_eq!(lines[1], format!("Claude Code   {d}/claude-work (claude:work): would install the plugin · CLAUDE_CONFIG_DIR={d}/claude-work claude plugin marketplace add gruntas/gruntas && CLAUDE_CONFIG_DIR={d}/claude-work claude plugin install gruntas@gruntas"));
        assert!(lines[3].starts_with("Nothing was changed") && lines[4].contains("/hooks"), "{lines:?}");
        // Declined at the question: nothing is run either.
        let (lines, asked, log) = offered(&dir, &THREE, None, Some(false));
        assert!(asked.len() == 1 && log.is_empty(), "{log}");
        assert!(lines.iter().all(|l| l.contains(": left as it is. Later: ")), "{lines:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn fl08_upgrade_updates_a_home_on_an_older_plugin_and_leaves_a_current_one() {
        let dir = scratch("update");
        // Installed at 2026.1.1 everywhere, then the release moves on.
        fake_agents(&dir, "2026.1.1");
        offered(&dir, &THREE, None, Some(true));
        std::fs::remove_file(dir.join("agents.log")).unwrap();
        fake_agents(&dir, "2026.2.0");
        let (lines, asked, log) = offered(&dir, &THREE[..2], Some("2026.2.0"), Some(true));
        assert_eq!(asked, ["Install or update the gruntas plugin in 2 agent homes?"]);
        assert!(lines.iter().all(|l| l.ends_with("plugin updated")), "{lines:?}");
        assert!(log.contains("claude-own plugin marketplace update gruntas") && log.contains("claude-own plugin update gruntas@gruntas"), "{log}");
        let (lines, asked, _) = offered(&dir, &THREE[..2], Some("2026.2.0"), Some(true));
        assert!(asked.is_empty() && lines.iter().all(|l| l.ends_with("already current")), "{lines:?}");
        // A plugin the agent already moved past the release is left as it is.
        let (lines, asked, _) = offered(&dir, &THREE[..2], Some("2026.1.9"), Some(true));
        assert!(asked.is_empty() && lines.iter().all(|l| l.ends_with("already current")), "{lines:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

}
