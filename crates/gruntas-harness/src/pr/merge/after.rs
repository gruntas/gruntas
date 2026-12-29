//! What GitHub says for the steps after a merge (OC13, `sync::ship::after`),
//! read and never written: a repository's default branch and the commit it is
//! at, what was merged since another commit, and how a workflow's run stands.
//! A repository is named `host/owner/name`.

use super::{encoded, Gh, Unread};
use serde::Deserialize;

/// The run of a GitHub workflow `line` links to: its repository and its
/// number. None for anything but `https://host/owner/name/actions/runs/N`,
/// alone.
pub fn run_of(line: &str) -> Option<(String, u64)> {
    let (repo, number) = line.strip_prefix("https://").and_then(|_| line.rsplit_once("/actions/runs/"))?;
    let repo = super::repo_of(repo)?;
    let number = number.parse().ok().filter(|n| *n > 0)?;
    // Read back whole: nothing in the link was dropped.
    (run_link(&repo, number) == line).then_some((repo, number))
}

/// The link to the workflow run `number` of `repo`.
pub fn run_link(repo: &str, number: u64) -> String {
    format!("https://{repo}/actions/runs/{number}")
}

/// A commit of a branch.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Merged {
    pub sha: String,
    #[serde(default)]
    parents: Vec<Parent>,
    commit: Message,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Parent {
    sha: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Message {
    message: String,
}

impl Merged {
    /// What it brought, in a line: a merged PR's number and title, else its
    /// message's first line.
    pub fn title(&self) -> String {
        let mut lines = self.commit.message.lines().map(str::trim).filter(|l| !l.is_empty());
        let first = lines.next().unwrap_or_default();
        let number = first.strip_prefix("Merge pull request #").and_then(|r| r.split_once(' ')).map(|(n, _)| n);
        match (number, lines.next()) {
            (Some(n), Some(title)) => format!("#{n} {title}"),
            _ => first.to_string(),
        }
    }
}

/// What a branch has at one commit that it had not at another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Since {
    /// What was merged into it, the newest first; none when nothing was.
    Merged(Vec<Merged>),
    /// More than GitHub lists.
    Unlisted,
    /// It no longer has the older commit: its history was rewritten.
    Rewritten,
}

/// What `head` has over the older commit: what it was merged by, and not
/// each commit of what was merged.
fn since(pages: Vec<Compared>, head: &str) -> Since {
    match pages.first().map(|p| p.status.as_str()) {
        Some("identical") => return Since::Merged(Vec::new()),
        Some("ahead") => {}
        _ => return Since::Rewritten,
    }
    let mut all: std::collections::HashMap<String, Merged> = pages.into_iter().flat_map(|p| p.commits).map(|c| (c.sha.clone(), c)).collect();
    let (mut out, mut at) = (Vec::new(), Some(head.to_string()));
    while let Some(c) = at.and_then(|sha| all.remove(&sha)) {
        at = c.parents.first().map(|p| p.sha.clone());
        out.push(c);
    }
    if out.is_empty() { Since::Unlisted } else { Since::Merged(out) }
}

#[derive(Deserialize)]
struct Compared {
    status: String,
    #[serde(default)]
    commits: Vec<Merged>,
}

/// How a workflow's run stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunState {
    Running,
    Succeeded,
    /// It ended otherwise, in GitHub's word: `failure`, `cancelled`.
    Ended(String),
}

#[derive(Deserialize)]
struct WorkflowRun {
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    default_branch_ref: Named,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Tip {
    commit: Merged,
}

impl Gh {
    /// The API's `path` of `repo`, every page.
    fn of<T: for<'de> Deserialize<'de>>(&self, repo: &str, path: &str) -> Result<Vec<T>, Unread> {
        let (host, name) = repo.split_once('/').ok_or(Unread::NotFound)?;
        self.pages_of(host, name, path)
    }

    /// The default branch of `repo`; not found for one with no commit.
    pub fn default_branch(&self, repo: &str) -> Result<String, Unread> {
        let r: Repository = self.json(&["repo", "view", repo, "--json", "defaultBranchRef"])?;
        Some(r.default_branch_ref.name).filter(|n| !n.is_empty()).ok_or(Unread::NotFound)
    }

    /// The commit `branch` of `repo` is at.
    pub fn tip(&self, repo: &str, branch: &str) -> Result<Merged, Unread> {
        self.of::<Tip>(repo, &format!("branches/{}", encoded(branch)))?.pop().map(|t| t.commit).ok_or(Unread::NotFound)
    }

    /// What `repo` has at `head` that it had not at `from`.
    pub fn since(&self, repo: &str, from: &str, head: &str) -> Result<Since, Unread> {
        match self.of(repo, &format!("compare/{from}...{head}?per_page=100")) {
            Ok(pages) => Ok(since(pages, head)),
            Err(Unread::NotFound) => Ok(Since::Rewritten),
            Err(e) => Err(e),
        }
    }

    /// How the workflow run `number` of `repo` stands.
    pub fn run(&self, repo: &str, number: u64) -> Result<RunState, Unread> {
        let r = self.of::<WorkflowRun>(repo, &format!("actions/runs/{number}"))?.pop().ok_or(Unread::NotFound)?;
        Ok(match (r.status.as_str(), r.conclusion.as_deref()) {
            ("completed", Some("success")) => RunState::Succeeded,
            ("completed", how) => RunState::Ended(gruntas_client::lists::clean(how.unwrap_or("no result")).replace('_', " ")),
            _ => RunState::Running,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OC13: a workflow run is named by its own link alone, whole.
    #[test]
    fn oc13_a_run_is_read_from_its_link_alone() {
        assert_eq!(run_of("https://github.com/gruntas/gruntas/actions/runs/42"), Some(("github.com/gruntas/gruntas".into(), 42)));
        for l in ["see https://github.com/a/b/actions/runs/4", "https://github.com/a/b/actions/runs/4/job/1", "https://github.com/a/b/actions/runs/0", "https://x@github.com/a/b/actions/runs/4", "http://github.com/a/b/actions/runs/4", "https://github.com/a/b/pull/4", ""] {
            assert_eq!(run_of(l), None, "{l}");
        }
    }

    /// OC13: what was merged is said by merge, a PR by its number and title,
    /// and never each commit inside it. A branch whose history was rewritten,
    /// or with more than GitHub lists, never reads as nothing merged.
    #[test]
    fn oc13_what_was_merged_is_said_by_merge() {
        let page = |json: &str| serde_json::from_str::<Compared>(json).unwrap();
        let first = page(r#"{"status":"ahead","commits":[{"sha":"b1","parents":[{"sha":"a"}],"commit":{"message":"wip"}},{"sha":"m1","parents":[{"sha":"a"},{"sha":"b1"}],"commit":{"message":"Merge pull request #7 from x/y\n\nFix the login test"}}]}"#);
        let second = page(r#"{"status":"ahead","commits":[{"sha":"s2","parents":[{"sha":"m1"}],"commit":{"message":"Calmer hero (#8)\n\nmore"}}]}"#);
        let Since::Merged(m) = since(vec![first, second], "s2") else { panic!() };
        assert_eq!(m.iter().map(Merged::title).collect::<Vec<_>>(), ["Calmer hero (#8)", "#7 Fix the login test"]);
        assert_eq!(since(vec![page(r#"{"status":"identical"}"#)], "a"), Since::Merged(vec![]));
        assert_eq!(since(vec![page(r#"{"status":"ahead"}"#)], "a"), Since::Unlisted);
        for how in ["behind", "diverged"] {
            assert_eq!(since(vec![page(&format!(r#"{{"status":"{how}"}}"#))], "a"), Since::Rewritten);
        }
    }
}
