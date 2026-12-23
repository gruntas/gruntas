//! `gruntas sessions --project` (projects PJ06, R-PRJ-6): a project's
//! sessions from every worktree of its repository, past ones included —
//! moved here from `gruntas-harness/tests/projects.rs` (module `pj06`),
//! because its seam is the CLI over a session store on disk.
//!
//! The store is written as an import writes it, then turned into a file
//! from before this build (its worktrees' common git directories dropped),
//! and the binary opens it, as an upgraded machine's first `gruntas
//! sessions` does.

#![cfg(feature = "harness")]

use gruntas_store::{Binding, Session, Thread, Turn, Worktree};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gruntas-sessions-project-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    home.canonicalize().unwrap()
}

fn run(home: &Path, cwd: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_gruntas"))
        .args(args)
        .arg("--json")
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("GRUNTAS_NO_UPDATE_CHECK", "1")
        .current_dir(cwd)
        .output()
        .unwrap();
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

fn titles(home: &Path, cwd: &Path, project: &str) -> Vec<String> {
    let (ok, out) = run(home, cwd, &["sessions", "--project", project]);
    assert!(ok, "sessions --project {project}: {out}");
    let v: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    let mut t: Vec<String> = v["data"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["title"].as_str().unwrap().to_string())
        .collect();
    t.sort();
    t
}

fn thread(path: &Path, title: &str) -> Thread {
    Thread {
        worktree: Worktree {
            path: path.display().to_string(),
            vcs: "git".into(),
            name: title.into(),
        },
        session: Session {
            title: title.into(),
            provider: "anthropic".into(),
            harness: "claude".into(),
            ..Session::default()
        },
        binding: Binding {
            provider: "claude".into(),
            harness: "claude".into(),
            foreign_session_id: format!("f-{title}"),
            ..Binding::default()
        },
        turns: vec![Turn {
            status: "done".into(),
            ..Turn::default()
        }],
        ..Thread::default()
    }
}

/// A repository at `dir` whose origin is `url` (none: a local project), and a linked worktree of
/// it at `wt`, as `git worktree add` leaves them.
fn repo(dir: &Path, url: &str, wt: Option<&Path>) {
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    let remote = if url.is_empty() {
        String::new()
    } else {
        format!("[remote \"origin\"]\n\turl = {url}\n")
    };
    std::fs::write(
        dir.join(".git/config"),
        format!("[core]\n\tbare = false\n{remote}"),
    )
    .unwrap();
    if let Some(wt) = wt {
        let admin = dir.join(".git/worktrees").join(wt.file_name().unwrap());
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::write(admin.join("commondir"), "../..\n").unwrap();
        std::fs::create_dir_all(wt).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
    }
}

#[test]
fn pj06_sessions_project_gruntas_lists_sessions_from_every_worktree_including_ones_from_before_this_build()
 {
    let home = scratch();
    let code = home.join("code");
    let (main, wt, gone) = (
        code.join("gruntas"),
        code.join("gruntas-fix"),
        code.join("gruntas-old"),
    );
    repo(&main, "git@github.com:Trip1/Gruntas.git", Some(&wt));
    repo(&main, "git@github.com:Trip1/Gruntas.git", Some(&gone));
    repo(&code.join("other"), "https://github.com/trip1/other", None);
    repo(&code.join("notes"), "", None);

    let env = |k: &str| {
        if k == "HOME" {
            home.display().to_string()
        } else {
            String::new()
        }
    };
    // Sessions a build before this one stored: the file then had no common
    // directory for any worktree.
    let conn = gruntas_store::open(&env).unwrap();
    for (dir, title) in [
        (&main, "on main"),
        (&wt, "in a worktree"),
        (&code.join("other"), "elsewhere"),
        (&code.join("notes"), "in a local project"),
        (&home, "no repo"),
    ] {
        gruntas_store::Writer::new(&conn)
            .ingest(&thread(dir, title))
            .unwrap();
    }
    conn.execute_batch("ALTER TABLE worktree DROP COLUMN common_dir")
        .unwrap();
    drop(conn);
    // This build opens it, filling them in from the paths, and stores a
    // session in another worktree, which is then removed as `git worktree
    // remove` removes one: its directory and its entry in the repository.
    let conn = gruntas_store::open(&env).unwrap();
    gruntas_store::Writer::new(&conn)
        .ingest(&thread(&gone, "in a removed worktree"))
        .unwrap();
    let rows = gruntas_store::worktrees(&conn).unwrap();
    let common = |p: &Path| {
        rows.iter()
            .find(|r| r.path == p.display().to_string())
            .unwrap()
            .common_dir
            .clone()
    };
    let want = main.join(".git").display().to_string();
    assert_eq!(
        [common(&main), common(&wt), common(&gone)],
        [want.clone(), want.clone(), want],
        "{rows:?}"
    );
    drop(conn);
    std::fs::remove_dir_all(&gone).unwrap();
    std::fs::remove_dir_all(main.join(".git/worktrees/gruntas-old")).unwrap();

    let all = ["in a removed worktree", "in a worktree", "on main"];
    assert_eq!(titles(&home, &home, "gruntas"), all, "by its alias");
    assert_eq!(
        titles(&home, &home, "trip1/gruntas"),
        all,
        "by its trailing path"
    );
    assert_eq!(
        titles(&home, &home, "https://github.com/trip1/gruntas.git"),
        all,
        "by an origin, normalised"
    );
    assert_eq!(
        titles(&home, &home, "git@github.com:TRIP1/gruntas"),
        all,
        "by an origin, in GitHub's case-blind form"
    );
    assert_eq!(
        titles(&home, &home, "github.com/Trip1/Gruntas"),
        all,
        "by an origin as typed"
    );
    assert_eq!(titles(&home, &wt, "."), all, "by the directory it is in");
    std::fs::create_dir_all(wt.join("src")).unwrap();
    assert_eq!(
        titles(&home, &wt.join("src"), ".."),
        all,
        "by a directory above"
    );
    assert_eq!(titles(&home, &home, "other"), ["elsewhere"]);
    assert_eq!(
        titles(&home, &home, "local:notes"),
        ["in a local project"],
        "a local project by its name"
    );
    assert_eq!(
        titles(&home, &home, "notes"),
        ["in a local project"],
        "and by its alias"
    );
    assert_eq!(
        titles(&home, &code.join("notes"), "."),
        ["in a local project"],
        "and by the directory it is in"
    );

    let (ok, out) = run(&home, &home, &["sessions", "--project", "grunt"]);
    assert!(
        !ok && out.contains("No project called grunt")
            && out.contains("Did you mean gruntas (github.com/trip1/gruntas)?")
            && out.contains("gruntas projects"),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}
