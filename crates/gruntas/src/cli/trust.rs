//! `gruntas trust`: which repositories a backend or the agent may run what
//! they configure in, grant, revoke and list, with no terminal needed. The
//! list is the one `-p`, the host and `sync take` read.
//!
//! `gruntas trust --chat` (Direction D13) also lets the repository take
//! sessions started from a chat, on this machine: kept in gruntas's home,
//! never in the repository, set only by a person at a terminal. `--revoke`
//! takes it back, from anywhere.

use super::Ctx;
use crate::output::Format;
use crate::output::problem::Problem;
use gruntas_api::{Error, fail};
use gruntas_harness::start_settings::{self, ChatOptIns};
use gruntas_harness::trust;
use gruntas_harness::worktree::manage;
use serde_json::json;
use std::path::PathBuf;

fn store(ctx: &Ctx) -> Result<trust::Store, Error> {
    let home = Some(ctx.env("HOME"))
        .filter(|h| !h.trim().is_empty())
        .map(PathBuf::from);
    Ok(trust::Store::new(
        Some(super::providers::gruntas_dir()?.join(trust::FILE)),
        home,
    ))
}

/// The repository `arg` (default: the working directory) belongs to,
/// canonical. A gruntas worktree is its main repository, as `-p` trusts it.
fn repository(ctx: &Ctx, arg: Option<&str>, revoke: bool) -> Result<PathBuf, Error> {
    let cwd = std::env::current_dir().map_err(|e| {
        fail(
            "no_directory",
            format!("the working directory cannot be read: {e}"),
        )
    })?;
    let dir = arg.map_or(cwd.clone(), |a| cwd.join(a));
    // A repository deleted or moved since it was trusted still has its entry
    // in `--list`: revoking it by the path listed is how it goes.
    if revoke && !dir.exists() {
        return Ok(dir);
    }
    if !dir.is_dir() {
        return Err(fail(
            "not_a_directory",
            format!("{} is not a directory", dir.display()),
        ));
    }
    let root = trust::root(&dir);
    let worktrees = gruntas_api::home::worktrees_root(ctx.io.env)
        .map(|r| manage::list(&r))
        .unwrap_or_default();
    Ok(worktrees
        .iter()
        .find(|l| !l.missing && l.path.canonicalize().is_ok_and(|p| trust::root(&p) == root))
        .map_or(root, |l| trust::root(&l.main)))
}

pub(super) fn run(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let (list, revoke) = (ctx.f.list, ctx.f.revoke);
    if list && revoke {
        return Err(fail(
            "bad_flag",
            "--list and --revoke do different things: pass one",
        ));
    }
    if list && ctx.f.chat {
        return Err(fail(
            "bad_flag",
            "--list lists the repositories that take sessions from a chat too: pass it alone",
        ));
    }
    if args.len() > 1 {
        return Err(fail(
            "unexpected_argument",
            format!(
                "gruntas trust takes one directory, and got {:?}",
                args.join(" ")
            ),
        ));
    }
    if list && !args.is_empty() {
        return Err(fail(
            "unexpected_argument",
            "gruntas trust --list lists every directory and takes no path",
        ));
    }
    let store = store(ctx)?;
    let chats = ChatOptIns::new(&super::providers::gruntas_dir()?);
    if list {
        let dirs = store.recorded().map_err(|e| fail("bad_config", e))?;
        if ctx.format != Format::Human {
            let shown: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
            let chat: Vec<String> = dirs
                .iter()
                .filter(|d| chats.opted_in(d))
                .map(|d| d.display().to_string())
                .collect();
            let summary = format!(
                "{} trusted director{}",
                dirs.len(),
                if dirs.len() == 1 { "y" } else { "ies" }
            );
            return super::sessions::emit_data(
                ctx,
                json!({ "directories": shown, "chat": chat }),
                summary,
            );
        }
        let out = &mut *ctx.io.stdout;
        if dirs.is_empty() {
            let _ = writeln!(
                out,
                "No trusted repositories. gruntas trust trusts the one you are in."
            );
        }
        for d in &dirs {
            let chat = if chats.opted_in(d) {
                " · takes sessions from a chat"
            } else {
                ""
            };
            let _ = writeln!(out, "{}{chat}", d.display());
        }
        return Ok(());
    }
    let root = repository(ctx, args.first().map(String::as_str), revoke)?;
    let shown = root.display().to_string();
    // Taking chats back only narrows: from anywhere. `--revoke` alone
    // takes them back with the trust.
    let chat_was = if revoke {
        chats
            .opt_out(&root)
            .map_err(|e| fail("trust_not_saved", e))?
    } else {
        false
    };
    if revoke && ctx.f.chat {
        if ctx.format != Format::Human {
            return super::sessions::emit_data(
                ctx,
                json!({ "directory": shown, "chat": false }),
                format!("{shown} takes no sessions from a chat"),
            );
        }
        let _ = if chat_was {
            writeln!(
                ctx.io.stdout,
                "{shown} no longer takes sessions from a chat"
            )
        } else {
            writeln!(ctx.io.stdout, "{shown} took no sessions from a chat")
        };
        return Ok(());
    }
    if revoke {
        let had = store
            .revoke(&root)
            .map_err(|e| fail("trust_not_saved", e))?;
        if ctx.format != Format::Human {
            return super::sessions::emit_data(
                ctx,
                json!({ "directory": shown, "trusted": false }),
                format!("{shown} is not trusted"),
            );
        }
        let _ = if had {
            writeln!(ctx.io.stdout, "No longer trusting {shown}")
        } else {
            writeln!(ctx.io.stdout, "{shown} was not trusted")
        };
        return Ok(());
    }
    // Sessions from a chat are let in by a person at a terminal only
    // (D13): never an agent, a script or a chat.
    let at = if ctx.f.chat {
        let person = super::origin::of(ctx) == super::origin::Origin::Person;
        let at = gruntas_client::add_machine::AtTerminal::confirm(
            ctx.io.stdin_tty,
            ctx.io.err_tty,
            !ctx.env("CI").is_empty(),
        )
        .filter(|_| person);
        Some(at.ok_or_else(|| {
            Problem::new(
                "needs_a_person",
                "Sessions from a chat are let in at a terminal only",
            )
            .fix(
                "In a terminal, in its clone, run",
                gruntas_client::direction::failure::OPT_IN_COMMAND,
            )
        })?)
    } else {
        None
    };
    // The opt-in first: one that fails leaves the repository as it was,
    // never trusted by a command that errored.
    // Taken back on failure only when this command put it there.
    let chat_before = at.is_some() && chats.opted_in(&root);
    if let Some(at) = at {
        chats
            .opt_in(&root, at)
            .map_err(|e| fail("cannot_trust", e))?;
    }
    if let Err(e) = store.trust(&root) {
        if at.is_some() && !chat_before {
            let _ = chats.opt_out(&root);
        }
        return Err(fail("cannot_trust", e));
    }
    if ctx.format != Format::Human {
        let mut data = json!({ "directory": shown, "trusted": true });
        if at.is_some() {
            data["chat"] = json!(true);
        }
        return super::sessions::emit_data(ctx, data, format!("{shown} is trusted"));
    }
    let runs = trust::what_runs(&root);
    let _ = writeln!(ctx.io.stdout, "Trusting {shown}");
    if !runs.is_empty() {
        let _ = writeln!(
            ctx.io.stdout,
            "It has {}, which a backend or gruntas's agent may now run there.",
            runs.join(", ")
        );
    }
    if at.is_some() {
        let _ = writeln!(
            ctx.io.stdout,
            "It takes sessions from a chat now, under the safe profile only, at most {} a day.",
            gruntas_client::direction::failure::CHAT_STARTS_A_DAY
        );
        if !start_settings::sandboxed() {
            let _ = writeln!(
                ctx.io.stdout,
                "This machine has no sandbox, so it runs none of them itself."
            );
        }
    }
    Ok(())
}
