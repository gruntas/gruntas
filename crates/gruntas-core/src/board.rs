//! The board (W1, D2–D4, D9, D14): every session as one row, in five
//! groups sorted by what needs the person. `gruntas status` prints it, and
//! the router and the web glance read the same model.
//!
//! Pure code. The sessions come in as `Session`s, from three sources the
//! callers read (`merge`): this machine's daemon, the sessions discovered
//! running before gruntas was installed, and other machines' sealed boards.
//! `sort` groups them as of a time and returns a `View`, which is what
//! `--json` gives as `board`.
//!
//! # Groups (D2)
//!
//! Each session is in exactly one group; the first rule that matches wins:
//!
//! 1. **Needs you**: its process lives and it is input-required (or
//!    auth-required), whoever set it. It does not age out.
//! 2. **Failed**: it failed, within `RECENT` of its last activity.
//! 3. **Ready**: its process lives and its turn has ended, or it
//!    completed; within `RECENT` of its last activity.
//! 4. **Running**: its process lives and its turn has not ended, however
//!    long it has been silent.
//! 5. **Quiet**: anything else within `WEEK` of its last activity.
//!
//! Older than that, it is hidden, and so is a session another continued
//! (rollover): the continuation is shown. A subagent or delegated child is
//! not a row: it is listed in its top-level session's `children`, and one
//! that needs the person raises that row to Needs you, with its reason.
//!
//! A reported state is the agent's own; of those only input-required,
//! failed and completed decide the group (D3). A reported "working" never
//! keeps a session whose turn ended out of Ready, since the turn decides.
//!
//! # Untrusted text (D14)
//!
//! Titles, reasons, summaries and every field from another device are
//! written by agents and transcripts. `sanitise` renders all of them, and
//! `attach_command` names a session only when its id has the strict
//! session-id shape.

use crate::status::{Provenance, Task, TaskState};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// How long Failed and Ready rows stay in their group after their last
/// activity, in seconds: a day.
pub const RECENT: i64 = 24 * 60 * 60;
/// How long a row stays on the board at all after its last activity, in
/// seconds: a week. Past it, it is hidden.
pub const WEEK: i64 = 7 * 24 * 60 * 60;
/// The most characters a title keeps (D6).
pub const TITLE_CHARS: usize = 80;

/// What a discovered row says instead of a reason (D5).
pub const DISCOVERED_LABEL: &str = "started before gruntas · restart it to steer";

/// A board group, in the board's order.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum Group {
    NeedsYou,
    Failed,
    Ready,
    Running,
    Quiet,
}

impl Group {
    /// Every group, in the board's order.
    pub const ALL: [Group; 5] = [
        Group::NeedsYou,
        Group::Failed,
        Group::Ready,
        Group::Running,
        Group::Quiet,
    ];

    /// Its heading, as the board prints it.
    pub fn heading(self) -> &'static str {
        match self {
            Group::NeedsYou => "NEEDS YOU",
            Group::Failed => "FAILED",
            Group::Ready => "READY",
            Group::Running => "RUNNING",
            Group::Quiet => "QUIET",
        }
    }
}

/// One session as a source gives it: what the grouping reads. The three
/// flags are the merge's to set (`merge`), never a source's.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Session {
    /// The session id.
    pub id: String,
    /// The project key (`presence::normalise_origin`'s form).
    pub project: Option<String>,
    /// The person's first prompt (D6), as published.
    pub title: Option<String>,
    pub harness: Option<String>,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    /// The agent's status summary: data beside the title, never the title.
    pub summary: Option<String>,
    /// What it waits on: the question or permission, when it says.
    pub waiting_on: Option<String>,
    pub state: TaskState,
    /// Who set `state`.
    pub state_source: Option<Provenance>,
    /// Its harness process lives (D7).
    pub live: bool,
    /// Its turn has ended: it waits at its prompt (D3).
    pub turn_ended: bool,
    /// Its last activity, by the reader's clock.
    pub last_activity: Option<jiff::Timestamp>,
    /// The session it is a subagent or delegated child of.
    pub parent: Option<String>,
    /// The session it continues (rollover): that one is hidden.
    pub continued_from: Option<String>,
    /// Its machine's device id, or the local placeholder before sign-in.
    pub machine_id: String,
    /// Its machine's shown name.
    pub machine_name: String,
    /// Its machine's presence lapsed (D7): its rows read "last known".
    pub machine_lapsed: bool,
    /// How long ago that machine was last heard from, when known.
    pub machine_last_known: Option<jiff::SignedDuration>,
    /// Set by `merge`: it is this machine's.
    pub this_machine: bool,
    /// Set by `merge`: found running before gruntas was installed (D5).
    pub discovered: bool,
    /// Set by `merge`: it can be steered (registered, not discovered).
    pub steerable: bool,
}

impl Session {
    /// `t`, a Task from a board of `machine_id` named `machine_name`, as a
    /// session whose last activity was `quiet` before `now` (by the
    /// reader's clock: `status::quiet_for`).
    pub fn of_task(
        t: &Task,
        machine_id: &str,
        machine_name: &str,
        quiet: Option<jiff::SignedDuration>,
        now: jiff::Timestamp,
    ) -> Session {
        let g = &t.metadata.gruntas;
        let value = |f: &Option<crate::status::Field<String>>| f.as_ref().map(|f| f.value.clone());
        // What the agent said it is blocked on when it set the state; else
        // what the harness saw it ask.
        let reported = t
            .history
            .last()
            .and_then(|m| m.metadata.as_ref())
            .and_then(|m| m.report.blocked_on.clone())
            .filter(|_| g.state_source == Some(Provenance::Agent));
        let waiting_on = reported.or_else(|| value(&g.waiting_on));
        Session {
            id: t.id.clone(),
            project: value(&g.project),
            title: value(&g.title),
            harness: value(&g.harness),
            branch: value(&g.branch),
            worktree: value(&g.worktree),
            summary: t
                .status
                .message
                .as_ref()
                .map(crate::status::Message::summary)
                .filter(|s| !s.trim().is_empty()),
            waiting_on,
            state: t.status.state,
            state_source: g.state_source,
            live: g
                .health
                .as_ref()
                .is_some_and(|h| h.value == crate::status::Health::Serving),
            turn_ended: g.turn.as_ref().is_some_and(|f| f.value.ended),
            last_activity: quiet.and_then(|q| now.checked_sub(q).ok()),
            parent: value(&g.parent_session_id),
            continued_from: value(&g.continued_from),
            machine_id: machine_id.to_string(),
            machine_name: machine_name.to_string(),
            machine_lapsed: false,
            machine_last_known: None,
            this_machine: false,
            discovered: false,
            steerable: false,
        }
    }

    /// How long ago its last activity was, as of `now`; none when it has
    /// none. Never negative.
    pub fn age(&self, now: jiff::Timestamp) -> Option<jiff::SignedDuration> {
        self.last_activity
            .map(|at| now.duration_since(at).max(jiff::SignedDuration::ZERO))
    }
}

/// The group `s` is in as of `now` on its own, children aside (D2); none
/// when it is hidden by age.
pub fn group_of(s: &Session, now: jiff::Timestamp) -> Option<Group> {
    // No activity known is within the windows only while it lives.
    let within = |most: i64| s.age(now).map_or(s.live, |a| a.as_secs() <= most);
    let waiting = matches!(s.state, TaskState::InputRequired | TaskState::AuthRequired);
    if s.live && waiting {
        return Some(Group::NeedsYou);
    }
    if s.state == TaskState::Failed && within(RECENT) {
        return Some(Group::Failed);
    }
    if ((s.live && s.turn_ended) || s.state == TaskState::Completed) && within(RECENT) {
        return Some(Group::Ready);
    }
    // Whatever else the agent last reported (D3).
    if s.live && !s.turn_ended {
        return Some(Group::Running);
    }
    within(WEEK).then_some(Group::Quiet)
}

/// What the board is of (R-BRD-7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    /// The project shown, or none for every project.
    pub project: Option<String>,
    /// Only this machine's sessions: before sign-in.
    pub this_machine_only: bool,
}

/// The board as `--json` gives it under `board` (R-BRD-7): its scope and
/// every group, in order, each with its count and its rows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub scope: Scope,
    pub groups: Vec<GroupRows>,
}

/// One group of the board.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GroupRows {
    pub group: Group,
    pub count: usize,
    /// Most recent activity first.
    pub rows: Vec<Row>,
}

/// One top-level session as the board shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub group: Group,
    pub session_id: String,
    pub project: Option<String>,
    /// The first prompt, else the project and branch (D6).
    pub title: String,
    /// Why it is in its group: the question, "turn ended", the failure, the
    /// summary.
    pub reason: String,
    /// RFC 3339, by the reader's clock.
    pub last_activity: Option<String>,
    pub age_seconds: Option<i64>,
    pub machine_id: String,
    pub machine_name: String,
    /// Its machine's presence lapsed (D7): it reads "last known".
    #[serde(default)]
    pub lapsed: bool,
    /// How long ago its machine was last heard from, in seconds, when it
    /// lapsed and that is known; none while it is live.
    pub last_known_seconds: Option<i64>,
    pub this_machine: bool,
    pub discovered: bool,
    pub steerable: bool,
    pub harness: Option<String>,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    /// The agent's status summary, as data.
    pub summary: Option<String>,
    /// Its subagents and delegated children, every level of them, in the
    /// order the sources gave them.
    #[serde(default)]
    pub children: Vec<Child>,
}

/// A child session, listed in its top-level row's details.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Child {
    pub session_id: String,
    /// The group it would be in on its own; none when that is hidden.
    pub group: Option<Group>,
    pub harness: Option<String>,
    pub reason: String,
}

impl View {
    /// The rows of `g`.
    pub fn rows(&self, g: Group) -> &[Row] {
        self.groups
            .iter()
            .find(|x| x.group == g)
            .map_or(&[], |x| &x.rows)
    }

    /// How many rows the board shows: what "N agents" counts.
    pub fn len(&self) -> usize {
        self.groups.iter().map(|g| g.count).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// `sessions` as the board, as of `now`, of `scope` (D2): children folded
/// into their top-level row, continued and old sessions hidden, each group
/// most recent activity first.
pub fn sort(sessions: &[Session], scope: Scope, now: jiff::Timestamp) -> View {
    let by_id: BTreeMap<&str, &Session> = sessions.iter().map(|s| (s.id.as_str(), s)).collect();
    // A continued session's continuation, by the continued one's id.
    let continuation: BTreeMap<&str, &str> = sessions
        .iter()
        .filter_map(|s| Some((s.continued_from.as_deref()?, s.id.as_str())))
        .filter(|(f, to)| by_id.contains_key(f) && f != to)
        .collect();
    // Each session's top-level session: up its parents while they are on
    // the board. Sessions whose parents name each other in a cycle all
    // fold into the cycle's least id, so they still show, once.
    let top = |s: &Session| -> String {
        let mut at = s;
        let mut seen = vec![s.id.as_str()];
        while let Some(p) = at.parent.as_deref().and_then(|p| by_id.get(p)) {
            if let Some(i) = seen.iter().position(|x| *x == p.id) {
                return seen[i..]
                    .iter()
                    .min()
                    .copied()
                    .unwrap_or_default()
                    .to_string();
            }
            seen.push(&p.id);
            at = p;
        }
        at.id.clone()
    };
    // The top a child folds into: a continued one's continuation's, as far
    // as that goes.
    let shown_top = |s: &Session| -> String {
        let mut t = top(s);
        for _ in 0..sessions.len() {
            match continuation.get(t.as_str()).and_then(|n| by_id.get(n)) {
                Some(next) => t = top(next),
                None => break,
            }
        }
        t
    };
    let mut children: BTreeMap<String, Vec<&Session>> = BTreeMap::new();
    let mut tops: Vec<&Session> = Vec::new();
    for s in sessions {
        // A continued session is hidden; its continuation is shown.
        if continuation.contains_key(s.id.as_str()) {
            continue;
        }
        let t = shown_top(s);
        if t == s.id {
            tops.push(s);
        } else {
            children.entry(t).or_default().push(s);
        }
    }
    let mut groups: BTreeMap<Group, Vec<Row>> =
        Group::ALL.iter().map(|g| (*g, Vec::new())).collect();
    for top in tops {
        let kids = children.remove(&top.id).unwrap_or_default();
        // A row's activity is its freshest, its children's included: a top
        // whose subagent works is not silent.
        let freshest = kids
            .iter()
            .filter_map(|c| c.last_activity)
            .chain(top.last_activity)
            .max();
        let s = &Session {
            last_activity: freshest,
            ..top.clone()
        };
        // Only a child that needs the person raises the row (D2).
        let needy = kids
            .iter()
            .find(|c| group_of(c, now) == Some(Group::NeedsYou));
        let (group, why) = match (group_of(s, now), needy) {
            (Some(Group::NeedsYou), _) => (Group::NeedsYou, reason(s, Group::NeedsYou)),
            (_, Some(c)) => (Group::NeedsYou, reason(c, Group::NeedsYou)),
            (Some(g), None) => (g, reason(s, g)),
            (None, None) => continue,
        };
        let kids = kids.iter().map(|c| {
            let g = group_of(c, now);
            Child {
                session_id: c.id.clone(),
                group: g,
                harness: c.harness.clone(),
                reason: reason(c, g.unwrap_or(Group::Quiet)),
            }
        });
        groups.get_mut(&group).expect("every group").push(Row {
            group,
            session_id: s.id.clone(),
            project: s.project.clone(),
            title: title(s),
            reason: why,
            last_activity: s.last_activity.map(|t| t.to_string()),
            age_seconds: s.age(now).map(|a| a.as_secs()),
            machine_id: s.machine_id.clone(),
            machine_name: s.machine_name.clone(),
            lapsed: s.machine_lapsed,
            last_known_seconds: s
                .machine_last_known
                .filter(|_| s.machine_lapsed)
                .map(|d| d.as_secs()),
            this_machine: s.this_machine,
            discovered: s.discovered,
            steerable: s.steerable,
            harness: s.harness.clone(),
            branch: s.branch.clone(),
            worktree: s.worktree.clone(),
            summary: s.summary.clone(),
            children: kids.collect(),
        });
    }
    let groups = groups
        .into_iter()
        .map(|(group, mut rows)| {
            // Most recent first; no activity known reads as oldest; then by
            // id, so a board never shuffles between two reads.
            rows.sort_by(|a, b| {
                a.age_seconds
                    .unwrap_or(i64::MAX)
                    .cmp(&b.age_seconds.unwrap_or(i64::MAX))
                    .then_with(|| a.session_id.cmp(&b.session_id))
            });
            GroupRows {
                group,
                count: rows.len(),
                rows,
            }
        })
        .collect();
    View { scope, groups }
}

/// A row's title (D6): the first prompt's first line, cut to
/// `TITLE_CHARS`; else the project and branch; else the session's id.
pub fn title(s: &Session) -> String {
    if let Some(t) = s.title.as_deref().map(first_line).filter(|t| !t.is_empty()) {
        return t;
    }
    match (&s.project, &s.branch) {
        (Some(p), Some(b)) => format!("{p} · {b}"),
        (Some(p), None) => p.clone(),
        (None, Some(b)) => b.clone(),
        (None, None) => s.id.chars().take(8).collect(),
    }
}

/// `text`'s first non-empty line, trimmed and cut to `TITLE_CHARS`
/// characters (D6): what a title is made of.
pub fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    line.chars().take(TITLE_CHARS).collect()
}

/// Why `s` is in `g`, as the row says it (R-BRD-2).
fn reason(s: &Session, g: Group) -> String {
    if s.discovered {
        return DISCOVERED_LABEL.to_string();
    }
    let summary = s.summary.as_deref();
    match g {
        Group::NeedsYou => match (s.waiting_on.as_deref(), summary) {
            // The harness saw a permission prompt; the agent asked.
            (Some(w), _) if s.state_source == Some(Provenance::Harness) => {
                format!("permission: {w}")
            }
            (Some(w), _) => format!("asks: {w}"),
            (None, Some(m)) => m.to_string(),
            (None, None) => "waiting for you".into(),
        },
        Group::Failed => summary.map_or_else(|| "failed".into(), |m| format!("failed: {m}")),
        Group::Ready if s.state == TaskState::Completed && !s.turn_ended => {
            summary.unwrap_or("completed").to_string()
        }
        Group::Ready => "turn ended".into(),
        Group::Running => summary.unwrap_or("working").to_string(),
        Group::Quiet => summary.map_or_else(|| quiet_word(s.state).into(), str::to_string),
    }
}

fn quiet_word(s: TaskState) -> &'static str {
    match s {
        TaskState::Canceled => "exited",
        TaskState::Completed => "completed",
        TaskState::Rejected => "rejected",
        _ => "quiet",
    }
}

/// The machine id this machine's rows carry before it is signed in, when
/// it has no device id yet.
pub const THIS_MACHINE: &str = "this-machine";

/// The board's sessions from its three sources (D4, D5): this machine's
/// from its daemon, those discovered here, and other machines' from the
/// store. The merge alone says which are this machine's, discovered and
/// steerable, whatever a source set. On overlap the daemon's copy wins:
/// a stored row of this machine (`this_device`, once signed in) or of a
/// session the daemon lists is dropped, and a discovered session that has
/// registered is replaced by its registered row. This machine's rows are
/// stamped with its device id (`THIS_MACHINE` before sign-in) and
/// `this_name`.
pub fn merge(
    local: Vec<Session>,
    discovered: Vec<Session>,
    remote: Vec<Session>,
    this_device: Option<&str>,
    this_name: &str,
) -> Vec<Session> {
    let local_ids: BTreeSet<String> = local.iter().map(|s| s.id.clone()).collect();
    let here = |mut s: Session| {
        s.machine_id = this_device.unwrap_or(THIS_MACHINE).to_string();
        s.machine_name = this_name.to_string();
        s
    };
    let mut out: Vec<Session> = local
        .into_iter()
        .map(|mut s| {
            (s.this_machine, s.discovered, s.steerable) = (true, false, true);
            here(s)
        })
        .collect();
    let remote: Vec<Session> = remote
        .into_iter()
        .filter(|s| {
            !local_ids.contains(&s.id)
                && this_device.is_none_or(|d| !s.machine_id.eq_ignore_ascii_case(d))
        })
        .map(|mut s| {
            (s.this_machine, s.discovered, s.steerable) = (false, false, true);
            s
        })
        .collect();
    let registered: BTreeSet<String> = out.iter().chain(&remote).map(|s| s.id.clone()).collect();
    let mut seen = BTreeSet::new();
    for mut s in discovered {
        if registered.contains(&s.id) || !seen.insert(s.id.clone()) {
            continue;
        }
        (s.this_machine, s.discovered, s.steerable) = (true, true, false);
        out.push(here(s));
    }
    out.extend(remote);
    out
}

/// `text` as a terminal may show it (D14), in at most `width` columns: escape
/// sequences (CSI, OSC — hyperlinks and clipboard writes among them — and
/// the rest) dropped whole, control, format and bidi characters dropped,
/// line and paragraph breaks and tabs made spaces, runs of spaces made
/// one, and the result cut to `width` display columns, an ellipsis ending
/// it when cut. A wide character counts as two columns.
pub fn sanitise(text: &str, width: usize) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            // ESC: CSI (`[`) runs to a final byte; OSC (`]`), DCS (`P`),
            // SOS (`X`), PM (`^`) and APC (`_`) run to BEL or ST; anything
            // else is one character after it.
            '\u{1b}' => match chars.next() {
                Some('[') => skip_csi(&mut chars),
                Some(']' | 'P' | 'X' | '^' | '_') => skip_string(&mut chars),
                _ => {}
            },
            // The C1 forms of CSI, OSC and the string introducers.
            '\u{9b}' => skip_csi(&mut chars),
            '\u{9d}' | '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => skip_string(&mut chars),
            '\n' | '\r' | '\t' | '\u{2028}' | '\u{2029}' | '\u{85}' | '\u{b}' | '\u{c}' => {
                push_space(&mut clean)
            }
            c if c.is_whitespace() => push_space(&mut clean),
            c if crate::device_chain::refused_in_name(c) || c.is_control() => {}
            c => clean.push(c),
        }
    }
    cut(clean.trim(), width)
}

fn push_space(s: &mut String) {
    if !s.ends_with(' ') {
        s.push(' ');
    }
}

fn skip_csi(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    // Parameters and intermediates are 0x20–0x3F; the final byte 0x40–0x7E.
    for c in chars.by_ref() {
        if ('\u{40}'..='\u{7e}').contains(&c) || !('\u{20}'..='\u{3f}').contains(&c) {
            return;
        }
    }
}

fn skip_string(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    while let Some(c) = chars.next() {
        match c {
            '\u{7}' | '\u{9c}' => return,
            '\u{1b}' => {
                if chars.peek() == Some(&'\\') {
                    chars.next();
                }
                return;
            }
            _ => {}
        }
    }
}

/// The most characters `cut` looks at for each column it fills.
const CUT_CHARS_PER_COLUMN: usize = 4;

/// How many columns `text` takes in a terminal.
pub fn width(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}

/// `text` in at most `most` columns: whole when it fits, else cut with
/// "…" (one column) at its end.
pub fn cut(text: &str, most: usize) -> String {
    if width(text) <= most {
        return text.to_string();
    }
    if most == 0 {
        return String::new();
    }
    // Measured as the string grows, not character by character: a
    // sequence (an emoji and its variation selector) can be wider whole.
    // At most `CUT_CHARS_PER_COLUMN` characters a column are looked at, so
    // a run of zero-width marks in untrusted text costs nothing.
    let mut out = String::new();
    for c in text.chars().take(most.saturating_mul(CUT_CHARS_PER_COLUMN)) {
        out.push(c);
        if width(&out) > most - 1 {
            out.pop();
            break;
        }
    }
    out.push('…');
    out
}

/// The command that attaches to session `id`, only when `id` has the strict
/// session-id shape (8-4-4-4-12 hex digits): an id written by an agent or
/// another device is never pasted into a command line otherwise (D14).
pub fn attach_command(id: &str) -> Option<String> {
    crate::host_command::session_id_shaped(id).then(|| format!("gruntas sessions attach {id}"))
}
