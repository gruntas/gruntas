//! `gruntas project share | requests | approve | follow | mute | publish |
//! restrict | open | leave` and `gruntas workspace use --here` (the
//! projects spec, R-PRJ-22, R-PRJ-24, R-PRJ-25, R-PRJ-27, D23–D25, D30,
//! D33). What they do is
//! `gruntas_harness::sync::project_share`; here is this machine's keys,
//! the project the directory resolves to, the prompts and the copy.

use super::Ctx;
use super::people::{Held, held, now, refusal};
use super::sync::keystore;
use crate::output::Format;
use crate::output::problem::Problem;
use gruntas_api::{Error, fail};
use gruntas_client::e2e::DeviceKey;
use gruntas_client::project::{self, Resolution};
use gruntas_harness::sync::project_share::{self as share, Left, Prefs, Shared, Target, Workspace};
use serde_json::json;

pub(super) fn device_key(ctx: &Ctx) -> Result<DeviceKey, Error> {
    keystore(ctx)?
        .device()
        .map_err(|e| fail("keys_unreadable", e))?
        .ok_or_else(|| crate::output::errors::not_set_up("This machine holds no sync keys yet"))
}

/// The project `p` names: the directory's (none, `.` or a path), else the
/// one D10 names (`cli::project::named`), else an origin as given
/// (`github.com/acme/app`).
fn target(p: Option<&str>) -> Result<Target, Error> {
    let dir = match p {
        None | Some(".") => std::env::current_dir().map_err(|e| {
            fail(
                "no_directory",
                format!("the working directory cannot be read: {e}"),
            )
        })?,
        Some(p) if p.starts_with('/') || p.starts_with("./") => std::path::PathBuf::from(p),
        Some(p) if p.starts_with("~/") => std::env::home_dir().unwrap_or_default().join(&p[2..]),
        Some(origin) => {
            // Named by D10 among the person's projects (an alias, any of its
            // origins, the end of its path); an origin no project of theirs
            // holds yet is taken as given.
            let env = |k: &str| std::env::var(k).unwrap_or_default();
            return match super::named(&env, None, origin.trim(), Vec::new()) {
                Ok(k) if k.is_local() => Err(local_project()),
                Ok(k) => Ok(Target {
                    origin: k.origin,
                    name: k.name,
                    alias: k.alias,
                    also: Vec::new(),
                }),
                Err(e) => Err(e),
            };
        }
    };
    match project::resolve(&dir) {
        Resolution::Project(p) => Ok(Target {
            origin: p.origin,
            name: p.alias.clone(),
            alias: p.alias,
            also: Vec::new(),
        }),
        Resolution::Local(_) => Err(local_project()),
        Resolution::Unresolved(_) => Err(Problem::new(
            "unresolved",
            "This repo has several remotes and none is origin",
        )
        .fix("Pick one", "gruntas project remote <name>")
        .into()),
        Resolution::NotARepo => Err(Problem::new("not_a_repo", "Not in a git repository")
            .why("Run this in the project's repo, or name the project")
            .fix("Name it", "gruntas project share github.com/acme/app")
            .into()),
    }
}

/// A repo with no remote: it stays on this machine.
fn local_project() -> Error {
    Problem::new(
        "local_project",
        "A repo with no remote stays on this machine and can't be shared",
    )
    .fix("Add an origin first", "git remote add origin <url>")
    .into()
}

/// After an admin's invite: the workspace key wrapped to the newcomer, when
/// this machine holds it, so they read the shared projects at once.
pub(super) fn welcome(ctx: &Ctx, me: &gruntas_harness::sync::people::Me, ws: &str) {
    let Ok(dk) = device_key(ctx) else { return };
    if let Ok(w) = share::read(me, &dk, ws) {
        let _ = share::wrap_missing(me, &w);
    }
}

/// The notices queued for this machine, shown once each (D30, D33), then
/// any shared project's rename waiting for this admin's answer (D8).
pub(super) fn show_notices(ctx: &mut Ctx) {
    let Ok(home) = super::chain::home(ctx) else {
        return;
    };
    for line in share::take_notices(&home) {
        let _ = writeln!(ctx.io.stderr, "{line}");
    }
    ask_renames(ctx, &home);
}

/// Each shared project's rename waiting here (D8, D33): asked when a
/// person is at the terminal (never an agent's, whatever its terminal),
/// "renamed" the default; else shown as waiting, renamed meanwhile. An
/// admin's yes signs the new origin onto the people list; a no makes the
/// new origin a project of its own.
fn ask_renames(ctx: &mut Ctx, home: &std::path::Path) {
    let asks = Prefs::load(home).asks;
    if asks.is_empty() {
        return;
    }
    let person = super::origin::of(ctx) == super::origin::Origin::Person
        && super::interactive(ctx)
        && super::chain::attended(ctx);
    for r in asks {
        if !person {
            let _ = writeln!(ctx.io.stderr, "{}", share::rename_pending_line(&r));
            continue;
        }
        let Ok(renamed) = super::input::here::yes_no(&share::rename_question(&r), Some(true))
        else {
            let _ = writeln!(ctx.io.stderr, "{}", share::rename_pending_line(&r));
            continue;
        };
        // A no takes back what went to the project under the new origin:
        // the person's lists of it go to their own store.
        let personal = (!renamed)
            .then(|| super::synced::shared_lists(ctx).ok())
            .flatten();
        if !renamed && personal.is_none() {
            let _ = writeln!(
                ctx.io.stderr,
                "gruntas: {}'s rename is still waiting: your lists can't be reached to take them back. Try again later",
                r.alias
            );
            continue;
        }
        let answered = held(ctx, "a shared project's rename").and_then(|h| {
            let (_, _, name) = h.open()?;
            share::answer_rename(
                &h.me(&name),
                &device_key(ctx)?,
                &h.workspace,
                &r,
                renamed,
                personal.as_ref(),
                now(),
            )
            .map_err(refusal)
        });
        match answered {
            Ok(true) => {
                let _ = writeln!(
                    ctx.io.stderr,
                    "{} follows {} now, for everyone in the workspace. Lists and rules stay with it.",
                    r.alias, r.new
                );
            }
            Ok(false) if renamed => {
                let _ = writeln!(ctx.io.stderr, "{}", share::rename_member_line(&r));
            }
            Ok(false) => {
                if let Ok(dir) = gruntas_harness::daemon::dir(ctx.io.env) {
                    gruntas_harness::sync::projects::split(
                        &dir,
                        crate::cli::store_lists().as_ref(),
                        &r.was,
                        &r.new,
                    );
                }
                let _ = writeln!(
                    ctx.io.stderr,
                    "{} is a project of its own now; {} stays {}.",
                    r.new, r.alias, r.was
                );
            }
            Err(e) => {
                let _ = writeln!(
                    ctx.io.stderr,
                    "gruntas: {}'s rename is still waiting: {}",
                    r.alias,
                    e.fix()
                );
            }
        }
    }
}

fn workspace(ctx: &Ctx, h: &Held) -> Result<Workspace, Error> {
    let (_, _, name) = h.open()?;
    share::read(&h.me(&name), &device_key(ctx)?, &h.workspace).map_err(refusal)
}

/// `gruntas project share [p]`: an admin's device shares it with the
/// workspace, open, once asked; a member's files a request to the admins.
pub(super) fn share(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    show_notices(ctx);
    let yes = args.iter().any(|a| a == "--yes" || a == "-y");
    let p = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(String::as_str);
    if args.len() > usize::from(yes) + usize::from(p.is_some()) {
        return Err(fail(
            "bad_argument",
            "usage: gruntas project share [<project>] [--yes]",
        ));
    }
    let mut t = target(p)?;
    let h = held(ctx, "gruntas project share")?;
    let (state, _, name) = h.open()?;
    let me = h.me(&name);
    let admin = matches!(&state, gruntas_harness::sync::people::State::Pinned(l) if l.is_admin(&h.chain.root()));
    // Its other repos and the detected siblings (projects D15), offered in
    // the same prompt to a person at a terminal; with --yes, or asked by no
    // one, the repos already grouped alone — a sibling joins only on a
    // person's yes.
    let (grouped, suggested) = gruntas_harness::daemon::dir(ctx.io.env)
        .map(|d| {
            gruntas_harness::sync::suggestions::to_share(
                &d,
                crate::cli::store_lists().as_ref(),
                &t.origin,
            )
        })
        .unwrap_or_default();
    // An agent never shares a project (D17): a person at a terminal says yes.
    if admin && !yes {
        super::chain::need_person(
            ctx,
            "gruntas project share lets everyone in your workspace see this project's lists, decisions and who is working on what",
            false,
        )?;
        let question = format!(
            "Share {} with {}? Everyone in {} will see its lists, decisions and who is working on what, never transcripts.",
            t.alias, h.workspace_name, h.workspace_name
        );
        if !super::input::confirm(
            ctx,
            &crate::output::problem::Question::yes_no("share", question)
                .default("y")
                .person_only(),
            None,
        )? {
            return Err(crate::output::errors::cancelled());
        }
    }
    let siblings: Vec<String> = grouped.iter().chain(&suggested).cloned().collect();
    t.also = if siblings.is_empty() || yes || !super::chain::attended(ctx) {
        grouped
    } else {
        let q = crate::output::problem::Question::yes_no(
            "also",
            format!(
                "Also share these repos as part of {}: {}?",
                t.alias,
                siblings.join(", ")
            ),
        )
        .default("y")
        .person_only();
        let also = super::input::confirm(ctx, &q, None)?;
        if also { siblings } else { Vec::new() }
    };
    let dk = device_key(ctx)?;
    let done =
        share::share(&me, &dk, &h.workspace, &h.workspace_name, &t, now()).map_err(refusal)?;
    let summary = match &done {
        Shared::Shared { .. } => {
            // This person's own unfinished lists move into the project now
            // (D28); their other machines' daemons do the same when they
            // next read the list.
            move_lists(ctx, &h, &me, &dk, &t.origin);
            format!(
                "Shared {} with {} (open). Only some people: gruntas project restrict <cluster>",
                t.alias, h.workspace_name
            )
        }
        Shared::Requested { .. } => format!(
            "Asked {}'s admins to share {}. It shows in gruntas projects when one says yes.",
            h.workspace_name, t.alias
        ),
    };
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    let data = match done {
        Shared::Shared { project, readers } => {
            json!({ "shared": true, "project": gruntas_client::e2e::hex(&project), "origin": t.origin, "alias": t.alias, "readers": readers })
        }
        Shared::Requested { id } => {
            json!({ "shared": false, "request": id, "origin": t.origin, "alias": t.alias })
        }
    };
    super::sessions::emit_data(ctx, data, summary)
}

fn move_lists(
    ctx: &mut Ctx,
    h: &Held,
    me: &gruntas_harness::sync::people::Me,
    dk: &DeviceKey,
    origin: &str,
) {
    let Ok(w) = share::read(me, dk, &h.workspace) else {
        return;
    };
    let Some(p) = w.find(origin) else { return };
    let Ok(personal) = super::synced::shared_lists(ctx) else {
        return;
    };
    let store = share::ProjectStore::open(me, &w, &p);
    if let Err(e) = share::adopt(&w, &p, &store, &personal) {
        let _ = writeln!(
            ctx.io.stderr,
            "gruntas: your lists could not all move into the project yet ({e}); they move when this machine's daemon next runs"
        );
    }
}

/// `gruntas project requests`: members' share requests, for an admin.
pub(super) fn requests(ctx: &mut Ctx) -> Result<(), Error> {
    show_notices(ctx);
    let h = held(ctx, "gruntas project requests")?;
    let (_, _, name) = h.open()?;
    let open = share::requests(&h.me(&name), &device_key(ctx)?, &h.workspace).map_err(refusal)?;
    if ctx.format == Format::Human {
        if open.is_empty() {
            let _ = writeln!(ctx.io.stdout, "No one has asked to share a project.");
        }
        for r in &open {
            let short = r.id.trim_start_matches("shr_");
            let _ = writeln!(
                ctx.io.stdout,
                "{} asks to share {} ({}{}) · yes: gruntas project approve {short}",
                r.who,
                r.target.alias,
                r.target.origin,
                also(&r.target.also)
            );
        }
        return Ok(());
    }
    let rows: Vec<_> = open.iter().map(|r| json!({ "id": r.id, "who": r.who, "origin": r.target.origin, "alias": r.target.alias, "also": r.target.also })).collect();
    super::sessions::emit_data(
        ctx,
        json!({ "requests": rows }),
        format!("{} share requests", rows.len()),
    )
}

/// `gruntas project approve <id>`: an admin's one-step yes.
pub(super) fn approve(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    show_notices(ctx);
    let [id] = args else {
        return Err(fail(
            "bad_argument",
            "usage: gruntas project approve <request>",
        ));
    };
    super::chain::need_person(
        ctx,
        "gruntas project approve shares a project with everyone in your workspace",
        false,
    )?;
    let h = held(ctx, "gruntas project approve")?;
    let (_, _, name) = h.open()?;
    let (r, _) = share::approve(
        &h.me(&name),
        &device_key(ctx)?,
        &h.workspace,
        &h.workspace_name,
        id,
        now(),
    )
    .map_err(refusal)?;
    let summary = format!(
        "Shared {} ({}{}) with {} (open), as {} asked.",
        r.target.alias,
        r.target.origin,
        also(&r.target.also),
        h.workspace_name,
        r.who
    );
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(
        ctx,
        json!({ "shared": true, "origin": r.target.origin, "alias": r.target.alias, "also": r.target.also }),
        summary,
    )
}

/// A share's other repos (projects D15), after its own origin: every one
/// the request carries is named before an admin says yes.
fn also(origins: &[String]) -> String {
    origins.iter().map(|o| format!(" + {o}")).collect()
}

/// The shared project `p` names (the directory's when none), its id and
/// alias.
fn shared(ctx: &Ctx, p: Option<&str>) -> Result<(String, String), Error> {
    let t = target(p)?;
    let h = held(ctx, "gruntas project")?;
    let w = workspace(ctx, &h)?;
    let found = w.find(&t.origin).ok_or_else(|| {
        Error::from(
            Problem::new(
                "not_shared",
                format!("{} isn't shared with {}", t.alias, h.workspace_name),
            )
            .fix("An admin shares it", "gruntas project share"),
        )
    })?;
    Ok((found.hex(), t.alias))
}

/// `gruntas project follow|mute [p]` (D25, R-PRJ-24): this machine's own
/// preference, changing nobody's access.
pub(super) fn follow(ctx: &mut Ctx, on: bool, args: &[String]) -> Result<(), Error> {
    show_notices(ctx);
    let (id, alias) = shared(ctx, args.first().map(String::as_str))?;
    let home = super::chain::home(ctx)?;
    let mut prefs = Prefs::load(&home);
    prefs.follow.insert(id, on);
    prefs.save(&home).map_err(|e| fail("prefs_unsaved", e))?;
    let summary = if on {
        format!("Following {alias}.")
    } else {
        format!("Muted {alias}: it sorts last in gruntas projects.")
    };
    let _ = writeln!(ctx.io.stdout, "{summary}");
    Ok(())
}

/// `gruntas project publish on|off [p]` (D30): whether this machine's work
/// on a shared project is published to its readers, or kept personal.
pub(super) fn publish(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    show_notices(ctx);
    let (on, p) = match args {
        [s, rest @ ..] if (s == "on" || s == "off") && rest.len() <= 1 => {
            (s == "on", rest.first().map(String::as_str))
        }
        _ => {
            return Err(fail(
                "bad_argument",
                "usage: gruntas project publish on|off [<project>]",
            ));
        }
    };
    let (id, alias) = shared(ctx, p)?;
    let home = super::chain::home(ctx)?;
    let mut prefs = Prefs::load(&home);
    prefs.set_publishing(&id, on);
    prefs.save(&home).map_err(|e| fail("prefs_unsaved", e))?;
    let summary = if on {
        format!("This machine publishes its agents' status on {alias} again.")
    } else {
        format!(
            "This machine keeps its work on {alias} personal: nothing from here is published to its readers."
        )
    };
    let _ = writeln!(ctx.io.stdout, "{summary}");
    Ok(())
}

/// After an admin changes a cluster's people: each project restricted to it
/// gets its key made again for those left, or wrapped to the newcomer, at
/// once (R-PRJ-25), when this machine reads the workspace.
pub(super) fn after_cluster_change(ctx: &Ctx, me: &gruntas_harness::sync::people::Me, ws: &str) {
    let Ok(dk) = device_key(ctx) else { return };
    if let Ok(w) = share::read(me, &dk, ws) {
        share::keep(me, &dk, w, now());
    }
}

/// `gruntas project restrict <cluster> [p]` (D25, R-PRJ-25): an admin's,
/// on Business.
pub(super) fn restrict(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    show_notices(ctx);
    let (cluster, p) = match args {
        [c] => (c.trim(), None),
        [c, p] => (c.trim(), Some(p.as_str())),
        _ => {
            return Err(fail(
                "bad_argument",
                "usage: gruntas project restrict <cluster> [<project>]",
            ));
        }
    };
    gruntas_client::people_list::check_cluster(cluster)
        .map_err(|why| fail("bad_argument", format!("{cluster:?} {why}")))?;
    // An agent never changes who can read a project (D17).
    super::chain::need_person(
        ctx,
        "gruntas project restrict changes who can read a project",
        false,
    )?;
    let t = target(p)?;
    let h = held(ctx, "gruntas project restrict")?;
    let (_, _, name) = h.open()?;
    let readers = share::restrict(
        &h.me(&name),
        &device_key(ctx)?,
        &h.workspace,
        &h.workspace_name,
        &t.origin,
        cluster,
        now(),
    )
    .map_err(refusal)?;
    let summary = format!(
        "Restricted {} to {cluster}: {readers} {} can read it; everyone in {} still sees its name. Open it again: gruntas project open",
        t.alias,
        if readers == 1 { "person" } else { "people" },
        h.workspace_name
    );
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(
        ctx,
        json!({ "origin": t.origin, "alias": t.alias, "restricted": cluster, "readers": readers }),
        summary,
    )
}

/// `gruntas project open [p]` (D25): an admin's.
pub(super) fn open(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    show_notices(ctx);
    if args.len() > 1 {
        return Err(fail(
            "bad_argument",
            "usage: gruntas project open [<project>]",
        ));
    }
    super::chain::need_person(
        ctx,
        "gruntas project open changes who can read a project",
        false,
    )?;
    let t = target(args.first().map(String::as_str))?;
    let h = held(ctx, "gruntas project open")?;
    let (_, _, name) = h.open()?;
    let readers = share::open(
        &h.me(&name),
        &device_key(ctx)?,
        &h.workspace,
        &t.origin,
        now(),
    )
    .map_err(refusal)?;
    let summary = format!(
        "Opened {} to everyone in {} ({readers} {}).",
        t.alias,
        h.workspace_name,
        if readers == 1 { "person" } else { "people" }
    );
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(
        ctx,
        json!({ "origin": t.origin, "alias": t.alias, "restricted": null, "readers": readers }),
        summary,
    )
}

/// `gruntas project leave [p]` (D30): an open project unfollowed; a
/// restricted one left on this machine at once, its removal filed for an
/// admin.
pub(super) fn leave(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    show_notices(ctx);
    if args.len() > 1 {
        return Err(fail(
            "bad_argument",
            "usage: gruntas project leave [<project>]",
        ));
    }
    super::chain::need_person(
        ctx,
        "gruntas project leave takes you out of a project, and only an admin lets you back",
        false,
    )?;
    let t = target(args.first().map(String::as_str))?;
    let h = held(ctx, "gruntas project leave")?;
    let (_, _, name) = h.open()?;
    let lists = gruntas_harness::daemon::dir(ctx.io.env).ok();
    let personal = super::synced::shared_lists(ctx).ok();
    let done = share::leave(
        &h.me(&name),
        &device_key(ctx)?,
        &h.workspace,
        &t.origin,
        lists.as_deref(),
        personal.as_ref(),
        now(),
    )
    .map_err(refusal)?;
    let summary = match done {
        Left::Unfollowed => format!(
            "Unfollowed {}: it sorts last in gruntas projects. Follow it again: gruntas project follow",
            t.alias
        ),
        Left::Left { signed: true } => format!(
            "Left {}. This machine publishes nothing more to it; only an admin can let you back.",
            t.alias
        ),
        Left::Left { signed: false } => format!(
            "Left {}. This machine publishes nothing more to it, and an admin's machine signs your leaving when it next runs; only an admin can let you back.",
            t.alias
        ),
    };
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(
        ctx,
        json!({ "origin": t.origin, "alias": t.alias, "left": matches!(done, Left::Left { .. }) }),
        summary,
    )
}

/// `gruntas workspace use --here [<workspace>]` (D24): this repository's
/// work goes to that workspace on this machine — the key's when none is
/// named.
pub(super) fn use_here(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let ws = match args {
        [here] if here == "--here" => None,
        [here, ws] | [ws, here] if here == "--here" => Some(ws.clone()),
        _ => {
            return Err(fail(
                "bad_argument",
                "usage: gruntas workspace use --here [<workspace>]",
            ));
        }
    };
    let t = target(None)?;
    let h = held(ctx, "gruntas workspace use --here")?;
    let ws = ws.unwrap_or_else(|| h.workspace.clone());
    let home = super::chain::home(ctx)?;
    let mut prefs = Prefs::load(&home);
    prefs.here.insert(t.origin, ws.clone());
    prefs.save(&home).map_err(|e| fail("prefs_unsaved", e))?;
    let _ = writeln!(
        ctx.io.stdout,
        "{}'s work goes to {ws} on this machine.",
        t.alias
    );
    Ok(())
}
