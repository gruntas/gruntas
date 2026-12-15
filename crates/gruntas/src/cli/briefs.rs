//! What an agent needs to drive a command (CLI language D6, R-CLI-6): the
//! questions it may ask, notes on using it well, its errors and its exit
//! codes. The catalog carries them (`apply`), so `gruntas help <command>
//! --json` and `gruntas <command> --agents` say the same thing; the twelve
//! commands of the default help have them all.

use super::catalog::{Catalog, Command};
use crate::output::problem::Question;
use serde::Serialize;
use serde_json::{json, Map, Value};

/// One error a command raises, as its JSON says it.
#[derive(Debug, Clone, Serialize)]
pub struct ErrorDoc {
    pub error: &'static str,
    pub retryable: bool,
    /// The exit code it ends with, from the exit table.
    pub exit: i32,
}

/// What each exit code means, in a brief.
pub fn exit_meaning(code: i32) -> &'static str {
    match code {
        0 => "it worked",
        1 => "wrong usage, a question with no answer (needs_answer), or a failure of its own",
        2 => "not found",
        3 => "no credentials, or waiting on a person",
        4 => "refused as things stand: retrying unchanged answers the same",
        5 => "rate limited: wait and retry",
        6 => "could not be reached",
        7 => "the registry failed, or answered something unreadable",
        8 => "gone",
        130 => "cancelled with Ctrl-C at a question",
        _ => "see gruntas help exit-codes",
    }
}

/// The questions, notes and errors of `path` (`machines add`), where it has
/// them: the twelve default commands' are required (R-CLI-6), the rest's
/// are as written.
/// A command's questions, notes, and errors as `(code, retryable)`.
type Extra = (Vec<Question>, &'static [&'static str], &'static [(&'static str, bool)]);

fn extra(path: &str) -> Option<Extra> {
    Some(match path {
        "run" => (
            vec![Question::select("account", "Which account should this run on?", Vec::<String>::new()).flag("--account")],
            &[
                "Off a terminal it never asks: name the account with --account, or it fails needs_answer with the accounts as choices.",
                "--unattended TASK starts a background session on the task and returns its id at once.",
                "In a repository nobody trusted it refuses: pass --trust to run there once, or have the person run gruntas trust.",
            ],
            &[("needs_answer", false), ("no_account", false), ("untrusted_directory", false), ("none_ready", false)],
        ),
        "status" => (
            vec![],
            &[
                "Off a terminal it answers JSON: every session on every machine, grouped by what needs the person first.",
                "--watch needs a terminal. Read status again instead of watching.",
                "A session's detail is gruntas sessions show <id> on its machine.",
            ],
            &[("not_set_up", false), ("network_unreachable", true)],
        ),
        "sessions" => (
            vec![],
            &[
                "Lists this machine's sessions only. gruntas status reads every machine.",
                "gruntas sessions show <id> reads one session back, turn by turn.",
            ],
            &[("no_session", false), ("store_unavailable", true)],
        ),
        "projects" => (
            vec![],
            &["One row per project across your machines. gruntas project <name> opens one."],
            &[("unknown_project", false), ("network_unreachable", true)],
        ),
        "machines" | "machines list" => (
            vec![],
            &["Lists machines, never browsers or phones: those are clients.", "gruntas machines show <name> gives one machine's details."],
            &[("not_set_up", false), ("network_unreachable", true)],
        ),
        "machines add" => (
            vec![Question::yes_no("approve", "Approve this machine?").person_only()],
            &[
                "With an address it installs over ssh and needs no person. Prefer it.",
                "Unattended, it prints a link for the person to approve. Give it to them.",
                "Never type a code you were not given by the person.",
            ],
            &[("ssh_failed", true), ("ssh_unreachable", true), ("ssh_host_unknown", false), ("pairing_failed", false), ("confirmation_required", false)],
        ),
        "machines remove" => (
            vec![Question::yes_no("remove", "Remove this machine and rotate your key?").person_only()],
            &["It needs the person at a terminal: it changes who can read their sessions."],
            &[("confirmation_required", false), ("no_such_device", false)],
        ),
        "server" | "server status" => (
            vec![],
            &[
                "--check exits 0 when this machine serves, 4 when it serves with something in the way, 6 when it does not.",
                "gruntas doctor --fix repairs a server that stopped or runs an older gruntas.",
            ],
            &[("server_limited", false), ("server_down", false), ("service_failed", false)],
        ),
        "setup" => (
            vec![Question::yes_no("server", "Start the gruntas server here?").safe_default("y").flag("--yes")],
            &[
                "Run it once per machine. Off a terminal it prints a link for the person to approve, and waits for no one.",
                "gruntas setup status says where setup stands, without changing anything.",
            ],
            &[("needs_answer", false), ("not_authenticated", false), ("bad_pairing_code", false), ("first_run_unwritable", false)],
        ),
        "login" => (
            vec![],
            &[
                "Off a terminal, pass the key with --token. A browser login needs a person.",
                "An upload works with no login, and lasts 24 hours.",
            ],
            &[("authorization_denied", false), ("not_authenticated", false), ("network_unreachable", true)],
        ),
        "connect" => (
            vec![
                Question::select("vendor", "Which account to connect?", ["anthropic", "openai", "xai", "openrouter", "openai-compatible"]).flag("<vendor>"),
                Question::select("method", "How do you sign in?", ["subscription", "api-key", "device"]).flag("--method"),
                Question::text("key", "API key").secret().flag("--key-stdin"),
            ],
            &[
                "A subscription login runs the vendor's own login, which needs a person.",
                "An API key is piped in with --key-stdin, never given as an argument.",
            ],
            &[("needs_answer", false), ("bad_answer", false), ("removed_provider", false), ("bad_flag", false)],
        ),
        "push" => (
            vec![],
            &[
                "Prints a link per file. Paste the link where the person reads, not the file.",
                "--private needs a key. With none, an upload is anonymous and lasts 24 hours.",
                "--revises <head> adds a revision to an artifact's chain. gruntas history gives the head.",
            ],
            &[("not_authenticated", false), ("private_needs_key", false), ("network_unreachable", true), ("storage_unreachable", true)],
        ),
        "doctor" => (
            vec![],
            &[
                "--fix repairs the server here and says what it could not. It never joins, approves or renames anything.",
                "Each failed check names the command that fixes it in its fix_command.",
            ],
            &[("doctor_failed", false)],
        ),
        "upgrade" => (
            vec![],
            &["Replaces this gruntas with the newest release, checked against its signature.", "An install a package manager owns says which command upgrades it."],
            &[("not_upgradable", false), ("unverified_release", false), ("network_unreachable", true)],
        ),
        _ => return None,
    })
}

/// Every command's questions, notes, errors and exit codes, onto the
/// catalog.
pub fn apply(c: &mut Catalog) {
    fn walk(cmd: &mut Command, prefix: &str) {
        let path = if prefix.is_empty() { cmd.name.clone() } else { format!("{prefix} {}", cmd.name) };
        if let Some((questions, notes, errors)) = extra(&path) {
            cmd.questions = questions;
            cmd.notes = notes.to_vec();
            cmd.errors = errors.iter().map(|(e, r)| ErrorDoc { error: e, retryable: *r, exit: super::exit::code_for(&gruntas_api::fail(e, "")) }).collect();
        }
        for sub in &mut cmd.subcommands {
            walk(sub, &path);
        }
    }
    for cmd in &mut c.commands {
        walk(cmd, "");
    }
}

/// `gruntas <command> --agents`: the command's brief as JSON (D6).
pub fn brief(path: &str, cmd: &Command, global: &[super::catalog::Flag]) -> Value {
    let mut exit = Map::new();
    exit.insert("0".into(), json!(exit_meaning(0)));
    for e in &cmd.errors {
        exit.entry(e.exit.to_string()).or_insert_with(|| json!(exit_meaning(e.exit)));
    }
    exit.entry("1".to_string()).or_insert_with(|| json!(exit_meaning(1)));
    let subcommands: Vec<Value> = cmd.subcommands.iter().filter(|s| !s.hidden).map(|s| json!({ "command": format!("{path} {}", s.name), "summary": s.summary })).collect();
    let mut b = json!({
        "command": path,
        "usage": cmd.usage,
        "summary": cmd.summary,
        "args": cmd.args,
        "flags": cmd.flags,
        "global_flags": global.iter().map(|f| f.name).collect::<Vec<_>>(),
        "questions": cmd.questions,
        "notes": cmd.notes,
        "errors": cmd.errors,
        "exit": exit,
    });
    if !subcommands.is_empty() {
        b["subcommands"] = json!(subcommands);
    }
    b
}

/// `gruntas --agents`: the commands an agent can ask about.
pub fn overview(c: &Catalog) -> Value {
    let commands: Vec<Value> = c.commands.iter().filter(|cmd| !cmd.hidden).map(|cmd| json!({ "command": cmd.name, "summary": cmd.summary })).collect();
    json!({
        "command": "gruntas",
        "usage": "gruntas <command> --agents",
        "summary": c.summary,
        "notes": [
            "Off a terminal gruntas answers in JSON and never asks a question.",
            "An error carries fix_command, a command to run as it is, or null.",
            "A question with no answer fails needs_answer, naming the flag that answers it.",
            "gruntas <command> --agents describes a command without running it.",
        ],
        "commands": commands,
    })
}
