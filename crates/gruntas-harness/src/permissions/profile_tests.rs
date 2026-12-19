use super::super::settings::Config;
use super::super::{Gate, SessionGrants, Verdict};
use super::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

const BRANCH: &str = "gruntas/fix-the-login-test";

/// A worktree with a manifest of each kind, a trusted repository allow rule
/// (`Bash(curl:*)`) and a user one (`Bash(wc:*)`).
fn worktree(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gruntas-profile-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join(".git")).unwrap();
    std::fs::create_dir_all(d.join(".claude")).unwrap();
    std::fs::create_dir_all(d.join("src")).unwrap();
    std::fs::write(d.join("package.json"), r#"{"scripts":{"test":"node --test","build":"tsc","deploy":"./ship"}}"#).unwrap();
    std::fs::write(d.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    std::fs::write(d.join("Makefile"), "test build: deps\n\tcargo test\nship:\n\t./ship\nCC := cc\n").unwrap();
    std::fs::write(d.join(".claude/settings.json"), r#"{"permissions":{"allow":["Bash(curl:*)"]}}"#).unwrap();
    d.canonicalize().unwrap()
}

fn loaded(cwd: &Path) -> Policy {
    let cfg = Config { user: Some(json!({"permissions": {"allow": ["Bash(wc:*)"]}})), trusted: Some(Arc::new(|_: &Path| true)), ..Config::default() };
    Policy::load(&cfg, cwd).unwrap()
}

fn gate(p: Policy, mode: PermissionMode) -> Gate {
    Gate::new(p, mode, SessionGrants::default(), None, None, "s", "t")
}

fn letter(v: Verdict) -> char {
    match v {
        Verdict::Allow(_) => 'Y',
        Verdict::Ask { .. } => '?',
        Verdict::Deny(_) => 'N',
    }
}

fn bash(g: &Gate, cmd: &str) -> char {
    letter(g.verdict(&Call { tool: "Bash".into(), access: Access::Bash(cmd.into()), subject: None }))
}

fn edit(g: &Gate, p: PathBuf) -> char {
    letter(g.verdict(&Call { tool: "Edit".into(), access: Access::Edit(vec![p]), subject: None }))
}

fn read(g: &Gate, p: PathBuf) -> char {
    letter(g.verdict(&Call { tool: "Read".into(), access: Access::Read(vec![p]), subject: None }))
}

/// D4, R-DIR-5: what the safe profile runs unasked, and what it asks about.
#[test]
fn r_dir_5_the_safe_profile_runs_the_worktrees_git_tests_and_builds_and_asks_the_rest() {
    let d = worktree("safe");
    let g = gate(loaded(&d).started(Profile::Safe, Some(BRANCH)), PermissionMode::Default);
    let own = |s: &str| s.replace("<own>", BRANCH);
    let cases = [
        // The repository's test and build commands, from its manifest.
        ("npm test", 'Y'),
        ("npm run build", 'Y'),
        ("pnpm test", 'Y'),
        ("npm test -- --watch", 'Y'),
        ("cargo test -p x", 'Y'),
        ("cargo build", 'Y'),
        ("make test", 'Y'),
        ("make build", 'Y'),
        ("npm run deploy", '?'),
        ("make ship", '?'),
        ("make CC=./evil test", '?'),
        ("npm test --prefix /elsewhere", '?'),
        ("cargo test --manifest-path /elsewhere/Cargo.toml", '?'),
        ("cargo test --config build.rustc-wrapper=./x", '?'),
        ("go test ./...", '?'),
        ("PATH=/tmp/evil npm test", '?'),
        ("./node_modules/.bin/npm test", '?'),
        ("npm test > /tmp/out", '?'),
        // Git inside the worktree.
        ("git status", 'Y'),
        ("git diff --stat", 'Y'),
        ("git add -A && git commit -m 'Fix the login test'", 'Y'),
        ("git log --oneline -5", 'Y'),
        ("git checkout -b other", 'Y'),
        ("git stash", 'Y'),
        ("git fetch origin", 'Y'),
        ("git rebase origin/main", 'Y'),
        ("git config --get user.name", 'Y'),
        ("git remote -v", 'Y'),
        ("git push origin <own>", 'Y'),
        ("git push -u origin HEAD:<own>", 'Y'),
        ("git push origin HEAD:refs/heads/<own>", 'Y'),
        // Its config changed: asked.
        ("git -c core.hooksPath=x commit -m x", '?'),
        ("git config core.hooksPath x", '?'),
        ("git config --global user.name x", '?'),
        ("git config set user.email x", '?'),
        ("git remote add evil https://example.com/x.git", '?'),
        ("git remote set-url origin https://example.com/x.git", '?'),
        ("git branch -u origin/main", '?'),
        ("git branch --set-upstream-to=origin/main", '?'),
        ("git submodule update --init", '?'),
        ("git worktree add ../elsewhere", '?'),
        ("git diff --output=/tmp/x", '?'),
        ("git -C /tmp status", '?'),
        // Nothing outside the worktree read or written, nothing into its fences.
        ("git diff --no-index ~/.ssh/id_ed25519 src/a.rs", '?'),
        ("git diff /etc/passwd", '?'),
        ("git commit -F /etc/passwd", '?'),
        ("git commit --file=../../secret", '?'),
        ("git show HEAD:../x", '?'),
        ("git mv evil.json .claude/settings.json", '?'),
        ("git mv evil.json .Claude/settings.json", '?'),
        ("git checkout other -- .gruntas/config.json", '?'),
        ("git apply fix.patch", '?'),
        ("git log origin/main..HEAD", 'Y'),
        // The security check's cases (D10's Fable review).
        ("git config -- core.hooksPath --get-hooks", '?'),
        ("git config -f ~/.aws/credentials --list", '?'),
        ("git config --global --list", '?'),
        ("git -C .claude rm -f settings.json", '?'),
        ("git -C .claude checkout HEAD~9 -- settings.json", '?'),
        ("git clean -fdx", '?'),
        ("git rm -rf src", '?'),
        ("git rm -r .", '?'),
        ("git rm src/a.rs", 'Y'),
        ("git stash -u", '?'),
        ("git stash drop", '?'),
        ("git stash clear", '?'),
        ("git branch -D other", '?'),
        ("git branch -f main HEAD", '?'),
        ("git tag -d v1", '?'),
        ("git reflog expire --all", '?'),
        ("git fetch --refmap origin ../other HEAD", '?'),
        ("git pull --shallow-since origin git@example.com:x/y.git HEAD", '?'),
        ("git fetch git@example.com:x/y.git", '?'),
        ("git pull origin main", 'Y'),
        ("git remote add x y", '?'),
        ("git grep -f /etc/passwd", '?'),
        ("git blame --contents ../x src/a.rs", '?'),
        ("go test ./../../x", '?'),
        ("git show HEAD:src/a.rs", 'Y'),
        // Any push but its own branch to origin, or a forced one: asked.
        ("git push origin HEAD:main", '?'),
        ("git push --force", '?'),
        ("git push --force origin <own>", '?'),
        ("git push -f origin <own>", '?'),
        ("git push --force-with-lease origin <own>", '?'),
        ("git push origin +<own>", '?'),
        ("git push origin HEAD", '?'),
        ("git push", '?'),
        ("git push origin main", '?'),
        ("git push upstream <own>", '?'),
        ("git push https://example.com/x.git <own>", '?'),
        ("git push --tags origin <own>", '?'),
        ("git push origin <own> other", '?'),
        ("git push origin :<own>", '?'),
        ("git checkout main && git push origin HEAD", '?'),
        // Anything else.
        ("curl https://example.com", '?'),
        ("rm -rf src", '?'),
        ("ls", '?'),
    ];
    let got: Vec<(String, char)> = cases.iter().map(|(c, _)| (own(c), bash(&g, &own(c)))).collect();
    let want: Vec<(String, char)> = cases.iter().map(|(c, w)| (own(c), *w)).collect();
    assert_eq!(got, want);
    // Read anything in its worktree; edit inside it.
    assert_eq!(read(&g, d.join("src/a.rs")), 'Y');
    assert_eq!(edit(&g, d.join("src/a.rs")), 'Y');
    assert_eq!(read(&g, PathBuf::from("/etc/hosts")), '?');
    assert_eq!(edit(&g, PathBuf::from("/tmp/x")), '?');
    // A directory the settings add is read as today, never edited unasked.
    let mut wide = loaded(&d);
    wide.loaded.dirs.push(std::env::temp_dir().canonicalize().unwrap());
    let wide = gate(wide.started(Profile::Safe, Some(BRANCH)), PermissionMode::Default);
    assert_eq!(edit(&wide, std::env::temp_dir().canonicalize().unwrap().join("gruntas-profile-elsewhere.rs")), '?');
    // What decides what runs next is fenced: asked, as in every mode.
    assert_eq!(edit(&g, d.join(".git/config")), '?');
    assert_eq!(edit(&g, d.join(".claude/settings.json")), '?');
    // No own branch: no push unasked.
    let nameless = gate(loaded(&d).started(Profile::Safe, None), PermissionMode::Default);
    assert_eq!(bash(&nameless, &own("git push origin <own>")), '?');
}

/// D4 and D13: the repository's allow rules add to the safe profile
/// (`SafeAllow`); the safe profile alone keeps only the person's own; the
/// chat profile keeps none. The dial decides whether a start is asked
/// first, not what it runs, so the verdicts are the dial's either way.
#[test]
fn r_dir_5_the_allow_profile_adds_to_the_safe_one_and_a_chat_start_ignores_it() {
    let d = worktree("allow");
    let p = loaded(&d);
    assert!(p.loaded.repo_sources.iter().any(|s| s.ends_with(".claude/settings.json")), "{:?}", p.loaded.repo_sources);
    let g = |profile| gate(p.clone().started(profile, Some(BRANCH)), PermissionMode::Default);
    // The repository's rule, the person's own, and the safe profile's.
    let row = |g: &Gate| [bash(g, "curl https://example.com"), bash(g, "wc -l src/a.rs"), bash(g, "npm test")];
    assert_eq!(row(&g(Profile::SafeAllow)), ['Y', 'Y', 'Y']);
    assert_eq!(row(&g(Profile::Safe)), ['?', 'Y', 'Y']);
    assert_eq!(row(&g(Profile::Chat)), ['?', '?', 'Y']);
    assert_eq!(row(&g(Profile::Unknown)), ['?', '?', 'Y'], "an unknown profile is the chat one");
    // A chat start keeps no grant and offers none to remember.
    let grants: SessionGrants = Arc::new(std::sync::Mutex::new(vec![rules::parse("Bash(curl:*)", "a grant for this session", &d).unwrap()]));
    let chat = Gate::new(p.clone().started(Profile::Chat, Some(BRANCH)), PermissionMode::Default, grants.clone(), None, None, "s", "t");
    assert!(matches!(chat.verdict(&Call { tool: "Bash".into(), access: Access::Bash("curl https://example.com".into()), subject: None }), Verdict::Ask { remember, .. } if remember.is_empty()));
    let safe = Gate::new(p.clone().started(Profile::Safe, Some(BRANCH)), PermissionMode::Default, grants, None, None, "s", "t");
    assert_eq!(bash(&safe, "curl https://example.com"), 'Y', "the person's grant holds outside chat");
    // Today's sessions, started by no one: the allow rules, no layer.
    assert_eq!(row(&gate(p.clone(), PermissionMode::Default)), ['Y', 'Y', '?']);
    // Claude Code applies its settings' allow rules itself: it reads none
    // of them for a chat start, only the person's for the safe profile.
    assert_eq!(g(Profile::Chat).policy().claude_setting_sources(), Some(""));
    assert_eq!(g(Profile::Safe).policy().claude_setting_sources(), Some("user"));
    assert_eq!(g(Profile::SafeAllow).policy().claude_setting_sources(), None);
    assert_eq!(p.claude_setting_sources(), None);
}

/// Under a profile the mode is default or plan: bypassPermissions would
/// skip "anything else asks". A deny rule still wins over the layer.
#[test]
fn r_dir_5_a_profile_holds_the_mode_and_meets_every_deny_rule() {
    let d = worktree("mode");
    let mut p = loaded(&d);
    p.loaded.rules.push((Kind::Deny, rules::parse("Bash(npm:*)", "test", &d).unwrap()));
    let p = p.started(Profile::SafeAllow, Some(BRANCH));
    for m in [PermissionMode::Default, PermissionMode::AcceptEdits, PermissionMode::BypassPermissions, PermissionMode::Unhinged] {
        let g = gate(p.clone(), m);
        assert_eq!(g.mode(), PermissionMode::Default, "{m:?}");
        assert_eq!(bash(&g, "rm -rf src"), '?', "{m:?}");
        assert_eq!(bash(&g, "npm test"), 'N', "{m:?}");
    }
    let plan = gate(p.clone(), PermissionMode::Plan);
    assert_eq!(plan.mode(), PermissionMode::Plan);
    assert_eq!(bash(&plan, "git status"), 'N', "plan runs no command");
    assert_eq!(p.mode_for(PermissionMode::BypassPermissions), PermissionMode::Default);
    assert_eq!(loaded(&d).mode_for(PermissionMode::BypassPermissions), PermissionMode::BypassPermissions, "today's sessions keep their mode");
}

/// R-DIR-5: Claude Code, Codex and pi get the same verdicts: each
/// backend's call, as it maps it, through the one evaluator.
#[test]
fn r_dir_5_claude_code_codex_and_pi_get_the_same_verdicts() {
    let d = worktree("same");
    let g = gate(loaded(&d).started(Profile::Chat, Some(BRANCH)), PermissionMode::Default);
    let judge = |c: Call| letter(g.verdict(&c));
    let commands = ["npm test", "git push origin HEAD:main", "git -c core.hooksPath=x commit", "git push --force", "git config user.name x", &format!("git push origin {BRANCH}"), "curl https://example.com"];
    for cmd in commands {
        let claude = judge(crate::claude::call_of("Bash", &json!({"command": cmd}), &d));
        let codex = judge(crate::codex::command_call(cmd));
        let codex_shell = judge(crate::codex::command_call(&format!("bash -lc {}", super::super::quote(cmd))));
        let pi = judge(super::super::pi::call_of("bash", &json!({"command": cmd}), &d, None));
        assert_eq!([claude, codex, codex_shell], [pi; 3], "{cmd}");
    }
    for (path, want) in [("src/a.rs", 'Y'), ("/tmp/elsewhere.rs", '?'), (".git/config", '?')] {
        let claude = judge(crate::claude::call_of("Edit", &json!({"file_path": path}), &d));
        let codex = judge(crate::codex::file_change_call(Some(&[path.to_string()]), None, &d).unwrap());
        let pi = judge(super::super::pi::call_of("edit", &json!({"path": path, "edits": []}), &d, None));
        assert_eq!([claude, codex, pi], [want; 3], "{path}");
    }
    let home = Path::new("/home/someone");
    let pi = |tool: &str, input| judge(super::super::pi::call_of(tool, &input, &d, Some(home)));
    assert_eq!(pi("read", json!({"path": "@src/a.rs"})), 'Y');
    assert_eq!(pi("read", json!({"path": "~/.ssh/id_ed25519"})), '?');
    assert_eq!(pi("write", json!({"path": "src/../../escape.rs"})), '?');
    assert_eq!(pi("find", json!({"pattern": "../../**/*.pem"})), '?');
    assert_eq!(pi("grep", json!({"pattern": "x", "glob": "/etc/**"})), '?');
    assert_eq!(pi("ls", json!({})), 'Y');
    assert_eq!(pi("some_extension_tool", json!({})), '?');
    // The daemon's check judges the gate's ask the same way.
    let ask = gruntas_client::direction::pi_gate::CallAsk { ask: "a1".into(), call: "c1".into(), tool: "bash".into(), input: json!({"command": "npm test"}) };
    assert!(matches!(super::super::pi::judge(&g, &ask), Verdict::Allow(_)));
}
