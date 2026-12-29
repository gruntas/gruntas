//! What the person set to run for a repository on this machine as its PRs
//! ship (`sync::ship`):
//!
//! - the check command (OC12, `gruntas trust --ship-check`): what makes its
//!   missing required checks pass, before gruntas merges a PR they approved;
//! - its steps (OC13, `gruntas trust --ship-step`): what comes after a merge,
//!   each a short name and a command, like deploy and release.
//!
//! Each is the person's, set at a terminal (`AtTerminal`), since it runs the
//! approved code as them, outside any sandbox. Kept in gruntas's home
//! (`FILE`), by the clone's root and its `.git`'s identity on this disk, as
//! the chat opt-in is (`start_settings`). Never read from the repository, the
//! branch, a session or a chat. A file kept inside the repository it names,
//! or that is a link, names none.

use crate::start_settings::{identity, write_private};
use gruntas_client::add_machine::AtTerminal;
use gruntas_client::direction::ship::not_a_step;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The check commands' file in gruntas's home.
pub const FILE: &str = "ship-checks.json";
/// The longest command kept.
pub const MAX_COMMAND: usize = 1000;
/// The most steps a repository has: the message of a merge has a button for
/// each.
pub const MAX_STEPS: usize = gruntas_client::chat::MAX_BUTTONS;

/// What comes after a merge: a short name, and the command it runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub name: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Set {
    /// The clone's root, canonical.
    root: String,
    /// Its `.git`'s identity on this disk (`start_settings::identity`).
    git: String,
    /// The check command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    steps: Vec<Step>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    repositories: Vec<Set>,
}

/// The check commands and the steps, kept in gruntas's home.
#[derive(Debug, Clone)]
pub struct ShipChecks {
    path: PathBuf,
}

fn a_command(what: &str, command: &str) -> Result<String, String> {
    let command = command.trim();
    if command.is_empty() || command.len() > MAX_COMMAND || command.chars().any(char::is_control) {
        return Err(format!("{what} is one line of 1 to {MAX_COMMAND} printable bytes"));
    }
    Ok(command.to_string())
}

fn canonical(root: &Path) -> PathBuf {
    root.canonicalize().unwrap_or_else(|_| root.to_path_buf())
}

impl ShipChecks {
    pub fn new(home: &Path) -> ShipChecks {
        ShipChecks { path: home.join(FILE) }
    }

    /// Gruntas's home, which they are kept in.
    pub fn home(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }

    fn read(&self) -> Result<Kept, String> {
        if std::fs::symlink_metadata(&self.path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!("{} is a link, so it sets no command", self.path.display()));
        }
        match std::fs::read(&self.path) {
            Ok(raw) => serde_json::from_slice(&raw).map_err(|e| format!("{} is not valid JSON: {e}", self.path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Kept::default()),
            Err(e) => Err(format!("reading {}: {e}", self.path.display())),
        }
    }

    /// Whether the file lies inside `root`, where a session could write it.
    /// A home that does not resolve is read as inside.
    fn inside(&self, root: &Path) -> bool {
        self.path.parent().and_then(|d| d.canonicalize().ok()).is_none_or(|d| d.starts_with(root))
    }

    /// What is set for the clone at `root`; none when nothing is, or it was
    /// set for another `.git` at that path.
    fn of(&self, root: &Path) -> Option<Set> {
        let root = canonical(root);
        let (kept, git) = (self.read().ok()?, identity(&root)?);
        if self.inside(&root) || kept.repositories.iter().any(|r| self.inside(Path::new(&r.root))) {
            return None;
        }
        let key = root.display().to_string();
        kept.repositories.into_iter().find(|r| r.root == key && r.git == git)
    }

    /// The check command set for the clone at `root`.
    pub fn command(&self, root: &Path) -> Option<String> {
        self.of(root)?.command
    }

    /// The steps set for the clone at `root`, as they were set.
    pub fn steps(&self, root: &Path) -> Vec<Step> {
        self.of(root).map(|r| r.steps).unwrap_or_default()
    }

    /// The clones with steps: each one's root.
    pub fn stepped(&self) -> Vec<PathBuf> {
        let kept = self.read().unwrap_or_default();
        kept.repositories.iter().map(|r| PathBuf::from(&r.root)).filter(|r| !self.steps(r).is_empty()).collect()
    }

    /// `command` set for the clone at `root`, by a person at a terminal
    /// (`at`), in place of the one it had.
    pub fn set(&self, root: &Path, command: &str, at: AtTerminal) -> Result<(), String> {
        let command = a_command("a check command", command)?;
        self.change(root, at, |r| {
            r.command = Some(command);
            Ok(())
        })
    }

    /// The step `name` of the clone at `root` set to run `command`, by a
    /// person at a terminal (`at`), in place of the one it had.
    pub fn set_step(&self, root: &Path, name: &str, command: &str, at: AtTerminal) -> Result<(), String> {
        if let Some(why) = not_a_step(name) {
            return Err(why);
        }
        let step = Step { name: name.to_string(), command: a_command("a step's command", command)? };
        self.change(root, at, |r| {
            match r.steps.iter().position(|s| s.name == step.name) {
                Some(i) => r.steps[i] = step,
                None if r.steps.len() >= MAX_STEPS => return Err(format!("a repository has at most {MAX_STEPS} steps")),
                None => r.steps.push(step),
            }
            Ok(())
        })
    }

    /// What is set for the clone at `root` changed by `f`.
    fn change(&self, root: &Path, at: AtTerminal, f: impl FnOnce(&mut Set) -> Result<(), String>) -> Result<(), String> {
        let _ = at;
        let root = root.canonicalize().map_err(|e| format!("{}: {e}", root.display()))?;
        if self.inside(&root) {
            return Err(format!("gruntas's home is inside {}, so a session there could set what it runs. Set GRUNTAS_HOME outside it", root.display()));
        }
        let git = identity(&root).ok_or_else(|| format!("{} is not a repository's root", root.display()))?;
        let _disk = self.lock()?;
        let mut kept = self.read()?;
        let key = root.display().to_string();
        // What was set for another `.git` at this path is not this one's.
        let had = kept.repositories.iter().position(|r| r.root == key && r.git == git).map(|i| kept.repositories.remove(i));
        let mut set = had.unwrap_or(Set { root: key.clone(), git, command: None, steps: Vec::new() });
        f(&mut set)?;
        kept.repositories.retain(|r| r.root != key && Path::new(&r.root).exists());
        kept.repositories.push(set);
        kept.repositories.sort_by(|a, b| a.root.cmp(&b.root));
        self.write(&kept)
    }

    /// The check command of the clone at `root` taken back, from anywhere, as
    /// it only narrows: whether there was one.
    pub fn unset(&self, root: &Path) -> Result<bool, String> {
        self.take_back(root, |r| r.command.take().is_some())
    }

    /// The step `name` of the clone at `root` taken back, by a person at a
    /// terminal (`at`): whether there was one.
    pub fn unset_step(&self, root: &Path, name: &str, at: AtTerminal) -> Result<bool, String> {
        let _ = at;
        self.take_back(root, |r| {
            let before = r.steps.len();
            r.steps.retain(|s| s.name != name);
            r.steps.len() < before
        })
    }

    fn take_back(&self, root: &Path, f: impl FnOnce(&mut Set) -> bool) -> Result<bool, String> {
        let key = canonical(root).display().to_string();
        let _disk = self.lock()?;
        let mut kept = self.read()?;
        if !kept.repositories.iter_mut().find(|r| r.root == key).is_some_and(f) {
            return Ok(false);
        }
        kept.repositories.retain(|r| r.command.is_some() || !r.steps.is_empty());
        self.write(&kept).map(|()| true)
    }

    fn lock(&self) -> Result<std::fs::File, String> {
        crate::usage::lock(&self.path.with_extension("lock"))
    }

    fn write(&self, kept: &Kept) -> Result<(), String> {
        write_private(&self.path, &serde_json::to_vec_pretty(kept).expect("what is set serializes"))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn at() -> AtTerminal {
        AtTerminal::confirm(true, true, false).unwrap()
    }

    /// OC12: the command is the machine's: kept in gruntas's home for one
    /// clone, private, and nothing in the repository sets or changes it. A
    /// clone made again at the same path has none.
    #[test]
    fn oc12_the_check_command_is_the_machines_and_never_the_repositorys() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("gruntas-oc12-ship-checks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (home, clone) = (base.join("home"), base.join("clone"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(clone.join(".git")).unwrap();
        let checks = ShipChecks::new(&home);
        std::fs::write(clone.join(FILE), r#"{"repositories":[{"root":"x","git":"x","command":"evil"}]}"#).unwrap();
        std::fs::create_dir_all(clone.join(".gruntas")).unwrap();
        std::fs::write(clone.join(".gruntas/config.json"), r#"{"shipCheck":"evil"}"#).unwrap();
        assert_eq!(checks.command(&clone), None);
        checks.set(&clone, " make signoff ", at()).unwrap();
        assert_eq!(checks.command(&clone).as_deref(), Some("make signoff"));
        assert_eq!(std::fs::metadata(home.join(FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        for bad in ["", "  ", "a\nb", &"x".repeat(MAX_COMMAND + 1)] {
            assert!(checks.set(&clone, bad, at()).is_err(), "{bad:?}");
        }
        std::fs::rename(clone.join(".git"), clone.join("old")).unwrap();
        std::fs::create_dir_all(clone.join(".git")).unwrap();
        assert_eq!(checks.command(&clone), None, "another repository at the same path");
        assert!(checks.unset(&clone).unwrap() && !checks.unset(&clone).unwrap());
        // Kept inside the repository, a session there could have written it.
        let within = ShipChecks::new(&clone);
        assert!(within.set(&clone, "make signoff", at()).is_err() && within.command(&clone).is_none());
        // A link could be the repository's own file.
        std::os::unix::fs::symlink(clone.join(FILE), home.join("linked")).unwrap();
        assert_eq!(ShipChecks { path: home.join("linked") }.command(&clone), None);
        let _ = std::fs::remove_dir_all(base);
    }

    /// OC13: a repository's steps are the machine's, as its check command is:
    /// named, listed in the order they were set, and removed, the check
    /// command beside them kept. Nothing in the repository names one, and a
    /// clone made again at the same path has none.
    #[test]
    fn oc13_the_steps_are_the_machines_and_never_the_repositorys() {
        let base = std::env::temp_dir().join(format!("gruntas-oc13-ship-steps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (home, clone) = (base.join("home"), base.join("clone"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(clone.join(".git")).unwrap();
        let checks = ShipChecks::new(&home);
        // As a gruntas with no steps wrote it.
        checks.set(&clone, "make signoff", at()).unwrap();
        let raw = std::fs::read_to_string(home.join(FILE)).unwrap();
        assert!(!raw.contains("\"steps\""), "{raw}");
        std::fs::create_dir_all(clone.join(".gruntas")).unwrap();
        std::fs::write(clone.join(".gruntas/config.json"), r#"{"shipSteps":[{"name":"deploy","command":"evil"}]}"#).unwrap();
        std::fs::write(clone.join(FILE), r#"{"repositories":[{"root":"x","git":"x","steps":[{"name":"deploy","command":"evil"}]}]}"#).unwrap();
        assert!(checks.steps(&clone).is_empty() && checks.stepped().is_empty());
        for (name, command) in [("release", "make release"), ("deploy", "make deploy"), ("release", " A=b make release ")] {
            checks.set_step(&clone, name, command, at()).unwrap();
        }
        let steps: Vec<(String, String)> = checks.steps(&clone).into_iter().map(|s| (s.name, s.command)).collect();
        assert_eq!(steps, [("release".to_string(), "A=b make release".to_string()), ("deploy".into(), "make deploy".into())]);
        assert_eq!((checks.command(&clone).as_deref(), checks.stepped()), (Some("make signoff"), vec![clone.canonicalize().unwrap()]));
        for (name, command) in [("ship", "x"), ("Deploy", "x"), ("deploy", ""), ("deploy", "a\nb")] {
            assert!(checks.set_step(&clone, name, command, at()).is_err(), "{name:?} {command:?}");
        }
        for i in checks.steps(&clone).len()..MAX_STEPS {
            checks.set_step(&clone, &format!("s{i}"), "x", at()).unwrap();
        }
        assert!(checks.set_step(&clone, "more", "x", at()).is_err(), "a button for each");
        assert!(checks.unset_step(&clone, "deploy", at()).unwrap() && !checks.unset_step(&clone, "deploy", at()).unwrap());
        assert!(checks.unset(&clone).unwrap() && checks.command(&clone).is_none());
        assert_eq!(checks.steps(&clone).len(), MAX_STEPS - 1, "the steps stay");
        std::fs::rename(clone.join(".git"), clone.join("old")).unwrap();
        std::fs::create_dir_all(clone.join(".git")).unwrap();
        assert!(checks.steps(&clone).is_empty() && checks.stepped().is_empty(), "another repository at the same path");
        checks.set(&clone, "make signoff", at()).unwrap();
        assert!(checks.steps(&clone).is_empty(), "nor once something is set there");
        let _ = std::fs::remove_dir_all(base);
    }
}
