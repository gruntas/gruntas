//! The gruntas command line. `run` is the whole entry point, taking its streams
//! and environment as arguments so tests never touch the process.

#[cfg(all(feature = "harness", unix))]
mod accept;
#[cfg(all(feature = "harness", unix))]
pub mod account;
#[cfg(all(feature = "harness", unix))]
mod add_link;
mod agent;
#[cfg(all(feature = "harness", unix))]
mod agents;
#[cfg(all(feature = "harness", unix))]
mod ask;
#[cfg(all(feature = "harness", unix))]
mod assistant;
mod auth;
mod billing;
#[cfg(all(feature = "harness", unix))]
pub(crate) mod board;
pub(crate) mod briefs;
#[cfg(feature = "sessions")]
mod budget;
pub mod catalog;
#[cfg(feature = "harness")]
mod chain;
#[cfg(all(feature = "harness", unix))]
mod copy_on_add;
#[cfg(all(feature = "harness", unix))]
mod decide;
#[cfg(all(feature = "harness", unix))]
mod delegate;
#[cfg(feature = "harness")]
mod devices;
mod doctor;
#[cfg(feature = "harness")]
mod enrol;
pub mod exit;
#[cfg(feature = "harness")]
mod first_run;
pub mod flags;
#[cfg(all(feature = "harness", unix))]
mod god;
mod health;
pub mod help;
#[cfg(all(feature = "harness", unix))]
mod host;
pub(crate) mod input;
#[cfg(all(feature = "harness", unix))]
mod join_mode;
pub(crate) mod journey;
#[cfg(all(feature = "harness", unix))]
mod launcher;
mod ledger;
#[cfg(all(feature = "harness", unix))]
mod logins;
mod machine;
#[cfg(all(feature = "harness", unix))]
mod machines_view;
#[cfg(feature = "harness")]
mod mcp;
#[cfg(feature = "harness")]
pub(crate) mod origin;
#[cfg(feature = "harness")]
mod own_worktree;
#[cfg(feature = "harness")]
mod pairing;
#[cfg(all(feature = "harness", unix))]
mod people;
#[cfg(feature = "harness")]
mod plugin_state;
#[cfg(feature = "harness")]
mod plugins;
#[cfg(all(feature = "harness", unix))]
mod power;
#[cfg(all(feature = "harness", unix))]
mod ready;
#[cfg(all(feature = "harness", unix))]
mod rename;
#[cfg(all(feature = "harness", unix))]
mod server;
#[cfg(all(feature = "harness", unix))]
mod server_on;
#[cfg(feature = "harness")]
mod setup;
#[cfg(feature = "harness")]
mod telegram;
#[cfg(all(feature = "harness", unix))]
mod wake;
#[cfg(all(feature = "harness", unix))]
mod watch;
#[cfg(all(feature = "harness", unix))]
mod way_a;
/// A QR for a terminal, as setup and pairing draw it.
#[cfg(feature = "harness")]
pub use telegram::qr;
#[cfg(all(feature = "harness", unix))]
pub(crate) mod backlog;
#[cfg(all(feature = "harness", unix))]
mod cluster;
#[cfg(all(feature = "harness", unix))]
pub(crate) mod direct;
#[cfg(all(feature = "harness", unix))]
mod pi;
#[cfg(all(feature = "harness", unix))]
mod placed;
#[cfg(all(feature = "harness", unix))]
mod project;
#[cfg(all(feature = "harness", unix))]
mod projects;
#[cfg(feature = "harness")]
mod prompt;
#[cfg(feature = "harness")]
mod providers;
#[cfg(all(feature = "harness", unix))]
mod relay;
#[cfg(all(feature = "harness", unix))]
mod rules;
#[cfg(feature = "sessions")]
mod sessions;
/// The terminal's screen for a Direction decision (`direct::screen`).
#[cfg(all(feature = "harness", unix))]
pub use direct::terminal_screen as direction_screen;
#[cfg(all(feature = "harness", unix))]
mod project_share;
#[cfg(feature = "harness")]
mod recovery;
#[cfg(feature = "harness")]
mod reseal;
#[cfg(feature = "harness")]
mod spend;
#[cfg(feature = "harness")]
mod status;
mod suggest;
#[cfg(feature = "harness")]
mod sync;
#[cfg(all(feature = "harness", unix))]
mod synced;
#[cfg(all(feature = "harness", unix))]
mod t3;
#[cfg(feature = "harness")]
mod trust;
mod upgrade;
mod workspace;
#[cfg(feature = "harness")]
mod worktrees;

use crate::output::{self, Format, jq};
use flags::Flags;
use gruntas_api::{Error, fail};
use output::problem::Problem;
use std::io::Write;

/// Stamped at build time from GRUNTAS_VERSION. An unstamped build is a source
/// build, and calling it `dev` keeps `upgrade` honest about it.
pub const VERSION: &str = match option_env!("GRUNTAS_VERSION") {
    Some(v) => v,
    None => "dev",
};

/// The version this binary runs as: `VERSION`, or in a debug build the one
/// a fixture release stamped into it (auto-upgrade's R-AUP-21).
pub fn running_version() -> String {
    gruntas_api::autoupgrade::seams::own_version(VERSION)
}

/// Everything one invocation reads and writes.
pub struct Io<'a> {
    pub stdout: &'a mut dyn Write,
    pub stderr: &'a mut dyn Write,
    pub env: &'a dyn Fn(&str) -> String,
    /// Whether stdout is a terminal: colour, and the human format by default.
    pub tty: bool,
    /// Whether stderr is: a string --jq prints raw there could repaint it.
    pub err_tty: bool,
    /// Whether stdin is: with stdout, whether `gruntas -p` may ask a question.
    pub stdin_tty: bool,
}

/// One command's context once the command line has been read.
pub(crate) struct Ctx<'a, 'b> {
    pub io: &'a mut Io<'b>,
    pub f: Flags,
    pub format: Format,
    pub colour: bool,
    pub filter: Option<jq::Filter>,
}

impl Ctx<'_, '_> {
    pub fn env(&self, key: &str) -> String {
        (self.io.env)(key)
    }

    /// A warning on stderr, painted when stderr is a terminal that wants it.
    pub fn warn(&mut self, said: &str) {
        let colour = output::colour_for(self.io.err_tty, self.io.env);
        let _ = writeln!(self.io.stderr, "{}", output::warning(colour, said));
    }

    /// Where a rendered result reaches the caller, and the one place --jq gets
    /// to touch it, so a filter applies to every result or none.
    pub fn emit(&mut self, rendered: &str) -> Result<(), Error> {
        let Some(filter) = &self.filter else {
            let _ = writeln!(self.io.stdout, "{rendered}");
            return Ok(());
        };
        let (out, _) = filter
            .write(rendered, self.io.tty)
            .map_err(|e| after_the_command_ran(&e))?;
        let _ = write!(self.io.stdout, "{out}");
        Ok(())
    }
}

/// A filter that failed after the command had already done what it does:
/// worth a sentence, since a wrapper that retries on a non-zero exit would
/// repeat an upload.
fn after_the_command_ran(err: &Error) -> Error {
    fail(
        &err.code(),
        format!(
            "{}. The command itself succeeded and only reading its result failed, so running it again repeats whatever it did",
            err.fix()
        ),
    )
}

/// gruntas-mcp's god agent tools: a question for the machine holding a session.
#[cfg(all(feature = "harness", unix))]
pub use agents::ask_holder;
/// gruntas-mcp's gruntas_status, gruntas_changes and gruntas_ping (GA03).
#[cfg(all(feature = "harness", unix))]
pub(crate) use agents::{
    Asked, Machine, ask_every, ask_some, boards, changes_every, labelled, last_known_words,
    ping_data, projects_of, said, span, state_word, tree,
};
#[cfg(all(feature = "harness", unix))]
pub use delegate::invite_for_agent;
/// Runs one invocation and returns the process exit code.
/// gruntas-mcp's delegation tools (`mcp.rs`): the `Placer` its tasks are
/// placed by, and `gruntas machines --json`.
#[cfg(all(feature = "harness", unix))]
pub use delegate::{clusters, machines, placer};
/// gruntas-mcp's steering tools: this machine's name, for a steer's origin.
#[cfg(all(feature = "harness", unix))]
pub use god::{this_device, this_machine};
#[cfg(all(feature = "harness", unix))]
pub(crate) use project::{default_header, default_in, default_json, named, say_notices};
#[cfg(all(feature = "harness", unix))]
pub(crate) use projects::tool as projects_tool;
/// gruntas-mcp's gruntas_rename and gruntas_alias (the machine names spec, R-NAME-7).
#[cfg(all(feature = "harness", unix))]
pub(crate) use rename::tool as rename_tool;
#[cfg(all(feature = "harness", unix))]
pub(crate) use synced::store_lists;
/// gruntas-mcp's gruntas_wake (FL23).
#[cfg(all(feature = "harness", unix))]
pub(crate) use wake::tool as wake_tool;

pub fn run(args: &[String], io: &mut Io) -> i32 {
    // `gruntas run <harness> …`: the words after the harness are the
    // harness's, so they never reach gruntas's flag parser.
    #[cfg(all(feature = "harness", unix))]
    if let Some(words) = launcher::words(args) {
        return launcher::run(io, words);
    }
    let (f, positionals, parsed) = flags::parse(args);
    let typed = positionals;
    let positionals = command_words(&f, &typed);
    let jq_given = f.given.contains("jq");

    // Resolved before anything is reported, the parse error included; --jq
    // settles the format the way --json does.
    let format = match output::resolve_format(&f.format, f.json || jq_given, io.tty) {
        Ok(format) => format,
        Err(e) => return report(io, &e, Format::Json, f.quiet, false, None),
    };
    // Each stream is painted only when it is a terminal that wants paint, so a
    // failure on a terminal is red even while stdout is piped.
    let colour = output::colour_for(io.tty, io.env);
    let err_colour = output::colour_for(io.err_tty, io.env);
    // A resumed session runs in the directory it ran in.
    #[cfg(feature = "harness")]
    let parsed = parsed.and_then(|()| match f.own_worktree && !f.resume.is_empty() {
        true => Err("--worktree starts a new session in a worktree of its own, and --resume continues one in the directory it ran in. Drop one of them".to_string()),
        false => Ok(()),
    });
    if let Err(why) = parsed {
        return report(
            io,
            &flag_error(&why, &help_for(&positionals)),
            format,
            f.quiet,
            err_colour,
            None,
        );
    }

    // Compiled before the command runs, so a typo is refused before anything
    // is uploaded, claimed or taken down.
    let mut filter = jq::compile(&f.jq, jq_given);
    if filter.is_ok() && !f.destination.is_empty() {
        let given = destination_conflict(&f, jq_given);
        if !given.is_empty() {
            filter = Err(fail(
                "bad_flag",
                format!(
                    "--destination prints the form that destination wants, so it cannot be combined with {given}. Drop one of the two"
                ),
            ));
        }
    }
    if matches!(filter, Ok(Some(_))) && !f.format.is_empty() && f.format != "json" {
        filter = Err(fail(
            "bad_flag",
            format!(
                "--jq reads the JSON, so it cannot be combined with --format {}. Drop one of the two",
                f.format
            ),
        ));
    }
    let filter = match filter {
        Ok(filter) => filter,
        Err(e) => return report(io, &e, format, f.quiet, err_colour, None),
    };
    if let Err(e) = filter_has_something_to_read(filter.is_some(), &f, &positionals) {
        return report(io, &e, format, f.quiet, err_colour, None);
    }

    if f.agents {
        return agents_brief(io, &positionals, jq_given);
    }
    if f.version {
        // The stamped version; in a debug build, the one a fixture release
        // wrote into this binary instead (auto-upgrade's R-AUP-21).
        let _ = writeln!(io.stdout, "{}", running_version());
        return exit::OK;
    }
    // A home gruntas cannot use — a GRUNTAS_HOME that is not absolute, a
    // symlink or another user's directory in its place, an older layout
    // that could not be moved in — is refused before anything runs, rather
    // than read around. One `lstat` when it is there; none is fine (a
    // container's anonymous push needs no home).
    if let Err(e) = gruntas_api::home::dir(io.env)
        && e.code() != "no_home"
    {
        return report(io, &e, format, f.quiet, err_colour, None);
    }
    // `-p` is a mode rather than a command: its arguments are the prompt.
    #[cfg(feature = "harness")]
    if prompting(&f) {
        let mut ctx = Ctx {
            io,
            f,
            format,
            colour,
            filter,
        };
        return match prompt::run(&mut ctx, &positionals) {
            Ok(()) => exit::OK,
            Err(e) => {
                let quiet = ctx.f.quiet;
                report(ctx.io, &e, format, quiet, err_colour, None)
            }
        };
    }
    // `gruntas --resume <id>` for a session another machine runs: attach it
    // through sync, terminal or not (ticket 21's cards copy this command).
    #[cfg(all(feature = "harness", unix))]
    let (io, f, filter) = if positionals.is_empty() && !f.resume.is_empty() {
        let mut ctx = Ctx {
            io,
            f,
            format,
            colour,
            filter,
        };
        if let Some(r) = synced::resume(&mut ctx) {
            return match r {
                Ok(()) => exit::OK,
                Err(e) => {
                    let quiet = ctx.f.quiet;
                    report(ctx.io, &e, format, quiet, err_colour, None)
                }
            };
        }
        (ctx.io, ctx.f, ctx.filter)
    } else {
        (io, f, filter)
    };
    // The flags that once opened an interactive client mean nothing without a command
    // or `-p`: refused with the way to the same thing, on a terminal or not.
    #[cfg(feature = "harness")]
    if positionals.is_empty() && !f.help {
        for name in [
            "model",
            "permission-mode",
            "toolset",
            "effort",
            "resume",
            "worktree",
            "max-usd",
            "max-tokens",
        ] {
            if f.given.contains(name) {
                let e = Problem::new(
                    "bad_flag",
                    format!("--{name} has nothing to act on without a command or -p"),
                )
                .why("gruntas has no interactive screen")
                .fix(
                    "Give it a prompt",
                    format!("gruntas -p \"<prompt>\" --{name} …"),
                )
                .into();
                return report(io, &e, format, f.quiet, err_colour, None);
            }
        }
    }
    // Bare `gruntas` is the overview wherever it runs; the short greeting is
    // for the build with no agent, or when the human format is asked for.
    if positionals.is_empty()
        && !f.help
        && format != Format::Json
        && (!cfg!(feature = "harness") || f.format == "human")
    {
        let _ = write!(io.stdout, "{}", help::greeting(VERSION));
        return exit::OK;
    }

    let mut ctx = Ctx {
        io,
        f,
        format,
        colour,
        filter,
    };
    restart_on_use(&mut ctx, &positionals);
    // `gruntas setup` answers with its own exit code (0 ready, 3 waiting on a
    // person, 1 failed), which no failure maps to.
    #[cfg(feature = "harness")]
    if !ctx.f.help && positionals.first().is_some_and(|p| p == "setup") {
        // Setup speaks to a person, piped too — its one human step is for
        // whoever watches an ssh stream or an agent's output (D14); `--json`
        // asks for its events.
        if ctx.f.format.is_empty() && !ctx.f.json && !jq_given {
            ctx.format = Format::Human;
        }
        return setup::run(&mut ctx, &positionals[1..]);
    }
    let result = if ctx.f.help || positionals.is_empty() || positionals[0] == "help" {
        let topic = if positionals.first().is_some_and(|p| p == "help") {
            &positionals[1..]
        } else {
            &positionals[..]
        };
        // Bare `gruntas`: the first machine's setup, with a person at the
        // terminal to answer it, then the overview with what needs doing.
        #[cfg(feature = "harness")]
        let bare = positionals.is_empty() && !ctx.f.help;
        #[cfg(feature = "harness")]
        if bare
            && interactive(&ctx)
            && ctx.io.stdin_tty
            && ctx.io.err_tty
            && let Some(code) = setup::bare(&mut ctx)
        {
            return code;
        }
        // Once setup has run, bare `gruntas` is the end screen, not the
        // catalog (R-ONB-16); `gruntas help` is the catalog.
        #[cfg(feature = "harness")]
        if bare && help_is_human(&ctx) && first_run::completed(&ctx) {
            let _ = writeln!(ctx.io.stdout, "{}", first_run::end_screen(&ctx).join("\n"));
            return exit::OK;
        }
        // Setup not run to its end (a pipe, a stop): the one next action
        // (D8), and what needs attention under it.
        #[cfg(feature = "harness")]
        if bare && help_is_human(&ctx) {
            let mut lines = first_run::before_setup(ctx.colour);
            lines.extend(
                first_run::attention(&ctx)
                    .iter()
                    .map(|a| output::warning(ctx.colour, a)),
            );
            let _ = writeln!(ctx.io.stdout, "{}", lines.join("\n"));
            return exit::OK;
        }
        show_help(&mut ctx, topic)
    } else {
        reject_misplaced_sessions_flags(&ctx.f, &positionals)
            .and_then(|()| dispatch(&mut ctx, &positionals, &typed))
    };
    match result {
        Ok(()) => {
            // The nudge comes after the command's own output, and only when it
            // worked: a failure has the floor. `upgrade` just answered it.
            if positionals.first().is_some_and(|p| p != "upgrade") {
                upgrade::maybe_notify(&mut ctx);
            }
            exit::OK
        }
        Err(e) => {
            let (quiet, err_tty) = (ctx.f.quiet, ctx.io.err_tty);
            let filter = ctx.filter.take();
            report(
                ctx.io,
                &e,
                format,
                quiet,
                err_colour,
                filter.as_ref().map(|f| (f, err_tty)),
            )
        }
    }
}

/// D3: a server that died unasked is started again by any command
/// (`server_on::on_use`); the build with no server has none to start.
fn restart_on_use(ctx: &mut Ctx, words: &[String]) {
    #[cfg(all(feature = "harness", unix))]
    server_on::on_use(ctx, words);
    #[cfg(not(all(feature = "harness", unix)))]
    let _ = (ctx, words);
}

/// The words as the router reads them: an older name for a command put back
/// as the one it now is — except under -p, where the words are the prompt,
/// which reaches the model as typed.
fn command_words(f: &Flags, typed: &[String]) -> Vec<String> {
    if prompting(f) {
        typed.to_vec()
    } else {
        catalog::canonical(typed)
    }
}

/// Whether this is `gruntas -p`, whose words are a prompt rather than a command.
fn prompting(f: &Flags) -> bool {
    #[cfg(feature = "harness")]
    return f.print && !f.help;
    #[cfg(not(feature = "harness"))]
    {
        let _ = f;
        false
    }
}

/// `p` is what was typed with any older command name put back as the one it
/// now is; `typed` is as typed, for quoting back.
fn dispatch(ctx: &mut Ctx, p: &[String], typed: &[String]) -> Result<(), Error> {
    let words: Vec<&str> = p.iter().map(String::as_str).collect();
    let rest = |n: usize| &p[n.min(p.len())..];
    match words.as_slice() {
        ["push", ..] => agent::upload(ctx, rest(1)),
        ["artifacts", "create", ..] => agent::upload(ctx, rest(2)),
        ["artifacts", "list", ..] => agent::uploads_list(ctx),
        ["artifacts", "show", ..] => agent::uploads_show(ctx, rest(2)),
        ["artifacts", "attach", ..] => agent::uploads_attach(ctx, rest(2)),
        ["artifacts", "delete", ..] => agent::uploads_delete(ctx, rest(2)),
        ["artifacts", "claim", ..] => agent::claim(ctx, rest(2)),
        ["runs", "start", ..] => agent::runs_start(ctx),
        ["runs", "list", ..] => agent::runs_list(ctx),
        ["runs", "show", ..] => agent::runs_show(ctx, rest(2)),
        ["runs", "finish", ..] => agent::runs_finish(ctx, rest(2)),
        ["claim", ..] => agent::claim(ctx, rest(1)),
        ["history", ..] => ledger::history(ctx, rest(1)),
        ["verify", ..] => ledger::verify(ctx, rest(1)),
        ["auth", "login", ..] => auth::login(ctx, rest(2)),
        ["auth", "logout", ..] => auth::logout(ctx, rest(2)),
        ["auth", "token", ..] => auth::token(ctx),
        ["auth", "verify", ..] => auth::verify(ctx),
        // Your gruntas account, short: `gruntas connect` is a model provider.
        ["login", ..] => auth::login(ctx, rest(1)),
        ["logout", ..] => auth::logout(ctx, rest(1)),
        ["whoami", ..] => auth::verify(ctx),
        ["billing", ..] => billing::billing(ctx, rest(1)),
        ["upgrade", "place", ..] => upgrade::place(ctx, rest(2)),
        ["upgrade", ..] => upgrade::upgrade(ctx),
        ["doctor", ..] => doctor::doctor(ctx),
        // Answered in `run`, before this: setup's exit code (0, 3, 1) is its own.
        #[cfg(feature = "harness")]
        ["setup", ..] => Ok(()),
        #[cfg(feature = "harness")]
        ["enrol", ..] => enrol::run(ctx),
        ["config", "show", ..] => workspace::config_show(ctx),
        ["config", "get", ..] => workspace::config_get(ctx, rest(2)),
        // Lock mode (D9): at a terminal only.
        #[cfg(all(feature = "harness", unix))]
        ["config", "set", "join", ..] => join_mode::set(ctx, rest(3)),
        ["config", "set", ..] => workspace::config_set(ctx, rest(2)),
        ["config", "unset", ..] => workspace::config_unset(ctx, rest(2)),
        #[cfg(feature = "harness")]
        ["remote"] => workspace::config_get(ctx, &["remote".to_string()]),
        #[cfg(feature = "harness")]
        ["remote", ..] => workspace::config_set_remote(ctx, rest(1).first().map(String::as_str)),
        ["workspaces"] | ["workspaces", "list", ..] => workspace::workspaces_list(ctx),
        ["workspaces", "use", ..] => workspace::workspaces_use(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["workspace", "invite", ..] => people::invite(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["workspace", "join", ..] => people::join(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["workspace"] | ["workspace", "people", ..] => people::list(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["workspace", "admin", ..] => people::admin(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["workspace", "use", ..] => project_share::use_here(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["project", "share", ..] => project_share::share(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["project", "requests"] => project_share::requests(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["project", "approve", ..] => project_share::approve(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["project", "follow", ..] => project_share::follow(ctx, true, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["project", "mute", ..] => project_share::follow(ctx, false, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["project", "publish", ..] => project_share::publish(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["project", "restrict", ..] => project_share::restrict(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["project", "open", ..] => project_share::open(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["project", "leave", ..] => project_share::leave(ctx, rest(2)),
        #[cfg(feature = "sessions")]
        ["sessions"] => sessions::list(ctx),
        #[cfg(feature = "sessions")]
        ["sessions", "show", ..] => sessions::show(ctx, rest(2)),
        #[cfg(feature = "sessions")]
        ["sessions", "budget", ..] => budget::budget(ctx, rest(2)),
        #[cfg(feature = "harness")]
        ["budget", ..] => spend::budget(ctx, rest(1)),
        #[cfg(feature = "sessions")]
        ["sessions", "import", ..] => sessions::import(ctx),
        #[cfg(feature = "sessions")]
        ["sessions", "rebuild", ..] => sessions::rebuild(ctx),
        #[cfg(feature = "sessions")]
        ["sessions", "sync", ..] => sessions::sync(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["sessions", "archive", ..] => sessions::archive(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["sessions", "restore", ..] => sessions::restore(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["sessions", "vintage", ..] => sessions::vintage(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["sessions", "pin", ..] => sessions::pin(ctx, rest(2), true),
        #[cfg(all(feature = "harness", unix))]
        ["sessions", "unpin", ..] => sessions::pin(ctx, rest(2), false),
        #[cfg(feature = "sessions")]
        ["pricing", "refresh", ..] => sessions::pricing_refresh(ctx),
        #[cfg(feature = "harness")]
        ["connect", ..] => providers::connect(ctx, rest(1)),
        #[cfg(feature = "harness")]
        ["disconnect", ..] => providers::disconnect(ctx, rest(1)),
        #[cfg(feature = "harness")]
        ["providers", "add", ..] => providers::add(ctx, rest(2)),
        #[cfg(feature = "harness")]
        ["providers"] | ["providers", "list", ..] if ctx.f.check => status::status(ctx),
        #[cfg(feature = "harness")]
        ["providers"] | ["providers", "list", ..] => providers::list(ctx),
        #[cfg(feature = "harness")]
        ["providers", "next", ..] => providers::next(ctx),
        #[cfg(feature = "harness")]
        ["providers", "remove", ..] => providers::remove(ctx, rest(2)),
        #[cfg(feature = "harness")]
        ["providers", "rename", ..] => providers::rename(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["providers", "share", ..] => logins::share(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["providers", "copy", ..] => logins::copy(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["t3"] => t3::t3(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["t3", ..] => Err(fail("unexpected_argument", format!("Nothing goes after gruntas t3, and it got {}", rest(1).join(" ")))),
        #[cfg(feature = "harness")]
        ["trust", ..] => trust::run(ctx, rest(1)),
        #[cfg(feature = "harness")]
        ["mcp", "add", ..] => mcp::add(ctx, rest(2)),
        #[cfg(feature = "harness")]
        ["mcp", "remove", ..] => mcp::remove(ctx, rest(2)),
        #[cfg(feature = "harness")]
        ["mcp"] | ["mcp", "list", ..] => mcp::list(ctx),
        // The agent tree; `agents` is the name it had for a release.
        #[cfg(all(feature = "harness", unix))]
        ["status", ..] | ["agents", ..] => {
            // A shared project's publishing notice, once (D30, D33).
            project_share::show_notices(ctx);
            agents::agents(ctx, rest(1))
        }
        #[cfg(all(feature = "harness", unix))]
        ["ping", ..] => agents::ping(ctx, rest(1)),
        #[cfg(all(feature = "harness", unix))]
        ["decide", ..] => decide::run(ctx, rest(1)),
        #[cfg(all(feature = "harness", unix))]
        ["assistant"] => assistant::show(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["assistant", "on", ..] => assistant::on(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["assistant", "off", ..] => assistant::off(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["assistant", "move", ..] => assistant::move_to(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["assistant", "resume", ..] => assistant::resume(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["brief", ..] => assistant::brief(ctx, rest(1)),
        #[cfg(all(feature = "harness", unix))]
        ["focus", ..] => assistant::focus(ctx, rest(1)),
        #[cfg(all(feature = "harness", unix))]
        ["ok", ..] => assistant::ok(ctx, rest(1)),
        #[cfg(all(feature = "harness", unix))]
        ["assistant", "ask", ..] => ask::run(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["lists", ..] => agents::lists(ctx, rest(1)),
        #[cfg(all(feature = "harness", unix))]
        ["rules"] => rules::list(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["rules", "accept", ..] => rules::accept(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["rules", "delete", ..] => rules::delete(ctx, rest(2)),
        #[cfg(feature = "harness")]
        ["mcp", "login", ..] => mcp::login(ctx, rest(2)),
        #[cfg(feature = "harness")]
        ["mcp", "logout", ..] => mcp::logout(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["server"] | ["server", "status", ..] => server::status(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["server", "accept", ..] => accept::accept(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["server", "chats", ..] => accept::chats(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["server", "install", ..] | ["host", "enable", ..] => server::install(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["server", "uninstall", ..] | ["host", "disable", ..] => server::uninstall(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["server", "start", ..] => server::start(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["server", "stop", ..] => server::stop(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["server", "run", ..] => host::serve(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["server", "logs", ..] => server::logs(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["host"] => server::host_status(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["host", "serve", ..] => host::serve(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["host", "trial", ..] => host::trial(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["host", "status", ..] => server::host_status(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["host", "attach", ..] => host::attach(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["host", "stop", ..] => server::stop(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["server", "teammates", ..] => cluster::teammate_slots(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["cluster"] | ["cluster", "list", ..] => cluster::list(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["cluster", "show", ..] => cluster::show(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["cluster", "join", ..] => cluster::join(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["cluster", "leave", ..] => cluster::leave(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["cluster", "create", ..] => cluster::named(ctx, rest(2), cluster::Named::Create),
        #[cfg(all(feature = "harness", unix))]
        ["cluster", "add-person", ..] => cluster::named(ctx, rest(2), cluster::Named::AddPerson),
        #[cfg(all(feature = "harness", unix))]
        ["cluster", "remove-person", ..] => cluster::named(ctx, rest(2), cluster::Named::RemovePerson),
        #[cfg(all(feature = "harness", unix))]
        ["project", "remote", ..] => project::remote(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["project", "alias", ..] => project::alias(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["project", "name", ..] => project::name(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["project", "activity", ..] => projects::activity(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["project", "add-repo", ..] => project::add_repo(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["project", "remove-repo", ..] => project::remove_repo(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["project", "ignore", ..] => project::ignore(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["project", "set", ..] => project::set(ctx, rest(2)),
        // The page, by any project name D10 takes: after every verb's arm.
        #[cfg(all(feature = "harness", unix))]
        ["project", ..] => projects::project(ctx, rest(1)),
        #[cfg(all(feature = "harness", unix))]
        ["projects", ..] => projects::projects(ctx, rest(1)),
        #[cfg(all(feature = "harness", unix))]
        ["instance", "share", ..] => cluster::instance_share(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["machines", "accept", ..] => accept::accept(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["machines"] | ["machines", "list", ..] | ["hosts", ..] => synced::machines(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["machines", "show", name] => synced::machine_show(ctx, name),
        #[cfg(all(feature = "harness", unix))]
        ["server", "restart"] => server::restart(ctx),
        #[cfg(all(feature = "harness", unix))]
        // No address and no terminal: an agent someone watches gets the
        // question as data (D4); a script or an unattended agent, which may
        // not add a machine (D17), the refusal it always had, from `add`.
        ["machines" | "devices", "add"] if !(ctx.io.stdin_tty && ctx.io.err_tty) && !(cfg!(debug_assertions) && ctx.env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL") == "1") && origin::of(ctx) == origin::Origin::AttendedAgent => {
            Err(output::problem::Problem::needs_answer(briefs::add_host(), "gruntas machines add").into())
        }
        #[cfg(all(feature = "harness", unix))]
        ["machines", "add", ..] => pairing::add(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["machines", "rename", ..] => rename::rename(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["machines", "alias", ..] => rename::alias(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["machines", "wake", ..] => wake::wake(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["machines", "remove", ..] => devices::remove(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["machines", "always-on", ..] => match rest(2).first().map(String::as_str) {
            Some("on") => server::install(ctx),
            Some("off") => server::uninstall(ctx),
            _ => Err(Problem::new("missing_argument", "Say on or off")
                .why("gruntas server install keeps this machine serving while you're away, and gruntas server uninstall stops that")
                .into()),
        },
        #[cfg(all(feature = "harness", unix))]
        ["machines", "recovery"] => recovery::status(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["machines", "recovery", "new", ..] => recovery::new_kit(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["machines", "recovery", "check", ..] => recovery::check(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["machines", "recovery", "discard-old", ..] => recovery::discard_old(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["pi"] => show_help(ctx, p),
        #[cfg(all(feature = "harness", unix))]
        ["pi", "extension", ..] => pi::extension(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["relay"] => show_help(ctx, p),
        #[cfg(all(feature = "harness", unix))]
        ["relay", "serve", ..] => relay::serve(ctx),
        #[cfg(feature = "harness")]
        ["sync"] => show_help(ctx, p),
        #[cfg(feature = "harness")]
        ["sync", "init", ..] => recovery::init(ctx),
        #[cfg(feature = "harness")]
        ["sync", "recover", ..] => recovery::recover(ctx),
        #[cfg(feature = "harness")]
        ["sync", "status", ..] => recovery::status(ctx),
        #[cfg(feature = "harness")]
        ["sync", "recovery"] => show_help(ctx, p),
        #[cfg(feature = "harness")]
        ["sync", "recovery", "new", ..] => recovery::new_kit(ctx),
        #[cfg(feature = "harness")]
        ["sync", "recovery", "check", ..] => recovery::check(ctx),
        #[cfg(feature = "harness")]
        ["sync", "recovery", "discard-old", ..] => recovery::discard_old(ctx),
        #[cfg(feature = "harness")]
        ["sync", "join", ..] => pairing::join(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["sync", "sessions", ..] => synced::sessions(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["sync", "host", ..] => synced::host_session(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["sync", "attach", ..] => synced::attach(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["sync", "take", ..] => synced::take(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["sync", "new", ..] => synced::new_session(ctx, rest(2), "sync new"),
        // Named by words or an id (Direction D7, D11).
        #[cfg(all(feature = "harness", unix))]
        ["sessions", "attach", ..] => {
            let session = direct::resolve(ctx, rest(2), "attach")?;
            synced::attach(ctx, &session)
        }
        #[cfg(all(feature = "harness", unix))]
        ["sessions", "take", ..] => {
            let session = direct::resolve(ctx, rest(2), "take")?;
            synced::take(ctx, &session)
        }
        // `--on` names the machine as before; without it the sentence goes
        // to Direction's action (R-DIR-12).
        #[cfg(all(feature = "harness", unix))]
        ["sessions", "new", ..] if !ctx.f.host.trim().is_empty() => synced::new_session(ctx, rest(2), "sessions new"),
        #[cfg(all(feature = "harness", unix))]
        ["sessions", "new", ..] => direct::run(ctx, direct::Verb::New, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["sessions", "stop", ..] => direct::run(ctx, direct::Verb::Stop, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["sessions", "message", ..] => direct::run(ctx, direct::Verb::Message, rest(2)),
        // `gruntas run <harness> …` was routed before the flags were read;
        // here it is a flag before the harness, or no harness.
        #[cfg(all(feature = "harness", unix))]
        ["run", ..] => Err(Problem::new("missing_argument", "Name the harness right after run")
            .why("The harness (claude or codex) comes before any flag")
            .fix("Like this", "gruntas run claude --account work")
            .into()),
        #[cfg(all(feature = "harness", unix))]
        ["backlog"] | ["backlog", "list", ..] => backlog::list(ctx),
        #[cfg(all(feature = "harness", unix))]
        ["backlog", "show", ..] => backlog::show(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["backlog", "cancel", ..] => backlog::cancel(ctx, rest(2)),
        #[cfg(all(feature = "harness", unix))]
        ["backlog", "run", ..] => backlog::run(ctx, rest(2)),
        #[cfg(feature = "harness")]
        ["worktrees"] | ["worktrees", "list", ..] => worktrees::list(ctx),
        #[cfg(feature = "harness")]
        ["worktrees", "add", ..] => worktrees::add(ctx, rest(2)),
        #[cfg(feature = "harness")]
        ["worktrees", "remove", ..] => worktrees::remove(ctx, rest(2)),
        #[cfg(feature = "harness")]
        ["worktrees", "apply", ..] => worktrees::apply(ctx, rest(2)),
        #[cfg(feature = "harness")]
        ["worktrees", "prune", ..] => worktrees::prune(ctx),
        #[cfg(feature = "harness")]
        ["devices"] | ["devices", "list", ..] => devices::list(ctx),
        #[cfg(feature = "harness")]
        ["devices", "add", _, ..] => Err(Problem::new("bad_argument", "This takes no arguments")
            .why("With nothing after it, it shows a code")
            .fix("To add a machine over ssh", "gruntas machines add <host>")
            .into()),
        #[cfg(feature = "harness")]
        ["devices", "add", ..] => pairing::add(ctx, rest(2)),
        #[cfg(feature = "harness")]
        ["devices", "remove", ..] => devices::remove(ctx, rest(2)),
        #[cfg(feature = "harness")]
        ["telegram", ..] => telegram::telegram(ctx, rest(1)),
        #[cfg(debug_assertions)]
        ["__input", kind] => input::try_one(ctx, kind, None),
        #[cfg(debug_assertions)]
        ["__input", kind, given] => input::try_one(ctx, kind, Some(given.to_string())),
        _ if missing(p) => Err(not_in_build(p)),
        _ => Err(unknown_command(p, typed)),
    }
}

/// `gruntas <command> --agents` (D6): the command's brief from the
/// catalog, as JSON whatever the terminal, and nothing run. Bare, the
/// commands there are to ask about.
fn agents_brief(io: &mut Io, p: &[String], jq: bool) -> i32 {
    if jq {
        return report(
            io,
            &fail(
                "bad_flag",
                "--agents prints the whole brief, which --jq does not filter: drop one of them",
            ),
            Format::Json,
            false,
            false,
            None,
        );
    }
    let c = catalog::catalog(VERSION);
    let path = catalog::canonical(p);
    let brief = if path.is_empty() {
        briefs::overview(&c)
    } else {
        // As deep as the words name subcommands: `machines recovery new`.
        // A word that is no subcommand is an argument: `push a.png`.
        let Some(mut cmd) = c.commands.iter().find(|cmd| cmd.name == path[0]).cloned() else {
            return report(
                io,
                &unknown_command(&path, p),
                Format::Json,
                false,
                false,
                None,
            );
        };
        let mut named = vec![cmd.name.clone()];
        for word in &path[1..] {
            match cmd.subcommands.iter().find(|s| &s.name == word).cloned() {
                Some(sub) => {
                    named.push(sub.name.clone());
                    cmd = sub;
                }
                None if !cmd.subcommands.is_empty() && cmd.args.is_empty() => {
                    // Said of the group reached and the word it lacks.
                    let subs: Vec<&str> = cmd
                        .subcommands
                        .iter()
                        .filter(|s| !s.hidden)
                        .map(|s| s.name.as_str())
                        .collect();
                    let near = suggest::closest(word, subs.iter().copied());
                    let group = named.join(" ");
                    let e = output::errors::unknown_subcommand(
                        &group,
                        Some(&machine::printable(word)),
                        &group,
                        &either(&subs),
                        near,
                    );
                    return report(io, &e, Format::Json, false, false, None);
                }
                None => break,
            }
        }
        briefs::brief(
            &named.join(" "),
            &cmd,
            &c.global_flags[..catalog::CORE_FLAGS],
        )
    };
    let _ = writeln!(io.stdout, "{}", output::encode(&brief));
    exit::OK
}

/// A flag the parser refused, as a Problem where it is one of the two
/// common ones (an unknown flag, a flag with no value), else as said.
fn flag_error(why: &str, help: &str) -> Error {
    if let Some(rest) = why.strip_prefix("unknown flag ") {
        let (flag, near) = rest
            .split_once("; did you mean ")
            .map_or((rest, None), |(f, n)| (f, Some(n.trim_end_matches('?'))));
        return output::errors::unknown_flag(flag, near, help);
    }
    match why.strip_suffix(" needs a value") {
        Some(flag) => output::errors::flag_needs_value(flag, help),
        None => Problem::new("bad_flag", output::fix::capitalised(why))
            .fix("See its flags", help)
            .into(),
    }
}

/// A command gruntas does not have (R-CLI-12): `✗ No command called <word>`
/// and one suggestion. Old words are mapped first (pairing and devices to
/// `machines add`, krowk to gruntas); then the nearest name by spelling.
fn unknown_command(p: &[String], typed: &[String]) -> Error {
    let c = catalog::catalog(VERSION);
    // Said as typed: `uploads bogus`, not what `uploads` now is.
    let word = |i: usize| machine::printable(typed.get(i).or(p.get(i)).map_or("", String::as_str));
    if let Some(fix) = old_word(&c, p) {
        return output::errors::unknown_command(&word(0), Some(fix));
    }
    let Some(group) = c
        .commands
        .iter()
        .find(|cmd| cmd.name == p[0] && !cmd.subcommands.is_empty())
    else {
        let near = suggest::closest(
            &p[0],
            c.commands
                .iter()
                .map(|cmd| cmd.name.as_str())
                .chain(aliases()),
        )
        .map(canonical_name);
        // A subcommand the guessed group has rides along: `artifacts list`.
        let near = near.map(|n| match (c.find(std::slice::from_ref(&n)), p.get(1)) {
            (Some(g), Some(sub)) if g.subcommands.iter().any(|s| &s.name == sub) => {
                format!("{n} {sub}")
            }
            _ => n,
        });
        return output::errors::unknown_command(
            &word(0),
            near.map(|n| ("Did you mean".to_string(), format!("gruntas {n}"))),
        );
    };
    // A group alone, or with a subcommand it lacks: name the ones it has.
    let subs: Vec<&str> = group
        .subcommands
        .iter()
        .filter(|s| !s.hidden)
        .map(|s| s.name.as_str())
        .collect();
    let near = p
        .get(1)
        .and_then(|w| suggest::closest(w, subs.iter().copied()));
    let named = p.get(1).map(|_| word(1));
    output::errors::unknown_subcommand(
        &word(0),
        named.as_deref(),
        &group.name,
        &either(&subs),
        near,
    )
}

/// The words gruntas, or krowk before it, once used for what is now
/// another command: `(label, command)` for the hint.
/// Only a word that is no command of this build: `devices` still runs.
fn old_word(c: &catalog::Catalog, p: &[String]) -> Option<(String, String)> {
    let has = |name: &str| c.commands.iter().any(|cmd| cmd.name == name);
    if has(&p[0]) {
        return None;
    }
    match p[0].as_str() {
        "pairing" | "pair" | "device" | "devices" | "enrol" | "enroll" | "join"
            if has("machines") =>
        {
            Some(("To add a machine".into(), "gruntas machines add".into()))
        }
        // The command word alone: what followed it is the person's to retype.
        "krowk" => match p.get(1).map(|w| canonical_name(w)).filter(|w| has(w)) {
            Some(next) => Some(("It is gruntas now".into(), format!("gruntas {next}"))),
            None => Some(("It is gruntas now".into(), "gruntas help".into())),
        },
        _ => None,
    }
}

/// "a, b or c".
fn either(words: &[&str]) -> String {
    match words {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

/// The older names commands still answer to, offered as guesses too.
fn aliases<'a>() -> impl Iterator<Item = &'a str> {
    catalog::ALIASES.iter().map(|(old, _)| *old)
}

/// A guess named the way help names it now.
fn canonical_name(name: &str) -> String {
    catalog::ALIASES
        .iter()
        .find(|(old, _)| *old == name)
        .map_or(name, |(_, now)| *now)
        .to_string()
}

/// Where the flags of what was typed are explained: the command's own help,
/// or the overview when no command was named.
fn help_for(p: &[String]) -> String {
    let c = catalog::catalog(VERSION);
    match c.find(p).or_else(|| c.find(clip(p, 1))) {
        Some(cmd) => format!("gruntas help {}", cmd.name),
        None => "gruntas --help".into(),
    }
}

/// Whether the words name a command the catalog has and this build does
/// not: `sessions` and `pricing`, in the agent build. Bare or with a
/// subcommand, typed to run or to `help`.
fn missing(p: &[String]) -> bool {
    !cfg!(feature = "sessions") && p.first().is_some_and(|w| w == "sessions" || w == "pricing")
}

/// A command the catalog names that this build does not have: the agent
/// build, without `sessions`.
fn not_in_build(p: &[String]) -> Error {
    Problem::new("not_in_build", format!("{} is not in this build", clip(p, 2).join(" ")))
        .why("This is the agent build, without sessions. A release has it, and so does a build with --features sessions")
        .into()
}

fn clip(s: &[String], n: usize) -> &[String] {
    &s[..n.min(s.len())]
}

/// Help is read, by a person or an agent, so it is the page unless JSON was
/// asked for by name: piped, the whole catalog would bury the overview.
fn help_is_human(ctx: &Ctx) -> bool {
    let asked_for_json = ctx.f.json || ctx.filter.is_some() || ctx.f.format == "json";
    ctx.format != Format::Json || !asked_for_json
}

fn show_help(ctx: &mut Ctx, topic: &[String]) -> Result<(), Error> {
    let c = catalog::catalog(VERSION);
    // `gruntas help uploads` is the help of what `uploads` now is.
    let (typed, topic) = (topic, &catalog::canonical(topic));
    let human = help_is_human(ctx);
    if topic.is_empty() {
        if !human {
            return ctx.emit(&output::encode(&c));
        }
        let text = help::help(&c, ctx.f.all, ctx.colour);
        let _ = writeln!(ctx.io.stdout, "{text}");
        return Ok(());
    }
    if missing(topic) {
        return Err(not_in_build(topic));
    }
    if let Some(cmd) = c.find(topic) {
        if !human {
            return ctx.emit(&output::encode(&cmd));
        }
        let page = if ctx.f.all {
            help::command_long(&cmd, &c.global_flags[..catalog::CORE_FLAGS], ctx.colour)
        } else {
            help::command_help(&cmd, ctx.colour)
        };
        let _ = writeln!(ctx.io.stdout, "{page}");
        return Ok(());
    }
    let (credentials, config) = (
        gruntas_api::creds::credentials_text(),
        crate::config::global_text(),
    );
    let files = help::Files {
        credentials: &credentials,
        config: &config,
    };
    let page = match topic[0].as_str() {
        "topics" if topic.len() == 1 => Some(help::topics(ctx.colour)),
        name if topic.len() == 1 => help::topic(name, &c, &files, ctx.colour),
        _ => None,
    };
    let Some(page) = page else {
        let names = c
            .commands
            .iter()
            .map(|cmd| cmd.name.as_str())
            .chain(help::TOPICS.iter().map(|(n, _)| *n));
        let near = suggest::closest(&topic[0], names.chain(aliases())).map(canonical_name);
        let p = output::problem::Problem::new(
            "unknown_command",
            format!(
                "No command or help topic called {}",
                machine::printable(&clip(typed, 2).join(" "))
            ),
        );
        if let Some((label, cmd)) = old_word(&c, topic) {
            return Err(p.fix(label, cmd).into());
        }
        return Err(match near {
            Some(near) => p.fix("Did you mean", format!("gruntas help {near}")),
            None => p.fix("See the commands", "gruntas help"),
        }
        .into());
    };
    // A topic is prose, so its JSON is the prose as one string.
    if !human {
        return ctx.emit(&output::encode(&page));
    }
    let _ = writeln!(ctx.io.stdout, "{page}");
    Ok(())
}

/// --destination picks a paste form, so it cannot ride with a flag that picks
/// another one.
fn destination_conflict(f: &Flags, jq_given: bool) -> String {
    if !f.format.is_empty() {
        format!("--format {}", f.format)
    } else if jq_given {
        "--jq".into()
    } else if f.json {
        "--json".into()
    } else {
        String::new()
    }
}

/// --jq is refused where a command answers with something other than JSON —
/// `auth token`'s bare secret above all — read off the catalog.
fn filter_has_something_to_read(filtering: bool, f: &Flags, p: &[String]) -> Result<(), Error> {
    if !filtering {
        return Ok(());
    }
    let name = if f.version {
        "--version".to_string()
    } else if f.help || p.first().is_some_and(|w| w == "help") {
        return Ok(());
    } else {
        match catalog::catalog(VERSION).find(p) {
            Some(cmd) if cmd.no_json => clip(p, 2).join(" "),
            _ => return Ok(()),
        }
    };
    Err(fail(
        "jq_unsupported",
        format!(
            "There is no JSON from {name} for --jq to read. Drop the flag, or ask a command that answers with a record"
        ),
    ))
}

/// Who takes `--all`: `help` (handled before this check), `sessions` in
/// the builds that have it, and in the agent's build the views a repository
/// defaults to its project (projects D18).
#[cfg(all(feature = "harness", unix))]
const ALL_OWNERS: &str = "gruntas sessions, gruntas sessions stop, gruntas status, gruntas lists, gruntas project, gruntas project activity and gruntas help";
#[cfg(all(feature = "sessions", not(all(feature = "harness", unix))))]
const ALL_OWNERS: &str = "gruntas sessions and gruntas help";
#[cfg(not(any(feature = "sessions", all(feature = "harness", unix))))]
const ALL_OWNERS: &str = "gruntas help";

/// Who takes `--harness`: `sessions`, which filters by it, and in the
/// agent's build `assistant on` and `move`, which refuse one that can't run
/// the assistant.
#[cfg(all(feature = "harness", unix))]
const HARNESS_OWNERS: &str = "gruntas sessions, gruntas assistant on and gruntas assistant move";
#[cfg(not(all(feature = "harness", unix)))]
const HARNESS_OWNERS: &str = "gruntas sessions";

/// Who takes `--worktree`: `sessions`, whose `--worktree <path>` filters
/// the listing, and in the agent's build a new session, which starts in a
/// worktree of its own.
#[cfg(feature = "harness")]
const WORKTREE_OWNERS: &str = "gruntas sessions (--worktree <path>) and gruntas -p";
#[cfg(not(feature = "harness"))]
const WORKTREE_OWNERS: &str = "gruntas sessions";

/// Who takes `--dry-run`.
#[cfg(feature = "harness")]
const DRY_RUN_OWNERS: &str = "gruntas sessions import and gruntas setup";
#[cfg(not(feature = "harness"))]
const DRY_RUN_OWNERS: &str = "gruntas sessions import";

/// Each sessions flag is refused anywhere it does not belong: a flag that
/// means nothing where it was typed was misunderstood by whoever typed it.
fn reject_misplaced_sessions_flags(f: &Flags, p: &[String]) -> Result<(), Error> {
    let words: Vec<&str> = p.iter().map(String::as_str).collect();
    let (list, show, import, rebuild, sync) = (
        words == ["sessions"],
        words.starts_with(&["sessions", "show"]),
        words.starts_with(&["sessions", "import"]),
        words.starts_with(&["sessions", "rebuild"]),
        words.starts_with(&["sessions", "sync"]),
    );
    // The views a repository defaults to its project (projects D18):
    // `project` alone or with a project (which then refuses --all beside
    // it, saying so), not one of its verbs but `activity`.
    let project_view = match words.as_slice() {
        ["status" | "agents" | "lists", ..] | ["project"] | ["project", "activity", ..] => true,
        ["project", w, ..] => catalog::catalog("")
            .find(&["project".to_string(), w.to_string()])
            .is_none(),
        _ => false,
    };
    let owners = [
        (
            "dry-run",
            DRY_RUN_OWNERS,
            import || (cfg!(feature = "harness") && words.first() == Some(&"setup")),
        ),
        ("file", "gruntas verify", words.first() == Some(&"verify")),
        (
            "from",
            "gruntas sessions import, gruntas sessions restore, gruntas worktrees add, gruntas providers next and gruntas providers copy",
            import
                || words.starts_with(&["sessions", "restore"])
                || words.starts_with(&["worktrees", "add"])
                || words.starts_with(&["providers", "next"])
                || words.starts_with(&["providers", "copy"]),
        ),
        (
            "harness",
            HARNESS_OWNERS,
            list || (cfg!(all(feature = "harness", unix))
                && (words.starts_with(&["assistant", "on"])
                    || words.starts_with(&["assistant", "move"]))),
        ),
        ("worktree", WORKTREE_OWNERS, list),
        (
            "all",
            ALL_OWNERS,
            list || (cfg!(all(feature = "harness", unix))
                && (project_view || words.starts_with(&["sessions", "stop"]))),
        ),
        (
            "since",
            "gruntas project activity",
            cfg!(all(feature = "harness", unix)) && words.starts_with(&["project", "activity"]),
        ),
        ("thinking", "gruntas sessions show", show),
        (
            "older-than",
            "gruntas sessions archive",
            words.starts_with(&["sessions", "archive"]),
        ),
        (
            "weekly",
            "gruntas sessions archive",
            words.starts_with(&["sessions", "archive"]),
        ),
        (
            "yes",
            "gruntas sessions rebuild, gruntas sessions new and gruntas sessions stop",
            rebuild
                || (cfg!(all(feature = "harness", unix))
                    && (words.starts_with(&["sessions", "new"])
                        || words.starts_with(&["sessions", "stop"]))),
        ),
        ("no-network", "gruntas sessions sync", sync),
    ];
    #[cfg(feature = "harness")]
    {
        // `sync new` takes its own flags and those every command takes, no
        // other: no `--permission-mode` above all, since the host runs the
        // session in its own default mode (R-HOST-4).
        let new = cfg!(unix)
            && (words.starts_with(&["sync", "new"]) || words.starts_with(&["sessions", "new"]));
        if new {
            let own = catalog::catalog("")
                .find(&[words[0].into(), "new".into()])
                .map(|c| c.flags)
                .unwrap_or_default();
            let takes = |name: &str| {
                own.iter()
                    .chain(&catalog::global_flags()[..catalog::CORE_FLAGS])
                    .any(|f| f.name == name)
            };
            if let Some(name) = f.given.iter().find(|n| !takes(n)) {
                return Err(fail(
                    "bad_flag",
                    format!(
                        "unknown flag --{name} for gruntas {} new, which takes {}, --cwd and --model. The host runs the session in its own default permission mode",
                        words[0],
                        if words[0] == "sync" { "--host" } else { "--on" }
                    ),
                ));
            }
        }
        let assistant_on = words.starts_with(&["assistant", "on"]);
        let assistant_move = words.starts_with(&["assistant", "move"]);
        if f.given.contains("brief") && !assistant_on && words.first() != Some(&"decide") {
            return Err(fail(
                "bad_flag",
                "--brief is only a flag of gruntas assistant on and gruntas decide",
            ));
        }
        if f.given.contains("wrap") && !assistant_on {
            return Err(fail(
                "bad_flag",
                "--wrap is only a flag of gruntas assistant on",
            ));
        }
        if f.given.contains("include") && !assistant_on && !assistant_move {
            return Err(fail(
                "bad_flag",
                "--include is only a flag of gruntas assistant on and gruntas assistant move",
            ));
        }
        for name in ["host", "on", "cwd"] {
            if name == "host" && assistant_on {
                continue;
            }
            // `gruntas -p --on <place>` (the clusters spec, R-CLU-16).
            if name == "on" && f.print {
                continue;
            }
            if f.given.contains(name) && !new {
                return Err(fail(
                    "bad_flag",
                    format!(
                        "--{name} is only a flag of gruntas sessions new{}",
                        if name == "host" {
                            " (--on picks the machine it runs on)"
                        } else {
                            ""
                        }
                    ),
                ));
            }
        }
        for name in ["strict", "detach"] {
            if f.given.contains(name) && !(f.print && f.given.contains("on")) {
                return Err(fail(
                    "bad_flag",
                    format!("--{name} is only a flag of gruntas -p --on"),
                ));
            }
        }
        for name in [
            "output-format",
            "model",
            "resume",
            "permission-mode",
            "toolset",
            "effort",
            "rollover",
            "image",
            "trust",
            "daemon",
            "sandbox",
        ] {
            if name == "model" && new {
                continue;
            }
            if f.given.contains(name) && !f.print {
                return Err(fail(
                    "bad_flag",
                    format!("--{name} is only a flag of gruntas -p"),
                ));
            }
        }
        // A budget holds a -p session or is the one `sessions budget` checks; anywhere else it would
        // hold nothing.
        let budget = words.starts_with(&["sessions", "budget"]);
        for name in ["max-usd", "max-tokens"] {
            if f.given.contains(name) && !f.print && !budget {
                return Err(fail(
                    "bad_flag",
                    format!("--{name} is only a flag of gruntas -p and gruntas sessions budget"),
                ));
            }
        }
        let add = words.starts_with(&["providers", "add"]);
        let connect = words.first() == Some(&"connect");
        // `--name` also names this machine where sync sets it up or
        // registers it: what the workspace's device list calls it.
        let names_device = matches!(words.as_slice(), ["sync", "init" | "recover" | "join", ..]);
        if f.given.contains("name") && !add && !connect && !names_device {
            return Err(fail("bad_flag", "--name is only a flag of gruntas connect"));
        }
        for name in ["api-key-env", "base-url", "binary", "config-dir"] {
            if f.given.contains(name) && !add && !connect {
                return Err(fail(
                    "bad_flag",
                    format!("--{name} is only a flag of gruntas connect"),
                ));
            }
        }
        let kit = words.starts_with(&["sync", "init"])
            || words.starts_with(&["sync", "recovery", "new"])
            || words.starts_with(&["machines", "recovery", "new"]);
        if f.given.contains("save") && !kit {
            return Err(fail(
                "bad_flag",
                "--save is only a flag of gruntas machines recovery new",
            ));
        }
        if f.given.contains("to") && !words.starts_with(&["worktrees", "apply"]) {
            return Err(fail(
                "bad_flag",
                "--to is only a flag of gruntas worktrees apply",
            ));
        }
        if f.given.contains("start-over") && !words.starts_with(&["sync", "init"]) {
            return Err(fail(
                "bad_flag",
                "--start-over is only for gruntas sync init --start-over",
            ));
        }
        let mcp_add = words.starts_with(&["mcp", "add"]);
        let stop = words.starts_with(&["server", "stop"]) || words.starts_with(&["host", "stop"]);
        // `enrol --force`: way A's retry for a removed machine's keys (R-ONB-27).
        let enrol = words.first() == Some(&"enrol");
        if f.given.contains("force")
            && !stop
            && !words.starts_with(&["worktrees", "remove"])
            && !mcp_add
            && !enrol
        {
            return Err(fail(
                "bad_flag",
                "--force is only a flag of gruntas server stop, gruntas worktrees remove, gruntas mcp add and gruntas enrol",
            ));
        }
        if f.given.contains("if-idle") && !words.starts_with(&["server", "stop"]) {
            return Err(fail(
                "bad_flag",
                "--if-idle is only a flag of gruntas server stop",
            ));
        }
        if f.given.contains("if-idle") && f.given.contains("force") {
            return Err(fail(
                "bad_flag",
                "--if-idle stops it only when nothing uses it, and --force though something does. Give one of them",
            ));
        }
        for name in ["follow", "lines"] {
            if f.given.contains(name) && !words.starts_with(&["server", "logs"]) {
                return Err(fail(
                    "bad_flag",
                    format!("--{name} is only a flag of gruntas server logs"),
                ));
            }
        }
        for name in ["env", "header"] {
            if f.given.contains(name) && !mcp_add {
                return Err(fail(
                    "bad_flag",
                    format!("--{name} is only a flag of gruntas mcp add"),
                ));
            }
        }
        for name in [
            "account",
            "unattended",
            "no-sandbox",
            "no-plugin",
            "passthrough",
        ] {
            if name == "account"
                && (assistant_on || assistant_move || words.starts_with(&["cluster", "join"]))
            {
                continue;
            }
            if f.given.contains(name) && words.first() != Some(&"run") {
                return Err(Problem::new(
                    "bad_flag",
                    format!("--{name} is only a flag of gruntas run, after the harness"),
                )
                .fix("Like this", format!("gruntas run claude --{name} …"))
                .into());
            }
        }
        if f.given.contains("slots") && !words.starts_with(&["cluster", "join"]) {
            return Err(
                Problem::new("bad_flag", "--slots is only a flag of gruntas cluster join")
                    .fix("To set the cap on its own", "gruntas server teammates")
                    .into(),
            );
        }
        if f.given.contains("shareable") && words.first() != Some(&"connect") {
            return Err(
                Problem::new("bad_flag", "--shareable is only a flag of gruntas connect")
                    .fix(
                        "To share an account already connected",
                        "gruntas instance share <name> on",
                    )
                    .into(),
            );
        }
        let trusting = words.first() == Some(&"trust") && !f.print;
        for name in ["list", "revoke"] {
            if f.given.contains(name) && !trusting {
                return Err(fail(
                    "bad_flag",
                    format!("--{name} is only a flag of gruntas trust"),
                ));
            }
        }
        let owners = [
            ("device", "gruntas connect (--method device instead)", add),
            ("method", "gruntas connect", connect),
            ("default", "gruntas connect", connect),
            ("key-stdin", "gruntas connect", connect),
            ("key-ref", "gruntas connect", connect),
            (
                "code-stdin",
                "gruntas setup",
                words.first() == Some(&"setup"),
            ),
            (
                "no-plugins",
                "gruntas setup",
                words.first() == Some(&"setup"),
            ),
            (
                "remove",
                "gruntas disconnect",
                words.first() == Some(&"disconnect"),
            ),
            (
                "sign-out-vendor",
                "gruntas disconnect",
                words.first() == Some(&"disconnect"),
            ),
            (
                "check",
                "gruntas providers list and gruntas server status",
                matches!(
                    words.as_slice(),
                    ["providers"]
                        | ["providers", "list", ..]
                        | ["server"]
                        | ["server", "status", ..]
                        | ["host"]
                        | ["host", "status", ..]
                ),
            ),
            (
                "tried",
                "gruntas providers next",
                words.starts_with(&["providers", "next"]),
            ),
            ("refresh", "gruntas brief", words.first() == Some(&"brief")),
        ];
        for (name, owner, allowed) in owners {
            if f.given.contains(name) && !allowed {
                return Err(fail(
                    "bad_flag",
                    format!("--{name} is only a flag of {owner}"),
                ));
            }
        }
    }
    for (name, owner, allowed) in owners {
        if f.given.contains(name) && !allowed {
            return Err(fail(
                "bad_flag",
                format!("--{name} is only a flag of {owner}"),
            ));
        }
    }
    let why = if show {
        "gruntas sessions show reads one session"
    } else if rebuild {
        "gruntas sessions rebuild re-imports everything"
    } else if sync {
        "gruntas sessions sync reads everything that changed"
    } else {
        return Ok(());
    };
    if f.given.contains("limit") {
        return Err(fail(
            "bad_flag",
            format!(
                "--limit is only a flag of gruntas sessions and gruntas sessions import, and {why}"
            ),
        ));
    }
    Ok(())
}

/// Renders a failure and answers with the exit code that classifies it — the
/// one place a failure becomes a number. A failure is filtered like any other
/// result, except one --jq caused, and one whose filtering fails falls back
/// to the whole envelope rather than to silence.
fn report(
    io: &mut Io,
    err: &Error,
    format: Format,
    quiet: bool,
    colour: bool,
    filter: Option<(&jq::Filter, bool)>,
) -> i32 {
    let rendered = output::error(err, format, quiet, colour);
    if let Some((filter, err_tty)) = filter.filter(|_| !jq::is_filter_failure(err)) {
        match filter.write(&rendered, err_tty) {
            // An expression written for a result answers `null` over a failure;
            // printing that instead of the envelope would leave no reason.
            Ok((out, said)) if said > 0 => {
                let _ = write!(io.stderr, "{out}");
                return exit::code_for(err);
            }
            Ok(_) => {}
            Err(filter_err) => {
                let _ = writeln!(
                    io.stderr,
                    "{}",
                    output::error(&filter_err, format, quiet, colour)
                );
            }
        }
    }
    let _ = writeln!(io.stderr, "{rendered}");
    exit::code_for(err)
}

/// Whether a person is at the terminal to be asked a question.
pub(crate) fn interactive(ctx: &Ctx) -> bool {
    ctx.io.tty
        && ctx.io.stdin_tty
        && ctx.io.err_tty
        && ctx.format == Format::Human
        && !ctx.f.quiet
        && !in_ci(ctx)
}

pub(super) fn in_ci(ctx: &Ctx) -> bool {
    gruntas_api::truthy(&ctx.env("CI")) || !ctx.env("GITHUB_ACTIONS").is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(String::from).collect()
    }

    #[test]
    fn an_older_command_name_is_routed_as_the_new_one_but_a_prompt_is_left_as_typed() {
        let (f, typed, _) = flags::parse(&words("uploads list"));
        assert_eq!(command_words(&f, &typed), words("artifacts list"));
        #[cfg(feature = "harness")]
        {
            let (f, typed, _) = flags::parse(&words("-p uploads are broken"));
            assert_eq!(command_words(&f, &typed), words("uploads are broken"));
        }
    }

    #[test]
    fn an_unknown_subcommand_is_quoted_as_typed() {
        let e = unknown_command(&words("artifacts bogus"), &words("uploads bogus"));
        assert_eq!(e.body["message"], "No command called uploads bogus");
        assert_eq!(e.body["fix_command"], "gruntas help artifacts");
    }
}
