//! Session export: transcript entries → standalone Markdown document.

use crate::sessions::{TranscriptContent, TranscriptEntry, UserContent};

/// Render a transcript as a self-contained Markdown file.
pub fn export_markdown(title: &str, entries: &[TranscriptEntry]) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {title}\n\n"));
    for e in entries {
        match (&e.kind, &e.content) {
            (crate::MessageKind::User, Some(TranscriptContent::User(UserContent::Text(t)))) => {
                out.push_str("## 🧑 User\n\n");
                out.push_str(t);
                out.push_str("\n\n---\n\n");
            }
            (crate::MessageKind::Assistant, Some(TranscriptContent::Assistant(blocks))) => {
                let model = e
                    .model_or_usertype
                    .as_deref()
                    .map(|m| format!(" ({m})"))
                    .unwrap_or_default();
                out.push_str(&format!("## 🤖 Assistant{model}\n\n"));
                for b in blocks {
                    match b {
                        crate::ContentBlock::Text(t) => {
                            out.push_str(t);
                            out.push_str("\n\n");
                        }
                        crate::ContentBlock::Thinking(t) => {
                            out.push_str("<details>\n<summary>Thinking</summary>\n\n");
                            out.push_str(t);
                            out.push_str("\n\n</details>\n\n");
                        }
                        crate::ContentBlock::ToolUse { name, input, .. } => {
                            out.push_str(&format!("> 🔧 **{name}** `{}`\n\n", compact(input)));
                        }
                        crate::ContentBlock::ToolResult {
                            content, is_error, ..
                        } => {
                            let label = if *is_error { "Error result" } else { "Result" };
                            out.push_str(&format!(
                                "{label}:\n\n```\n{}\n```\n\n",
                                truncate(content, 4000)
                            ));
                        }
                        crate::ContentBlock::Image { media_type, .. } => {
                            out.push_str(&format!("> 🖼️ image ({media_type})\n\n"));
                        }
                        crate::ContentBlock::Error { message } => {
                            out.push_str(&format!("> ⚠️ **Turn failed:** {message}\n\n"));
                        }
                        crate::ContentBlock::Unknown(v) => {
                            out.push_str(&format!("```\n{}\n```\n\n", v));
                        }
                    }
                }
                out.push_str("---\n\n");
            }
            (crate::MessageKind::Summary, Some(TranscriptContent::Summary(s))) => {
                out.push_str(&format!("> Summary: {s}\n\n"));
            }
            _ => {}
        }
    }
    out
}

fn compact(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Object(map) => map
            .iter()
            .map(|(k, v)| {
                let vs = match v {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                format!("{k}={}", truncate(&vs, 80))
            })
            .collect::<Vec<_>>()
            .join(" "),
        other => truncate(&other.to_string(), 120),
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!(
            "{}…",
            s.chars().take(n.saturating_sub(1)).collect::<String>()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::parse_line;

    #[test]
    fn exports_user_and_assistant_turns() {
        let lines = [
            r#"{"type":"user","sessionId":"s","uuid":"u1","message":{"role":"user","content":"Fix the bug"}}"#,
            r#"{"type":"assistant","sessionId":"s","uuid":"a1","message":{"role":"assistant","model":"m1","content":[{"type":"text","text":"Looking."},{"type":"tool_use","id":"t","name":"Read","input":{"file_path":"src/main.rs"}},{"type":"tool_result","tool_use_id":"t","content":"fn main() {}"}]}}"#,
            r#"{"type":"summary","summary":"Bug fix","sessionId":"s"}"#,
        ];
        let entries: Vec<_> = lines.iter().map(|l| parse_line(l)).collect();
        let md = export_markdown("Bug fix session", &entries);
        assert!(md.starts_with("# Bug fix session"));
        assert!(md.contains("## 🧑 User\n\nFix the bug"));
        assert!(md.contains("## 🤖 Assistant (m1)"));
        assert!(md.contains("Looking."));
        assert!(md.contains("🔧 **Read** `file_path=src/main.rs`"));
        assert!(md.contains("```\nfn main() {}\n```"));
        assert!(md.contains("> Summary: Bug fix"));
    }
}
