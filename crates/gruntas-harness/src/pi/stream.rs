//! pi's RPC session events (pi 1.10's `docs/json.md`) as the engine's
//! events, keeping `engine`'s rules: each item announced before its
//! deltas and completed once; a `ResponseCompleted` after the items of one
//! assistant message, naming them in order.
//!
//! - An assistant message streams its text and thinking as deltas
//!   (`message_update`), and is completed from `message_end`, pi's
//!   authoritative copy: text, reasoning and tool calls in its order.
//! - A tool's result is its `toolResult` message's `message_end`.
//! - A user message pi delivers mid-run is a steer the engine sent, taken
//!   now; the engine reports it itself (`Translate::user`), with its origin.
//! - An assistant message that ended aborted or in error completes its text
//!   and reasoning, never a half-made tool call.

use crate::engine::EngineEvent;
use crate::protocol::{Delta, Item, ItemKind, Usage};
use serde_json::Value;
use std::collections::BTreeMap;

/// One turn's translation.
#[derive(Debug, Default)]
pub struct Translate {
    turn: String,
    next: usize,
    /// The assistant message streaming now: its blocks' item ids by pi's
    /// `contentIndex`, with their kinds.
    open: BTreeMap<u64, (String, ItemKind)>,
}

/// What an assistant message said about how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub stop_reason: String,
    pub error: Option<String>,
}

impl Translate {
    pub fn new(turn: &str) -> Translate {
        Translate {
            turn: turn.to_string(),
            ..Translate::default()
        }
    }

    fn id(&mut self) -> String {
        self.next += 1;
        format!("pi-{}-{}", self.turn, self.next)
    }

    /// An item for something the engine itself reports (a steer taken).
    pub fn user(&mut self, item: Item) -> Vec<EngineEvent> {
        let id = self.id();
        vec![
            EngineEvent::ItemStarted {
                item_id: id.clone(),
                kind: item.kind(),
            },
            EngineEvent::ItemCompleted { item_id: id, item },
        ]
    }

    /// One of pi's records: the events it makes, and how the assistant
    /// message it completed ended, when it completed one.
    pub fn record(&mut self, r: &Value) -> (Vec<EngineEvent>, Option<Ended>) {
        match r["type"].as_str() {
            Some("message_start") if r["message"]["role"] == "assistant" => {
                self.open.clear();
                (Vec::new(), None)
            }
            Some("message_update") => (self.update(&r["assistantMessageEvent"]), None),
            Some("message_end") => match r["message"]["role"].as_str() {
                Some("assistant") => {
                    let (evs, ended) = self.assistant(&r["message"]);
                    (evs, Some(ended))
                }
                Some("toolResult") => (self.tool_result(&r["message"]), None),
                _ => (Vec::new(), None),
            },
            _ => (Vec::new(), None),
        }
    }

    fn update(&mut self, e: &Value) -> Vec<EngineEvent> {
        let index = e["contentIndex"].as_u64().unwrap_or(0);
        let mut out = Vec::new();
        let (kind, delta) = match e["type"].as_str() {
            Some("text_delta") => (
                ItemKind::AssistantText,
                Delta::Text {
                    text: e["delta"].as_str().unwrap_or_default().to_string(),
                },
            ),
            Some("thinking_delta") => (
                ItemKind::Reasoning,
                Delta::Text {
                    text: e["delta"].as_str().unwrap_or_default().to_string(),
                },
            ),
            Some("toolcall_start") => {
                let kind = ItemKind::ToolCall {
                    call_id: e["id"].as_str().unwrap_or_default().to_string(),
                    name: e["toolName"].as_str().unwrap_or_default().to_string(),
                };
                self.open_block(index, kind, &mut out);
                return out;
            }
            Some("toolcall_delta") => match self.open.get(&index) {
                Some((id, ItemKind::ToolCall { .. })) => {
                    out.push(EngineEvent::ItemDelta {
                        item_id: id.clone(),
                        delta: Delta::ToolInput {
                            partial_json: e["delta"].as_str().unwrap_or_default().to_string(),
                        },
                    });
                    return out;
                }
                _ => return out,
            },
            _ => return out,
        };
        let id = self.open_block(index, kind, &mut out);
        out.push(EngineEvent::ItemDelta { item_id: id, delta });
        out
    }

    /// The block at `index`'s item id, announced the first time.
    fn open_block(&mut self, index: u64, kind: ItemKind, out: &mut Vec<EngineEvent>) -> String {
        if let Some((id, k)) = self.open.get(&index)
            && std::mem::discriminant(k) == std::mem::discriminant(&kind)
        {
            return id.clone();
        }
        let id = self.id();
        out.push(EngineEvent::ItemStarted {
            item_id: id.clone(),
            kind: kind.clone(),
        });
        self.open.insert(index, (id.clone(), kind));
        id
    }

    fn assistant(&mut self, m: &Value) -> (Vec<EngineEvent>, Ended) {
        let stop_reason = m["stopReason"].as_str().unwrap_or_default().to_string();
        let whole = !matches!(stop_reason.as_str(), "aborted" | "error");
        let mut out = Vec::new();
        let mut ids = Vec::new();
        for (i, block) in m["content"].as_array().into_iter().flatten().enumerate() {
            let item = match block["type"].as_str() {
                Some("text") => Item::AssistantText {
                    text: block["text"].as_str().unwrap_or_default().to_string(),
                },
                Some("thinking") => Item::Reasoning {
                    text: block["thinking"].as_str().unwrap_or_default().to_string(),
                    blob: None,
                },
                Some("toolCall") if whole => Item::ToolCall {
                    call_id: block["id"].as_str().unwrap_or_default().to_string(),
                    name: block["name"].as_str().unwrap_or_default().to_string(),
                    input: if block["arguments"].is_object() {
                        block["arguments"].clone()
                    } else {
                        Value::Object(Default::default())
                    },
                },
                _ => continue,
            };
            let id = self.open_block(i as u64, item.kind(), &mut out);
            out.push(EngineEvent::ItemCompleted {
                item_id: id.clone(),
                item,
            });
            ids.push(id);
        }
        self.open.clear();
        let model = m["responseModel"]
            .as_str()
            .or(m["model"].as_str())
            .unwrap_or_default()
            .to_string();
        out.push(EngineEvent::ResponseCompleted {
            response_id: m["responseId"].as_str().map(String::from),
            model,
            usage: usage(&m["usage"]),
            stop_reason: Some(stop_reason.clone()).filter(|s| !s.is_empty()),
            item_ids: ids,
        });
        let error = m["errorMessage"].as_str().map(String::from);
        (out, Ended { stop_reason, error })
    }

    fn tool_result(&mut self, m: &Value) -> Vec<EngineEvent> {
        let output = m["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["type"] == "text")
            .filter_map(|c| c["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let item = Item::ToolResult {
            call_id: m["toolCallId"].as_str().unwrap_or_default().to_string(),
            output,
            is_error: m["isError"] == true,
            images: Vec::new(),
        };
        self.user(item)
    }
}

/// pi's usage, priced the five ways: pi counts reasoning inside output.
pub fn usage(u: &Value) -> Usage {
    let n = |k: &str| u[k].as_i64().unwrap_or(0);
    Usage {
        input_tokens: n("input"),
        output_tokens: n("output"),
        cache_read_tokens: n("cacheRead"),
        cache_write_tokens: n("cacheWrite"),
        reasoning_tokens: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn all(t: &mut Translate, records: &[Value]) -> Vec<EngineEvent> {
        records.iter().flat_map(|r| t.record(r).0).collect()
    }

    /// A streamed answer: announced, its deltas, completed from pi's own
    /// copy, then the response naming it.
    #[test]
    fn a_streamed_answer_is_announced_then_completed_once() {
        let mut t = Translate::new("t1");
        let evs = all(
            &mut t,
            &[
                json!({"type": "message_start", "message": {"role": "assistant", "content": []}}),
                json!({"type": "message_update", "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": "Hel"}}),
                json!({"type": "message_update", "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": "lo"}}),
                json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "Hello"}], "model": "m", "usage": {"input": 3, "output": 2, "cacheRead": 1, "cacheWrite": 0}, "stopReason": "stop"}}),
            ],
        );
        assert_eq!(
            evs.iter()
                .filter(|e| matches!(e, EngineEvent::ItemStarted { .. }))
                .count(),
            1
        );
        assert!(matches!(
            &evs[0],
            EngineEvent::ItemStarted {
                kind: ItemKind::AssistantText,
                ..
            }
        ));
        assert!(
            matches!(&evs[3], EngineEvent::ItemCompleted { item: Item::AssistantText { text }, .. } if text == "Hello")
        );
        let EngineEvent::ResponseCompleted {
            usage,
            item_ids,
            model,
            ..
        } = &evs[4]
        else {
            panic!("{evs:?}")
        };
        assert_eq!(
            (
                usage.input_tokens,
                usage.output_tokens,
                usage.cache_read_tokens
            ),
            (3, 2, 1)
        );
        assert_eq!(item_ids.len(), 1);
        assert_eq!(model, "m");
    }

    /// A tool call and its result; an aborted message keeps no half call.
    #[test]
    fn tool_calls_and_results() {
        let mut t = Translate::new("t1");
        let evs = all(
            &mut t,
            &[
                json!({"type": "message_update", "assistantMessageEvent": {"type": "toolcall_start", "contentIndex": 0, "id": "c1", "toolName": "bash"}}),
                json!({"type": "message_update", "assistantMessageEvent": {"type": "toolcall_delta", "contentIndex": 0, "delta": "{\"command\""}}),
                json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "toolCall", "id": "c1", "name": "bash", "arguments": {"command": "ls"}}], "stopReason": "toolUse"}}),
                json!({"type": "message_end", "message": {"role": "toolResult", "toolCallId": "c1", "toolName": "bash", "content": [{"type": "text", "text": "a\nb"}], "isError": false}}),
            ],
        );
        assert!(evs.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item: Item::ToolCall { call_id, input, .. }, .. } if call_id == "c1" && input["command"] == "ls")));
        assert!(evs.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item: Item::ToolResult { output, is_error: false, .. }, .. } if output == "a\nb")));
        let mut t = Translate::new("t2");
        let (evs, ended) = t.record(&json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "par"}, {"type": "toolCall", "id": "c2", "name": "bash", "arguments": {}}], "stopReason": "aborted"}}));
        assert_eq!(ended.unwrap().stop_reason, "aborted");
        assert!(!evs.iter().any(|e| matches!(
            e,
            EngineEvent::ItemCompleted {
                item: Item::ToolCall { .. },
                ..
            }
        )));
    }
}
