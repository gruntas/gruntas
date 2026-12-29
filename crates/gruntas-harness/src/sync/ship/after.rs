//! The steps after a merge (OC13): what the person named for a repository, at
//! a terminal on this machine (`crate::ship_checks`), like deploy and
//! release, asked for in the chat, approved as a merge is, run, and said.
//!
//! **Asked** (`wants_a_step`). The repository is the one the button's message
//! is about, or the replied-to session's; else the one with such a step, the
//! one a PR was merged into lately first, and asked for when there are more.
//! A PR that is not merged is said, and never taken for what the step would
//! run on. The decision names the step, the repository, the commit its default
//! branch is at, and what was merged since the step last ended well there.
//!
//! **Run** (`approved`), once the person approved that decision: when no other
//! step of the repository runs or was approved before it, the command as it
//! was when asked about, and the commit checked out afresh
//! (`check::Job::step`). `StepStage::Started` is kept before the command is
//! started, and one kept so is never started again (`run::Run`): a daemon that
//! starts later only follows it. A command that changed since, a commit the
//! branch no longer has, or an approval that waited past `Pace::most`, runs
//! nothing.
//!
//! **Followed** (`started`, `watched`): said once that it started, and once how
//! it ended, with its last lines when it failed, known secrets taken out. A
//! command that ends well and printed the link of a GitHub workflow's run, on
//! a line of its own, ends when that run does. While one is followed, no
//! upgrade restarts this daemon, and the machine stays awake.

use super::check::{Checkout, Job};
use super::flow::{cut, id_of, short, since, t, unread, About, Answered, Asking, Fix, Next, Shipper};
use super::run::{Look, Run};
use super::{key, read, with, Offer, Pr, Ran, State, Step, StepStage, Want, LINE, RUN, STEP_KIND};
use crate::pr::merge::after::{run_link, run_of, Merged, RunState, Since};
use crate::pr::merge::{PrRef, Unread};
use crate::ship_checks;
use crate::sync::commands::InFlight;
use crate::sync::{exec, follow};
use gruntas_client::chat::{ChatSend, MAX_BUTTONS, MAX_SHORT};
use gruntas_client::direction::ship::{step_title, Press};
use gruntas_client::lists::{Resolution, MAX_CONTEXT, MAX_QUESTION};
use jiff::{SignedDuration, Timestamp};
use sha2::Digest;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex, MutexGuard};

/// Two asks this close are one.
const TWICE: SignedDuration = SignedDuration::from_secs(60);
/// How many of a failure's last lines are said, and how much of them.
const LINES: usize = 15;
const MOST_SAID: usize = 1500;

/// Each clone with steps, and their names.
type Named = Vec<(PathBuf, Vec<String>)>;

/// What this process does for the runs under way.
#[derive(Default)]
pub(super) struct Under {
    /// The clones' steps as they were last told to the chat: none while the
    /// repository of one is not known, as its `origin` may be set later.
    offered: Mutex<Option<Named>>,
    runs: Mutex<HashMap<String, Here>>,
}

/// One run, for as long as this process follows it.
struct Here {
    /// Its commit's checkout, and how that ended once it has: asked again
    /// when what comes of it could not be kept.
    checkout: Option<mpsc::Receiver<Result<(), String>>>,
    checked_out: Option<Result<(), String>>,
    _flight: InFlight,
    _awake: Option<crate::awake::Hold>,
}

/// The repository of the clone at `root`: as its project is told apart, else
/// as its `origin` is written.
fn repository(root: &Path) -> Option<String> {
    use gruntas_client::project::{cached, syncs, Resolution};
    if let Resolution::Project(p) = cached(root)
        && syncs(&p.origin)
    {
        return Some(p.origin);
    }
    let o = gruntas_api::git::query(root).ok()?.args(["config", "--get", "remote.origin.url"]).output().ok()?;
    crate::pr::merge::repo_of(String::from_utf8_lossy(&o.stdout).trim()).map(|r| key(&r))
}

fn hashed(command: &str) -> String {
    gruntas_client::e2e::hex(&sha2::Sha256::digest(command.as_bytes()))
}

/// `host/owner/name` as a person says it.
fn plain(repo: &str) -> String {
    cut(repo.split_once('/').map_or(repo, |(_, name)| name), MAX_SHORT)
}

fn took(d: SignedDuration) -> String {
    match d.as_mins() {
        ..1 => "under a minute".into(),
        m @ 1..60 => format!("{m} min"),
        m => format!("{} h {} min", m / 60, m % 60),
    }
}

/// The last lines of a run's output: known secrets taken out before any is
/// cut.
fn last_lines(output: &[u8]) -> String {
    let whole = crate::redact::redacted(&exec::tail(output));
    let lines: Vec<String> = whole.lines().map(|l| cut(l, 300)).filter(|l| !l.is_empty()).collect();
    let mut said: Vec<&str> = lines[lines.len().saturating_sub(LINES)..].iter().map(String::as_str).collect();
    while said.len() > 1 && said.iter().map(|l| l.chars().count() + 1).sum::<usize>() > MOST_SAID {
        said.remove(0);
    }
    said.join("\n")
}

/// The workflow run an output names: the last link to one that is alone on
/// its line, on the repository's own GitHub, in all that is read back of it.
fn named(output: &[u8], repo: &str) -> Option<(String, u64)> {
    let host = |r: &str| r.split('/').next().map(str::to_ascii_lowercase);
    exec::plain(&String::from_utf8_lossy(output)).lines().rev().filter_map(|l| run_of(l.trim())).find(|(r, _)| host(r) == host(repo))
}

/// `new` a line each within `room` characters, under `title`; those that do
/// not fit are counted, with `link` to them all.
fn listed(title: String, new: &[Merged], link: &str, room: usize) -> Vec<String> {
    let sep = LINE.chars().count();
    let rest = |n: usize| format!("And {n} more, all at {link}");
    let mut left = room.saturating_sub(title.chars().count() + rest(1000).chars().count() + 2 * sep);
    let mut out = vec![title];
    for m in new {
        let line = format!("{} {}", m.sha.get(..7).unwrap_or(&m.sha), cut(&m.title(), 80).replace('•', "·"));
        let size = line.chars().count() + sep;
        if size > left {
            break;
        }
        left -= size;
        out.push(line);
    }
    let shown = out.len() - 1;
    if shown < new.len() {
        out.push(rest(new.len() - shown));
    }
    out
}

impl Step {
    /// Held by itself: no session's work, nor a list any session has.
    fn asking(&self) -> Asking<'_> {
        Asking { id: &self.id, holder: &self.id, title: "Step", kind: STEP_KIND, yes: RUN, question: &self.question, context: &self.context }
    }

    fn head(&self, how: &str) -> String {
        format!("{} {how} · {}", step_title(&self.name), plain(&self.repo))
    }

    /// The commit it runs on, in a line.
    fn on(&self) -> String {
        format!("Commit {} of {}", short(&self.oid), cut(&self.base, 60))
    }

    fn under_way(&self) -> bool {
        self.stage != StepStage::Asked
    }
}

impl State {
    /// The approved run of `repo` whose turn it is: one started, else the
    /// one approved first.
    fn turn(&self, repo: &str) -> Option<&str> {
        let its = || self.steps.iter().filter(|s| s.repo == repo && s.under_way());
        let begun = its().find(|s| s.stage != StepStage::Approved);
        begun.or_else(|| its().min_by_key(|s| s.approved.as_deref().and_then(t))).map(|s| s.id.as_str())
    }
}

impl Shipper {
    // ---- what is set ----

    /// The names of the steps set here kept for the chat, when they changed.
    pub(super) fn offer(&self, now: Timestamp) -> std::io::Result<()> {
        let set: Named = self.checks.stepped().into_iter().map(|root| (root.clone(), self.checks.steps(&root).into_iter().map(|s| s.name).collect())).collect();
        let mut last = self.steps.offered.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_ref() == Some(&set) {
            return Ok(());
        }
        let offers: Vec<Offer> = set.iter().filter_map(|(root, steps)| Some(Offer { repo: repository(root)?, root: root.display().to_string(), steps: steps.clone() })).collect();
        let whole = offers.len() == set.len();
        with(&self.dir, now, |s| s.offers = offers)?;
        *last = whole.then_some(set);
        Ok(())
    }

    /// The steps set for `repo` in the clones the person trusts here, each
    /// with its clone, read where they were set. One set in two clones is the
    /// first's.
    fn steps_of(&self, repo: &str) -> Vec<(PathBuf, ship_checks::Step)> {
        let offers = read(&self.dir).map(|s| s.offers).unwrap_or_default();
        let roots = offers.iter().filter(|o| o.repo == repo).map(|o| PathBuf::from(&o.root)).filter(|r| (self.trusted)(r));
        let mut out: Vec<(PathBuf, ship_checks::Step)> = Vec::new();
        for (root, step) in roots.flat_map(|r| self.checks.steps(&r).into_iter().map(move |s| (r.clone(), s))) {
            if !out.iter().any(|(_, s)| s.name == step.name) {
                out.push((root, step));
            }
        }
        out
    }

    fn step_of(&self, repo: &str, name: &str) -> Option<(PathBuf, String)> {
        self.steps_of(repo).into_iter().find(|(_, s)| s.name == name).map(|(root, s)| (root, s.command))
    }

    /// A button for each step of `repo`, as many as a message has; none after
    /// a merge into another branch than its default one, `base`, which no step
    /// runs on.
    pub(super) fn step_buttons(&self, repo: &str, base: Option<&str>) -> Vec<(Press, String)> {
        let steps = self.steps_of(repo);
        if steps.is_empty() {
            return Vec::new();
        }
        // Not known, they are offered: each asks first, and names its commit.
        if base.is_some_and(|b| self.gh.default_branch(repo).is_ok_and(|d| d != b)) {
            return Vec::new();
        }
        steps.into_iter().take(MAX_BUTTONS).map(|(_, s)| (Press::Step(s.name.clone()), step_title(&s.name))).collect()
    }

    /// When each step of `repo` last ended well, a line each.
    pub(super) fn stood(&self, repo: &str, state: &State) -> Vec<String> {
        let line = |(_, s): (PathBuf, ship_checks::Step)| {
            let title = step_title(&s.name);
            if state.steps.iter().any(|r| r.repo == repo && r.name == s.name && r.under_way()) {
                return format!("{title} is under way");
            }
            match state.ran.iter().find(|r| r.repo == repo && r.name == s.name) {
                Some(r) => format!("{title} last ended well on {}, on commit {}", r.at.get(..10).unwrap_or(&r.at), short(&r.oid)),
                None => format!("{title} has not ended well from here yet"),
            }
        };
        self.steps_of(repo).into_iter().map(line).collect()
    }

    // ---- what was asked ----

    pub(super) fn wants_a_step(&self, w: &Want, now: Timestamp) -> std::io::Result<()> {
        let Some(name) = w.step.as_deref() else { return Ok(()) };
        match &w.repo {
            Some(repo) => self.ask_step(w, name, repo, now),
            None => match self.repository_of(w, name, now)? {
                Some(repo) => self.ask_step(w, name, &repo, now),
                None => Ok(()),
            },
        }
    }

    /// The repository `w` asks for the step `name` of; none once something
    /// else was said.
    fn repository_of(&self, w: &Want, name: &str, now: Timestamp) -> std::io::Result<Option<String>> {
        let state = read(&self.dir)?;
        if let Some(session) = w.session.as_ref().filter(|s| !w.which().names() || self.is_named(w, &state, s)) {
            return self.repository_in(w, name, session, now);
        }
        let known = |r: &str| self.step_of(r, name).is_some();
        let mut having: Vec<&str> = state.offers.iter().map(|o| o.repo.as_str()).filter(|r| known(r)).filter(|r| self.names_it(w, &state, r)).collect();
        having.sort_unstable();
        having.dedup();
        if having.is_empty() {
            return self.not_set(w, name, None, now).map(|()| None);
        }
        let lately = |repo: &str| state.prs.iter().any(|p| p.lately(now) && p.repo().as_deref() == Some(repo));
        let recent: Vec<&str> = having.iter().copied().filter(|r| lately(r)).collect();
        let these = if recent.is_empty() { &having } else { &recent };
        let [repo] = these.as_slice() else { return self.which_repository(w, name, these, now).map(|()| None) };
        // One named by its PR is about that PR, whatever else was merged.
        let by_pr = w.which().names() && !w.which().is(None, "", repo);
        if (recent.is_empty() || by_pr)
            && let Some((session, pr)) = self.unmerged(&state, repo, |p| !by_pr || self.is_named(w, &state, &p.session), now)?
        {
            return self.not_merged(w, name, &session, &pr, now).map(|()| None);
        }
        Ok(Some(repo.to_string()))
    }

    /// The repository of `session`'s PR, once it is merged.
    fn repository_in(&self, w: &Want, name: &str, session: &str, now: Timestamp) -> std::io::Result<Option<String>> {
        let state = read(&self.dir)?;
        let Some(p) = state.pr(session) else {
            return self.say(&w.id, "It has no PR yet. gruntas opens one when its turn ends with changes", Some(session), &[], None, now).map(|()| None);
        };
        if p.merged.is_none() && self.is_open(p, now)? {
            return self.not_merged(w, name, session, p, now).map(|()| None);
        }
        Ok(p.repo())
    }

    /// Whether `w` names the PR of `session`.
    fn is_named(&self, w: &Want, state: &State, session: &str) -> bool {
        let title = self.held.get(session).map(|h| h.title).unwrap_or_default();
        state.pr(session).is_some_and(|p| w.which().is(PrRef::parse(&p.url).map(|p| p.number), &title, &p.repo().unwrap_or_default()))
    }

    /// Whether `w` names `repo`, or a PR of it; whatever names none does.
    fn names_it(&self, w: &Want, state: &State, repo: &str) -> bool {
        !w.which().names() || w.which().is(None, "", repo) || state.prs.iter().any(|p| p.repo().as_deref() == Some(repo) && self.is_named(w, state, &p.session))
    }

    /// Whether `p`, not known as merged, is still open: GitHub's word, and
    /// open when it can't say.
    fn is_open(&self, p: &Pr, now: Timestamp) -> std::io::Result<bool> {
        let Some(pr) = PrRef::parse(&p.url) else { return Ok(false) };
        match self.gh.view(&pr) {
            Ok(v) if v.state != "OPEN" => self.over(&p.session, &p.url, v.state == "MERGED", now).map(|()| false),
            _ => Ok(true),
        }
    }

    /// The latest open PR of `repo` a session held here has, among `these`.
    fn unmerged(&self, state: &State, repo: &str, these: impl Fn(&Pr) -> bool, now: Timestamp) -> std::io::Result<Option<(String, Pr)>> {
        for p in state.prs.iter().rev().filter(|p| p.repo().as_deref() == Some(repo) && these(p)) {
            let its = state.open(&p.session).is_some_and(|o| o.url == p.url) && self.held.get(&p.session).is_some();
            if its && self.is_open(p, now)? {
                return Ok(Some((p.session.clone(), p.clone())));
            }
        }
        Ok(None)
    }

    fn not_merged(&self, w: &Want, name: &str, session: &str, p: &Pr, now: Timestamp) -> std::io::Result<()> {
        let number = PrRef::parse(&p.url).map_or(0, |p| p.number);
        let repo = p.repo().filter(|r| self.step_of(r, name).is_some());
        let mut buttons = vec![(Press::Ship, "Ship".to_string())];
        buttons.extend(repo.as_ref().map(|_| (Press::Step(name.into()), format!("{} without it", step_title(name)))));
        let text = format!("PR #{number} isn't merged yet, so {name} would run without it\n{}", p.url);
        self.say_with(&w.id, &text, Some(session), &buttons, About { repo, ..About::default() }, now)
    }

    fn which_repository(&self, w: &Want, name: &str, repos: &[&str], now: Timestamp) -> std::io::Result<()> {
        let shown = &repos[..repos.len().min(MAX_BUTTONS)];
        let buttons: Vec<(Press, String)> = shown.iter().enumerate().map(|(i, r)| (Press::Pick(i as u8), format!("{} {}", step_title(name), plain(r)))).collect();
        let mut text = "Which one?".to_string();
        if repos.len() > shown.len() {
            text.push_str(&format!("\nAnd {} more: say its name, as in \"{name} {}\"", repos.len() - shown.len(), repos[shown.len()].rsplit('/').next().unwrap_or_default()));
        }
        self.say_with(&w.id, &text, None, &buttons, About { picks: shown.iter().map(|r| r.to_string()).collect(), step: Some(name.into()), ..About::default() }, now)
    }

    /// No step `name` is set, for `repo` when that is known: said, with those
    /// that are, and how to set it.
    fn not_set(&self, w: &Want, name: &str, repo: Option<&str>, now: Timestamp) -> std::io::Result<()> {
        let state = read(&self.dir)?;
        let its = || state.prs.iter().rev().find(|p| w.session.as_ref().map_or(p.lately(now), |s| p.session == *s)).and_then(Pr::repo);
        let repo = repo.map(String::from).or_else(its);
        let buttons = repo.as_deref().map(|r| self.step_buttons(r, None)).unwrap_or_default();
        let of = repo.as_deref().map(|r| format!(" for {}", plain(r))).unwrap_or_default();
        let mut text = format!("No step called {name} is set{of} on this machine. To set it, at a terminal in its clone:\ngruntas trust --ship-step {name}='<command>'");
        if !w.elsewhere.is_empty() {
            text.push_str("\nFor a session on another machine, press it on the message there that says its PR merged");
        }
        self.say_with(&w.id, &text, w.session.as_deref(), &buttons, About { repo, ..About::default() }, now)
    }

    // ---- asking to approve ----

    /// The person asked to approve the step `name` of `repo`, on the commit
    /// its default branch is at now.
    fn ask_step(&self, w: &Want, name: &str, repo: &str, now: Timestamp) -> std::io::Result<()> {
        let Some((_, command)) = self.step_of(repo, name) else { return self.not_set(w, name, Some(repo), now) };
        let about = || About { repo: Some(repo.to_string()), ..About::default() };
        let state = read(&self.dir)?;
        let before = state.steps.iter().find(|s| s.repo == repo && s.name == name);
        if let Some(s) = before.filter(|s| s.under_way()) {
            let text = format!("{}\nYou approved it already. You'll hear here how it ends", s.head("is under way"));
            return self.say_with(&w.id, &text, w.session.as_deref(), &[], about(), now);
        }
        let (base, tip, facts) = match self.facts(repo, name, &state) {
            Ok(f) => f,
            Err(e) => {
                let host = repo.split('/').next().unwrap_or_default();
                let (why, fix) = match e {
                    Unread::NotFound => ("GitHub doesn't show that repository to this machine's sign-in".into(), Fix::Again),
                    e => unread(&e, host),
                };
                // Its words end in the button it is pressed by.
                let why = why.replace("press Ship", &format!("press {}", step_title(name)));
                let command = if let Fix::Command(c) = fix { format!("\n{c}") } else { String::new() };
                return self.say_with(&w.id, &format!("{} · {}\nNot asked: {why}{command}", step_title(name), plain(repo)), w.session.as_deref(), &[(Press::Step(name.into()), step_title(name))], about(), now);
            }
        };
        if let Some(s) = before {
            if s.oid == tip.sha && s.command == hashed(&command) && since(Some(&s.asked), now) < TWICE {
                return Ok(());
            }
            self.close(&s.asking(), Resolution::Withdrawn, now)?;
            self.edit(&s.asking(), "Asked again below", now)?;
        }
        let step = Step {
            id: gruntas_store::new_id(),
            name: name.into(),
            repo: repo.into(),
            command: hashed(&command),
            // As the store keeps them: an approval is of these very words.
            question: cut(&format!("Run {name} for {} at commit {}?", plain(repo), short(&tip.sha)), MAX_QUESTION),
            context: cut(&facts.join(LINE), MAX_CONTEXT),
            base,
            oid: tip.sha,
            stage: StepStage::Asked,
            asked: now.to_string(),
            message: w.message,
            session: w.session.clone(),
            approved: None,
            started: None,
            told: false,
            run: None,
            next: None,
        };
        // Kept before it is asked: an answer always finds what it approves.
        with(&self.dir, now, |s| {
            s.steps.retain(|x| x.under_way() || (x.repo.as_str(), x.name.as_str()) != (repo, name));
            s.steps.push(step.clone());
        })?;
        self.open_step(&step, now)
    }

    /// `repo`'s default branch, the commit it is at, and what the person is
    /// told of running `name` on it.
    fn facts(&self, repo: &str, name: &str, state: &State) -> Result<(String, Merged, Vec<String>), Unread> {
        let base = self.gh.default_branch(repo)?;
        let tip = self.gh.tip(repo, &base)?;
        let shown = cut(&base, 60);
        let mut facts = vec![format!("{} of {shown}: {}", short(&tip.sha), cut(&tip.title(), 80).replace('•', "·"))];
        if let Some(other) = state.steps.iter().find(|s| s.repo == repo && s.under_way()) {
            facts.push(format!("It waits until {} is over", other.name));
        }
        let Some(ran) = state.ran.iter().find(|r| r.repo == repo && r.name == name) else {
            facts.push(format!("{} has not ended well from here before, so what was merged since isn't known", step_title(name)));
            return Ok((base, tip, facts));
        };
        let link = format!("https://{repo}/compare/{}...{}", short(&ran.oid), short(&tip.sha));
        let room = MAX_CONTEXT.saturating_sub(facts.iter().map(|f| f.chars().count() + LINE.chars().count()).sum::<usize>());
        let last = format!("since it last ended well, on {}", short(&ran.oid));
        match self.gh.since(repo, &ran.oid, &tip.sha)? {
            Since::Merged(new) if new.is_empty() => facts.push(format!("Nothing was merged {last}")),
            Since::Merged(new) => facts.extend(listed(format!("Merged {last}:"), &new, &link, room)),
            Since::Unlisted => facts.push(format!("More was merged {last}, than fits here: {link}")),
            Since::Rewritten => facts.push(format!("{shown} no longer has the commit it last ended well on, {}, so what was merged since isn't known", short(&ran.oid))),
        }
        Ok((base, tip, facts))
    }

    fn open_step(&self, step: &Step, now: Timestamp) -> std::io::Result<()> {
        let Err(why) = self.put(&step.asking(), now)? else { return Ok(()) };
        with(&self.dir, now, |s| s.steps.retain(|x| x.id != step.id))?;
        self.tell(&step.id, step, &format!("{} · {}\nIt couldn't be asked about: {why}", step_title(&step.name), plain(&step.repo)), Some(&step_title(&step.name)), now)
    }

    // ---- the run ----

    /// Each step asked for taken as far as it goes.
    pub(super) fn steps_on(&self, now: Timestamp) -> std::io::Result<()> {
        for step in read(&self.dir)?.steps {
            let next = match step.stage {
                StepStage::Asked => self.step_asked(&step, now)?,
                StepStage::Approved => self.approved_step(&step, now)?,
                StepStage::Started => self.started(&step, now)?,
                StepStage::Watched => self.watched(&step, now)?,
            };
            if matches!(next, Next::Over) {
                with(&self.dir, now, |s| s.steps.retain(|x| x.id != step.id))?;
                self.let_go(&step);
            }
        }
        Ok(())
    }

    fn runs(&self) -> MutexGuard<'_, HashMap<String, Here>> {
        self.steps.runs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Nothing of `step` left on this machine, once it is over.
    fn let_go(&self, step: &Step) {
        self.runs().remove(&step.id);
        if step.under_way() {
            Run::of(self.checks.home(), &step.id).clear();
            drop(Checkout::of(self.checks.home(), &step.repo, &step.id));
        }
    }

    fn keep(&self, step: &Step, now: Timestamp) -> std::io::Result<()> {
        with(&self.dir, now, |s| s.steps.iter_mut().filter(|x| x.id == step.id).for_each(|x| *x = step.clone()))
    }

    fn step_asked(&self, step: &Step, now: Timestamp) -> std::io::Result<Next> {
        match self.answered(&step.asking(), &step.asked, "Not run", now)? {
            Answered::NotYet => Ok(Next::On),
            Answered::No => Ok(Next::Over),
            // A reboot took the lists with it.
            Answered::Lost => self.open_step(step, now).map(|()| Next::On),
            Answered::Yes => {
                let step = Step { stage: StepStage::Approved, approved: Some(now.to_string()), ..step.clone() };
                self.keep(&step, now)?;
                self.close(&step.asking(), Resolution::Applied, now)?;
                let state = read(&self.dir)?;
                let before = state.turn(&step.repo).filter(|id| *id != step.id).and_then(|id| state.steps.iter().find(|s| s.id == id));
                self.edit(&step.asking(), &before.map_or("Approved".into(), |b| format!("Approved. It runs once {} is over", b.name)), now)?;
                self.approved_step(&step, now)
            }
        }
    }

    /// `step` started, when its turn has come and its commit is there.
    fn approved_step(&self, step: &Step, now: Timestamp) -> std::io::Result<Next> {
        if since(step.approved.as_ref(), now) >= self.pace.most {
            return self.not_run(step, "it waited too long after you approved it", now);
        }
        if read(&self.dir)?.turn(&step.repo) != Some(step.id.as_str()) {
            return Ok(Next::On);
        }
        let (clone, command) = match self.step_of(&step.repo, &step.name) {
            Some((clone, command)) if hashed(&command) == step.command => (clone, command),
            Some(_) => return self.not_run(step, "its command was changed after you were asked", now),
            None => return self.not_run(step, "it is no longer set on this machine", now),
        };
        match self.checked_out(step, clone) {
            None => Ok(Next::On),
            Some(Err(why)) => self.not_run(step, &cut(&crate::redact::redacted(&why), 300), now),
            Some(Ok(())) => {
                // Kept before it is started: from here on, whatever happens,
                // nothing starts it again.
                let step = Step { stage: StepStage::Started, started: Some(now.to_string()), ..step.clone() };
                self.keep(&step, now)?;
                let home = self.checks.home();
                let at = Checkout::of(home, &step.repo, &step.id);
                let begun = Run::of(home, &step.id).start(&command, &at.at);
                at.keep();
                match begun {
                    Ok(()) => {
                        eprintln!("gruntas: {} of {} started at {}, as the person approved in decision {}", step.name, step.repo, step.oid, step.id);
                        self.started(&step, now)
                    }
                    Err(why) => self.not_run(&step, &cut(&why, 300), now),
                }
            }
        }
    }

    /// `step`'s commit checked out, on a thread of its own: none while it is
    /// not over, or while this daemon is about to restart.
    fn checked_out(&self, step: &Step, clone: PathBuf) -> Option<Result<(), String>> {
        let mut runs = self.runs();
        if let Some(here) = runs.get_mut(&step.id) {
            if here.checked_out.is_none() {
                here.checked_out = match here.checkout.as_ref()?.try_recv() {
                    Ok(done) => Some(done),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => Some(Err("its commit could not be checked out".into())),
                };
            }
            return here.checked_out.clone();
        }
        let flight = InFlight::enter()?;
        let job = Job { ship: step.id.clone(), clone, repo: step.repo.clone(), oid: step.oid.clone(), base: step.base.clone(), command: String::new(), step: true };
        let (done, checkout) = mpsc::channel();
        let home = self.checks.home().to_path_buf();
        let begun = std::thread::Builder::new().name("ship-step".into()).spawn(move || {
            let out = job.checkout(&home);
            // With nobody left to run it, it goes again.
            if done.send(out.as_ref().map(drop).map_err(String::clone)).is_ok() {
                let _ = out.map(Checkout::keep);
            }
        });
        // No thread to be had now: the next look tries again.
        if begun.is_ok() {
            runs.insert(step.id.clone(), Here { checkout: Some(checkout), checked_out: None, _flight: flight, _awake: (self.awake)() });
        }
        None
    }

    /// `step`'s command was started, by this daemon or the one before it.
    fn started(&self, step: &Step, now: Timestamp) -> std::io::Result<Next> {
        self.follow(step);
        let run = Run::of(self.checks.home(), &step.id);
        let look = run.look();
        if look == Look::Never {
            return self.not_run(step, "gruntas restarted just before it", now);
        }
        if !step.told {
            self.tell(&format!("started:{}", step.id), step, &format!("{}\n{}", step.head("started"), step.on()), None, now)?;
            self.keep(&Step { told: true, ..step.clone() }, now)?;
        }
        match look {
            Look::Running if since(step.started.as_ref(), now) >= most_run() => {
                run.stop();
                self.failed(step, &format!("It was stopped after {} h, the most a step runs", most_run().as_hours()), &last_lines(&run.output()), now)
            }
            Look::Running => {
                run.trim();
                Ok(Next::On)
            }
            Look::Ended(0) => match named(&run.output(), &step.repo) {
                Some(at) => self.watch(step, at, now),
                None => self.ended_well(step, now),
            },
            Look::Ended(code) => self.failed(step, &format!("Exit code {code}"), &last_lines(&run.output()), now),
            Look::Gone | Look::Never => self.failed(step, "It was killed before it ended, so how far it got isn't known", &last_lines(&run.output()), now),
        }
    }

    /// `step` counted as work under way, by a daemon that did not start it
    /// too.
    fn follow(&self, step: &Step) {
        self.runs().entry(step.id.clone()).or_insert_with(|| Here { checkout: None, checked_out: None, _flight: InFlight::new(), _awake: (self.awake)() });
    }

    /// `step`'s command ended well and named the workflow run `at`: its end
    /// is the step's.
    fn watch(&self, step: &Step, at: (String, u64), now: Timestamp) -> std::io::Result<Next> {
        let link = run_link(&at.0, at.1);
        let step = Step { stage: StepStage::Watched, told: true, run: Some(at), next: None, ..step.clone() };
        self.keep(&step, now)?;
        let of = id_of(&format!("said:started:{}", step.id));
        follow::say(&self.dir, ChatSend::Edit { of, label: None, text: format!("{}\n{}\nIt goes on at GitHub:\n{link}", step.head("started"), step.on()), buttons: Vec::new() }, now)?;
        self.watched(&step, now)
    }

    /// The workflow run `step` named, looked at until it ends.
    fn watched(&self, step: &Step, now: Timestamp) -> std::io::Result<Next> {
        self.follow(step);
        let Some((repo, number)) = &step.run else { return Ok(Next::Over) };
        if step.next.as_deref().and_then(t).is_some_and(|n| now < n) {
            return Ok(Next::On);
        }
        let link = run_link(repo, *number);
        let waited = since(step.started.as_ref(), now);
        match self.gh.run(repo, *number) {
            Ok(RunState::Succeeded) => self.ended_well(step, now),
            Ok(RunState::Ended(how)) => self.failed(step, &format!("Its run on GitHub ended in {}", cut(&how, 60)), &link, now),
            // GitHub may not show it yet, or not answer for a while.
            Err(Unread::NotFound) if waited >= most_run() => self.failed(step, "GitHub doesn't show the run it named, so how it ended isn't known", &link, now),
            _ if waited >= self.pace.most => self.failed(step, "Its run on GitHub isn't known to have ended, and gruntas no longer looks", &link, now),
            _ => {
                self.keep(&Step { next: Some((now + self.pace.look).to_string()), ..step.clone() }, now)?;
                Ok(Next::On)
            }
        }
    }

    // ---- how it ended ----

    fn ended_well(&self, step: &Step, now: Timestamp) -> std::io::Result<Next> {
        let link = step.run.as_ref().map(|(r, n)| format!("\n{}", run_link(r, *n))).unwrap_or_default();
        self.tell(&step.id, step, &format!("{}\n{}, in {}{link}", step.head("done"), step.on(), took(since(step.started.as_ref(), now))), None, now)?;
        // In one write with its end: cut short before it, it is said again
        // under the same id, which the chat shows once.
        with(&self.dir, now, |s| {
            s.ran.retain(|r| (&r.repo, &r.name) != (&step.repo, &step.name));
            s.ran.push(Ran { repo: step.repo.clone(), name: step.name.clone(), oid: step.oid.clone(), at: now.to_string() });
            s.steps.retain(|x| x.id != step.id);
        })?;
        Ok(Next::Over)
    }

    fn failed(&self, step: &Step, why: &str, more: &str, now: Timestamp) -> std::io::Result<Next> {
        let text = format!("{}\n{}. {why}\n{more}", step.head("failed"), step.on());
        self.tell(&step.id, step, text.trim_end(), Some("Try again"), now).map(|()| Next::Over)
    }

    fn not_run(&self, step: &Step, why: &str, now: Timestamp) -> std::io::Result<Next> {
        self.tell(&step.id, step, &format!("{}\nNothing ran: {why}", step.head("did not run")), Some("Try again"), now).map(|()| Next::Over)
    }

    /// `text` said once for `about`, with the button `again`, which asks for
    /// the step afresh.
    fn tell(&self, about: &str, step: &Step, text: &str, again: Option<&str>, now: Timestamp) -> std::io::Result<()> {
        let buttons: Vec<(Press, String)> = again.map(|b| (Press::Step(step.name.clone()), b.to_string())).into_iter().collect();
        self.say_with(about, text, step.session.as_deref(), &buttons, About { repo: Some(step.repo.clone()), ..About::default() }, now)
    }
}

/// The most a step's command runs, as any command gruntas runs.
fn most_run() -> SignedDuration {
    SignedDuration::from_secs(exec::MAX_RUN.as_secs() as i64)
}
