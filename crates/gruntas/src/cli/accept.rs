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

use super::Ctx;
use crate::output::Format;
use gruntas_api::{Error, fail};
use serde_json::{Value, json};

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

fn switch(args: &[String], command: &str) -> Result<bool, Error> {
    match args {
        [a] if a == "on" => Ok(true),
        [a] if a == "off" => Ok(false),
        _ => Err(fail(
            "bad_argument",
            format!("Say on or off after {command}"),
        )),
    }
}

/// `sync.<key>` set: on removes it (the default), off writes `false`.
fn write(key: &str, on: bool) -> Result<(), Error> {
    let path = super::providers::config_path()?;
    crate::config::edit(&path, |raw| {
        let mut sync = match raw.remove("sync") {
            Some(Value::Object(m)) => m,
            _ => serde_json::Map::new(),
        };
        if on {
            sync.remove(key);
        } else {
            sync.insert(key.into(), Value::Bool(false));
        }
        if !sync.is_empty() {
            raw.insert("sync".into(), Value::Object(sync));
        }
    })
    .map_err(|e| {
        fail(
            "config_unwritable",
            format!("could not write {}: {e}", path.display()),
        )
    })
}

fn said(ctx: &mut Ctx, data: Value, summary: &str) -> Result<(), Error> {
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(ctx, data, summary.into())
}
