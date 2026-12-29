//! What the daemon keeps past a reboot, and where. Its own directory
//! (`super::dir`) is the runtime directory's, which a reboot empties
//! (`$XDG_RUNTIME_DIR` is a `tmpfs`): right for its socket and its locks,
//! and for what is only about the processes running now (the registrations,
//! the status board). What a person was told, asked or is waiting for
//! ([`FILES`]) is kept in gruntas's home instead, in `daemon/`.
//!
//! **Everything still names the runtime directory.** Each module is handed
//! that one `dir`, as before, and asks [`at`] which directory a file of its
//! is in. `PLACE`, a file in the runtime directory naming the lasting one,
//! is how every process on the machine finds it; the first `gruntas` after
//! a reboot writes it again (`remember`, from `super::dir`). A directory
//! with none (a test's) keeps everything itself.
//!
//! **Moved once** (`keep_in`, as the daemon starts, before it serves). The
//! state of a gruntas from before this is moved file by file: copied,
//! synced, then removed from the runtime directory, and that removal is
//! what moves it. Until then the file is read and written where it was
//! (`at` looks there first), so at every moment, a power cut in the middle
//! included, one place holds the newest whole file; the next start moves
//! whatever is left. An older gruntas run again (an upgrade rolled back)
//! writes its own there, which is then the newest, and moved the same.

use super::registry::write_private_synced;
use std::path::{Path, PathBuf};

/// The lasting directory, in gruntas's home.
pub const DIR: &str = "daemon";
/// In the runtime directory: the lasting directory's path.
const PLACE: &str = "lasting-place";

/// The files kept past a reboot. One set aside beside its file
/// (`<file>.<why>`) is kept with it.
pub const FILES: [&str; 14] = [
    // The sessions started from a sentence, and the settings each is held to.
    crate::sync::held_store::FILE,
    crate::sync::start_engine::PINS,
    // Their questions.
    crate::sync::questions::FILE,
    // What waits for `gruntas status`.
    crate::sync::outcomes::FILE,
    // The chat: its lines, the pinned count, the texts said to wait for the
    // assistant, the updates taken, those not dealt with yet, its outbox
    // and follow-ups, what a follow-up question has as context, and the
    // day's requests.
    crate::sync::chat_route::LINES,
    crate::sync::chat_route::PIN,
    crate::sync::chat_route::WAITING,
    crate::sync::chat::TAKEN,
    crate::sync::chat_asks::FILE,
    crate::sync::follow::FILE,
    // The PRs to ship, and the ships under way.
    crate::sync::ship::FILE,
    crate::assistant::chat::HISTORY,
    crate::assistant::chat::COUNTER,
    // What the assistant did.
    crate::assistant::ledger::FILE,
];

/// The directory `file` is in, for the daemon in `dir`: `dir` while it
/// holds one (nothing has moved it yet), else the lasting one, else `dir`.
pub fn at(dir: &Path, file: &str) -> PathBuf {
    if dir.join(file).symlink_metadata().is_ok() {
        return dir.to_path_buf();
    }
    place(dir).unwrap_or_else(|| dir.to_path_buf())
}

/// The lasting directory the daemon in `dir` keeps its state in, once said.
fn place(dir: &Path) -> Option<PathBuf> {
    std::fs::read_to_string(dir.join(PLACE)).ok().map(|p| PathBuf::from(p.trim())).filter(|p| p.is_dir())
}

/// `file`'s path, for the daemon in `dir` (`at`).
pub fn path(dir: &Path, file: &str) -> PathBuf {
    at(dir, file).join(file)
}

/// Every directory `file`, or one set aside beside it, may be in.
pub fn all(dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![dir.to_path_buf()];
    dirs.extend(place(dir).filter(|p| p != dir));
    dirs
}

/// Says in `dir` where `home` keeps the daemon's lasting state, when it
/// does and a reboot emptied `dir`. Nothing before the first move.
pub(super) fn remember(dir: &Path, home: &Path) {
    let lasting = home.join(DIR);
    if place(dir).is_none() && lasting.is_dir() {
        let _ = write_private_synced(dir, PLACE, lasting.to_string_lossy().as_bytes());
    }
}

/// Where a process that makes no directory (a host outside the daemon)
/// finds the state of the daemon in `dir`, whose gruntas home is `home`:
/// `dir`, which says where the rest is; or, emptied by a reboot and not
/// written since, the lasting directory itself.
pub fn find(dir: PathBuf, home: &Path) -> PathBuf {
    let lasting = home.join(DIR);
    let used = place(&dir).is_some() || FILES.iter().any(|f| dir.join(f).symlink_metadata().is_ok());
    if used || !lasting.is_dir() { dir } else { lasting }
}

/// The daemon in `dir` keeps its lasting state in `home`'s `DIR` from now
/// on, what `dir` still holds of it moved there (the module docs). Called
/// only while no daemon serves in `dir`. One file that will not move stays
/// where it is, and is used there; the first such is the error.
pub fn keep_in(dir: &Path, home: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let lasting = home.join(DIR);
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&lasting)?;
    if lasting.canonicalize()? == dir.canonicalize()? {
        return Ok(());
    }
    // Said first: a file not moved yet is still found where it is.
    if place(dir).as_deref() != Some(&lasting) {
        write_private_synced(dir, PLACE, lasting.to_string_lossy().as_bytes())?;
    }
    // What another process may be writing now: `gruntas status` marks
    // outcomes and the phone offer seen.
    let _held = [crate::sync::questions::LOCK, crate::sync::outcomes::LOCK, crate::sync::start_engine::PINS_LOCK].map(|l| crate::sync::questions::locked(dir, l));
    let mut failed = None;
    for name in std::fs::read_dir(dir)?.flatten().filter_map(|e| e.file_name().into_string().ok()) {
        if ours(&name)
            && let Err(e) = moved(dir, &lasting, &name)
        {
            failed.get_or_insert(std::io::Error::new(e.kind(), format!("{name}: {e}")));
        }
    }
    failed.map_or(Ok(()), Err)
}

/// Whether `name` is one of `FILES`, or one set aside beside it.
fn ours(name: &str) -> bool {
    !name.ends_with(".tmp") && FILES.iter().any(|f| name.strip_prefix(f).is_some_and(|rest| rest.is_empty() || rest.starts_with('.')))
}

/// `name` moved from `dir` to `lasting`: whole and on the disk there before
/// it is gone here.
fn moved(dir: &Path, lasting: &Path, name: &str) -> std::io::Result<()> {
    let from = dir.join(name);
    write_private_synced(lasting, name, &std::fs::read(&from)?)?;
    std::fs::remove_file(&from)?;
    std::fs::File::open(dir)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A runtime directory and a home, for one test.
    fn dirs(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("gruntas-lasting-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (dir, home) = (root.join("run"), root.join("home"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        (root, dir, home)
    }

    fn read(dir: &Path, file: &str) -> String {
        std::fs::read_to_string(path(dir, file)).unwrap_or_default()
    }

    /// OC04: every file of the state is moved to the home and found there
    /// by its runtime directory, one set aside with it; the socket, the
    /// locks and what is about running processes stay. A reboot, which
    /// empties the runtime directory, loses none of it: the first `gruntas`
    /// after it finds it again, one that makes no directory too.
    #[test]
    fn oc04_the_state_survives_a_reboot_and_the_locks_stay() {
        let (root, dir, home) = dirs("reboot");
        let stay = ["host.sock", "host.lock", "held-questions.lock", "registrations.json", "status.json", "held.json.12.tmp"];
        for f in FILES.iter().chain(&stay) {
            std::fs::write(dir.join(f), f).unwrap();
        }
        std::fs::write(dir.join("held.json.unread.7"), "aside").unwrap();
        for f in FILES {
            assert_eq!(at(&dir, f), dir, "{f}: before the move, where it was");
        }
        keep_in(&dir, &home).unwrap();
        let lasting = home.join(DIR);
        for f in FILES {
            assert_eq!((at(&dir, f), read(&dir, f)), (lasting.clone(), f.to_string()));
            assert!(!dir.join(f).exists(), "{f} is in one place");
        }
        assert!(stay.iter().all(|f| dir.join(f).exists() && !lasting.join(f).exists()));
        assert_eq!(all(&dir), [dir.clone(), lasting.clone()]);
        assert_eq!(std::fs::read_to_string(lasting.join("held.json.unread.7")).unwrap(), "aside");

        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(find(dir.clone(), &home), lasting, "a process that writes nothing finds it too");
        remember(&dir, &home);
        assert_eq!(find(dir.clone(), &home), dir);
        for f in FILES {
            assert_eq!(read(&dir, f), f, "past the reboot");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// OC04: a move cut off anywhere (before a file, between its copy and
    /// its removal, after it) leaves each file's newest whole copy the one
    /// that is read, and the next start finishes it: nothing is lost, and
    /// nothing old comes back over something newer.
    #[test]
    fn oc04_a_half_done_move_is_finished_on_the_next_start() {
        let (root, dir, home) = dirs("half");
        let lasting = home.join(DIR);
        std::fs::create_dir_all(&lasting).unwrap();
        write_private_synced(&dir, PLACE, lasting.to_string_lossy().as_bytes()).unwrap();
        let [done, copied, waiting] = [FILES[0], FILES[2], FILES[7]];
        // One moved, and written since; one copied and not removed, then
        // written where it was; one not reached.
        std::fs::write(lasting.join(done), "newer").unwrap();
        std::fs::write(lasting.join(copied), "copied").unwrap();
        std::fs::write(dir.join(copied), "written since").unwrap();
        std::fs::write(dir.join(waiting), "waiting").unwrap();
        let all = |dir: &Path| [done, copied, waiting].map(|f| read(dir, f));
        assert_eq!(all(&dir), ["newer", "written since", "waiting"], "before it is finished");
        for _ in 0..2 {
            keep_in(&dir, &home).unwrap();
            assert_eq!(all(&dir), ["newer", "written since", "waiting"]);
            assert!([done, copied, waiting].iter().all(|f| !dir.join(f).exists()));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// OC04: a file that will not move is said and used where it is, and
    /// holds up none of the others.
    #[test]
    fn oc04_a_file_that_will_not_move_is_used_where_it_is() {
        let (root, dir, home) = dirs("stuck");
        std::fs::create_dir(dir.join(FILES[0])).unwrap();
        std::fs::write(dir.join(FILES[2]), "moves").unwrap();
        assert!(keep_in(&dir, &home).unwrap_err().to_string().starts_with(FILES[0]));
        assert_eq!((at(&dir, FILES[0]), at(&dir, FILES[2])), (dir.clone(), home.join(DIR)));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// OC04: every file the chat keeps beside the daemon is either kept past
    /// a reboot or said here to be about now: one a later change adds is
    /// decided, not forgotten.
    #[test]
    fn oc04_every_chat_file_is_kept_or_said_to_be_about_now() {
        // What the registry was last told: told again after a reboot.
        const NOW: [&str; 2] = ["chat-flag.json", "chat-routes-flag.json"];
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let files = ["sync", "assistant"].iter().flat_map(|d| std::fs::read_dir(src.join(d)).unwrap().flatten()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "rs"));
        let mut seen = 0;
        for text in files.map(|p| std::fs::read_to_string(p).unwrap()) {
            for name in text.lines().filter_map(|l| l.split_once(": &str = \"chat-")?.1.split('"').next()).filter(|n| n.ends_with(".json")).map(|n| format!("chat-{n}")) {
                seen += 1;
                assert!(FILES.contains(&name.as_str()) || NOW.contains(&name.as_str()), "{name} is lost at a reboot: add it to FILES, and read and write it through `lasting::at`");
            }
        }
        assert!(seen >= 9, "the chat's files were not found: {seen}");
    }
}
