//! `gruntas connect` and `gruntas disconnect`: a model source, by vendor and
//! method — a Claude subscription through Claude Code's own login
//! (`claude:work`, R-INST-2), a ChatGPT subscription through Codex's
//! (`codex:team`), or an API key, which runs as one of those accounts —
//! and `gruntas providers add|list|remove`,
//! the same instances by backend kind, one level down. The sign-in itself
//! is `gruntas_harness::connect`, which every front end shares; this file is the
//! terminal it asks and tells through, and the words of each result.
//!
//! A definition names the variable its key is read from and never holds the
//! key, so config.json stays something that can sync between hosts; a key
//! pasted, piped (`--key-stdin`) or referenced (`--key-ref`) is stored in
//! the provider credentials file instead (`gruntas_harness::keys`). A
//! Claude Code login is Claude Code's: gruntas asks `claude auth status`
//! whether there is one and never reads it (R-BACK-2); a Codex login is
//! Codex's, asked of `codex app-server`'s `account/read`, or `codex login
//! status` (R-BACK-3).

use super::{Ctx, auth};
use crate::output::Format;
use crate::output::fix::capitalised;
use crate::output::problem::Problem;
use gruntas_api::{Error, fail};
use gruntas_harness::connect::{
    self, Answer, AuthInteraction, Connected, MakeDefault, Method, Notice, Options, Prompt,
    ProviderAuth, Request, SignedOut,
};
use gruntas_harness::engine::EngineError;
use gruntas_harness::instances::Auth;
use gruntas_harness::keys::KeyRef;
use serde_json::{Value, json};
use std::io::Write;
use std::path::PathBuf;

/// gruntas's home, for the harness: without one there is none, and the
/// harness runs nothing rather than read keys, trust or commands from
/// anywhere else.
pub(super) fn gruntas_dir() -> Result<PathBuf, Error> {
    gruntas_api::home::get()
}

/// gruntas's one credentials file, in its home.
pub(super) fn credentials_path() -> Result<PathBuf, Error> {
    gruntas_api::creds::credentials_path()
}

/// config.json, for the harness.
pub(super) fn config_path() -> Result<PathBuf, Error> {
    crate::config::global_path()
}

const PROVIDERS: &[&str] = &[
    "anthropic",
    "openai",
    "xai",
    "openrouter",
    "openai-compatible",
    "supergrok",
    "claude",
    "codex",
];

fn engine(e: EngineError) -> Error {
    fail(&e.code, e.message)
}

/// Text from elsewhere — an authorization server's URL and code — reaches
/// the terminal without anything that could move the cursor or repaint it.
fn plain(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

/// The person at this terminal, as `gruntas_harness::connect` asks and tells
/// them: stderr, so stdout stays the one answer a script parses; a prompt
/// only with a person there, else the flag that answers it.
struct Terminal<'a> {
    stderr: &'a mut dyn Write,
    interactive: bool,
    open: bool,
    colour: bool,
}

impl AuthInteraction for Terminal<'_> {
    fn interactive(&self) -> bool {
        self.interactive
    }

    fn prompt(&mut self, prompt: Prompt<'_>) -> Result<Answer, EngineError> {
        let (Prompt::Text { message, flag, .. }
        | Prompt::Secret { message, flag }
        | Prompt::Select { message, flag, .. }) = &prompt;
        if !self.interactive {
            return Err(EngineError::new(
                "bad_argument",
                format!("nobody is at a terminal to ask “{message}”. Pass {flag}"),
            ));
        }
        let left =
            |e: Error| EngineError::new(&e.code(), "nothing was chosen and nothing was changed");
        use crate::output::problem::Question;
        match prompt {
            Prompt::Text {
                message, initial, ..
            } => {
                let q = Question::text("text", message);
                let q = if initial.is_empty() {
                    q
                } else {
                    q.default(initial)
                };
                super::input::here::text(&q).map(Answer::Text).map_err(left)
            }
            Prompt::Secret { message, .. } => {
                super::input::here::text(&Question::text("secret", message).secret())
                    .map(Answer::Text)
                    .map_err(left)
            }
            Prompt::Select {
                message, options, ..
            } => super::input::here::select(&Question::select(
                "pick",
                message,
                options.iter().map(ToString::to_string),
            ))
            .map(Answer::Choice)
            .map_err(left),
        }
    }

    fn notify(&mut self, notice: Notice<'_>) {
        let _ = match notice {
            // gruntas's own words around a vendor's, dimmed so the vendor's
            // prompts and the result stand out.
            Notice::Info(s) | Notice::Progress(s) => {
                // A vendor's own login follows: a command run for the person.
                if s.contains("own login follows") {
                    super::journey::record(super::journey::Event::Command("vendor login"));
                }
                writeln!(
                    self.stderr,
                    "{}",
                    crate::output::paint(self.colour, crate::output::DIM, s)
                )
            }
            Notice::AuthUrl { url, message } => {
                super::journey::record(super::journey::Event::Link);
                let _ = writeln!(self.stderr, "{message}\n  {}", plain(url));
                if self.open && auth::open_browser(url) {
                    let _ = writeln!(
                        self.stderr,
                        "(opened in your browser, waiting for it to finish)"
                    );
                }
                Ok(())
            }
            Notice::DeviceCode { url, code, message } => {
                super::journey::record(super::journey::Event::Link);
                writeln!(
                    self.stderr,
                    "Open {}\nand enter the code {} {message}. Waiting…",
                    plain(url),
                    plain(code)
                )
            }
        };
        let _ = self.stderr.flush();
    }
}

fn options(ctx: &Ctx) -> Result<Options, Error> {
    let o = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    let key = match (ctx.f.key_stdin, o(&ctx.f.key_ref)) {
        (true, Some(_)) => return Err(fail("bad_flag", "--key-stdin and --key-ref each give the key. Pass one")),
        (true, None) if ctx.io.stdin_tty => return Err(fail("bad_flag", "--key-stdin reads a key piped in. At a terminal leave it out and paste the key at the prompt, which does not echo it")),
        (true, None) => {
            let raw = super::input::piped(64 * 1024, true).map_err(|e| fail("bad_flag", format!("--key-stdin: {}", e.fix())))?;
            if raw.len() > 64 * 1024 {
                return Err(fail("bad_flag", "--key-stdin: more than 64 KiB was piped in, which is no key"));
            }
            // Piped in, it is the key itself, whatever it starts with.
            Some(KeyRef::literal(&raw).map_err(|e| format!("--key-stdin: {e}")))
        }
        (false, Some(r)) => Some(match KeyRef::parse(&r) {
            Ok(KeyRef::Literal(_)) => Err("--key-ref takes '$VAR' or '!command'. A key itself goes in with --key-stdin, or at the prompt".to_string()),
            k => k,
        }),
        (false, None) => None,
    };
    let key = key.transpose().map_err(|e| fail("bad_flag", e))?;
    Ok(Options {
        name: o(&ctx.f.name),
        api_key_env: o(&ctx.f.api_key_env),
        base_url: o(&ctx.f.base_url),
        binary: o(&ctx.f.binary),
        config_dir: o(&ctx.f.config_dir),
        key,
    })
}

/// The shared sign-in, over this invocation's config and environment, and
/// the terminal it asks at — `asks` false for a command that never asks.
fn parts<'a>(ctx: &'a mut Ctx, asks: bool) -> Result<(ProviderAuth<'a>, Terminal<'a>), Error> {
    let interactive = asks && super::interactive(ctx) && ctx.io.stdin_tty;
    let open = !ctx.f.no_browser && !auth::headless(ctx);
    let pa = ProviderAuth {
        config: config_path()?,
        credentials: credentials_path()?,
        env: ctx.io.env,
    };
    // Its notices go to stderr, so stderr's terminal decides their colour.
    let colour = ctx.colour && ctx.io.err_tty;
    Ok((
        pa,
        Terminal {
            stderr: &mut *ctx.io.stderr,
            interactive,
            open,
            colour,
        },
    ))
}

/// `gruntas connect [vendor|instance]`: the vendor, its method and the
/// account given or — with a person at the terminal — picked, then signed
/// in; again on an instance that exists renews its login.
pub(super) fn connect(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if args.len() > 1 {
        return Err(fail(
            "unexpected_argument",
            format!(
                "gruntas connect takes one vendor or account, and got {:?}",
                args.join(" ")
            ),
        ));
    }
    let method = match ctx.f.method.trim() {
        "" => None,
        m => Some(Method::parse(m).ok_or_else(|| {
            fail(
                "bad_flag",
                format!("--method {m:?} is not a way in. It takes subscription, device or api-key"),
            )
        })?),
    };
    // A subscription is never shared (D12): refused before it is signed in.
    if ctx.f.shareable && matches!(method, Some(Method::Subscription | Method::Device)) {
        return Err(fail(
            "never_shared",
            "a subscription login is never shared: Anthropic's and OpenAI's terms forbid making a personal account available to others. Connect an API key to share, with --method api-key --shareable",
        ));
    }
    let opts = options(ctx)?;
    let make_default = ctx.f.default;
    // One answer is not a question (D8): with a person here and exactly
    // one harness, not signed in, its own login opens directly.
    let lone = (args.is_empty()
        && method.is_none()
        && opts.name.is_none()
        && opts.binary.is_none()
        && opts.config_dir.is_none()
        && opts.base_url.is_none()
        && opts.api_key_env.is_none()
        && opts.key.is_none()
        && super::interactive(ctx)
        && ctx.io.stdin_tty)
        .then(|| super::setup::lone_vendor(ctx))
        .flatten();
    let (args, method) = match lone {
        Some(vendor) => (vec![vendor.to_string()], Some(Method::Subscription)),
        None => (args.to_vec(), method),
    };
    let done = {
        let (pa, mut ui) = parts(ctx, true)?;
        let mut req = pa
            .request(args.first().map(String::as_str), method, opts, &mut ui)
            .map_err(engine)?;
        if make_default {
            req.default = MakeDefault::Always;
        }
        pa.connect(&req, &mut ui).map_err(engine)?
    };
    super::status::accounts_changed(ctx);
    #[cfg(unix)]
    if ctx.f.shareable {
        let home = super::chain::home(ctx)?;
        super::cluster::mark_connected(&done.resolved, &home).map_err(|e| {
            fail(
                &e.code(),
                format!(
                    "{} is connected, and not shared: {}",
                    done.instance,
                    e.fix()
                ),
            )
        })?;
    }
    report(
        ctx,
        &done,
        if done.renewed { "renewed" } else { "connected" },
    )
}

pub(super) fn add(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let provider = args
        .first()
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let way = PROVIDERS
        .contains(&provider.as_str())
        .then(|| connect::by_provider(&provider, ctx.f.device))
        .flatten();
    let Some(way) = way else {
        let said = if provider.is_empty() {
            "no provider".to_string()
        } else {
            format!("{provider:?}")
        };
        // SuperGrok stays in PROVIDERS only to be refused with D4's line.
        let offered: Vec<&str> = PROVIDERS
            .iter()
            .copied()
            .filter(|p| *p != "supergrok")
            .collect();
        return Err(fail(
            "bad_argument",
            format!(
                "{said} is not a provider gruntas's engine speaks. It speaks {}",
                offered.join(", ")
            ),
        ));
    };
    // `add` asks nothing: what it makes is on its command line.
    if provider == "openai-compatible" && ctx.f.name.trim().is_empty() {
        return Err(Problem::new("bad_flag", "openai-compatible needs --name").fix("Like this", "gruntas connect openai-compatible --name local --base-url http://127.0.0.1:11434/v1").into());
    }
    if provider == "openai-compatible" && ctx.f.base_url.trim().is_empty() {
        return Err(fail(
            "bad_flag",
            "openai-compatible needs --base-url, e.g. http://127.0.0.1:11434/v1",
        ));
    }
    let opts = options(ctx)?;
    let done = {
        let (pa, mut ui) = parts(ctx, false)?;
        pa.connect(
            &Request {
                method: way,
                instance: None,
                options: opts,
                default: MakeDefault::Never,
            },
            &mut ui,
        )
        .map_err(engine)?
    };
    super::status::accounts_changed(ctx);
    report(ctx, &done, "added")
}

/// What a connection made, the same words for `connect` and `add`.
fn report(ctx: &mut Ctx, done: &Connected, verb: &str) -> Result<(), Error> {
    let path = config_path()?;
    let (instance, kind, r) = (&done.instance, &done.definition, &done.resolved);
    let def = serde_json::to_value(kind).expect("a definition serializes");
    let key_env =
        (r.auth == Auth::ApiKey || !r.api_key_env.is_empty()).then(|| r.api_key_env.clone());
    let codex = kind.tag() == "codex-app-server";
    if ctx.format != Format::Human {
        let mut report =
            json!({ "instance": instance, "kind": kind.tag(), "config": path, "definition": def });
        if verb != "added" {
            report["renewed"] = json!(done.renewed);
        }
        if let Some(k) = &key_env {
            report["api_key_env"] = json!(k);
        }
        if let Some(s) = r.stored.source() {
            report["key_source"] = json!(s);
            report["credentials"] = json!(credentials_path()?.display().to_string());
        }
        if verb != "added" {
            report["default_model"] = json!(done.default_model);
        }
        if let Some(v) = &done.vendor {
            report["signed_in"] = json!(v.logged_in);
            report["login"] = json!(v.describe);
            if codex {
                report["shared"] = json!(v.shared);
            }
        }
        let summary = format!("{verb} {instance}");
        return super::sessions::emit_data(ctx, report, summary);
    }
    // For a person: what happened, in one line; what it is, dimmed; and the
    // command to try it. Paths and binaries are `--json`'s and `gruntas
    // status`'s — a power user asks for them, nobody needs them to go on.
    let colour = ctx.colour;
    let dim = |s: &str| crate::output::paint(colour, crate::output::DIM, s);
    let mut lines = vec![crate::output::success(
        colour,
        &format!("{} {instance}", capitalised(verb)),
    )];
    let gruntas_harness::connect::Summary {
        facts,
        notes,
        signed_in_already,
    } = done.summary(verb == "added");
    let another = signed_in_already.then(|| {
        let (vendor, method) =
            gruntas_harness::instances::kind_connect(kind.tag()).unwrap_or_default();
        format!("gruntas connect {vendor} --method {method} --name <new>")
    });
    lines.push(dim(&format!("  {}", capitalised(&facts.join(" · ")))));
    lines.extend(
        notes
            .iter()
            .map(|n| format!("  {}", crate::output::warning(colour, n))),
    );
    let try_it = match &done.default_model {
        Some(_) => "gruntas".to_string(),
        None => format!(
            "gruntas --model {instance}/{}",
            done.model().unwrap_or("<model>")
        ),
    };
    // A stored $VAR that is unset cannot run anything yet.
    if !matches!(&r.stored, gruntas_harness::keys::Stored::Env(_) if r.api_key.is_empty()) {
        lines.push(crate::output::crumb_line("Try it", &try_it, colour));
    }
    if let Some(cmd) = another {
        lines.push(crate::output::crumb_line("Another account", &cmd, colour));
    }
    let _ = writeln!(ctx.io.stdout, "{}", lines.join("\n"));
    Ok(())
}

/// `gruntas disconnect [instance] [--remove]`: signs an instance out the way
/// its kind is signed in, and keeps its definition unless `--remove`.
pub(super) fn disconnect(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if args.len() > 1 {
        return Err(fail(
            "unexpected_argument",
            format!(
                "gruntas disconnect takes one account, and got {:?}",
                args.join(" ")
            ),
        ));
    }
    let (remove, own) = (ctx.f.remove, ctx.f.sign_out_vendor);
    let done = {
        let (pa, mut ui) = parts(ctx, true)?;
        let target = pa
            .disconnect_target(args.first().map(String::as_str), &mut ui)
            .map_err(engine)?;
        pa.disconnect(&target, remove, own, &mut ui)
            .map_err(engine)?
    };
    super::status::accounts_changed(ctx);
    let instance = &done.instance;
    let config = config_path()?;
    if ctx.format != Format::Human {
        let mut report = json!({ "instance": instance, "kind": done.kind, "removed_definition": done.removed_definition, "cleared_default": done.cleared_default });
        match &done.signed_out {
            SignedOut::Tokens { had } => {
                report["signed_out"] = json!("tokens");
                report["had_login"] = json!(had);
            }
            SignedOut::Vendor { command, home } => {
                report["signed_out"] = json!("vendor");
                report["command"] = json!(command);
                report["config_dir"] = json!(home.as_ref().map(|h| h.display().to_string()));
            }
            SignedOut::Key { var } => {
                report["signed_out"] = json!("key");
                report["api_key_env"] = json!(var);
            }
            SignedOut::StoredKey { var, set } => {
                report["signed_out"] = json!("stored_key");
                report["api_key_env"] = json!(var);
                report["api_key_env_set"] = json!(set);
            }
            SignedOut::Keyless => report["signed_out"] = json!("nothing"),
        }
        return super::sessions::emit_data(ctx, report, format!("disconnected {instance}"));
    }
    let out = &mut *ctx.io.stdout;
    let _ = match &done.signed_out {
        SignedOut::Tokens { had: true } => writeln!(
            out,
            "disconnected {instance}: its tokens are deleted from {}",
            credentials_path()?.display()
        ),
        SignedOut::Tokens { had: false } => writeln!(out, "{instance} had no login to delete"),
        SignedOut::Vendor { command, home } => {
            let at = home
                .as_ref()
                .map(|h| format!(" in {}", h.display()))
                .unwrap_or_default();
            writeln!(out, "disconnected {instance}: {command} signed it out{at}")
        }
        SignedOut::Key { var } => writeln!(
            out,
            "{instance} reads its key from ${var}, the environment's and not gruntas's to delete. To sign it out, unset it and take it out of your shell's startup files"
        ),
        SignedOut::StoredKey { var, set } => {
            let _ = writeln!(
                out,
                "disconnected {instance}: its stored key is deleted from {}",
                credentials_path()?.display()
            );
            match var {
                Some(v) if *set => writeln!(
                    out,
                    "${v} is set too, and is what {instance} reads now. To sign it out, unset it and take it out of your shell's startup files"
                ),
                Some(v) => writeln!(out, "it reads ${v} from now on, which is not set here"),
                None => Ok(()),
            }
        }
        SignedOut::Keyless => writeln!(
            out,
            "{instance} takes no key, so there is nothing to sign out of"
        ),
    };
    if done.removed_definition {
        let _ = writeln!(out, "its definition is removed from {}", config.display());
    }
    if let Some(m) = &done.cleared_default {
        let _ = writeln!(
            out,
            "the default model was {m}, so there is none now. Make a connection the default with gruntas connect <vendor> --method <method> --default"
        );
    }
    Ok(())
}

/// Every instance, where it runs, and whether it is ready — the readiness
/// check `gruntas providers list --check` prints, with the place each one runs beside it.
pub(super) fn list(ctx: &mut Ctx) -> Result<(), Error> {
    let (cfg, reg, reports) = super::status::reports(ctx)?;
    let rows: Vec<Value> = reports
        .iter()
        .map(|rep| {
            let r = &reg.instances[&rep.instance];
            let mut row = rep.json();
            row["provider"] = json!(r.provider);
            row["wire_api"] = json!(r.wire_api.name());
            row["base_url"] = json!(r.base_url);
            row["configured"] = json!(cfg.instances.contains_key(&r.name));
            // A backend has a binary and a config directory where an API
            // has a base URL.
            if let Some(b) = &r.backend {
                row["binary"] = json!(
                    b.path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| b.binary.clone())
                );
                row["config_dir"] = json!(b.home.as_ref().map(|p| p.display().to_string()));
            }
            row
        })
        .collect();
    if ctx.format != Format::Human {
        let summary = format!("{} instances", rows.len());
        return super::sessions::emit_data(ctx, json!({ "instances": rows }), summary);
    }
    let width = reports.iter().map(|r| r.instance.len()).max().unwrap_or(0);
    let out = &mut *ctx.io.stdout;
    for (rep, row) in reports.iter().zip(&rows) {
        let s = |k: &str| row[k].as_str().unwrap_or_default().to_string();
        let place = if row.get("binary").is_some() {
            s("binary")
        } else {
            s("base_url")
        };
        let _ = writeln!(
            out,
            "{:<width$}  {:<20}  {:<13}  {place}  ({})",
            rep.instance,
            rep.label,
            rep.readiness.label(),
            rep.source
        );
    }
    Ok(())
}

/// `gruntas providers next [--from ACCOUNT] [--tried A,B]` (pi plugin
/// R-PI-8): the signed-in Claude Code subscription a session on `--from`
/// moves to (`ladder::subscription_next`), the rollover setting for the
/// working directory, and until when `--from`'s limit holds.
pub(super) fn next(ctx: &mut Ctx) -> Result<(), Error> {
    use gruntas_harness::{
        instances::Registry,
        ladder,
        launch::{self, Harness},
        readiness,
    };
    let registry = Registry::resolve(&super::prompt::load_instances()?, ctx.io.env);
    let from = Some(ctx.f.from.trim())
        .filter(|f| !f.is_empty())
        .map(String::from);
    if let Some(f) = &from {
        launch::account(&registry, Harness::Claude, f)
            .map_err(|e| no_account(&registry, Harness::Claude, f, e))?;
    }
    let tried: Vec<String> = ctx
        .f
        .tried
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(String::from)
        .collect();
    let data = super::status::usage(ctx, &registry)?;
    let now = gruntas_store::now_ms();
    let (credentials, probe) = (credentials_path()?, super::status::neutral_probe(ctx)?);
    let signed_in = |name: &str| {
        registry.instances.get(name).is_some_and(|i| {
            readiness::check(i, &credentials, &probe)
                .refusal(i)
                .is_none()
        })
    };
    let next = ladder::subscription_next(
        &registry,
        &data,
        Harness::Claude,
        from.as_deref(),
        &tried,
        now,
    )
    .into_iter()
    .find(|n| signed_in(n));
    let resets_at = from
        .as_deref()
        .and_then(|f| ladder::limited_until(&data, &registry.current(f), now));
    // A repository's settings that cannot be read leave the global setting, else the default,
    // rather than no answer at all.
    let mode = super::workspace::effective_global(ctx, "rollover")
        .map(|(m, _)| m)
        .unwrap_or_else(|_| {
            use gruntas_harness::protocol::Rollover;
            let global = super::prompt::config_json()
                .ok()
                .and_then(|c| crate::settings::global_rollover(c.as_object()?))
                .and_then(|v| Rollover::parse(&v).ok());
            crate::settings::rollover_name(global.unwrap_or_default()).to_string()
        });
    if ctx.format != Format::Human {
        let summary = match &next {
            Some(n) => format!("next: {n} (rollover {mode})"),
            None => format!("no other subscription account has room (rollover {mode})"),
        };
        return super::sessions::emit_data(
            ctx,
            json!({ "next": next, "mode": mode, "resetsAt": resets_at }),
            summary,
        );
    }
    let _ = match &next {
        Some(n) => writeln!(ctx.io.stdout, "{n}  (rollover {mode})"),
        None => writeln!(
            ctx.io.stdout,
            "none: no other signed-in Claude Code subscription has room (rollover {mode})"
        ),
    };
    Ok(())
}

/// `gruntas providers rename [instance] [new-name]`: a new name — whole,
/// never prefixed — for an instance, its login and every place config.json names it with it; each
/// argument, left out at a terminal, is asked.
pub(super) fn rename(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if args.len() > 2 {
        return Err(fail(
            "unexpected_argument",
            format!(
                "gruntas providers rename takes an account and its new name, and got {:?}",
                args.join(" ")
            ),
        ));
    }
    let done = {
        let (pa, mut ui) = parts(ctx, true)?;
        let (from, new) = pa
            .rename_target(
                args.first().map(String::as_str),
                args.get(1).map(String::as_str),
                &mut ui,
            )
            .map_err(engine)?;
        pa.rename(&from, &new).map_err(engine)?
    };
    super::status::accounts_changed(ctx);
    if ctx.format != Format::Human {
        let summary = format!("renamed {} to {}", done.from, done.to);
        let report = json!({ "from": done.from, "to": done.to, "kind": done.kind, "moved_login": done.login, "default_model": done.default_model, "api_key_env": done.key_env });
        return super::sessions::emit_data(ctx, report, summary);
    }
    let colour = ctx.colour;
    let dim = |s: &str| crate::output::paint(colour, crate::output::DIM, s);
    let mut lines = vec![crate::output::success(
        colour,
        &format!("Renamed {} to {}", done.from, done.to),
    )];
    lines.extend(
        done.notes()
            .iter()
            .map(|n| dim(&format!("  {}", capitalised(n)))),
    );
    let _ = writeln!(ctx.io.stdout, "{}", lines.join("\n"));
    Ok(())
}

pub(super) fn remove(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let Some(instance) = args
        .first()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        return Err(Problem::new("bad_argument", "Name the account")
            .why("gruntas providers list shows them")
            .fix("Like this", "gruntas providers remove openai:work")
            .into());
    };
    let gone = {
        let (pa, _) = parts(ctx, false)?;
        pa.remove(&instance).map_err(engine)?
    };
    super::status::accounts_changed(ctx);
    // A backend account's directory holds the vendor's own login, which is
    // the vendor's to sign out of: gruntas leaves it as it is.
    let kept = gone.kept.map(|(dir, codex)| {
        let how = if codex { format!("Codex's login in it. Sign it out with gruntas disconnect {instance} first, or with CODEX_HOME={dir} codex logout") } else { format!("Claude Code's login in it. Sign it out with gruntas disconnect {instance} first, or with CLAUDE_CONFIG_DIR={dir} claude auth logout") };
        (dir, how)
    });
    if ctx.format != Format::Human {
        let summary = format!("removed {instance}");
        let mut report = json!({ "instance": instance, "removed_definition": gone.definition, "removed_login": gone.login });
        if let Some((dir, _)) = &kept {
            report["config_dir_kept"] = json!(dir);
        }
        return super::sessions::emit_data(ctx, report, summary);
    }
    let what = match (gone.definition, gone.login) {
        (true, true) => "its definition and its login",
        (true, false) => "its definition",
        _ => "its login",
    };
    let _ = writeln!(ctx.io.stdout, "removed {instance}: {what}");
    if let Some((dir, login)) = &kept {
        let _ = writeln!(
            ctx.io.stdout,
            "its config directory {dir} is kept, with {login}"
        );
    }
    Ok(())
}

/// `name` is not one of `harness`'s accounts: when nothing is called that,
/// the four-part error (D2) with the accounts there are and the command
/// that connects it; else `launch::account`'s own refusal.
pub(super) fn no_account(
    registry: &gruntas_harness::instances::Registry,
    harness: gruntas_harness::launch::Harness,
    name: &str,
    said: String,
) -> Error {
    if registry.instances.contains_key(&registry.current(name)) {
        return fail("no_account", said);
    }
    let here: Vec<String> = registry
        .instances
        .iter()
        .filter(|(_, i)| i.kind == harness.kind() && i.backend.is_some())
        .map(|(n, _)| n.clone())
        .collect();
    let (vendor, method) =
        gruntas_harness::instances::kind_connect(harness.kind()).unwrap_or_default();
    let connect = match name.split_once(':') {
        Some((_, rest)) => format!("gruntas connect {vendor} --method {method} --name {rest}"),
        None => format!("gruntas connect {vendor} --method {method} --name {name}"),
    };
    crate::output::errors::no_account(name, &here, &connect)
}
