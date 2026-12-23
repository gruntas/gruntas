//! The person's browser in the owner's run (the onboarding-link spec, D19,
//! R-ONB2-10; `scripts/journey_run.sh`): a scripted, paired and pinned
//! browser against the stand-in registry, doing what the key origin's
//! `/add` page does, with the same calls in the same order, and nothing a
//! machine would not see from a real one. Test infrastructure, never
//! shipped.
//!
//!   journey_browser <api> <session> <dir>
//!
//! `api` is the stand-in's (`http://127.0.0.1:8787/v1`), `session` the
//! person's signed-in session there (a bearer that speaks for no device, as
//! the identity provider leaves one), `dir` where the journey and it meet:
//!
//! 1. It waits for `dir/a.link`: the add link the person's first-ever
//!    machine (A) printed. Signed in with no machine yet, it reads the
//!    request (`first_machine`), claims it saying it will pair as the
//!    approver, approves A's sign-in, then pairs with A under the link's
//!    code, carrying its approval key, as /add's worker does (D12): A pins
//!    that key with the pairing as witness (D9). `dir/first.json` says how
//!    it went.
//! 2. It waits for `dir/b.link`: the link the new machine (B) printed. It
//!    reads the request, waits out the Add button's arming (800 ms), then
//!    the armed click: its approval key published in the person's
//!    `approvalKeys` record, the `AddMachine` act signed once, sealed with
//!    B's code to each machine on the list, the request claimed and the
//!    orders sent. `dir/add.json` says how it went, with the number of acts
//!    it signed: the journey's "exactly one approval".
//!
//! Each file is written whole (a rename) and holds one JSON object with
//! `ok`; a failure names its step in `error` and the process exits 1.

#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [api, session, dir] = &args[..] else {
        eprintln!("usage: journey_browser <api> <session> <dir>");
        std::process::exit(2);
    };
    let dir = std::path::Path::new(dir);
    let session = run::Session::new(api, session);
    let link = run::wait_for_file(&dir.join("a.link"), 600);
    let browser = match run::first(&session, &link) {
        Ok(b) => {
            run::write(
                &dir.join("first.json"),
                &serde_json::json!({ "ok": true, "device": b.device_id(), "fingerprint": b.fingerprint(), "at": run::now() }),
            );
            b
        }
        Err(e) => {
            run::write(
                &dir.join("first.json"),
                &serde_json::json!({ "ok": false, "error": e, "at": run::now() }),
            );
            std::process::exit(1);
        }
    };
    let link = run::wait_for_file(&dir.join("b.link"), 900);
    match run::add(&session, &browser, &link) {
        Ok(added) => run::write(&dir.join("add.json"), &added),
        Err(e) => {
            run::write(
                &dir.join("add.json"),
                &serde_json::json!({ "ok": false, "error": e, "approvals": browser.approvals(), "at": run::now() }),
            );
            std::process::exit(1);
        }
    }
}

#[cfg(unix)]
mod run {
    use gruntas_api::Client;
    use gruntas_api::sync::{Pairing, PairingStep};
    use gruntas_client::add_link::Fragment;
    use gruntas_client::add_machine::{AddMachine, Order, RequestKind};
    use gruntas_client::approval::{self, ApprovalKey, ApprovalKeys};
    use gruntas_client::assistant::{RecordKind, RecordStore, seal_record};
    use gruntas_client::device_chain::{Chain, Kind, SignedEntry};
    use gruntas_client::e2e::{self, DeviceId, DeviceKey, DeviceSigner, SigningKey};
    use gruntas_client::pairing::{Binding, NewDevice, PairB, PairingCode, PeerKind};
    use gruntas_client::user_key::UserKeys;
    use gruntas_harness::sync::records::Registry;
    use serde_json::Value;
    use std::cell::Cell;
    use std::io::{Read, Write};
    use std::path::Path;
    use std::time::{Duration, Instant};

    /// How long a step waits on the other side.
    const WAIT: Duration = Duration::from_secs(120);

    pub fn now() -> String {
        jiff::Timestamp::now().to_string()
    }

    /// When the act lapses, as `web/keys/src/add/gate.ts`'s `lapse`: ten
    /// minutes from now in whole seconds, for a request that hasn't lapsed.
    fn lapse(request_expires: &str) -> Result<String, String> {
        let at: jiff::Timestamp = request_expires
            .parse()
            .map_err(|_| "the request's expiry is not a time")?;
        let now = jiff::Timestamp::now();
        if at <= now {
            return Err("this add link has expired".into());
        }
        jiff::Timestamp::from_second(now.as_second() + 600)
            .map(|t| t.to_string())
            .map_err(|e| e.to_string())
    }

    fn say(what: &str) {
        println!("[{}] {what}", now());
    }

    /// `value` written to `path` whole.
    pub fn write(path: &Path, value: &Value) {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, format!("{value}\n")).expect("the journey's directory is writable");
        std::fs::rename(&tmp, path).expect("the journey's directory is writable");
        say(&format!("{}: {value}", path.display()));
    }

    /// The first line of `path`, once it holds one, or exit 1 after `secs`.
    pub fn wait_for_file(path: &Path, secs: u64) -> String {
        let until = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(line) = std::fs::read_to_string(path).ok().and_then(|s| {
                s.lines()
                    .next()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned)
            }) {
                return line;
            }
            if Instant::now() > until {
                say(&format!("nothing came in {}", path.display()));
                std::process::exit(1);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> Result<T, String> {
        let end = Instant::now() + WAIT;
        loop {
            if let Some(v) = f() {
                return Ok(v);
            }
            if Instant::now() > end {
                return Err(format!("no {what} in {} s", WAIT.as_secs()));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The person's session at the stand-in.
    pub struct Session {
        api: String,
        bearer: String,
        /// `host:port` and the API's path, for the calls `Client` has no
        /// method for: a session's read and claim with a body, and the
        /// sign-in's approval at the site.
        addr: String,
        prefix: String,
    }

    impl Session {
        pub fn new(api: &str, bearer: &str) -> Session {
            let rest = api
                .strip_prefix("http://")
                .expect("the stand-in speaks plain http");
            let (addr, prefix) = rest
                .split_once('/')
                .map_or((rest, String::new()), |(a, p)| (a, format!("/{p}")));
            Session {
                api: api.into(),
                bearer: bearer.into(),
                addr: addr.into(),
                prefix,
            }
        }

        /// One call on the session at `path` under the site's root: its
        /// status and body.
        fn call(&self, method: &str, path: &str, body: &str) -> Result<(u16, Value), String> {
            let mut s = std::net::TcpStream::connect(&self.addr)
                .map_err(|e| format!("the stand-in: {e}"))?;
            s.set_read_timeout(Some(Duration::from_secs(30))).ok();
            write!(s, "{method} {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", self.addr, self.bearer, body.len()).map_err(|e| e.to_string())?;
            let mut answer = String::new();
            s.read_to_string(&mut answer).map_err(|e| e.to_string())?;
            let status = answer.get(9..12).and_then(|c| c.parse().ok()).unwrap_or(0);
            let body = answer.split_once("\r\n\r\n").map_or("", |(_, b)| b);
            Ok((status, serde_json::from_str(body).unwrap_or(Value::Null)))
        }

        fn api(&self, method: &str, path: &str, body: &str) -> Result<(u16, Value), String> {
            self.call(method, &format!("{}{path}", self.prefix), body)
        }

        /// The session's bearer, unsigned, as /add's session calls go.
        fn client(&self) -> Client {
            Client::new(&self.api, &self.bearer)
        }
    }

    /// The browser, paired: its device keys, its approval key, the person's
    /// keys and list as its pairing gave them.
    pub struct Browser {
        device: DeviceKey,
        signing: SigningKey,
        approver: ApprovalKey,
        person: String,
        keys: UserKeys,
        chain: Chain,
        /// Acts this browser's approval key has signed.
        signed: Cell<u32>,
    }

    impl Browser {
        pub fn device_id(&self) -> String {
            self.device.id().to_string()
        }

        pub fn fingerprint(&self) -> String {
            self.approver.fingerprint()
        }

        pub fn approvals(&self) -> u32 {
            self.signed.get()
        }

        /// The session's calls signed by this browser device, as /add's are.
        fn client(&self, s: &Session) -> Client {
            let signing =
                SigningKey::from_secret(&*self.signing.secret_bytes()).expect("its own key");
            Client::new(&s.api, &s.bearer)
                .signed_by(DeviceSigner::new(self.device.id(), signing).shared())
        }
    }

    fn os() -> &'static str {
        if cfg!(target_os = "macos") {
            "macOS"
        } else {
            "Linux"
        }
    }

    fn fragment(link: &str) -> Result<Fragment, String> {
        link.split_once('#')
            .and_then(|(_, f)| Fragment::parse(f))
            .ok_or_else(|| format!("not an add link: {link}"))
    }

    /// D12 on /add: signed in with no machine yet, the request read, then
    /// claimed with a passkey made (`approver: true`), A's sign-in approved,
    /// and the pairing A opens for its first browser joined under the
    /// link's code, carrying this browser's approval key.
    pub fn first(s: &Session, link: &str) -> Result<Browser, String> {
        let f = fragment(link)?;
        let route = f.route.as_str().to_owned();
        let read = until("readable request", || {
            match s.api("GET", &format!("/pairing_links/{route}"), "") {
                Ok((200, v)) => Some(v),
                _ => None,
            }
        })?;
        if read["pairing_link"]["first_machine"].as_bool() != Some(true) {
            return Err(format!(
                "the request does not read as a first machine's: {read}"
            ));
        }
        say("A's request read: a first machine");
        let (status, claimed) = s.api(
            "POST",
            &format!("/pairing_links/{route}/claim"),
            r#"{"claim": {"approver": true}}"#,
        )?;
        if status != 200 {
            return Err(format!("the claim answered {status}: {claimed}"));
        }
        let person = claimed["pairing_link"]["user_id"]
            .as_str()
            .ok_or("the claim named no user")?
            .to_owned();
        let sign_in = claimed["pairing_link"]["sign_in"]
            .as_str()
            .ok_or("the claim named no sign-in")?
            .to_owned();
        let (status, _) = s.call(
            "POST",
            &format!("/_approve/cli/authorizations/{sign_in}/approval"),
            "",
        )?;
        if status != 200 {
            return Err(format!("the sign-in's approval answered {status}"));
        }
        say("A's sign-in approved");
        let approver = ApprovalKey::from_seed(&e2e::random::<32>())?;
        let fp: [u8; 16] = e2e::unhex(&approver.fingerprint())
            .and_then(|b| b.try_into().ok())
            .ok_or("the fingerprint does not read")?;
        let c = s.client();
        let open = until("pairing opened by A", || c.find_open_pairing().ok())?;
        let (device, signing) = (DeviceKey::generate(), SigningKey::generate());
        let me = NewDevice {
            kind: Kind::Browser,
            device: device.public(),
            signing: signing.public(),
            name: format!("Chrome on {}", os()),
            os: os().into(),
        };
        let a = DeviceId::parse(&open.initiator_device.id).ok_or("A's device id does not read")?;
        let binding = Binding {
            kind: PeerKind::SamePersonDevice,
            user_id: person.clone(),
            a_device: a,
            b_device: device.id(),
            b_kind: Kind::Browser,
        };
        let (pb, hello) =
            PairB::start_with_approval(binding, f.code, me.clone(), fp).map_err(|e| e.0)?;
        c.pairing_step(PairingStep::Join, &hello)
            .map_err(|e| e.to_string())?;
        let field = |what: &str, f: fn(&Pairing) -> &String| {
            until(what, || {
                c.show_pairing(&open.id)
                    .ok()
                    .filter(|p| !f(p).is_empty())
                    .and_then(|p| e2e::unhex(f(&p)))
            })
        };
        let (await_reply, confirm) = pb
            .receive_spake(&field("answer from A", |p| &p.initiator_message)?)
            .map_err(|e| e.0)?;
        c.pairing_step(PairingStep::Confirmation, &confirm)
            .map_err(|e| e.to_string())?;
        let received = await_reply
            .receive_reply(&field("reply from A", |p| &p.sealed_reply)?)
            .map_err(|e| e.0)?;
        let checked = gruntas_client::pairing_payload::check(received.payload(), a, &me, &device)?;
        let (_, ack) = received.acknowledge();
        c.pairing_step(PairingStep::Acknowledgement, &ack)
            .map_err(|e| e.to_string())?;
        say("paired with A as the first approver");
        Ok(Browser {
            device,
            signing,
            approver,
            person,
            keys: checked.keys,
            chain: checked.chain,
            signed: Cell::new(0),
        })
    }

    /// The list as the registry serves it now, if it verifies under the
    /// person's current generation and still lists this browser; else the
    /// one its pairing gave it.
    fn list(b: &Browser, c: &Client) -> Chain {
        let served = c.device_list_all().ok().and_then(|l| {
            let entries: Option<Vec<SignedEntry>> = l
                .entries
                .iter()
                .map(|e| {
                    SignedEntry::from_parts(e2e::unhex(&e.entry)?, &e2e::unhex(&e.signatures)?).ok()
                })
                .collect();
            Chain::verify(&entries?, None).ok()
        });
        served
            .filter(|chain| {
                chain.generation() == b.chain.generation()
                    && chain.devices().iter().any(|d| d.id() == b.device.id())
            })
            .unwrap_or_else(|| b.chain.clone())
    }

    /// The armed click on B's link, as /add makes it (B06).
    pub fn add(s: &Session, b: &Browser, link: &str) -> Result<Value, String> {
        let f = fragment(link)?;
        let route = f.route.as_str().to_owned();
        let c = b.client(s);
        let l = until("open request", || {
            c.pairing_link(&route).ok().filter(|l| l.state == "open")
        })?;
        say(&format!("B's request read: {} on {}", l.name, l.os));
        // The Add button arms 800 ms after the request is shown.
        std::thread::sleep(Duration::from_millis(1000));
        let chain = list(b, &c);
        // This browser's approval key, published where the machines take
        // approvers from (D9): a browser pinned at its pairing publishes it
        // at its first add.
        let published = approval::publish(&b.person, &b.device.id(), &b.signing, &b.approver)?;
        let record = ApprovalKeys::default().with(published, &chain);
        let sealed = seal_record(
            &record,
            &b.person,
            1,
            &b.device.id(),
            &b.signing,
            &b.keys,
            chain.generation(),
        )
        .map_err(|e| format!("{e:?}"))?;
        Registry(&c)
            .put(RecordKind::ApprovalKeys, &sealed, 1, 0)
            .map_err(|e| format!("the approval key's record: {e:?}"))?;
        // As `/add`'s `lapse` signs it: ten minutes from the click, in whole
        // seconds, once the request hasn't lapsed (advisor m1).
        let act = AddMachine {
            person: b.person.clone(),
            request: route.clone(),
            kind: RequestKind::Machine,
            key_hash: f.key_hash.to_string(),
            name: l.name.clone(),
            os: l.os.clone(),
            expires: lapse(&l.expires_at)?,
        };
        let approval = act.approve(&b.approver)?;
        b.signed.set(b.signed.get() + 1);
        let machines: Vec<DeviceId> = chain
            .devices()
            .iter()
            .filter(|d| d.kind == Kind::Device)
            .map(|d| d.id())
            .collect();
        let mut orders = Vec::new();
        for m in &machines {
            let id = uuid();
            let code = PairingCode::parse(f.code.to_string().as_str())
                .ok_or("the link's code does not read")?;
            let sealed = Order::new(act.clone(), approval.clone(), code).seal(
                &id,
                &b.device.id(),
                m,
                &chain,
                &b.keys,
            )?;
            orders.push((m.to_string(), id, sealed));
        }
        c.claim_pairing_link(&route)
            .map_err(|e| format!("the claim: {e}"))?;
        let sent = orders
            .iter()
            .filter(|(m, id, sealed)| {
                c.send_host_command(m, id, sealed)
                    .map_err(|e| say(&format!("the order to {m}: {e}")))
                    .is_ok()
            })
            .count();
        if sent == 0 {
            return Err("none of the person's machines could be reached".into());
        }
        say(&format!(
            "approved once, sent to {sent} of {} machine(s)",
            machines.len()
        ));
        Ok(
            serde_json::json!({ "ok": true, "approvals": b.signed.get(), "sent": sent, "machines": machines.len(), "name": l.name, "at": now() }),
        )
    }

    fn uuid() -> String {
        let h = e2e::hex(&e2e::random::<16>());
        format!(
            "{}-{}-4{}-8{}-{}",
            &h[..8],
            &h[8..12],
            &h[13..16],
            &h[17..20],
            &h[20..32]
        )
    }
}
