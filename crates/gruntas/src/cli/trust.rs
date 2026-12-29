//! `gruntas trust`: which repositories a backend or the agent may run what
//! they configure in, grant, revoke and list, with no terminal needed. The
//! list is the one `-p`, the host and `sync take` read.
//!
//! `gruntas trust --chat` (Direction D13) also lets the repository take
//! sessions started from a chat, on this machine: kept in gruntas's home,
//! never in the repository, given only by a person at a terminal, for
//! `failure::OPT_IN_DAYS` days, and renewed by the same command. `--list`
//! says when each ends. `--revoke` takes it back, from anywhere.
//!
//! `gruntas trust --ship-check <command>` (OC12) sets the command that makes
//! the repository's missing checks pass before gruntas merges a pull request
//! the person approved: kept in gruntas's home, set only by a person at a
//! terminal, since it runs the approved code as them, outside any sandbox.
//! `--ship-check off` takes it back, from anywhere.
//!
//! `gruntas trust --ship-step <name>=<command>` (OC13) names a step that comes
//! after a merge, like deploy or release, which the chat offers and a person
//! approves each time. Kept beside the check command, and set and taken back
//! (`<name>=off`) only by a person at a terminal. `--list` says them.

use super::Ctx;
use crate::output::problem::Problem;
use crate::output::Format;
use gruntas_api::{fail, Error};
use gruntas_client::add_machine::AtTerminal;
use gruntas_client::direction::failure::{CHAT_STARTS_A_DAY, OPT_IN_COMMAND, OPT_IN_DAYS};
use gruntas_client::direction::policy::OptIn;
use gruntas_harness::start_settings::{self, ChatOptIns};
use gruntas_harness::ship_checks::ShipChecks;
use gruntas_harness::trust;
use gruntas_harness::worktree::manage;
use serde_json::json;
use std::path::PathBuf;

fn store(ctx: &Ctx) -> Result<trust::Store, Error> {
    let home = Some(ctx.env("HOME")).filter(|h| !h.trim().is_empty()).map(PathBuf::from);
    Ok(trust::Store::new(Some(super::providers::gruntas_dir()?.join(trust::FILE)), home))
}

/// The repository `arg` (default: the working directory) belongs to,
/// canonical. A gruntas worktree is its main repository, as `-p` trusts it.
fn repository(ctx: &Ctx, arg: Option<&str>, revoke: bool) -> Result<PathBuf, Error> {
    let cwd = std::env::current_dir().map_err(|e| fail("no_directory", format!("the working directory cannot be read: {e}")))?;
    let dir = arg.map_or(cwd.clone(), |a| cwd.join(a));
    // A repository deleted or moved since it was trusted still has its entry
    // in `--list`: revoking it by the path listed is how it goes.
    if revoke && !dir.exists() {
        return Ok(dir);
    }
    if !dir.is_dir() {
        return Err(fail("not_a_directory", format!("{} is not a directory", dir.display())));
    }
    let root = trust::root(&dir);
    // Not judged: that takes git in every worktree on the machine, those a
    // chat's commands are running in now too, for nothing asked here.
    let worktrees = gruntas_api::home::worktrees_root(ctx.io.env).map(|r| manage::listed(&r, false)).unwrap_or_default();
    Ok(worktrees.iter().find(|l| !l.missing && l.path.canonicalize().is_ok_and(|p| trust::root(&p) == root)).map_or(root, |l| trust::root(&l.main)))
}

/// The day `ms` falls on, in this machine's time: `26 January 2027`.
fn day(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms).map(|t| t.to_zoned(jiff::tz::TimeZone::system()).strftime("%-d %B %Y").to_string()).unwrap_or_default()
}

/// `ms` as scripts read it, in UTC.
fn stamp(ms: i64) -> Option<String> {
    jiff::Timestamp::from_millisecond(ms).ok().map(|t| t.to_string())
}

/// Proof that a person is at this terminal, and no agent or script.
fn person(ctx: &Ctx) -> Option<AtTerminal> {
    let person = super::origin::of(ctx) == super::origin::Origin::Person;
    AtTerminal::confirm(ctx.io.stdin_tty, ctx.io.err_tty, !ctx.env("CI").is_empty()).filter(|_| person)
}

/// `gruntas trust --ship-check <command>`, or `off`.
fn ship_check(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if ctx.f.list || ctx.f.revoke || ctx.f.chat || args.len() > 1 {
        return Err(fail("bad_flag", "--ship-check takes one command and at most one directory: pass it alone"));
    }
    let checks = ShipChecks::new(&super::providers::gruntas_dir()?);
    let command = ctx.f.ship_check.trim().to_string();
    let off = command == "off";
    let root = repository(ctx, args.first().map(String::as_str), off)?;
    let shown = root.display().to_string();
    if off {
        let had = checks.unset(&root).map_err(|e| fail("trust_not_saved", e))?;
        let said = if had { format!("{shown} has no check command any more") } else { format!("{shown} had no check command") };
        if ctx.format != Format::Human {
            return super::sessions::emit_data(ctx, json!({ "directory": shown, "ship_check": null }), said);
        }
        let _ = writeln!(ctx.io.stdout, "{said}");
        return Ok(());
    }
    let at = person(ctx).ok_or_else(|| Problem::new("needs_a_person", "A check command is set at a terminal only").fix("In a terminal, in its clone, run", "gruntas trust --ship-check '<command>'"))?;
    checks.set(&root, &command, at).map_err(|e| fail("trust_not_saved", e))?;
    if ctx.format != Format::Human {
        return super::sessions::emit_data(ctx, json!({ "directory": shown, "ship_check": command }), format!("{shown} is checked with {command}"));
    }
    let out = &mut *ctx.io.stdout;
    let _ = writeln!(out, "Before gruntas merges a pull request of {shown} that you approved, and a check it requires has not run, this machine runs:");
    let _ = writeln!(out, "  {command}");
    let _ = writeln!(out, "It runs the approved commit's code as you, outside the chat's sandbox: it reaches your keys, logins and files, as it does when you run it. The command posts the check itself.");
    let _ = writeln!(out, "To take it back, gruntas trust --ship-check off.");
    Ok(())
}

/// `gruntas trust --ship-step <name>=<command>`, or `<name>=off`.
fn ship_step(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if ctx.f.list || ctx.f.revoke || ctx.f.chat || ctx.f.given.contains("ship-check") || args.len() > 1 {
        return Err(fail("bad_flag", "--ship-step takes one step and at most one directory: pass it alone"));
    }
    let given = ctx.f.ship_step.clone();
    let how = "gruntas trust --ship-step deploy='<command>'";
    let Some((name, command)) = given.split_once('=').map(|(n, c)| (n.trim(), c.trim())) else {
        return Err(Problem::new("bad_flag", "A step is its name, =, and its command").fix("Like this", how).into());
    };
    let at = person(ctx).ok_or_else(|| Problem::new("needs_a_person", "A step after a merge is set and taken back at a terminal only").fix("In a terminal, in its clone, run", how))?;
    let checks = ShipChecks::new(&super::providers::gruntas_dir()?);
    let off = command == "off";
    let root = repository(ctx, args.first().map(String::as_str), off)?;
    let shown = root.display().to_string();
    let had = if off { checks.unset_step(&root, name, at) } else { checks.set_step(&root, name, command, at).map(|()| true) }.map_err(|e| fail("trust_not_saved", e))?;
    let said = match (off, had) {
        (true, true) => format!("{shown} has no step {name} any more"),
        (true, false) => format!("{shown} had no step {name}"),
        (false, _) => format!("{shown} has the step {name}"),
    };
    if ctx.format != Format::Human {
        return super::sessions::emit_data(ctx, json!({ "directory": shown, "ship_steps": checks.steps(&root) }), said);
    }
    let trusted = store(ctx)?.trusts(&root);
    let out = &mut *ctx.io.stdout;
    if off {
        let _ = writeln!(out, "{said}");
        return Ok(());
    }
    let _ = writeln!(out, "Once a pull request of {shown} is merged, the chat offers {name}. Each time you approve it, with Face ID or at a terminal, this machine runs:");
    let _ = writeln!(out, "  {command}");
    let _ = writeln!(out, "It runs the approved commit of the default branch as you, outside any sandbox: it reaches your keys, logins and files. It is stopped after 2 hours.");
    let _ = writeln!(out, "What it leaves running as it ends, like a server it restarted, goes on. Its checkout is removed, so run a server from elsewhere, with its output in a file of its own.");
    let _ = writeln!(out, "If it starts a GitHub workflow, have it print the run's link on a line of its own, near the end of its output, and the chat says when that run ends.");
    let _ = writeln!(out, "To take it back, gruntas trust --ship-step {name}=off.");
    if !trusted {
        let _ = writeln!(out, "This repository is not trusted here yet, so the chat does not offer it. To trust it, run gruntas trust there.");
    }
    Ok(())
}

pub(super) fn run(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if ctx.f.given.contains("ship-step") {
        return ship_step(ctx, args);
    }
    if ctx.f.given.contains("ship-check") {
        return ship_check(ctx, args);
    }
    let (list, revoke) = (ctx.f.list, ctx.f.revoke);
    if list && revoke {
        return Err(fail("bad_flag", "--list and --revoke do different things: pass one"));
    }
    if list && ctx.f.chat {
        return Err(fail("bad_flag", "--list lists the repositories that take sessions from a chat too: pass it alone"));
    }
    if args.len() > 1 {
        return Err(fail("unexpected_argument", format!("gruntas trust takes one directory, and got {:?}", args.join(" "))));
    }
    if list && !args.is_empty() {
        return Err(fail("unexpected_argument", "gruntas trust --list lists every directory and takes no path"));
    }
    let store = store(ctx)?;
    let chats = ChatOptIns::new(&super::providers::gruntas_dir()?);
    let checks = ShipChecks::new(&super::providers::gruntas_dir()?);
    if list {
        let dirs = store.recorded().map_err(|e| fail("bad_config", e))?;
        if ctx.format != Format::Human {
            let shown: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
            let chat: Vec<String> = dirs.iter().filter(|d| chats.opted_in(d)).map(|d| d.display().to_string()).collect();
            let summary = format!("{} trusted director{}", dirs.len(), if dirs.len() == 1 { "y" } else { "ies" });
            // Each authorization to take sessions from a chat, those that
            // ran out too: when it ends (null when it does not say).
            let ends: Vec<_> = dirs
                .iter()
                .filter_map(|d| match chats.standing(d) {
                    OptIn::No => None,
                    s => Some(json!({ "directory": d.display().to_string(), "expires": chats.ends_ms(d).and_then(stamp), "expired": s == OptIn::Expired })),
                })
                .collect();
            let steps: Vec<_> = dirs.iter().map(|d| (d, checks.steps(d))).filter(|(_, s)| !s.is_empty()).map(|(d, s)| json!({ "directory": d.display().to_string(), "steps": s })).collect();
            return super::sessions::emit_data(ctx, json!({ "directories": shown, "chat": chat, "chat_authorizations": ends, "ship_steps": steps }), summary);
        }
        let out = &mut *ctx.io.stdout;
        if dirs.is_empty() {
            let _ = writeln!(out, "No trusted repositories. gruntas trust trusts the one you are in.");
        }
        for d in &dirs {
            let chat = match (chats.standing(d), chats.ends_ms(d).map(day)) {
                (OptIn::No, _) => String::new(),
                (OptIn::Yes, ends) => format!(" · takes sessions from a chat until {}", ends.unwrap_or_default()),
                (OptIn::Expired, Some(ended)) => format!(" · took sessions from a chat until {ended}. Renew it there with {OPT_IN_COMMAND}"),
                (OptIn::Expired, None) => format!(" · its sessions from a chat have expired. Renew it there with {OPT_IN_COMMAND}"),
            };
            let check = checks.command(d).map(|c| format!(" · before a merge, runs {c}")).unwrap_or_default();
            let _ = writeln!(out, "{}{chat}{check}", d.display());
            for s in checks.steps(d) {
                let _ = writeln!(out, "  after a merge, {} runs {}", s.name, s.command);
            }
        }
        return Ok(());
    }
    let root = repository(ctx, args.first().map(String::as_str), revoke)?;
    let shown = root.display().to_string();
    // Taking chats back only narrows: from anywhere. `--revoke` alone
    // takes them back with the trust.
    let chat_was = if revoke { chats.opt_out(&root).map_err(|e| fail("trust_not_saved", e))? } else { false };
    if revoke && ctx.f.chat {
        if ctx.format != Format::Human {
            return super::sessions::emit_data(ctx, json!({ "directory": shown, "chat": false }), format!("{shown} takes no sessions from a chat"));
        }
        let _ = if chat_was { writeln!(ctx.io.stdout, "{shown} no longer takes sessions from a chat") } else { writeln!(ctx.io.stdout, "{shown} took no sessions from a chat") };
        return Ok(());
    }
    if revoke {
        let had = store.revoke(&root).map_err(|e| fail("trust_not_saved", e))?;
        if ctx.format != Format::Human {
            return super::sessions::emit_data(ctx, json!({ "directory": shown, "trusted": false }), format!("{shown} is not trusted"));
        }
        let _ = if had { writeln!(ctx.io.stdout, "No longer trusting {shown}") } else { writeln!(ctx.io.stdout, "{shown} was not trusted") };
        return Ok(());
    }
    // Sessions from a chat are let in by a person at a terminal only
    // (D13): never an agent, a script or a chat.
    let at = if ctx.f.chat {
        Some(person(ctx).ok_or_else(|| Problem::new("needs_a_person", "Sessions from a chat are let in at a terminal only").fix("In a terminal, in its clone, run", OPT_IN_COMMAND))?)
    } else {
        None
    };
    // The opt-in first: one that fails leaves the repository as it was,
    // never trusted by a command that errored.
    // On failure, what was there before it is put back.
    let before = at.map(|at| chats.opt_in(&root, at).map_err(|e| fail("cannot_trust", e))).transpose()?;
    if let Err(e) = store.trust(&root) {
        if let Some(before) = before {
            let _ = chats.restore(&root, before);
        }
        return Err(fail("cannot_trust", e));
    }
    // Said before a session is started and every command of it asks: why, and
    // whether on Claude Code alone.
    #[cfg(unix)]
    let asks = (at.is_some() && start_settings::sandboxed()).then(|| gruntas_harness::confine::asks_because(&root, &ctx.env("PATH"))).flatten().map(|a| (a.why, a.claude_only));
    #[cfg(not(unix))]
    let asks: Option<(String, bool)> = None;
    if ctx.format != Format::Human {
        let mut data = json!({ "directory": shown, "trusted": true });
        if at.is_some() {
            data["chat_asks_because"] = json!(asks.as_ref().map(|(why, _)| why));
            data["chat_asks_on"] = json!(asks.as_ref().map(|(_, claude_only)| if *claude_only { vec!["claude"] } else { vec!["claude", "pi"] }));
            data["chat"] = json!(true);
            data["chat_expires"] = json!(chats.ends_ms(&root).and_then(stamp));
        }
        return super::sessions::emit_data(ctx, data, format!("{shown} is trusted"));
    }
    let runs = trust::what_runs(&root);
    let _ = writeln!(ctx.io.stdout, "Trusting {shown}");
    if !runs.is_empty() {
        let _ = writeln!(ctx.io.stdout, "It has {}, which a backend or gruntas's agent may now run there.", runs.join(", "));
    }
    if at.is_some() {
        let until = chats.ends_ms(&root).map(day).unwrap_or_default();
        let _ = writeln!(ctx.io.stdout, "It takes sessions from a chat now, for {OPT_IN_DAYS} days, until {until}, at most {CHAT_STARTS_A_DAY} a day.");
        let _ = match &asks {
            None => writeln!(ctx.io.stdout, "On Claude Code and pi they run any command without asking, in a sandbox that reaches this project and the public internet, not your keys, logins or other projects. On Codex they ask you about every command."),
            Some((why, true)) => writeln!(ctx.io.stdout, "On pi they run any command without asking, in a sandbox that reaches this project and the public internet, not your keys, logins or other projects. On Claude Code, as things are, they ask you about every command: {why}. Once that is put right, they run any there too. On Codex they always ask."),
            Some((why, false)) => writeln!(ctx.io.stdout, "As things are, they ask you about every command: {why}. Once that is put right, on Claude Code and pi they run any command without asking, in a sandbox that reaches this project and the public internet, not your keys, logins or other projects. On Codex they always ask."),
        };
        let _ = writeln!(ctx.io.stdout, "Merges, deploys and anything outside the sandbox still ask you. Chat messages are not signed: whoever can write in your chat can start work here and read this project's code, and any secret kept in it, such as an .env.");
        let _ = writeln!(ctx.io.stdout, "To renew it, run {OPT_IN_COMMAND} here again. To end it now, gruntas trust --chat --revoke.");
        if !start_settings::sandboxed() {
            let _ = writeln!(ctx.io.stdout, "This machine has no sandbox, so it runs none of them itself.");
        }
    }
    Ok(())
}
