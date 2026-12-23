//! The record that describes the binaries (R-AUP-20): one dot-prefixed file
//! beside them, `.gruntas-upgrade.json`, read and written only under the
//! lock `.gruntas-upgrade.lock` beside it, which the daemon, the CLI and the
//! trial's watcher all take. Two homes that share one binary directory
//! therefore see one truth about the binaries. What describes one daemon
//! (since when its restart is pending, its last check) is its home's
//! (`super::home`).
//!
//! ```json
//! {
//!   "receipt":   { "by": "installer", "version": "2026.12.11", "at": "2026-12-11T09:00:00Z" },
//!   "staged":    { "version": "2026.12.12", "files": [{ "name": "gruntas", "path": ".gruntas.staged-81723", "sha256": "…" }, …], "plugins": { … } },
//!   "confirmed": { "version": "2026.12.11", "files": [{ "name": "gruntas", "path": ".gruntas.confirmed", "sha256": "…" }, …] },
//!   "trial":     { "version": "2026.12.12", "home": "/home/me/.gruntas", "startedAt": "…", "watcher": 4242, "deliberateExit": "…" },
//!   "skipped":   ["2026.12.10"],
//!   "failures":  1,
//!   "halt":      { "kind": "paused", "reason": "…", "at": "…" }
//! }
//! ```
//!
//! Every field may be absent, at every level, save a receipt's `by` and
//! `version`; and a field or a name this build does not know, at every
//! level, is kept as it was on every write: the binaries beside the record
//! may be newer or older than whichever gruntas writes it next. A `path` is
//! a file name in the record's own directory, never a path, and is refused
//! otherwise, as is a kept file with no SHA-256.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The record's file name, beside the binaries.
pub const FILE: &str = ".gruntas-upgrade.json";
/// The lock's file name, beside the record: the record itself is replaced
/// by rename, so it cannot carry the lock.
pub const LOCK: &str = ".gruntas-upgrade.lock";
/// How long a taker waits for the lock before it gives up.
pub const LOCK_WAIT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BinaryState {
    /// That gruntas installed these binaries and may upgrade them (D12,
    /// R-AUP-2). Auto-upgrade acts only where there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Receipt>,
    /// A verified release waiting beside the live binaries for the next
    /// restart (D10, R-AUP-6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<Binaries>,
    /// The newest version a daemon here ran through its trial, kept under
    /// dot-prefixed names: what a rollback restores (D5, R-AUP-13).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed: Option<Binaries>,
    /// The first start of a version, while it is watched (R-AUP-12).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial: Option<Trial>,
    /// Releases a rollback skipped (D6), cleared by `gruntas upgrade`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
    /// Failed trials in a row; a confirmed one sets it back to 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub failures: u32,
    /// Why the release last rolled back failed its first start: what the
    /// machine's rollback event tells (R-AUP-18).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    /// Paused by a second failure in a row (R-AUP-14), or blocked by a
    /// release this binary cannot verify (R-AUP-7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub halt: Option<Halt>,
    /// Whatever a newer gruntas wrote that this one does not know.
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Who installed the binaries (D12). Unlike the record's other parts, a
/// receipt that does not say who and what is no receipt: the record that
/// holds one is refused, and auto-upgrade then acts on nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Receipt {
    pub by: Installer,
    /// The version they installed.
    pub version: String,
    /// When, RFC 3339.
    #[serde(default)]
    pub at: String,
    /// What a newer gruntas wrote here that this one does not know.
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Installer {
    /// scripts/install.sh.
    Installer,
    /// `gruntas machines add`, on the machine it set up.
    MachinesAdd,
    /// `gruntas upgrade`.
    Upgrade,
    /// A release binary found with no receipt in `~/.local/bin` or `~/bin`,
    /// adopted once (R-AUP-2).
    Adopted,
    /// One a newer gruntas names, kept as it was written.
    Other(String),
}

impl Default for Installer {
    fn default() -> Installer {
        Installer::Other(String::new())
    }
}

impl From<String> for Installer {
    fn from(s: String) -> Installer {
        match s.as_str() {
            "installer" => Installer::Installer,
            "machinesAdd" => Installer::MachinesAdd,
            "upgrade" => Installer::Upgrade,
            "adopted" => Installer::Adopted,
            _ => Installer::Other(s),
        }
    }
}

impl From<Installer> for String {
    fn from(i: Installer) -> String {
        match i {
            Installer::Installer => "installer".into(),
            Installer::MachinesAdd => "machinesAdd".into(),
            Installer::Upgrade => "upgrade".into(),
            Installer::Adopted => "adopted".into(),
            Installer::Other(s) => s,
        }
    }
}

/// One version's binaries (and plugin bundles) kept beside the live ones.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Binaries {
    pub version: String,
    /// `gruntas` and `gruntas-mcp`.
    pub files: Vec<Kept>,
    /// The plugin bundles' archive, when the release carries one (R-AUP-16).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<Kept>,
    /// The release's signed marker says it fixes a security issue (D3): a
    /// staged one restarts the daemon at its first idle moment.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub security: bool,
    /// What a newer gruntas wrote here that this one does not know.
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

/// A file kept beside the live binaries.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// The live name it stands for: `gruntas`, `gruntas-mcp`.
    pub name: String,
    /// Its own name in the same directory, dot-prefixed.
    pub path: String,
    /// Its SHA-256, lower-case hex: what it is checked against before it
    /// is run or swapped in.
    pub sha256: String,
    /// What a newer gruntas wrote here that this one does not know.
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

/// A version's first start, while it is watched (R-AUP-12).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Trial {
    pub version: String,
    /// The gruntas home of the daemon on trial.
    pub home: String,
    /// RFC 3339.
    pub started_at: String,
    /// The watcher's process id, once it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watcher: Option<u32>,
    /// When the daemon on trial exited on purpose (an idle exit, `server
    /// stop`, a handover, a signal), RFC 3339: such an exit is no failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliberate_exit: Option<String>,
    /// How the daemon on trial runs (`service`, `detached`, `started`,
    /// `on_demand`): how a rollback starts it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The process id of the daemon on trial, once it has said so itself:
    /// the only one the watcher then watches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon: Option<u32>,
    /// What a newer gruntas wrote here that this one does not know.
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

/// A release's failed first start, as its rollback found it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Failure {
    pub version: String,
    /// In words: `it exited at once`.
    pub reason: String,
    /// What a newer gruntas wrote here that this one does not know.
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

/// Why auto-upgrade stopped on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Halt {
    pub kind: HaltKind,
    /// In words, for `gruntas machines` and the notice.
    pub reason: String,
    /// RFC 3339.
    pub at: String,
    /// The release that set it, for blocked: only a newer one is tried
    /// again (R-AUP-7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// What a newer gruntas wrote here that this one does not know.
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum HaltKind {
    /// Two failed trials in a row (R-AUP-14): `gruntas upgrade` resumes it.
    Paused,
    /// A release this binary cannot verify (R-AUP-7).
    Blocked,
    /// One a newer gruntas names, or none named, kept as it was written:
    /// held as a halt all the same.
    Other(String),
}

impl Default for HaltKind {
    fn default() -> HaltKind {
        HaltKind::Other(String::new())
    }
}

impl From<String> for HaltKind {
    fn from(s: String) -> HaltKind {
        match s.as_str() {
            "paused" => HaltKind::Paused,
            "blocked" => HaltKind::Blocked,
            _ => HaltKind::Other(s),
        }
    }
}

impl From<HaltKind> for String {
    fn from(k: HaltKind) -> String {
        match k {
            HaltKind::Paused => "paused".into(),
            HaltKind::Blocked => "blocked".into(),
            HaltKind::Other(s) => s,
        }
    }
}

impl BinaryState {
    /// The record's path in the binaries' directory.
    pub fn path(dir: &Path) -> PathBuf {
        dir.join(FILE)
    }

    /// Every kept file's name is a plain, dot-prefixed file name, and its
    /// SHA-256 is one: what it is checked against before it runs.
    fn check(&self) -> Result<(), String> {
        let kept = [&self.staged, &self.confirmed]
            .into_iter()
            .flatten()
            .flat_map(|b| b.files.iter().chain(&b.plugins));
        for k in kept {
            if !plain(&k.path) || !k.path.starts_with('.') || !plain(&k.name) {
                return Err(format!(
                    "{FILE} names {:?} for {:?}, which is not a dot-prefixed file name beside the binaries",
                    k.path, k.name
                ));
            }
            if k.sha256.len() != 64
                || !k
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(format!(
                    "{FILE} gives {:?} no SHA-256 to check it against",
                    k.path
                ));
            }
        }
        Ok(())
    }
}

/// A file name with no directory in it.
fn plain(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

/// The lock on a binary directory's record, held until dropped (or until
/// the process ends, so a crashed holder never wedges the next).
pub struct Locked {
    dir: PathBuf,
    _file: std::fs::File,
}

/// Opens a file of the record's beside the binaries: the owner's alone,
/// and never through a symlink, since the directory may be one more than
/// gruntas writes to.
fn open_options() -> std::fs::OpenOptions {
    let mut o = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    o
}

/// The lock on `dir`'s record, waited for from blocking code for at most
/// `LOCK_WAIT`.
pub fn lock(dir: &Path) -> Result<Locked, String> {
    let path = dir.join(LOCK);
    let f = open_options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("{} could not be opened: {e}", path.display()))?;
    let until = Instant::now() + LOCK_WAIT;
    loop {
        match f.try_lock() {
            Ok(()) => {
                return Ok(Locked {
                    dir: dir.to_path_buf(),
                    _file: f,
                });
            }
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(format!(
                    "another gruntas held {} for {} seconds",
                    path.display(),
                    LOCK_WAIT.as_secs()
                ));
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(format!("{} could not be locked: {e}", path.display()));
            }
        }
    }
}

impl Locked {
    /// The record as it stands; the default when there is none. One that
    /// does not read is an error, never a fresh record: that would forget a
    /// pause or the last confirmed binaries.
    pub fn read(&self) -> Result<BinaryState, String> {
        let path = BinaryState::path(&self.dir);
        let data = match open_options().read(true).open(&path) {
            Ok(mut f) => {
                let mut data = Vec::new();
                std::io::Read::read_to_end(&mut f, &mut data)
                    .map_err(|e| format!("{} could not be read: {e}", path.display()))?;
                data
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BinaryState::default()),
            Err(e) => return Err(format!("{} could not be read: {e}", path.display())),
        };
        let state: BinaryState = serde_json::from_slice(&data)
            .map_err(|e| format!("{} does not read: {e}", path.display()))?;
        state.check()?;
        Ok(state)
    }

    /// `state` written in place of the record: a fresh, exclusively created
    /// file, synced, then renamed over it, so a reader sees the old record
    /// or the new one and never half of either.
    pub fn write(&self, state: &BinaryState) -> Result<(), String> {
        state.check()?;
        let path = BinaryState::path(&self.dir);
        let io = |e: std::io::Error| format!("{} could not be written: {e}", path.display());
        let data = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
        let (mut f, tmp) =
            crate::tempfile::create_file(&self.dir, ".gruntas-upgrade-", ".json", 0o600)
                .map_err(io)?;
        let written = std::io::Write::write_all(&mut f, &data)
            .and_then(|()| f.sync_all())
            .and_then(|()| std::fs::rename(&tmp, &path));
        if written.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        written.map_err(io)?;
        // The rename itself, durable before the lock is let go.
        if let Ok(d) = std::fs::File::open(&self.dir) {
            let _ = d.sync_all();
        }
        Ok(())
    }
}

/// `dir`'s record, read under the lock.
pub fn read(dir: &Path) -> Result<BinaryState, String> {
    lock(dir)?.read()
}

/// `dir`'s record as it stands, read without the lock, for showing it
/// (R-AUP-17, R-AUP-18): each write is a rename, so this reads one whole
/// record or the one before. None where there is no record, and nothing
/// is made beside the binaries, not even the lock.
pub fn peek(dir: &Path) -> Result<Option<BinaryState>, String> {
    let path = BinaryState::path(dir);
    let data = match open_options().read(true).open(&path) {
        Ok(mut f) => {
            let mut data = Vec::new();
            std::io::Read::read_to_end(&mut f, &mut data)
                .map_err(|e| format!("{} could not be read: {e}", path.display()))?;
            data
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{} could not be read: {e}", path.display())),
    };
    let state: BinaryState = serde_json::from_slice(&data)
        .map_err(|e| format!("{} does not read: {e}", path.display()))?;
    state.check()?;
    Ok(Some(state))
}

/// `dir`'s record changed by `edit` under the lock, and written back when
/// it says it changed something.
pub fn modify<R>(
    dir: &Path,
    edit: impl FnOnce(&mut BinaryState) -> (R, bool),
) -> Result<R, String> {
    let held = lock(dir)?;
    let mut state = held.read()?;
    let (r, changed) = edit(&mut state);
    if changed {
        held.write(&state)?;
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gruntas-upgrade-state-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample() -> BinaryState {
        let kept = |name: &str, path: &str| Kept {
            name: name.into(),
            path: path.into(),
            sha256: "ab".repeat(32),
            ..Kept::default()
        };
        BinaryState {
            receipt: Some(Receipt {
                by: Installer::Installer,
                version: "2026.12.11".into(),
                at: "2026-12-11T09:00:00Z".into(),
                ..Receipt::default()
            }),
            staged: Some(Binaries {
                version: "2026.12.12".into(),
                files: vec![
                    kept("gruntas", ".gruntas.staged-1"),
                    kept("gruntas-mcp", ".gruntas-mcp.staged-1"),
                ],
                plugins: Some(kept("plugins", ".gruntas-plugins.staged-1")),
                ..Binaries::default()
            }),
            confirmed: Some(Binaries {
                version: "2026.12.11".into(),
                files: vec![kept("gruntas", ".gruntas.confirmed")],
                plugins: None,
                ..Binaries::default()
            }),
            trial: Some(Trial {
                version: "2026.12.12".into(),
                home: "/home/me/.gruntas".into(),
                started_at: "2026-12-12T03:10:00Z".into(),
                watcher: Some(42),
                deliberate_exit: None,
                ..Trial::default()
            }),
            skipped: vec!["2026.12.10".into()],
            failures: 1,
            failure: Some(Failure {
                version: "2026.12.10".into(),
                reason: "it exited at once".into(),
                ..Failure::default()
            }),
            halt: Some(Halt {
                kind: HaltKind::Blocked,
                reason: "the signature does not verify".into(),
                at: "2026-12-12T03:00:00Z".into(),
                ..Halt::default()
            }),
            rest: Map::new(),
        }
    }

    #[test]
    fn r_aup_20_the_record_round_trips_under_the_lock() {
        let dir = scratch("round-trip");
        assert_eq!(
            read(&dir).unwrap(),
            BinaryState::default(),
            "none yet reads as empty"
        );
        modify(&dir, |s| {
            *s = sample();
            ((), true)
        })
        .unwrap();
        assert_eq!(read(&dir).unwrap(), sample());
        let on_disk: Value =
            serde_json::from_slice(&std::fs::read(dir.join(FILE)).unwrap()).unwrap();
        assert_eq!(
            on_disk["halt"],
            json!({"kind": "blocked", "reason": "the signature does not verify", "at": "2026-12-12T03:00:00Z"})
        );
        assert_eq!(on_disk["trial"]["startedAt"], json!("2026-12-12T03:10:00Z"));
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(
                &std::fs::metadata(dir.join(FILE)).unwrap().permissions()
            ) & 0o777,
            0o600
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r_aup_20_a_newer_gruntas_fields_are_kept_and_its_names_read() {
        let dir = scratch("newer");
        std::fs::write(dir.join(FILE), json!({"failures": 2, "canary": {"x": 1}, "receipt": {"by": "brew", "version": "1.2.3", "at": "t"}, "halt": {"kind": "frozen", "reason": "r", "at": "t"}, "staged": {"version": "1.2.4", "signer": "s", "files": [{"name": "gruntas", "path": ".g", "sha256": "abababababababababababababababababababababababababababababababab", "mode": 493}]}, "trial": {"version": "1.2.4"}}).to_string()).unwrap();
        let s = read(&dir).unwrap();
        assert_eq!(
            (
                s.failures,
                &s.receipt.as_ref().unwrap().by,
                &s.halt.as_ref().unwrap().kind
            ),
            (
                2,
                &Installer::Other("brew".into()),
                &HaltKind::Other("frozen".into())
            )
        );
        modify(&dir, |s| {
            s.failures = 0;
            ((), true)
        })
        .unwrap();
        let on_disk: Value =
            serde_json::from_slice(&std::fs::read(dir.join(FILE)).unwrap()).unwrap();
        assert_eq!(
            on_disk["canary"],
            json!({"x": 1}),
            "a field this build does not know survives its write"
        );
        assert!(on_disk.get("failures").is_none());
        assert_eq!(
            (
                &on_disk["staged"]["signer"],
                &on_disk["staged"]["files"][0]["mode"]
            ),
            (&json!("s"), &json!(493)),
            "nor does one inside a part it knows"
        );
        assert_eq!(
            on_disk["trial"]["version"], "1.2.4",
            "a part missing what it would hold still reads"
        );
        assert_eq!(
            (&on_disk["receipt"]["by"], &on_disk["halt"]["kind"]),
            (&json!("brew"), &json!("frozen")),
            "a name it does not know is written back as it was"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r_aup_20_a_record_that_does_not_read_or_names_a_path_is_refused() {
        let dir = scratch("refused");
        std::fs::write(dir.join(FILE), "{not json").unwrap();
        assert!(read(&dir).unwrap_err().contains("does not read"));
        std::fs::write(dir.join(FILE), json!({"confirmed": {"version": "1.2.3", "files": [{"name": "gruntas", "path": "../../bin/sh", "sha256": ""}]}}).to_string()).unwrap();
        assert!(
            read(&dir)
                .unwrap_err()
                .contains("not a dot-prefixed file name")
        );
        std::fs::write(dir.join(FILE), json!({"staged": {"version": "1.2.3", "files": [{"name": "gruntas", "path": "gruntas", "sha256": ""}]}}).to_string()).unwrap();
        assert!(
            read(&dir).is_err(),
            "a staged file must not be the live one"
        );
        std::fs::write(dir.join(FILE), json!({"staged": {"version": "1.2.3", "files": [{"name": "gruntas", "path": ".gruntas.staged-1"}]}}).to_string()).unwrap();
        assert!(
            read(&dir).unwrap_err().contains("no SHA-256"),
            "a kept file is checked against its hash"
        );
        for receipt in [
            json!({}),
            json!({"by": "installer"}),
            json!({"version": "1.2.3"}),
        ] {
            std::fs::write(dir.join(FILE), json!({ "receipt": receipt }).to_string()).unwrap();
            assert!(read(&dir).is_err(), "{receipt} is no receipt");
        }
        let mut bad = sample();
        bad.staged.as_mut().unwrap().files[0].path = "/tmp/x".into();
        assert!(lock(&dir).unwrap().write(&bad).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn r_aup_20_the_record_is_never_read_through_a_symlink() {
        let dir = scratch("symlink");
        std::fs::write(
            dir.join("elsewhere.json"),
            json!({"failures": 1}).to_string(),
        )
        .unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere.json"), dir.join(FILE)).unwrap();
        assert!(read(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// How many changes each of the two processes makes.
    const EACH: u32 = 40;
    const CHILD: &str = "GRUNTAS_STATE_TEST_CHILD";

    /// Two processes at once, each adding to the failures and the skipped
    /// releases `EACH` times under the lock: none of either's changes is
    /// lost to the other's. The test runs itself as the two children.
    #[test]
    fn r_aup_20_two_processes_change_the_record_at_once_and_lose_nothing() {
        if let Ok(dir) = std::env::var(CHILD) {
            let me = std::process::id();
            for i in 0..EACH {
                modify(Path::new(&dir), |s| {
                    s.failures += 1;
                    s.skipped.push(format!("{me}-{i}"));
                    ((), true)
                })
                .unwrap();
            }
            return;
        }
        let dir = scratch("two-processes");
        let exe = std::env::current_exe().unwrap();
        let children: Vec<_> = (0..2)
            .map(|_| {
                std::process::Command::new(&exe)
                    .args(["--exact", "autoupgrade::state::tests::r_aup_20_two_processes_change_the_record_at_once_and_lose_nothing", "--nocapture"])
                    .env(CHILD, &dir)
                    .stdout(std::process::Stdio::null())
                    .spawn()
                    .unwrap()
            })
            .collect();
        for mut c in children {
            assert!(c.wait().unwrap().success());
        }
        let s = read(&dir).unwrap();
        assert_eq!(s.failures, 2 * EACH);
        let mut seen = s.skipped.clone();
        seen.sort();
        seen.dedup();
        assert_eq!(
            seen.len(),
            2 * EACH as usize,
            "every change of both is there once"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
