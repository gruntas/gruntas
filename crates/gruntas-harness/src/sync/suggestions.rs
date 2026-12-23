//! Sibling suggestions (projects spec D15, R-PRJ-13): two repositories
//! that look like one project's, offered as one line with the command
//! that groups them and the one that says no for good.
//!
//! Signs, each a pair (the project a session works in, the repository it
//! touched):
//! - **worked**: one session worked in a second repository (a tool call's
//!   directory, an extra working directory) — the daemon sees it;
//! - **pr**: a session opened a pull request in a second repository — the
//!   daemon sees its report;
//! - **same list**: the same list key live in two repositories within 7
//!   days — told from every machine's lists when a view reads them.
//!
//! The daemon keeps the signs it sees in `suggestions.json`, beside the
//! lists; what is suggested is told when read (`suggestions`), so a pair
//! grouped since, or ignored (`gruntas project ignore`, kept in the
//! project's record and so on every machine), is never suggested again.

use super::projects::{self, Kept};
use gruntas_client::project::catalog::{Catalog, Known};
use gruntas_client::project::{self, Resolver};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The file the daemon keeps the signs it saw in.
pub const FILE: &str = "suggestions.json";
const LOCK: &str = "suggestions.lock";
/// The most pairs kept: past it the oldest goes.
pub const MOST_PAIRS: usize = 256;
/// How long two repositories' lists of one key count as live together.
pub const SAME_LIST_DAYS: i64 = 7;

/// Why two repositories look like one project's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Why {
    /// One session worked in both.
    Worked,
    /// A session in one opened a pull request in the other.
    Pr,
    /// The same list key was live in both within `SAME_LIST_DAYS`.
    SameList,
}

/// One sign: the project a session works in (`from`, its origin) and the
/// repository it touched (`to`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pair {
    pub from: String,
    pub to: String,
    pub why: Why,
    /// When it was last seen, RFC 3339.
    pub at: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Seen {
    #[serde(default)]
    pairs: Vec<Pair>,
}

/// Whether `key` is an origin two repositories can be grouped by: one that
/// syncs, never a local project, an unresolved repository or none.
/// Only plain characters, so a command a suggestion prints is always safe
/// to paste into a shell.
fn groupable(key: &str) -> bool {
    project::syncs(key)
        && key.contains('/')
        && key.len() <= 512
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._~/:-".contains(c))
}

/// The sign `from` → `to` kept, seen at `now` (the daemon's): one per
/// pair, its newest; none for a pair that isn't two repositories.
pub fn observe(dir: &Path, from: &str, to: &str, why: Why, now: jiff::Timestamp) {
    if from == to || !groupable(from) || !groupable(to) {
        return;
    }
    let r = locked(dir, |s| {
        s.pairs.retain(|p| !(p.from == from && p.to == to));
        s.pairs.push(Pair {
            from: from.into(),
            to: to.into(),
            why,
            at: now.to_string(),
        });
        let over = s.pairs.len().saturating_sub(MOST_PAIRS);
        s.pairs.drain(..over);
    });
    if let Err(e) = r {
        eprintln!(
            "gruntas: {from} and {to} look like one project's, but that could not be kept: {e}"
        );
    }
}

/// The signs the daemon kept.
pub fn observed(dir: &Path) -> Vec<Pair> {
    load(dir).pairs
}

fn load(dir: &Path) -> Seen {
    std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn locked(dir: &Path, f: impl FnOnce(&mut Seen)) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(dir.join(LOCK))?;
    lock.lock()?;
    let mut s = load(dir);
    f(&mut s);
    let tmp = dir.join(format!(
        ".{FILE}.{}",
        gruntas_client::e2e::hex(&gruntas_client::e2e::random::<6>())
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(&serde_json::to_vec_pretty(&s).expect("the signs encode"))?;
    std::fs::rename(&tmp, dir.join(FILE))
}

/// The repository a pull request's URL is in, canonical: `https://github
/// .com/acme/api/pull/7` → `github.com/acme/api` (GitHub, GitLab's
/// `/-/merge_requests/`, Bitbucket's `/pull-requests/`).
pub fn pr_origin(url: &str) -> Option<String> {
    let url = url.trim();
    let cut = ["/-/merge_requests/", "/pull-requests/", "/pull/"]
        .iter()
        .find_map(|m| url.find(m))?;
    project::canonicalise(&url[..cut]).filter(|o| groupable(o))
}

/// The same-list signs among `lists` (each a list's origin, key and when
/// it last changed, RFC 3339): every two origins with a list of one key
/// changed within `SAME_LIST_DAYS` of `now`, each way.
pub fn same_lists<'a>(
    lists: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
    now: jiff::Timestamp,
) -> Vec<Pair> {
    let since = now - jiff::SignedDuration::from_hours(24 * SAME_LIST_DAYS);
    let live: Vec<(&str, &str, &str)> = lists
        .into_iter()
        .filter(|(o, _, at)| {
            groupable(o) && at.parse::<jiff::Timestamp>().is_ok_and(|t| t >= since)
        })
        .collect();
    let mut v = Vec::new();
    for (i, (a, key, at)) in live.iter().enumerate() {
        for (b, other, bt) in &live[i + 1..] {
            if key == other && a != b && !v.iter().any(|p: &Pair| p.from == *a && p.to == *b) {
                let at = if at > bt { at } else { bt };
                v.push(Pair {
                    from: (*a).into(),
                    to: (*b).into(),
                    why: Why::SameList,
                    at: (*at).into(),
                });
                v.push(Pair {
                    from: (*b).into(),
                    to: (*a).into(),
                    why: Why::SameList,
                    at: (*at).into(),
                });
            }
        }
    }
    v
}

/// One suggestion: `repo` looks like part of `project`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    /// The project's alias and origin.
    pub alias: String,
    pub origin: String,
    /// The repository suggested to join it: its origin and alias.
    pub repo: String,
    pub repo_alias: String,
    pub why: Why,
}

impl Suggestion {
    /// The line a view shows: on the project's own page `of_this` (the
    /// spec's Screens), else naming the project.
    pub fn line(&self, of_this: bool) -> String {
        match of_this {
            true => format!(
                "{} looks like part of this project. In that repo: gruntas project add-repo {} · not this one: gruntas project ignore {}",
                self.repo_alias, self.alias, self.repo
            ),
            // On the overview, where to say no is named too.
            false => format!(
                "{} looks like part of {}. In that repo: gruntas project add-repo {} · not this one, in {}: gruntas project ignore {}",
                self.repo_alias, self.alias, self.alias, self.alias, self.repo
            ),
        }
    }
}

/// The suggestions `pairs` make among the person's projects (`catalog`,
/// told from `records`): for each, the project of its `from` and the
/// repository `to`, unless they are one project already; `to` is part of
/// another project, or the first of one that holds others (add-repo would
/// refuse it); either ignores the other (D15: never for this pair); or
/// either is a local project. One per pair of projects, whichever way it
/// was seen, the newest sign's first.
pub fn suggestions(catalog: &Catalog, records: &[Kept], mut pairs: Vec<Pair>) -> Vec<Suggestion> {
    pairs.sort_by(|a, b| b.at.cmp(&a.at));
    let record_of = |k: &Known| records.iter().find(|r| r.id_origin == k.id_origin);
    let mut out: Vec<(String, String, Suggestion)> = Vec::new();
    for p in pairs {
        if !groupable(&p.from) || !groupable(&p.to) {
            continue;
        }
        let project = catalog
            .of(&p.from)
            .cloned()
            .unwrap_or_else(|| Known::implicit(&p.from, project::default_alias(&p.from)));
        if project.is_local() || project.holds(&p.to) {
            continue;
        }
        let theirs = catalog
            .of(&p.to)
            .cloned()
            .unwrap_or_else(|| Known::implicit(&p.to, project::default_alias(&p.to)));
        // Joined to another project, or the first of one with others.
        if theirs.id_origin != p.to
            && !record_of(&theirs).is_some_and(|r| {
                r.record
                    .repo_of(&p.to)
                    .is_some_and(|x| x.origins.contains(&r.id_origin))
            })
        {
            continue;
        }
        if record_of(&theirs).is_some_and(|r| r.record.repos.len() > 1) {
            continue;
        }
        let ignores = |k: &Known, other: &Known| {
            record_of(k)
                .is_some_and(|r| projects::ignored(&r.record).iter().any(|o| other.holds(o)))
        };
        if ignores(&project, &theirs) || ignores(&theirs, &project) {
            continue;
        }
        let (a, b) = (project.id_origin.clone(), theirs.id_origin.clone());
        if out
            .iter()
            .any(|(x, y, _)| (*x == a && *y == b) || (*x == b && *y == a))
        {
            continue;
        }
        let s = Suggestion {
            alias: project.alias.clone(),
            origin: project.origin.clone(),
            repo: theirs.origin.clone(),
            repo_alias: theirs.alias.clone(),
            why: p.why,
        };
        out.push((a, b, s));
    }
    out.into_iter().map(|(_, _, s)| s).collect()
}

/// Every suggestion this machine knows of: the daemon's signs and the
/// same-list signs of `lists` (origin, key, last changed), among the
/// projects in `dir`'s records and `catalog`.
pub fn read<'a>(
    dir: &Path,
    catalog: &Catalog,
    lists: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
    now: jiff::Timestamp,
) -> Vec<Suggestion> {
    let mut pairs = observed(dir);
    pairs.extend(same_lists(lists, now));
    suggestions(catalog, &projects::standing(projects::kept(dir)), pairs)
}

/// The suggestions of `known`'s project alone, each as its page shows it:
/// the other repository suggested to join it, whichever way it was seen.
pub fn of(all: &[Suggestion], known: &Known) -> Vec<Suggestion> {
    all.iter()
        .filter_map(|s| match () {
            _ if known.holds(&s.origin) => Some(s.clone()),
            _ if known.holds(&s.repo) => Some(Suggestion {
                alias: known.alias.clone(),
                origin: known.origin.clone(),
                repo: s.origin.clone(),
                repo_alias: s.alias.clone(),
                why: s.why,
            }),
            _ => None,
        })
        .collect()
}

/// The daemon's look at one session's sign (D15): the project of its
/// directory `home` and the repository `touched` (a directory) or the pull
/// request `pr` names, kept when they are two repositories. Runs git (the
/// resolver), so off the daemon's thread.
pub fn sign(dir: &Path, home: &str, touched: Option<&str>, pr: Option<&str>, now: jiff::Timestamp) {
    let resolver = Resolver::default();
    let from = match resolver.cached(Path::new(home)) {
        project::Resolution::Project(p) => p.origin,
        _ => return,
    };
    if let Some(d) = touched
        && let project::Resolution::Project(p) = resolver.cached(Path::new(d))
    {
        observe(dir, &from, &p.origin, Why::Worked, now);
    }
    if let Some(to) = pr.and_then(pr_origin) {
        observe(dir, &from, &to, Why::Pr, now);
    }
}

/// An agent's grouping proposal (D17) as a person answered it, applied by
/// this daemon, the list's holder's: on a person's yes (its first option),
/// its repository joins the list's project, and the decision is closed as
/// applied. Nothing for a no (the agent reads it, and closes it), for an
/// answer not a person's, or when either side is a shared project: the
/// daemon never changes one. Whether it applied one.
pub fn apply_proposal(
    dir: &Path,
    d: &gruntas_client::lists::Decision,
    now: jiff::Timestamp,
) -> bool {
    use gruntas_client::lists::{Choice, DecisionState, Resolution};
    use gruntas_client::protocol::OriginKind;
    let Some(repo) = d.group.as_deref() else {
        return false;
    };
    let Some(a) = d
        .answer
        .as_ref()
        .filter(|_| d.state == DecisionState::Answered)
    else {
        return false;
    };
    let yes =
        matches!(&a.choice, Choice::Option(o) if d.options.first().is_some_and(|f| f.id == *o));
    if !yes || a.by.kind != OriginKind::Person || a.by.role.is_some() {
        return false;
    }
    if super::projects::shared_either(&d.project, repo) {
        eprintln!(
            "gruntas: {} is not grouped with {}: a shared project's repos are its admins' to change",
            gruntas_client::lists::clean(repo),
            d.project
        );
        return false;
    }
    let shared = super::shared_lists::installed();
    let catalog = projects::catalog(
        dir,
        shared.as_deref(),
        &Resolver::default(),
        vec![d.project.clone(), repo.to_string()],
    );
    let target = catalog
        .of(&d.project)
        .cloned()
        .unwrap_or_else(|| Known::implicit(&d.project, catalog.free_alias(&d.project)));
    if !target.holds(repo)
        && let Err(why) = projects::add_repo(dir, shared.as_deref(), &target, &catalog, repo)
    {
        eprintln!(
            "gruntas: {} was not grouped with {} as the person answered: {}",
            gruntas_client::lists::clean(repo),
            target.alias,
            gruntas_client::lists::clean(&why)
        );
        return false;
    }
    let closed =
        super::shared_lists::update(dir, now, shared.as_deref(), Some(&d.project), |s, _| {
            s.resolve(&d.id, Resolution::Applied, None, now).map(|_| ())
        });
    if !matches!(closed, Ok(Ok(()))) {
        eprintln!(
            "gruntas: {} joined {}, but its decision could not be closed as applied",
            gruntas_client::lists::clean(repo),
            target.alias
        );
    }
    true
}

/// Every list this machine sees, as `same_lists` takes them (origin,
/// key, last changed): its own and, when `shared` reaches it, the store's.
pub fn lists_seen(
    dir: &Path,
    shared: Option<&super::shared_lists::Shared>,
) -> Vec<(String, String, String)> {
    let now = jiff::Timestamp::now();
    let mut v: Vec<(String, String, String)> = crate::daemon::lists::Store::read(dir, now)
        .map(|s| {
            s.lists()
                .iter()
                .map(|l| (l.project.clone(), l.key.clone(), l.updated_at.clone()))
                .collect()
        })
        .unwrap_or_default();
    if let Some(sh) = shared
        && let Ok(held) = sh.lists(None)
    {
        v.extend(held.into_iter().map(|h| {
            (
                h.record.list.project,
                h.record.list.key,
                h.record.list.updated_at,
            )
        }));
    }
    v
}

/// The suggestions this machine knows of, the store read when `shared`
/// reaches it (`read`, its lists and catalog its own).
pub fn known(dir: &Path, shared: Option<&super::shared_lists::Shared>) -> Vec<Suggestion> {
    let lists = lists_seen(dir, shared);
    let catalog = projects::catalog(dir, shared, &Resolver::default(), Vec::new());
    read(
        dir,
        &catalog,
        lists
            .iter()
            .map(|(o, k, at)| (o.as_str(), k.as_str(), at.as_str())),
        jiff::Timestamp::now(),
    )
}

/// What `gruntas project share` offers to share with the project at
/// `origin` (D15): its other repos, grouped already, and the siblings
/// suggested for it.
pub fn to_share(
    dir: &Path,
    shared: Option<&super::shared_lists::Shared>,
    origin: &str,
) -> (Vec<String>, Vec<String>) {
    let recs = projects::standing(projects::records(dir, shared));
    let grouped: Vec<String> = recs
        .iter()
        .find(|k| k.record.origins().any(|o| o == origin))
        .map(|k| {
            k.record
                .repos
                .iter()
                .filter(|r| !r.origins.iter().any(|o| o == origin))
                .map(|r| r.current().to_string())
                .collect()
        })
        .unwrap_or_default();
    let catalog = projects::catalog(dir, shared, &Resolver::default(), vec![origin.to_string()]);
    let suggested = catalog
        .of(origin)
        .map(|k| {
            of(&known(dir, shared), k)
                .into_iter()
                .map(|s| s.repo)
                .filter(|r| !grouped.contains(r))
                .collect()
        })
        .unwrap_or_default();
    (grouped, suggested)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::store::project::{ProjectRecord, Repo, Scope};

    const T: &str = "2026-12-10T10:00:00Z";

    fn pair(from: &str, to: &str) -> Pair {
        Pair {
            from: from.into(),
            to: to.into(),
            why: Why::Worked,
            at: T.into(),
        }
    }

    fn kept(origins: &[&[&str]], ignored: &[&str]) -> Kept {
        let mut record = ProjectRecord {
            id: "0".repeat(64),
            name: "x".into(),
            alias: project::default_alias(origins[0][0]),
            cluster: None,
            scope: Scope::personal(),
            repos: origins
                .iter()
                .map(|o| Repo {
                    origins: o.iter().map(|s| s.to_string()).collect(),
                    path: None,
                    extra: Default::default(),
                })
                .collect(),
            extra: Default::default(),
        };
        if !ignored.is_empty() {
            record
                .extra
                .insert(projects::IGNORED.into(), serde_json::json!(ignored));
        }
        Kept {
            record,
            id_origin: origins[0][0].into(),
            version: 1,
            sealed: String::new(),
            pending: false,
            refused: None,
            over: None,
        }
    }

    #[test]
    fn a_pair_is_suggested_once_and_never_once_grouped_ignored_or_joined_elsewhere() {
        let (app, api, web) = (
            "github.com/acme/app",
            "github.com/acme/api",
            "github.com/acme/web",
        );
        let catalog = Catalog::new([], [app.to_string(), api.to_string(), web.to_string()]);
        let s = suggestions(
            &catalog,
            &[],
            vec![pair(app, api), pair(api, app), pair(app, "local:abc")],
        );
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(
            s[0].line(true),
            "api looks like part of this project. In that repo: gruntas project add-repo app · not this one: gruntas project ignore github.com/acme/api"
        );
        assert_eq!(
            s[0].line(false),
            "api looks like part of app. In that repo: gruntas project add-repo app · not this one, in app: gruntas project ignore github.com/acme/api"
        );

        // Grouped: nothing to suggest.
        let grouped = [kept(&[&[app], &[api]], &[])];
        let catalog = Catalog::new(grouped.iter().map(Kept::known), [web.to_string()]);
        assert!(suggestions(&catalog, &grouped, vec![pair(app, api)]).is_empty());
        // `api` is part of `app`: never suggested for `web`.
        assert!(suggestions(&catalog, &grouped, vec![pair(web, api)]).is_empty());
        // Ignored, by either side, for good.
        let ignoring = [kept(&[&[app]], &[api])];
        let catalog = Catalog::new(ignoring.iter().map(Kept::known), [api.to_string()]);
        assert!(suggestions(&catalog, &ignoring, vec![pair(app, api), pair(api, app)]).is_empty());
    }

    #[test]
    fn the_same_key_live_in_two_repos_within_a_week_is_a_sign() {
        let now: jiff::Timestamp = "2026-12-12T10:00:00Z".parse().unwrap();
        let lists = [
            ("github.com/acme/web", "release", "2026-12-11T10:00:00Z"),
            ("github.com/acme/api", "release", "2026-12-08T10:00:00Z"),
            ("github.com/acme/old", "release", "2026-11-01T10:00:00Z"),
            ("local:x", "release", "2026-12-11T10:00:00Z"),
        ];
        let s = same_lists(lists, now);
        let pairs: Vec<(&str, &str)> = s.iter().map(|p| (p.from.as_str(), p.to.as_str())).collect();
        assert_eq!(
            pairs,
            [
                ("github.com/acme/web", "github.com/acme/api"),
                ("github.com/acme/api", "github.com/acme/web")
            ]
        );
    }

    #[test]
    fn a_pull_requests_repo_is_read_from_its_url() {
        assert_eq!(
            pr_origin("https://github.com/Acme/API/pull/7").as_deref(),
            Some("github.com/acme/api")
        );
        assert_eq!(
            pr_origin("https://gitlab.com/acme/payments/api/-/merge_requests/3").as_deref(),
            Some("gitlab.com/acme/payments/api")
        );
        assert_eq!(pr_origin("https://example.com/no"), None);
    }
}
