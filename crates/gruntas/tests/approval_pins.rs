//! TG03 (Telegram spec, D10, R-TG-9): `gruntas remote full` on a terminal
//! lists the person's browser devices with the approval keys they
//! published, pins the ones picked, and sets remote full after a yes;
//! nothing changes on a no, and off a terminal it is refused.

#[cfg(all(feature = "harness", unix))]
#[allow(dead_code)]
#[path = "common/device_list.rs"]
mod device_list;
#[cfg(all(feature = "harness", unix))]
#[path = "common/pty.rs"]
mod pty;

#[cfg(all(feature = "harness", unix))]
mod tg03 {
    use super::device_list::{self, People};
    use super::pty::Pty;
    use gruntas_client::approval::{ApprovalKey, ApprovalKeys, grouped, publish};
    use gruntas_client::assistant::{RecordKind, RecordStore, seal_record};
    use gruntas_client::e2e::{DeviceKey, SigningKey};
    use gruntas_client::keystore::Keystore;
    use gruntas_client::user_key::UserKeys;
    use serde_json::{Value, json};
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    const TOKEN: &str = "krowk_sk_approval_pins";
    const WAIT: Duration = Duration::from_secs(30);

    struct World {
        _registry: gruntas_devregistry::Running,
        api: String,
        home: PathBuf,
        phone: String,
        fingerprint: String,
    }

    /// A laptop on the list, a phone paired as a browser that published its
    /// approval key, and a desktop browser that published none.
    fn world(name: &str) -> World {
        let registry = gruntas_devregistry::start(
            std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
            gruntas_devregistry::Config::default(),
        )
        .unwrap();
        let api = format!("{}/v1", registry.url());
        let home = std::env::temp_dir().join(format!("gruntas-tg03-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let ks = Keystore::new(&home.join(".gruntas"));
        ks.device_key().unwrap();
        let mut people = People::default();
        people.enlist(&ks, "laptop");
        people.publish(&api, TOKEN);
        let (phone, phone_signing) = (DeviceKey::generate(), SigningKey::generate());
        people.enlist_browser("Telegram on iPhone", phone.public(), phone_signing.public());
        let desk = DeviceKey::generate();
        people.enlist_browser(
            "Chrome on macOS",
            desk.public(),
            SigningKey::generate().public(),
        );
        people.publish(&api, TOKEN);
        let laptop = people.client(&api, TOKEN, 0);
        let person = laptop.user_id().unwrap();
        let key = ApprovalKey::from_seed(&[7; 32]).unwrap();
        let record = ApprovalKeys::default().with(
            publish(&person, &phone.id(), &phone_signing, &key).unwrap(),
            people.chain(),
        );
        let keys = UserKeys::new(people.user().clone(), []).unwrap();
        // Written by the phone itself, as its Mini App does.
        let sealed = seal_record(
            &record,
            &person,
            1,
            &phone.id(),
            &phone_signing,
            &keys,
            people.chain().generation(),
        )
        .unwrap();
        gruntas_harness::sync::records::Registry(&laptop)
            .put(RecordKind::ApprovalKeys, &sealed, 1, 0)
            .unwrap();
        World {
            _registry: registry,
            api,
            home,
            phone: phone.id().to_string(),
            fingerprint: key.fingerprint(),
        }
    }

    impl World {
        fn gruntas(&self, args: &[&str]) -> Command {
            let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
            c.args(args)
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", &self.home)
                .env("GRUNTAS_NO_UPDATE_CHECK", "1")
                .env("GRUNTAS_API_URL", &self.api)
                .env("GRUNTAS_TOKEN", device_list::key(TOKEN, "laptop"))
                .current_dir(&self.home)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            c
        }

        fn config(&self) -> Option<Value> {
            std::fs::read(self.home.join(".gruntas/config.json"))
                .ok()
                .map(|b| serde_json::from_slice(&b).unwrap())
        }
    }

    #[test]
    fn tg03_remote_full_lists_the_approval_keys_pins_on_a_yes_and_refuses_off_a_terminal() {
        let w = world("pins");
        let out = w.gruntas(&["remote", "full"]).output().unwrap();
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("terminal"),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(w.config(), None, "nothing written off a terminal");

        // Picked, then a no: nothing pinned, nothing set.
        let mut t = Pty::spawn(w.gruntas(&["remote", "full"]), 160, 50);
        assert!(
            t.wait_for("Pin which approval keys?", WAIT).is_some(),
            "{:?}",
            t.text()
        );
        assert!(
            t.text().contains(&format!(
                "1. Telegram on iPhone — approval key {}",
                grouped(&w.fingerprint)
            )),
            "{:?}",
            t.text()
        );
        assert!(
            t.text()
                .contains("Chrome on macOS — no approval key published yet"),
            "{:?}",
            t.text()
        );
        t.write(b"1\r");
        assert!(
            t.wait_for("Set remote to full? [y/N]", WAIT).is_some(),
            "{:?}",
            t.text()
        );
        assert!(t.text().contains("1 newly pinned"), "{:?}", t.text());
        t.write(b"n\r");
        assert!(t.wait(WAIT).is_some_and(|s| !s.success()), "{:?}", t.text());
        assert_eq!(w.config(), None, "a no changes nothing");

        // A number that names no key changes nothing either.
        let mut t = Pty::spawn(w.gruntas(&["remote", "full"]), 160, 50);
        assert!(
            t.wait_for("Pin which approval keys?", WAIT).is_some(),
            "{:?}",
            t.text()
        );
        t.write(b"2\r");
        assert!(t.wait(WAIT).is_some_and(|s| !s.success()), "{:?}", t.text());
        assert_eq!(w.config(), None);

        let mut t = Pty::spawn(w.gruntas(&["remote", "full"]), 160, 50);
        assert!(
            t.wait_for("Pin which approval keys?", WAIT).is_some(),
            "{:?}",
            t.text()
        );
        t.write(b"1\r");
        assert!(
            t.wait_for("Set remote to full? [y/N]", WAIT).is_some(),
            "{:?}",
            t.text()
        );
        t.write(b"y\r");
        assert!(t.wait(WAIT).is_some_and(|s| s.success()), "{:?}", t.text());
        assert_eq!(
            w.config(),
            Some(
                json!({ "remote": "full", "approvalPins": [{ "device": w.phone, "fingerprint": w.fingerprint }] })
            )
        );
    }
}
