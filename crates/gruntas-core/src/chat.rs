//! The chat (the chat-first Telegram spec, D1–D25): the person's private
//! chat with @gruntas_bot, and what crosses the registry for it.
//!
//! Four wire shapes, each the whole of what its side sends:
//!
//! - `ChatUpdate`: something the person did in the chat, as the registry
//!   hands it to a machine, which reads it on its own API key (D6). Free
//!   text (D2) goes to the designated machine; a reply to a bot message,
//!   or a press of one of its buttons, to the machine that owns the
//!   message's item, which the registry resolved from its message links
//!   (R-TC-2). No device signs it: the registry vouches that the bound
//!   account sent it (D7).
//! - `ChatSend`: what a machine asks the registry to send (R-TC-1): a
//!   message with its label and buttons, an edit of one it sent, or
//!   Telegram's "typing…". The relay writes a message as its label's line
//!   (`Label::line`), a line break, then the text (`telegram_text`), and
//!   cuts that whole text to Telegram's limit (4096, as Telegram counts:
//!   UTF-16 code units) with a visible "…".
//! - `AssistantFlag`: the designated machine saying, in the clear, that it
//!   runs Gruntas for the person, named only by their opaque account id
//!   (D17, R-TC-13).
//! - `assistant::basis::Cites::Chat`: an act of the assistant's on a chat
//!   message's word (D14), citing that message's id.
//!
//! A chat act (`ChatAct`) is the person's act, origin person, `via:
//! telegram` (`origin`), so the agents' `steer` and `decide` settings do
//! not apply to it; the machine's `remote` setting does (D6, R-TC-10):
//! `ChatAct::admit` refuses one above it in words naming the level and the
//! command that raises it. Answering a decision from the chat needs it
//! marked reversible, by an option or in own words (D3, D16); one that is
//! not, or does not say, goes through the Mini App's Face ID (D4). Denying
//! a permission prompt is one tap at `answer`, whatever it says (D4).
//!
//! The registry carries chat text in the clear and never logs it (D5).
//! Nothing here is sealed: a hostile registry, relay or bot-token holder
//! can do through the chat what `ChatAct::admit` lets the person do.

use crate::host_command::session_id_shaped;
use crate::lists::{Choice, OPTION_IDS, clean};
use crate::protocol::{Origin, OriginKind};
use crate::remote::Remote;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The channel a chat act carries in its origin's `via` (D6, D25).
pub const VIA: &str = "telegram";
/// The most characters of text one message holds, Telegram's limit: what
/// the person can send, and what a machine sends in one message (a longer
/// brief is split across messages, D8).
pub const MAX_TEXT: usize = 4096;
/// The most buttons one message carries: six options and a Stop, or a
/// Deny beside a Face ID button.
pub const MAX_BUTTONS: usize = 8;
/// The most characters a button's text, or one part of a label, has: a
/// decision's option label, a list's or project's name fit.
pub const MAX_SHORT: usize = crate::lists::MAX_TITLE;
/// The longest reference a machine puts on a button. The registry puts
/// its own opaque reference in Telegram's 64 bytes of button data, never
/// this one (R-TC-1).
pub const MAX_REFERENCE: usize = 32;
/// The longest opaque account id a designation flag names.
pub const MAX_ACCOUNT: usize = 64;
/// What separates a label's parts.
pub const LABEL_SEPARATOR: &str = " · ";

/// What a bot message is about, which a reply to it or a press of its
/// buttons goes to (D2): the registry keeps it beside the message's id
/// until the item is answered or withdrawn (R-TC-2), and learns nothing
/// else of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "what",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatItem {
    /// One of the sending machine's decisions, by its id.
    Decision { decision: String },
    /// One of the sending machine's sessions, by its id.
    Session { session: String },
}

/// Something the person did in the chat, as the registry hands it to a
/// machine (D2, D6). Only the bound account's (D7); not text, an edited
/// message, `/start` and a stale press the registry answers itself (D24,
/// R-TC-2), so they never reach a machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatUpdate {
    /// The registry's id for it, a UUID: the machine acknowledges it by
    /// this, and a second delivery under the same id is the same update.
    pub id: String,
    /// When the person sent it, RFC 3339, Telegram's clock as the registry
    /// read it.
    pub at: String,
    pub input: ChatInput,
}

/// What the person sent: a message ids are Telegram's, in the one chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatInput {
    /// Free text, no reply: for Gruntas on the designated machine (D2).
    Text { message: i64, text: String },
    /// A reply to the bot's message `to`. `item` is that message's item,
    /// which the reply goes to uninterpreted; none when it had none, or
    /// its item is gone, and the reply goes to Gruntas with `quoted`, the
    /// replied-to message's text as Telegram gave it, as context (D8).
    Reply {
        message: i64,
        to: i64,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<ChatItem>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quoted: Option<String>,
    },
    /// A press of a button on the bot's message `to`: `reference` is the
    /// one the machine put on it (`Button::Press`), `item` the message's.
    Button {
        to: i64,
        reference: String,
        item: ChatItem,
    },
}

impl ChatUpdate {
    /// The chat message an act on it records (D25): the person's message,
    /// or for a press the bot's message the button was on.
    pub fn message(&self) -> i64 {
        match &self.input {
            ChatInput::Text { message, .. } | ChatInput::Reply { message, .. } => *message,
            ChatInput::Button { to, .. } => *to,
        }
    }

    /// Whether it is shaped as this contract says: an id that is a UUID, a
    /// time that reads, text within `MAX_TEXT` characters and not empty,
    /// an item's id that is a UUID, a reference shaped as `reference_shaped`.
    pub fn check(&self) -> Result<(), String> {
        if !session_id_shaped(&self.id) {
            return Err("the update's id is not a UUID".into());
        }
        if self.at.parse::<jiff::Timestamp>().is_err() {
            return Err("the update's time does not read".into());
        }
        match &self.input {
            ChatInput::Text { text, .. } => text_fits("the text", text),
            ChatInput::Reply {
                text, item, quoted, ..
            } => text_fits("the reply", text)
                .and_then(|()| item.as_ref().map_or(Ok(()), ChatItem::check))
                .and_then(|()| {
                    quoted.as_deref().map_or(Ok(()), |q| {
                        if q.chars().count() > MAX_TEXT {
                            Err(format!(
                                "the quoted message is longer than {MAX_TEXT} characters"
                            ))
                        } else {
                            Ok(())
                        }
                    })
                }),
            ChatInput::Button {
                reference, item, ..
            } => {
                if !reference_shaped(reference) {
                    return Err(
                        "the button's reference is not one a machine puts on a button".into(),
                    );
                }
                item.check()
            }
        }
    }

    /// The act it asks of the machine that owns its item (D2, D3): a reply
    /// answers its decision in own words, or messages its session; a
    /// press of an option answers with it, a Stop interrupts; anything
    /// else is for Gruntas. `Err` is a press that does not fit its item (a
    /// reference this build does not know, an option on a session): the
    /// machine answers it as no longer open. A Deny names no option: the
    /// machine answers its permission prompt's (`permission::DENY`).
    pub fn act(&self) -> Result<ChatAct, String> {
        let act = match &self.input {
            ChatInput::Text { text, .. } => Act::Ask {
                text: text.clone(),
                quoted: None,
            },
            ChatInput::Reply {
                text,
                item: None,
                quoted,
                ..
            } => Act::Ask {
                text: text.clone(),
                quoted: quoted.clone(),
            },
            ChatInput::Reply {
                text,
                item: Some(ChatItem::Decision { decision }),
                ..
            } => Act::Answer {
                decision: decision.clone(),
                choice: Choice::Text(text.clone()),
            },
            ChatInput::Reply {
                text,
                item: Some(ChatItem::Session { session }),
                ..
            } => Act::Message {
                session: session.clone(),
                text: text.clone(),
            },
            ChatInput::Button {
                reference, item, ..
            } => match (Press::parse(reference), item) {
                (Some(Press::Option(o)), ChatItem::Decision { decision }) => Act::Answer {
                    decision: decision.clone(),
                    choice: Choice::Option(o),
                },
                (Some(Press::Deny), ChatItem::Decision { decision }) => Act::Deny {
                    decision: decision.clone(),
                },
                (Some(Press::Stop), ChatItem::Session { session }) => Act::Interrupt {
                    session: session.clone(),
                },
                _ => {
                    return Err(format!(
                        "the button {:?} does not act on this item",
                        reference.escape_debug().to_string()
                    ));
                }
            },
        };
        Ok(ChatAct {
            message: self.message(),
            act,
        })
    }
}

impl ChatItem {
    fn check(&self) -> Result<(), String> {
        let (what, id) = match self {
            ChatItem::Decision { decision } => ("decision", decision),
            ChatItem::Session { session } => ("session", session),
        };
        if session_id_shaped(id) {
            Ok(())
        } else {
            Err(format!("the item's {what} id is not a UUID"))
        }
    }
}

/// What a machine asks the registry to send to the chat (R-TC-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatSend {
    /// A new message. `id` is the machine's, a fresh UUID, which an edit
    /// names. `item` is what a reply to it or a press of its buttons goes
    /// to, none for one of Gruntas's replies (a reply to it goes to
    /// Gruntas, D8). `ring` is the class of a ring (D8), which counts
    /// against the loud-ring budget and quiet hours and may fold into a
    /// digest (D18); none for a message that answers the person (Gruntas's
    /// replies, follow-ups), which never does.
    Message {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<Label>,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        buttons: Vec<Button>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<ChatItem>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ring: Option<crate::ring::Class>,
    },
    /// The message this machine sent as `of` rewritten, its buttons now
    /// `buttons` (none, for "Answered: Stripe.", D8). An item answered
    /// this way is answered: the registry drops its message links. An edit
    /// keeps the item its message was sent with, so the registry refuses
    /// one that puts buttons to press on a message sent with no item.
    Edit {
        of: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<Label>,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        buttons: Vec<Button>,
    },
    /// Telegram's "typing…" while Gruntas works on a reply (D13).
    Typing,
    /// Pin the message this machine sent as `of` (Direction D17): the
    /// count of sessions, sent once and then edited in place. A registry
    /// older than it refuses it as malformed, and the message stays
    /// unpinned.
    Pin { of: String },
}

impl ChatSend {
    /// Whether it is shaped as this contract says: ids that are UUIDs,
    /// text within `MAX_TEXT` characters and not empty, at most
    /// `MAX_BUTTONS` buttons, each shaped (`Button::check`).
    pub fn check(&self) -> Result<(), String> {
        let (id, label, text, buttons, item) = match self {
            ChatSend::Message {
                id,
                label,
                text,
                buttons,
                item,
                ..
            } => (id, label, text, buttons, item.as_ref()),
            ChatSend::Edit {
                of,
                label,
                text,
                buttons,
            } => (of, label, text, buttons, None),
            ChatSend::Typing => return Ok(()),
            ChatSend::Pin { of } => {
                return if session_id_shaped(of) {
                    Ok(())
                } else {
                    Err("the message's id is not a UUID".into())
                };
            }
        };
        if !session_id_shaped(id) {
            return Err("the message's id is not a UUID".into());
        }
        text_fits("the message", text)?;
        if let Some(l) = label {
            l.check()?;
        }
        if buttons.len() > MAX_BUTTONS {
            return Err(format!("a message carries at most {MAX_BUTTONS} buttons"));
        }
        // A press goes to the message's item, so a message with none has
        // no button to press; an edit keeps the item it was sent with.
        if matches!(self, ChatSend::Message { item: None, .. })
            && buttons.iter().any(|b| matches!(b, Button::Press { .. }))
        {
            return Err("a message with buttons to press names the item they act on".into());
        }
        buttons.iter().try_for_each(Button::check)?;
        item.map_or(Ok(()), ChatItem::check)
    }
}

/// What a bot message about an item is labelled with (D8):
/// "<machine> · <project> · <session> · <kind>", the project and the
/// session each left out where there is none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Label {
    /// The machine's name, as a ring carries it (`ring::machine_name`).
    pub machine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The session's name as its machine shows it, for a message about a
    /// session or one of its decisions: what tells two items of one
    /// project apart (D9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// What the message is: "Decision", "Permission", "Finished", "Gruntas", …
    pub kind: String,
}

impl Label {
    /// Its line, as the message's first.
    pub fn line(&self) -> String {
        [
            Some(self.machine.as_str()),
            self.project.as_deref(),
            self.session.as_deref(),
            Some(self.kind.as_str()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(LABEL_SEPARATOR)
    }

    fn check(&self) -> Result<(), String> {
        [
            Some(&self.machine),
            self.project.as_ref(),
            self.session.as_ref(),
            Some(&self.kind),
        ]
        .into_iter()
        .flatten()
        .try_for_each(|p| short("a label's part", p))
    }
}

/// What a message says once its item is answered (D8): "Answered: Stripe.",
/// the option's label or the person's words, held to `MAX_TEXT`.
pub fn answered(what: &str) -> String {
    let what = clean(what);
    let room = MAX_TEXT - "Answered: .".len();
    let what: String = if what.chars().count() > room {
        what.chars()
            .take(room - 1)
            .chain(std::iter::once('…'))
            .collect()
    } else {
        what
    };
    format!("Answered: {what}.")
}

/// How many characters of text a ring's content has room for beside its
/// label line, which the relay writes first and then cuts the whole at
/// `MAX_TEXT`: a label's four parts and their separators fit in what is
/// left.
pub const MAX_BODY: usize = MAX_TEXT - 4 * (MAX_SHORT + LABEL_SEPARATOR.len()) - 1;

/// `text` split into messages' worth, each at most `MAX_BODY` characters
/// and cut at a line break or a space where one is near (D8: the brief and
/// the wrap in full, across messages). Never an empty part.
pub fn split(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        if rest.chars().count() <= MAX_BODY {
            parts.push(rest.to_string());
            break;
        }
        let cut = rest
            .char_indices()
            .nth(MAX_BODY)
            .map_or(rest.len(), |(i, _)| i);
        let head = &rest[..cut];
        let at = head
            .rfind('\n')
            .or_else(|| head.rfind(' '))
            .filter(|i| *i > cut / 2)
            .unwrap_or(cut);
        parts.push(rest[..at].trim_end().to_string());
        rest = rest[at..].trim_start();
    }
    parts
}

/// One line of a digest (D18) for a folded ring: its label's line, then
/// the first line of its text, cut to `MAX_SHORT`. The registry composes
/// the digest from the rings it folded, and sends each in full, from the
/// message it kept, when its button is pressed.
pub fn digest_line(label: Option<&Label>, text: &str) -> String {
    let first = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    let first: String = if first.chars().count() > MAX_SHORT {
        first
            .chars()
            .take(MAX_SHORT - 1)
            .chain(std::iter::once('…'))
            .collect()
    } else {
        first.to_string()
    };
    label.map_or(first.clone(), |l| format!("{} · {first}", l.line()))
}

/// The text the relay sends for a message: its label's line, a line
/// break, then the text, before Telegram's limit cuts it.
pub fn telegram_text(label: Option<&Label>, text: &str) -> String {
    label.map_or_else(|| text.to_string(), |l| format!("{}\n{text}", l.line()))
}

/// A button under a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Button {
    /// Pressed in the chat: `reference` comes back to this machine in the
    /// press (`ChatInput::Button`). The machine's own (`Press`), opaque to
    /// the registry and the relay.
    Press { text: String, reference: String },
    /// "Approve with Face ID" (D4): opens the Mini App on the item a
    /// ring's nonce names, as a ring's Open button does today.
    FaceId { text: String, nonce: String },
}

impl Button {
    fn check(&self) -> Result<(), String> {
        match self {
            Button::Press { text, reference } => short("a button's text", text).and_then(|()| if reference_shaped(reference) { Ok(()) } else { Err("a button's reference is 1 to 32 letters, digits, colons, underscores or hyphens".into()) }),
            Button::FaceId { text, nonce } => short("a button's text", text).and_then(|()| if crate::ring::nonce_shaped(nonce) { Ok(()) } else { Err("a Face ID button's nonce is not shaped as a ring's".into()) }),
        }
    }
}

/// Whether `s` is shaped as a button's reference: 1 to `MAX_REFERENCE`
/// ASCII letters, digits, `:`, `_` and `-`.
pub fn reference_shaped(s: &str) -> bool {
    (1..=MAX_REFERENCE).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-'))
}

/// What a machine's button does when pressed, as its reference says it:
/// `option:b`, one of a decision's options; `deny`, a permission prompt
/// denied; `stop`, interrupt a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Press {
    Option(String),
    Deny,
    Stop,
}

impl Press {
    /// The reference a `Button::Press` carries for it.
    pub fn reference(&self) -> String {
        match self {
            Press::Option(o) => format!("option:{o}"),
            Press::Deny => "deny".into(),
            Press::Stop => "stop".into(),
        }
    }

    /// The press a reference names; none for one this build does not know.
    pub fn parse(reference: &str) -> Option<Press> {
        match reference.strip_prefix("option:") {
            Some(o) if OPTION_IDS.contains(&o) => Some(Press::Option(o.into())),
            Some(_) => None,
            None => match reference {
                "deny" => Some(Press::Deny),
                "stop" => Some(Press::Stop),
                _ => None,
            },
        }
    }
}

/// The designated machine's word that it runs Gruntas for the person
/// (D17, R-TC-13): `runs` true as it is designated, false when designation
/// moves or the assistant is turned off. `account` is the person's opaque
/// account id, as the registry names them; nothing else of the assistant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssistantFlag {
    pub account: String,
    pub runs: bool,
}

impl AssistantFlag {
    /// Whether it is shaped as this contract says: an account id of 1 to
    /// `MAX_ACCOUNT` ASCII letters, digits, `_` and `-`.
    pub fn check(&self) -> Result<(), String> {
        let a = &self.account;
        if (1..=MAX_ACCOUNT).contains(&a.len())
            && a.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            Ok(())
        } else {
            Err("the account id is not one the registry names a person by".into())
        }
    }
}

/// A chat act on the machine (D3, D6, D25): the act, and the chat message
/// it came from, which the machine records with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatAct {
    pub message: i64,
    pub act: Act,
}

/// What a chat act does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Act {
    /// Answer one of this machine's decisions, by an option or in own words.
    Answer { decision: String, choice: Choice },
    /// Deny one of this machine's permission prompts (D4): its decision
    /// answered with `permission::DENY`. The machine refuses it for a
    /// decision that is no permission prompt.
    Deny { decision: String },
    /// Give one of this machine's sessions `text`.
    Message { session: String, text: String },
    /// Stop one of this machine's sessions' running turn.
    Interrupt { session: String },
    /// Ask Gruntas, on the designated machine. `quoted` is the text of the
    /// bot message replied to, when its item was gone (D8): context.
    Ask {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quoted: Option<String>,
    },
}

impl Act {
    /// The host command whose `remote` level it is held to (D6): a chat
    /// act is taken where the Mini App's same command is, but a request to
    /// Gruntas, which moved to `steer`.
    pub fn command(&self) -> &'static str {
        match self {
            Act::Answer { .. } | Act::Deny { .. } => "decide",
            Act::Message { .. } => "message",
            Act::Interrupt { .. } => "interrupt",
            Act::Ask { .. } => "assistantRequest",
        }
    }

    /// The lowest `remote` level that takes it.
    pub fn needed(&self) -> Remote {
        Remote::needed(self.command()).expect("every chat act is a command a browser sends")
    }
}

impl ChatAct {
    /// Its origin: the person's, `via: telegram` (D6), naming no session
    /// or device. The device that answered is the machine itself (D25).
    pub fn origin() -> Origin {
        Origin {
            kind: OriginKind::Person,
            session_id: None,
            device: None,
            attendance: None,
            via: Some(VIA.into()),
            role: None,
        }
    }

    /// Whether this machine, `machine` by name, at `remote`, takes it (D3,
    /// D6, D16, R-TC-10). `reversible` is the decision's flag for an
    /// answer, as the machine holds it (one that doesn't say is not); it
    /// is not read for anything else, a Deny included.
    pub fn admit(
        &self,
        remote: Remote,
        machine: &str,
        reversible: bool,
    ) -> Result<(), ChatRefusal> {
        let needed = self.act.needed();
        if remote < needed {
            return Err(ChatRefusal::RemoteTooLow {
                machine: machine.into(),
                needed,
            });
        }
        if matches!(self.act, Act::Answer { .. }) && !reversible {
            return Err(ChatRefusal::NeedsFaceId);
        }
        Ok(())
    }
}

/// Why a machine did not take a chat act, said in the chat in its words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatRefusal {
    /// The machine's `remote` is below `needed`.
    RemoteTooLow { machine: String, needed: Remote },
    /// A decision not marked reversible: answered only with Face ID (D4).
    NeedsFaceId,
}

impl ChatRefusal {
    /// The code a refusal carries, as a host answer's.
    pub fn code(&self) -> &'static str {
        match self {
            ChatRefusal::RemoteTooLow { .. } => crate::host_command::refusal::REMOTE_TOO_LOW,
            ChatRefusal::NeedsFaceId => "needs_face_id",
        }
    }
}

impl std::fmt::Display for ChatRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChatRefusal::RemoteTooLow { machine, needed } => write!(f, "{machine} doesn't take this from your phone. On {machine}, run gruntas remote {}.", needed.name()),
            ChatRefusal::NeedsFaceId => f.write_str("This decision isn't marked reversible, so it takes Face ID: tap the Face ID button on its message."),
        }
    }
}

fn text_fits(what: &str, text: &str) -> Result<(), String> {
    let n = text.chars().count();
    if text.trim().is_empty() || n > MAX_TEXT {
        Err(format!(
            "{what} is empty or longer than {MAX_TEXT} characters"
        ))
    } else {
        Ok(())
    }
}

/// A button's text or a label's part: 1 to `MAX_SHORT` characters, nothing
/// `lists::clean` would take out.
fn short(what: &str, s: &str) -> Result<(), String> {
    if s.is_empty() || s.chars().count() > MAX_SHORT || clean(s) != s {
        Err(format!(
            "{what} is empty, longer than {MAX_SHORT} characters or not printable as given"
        ))
    } else {
        Ok(())
    }
}
