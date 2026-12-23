//! TG08 (Telegram spec, D6, R-TG-4): `gruntas telegram` on a terminal, with
//! a phone already paired from Telegram. It warns about that phone before
//! the code, shows the QR's link (the pairing session's id, never the code)
//! and the code; a phone — played here by the test, over the Mini App's
//! routes under the session's id — types the code; the terminal asks D6's
//! two questions, pins the approval key the phone published on the second
//! yes, and offers the older phone for removal. Off a terminal it refuses.

#[cfg(all(feature = "harness", unix))]
#[allow(dead_code)]
#[path = "common/device_list.rs"]
mod device_list;
#[cfg(all(feature = "harness", unix))]
#[path = "common/pty.rs"]
mod pty;

#[cfg(all(feature = "harness", unix))]
mod tg08 {
    use super::device_list::{self, People};
    use super::pty::Pty;
    use gruntas_client::approval::{ApprovalKey, publish};
    use gruntas_client::device_chain::{Chain, Kind, SignedEntry};
    use gruntas_client::e2e::{self, DeviceId, DeviceKey, SigningKey};
    use gruntas_client::keystore::Keystore;
    use gruntas_client::pairing::{Binding, NewDevice, PairB, PairingCode, PeerKind};
    use serde_json::{Value, json};
    use std::io::{Read, Write};
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const TOKEN: &str = "krowk_sk_telegram_pairing";
    const WAIT: Duration = Duration::from_secs(60);

    struct World {
        _registry: gruntas_devregistry::Running,
        addr: String,
        api: String,
        home: PathBuf,
        old: String,
        old_signing: SigningKey,
        people: People,
    }

    /// A laptop on the list, and a phone paired from Telegram before.
    fn world(name: &str) -> World {
        let registry = gruntas_devregistry::start(
            std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
            gruntas_devregistry::Config::default(),
        )
        .unwrap();
        let api = format!("{}/v1", registry.url());
        let addr = registry.url().trim_start_matches("http://").to_string();
        let home = std::env::temp_dir().join(format!("gruntas-tg08-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let ks = Keystore::new(&home.join(".gruntas"));
        ks.device_key().unwrap();
        let mut people = People::default();
        people.enlist(&ks, "laptop");
        people.publish(&api, TOKEN);
        let (old, old_signing) = (DeviceKey::generate(), SigningKey::generate());
        people.enlist_browser("Telegram on iPhone", old.public(), old_signing.public());
        people.publish(&api, TOKEN);
        World {
            _registry: registry,
            addr,
            api,
            home,
            old: old.id().to_string(),
            old_signing,
            people,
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

        /// The approval keys this machine pinned at a browser's pairing (D9).
        fn approver_pins(&self) -> Vec<gruntas_client::add_machine::Pin> {
            gruntas_client::add_machine::Pin::read(
                self.config()
                    .as_ref()
                    .and_then(|c| c.get(gruntas_client::add_machine::SIGNED_PINS_KEY)),
            )
        }

        /// One request to the stand-in registry, as the Mini App makes it: no key, no cookie.
        fn http(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
            let mut s = std::net::TcpStream::connect(&self.addr).unwrap();
            let body = body.map(|b| b.to_string()).unwrap_or_default();
            write!(s, "{method} {path} HTTP/1.1\r\nHost: api.gruntas.localhost\r\nOrigin: https://keys.gruntas.localhost\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            let status = out[9..12].parse().unwrap();
            let json = out
                .split_once("\r\n\r\n")
                .and_then(|(_, b)| serde_json::from_str(b).ok())
                .unwrap_or(Value::Null);
            (status, json)
        }

        /// The consents to going through Telegram the stand-in recorded.
        fn consents(&self) -> Vec<Value> {
            let (status, seen) = self.http("GET", "/_telegram_consent", None);
            assert_eq!(status, 200, "{seen}");
            seen["telegram_consents"].as_array().unwrap().clone()
        }

        /// The laptop's id on the list.
        fn laptop(&self) -> String {
            self.people.chain().devices()[0].id().to_string()
        }

        fn listed(&self) -> Vec<(String, String, Kind)> {
            let list = gruntas_api::Client::new(&self.api, &device_list::key(TOKEN, "laptop"))
                .device_list_all()
                .unwrap();
            let entries: Vec<SignedEntry> = list
                .entries
                .iter()
                .map(|e| {
                    SignedEntry::from_parts(
                        e2e::unhex(&e.entry).unwrap(),
                        &e2e::unhex(&e.signatures).unwrap(),
                    )
                    .unwrap()
                })
                .collect();
            Chain::verify(&entries, None)
                .unwrap()
                .devices()
                .iter()
                .map(|d| (d.id().to_string(), d.name.clone(), d.kind))
                .collect()
        }
    }

    /// The phone: the Mini App's side of the pairing over its routes, then
    /// its approval key, published as the Mini App publishes it. With
    /// `approval`, its pairing carries that approval key's fingerprint, as a
    /// Mini App holding one would. None when the laptop ended the pairing.
    fn phone(
        w: &World,
        session: &str,
        code: &str,
        approval: Option<[u8; 16]>,
    ) -> Option<(String, String)> {
        let path = format!("/v1/telegram/pairing/{session}");
        let (status, served) = w.http("GET", &path, None);
        assert_eq!(status, 200, "{served}");
        let person = served["user_id"].as_str().unwrap().to_string();
        let a_device = DeviceId::parse(served["initiator_device"]["id"].as_str().unwrap()).unwrap();
        let (device, signing) = (DeviceKey::generate(), SigningKey::generate());
        // Named apart from the phone already listed, as the Mini App names itself.
        assert_eq!(served["names_taken"], json!(["Telegram on iPhone"]));
        let me = NewDevice {
            kind: Kind::Browser,
            device: device.public(),
            signing: signing.public(),
            name: "Telegram on iPhone 2".into(),
            os: "iOS".into(),
        };
        let binding = Binding {
            kind: PeerKind::SamePersonDevice,
            user_id: person.clone(),
            a_device,
            b_device: device.id(),
            b_kind: Kind::Browser,
        };
        let (b, hello) = match approval {
            Some(fp) => {
                PairB::start_with_approval(binding, PairingCode::parse(code).unwrap(), me, fp)
                    .unwrap()
            }
            None => PairB::start(binding, PairingCode::parse(code).unwrap(), me).unwrap(),
        };
        let put = |step: &str, field: &str, bytes: &[u8]| {
            let (status, body) = w.http(
                "POST",
                &format!("{path}/{step}"),
                Some(json!({ "pairing": { field: e2e::hex(bytes) } })),
            );
            assert_eq!(status, 200, "{step}: {body}");
        };
        let field = |name: &str| {
            let deadline = Instant::now() + WAIT;
            loop {
                let (status, p) = w.http("GET", &path, None);
                if let Some(h) = p[name].as_str() {
                    return Some(e2e::unhex(h).unwrap());
                }
                if status != 200 || p["state"] == "dead" {
                    return None;
                }
                assert!(Instant::now() < deadline, "no {name}: {p}");
                std::thread::sleep(Duration::from_millis(200));
            }
        };
        put("join", "joiner_message", &hello);
        let (await_reply, confirm) = b.receive_spake(&field("initiator_message")?).unwrap();
        put("confirmation", "joiner_confirmation", &confirm);
        let received = await_reply.receive_reply(&field("sealed_reply")?).unwrap();
        let (_, ack) = received.acknowledge();
        put("acknowledgement", "joiner_ack", &ack);
        let key = ApprovalKey::from_seed(&[9; 32]).unwrap();
        let published = publish(&person, &device.id(), &signing, &key).unwrap();
        put(
            "approval_key",
            "approval_key",
            serde_json::to_string(&published).unwrap().as_bytes(),
        );
        Some((device.id().to_string(), key.fingerprint()))
    }

    /// The stand-in holds one consent, given and not withdrawn, in the
    /// wording's version, by the laptop.
    fn given_by_the_laptop(w: &World) {
        let consents = w.consents();
        assert_eq!(consents.len(), 1, "{consents:?}");
        assert_eq!(
            (
                consents[0]["version"].as_str(),
                consents[0]["device"].as_str(),
                &consents[0]["withdrawn_at"]
            ),
            (
                Some("telegram-transfer/2026-12-20"),
                Some(w.laptop().as_str()),
                &Value::Null
            ),
            "{consents:?}"
        );
        assert!(
            consents[0]["given_at"]
                .as_str()
                .is_some_and(|t| t.parse::<jiff::Timestamp>().is_ok()),
            "{consents:?}"
        );
    }

    #[test]
    fn tg08_telegram_asks_consent_shows_the_qr_and_code_warns_asks_twice_pins_and_offers_the_old_phone_for_removal()
     {
        let w = world("pair");
        // Off a terminal, refused, and nothing opened.
        let out = w.gruntas(&["telegram"]).output().unwrap();
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("terminal"),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );

        // A no to going through Telegram pairs nothing, and shows no code.
        let mut no = Pty::spawn(w.gruntas(&["telegram"]), 200, 80);
        assert!(
            no.wait_for(
                "Send rings and the chat through Telegram on that basis? [y/N]",
                WAIT
            )
            .is_some(),
            "{:?}",
            no.text()
        );
        assert!(
            no.text().contains("Telegram Messenger Inc.")
                && no.text().contains("No EU adequacy decision covers it"),
            "the transfer and its risk said first: {:?}",
            no.text()
        );
        no.write(b"\r");
        assert!(
            no.wait(WAIT).is_some_and(|s| s.success()),
            "{:?}",
            no.text()
        );
        assert!(
            no.text().contains("Nothing was paired.")
                && !no.text().contains("Code: ")
                && !no.text().contains("startapp="),
            "{:?}",
            no.text()
        );
        // Nothing sent: no consent recorded.
        assert_eq!(w.consents(), Vec::<Value>::new());
        // The no declines the phone offer: `gruntas status` never shows it
        // again (the Direction spec, D17).
        let home = w.home.to_string_lossy().into_owned();
        let daemon = gruntas_harness::daemon::dir(&|k| {
            if k == "HOME" {
                home.clone()
            } else {
                String::new()
            }
        })
        .unwrap();
        let held: Value = serde_json::from_slice(
            &std::fs::read(daemon.join(gruntas_harness::sync::questions::FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(held["declined"], true, "{held}");

        let mut t = Pty::spawn(w.gruntas(&["telegram"]), 200, 80);
        assert!(
            t.wait_for(
                "Send rings and the chat through Telegram on that basis? [y/N]",
                WAIT
            )
            .is_some(),
            "{:?}",
            t.text()
        );
        t.write(b"y\r");
        assert!(t.wait_for("Code: ", WAIT).is_some(), "{:?}", t.text());
        // The yes recorded before the QR.
        given_by_the_laptop(&w);
        std::thread::sleep(Duration::from_millis(300));
        let text = t.text();
        assert!(
            text.contains("'Telegram on iPhone' has been paired since "),
            "{text}"
        );
        assert!(
            text.contains(
                "A page that asks you to pair again without your doing anything may be fake."
            ),
            "{text}"
        );
        assert!(
            text.find("has been paired since").unwrap() < text.find("Code: ").unwrap(),
            "the warning comes before the code"
        );
        assert!(text.contains('▀') || text.contains('▄'), "a QR: {text}");
        let session = text
            .split("https://t.me/gruntas_bot?startapp=")
            .nth(1)
            .unwrap()[..32]
            .to_string();
        assert!(session.bytes().all(|b| b.is_ascii_hexdigit()), "{session}");
        let code = text
            .split("Code: ")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_string();
        let link_line = text.lines().find(|l| l.contains("startapp=")).unwrap();
        assert!(
            !link_line.contains(&code) && !link_line.contains(&code.replace('-', "")),
            "the code is never in the link: {link_line}"
        );

        let phone = std::thread::scope(|s| {
            let paired = s.spawn(|| phone(&w, &session, &code, None));
            assert!(
                t.wait_for("Add the client \"Telegram on iPhone 2\" (iOS)? [y/n]", WAIT)
                    .is_some(),
                "{:?}",
                t.text()
            );
            // B11 (advisor M1): a pairing that carried no approval key is
            // granted no approvals, and the question says none.
            assert!(!t.text().contains("approve new machines"), "{:?}", t.text());
            // Only a yes adds it: Enter alone is no answer (B13).
            t.write(b"y\r");
            assert!(
                t.wait_for(
                    "Let this phone do everything on this machine, approvals included? [y/N]",
                    WAIT
                )
                .is_some(),
                "{:?}",
                t.text()
            );
            t.write(b"y\r");
            paired.join().unwrap().expect("the laptop's reply")
        });
        assert!(
            t.wait_for("Remove 'Telegram on iPhone' (paired ", WAIT)
                .is_some(),
            "{:?}",
            t.text()
        );
        t.write(b"\r");
        assert!(t.wait(WAIT).is_some_and(|s| s.success()), "{:?}", t.text());
        assert!(t.text().contains("is pinned"), "{:?}", t.text());

        // The pin on the second yes, of the key the new phone signed.
        let (device, fingerprint) = phone;
        assert_eq!(
            w.config(),
            Some(
                json!({ "remote": "full", "approvalPins": [{ "device": device, "fingerprint": fingerprint }] })
            )
        );
        // The new phone listed, the old one removed.
        let listed = w.listed();
        assert!(
            listed.iter().any(|(id, name, kind)| *id == device
                && name == "Telegram on iPhone 2"
                && *kind == Kind::Browser),
            "{listed:?}"
        );
        assert!(!listed.iter().any(|(id, ..)| *id == w.old), "{listed:?}");
        // The session works once: the pairing it routed is over.
        assert_ne!(
            w.http(
                "POST",
                &format!("/v1/telegram/pairing/{session}/join"),
                Some(json!({ "pairing": { "joiner_message": "00" } }))
            )
            .0,
            200
        );
        // The old phone removed, the new one paired: the consent stands.
        given_by_the_laptop(&w);
    }

    /// B11 (advisor M1): a Mini App whose pairing carries an approval key is
    /// pinned on the yes, so the line before the question says it can
    /// approve new machines added by a link: a yes pins that key, a no pins
    /// nothing and adds nothing.
    #[test]
    fn b11_a_mini_app_carrying_an_approval_key_is_told_it_can_approve() {
        const ASKED: &str = "Add the client \"Telegram on iPhone 2\" (iOS)? [y/n]";
        const GRANTS: &str = "This one can also approve new machines you add by a link.";
        let w = world("approver");
        let before = w.listed();
        for yes in [false, true] {
            let mut t = Pty::spawn(w.gruntas(&["telegram"]), 200, 80);
            assert!(
                t.wait_for(
                    "Send rings and the chat through Telegram on that basis? [y/N]",
                    WAIT
                )
                .is_some(),
                "{:?}",
                t.text()
            );
            t.write(b"y\r");
            assert!(t.wait_for("Code: ", WAIT).is_some(), "{:?}", t.text());
            std::thread::sleep(Duration::from_millis(300));
            let text = t.text();
            let session = text
                .split("https://t.me/gruntas_bot?startapp=")
                .nth(1)
                .unwrap()[..32]
                .to_string();
            let code = text
                .split("Code: ")
                .nth(1)
                .unwrap()
                .split_whitespace()
                .next()
                .unwrap()
                .to_string();
            let phone = std::thread::scope(|s| {
                let paired = s.spawn(|| phone(&w, &session, &code, Some([0x5A; 16])));
                assert!(t.wait_for(ASKED, WAIT).is_some(), "{:?}", t.text());
                let text = t.text();
                let said = text
                    .find(GRANTS)
                    .unwrap_or_else(|| panic!("the question says what the yes grants: {text}"));
                assert!(
                    said < text.rfind(ASKED).unwrap(),
                    "said before the question: {text}"
                );
                if !yes {
                    t.write(b"n\r");
                    return paired.join().unwrap();
                }
                t.write(b"y\r");
                assert!(
                    t.wait_for(
                        "Let this phone do everything on this machine, approvals included? [y/N]",
                        WAIT
                    )
                    .is_some(),
                    "{:?}",
                    t.text()
                );
                t.write(b"y\r");
                paired.join().unwrap()
            });
            if !yes {
                assert!(t.wait(WAIT).is_some_and(|s| !s.success()), "{:?}", t.text());
                assert!(phone.is_none(), "a no sends the phone no reply");
                assert_eq!(w.approver_pins(), Vec::new(), "a no pins nothing");
                assert_eq!(w.listed(), before, "a no adds nothing");
                continue;
            }
            assert!(
                t.wait_for("Remove 'Telegram on iPhone' (paired ", WAIT)
                    .is_some(),
                "{:?}",
                t.text()
            );
            t.write(b"\r");
            assert!(t.wait(WAIT).is_some_and(|s| s.success()), "{:?}", t.text());
            // The yes pinned the key the pairing carried, for the new phone.
            let (device, _) = phone.expect("the laptop's reply");
            let pins = w.approver_pins();
            assert_eq!(
                pins.iter()
                    .map(|p| (p.device.as_str(), p.fingerprint.as_str()))
                    .collect::<Vec<_>>(),
                [(device.as_str(), "5a".repeat(16).as_str())],
                "{pins:?}"
            );
        }
    }

    /// A registry that couldn't record the yes: why, nothing paired, no
    /// code shown, and a failure.
    #[test]
    fn tg08_a_yes_the_registry_does_not_record_pairs_nothing() {
        let w = world("unrecorded");
        let before = w.listed();
        assert_eq!(
            w.http(
                "PUT",
                "/_telegram_consent/outage",
                Some(json!({ "gone": true }))
            )
            .0,
            204
        );
        let mut t = Pty::spawn(w.gruntas(&["telegram"]), 200, 80);
        assert!(
            t.wait_for(
                "Send rings and the chat through Telegram on that basis? [y/N]",
                WAIT
            )
            .is_some(),
            "{:?}",
            t.text()
        );
        t.write(b"y\r");
        assert!(t.wait(WAIT).is_some_and(|s| !s.success()), "{:?}", t.text());
        let text = t.text();
        assert!(text.contains("yes to going through Telegram wasn't recorded: your registry doesn't record it yet. Nothing was paired."), "{text}");
        // No QR, no link, no pairing code, and no error code (CLI language D2).
        assert!(
            !text.contains('▀')
                && !text.contains('▄')
                && !text.contains("startapp=")
                && !text.contains("Code: "),
            "{text}"
        );
        assert_eq!(w.consents(), Vec::<Value>::new());
        assert_eq!(w.listed(), before, "the list unchanged");
    }

    /// A registry that knows only an earlier wording: it says the registry
    /// has to update, not gruntas, and pairs nothing.
    #[test]
    fn tg08_a_registry_that_knows_only_an_earlier_wording_pairs_nothing() {
        let w = world("older-wording");
        let before = w.listed();
        assert_eq!(
            w.http(
                "PUT",
                "/_telegram_consent/outage",
                Some(json!({ "first_only": true }))
            )
            .0,
            204
        );
        let mut t = Pty::spawn(w.gruntas(&["telegram"]), 200, 80);
        assert!(
            t.wait_for(
                "Send rings and the chat through Telegram on that basis? [y/N]",
                WAIT
            )
            .is_some(),
            "{:?}",
            t.text()
        );
        t.write(b"y\r");
        assert!(t.wait(WAIT).is_some_and(|s| !s.success()), "{:?}", t.text());
        let text = t.text();
        assert!(text.contains("yes to going through Telegram wasn't recorded: your registry doesn't know this wording of it yet, so try again once it updates. Nothing was paired."), "{text}");
        assert!(!text.contains("update gruntas"), "{text}");
        assert_eq!(w.consents(), Vec::<Value>::new());
        assert_eq!(w.listed(), before, "the list unchanged");
    }

    /// The stand-in mirrors the registry's contract: a Telegram account is
    /// bound only on consent given and not withdrawn (409
    /// `telegram_consent_required`); consent is given by a machine (a
    /// browser is 403) in a wording it knows (422); taking the last
    /// Telegram device off the list withdraws it and keeps the record.
    #[test]
    fn tg08_a_telegram_account_is_bound_only_on_consent() {
        let w = world("bound");
        let laptop = w.people.client(&w.api, TOKEN, 0);
        let session = "1f".repeat(16);
        laptop.open_telegram_pairing(&session, &[]).unwrap();
        let join = format!("/v1/telegram/pairing/{session}/join");
        let hello = json!({ "pairing": { "joiner_message": "00" } });
        let (status, body) = w.http("POST", &join, Some(hello.clone()));
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (409, Some("telegram_consent_required")),
            "{body}"
        );
        assert!(
            body["error"]["message"].as_str().unwrap().contains(
                "run `gruntas telegram` on one of your machines (gruntas 2026.12.25 or later)"
            ),
            "{body}"
        );

        // A wording it doesn't know, and a browser device: refused, nothing recorded.
        let e = laptop
            .telegram_consent("telegram-transfer/2020-01-01")
            .unwrap_err();
        assert_eq!(
            (e.status, e.code()),
            (422, "telegram_consent_version".to_string()),
            "{e:?}"
        );
        let phone = gruntas_api::Client::new(&w.api, &device_list::key(TOKEN, "phone")).signed_by(
            e2e::DeviceSigner::new(
                DeviceId::parse(&w.old).unwrap(),
                SigningKey::from_secret(&*w.old_signing.secret_bytes()).unwrap(),
            )
            .shared(),
        );
        phone.claim_key_device().unwrap();
        let e = phone
            .telegram_consent("telegram-transfer/2026-12-14")
            .unwrap_err();
        assert_eq!(e.status, 403, "{e:?}");
        assert_eq!(w.consents(), Vec::<Value>::new());

        // Given by the laptop in the first wording, as an older gruntas does: recorded, and the account binds.
        let given = laptop
            .telegram_consent("telegram-transfer/2026-12-14")
            .unwrap();
        assert_eq!(
            (given.version.as_str(), given.device.as_str()),
            ("telegram-transfer/2026-12-14", w.laptop().as_str()),
            "{given:?}"
        );
        assert!(
            given.given_at.parse::<jiff::Timestamp>().is_ok(),
            "{given:?}"
        );
        let (status, body) = w.http("POST", &join, Some(hello));
        assert_eq!(status, 200, "{body}");
        laptop.end_pairing().unwrap();

        // The only Telegram device taken off the list: withdrawn, kept.
        let mut rm = Pty::spawn(
            w.gruntas(&["devices", "remove", "Telegram on iPhone"]),
            200,
            80,
        );
        assert!(rm.wait_for("Remove?", WAIT).is_some(), "{:?}", rm.text());
        rm.write(b"y\r");
        assert!(
            rm.wait(WAIT).is_some_and(|s| s.success()),
            "{:?}",
            rm.text()
        );
        let consents = w.consents();
        assert_eq!(consents.len(), 1, "{consents:?}");
        assert!(
            consents[0]["withdrawn_at"].as_str().is_some()
                && consents[0]["given_at"].as_str().is_some(),
            "{consents:?}"
        );
        // A new pairing's join is refused again, until consent is given again.
        let again = "2e".repeat(16);
        laptop.open_telegram_pairing(&again, &[]).unwrap();
        let (status, body) = w.http(
            "POST",
            &format!("/v1/telegram/pairing/{again}/join"),
            Some(json!({ "pairing": { "joiner_message": "00" } })),
        );
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (409, Some("telegram_consent_required")),
            "{body}"
        );
        laptop
            .telegram_consent("telegram-transfer/2026-12-20")
            .unwrap();
        assert_eq!(
            w.consents()[0]["withdrawn_at"],
            Value::Null,
            "given again clears the withdrawal"
        );
    }
}
