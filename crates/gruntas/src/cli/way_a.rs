//! `gruntas machines add <host>` (way A; D15, R-ONB-24..29): this machine
//! (A), already on the person's device list, adds the machine at `<host>`
//! (B) over the person's own ssh, with no code and no link.
//!
//! 1. Preflight, before anything is installed: B answers over ssh, runs
//!    Linux or macOS (native Windows is refused; WSL is Linux), and holds no
//!    newer gruntas. Each failure ends `Nothing was installed on <host>.`
//! 2. The full build at A's own version goes into B's `~/.local/bin`: A's
//!    own binaries when B is the same OS and architecture, else the release
//!    archive, checked against its Sigstore bundle as `gruntas upgrade`
//!    checks its own. B needs only `sh` and `tar`; its profile gets the
//!    installer's `PATH` line.
//! 3. `gruntas enrol --stdio` on B, over the same connection
//!    (gruntas-client's `enrol`): B proves its keys, A lists it and B
//!    collects its own key, then streams its setup's lines back.
//!
//! 0. D17's gate, first: a script or an unattended agent is refused
//!    (`origin`, R-ONB-30/31). The command lives only in this CLI process;
//!    no MCP tool, daemon frame or host command reaches it (the route test
//!    in `mcp.rs` holds that).
//!
//! A failure after the push and before B is listed removes what A pushed
//! there. Every step is idempotent: a re-run completes what is left.
//!
//! ssh: one shared connection whose control socket is in gruntas's 0700
//! runtime directory, closed at exit; never agent forwarding or any other
//! forwarding; `--` before the host, and a host starting with `-` refused,
//! so a host is never read as an option. For anything but a person at a
//! terminal, batch mode and strict host keys (D17).

use super::Ctx;
use super::origin::{self, Origin};
use crate::output::Format;
use crate::output::problem::Problem;
use gruntas_api::{Error, fail};
use gruntas_client::device_chain::SignedEntry;
use gruntas_client::enrol::{self, HostSide};
use serde_json::json;
use std::io::{BufReader, Read};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

/// The version way A pushes: this build's, or under a debug build a test's
/// stand-in release (`GRUNTAS_TEST_VERSION`), since a test binary is never
/// a release.
fn version(ctx: &Ctx) -> String {
    let tested = ctx.env("GRUNTAS_TEST_VERSION");
    if cfg!(debug_assertions) && !tested.is_empty() {
        tested
    } else {
        super::VERSION.to_string()
    }
}

/// D17 (2), R-ONB-31: a person, or an agent in a session someone watches,
/// may add a machine; an unattended agent or a script may not. Checked
/// before anything touches the keys or the host.
fn gate(origin: Origin, host: &str) -> Result<(), Error> {
    match origin {
        Origin::Person | Origin::AttendedAgent => Ok(()),
        Origin::UnattendedAgent | Origin::Script => Err(fail(
            "needs_a_person",
            format!("Adding a machine needs you: run gruntas machines add {host} in a terminal, or from a session you're watching."),
        )),
    }
}

/// A host as ssh takes it (an alias or `user@host`), never an option.
fn check_host(host: &str) -> Result<(), Error> {
    if host.starts_with('-') {
        return Err(fail(
            "bad_argument",
            format!(
                "'{}' starts with -, so ssh would read it as an option. Name the host as ssh does, an alias or user@host, and put a port in your ssh config",
                super::sync::printable(host)
            ),
        ));
    }
    // A code as `gruntas machines add` shows it (K7QF-9M3X), not a host.
    if host.len() == 9 && host.as_bytes()[4] == b'-' && host.bytes().all(|b| b == b'-' || b.is_ascii_uppercase() || b.is_ascii_digit()) && gruntas_client::pairing::PairingCode::parse(host).is_some() {
        return Err(Problem::new("bad_argument", "That is the code a new machine types, not a host").why("It goes in at the new machine's prompt, never as an argument").fix("Get a new one", "gruntas machines add").into());
    }
    if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(fail(
            "bad_argument",
            "a host is one word, as ssh takes it: an alias or user@host; a port goes in your ssh config",
        ));
    }
    Ok(())
}

/// `s` as one word for `sh`.
pub(super) fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The one shared ssh connection to B.
struct Ssh {
    host: String,
    options: Vec<String>,
}

impl Ssh {
    fn open(ctx: &Ctx, host: &str, origin: Origin) -> Result<Ssh, Error> {
        let runtime = runtime_dir(ctx)?;
        let mut options: Vec<String> = [
            "ForwardAgent=no",
            "ClearAllForwardings=yes",
            "ControlMaster=auto",
            "ControlPersist=60",
        ]
        .iter()
        .map(|o| o.to_string())
        .collect();
        // One per run, short enough for macOS's 104-byte socket paths; a
        // socket a crashed run left at this pid is never reused.
        let socket = runtime.join(format!("s{}", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        options.push(format!("ControlPath={}", socket.display()));
        // Anything but a person at a terminal answers no prompt: a host key
        // never seen is a refusal, not a question (D17).
        if origin != Origin::Person {
            options.push("BatchMode=yes".into());
            options.push("StrictHostKeyChecking=yes".into());
        }
        Ok(Ssh {
            host: host.to_string(),
            options,
        })
    }

    /// `ssh <options> -- <host> sh -c <script>`: the remote login shell may
    /// be any shell, so the script runs in `sh`.
    fn command(&self, script: &str) -> Command {
        let mut c = Command::new("ssh");
        for o in &self.options {
            c.args(["-o", o]);
        }
        c.arg("--")
            .arg(&self.host)
            .arg(format!("sh -c {}", quote(script)));
        c
    }

    fn run(&self, script: &str, stdin: Option<&[u8]>) -> std::io::Result<Output> {
        let mut c = self.command(script);
        c.stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            });
        let mut child = c.spawn()?;
        if let (Some(data), Some(mut to)) = (stdin, child.stdin.take()) {
            use std::io::Write;
            // A write that breaks is the remote side's failure, which its
            // exit status says.
            let _ = to.write_all(data);
        }
        child.wait_with_output()
    }
}

impl Drop for Ssh {
    /// The shared connection closes with this command.
    fn drop(&mut self) {
        let mut c = Command::new("ssh");
        for o in self
            .options
            .iter()
            .filter(|o| o.starts_with("ControlPath="))
        {
            c.args(["-o", o]);
        }
        let _ = c
            .args(["-O", "exit", "--", &self.host])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// gruntas's runtime directory, made 0700 and held to being this user's
/// own: the control socket in it speaks for the connection to B.
fn runtime_dir(ctx: &Ctx) -> Result<PathBuf, Error> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let dir = gruntas_harness::slots::runtime_dir(ctx.io.env);
    let unusable = |why: String| {
        fail(
            "ssh_failed",
            format!(
                "gruntas's runtime directory {} {why}. Nothing was installed",
                dir.display()
            ),
        )
    };
    if let Err(e) = std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
    {
        return Err(unusable(format!("could not be made: {e}")));
    }
    let meta = std::fs::symlink_metadata(&dir).map_err(|e| unusable(e.to_string()))?;
    // SAFETY: getuid has no preconditions and cannot fail.
    let me = unsafe { libc::getuid() };
    if !meta.is_dir() || meta.uid() != me {
        return Err(unusable("is not a directory of yours".into()));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| unusable(e.to_string()))?;
    }
    Ok(dir)
}

/// What the preflight found on B.
struct Found {
    /// `uname -sm`, as B said it.
    uname: String,
    /// `darwin` or `linux`, and `amd64` or `arm64`, as the release names them.
    os: &'static str,
    arch: &'static str,
    home: String,
    /// The gruntas in B's `~/.local/bin`, and its version, if one is there.
    installed: Option<String>,
    /// The binaries already in B's `~/.local/bin`: a failed add removes
    /// only the ones it put there.
    there: Vec<String>,
}

/// Each answer on a line of its own, behind a marker, so whatever a login
/// rc file prints is never read as one.
const PREFLIGHT: &str = r#"p=gruntas-preflight; printf '%s uname %s\n' $p "$(uname -sm)"; printf '%s home %s\n' $p "$HOME"; for n in gruntas gruntas-mcp; do if [ -e "$HOME/.local/bin/$n" ]; then printf '%s there %s\n' $p "$n"; fi; done; b="$HOME/.local/bin/gruntas"; if [ -x "$b" ]; then printf '%s version %s\n' $p "$("$b" --version 2>/dev/null)"; fi"#;

fn nothing_installed(host: &str) -> String {
    format!("Nothing was installed on {host}.")
}

fn preflight(ssh: &Ssh, host: &str) -> Result<Found, Error> {
    let out = ssh.run(PREFLIGHT, None).map_err(|e| {
        fail(
            "ssh_failed",
            format!(
                "ssh could not be run here: {e}. {}",
                nothing_installed(host)
            ),
        )
    })?;
    let said = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    if out.status.code() == Some(255) {
        if err.contains("Host key verification failed")
            || err.contains("No ED25519 host key is known")
            || err.contains("host key is not known")
        {
            return Err(fail(
                "ssh_host_unknown",
                format!(
                    "This machine has never connected to {host}, so its identity is unchecked. Run ssh {host} once yourself, then try again. Nothing was installed."
                ),
            ));
        }
        let why = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .map(super::sync::printable)
            .unwrap_or_else(|| "ssh failed".into());
        return Err(fail(
            "ssh_unreachable",
            format!(
                "{host} could not be reached over ssh: {why}. {}",
                nothing_installed(host)
            ),
        ));
    }
    let field = |name: &str| {
        let name = format!("gruntas-preflight {name}");
        said.lines()
            .find_map(|l| l.strip_prefix(&name).map(|v| v.trim().to_string()))
    };
    let uname = field("uname ").unwrap_or_default();
    let windows = || {
        fail(
            "unsupported_os",
            format!(
                "{host} runs Windows, and gruntas adds Linux and macOS machines over ssh. In WSL, which is Linux, it works. {}",
                nothing_installed(host)
            ),
        )
    };
    let mut words = uname.split_whitespace();
    let (system, machine) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let upper = system.to_ascii_uppercase();
    if upper.starts_with("MINGW")
        || upper.starts_with("MSYS")
        || upper.starts_with("CYGWIN")
        || upper.contains("WINDOWS")
    {
        return Err(windows());
    }
    if !out.status.success() || uname.is_empty() {
        // No sh to answer in: native Windows's shells have none.
        return Err(fail(
            "unsupported_os",
            format!(
                "{host} ran no sh for gruntas, so it is not a Linux or macOS machine gruntas can add over ssh (native Windows is refused; WSL, which is Linux, works). {}",
                nothing_installed(host)
            ),
        ));
    }
    let os = match system {
        "Linux" => "linux",
        "Darwin" => "darwin",
        other => {
            return Err(fail(
                "unsupported_os",
                format!(
                    "{host} runs {}, and gruntas adds Linux and macOS machines over ssh. {}",
                    super::sync::printable(other),
                    nothing_installed(host)
                ),
            ));
        }
    };
    let arch = match machine {
        "x86_64" | "amd64" => "amd64",
        "aarch64" | "arm64" => "arm64",
        other => {
            return Err(fail(
                "unsupported_os",
                format!(
                    "{host} is a {} machine, and gruntas is built for x86_64 and arm64. {}",
                    super::sync::printable(other),
                    nothing_installed(host)
                ),
            ));
        }
    };
    let home = field("home ")
        .filter(|h| h.starts_with('/'))
        .ok_or_else(|| {
            fail(
                "ssh_failed",
                format!(
                    "{host} did not say where its home is. {}",
                    nothing_installed(host)
                ),
            )
        })?;
    Ok(Found {
        uname: super::sync::printable(&uname),
        os,
        arch,
        home,
        installed: field("version "),
        there: said
            .lines()
            .filter_map(|l| l.strip_prefix("gruntas-preflight there ").map(|v| v.trim().to_string()))
            .collect(),
    })
}

/// The binaries to push: this machine's own when B is the same OS and
/// architecture and this is the full build, else the verified release.
fn binaries(ctx: &Ctx, found: &Found, version: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let os_here = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let same = found.os == os_here
        && found.arch == super::upgrade::release_arch(std::env::consts::ARCH)
        && cfg!(feature = "sessions");
    if !same {
        return super::upgrade::full_build_for(&super::upgrade::auto::seams(ctx.io.env), version, found.os, found.arch);
    }
    let exe = std::env::current_exe().map_err(|e| {
        fail(
            "not_upgradable",
            format!("this gruntas could not find its own binary: {e}"),
        )
    })?;
    let mut out = vec![(
        "gruntas".to_string(),
        std::fs::read(&exe).map_err(|e| {
            fail(
                "not_upgradable",
                format!("could not read {}: {e}", exe.display()),
            )
        })?,
    )];
    if let Some(mcp) = exe
        .parent()
        .map(|d| d.join("gruntas-mcp"))
        .filter(|p| p.is_file())
    {
        out.push((
            "gruntas-mcp".to_string(),
            std::fs::read(&mcp).map_err(|e| {
                fail(
                    "not_upgradable",
                    format!("could not read {}: {e}", mcp.display()),
                )
            })?,
        ));
    }
    Ok(out)
}

fn tarball(binaries: &[(String, Vec<u8>)]) -> std::io::Result<Vec<u8>> {
    let mut b = tar::Builder::new(Vec::new());
    for (name, data) in binaries {
        let mut h = tar::Header::new_ustar();
        h.set_size(data.len() as u64);
        h.set_mode(0o755);
        h.set_mtime(0);
        h.set_cksum();
        b.append_data(&mut h, name, &data[..])?;
    }
    b.into_inner()
}

/// Unpacks the pushed archive beside the binaries, then has the pushed
/// gruntas put both in place together (`gruntas upgrade place`): the ones
/// they replace kept as the last confirmed version, the receipt written as
/// `machines add`'s (R-AUP-2, R-AUP-15), and a failure leaving what was
/// there as it was, its reason the error's first line. `@VERSION@` is the
/// version pushed. Then the installer's
/// `PATH` line, written only when the directory is not on the `PATH` and
/// the line is not in the profile already.
const PUSH: &str = r#"set -e
d="$HOME/.local/bin"
mkdir -p "$d"
t="$d/.gruntas-push-$$"
mkdir "$t"
trap 'rm -rf "$t"' EXIT
tar -xf - -C "$t"
if ! e=$("$t/gruntas" upgrade place "$d" machinesAdd @VERSION@ --format human 2>&1 >/dev/null); then
  printf '%s\n' "$e" | head -n 1 | sed 's/^✗ //' >&2
  exit 1
fi
case ":$PATH:" in
*":$d:"*) ;;
*)
  case "${SHELL:-}" in
  */zsh) rc="$HOME/.zshrc" ;;
  */bash) rc="$HOME/.bashrc" ;;
  *) rc="$HOME/.profile" ;;
  esac
  line="export PATH=\"$d:\$PATH\""
  if ! grep -qxF "$line" "$rc" 2>/dev/null; then printf '\n# Added by the gruntas installer\n%s\n' "$line" >>"$rc"; fi
  ;;
esac"#;

/// `gruntas machines add <host>`.
pub(super) fn add(ctx: &mut Ctx, host: &str) -> Result<(), Error> {
    check_host(host)?;
    let origin = origin::of(ctx);
    gate(origin, host)?;
    if !(cfg!(target_os = "linux") || cfg!(target_os = "macos")) {
        return Err(fail(
            "unsupported_os",
            "gruntas machines add <host> runs on Linux and macOS. On Windows, run it in WSL",
        ));
    }
    let version = version(ctx);
    if !super::upgrade::is_release(&version) {
        return Err(fail(
            "not_a_release",
            format!(
                "Adding over ssh needs a release build of gruntas here. On {host}, run the install line instead."
            ),
        ));
    }
    // This machine's keys and list first: one that cannot add anyone
    // touches nothing on B.
    drop(super::pairing::adder(ctx)?);

    let ssh = Ssh::open(ctx, host, origin)?;
    let found = preflight(&ssh, host)?;
    let human = ctx.format == Format::Human;
    let say = |ctx: &mut Ctx, line: &str| {
        if human {
            let _ = writeln!(ctx.io.stdout, "{line}");
        }
    };
    say(
        ctx,
        &format!(
            "\n  {host}   {} · over your ssh, nothing new listens\n",
            found.uname
        ),
    );

    // The push, unless B holds this version already.
    let bin = format!("{}/.local/bin/gruntas", found.home);
    let present = found.installed.clone().filter(|v| !v.is_empty());
    let mut pushed: Vec<String> = Vec::new();
    match present.as_deref() {
        Some(v) if v == version => say(ctx, &format!("  ✓ gruntas {version} is there already")),
        Some(v) if super::upgrade::is_release(v) && super::upgrade::version_less(&version, v) => {
            return Err(fail(
                "newer_there",
                format!(
                    "{host} runs a newer gruntas. Upgrade this machine first. {}",
                    nothing_installed(host)
                ),
            ));
        }
        _ => {
            let files = binaries(ctx, &found, &version).map_err(|mut e| {
                e.body.insert("fix".into(), json!(nothing_installed(host)));
                e
            })?;
            let archive = tarball(&files).map_err(|e| {
                fail(
                    "ssh_failed",
                    format!(
                        "the push could not be packed: {e}. {}",
                        nothing_installed(host)
                    ),
                )
            })?;
            let out = ssh.run(&PUSH.replace("@VERSION@", &quote(&version)), Some(&archive)).map_err(|e| {
                fail(
                    "ssh_failed",
                    format!(
                        "ssh could not be run here: {e}. {}",
                        nothing_installed(host)
                    ),
                )
            })?;
            if !out.status.success() {
                let why = String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .map(super::sync::printable)
                    .unwrap_or_default();
                return Err(fail(
                    "push_failed",
                    format!(
                        "gruntas could not be installed on {host} ({why}). {}",
                        nothing_installed(host)
                    ),
                ));
            }
            pushed = files.into_iter().map(|(name, _)| name).filter(|n| !found.there.contains(n)).collect();
            say(ctx, &format!("  ✓ gruntas {version} installed"));
        }
    }

    // The enrolment, once more with new keys if B's are a removed machine's.
    let mut enrolled = enrol_over(ctx, &ssh, &bin, false, origin);
    if matches!(&enrolled, Err((e, false)) if e.0 == enrol::REMOVED) {
        enrolled = enrol_over(ctx, &ssh, &bin, true, origin);
    }
    let (done, lines, unannounced) = match enrolled {
        Ok(done) => done,
        Err((e, listed)) => {
            let why = super::sync::printable(&e.0);
            if listed {
                return Err(fail(
                    "enrol_failed",
                    format!(
                        "{host} is on your machines, but its setup did not finish ({why}). Run gruntas machines add {host} again to finish it."
                    ),
                ));
            }
            if !pushed.is_empty() {
                let files: Vec<String> = pushed
                    .iter()
                    .map(|n| quote(&format!("{}/.local/bin/{n}", found.home)))
                    .collect();
                let removed = ssh
                    .run(&format!("rm -f {}", files.join(" ")), None)
                    .is_ok_and(|o| o.status.success());
                // The claim only when gruntas itself was this run's to take
                // back: one it upgraded in place stays, upgraded.
                if removed && pushed.iter().any(|n| n == "gruntas") {
                    return Err(fail(
                        "enrol_failed",
                        format!(
                            "{host} could not be added ({why}). Nothing was added; gruntas was removed from {host}."
                        ),
                    ));
                }
            }
            return Err(fail(
                "enrol_failed",
                format!(
                    "{host} could not be added ({why}). Nothing was added to your machines; run gruntas machines add {host} again."
                ),
            ));
        }
    };
    // Written when the entry was posted; a re-run that found B listed
    // writes one a dropped run left unwritten.
    let unannounced = if done.relisted { announce(ctx, &done, origin).err() } else { unannounced };
    if let Some(e) = unannounced {
        let _ = writeln!(ctx.io.stderr, "gruntas: your machines will say the new machine joined, how unknown. Its announcement was not written: {e}");
    }
    let name = super::sync::printable(&done.device.name);
    if done.relisted {
        say(
            ctx,
            &format!("  ✓ '{name}' is on your machines already; it has the list again."),
        );
    } else {
        say(
            ctx,
            &format!("  ✓ Joined as '{name}'. No code needed: it came through ssh."),
        );
    }
    // The join's second line (A15): whether it can take work.
    if let Some(r) = &done.ready {
        for line in super::ready::lines(r, &name, Some(host)) {
            say(ctx, &format!("  {line}"));
        }
    }
    // D18: B's lines go under the joined line, not after its name, which
    // would push a long name's lines past 72 columns.
    for line in &lines {
        say(ctx, &format!("    {line}"));
    }
    // D18's one next action and 12 lines: a machine not ready has its fix
    // above, and the sessions wait for a screen with room.
    let ready = done.ready.as_ref().is_none_or(|r| r.account.is_some());
    let sessions = if human && !ready { None } else { super::synced::synced_count(ctx) };
    // D18: within 12 lines and 72 columns, so the machines' list is
    // `gruntas machines`'s, not repeated here.
    if human {
        if ready {
            let _ = writeln!(ctx.io.stdout);
        }
        if let Some(n) = sessions {
            let _ = writeln!(ctx.io.stdout, "  {n} sessions are on their way to {name}.");
        }
        let _ = writeln!(ctx.io.stdout, "  Remove: gruntas machines remove {name}");
        return Ok(());
    }
    let summary = format!("'{name}' was added over ssh from {host}");
    super::sessions::emit_data(
        ctx,
        json!({ "name": done.device.name, "os": done.device.os, "host": host, "seq": done.seq, "relisted": done.relisted, "lines": lines, "ready": done.ready.as_ref().map(|r| r.account.is_some()), "readyReason": done.ready.as_ref().map(|r| &r.reason).filter(|r| !r.is_empty()), "cantFetch": done.ready.as_ref().map(|r| &r.cant_fetch[..]).unwrap_or_default() }),
        summary,
    )
}

/// Where this machine's trusted repositories are fetched from, for B to
/// check it can (A15): less those its policy keeps out of sync, and none
/// under a policy that does not read.
fn repositories(ctx: &Ctx) -> gruntas_client::presence::FetchFrom {
    let read = || {
        let home = gruntas_api::home::dir(ctx.io.env).ok()?;
        let policy = gruntas_harness::sync::auto::policy(ctx.io.env, Some(&super::prompt::config_json().ok()?)).ok()?;
        let trusted = gruntas_harness::sync::fleet::trust_store(&home).directories();
        let offered: Vec<String> = trusted.into_iter().filter(|d| policy.opted_out(d, Some(&home)).is_none()).map(|d| d.display().to_string()).collect();
        Some(gruntas_harness::sync::fetchable::offer(&offered, ctx.io.env))
    };
    read().unwrap_or_default()
}

/// B's announcement (R-ONB-32), for a re-run that found B listed: added
/// over ssh, by whom this command's origin says, under the list as it is
/// now. One written already is left. A failure is said, never fatal: B is
/// added, and its line reads "how unknown".
fn announce(ctx: &Ctx, done: &enrol::Enrolled, origin: Origin) -> Result<(), String> {
    let by = origin::by(ctx, origin);
    let a = super::pairing::adder(ctx).map_err(|e| e.to_string())?;
    let b = a.chain.devices().iter().find(|d| d.id() == done.device.id()).map(|d| (d.id(), d.added)).ok_or("the new machine is not on the list read back")?;
    gruntas_harness::sync::joins::announce(&a.client, &a.keys, &a.chain, a.device.id(), &a.signing, b, gruntas_client::store::joined::How::Ssh, by)
}

/// B enrolled, its setup lines, and why its announcement was not written
/// if it was not.
type Enrolment = Result<(enrol::Enrolled, Vec<String>, Option<String>), (enrol::Failed, bool)>;

/// `gruntas enrol --stdio` on B over the connection, A's side run here.
/// The error says whether B was listed by then.
fn enrol_over(ctx: &Ctx, ssh: &Ssh, bin: &str, force: bool, origin: Origin) -> Enrolment {
    // The list as the registry has it now, verified from this machine's pin.
    let a = super::pairing::adder(ctx).map_err(|e| (enrol::Failed(e.to_string()), false))?;
    // Its failure comes back as JSON on stderr, read for its message.
    let script = format!(
        "exec {} enrol --stdio --format json{}",
        quote(bin),
        if force { " --force" } else { "" }
    );
    let mut c = ssh.command(&script);
    let spawned = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = spawned.map_err(|e| {
        (
            enrol::Failed(format!("ssh could not be run here: {e}")),
            false,
        )
    })?;
    let (mut to_b, from_b, mut err_b) = (
        child.stdin.take().expect("piped"),
        child.stdout.take().expect("piped"),
        child.stderr.take().expect("piped"),
    );
    // B's stderr, read beside the channel so it never fills and stalls B.
    let stderr = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err_b.read_to_string(&mut s);
        s
    });
    let mut listed = false;
    let mut lines = Vec::new();
    let mut unannounced = None;
    let by = origin::by(ctx, origin);
    let before = a.entries.len();
    let result = {
        let (store, client, me, signing) = (&a.store, &a.client, a.device.id(), &a.signing);
        let mut keep = |entries: &[SignedEntry]| {
            listed = true;
            let chain = store.save_device_list(entries).map_err(|e| e.to_string())?;
            // B's entry posted: its announcement, at once, so the person's
            // machines read how before B's setup has run (R-ONB-32).
            if entries.len() > before {
                let b = chain.devices().iter().find(|d| d.added == chain.head().seq && d.kind == gruntas_client::device_chain::Kind::Device).map(|d| (d.id(), d.added));
                let written = match (b, store.user_keys()) {
                    (Some(b), Ok(Some(keys))) => gruntas_harness::sync::joins::announce(client, &keys, &chain, me, signing, b, gruntas_client::store::joined::How::Ssh, by.clone()),
                    _ => Err("the new machine's entry or this machine's keys did not read".into()),
                };
                unannounced = written.err();
            }
            Ok(())
        };
        let side = HostSide {
            client: &a.client,
            device: &a.device,
            signing: &a.signing,
            entries: a.entries,
            chain: a.chain,
            keys: a.keys,
            repositories: repositories(ctx),
        };
        enrol::host(
            side,
            &mut BufReader::new(from_b),
            &mut to_b,
            &mut keep,
            &mut |line| lines.push(line.to_string()),
        )
    };
    drop(to_b);
    let _ = child.wait();
    let said = stderr.join().unwrap_or_default();
    match result {
        Ok(done) => Ok((done, lines, unannounced)),
        Err(e) => {
            // B's own reason, when it gave one, says more than A's.
            let b_said = serde_json::from_str::<serde_json::Value>(said.find("{\n").map_or(said.trim(), |at| said[at..].trim()))
                .ok()
                .and_then(|v| message_in(&v))
                .map(|m| super::sync::printable(&m));
            let e = match b_said {
                Some(why) if e.0 != enrol::REMOVED && !why.is_empty() => {
                    enrol::Failed(format!("{}; {host} said: {why}", e.0, host = ssh.host))
                }
                _ => e,
            };
            Err((e, listed))
        }
    }
}

/// The sentence a JSON failure is told in (its `fix`, else a `message`),
/// however deep.
fn message_in(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::Object(m) => gruntas_api::error::reason(v).or_else(|| m.values().find_map(message_in)),
        serde_json::Value::Array(a) => a.iter().find_map(message_in),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_is_never_an_option() {
        assert!(check_host("-oProxyCommand=touch /tmp/x").is_err());
        assert!(check_host("-p").is_err());
        assert!(check_host("box name").is_err());
        assert!(check_host("K7QF-9M3X").is_err(), "a pairing code is not a host");
        assert!(check_host("nas2-back").is_ok(), "a lower-case host of a code's shape is a host");
        assert!(check_host("ada@studio").is_ok());
        assert!(check_host("studio").is_ok());
    }

    #[test]
    fn quoting_survives_a_quote() {
        assert_eq!(quote("a'b"), r"'a'\''b'");
    }
}
