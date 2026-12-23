//! What an agent needs to drive a command (CLI language D6, R-CLI-6): the
//! questions it may ask, notes on using it well, its errors and its exit
//! codes. The catalog carries them (`apply`), so `gruntas help <command>
//! --json` and `gruntas <command> --agents` say the same thing; the twelve
//! commands of the default help have them all. `network_unreachable` is
//! retryable when the call stalled, which a brief cannot know ahead.

use super::catalog::{Catalog, Command};
use crate::output::problem::Question;
use serde::Serialize;
use serde_json::{Map, Value, json};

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

/// `machines add`'s question when it has no address and no terminal.
pub(crate) fn add_host() -> Question {
    Question::text("host", "Which machine should be added?").flag("<host>")
}

/// A command's questions, notes, errors as `(code, retryable)`, and the
/// exit codes it says itself where they are its own (setup's).
type Extra = (
    Vec<Question>,
    &'static [&'static str],
    &'static [(&'static str, bool)],
    &'static [(i32, &'static str)],
);

/// The questions, notes and errors of `path` (`machines add`), where it has
/// them: the twelve default commands' are required (R-CLI-6), the rest's
/// are as written. Every code here is one the command raises.
fn extra(path: &str) -> Option<Extra> {
    Some(match path {
        "run" => (
            vec![],
            &[
                "Runs on the default account unless --account names another. pi runs on the account it used last.",
                "--unattended TASK starts a background session on the task and returns at once.",
                "Words after the harness go to it: ask for this brief as gruntas run --agents, before the harness.",
            ],
            &[
                ("bad_flag", false),
                ("no_account", false),
                ("no_binary", false),
                ("sandbox_unavailable", false),
                ("no_sandbox", false),
                ("launch_failed", false),
                ("no_daemon", false),
            ],
            &[],
        ),
        "status" => (
            vec![],
            &[
                "Off a terminal it answers JSON: every session on every machine, grouped by what needs the person first.",
                "--watch needs a terminal. Read status again instead of watching.",
                "A session's detail is gruntas sessions show <id> on its machine.",
            ],
            &[
                ("unknown_project", false),
                ("bad_args", false),
                ("no_terminal", false),
            ],
            &[],
        ),
        "sessions" => (
            vec![],
            &[
                "Lists this machine's sessions, and once sync is set up, your other machines' synced ones.",
                "gruntas sessions show <id> reads one session back, turn by turn.",
            ],
            &[
                ("bad_flag", false),
                ("unknown_project", false),
                ("store_unavailable", false),
            ],
            &[],
        ),
        "sessions show" => (
            vec![],
            &["Takes a full id, an id prefix of 8 or more, or a foreign session id."],
            &[("no_session", false), ("ambiguous_session", false)],
            &[],
        ),
        "projects" => (
            vec![],
            &["One row per project across your machines. gruntas project <name> opens one."],
            &[("unexpected_argument", false), ("no_daemon_dir", false)],
            &[],
        ),
        "machines" | "machines list" => (
            vec![],
            &["Lists machines, never browsers or phones: those are clients."],
            &[("not_set_up", false)],
            &[],
        ),
        "machines add" => (
            vec![add_host()],
            &[
                "With a host it installs over ssh, from a person's terminal or an attended agent session.",
                "With no host, an attended agent is asked for one (needs_answer); at a terminal it shows a code for the new machine.",
                "Never type a code you were not given by the person.",
            ],
            &[
                ("needs_answer", false),
                ("needs_a_person", false),
                ("ssh_failed", false),
                ("ssh_unreachable", false),
                ("ssh_host_unknown", false),
                ("confirmation_required", false),
            ],
            &[],
        ),
        "machines remove" => (
            vec![
                Question::yes_no("remove", "Remove this machine and rotate your key?")
                    .person_only(),
            ],
            &["It needs the person at a terminal: it changes who can read their sessions."],
            &[("confirmation_required", false), ("no_such_device", false)],
            &[],
        ),
        "server" | "server status" => (
            vec![],
            &[
                "--check exits 0 when this machine serves, 4 when it serves with something in the way, 6 when it does not.",
                "gruntas doctor --fix repairs a server that stopped or runs an older gruntas.",
            ],
            &[("server_limited", false), ("server_down", false)],
            &[],
        ),
        "setup" => (
            vec![],
            &[
                "Run it once per machine. Off a terminal it prints a link for the person to approve, and waits up to 90 seconds for it, except on an agent's first run, which returns at once.",
                "gruntas setup status says where setup stands, changing nothing: it exits 0 when the plugins and server are current, else 1.",
            ],
            &[("bad_pairing_code", false), ("bad_flag", false)],
            &[(0, "ready"), (3, "waiting on a person"), (1, "failed")],
        ),
        "login" => (
            vec![],
            &[
                "Off a terminal, pass the key with --token. A browser login needs a person.",
                "An upload works with no login, and lasts 24 hours.",
            ],
            &[
                ("authorization_denied", false),
                ("authorization_expired", false),
                ("no_one_to_approve", false),
            ],
            &[],
        ),
        "connect" => (
            vec![
                Question::select(
                    "vendor",
                    "Which account to connect?",
                    [
                        "anthropic",
                        "openai",
                        "xai",
                        "openrouter",
                        "openai-compatible",
                    ],
                )
                .flag("<vendor>"),
                Question::select(
                    "method",
                    "How do you sign in?",
                    ["subscription", "api-key", "device"],
                )
                .flag("--method"),
                Question::text("key", "API key")
                    .secret()
                    .flag("--key-stdin"),
            ],
            &[
                "Off a terminal nothing is asked: give the vendor and --method, or it fails bad_argument naming the flag.",
                "A subscription login runs the vendor's own login, which needs a person.",
                "An API key is piped in with --key-stdin, never given as an argument.",
            ],
            &[
                ("bad_argument", false),
                ("unexpected_argument", false),
                ("never_shared", false),
                ("instance_exists", false),
                ("removed_provider", false),
                ("bad_flag", false),
            ],
            &[],
        ),
        "push" => (
            vec![],
            &[
                "Prints a link per file. Paste the link where the person reads, not the file.",
                "--private needs a key. With none, an upload is anonymous and lasts 24 hours.",
                "--revises <head> adds a revision to an artifact's chain. gruntas history gives the head.",
            ],
            &[
                ("private_needs_key", false),
                ("network_unreachable", false),
                ("storage_unreachable", true),
                ("bad_flag", false),
            ],
            &[],
        ),
        "doctor" => (
            vec![],
            &[
                "--fix repairs the server here and says what it could not. It never joins, approves or renames anything.",
                "Each failed check carries a fix.",
            ],
            &[("doctor_failed", false)],
            &[],
        ),
        "upgrade" => (
            vec![],
            &[
                "Replaces this gruntas with the newest release, checked against its signature.",
                "An install a package manager owns says which command upgrades it.",
            ],
            &[
                ("not_upgradable", false),
                ("unverified_release", false),
                ("network_unreachable", false),
            ],
            &[],
        ),
        _ => return None,
    })
}

/// Every command's questions, notes, errors and exit codes, onto the
/// catalog.
pub fn apply(c: &mut Catalog) {
    fn walk(cmd: &mut Command, prefix: &str) {
        let path = if prefix.is_empty() {
            cmd.name.clone()
        } else {
            format!("{prefix} {}", cmd.name)
        };
        if let Some((questions, notes, errors, exits)) = extra(&path) {
            cmd.questions = questions;
            cmd.notes = notes.to_vec();
            // A command that says its own exit codes ends with them: setup's
            // waiting is 3, whatever the code.
            let own = |e: &str| {
                if exits.is_empty() {
                    super::exit::code_for(&gruntas_api::fail(e, ""))
                } else if e == "bad_pairing_code" {
                    3
                } else {
                    1
                }
            };
            cmd.errors = errors
                .iter()
                .map(|(e, r)| ErrorDoc {
                    error: e,
                    retryable: *r,
                    exit: own(e),
                })
                .collect();
            cmd.exits = exits.iter().map(|(c, m)| (*c, *m)).collect();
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
    for (code, meaning) in &cmd.exits {
        exit.insert(code.to_string(), json!(meaning));
    }
    exit.entry("0".to_string())
        .or_insert_with(|| json!(exit_meaning(0)));
    for e in &cmd.errors {
        exit.entry(e.exit.to_string())
            .or_insert_with(|| json!(exit_meaning(e.exit)));
    }
    exit.entry("1".to_string())
        .or_insert_with(|| json!(exit_meaning(1)));
    let subcommands: Vec<Value> = cmd
        .subcommands
        .iter()
        .filter(|s| !s.hidden)
        .map(|s| json!({ "command": format!("{path} {}", s.name), "summary": s.summary }))
        .collect();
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
    let default = |name: &str| {
        super::catalog::DEFAULT_GROUPS
            .iter()
            .any(|(_, cmds)| cmds.iter().any(|(n, _)| *n == name))
    };
    let commands: Vec<Value> = c
        .commands
        .iter()
        .filter(|cmd| !cmd.hidden || default(&cmd.name))
        .map(|cmd| json!({ "command": cmd.name, "summary": cmd.summary }))
        .collect();
    json!({
        "command": "gruntas",
        "usage": "gruntas <command> --agents",
        "summary": c.summary,
        "notes": [
            "Stdout decides the format: piped, most commands answer in JSON (gruntas help agents names the rest). With stdin or stderr not a terminal no prompt shows; sync recover, workspace join and mcp login read piped input.",
            "An error carries fix_command, a command to run as it is, or null.",
            "gruntas <command> --agents describes a command without running it.",
        ],
        "commands": commands,
    })
}
