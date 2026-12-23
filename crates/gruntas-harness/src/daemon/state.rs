//! The server's own record of itself (Onboarding A, D2, D3, D15):
//! `server.json` in gruntas's home, what `gruntas server status`, `doctor`,
//! bare `gruntas` and `gruntas status` read to say whether this machine is
//! running, loaded, and seen by the person's other machines, and why not.
//!
//! Two writers, each of its own fields, under one lock:
//!
//! - the daemon: `answering`, `pid`, `pidNs`, `version`, `startedMs` and `loaded`
//!   once its socket is bound, `answering` false as it ends cleanly
//!   (`started`, `ended`), and `managerStopped` when that end was the
//!   service manager's stop (`stopped_by_manager`); a daemon that finds
//!   another listening writes
//!   none of them. `announced`, `lastAnnounceMs` and `lastError` at each
//!   announcement or refusal (`announce`'s ticks), and `accounts` with
//!   `accountsReadMs` each time it reads the accounts it announces.
//! - the CLI: `off`, the person's own "stopped" or "declined", which no
//!   restart-on-use overrides (D3): "declined" as `server.declined` in
//!   config.json is written (`server::decline`: a No, `server off`,
//!   `server uninstall`), "stopped" by `gruntas server stop` from A02 on;
//!   `loaded` as the service manager answers it (A02; until then only a
//!   service-started daemon's `true` and `uninstall`'s `false`); and
//!   `restarts`, when restart-on-use last started it, for D3's backoff. It
//!   clears `accounts` as a person changes one (`accounts_changed`), and
//!   the daemon reads them again at its next tick.
//!
//! A daemon that dies unasked never writes `answering` false: a reader that
//! finds `answering` with no such process alive (`crashed`) has found a
//! crash, which restart-on-use restarts, as it restarts a service the
//! service manager stopped with no word from the person (`down`); `off` it
//! never restarts.
//!
//! The file is a fact as of `updatedMs`, never proof: whether the daemon
//! answers now is its socket's to say. Every field has a default, so a file
//! an older or newer gruntas wrote still reads, and fields it does not know
//! are dropped at the next write (`SCHEMA` says which shape wrote it).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const FILE: &str = "server.json";
const LOCK: &str = "server.json.lock";
/// The shape this gruntas writes.
pub const SCHEMA: u32 = 1;

/// How long after it starts a daemon may go unseen with no error before it
/// reads as not announced: R-ONB2-3's 30 s (assumed) to its first
/// announcement.
pub const GRACE_MS: i64 = 30_000;

/// How long an announcement counts once put: the registry's TTL for it.
pub const FRESH_MS: i64 = crate::sync::announce::TTL as i64 * 1000;

/// `lastError`'s code while the person has automatic sync off here: their
/// choice, never "not visible".
pub const SYNC_OFF: &str = "sync_off";

/// `lastError`'s code while sync is not set up here (no keys yet, or signed
/// out): the announcer waits for it, and is started again once it is (D3).
pub const NOT_SET_UP: &str = "not_set_up";

/// `lastError`'s codes that no release causes: the person's choice, a
/// machine not set up, a workspace with no paid plan, a network that is
/// down, a key the registry refuses, a device taken off the list.
const NOT_THE_RELEASES: [&str; 8] = [
    SYNC_OFF,
    NOT_SET_UP,
    "sync_requires_paid_plan",
    "network_unreachable",
    "unauthorized",
    "device_revoked",
    "device_removed",
    "device_list_reset",
];

impl LastError {
    /// Whether this refusal is no release's doing: the registry busy or
    /// down (`retryable`, by its HTTP status or its own word, whatever its
    /// code), or one of `NOT_THE_RELEASES`. An upgrade's trial (D16) is not
    /// failed for a silence one of them explains, which the last confirmed
    /// version would keep too.
    pub fn not_the_releases(&self) -> bool {
        self.retryable || NOT_THE_RELEASES.contains(&self.code.as_str())
    }
}

/// `server.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ServerState {
    pub schema: u32,
    /// The daemon serves its socket: set as it starts, cleared as it ends
    /// by itself. Left set by a crash.
    pub answering: bool,
    /// The daemon that wrote `answering`.
    pub pid: Option<u32>,
    /// The pid namespace `pid` is a number in (`pid_namespace`), on Linux:
    /// in another one, as a sandbox's, it says nothing of the daemon.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid_ns: Option<String>,
    /// Its gruntas version.
    pub version: Option<String>,
    /// When it started, in milliseconds since the Unix epoch.
    pub started_ms: Option<i64>,
    /// Whether the service manager has the service loaded (launchd's
    /// `print`, systemd's `is-enabled`), as last seen; none never looked.
    /// D3: "installed" is loaded and answering.
    pub loaded: Option<bool>,
    /// Its announcement is up: put, and not taken down since.
    pub announced: bool,
    /// When it was last put, in milliseconds since the Unix epoch.
    pub last_announce_ms: Option<i64>,
    /// The accounts it announces, as the daemon's own process reads them: a
    /// shell over ssh may be refused the keychain the daemon can open.
    pub accounts: Vec<Account>,
    /// When it read them, in milliseconds since the Unix epoch.
    pub accounts_read_ms: Option<i64>,
    /// When the person last changed an account with gruntas: a read that
    /// did not know of it is not kept. Written only once there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accounts_changed_ms: Option<i64>,
    /// Why the last announcement failed; cleared by the next that works.
    pub last_error: Option<LastError>,
    /// The person turned the server off, or declined it: nothing starts it
    /// again but the person (D3).
    pub off: Option<Off>,
    /// When restart-on-use started it, in milliseconds since the Unix
    /// epoch, the last few: D3's backoff for one that keeps crashing.
    pub restarts: Vec<i64>,
    /// The daemon the service manager ran ended on a signal: the manager
    /// stopped it (`systemctl --user stop`, `launchctl bootout`, a logout or
    /// a shutdown). Not the person's off, which `off` says. Cleared by the
    /// next start; written only when true.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub manager_stopped: bool,
    /// When the file was last written.
    pub updated_ms: i64,
}

/// How long the daemon's read of its accounts holds: three of its reads
/// (`announce::FRESH_EVERY`), so one that stopped reading is not believed.
pub const ACCOUNTS_FRESH_MS: i64 = 3 * crate::sync::announce::FRESH_EVERY.as_millis() as i64;

/// One account as the daemon sees it: `state` is `readiness`'s.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Account {
    pub name: String,
    pub ready: bool,
    pub state: String,
    /// The config home whose login it is, for one that has one: a shell
    /// with another (`CLAUDE_CONFIG_DIR`) reads another login.
    pub home: Option<String>,
    /// Its readiness report's kind: `claude-code`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kind: String,
    /// It is at a usage limit that had not reset when it was read.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub limited: bool,
}

/// A refused announcement: the registry's or the keys' code, and its words.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LastError {
    pub code: String,
    pub message: String,
    pub at_ms: i64,
    /// The registry was busy or down: a 429 or 5xx, or its own word that
    /// trying again may work (`gruntas_api::Error::retryable`). Written
    /// only when true.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub retryable: bool,
}

/// The person's own off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Off {
    /// `gruntas server stop`.
    Stopped,
    /// No to "Start the gruntas server here?", `server off`, or
    /// `server uninstall`.
    Declined,
}

/// Why the person's other machines do not see this one, by the file alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unseen {
    /// An announcement was refused, and none has worked since.
    Refused(LastError),
    /// Running past the grace with no announcement put.
    NotYet,
    /// Put once, and not refreshed within its TTL.
    Lapsed,
}

impl Unseen {
    /// Why, in a person's words, after "Not visible to your other
    /// machines yet: ".
    pub fn words(&self) -> String {
        match self {
            Unseen::Refused(e) => e.message.clone(),
            Unseen::NotYet => NOT_YET.into(),
            Unseen::Lapsed => LAPSED.into(),
        }
    }
}

pub const NOT_YET: &str = "it has not announced itself since it started";
pub const LAPSED: &str = "its last announcement lapsed";

impl ServerState {
    /// Started by a daemon: `pid` of `version`, `service` when the service
    /// manager started it (so it is loaded). Its announcement starts over:
    /// what was said before `now_ms` is dropped, and what its own
    /// announcement's thread said since (before the socket was bound, when
    /// this is written) is kept.
    pub fn started(&mut self, pid: u32, version: &str, service: bool, now_ms: i64) {
        self.answering = true;
        self.pid = Some(pid);
        self.pid_ns = pid_namespace();
        self.version = Some(version.to_string());
        self.started_ms = Some(now_ms);
        self.manager_stopped = false;
        if service {
            self.loaded = Some(true);
        }
        if self.last_announce_ms.is_none_or(|at| at < now_ms) {
            self.announced = false;
        }
        if self.last_error.as_ref().is_some_and(|e| e.at_ms < now_ms) {
            self.last_error = None;
        }
        if self.accounts_read_ms.is_none_or(|at| at < now_ms) {
            self.accounts.clear();
            self.accounts_read_ms = None;
        }
    }

    /// The daemon read its accounts, from `began_ms` on, knowing of the
    /// person's change `changed_ms`: not kept when there was another since.
    /// Told apart by value, not order, as the clock may step.
    pub fn accounts_read(
        &mut self,
        accounts: Vec<Account>,
        began_ms: i64,
        changed_ms: Option<i64>,
    ) {
        if self.accounts_changed_ms != changed_ms {
            return;
        }
        self.accounts = accounts;
        self.accounts_read_ms = Some(began_ms);
    }

    /// The person changed an account at `now_ms`: what the daemon last read
    /// no longer holds.
    pub fn accounts_changed(&mut self, now_ms: i64) {
        self.accounts.clear();
        self.accounts_read_ms = None;
        self.accounts_changed_ms = Some(now_ms);
    }

    /// The accounts as the daemon `pid` sees them at `now_ms`: none when
    /// another daemon read them, when it read none, and once what it read
    /// is older than `ACCOUNTS_FRESH_MS`.
    pub fn accounts_seen(&self, pid: u32, now_ms: i64) -> Option<&[Account]> {
        let fresh = self
            .accounts_read_ms
            .is_some_and(|at| now_ms - at < ACCOUNTS_FRESH_MS);
        (self.pid == Some(pid) && fresh && !self.accounts.is_empty()).then_some(&self.accounts[..])
    }

    /// The daemon ended by itself: asked to, or idle.
    pub fn ended(&mut self) {
        self.answering = false;
        self.announced = false;
    }

    /// The daemon the service manager ran ended on its signal.
    pub fn stopped_by_manager(&mut self) {
        self.ended();
        self.manager_stopped = true;
    }

    /// An announcement was put at `now_ms`.
    pub fn announced_at(&mut self, now_ms: i64) {
        self.announced = true;
        self.last_announce_ms = Some(now_ms);
        self.last_error = None;
    }

    /// An announcement was refused at `now_ms`. What was put before stays
    /// up until its TTL.
    pub fn refused(&mut self, code: &str, message: &str, now_ms: i64) {
        self.last_error = Some(LastError {
            code: code.to_string(),
            message: message.to_string(),
            at_ms: now_ms,
            retryable: false,
        });
    }

    /// The announcement was taken down.
    pub fn taken_down(&mut self) {
        self.announced = false;
    }

    /// The daemon said it answers, and `alive` says no such process is:
    /// it died unasked.
    pub fn crashed(&self, alive: impl Fn(u32) -> bool) -> bool {
        self.answering && !self.pid.is_some_and(alive)
    }

    /// No daemon runs, and none was asked by the person to end: one
    /// `crashed`, or the service manager stopped it (`manager_stopped`).
    /// Whether the person turned it off is `off`'s to say.
    pub fn down(&self, alive: impl Fn(u32) -> bool) -> bool {
        self.crashed(alive) || (!self.answering && self.manager_stopped)
    }

    /// Automatic sync is off here, by the person's choice.
    pub fn sync_off(&self) -> bool {
        self.last_error.as_ref().is_some_and(|e| e.code == SYNC_OFF)
    }

    /// Why other machines do not see this one at `now_ms`: none while its
    /// announcement is fresh, while no daemon says it answers, while sync
    /// is off by the person's choice, and within `GRACE_MS` of its start (a
    /// first refusal may be a moment's).
    pub fn unseen(&self, now_ms: i64) -> Option<Unseen> {
        if !self.answering || self.sync_off() {
            return None;
        }
        let fresh = self.announced
            && self
                .last_announce_ms
                .is_some_and(|at| now_ms - at < FRESH_MS);
        if fresh || self.started_ms.is_some_and(|at| now_ms - at < GRACE_MS) {
            return None;
        }
        if let Some(e) = &self.last_error {
            return Some(Unseen::Refused(e.clone()));
        }
        Some(match self.last_announce_ms {
            Some(at) if self.started_ms.is_none_or(|s| at >= s) => Unseen::Lapsed,
            _ => Unseen::NotYet,
        })
    }
}

/// The file in gruntas's home `home`.
pub fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// This process's pid namespace, as Linux names it; none elsewhere.
pub fn pid_namespace() -> Option<String> {
    std::fs::read_link("/proc/self/ns/pid")
        .ok()
        .map(|l| l.display().to_string())
}

/// The file as it is: none when it is absent or cannot be read.
pub fn read(home: &Path) -> Option<ServerState> {
    std::fs::read(path(home))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
}

/// `f` made to the file under its lock, stamped `now_ms` and written whole
/// (`0600`), so a reader never sees half of one and neither writer loses
/// the other's fields. One that cannot be read starts over.
pub fn update(home: &Path, now_ms: i64, f: impl FnOnce(&mut ServerState)) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(home.join(LOCK))?;
    lock.lock()?;
    let mut s = read(home).unwrap_or_default();
    f(&mut s);
    s.schema = SCHEMA;
    s.updated_ms = now_ms;
    let bytes = serde_json::to_vec_pretty(&s).expect("the server state encodes");
    super::registry::write_private(home, FILE, &bytes)
}

/// `update` at the wall clock's now, its failure said on stderr (the
/// daemon's log) and otherwise ignored: the server runs whether or not it
/// can write its record.
pub fn note(home: &Path, f: impl FnOnce(&mut ServerState)) {
    if let Err(e) = update(home, jiff::Timestamp::now().as_millisecond(), f) {
        eprintln!("gruntas: {} cannot be written: {e}", path(home).display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The schema: every field, its JSON name and type. A reader in another
    /// gruntas, or a script, holds to this.
    #[test]
    fn the_schema_is_held() {
        let mut s = ServerState::default();
        s.started(4242, "2026.12.27", true, 1_000);
        s.refused("unauthorized", "the registry refused this key", 2_000);
        s.accounts_changed(2_400);
        s.accounts_read(
            vec![Account {
                name: "claude".into(),
                ready: true,
                state: "ready".into(),
                home: Some("/u/.claude".into()),
                ..Default::default()
            }],
            2_500,
            Some(2_400),
        );
        s.off = Some(Off::Declined);
        s.restarts = vec![3_000];
        s.manager_stopped = true;
        s.pid_ns = Some("pid:[4026531836]".into());
        s.schema = SCHEMA;
        s.updated_ms = 4_000;
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            json!({
                "schema": 1,
                "answering": true,
                "pid": 4242,
                "pidNs": "pid:[4026531836]",
                "version": "2026.12.27",
                "startedMs": 1_000,
                "loaded": true,
                "announced": false,
                "lastAnnounceMs": null,
                "accounts": [{ "name": "claude", "ready": true, "state": "ready", "home": "/u/.claude" }],
                "accountsReadMs": 2_500,
                "accountsChangedMs": 2_400,
                "lastError": { "code": "unauthorized", "message": "the registry refused this key", "atMs": 2_000 },
                "off": "declined",
                "restarts": [3_000],
                "managerStopped": true,
                "updatedMs": 4_000,
            })
        );
        assert_eq!(serde_json::to_value(Off::Stopped).unwrap(), "stopped");
        // Every field has a default, and an unknown one is ignored: a file
        // an older or a newer gruntas wrote still reads.
        assert_eq!(
            serde_json::from_value::<ServerState>(json!({})).unwrap(),
            ServerState::default()
        );
        let newer: ServerState =
            serde_json::from_value(json!({ "schema": 2, "answering": true, "somethingNew": 1 }))
                .unwrap();
        assert!(newer.answering);
    }

    #[test]
    fn each_writer_keeps_the_others_fields() {
        let home = std::env::temp_dir().join(format!("gruntas-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let home = &home;
        update(home, 10, |s| s.off = Some(Off::Stopped)).unwrap();
        update(home, 20, |s| s.started(1, "v", false, 20)).unwrap();
        let s = read(home).unwrap();
        assert_eq!(
            (s.off, s.answering, s.loaded, s.updated_ms, s.schema),
            (Some(Off::Stopped), true, None, 20, SCHEMA)
        );
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(path(home)).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // One that cannot be read starts over.
        std::fs::write(path(home), "{not json").unwrap();
        assert_eq!(read(home), None);
        update(home, 30, |s| s.ended()).unwrap();
        assert_eq!(read(home).unwrap().updated_ms, 30);
    }

    /// D3: a daemon that said it answers and is gone died unasked; one that
    /// ended by itself, or never said so, did not.
    #[test]
    fn a_crash_is_answering_with_no_process() {
        let mut s = ServerState::default();
        assert!(!s.crashed(|_| false));
        s.started(7, "v", true, 0);
        assert!(s.crashed(|_| false));
        assert!(!s.crashed(|pid| pid == 7));
        s.ended();
        assert!(!s.crashed(|_| false));
        assert!(!s.down(|_| false), "it ended by itself");
    }

    /// R-ONB2-10: a service the manager stopped is down, its process gone
    /// and none of the person's asking; the next start says it runs again.
    #[test]
    fn r_onb2_2_a_service_the_manager_stopped_is_down() {
        let mut s = ServerState::default();
        s.started(7, "v", true, 0);
        s.stopped_by_manager();
        assert!(s.down(|_| false));
        assert!(!s.crashed(|_| false));
        assert!(
            !serde_json::to_value(ServerState::default())
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("managerStopped"),
            "written only when true"
        );
        s.started(8, "v", true, 10);
        assert!(!s.down(|pid| pid == 8));
        assert!(!s.manager_stopped);
    }

    /// A14: the accounts are the answering daemon's own, and fresh.
    #[test]
    fn a14_the_accounts_are_this_daemons_and_fresh() {
        let claude = || {
            vec![Account {
                name: "claude".into(),
                ready: true,
                state: "ready".into(),
                home: None,
                ..Default::default()
            }]
        };
        let mut s = ServerState::default();
        s.started(7, "v", true, 1_000);
        assert_eq!(s.accounts_seen(7, 1_000), None, "none read yet");
        s.accounts_read(claude(), 2_000, None);
        assert_eq!(s.accounts_seen(7, 2_000), Some(&claude()[..]));
        assert_eq!(s.accounts_seen(8, 2_000), None, "another daemon's");
        assert_eq!(
            s.accounts_seen(7, 2_000 + ACCOUNTS_FRESH_MS),
            None,
            "it stopped reading"
        );
        // Read before the socket was bound, kept; an older daemon's, dropped.
        s.started(7, "v", true, 1_500);
        assert!(s.accounts_seen(7, 2_000).is_some());
        s.started(9, "v", true, 3_000);
        assert_eq!((s.accounts.len(), s.accounts_read_ms), (0, None));
        s.accounts_read(claude(), 4_000, None);
        // The person changed one: gone, and a read under way then is not kept.
        s.accounts_changed(5_000);
        assert_eq!(s.accounts_seen(9, 5_000), None);
        s.accounts_read(claude(), 4_900, None);
        assert_eq!(s.accounts_seen(9, 5_100), None);
        s.accounts_read(claude(), 5_100, Some(5_000));
        assert!(s.accounts_seen(9, 5_100).is_some());
    }

    /// D15: unseen past the grace, or at once when refused; seen while the
    /// announcement is fresh; nothing said with no daemon answering.
    #[test]
    fn unseen_says_why() {
        let mut s = ServerState::default();
        assert_eq!(s.unseen(0), None, "no daemon says it answers");
        s.started(1, "v", true, 1_000);
        assert_eq!(s.unseen(1_000 + GRACE_MS - 1), None, "within the grace");
        assert_eq!(s.unseen(1_000 + GRACE_MS), Some(Unseen::NotYet));
        s.announced_at(40_000);
        assert_eq!(s.unseen(40_000 + FRESH_MS - 1), None);
        assert_eq!(s.unseen(40_000 + FRESH_MS), Some(Unseen::Lapsed));
        s.refused("unauthorized", "refused", 50_000);
        let Some(Unseen::Refused(e)) = s.unseen(50_000 + FRESH_MS) else {
            panic!("{:?}", s.unseen(50_000 + FRESH_MS))
        };
        assert_eq!(e.code, "unauthorized");
        // A refusal within the grace may be a moment's: not yet said.
        let mut fresh = ServerState::default();
        fresh.started(2, "v", false, 0);
        fresh.refused("unauthorized", "refused", 1);
        assert_eq!(fresh.unseen(2), None);
        assert!(matches!(fresh.unseen(GRACE_MS), Some(Unseen::Refused(_))));
        // Sync off is the person's choice.
        fresh.refused(SYNC_OFF, "automatic sync is off here", 3);
        assert_eq!(fresh.unseen(GRACE_MS * 10), None);
        // A restart starts its announcement over: an older put is not "lapsed".
        let mut again = ServerState::default();
        again.announced_at(0);
        again.started(3, "v", true, 100_000);
        assert_eq!(again.unseen(100_000 + GRACE_MS), Some(Unseen::NotYet));
        // An older refusal goes with it; one this run's announcement said
        // before its socket was bound stays.
        let mut early = ServerState::default();
        early.refused("unauthorized", "an older run's", 10);
        early.started(5, "v", true, 100);
        assert_eq!(early.last_error, None);
        early.refused(SYNC_OFF, "automatic sync is off here", 150);
        early.started(5, "v", true, 100);
        assert!(early.sync_off());
        // Taken down (sync turned off, say): not fresh.
        let mut down = ServerState::default();
        down.started(4, "v", true, 0);
        down.announced_at(GRACE_MS);
        down.taken_down();
        assert_eq!(down.unseen(GRACE_MS + 1), Some(Unseen::Lapsed));
    }
}
