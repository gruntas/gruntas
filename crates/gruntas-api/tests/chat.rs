//! The chat's calls against the stand-in registry (the chat-first Telegram
//! spec, TC08): a machine sends to the person's chat, reads and
//! acknowledges what the person did there for it, and says it runs Gruntas,
//! each on the path the registry routes (gruntas/cloud
//! `registry/config/routes.rb`, RC01, RC02), which the stand-in serves too.

use gruntas_api::Client;
use gruntas_api::sync::{ASSISTANT_FLAG, CHAT_SENDS, CHAT_UPDATES, ListPost};
use gruntas_client::chat::{AssistantFlag, ChatSend};
use gruntas_client::device_chain::{Chain, Kind, Subject};
use gruntas_client::e2e::{DeviceKey, DeviceSigner, SigningKey, hex};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;

const TOKEN: &str = "krowk_sk_chat#host";
const UPDATE: &str = "0190f3c2-0000-7000-8000-000000000001";
const MESSAGE: &str = "0190f3c2-0000-7000-8000-0000000000aa";

struct Host {
    _registry: gruntas_devregistry::Running,
    addr: std::net::SocketAddr,
    api: Client,
    device: String,
}

fn host() -> Host {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let url = format!("{}/v1", registry.url());
    let (device, signing) = (DeviceKey::generate(), SigningKey::generate());
    let subject = Subject {
        kind: Kind::Device,
        name: "studio".into(),
        os: "linux".into(),
        device: device.public(),
        signing: signing.public(),
    };
    let (_, start) = Chain::start(subject, &signing, None, 1_790_000_000).unwrap();
    let api = Client::new(&url, TOKEN).signed_by(DeviceSigner::new(device.id(), signing).shared());
    let entries = start
        .entries
        .iter()
        .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
        .collect();
    let wraps = vec![(
        device.id().to_string(),
        hex(&start.newest.wrap_to(&device.public()).unwrap()),
    )];
    api.init_device_list(&ListPost {
        entries,
        links: Vec::new(),
        wraps,
        start_over: false,
    })
    .unwrap();
    Host {
        addr: registry.addr(),
        _registry: registry,
        api,
        device: device.id().to_string(),
    }
}

/// A stand-in-only call: its status line and its JSON body, if any.
fn raw(addr: std::net::SocketAddr, method: &str, path: &str, body: &str) -> (String, Value) {
    let mut conn = std::net::TcpStream::connect(addr).unwrap();
    write!(conn, "{method} {path} HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut answer = String::new();
    conn.read_to_string(&mut answer).unwrap();
    let (head, rest) = answer.split_once("\r\n\r\n").unwrap();
    (
        head.lines().next().unwrap().to_string(),
        serde_json::from_str(rest).unwrap_or(Value::Null),
    )
}

fn seen(h: &Host) -> Value {
    raw(h.addr, "GET", "/_chat", "").1
}

/// The paths are the registry's: `resource :chat` with `resources :sends,
/// only: :create` and `resources :updates, only: %i[index destroy]` under
/// `/v1/users/:user_id/`, and `resource :assistant` on the key's device.
#[test]
fn tc08_the_chat_paths_are_the_registrys() {
    assert_eq!(
        (CHAT_SENDS, CHAT_UPDATES, ASSISTANT_FLAG),
        ("chat/sends", "chat/updates", "/key/device/assistant")
    );
}

/// A send is queued once per message id, an update held for this machine
/// is read until acknowledged, and the flag names the person.
#[test]
fn tc08_a_machine_sends_reads_acknowledges_and_flags_on_the_registrys_routes() {
    let h = host();
    let message = ChatSend::Message {
        id: MESSAGE.into(),
        label: None,
        text: "Answered: Stripe.".into(),
        buttons: Vec::new(),
        item: None,
        ring: None,
    };
    h.api.chat_send(&message).unwrap();
    h.api.chat_send(&message).unwrap();
    h.api.chat_send(&ChatSend::Typing).unwrap();
    let sends = seen(&h)["sends"].as_array().unwrap().clone();
    assert_eq!(
        sends.len(),
        2,
        "a repeat of a message id is kept once: {sends:?}"
    );
    assert_eq!(sends[0]["send"]["text"], "Answered: Stripe.");
    assert_eq!(
        sends[0]["device"].as_str().unwrap().to_ascii_lowercase(),
        h.device.to_ascii_lowercase()
    );

    assert_eq!(h.api.chat_updates().unwrap(), Vec::<Value>::new());
    let update = json!({ "id": UPDATE, "at": "2026-12-06T10:00:00Z", "input": { "kind": "text", "message": 7, "text": "what's stuck?" } });
    let (status, _) = raw(
        h.addr,
        "POST",
        "/_chat/updates",
        &json!({ "device": h.device, "update": update }).to_string(),
    );
    assert!(status.contains("204"), "{status}");
    // Held until acknowledged: read twice, then gone.
    assert_eq!(h.api.chat_updates().unwrap(), vec![update.clone()]);
    assert_eq!(h.api.chat_updates().unwrap(), vec![update]);
    h.api.chat_ack(UPDATE).unwrap();
    h.api.chat_ack(UPDATE).unwrap();
    assert_eq!(h.api.chat_updates().unwrap(), Vec::<Value>::new());

    let account = h.api.user_id().unwrap();
    h.api
        .put_assistant_flag(&AssistantFlag {
            account: account.clone(),
            runs: true,
        })
        .unwrap();
    assert_eq!(
        seen(&h)["flags"][0]["flag"],
        json!({ "account": account, "runs": true })
    );
    let other = h
        .api
        .put_assistant_flag(&AssistantFlag {
            account: "someone_else".into(),
            runs: true,
        })
        .unwrap_err();
    assert_eq!(other.status, 422, "{other:?}");
}

/// A registry that can't queue answers 503: a send and a read fail, to be
/// tried again, and nothing is lost.
#[test]
fn tc08_a_registry_that_cant_queue_answers_503() {
    let h = host();
    raw(h.addr, "PUT", "/_chat/outage", r#"{"down":true}"#);
    assert_eq!(h.api.chat_send(&ChatSend::Typing).unwrap_err().status, 503);
    assert_eq!(h.api.chat_updates().unwrap_err().status, 503);
    raw(h.addr, "PUT", "/_chat/outage", r#"{"down":false}"#);
    h.api.chat_send(&ChatSend::Typing).unwrap();
}
