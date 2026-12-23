//! What describes one daemon rather than the binaries (R-AUP-20), kept in
//! its gruntas home: when the releases were last checked, and since when a
//! restart onto a staged release has been pending. Folded into the daily
//! notice's `cache/update-check.json`, whose `checked_at` is the last check
//! both share (R-AUP-4); every other key in it is the notice's and is kept
//! as it was.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// The file's name under the home's `cache/`.
pub const FILE: &str = "update-check.json";

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct HomeState {
    /// When the releases were last asked about, RFC 3339: by the notice or
    /// by the daemon's check, whichever was later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
    /// Since when a restart onto a staged release has been pending, RFC
    /// 3339: what missed windows are counted from (R-AUP-9). None when
    /// nothing is staged, or the daemon runs what is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_since: Option<String>,
    /// The notice's own keys (`latest`, `marked`, `shown`) and anything
    /// else, as they were.
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl HomeState {
    /// The last check, when it reads as a time.
    pub fn checked(&self) -> Option<jiff::Timestamp> {
        self.checked_at.as_deref().and_then(|t| t.parse().ok())
    }

    /// Since when a restart has been pending, when it reads as a time.
    pub fn pending(&self) -> Option<jiff::Timestamp> {
        self.pending_since.as_deref().and_then(|t| t.parse().ok())
    }
}

/// The file in the home `home`.
pub fn path(home: &Path) -> PathBuf {
    home.join(crate::home::CACHE).join(FILE)
}

/// The record at `path`: empty when there is none or it does not read, as
/// the notice has always taken it.
pub fn read(path: &Path) -> HomeState {
    std::fs::read(path)
        .ok()
        .and_then(|d| serde_json::from_slice(&d).ok())
        .unwrap_or_default()
}

/// The record at `path` changed by `edit`, read again just before, and
/// written back by rename: a notice marked by another gruntas meanwhile is
/// kept, and a torn file is never left.
pub fn update(path: &Path, edit: impl FnOnce(&mut HomeState)) -> Result<(), String> {
    let mut state = read(path);
    edit(&mut state);
    let dir = path.parent().unwrap_or(Path::new("."));
    let io = |e: std::io::Error| format!("{} could not be written: {e}", path.display());
    std::fs::create_dir_all(dir).map_err(io)?;
    let (mut f, tmp) =
        crate::tempfile::create_file(dir, ".update-check-", ".json", 0o600).map_err(io)?;
    let data = serde_json::to_vec(&state).map_err(|e| e.to_string())?;
    let written =
        std::io::Write::write_all(&mut f, &data).and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map_err(io)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn r_aup_20_the_home_record_keeps_the_notice_keys_beside_its_own() {
        let dir = std::env::temp_dir().join(format!("gruntas-upgrade-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = path(&dir);
        assert_eq!(read(&file), HomeState::default());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, json!({"latest": "2026.12.12", "checked_at": "2026-12-12T01:00:00Z", "shown": {"line": "2026.12"}}).to_string()).unwrap();
        update(&file, |s| {
            s.pending_since = Some("2026-12-12T02:00:00Z".into())
        })
        .unwrap();
        let s = read(&file);
        assert_eq!(s.checked(), Some("2026-12-12T01:00:00Z".parse().unwrap()));
        assert_eq!(s.pending(), Some("2026-12-12T02:00:00Z".parse().unwrap()));
        let raw: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(
            (raw["latest"].clone(), raw["shown"]["line"].clone()),
            (json!("2026.12.12"), json!("2026.12"))
        );
        update(&file, |s| s.pending_since = None).unwrap();
        assert!(
            serde_json::from_slice::<Value>(&std::fs::read(&file).unwrap())
                .unwrap()
                .get("pending_since")
                .is_none()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
