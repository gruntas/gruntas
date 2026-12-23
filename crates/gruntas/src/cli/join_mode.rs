//! `gruntas config set join code|link` (the onboarding-link spec, D9, D13;
//! R-ONB2-17): lock mode, turned on and off at a terminal only. With
//! `code`, every one of the person's machines refuses an add by link, and
//! a code or the person's ssh are the only ways in; with `link`, an
//! approved link adds a machine again.
//!
//! The record is this machine's, signed by its device key
//! (`add_machine::Locks`), kept on its own disk before it is published
//! (`add_link::set_lock_mode`), so it holds it before any other machine
//! can read it. A machine that removes this one carries its open locks
//! (`devices::carry_out`).

use super::Ctx;
use super::origin::{self, Origin};
use crate::output::Format;
use crate::output::problem::Problem;
use crate::output::ui::{self, Block};
use gruntas_api::{Error, fail};
use gruntas_client::add_machine::AtTerminal;
use gruntas_harness::sync::add_link::{self, Writer};
use serde_json::json;

pub(super) fn set(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let on = match args {
        [v] if v == "code" => true,
        [v] if v == "link" => false,
        _ => {
            return Err(Problem::new("missing_argument", "Say code or link")
                .why("With code, only a code or your ssh adds a machine")
                .fix("Like this", "gruntas config set join code")
                .into());
        }
    };
    let value = if on { "code" } else { "link" };
    // D9: a person at this machine's terminal, never an agent or a script.
    let person = origin::of(ctx) == Origin::Person;
    let at = AtTerminal::confirm(ctx.io.stdin_tty, ctx.io.err_tty, !ctx.env("CI").is_empty())
        .filter(|_| person);
    let Some(at) = at else {
        return Err(Problem::new(
            "needs_a_person",
            "How machines join is set at a terminal only",
        )
        .fix(
            "In a terminal, run",
            format!("gruntas config set join {value}"),
        )
        .into());
    };
    let a = super::pairing::adder(ctx)?;
    let user = a.client.user_id()?;
    let home = gruntas_api::home::dir(ctx.io.env)?;
    let w = Writer {
        api: &a.client,
        person: &user,
        keys: &a.keys,
        chain: &a.chain,
        device: a.device.id(),
        signing: &a.signing,
    };
    let locked = add_link::set_lock_mode(&w, &home, on, at)
        .map_err(|e| fail("join_mode_failed", gruntas_client::board::sanitise(&e, 200)))?;
    let (blocks, summary) = if locked {
        let line = "Links can't add machines now. A code or your ssh can.";
        (
            vec![
                Block::Ok(line.into()),
                Block::Hint {
                    label: "To let links add them again".into(),
                    command: "gruntas config set join link".into(),
                },
            ],
            line,
        )
    } else {
        let line = "An approved link adds a machine again.";
        (vec![Block::Ok(line.into())], line)
    };
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{}", ui::render(&blocks, ctx.colour));
        return Ok(());
    }
    super::sessions::emit_data(
        ctx,
        json!({ "join": if locked { "code" } else { "link" }, "locked": locked }),
        summary.into(),
    )
}
