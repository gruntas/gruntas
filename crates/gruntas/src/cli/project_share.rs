//! `gruntas project share | requests | approve | follow | mute | publish`
//! and `gruntas workspace use --here` (the projects spec, R-PRJ-22,
//! R-PRJ-24, R-PRJ-27, D23–D25, D30, D33). What they do is
//! `gruntas_harness::sync::project_share`; here is this machine's keys,
//! the project the directory resolves to, the prompts and the copy.

use super::people::{held, now, refusal, Held};
use super::sync::keystore;
use super::Ctx;
use crate::output::Format;
use gruntas_api::{fail, Error};
use gruntas_client::e2e::DeviceKey;
use gruntas_client::project::{self, Resolution};
use gruntas_harness::sync::project_share::{self as share, Prefs, Shared, Target, Workspace};
use serde_json::json;

pub(super) fn device_key(ctx: &Ctx) -> Result<DeviceKey, Error> {
    keystore(ctx)?.device().map_err(|e| fail("keys_unreadable", e))?.ok_or_else(|| fail("not_set_up", "this machine has no sync keys — run `gruntas` to set sync up"))
}

/// The project `p` names: the directory's (none, `.` or a path), else the
/// one D10 names (`cli::project::named`), else an origin as given
/// (`github.com/acme/app`).
fn target(p: Option<&str>) -> Result<Target, Error> {
    let dir = match p {
        None | Some(".") => std::env::current_dir().map_err(|e| fail("no_directory", format!("the working directory cannot be read: {e}")))?,
        Some(p) if p.starts_with('/') || p.starts_with("./") => std::path::PathBuf::from(p),
        Some(p) if p.starts_with("~/") => std::env::home_dir().unwrap_or_default().join(&p[2..]),
        Some(origin) => {
            let origin = origin.trim();
            // Named by D10 among the person's projects (an alias, any of its
            // origins, the end of its path); an origin no project of theirs
            // holds yet is taken as given.
            let env = |k: &str| std::env::var(k).unwrap_or_default();
            match super::named(&env, None, origin, Vec::new()) {
                Ok(k) if k.is_local() => return Err(fail("local_project", "a repo with no remote stays on this machine and can't be shared — add an origin first: git remote add origin <url>")),
                Ok(k) => return Ok(Target { origin: k.origin, name: k.name, alias: k.alias }),
                Err(e) if !origin.contains('/') => return Err(e),
                Err(_) => {}
            }
            if !origin.contains('/') {
                return Err(fail("bad_argument", format!("name a project by its origin, like github.com/acme/{origin}, or run this in its repository")));
            }
            // Canonical first, so the alias is the repository's name.
            let origin = Target { origin: origin.to_owned(), alias: "project".into(), name: "project".into() }.canonical().map_err(refusal)?.origin;
            let alias = project::default_alias(&origin);
            return Ok(Target { name: alias.clone(), alias, origin });
        }
    };
    match project::resolve(&dir) {
        Resolution::Project(p) => Ok(Target { origin: p.origin, name: p.alias.clone(), alias: p.alias }),
        Resolution::Local(_) => Err(fail("local_project", "a repo with no remote stays on this machine and can't be shared — add an origin first: git remote add origin <url>")),
        Resolution::Unresolved(_) => Err(fail("unresolved", "This repo has several remotes and none is origin — pick one: gruntas project remote <name>")),
        Resolution::NotARepo => Err(fail("not_a_repo", "not in a git repository — run this in the project's repo, or name it: gruntas project share github.com/acme/app")),
    }
}

/// After an admin's invite: the workspace key wrapped to the newcomer, when
/// this machine holds it, so they read the shared projects at once.
pub(super) fn welcome(ctx: &Ctx, me: &gruntas_harness::sync::people::Me, ws: &str) {
    let Ok(dk) = device_key(ctx) else { return };
    if let Ok(w) = share::read(me, &dk, ws) {
        let _ = share::wrap_missing(me, &w);
    }
}

/// The notices queued for this machine, shown once each (D30, D33).
pub(super) fn show_notices(ctx: &mut Ctx) {
    let Ok(home) = super::chain::home(ctx) else { return };
    for line in share::take_notices(&home) {
        let _ = writeln!(ctx.io.stderr, "{line}");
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
    let p = args.iter().find(|a| !a.starts_with('-')).map(String::as_str);
    if args.len() > usize::from(yes) + usize::from(p.is_some()) {
        return Err(fail("bad_argument", "usage: gruntas project share [<project>] [--yes]"));
    }
    let t = target(p)?;
    let h = held(ctx, "`gruntas project share`")?;
    let (state, _, name) = h.open()?;
    let me = h.me(&name);
    let admin = matches!(&state, gruntas_harness::sync::people::State::Pinned(l) if l.is_admin(&h.chain.root()));
    // An agent never shares a project (D17): a person at a terminal says yes.
    if admin && !yes {
        super::chain::need_person(ctx, "`gruntas project share` lets everyone in your workspace see this project's lists, decisions and who is working on what", false)?;
        let question = format!("Share {} with {}? Everyone in {} will see its lists, decisions and who is working on what — never transcripts.", t.alias, h.workspace_name, h.workspace_name);
        if !inquire::Confirm::new(&question).with_default(true).prompt().map_err(|_| fail("selection_cancelled", "not answered, so nothing was shared"))? {
            return Err(fail("selection_cancelled", "nothing was shared"));
        }
    }
    let dk = device_key(ctx)?;
    let done = share::share(&me, &dk, &h.workspace, &h.workspace_name, &t, now()).map_err(refusal)?;
    let summary = match &done {
        Shared::Shared { .. } => {
            // This person's own unfinished lists move into the project now
            // (D28); their other machines' daemons do the same when they
            // next read the list.
            move_lists(ctx, &h, &me, &dk, &t.origin);
            format!("Shared {} with {} (open). Only some people: gruntas project restrict <cluster>", t.alias, h.workspace_name)
        }
        Shared::Requested { .. } => format!("Asked {}'s admins to share {} — it shows in gruntas projects when one says yes.", h.workspace_name, t.alias),
    };
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    let data = match done {
        Shared::Shared { project, readers } => json!({ "shared": true, "project": gruntas_client::e2e::hex(&project), "origin": t.origin, "alias": t.alias, "readers": readers }),
        Shared::Requested { id } => json!({ "shared": false, "request": id, "origin": t.origin, "alias": t.alias }),
    };
    super::sessions::emit_data(ctx, data, summary)
}

fn move_lists(ctx: &mut Ctx, h: &Held, me: &gruntas_harness::sync::people::Me, dk: &DeviceKey, origin: &str) {
    let Ok(w) = share::read(me, dk, &h.workspace) else { return };
    let Some(p) = w.find(origin) else { return };
    let Ok(personal) = super::synced::shared_lists(ctx) else { return };
    let store = share::ProjectStore::open(me, &w, &p);
    if let Err(e) = share::adopt(&w, &p, &store, &personal) {
        let _ = writeln!(ctx.io.stderr, "gruntas: your lists could not all move into the project yet ({e}); they move when this machine's daemon next runs");
    }
}

/// `gruntas project requests`: members' share requests, for an admin.
pub(super) fn requests(ctx: &mut Ctx) -> Result<(), Error> {
    show_notices(ctx);
    let h = held(ctx, "`gruntas project requests`")?;
    let (_, _, name) = h.open()?;
    let open = share::requests(&h.me(&name), &device_key(ctx)?, &h.workspace).map_err(refusal)?;
    if ctx.format == Format::Human {
        if open.is_empty() {
            let _ = writeln!(ctx.io.stdout, "No one has asked to share a project.");
        }
        for r in &open {
            let short = r.id.trim_start_matches("shr_");
            let _ = writeln!(ctx.io.stdout, "{} asks to share {} ({}) — yes: gruntas project approve {short}", r.who, r.target.alias, r.target.origin);
        }
        return Ok(());
    }
    let rows: Vec<_> = open.iter().map(|r| json!({ "id": r.id, "who": r.who, "origin": r.target.origin, "alias": r.target.alias })).collect();
    super::sessions::emit_data(ctx, json!({ "requests": rows }), format!("{} share requests", rows.len()))
}

/// `gruntas project approve <id>`: an admin's one-step yes.
pub(super) fn approve(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    show_notices(ctx);
    let [id] = args else { return Err(fail("bad_argument", "usage: gruntas project approve <request>")) };
    super::chain::need_person(ctx, "`gruntas project approve` shares a project with everyone in your workspace", false)?;
    let h = held(ctx, "`gruntas project approve`")?;
    let (_, _, name) = h.open()?;
    let (r, _) = share::approve(&h.me(&name), &device_key(ctx)?, &h.workspace, &h.workspace_name, id, now()).map_err(refusal)?;
    let summary = format!("Shared {} with {} (open), as {} asked.", r.target.alias, h.workspace_name, r.who);
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(ctx, json!({ "shared": true, "origin": r.target.origin, "alias": r.target.alias }), summary)
}

/// The shared project `p` names (the directory's when none), its id and
/// alias.
fn shared(ctx: &Ctx, p: Option<&str>) -> Result<(String, String), Error> {
    let t = target(p)?;
    let h = held(ctx, "`gruntas project`")?;
    let w = workspace(ctx, &h)?;
    let found = w.find(&t.origin).ok_or_else(|| fail("not_shared", format!("{} isn't shared with {} — an admin shares it: gruntas project share", t.alias, h.workspace_name)))?;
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
    let summary = if on { format!("Following {alias}.") } else { format!("Muted {alias}: it sorts last in gruntas projects.") };
    let _ = writeln!(ctx.io.stdout, "{summary}");
    Ok(())
}

/// `gruntas project publish on|off [p]` (D30): whether this machine's work
/// on a shared project is published to its readers, or kept personal.
pub(super) fn publish(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    show_notices(ctx);
    let (on, p) = match args {
        [s, rest @ ..] if (s == "on" || s == "off") && rest.len() <= 1 => (s == "on", rest.first().map(String::as_str)),
        _ => return Err(fail("bad_argument", "usage: gruntas project publish on|off [<project>]")),
    };
    let (id, alias) = shared(ctx, p)?;
    let home = super::chain::home(ctx)?;
    let mut prefs = Prefs::load(&home);
    prefs.set_publishing(&id, on);
    prefs.save(&home).map_err(|e| fail("prefs_unsaved", e))?;
    let summary = if on { format!("This machine publishes its agents' status on {alias} again.") } else { format!("This machine keeps its work on {alias} personal: nothing from here is published to its readers.") };
    let _ = writeln!(ctx.io.stdout, "{summary}");
    Ok(())
}

/// `gruntas workspace use --here [<workspace>]` (D24): this repository's
/// work goes to that workspace on this machine — the key's when none is
/// named.
pub(super) fn use_here(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let ws = match args {
        [here] if here == "--here" => None,
        [here, ws] | [ws, here] if here == "--here" => Some(ws.clone()),
        _ => return Err(fail("bad_argument", "usage: gruntas workspace use --here [<workspace>]")),
    };
    let t = target(None)?;
    let h = held(ctx, "`gruntas workspace use --here`")?;
    let ws = ws.unwrap_or_else(|| h.workspace.clone());
    let home = super::chain::home(ctx)?;
    let mut prefs = Prefs::load(&home);
    prefs.here.insert(t.origin, ws.clone());
    prefs.save(&home).map_err(|e| fail("prefs_unsaved", e))?;
    let _ = writeln!(ctx.io.stdout, "{}'s work goes to {ws} on this machine.", t.alias);
    Ok(())
}
