//! This machine's `remote` setting, read as a browser device's command
//! opens, and the `lower` command (Telegram spec, D10, D11, R-TG-8): a
//! setting narrowed from any device, at every `remote` level, and never
//! widened — only a person at a terminal widens one.

use gruntas_client::host_command::{refusal, HostAnswer};
use gruntas_client::remote::{Lowered, Remote};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The global config beside the `sessions` directory, in gruntas's home.
fn config(sessions: &Path) -> Option<PathBuf> {
    sessions.parent().map(|home| home.join(gruntas_api::home::CONFIG))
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
    config(sessions).and_then(|f| crate::connect::read_config(&f).ok()).map_or(Remote::Off, |raw| level_in(&raw))
}

fn level_in(raw: &Map<String, Value>) -> Remote {
    match named(raw, gruntas_client::remote::KEY) {
        Ok(None) => Remote::default(),
        Ok(Some(s)) => Remote::parse(s).unwrap_or(Remote::Off),
        Err(()) => Remote::Off,
    }
}

/// `setting`'s value in `raw` as this machine acts on it: each one's
/// default when none is named, its narrowest when the value does not read
/// (as `steer::read_key` reads `steer` and `decide`).
fn current(raw: &Map<String, Value>, setting: Lowered) -> String {
    match setting {
        Lowered::Remote => level_in(raw).name().into(),
        Lowered::Steer | Lowered::Decide => match named(raw, setting.key()) {
            Ok(None) => crate::steer::Setting::default(),
            Ok(Some(s)) => crate::steer::Setting::parse(s).unwrap_or(crate::steer::Setting::Children),
            Err(()) => crate::steer::Setting::Children,
        }
        .name()
        .into(),
        // Off, its default (spec, D12), unless a value it knows is named.
        Lowered::Permissions => named(raw, setting.key()).ok().flatten().filter(|v| setting.rank(v).is_some()).unwrap_or("off").into(),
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
    let Some(file) = config(sessions) else { return HostAnswer::refused("host_failed", format!("{host} has no config to write {name} to")) };
    // A config that does not read is not written over: what it holds is
    // read as the narrowest already.
    let mut raw = match crate::connect::read_config(&file) {
        Ok(raw) => raw,
        Err(e) => return HostAnswer::refused("host_failed", format!("{host} could not lower {name}: {e}")),
    };
    let now = current(&raw, setting);
    if !setting.narrows(value, &now) {
        let how = setting.raise_with(value).map_or_else(|| "on a terminal there".to_string(), |c| format!("on {host}, run {c}"));
        return HostAnswer::refused(refusal::WIDEN_ON_TERMINAL, format!("{value} widens {name} on {host}, which is {now}. Only a terminal widens it: {how}."));
    }
    raw.insert(key.into(), Value::String(value.into()));
    match crate::connect::write_config(&file, &raw) {
        Ok(()) => HostAnswer::Lowered { setting, value: value.into() },
        Err(e) => HostAnswer::refused("host_failed", format!("{host} could not lower {name}: writing {}: {e}", file.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh home holding `config`, if any: its `sessions` directory.
    fn home(name: &str, config: Option<&str>) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gruntas-remote-{name}-{}", std::process::id()));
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
        for (n, (config, want)) in [(None, Remote::Steer), (Some(r#"{"other":1}"#), Remote::Steer), (Some(r#"{"remote":null}"#), Remote::Steer), (Some(r#"{"remote":"full"}"#), Remote::Full), (Some(r#"{"remote":"answer"}"#), Remote::Answer), (Some(r#"{"remote":"everything"}"#), Remote::Off), (Some(r#"{"remote":3}"#), Remote::Off), (Some("not json"), Remote::Off)].into_iter().enumerate() {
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
        let sessions = home("lower", Some(r#"{"remote":"full","steer":"any","decide":"attended","permissionPrompts":"allow","rollover":"off","permissions":{"deny":["Bash(rm:*)"],"defaultMode":"plan"}}"#));
        for (setting, value) in [(Lowered::Remote, "answer"), (Lowered::Steer, "attended"), (Lowered::Decide, "children"), (Lowered::Permissions, "deny"), (Lowered::Remote, "answer"), (Lowered::Remote, "off")] {
            assert_eq!(lower(&sessions, "box", setting, value), HostAnswer::Lowered { setting, value: value.into() }, "{setting:?} {value}");
            assert_eq!(read(&sessions)[setting.key()], value);
        }
        assert_eq!(read(&sessions)["rollover"], "off");
        assert_eq!(read(&sessions)["permissions"], serde_json::json!({"deny": ["Bash(rm:*)"], "defaultMode": "plan"}), "Claude Code's permissions object is never written over");
        let before = read(&sessions);
        for (setting, value, raise) in [(Lowered::Remote, "answer", "gruntas remote answer"), (Lowered::Steer, "any", "gruntas config set steer any"), (Lowered::Decide, "attended", "gruntas config set decide attended"), (Lowered::Permissions, "allow", "on a terminal there.")] {
            let HostAnswer::Refused { code, message } = lower(&sessions, "box", setting, value) else { panic!("{setting:?} {value} widened") };
            assert_eq!(code, refusal::WIDEN_ON_TERMINAL);
            assert!(message.ends_with(raise) || message.contains(&format!("on box, run {raise}.")), "{message}");
        }
        assert_eq!(read(&sessions), before, "nothing was written");
    }

    /// TG02: lowerings at once each hold: none undoes another, and the
    /// setting ends no wider than the narrowest asked.
    #[test]
    fn tg02_lowerings_at_once_never_widen_nor_undo_each_other() {
        let sessions = home("race", Some(r#"{"remote":"full","steer":"any"}"#));
        std::thread::scope(|s| {
            for (setting, value) in [(Lowered::Remote, "answer"), (Lowered::Remote, "off"), (Lowered::Steer, "children"), (Lowered::Remote, "steer")] {
                let sessions = &sessions;
                s.spawn(move || lower(sessions, "box", setting, value));
            }
        });
        assert_eq!(read(&sessions), serde_json::json!({"remote": "off", "steer": "children"}));
    }

    /// TG02: a config that does not read is not written over.
    #[test]
    fn tg02_lower_leaves_a_broken_config_alone() {
        let sessions = home("broken", Some("not json"));
        assert!(matches!(lower(&sessions, "box", Lowered::Remote, "off"), HostAnswer::Refused { code, .. } if code == "host_failed"));
        assert_eq!(std::fs::read(config(&sessions).unwrap()).unwrap(), b"not json");
    }

    /// TG02: with no config, each setting's default is what is narrowed.
    #[test]
    fn tg02_lower_from_the_defaults() {
        let sessions = home("defaults", None);
        assert_eq!(lower(&sessions, "box", Lowered::Remote, "answer"), HostAnswer::Lowered { setting: Lowered::Remote, value: "answer".into() });
        assert!(matches!(lower(&sessions, "box", Lowered::Steer, "any"), HostAnswer::Refused { .. }), "attended is the default");
        assert!(matches!(lower(&sessions, "box", Lowered::Permissions, "deny"), HostAnswer::Refused { .. }), "off is the default");
        assert_eq!(lower(&sessions, "box", Lowered::Permissions, "off"), HostAnswer::Lowered { setting: Lowered::Permissions, value: "off".into() });
    }
}
