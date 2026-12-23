//! The binaries beside the live ones (D10, D12): a release staged there
//! until the restart (R-AUP-6), the live binaries kept as the last
//! confirmed version (R-AUP-13), the staged ones swapped in together, undone
//! if any rename fails (R-AUP-11), and the receipt that says gruntas
//! installed them (R-AUP-2). `gruntas upgrade`, the installer and `gruntas
//! machines add` (through `gruntas upgrade place`), the checker and the
//! daemon's restart all place binaries through here.
//!
//! The directory may be shared with other users or programs, so nothing
//! here writes through a name someone else could have made first: a staged
//! binary is a fresh, exclusively created file; a kept or swapped-in one is
//! a hard link made at a fresh name, which `link` refuses where anything
//! already is, a symlink included; and every name ends up in place by
//! rename. Each changes the record only under its lock (`state::lock`),
//! which a swap holds from its first check to its last rename.

use super::release::is_release;
use super::state::{self, Binaries, BinaryState, Installer, Kept, Receipt};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The binaries a release carries, every one of which is staged and
/// swapped together.
pub const BINARIES: [&str; 2] = ["gruntas", "gruntas-mcp"];

/// The name a kept plugin bundle archive stands for.
pub const PLUGINS: &str = "plugins";

/// The record's key for the live version's plugin bundle archive, kept
/// beside the binaries after the swap that brought it in, so the next swap
/// keeps it as the last confirmed one with its binaries: `{ "version",
/// "path", "sha256" }`. Among the record's fields this build does not name
/// (`BinaryState::rest`), so every gruntas keeps it.
pub const LIVE_PLUGINS: &str = "livePlugins";

/// The live version's plugin archive as the record has it, when it names a
/// dot-prefixed file beside the binaries with a SHA-256: its version and
/// the file. A trial's confirmation keeps it as the confirmed version's.
pub fn live_plugins(s: &BinaryState) -> Option<(String, Kept)> {
    let v = s.rest.get(LIVE_PLUGINS)?;
    let version = v.get("version")?.as_str()?.to_string();
    let path = v.get("path")?.as_str()?.to_string();
    let sha256 = v.get("sha256")?.as_str()?.to_string();
    let plain =
        path.starts_with('.') && path != "." && path != ".." && !path.contains(['/', '\\', '\0']);
    let hex = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
    (plain && hex).then(|| {
        (
            version,
            Kept {
                name: PLUGINS.into(),
                path,
                sha256,
                ..Kept::default()
            },
        )
    })
}

/// The names a plugin bundle archive is staged under (`stage`), which it
/// keeps as the live or the last confirmed one: what a trial may remove
/// when the record lets a bundle go, and nothing else.
pub const BUNDLE_PREFIX: &str = ".gruntas-plugins.staged-";

/// Whether `path`, from the record, names a plugin bundle archive
/// (`BUNDLE_PREFIX`): never a binary, a kept copy of one, or the record.
pub fn is_bundle(path: &str) -> bool {
    path.starts_with(BUNDLE_PREFIX) && !path.contains(['/', '\\', '\0'])
}

/// Records `live`, a release's version and its plugin bundle archive, as
/// the live one (`LIVE_PLUGINS`), or that none is: a swap and a rollback
/// both say which bundle is in place.
pub fn set_live_plugins(s: &mut BinaryState, live: Option<(&str, &Kept)>) {
    match live {
        Some((version, k)) => s.rest.insert(
            LIVE_PLUGINS.into(),
            serde_json::json!({ "version": version, "path": k.path, "sha256": k.sha256 }),
        ),
        None => s.rest.remove(LIVE_PLUGINS),
    };
}

/// A plugin bundle put in place with a swap (R-AUP-16), what was there
/// before it held until the swap keeps or undoes it
/// (`gruntas_harness::plugins::Placed`).
pub trait Placement {
    /// The swap is done: what was there before goes.
    fn keep(self: Box<Self>);
    /// The swap failed after it: what was there before comes back.
    fn undo(self: Box<Self>) -> Result<(), String>;
}

/// A swap's plugin step: the staged bundle archive kept beside the binaries
/// in the directory given, of the release given, put in place where the
/// harnesses read it. The caller knows where that is (the gruntas home);
/// a build with no plugins gives none.
pub type PlacePlugins<'a> = &'a dyn Fn(&Path, &Kept, &str) -> Result<Box<dyn Placement>, String>;

/// `data`'s SHA-256, lower-case hex.
pub fn sha256(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The SHA-256 of the file at `path`, which must be a regular file owned by
/// this user: opened without following a symlink, and checked as opened.
pub fn sha256_of(path: &Path) -> Result<String, String> {
    use sha2::Digest;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| format!("{} could not be read: {e}", path.display()))?;
    let meta = f
        .metadata()
        .map_err(|e| format!("{} could not be read: {e}", path.display()))?;
    ours(path, &meta)?;
    let mut hash = sha2::Sha256::new();
    let mut r = std::io::BufReader::with_capacity(1 << 20, f);
    loop {
        let buf = std::io::BufRead::fill_buf(&mut r)
            .map_err(|e| format!("{} could not be read: {e}", path.display()))?;
        if buf.is_empty() {
            break;
        }
        hash.update(buf);
        let n = buf.len();
        std::io::BufRead::consume(&mut r, n);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// A regular file this user owns, or why not.
fn ours(path: &Path, meta: &std::fs::Metadata) -> Result<(), String> {
    if !meta.file_type().is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    // SAFETY: geteuid has no preconditions and cannot fail.
    if meta.uid() != unsafe { libc::geteuid() } {
        return Err(format!("{} is owned by someone else", path.display()));
    }
    Ok(())
}

/// The directory's own entries made durable: a rename or a new name in it
/// survives a crash once this returns.
fn sync_dir(dir: &Path) {
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
}

/// Fresh names in `dir`: `prefix`, then something no one can guess ahead.
fn fresh_names(dir: &Path, prefix: &str) -> impl Iterator<Item = PathBuf> {
    let (dir, prefix) = (dir.to_path_buf(), prefix.to_string());
    (0..10_000u32).map(move |attempt| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        dir.join(format!(
            "{prefix}{:x}{:x}",
            nanos.wrapping_add(attempt.wrapping_mul(7919)) ^ std::process::id(),
            attempt
        ))
    })
}

/// A hard link to `from` at the first of `names` nothing is at yet. `link`
/// never follows or replaces what is at the name, so a symlink planted
/// there is passed over, never written through.
fn link_fresh(from: &Path, names: &mut dyn Iterator<Item = PathBuf>) -> std::io::Result<PathBuf> {
    for to in names {
        match std::fs::hard_link(from, &to) {
            Ok(()) => return Ok(to),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("no fresh name was free"))
}

/// Removes the kept files of `old` that `new` does not name.
fn remove_unnamed(dir: &Path, old: Option<&Binaries>, new: Option<&Binaries>) {
    let named =
        |p: &str| new.is_some_and(|n| n.files.iter().chain(&n.plugins).any(|k| k.path == p));
    for k in old
        .into_iter()
        .flat_map(|b| b.files.iter().chain(&b.plugins))
    {
        if !named(&k.path) {
            let _ = std::fs::remove_file(dir.join(&k.path));
        }
    }
}

/// Release `version`'s binaries, by name and bytes, staged in `dir` beside
/// the live ones (R-AUP-6): each written to a fresh, exclusively created
/// dot-prefixed name, synced, then recorded as `staged` with its SHA-256.
/// Every one of `BINARIES` must be there. The release's plugin bundle
/// archive, when it carries one (R-AUP-16), is staged with them. A failure
/// removes what this wrote and leaves the live binaries and any earlier
/// staging as they were; once recorded, the staging it replaces is removed.
pub fn stage(
    dir: &Path,
    version: &str,
    files: &[(String, Vec<u8>)],
    plugins: Option<&[u8]>,
) -> Result<(), String> {
    if !is_release(version) {
        return Err(format!("{version:?} is not a release version"));
    }
    for name in BINARIES {
        if !files.iter().any(|(n, _)| n == name) {
            return Err(format!("release v{version} holds no {name}"));
        }
    }
    let mut written: Vec<Kept> = Vec::new();
    let undo = |written: &[Kept]| {
        for k in written {
            let _ = std::fs::remove_file(dir.join(&k.path));
        }
    };
    for name in BINARIES {
        let data = &files
            .iter()
            .find(|(n, _)| n == name)
            .expect("checked above")
            .1;
        match write_fresh(dir, &format!(".{name}.staged-"), data) {
            Ok(path) => written.push(Kept {
                name: name.into(),
                path,
                sha256: sha256(data),
                ..Kept::default()
            }),
            Err(e) => {
                undo(&written);
                return Err(format!(
                    "{name} of release v{version} could not be staged in {}: {e}",
                    dir.display()
                ));
            }
        }
    }
    let mut bundles = None;
    if let Some(data) = plugins {
        match write_fresh(dir, BUNDLE_PREFIX, data) {
            Ok(path) => {
                bundles = Some(Kept {
                    name: PLUGINS.into(),
                    path,
                    sha256: sha256(data),
                    ..Kept::default()
                })
            }
            Err(e) => {
                undo(&written);
                return Err(format!(
                    "the plugins of release v{version} could not be staged in {}: {e}",
                    dir.display()
                ));
            }
        }
    }
    written.extend(bundles.clone());
    sync_dir(dir);
    let files = written
        .iter()
        .filter(|k| k.name != PLUGINS)
        .cloned()
        .collect();
    let new = Binaries {
        version: version.into(),
        files,
        plugins: bundles,
        ..Binaries::default()
    };
    let recorded = state::modify(dir, |s| (s.staged.replace(new.clone()), true));
    match recorded {
        Ok(old) => {
            remove_unnamed(dir, old.as_ref(), Some(&new));
            Ok(())
        }
        Err(e) => {
            undo(&written);
            Err(e)
        }
    }
}

/// `data` in a fresh, exclusively created executable file in `dir` named
/// `prefix` and a random part, synced; answers its file name.
fn write_fresh(dir: &Path, prefix: &str, data: &[u8]) -> std::io::Result<String> {
    let (mut f, path) = crate::tempfile::create_file(dir, prefix, "", 0o755)?;
    let written = f
        .write_all(data)
        .and_then(|()| f.set_permissions(std::fs::Permissions::from_mode(0o755)))
        .and_then(|()| f.sync_all());
    if let Err(e) = written {
        let _ = std::fs::remove_file(&path);
        return Err(e);
    }
    Ok(path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default())
}

/// A live binary set aside before a swap: a hard link to it at a fresh
/// dot-prefixed name, made without opening any path, so nothing is written
/// anywhere. What an undo puts back, and what becomes the last confirmed
/// copy when the live version is one (`keep`).
struct Aside {
    name: &'static str,
    /// Its file name in the directory.
    path: String,
    /// The live binary as found: what the link must be.
    meta: std::fs::Metadata,
}

/// Each live binary in `dir` there is, set aside (`Aside`). A failure
/// removes the links it made.
fn set_aside(dir: &Path) -> Result<Vec<Aside>, String> {
    let mut aside: Vec<Aside> = Vec::new();
    let result = (|| {
        for name in BINARIES {
            let live = dir.join(name);
            let meta = match std::fs::symlink_metadata(&live) {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("{} could not be read: {e}", live.display())),
            };
            let at = link_fresh(&live, &mut fresh_names(dir, &format!(".{name}.confirmed-")))
                .map_err(|e| format!("{} could not be set aside: {e}", live.display()))?;
            let path = at
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            aside.push(Aside {
                name,
                path,
                meta: meta.clone(),
            });
            let linked = std::fs::symlink_metadata(&at)
                .map_err(|e| format!("{} could not be read: {e}", at.display()))?;
            if (linked.dev(), linked.ino()) != (meta.dev(), meta.ino()) {
                return Err(format!("{} changed while it was set aside", live.display()));
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => {
            sync_dir(dir);
            Ok(aside)
        }
        Err(e) => {
            remove_aside(dir, &aside);
            Err(e)
        }
    }
}

fn remove_aside(dir: &Path, aside: &[Aside]) {
    for a in aside {
        let _ = std::fs::remove_file(dir.join(&a.path));
    }
}

/// The binaries set aside, kept as the last confirmed version `version`:
/// each a regular file this user owns, with its SHA-256. None when there
/// was no live `gruntas`, or one is no file a rollback may run (a symlink,
/// someone else's): the swap goes ahead, the last confirmed left as it is.
fn keep(dir: &Path, aside: &[Aside], version: &str) -> Result<Option<Binaries>, String> {
    if !aside.iter().any(|a| a.name == BINARIES[0])
        || aside
            .iter()
            .any(|a| ours(&dir.join(a.name), &a.meta).is_err())
    {
        return Ok(None);
    }
    let mut files = Vec::new();
    for a in aside {
        files.push(Kept {
            name: a.name.into(),
            path: a.path.clone(),
            sha256: sha256_of(&dir.join(&a.path))?,
            ..Kept::default()
        });
    }
    Ok(Some(Binaries {
        version: version.into(),
        files,
        ..Binaries::default()
    }))
}

/// How a swap runs: which version the live binaries are, and who, if
/// anyone, the receipt names afterwards.
#[derive(Debug, Clone)]
pub struct Swap {
    /// The live binaries' version, kept as the last confirmed one before
    /// they are replaced (R-AUP-13, R-AUP-15). None, or a version on trial
    /// right now (unless `keep_on_trial`), keeps nothing and leaves the
    /// last confirmed as it is: a version not yet through its trial is not
    /// confirmed.
    pub live: Option<String>,
    /// The receipt written for the version swapped in: `gruntas upgrade`,
    /// the installer and `machines add` write one (R-AUP-2); the daemon's
    /// restart leaves the receipt as it is.
    pub by: Option<Installer>,
    /// When, for the receipt.
    pub now: jiff::Timestamp,
    /// The device and inode of the binary that says it is `live` (the
    /// running one's, captured as it started): when the live `gruntas` is
    /// another file by the time the swap holds the lock, another swap came
    /// first, and nothing is kept under `live`'s version.
    pub running: Option<(u64, u64)>,
    /// The live version kept as the last confirmed even when it is on
    /// trial: the daemon's fresh restart sets it (a machine's first
    /// version, serving and announced, replaced inside its first trial,
    /// R-AUP-13), so a machine always has a version to roll back to after
    /// its first upgrade. `gruntas upgrade`, the installer and `machines
    /// add` never set it.
    pub keep_on_trial: bool,
}

/// What a swap did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Swapped {
    /// The version swapped in.
    pub version: String,
    /// The version kept as the last confirmed, when one was.
    pub kept: Option<String>,
}

/// The staged release swapped in (R-AUP-11): each staged binary checked
/// against its SHA-256, the live ones kept as the last confirmed version
/// (`Swap::live`), then each staged one linked to a fresh name and renamed
/// over its live name. If any rename fails, or the plugins' move does, the
/// ones done are put back, from the kept copies, and the error said; the
/// staging is left for the next try. Done, the record says the kept
/// version is the last confirmed, nothing is staged, and the receipt is
/// `Swap::by`'s. Answers the version swapped in. Holds the record's lock
/// throughout.
pub fn swap(dir: &Path, how: &Swap, plugins: Option<PlacePlugins>) -> Result<Swapped, String> {
    swap_with(dir, how, plugins, &mut |from, to| std::fs::rename(from, to))
}

/// `swap`, renaming each staged binary into place with `rename`: a test's
/// way to make one fail.
pub fn swap_with(
    dir: &Path,
    how: &Swap,
    plugins: Option<PlacePlugins>,
    rename: &mut dyn FnMut(&Path, &Path) -> std::io::Result<()>,
) -> Result<Swapped, String> {
    let held = state::lock(dir)?;
    let mut s = held.read()?;
    let staged = s
        .staged
        .clone()
        .ok_or_else(|| format!("nothing is staged in {}", dir.display()))?;
    for name in BINARIES {
        let k = staged
            .files
            .iter()
            .find(|k| k.name == name)
            .ok_or_else(|| format!("the staged v{} has no {name}", staged.version))?;
        let got = sha256_of(&dir.join(&k.path))?;
        if got != k.sha256 {
            return Err(format!(
                "the staged {name} ({}) does not match its SHA-256 in the record",
                k.path
            ));
        }
    }
    // Every live binary set aside first, whatever its version, so a failed
    // rename always has what was there to put back.
    let aside = set_aside(dir)?;
    // A trial ends confirmed (and cleared) or rolled back; one still in the
    // record, a deliberate exit marked or not, is a version not confirmed.
    let on_trial = |v: &str| s.trial.as_ref().is_some_and(|t| t.version == v);
    let live_bundles = live_plugins(&s);
    // A live binary that is a staged one's very file is a swap of this
    // staging cut short (a crash between the renames), and a live `gruntas`
    // that is not the running one's file is one another swap put there:
    // either way the live binaries are not `live`'s version.
    let ino = |m: &std::fs::Metadata| (m.dev(), m.ino());
    let staged_inos: Vec<(u64, u64)> = staged
        .files
        .iter()
        .filter_map(|k| std::fs::symlink_metadata(dir.join(&k.path)).ok())
        .map(|m| ino(&m))
        .collect();
    let cut_short = aside.iter().any(|a| staged_inos.contains(&ino(&a.meta)));
    let replaced = how.running.is_some_and(|r| {
        aside
            .iter()
            .any(|a| a.name == BINARIES[0] && ino(&a.meta) != r)
    });
    let mut kept =
        match how.live.as_deref().filter(|v| {
            is_release(v) && (how.keep_on_trial || !on_trial(v)) && !cut_short && !replaced
        }) {
            Some(v) => keep(dir, &aside, v).inspect_err(|_| remove_aside(dir, &aside))?,
            None => None,
        };
    // The live version's plugins go with its binaries.
    if let Some(k) = kept.as_mut() {
        k.plugins = live_bundles
            .as_ref()
            .filter(|(v, _)| *v == k.version)
            .map(|(_, p)| p.clone());
    }

    // Each live name swapped so far, for the undo.
    let mut done: Vec<&str> = Vec::new();
    let undo = |done: &[&str]| -> Vec<String> {
        let mut failed = Vec::new();
        for name in done.iter().rev() {
            let live = dir.join(name);
            let back = match aside.iter().find(|a| a.name == *name) {
                Some(a) => link_fresh(
                    &dir.join(&a.path),
                    &mut fresh_names(dir, &format!(".{name}.undo-")),
                )
                .and_then(|tmp| {
                    std::fs::rename(&tmp, &live).inspect_err(|_| drop(std::fs::remove_file(&tmp)))
                }),
                // Nothing was there before.
                None => std::fs::remove_file(&live),
            };
            if let Err(e) = back {
                failed.push(format!("{}: {e}", live.display()));
            }
        }
        sync_dir(dir);
        failed
    };
    let undone = |why: String, done: &[&str]| -> String {
        let failed = undo(done);
        remove_aside(dir, &aside);
        if failed.is_empty() {
            format!("{why}. The live binaries are as they were")
        } else {
            format!(
                "{why}, and putting back what was swapped failed too ({}). Reinstall gruntas",
                failed.join(", ")
            )
        }
    };
    for name in BINARIES {
        let k = staged
            .files
            .iter()
            .find(|k| k.name == name)
            .expect("checked above");
        let live = dir.join(name);
        let tmp = match link_fresh(
            &dir.join(&k.path),
            &mut fresh_names(dir, &format!(".{name}.swap-")),
        ) {
            Ok(t) => t,
            Err(e) => {
                return Err(undone(
                    format!("{} could not be swapped in: {e}", live.display()),
                    &done,
                ));
            }
        };
        if let Err(e) = rename(&tmp, &live) {
            let _ = std::fs::remove_file(&tmp);
            return Err(undone(
                format!("{} could not be swapped in: {e}", live.display()),
                &done,
            ));
        }
        done.push(name);
    }
    // The plugins move with the binaries (R-AUP-16): put in place now, and
    // put back with them should anything after fail.
    let placed = match (plugins, &staged.plugins) {
        (Some(place), Some(k)) => match place(dir, k, &staged.version) {
            Ok(p) => Some(p),
            Err(e) => {
                return Err(undone(
                    format!("the plugins could not be swapped in: {e}"),
                    &done,
                ));
            }
        },
        _ => None,
    };
    sync_dir(dir);

    let old_confirmed = s.confirmed.clone();
    if kept.is_some() {
        s.confirmed = kept.clone();
    }
    s.staged = None;
    if let Some(by) = &how.by {
        s.receipt = Some(Receipt {
            by: by.clone(),
            version: staged.version.clone(),
            at: how.now.to_string(),
            ..Receipt::default()
        });
        // A block was this binary's failing to verify a release (R-AUP-7):
        // binaries a person put here are another binary.
        if s.halt
            .as_ref()
            .is_some_and(|h| h.kind == state::HaltKind::Blocked)
        {
            s.halt = None;
        }
    }
    // The staged bundles are the live ones now, kept for the next swap;
    // ones that were never put in place are not.
    set_live_plugins(
        &mut s,
        staged
            .plugins
            .as_ref()
            .filter(|_| placed.is_some())
            .map(|k| (staged.version.as_str(), k)),
    );
    if let Err(e) = held.write(&s) {
        let undone_plugins = placed.map(|p| p.undo());
        let why = match undone_plugins {
            Some(Err(u)) => format!("the record could not be written: {e}; {u}"),
            _ => format!("the record could not be written: {e}"),
        };
        return Err(undone(why, &done));
    }
    if let Some(p) = placed {
        p.keep();
    }
    // What no part of the record names any more goes: the staged binaries
    // and their bundles unless they were put in place, the confirmed ones
    // replaced, and the earlier live bundles not kept as confirmed.
    let named = |p: &str| {
        [&s.confirmed, &s.staged]
            .into_iter()
            .flatten()
            .flat_map(|b| b.files.iter().chain(&b.plugins))
            .any(|k| k.path == p)
            || live_plugins(&s).is_some_and(|(_, k)| k.path == p)
    };
    let gone: Vec<&Kept> = staged
        .files
        .iter()
        .chain(&staged.plugins)
        .chain(
            old_confirmed
                .iter()
                .flat_map(|b| b.files.iter().chain(&b.plugins)),
        )
        .chain(live_bundles.iter().map(|(_, k)| k))
        .collect();
    for k in gone {
        if !named(&k.path) {
            let _ = std::fs::remove_file(dir.join(&k.path));
        }
    }
    if kept.is_none() {
        remove_aside(dir, &aside);
    }
    sync_dir(dir);
    Ok(Swapped {
        version: staged.version,
        kept: kept.map(|k| k.version),
    })
}

/// What adoption (R-AUP-2) is judged on: the binary as found, and who asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    /// A regular file, not a symlink.
    pub regular: bool,
    /// Its owner's user id.
    pub owner: u32,
    /// The user asking.
    pub user: u32,
    /// Its directory is writable by the user.
    pub dir_writable: bool,
}

/// Whether a release binary at `exe` with no receipt may be adopted
/// (R-AUP-2): it sits in `home`'s `.local/bin` or `bin`, it is a regular
/// file the user owns, and the user may write its directory. Anything else
/// (`~/.cargo/bin`, `/nix/store`, a Homebrew prefix, a file someone else
/// owns) is unsupported, with the reason.
pub fn adoption(exe: &Path, home: &Path, found: Found) -> Result<(), String> {
    let dir = exe.parent().unwrap_or(Path::new(""));
    let homes = [home.join(".local/bin"), home.join("bin")];
    if !homes.iter().any(|h| h == dir) {
        return Err(format!(
            "{} is not ~/.local/bin or ~/bin, where gruntas installs itself, so another installer may own it",
            dir.display()
        ));
    }
    if !found.regular {
        return Err(format!("{} is not a regular file", exe.display()));
    }
    if found.owner != found.user {
        return Err(format!("{} is owned by someone else", exe.display()));
    }
    if !found.dir_writable {
        return Err(format!("{} is not writable by you", dir.display()));
    }
    Ok(())
}

/// `adoption` judged on the file system: `exe` and `home` as they are
/// found, symlinks in the home's own path and in the binary's directory
/// resolved alike, so the two compare like with like. (On macOS `/var` is
/// a link to `/private/var`, and the system may name the running binary
/// either way.) The binary itself is not resolved: a symlink there is no
/// regular file.
pub fn adoptable(exe: &Path, home: &Path) -> Result<(), String> {
    let home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    let dir = exe.parent().unwrap_or(Path::new("."));
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let exe = &match exe.file_name() {
        Some(name) => dir.join(name),
        None => exe.to_path_buf(),
    };
    let meta = std::fs::symlink_metadata(exe)
        .map_err(|e| format!("{} could not be read: {e}", exe.display()))?;
    let dir = dir.as_path();
    let c = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes())
        .map_err(|_| format!("{} is no path", dir.display()))?;
    // SAFETY: `c` is a NUL-terminated path; access reads it and nothing else.
    let dir_writable = unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let user = unsafe { libc::geteuid() };
    adoption(
        exe,
        &home,
        Found {
            regular: meta.file_type().is_file(),
            owner: meta.uid(),
            user,
            dir_writable,
        },
    )
}

/// What `adopt` found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Adopted {
    /// A receipt was there already, by whoever wrote it.
    Already(Installer),
    /// Adopted now: a receipt written for it.
    Now,
}

/// The release binary `exe`, version `version`, adopted once (R-AUP-2): a
/// receipt written beside it, by `adopted`, when it has none and
/// `adoptable` allows. A receipt already there is left as it is.
pub fn adopt(
    exe: &Path,
    home: &Path,
    version: &str,
    now: jiff::Timestamp,
) -> Result<Adopted, String> {
    if !is_release(version) {
        return Err(format!("{version} is not a release build"));
    }
    let dir = exe
        .parent()
        .ok_or_else(|| format!("{} has no directory", exe.display()))?;
    // Judged before any lock is made: a directory gruntas does not own gets
    // no file of gruntas's.
    if !BinaryState::path(dir).exists() {
        adoptable(exe, home)?;
    }
    let held = state::lock(dir)?;
    let mut s = held.read()?;
    if let Some(r) = &s.receipt {
        return Ok(Adopted::Already(r.by.clone()));
    }
    adoptable(exe, home)?;
    s.receipt = Some(Receipt {
        by: Installer::Adopted,
        version: version.into(),
        at: now.to_string(),
        ..Receipt::default()
    });
    held.write(&s)?;
    Ok(Adopted::Now)
}

/// What a person's `gruntas upgrade` resumes (R-AUP-14): a pause, the
/// releases a rollback skipped, and the failures in a row, cleared even
/// when there is nothing newer. Answers whether anything was cleared.
pub fn resume(dir: &Path) -> Result<bool, String> {
    if !BinaryState::path(dir).exists() {
        return Ok(false);
    }
    state::modify(dir, |s: &mut BinaryState| {
        let paused = s
            .halt
            .as_ref()
            .is_some_and(|h| h.kind == state::HaltKind::Paused);
        let changed = paused || !s.skipped.is_empty() || s.failures != 0;
        if paused {
            s.halt = None;
        }
        s.skipped.clear();
        s.failures = 0;
        (changed, changed)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autoupgrade::state::{Halt, HaltKind, Trial};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gruntas-upgrade-place-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn release(version: &str) -> Vec<(String, Vec<u8>)> {
        BINARIES
            .iter()
            .map(|n| {
                (
                    n.to_string(),
                    format!("#!/bin/sh\necho {n} {version}\n").into_bytes(),
                )
            })
            .collect()
    }

    /// The live binaries as `release(version)` would have put them.
    fn live(dir: &Path, version: &str) {
        for (n, data) in release(version) {
            std::fs::write(dir.join(&n), data).unwrap();
        }
    }

    fn read_live(dir: &Path) -> Vec<Vec<u8>> {
        BINARIES
            .iter()
            .map(|n| std::fs::read(dir.join(n)).unwrap())
            .collect()
    }

    fn how(live: &str, by: Option<Installer>) -> Swap {
        Swap {
            live: Some(live.into()),
            by,
            now: "2026-12-12T03:10:00Z".parse().unwrap(),
            running: None,
            keep_on_trial: false,
        }
    }

    /// The dot-prefixed files in `dir` other than the record and its lock.
    fn kept_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with('.') && n != state::FILE && n != state::LOCK)
            .collect();
        names.sort();
        names
    }

    #[test]
    fn r_aup_6_staging_writes_fresh_synced_names_and_leaves_the_live_binaries() {
        let dir = scratch("stage");
        live(&dir, "2026.12.11");
        let before = read_live(&dir);
        stage(&dir, "2026.12.12", &release("2026.12.12"), None).unwrap();
        assert_eq!(
            read_live(&dir),
            before,
            "the live binaries are byte for byte as they were"
        );
        let staged = state::read(&dir).unwrap().staged.unwrap();
        assert_eq!(staged.version, "2026.12.12");
        for (k, (name, data)) in staged.files.iter().zip(release("2026.12.12")) {
            assert!(
                k.name == name && k.path.starts_with(&format!(".{name}.staged-")),
                "{k:?}"
            );
            assert_eq!(std::fs::read(dir.join(&k.path)).unwrap(), data);
            assert_eq!(
                (
                    k.sha256.as_str(),
                    std::fs::metadata(dir.join(&k.path))
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o777
                ),
                (sha256(&data).as_str(), 0o755)
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r_aup_6_an_incomplete_release_stages_nothing_and_a_newer_one_replaces_the_older() {
        let dir = scratch("replace");
        live(&dir, "2026.12.11");
        stage(&dir, "2026.12.12", &release("2026.12.12"), None).unwrap();
        let first = state::read(&dir).unwrap().staged.unwrap();
        let only_one = vec![release("2026.12.13").remove(0)];
        assert!(
            stage(&dir, "2026.12.13", &only_one, None)
                .unwrap_err()
                .contains("holds no gruntas-mcp")
        );
        assert_eq!(
            state::read(&dir).unwrap().staged.unwrap(),
            first,
            "the earlier staging stands"
        );
        assert_eq!(
            kept_names(&dir).len(),
            2,
            "nothing of the failed one is left: {:?}",
            kept_names(&dir)
        );
        stage(&dir, "2026.12.13", &release("2026.12.13"), None).unwrap();
        let second = state::read(&dir).unwrap().staged.unwrap();
        assert_eq!(second.version, "2026.12.13");
        assert!(
            first.files.iter().all(|k| !dir.join(&k.path).exists()),
            "the older staging is gone"
        );
        assert_eq!(kept_names(&dir).len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r_aup_11_both_binaries_swap_in_and_the_live_ones_are_kept_as_last_confirmed() {
        let dir = scratch("swap");
        live(&dir, "2026.12.11");
        let before = read_live(&dir);
        let inode = std::fs::metadata(dir.join("gruntas")).unwrap().ino();
        stage(&dir, "2026.12.12", &release("2026.12.12"), None).unwrap();
        assert_eq!(
            swap(&dir, &how("2026.12.11", Some(Installer::Upgrade)), None).unwrap(),
            Swapped {
                version: "2026.12.12".into(),
                kept: Some("2026.12.11".into())
            }
        );
        assert_eq!(
            read_live(&dir),
            release("2026.12.12")
                .into_iter()
                .map(|(_, d)| d)
                .collect::<Vec<_>>()
        );
        let s = state::read(&dir).unwrap();
        assert!(s.staged.is_none());
        let r = s.receipt.unwrap();
        assert_eq!(
            (r.by, r.version.as_str(), r.at.as_str()),
            (Installer::Upgrade, "2026.12.12", "2026-12-12T03:10:00Z")
        );
        let confirmed = s.confirmed.unwrap();
        assert_eq!(confirmed.version, "2026.12.11");
        for (k, data) in confirmed.files.iter().zip(&before) {
            assert_eq!(
                k.sha256,
                sha256(data),
                "the last confirmed copy matches its recorded SHA-256"
            );
            assert_eq!(&std::fs::read(dir.join(&k.path)).unwrap(), data);
        }
        assert_eq!(
            std::fs::metadata(dir.join(&confirmed.files[0].path))
                .unwrap()
                .ino(),
            inode,
            "kept by hard link: the very file, not a copy"
        );
        assert_eq!(
            kept_names(&dir).len(),
            2,
            "only the kept copies are left: {:?}",
            kept_names(&dir)
        );

        // The next swap keeps the next version and lets the older copies go.
        stage(&dir, "2026.12.13", &release("2026.12.13"), None).unwrap();
        swap(&dir, &how("2026.12.12", None), None).unwrap();
        let s = state::read(&dir).unwrap();
        assert_eq!(
            (
                s.confirmed.unwrap().version.as_str(),
                s.receipt.unwrap().version.as_str()
            ),
            ("2026.12.12", "2026.12.12"),
            "the daemon's swap leaves the receipt"
        );
        assert_eq!(kept_names(&dir).len(), 2, "{:?}", kept_names(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r_aup_11_a_failed_second_rename_puts_the_first_back() {
        let dir = scratch("undo");
        live(&dir, "2026.12.11");
        let before = read_live(&dir);
        stage(&dir, "2026.12.12", &release("2026.12.12"), None).unwrap();
        let staged = state::read(&dir).unwrap();
        let mut calls = 0;
        let e = swap_with(
            &dir,
            &how("2026.12.11", Some(Installer::Upgrade)),
            None,
            &mut |from, to| {
                calls += 1;
                if calls == 2 {
                    Err(std::io::Error::other("disk on fire"))
                } else {
                    std::fs::rename(from, to)
                }
            },
        )
        .unwrap_err();
        assert!(
            e.contains("disk on fire") && e.contains("as they were"),
            "{e}"
        );
        assert_eq!(
            read_live(&dir),
            before,
            "both live binaries are byte for byte as before"
        );
        assert_eq!(
            state::read(&dir).unwrap(),
            staged,
            "the record is untouched, the staging there for the next try"
        );
        assert_eq!(
            kept_names(&dir).len(),
            2,
            "only the staged files are left: {:?}",
            kept_names(&dir)
        );
        assert_eq!(
            swap(&dir, &how("2026.12.11", None), None).unwrap().version,
            "2026.12.12",
            "and the next try swaps"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r_aup_11_a_failed_rename_puts_back_live_binaries_that_were_not_kept_too() {
        let dir = scratch("undo-unkept");
        live(&dir, "2026.12.11");
        let before = read_live(&dir);
        stage(&dir, "2026.12.12", &release("2026.12.12"), None).unwrap();
        // The live version unknown (`None`), as an installer may find it.
        let unknown = Swap {
            live: None,
            ..how("2026.12.11", Some(Installer::Installer))
        };
        let mut calls = 0;
        let e = swap_with(&dir, &unknown, None, &mut |from, to| {
            calls += 1;
            if calls == 2 {
                Err(std::io::Error::other("disk on fire"))
            } else {
                std::fs::rename(from, to)
            }
        })
        .unwrap_err();
        assert!(e.contains("as they were"), "{e}");
        assert_eq!(
            read_live(&dir),
            before,
            "the first is put back, not removed"
        );
        assert_eq!(
            kept_names(&dir).len(),
            2,
            "only the staged files are left: {:?}",
            kept_names(&dir)
        );
        swap(&dir, &unknown, None).unwrap();
        let s = state::read(&dir).unwrap();
        assert!(
            s.confirmed.is_none(),
            "an unknown version is not kept as confirmed"
        );
        assert_eq!(
            kept_names(&dir),
            Vec::<String>::new(),
            "and what was set aside is let go"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plugin step that writes what it is told to a log.
    struct Logged(std::rc::Rc<std::cell::RefCell<Vec<String>>>);

    impl Placement for Logged {
        fn keep(self: Box<Self>) {
            self.0.borrow_mut().push("keep".into());
        }
        fn undo(self: Box<Self>) -> Result<(), String> {
            self.0.borrow_mut().push("undo".into());
            Ok(())
        }
    }

    /// A trial removes a plugin bundle the record lets go by its name in the
    /// record: only a staged bundle's name, never a binary, a kept copy of
    /// one, the record or its lock, whatever the record says.
    #[test]
    fn r_aup_16_only_a_bundles_name_is_a_bundle() {
        assert!(is_bundle(".gruntas-plugins.staged-x1y2"));
        for p in [
            ".gruntas.confirmed",
            ".gruntas-mcp.confirmed",
            "gruntas",
            state::FILE,
            state::LOCK,
            ".gruntas-plugins.staged-a/../b",
            "x.gruntas-plugins.staged-a",
        ] {
            assert!(!is_bundle(p), "{p}");
        }
    }

    #[test]
    fn r_aup_16_the_plugins_are_staged_and_swapped_with_the_binaries() {
        let dir = scratch("plugins");
        live(&dir, "2026.12.11");
        let log = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let step = |log: std::rc::Rc<std::cell::RefCell<Vec<String>>>, fail: bool| {
            move |d: &Path, k: &Kept, v: &str| -> Result<Box<dyn Placement>, String> {
                assert_eq!(
                    std::fs::read(d.join(&k.path)).unwrap(),
                    format!("bundles {v}").into_bytes()
                );
                log.borrow_mut().push(format!("place {v}"));
                if fail {
                    Err("the harness directory is gone".into())
                } else {
                    Ok(Box::new(Logged(log.clone())))
                }
            }
        };
        stage(
            &dir,
            "2026.12.12",
            &release("2026.12.12"),
            Some(b"bundles 2026.12.12"),
        )
        .unwrap();
        let staged = state::read(&dir).unwrap().staged.unwrap().plugins.unwrap();
        assert!(
            staged.path.starts_with(".gruntas-plugins.staged-")
                && staged.sha256 == sha256(b"bundles 2026.12.12")
        );

        // The plugins failing undoes the binaries.
        let before = read_live(&dir);
        let failing = step(log.clone(), true);
        assert!(
            swap(&dir, &how("2026.12.11", None), Some(&failing))
                .unwrap_err()
                .contains("the harness directory is gone")
        );
        assert_eq!(read_live(&dir), before);
        assert!(state::read(&dir).unwrap().staged.is_some());

        let placing = step(log.clone(), false);
        swap(&dir, &how("2026.12.11", None), Some(&placing)).unwrap();
        assert_eq!(
            *log.borrow(),
            ["place 2026.12.12", "place 2026.12.12", "keep"]
        );
        assert!(
            dir.join(&staged.path).exists(),
            "the swapped-in bundles stay, the live version's now"
        );

        // The next swap keeps them as the last confirmed, with their binaries.
        stage(
            &dir,
            "2026.12.13",
            &release("2026.12.13"),
            Some(b"bundles 2026.12.13"),
        )
        .unwrap();
        swap(&dir, &how("2026.12.12", None), Some(&placing)).unwrap();
        let s = state::read(&dir).unwrap();
        let confirmed = s.confirmed.unwrap();
        assert_eq!(
            (
                confirmed.version.as_str(),
                confirmed.plugins.map(|k| k.path)
            ),
            ("2026.12.12", Some(staged.path.clone()))
        );
        assert_eq!(
            live_plugins(&state::read(&dir).unwrap()).unwrap().0,
            "2026.12.13"
        );
        assert_eq!(
            kept_names(&dir).len(),
            4,
            "the confirmed binaries and bundles, and the live bundles: {:?}",
            kept_names(&dir)
        );

        // Bundles nothing places are not left behind.
        stage(
            &dir,
            "2026.12.14",
            &release("2026.12.14"),
            Some(b"bundles 2026.12.14"),
        )
        .unwrap();
        let unplaced = state::read(&dir).unwrap().staged.unwrap().plugins.unwrap();
        swap(&dir, &how("2026.12.13", None), None).unwrap();
        assert!(
            !dir.join(&unplaced.path).exists(),
            "the unplaced bundles are let go"
        );
        assert!(live_plugins(&state::read(&dir).unwrap()).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r_aup_11_a_swap_cut_short_or_another_swap_first_keeps_nothing_under_the_wrong_version() {
        let dir = scratch("cut-short");
        live(&dir, "2026.12.11");
        stage(&dir, "2026.12.12", &release("2026.12.12"), None).unwrap();
        // A crash after the first rename: the new gruntas beside the old
        // gruntas-mcp, the staging still recorded.
        let k = state::read(&dir).unwrap().staged.unwrap().files[0].clone();
        std::fs::hard_link(dir.join(&k.path), dir.join(".gruntas.swap-crashed")).unwrap();
        std::fs::rename(dir.join(".gruntas.swap-crashed"), dir.join("gruntas")).unwrap();
        let done = swap(&dir, &how("2026.12.11", None), None).unwrap();
        assert_eq!(
            done,
            Swapped {
                version: "2026.12.12".into(),
                kept: None
            },
            "the half-new pair is not kept as the old version"
        );
        assert_eq!(
            read_live(&dir),
            release("2026.12.12")
                .into_iter()
                .map(|(_, d)| d)
                .collect::<Vec<_>>(),
            "and the swap is finished"
        );
        assert!(state::read(&dir).unwrap().confirmed.is_none());

        // The running binary's file is not the live one any more.
        stage(&dir, "2026.12.13", &release("2026.12.13"), None).unwrap();
        let other = Swap {
            running: Some((0, 0)),
            ..how("2026.12.12", None)
        };
        assert_eq!(swap(&dir, &other, None).unwrap().kept, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r_aup_11_a_staged_binary_that_changed_is_not_swapped_in() {
        let dir = scratch("changed");
        live(&dir, "2026.12.11");
        stage(&dir, "2026.12.12", &release("2026.12.12"), None).unwrap();
        let k = state::read(&dir).unwrap().staged.unwrap().files[1].clone();
        std::fs::write(dir.join(&k.path), "#!/bin/sh\necho planted\n").unwrap();
        assert!(
            swap(&dir, &how("2026.12.11", None), None)
                .unwrap_err()
                .contains("does not match")
        );
        assert_eq!(
            read_live(&dir),
            release("2026.12.11")
                .into_iter()
                .map(|(_, d)| d)
                .collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r_aup_13_a_version_on_trial_is_not_kept_as_confirmed() {
        let dir = scratch("trial");
        live(&dir, "2026.12.12");
        let earlier = Binaries {
            version: "2026.12.11".into(),
            files: vec![Kept {
                name: "gruntas".into(),
                path: ".gruntas.confirmed-old".into(),
                sha256: sha256(b"old"),
                ..Kept::default()
            }],
            ..Binaries::default()
        };
        std::fs::write(dir.join(".gruntas.confirmed-old"), "old").unwrap();
        state::modify(&dir, |s| {
            s.confirmed = Some(earlier.clone());
            s.trial = Some(Trial {
                version: "2026.12.12".into(),
                deliberate_exit: Some("2026-12-12T03:10:00Z".into()),
                ..Trial::default()
            });
            ((), true)
        })
        .unwrap();
        stage(&dir, "2026.12.13", &release("2026.12.13"), None).unwrap();
        swap(&dir, &how("2026.12.12", None), None).unwrap();
        assert_eq!(
            state::read(&dir).unwrap().confirmed,
            Some(earlier),
            "the last confirmed stays the one that passed its trial"
        );
        assert!(dir.join(".gruntas.confirmed-old").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R-AUP-13, D16: the fresh restart's swap (`keep_on_trial`) keeps a
    /// machine's first version, on its first trial with nothing confirmed,
    /// as the last confirmed, each binary by its SHA-256: the version a
    /// rollback of the new one restores.
    #[test]
    fn r_aup_13_the_fresh_restart_keeps_the_first_version_on_trial_as_confirmed() {
        let dir = scratch("keep-on-trial");
        live(&dir, "2026.12.12");
        state::modify(&dir, |s| {
            s.trial = Some(Trial {
                version: "2026.12.12".into(),
                deliberate_exit: Some("2026-12-12T03:10:00Z".into()),
                ..Trial::default()
            });
            ((), true)
        })
        .unwrap();
        stage(&dir, "2026.12.13", &release("2026.12.13"), None).unwrap();
        let swapped = swap(
            &dir,
            &Swap {
                keep_on_trial: true,
                ..how("2026.12.12", None)
            },
            None,
        )
        .unwrap();
        assert_eq!(
            (swapped.version.as_str(), swapped.kept.as_deref()),
            ("2026.12.13", Some("2026.12.12"))
        );
        let confirmed = state::read(&dir)
            .unwrap()
            .confirmed
            .expect("the first version is kept");
        assert_eq!(confirmed.version, "2026.12.12");
        for (name, data) in release("2026.12.12") {
            let k = confirmed
                .files
                .iter()
                .find(|k| k.name == name)
                .unwrap_or_else(|| panic!("{name} is kept: {confirmed:?}"));
            assert_eq!(k.sha256, sha256(&data));
            assert_eq!(std::fs::read(dir.join(&k.path)).unwrap(), data);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r_aup_13_a_symlink_planted_at_the_kept_name_is_passed_over_not_written_through() {
        let dir = scratch("planted");
        std::fs::write(dir.join("gruntas"), "live").unwrap();
        std::fs::write(dir.join("victim"), "untouched").unwrap();
        let planted = dir.join(".gruntas.confirmed-planted");
        std::os::unix::fs::symlink(dir.join("victim"), &planted).unwrap();
        let mut names = [planted.clone(), dir.join(".gruntas.confirmed-free")].into_iter();
        let at = link_fresh(&dir.join("gruntas"), &mut names).unwrap();
        assert_eq!(at, dir.join(".gruntas.confirmed-free"));
        assert_eq!(
            std::fs::read_to_string(dir.join("victim")).unwrap(),
            "untouched"
        );
        assert!(
            std::fs::symlink_metadata(&planted)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the planted link is left alone"
        );
        let mut only_planted = [planted.clone()].into_iter();
        assert!(
            link_fresh(&dir.join("gruntas"), &mut only_planted).is_err(),
            "with no other name, it is refused"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("victim")).unwrap(),
            "untouched"
        );

        // A live binary that is itself a symlink is not kept, and nothing
        // set aside for it is left.
        std::fs::remove_file(dir.join("gruntas")).unwrap();
        std::os::unix::fs::symlink(dir.join("victim"), dir.join("gruntas")).unwrap();
        let aside = set_aside(&dir).unwrap();
        assert_eq!(keep(&dir, &aside, "2026.12.11"), Ok(None));
        remove_aside(&dir, &aside);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r_aup_2_adoption_takes_the_home_bins_and_refuses_the_rest_with_the_reason() {
        let home = Path::new("/home/me");
        let fine = Found {
            regular: true,
            owner: 1000,
            user: 1000,
            dir_writable: true,
        };
        assert_eq!(
            adoption(&home.join(".local/bin/gruntas"), home, fine),
            Ok(())
        );
        assert_eq!(adoption(&home.join("bin/gruntas"), home, fine), Ok(()));
        for elsewhere in [
            "/home/me/.cargo/bin/gruntas",
            "/nix/store/abc-gruntas/bin/gruntas",
            "/opt/homebrew/bin/gruntas",
            "/home/me/.local/bin/sub/gruntas",
        ] {
            assert!(
                adoption(Path::new(elsewhere), home, fine)
                    .unwrap_err()
                    .contains("not ~/.local/bin or ~/bin"),
                "{elsewhere}"
            );
        }
        let at = home.join(".local/bin/gruntas");
        assert!(
            adoption(&at, home, Found { owner: 0, ..fine })
                .unwrap_err()
                .contains("owned by someone else")
        );
        assert!(
            adoption(
                &at,
                home,
                Found {
                    regular: false,
                    ..fine
                }
            )
            .unwrap_err()
            .contains("not a regular file")
        );
        assert!(
            adoption(
                &at,
                home,
                Found {
                    dir_writable: false,
                    ..fine
                }
            )
            .unwrap_err()
            .contains("not writable")
        );
    }

    #[test]
    fn r_aup_2_a_binary_is_adopted_once_and_a_receipt_there_is_left() {
        let home = scratch("adopt");
        let bin = home.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        live(&bin, "2026.12.11");
        let now: jiff::Timestamp = "2026-12-12T03:10:00Z".parse().unwrap();
        assert_eq!(
            adopt(&bin.join("gruntas"), &home, "2026.12.11", now),
            Ok(Adopted::Now)
        );
        let r = state::read(&bin).unwrap().receipt.unwrap();
        assert_eq!(
            (r.by, r.version.as_str()),
            (Installer::Adopted, "2026.12.11")
        );
        assert_eq!(
            adopt(
                &bin.join("gruntas"),
                &home,
                "2026.12.11",
                "2027-01-01T00:00:00Z".parse().unwrap()
            ),
            Ok(Adopted::Already(Installer::Adopted))
        );
        assert_eq!(
            state::read(&bin).unwrap().receipt.unwrap().at,
            "2026-12-12T03:10:00Z",
            "once"
        );

        let cargo = home.join(".cargo/bin");
        std::fs::create_dir_all(&cargo).unwrap();
        live(&cargo, "2026.12.11");
        assert!(
            adopt(&cargo.join("gruntas"), &home, "2026.12.11", now)
                .unwrap_err()
                .contains("not ~/.local/bin or ~/bin")
        );
        assert_eq!(state::read(&cargo).unwrap().receipt, None);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn r_aup_14_resume_clears_a_pause_the_skipped_and_the_failures_but_not_a_block() {
        let dir = scratch("resume");
        let halt = |kind| {
            Some(Halt {
                kind,
                reason: "r".into(),
                at: "t".into(),
                ..Halt::default()
            })
        };
        state::modify(&dir, |s| {
            (s.halt, s.skipped, s.failures) =
                (halt(HaltKind::Paused), vec!["2026.12.10".into()], 2);
            ((), true)
        })
        .unwrap();
        assert_eq!(resume(&dir), Ok(true));
        let s = state::read(&dir).unwrap();
        assert!(s.halt.is_none() && s.skipped.is_empty() && s.failures == 0);
        assert_eq!(resume(&dir), Ok(false), "nothing left to clear");
        state::modify(&dir, |s| {
            s.halt = halt(HaltKind::Blocked);
            ((), true)
        })
        .unwrap();
        resume(&dir).unwrap();
        assert_eq!(
            state::read(&dir).unwrap().halt.unwrap().kind,
            HaltKind::Blocked,
            "a block is the newer gruntas's to lift"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
