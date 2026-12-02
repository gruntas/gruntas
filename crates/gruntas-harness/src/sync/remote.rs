//! This machine's `remote` setting, read as a browser device's command
//! opens, and the `lower` command (Telegram spec, D10, D11, R-TG-8): a
//! setting narrowed from any device, at every `remote` level, and never
//! widened — only a person at a terminal widens one.

use gruntas_client::host_command::{refusal, HostAnswer};
use gruntas_client::remote::{Lowered, Remote};
use std::path::{Path, PathBuf};

/// The global config beside the `sessions` directory, in gruntas's home.
fn config(sessions: &Path) -> Option<PathBuf> {
    sessions.parent().map(|home| home.join(gruntas_api::home::CONFIG))
}

/// What the global config names for `key`: `Ok(None)` when the file or
/// the key is not there, `Err` when the file or the value does not read.
fn named(sessions: &Path, key: &str) -> Result<Option<String>, ()> {
    let Some(file) = config(sessions) else { return Ok(None) };
    let raw = match std::fs::read(&file) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let v: serde_json::Value = serde_json::from_slice(&raw).map_err(|_| ())?;
    match v.get(key).filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(v) => v.as_str().map(|s| Some(s.to_string())).ok_or(()),
    }
}

/// This machine's `remote` setting: `steer` when none is named; `off`, the
/// narrowest, when the file or the value does not read, so a broken
/// config never widens what a browser may do.
pub fn level(sessions: &Path) -> Remote {
    match named(sessions, gruntas_client::remote::KEY) {
        Ok(None) => Remote::default(),
        Ok(Some(s)) => Remote::parse(&s).unwrap_or(Remote::Off),
        Err(()) => Remote::Off,
    }
}

/// `setting`'s value as this machine acts on it.
fn current(sessions: &Path, setting: Lowered) -> String {
    match setting {
        Lowered::Remote => level(sessions).name().into(),
        Lowered::Steer | Lowered::Decide => crate::steer::read_key(sessions, setting.key()).name().into(),
        // Off unless the config names a value it knows (spec, D12).
        Lowered::Permissions => named(sessions, setting.key()).ok().flatten().filter(|v| setting.rank(v).is_some()).unwrap_or_else(|| "off".into()),
    }
}

/// The `lower` command on `host`: `setting` set to `value` in the global
/// config when it is no wider than the current value, answered `lowered`
/// with it; refused `widen_on_terminal` otherwise.
pub(crate) fn lower(sessions: &Path, host: &str, setting: Lowered, value: &str) -> HostAnswer {
    let key = setting.key();
    let now = current(sessions, setting);
    if !setting.narrows(value, &now) {
        return HostAnswer::refused(refusal::WIDEN_ON_TERMINAL, format!("{value} widens {key} on {host}, which is {now}. Only a terminal widens it: on {host}, run {}.", setting.raise_with(value)));
    }
    let Some(file) = config(sessions) else { return HostAnswer::refused("host_failed", format!("{host} has no config to write {key} to")) };
    let written = crate::connect::read_config(&file).and_then(|mut raw| {
        raw.insert(key.into(), serde_json::Value::String(value.into()));
        crate::connect::write_config(&file, &raw).map_err(|e| format!("writing {}: {e}", file.display()))
    });
    match written {
        Ok(()) => HostAnswer::Lowered { setting, value: value.into() },
        Err(e) => HostAnswer::refused("host_failed", format!("{host} could not lower {key}: {e}")),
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
        let sessions = home("lower", Some(r#"{"remote":"full","steer":"any","decide":"attended","permissions":"allow","rollover":"off"}"#));
        for (setting, value) in [(Lowered::Remote, "answer"), (Lowered::Steer, "attended"), (Lowered::Decide, "children"), (Lowered::Permissions, "deny"), (Lowered::Remote, "answer"), (Lowered::Remote, "off")] {
            assert_eq!(lower(&sessions, "box", setting, value), HostAnswer::Lowered { setting, value: value.into() }, "{setting:?} {value}");
            assert_eq!(read(&sessions)[setting.key()], value);
        }
        assert_eq!(read(&sessions)["rollover"], "off");
        let before = read(&sessions);
        for (setting, value, raise) in [(Lowered::Remote, "answer", "gruntas remote answer"), (Lowered::Steer, "any", "gruntas config set steer any"), (Lowered::Decide, "attended", "gruntas config set decide attended"), (Lowered::Permissions, "allow", "gruntas config set permissions allow")] {
            let HostAnswer::Refused { code, message } = lower(&sessions, "box", setting, value) else { panic!("{setting:?} {value} widened") };
            assert_eq!(code, refusal::WIDEN_ON_TERMINAL);
            assert!(message.contains(&format!("on box, run {raise}.")), "{message}");
        }
        assert_eq!(read(&sessions), before, "nothing was written");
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
