//! Shipping a session's PR from the chat (OC12): the person says "ship it" or
//! presses `[Ship]`, approves the merge with Face ID, and this daemon makes
//! sure the checks pass, merges, and says so. The session never merges
//! (Direction D13): everything here runs in the daemon, with the person's own
//! GitHub sign-in, outside the session. And what comes after the merge, the
//! steps the person named for the repository (OC13), like deploy and release.
//!
//! **Asking never merges.** A typed "ship it" and a press are the chat's:
//! whoever holds the bot's token or the registry can send either. Each only
//! opens a decision (`KIND`, on `LIST_PREFIX`, outside any project so it
//! never leaves this machine), *not marked reversible*, so it is answered
//! with Face ID in the Mini App or at a terminal and by no tap, typed word,
//! rule, assistant or agent (`daemon::lists::Store::answer`,
//! `chat::ChatAct::admit`). It names the PR, its repository, its target, how
//! much changes, the head commit, and what was added since the PR was first
//! shown. Only the decision this module minted, as it asked it, is an
//! approval (`flow`): one an agent opens under the same names is not.
//!
//! **What is merged** is the commit approved, held by GitHub's own check on
//! the head (`pr::merge`). A head or a target that is not the approved one is
//! asked about again. Only a PR gruntas opened for a session held here
//! (`Pr`), from that session's own branch.
//!
//! **The checks** (`pr::merge::judge`): passing, it merges; running, it
//! waits, and says so once past a minute; failed, it says which, with one
//! button that sends the failure to the session; missing, once no other runs,
//! the check command the person set for the repository on this machine runs on
//! the approved commit (`check`, `crate::ship_checks`), once. A command that
//! never ran says why to the person, and nothing to the session.
//!
//! **A step** (`after`) is asked for by its button on the message that says a
//! PR merged, or by its name, and is approved as a merge is: a decision of
//! its own (`STEP_KIND`), naming the step, the repository, the commit of its
//! default branch, and what was merged since the step last ended well. It
//! runs the command set at a terminal on this machine (`crate::ship_checks`),
//! as it was when it was asked about, on that commit, once (`run`), one at a
//! time for a repository. It is said once that it started and once how it
//! ended; one that names a GitHub workflow's run ends when that does.
//!
//! **Kept** in `FILE`, past a reboot (`lasting`): what was asked, each ship
//! and how far it got (`Stage`). A daemon that starts again goes on from
//! there. `Merging` is written before GitHub is asked to merge, so after it
//! the PR is looked at first: a merge is never done twice, and none is said
//! not to have happened before GitHub shows that. What is said has
//! an id made of what it is about, so what is said again after a crash is
//! shown once.
//!
//! | Part | Where |
//! |---|---|
//! | the words and buttons | `gruntas_client::direction::ship` |
//! | the chat's presses and typed words | `chat` |
//! | asking, checking, merging, saying | `flow` |
//! | the check command, and the approved commit checked out | `check` |
//! | asking for a step, running and following it | `after` |
//! | a step's command as it runs | `run` |
//! | GitHub | `crate::pr::merge`, `crate::pr::merge::after` |

use crate::daemon::lasting;
use crate::daemon::registry::write_private_synced;
use crate::pr::merge::PrRef;
use gruntas_client::direction::hooks::HeldSession;
use gruntas_client::direction::ship::{Stands, Which};
use gruntas_client::lists::Decision;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub mod after;
pub mod chat;
pub mod check;
pub mod flow;
pub mod run;

/// The PRs shown, the ships under way and what the chat was told of them.
pub const FILE: &str = "ships.json";
/// The list a session's ship decisions go on: `ships/<session>`.
pub const LIST_PREFIX: &str = "ships/";
/// The kind of the decision that approves a ship: a person's alone.
pub const KIND: &str = "ship";
/// The kind of the decision that approves a step's run: a person's alone.
pub const STEP_KIND: &str = "ship-step";
/// The option that approves it; the other runs nothing.
pub const RUN: &str = "Run it";
/// The option that approves a ship; the other keeps the PR as it is.
pub const YES: &str = "Ship it";
const NO: &str = "Not now";
/// How long a PR and a message about one are remembered.
const KEPT: SignedDuration = SignedDuration::from_hours(60 * 24);
const MOST: usize = 500;
/// How long a merged PR still answers "nothing was released".
const LATELY: SignedDuration = SignedDuration::from_hours(24);

/// Held while `FILE` is read and written: the desks, the worker and the
/// sessions' ends each write it.
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A PR gruntas opened for a session held here, as the chat was first shown
/// it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pr {
    session: String,
    url: String,
    /// The branch's commit when it was first shown; none when that is not
    /// known, and then every commit is listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first: Option<String>,
    at: String,
    /// When it was found merged, or closed without: no longer to ship.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    merged: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    closed: bool,
}

/// How far a ship got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Stage {
    /// Its decision waits for the person.
    Asked,
    /// Approved: its checks are being made sure of.
    Approved,
    /// GitHub is being asked to merge, or was.
    Merging,
}

/// How the check command ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Checked {
    at: String,
    /// Why it did not pass, with its output's end; none when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed: Option<String>,
    /// Why it never ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    not_run: Option<String>,
}

/// One ship: what the person was asked to approve, and how far it got.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ship {
    /// Its decision's id, minted here.
    id: String,
    session: String,
    url: String,
    base: String,
    /// The commit asked about: the only one it merges.
    head: String,
    question: String,
    context: String,
    stage: Stage,
    asked: String,
    /// The chat message it was asked for in.
    message: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    approved: Option<String>,
    /// When GitHub is next looked at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next: Option<String>,
    /// The chat was told it waits for the checks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    told_waiting: bool,
    /// Since when it is held up by what may pass by itself: GitHub not
    /// answering, or not having worked out whether the PR merges.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    held_up: Option<String>,
    /// Since when a required check is missing and no other runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    missing: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checked: Option<Checked>,
    /// GitHub said it took the merge: it is not asked for again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    took: bool,
    /// The chat was told it isn't known yet whether it was merged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    told_unknown: bool,
}

/// How far a step's run got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum StepStage {
    /// Its decision waits for the person.
    Asked,
    /// Approved: it waits for its turn, or for its commit to be checked out.
    Approved,
    /// Its command was started, or was about to be: it is never started
    /// again.
    Started,
    /// Its command ended well, and the workflow run it named has not ended.
    Watched,
}

/// One run of a step: what the person was asked to approve, and how far it
/// got.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Step {
    /// Its decision's id, minted here.
    id: String,
    /// The step's name.
    name: String,
    /// `host/owner/name`.
    repo: String,
    /// Its command as it was asked about, hashed: another is not run on this
    /// approval.
    command: String,
    /// The default branch, and the commit of it to run on.
    base: String,
    oid: String,
    question: String,
    context: String,
    stage: StepStage,
    asked: String,
    /// The chat message it was asked for in.
    message: i64,
    /// The session whose PR it follows, when one is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    approved: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started: Option<String>,
    /// The chat was told it started.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    told: bool,
    /// The workflow run it named: its repository and number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run: Option<(String, u64)>,
    /// When GitHub is next asked about that run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

/// The commit a step last ended well on: what was merged since is what its
/// next run brings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ran {
    repo: String,
    name: String,
    oid: String,
    at: String,
}

/// The names of a clone's steps, for the chat to know them by: what they run
/// is read where it was set, and never from here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Offer {
    repo: String,
    root: String,
    steps: Vec<String>,
}

/// What the chat asked, until it is answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Want {
    /// The chat update it came in: asked again under it, it is the same.
    id: String,
    message: i64,
    kind: WantKind,
    /// The session it is about, when a reply or a press says; else the one
    /// PR in question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    number: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    words: Vec<String>,
    /// The PRs of sessions on the person's other machines.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    elsewhere: Vec<Elsewhere>,
    /// The step asked for, and its repository when a press says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repo: Option<String>,
}

impl Want {
    fn which(&self) -> Which {
        Which { number: self.number, words: self.words.clone() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum WantKind {
    /// Ship it.
    Ship,
    /// Say where it stands.
    Where,
    /// Run a step.
    Step,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Elsewhere {
    title: String,
    project: String,
    url: String,
}

/// A message about a ship that takes a press or a reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Said {
    id: String,
    at: String,
    text: String,
    /// The session it is about; none for "Which one?".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<String>,
    /// The sessions a "Which one?" offers, in its buttons' order; for one
    /// about a step, the repositories.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    picks: Vec<String>,
    /// The step a "Which one?" is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    step: Option<String>,
    /// The repository its buttons run a step of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repo: Option<String>,
    /// What `[Send to the session]` says; gone once it was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fix: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    #[serde(default)]
    prs: Vec<Pr>,
    #[serde(default)]
    ships: Vec<Ship>,
    #[serde(default)]
    wants: Vec<Want>,
    #[serde(default)]
    said: Vec<Said>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    steps: Vec<Step>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ran: Vec<Ran>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    offers: Vec<Offer>,
}

fn read(dir: &Path) -> std::io::Result<State> {
    match std::fs::read(lasting::path(dir, FILE)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{FILE} does not read: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(e),
    }
}

/// The state changed by `f`, and written when it changed, before this
/// returns: what is done next is done knowing it is kept.
fn with<T>(dir: &Path, now: Timestamp, f: impl FnOnce(&mut State) -> T) -> std::io::Result<T> {
    let _held = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let mut s = read(dir)?;
    let before = serde_json::to_vec(&s).map_err(std::io::Error::other)?;
    let out = f(&mut s);
    let fresh = |at: &str| at.parse::<Timestamp>().is_ok_and(|t| now < t + KEPT);
    s.prs.retain(|p| fresh(&p.at));
    s.said.retain(|m| fresh(&m.at));
    let over = |n: usize| n.saturating_sub(MOST);
    s.prs.drain(..over(s.prs.len()));
    s.said.drain(..over(s.said.len()));
    let after = serde_json::to_vec(&s).map_err(std::io::Error::other)?;
    if after != before {
        write_private_synced(&lasting::at(dir, FILE), FILE, &after)?;
    }
    Ok(out)
}

/// `host/owner/name` as repositories are told apart here: GitHub's in lower
/// case.
fn key(repo: &str) -> String {
    gruntas_client::project::canonicalise_typed(repo).unwrap_or_else(|| repo.to_string())
}

impl Pr {
    /// Its repository, as `key` has it.
    fn repo(&self) -> Option<String> {
        PrRef::parse(&self.url).map(|p| key(&p.repo()))
    }

    /// Whether it was merged, within `LATELY`.
    fn lately(&self, now: Timestamp) -> bool {
        self.merged.as_ref().and_then(|m| m.parse::<Timestamp>().ok()).is_some_and(|t| now < t + LATELY)
    }
}

impl State {
    fn pr(&self, session: &str) -> Option<&Pr> {
        self.prs.iter().rev().find(|p| p.session == session)
    }

    /// `session`'s PR to ship, by its link: neither merged nor closed.
    fn open(&self, session: &str) -> Option<&Pr> {
        self.pr(session).filter(|p| p.merged.is_none() && !p.closed)
    }

    fn stands(&self, session: &str) -> Option<Stands> {
        let p = self.pr(session)?;
        match (&p.merged, p.closed) {
            (Some(_), _) => Some(Stands::Merged),
            (None, true) => None,
            (None, false) if self.ships.iter().any(|s| s.session == session && s.stage != Stage::Asked) => Some(Stands::Shipping),
            (None, false) => Some(Stands::Ready),
        }
    }
}

/// The PRs the chat's messages say were opened, which a gruntas before this
/// one showed and did not keep here: known with no first commit, so an
/// approval lists every one.
fn adopt(dir: &Path, now: Timestamp) -> std::io::Result<()> {
    let known = read(dir)?;
    let new: Vec<(String, String)> = super::chat_route::opened(dir, now).into_iter().filter(|(s, url)| known.pr(s).is_none() && PrRef::parse(url).is_some()).collect();
    if new.is_empty() {
        return Ok(());
    }
    with(dir, now, |s| {
        for (session, url) in new {
            if s.pr(&session).is_none() {
                s.prs.push(Pr { session, url, first: None, at: now.to_string(), merged: None, closed: false });
            }
        }
    })
}

/// `held`'s PR `url` is about to be shown in the chat, as its turn ended:
/// kept with the commit it has now, the first time. Shown again, it keeps
/// the first.
pub fn shown(dir: &Path, held: &HeldSession, url: &str, now: Timestamp) -> std::io::Result<()> {
    if PrRef::parse(url).is_none() {
        return Ok(());
    }
    // One an older gruntas showed keeps its first commit not known.
    adopt(dir, now)?;
    let first = crate::pr::branch_commit(held);
    with(dir, now, |s| {
        match s.prs.iter_mut().rev().find(|p| p.session == held.session && p.url == url) {
            // Open again, if it had been closed.
            Some(p) => p.closed = false,
            None => s.prs.push(Pr { session: held.session.clone(), url: url.to_string(), first, at: now.to_string(), merged: None, closed: false }),
        }
    })
}

/// How `session`'s PR stands, for a screen that says how work is going; none
/// when it has none.
pub fn stands(dir: &Path, session: &str) -> Option<Stands> {
    read(dir).ok()?.stands(session)
}

/// Whether `d` is one this module opens, a ship's or a step's: outside any
/// project, on a list no agent may name (`daemon::lists::reserved`).
pub fn is_ship(d: &Decision) -> bool {
    matches!(d.kind.as_deref(), Some(KIND | STEP_KIND)) && d.project == gruntas_client::project::NOT_A_REPO && d.list.starts_with(LIST_PREFIX)
}

/// What separates the lines of a ship's context, which is kept on one: a
/// card says each on a line of its own.
const LINE: &str = " • ";

/// A ship decision's card: what would be merged or run, one fact a line, and the
/// Face ID button. An answer to the person, who asked for it just now.
pub(super) fn card(d: &Decision) -> super::chat::Spoken {
    let mut lines = vec![format!("**{}**", d.question.replace("**", ""))];
    lines.extend(d.context.iter().flat_map(|c| c.split(LINE)).map(|l| l.replace("**", "")));
    let step = d.kind.as_deref() == Some(STEP_KIND);
    lines.push(if step { "It does not run until you approve it with Face ID." } else { "Nothing is merged until you approve it with Face ID." }.into());
    super::chat::Spoken { project: None, kind: if step { "Step" } else { "Ship" }.into(), text: lines.join("\n"), buttons: vec![super::chat::Btn::FaceId { text: "Approve with Face ID".into() }], item: Some(gruntas_client::chat::ChatItem::Decision { decision: d.id.clone() }), answer: true }
}
