//! `gruntas projects` and `gruntas project [p]` (the projects spec, D12,
//! D19, D20, D27, R-PRJ-16, R-PRJ-20, R-PRJ-23), and what gruntas-mcp's
//! gruntas_projects returns: the same data as `--json`.
//!
//! What every machine reported is read here (`read`): the status lines and
//! the ledger from the central store (`agents::read_ledger`), the lists from
//! the store and this machine's daemon, the Project records, and each
//! shared project's view (`ProjectStore::view`) with this machine's follow
//! or mute. `gruntas_harness::sync::project_views` turns it into the
//! overview and the page. A project argument is named by D10
//! (`project::named`).
//!
//! With no project named, a view inside a repository shows its project,
//! headed by it and the `--all` hint (D18, R-PRJ-17); `--all`, and a view
//! outside a repository, shows every project. `gruntas project activity`
//! is a project's change feed, from the change log gruntas_changes reads.

use super::Ctx;
use crate::output::Format;
use crate::output::problem::Problem;
use gruntas_api::{Error, fail};
use gruntas_client::project::Resolver;
use gruntas_client::status::Health;
use gruntas_client::store::fold::ListRecord;
use gruntas_client::store::ledger::LedgerProject;
use gruntas_harness::sync::project_share::{self as share, Prefs, ProjectStore};
use gruntas_harness::sync::project_views::{self as views, Line, Seen};
use gruntas_harness::sync::projects;
use gruntas_harness::sync::shared_lists::Shared;
use serde_json::{Value, json};

/// What the views read: what was seen, the person's store when reached,
/// and the keys status lines are filed under (what a project is named
/// among, with the records and lists).
struct Read {
    seen: Seen,
    store: Option<Shared>,
    more: Vec<String>,
}

/// Every machine's figures, as each last reported them (D20).
fn read(ctx: &Ctx) -> Result<Read, Error> {
    let dir = gruntas_harness::daemon::dir(ctx.io.env).map_err(|why| fail("no_daemon_dir", why))?;
    let now = jiff::Timestamp::now();
    let mut seen = Seen {
        now: Some(now),
        today: now.to_zoned(jiff::tz::TimeZone::UTC).date().to_string(),
        ..Seen::default()
    };
    let mut more = Vec::new();
    let store =
        match super::synced::keys(ctx) {
            Ok(k) => {
                match super::synced::signed(ctx, &k, "gruntas projects")
                    .and_then(|api| super::agents::read_ledger(ctx, &k, api))
                {
                    Ok((_, (machines, unopened, notes, _), ledger)) => {
                        for m in &machines {
                            let fresh = m.health == Health::Serving
                                && super::agents::last_known(m, now).is_none();
                            let reported_at = m
                                .live
                                .as_ref()
                                .and_then(|l| l.head_received_at)
                                .or_else(|| m.board.published_at.parse().ok())
                                .unwrap_or(m.received_at);
                            for t in &m.board.tasks {
                                seen.lines.push(Line {
                                    who: None,
                                    machine: m.name.clone(),
                                    device: m.device.clone(),
                                    task: t.clone(),
                                    reported_at,
                                    fresh,
                                });
                            }
                        }
                        more = super::agents::projects_of(&machines);
                        seen.ledger = ledger.into_iter().map(|r| r.record).collect();
                        seen.notes.extend(unopened.iter().map(|(_, name, e)| {
                            format!("{name}'s status does not open here: {e}")
                        }));
                        seen.notes.extend(super::agents::said(&machines, &notes));
                    }
                    Err(e) => seen
                        .notes
                        .push(format!("Only this machine was read: {}", e.fix())),
                }
                for d in k.chain.devices() {
                    seen.names.insert(
                        d.id().to_string().to_ascii_lowercase(),
                        super::agents::name_of(&k, &d.id().to_string()),
                    );
                }
                super::store_lists()
            }
            Err(_) => {
                seen.notes.push(
                    "Only this machine was read: sync isn't set up here. Run gruntas to set it up"
                        .into(),
                );
                None
            }
        };
    if let Some(sh) = &store {
        match sh.lists(None) {
            Ok(held) => seen.lists.extend(held.into_iter().map(|h| h.record)),
            Err(why) => seen
                .notes
                .push(format!("The store's lists weren't read: {why}")),
        }
    }
    // This machine's own lists: a local project's never leave it, and one
    // not in the store yet shows too.
    if let Ok(local) = gruntas_harness::daemon::lists::Store::read(&dir, now) {
        for l in local.lists() {
            if !seen
                .lists
                .iter()
                .any(|r| r.list.project == l.project && r.list.key == l.key)
            {
                let decisions = local
                    .decisions()
                    .iter()
                    .filter(|d| d.project == l.project && d.list == l.key)
                    .cloned()
                    .collect();
                seen.lists.push(ListRecord {
                    list: l.clone(),
                    decisions,
                    rulings: Vec::new(),
                });
            }
        }
    }
    seen.shared = shared(ctx, &mut seen.notes);
    more.extend(seen.shared.iter().filter_map(|s| {
        s.view
            .record
            .as_ref()?
            .repos
            .first()
            .map(|r| r.current().to_string())
    }));
    // The repositories worked in here: the one this is run in, and those
    // with activity in the ledger, with nothing else filed yet.
    let (here, worked) = worked_in(ctx.io.env);
    let ledger_id = |o: &str| {
        store
            .as_ref()
            .map(|sh| LedgerProject::Project(sh.ids().canonical_project(o)))
    };
    more.extend(here.iter().map(|(k, _)| k.clone()));
    more.extend(
        worked
            .iter()
            .filter(|(k, _)| {
                ledger_id(k).is_some_and(|id| seen.ledger.iter().any(|r| r.project == id))
            })
            .map(|(k, _)| k.clone()),
    );
    let catalog = projects::catalog(&dir, store.as_ref(), &Resolver::default(), more.clone());
    seen.projects = catalog.projects.clone();
    // A local project no record names reads by its repository's alias
    // (D6, D12), not its id, when that alias is free.
    for k in seen
        .projects
        .iter_mut()
        .filter(|k| k.is_local() && !k.recorded)
    {
        let id = k
            .origin
            .trim_start_matches(gruntas_client::project::LOCAL_PREFIX)
            .to_string();
        if let Some((_, alias)) = here.iter().chain(&worked).find(|(key, _)| *key == k.origin)
            && k.alias == id.to_ascii_lowercase()
            && catalog.holder(alias).is_none()
        {
            k.alias.clone_from(alias);
        }
        if k.name == id {
            k.name.clone_from(&k.alias);
        }
    }
    // A repository joined to another project reads as that one's (D14).
    seen.records = projects::standing(projects::kept(&dir))
        .into_iter()
        .map(|k| k.record)
        .collect();
    // Sibling repositories that look like one project's (D15): the
    // daemon's signs, and every machine's lists of one key.
    let lists: Vec<(&str, &str, &str)> = seen
        .lists
        .iter()
        .map(|r| {
            (
                r.list.project.as_str(),
                r.list.key.as_str(),
                r.list.updated_at.as_str(),
            )
        })
        .collect();
    seen.suggested = gruntas_harness::sync::suggestions::read(&dir, &catalog, lists, now);
    // A shared project's every repository too: its days are read per
    // repository, whether or not this machine has anything filed there.
    let shared_origins: Vec<String> = seen
        .shared
        .iter()
        .filter_map(|s| s.view.record.as_ref())
        .flat_map(|r| r.repos.iter().flat_map(|x| x.origins.iter().cloned()))
        .collect();
    for o in seen
        .projects
        .iter()
        .flat_map(|k| k.origins.iter().chain([&k.id_origin]))
        .chain(&shared_origins)
    {
        if let Some(id) = ledger_id(o) {
            seen.ledger_ids.insert(o.clone(), id);
        }
    }
    Ok(Read { seen, store, more })
}

/// A repository's project as the views name it: its key (an origin, or
/// `local:<id>`) and its alias.
type Worked = (String, String);

/// The project of the directory this is run in, and of every repository
/// this machine's session store has worked in (files only).
fn worked_in(env: &dyn Fn(&str) -> String) -> (Vec<Worked>, Vec<Worked>) {
    use gruntas_client::project::{self, Resolution};
    let key = |r: Resolution| match r {
        Resolution::Project(p) => Some((p.origin, p.alias)),
        Resolution::Local(l) => Some((format!("{}{}", project::LOCAL_PREFIX, l.id), l.alias)),
        _ => None,
    };
    let here: Vec<Worked> = std::env::current_dir()
        .ok()
        .filter(|d| !gruntas_harness::worktree::in_apart(d))
        .and_then(|d| key(project::resolve_files_only(&d)))
        .into_iter()
        .collect();
    let mut rows: Vec<(String, String)> = Vec::new();
    if gruntas_store::db_path(env).is_ok_and(|p| p.exists())
        && let Ok(conn) = gruntas_store::open(env)
        && let Ok(all) = gruntas_store::worktrees(&conn)
    {
        rows.extend(all.into_iter().map(|r| (r.common_dir, r.path)));
    }
    rows.sort();
    rows.dedup();
    // As the ledger resolves a session (a teammate's task's worktree read
    // where it is, never by the `.git` file the task could have written).
    let mut worked: Vec<Worked> = rows
        .iter()
        .filter_map(|(common, path)| key(gruntas_harness::worktree::resolve_stored(common, path)))
        .collect();
    worked.sort();
    worked.dedup();
    (here, worked)
}

/// The shared projects this device reads (D27), each with this machine's
/// follow or mute (D25): none while it pins no workspace's people list.
fn shared(ctx: &Ctx, notes: &mut Vec<String>) -> Vec<views::Shared> {
    let Ok(h) = super::people::held(ctx, "gruntas projects") else {
        return Vec::new();
    };
    if gruntas_harness::sync::people::local_pin(&h.home, &h.workspace).is_none() {
        return Vec::new();
    }
    let Ok(dk) = super::project_share::device_key(ctx) else {
        return Vec::new();
    };
    let me = h.me("");
    let w = match share::read(&me, &dk, &h.workspace) {
        Ok(w) => w,
        Err(e) => {
            notes.push(format!(
                "{}'s shared projects weren't read: {e}",
                h.workspace_name
            ));
            return Vec::new();
        }
    };
    let prefs = Prefs::load(&h.home);
    let mut out = Vec::new();
    for p in w.projects() {
        match ProjectStore::open(&me, &w, &p).view() {
            Ok(view) => out.push(views::Shared {
                id: p.hex(),
                workspace: gruntas_client::lists::clean(&h.workspace_name),
                restricted: p.restricted.clone(),
                followed: prefs.followed(&p.hex()),
                view,
            }),
            Err(e) => notes.push(format!(
                "A project shared in {} wasn't read: {e}",
                h.workspace_name
            )),
        }
    }
    out
}

/// The overview, as text and as data.
fn overview(r: &Read, colour: bool) -> (String, Value) {
    let o = views::overview(&r.seen);
    let text = views::overview_lines(&o, r.seen.now.unwrap_or_else(jiff::Timestamp::now), colour)
        .join("\n");
    (text, json!(o))
}

/// The page of the project `arg` names by D10; when it is the one a view
/// `defaulted` to (D18), its header says how to see every project.
fn page(
    ctx: &Ctx,
    r: &Read,
    arg: &str,
    colour: bool,
    defaulted: bool,
) -> Result<(String, Value), Error> {
    // D10 names it; an alias only the views give (a local project's
    // repository's, a shared project's `<workspace>/<alias>`) is step 2's.
    let known = match super::named(ctx.io.env, r.store.as_ref(), arg, r.more.clone()) {
        Ok(k) => k,
        Err(e) => match views::by_alias(&r.seen, arg) {
            Some(k) if e.code() == "unknown_project" => k,
            _ => return Err(e),
        },
    };
    // An origin D10 took as given (nothing of it here yet): its ledger is
    // read under its keys too, so another machine's days show.
    let mut seen = r.seen.clone();
    if let Some(sh) = &r.store {
        for o in known.origins.iter().chain([&known.id_origin]) {
            seen.ledger_ids
                .entry(o.clone())
                .or_insert_with(|| LedgerProject::Project(sh.ids().canonical_project(o)));
        }
    }
    let p = views::page(&seen, &known);
    let mut lines = views::page_lines(&p, seen.now.unwrap_or_else(jiff::Timestamp::now), colour);
    let mut data = json!(p);
    if defaulted {
        if let Some(head) = lines.first_mut() {
            head.push_str(&format!("  · {}", super::project::ALL_HINT));
        }
        data["defaulted"] = super::default_json(&known);
    }
    Ok((lines.join("\n"), data))
}

fn shown(ctx: &mut Ctx, (text, data): (String, Value), summary: String) -> Result<(), Error> {
    if ctx.format != Format::Human {
        return super::sessions::emit_data(ctx, data, summary);
    }
    let _ = writeln!(ctx.io.stdout, "{text}");
    Ok(())
}

/// `gruntas projects`.
pub(super) fn projects(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if !args.is_empty() {
        return Err(Problem::new(
            "unexpected_argument",
            format!(
                "gruntas projects takes no arguments, and got {:?}",
                args.join(" ")
            ),
        )
        .fix("One project's page", "gruntas project <name>")
        .into());
    }
    let r = read(ctx)?;
    super::say_notices(ctx);
    let out = overview(&r, ctx.colour);
    let n = out.1["projects"].as_array().map_or(0, Vec::len);
    shown(ctx, out, format!("{n} projects"))
}

/// `gruntas project [p]`: its page; with no project (and none to default
/// to), the overview.
pub(super) fn project(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let (arg, defaulted) = match args {
        [] if ctx.f.all => (None, false),
        [] => match here() {
            Some(p) => (Some(p), true),
            None => (None, false),
        },
        [_] if ctx.f.all => {
            return Err(Problem::new(
                "unexpected_argument",
                "gruntas project takes a project or --all, not both",
            )
            .fix("Every project", "gruntas project --all")
            .into());
        }
        [p] => (Some(p.clone()), false),
        _ => {
            return Err(Problem::new(
                "unexpected_argument",
                format!(
                    "gruntas project takes one project, and got {:?}",
                    args.join(" ")
                ),
            )
            .fix("Like this", "gruntas project gruntas")
            .into());
        }
    };
    super::project_share::show_notices(ctx);
    let r = read(ctx)?;
    super::say_notices(ctx);
    match arg {
        Some(p) => {
            let out = page(ctx, &r, &p, ctx.colour, defaulted)?;
            let summary = format!("project {}", out.1["alias"].as_str().unwrap_or_default());
            shown(ctx, out, summary)
        }
        None => {
            let out = overview(&r, ctx.colour);
            let n = out.1["projects"].as_array().map_or(0, Vec::len);
            shown(ctx, out, format!("{n} projects"))
        }
    }
}

/// The project a view with none named defaults to, inside a repository
/// (D18): this directory's.
fn here() -> Option<String> {
    std::env::current_dir()
        .ok()
        .and_then(|d| super::default_in(&d))
}

/// gruntas-mcp's gruntas_projects: `project`'s page; with none, the page of
/// the project `here` (the calling session's directory) is in, else the
/// overview; the data `--json` gives.
pub(crate) fn tool(
    project: Option<&str>,
    here: Option<&std::path::Path>,
) -> Result<(String, Value), Error> {
    super::host::own_ctx(&super::flags::Flags::default(), |ctx| {
        let r = read(ctx)?;
        if let Some(p) = project.map(str::trim).filter(|p| !p.is_empty()) {
            return page(ctx, &r, p, false, false);
        }
        match here.and_then(super::default_in) {
            Some(p) => page(ctx, &r, &p, false, true),
            None => Ok(overview(&r, false)),
        }
    })
}

/// `gruntas project activity [p] [--since <time>]` (R-PRJ-16, D19): the
/// project's changes on every machine — sessions finished, failed, blocked
/// or reporting; decisions opened or answered; lists finished or failed —
/// from the change log gruntas_changes reads, since `--since` (a span back,
/// 30m, 12h or 1d, or an RFC 3339 time; the log keeps a day). With no
/// project, this repository's (D18); with `--all`, every project's.
pub(super) fn activity(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let now = jiff::Timestamp::now();
    let since = since_typed(&ctx.f.since, now)?;
    let (arg, defaulted) = match args {
        [] if ctx.f.all => (None, false),
        [] => match here() {
            Some(p) => (Some(p), true),
            None => (None, false),
        },
        [_] if ctx.f.all => {
            return Err(fail(
                "unexpected_argument",
                "gruntas project activity takes a project or --all, not both",
            ));
        }
        [p] => (Some(p.clone()), false),
        _ => {
            return Err(Problem::new(
                "unexpected_argument",
                format!(
                    "gruntas project activity takes one project, and got {:?}",
                    args.join(" ")
                ),
            )
            .fix("Like this", "gruntas project activity gruntas --since 1d")
            .into());
        }
    };
    let since_all = since.to_string();
    let read = super::changes_every(|_| since_all.clone())?;
    let known = match &arg {
        Some(p) => Some(super::named(
            ctx.io.env,
            super::store_lists().as_ref(),
            p,
            read.projects.values().cloned().collect(),
        )?),
        None => None,
    };
    super::say_notices(ctx);
    let asked = match &known {
        Some(k) => crate::mcp::of_project(read.asked, k, &read.projects),
        None => read.asked,
    };
    let (text, mut data) =
        crate::mcp::told_changes(asked, &|_| since_all.clone(), &read.last_known);
    data["project"] = known.as_ref().map_or(Value::Null, super::default_json);
    if !defaulted && let Some(p) = data["project"].as_object_mut() {
        p.remove("hint");
    }
    let n = data["machines"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| m["changes"].as_array().map_or(0, Vec::len))
        .sum::<usize>();
    if ctx.format != Format::Human {
        return super::sessions::emit_data(ctx, data, format!("{n} changes"));
    }
    let head = match &known {
        Some(k) if defaulted => Some(super::default_header(k)),
        Some(k) => Some(k.shown()),
        None => None,
    };
    let out = &mut *ctx.io.stdout;
    if let Some(h) = head {
        let _ = writeln!(out, "{}", gruntas_client::lists::clean(&h));
    }
    // The next `since`, the last line, is the agents'; a person asks
    // again with --since.
    let mut lines: Vec<&str> = text.lines().collect();
    lines.pop();
    for line in lines {
        let _ = writeln!(out, "{line}");
    }
    Ok(())
}

/// `--since` as a time: a span back from `now` (`30m`, `12h`, `1d`), or an
/// RFC 3339 time; a day back when not given, all the change log keeps.
fn since_typed(typed: &str, now: jiff::Timestamp) -> Result<jiff::Timestamp, Error> {
    let typed = typed.trim();
    let bad = || {
        fail(
            "bad_since",
            format!(
                "--since {typed:?} is neither a span back (30m, 12h, 1d) nor an RFC 3339 time, e.g. --since 1d"
            ),
        )
    };
    if typed.is_empty() {
        return Ok(now - jiff::SignedDuration::from_hours(24));
    }
    if let Ok(t) = typed.parse::<jiff::Timestamp>() {
        return Ok(t);
    }
    let (n, unit) = typed.split_at(typed.find(|c: char| !c.is_ascii_digit()).ok_or_else(bad)?);
    let n: i64 = n.parse().map_err(|_| bad())?;
    let secs = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        _ => return Err(bad()),
    };
    n.checked_mul(secs)
        .and_then(|s| now.checked_sub(jiff::SignedDuration::from_secs(s)).ok())
        .ok_or_else(bad)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PJ05: `--since` is a span back or an RFC 3339 time, a day back when
    /// not given; anything else is refused with what it takes.
    #[test]
    fn pj05_since_is_a_span_back_or_a_time() {
        let now: jiff::Timestamp = "2026-12-12T12:00:00Z".parse().unwrap();
        let at = |typed: &str| {
            since_typed(typed, now)
                .map(|t| t.to_string())
                .map_err(|e| e.code().to_string())
        };
        assert_eq!(at(""), Ok("2026-12-11T12:00:00Z".into()));
        assert_eq!(at("1d"), Ok("2026-12-11T12:00:00Z".into()));
        assert_eq!(at("90m"), Ok("2026-12-12T10:30:00Z".into()));
        assert_eq!(at("2h"), Ok("2026-12-12T10:00:00Z".into()));
        assert_eq!(
            at("2026-12-12T08:00:00Z"),
            Ok("2026-12-12T08:00:00Z".into())
        );
        for bad in ["yesterday", "1w", "d", "-1d", "99999999999999999d"] {
            assert_eq!(at(bad), Err("bad_since".into()), "{bad}");
        }
    }
}
