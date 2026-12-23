//! `gruntas providers list --check` (what `gruntas status` was until it
//! became the agent tree): whether each Claude Code or Codex account can run a turn
//! here — the implicit ones and the configured ones, one row each (an
//! instance gruntas would run itself is not offered: D6): its name, its
//! kind, its readiness, where its credential comes from, and what fixes it.
//! The answer is `gruntas_harness::readiness`, the same check `providers
//! list`, `doctor` and a model switch use. While the server answers, this,
//! `doctor` and `server status` say what the server's own process read
//! (`seen`): over ssh, macOS closes the Keychain to this one.
//!
//! It exits 0 when at least one instance is ready, and 3 (`none_ready`)
//! when none is, so a script can ask "can gruntas run anything here?" in one
//! call. `--json` is the table as data:
//!
//! ```json
//! {"ready": 1, "instances": [{"instance": "anthropic", "kind": "claude-code",
//!   "state": "ready", "ready": true, "source": "env ANTHROPIC_API_KEY, handed to Claude Code",
//!   "fix": null, "var": null, "reason": null}, …], "accountsSeenBy": "server"}
//! ```
//!
//! `accountsSeenBy` is `server`, or `shell` when no server here answers with
//! accounts it read lately, and the rows are this process's own reading.
//!
//! Each row also says what the account is signed in as and has left
//! (Rollover for launched sessions D8): `login` (null until gruntas has
//! seen it), `plan` (the subscription, where the vendor names it), `usage`
//! (each window's percent `left` and `resetsAtMs`, from the usage records
//! rollover keeps; empty when none) and `sharedWith` (the other accounts
//! signed in as the same login, between which a move gains nothing).
//! `config_dir` is the account's config home, as `providers list` says it
//! (null for an account with none): where the pi extension records the
//! usage a turn on it reports.
//!
//! `state` is one of `ready`, `key_not_set`, `not_signed_in`, `expired`,
//! `not_installed`, `unknown`; `var` is set for `key_not_set`, `reason` for
//! `unknown`, `fix` whenever the instance is not ready. Every key is on
//! every row. With none ready, the same object is the failure's `details`.
//! No row ever holds a secret: a key is named by its variable.

use super::Ctx;
use crate::output::Format;
use gruntas_api::{Error, fail};
use gruntas_harness::instances::{InstancesConfig, Registry};
use gruntas_harness::readiness::{self, Report};
use gruntas_harness::usage::Data;
use serde_json::{Value, json};

/// Every Claude Code or Codex account this host has, checked — the vendors
/// in parallel.
pub(super) fn reports(ctx: &Ctx) -> Result<(InstancesConfig, Registry, Vec<Report>), Error> {
    let cfg = super::prompt::load_instances()?;
    let reg = Registry::resolve(&cfg, ctx.io.env);
    let all: Vec<_> = reg
        .instances
        .values()
        .filter(|i| i.backend.is_some())
        .collect();
    let reports = readiness::check_all(
        &all,
        &super::providers::credentials_path()?,
        &neutral_probe(ctx)?,
    );
    Ok((cfg, reg, reports))
}

/// The accounts, and which process read them.
pub(super) struct Seen {
    pub reports: Vec<Report>,
    /// Whether any is ready to the server, which runs the other machines'
    /// work; to this process, where no server said.
    pub ready: bool,
    /// `accountsSeenBy` in JSON: `server` or `shell`.
    pub by: &'static str,
    /// One line, when this shell reads an account otherwise than the server.
    pub note: Option<String>,
}

/// How long a server has to answer before this process's reading is said.
#[cfg(unix)]
const SERVER_WITHIN: std::time::Duration = std::time::Duration::from_secs(3);

/// `own`, this process's reading, with each login as the server read it,
/// where it answers (never started for this) and read them lately
/// (`server.json`).
pub(super) fn seen(ctx: &Ctx, registry: &Registry, own: Vec<Report>) -> Seen {
    #[cfg(unix)]
    {
        use gruntas_harness::daemon;
        let read = || {
            let state = daemon::state::read(&gruntas_api::home::dir(ctx.io.env).ok()?)?;
            let now = jiff::Timestamp::now().as_millisecond();
            // Nothing read lately to say: the server is not asked.
            state.accounts_seen(state.pid?, now)?;
            let pid = daemon::status_within(ctx.io.env, super::VERSION, SERVER_WITHIN)?.pid;
            let accounts = state.accounts_seen(pid, now)?.to_vec();
            Some((accounts, super::providers::credentials_path().ok()?))
        };
        if let Some((accounts, credentials)) = read() {
            // macOS closes the Keychain to a shell over ssh.
            let keychain = cfg!(target_os = "macos")
                && ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
                    .iter()
                    .any(|k| !ctx.env(k).is_empty());
            return seen_by_server(registry, own, &accounts, &credentials, keychain);
        }
    }
    #[cfg(not(unix))]
    let _ = (ctx, registry);
    Seen {
        ready: own.iter().any(|r| r.readiness.is_ready()),
        reports: own,
        by: "shell",
        note: None,
    }
}

/// `own` as the server's `accounts` have it. An account the server has not
/// read, or whose login it keeps in another config home than this shell,
/// stays as this process read it.
#[cfg(unix)]
fn seen_by_server(
    registry: &Registry,
    own: Vec<Report>,
    accounts: &[gruntas_harness::daemon::state::Account],
    credentials: &std::path::Path,
    keychain: bool,
) -> Seen {
    let mut notes: Vec<(bool, String)> = Vec::new();
    let reports = own
        .iter()
        .map(|r| {
            let Some(inst) = registry.instances.get(&r.instance) else {
                return r.clone();
            };
            let home = inst
                .backend
                .as_ref()
                .and_then(|b| b.home.as_ref())
                .map(|h| h.display().to_string());
            let Some(a) = accounts
                .iter()
                .find(|a| a.name == r.instance && a.home == home)
            else {
                return r.clone();
            };
            if a.ready != r.readiness.is_ready() && a.state != "unknown" {
                // Claude Code keeps its login in the Keychain on a Mac.
                let closed = a.ready
                    && keychain
                    && r.kind.starts_with("claude")
                    && r.readiness == readiness::Readiness::NotSignedIn;
                notes.push((
                    closed,
                    match a.ready {
                        true if closed => {
                            "This shell can't read the Keychain · the server can".into()
                        }
                        true => format!(
                            "This shell doesn't see {} as ready · the server does",
                            r.instance
                        ),
                        false => format!(
                            "This shell sees {} as ready · the server doesn't",
                            r.instance
                        ),
                    },
                ));
            }
            readiness::read_elsewhere(r, inst, &a.state, credentials)
        })
        .collect();
    // Where the server could not tell, or has not read one yet, this shell's
    // reading stands for it.
    let untold = |r: &Report| {
        accounts
            .iter()
            .find(|a| a.name == r.instance)
            .is_none_or(|a| a.state == "unknown")
    };
    let ready =
        accounts.iter().any(|a| a.ready) || own.iter().any(|r| r.readiness.is_ready() && untold(r));
    // One line: the Keychain's, before any other difference.
    notes.sort_by_key(|(closed, _)| !closed);
    Seen {
        reports,
        ready,
        by: "server",
        note: notes.into_iter().next().map(|(_, n)| n),
    }
}

/// The person just changed an account: what the server last read of them no
/// longer holds. Until it reads them again, within seconds, this shell's
/// reading is the one said.
pub(super) fn accounts_changed(ctx: &Ctx) {
    #[cfg(unix)]
    if let Ok(home) = gruntas_api::home::dir(ctx.io.env)
        && gruntas_harness::daemon::state::path(&home).is_file()
    {
        gruntas_harness::daemon::state::note(&home, |s| {
            s.accounts_changed(jiff::Timestamp::now().as_millisecond())
        });
    }
    #[cfg(not(unix))]
    let _ = ctx;
}

/// Where a vendor is asked when no repository is trusted: gruntas's own
/// `0700` directory, never the working directory (whose project settings
/// nobody trusted) nor the shared temporary directory (where anyone could
/// plant settings that make a signed-out account look signed in).
pub(super) fn neutral_probe(ctx: &Ctx) -> Result<readiness::Probe, Error> {
    let home = gruntas_api::home::dir(ctx.io.env)?;
    readiness::neutral_dir(&home)
        .map(readiness::Probe::at)
        .map_err(|e| fail("data_dir_unwritable", e))
}

/// The usage records rollover keeps (`usage.json`): every account's login
/// and each login's windows, with what was reported under `registry`'s
/// homes read as their logins' (`Data::link_homes`).
pub(super) fn usage(ctx: &Ctx, registry: &Registry) -> Result<Data, Error> {
    let mut data =
        gruntas_harness::usage::Usage::in_home(&gruntas_api::home::dir(ctx.io.env)?).read();
    data.link_homes(registry);
    Ok(data)
}

/// What `r`'s account is signed in as and has left (D8), as of `now_ms`.
pub(super) struct Standing {
    pub login: Option<String>,
    pub plan: Option<String>,
    /// Each window's name, percent left and reset.
    pub windows: Vec<(String, Option<f64>, Option<i64>)>,
    /// The other accounts of `all` on the same login.
    pub shared: Vec<String>,
}

pub(super) fn standing(r: &Report, all: &[Report], data: &Data, now_ms: i64) -> Standing {
    let login = |name: &str| data.instance(name).map(|i| i.login.clone());
    let me = login(&r.instance);
    let windows = me
        .as_deref()
        .map(|l| data.readings(l, now_ms))
        .unwrap_or_default()
        .into_iter()
        .map(|w| {
            (
                w.window,
                w.used_percent.map(|u| (100.0 - u).max(0.0)),
                w.resets_at_ms,
            )
        })
        .collect();
    let shared = all
        .iter()
        .filter(|o| {
            o.instance != r.instance && o.kind == r.kind && me.is_some() && login(&o.instance) == me
        })
        .map(|o| o.instance.clone())
        .collect();
    // The vendor's own words, as readiness keeps them: "… a Claude max subscription".
    let plan = match &r.readiness {
        readiness::Readiness::Ready { source } => source
            .split_once("with a Claude ")
            .and_then(|(_, p)| p.split_once(" subscription"))
            .map(|(p, _)| p.to_string()),
        _ => None,
    };
    Standing {
        login: me,
        plan,
        windows,
        shared,
    }
}

impl Standing {
    pub fn json(&self) -> Value {
        let usage: Vec<Value> = self
            .windows
            .iter()
            .map(|(w, left, at)| json!({ "window": w, "left": left, "resetsAtMs": at }))
            .collect();
        json!({ "login": self.login, "plan": self.plan, "usage": usage, "sharedWith": self.shared })
    }

    /// The 5-hour and 7-day windows: what a picker shows and ranks by.
    fn main_windows(&self) -> impl Iterator<Item = &(String, Option<f64>, Option<i64>)> {
        self.windows
            .iter()
            .filter(|(w, _, _)| w == "five_hour" || w == "seven_day")
    }

    /// The least the 5-hour or 7-day window has left, in percent: none when
    /// neither is known.
    pub fn least_left(&self) -> Option<f64> {
        self.main_windows()
            .filter_map(|(_, left, _)| *left)
            .reduce(f64::min)
    }

    /// A picker's few words: what the 7-day and 5-hour windows have used,
    /// `90% weekly, 3% 5-hour`.
    pub fn brief(&self) -> String {
        self.used(false)
    }

    /// One line for a person: the login and plan, what the 7-day and
    /// 5-hour windows have used and when they reset, and the accounts
    /// sharing the login.
    pub fn line(&self) -> String {
        let mut out = match (&self.login, &self.plan) {
            (Some(l), Some(p)) => format!("{l} ({p})"),
            (Some(l), None) => l.clone(),
            (None, _) => "login unknown".into(),
        };
        out.push_str(&format!(" · {}", self.used(true)));
        if !self.shared.is_empty() {
            out.push_str(&format!(" · same login as {}", self.shared.join(", ")));
        }
        out
    }

    /// `90% weekly, 3% 5-hour`: each main window's use, the weekly first,
    /// with its reset when `resets`; `usage unknown` when neither is known.
    fn used(&self, resets: bool) -> String {
        let mut windows: Vec<_> = self.main_windows().collect();
        windows.sort_by_key(|(w, _, _)| w != "seven_day");
        let parts: Vec<String> = windows
            .into_iter()
            .map(|(w, left, at)| {
                let name = if w == "seven_day" { "weekly" } else { "5-hour" };
                let used = left.map_or("?".into(), |l| format!("{:.0}%", 100.0 - l));
                let at = at
                    .filter(|_| resets)
                    .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
                    .map(|t| {
                        format!(
                            " (resets {})",
                            t.to_zoned(jiff::tz::TimeZone::system())
                                .strftime("%a %H:%M")
                        )
                    })
                    .unwrap_or_default();
                format!("{used} {name}{at}")
            })
            .collect();
        if parts.is_empty() {
            "usage unknown".into()
        } else {
            parts.join(", ")
        }
    }
}

pub(super) fn status(ctx: &mut Ctx) -> Result<(), Error> {
    let (_, registry, own) = reports(ctx)?;
    let Seen {
        reports, by, note, ..
    } = seen(ctx, &registry, own);
    let ready = reports.iter().filter(|r| r.readiness.is_ready()).count();
    let (data, now) = (usage(ctx, &registry)?, gruntas_store::now_ms());
    let standings: Vec<Standing> = reports
        .iter()
        .map(|r| standing(r, &reports, &data, now))
        .collect();
    let rows = reports.iter().zip(&standings).map(|(r, s)| {
        let mut row = r.json();
        if let (Some(row), Value::Object(more)) = (row.as_object_mut(), s.json()) {
            row.extend(more);
        }
        let home = registry
            .instances
            .get(&r.instance)
            .and_then(|i| i.backend.as_ref())
            .and_then(|b| b.home.as_ref());
        row["config_dir"] = json!(home.map(|p| p.display().to_string()));
        row
    });
    let data =
        json!({ "ready": ready, "instances": rows.collect::<Vec<Value>>(), "accountsSeenBy": by });
    let none = || crate::output::errors::none_ready(reports.len());
    if ctx.format != Format::Human {
        // The rows ride on the failure, so a script reads them either way;
        // a person has just been shown them as the table.
        if ready == 0 {
            let mut err = none();
            err.body.insert("details".into(), data);
            return Err(err);
        }
        let summary = format!("{ready} of {} instances ready", reports.len());
        return super::sessions::emit_data(ctx, data.clone(), summary);
    }
    let width = |f: &dyn Fn(&Report) -> usize| reports.iter().map(f).max().unwrap_or(0);
    let label = |r: &Report| r.label;
    let (wn, wk, ws) = (
        width(&|r| r.instance.len()),
        width(&|r| label(r).len()),
        width(&|r| r.readiness.label().len()),
    );
    let out = &mut *ctx.io.stdout;
    for (r, s) in reports.iter().zip(&standings) {
        // What failed, for a check that could not tell; else the fix.
        let why = match &r.readiness {
            readiness::Readiness::Unknown { reason } => Some(reason),
            _ => r.fix.as_ref(),
        };
        let fix = why.map(|f| format!(" : {f}")).unwrap_or_default();
        let _ = writeln!(
            out,
            "{:<wn$}  {:<wk$}  {:<ws$}  {}{fix}",
            r.instance,
            label(r),
            r.readiness.label(),
            r.source
        );
        let _ = writeln!(out, "{:<wn$}  {}", "", s.line());
    }
    if let Some(n) = &note {
        let _ = writeln!(
            out,
            "{}",
            crate::output::paint(ctx.colour, crate::output::DIM, n)
        );
    }
    if ready == 0 {
        return Err(none());
    }
    let _ = writeln!(out, "{ready} of {} instances ready", reports.len());
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use gruntas_harness::daemon::state::Account;
    use gruntas_harness::readiness::Readiness;

    /// A14: each login is as the server read it, and one line says where
    /// this shell differs, the Keychain's first.
    #[test]
    fn a14_the_servers_reading_of_a_login_replaces_the_shells_and_one_line_says_so() {
        let registry = Registry::resolve(&InstancesConfig::default(), &|k: &str| {
            if k == "HOME" {
                "/u".into()
            } else {
                String::new()
            }
        });
        let creds = std::path::Path::new("/nowhere/credentials.json");
        let own = |name: &str, r: Readiness| readiness::report(&registry.instances[name], r, creds);
        let ready = || Readiness::Ready {
            source: "a login".into(),
        };
        let home = |name: &str| {
            registry.instances[name]
                .backend
                .as_ref()
                .and_then(|b| b.home.as_ref())
                .map(|h| h.display().to_string())
        };
        let server = |name: &str, state: &str| Account {
            name: name.into(),
            ready: state == "ready",
            state: state.into(),
            home: home(name),
            ..Default::default()
        };
        let seen = |own: Vec<Report>, accounts: &[Account], keychain: bool| {
            seen_by_server(&registry, own, accounts, creds, keychain)
        };

        let both = || {
            vec![
                own("codex", Readiness::NotSignedIn),
                own("claude", Readiness::NotSignedIn),
            ]
        };
        let s = seen(
            both(),
            &[server("claude", "ready"), server("codex", "ready")],
            true,
        );
        assert!(
            s.ready
                && s.reports
                    .iter()
                    .all(|r| r.readiness.is_ready() && r.fix.is_none())
        );
        assert_eq!(
            (s.by, s.note.as_deref()),
            (
                "server",
                Some("This shell can't read the Keychain · the server can")
            )
        );
        // Not over ssh, or not Claude Code's: only what each sees.
        let s = seen(both(), &[server("claude", "ready")], false);
        assert_eq!(
            s.note.as_deref(),
            Some("This shell doesn't see claude as ready · the server does")
        );
        // Over ssh, with no `claude` on this shell's PATH: not the Keychain.
        let s = seen(
            vec![own("claude", Readiness::NotInstalled)],
            &[server("claude", "ready")],
            true,
        );
        assert_eq!(
            s.note.as_deref(),
            Some("This shell doesn't see claude as ready · the server does")
        );
        let s = seen(
            vec![own("claude", ready())],
            &[server("claude", "not_signed_in")],
            true,
        );
        assert_eq!(
            (s.ready, s.note.as_deref()),
            (
                false,
                Some("This shell sees claude as ready · the server doesn't")
            )
        );
        assert!(
            s.reports[0]
                .fix
                .as_deref()
                .is_some_and(|f| f.contains("gruntas connect")),
            "{:?}",
            s.reports[0]
        );
        // A key only this shell has runs here, and not on the server.
        let s = seen(
            vec![own("claude", ready())],
            &[server("claude", "key_not_set")],
            true,
        );
        assert!(!s.ready && s.reports[0].readiness.is_ready() && s.note.is_some());
        // Nothing to say: the same, one not read, a check that failed
        // there, and another login's home.
        let elsewhere = Account {
            home: Some("/elsewhere".into()),
            ..server("claude", "not_signed_in")
        };
        for a in [
            server("claude", "ready"),
            server("codex", "ready"),
            server("claude", "unknown"),
            elsewhere,
        ] {
            let s = seen(vec![own("claude", ready())], &[a], true);
            assert_eq!((&s.reports[0], s.note), (&own("claude", ready()), None));
        }
        // A check that failed there is no "no account here".
        assert!(
            seen(
                vec![own("claude", ready())],
                &[server("claude", "unknown")],
                true
            )
            .ready
        );
    }
}
