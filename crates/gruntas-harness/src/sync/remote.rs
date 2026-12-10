//! This machine's `remote` setting, read as a browser device's command
//! opens, and the `lower` command (Telegram spec, D10, D11, R-TG-8): a
//! setting narrowed from any device, at every `remote` level, and never
//! widened — only a person at a terminal widens one. And the step-up
//! check (D10, R-TG-9): an approval-key-signed act from a browser device,
//! taken at `remote` full under a key pinned in the global config
//! (`accept_step_up`), and the day's delegated starts it may begin
//! (`claim_delegated_start`).

use gruntas_client::approval::{self, Act, Approval, DelegatedStarts, Pin, StepUpRefusal};
use gruntas_client::device_chain::Chain;
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{HostAnswer, refusal};
use gruntas_client::remote::{Lowered, Remote};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The global config beside the `sessions` directory, in gruntas's home.
fn config(sessions: &Path) -> Option<PathBuf> {
    sessions
        .parent()
        .map(|home| home.join(gruntas_api::home::CONFIG))
}

/// What `raw`, the global config, names for `key`: `Err` for a value that
/// is no string.
fn named<'a>(raw: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, ()> {
    match raw.get(key).filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(v) => v.as_str().map(Some).ok_or(()),
    }
}

/// This machine's `remote` setting: `steer` when none is named; `off`, the
/// narrowest, when the file or the value does not read, so a broken
/// config never widens what a browser may do.
pub fn level(sessions: &Path) -> Remote {
    config(sessions)
        .and_then(|f| crate::connect::read_config(&f).ok())
        .map_or(Remote::Off, |raw| level_in(&raw))
}

fn level_in(raw: &Map<String, Value>) -> Remote {
    match named(raw, gruntas_client::remote::KEY) {
        Ok(None) => Remote::default(),
        Ok(Some(s)) => Remote::parse(s).unwrap_or(Remote::Off),
        Err(()) => Remote::Off,
    }
}

/// This machine's `permissions` setting (D12), as its global config's
/// `permissionPrompts` names it: `off`, `deny` or `allow`; `off` when none
/// is named or the config or the value does not read.
pub fn permission_prompts(sessions: &Path) -> &'static str {
    let named = config(sessions)
        .and_then(|f| crate::connect::read_config(&f).ok())
        .map(|raw| current(&raw, Lowered::Permissions));
    Lowered::Permissions
        .values()
        .iter()
        .copied()
        .find(|v| named.as_deref() == Some(*v))
        .unwrap_or("off")
}

/// The approval keys this machine pinned on a terminal; none when the
/// config does not read.
pub fn pins(sessions: &Path) -> Vec<Pin> {
    sessions.parent().map_or_else(Vec::new, pins_in)
}

/// The approval keys this machine pinned, as `pins`; none when there is
/// a config that does not read (nothing can be said of a key then), an
/// empty list when there is no config.
pub fn pins_read(sessions: &Path) -> Option<Vec<Pin>> {
    let file = sessions.parent()?.join(gruntas_api::home::CONFIG);
    match crate::connect::read_config(&file) {
        Ok(raw) => Some(Pin::read(raw.get(approval::PINS_KEY))),
        Err(_) if !file.exists() => Some(Vec::new()),
        Err(_) => None,
    }
}

/// The approval keys pinned in the global config in gruntas's `home`, as
/// `pins` reads them.
pub fn pins_in(home: &Path) -> Vec<Pin> {
    crate::connect::read_config(&home.join(gruntas_api::home::CONFIG))
        .map_or_else(|_| Vec::new(), |raw| Pin::read(raw.get(approval::PINS_KEY)))
}

/// A step-up act from the browser device `from` (D10), judged as this
/// machine takes it: its `remote` setting and pins read now, against the
/// assistant record's current `epoch` and the verified list. `machine` is
/// this machine's name, which a refusal names.
#[allow(clippy::too_many_arguments)]
pub fn accept_step_up(
    sessions: &Path,
    machine: &str,
    epoch: u64,
    chain: &Chain,
    from: &DeviceId,
    act: &Act,
    approval: &Approval,
) -> Result<(), StepUpRefusal> {
    let pins = pins(sessions);
    approval::accept(
        &approval::Target {
            machine,
            remote: level(sessions),
            pins: &pins,
            epoch,
            chain,
        },
        from,
        act,
        approval,
    )
}

/// The file in gruntas's home this machine counts its delegated starts in.
pub const STARTS_FILE: &str = "delegated-starts.json";

/// One delegated start from a browser-approved plan on `day`, this
/// machine's local `YYYY-MM-DD` (D10): counted here, durably, before the
/// start runs; the 21st of a day is refused `cap_reached`. A count that
/// does not read is taken as the day's cap, so a broken file never lifts
/// it, and is written back as that, so the next day counts afresh.
pub fn claim_delegated_start(sessions: &Path, day: &str) -> Result<u32, StepUpRefusal> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(home) = sessions.parent() else {
        return Err(StepUpRefusal::CapReached);
    };
    let mut starts = match std::fs::read(home.join(STARTS_FILE)) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|_| DelegatedStarts {
            day: day.into(),
            count: approval::DELEGATED_STARTS_PER_DAY,
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => DelegatedStarts::default(),
        Err(_) => DelegatedStarts {
            day: day.into(),
            count: approval::DELEGATED_STARTS_PER_DAY,
        },
    };
    let claimed = starts.claim(day);
    let bytes = serde_json::to_vec(&starts).map_err(|_| StepUpRefusal::CapReached)?;
    crate::daemon::registry::write_private_synced(home, STARTS_FILE, &bytes)
        .map_err(|_| StepUpRefusal::CapReached)?;
    claimed
}

/// `setting`'s value in `raw` as this machine acts on it: each one's
/// default when none is named, its narrowest when the value does not read
/// (as `steer::read_key` reads `steer` and `decide`).
fn current(raw: &Map<String, Value>, setting: Lowered) -> String {
    match setting {
        Lowered::Remote => level_in(raw).name().into(),
        Lowered::Steer | Lowered::Decide => match named(raw, setting.key()) {
            Ok(None) => crate::steer::Setting::default(),
            Ok(Some(s)) => {
                crate::steer::Setting::parse(s).unwrap_or(crate::steer::Setting::Children)
            }
            Err(()) => crate::steer::Setting::Children,
        }
        .name()
        .into(),
        // Off, its default (spec, D12), unless a value it knows is named.
        Lowered::Permissions => named(raw, setting.key())
            .ok()
            .flatten()
            .filter(|v| setting.rank(v).is_some())
            .unwrap_or("off")
            .into(),
    }
}

/// The `lower` command on `host`: `setting` set to `value` in the global
/// config when it is no wider than the current value, answered `lowered`
/// with it; refused `widen_on_terminal` otherwise. One at a time, the
/// check made on the config it writes back, so two lowerings at once never
/// leave a setting wider than either, nor undo each other.
pub(crate) fn lower(sessions: &Path, host: &str, setting: Lowered, value: &str) -> HostAnswer {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (key, name) = (setting.key(), setting.name());
    let Some(file) = config(sessions) else {
        return HostAnswer::refused(
            "host_failed",
            format!("{host} has no config to write {name} to"),
        );
    };
    // A config that does not read is not written over: what it holds is
    // read as the narrowest already.
    let mut raw = match crate::connect::read_config(&file) {
        Ok(raw) => raw,
        Err(e) => {
            return HostAnswer::refused(
                "host_failed",
                format!("{host} could not lower {name}: {e}"),
            );
        }
    };
    let now = current(&raw, setting);
    if !setting.narrows(value, &now) {
        let how = setting.raise_with(value).map_or_else(
            || "on a terminal there".to_string(),
            |c| format!("on {host}, run {c}"),
        );
        return HostAnswer::refused(
            refusal::WIDEN_ON_TERMINAL,
            format!(
                "{value} widens {name} on {host}, which is {now}. Only a terminal widens it: {how}."
            ),
        );
    }
    raw.insert(key.into(), Value::String(value.into()));
    match crate::connect::write_config(&file, &raw) {
        Ok(()) => HostAnswer::Lowered {
            setting,
            value: value.into(),
        },
        Err(e) => HostAnswer::refused(
            "host_failed",
            format!(
                "{host} could not lower {name}: writing {}: {e}",
                file.display()
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh home holding `config`, if any: its `sessions` directory.
    fn home(name: &str, config: Option<&str>) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("gruntas-remote-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        if let Some(c) = config {
            std::fs::write(dir.join(gruntas_api::home::CONFIG), c).unwrap();
        }
        dir.join("sessions")
    }

    fn read(sessions: &Path) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(config(sessions).unwrap()).unwrap()).unwrap()
    }

    /// TG02 (D10): steer by default; a value that does not read is off.
    #[test]
    fn tg02_the_level_is_steer_by_default_and_off_when_unreadable() {
        for (n, (config, want)) in [
            (None, Remote::Steer),
            (Some(r#"{"other":1}"#), Remote::Steer),
            (Some(r#"{"remote":null}"#), Remote::Steer),
            (Some(r#"{"remote":"full"}"#), Remote::Full),
            (Some(r#"{"remote":"answer"}"#), Remote::Answer),
            (Some(r#"{"remote":"everything"}"#), Remote::Off),
            (Some(r#"{"remote":3}"#), Remote::Off),
            (Some("not json"), Remote::Off),
        ]
        .into_iter()
        .enumerate()
        {
            let sessions = home(&format!("level-{n}"), config);
            assert_eq!(level(&sessions), want, "{config:?}");
        }
    }

    /// TG02 (D10, D11): `lower` narrows each of the four settings, keeping
    /// the config's other keys, and answers with the new value; a wider
    /// value is refused `widen_on_terminal` naming the terminal's command,
    /// and writes nothing. The same value is no widening.
    #[test]
    fn tg02_lower_narrows_each_setting_and_refuses_a_widening() {
        let sessions = home(
            "lower",
            Some(
                r#"{"remote":"full","steer":"any","decide":"attended","permissionPrompts":"allow","rollover":"off","permissions":{"deny":["Bash(rm:*)"],"defaultMode":"plan"}}"#,
            ),
        );
        for (setting, value) in [
            (Lowered::Remote, "answer"),
            (Lowered::Steer, "attended"),
            (Lowered::Decide, "children"),
            (Lowered::Permissions, "deny"),
            (Lowered::Remote, "answer"),
            (Lowered::Remote, "off"),
        ] {
            assert_eq!(
                lower(&sessions, "box", setting, value),
                HostAnswer::Lowered {
                    setting,
                    value: value.into()
                },
                "{setting:?} {value}"
            );
            assert_eq!(read(&sessions)[setting.key()], value);
        }
        assert_eq!(read(&sessions)["rollover"], "off");
        assert_eq!(
            read(&sessions)["permissions"],
            serde_json::json!({"deny": ["Bash(rm:*)"], "defaultMode": "plan"}),
            "Claude Code's permissions object is never written over"
        );
        let before = read(&sessions);
        for (setting, value, raise) in [
            (Lowered::Remote, "answer", "gruntas remote answer"),
            (Lowered::Steer, "any", "gruntas config set steer any"),
            (
                Lowered::Decide,
                "attended",
                "gruntas config set decide attended",
            ),
            (
                Lowered::Permissions,
                "allow",
                "gruntas config set permissions allow",
            ),
        ] {
            let HostAnswer::Refused { code, message } = lower(&sessions, "box", setting, value)
            else {
                panic!("{setting:?} {value} widened")
            };
            assert_eq!(code, refusal::WIDEN_ON_TERMINAL);
            assert!(
                message.ends_with(raise) || message.contains(&format!("on box, run {raise}.")),
                "{message}"
            );
        }
        assert_eq!(read(&sessions), before, "nothing was written");
    }

    /// TG02: lowerings at once each hold: none undoes another, and the
    /// setting ends no wider than the narrowest asked.
    #[test]
    fn tg02_lowerings_at_once_never_widen_nor_undo_each_other() {
        let sessions = home("race", Some(r#"{"remote":"full","steer":"any"}"#));
        std::thread::scope(|s| {
            for (setting, value) in [
                (Lowered::Remote, "answer"),
                (Lowered::Remote, "off"),
                (Lowered::Steer, "children"),
                (Lowered::Remote, "steer"),
            ] {
                let sessions = &sessions;
                s.spawn(move || lower(sessions, "box", setting, value));
            }
        });
        assert_eq!(
            read(&sessions),
            serde_json::json!({"remote": "off", "steer": "children"})
        );
    }

    /// TG02: a config that does not read is not written over.
    #[test]
    fn tg02_lower_leaves_a_broken_config_alone() {
        let sessions = home("broken", Some("not json"));
        assert!(
            matches!(lower(&sessions, "box", Lowered::Remote, "off"), HostAnswer::Refused { code, .. } if code == "host_failed")
        );
        assert_eq!(
            std::fs::read(config(&sessions).unwrap()).unwrap(),
            b"not json"
        );
    }

    /// TG03 (D10, R-TG-9): as the host reads its config: a pinned key's
    /// approval passes at full, the same at steer is refused
    /// `remote_too_low`, an unpinned key `approval_not_pinned`.
    #[test]
    fn tg03_a_step_up_act_passes_at_full_under_a_pinned_key_only() {
        use gruntas_client::approval::ApprovalKey;
        use gruntas_client::device_chain::{Change, Kind, Subject};
        use gruntas_client::e2e::{DeviceKey, SigningKey};
        let (machine, machine_signing, phone) = (
            DeviceKey::generate(),
            SigningKey::generate(),
            DeviceKey::generate(),
        );
        let subject = |kind, name: &str, d: &DeviceKey, s: &SigningKey| Subject {
            kind,
            name: name.into(),
            os: "iOS".into(),
            device: d.public(),
            signing: s.public(),
        };
        let (chain, first) = Chain::start(
            subject(Kind::Device, "box", &machine, &machine_signing),
            &machine_signing,
            None,
            1,
        )
        .unwrap();
        let (chain, _) = chain
            .batch(
                &first.newest,
                vec![Change::Add(subject(
                    Kind::Browser,
                    "Telegram on iPhone",
                    &phone,
                    &SigningKey::generate(),
                ))],
                machine.id(),
                &machine_signing,
                1,
            )
            .unwrap();
        let key = ApprovalKey::from_seed(&[3; 32]).unwrap();
        let act = Act::Resume {
            day: "2026-12-02".into(),
        };
        let approval = key.approve(&act, 4).unwrap();
        let pinned = serde_json::json!({ "remote": "full", "approvalPins": [{ "device": phone.id().to_string(), "fingerprint": key.fingerprint() }] });
        let sessions = home("step-up", Some(&pinned.to_string()));
        assert_eq!(
            accept_step_up(&sessions, "box", 4, &chain, &phone.id(), &act, &approval),
            Ok(())
        );
        assert_eq!(
            accept_step_up(&sessions, "box", 5, &chain, &phone.id(), &act, &approval)
                .unwrap_err()
                .code(),
            "approval_invalid",
            "an old epoch"
        );
        let mut at_steer = pinned.clone();
        at_steer["remote"] = "steer".into();
        let sessions = home("step-up-steer", Some(&at_steer.to_string()));
        assert_eq!(
            accept_step_up(&sessions, "box", 4, &chain, &phone.id(), &act, &approval)
                .unwrap_err()
                .code(),
            "remote_too_low"
        );
        for config in [
            r#"{"remote":"full"}"#,
            r#"{"remote":"full","approvalPins":"everything"}"#,
            "not json",
        ] {
            let sessions = home("step-up-unpinned", Some(config));
            let code = accept_step_up(&sessions, "box", 4, &chain, &phone.id(), &act, &approval)
                .unwrap_err()
                .code();
            assert!(
                code == "approval_not_pinned" || (config == "not json" && code == "remote_too_low"),
                "{config}: {code}"
            );
        }
    }

    /// TG03 (D10): the target counts its delegated starts on disk: 20 a
    /// day, the 21st refused `cap_reached`, a broken count read as the cap,
    /// and a new day counted afresh.
    #[test]
    fn tg03_the_21st_delegated_start_of_a_day_is_refused_and_the_count_is_kept() {
        let sessions = home("starts", None);
        for n in 1..=20 {
            assert_eq!(claim_delegated_start(&sessions, "2026-12-02"), Ok(n));
        }
        assert_eq!(
            claim_delegated_start(&sessions, "2026-12-02")
                .unwrap_err()
                .code(),
            "cap_reached"
        );
        assert_eq!(claim_delegated_start(&sessions, "2026-12-03"), Ok(1));
        std::fs::write(sessions.parent().unwrap().join(STARTS_FILE), "broken").unwrap();
        assert_eq!(
            claim_delegated_start(&sessions, "2026-12-03")
                .unwrap_err()
                .code(),
            "cap_reached"
        );
        assert_eq!(claim_delegated_start(&sessions, "2026-12-04"), Ok(1));
    }

    /// TG02: with no config, each setting's default is what is narrowed.
    #[test]
    fn tg02_lower_from_the_defaults() {
        let sessions = home("defaults", None);
        assert_eq!(
            lower(&sessions, "box", Lowered::Remote, "answer"),
            HostAnswer::Lowered {
                setting: Lowered::Remote,
                value: "answer".into()
            }
        );
        assert!(
            matches!(
                lower(&sessions, "box", Lowered::Steer, "any"),
                HostAnswer::Refused { .. }
            ),
            "attended is the default"
        );
        assert!(
            matches!(
                lower(&sessions, "box", Lowered::Permissions, "deny"),
                HostAnswer::Refused { .. }
            ),
            "off is the default"
        );
        assert_eq!(
            lower(&sessions, "box", Lowered::Permissions, "off"),
            HostAnswer::Lowered {
                setting: Lowered::Permissions,
                value: "off".into()
            }
        );
    }
}
