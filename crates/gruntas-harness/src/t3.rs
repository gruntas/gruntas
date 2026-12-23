//! T3 Code kept on the person's gruntas accounts (T3 Code D12–D18): its own
//! Claude and Codex entries run gruntas launchers, each other Claude Code
//! and Codex account has an entry of its own, and what the person changed in
//! T3 Code stays theirs. One function, `sync`, reads the accounts and T3
//! Code's settings and writes what differs: setup, every account change and
//! the daemon's minute check all call it.
//!
//! T3 Code spawns an entry's binary path directly, as one executable, so a
//! launcher is a script that turns it into `gruntas run … --passthrough`.

use crate::instances::Registry;
use crate::launch::{self, Harness};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What gruntas last wrote, in its home.
const NOTES: &str = "t3.json";

/// A launcher's second line, which tells it from anything else in its
/// directory, and those of the launchers `gruntas t3` wrote.
const MARK: &str = "# Written by gruntas for T3 Code. Edits are overwritten.";
const OLD_MARKS: [&str; 2] =
    ["# Written by gruntas t3 for T3 Code. Rerun it to update, as edits are overwritten.", "# Written by \u{60}gruntas t3\u{60} for T3 Code; rerun it to update. Edits are overwritten."];

/// How long a write is given to be lost to one T3 Code had under way.
const SETTLE: Duration = Duration::from_millis(250);

/// The most of a launcher, and of T3 Code's settings, read: one is under a
/// kilobyte.
const LAUNCHER_CAP: u64 = 4096;
const SETTINGS_CAP: u64 = 16 << 20;

const SAVING: &str = "T3 Code was saving its settings at the same moment. Run it again";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// Write what differs, unless the person removed the integration.
    Check,
    /// The same, and set up again where it was removed.
    Setup,
    /// Say how it stands, writing nothing.
    Look,
    /// Put T3 Code back as it was, and stay out of it until `Setup`.
    Remove,
}

/// How T3 Code stands after a `sync`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The entries that run through gruntas.
    pub accounts: usize,
    /// Whether something differed: written, or for `Look`, still to write.
    pub changed: bool,
    /// The entries left as the person has them, by name.
    pub left: Vec<String>,
    /// The settings file, when it is not one gruntas can read.
    pub unreadable: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Notes {
    /// The person removed the integration (`gruntas setup remove`).
    removed: bool,
    /// The gruntas the launchers run.
    gruntas: PathBuf,
    /// By entry id. One T3 Code no longer has is one the person deleted.
    entries: BTreeMap<String, Note>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Note {
    account: String,
    /// The name and home path last written.
    name: String,
    home: String,
    /// For T3 Code's own entry: the binary path it had, and whether the file
    /// had no such entry.
    was: String,
    made: bool,
}

struct Account {
    harness: Harness,
    /// What `--account` takes, and the entry's name.
    short: String,
    name: String,
    /// The config home to write; empty for the harness's own.
    home: String,
    /// The home path `gruntas t3` gave to copy.
    told: String,
}

/// T3 Code brought in line with the accounts `load` reads, or for `Look`
/// only compared. None without T3 Code. Blocking: file reads and writes.
pub fn sync(env: &dyn Fn(&str) -> String, load: &dyn Fn() -> Result<Registry, String>, act: Act) -> Result<Option<Report>, String> {
    let user = PathBuf::from(env("HOME"));
    let data = user.join(".t3/userdata");
    if !user.is_absolute() || !data.is_dir() {
        // Remembered without T3 Code too: one installed later follows the
        // last of `setup` and `setup remove`.
        if let (Act::Setup | Act::Remove, Ok(home)) = (act, gruntas_api::home::dir(env)) {
            let path = home.join(NOTES);
            if notes(&path).is_ok_and(|n| n.removed != (act == Act::Remove)) {
                let _ = put(&path, format!("{:#}\n", json!(Notes { removed: act == Act::Remove, ..Notes::default() })).as_bytes(), 0o600);
            }
        }
        return Ok(None);
    }
    let home = gruntas_api::home::dir(env).map_err(|e| e.to_string())?;
    let said = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    // One at a time, the accounts read inside: an older reading of them
    // never undoes a newer one's work. Never waited on for long: a check
    // that finds another under way leaves it to the next.
    let lock = home.join("t3.lock");
    let _held = match act {
        Act::Look => None,
        _ => match hold(&lock).map_err(|e| said(&lock, e))? {
            Some(held) => Some(held),
            None if act == Act::Check => return Ok(None),
            None => return Err("another gruntas is changing T3 Code's settings. Run it again".into()),
        },
    };
    let noted = notes(&home.join(NOTES))?;
    if noted.removed && act == Act::Check {
        return Ok(Some(Report::default()));
    }
    let file = data.join("settings.json");
    // Written where a link leads, never over the link, nor over one that
    // leads nowhere.
    let file = match file.canonicalize() {
        Ok(real) => real,
        Err(_) if file.is_symlink() => return Err(format!("{} is a link to nothing, so it was left alone", file.display())),
        Err(_) => file,
    };
    let raw = read(&file, SETTINGS_CAP).map_err(|e| said(&file, e))?;
    let before = raw.as_deref().map_or(Some(Map::new()), |r| serde_json::from_slice(r).ok());
    let Some(before) = before.filter(|s| s.get("providerInstances").is_none_or(Value::is_object)) else {
        return Ok(Some(Report { unreadable: Some(file), ..Report::default() }));
    };

    let registry = load()?;
    let dir = launch::plugin_dir(env).and_then(|p| launch::t3_launchers(&p)).ok_or("there is no home directory to keep T3 Code's launchers in")?;
    if std::fs::symlink_metadata(&dir).is_ok_and(|m| !m.is_dir()) {
        return Err(format!("{} is not a directory, so T3 Code's launchers can't be kept there", dir.display()));
    }
    let mut t3 = T3 { accounts: accounts(&registry, &user), registry: &registry, dirs: [dir, home.join("t3")], notes: noted.clone(), left: Vec::new() };
    let mut settings = before.clone();
    let mut entries = match before.get("providerInstances") {
        Some(Value::Object(e)) => e.clone(),
        _ => Map::new(),
    };
    let had = entries.clone();
    let legacy = before.get("providers").cloned().unwrap_or_default();
    let mut scripts = BTreeMap::new();
    let mut accounts = 0;
    if act == Act::Remove {
        t3.restore(&mut entries, &legacy);
        t3.notes = Notes { removed: true, ..Notes::default() };
    } else {
        t3.notes.removed = false;
        t3.notes.gruntas = gruntas(env, &noted.gruntas)?;
        t3.own(&mut entries, &legacy);
        let run = t3.follow(&mut entries);
        t3.add(&mut entries, &run);
        accounts = t3.running(&entries).count();
        scripts = t3.running(&entries).map(|a| (t3.launcher(a), script(&t3.notes.gruntas, env, &home, &user, a))).collect();
    }
    if entries != had {
        settings.insert("providerInstances".into(), Value::Object(entries.clone()));
    }
    // Anything else at a launcher's path, a FIFO or a link, is stale too,
    // and replaced by the rename.
    let current = |p: &Path, s: &str| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o7777 == 0o700) && read(p, LAUNCHER_CAP).is_ok_and(|had| had.as_deref() == Some(s.as_bytes()));
    let stale: Vec<_> = scripts.iter().filter(|(p, s)| !current(p, s)).collect();
    let report = Report { accounts, changed: settings != before || !stale.is_empty() || noted.removed && act != Act::Remove, left: t3.left, unreadable: None };
    if act == Act::Look {
        return Ok(Some(report));
    }
    for (path, script) in stale {
        put(path, script.as_bytes(), 0o700).map_err(|e| said(path, e))?;
    }
    if settings != before {
        let text = format!("{:#}\n", Value::Object(settings)).into_bytes();
        let mode = std::fs::metadata(&file).map_or(0o600, |m| m.permissions().mode() & 0o777);
        // A save T3 Code made since the read is the person's: kept, and the
        // next check works from it.
        if read(&file, SETTINGS_CAP).map_err(|e| said(&file, e))? != raw {
            return Err(SAVING.into());
        }
        put(&file, &text, mode).map_err(|e| said(&file, e))?;
        // T3 Code may have been saving what it read before this. What it
        // undid was not the person's doing, so it is not remembered as
        // written, and the next check does it again. Its own formatting of
        // what gruntas wrote is no undoing.
        std::thread::sleep(SETTLE);
        let now = read(&file, SETTINGS_CAP).map_err(|e| said(&file, e))?;
        if !now.and_then(|b| serde_json::from_slice::<Value>(&b).ok()).is_some_and(|v| v["providerInstances"] == Value::Object(entries.clone())) {
            return Err(SAVING.into());
        }
    }
    if t3.notes != noted {
        let path = home.join(NOTES);
        put(&path, format!("{:#}\n", json!(t3.notes)).as_bytes(), 0o600).map_err(|e| said(&path, e))?;
    }
    let used: BTreeSet<PathBuf> = entries.values().map(|e| PathBuf::from(path_of(e))).collect();
    t3.dirs.iter().for_each(|d| sweep(d, &used));
    Ok(Some(report))
}

struct T3<'a> {
    registry: &'a Registry,
    /// By instance name, `claude:work`.
    accounts: BTreeMap<String, Account>,
    /// Where the launchers are, and where `gruntas t3` wrote them.
    dirs: [PathBuf; 2],
    notes: Notes,
    left: Vec<String>,
}

impl T3<'_> {
    /// T3 Code's own entries, taken over the first time they are seen unless
    /// they run a binary of the person's.
    fn own(&mut self, entries: &mut Map<String, Value>, legacy: &Value) {
        for h in [Harness::Claude, Harness::Codex] {
            let id = driver(h);
            if self.notes.entries.contains_key(id) {
                continue;
            }
            let made = !entries.contains_key(id);
            let mut entry = entries.get(id).cloned().unwrap_or_else(|| fresh(h, legacy));
            if entry["driver"] != id {
                continue;
            }
            // T3 Code reads the older map for an entry with no config.
            if entry.get("config").is_none() {
                entry["config"] = fresh(h, legacy)["config"].take();
            }
            let path = path_of(&entry).to_string();
            let launcher = self.is_launcher(&path);
            if !entry["config"].is_object() || !(launcher || path.trim().is_empty() || path == h.name()) {
                self.left.push(format!("{}, which runs a binary of yours", label(id, &entry)));
                continue;
            }
            // The account plain `claude` uses, whichever launcher it ran.
            let Some(account) = self.accounts.get(h.name()) else { continue };
            entry["config"]["binaryPath"] = json!(self.launcher(account));
            entries.insert(id.into(), entry);
            self.notes.entries.insert(id.into(), Note { account: h.name().into(), was: if launcher { String::new() } else { path }, made, ..Note::default() });
        }
    }

    /// Every entry that runs a launcher follows its account, or goes with
    /// it. The accounts that have an entry, or had one the person deleted or
    /// pointed elsewhere.
    fn follow(&mut self, entries: &mut Map<String, Value>) -> BTreeSet<String> {
        let ids: BTreeSet<String> = entries.keys().chain(self.notes.entries.keys()).cloned().collect();
        let mut run = BTreeSet::new();
        for id in ids {
            let mut note = self.notes.entries.get(&id).cloned();
            let own = [Harness::Claude, Harness::Codex].into_iter().find(|h| driver(*h) == id);
            let path = entries.get(&id).map(|e| path_of(e).to_string());
            let launcher = path.as_deref().is_some_and(|p| self.is_launcher(p));
            let name = note.as_ref().map(|n| self.registry.current(&n.account)).or_else(|| self.account_at(path.as_deref()?));
            // T3 Code's own entry outlives its account.
            let name = name.filter(|n| self.accounts.contains_key(n)).or_else(|| own.filter(|_| note.is_some()).map(|h| h.name().into()));
            let Some(name) = name else {
                if self.notes.entries.remove(&id).is_some() && launcher {
                    entries.shift_remove(&id);
                }
                continue;
            };
            let account = &self.accounts[&name];
            if !launcher {
                if note.is_some() {
                    let who = entries.get(&id).map_or_else(|| own.map_or(account.name.clone(), |h| title(h).into()), |e| label(&id, e));
                    self.left.push(format!("{who}, which you {} in T3 Code", if path.is_some() { "changed" } else { "removed" }));
                    run.insert(name);
                }
                continue;
            }
            let launcher = self.launcher(account);
            let entry = &mut entries[&id];
            // Left as it is, but still the account's entry: none is added.
            if entry["driver"] != driver(account.harness) || !entry["config"].is_object() {
                run.insert(name);
                continue;
            }
            // One added by hand has the name and home `gruntas t3` said, or
            // none.
            let said = |now: &Value, told: String| if now.is_null() { String::new() } else { told };
            let note = note.get_or_insert_with(|| Note {
                name: said(&entry["displayName"], format!("{} · {}", title(account.harness), account.name)),
                home: said(&entry["config"]["homePath"], account.told.clone()),
                ..Note::default()
            });
            entry["config"]["binaryPath"] = json!(launcher);
            if own.is_none() {
                follow_field(entry, "displayName", &mut note.name, &account.name);
                follow_field(&mut entry["config"], "homePath", &mut note.home, &account.home);
            }
            note.account = name.clone();
            self.notes.entries.insert(id, note.clone());
            run.insert(name);
        }
        run
    }

    /// An entry for each account that has none, but the harnesses' own.
    fn add(&mut self, entries: &mut Map<String, Value>, run: &BTreeSet<String>) {
        for (name, a) in self.accounts.iter().filter(|(n, a)| *n != a.harness.name() && !run.contains(*n)) {
            let plain: String = a.short.chars().take(40).map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
            let base = format!("{}_{plain}", a.harness.name());
            let taken = |id: &String| entries.contains_key(id) || self.notes.entries.contains_key(id);
            let id = std::iter::once(base.clone()).chain((2..).map(|n| format!("{base}_{n}"))).find(|id| !taken(id)).unwrap_or(base);
            let mut entry = json!({ "driver": driver(a.harness), "displayName": a.name, "config": { "binaryPath": self.launcher(a) } });
            if !a.home.is_empty() {
                entry["config"]["homePath"] = json!(a.home);
            }
            entries.insert(id.clone(), entry);
            self.notes.entries.insert(id, Note { account: name.clone(), name: a.name.clone(), home: a.home.clone(), ..Note::default() });
        }
    }

    /// T3 Code's own entries as they were, and every other entry that runs a
    /// launcher gone.
    fn restore(&self, entries: &mut Map<String, Value>, legacy: &Value) {
        for h in [Harness::Claude, Harness::Codex] {
            let id = driver(h);
            let Some(entry) = entries.get_mut(id).filter(|e| self.is_launcher(path_of(e))) else { continue };
            let note = self.notes.entries.get(id).cloned().unwrap_or_default();
            if let Some(config) = entry["config"].as_object_mut() {
                config.shift_remove("binaryPath");
                if !note.was.is_empty() {
                    config.insert("binaryPath".into(), json!(note.was));
                }
            }
            if note.made && *entry == fresh(h, legacy) {
                entries.shift_remove(id);
            }
        }
        entries.retain(|_, e| !self.is_launcher(path_of(e)));
    }

    /// The account each entry that runs a launcher is on.
    fn running<'e>(&'e self, entries: &'e Map<String, Value>) -> impl Iterator<Item = &'e Account> {
        entries.values().filter_map(|e| self.accounts.get(&self.account_at(path_of(e))?))
    }

    fn launcher(&self, a: &Account) -> PathBuf {
        // Never named `claude` or `codex`: with its directory on the PATH,
        // it would start itself for the plain harness.
        self.dirs[0].join(format!("{}-{}.sh", a.harness.name(), a.short))
    }

    fn is_launcher(&self, path: &str) -> bool {
        self.dirs.iter().any(|d| Path::new(path).parent() == Some(d))
    }

    /// The account whose launcher `path` is, renamed since or not.
    fn account_at(&self, path: &str) -> Option<String> {
        let path = Path::new(path);
        let names = self.accounts.keys().chain(self.registry.renamed.keys());
        names.map(|n| (n, self.registry.current(n))).filter(|(_, now)| self.accounts.contains_key(now)).find_map(|(n, now)| {
            let harness = self.accounts[&now].harness.name();
            let short = n.strip_prefix(harness)?.strip_prefix(':').unwrap_or(harness);
            let ours = [self.dirs[0].join(format!("{harness}-{short}.sh")), self.dirs[1].join(n.replace(':', "-"))];
            ours.iter().any(|p| p == path).then_some(now)
        })
    }
}

/// The accounts plain `claude` and `codex` use, connected or not, and each
/// other connected one `gruntas run --account` reaches: not one it would
/// read as another (`claude:auto`), nor one no file could be named after.
fn accounts(registry: &Registry, user: &Path) -> BTreeMap<String, Account> {
    let mut out = BTreeMap::new();
    for harness in [Harness::Claude, Harness::Codex] {
        let own = harness.name().to_string();
        for name in registry.configured.iter().chain([&own]) {
            let Some(backend) = launch::account(registry, harness, name).ok().and_then(|i| i.backend.as_ref()) else { continue };
            let short = name.split_once(':').map_or(name.as_str(), |(_, rest)| rest);
            let reached = launch::Account::parse(harness, short).ok().and_then(|a| a.instance(harness));
            if reached.as_ref() != Some(name) || short.chars().any(|c| c == '/' || c.is_control()) {
                continue;
            }
            // Given `~/.claude` as a config home, Claude Code looks for its
            // login elsewhere.
            let home = backend.config_dir.as_ref().filter(|d| *name != own && !same_path(d, &user.join(".claude")));
            let text = |p: Option<&PathBuf>| p.map(|p| p.display().to_string()).unwrap_or_default();
            let called = if *name == own { "default" } else { short };
            out.insert(name.clone(), Account { harness, short: short.into(), name: called.into(), home: text(home), told: text(backend.home.as_ref()) });
        }
    }
    out
}

/// Whether `a` and `b` are one directory, however spelled.
fn same_path(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| gruntas_api::home::lexical(p));
    real(a) == real(b)
}

/// T3 Code's driver for `h`, which is also the id of its own entry.
fn driver(h: Harness) -> &'static str {
    match h {
        Harness::Claude => "claudeAgent",
        Harness::Codex => "codex",
    }
}

fn title(h: Harness) -> &'static str {
    match h {
        Harness::Claude => "Claude",
        Harness::Codex => "Codex",
    }
}

fn label(id: &str, entry: &Value) -> String {
    let own = [Harness::Claude, Harness::Codex].into_iter().find(|h| driver(*h) == id);
    entry["displayName"].as_str().unwrap_or(own.map_or(id, |h| title(h))).to_string()
}

/// T3 Code's own entry where its file has none, as it makes one itself:
/// from the older `providers` map, else its defaults.
fn fresh(h: Harness, legacy: &Value) -> Value {
    let mut config = legacy[driver(h)].as_object().cloned().unwrap_or_default();
    let mut entry = json!({ "driver": driver(h) });
    if let Some(enabled) = config.shift_remove("enabled") {
        entry["enabled"] = enabled;
    }
    entry["config"] = Value::Object(config);
    entry
}

/// The binary an entry runs; T3 Code takes one beside `config` too.
fn path_of(entry: &Value) -> &str {
    entry["config"]["binaryPath"].as_str().or(entry["binaryPath"].as_str()).unwrap_or_default()
}

/// `key` moved on to `want` while it is what gruntas last wrote; one the
/// person changed is left as it is.
fn follow_field(at: &mut Value, key: &str, wrote: &mut String, want: &str) {
    let now = at[key].as_str().unwrap_or_default();
    if now != wrote && now != want {
        return;
    }
    if now != want {
        at[key] = json!(want);
    }
    *wrote = want.into();
}

/// The gruntas a launcher runs, by an absolute path, since T3 Code may
/// spawn it with a PATH that has none: the one on this PATH when that is
/// this binary (a package manager's link, which an upgrade keeps pointing at
/// the new version), else the one `noted` before while it still is, else
/// this binary's own path. Never one in the runtime directory: the link
/// passthrough puts first on a session's PATH is there, so any gruntas the
/// session starts, the server included, finds it; it goes at logout, and a
/// launcher naming it would run the plain harness from then on.
fn gruntas(env: &dyn Fn(&str) -> String, noted: &Path) -> Result<PathBuf, String> {
    let own = crate::daemon::own_exe().map_err(|e| format!("this gruntas's own path cannot be read: {e}"))?;
    let real = own.canonicalize().ok();
    // A directory, however spelled (macOS's /var is /private/var).
    let runtime = crate::slots::runtime_dir(env);
    let runtime_real = runtime.canonicalize().ok();
    let lasting = |dir: &Path| !dir.starts_with(&runtime) && !dir.canonicalize().ok().zip(runtime_real.as_ref()).is_some_and(|(d, r)| d.starts_with(r));
    let searched = env("PATH");
    let searched: Vec<&str> = searched.split(':').filter(|d| lasting(Path::new(d))).collect();
    let on_path = crate::instances::find_binary("gruntas", &searched.join(":"));
    let same = |p: &PathBuf| p.is_absolute() && real.is_some() && p.parent().is_some_and(lasting) && p.canonicalize().ok() == real;
    // Started by that link, where the system names a binary as it was run.
    let own = match own.parent().is_some_and(lasting) {
        true => own,
        false => real.clone().unwrap_or(own),
    };
    Ok(on_path.filter(same).or_else(|| Some(noted.to_path_buf()).filter(same)).unwrap_or(own))
}

/// A launcher: `a` through gruntas, or where gruntas is gone, the plain
/// harness (D15), on the home T3 Code gives it either way.
fn script(gruntas: &Path, env: &dyn Fn(&str) -> String, home: &Path, user: &Path, a: &Account) -> String {
    let quote = crate::worktree::manage::quote;
    let (gruntas, harness) = (quote(gruntas), a.harness.name());
    // T3 Code's environment is not the shell's that set it.
    let at = if env("GRUNTAS_HOME").is_empty() || home == user.join(".gruntas") { String::new() } else { format!("env GRUNTAS_HOME={} ", quote(home)) };
    format!("#!/bin/sh\n{MARK}\n[ -x {gruntas} ] && exec {at}{gruntas} run {harness} --account {} --passthrough -- \"$@\"\nexec {harness} \"$@\"\n", quote(Path::new(&a.short)))
}

/// What gruntas last wrote; none yet when there is no file. One it can't
/// read is an error, never taken for none: what the person deleted would be
/// put back.
fn notes(path: &Path) -> Result<Notes, String> {
    match read(path, LAUNCHER_CAP * 256) {
        Ok(Some(b)) => serde_json::from_slice(&b).map_err(|e| format!("{} can't be read ({e}). Delete it and run gruntas setup", path.display())),
        Ok(None) => Ok(Notes::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// `lock` held, or None while another holds it a couple of seconds on. A
/// FIFO or a link there fails at once rather than blocking the open.
fn hold(lock: &Path) -> std::io::Result<Option<std::fs::File>> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().write(true).create(true).truncate(false).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(lock)?;
    for _ in 0..20 {
        match f.try_lock() {
            Ok(()) => return Ok(Some(f)),
            Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(100)),
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
    Ok(None)
}

/// A regular file's bytes, None when there is none. Anything else there, a
/// FIFO, a device or a link, is an error, opened without blocking or
/// following, and so is one over `cap` bytes.
fn read(path: &Path, cap: u64) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let f = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !f.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut out = Vec::new();
    f.take(cap + 1).read_to_end(&mut out)?;
    if out.len() as u64 > cap {
        return Err(std::io::Error::other(format!("over {cap} bytes")));
    }
    Ok(Some(out))
}

/// `bytes` at `path`, by rename from a file beside it.
fn put(path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let dir = path.parent().unwrap_or(Path::new("/"));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let tmp = dir.join(format!(".gruntas-t3.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let written = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp).and_then(|mut f| {
        f.write_all(bytes)?;
        // The umask may have narrowed it.
        f.set_permissions(std::fs::Permissions::from_mode(mode))?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    });
    written.inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Removes the launchers in `dir` that no entry runs, and `dir` once empty.
/// One that stays harms nothing.
/// Only regular files, in a directory that is no link.
fn sweep(dir: &Path, used: &BTreeSet<PathBuf>) {
    if !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        return;
    }
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file()));
    for path in files.map(|e| e.path()).filter(|p| !used.contains(p)) {
        let text = read(&path, LAUNCHER_CAP).ok().flatten().map(|b| String::from_utf8_lossy(&b).into_owned());
        let ours = text.is_some_and(|s| s.lines().nth(1).is_some_and(|l| l == MARK || OLD_MARKS.contains(&l)));
        if ours {
            let _ = std::fs::remove_file(&path);
        }
    }
    let _ = std::fs::remove_dir(dir);
}
