//! The human help and the greeting. The command lists are rendered from the
//! catalog under the headings in `GROUPS`, a command's own help from its
//! entry and its `about`; the topics are what belongs to no one command.

use super::catalog::{self, BOOL, Catalog, Command, Flag, GROUPS};

/// The Gruntas mark: the pixel-G monogram of `.github/logo.svg`, its
/// four-by-four grid two grid rows to a text row so a square stays square.
const MARK: [&str; 2] = ["█▀▀▀", "█▄██"];

/// What every page is held to, so nothing wraps on a standard terminal.
const COLUMNS: usize = 80;

/// The greeting's line under the name: the catalog's summary, as a sentence.
#[cfg(feature = "harness")]
const TAGLINE: &str = "Run your coding agents across every machine and account";
#[cfg(not(feature = "harness"))]
const TAGLINE: &str = "Permalinks for agent output";

fn banner(version: &str) -> String {
    format!(
        "\n{}\n{}\n\nGruntas {version}\n{TAGLINE}\n\n",
        MARK[0], MARK[1]
    )
}

const GREETING_HINTS: &[(&str, &str)] = &[
    (
        "gruntas push screenshot.png",
        "Upload a file, get a link: no key, lasts a day",
    ),
    (
        "gruntas login --token …",
        "Add a key: uploads keep, group under runs",
    ),
    (
        "gruntas help",
        "The commands; --all for every one, --json as data",
    ),
];

/// What `gruntas` alone says: the first upload, the key that makes uploads
/// keep, and where the rest is.
pub fn greeting(version: &str) -> String {
    // Unwrapped, as it always was: a hint is one line.
    let mut out = banner(version);
    for (hint, why) in GREETING_HINTS {
        out += &format!("  {hint:<25}  {why}\n");
    }
    out
}

/// Where the files live, which only the running process knows.
pub struct Files<'a> {
    pub credentials: &'a str,
    pub config: &'a str,
}

const ALL_MORE: &[(&str, &str)] = &[
    (
        "gruntas help <command>",
        "A command's own flags and explanation",
    ),
    (
        "gruntas help topics",
        "Flags, exit codes, environment, workspaces, links",
    ),
    (
        "gruntas help agents",
        "For AI agents and scripts: the output contract",
    ),
    (
        "gruntas help --json",
        "The whole surface as data, for tooling",
    ),
];

/// The four groups of the default help (D7), a line each for bare
/// `gruntas` (D8): `Work       run · status · sessions · projects`. Only
/// the commands this build has.
pub fn group_lines(c: &Catalog, colour: bool) -> Vec<String> {
    let has = |name: &str| c.commands.iter().any(|cmd| cmd.name == name);
    let dot = crate::output::ui::dot(colour);
    catalog::DEFAULT_GROUPS
        .iter()
        .map(|(title, cmds)| {
            (
                title,
                cmds.iter()
                    .filter(|(n, _)| has(n))
                    .map(|(n, _)| *n)
                    .collect::<Vec<_>>(),
            )
        })
        .filter(|(_, names)| !names.is_empty())
        .map(|(title, names)| format!("{title:<15}{}", names.join(&format!(" {dot} "))))
        .collect()
}

/// The lines at the foot of the default help.
const FOOT: &[(&str, &str)] = &[
    ("gruntas help <command>", "one command"),
    ("gruntas help --all", "every command"),
    ("gruntas <command> --agents", "how an agent drives it"),
];

/// `gruntas help` (D7): twelve commands in four groups, and where the rest
/// is. With `all`, every command and subcommand, older names marked.
pub fn help(c: &Catalog, all: bool, colour: bool) -> String {
    if all {
        return help_all(c, colour);
    }
    let has = |name: &str| c.commands.iter().any(|cmd| cmd.name == name);
    let mut out = format!("gruntas {}\n", c.version);
    for (title, cmds) in catalog::DEFAULT_GROUPS {
        let shown: Vec<&(&str, &str)> = cmds.iter().filter(|(n, _)| has(n)).collect();
        if shown.is_empty() {
            continue;
        }
        heading(&mut out, title, colour);
        for (name, line) in shown {
            row(&mut out, "  ", 11, &bold(colour, name), line);
        }
    }
    out.push('\n');
    for (cmd, what) in FOOT {
        out += &format!(
            "  {}{}  {}\n",
            bold(colour, cmd),
            " ".repeat(26 - cmd.len()),
            crate::output::paint(colour, crate::output::DIM, what)
        );
    }
    out.pop();
    out
}

/// What an older name now is, when `name` is one: the same words under
/// the new name where the catalog has them (`devices remove` is `machines
/// remove`), else the new name. A subcommand the new name lacks keeps its
/// own summary: it is not an older name.
fn older(c: &Catalog, name: &str) -> Option<String> {
    // `devices list` prints the signed list, browsers too: its own command.
    if name == "devices list" {
        return None;
    }
    let (old, now) = catalog::OLDER
        .iter()
        .find(|(old, _)| *old == name || name.starts_with(&format!("{old} ")))?;
    let rest = name[old.len()..].trim();
    if rest.is_empty() {
        return Some((*now).to_string());
    }
    let words: Vec<String> = now
        .split(' ')
        .chain(rest.split(' '))
        .map(str::to_string)
        .collect();
    c.find(&words)
        .filter(|found| {
            found.name.split(' ').count() == words.len()
                || found.subcommands.is_empty() && words.len() == 1
        })
        .map(|_| words.join(" "))
}

/// `gruntas help --all`: every command and subcommand on a line, under the
/// help's headings, older names marked "older name for".
fn help_all(c: &Catalog, colour: bool) -> String {
    let mut out = format!(
        "gruntas {} {} every command\n",
        c.version,
        crate::output::ui::dot(colour)
    );
    let leaves = c.leaves();
    for (title, names) in GROUPS {
        heading(&mut out, title, colour);
        for name in *names {
            for leaf in leaves
                .iter()
                .filter(|l| l.name.split(' ').next() == Some(name))
            {
                let said = match older(c, &leaf.name) {
                    Some(now) => format!("older name for gruntas {now}"),
                    None => leaf.summary.to_string(),
                };
                let label = format!("  {:<23}", leaf.name);
                let hang = " ".repeat(label.len());
                for line in wrapped(&said, 72, &label, &hang) {
                    out += &line;
                    out.push('\n');
                }
            }
        }
    }
    out.push('\n');
    rows(&mut out, "", 22, ALL_MORE);
    out.pop();
    out
}

/// What belongs to no one command. `workspaces` is the command's own help,
/// which carries it; the rest are written here.
pub const TOPICS: &[(&str, &str)] = &[
    ("agents", "Driving gruntas from an AI agent or a script"),
    ("flags", "The flags every command takes"),
    ("exit-codes", "What each exit code means"),
    ("environment", "Environment variables, and where files live"),
    ("workspaces", "Which stored key a command uses"),
    ("links", "Naming an upload or a run by any link to it"),
    #[cfg(all(feature = "harness", unix))]
    (
        "tailscale",
        "How gruntas finds your machines over Tailscale",
    ),
];

/// `gruntas help topics`.
pub fn topics(colour: bool) -> String {
    let mut out = format!("{}\n", bold(colour, "Topics"));
    rows(&mut out, "  ", 13, TOPICS);
    out + "\ngruntas help <topic>"
}

const EXIT_CODES: &str = "  0  It worked.
  1  The command was wrong, or gruntas failed on its own. Also anything
     unclassified.
  2  Not found: no such artifact or run in this workspace, or no such
     endpoint.
  3  Refused for want of credentials: no key, a key the registry rejects, a
     browser login somebody denied or that nothing on CI could approve, or no
     claim token where that is the only authority (a claim token the registry
     does not recognise is 2, since it answers that as no such record).
  4  Refused by the registry on the request or the state of things: retrying
     unchanged answers the same. Also a session over its sessions budget.
  5  Rate limited: wait and retry.
  6  The bytes did not move: the registry or object storage could not be
     reached.
  7  The registry failed on its side, or answered something unreadable. Also
     a login page gruntas will not open, which is the same news.
  8  Gone: the artifact expired or was taken down, or a browser login lapsed
     before anybody approved it. No retry brings any of them back.
130  Ctrl-C at a question: cancelled, and nothing changed.";

/// `gruntas help agents`: what an agent needs to drive gruntas without reading
/// every page — how a result comes back, how a failure does, and which
/// command answers which question. Written for a model's context window.
fn agents(colour: bool) -> String {
    let mut out = String::from(AGENTS_OUTPUT);
    heading(&mut out, "Exit codes", colour);
    out += AGENTS_EXIT;
    heading(&mut out, "Tasks", colour);
    rows(&mut out, "  ", 33, AGENT_TASKS);
    heading(&mut out, "Discover more", colour);
    rows(&mut out, "  ", 33, AGENT_DISCOVER);
    out.pop();
    out
}

const AGENTS_OUTPUT: &str = "\
Stdout decides the format. When it is not a terminal, most commands answer
with one JSON envelope on stdout, and every failure is one on stderr. Some
print the bare record instead (machines, doctor, cluster, project name):
read ok when it is there. auth token, --version and run --unattended print
text; -p takes --output-format json; help, setup and server logs print text
unless given --json; project follow, mute, publish and workspace use --here
print a sentence. Running under an agent changes no format: machines add and
setup do look at who runs them. --format human asks for the screens, --quiet
drops the envelope, and --jq filters it with no jq binary needed.

Stdin and stderr decide whether a question is asked: with either not a
terminal, none is. A few read what is piped in: sync recover's words,
workspace join's code and mcp login's pasted address. Give them stdin you
mean, or none.

  {\"ok\": true, \"data\": {…}, \"summary\": \"…\", \"breadcrumbs\": [{…}]}
  {\"ok\": false, \"error\": {\"error\": \"<code>\", \"message\": \"…\",
    \"fix_command\": \"gruntas …\" or null, \"question\": {…} or null,
    \"fix\": \"…\", \"retryable\": false}}

Every error carries message (the line a person reads), and fix_command: a
command to run as it is, or null when none is. Run only fix_command. fix
stays: it holds the command when there is one, else what to do, in words.

A question gruntas would ask is answered by its flag, then the flag's
environment variable, then a default where that is safe. With none of
those it fails needs_answer: question names the flag that answers it, with
its kind, message, default and choices (some commands still fail
bad_argument or missing_argument naming the flag). A question about who can
read the person's sessions takes no flag and fails confirmation_required
off a terminal: ask the person to run it.

gruntas <command> --agents prints how to drive a command as JSON, and runs
nothing: usage, arguments, flags, its questions and what answers each,
notes, its errors and their exit codes.
";

const AGENTS_EXIT: &str =
    "  0 ok · 1 the command was wrong, or needs_answer · 2 not found · 3 credentials
  4 refused · 5 rate limited · 6 unreachable · 7 registry failed · 8 gone
  Retry on 5 and 6; change the command on 1, 2 and 4. gruntas help exit-codes
  says more.
";

const AGENT_TASKS: &[(&str, &str)] = &[
    (
        "gruntas push <file> --json",
        "Publish a file; paste its .paste.markdown",
    ),
    (
        "gruntas runs start --title \"…\"",
        "Open a run for several pushes (needs a key)",
    ),
    ("gruntas push <file> --run <run>", "Add a file to that run"),
    ("gruntas whoami", "Which key and workspace are in use"),
    #[cfg(feature = "harness")]
    (
        "gruntas -p \"<prompt>\" --output-format json",
        "Run one prompt headless; the result as JSON",
    ),
    #[cfg(feature = "harness")]
    (
        "gruntas providers list --check",
        "Which models are connected and ready",
    ),
    #[cfg(all(feature = "harness", unix))]
    (
        "gruntas status --json",
        "Every agent on your machines: state, health, quiet for",
    ),
    #[cfg(feature = "sessions")]
    (
        "gruntas sessions",
        "Agent sessions on this machine, newest first",
    ),
    ("gruntas doctor", "What is wrong with the setup"),
];

const AGENT_DISCOVER: &[(&str, &str)] = &[
    (
        "gruntas <command> --agents",
        "How to drive one command, run nothing",
    ),
    (
        "gruntas help --json",
        "Every command, argument and flag, as data",
    ),
    (
        "gruntas help <command> --json",
        "One command's arguments and flags",
    ),
    (
        "gruntas help <command>",
        "The same, with what the command is for",
    ),
];

const LINKS: &str = "\
Wherever an artifact or a run is named (a positional, or --run) a link that
carries it does just as well: the card page, the CDN URL under it, or anything
else gruntas printed. A link carrying no slug of the kind the command wants, or
two different ones, is refused before anything is sent.";

/// A topic's page, or None for a name that is not one.
pub fn topic(name: &str, c: &Catalog, files: &Files, colour: bool) -> Option<String> {
    let (_, summary) = TOPICS.iter().find(|(n, _)| *n == name)?;
    let mut out = format!(
        "{}\n",
        bold(colour, &format!("gruntas help {name}: {summary}"))
    );
    match name {
        "agents" => out += &format!("\n{}\n", agents(colour)),
        "flags" => {
            heading(&mut out, "Global flags", colour);
            flag_rows(&mut out, 0, &c.global_flags[..catalog::CORE_FLAGS]);
            #[cfg(feature = "harness")]
            {
                heading(&mut out, "Agent flags (gruntas, gruntas -p)", colour);
                flag_rows(&mut out, 0, &c.global_flags[catalog::CORE_FLAGS..]);
            }
        }
        "exit-codes" => {
            heading(&mut out, "Exit codes", colour);
            out += &format!("{EXIT_CODES}\n");
        }
        "environment" => {
            heading(&mut out, "Environment", colour);
            for e in &c.environment {
                let why = if e.default.is_empty() {
                    e.usage.to_string()
                } else {
                    format!("{} (default {})", e.usage, e.default)
                };
                row(&mut out, "  ", 23, e.name, &why);
            }
            out += &format!(
                "\nWhich registry: --dev, then GRUNTAS_API_URL, then GRUNTAS_DEV, then the default.\n\n{}\n  Credentials live in {} (0600).\n  Everything else gruntas keeps is beside them: ~/.gruntas, or GRUNTAS_HOME.\n  Config lives in {}, and per repository in\n  <git-root>/.gruntas/config.json.\n",
                bold(colour, "Files"),
                files.credentials,
                files.config,
            );
        }
        "links" => out += &format!("\n{LINKS}\n"),
        #[cfg(all(feature = "harness", unix))]
        "tailscale" => out += &format!("\n{}\n", catalog::TAILSCALE_ABOUT),
        _ => return None,
    }
    out.pop();
    Some(out)
}

fn heading(out: &mut String, title: &str, colour: bool) {
    out.push('\n');
    out.push_str(&bold(colour, title));
    out.push('\n');
}

fn bold(colour: bool, s: &str) -> String {
    crate::output::paint(colour, crate::output::BOLD, s)
}

/// Rows of a label and what it says, the text starting `width` columns in.
fn rows(out: &mut String, indent: &str, width: usize, rows: &[(&str, &str)]) {
    for (label, why) in rows {
        row(out, indent, width, label, why);
    }
}

/// One label and what it means, the meaning wrapped under itself so no line
/// passes 80 columns; a label too wide for its column gets a line of its own.
fn row(out: &mut String, indent: &str, width: usize, label: &str, text: &str) {
    if text.is_empty() {
        *out += &format!("{indent}{label}\n");
        return;
    }
    let mut label = label;
    if label.chars().count() + 2 > width {
        wrap(out, indent, indent.len() + 4, label);
        label = "";
    }
    wrap(
        out,
        &format!("{indent}{label:<width$}"),
        indent.len() + width,
        text,
    );
}

/// `text` on lines of at most 80 columns, the first after `first` and the
/// rest `hang` columns in.
fn wrap(out: &mut String, first: &str, hang: usize, text: &str) {
    out.push_str(first);
    let mut used = first.chars().count();
    let mut fresh = true;
    for word in text.split(' ') {
        let wide = word.chars().count();
        if !fresh && used + 1 + wide > COLUMNS {
            out.push('\n');
            for _ in 0..hang {
                out.push(' ');
            }
            used = hang;
            fresh = true;
        }
        if !fresh {
            out.push(' ');
            used += 1;
        }
        out.push_str(word);
        used += wide;
        fresh = false;
    }
    out.push('\n');
}

fn flag_rows(out: &mut String, width: usize, flags: &[Flag]) {
    let width = flags
        .iter()
        .map(|f| flag_label(f).chars().count() + 2)
        .max()
        .unwrap_or(0)
        .clamp(width, 28);
    for f in flags {
        row(out, "  ", width, &flag_label(f), &f.usage);
    }
}

/// The most lines a command's own help has (D7).
pub const PAGE_LINES: usize = 24;

/// One command's own help (D7), at most 24 lines: name and summary, usage,
/// its subcommands or arguments, flags as room allows, up to three
/// examples, and the line for agents. Everything else is
/// `gruntas help <command> --all`.
pub fn command_help(cmd: &Command, colour: bool) -> String {
    let title = format!("gruntas {}", cmd.name);
    let mut head = if title.len() + 3 + cmd.summary.chars().count() <= 72 {
        vec![format!(
            "{} {} {}",
            bold(colour, &title),
            crate::output::ui::dot(colour),
            cmd.summary
        )]
    } else {
        vec![bold(colour, &title), cmd.summary.to_string()]
    };
    if !cmd.usage.is_empty() {
        head.push(String::new());
        head.extend(wrapped(cmd.usage, 72, "  ", "      "));
    }
    let examples = catalog::examples(&cmd.name);
    let agents = format!(
        "For agents: {}",
        bold(colour, &format!("gruntas {} --agents", cmd.name))
    );
    let foot_of = |n: usize| {
        let mut foot = Vec::new();
        if n > 0 {
            foot.push(String::new());
            foot.push("Examples".to_string());
            foot.extend(examples.iter().take(n).map(|e| format!("  {e}")));
        }
        foot.push(String::new());
        foot.push(agents.clone());
        foot
    };
    // What is listed: subcommands for a group, else arguments then flags.
    let mut listed: Vec<(String, String)> = Vec::new();
    let title;
    if cmd.subcommands.iter().any(|s| !s.hidden) {
        title = "Commands";
        listed.extend(
            cmd.subcommands
                .iter()
                .filter(|s| !s.hidden)
                .map(|s| (s.name.clone(), s.summary.to_string())),
        );
    } else {
        title = "Arguments and flags";
        listed.extend(
            cmd.args
                .iter()
                .map(|a| (arg_label(a), a.summary.to_string())),
        );
        listed.extend(
            cmd.flags
                .iter()
                .map(|f| (flag_label(f), first_clause(&f.usage))),
        );
    }
    // A group's own flags are behind --all, said in a line.
    let flags_line = (!cmd.subcommands.is_empty() && !cmd.flags.is_empty())
        .then(|| format!("  Its flags: gruntas help {} --all", cmd.name));
    // Examples first; only a group's commands (which are what it is) push
    // examples out, down to one, and past that its commands, like a
    // command's flags, overflow into `+ N more`.
    let mut shown_examples = examples.len().min(3);
    let extra = usize::from(flags_line.is_some());
    while title == "Commands"
        && shown_examples > 1
        && listed.len() + extra
            > PAGE_LINES.saturating_sub(head.len() + foot_of(shown_examples).len() + 2)
    {
        shown_examples -= 1;
    }
    let foot = foot_of(shown_examples);
    let room = PAGE_LINES.saturating_sub(head.len() + foot.len() + 2 + extra);
    let mut body = Vec::new();
    if !listed.is_empty() {
        body.push(String::new());
        body.push(title.to_string());
        let shown = if listed.len() > room {
            room.saturating_sub(1)
        } else {
            listed.len()
        };
        let width = listed
            .iter()
            .take(shown)
            .map(|(l, _)| l.chars().count())
            .max()
            .unwrap_or(0)
            .min(26);
        for (label, what) in listed.iter().take(shown) {
            body.push(clip(&format!("  {label:<width$}  {what}"), 72));
        }
        if listed.len() > shown {
            body.push(format!(
                "  + {} more: gruntas help {} --all",
                listed.len() - shown,
                cmd.name
            ));
        }
    }
    body.extend(flags_line);
    [head, body, foot].concat().join("\n")
}

/// What a flag's usage says first, up to its first full stop or colon.
fn first_clause(usage: &str) -> String {
    // "With -p: …" and "With --revises: …" say when, not what: past them.
    let usage = match usage.split_once(": ") {
        Some((when, rest)) if when.starts_with("With -") => rest,
        _ => usage,
    };
    // "e.g." is no full stop.
    let shielded = usage.replace("e.g. ", "e\u{1}g\u{1} ");
    let cut = [". ", ": ", "; ", ", or ", " ("]
        .iter()
        .filter_map(|sep| shielded.find(sep))
        .min()
        .unwrap_or(shielded.len());
    shielded[..cut].trim_end_matches('.').replace('\u{1}', ".")
}

/// `text` in lines of at most `n` columns, the first after `first`, the
/// rest after `hang`.
fn wrapped(text: &str, n: usize, first: &str, hang: &str) -> Vec<String> {
    let mut lines = vec![first.to_string()];
    for word in text.split(' ') {
        let last = lines.last_mut().expect("one line at least");
        let fresh = last.trim().is_empty();
        if !fresh && last.chars().count() + 1 + word.chars().count() > n {
            lines.push(format!("{hang}{word}"));
        } else {
            if !fresh {
                last.push(' ');
            }
            last.push_str(word);
        }
    }
    lines
}

/// A line cut to `n` columns, with an ellipsis where it was cut.
fn clip(line: &str, n: usize) -> String {
    if line.chars().count() <= n {
        return line.to_string();
    }
    line.chars().take(n - 1).collect::<String>() + "…"
}

/// `gruntas help <command> --all`: everything the catalog says of it, the
/// long explanation included.
pub fn command_long(cmd: &Command, globals: &[Flag], colour: bool) -> String {
    // The title and the `about` are held under 80 columns by the tests below;
    // only a usage runs long enough to need wrapping.
    let title = format!(
        "gruntas {} {} {}",
        cmd.name,
        crate::output::ui::dot(colour),
        cmd.summary
    );
    let mut out = if title.chars().count() <= COLUMNS {
        format!("{}\n", bold(colour, &title))
    } else {
        format!(
            "{}\n{}\n",
            bold(colour, &format!("gruntas {}", cmd.name)),
            cmd.summary
        )
    };
    if !cmd.usage.is_empty() {
        heading(&mut out, "Usage", colour);
        wrap(&mut out, "  ", 6, cmd.usage);
    }
    let about = catalog::about(&cmd.name);
    if !about.is_empty() {
        out += &format!("\n{about}\n");
    }
    if cmd.subcommands.iter().any(|s| !s.hidden) {
        heading(
            &mut out,
            &format!("Commands (gruntas {} …)", cmd.name),
            colour,
        );
        let prefix = format!("gruntas {} ", cmd.name);
        let shown = || cmd.subcommands.iter().filter(|s| !s.hidden);
        let width = shown()
            .map(|s| s.usage.len() - prefix.len() + 2)
            .max()
            .unwrap_or(0)
            .min(28);
        for s in shown() {
            row(
                &mut out,
                "  ",
                width,
                s.usage.get(prefix.len()..).unwrap_or(s.usage),
                s.summary,
            );
        }
    }
    let labels: Vec<String> = cmd.args.iter().map(arg_label).collect();
    let width = labels
        .iter()
        .map(|l| l.len() + 2)
        .chain(cmd.flags.iter().map(|f| flag_label(f).chars().count() + 2))
        .max()
        .unwrap_or(0)
        .min(28);
    if !cmd.args.is_empty() {
        heading(&mut out, "Arguments", colour);
        for (label, a) in labels.iter().zip(&cmd.args) {
            row(&mut out, "  ", width, label, a.summary);
        }
    }
    if !cmd.flags.is_empty() {
        heading(&mut out, "Flags", colour);
        flag_rows(&mut out, width, &cmd.flags);
    }
    out += "\nGlobal flags:";
    for f in globals.iter().filter(|f| f.aliases.is_empty()) {
        out += &format!(" --{}", f.name);
    }
    out + "\n(gruntas help flags)"
}

fn arg_label(a: &super::catalog::Arg) -> String {
    let dots = if a.repeated { "..." } else { "" };
    if a.required {
        format!("<{}{dots}>", a.name)
    } else {
        format!("[{}{dots}]", a.name)
    }
}

fn flag_label(f: &Flag) -> String {
    let mut label = format!("--{}", f.name);
    for alias in &f.aliases {
        label += &format!(", -{alias}");
    }
    if f.kind == BOOL {
        return label;
    }
    label += &format!(" <{}>", f.kind);
    if !f.default.is_empty() {
        label += &format!(" (default {})", f.default);
    }
    label
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fits(page: &str) {
        for line in page.lines() {
            assert!(
                line.chars().count() <= COLUMNS,
                "over {COLUMNS} columns: {line:?}"
            );
        }
    }

    #[test]
    fn r_cli_7_the_default_help_is_twelve_commands_in_four_groups() {
        let c = catalog::catalog("2026.12.26");
        let page = help(&c, false, false);
        for line in page.lines() {
            assert!(line.chars().count() <= 72, "over 72 columns: {line:?}");
        }
        let listed: Vec<&str> = page
            .lines()
            .filter(|l| l.starts_with("  ") && !l.trim_start().starts_with("gruntas"))
            .filter_map(|l| l.split_whitespace().next())
            .collect();
        let want: Vec<&str> = catalog::DEFAULT_GROUPS
            .iter()
            .flat_map(|(_, cmds)| cmds.iter().map(|(n, _)| *n))
            .filter(|n| c.commands.iter().any(|cmd| cmd.name == *n))
            .collect();
        assert_eq!(listed, want, "{page}");
        if cfg!(all(feature = "harness", unix)) {
            assert_eq!(listed.len(), 12);
        }
        for foot in [
            "gruntas help <command>",
            "gruntas help --all",
            "gruntas <command> --agents",
        ] {
            assert!(page.contains(foot), "{foot}");
        }
        // Aliases appear in no listing but --all.
        for (old, _) in catalog::OLDER {
            assert!(
                !page
                    .lines()
                    .any(|l| l.trim_start().starts_with(&format!("{old} "))),
                "{old}"
            );
        }
    }

    #[test]
    fn r_cli_7_help_all_lists_every_command_and_marks_the_older_names() {
        let c = catalog::catalog("dev");
        let page = help(&c, true, false);
        fits(&page);
        for leaf in c.leaves() {
            let built = cfg!(feature = "sessions")
                || !matches!(leaf.name.split(' ').next(), Some("sessions" | "pricing"));
            let listed = page
                .lines()
                .any(|l| l.trim_start().starts_with(&format!("{}  ", leaf.name)));
            assert_eq!(listed, built, "{}", leaf.name);
        }
        if cfg!(all(feature = "harness", unix)) {
            assert!(
                page.lines()
                    .any(|l| l.trim_start().starts_with("devices remove")
                        && l.contains("older name for gruntas machines remove")),
                "{page}"
            );
            assert!(
                page.lines().any(
                    |l| l.trim_start().starts_with("devices list") && !l.contains("older name")
                ),
                "{page}"
            );
        }
    }

    /// R-CLI-7: no command's own help is over 24 lines, or 72 columns.
    #[test]
    fn r_cli_7_no_command_help_is_over_24_lines() {
        let c = catalog::catalog("dev");
        let globals = &c.global_flags[..catalog::CORE_FLAGS];
        for cmd in c.commands.iter().chain(&c.leaves()) {
            let page = command_help(cmd, false);
            assert!(
                page.lines().count() <= PAGE_LINES,
                "gruntas help {}: {} lines\n{page}",
                cmd.name,
                page.lines().count()
            );
            for line in page.lines() {
                assert!(
                    line.chars().count() <= 72,
                    "gruntas help {}: over 72 columns: {line:?}",
                    cmd.name
                );
            }
            assert!(
                page.ends_with(&format!("gruntas {} --agents", cmd.name)),
                "{page}"
            );
            let long = command_long(cmd, globals, false);
            assert!(long.contains("--jq"), "{long}");
            fits(&long);
        }
    }

    #[test]
    fn every_topic_has_a_page_and_every_page_fits() {
        let c = catalog::catalog("dev");
        let files = Files {
            credentials: "/home/me/.gruntas/credentials.json",
            config: "/home/me/.gruntas/config.json",
        };
        for (name, _) in TOPICS {
            let page = topic(name, &c, &files, false).or_else(|| {
                c.find(&[name.to_string()])
                    .map(|cmd| command_help(&cmd, false))
            });
            fits(&page.unwrap_or_else(|| panic!("no page for {name}")));
        }
        fits(&topics(false));
        fits(&greeting("0.11.0-rc.1"));
    }
}
