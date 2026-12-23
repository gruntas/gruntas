//! The chat (the chat-first Telegram spec), standing in for the registry's
//! chat routes (gruntas/cloud RC01, RC02) on a machine's API key:
//!
//! - `POST /v1/users/:user_id/chat/sends` with `{"send": ChatSend}`: kept,
//!   answered 202 `{"send": {"state": "queued"}}`, or `repeat` for a
//!   message id this machine sent before. No relay, no quiet hours, no
//!   budget, nothing dropped.
//! - `GET /v1/users/:user_id/chat/updates`: `{"updates": [ChatUpdate…]}`
//!   held for the key's own device, oldest first, until acknowledged.
//! - `DELETE /v1/users/:user_id/chat/updates/:id`: acknowledged, `{}`
//!   whether or not it was held.
//! - `PUT /v1/key/device/assistant` with `AssistantFlag`, signed by the
//!   key's device: the designated machine's flag (D17), the latest kept.
//! - `PUT /v1/key/device/routes` with `RoutesChatsFlag`, signed by the key's
//!   device: a machine's word that it routes chats (Direction D16), the
//!   latest kept. The stand-in hands free text to no other machine
//!   (gruntas/cloud's U12 does): a test holds it for the device it means.
//!
//! The paths are `gruntas_api::sync`'s `CHAT_SENDS`, `CHAT_UPDATES` and
//! `ASSISTANT_FLAG`. What the person does in the chat is the test's to say
//! (stand-in only): `POST /_chat/updates` with `{"device": <id>, "update":
//! ChatUpdate}` holds one for that device; `GET /_chat` shows the sends,
//! the updates still held and the flags; `PUT /_chat/outage` with
//! `{"down": true}` answers every chat route 503 until `false`, as a
//! registry that can't queue does, and with `{"gone": true}` 404, as a
//! registry from before the chat does.

use crate::devices::{caller_of, key_device, signed_device};
use crate::encode::Json;
use crate::errors::{error, invalid};
use crate::http::{Req, Resp};
use crate::store::App;
use gruntas_client::chat::{AssistantFlag, ChatSend, ChatUpdate};
use gruntas_client::direction::RoutesChatsFlag;

/// What the stand-in keeps of the chat.
#[derive(Clone, Debug, Default)]
pub struct Chat {
    /// (device, send), in the order machines sent them.
    pub sends: Vec<(String, ChatSend)>,
    /// (device, update), oldest first, until acknowledged.
    pub held: Vec<(String, ChatUpdate)>,
    /// device → its flag, the latest.
    pub flags: Vec<(String, AssistantFlag)>,
    /// device → its word that it routes chats, the latest.
    pub routes: Vec<(String, RoutesChatsFlag)>,
    pub down: bool,
    /// A registry from before the chat: its routes answer 404.
    pub gone: bool,
}

fn body(req: &mut Req) -> Result<Vec<u8>, Resp> {
    req.read_body(1 << 20)
        .map_err(|_| error(400, "bad_request", "the body could not be read", None))
}

/// The chat's routes refused as the stand-in is set (`/_chat/outage`).
fn refused(c: &Chat) -> Result<(), Resp> {
    if c.gone {
        return Err(error(
            404,
            "no_such_endpoint",
            "No such endpoint. Check the path and the method — GET / lists the versions this API serves.",
            None,
        ));
    }
    if c.down {
        return Err(error(
            503,
            "chat_unqueued",
            "the registry could not queue this message — try again",
            None,
        ));
    }
    Ok(())
}

fn raw<T: serde::Serialize>(v: &T) -> Json {
    Json::Raw(serde_json::to_string(v).unwrap_or_else(|_| "null".into()))
}

/// POST /v1/users/:user_id/chat/sends.
pub fn send(app: &App, req: &mut Req) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let bytes = body(req)?;
        let mut s = app.lock();
        let who = caller_of(&s.sync, req)?;
        let device = key_device(&s.sync, &who)?;
        refused(&s.sync.chat)?;
        let v: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| crate::errors::bad_request())?;
        let given: ChatSend = v
            .get("send")
            .cloned()
            .and_then(|s| serde_json::from_value(s).ok())
            .ok_or_else(|| invalid("send", "must be a ChatSend"))?;
        given.check().map_err(|e| invalid("send", &e))?;
        let repeat = match &given {
            ChatSend::Message { id, .. } => s.sync.chat.sends.iter().any(|(d, m)| {
                *d == device && matches!(m, ChatSend::Message { id: i, .. } if i == id)
            }),
            _ => false,
        };
        if !repeat {
            s.sync.chat.sends.push((device, given));
        }
        let state = if repeat { "repeat" } else { "queued" };
        Ok(Resp::json(
            202,
            &Json::map([("send", Json::map([("state", Json::str(state))]))]),
        ))
    };
    run().unwrap_or_else(|r| r)
}

/// GET /v1/users/:user_id/chat/updates.
pub fn updates(app: &App, req: &Req) -> Resp {
    let run = || -> Result<Resp, Resp> {
        let s = app.lock();
        let who = caller_of(&s.sync, req)?;
        let device = key_device(&s.sync, &who)?;
        refused(&s.sync.chat)?;
        let held = s
            .sync
            .chat
            .held
            .iter()
            .filter(|(d, _)| d.eq_ignore_ascii_case(&device))
            .map(|(_, u)| raw(u))
            .collect();
        Ok(Resp::json(200, &Json::map([("updates", Json::Arr(held))])))
    };
    run().unwrap_or_else(|r| r)
}

/// DELETE /v1/users/:user_id/chat/updates/:id.
pub fn ack(app: &App, req: &Req, id: &str) -> Resp {
    let run = || -> Result<Resp, Resp> {
        let mut s = app.lock();
        let who = caller_of(&s.sync, req)?;
        let device = key_device(&s.sync, &who)?;
        refused(&s.sync.chat)?;
        s.sync
            .chat
            .held
            .retain(|(d, u)| !(d.eq_ignore_ascii_case(&device) && u.id == id));
        Ok(Resp::json(200, &Json::map_of(Vec::new())))
    };
    run().unwrap_or_else(|r| r)
}

/// PUT /v1/key/device/assistant, signed by the key's own device.
pub fn flag(app: &App, req: &mut Req) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let bytes = body(req)?;
        let mut s = app.lock();
        let who = caller_of(&s.sync, req)?;
        let bound = key_device(&s.sync, &who)?;
        let device = signed_device(&mut s.sync, req, &who, &bytes)?;
        if device != bound {
            return Err(error(
                403,
                "device_mismatch",
                &format!(
                    "this key speaks for device {bound} but the request is signed by device {device}"
                ),
                None,
            ));
        }
        let given: AssistantFlag = serde_json::from_slice(&bytes)
            .map_err(|_| invalid("runs", "runs must be true or false"))?;
        if given.account != who.person {
            return Err(invalid(
                "account",
                "account must be the person's account id",
            ));
        }
        s.sync.chat.flags.retain(|(d, _)| *d != device);
        s.sync.chat.flags.push((device, given.clone()));
        Ok(Resp::json(200, &Json::map([("assistant", raw(&given))])))
    };
    run().unwrap_or_else(|r| r)
}

/// PUT /v1/key/device/routes, signed by the key's own device.
pub fn routes(app: &App, req: &mut Req) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let bytes = body(req)?;
        let mut s = app.lock();
        let who = caller_of(&s.sync, req)?;
        let bound = key_device(&s.sync, &who)?;
        let device = signed_device(&mut s.sync, req, &who, &bytes)?;
        if device != bound {
            return Err(error(
                403,
                "device_mismatch",
                &format!(
                    "this key speaks for device {bound} but the request is signed by device {device}"
                ),
                None,
            ));
        }
        let given: RoutesChatsFlag = serde_json::from_slice(&bytes)
            .map_err(|_| invalid("routes", "routes must be true or false"))?;
        given.check().map_err(|e| invalid("account", &e))?;
        if given.account != who.person {
            return Err(invalid(
                "account",
                "account must be the person's account id",
            ));
        }
        s.sync.chat.routes.retain(|(d, _)| *d != device);
        s.sync.chat.routes.push((device, given.clone()));
        Ok(Resp::json(200, &Json::map([("routes", raw(&given))])))
    };
    run().unwrap_or_else(|r| r)
}

/// POST /_chat/updates: one update held for a device. Stand-in only.
pub fn hold(app: &App, req: &mut Req) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let bytes = body(req)?;
        let v: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| crate::errors::bad_request())?;
        let device = v
            .get("device")
            .and_then(|d| d.as_str())
            .ok_or_else(|| invalid("device", "must be a device id"))?
            .to_string();
        let update: ChatUpdate = v
            .get("update")
            .cloned()
            .and_then(|u| serde_json::from_value(u).ok())
            .ok_or_else(|| invalid("update", "must be a ChatUpdate"))?;
        let mut s = app.lock();
        s.sync.chat.held.push((device, update));
        Ok(Resp::empty(204))
    };
    run().unwrap_or_else(|r| r)
}

/// PUT /_chat/outage: `{"down": bool}`. Stand-in only.
pub fn outage(app: &App, req: &mut Req) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let bytes = body(req)?;
        let v: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| crate::errors::bad_request())?;
        let flag = |k: &str| v.get(k).and_then(|d| d.as_bool());
        let (down, gone) = (flag("down"), flag("gone"));
        if down.is_none() && gone.is_none() {
            return Err(invalid("down", "must be true or false"));
        }
        let mut s = app.lock();
        s.sync.chat.down = down.unwrap_or(s.sync.chat.down);
        s.sync.chat.gone = gone.unwrap_or(s.sync.chat.gone);
        Ok(Resp::empty(204))
    };
    run().unwrap_or_else(|r| r)
}

/// GET /_chat: what the stand-in holds. Stand-in only.
pub fn seen(app: &App) -> Resp {
    let s = app.lock();
    let c = &s.sync.chat;
    let pair = |d: &str, k: &str, v: Json| Json::map([("device", Json::str(d)), (k, v)]);
    Resp::json(
        200,
        &Json::map([
            (
                "sends",
                Json::Arr(
                    c.sends
                        .iter()
                        .map(|(d, m)| pair(d, "send", raw(m)))
                        .collect(),
                ),
            ),
            (
                "held",
                Json::Arr(
                    c.held
                        .iter()
                        .map(|(d, u)| pair(d, "update", raw(u)))
                        .collect(),
                ),
            ),
            (
                "flags",
                Json::Arr(
                    c.flags
                        .iter()
                        .map(|(d, f)| pair(d, "flag", raw(f)))
                        .collect(),
                ),
            ),
            (
                "routes",
                Json::Arr(
                    c.routes
                        .iter()
                        .map(|(d, f)| pair(d, "flag", raw(f)))
                        .collect(),
                ),
            ),
        ]),
    )
}
