//! "Ready for work" (Onboarding A15): what a join says once the machine is
//! on the person's list. ✓ only when the new machine's own server sees a
//! signed-in account with room; else `!`, why, and the one fix. Nothing is
//! run to prove it. Beside it, never in its way, a repository of the adding
//! machine's that the new one can't fetch (`sync::fetchable`).
//!
//! The new machine reads it (`here`), over way A's channel or at its own
//! terminal after a code; `lines` words it on either.

use super::Ctx;
use gruntas_client::e2e::DeviceId;
use gruntas_client::enrol::Ready;
use gruntas_client::presence::FetchFrom;
use gruntas_harness::daemon::{self, state as server_state};
use gruntas_harness::sync::fetchable;
use std::time::{Duration, Instant};

/// How long a join waits for the server's word: it reads the accounts as it
/// starts, and announces them a moment later.
const WITHIN: Duration = Duration::from_secs(30);
/// How much longer it waits for what can't be fetched, once the accounts are
/// known: what takes longer is for `gruntas machines` to say.
const FETCH_WITHIN: Duration = Duration::from_secs(5);

/// Whether this machine, just joined, can take work, as its server sees it,
/// and what it can't fetch of `from`, which its server is asked to try. The
/// join began at `since_ms`. Where the answer can't come, nothing is waited
/// for.
pub(super) fn here(ctx: &Ctx, from: FetchFrom, since_ms: i64) -> Ready {
    let on_path = ctx
        .env("PATH")
        .split(':')
        .filter(|d| !d.is_empty())
        .any(|d| std::path::Path::new(d).join("gruntas").is_file());
    let said = |reason: &str| Ready {
        reason: reason.into(),
        on_path,
        ..Default::default()
    };
    let not_running = || Ready {
        start: super::server_on::starts_with(ctx).into(),
        ..said("not_running")
    };
    let Ok(home) = gruntas_api::home::dir(ctx.io.env) else {
        return not_running();
    };
    // Unwritten, nothing is checked, and nothing is said of it.
    let _ = fetchable::ask(&home, from);
    let Some(server) = server(ctx) else {
        return not_running();
    };
    if let Some(reason) = refuses(ctx) {
        return said(reason);
    }
    // An older gruntas's server, until it restarts, may never say.
    let older = server.gruntas_version != super::running_version();
    let now = || jiff::Timestamp::now().as_millisecond();
    let seen = |pid: u32| {
        server_state::read(&home).and_then(|s| s.accounts_seen(pid, now()).map(<[_]>::to_vec))
    };
    // A join run again after a sign-in: what it read before this run may be
    // from before that, so it reads again, unless one is ready already.
    let old = server_state::read(&home)
        .and_then(|s| s.accounts_read_ms)
        .is_some_and(|at| at < since_ms);
    if old && !older && seen(server.pid).is_some_and(|accounts| of(&accounts).is_err()) {
        server_state::note(&home, |s| s.accounts_changed(now()));
    }
    let _waited = super::journey::waiting();
    let until = Instant::now() + WITHIN;
    let mut known: Option<Instant> = None;
    loop {
        let verdict = self::server(ctx)
            .and_then(|s| seen(s.pid))
            .map(|accounts| of(&accounts));
        // ✓ only once the other machines see it: an account no task can be
        // sent to takes no work.
        let state = server_state::read(&home).unwrap_or_default();
        let seen_there = state.announced && state.last_error.is_none();
        let tried = fetchable::read(&home).is_none_or(|r| r.checked);
        let settled = verdict.as_ref().is_some_and(|v| v.is_err() || seen_there);
        let enough =
            settled && (tried || known.get_or_insert_with(Instant::now).elapsed() >= FETCH_WITHIN);
        if enough || older || Instant::now() >= until {
            let mut r = match verdict {
                None => said(if older { "older" } else { "checking" }),
                Some(Err(reason)) => said(reason),
                Some(Ok(_)) if !seen_there && !older => said(if state.last_error.is_some() {
                    "not_announced"
                } else {
                    "checking"
                }),
                Some(Ok(account)) => Ready {
                    account: Some(account),
                    ..said("")
                },
            };
            r.cant_fetch = fetchable::read(&home)
                .map(|r| r.cant_fetch)
                .unwrap_or_default();
            return r;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn server(ctx: &Ctx) -> Option<gruntas_harness::protocol::HostStatus> {
    daemon::status(ctx.io.env, super::VERSION).ok().flatten()
}

/// Why this machine takes no work whatever its accounts, as its server
/// announces it (`hosts::unready`): its settings, then the battery.
fn refuses(ctx: &Ctx) -> Option<&'static str> {
    let policy = super::prompt::config_json()
        .ok()
        .and_then(|c| gruntas_harness::sync::auto::policy(ctx.io.env, Some(&c)).ok());
    match policy {
        Some(p) if p.on && !p.accepting => Some("accept_off"),
        Some(p) if p.on => (super::power::power_unless_pinned(&ctx.env("GRUNTAS_TEST_POWER"))
            == super::power::Power::Battery)
            .then_some("on_battery"),
        // Off, or settings that do not read: it is not announced at all.
        Some(_) => Some("sync_off"),
        None => Some("config_invalid"),
    }
}

/// The harness of the first account that can take work, or why none can.
fn of(accounts: &[server_state::Account]) -> Result<String, &'static str> {
    match accounts.iter().find(|a| a.ready && !a.limited) {
        Some(a) => Ok(harness(&a.kind).to_string()),
        None if accounts.iter().any(|a| a.ready) => Err("usage_limit"),
        // A vendor that did not answer in time: not the same as signed out.
        None if accounts.iter().any(|a| a.state == "unknown") => Err("checking"),
        None => Err("no_account"),
    }
}

/// What runs an account of `kind`, as the person knows it: never the name
/// they gave the account.
fn harness(kind: &str) -> &'static str {
    match kind {
        "claude-code" => "Claude Code",
        "codex-app-server" => "Codex",
        k => {
            let label = gruntas_harness::instances::kind_label(k);
            if label == "instance" {
                "an account"
            } else {
                label.trim_end_matches(" API key")
            }
        }
    }
}

/// Where the machine `from`, which added this one with a code, says its
/// repositories are fetched from: its announcement's word, nothing when it
/// announces none.
pub(super) fn offered_by(ctx: &Ctx, from: &DeviceId) -> FetchFrom {
    let read = || {
        let k = super::synced::keys(ctx).ok()?;
        let presences = super::synced::signed(ctx, &k, "gruntas setup")
            .ok()?
            .list_presences()
            .ok()?;
        let p = presences
            .into_iter()
            .find(|p| p.device == from.to_string())?;
        gruntas_client::presence::open(&p.sealed, from, &k.user, &k.chain)
            .ok()?
            .fetch_from
    };
    read().unwrap_or_default()
}

/// The lines a join says for `r`, about the machine called `name`: run from
/// another machine that reaches it over ssh as `host`, or on it (none).
pub(super) fn lines(r: &Ready, name: &str, host: Option<&str>) -> Vec<String> {
    // Each command is composed here: never text the new machine sent.
    let run = |command: &str| match host {
        None => format!("    gruntas {command}"),
        // ssh starts in the home directory, whose `.local/bin` a command
        // run over it seldom has on its PATH.
        Some(h) => format!(
            "    ssh -t {} {}gruntas {command}",
            shown_host(h),
            if r.on_path { "" } else { ".local/bin/" }
        ),
    };
    let not = |why: &str| format!("! Not ready for work yet: {why}");
    let mut out = match (&r.account, r.reason.as_str()) {
        (Some(a), _) => vec![format!("✓ Ready for work · {a} signed in")],
        // The amendment's words (A15 in B10): the machine named.
        (None, "no_account") => vec![
            format!(
                "! No account is signed in on {}",
                gruntas_client::board::sanitise(name, 40)
            ),
            "→ Sign one in:".into(),
            run("connect"),
        ],
        (None, "usage_limit") => vec![
            not("its account is at its usage limit"),
            "→ Sign another in:".into(),
            run("connect"),
        ],
        (None, "not_running") => {
            let (how, command) = match r.start.as_str() {
                "start" => ("→ Start it:", "server start"),
                "status" => ("→ See why:", "server status"),
                _ => ("→ Start it:", "server install"),
            };
            vec![not("its server isn't running"), how.into(), run(command)]
        }
        (None, "accept_off") => vec![
            not("it is set not to take work"),
            "→ Let it:".into(),
            run("server accept on"),
        ],
        (None, "on_battery") => vec![
            not("it is on battery"),
            "→ Plug it in: it takes work on mains power".into(),
        ],
        (None, "sync_off") => vec![
            not("automatic sync is off there"),
            "→ Take sync.auto out of its ~/.gruntas/config.json".into(),
        ],
        (None, "config_invalid") => vec![
            not("its config.json can't be read"),
            "→ See why:".into(),
            run("server status"),
        ],
        (None, "older") => vec![
            not("its server runs an older gruntas"),
            "→ Restart it:".into(),
            run(super::health::REPAIR.trim_start_matches("gruntas ")),
        ],
        (None, "not_announced") => vec![
            not("your other machines can't see it"),
            "→ Fix it:".into(),
            run(super::health::REPAIR.trim_start_matches("gruntas ")),
        ],
        (None, _) => vec![
            "! Not known to be ready for work yet: its server is still checking".into(),
            "→ Look again in a minute:".into(),
            "    gruntas machines".into(),
        ],
    };
    out.extend(cant_fetch(name, &r.cant_fetch).map(|l| format!("! {name} {l}")));
    out
}

/// `can't fetch acme/app yet`, said after the name of the machine, `name`:
/// the first repository named and the rest counted; none when it fetches
/// them all. A long path loses its start, to keep `! <name> <this>` within
/// D18's width.
pub(super) fn cant_fetch(name: &str, origins: &[String]) -> Option<String> {
    let first = origins.first()?;
    // Without its host: `github.com/acme/app` is `acme/app`.
    let repo = first
        .split_once('/')
        .map_or(first.as_str(), |(_, path)| path);
    let more = match origins.len() - 1 {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    let look = |repo: &str| format!("can't fetch {repo}{more} yet");
    // Indented by two, after `! <name> `.
    let room = (crate::output::screen::WIDTH - 2)
        .saturating_sub(format!("! {name} {}", look("")).chars().count())
        .max(12);
    let long = repo.chars().count();
    // Too long: its last part, else as much of its end as fits.
    let last = repo.rsplit('/').next().unwrap_or(repo);
    Some(match long <= room {
        true => look(repo),
        false if last.chars().count() + 2 <= room => look(&format!("…/{last}")),
        false => look(&format!(
            "…{}",
            repo.chars().skip(long + 1 - room).collect::<String>()
        )),
    })
}

/// `host` as the person types it at a shell, quoted when it must be.
pub(super) fn shown_host(host: &str) -> String {
    if host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "@._-:%/".contains(c))
    {
        host.to_string()
    } else {
        super::way_a::quote(host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use server_state::Account;

    fn account(name: &str, ready: bool, limited: bool) -> Account {
        Account {
            name: name.into(),
            kind: if name == "codex" {
                "codex-app-server"
            } else {
                "claude-code"
            }
            .into(),
            ready,
            limited,
            ..Default::default()
        }
    }

    #[test]
    fn a15_the_servers_accounts_say_who_can_take_work() {
        assert_eq!(
            of(&[
                account("codex", false, false),
                account("claude", true, false)
            ]),
            Ok("Claude Code".into())
        );
        assert_eq!(
            of(&[account("claude", true, true), account("work", true, false)]),
            Ok("Claude Code".into())
        );
        assert_eq!(of(&[account("codex", true, false)]), Ok("Codex".into()));
        assert_eq!(
            (
                harness("anthropic-api"),
                harness("xai-oauth"),
                harness("later")
            ),
            ("Anthropic", "SuperGrok", "an account")
        );
        assert_eq!(of(&[account("claude", true, true)]), Err("usage_limit"));
        assert_eq!(of(&[account("claude", false, false)]), Err("no_account"));
        // One whose check did not finish may well be signed in.
        let untold = Account {
            state: "unknown".into(),
            ..account("claude", false, false)
        };
        assert_eq!(
            of(&[account("codex", false, false), untold.clone()]),
            Err("checking")
        );
        assert_eq!(
            of(&[untold.clone(), account("codex", true, true)]),
            Err("usage_limit")
        );
        assert_eq!(
            of(&[untold, account("codex", true, false)]),
            Ok("Codex".into())
        );
    }

    /// D18: every wording fits the screen, ✓ only when it is ready, and the
    /// fix a command alone on its line.
    #[test]
    fn a15_each_verdict_is_worded_within_d18() {
        let not = |reason: &str| Ready {
            reason: reason.into(),
            on_path: true,
            ..Default::default()
        };
        let ready = Ready {
            account: Some("Claude Code".into()),
            ..Default::default()
        };
        assert_eq!(
            lines(&ready, "studio", Some("ada@studio")),
            ["✓ Ready for work · Claude Code signed in"]
        );
        assert_eq!(
            lines(&not("no_account"), "studio", Some("ada@studio")),
            [
                "! No account is signed in on studio",
                "→ Sign one in:",
                "    ssh -t ada@studio gruntas connect"
            ]
        );
        assert_eq!(
            lines(&not("no_account"), "studio", None)[2],
            "    gruntas connect"
        );
        assert_eq!(
            lines(
                &Ready {
                    on_path: false,
                    ..not("no_account")
                },
                "studio",
                Some("studio")
            )[2],
            "    ssh -t studio .local/bin/gruntas connect"
        );
        assert_eq!(
            lines(&not("no_account"), "studio", Some("a;b"))[2],
            "    ssh -t 'a;b' gruntas connect"
        );
        for (start, command) in [
            ("install", "server install"),
            ("start", "server start"),
            ("status", "server status"),
            ("rm -rf ~", "server install"),
            ("", "server install"),
        ] {
            let r = Ready {
                start: start.into(),
                ..not("not_running")
            };
            assert_eq!(
                lines(&r, "studio", Some("studio"))[2],
                format!("    ssh -t studio gruntas {command}")
            );
            assert_eq!(
                lines(&r, "studio", None)[2],
                format!("    gruntas {command}")
            );
        }
        for reason in [
            "no_account",
            "usage_limit",
            "not_running",
            "accept_off",
            "on_battery",
            "sync_off",
            "config_invalid",
            "older",
            "not_announced",
            "checking",
            "a later gruntas's",
        ] {
            for host in [None, Some("ada@studio")] {
                let r = Ready {
                    cant_fetch: vec!["github.com/acme/app".into(), "github.com/acme/site".into()],
                    ..not(reason)
                };
                let screen = lines(&r, "studio", host).join("\n");
                assert_eq!(crate::output::screen::lint(&screen), [], "{screen}");
                assert!(
                    !screen.contains('✓')
                        && screen.ends_with("! studio can't fetch acme/app and 1 more yet"),
                    "{screen}"
                );
            }
        }
        let line = format!(
            "! elvinas-macbook-pro {}",
            cant_fetch(
                "elvinas-macbook-pro",
                &[
                    "github.com/some-organisation/a-long-repository-name".into(),
                    "github.com/acme/app".into()
                ]
            )
            .unwrap()
        );
        assert_eq!(
            line,
            "! elvinas-macbook-pro can't fetch …long-repository-name and 1 more yet"
        );
        assert!(crate::output::screen::lint(&format!("  {line}")).is_empty());
        let line = format!(
            "! studio {}",
            cant_fetch(
                "studio",
                &["gitlab.com/some-organisation/a-group/and-a-subgroup/the-repository".into()]
            )
            .unwrap()
        );
        assert_eq!(line, "! studio can't fetch …/the-repository yet");
        // It never takes the ✓ away.
        let r = Ready {
            cant_fetch: vec!["github.com/acme/app".into()],
            ..ready
        };
        assert_eq!(
            lines(&r, "studio", None),
            [
                "✓ Ready for work · Claude Code signed in",
                "! studio can't fetch acme/app yet"
            ]
        );
    }
}
