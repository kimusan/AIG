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
    /// The CLI asked the host (AIG) to decide a tool call: the
    /// `control_request`/`can_use_tool` protocol used when a call matches no
    /// allow/deny rule (`--permission-prompts host`, the CLI default in
    /// stream-json mode). The CLI blocks until the host answers with
    /// [`permission_response_line`].
    PermissionRequest {
        request_id: String,
        tool_name: String,
        input: Value,
        /// Suggested permission-rule updates the CLI offers (may be empty).
        suggestions: Vec<Value>,
        /// The full `control_request` line, for the card's raw view.
        raw: Value,
    },
    /// A `control_request` subtype AIG doesn't handle (hook_callback,
    /// mcp_message, future ones). The host must still answer — the CLI
    /// blocks on every control request — so the UI layer sends an error
    /// response via [`control_error_line`].
    UnsupportedControlRequest {
        request_id: String,
        subtype: String,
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

/// Host answer to a [`AppEvent::PermissionRequest`]: allow the call (with
/// the original or an edited input) or deny it with a message the model
/// sees as the tool result.
#[derive(Debug, Clone, PartialEq)]
pub enum PermissionDecision {
    Allow { updated_input: Value },
    Deny { message: String },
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
        // SDK control protocol: the CLI asks the host to decide something
        // and blocks until a control_response arrives on stdin. Never let
        // these fall into the Unknown-entry path — an unanswered request
        // would hang the session.
        "control_request" => {
            let request_id = v
                .get("request_id")
                .and_then(|s| s.as_str())
                .unwrap_or_default()
                .to_string();
            match v.pointer("/request/subtype").and_then(|s| s.as_str()) {
                Some("can_use_tool") => {
                    vec![AppEvent::PermissionRequest {
                        request_id,
                        tool_name: v
                            .pointer("/request/tool_name")
                            .and_then(|s| s.as_str())
                            .unwrap_or_default()
                            .to_string(),
                        input: v
                            .pointer("/request/input")
                            .cloned()
                            .unwrap_or_else(|| serde_json::json!({})),
                        suggestions: v
                            .pointer("/request/permission_suggestions")
                            .and_then(|s| s.as_array())
                            .cloned()
                            .unwrap_or_default(),
                        raw: v,
                    }]
                }
                Some(subtype) => vec![AppEvent::UnsupportedControlRequest {
                    request_id,
                    subtype: subtype.to_string(),
                }],
                None => Vec::new(),
            }
        }
        _ => vec![AppEvent::Entry(entry)],
    }
}

/// Build the user-turn stdin line for the driver.
/// An image attached to a user turn (roadmap 10): the API media type,
/// base64-encoded bytes, and the original file name (display only —
/// never sent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageAttachment {
    pub media_type: String,
    pub data_b64: String,
    pub name: String,
}

pub fn user_turn_line(text: &str) -> String {
    let mut obj = serde_json::Map::new();
    let mut msg = serde_json::Map::new();
    msg.insert("role".into(), Value::String("user".into()));
    msg.insert("content".into(), Value::String(text.into()));
    obj.insert("type".into(), Value::String("user".into()));
    obj.insert("message".into(), Value::Object(msg));
    Value::Object(obj).to_string()
}

/// A user turn with attached images (roadmap 10): the message content
/// becomes a block array — a text block first (when there is text),
/// then one base64 image block per attachment, matching the Anthropic
/// API image source shape. Without images this is exactly
/// [`user_turn_line`].
pub fn user_turn_line_with_images(text: &str, images: &[ImageAttachment]) -> String {
    if images.is_empty() {
        return user_turn_line(text);
    }
    let mut blocks: Vec<Value> = Vec::with_capacity(images.len() + 1);
    if !text.is_empty() {
        let mut b = serde_json::Map::new();
        b.insert("type".into(), Value::String("text".into()));
        b.insert("text".into(), Value::String(text.into()));
        blocks.push(Value::Object(b));
    }
    for img in images {
        let mut source = serde_json::Map::new();
        source.insert("type".into(), Value::String("base64".into()));
        source.insert("media_type".into(), Value::String(img.media_type.clone()));
        source.insert("data".into(), Value::String(img.data_b64.clone()));
        let mut b = serde_json::Map::new();
        b.insert("type".into(), Value::String("image".into()));
        b.insert("source".into(), Value::Object(source));
        blocks.push(Value::Object(b));
    }
    let mut obj = serde_json::Map::new();
    let mut msg = serde_json::Map::new();
    msg.insert("role".into(), Value::String("user".into()));
    msg.insert("content".into(), Value::Array(blocks));
    obj.insert("type".into(), Value::String("user".into()));
    obj.insert("message".into(), Value::Object(msg));
    Value::Object(obj).to_string()
}

/// An MCP server reported by a live session's init message, with the
/// tools it exposed (§8 MCP tab). Parsed leniently: entries are either
/// plain server names or objects with name/status/tools keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveMcpServer {
    pub name: String,
    /// Connection status as the CLI reports it ("connected", …).
    pub status: Option<String>,
    pub tools: Vec<String>,
}

/// Extract `mcp_servers` from an init message's raw JSON. Each entry
/// may be a string, or an object with `name` and a `tools` array whose
/// items are strings or objects with a `name` key. Anything
/// unrecognizable is skipped rather than guessed at.
pub fn parse_init_mcp_servers(raw: &Value) -> Vec<LiveMcpServer> {
    let Some(list) = raw.get("mcp_servers").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in list {
        match entry {
            Value::String(name) => out.push(LiveMcpServer {
                name: name.clone(),
                status: None,
                tools: Vec::new(),
            }),
            Value::Object(obj) => {
                let Some(name) = obj.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                let status = obj
                    .get("status")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let tools = obj
                    .get("tools")
                    .and_then(|v| v.as_array())
                    .map(|tools| {
                        tools
                            .iter()
                            .filter_map(|t| match t {
                                Value::String(s) => Some(s.clone()),
                                Value::Object(o) => o
                                    .get("name")
                                    .and_then(|n| n.as_str())
                                    .map(|n| n.to_string()),
                                _ => None,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                out.push(LiveMcpServer {
                    name: name.to_string(),
                    status,
                    tools,
                });
            }
            _ => {}
        }
    }
    out
}

/// Build the stdin `control_response` line answering a permission request.
/// Wire format (matches the official agent SDKs):
/// `{"type":"control_response","response":{"subtype":"success","request_id":
///   "…","response":{"behavior":"allow","updatedInput":{…}}}}` — deny carries
/// `{"behavior":"deny","message":"…"}` instead. `updatedInput` is always
/// sent on allow (older CLIs reject its omission).
pub fn permission_response_line(request_id: &str, decision: &PermissionDecision) -> String {
    let response = match decision {
        PermissionDecision::Allow { updated_input } => serde_json::json!({
            "behavior": "allow",
            "updatedInput": updated_input,
        }),
        PermissionDecision::Deny { message } => serde_json::json!({
            "behavior": "deny",
            "message": message,
        }),
    };
    serde_json::json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request_id,
            "response": response,
        },
    })
    .to_string()
}

/// Build the stdin `control_response` line that rejects a control request
/// AIG cannot handle — the CLI unblocks and treats it as a failed handler.
pub fn control_error_line(request_id: &str, error: &str) -> String {
    serde_json::json!({
        "type": "control_response",
        "response": {
            "subtype": "error",
            "request_id": request_id,
            "error": error,
        },
    })
    .to_string()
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

    /// Image turns go out as a content block array (text first, then
    /// base64 image sources); without images the plain string shape is
    /// kept bit-for-bit.
    #[test]
    fn user_turn_image_blocks_shape() {
        let img = ImageAttachment {
            media_type: "image/png".into(),
            data_b64: "aGk=".into(),
            name: "dot.png".into(),
        };
        let s = user_turn_line_with_images("look", &[img]);
        let v: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["type"], "user");
        let content = &v["message"]["content"];
        assert!(content.is_array(), "content must be a block array");
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[0]["text"], "look");
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["source"]["type"], "base64");
        assert_eq!(content[1]["source"]["media_type"], "image/png");
        assert_eq!(content[1]["source"]["data"], "aGk=");
        // The file name is display-only: never on the wire.
        assert!(s.find("dot.png").is_none());

        // No text, only images: no empty text block.
        let s = user_turn_line_with_images(
            "",
            &[ImageAttachment {
                media_type: "image/jpeg".into(),
                data_b64: "aGk=".into(),
                name: "x.jpg".into(),
            }],
        );
        let v: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["message"]["content"].as_array().unwrap().len(), 1);
        assert_eq!(v["message"]["content"][0]["type"], "image");

        // No images: identical to the plain turn.
        assert_eq!(
            user_turn_line_with_images("hello", &[]),
            user_turn_line("hello")
        );
    }

    /// The init mcp_servers list parses leniently: strings, objects
    /// with name/status/tools, tool items as strings or objects.
    #[test]
    fn init_mcp_servers_parse_leniently() {
        let raw: Value = serde_json::json!({
            "mcp_servers": [
                "plain-name",
                {
                    "name": "github",
                    "status": "connected",
                    "tools": ["create_issue", {"name": "search_repos", "description": "x"}]
                },
                {"status": "orphan"},
                42
            ]
        });
        let servers = parse_init_mcp_servers(&raw);
        assert_eq!(servers.len(), 2);
        assert_eq!(
            servers[0],
            LiveMcpServer {
                name: "plain-name".into(),
                status: None,
                tools: vec![],
            }
        );
        assert_eq!(
            servers[1],
            LiveMcpServer {
                name: "github".into(),
                status: Some("connected".into()),
                tools: vec!["create_issue".into(), "search_repos".into()],
            }
        );
        // Missing / non-array mcp_servers: empty, never a panic.
        assert!(parse_init_mcp_servers(&serde_json::json!({})).is_empty());
        assert!(parse_init_mcp_servers(&serde_json::json!({"mcp_servers": "x"})).is_empty());
    }

    /// A `can_use_tool` control request parses into a PermissionRequest
    /// with every field the permission card needs.
    #[test]
    fn control_request_can_use_tool() {
        let line = r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"rm -rf /tmp/x"},"permission_suggestions":[{"type":"allow","value":"Bash(rm:*)","display":"Allow rm commands"}],"tool_use_id":"t1","blocked_path":null}}"#;
        let evs = line_to_events(line);
        let AppEvent::PermissionRequest {
            request_id,
            tool_name,
            input,
            suggestions,
            ..
        } = &evs[0]
        else {
            panic!("expected PermissionRequest, got {:?}", evs[0]);
        };
        assert_eq!(request_id, "req-1");
        assert_eq!(tool_name, "Bash");
        assert_eq!(input["command"], "rm -rf /tmp/x");
        assert_eq!(suggestions.len(), 1);
        assert_eq!(suggestions[0]["value"], "Bash(rm:*)");
    }

    /// Null / missing suggestions parse to an empty list, not a crash.
    #[test]
    fn control_request_null_suggestions() {
        let line = r#"{"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool","tool_name":"Read","input":{}}}"#;
        let evs = line_to_events(line);
        assert!(matches!(
            &evs[0],
            AppEvent::PermissionRequest { suggestions, .. } if suggestions.is_empty()
        ));
    }

    /// Control subtypes AIG doesn't implement surface as Unsupported so
    /// the UI can answer with an error instead of leaving the CLI hanging.
    #[test]
    fn control_request_unknown_subtype() {
        let line = r#"{"type":"control_request","request_id":"req-2","request":{"subtype":"hook_callback","callback_id":"c1","input":{}}}"#;
        let evs = line_to_events(line);
        assert!(matches!(
            &evs[0],
            AppEvent::UnsupportedControlRequest { request_id, subtype }
                if request_id == "req-2" && subtype == "hook_callback"
        ));
    }

    /// Non-control unknown types still degrade to transcript entries.
    #[test]
    fn unknown_types_still_entries() {
        let line = r#"{"type":"future_kind","whatever":1,"sessionId":"s"}"#;
        let evs = line_to_events(line);
        assert!(matches!(&evs[0], AppEvent::Entry(_)));
    }

    /// Allow responses carry `updatedInput` (required: older CLIs reject
    /// its omission); deny responses carry the message; both nest under
    /// the control_response envelope with the request id.
    #[test]
    fn permission_response_wire_shape() {
        let allow = permission_response_line(
            "req-1",
            &PermissionDecision::Allow {
                updated_input: serde_json::json!({"command": "ls"}),
            },
        );
        let v: Value = serde_json::from_str(&allow).unwrap();
        assert_eq!(v["type"], "control_response");
        assert_eq!(v["response"]["subtype"], "success");
        assert_eq!(v["response"]["request_id"], "req-1");
        assert_eq!(v["response"]["response"]["behavior"], "allow");
        assert_eq!(v["response"]["response"]["updatedInput"]["command"], "ls");

        let deny = permission_response_line(
            "req-2",
            &PermissionDecision::Deny {
                message: "User declined".into(),
            },
        );
        let v: Value = serde_json::from_str(&deny).unwrap();
        assert_eq!(v["response"]["response"]["behavior"], "deny");
        assert_eq!(v["response"]["response"]["message"], "User declined");
        assert!(v["response"]["response"].get("updatedInput").is_none());
    }

    /// Error responses use the error envelope the SDKs send for unhandled
    /// control requests.
    #[test]
    fn control_error_wire_shape() {
        let s = control_error_line("req-3", "unsupported");
        let v: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["type"], "control_response");
        assert_eq!(v["response"]["subtype"], "error");
        assert_eq!(v["response"]["request_id"], "req-3");
        assert_eq!(v["response"]["error"], "unsupported");
    }
}
