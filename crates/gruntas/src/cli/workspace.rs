//! `config` and `workspaces`: which workspace a command lands in, and the
//! stored keys it could land in.

use super::{Ctx, interactive};
use crate::config;
use crate::output::workspace::{self as render, ConfigView, Workspaces};
use crate::output::{self, problem::Problem};
#[cfg(feature = "harness")]
use gruntas_api::autoupgrade;
use gruntas_api::creds::{self, WorkspaceKey};
use gruntas_api::{Error, fail};

/// Which workspace this command was pointed at, and by whom. Empty means
/// nothing asked — "use the stored default", which only the credential store
/// can resolve. A config file that cannot be read is a refusal: somebody wrote
/// it meaning to steer uploads.
pub(crate) fn resolve_workspace(ctx: &Ctx) -> Result<(String, String), Error> {
    let cfg = config::load("", ctx.io.env, &ctx.f.workspace).map_err(|e| {
        Error::from(
            Problem::new("bad_config", output::fix::capitalised(&e.to_string()))
                .why("Fix the file or remove it")
                .fix("See every layer", "gruntas config show"),
        )
    })?;
    let source = cfg.sources.get("workspace").cloned().unwrap_or_default();
    Ok((cfg.workspace, source))
}

pub(crate) fn workspaces_list(ctx: &mut Ctx) -> Result<(), Error> {
    let (ws, source) = resolve_workspace(ctx)?;
    let stored = creds::stored_workspaces();
    let mut view = Workspaces {
        resolved: ws.clone(),
        source,
        shadowed: !ctx.env("GRUNTAS_TOKEN").is_empty(),
        ..Workspaces::default()
    };
    if let Some(k) = stored.iter().find(|k| k.default).filter(|_| ws.is_empty()) {
        view.resolved = k.name.clone();
        view.source = "stored default".into();
    }
    if !view.resolved.is_empty() && !view.shadowed && creds::resolve_token(ctx.io.env, &ws).is_err()
    {
        view.key_missing = true;
    }
    view.stored = stored;
    let rendered = render::workspace_list(&view, ctx.format, ctx.f.quiet, ctx.colour);
    ctx.emit(&rendered)
}

pub(crate) fn workspaces_use(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if creds::stored_workspaces().is_empty() {
        return Err(crate::output::errors::not_signed_in(
            "No keys are stored to choose between",
        ));
    }
    let name = match args.first() {
        Some(name) => name.clone(),
        None => ask_for_workspace(
            ctx,
            "Which workspace should be the default?",
            Problem::new("no_workspace", "Pass the workspace")
                .why("gruntas workspaces lists them")
                .fix("Like this", "gruntas workspaces use <name>")
                .into(),
        )?,
    };
    let path = creds::set_default_workspace(&name).map_err(|e| fail("unknown_workspace", e))?;
    let rendered = render::default_workspace(&name, &path, ctx.format, ctx.f.quiet, ctx.colour);
    ctx.emit(&rendered)
}

pub(crate) fn config_show(ctx: &mut Ctx) -> Result<(), Error> {
    let cfg = config::load("", ctx.io.env, &ctx.f.workspace).map_err(|e| fail("bad_config", e))?;
    let view = ConfigView {
        workspace: cfg.workspace,
        sources: cfg.sources,
        global_path: config::global_text(),
        repo_path: config::repo_path("")
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
    };
    let rendered = render::config_show(&view, ctx.format, ctx.f.quiet, ctx.colour);
    ctx.emit(&rendered)
}

pub(crate) fn config_set(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let missing = || -> Error {
        Problem::new("missing_argument", "Pass the key and the value")
            .why(format!("Keys: {}", config::known_keys().join(", ")))
            .fix("Like this", "gruntas config set workspace <name>")
            .into()
    };
    #[cfg(feature = "harness")]
    if let Some(key) = args
        .first()
        .filter(|k| config::GLOBAL_ONLY.contains(&k.as_str()))
    {
        return config_set_global(ctx, key, args.get(1).map(String::as_str));
    }
    let (key, value) = match args {
        [] => return Err(missing()),
        [key] if key != "workspace" => return Err(missing()),
        [key] => (
            key.clone(),
            ask_for_workspace(ctx, "Which workspace should this pin?", missing())?,
        ),
        [key, value, ..] => (key.clone(), value.clone()),
    };
    config::known(&key).map_err(|e| fail("unknown_config_key", e))?;
    let path = config_file(ctx)?;
    config::set(&path, &key, &value).map_err(|e| {
        fail(
            "config_unwritable",
            format!("could not write {}: {e}", path.display()),
        )
    })?;
    let rendered = render::config_wrote(
        &key,
        &value,
        &path.display().to_string(),
        ctx.format,
        ctx.f.quiet,
        ctx.colour,
    );
    ctx.emit(&rendered)
}

/// The `rename` setting's key (the machine names spec, D10): the harness's
/// `sync::renames::KEY`, which is Unix-only, as every setting here is
/// read on every platform.
#[cfg(feature = "harness")]
const RENAME_KEY: &str = "rename";

/// The `harness` setting's key (the Direction spec, D8): the harness's
/// `sync::start_engine::HARNESS_KEY`, which is Unix-only, as every setting
/// here is read on every platform.
#[cfg(feature = "harness")]
const HARNESS_KEY: &str = "harness";

/// Where a session started from a sentence cannot run: the host daemon it
/// runs in needs a unix socket this platform's build does not have yet.
#[cfg(all(feature = "harness", not(unix)))]
fn harness_unsupported() -> Error {
    fail(
        "not_supported",
        "the harness setting chooses where a session started from a sentence runs, in the host daemon, which needs a unix socket this platform's build does not have yet",
    )
}

/// `config set defaultMode|rollover|steer|decide`: always the global config, as the
/// terminal UI's settings wrote it.
#[cfg(feature = "harness")]
fn config_set_global(ctx: &mut Ctx, key: &str, value: Option<&str>) -> Result<(), Error> {
    use crate::settings;
    use gruntas_harness::protocol::Rollover;
    if key == "steer" || key == "decide" || key == RENAME_KEY {
        return config_set_setting(ctx, key, value);
    }
    if key == "assistant" {
        return config_set_assistant(ctx, value);
    }
    if key == HARNESS_KEY {
        return config_set_harness(ctx, value);
    }
    if key == gruntas_client::remote::KEY {
        return config_set_remote(ctx, value);
    }
    if key == "permissions" {
        return config_set_permissions(ctx, value);
    }
    if key == gruntas_harness::start_settings::KEY {
        return config_set_start(ctx, value);
    }
    if key == autoupgrade::MODE_KEY || key == autoupgrade::WINDOW_KEY {
        return config_set_auto_upgrade(ctx, key, value);
    }
    let valid = if key == "rollover" {
        Rollover::NAMES.join("|")
    } else {
        settings::DEFAULT_MODES.map(|m| m.name()).join("|")
    };
    let Some(value) = value else {
        return Err(Problem::new("missing_argument", "Pass the value")
            .fix("Like this", format!("gruntas config set {key} <{valid}>"))
            .into());
    };
    let path = config::global_path()?;
    let write_failed = |e: String| {
        fail(
            "config_unwritable",
            format!("could not write {}: {e}", path.display()),
        )
    };
    let value = if key == "rollover" {
        let r = Rollover::parse(value).map_err(|e| fail("bad_config_value", e))?;
        if r == Rollover::Auto {
            acknowledge_auto_rollover(ctx, &path)?;
        }
        settings::set_rollover(&path, r).map_err(write_failed)?;
        settings::rollover_name(r)
    } else {
        let m = settings::parse_default_mode(value).map_err(|e| fail("bad_config_value", e))?;
        settings::set_default_mode(&path, m).map_err(write_failed)?;
        m.name()
    };
    let rendered = render::config_wrote(
        key,
        value,
        &path.display().to_string(),
        ctx.format,
        ctx.f.quiet,
        ctx.colour,
    );
    ctx.emit(&rendered)
}

/// `config set autoUpgrade on|asap|off` and `config set autoUpgradeWindow
/// HH:MM-HH:MM` (auto-upgrade's R-AUP-3): whether this machine keeps itself
/// current, and the local-time window its daemon restarts in. Global only,
/// as every key here; the daemon reads both again at each check.
#[cfg(feature = "harness")]
fn config_set_auto_upgrade(ctx: &mut Ctx, key: &str, value: Option<&str>) -> Result<(), Error> {
    let Some(value) = value else {
        let valid = if key == autoupgrade::MODE_KEY {
            autoupgrade::Mode::NAMES.join("|")
        } else {
            "HH:MM-HH:MM".into()
        };
        return Err(Problem::new("missing_argument", "Pass the value")
            .fix("Like this", format!("gruntas config set {key} <{valid}>"))
            .into());
    };
    let value = if key == autoupgrade::MODE_KEY {
        autoupgrade::Mode::parse(value).map(|m| m.name().to_string())
    } else {
        autoupgrade::Window::parse(value).map(|w| w.to_string())
    };
    let value = value.map_err(|e| fail("bad_config_value", e))?;
    let path = config::global_path()?;
    config::edit(&path, |raw| {
        raw.insert(key.into(), serde_json::Value::String(value.clone()));
    })
    .map_err(|e| {
        fail(
            "config_unwritable",
            format!("could not write {}: {e}", path.display()),
        )
    })?;
    let rendered = render::config_wrote(
        key,
        &value,
        &path.display().to_string(),
        ctx.format,
        ctx.f.quiet,
        ctx.colour,
    );
    ctx.emit(&rendered)
}

/// `config set start ask|go` (Direction D3): whether a start from a
/// sentence asks first or goes ahead. Go ahead is set only by a person at
/// a terminal, never an agent or a script; Ask first from anywhere, since
/// it only narrows.
#[cfg(feature = "harness")]
fn config_set_start(ctx: &mut Ctx, value: Option<&str>) -> Result<(), Error> {
    use gruntas_harness::start_settings::{self, Dial};
    let Some(value) = value else {
        return Err(Problem::new("missing_argument", "Pass the value")
            .fix(
                "Like this",
                format!("gruntas config set start <{}>", Dial::NAMES.join("|")),
            )
            .into());
    };
    let dial = Dial::parse(value).map_err(|e| fail("bad_config_value", e))?;
    let person = super::origin::of(ctx) == super::origin::Origin::Person;
    let at = gruntas_client::add_machine::AtTerminal::confirm(
        ctx.io.stdin_tty,
        ctx.io.err_tty,
        !ctx.env("CI").is_empty(),
    )
    .filter(|_| person);
    if dial == Dial::Go && at.is_none() {
        return Err(
            Problem::new("needs_a_person", "Go ahead is set at a terminal only")
                .fix("In a terminal, run", "gruntas config set start go")
                .into(),
        );
    }
    let path = config::global_path()?;
    let home = path
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default();
    start_settings::set_dial(&home, dial, at).map_err(|e| fail("config_unwritable", e))?;
    let rendered = render::config_wrote(
        start_settings::KEY,
        dial.name(),
        &path.display().to_string(),
        ctx.format,
        ctx.f.quiet,
        ctx.colour,
    );
    ctx.emit(&rendered)
}

/// `config set harness claude|codex|pi` (the Direction spec, D8): the
/// harness a session started from a sentence runs on, when the sentence
/// names none. Global only; read at each start.
#[cfg(all(feature = "harness", unix))]
fn config_set_harness(ctx: &mut Ctx, value: Option<&str>) -> Result<(), Error> {
    use gruntas_harness::sync::start_engine::{
        HARNESS_KEY, HARNESS_WORDS, harness_word, parse_harness,
    };
    let Some(value) = value else {
        return Err(Problem::new("missing_argument", "Pass the value")
            .fix(
                "Like this",
                format!(
                    "gruntas config set {HARNESS_KEY} <{}>",
                    HARNESS_WORDS.join("|")
                ),
            )
            .into());
    };
    let word = harness_word(parse_harness(value).map_err(|e| fail("bad_config_value", e))?);
    let path = config::global_path()?;
    config::edit(&path, |raw| {
        raw.insert(HARNESS_KEY.into(), serde_json::Value::String(word.into()));
    })
    .map_err(|e| {
        fail(
            "config_unwritable",
            format!("could not write {}: {e}", path.display()),
        )
    })?;
    let rendered = render::config_wrote(
        HARNESS_KEY,
        word,
        &path.display().to_string(),
        ctx.format,
        ctx.f.quiet,
        ctx.colour,
    );
    ctx.emit(&rendered)
}

#[cfg(all(feature = "harness", not(unix)))]
fn config_set_harness(_: &mut Ctx, _: Option<&str>) -> Result<(), Error> {
    Err(harness_unsupported())
}

/// The key in the global config.json that records, with its date, the
/// person's yes to the liability text `config set rollover auto` shows.
#[cfg(feature = "harness")]
const ROLLOVER_ACKNOWLEDGED: &str = "rolloverAcknowledged";

/// `config set rollover auto`, the first time (D6, R-RUN-6): the liability
/// text, and a yes typed at a terminal, recorded with its date so it is
/// asked once. Off a terminal it is refused, as `config set steer` is.
#[cfg(feature = "harness")]
fn acknowledge_auto_rollover(ctx: &mut Ctx, path: &std::path::Path) -> Result<(), Error> {
    let raw = gruntas_harness::connect::read_config(path).map_err(|e| fail("bad_config", e))?;
    if raw
        .get(ROLLOVER_ACKNOWLEDGED)
        .is_some_and(|v| v.is_string())
    {
        return Ok(());
    }
    super::chain::need_person(
        ctx,
        "gruntas config set rollover auto first asks you to accept how your accounts are used",
        false,
    )?;
    let _ = writeln!(
        ctx.io.stderr,
        "rollover auto moves a session to another of your accounts when one runs out, and gruntas run --account auto starts on the one with the most room.\nYou are responsible for how your accounts are used under each vendor's terms."
    );
    if !super::input::person_yes(ctx, "confirm", "Accept, and set rollover to auto? [y/N]")? {
        return Err(crate::output::errors::cancelled());
    }
    let today = jiff::Zoned::now().date().to_string();
    config::edit(path, |raw| {
        raw.insert(
            ROLLOVER_ACKNOWLEDGED.into(),
            serde_json::Value::String(today),
        );
    })
    .map_err(|e| {
        fail(
            "config_unwritable",
            format!("could not write {}: {e}", path.display()),
        )
    })
}

/// `config set steer`, `config set decide` and `config set rename`: how far
/// an agent's steering of other sessions reaches (D4, D6), which agents may
/// answer the decisions on this machine's lists (lists-and-decisions D9),
/// and which agents may change the machines' names without asking (the
/// machine names spec, D10), with steer's values. Only a person writes any — a yes typed at a
/// terminal — so no agent can widen its own reach through gruntas: an
/// agent's shell has no terminal to answer on, and refuses here.
#[cfg(feature = "harness")]
fn config_set_setting(ctx: &mut Ctx, key: &str, value: Option<&str>) -> Result<(), Error> {
    use gruntas_harness::steer::Setting;
    let valid = Setting::NAMES.join("|");
    let Some(value) = value else {
        return Err(Problem::new("missing_argument", "Pass the value")
            .fix("Like this", format!("gruntas config set {key} <{valid}>"))
            .into());
    };
    let setting = Setting::parse(value).map_err(|e| {
        fail(
            "bad_config_value",
            e.replace("a steer setting", &format!("a {key} setting")),
        )
    })?;
    let (what, lets) = if key == "decide" {
        let lets = match setting {
            Setting::Children => {
                "an agent answer only the decisions on a list held by a session it started"
            }
            Setting::Attended => {
                "an attended session, or the one that started a list's holder, answer its decisions, and an unattended one only those of the sessions it started"
            }
            Setting::Any => "every agent answer every decision on this machine's lists",
        };
        (
            "which agents may answer the decisions on this machine's lists",
            lets,
        )
    } else if key == RENAME_KEY {
        let lets = match setting {
            Setting::Children => {
                "an agent change your machines' names without asking you only from a session you started; any other asks you"
            }
            Setting::Attended => {
                "an agent change your machines' names without asking you from a session you attend or started; an unattended one you did not start asks you"
            }
            Setting::Any => "every agent change your machines' names without asking you",
        };
        (
            "which agents may change your machines' names without asking you",
            lets,
        )
    } else {
        let lets = match setting {
            Setting::Children => "an agent steer only the sessions it started",
            Setting::Attended => {
                "an attended session steer any session, and an unattended one only the sessions it started"
            }
            Setting::Any => "every agent steer every session on this machine",
        };
        ("how far an agent may steer your other sessions", lets)
    };
    super::chain::need_person(ctx, &format!("gruntas config set {key} sets {what}"), false)?;
    let _ = writeln!(ctx.io.stderr, "{key} {} lets {lets}.", setting.name());
    if !super::input::person_yes(
        ctx,
        "confirm",
        &format!("Set {key} to {}? [y/N]", setting.name()),
    )? {
        return Err(crate::output::errors::cancelled());
    }
    let path = config::global_path()?;
    config::edit(&path, |raw| {
        raw.insert(key.into(), serde_json::Value::String(setting.name().into()));
    })
    .map_err(|e| {
        fail(
            "config_unwritable",
            format!("could not write {}: {e}", path.display()),
        )
    })?;
    let rendered = render::config_wrote(
        key,
        setting.name(),
        &path.display().to_string(),
        ctx.format,
        ctx.f.quiet,
        ctx.colour,
    );
    ctx.emit(&rendered)
}

/// `config set assistant on|off` (the assistant's D12, R-AST-11): whether
/// this machine takes the assistant's answers and plan steps. Only a
/// person writes it, a yes typed at a terminal, as `steer`: no agent turns
/// the assistant back on where the person turned it off.
#[cfg(feature = "harness")]
fn config_set_assistant(ctx: &mut Ctx, value: Option<&str>) -> Result<(), Error> {
    let Some(value) = value else {
        return Err(Problem::new("missing_argument", "Pass the value")
            .fix("Like this", "gruntas config set assistant <on|off>")
            .into());
    };
    let on = match value.trim() {
        "on" => true,
        "off" => false,
        other => {
            return Err(fail(
                "bad_config_value",
                format!(
                    "{:?} is not an assistant setting. Use on or off",
                    other.escape_debug().to_string()
                ),
            ));
        }
    };
    super::chain::need_person(
        ctx,
        "gruntas config set assistant sets whether this machine takes the assistant's actions",
        false,
    )?;
    let name = if on { "on" } else { "off" };
    let lets = if on {
        "this machine take the assistant's rule answers and plan steps, when it is in the assistant's reach"
    } else {
        "this machine refuse every answer and plan step the assistant sends it, naming this setting"
    };
    let _ = writeln!(ctx.io.stderr, "assistant {name} lets {lets}.");
    if !super::input::person_yes(ctx, "confirm", &format!("Set assistant to {name}? [y/N]"))? {
        return Err(crate::output::errors::cancelled());
    }
    let path = config::global_path()?;
    config::edit(&path, |raw| {
        raw.insert("assistant".into(), serde_json::Value::String(name.into()));
    })
    .map_err(|e| {
        fail(
            "config_unwritable",
            format!("could not write {}: {e}", path.display()),
        )
    })?;
    let rendered = render::config_wrote(
        "assistant",
        name,
        &path.display().to_string(),
        ctx.format,
        ctx.f.quiet,
        ctx.colour,
    );
    ctx.emit(&rendered)
}

/// `config set permissions off|deny|allow` (Telegram spec, D12): whether
/// the gruntas plugin holds a Claude Code permission prompt for your phone,
/// and whether the phone may then allow it, or only deny it. Kept under
/// `permissionPrompts`, never Claude Code's own `permissions` rules. Only a
/// person raises it, a yes typed at a terminal, as `remote`; a phone lowers
/// it with the `lower` host command.
#[cfg(feature = "harness")]
fn config_set_permissions(ctx: &mut Ctx, value: Option<&str>) -> Result<(), Error> {
    use gruntas_client::remote::{Lowered, PERMISSION_PROMPTS_KEY};
    let values = Lowered::Permissions.values();
    let Some(value) = value.map(str::trim) else {
        return Err(Problem::new("missing_argument", "Pass the value")
            .fix(
                "Like this",
                format!("gruntas config set permissions <{}>", values.join("|")),
            )
            .into());
    };
    let Some(value) = values.iter().copied().find(|v| *v == value) else {
        return Err(fail(
            "bad_config_value",
            format!(
                "{:?} is not a permissions setting. Use {}",
                value.escape_debug().to_string(),
                values.join(", ")
            ),
        ));
    };
    super::chain::need_person(
        ctx,
        "gruntas config set permissions sets whether your phone answers Claude Code's permission prompts here",
        false,
    )?;
    let lets = match value {
        "off" => "Claude Code's permission prompts wait on this machine alone, as before",
        "deny" => {
            "the gruntas plugin hold each Claude Code permission prompt for up to 9 minutes, and your phone deny it in one tap"
        }
        _ => {
            "the gruntas plugin hold each Claude Code permission prompt for up to 9 minutes, and your phone deny it, or allow it once with a second Face ID (at remote full, under an approval key pinned here)"
        }
    };
    let _ = writeln!(ctx.io.stderr, "permissions {value} lets {lets}.");
    if !super::input::person_yes(
        ctx,
        "confirm",
        &format!("Set permissions to {value}? [y/N]"),
    )? {
        return Err(crate::output::errors::cancelled());
    }
    let path = config::global_path()?;
    config::edit(&path, |raw| {
        raw.insert(
            PERMISSION_PROMPTS_KEY.into(),
            serde_json::Value::String(value.into()),
        );
    })
    .map_err(|e| {
        fail(
            "config_unwritable",
            format!("could not write {}: {e}", path.display()),
        )
    })?;
    let rendered = render::config_wrote(
        "permissions",
        value,
        &path.display().to_string(),
        ctx.format,
        ctx.f.quiet,
        ctx.colour,
    );
    ctx.emit(&rendered)
}

/// `config set remote` and `gruntas remote` (Telegram spec, D10, D11,
/// R-TG-8): how much a browser device may do on this machine. Only a
/// person raises it, a yes typed at a terminal, as `steer`; a phone lowers
/// it with the `lower` host command.
#[cfg(feature = "harness")]
pub(crate) fn config_set_remote(ctx: &mut Ctx, value: Option<&str>) -> Result<(), Error> {
    use gruntas_client::remote::{KEY, Remote};
    let Some(value) = value else {
        return Err(Problem::new("missing_argument", "Pass the value")
            .fix(
                "Like this",
                format!("gruntas remote <{}>", Remote::NAMES.join("|")),
            )
            .into());
    };
    let level = Remote::parse(value).map_err(|e| fail("bad_config_value", e))?;
    super::chain::need_person(
        ctx,
        "gruntas remote sets how much your phone and other browser clients may do on this machine",
        false,
    )?;
    // At full, the approval keys to pin (D10): listed, and chosen, before
    // the yes that sets it.
    let pins = if level == Remote::Full {
        choose_pins(ctx)?
    } else {
        Vec::new()
    };
    let _ = writeln!(
        ctx.io.stderr,
        "remote {} lets a browser device send {} here.",
        level.name(),
        level.commands().join(", ")
    );
    if level == Remote::Full {
        let _ = writeln!(
            ctx.io.stderr,
            "It also takes step-up acts (plan approvals, rules, the lease, resume, permission prompts) signed by an approval key pinned here: {} newly pinned.",
            pins.len()
        );
    }
    if !super::input::person_yes(
        ctx,
        "confirm",
        &format!("Set remote to {}? [y/N]", level.name()),
    )? {
        return Err(crate::output::errors::cancelled());
    }
    let path = set_remote(level, &pins)?;
    // Each new pin signed by this machine and sent to the person's other
    // machines (the onboarding-link spec, D9), which add a machine by link
    // only on an approval key one of them pinned. Said, never fatal: the
    // pins hold here either way.
    #[cfg(unix)]
    if !pins.is_empty()
        && let Err(e) = publish_pins(ctx, &pins)
    {
        let _ = writeln!(
            ctx.io.stderr,
            "The pins hold here, and your other machines could not be told of them yet: {e}"
        );
    }
    let rendered = render::config_wrote(
        KEY,
        level.name(),
        &path.display().to_string(),
        ctx.format,
        ctx.f.quiet,
        ctx.colour,
    );
    ctx.emit(&rendered)
}

/// `remote` set to `level` in the global config and `pins` pinned there
/// beside the ones kept (D10), each replacing an earlier pin of its device:
/// after a person's yes at a terminal only. `gruntas telegram`'s second yes
/// (D6) calls it with the new phone's pin and `Remote::Full`.
#[cfg(feature = "harness")]
pub(crate) fn set_remote(
    level: gruntas_client::remote::Remote,
    pins: &[gruntas_client::approval::Pin],
) -> Result<std::path::PathBuf, Error> {
    use gruntas_client::approval::{PINS_KEY, Pin};
    let path = config::global_path()?;
    config::edit(&path, |raw| {
        raw.insert(
            gruntas_client::remote::KEY.into(),
            serde_json::Value::String(level.name().into()),
        );
        if !pins.is_empty() {
            let mut kept: Vec<Pin> = Pin::read(raw.get(PINS_KEY))
                .into_iter()
                .filter(|k| !pins.iter().any(|p| p.device == k.device))
                .collect();
            kept.extend(pins.iter().cloned());
            raw.insert(
                PINS_KEY.into(),
                serde_json::to_value(kept).unwrap_or_default(),
            );
        }
    })
    .map_err(|e| {
        fail(
            "config_unwritable",
            format!("could not write {}: {e}", path.display()),
        )
    })?;
    Ok(path)
}

/// `pins`, just chosen by a person at this terminal, signed by this
/// machine (`add_machine::pin`) and published into the `approver_pins`
/// record every machine reads (`add_link::publish`).
#[cfg(all(feature = "harness", unix))]
fn publish_pins(ctx: &Ctx, pins: &[gruntas_client::approval::Pin]) -> Result<(), String> {
    use gruntas_client::add_machine::{self, AtTerminal, PinWitness, Record};
    use gruntas_client::approval::ApprovalKeys;
    use gruntas_client::assistant::{Fetched, OpenRecord, RecordKind, RecordStore, open_record};
    use std::io::IsTerminal;
    let at = AtTerminal::confirm(
        std::io::stdin().is_terminal(),
        std::io::stderr().is_terminal(),
        super::in_ci(ctx),
    )
    .ok_or("they are pinned only from a terminal")?;
    let k = super::synced::keys(ctx).map_err(|e| e.code())?;
    let api = super::synced::signed(ctx, &k, "remote").map_err(|e| e.code())?;
    let person = api.user_id().map_err(|e| e.code())?;
    let signing = k.signing().map_err(|e| e.code())?;
    let listed =
        match gruntas_harness::sync::records::Registry(&api).get(RecordKind::ApprovalKeys, 0) {
            Ok(Fetched::Record(row)) => {
                let at = OpenRecord {
                    person: &person,
                    keys: &k.user,
                    chain: &k.chain,
                    seen: None,
                    pins: &[],
                    epoch: 0,
                    attributed: false,
                    floors: gruntas_client::assistant::attributed::Floors::NONE,
                };
                open_record::<ApprovalKeys>(&row.sealed, &at)
                    .map_err(|e| e.to_string())?
                    .record
                    .listed(&person, &k.chain)
            }
            Ok(_) => Vec::new(),
            Err(e) => return Err(e.message),
        };
    let signed = pins
        .iter()
        .filter_map(|p| {
            listed
                .iter()
                .find(|l| l.device.to_string() == p.device && l.fingerprint == p.fingerprint)
        })
        .map(|l| add_machine::pin(&person, &k.device, &signing, l, PinWitness::Terminal(at)))
        .collect::<Result<Vec<_>, String>>()?;
    let w = gruntas_harness::sync::add_link::Writer {
        api: &api,
        person: &person,
        keys: &k.user,
        chain: &k.chain,
        device: k.device,
        signing: &signing,
    };
    gruntas_harness::sync::add_link::publish(
        &w,
        &Record {
            pins: signed,
            locks: Vec::new(),
        },
    )
}

/// The person's browser devices with the approval keys they published
/// (D10), shown numbered, and the ones the person picks to pin. None
/// listed on a machine without sync keys, or when no browser published one.
#[cfg(feature = "harness")]
fn choose_pins(ctx: &mut Ctx) -> Result<Vec<gruntas_client::approval::Pin>, Error> {
    use gruntas_client::approval::{Pin, grouped};
    if let Ok(path) = config::global_path() {
        let raw: Option<serde_json::Map<String, serde_json::Value>> = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        let kept = raw
            .map(|raw| Pin::read(raw.get(gruntas_client::approval::PINS_KEY)))
            .unwrap_or_default();
        if !kept.is_empty() {
            let _ = writeln!(
                ctx.io.stderr,
                "Pinned here already: {}.",
                kept.iter()
                    .map(|p| grouped(&p.fingerprint))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    // Pins are optional at full: a list that cannot be read is said, and
    // the yes is still asked, with nothing new to pin.
    let listed = match approval_keys(ctx) {
        Ok(Some(l)) => l,
        Ok(None) => {
            let _ = writeln!(
                ctx.io.stderr,
                "This machine has no sync keys, so no approval key can be pinned here yet: step-up acts from a phone stay refused."
            );
            return Ok(Vec::new());
        }
        Err(e) => {
            let _ = writeln!(
                ctx.io.stderr,
                "Your browser devices' approval keys could not be read ({}), so none is pinned now.",
                e.code()
            );
            return Ok(Vec::new());
        }
    };
    let keyed: Vec<&BrowserKey> = listed.iter().filter(|b| b.fingerprint.is_some()).collect();
    let _ = writeln!(
        ctx.io.stderr,
        "Your browser devices and their approval keys:"
    );
    if listed.is_empty() {
        let _ = writeln!(
            ctx.io.stderr,
            "  none. Add one with gruntas telegram or gruntas machines add."
        );
    }
    let mut n = 0;
    for BrowserKey {
        name, fingerprint, ..
    } in &listed
    {
        match fingerprint {
            Some(fp) => {
                n += 1;
                let _ = writeln!(
                    ctx.io.stderr,
                    "  {n}. {} · approval key {}",
                    super::sync::printable(name),
                    grouped(fp)
                );
            }
            None => {
                let _ = writeln!(
                    ctx.io.stderr,
                    "  -  {} · no approval key published yet",
                    super::sync::printable(name)
                );
            }
        }
    }
    if keyed.is_empty() {
        return Ok(Vec::new());
    }
    let _ = writeln!(
        ctx.io.stderr,
        "Compare each key with the one under Settings on that device before you pin it."
    );
    let q = crate::output::problem::Question::text(
        "pins",
        "Pin which approval keys? Their numbers (1,2), or Enter for none",
    )
    .person_only();
    let typed = super::input::text(ctx, &q, None)?;
    let picked = picked(&typed, keyed.len()).ok_or_else(crate::output::errors::cancelled)?;
    Ok(picked
        .into_iter()
        .map(|i| Pin {
            device: keyed[i].device.clone(),
            fingerprint: keyed[i].fingerprint.clone().unwrap_or_default(),
        })
        .collect())
}

/// The 0-based picks in `typed`, numbers from 1 to `most` split by commas
/// or spaces, each once; none for an empty line, `None` for anything else.
#[cfg(feature = "harness")]
fn picked(typed: &str, most: usize) -> Option<Vec<usize>> {
    let mut out = Vec::new();
    for part in typed.split([',', ' ']).filter(|p| !p.is_empty()) {
        let n: usize = part.parse().ok().filter(|n| (1..=most).contains(n))?;
        if !out.contains(&(n - 1)) {
            out.push(n - 1);
        }
    }
    Some(out)
}

/// A browser device on the verified list, in hex, with the fingerprint of
/// the approval key it published, if any.
#[cfg(feature = "harness")]
struct BrowserKey {
    device: String,
    name: String,
    fingerprint: Option<String>,
}

/// Every browser device on the verified list, with its approval key.
/// `None` when this machine has no sync keys.
#[cfg(all(feature = "harness", not(unix)))]
fn approval_keys(_ctx: &Ctx) -> Result<Option<Vec<BrowserKey>>, Error> {
    // Sync runs on unix only (cli::synced), so there are no sync keys here.
    Ok(None)
}

/// Every browser device on the verified list, with its approval key.
/// `None` when this machine has no sync keys.
#[cfg(all(feature = "harness", unix))]
fn approval_keys(ctx: &Ctx) -> Result<Option<Vec<BrowserKey>>, Error> {
    use gruntas_client::approval::ApprovalKeys;
    use gruntas_client::assistant::{Fetched, OpenRecord, RecordKind, RecordStore, open_record};
    use gruntas_client::device_chain::Kind;
    match super::synced::keys(ctx) {
        Err(e) if e.code() == "not_set_up" => return Ok(None),
        r => r.map(|_| ())?,
    }
    // The newest list, so a phone paired a moment ago is on it.
    super::synced::current(ctx)?;
    let k = super::synced::keys(ctx)?;
    let api = super::synced::signed(ctx, &k, "remote")?;
    let person = api.user_id()?;
    let published =
        match gruntas_harness::sync::records::Registry(&api).get(RecordKind::ApprovalKeys, 0) {
            Ok(Fetched::Record(row)) => {
                let at = OpenRecord {
                    person: &person,
                    keys: &k.user,
                    chain: &k.chain,
                    seen: None,
                    pins: &[],
                    epoch: 0,
                    attributed: false,
                    floors: gruntas_client::assistant::attributed::Floors::NONE,
                };
                open_record::<ApprovalKeys>(&row.sealed, &at)
                    .map_err(|e| {
                        fail(
                            e.code(),
                            format!("your published approval keys are refused: {e}"),
                        )
                    })?
                    .record
                    .listed(&person, &k.chain)
            }
            Ok(_) => Vec::new(),
            Err(e) => {
                return Err(fail(
                    &e.code,
                    format!("could not read your published approval keys: {}", e.message),
                ));
            }
        };
    Ok(Some(
        k.chain
            .devices()
            .iter()
            .filter(|d| d.kind == Kind::Browser)
            .map(|d| BrowserKey {
                device: d.id().to_string(),
                name: d.name.clone(),
                fingerprint: published
                    .iter()
                    .find(|p| p.device == d.id())
                    .map(|p| p.fingerprint.clone()),
            })
            .collect(),
    ))
}

/// `config get <key>`: the effective value and the layer it came from.
pub(crate) fn config_get(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let Some(key) = args.first() else {
        return Err(Problem::new("missing_argument", "Pass the key")
            .why(format!("Keys: {}", config::known_keys().join(", ")))
            .fix("Like this", "gruntas config get workspace")
            .into());
    };
    config::known(key).map_err(|e| fail("unknown_config_key", e))?;
    let (value, source) = match key.as_str() {
        "workspace" => {
            let cfg = config::load("", ctx.io.env, &ctx.f.workspace)
                .map_err(|e| fail("bad_config", e))?;
            let source = cfg
                .sources
                .get("workspace")
                .cloned()
                .unwrap_or_else(|| "none".into());
            (cfg.workspace, source)
        }
        #[cfg(feature = "harness")]
        other => effective_global(ctx, other)?,
        #[cfg(not(feature = "harness"))]
        _ => unreachable!("known() admits workspace alone"),
    };
    let rendered = render::config_got(key, &value, &source, ctx.format, ctx.f.quiet, ctx.colour);
    ctx.emit(&rendered)
}

/// The effective `defaultMode`, `rollover`, `steer` or `decide` for the working directory.
#[cfg(feature = "harness")]
pub(super) fn effective_global(ctx: &Ctx, key: &str) -> Result<(String, String), Error> {
    use crate::settings;
    use gruntas_harness::{permissions, protocol::PermissionMode, trust};
    use std::sync::Arc;
    let config = super::prompt::config_json()?;
    let raw = config.as_object().cloned().unwrap_or_default();
    if key == "assistant" {
        // As the daemon reads it (`sync::assistant::setting`): a value it
        // cannot read is off.
        return Ok(match raw.get(key).filter(|v| !v.is_null()) {
            None => ("on".into(), "default".into()),
            Some(v) if v.as_str() == Some("on") => ("on".into(), "global".into()),
            Some(v) if v.as_str() == Some("off") => ("off".into(), "global".into()),
            Some(_) => {
                return Err(fail(
                    "bad_config",
                    format!(
                        "{}: assistant is neither on nor off, so this machine refuses the assistant's actions",
                        config::global_text()
                    ),
                ));
            }
        });
    }
    if key == "permissions" {
        use gruntas_client::remote::{Lowered, PERMISSION_PROMPTS_KEY};
        // As the daemon reads it (`sync::remote::permission_prompts`): off
        // unless a value it knows is named.
        return Ok(
            match raw.get(PERMISSION_PROMPTS_KEY).filter(|v| !v.is_null()) {
                None => ("off".into(), "default".into()),
                Some(v) => match v
                    .as_str()
                    .filter(|s| Lowered::Permissions.rank(s).is_some())
                {
                    Some(s) => (s.into(), "global".into()),
                    None => {
                        return Err(fail(
                            "bad_config",
                            format!(
                                "{}: permissionPrompts is not off, deny or allow, so this machine holds no permission prompt",
                                config::global_text()
                            ),
                        ));
                    }
                },
            },
        );
    }
    #[cfg(not(unix))]
    if key == HARNESS_KEY {
        return Err(harness_unsupported());
    }
    #[cfg(unix)]
    if key == HARNESS_KEY {
        use gruntas_harness::sync::start_engine::{DEFAULT_HARNESS, harness_word, parse_harness};
        // Global only, as a start reads it; a value that does not read is
        // said, never shown as the default.
        return Ok(match raw.get(key).filter(|v| !v.is_null()) {
            None => (harness_word(DEFAULT_HARNESS).into(), "default".into()),
            Some(v) => {
                let h = v.as_str().map(parse_harness).transpose().map_err(|e| {
                    fail(
                        "bad_config",
                        format!("{}: harness: {e}", config::global_text()),
                    )
                })?;
                (
                    harness_word(h.ok_or_else(|| {
                        fail(
                            "bad_config",
                            format!("{}: harness is not a string", config::global_text()),
                        )
                    })?)
                    .into(),
                    "global".into(),
                )
            }
        });
    }
    if key == gruntas_client::remote::KEY {
        use gruntas_client::remote::Remote;
        // As the host reads it (`sync::remote::level`), but a value that
        // does not read is said, never shown as off.
        return Ok(match raw.get(key).filter(|v| !v.is_null()) {
            None => (Remote::default().name().into(), "default".into()),
            Some(v) => {
                let r = v.as_str().map(Remote::parse).transpose().map_err(|e| fail("bad_config", format!("{}: remote: {e}, so this machine takes only ping and lower from a browser", config::global_text())))?;
                (r.ok_or_else(|| fail("bad_config", format!("{}: remote is not a string, so this machine takes only ping and lower from a browser", config::global_text())))?.name().into(), "global".into())
            }
        });
    }
    if key == autoupgrade::MODE_KEY || key == autoupgrade::WINDOW_KEY {
        // Global only, as the daemon reads them: no repository or
        // environment layer names either, and a value that does not read
        // is said, never shown as the default. Only the key asked is read:
        // the other one unreadable is not this one's error.
        let only: serde_json::Map<String, serde_json::Value> = raw
            .get(key)
            .map(|v| (key.to_string(), v.clone()))
            .into_iter()
            .collect();
        let settings =
            autoupgrade::Settings::read(&serde_json::Value::Object(only)).map_err(|e| {
                fail(
                    "bad_config",
                    format!(
                        "{}: {e}, so this machine does not upgrade itself",
                        config::global_text()
                    ),
                )
            })?;
        let value = if key == autoupgrade::MODE_KEY {
            settings.mode.name().to_string()
        } else {
            settings.window.to_string()
        };
        let source = if raw.get(key).is_some_and(|v| !v.is_null()) {
            "global"
        } else {
            "default"
        };
        return Ok((value, source.into()));
    }
    if key == gruntas_harness::start_settings::KEY {
        // As the daemon reads it (`start_settings::dial`): Go ahead only
        // when it says go.
        let source = if raw.get(key).is_some_and(|v| !v.is_null()) {
            "global"
        } else {
            "default"
        };
        return Ok((
            gruntas_harness::start_settings::Dial::of(&raw)
                .name()
                .into(),
            source.into(),
        ));
    }
    if key == "steer" || key == "decide" || key == RENAME_KEY {
        // Global only: no repository or environment layer names it.
        return Ok(match raw.get(key).filter(|v| !v.is_null()) {
            None => (
                gruntas_harness::steer::Setting::default().name().into(),
                "default".into(),
            ),
            Some(v) => {
                let s = v
                    .as_str()
                    .map(gruntas_harness::steer::Setting::parse)
                    .transpose()
                    .map_err(|e| {
                        fail(
                            "bad_config",
                            format!("{}: {key}: {e}", config::global_text()),
                        )
                    })?;
                (
                    s.ok_or_else(|| {
                        fail(
                            "bad_config",
                            format!("{}: {key} is not a string", config::global_text()),
                        )
                    })?
                    .name()
                    .into(),
                    "global".into(),
                )
            }
        });
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    let home = Some(ctx.env("HOME"))
        .filter(|h| !h.trim().is_empty())
        .map(std::path::PathBuf::from);
    let store = trust::Store::new(
        Some(super::providers::gruntas_dir()?.join(trust::FILE)),
        home,
    );
    let permissions = super::prompt::permissions_config(
        ctx,
        &config,
        Arc::new(move |root: &std::path::Path| store.trusts(root)),
        false,
    );
    let loaded =
        permissions::settings::load(&permissions, &cwd).map_err(super::prompt::bad_settings)?;
    if key == "rollover" {
        let global = settings::global_rollover(&raw)
            .map(|v| gruntas_harness::protocol::Rollover::parse(&v))
            .transpose()
            .map_err(|e| fail("bad_config", format!("{}: {e}", config::global_text())))?;
        let (r, source) = settings::effective_rollover(loaded.rollover, global);
        return Ok((settings::rollover_name(r).into(), source.into()));
    }
    let saved = settings::default_mode(&raw);
    let effective = loaded.default_mode.unwrap_or_default();
    // The value config.json names is the source unless a file read after it
    // (a trusted repository's, Claude Code's) set another.
    let source = match saved.as_deref().and_then(PermissionMode::parse) {
        _ if saved.is_none() && loaded.default_mode.is_none() => "default",
        Some(m) if m == effective => "global",
        _ => "repo or Claude Code settings",
    };
    Ok((effective.name().into(), source.into()))
}

pub(crate) fn config_unset(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let Some(key) = args.first() else {
        return Err(Problem::new("missing_argument", "Pass the key")
            .why(format!("Keys: {}", config::known_keys().join(", ")))
            .fix("Like this", "gruntas config unset workspace")
            .into());
    };
    if config::GLOBAL_ONLY.contains(&key.as_str()) {
        return Err(
            Problem::new("bad_config_key", format!("{key} cannot be removed"))
                .fix(
                    "Set it to a value instead",
                    format!("gruntas config set {key} <value>"),
                )
                .into(),
        );
    }
    config::known(key).map_err(|e| fail("unknown_config_key", e))?;
    let path = config_file(ctx)?;
    config::unset(&path, key).map_err(|e| {
        fail(
            "config_unwritable",
            format!("could not write {}: {e}", path.display()),
        )
    })?;
    let rendered = render::config_wrote(
        key,
        "",
        &path.display().to_string(),
        ctx.format,
        ctx.f.quiet,
        ctx.colour,
    );
    ctx.emit(&rendered)
}

/// The file a write goes to: the machine's under --global, else the
/// repository's, and a refusal outside one.
fn config_file(ctx: &Ctx) -> Result<std::path::PathBuf, Error> {
    if ctx.f.global {
        return config::global_path();
    }
    config::repo_path("").ok_or_else(|| {
        fail(
            "not_in_a_repository",
            "the repo config lives at <git-root>/.gruntas/config.json and there is no git root here. Run it inside the \
             repository, or pass --global for the machine-wide file",
        )
    })
}

/// A person at a terminal picks from the stored keys; anyone else gets
/// `otherwise`, since a question with nobody to answer it is a hang.
fn ask_for_workspace(ctx: &Ctx, title: &str, otherwise: Error) -> Result<String, Error> {
    if !interactive(ctx) {
        return Err(otherwise);
    }
    let stored = creds::stored_workspaces();
    if stored.is_empty() {
        return Err(crate::output::errors::not_signed_in(
            "No keys are stored to pick from",
        ));
    }
    pick_workspace(title, &stored)
}

fn pick_workspace(title: &str, stored: &[WorkspaceKey]) -> Result<String, Error> {
    let labels: Vec<String> = stored
        .iter()
        .map(|k| {
            let mut label = if k.workspace_name.is_empty() {
                k.name.clone()
            } else {
                format!("{}  ·  {}", k.workspace_name, k.name)
            };
            if k.default {
                label += "  (default)";
            }
            label
        })
        .collect();
    let at = super::input::here::select(&crate::output::problem::Question::select(
        "workspace",
        title,
        labels,
    ))?;
    Ok(stored[at].name.clone())
}
