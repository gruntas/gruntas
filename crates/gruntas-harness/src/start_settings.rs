//! Start settings (Direction D3, D13): this machine's own, kept in
//! gruntas's home, never in a repository, so no session can widen them by
//! editing a file in its worktree, and no clone carries them.
//!
//! - **The dial** (D3): `start` in the global config, `ask` (Ask first,
//!   the default) or `go` (Go ahead). Go ahead is set only by a person at
//!   a terminal (`AtTerminal`); anyone, an agent or a chat included, may
//!   set Ask first. A value this build does not read is Ask first.
//! - **The chat opt-in** (D13): the repositories that take sessions
//!   started from a chat, set at a terminal with `gruntas trust --chat`
//!   (`failure::OPT_IN_COMMAND`). Each is kept by its root's path and by
//!   the identity of its `.git` on this machine's disk, so a clone made
//!   elsewhere, or one made again at the same path, is not opted in. Each
//!   lasts `failure::OPT_IN_DAYS` days from when it was given
//!   (`ChatOptIns::standing`), and the same command renews it; one that
//!   does not say when it was given is over.
//! - **The day's count** of chat starts (D13's cap), counted here, on the
//!   machine that runs the work (`Count`).
//! - **The day's limit** of them (OC14): `chatStarts` in the global config,
//!   `failure::CHAT_STARTS_A_DAY` when unset, from 1 to
//!   `failure::MOST_CHAT_STARTS_A_DAY`. Set, up or down, only by a person at
//!   a terminal (`AtTerminal`): no agent, chat, browser or repository
//!   changes it. Read at each start; one that does not read refuses every
//!   chat start.
//!
//! `policy` builds the start policy (`direction::policy`) over them.

use gruntas_client::add_machine::AtTerminal;
use gruntas_client::direction::failure::{self, Refusal};
use gruntas_client::direction::hooks::HeldSessions;
use gruntas_client::direction::policy::{self, ChatStarts, OptIn, Policy, Tally};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The dial's key in the global config.
pub const KEY: &str = "start";

/// The chat opt-in's file in gruntas's home.
pub const OPT_IN_FILE: &str = "chat-opt-in.json";

/// The day's count's file in gruntas's home.
pub const COUNT_FILE: &str = "chat-starts.json";

/// The dial (D3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Dial {
    /// Ask first: one yes/no before a start.
    #[default]
    Ask,
    /// Go ahead: start at once.
    Go,
}

impl Dial {
    pub const NAMES: [&str; 2] = ["ask", "go"];

    pub fn name(self) -> &'static str {
        match self {
            Dial::Ask => "ask",
            Dial::Go => "go",
        }
    }

    pub fn parse(s: &str) -> Result<Dial, String> {
        match s.trim() {
            "ask" => Ok(Dial::Ask),
            "go" => Ok(Dial::Go),
            other => Err(format!("{:?} is not a start setting. Use ask or go", other.escape_debug().to_string())),
        }
    }

    /// The dial as the global config names it: Go ahead only when it says
    /// `go`; anything else, a value this build does not read included, is
    /// Ask first.
    pub fn of(raw: &serde_json::Map<String, Value>) -> Dial {
        if raw.get(KEY).and_then(Value::as_str) == Some("go") { Dial::Go } else { Dial::Ask }
    }
}

/// The dial, read from `home`'s global config. A file that does not read
/// is Ask first.
pub fn dial(home: &Path) -> Dial {
    crate::connect::read_config(&home.join(gruntas_api::home::CONFIG)).map(|raw| Dial::of(&raw)).unwrap_or_default()
}

/// Sets the dial in `home`'s global config. Go ahead takes a person at a
/// terminal (`at`); Ask first is set from anywhere.
pub fn set_dial(home: &Path, dial: Dial, at: Option<AtTerminal>) -> Result<(), String> {
    if dial == Dial::Go && at.is_none() {
        return Err("Go ahead is set at a terminal only".into());
    }
    let path = home.join(gruntas_api::home::CONFIG);
    let mut raw = crate::connect::read_config(&path)?;
    raw.insert(KEY.into(), Value::String(dial.name().into()));
    crate::connect::write_config(&path, &raw).map_err(|e| format!("could not write {}: {e}", path.display()))
}

/// The day's limit of chat starts' key in the global config.
pub const LIMIT_KEY: &str = "chatStarts";

/// A limit as typed, or as the config holds it: 1 to
/// `MOST_CHAT_STARTS_A_DAY`.
fn limit_in_range(n: Option<u64>) -> Option<usize> {
    n.and_then(|n| usize::try_from(n).ok()).filter(|n| (1..=failure::MOST_CHAT_STARTS_A_DAY).contains(n))
}

/// The day's limit of chat starts as typed.
pub fn parse_limit(s: &str) -> Result<usize, String> {
    limit_in_range(s.trim().parse().ok()).ok_or_else(|| format!("{:?} is not a number of sessions a day. Use 1 to {}", s.escape_debug().to_string(), failure::MOST_CHAT_STARTS_A_DAY))
}

/// The day's limit of chat starts as the global config names it, and
/// whether it does. A value that is no whole number in range is an error,
/// never the default, which could be higher than the one meant.
pub fn limit_of(raw: &serde_json::Map<String, Value>) -> Result<(usize, bool), String> {
    match raw.get(LIMIT_KEY).filter(|v| !v.is_null()) {
        None => Ok((failure::CHAT_STARTS_A_DAY, false)),
        Some(v) => limit_in_range(v.as_u64()).map(|n| (n, true)).ok_or_else(|| format!("{LIMIT_KEY} is not a number from 1 to {}, so this machine starts no sessions from a chat", failure::MOST_CHAT_STARTS_A_DAY)),
    }
}

/// The day's limit of chat starts in force, read from `home`'s global
/// config.
pub fn limit(home: &Path) -> Result<usize, String> {
    let path = home.join(gruntas_api::home::CONFIG);
    crate::connect::read_config(&path).and_then(|raw| limit_of(&raw).map(|(n, _)| n).map_err(|e| format!("{}: {e}", path.display())))
}

/// Sets the day's limit of chat starts in `home`'s global config, at a
/// terminal (`at`).
pub fn set_limit(home: &Path, limit: usize, at: AtTerminal) -> Result<(), String> {
    let _ = at;
    let limit = parse_limit(&limit.to_string())?;
    let path = home.join(gruntas_api::home::CONFIG);
    let mut raw = crate::connect::read_config(&path)?;
    raw.insert(LIMIT_KEY.into(), limit.into());
    crate::connect::write_config(&path, &raw).map_err(|e| format!("could not write {}: {e}", path.display()))
}

/// One repository opted in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct OptedIn {
    /// Its root, canonical.
    root: String,
    /// Its `.git`'s identity on this disk when it was opted in (`identity`).
    git: String,
    /// When it was given, in milliseconds since the Unix epoch. None in a
    /// record made before authorizations had a date: over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    given_ms: Option<i64>,
}

impl OptedIn {
    /// When it ends, when it says when it was given; one given ahead of the
    /// clock at `now_ms` (a date written by hand, or a clock set back by more
    /// than `SKEW_MS`) says nothing.
    fn ends_ms(&self, now_ms: i64) -> Option<i64> {
        self.given_ms.filter(|g| *g <= now_ms.saturating_add(SKEW_MS)).and_then(|g| g.checked_add(OPT_IN_MS))
    }

    /// Whether it still stands at `now_ms`: given within `OPT_IN_DAYS`.
    fn stands(&self, now_ms: i64) -> bool {
        self.ends_ms(now_ms).is_some_and(|e| now_ms < e)
    }
}

/// How far a clock may step back after an authorization is given and it
/// still stands: what a time server corrects.
const SKEW_MS: i64 = 5 * 60 * 1000;

/// How long an authorization lasts.
const OPT_IN_MS: i64 = failure::OPT_IN_DAYS * 24 * 60 * 60 * 1000;

/// What a repository's entry was before `ChatOptIns::opt_in` replaced it,
/// to put back (`ChatOptIns::restore`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Before(Option<OptedIn>);

#[derive(Debug, Default, Serialize, Deserialize)]
struct OptIns {
    #[serde(default)]
    repositories: Vec<OptedIn>,
}

/// The identity of `root`'s `.git` on this machine's disk: its device,
/// inode and, where the file system keeps it, its birth time. A clone made
/// again, even at the same path, has another, even where an inode number
/// is reused. None where there is no `.git`, or on a system with no inodes
/// (nothing is opted in there).
fn identity(root: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(root.join(".git")).ok()?;
        let born = m.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or_else(String::new, |d| format!(":{}", d.as_nanos()));
        Some(format!("{}:{}{born}", m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = root;
        None
    }
}

/// The chat opt-in, kept in gruntas's home.
#[derive(Debug, Clone)]
pub struct ChatOptIns {
    path: PathBuf,
    /// Now, in milliseconds since the Unix epoch.
    now: fn() -> i64,
}

fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

impl ChatOptIns {
    /// The opt-in file in gruntas's home `home`.
    pub fn new(home: &Path) -> ChatOptIns {
        ChatOptIns { path: home.join(OPT_IN_FILE), now: now_ms }
    }

    /// As `new`, on a clock the caller sets.
    pub fn on(home: &Path, now: fn() -> i64) -> ChatOptIns {
        ChatOptIns { now, ..ChatOptIns::new(home) }
    }

    fn read(&self) -> Result<OptIns, String> {
        // A file swapped for a link could be a repository's own.
        if std::fs::symlink_metadata(&self.path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!("{} is a link, so it opts nothing in", self.path.display()));
        }
        match std::fs::read(&self.path) {
            Ok(raw) => serde_json::from_slice(&raw).map_err(|e| format!("{} is not valid JSON: {e}", self.path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(OptIns::default()),
            Err(e) => Err(format!("reading {}: {e}", self.path.display())),
        }
    }

    /// Whether the file lies inside `root`'s tree, by its path as given or
    /// as it resolves: then it is the repository's, which a session in it
    /// could write, and it opts nothing in. A home that does not resolve is
    /// read as inside.
    fn inside(&self, root: &Path) -> bool {
        let Some(dir) = self.path.parent() else { return true };
        let Ok(canonical) = dir.canonicalize() else { return true };
        let given = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        canonical.starts_with(root) || given.starts_with(root)
    }

    /// `root`'s entry, a repository's root, when it was opted in on this
    /// machine, however long ago: it is the same `.git` it was, and the
    /// opt-in is not kept inside it. A file that does not read opts nothing
    /// in.
    fn entry(&self, root: &Path) -> Option<OptedIn> {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        if self.inside(&root) {
            return None;
        }
        let (listed, git) = (self.read().ok()?, identity(&root)?);
        // Kept inside any repository it lists, a session there could have
        // written every entry: none counts.
        if listed.repositories.iter().any(|r| self.inside(Path::new(&r.root))) {
            return None;
        }
        let key = root.display().to_string();
        listed.repositories.into_iter().find(|r| r.root == key && r.git == git)
    }

    /// Whether `root` takes sessions started from a chat on this machine
    /// now, or did until its authorization ran out.
    pub fn standing(&self, root: &Path) -> OptIn {
        match self.entry(root) {
            None => OptIn::No,
            Some(e) if e.stands((self.now)()) => OptIn::Yes,
            Some(_) => OptIn::Expired,
        }
    }

    /// Whether `root` takes sessions started from a chat now.
    pub fn opted_in(&self, root: &Path) -> bool {
        self.standing(root) == OptIn::Yes
    }

    /// When `root`'s authorization ends or ended, in milliseconds since the
    /// Unix epoch; None without one, or for one that does not say when it
    /// was given, or says a time still to come.
    pub fn ends_ms(&self, root: &Path) -> Option<i64> {
        self.entry(root)?.ends_ms((self.now)())
    }

    /// Authorizes `root`, at a terminal (`at`), for `OPT_IN_DAYS` days from
    /// now, or renews it for as long from now. What it replaced.
    pub fn opt_in(&self, root: &Path, at: AtTerminal) -> Result<Before, String> {
        let _ = at;
        let root = root.canonicalize().map_err(|e| format!("{}: {e}", root.display()))?;
        if self.inside(&root) {
            return Err(format!("gruntas's home is inside {}, so a session there could opt it in. Set GRUNTAS_HOME outside it", root.display()));
        }
        let git = identity(&root).ok_or_else(|| format!("{} is not a repository's root", root.display()))?;
        let _disk = self.lock()?;
        let mut listed = self.read()?;
        let key = root.display().to_string();
        let before = Before(listed.repositories.iter().find(|r| r.root == key).cloned());
        listed.repositories.retain(|r| r.root != key && Path::new(&r.root).exists());
        listed.repositories.push(OptedIn { root: key, git, given_ms: Some((self.now)()) });
        listed.repositories.sort_by(|a, b| a.root.cmp(&b.root));
        self.write(&listed).map(|()| before)
    }

    /// Puts back what `opt_in` replaced for `root`, when the command that
    /// gave it failed: a failed renewal never lengthens one.
    pub fn restore(&self, root: &Path, before: Before) -> Result<(), String> {
        let key = root.canonicalize().unwrap_or_else(|_| root.to_path_buf()).display().to_string();
        let _disk = self.lock()?;
        let mut listed = self.read()?;
        listed.repositories.retain(|r| r.root != key);
        listed.repositories.extend(before.0);
        listed.repositories.sort_by(|a, b| a.root.cmp(&b.root));
        self.write(&listed)
    }

    /// Opts `root` out: whether it was in. From anywhere: it only narrows.
    pub fn opt_out(&self, root: &Path) -> Result<bool, String> {
        let key = root.canonicalize().unwrap_or_else(|_| root.to_path_buf()).display().to_string();
        let _disk = self.lock()?;
        let mut listed = self.read()?;
        let before = listed.repositories.len();
        listed.repositories.retain(|r| r.root != key);
        if listed.repositories.len() == before {
            return Ok(false);
        }
        self.write(&listed).map(|()| true)
    }

    /// Every root opted in, as written.
    pub fn roots(&self) -> Vec<PathBuf> {
        self.read().map(|l| l.repositories.into_iter().map(|r| PathBuf::from(r.root)).collect()).unwrap_or_default()
    }

    /// The file's lock on the disk, so a revoke racing an opt-in of
    /// another repository is never lost.
    fn lock(&self) -> Result<std::fs::File, String> {
        crate::usage::lock(&self.path.with_extension("lock"))
    }

    fn write(&self, listed: &OptIns) -> Result<(), String> {
        write_private(&self.path, &serde_json::to_vec_pretty(listed).expect("the opt-in serializes"))
    }
}

/// `body` written to `path`, `0600`, replaced by rename.
fn write_private(path: &Path, body: &[u8]) -> Result<(), String> {
    let dir = path.parent().ok_or_else(|| format!("{} has no directory", path.display()))?;
    crate::log::private_dir(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    std::io::Write::write_all(&mut o.open(&tmp).map_err(|e| format!("write {}: {e}", tmp.display()))?, body).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("replace {}: {e}", path.display()))
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Day {
    day: String,
    #[serde(flatten)]
    tally: Tally,
}

/// The day's count of chat starts, kept in gruntas's home: per day from
/// midnight in this machine's local time, as the assistant's caps count.
/// A clock set back keeps the count, now counted as that day's. Its limit
/// is the home's (`limit`), read each time.
pub struct Count {
    home: PathBuf,
    /// Today, `YYYY-MM-DD`.
    today: Box<dyn Fn() -> String + Send + Sync>,
}

impl Count {
    pub fn new(home: &Path) -> Count {
        let tz = jiff::tz::TimeZone::system();
        Count { home: home.to_path_buf(), today: Box::new(move || jiff::Timestamp::now().to_zoned(tz.clone()).date().to_string()) }
    }

    /// As `new`, on a clock the caller sets.
    pub fn on(home: &Path, today: impl Fn() -> String + Send + Sync + 'static) -> Count {
        Count { home: home.to_path_buf(), today: Box::new(today) }
    }

    /// Today's starts changed by `f`, given the limit in force, and kept
    /// before it answers when `f` says to; refused when any of it can't be
    /// read or kept.
    fn change(&self, f: impl FnOnce(&mut Tally, usize) -> Result<bool, Refusal>) -> Result<(), Refusal> {
        // The daemon asks from the threads it answers on: one count at a
        // time.
        // And from other processes on this home (a CLI, a daemon being
        // replaced), by a lock on the disk.
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|p| p.into_inner());
        let path = self.home.join(COUNT_FILE);
        let _disk = crate::usage::lock(&path.with_extension("lock")).map_err(|_| policy::uncounted())?;
        let cap = limit(&self.home).map_err(|_| policy::no_limit(&format!("gruntas config set {LIMIT_KEY} {}", failure::CHAT_STARTS_A_DAY)))?;
        let mut d: Day = match std::fs::read(&path) {
            Ok(raw) => serde_json::from_slice(&raw).map_err(|_| policy::uncounted())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Day::default(),
            Err(_) => return Err(policy::uncounted()),
        };
        let today = (self.today)();
        if today > d.day {
            d = Day { day: today, tally: Tally::default() };
        }
        if !f(&mut d.tally, cap)? {
            return Ok(());
        }
        write_private(&path, &serde_json::to_vec(&d).expect("the count serializes")).map_err(|_| policy::uncounted())
    }
}

impl ChatStarts for Count {
    fn room(&self, start: Option<&str>) -> Result<(), Refusal> {
        self.change(|t, cap| t.take(cap, start).map(|()| false))
    }

    fn take(&self, start: Option<&str>) -> Result<(), Refusal> {
        self.change(|t, cap| t.take(cap, start).map(|()| true))
    }

    fn came_to_nothing(&self, start: &str) {
        // Not kept: it stays counted.
        let _ = self.change(|t, _| Ok(t.came_to_nothing(start)));
    }
}

/// Whether this machine has an OS sandbox that works (Linux, with
/// bubblewrap that can make one: `sandbox::enforcer`).
pub fn sandboxed() -> bool {
    crate::sandbox::enforcer().is_ok()
}

/// The start policy on this machine: its held sessions (`held`, its own
/// store), the dial's home `home`, and `root_of`, the root of the clone a
/// start in a project (by its name) would run in here, if any.
pub fn policy<'a>(home: &Path, held: Arc<dyn HeldSessions>, root_of: impl Fn(&str) -> Option<PathBuf> + Send + Sync + 'a) -> Policy<'a> {
    let opt_ins = ChatOptIns::new(home);
    Policy {
        held: Box::new(move |s| held.get(s)),
        opted_in: Box::new(move |project| root_of(project).map_or(OptIn::No, |root| opt_ins.standing(&root))),
        sandboxed: sandboxed(),
        starts: Box::new(Count::new(home)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::direction::hooks::{PolicyAnswer, PolicyAsk, Profile, StartPolicy, StartedBy, Turn};
    use gruntas_client::direction::{Entrance, Harness};

    fn base(name: &str) -> PathBuf {
        let b = std::env::temp_dir().join(format!("gruntas-start-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&b);
        std::fs::create_dir_all(&b).unwrap();
        b.canonicalize().unwrap()
    }

    fn repo(at: &Path) -> PathBuf {
        std::fs::create_dir_all(at.join(".git")).unwrap();
        at.canonicalize().unwrap()
    }

    fn at() -> AtTerminal {
        AtTerminal::confirm(true, true, false).unwrap()
    }

    /// D3: Go ahead is set only at a terminal; Ask first from anywhere; a
    /// value this build does not read is Ask first.
    #[test]
    fn d3_go_is_refused_off_a_terminal_and_ask_is_set_from_anywhere() {
        let home = base("dial");
        assert_eq!(dial(&home), Dial::Ask, "the default");
        assert!(set_dial(&home, Dial::Go, None).is_err());
        assert_eq!(dial(&home), Dial::Ask);
        set_dial(&home, Dial::Go, Some(at())).unwrap();
        assert_eq!(dial(&home), Dial::Go);
        set_dial(&home, Dial::Ask, None).unwrap();
        assert_eq!(dial(&home), Dial::Ask);
        std::fs::write(home.join(gruntas_api::home::CONFIG), r#"{"start": "GO", "rollover": "off"}"#).unwrap();
        assert_eq!(dial(&home), Dial::Ask, "only go is Go ahead");
        set_dial(&home, Dial::Ask, None).unwrap();
        assert_eq!(crate::connect::read_config(&home.join(gruntas_api::home::CONFIG)).unwrap()["rollover"], "off", "the rest kept");
        assert!(Dial::parse("always").is_err());
        let _ = std::fs::remove_dir_all(&home);
    }

    /// D13: no opt-in, none; one written inside the repository is
    /// ignored; a clone does not carry it, nor a clone made again at the
    /// same path.
    #[test]
    fn d13_the_opt_in_is_the_machines_and_no_clone_carries_it() {
        let b = base("opt-in");
        let home = b.join("home/.gruntas");
        std::fs::create_dir_all(&home).unwrap();
        let shop = repo(&b.join("code/shop"));
        let ins = ChatOptIns::new(&home);
        assert!(!ins.opted_in(&shop), "none");
        ins.opt_in(&shop, at()).unwrap();
        assert!(ins.opted_in(&shop));
        assert!(ins.opted_in(&shop.join(".")), "however it is spelled");
        // A clone elsewhere is not opted in.
        let clone = repo(&b.join("elsewhere/shop"));
        assert!(!ins.opted_in(&clone));
        // Nor the same path, cloned again.
        std::fs::remove_dir_all(&shop).unwrap();
        let again = repo(&b.join("code/shop"));
        assert!(!ins.opted_in(&again), "a new .git");
        ins.opt_in(&again, at()).unwrap();
        assert!(ins.opted_in(&again));
        // An opt-in written inside the repository, as a session there
        // could: none is read from the repository.
        std::fs::create_dir_all(clone.join(".gruntas")).unwrap();
        std::fs::write(clone.join(".gruntas/config.json"), r#"{"start": "go", "chat": true}"#).unwrap();
        std::fs::write(clone.join(".gruntas").join(OPT_IN_FILE), serde_json::to_vec(&OptIns { repositories: vec![OptedIn { root: clone.display().to_string(), git: identity(&clone).unwrap(), given_ms: Some(now_ms()) }] }).unwrap()).unwrap();
        assert!(!ChatOptIns::new(&clone.join(".gruntas")).opted_in(&clone), "a home inside the tree opts nothing in");
        assert!(ChatOptIns::new(&clone.join(".gruntas")).opt_in(&clone, at()).is_err());
        assert_eq!(dial(&clone), Dial::Ask, "the dial is not the repository's either");
        // Out, from anywhere.
        assert!(ins.opt_out(&again).unwrap());
        assert!(!ins.opted_in(&again));
        assert!(!ins.opt_out(&again).unwrap());
        // A file swapped for a link opts nothing in.
        ins.opt_in(&again, at()).unwrap();
        let real = home.join("elsewhere.json");
        std::fs::rename(home.join(OPT_IN_FILE), &real).unwrap();
        std::os::unix::fs::symlink(&real, home.join(OPT_IN_FILE)).unwrap();
        assert!(!ins.opted_in(&again));
        std::fs::remove_file(home.join(OPT_IN_FILE)).unwrap();
        std::fs::rename(&real, home.join(OPT_IN_FILE)).unwrap();
        assert!(ins.opted_in(&again));
        // A home inside any repository it lists: none counts, the others
        // included (a session there could have written them all).
        let inner = again.join("nested-home");
        std::fs::create_dir_all(&inner).unwrap();
        let listed = OptIns { repositories: vec![OptedIn { root: again.display().to_string(), git: identity(&again).unwrap(), given_ms: Some(now_ms()) }, OptedIn { root: clone.display().to_string(), git: identity(&clone).unwrap(), given_ms: Some(now_ms()) }] };
        std::fs::write(inner.join(OPT_IN_FILE), serde_json::to_vec(&listed).unwrap()).unwrap();
        assert!(!ChatOptIns::new(&inner).opted_in(&clone));
        // A file that does not read opts nothing in.
        std::fs::write(home.join(OPT_IN_FILE), "{").unwrap();
        assert!(!ins.opted_in(&again));
        let _ = std::fs::remove_dir_all(&b);
    }

    /// An authorization lasts 30 days from when it was given, and the same
    /// command renews it for 30 from then; one recorded before it had a
    /// date, or dated ahead of the clock, is over. A failed renewal leaves
    /// what was there.
    #[test]
    fn d13_an_authorization_lasts_30_days_and_renews_and_an_undated_one_is_over() {
        const DAY: i64 = 24 * 60 * 60 * 1000;
        const T0: i64 = 1_798_000_000_000;
        let b = base("expiry");
        let home = b.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let shop = repo(&b.join("shop"));
        let given = ChatOptIns::on(&home, || T0);
        assert_eq!((given.standing(&shop), given.ends_ms(&shop)), (OptIn::No, None));
        given.opt_in(&shop, at()).unwrap();
        assert_eq!(given.ends_ms(&shop), Some(T0 + 30 * DAY));
        assert_eq!(ChatOptIns::on(&home, || T0 + 30 * DAY - 1).standing(&shop), OptIn::Yes, "to the last moment");
        let over = ChatOptIns::on(&home, || T0 + 30 * DAY);
        assert_eq!((over.standing(&shop), over.opted_in(&shop)), (OptIn::Expired, false));
        let back = ChatOptIns::on(&home, || T0 - 60 * 1000);
        assert_eq!((back.standing(&shop), back.ends_ms(&shop)), (OptIn::Yes, Some(T0 + 30 * DAY)), "a clock corrected by a minute");
        let ahead = ChatOptIns::on(&home, || T0 - DAY);
        assert_eq!((ahead.standing(&shop), ahead.ends_ms(&shop)), (OptIn::Expired, None), "dated ahead of the clock: over, and no day to come named as its end");
        // Renewed: 30 days from now; put back when the command fails.
        let before = over.opt_in(&shop, at()).unwrap();
        assert_eq!((over.standing(&shop), over.ends_ms(&shop)), (OptIn::Yes, Some(T0 + 60 * DAY)));
        over.restore(&shop, before).unwrap();
        assert_eq!(over.standing(&shop), OptIn::Expired);
        // As an older gruntas wrote it: no date.
        let git = identity(&shop).unwrap();
        std::fs::write(home.join(OPT_IN_FILE), serde_json::json!({"repositories": [{"root": shop, "git": git}]}).to_string()).unwrap();
        assert_eq!((given.standing(&shop), given.ends_ms(&shop)), (OptIn::Expired, None));
        // Through the policy: refused with the line and the renewing command.
        if sandboxed() {
            let held: Arc<dyn HeldSessions> = Arc::new(gruntas_client::direction::fake::FakeHeld::default());
            let s = shop.clone();
            let p = policy(&home, held, move |_| Some(s.clone()));
            let a = PolicyAsk { turn: Turn::Start, project: "shop".into(), entrance: Entrance::Chat, started_by: StartedBy::Chat, harness: Harness::Claude, session: None, origin: None, from_here: true };
            assert_eq!(p.may(&a), PolicyAnswer::Refuse(failure::opt_in_expired("shop")));
            ChatOptIns::new(&home).opt_in(&shop, at()).unwrap();
            assert_eq!(p.may(&a), PolicyAnswer::Allow(Profile::Chat), "renewed");
        }
        let _ = std::fs::remove_dir_all(&b);
    }

    /// D13: the cap is counted on this machine's disk, by the local day;
    /// a later day counts again, and a count that does not read, or can't
    /// be kept, refuses.
    #[test]
    fn d13_the_day_s_count_is_kept_on_the_machine() {
        let home = base("count");
        let day = Arc::new(std::sync::Mutex::new("2026-12-19".to_string()));
        let d = day.clone();
        let count = Count::on(&home, move || d.lock().unwrap().clone());
        // As the gruntas before this one kept it.
        std::fs::write(home.join(COUNT_FILE), r#"{"day":"2026-12-19","count":1}"#).unwrap();
        for _ in 1..failure::CHAT_STARTS_A_DAY {
            count.take(None).unwrap();
        }
        let r = count.take(None).unwrap_err();
        assert_eq!(r.failure(), Some(failure::Failure::AtCap));
        // Another process, the same count.
        let d = day.clone();
        assert!(Count::on(&home, move || d.lock().unwrap().clone()).take(None).is_err());
        *day.lock().unwrap() = "2026-12-18".into();
        assert!(count.take(None).is_err(), "a clock set back keeps the count");
        *day.lock().unwrap() = "2026-12-20".into();
        count.take(None).unwrap();
        std::fs::write(home.join(COUNT_FILE), "nope").unwrap();
        assert_eq!(count.take(None).unwrap_err().code, policy::UNCOUNTED);
        assert_eq!(count.room(None).unwrap_err().code, policy::UNCOUNTED);
        // Read, but not to be written: a directory where its copy goes.
        std::fs::remove_file(home.join(COUNT_FILE)).unwrap();
        std::fs::create_dir(home.join(COUNT_FILE).with_extension(format!("tmp{}", std::process::id()))).unwrap();
        count.room(None).unwrap();
        assert_eq!(count.take(None).unwrap_err().code, policy::UNCOUNTED);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// OC14: a start that ran nothing is known again on the disk, by
    /// another process too, and a look writes nothing; but one of yesterday
    /// takes none of today's.
    #[test]
    fn oc14_a_start_that_ran_nothing_is_counted_once_across_processes() {
        let home = base("again");
        let on = |day: &'static str| Count::on(&home, move || day.to_string());
        let kept = || serde_json::from_slice::<Value>(&std::fs::read(home.join(COUNT_FILE)).unwrap()).unwrap()["count"].clone();
        on("2026-12-19").room(Some("telegram 7 shop")).unwrap();
        assert!(!home.join(COUNT_FILE).exists(), "a look");
        on("2026-12-19").take(Some("telegram 7 shop")).unwrap();
        on("2026-12-19").came_to_nothing("telegram 7 shop");
        on("2026-12-19").take(Some("telegram 7 shop")).unwrap();
        assert_eq!(kept(), 1);
        on("2026-12-20").take(Some("telegram 8 shop")).unwrap();
        on("2026-12-20").came_to_nothing("telegram 7 shop");
        on("2026-12-20").take(Some("telegram 7 shop")).unwrap();
        assert_eq!(kept(), 2, "begun before midnight, counted again after it");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// OC14: the limit is 50 unless a person set another, from 1 to 500,
    /// and is read at each start; one that does not read refuses, with the
    /// command that sets it. A browser's `lower` names no such setting.
    #[test]
    fn oc14_the_limit_is_50_unless_set_and_one_unread_refuses() {
        let home = base("limit");
        let config = home.join(gruntas_api::home::CONFIG);
        let count = Count::on(&home, || "2026-12-19".into());
        assert_eq!(limit(&home), Ok(50));
        for bad in ["0", "501", "-1", "2.5", "", "many"] {
            assert!(parse_limit(bad).unwrap_err().contains("1 to 500"), "{bad}");
        }
        assert_eq!((parse_limit("1"), parse_limit("500")), (Ok(1), Ok(500)));
        assert!(set_limit(&home, 501, at()).is_err() && !config.exists());
        std::fs::write(&config, r#"{"start": "go"}"#).unwrap();
        set_limit(&home, 2, at()).unwrap();
        assert_eq!((limit(&home), dial(&home)), (Ok(2), Dial::Go), "the rest kept");
        count.take(None).unwrap();
        count.take(None).unwrap();
        assert_eq!(count.take(None), Err(failure::at_cap(2, "")), "the number in force");
        set_limit(&home, 3, at()).unwrap();
        count.take(None).unwrap();
        assert_eq!(count.take(None), Err(failure::at_cap(3, "")));
        for bad in [r#"{"chatStarts": 0}"#, r#"{"chatStarts": 501}"#, r#"{"chatStarts": "100"}"#, r#"{"chatStarts": 9.5}"#, "{"] {
            std::fs::write(&config, bad).unwrap();
            let r = count.take(None).unwrap_err();
            assert_eq!((r.code.as_str(), r.fix.command.as_str()), (policy::UNCOUNTED, "gruntas config set chatStarts 50"), "{bad}");
        }
        assert!(gruntas_client::remote::Lowered::ALL.iter().all(|l| l.key() != LIMIT_KEY));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// D13 through the policy this machine builds: the opt-in read from
    /// gruntas's home for the clone a start would run in.
    #[test]
    fn d13_the_machine_s_policy_reads_its_own_settings() {
        let b = base("policy");
        let home = b.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let shop = repo(&b.join("shop"));
        let held: Arc<dyn HeldSessions> = Arc::new(gruntas_client::direction::fake::FakeHeld::default());
        let s = shop.clone();
        let p = policy(&home, held.clone(), move |project| (project == "shop").then(|| s.clone()));
        let ask = |project: &str| PolicyAsk { turn: Turn::Start, project: project.into(), entrance: Entrance::Chat, started_by: StartedBy::Chat, harness: Harness::Claude, session: None, origin: None, from_here: true };
        // A machine with no sandbox (a CI runner's macOS, where
        // sandbox-exec can't nest) says so first, opted in or not: opting
        // in can't fix it (`policy`'s order).
        let fix = if sandboxed() { failure::OPT_IN_COMMAND.to_string() } else { policy::no_sandbox().fix.command };
        let PolicyAnswer::Refuse(r) = p.may(&ask("shop")) else { panic!("not opted in") };
        assert_eq!(r.fix.command, fix);
        ChatOptIns::new(&home).opt_in(&shop, at()).unwrap();
        let want = if sandboxed() { PolicyAnswer::Allow(Profile::Chat) } else { PolicyAnswer::Refuse(policy::no_sandbox()) };
        assert_eq!(p.may(&ask("shop")), want);
        assert!(matches!(p.may(&ask("cloud")), PolicyAnswer::Refuse(r) if r.fix.command == fix), "no clone here, no opt-in");
        let _ = std::fs::remove_dir_all(&b);
    }
}
