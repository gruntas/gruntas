//! Units of `confine`; the sandboxes themselves are run in
//! `tests/chat_sandbox.rs` and `tests/pi_engine.rs`.

use super::*;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gruntas-confine-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

/// The line a confined Claude Code command is: it runs the command where
/// gruntas's home is hidden, with only the environment it is given, and
/// nothing where the home can be seen or the session's own is not there.
#[test]
fn oc01_a_command_runs_only_where_the_sandbox_is_proven_in_force() {
    let d = dir("shell");
    let sh = Shell { canary: d.join("it's hidden"), unseen: vec![d.join(".ssh")], scratch: d.clone(), env: vec![("PATH".into(), "/usr/bin:/bin".into()), ("GIT_AUTHOR_NAME".into(), "O'Neil $(id)".into())], tmp: PathBuf::new(), git: None };
    let run = |command: &str| std::process::Command::new("bash").arg("-c").arg(sh.line(command)).current_dir(&d).env("LEAK", "LEAKED").env("HTTPS_PROXY", "http://127.0.0.1:1").output().unwrap();
    let out = run("echo \"ran '$GIT_AUTHOR_NAME' [$LEAK] $HTTPS_PROXY\"; tr '\\0' '\\n' </proc/$$/environ | grep -c LEAKED; exit 3");
    assert_eq!((String::from_utf8_lossy(&out.stdout).as_ref(), out.status.code()), ("ran 'O'Neil $(id)' [] http://127.0.0.1:1\n0\n", Some(3)), "{}", String::from_utf8_lossy(&out.stderr));
    std::fs::write(&sh.canary, "x").unwrap();
    let out = run("touch ran");
    assert_eq!(out.status.code(), Some(126));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not in force") && !d.join("ran").exists());
    std::fs::remove_file(&sh.canary).unwrap();
    // Nor where only a login of the person's can be seen.
    std::fs::create_dir(d.join(".ssh")).unwrap();
    assert_eq!(run("touch ran").status.code(), Some(126));
    std::fs::remove_dir(d.join(".ssh")).unwrap();
    let gone = Shell { scratch: d.join("gone"), ..sh.clone() };
    assert_eq!(std::process::Command::new("bash").arg("-c").arg(gone.line("touch ran")).current_dir(&d).status().unwrap().code(), Some(126));
    assert!(!d.join("ran").exists());
    // Read back exactly, and only what this shell wrote.
    for command in ["npm ci", "echo 'a' \"b\" $c\n#x", "'", "''\\''", ""] {
        assert_eq!(sh.original(&sh.line(command)).as_deref(), Some(command), "{command:?}");
    }
    for forged in [format!("{}; id", sh.line("ls")), sh.line("ls").replacen("ls'", "ls' 'x'", 1), "ls".into(), gone.line("ls")] {
        assert_eq!(sh.original(&forged), None, "{forged}");
    }
    let _ = std::fs::remove_dir_all(d);
}

/// A clone whose git config holds a login is one its sessions could read
/// it from: refused. An ordinary one is not.
#[test]
fn oc01_a_login_in_the_clones_git_config_is_found() {
    for held in [
        "[remote \"origin\"]\n\turl = https://ghp_abc@github.com/a/b.git",
        "[remote \"origin\"]\n\tpushurl = HTTPS://me:pw@example.com/b",
        "[url \"https://x-access-token:t@github.com/\"]\n\tinsteadOf = gh:",
        "[http \"https://github.com/\"]\n\textraheader = AUTHORIZATION: basic x",
        "[github]\n\ttoken = x",
        "[sendemail]\n\tsmtpPass = x",
        "[credential]\n\thelper = \"!f() { echo password=x; }; f\"",
        "[include]\n\tpath = secrets",
        "[http \"https://github.com/\"] extraheader = AUTHORIZATION: basic x",
        "[credential]\n\thelper = store --file=.git/logins",
        "[url \"https://x-access-token:t@github.com/\"] insteadOf = gh:",
        "[remote \"origin\"]\n\turl = https://x-access-\\\ntoken:t@github.com/a/b.git",
        "[remote \"origin\"]\n\turl = \"https://\"me:pw@example.com/b",
        "[http]\n\tproxy = socks5h://me:pw@proxy:1080",
        "[http]\n\tproxy = me:pw@proxy:1080",
        "[include]\n\tpath = ~/code/shop/.git/logins",
    ] {
        assert!(carries_login(held), "{held}");
    }
    let plain = "[core]\n\tbare = false\n[remote \"origin\"]\n\turl = git@github.com:a/b.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n[remote \"two\"]\n\turl = https://github.com/a/b@c.git\n[remote \"three\"]\n\turl = ssh://git@host/a\n[branch \"fix-token\"]\n\tremote = origin\n[credential]\n\thelper = store\n[include]\n\tpath = ../.gitconfig\n[include]\n\tpath = ~/.gitconfig-work";
    assert!(!carries_login(plain));
}

/// A login in a submodule's git config, nested or not, or in another
/// worktree's is one a session could read as well.
#[test]
fn oc01_every_git_config_the_session_can_read_is_looked_in() {
    let git = dir("configs");
    for d in ["", "worktrees/89abcdef", "modules/lib", "modules/vendor/ui", "modules/vendor/ui/modules/deep"] {
        std::fs::create_dir_all(git.join(d)).unwrap();
        std::fs::write(git.join(d).join("HEAD"), "ref: refs/heads/main\n").unwrap();
    }
    let found = git_dirs(&git);
    for want in ["worktrees/89abcdef", "modules/lib", "modules/vendor/ui", "modules/vendor/ui/modules/deep"] {
        assert!(found.contains(&git) && found.contains(&git.join(want)), "{want}: {found:?}");
    }
    // And its reflogs, where git keeps the line a pull was given.
    let log = git.join("logs/refs/heads/fix/main");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    let line = |did: &str| format!("0ec0b58 ee9639b Ada <ada@example.com> 1798365545 +0200\t{did}\n");
    std::fs::write(&log, format!("{}{}", line("clone: from https://github.com/a/b.git"), line("commit: mail me@example.com, see https://example.com/@me"))).unwrap();
    assert!(!logs_login(&git.join("logs")));
    std::fs::write(&log, format!("{}{}", line("clone: from https://github.com/a/b.git"), line("pull -q https://me:tok@github.com/a/b.git main: Fast-forward"))).unwrap();
    assert!(logs_login(&git.join("logs")));
    let _ = std::fs::remove_dir_all(git);
}

/// A git config that cannot be looked in, the clone's or a worktree's, is
/// refused as that, by its name: nobody is told to take out a login that is
/// not there. One with a login still is.
#[test]
fn oc01_a_git_config_that_is_no_regular_file_is_not_called_a_login() {
    let git = dir("irregular");
    let worktree = git.join("worktrees/89abcdef");
    std::fs::create_dir_all(&worktree).unwrap();
    let plain = "[core]\n\tbare = false\n";
    for d in [&git, &worktree] {
        std::fs::write(d.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    }
    std::fs::write(git.join("plain"), plain).unwrap();
    for (at, name) in [(&git, "config"), (&worktree, "config.worktree")] {
        let config = at.join(name);
        let refused = |what: &str| {
            let why = no_login(&git).unwrap_err();
            assert!(why.contains(&format!("({name}) is not a regular file")) && !why.contains("carries a login"), "{name}, {what}: {why}");
            std::fs::remove_file(&config).unwrap();
        };
        std::os::unix::fs::symlink(git.join("plain"), &config).unwrap();
        refused("a link");
        std::fs::write(&config, b"[user]\n\tname = \xff\n").unwrap();
        refused("not text");
        std::fs::write(&config, "[github]\n\ttoken = x\n").unwrap();
        assert!(no_login(&git).unwrap_err().contains("git config carries a login"), "{name}");
        std::fs::write(&config, plain).unwrap();
        assert_eq!(no_login(&git), Ok(()), "{name}");
    }
    let _ = std::fs::remove_dir_all(git);
}

/// What is not the system's at the top of the file system is hidden, a
/// directory this build does not know included.
#[test]
fn oc01_every_top_directory_but_the_systems_is_hidden() {
    let d = dir("roots");
    for n in ["usr", "etc", "home", "srv", "data", "tmp", "run", "var", "root", "mnt"] {
        std::fs::create_dir(d.join(n)).unwrap();
    }
    std::os::unix::fs::symlink("usr", d.join("bin")).unwrap();
    std::fs::write(d.join("file"), "").unwrap();
    let names: Vec<_> = system_roots(&d).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["data", "home", "mnt", "root", "run", "srv", "tmp", "var"]);
    let _ = std::fs::remove_dir_all(d);
}

/// pi's sandbox laid over a fence binds an empty file over one it hides
/// that no hidden directory holds (an agent's socket), and reads back the
/// toolchain alone, not the skills.
#[test]
fn oc01_pis_sandbox_hides_a_file_and_the_persons_skills() {
    use crate::sandbox::{By, Plan, Profile, Sandbox};
    let d = dir("over");
    for n in ["home/skill", "home/.rustup", "work", "srv"] {
        std::fs::create_dir_all(d.join(n)).unwrap();
    }
    std::fs::write(d.join("agent.sock"), "").unwrap();
    let fence = Fence { hidden: vec![d.join("agent.sock"), d.join("srv")], tools: vec![d.join("home/.rustup")], ..Fence::default() };
    let plan = Plan::new(Sandbox { profile: Profile::Workspace, by: By::Bubblewrap }, &d.join("work"), &[], &[d.join("home/skill")], &[], &[], Some(&d.join("home"))).over(&fence, Vec::new());
    for plan in [plan.current(), plan] {
        let args = plan.bwrap_args();
        let shown = |n: &str| d.join(n).display().to_string();
        assert!(args.windows(3).any(|w| w == ["--ro-bind", "/dev/null", shown("agent.sock").as_str()]) && args.windows(2).any(|w| w == ["--tmpfs", shown("srv").as_str()]), "{args:?}");
        assert!(args.contains(&shown("home/.rustup")) && !args.contains(&shown("home/skill")), "{args:?}");
        assert!(plan.hides(&d.join("home/skill")));
    }
    let _ = std::fs::remove_dir_all(d);
}

/// The commands' home is this user's own directory: never one that is a
/// link or open to others; and it goes once its worktree is gone.
#[test]
fn oc01_the_commands_home_is_the_sessions_own_and_goes_with_its_worktree() {
    use std::os::unix::fs::PermissionsExt;
    let d = dir("own");
    let made = own_dir(&d.join("sandbox"), "0123abcd").unwrap();
    assert_eq!(std::fs::metadata(&made).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(own_dir(&d.join("sandbox"), "0123abcd").unwrap(), made, "found again");
    std::os::unix::fs::symlink(&made, d.join("link")).unwrap();
    assert!(own_dir(&d, "link").is_err());
    std::fs::create_dir(d.join("open")).unwrap();
    std::fs::set_permissions(d.join("open"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(own_dir(&d, "open").is_err());
    let locked = own_dir(&d.join("sandbox"), "deadbeef").unwrap().join("cache");
    std::fs::create_dir(&locked).unwrap();
    std::fs::write(locked.join("x"), "").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
    std::fs::create_dir_all(d.join("worktrees/repo/0123abcd")).unwrap();
    tidy(&d.join("sandbox"), &d.join("worktrees"));
    assert!(made.exists() && !d.join("sandbox/deadbeef").exists());
    let _ = std::fs::remove_dir_all(d);
}
