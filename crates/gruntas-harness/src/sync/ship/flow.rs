//! A ship from the question to the merge (OC12): the daemon's worker over
//! what was asked (`Want`) and what is under way (`Ship`). One `tick` every
//! few seconds, on a thread of its own, since it waits on GitHub; the check
//! command runs on another, so one ship's checks hold up no other's.
//!
//! `asked` opens the decision, `approved` makes sure of the checks,
//! `merging` merges. Each reads the PR from GitHub again first, and each
//! ends in one of three ways: the ship goes on, it is asked about afresh
//! (`ask`), or it is over and the chat is told once (`refuse`, `merged`; and
//! `unknown`, when GitHub never said whether it merged). What is asked for
//! after the merge, and its runs, are `after`'s, in the same tick.

use super::check::{Job, Unpassed};
use super::{adopt, is_ship, key, read, with, Checked, Pr, Said, Ship, Stage, State, Want, WantKind, KIND, LINE, LIST_PREFIX, NO, YES};
use crate::daemon::lists::{Claim, Store};
use crate::pr::merge::{self, judge, Gh, PrRef, Reported, Rules, Standing, Unread, View};
use crate::ship_checks::ShipChecks;
use crate::sync::{follow, rings};
use gruntas_client::chat::{Button, ChatItem, ChatSend, MAX_BUTTONS, MAX_SHORT};
use gruntas_client::direction::hooks::{HeldSession, HeldSessions};
use gruntas_client::direction::ship::{Press, Stands};
use gruntas_client::direction::words::MAX_TITLE;
use gruntas_client::lists::{self, Choice, Decision, DecisionState, NewDecision, Resolution, MAX_CONTEXT, MAX_QUESTION};
use gruntas_client::project::NOT_A_REPO;
use gruntas_client::protocol::OriginKind;
use gruntas_client::ring::{Class, Item};
use jiff::{SignedDuration, Timestamp};
use sha2::Digest;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};

/// How long things take, and how long they are waited for.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// Between two looks at a PR whose checks run.
    pub look: SignedDuration,
    /// How long the checks may run before the chat is told it waits.
    pub quiet: SignedDuration,
    /// How long what may pass by itself is waited for: GitHub not
    /// answering, not having worked out whether the PR merges, or not
    /// showing yet a check just posted.
    pub settle: SignedDuration,
    /// How long an approved ship waits for its checks at all, and is looked
    /// at when it isn't known whether it was merged.
    pub most: SignedDuration,
}

impl Default for Pace {
    fn default() -> Self {
        Pace { look: SignedDuration::from_secs(15), quiet: SignedDuration::from_secs(60), settle: SignedDuration::from_mins(3), most: SignedDuration::from_hours(12) }
    }
}

/// How long a question is open: as long as its Face ID button opens
/// anything (`ring::NONCE_KEPT`).
const OPEN_FOR: SignedDuration = SignedDuration::from_hours(7 * 24);
/// Two presses of `[Ship]` this close are one.
const TWICE: SignedDuration = SignedDuration::from_secs(60);
/// The most PRs GitHub is asked about to find the one in question, the
/// latest sessions' first.
const MOST_ASKED: usize = 20;
/// The most of a failure's output the session is sent.
const DETAIL: usize = 2500;

/// Runs a check: `Err` is why it did not pass.
pub type Run = Arc<dyn Fn(&Job) -> Result<(), Unpassed> + Send + Sync>;
/// The trusted clone of a project on this machine.
pub type CloneOf = Box<dyn Fn(&str) -> Option<PathBuf> + Send + Sync>;

/// The worker, over the daemon's state in `dir`.
pub struct Shipper {
    pub dir: PathBuf,
    /// This machine's held sessions: only their PRs are shipped.
    pub held: Arc<dyn HeldSessions>,
    pub gh: Gh,
    pub checks: ShipChecks,
    pub clone_of: CloneOf,
    pub run: Run,
    pub pace: Pace,
    running: Mutex<HashMap<String, mpsc::Receiver<Result<(), Unpassed>>>>,
    /// Whether a clone is one the person trusts here: only its steps run.
    pub trusted: Box<dyn Fn(&Path) -> bool + Send + Sync>,
    /// Keeps the machine awake while a step runs.
    pub awake: Box<dyn Fn() -> Option<crate::awake::Hold> + Send + Sync>,
    pub(super) steps: super::after::Under,
}

/// What the person is asked: a ship's decision, or a step's, as it is kept.
pub(super) struct Asking<'a> {
    pub id: &'a str,
    /// What its list is named by, and held by: outside any session's own.
    pub holder: &'a str,
    pub title: &'static str,
    pub kind: &'static str,
    /// The option that approves it.
    pub yes: &'static str,
    pub question: &'a str,
    pub context: &'a str,
}

impl Asking<'_> {
    fn list(&self) -> String {
        format!("{LIST_PREFIX}{}", self.holder)
    }
}

impl Ship {
    fn asking(&self) -> Asking<'_> {
        Asking { id: &self.id, holder: &self.session, title: "Ship", kind: KIND, yes: YES, question: &self.question, context: &self.context }
    }
}

/// The one thing that fixes what stopped a ship.
pub(super) enum Fix {
    /// `[Send to the session]`, which says this.
    Session(String),
    /// A command for a terminal, then `[Ship]` again.
    Command(String),
    /// `[Ship]` again.
    Again,
}

/// Whether a ship goes on, or is over.
pub(super) enum Next {
    On,
    Over,
}

pub(super) fn t(at: &str) -> Option<Timestamp> {
    at.parse().ok()
}

pub(super) fn since(at: Option<&String>, now: Timestamp) -> SignedDuration {
    at.and_then(|a| t(a)).map_or(SignedDuration::ZERO, |a| now.duration_since(a))
}

pub(super) fn cut(s: &str, most: usize) -> String {
    let s = lists::clean(&s.replace("**", ""));
    if s.chars().count() <= most { s } else { s.chars().take(most - 1).chain(std::iter::once('…')).collect() }
}

/// A message's id, made of what it is about: said again after a crash, it is
/// the same message.
pub(super) fn id_of(about: &str) -> String {
    let h = gruntas_client::e2e::hex(&sha2::Sha256::digest(about.as_bytes())[..16]);
    crate::sync::chat::message_id(&h, 0)
}

pub(super) fn short(oid: &str) -> &str {
    oid.get(..12).unwrap_or(oid)
}

fn names(of: &[String]) -> String {
    let most = 4;
    let shown: Vec<String> = of.iter().take(most).map(|n| cut(n, 60)).collect();
    if of.len() > most { format!("{} and {} more", shown.join(", "), of.len() - most) } else { shown.join(", ") }
}

/// The first line of what is said of `held`'s PR.
pub(super) fn head(stands: Stands, held: &HeldSession) -> String {
    format!("{} · {} · {}", stands.words(), cut(&held.title, MAX_TITLE), cut(&held.project, MAX_SHORT))
}

/// Why GitHub could not be asked, and what fixes it.
pub(super) fn unread(e: &Unread, host: &str) -> (String, Fix) {
    match e {
        Unread::NoSignIn => ("GitHub isn't signed in on its machine. Sign in there, then press Ship:".into(), Fix::Command(format!("gh auth login --hostname {host}"))),
        Unread::NotFound => ("GitHub doesn't show that PR to this machine's sign-in".into(), Fix::Again),
        Unread::Later(why) => (format!("GitHub couldn't be asked: {}", cut(why, 160)), Fix::Again),
    }
}

/// `unread`'s why alone, for a ship that goes on by itself.
fn away(e: &Unread, host: &str) -> String {
    match e {
        Unread::NoSignIn => format!("GitHub isn't signed in on its machine. To sign in there: gh auth login --hostname {host}"),
        e => unread(e, host).0,
    }
}

/// Why it isn't known, when GitHub said yes.
const TOOK: &str = "GitHub took the merge and doesn't show it";

impl Shipper {
    pub fn new(dir: PathBuf, held: Arc<dyn HeldSessions>, gh: Gh, checks: ShipChecks, clone_of: CloneOf, run: Run) -> Shipper {
        Shipper { dir, held, gh, checks, clone_of, run, pace: Pace::default(), running: Mutex::default(), trusted: Box::new(|_| false), awake: Box::new(|| None), steps: Default::default() }
    }

    /// One look at `now`: each thing asked answered, then each ship taken as
    /// far as it goes. What fails to be kept or said is tried again by the
    /// next.
    pub fn tick(&self, now: Timestamp) -> std::io::Result<()> {
        self.offer(now)?;
        for w in read(&self.dir)?.wants {
            match w.kind {
                WantKind::Step => self.wants_a_step(&w, now)?,
                WantKind::Ship => self.wants_to_ship(&w, now)?,
                WantKind::Where => self.wants_to_know(&w, now)?,
            }
            with(&self.dir, now, |s| s.wants.retain(|x| x.id != w.id))?;
        }
        for ship in read(&self.dir)?.ships {
            // A check's end is seen on every tick; GitHub is asked no more
            // often for it.
            let ship = self.check_over(ship, now)?;
            let next = match ship.stage {
                Stage::Asked => self.asked(&ship, now)?,
                _ if ship.next.as_deref().and_then(t).is_some_and(|n| now < n) => Next::On,
                Stage::Approved => self.approved(&ship, now)?,
                Stage::Merging => self.merging(&ship, now)?,
            };
            if matches!(next, Next::Over) {
                with(&self.dir, now, |s| s.ships.retain(|x| x.id != ship.id))?;
                self.running().remove(&ship.id);
            }
        }
        self.steps_on(now)
    }

    // ---- what was asked ----

    fn wants_to_ship(&self, w: &Want, now: Timestamp) -> std::io::Result<()> {
        // Only those it names, when it names any.
        let named = |n: Option<u64>, title: &str, project: &str| w.which().is(n, title, project);
        let number = |url: &str| PrRef::parse(url).map(|p| p.number);
        if let Some(session) = &w.session {
            // A reply that names another PR than the one it is on is about
            // that one.
            let its = read(&self.dir)?.pr(session).and_then(|p| number(&p.url));
            let held = self.held.get(session);
            if !w.which().names() || held.is_none_or(|h| named(its, &h.title, &h.project)) {
                return self.ship(w, session, now);
            }
        }
        let (mut here, mut there) = self.in_question(w, now)?;
        if here.iter().any(|(h, p)| named(number(&p.url), &h.title, &h.project)) || there.iter().any(|e| named(number(&e.url), &e.title, &e.project)) {
            here.retain(|(h, p)| named(number(&p.url), &h.title, &h.project));
            there.retain(|e| named(number(&e.url), &e.title, &e.project));
        } else if w.which().names() && here.len() + there.len() == 1 {
            // It named another than the one there is: asked, never guessed.
            return self.which(w, &here, &there, "That isn't the PR that is ready. Ship this one?", now);
        }
        match (here.as_slice(), there.as_slice()) {
            ([], []) => self.say(&w.id, "No PR is ready to ship", None, &[], None, now),
            ([(h, _)], []) => self.ship(w, &h.session, now),
            _ => self.which(w, &here, &there, if here.is_empty() { "Its session runs on another machine. Press Ship on its own message:" } else { "Which one?" }, now),
        }
    }

    /// The PRs open now that "it" could be: of sessions held here, and of
    /// those the person's other machines hold. One GitHub says is merged or
    /// closed is not; one it can't say of is.
    #[allow(clippy::type_complexity)]
    fn in_question(&self, w: &Want, now: Timestamp) -> std::io::Result<(Vec<(HeldSession, Pr)>, Vec<super::Elsewhere>)> {
        adopt(&self.dir, now)?;
        let state = read(&self.dir)?;
        let mut here = Vec::new();
        let open = self.held.list().into_iter().rev().filter_map(|h| state.open(&h.session).cloned().map(|p| (h, p)));
        for (h, p) in open.take(MOST_ASKED) {
            let Some(pr) = PrRef::parse(&p.url) else { continue };
            match self.gh.view(&pr) {
                Ok(v) if v.state != "OPEN" => self.over(&h.session, &p.url, v.state == "MERGED", now)?,
                _ => here.push((h, p)),
            }
        }
        let open = |e: &&super::Elsewhere| PrRef::parse(&e.url).is_some_and(|pr| self.gh.view(&pr).map_or(true, |v| v.state == "OPEN"));
        Ok((here, w.elsewhere.iter().filter(open).cloned().collect()))
    }

    /// `session`'s PR `url` found merged, or closed: no longer to ship.
    pub(super) fn over(&self, session: &str, url: &str, merged: bool, now: Timestamp) -> std::io::Result<()> {
        with(&self.dir, now, |s| {
            for p in s.prs.iter_mut().filter(|p| p.session == session && p.url == url) {
                if merged {
                    p.merged.get_or_insert_with(|| now.to_string());
                } else {
                    p.closed = true;
                }
            }
        })
    }

    /// The question `text` over the PRs it could be: those here as buttons.
    fn which(&self, w: &Want, here: &[(HeldSession, Pr)], there: &[super::Elsewhere], text: &str, now: Timestamp) -> std::io::Result<()> {
        let label = |title: &str, project: &str, url: &str| format!("#{} {} · {}", PrRef::parse(url).map_or(0, |p| p.number), cut(title, MAX_TITLE), cut(project, 40));
        let shown = &here[..here.len().min(MAX_BUTTONS)];
        let buttons: Vec<(Press, String)> = shown.iter().enumerate().map(|(i, (h, p))| (Press::Pick(i as u8), label(&h.title, &h.project, &p.url))).collect();
        let picks: Vec<String> = shown.iter().map(|(h, _)| h.session.clone()).collect();
        let mut lines = vec![text.to_string()];
        if here.len() > shown.len() {
            lines.push(format!("And {} more: reply with its number", here.len() - shown.len()));
        }
        let away: Vec<String> = there.iter().take(MAX_BUTTONS).map(|e| format!("{} (on another machine: press Ship on its own message)", label(&e.title, &e.project, &e.url))).collect();
        lines.extend(away);
        self.say_with(&w.id, &lines.join("\n"), None, &buttons, About { picks, ..About::default() }, now)
    }

    fn wants_to_know(&self, w: &Want, now: Timestamp) -> std::io::Result<()> {
        let (here, there) = match &w.session {
            Some(session) => {
                let pr = read(&self.dir)?.open(session).cloned();
                (self.held.get(session).zip(pr).into_iter().collect(), Vec::new())
            }
            None => self.in_question(w, now)?,
        };
        match (here.as_slice(), there.as_slice()) {
            ([(h, p)], []) => {
                let (stands, text) = self.standing(h, p, now)?;
                let repo = p.repo().filter(|_| stands == Stands::Merged);
                let buttons = match (stands, &repo) {
                    (Stands::Ready, _) => vec![(Press::Ship, "Ship".to_string())],
                    (_, Some(repo)) => self.step_buttons(repo, None),
                    _ => Vec::new(),
                };
                self.say_with(&w.id, &text, Some(&h.session), &buttons, About { repo, ..About::default() }, now)
            }
            ([], []) => self.lately(w, now),
            _ => self.which(w, &here, &there, "These are open, and none is merged. Ship one?", now),
        }
    }

    /// What was merged lately said, when nothing is left to ship: with its
    /// steps, and when each last ended well.
    fn lately(&self, w: &Want, now: Timestamp) -> std::io::Result<()> {
        let state = read(&self.dir)?;
        let Some(p) = state.prs.iter().rev().filter(|p| w.session.as_ref().is_none_or(|s| p.session == *s)).find(|p| p.lately(now)) else {
            return self.say(&w.id, "No PR is open", w.session.as_deref(), &[], None, now);
        };
        let repo = p.repo();
        let buttons = repo.as_deref().map(|r| self.step_buttons(r, None)).unwrap_or_default();
        let mut lines: Vec<String> = self.held.get(&p.session).map(|h| head(Stands::Merged, &h)).into_iter().collect();
        lines.push(if buttons.is_empty() { "It is merged. gruntas does not release or deploy it".into() } else { "It is merged".into() });
        lines.extend(repo.iter().flat_map(|r| self.stood(r, &state)));
        lines.push(p.url.clone());
        self.say_with(&w.id, &lines.join("\n"), Some(&p.session), &buttons, About { repo, ..About::default() }, now)
    }

    /// Where `h`'s open PR stands, in words.
    fn standing(&self, h: &HeldSession, p: &Pr, now: Timestamp) -> std::io::Result<(Stands, String)> {
        let state = read(&self.dir)?;
        let stands = state.stands(&h.session).unwrap_or(Stands::Ready);
        let Some(pr) = PrRef::parse(&p.url) else { return Ok((stands, head(stands, h))) };
        let checks = self.gh.view(&pr).and_then(|v| if v.state == "OPEN" { Ok(Some((self.gh.rules(&pr, &v.base_ref_name)?, self.gh.checks(&pr, &v.head_ref_oid)?))) } else { self.over(&h.session, &p.url, v.state == "MERGED", now).map(|()| None).map_err(|e| Unread::Later(e.to_string())) });
        let said = match checks {
            Ok(None) => return Ok(match read(&self.dir)?.stands(&h.session) {
                Some(Stands::Merged) => (Stands::Merged, format!("{}\n{}", head(Stands::Merged, h), p.url)),
                _ => (Stands::Shipping, format!("PR #{} is closed on GitHub, and not merged\n{}", pr.number, p.url)),
            }),
            Ok(Some((rules, checks))) => match judge(&rules.required, &checks) {
                Standing::Passing => "its checks pass".to_string(),
                Standing::Running(n) => format!("these checks still run: {}", names(&n)),
                Standing::Failed(f) => format!("these checks failed: {}", names(&f.into_iter().map(|f| f.name).collect::<Vec<_>>())),
                Standing::Missing(n) if self.command(h).is_some() => format!("{} runs here once you approve", names(&n)),
                Standing::Missing(n) => format!("it still needs {}", names(&n)),
            },
            Err(_) => "GitHub couldn't be asked about its checks just now".into(),
        };
        let what = if stands == Stands::Shipping { "is on its way" } else { "is open, and not merged" };
        Ok((stands, format!("{}\nPR #{} {what}: {said}\n{}", head(stands, h), pr.number, p.url)))
    }

    // ---- asking to approve ----

    /// `session`'s PR asked to be shipped, in `w`.
    fn ship(&self, w: &Want, session: &str, now: Timestamp) -> std::io::Result<()> {
        adopt(&self.dir, now)?;
        let state = read(&self.dir)?;
        let Some(held) = self.held.get(session) else { return self.say(&w.id, "That session is no longer kept here, so its PR is shipped on GitHub", None, &[], None, now) };
        let Some(p) = state.pr(session).cloned() else { return self.say(&w.id, "It has no PR yet. gruntas opens one when its turn ends with changes", Some(session), &[], None, now) };
        let under_way = state.ships.iter().find(|s| s.session == session);
        if under_way.is_some_and(|s| s.stage != Stage::Asked) {
            return self.say(&w.id, &format!("{}\nYou approved it already. You'll hear here once it is merged, or why not", head(Stands::Shipping, &held)), Some(session), &[], None, now);
        }
        let Some(pr) = PrRef::parse(&p.url) else { return Ok(()) };
        let refuse = |why: &str, fix: Fix| self.refuse(&w.id, &held, why, fix, now);
        let (view, rules) = match self.gh.view(&pr).and_then(|v| self.gh.rules(&pr, &v.base_ref_name).map(|r| (v, r))) {
            Ok(read) => read,
            Err(e) => {
                let (why, fix) = unread(&e, &pr.host);
                return refuse(&why, fix);
            }
        };
        if view.state == "MERGED" {
            return self.merged(&w.id, &held, &p.url, &pr, &view, now);
        }
        if let Some(why) = never(&held, &view, &rules) {
            return refuse(&why, Fix::Again);
        }
        if let Some(s) = under_way {
            if s.head == view.head_ref_oid && since(Some(&s.asked), now) < TWICE {
                return Ok(());
            }
            self.close(&s.asking(), Resolution::Withdrawn, now)?;
            self.edit(&s.asking(), "Asked again below", now)?;
        }
        self.ask(&held, &p, &pr, &view, &rules, (w.message, None), now)
    }

    /// The person asked to approve `view`'s head: a decision of this
    /// daemon's, and one message with its Face ID button. In place of the
    /// session's ship before it, in one write, so a crash leaves neither two
    /// nor an approval of a commit that is no longer the head. `asked`: the
    /// chat message it was asked for in, and why it is asked afresh.
    #[allow(clippy::too_many_arguments)]
    fn ask(&self, held: &HeldSession, p: &Pr, pr: &PrRef, view: &View, rules: &Rules, (message, moved): (i64, Option<&str>), now: Timestamp) -> std::io::Result<()> {
        let mut facts: Vec<String> = moved.map(String::from).into_iter().collect();
        facts.push(format!("{} file{} change, +{} −{}", view.changed_files, if view.changed_files == 1 { "" } else { "s" }, view.additions, view.deletions));
        facts.push(format!("Head commit {}", short(&view.head_ref_oid)));
        facts.push(match (rules.required.as_slice(), self.command(held)) {
            ([], _) => format!("{} requires no check, so every check it has must pass", cut(&view.base_ref_name, 60)),
            (need, Some(_)) => format!("Checks: {} must pass, run here if missing", names(need)),
            (need, None) => format!("Checks: {} must pass", names(need)),
        });
        let room = MAX_CONTEXT.saturating_sub(facts.iter().map(|f| f.chars().count() + LINE.chars().count()).sum::<usize>());
        facts.extend(added(p.first.as_deref(), view, &p.url, room));
        let ship = Ship {
            id: gruntas_store::new_id(),
            session: held.session.clone(),
            url: p.url.clone(),
            base: view.base_ref_name.clone(),
            head: view.head_ref_oid.clone(),
            // As the store keeps them: an approval is of these very words.
            question: cut(&question(pr, view), MAX_QUESTION),
            context: cut(&facts.join(LINE), MAX_CONTEXT),
            stage: Stage::Asked,
            asked: now.to_string(),
            message,
            approved: None,
            next: None,
            told_waiting: false,
            held_up: None,
            missing: None,
            checked: None,
            took: false,
            told_unknown: false,
        };
        // Kept before it is asked: an answer always finds what it approves.
        with(&self.dir, now, |s| {
            s.ships.retain(|x| x.session != ship.session);
            s.ships.push(ship.clone());
        })?;
        self.open(&ship, now)
    }

    /// `ship`'s decision opened, and said.
    fn open(&self, ship: &Ship, now: Timestamp) -> std::io::Result<()> {
        let Err(why) = self.put(&ship.asking(), now)? else { return Ok(()) };
        // Never tried for ever: said, and asked again by the person.
        with(&self.dir, now, |s| s.ships.retain(|x| x.id != ship.id))?;
        self.say(&ship.id, &format!("It couldn't be asked about: {why}"), Some(&ship.session), &[(Press::Ship, "Ship".into())], None, now)
    }

    /// `a` opened as a decision, and said on one message; else why it can't
    /// be. Again after a reboot took the lists, under the same ids.
    pub(super) fn put(&self, a: &Asking<'_>, now: Timestamp) -> std::io::Result<Result<(), String>> {
        let list = a.list();
        // The button's nonce first, under the event the change log would ring
        // the decision by: it is said here, and rung by nobody else.
        let item = Item::Decision { decision: a.id.into(), project: NOT_A_REPO.into(), list: list.clone() };
        let nonce = rings::nonce_for(&self.dir, Class::Decision, item, &format!("decision:{}", a.id), now)?;
        let opened = Store::update(&self.dir, now, |s| {
            if s.list(NOT_A_REPO, &list).is_none_or(|l| l.state.is_finished()) {
                s.put(NOT_A_REPO, &list, Claim { title: a.title.into(), reference: None, tasks: Vec::new(), holder: a.holder.into(), started_by: None }, now)?;
            }
            let new = NewDecision { key: format!("{}:{}", a.kind, a.id), kind: Some(a.kind.into()), question: a.question.into(), context: Some(a.context.into()), options: vec![a.yes.into(), NO.into()], reversible: false, ..NewDecision::default() };
            s.ask(NOT_A_REPO, &list, new, a.holder, now, || a.id.into()).cloned()
        })?;
        let d = match opened {
            Ok(d) => d,
            Err(r) => return Ok(Err(cut(&r.to_string(), 200))),
        };
        let card = super::card(&d);
        let button = Button::FaceId { text: "Approve with Face ID".into(), nonce };
        follow::say(&self.dir, ChatSend::Message { id: id_of(&format!("ask:{}", a.id)), label: None, text: card.text, buttons: vec![button], item: Some(ChatItem::Decision { decision: a.id.into() }), ring: None }, now).map(Ok)
    }

    /// `a`'s message edited to `text`, with no button.
    pub(super) fn edit(&self, a: &Asking<'_>, text: &str, now: Timestamp) -> std::io::Result<()> {
        follow::say(&self.dir, ChatSend::Edit { of: id_of(&format!("ask:{}", a.id)), label: None, text: format!("{}\n{text}", a.question), buttons: Vec::new() }, now)
    }

    /// `a`'s decision closed, and its list with it.
    pub(super) fn close(&self, a: &Asking<'_>, how: Resolution, now: Timestamp) -> std::io::Result<()> {
        let list = a.list();
        let closed = Store::update(&self.dir, now, |s| {
            if s.decision(a.id).is_some_and(|d| matches!(d.state, DecisionState::Open | DecisionState::Answered)) {
                s.resolve(a.id, how, None, now)?;
            }
            let rest = s.decisions().iter().any(|d| d.project == NOT_A_REPO && d.list == list && matches!(d.state, DecisionState::Open | DecisionState::Answered));
            if !rest && s.list(NOT_A_REPO, &list).is_some_and(|l| !l.state.is_finished()) {
                s.set_state(NOT_A_REPO, &list, lists::ListState::Completed, now)?;
            }
            Ok(())
        })?;
        closed.map_err(|r| std::io::Error::other(r.to_string()))
    }

    /// How the decision `a`, asked at `asked`, stands: closed as it is seen
    /// answered or too old, `otherwise` said on it then.
    pub(super) fn answered(&self, a: &Asking<'_>, asked: &str, otherwise: &str, now: Timestamp) -> std::io::Result<Answered> {
        let store = Store::read(&self.dir, now)?;
        let Some(d) = store.decision(a.id) else { return Ok(Answered::Lost) };
        if d.state == DecisionState::Open && since(Some(&asked.to_string()), now) < OPEN_FOR {
            return Ok(Answered::NotYet);
        }
        if approves(a, d) {
            return Ok(Answered::Yes);
        }
        let (how, text) = if d.state == DecisionState::Answered { (Resolution::Applied, otherwise) } else { (Resolution::Withdrawn, "No longer open") };
        self.close(a, how, now)?;
        self.edit(a, text, now)?;
        Ok(Answered::No)
    }

    // ---- the ship ----

    fn asked(&self, ship: &Ship, now: Timestamp) -> std::io::Result<Next> {
        match self.answered(&ship.asking(), &ship.asked, "Not shipped", now)? {
            Answered::NotYet => Ok(Next::On),
            Answered::No => Ok(Next::Over),
            // A reboot took the lists with it.
            Answered::Lost => self.open(ship, now).map(|()| Next::On),
            Answered::Yes => {
                let ship = Ship { stage: Stage::Approved, approved: Some(now.to_string()), ..ship.clone() };
                with(&self.dir, now, |s| s.ships.iter_mut().filter(|x| x.id == ship.id).for_each(|x| *x = ship.clone()))?;
                self.close(&ship.asking(), Resolution::Applied, now)?;
                self.edit(&ship.asking(), "Approved. Shipping", now)?;
                self.approved(&ship, now)
            }
        }
    }

    /// `ship` as GitHub has its PR now, when it is still the one approved;
    /// else what came of it.
    #[allow(clippy::type_complexity)]
    fn look(&self, ship: &Ship, now: Timestamp) -> std::io::Result<Result<(HeldSession, PrRef, View, Rules), Next>> {
        let Some(held) = self.held.get(&ship.session) else {
            let text = match ship.stage {
                Stage::Merging => format!("GitHub was asked to merge it, and its session is no longer kept here to say whether it did. Look at the PR:\n{}", ship.url),
                _ => "Not shipped: its session is no longer kept here. Its PR is still open on GitHub".into(),
            };
            self.say(&ship.id, &text, None, &[], None, now)?;
            return Ok(Err(Next::Over));
        };
        let Some(pr) = PrRef::parse(&ship.url) else { return Ok(Err(Next::Over)) };
        let view = match self.gh.view(&pr) {
            Ok(v) if v.state == "MERGED" => return self.merged(&ship.id, &held, &ship.url, &pr, &v, now).map(|()| Err(Next::Over)),
            v => v,
        };
        let (view, rules) = match view.and_then(|v| self.gh.rules(&pr, &v.base_ref_name).map(|r| (v, r))) {
            Ok(read) => read,
            Err(e) if ship.stage == Stage::Merging => return self.unknown(ship, &held, &pr, &away(&e, &pr.host), now).map(Err),
            Err(e) => {
                let (why, fix) = unread(&e, &pr.host);
                return self.hold_up(ship, &held, &why, fix, now).map(Err);
            }
        };
        if let Some(why) = never(&held, &view, &rules) {
            return self.refuse(&ship.id, &held, &why, Fix::Again, now).map(|()| Err(Next::Over));
        }
        if view.head_ref_oid != ship.head || view.base_ref_name != ship.base {
            let what = if view.head_ref_oid == ship.head { format!("Its target changed from {} after you approved, so this is asked again", cut(&ship.base, 60)) } else { format!("The branch moved from {} after you approved, so this is asked again", short(&ship.head)) };
            let p = read(&self.dir)?.pr(&ship.session).filter(|p| p.url == ship.url).cloned();
            if let Some(p) = p {
                self.ask(&held, &p, &pr, &view, &rules, (ship.message, Some(&what)), now)?;
            }
            return Ok(Err(Next::Over));
        }
        Ok(Ok((held, pr, view, rules)))
    }

    fn approved(&self, ship: &Ship, now: Timestamp) -> std::io::Result<Next> {
        let (held, pr, view, rules) = match self.look(ship, now)? {
            Ok(read) => read,
            Err(next) => return Ok(next),
        };
        let checks = match self.gh.checks(&pr, &ship.head) {
            Ok(c) => c,
            Err(e) => {
                let (why, fix) = unread(&e, &pr.host);
                return self.hold_up(ship, &held, &why, fix, now);
            }
        };
        let standing = judge(&rules.required, &checks);
        // What it left running on GitHub, if anything, it finishes no more.
        if let (Standing::Running(_), Some(output)) = (&standing, ship.checked.as_ref().and_then(|c| c.failed.as_ref())) {
            let unmet: Vec<String> = rules.required.iter().filter(|n| !checks.iter().any(|c| c.name == **n && c.state == merge::State::Passed)).cloned().collect();
            return self.failed_here(ship, &held, &pr, &unmet, output, now);
        }
        match standing {
            Standing::Passing => self.mergeable(ship, &held, &pr, &view, now),
            Standing::Running(n) => self.wait(ship, &held, &n, None, now),
            Standing::Failed(f) => {
                let which: Vec<String> = f.iter().map(|f| f.name.clone()).collect();
                let fix = Fix::Session(failure(&pr, ship, &which, &links(&f)));
                self.refuse(&ship.id, &held, &format!("{} failed", names(&which)), fix, now).map(|()| Next::Over)
            }
            Standing::Missing(n) => self.missing(ship, &held, &pr, &n, now),
        }
    }

    /// The `missing` required checks: the person's check command run on the
    /// approved commit, once, when they set one.
    fn missing(&self, ship: &Ship, held: &HeldSession, pr: &PrRef, missing: &[String], now: Timestamp) -> std::io::Result<Next> {
        let which = names(missing);
        let from = ship.missing.clone().unwrap_or_else(|| now.to_string());
        let Some((clone, command)) = self.command(held) else {
            // Its checks may not have been reported yet: a while first, from
            // when no other ran.
            if since(Some(&from), now) < self.pace.settle {
                return self.wait(ship, held, missing, Some(from), now);
            }
            let why = format!("{which} hasn't run. Set the command that runs it, at a terminal in its clone, then press Ship:");
            return self.refuse(&ship.id, held, &why, Fix::Command("gruntas trust --ship-check '<command>'".into()), now).map(|()| Next::Over);
        };
        let Some(checked) = &ship.checked else {
            self.check(ship, pr, clone, command);
            return self.wait(ship, held, missing, Some(from), now);
        };
        match (&checked.failed, &checked.not_run) {
            (Some(output), _) => self.failed_here(ship, held, pr, missing, output, now),
            (None, Some(why)) => self.refuse(&ship.id, held, &format!("{which} didn't run here: {}", cut(&crate::redact::redacted(why), 300)), Fix::Again, now).map(|()| Next::Over),
            // It passed, and GitHub does not show its status yet, or not yet
            // that of a check that waited for the others.
            (None, None) if since(Some(&checked.at), now).min(since(Some(&from), now)) < self.pace.settle => self.wait(ship, held, missing, Some(from), now),
            (None, None) => self.refuse(&ship.id, held, &format!("the check command passed here, and {which} still isn't on GitHub. It has to post that status itself"), Fix::Again, now).map(|()| Next::Over),
        }
    }

    /// The check command ran here and did not pass, for the checks `which`.
    fn failed_here(&self, ship: &Ship, held: &HeldSession, pr: &PrRef, which: &[String], output: &str, now: Timestamp) -> std::io::Result<Next> {
        let fix = Fix::Session(failure(pr, ship, which, output));
        self.refuse(&ship.id, held, &format!("{} didn't pass when it ran here", names(which)), fix, now).map(|()| Next::Over)
    }

    /// The person's check command for `held`'s project here, with its clone.
    fn command(&self, held: &HeldSession) -> Option<(PathBuf, String)> {
        let clone = (self.clone_of)(&held.project)?;
        self.checks.command(&clone).map(|c| (clone, c))
    }

    fn running(&self) -> std::sync::MutexGuard<'_, HashMap<String, mpsc::Receiver<Result<(), Unpassed>>>> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `ship` with how its check ended, kept, once it has: what it posted is
    /// then read at once.
    fn check_over(&self, mut ship: Ship, now: Timestamp) -> std::io::Result<Ship> {
        let ended = match self.running().get(&ship.id).map(|r| r.try_recv()) {
            None | Some(Err(mpsc::TryRecvError::Empty)) => return Ok(ship),
            Some(Ok(done)) => done,
            Some(Err(mpsc::TryRecvError::Disconnected)) => Err(Unpassed::NotRun("the check ended without a word".into())),
        };
        let (failed, not_run) = match ended {
            Ok(()) => (None, None),
            Err(Unpassed::Failed(output)) => (Some(output), None),
            Err(Unpassed::NotRun(why)) => (None, Some(why)),
        };
        (ship.checked, ship.next) = (Some(Checked { at: now.to_string(), failed, not_run }), None);
        with(&self.dir, now, |s| s.ships.iter_mut().filter(|x| x.id == ship.id).for_each(|x| (x.checked, x.next) = (ship.checked.clone(), None)))?;
        self.running().remove(&ship.id);
        Ok(ship)
    }

    /// `ship`'s check, started when it is not running. A daemon that starts
    /// again finds none running, and starts it.
    fn check(&self, ship: &Ship, pr: &PrRef, clone: PathBuf, command: String) {
        let mut running = self.running();
        if running.contains_key(&ship.id) {
            return;
        }
        let job = Job { ship: ship.id.clone(), clone, repo: pr.repo(), oid: ship.head.clone(), base: ship.base.clone(), command, step: false };
        let (done, ended) = mpsc::channel();
        let run = self.run.clone();
        let begun = std::thread::Builder::new().name("ship-check".into()).spawn(move || {
            let _ = done.send(run(&job));
        });
        // No thread to be had now: the next look tries again.
        if begun.is_ok() {
            running.insert(ship.id.clone(), ended);
        }
    }

    /// Its checks pass: merged, when GitHub says it can be.
    fn mergeable(&self, ship: &Ship, held: &HeldSession, pr: &PrRef, view: &View, now: Timestamp) -> std::io::Result<Next> {
        let onto = cut(&ship.base, 60);
        match view.merge_state_status.as_str() {
            "CLEAN" | "UNSTABLE" | "HAS_HOOKS" => {
                // Written before GitHub is asked: from here on a daemon that
                // starts again looks at the PR first.
                let ship = Ship { stage: Stage::Merging, held_up: None, ..ship.clone() };
                with(&self.dir, now, |s| s.ships.iter_mut().filter(|x| x.id == ship.id).for_each(|x| *x = ship.clone()))?;
                self.merging(&ship, now)
            }
            "DIRTY" => self.refuse(&ship.id, held, &format!("it conflicts with {onto}"), Fix::Session(format!("Pull request #{} conflicts with {onto}, so gruntas can't merge it. Merge {onto} into your branch, resolve the conflicts and commit.", pr.number)), now).map(|()| Next::Over),
            "BEHIND" => self.refuse(&ship.id, held, &format!("{onto} moved on, and it only takes a branch that is up to date"), Fix::Session(format!("Pull request #{} is behind {onto}, which takes only an up-to-date branch. Merge {onto} into your branch and commit.", pr.number)), now).map(|()| Next::Over),
            "BLOCKED" => match view.review_decision.as_deref() {
                Some("REVIEW_REQUIRED") => self.refuse(&ship.id, held, &format!("{onto} needs a review of it on GitHub first"), Fix::Again, now).map(|()| Next::Over),
                Some("CHANGES_REQUESTED") => self.refuse(&ship.id, held, "a review on GitHub asks for changes", Fix::Again, now).map(|()| Next::Over),
                // GitHub may not have counted a check that just passed.
                _ => self.hold_up(ship, held, &format!("a rule of {onto} on GitHub blocks it"), Fix::Again, now),
            },
            _ => self.hold_up(ship, held, "GitHub couldn't work out whether it merges", Fix::Again, now),
        }
    }

    /// GitHub asked to merge the approved commit, once it is known not to
    /// have: after a restart in the middle, the merge may have happened. It is
    /// "not shipped" only once GitHub shows the PR unmerged (`unknown`).
    fn merging(&self, ship: &Ship, now: Timestamp) -> std::io::Result<Next> {
        let (held, pr, _, rules) = match self.look(ship, now)? {
            Ok(read) => read,
            Err(next) => return Ok(next),
        };
        if ship.took {
            return self.unknown(ship, &held, &pr, TOOK, now);
        }
        // Too long after the approval to merge it unasked.
        if ship.told_unknown {
            return self.refuse(&ship.id, &held, "GitHub answers again, and hasn't merged it", Fix::Again, now).map(|()| Next::Over);
        }
        let Some(method) = rules.method else {
            return self.refuse(&ship.id, &held, &format!("GitHub allows no way to merge into {}", cut(&ship.base, 60)), Fix::Again, now).map(|()| Next::Over);
        };
        let said = self.gh.merge(&pr, &ship.head, method);
        // Whatever gh said, what GitHub has now is what happened.
        match (self.gh.view(&pr), said) {
            (Ok(v), said) if v.state == "MERGED" => {
                eprintln!("gruntas: {} was merged at {}, as the person approved in decision {}{}", ship.url, ship.head, ship.id, if said.is_ok() { "" } else { " (GitHub's answer was lost)" });
                self.merged(&ship.id, &held, &ship.url, &pr, &v, now).map(|()| Next::Over)
            }
            (Ok(v), Err(_)) if v.head_ref_oid != ship.head => self.again(ship, SignedDuration::ZERO, now),
            (Ok(_), Err(Unread::Later(why))) => self.refuse(&ship.id, &held, &format!("GitHub didn't merge it: {}", cut(&why, 160)), Fix::Again, now).map(|()| Next::Over),
            (Ok(_), Err(e)) => {
                let (why, fix) = unread(&e, &pr.host);
                self.hold_up(ship, &held, &why, fix, now)
            }
            (Err(e), Err(_)) => self.unknown(ship, &held, &pr, &away(&e, &pr.host), now),
            // It took the merge, and does not show it yet.
            (_, Ok(())) => {
                let ship = Ship { took: true, ..ship.clone() };
                with(&self.dir, now, |s| s.ships.iter_mut().filter(|x| x.id == ship.id).for_each(|x| x.took = true))?;
                self.unknown(&ship, &held, &pr, TOOK, now)
            }
        }
    }

    /// `ship`'s merge was asked for, and `why` it isn't known whether it was
    /// done: said once, past `Pace::settle`, and looked at until it is known,
    /// for `Pace::most`.
    fn unknown(&self, ship: &Ship, held: &HeldSession, pr: &PrRef, why: &str, now: Timestamp) -> std::io::Result<Next> {
        let from = ship.held_up.clone().unwrap_or_else(|| now.to_string());
        let waited = since(Some(&from), now);
        let head = head(Stands::Shipping, held);
        if waited >= self.pace.most {
            let text = format!("{head}\nIt still isn't known whether PR #{} was merged, and gruntas no longer looks. {why}. Look at the PR:\n{}", pr.number, ship.url);
            return self.say(&ship.id, &text, Some(&held.session), &[(Press::Ship, "Ship".into())], None, now).map(|()| Next::Over);
        }
        let tell = waited >= self.pace.settle;
        if tell && !ship.told_unknown {
            let text = format!("{head}\nIt isn't known yet whether PR #{} was merged. {why}. You'll hear here once it is known\n{}", pr.number, ship.url);
            self.say(&format!("unknown:{}", ship.id), &text, Some(&held.session), &[], None, now)?;
        }
        with(&self.dir, now, |s| s.ships.iter_mut().filter(|x| x.id == ship.id).for_each(|x| (x.held_up, x.told_unknown) = (Some(from.clone()), x.told_unknown || tell)))?;
        self.again(ship, self.pace.look, now)
    }

    // ---- what is said ----

    /// `ship` looked at again after `after`.
    fn again(&self, ship: &Ship, after: SignedDuration, now: Timestamp) -> std::io::Result<Next> {
        with(&self.dir, now, |s| s.ships.iter_mut().filter(|x| x.id == ship.id).for_each(|x| x.next = Some((now + after).to_string())))?;
        Ok(Next::On)
    }

    /// `ship` held up by `why`, which may pass by itself: looked at again
    /// for `Pace::settle`, and while its check runs here, then said.
    fn hold_up(&self, ship: &Ship, held: &HeldSession, why: &str, fix: Fix, now: Timestamp) -> std::io::Result<Next> {
        let from = ship.held_up.clone().unwrap_or_else(|| now.to_string());
        if since(Some(&from), now) >= self.pace.settle && !self.running().contains_key(&ship.id) {
            return self.refuse(&ship.id, held, why, fix, now).map(|()| Next::Over);
        }
        with(&self.dir, now, |s| s.ships.iter_mut().filter(|x| x.id == ship.id).for_each(|x| x.held_up = Some(from.clone())))?;
        self.again(ship, self.pace.look, now)
    }

    /// `ship` waits for the checks `on`, `missing` since then when they are:
    /// said once, past `Pace::quiet`.
    fn wait(&self, ship: &Ship, held: &HeldSession, on: &[String], missing: Option<String>, now: Timestamp) -> std::io::Result<Next> {
        let waited = since(ship.approved.as_ref(), now);
        if waited >= self.pace.most {
            return self.refuse(&ship.id, held, &format!("{} still hasn't finished", names(on)), Fix::Again, now).map(|()| Next::Over);
        }
        if waited >= self.pace.quiet && !ship.told_waiting {
            let text = format!("{}\nWaiting for {}. You'll hear here once it is merged, or why not", head(Stands::Shipping, held), names(on));
            self.say(&format!("waiting:{}", ship.id), &text, Some(&held.session), &[], None, now)?;
        }
        with(&self.dir, now, |s| s.ships.iter_mut().filter(|x| x.id == ship.id).for_each(|x| (x.told_waiting, x.held_up, x.missing) = (x.told_waiting || waited >= self.pace.quiet, None, missing.clone())))?;
        self.again(ship, self.pace.look, now)
    }

    /// `held`'s PR said merged, with its link, and a button for each step that
    /// comes after.
    fn merged(&self, about: &str, held: &HeldSession, url: &str, pr: &PrRef, view: &View, now: Timestamp) -> std::io::Result<()> {
        self.over(&held.session, url, true, now)?;
        let text = format!("{}\nPR #{} is in {}\n{url}", head(Stands::Merged, held), pr.number, cut(&view.base_ref_name, 60));
        let repo = key(&pr.repo());
        let buttons = self.step_buttons(&repo, Some(&view.base_ref_name));
        self.say_with(about, &text, Some(&held.session), &buttons, About { repo: Some(repo), ..About::default() }, now)
    }

    /// `held`'s PR said not shipped: why, and the one fix.
    fn refuse(&self, about: &str, held: &HeldSession, why: &str, fix: Fix, now: Timestamp) -> std::io::Result<()> {
        let text = format!("{}\nNot shipped: {why}", head(Stands::Ready, held));
        let ship = [(Press::Ship, "Ship".to_string())];
        match fix {
            Fix::Session(words) => self.say(about, &text, Some(&held.session), &[(Press::Fix, "Send to the session".into())], Some(words), now),
            Fix::Command(command) => self.say(about, &format!("{text}\n{command}"), Some(&held.session), &ship, None, now),
            Fix::Again => self.say(about, &text, Some(&held.session), &ship, None, now),
        }
    }

    pub(super) fn say(&self, about: &str, text: &str, session: Option<&str>, buttons: &[(Press, String)], fix: Option<String>, now: Timestamp) -> std::io::Result<()> {
        self.say_with(about, text, session, buttons, About { fix, ..About::default() }, now)
    }

    /// `text` said once for `about`, kept first so a press or a reply on it
    /// finds what it is about.
    pub(super) fn say_with(&self, about: &str, text: &str, session: Option<&str>, buttons: &[(Press, String)], its: About, now: Timestamp) -> std::io::Result<()> {
        let About { picks, fix, step, repo } = its;
        let id = id_of(&format!("said:{about}"));
        let said = Said { id: id.clone(), at: now.to_string(), text: text.to_string(), session: session.map(String::from), picks, fix, step, repo };
        with(&self.dir, now, |s: &mut State| {
            s.said.retain(|m| m.id != id);
            s.said.push(said);
        })?;
        let buttons = buttons.iter().map(|(p, text)| Button::Press { text: cut(text, MAX_SHORT), reference: p.reference() }).collect();
        follow::say(&self.dir, ChatSend::Message { id: id.clone(), label: None, text: text.to_string(), buttons, item: Some(ChatItem::Decision { decision: id }), ring: None }, now)
    }
}

/// What a press or a reply on a message is about, beside its session.
#[derive(Default)]
pub(super) struct About {
    pub picks: Vec<String>,
    pub fix: Option<String>,
    pub step: Option<String>,
    pub repo: Option<String>,
}

/// How a decision stands.
pub(super) enum Answered {
    NotYet,
    Yes,
    No,
    /// It is gone from the lists.
    Lost,
}

/// Whether `d`, as it stands, approves `a`: the decision this daemon minted,
/// asking what it asked, answered by a person with its first option.
fn approves(a: &Asking<'_>, d: &Decision) -> bool {
    let same = is_ship(d) && d.kind.as_deref() == Some(a.kind) && !d.reversible && d.id == a.id && d.question == a.question && d.context.as_deref() == Some(a.context);
    let yes = d.options.first().filter(|o| o.label == a.yes).map(|o| Choice::Option(o.id.clone()));
    let person = |a: &lists::Answer| a.by.kind == OriginKind::Person && a.by.role.is_none() && Some(&a.choice) == yes.as_ref();
    same && d.state == DecisionState::Answered && d.answer.as_ref().is_some_and(person)
}

/// Why gruntas ships `view` whatever is approved: not at all.
fn never(held: &HeldSession, view: &View, rules: &Rules) -> Option<String> {
    if view.is_cross_repository || view.head_ref_name != held.branch {
        return Some("its PR isn't the one gruntas opened for this session".into());
    }
    if view.state != "OPEN" {
        return Some("its PR is closed on GitHub".into());
    }
    if view.is_draft {
        return Some("it is a draft on GitHub. Mark it ready there first".into());
    }
    rules.queue.then(|| format!("{} merges through a queue, which gruntas doesn't add to. Merge it on GitHub", cut(&view.base_ref_name, 60)))
}

/// What the person is asked: the PR, its title, its repository and target.
fn question(pr: &PrRef, view: &View) -> String {
    let base = cut(&view.base_ref_name, 80);
    let around = format!("Ship PR #{} \"\" into {base} of {}?", pr.number, pr.name).chars().count();
    let title = cut(&view.title, MAX_QUESTION.saturating_sub(around).clamp(20, 120));
    cut(&format!("Ship PR #{} \"{title}\" into {base} of {}?", pr.number, pr.name), MAX_QUESTION)
}

/// The commits `view` has since `first`, the head the chat was first shown,
/// a line each within `room` characters; every one of them when that commit
/// is not known, or is no longer in it. Those that do not fit are counted,
/// with where to read them.
fn added(first: Option<&str>, view: &View, url: &str, room: usize) -> Vec<String> {
    if first == Some(view.head_ref_oid.as_str()) {
        return Vec::new();
    }
    let at = first.and_then(|f| view.commits.iter().position(|c| c.oid == f));
    let (title, new) = match (at, first) {
        (Some(i), _) => ("Added since it was first shown:", &view.commits[i + 1..]),
        (None, Some(_)) => ("Rewritten since it was first shown. Its commits:", &view.commits[..]),
        (None, None) => ("Its commits:", &view.commits[..]),
    };
    let sep = LINE.chars().count();
    // GitHub lists the first 100 only.
    let unlisted = new.last().is_none_or(|c| c.oid != view.head_ref_oid);
    let rest = |n: usize| format!("{} more, all at {url}/commits", if unlisted { "And".to_string() } else { format!("And {n}") });
    let mut out = vec![title.to_string()];
    let mut left = room.saturating_sub(title.chars().count() + sep + rest(1000).chars().count() + sep);
    for c in new {
        let line = format!("{} {}", c.oid.get(..7).unwrap_or(&c.oid), cut(&c.message_headline, 50).replace('•', "·"));
        let size = line.chars().count() + sep;
        if size > left {
            break;
        }
        left -= size;
        out.push(line);
    }
    let shown = out.len() - 1;
    if shown < new.len() || unlisted {
        out.push(rest(new.len() - shown));
    }
    out
}

fn links(failed: &[Reported]) -> String {
    failed.iter().filter_map(|f| f.link.as_ref().map(|l| format!("{}: {}", cut(&f.name, 80), cut(l, 300)))).collect::<Vec<_>>().join("\n")
}

/// What the session is sent of a failure: which check, on what, and what it
/// said, its secrets taken out.
fn failure(pr: &PrRef, ship: &Ship, which: &[String], said: &str) -> String {
    let said = crate::redact::redacted(said);
    let kept: String = said.chars().skip(said.chars().count().saturating_sub(DETAIL)).collect();
    format!("gruntas could not merge pull request #{}: {} failed on commit {}. Fix it and commit; gruntas pushes your branch when your turn ends. What it said:\n{}", pr.number, names(which), short(&ship.head), kept.trim())
}
