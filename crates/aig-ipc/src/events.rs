//! Normalized event model shared by the live driver and the replay path.

use serde_json::Value;

use aig_core::TranscriptEntry;

/// Everything the driver can report to the UI.
#[derive(Debug, Clone)]
pub enum AppEvent {
    /// stream-json init/system message: session id, tools, model, mcp servers…
    SessionStarted {
        session_id: String,
        raw: Value,
    },
    /// A complete transcript entry (assistant turn, tool_use/tool_result…).
    Entry(TranscriptEntry),
    /// Streaming text delta (only with --include-partial-messages).
    Delta {
        text: String,
    },
    /// End-of-turn result: cost, usage, duration.
    TurnFinished {
        cost_usd: Option<f64>,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        duration_ms: Option<f64>,
        raw: Value,
    },
    SystemNotice {
        text: String,
    },
    /// Process exited (cleanly or not).
    Exited {
        success: bool,
        stderr_tail: String,
    },
    Error {
        message: String,
    },
}

/// Convert a raw stream-json line into [`AppEvent`]s (usually one, sometimes
/// zero). Lenient: unknown types become `Entry(TranscriptEntry { kind: Unknown })`
/// which the UI renders as collapsible raw JSON.
pub fn line_to_events(line: &str) -> Vec<AppEvent> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return vec![AppEvent::SystemNotice {
            text: format!("unparseable stream line: {line}"),
        }];
    };
    let entry = aig_core::sessions::parse_line(line);
    match v.get("type").and_then(|t| t.as_str()).unwrap_or("") {
        "system" => match v.get("subtype").and_then(|s| s.as_str()) {
            Some("init") => vec![AppEvent::SessionStarted {
                session_id: v
                    .get("session_id")
                    .and_then(|s| s.as_str())
                    .unwrap_or_default()
                    .to_string(),
                raw: v,
            }],
            _ => vec![AppEvent::Entry(entry)],
        },
        "assistant" | "user" | "summary" => vec![AppEvent::Entry(entry)],
        "result" => vec![AppEvent::TurnFinished {
            cost_usd: v
                .get("total_cost_usd")
                .and_then(|c| c.as_f64())
                .or_else(|| v.get("cost_usd").and_then(|c| c.as_f64())),
            input_tokens: v
                .get("usage")
                .and_then(|u| u.get("input_tokens"))
                .and_then(|t| t.as_u64()),
            output_tokens: v
                .get("usage")
                .and_then(|u| u.get("output_tokens"))
                .and_then(|t| t.as_u64()),
            duration_ms: v.get("duration_ms").and_then(|d| d.as_f64()),
            raw: v,
        }],
        "stream_event" => {
            // partial message deltas
            let delta = v
                .pointer("/event/delta/text")
                .and_then(|t| t.as_str())
                .unwrap_or("");
            if delta.is_empty() {
                Vec::new()
            } else {
                vec![AppEvent::Delta {
                    text: delta.to_string(),
                }]
            }
        }
        _ => vec![AppEvent::Entry(entry)],
    }
}

/// Build the user-turn stdin line for the driver.
pub fn user_turn_line(text: &str) -> String {
    let mut obj = serde_json::Map::new();
    let mut msg = serde_json::Map::new();
    msg.insert("role".into(), Value::String("user".into()));
    msg.insert("content".into(), Value::String(text.into()));
    obj.insert("type".into(), Value::String("user".into()));
    obj.insert("message".into(), Value::Object(msg));
    Value::Object(obj).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use aig_core::{ContentBlock, MessageKind};

    #[test]
    fn init_line() {
        let line = r#"{"type":"system","subtype":"init","session_id":"abc","model":"claude-sonnet-4-5","cwd":"/tmp"}"#;
        let evs = line_to_events(line);
        assert!(
            matches!(&evs[0], AppEvent::SessionStarted { session_id, .. } if session_id == "abc")
        );
    }

    #[test]
    fn result_line() {
        let line = r#"{"type":"result","subtype":"success","total_cost_usd":0.012,"usage":{"input_tokens":100,"output_tokens":50},"duration_ms":4200.0}"#;
        let evs = line_to_events(line);
        let AppEvent::TurnFinished {
            cost_usd,
            input_tokens,
            output_tokens,
            ..
        } = &evs[0]
        else {
            panic!("expected TurnFinished");
        };
        assert_eq!(*cost_usd, Some(0.012));
        assert_eq!(*input_tokens, Some(100));
        assert_eq!(*output_tokens, Some(50));
    }

    #[test]
    fn assistant_line_becomes_entry() {
        let line = r#"{"type":"assistant","message":{"role":"assistant","model":"m","content":[{"type":"text","text":"hi"}]},"uuid":"x","sessionId":"s"}"#;
        let evs = line_to_events(line);
        let AppEvent::Entry(e) = &evs[0] else {
            panic!("expected entry")
        };
        assert_eq!(e.kind, MessageKind::Assistant);
        let Some(aig_core::TranscriptContent::Assistant(blocks)) = &e.content else {
            panic!();
        };
        assert!(matches!(&blocks[0], ContentBlock::Text(t) if t == "hi"));
    }

    #[test]
    fn stream_delta() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hel"}}}"#;
        let evs = line_to_events(line);
        assert!(matches!(&evs[0], AppEvent::Delta { text } if text == "Hel"));
    }

    #[test]
    fn user_turn_shape() {
        let s = user_turn_line("hello");
        let v: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["type"], "user");
        assert_eq!(v["message"]["role"], "user");
        assert_eq!(v["message"]["content"], "hello");
    }
}
