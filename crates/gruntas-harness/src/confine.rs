//! What the commands of a turn held to a chat's limits run in (Direction
//! D13, as amended on 2026-12-27): the allow list that lets a session
//! started from a chat run any command without asking, in a project the
//! person authorized (`start_settings::ChatOptIns`).
//!
//! **The same fence for both harnesses**, a teammate's
//! (`sync::teammates::sandbox`) with the rest of the machine added
//! ([`prepare`]): the person's whole home, gruntas's, the clone and every
//! other worktree, every directory at the top of the file system that is
//! not the system's own ([`SYSTEM`]: so `/tmp`, `/run`, `/var`, `/srv`,
//! `/mnt`, another user's home) and each clone this machine trusts are
//! hidden whole; read back are only the session's worktree, its
//! repository's git directory, the toolchain, and a home of the commands'
//! own (`Fence::scratch`).
//!
//! - **pi** has no sandbox: `pi::PiEngine` lays gruntas's own over the
//!   fence (`sandbox::Plan::over`), and hands it a way out to the public
//!   internet as a socket (`egress::public_socket`), since it shares no
//!   network with this machine.
//! - **Claude Code** holds its commands to the fence in its own sandbox
//!   (`launch::claude_fence`), its network through `egress::public`. Its
//!   settings are asked for, not known to hold: an organisation's settings
//!   can take a command out of the sandbox, and so did
//!   `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB=1` (seen with 2.1.347). So every
//!   command it runs is one [`Shell`] line, which **proves the sandbox
//!   first, from inside**: it runs nothing where it can see the file
//!   gruntas keeps in its own hidden home ([`CANARY`]), or one of the
//!   person's logins or the clone's own files (`Shell::unseen`). It then
//!   clears the environment, which holds the harness's login, to an allow
//!   list, and replaces the shell that held it, so no process there still
//!   has it. That sandbox opens the clone's whole git directory to a linked
//!   worktree's commands, so Claude Code itself is started in one of
//!   gruntas's that binds of git's directories what pi's does and changes
//!   nothing else (`sandbox::GitHold`), which the line proves too.
//! - **Codex** runs a command gruntas allows outside its sandbox, so none
//!   is allowed unasked there (`Commands::Ask`). The plain reads it runs
//!   without asking stay in its sandbox, held to the same fence
//!   ([`Place::whole_fence`]).
//!
//! What runs outside the sandbox reads nothing a command left for it: Claude
//! Code loads no project file itself (`Policy::claude_setting_sources`), pi
//! no context file that leads out of the worktree, and gruntas starts no MCP
//! server that is a program (`Compat::without_programs`).
//!
//! What no mount hides, the kernel's key store first, each harness is started
//! without (`syscalls`).
//!
//! **Fail closed.** Where any part of this cannot be laid out, [`prepare`]
//! says why, and every command is asked about (`Commands::Ask`), the
//! question saying why too. `gruntas trust --chat` says it beforehand,
//! where it can be known without a worktree ([`asks_because`]). A clone
//! whose git config or reflog carries a login (a token in a remote's URL)
//! is one such case: the worktree's git reads those files, so they cannot
//! be hidden.

use crate::launch::{Fence, Shell};
use crate::permissions::profile::Commands;
use crate::protocol::WireApi;
use crate::sandbox;
use gruntas_client::direction::Harness;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

/// The directories at the top of a Linux file system that hold the system,
/// not anyone's files: what a command needs to run at all. Every other one
/// is hidden.
const SYSTEM: [&str; 18] = ["bin", "boot", "dev", "etc", "gnu", "lib", "lib32", "lib64", "libx32", "nix", "opt", "proc", "sbin", "snap", "sys", "usr", "lost+found", "efi"];

/// Of the toolchain a teammate's fence reads back, what holds the packages
/// other projects fetched, a private one's source among them. The commands
/// have caches of their own (`Fence::scratch`), and read none of these.
const CACHES: [&str; 3] = [".cargo/registry", ".cargo/git", "go/pkg/mod"];

/// The file in the gruntas home a confined command must not see.
pub const CANARY: &str = "sandbox-check";

/// Where a home keeps logins beside `sandbox::CREDENTIALS`.
const LOGINS: [&str; 4] = [".git-credentials", ".netrc", ".npmrc", ".config/git/credentials"];

/// What Claude Code's sandbox lays over the top of the worktree so no
/// command makes one: a device where no file is, which `git add -A` stops
/// at. Git is told to pass over each that is not tracked (2.1.347's).
const MASKED: [&str; 14] = [".bash_profile", ".bashrc", ".claude", ".gitconfig", ".gitmodules", ".idea", ".mcp.json", ".profile", ".ripgreprc", ".vscode", ".zprofile", ".zshrc", ".zshenv", ".zlogin"];

/// `git` as a confined command's bash runs it, handed in as an exported
/// function: no file a command could change for the next one.
///
/// After every commit git deletes the refs of a merge or a pick it ended
/// (`AUTO_MERGE` always, there or not), and to delete any ref it first locks
/// the clone's `packed-refs`, which is read-only here and stays so. No
/// setting turns that off (2.56), so the commit is made, the refs stay, and
/// git prints an error a model takes for the commit's. This deletes them,
/// which are the worktree's own files, and says nothing. Where the commit
/// failed, the error is a hook's, and is said.
const GIT: &str = r#"() {
  local n=1
  while :; do
    case "${!n-}" in
      -C|-c|--git-dir|--work-tree|--namespace) n=$((n+2));;
      -*) n=$((n+1));;
      *) break;;
    esac
  done
  if [ "${!n-}" != commit ]; then command git "$@"; return; fi
  (
    set +eux
    { command git "$@" 2>&1 >&3 3>&- | (
      s=0
      while IFS= read -r l || [ -n "$l" ]; do
        case "$l" in *"/packed-refs.lock'"*) s=1;; *) printf '%s\n' "$l" >&2;; esac
      done
      exit $s
    ); s=("${PIPESTATUS[@]}"); } 3>&1
    if [ "${s[1]}" = 1 ]; then
      if [ "${s[0]}" = 0 ]; then
        d=$(command git "${@:1:n-1}" rev-parse --absolute-git-dir) && rm -f "$d/CHERRY_PICK_HEAD" "$d/REVERT_HEAD" "$d/AUTO_MERGE"
      else
        echo "error: packed-refs could not be locked: the clone's git directory is read-only here" >&2
      fi
    fi
    exit "${s[0]}"
  )
}"#;

/// Where a turn runs, and what is known of this machine.
pub struct Place<'a> {
    pub gruntas_home: &'a Path,
    /// The person's home.
    pub home: &'a Path,
    pub env: &'a dyn Fn(&str) -> String,
    /// The session's worktree.
    pub cwd: &'a Path,
    /// What the turn's commands get beyond gruntas's own (`TurnContext::env`).
    pub turn_env: &'a [(String, String)],
}

impl Place<'_> {
    fn worktrees(&self) -> Option<PathBuf> {
        gruntas_api::home::worktrees_root(self.env)
    }

    /// The teammate's fence around this session (`teammates::sandbox`),
    /// with nothing of gruntas's added: what a turn that is not `prepare`d
    /// is still held to.
    pub fn fence(&self) -> Fence {
        let reach = crate::sync::teammates::reach(self.cwd);
        let clone = reach.get(1).and_then(|c| c.parent()).map(Path::to_path_buf);
        let from: Vec<PathBuf> = clone.into_iter().chain(self.worktrees()).collect();
        crate::sync::teammates::sandbox(self.gruntas_home, Some(self.home), self.env, &reach, &from)
    }

    /// `fence` with the rest of the machine hidden too: every directory at
    /// the top of the file system that is not the system's, and each clone
    /// this machine trusts. Of the person's toolchain, none of the package
    /// caches (`CACHES`).
    pub fn whole_fence(&self) -> Fence {
        let mut fence = self.fence();
        let trusted = crate::trust::Store::new(Some(self.gruntas_home.join(crate::trust::FILE)), None).recorded().unwrap_or_default();
        for h in system_roots(Path::new("/")).into_iter().chain(trusted) {
            // Never one the worktree's own files are read from (a trusted `/usr`).
            let holds_system = SYSTEM.iter().any(|s| Path::new("/").join(s).starts_with(&h));
            if h.is_dir() && !holds_system && !fence.hidden.iter().any(|o| h.starts_with(o)) {
                fence.hidden.retain(|o| !o.starts_with(&h));
                fence.hidden.push(h);
            }
        }
        fence.tools.retain(|t| !CACHES.iter().any(|c| t.ends_with(c)));
        fence
    }

    /// The root of the clone this session's worktree is of, as `gruntas
    /// trust` names it: read from what links the two, which no command of
    /// the session can write.
    pub fn clone_root(&self) -> Option<PathBuf> {
        let (common, _) = sandbox::linked_worktree(self.cwd, &self.worktrees()?)?;
        (common.file_name()? == ".git").then(|| common.parent().map(Path::to_path_buf)).flatten()
    }
}

/// What a turn held to a chat's limits runs in.
#[derive(Debug, Clone, Default)]
pub struct Held {
    /// None, the gruntas home's alone.
    pub fence: Option<Fence>,
    /// The commands it runs there unasked.
    pub commands: Commands,
    /// Why none does, for `Commands::Ask`: what the person asked is told.
    pub why: Option<String>,
}

impl Held {
    fn asks(fence: Option<Fence>, why: String) -> Held {
        Held { fence, commands: Commands::Ask, why: Some(why) }
    }
}

/// The fence a turn at `place`, held to a chat's limits, runs in, and the
/// commands it runs there unasked (D13 as amended on 2026-12-27): any, for a
/// session started from a chat (`from_chat`) whose project's authorization
/// stands as this turn begins; the safe profile's list, once it ran out, and
/// for a chat's turn of a session started elsewhere. None where they cannot
/// be confined, or on a harness that cannot be shown to (Codex, which runs a
/// command gruntas allows outside its sandbox; the plain reads it never asks
/// about stay in it, behind the whole fence).
///
/// Reads the clone's reflogs and runs git and bubblewrap: not for an async
/// runtime's thread.
pub fn turn(place: &Place, harness: Harness, wire: WireApi, from_chat: bool) -> Held {
    let pi = harness == Harness::Pi;
    if !confinable(harness, wire) {
        return Held::asks(Some(place.whole_fence()), "Codex runs an allowed command outside its sandbox".into());
    }
    match prepare(place, !pi) {
        Ok(fence) => {
            let authorized = || place.clone_root().is_some_and(|root| crate::start_settings::ChatOptIns::new(place.gruntas_home).opted_in(&root));
            Held { fence: Some(fence), commands: if from_chat && authorized() { Commands::Any } else { Commands::Listed }, why: None }
        }
        // pi's sandbox is gruntas's own either way.
        Err(why) => Held::asks((!pi).then(|| place.fence()), why),
    }
}

/// Whether the commands of a session started on `harness` can be held to
/// this module's fence, its turn on an instance of `wire`: pi's always, whose
/// sandbox is gruntas's own whosever account its model is on; else Claude
/// Code's alone.
fn confinable(harness: Harness, wire: WireApi) -> bool {
    harness == Harness::Pi || wire == WireApi::ClaudeCode
}

/// Whether this machine can confine commands at all, on Claude Code
/// (`claude`) or pi, with the programs on `path`; or why not, and what to do.
fn machine(path: &str, claude: bool) -> Result<(), String> {
    sandbox::enforcer().map_err(|e| e.split(", or run without --sandbox").next().unwrap_or_default().to_string())?;
    if crate::instances::find_binary("socat", path).is_none() {
        return Err("the sandbox needs socat, which is not installed. Install it with apt install socat, dnf install socat or pacman -S socat".into());
    }
    if claude { sandbox::nests() } else { Ok(()) }
}

/// Whether no login is where a session in a worktree of `common` could read
/// it, or where it is, and what to do. A config that cannot be looked in (a
/// link, say) is refused as that, not as one with a login.
fn no_login(common: &Path) -> Result<(), String> {
    for git in git_dirs(common) {
        for name in ["config", "config.worktree"] {
            let f = git.join(name);
            if f.symlink_metadata().is_err() {
                continue;
            }
            let text = sandbox::read_small(&f).ok_or_else(|| format!("the project's git config ({name}) is not a regular file that can be read as text, so whether a login is in it is not known. Put a plain file in its place"))?;
            if carries_login(&text) {
                return Err("the project's git config carries a login, which its sessions could read. Take it out (a name or token in a remote's address, most often) and let git's credential helper keep it".into());
            }
        }
        if logs_login(&git.join("logs")) {
            return Err("the project's git reflog carries a login, which its sessions could read (git keeps the address a pull was given). Take that line out of the clone's .git/logs".into());
        }
    }
    Ok(())
}

/// Why every command of a session is asked about, and on which harnesses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asks {
    pub why: String,
    /// On Claude Code alone: pi's commands still run unasked.
    pub claude_only: bool,
}

/// Why every command of a session started from a chat in the clone at `root`
/// would be asked about here, on Claude Code and pi or on Claude Code alone,
/// as far as is known before one starts; None where nothing says so.
pub fn asks_because(root: &Path, path: &str) -> Option<Asks> {
    // What stops both first.
    if let Err(why) = machine(path, false).and_then(|()| no_login(&root.join(".git"))) {
        return Some(Asks { why, claude_only: false });
    }
    machine(path, true).err().map(|why| Asks { why, claude_only: true })
}

/// The fence `place`'s commands run in unasked, on Claude Code (`claude`)
/// or pi: made, its directories too, or why it cannot be.
pub fn prepare(place: &Place, claude: bool) -> Result<Fence, String> {
    machine(&(place.env)("PATH"), claude)?;
    let root = place.worktrees().ok_or("no home directory to keep the sandbox's files under")?;
    let (common, admin) = sandbox::linked_worktree(place.cwd, &root).ok_or("the session does not run in a worktree gruntas made")?;
    no_login(&common)?;
    let name = place.cwd.file_name().and_then(|n| n.to_str()).ok_or("the worktree has no name")?.to_string();
    let worktree = sandbox::ManagedWorktree { common, admin, hex: name.clone() };
    worktree.own_config()?;
    let boxes = root.parent().ok_or("the worktrees have no directory")?.join(crate::worktree::CONFINED);
    // A package cache can take long to delete: no turn waits for it.
    let (old, worktrees) = (boxes.clone(), root.clone());
    std::thread::spawn(move || tidy(&old, &worktrees));
    let scratch = own_dir(&boxes, &name)?;
    for d in ["home", "tmp"] {
        // The session's to write, so only made, never followed or changed.
        match std::fs::create_dir(scratch.join(d)) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(format!("the sandbox's home could not be made: {e}")),
            _ => {}
        }
    }

    let mut fence = place.whole_fence();
    fence.scratch = vec![scratch.clone()];
    let env = commands_env(place, &fence, &scratch);
    let canary = place.gruntas_home.join(CANARY);
    std::fs::write(&canary, "A session started from a chat runs its commands only where it cannot see this file.\n").map_err(|e| format!("the sandbox's check could not be written: {e}"))?;
    let agent = PathBuf::from((place.env)("SSH_AUTH_SOCK"));
    let own = place.clone_root().and_then(|root| clones_own(&root));
    let unseen = sandbox::CREDENTIALS.iter().chain(&LOGINS).map(|l| place.home.join(l)).chain(agent.is_absolute().then_some(agent)).chain(own).filter(|l| l.exists()).collect();
    let mut shell = Shell { canary, unseen, scratch, env, tmp: PathBuf::new(), git: None };
    if claude {
        shell.tmp = own_dir(Path::new("/tmp"), &tmp_name(&name))?;
        fence.scratch.push(shell.tmp.clone());
        // Made once, never written through what a command put there.
        let ignored = shell.scratch.join("gitignore");
        if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(&ignored) {
            let lines: String = MASKED.iter().map(|m| format!("/{m}\n")).collect();
            std::io::Write::write_all(&mut f, lines.as_bytes()).map_err(|e| format!("the sandbox's directory could not be written: {e}"))?;
        }
        shell.env.extend([
            ("GIT_CONFIG_COUNT", "2".to_string()),
            ("GIT_CONFIG_KEY_0", "core.excludesFile".into()),
            ("GIT_CONFIG_VALUE_0", ignored.display().to_string()),
            // A commit's own `git gc` would only say it cannot write there.
            ("GIT_CONFIG_KEY_1", "maintenance.auto".into()),
            ("GIT_CONFIG_VALUE_1", "false".into()),
        ].map(|(k, v)| (k.to_string(), v)));
        shell.git = Some(worktree.hold(place.cwd, Some(place.home))?);
        // An organisation's own network rules are Claude Code's to apply.
        if !crate::launch::managed_network() {
            fence.egress = Some(crate::egress::public().map_err(|e| format!("the sandbox's way out could not be opened: {e}"))?);
        }
    }
    fence.shell = Some(shell);
    Ok(fence)
}

/// The directories at the top of `root` that are not the system's.
fn system_roots(root: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && !SYSTEM.iter().any(|s| e.file_name() == *s))
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

/// A file or directory of the clone at `root` that is its own, not git's:
/// one the fence hides whatever hides the person's logins, so that seeing
/// it says the clone (and what is beside it) can be read.
fn clones_own(root: &Path) -> Option<PathBuf> {
    std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n != ".git")).min()
}

/// Every git directory a session in a worktree of `common` can read: the
/// repository's, each of its worktrees', and each submodule's, which is
/// nested where its name has a slash or it has submodules of its own (the
/// directories on the way to one are listed too).
fn git_dirs(common: &Path) -> Vec<PathBuf> {
    let dirs = |d: PathBuf| std::fs::read_dir(d).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path());
    let mut out = Vec::new();
    let mut stack = vec![common.to_path_buf()];
    while let Some(git) = stack.pop() {
        // A git directory, or one on the way to a submodule's.
        let own = git.join("HEAD").symlink_metadata().is_ok();
        match own {
            true => stack.extend([git.join("modules")].into_iter().chain(dirs(git.join("worktrees"))).filter(|d| d.is_dir())),
            false => stack.extend(dirs(git.clone())),
        }
        out.push(git);
    }
    out
}

/// Whether a reflog under `logs` holds a login in a URL: git writes there
/// the whole line of a `git pull https://name:token@host/…`.
fn logs_login(logs: &Path) -> bool {
    let mut stack = vec![logs.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(t) if t.is_file() && std::fs::read(e.path()).is_ok_and(|b| String::from_utf8_lossy(&b).lines().any(url_login)) => return true,
                _ => {}
            }
        }
    }
    false
}

/// Whether `line` holds a URL with a login in it: any name in an http one,
/// where a token may stand for it, and a password in any other.
fn url_login(line: &str) -> bool {
    let line = line.replace('"', "");
    line.match_indices("://").any(|(i, _)| {
        let host = line[i + 3..].split(['/', '?', '#', '\'', ']']).next().unwrap_or_default().split(char::is_whitespace).next().unwrap_or_default();
        let scheme = line[..i].to_ascii_lowercase();
        let http = scheme.ends_with("http") || scheme.ends_with("https");
        host.rsplit_once('@').is_some_and(|(who, _)| http || who.contains(':'))
    })
}

/// Whether a git config's `text` holds a login: one in a URL (`url_login`)
/// or a proxy's address, a value whose key says it is one, a helper that prints one or keeps
/// them in a file it names, or an include of a file beside it, which could.
fn carries_login(text: &str) -> bool {
    let mut include = false;
    // A value goes on past a line's end after a backslash.
    text.replace("\\\r\n", "").replace("\\\n", "").lines().map(|l| l.trim().to_ascii_lowercase()).any(|l| {
        let in_url = url_login(&l);
        let mut l = l.as_str();
        if l.starts_with('[') {
            include = l.starts_with("[include");
            // A key may follow its section on one line.
            if let Some((_, key)) = l.rsplit_once(']').filter(|(_, k)| k.contains('=')) {
                l = key.trim();
            }
        }
        let Some((key, value)) = l.split_once('=').filter(|_| !l.starts_with('[')).map(|(k, v)| (k.trim(), v.trim().trim_matches('"'))) else { return in_url };
        let secret = ["token", "pass", "secret", "extraheader", "apikey", "api-key"].iter().any(|w| key.contains(w)) || (key.contains("proxy") && value.contains('@'));
        let beside = (!value.starts_with(['/', '~']) && !value.starts_with("..")) || value.contains(".git/");
        in_url || secret || (key == "helper" && (value.contains("password") || value.contains("--file"))) || (include && key == "path" && beside)
    })
}

/// `name` in `dir`, a directory of this user's own that no one else enters:
/// made, or found to be one. A link, or another user's, is refused.
fn own_dir(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let at = dir.join(name);
    let failed = |e: std::io::Error| format!("the sandbox's directory could not be made: {e}");
    if !dir.is_dir() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(failed)?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(&at) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(failed(e)),
        _ => {}
    }
    let m = std::fs::symlink_metadata(&at).map_err(failed)?;
    // SAFETY: getuid has no preconditions and cannot fail.
    if !m.is_dir() || m.uid() != unsafe { libc::getuid() } || m.mode() & 0o077 != 0 {
        return Err("the sandbox's directory is not this user's own".into());
    }
    at.canonicalize().map_err(failed)
}

/// Where Claude Code keeps the temporary files of the session in the
/// worktree `name`: this user's own, and short (`Shell::tmp`).
fn tmp_name(name: &str) -> String {
    // SAFETY: getuid has no preconditions and cannot fail.
    format!("gruntas-{}-{name}", unsafe { libc::getuid() })
}

/// Removes the homes in `boxes` whose worktree, under `root`, is gone, and
/// the temporary files beside them.
fn tidy(boxes: &Path, root: &Path) {
    // The homes first: one made since has its worktree made before it.
    let boxes: Vec<std::fs::DirEntry> = std::fs::read_dir(boxes).into_iter().flatten().flatten().collect();
    let repos: Vec<PathBuf> = std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.path()).collect();
    for b in boxes {
        if b.file_type().is_ok_and(|t| t.is_dir()) && !repos.iter().any(|r| r.join(b.file_name()).is_dir()) {
            // A package cache makes its directories read-only.
            sandbox::open_tree(&b.path());
            let _ = std::fs::remove_dir_all(b.path());
            let _ = std::fs::remove_dir_all(Path::new("/tmp").join(tmp_name(&b.file_name().to_string_lossy())));
        }
    }
}

/// The whole environment of a confined command: the sandbox's allow list
/// (`sandbox::env`), a home of its own, the toolchain the fence reads back,
/// who its commits are by, and the turn's own.
fn commands_env(place: &Place, fence: &Fence, scratch: &Path) -> Vec<(String, String)> {
    let mut env: std::collections::BTreeMap<String, String> = sandbox::env().into_iter().collect();
    let home = scratch.join("home");
    let mut set = |k: &str, v: String| {
        env.insert(k.into(), v);
    };
    set("HOME", home.display().to_string());
    set("TMPDIR", scratch.join("tmp").display().to_string());
    // A cargo home of its own: the person's is not writable, so nothing
    // new could be fetched into it, and its config may hold a token.
    set("CARGO_HOME", home.join(".cargo").display().to_string());
    if let Some(r) = fence.tools.iter().find(|t| t.ends_with(".rustup")) {
        set("RUSTUP_HOME", r.display().to_string());
    }
    // Node's own `fetch` takes the proxy only when told to.
    set("NODE_USE_ENV_PROXY", "1".into());
    let config = [("HOME", Some(place.home.as_os_str().to_owned())), ("XDG_CONFIG_HOME", Some((place.env)("XDG_CONFIG_HOME")).filter(|v| !v.is_empty()).map(Into::into))];
    if let Some((name, email)) = sandbox::git_identity(place.cwd, &config) {
        for who in ["AUTHOR", "COMMITTER"] {
            set(&format!("GIT_{who}_NAME"), name.clone());
            set(&format!("GIT_{who}_EMAIL"), email.clone());
        }
    }
    set("BASH_FUNC_git%%", GIT.into());
    for (k, v) in place.turn_env {
        set(k, v.clone());
    }
    // mise's shims cannot run without its config, which is hidden, so the
    // tools they lead to are on the path themselves.
    let installs = place.home.join(".local/share/mise/installs");
    let mut path: Vec<String> = std::fs::read_dir(&installs).into_iter().flatten().flatten().map(|e| e.path().join("latest/bin")).filter(|b| b.is_dir()).map(|b| b.display().to_string()).collect();
    path.sort();
    path.extend(env.get("PATH").cloned());
    env.insert("PATH".into(), path.join(":"));
    env.into_iter().collect()
}

#[cfg(all(test, target_os = "linux"))]
#[path = "confine_tests.rs"]
mod tests;
