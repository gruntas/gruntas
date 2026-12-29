//! The merge (OC12): a PR on GitHub read, its checks judged, and merged, with
//! the person's own `gh` sign-in on this machine. Called by the daemon's ship
//! (`sync::ship`) alone, once the person approved that commit; no session,
//! rule or assistant reaches it.
//!
//! What it never does:
//! - merge any commit but the one approved: `--match-head-commit`, which
//!   GitHub itself holds the PR's head to;
//! - bypass protection: no `--admin`, and `gh pr merge` without it refuses a
//!   PR its base's rules block. GitHub's REST merge is not used, as it takes
//!   an admin's merge past them;
//! - turn on auto-merge (`--auto`), nor add to a merge queue;
//! - pick the target: GitHub merges a PR into its own base, which the ship
//!   holds to the one approved.
//!
//! **The required checks** are what the base's branch protection and rulesets
//! name, both readable by anyone who can read the repository. Where they name
//! none, every check the commit has is held to instead: nobody said which of
//! them do not matter.

use super::GhPrOpener;
use serde::Deserialize;
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

pub mod after;

/// How long one `gh` may take: it asks GitHub without a limit of its own.
const GH_WITHIN: Duration = Duration::from_secs(90);

/// A PR by its place: read from its link, exactly as GitHub writes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrRef {
    pub host: String,
    /// `owner/name`.
    pub name: String,
    pub number: u64,
}

impl PrRef {
    /// The PR `url` links to; none for anything but
    /// `https://host/owner/name/pull/N`.
    pub fn parse(url: &str) -> Option<PrRef> {
        let (repo, number) = url.strip_prefix("https://").and_then(|_| url.rsplit_once("/pull/"))?;
        let (host, slug) = super::slug(repo)?;
        let number = number.parse().ok().filter(|n| *n > 0)?;
        let name = slug.strip_prefix(&format!("{host}/"))?.to_string();
        // Read back whole: nothing in the link was dropped.
        (format!("https://{host}/{name}/pull/{number}") == url).then_some(PrRef { host, name, number })
    }

    /// `gh`'s `--repo` for it: `host/owner/name`.
    pub fn repo(&self) -> String {
        format!("{}/{}", self.host, self.name)
    }
}

/// The repository a remote's address `url` names, as `host/owner/name`; none
/// for one that is no GitHub remote's.
pub fn repo_of(url: &str) -> Option<String> {
    super::slug(url).map(|(_, repo)| repo)
}

/// Why GitHub could not be asked, or did not answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unread {
    /// No `gh` here, or none signed in for the PR's host.
    NoSignIn,
    /// GitHub has no such thing (404), or this sign-in may not see it.
    NotFound,
    /// Anything else: tried again.
    Later(String),
}

/// A PR as GitHub has it now.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub title: String,
    /// `OPEN`, `CLOSED` or `MERGED`.
    pub state: String,
    #[serde(default)]
    pub is_draft: bool,
    pub base_ref_name: String,
    pub head_ref_name: String,
    pub head_ref_oid: String,
    pub is_cross_repository: bool,
    #[serde(default)]
    pub additions: u64,
    #[serde(default)]
    pub deletions: u64,
    #[serde(default)]
    pub changed_files: u64,
    /// `CLEAN`, `BLOCKED`, `BEHIND`, `DIRTY`, `UNSTABLE`, `HAS_HOOKS`,
    /// `UNKNOWN` while GitHub works it out.
    #[serde(default)]
    pub merge_state_status: String,
    #[serde(default)]
    pub review_decision: Option<String>,
    /// Oldest first; GitHub lists the first 100.
    #[serde(default)]
    pub commits: Vec<Commit>,
}

const VIEWED: &str = "title,state,isDraft,baseRefName,headRefName,headRefOid,isCrossRepository,additions,deletions,changedFiles,mergeStateStatus,reviewDecision,commits";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub oid: String,
    #[serde(default)]
    pub message_headline: String,
}

/// A way to merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Merge,
    Squash,
    Rebase,
}

impl Method {
    fn flag(self) -> &'static str {
        match self {
            Method::Merge => "--merge",
            Method::Squash => "--squash",
            Method::Rebase => "--rebase",
        }
    }
}

/// What the PR's base and repository ask of a merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    /// The checks that must pass, by name.
    pub required: Vec<String>,
    /// The method to merge with: one the repository and its base allow, the
    /// person's own default when it is one of them. None when they allow none.
    pub method: Option<Method>,
    /// The base takes merges through a merge queue only.
    pub queue: bool,
}

/// How a check on a commit stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Passed,
    Running,
    Failed,
}

/// A check reported on a commit: a check run, or a status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reported {
    pub name: String,
    pub state: State,
    pub link: Option<String>,
}

/// How a commit's checks stand, taken together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    Passing,
    /// These have not finished; none that must pass failed.
    Running(Vec<String>),
    Failed(Vec<Reported>),
    /// These are required, nothing reported them, and nothing runs that may
    /// yet; every other required one passed.
    Missing(Vec<String>),
}

/// `reported`, on one commit, held to the `required` checks; to every one
/// reported when none is required. A name reported more than once stands as
/// its worst. One nothing reported is missing only once no check of the commit
/// runs: GitHub reports a job that waits for others as they finish.
pub fn judge(required: &[String], reported: &[Reported]) -> Standing {
    let held: Vec<&Reported> = reported.iter().filter(|r| required.is_empty() || required.contains(&r.name)).collect();
    let names = |of: State| -> Vec<String> {
        let mut n: Vec<String> = held.iter().filter(|r| r.state == of).map(|r| r.name.clone()).collect();
        n.dedup();
        n
    };
    let failed: Vec<Reported> = held.iter().filter(|r| r.state == State::Failed).map(|r| (*r).clone()).collect();
    if !failed.is_empty() {
        return Standing::Failed(failed);
    }
    let running = names(State::Running);
    if !running.is_empty() {
        return Standing::Running(running);
    }
    let missing: Vec<String> = required.iter().filter(|n| !held.iter().any(|r| r.name == **n)).cloned().collect();
    let mut others: Vec<String> = reported.iter().filter(|r| r.state == State::Running).map(|r| r.name.clone()).collect();
    others.dedup();
    match (missing.is_empty(), others.is_empty()) {
        (true, _) => Standing::Passing,
        (false, true) => Standing::Missing(missing),
        (false, false) => Standing::Running(others),
    }
}

/// GitHub, asked with the `gh` on this machine.
#[derive(Default)]
pub struct Gh(GhPrOpener);

impl Gh {
    /// With the `gh` at `gh`: a test's fake.
    pub fn with_gh(gh: impl Into<std::path::PathBuf>) -> Gh {
        Gh(GhPrOpener::with_gh(gh))
    }

    /// `gh args`, run where the PR's opening runs it (no repository, never a
    /// prompt), its output when it succeeded within `GH_WITHIN`.
    fn ask(&self, args: &[&str]) -> Result<Vec<u8>, Unread> {
        let Some(mut c) = self.0.asking(args) else { return Err(Unread::Later("this machine has no directory to run gh in".into())) };
        let child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let Ok(child) = child else { return Err(Unread::NoSignIn) };
        let o = within(child, GH_WITHIN).ok_or_else(|| Unread::Later("GitHub did not answer in time".into()))?;
        if o.status.success() { Ok(o.stdout) } else { Err(unread(&String::from_utf8_lossy(&o.stderr))) }
    }

    fn json<T: for<'de> Deserialize<'de>>(&self, args: &[&str]) -> Result<T, Unread> {
        serde_json::from_slice(&self.ask(args)?).map_err(|e| Unread::Later(format!("gh's answer did not read: {e}")))
    }

    /// Every page of the API's `path` on `pr`'s host.
    fn pages<T: for<'de> Deserialize<'de>>(&self, pr: &PrRef, path: &str) -> Result<Vec<T>, Unread> {
        self.pages_of(&pr.host, &pr.name, path)
    }

    /// Every page of the API's `path` of the repository `name` on `host`.
    fn pages_of<T: for<'de> Deserialize<'de>>(&self, host: &str, name: &str, path: &str) -> Result<Vec<T>, Unread> {
        let out = self.ask(&["api", "--hostname", host, "--paginate", &format!("repos/{name}/{path}")])?;
        serde_json::Deserializer::from_slice(&out).into_iter::<T>().collect::<Result<_, _>>().map_err(|e| Unread::Later(format!("GitHub's answer did not read: {e}")))
    }

    /// `pr` as it is now.
    pub fn view(&self, pr: &PrRef) -> Result<View, Unread> {
        self.json(&["pr", "view", &pr.number.to_string(), "--repo", &pr.repo(), "--json", VIEWED])
    }

    /// What a merge into `base` of `pr`'s repository has to meet.
    pub fn rules(&self, pr: &PrRef, base: &str) -> Result<Rules, Unread> {
        let base = encoded(base);
        let branch: Branch = self.pages(pr, &format!("branches/{base}"))?.into_iter().next().ok_or_else(|| Unread::Later("GitHub said nothing of the branch".into()))?;
        let rulesets: Vec<Rule> = match self.pages::<Vec<Rule>>(pr, &format!("rules/branches/{base}?per_page=100")) {
            Ok(pages) => pages.into_iter().flatten().collect(),
            // A GitHub Enterprise Server older than rulesets, or a plan
            // without them for a private repository: there are none.
            Err(Unread::NotFound) => Vec::new(),
            Err(Unread::Later(why)) if why.contains("Upgrade to GitHub") => Vec::new(),
            Err(e) => return Err(e),
        };
        let repo: Repo = self.json(&["repo", "view", &pr.repo(), "--json", "mergeCommitAllowed,squashMergeAllowed,rebaseMergeAllowed,viewerDefaultMergeMethod"])?;
        Ok(rules(&branch, &rulesets, &repo))
    }

    /// Every check reported on the commit `oid`.
    pub fn checks(&self, pr: &PrRef, oid: &str) -> Result<Vec<Reported>, Unread> {
        let statuses: Vec<Statuses> = self.pages(pr, &format!("commits/{oid}/status?per_page=100"))?;
        let runs: Vec<Runs> = self.pages(pr, &format!("commits/{oid}/check-runs?per_page=100"))?;
        let of_status = statuses.into_iter().flat_map(|p| p.statuses).map(|s| Reported { state: status_state(&s.state), name: s.context, link: s.target_url });
        let of_run = runs.into_iter().flat_map(|p| p.check_runs).map(|r| Reported { state: run_state(&r.status, r.conclusion.as_deref()), name: r.name, link: r.html_url });
        Ok(of_status.chain(of_run).collect())
    }

    /// `pr` merged by `method` into its own base, only while its head is
    /// `oid`. What `gh` said when it did not: whether GitHub merged it is
    /// what `view` says next.
    pub fn merge(&self, pr: &PrRef, oid: &str, method: Method) -> Result<(), Unread> {
        self.ask(&["pr", "merge", &pr.number.to_string(), "--repo", &pr.repo(), "--match-head-commit", oid, method.flag()]).map(drop)
    }
}

/// `child`'s output, once it is over; none, and `child` stopped, past
/// `limit`.
pub(crate) fn within(mut child: std::process::Child, limit: Duration) -> Option<Output> {
    use std::io::Read;
    let read = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = r.map(|mut r| r.read_to_end(&mut b));
            b
        })
    };
    let (out, err) = (read(child.stdout.take().map(|r| Box::new(r) as _)), read(child.stderr.take().map(|r| Box::new(r) as _)));
    let until = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(Output { status, stdout: out.join().unwrap_or_default(), stderr: err.join().unwrap_or_default() }),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// What `gh`'s words on stderr come to.
fn unread(said: &str) -> Unread {
    if said.contains("gh auth login") || said.contains("HTTP 401") {
        return Unread::NoSignIn;
    }
    if said.contains("HTTP 404") {
        return Unread::NotFound;
    }
    let last = said.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("gh failed");
    Unread::Later(gruntas_client::lists::clean(last).chars().take(200).collect())
}

/// A branch's name as one part of the API's path.
fn encoded(branch: &str) -> String {
    branch.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

#[derive(Default, Deserialize)]
struct Branch {
    #[serde(default)]
    protection: Option<Protection>,
}

#[derive(Default, Deserialize)]
struct Protection {
    #[serde(default)]
    required_status_checks: Option<Contexts>,
}

#[derive(Default, Deserialize)]
struct Contexts {
    #[serde(default)]
    contexts: Vec<String>,
    #[serde(default)]
    checks: Vec<Context>,
}

#[derive(Deserialize)]
struct Context {
    context: String,
}

#[derive(Deserialize)]
struct Rule {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    parameters: Option<Parameters>,
}

#[derive(Default, Deserialize)]
struct Parameters {
    #[serde(default)]
    required_status_checks: Vec<Context>,
    #[serde(default)]
    allowed_merge_methods: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repo {
    merge_commit_allowed: bool,
    squash_merge_allowed: bool,
    rebase_merge_allowed: bool,
    #[serde(default)]
    viewer_default_merge_method: String,
}

#[derive(Deserialize)]
struct Statuses {
    statuses: Vec<Status>,
}

#[derive(Deserialize)]
struct Status {
    context: String,
    state: String,
    #[serde(default)]
    target_url: Option<String>,
}

#[derive(Deserialize)]
struct Runs {
    check_runs: Vec<CheckRun>,
}

#[derive(Deserialize)]
struct CheckRun {
    name: String,
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
}

fn status_state(s: &str) -> State {
    match s {
        "success" => State::Passed,
        "pending" => State::Running,
        _ => State::Failed,
    }
}

/// GitHub counts a neutral or skipped run as passed.
fn run_state(status: &str, conclusion: Option<&str>) -> State {
    match (status, conclusion) {
        ("completed", Some("success" | "neutral" | "skipped")) => State::Passed,
        ("completed", _) => State::Failed,
        _ => State::Running,
    }
}

fn rules(branch: &Branch, rulesets: &[Rule], repo: &Repo) -> Rules {
    let mut required: Vec<String> = Vec::new();
    let classic = branch.protection.as_ref().and_then(|p| p.required_status_checks.as_ref());
    let named = classic.into_iter().flat_map(|c| c.contexts.iter().chain(c.checks.iter().map(|x| &x.context)));
    let ruled = rulesets.iter().filter_map(|r| r.parameters.as_ref()).flat_map(|p| p.required_status_checks.iter().map(|x| &x.context));
    for name in named.chain(ruled) {
        if !required.contains(name) {
            required.push(name.clone());
        }
    }
    let linear = rulesets.iter().any(|r| r.kind == "required_linear_history");
    let taken = |word: &str| rulesets.iter().filter_map(|r| r.parameters.as_ref()).all(|p| p.allowed_merge_methods.is_empty() || p.allowed_merge_methods.iter().any(|m| m == word));
    let allowed: Vec<(Method, &str)> = [(Method::Squash, "squash", repo.squash_merge_allowed), (Method::Merge, "merge", repo.merge_commit_allowed && !linear), (Method::Rebase, "rebase", repo.rebase_merge_allowed)]
        .into_iter()
        .filter(|(_, word, on)| *on && taken(word))
        .map(|(m, word, _)| (m, word))
        .collect();
    let method = allowed.iter().find(|(_, word)| repo.viewer_default_merge_method.eq_ignore_ascii_case(word)).or(allowed.first()).map(|(m, _)| *m);
    Rules { required, method, queue: rulesets.iter().any(|r| r.kind == "merge_queue") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reported(name: &str, state: State) -> Reported {
        Reported { name: name.into(), state, link: None }
    }

    /// OC12: only a PR's own link names one, whole.
    #[test]
    fn oc12_a_pr_is_read_from_its_link_alone() {
        let pr = PrRef::parse("https://github.com/gruntas/gruntas/pull/42").unwrap();
        assert_eq!((pr.repo().as_str(), pr.number), ("github.com/gruntas/gruntas", 42));
        for url in ["https://github.com/gruntas/gruntas/pull/42/files", "http://github.com/a/b/pull/1", "https://github.com/a/b/pull/0", "https://github.com/a/b/pull/042", "https://x@github.com/a/b/pull/1", "https://github.com/a/b.git/pull/1", "https://github.com/a/-b/pull/1", "https://github.com/a/b/issues/1", "git@github.com:a/b/pull/1"] {
            assert_eq!(PrRef::parse(url), None, "{url}");
        }
    }

    /// OC12: failed first, then running, then missing; a check that is not
    /// required holds up nothing, and with none required every one counts.
    #[test]
    fn oc12_the_required_checks_are_judged_and_no_others() {
        let need = ["signoff".to_string(), "ci".to_string()];
        let on = |r: &[Reported]| judge(&need, r);
        assert_eq!(on(&[]), Standing::Missing(need.to_vec()));
        assert_eq!(on(&[reported("ci", State::Passed)]), Standing::Missing(vec!["signoff".into()]));
        assert_eq!(on(&[reported("ci", State::Running)]), Standing::Running(vec!["ci".into()]));
        assert_eq!(on(&[reported("ci", State::Running), reported("signoff", State::Failed)]), Standing::Failed(vec![reported("signoff", State::Failed)]));
        assert_eq!(on(&[reported("ci", State::Passed), reported("ci", State::Failed), reported("signoff", State::Passed)]), Standing::Failed(vec![reported("ci", State::Failed)]), "the worst of one name");
        assert_eq!(on(&[reported("ci", State::Passed), reported("signoff", State::Passed), reported("lint", State::Failed)]), Standing::Passing);
        assert_eq!(on(&[reported("ci", State::Passed), reported("signoff", State::Passed), reported("lint", State::Running)]), Standing::Passing);
        // What is missing may be reported once the others are over.
        assert_eq!(on(&[reported("ci", State::Passed), reported("lint", State::Running)]), Standing::Running(vec!["lint".into()]));
        assert_eq!(on(&[reported("ci", State::Passed), reported("lint", State::Failed)]), Standing::Missing(vec!["signoff".into()]));
        assert_eq!(judge(&[], &[]), Standing::Passing);
        assert_eq!(judge(&[], &[reported("lint", State::Failed)]), Standing::Failed(vec![reported("lint", State::Failed)]));
    }

    /// OC12: a method the repository and its base both allow, the person's
    /// own default when it is one.
    #[test]
    fn oc12_the_method_is_one_the_repository_allows() {
        let repo = |merge, squash, rebase, default: &str| Repo { merge_commit_allowed: merge, squash_merge_allowed: squash, rebase_merge_allowed: rebase, viewer_default_merge_method: default.into() };
        let rule = |json: &str| serde_json::from_str::<Vec<Rule>>(json).unwrap();
        let method = |rs: &str, r: Repo| rules(&Branch::default(), &rule(rs), &r).method;
        assert_eq!(method("[]", repo(true, true, true, "MERGE")), Some(Method::Merge));
        assert_eq!(method("[]", repo(true, false, true, "SQUASH")), Some(Method::Merge));
        assert_eq!(method(r#"[{"type":"required_linear_history"}]"#, repo(true, true, true, "MERGE")), Some(Method::Squash));
        assert_eq!(method(r#"[{"type":"pull_request","parameters":{"allowed_merge_methods":["rebase"]}}]"#, repo(true, true, true, "MERGE")), Some(Method::Rebase));
        assert_eq!(method(r#"[{"type":"pull_request","parameters":{"allowed_merge_methods":["rebase"]}}]"#, repo(true, true, false, "MERGE")), None);
        let r = rules(&serde_json::from_str(r#"{"protection":{"enabled":true,"required_status_checks":{"contexts":["signoff"],"checks":[{"context":"signoff","app_id":null}]}}}"#).unwrap(), &rule(r#"[{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"ci"}]}},{"type":"merge_queue","parameters":{}}]"#), &repo(true, true, true, ""));
        assert_eq!((r.required, r.queue), (vec!["signoff".to_string(), "ci".into()], true));
    }

    /// A branch's name is one part of the path, whatever is in it.
    #[test]
    fn oc12_a_branch_name_stays_one_part_of_the_path() {
        assert_eq!(encoded("release/2026.12"), "release%2F2026.12");
        assert_eq!(encoded("a?b#c"), "a%3Fb%23c");
    }

    /// GitHub's words: a sign-in missing, nothing there, anything else.
    #[test]
    fn oc12_what_gh_says_is_told_apart() {
        assert_eq!(unread("To get started with GitHub CLI, please run:  gh auth login"), Unread::NoSignIn);
        assert_eq!(unread("gh: Not Found (HTTP 404)"), Unread::NotFound);
        assert_eq!(unread("\nX Pull request is not mergeable\n"), Unread::Later("X Pull request is not mergeable".into()));
    }
}
