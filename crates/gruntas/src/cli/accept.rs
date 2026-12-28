//! `gruntas server accept on|off` (R-ALLOC-12; `gruntas machines accept` is
//! its older name): whether this machine takes
//! tasks another of the person's machines hands over. Stored as
//! `sync.accept` in config.json; on is the default, so `on` removes the key
//! and `off` writes `false`. The announcement and the `run` command's
//! admission read it. Sessions started here with `gruntas sync new --host`
//! are not affected.
//!
//! `gruntas server chats on|off` (Direction D16): whether this machine,
//! while it takes work, routes the person's chat when the assistant's
//! machine is away. Stored as `sync.routesChats`, on by default, the same
//! way.
//!
//! `gruntas server commands on|off` (OC07): whether a task from the person's
//! own machines may run commands on this one with nobody asked. Off by
//! default: a task that will run commands is refused before it starts.
//! `on` is a person's alone, at a terminal of this machine, after the risk
//! is said and a typed yes; no other machine, phone or agent can turn it
//! on. `off` is anyone's. Stored as `sync.commands: true` in config.json,
//! which a repository's own config cannot set.

use super::Ctx;
use crate::output::Format;
use gruntas_api::{fail, Error};
use serde_json::{json, Value};

pub(super) fn accept(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let on = switch(args, "gruntas server accept")?;
    write("accept", on)?;
    let summary = if on {
        "This machine takes work from your other machines in trusted repositories."
    } else {
        "This machine no longer takes work from your other machines. Sessions you start here are not affected; turn it on again with gruntas server accept on."
    };
    said(ctx, json!({ "accepting": on }), summary)
}

/// `gruntas server chats on|off` (Direction D16).
pub(super) fn chats(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let on = switch(args, "gruntas server chats")?;
    write("routesChats", on)?;
    let summary = if on {
        "This machine routes your chat while the assistant's machine is away, whenever it takes work."
    } else {
        "This machine no longer routes your chat. Turn it on again with gruntas server chats on."
    };
    said(ctx, json!({ "routesChats": on }), summary)
}

/// What a person is told before they let tasks run commands here.
const RISK: &str = "This lets a task sent from any of your own machines run any command on this one, as you, with nobody asked first.\nAn agent chooses the commands: it can delete files, install software, use the keys and logins kept here and reach your network.\nA prompt it reads in a repository or on a web page can steer it, and anyone who controls one of your other machines can send it.\nYour deny rules here still hold, but not those in a repository's .claude/settings.local.json: a task's worktree lacks that file. Tasks from teammates and from a phone or a browser are not let run commands by it.";

/// `gruntas server commands on|off` (OC07).
pub(super) fn commands(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let on = switch(args, "gruntas server commands")?;
    if on {
        super::chain::need_person(ctx, "gruntas server commands on lets tasks run commands on this machine with nobody asked", false)?;
        // An agent with a terminal of its own is still an agent.
        if super::origin::of(ctx).is_agent() {
            return Err(fail("confirmation_required", "gruntas server commands on lets tasks run commands on this machine with nobody asked, so an agent cannot turn it on. Run it yourself, at a terminal of this machine"));
        }
        let _ = writeln!(ctx.io.stderr, "{RISK}");
        if !super::input::person_yes(ctx, "confirm", "Let tasks from your machines run commands here unasked? [y/N]")? {
            return Err(crate::output::errors::cancelled());
        }
    }
    set("commands", on.then_some(Value::Bool(true)))?;
    let summary = if on {
        "Tasks from your machines may run commands here with nobody asked. Take it back with gruntas server commands off."
    } else {
        "Tasks from your machines run no commands here: one that would is refused before it starts."
    };
    said(ctx, json!({ "commands": on }), summary)
}

fn switch(args: &[String], command: &str) -> Result<bool, Error> {
    match args {
        [a] if a == "on" => Ok(true),
        [a] if a == "off" => Ok(false),
        _ => Err(fail("bad_argument", format!("Say on or off after {command}"))),
    }
}

/// `sync.<key>` set: on removes it (the default), off writes `false`.
fn write(key: &str, on: bool) -> Result<(), Error> {
    set(key, (!on).then_some(Value::Bool(false)))
}

/// `sync.<key>` set to `value`, or removed with none.
fn set(key: &str, value: Option<Value>) -> Result<(), Error> {
    let path = super::providers::config_path()?;
    crate::config::edit(&path, |raw| {
        let mut sync = match raw.remove("sync") {
            Some(Value::Object(m)) => m,
            _ => serde_json::Map::new(),
        };
        match value {
            None => sync.remove(key),
            Some(v) => sync.insert(key.into(), v),
        };
        if !sync.is_empty() {
            raw.insert("sync".into(), Value::Object(sync));
        }
    })
    .map_err(|e| fail("config_unwritable", format!("could not write {}: {e}", path.display())))
}

fn said(ctx: &mut Ctx, data: Value, summary: &str) -> Result<(), Error> {
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(ctx, data, summary.into())
}
