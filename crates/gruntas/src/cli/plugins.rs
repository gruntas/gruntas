//! The gruntas plugin in each harness on this machine (D1, R-ONB-6, R-ONB-7,
//! R-ONB-23, and auto-upgrade's R-AUP-16): added, judged, updated and
//! removed through each vendor's own CLI, never by editing a harness's
//! files, and every call under a timeout (`gruntas_harness::plugins`, which
//! the daemon's swap and a rollback share). A release build takes the
//! plugins from its own signed release, in a directory gruntas keeps, and
//! switches a harness that still takes them from GitHub or npm; a source
//! build, which has no signed release, still takes them from there. Setup
//! records which plugins it added, so `gruntas setup remove` takes away
//! only those. With a person at the terminal, first run and `gruntas
//! upgrade` offer Claude Code's and Codex's plugin in every config home
//! gruntas knows, from that same source (FL08).

use super::Ctx;
use super::journey::{self, Event};
use super::plugin_state::{Row, State as PluginState};
use gruntas_harness::plugins::{Args, Budget, Here, LIST_TIMEOUT, NO_ANSWER, OUT_OF_TIME, Source};
pub(super) use gruntas_harness::plugins::{HARNESSES, Harness, Standing};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn note(what: &str) {
    journey::record(Event::Command(what));
}

fn here<'a>(ctx: &'a Ctx) -> Here<'a> {
    Here {
        env: ctx.io.env,
        note: &note,
        on: None,
    }
}

/// The gruntas home whose managed directory a release build's harnesses
/// take the plugins from; none for a source build, which has no signed
/// release (nor on a platform auto-upgrade never runs on).
fn local_home(ctx: &Ctx) -> Option<PathBuf> {
    if !cfg!(unix) || !super::upgrade::is_release(&super::running_version()) {
        return None;
    }
    gruntas_api::home::dir(ctx.io.env).ok()
}

/// The bundles of release `version` in place in `home`, from beside the
/// binaries or the signed release (`plugins::ensure`), waited for at most
/// `wait`: a download slower than that is given up on, its bytes never
/// placed, and the harnesses keep what they have. Whether it put them in
/// place now.
#[cfg(unix)]
fn ensure(ctx: &Ctx, home: &Path, version: &str, wait: Option<Duration>) -> Result<bool, String> {
    let wait = wait.ok_or(OUT_OF_TIME)?;
    let exe = gruntas_harness::daemon::own_exe()
        .and_then(|e| e.canonicalize())
        .map_err(|e| format!("could not find this binary: {e}"))?;
    let seams = super::upgrade::auto::seams(ctx.io.env);
    // Only the download is on a thread of its own: what it brings is placed
    // here, or not at all.
    let download = || {
        let (seams, version) = (seams.clone(), version.to_string());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(gruntas_harness::plugins::fetch(&seams, &version));
        });
        rx.recv_timeout(wait).unwrap_or_else(|_| {
            Err(format!(
                "this release's plugins did not download within {}s",
                wait.as_secs()
            ))
        })
    };
    gruntas_harness::plugins::ensure(
        home,
        exe.parent().unwrap_or(Path::new(".")),
        version,
        &download,
    )
}

#[cfg(not(unix))]
fn ensure(_: &Ctx, _: &Path, _: &str, _: Option<Duration>) -> Result<bool, String> {
    Err("gruntas keeps no plugins of its own here".into())
}

/// The longest setup waits on its release's plugins downloading, out of
/// the plugin step's budget (D10).
const DOWNLOAD_WAIT: Duration = Duration::from_secs(30);

/// How a person adds `h`'s plugin by hand, each command after `prefix`:
/// from this release's copy where it is in place; `gruntas setup` in a
/// release build where it is not yet, which puts it there; from GitHub or
/// npm in a source build.
pub(super) fn add_by_hand(ctx: &Ctx, h: &Harness, prefix: &str) -> String {
    Origin::of(ctx).by_hand(h, Act::Install, prefix)
}

/// Where `h`'s plugin stands, from the source this build takes it from.
pub(super) fn standing(ctx: &Ctx, h: &Harness) -> Standing {
    let home = local_home(ctx);
    h.standing(
        &here(ctx),
        home.as_deref().map_or(Source::Remote, Source::Local),
        LIST_TIMEOUT,
    )
}

/// One harness's line, and what setup did there.
pub(super) struct Outcome {
    pub harness: &'static Harness,
    pub result: super::setup::StepResult,
    pub line: String,
    pub fix: Option<String>,
}

/// Setup's plugin step (R-ONB-6, R-AUP-16): for each harness here lacking
/// the plugin, its CLI adds it; a release build's from the bundles of its
/// own release, put in place first, and a harness that takes it from
/// GitHub or npm is switched to them once. Only the harnesses of `bins`:
/// with a person at the terminal, Claude Code's and Codex's plugin is
/// offered in every config home instead (`offer`), after this put the
/// bundles in place. A failure is a line, never the end of setup.
pub(super) fn add(ctx: &Ctx, bins: &[&str]) -> Vec<Outcome> {
    use super::setup::StepResult;
    let budget = Budget::default();
    let here = here(ctx);
    let home = local_home(ctx);
    let from = home.as_deref().map_or(Source::Remote, Source::Local);
    // No bundles to point at: each harness's line says why, and none is
    // given GitHub or npm in their place. Bundles put in place now, as after
    // the installer replaced the binaries, are newer than the copy a
    // harness that has the plugin took.
    let ensured = home.as_deref().map(|home| {
        ensure(
            ctx,
            home,
            &super::running_version(),
            budget.left(DOWNLOAD_WAIT),
        )
    });
    let fresh = matches!(ensured, Some(Ok(true)));
    // An earlier release's bundles in place, this one's not to be had: said
    // beside each plugin that is current from them.
    let behind = match &ensured {
        Some(Err(why)) => format!(
            " (this release's copy is not here yet: {})",
            why.trim_end_matches('.')
        ),
        _ => String::new(),
    };
    let missing = match (ensured, home.as_deref()) {
        (Some(Err(why)), Some(home)) if gruntas_harness::plugins::placed(home).is_none() => {
            Some(why)
        }
        _ => None,
    };
    let mut outcomes = Vec::new();
    for h in HARNESSES.iter().filter(|h| bins.contains(&h.bin)) {
        let Some(bin) = h.found(ctx.io.env) else {
            continue;
        };
        let by_hand = h.by_hand(&h.add(from));
        let failed = |reason: &str| {
            let reason = reason.trim_end_matches('.');
            (
                StepResult::Failed,
                format!(
                    "Couldn't add the plugin to {}: {reason}. Try: {by_hand}",
                    h.name
                ),
                Some(by_hand.clone()),
            )
        };
        let standing = budget
            .left(LIST_TIMEOUT)
            .map(|t| h.standing(&here, from, t));
        let (result, line, fix) = match standing {
            None => failed(OUT_OF_TIME),
            // A plugin that works stays as it is, and is said to; any other
            // waits for the bundles.
            Some(Standing::Remote) if let Some(why) = &missing => (
                StepResult::Unchanged,
                format!(
                    "plugin current, from GitHub or npm: this release's copy is not here yet ({})",
                    why.trim_end_matches('.')
                ),
                None,
            ),
            Some(_) if let Some(why) = &missing => (
                StepResult::Failed,
                format!(
                    "Couldn't add the plugin to {}: {}. Try: gruntas setup",
                    h.name,
                    why.trim_end_matches('.')
                ),
                Some("gruntas setup".into()),
            ),
            Some(Standing::Current) if fresh => {
                let update = h.update(from);
                match budget.run_all(&here, &bin, h.bin, &update) {
                    Ok(()) => (
                        StepResult::Created,
                        format!(
                            "plugin updated to this release · new sessions pick it up{}",
                            approved(&budget, &here, &bin, h)
                        ),
                        None,
                    ),
                    Err((_, reason)) => {
                        let by_hand = h.by_hand(&update);
                        (
                            StepResult::Failed,
                            format!(
                                "Couldn't update the plugin in {}: {}. Try: {by_hand}",
                                h.name,
                                reason.trim_end_matches('.')
                            ),
                            Some(by_hand),
                        )
                    }
                }
            }
            Some(Standing::Current) => (
                StepResult::Unchanged,
                format!("plugin current{behind}"),
                None,
            ),
            Some(Standing::Unknown | Standing::NoHarness) => {
                failed(&format!("{} did not list its plugins", h.bin))
            }
            Some(Standing::Remote) => {
                let switch = h.switch(
                    home.as_deref()
                        .expect("only a local source finds a remote one"),
                );
                match budget.run_all(&here, &bin, h.bin, &switch) {
                    Ok(()) => (
                        StepResult::Created,
                        format!(
                            "plugin now from this release · new sessions pick it up{}",
                            approved(&budget, &here, &bin, h)
                        ),
                        None,
                    ),
                    Err((_, reason)) => {
                        let by_hand = h.by_hand(&switch);
                        (
                            StepResult::Failed,
                            format!(
                                "Couldn't move the plugin in {} to this release's copy: {}. Try: {by_hand}",
                                h.name,
                                reason.trim_end_matches('.')
                            ),
                            Some(by_hand),
                        )
                    }
                }
            }
            Some(Standing::Missing) => {
                match run_add(&budget, &here, &bin, h, &h.add(from), home.is_some()) {
                    Ok(()) => {
                        record(ctx, h.bin, true);
                        (
                            StepResult::Created,
                            format!("{}{}", h.added, approved(&budget, &here, &bin, h)),
                            None,
                        )
                    }
                    Err(reason) => failed(&reason),
                }
            }
        };
        outcomes.push(Outcome {
            harness: h,
            result,
            line,
            fix,
        });
    }
    outcomes
}

/// What a Codex line says once its plugin was installed or updated and its
/// hooks were approved (R-T3-17), or why not, with `/hooks` as the way;
/// nothing for another harness.
fn approved(budget: &Budget, here: &Here, bin: &Path, h: &Harness) -> String {
    if h.bin != "codex" {
        return String::new();
    }
    match budget
        .left(LIST_TIMEOUT)
        .ok_or(OUT_OF_TIME.to_string())
        .and_then(|t| gruntas_harness::plugins::trust_codex_hooks(here, bin, t))
    {
        Ok(()) => " · hooks approved".into(),
        Err(_) => " · hooks not approved: type /hooks in Codex".into(),
    }
}

/// `gruntas upgrade`'s plugin lines (R-ONB-7, R-AUP-16, FL08), now that
/// release `version`'s binaries are in place: a release build puts that
/// release's bundles in place first. Claude Code's and Codex's plugin is
/// then offered in each of their config homes (`offer`), and pi's updated
/// where it has it: a release build's from the bundles, switching one that
/// still takes it from npm (`plugins::refresh`). One update each, within
/// one budget.
pub(super) fn update(ctx: &mut Ctx, version: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let home = local_home(ctx);
    if let Some(home) = &home
        && let Err(why) = ensure(ctx, home, version, Some(DOWNLOAD_WAIT))
    {
        lines.push(format!(
            "Plugins not updated: {}",
            why.trim_end_matches('.')
        ));
    }
    lines.extend(offer(ctx, Some(version)));
    if let Some(home) = &home {
        lines.extend(gruntas_harness::plugins::refresh_some(
            &here(ctx),
            home,
            &["pi"],
        ));
        return lines;
    }
    let budget = Budget::default();
    let here = here(ctx);
    for h in HARNESSES.iter().filter(|h| h.bin == "pi") {
        let Some(bin) = h.found(ctx.io.env) else {
            continue;
        };
        let update = h.update(Source::Remote);
        let Some(t) = budget.left(LIST_TIMEOUT) else {
            lines.push(format!(
                "Couldn't update the plugin in {}, if it has it: {OUT_OF_TIME}. Try: {}",
                h.name,
                h.by_hand(&update)
            ));
            continue;
        };
        if h.standing(&here, Source::Remote, t) != Standing::Current {
            continue;
        }
        lines.push(match budget.run_all(&here, &bin, h.bin, &update) {
            Ok(()) => format!("{}: plugin updated", h.name),
            Err((args, reason)) => format!(
                "Couldn't update the plugin in {}: {}. Try: {} {}",
                h.name,
                reason.trim_end_matches('.'),
                h.bin,
                args.join(" ")
            ),
        });
    }
    lines
}

/// What a config home's plugin needs to be this build's (FL06's fix, FL08's
/// offer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    Install,
    /// Updated from the source it already takes it from.
    Update,
    /// Moved to this build's source and updated there: a plugin a release
    /// build finds still taken from GitHub or npm, or one whose source is
    /// not known (the switch also refreshes one already local).
    Switch,
    Current,
    /// Something else sits where the plugin goes: left alone.
    Foreign,
}

/// Where this build's harnesses take the plugin from (R-AUP-16): a release
/// build's own copy in gruntas's home, a source build's GitHub and npm.
pub(super) struct Origin {
    /// The gruntas home whose managed directory holds the copy; none for a
    /// source build.
    pub home: Option<PathBuf>,
}

impl Origin {
    pub fn of(ctx: &Ctx) -> Origin {
        Origin {
            home: local_home(ctx),
        }
    }

    pub fn source(&self) -> Source<'_> {
        self.home.as_deref().map_or(Source::Remote, Source::Local)
    }

    /// Whether there is a copy to point a harness at: a release build's
    /// once setup or an upgrade put it in place.
    pub fn ready(&self) -> bool {
        self.home
            .as_deref()
            .is_none_or(|h| gruntas_harness::plugins::placed(h).is_some())
    }

    /// The release whose copy is in place, the version a plugin from it has.
    fn placed(&self) -> Option<String> {
        self.home
            .as_deref()
            .and_then(gruntas_harness::plugins::placed)
    }

    /// The commands that do `act` to `h`'s plugin, from this source.
    pub fn commands(&self, h: &Harness, act: Act) -> Vec<Args> {
        let from = self.source();
        match act {
            Act::Install => h.add(from),
            Act::Update => h.update(from),
            Act::Switch => self
                .home
                .as_deref()
                .map_or_else(|| h.update(from), |home| h.switch(home)),
            Act::Foreign => [vec![h.remove(from, Standing::Current)], h.add(from)].concat(),
            Act::Current => Vec::new(),
        }
    }

    /// The same as a person runs them, each after `prefix` (a config home's
    /// `VAR=dir `): `gruntas setup` while a release build's copy is not in
    /// place yet, which puts it there.
    pub fn by_hand(&self, h: &Harness, act: Act, prefix: &str) -> String {
        if !self.ready() {
            return "gruntas setup".into();
        }
        h.by_hand_with(&self.commands(h, act), prefix)
    }
}

/// `add`, commands that add `h`'s plugin, run in order within `budget`. A
/// local source's strictly: one refused is never followed by a plugin
/// taken from whatever source is there. GitHub's marketplace may be there
/// already, which some CLIs refuse: the last command, the plugin's own, is
/// the one that says whether it was added, and one that ran out of time
/// ends the harness's turn.
fn run_add(
    budget: &Budget,
    here: &Here,
    bin: &Path,
    h: &Harness,
    add: &[Args],
    local: bool,
) -> Result<(), String> {
    if local {
        return budget.run_all(here, bin, h.bin, add).map_err(|(_, e)| e);
    }
    let (last, before) = add.split_last().expect("a harness has an add command");
    let step = |args: &Args| {
        budget
            .run_all(here, bin, h.bin, std::slice::from_ref(args))
            .map_err(|(_, e)| e)
    };
    let stuck = before.iter().find_map(|args| {
        step(args)
            .err()
            .filter(|e| e.contains(NO_ANSWER) || e == OUT_OF_TIME)
    });
    stuck.map_or_else(|| step(last), Err)
}

/// What a home needs: the plugin added when missing; moved when a release
/// build's harness still takes it from GitHub or npm (`standing`, its own
/// list run against the home); updated when it is older than `target`;
/// else nothing: one the agent already moved past it is left as it is.
fn act(row: &Row, target: &str, standing: Option<Standing>) -> Act {
    match (row.plugin, row.version.as_deref()) {
        (PluginState::Missing, _) => Act::Install,
        (PluginState::Foreign, _) => Act::Foreign,
        _ if standing == Some(Standing::Remote) => Act::Switch,
        (_, Some(v)) if super::upgrade::version_less(v, target) => {
            if standing == Some(Standing::Current) {
                Act::Update
            } else {
                Act::Switch
            }
        }
        _ => Act::Current,
    }
}

/// First run's and `gruntas upgrade`'s plugin step (FL08): the gruntas
/// plugin installed or updated in every Claude Code and Codex config home
/// gruntas knows, through each agent's own CLI run against that home, from
/// the source this build takes it from (a release build's own copy, put in
/// place by the caller, R-AUP-16), after one question whose default is yes.
/// With nobody to ask, it says what it would do and does nothing. Answers
/// one line per home, and Codex's `/hooks` once.
pub(super) fn offer(ctx: &mut Ctx, latest: Option<&str>) -> Vec<String> {
    let rows = super::plugin_state::rows(ctx);
    let origin = Origin::of(ctx);
    if super::interactive(ctx) && ctx.io.stdin_tty {
        let ask = |ctx: &mut Ctx, q: &str| {
            super::input::confirm(
                ctx,
                &crate::output::problem::Question::yes_no("plugins", q).default("y"),
                None,
            )
            .unwrap_or(false)
        };
        offer_to(ctx, &origin, &rows, latest, Some(&mut { ask }))
    } else {
        offer_to(ctx, &origin, &rows, latest, None)
    }
}

/// Setup's plugin step with a person at the terminal (W1 D10): the plugin
/// installed or updated in every Claude Code and Codex config home gruntas
/// knows, without asking, one line a home.
pub(super) fn install(ctx: &mut Ctx) -> Vec<String> {
    let rows = super::plugin_state::rows(ctx);
    let origin = Origin::of(ctx);
    offer_asking(
        ctx,
        &origin,
        &rows,
        None,
        Some(&mut |_: &mut Ctx, _: &str| true),
        false,
    )
}

type Ask<'a> = &'a mut dyn FnMut(&mut Ctx, &str) -> bool;

fn offer_to(
    ctx: &mut Ctx,
    origin: &Origin,
    rows: &[Row],
    latest: Option<&str>,
    ask: Option<Ask>,
) -> Vec<String> {
    offer_asking(ctx, origin, rows, latest, ask, true)
}

/// `offer_to`; `asking` false to act without the question or the homes'
/// standing before it, as setup does (W1 D10).
fn offer_asking(
    ctx: &mut Ctx,
    origin: &Origin,
    rows: &[Row],
    latest: Option<&str>,
    ask: Option<Ask>,
    asking: bool,
) -> Vec<String> {
    let user_home = ctx.env("HOME");
    let env = ctx.io.env;
    let place = |row: &Row| {
        let home = row
            .home
            .strip_prefix(&user_home)
            .ok()
            .filter(|_| !user_home.is_empty())
            .map_or_else(
                || row.home.display().to_string(),
                |rest| format!("~/{}", rest.display()),
            );
        let accounts = if row.accounts.is_empty() {
            String::new()
        } else {
            format!(" ({})", row.accounts.join(", "))
        };
        format!("{:<13} {home}{accounts}", row.agent.harness().name)
    };
    let command = |row: &Row, act: Act| {
        let on = row
            .on(&user_home, env)
            .map_or_else(String::new, |(var, home)| {
                format!("{var}={} ", gruntas_harness::worktree::manage::quote(home))
            });
        origin.by_hand(row.agent.harness(), act, &on)
    };
    // A release build's copy is the version to be on; and its harness
    // whose plugin is there may still take it from GitHub or npm, which
    // only its own list says.
    let target = origin.placed().or(latest.map(str::to_string));
    let budget = Budget::default();
    let acts: Vec<Act> = rows
        .iter()
        .map(|row| {
            let present = !matches!(row.plugin, PluginState::Missing | PluginState::Foreign);
            let standing = (present && origin.home.is_some() && origin.ready())
                .then(|| budget.left(LIST_TIMEOUT))
                .flatten()
                .map(|t| {
                    row.agent.harness().standing(
                        &Here {
                            env,
                            note: &note,
                            on: row.on(&user_home, env),
                        },
                        origin.source(),
                        t,
                    )
                });
            act(
                row,
                target.as_deref().unwrap_or(&row.agent.ours()),
                standing,
            )
        })
        .collect();
    let to_do = acts
        .iter()
        .filter(|a| matches!(a, Act::Install | Act::Update | Act::Switch))
        .count();
    let mut lines = Vec::new();
    let leave = |row: &Row, act: Act| match act {
        Act::Foreign => format!(
            "{}: left alone, something else is installed as gruntas@gruntas. To replace it: {}",
            place(row),
            command(row, act)
        ),
        _ => format!("{}: plugin already current", place(row)),
    };
    let mut approvals = vec![false; rows.len()];
    let codex = |acts: &[Act], approved: &[bool]| {
        rows.iter().zip(acts).zip(approved).any(|((r, a), ok)| {
            !ok && r.agent.harness().bin == "codex"
                && (matches!(a, Act::Install | Act::Update | Act::Switch)
                    || r.hooks == PluginState::Untrusted)
        })
    };
    let trust = "Codex runs the plugin's hooks only once you trust them: start codex (with CODEX_HOME=<home> for an account's home), type /hooks and trust the gruntas hooks.";
    let would = |act: &Act| {
        if *act == Act::Install {
            "install"
        } else {
            "update"
        }
    };
    if !origin.ready() {
        // A release build whose own copy could not be put in place: none
        // is taken from GitHub or npm in its place.
        for (row, act) in rows.iter().zip(&acts) {
            lines.push(match act {
                Act::Install | Act::Update | Act::Switch => format!("{}: could not {} the plugin, this release's copy of it is not here yet. Try: gruntas setup", place(row), would(act)),
                _ => leave(row, *act),
            });
        }
        return lines;
    }
    let Some(ask) = ask.filter(|_| to_do > 0) else {
        // Nothing to do, or nobody to ask: each home as it stands, and what
        // would be run.
        for (row, act) in rows.iter().zip(&acts) {
            lines.push(match act {
                Act::Install | Act::Update | Act::Switch => format!(
                    "{}: would {} the plugin · {}",
                    place(row),
                    would(act),
                    command(row, *act)
                ),
                _ => leave(row, *act),
            });
        }
        if to_do > 0 {
            lines.push(
                "Nothing was changed: run gruntas at a terminal to do this, or each command above."
                    .into(),
            );
        }
        if codex(&acts, &approvals) {
            lines.push(trust.into());
        }
        return lines;
    };
    // Setup installs without asking (W1 D10): the homes' standing is
    // said only where a question follows it.
    if asking {
        let _ = writeln!(ctx.io.stderr, "\nThe gruntas plugin");
    }
    for (row, act) in rows.iter().zip(&acts).filter(|_| asking) {
        let said = match act {
            Act::Install => "missing",
            Act::Update | Act::Switch => "outdated",
            Act::Current => "current",
            Act::Foreign => "something else",
        };
        let _ = writeln!(ctx.io.stderr, "  {}: {said}", place(row));
    }
    let homes = if to_do == 1 {
        "1 agent home".to_string()
    } else {
        format!("{to_do} agent homes")
    };
    if asking
        && !ask(
            ctx,
            &format!("Install or update the gruntas plugin in {homes}?"),
        )
    {
        for (row, act) in rows
            .iter()
            .zip(&acts)
            .filter(|(_, a)| matches!(a, Act::Install | Act::Update | Act::Switch))
        {
            lines.push(format!(
                "{}: left as it is. Later: {}",
                place(row),
                command(row, *act)
            ));
        }
        return lines;
    }
    let budget = Budget::default();
    let mut done = acts.clone();
    for (i, (row, act)) in rows.iter().zip(&acts).enumerate() {
        if !matches!(act, Act::Install | Act::Update | Act::Switch) {
            lines.push(leave(row, *act));
            continue;
        }
        let h = row.agent.harness();
        let on = row.on(&user_home, env);
        let here = Here {
            env,
            note: &note,
            on,
        };
        let commands = origin.commands(h, *act);
        let result = match h.found(env) {
            None => Err(format!("{} is not on the PATH", h.bin)),
            Some(bin) if *act == Act::Install => {
                run_add(&budget, &here, &bin, h, &commands, origin.home.is_some())
            }
            Some(bin) => budget
                .run_all(&here, &bin, h.bin, &commands)
                .map_err(|(_, e)| e),
        };
        let said = match (&result, h.found(env)) {
            (Ok(()), Some(bin)) => approved(&budget, &here, &bin, h),
            _ => String::new(),
        };
        approvals[i] = said.contains("hooks approved");
        lines.push(match result {
            Ok(()) if *act == Act::Install => {
                if on.is_none() {
                    record(ctx, h.bin, true);
                }
                format!("{}: plugin installed{said}", place(row))
            }
            Ok(()) => format!("{}: plugin updated{said}", place(row)),
            Err(reason) => {
                done[i] = Act::Current;
                format!(
                    "{}: failed, {}. Try: {}",
                    place(row),
                    reason.trim_end_matches('.'),
                    command(row, *act)
                )
            }
        });
    }
    if codex(&done, &approvals) {
        lines.push(trust.into());
    }
    lines
}

/// `gruntas setup remove`'s plugin lines: each plugin setup added, taken
/// out again through the harness's CLI, within one budget, from wherever
/// it now takes the plugin from.
pub(super) fn remove(ctx: &Ctx) -> Vec<String> {
    let budget = Budget::default();
    let here = here(ctx);
    let home = local_home(ctx);
    let from = home.as_deref().map_or(Source::Remote, Source::Local);
    let mut lines = Vec::new();
    for h in HARNESSES
        .iter()
        .filter(|h| installed_by_setup(ctx, &format!("plugin:{}", h.bin)))
    {
        let couldnt = |reason: &str, remove: &Args| {
            format!(
                "Couldn't remove the plugin from {}: {}. Try: {} {}",
                h.name,
                reason.trim_end_matches('.'),
                h.bin,
                remove.join(" ")
            )
        };
        // Forgotten only once its own list says it is gone; a harness not
        // here now, or not answering, keeps its record for the next remove.
        let Some(bin) = h.found(ctx.io.env) else {
            continue;
        };
        let standing = match budget
            .left(LIST_TIMEOUT)
            .map(|t| h.standing(&here, from, t))
        {
            None => {
                lines.push(couldnt(OUT_OF_TIME, &h.remove(from, Standing::Current)));
                continue;
            }
            Some(s @ (Standing::Current | Standing::Remote)) => s,
            Some(Standing::Missing) => {
                record(ctx, h.bin, false);
                continue;
            }
            Some(Standing::Unknown | Standing::NoHarness) => {
                lines.push(couldnt(
                    &format!("{} did not list its plugins", h.bin),
                    &h.remove(from, Standing::Current),
                ));
                continue;
            }
        };
        let remove = h.remove(from, standing);
        lines.push(
            match budget.run_all(&here, &bin, h.bin, std::slice::from_ref(&remove)) {
                Ok(()) => {
                    record(ctx, h.bin, false);
                    format!("{:<13} plugin removed", h.name)
                }
                Err((_, reason)) => couldnt(&reason, &remove),
            },
        );
    }
    lines
}

/// Where setup keeps what it installed (`plugin:<harness>`, `server`), so
/// `remove` takes only that away.
fn record_path(ctx: &Ctx) -> Option<PathBuf> {
    gruntas_api::home::dir(ctx.io.env)
        .ok()
        .map(|d| d.join("setup-installed.json"))
}

fn installed(ctx: &Ctx) -> Vec<String> {
    let read: Option<serde_json::Value> = record_path(ctx)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok());
    read.and_then(|v| v["installed"].as_array().cloned())
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect()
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
    let _ = std::fs::write(
        &path,
        format!("{:#}\n", serde_json::json!({ "installed": items })),
    );
}

fn record(ctx: &Ctx, bin: &str, added: bool) {
    note_installed(ctx, &format!("plugin:{bin}"), added);
}

#[cfg(test)]
mod tests {
    use super::super::plugin_state::Agent;
    use super::*;

    /// FL08's stand-in `claude` and `codex`: each logs its config home and
    /// arguments, fails in a home holding a `fail` file, keeps the source
    /// its marketplace was last added from in `source` (GitHub's when it
    /// was never added here), lists the plugin with that source as Claude
    /// Code and Codex do, and on an add or update writes the plugin at
    /// `version` as the agent would, so the next read finds it.
    #[cfg(unix)]
    fn fake_agents(dir: &Path, version: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let log = dir.join("agents.log");
        let common = |var: &str, name: &str| {
            format!(
                r#"#!/bin/sh
d="${{{var}:-/nowhere}}"
echo "{name} $d $*" >> {log}
[ -f "$d/fail" ] && {{ echo "the marketplace could not be reached." >&2; exit 1; }}
case "$*" in
  "plugin marketplace add "*) echo "$4" > "$d/source";;
  "plugin list") [ -f "$d/installed" ] && printf 'gruntas@gruntas\n    Read from: %s\n' "$(cat "$d/source" 2>/dev/null || echo gruntas/gruntas)";;
esac
"#,
                log = log.display()
            )
        };
        let claude = common("CLAUDE_CONFIG_DIR", "claude")
            + &format!(
                r#"case "$*" in "plugin install gruntas@gruntas"|"plugin update gruntas@gruntas")
  touch "$d/installed"
  p="$d/plugins/cache/gruntas/gruntas/{version}"; mkdir -p "$p/.claude-plugin" "$p/hooks"
  echo '{{"name":"gruntas","version":"{version}","mcpServers":{{"gruntas":{{}}}}}}' > "$p/.claude-plugin/plugin.json"; echo '{{}}' > "$p/hooks/hooks.json"
  echo "{{\"plugins\":{{\"gruntas@gruntas\":[{{\"scope\":\"user\",\"installPath\":\"$p\"}}]}}}}" > "$d/plugins/installed_plugins.json";;
esac
"#
            );
        let codex = common("CODEX_HOME", "codex")
            + &format!(
                r#"hook() {{ echo "{{\"key\":\"$1\",\"pluginId\":$2,\"source\":\"$3\",\"enabled\":$4,\"trustStatus\":\"$5\",\"currentHash\":\"sha256:$1\",\"command\":\"gruntas hook codex\"}}"; }}
case "$*" in "plugin add gruntas@gruntas"|"plugin marketplace upgrade gruntas")
  touch "$d/installed"
  p="$d/plugins/cache/gruntas/gruntas/{version}"; mkdir -p "$p/.codex-plugin"
  echo '{{"name":"gruntas","version":"{version}","hooks":"./hooks/codex.json","mcpServers":{{"gruntas":{{}}}}}}' > "$p/.codex-plugin/plugin.json"
  printf '[plugins."gruntas@gruntas"]\nenabled = true\n' > "$d/config.toml";;
esac
# What hooks/list reports: gruntas's hooks a (new) and b (changed by the
# update), c that the person disabled; then, with gruntas's name and
# command, another plugin's and the person's own. With `nolist` there,
# none of them; with `noserver`, no app-server at all.
if [ "$1" = app-server ]; then
  [ -f "$d/noserver" ] && exit 1
  while read -r line; do
    id=$(echo "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
    case "$line" in
      *'"method":"initialize"'*) echo "{{\"id\":$id,\"result\":{{}}}}";;
      *'"method":"hooks/list"'*) [ -f "$d/nolist" ] && h= || h="$(hook a '"gruntas@gruntas"' plugin true untrusted),$(hook b '"gruntas@gruntas"' plugin true modified),$(hook c '"gruntas@gruntas"' plugin false untrusted),$(hook gruntas@gruntas:d '"gruntas@gruntas-tools"' plugin true untrusted),$(hook e '"gruntas@gruntas"' user true untrusted)"
        echo "{{\"id\":$id,\"result\":{{\"data\":[{{\"hooks\":[$h]}}]}}}}";;
      *'"method":"config/value/write"'*) echo "write $d $line" >> {log}; echo "{{\"id\":$id,\"result\":{{}}}}";;
    esac
  done
  exit 0
fi
"#,
                log = log.display()
            );
        for (name, text) in [("claude", claude), ("codex", codex)] {
            std::fs::write(bin.join(name), text).unwrap();
            std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
        bin
    }

    /// The offer over `homes` (agent, home) from `origin`, on a machine
    /// whose `HOME` is none of them: its lines, the questions asked, and
    /// the agents' log.
    #[cfg(unix)]
    fn offered(
        dir: &Path,
        origin: &Origin,
        homes: &[(Agent, &str)],
        latest: Option<&str>,
        answer: Option<bool>,
    ) -> (Vec<String>, Vec<String>, String) {
        let bin = dir.join("bin");
        let path = bin.display().to_string();
        let env = move |k: &str| match k {
            "PATH" => path.clone(),
            "HOME" => "/home/nobody-here".to_string(),
            _ => String::new(),
        };
        let rows: Vec<Row> = homes
            .iter()
            .map(|(agent, h)| {
                Row::read(
                    *agent,
                    &dir.join(h),
                    if *h == "claude-work" {
                        vec!["claude:work".into()]
                    } else {
                        vec![]
                    },
                )
            })
            .collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut io = super::super::Io {
            stdout: &mut out,
            stderr: &mut err,
            env: &env,
            tty: false,
            err_tty: false,
            stdin_tty: false,
        };
        let mut ctx = Ctx {
            io: &mut io,
            f: Default::default(),
            format: crate::output::Format::Human,
            colour: false,
            filter: None,
        };
        let mut asked = Vec::new();
        let mut ask = |_: &mut Ctx, q: &str| {
            asked.push(q.to_string());
            answer.unwrap_or(false)
        };
        let lines = offer_to(
            &mut ctx,
            origin,
            &rows,
            latest,
            answer.map(|_| &mut ask as Ask),
        );
        (
            lines,
            asked,
            std::fs::read_to_string(dir.join("agents.log")).unwrap_or_default(),
        )
    }

    #[cfg(unix)]
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gruntas-fl08-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for h in ["claude-own", "claude-work", "codex-own"] {
            std::fs::create_dir_all(dir.join(h)).unwrap();
        }
        dir.canonicalize().unwrap()
    }

    /// A source build's: GitHub's marketplace.
    const REMOTE: Origin = Origin { home: None };

    /// A release build's, its own copy of release `version` in place in
    /// `dir`'s gruntas home.
    #[cfg(unix)]
    fn local(dir: &Path, version: &str) -> Origin {
        let home = dir.join("gruntas-home");
        let current = gruntas_harness::plugins::current(&home);
        for b in ["claude-code", "codex", "pi"] {
            std::fs::create_dir_all(current.join(b)).unwrap();
        }
        std::fs::write(
            current.join(".bundle.json"),
            format!("{{\"version\":\"{version}\"}}"),
        )
        .unwrap();
        Origin { home: Some(home) }
    }

    #[cfg(unix)]
    const THREE: [(Agent, &str); 3] = [
        (Agent::Claude, "claude-own"),
        (Agent::Claude, "claude-work"),
        (Agent::Codex, "codex-own"),
    ];

    #[cfg(unix)]
    #[test]
    fn fl08_first_run_installs_the_plugin_in_every_home_after_one_question_and_a_rerun_changes_nothing()
     {
        let dir = scratch("install");
        fake_agents(&dir, &Agent::Claude.ours());
        let (lines, asked, log) = offered(&dir, &REMOTE, &THREE, None, Some(true));
        assert_eq!(
            asked,
            ["Install or update the gruntas plugin in 3 agent homes?"]
        );
        let d = dir.display();
        // Each agent's own commands, run against each home.
        assert_eq!(
            log.lines().collect::<Vec<_>>(),
            [
                format!("claude {d}/claude-own plugin marketplace add gruntas/gruntas"),
                format!("claude {d}/claude-own plugin install gruntas@gruntas"),
                format!("claude {d}/claude-work plugin marketplace add gruntas/gruntas"),
                format!("claude {d}/claude-work plugin install gruntas@gruntas"),
                format!("codex {d}/codex-own plugin marketplace add gruntas/gruntas"),
                format!("codex {d}/codex-own plugin add gruntas@gruntas"),
                // R-T3-17: only the gruntas plugin's enabled hooks, by id: not the
                // one the person disabled, nor another plugin's or the person's
                // own with gruntas's name and command.
                format!("codex {d}/codex-own app-server --listen stdio://"),
                format!(
                    r#"write {d}/codex-own {{"id":3,"method":"config/value/write","params":{{"keyPath":"hooks.state","mergeStrategy":"upsert","value":{{"a":{{"trusted_hash":"sha256:a"}},"b":{{"trusted_hash":"sha256:b"}}}}}}}}"#
                ),
            ]
        );
        assert_eq!(
            lines,
            [
                format!("Claude Code   {d}/claude-own: plugin installed"),
                format!("Claude Code   {d}/claude-work (claude:work): plugin installed"),
                format!("Codex         {d}/codex-own: plugin installed · hooks approved"),
            ]
        );
        // Again: everything is current, nothing is asked or run, and it says so.
        let (lines, asked, again) = offered(&dir, &REMOTE, &THREE, None, Some(true));
        assert!(asked.is_empty() && again == log, "{asked:?}");
        assert!(
            lines.iter().all(|l| l.ends_with("plugin already current")) && lines.len() == 3,
            "{lines:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R-AUP-16 with FL08: a release build installs the plugin in every
    /// home from its own copy, never GitHub's; a home whose plugin is still
    /// GitHub's is moved to the copy once; and then nothing changes.
    #[cfg(unix)]
    #[test]
    fn fl08_a_release_build_offers_its_own_copy_and_moves_a_home_off_github_once() {
        let dir = scratch("local");
        let origin = local(&dir, "2099.1.2");
        fake_agents(&dir, "2099.1.2");
        let at = |b: &str| {
            gruntas_harness::plugins::current(origin.home.as_deref().unwrap())
                .join(b)
                .display()
                .to_string()
        };
        // claude-work has the plugin already, at this release, from GitHub.
        offered(&dir, &REMOTE, &THREE[1..2], Some("2099.1.2"), Some(true));
        std::fs::remove_file(dir.join("agents.log")).unwrap();
        let (lines, asked, log) = offered(&dir, &origin, &THREE, None, Some(true));
        assert_eq!(
            asked,
            ["Install or update the gruntas plugin in 3 agent homes?"]
        );
        let d = dir.display();
        let changes: Vec<&str> = log
            .lines()
            .filter(|l| {
                !l.ends_with(" plugin list")
                    && !l.contains("app-server")
                    && !l.starts_with("write ")
            })
            .collect();
        assert_eq!(
            changes,
            [
                format!(
                    "claude {d}/claude-own plugin marketplace add {}",
                    at("claude-code")
                ),
                format!("claude {d}/claude-own plugin install gruntas@gruntas"),
                format!(
                    "claude {d}/claude-work plugin marketplace add {}",
                    at("claude-code")
                ),
                format!("claude {d}/claude-work plugin marketplace update gruntas"),
                format!("claude {d}/claude-work plugin update gruntas@gruntas"),
                format!("codex {d}/codex-own plugin marketplace remove gruntas"),
                format!("codex {d}/codex-own plugin marketplace add {}", at("codex")),
                format!("codex {d}/codex-own plugin add gruntas@gruntas"),
            ]
        );
        assert!(
            !log.contains("gruntas/gruntas"),
            "nothing from GitHub: {log}"
        );
        assert_eq!(
            lines[..3],
            [
                format!("Claude Code   {d}/claude-own: plugin installed"),
                format!("Claude Code   {d}/claude-work (claude:work): plugin updated"),
                format!("Codex         {d}/codex-own: plugin installed · hooks approved"),
            ]
        );
        // Again: every home on the copy, so nothing is asked or changed.
        std::fs::remove_file(dir.join("agents.log")).unwrap();
        let (lines, asked, log) = offered(&dir, &origin, &THREE, None, Some(true));
        assert!(
            asked.is_empty() && log.lines().all(|l| l.ends_with(" plugin list")),
            "{log}"
        );
        assert!(
            lines.iter().all(|l| l.ends_with("plugin already current")) && lines.len() == 3,
            "{lines:?}"
        );
        // The next release's copy in place: an update from it, said by hand
        // as the same commands, nothing run without a person.
        let origin = local(&dir, "2099.1.3");
        let (lines, _, _) = offered(&dir, &origin, &THREE[..1], None, None);
        assert_eq!(
            lines[0],
            format!(
                "Claude Code   {d}/claude-own: would update the plugin · CLAUDE_CONFIG_DIR={d}/claude-own claude plugin marketplace update gruntas && CLAUDE_CONFIG_DIR={d}/claude-own claude plugin update gruntas@gruntas"
            )
        );
        // A release build whose copy is not in place sends no one to GitHub.
        let none = Origin {
            home: Some(dir.join("no-gruntas-home")),
        };
        let (lines, asked, _) = offered(
            &dir,
            &none,
            &[(Agent::Claude, "claude-new")],
            None,
            Some(true),
        );
        assert!(asked.is_empty(), "{asked:?}");
        assert_eq!(
            lines,
            [format!(
                "Claude Code   {d}/claude-new: could not install the plugin, this release's copy of it is not here yet. Try: gruntas setup"
            )]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R-T3-17: a Codex that cannot be asked, or that lists none of the
    /// gruntas plugin's hooks, has approved nothing: the line says so, with
    /// `/hooks` as the way, nothing is written, and the plugin is installed
    /// all the same.
    #[cfg(unix)]
    #[test]
    fn a_codex_that_cannot_approve_the_hooks_says_so_with_hooks_as_the_way() {
        for why in ["noserver", "nolist"] {
            let dir = scratch(why);
            fake_agents(&dir, &Agent::Claude.ours());
            std::fs::write(dir.join("codex-own").join(why), "").unwrap();
            let (lines, _, log) = offered(&dir, &REMOTE, &THREE[2..], None, Some(true));
            let d = dir.display();
            assert_eq!(
                lines[0],
                format!(
                    "Codex         {d}/codex-own: plugin installed · hooks not approved: type /hooks in Codex"
                ),
                "{why}"
            );
            assert!(
                lines[1].contains("type /hooks") && lines.len() == 2,
                "{why}: {lines:?}"
            );
            assert!(
                log.contains("plugin add gruntas@gruntas") && !log.contains("write "),
                "{why}: {log}"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[cfg(unix)]
    #[test]
    fn fl08_a_failing_home_is_said_with_its_command_and_the_others_go_on() {
        let dir = scratch("fail");
        fake_agents(&dir, &Agent::Claude.ours());
        std::fs::write(dir.join("claude-own/fail"), "").unwrap();
        let (lines, _, _) = offered(&dir, &REMOTE, &THREE, None, Some(true));
        let d = dir.display();
        assert_eq!(
            lines[0],
            format!(
                "Claude Code   {d}/claude-own: failed, the marketplace could not be reached. Try: CLAUDE_CONFIG_DIR={d}/claude-own claude plugin marketplace add gruntas/gruntas && CLAUDE_CONFIG_DIR={d}/claude-own claude plugin install gruntas@gruntas"
            )
        );
        assert!(
            lines[1].ends_with("(claude:work): plugin installed")
                && lines[2].ends_with("codex-own: plugin installed · hooks approved"),
            "{lines:?}"
        );
        // From a release build's copy, the command said is the copy's.
        let origin = local(&dir, &Agent::Claude.ours());
        let (lines, _, _) = offered(&dir, &origin, &THREE[..1], None, Some(true));
        let at =
            gruntas_harness::plugins::current(origin.home.as_deref().unwrap()).join("claude-code");
        assert_eq!(
            lines[0],
            format!(
                "Claude Code   {d}/claude-own: failed, the marketplace could not be reached. Try: CLAUDE_CONFIG_DIR={d}/claude-own claude plugin marketplace add {} && CLAUDE_CONFIG_DIR={d}/claude-own claude plugin install gruntas@gruntas",
                at.display()
            )
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn fl08_with_nobody_to_ask_nothing_is_run_and_what_would_be_is_said() {
        let dir = scratch("unasked");
        fake_agents(&dir, "2026.1.1");
        let (lines, asked, log) = offered(&dir, &REMOTE, &THREE, None, None);
        assert!(asked.is_empty() && log.is_empty(), "{log}");
        let d = dir.display();
        assert_eq!(
            lines[1],
            format!(
                "Claude Code   {d}/claude-work (claude:work): would install the plugin · CLAUDE_CONFIG_DIR={d}/claude-work claude plugin marketplace add gruntas/gruntas && CLAUDE_CONFIG_DIR={d}/claude-work claude plugin install gruntas@gruntas"
            )
        );
        assert!(
            lines[3].starts_with("Nothing was changed") && lines[4].contains("/hooks"),
            "{lines:?}"
        );
        // Declined at the question: nothing is run either.
        let (lines, asked, log) = offered(&dir, &REMOTE, &THREE, None, Some(false));
        assert!(asked.len() == 1 && log.is_empty(), "{log}");
        assert!(
            lines.iter().all(|l| l.contains(": left as it is. Later: ")),
            "{lines:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn fl08_upgrade_updates_a_home_on_an_older_plugin_and_leaves_a_current_one() {
        let dir = scratch("update");
        // Installed at 2026.1.1 everywhere, then the release moves on.
        fake_agents(&dir, "2026.1.1");
        offered(&dir, &REMOTE, &THREE, None, Some(true));
        std::fs::remove_file(dir.join("agents.log")).unwrap();
        fake_agents(&dir, "2026.2.0");
        let (lines, asked, log) = offered(&dir, &REMOTE, &THREE, Some("2026.2.0"), Some(true));
        assert_eq!(
            asked,
            ["Install or update the gruntas plugin in 3 agent homes?"]
        );
        assert!(
            lines[..2].iter().all(|l| l.ends_with("plugin updated")),
            "{lines:?}"
        );
        assert!(
            log.contains("claude-own plugin marketplace update gruntas")
                && log.contains("claude-own plugin update gruntas@gruntas"),
            "{log}"
        );
        // R-T3-17: `gruntas upgrade` approves Codex's updated hooks too.
        assert_eq!(
            lines[2..],
            [format!(
                "Codex         {}/codex-own: plugin updated · hooks approved",
                dir.display()
            )]
        );
        assert!(
            log.contains(
                r#""value":{"a":{"trusted_hash":"sha256:a"},"b":{"trusted_hash":"sha256:b"}}"#
            ),
            "{log}"
        );
        let (lines, asked, _) = offered(&dir, &REMOTE, &THREE[..2], Some("2026.2.0"), Some(true));
        assert!(
            asked.is_empty() && lines.iter().all(|l| l.ends_with("already current")),
            "{lines:?}"
        );
        // A plugin the agent already moved past the release is left as it is.
        let (lines, asked, _) = offered(&dir, &REMOTE, &THREE[..2], Some("2026.1.9"), Some(true));
        assert!(
            asked.is_empty() && lines.iter().all(|l| l.ends_with("already current")),
            "{lines:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
