//! The check commands (OC12): what makes a repository's missing required
//! checks pass on this machine, before gruntas merges a PR the person
//! approved (`sync::ship`).
//!
//! Each is the person's, set for one repository on this machine with
//! `gruntas trust --ship-check`, at a terminal (`AtTerminal`), since it runs
//! the approved code as them, outside any sandbox. Kept in gruntas's home
//! (`FILE`), by the clone's root and its `.git`'s identity on this disk, as
//! the chat opt-in is (`start_settings`). Never read from the repository, the
//! branch, a session or a chat. A file kept inside the repository it names,
//! or that is a link, names none.

use crate::start_settings::{identity, write_private};
use gruntas_client::add_machine::AtTerminal;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The check commands' file in gruntas's home.
pub const FILE: &str = "ship-checks.json";
/// The longest command kept.
pub const MAX_COMMAND: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Set {
    /// The clone's root, canonical.
    root: String,
    /// Its `.git`'s identity on this disk (`start_settings::identity`).
    git: String,
    command: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    repositories: Vec<Set>,
}

/// The check commands, kept in gruntas's home.
#[derive(Debug, Clone)]
pub struct ShipChecks {
    path: PathBuf,
}

fn canonical(root: &Path) -> PathBuf {
    root.canonicalize().unwrap_or_else(|_| root.to_path_buf())
}

impl ShipChecks {
    pub fn new(home: &Path) -> ShipChecks {
        ShipChecks { path: home.join(FILE) }
    }

    fn read(&self) -> Result<Kept, String> {
        if std::fs::symlink_metadata(&self.path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!("{} is a link, so it sets no check command", self.path.display()));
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

    /// The check command set for the clone at `root`; none when none is, or
    /// it was set for another `.git` at that path.
    pub fn command(&self, root: &Path) -> Option<String> {
        let root = canonical(root);
        let (kept, git) = (self.read().ok()?, identity(&root)?);
        if self.inside(&root) || kept.repositories.iter().any(|r| self.inside(Path::new(&r.root))) {
            return None;
        }
        let key = root.display().to_string();
        kept.repositories.into_iter().find(|r| r.root == key && r.git == git).map(|r| r.command)
    }

    /// `command` set for the clone at `root`, by a person at a terminal
    /// (`at`), in place of the one it had.
    pub fn set(&self, root: &Path, command: &str, at: AtTerminal) -> Result<(), String> {
        let _ = at;
        let command = command.trim();
        if command.is_empty() || command.len() > MAX_COMMAND || command.chars().any(char::is_control) {
            return Err(format!("a check command is one line of 1 to {MAX_COMMAND} printable bytes"));
        }
        let root = root.canonicalize().map_err(|e| format!("{}: {e}", root.display()))?;
        if self.inside(&root) {
            return Err(format!("gruntas's home is inside {}, so a session there could set its check command. Set GRUNTAS_HOME outside it", root.display()));
        }
        let git = identity(&root).ok_or_else(|| format!("{} is not a repository's root", root.display()))?;
        let _disk = self.lock()?;
        let mut kept = self.read()?;
        let key = root.display().to_string();
        kept.repositories.retain(|r| r.root != key && Path::new(&r.root).exists());
        kept.repositories.push(Set { root: key, git, command: command.to_string() });
        kept.repositories.sort_by(|a, b| a.root.cmp(&b.root));
        self.write(&kept)
    }

    /// The command of the clone at `root` taken back, from anywhere, as it
    /// only narrows: whether there was one.
    pub fn unset(&self, root: &Path) -> Result<bool, String> {
        let key = canonical(root).display().to_string();
        let _disk = self.lock()?;
        let mut kept = self.read()?;
        let before = kept.repositories.len();
        kept.repositories.retain(|r| r.root != key);
        if kept.repositories.len() == before {
            return Ok(false);
        }
        self.write(&kept).map(|()| true)
    }

    fn lock(&self) -> Result<std::fs::File, String> {
        crate::usage::lock(&self.path.with_extension("lock"))
    }

    fn write(&self, kept: &Kept) -> Result<(), String> {
        write_private(&self.path, &serde_json::to_vec_pretty(kept).expect("the check commands serialize"))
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
}
