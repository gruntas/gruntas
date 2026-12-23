//! The person's projects by name (projects spec D7, D10–D12; R-PRJ-8,
//! R-PRJ-9): every project they can see, each with its alias, its current
//! origin and every origin its lists were filed under, and the one way a
//! project named in a CLI or MCP argument is found among them.
//!
//! A catalog is built from the Project records (each project that has
//! something recorded: an alias or name set, a rename, an old spelling)
//! and the keys work is filed under (lists, status lines): a key no record
//! holds is a project of its own, named by its default alias (D11). Pure:
//! the records and keys are the caller's, read from the store and this
//! machine's files (`gruntas_harness::sync::projects`).

use super::{LOCAL_PREFIX, NOT_A_REPO, UNRESOLVED, default_alias, is_local};
use crate::store::project::{MAX_ALIAS, MAX_TEXT, ProjectRecord, check_alias};

/// One project the person can see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    /// Its stable id (the `ProjectId`, hex), when the reader holds the id
    /// key to tell it.
    pub id: Option<String>,
    /// The origin its id derives from (D7): its first canonical origin.
    pub id_origin: String,
    /// The origin it has now, or `local:<id>` for a local project: what
    /// new work is filed under.
    pub origin: String,
    /// Every origin its work may be filed under: current first, then
    /// former ones and old spellings (D7).
    pub origins: Vec<String>,
    /// The alias it is named and shown by (D11).
    pub alias: String,
    /// Its display name.
    pub name: String,
    /// Whether a Project record holds it (else it is told from a key alone).
    pub recorded: bool,
}

impl Known {
    /// A project no record holds yet, told from the key `key`, with `alias`.
    pub fn implicit(key: &str, alias: String) -> Known {
        let name = key
            .strip_prefix(LOCAL_PREFIX)
            .unwrap_or_else(|| key.rsplit('/').next().unwrap_or(key))
            .to_string();
        Known {
            id: None,
            id_origin: key.into(),
            origin: key.into(),
            origins: vec![key.into()],
            alias,
            name,
            recorded: false,
        }
    }

    /// The project a record describes, its id origin told by the caller.
    pub fn of_record(r: &ProjectRecord, id_origin: &str) -> Known {
        let origins: Vec<String> = r
            .repos
            .iter()
            .flat_map(|repo| repo.origins.iter().cloned())
            .collect();
        let origin = r
            .repos
            .first()
            .map_or_else(|| id_origin.to_string(), |repo| repo.current().to_string());
        Known {
            id: Some(r.id.clone()),
            id_origin: id_origin.into(),
            origin,
            origins,
            alias: r.alias.clone(),
            name: r.name.clone(),
            recorded: true,
        }
    }

    pub fn is_local(&self) -> bool {
        is_local(&self.origin)
    }

    /// Whether `key` is one of its origins.
    pub fn holds(&self, key: &str) -> bool {
        self.origins.iter().any(|o| o == key)
    }

    /// Its origins other than the current one: what its older work is
    /// filed under.
    pub fn also(&self) -> Vec<String> {
        self.origins
            .iter()
            .filter(|o| **o != self.origin)
            .cloned()
            .collect()
    }

    /// How a line names it (D12): `alias (origin)`, or `alias (local ·
    /// this machine only)`.
    pub fn shown(&self) -> String {
        if self.is_local() {
            format!("{} (local · this machine only)", self.alias)
        } else {
            format!("{} ({})", self.alias, self.origin)
        }
    }
}

/// The projects a person can see.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    pub projects: Vec<Known>,
}

/// Whether `key` names work that belongs to no project of its own: an
/// unresolved repository's, or one outside git.
fn no_project(key: &str) -> bool {
    key.is_empty() || key == UNRESOLVED || key == NOT_A_REPO
}

impl Catalog {
    /// The catalog of `recorded` (each project a record holds, with its id
    /// origin) and `keys` (what work is filed under): a key no record holds
    /// is a project of its own, its alias its default one, or the first
    /// fallback no project holds yet (D11). Records hold their aliases
    /// first, so a recorded alias is never taken from its holder; the keys
    /// take theirs in order, so give them oldest first where that is known.
    pub fn new(
        recorded: impl IntoIterator<Item = Known>,
        keys: impl IntoIterator<Item = String>,
    ) -> Catalog {
        let mut c = Catalog::default();
        for k in recorded {
            if !c.projects.iter().any(|p| p.id_origin == k.id_origin) {
                c.projects.push(k);
            }
        }
        let mut keys: Vec<String> = keys.into_iter().filter(|k| !no_project(k)).collect();
        keys.dedup();
        for key in keys {
            if c.of(&key).is_none() {
                let alias = if is_local(&key) {
                    key[LOCAL_PREFIX.len()..].to_ascii_lowercase()
                } else {
                    c.free_alias(&key)
                };
                c.projects.push(Known::implicit(&key, alias));
            }
        }
        c
    }

    /// The project `key` (a canonical origin, a former one, an old
    /// spelling, or `local:<id>`) is filed under.
    pub fn of(&self, key: &str) -> Option<&Known> {
        self.projects.iter().find(|p| p.holds(key))
    }

    /// The project holding `alias` (compared case-insensitively).
    pub fn holder(&self, alias: &str) -> Option<&Known> {
        self.projects
            .iter()
            .find(|p| p.alias.eq_ignore_ascii_case(alias))
    }

    /// The alias a new project at `origin` takes (D11): its default alias,
    /// else `<parent>-<repo>`, else a host-qualified form, the first no
    /// project holds; the first holder of each is never renamed.
    pub fn free_alias(&self, origin: &str) -> String {
        let candidates = alias_candidates(origin);
        if let Some(free) = candidates.iter().find(|a| self.holder(a).is_none()) {
            return free.clone();
        }
        let last = candidates.last().cloned().unwrap_or_else(|| "repo".into());
        (2..=self.projects.len() + 2)
            .map(|n| {
                let tail = format!("-{n}");
                let mut head = last.clone();
                while head.len() + tail.len() > MAX_ALIAS {
                    head.pop();
                }
                format!("{head}{tail}")
            })
            .find(|a| self.holder(a).is_none())
            .expect("one of more numbers than projects is free")
    }

    /// The project `name` names (D10 steps 2–6), compared case-
    /// insensitively, first hit wins: (2) an alias; (3) an origin, current
    /// or former, `canonical` being `name` canonicalised (D5) by the
    /// caller; (4) `local:<alias>`; (5) whole trailing path segments of an
    /// origin, several matches an error listing each; (6) otherwise an
    /// error naming close matches. Step 1 (omitted, `.` or a path) is the
    /// resolver's: `is_path`.
    pub fn name(&self, name: &str, canonical: Option<&str>) -> Result<&Known, String> {
        let typed = name.trim();
        let lower = typed.to_lowercase();
        if let Some(k) = self.holder(&lower) {
            return Ok(k);
        }
        let origin = |o: &str| {
            self.projects
                .iter()
                .find(|p| p.origins.iter().any(|x| x.eq_ignore_ascii_case(o)))
        };
        if let Some(k) = canonical
            .and_then(origin)
            .or_else(|| origin(typed.trim_end_matches('/')))
        {
            return Ok(k);
        }
        if let Some(rest) = lower.strip_prefix(LOCAL_PREFIX)
            && let Some(k) = self
                .projects
                .iter()
                .find(|p| p.is_local() && (p.alias == rest || p.origin.eq_ignore_ascii_case(typed)))
        {
            return Ok(k);
        }
        let segments: Vec<&str> = lower.trim_matches('/').split('/').collect();
        if !segments.iter().any(|s| s.is_empty()) {
            let hits: Vec<&Known> = self
                .projects
                .iter()
                .filter(|p| !p.is_local() && p.origins.iter().any(|o| ends_with(o, &segments)))
                .collect();
            match hits.as_slice() {
                [one] => return Ok(one),
                [] => {}
                many => {
                    let listed: Vec<String> = many.iter().map(|k| k.shown()).collect();
                    return Err(format!(
                        "\"{}\" matches {} projects: {}. Name one",
                        crate::lists::clean(typed),
                        count(many.len()),
                        listed.join(", ")
                    ));
                }
            }
        }
        let close = self.close(lower.trim_matches('/').rsplit('/').next().unwrap_or(&lower));
        let typed = crate::lists::clean(typed);
        Err(match close.as_slice() {
            [] => format!("No project \"{typed}\". All: gruntas projects"),
            some => format!(
                "No project \"{typed}\". Did you mean: {}? All: gruntas projects",
                some.iter()
                    .map(|k| k.shown())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        })
    }

    /// Projects whose alias or last path segment is close to `name`: one
    /// starts with or holds the other, or they are two edits apart. For an
    /// error's suggestions only, never to pick one.
    fn close(&self, name: &str) -> Vec<&Known> {
        let near = |a: &str| {
            !a.is_empty() && (a.contains(name) || name.contains(a) || edits(a, name) <= 2)
        };
        let mut v: Vec<&Known> = self
            .projects
            .iter()
            .filter(|p| {
                near(&p.alias)
                    || p.origins
                        .iter()
                        .any(|o| near(&o.rsplit('/').next().unwrap_or(o).to_lowercase()))
            })
            .collect();
        v.sort_by(|a, b| a.alias.cmp(&b.alias));
        v.truncate(5);
        v
    }
}

/// Whether `name` is D10's step 1: omitted (empty), `.` or a path (it
/// starts with `/`, `./` or `~/`), which the resolver answers.
pub fn is_path(name: &str) -> bool {
    let n = name.trim();
    n.is_empty()
        || n == "."
        || n == "~"
        || n == ".."
        || n.starts_with('/')
        || n.starts_with("./")
        || n.starts_with("../")
        || n.starts_with("~/")
}

/// An alias a person typed, as it is kept (D11): control characters
/// cleaned as a list title's are, lower-cased, held to `[a-z0-9._-]` and
/// never `local`.
pub fn alias_typed(typed: &str) -> Result<String, String> {
    let alias = crate::lists::clean(typed).to_lowercase();
    check_alias(&alias).map_err(|why| format!("{why}: gruntas project alias <name>"))?;
    Ok(alias)
}

/// A display name a person typed, as it is kept: cleaned as a list title
/// is, within the record's bound.
pub fn name_typed(typed: &str) -> Result<String, String> {
    let name = crate::lists::clean(typed);
    if name.is_empty() || name.len() > MAX_TEXT {
        return Err(format!(
            "a project's name is 1 to {MAX_TEXT} bytes of text: gruntas project name \"<text>\""
        ));
    }
    Ok(name)
}

/// The aliases a project at `origin` may take by default, in order (D11):
/// its repository's lower-cased basename, `<parent>-<repo>`, and
/// `<host>-<parent>-<repo>`.
pub fn alias_candidates(origin: &str) -> Vec<String> {
    let repo = default_alias(origin);
    let mut parts: Vec<&str> = origin.split('/').collect();
    let mut v = vec![repo.clone()];
    if parts.len() >= 3 {
        parts.pop();
        let parent = parts.pop().unwrap_or_default();
        let with_parent = fit(&format!("{parent}-{repo}"));
        let host = fit(&format!(
            "{}-{with_parent}",
            parts.first().copied().unwrap_or_default()
        ));
        for a in [with_parent, host] {
            if !v.contains(&a) {
                v.push(a);
            }
        }
    }
    v
}

/// `s` as an alias: lower-cased, anything outside `[a-z0-9._-]` as `-`,
/// within the alias's length.
fn fit(s: &str) -> String {
    let mut a: String = s
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    while a.len() > MAX_ALIAS {
        a.pop();
    }
    if a == "local" { "local-repo".into() } else { a }
}

/// Whether the path of `origin` (after its host) ends with the whole
/// segments `tail`, compared case-insensitively.
fn ends_with(origin: &str, tail: &[&str]) -> bool {
    let path: Vec<String> = origin.split('/').skip(1).map(str::to_lowercase).collect();
    path.len() >= tail.len()
        && path[path.len() - tail.len()..]
            .iter()
            .zip(tail)
            .all(|(a, b)| a == b)
}

fn count(n: usize) -> String {
    match n {
        2 => "two".into(),
        3 => "three".into(),
        4 => "four".into(),
        n => n.to_string(),
    }
}

/// The edit distance between `a` and `b`, given up past a few.
fn edits(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 2 {
        return 3;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push(
                (prev[j] + usize::from(ca != cb))
                    .min(prev[j + 1] + 1)
                    .min(cur[j] + 1),
            );
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The command that points a clone still on the former origin `was` at
/// the project's current one `now` (D8): `git remote set-url <remote>
/// <url>`. On the same host only the path changes, the clone's scheme,
/// user, host (an ssh alias too) and port kept; to another host, its https
/// URL.
pub fn set_url_line(remote: &str, url: &str, was: &str, now: &str) -> String {
    let url = url.trim();
    let (host, path) = now.split_once('/').unwrap_or((now, ""));
    let same_host = was.split_once('/').is_some_and(|(h, _)| h == host);
    let git = if url.trim_end_matches('/').ends_with(".git") {
        ".git"
    } else {
        ""
    };
    let scp = url
        .find(':')
        .filter(|c| !url.contains("://") && url.find('/').is_none_or(|s| s > *c));
    let new = match (same_host, url.split_once("://"), scp) {
        (true, Some((scheme, rest)), _) => format!(
            "{scheme}://{}/{path}{git}",
            rest.split('/').next().unwrap_or(rest)
        ),
        (true, None, Some(c)) => format!("{}:{path}{git}", &url[..c]),
        _ => format!("https://{host}/{path}"),
    };
    format!("git remote set-url {remote} {new}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_fall_back_to_parent_then_host() {
        assert_eq!(
            alias_candidates("github.com/acme/app"),
            ["app", "acme-app", "github.com-acme-app"]
        );
        let c = Catalog::new(
            [],
            [
                "github.com/acme/app".into(),
                "github.com/trip1/app".into(),
                "gitlab.com/trip1/app".into(),
            ],
        );
        let aliases: Vec<&str> = c.projects.iter().map(|p| p.alias.as_str()).collect();
        assert_eq!(aliases, ["app", "trip1-app", "gitlab.com-trip1-app"]);
        assert_eq!(
            c.free_alias("codeberg.org/trip1/app"),
            "codeberg.org-trip1-app"
        );
        // Long names that fill the alias still find a free number.
        let long = "a".repeat(70);
        let keys: Vec<String> = (0..12)
            .map(|i| format!("h{i}.example/{long}/{long}"))
            .collect();
        let c = Catalog::new([], keys.clone());
        let mut aliases: Vec<&str> = c.projects.iter().map(|p| p.alias.as_str()).collect();
        aliases.sort();
        aliases.dedup();
        assert_eq!(aliases.len(), keys.len());
        assert!(aliases.iter().all(|a| a.len() <= MAX_ALIAS));
    }

    #[test]
    fn set_url_keeps_the_clones_form() {
        let (was, now) = ("github.com/trip1/gruntas", "github.com/gruntas/gruntas");
        for (url, want) in [
            (
                "git@github.com:trip1/gruntas.git",
                "git@github.com:gruntas/gruntas.git",
            ),
            (
                "https://github.com/trip1/gruntas",
                "https://github.com/gruntas/gruntas",
            ),
            ("github-work:trip1/gruntas", "github-work:gruntas/gruntas"),
            (
                "ssh://me@ssh.github.com:443/trip1/gruntas.git",
                "ssh://me@ssh.github.com:443/gruntas/gruntas.git",
            ),
        ] {
            assert_eq!(
                set_url_line("origin", url, was, now),
                format!("git remote set-url origin {want}"),
                "{url}"
            );
        }
        assert_eq!(
            set_url_line(
                "origin",
                "git@github.com:trip1/gruntas.git",
                was,
                "gitlab.com/x/y"
            ),
            "git remote set-url origin https://gitlab.com/x/y"
        );
    }
}
