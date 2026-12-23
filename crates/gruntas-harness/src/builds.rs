//! Build slots: the bash tool runs a command that starts a build or a test
//! run — `cargo test`, `npm install`, `make` — only once it holds one of
//! `builds.slots` slots shared by every gruntas on the machine
//! (`crate::slots`, the `build-slots` pool), and holds it for the
//! command's life. Agents mostly wait on their model, so a machine hosts
//! many; what runs it out of memory is several of them building at once.
//! Any other command runs straight away.
//!
//! A command is heavy when one of its commands' programs is in `HEAVY`:
//! the word in command position — the start, or after `&&`, `||`, `;`,
//! `|`, `&`, `(`, a backquote or a newline, and inside `$(…)` or a
//! backquote within double quotes — past `VAR=x` assignments, the shell's
//! own words (`{`, `!`, `if`, `then`, `do`, …) and the wrappers in
//! `WRAPPERS` (`env`, `time`, `nice`, `nohup`, `timeout`, `sudo`, …) with
//! their options. Quotes are honoured and a heredoc's body skipped, so
//! `echo 'cargo test'` is not heavy. Only the command line itself is read:
//! a build started from inside a script or `bash -c "…"` is not seen.
//!
//! The slot is held until the shell exits. A build the command puts in the
//! background (`cargo build &`, `nohup make &`) keeps running after that,
//! and is no longer held to a slot: gruntas does not follow what a command
//! leaves behind.
//!
//! A heavy command also gets its share of the cores in every variable a
//! build tool sizes its workers by (`SHARE`): `CARGO_BUILD_JOBS`,
//! `MAKEFLAGS=-jN`, `GOMAXPROCS`, `CMAKE_BUILD_PARALLEL_LEVEL`,
//! `OMP_NUM_THREADS`, `PYTEST_XDIST_AUTO_NUM_WORKERS`, `PARALLEL_WORKERS`
//! (Rails) and `GRUNTAS_CORES`, for a tool that reads none of them
//! (`jest --maxWorkers=$GRUNTAS_CORES`). N is the machine's cores split
//! between the slots, so the builds that run at once share the cores
//! rather than each taking all of them. Each one gruntas's environment
//! already sets keeps the person's value, one by one. They are passed
//! explicitly, so a sandboxed command, whose environment is an allowlist,
//! gets them too.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The programs whose commands take a build slot.
pub const HEAVY: &[&str] = &[
    "cargo",
    "rustc",
    "make",
    "cmake",
    "ninja",
    "npm",
    "pnpm",
    "yarn",
    "bun",
    "npx",
    "go",
    "pytest",
    "tox",
    "gradle",
    "gradlew",
    "mvn",
    "rake",
    "rspec",
    "bundle",
    "mix",
    "dotnet",
    "swift",
    "xcodebuild",
];

/// The variables a heavy command gets its share of the cores in, N each
/// (`MAKEFLAGS` as `-jN`).
pub const SHARE: &[&str] = &[
    "CARGO_BUILD_JOBS",
    "MAKEFLAGS",
    "GOMAXPROCS",
    "CMAKE_BUILD_PARALLEL_LEVEL",
    "OMP_NUM_THREADS",
    "PYTEST_XDIST_AUTO_NUM_WORKERS",
    "PARALLEL_WORKERS",
    "GRUNTAS_CORES",
];

/// The pool's name under the runtime directory.
pub const POOL: &str = "build-slots";

/// `builds` in config.json.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BuildsConfig {
    /// Build and test commands that run at once across every gruntas on the
    /// machine; a quarter of the cores (at least one) when absent. Each
    /// gets the cores split between the slots, N, in `CARGO_BUILD_JOBS`,
    /// `MAKEFLAGS` (`-jN`), `GOMAXPROCS`, `CMAKE_BUILD_PARALLEL_LEVEL`,
    /// `OMP_NUM_THREADS`, `PYTEST_XDIST_AUTO_NUM_WORKERS`,
    /// `PARALLEL_WORKERS` and `GRUNTAS_CORES` (for a tool that reads none
    /// of them: `jest --maxWorkers=$GRUNTAS_CORES`); one you set yourself
    /// keeps your value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots: Option<usize>,
    /// The commands the Claude Code and Codex plugin's hooks count toward
    /// the machine's busy build slots, each a program and the words that
    /// follow it (`cargo test`, `make`). When absent: `cargo` build, test,
    /// check and clippy; `npm test`, `npm run test`, `npm run build`; `pnpm`
    /// and `bun` test and build (and `run test`, `run build`); `go` test and
    /// build; `make`. A statistic for
    /// placing work, never a gate: nothing waits on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heavy: Option<Vec<String>>,
    /// The most memory a heavy command gruntas runs may take, on Linux,
    /// where it is capped in a systemd user scope (FL15): `24G`, `512M`.
    /// When absent, three quarters of the machine's memory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_memory: Option<String>,
}

impl BuildsConfig {
    pub fn is_empty(&self) -> bool {
        self.slots.is_none() && self.heavy.is_none() && self.max_memory.is_none()
    }

    /// The heavy list the plugin's hooks go by.
    pub fn heavy_list(&self) -> Vec<String> {
        self.heavy
            .clone()
            .unwrap_or_else(|| LISTED.iter().map(|s| s.to_string()).collect())
    }
}

/// The slots a turn's heavy commands take, resolved once with the host's
/// instances. The default takes none: heavy commands run as any other.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Builds {
    /// The slots; none, and nothing waits.
    pub pool: Option<crate::slots::Pool>,
    /// The `SHARE` variables for a heavy command, each the person's own,
    /// else the cores split between the slots. Empty when there are no
    /// slots.
    pub share: Vec<(String, String)>,
    /// `BuildsConfig::max_memory`, in bytes (FL15); one that does not read
    /// is none.
    pub max_memory: Option<u64>,
}

/// The machine's cores, as the OS says this process may use them.
pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

impl Builds {
    /// The config's slots, in the runtime directory `env` names.
    pub fn resolve(cfg: &BuildsConfig, env: &dyn Fn(&str) -> String) -> Builds {
        let cores = cores();
        let slots = cfg.slots.unwrap_or(cores / 4).max(1);
        let n = (cores / slots).max(1);
        let share = SHARE
            .iter()
            .map(|&k| {
                let v = match env(k) {
                    own if !own.is_empty() => own,
                    _ if k == "MAKEFLAGS" => format!("-j{n}"),
                    _ => n.to_string(),
                };
                (k.to_string(), v)
            })
            .collect();
        Builds {
            pool: Some(crate::slots::Pool::new(
                crate::slots::runtime_dir(env),
                POOL,
                slots,
            )),
            share,
            max_memory: cfg.max_memory.as_deref().and_then(crate::memcap::parse),
        }
    }
}

/// One word of a command line, or a break between commands.
#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    Break,
}

/// What the reading is inside of: a double-quoted string, or a command
/// substitution opened within one (`"$(…)"`, with the parentheses opened
/// in it since, or a backquote).
enum Inside {
    Quotes,
    Substitution(usize),
    Backquote,
}

/// The command line as words and breaks: quotes and escapes taken off,
/// comments and heredoc bodies dropped, and a substitution inside double
/// quotes read as the commands it runs. Close enough to the shell's own
/// reading to find each command's program; never used to run anything.
fn tokens(command: &str) -> Vec<Token> {
    let mut r = Reader {
        chars: command.chars().peekable(),
        out: Vec::new(),
        word: None,
        inside: Vec::new(),
        heredocs: Vec::new(),
    };
    while let Some(c) = r.chars.next() {
        if matches!(r.inside.last(), Some(Inside::Quotes)) {
            r.quoted(c);
        } else {
            r.bare(c);
        }
    }
    r.end();
    r.out
}

/// `tokens`' reading, part way through.
struct Reader<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    out: Vec<Token>,
    word: Option<String>,
    inside: Vec<Inside>,
    /// Heredocs begun on this line: each one's delimiter, and whether its
    /// lines may be indented with tabs (`<<-`).
    heredocs: Vec<(String, bool)>,
}

impl Reader<'_> {
    fn push(&mut self, c: char) {
        self.word.get_or_insert_with(String::new).push(c);
    }

    fn end(&mut self) {
        if let Some(w) = self.word.take() {
            self.out.push(Token::Word(w));
        }
    }

    fn brk(&mut self) {
        self.end();
        self.out.push(Token::Break);
    }

    /// A substitution inside a string has ended: what follows it is the
    /// string's, never a command, so a word stands in for the string.
    fn closed(&mut self) {
        self.inside.pop();
        self.out.push(Token::Word("\"…\"".into()));
    }

    /// One character inside double quotes.
    fn quoted(&mut self, c: char) {
        match c {
            '"' => {
                self.inside.pop();
            }
            '\\' => {
                if let Some(n) = self.chars.next() {
                    self.push(n);
                }
            }
            '$' if self.chars.next_if_eq(&'(').is_some() => {
                self.brk();
                self.inside.push(Inside::Substitution(0));
            }
            '`' => {
                self.brk();
                self.inside.push(Inside::Backquote);
            }
            c => self.push(c),
        }
    }

    /// One character outside quotes.
    fn bare(&mut self, c: char) {
        match c {
            ' ' | '\t' => self.end(),
            '\n' => {
                self.brk();
                self.skip_heredocs();
            }
            ';' | '&' | '|' => self.brk(),
            '(' => {
                self.brk();
                if let Some(Inside::Substitution(open)) = self.inside.last_mut() {
                    *open += 1;
                }
            }
            ')' => {
                self.brk();
                match self.inside.last_mut() {
                    Some(Inside::Substitution(0)) => self.closed(),
                    Some(Inside::Substitution(open)) => *open -= 1,
                    _ => {}
                }
            }
            '`' => {
                self.brk();
                if matches!(self.inside.last(), Some(Inside::Backquote)) {
                    self.closed();
                }
            }
            '#' if self.word.is_none() => while self.chars.next_if(|c| *c != '\n').is_some() {},
            '\'' => {
                let w = self.word.get_or_insert_with(String::new);
                for c in self.chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    w.push(c);
                }
            }
            '"' => {
                self.word.get_or_insert_with(String::new);
                self.inside.push(Inside::Quotes);
            }
            '<' if self.chars.next_if_eq(&'<').is_some() => self.heredoc(),
            '\\' => match self.chars.next() {
                Some('\n') | None => {}
                Some(n) => self.push(n),
            },
            c => self.push(c),
        }
    }

    /// After `<<`: a heredoc's delimiter, whose body — from the next line
    /// to the delimiter — is text, not commands. `<<<` is a here-string,
    /// read as words.
    fn heredoc(&mut self) {
        if self.chars.next_if_eq(&'<').is_some() {
            return;
        }
        self.end();
        let tabs = self.chars.next_if_eq(&'-').is_some();
        while self.chars.next_if(|c| *c == ' ' || *c == '\t').is_some() {}
        let mut delimiter = String::new();
        while let Some(c) = self
            .chars
            .next_if(|c| !c.is_whitespace() && !";&|()<>".contains(*c))
        {
            if !matches!(c, '\'' | '"' | '\\') {
                delimiter.push(c);
            }
        }
        if !delimiter.is_empty() {
            self.heredocs.push((delimiter, tabs));
        }
    }

    /// At a line's end: the bodies of the heredocs it began.
    fn skip_heredocs(&mut self) {
        for (delimiter, tabs) in std::mem::take(&mut self.heredocs) {
            loop {
                let line: String = self.chars.by_ref().take_while(|c| *c != '\n').collect();
                let line = if tabs {
                    line.trim_start_matches('\t')
                } else {
                    line.as_str()
                };
                if line == delimiter || self.chars.peek().is_none() {
                    break;
                }
            }
        }
    }
}

/// The shell's own words that may stand before a command's program.
const KEYWORDS: &[&str] = &[
    "{", "}", "!", "if", "then", "else", "elif", "do", "while", "until",
];

/// A program's name without its directory or a Windows extension.
fn program(word: &str) -> &str {
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word);
    [".exe", ".cmd", ".bat"]
        .iter()
        .find_map(|x| base.strip_suffix(x))
        .unwrap_or(base)
}

/// `NAME=value`, a variable set for the command.
fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        let mut c = name.chars();
        c.next()
            .is_some_and(|f| f.is_ascii_alphabetic() || f == '_')
            && c.all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// Programs that run a command given after their own options: each one's
/// name, its options that take a value, and the operands that come before
/// the command (`timeout`'s duration).
const WRAPPERS: &[(&str, &[&str], usize)] = &[
    ("env", &["-u", "-C", "-S"], 0),
    ("time", &["-f", "-o"], 0),
    ("nice", &["-n"], 0),
    ("nohup", &[], 0),
    ("timeout", &["-s", "-k"], 1),
    ("exec", &["-a"], 0),
    ("command", &[], 0),
    (
        "sudo",
        &["-u", "-g", "-C", "-h", "-p", "-D", "-r", "-t", "-T", "-U"],
        0,
    ),
    ("stdbuf", &["-i", "-o", "-e"], 0),
];

/// One command — the words between two breaks — from its program on:
/// past assignments, the shell's own words and the wrappers. None when it
/// runs nothing.
fn command_words(words: &[String]) -> Option<&[String]> {
    let mut i = 0;
    while let Some(w) = words.get(i) {
        if assignment(w) || KEYWORDS.contains(&w.as_str()) {
            i += 1;
            continue;
        }
        let p = program(w);
        if let Some((_, valued, operands)) = WRAPPERS.iter().find(|(name, _, _)| *name == p) {
            i += 1;
            while let Some(o) = words.get(i).filter(|o| o.starts_with('-')) {
                i += 1;
                match o.as_str() {
                    "--" => break,
                    // `command -v cargo` asks where cargo is; it runs nothing.
                    "-v" | "-V" if p == "command" => return None,
                    o if valued.contains(&o) => i += 1,
                    _ => {}
                }
            }
            i += operands;
            continue;
        }
        return Some(&words[i..]);
    }
    None
}

/// Whether one command runs a heavy program.
fn heavy_words(words: &[String]) -> bool {
    command_words(words).is_some_and(|w| HEAVY.contains(&program(&w[0])))
}

/// Whether some command of `command` is `true` by `each`, given its words
/// from its program on.
fn any_command(command: &str, each: impl Fn(&[String]) -> bool) -> bool {
    let mut words = Vec::new();
    for t in tokens(command).into_iter().chain([Token::Break]) {
        match t {
            Token::Word(w) => words.push(w),
            Token::Break if command_words(&words).is_some_and(&each) => return true,
            Token::Break => words.clear(),
        }
    }
    false
}

/// Whether `command` runs a build or test program in command position, and
/// so waits for a build slot.
pub fn heavy(command: &str) -> bool {
    any_command(command, heavy_words)
}

/// The commands the plugin's hooks count toward the busy build slots when
/// config.json's `builds.heavy` names none: a program and the words after
/// it, options (`-p x`, `+nightly`) skipped between them.
pub const LISTED: &[&str] = &[
    "cargo build",
    "cargo test",
    "cargo check",
    "cargo clippy",
    "npm test",
    "npm run test",
    "npm run build",
    "pnpm test",
    "pnpm build",
    "pnpm run test",
    "pnpm run build",
    "bun test",
    "bun build",
    "bun run test",
    "bun run build",
    "go test",
    "go build",
    "make",
];

/// Whether `command` runs a command `list` names: some command of it whose
/// program is an entry's first word, and whose other words, its options
/// skipped, start with the entry's others. `make` names every `make`;
/// `cargo test` names `cargo +nightly test -p x` but not `cargo fmt`.
pub fn listed(command: &str, list: &[String]) -> bool {
    any_command(command, |words| {
        let p = program(&words[0]);
        let args: Vec<&str> = words[1..]
            .iter()
            .map(String::as_str)
            .filter(|w| !w.starts_with(['-', '+']))
            .collect();
        list.iter().any(|entry| {
            let mut e = entry.split_whitespace();
            e.next() == Some(p) && e.enumerate().all(|(i, w)| args.get(i) == Some(&w))
        })
    })
}

/// How long a heavy command a hook reported counts without its end: past
/// the longest a Claude Code or Codex shell command runs in the foreground.
pub const RUNNING_FOR: std::time::Duration = std::time::Duration::from_secs(20 * 60);

/// More heavy commands than any machine runs at once: a hook that starts
/// without end cannot grow the count past this, the oldest making room.
const RUNNING_MOST: usize = 256;

/// The heavy commands the sessions of Claude Code and Codex are running,
/// as their plugin's hooks report them (`heavyStart`, `heavyEnd`): the
/// daemon's, counted with the lock files' slots in the busy build slots it
/// announces (`sync::announce::capacity`). Nothing waits on it. An entry
/// goes at its end, at its turn's or session's end, or `RUNNING_FOR` after
/// it started.
#[derive(Debug, Default)]
pub struct Running {
    /// By session, then tool call: when it started.
    started: std::collections::BTreeMap<(String, String), std::time::Instant>,
}

impl Running {
    pub fn start(&mut self, session: &str, call: &str, now: std::time::Instant) {
        let key = (session.to_string(), call.to_string());
        if self.started.len() >= RUNNING_MOST && !self.started.contains_key(&key) {
            let oldest = self
                .started
                .iter()
                .min_by_key(|(_, at)| **at)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                self.started.remove(&k);
            }
        }
        self.started.insert(key, now);
    }

    pub fn end(&mut self, session: &str, call: &str) {
        self.started
            .remove(&(session.to_string(), call.to_string()));
    }

    /// The turn, or the session, is over: whatever it still had running
    /// has ended with it.
    pub fn end_session(&mut self, session: &str) {
        self.started.retain(|(s, _), _| s != session);
    }

    /// How many are running at `now`, the ones past `RUNNING_FOR` dropped.
    pub fn count(&mut self, now: std::time::Instant) -> usize {
        self.started
            .retain(|_, at| now.saturating_duration_since(*at) < RUNNING_FOR);
        self.started.len()
    }
}

/// This process's `Running`: the daemon's, which its announcer reads.
pub static RUNNING: std::sync::Mutex<Running> = std::sync::Mutex::new(Running {
    started: std::collections::BTreeMap::new(),
});

/// What the live output shows while a heavy command waits.
pub fn waiting_line(in_use: usize) -> String {
    format!("waiting for a build slot ({in_use} in use)\n")
}

/// Memory pressure at or past which a heavy command waits, and a machine
/// is busy for placement: the percentage of the last 10 s some task
/// stalled on memory.
pub const MAX_PRESSURE: f64 = 10.0;

/// The memory a heavy command needs free before it starts, on a machine of
/// `total` bytes: 5 % of it, no less than 512 MiB and no more than 2 GiB.
pub fn headroom(total: u64) -> u64 {
    (total / 20).clamp(512 << 20, 2 << 30)
}

/// The machine's memory as a heavy command is admitted by it; each part
/// absent where the OS does not give it, and its check then skipped.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Memory {
    /// Available for new work, in bytes (`MemAvailable` on Linux).
    pub available: Option<u64>,
    /// The machine's memory, in bytes.
    pub total: Option<u64>,
    /// `memory_pressure()`.
    pub pressure: Option<f64>,
}

impl Memory {
    /// The memory now, from the OS.
    pub fn now() -> Memory {
        Memory {
            available: available_memory(),
            total: crate::children::memory_bytes(),
            pressure: memory_pressure(),
        }
    }

    /// Why a heavy command may not start on it yet, as its output says:
    /// "waiting for memory: 1.1 GiB free, 1.6 GiB needed"; none when it may.
    pub fn short(&self) -> Option<String> {
        self.short_for(0)
    }

    /// `short` for a command that needs `size` beside the headroom (FL17):
    /// its kind's learned size (`sizes`).
    pub fn short_for(&self, size: u64) -> Option<String> {
        let gib = |b: u64| b as f64 / (1u64 << 30) as f64;
        if let (Some(free), Some(total)) = (self.available, self.total) {
            let need = headroom(total).saturating_add(size);
            if free < need {
                return Some(format!(
                    "waiting for memory: {:.1} GiB free, {:.1} GiB needed\n",
                    gib(free),
                    gib(need)
                ));
            }
        }
        match self.pressure {
            Some(p) if p >= MAX_PRESSURE => Some(format!(
                "waiting for memory: under pressure ({p:.0}% stalled, under {MAX_PRESSURE:.0}% needed)\n"
            )),
            _ => None,
        }
    }
}

/// A build slot for a heavy command, once the memory has room for it too
/// (`Memory::short`, read by `memory`): tried every `slots::RETRY` until
/// `give_up` says so (None). A free slot is let go again while the memory
/// is short, so a command waiting for memory never keeps another from a
/// slot. Each reason it waits — the slots full, the memory short — is
/// told `say` once, the first time it is met. Never refuses: an error is
/// the pool's own, which runs the command anyway, as a pool that cannot
/// be had does.
pub fn wait_for_slot(
    pool: &crate::slots::Pool,
    memory: &dyn Fn() -> Memory,
    size: u64,
    give_up: &dyn Fn() -> bool,
    say: &mut dyn FnMut(String),
) -> Result<Option<crate::slots::Slot>, String> {
    let (mut said_slot, mut said_memory) = (false, false);
    loop {
        match pool.try_take()? {
            Some(slot) => match memory().short_for(size) {
                None => return Ok(Some(slot)),
                Some(why) => {
                    drop(slot);
                    if !std::mem::replace(&mut said_memory, true) {
                        say(why);
                    }
                }
            },
            None if !std::mem::replace(&mut said_slot, true) => say(waiting_line(pool.size())),
            None => {}
        }
        if give_up() {
            return Ok(None);
        }
        std::thread::sleep(crate::slots::RETRY);
    }
}

/// Memory free for new work, in bytes: what the OS counts as available
/// (caches it can give back included); none when it cannot be read.
#[cfg(target_os = "linux")]
pub fn available_memory() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kib = |key: &str| {
        info.lines().find_map(|l| {
            l.strip_prefix(key)?
                .trim()
                .strip_suffix("kB")?
                .trim()
                .parse::<u64>()
                .ok()
        })
    };
    kib("MemAvailable:")
        .or_else(|| kib("MemFree:"))
        .map(|k| k.saturating_mul(1024))
}

#[cfg(target_os = "macos")]
pub fn available_memory() -> Option<u64> {
    fn sysctl(name: &str) -> Option<u64> {
        let name = std::ffi::CString::new(name).ok()?;
        let mut value: u64 = 0;
        let mut size = std::mem::size_of::<u64>();
        // SAFETY: the name is NUL-terminated and `value` is `size` bytes long, as the call asks.
        let rc = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                (&mut value as *mut u64).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        // A 32-bit answer fills the low half of the zeroed word on a little-endian machine.
        (rc == 0).then_some(value)
    }
    // SAFETY: sysconf has no preconditions; -1 is its failure.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    // Free pages, and those it gives back at once: purgeable, speculative
    // and the file cache (pageable external), as Linux's `MemAvailable`.
    let pages = [
        "vm.page_free_count",
        "vm.page_purgeable_count",
        "vm.page_speculative_count",
        "vm.page_pageable_external_count",
    ]
    .iter()
    .filter_map(|n| sysctl(n))
    .fold(0u64, u64::saturating_add);
    Some(u64::try_from(page).unwrap_or(0).saturating_mul(pages)).filter(|b| *b > 0)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn available_memory() -> Option<u64> {
    None
}

/// Linux's memory pressure now (`/proc/pressure/memory`, `psi_some_avg10`);
/// none where the kernel has no PSI, and on any other OS.
pub fn memory_pressure() -> Option<f64> {
    if cfg!(target_os = "linux") {
        std::fs::read_to_string("/proc/pressure/memory")
            .ok()
            .as_deref()
            .and_then(psi_some_avg10)
    } else {
        None
    }
}

/// The `some` line's `avg10` of a PSI file: `some avg10=1.50 avg60=…`.
fn psi_some_avg10(text: &str) -> Option<f64> {
    let some = text.lines().find_map(|l| l.strip_prefix("some "))?;
    some.split_whitespace()
        .find_map(|f| f.strip_prefix("avg10="))?
        .parse()
        .ok()
        .filter(|p: &f64| p.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_and_test_commands_are_heavy_and_others_are_not() {
        for c in [
            "cargo test",
            "FOO=1 cargo build",
            "cd x && npm i",
            "time make -j8",
            "ls; pytest -q",
            "true || go test ./...",
            "git status | npx prettier --check .",
            "(cd web && pnpm install)",
            "env -u HOME RUSTFLAGS=-Dwarnings nice -n 5 cargo clippy",
            "nice -10 make",
            "time -p ./gradlew build",
            "/usr/bin/make all",
            "sleep 1 & cargo build",
            "echo start\ncargo test",
            "if true; then mvn package; fi",
            "echo $(cargo metadata --format-version 1)",
            "\"cargo\" test",
            "CC=clang  \\\n  cargo build",
            "cargo.exe build",
            "nohup cargo build &",
            "cargo test &",
            "out=\"$(cargo test 2>&1)\"; echo \"$out\"",
            "echo \"$(make)\"",
            "echo \"built: `make -s`\"",
            "echo \"$(cd x && (npm ci))\"",
            "timeout 600 cargo test",
            "timeout -k 5 -s INT 10m make check",
            "exec cargo run",
            "command cargo build",
            "sudo -u build make install",
            "sudo -- make install",
            "stdbuf -oL -e L pytest",
            "stdbuf -o L cargo test",
            "cat > n.md <<'EOF'\nmake sure\nEOF\ncargo test",
            "cat <<<\"x\" && go test",
        ] {
            assert!(heavy(c), "{c:?} is heavy");
        }
        for c in [
            "ls",
            "git status",
            "echo cargo",
            "cat Cargo.toml",
            "",
            "echo 'cd x && cargo test'",
            "git commit -m \"run cargo test\"",
            "# cargo test",
            "ls # && cargo test",
            "grep -r make .",
            "cargo-watch --help",
            "rg npm package.json",
            "MAKE=make ls",
            "cat > n.md <<'EOF'\nmake sure\nEOF",
            "git commit -F - <<EOF\ngo live\nEOF",
            "cat <<-  \"END\"\n\tcargo test\n\tEND\nls",
            "echo \"$(date) make\"",
            "echo \"$(date)make\"",
            "echo \"`date`cargo\"",
            "timeout 600 sleep 5",
            "sudo -u build ls",
            "command -v cargo",
            "nohup ./server &",
        ] {
            assert!(!heavy(c), "{c:?} is not heavy");
        }
    }

    /// KT03: the plugin's heavy list, a program and the words after it.
    #[test]
    fn kt03_the_heavy_list_names_a_program_and_its_first_words() {
        let list = BuildsConfig::default().heavy_list();
        for c in [
            "cargo test",
            "cargo +nightly clippy --all",
            "cd x && cargo -q build",
            "RUST_LOG=1 timeout 60 cargo check",
            "make",
            "make -j8 check",
            "npm test",
            "bun build ./src",
            "npm run build",
            "pnpm build",
            "bun test",
            "go test ./...",
            "ls; go build",
            "/usr/bin/make all",
        ] {
            assert!(listed(c, &list), "{c:?} is on the list");
        }
        for c in [
            "cargo fmt",
            "cargo",
            "npm install",
            "npm run lint",
            "go vet",
            "echo cargo test",
            "git commit -m 'cargo test'",
            "bun run dev",
            "",
            "command -v make",
        ] {
            assert!(!listed(c, &list), "{c:?} is not on the list");
        }
        let own = vec!["just ci".to_string()];
        assert!(
            listed("just ci --fast", &own)
                && !listed("just lint", &own)
                && !listed("cargo test", &own)
        );
    }

    /// KT03: heavy commands the hooks report counted, and dropped at their
    /// end, their turn's end or after `RUNNING_FOR`.
    #[test]
    fn kt03_running_heavy_commands_end_with_their_call_their_turn_or_time() {
        let t0 = std::time::Instant::now();
        let mut r = Running::default();
        r.start("a", "1", t0);
        r.start("a", "2", t0);
        r.start("b", "1", t0);
        r.start("b", "1", t0);
        assert_eq!(r.count(t0), 3, "the same call twice counts once");
        r.end("a", "1");
        r.end("a", "unknown");
        assert_eq!(r.count(t0), 2);
        r.end_session("a");
        assert_eq!(r.count(t0), 1, "the turn's end ends a's");
        r.start("c", "1", t0 + RUNNING_FOR / 2);
        assert_eq!(
            r.count(t0 + RUNNING_FOR),
            1,
            "b's, never ended, is dropped after the limit; c's stays"
        );
        for n in 0..RUNNING_MOST + 10 {
            r.start("flood", &n.to_string(), t0 + RUNNING_FOR);
        }
        assert_eq!(r.count(t0 + RUNNING_FOR), RUNNING_MOST);
    }

    #[test]
    fn slots_default_to_a_quarter_of_the_cores_and_split_them_for_every_build_tool() {
        let none = |_: &str| String::new();
        let cores = cores();
        let b = Builds::resolve(&BuildsConfig::default(), &none);
        let slots = (cores / 4).max(1);
        assert_eq!(b.pool.as_ref().unwrap().size(), slots);
        let n = (cores / slots).max(1).to_string();
        let want = |n: &str| -> Vec<(String, String)> {
            SHARE
                .iter()
                .map(|&k| {
                    (
                        k.to_string(),
                        if k == "MAKEFLAGS" {
                            format!("-j{n}")
                        } else {
                            n.to_string()
                        },
                    )
                })
                .collect()
        };
        assert_eq!(b.share, want(&n));
        assert_eq!(b.share.len(), 8, "{:?}", b.share);
        let b = Builds::resolve(
            &BuildsConfig {
                slots: Some(cores * 2),
                ..Default::default()
            },
            &none,
        );
        assert_eq!(
            (b.pool.unwrap().size(), b.share),
            (cores * 2, want("1")),
            "never fewer than one job"
        );
        let set = |k: &str| match k {
            "CARGO_BUILD_JOBS" => "3".to_string(),
            "MAKEFLAGS" => "-j2".to_string(),
            _ => String::new(),
        };
        let b = Builds::resolve(&BuildsConfig::default(), &set);
        let mine = want(&n).into_iter().map(|(k, v)| match k.as_str() {
            "CARGO_BUILD_JOBS" => (k, "3".to_string()),
            "MAKEFLAGS" => (k, "-j2".to_string()),
            _ => (k, v),
        });
        assert_eq!(
            b.share,
            mine.collect::<Vec<_>>(),
            "the person's own settings, passed on as they are, one by one"
        );
        assert_eq!(
            Builds::default().pool,
            None,
            "a default host takes no slots"
        );
        assert!(Builds::default().share.is_empty());
    }

    /// FL02: the headroom is 5 % of the memory, kept to 512 MiB … 2 GiB.
    #[test]
    fn fl02_headroom_is_five_percent_kept_to_512_mib_and_2_gib() {
        const MIB: u64 = 1 << 20;
        const GIB: u64 = 1 << 30;
        for (total, want) in [
            (0, 512 * MIB),
            (4 * GIB, 512 * MIB),
            (10 * GIB, 512 * MIB),
            (16 * GIB, 16 * GIB / 20),
            (32 * GIB, 32 * GIB / 20),
            (40 * GIB, 2 * GIB),
            (64 * GIB, 2 * GIB),
            (u64::MAX, 2 * GIB),
        ] {
            assert_eq!(headroom(total), want, "{total}");
        }
    }

    /// FL02: the memory short of a heavy command's needs, and why in words;
    /// a part the OS does not give is a check skipped.
    #[test]
    fn fl02_memory_is_short_under_the_headroom_or_under_pressure() {
        const GIB: u64 = 1 << 30;
        let m = |available, pressure| Memory {
            available,
            total: Some(32 * GIB),
            pressure,
        };
        assert_eq!(
            m(Some(GIB + GIB / 10), None).short().as_deref(),
            Some("waiting for memory: 1.1 GiB free, 1.6 GiB needed\n")
        );
        assert_eq!(m(Some(2 * GIB), None).short(), None);
        assert_eq!(
            m(Some(8 * GIB), Some(10.0)).short().as_deref(),
            Some("waiting for memory: under pressure (10% stalled, under 10% needed)\n")
        );
        assert_eq!(m(Some(8 * GIB), Some(9.99)).short(), None);
        assert_eq!(m(None, None).short(), None, "no reading: no check");
        assert_eq!(
            Memory {
                available: Some(1),
                total: None,
                pressure: None
            }
            .short(),
            None,
            "no total: no headroom to hold to"
        );
        assert_eq!(Memory::default().short(), None);
        // FL17: a command needs its kind's learned size beside the
        // headroom: 6 GiB waits with 4 GiB available, though a slot is
        // free; 1 GiB starts.
        let four = Memory {
            available: Some(4 * GIB),
            total: Some(16 * GIB),
            pressure: None,
        };
        assert_eq!(
            four.short_for(6 * GIB).as_deref(),
            Some("waiting for memory: 4.0 GiB free, 6.8 GiB needed\n")
        );
        assert_eq!(four.short_for(GIB), None);
    }

    /// FL02: PSI's `some avg10`; none where the file says otherwise.
    #[test]
    fn fl02_memory_pressure_is_psi_some_avg10() {
        let psi = "some avg10=12.34 avg60=3.00 avg300=0.50 total=123456\nfull avg10=1.00 avg60=0.00 avg300=0.00 total=99\n";
        assert_eq!(psi_some_avg10(psi), Some(12.34));
        assert_eq!(psi_some_avg10("full avg10=1.00 avg60=0.00\n"), None);
        assert_eq!(psi_some_avg10(""), None);
        assert_eq!(psi_some_avg10("some avg10=nan\n"), None);
    }

    fn pool(name: &str, size: usize) -> crate::slots::Pool {
        let d = std::env::temp_dir().join(format!("gruntas-builds-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        crate::slots::Pool::new(d, POOL, size)
    }

    /// FL02: with a slot free but the memory short (the reading a seam),
    /// the command waits and says why once; when the memory frees, it
    /// starts. Pressure holds it the same way.
    #[test]
    fn fl02_a_free_slot_waits_for_the_memory_and_says_why_once() {
        const GIB: u64 = 1 << 30;
        let p = pool("memory", 1);
        for short in [
            Memory {
                available: Some(GIB / 4),
                total: Some(16 * GIB),
                pressure: None,
            },
            Memory {
                available: Some(8 * GIB),
                total: Some(16 * GIB),
                pressure: Some(42.0),
            },
        ] {
            let reads = std::cell::Cell::new(0);
            let memory = || {
                reads.set(reads.get() + 1);
                if reads.get() < 4 {
                    short
                } else {
                    Memory {
                        available: Some(8 * GIB),
                        total: Some(16 * GIB),
                        pressure: Some(0.5),
                    }
                }
            };
            let mut said = Vec::new();
            let slot = wait_for_slot(&p, &memory, 0, &|| false, &mut |w| said.push(w)).unwrap();
            assert!(slot.is_some(), "it starts once the memory frees");
            assert_eq!(reads.get(), 4);
            assert_eq!(said, [short.short().unwrap()], "said once");
        }
        let mut said = Vec::new();
        assert!(
            wait_for_slot(&p, &|| Memory::default(), 0, &|| false, &mut |w| said
                .push(w))
            .unwrap()
            .is_some()
        );
        assert!(said.is_empty(), "nothing to wait for, nothing said");
        let _ = std::fs::remove_dir_all(p.dir().parent().unwrap());
    }

    /// FL02: a command waiting for memory holds no slot, so another takes
    /// it, runs and finishes meanwhile; a full pool is said once too, and
    /// a wait given up takes nothing.
    #[test]
    fn fl02_a_command_waiting_for_memory_keeps_no_one_from_a_slot() {
        let p = pool("deadlock", 1);
        let short = Memory {
            available: Some(0),
            total: Some(16 << 30),
            pressure: None,
        };
        let stop = std::sync::atomic::AtomicBool::new(false);
        let said = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|s| {
            let waiter = s.spawn(|| {
                wait_for_slot(
                    &p,
                    &|| short,
                    0,
                    &|| stop.load(std::sync::atomic::Ordering::Relaxed),
                    &mut |w| said.lock().unwrap().push(w),
                )
            });
            while said.lock().unwrap().is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            for _ in 0..3 {
                let other = wait_for_slot(&p, &Memory::default, 0, &|| false, &mut |_| {}).unwrap();
                assert!(
                    other.is_some(),
                    "another command gets the slot and finishes"
                );
            }
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            assert!(
                waiter.join().unwrap().unwrap().is_none(),
                "given up, it took nothing"
            );
        });
        assert_eq!(said.into_inner().unwrap(), [short.short().unwrap()]);
        let held = p.try_take().unwrap().unwrap();
        let mut said = Vec::new();
        let tries = std::cell::Cell::new(0);
        assert!(
            wait_for_slot(
                &p,
                &Memory::default,
                0,
                &|| {
                    tries.set(tries.get() + 1);
                    tries.get() > 2
                },
                &mut |w| said.push(w)
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(said, [waiting_line(1)], "the full pool said once");
        drop(held);
        let _ = std::fs::remove_dir_all(p.dir().parent().unwrap());
    }

    #[test]
    fn the_waiting_line_says_how_many_slots_are_in_use() {
        assert_eq!(waiting_line(2), "waiting for a build slot (2 in use)\n");
    }
}
