//! What gruntas says it can do, as data. The human help's command list is
//! rendered from it, `gruntas help --json` serialises it, and the flag parser
//! reads it — so the surface cannot say one thing and route another.

use serde::Serialize;

/// The whole surface.
#[derive(Debug, Clone, Serialize)]
pub struct Catalog {
    pub name: &'static str,
    pub version: String,
    pub summary: &'static str,
    pub commands: Vec<Command>,
    pub global_flags: Vec<Flag>,
    pub environment: Vec<EnvVar>,
}

/// One thing gruntas does, or a group of them.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Command {
    pub name: String,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub usage: &'static str,
    pub summary: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<Arg>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<Flag>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subcommands: Vec<Command>,
    /// The commands that answer with something other than a record, which
    /// --jq has nothing to read on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_json: bool,
    /// Works, but is left out of `gruntas help` (a top-level command, by
    /// `ALL_ONLY`) or its group's command list (a subcommand): an older or
    /// low-level form. `help --all` still lists it, and `help --json` says so
    /// for every command.
    pub hidden: bool,
    /// What it may ask, each with what answers it (CLI language D6).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<crate::output::problem::Question>,
    /// How an agent uses it well.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<&'static str>,
    /// The errors it raises, each with its exit code.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<super::briefs::ErrorDoc>,
    /// Exit codes the command says itself, where they are its own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exits: Vec<(i32, &'static str)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Arg {
    pub name: &'static str,
    pub summary: &'static str,
    pub required: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub repeated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Flag {
    pub name: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<&'static str>,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub default: &'static str,
    pub usage: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub repeatable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct EnvVar {
    pub name: &'static str,
    pub usage: &'static str,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub default: &'static str,
}

pub const STRING: &str = "string";
pub const INT: &str = "int";
pub const BOOL: &str = "bool";

fn flag(name: &'static str, kind: &'static str, usage: impl Into<String>) -> Flag {
    let default = match kind {
        BOOL => "false",
        _ => "",
    };
    Flag {
        name,
        aliases: Vec::new(),
        kind,
        default,
        usage: usage.into(),
        repeatable: false,
    }
}

fn repeatable(name: &'static str, usage: impl Into<String>) -> Flag {
    Flag {
        repeatable: true,
        ..flag(name, STRING, usage)
    }
}

fn with_default(f: Flag, default: &'static str) -> Flag {
    Flag { default, ..f }
}

fn arg(name: &'static str, summary: &'static str, required: bool) -> Arg {
    Arg {
        name,
        summary,
        required,
        repeated: false,
    }
}

fn cmd(name: &str, usage: &'static str, summary: &'static str) -> Command {
    Command {
        name: name.into(),
        usage,
        summary,
        ..Command::default()
    }
}

/// `gruntas claim` and its long form, `gruntas artifacts claim`.
fn claim_command(name: &str, usage: &'static str, summary: &'static str) -> Command {
    Command {
        args: vec![
            arg("artifact", ARTIFACT_ARG, true),
            arg(
                "claim-token",
                "The token the anonymous upload came back with",
                true,
            ),
        ],
        flags: vec![run_flag(
            "The run to group it under while claiming: a claimed upload has none otherwise",
        )],
        ..cmd(name, usage, summary)
    }
}

/// Older names a command still answers to, though no help lists them: the
/// first word typed, and the command it now is.
pub const ALIASES: &[(&str, &str)] = &[("uploads", "artifacts")];

/// The words typed, with an older name for a command put back as the one it
/// now is, so routing, help and every check read one name.
pub fn canonical(words: &[String]) -> Vec<String> {
    let mut words = words.to_vec();
    if let Some(first) = words.first_mut()
        && let Some((_, now)) = ALIASES.iter().find(|(old, _)| old == first)
    {
        *first = (*now).to_string();
    }
    words
}

const ARTIFACT_ARG: &str = "The artifact slug, or a link carrying it: the card page or the CDN URL";
const RUN_ARG: &str = "The run slug, or a link carrying it";

// What `gruntas help <command>` explains beyond the summary, wrapped for 80
// columns: what the overview used to carry under its command list, beside
// the command it is about.

/// The same words twice — once as `artifacts create` says it, and once
/// after the line that says `push` is its short form.
macro_rules! push_about {
    () => {
        "\
Run metadata (the pull request, the links, the references, the session) is
recorded on a run, and a run belongs to a workspace, so it needs an API key.
Without one an upload still works: it lands anonymously, expires within a
day, and comes back with a claim token that gruntas claim spends to move it
into a workspace, where a paid plan keeps it and a free one gives it another
day."
    };
}

const HISTORY_ABOUT: &str = "\
Prints the ledger of the chain the artifact is in, one row per revision: its
number, short hash, time, agent and model, note, and deleted for a revision
whose bytes and note were erased. Any link of the chain reads all of it.
With --json it prints the registry's export, which gruntas verify --file
takes back. It shows what the registry said; gruntas verify is what checks it.";

const VERIFY_ABOUT: &str = "\
Reads the chain's ledger and the bytes of every revision that still stands,
and checks them: each entry commits to the one before it, is signed under a
ledger key this release pins, and its bytes are the ones it signed. It also
refuses a ledger shorter than, or forking from, the highest head this machine
has verified for the chain, which it keeps in gruntas's home.

With --file it does the same for a saved export with no network, without the
bytes. Ledger keys are the ones this release pins; the stand-in registry's only
when --dev or GRUNTAS_API_URL points away from production. Exit codes: 0
verified; 4 refused, with the reason code (bad_signature, head_older, ...)
in the output; 6 the registry or the bytes were unreachable.
";

const PUSH_ABOUT: &str = push_about!();
const PUSH_SHORTCUT_ABOUT: &str = concat!("Upload files.\n\n", push_about!());

#[cfg(feature = "harness")]
const SYNC_ATTACH_ABOUT: &str = "\
Prints the session as stream-json on stdout (its history, then live) and
ends when stdin does, once every command sent is answered. Each line typed on
stdin is a prompt to it, queued while no host is online, except these:

  /approve REQUEST_ID        allow the tool call an approval.requested names
  /allow-session REQUEST_ID  allow it, and calls like it for the session
  /deny REQUEST_ID           refuse it
  /interrupt                 stop the running turn
  /interrupt SESSION_ID      stop one subagent of the session alone, by the
                             subagentSessionId its subagent.started names
  /steer TEXT                add TEXT to the running turn without stopping it
  /model INSTANCE/ID         run the session's next turn on that model, if
                             the host can run it there
  /switch                    take the switch a rate limit offered: the
                             model it names, then the last prompt sent
                             from here again

Any other line starting with / is a prompt as typed; //TEXT sends /TEXT.
Each approval.requested line carries its requestId, and a hint on stderr
names the command that answers it, as one does for a result's switchOffer.";

const CLAIM_ABOUT: &str = "\
Moves an anonymous upload into this key's workspace, spending the claim token
it came back with: gruntas help push.";

const DELETE_ABOUT: &str = "\
Taking an upload down removes the bytes at once and leaves the link reporting
that it was taken down. There is no undo and no confirmation: it is what to
reach for when something was published by accident. A key takes down anything
in its workspace; an upload that is still anonymous is taken down with the
claim token it came back with, passed after the slug.";

/// Your gruntas account, which a model provider is not: that is `gruntas
/// connect`, and the help says so where someone could confuse the two.
macro_rules! login_about {
    ($connect:literal) => {
        concat!(
            "\
Logging in goes through a browser. gruntas login asks the registry to open an
authorization, prints a short code and opens the page that approves it;
approving mints a key and this command collects it, once. Over SSH or with no
display it prints the code and the page instead of opening anything, which is
what --no-browser asks for everywhere else. On CI it is refused outright, since
nothing there can approve it: that is what --token is for, and --token never
opens or waits for anything.

gruntas login is your gruntas account; a model provider (a Claude Code or
Codex account, on a subscription or an API key) is connected with
",
            $connect,
            ".\nA key belongs to one workspace: gruntas help workspaces."
        )
    };
}
#[cfg(feature = "harness")]
const LOGIN_ABOUT: &str = login_about!("gruntas connect");
#[cfg(not(feature = "harness"))]
const LOGIN_ABOUT: &str = login_about!("the full build's\ngruntas connect");

#[cfg(feature = "harness")]
const CONFIG_ABOUT: &str = concat!(
    "Pins a repository, or the machine, to a workspace: gruntas help workspaces.\n",
    "config get <key> prints one key's effective value and its source. config set\n",
    "defaultMode default|unhinged and config set rollover auto|offer|off set the\n",
    "permission mode new sessions start in and what happens at a usage limit, always\n",
    "in the global config. config set steer children|attended|any sets how far an\n",
    "agent may steer other sessions (a prompt to one, a steer, an interrupt, an\n",
    "approval, a model switch, a take): children only sessions it started,\n",
    "attended (the default) any session if it is attended, else only those it\n",
    "started, any every session. A person's own commands always pass. config set\n",
    "decide children|attended|any sets, with the same values, which agents may\n",
    "answer the decisions on this machine's lists, judged as a steer of the list's\n",
    "holder. config set rename children|attended|any sets, with the same values,\n",
    "which agents' changes to your machines' names go through without asking you:\n",
    "children only a session you started, attended (the default) also one you\n",
    "attend, any every agent; any other change becomes a decision you answer.\n",
    "config set join code|link sets how new machines join: code turns lock mode\n",
    "on, so only a code or your ssh adds one, and link lets an approved link add\n",
    "one again. It is set at a terminal only.\n",
    "config set assistant on|off sets whether this machine takes the\n",
    "assistant's answers and plan steps. config set permissions off|deny|allow\n",
    "sets whether a Claude Code permission prompt here waits up to 9 minutes for\n",
    "your phone, which may deny it, or with allow also allow it once with a second\n",
    "Face ID. Each asks for a yes on a terminal, and refuses without one. config\n",
    "set autoUpgrade on|asap|off sets whether this machine keeps itself current:\n",
    "on (the default) takes a release once it is a day old, asap as soon as it\n",
    "is out, and either takes a security fix at once. config set autoUpgradeWindow\n",
    "HH:MM-HH:MM sets the local time the server restarts onto a new release in,\n",
    "03:00-06:00 by default; it may cross midnight. config set start ask|go sets\n",
    "whether a start from a sentence asks first (ask, the default) or goes ahead\n",
    "at once (go). go is set at a terminal only; ask from anywhere."
);
#[cfg(not(feature = "harness"))]
const CONFIG_ABOUT: &str = "Pins a repository, or the machine, to a workspace: gruntas help workspaces.\nconfig get <key> prints one key's effective value and its source.";
#[cfg(feature = "harness")]
const CONFIG_GET_KEYS: &str = "workspace, defaultMode, rollover, steer, decide, rename, assistant, remote, permissions, start, autoUpgrade or autoUpgradeWindow";
#[cfg(not(feature = "harness"))]
const CONFIG_GET_KEYS: &str = "workspace";
#[cfg(feature = "harness")]
const CONFIG_SET_KEYS: &str = "A configuration key: workspace, or defaultMode, rollover, steer, decide, rename, assistant, remote, permissions, start, autoUpgrade and autoUpgradeWindow, which always write the global config; or join, code or link, at a terminal only";
#[cfg(not(feature = "harness"))]
const CONFIG_SET_KEYS: &str = "A configuration key, e.g. workspace";

#[cfg(all(feature = "harness", unix))]
const WORKSPACE_ABOUT: &str = "\
A workspace's people list says who may use its members' shared machines. Admin
devices sign it, and every member's machines check it, so the registry can't
add anyone. You join it once, with a code an admin gives you; that one code
covers every machine and cluster in the workspace. Admins decide who's on it.";

const WORKSPACES_ABOUT: &str = "\
The stored keys, one per workspace. A key belongs to one workspace, and the
credentials file holds one key per workspace: logging in against a second
workspace adds a key rather than replacing the first. Which key a command uses
is decided in order by --workspace, GRUNTAS_WORKSPACE, the repository's
.gruntas/config.json, the global config, and finally whichever key logged in
last. gruntas config set workspace <name> pins a repository to a workspace, so
every command run inside it (by anyone, agent or person) lands there
without saying so. Where the files live: gruntas help environment.";

const BILLING_ABOUT: &str = "\
Opens the dashboard for the workspace the key belongs to: the plan chooser on
Free, the subscription (plan, cancellation, invoices) on Pro or Business.
Only owners and admins manage billing; a member is told who to ask, and it
exits 4. gruntas upgrade is something else: it updates gruntas itself.";

const BUDGET_ABOUT: &str = "\
Checks by what the provider metered: the session's cost and generated tokens
(output and reasoning), its subagents' included. Over a limit it exits 4; a
Claude Code hook blocks only on exit 2, so block on a trip alone:

  gruntas sessions budget \"$ID\" --max-usd 5; [ $? -ne 4 ] || exit 2

any other failure then warns without stopping the agent.";

/// How gruntas finds your machines over Tailscale: `gruntas help tailscale`.
#[cfg(all(feature = "harness", unix))]
pub const TAILSCALE_ABOUT: &str = "\
Read from the registry's synced sessions with this machine's sync keys:
hosting when it holds one now; reachable directly when this machine's
Tailscale finds it online. No tag and no admin console step: a host names
its tailnet node, sealed, in each session it hosts.

Tailscale is read from tailscaled's LocalAPI, which the direct path asks
too. On Linux that is /var/run/tailscale/tailscaled.sock. On macOS gruntas tries
the open-source tailscaled's socket (/var/run/tailscaled.socket or the Linux
path), then the Tailscale app's LocalAPI on 127.0.0.1, whose port and token it
finds in the app's sameuserproof file: the App Store app's group container,
or /Library/Tailscale for the standalone app. To name one yourself:

  GRUNTAS_TAILSCALE_SOCKET=/path/to/tailscaled.sock
  GRUNTAS_TAILSCALE_LOCALAPI=http://127.0.0.1:<port>
    with GRUNTAS_TAILSCALE_LOCALAPI_TOKEN=<token>
  GRUNTAS_TAILSCALE_LOCALAPI=/path/to/sameuserproof-<port>-<token>
    or /Library/Tailscale/sameuserproof-<port>, which holds the token

The socket wins over the LocalAPI. gruntas dials 127.0.0.1 and nowhere else
(localhost is taken as a name for it).";

#[cfg(all(feature = "harness", unix))]
const MACHINES_ABOUT: &str = "\
One row per machine of yours: online or not, its load per core, free memory,
build and agent slots in use, and whether it accepts tasks other machines hand
it. In a clone with an origin, a second list says for each other machine
ready, or the one fix it needs: gruntas server accept on,
run: git clone <origin>, or the account to sign in. --json (the default
when piped) carries the same.

Managing them:

  gruntas machines add               a code for a machine that can't sign in,
                                     valid 10 minutes and once; the code typed
                                     on the new machine is the yes
  gruntas machines add CODE          add the machine showing CODE, typed at a
                                     terminal here
  gruntas machines remove NAME       take one off and rotate your key
  gruntas machines rename M NAME     show it by a name of yours, and say the
                                     handle it answers to; --clear M or
                                     --undo M (once) instead of a name
  gruntas machines alias add M A     another name it answers to; remove
                                     takes one away
  gruntas machines recovery          whether you have a recovery kit; new,
                                     check or discard-old act on it

This machine takes work from the others while its server runs: gruntas
server says whether it does and what is in the way, and gruntas server
install starts it at boot. How it finds them: gruntas help tailscale.";

fn run_flag(usage: &str) -> Flag {
    flag(
        "run",
        STRING,
        format!("{usage}. Its slug, or a link carrying it"),
    )
}

fn upload_flags() -> Vec<Flag> {
    let mut flags = vec![
        run_flag("Attach to an existing run instead of opening one"),
        flag(
            "revises",
            STRING,
            "Push this file as the next revision of an artifact's chain: the chain's head slug, or any link carrying it. Takes exactly one file and an API key; when it is not the head, the refusal names the head",
        ),
        flag(
            "note",
            STRING,
            "With --revises: one line on what changed in this revision. Always write one: it is what the ledger shows",
        ),
        repeatable(
            "caption",
            "What this file shows, recorded on the artifact as krowk.caption and used wherever it is pasted. Repeat to caption several files, in the order they are given",
        ),
        flag(
            "destination",
            STRING,
            "Print what this tool wants pasted into it: the gruntas block for github, linear and the like, the bare link for the ones that unfurl it themselves, like slack. A tool gruntas has not been told about gets the block",
        ),
        flag(
            "private",
            BOOL,
            "Upload where only this workspace can read it. The image still embeds (the byte URL is the capability) but the card opens only for a signed-in member, reads as not found to everyone else, and unfurls nowhere. Needs an API key",
        ),
    ];
    flags.extend(metadata_flags());
    flags
}

fn metadata_flags() -> Vec<Flag> {
    vec![
        flag("pull-request", STRING, "Pull request the work belongs to"),
        repeatable(
            "link",
            "Link this work is about: the issue, the spec, the discussion. An absolute http(s) URL, repeatable up to 20, recorded on the run as krowk.links; label or classify each with --link-title and --link-rel",
        ),
        repeatable(
            "link-title",
            "What to call the --link before it, instead of its URL. One line",
        ),
        repeatable(
            "link-rel",
            format!(
                "What the --link before it is: {}, or a word of your own",
                crate::runctx::LINK_RELS.join(", ")
            ),
        ),
        repeatable(
            "reference",
            "Related identifier that is not a URL, e.g. a ticket key: repeat for more than one. A URL is a --link",
        ),
        flag("session", STRING, "Override the detected agent session ID"),
        flag(
            "title",
            STRING,
            "Title for the work this push belongs to, recorded on the run. What a pasted link says is the artifact's --caption",
        ),
        flag("repo", STRING, "Override the detected repository"),
        flag("commit", STRING, "Override the detected commit"),
        flag("agent", STRING, "Override the detected agent"),
        repeatable(
            "metadata",
            "Extra key=value metadata, repeatable: on push it lands on each artifact, on runs start on the run. Your value wins over a detected one. Metadata is public",
        ),
    ]
}

fn page_flags() -> Vec<Flag> {
    vec![
        with_default(flag("limit", INT, "Rows per page (1–100)"), "50"),
        flag(
            "before",
            STRING,
            "Start after this row: the next of the last page",
        ),
    ]
}

fn login_flags() -> Vec<Flag> {
    vec![
        flag(
            "token",
            STRING,
            "Check and store this key instead of asking the browser: how CI logs in, and it opens nothing. E.g. krowk_sk_...",
        ),
        flag(
            "no-browser",
            BOOL,
            "Print the code and the page instead of opening a browser: the default over SSH, or with no display",
        ),
    ]
}

fn global_flag() -> Flag {
    flag(
        "global",
        BOOL,
        "Write the machine-wide config instead of the repository's",
    )
}

#[cfg(feature = "harness")]
const SUMMARY: &str = "Run your coding agents across every machine and account";
// The lean build has no agent: publishing is all it does, so that is all it
// says it is.
#[cfg(not(feature = "harness"))]
const SUMMARY: &str = "Permalinks for agent output";

pub fn catalog(version: &str) -> Catalog {
    let file = Arg {
        repeated: true,
        ..arg("file", "Path to upload", true)
    };
    #[allow(unused_mut)]
    let mut c = Catalog {
        name: "gruntas",
        version: version.into(),
        summary: SUMMARY,
        commands: vec![
            Command {
                args: vec![file.clone()],
                flags: upload_flags(),
                ..cmd(
                    "push",
                    "gruntas push <file...> [flags]",
                    "Upload files, get a link for each",
                )
            },
            Command {
                subcommands: vec![
                    Command {
                        args: vec![file],
                        flags: upload_flags(),
                        ..cmd(
                            "create",
                            "gruntas artifacts create <file...> [flags]",
                            "Upload files: the long form of gruntas push",
                        )
                    },
                    Command {
                        flags: [
                            page_flags(),
                            vec![run_flag("Narrow it to what one run produced")],
                        ]
                        .concat(),
                        ..cmd(
                            "list",
                            "gruntas artifacts list [flags]",
                            "List artifacts, newest first, of a run or the workspace",
                        )
                    },
                    Command {
                        args: vec![arg("artifact", ARTIFACT_ARG, true)],
                        ..cmd(
                            "show",
                            "gruntas artifacts show <artifact>",
                            "Read one artifact back",
                        )
                    },
                    Command {
                        args: vec![arg("artifact", ARTIFACT_ARG, true)],
                        flags: vec![run_flag(
                            "The run to put it under: required, and it must be one this workspace holds",
                        )],
                        ..cmd(
                            "attach",
                            "gruntas artifacts attach <art> --run <run>",
                            "Put an artifact under a run afterwards",
                        )
                    },
                    Command {
                        args: vec![
                            arg("artifact", ARTIFACT_ARG, true),
                            arg(
                                "claim-token",
                                "The claim token an anonymous upload came back with, when there is no key to authorise the takedown",
                                false,
                            ),
                        ],
                        ..cmd(
                            "delete",
                            "gruntas artifacts delete <art> [token]",
                            "Take an artifact down: immediate, cannot be undone",
                        )
                    },
                    claim_command(
                        "claim",
                        "gruntas artifacts claim <art> <token> [--run]",
                        "The long form of gruntas claim",
                    ),
                ],
                ..cmd(
                    "artifacts",
                    "",
                    "Create, list, show, attach, delete or claim artifacts",
                )
            },
            Command {
                subcommands: vec![
                    Command {
                        flags: metadata_flags(),
                        ..cmd(
                            "start",
                            "gruntas runs start [flags]",
                            "Open a run to group uploads under",
                        )
                    },
                    Command {
                        flags: page_flags(),
                        ..cmd(
                            "list",
                            "gruntas runs list [--limit --before]",
                            "List the workspace's runs, newest first",
                        )
                    },
                    Command {
                        args: vec![arg("run", RUN_ARG, true)],
                        ..cmd(
                            "show",
                            "gruntas runs show <run>",
                            "Read one run back, with its metadata",
                        )
                    },
                    Command {
                        args: vec![arg("run", RUN_ARG, true)],
                        ..cmd("finish", "gruntas runs finish <run>", "Close a run")
                    },
                ],
                ..cmd("runs", "", "Group uploads under a run")
            },
            claim_command(
                "claim",
                "gruntas claim <artifact> <token> [--run]",
                "Keep an anonymous upload past expiry",
            ),
            Command {
                args: vec![arg("artifact", ARTIFACT_ARG, true)],
                ..cmd(
                    "history",
                    "gruntas history <artifact> [--json]",
                    "Read the change ledger of an artifact's revisions",
                )
            },
            Command {
                args: vec![arg("artifact", ARTIFACT_ARG, false)],
                flags: vec![flag(
                    "file",
                    STRING,
                    "A ledger export saved by gruntas history --json to verify with no network: the signatures, the chain and the heads seen, not the bytes",
                )],
                ..cmd(
                    "verify",
                    "gruntas verify <artifact> | --file <ledger.json>",
                    "Verify an artifact's revision ledger and its bytes",
                )
            },
            Command {
                flags: login_flags(),
                ..cmd(
                    "login",
                    "gruntas login [--token <token>] [--no-browser]",
                    "Sign in to your gruntas account",
                )
            },
            cmd("logout", "gruntas logout", "Remove this machine's key"),
            cmd("whoami", "gruntas whoami", "Show the key and its workspace"),
            Command {
                flags: vec![flag(
                    "no-browser",
                    BOOL,
                    "Print the page instead of opening a browser: the default over SSH, or with no display",
                )],
                ..cmd(
                    "billing",
                    "gruntas billing [--no-browser]",
                    "Choose or manage the workspace's plan",
                )
            },
            Command {
                subcommands: vec![
                    Command {
                        flags: login_flags(),
                        ..cmd(
                            "login",
                            "gruntas auth login [--token <token>] [--no-browser]",
                            "The long form of gruntas login",
                        )
                    },
                    cmd(
                        "logout",
                        "gruntas auth logout",
                        "The long form of gruntas logout",
                    ),
                    Command {
                        no_json: true,
                        ..cmd("token", "gruntas auth token", "Print the stored token")
                    },
                    cmd(
                        "verify",
                        "gruntas auth verify",
                        "The long form of gruntas whoami",
                    ),
                ],
                ..cmd("auth", "", "Long forms of login, logout and whoami")
            },
            Command {
                subcommands: vec![
                    cmd(
                        "list",
                        "gruntas workspaces [list]",
                        "List the stored keys, and the one in use here",
                    ),
                    Command {
                        args: vec![arg(
                            "workspace",
                            "A workspace gruntas workspaces lists, e.g. ws_9hj3kd8a: a person at a terminal may omit it and pick from a list instead",
                            true,
                        )],
                        ..cmd(
                            "use",
                            "gruntas workspaces use <workspace>",
                            "Make a stored key the machine-wide default",
                        )
                    },
                ],
                ..cmd("workspaces", "", "Switch between stored keys")
            },
            Command {
                subcommands: vec![
                    cmd(
                        "show",
                        "gruntas config show",
                        "The effective config, and which layer set each value",
                    ),
                    Command {
                        args: vec![arg("key", CONFIG_GET_KEYS, true)],
                        ..cmd(
                            "get",
                            "gruntas config get <key>",
                            "One key's effective value and where it comes from",
                        )
                    },
                    Command {
                        args: vec![
                            arg("key", CONFIG_SET_KEYS, true),
                            arg(
                                "value",
                                "What to set it to, e.g. ws_9hj3kd8a: for workspace, a person at a terminal may omit it and pick from the stored keys instead",
                                true,
                            ),
                        ],
                        flags: vec![global_flag()],
                        ..cmd(
                            "set",
                            "gruntas config set <key> <value> [--global]",
                            "Write one value into the repo config, or the global one",
                        )
                    },
                    Command {
                        args: vec![arg("key", "A configuration key, e.g. workspace", true)],
                        flags: vec![global_flag()],
                        ..cmd(
                            "unset",
                            "gruntas config unset <key> [--global]",
                            "Remove one value from the repo config, or the global one",
                        )
                    },
                ],
                ..cmd("config", "", "Show or set configuration")
            },
            #[cfg(feature = "harness")]
            Command {
                flags: vec![
                    flag(
                        "fix",
                        BOOL,
                        "Repair this machine's server: restart it, register it again, re-arm its announcing",
                    ),
                    flag("detail", BOOL, "Every check, with its fix"),
                ],
                ..cmd(
                    "doctor",
                    "gruntas doctor [--fix] [--detail]",
                    "Check this machine's setup",
                )
            },
            #[cfg(not(feature = "harness"))]
            Command {
                flags: vec![flag("detail", BOOL, "Every check, with its fix")],
                ..cmd(
                    "doctor",
                    "gruntas doctor [--detail]",
                    "Check this machine's setup",
                )
            },
            #[cfg(feature = "harness")]
            Command {
                args: vec![arg(
                    "status|remove",
                    "status: each harness's plugin, the server and the account, as current or missing; remove: take away what setup installed",
                    false,
                )],
                flags: vec![
                    flag(
                        "code",
                        BOOL,
                        "Join your other machines with a code one of them shows, not by a link",
                    ),
                    flag(
                        "code-stdin",
                        BOOL,
                        "Join your other machines with the code one of them shows, read as one line on stdin: never an argument. An agent asks the person for it",
                    ),
                    flag(
                        "show-code",
                        BOOL,
                        "Join your other machines with a code this machine shows, typed on one of them: gruntas machines add <code>",
                    ),
                    flag(
                        "no-plugins",
                        BOOL,
                        "Leave the harnesses' plugins as they are: no gruntas plugin is added",
                    ),
                    flag(
                        "dry-run",
                        BOOL,
                        "Show what setup would change, as gruntas setup status does, and change nothing",
                    ),
                ],
                ..cmd(
                    "setup",
                    "gruntas setup [status|remove] [--dry-run] [--no-plugins]",
                    "Set this machine up, or say where setup stands",
                )
            },
            #[cfg(feature = "harness")]
            Command {
                flags: vec![
                    flag(
                        "stdio",
                        BOOL,
                        "Enrol over stdin and stdout, as gruntas machines add <host> runs it",
                    ),
                    flag(
                        "force",
                        BOOL,
                        "Move a removed machine's keys aside and enrol with new ones",
                    ),
                ],
                ..cmd(
                    "enrol",
                    "gruntas enrol --stdio",
                    "The new machine's side of gruntas machines add <host>",
                )
            },
            Command {
                flags: vec![
                    flag(
                        "harness",
                        STRING,
                        "Only sessions from this harness, e.g. claude",
                    ),
                    flag(
                        "worktree",
                        STRING,
                        "Only sessions in this worktree, by path",
                    ),
                    flag(
                        "project",
                        STRING,
                        "Only this project's sessions, from every worktree of its repository: its name (gruntas), origin (github.com/trip1/gruntas), trailing path (trip1/gruntas), or . for the one you're in",
                    ),
                    with_default(
                        flag("limit", INT, "List at most this many sessions (default 50)"),
                        "50",
                    ),
                    flag("all", BOOL, "List every session, ignoring --limit"),
                ],
                subcommands: vec![
                    Command {
                        args: vec![arg(
                            "id",
                            "The session id, an unambiguous id prefix of at least 8 chars, or a foreign session id",
                            true,
                        )],
                        flags: vec![flag(
                            "thinking",
                            BOOL,
                            "Show full thinking parts instead of one line each",
                        )],
                        ..cmd(
                            "show",
                            "gruntas sessions show <id> [--thinking]",
                            "Read one session back: its turns, messages and parts",
                        )
                    },
                    Command {
                        flags: vec![
                            flag(
                                "from",
                                STRING,
                                "Which transcripts to read: claude, cursor, opencode, ledger (provider usage ledgers), or all. Required",
                            ),
                            flag(
                                "dry-run",
                                BOOL,
                                "Count what would be imported and write nothing",
                            ),
                            with_default(
                                flag(
                                    "limit",
                                    INT,
                                    "Read at most this many transcripts per source (0 is all)",
                                ),
                                "0",
                            ),
                        ],
                        ..cmd(
                            "import",
                            "gruntas sessions import --from <provider|all> [--dry-run] [--limit N]",
                            "Import this machine's agent transcripts",
                        )
                    },
                    Command {
                        flags: vec![flag(
                            "yes",
                            BOOL,
                            "Delete without asking: required when nobody is at a terminal to confirm",
                        )],
                        ..cmd(
                            "rebuild",
                            "gruntas sessions rebuild [--yes]",
                            "Delete the local store and re-import every transcript",
                        )
                    },
                    Command {
                        args: vec![arg(
                            "id",
                            "The session id, an unambiguous id prefix of at least 8 chars, or a foreign session id",
                            true,
                        )],
                        flags: vec![
                            flag(
                                "max-usd",
                                STRING,
                                "Trip when the session's metered cost is over this many dollars",
                            ),
                            flag(
                                "max-tokens",
                                STRING,
                                "Trip when the session's generated tokens (output and reasoning: the session's and its subagents') are over this many",
                            ),
                        ],
                        ..cmd(
                            "budget",
                            "gruntas sessions budget <id> [--max-usd N] [--max-tokens N]",
                            "Check a session against a spend limit",
                        )
                    },
                    Command {
                        hidden: true,
                        flags: vec![flag(
                            "no-network",
                            BOOL,
                            "Skip the models.dev price refresh",
                        )],
                        ..cmd(
                            "sync",
                            "gruntas sessions sync [--no-network]",
                            "Import what changed since last import, refresh prices",
                        )
                    },
                ],
                ..cmd(
                    "sessions",
                    "gruntas sessions [--harness <name>] [--worktree <path>] [--limit N] [--all]",
                    "List and read agent sessions on this machine",
                )
            },
            Command {
                subcommands: vec![cmd(
                    "refresh",
                    "gruntas pricing refresh",
                    "Refresh the models.dev price cache",
                )],
                ..cmd("pricing", "", "Refresh model prices")
            },
            Command {
                subcommands: vec![Command {
                    hidden: true,
                    args: vec![
                        arg("into", "The directory of the binaries to replace", true),
                        arg("by", "Who is installing: installer or machinesAdd", true),
                        arg("version", "The release version being installed", true),
                    ],
                    ..cmd(
                        "place",
                        "gruntas upgrade place <into> <by> <version>",
                        "Install the binaries beside this one into <into>",
                    )
                }],
                ..cmd("upgrade", "gruntas upgrade", "Upgrade gruntas")
            },
            Command {
                args: vec![arg(
                    "command",
                    "The command or topic to describe, e.g. artifacts attach or exit-codes",
                    false,
                )],
                flags: vec![flag("all", BOOL, "List every command and subcommand")],
                ..cmd(
                    "help",
                    "gruntas help [command|topic] [--all]",
                    "This, a command's help, or a topic",
                )
            },
        ],
        global_flags: global_flags(),
        environment: vec![
            EnvVar {
                name: "GRUNTAS_TOKEN",
                usage: "API token: wins over the credentials file",
                default: "",
            },
            EnvVar {
                name: "GRUNTAS_WORKSPACE",
                usage: "Workspace whose stored key to use, as if by --workspace: outranks the config files, loses to the flag",
                default: "",
            },
            EnvVar {
                name: "GRUNTAS_API_URL",
                usage: "API base URL",
                default: gruntas_api::DEFAULT_BASE_URL,
            },
            EnvVar {
                name: "GRUNTAS_DEV",
                usage: "1/true/yes/on: same as --dev",
                default: "",
            },
            EnvVar {
                name: "GRUNTAS_AGENT",
                usage: "Agent name to report",
                default: "",
            },
            EnvVar {
                name: "GRUNTAS_NO_UPDATE_CHECK",
                usage: "1/true/yes/on: never check for or mention new releases",
                default: "",
            },
            EnvVar {
                name: "GRUNTAS_HOME",
                usage: "Where gruntas keeps its files, an absolute path",
                default: "~/.gruntas",
            },
            EnvVar {
                name: "NO_COLOR",
                usage: "Set to anything: no colour, even on a terminal (no-color.org); TERM=dumb does the same",
                default: "",
            },
        ],
    };
    #[cfg(feature = "harness")]
    c.commands.extend(connect_commands());
    #[cfg(feature = "harness")]
    c.commands.push(providers_command());
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(server_command());
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(host_command());
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(relay_command());
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(pi_command());
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(Command {
        subcommands: machines_subcommands(),
        ..cmd("machines", "", "Your machines, and what each can take")
    });
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(Command {
        subcommands: vec![
            Command { args: vec![arg("email", "Their email, or a member's name: a new email is invited to the workspace first", true)], ..cmd("invite", "gruntas workspace invite <email | person>", "Give someone a code to join the people list (admins)") },
            cmd("join", "gruntas workspace join [--workspace <id>]", "Join the people list with an admin's code"),
            cmd("people", "gruntas workspace [people]", "Members, admins, and who hasn't joined yet"),
            Command {
                args: vec![arg("person", "Their name as gruntas workspace people shows it, or their user id", true), arg("on|off", "Make them an admin, or not", true)],
                ..cmd("admin", "gruntas workspace admin <person> on|off", "Make or unmake an admin (the owner)")
            },
            Command { args: vec![arg("--here", "This repo, on this machine", true), arg("workspace", "The workspace; the key's when left out", false)], ..cmd("use", "gruntas workspace use --here [<workspace>]", "This repo's workspace on this machine") },
        ],
        ..cmd("workspace", "", "Who's on your workspace's people list, and joining it")
    });
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(cmd(
        "hosts",
        "gruntas hosts",
        "The same as gruntas machines",
    ));
    #[cfg(feature = "harness")]
    c.commands.push(cmd(
        "budget",
        "gruntas budget",
        "What teammates spent on this machine's shared keys",
    ));
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(cluster_command());
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(project_command());
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(cmd(
        "projects",
        "gruntas projects",
        "Every project, all your machines: agents, lists, decisions",
    ));
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(Command {
        subcommands: vec![Command {
            args: vec![
                arg("instance", "The instance, e.g. work-api", true),
                arg("state", "on or off", true),
            ],
            ..cmd(
                "share",
                "gruntas instance share <instance> on|off",
                "Let teammates' tasks use an API-key account, or not",
            )
        }],
        ..cmd("instance", "", "One instance's settings")
    });
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(run_command());
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(cmd(
        "t3",
        "gruntas t3",
        "Write T3 Code a launcher per Claude Code and Codex account",
    ));
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(Command {
        args: vec![arg(
            "project",
            "Only this project, e.g. github.com/acme/app; inside a repo, its project when left out",
            false,
        )],
        flags: vec![
            flag("all", BOOL, "Every project, even inside a repo"),
            flag(
                "watch",
                BOOL,
                "The same screen, drawn again every 2 seconds, until Ctrl-C",
            ),
            flag("detail", BOOL, "Every row, with its machine"),
        ],
        ..cmd(
            "status",
            "gruntas status [project] [--all] [--detail] [--watch]",
            "Every agent on your machines, sorted by what needs you",
        )
    });
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(Command {
        args: vec![arg(
            "target",
            "A machine (by name, or 8+ characters of its id) or a session id",
            true,
        )],
        ..cmd(
            "ping",
            "gruntas ping <machine|session>",
            "Ask a machine, or a session's machine, whether it is alive",
        )
    });
    #[cfg(feature = "harness")]
    c.commands.push(Command {
        args: vec![arg("level", "off (ping), answer (+ lists, decide), steer (+ message, interrupt, talking to Gruntas; the default) or full (+ read, changes, ledger); none prints it", false)],
        ..cmd("remote", "gruntas remote [off|answer|steer|full]", "How much a phone or a browser may do here")
    });
    #[cfg(feature = "harness")]
    c.commands.push(cmd(
        "telegram",
        "gruntas telegram",
        "Pair your phone from Telegram: a QR, then a code",
    ));
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(Command {
        args: vec![
            arg(
                "decision",
                "The decision's id, as gruntas_decisions lists it",
                true,
            ),
            arg(
                "answer",
                "An option's id (a to f), or your answer in words",
                true,
            ),
        ],
        flags: vec![flag(
            "brief",
            STRING,
            "A brief's id: answer its decisions in order, an option or - (skip) each",
        )],
        ..cmd(
            "decide",
            "gruntas decide <decision> <option|text> | --brief <id> <option|-…>",
            "Answer one of this machine's decisions, or a brief's",
        )
    });
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(Command {
        args: vec![arg("project", "Only this project, e.g. github.com/acme/app; inside a repo, its project when left out or -", false), arg("list", "One list's tasks, by its key", false), arg("page", "Where the last one said the rest starts", false)],
        flags: vec![flag("all", BOOL, "Every project's lists, even inside a repo")],
        ..cmd("lists", "gruntas lists [project] [list] [page] [--all]", "Every machine's agent lists: progress and open decisions")
    });
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(assistant_command());
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(rules_command());
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(Command {
        flags: vec![flag("refresh", BOOL, "Ask the assistant for a new brief")],
        ..cmd(
            "brief",
            "gruntas brief [--refresh]",
            "Gruntas's latest brief: what changed and what waits on you",
        )
    });
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(Command {
        args: vec![arg(
            "text",
            "What matters now, in your words; \"\" clears it",
            false,
        )],
        ..cmd(
            "focus",
            "gruntas focus [\"<text>\"]",
            "What Gruntas should keep in mind: your focus",
        )
    });
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(Command {
        args: vec![arg("plan", "The plan's id, as Gruntas gave it", true)],
        ..cmd(
            "ok",
            "gruntas ok <plan>",
            "Approve a plan Gruntas proposed, on a terminal",
        )
    });
    #[cfg(feature = "harness")]
    c.commands.push(sync_command());
    #[cfg(feature = "harness")]
    c.commands.push(devices_command());
    #[cfg(feature = "harness")]
    c.commands.push(mcp_command());
    #[cfg(feature = "harness")]
    c.commands.push(trust_command());
    #[cfg(feature = "harness")]
    c.commands.push(worktrees_command());
    #[cfg(all(feature = "harness", unix))]
    c.commands.push(backlog_command());
    #[cfg(all(feature = "harness", unix))]
    if let Some(sessions) = c.commands.iter_mut().find(|c| c.name == "sessions") {
        sessions.subcommands.extend(vintage_commands());
        // What a person does to a session (start, stop, message, follow,
        // take) leads its help, before reading and keeping them (Direction).
        sessions.subcommands.splice(0..0, machine_commands());
    }
    for cmd in &mut c.commands {
        cmd.hidden = ALL_ONLY.contains(&cmd.name.as_str());
    }
    super::briefs::apply(&mut c);
    c
}

/// `gruntas sessions attach`, `take`, `new`, `stop` and `message`: a
/// session on any of your machines, named by its words or its id
/// (Direction, D11), by the same code as the `gruntas sync` forms they
/// replace; `new`, `stop` and `message` through Direction's action.
#[cfg(all(feature = "harness", unix))]
fn machine_commands() -> Vec<Command> {
    let named = |required| {
        vec![arg(
            "words",
            "The session, by words of its title (the checkout one), or its id",
            required,
        )]
    };
    let session = || {
        flag(
            "session",
            STRING,
            "Which session, by words of its title, when more than one fits",
        )
    };
    let yes = |what| flag("yes", BOOL, what);
    vec![
        Command {
            args: named(true),
            flags: vec![session()],
            ..cmd(
                "attach",
                "gruntas sessions attach <words>",
                "Follow a session on any machine, live",
            )
        },
        Command {
            args: named(true),
            flags: vec![
                session(),
                flag(
                    "from-log",
                    BOOL,
                    "Continue a session whose host is asleep here, from its synced log and pushed commits; its uncommitted work stays on that machine",
                ),
            ],
            ..cmd(
                "take",
                "gruntas sessions take <words>",
                "Move a live session here, uncommitted work and all",
            )
        },
        Command {
            args: vec![arg(
                "sentence",
                "What the session should do, in your words, at most 16 KiB sealed",
                true,
            )],
            flags: vec![
                flag(
                    "project",
                    STRING,
                    "The project it is for, by its name, when gruntas asks Where?",
                ),
                yes("Start it without asking first"),
                flag(
                    "wait",
                    BOOL,
                    "Answer once its first turn has, with what it said",
                ),
                flag(
                    "on",
                    STRING,
                    "The machine to start it on: its name, or 8+ hex characters of its device id (gruntas machines lists them); or cluster:<name> (cluster:<workspace>/<name>) for a cluster's machine, run from this working tree",
                ),
                flag(
                    "cwd",
                    STRING,
                    "With --on: the directory there to start it in, one that machine offers (gruntas machines); none with --on cluster:",
                ),
                flag(
                    "model",
                    STRING,
                    "With --on: <instance>/<model>, an instance that machine has ready; its first ready instance's first model when absent",
                ),
            ],
            ..cmd(
                "new",
                "gruntas sessions new <sentence> [--project NAME] [--yes] [--wait]",
                "Start a session from a sentence, in the right project",
            )
        },
        Command {
            args: named(false),
            flags: vec![
                flag(
                    "all",
                    BOOL,
                    "Every session gruntas started, leaving yours running",
                ),
                yes("Stop them without asking"),
                session(),
            ],
            ..cmd(
                "stop",
                "gruntas sessions stop [<words>] [--all]",
                "Stop a session, or the one you last named, keeping its work",
            )
        },
        Command {
            args: vec![
                arg(
                    "words",
                    "The session, by words of its title, or its id",
                    true,
                ),
                arg("text", "What to tell it", true),
            ],
            flags: vec![session()],
            ..cmd(
                "message",
                "gruntas sessions message <words> <text>",
                "Tell a running session something",
            )
        },
    ]
}

/// `gruntas sessions archive`, `restore`, `vintage`, `pin` and `unpin`: native sessions
/// leaving the machine as weekly vintages, and coming back (R-VINT-1..4).
#[cfg(all(feature = "harness", unix))]
fn vintage_commands() -> Vec<Command> {
    let id = || {
        vec![arg(
            "id",
            "The session id, an unambiguous id prefix of at least 8 chars",
            true,
        )]
    };
    vec![
        Command {
            flags: vec![
                flag(
                    "older-than",
                    STRING,
                    "Idle cut-off in days (default 14, or GRUNTAS_ARCHIVE_AFTER_DAYS)",
                ),
                flag(
                    "weekly",
                    BOOL,
                    "Run only a week after the last run: the weekly job",
                ),
            ],
            ..cmd(
                "archive",
                "gruntas sessions archive [--older-than DAYS] [--weekly]",
                "Move idle sessions into encrypted weekly vintages",
            )
        },
        Command {
            args: id(),
            flags: vec![flag(
                "from",
                STRING,
                "The vintage of its week to restore it from (see gruntas sessions vintage <id>)",
            )],
            ..cmd(
                "restore",
                "gruntas sessions restore <id> [--from VINTAGE]",
                "Bring an archived session back from its vintage",
            )
        },
        Command {
            args: vec![arg(
                "id",
                "An archived session's id, or an ISO week like 2026-W40; every week when absent",
                false,
            )],
            ..cmd(
                "vintage",
                "gruntas sessions vintage [<id>|<week>]",
                "List a week's vintages, replaced ones included",
            )
        },
        Command {
            args: id(),
            ..cmd(
                "pin",
                "gruntas sessions pin <id>",
                "Never archive this session",
            )
        },
        Command {
            args: id(),
            ..cmd(
                "unpin",
                "gruntas sessions unpin <id>",
                "Let a pinned session be archived again",
            )
        },
    ]
}

/// `gruntas sync`: this machine's end-to-end keys (R-E2E-3, R-E2E-4).
#[cfg(feature = "harness")]
fn sync_command() -> Command {
    Command {
        subcommands: vec![
            Command {
                flags: vec![
                    flag(
                        "save",
                        STRING,
                        "Write the recovery kit to this file (0600) instead of showing it",
                    ),
                    flag(
                        "start-over",
                        BOOL,
                        "Replace your device list; this device's sessions come along",
                    ),
                    flag(
                        "name",
                        STRING,
                        "What your device list calls this machine; its host name when absent (also GRUNTAS_DEVICE_NAME)",
                    ),
                ],
                ..cmd(
                    "init",
                    "gruntas sync init [--save FILE] [--start-over]",
                    "Set up sync: this machine, your user key and a recovery kit",
                )
            },
            Command {
                flags: vec![flag(
                    "name",
                    STRING,
                    "What your device list calls this machine; its host name when absent (also GRUNTAS_DEVICE_NAME)",
                )],
                ..cmd(
                    "recover",
                    "gruntas sync recover",
                    "Back in from the kit's 12 words, on a new machine",
                )
            },
            cmd(
                "status",
                "gruntas sync status",
                "Your list of machines, recovery kit and auto-sync, checked",
            ),
            Command {
                subcommands: vec![
                    Command {
                        flags: vec![flag(
                            "save",
                            STRING,
                            "Write the new kit to this file (0600) instead of showing it",
                        )],
                        ..cmd(
                            "new",
                            "gruntas sync recovery new [--save FILE]",
                            "Make a new recovery kit",
                        )
                    },
                    cmd(
                        "check",
                        "gruntas sync recovery check",
                        "Test the kit's words against your device list, locally",
                    ),
                    cmd(
                        "discard-old",
                        "gruntas sync recovery discard-old",
                        "Drop the old keys a start-over kept aside",
                    ),
                ],
                ..cmd(
                    "recovery",
                    "gruntas sync recovery new|check|discard-old",
                    "Your recovery kit: make a new one, or test its words",
                )
            },
            Command {
                flags: vec![
                    flag(
                        "name",
                        STRING,
                        "What the workspace's device list calls this machine; its host name when absent (also GRUNTAS_DEVICE_NAME)",
                    ),
                    flag(
                        "show-code",
                        BOOL,
                        "Show a code of this machine's instead, typed on one of yours: gruntas machines add <code>",
                    ),
                ],
                ..cmd(
                    "join",
                    "gruntas sync join",
                    "Add this machine by the code gruntas machines add shows",
                )
            },
            #[cfg(unix)]
            Command {
                hidden: true,
                ..cmd(
                    "sessions",
                    "gruntas sync sessions",
                    "The synced sessions this machine can open",
                )
            },
            #[cfg(unix)]
            cmd(
                "host",
                "gruntas sync host SESSION",
                "Run a session here and sync it until interrupted",
            ),
            #[cfg(unix)]
            Command {
                hidden: true,
                ..cmd(
                    "attach",
                    "gruntas sync attach SESSION",
                    "Follow a synced session as stream-json",
                )
            },
            #[cfg(unix)]
            Command {
                hidden: true,
                flags: vec![flag(
                    "from-log",
                    BOOL,
                    "Continue a session whose host is asleep here, from its synced log and pushed commits; its uncommitted work stays on that machine",
                )],
                ..cmd(
                    "take",
                    "gruntas sync take SESSION",
                    "Move a live session here, uncommitted work and all",
                )
            },
            #[cfg(unix)]
            Command {
                hidden: true,
                args: vec![arg(
                    "prompt",
                    "The session's first prompt; it seals to at most 16 KiB",
                    true,
                )],
                flags: vec![
                    flag(
                        "host",
                        STRING,
                        "The machine to start it on: its name on your device list, or 8+ hex characters of its device id (gruntas machines lists them)",
                    ),
                    flag(
                        "cwd",
                        STRING,
                        "The directory there to start it in, one that machine offers (gruntas machines)",
                    ),
                    flag(
                        "model",
                        STRING,
                        "<instance>/<model>, an instance that machine has ready; its first ready instance's first model when absent",
                    ),
                ],
                ..cmd(
                    "new",
                    "gruntas sync new --host NAME --cwd DIR [--model INSTANCE/ID] PROMPT",
                    "Start a session on another machine of yours and follow it",
                )
            },
        ],
        ..cmd(
            "sync",
            "",
            "Sync sessions between your machines, end-to-end encrypted",
        )
    }
}

/// `gruntas pi`: plumbing for pi's `@gruntas/pi` loader, which runs the
/// extension this gruntas carries.
#[cfg(all(feature = "harness", unix))]
fn pi_command() -> Command {
    Command {
        subcommands: vec![cmd(
            "extension",
            "gruntas pi extension [--json]",
            "Write out the pi extension this gruntas carries",
        )],
        ..cmd(
            "pi",
            "",
            "The gruntas extension for pi, as this gruntas carries it",
        )
    }
}

/// `gruntas relay`: the reference relay (R-RELAY-1), the contract of Canon's
/// engineering/relay.md in Rust — the hermetic stand-in and a self-hosting
/// path.
#[cfg(all(feature = "harness", unix))]
fn relay_command() -> Command {
    Command {
        subcommands: vec![Command {
            flags: vec![
                flag(
                    "addr",
                    STRING,
                    "Where to listen; loopback unless you name another address (default 127.0.0.1:7790)",
                ),
                flag(
                    "ticket-keys",
                    STRING,
                    "The JSON file of the registry's ticket-signing public keys (relay.md → Tickets)",
                ),
                flag(
                    "origin",
                    STRING,
                    "The origin devices dial and sign, as ws://host:port or wss://host; ws:// and the request's Host when absent",
                ),
                flag(
                    "state",
                    STRING,
                    "The directory each channel's fence is kept in across restarts; required off loopback",
                ),
            ],
            ..cmd(
                "serve",
                "gruntas relay serve --ticket-keys FILE [--addr HOST:PORT] [--origin URL] [--state DIR]",
                "Carry sealed sessions between their host and viewers",
            )
        }],
        ..cmd(
            "relay",
            "",
            "The relay other devices reach a session through",
        )
    }
}

/// `gruntas run`: the stock Claude Code, Codex or pi on one of your accounts
/// (Launcher). Its other words are the harness's, read by `launcher.rs`
/// rather than the flag parser.
#[cfg(all(feature = "harness", unix))]
fn run_command() -> Command {
    Command {
        args: vec![
            arg("harness", "claude, codex or pi", true),
            Arg {
                repeated: true,
                ..arg(
                    "args",
                    "The harness's own arguments, passed through as typed; any after a -- too",
                    false,
                )
            },
        ],
        flags: vec![
            flag(
                "account",
                STRING,
                "The account: its name (work for claude:work), or auto for the one with the most headroom (default: the one plain claude or codex in your shell uses). For pi, the Claude Code account its turns start on (default: the one pi used last)",
            ),
            flag(
                "unattended",
                STRING,
                "Start a background session on this task instead of taking the terminal; claude and codex only",
            ),
            flag(
                "no-sandbox",
                BOOL,
                "Run without the sandbox that keeps the session out of the gruntas home, this once; attended only. pi has no sandbox and gruntas adds none, so for pi this changes nothing: isolate pi with a container or one of pi's sandbox extensions",
            ),
            flag(
                "no-plugin",
                BOOL,
                "Start Claude Code without the gruntas plugin and hooks, so it never registers as a session; its arguments, stdin and stdout pass through, so a program can run it as its Claude Code (the Agent SDK's executable). Attended claude only",
            ),
            flag(
                "passthrough",
                BOOL,
                "For an app that drives the harness itself (T3 Code): its arguments, stdin, stdout, stderr and exit code pass through, nothing of gruntas's on stdout, no rollover; an account not signed in fails with one line",
            ),
        ],
        ..cmd(
            "run",
            "gruntas run <claude|codex|pi> [--account NAME] [--unattended TASK] [--no-plugin] [--passthrough] [args...]",
            "Start Claude Code, Codex or pi on one of your accounts",
        )
    }
}

/// `gruntas devices`: the machines that sync the workspace (R-E2E-3).
#[cfg(feature = "harness")]
fn devices_command() -> Command {
    Command {
        subcommands: vec![
            cmd(
                "list",
                "gruntas devices list",
                "The signed list of your machines and clients",
            ),
            cmd(
                "add",
                "gruntas devices add",
                "Show a code that adds a new machine to your devices",
            ),
            cmd(
                "remove",
                "gruntas devices remove NAME",
                "Take a device off your list and rotate your key",
            ),
        ],
        ..cmd(
            "devices",
            "",
            "The machines that sync this workspace's sessions",
        )
    }
}

/// `gruntas assistant`: turning the assistant on, off and moving it, on a
/// terminal (the assistant's D13).
#[cfg(all(feature = "harness", unix))]
fn assistant_command() -> Command {
    let include = repeatable(
        "include",
        "A machine the assistant may act on though its steer setting is children, or unknown: repeat for more than one",
    );
    let harness = flag(
        "harness",
        STRING,
        "The harness its runs use, claude, codex or pi (default: the account's own); Claude Code and pi on a Claude Code account run the assistant, Codex is refused",
    );
    Command {
        subcommands: vec![
            Command {
                flags: vec![
                    flag(
                        "host",
                        STRING,
                        "The machine the assistant runs on (default: this one)",
                    ),
                    flag(
                        "account",
                        STRING,
                        "The launcher's account its runs use, such as claude:work (default: the last one designated)",
                    ),
                    flag(
                        "brief",
                        STRING,
                        "When the brief is due, HH:MM in that machine's local time (default: 08:30)",
                    ),
                    flag(
                        "wrap",
                        STRING,
                        "When the evening wrap is due, HH:MM in that machine's local time, or off (default: off)",
                    ),
                    harness.clone(),
                    include.clone(),
                ],
                ..cmd(
                    "on",
                    "gruntas assistant on [--host <machine>] [--account <account>] [--brief HH:MM] [--wrap HH:MM|off]",
                    "Turn the assistant on, or renew its lease",
                )
            },
            cmd(
                "off",
                "gruntas assistant off",
                "Turn the assistant off, from any of your machines",
            ),
            Command {
                args: vec![arg(
                    "machine",
                    "The machine to move it to, by name or 8+ characters of its id",
                    true,
                )],
                flags: vec![
                    flag(
                        "account",
                        STRING,
                        "The launcher's account its runs use there (default: the one it uses now)",
                    ),
                    harness,
                    include,
                ],
                ..cmd(
                    "move",
                    "gruntas assistant move <machine>",
                    "Move the assistant to another machine",
                )
            },
            cmd(
                "resume",
                "gruntas assistant resume",
                "Lift a daily cap's pause on the assistant's runs",
            ),
            Command {
                args: vec![arg(
                    "words",
                    "What to ask: brief me, an intent, or a question about what Gruntas did",
                    true,
                )],
                ..cmd(
                    "ask",
                    "gruntas assistant ask <words…>",
                    "Ask Gruntas, as /gruntas <words> in Claude Code does",
                )
            },
        ],
        ..cmd(
            "assistant",
            "gruntas assistant",
            "The assistant: its machine, account, mode, lease and pause",
        )
    }
}

/// `gruntas rules`: the assistant's standing answers, accepted and deleted
/// on a terminal (the assistant's D8).
#[cfg(all(feature = "harness", unix))]
fn rules_command() -> Command {
    Command {
        subcommands: vec![
            Command {
                args: vec![
                    arg(
                        "proposal",
                        "The proposal's id, as gruntas rules lists it",
                        true,
                    ),
                    arg(
                        "list",
                        "A list's key, to answer only that list's decisions",
                        false,
                    ),
                ],
                ..cmd(
                    "accept",
                    "gruntas rules accept <proposal> [list]",
                    "Accept a rule Gruntas proposed",
                )
            },
            Command {
                args: vec![arg(
                    "rule",
                    "The rule's id, as gruntas rules lists it",
                    true,
                )],
                ..cmd("delete", "gruntas rules delete <rule>", "Delete a rule")
            },
        ],
        ..cmd(
            "rules",
            "gruntas rules",
            "Your rules and Gruntas's proposals, with what each answers",
        )
    }
}

/// `gruntas worktrees`: the git worktrees gruntas made for agents (worktrees
/// WT9).
#[cfg(feature = "harness")]
fn worktrees_command() -> Command {
    Command {
        subcommands: vec![
            cmd(
                "list",
                "gruntas worktrees list",
                "Each one: branch, commits ahead, changes, session, age",
            ),
            Command {
                flags: vec![flag(
                    "from",
                    STRING,
                    "The commit or ref to start from, such as origin/main (default: this checkout's files as they are)",
                )],
                ..cmd(
                    "add",
                    "gruntas worktrees add [--from REF]",
                    "Make one for an agent to work in, and print its directory",
                )
            },
            Command {
                args: vec![arg(
                    "worktree",
                    "Its 8 hex digits, its branch gruntas/<hex>, or its directory",
                    true,
                )],
                flags: vec![flag(
                    "force",
                    BOOL,
                    "Remove it though it has changes; uncommitted ones are saved as refs/gruntas/snapshots/<hex>",
                )],
                ..cmd(
                    "remove",
                    "gruntas worktrees remove <hex|path> [--force]",
                    "Remove one, keeping its branch, unless its session runs",
                )
            },
            Command {
                args: vec![arg(
                    "worktree",
                    "Its 8 hex digits, its branch gruntas/<hex>, or its directory",
                    true,
                )],
                flags: vec![flag(
                    "to",
                    STRING,
                    "The checkout its changes go to (default: the repository's main checkout)",
                )],
                ..cmd(
                    "apply",
                    "gruntas worktrees apply <hex|path> [--to DIR]",
                    "Bring one's changes into a checkout, uncommitted",
                )
            },
            cmd(
                "prune",
                "gruntas worktrees prune",
                "Clear what deleted worktrees left, and old snapshots",
            ),
        ],
        ..cmd(
            "worktrees",
            "",
            "The worktrees gruntas made for agents, across repositories",
        )
    }
}

/// `gruntas backlog` (FL19): delegated tasks waiting for spare tokens, or
/// running detached from the agent that queued them.
#[cfg(all(feature = "harness", unix))]
fn backlog_command() -> Command {
    let task = || arg("task", "Its id, or the start of it", true);
    Command {
        subcommands: vec![
            cmd(
                "list",
                "gruntas backlog list",
                "Each task: id, priority, state, age, what it does",
            ),
            Command {
                args: vec![task()],
                ..cmd(
                    "show",
                    "gruntas backlog show <task>",
                    "One task: its prompt, and where it is or how it ended",
                )
            },
            Command {
                args: vec![task()],
                ..cmd(
                    "cancel",
                    "gruntas backlog cancel <task>",
                    "Remove a waiting task, or stop a running one",
                )
            },
            Command {
                hidden: true,
                args: vec![task()],
                ..cmd(
                    "run",
                    "gruntas backlog run <task>",
                    "Claim a task and run it here, detached",
                )
            },
        ],
        ..cmd(
            "backlog",
            "",
            "Delegated tasks waiting for spare tokens, or running detached",
        )
    }
}

/// `gruntas trust`: which repositories a backend or gruntas's agent may run
/// the hooks and MCP servers of.
#[cfg(feature = "harness")]
fn trust_command() -> Command {
    Command {
        args: vec![arg(
            "path",
            "A directory in the repository (default: the current directory); a gruntas worktree counts as its main repository",
            false,
        )],
        flags: vec![
            flag(
                "revoke",
                BOOL,
                "Stop trusting it, and forget the MCP servers it was trusted with",
            ),
            flag(
                "list",
                BOOL,
                "List every trusted directory instead; takes no path",
            ),
            flag(
                "chat",
                BOOL,
                "Also take sessions started from a chat, kept on this machine and never in the repository; at a terminal only. With --revoke, stop taking them",
            ),
        ],
        ..cmd(
            "trust",
            "gruntas trust [<path>] | gruntas trust --chat [<path>] | gruntas trust --revoke [<path>] | gruntas trust --list",
            "Trust a repository to run its hooks and MCP servers",
        )
    }
}

/// `gruntas mcp`: the MCP servers gruntas hands Claude Code and Codex.
#[cfg(feature = "harness")]
fn mcp_command() -> Command {
    Command {
        subcommands: vec![
            Command {
                args: vec![arg("name", "The server's name in your MCP config", true)],
                flags: vec![flag(
                    "no-browser",
                    BOOL,
                    "Print the sign-in page and read the address your browser lands on, instead of opening a browser: the default over SSH, or with no display",
                )],
                ..cmd(
                    "login",
                    "gruntas mcp login <name> [--no-browser]",
                    "Sign in to a remote MCP server that asks for OAuth",
                )
            },
            Command {
                args: vec![arg("name", "The server's name", true)],
                ..cmd(
                    "logout",
                    "gruntas mcp logout <name>",
                    "Forget a server's sign-in",
                )
            },
            Command {
                args: vec![
                    arg(
                        "name",
                        "The server's name: letters, digits, - and _, no __, no _ at either end",
                        true,
                    ),
                    arg(
                        "url-or-command",
                        "An https URL for a remote server; for a local one, put -- before its command and arguments",
                        true,
                    ),
                ],
                flags: vec![
                    repeatable(
                        "header",
                        "A header an HTTP server is sent, \"Name: value\", repeat for more than one; ${VAR} reads a variable when the server starts, keeping a token out of config.json",
                    ),
                    repeatable(
                        "env",
                        "An environment variable a stdio server starts with, K=V: repeat for more than one",
                    ),
                    flag(
                        "force",
                        BOOL,
                        "Replace a server of that name already in config.json",
                    ),
                ],
                ..cmd(
                    "add",
                    "gruntas mcp add <name> <url> [--header \"Name: value\"] | gruntas mcp add <name> [--env K=V] -- <command> [args…]",
                    "Add an MCP server to gruntas's config.json",
                )
            },
            Command {
                args: vec![arg("name", "The server to remove", true)],
                ..cmd(
                    "remove",
                    "gruntas mcp remove <name>",
                    "Remove a server from config.json, and its stored sign-in",
                )
            },
            cmd(
                "list",
                "gruntas mcp list",
                "List the servers gruntas would load here, without connecting",
            ),
        ],
        ..cmd(
            "mcp",
            "",
            "MCP servers gruntas's agent uses (add, remove, list, login)",
        )
    }
}

#[cfg(all(feature = "harness", unix))]
fn machines_subcommands() -> Vec<Command> {
    vec![
        cmd(
            "list",
            "gruntas machines [list]",
            "Your machines, and what each can take",
        ),
        machines_accept(),
        Command {
            args: vec![arg(
                "machine",
                "Its name, a handle or an alias, as gruntas machines shows it",
                true,
            )],
            ..cmd(
                "show",
                "gruntas machines show <machine>",
                "One machine: its state, capacity, accounts and reach",
            )
        },
        Command {
            args: vec![arg(
                "host",
                "Add the machine at this address over your ssh, with no code: ssh://user@host:port, user@host, an ssh alias or a Tailscale name. An agent no one watches gets a link for you to approve. Or the code a new machine shows (K7QF-9M3X), typed at a terminal here",
                false,
            )],
            ..cmd(
                "add",
                "gruntas machines add [<host>]",
                "Add a machine over ssh, or show a code that adds one",
            )
        },
        Command {
            args: vec![arg(
                "name",
                "The machine's name, as gruntas machines lists it",
                true,
            )],
            ..cmd(
                "remove",
                "gruntas machines remove NAME",
                "Take a machine off your list and rotate your key",
            )
        },
        Command {
            args: vec![
                arg(
                    "machine",
                    "The machine: its handle, an alias, the name it joined with or its Tailscale name",
                    true,
                ),
                arg(
                    "name",
                    "The name to show it by: free text, up to 64 characters",
                    false,
                ),
            ],
            flags: vec![
                flag(
                    "clear",
                    BOOL,
                    "Drop its chosen name: it shows its Tailscale name or the name it joined with again",
                ),
                flag(
                    "undo",
                    BOOL,
                    "Restore the names before the last change, once",
                ),
            ],
            ..cmd(
                "rename",
                "gruntas machines rename <machine> <name> | --clear <machine> | --undo <machine>",
                "Show a machine by a name of yours, and say its handle",
            )
        },
        Command {
            args: vec![
                arg("op", "add or remove", true),
                arg(
                    "machine",
                    "The machine: its handle, an alias, the name it joined with or its Tailscale name",
                    true,
                ),
                arg(
                    "alias",
                    "Another name it answers to, kept as a handle",
                    true,
                ),
            ],
            ..cmd(
                "alias",
                "gruntas machines alias add|remove <machine> <alias>",
                "Add or remove another name a machine answers to",
            )
        },
        Command {
            args: vec![arg(
                "machine",
                "The machine: its handle, an alias, the name it joined with or its Tailscale name",
                true,
            )],
            ..cmd(
                "wake",
                "gruntas machines wake <machine>",
                "Wake a sleeping machine over the LAN",
            )
        },
        Command {
            hidden: true,
            args: vec![arg("state", "on or off", true)],
            ..cmd(
                "always-on",
                "gruntas machines always-on on|off",
                "The same as gruntas server install, or uninstall",
            )
        },
        Command {
            subcommands: vec![
                Command {
                    flags: vec![flag(
                        "save",
                        STRING,
                        "Write the new kit to this file (0600) instead of showing it",
                    )],
                    ..cmd(
                        "new",
                        "gruntas machines recovery new [--save FILE]",
                        "Make a new recovery kit",
                    )
                },
                cmd(
                    "check",
                    "gruntas machines recovery check",
                    "Test the kit's words against your device list, locally",
                ),
                cmd(
                    "discard-old",
                    "gruntas machines recovery discard-old",
                    "Drop the old keys a start-over kept aside",
                ),
            ],
            ..cmd(
                "recovery",
                "gruntas machines recovery [new|check|discard-old]",
                "Your recovery kit: see it, make a new one, test it",
            )
        },
    ]
}

#[cfg(all(feature = "harness", unix))]
fn machines_accept() -> Command {
    Command {
        hidden: true,
        args: vec![arg("state", "on or off", true)],
        ..cmd(
            "accept",
            "gruntas server accept on|off",
            "The same as gruntas server accept",
        )
    }
}

/// `gruntas server`: this machine's host daemon, as people and agents name
/// it (D2, R-SRV-1). `gruntas host` is its older, low-level name.
#[cfg(all(feature = "harness", unix))]
fn server_command() -> Command {
    Command {
        subcommands: vec![
            Command {
                flags: vec![flag(
                    "check",
                    BOOL,
                    "Exit 0 when this machine serves, 4 when something is in the way, 6 when it is stopped or off",
                )],
                ..cmd(
                    "status",
                    "gruntas server [status] [--check]",
                    "Whether this machine serves, and what is in the way",
                )
            },
            Command {
                flags: vec![flag(
                    "login",
                    BOOL,
                    "Start at login instead of at boot, and leave linger alone",
                )],
                ..cmd(
                    "install",
                    "gruntas server install [--login]",
                    "Start the server at boot, and keep it running",
                )
            },
            cmd(
                "uninstall",
                "gruntas server uninstall",
                "Stop the server and no longer start it on its own",
            ),
            Command {
                args: vec![arg("state", "on or off", true)],
                ..cmd(
                    "accept",
                    "gruntas server accept on|off",
                    "Take work from your other machines, or not",
                )
            },
            Command {
                args: vec![arg("state", "on or off", true)],
                ..cmd(
                    "chats",
                    "gruntas server chats on|off",
                    "Route your chat while the assistant's machine is away, or not",
                )
            },
            cmd(
                "start",
                "gruntas server start",
                "Keep it running now, with no idle exit, until stopped",
            ),
            Command {
                flags: vec![
                    flag(
                        "if-idle",
                        BOOL,
                        "Only when no turn runs and no other client is connected; else exit 4 naming what uses it",
                    ),
                    flag(
                        "force",
                        BOOL,
                        "Stop it though other clients are connected; each reconnects to the next daemon",
                    ),
                ],
                ..cmd(
                    "stop",
                    "gruntas server stop [--if-idle] [--force]",
                    "Stop it now, once no turn runs in it",
                )
            },
            cmd(
                "restart",
                "gruntas server restart",
                "Stop it once no turn runs, and start it again on this gruntas",
            ),
            cmd(
                "run",
                "gruntas server run",
                "Run it in the foreground, for a supervisor of your own",
            ),
            Command {
                args: vec![arg(
                    "slots",
                    "1 to the agent slots, or default (half, rounded up)",
                    false,
                )],
                ..cmd(
                    "teammates",
                    "gruntas server teammates [N|default]",
                    "How many agent slots teammates may use here",
                )
            },
            Command {
                flags: vec![
                    flag(
                        "follow",
                        BOOL,
                        "Keep printing what it writes, until interrupted",
                    ),
                    Flag {
                        aliases: vec!["n"],
                        ..with_default(flag("lines", INT, "How many of its last lines"), "200")
                    },
                ],
                ..cmd(
                    "logs",
                    "gruntas server logs [--follow] [-n N]",
                    "The last lines of its log, host.log",
                )
            },
        ],
        ..cmd(
            "server",
            "",
            "This machine as a server for your other machines",
        )
    }
}

/// `gruntas cluster` (the clusters spec, D27): this machine in a cluster of
/// the workspace, and on Business the named clusters' people.
#[cfg(all(feature = "harness", unix))]
fn cluster_command() -> Command {
    let cluster = || arg("cluster", "default, or a named cluster", true);
    let person = || arg("person", "Their name or user id on the people list", true);
    Command {
        subcommands: vec![
            cmd(
                "list",
                "gruntas cluster [list]",
                "Clusters you can use, and how many machines have room",
            ),
            Command {
                args: vec![cluster()],
                ..cmd(
                    "show",
                    "gruntas cluster show <cluster>",
                    "A cluster's machines, their owners and states",
                )
            },
            Command {
                args: vec![cluster()],
                flags: vec![
                    Flag {
                        repeatable: true,
                        ..flag(
                            "account",
                            STRING,
                            "An API-key or gateway account teammates' tasks use (repeatable); a subscription is never shared",
                        )
                    },
                    flag(
                        "slots",
                        INT,
                        "The agent slots teammates may use here (default: half, rounded up)",
                    ),
                    flag("yes", BOOL, "Share without asking"),
                ],
                ..cmd(
                    "join",
                    "gruntas cluster join <cluster> [--account <name>]... [--slots N]",
                    "Share this machine with a cluster",
                )
            },
            Command {
                args: vec![cluster()],
                ..cmd(
                    "leave",
                    "gruntas cluster leave <cluster>",
                    "Stop sharing this machine with a cluster",
                )
            },
            Command {
                args: vec![arg("name", "a–z, 0–9 and -, never default", true)],
                ..cmd(
                    "create",
                    "gruntas cluster create <name>",
                    "Business: make a named cluster",
                )
            },
            Command {
                args: vec![cluster(), person()],
                ..cmd(
                    "add-person",
                    "gruntas cluster add-person <cluster> <person>",
                    "Business: add a person to a named cluster",
                )
            },
            Command {
                args: vec![cluster(), person()],
                ..cmd(
                    "remove-person",
                    "gruntas cluster remove-person <cluster> <person>",
                    "Business: take a person out of a named cluster",
                )
            },
        ],
        ..cmd(
            "cluster",
            "",
            "Share this machine with your team's clusters",
        )
    }
}

/// `gruntas project` (the projects spec): the project this repository is
/// part of. One subcommand per verb.
#[cfg(all(feature = "harness", unix))]
fn project_command() -> Command {
    Command {
        subcommands: vec![
            Command {
                args: vec![arg(
                    "name",
                    "One of this repo's remotes, e.g. upstream",
                    true,
                )],
                ..cmd(
                    "remote",
                    "gruntas project remote <name>",
                    "Read this repo's project from this remote",
                )
            },
            Command {
                args: vec![arg("name", "a–z, 0–9, '.', '_' and '-', never local", true)],
                ..cmd(
                    "alias",
                    "gruntas project alias <name>",
                    "Name this repo's project by this alias",
                )
            },
            Command {
                args: vec![arg("text", "Any words, e.g. \"Gruntas CLI\"", true)],
                ..cmd(
                    "name",
                    "gruntas project name \"<text>\"",
                    "Set this repo's project's display name",
                )
            },
            Command {
                args: vec![arg("project", "This repo's when left out", false)],
                flags: vec![
                    flag(
                        "since",
                        STRING,
                        "How far back: 30m, 12h, 1d or an RFC 3339 time (default 1d)",
                    ),
                    flag("all", BOOL, "Every project's, even inside a repo"),
                ],
                ..cmd(
                    "activity",
                    "gruntas project activity [<project>] [--since <time>] [--all]",
                    "What its sessions, decisions and lists did lately",
                )
            },
            Command {
                args: vec![arg(
                    "project",
                    "The project this repo joins: its alias or origin",
                    true,
                )],
                ..cmd(
                    "add-repo",
                    "gruntas project add-repo <project>",
                    "Join this repo to another project",
                )
            },
            Command {
                args: vec![arg(
                    "origin",
                    "Another repo of this project to split out, e.g. a fork's upstream",
                    false,
                )],
                ..cmd(
                    "remove-repo",
                    "gruntas project remove-repo [<origin>]",
                    "Split this repo, or one named, out of its project",
                )
            },
            Command {
                args: vec![arg(
                    "origin",
                    "The repo a suggestion named, e.g. github.com/acme/api",
                    true,
                )],
                ..cmd(
                    "ignore",
                    "gruntas project ignore <origin>",
                    "Never suggest that repo for this project again",
                )
            },
            Command {
                subcommands: vec![Command {
                    args: vec![arg(
                        "cluster",
                        "A cluster, e.g. design or <workspace>/design, or none to detach it",
                        true,
                    )],
                    ..cmd(
                        "cluster",
                        "gruntas project set cluster <cluster>|none",
                        "Place this repo's project's work on a cluster",
                    )
                }],
                ..cmd(
                    "set",
                    "gruntas project set cluster <cluster>|none",
                    "Set this repo's project's cluster",
                )
            },
            Command {
                args: vec![arg(
                    "project",
                    "This repo's when left out, or its origin, e.g. github.com/acme/app",
                    false,
                )],
                ..cmd(
                    "share",
                    "gruntas project share [<project>] [--yes]",
                    "Share it with your workspace, or ask an admin to",
                )
            },
            cmd(
                "requests",
                "gruntas project requests",
                "Members' requests to share a project",
            ),
            Command {
                args: vec![arg(
                    "request",
                    "Its id, as gruntas project requests shows it",
                    true,
                )],
                ..cmd(
                    "approve",
                    "gruntas project approve <request>",
                    "Share what a member asked for",
                )
            },
            Command {
                args: vec![arg("project", "This repo's when left out", false)],
                ..cmd(
                    "follow",
                    "gruntas project follow [<project>]",
                    "Follow a shared project here",
                )
            },
            Command {
                args: vec![arg("project", "This repo's when left out", false)],
                ..cmd(
                    "mute",
                    "gruntas project mute [<project>]",
                    "Mute it here: it sorts last",
                )
            },
            Command {
                args: vec![
                    arg(
                        "on|off",
                        "Publish this machine's work to the project's readers, or keep it personal",
                        true,
                    ),
                    arg("project", "This repo's when left out", false),
                ],
                ..cmd(
                    "publish",
                    "gruntas project publish on|off [<project>]",
                    "Publish this machine's work, or keep it",
                )
            },
            Command {
                args: vec![
                    arg("cluster", "A named cluster, e.g. design", true),
                    arg("project", "This repo's when left out", false),
                ],
                ..cmd(
                    "restrict",
                    "gruntas project restrict <cluster> [<project>]",
                    "Business: only a cluster's people read it",
                )
            },
            Command {
                args: vec![arg("project", "This repo's when left out", false)],
                ..cmd(
                    "open",
                    "gruntas project open [<project>]",
                    "Open a restricted one to everyone again",
                )
            },
            Command {
                args: vec![arg("project", "This repo's when left out", false)],
                ..cmd(
                    "leave",
                    "gruntas project leave [<project>]",
                    "Unfollow an open one, or stop reading a restricted one",
                )
            },
        ],
        args: vec![arg(
            "project",
            "Its alias, origin, local:<alias>, the end of its origin's path, or . for this repo's; inside a repo, its project when left out",
            false,
        )],
        flags: vec![flag(
            "all",
            BOOL,
            "Every project's overview, even inside a repo",
        )],
        ..cmd(
            "project",
            "gruntas project [<project>] [--all]",
            "One project whole: its agents, activity, lists and decisions",
        )
    }
}

/// `gruntas host`: the per-user daemon sessions run in (R-HOST-1, R-HOST-2).
/// `serve` is what the first `gruntas` that needs the daemon starts, and what
/// the service runs. Its verbs are `gruntas server`'s now (D10): `status`,
/// `stop` and `serve` are hidden aliases.
#[cfg(all(feature = "harness", unix))]
fn host_command() -> Command {
    Command {
        subcommands: vec![
            Command {
                hidden: true,
                ..cmd(
                    "status",
                    "gruntas host status",
                    "The same as gruntas server status",
                )
            },
            Command {
                hidden: true,
                args: vec![arg("session", "The session id a result names", true)],
                ..cmd(
                    "attach",
                    "gruntas host attach <session>",
                    "Follow a session in this machine's server, live, as stream-json",
                )
            },
            Command {
                hidden: true,
                flags: vec![flag(
                    "force",
                    BOOL,
                    "Stop it though other clients are connected; each reconnects to the next daemon",
                )],
                ..cmd(
                    "stop",
                    "gruntas host stop [--force]",
                    "The same as gruntas server stop",
                )
            },
            Command {
                hidden: true,
                ..cmd(
                    "serve",
                    "gruntas host serve",
                    "The same as gruntas server run",
                )
            },
            Command {
                hidden: true,
                args: vec![
                    arg("dir", "The directory of the binaries on trial", true),
                    arg(
                        "started",
                        "When the trial started, as the record says",
                        true,
                    ),
                    arg("start", "start: start the daemon first", false),
                ],
                ..cmd(
                    "trial",
                    "gruntas host trial <dir> <started> [start]",
                    "Watch a new version's first start (auto-upgrade)",
                )
            },
            Command {
                hidden: true,
                ..cmd(
                    "enable",
                    "gruntas host enable",
                    "The same as gruntas server install",
                )
            },
            Command {
                hidden: true,
                ..cmd(
                    "disable",
                    "gruntas host disable",
                    "The same as gruntas server uninstall",
                )
            },
        ],
        // Every name under it is the server's now, or kept hidden (D10).
        hidden: true,
        ..cmd(
            "host",
            "",
            "The daemon sessions run in: gruntas server is its name now",
        )
    }
}

/// Every flag the parser takes outside a command: the ones every command
/// takes, and in the full build the agent's.
pub fn global_flags() -> Vec<Flag> {
    let flags = core_flags();
    #[cfg(feature = "harness")]
    let flags = [flags, prompt_flags()].concat();
    flags
}

/// How many of `global_flags` every command takes; the agent's follow them.
pub const CORE_FLAGS: usize = 9;

/// The flags every command takes.
fn core_flags() -> Vec<Flag> {
    vec![
        flag(
            "workspace",
            STRING,
            "Use this workspace's stored key for this one command: outranks GRUNTAS_WORKSPACE and every config file",
        ),
        flag(
            "dev",
            BOOL,
            format!("Talk to a local registry at {}", gruntas_api::DEV_BASE_URL),
        ),
        flag(
            "format",
            STRING,
            "human | json | markdown | url (default: human on a TTY, json when piped). markdown and url describe an upload; other commands fall back to json",
        ),
        flag("json", BOOL, "Shorthand for --format json"),
        flag("quiet", BOOL, "Raw JSON, no envelope"),
        flag(
            "jq",
            STRING,
            "Filter the JSON with a jq expression: built in, no jq binary needed. Implies --format json, and reads the bare record under --quiet",
        ),
        Flag {
            aliases: vec!["h"],
            ..flag("help", BOOL, "Show the help")
        },
        Flag {
            aliases: vec!["v"],
            ..flag("version", BOOL, "Print the version")
        },
        flag(
            "agents",
            BOOL,
            "Print how an agent drives the command, as JSON, and run nothing",
        ),
    ]
}

/// `gruntas connect` and `gruntas disconnect`: a model source, by vendor and
/// method. The harness build's only.
#[cfg(feature = "harness")]
fn connect_commands() -> Vec<Command> {
    vec![
        Command {
            args: vec![arg(
                "vendor",
                "anthropic, openai, xai, openrouter or openai-compatible: or an instance to reconnect, e.g. claude:work. A person at a terminal may omit it and pick",
                false,
            )],
            flags: vec![
                flag(
                    "method",
                    STRING,
                    "How it signs in: subscription, device or api-key. subscription (Claude or ChatGPT, signed in by Claude Code's or Codex's own login), device (the same with a code typed into any browser: ChatGPT) or api-key (a Claude Code or Codex account on the key). Required without a terminal when the vendor has more than one",
                ),
                flag(
                    "name",
                    STRING,
                    "Name a second account <provider>:<name>, claude:work, anthropic:work; the default-named one (claude, anthropic) when absent",
                ),
                flag(
                    "default",
                    BOOL,
                    "Make it the default model even when config.json names one already; the first connection is the default by itself",
                ),
                flag(
                    "shareable",
                    BOOL,
                    "Let teammates' tasks on a cluster this machine is in use it: API-key and gateway accounts only; a subscription is never shared",
                ),
                flag(
                    "api-key-env",
                    STRING,
                    "The environment variable holding the key: gruntas stores its name, never the key. Default: the conventional one, or <PROVIDER>_<NAME>_API_KEY for a named account",
                ),
                flag(
                    "key-stdin",
                    BOOL,
                    "Read the API key from stdin. It stores the key piped to stdin in gruntas's provider credentials file (0600). Never a --key argument, which the shell's history would keep",
                ),
                flag(
                    "key-ref",
                    STRING,
                    "Store a reference to the API key, not the key. It is '$VAR' (read from that variable) or '!command' (its output, e.g. '!pass show anthropic', run once per gruntas process). At a terminal, pasting at the prompt does either",
                ),
                flag(
                    "base-url",
                    STRING,
                    "Where the API is, for a gateway, a router or a local server: asked for openai-compatible",
                ),
                flag(
                    "binary",
                    STRING,
                    "The claude or codex binary a subscription runs. The one on PATH when absent",
                ),
                flag(
                    "config-dir",
                    STRING,
                    "Where a subscription signs in: the CLAUDE_CONFIG_DIR or CODEX_HOME the account signs in and keeps its sessions in; a new one in ~/.gruntas/accounts/ for a named account",
                ),
            ],
            ..cmd(
                "connect",
                "gruntas connect [vendor] [--method subscription|api-key|device] [--name N]",
                "Connect a Claude Code or Codex account, by login or API key",
            )
        },
        Command {
            args: vec![arg(
                "instance",
                "The instance to sign out, e.g. claude:work, a person at a terminal may omit it and pick",
                false,
            )],
            flags: vec![
                flag(
                    "remove",
                    BOOL,
                    "Remove its definition too; without it the instance stays, not signed in",
                ),
                flag(
                    "sign-out-vendor",
                    BOOL,
                    "The built-in claude or codex: yes, sign me out of Claude Code or Codex itself (~/.claude, ~/.codex), for every tool. Asked at a terminal; required without one",
                ),
            ],
            ..cmd(
                "disconnect",
                "gruntas disconnect [instance] [--remove]",
                "Sign a connected model out",
            )
        },
    ]
}

/// `gruntas providers`: the Claude Code and Codex accounts, on a subscription,
/// an API key or a gateway. The harness build's only.
#[cfg(feature = "harness")]
fn providers_command() -> Command {
    const PROVIDER_ARG: &str = "anthropic, openai, xai, openrouter, openai-compatible (an API key or a gateway, run in Claude Code or Codex), claude (runs Claude Code, signed in with its own login), or codex (runs Codex, signed in with its own login)";
    Command {
        subcommands: vec![
            Command {
                args: vec![arg("provider", PROVIDER_ARG, true)],
                flags: vec![
                    flag(
                        "name",
                        STRING,
                        "Name the instance <provider>:<name> (for openai-compatible, <name> alone); the provider's own name when absent",
                    ),
                    flag(
                        "api-key-env",
                        STRING,
                        "The environment variable holding the key: gruntas stores its name, never the key. Default: the conventional one, or <PROVIDER>_<NAME>_API_KEY for a named instance. For claude and codex, only when given: the key a router (with --base-url) or a Console account runs on, handed to the backend",
                    ),
                    flag(
                        "base-url",
                        STRING,
                        "Where the API is, for a gateway, a router or a local server: required for openai-compatible",
                    ),
                    flag(
                        "device",
                        BOOL,
                        "codex: sign in with a code typed into any browser, instead of one opened here",
                    ),
                    flag(
                        "binary",
                        STRING,
                        "claude, codex: the binary to run; claude or codex on PATH when absent",
                    ),
                    flag(
                        "config-dir",
                        STRING,
                        "claude, codex: the CLAUDE_CONFIG_DIR or CODEX_HOME this instance signs in and keeps its sessions in; a new one in ~/.gruntas/accounts/ for a named instance",
                    ),
                ],
                ..cmd(
                    "add",
                    "gruntas providers add <provider> [--name N] [--api-key-env VAR] [--base-url URL] [--device] [--binary PATH] [--config-dir DIR]",
                    "Add an account, or sign one in",
                )
            },
            Command {
                flags: vec![flag(
                    "check",
                    BOOL,
                    "Only the readiness check (what gruntas status showed before it became the agent tree): exits 3 when no instance is ready",
                )],
                ..cmd(
                    "list",
                    "gruntas providers list [--check]",
                    "List every account, and whether it is ready",
                )
            },
            Command {
                flags: vec![
                    flag(
                        "from",
                        STRING,
                        "The Claude Code account the session is on; absent, the account a session starts on",
                    ),
                    flag(
                        "tried",
                        STRING,
                        "Accounts the session already tried, comma-separated: never answered",
                    ),
                ],
                ..cmd(
                    "next",
                    "gruntas providers next [--from ACCOUNT] [--tried A,B] [--json]",
                    "Where a session goes when its account runs out",
                )
            },
            Command {
                args: vec![arg(
                    "instance",
                    "The instance to remove, e.g. openai:work",
                    true,
                )],
                ..cmd(
                    "remove",
                    "gruntas providers remove <instance>",
                    "Remove an account, and forget its login",
                )
            },
            Command {
                args: vec![
                    arg(
                        "instance",
                        "The instance to rename, e.g. claude:work, a person at a terminal may omit it and pick",
                        false,
                    ),
                    arg(
                        "new-name",
                        "Its whole new name, e.g. claude:personal, the same <provider>: prefix; a server's has none. Asked at a terminal when absent",
                        false,
                    ),
                ],
                ..cmd(
                    "rename",
                    "gruntas providers rename [instance] [new-name]",
                    "Rename an account, its login and sessions with it",
                )
            },
            #[cfg(unix)]
            Command {
                args: vec![arg(
                    "account",
                    "The Claude Code accounts to make shareable, e.g. claude:work; absent, every one here that is not shared yet",
                    false,
                )],
                ..cmd(
                    "share",
                    "gruntas providers share [<account>…]",
                    "Make this machine's Claude accounts shareable",
                )
            },
            #[cfg(unix)]
            Command {
                flags: vec![flag(
                    "from",
                    STRING,
                    "The machine of yours to copy from, as gruntas machines names it. Required",
                )],
                ..cmd(
                    "copy",
                    "gruntas providers copy --from <machine>",
                    "Copy accounts from another of your machines",
                )
            },
        ],
        ..cmd(
            "providers",
            "",
            "Low-level instance config (add, list, next, rename, remove, share, copy)",
        )
    }
}

/// `gruntas -p "…"`: the harness build's headless agent. Flags rather than a
/// command, because that is how every agent CLI spells it.
#[cfg(feature = "harness")]
fn prompt_flags() -> Vec<Flag> {
    vec![
        Flag {
            aliases: vec!["p"],
            ..flag(
                "print",
                BOOL,
                "Run the prompt given as the arguments (or on stdin) headless: Claude Code or Codex answers it, on the default account or the one --model names, then exits",
            )
        },
        flag(
            "on",
            STRING,
            "With -p: where it runs, a machine of yours by name, any, any:<os>, cluster:<name> or cluster:<workspace>/<name> (a teammate's shared machine there too); it takes your uncommitted changes, and its result lands here",
        ),
        flag(
            "strict",
            BOOL,
            "With -p --on cluster:…: refuse when the cluster is full rather than run on this machine",
        ),
        Flag {
            aliases: vec!["d"],
            ..flag(
                "detach",
                BOOL,
                "With -p --on: print where it runs and how to follow it, then return",
            )
        },
        with_default(
            flag(
                "output-format",
                STRING,
                "With -p: text (the answer), json (the result event) or stream-json (every event, one per line)",
            ),
            "text",
        ),
        flag(
            "model",
            STRING,
            "With -p: the model, as <instance>/<model> or a model id on the anthropic instance, e.g. claude-opus-5-5, claude:work/sonnet to run Claude Code, or codex:team/gpt-5.5 to run Codex; with --resume, the session moves there",
        ),
        flag(
            "resume",
            STRING,
            "With -p: continue this gruntas session, the sessionId a result names, or its gruntas.db id",
        ),
        flag(
            "worktree",
            BOOL,
            "With -p: start the session in a new git worktree of this repository, on a branch gruntas/<hex>, removed at the end if nothing changed, kept and named if something did",
        ),
        with_default(
            flag(
                "permission-mode",
                STRING,
                "With -p and the agent: default, acceptEdits, plan or bypassPermissions, as in Claude Code, or unhinged, which asks about nothing: no gruntas deny rule, ask rule or protected directory holds. Without it, the settings' permissions.defaultMode; in every other mode a deny rule holds",
            ),
            "default",
        ),
        flag(
            "sandbox",
            STRING,
            "With -p: off. Claude Code and Codex run their own tools outside gruntas's OS sandbox, so a profile (workspace, read-only, strict) is refused",
        ),
        flag(
            "toolset",
            STRING,
            "With -p: the preset the session's context record names, claude, gpt or grok. The model's family picks one when absent",
        ),
        flag(
            "effort",
            STRING,
            "With -p: how hard the model thinks, none, minimal, low, medium, high, xhigh or max, mapped onto the nearest the model takes. The instance's, else the provider's default, when absent",
        ),
        flag(
            "rollover",
            STRING,
            "With -p: what happens when the session's instance hits its rate or usage limit, auto (continue on the next instance), offer (ask, the default) or off (fail with no offer). Replaces the value the session recorded; the repository's .gruntas/config.json (when trusted) and the global config set the default",
        ),
        repeatable(
            "image",
            "With -p: an image file to send with the prompt, which names it as [Image #N], repeat for more, up to 20. Each is shrunk to fit (2000 px a side, JPEG if still over 2.75 MiB); a missing or non-image file refuses the run before any turn starts",
        ),
        flag(
            "max-usd",
            STRING,
            "With -p: stop the session once it, with its agents, is past this many dollars, metered, priced from models.dev: a turn at the limit is refused, and one a call takes past it is interrupted. Exits 4, like gruntas sessions budget",
        ),
        flag(
            "max-tokens",
            STRING,
            "With -p: stop the session once its generated tokens (output and reasoning, its agents included) are past this many: a turn at the limit is refused, and one a call takes past it is interrupted. Exits 4",
        ),
        flag(
            "trust",
            BOOL,
            "With -p: let a backend (Claude Code, Codex) run in a repository not yet trusted, it runs the repository's hooks and MCP servers without asking. Without it, -p refuses unless a person at the terminal says yes",
        ),
        flag(
            "daemon",
            BOOL,
            "With -p: run the turn in the host daemon (started when none runs) instead of this process, so it goes on if this process ends, gruntas host attach <session> follows it",
        ),
    ]
}

impl Catalog {
    /// The commands that can be run, each named by its whole path. A group is
    /// not one — except `sessions`, whose bare form lists, and `upgrade`,
    /// whose only subcommand is the installers' hidden `place`.
    pub fn leaves(&self) -> Vec<Command> {
        let mut out = Vec::new();
        for c in &self.commands {
            if c.subcommands.is_empty() {
                out.push(c.clone());
                continue;
            }
            if matches!(c.name.as_str(), "sessions" | "upgrade") && !c.usage.is_empty() {
                out.push(Command {
                    subcommands: Vec::new(),
                    ..c.clone()
                });
            }
            for sub in &c.subcommands {
                out.push(Command {
                    name: format!("{} {}", c.name, sub.name),
                    hidden: c.hidden || sub.hidden,
                    ..sub.clone()
                });
            }
        }
        out
    }

    /// What a caller typed after `help`: a leaf, or a group with everything
    /// under it. A command with nothing under it answers for whatever follows,
    /// since that is its arguments.
    pub fn find(&self, path: &[String]) -> Option<Command> {
        let first = path.first()?;
        let c = self.commands.iter().find(|c| &c.name == first)?;
        if path.len() == 1 || c.subcommands.is_empty() {
            return Some(c.clone());
        }
        let sub = c.subcommands.iter().find(|s| s.name == path[1])?;
        Some(Command {
            name: format!("{} {}", c.name, sub.name),
            ..sub.clone()
        })
    }

    /// Every flag any command takes, by name, with its type — what the parser
    /// accepts.
    pub fn all_flags(&self) -> Vec<Flag> {
        let mut out: Vec<Flag> = self.global_flags.clone();
        let mut walk = |flags: &[Flag]| {
            for f in flags {
                if !out.iter().any(|o| o.name == f.name) {
                    out.push(f.clone());
                }
            }
        };
        for c in &self.commands {
            walk(&c.flags);
            for s in &c.subcommands {
                walk(&s.flags);
            }
        }
        out
    }
}

/// What `gruntas help <command>` says under the usage: everything the one-line
/// summary has no room for, by the command's whole name. Prose for a person,
/// so not in `--json`, whose shape stays the parser's.
pub fn about(name: &str) -> &'static str {
    match name {
        "push" => PUSH_SHORTCUT_ABOUT,
        "artifacts create" => PUSH_ABOUT,
        "artifacts delete" => DELETE_ABOUT,
        "history" => HISTORY_ABOUT,
        "verify" => VERIFY_ABOUT,
        "claim" | "artifacts claim" => CLAIM_ABOUT,
        "artifacts" => {
            "An artifact is a file published to a link. gruntas push and gruntas claim\nare the short forms of create and claim; uploads is an older name."
        }
        "login" | "auth login" => LOGIN_ABOUT,
        "logout" => {
            "Takes the key that resolves here (what gruntas whoami shows) off this machine."
        }
        "auth" => "Manage the API key: your gruntas account.",
        "workspaces" => WORKSPACES_ABOUT,
        #[cfg(all(feature = "harness", unix))]
        "workspace" => WORKSPACE_ABOUT,
        "config" => CONFIG_ABOUT,
        "doctor" => "Checks the local setup, and that the registry answers.",
        #[cfg(feature = "harness")]
        "setup" => {
            "Sets this machine up, and says where setup stands. Exits 0 when ready,\n3 while it waits on you, 1 if it failed; --json prints the events. Safe to\nrun again: status and --dry-run show what it would change, remove takes\naway what it installed."
        }
        "sessions budget" => BUDGET_ABOUT,
        "sessions" => "Lists every agent thread on this machine, newest first.",
        "upgrade" => {
            "Upgrades gruntas to the latest release, its plugins with it. Where auto-upgrade\npaused after two new versions failed to start, it resumes it, even when\nnothing is newer."
        }
        "billing" => BILLING_ABOUT,
        #[cfg(all(feature = "harness", unix))]
        "machines" | "hosts" => MACHINES_ABOUT,
        #[cfg(all(feature = "harness", unix))]
        "status" | "agents" => {
            "\
Read from every machine's sealed status board: a tree by project, machine and
parent session. A machine is SERVING while its presence is live, UNKNOWN once
it lapsed. Quiet for is worked out from each board's own publish time, never
by comparing two machines' clocks."
        }
        #[cfg(all(feature = "harness", unix))]
        "decide" => {
            "\
Answers a decision an agent asked on one of this machine's lists: an option's
id, or words of your own. On a terminal it is your answer, which the decide
setting lets through as steer lets a person; off one it is an agent's, held
to it. The first answer wins: the same one again succeeds, a different one is
refused, naming the one that won; but your answer replaces one Gruntas gave
under a rule until the agent has applied it. A decision on another machine is
answered there, or by an agent with gruntas_decide. With --brief, the
decisions gruntas brief numbered are answered in order, an option or - to
skip each; one no longer open, or changed since the brief, is skipped and
named."
        }
        #[cfg(all(feature = "harness", unix))]
        "assistant" => {
            "\
The assistant makes Gruntas triage your agents' decisions, answer what your
rules settle and brief you. on lists every machine it will be able to act
on (a machine set to steer children is left out unless you --include it),
says whose usage its runs use, and asks for a yes; on the machine it is on,
on renews its 30-day lease instead. off, from any of your machines, stops
it everywhere; move puts it on another machine and cancels plans in flight;
resume lifts a daily cap's pause. Each needs you at a terminal. on --wrap
18:30 adds an evening wrap at that time (what finished today, what waits on
you, what runs overnight), kept with the briefs; --wrap off stops it.
A machine's
own config set assistant off refuses everything it sends there.

/gruntas <words> in Claude Code (ask, from a session you are at, never
an unattended one; 30 a day) hands your words to Gruntas on its machine:
brief me for a brief, an intent for a plan you approve with gruntas ok
<plan>, or a question about what it did. It answers when its run ends, and
says at once when that machine is offline. Codex has no /gruntas: its
plugins carry no slash commands, so ask from Claude Code, or read gruntas
brief on a terminal."
        }
        #[cfg(all(feature = "harness", unix))]
        "rules" => {
            "\
A rule is a standing answer of yours: decisions of one project and kind (and
one list, if you name it), with exactly these options, marked reversible, are
answered with the option it names, by Gruntas in your name. After you answer
two such decisions the same way, Gruntas proposes one. gruntas rules shows
each rule's and proposal's fields as well as its statement; what a rule
answers is its fields. accept and delete need you at a terminal."
        }
        #[cfg(all(feature = "harness", unix))]
        "brief" => {
            "\
Gruntas's latest brief, kept in the assistant's notebook: what changed, the
decisions waiting on you numbered with Gruntas's recommendations, how often
it recommended what you chose, and any gap or pause. Its id is what
gruntas decide --brief answers. --refresh asks the assistant's machine
for a new one, and needs you at a terminal. On a terminal, in the lease's
last 3 days, it asks whether to keep the assistant on for 30 more days."
        }
        #[cfg(all(feature = "harness", unix))]
        "focus" => {
            "\
What Gruntas should keep in mind, in your words, kept in the assistant record
and handed to every run. Bare, it says the focus; with words, it sets it, and
needs you at a terminal; \"\" clears it."
        }
        #[cfg(all(feature = "harness", unix))]
        "ok" => {
            "\
Approves a plan Gruntas proposed for something you asked: it prints the plan's
stored steps (each message with its session and machine, each interrupt, each
new piece of work with its repository, directory, harness, account and model)
and asks for a yes. Approved, each step runs once, on the machine it names,
within 30 minutes; that machine checks the step against your approval first.
A session takes at most 10 plan messages a day. gruntas assistant off or
move voids every approval. Needs you at a terminal."
        }
        #[cfg(all(feature = "harness", unix))]
        "lists" => {
            "\
The lists agents declare for their work, read from this machine and from each
of your others: each list's state, its counts (done, total, blocked, failed),
its holder's health (gone once that session ended) and open decisions; with a
list's key, its tasks. A machine that doesn't answer is listed as unknown."
        }
        #[cfg(all(feature = "harness", unix))]
        "ping" => {
            "\
An empty request the machine's daemon answers at once: \"answered in N s\",
which includes its presence refresh (up to 10 s), so a liveness check, not a
latency. A session is found on the status boards; its answer adds its health
and last activity. A machine whose presence lapsed is UNKNOWN, said without
sending anything (exit 6)."
        }
        #[cfg(feature = "harness")]
        "connect" => {
            "A subscription signs in by the vendor's own login. Connecting again renews it."
        }
        #[cfg(feature = "harness")]
        "disconnect" => {
            "\
Signs an instance out: a subscription's own logout is run, and an API key's
variable is named for you to unset."
        }
        #[cfg(feature = "harness")]
        "sync attach" => SYNC_ATTACH_ABOUT,
        #[cfg(feature = "harness")]
        "sync new" => {
            "\
Asks the machine to start the session, then follows it as
gruntas sessions attach does. Nothing is sent to a machine that is
offline, or for a directory or a model it does not offer; the machine
checks again and runs it in its own default permission mode, so there is
no --permission-mode here."
        }
        #[cfg(feature = "harness")]
        "providers add" => {
            "\
Adds a Claude Code or Codex account: on a subscription (signed in with
claude auth login or codex login), or on an API key or a gateway."
        }
        #[cfg(feature = "harness")]
        "providers next" => {
            "\
Ranks the signed-in Claude Code subscription accounts by rollover's headroom
ranking, leaving out --from and --tried, and answers the first (null when
none has room), the rollover setting (offer, auto or off) and, with --from,
when its limit resets. API-key and gateway accounts are never answered: a
session asking here keeps no spend cap. The pi extension asks it when an
account runs out."
        }
        #[cfg(feature = "harness")]
        "providers list" => {
            "\
Where each runs, too. With --check, the readiness table and JSON alone:
whether each account can run a turn here, and exit 3 when none is ready."
        }
        #[cfg(feature = "harness")]
        "mcp" => {
            "\
Servers live in gruntas's config.json (mcpServers, the shape Claude Code
uses), for every repository. Project servers stay in the repository's
.mcp.json, behind trust; list shows them, and Claude Code's, too. Claude
Code and Codex reach them through gruntas's bridge (mcp_search, mcp_call).

A server that asks for OAuth, like Mobbin:

  gruntas mcp add mobbin https://api.mobbin.com/mcp
  gruntas mcp login mobbin

login opens your browser, or with --no-browser (or over SSH) prints the page
and reads the address your browser lands on. Tokens are stored in
credentials.json and refreshed by gruntas; a call to a server that needs sign-in
says so and names this command."
        }
        #[cfg(all(feature = "harness", unix))]
        "providers share" => {
            "\
Signs each Claude Code account in once more, with Claude's own sign-in for
machines that have no browser, and keeps what it gives in gruntas's
credentials file, so gruntas providers copy on another of your machines
can fetch it. Needs a terminal: a browser opens for you to approve each
account. With no account named, every one here that is not shared yet."
        }
        #[cfg(all(feature = "harness", unix))]
        "providers copy" => {
            "\
Asks the machine --from names for its Claude Code and Codex logins and
installs the accounts this machine lacks or has not signed in. An account
signed in here already is kept as it is. The logins travel sealed to this
machine alone: no browser device, teammate or removed machine, and not
gruntas's servers, can read them. Only a machine on your own list of
machines can be asked."
        }
        #[cfg(feature = "harness")]
        "providers" => "Below gruntas connect: API keys, logins, Claude Code and Codex accounts.",
        #[cfg(feature = "harness")]
        "sync" => {
            "\
Sessions are encrypted on this machine before they leave it. init sets up
your device list and shows a recovery kit, 12 words, once: the only way back
in if every device is lost. recover takes them on a new machine: at its
prompt, or piped from a file (gruntas sync recover < kit.txt), never echo,
which keeps them in your shell history.

Once sync is set up, every session that runs a turn in the host daemon is
synced by itself. sync.auto: false in ~/.gruntas/config.json turns that off,
and sync.exclude or a .gruntas/no-sync file keeps a directory off sync. A
session idle for sync.idleMinutes (10), with no other device watching it,
stops syncing until its next prompt here, or until another device opens it
while this machine's server runs and has stayed online (gruntas server
install keeps it running)."
        }
        #[cfg(feature = "harness")]
        "devices" => {
            "\
Adding a machine: gruntas machines add here shows a code, valid 10 minutes and
once; run gruntas on the new machine and type it there. The code is
checked by both machines, not by the registry, and this one asks you to
confirm the new machine by name before anything is added. A wrong code ends
it: run add again for a new one. Needs a Pro workspace."
        }
        #[cfg(all(feature = "harness", unix))]
        "run" => {
            "\
The harness starts with the account's config home (CLAUDE_CONFIG_DIR,
CODEX_HOME), the gruntas plugin, and a sandbox that keeps it out of the gruntas
home: for Claude Code one --settings, merged with any --settings you pass, that
also carries gruntas's worktree hooks; for Codex a permissions profile. Nothing
is written into the account. --account work is claude:work (or codex:work);
none, or the harness's own name, is the account plain claude or codex in your
shell uses.

With --no-plugin, Claude Code starts without the gruntas plugin or hooks, so it
never registers as a session, and runs once, its arguments, stdin, stdout and
exit code passed through: a program that drives Claude Code (the Agent SDK) can
run gruntas run claude --account work --no-plugin as its Claude Code.

gruntas run pi starts pi with the gruntas extension this gruntas carries
(-e), and its gruntas skill unless pi finds the installer's copy; nothing is
installed in pi, and pi's config home stays its own. --account work is the
Claude Code account claude:work its gruntas turns start on (auto: rollover's
pick); without it, the one pi used last. Without --model or --models, pi starts
on gruntas/<the account's default model>. pi has no sandbox and gruntas adds
none: --no-sandbox changes nothing, and to isolate pi, run it in a container or
use one of pi's sandbox extensions. --unattended and --no-plugin are for
claude."
        }
        #[cfg(all(feature = "harness", unix))]
        "t3" => {
            "\
T3 Code runs each of its instances' binary path as one executable, so this
writes a script per connected Claude Code and Codex account into the gruntas
home's t3 directory, which runs gruntas run <harness> --account <name>
--passthrough with T3 Code's arguments, and says, per account, the instance to
add in T3 Code: its name, binary path and home path (the account's config
home, which T3 Code reads for skills, usage and resume). Rerun it after
connecting, renaming or removing an account: it rewrites only what changed and
removes the scripts of accounts that are gone. --account auto is not offered:
an instance's home path names one account."
        }
        #[cfg(feature = "harness")]
        "worktrees add" => {
            "\
The worktree is of the repository you are in, on a new branch gruntas/<hex>,
started from your files as they are, uncommitted changes included, or at
--from, which is not fetched first. It is readied as a gruntas --worktree
session's is: submodules, seeds, .worktreeinclude, worktrees.setup. A --from on
neither this checkout nor origin's default branch skips .worktreeinclude and
setup, so its code is not run beside your files. Agents on Claude Code or Codex
use this rather than git worktree add, which gruntas refuses them. A setup
command can take minutes, and nothing prints until it ends. Nothing removes
the worktree by itself: gruntas worktrees apply or remove does."
        }
        #[cfg(feature = "harness")]
        "worktrees remove" => {
            "\
Its branch gruntas/<hex> is kept. Forced, uncommitted changes are saved as
refs/gruntas/snapshots/<hex>, and a HEAD off that branch as <hex>-head; the
answer prints the commands that bring it back. Ignored files (build output,
.worktreeinclude copies) are not changes: they are deleted with it."
        }
        #[cfg(feature = "harness")]
        "worktrees apply" => {
            "\
Its commits and uncommitted changes land in the checkout's working tree as
uncommitted changes, new, deleted and binary files too; the checkout's index
and HEAD are not touched. Applied, the worktree and its branch are removed,
its final state kept as refs/gruntas/snapshots/<hex> for 30 days. When a file
does not apply cleanly nothing changes, both are kept, and the files are
named. A worktree that changed submodules is not applied. The checkout must
be one of the same repository. Files in .git, .claude, .codex and .gruntas
directories, which an agent's changes leave to you, are applied."
        }
        #[cfg(all(feature = "harness", unix))]
        "server install" => {
            "\
Each command is printed before it runs. On Linux the server is a systemd user
unit, and loginctl enable-linger makes it start at boot and keep running
while you are logged out; where linger needs root the server still runs, and
the record names the sudo command. --login starts it at login instead and
leaves linger alone. On macOS it is a launchd agent, which starts at login.
Run again, it repairs what is missing and changes nothing else."
        }
        #[cfg(feature = "harness")]
        "host" => {
            "\
The daemon is this machine's server, and gruntas server is its name now:
gruntas server says how it is, and gruntas server install starts it at
boot and keeps it running. Not installed, the first gruntas that needs it
starts the daemon, and it exits after ten idle minutes (host.idleMinutes in
config.json, or GRUNTAS_HOST_IDLE seconds)."
        }
        _ => "",
    }
}

/// A heading in the human help, and the commands under it in reading order.
/// `gruntas help` lists the commands under the first four, bar those in
/// `ALL_ONLY`; `gruntas help --all` each with everything under it, and the
/// last heading, which holds what the overview leaves out. Every command the
/// build has sits under exactly one heading. The overview's Start header
/// (`gruntas`, `gruntas -p`, `gruntas -p --resume`) is flags, so not here.
pub const GROUPS: &[(&str, &[&str])] = &[
    (
        "Accounts",
        &[
            #[cfg(feature = "harness")]
            "connect",
            #[cfg(feature = "harness")]
            "disconnect",
            "login",
            "whoami",
            "billing",
        ],
    ),
    (
        "Work",
        &[
            #[cfg(all(feature = "harness", unix))]
            "projects",
            #[cfg(all(feature = "harness", unix))]
            "project",
            #[cfg(feature = "sessions")]
            "sessions",
            #[cfg(all(feature = "harness", unix))]
            "machines",
            #[cfg(all(feature = "harness", unix))]
            "server",
            #[cfg(feature = "harness")]
            "worktrees",
            #[cfg(feature = "harness")]
            "mcp",
            #[cfg(feature = "harness")]
            "trust",
        ],
    ),
    ("Publish", &["push"]),
    (
        "Health",
        &[
            #[cfg(all(feature = "harness", unix))]
            "status",
            "doctor",
            "upgrade",
            "config",
        ],
    ),
    (
        MORE_HEADING,
        &[
            "logout",
            "workspaces",
            #[cfg(all(feature = "harness", unix))]
            "workspace",
            "auth",
            "runs",
            "artifacts",
            "claim",
            "history",
            "verify",
            #[cfg(feature = "harness")]
            "setup",
            #[cfg(feature = "harness")]
            "enrol",
            #[cfg(feature = "harness")]
            "providers",
            #[cfg(feature = "harness")]
            "sync",
            #[cfg(feature = "harness")]
            "devices",
            #[cfg(all(feature = "harness", unix))]
            "backlog",
            #[cfg(feature = "harness")]
            "remote",
            #[cfg(feature = "harness")]
            "telegram",
            #[cfg(feature = "harness")]
            "budget",
            #[cfg(all(feature = "harness", unix))]
            "host",
            #[cfg(all(feature = "harness", unix))]
            "hosts",
            #[cfg(all(feature = "harness", unix))]
            "run",
            #[cfg(all(feature = "harness", unix))]
            "t3",
            #[cfg(all(feature = "harness", unix))]
            "relay",
            #[cfg(all(feature = "harness", unix))]
            "pi",
            #[cfg(all(feature = "harness", unix))]
            "ping",
            #[cfg(all(feature = "harness", unix))]
            "decide",
            #[cfg(all(feature = "harness", unix))]
            "lists",
            #[cfg(all(feature = "harness", unix))]
            "assistant",
            #[cfg(all(feature = "harness", unix))]
            "rules",
            #[cfg(all(feature = "harness", unix))]
            "brief",
            #[cfg(all(feature = "harness", unix))]
            "focus",
            #[cfg(all(feature = "harness", unix))]
            "ok",
            #[cfg(all(feature = "harness", unix))]
            "cluster",
            #[cfg(all(feature = "harness", unix))]
            "instance",
            #[cfg(feature = "sessions")]
            "pricing",
            "help",
        ],
    ),
];

/// `gruntas help` (CLI language D7): twelve commands in four groups, each
/// with the short line the default help says. Bare `gruntas` lists the same
/// groups (D8), and the twelve carry agent notes (`briefs`). A build
/// without a command leaves it out.
pub const DEFAULT_GROUPS: &[(&str, &[(&str, &str)])] = &[
    (
        "Work",
        &[
            ("run", "Start Claude Code, Codex or pi"),
            ("status", "Every session, what needs you first"),
            ("sessions", "Agent sessions on this machine"),
            ("projects", "Projects across your machines"),
        ],
    ),
    (
        "Machines",
        &[
            ("machines", "List, add and remove machines"),
            ("server", "Let this machine take work"),
            ("setup", "Set this machine up"),
        ],
    ),
    (
        "Accounts",
        &[
            ("login", "Sign in to gruntas"),
            ("connect", "Connect a Claude or Codex account"),
        ],
    ),
    (
        "Share and fix",
        &[
            ("push", "Upload a file, get a link"),
            ("doctor", "Check this machine"),
            ("upgrade", "Upgrade gruntas"),
        ],
    ),
];

/// Older names that still run (D7): `(older, what it is now)`. They are in
/// no listing but `help --all`, marked "older name for".
pub const OLDER: &[(&str, &str)] = &[
    ("devices", "machines"),
    ("hosts", "machines"),
    ("host", "server"),
    ("auth", "login"),
    ("machines accept", "server accept"),
    ("uploads", "artifacts"),
];

/// A command's examples for its own help page: at most three.
pub fn examples(path: &str) -> &'static [&'static str] {
    match path {
        "run" => &[
            "gruntas run claude",
            "gruntas run claude --account claude:work",
            "gruntas run codex --unattended \"fix the flaky test\"",
        ],
        "status" => &[
            "gruntas status",
            "gruntas status --detail",
            "gruntas status --watch",
        ],
        "sessions" => &[
            "gruntas sessions new 'fix the login test'",
            "gruntas sessions stop checkout",
            "gruntas sessions show <id>",
        ],
        "projects" => &["gruntas projects", "gruntas project gruntas"],
        "machines" => &[
            "gruntas machines",
            "gruntas machines add user@host",
            "gruntas machines remove studio",
        ],
        "machines add" => &["gruntas machines add user@host", "gruntas machines add"],
        "server" => &[
            "gruntas server status",
            "gruntas server install",
            "gruntas server stop",
        ],
        "setup" => &[
            "gruntas setup",
            "gruntas setup status",
            "gruntas setup --dry-run",
        ],
        "login" => &["gruntas login", "gruntas login --token krowk_sk_..."],
        "connect" => &[
            "gruntas connect anthropic",
            "gruntas connect openai --method api-key --key-stdin",
        ],
        "push" => &[
            "gruntas push shot.png",
            "gruntas push shot.png --private",
            "gruntas push a.png --revises art_...",
        ],
        "doctor" => &["gruntas doctor", "gruntas doctor --fix"],
        "upgrade" => &["gruntas upgrade"],
        _ => &[],
    }
}

/// The heading `gruntas help --all` puts the hidden commands under.
pub const MORE_HEADING: &str = "More";

/// Hidden: still routed, but listed by `gruntas help --all` alone, and marked
/// `hidden` in `gruntas help --json`. The duplicates and the low-level
/// commands; the GitHub Action and scripts call them by name, and nothing
/// about how they run changes.
pub const ALL_ONLY: &[&str] = &[
    #[cfg(all(feature = "harness", unix))]
    "backlog",
    "logout",
    "workspaces",
    #[cfg(all(feature = "harness", unix))]
    "workspace",
    "auth",
    "runs",
    "artifacts",
    "claim",
    "history",
    "verify",
    #[cfg(feature = "harness")]
    "setup",
    #[cfg(feature = "harness")]
    "enrol",
    #[cfg(feature = "harness")]
    "providers",
    #[cfg(feature = "harness")]
    "sync",
    #[cfg(feature = "harness")]
    "devices",
    #[cfg(feature = "harness")]
    "remote",
    #[cfg(feature = "harness")]
    "telegram",
    #[cfg(feature = "harness")]
    "budget",
    #[cfg(all(feature = "harness", unix))]
    "host",
    #[cfg(all(feature = "harness", unix))]
    "hosts",
    #[cfg(all(feature = "harness", unix))]
    "run",
    #[cfg(all(feature = "harness", unix))]
    "t3",
    #[cfg(all(feature = "harness", unix))]
    "relay",
    #[cfg(all(feature = "harness", unix))]
    "pi",
    #[cfg(all(feature = "harness", unix))]
    "ping",
    #[cfg(all(feature = "harness", unix))]
    "decide",
    #[cfg(all(feature = "harness", unix))]
    "lists",
    #[cfg(all(feature = "harness", unix))]
    "assistant",
    #[cfg(all(feature = "harness", unix))]
    "rules",
    #[cfg(all(feature = "harness", unix))]
    "brief",
    #[cfg(all(feature = "harness", unix))]
    "focus",
    #[cfg(all(feature = "harness", unix))]
    "ok",
    #[cfg(all(feature = "harness", unix))]
    "cluster",
    #[cfg(all(feature = "harness", unix))]
    "instance",
    #[cfg(feature = "sessions")]
    "pricing",
    "help",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_in_the_build_sits_under_exactly_one_heading() {
        let c = catalog("dev");
        let mut listed: Vec<&str> = GROUPS
            .iter()
            .flat_map(|(_, names)| names.iter().copied())
            .collect();
        // The agent build's catalog still names what it leaves out, so a
        // command from another build is refused as not in this one.
        let mut commands: Vec<&str> = c
            .commands
            .iter()
            .map(|c| c.name.as_str())
            .filter(|n| cfg!(feature = "sessions") || !matches!(*n, "sessions" | "pricing"))
            .collect();
        listed.sort_unstable();
        commands.sort_unstable();
        assert_eq!(listed, commands);
        assert!(ALL_ONLY.iter().all(|n| listed.contains(n)));
    }

    /// D12: the overview lists these and no others, in this order.
    #[test]
    fn the_overview_lists_exactly_the_short_list() {
        let c = catalog("dev");
        let shown: Vec<&str> = GROUPS
            .iter()
            .filter(|(title, _)| *title != MORE_HEADING)
            .flat_map(|(_, names)| names.iter().copied())
            .filter(|n| !ALL_ONLY.contains(n))
            .collect();
        let want: &[&str] = if cfg!(feature = "harness") {
            &[
                "connect",
                "disconnect",
                "login",
                "whoami",
                "billing",
                "projects",
                "project",
                "sessions",
                "machines",
                "server",
                "worktrees",
                "mcp",
                "trust",
                "push",
                "status",
                "doctor",
                "upgrade",
                "config",
            ]
        } else {
            &[
                "login", "whoami", "billing", "sessions", "push", "doctor", "upgrade", "config",
            ]
        };
        let want: Vec<&str> = want
            .iter()
            .copied()
            .filter(|n| {
                cfg!(unix) || !["projects", "project", "machines", "server", "status"].contains(n)
            })
            .filter(|n| cfg!(feature = "sessions") || *n != "sessions")
            .collect();
        assert_eq!(shown, want);
        // The catalog says the same: every other command is hidden.
        // (A build without `sessions` still names `sessions` and `pricing`.)
        for cmd in c.commands.iter().filter(|c| {
            cfg!(feature = "sessions") || !matches!(c.name.as_str(), "sessions" | "pricing")
        }) {
            assert_eq!(
                cmd.hidden,
                !shown.contains(&cmd.name.as_str()),
                "{}",
                cmd.name
            );
        }
    }

    #[test]
    fn help_json_carries_a_hidden_flag_for_every_command() {
        let v = serde_json::to_value(catalog("dev")).unwrap();
        fn walk(commands: &serde_json::Value) {
            for c in commands.as_array().unwrap() {
                assert!(c["hidden"].is_boolean(), "{}", c["name"]);
                if let Some(subs) = c.get("subcommands") {
                    walk(subs);
                }
            }
        }
        walk(&v["commands"]);
    }

    /// Hidden is not removed: the router still has an arm for every hidden
    /// command, since the GitHub Action and scripts call them by name.
    /// (Running them would start daemons and reach the network, so the
    /// router's own source is read.)
    #[test]
    fn every_hidden_command_still_routes() {
        let source = include_str!("mod.rs");
        // Only the router's own match arms: the flag checks elsewhere in the
        // file spell the same words.
        let router: Vec<&str> = source[source.find("fn dispatch(").unwrap()..]
            .lines()
            .filter(|l| l.contains("=>"))
            .collect();
        let c = catalog("dev");
        let mut checked = 0;
        for leaf in c.leaves().iter().filter(|l| l.hidden && l.name != "help") {
            let words: Vec<String> = leaf.name.split(' ').map(|w| format!("\"{w}\"")).collect();
            let arm = format!("[{}", words.join(", "));
            let alone = format!("[{}]", words.join(", "));
            assert!(
                router
                    .iter()
                    .any(|l| l.contains(&arm) || l.contains(&alone)),
                "no route for hidden `gruntas {}`",
                leaf.name
            );
            checked += 1;
        }
        assert!(checked >= 10, "{checked}");
        // `help` routes before dispatch.
        assert!(source.contains("positionals[0] == \"help\""));
    }

    /// The old names of the server's commands (D10), as a message or a
    /// help text would teach them.
    const OLD_SERVER_NAMES: [&str; 6] = [
        "gruntas machines always-on",
        "gruntas host enable",
        "gruntas host disable",
        "gruntas host status",
        "gruntas host stop",
        "gruntas host serve",
    ];

    fn says_an_old_server_name(text: &str) -> Option<&'static str> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        OLD_SERVER_NAMES.into_iter().find(|old| text.contains(old))
    }

    /// R-SRV-13: no help names an old server command but the hidden
    /// aliases' own entries — every visible command's usage, summary,
    /// arguments and flags, and every long help text.
    #[test]
    fn r_srv_13_no_help_names_an_old_server_command() {
        fn walk(c: &Command, path: &str) {
            let name = if path.is_empty() {
                c.name.clone()
            } else {
                format!("{path} {}", c.name)
            };
            assert_eq!(
                says_an_old_server_name(about(&name)),
                None,
                "the long help of `gruntas {name}`"
            );
            if !c.hidden {
                let own = serde_json::to_string(&Command {
                    subcommands: Vec::new(),
                    ..c.clone()
                })
                .unwrap();
                assert_eq!(
                    says_an_old_server_name(&own),
                    None,
                    "`gruntas {name}`: {own}"
                );
            }
            for sub in &c.subcommands {
                walk(sub, &name);
            }
        }
        for c in &catalog("dev").commands {
            walk(c, "");
        }
    }

    /// R-SRV-13: no message names an old server command. Read from the
    /// sources, outside comments, tests and the catalog's alias entries,
    /// with lines joined so a name wrapped across two is found. The
    /// protocol's doc comments are read too: the harness's JSON Schema
    /// publishes them.
    #[test]
    fn r_srv_13_no_message_names_an_old_server_command() {
        fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    sources(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        for (dir, docs) in [
            ("src", false),
            ("../gruntas-harness/src", false),
            ("../gruntas-core/src", true),
        ] {
            let mut found = Vec::new();
            sources(&root.join(dir), &mut found);
            files.extend(found.into_iter().map(|f| (f, docs)));
        }
        assert!(files.len() > 50, "{}", files.len());
        for (file, docs) in files {
            let source = std::fs::read_to_string(&file).unwrap();
            let code = source.split("mod tests {").next().unwrap();
            let said: Vec<&str> = code
                .lines()
                .map(str::trim)
                .filter(|l| {
                    (!l.starts_with("//") || (docs && l.starts_with("///")))
                        && !l.contains("cmd(\"")
                })
                .collect();
            assert_eq!(
                says_an_old_server_name(&said.join(" ")),
                None,
                "{}",
                file.display()
            );
        }
    }

    /// Hidden names, groups and leaves alike, as the words typed after
    /// `gruntas`. A command under a hidden group is hidden too.
    fn hidden_names(c: &Command, path: &str, inherited: bool, out: &mut Vec<String>) {
        let name = if path.is_empty() {
            c.name.clone()
        } else {
            format!("{path} {}", c.name)
        };
        let hidden = inherited || c.hidden;
        if hidden && name != "help" {
            out.push(name.clone());
        }
        for sub in &c.subcommands {
            hidden_names(sub, &name, hidden, out);
        }
    }

    /// Whether `rest` begins with `word`, as whole words.
    fn starts_with_word(rest: &str, word: &str) -> bool {
        rest.strip_prefix(word).is_some_and(|after| {
            !after
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '-' || c == '_')
        })
    }

    /// Hidden commands with a visible one that does the same, as (the words a
    /// hint types after `gruntas`, the visible command). A hint naming one is an
    /// offence, unless `HIDDEN_HINTS_KEPT` covers it.
    const HIDDEN_HINT_FIXES: &[(&str, &str)] = &[
        ("sync init", "gruntas"),
        ("sync join", "gruntas"),
        ("sync status", "gruntas machines"),
        ("sync take", "gruntas sessions take"),
        ("sync attach", "gruntas sessions attach"),
        ("sync new", "gruntas sessions new"),
        ("sync sessions", "gruntas sessions"),
        ("sync host", "gruntas server"),
        ("sync recovery", "gruntas machines recovery"),
        ("sync", "gruntas, gruntas machines or gruntas sessions"),
        ("devices", "gruntas machines"),
        ("hosts", "gruntas machines"),
        ("host", "gruntas server"),
        ("machines always-on", "gruntas server install"),
        ("auth login", "gruntas login"),
        ("artifacts create", "gruntas push"),
        ("providers add", "gruntas connect"),
    ];

    /// `sessions sync` has no row above on purpose: it refreshes the local session
    /// store, which no visible command does, so naming it is never an offence.
    /// Hints a visible command cannot replace, and a hidden command's own usage,
    /// as (the words typed after `gruntas`, why). A phrase covers a fix's name
    /// when it is at least as long.
    const HIDDEN_HINTS_KEPT: &[(&str, &str)] = &[
        (
            "sync recover",
            "the twelve words of the recovery kit, on a new machine, have no visible command in this build",
        ),
        (
            "sync init --start-over",
            "starting over, when every device and the kit are lost, has no visible command in this build",
        ),
        (
            "host attach",
            "the local daemon's own attach, which follows a turn the daemon runs here; no visible command does that in this build",
        ),
        (
            "providers add <provider> [--name N] [--api-key-env VAR]",
            "the usage line of the hidden `providers add` entry itself, which still takes these flags",
        ),
    ];

    /// The hidden names in `text`, after `gruntas`, that have a visible fix and
    /// no kept phrase covering them.
    fn unkept_fixable(text: &str) -> Vec<&'static str> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut found = Vec::new();
        for (at, _) in text.match_indices("gruntas ") {
            let rest = &text[at + "gruntas ".len()..];
            let Some((name, _)) = HIDDEN_HINT_FIXES
                .iter()
                .filter(|(name, _)| starts_with_word(rest, name))
                .max_by_key(|(name, _)| name.len())
            else {
                continue;
            };
            let kept = HIDDEN_HINTS_KEPT
                .iter()
                .any(|(phrase, _)| phrase.len() >= name.len() && starts_with_word(rest, phrase));
            if !kept {
                found.push(*name);
            }
        }
        found
    }

    /// R-ONB-17: no user-facing hint names a hidden command where a visible one
    /// fixes it. Hidden commands stay routed (the Action, scripts and old names
    /// call them), so this checks the text: the visible commands' help, then
    /// every source line outside comments and tests. The protocol's doc
    /// comments are read too, since the harness's JSON Schema publishes them.
    #[test]
    fn r_onb_17_no_hint_names_a_hidden_command_a_visible_one_replaces() {
        let c = catalog("dev");
        let mut hidden = Vec::new();
        for top in &c.commands {
            hidden_names(top, "", false, &mut hidden);
        }
        assert!(hidden.len() >= 10, "{hidden:?}");
        for (name, _) in HIDDEN_HINT_FIXES {
            assert!(
                hidden.iter().any(|h| h == name),
                "`{name}` is not a hidden command"
            );
        }
        for (phrase, _) in HIDDEN_HINTS_KEPT {
            assert!(
                hidden.iter().any(|h| starts_with_word(phrase, h)),
                "`{phrase}` names no hidden command"
            );
        }

        let mut offences: Vec<String> = Vec::new();
        let mut check = |file: &str, text: &str| {
            for name in unkept_fixable(text) {
                offences.push(format!("{file}: `gruntas {name}`: {text}"));
            }
        };

        for leaf in c.leaves().iter().filter(|l| !l.hidden) {
            check(
                "catalog help",
                &format!("{} {} {}", leaf.usage, about(&leaf.name), leaf.summary),
            );
        }

        fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    sources(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        for (dir, docs) in [
            ("src", false),
            ("../gruntas-harness/src", false),
            ("../gruntas-core/src", true),
            ("../gruntas-api/src", false),
            ("../gruntas-devregistry/src", false),
        ] {
            let mut found = Vec::new();
            sources(&root.join(dir), &mut found);
            files.extend(found.into_iter().map(|f| (f, docs)));
        }
        assert!(files.len() > 50, "{}", files.len());
        for (file, docs) in files {
            let source = std::fs::read_to_string(&file).unwrap();
            let code = source.split("mod tests {").next().unwrap();
            let lines: Vec<&str> = code
                .lines()
                .map(str::trim)
                .filter(|l| {
                    (!l.starts_with("//") || (docs && l.starts_with("///")))
                        && !l.contains("cmd(\"")
                })
                .collect();
            let name = file
                .strip_prefix(root)
                .unwrap_or(&file)
                .display()
                .to_string();
            // Each line, and each line with the next: a name wrapped across two.
            for line in &lines {
                check(&name, line);
            }
            for pair in lines.windows(2) {
                check(&name, &pair.join(" "));
            }
        }
        offences.sort();
        offences.dedup();
        assert!(
            offences.is_empty(),
            "{} hint(s) name a hidden command with a visible fix:\n{}",
            offences.len(),
            offences.join("\n")
        );
    }

    #[test]
    fn the_core_flags_come_first() {
        assert_eq!(core_flags().len(), CORE_FLAGS);
        assert_eq!(catalog("dev").global_flags[CORE_FLAGS - 1].name, "agents");
    }

    #[test]
    fn find_resolves_groups_leaves_and_arguments() {
        let c = catalog("dev");
        let words = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(
            c.find(&words("artifacts attach")).unwrap().name,
            "artifacts attach"
        );
        assert_eq!(c.find(&words("artifacts")).unwrap().subcommands.len(), 6);
        assert_eq!(c.find(&words("push shot.png")).unwrap().name, "push");
        assert!(c.find(&words("artifacts bogus")).is_none());
        // The older name is not in the catalog; `canonical` puts it back.
        assert!(c.find(&words("uploads")).is_none());
        assert_eq!(
            c.find(&canonical(&words("uploads attach"))).unwrap().name,
            "artifacts attach"
        );
        assert_eq!(canonical(&words("push uploads")), words("push uploads"));
    }
}
