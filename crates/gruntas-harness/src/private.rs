//! What an agent or a person wrote, on its way out of the person's machines:
//! into a PR, which may be public, and into the chat, whose screens name no
//! path, account, machine or id (D19). What is private is replaced by
//! [`HIDDEN`]:
//!
//! - known secret shapes (`redact`), e-mail addresses, UUIDs (a session's
//!   id) and long numbers (a chat's id);
//! - a path on the machine, from its first `/`, `~/`, `$HOME/` or drive to
//!   its end. A file of the session's own worktree is said as the repository
//!   names it, `src/lib.rs`, which the PR shows anyway. What only looks like
//!   a path stays: a relative one, a link's, and a route such as
//!   `/api/health`, so only the places machines keep files count
//!   ([`ROOTS`]);
//! - names: the machine, the login it runs as, and whatever `names` adds
//!   (the person's other machines, their accounts). Each as a word of its
//!   own, in any case. The project's own name stays, whatever else has it.
//!
//! Hand-written scanning, as `redact`: the harness links no regex crate.

use gruntas_client::direction::hooks::HeldSession;
use std::sync::Arc;

/// What stands for what was left out.
pub const HIDDEN: &str = "[…]";

/// The names no reader is told, asked for at each use: machines come and go.
pub type Names = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// Where a machine keeps files: a path from one of these is private.
const ROOTS: [&str; 23] = [
    "/Users/", "/home/", "/root/", "/tmp/", "/private/", "/var/", "/opt/", "/etc/", "/mnt/", "/Volumes/", "/srv/", "/usr/", "/nix/", "/media/", "/run/user/", "/workspace/", "/workspaces/", "/Library/", "/Applications/", "~/", "$HOME/", "${HOME}/", "%USERPROFILE%",
];

/// Login names that name nobody.
const SHARED: [&str; 8] = ["root", "admin", "user", "ubuntu", "debian", "runner", "dev", "home"];

/// The shortest name looked for: a shorter one is part of plain words.
const MIN_NAME: usize = 3;

/// `text` of the session `held` without what is private to the person's
/// machines, `names` among it. Lines stay lines.
pub fn without(text: &str, held: &HeldSession, names: &[String]) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let login = home.rsplit('/').next().unwrap_or_default().to_string();
    let mut all: Vec<&str> = names.iter().map(String::as_str).chain([held.machine.as_str()]).collect();
    if !SHARED.contains(&login.to_lowercase().as_str()) {
        all.push(&login);
    }
    all.retain(|n| n.chars().count() >= MIN_NAME && !n.eq_ignore_ascii_case(&held.project));
    // The longest first, as one may begin with another.
    all.sort_by_key(|n| std::cmp::Reverse(n.len()));
    let mut text = crate::redact::redacted(text);
    if held.worktree.len() > 1 {
        text = text.replace(&format!("{}/", held.worktree.trim_end_matches('/')), "");
    }
    // Also a home with a space in its name.
    if home.len() > 1 {
        text = text.replace(&format!("{}/", home.trim_end_matches('/')), "~/");
    }
    hidden(&text, &all)
}

fn hidden(text: &str, names: &[&str]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut before: Option<char> = None;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let starts = !before.is_some_and(|b| b.is_alphanumeric() || b == '_');
        let private = if starts { private_at(rest, before, names) } else { None };
        let (said, n) = private.map_or((&rest[..c.len_utf8()], c.len_utf8()), |n| (HIDDEN, n));
        out.push_str(said);
        before = rest[..n].chars().next_back();
        rest = &rest[n..];
    }
    out
}

/// How long the private thing at the start of `rest` is, if one is there,
/// `before` being what stands before it.
fn private_at(rest: &str, before: Option<char>, names: &[&str]) -> Option<usize> {
    path(rest, before).or_else(|| email(rest)).or_else(|| uuid(rest)).or_else(|| number(rest)).or_else(|| names.iter().find_map(|n| name(rest, n, before)))
}

/// A path to where a machine keeps files. Not one after a `.`: that is a
/// relative one.
fn path(rest: &str, before: Option<char>) -> Option<usize> {
    let b = rest.as_bytes();
    let drive = b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    if before == Some('.') || !(drive || ROOTS.iter().any(|r| rest.starts_with(r))) {
        return None;
    }
    let mut end = rest.len();
    let mut escaped = false;
    for (i, c) in rest.char_indices() {
        if !escaped && (c.is_whitespace() || "\"'`<>()[]|,;*".contains(c)) {
            end = i;
            break;
        }
        // `a\ b` is one path.
        escaped = c == '\\' && !drive;
    }
    Some(rest[..end].trim_end_matches(['.', ':', '!', '?']).len())
}

/// An address: `a@b.c`, its last part letters, which a package's version
/// (`react@18.2.0`) and a tag (`checkout@v4`) are not.
fn email(rest: &str) -> Option<usize> {
    let local = rest.bytes().take_while(|b| b.is_ascii_alphanumeric() || b"._%+-".contains(b)).count();
    let host = rest[local..].strip_prefix('@').filter(|_| local > 0)?;
    let n = host.bytes().take_while(|b| b.is_ascii_alphanumeric() || b".-".contains(b)).count();
    let host = host[..n].trim_end_matches(['.', '-']);
    let (_, last) = host.rsplit_once('.')?;
    (last.len() > 1 && last.bytes().all(|b| b.is_ascii_alphabetic())).then_some(local + 1 + host.len())
}

fn uuid(rest: &str) -> Option<usize> {
    let id = rest.get(..36)?;
    (gruntas_client::host_command::session_id_shaped(id) && ends(&rest[36..])).then_some(36)
}

/// Nine digits or more, as a chat's or an account's id has: a date has
/// eight.
fn number(rest: &str) -> Option<usize> {
    let sign = usize::from(rest.starts_with('-'));
    let n = rest[sign..].bytes().take_while(u8::is_ascii_digit).count();
    (n >= 9 && ends(&rest[sign + n..])).then_some(sign + n)
}

/// `name` as a word of its own: "studio" is in neither "studio-lights" nor
/// "android-studio".
fn name(rest: &str, name: &str, before: Option<char>) -> Option<usize> {
    let here = rest.get(..name.len())?.eq_ignore_ascii_case(name);
    let after = &rest[name.len()..];
    (here && before != Some('-') && ends(after) && !after.starts_with('-')).then_some(name.len())
}

/// Whether a word ends where `rest` starts.
fn ends(rest: &str) -> bool {
    !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::direction::fake;

    fn less(text: &str) -> String {
        let names = ["laptop".to_string(), "claude:work".into(), "gruntas".into(), "x".into()];
        without(text, &fake::held_session(), &names)
    }

    /// OC11: no path, account, machine name or id leaves the machine.
    #[test]
    fn oc11_what_is_private_to_the_machines_is_left_out() {
        let w = fake::held_session().worktree;
        for (text, want) in [
            (format!("Fixed {w}/src/login.rs:12."), "Fixed src/login.rs:12."),
            (format!("[login.rs]({w}/src/login.rs) and {w}"), "[login.rs](src/login.rs) and […]"),
            ("See /Users/maya/notes.md, ~/x/y and `/tmp/out.log`.".into(), "See […], […] and `[…]`."),
            ("In /workspace/shop/x.rs and /workspaces/shop".into(), "In […] and […]"),
            ("file:///home/maya/a\\ b.txt!".into(), "file://[…]!"),
            ("In C:\\Users\\maya\\x.txt now".into(), "In […] now"),
            ("Ran it on studio, not Laptop.".into(), "Ran it on […], not […]."),
            ("As claude:work, for maya@example.com".into(), "As […], for […]"),
            (format!("Session {} in chat -1001234567890", fake::SESSION), "Session […] in chat […]"),
            ("Used ghp_abcdefghijklmnopqrstuvwxyz0123456789".into(), "Used [redacted: github token]"),
            ("one\n\n  two on studio".into(), "one\n\n  two on […]"),
        ] {
            assert_eq!(less(&text), want, "{text}");
            assert_eq!(less(&less(&text)), want, "left out once: {text}");
        }
    }

    /// OC11: what a PR is about stays.
    #[test]
    fn oc11_what_a_pr_is_about_stays() {
        for text in [
            "Added GET /api/health and /home to src/routes.rs in gruntas",
            "https://github.com/gruntas/gruntas/pull/1018 and https://example.com/tmp/x",
            "Bumped react@18.2.0, @types/node and actions/checkout@v4 on 20261229",
            "android-studio, studio-lights and laptops; ./tmp/x and ../etc/y",
            "commit 2a5a7a915d0f1c2b3e4d5f60718293a4b5c6d7e8",
            "naïve ＜text＞ 日本語 …",
        ] {
            assert_eq!(less(text), text);
        }
    }
}
