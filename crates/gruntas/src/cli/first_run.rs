//! The first machine's setup steps that need a person at a terminal, and
//! where the account step stands on disk (D4, D5, D13): the server
//! question, a model connected with `gruntas connect`'s own flow, the
//! recovery kit, and the registration that follows a sign-in. `setup` runs
//! them in its order — found, plugins, server, model, then sign-in, then
//! pairing — so everything before sign-in works on a machine that never
//! signs in. There is no "use locally" choice any more; a home that recorded
//! one keeps it until `gruntas login`.
//!
//! What is left to do is read from what is on disk: the key, the device list,
//! and `first-run.json` — `local` for the old choice, `pending` between
//! signing in and the registration that finishes it, the two questions once
//! asked, and `completed` once setup has run to its end. Ctrl-C records
//! nothing: each step is marked only once it is answered.

use super::recovery::{self, Registered, register_first_device};
use super::{Ctx, agent};
use gruntas_api::{Client, Error, creds};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct State {
    /// Chosen: use gruntas locally, without an account.
    local: bool,
    /// Signed in, and not yet registered or handed to the add-a-machine flow.
    pending: bool,
    /// The server question was asked, and answered or left unanswered at
    /// the end of input: not asked again. (Its older name, kept on disk.)
    always_on_asked: bool,
    /// Set with `always_on_asked` by this release's server step, whatever
    /// the answer: its no is in `server.declined`, so only an
    /// `always_on_asked` without it is an older gruntas's question.
    server_asked: bool,
    /// An older gruntas offered the recovery kit here; setup no longer does
    /// (R-ONB-10), and the field is only read back.
    #[allow(dead_code)]
    kit_offered: bool,
    /// Setup ran to its end once, ready: bare `gruntas` shows the overview
    /// from then on and never re-offers sign-in.
    completed: bool,
}

fn path(ctx: &Ctx) -> Result<PathBuf, Error> {
    Ok(gruntas_api::home::dir(ctx.io.env)?.join("first-run.json"))
}

fn load(ctx: &Ctx) -> State {
    path(ctx)
        .ok()
        .and_then(|p| creds::read(&p).ok())
        .unwrap_or_default()
}

fn save(ctx: &mut Ctx, s: &State) {
    if let Err(e) = path(ctx)
        .and_then(|p| creds::write(&p, s).map_err(|e| gruntas_api::fail("first_run_unwritable", e)))
    {
        ctx.warn(&format!(
            "Could not keep where setup is, the next run asks again: {}",
            e.fix()
        ));
    }
}

/// Whether first run asked the server question here: `always_on_asked`,
/// and `server_asked` when it was this release's step. Doctor reads an older
/// gruntas's no, which it did not record, from the two.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn asked_server(ctx: &Ctx) -> (bool, bool) {
    let state = load(ctx);
    (state.always_on_asked, state.server_asked)
}

/// Where the account step stands on disk, for `gruntas setup`'s state.
pub(super) struct Account {
    pub signed_in: bool,
    pub local: bool,
    pub pending: bool,
}

pub(super) fn account(ctx: &Ctx) -> Account {
    let state = load(ctx);
    let signed_in = agent::new_client(ctx).is_ok_and(|c| c.authenticated());
    Account {
        signed_in,
        local: state.local,
        pending: signed_in && state.pending,
    }
}

/// This machine joined the person's others: nothing is owed.
pub(super) fn joined(ctx: &mut Ctx) {
    let mut state = load(ctx);
    state.pending = false;
    save(ctx, &state);
}

/// Whether the person chose to use gruntas locally, without an account.
pub(super) fn chose_local(ctx: &Ctx) -> bool {
    load(ctx).local
}

/// Whether setup has run to its end once.
pub(super) fn completed(ctx: &Ctx) -> bool {
    load(ctx).completed
}

pub(super) fn mark_completed(ctx: &mut Ctx) {
    let mut state = load(ctx);
    if !state.completed {
        state.completed = true;
        save(ctx, &state);
    }
}

/// The model step: a model, connected with `gruntas connect`'s own pickers
/// when none is ready here, vendors asked too. Whether the setup goes on;
/// Esc or Ctrl-C at one of its inputs is the error (CLI language D3).
pub(super) fn model_step(ctx: &mut Ctx) -> Result<bool, Error> {
    let ready =
        super::status::reports(ctx).is_ok_and(|(_, _, r)| r.iter().any(|r| r.readiness.is_ready()));
    if ready {
        return Ok(true);
    }
    let _ = writeln!(ctx.io.stderr, "\nConnect a model");
    match super::providers::connect(ctx, &[]) {
        Ok(()) => Ok(true),
        // Said in D3's words, whatever the picker said.
        Err(e) if cancelled(&e) => Err(if e.code() == "input_interrupted" {
            crate::output::problem::Problem::new("input_interrupted", "Cancelled, nothing changed")
                .into()
        } else {
            crate::output::errors::cancelled()
        }),
        Err(e) => {
            warn_then(
                ctx,
                &format!("No model is connected: {}", e.fix()),
                "To connect one",
                "gruntas setup",
            );
            Ok(false)
        }
    }
}

/// Whether `e` is an input the person left with Esc or Ctrl-C.
pub(super) fn cancelled(e: &Error) -> bool {
    matches!(
        e.code().as_str(),
        "selection_cancelled" | "input_interrupted"
    )
}

/// A `!` line on stderr, and under it the command that deals with it (CLI
/// language D1): a label ending in a colon, then the command alone. Not a
/// `→`, which is the screen's one next action.
pub(super) fn warn_then(ctx: &mut Ctx, said: &str, label: &str, command: &str) {
    ctx.warn(said);
    let _ = writeln!(ctx.io.stderr, "  {label}:\n    {command}");
}

/// The lines that need attention on the end screen: the most important
/// problem with this setup and its fix (D9), and the recovery-kit reminder,
/// which waits for this machine's first synced session and the person having
/// fewer than two machines (R-ONB-10, D3). From the disk alone.
pub(super) fn attention(ctx: &Ctx) -> Vec<String> {
    super::health::top_problem(ctx)
        .into_iter()
        .chain(recovery::reminder_due_here(ctx).then(|| recovery::REMINDER.to_string()))
        .collect()
}

/// Bare `gruntas` once setup has run, and the screen setup ends on (CLI
/// language D8): this machine and whether it is signed in; what needs the
/// person, counted, with the top two and `+ N more: gruntas status`, or
/// `✓ Nothing needs you`; what to know as `!` lines; then the commands in
/// their four groups and the dim help footer.
pub(super) fn end_screen(ctx: &Ctx) -> Vec<String> {
    let colour = ctx.colour;
    let signed_in = agent::new_client(ctx).is_ok_and(|c| c.authenticated());
    let board = board(ctx);
    let machine = super::health::Machine::here(ctx, signed_in);
    let name = match &machine {
        super::health::Machine::Registered { name, .. } => name.clone(),
        _ => board
            .as_ref()
            .map_or_else(|| "This machine".to_string(), |b| b.0.clone()),
    };
    let mut warnings: Vec<String> = board
        .as_ref()
        .and_then(|b| b.3.clone())
        .into_iter()
        .chain(attention(ctx).into_iter().take(2))
        .collect();
    // D15: the person's other machines don't see this one, said first.
    #[cfg(all(feature = "harness", unix))]
    let unseen = if signed_in {
        super::health::not_visible(ctx, jiff::Timestamp::now().as_millisecond())
    } else {
        None
    };
    #[cfg(not(all(feature = "harness", unix)))]
    let unseen: Option<String> = None;
    // A workspace this person was invited to and hasn't joined, and this
    // machine, private in a workspace of several, once (R-ONB-33, R-ONB-34).
    #[cfg(unix)]
    if signed_in {
        warnings.extend(super::people::invited_lines(ctx));
        warnings.extend(super::cluster::nudge_after_setup(ctx));
    }
    let groups = super::help::group_lines(&super::catalog::catalog(super::VERSION), colour);
    let lead = unseen
        .map(|why| super::health::not_visible_lead(&gruntas_client::board::sanitise(&why, 200)))
        .unwrap_or_default();
    let complete = board.as_ref().is_some_and(|b| b.3.is_none());
    bare_lines(
        &lead,
        &name,
        signed_in,
        &warnings,
        board.as_ref().map(|(_, v, m, _)| (v, *m)),
        complete,
        &groups,
        colour,
    )
}

/// The most lines bare `gruntas` shows (R-ONB-16): the top rows give way
/// first, then the groups, never what the person must know.
const BARE_LINES: usize = 15;

/// Bare `gruntas` from what was read (D8): pure, so its three states are
/// goldens.
#[allow(clippy::too_many_arguments)]
pub(crate) fn bare_lines(
    lead: &[String],
    name: &str,
    signed_in: bool,
    warnings: &[String],
    board: Option<(&gruntas_client::board::View, usize)>,
    complete: bool,
    groups: &[String],
    colour: bool,
) -> Vec<String> {
    use crate::output::ui::{Glyph, facts, wrap};
    let who = if signed_in {
        "signed in"
    } else {
        "this machine only"
    };
    // D15's lead first, counted in the cap like the rest.
    let mut head: Vec<String> = lead.to_vec();
    if !head.is_empty() {
        head.push(String::new());
    }
    head.extend([
        facts(colour, &[clip(name, 40), who.to_string()]),
        String::new(),
    ]);
    // A line that brings its own next action keeps its arrow; the rest are
    // `!`; either wrapped within the line.
    let warn = |s: &String| -> Vec<String> {
        match s.strip_prefix("→ ") {
            Some(rest) => wrap(&gruntas_client::board::sanitise(rest, 400), 72, "→ ", "  "),
            None => wrap(
                &gruntas_client::board::sanitise(s, 400),
                72,
                &format!("  {} ", Glyph::Warn.paint(colour)),
                "    ",
            ),
        }
    };
    // Native Windows has no board to read (`board` is unix's).
    #[cfg(unix)]
    if let Some((view, machines)) = board {
        head.extend(super::board::needs_line(view, machines, complete, colour));
    }
    #[cfg(not(unix))]
    let _ = complete;
    head.extend(warnings.iter().flat_map(warn));
    let mut foot = vec![String::new()];
    foot.extend(groups.iter().cloned());
    foot.push(String::new());
    if !signed_in {
        foot.push(crate::output::paint(
            colour,
            crate::output::DIM,
            "Only this machine. See your others: gruntas login",
        ));
    }
    foot.push(crate::output::paint(
        colour,
        crate::output::DIM,
        &format!(
            "gruntas help <command> {} gruntas help --all",
            crate::output::ui::dot(false)
        ),
    ));
    // Over the cap, the top rows give way, then the groups (and a blank).
    if head.len() + foot.len() > BARE_LINES {
        foot.retain(|l| !groups.contains(l));
        foot.dedup();
    }
    let room = BARE_LINES.saturating_sub(head.len() + foot.len() + 1);
    #[cfg(unix)]
    // Rows only where one fits with its `+ N more`; none, no pointer alone.
    let top = board
        .filter(|_| room >= 2)
        .map(|(view, _)| super::board::top_rows(view, room.saturating_sub(1).min(2), colour))
        .unwrap_or_default();
    #[cfg(not(unix))]
    let top: Vec<String> = {
        let _ = (board, room);
        Vec::new()
    };
    let mut lines = head;
    if !top.is_empty() && top.len() <= room {
        lines.push(String::new());
        lines.extend(top);
    }
    lines.extend(foot);
    lines
}

/// What bare `gruntas` says before setup has run (D8): one next action, and
/// where the help is.
pub(super) fn before_setup(colour: bool) -> Vec<String> {
    let mut lines = vec![
        crate::output::ui::facts(
            colour,
            &[
                format!("gruntas {}", super::VERSION),
                "not set up on this machine".to_string(),
            ],
        ),
        String::new(),
    ];
    lines.extend(crate::output::ui::hint_lines(
        colour,
        "Set it up, about a minute",
        "gruntas setup",
    ));
    lines.push(String::new());
    lines.push(crate::output::paint(
        colour,
        crate::output::DIM,
        "gruntas help · gruntas help --all",
    ));
    lines
}

/// The board across every project (W1 D11), the registry given two
/// seconds; before sign-in nothing asks it. `(this machine's name, the
/// board, how many machines)`.
#[cfg(unix)]
fn board(ctx: &Ctx) -> Option<(String, gruntas_client::board::View, usize, Option<String>)> {
    let b = super::agents::read_board(ctx, None, Some(std::time::Duration::from_secs(2))).ok()?;
    // This machine's own trouble first: the store's can wait for `gruntas status`.
    let mut said: Vec<&String> = b.attention.iter().collect();
    said.sort_by_key(|a| !a.starts_with(gruntas_harness::board::NOT_SERVING));
    // A machine whose board does not open here is unread too.
    let unread = b
        .unopened
        .iter()
        .map(|(_, name, _)| {
            format!(
                "{}'s sessions can't be read here",
                gruntas_client::board::sanitise(name, 40)
            )
        })
        .next();
    // A note of a store not read (a warm cache standing in) is partial too;
    // the cache not being written is not.
    let noted = b
        .notes
        .iter()
        .find(|n| !n.starts_with("the status cache could not be written"))
        .map(|n| gruntas_client::board::sanitise(n, 200));
    let first = said
        .first()
        .map(|a| gruntas_client::board::sanitise(a, 200))
        .or(unread)
        .or(noted);
    Some((b.this_name, b.view, b.machines.len().max(1), first))
}

/// Native Windows has no daemon to read a board from.
#[cfg(not(unix))]
fn board(_: &Ctx) -> Option<(String, gruntas_client::board::View, usize, Option<String>)> {
    None
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

/// A registration left owed — signed in, then stopped or failed — taken up:
/// with a person at the terminal as `finish` does, the add-a-machine flow
/// included; without one, only what needs no person (registering a first
/// machine), so a machine whose registration failed is finished by the
/// next `gruntas setup` wherever it runs. A key in the environment is the
/// caller's own, not this machine's account: nothing owed is finished with it.
pub(super) fn owed(ctx: &mut Ctx, person: bool) {
    let mut state = load(ctx);
    if !state.pending || !ctx.env("GRUNTAS_TOKEN").is_empty() {
        return;
    }
    let Ok(client) = agent::new_client(ctx) else {
        return;
    };
    if !client.authenticated() {
        return;
    }
    if person {
        let _ = writeln!(ctx.io.stderr, "Finishing setting this machine up to sync…");
        finish(ctx, client, &mut state);
    } else {
        finish_unattended(ctx, &client, &mut state);
    }
}

/// `gruntas login` on a terminal, once the browser has minted `token`: the
/// same step from the top — the machine is no longer "local", and is
/// registered if it is not.
pub(super) fn after_login(ctx: &mut Ctx, token: &str) {
    after_sign_in(ctx, token, true);
}

/// Signed in with `token` (stored already): the registration that follows,
/// owed first so a stop between the two is taken up by the next run.
pub(super) fn after_sign_in(ctx: &mut Ctx, token: &str, person: bool) {
    let mut state = load(ctx);
    state.local = false;
    state.pending = true;
    save(ctx, &state);
    let client = Client::new(&gruntas_api::base_url_for(ctx.f.dev, ctx.io.env), token);
    if person {
        finish(ctx, client, &mut state);
    } else {
        finish_unattended(ctx, &client, &mut state);
    }
}

/// A first-ever machine signed in through the add link (the onboarding-link
/// spec, D12), its key `token` kept: registered as `after_sign_in`
/// registers one, owed first. Its "Signed in" line was the link's, so the
/// registration says only what went wrong. True once this machine is the
/// list's first, so the browser that signed it in may pair with it.
pub(super) fn after_link_sign_in(ctx: &mut Ctx, token: &str, person: bool) -> bool {
    let mut state = load(ctx);
    state.local = false;
    state.pending = true;
    save(ctx, &state);
    let client = Client::new(&gruntas_api::base_url_for(ctx.f.dev, ctx.io.env), token);
    match register_first_device(ctx, &client) {
        Ok(Registered::New { .. } | Registered::Already) => {
            state.pending = false;
            save(ctx, &state);
            true
        }
        // The registry said first, and the list says otherwise: today's
        // hand-off, at a terminal; off one it stays owed.
        Ok(Registered::OthersExist) if person => {
            add_a_machine(ctx, client, &mut state);
            false
        }
        Ok(Registered::OthersExist) => false,
        Err(e) if e.status == 401 || e.status == 403 => {
            state.pending = false;
            save(ctx, &state);
            warn_then(
                ctx,
                &format!("This machine is not set up to sync: {}", e.fix()),
                "Sign in again",
                "gruntas login",
            );
            false
        }
        Err(e) => {
            warn_then(
                ctx,
                &format!(
                    "Signed in, but this machine is not set up to sync yet: {}",
                    e.fix()
                ),
                "To try again",
                "gruntas setup",
            );
            false
        }
    }
}

/// `finish` with no one to ask: a first machine is registered; one whose
/// account has machines already stays owed, for its pairing.
fn finish_unattended(ctx: &mut Ctx, client: &Client, state: &mut State) {
    match register_first_device(ctx, client) {
        Ok(Registered::New { name }) => {
            state.pending = false;
            save(ctx, state);
            let _ = writeln!(ctx.io.stderr, "✓ Signed in. '{name}' is set up to sync.");
        }
        Ok(Registered::Already) => {
            state.pending = false;
            save(ctx, state);
        }
        Ok(Registered::OthersExist) => {}
        Err(e) if e.status == 401 || e.status == 403 => {
            state.pending = false;
            save(ctx, state);
            warn_then(
                ctx,
                &format!("This machine is not set up to sync: {}", e.fix()),
                "Sign in again",
                "gruntas login",
            );
        }
        Err(e) => warn_then(
            ctx,
            &format!(
                "Signed in, but this machine is not set up to sync yet: {}",
                e.fix()
            ),
            "To try again",
            "gruntas setup",
        ),
    }
}

/// Signed in: this machine registered for sync, or — when the account has
/// machines already — handed to the add-a-machine flow.
fn finish(ctx: &mut Ctx, client: Client, state: &mut State) {
    match register_first_device(ctx, &client) {
        Ok(Registered::New { name }) => {
            state.pending = false;
            save(ctx, state);
            let _ = writeln!(ctx.io.stderr, "✓ Signed in. '{name}' is set up to sync.");
        }
        Ok(Registered::Already) => {
            state.pending = false;
            save(ctx, state);
        }
        Ok(Registered::OthersExist) => add_a_machine(ctx, client, state),
        // A key the registry refuses is not retried on every launch.
        Err(e) if e.status == 401 || e.status == 403 => {
            state.pending = false;
            save(ctx, state);
            warn_then(
                ctx,
                &format!("This machine is not set up to sync: {}", e.fix()),
                "Sign in again",
                "gruntas login",
            );
        }
        Err(e) => warn_then(
            ctx,
            &format!(
                "Signed in, but this machine is not set up to sync yet: {}",
                e.fix()
            ),
            "To try again",
            "gruntas setup",
        ),
    }
}

/// The hand-off for an account that already has machines: this one joins
/// them rather than starting a device list.
///
/// The new machine asks the person's others to show a code, takes it at a
/// prompt, and joins (`pairing::join_new_machine`: R-EASE-5, D6). `pending`
/// stays set until the machine has joined, so a cancelled or failed one —
/// no machine online, a wrong code — resumes at the next `gruntas`; the model
/// step follows either way.
pub(super) fn add_a_machine(ctx: &mut Ctx, client: Client, state: &mut State) {
    let _ = writeln!(
        ctx.io.stderr,
        "Your account already has machines. This one joins them with a code."
    );
    match super::pairing::join_new_machine(ctx, client) {
        Ok(()) => {
            state.pending = false;
            save(ctx, state);
        }
        // Already on the list: nothing is owed.
        Err(e) if e.code() == "already_joined" => {
            state.pending = false;
            save(ctx, state);
        }
        Err(e) => warn_then(
            ctx,
            &format!("This machine is not added to your others yet: {}", e.fix()),
            "To try again",
            "gruntas setup",
        ),
    }
}

/// The server step (D2, D3, R-ONB2-1): on every setup, at a terminal or
/// not, so a server left off is started by the next setup. With a person,
/// the question is marked asked once settled (started, answering, declined
/// or exempt); Esc or Ctrl-C at it is the error, and marks nothing. Its
/// lines are said on stdout, a glyph in column 0 and a command in column 4
/// (CLI language D1), or as a `step` event with `--json`.
#[cfg(unix)]
pub(super) fn server_step(ctx: &mut Ctx, person: bool) -> Result<(), Error> {
    let (outcome, lines) = super::server_on::setup_lines(ctx, person)?;
    if person && outcome != super::server_on::Outcome::Failed {
        let mut state = load(ctx);
        if !(state.always_on_asked && state.server_asked) {
            state.always_on_asked = true;
            state.server_asked = true;
            save(ctx, &state);
        }
    }
    if lines.is_empty() {
        return Ok(());
    }
    if ctx.format == crate::output::Format::Json {
        super::setup::server_event(ctx, outcome, &lines);
    } else {
        for line in &lines {
            // A command, said on its own line, in column 4.
            let line = if line.starts_with("  ") {
                format!("    {}", line.trim_start())
            } else {
                line.clone()
            };
            let _ = writeln!(ctx.io.stdout, "{line}");
        }
        let _ = ctx.io.stdout.flush();
    }
    Ok(())
}

/// No service to run the server in on this platform: nothing to do.
#[cfg(not(unix))]
pub(super) fn server_step(_: &mut Ctx, _: bool) -> Result<(), Error> {
    Ok(())
}
