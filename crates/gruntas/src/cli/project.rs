//! `gruntas project`: the project the current directory is part of (the
//! projects spec). Each verb is one subcommand, dispatched on its own match
//! arm in `cli::mod`, so later tickets add theirs beside it.
//!
//! - `remote <name>`: reads this repository's project from that remote
//!   (D4), for a repository with several remotes and none named origin, or
//!   a fork whose origin is upstream. Remembered in the common git
//!   directory, so every worktree shares it.

use super::Ctx;
use crate::output::Format;
use gruntas_api::{fail, Error};
use gruntas_client::project::{self, Resolution};
use serde_json::json;

/// `gruntas project remote <name>`.
pub(super) fn remote(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let name = match args {
        [n] if !n.trim().is_empty() => n.trim().to_string(),
        [] => return Err(fail("missing_argument", "name one of this repo's remotes: gruntas project remote <name> (git remote lists them)")),
        _ => return Err(fail("unexpected_argument", format!("`gruntas project remote` takes one remote, and got `{}`", args.join(" ")))),
    };
    let dir = std::env::current_dir().map_err(|e| fail("no_directory", format!("the current directory can't be read: {e}")))?;
    let resolution = project::choose_remote(&dir, &name).map_err(|why| fail("bad_remote", why))?;
    let shown = match &resolution {
        Resolution::Project(p) => format!("{} ({})", p.alias, p.origin),
        Resolution::Local(l) => format!("local:{} — this remote is a local path, so the repo is a local project, this machine only", l.alias),
        Resolution::Unresolved(u) => u.line(),
        Resolution::NotARepo => project::NOT_A_REPO.into(),
    };
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "This repo's project is read from remote {name} now: {shown}");
        return Ok(());
    }
    let alias = match &resolution {
        Resolution::Project(p) => Some(p.alias.clone()),
        Resolution::Local(l) => Some(l.alias.clone()),
        _ => None,
    };
    ctx.emit(&json!({"remote": name, "project": resolution.key(), "alias": alias, "origin": resolution.project().map(|p| &p.origin)}).to_string())
}
