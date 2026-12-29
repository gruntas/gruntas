//! The OS sandbox (R-PERM-3): the boundary a permission prompt is not.
//! A command the `bash` tool runs is started inside it, so what the
//! command does — and whatever it starts — meets the kernel's refusal,
//! not gruntas's judgement of a command line it cannot fully read.
//!
//! What it lets a command see is allowed, not listed: the person's home
//! is replaced by an empty directory, and only the workspace and the Rust
//! toolchain's homes (read-only) are bound back into it. A home's
//! credentials live in more dotfiles than any list names, and under
//! `workspace`, which keeps the network, a readable `~/Documents` would be
//! as good a channel out as a readable `~/.ssh`.
//!
//! Three named profiles:
//!
//! - **workspace**: the working directory and the directories the
//!   settings add are writable; the rest of the file system outside the
//!   home is read-only; the network is on, the resolver with it.
//! - **read-only**: nothing is writable but a private `/tmp`; no network,
//!   and no resolver.
//! - **strict**: the workspace is writable; no network, and no resolver.
//!
//! In every profile every `.git` in the workspace — nested repositories
//! and gitdir files included, found by searching it when a call runs — and
//! every hooks directory a repository's `core.hooksPath` names inside it
//! stay read-only, as do `.claude`, `.codex` and `.gruntas` at its top and
//! the settings directories inside it; a `.git` a command creates is
//! removed after the call. A command that could write `.git/hooks` or
//! `.claude/settings.json` could run anything the next time git or an
//! agent starts.
//!
//! One workspace gets more: a worktree gruntas made for an agent (worktrees
//! WT4), which the agent must be able to commit in. A commit in a linked
//! worktree writes objects and refs into the repository's common git
//! directory, outside the workspace, so when the workspace is one
//! (`managed_worktree`) the plan binds the common directory read-only (it
//! may be in the hidden home), then `<common>/objects`, `refs/heads/gruntas`
//! and `logs/refs/heads/gruntas` (each made first if missing) and the
//! worktree's own admin directory writable, and then, read-only on top,
//! `objects/info`, whose `alternates` would have git outside the sandbox
//! read, and push, another repository's objects (the directory, not the
//! file: a fence on the file is undone by renaming its parent), the
//! worktree's `config.worktree` (made empty if missing, since git outside
//! the sandbox may run what it names while a command still runs), and
//! what in them decides
//! what runs or what another checkout is on: every other entry in
//! `refs/heads/gruntas` (another agent's branch), and this worktree's
//! `commondir`, `gitdir` and `modules`. The rest of
//! `refs` stays read-only, not just the branches checked out somewhere: a
//! fence on `refs/heads/main` inside a writable `refs` is undone by
//! renaming `refs/heads` and making a new one (a mount point cannot be
//! renamed, but its parent directory can), and a `refs/replace/<commit>`
//! changes what `main` shows and checks out in the main checkout without
//! moving it. Only the `gruntas/` reflogs are writable, not all of
//! `logs`, and the writable git directories are swept of anything that
//! is not a regular file or a directory before and after every call
//! (`sweep`; `objects` only at its top and in `pack` and `info`, where a
//! linked directory would take the objects git writes): git outside the
//! sandbox appends to a reflog in place, so a reflog a command replaced
//! with a symlink to `~/.bashrc` would have the person's next commit write
//! a line the agent chose there. So a command can make no tag, and no branch outside
//! `gruntas/`. `packed-refs` stays read-only for the second reason: a line
//! appended to it is a ref, and git never rewrites it in place anyway (it
//! writes `packed-refs.lock` beside it, in the read-only common directory).
//! The fences above are listed in `read_only` with `<common>/config`,
//! `hooks` and any `core.hooksPath` target, `info`, `HEAD`, `modules`,
//! `shallow`, every other worktree's admin directory and the worktree's
//! `.git` file, so the file tools hold them too. A write inside a writable
//! directory cannot get round a fence the same way: each fence's parent is
//! itself a mount point. Being under `gruntas_api::home::worktrees_root` is
//! not enough, since the environment names that directory: the worktree's
//! `.git` must lead to `<common>/worktrees/<name>` in a real common
//! directory outside the root, that admin directory must lead back to it,
//! and its branch must be `gruntas/<8 hex>`. Anything else — a person's own
//! linked worktree included — keeps the fences above, and so does a
//! worktree whose `HEAD` a command moves off its `gruntas/` branch, from the
//! next call on. The person's git identity is in their hidden home, so
//! `user.name` and `user.email` as git resolves them in the worktree are
//! read outside the sandbox and handed in as `GIT_AUTHOR_*` and
//! `GIT_COMMITTER_*`; the home's `.gitconfig` is never bound, since it can
//! hold credentials. Accepted: `objects` is writable, so a command can
//! rewrite an object file already there in place.
//!
//! `/tmp` is private to the call, and `/run` — where the ssh
//! agent, the session bus and the Docker socket live — is empty but for
//! the resolver under `workspace`. Cargo's registry credentials are hidden
//! in the cargo home in use and in `~/.cargo`; the toolchain homes are not
//! writable, so a build of what is already fetched works and a fetch does
//! not — the simpler of the safe choices. The command's environment is an
//! allowlist (`env`), it inherits no descriptor past stdio, and it runs in
//! a session, IPC, UTS and pid namespace of its own.
//!
//! It fails closed: a profile this machine cannot enforce refuses to run
//! anything, with a `fix`, rather than running unsandboxed. On Linux it is
//! bubblewrap (`bwrap`), probed by running it once, since a `bwrap` whose
//! user namespaces the kernel or AppArmor forbids is as good as none. On
//! macOS it will be Seatbelt (`sandbox-exec`), which is not built yet; on
//! Windows there is none. Both refuse.
//!
//! Inside a container (`By::Container`) the container holds the commands,
//! and gruntas adds only the file tools' fences.
//!
//! The file tools run in gruntas's own process, not in the sandbox: under
//! one they hold the same lines themselves (`permissions::scope::Scope::edit_path`,
//! `permissions::scope::Scope::path`, the same fences via `Plan::fences`), open exactly
//! the path they checked (`tools::exact`), and no rule, grant, person or
//! mode opens them.

use std::path::{Path, PathBuf};

/// A named sandbox policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Workspace,
    ReadOnly,
    Strict,
}

impl Profile {
    pub const NAMES: [&'static str; 3] = ["workspace", "read-only", "strict"];

    pub fn parse(s: &str) -> Option<Profile> {
        Some(match s {
            "workspace" => Profile::Workspace,
            "read-only" => Profile::ReadOnly,
            "strict" => Profile::Strict,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Profile::Workspace => "workspace",
            Profile::ReadOnly => "read-only",
            Profile::Strict => "strict",
        }
    }

    /// Whether the workspace may be written.
    pub fn writes(self) -> bool {
        self != Profile::ReadOnly
    }

    /// Whether the network is reachable.
    pub fn network(self) -> bool {
        self == Profile::Workspace
    }
}

/// What holds a session's tools to a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// bubblewrap, around every command; the file tools hold the same lines.
    Bubblewrap,
    /// The container gruntas runs in, which is the command's boundary: the
    /// commands run as they are, and the file tools hold the profile's
    /// lines themselves all the same — the container does not keep them
    /// out of `.git/hooks` or the person's credentials.
    Container,
}

/// A session's sandbox: its profile, and what enforces it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sandbox {
    pub profile: Profile,
    pub by: By,
}

/// Where a sandboxed command's home is: a directory of its private `/tmp`,
/// so what it keeps there — and what it would read there — is its own.
pub const HOME: &str = "/tmp/home";

/// Directories under the home holding what signs, logs in or decrypts as
/// the person: hidden in every profile.
pub(crate) const CREDENTIALS: [&str; 8] = [".ssh", ".gnupg", ".aws", ".azure", ".kube", ".docker", ".config/gcloud", ".config/gh"];

/// The directories inside a writable one that stay read-only: what git,
/// Claude Code, Codex and gruntas run what they name from.
const FENCED: [&str; 4] = [".git", ".claude", ".codex", ".gruntas"];

/// One sandbox, laid out: what a call may write, what it may only read,
/// what it may not see, and whether it reaches the network.
/// What a plan is laid out from, kept so it can be laid out again when a
/// call runs (`Plan::current`).
#[derive(Debug, Clone)]
struct Inputs {
    sandbox: Sandbox,
    cwd: PathBuf,
    roots: Vec<PathBuf>,
    readable: Vec<PathBuf>,
    protected: Vec<PathBuf>,
    secrets: Vec<PathBuf>,
    home: Option<PathBuf>,
    toolchains: Vec<(&'static str, PathBuf)>,
    worktrees: Option<PathBuf>,
    /// Where git finds the person's own config (`GIT_CONFIG_ENV`), as
    /// gruntas's environment names it: a gruntas worktree's identity is read
    /// with it.
    config_env: Vec<(&'static str, Option<std::ffi::OsString>)>,
    walk: Walk,
}

/// The variables that say where git reads the person's own config.
const GIT_CONFIG_ENV: [&str; 2] = ["HOME", "XDG_CONFIG_HOME"];

#[derive(Debug, Clone)]
pub struct Plan {
    inputs: Inputs,
    pub profile: Profile,
    /// Whether commands run inside bubblewrap; false inside a container,
    /// where only the file tools' own fences are gruntas's to add.
    pub kernel: bool,
    pub cwd: PathBuf,
    /// Bound read-write (read-only under the read-only profile).
    pub writable: Vec<PathBuf>,
    /// A gruntas worktree's common git directory (`managed_worktree`), in
    /// the order it is bound after `writable` and before `read_only`: the
    /// directory read-only, then what a commit writes in it (`true`)
    /// writable. Empty for every other workspace. Not the file tools' to
    /// write.
    pub git: Vec<(PathBuf, bool)>,
    /// The writable ones of `git` that git outside the sandbox later
    /// writes through — a reflog it appends to, a ref, the worktree's
    /// admin directory — swept of anything but regular files and
    /// directories before and after each call (`sweep`): each directory,
    /// and whether all of it (`true`) or only what is in it.
    pub swept: Vec<(PathBuf, bool)>,
    /// The person's `user.name` and `user.email` as git resolves them in a
    /// gruntas worktree, handed to its commands as `GIT_AUTHOR_*` and
    /// `GIT_COMMITTER_*`: the config that names them is in the hidden home.
    pub identity: Option<(String, String)>,
    /// Bound read-only over what `writable` and `git` opened: `.git` and
    /// its kind, and the settings directories that decide what runs.
    pub read_only: Vec<PathBuf>,
    /// Replaced by an empty directory.
    pub hidden: Vec<PathBuf>,
    /// The person's home, replaced by an empty one in every profile before
    /// what is allowed back is bound into it: default-deny, since what a
    /// home holds that signs or logs in as the person (`.git-credentials`,
    /// `.netrc`, `.npmrc`, an agent's login) is no list's to name.
    pub home: Option<PathBuf>,
    /// Directories bound read-only back into a hidden home: the skills and
    /// the toolchain homes.
    pub readable: Vec<PathBuf>,
    /// Why no command may run in this plan, when one may not: a workspace
    /// too large to search for every repository in it is refused, since a
    /// `.git` not found is a `.git` not fenced.
    pub refused: Option<String>,
    /// Every `.git` the workspace search found, as it found them: what
    /// `Unfenced` compares the workspace with after a call.
    pub repos: Vec<PathBuf>,
    /// The Rust toolchain's homes, as `RUSTUP_HOME` and `CARGO_HOME` name
    /// them (or `~/.rustup` and `~/.cargo`): readable, never writable, and
    /// named to the command, since its own `HOME` is private. Cargo's
    /// registry credentials in them stay hidden.
    pub toolchains: Vec<(&'static str, PathBuf)>,
    /// The allow list the plan is held to as well, for a session started
    /// from a chat (`Plan::over`).
    pub over: Option<Over>,
}

/// What `Plan::over` lays a plan over.
#[derive(Debug, Clone)]
pub struct Over {
    /// Replaced by an empty directory, or file, before anything is bound
    /// back in: the fence's hidden roots, whole.
    pub hidden: Vec<PathBuf>,
    /// The session's own, writable: its commands' home.
    pub scratch: Vec<PathBuf>,
    /// The commands' whole environment, in place of `env`'s.
    pub env: Vec<(String, String)>,
}

impl Plan {
    /// This plan held to `fence`'s allow list (`confine`): each of its
    /// hidden roots replaced by an empty one, only its toolchain and the
    /// workspace read back in them (not the person's skills, nor what a
    /// link in the worktree passes off as one), its scratch writable,
    /// `env` the commands' environment, and no network but what is handed
    /// in. The toolchain homes are not bound whole: a cargo home's config
    /// may hold a registry's token.
    pub fn over(mut self, fence: &crate::launch::Fence, env: Vec<(String, String)>) -> Plan {
        self.lay_over(Over { hidden: fence.hidden.clone(), scratch: fence.scratch.clone(), env }, fence.tools.clone());
        self
    }

    fn lay_over(&mut self, over: Over, tools: Vec<PathBuf>) {
        self.toolchains.clear();
        // Where the home is spelled through a link, only as it leads: a mount
        // on the link itself would be made outside the sandbox.
        let home = self.home.clone();
        self.readable = tools.into_iter().filter(|t| home.as_ref().is_none_or(|h| t.starts_with(h))).collect();
        self.over = Some(over);
    }

    /// The plan for `profile` over a session's reach: its working
    /// directory and added directories (`roots`), the skills it reads
    /// (`readable`), the settings directories it keeps (`protected`) and
    /// gruntas's home (`secrets`).
    pub fn new(sandbox: Sandbox, cwd: &Path, roots: &[PathBuf], readable: &[PathBuf], protected: &[PathBuf], secrets: &[PathBuf], home: Option<&Path>) -> Plan {
        Plan::new_in(sandbox, cwd, roots, readable, protected, secrets, home, &|k| std::env::var_os(k))
    }

    /// `new`, sharing `walk`, the workspace search of the turn the plan is
    /// for: its first call searches the workspace, and each later one
    /// sweeps what the first found for changes.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with(sandbox: Sandbox, cwd: &Path, roots: &[PathBuf], readable: &[PathBuf], protected: &[PathBuf], secrets: &[PathBuf], home: Option<&Path>, walk: Walk) -> Plan {
        let env = |k: &str| std::env::var_os(k);
        let (toolchains, worktrees, config_env) = (toolchains(home, &env), worktrees_root(&env), GIT_CONFIG_ENV.map(|k| (k, env(k))).to_vec());
        Plan::build(Inputs { sandbox, cwd: cwd.into(), roots: roots.into(), readable: readable.into(), protected: protected.into(), secrets: secrets.into(), home: home.map(Into::into), toolchains, worktrees, config_env, walk })
    }

    /// `new`, reading `RUSTUP_HOME`, `CARGO_HOME`, the worktrees root's
    /// variables and where git's own config is from `env`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_in(sandbox: Sandbox, cwd: &Path, roots: &[PathBuf], readable: &[PathBuf], protected: &[PathBuf], secrets: &[PathBuf], home: Option<&Path>, env: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Plan {
        let (toolchains, worktrees, config_env) = (toolchains(home, env), worktrees_root(env), GIT_CONFIG_ENV.map(|k| (k, env(k))).to_vec());
        Plan::build(Inputs { sandbox, cwd: cwd.into(), roots: roots.into(), readable: readable.into(), protected: protected.into(), secrets: secrets.into(), home: home.map(Into::into), toolchains, worktrees, config_env, walk: Walk::default() })
    }

    /// The plan laid out again, as the workspace and the home are now: a
    /// call's command and a file tool's check see the repositories, hooks
    /// directories and home entries there are when it runs, not those
    /// there were when the session's scope was made.
    pub fn current(&self) -> Plan {
        let mut plan = Plan::build(self.inputs.clone());
        if let Some(over) = &self.over {
            plan.lay_over(over.clone(), self.readable.clone());
        }
        plan
    }

    /// The worktree gruntas made that this plan is laid out in, whatever it
    /// has checked out: by the branch it is on, or, off one of gruntas's, by
    /// its admin directory's name, which is its branch's.
    fn held_worktree(&self) -> Option<ManagedWorktree> {
        let root = self.inputs.worktrees.as_deref()?;
        managed_worktree(&self.cwd, root).or_else(|| {
            let (common, admin) = linked_worktree(&self.cwd, root)?;
            let hex = admin.file_name()?.to_str()?.to_string();
            Some(ManagedWorktree { common, admin, hex })
        })
    }

    fn build(inputs: Inputs) -> Plan {
        let Inputs { sandbox, ref cwd, ref roots, ref readable, ref protected, ref secrets, ref home, ref toolchains, ref worktrees, ref config_env, ref walk } = inputs;
        let (cwd, home) = (cwd.as_path(), home.as_deref());
        // As they lead: a bind mount is of the real directory, and a
        // symlinked working directory would otherwise leave `.git` where
        // the mount never reaches.
        let canon = |d: &Path| d.canonicalize().unwrap_or_else(|_| d.to_path_buf());
        let mut writable: Vec<PathBuf> = Vec::new();
        for d in std::iter::once(cwd).chain(roots.iter().map(PathBuf::as_path)).map(canon) {
            if !writable.contains(&d) {
                writable.push(d);
            }
        }
        let mut read_only: Vec<PathBuf> = writable.iter().flat_map(|w| FENCED.iter().map(move |f| w.join(f))).collect();
        // Every repository in the workspace, nested ones too, and the hooks
        // directory each names: bound read-only, and fenced from the file
        // tools alike.
        let (fences, refused) = match walk.lock().unwrap_or_else(|e| e.into_inner()).repositories(&writable, home, None, false) {
            Ok(r) => (r, None),
            Err(why) => (Fences::default(), Some(why)),
        };
        let repos = fences.repos.clone();
        read_only.extend(fences.all());
        // A worktree gruntas made, as it is now: its common git directory's
        // parts a commit writes, the fences on top of them, and who the
        // commit is by.
        let (mut git, mut swept, mut identity) = (Vec::new(), Vec::new(), None);
        if let Some(w) = worktrees.as_deref().and_then(|r| managed_worktree(&writable[0], r)) {
            // A link a call left there (one that crashed, or ran before
            // the sweep after it) goes before this one binds anything.
            swept = w.swept();
            for (d, deep) in &swept {
                sweep(d, *deep, &mut Vec::new());
            }
            git = w.binds();
            read_only.extend(w.read_only(&writable[0], home));
            identity = git_identity(&writable[0], config_env);
        }
        // A settings directory outside the workspace is read-only already
        // (the root is bound read-only, the home is hidden); one inside it
        // is bound back read-only over the writable bind.
        read_only.extend(protected.iter().map(|d| canon(d)).filter(|d| writable.iter().any(|w| d.starts_with(w))));
        read_only.sort();
        read_only.dedup();
        let mut hidden: Vec<PathBuf> = home.map(|h| CREDENTIALS.iter().map(|c| canon(&h.join(c))).collect()).unwrap_or_default();
        let toolchains = toolchains.clone();
        // Cargo's registry credentials, in the cargo home in use and in the
        // default one (`credentials` is the older name of the same file).
        let cargo_homes: Vec<PathBuf> = toolchains.iter().filter(|(k, _)| *k == "CARGO_HOME").map(|(_, d)| d.clone()).chain(home.map(|h| canon(&h.join(".cargo")))).collect();
        hidden.extend(cargo_homes.iter().flat_map(|d| ["credentials.toml", "credentials"].map(|f| d.join(f))));
        hidden.extend(secrets.iter().map(|d| canon(d)));
        hidden.dedup();
        let profile = sandbox.profile;
        let home = home.map(canon);
        Plan {
            inputs: inputs.clone(),
            profile,
            kernel: sandbox.by == By::Bubblewrap,
            cwd: canon(cwd),
            writable,
            git,
            swept,
            identity,
            read_only,
            hidden,
            home,
            readable: readable.iter().map(|d| canon(d)).chain(toolchains.iter().map(|(_, d)| d.clone())).collect(),
            refused,
            repos,
            toolchains,
            over: None,
        }
    }

    /// Whether a read of `real` (a path as it leads) is one the sandbox
    /// would not let a command make: inside a hidden directory, or inside
    /// the home and outside every directory bound back into it.
    pub fn hides(&self, real: &Path) -> bool {
        if self.hidden.iter().any(|h| real.starts_with(h)) {
            return true;
        }
        let over = self.over.iter().flat_map(|o| &o.hidden);
        let scratch = self.over.iter().flat_map(|o| &o.scratch);
        self.home.iter().chain(over).any(|h| real.starts_with(h)) && !self.writable.iter().chain(&self.readable).chain(scratch).any(|w| real.starts_with(w))
    }

    /// Whether `real` is inside what the plan keeps read-only in the
    /// workspace: a repository's `.git`, a hooks directory one names, a
    /// settings directory. The file tools fence the same list the sandbox
    /// binds, so a command and a tool agree.
    pub fn fences(&self, real: &Path) -> bool {
        self.read_only.iter().any(|r| real.starts_with(r))
    }

    /// bubblewrap's arguments for the plan, before `--` and the command.
    /// Order matters: a later mount shadows an earlier one, so the
    /// read-only fences come after the writable binds they sit in, and the
    /// hidden directories after both.
    pub fn bwrap_args(&self) -> Vec<String> {
        let s = |p: &Path| p.to_string_lossy().into_owned();
        let mut a: Vec<String> = ["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--tmpfs", "/run"].map(String::from).to_vec();
        let network = self.profile.network() && self.over.is_none();
        if network {
            // The resolver `/etc/resolv.conf` leads to, where systemd or
            // NetworkManager keep it; nothing else of `/run` comes back.
            // `workspace` means the network is on.
            for r in ["/run/systemd/resolve", "/run/NetworkManager", "/run/resolvconf"] {
                a.extend(["--ro-bind-try".into(), r.into(), r.into()]);
            }
        } else if std::fs::symlink_metadata("/etc/resolv.conf").is_ok_and(|m| m.is_file()) {
            // No resolver at all: nss-resolve's socket stays in the empty
            // `/run`, and a resolv.conf that is a file is emptied (one that
            // leads into `/run` already leads nowhere).
            a.extend(["--ro-bind", "/dev/null", "/etc/resolv.conf"].map(String::from));
        }
        for h in self.over.iter().flat_map(|o| &o.hidden).filter(|h| h.canonicalize().is_ok_and(|c| c == **h)) {
            match h.is_dir() {
                true => a.extend(["--tmpfs".into(), s(h)]),
                // The ssh agent's socket, where no hidden directory holds it.
                false => a.extend(["--ro-bind".into(), "/dev/null".into(), s(h)]),
            }
        }
        if let Some(home) = &self.home {
            a.extend(["--tmpfs".into(), s(home)]);
            for r in &self.readable {
                a.extend(["--ro-bind-try".into(), s(r), s(r)]);
            }
        }
        for d in self.over.iter().flat_map(|o| &o.scratch) {
            a.extend(["--bind".into(), s(d), s(d)]);
        }
        let bind = if self.profile.writes() { "--bind" } else { "--ro-bind" };
        for w in &self.writable {
            a.extend([bind.into(), s(w), s(w)]);
        }
        // `-try`: a repository never logging refs has no `logs`.
        for (g, writes) in &self.git {
            let bind = if *writes && self.profile.writes() { "--bind-try" } else { "--ro-bind-try" };
            a.extend([bind.into(), s(g), s(g)]);
        }
        // `-try`: a fence that does not exist is not there to protect (and
        // `.git` is a file in a worktree, bound read-only all the same).
        for r in &self.read_only {
            a.extend(["--ro-bind-try".into(), s(r), s(r)]);
        }
        for h in &self.hidden {
            if h.is_dir() {
                a.extend(["--tmpfs".into(), s(h)]);
            } else if h.exists() {
                a.extend(["--ro-bind".into(), "/dev/null".into(), s(h)]);
            }
        }
        if !network {
            a.push("--unshare-net".into());
        }
        // Its own pid namespace, with bubblewrap as its first process: when
        // the call is killed, everything the command started goes with it.
        // The command's environment is the allowlist `env` names, nothing
        // inherited: no provider key, token or agent socket reaches it.
        a.push("--clearenv".into());
        for (k, v) in self.over.as_ref().map_or_else(env, |o| o.env.clone()) {
            a.extend(["--setenv".into(), k, v]);
        }
        for (k, d) in &self.toolchains {
            a.extend(["--setenv".into(), (*k).into(), s(d)]);
        }
        if let Some((name, email)) = &self.identity {
            for who in ["AUTHOR", "COMMITTER"] {
                a.extend(["--setenv".into(), format!("GIT_{who}_NAME"), name.clone()]);
                a.extend(["--setenv".into(), format!("GIT_{who}_EMAIL"), email.clone()]);
            }
        }
        a.extend(["--dir".into(), HOME.into()]);
        // A session of its own, so it cannot push keystrokes into the
        // terminal gruntas runs in (TIOCSTI); its own IPC, host name and
        // cgroup view.
        a.extend(["--new-session", "--unshare-ipc", "--unshare-uts", "--unshare-cgroup-try"].map(String::from));
        a.extend(["--unshare-pid", "--die-with-parent", "--chdir"].map(String::from));
        a.push(s(&self.cwd));
        a
    }
}

/// The fences a call found missing, which bubblewrap cannot bind
/// read-only because there is nothing to bind: a `.git` or `.claude` the
/// command creates would hold hooks that run the next time git or an agent
/// starts there. Whatever of them the call left behind is removed when
/// this is dropped — after the call, when its pid namespace, and so
/// everything it started, is gone — and named by `appeared`.
/// A repository nested anywhere in the workspace that the call created —
/// `git init` in a subdirectory, a clone — is removed the same way: the
/// workspace is searched again after the call for every `.git` it did not
/// have before.
///
/// A `.git` is known by its device and inode, not its path: a directory
/// holding a repository that a command renames (`mv sub moved`) keeps its
/// `.git`'s inode and is left alone, while one made new (`git init`, a
/// clone, a copy) has an inode the workspace did not have, and goes.
pub struct Unfenced {
    /// When the call started, by the change-time clock: a directory changed
    /// since is one the call may have locked.
    since: (i64, i64),
    missing: Vec<PathBuf>,
    swept: Vec<(PathBuf, bool)>,
    writable: Vec<PathBuf>,
    home: Option<PathBuf>,
    /// The repositories there were; none where they could not be told, and
    /// then none is removed.
    repos: Option<Vec<(u64, u64)>>,
    walk: Walk,
    /// The worktree of a turn held to a chat's limits, whose git directories
    /// are left with nothing git would follow (`ManagedWorktree::settle`).
    settled: Option<ManagedWorktree>,
}

/// A path's device and inode, not following a symlink.
fn identity(p: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(p).ok().map(|m| (m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        None
    }
}

impl Unfenced {
    /// What a turn of a confined Claude Code session at `cwd` leaves, whose
    /// commands run in Claude Code's own sandbox, not a plan's (`confine`),
    /// with git's directories held as a plan holds them
    /// (`GitHold`). Claude Code makes `.claude` for itself,
    /// and keeps what decides anything in it from its commands.
    pub fn by_a_turn(cwd: &Path, home: Option<&Path>) -> Unfenced {
        let plan = Plan::new(Sandbox { profile: Profile::Workspace, by: By::Bubblewrap }, cwd, &[], &[], &[], &[], home);
        let mut left = Unfenced::before(&plan).leaving(&cwd.join(".claude"));
        left.settled = plan.held_worktree();
        // A plan knows the worktree only by the branch it is on, which a
        // command can move it off: what it may write of git's is swept all
        // the same.
        if left.swept.is_empty()
            && let Some(w) = &left.settled
        {
            let git = w.binds();
            left.missing.extend(w.read_only(cwd, home).into_iter().filter(|p| !shut(&git, p) && std::fs::symlink_metadata(p).is_err()));
            left.swept = w.swept();
        }
        left
    }

    pub fn before(plan: &Plan) -> Unfenced {
        // Not what no command here could have made: a `packed-refs` or a
        // `shallow` that comes to the common git directory while the call
        // runs is the person's git's, and the branches it holds go with it.
        let missing = plan.read_only.iter().filter(|p| !(plan.kernel && shut(&plan.git, p)) && std::fs::symlink_metadata(p).is_err()).cloned().collect();
        let known = |repos: &[PathBuf]| repos.iter().filter_map(|r| identity(r)).collect();
        // A search that gave up names none: made again, to the end, or each
        // one there is would be taken for the call's.
        let repos = match &plan.refused {
            None => Some(known(&plan.repos)),
            Some(_) => plan.inputs.walk.lock().unwrap_or_else(|e| e.into_inner()).repositories(&plan.writable, plan.home.as_deref(), None, true).ok().map(|f| known(&f.repos)),
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        // A second early: a file system's change times may be coarser than
        // the clock read here.
        let since = (now.as_secs() as i64 - 1, now.subsec_nanos() as i64);
        Unfenced { since, missing, swept: plan.swept.clone(), writable: plan.writable.clone(), home: plan.home.clone(), repos, walk: plan.inputs.walk.clone(), settled: plan.over.as_ref().and_then(|_| plan.held_worktree()) }
    }

    /// Leaves `path` alone though it was not there: one the harness itself
    /// makes, and holds from its commands.
    pub fn leaving(mut self, path: &Path) -> Unfenced {
        let real = path.parent().and_then(|p| p.canonicalize().ok()).zip(path.file_name()).map(|(p, n)| p.join(n));
        self.missing.retain(|m| m != path && Some(m) != real.as_ref());
        self
    }

    /// Removes what appeared and says so; empty when nothing did. However
    /// many files there are now: a call that made more than a search looks
    /// at would keep the repository it hid among them.
    pub fn appeared(&mut self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for (d, deep) in std::mem::take(&mut self.swept) {
            sweep(&d, deep, &mut out);
        }
        if let Some(w) = self.settled.take() {
            w.settle(&mut out);
        }
        let mut gone = std::mem::take(&mut self.missing);
        let writable = std::mem::take(&mut self.writable);
        if let Some(known) = &self.repos
            && let Ok(now) = self.walk.lock().unwrap_or_else(|e| e.into_inner()).repositories(&writable, self.home.as_deref(), Some(self.since), true)
        {
            gone.extend(now.repos.into_iter().filter(|r| identity(r).is_none_or(|id| !known.contains(&id))));
        }
        for p in gone {
            let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
            // A call may have made it hard to remove: its directory or itself
            // read-only, or locked. What it made is the call's, so its bits
            // come back — the parent's too — before it goes.
            if let Some(parent) = p.parent() {
                grant(parent, 0o300);
            }
            if m.is_dir() {
                open_tree(&p);
            }
            // Not followed: a symlink is removed as a link, and a directory's
            // contents are removed without following the links in it.
            match if m.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) } {
                Ok(()) => out.push(p),
                Err(e) => eprintln!("gruntas: a sandboxed command left {} and it could not be removed ({e}). It may hold hooks git would run, so remove it yourself before running git there", p.display()),
            }
        }
        out
    }
}

impl Drop for Unfenced {
    fn drop(&mut self) {
        self.appeared();
    }
}

/// Entries the workspace search before a call looks at before it gives up —
/// and refuses the sandbox, since a repository it did not reach is one it
/// cannot fence. What a call left is searched for to the end
/// (`Unfenced::appeared`).
const WALK_BUDGET: usize = 400_000;

/// What the workspace search found: every `.git` (a directory, or a file
/// naming a git directory elsewhere), and each hooks directory a
/// repository's `core.hooksPath` names inside a writable root.
#[derive(Debug, Default)]
struct Fences {
    repos: Vec<PathBuf>,
    extra: Vec<PathBuf>,
}

impl Fences {
    fn all(self) -> impl Iterator<Item = PathBuf> {
        self.repos.into_iter().chain(self.extra)
    }
}

/// A turn's workspace search, shared by its calls: every directory it
/// read, known by its device, inode and change time, with what it held. A
/// later search stats each directory it knows and reads again only those
/// that changed — a file added, removed or renamed in a directory changes
/// its time — so an unchanged workspace costs a sweep of `stat`s,
/// and a `.git` made anywhere since is found. A repository's config (its
/// `core.hooksPath`) and a gitdir file are known the same way.
pub type Walk = std::sync::Arc<std::sync::Mutex<WalkCache>>;

#[derive(Debug, Default)]
pub struct WalkCache {
    dirs: std::collections::HashMap<PathBuf, Seen>,
    gits: std::collections::HashMap<PathBuf, (Stamp, Option<PathBuf>, Option<PathBuf>)>,
    /// A test's, for `WALK_BUDGET`.
    #[cfg(test)]
    budget: Option<usize>,
}

/// A directory or file as `stat` sees it, not following a symlink: its
/// device and inode, and its change time — which, unlike the modification
/// time, no command can set back (`touch -d` moves `mtime`, and moves
/// `ctime` forward in doing so).
type Stamp = (u64, u64, i64, i64);

fn stamp(p: &Path) -> Option<Stamp> {
    stamp_of(&std::fs::symlink_metadata(p).ok()?)
}

fn stamp_of(m: &std::fs::Metadata) -> Option<Stamp> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((m.dev(), m.ino(), m.ctime(), m.ctime_nsec()))
    }
    #[cfg(not(unix))]
    {
        let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        Some((0, 0, t.as_secs() as i64, t.subsec_nanos() as i64))
    }
}

/// What one directory held when it was read.
#[derive(Debug)]
struct Seen {
    stamp: Stamp,
    entries: usize,
    subdirs: Vec<PathBuf>,
    gits: Vec<(PathBuf, bool)>,
}

impl WalkCache {
    /// Every repository in each writable root, following no symlink and not
    /// descending into a `.git` (compared as the file tools compare it,
    /// case-folded, with Windows' trailing dots and spaces dropped).
    /// `since`, after a call: a directory of the user's own that the call
    /// changed and left unreadable or unsearchable is opened again first.
    /// Gives up past `WALK_BUDGET` unless the search is to be `whole`.
    fn repositories(&mut self, roots: &[PathBuf], home: Option<&Path>, since: Option<(i64, i64)>, whole: bool) -> Result<Fences, String> {
        let budget = WALK_BUDGET;
        #[cfg(test)]
        let budget = self.budget.unwrap_or(budget);
        let is_git = |n: &std::ffi::OsStr| n.to_string_lossy().trim_end_matches(['.', ' ']).eq_ignore_ascii_case(".git");
        let within = |p: &Path| roots.iter().any(|r| p.starts_with(r));
        let mut f = Fences::default();
        let mut seen = 0usize;
        let mut visited = std::collections::HashSet::new();
        for root in roots {
            let mut stack = vec![root.clone()];
            while let Some(dir) = stack.pop() {
                let Some(m) = std::fs::symlink_metadata(&dir).ok().filter(std::fs::Metadata::is_dir) else { continue };
                let Some(st) = searchable(&dir, m, since).and_then(|m| stamp_of(&m)) else { continue };
                if !self.dirs.get(&dir).is_some_and(|s| s.stamp == st) {
                    let Ok(rd) = std::fs::read_dir(&dir) else { continue };
                    let mut s = Seen { stamp: st, entries: 0, subdirs: Vec::new(), gits: Vec::new() };
                    // A bare repository's layout, which git finds as one
                    // when run inside it: `HEAD`, `objects` and `refs`.
                    let mut bare = 0;
                    for e in rd.flatten() {
                        s.entries += 1;
                        let Ok(t) = e.file_type() else { continue };
                        let name = e.file_name();
                        if (name == "HEAD" && t.is_file()) || ((name == "objects" || name == "refs") && t.is_dir()) {
                            bare += 1;
                        }
                        if is_git(&name) {
                            s.gits.push((e.path(), t.is_dir()));
                        } else if t.is_dir() {
                            s.subdirs.push(e.path());
                        }
                    }
                    if bare == 3 && !roots.contains(&dir) {
                        s.subdirs.clear();
                        s.gits = vec![(dir.clone(), true)];
                    }
                    self.dirs.insert(dir.clone(), s);
                }
                let s = &self.dirs[&dir];
                seen += s.entries;
                if !whole && seen > budget {
                    return Err(format!(
                        "the workspace holds more than {seen} files and directories, over the {budget} the sandbox searches for repositories to fence, so it cannot fence them all. Run gruntas in a smaller directory, or pass --sandbox off to run without the sandbox"
                    ));
                }
                stack.extend(s.subdirs.iter().cloned());
                let gits = s.gits.clone();
                visited.insert(dir.clone());
                for (p, is_dir) in gits {
                    // A git directory's config, or a gitdir file, as it is now.
                    let watched = if is_dir { p.join("config") } else { p.clone() };
                    let st = stamp(&watched).unwrap_or_default();
                    let fresh = self.gits.get(&p).is_some_and(|(s, _, _)| *s == st);
                    if !fresh {
                        let repo = dir.clone();
                        let gitdir = if is_dir { Some(p.clone()) } else { git_file_target(&p, &repo) };
                        let hooks = gitdir.as_deref().and_then(|g| hooks_path(g, &repo, home));
                        self.gits.insert(p.clone(), (st, gitdir.filter(|g| g != &p), hooks));
                    }
                    let (_, gitdir, hooks) = &self.gits[&p];
                    f.extra.extend(gitdir.iter().chain(hooks).filter(|g| within(g)).cloned());
                    f.repos.push(p);
                }
            }
        }
        // What is no longer there is forgotten, so the cache stays the size
        // of the workspace.
        self.dirs.retain(|d, _| visited.contains(d));
        let repos: std::collections::HashSet<&PathBuf> = f.repos.iter().collect();
        self.gits.retain(|g, _| repos.contains(g));
        Ok(f)
    }
}

/// A directory of the workspace the search may read and enter. After a
/// call, one of this user's that the call changed and left unreadable or
/// unsearchable — a command in the sandbox runs as the same user, so `chmod
/// 000` on a directory it made would hide a `.git` beneath it from the
/// search and from the removal after the call — gets its owner's read and
/// search bits back first. One the person locked before the call, or
/// another user's, is left as it is.
fn searchable(dir: &Path, m: std::fs::Metadata, since: Option<(i64, i64)>) -> Option<std::fs::Metadata> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let changed = since.is_some_and(|s| (m.ctime(), m.ctime_nsec()) >= s);
        if changed && m.mode() & 0o500 != 0o500 {
            return grant(dir, 0o500);
        }
    }
    let _ = (dir, since);
    Some(m)
}

/// `bits` added to the owner's on `dir`, a directory of this user's, through
/// a handle on it rather than its path, so a directory swapped for a link
/// meanwhile changes nothing the link leads to. Its metadata after; none
/// when it is not this user's directory, or could not be changed.
fn grant(dir: &Path, bits: u32) -> Option<std::fs::Metadata> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
        let held = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_DIRECTORY).open(dir).ok()?;
        let now = held.metadata().ok()?;
        // SAFETY: geteuid(2) has no failure and reads nothing.
        if !now.is_dir() || now.uid() != unsafe { libc::geteuid() } {
            return None;
        }
        if now.mode() & bits != bits {
            let at = Path::new("/proc/self/fd").join(std::os::fd::AsRawFd::as_raw_fd(&held).to_string());
            std::fs::set_permissions(&at, std::fs::Permissions::from_mode((now.mode() & 0o7777) | bits)).ok()?;
        }
        held.metadata().ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (dir, bits);
        None
    }
}

/// Every directory in the tree at `dir`, followed through no link, given
/// its owner's read, write and search bits, so the tree can be removed.
pub(crate) fn open_tree(dir: &Path) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if grant(&d, 0o700).is_none() {
            continue;
        }
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(e.path());
            }
        }
    }
}

/// A small regular file's text, read without following a symlink and
/// without blocking: the workspace is the model's to write, and a FIFO
/// named `.git` or `.git/config` must not hang the search.
pub(crate) fn read_small(p: &Path) -> Option<String> {
    use std::io::Read;
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NONBLOCK | libc::O_NOFOLLOW);
    let f = o.open(p).ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut s = String::new();
    f.take(1 << 20).read_to_string(&mut s).ok()?;
    Some(s)
}

/// Where a `.git` file (`gitdir: <path>`, a worktree's or a submodule's)
/// leads, resolved against the repository.
fn git_file_target(file: &Path, repo: &Path) -> Option<PathBuf> {
    let text = read_small(file)?;
    let target = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
    let p = if Path::new(target).is_absolute() { PathBuf::from(target) } else { repo.join(target) };
    Some(p.canonicalize().unwrap_or(p))
}

/// The hooks directory a git directory's config names (`core.hooksPath`),
/// read as text — git itself is not run in a repository a model may have
/// written — and resolved as git does: `~/` against the home, a relative
/// path against the repository's working tree.
fn hooks_path(gitdir: &Path, repo: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let text = read_small(&gitdir.join("config"))?;
    let mut core = false;
    let mut found = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            core = line.trim_start_matches('[').trim_end_matches(']').trim().eq_ignore_ascii_case("core");
            continue;
        }
        if let Some((k, v)) = line.split_once('=')
            && core
            && k.trim().eq_ignore_ascii_case("hookspath")
        {
            found = Some(v.trim().trim_matches('"').to_string());
        }
    }
    let v = found.filter(|v| !v.is_empty())?;
    let p = match v.strip_prefix("~/") {
        Some(rest) => home?.join(rest),
        None if Path::new(&v).is_absolute() => PathBuf::from(&v),
        None => repo.join(&v),
    };
    Some(gruntas_api::home::lexical(&p))
}

/// `gruntas_api::home::worktrees_root`, read from `env`.
fn worktrees_root(env: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    gruntas_api::home::worktrees_root(&|k| env(k).map(|v| v.to_string_lossy().into_owned()).unwrap_or_default())
}

/// A worktree gruntas made for an agent, as the sandbox opens it to a
/// commit: the repository's common git directory and the worktree's admin
/// directory in it, both as they lead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedWorktree {
    pub common: PathBuf,
    pub admin: PathBuf,
    /// The `<hex>` of its `gruntas/<hex>` branch.
    pub hex: String,
}

/// Whether `top`, a workspace, is a worktree gruntas made under `root`
/// (`gruntas_api::home::worktrees_root`), and where its git directories are.
/// The root is named by the environment, so being under it is not enough:
/// `top/.git` must be a gitdir file leading to `<common>/worktrees/<name>`,
/// that admin directory's `commondir` and `gitdir` must lead back to
/// `<common>` and to `top/.git`, `<common>` must be a git directory (its
/// `objects`, `refs` and `HEAD`) outside the root, and the worktree must
/// have a `gruntas/<8 hex>` branch checked out. Read as text, as everything
/// else here is: git is not run in a directory a model may have written.
pub fn managed_worktree(top: &Path, root: &Path) -> Option<ManagedWorktree> {
    let (common, admin) = linked_worktree(top, root)?;
    let branch = branch_of(&admin)?;
    let hex = branch.strip_prefix("refs/heads/gruntas/")?;
    (hex.len() == 8 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).then(|| ManagedWorktree { common, admin, hex: hex.to_string() })
}

/// `managed_worktree`'s common git directory and admin directory, whatever
/// it has checked out.
pub(crate) fn linked_worktree(top: &Path, root: &Path) -> Option<(PathBuf, PathBuf)> {
    let (top, root) = (top.canonicalize().ok()?, root.canonicalize().ok()?);
    if top == root || !top.starts_with(&root) {
        return None;
    }
    let admin = git_file_target(&top.join(".git"), &top).filter(|a| a.is_dir())?;
    let parent = admin.parent().filter(|p| p.file_name().is_some_and(|n| n == "worktrees"))?;
    let common = parent.parent()?.canonicalize().ok()?;
    if common.starts_with(&root) || top.starts_with(&common) {
        return None;
    }
    let real = common.join("objects").is_dir() && common.join("refs").is_dir() && read_small(&common.join("HEAD")).is_some();
    let leads = |file: &str, to: &Path| {
        let text = read_small(&admin.join(file))?;
        let p = admin.join(text.trim());
        p.canonicalize().ok().filter(|p| p == to)
    };
    if !real || leads("commondir", &common).is_none() || leads("gitdir", &top.join(".git")).is_none() {
        return None;
    }
    Some((common, admin))
}

/// The branch a git directory has checked out (`ref: refs/heads/…` in its
/// `HEAD`), when it names one plainly: no `..`, nothing absolute.
fn branch_of(gitdir: &Path) -> Option<String> {
    let text = read_small(&gitdir.join("HEAD"))?;
    let r = text.trim().strip_prefix("ref:")?.trim();
    let plain = r.starts_with("refs/heads/") && Path::new(r).components().all(|c| matches!(c, std::path::Component::Normal(_)));
    plain.then(|| r.to_string())
}

impl ManagedWorktree {
    /// What the sandbox binds of the common directory, in order: all of it
    /// read-only (it may be in the hidden home), then writable what a
    /// commit on `gruntas/<hex>` writes — objects, the `gruntas/` branches and
    /// their reflogs, and the worktree's own index, `HEAD` and logs in its
    /// admin directory. Not the rest of `logs`: git appends to a reflog
    /// outside the sandbox too, so one a command made a symlink would have
    /// the person's next commit append to whatever it leads to. The two
    /// `gruntas` directories are made here when missing, and left read-only
    /// when one is not a directory of its own. Nor `objects/info`, which a
    /// commit does not write: its `alternates` names other repositories
    /// whose objects git reads as this one's, so the daemon's push would
    /// send another project's. Made here when missing too, and `objects`
    /// left read-only whole where it cannot be held; and so with the admin
    /// directory and its `config.worktree` (`own_config`).
    fn binds(&self) -> Vec<(PathBuf, bool)> {
        let c = &self.common;
        let info = own_dir(c, "objects/info");
        let mut out = vec![(c.clone(), false), (c.join("objects"), info.is_some())];
        out.extend(info.map(|d| (d, false)));
        out.extend(["refs/heads/gruntas", "logs/refs/heads/gruntas"].into_iter().filter_map(|d| own_dir(c, d)).map(|d| (d, true)));
        let config = self.own_config();
        out.push((self.admin.clone(), config.is_ok()));
        out.extend(config.ok().map(|f| (f, false)));
        out
    }

    /// The worktree's `config.worktree`, made empty when missing: a missing
    /// one cannot be bound read-only, and git outside the sandbox, asked how
    /// the session is going while a turn runs, would run the filters one a
    /// command made names. Or why it cannot be held: a bind follows a link,
    /// and leaves the link itself to be replaced.
    pub(crate) fn own_config(&self) -> Result<PathBuf, String> {
        let at = self.admin.join("config.worktree");
        let made = std::fs::OpenOptions::new().write(true).create_new(true).open(&at);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.is_file() => Ok(at),
            Ok(_) => Err("the worktree's own git config (config.worktree) is not a regular file, so its commands could not be kept from changing it".into()),
            Err(e) => Err(format!("the worktree's own git config (config.worktree) could not be made, so its commands could not be kept from making one: {}", made.err().unwrap_or(e))),
        }
    }

    /// The writable directories `sweep` keeps to regular files and
    /// directories, and whether all of each: `binds`' whole, but of
    /// `objects` (thousands of files) only its top — the fan-out
    /// directories git writes new objects into — `pack` and `info`.
    fn swept(&self) -> Vec<(PathBuf, bool)> {
        let c = &self.common;
        let mut out: Vec<(PathBuf, bool)> = ["refs/heads/gruntas", "logs/refs/heads/gruntas"].iter().map(|d| (c.join(d), true)).collect();
        out.push((self.admin.clone(), true));
        out.extend(["objects", "objects/pack", "objects/info"].iter().map(|d| (c.join(d), false)));
        out
    }

    /// Leaves in the writable directories nothing that git run outside the
    /// sandbox would follow or run, as a turn held to a chat's limits ends:
    /// no ref that is another name for one outside `gruntas/` (`ref:
    /// refs/heads/main` in the session's branch would have a commit there
    /// move `main`), the worktree back on its own branch where its `HEAD`
    /// was one or is gone, and no rebase or `am` under way, whose next step
    /// can be a line to run. As `git rebase --quit` does, that leaves the
    /// commit the worktree is on.
    fn settle(&self, out: &mut Vec<PathBuf>) {
        for d in [self.common.join("refs/heads/gruntas"), self.admin.clone()] {
            sweep_but(&d, true, &leads_out, out);
        }
        grant(&self.admin, 0o300);
        for d in ["rebase-merge", "rebase-apply"].map(|d| self.admin.join(d)) {
            let Ok(m) = std::fs::symlink_metadata(&d) else { continue };
            if m.is_dir() {
                open_tree(&d);
            }
            match if m.is_dir() { std::fs::remove_dir_all(&d) } else { std::fs::remove_file(&d) } {
                Ok(()) => out.push(d),
                Err(e) => eprintln!("gruntas: a sandboxed command left {} and it could not be removed ({e}). It may name a command git would run, so remove it yourself before running git in that worktree", d.display()),
            }
        }
        // Made new, so written through nothing.
        let head = self.admin.join("HEAD");
        if head.symlink_metadata().is_err()
            && let Err(e) = std::fs::OpenOptions::new().write(true).create_new(true).open(&head).and_then(|mut f| std::io::Write::write_all(&mut f, format!("ref: refs/heads/gruntas/{}\n", self.hex).as_bytes()))
        {
            eprintln!("gruntas: {} could not be put back on its branch ({e})", head.display());
        }
    }

    /// What stays read-only on top of `binds`, the worktree at `top`: in
    /// the writable directories, every other `gruntas/` branch and what
    /// leads this worktree to its repository or runs in it (`commondir`,
    /// `gitdir`, `config.worktree`, a submodule's git directory); and,
    /// read-only already but fenced from the file tools too, what git runs
    /// and what another checkout is on. A missing one a command makes is
    /// removed after the call, as a missing `.git` is (`Unfenced`), where a
    /// command can make one (`shut`).
    fn read_only(&self, top: &Path, home: Option<&Path>) -> Vec<PathBuf> {
        let c = &self.common;
        let mut out: Vec<PathBuf> = ["config", "hooks", "info", "HEAD", "modules", "shallow", "packed-refs"].iter().map(|f| c.join(f)).collect();
        out.extend(hooks_path(c, top, home));
        out.extend(["config.worktree", "commondir", "gitdir", "modules"].iter().map(|f| self.admin.join(f)));
        out.push(top.join(".git"));
        let own = std::ffi::OsString::from(&self.hex);
        out.extend(std::fs::read_dir(c.join("refs/heads/gruntas")).into_iter().flatten().flatten().filter(|e| e.file_name() != own && e.file_type().is_ok_and(|t| t.is_file() || t.is_dir())).map(|e| e.path()));
        out.extend(std::fs::read_dir(c.join("worktrees")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.file_name() != self.admin.file_name()));
        out
    }
}

/// What a plan binds of git's, laid around a harness whose own sandbox opens
/// the whole common git directory to its commands (Claude Code's, for a
/// linked worktree): a bubblewrap that changes nothing else, and which the
/// harness's sandbox, made inside it, can only narrow. So the kernel keeps a
/// command from planting there what git would run or follow for the person (a
/// `rebase-merge` with a line to run, a branch over a packed one, a
/// `refs/replace`), and nothing has to be told afterwards from what the
/// person's own git made. Two are equal while one still holds for the
/// other: the same paths, the writable ones the same directories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHold {
    bwrap: PathBuf,
    /// The common git directory, which it holds read-only but for `binds`.
    pub common: PathBuf,
    /// In the order bound, `true` writable.
    binds: Vec<(PathBuf, bool)>,
    /// Those of `ManagedWorktree::binds` as they are on disk: the person's
    /// `git gc` packs the branches in one and takes it away empty, and a
    /// mount goes with its directory.
    there: Vec<Option<(u64, u64)>>,
}

impl GitHold {
    /// The program and arguments the harness's own command line follows. No
    /// `--die-with-parent`, which goes by the thread that started it: the
    /// harness's process group is stopped whole (`group`).
    pub fn command(&self) -> (&Path, Vec<std::ffi::OsString>) {
        let mut args: Vec<std::ffi::OsString> = ["--dev-bind", "/", "/", "--ro-bind"].map(Into::into).to_vec();
        args.extend([self.common.clone().into(), self.common.clone().into()]);
        for (at, writes) in &self.binds {
            // `-try`: another session's branch may have gone since.
            args.push(if *writes { "--bind-try" } else { "--ro-bind-try" }.into());
            args.extend([at.clone().into(), at.clone().into()]);
        }
        args.push("--".into());
        (&self.bwrap, args)
    }
}

impl ManagedWorktree {
    /// The hold on this worktree's git directories: `binds`, then read-only
    /// on top what there is of `read_only` in the writable ones.
    pub(crate) fn hold(&self, top: &Path, home: Option<&Path>) -> Result<GitHold, String> {
        let mut git = self.binds();
        let on_top: Vec<PathBuf> = self.read_only(top, home).into_iter().filter(|p| !shut(&git, p) && p.symlink_metadata().is_ok()).collect();
        git.retain(|(d, _)| *d != self.common);
        let there = git.iter().map(|(d, _)| identity(d)).collect();
        let binds = git.into_iter().chain(on_top.into_iter().map(|p| (p, false))).collect();
        Ok(GitHold { bwrap: enforcer()?.to_path_buf(), common: self.common.clone(), binds, there })
    }
}

/// Whether `git`, a plan's binds of a git directory, leaves `p` where no
/// command can write.
fn shut(git: &[(PathBuf, bool)], p: &Path) -> bool {
    git.iter().filter(|(d, _)| p.starts_with(d)).max_by_key(|(d, _)| d.components().count()).is_some_and(|(_, writes)| !writes)
}

/// `rel` under `base`, made when missing, when every part of it is a
/// directory and none a symlink: a bind follows a link, and a writable
/// one would then open wherever it leads.
fn own_dir(base: &Path, rel: &str) -> Option<PathBuf> {
    let d = base.join(rel);
    let _ = std::fs::create_dir_all(&d);
    let mut at = base.to_path_buf();
    for part in Path::new(rel).components() {
        at.push(part);
        if !std::fs::symlink_metadata(&at).is_ok_and(|m| m.is_dir()) {
            return None;
        }
    }
    Some(d)
}

/// Removes from `dir`, recursively when `deep` and following no link,
/// everything that is not a regular file or a directory — a symlink, a
/// FIFO, a socket — and names it in `out`. git outside the sandbox writes
/// through what is in a gruntas worktree's writable git directories (it
/// appends to a reflog in place), so a link a command left there would
/// have it write wherever the link leads. Every directory is opened
/// relative to its parent's handle without following a link, and every
/// entry judged and removed relative to its own: a command that swaps a
/// directory for a link to the home while this runs cannot lead it there.
fn sweep(dir: &Path, deep: bool, out: &mut Vec<PathBuf>) {
    sweep_but(dir, deep, &|_| false, out);
}

/// Whether a file git reads as a ref, starting with `text`, is another name
/// for one that is not a plain name under `refs/heads/gruntas/`.
fn leads_out(text: &[u8]) -> bool {
    let text = String::from_utf8_lossy(text);
    let Some(to) = text.strip_prefix("ref:").map(str::trim) else { return false };
    !(to.starts_with("refs/heads/gruntas/") && Path::new(to).components().all(|c| matches!(c, std::path::Component::Normal(_))))
}

/// `sweep`, which removes too each regular file `goes` says to, by its
/// first 4 KiB.
#[cfg(unix)]
fn sweep_but(dir: &Path, deep: bool, goes: &dyn Fn(&[u8]) -> bool, out: &mut Vec<PathBuf>) {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let open = |at: libc::c_int, name: &std::ffi::CStr| {
        // SAFETY: openat(2) on a NUL-terminated name; the descriptor it
        // returns is owned from here on.
        let fd = unsafe { libc::openat(at, name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
    };
    let Some(root) = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok().and_then(|c| open(libc::AT_FDCWD, &c)) else { return };
    let mut stack = vec![(root, dir.to_path_buf())];
    while let Some((fd, path)) = stack.pop() {
        for name in entries(&fd) {
            let at = path.join(std::ffi::OsString::from_vec(name.to_bytes().to_vec()));
            // SAFETY: fstatat(2) into a zeroed stat, relative to the open
            // directory, not following a link.
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstatat(fd.as_raw_fd(), name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
                continue;
            }
            match st.st_mode & libc::S_IFMT {
                libc::S_IFREG if !goes(&start(&fd, &name)) => {}
                libc::S_IFDIR => {
                    if let Some(sub) = deep.then(|| open(fd.as_raw_fd(), &name)).flatten() {
                        stack.push((sub, at));
                    }
                }
                // SAFETY: unlinkat(2) of a name in the open directory; a
                // directory put there since fails, and is not followed.
                _ => {
                    if unsafe { libc::unlinkat(fd.as_raw_fd(), name.as_ptr(), 0) } == 0 {
                        out.push(at);
                    }
                }
            }
        }
    }
}

#[cfg(not(unix))]
fn sweep_but(_: &Path, _: bool, _: &dyn Fn(&[u8]) -> bool, _: &mut Vec<PathBuf>) {}

/// The first 4 KiB of `name` in the directory `fd` is open on, following no
/// link; nothing where it cannot be read.
#[cfg(unix)]
fn start(fd: &std::os::fd::OwnedFd, name: &std::ffi::CStr) -> Vec<u8> {
    use std::io::Read;
    use std::os::fd::{AsRawFd, FromRawFd};
    // SAFETY: openat(2) on a NUL-terminated name; the descriptor it returns
    // is owned by the file from here on.
    let file = unsafe {
        let f = libc::openat(fd.as_raw_fd(), name.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
        (f >= 0).then(|| std::fs::File::from_raw_fd(f))
    };
    let mut out = Vec::new();
    if let Some(f) = file {
        let _ = f.take(4096).read_to_end(&mut out);
    }
    out
}

/// The names in the directory `fd` is open on, `.` and `..` left out.
#[cfg(unix)]
fn entries(fd: &std::os::fd::OwnedFd) -> Vec<std::ffi::CString> {
    use std::os::fd::AsRawFd;
    let mut out = Vec::new();
    // SAFETY: a duplicate of the directory's descriptor, owned by the
    // stream fdopendir(3) makes of it and closed with it; readdir(3)'s
    // entries are read before the next call.
    unsafe {
        let dup = libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0);
        if dup < 0 {
            return out;
        }
        let d = libc::fdopendir(dup);
        if d.is_null() {
            libc::close(dup);
            return out;
        }
        loop {
            let e = libc::readdir(d);
            if e.is_null() {
                break;
            }
            let name = std::ffi::CStr::from_ptr((*e).d_name.as_ptr());
            if name != c"." && name != c".." {
                out.push(name.to_owned());
            }
        }
        libc::closedir(d);
    }
    out
}

/// `user.name` and `user.email` as git resolves them in `top`, with
/// `config_env` saying where the person's own config is; none unless both
/// are set. Read by git outside the sandbox, through gruntas's git (hooks
/// and fsmonitor off): `git config` reads config and runs nothing.
pub(crate) fn git_identity(top: &Path, config_env: &[(&'static str, Option<std::ffi::OsString>)]) -> Option<(String, String)> {
    let mut c = gruntas_api::git::query(top).ok()?;
    c.args(["config", "--get-regexp", r"^user\.(name|email)$"]).stderr(std::process::Stdio::null());
    for (k, v) in config_env {
        match v {
            Some(v) => c.env(k, v),
            None => c.env_remove(k),
        };
    }
    let out = c.output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    // The last of a key wins, as it does for git.
    let (mut name, mut email) = (None, None);
    for line in text.lines() {
        match line.split_once(' ') {
            Some(("user.name", v)) => name = Some(v.to_string()),
            Some(("user.email", v)) => email = Some(v.to_string()),
            _ => {}
        }
    }
    Some((name.filter(|n| !n.is_empty())?, email.filter(|e| !e.is_empty())?))
}

/// The Rust toolchain's homes that exist: `RUSTUP_HOME` and `CARGO_HOME`
/// as gruntas's environment names them, else `~/.rustup` and `~/.cargo`, as
/// they lead. rustup finds its toolchains only there, so a sandbox with a
/// private `HOME` and without them cannot run `cargo`.
fn toolchains(home: Option<&Path>, env: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Vec<(&'static str, PathBuf)> {
    [("RUSTUP_HOME", ".rustup"), ("CARGO_HOME", ".cargo")]
        .into_iter()
        .filter_map(|(k, d)| {
            let named = env(k).filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| home.map(|h| h.join(d)))?;
            named.canonicalize().ok().filter(|p| p.is_dir()).map(|p| (k, p))
        })
        .collect()
}

/// The environment a sandboxed command gets, and bubblewrap itself: the
/// search path, the terminal, the locale and the user's name from gruntas's
/// own, the private home and `/tmp`. Everything else — `*_API_KEY`,
/// `*_TOKEN`, `GRUNTAS_*`, `AWS_*`, `SSH_AUTH_SOCK`, `GPG_AGENT_INFO` — is
/// left out, allowlisted rather than denylisted, so a variable gruntas has
/// never heard of is left out too. `RUSTUP_TOOLCHAIN` is kept: a toolchain
/// version manager (mise) pins the toolchain with it, and it names a
/// version, nothing secret.
///
/// mise's shim directories are taken off the search path (`unshimmed`):
/// every program in them is mise itself, which reads its config and trust
/// records from the home the sandbox replaces and refuses to run, so a
/// `cargo` there would shadow the real one. The real one is rustup's, in
/// the cargo home's `bin`, where mise installs Rust; it stays on the path,
/// or takes the first shim directory's place when only the shims led to
/// it, so it still comes before a distribution's `cargo` in `/usr/bin`.
/// Only Rust gets a replacement: any other tool reached only through
/// mise's shims (node, python, …) is not on the sandbox's path. A single
/// `cargo` symlinked to the `mise` binary in an ordinary directory is not
/// recognised as a shim and still shadows.
pub fn env() -> Vec<(String, String)> {
    let keep = |k: &str| matches!(k, "PATH" | "TERM" | "LANG" | "USER" | "LOGNAME" | "RUSTUP_TOOLCHAIN") || k.starts_with("LC_");
    let mut out: Vec<(String, String)> = std::env::vars().filter(|(k, _)| keep(k)).collect();
    let var = |k: &str| std::env::var_os(k);
    if let Some((_, v)) = out.iter_mut().find(|(k, _)| k == "PATH") {
        *v = unshimmed(v, &var);
    }
    if !out.iter().any(|(k, _)| k == "PATH") {
        out.push(("PATH".into(), DEFAULT_PATH.into()));
    }
    out.push(("HOME".into(), HOME.into()));
    out.push(("TMPDIR".into(), "/tmp".into()));
    out.sort();
    out
}

/// mise's data directory, as mise finds it: `MISE_DATA_DIR`, else
/// `$XDG_DATA_HOME/mise`, else `~/.local/share/mise`.
fn mise_data(env: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    let set = |k: &str| env(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    set("MISE_DATA_DIR").or_else(|| set("XDG_DATA_HOME").map(|d| d.join("mise"))).or_else(|| set("HOME").map(|h| h.join(".local/share/mise")))
}

/// The search path used when there is none: an empty one would be read as
/// the current directory.
const DEFAULT_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

/// `path` without mise's shim directories (`shims` and
/// `command-wrappers/bin`, in mise's data directory or any `…/mise`,
/// named so or through a symlink), with the cargo home's `bin`
/// (`CARGO_HOME`, else `~/.cargo`, canonical, as `toolchains` binds it) in
/// the first dropped one's place when it exists and is not on the path
/// already. Never empty: `DEFAULT_PATH` when nothing is left.
fn unshimmed(path: &str, env: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> String {
    const SHIMS: [&str; 2] = ["shims", "command-wrappers/bin"];
    let mise = mise_data(env);
    let named: Vec<PathBuf> = SHIMS.iter().filter_map(|s| mise.as_ref().map(|m| m.join(s))).collect();
    let real: Vec<PathBuf> = named.iter().filter_map(|d| d.canonicalize().ok()).collect();
    let like = |d: &Path| named.iter().chain(&real).any(|m| d == m) || SHIMS.iter().any(|s| d.ends_with(Path::new("mise").join(s)));
    let shim = |d: &Path| like(d) || d.canonicalize().is_ok_and(|c| like(&c));
    let set = |k: &str| env(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let cargo = set("CARGO_HOME").or_else(|| set("HOME").map(|h| h.join(".cargo"))).and_then(|c| c.join("bin").canonicalize().ok()).filter(|b| b.is_dir());
    let all: Vec<PathBuf> = std::env::split_paths(path).collect();
    let present = |b: &Path| all.iter().any(|d| d == b || d.canonicalize().is_ok_and(|c| c == b));
    let mut cargo = cargo.filter(|b| !present(b));
    let mut kept = Vec::new();
    for d in all.iter() {
        if !shim(d) {
            kept.push(d.clone());
        } else if let Some(b) = cargo.take() {
            kept.push(b);
        }
    }
    let joined = kept.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(":");
    if joined.is_empty() { DEFAULT_PATH.into() } else { joined }
}

/// The program that enforces a plan here, or why none can: the `fix` a
/// sandboxed run refuses with. Probed once per process.
pub fn enforcer() -> Result<&'static Path, String> {
    static PROBED: std::sync::OnceLock<Result<PathBuf, String>> = std::sync::OnceLock::new();
    PROBED.get_or_init(probe).as_ref().map(PathBuf::as_path).map_err(Clone::clone)
}

/// Whether a sandbox can be made inside a `GitHold`, as Claude Code makes
/// its own there, or why not. Probed once per process.
pub fn nests() -> Result<(), String> {
    static PROBED: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    PROBED
        .get_or_init(|| {
            let bwrap = enforcer()?;
            let out = std::process::Command::new(bwrap)
                .args(["--dev-bind", "/", "/", "--ro-bind", "/usr", "/usr", "--"])
                .arg(bwrap)
                .args(["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--unshare-net", "--unshare-pid", "--", "true"])
                .stdin(std::process::Stdio::null())
                .output()
                .map_err(|e| format!("bubblewrap could not be run: {e}"))?;
            if out.status.success() {
                return Ok(());
            }
            Err(format!("bubblewrap cannot make a sandbox inside a sandbox here: {}. Where AppArmor confines bwrap, allow what it starts user namespaces too", String::from_utf8_lossy(&out.stderr).trim()))
        })
        .clone()
}

#[cfg(target_os = "linux")]
fn probe() -> Result<PathBuf, String> {
    probe_in(&std::env::var("PATH").unwrap_or_default())
}

/// `probe`, finding `bwrap` on `path`.
#[cfg(target_os = "linux")]
fn probe_in(path: &str) -> Result<PathBuf, String> {
    let Some(bwrap) = crate::instances::find_binary("bwrap", path) else {
        return Err("the sandbox needs bubblewrap, which is not installed. Install it (apt install bubblewrap, dnf install bubblewrap or pacman -S bubblewrap), or run without --sandbox".into());
    };
    // The flags every profile uses, so a kernel that forbids one (a user
    // or network namespace) is found here and not on the first call.
    let out = std::process::Command::new(&bwrap)
        .args(["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--unshare-net", "--unshare-pid", "--die-with-parent", "--new-session", "--unshare-ipc", "--unshare-uts", "--unshare-cgroup-try", "--clearenv", "--", "true"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output();
    match out {
        Ok(o) if o.status.success() => Ok(bwrap),
        Ok(o) => Err(format!(
            "bubblewrap ({}) is installed but cannot make a sandbox here: {}. Unprivileged user namespaces are off (on Ubuntu 24.04, AppArmor's kernel.apparmor_restrict_unprivileged_userns). Allow them for bwrap, or run without --sandbox",
            bwrap.display(),
            String::from_utf8_lossy(&o.stderr).trim()
        )),
        Err(e) => Err(format!("bubblewrap ({}) could not be run: {e}. Reinstall it, or run without --sandbox", bwrap.display())),
    }
}

#[cfg(target_os = "macos")]
fn probe() -> Result<PathBuf, String> {
    Err("the macOS sandbox (Seatbelt) is not built yet, so a sandboxed run cannot start here. Run without --sandbox, or on Linux with bubblewrap".into())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn probe() -> Result<PathBuf, String> {
    Err("gruntas has no sandbox on this platform yet, so a sandboxed run cannot start here. Run without --sandbox, or on Linux with bubblewrap".into())
}

/// The program and arguments that run `bash -c <command>` inside `plan`,
/// with `env` set beside the allowlist (`CARGO_BUILD_JOBS` for a build), or
/// why it cannot run at all.
pub fn bash(plan: &Plan, command: &str, env: &[(String, String)]) -> Result<(PathBuf, Vec<String>), String> {
    let bwrap = enforcer()?;
    let mut args = plan.bwrap_args();
    for (k, v) in env {
        args.extend(["--setenv".into(), k.clone(), v.clone()]);
    }
    args.extend(["--".into(), "bash".into(), "-c".into(), command.into()]);
    Ok((bwrap.to_path_buf(), args))
}

/// Marks every descriptor past stdio close-on-exec: called in a child
/// between fork and exec, after its stdio is in place, so nothing gruntas
/// holds open without `O_CLOEXEC` — a descriptor a library opened, one
/// another thread is about to mark — reaches a sandboxed command. The bash
/// tool and the worktree setup command (`worktree::setup`) both start
/// bubblewrap through it.
///
/// Only `close_range(2)` with `CLOSE_RANGE_CLOEXEC`, else `fcntl(2)` on each
/// descriptor up to the limit (before Linux 5.11): async-signal-safe, and
/// nothing allocated.
#[cfg(target_os = "linux")]
pub(crate) fn cloexec_past_stdio() {
    const CLOSE_RANGE_CLOEXEC: libc::c_uint = 1 << 2;
    // SAFETY: both calls only change descriptor flags; neither touches
    // memory.
    unsafe {
        if libc::syscall(libc::SYS_close_range, 3 as libc::c_uint, libc::c_uint::MAX, CLOSE_RANGE_CLOEXEC) != 0 {
            let max = libc::sysconf(libc::_SC_OPEN_MAX).clamp(1024, 1 << 20) as libc::c_int;
            for fd in 3..max {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
        }
    }
}

/// Whether gruntas runs inside a container, which is a sandbox of its own:
/// Docker's and Podman's markers, which only the container's root writes.
pub fn in_container() -> bool {
    cfg!(target_os = "linux") && (Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh scratch directory for one test.
    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-harness-tools-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn plan(profile: Profile, base: &Path) -> Plan {
        let home = base.join("home");
        Plan::new(Sandbox { profile, by: By::Bubblewrap }, &base.join("ws"), &[], &[], &[home.join(".claude")], &[home.join(".gruntas")], Some(&home))
    }

    /// R-PERM-3: `.git` and its kind, the settings directories and the
    /// credential directories are laid out before anything runs, and the
    /// fences come after the writable bind they sit in.
    #[test]
    fn r_perm_3_the_plan_fences_git_and_settings_and_hides_credentials() {
        let base = dir("sandbox-plan");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        std::fs::create_dir_all(base.join("ws")).unwrap();
        std::fs::create_dir_all(base.join("home/.ssh")).unwrap();
        std::fs::create_dir_all(base.join("home/src")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(base.join("home/.ssh"), base.join("home/keys")).unwrap();
        // A nested repository naming its own hooks directory, and one that
        // is a gitdir file (a worktree's, a submodule's).
        std::fs::create_dir_all(base.join("ws/sub/.git")).unwrap();
        std::fs::write(base.join("ws/sub/.git/config"), "[core]\n\tbare = false\n[Core]\n\thooksPath = \"tools/hooks\"\n").unwrap();
        std::fs::create_dir_all(base.join("ws/wt")).unwrap();
        std::fs::write(base.join("ws/wt/.git"), "gitdir: ../sub/.git\n").unwrap();
        let base = base.canonicalize().unwrap();
        let p = plan(Profile::Workspace, &base);
        for fenced in ["ws/sub/.git", "ws/sub/tools/hooks", "ws/wt/.git"] {
            assert!(p.fences(&base.join(fenced).join("x")), "{fenced}: {:?}", p.read_only);
        }
        assert_eq!(p.writable, [base.join("ws")]);
        for d in [".git", ".claude", ".codex", ".gruntas"] {
            assert!(p.read_only.contains(&base.join("ws").join(d)), "{d}");
        }
        assert!(p.hides(&base.join("home/.claude/settings.json")) && !p.fences(&base.join("home/.claude")), "outside the workspace a settings directory is hidden with the home, not bound back");
        assert!(p.hidden.contains(&base.join("home/.ssh")) && p.hidden.contains(&base.join("home/.gruntas")));
        let args = p.bwrap_args();
        let at = |x: &str, v: &Path| args.windows(3).position(|w| w[0] == x && w[1] == v.to_string_lossy()).unwrap_or_else(|| panic!("{x} {}", v.display()));
        assert!(at("--bind", &base.join("ws")) < at("--ro-bind-try", &base.join("ws/.git")));
        assert!(args.windows(2).any(|w| w[0] == "--tmpfs" && w[1] == base.join("home/.ssh").to_string_lossy()));
        assert!(!args.contains(&"--unshare-net".to_string()), "workspace keeps the network");
        assert!(args.contains(&"/run/systemd/resolve".to_string()), "and its resolver");
        assert!(args.windows(2).any(|w| w[0] == "--tmpfs" && w[1] == base.join("home").to_string_lossy()), "the home is hidden");
        assert!(!args.iter().any(|a| a.starts_with(&*base.join("home/src").to_string_lossy()) || a.starts_with(&*base.join("home/keys").to_string_lossy())), "and nothing of it comes back");
        assert!(p.hides(&base.join("home/.ssh/id_ed25519")) && p.hides(&base.join("home/src/notes.txt")), "every profile hides the whole home");
        let strict = plan(Profile::Strict, &base);
        assert!(strict.bwrap_args().contains(&"--unshare-net".to_string()));
        assert!(!strict.bwrap_args().iter().any(|a| a.starts_with("/run/")), "strict mounts no resolver");
        assert!(strict.hides(&base.join("home/src")) && !strict.hides(&base.join("ws/a.rs")), "strict hides the home outside the workspace");
        let ro = plan(Profile::ReadOnly, &base);
        assert!(ro.bwrap_args().windows(2).any(|w| w[0] == "--ro-bind" && w[1] == base.join("ws").to_string_lossy()), "read-only binds the workspace read-only");
        assert!(Profile::NAMES.iter().all(|n| Profile::parse(n).map(Profile::name) == Some(n)));
    }

    /// OC01: `objects/info`, whose `alternates` would have git outside the
    /// sandbox read another project's objects and push them, is bound
    /// read-only over the writable `objects`, made first when missing; where
    /// it is no directory of its own, `objects` is not writable at all.
    #[cfg(unix)]
    #[test]
    fn oc01_no_command_names_another_repositorys_objects() {
        let base = dir("sandbox-alternates").canonicalize().unwrap();
        let common = base.join("clone/.git");
        std::fs::create_dir_all(common.join("objects")).unwrap();
        let w = ManagedWorktree { common: common.clone(), admin: common.join("worktrees/abcd1234"), hex: "abcd1234".into() };
        let (objects, info) = (common.join("objects"), common.join("objects/info"));
        let git = w.binds();
        assert!(info.is_dir(), "made, so there is something to bind");
        assert!(shut(&git, &info.join("alternates")) && !shut(&git, &objects.join("ab/cd")) && !shut(&git, &objects.join("pack/x.pack")), "{git:?}");
        let at = |p: &Path| git.iter().position(|(d, _)| d == p).unwrap();
        assert!(at(&objects) < at(&info), "bound after `objects`, or its bind would cover it: {git:?}");
        std::fs::remove_dir(&info).unwrap();
        std::os::unix::fs::symlink(&base, &info).unwrap();
        let git = w.binds();
        assert!(shut(&git, &info.join("alternates")) && shut(&git, &objects.join("ab/cd")), "{git:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// OC01: the worktree's own `config.worktree`, whose filters git outside
    /// the sandbox would run while the turn goes on, is bound read-only over
    /// the writable admin directory, made first when missing; what it held
    /// stays. Where it is no file of its own nothing is confined, and the
    /// admin directory is not writable at all.
    #[cfg(unix)]
    #[test]
    fn oc01_no_command_makes_the_worktrees_own_config() {
        let base = dir("sandbox-own-config").canonicalize().unwrap();
        let common = base.join("clone/.git");
        let admin = common.join("worktrees/abcd1234");
        for d in [&common.join("objects"), &admin] {
            std::fs::create_dir_all(d).unwrap();
        }
        let w = ManagedWorktree { common, admin: admin.clone(), hex: "abcd1234".into() };
        let config = admin.join("config.worktree");
        let git = w.binds();
        assert_eq!(std::fs::read(&config).unwrap(), b"", "made, so there is something to bind");
        assert!(shut(&git, &config) && !shut(&git, &admin.join("index")), "{git:?}");
        let at = |p: &Path| git.iter().position(|(d, _)| d == p).unwrap();
        assert!(at(&admin) < at(&config), "bound after the admin directory, or its bind would cover it: {git:?}");
        std::fs::write(&config, "[core]\n\tsparseCheckout = true\n").unwrap();
        assert!(w.own_config().is_ok() && shut(&w.binds(), &config));
        assert_eq!(std::fs::read_to_string(&config).unwrap(), "[core]\n\tsparseCheckout = true\n", "the person's is kept");
        let refused = |what: &str| {
            assert!(w.own_config().unwrap_err().contains("config.worktree"), "{what}");
            let git = w.binds();
            assert!(shut(&git, &config) && shut(&git, &admin.join("index")), "{what}: {git:?}");
        };
        std::fs::remove_file(&config).unwrap();
        std::os::unix::fs::symlink(base.join("elsewhere"), &config).unwrap();
        refused("a link");
        assert!(!base.join("elsewhere").exists(), "made through no link");
        std::fs::remove_file(&config).unwrap();
        std::fs::create_dir(&config).unwrap();
        refused("a directory");
        std::fs::remove_dir_all(&admin).unwrap();
        refused("one that cannot be made");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// OC01: a call that makes more files than the search before one looks at
    /// still leaves no repository of its own, whose config git outside the
    /// sandbox would read; and the person's stay, after a search before the
    /// call that gave up too.
    #[cfg(unix)]
    #[test]
    fn oc01_a_repository_hidden_among_too_many_files_is_removed() {
        let base = dir("sandbox-many-files").canonicalize().unwrap();
        std::fs::create_dir_all(base.join("theirs/.git")).unwrap();
        let plan = Plan::new(Sandbox { profile: Profile::Workspace, by: By::Bubblewrap }, &base, &[], &[], &[], &[], None);
        plan.inputs.walk.lock().unwrap().budget = Some(20);
        let hide = |at: &str| {
            for n in 0..30 {
                std::fs::write(base.join(format!("{at}-{n}")), "").unwrap();
            }
            std::fs::create_dir_all(base.join(at).join(".git")).unwrap();
        };
        let mut call = Unfenced::before(&plan);
        hide("one");
        assert_eq!(call.appeared(), [base.join("one/.git")]);
        let plan = plan.current();
        assert!(plan.refused.is_some(), "the next begins with too many");
        let mut call = Unfenced::before(&plan);
        hide("two");
        assert_eq!(call.appeared(), [base.join("two/.git")]);
        assert!(base.join("theirs/.git").is_dir());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The workspace search's cost, first and cached, over trees of 60k
    /// and 400k entries (100 files a directory): run by hand with
    /// `--ignored --nocapture`, for the numbers the PR quotes.
    #[test]
    #[ignore]
    fn workspace_search_cost() {
        for total in [60_000usize, 399_000] {
            let base = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../target/tmp/walk-cost-{total}"));
            if !base.exists() {
                for d in 0..total / 101 {
                    let dir = base.join(format!("d{:03}/e{d}", d % 100));
                    std::fs::create_dir_all(&dir).unwrap();
                    for f in 0..100 {
                        std::fs::write(dir.join(format!("f{f}")), "").unwrap();
                    }
                }
            }
            let base = base.canonicalize().unwrap();
            let mut cache = WalkCache::default();
            let t = std::time::Instant::now();
            cache.repositories(std::slice::from_ref(&base), None, None, false).unwrap();
            let first = t.elapsed();
            let t = std::time::Instant::now();
            cache.repositories(std::slice::from_ref(&base), None, None, false).unwrap();
            let cached = t.elapsed();
            eprintln!("walk {total} entries ({} directories): first {first:?}, cached {cached:?}", cache.dirs.len());
        }
    }

    /// R-PERM-3: mise's shims, which cannot run with the sandbox's home,
    /// are off the sandbox's search path, so the real toolchain is what a
    /// command finds; mise's install directories stay, the cargo home's
    /// `bin` takes the first shim's place when only the shims led to it,
    /// and the path is never left empty.
    #[cfg(unix)]
    #[test]
    fn r_perm_3_the_sandbox_path_drops_mise_shims() {
        let path = "/h/.local/share/mise/command-wrappers/bin:/h/.cargo/bin:/h/.local/share/mise/installs/node/22/bin:/h/.local/share/mise/shims:/opt/m/shims:/x/mise/shims:/usr/bin";
        let env = |k: &str| (k == "HOME").then(|| "/h".into());
        assert_eq!(mise_data(&env), Some(PathBuf::from("/h/.local/share/mise")));
        assert_eq!(unshimmed(path, &env), "/h/.cargo/bin:/h/.local/share/mise/installs/node/22/bin:/opt/m/shims:/usr/bin");
        let env = |k: &str| (k == "MISE_DATA_DIR").then(|| "/opt/m".into());
        assert_eq!(unshimmed(path, &env), "/h/.cargo/bin:/h/.local/share/mise/installs/node/22/bin:/usr/bin");
        assert_eq!(unshimmed("/usr/bin:/bin", &env), "/usr/bin:/bin", "a path without shims is as it was");
        // Only the shims led to cargo: the cargo home's bin takes their place.
        let base = std::env::temp_dir().join(format!("gruntas-unshim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let cargo = base.join("cargo");
        let shims = base.join("home/.local/share/mise/shims");
        std::fs::create_dir_all(cargo.join("bin")).unwrap();
        std::fs::create_dir_all(&shims).unwrap();
        let env_with = |c: PathBuf| {
            let home = base.join("home");
            move |k: &str| match k {
                "HOME" => Some(home.clone().into_os_string()),
                "CARGO_HOME" => Some(c.clone().into_os_string()),
                _ => None,
            }
        };
        let env = env_with(cargo.clone());
        let bin = cargo.join("bin");
        let (s, b) = (shims.display(), bin.display());
        assert_eq!(unshimmed(&format!("{s}:/usr/bin"), &env), format!("{b}:/usr/bin"), "in the shims' place, as mise ordered it");
        // The host service's path: shims, then /usr/bin with a distribution's cargo, no cargo home.
        let service = format!("/usr/share/omarchy/bin:{s}:/usr/local/sbin:/usr/local/bin:/usr/bin:/h/.local/bin");
        let got = unshimmed(&service, &env);
        assert_eq!(got, format!("/usr/share/omarchy/bin:{b}:/usr/local/sbin:/usr/local/bin:/usr/bin:/h/.local/bin"));
        assert!(got.find(&*b.to_string()) < got.find(":/usr/bin:"), "rustup's cargo before /usr/bin: {got}");
        assert_eq!(unshimmed(&format!("{s}:/usr/bin:{s}"), &env), format!("{b}:/usr/bin"), "once, at the first shim");
        assert_eq!(unshimmed("/usr/bin", &env), "/usr/bin", "no shim dropped, nothing added");
        assert_eq!(unshimmed(&format!("{b}:{s}"), &env), b.to_string(), "already there, not twice");
        // Nothing left: the default path, never an empty one (the current directory).
        let none = env_with(base.join("no-cargo"));
        assert_eq!(unshimmed(&format!("{s}:/x/mise/shims"), &none), DEFAULT_PATH);
        // A symlinked cargo home: its canonical bin, the one the sandbox binds.
        let link = base.join("cargo-link");
        std::os::unix::fs::symlink(&cargo, &link).unwrap();
        let linked = env_with(link.clone());
        assert_eq!(unshimmed(&format!("{s}:/usr/bin"), &linked), format!("{b}:/usr/bin"));
        let l = link.join("bin");
        assert_eq!(unshimmed(&format!("{}:{s}", l.display()), &linked), l.display().to_string(), "on the path through its link, not twice");
        // A path entry that is a symlink to mise's shims is a shim too.
        let mine = base.join("my-shims");
        std::os::unix::fs::symlink(&shims, &mine).unwrap();
        assert_eq!(unshimmed(&format!("{}:/usr/bin", mine.display()), &env), format!("{b}:/usr/bin"));
        let _ = std::fs::remove_dir_all(base);
    }

    /// R-PERM-3: on a system without bubblewrap, a sandboxed run refuses
    /// with a fix naming it, rather than running unsandboxed.
    #[cfg(target_os = "linux")]
    #[test]
    fn r_perm_3_without_bubblewrap_a_sandboxed_run_refuses_with_a_fix() {
        let e = probe_in("/nonexistent").unwrap_err();
        assert!(e.contains("bubblewrap") && e.contains("install"), "{e}");
    }

    /// R-PERM-3: without an enforcer, a sandboxed command refuses with a
    /// fix rather than running unsandboxed.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn r_perm_3_a_platform_without_a_sandbox_refuses_with_a_fix() {
        let base = dir("sandbox-none");
        let e = bash(&plan(Profile::Workspace, &base), "true", &[]).unwrap_err();
        assert!(e.contains("not built yet") || e.contains("no sandbox"), "{e}");
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "sandbox_tests.rs"]
mod escape_tests;
