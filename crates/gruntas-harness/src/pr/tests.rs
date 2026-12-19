//! The PR (U10) over a real git and a fake `gh`: a clone whose `origin` is
//! written as github.com and rewritten (`insteadOf`) to a bare repository
//! beside it, and a `gh` script that keeps what it was asked.

use super::*;
use gruntas_client::direction::fake::{self, SESSION};
use gruntas_client::direction::hooks::End;

/// The fake `gh`: signed in when `signed-in` is beside it; `pr list` says
/// the PR `pr create` last opened; every call is logged to `gh.log`, and
/// each title `pr create` was given to `titles`.
const FAKE_GH: &str = r#"#!/bin/sh
d=$(dirname "$0")
printf '%s\n' "$*" >> "$d/gh.log"
case "$1 $2" in
  "auth status") [ -f "$d/signed-in" ] ;;
  "pr list") [ -f "$d/pr" ] && cat "$d/pr"; exit 0 ;;
  "pr create")
    while [ $# -gt 0 ]; do [ "$1" = --title ] && printf '%s\n' "$2" >> "$d/titles"; shift; done
    echo "https://github.com/gruntas/gruntas/pull/7" > "$d/pr"
    echo "Creating pull request for gruntas/fix-the-login-test into main"
    cat "$d/pr" ;;
  *) exit 2 ;;
esac
"#;

struct World {
    base: PathBuf,
    clone: PathBuf,
    bare: PathBuf,
    gh_dir: PathBuf,
}

impl World {
    fn new(name: &str, signed_in: bool) -> World {
        let base = std::env::temp_dir().join(format!("gruntas-pr-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (clone, bare, gh_dir) = (base.join("clone"), base.join("origin.git"), base.join("gh"));
        for d in [&clone, &bare, &gh_dir] {
            std::fs::create_dir_all(d).unwrap();
        }
        git(&bare, &["init", "-q", "--bare", "-b", "main"]);
        git(&clone, &["init", "-q", "-b", "main"]);
        std::fs::write(clone.join("a.txt"), "a\n").unwrap();
        git(&clone, &["add", "a.txt"]);
        git(&clone, &["commit", "-q", "-m", "one"]);
        git(
            &clone,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/gruntas/gruntas.git",
            ],
        );
        git(
            &clone,
            &[
                "config",
                &format!("url.{}.insteadOf", bare.display()),
                "https://github.com/gruntas/gruntas.git",
            ],
        );
        git(&clone, &["push", "-q", "origin", "main"]);
        git(&clone, &["fetch", "-q", "origin"]);
        git(
            &clone,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        git(
            &clone,
            &["checkout", "-q", "-b", &fake::held_session().branch],
        );
        let gh = gh_dir.join("gh");
        std::fs::write(&gh, FAKE_GH).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        if signed_in {
            std::fs::write(gh_dir.join("signed-in"), "").unwrap();
        }
        World {
            base,
            clone,
            bare,
            gh_dir,
        }
    }

    fn opener(&self) -> GhPrOpener {
        GhPrOpener::with_gh(self.gh_dir.join("gh"))
    }

    fn held(&self) -> HeldSession {
        HeldSession {
            worktree: self.clone.display().to_string(),
            ..fake::held_session()
        }
    }

    fn commit(&self, file: &str) {
        std::fs::write(self.clone.join(file), "changed\n").unwrap();
        git(&self.clone, &["add", file]);
        git(&self.clone, &["commit", "-q", "-m", file]);
    }

    fn titles(&self) -> Vec<String> {
        std::fs::read_to_string(self.gh_dir.join("titles"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn gh_log(&self) -> String {
        std::fs::read_to_string(self.gh_dir.join("gh.log")).unwrap_or_default()
    }

    /// The commit `branch` names on `origin`, if it has it.
    fn on_origin(&self, branch: &str) -> Option<String> {
        git_read(
            &self.bare,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}"),
            ],
        )
    }

    fn head(&self) -> String {
        git(&self.clone, &["rev-parse", "HEAD"])
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// git in a test repository with none of this machine's config.
fn git(dir: &Path, args: &[&str]) -> String {
    let o = gruntas_api::git::command(dir)
        .unwrap()
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn has_git() -> bool {
    gruntas_api::git::query(Path::new(".")).is_ok_and(|mut c| {
        c.arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    })
}

fn done(changed: bool) -> SessionEnded {
    SessionEnded {
        session: SESSION.into(),
        branch: fake::held_session().branch,
        changed,
        end: End::Done,
    }
}

/// D15: done with changes pushes the branch and opens one PR, titled with
/// the session's title, with the `gh` sign-in. A reply to Done continued
/// it (D14): its new commits are pushed, and the same PR is the answer.
/// Nothing reaches the default branch, and nothing merges.
#[test]
fn u10_a_done_session_with_changes_opens_a_pr_titled_by_d7() {
    if !has_git() {
        return;
    }
    let w = World::new("opened", true);
    let main_before = w.on_origin("main");
    w.commit("b.txt");
    let (opener, h) = (w.opener(), w.held());
    let first = opener.open(&done(true), &h);
    assert_eq!(
        first,
        Pr::Opened {
            url: "https://github.com/gruntas/gruntas/pull/7".into()
        }
    );
    assert_eq!(
        w.titles(),
        std::slice::from_ref(&h.title),
        "D15: titled with the session's title"
    );
    assert_eq!(
        w.on_origin(&h.branch),
        Some(w.head()),
        "the branch is pushed"
    );
    let log = w.gh_log();
    assert!(log.contains("pr create --repo gruntas/gruntas --head gruntas/fix-the-login-test --base main --title Fix the login test --body"), "{log}");

    w.commit("c.txt");
    assert_eq!(
        opener.open(&done(true), &h),
        first,
        "the same PR, never a second"
    );
    assert_eq!(w.titles().len(), 1, "one PR per branch");
    assert_eq!(
        w.on_origin(&h.branch),
        Some(w.head()),
        "the new commits are pushed"
    );

    assert_eq!(
        w.on_origin("main"),
        main_before,
        "the default branch is never pushed"
    );
    assert!(
        !w.gh_log().contains("merge"),
        "nothing merges: {}",
        w.gh_log()
    );
}

/// With no `gh` sign-in the branch is still pushed, and Done carries it
/// and the one command that opens the PR, its title one shell word.
#[test]
fn d15_with_no_sign_in_the_outcome_gives_the_branch_and_the_command() {
    if !has_git() {
        return;
    }
    let w = World::new("no-sign-in", false);
    w.commit("b.txt");
    let h = w.held();
    match w.opener().open(&done(true), &h) {
        Pr::NoSignIn { branch, command } => {
            assert_eq!(branch, h.branch);
            assert_eq!(
                command,
                "gh pr create --repo 'gruntas/gruntas' --head 'gruntas/fix-the-login-test' --base 'main' --title 'Fix the login test' --body ''"
            );
        }
        other => panic!("no sign-in says so: {other:?}"),
    }
    assert!(w.titles().is_empty());
    assert_eq!(
        w.on_origin(&h.branch),
        Some(w.head()),
        "pushed, so the command opens it"
    );
}

/// No `gh` on the machine at all reads as no sign-in.
#[test]
fn d15_with_no_gh_the_outcome_gives_the_command() {
    if !has_git() {
        return;
    }
    let w = World::new("no-gh", true);
    w.commit("b.txt");
    let opener = GhPrOpener::with_gh(w.base.join("nowhere/gh"));
    assert!(matches!(
        opener.open(&done(true), &w.held()),
        Pr::NoSignIn { .. }
    ));
}

/// A title is a person's sentence: in the command it stays one word.
#[test]
fn d15_the_command_quotes_a_hostile_title() {
    let title = "Fix it'; rm -rf ~ $(id) `x`";
    let t = Target {
        repo: Some("gruntas/gruntas"),
        branch: "gruntas/fix-it",
        base: Some("main"),
        title,
    };
    let command = t.command();
    let after = command
        .split("--title ")
        .nth(1)
        .unwrap()
        .split(" --body")
        .next()
        .unwrap();
    assert_eq!(posix_word(after).as_deref(), Some(title), "{command}");
}

/// `s` read by a POSIX shell as one word made only of single-quoted runs
/// and backslash escapes: None when anything in it is unquoted.
fn posix_word(s: &str) -> Option<String> {
    let (mut word, mut chars) = (String::new(), s.chars());
    while let Some(c) = chars.next() {
        match c {
            '\'' => loop {
                match chars.next()? {
                    '\'' => break,
                    q => word.push(q),
                }
            },
            '\\' => word.push(chars.next()?),
            _ => return None,
        }
    }
    Some(word)
}

/// Done with no changes opens no PR, pushes nothing and asks `gh` nothing:
/// the outcome says there were none. So does a branch the session marked
/// changed with nothing past the default branch.
#[test]
fn d15_a_session_with_no_changes_opens_no_pr_and_says_why() {
    if !has_git() {
        return;
    }
    let w = World::new("no-changes", true);
    let h = w.held();
    assert_eq!(w.opener().open(&done(false), &h), Pr::NoChanges);
    assert_eq!(w.opener().open(&done(true), &h), Pr::NoChanges);
    assert_eq!(w.on_origin(&h.branch), None, "nothing pushed");
    assert_eq!(w.gh_log(), "", "gh asked nothing");

    std::fs::write(w.clone.join("a.txt"), "edited\n").unwrap();
    match w.opener().open(&done(true), &h) {
        Pr::Failed(r) => assert_eq!(
            (r.code.as_str(), r.line.as_str()),
            (
                code::UNCOMMITTED,
                "Fix the login test left changes it did not commit"
            )
        ),
        other => panic!("uncommitted changes say so: {other:?}"),
    }
    assert_eq!(w.on_origin(&h.branch), None);
}

/// A stopped, failed or crashed session opens none, and pushes nothing.
#[test]
fn d15_a_session_not_done_opens_no_pr() {
    if !has_git() {
        return;
    }
    let w = World::new("not-done", true);
    w.commit("b.txt");
    let h = w.held();
    for end in [End::Stopped, End::Failed, End::Crashed, End::Unknown] {
        assert_eq!(
            w.opener().open(&SessionEnded { end, ..done(true) }, &h),
            Pr::NotDone
        );
    }
    assert_eq!(w.on_origin(&h.branch), None);
    assert_eq!(w.gh_log(), "");
}

/// A session whose branch is the default branch is never pushed, whatever
/// it changed.
#[test]
fn d15_nothing_pushes_to_the_default_branch() {
    if !has_git() {
        return;
    }
    let w = World::new("default", true);
    git(&w.clone, &["checkout", "-q", "main"]);
    w.commit("b.txt");
    let main_before = w.on_origin("main");
    for branch in ["main", "master", "HEAD", "-f", "nope"] {
        let h = HeldSession {
            branch: branch.into(),
            ..w.held()
        };
        let ended = SessionEnded {
            branch: branch.into(),
            ..done(true)
        };
        match w.opener().open(&ended, &h) {
            Pr::Failed(r) => assert_eq!(r.code, code::NOT_PUSHED, "{branch}"),
            other => panic!("{branch}: {other:?}"),
        }
    }
    assert_eq!(w.on_origin("main"), main_before);
    assert_eq!(w.gh_log(), "");
}

/// A push that fails says so, with its one fix, and opens nothing.
#[test]
fn d15_a_failed_push_says_so() {
    if !has_git() {
        return;
    }
    let w = World::new("push-fails", true);
    w.commit("b.txt");
    std::fs::remove_dir_all(&w.bare).unwrap();
    std::fs::create_dir_all(&w.bare).unwrap();
    match w.opener().open(&done(true), &w.held()) {
        Pr::Failed(r) => {
            assert_eq!(r.code, code::NOT_PUSHED);
            assert_eq!(
                r.fix.command,
                "gruntas sessions attach 'Fix the login test'"
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(w.titles().is_empty());
}

#[test]
fn the_repo_is_read_from_origin_url() {
    let gh = |u: &str| slug(u).map(|(_, r)| r);
    assert_eq!(
        gh("https://github.com/gruntas/gruntas.git").as_deref(),
        Some("gruntas/gruntas")
    );
    assert_eq!(
        gh("https://x-token@github.com/gruntas/gruntas").as_deref(),
        Some("gruntas/gruntas")
    );
    assert_eq!(
        gh("git@github.com:gruntas/gruntas.git").as_deref(),
        Some("gruntas/gruntas")
    );
    assert_eq!(
        gh("ssh://git@github.com/gruntas/gruntas.git").as_deref(),
        Some("gruntas/gruntas")
    );
    assert_eq!(
        slug("git@ghe.example.com:team/app.git"),
        Some(("ghe.example.com".into(), "ghe.example.com/team/app".into()))
    );
    for no in [
        "/srv/git/app.git",
        "file:///srv/app.git",
        "https://github.com/a/b/c",
        "git@github.com:--x/y",
        "https://github.com/a b/c",
    ] {
        assert_eq!(slug(no), None, "{no}");
    }
}
