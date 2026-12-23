//! `gruntas machines rename` and `gruntas machines alias`, and the MCP tools
//! gruntas_rename and gruntas_alias, which run the same code as this
//! session (the machine names spec, D9–D11; R-NAME-7, R-NAME-8): the
//! machine named by its handle, an alias, its chain name or its Tailscale
//! default (D8), the change made — or, from an agent the `rename` setting
//! holds, asked of the person as a decision — and the handle the name
//! became said (`gruntas_harness::sync::renames`).
//!
//! Who asks is decided as `cli::origin` classifies any command (`origin`):
//! an agent around this process is an agent even on a terminal.

use super::Ctx;
use super::synced::{keys, signed};
use crate::output::Format;
use crate::output::problem::Problem;
use gruntas_api::{Error, fail};
use gruntas_client::machine_names::{Change, Machine};
use gruntas_client::protocol::{Origin, OriginKind};
use gruntas_harness::sync::machine_names::{self as names, Me};
use gruntas_harness::sync::renames::{self, Asking, Outcome};
use serde_json::{Value, json};

/// `gruntas machines rename <machine> <name> | --clear <machine> | --undo
/// <machine>`.
pub(super) fn rename(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let (machine, change) = rename_args(ctx.f.clear, ctx.f.undo, args).ok_or_else(|| {
        Error::from(
            Problem::new("missing_argument", "Name the machine and its new name")
                .why("--clear or --undo takes one machine instead")
                .fix("Like this", "gruntas machines rename <machine> <name>"),
        )
    })?;
    emit(ctx, &machine, &change)
}

/// `gruntas machines alias add|remove <machine> <alias>`.
pub(super) fn alias(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let (machine, change) = alias_args(args).ok_or_else(|| {
        Error::from(
            Problem::new(
                "missing_argument",
                "Say add or remove, the machine and the alias",
            )
            .fix(
                "Like this",
                "gruntas machines alias add|remove <machine> <alias>",
            ),
        )
    })?;
    emit(ctx, &machine, &change)
}

/// The machine and the change `rename`'s arguments name: a name of several
/// words is taken whole.
fn rename_args(clear: bool, undo: bool, args: &[String]) -> Option<(String, Change)> {
    match (clear, undo, args) {
        (true, false, [m]) => Some((m.clone(), Change::Clear)),
        (false, true, [m]) => Some((m.clone(), Change::Undo)),
        (false, false, [m, name @ ..]) if !name.is_empty() => Some((
            m.clone(),
            Change::Rename {
                name: name.join(" "),
            },
        )),
        _ => None,
    }
}

fn alias_args(args: &[String]) -> Option<(String, Change)> {
    match args {
        [verb, m, alias] if verb == "add" => Some((
            m.clone(),
            Change::AliasAdd {
                alias: alias.clone(),
            },
        )),
        [verb, m, alias] if verb == "remove" => Some((
            m.clone(),
            Change::AliasRemove {
                alias: alias.clone(),
            },
        )),
        _ => None,
    }
}

fn emit(ctx: &mut Ctx, machine: &str, change: &Change) -> Result<(), Error> {
    let (text, data) = act(ctx, machine, change)?;
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{text}");
        return Ok(());
    }
    super::sessions::emit_data(ctx, data, text)
}

/// gruntas_rename and gruntas_alias (R-NAME-7): the command's own code, run
/// in this process as the session the MCP server serves.
pub fn tool(name: &str, args: &Value) -> Result<(String, Value), Error> {
    let s = |k: &str| args.get(k).and_then(Value::as_str).map(str::to_string);
    let flag = |k: &str| args.get(k).and_then(Value::as_bool).unwrap_or(false);
    let machine = s("machine").unwrap_or_default();
    let parsed = match name {
        "gruntas_rename" => {
            let given: Vec<String> = [Some(machine), s("name")]
                .into_iter()
                .flatten()
                .filter(|w| !w.trim().is_empty())
                .collect();
            rename_args(flag("clear"), flag("undo"), &given).ok_or_else(|| {
                fail(
                    "bad_arguments",
                    "gruntas_rename takes machine and name, or machine and clear or undo",
                )
            })?
        }
        _ => {
            let given: Vec<String> = [s("op"), Some(machine), s("alias")]
                .into_iter()
                .flatten()
                .collect();
            alias_args(&given).ok_or_else(|| {
                fail(
                    "bad_arguments",
                    "gruntas_alias takes op (add or remove), machine and alias",
                )
            })?
        }
    };
    super::host::own_ctx(&super::flags::Flags::default(), |ctx| {
        act(ctx, &parsed.0, &parsed.1)
    })
}

/// Who asks, as `cli::origin` classifies this command (R-ONB-30): a
/// person on a terminal with no agent around; else an agent, in the most
/// restricted session registered on this process's ancestor line; else an
/// agent with no session (a script, or an agent whose session can't be
/// told: `GRUNTAS_SESSION` is the agent's own to set, so never taken).
fn origin(ctx: &Ctx) -> Origin {
    use super::origin::Origin as Class;
    use gruntas_client::protocol::Attendance;
    let agent = |session_id: Option<String>, attendance: Option<Attendance>| Origin {
        role: None,
        kind: OriginKind::Agent,
        session_id,
        device: None,
        attendance,
        via: None,
    };
    // Debug builds let the test suite stand in for the person
    // (`chain::attended`).
    let class = match super::origin::of(ctx) {
        Class::Script if super::chain::attended(ctx) => Class::Person,
        c => c,
    };
    match class {
        Class::Person => Origin {
            role: None,
            kind: OriginKind::Person,
            session_id: None,
            device: None,
            attendance: None,
            via: None,
        },
        Class::Script => agent(None, None),
        Class::AttendedAgent | Class::UnattendedAgent => {
            let registered = crate::mcp::enclosing_sessions(ctx.io.env);
            let unattended = |r: &&gruntas_harness::protocol::Registration| {
                r.attendance == Some(Attendance::Unattended)
            };
            match registered.iter().find(unattended).or(registered.first()) {
                Some(r) => agent(Some(r.session_id.clone()), r.attendance),
                None => agent(None, Some(Attendance::Unattended)),
            }
        }
    }
}

/// The change asked for, as the command and the tool say it.
fn act(ctx: &mut Ctx, reference: &str, change: &Change) -> Result<(String, Value), Error> {
    let k = keys(ctx)?;
    let api = signed(ctx, &k, "gruntas machines rename")?;
    let user = api.user_id()?;
    let home = super::chain::home(ctx)?;
    let signing = k.signing()?;
    let store = gruntas_harness::sync::records::Registry(&api);
    let me = Me {
        store: &store,
        user: &user,
        chain: &k.chain,
        keys: &k.user,
        device: k.device,
        signing: &signing,
        home: &home,
    };
    let machines = roster(ctx, &k, &api)?;
    let dir = gruntas_harness::daemon::dir(ctx.io.env).map_err(|why| fail("no_daemon_dir", why))?;
    let sessions = gruntas_harness::log::sessions_dir(ctx.io.env)?;
    let origin = origin(ctx);
    let asking = Asking {
        me: &me,
        origin: &origin,
        machines: &machines,
        dir: &dir,
        sessions: &sessions,
    };
    let now = jiff::Timestamp::now();
    let outcome = renames::change(&asking, reference, change, now)
        .map_err(|e| fail(e.code(), e.to_string()))?;
    let text = outcome.message();
    let data = match &outcome {
        Outcome::Applied(a) => {
            let v = &a.after;
            json!({ "changed": !a.unchanged, "device": v.device, "name": v.name, "handle": v.handle, "aliases": v.aliases, "retired": v.retired, "chainName": v.chain_name, "tailscale": v.tailscale, "before": { "name": a.before.name, "handle": a.before.handle }, "message": text })
        }
        Outcome::Asked { decision, what } => {
            json!({ "changed": false, "decision": decision, "asked": what, "message": text })
        }
    };
    Ok((text, data))
}

/// The person's machines as the resolver and the collision check know
/// them (`machine_names::roster`): the hosts `gruntas machines` lists.
fn roster(
    ctx: &Ctx,
    k: &super::synced::Keys,
    api: &gruntas_api::Client,
) -> Result<Vec<Machine>, Error> {
    use gruntas_harness::sync::{hosts::Announced, tailscale, viewer};
    let presences = match api.list_presences() {
        Ok(p) => p,
        Err(e) if e.status == 404 => Vec::new(),
        Err(e) => return Err(e),
    };
    let (listed, _) = viewer::list(api, &k.user, &k.chain)?;
    let announced: Vec<Announced> = presences
        .into_iter()
        .filter_map(|p| {
            let device = gruntas_client::e2e::DeviceId::parse(&p.device)?;
            let announcement =
                gruntas_client::presence::open(&p.sealed, &device, &k.user, &k.chain).ok()?;
            Some(Announced {
                online: p.online,
                updated_at: p.updated_at,
                announcement,
            })
        })
        .collect();
    let status = tailscale::status(&tailscale::socket(ctx.io.env))
        .ok()
        .filter(|s| s.running());
    let hosts = gruntas_harness::sync::hosts::hosts(
        &listed,
        &announced,
        &k.chain,
        &k.device.to_string(),
        status.as_ref(),
    );
    Ok(names::roster(&k.chain, &hosts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(w: &[&str]) -> Vec<String> {
        w.iter().map(|s| s.to_string()).collect()
    }

    /// R-NAME-7: each form's arguments, and the ones refused.
    #[test]
    fn mn04_rename_and_alias_read_their_arguments() {
        assert_eq!(
            rename_args(false, false, &words(&["arch", "Elvinas'", "Arch"])),
            Some((
                "arch".into(),
                Change::Rename {
                    name: "Elvinas' Arch".into()
                }
            ))
        );
        assert_eq!(
            rename_args(true, false, &words(&["arch"])),
            Some(("arch".into(), Change::Clear))
        );
        assert_eq!(
            rename_args(false, true, &words(&["arch"])),
            Some(("arch".into(), Change::Undo))
        );
        for refused in [
            rename_args(false, false, &words(&["arch"])),
            rename_args(true, true, &words(&["arch"])),
            rename_args(true, false, &words(&["arch", "x"])),
            rename_args(false, false, &[]),
        ] {
            assert_eq!(refused, None);
        }
        assert_eq!(
            alias_args(&words(&["add", "arch", "studio"])),
            Some((
                "arch".into(),
                Change::AliasAdd {
                    alias: "studio".into()
                }
            ))
        );
        assert_eq!(
            alias_args(&words(&["remove", "arch", "studio"])),
            Some((
                "arch".into(),
                Change::AliasRemove {
                    alias: "studio".into()
                }
            ))
        );
        assert_eq!(alias_args(&words(&["drop", "arch", "studio"])), None);
        assert_eq!(alias_args(&words(&["add", "arch"])), None);
    }
}
