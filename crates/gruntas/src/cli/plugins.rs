//! The gruntas plugin in each harness on this machine (D1, R-ONB-6, R-ONB-7,
//! R-ONB-23, and auto-upgrade's R-AUP-16): added, judged, updated and
//! removed through each vendor's own CLI, never by editing a harness's
//! files, and every call under a timeout (`gruntas_harness::plugins`, which
//! the daemon's swap and a rollback share). A release build takes the
//! plugins from its own signed release, in a directory gruntas keeps, and
//! switches a harness that still takes them from GitHub or npm; a source
//! build, which has no signed release, still takes them from there. Setup
//! records which plugins it added, so `gruntas setup remove` takes away
//! only those.

use super::journey::{self, Event};
use super::Ctx;
use gruntas_harness::plugins::{Args, Budget, Here, Source, LIST_TIMEOUT, NO_ANSWER, OUT_OF_TIME};
pub(super) use gruntas_harness::plugins::{Harness, Standing, HARNESSES};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn note(what: &str) {
    journey::record(Event::Command(what));
}

fn here<'a>(ctx: &'a Ctx) -> Here<'a> {
    Here { env: ctx.io.env, note: &note }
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
    let exe = gruntas_harness::daemon::own_exe().and_then(|e| e.canonicalize()).map_err(|e| format!("could not find this binary: {e}"))?;
    let seams = super::upgrade::auto::seams(ctx.io.env);
    // Only the download is on a thread of its own: what it brings is placed
    // here, or not at all.
    let download = || {
        let (seams, version) = (seams.clone(), version.to_string());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(gruntas_harness::plugins::fetch(&seams, &version));
        });
        rx.recv_timeout(wait).unwrap_or_else(|_| Err(format!("this release's plugins did not download within {}s", wait.as_secs())))
    };
    gruntas_harness::plugins::ensure(home, exe.parent().unwrap_or(Path::new(".")), version, &download)
}

#[cfg(not(unix))]
fn ensure(_: &Ctx, _: &Path, _: &str, _: Option<Duration>) -> Result<bool, String> {
    Err("gruntas keeps no plugins of its own here".into())
}

/// The longest setup waits on its release's plugins downloading, out of
/// the plugin step's budget (D10).
const DOWNLOAD_WAIT: Duration = Duration::from_secs(30);

/// How a person adds `h`'s plugin by hand: from this release's copy where
/// it is in place; `gruntas setup` in a release build where it is not
/// yet, which puts it there; from GitHub or npm in a source build.
pub(super) fn add_by_hand(ctx: &Ctx, h: &Harness, prefix: &str) -> String {
    match local_home(ctx) {
        Some(home) if gruntas_harness::plugins::placed(&home).is_some() => h.by_hand_with(&h.add(Source::Local(&home)), prefix),
        Some(_) => "gruntas setup".into(),
        None => h.by_hand_with(&h.add(Source::Remote), prefix),
    }
}

/// Where `h`'s plugin stands, from the source this build takes it from.
pub(super) fn standing(ctx: &Ctx, h: &Harness) -> Standing {
    let home = local_home(ctx);
    h.standing(&here(ctx), home.as_deref().map_or(Source::Remote, Source::Local), LIST_TIMEOUT)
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
/// GitHub or npm is switched to them once. A failure is a line, never the
/// end of setup.
pub(super) fn add(ctx: &Ctx) -> Vec<Outcome> {
    use super::setup::StepResult;
    let budget = Budget::default();
    let here = here(ctx);
    let home = local_home(ctx);
    let from = home.as_deref().map_or(Source::Remote, Source::Local);
    // No bundles to point at: each harness's line says why, and none is
    // given GitHub or npm in their place. Bundles put in place now, as after
    // the installer replaced the binaries, are newer than the copy a
    // harness that has the plugin took.
    let ensured = home.as_deref().map(|home| ensure(ctx, home, &super::running_version(), budget.left(DOWNLOAD_WAIT)));
    let fresh = matches!(ensured, Some(Ok(true)));
    // An earlier release's bundles in place, this one's not to be had: said
    // beside each plugin that is current from them.
    let behind = match &ensured {
        Some(Err(why)) => format!(" (this release's copy is not here yet: {})", why.trim_end_matches('.')),
        _ => String::new(),
    };
    let missing = match (ensured, home.as_deref()) {
        (Some(Err(why)), Some(home)) if gruntas_harness::plugins::placed(home).is_none() => Some(why),
        _ => None,
    };
    let mut outcomes = Vec::new();
    for h in &HARNESSES {
        let Some(bin) = h.found(ctx.io.env) else { continue };
        let by_hand = h.by_hand(&h.add(from));
        let failed = |reason: &str| {
            let reason = reason.trim_end_matches('.');
            (StepResult::Failed, format!("Couldn't add the plugin to {}: {reason}. Try: {by_hand}", h.name), Some(by_hand.clone()))
        };
        let standing = budget.left(LIST_TIMEOUT).map(|t| h.standing(&here, from, t));
        let (result, line, fix) = match standing {
            None => failed(OUT_OF_TIME),
            // A plugin that works stays as it is, and is said to; any other
            // waits for the bundles.
            Some(Standing::Remote) if let Some(why) = &missing => (StepResult::Unchanged, format!("plugin current, from GitHub or npm: this release's copy is not here yet ({})", why.trim_end_matches('.')), None),
            Some(_) if let Some(why) = &missing => {
                (StepResult::Failed, format!("Couldn't add the plugin to {}: {}. Try: gruntas setup", h.name, why.trim_end_matches('.')), Some("gruntas setup".into()))
            }
            Some(Standing::Current) if fresh => {
                let update = h.update(from);
                match budget.run_all(&here, &bin, h.bin, &update) {
                    Ok(()) => (StepResult::Created, "plugin updated to this release · new sessions pick it up".to_string(), None),
                    Err((_, reason)) => {
                        let by_hand = h.by_hand(&update);
                        (StepResult::Failed, format!("Couldn't update the plugin in {}: {}. Try: {by_hand}", h.name, reason.trim_end_matches('.')), Some(by_hand))
                    }
                }
            }
            Some(Standing::Current) => (StepResult::Unchanged, format!("plugin current{behind}"), None),
            Some(Standing::Unknown | Standing::NoHarness) => failed(&format!("{} did not list its plugins", h.bin)),
            Some(Standing::Remote) => {
                let switch = h.switch(home.as_deref().expect("only a local source finds a remote one"));
                match budget.run_all(&here, &bin, h.bin, &switch) {
                    Ok(()) => (StepResult::Created, "plugin now from this release · new sessions pick it up".to_string(), None),
                    Err((_, reason)) => {
                        let by_hand = h.by_hand(&switch);
                        (StepResult::Failed, format!("Couldn't move the plugin in {} to this release's copy: {}. Try: {by_hand}", h.name, reason.trim_end_matches('.')), Some(by_hand))
                    }
                }
            }
            Some(Standing::Missing) => {
                let add = h.add(from);
                let added = if home.is_some() {
                    // Each command, in order: one refused is never followed
                    // by a plugin taken from whatever source is there.
                    budget.run_all(&here, &bin, h.bin, &add).map_err(|(_, e)| e)
                } else {
                    // The GitHub marketplace may be there already, which
                    // some CLIs refuse: the last command, the plugin's own,
                    // is the one that says whether it was added. One that
                    // ran out of time ends the harness's turn.
                    let (last, before) = add.split_last().expect("a harness has an add command");
                    let step = |args: &Args| budget.run_all(&here, &bin, h.bin, std::slice::from_ref(args)).map_err(|(_, e)| e);
                    let stuck = before.iter().find_map(|args| step(args).err().filter(|e| e.contains(NO_ANSWER) || e == OUT_OF_TIME));
                    stuck.map_or_else(|| step(last), Err)
                };
                match added {
                    Ok(()) => {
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

/// `gruntas upgrade`'s plugin lines (R-ONB-7, R-AUP-16): the plugin updated
/// in each harness that has it, within one budget, now that release
/// `version`'s binaries are in place. A release build puts that release's
/// bundles in place and updates each harness from them, switching one that
/// still takes the plugin from GitHub or npm (`plugins::refresh`).
pub(super) fn update(ctx: &Ctx, version: &str) -> Vec<String> {
    if let Some(home) = local_home(ctx) {
        let mut lines = Vec::new();
        if let Err(why) = ensure(ctx, &home, version, Some(DOWNLOAD_WAIT)) {
            lines.push(format!("Plugins not updated: {}", why.trim_end_matches('.')));
        }
        lines.extend(gruntas_harness::plugins::refresh(&here(ctx), &home));
        return lines;
    }
    let budget = Budget::default();
    let here = here(ctx);
    let mut lines = Vec::new();
    for h in &HARNESSES {
        let Some(bin) = h.found(ctx.io.env) else { continue };
        let update = h.update(Source::Remote);
        let Some(t) = budget.left(LIST_TIMEOUT) else {
            lines.push(format!("Couldn't update the plugin in {}, if it has it: {OUT_OF_TIME}. Try: {}", h.name, h.by_hand(&update)));
            continue;
        };
        if h.standing(&here, Source::Remote, t) != Standing::Current {
            continue;
        }
        lines.push(match budget.run_all(&here, &bin, h.bin, &update) {
            Ok(()) => format!("{}: plugin updated", h.name),
            Err((args, reason)) => format!("Couldn't update the plugin in {}: {}. Try: {} {}", h.name, reason.trim_end_matches('.'), h.bin, args.join(" ")),
        });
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
    for h in HARNESSES.iter().filter(|h| installed_by_setup(ctx, &format!("plugin:{}", h.bin))) {
        let couldnt = |reason: &str, remove: &Args| format!("Couldn't remove the plugin from {}: {}. Try: {} {}", h.name, reason.trim_end_matches('.'), h.bin, remove.join(" "));
        // Forgotten only once its own list says it is gone; a harness not
        // here now, or not answering, keeps its record for the next remove.
        let Some(bin) = h.found(ctx.io.env) else { continue };
        let standing = match budget.left(LIST_TIMEOUT).map(|t| h.standing(&here, from, t)) {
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
                lines.push(couldnt(&format!("{} did not list its plugins", h.bin), &h.remove(from, Standing::Current)));
                continue;
            }
        };
        let remove = h.remove(from, standing);
        lines.push(match budget.run_all(&here, &bin, h.bin, std::slice::from_ref(&remove)) {
            Ok(()) => {
                record(ctx, h.bin, false);
                format!("{:<13} plugin removed", h.name)
            }
            Err((_, reason)) => couldnt(&reason, &remove),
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
