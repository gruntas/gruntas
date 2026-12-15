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

use super::recovery::{self, register_first_device, Registered};
use super::{agent, Ctx};
use gruntas_api::{creds, Client, Error};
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
    path(ctx).ok().and_then(|p| creds::read(&p).ok()).unwrap_or_default()
}

fn save(ctx: &mut Ctx, s: &State) {
    if let Err(e) = path(ctx).and_then(|p| creds::write(&p, s).map_err(|e| gruntas_api::fail("first_run_unwritable", e))) {
        ctx.warn(&format!("could not keep where setup is: {}", e.fix()));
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
    Account { signed_in, local: state.local, pending: signed_in && state.pending }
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
/// when none is ready here, vendors asked too. Whether the setup goes on.
pub(super) fn model_step(ctx: &mut Ctx) -> bool {
    let ready = super::status::reports(ctx).is_ok_and(|(_, _, r)| r.iter().any(|r| r.readiness.is_ready()));
    if ready {
        return true;
    }
    let _ = writeln!(ctx.io.stderr, "\nConnect a model");
    match super::providers::connect(ctx, &[]) {
        Ok(()) => true,
        Err(e) => {
            ctx.warn(&format!("no model is connected: {} — run gruntas setup again to connect one", e.fix()));
            false
        }
    }
}

/// The lines that need attention on the end screen: the most important
/// problem with this setup and its fix (D9), and the recovery-kit reminder,
/// which waits for this machine's first synced session and the person having
/// fewer than two machines (R-ONB-10, D3). From the disk alone.
pub(super) fn attention(ctx: &Ctx) -> Vec<String> {
    super::health::top_problem(ctx).into_iter().chain(recovery::reminder_due_here(ctx).then(|| recovery::REMINDER.to_string())).collect()
}

/// The screen setup, and bare `gruntas` once setup has run, end on
/// (R-ONB-16, D19): at most 15 lines. Who is signed in and this machine's
/// name, `Running now` across the person's machines (the registry asked once,
/// and said nothing of when it does not answer), what needs attention, and
/// the two next commands.
pub(super) fn end_screen(ctx: &Ctx) -> Vec<String> {
    const MAX: usize = 15;
    let signed_in = agent::new_client(ctx).is_ok_and(|c| c.authenticated());
    let mut top = Vec::new();
    // D15: the person's other machines don't see this one, said first.
    #[cfg(all(feature = "harness", unix))]
    if signed_in && let Some(why) = super::health::not_visible(ctx, jiff::Timestamp::now().as_millisecond()) {
        top.extend(super::health::not_visible_lead(&gruntas_client::board::sanitise(&why, 200)));
        top.push(String::new());
    }
    let machine = super::health::Machine::here(ctx, signed_in);
    top.push(match (&machine, signed_in) {
        (super::health::Machine::Registered { name, .. }, _) => format!("Signed in · this machine is {}", clip(name, 40)),
        (_, true) => "Signed in".to_string(),
        (_, false) => "Working on this machine only. Sign in any time: gruntas login".to_string(),
    });
    top.push(String::new());
    let mut attention: Vec<String> = attention(ctx).into_iter().take(2).collect();
    // A workspace this person was invited to and hasn't joined, and this
    // machine, private in a workspace of several, once (R-ONB-33, R-ONB-34).
    #[cfg(unix)]
    if signed_in {
        attention.extend(super::people::invited_lines(ctx));
        attention.extend(super::cluster::nudge_after_setup(ctx));
    }
    // The compact board across every project (W1 D11), in what the cap
    // leaves: the lines above, the attention lines and the next commands.
    let reserved = top.len() + if attention.is_empty() { 0 } else { attention.len() + 1 } + 3;
    top.extend(board_rows(ctx, MAX.saturating_sub(reserved)));
    if !attention.is_empty() {
        top.push(String::new());
        top.extend(attention);
    }
    // The two next commands always fit: the middle gives way.
    top.truncate(MAX - 3);
    top.push(String::new());
    top.push("  gruntas run claude".to_string());
    top.push("  gruntas machines add <host>".to_string());
    top
}

/// The compact board (W1 D11), in at most `budget` lines: this machine's
/// sessions from its daemon, and other machines' once signed in, the
/// registry given two seconds; before sign-in nothing asks it. Empty, it
/// says how sessions appear.
#[cfg(unix)]
fn board_rows(ctx: &Ctx, budget: usize) -> Vec<String> {
    if budget == 0 {
        return Vec::new();
    }
    let Ok(b) = super::agents::read_board(ctx, None, Some(std::time::Duration::from_secs(2))) else { return Vec::new() };
    // This machine's daemon not running: said, in place of saying there is
    // nothing here (W1-04), within the budget.
    // This machine's own first: the store's can wait for `gruntas status`.
    let mut said: Vec<&String> = b.attention.iter().collect();
    said.sort_by_key(|a| !a.starts_with(gruntas_harness::board::NOT_SERVING));
    let said: Vec<String> = said.into_iter().take(1).map(|a| gruntas_client::board::sanitise(a, 200)).collect();
    if b.view.is_empty() {
        if !said.is_empty() {
            return said;
        }
        let empty = if b.signed_in { super::board::EMPTY_ANYWHERE } else { super::board::EMPTY_HERE };
        return vec![empty.to_string()];
    }
    let mut lines = super::board::compact(&b.view, budget.saturating_sub(said.len()), false);
    lines.extend(said);
    lines
}

/// Native Windows has no daemon to read a board from.
#[cfg(not(unix))]
fn board_rows(_: &Ctx, _: usize) -> Vec<String> {
    Vec::new()
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n - 1).collect::<String>()) }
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
    let Ok(client) = agent::new_client(ctx) else { return };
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

/// `finish` with no one to ask: a first machine is registered; one whose
/// account has machines already stays owed, for its pairing.
fn finish_unattended(ctx: &mut Ctx, client: &Client, state: &mut State) {
    match register_first_device(ctx, client) {
        Ok(Registered::New { name }) => {
            state.pending = false;
            save(ctx, state);
            let _ = writeln!(ctx.io.stderr, "Signed in. '{name}' is set up to sync.");
        }
        Ok(Registered::Already) => {
            state.pending = false;
            save(ctx, state);
        }
        Ok(Registered::OthersExist) => {}
        Err(e) if e.status == 401 || e.status == 403 => {
            state.pending = false;
            save(ctx, state);
            ctx.warn(&format!("this machine is not set up to sync: {} — `gruntas login` signs in again", e.fix()));
        }
        Err(e) => ctx.warn(&format!("signed in, but this machine is not set up to sync yet: {} — run gruntas setup again to retry", e.fix())),
    }
}

/// Signed in: this machine registered for sync, or — when the account has
/// machines already — handed to the add-a-machine flow.
fn finish(ctx: &mut Ctx, client: Client, state: &mut State) {
    match register_first_device(ctx, &client) {
        Ok(Registered::New { name }) => {
            state.pending = false;
            save(ctx, state);
            let _ = writeln!(ctx.io.stderr, "Signed in. '{name}' is set up to sync.");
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
            ctx.warn(&format!("this machine is not set up to sync: {} — `gruntas login` signs in again", e.fix()));
        }
        Err(e) => ctx.warn(&format!("signed in, but this machine is not set up to sync yet: {} — run gruntas setup again to retry", e.fix())),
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
    let _ = writeln!(ctx.io.stderr, "Your account already has machines. Adding this one to them takes a code from one of them.");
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
        Err(e) => ctx.warn(&format!("this machine is not added to your others yet: {} — run gruntas setup again to retry", e.fix())),
    }
}

/// The server step (D2, D3, R-ONB2-1): on every setup, at a terminal or
/// not, so a server left off is started by the next setup. With a person,
/// the question is marked asked once settled (started, answering, declined
/// or exempt). Its lines are said on stdout, or as a `step` event with
/// `--json`.
#[cfg(unix)]
pub(super) fn server_step(ctx: &mut Ctx, person: bool) {
    let (outcome, lines) = super::server_on::setup_lines(ctx, person);
    if person && outcome != super::server_on::Outcome::Failed {
        let mut state = load(ctx);
        if !(state.always_on_asked && state.server_asked) {
            state.always_on_asked = true;
            state.server_asked = true;
            save(ctx, &state);
        }
    }
    if lines.is_empty() {
        return;
    }
    if ctx.format == crate::output::Format::Json {
        super::setup::server_event(ctx, outcome, &lines);
    } else {
        for line in &lines {
            let _ = writeln!(ctx.io.stdout, "  {line}");
        }
        let _ = ctx.io.stdout.flush();
    }
}

/// No service to run the server in on this platform: nothing to do.
#[cfg(not(unix))]
pub(super) fn server_step(_: &mut Ctx, _: bool) {}
