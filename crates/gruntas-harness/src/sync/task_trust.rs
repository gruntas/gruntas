//! The trust question a clone made for a task raises (FL21). A machine that
//! cloned a repository for a delegated task runs it only when the worktree's
//! code-running files are exactly those the supervisor trusted
//! (`crate::trust::Print`). When any differs (a file added, changed or
//! removed), it runs nothing and asks the person once, as a decision of
//! kind `KIND` on this machine's own `LIST` (outside any project, so it
//! never leaves this machine, and answerable from any of the person's
//! devices as every decision is), naming the files. Asked again for the
//! same repository and the same files, it is the same decision.
//!
//! A person's yes (never an agent's or a rule's) is kept beside the
//! daemon's lists (`APPROVED`): a later task of that repository whose
//! worktree has those very files runs without asking. It never changes the
//! trust list, which stays the person's own.

use crate::daemon::lists::Claim;
use crate::trust::Print;
use gruntas_client::lists::{Choice, Decision, DecisionState, NewDecision, Resolution};
use gruntas_client::protocol::OriginKind;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The decision's kind: a person's alone to answer.
pub const KIND: &str = "task-trust";
/// The list the questions go on, one per machine.
pub const LIST: &str = "task-trust";
/// The directory beside the daemon's lists the asked prints wait in.
const PENDING: &str = "task-trust";
/// The prints a person said yes to, by origin, beside the daemon's lists.
const APPROVED: &str = "task-trust.json";
const YES: &str = "Yes, run tasks with these files here";
const NO: &str = "No";

/// What waits for the answer.
#[derive(Debug, Serialize, Deserialize)]
struct Pending {
    origin: String,
    print: Print,
}

fn digest(origin: &str, print: &Print) -> String {
    let bytes = serde_json::to_vec(&(origin, print)).expect("a print encodes");
    Sha256::digest(&bytes)
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn pending_path(dir: &Path, decision: &str) -> Option<PathBuf> {
    gruntas_client::host_command::session_id_shaped(decision)
        .then(|| dir.join(PENDING).join(format!("{decision}.json")))
}

fn read_approved(dir: &Path) -> BTreeMap<String, Vec<Print>> {
    std::fs::read(dir.join(APPROVED))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Whether the person said yes to running tasks of `origin` with `print`.
pub fn approved(dir: &Path, origin: &str, print: &Print) -> bool {
    read_approved(dir)
        .get(origin)
        .is_some_and(|ps| ps.contains(print))
}

/// The person asked whether tasks of `origin` may run on `host` with the
/// files of `print`, `files` being those that differ from what the
/// supervisor trusted: the decision's id, and whether it is still open. The
/// same question asked again is the decision already asked, answered no
/// once the person said no.
pub fn ask(
    dir: &Path,
    host: &str,
    origin: &str,
    files: &[String],
    print: &Print,
    now: Timestamp,
) -> Result<(String, bool), String> {
    let id = gruntas_store::new_id();
    let path = pending_path(dir, &id).ok_or("a decision id that is not one")?;
    let parent = path.parent().expect("in the directory");
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    crate::daemon::registry::write_private_synced(
        parent,
        &format!("{id}.json"),
        &serde_json::to_vec(&Pending {
            origin: origin.into(),
            print: print.clone(),
        })
        .expect("encodes"),
    )
    .map_err(|e| e.to_string())?;
    let shown: Vec<String> = files.iter().take(20).cloned().collect();
    let more = files.len().saturating_sub(shown.len());
    let named = if more > 0 {
        format!("{} and {more} more", shown.join(", "))
    } else {
        shown.join(", ")
    };
    let question = format!(
        "A task of {origin} was not run on {host}: {named} differ from what you trusted on the machine that sent it. Run tasks with these files on {host}?"
    );
    let context = format!(
        "{host} cloned {origin} for a delegated task. A backend runs what a repository's hooks, MCP servers and agent files configure, so {host} runs a task there only with the files you trusted. These differ: {}. The task was placed on another machine meanwhile.",
        files.join(", ")
    );
    let project = gruntas_client::project::NOT_A_REPO.to_string();
    let opened = super::shared_lists::update(dir, now, None, None, |s, _| {
        if s.list(&project, LIST).is_none_or(|l| l.state.is_finished()) {
            s.put(
                &project,
                LIST,
                Claim {
                    title: format!("Trust for delegated tasks on {host}"),
                    reference: None,
                    tasks: Vec::new(),
                    holder: KIND.into(),
                    started_by: None,
                },
                now,
            )?;
        }
        let new = NewDecision {
            key: format!("{KIND}:{}", digest(origin, print)),
            kind: Some(KIND.into()),
            question: question.clone(),
            context: Some(context.clone()),
            options: vec![YES.into(), NO.into()],
            ..NewDecision::default()
        };
        s.ask(&project, LIST, new, KIND, now, || id.clone())
            .map(|d| (d.id.clone(), d.state == DecisionState::Open))
    });
    match opened {
        Ok(Ok((d, open))) => {
            if d != id {
                let _ = std::fs::remove_file(&path);
            }
            Ok((d, open))
        }
        Ok(Err(r)) => {
            let _ = std::fs::remove_file(&path);
            Err(r.to_string())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(e.to_string())
        }
    }
}

/// An answered decision `d` applied by the daemon that ruled on it: a
/// person's yes keeps the print (`approved`), a no keeps nothing, and either
/// closes it. Whether `d` was one.
pub fn answered(dir: &Path, d: &Decision, now: Timestamp) -> bool {
    if d.kind.as_deref() != Some(KIND) {
        return false;
    }
    let Some(path) = pending_path(dir, &d.id) else {
        return false;
    };
    let Some(p) = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Pending>(&b).ok())
    else {
        return false;
    };
    let Some(a) = d
        .answer
        .as_ref()
        .filter(|_| d.state == DecisionState::Answered)
    else {
        return false;
    };
    if a.by.kind != OriginKind::Person || a.by.role.is_some() {
        return false;
    }
    let yes =
        matches!(&a.choice, Choice::Option(o) if d.options.first().is_some_and(|f| f.id == *o));
    if yes {
        let mut all = read_approved(dir);
        let kept = all.entry(p.origin).or_default();
        if !kept.contains(&p.print) {
            kept.push(p.print);
        }
        if let Err(e) = crate::daemon::registry::write_private_synced(
            dir,
            APPROVED,
            &serde_json::to_vec(&all).expect("encodes"),
        ) {
            eprintln!(
                "gruntas: the trust you gave in decision {} was not kept: {e}",
                d.id
            );
        }
    }
    let closed = super::shared_lists::update(dir, now, None, None, |s, _| {
        s.resolve(&d.id, Resolution::Applied, None, now).map(|_| ())
    });
    if !matches!(closed, Ok(Ok(()))) {
        eprintln!(
            "gruntas: decision {} on trust for delegated tasks could not be closed",
            d.id
        );
    }
    let _ = std::fs::remove_file(&path);
    true
}
