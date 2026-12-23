//! Way A's enrolment (D15, R-ONB-26) against the stand-in registry: two
//! homes enrol over a pipe pair — the new machine as the built `gruntas
//! enrol --stdio`, the listed one as gruntas-client's `enrol::host` — and
//! the new machine ends listed, keyed and signed in, with no API key or
//! user key on the pipe; and the stand-in refuses every approval or
//! collection of a sign-in but the one D15 allows, so a registry that
//! takes them as it does cannot be used to hand a key to anyone else.

#![cfg(all(feature = "harness", unix))]

use gruntas_api::Client;
use gruntas_client::device_chain::{Chain, Change, Kind, SignedEntry, Subject};
use gruntas_client::e2e::{self, DeviceKey, DeviceSigner, SigningKey};
use gruntas_client::enrol::{self, HostSide};
use gruntas_client::keystore::Keystore;
use gruntas_client::recovery::RecoveryKit;
use gruntas_client::user_key::UserKeys;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

/// One person's machines: keys of one person, one workspace (`person_for`).
const LAPTOP: &str = "krowk_sk_enrol#laptop";
const BROWSER: &str = "krowk_sk_enrol#browser";

fn root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("gruntas-enrol-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    // Each home has declined the server: enrol ends in setup's server step,
    // which would otherwise install one with this machine's own service
    // manager, whose agent is the account's (it booted out the developer's
    // own server, A22), and start a server outside the test's reach.
    for d in ["laptop", "desktop"] {
        std::fs::create_dir_all(root.join(d).join(".gruntas")).unwrap();
        std::fs::write(
            root.join(d).join(".gruntas/config.json"),
            r#"{"server":{"declined":true}}"#,
        )
        .unwrap();
    }
    root.canonicalize().unwrap()
}

fn now() -> u64 {
    jiff::Timestamp::now().as_second() as u64
}

fn gruntas(home: &Path, api: &str, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
    c.args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("GRUNTAS_NO_UPDATE_CHECK", "1")
        .env("GRUNTAS_API_URL", api)
        .env("GRUNTAS_DEVICE_NAME", home.file_name().unwrap())
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

fn keys(home: &Path) -> Keystore {
    Keystore::new(&home.join(".gruntas"))
}

fn signed(api: &str, token: &str, device: &DeviceKey, signing: SigningKey) -> Client {
    Client::new(api, token).signed_by(DeviceSigner::new(device.id(), signing).shared())
}

/// The laptop as `sync init` sets a device up: seq 0 with a recovery kit.
fn set_up(home: &Path, api: &str) -> UserKeys {
    let store = keys(home);
    let device = store.device_key().unwrap();
    let signing = store.signing_key().unwrap();
    let kit = RecoveryKit::generate().device();
    let me = Subject {
        kind: Kind::Device,
        name: "laptop".into(),
        os: "Linux".into(),
        device: device.public(),
        signing: signing.public(),
    };
    let recovery = Subject {
        kind: Kind::Recovery,
        name: "recovery kit".into(),
        os: String::new(),
        device: kit.key.public(),
        signing: kit.signing.public(),
    };
    let (_, batch) = Chain::start(me, &signing, Some((recovery, &kit.signing)), now()).unwrap();
    signed(api, LAPTOP, &device, signing)
        .init_device_list(&post(&batch))
        .unwrap();
    let keys = UserKeys::new(batch.newest.clone(), []).unwrap();
    store.save_user_keys(&keys).unwrap();
    store.save_device_list(&batch.entries).unwrap();
    keys
}

fn post(batch: &gruntas_client::device_chain::Batch) -> gruntas_api::sync::ListPost {
    gruntas_api::sync::ListPost {
        entries: batch
            .entries
            .iter()
            .map(|e| (e2e::hex(&e.bytes), e2e::hex(&e.signatures_bytes())))
            .collect(),
        links: batch.links.iter().map(|l| e2e::hex(l)).collect(),
        wraps: batch
            .wraps
            .iter()
            .map(|(d, w)| (d.to_string(), e2e::hex(w)))
            .collect(),
        start_over: false,
    }
}

/// The registry's chain, verified from seq 0.
fn served(api: &str) -> Chain {
    let list = Client::new(api, LAPTOP).device_list_all().unwrap();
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
    Chain::verify(&entries, None).unwrap()
}

/// What one side of the pipe carried, kept as it passed.
struct Tee<T> {
    inner: T,
    seen: Arc<Mutex<Vec<u8>>>,
}

impl<T: Read> Read for Tee<T> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.seen.lock().unwrap().extend_from_slice(&buf[..n]);
        Ok(n)
    }
}

impl<T: Write> Write for Tee<T> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.seen.lock().unwrap().extend_from_slice(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// R-ONB-26: two homes enrol over a pipe pair. The desktop ends on the
/// registry's list, holding the laptop's user key and a pin of the chain,
/// and signed in with a key of its own that speaks for it; the pipe
/// carried neither that key nor the user key.
#[test]
fn enrol_two_homes_over_a_pipe() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("pipe");
    let (laptop, desktop) = (r.join("laptop"), r.join("desktop"));
    let user_keys = set_up(&laptop, &api);

    let mut b = gruntas(&desktop, &api, &["enrol", "--stdio"])
        .spawn()
        .unwrap();
    let (sent, received) = (
        Arc::new(Mutex::new(Vec::new())),
        Arc::new(Mutex::new(Vec::new())),
    );
    let mut to_b = Tee {
        inner: b.stdin.take().unwrap(),
        seen: sent.clone(),
    };
    let mut from_b = BufReader::new(Tee {
        inner: b.stdout.take().unwrap(),
        seen: received.clone(),
    });

    let store = keys(&laptop);
    let (device, signing) = (store.device_key().unwrap(), store.signing_key().unwrap());
    let client = signed(&api, LAPTOP, &device, store.signing_key().unwrap());
    let chain = store.device_list().unwrap().unwrap();
    let entries: Vec<SignedEntry> = {
        let list = client.device_list_all().unwrap();
        list.entries
            .iter()
            .map(|e| {
                SignedEntry::from_parts(
                    e2e::unhex(&e.entry).unwrap(),
                    &e2e::unhex(&e.signatures).unwrap(),
                )
                .unwrap()
            })
            .collect()
    };
    let side = HostSide {
        client: &client,
        device: &device,
        signing: &signing,
        entries,
        chain,
        keys: store.user_keys().unwrap().unwrap(),
        repositories: Default::default(),
        carried: &|_, _, _, _| Ok(Vec::new()),
    };
    let mut keep = |entries: &[SignedEntry]| store.save_device_list(entries).map(|_| ());
    let enrolled = enrol::host(
        side,
        &mut from_b as &mut dyn BufRead,
        &mut to_b,
        &mut keep,
        &mut |_| {},
    );
    drop(to_b);
    let out = b.wait_with_output().unwrap();
    let enrolled =
        enrolled.unwrap_or_else(|e| panic!("{e:?}\n{}", String::from_utf8_lossy(&out.stderr)));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Listed.
    let b_store = keys(&desktop);
    let b_device = b_store.device().unwrap().unwrap();
    assert_eq!(enrolled.device.id(), b_device.id());
    let chain = served(&api);
    let listed = chain
        .devices()
        .iter()
        .find(|d| d.id() == b_device.id())
        .expect("the desktop is on the registry's list");
    assert_eq!(
        (listed.kind, listed.name.as_str()),
        (Kind::Device, "desktop")
    );
    assert_eq!(
        b_store.device_list().unwrap().unwrap().head(),
        chain.head(),
        "the desktop pinned the chain that adds it"
    );
    assert_eq!(
        store.device_list().unwrap().unwrap().head(),
        chain.head(),
        "the laptop pinned the entry it posted"
    );
    // Keyed.
    assert_eq!(
        b_store.user_keys().unwrap().unwrap().newest(),
        user_keys.newest()
    );
    // Signed in: its own key, bound to its device, read from its own home.
    let who = gruntas(&desktop, &api, &["whoami", "--json"])
        .output()
        .unwrap();
    assert!(
        who.status.success(),
        "{}",
        String::from_utf8_lossy(&who.stderr)
    );
    let credentials = std::fs::read_to_string(desktop.join(".gruntas/credentials.json"))
        .expect("the desktop stored its key");
    let token = credentials
        .split("\"token\":")
        .nth(1)
        .map(|t| {
            t.trim_start()
                .trim_start_matches('"')
                .split('"')
                .next()
                .unwrap()
                .to_owned()
        })
        .expect("a token");
    let wire = [
        sent.lock().unwrap().clone(),
        received.lock().unwrap().clone(),
    ]
    .concat();
    let wire = String::from_utf8(wire).unwrap();
    assert!(
        token.starts_with("krowk_sk_enrol#"),
        "a key of the laptop's person: {token}"
    );
    assert!(
        !wire.contains(token.as_str()),
        "the desktop's key crossed the pipe"
    );
    assert!(!wire.contains("krowk_sk_"), "an API key crossed the pipe");
    assert!(
        !wire.contains(&e2e::hex(user_keys.newest().as_bytes())),
        "the user key crossed the pipe"
    );
    let lines: Vec<&str> = wire
        .lines()
        .map(|l| &l[..l.find(',').unwrap_or(l.len())])
        .collect();
    for t in [
        "hello",
        "accept",
        "proof",
        "confirm_code",
        "payload",
        "joined",
    ] {
        assert!(
            lines.iter().any(|l| l.contains(&format!("\"t\":\"{t}\""))),
            "{t} on the wire: {lines:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&r);
}

/// To-do 10619423892 (D9; its reviews' ssh finding): a machine enrolled
/// over ssh while lock mode is on at the machine adding it is locked from
/// its first start. The laptop holds a lock it set that the registry never
/// served (kept on its disk only, as a withholding registry leaves it), its
/// `HostSide` carries what `add_link::carried` gives from its home, as
/// `gruntas machines add <host>` does, and the desktop's real `gruntas
/// enrol --stdio` keeps it before it holds the user key.
#[test]
fn lc_enrol_carries_lock_mode_to_the_new_machine() {
    use gruntas_client::add_machine::{AtTerminal, Locks};
    use gruntas_harness::sync::add_link;
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("locked");
    let (laptop, desktop) = (r.join("laptop"), r.join("desktop"));
    set_up(&laptop, &api);
    let store = keys(&laptop);
    let (device, signing) = (store.device_key().unwrap(), store.signing_key().unwrap());
    let client = signed(&api, LAPTOP, &device, store.signing_key().unwrap());
    let person = client.user_id().unwrap();
    let chain = store.device_list().unwrap().unwrap();
    // Lock mode set at the laptop's terminal, kept on its disk alone.
    let lock = Locks::default()
        .lock(
            &person,
            jiff::Timestamp::now(),
            &device.id(),
            &signing,
            AtTerminal::confirm(true, true, false).unwrap(),
        )
        .unwrap();
    let mut kept = add_link::Kept::default();
    kept.record.locks.push(lock.clone());
    kept.locks.take(&person, &chain, &[lock]);
    let a_home = laptop.join(".gruntas");
    kept.write(&a_home).unwrap();
    assert!(add_link::Kept::read(&a_home).unwrap().locks.on());

    let mut b = gruntas(&desktop, &api, &["enrol", "--stdio"])
        .spawn()
        .unwrap();
    let mut to_b = b.stdin.take().unwrap();
    let mut from_b = BufReader::new(b.stdout.take().unwrap());
    let entries: Vec<SignedEntry> = {
        let list = client.device_list_all().unwrap();
        list.entries
            .iter()
            .map(|e| {
                SignedEntry::from_parts(
                    e2e::unhex(&e.entry).unwrap(),
                    &e2e::unhex(&e.signatures).unwrap(),
                )
                .unwrap()
            })
            .collect()
    };
    let carried = |client: &gruntas_api::Client,
                   keys: &gruntas_client::user_key::UserKeys,
                   person: &str,
                   chain: &Chain| {
        add_link::carried(
            &add_link::Writer {
                api: client,
                person,
                keys,
                chain,
                device: device.id(),
                signing: &signing,
            },
            &a_home,
        )
    };
    let side = HostSide {
        client: &client,
        device: &device,
        signing: &signing,
        entries,
        chain,
        keys: store.user_keys().unwrap().unwrap(),
        repositories: Default::default(),
        carried: &carried,
    };
    let mut keep = |entries: &[SignedEntry]| store.save_device_list(entries).map(|_| ());
    let enrolled = enrol::host(
        side,
        &mut from_b as &mut dyn BufRead,
        &mut to_b,
        &mut keep,
        &mut |_| {},
    );
    drop(to_b);
    let out = b.wait_with_output().unwrap();
    enrolled.unwrap_or_else(|e| panic!("{e:?}\n{}", String::from_utf8_lossy(&out.stderr)));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        keys(&desktop).user_keys().unwrap().is_some(),
        "the desktop joined"
    );
    assert!(
        add_link::Kept::read(&desktop.join(".gruntas"))
            .unwrap()
            .locks
            .on(),
        "the desktop is locked from its first start"
    );
    let _ = std::fs::remove_dir_all(&r);
}

/// What the hostile tests need: the laptop listed, the desktop (B) and a
/// browser added by it, a machine nobody listed, and a keyless sign-in
/// opened for B.
struct World {
    api: String,
    laptop: (DeviceKey, SigningKey),
    desktop: (DeviceKey, SigningKey),
    browser: (DeviceKey, SigningKey),
    stranger: DeviceKey,
    workspace: String,
    code: String,
    slug: String,
}

fn world(api: &str, home: &Path) -> World {
    let keys_held = set_up(home, api);
    let store = keys(home);
    let laptop = (store.device_key().unwrap(), store.signing_key().unwrap());
    let desktop = (DeviceKey::generate(), SigningKey::generate());
    let browser = (DeviceKey::generate(), SigningKey::generate());
    let subject = |kind, name: &str, k: &(DeviceKey, SigningKey)| Subject {
        kind,
        name: name.into(),
        os: "Linux".into(),
        device: k.0.public(),
        signing: k.1.public(),
    };
    let chain = store.device_list().unwrap().unwrap();
    let (_, batch) = chain
        .batch(
            keys_held.newest(),
            vec![
                Change::Add(subject(Kind::Device, "desktop", &desktop)),
                Change::Add(subject(Kind::Browser, "phone", &browser)),
            ],
            laptop.0.id(),
            &laptop.1,
            now(),
        )
        .unwrap();
    let client = signed(api, LAPTOP, &laptop.0, store.signing_key().unwrap());
    client.append_device_list(&post(&batch)).unwrap();
    let workspace = client.verify_key().unwrap().workspace;
    let auth = Client::new(api, "")
        .start_cli_authorization(gruntas_api::LoginAction::Login, "desktop")
        .unwrap();
    World {
        api: api.into(),
        laptop,
        desktop,
        browser,
        stranger: DeviceKey::generate(),
        workspace,
        code: auth.code,
        slug: auth.slug,
    }
}

impl World {
    /// An approval of the sign-in for `device`, signed by `by`, sent as
    /// `token`'s request signed by `as_device`.
    fn approve(
        &self,
        token: &str,
        as_device: (&DeviceKey, &SigningKey),
        by: &SigningKey,
        device: e2e::DeviceId,
        named: e2e::DeviceId,
    ) -> Result<(), gruntas_api::Error> {
        self.approve_until(
            token,
            as_device,
            by,
            device,
            named,
            now() + enrol::APPROVAL_LIFETIME,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn approve_until(
        &self,
        token: &str,
        as_device: (&DeviceKey, &SigningKey),
        by: &SigningKey,
        device: e2e::DeviceId,
        named: e2e::DeviceId,
        expires: u64,
    ) -> Result<(), gruntas_api::Error> {
        let signature =
            enrol::sign_approval(by, &self.code, device, &self.workspace, expires).unwrap();
        let client = signed(
            &self.api,
            token,
            as_device.0,
            SigningKey::from_secret(&*as_device.1.secret_bytes()).unwrap(),
        );
        client
            .approve_cli_authorization(&self.code, &named.to_string(), expires, &signature)
            .map(|_| ())
    }

    fn collect(
        &self,
        as_device: Option<(&DeviceKey, &SigningKey)>,
    ) -> Result<gruntas_api::CliAuthorization, gruntas_api::Error> {
        match as_device {
            Some((d, s)) => signed(
                &self.api,
                "",
                d,
                SigningKey::from_secret(&*s.secret_bytes()).unwrap(),
            )
            .collect_cli_authorization(&self.slug),
            None => Client::new(&self.api, "").read_cli_authorization(&self.slug),
        }
    }
}

/// R-ONB-26, D15: the registry approves a machine's sign-in only on a
/// listed machine's signature, for a listed machine, and hands the key
/// only to that machine's signed read. A tampered proof or a proof over the
/// wrong challenge aborts on A (`gruntas-core/tests/enrol.rs` holds those
/// byte for byte; here, through the client's own `host`).
#[test]
fn enrol_hostile_registry() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("hostile");
    let w = world(&api, &r.join("laptop"));
    let (laptop, desktop, browser) = (
        (&w.laptop.0, &w.laptop.1),
        (&w.desktop.0, &w.desktop.1),
        (&w.browser.0, &w.browser.1),
    );
    let b_id = w.desktop.0.id();
    let refused = |r: Result<(), gruntas_api::Error>, code: &str| {
        let e = r.expect_err(code);
        assert_eq!(e.code(), code, "{e:?}");
    };

    // Without a device signature: the request unsigned, or signed by a key
    // that is not the device's, or the approval itself signed by another.
    let unsigned = Client::new(&api, LAPTOP).approve_cli_authorization(
        &w.code,
        &b_id.to_string(),
        now() + 60,
        &[0; 64],
    );
    assert_eq!(
        unsigned.unwrap_err().code(),
        "device_signature_missing",
        "the client will not send it unsigned"
    );
    let raw = ureq_post(&api, &w.code, &b_id.to_string());
    assert!(raw.contains("signature_required"), "{raw}");
    let impostor = SigningKey::generate();
    refused(
        w.approve(LAPTOP, (laptop.0, &impostor), &w.laptop.1, b_id, b_id),
        "signature_invalid",
    );
    refused(
        w.approve(LAPTOP, laptop, &impostor, b_id, b_id),
        "approval_invalid",
    );
    // From a browser on the person's list.
    refused(
        w.approve(BROWSER, browser, &w.browser.1, b_id, b_id),
        "approver_not_a_machine",
    );
    // For an unlisted device, a browser-kind one, or another than signed.
    refused(
        w.approve(
            LAPTOP,
            laptop,
            &w.laptop.1,
            w.stranger.id(),
            w.stranger.id(),
        ),
        "device_not_listed",
    );
    refused(
        w.approve(
            LAPTOP,
            laptop,
            &w.laptop.1,
            w.browser.0.id(),
            w.browser.0.id(),
        ),
        "device_not_a_machine",
    );
    refused(
        w.approve(LAPTOP, laptop, &w.laptop.1, b_id, w.laptop.0.id()),
        "approval_invalid",
    );
    // Expired, or good for longer than ten minutes.
    refused(
        w.approve_until(LAPTOP, laptop, &w.laptop.1, b_id, b_id, now() - 1),
        "invalid",
    );
    refused(
        w.approve_until(
            LAPTOP,
            laptop,
            &w.laptop.1,
            b_id,
            b_id,
            now() + 2 * enrol::APPROVAL_LIFETIME,
        ),
        "invalid",
    );
    // Nothing above approved it.
    assert_eq!(w.collect(Some(desktop)).unwrap().state, "pending");

    // Approved properly: still, the slug alone, or another device's signed
    // read, collects nothing — and does not spend it.
    w.approve(LAPTOP, laptop, &w.laptop.1, b_id, b_id).unwrap();
    assert_eq!(w.collect(None).unwrap_err().code(), "signature_required");
    assert_eq!(
        w.collect(Some(laptop)).unwrap_err().code(),
        "device_mismatch"
    );
    let impostor_read = w.collect(Some((desktop.0, &impostor))).unwrap_err();
    assert_eq!(
        impostor_read.code(),
        "signature_invalid",
        "{impostor_read:?}"
    );
    let granted = w.collect(Some(desktop)).unwrap();
    assert_eq!(granted.state, "approved");
    assert!(
        granted.token.starts_with("krowk_sk_enrol#"),
        "{}",
        granted.token
    );
    assert_eq!(w.collect(Some(desktop)).unwrap_err().code(), "spent");

    // A tampered proof, or one over another challenge, aborts A before it
    // posts anything.
    for tamper in [true, false] {
        let store = keys(&r.join("laptop"));
        let client = signed(&api, LAPTOP, &w.laptop.0, store.signing_key().unwrap());
        let chain = served(&api);
        let before = chain.head();
        let list = client.device_list_all().unwrap();
        let entries = list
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
        let held = store.user_keys().unwrap().unwrap();
        let side = HostSide {
            client: &client,
            device: &w.laptop.0,
            signing: &w.laptop.1,
            entries,
            chain,
            keys: held,
            repositories: Default::default(),
            carried: &|_, _, _, _| Ok(Vec::new()),
        };
        let (c, s) = (DeviceKey::generate(), SigningKey::generate());
        let me = gruntas_client::pairing::NewDevice {
            kind: Kind::Device,
            device: c.public(),
            signing: s.public(),
            name: "intruder".into(),
            os: "Linux".into(),
        };
        let (joiner, hello) = enrol::hello(me.clone(), "0", "new");
        // B's side, played by hand: the hello now, the proof once A's
        // accept is in.
        let (a_end, mut b_out) = std::os::unix::net::UnixStream::pair().unwrap();
        let b_in = b_out.try_clone().unwrap();
        b_out.write_all(hello.line().as_bytes()).unwrap();
        let handle = std::thread::spawn(move || {
            let mut line = String::new();
            BufReader::new(b_in).read_line(&mut line).unwrap();
            let accept = enrol::Message::parse(&line).unwrap();
            let (_, proof) = joiner.receive_accept(&accept, &c, &s).unwrap();
            let proof = if tamper {
                let enrol::Message::Proof { signature } = proof else {
                    unreachable!()
                };
                let mut b = e2e::unhex(&signature).unwrap();
                b[0] ^= 1;
                enrol::Message::Proof {
                    signature: e2e::hex(&b),
                }
            } else {
                let enrol::Message::Accept {
                    a_device,
                    user_id,
                    name,
                    nonce,
                    ..
                } = &accept
                else {
                    unreachable!()
                };
                let enrol::Message::Hello { nonce: b_nonce, .. } = &hello else {
                    unreachable!()
                };
                let arr = |h: &str| <[u8; 32]>::try_from(e2e::unhex(h).unwrap()).unwrap();
                let me = gruntas_client::pairing::NewDevice {
                    name: name.clone(),
                    ..me
                };
                let sig = enrol::proof_signature(
                    &s,
                    e2e::DeviceId::parse(a_device).unwrap(),
                    &me,
                    user_id,
                    &arr(b_nonce),
                    &arr(nonce),
                    &[7; 32],
                )
                .unwrap();
                enrol::Message::Proof {
                    signature: e2e::hex(&sig),
                }
            };
            b_out.write_all(proof.line().as_bytes()).unwrap();
            let _ = b_out.shutdown(std::net::Shutdown::Write);
        });
        let mut reader = BufReader::new(a_end.try_clone().unwrap());
        let mut writer = a_end;
        let result = enrol::host(side, &mut reader, &mut writer, &mut |_| Ok(()), &mut |_| {});
        handle.join().unwrap();
        assert!(result.is_err(), "tampered {tamper}: A must abort");
        assert_eq!(served(&api).head(), before, "nothing was posted");
    }
    let _ = std::fs::remove_dir_all(&r);
}

/// The approval posted with no signature headers at all, as a hostile
/// caller would send it.
fn ureq_post(api: &str, code: &str, device: &str) -> String {
    let addr = api
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap()
        .to_owned();
    let body = format!(
        "{{\"code\":\"{code}\",\"device\":\"{device}\",\"expires_at\":{},\"signature\":\"00\"}}",
        now() + 60
    );
    let mut s = std::net::TcpStream::connect(&addr).unwrap();
    write!(s, "POST /v1/cli/authorizations/approval HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {LAPTOP}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out
}

/// stdout is the channel: a run that fails puts its failure on stderr and
/// nothing but protocol lines on stdout; and a machine signed in already
/// says so in its hello (a re-run, R-ONB-27, which holds that sign-in to
/// A's person and collects none), so the key it holds is never replaced.
#[test]
fn enrol_failure_stays_off_the_channel() {
    let r = root("stdout");
    let desktop = r.join("desktop");
    let api = "http://127.0.0.1:9/v1";
    let out = gruntas(&desktop, api, &["enrol", "--stdio"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        stdout.lines().count(),
        1,
        "one hello, then the failure, on stderr: {stdout}"
    );
    assert!(
        stdout.lines().all(|l| l.starts_with("{\"t\":\"hello\"")),
        "only protocol on stdout: {stdout}"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("enrol_failed"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let signed_in = serde_json::json!({"version": 1, "default": "ws_t", "workspaces": {"ws_t": {"token": "krowk_sk_enrol#old", "key_id": "key_t", "workspace": "ws_t"}}});
    std::fs::create_dir_all(desktop.join(".gruntas")).unwrap();
    std::fs::write(
        desktop.join(".gruntas/credentials.json"),
        signed_in.to_string(),
    )
    .unwrap();
    let out = gruntas(&desktop, api, &["enrol", "--stdio"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(
        stdout.starts_with("{\"t\":\"hello\"") && stdout.contains("\"state\":\"signed_in\""),
        "{stdout}"
    );
    assert!(
        std::fs::read_to_string(desktop.join(".gruntas/credentials.json"))
            .unwrap()
            .contains("krowk_sk_enrol#old")
    );
}
