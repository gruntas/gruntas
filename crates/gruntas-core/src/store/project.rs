//! The Project record (projects spec D7, D9, D14; R-PRJ-7): one sealed
//! record per project, describing it — its id, display name, alias,
//! attached cluster, scope and repositories, each with every origin it
//! has had. A rename, a transfer or a case fold is an edit to the record,
//! never a new id, so lists, rules and the ledger stay with the project.
//!
//! **Its id** is the project's `ProjectId` (an HMAC of its first canonical
//! origin under the person's id key, as lists already key by), and the
//! record sits at `IdKey::project_record` of it. A reader holds the body
//! to that id: a record whose `id` names another project than the one it
//! is stored under is refused, so the registry cannot move one project's
//! record onto another.
//!
//! **Sealing** is the central store's (`super::seal`): signed inside the
//! seal by the writing device, sealed to the person's devices, padded to
//! a multiple of 1 KiB, with the store's rollback and fork refusal — a
//! rolled-back Project record would un-rename a project, so it is refused
//! like any other (`Refusal::Rollback`, `Refusal::Fork`). A record sealed
//! to another person does not open (`Refusal::Unreadable`).
//!
//! A personal project's record is written lazily (D9): only when there is
//! something to record — a rename, an alias or name set, a pre-canonical
//! spelling found on an existing list (D7), a second repository (D14).
//! Until then the resolver's answer stands for it.
//!
//! `repos[].path` is reserved for monorepo path scopes (D16) and is always
//! null in this build: a record carrying one is refused, so a later build
//! that sets it is never half-read by this one. Any other field a later
//! build adds is kept as it was read (`extra`) and written back on a
//! rewrite, so a device on this build that renames a project never drops
//! what a newer one recorded.
//!
//! A personal project's record lists, among its origins, the one its id
//! derives from (D7): a reader refuses one that lists none, so the id can
//! always be told from the record.

use super::id_key::ProjectId;
use super::{IdKey, Kind, Opened, Pin, Reader, RecordId, Refusal, Sealed, Stored, Write, Writer};
use crate::e2e;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Fields a later build added, kept as read and written back on rewrite.
pub type Extra = BTreeMap<String, serde_json::Value>;

/// The most repositories one project holds.
pub const MAX_REPOS: usize = 64;
/// The most origins one repository keeps (its current one and its former
/// ones and spellings).
pub const MAX_ORIGINS: usize = 32;
/// The longest origin, name or cluster, in bytes.
pub const MAX_TEXT: usize = 512;
/// The longest alias, in bytes.
pub const MAX_ALIAS: usize = 64;

/// Who a project belongs to (D9, D23): its person alone (`kind:
/// "personal"`), or a workspace it was shared with on the people list
/// (`kind: "workspace"`, with the workspace). A struct rather than an enum
/// so a kind or a field a later build adds is kept on a rewrite here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// Fields a later build added.
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: Extra,
}

impl Scope {
    pub const PERSONAL: &'static str = "personal";
    pub const WORKSPACE: &'static str = "workspace";

    /// The person's own project.
    pub fn personal() -> Scope {
        Scope {
            kind: Self::PERSONAL.into(),
            workspace: None,
            extra: Extra::new(),
        }
    }

    /// A project shared with `workspace`.
    pub fn workspace(workspace: &str) -> Scope {
        Scope {
            kind: Self::WORKSPACE.into(),
            workspace: Some(workspace.into()),
            extra: Extra::new(),
        }
    }

    pub fn is_personal(&self) -> bool {
        self.kind == Self::PERSONAL
    }
}

/// One repository of a project: every origin it has had, current first,
/// then former ones and pre-canonical spellings (D7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repo {
    pub origins: Vec<String>,
    /// Reserved for monorepo path scopes (D16); always null in this build.
    pub path: Option<String>,
    /// Fields a later build added.
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: Extra,
}

impl Repo {
    /// The origin the repository has now.
    pub fn current(&self) -> &str {
        self.origins.first().map_or("", String::as_str)
    }
}

/// The Project record's body, as signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRecord {
    /// The project's `ProjectId`, hex.
    pub id: String,
    /// The display name (default: the repository's basename).
    pub name: String,
    /// The alias it is named by (D11).
    pub alias: String,
    /// The attached cluster, `<workspace>/<name>` (D22), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster: Option<String>,
    pub scope: Scope,
    pub repos: Vec<Repo>,
    /// Fields a later build added.
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: Extra,
}

impl ProjectRecord {
    /// The project the record describes.
    pub fn project(&self) -> Option<ProjectId> {
        (self.id.len() == 64 && !self.id.bytes().any(|b| b.is_ascii_uppercase()))
            .then(|| e2e::unhex(&self.id))
            .flatten()
            .and_then(|b| b.try_into().ok())
            .map(ProjectId)
    }

    /// The repository holding `origin`, current or former, compared as
    /// the record keeps it.
    pub fn repo_of(&self, origin: &str) -> Option<&Repo> {
        self.repos
            .iter()
            .find(|r| r.origins.iter().any(|o| o == origin))
    }

    /// Every origin the record holds, current and former.
    pub fn origins(&self) -> impl Iterator<Item = &str> {
        self.repos
            .iter()
            .flat_map(|r| r.origins.iter().map(String::as_str))
    }

    /// Held to the record's bounds: an id of 32 bytes of hex; a name and
    /// an alias within their lengths, the alias in `[a-z0-9._-]` and never
    /// `local` (D11); a cluster `<workspace>/<name>`; one repository at
    /// least and at most `MAX_REPOS`, each with one origin at least and at
    /// most `MAX_ORIGINS`, no origin held twice in the record (D14), no
    /// path (D16); no control character anywhere.
    pub fn check(&self) -> Result<(), String> {
        self.project()
            .ok_or("the project record's id is not 32 bytes of hex")?;
        text("name", &self.name, MAX_TEXT)?;
        check_alias(&self.alias)?;
        if let Some(c) = &self.cluster {
            text("cluster", c, MAX_TEXT)?;
            let (ws, name) = c
                .split_once('/')
                .ok_or("the project record's cluster is not <workspace>/<name>")?;
            if ws.is_empty() || name.is_empty() || name.contains('/') {
                return Err("the project record's cluster is not <workspace>/<name>".into());
            }
        }
        text("scope", &self.scope.kind, MAX_TEXT)?;
        if let Some(w) = &self.scope.workspace {
            text("workspace", w, MAX_TEXT)?;
        }
        match (self.scope.kind.as_str(), &self.scope.workspace) {
            (Scope::PERSONAL, None) | (Scope::WORKSPACE, Some(_)) => {}
            (Scope::PERSONAL | Scope::WORKSPACE, _) => {
                return Err(
                    "a personal project names no workspace, and a workspace's project names one"
                        .into(),
                );
            }
            // One of this build's kinds, misspelt: refused, so it never
            // skips the checks its kind would get.
            (k, _)
                if k.eq_ignore_ascii_case(Scope::PERSONAL)
                    || k.eq_ignore_ascii_case(Scope::WORKSPACE) =>
            {
                return Err(format!(
                    "the project record's scope {} is not a kind",
                    k.escape_debug()
                ));
            }
            // A scope a later build added: kept as read.
            _ => {}
        }
        if self.repos.is_empty() || self.repos.len() > MAX_REPOS {
            return Err(format!(
                "a project record holds 1 to {MAX_REPOS} repositories"
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        for r in &self.repos {
            if r.path.is_some() {
                return Err("a repository's path is reserved and stays empty in this build".into());
            }
            if r.origins.is_empty() || r.origins.len() > MAX_ORIGINS {
                return Err(format!("a repository keeps 1 to {MAX_ORIGINS} origins"));
            }
            for o in &r.origins {
                text("origin", o, MAX_TEXT)?;
                if !seen.insert(o.as_str()) {
                    return Err(format!(
                        "the origin {} is held twice in one project record",
                        o.escape_debug()
                    ));
                }
            }
        }
        Ok(())
    }
}

/// An alias as D11 allows it: 1 to `MAX_ALIAS` bytes of `[a-z0-9._-]`,
/// never `local`.
pub fn check_alias(alias: &str) -> Result<(), String> {
    if alias.is_empty()
        || alias.len() > MAX_ALIAS
        || !alias
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
    {
        return Err(format!(
            "an alias is 1 to {MAX_ALIAS} of a-z, 0-9, '.', '_' and '-'"
        ));
    }
    if alias == "local" {
        return Err("the alias local is reserved".into());
    }
    Ok(())
}

fn text(what: &str, s: &str, most: usize) -> Result<(), String> {
    if s.is_empty() || s.len() > most || s.chars().any(char::is_control) {
        return Err(format!(
            "the project record's {what} is empty, over {most} bytes or holds a control character"
        ));
    }
    Ok(())
}

/// A personal project's record lists the origin its id derives from (D7).
/// A workspace's project is keyed under the project's own keys (D28),
/// which this build does not hold.
fn holds_its_id(record: &ProjectRecord, project: &ProjectId, ids: &IdKey) -> Result<(), Refusal> {
    if record.scope.is_personal()
        && !record
            .origins()
            .any(|o| ids.canonical_project(o) == *project)
    {
        return Err(Refusal::Unreadable(
            "the project record lists no origin its id derives from".into(),
        ));
    }
    Ok(())
}

/// `record` sealed at its id (`IdKey::project_record` of its project), at
/// `version`, replacing the sealed bytes `previous` (none at the first).
/// Refused when it is out of its bounds (`ProjectRecord::check`), or, for
/// a personal project, when it lists no origin its id derives from.
pub fn seal_project(
    record: &ProjectRecord,
    version: u64,
    previous: Option<&[u8]>,
    ids: &IdKey,
    by: &Writer<'_>,
) -> Result<(RecordId, Sealed), Refusal> {
    record.check().map_err(Refusal::Unreadable)?;
    let project = record.project().ok_or_else(|| {
        Refusal::Unreadable("the project record's id is not 32 bytes of hex".into())
    })?;
    holds_its_id(record, &project, ids)?;
    let body = serde_json::to_vec(record).expect("a project record encodes");
    let id = ids.project_record(&project);
    super::seal(
        &Write {
            kind: Kind::Project,
            id,
            version,
            previous,
            body: &body,
        },
        by,
    )
    .map(|s| (id, s))
}

/// The Project record `stored`, opened against the reader's pin for it
/// (a rollback, a fork and a broken chain refused as the store refuses
/// them) and held to its id: the project its body names is the one it is
/// stored under, it lists the origin that id derives from when personal,
/// and its body is within bounds.
pub fn open_project(
    stored: &Stored,
    pin: Option<&Pin>,
    ids: &IdKey,
    r: &Reader<'_>,
) -> Result<(ProjectRecord, Opened), Refusal> {
    open_project_checked(super::open(stored, pin, r)?, ids)
}

/// `open_project`'s, of a shared project's store: opened against its readers'
/// device lists, held to the project's id key (the projects spec, D28).
pub fn open_project_shared(
    stored: &Stored,
    pin: Option<&Pin>,
    ids: &IdKey,
    r: &super::SharedReader<'_>,
) -> Result<(ProjectRecord, Opened), Refusal> {
    open_project_checked(super::open_shared(stored, pin, r)?, ids)
}

fn open_project_checked(opened: Opened, ids: &IdKey) -> Result<(ProjectRecord, Opened), Refusal> {
    if opened.kind != Kind::Project {
        return Err(Refusal::Unreadable("it is not a project record".into()));
    }
    let record: ProjectRecord = opened.body()?;
    record.check().map_err(Refusal::Unreadable)?;
    if record.project().map(|p| ids.project_record(&p)) != Some(opened.id) {
        return Err(Refusal::Unreadable(
            "the project record describes another project than its id names".into(),
        ));
    }
    holds_its_id(&record, &record.project().expect("checked"), ids)?;
    Ok((record, opened))
}
