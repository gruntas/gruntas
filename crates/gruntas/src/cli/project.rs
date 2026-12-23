//! `gruntas project`: the project the current directory is part of (the
//! projects spec). Each verb is one subcommand, dispatched on its own match
//! arm in `cli::mod`, so later tickets add theirs beside it.
//!
//! - `remote <name>`: reads this repository's project from that remote
//!   (D4), for a repository with several remotes and none named origin, or
//!   a fork whose origin is upstream. Remembered in the common git
//!   directory, so every worktree shares it.
//! - `alias <name>` and `name "<text>"`: set the alias the project is named
//!   by (D11; one another project holds is refused, naming the holder) and
//!   its display name, in its Project record.
//! - `set cluster <c>` and `set cluster none`: attach a cluster to the
//!   project, or detach it, in its Project record (D22, R-PRJ-18): a
//!   placement preference, after `--on` and the repository's committed
//!   cluster (`sync::placement::Team::narrowing`).
//!
//! `named` is D10's one resolver of a project named in an argument: every
//! CLI command and MCP tool that takes a project calls it (`gruntas
//! status`, `gruntas lists`, gruntas_lists, gruntas_status, and the views
//! of later tickets).

use super::Ctx;
use crate::output::Format;
use crate::output::problem::Problem;
use gruntas_api::{Error, fail};
use gruntas_client::project::catalog::{self, Catalog, Known};
use gruntas_client::project::{self, Resolution, Resolver};
use gruntas_harness::sync::projects;
use gruntas_harness::sync::shared_lists::Shared;
use serde_json::json;
use std::path::{Path, PathBuf};

/// `gruntas project remote <name>`.
pub(super) fn remote(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let name = match args {
        [n] if !n.trim().is_empty() => n.trim().to_string(),
        [] => {
            return Err(fail(
                "missing_argument",
                "name one of this repo's remotes: gruntas project remote <name> (git remote lists them)",
            ));
        }
        _ => {
            return Err(fail(
                "unexpected_argument",
                format!(
                    "gruntas project remote takes one remote, and got {:?}",
                    args.join(" ")
                ),
            ));
        }
    };
    let dir = std::env::current_dir().map_err(|e| {
        fail(
            "no_directory",
            format!("the current directory can't be read: {e}"),
        )
    })?;
    let resolution = project::choose_remote(&dir, &name).map_err(|why| fail("bad_remote", why))?;
    // A remote picked is a choice, not a rename (D4, D8): the origin it
    // names is the one this repository is seen under from now on.
    if let (Resolution::Project(p), Ok(dir)) =
        (&resolution, gruntas_harness::daemon::dir(ctx.io.env))
    {
        projects::remember(&dir, &p.common_dir, &p.origin);
    }
    let shown = match &resolution {
        Resolution::Project(p) => format!("{} ({})", p.alias, p.origin),
        Resolution::Local(l) => format!(
            "local:{} · this remote is a local path, so the repo is a local project, this machine only",
            l.alias
        ),
        Resolution::Unresolved(u) => u.line(),
        Resolution::NotARepo => project::NOT_A_REPO.into(),
    };
    if ctx.format == Format::Human {
        let _ = writeln!(
            ctx.io.stdout,
            "This repo's project is read from remote {name} now: {shown}"
        );
        return Ok(());
    }
    let alias = match &resolution {
        Resolution::Project(p) => Some(p.alias.clone()),
        Resolution::Local(l) => Some(l.alias.clone()),
        _ => None,
    };
    ctx.emit(&json!({"remote": name, "project": resolution.key(), "alias": alias, "origin": resolution.project().map(|p| &p.origin)}).to_string())
}

/// The daemon's directory, where lists and the Project records are kept.
fn daemon_dir(env: &dyn Fn(&str) -> String) -> Result<PathBuf, Error> {
    gruntas_harness::daemon::dir(env).map_err(|why| fail("no_daemon_dir", why))
}

/// The project `arg` names (projects D10), among the person's projects:
/// the records (the store's, when `shared` reaches it), the keys work is
/// filed under here and in the store, and `more` (status lines' keys).
/// First hit wins: (1) `.` or a path, the resolver's answer for that
/// directory; (2) an alias; (3) an origin, current or former; (4)
/// `local:<alias>`; (5) whole trailing path segments, several matches an
/// error listing each; (6) otherwise an error naming close matches. The
/// one resolver every CLI command and MCP tool that takes a project calls;
/// filter by every origin of the answer (`Known::origins`), so its former
/// origins' and old spellings' work shows too.
pub(crate) fn named(
    env: &dyn Fn(&str) -> String,
    shared: Option<&Shared>,
    arg: &str,
    more: Vec<String>,
) -> Result<Known, Error> {
    let dir = daemon_dir(env)?;
    let resolver = Resolver::default();
    let catalog = projects::catalog(&dir, shared, &resolver, more);
    if catalog::is_path(arg) {
        let at = path_of(env, arg)?;
        // A teammate's task's repository is read where it is, never
        // through its own `.git`, and nothing is reconciled or written
        // there: its files are not the person's word.
        if let Some(resolution) = projects::of_apart(&at) {
            if let Some(why) = resolution.refusal() {
                return Err(fail("no_project", why));
            }
            let key = resolution.key().unwrap_or_default();
            return Ok(catalog
                .of(&key)
                .cloned()
                .unwrap_or_else(|| Known::implicit(&key, project::default_alias(&key))));
        }
        return here(&dir, shared, &catalog, project::resolve(&at));
    }
    let canonical = resolver.canonical_name(arg);
    catalog
        .name(arg, canonical.as_deref())
        .cloned()
        .or_else(
            |line| match projects::typed_origin(arg, canonical.as_deref(), &line) {
                // An origin the person has nothing of yet (on this machine, or at
                // all): taken as given, so another machine's work under it shows.
                Some(origin) => Ok(Known::implicit(&origin, project::default_alias(&origin))),
                None if line.starts_with("No project") => {
                    // The close matches the resolver named: "Did you mean: a, b?".
                    let close: Vec<String> = line
                        .split_once("Did you mean: ")
                        .and_then(|(_, rest)| rest.split_once('?'))
                        .map(|(m, _)| m.split(", ").map(str::to_string).collect())
                        .unwrap_or_default();
                    Err(crate::output::errors::no_project(arg, &close))
                }
                None => Err(fail("ambiguous_project", line)),
            },
        )
}

/// What a view defaulted to its project says beside the project's name
/// (D18, R-PRJ-17).
pub(crate) const ALL_HINT: &str = "--all for every project";

/// D18: what a view defaults to in `dir` (the CLI's current directory, an
/// MCP tool's calling session's): `dir` as a path argument `named` takes,
/// when it is in a repository with a project or a local one. None outside
/// a repository, in one whose remote can't be chosen or whose main
/// checkout is gone, and in a teammate's task's worktree: the view shows
/// every project there, as before.
pub(crate) fn default_in(dir: &Path) -> Option<String> {
    if gruntas_harness::worktree::in_apart(dir) {
        return None;
    }
    matches!(
        project::resolve(dir),
        Resolution::Project(_) | Resolution::Local(_)
    )
    .then(|| dir.display().to_string())
}

/// The line a view defaulted to `known` starts with: the project, and how
/// to see every one (R-PRJ-17).
pub(crate) fn default_header(known: &Known) -> String {
    format!("{} · {ALL_HINT}", known.shown())
}

/// A view's project, as its `--json` names the one it defaulted to.
pub(crate) fn default_json(known: &Known) -> serde_json::Value {
    json!({"id": known.id.clone().filter(|_| !known.is_local()), "alias": known.alias, "origin": known.origin, "hint": ALL_HINT})
}

/// The directory a path argument names: `.`, relative to the current
/// directory, or `~/…` under the home.
fn path_of(env: &dyn Fn(&str) -> String, arg: &str) -> Result<PathBuf, Error> {
    let cwd = std::env::current_dir().map_err(|e| {
        fail(
            "no_directory",
            format!("the current directory can't be read: {e}"),
        )
    })?;
    let arg = arg.trim();
    Ok(
        match arg.strip_prefix("~/").or((arg == "~").then_some("")) {
            Some(rest) => Path::new(&env("HOME")).join(rest),
            None if arg.is_empty() => cwd,
            None => cwd.join(arg),
        },
    )
}

/// The project `resolution` (a directory's) is, reconciled with its record
/// (a rename, a fallback alias), as the catalog knows it; refused, with the
/// fix, when the directory has none.
fn here(
    dir: &Path,
    shared: Option<&Shared>,
    catalog: &Catalog,
    resolution: Resolution,
) -> Result<Known, Error> {
    if let Some(why) = resolution.refusal() {
        return Err(fail("no_project", why));
    }
    // A shared project's rename is told from a personal one by its
    // shared projects (D8): this process opens them when one is seen.
    #[cfg(unix)]
    super::synced::install_project_scopes();
    let resolution = projects::reconcile(dir, shared, resolution);
    let key = resolution.key().unwrap_or_default();
    let alias = match &resolution {
        Resolution::Project(p) => p.alias.clone(),
        Resolution::Local(l) => l.alias.clone(),
        _ => String::new(),
    };
    // Reconciling may have written a record: read again.
    let fresh = projects::records(dir, None);
    let known = projects::standing(fresh)
        .iter()
        .map(projects::Kept::known)
        .find(|k| k.holds(&key))
        .or_else(|| catalog.of(&key).cloned())
        .unwrap_or_else(|| Known::implicit(&key, alias.clone()));
    Ok(if known.recorded {
        known
    } else {
        Known { alias, ..known }
    })
}

/// The project the current directory is in, and what is needed to change
/// its record: the daemon's directory, the store when reached, the
/// catalog. Refused outside a project, with the fix.
fn this_one(ctx: &Ctx) -> Result<(PathBuf, Option<Shared>, Known, Catalog), Error> {
    let dir = daemon_dir(ctx.io.env)?;
    let shared = crate::cli::store_lists();
    let cwd = std::env::current_dir().map_err(|e| {
        fail(
            "no_directory",
            format!("the current directory can't be read: {e}"),
        )
    })?;
    let catalog = projects::catalog(&dir, shared.as_ref(), &Resolver::default(), Vec::new());
    if gruntas_harness::worktree::in_apart(&cwd) {
        return Err(fail(
            "not_yours",
            "This is a teammate's task's worktree: its project is theirs to name",
        ));
    }
    let known = here(&dir, shared.as_ref(), &catalog, project::resolve(&cwd))?;
    let catalog = projects::catalog(
        &dir,
        shared.as_ref(),
        &Resolver::default(),
        vec![known.origin.clone()],
    );
    Ok((dir, shared, known, catalog))
}

/// The lines a rename left to say once (D8), said on stderr.
pub(crate) fn say_notices(ctx: &mut Ctx) {
    let Ok(dir) = gruntas_harness::daemon::dir(ctx.io.env) else {
        return;
    };
    for line in projects::take_notices(&dir) {
        let _ = writeln!(ctx.io.stderr, "{line}");
    }
}

/// `gruntas project alias <name>` (D11): refused when another project holds
/// it, naming the holder.
pub(super) fn alias(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let typed = match args {
        [a] => a,
        [] => {
            return Err(fail(
                "missing_argument",
                "name the alias: gruntas project alias <name>",
            ));
        }
        _ => {
            return Err(fail(
                "unexpected_argument",
                format!(
                    "gruntas project alias takes one alias, and got {:?}",
                    args.join(" ")
                ),
            ));
        }
    };
    let alias = catalog::alias_typed(typed).map_err(|why| fail("bad_alias", why))?;
    let (dir, shared, known, catalog) = this_one(ctx)?;
    let record =
        projects::set_alias(&dir, shared.as_ref(), &known, &catalog, &alias).map_err(|why| {
            fail(
                if why.starts_with("The alias") {
                    "alias_taken"
                } else {
                    "not_recorded"
                },
                why,
            )
        })?;
    say_notices(ctx);
    shown(
        ctx,
        &known,
        &record,
        format!("This project is {} now: {}", record.alias, known.origin),
    )
}

/// `gruntas project name "<text>"`: the project's display name.
pub(super) fn name(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let typed = match args {
        [] => {
            return Err(fail(
                "missing_argument",
                "give the name: gruntas project name \"<text>\"",
            ));
        }
        words => words.join(" "),
    };
    let name = catalog::name_typed(&typed).map_err(|why| fail("bad_name", why))?;
    let (dir, shared, known, _) = this_one(ctx)?;
    let record = projects::change(&dir, shared.as_ref(), &known, |r| r.name.clone_from(&name))
        .map_err(|why| fail("not_recorded", why))?;
    say_notices(ctx);
    shown(
        ctx,
        &known,
        &record,
        format!("{} is named {:?} now", record.alias, record.name),
    )
}

/// `gruntas project set cluster <c>` and `gruntas project set cluster none`
/// (D22, R-PRJ-18): the cluster unpinned work from this project is placed
/// on when the person's own machines are busy, unless `--on` or the
/// repository's committed cluster says otherwise. Many projects may attach
/// one cluster.
pub(super) fn set(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let typed = match args {
        [what, c] if what == "cluster" => c.trim(),
        [what] if what == "cluster" => {
            return Err(fail(
                "missing_argument",
                "name the cluster: gruntas project set cluster <cluster>, or none to detach it",
            ));
        }
        _ => {
            return Err(fail(
                "unexpected_argument",
                format!(
                    "usage: gruntas project set cluster <cluster>|none, and got {:?}",
                    args.join(" ")
                ),
            ));
        }
    };
    let typed = typed.strip_prefix("cluster:").unwrap_or(typed);
    let (cluster, said) = if typed == "none" {
        (None, None)
    } else {
        super::cluster::qualified(ctx, typed).map(|(c, said)| (Some(c), Some(said)))?
    };
    let (dir, shared, known, _) = this_one(ctx)?;
    let record = projects::change(&dir, shared.as_ref(), &known, |r| {
        r.cluster.clone_from(&cluster)
    })
    .map_err(|why| fail("not_recorded", why))?;
    say_notices(ctx);
    let line = match said {
        Some(said) => format!(
            "{}'s cluster is {said} now: work you hand to another machine from it goes there when your own are busy, unless --on or the repo's committed cluster names another",
            record.alias
        ),
        None => format!("{} has no cluster now", record.alias),
    };
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{line}");
        return Ok(());
    }
    let id = known.id.clone().filter(|_| !known.is_local());
    ctx.emit(&json!({"id": id, "alias": record.alias, "origin": known.origin, "cluster": record.cluster}).to_string())
}

fn shown(
    ctx: &mut Ctx,
    known: &Known,
    record: &gruntas_client::store::project::ProjectRecord,
    line: String,
) -> Result<(), Error> {
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{line}");
        return Ok(());
    }
    let id = known.id.clone().filter(|_| !known.is_local());
    ctx.emit(
        &json!({"id": id, "alias": record.alias, "name": record.name, "origin": known.origin})
            .to_string(),
    )
}

/// The canonical origin of the repository the current directory is in,
/// for a verb that joins it to or splits it from a project; refused, with
/// the fix, outside one or in a teammate's task's worktree.
fn this_repo() -> Result<String, Error> {
    let cwd = std::env::current_dir().map_err(|e| {
        fail(
            "no_directory",
            format!("the current directory can't be read: {e}"),
        )
    })?;
    if gruntas_harness::worktree::in_apart(&cwd) {
        return Err(fail(
            "not_yours",
            "This is a teammate's task's worktree: its project is theirs to change",
        ));
    }
    let resolution = project::resolve(&cwd);
    if let Some(why) = resolution.refusal() {
        return Err(fail("no_project", why));
    }
    match resolution {
        Resolution::Project(p) => Ok(p.origin),
        _ => Err(Problem::new(
            "local_project",
            "This repo has no remote, so its work stays on this machine and joins no project",
        )
        .fix("Add an origin first", "git remote add origin <url>")
        .into()),
    }
}

/// `gruntas project add-repo <p>` (D14, R-PRJ-11): run in a second
/// repository, joins it to project `p`. No list is rewritten.
pub(super) fn add_repo(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let name = match args {
        [p] if !p.trim().is_empty() && !catalog::is_path(p) => p.trim(),
        [p] if catalog::is_path(p) => {
            return Err(fail(
                "bad_argument",
                "name the project this repo joins, not a path: gruntas project add-repo <project> (gruntas projects lists them)",
            ));
        }
        [] | [_] => {
            return Err(fail(
                "missing_argument",
                "name the project this repo joins: gruntas project add-repo <project> (gruntas projects lists them)",
            ));
        }
        _ => {
            return Err(fail(
                "unexpected_argument",
                format!(
                    "gruntas project add-repo takes one project, and got {:?}",
                    args.join(" ")
                ),
            ));
        }
    };
    super::chain::need_person(
        ctx,
        "gruntas project add-repo puts this repo's lists in another project (an agent proposes it with gruntas_ask's group instead)",
        false,
    )?;
    // Whether either side is shared is told by this person's workspace.
    super::synced::install_store_lists(ctx);
    let origin = this_repo()?;
    let dir = daemon_dir(ctx.io.env)?;
    let shared = crate::cli::store_lists();
    let target = named(ctx.io.env, shared.as_ref(), name, Vec::new())?;
    let catalog = projects::catalog(
        &dir,
        shared.as_ref(),
        &Resolver::default(),
        vec![origin.clone(), target.origin.clone()],
    );
    let record =
        projects::add_repo(&dir, shared.as_ref(), &target, &catalog, &origin).map_err(|why| {
            fail(
                if why.contains("already") {
                    "already_grouped"
                } else {
                    "not_grouped"
                },
                why,
            )
        })?;
    say_notices(ctx);
    let line = format!(
        "This repo ({origin}) is part of {} now: its lists show there, each still its own. To undo: gruntas project remove-repo",
        record.alias
    );
    grouped(ctx, &target, &record, &origin, line)
}

/// `gruntas project remove-repo` (D14): splits the repository the current
/// directory is in back out of its project. No list is rewritten.
///
/// `gruntas project remove-repo <origin>` splits that repo out of this
/// directory's project instead: the way out of a fork's upstream joined
/// silently (D15), whose clone may not be on this machine.
pub(super) fn remove_repo(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let typed = match args {
        [] => None,
        [o] if !o.trim().is_empty() => Some(o.trim()),
        _ => {
            return Err(fail(
                "unexpected_argument",
                format!(
                    "gruntas project remove-repo takes at most one origin, and got {:?}",
                    args.join(" ")
                ),
            ));
        }
    };
    super::chain::need_person(
        ctx,
        "gruntas project remove-repo takes a repo's lists out of its project",
        false,
    )?;
    super::synced::install_store_lists(ctx);
    let origin = match typed {
        None => this_repo()?,
        Some(typed) => {
            let origin = Resolver::default()
                .canonical_name(typed)
                .filter(|o| !project::is_local(o))
                .ok_or_else(|| {
                    fail(
                        "bad_origin",
                        format!(
                            "{} is not a repo's origin, like github.com/acme/app",
                            gruntas_client::lists::clean(typed)
                        ),
                    )
                })?;
            let (_, _, known, _) = this_one(ctx)?;
            if !known.holds(&origin) {
                return Err(fail(
                    "not_grouped",
                    format!("{origin} is not part of {}", known.shown()),
                ));
            }
            origin
        }
    };
    let dir = daemon_dir(ctx.io.env)?;
    let shared = crate::cli::store_lists();
    let (record, known) = projects::remove_repo(&dir, shared.as_ref(), &origin)
        .map_err(|why| fail("not_grouped", why))?;
    say_notices(ctx);
    let line = format!(
        "{} ({origin}) is a project of its own again, out of {}. Its lists are as they were.",
        if typed.is_some() {
            "That repo"
        } else {
            "This repo"
        },
        record.alias
    );
    grouped(ctx, &known, &record, &origin, line)
}

/// `gruntas project ignore <origin>` (D15): the repository at `origin` is
/// never again suggested as part of this directory's project.
pub(super) fn ignore(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let typed = match args {
        [o] if !o.trim().is_empty() => o.trim(),
        [] | [_] => {
            return Err(fail(
                "missing_argument",
                "name the repo's origin a suggestion named: gruntas project ignore <origin>",
            ));
        }
        _ => {
            return Err(fail(
                "unexpected_argument",
                format!(
                    "gruntas project ignore takes one origin, and got {:?}",
                    args.join(" ")
                ),
            ));
        }
    };
    super::chain::need_person(
        ctx,
        "gruntas project ignore stops a repo being suggested for this project",
        false,
    )?;
    let origin = Resolver::default()
        .canonical_name(typed)
        .filter(|o| !project::is_local(o))
        .ok_or_else(|| {
            fail(
                "bad_origin",
                format!(
                    "{} is not a repo's origin, like github.com/acme/app",
                    gruntas_client::lists::clean(typed)
                ),
            )
        })?;
    let (dir, shared, known, _) = this_one(ctx)?;
    if known.holds(&origin) {
        return Err(Problem::new(
            "already_grouped",
            format!("{origin} is part of {}", known.shown()),
        )
        .fix_elsewhere(
            "To split it out, in that repo",
            "gruntas project remove-repo",
        )
        .into());
    }
    let record = projects::ignore(&dir, shared.as_ref(), &known, &origin)
        .map_err(|why| fail("not_recorded", why))?;
    say_notices(ctx);
    shown(
        ctx,
        &known,
        &record,
        format!("{origin} won't be suggested for {} again", record.alias),
    )
}

fn grouped(
    ctx: &mut Ctx,
    known: &Known,
    record: &gruntas_client::store::project::ProjectRecord,
    origin: &str,
    line: String,
) -> Result<(), Error> {
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{line}");
        return Ok(());
    }
    let id = known.id.clone().filter(|_| !known.is_local());
    let repos: Vec<&str> = record.repos.iter().map(|r| r.current()).collect();
    ctx.emit(&json!({"id": id, "alias": record.alias, "repo": origin, "repos": repos}).to_string())
}
