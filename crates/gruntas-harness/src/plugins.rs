//! The gruntas plugin in each harness on this machine (D1, R-ONB-6,
//! R-ONB-7, R-ONB-23, and auto-upgrade's R-AUP-16 and D11): the harnesses,
//! the commands each one's own CLI takes for the plugin, and the directory
//! gruntas keeps the plugin bundles in. A harness's files are never edited
//! by gruntas, and every call to its CLI is under a timeout and the whole
//! step under one budget.
//!
//! A release build takes the plugins from its own signed release: the
//! release's plugin archive (covered by its checksums.txt) is unpacked into
//! `<gruntas home>/plugins/current`, and each harness's gruntas source points
//! at a stable path in it, a local marketplace for Claude Code and Codex and
//! a local package for pi. Nothing then fetches the plugin from GitHub or
//! npm. A source build has no signed release, so it keeps the GitHub
//! marketplace and the npm package (`Source::Remote`).
//!
//! The binaries' swap and a rollback move the plugins with them: `place`
//! puts a kept bundle archive into the managed directory (and can be undone
//! while the swap can still fail), and `refresh` then runs each harness's
//! own update command against the local source.

use gruntas_api::autoupgrade::release;
use gruntas_api::autoupgrade::seams::Seams;
use gruntas_api::autoupgrade::state::{self, Kept};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long a plugin list may take, and an add, update or removal (which
/// may fetch a marketplace or an npm package).
pub const LIST_TIMEOUT: Duration = Duration::from_secs(15);
pub const CHANGE_TIMEOUT: Duration = Duration::from_secs(60);
/// The whole plugin step, every harness together: setup off a terminal
/// waits on nothing longer than 90 seconds (D10).
pub const STEP_BUDGET: Duration = Duration::from_secs(75);

/// The plugin as Claude Code and Codex name it: plugin `gruntas` of the
/// marketplace `gruntas`, whichever source the marketplace has.
const PLUGIN: &str = "gruntas@gruntas";
const MARKETPLACE: &str = "gruntas";
/// The GitHub marketplace and the npm package a source build takes.
const GITHUB: &str = "gruntas/gruntas";
const NPM: &str = "npm:@gruntas/pi";

/// The managed directory's name in gruntas's home, and the bundles in
/// place in it.
const DIR: &str = "plugins";
const CURRENT: &str = "current";
/// What is in place, beside the bundles: the release's version and the
/// archive's SHA-256.
const PLACED: &str = ".bundle.json";
/// The most an unpacked bundle archive may hold: the plugins are a few
/// megabytes, and the archive is signed, so this only stops a mistake.
const MOST: u64 = 256 << 20;

/// Where a harness takes the plugin from.
#[derive(Clone, Copy, Debug)]
pub enum Source<'a> {
    /// The GitHub marketplace and the npm package: a source build's, which
    /// has no signed release to take them from.
    Remote,
    /// The bundles in this gruntas home's managed directory (R-AUP-16).
    Local(&'a Path),
}

/// One harness, and its bundle's directory in the managed directory.
pub struct Harness {
    /// The binary on the `PATH`, and the name setup's lines use.
    pub bin: &'static str,
    pub name: &'static str,
    /// Its bundle in the release's plugin archive and in the managed
    /// directory (`PluginBundles::named`).
    bundle: &'static str,
    /// What setup says once the plugin is added.
    pub added: &'static str,
}

/// The harnesses, with the commands each one's CLI takes for the plugin
/// (pinned from each CLI's `--help`, and tried against a local source:
/// Claude Code 2.1, Codex 0.175, pi 1.8).
pub const HARNESSES: [Harness; 3] = [
    Harness {
        bin: "claude",
        name: "Claude Code",
        bundle: "claude-code",
        added: "plugin added · new sessions pick it up",
    },
    Harness {
        bin: "codex",
        name: "Codex",
        bundle: "codex",
        added: "plugin added",
    },
    Harness {
        bin: "pi",
        name: "pi",
        bundle: "pi",
        added: "plugin added · new sessions pick it up",
    },
];

/// Where a harness's plugin stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// The harness is not on this machine.
    NoHarness,
    /// It has the plugin, from the source asked about.
    Current,
    /// It has the plugin from the GitHub marketplace or npm, where the
    /// source asked about is the local one: setup and upgrade switch it.
    Remote,
    Missing,
    /// Its list could not be read: neither added nor removed on a guess.
    Unknown,
}

/// What a plugin step runs with.
pub struct Here<'a> {
    /// The environment: `PATH` finds the harnesses, and each runs from `HOME`.
    pub env: &'a dyn Fn(&str) -> String,
    /// Told each command before it runs (the CLI's journey log).
    pub note: &'a dyn Fn(&str),
    /// The variable and config home the commands run against (FL08's
    /// `CLAUDE_CONFIG_DIR` or `CODEX_HOME` for one account's home): none
    /// for the harness's own default.
    pub on: Option<(&'a str, &'a Path)>,
}

/// One command's arguments.
pub type Args = Vec<String>;

fn args(words: &[&str]) -> Args {
    words.iter().map(|w| w.to_string()).collect()
}

impl Harness {
    /// The bundle's stable path in `home`'s managed directory: what this
    /// harness's gruntas source points at. Resolved when it is there, since
    /// a harness may record the path it resolves to.
    pub fn local(&self, home: &Path) -> PathBuf {
        let path = current(home).join(self.bundle);
        path.canonicalize().unwrap_or(path)
    }

    /// The source as the harness's commands name it.
    fn source(&self, from: Source) -> String {
        match from {
            Source::Remote if self.bin == "pi" => NPM.into(),
            Source::Remote => GITHUB.into(),
            Source::Local(home) => self.local(home).display().to_string(),
        }
    }

    fn list(&self) -> Args {
        if self.bin == "pi" {
            args(&["list"])
        } else {
            args(&["plugin", "list"])
        }
    }

    /// The commands that add the plugin from `from`, in order. Codex takes
    /// a local marketplace only where no `gruntas` marketplace of another
    /// source is (one GitHub left, say, its plugin gone), so one is removed
    /// first; there being none is no failure (`tolerated`).
    pub fn add(&self, from: Source) -> Vec<Args> {
        let src = self.source(from);
        match (self.bin, from) {
            ("claude", _) => vec![
                args(&["plugin", "marketplace", "add", &src]),
                args(&["plugin", "install", PLUGIN]),
            ],
            ("codex", Source::Remote) => vec![
                args(&["plugin", "marketplace", "add", &src]),
                args(&["plugin", "add", PLUGIN]),
            ],
            ("codex", Source::Local(_)) => vec![
                args(&["plugin", "marketplace", "remove", MARKETPLACE]),
                args(&["plugin", "marketplace", "add", &src]),
                args(&["plugin", "add", PLUGIN]),
            ],
            _ => vec![args(&["install", &src])],
        }
    }

    /// The commands that update the plugin from `from`. Codex refreshes
    /// only a Git marketplace, and reads a local one as it is: adding the
    /// plugin again is what takes the new copy into its cache.
    pub fn update(&self, from: Source) -> Vec<Args> {
        match (self.bin, from) {
            ("claude", _) => vec![
                args(&["plugin", "marketplace", "update", MARKETPLACE]),
                args(&["plugin", "update", PLUGIN]),
            ],
            ("codex", Source::Remote) => {
                vec![args(&["plugin", "marketplace", "upgrade", MARKETPLACE])]
            }
            ("codex", Source::Local(_)) => vec![args(&["plugin", "add", PLUGIN])],
            _ => vec![args(&["update", &self.source(from)])],
        }
    }

    /// The commands that move a plugin taken from GitHub or npm to the
    /// local source in `home`, keeping it installed: Claude Code points the
    /// marketplace at the new source in place; Codex takes a marketplace
    /// of the same name only once the old one is removed, which leaves the
    /// plugin's own settings (and its being gone already, after a switch
    /// that stopped there, is no failure); pi installs the local package
    /// before the npm one goes, so a failure leaves it with one, and the
    /// next run, finding both, switches again.
    pub fn switch(&self, home: &Path) -> Vec<Args> {
        let local = Source::Local(home);
        let src = self.source(local);
        match self.bin {
            "claude" => [
                vec![args(&["plugin", "marketplace", "add", &src])],
                self.update(local),
            ]
            .concat(),
            "codex" => self.add(local),
            _ => vec![args(&["install", &src]), args(&["remove", NPM])],
        }
    }

    /// The command that removes the plugin as it stands.
    pub fn remove(&self, from: Source, standing: Standing) -> Args {
        match self.bin {
            "claude" => args(&["plugin", "uninstall", PLUGIN]),
            "codex" => args(&["plugin", "remove", PLUGIN]),
            _ if standing == Standing::Remote => args(&["remove", NPM]),
            _ => args(&["remove", &self.source(from)]),
        }
    }

    /// `commands` as a person runs them, joined: each after the one before
    /// it succeeded, or after a `tolerated` one however it ended.
    pub fn by_hand(&self, commands: &[Args]) -> String {
        self.by_hand_with(commands, "")
    }

    /// As `by_hand`, each command after `prefix` (an environment variable
    /// that picks the harness's home, say).
    pub fn by_hand_with(&self, commands: &[Args], prefix: &str) -> String {
        let mut said = String::new();
        for (i, a) in commands.iter().enumerate() {
            if i > 0 {
                said.push_str(if tolerated(&commands[i - 1]) {
                    "; "
                } else {
                    " && "
                });
            }
            said.push_str(&format!("{prefix}{} {}", self.bin, a.join(" ")));
        }
        said
    }

    /// The harness's binary on this machine's `PATH`.
    pub fn found(&self, env: &dyn Fn(&str) -> String) -> Option<PathBuf> {
        let path = env("PATH");
        std::env::split_paths(&path)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(self.bin))
            .find(|p| executable(p))
    }

    /// Whether the harness's own plugin list holds the gruntas plugin, and
    /// from where.
    pub fn standing(&self, here: &Here, from: Source, timeout: Duration) -> Standing {
        let Some(bin) = self.found(here.env) else {
            return Standing::NoHarness;
        };
        match run(here, &bin, self.bin, &self.list(), timeout) {
            Ok(out) => self.read_list(&out, from),
            Err(_) => Standing::Unknown,
        }
    }

    /// What a plugin list says. Claude Code says which folder a local
    /// marketplace's plugin is read from, Codex lists the marketplace's
    /// root beside the plugin, and pi lists a local package by its path.
    fn read_list(&self, out: &str, from: Source) -> Standing {
        let local = match from {
            Source::Local(home) => Some(self.local(home).display().to_string()),
            Source::Remote => None,
        };
        let has_local = local.as_deref().is_some_and(|p| mentions(out, p));
        let installed = listed(out, if self.bin == "pi" { NPM } else { PLUGIN });
        match from {
            Source::Remote if installed => Standing::Current,
            // pi lists a local package by its path, and the npm one by name:
            // both there is a switch that stopped halfway.
            Source::Local(_) if self.bin == "pi" && installed => Standing::Remote,
            Source::Local(_) if self.bin == "pi" && has_local => Standing::Current,
            Source::Local(_) if installed && !has_local => Standing::Remote,
            Source::Local(_) if installed => Standing::Current,
            _ => Standing::Missing,
        }
    }
}

#[cfg(unix)]
fn executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(p: &Path) -> bool {
    p.is_file()
}

/// Whether a plugin list names `id` as installed: a line with `id` as a
/// word of its own, and not marked `not installed` (Codex lists what its
/// marketplaces offer beside what is installed).
pub fn listed(out: &str, id: &str) -> bool {
    out.lines()
        .filter(|l| !l.contains("not installed"))
        .any(|l| {
            l.split_whitespace().any(|w| {
                w.trim_matches(|c: char| !(c.is_alphanumeric() || "@:/-_.".contains(c))) == id
            })
        })
}

/// Whether a plugin list names the path `path`, whole, on a line not
/// marked `not installed`: not as the start of a longer path. A path may
/// hold spaces, so it is not looked for as a word.
fn mentions(out: &str, path: &str) -> bool {
    let ends = |c: Option<char>| c.is_none_or(|c| c.is_whitespace() || "()\"',".contains(c));
    out.lines()
        .filter(|l| !l.contains("not installed"))
        .any(|l| {
            l.match_indices(path).any(|(at, _)| {
                ends(l[..at].chars().next_back()) && ends(l[at + path.len()..].chars().next())
            })
        })
}

/// Whether a command's failure leaves the step going on: removing Codex's
/// `gruntas` marketplace on the way to adding the local one, when there is
/// none to remove.
fn tolerated(a: &Args) -> bool {
    a.iter()
        .map(String::as_str)
        .eq(["plugin", "marketplace", "remove", MARKETPLACE])
}

/// The words `run` fails with when the CLI ran out of time.
pub const NO_ANSWER: &str = "did not answer within";
pub const OUT_OF_TIME: &str = "gruntas ran out of time for it";

/// `bin args…` from the home directory (so a project's own plugin settings
/// are not taken for the person's), with no stdin, and killed with every
/// process it started at `timeout`: its stdout, or why it failed, in a few
/// words.
pub fn run(
    here: &Here,
    bin: &Path,
    name: &str,
    args: &[String],
    timeout: Duration,
) -> Result<String, String> {
    (here.note)(&format!("{name} {}", args.join(" ")));
    let home = (here.env)("HOME");
    let mut c = Command::new(bin);
    c.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // An exported token never reaches a plugin command.
    crate::claude::shared_login::clear(&mut c);
    if let Some((var, dir)) = here.on {
        c.env(var, dir);
    }
    if !home.is_empty() && Path::new(&home).is_dir() {
        c.current_dir(&home);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    let mut child = c
        .spawn()
        .map_err(|e| format!("could not run {name}: {e}"))?;
    // Read on threads of their own, and given up on after the deadline: a
    // process the CLI leaves behind may hold the pipes open.
    let drain = |mut r: Box<dyn std::io::Read + Send>| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut s = Vec::new();
            let _ = r.read_to_end(&mut s);
            let _ = tx.send(String::from_utf8_lossy(&s).into_owned());
        });
        rx
    };
    let out = drain(Box::new(child.stdout.take().expect("piped")));
    let err = drain(Box::new(child.stderr.take().expect("piped")));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            Ok(None) => {
                // Not yet reaped, so the group is still the child's own: an
                // npm or git it started goes with it.
                kill_group(&child);
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{name} {NO_ANSWER} {}s", timeout.as_secs()));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("could not wait for {name}: {e}"));
            }
        }
    };
    // Output that never ends (a process left holding the pipe) is no answer:
    // an empty list read from it would be taken for a missing plugin.
    let collect = |rx: std::sync::mpsc::Receiver<String>| {
        rx.recv_timeout(
            deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_secs(1)),
        )
    };
    let (Ok(out), Ok(err)) = (collect(out), collect(err)) else {
        // What it left holding the pipe is still in its group, so the group
        // id cannot have been reused.
        kill_group(&child);
        return Err(format!("{name}'s output did not end"));
    };
    if status.success() {
        return Ok(out);
    }
    let said = err
        .lines()
        .chain(out.lines())
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("")
        .chars()
        .take(200)
        .collect::<String>();
    Err(match (said.is_empty(), status.code()) {
        (false, _) => said,
        (true, Some(code)) => format!("{name} exited with {code}"),
        (true, None) => format!("{name} was stopped by a signal"),
    })
}

/// Codex runs a hook only once it is trusted, by its hash. After gruntas
/// installs or updates its plugin in a Codex home (R-T3-17), the hooks
/// `hooks/list` reports for `gruntas@gruntas`, by plugin id and nothing
/// else, are trusted through Codex's own config write, as the paste guard's
/// is (`codex::Proc::trust_paste_guard`). A hook that is trusted, managed
/// or disabled is left as it is: a disabled one stays disabled. A Codex
/// that lists none of them enabled has approved nothing, and says why.
pub fn trust_codex_hooks(here: &Here, bin: &Path, timeout: Duration) -> Result<(), String> {
    use std::io::{BufRead as _, Write as _};
    let mut c = Command::new(bin);
    c.args(["app-server", "--listen", "stdio://"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::claude::shared_login::clear(&mut c);
    if let Some((var, dir)) = here.on {
        c.env(var, dir);
    }
    let home = (here.env)("HOME");
    if !home.is_empty() && Path::new(&home).is_dir() {
        c.current_dir(&home);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    let mut child = c.spawn().map_err(|e| format!("could not run codex: {e}"))?;
    let mut stdin = child.stdin.take().expect("piped");
    let out = std::io::BufReader::new(child.stdout.take().expect("piped"));
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in out.lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + timeout;
    let mut next = 0;
    let mut call = |method: &str, params: serde_json::Value| -> Result<serde_json::Value, String> {
        next += 1;
        writeln!(
            stdin,
            "{}",
            serde_json::json!({"id": next, "method": method, "params": params})
        )
        .map_err(|e| format!("codex app-server closed: {e}"))?;
        loop {
            let line = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| format!("codex app-server did not answer {method}"))?;
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            if v["id"] == next && v.get("method").is_none() {
                let result = v
                    .get("result")
                    .cloned()
                    .ok_or_else(|| format!("codex app-server refused {method}"))?;
                if method == "initialize" {
                    writeln!(stdin, r#"{{"method":"initialized"}}"#).map_err(|e| e.to_string())?;
                }
                return Ok(result);
            }
        }
    };
    let done = (|| {
        call(
            "initialize",
            crate::codex::initialize_params(env!("CARGO_PKG_VERSION")),
        )?;
        let list = call(
            "hooks/list",
            serde_json::json!({ "cwds": [if home.is_empty() { "." } else { &home }] }),
        )?;
        let state = own_hooks_to_trust(&list).ok_or("codex listed no gruntas hook to run")?;
        if state.is_empty() {
            return Ok(());
        }
        call("config/value/write", serde_json::json!({"keyPath": "hooks.state", "mergeStrategy": "upsert", "value": state})).map(drop)
    })();
    kill_group(&child);
    let _ = child.kill();
    let _ = child.wait();
    done
}

/// The `hooks.state` entries that trust the enabled hooks `hooks/list`
/// reports as the gruntas plugin's, by id, not yet trusted at their current
/// hash; `None` when it reports none of them enabled.
fn own_hooks_to_trust(
    list: &serde_json::Value,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let hooks = list["data"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|d| d["hooks"].as_array().into_iter().flatten());
    let ours: Vec<_> = hooks
        .filter(|h| h["source"] == "plugin" && h["pluginId"] == PLUGIN && h["enabled"] == true)
        .collect();
    (!ours.is_empty()).then(|| {
        ours.into_iter()
            .filter(|h| !matches!(h["trustStatus"].as_str(), Some("trusted" | "managed")))
            .filter_map(|h| {
                Some((
                    h["key"].as_str()?.to_string(),
                    serde_json::json!({ "trusted_hash": h["currentHash"].as_str()? }),
                ))
            })
            .collect()
    })
}

/// SIGKILL to the child's process group (its own, from `process_group(0)`).
fn kill_group(child: &std::process::Child) {
    #[cfg(unix)]
    // SAFETY: kill has no memory preconditions; the group is the child's own.
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = child;
}

/// One deadline for a whole step over the harnesses (D10): each command
/// gets what is left, up to its own cap, and none starts with too little
/// left to finish.
pub struct Budget(Instant);

impl Default for Budget {
    fn default() -> Budget {
        Budget(Instant::now() + STEP_BUDGET)
    }
}

impl Budget {
    pub fn left(&self, cap: Duration) -> Option<Duration> {
        Some(self.0.saturating_duration_since(Instant::now()).min(cap))
            .filter(|d| *d >= Duration::from_secs(5))
    }

    /// `commands` run in order within the budget, stopping at the first
    /// that fails, but for one whose failure is `tolerated` and which did
    /// answer: the one that failed and why.
    pub fn run_all<'c>(
        &self,
        here: &Here,
        bin: &Path,
        name: &str,
        commands: &'c [Args],
    ) -> Result<(), (&'c Args, String)> {
        for a in commands {
            match self.left(CHANGE_TIMEOUT).map_or_else(
                || Err(OUT_OF_TIME.to_string()),
                |t| run(here, bin, name, a, t),
            ) {
                Ok(_) => {}
                Err(e) if tolerated(a) && !e.contains(NO_ANSWER) && e != OUT_OF_TIME => {}
                Err(e) => return Err((a, e)),
            }
        }
        Ok(())
    }
}

/// The managed directory in gruntas's home.
pub fn dir(home: &Path) -> PathBuf {
    home.join(DIR)
}

/// The bundles in place: the directory every local source is in.
pub fn current(home: &Path) -> PathBuf {
    dir(home).join(CURRENT)
}

/// The release whose bundles are in place in `home`, if any are.
pub fn placed(home: &Path) -> Option<String> {
    let data = std::fs::read(current(home).join(PLACED)).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&data).ok()?;
    v.get("version")?.as_str().map(String::from)
}

/// A bundle put in place, and what was there before it: kept for `undo`
/// until `keep` lets it go. Dropped without either, it is kept.
pub struct Placed {
    home: PathBuf,
    before: Option<PathBuf>,
    /// The managed directory's lock, held until then.
    _lock: std::fs::File,
}

impl Placed {
    /// The bundle stays, and what was there before it is removed.
    pub fn keep(mut self) {
        if let Some(before) = self.before.take() {
            let _ = std::fs::remove_dir_all(before);
        }
    }

    /// What was there before is put back, as when the swap this bundle
    /// went with failed after it was placed.
    pub fn undo(mut self) -> Result<(), String> {
        let now = current(&self.home);
        let failed = |e: std::io::Error| format!("could not undo the plugins' swap: {e}");
        // Taken now, so a failure on the way leaves it aside rather than
        // removed when this is dropped: the bundle placed then stays.
        let before = self.before.take();
        let aside = fresh_dir(&dir(&self.home), ".undone-").map_err(failed)?;
        std::fs::remove_dir(&aside).map_err(failed)?;
        std::fs::rename(&now, &aside).map_err(failed)?;
        if let Some(before) = before
            && let Err(e) = std::fs::rename(&before, &now)
        {
            let _ = std::fs::rename(&aside, &now);
            return Err(failed(e));
        }
        let _ = std::fs::remove_dir_all(aside);
        Ok(())
    }
}

impl Drop for Placed {
    fn drop(&mut self) {
        if let Some(before) = self.before.take() {
            let _ = std::fs::remove_dir_all(before);
        }
    }
}

/// The swap's and the rollback's plugin step (R-AUP-11, R-AUP-13,
/// R-AUP-16): `kept`, the bundle archive of release `version` kept beside
/// the binaries in `bin_dir` (the binary-state record's `staged.plugins`
/// or `confirmed.plugins`), checked against its SHA-256 and put in place in
/// `home`'s managed directory. What was there stays aside until the
/// answer's `keep` (or `undo`, should a binary's swap fail after it). Run
/// `refresh` once the swap is done.
pub fn place(home: &Path, bin_dir: &Path, kept: &Kept, version: &str) -> Result<Placed, String> {
    let path = bin_dir.join(&kept.path);
    let data = read_kept(&path)?;
    if sha256(&data) != kept.sha256 {
        return Err(format!(
            "{} does not match the SHA-256 the binary-state record gives it",
            path.display()
        ));
    }
    place_bytes(home, &data, version)
}

#[cfg(unix)]
impl gruntas_api::autoupgrade::place::Placement for Placed {
    fn keep(self: Box<Self>) {
        Placed::keep(*self)
    }

    fn undo(self: Box<Self>) -> Result<(), String> {
        Placed::undo(*self)
    }
}

/// The plugin step a swap in `gruntas_api::autoupgrade::place` runs, for
/// gruntas home `home`: `place`, with the bundles the record has staged.
#[cfg(unix)]
pub fn swap_step(
    home: &Path,
) -> impl Fn(&Path, &Kept, &str) -> Result<Box<dyn gruntas_api::autoupgrade::place::Placement>, String>
+ '_ {
    move |bin_dir, kept, version| {
        place(home, bin_dir, kept, version)
            .map(|p| Box::new(p) as Box<dyn gruntas_api::autoupgrade::place::Placement>)
    }
}

/// A kept file's bytes: a regular file the user owns, never through a
/// symlink.
fn read_kept(path: &Path) -> Result<Vec<u8>, String> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NOFOLLOW);
    let f = o
        .open(path)
        .map_err(|e| format!("{} could not be opened: {e}", path.display()))?;
    let meta = f
        .metadata()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        // SAFETY: geteuid has no preconditions.
        if meta.uid() != unsafe { libc::geteuid() } {
            return Err(format!("{} is not the user's own", path.display()));
        }
    }
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    let mut data = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(f, MOST), &mut data)
        .map_err(|e| format!("{} could not be read: {e}", path.display()))?;
    Ok(data)
}

/// The bundle archive `data` of release `version` unpacked beside the
/// bundles in place, then swapped in for them by rename.
pub fn place_bytes(home: &Path, data: &[u8], version: &str) -> Result<Placed, String> {
    let root = dir(home);
    let io =
        |e: std::io::Error| format!("the plugins could not be placed in {}: {e}", root.display());
    std::fs::create_dir_all(&root).map_err(io)?;
    let lock = lock(&root)?;
    // Under the lock no other placement is under way, so anything left
    // aside is a crashed one's.
    for e in std::fs::read_dir(&root).map_err(io)?.flatten() {
        if [".new-", ".old-", ".undone-"]
            .iter()
            .any(|p| e.file_name().to_string_lossy().starts_with(p))
        {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    let new = fresh_dir(&root, ".new-").map_err(io)?;
    let placed = (|| {
        unpack(data, &new)?;
        for b in HARNESSES.map(|h| h.bundle) {
            if !new.join(b).is_dir() {
                return Err(format!(
                    "the plugin archive of release v{version} holds no {b}/"
                ));
            }
        }
        let marker = serde_json::json!({ "version": version, "sha256": sha256(data) });
        std::fs::write(new.join(PLACED), format!("{marker:#}\n")).map_err(io)
    })();
    if let Err(e) = placed {
        let _ = std::fs::remove_dir_all(&new);
        return Err(e);
    }
    let now = current(home);
    // Aside first, under a fresh name, then the new one into place: a
    // harness reading the source finds the old bundles or the new ones.
    let before = match std::fs::symlink_metadata(&now) {
        Ok(_) => {
            let aside = match fresh_dir(&root, ".old-") {
                Ok(aside) => aside,
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&new);
                    return Err(io(e));
                }
            };
            let _ = std::fs::remove_dir(&aside);
            if let Err(e) = std::fs::rename(&now, &aside) {
                let _ = std::fs::remove_dir_all(&new);
                return Err(io(e));
            }
            Some(aside)
        }
        Err(_) => None,
    };
    if let Err(e) = std::fs::rename(&new, &now) {
        if let Some(before) = &before {
            let _ = std::fs::rename(before, &now);
        }
        let _ = std::fs::remove_dir_all(&new);
        return Err(io(e));
    }
    Ok(Placed {
        home: home.to_path_buf(),
        before,
        _lock: lock,
    })
}

/// The managed directory's lock, so a swap and a person's `gruntas setup`
/// never place at once; waited for at most as long as the binary-state
/// record's.
fn lock(root: &Path) -> Result<std::fs::File, String> {
    let path = root.join(".lock");
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("{} could not be opened: {e}", path.display()))?;
    let until = Instant::now() + state::LOCK_WAIT;
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(f),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(format!(
                    "another gruntas held {} for {} seconds",
                    path.display(),
                    state::LOCK_WAIT.as_secs()
                ));
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(format!("{} could not be locked: {e}", path.display()));
            }
        }
    }
}

/// A fresh directory in `root`, created exclusively, the owner's alone.
fn fresh_dir(root: &Path, prefix: &str) -> std::io::Result<PathBuf> {
    for attempt in 0..10_000u32 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let path = root.join(format!(
            "{prefix}{}",
            nanos.wrapping_add(attempt.wrapping_mul(7919)) ^ std::process::id()
        ));
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        match b.create(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("could not create a fresh directory"))
}

/// A gzipped tar of directories and regular files into `into`: a link, a
/// device, an absolute path or one that climbs out is refused, and so is
/// more than `MOST` bytes.
fn unpack(data: &[u8], into: &Path) -> Result<(), String> {
    let bad = |e: std::io::Error| format!("the plugin archive does not read: {e}");
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(data));
    let mut total = 0u64;
    for entry in archive.entries().map_err(bad)? {
        let mut entry = entry.map_err(bad)?;
        let path = entry.path().map_err(bad)?.into_owned();
        if path.components().any(|c| {
            !matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        }) {
            return Err(format!(
                "the plugin archive names {}, outside itself",
                path.display()
            ));
        }
        let kind = entry.header().entry_type();
        // A pax global header (`git archive` writes one) describes the
        // archive, not a file in it.
        if kind.is_pax_global_extensions() || kind.is_pax_local_extensions() {
            continue;
        }
        let to = into.join(&path);
        if kind.is_dir() {
            std::fs::create_dir_all(&to).map_err(bad)?;
            continue;
        }
        if !kind.is_file() {
            return Err(format!(
                "the plugin archive holds {}, which is not a file or a directory",
                path.display()
            ));
        }
        total += entry.header().size().map_err(bad)?;
        if total > MOST {
            return Err("the plugin archive holds more than 256 MB".into());
        }
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(bad)?;
        }
        let exec = entry.header().mode().is_ok_and(|m| m & 0o111 != 0);
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, if exec { 0o755 } else { 0o644 });
        let mut f = o
            .open(&to)
            .map_err(|e| format!("{} could not be written: {e}", to.display()))?;
        std::io::copy(&mut entry, &mut f).map_err(bad)?;
    }
    Ok(())
}

fn sha256(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The plugin bundle archive of release `version`, downloaded through
/// `seams` and verified as `gruntas upgrade` verifies a release: the
/// Sigstore bundle of checksums.txt, then `release.json` and the archive
/// against it.
pub fn fetch(seams: &Seams, version: &str) -> Result<Vec<u8>, String> {
    let signed = release::signed(seams, version)?;
    let bundles = signed
        .metadata
        .plugins
        .as_ref()
        .ok_or_else(|| format!("release v{version} carries no plugin bundle"))?;
    let data = seams.source.fetch(version, &bundles.archive, MOST)?;
    signed.check(&bundles.archive, &data)?;
    Ok(data)
}

/// The bundles of release `version` in place in `home`: already there, or
/// from the binary-state record beside the binaries in `bin_dir` (its
/// staged or last confirmed release, when it is that one), or else
/// downloaded from the signed release by `download` (`fetch`, which a
/// caller may give up waiting on: nothing is placed but in its own
/// thread). Answers whether it put them in place now, so the harnesses'
/// copies are behind them.
pub fn ensure(
    home: &Path,
    bin_dir: &Path,
    version: &str,
    download: &dyn Fn() -> Result<Vec<u8>, String>,
) -> Result<bool, String> {
    if placed(home).as_deref() == Some(version) {
        return Ok(false);
    }
    // Read only where there is a record: the lock beside it is a file of
    // its own, and the binaries may sit where no gruntas should write.
    if let Some(record) = state::BinaryState::path(bin_dir)
        .exists()
        .then(|| state::read(bin_dir).ok())
        .flatten()
    {
        let kept = [&record.staged, &record.confirmed]
            .into_iter()
            .flatten()
            .filter(|b| b.version == version)
            .find_map(|b| b.plugins.clone());
        if let Some(Ok(p)) = kept.map(|k| place(home, bin_dir, &k, version)) {
            p.keep();
            return Ok(true);
        }
    }
    place_bytes(home, &download()?, version).map(Placed::keep)?;
    Ok(true)
}

/// After a swap or a rollback has put bundles in place (R-AUP-16), and in
/// `gruntas setup` and `gruntas upgrade`: each harness here that has the
/// plugin runs its own update command against the local source in `home`,
/// and one that still takes it from GitHub or npm is switched to the local
/// source. A harness not on this machine, or without the plugin, is
/// skipped. One per line, `<harness>: plugin updated`, or `plugin not
/// updated:` and why, never a fetch from GitHub or npm in its place. All
/// within one budget.
pub fn refresh(here: &Here, home: &Path) -> Vec<String> {
    refresh_some(here, home, &HARNESSES.map(|h| h.bin))
}

/// `refresh`, for the harnesses of `bins` only: `gruntas upgrade` offers
/// Claude Code's and Codex's in each of their config homes itself (FL08).
pub fn refresh_some(here: &Here, home: &Path, bins: &[&str]) -> Vec<String> {
    let budget = Budget::default();
    let mut lines = Vec::new();
    if placed(home).is_none() {
        return lines;
    }
    let from = Source::Local(home);
    for h in HARNESSES.iter().filter(|h| bins.contains(&h.bin)) {
        let Some(bin) = h.found(here.env) else {
            continue;
        };
        let not = |why: &str, commands: &[Args]| {
            format!(
                "{}: plugin not updated: {}. Try: {}",
                h.name,
                why.trim_end_matches('.'),
                h.by_hand(commands)
            )
        };
        let commands = match budget.left(LIST_TIMEOUT).map(|t| h.standing(here, from, t)) {
            None => {
                lines.push(not(OUT_OF_TIME, &h.update(from)));
                continue;
            }
            Some(Standing::Current) => h.update(from),
            Some(Standing::Remote) => h.switch(home),
            Some(Standing::Missing | Standing::NoHarness) => continue,
            Some(Standing::Unknown) => {
                lines.push(not(
                    &format!("{} did not list its plugins", h.bin),
                    &h.update(from),
                ));
                continue;
            }
        };
        lines.push(match budget.run_all(here, &bin, h.bin, &commands) {
            Ok(()) if h.bin == "codex" => match budget
                .left(LIST_TIMEOUT)
                .ok_or(OUT_OF_TIME.to_string())
                .and_then(|t| trust_codex_hooks(here, &bin, t))
            {
                Ok(()) => format!("{}: plugin updated · hooks approved", h.name),
                Err(_) => format!(
                    "{}: plugin updated · hooks not approved: type /hooks in Codex",
                    h.name
                ),
            },
            Ok(()) => format!("{}: plugin updated", h.name),
            Err((_, why)) => not(&why, &commands),
        });
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-T3-17: only the gruntas plugin's own hooks, by plugin id, are
    /// trusted; a look-alike name, key or command elsewhere keeps its state,
    /// and so does a gruntas hook the person disabled.
    #[test]
    fn only_the_gruntas_plugins_own_enabled_untrusted_hooks_are_trusted() {
        let hook = |key: &str, id: serde_json::Value, source: &str, enabled: bool, status: &str| serde_json::json!({"key": key, "pluginId": id, "source": source, "enabled": enabled, "trustStatus": status, "currentHash": format!("sha256:{key}"), "command": "gruntas hook codex"});
        let list = serde_json::json!({"data": [{"hooks": [
            hook("ours", "gruntas@gruntas".into(), "plugin", true, "untrusted"),
            hook("changed", "gruntas@gruntas".into(), "plugin", true, "modified"),
            hook("done", "gruntas@gruntas".into(), "plugin", true, "trusted"),
            hook("off", "gruntas@gruntas".into(), "plugin", false, "untrusted"),
            hook("gruntas@gruntas:lookalike", "gruntas@gruntas-evil".into(), "plugin", true, "untrusted"),
            hook("other", "gruntas-tools@gruntas".into(), "plugin", true, "untrusted"),
            hook("mine", "gruntas@gruntas".into(), "user", true, "untrusted"),
            hook("project", serde_json::Value::Null, "project", true, "modified"),
            hook("flag", serde_json::Value::Null, "sessionFlags", true, "untrusted"),
        ]}]});
        let state = own_hooks_to_trust(&list).expect("gruntas's hooks are listed");
        assert_eq!(state.keys().collect::<Vec<_>>(), ["ours", "changed"]);
        assert_eq!(
            state["changed"],
            serde_json::json!({"trusted_hash": "sha256:changed"})
        );
        // All already trusted: nothing to write, and they are approved.
        let trusted = serde_json::json!({"data": [{"hooks": [hook("done", "gruntas@gruntas".into(), "plugin", true, "trusted")]}]});
        assert_eq!(own_hooks_to_trust(&trusted), Some(serde_json::Map::new()));
        // None of gruntas's listed, or only one the person disabled: nothing
        // was approved, and it is not said to be.
        let others = serde_json::json!({"data": [{"hooks": [hook("other", "gruntas-tools@gruntas".into(), "plugin", true, "untrusted"), hook("off", "gruntas@gruntas".into(), "plugin", false, "untrusted")]}]});
        assert_eq!(own_hooks_to_trust(&others), None);
        assert_eq!(own_hooks_to_trust(&serde_json::json!({"data": []})), None);
    }

    #[test]
    fn a_plugin_is_listed_as_a_word_and_never_when_not_installed() {
        assert!(listed("gruntas@gruntas\n", "gruntas@gruntas"));
        assert!(listed(
            "Installed plugins:\n\n  ❯ gruntas@gruntas\n    Version: 2026.12.11\n",
            "gruntas@gruntas"
        ));
        assert!(listed(
            "PLUGIN  STATUS\ngruntas@gruntas  installed  2026.12.11\n",
            "gruntas@gruntas"
        ));
        assert!(!listed(
            "gruntas@gruntas  not installed\n",
            "gruntas@gruntas"
        ));
        assert!(!listed(
            "gruntas@gruntas-dev\nother@gruntas\n",
            "gruntas@gruntas"
        ));
        assert!(listed(
            "User packages:\n  npm:@gruntas/pi\n",
            "npm:@gruntas/pi"
        ));
        assert!(!listed("No packages installed.\n", "npm:@gruntas/pi"));
    }

    /// Each list as the real CLI writes it (Claude Code 2.1.340, Codex
    /// 0.175, pi 1.8), read for where the plugin comes from.
    #[test]
    fn a_list_says_whether_the_plugin_comes_from_the_local_source() {
        let home = Path::new("/home/me/.gruntas");
        let [claude, codex, pi] = &HARNESSES;
        let local = Source::Local(home);
        let at = |h: &Harness| h.local(home).display().to_string();
        let claude_local = format!(
            "Installed plugins:\n\n  ❯ gruntas@gruntas\n    Version: 2099.1.2\n    Read from: {}\n    Scope: user\n",
            at(claude)
        );
        let claude_github = "Installed plugins:\n\n  ❯ gruntas@gruntas\n    Version: 2026.12.11\n    Scope: user\n    Status: ✔ enabled\n";
        assert_eq!(claude.read_list(&claude_local, local), Standing::Current);
        assert_eq!(claude.read_list(claude_github, local), Standing::Remote);
        assert_eq!(
            claude.read_list(claude_github, Source::Remote),
            Standing::Current
        );
        assert_eq!(
            claude.read_list("Installed plugins:\n", local),
            Standing::Missing
        );
        let codex_local = format!(
            "Marketplace `gruntas`\n{0}/.claude-plugin/marketplace.json\n\nPLUGIN           STATUS              VERSION     SOURCE\ngruntas@gruntas  installed, enabled  2099.1.2  {0}\n",
            at(codex)
        );
        let codex_git = "PLUGIN           STATUS              VERSION     SOURCE\ngruntas@gruntas  installed, enabled  2026.12.11  /home/me/.codex/.tmp/marketplaces/gruntas\n";
        assert_eq!(codex.read_list(&codex_local, local), Standing::Current);
        assert_eq!(codex.read_list(codex_git, local), Standing::Remote);
        assert_eq!(
            codex.read_list(
                &format!(
                    "Marketplace `gruntas`\n{}\n\ngruntas@gruntas  not installed\n",
                    at(codex)
                ),
                local
            ),
            Standing::Missing
        );
        assert_eq!(
            pi.read_list(
                &format!(
                    "User packages:\n  ../../.gruntas/plugins/current/pi\n    {}\n",
                    at(pi)
                ),
                local
            ),
            Standing::Current
        );
        assert_eq!(
            pi.read_list("User packages:\n  npm:@gruntas/pi\n", local),
            Standing::Remote
        );
        assert_eq!(
            pi.read_list(
                &format!("User packages:\n  npm:@gruntas/pi\n  {}\n", at(pi)),
                local
            ),
            Standing::Remote,
            "a switch that stopped halfway"
        );
        assert_eq!(
            pi.read_list(&format!("User packages:\n  {}-old\n", at(pi)), local),
            Standing::Missing,
            "a longer path is another"
        );
    }

    #[test]
    fn the_commands_take_the_local_source_and_never_github_or_npm() {
        let home = Path::new("/home/me/.gruntas");
        let local = Source::Local(home);
        let [claude, codex, pi] = &HARNESSES;
        assert_eq!(
            claude.by_hand(&claude.add(Source::Remote)),
            "claude plugin marketplace add gruntas/gruntas && claude plugin install gruntas@gruntas"
        );
        assert_eq!(
            codex.by_hand(&codex.add(Source::Remote)),
            "codex plugin marketplace add gruntas/gruntas && codex plugin add gruntas@gruntas"
        );
        assert_eq!(
            pi.by_hand(&pi.add(Source::Remote)),
            "pi install npm:@gruntas/pi"
        );
        assert_eq!(
            claude.by_hand(&claude.add(local)),
            "claude plugin marketplace add /home/me/.gruntas/plugins/current/claude-code && claude plugin install gruntas@gruntas"
        );
        assert_eq!(
            codex.by_hand(&codex.update(local)),
            "codex plugin add gruntas@gruntas"
        );
        assert_eq!(
            codex.by_hand(&codex.switch(home)),
            "codex plugin marketplace remove gruntas; codex plugin marketplace add /home/me/.gruntas/plugins/current/codex && codex plugin add gruntas@gruntas"
        );
        assert_eq!(
            pi.by_hand(&pi.switch(home)),
            "pi install /home/me/.gruntas/plugins/current/pi && pi remove npm:@gruntas/pi"
        );
        for h in &HARNESSES {
            for c in [
                h.add(local),
                h.update(local),
                h.switch(home),
                vec![h.remove(local, Standing::Current)],
            ]
            .concat()
            {
                let c = c.join(" ");
                assert!(!c.contains(GITHUB), "{c}");
                assert!(!c.contains("npm:") || c.starts_with("remove"), "{c}");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_harness_that_does_not_answer_in_time_is_stopped_with_what_it_started_and_said_so() {
        let env = |k: &str| {
            if k == "HOME" {
                std::env::temp_dir().display().to_string()
            } else {
                String::new()
            }
        };
        let here = Here {
            env: &env,
            note: &|_| {},
            on: None,
        };
        let sh = |s: &str| vec!["-c".to_string(), s.to_string()];
        let started = Instant::now();
        // A grandchild holding the pipe is killed with the group.
        let e = run(
            &here,
            Path::new("/bin/sh"),
            "sh",
            &sh("sleep 30 & sleep 30"),
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert_eq!(e, "sh did not answer within 1s");
        assert!(started.elapsed() < Duration::from_secs(10));
        let e = run(
            &here,
            Path::new("/bin/sh"),
            "sh",
            &sh("echo nope >&2; exit 2"),
            LIST_TIMEOUT,
        )
        .unwrap_err();
        assert_eq!(e, "nope");
        // A clean exit whose output never ends is no answer either.
        let started = Instant::now();
        let e = run(
            &here,
            Path::new("/bin/sh"),
            "sh",
            &sh("(sleep 30 &) ; echo listed"),
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert_eq!(e, "sh's output did not end");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for (name, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_entry_type(tar::EntryType::Regular);
            h.set_cksum();
            tar.append_data(&mut h, name, *data).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    fn bundle(version: &str) -> Vec<u8> {
        archive(&[
            ("claude-code/plugin.json", version.as_bytes()),
            ("codex/plugin.json", version.as_bytes()),
            ("pi/package.json", version.as_bytes()),
        ])
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("gruntas-plugins-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_bundle_is_placed_then_kept_or_undone() {
        let home = scratch("place");
        let read =
            |b: &str| std::fs::read_to_string(current(&home).join(b).join("plugin.json")).unwrap();
        place_bytes(&home, &bundle("2099.1.2"), "2099.1.2")
            .unwrap()
            .keep();
        assert_eq!(placed(&home).as_deref(), Some("2099.1.2"));
        let p = place_bytes(&home, &bundle("2099.1.3"), "2099.1.3").unwrap();
        assert_eq!(read("claude-code"), "2099.1.3");
        p.undo().unwrap();
        assert_eq!(
            read("claude-code"),
            "2099.1.2",
            "the earlier bundle is back"
        );
        place_bytes(&home, &bundle("2099.1.3"), "2099.1.3")
            .unwrap()
            .keep();
        assert_eq!(placed(&home).as_deref(), Some("2099.1.3"));
        let left: Vec<_> = std::fs::read_dir(dir(&home))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n != ".lock")
            .collect();
        assert_eq!(left, ["current"], "nothing is left aside");
    }

    #[test]
    fn a_bundle_that_climbs_out_or_lacks_a_harness_is_refused_and_nothing_moves() {
        let home = scratch("refuse");
        place_bytes(&home, &bundle("2099.1.2"), "2099.1.2")
            .unwrap()
            .keep();
        let e = place_bytes(
            &home,
            &archive(&[("claude-code/a", b"x"), ("codex/a", b"x")]),
            "2099.1.3",
        )
        .err()
        .unwrap();
        assert_eq!(e, "the plugin archive of release v2099.1.3 holds no pi/");
        // tar's builder refuses `..` itself, so the name is written raw.
        let mut raw = bundle("x");
        let mut h = tar::Header::new_old();
        h.as_old_mut().name[..9].copy_from_slice(b"../escape");
        h.set_size(1);
        h.set_entry_type(tar::EntryType::Regular);
        h.set_cksum();
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        tar.append(&h, &b"x"[..]).unwrap();
        raw = [tar.into_inner().unwrap().finish().unwrap(), raw].concat();
        let e = place_bytes(&home, &raw, "2099.1.3").err().unwrap();
        assert!(e.contains("outside itself"), "{e}");
        assert!(!home.join("escape").exists() && !dir(&home).join("escape").exists());
        assert_eq!(placed(&home).as_deref(), Some("2099.1.2"));
    }

    #[test]
    fn a_kept_archive_must_match_its_sha256() {
        let home = scratch("kept-home");
        let bins = scratch("kept-bins");
        let data = bundle("2099.1.2");
        std::fs::write(bins.join(".gruntas-plugins.staged-1"), &data).unwrap();
        let mut kept = Kept {
            name: "plugins".into(),
            path: ".gruntas-plugins.staged-1".into(),
            sha256: sha256(&data),
            ..Kept::default()
        };
        place(&home, &bins, &kept, "2099.1.2").unwrap().keep();
        kept.sha256 = "0".repeat(64);
        let e = place(&home, &bins, &kept, "2099.1.3").err().unwrap();
        assert!(e.contains("does not match the SHA-256"), "{e}");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(bins.join(".gruntas-plugins.staged-1"), bins.join(".link"))
                .unwrap();
            kept.path = ".link".into();
            kept.sha256 = sha256(&data);
            assert!(
                place(&home, &bins, &kept, "2099.1.2").is_err(),
                "never through a symlink"
            );
        }
    }
}
