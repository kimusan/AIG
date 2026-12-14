//! opencode API data → the shared aig-core model.
//!
//! Everything downstream (viewer, folding, diffs, export, dashboard)
//! renders the shared model, so these conversions are the whole
//! rendering integration: sessions become
//! [`aig_core::SessionSummary`]s tagged [`aig_core::Backend::Opencode`],
//! messages become [`aig_core::TranscriptEntry`]s with the same content
//! blocks claude transcripts use.

use std::collections::BTreeMap;
use std::path::PathBuf;

use aig_core::{
    Backend, ContentBlock, MessageKind, ProjectInfo, SessionStats, SessionSummary,
    TranscriptContent, TranscriptEntry, UserContent,
};
use serde_json::Value;

use crate::model::{ms_to_iso, OcMessage, OcProject, OcSession};

/// One opencode session → a shared summary.
///
/// `file_path` becomes an `opencode://<id>` pseudo path: there is no
/// transcript file (sessions live in the service's own database), the
/// pseudo path is display-only, and deletion goes through the API.
/// `modified` is fed from the session's idle/busy times so the shared
/// is_live() logic (live badge, delete refusal) works unchanged: a
/// session whose busy time is newer than its idle time has a turn
/// running right now.
pub fn session_summary(s: &OcSession, projects: &[OcProject]) -> SessionSummary {
    let project_path = projects
        .iter()
        .find(|p| p.id == s.project_id)
        .map(|p| PathBuf::from(&p.canonical));
    let tokens = s.tokens.clone().unwrap_or_default();
    let running = match (s.time.busy, s.time.idle) {
        (Some(busy), Some(idle)) => busy > idle,
        (Some(_), None) => true,
        _ => false,
    };
    let modified = if running {
        Some(std::time::SystemTime::now())
    } else {
        s.time
            .idle
            .or(s.time.updated)
            .map(|ms| std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms.max(0) as u64))
    };
    SessionSummary {
        file_path: PathBuf::from(format!("opencode://{}", s.id)),
        session_id: s.id.clone(),
        backend: Backend::Opencode,
        project_path,
        title: s
            .title
            .clone()
            .unwrap_or_else(|| "Untitled session".to_string()),
        first_timestamp: s.time.created.map(ms_to_iso),
        last_timestamp: s.time.updated.or(s.time.created).map(ms_to_iso),
        size_bytes: 0,
        line_count: 0,
        models: s
            .model
            .as_ref()
            .and_then(|m| m.id.clone())
            .into_iter()
            .collect(),
        git_branch: None,
        modified,
        stats: SessionStats {
            cost_usd: s.cost.unwrap_or_default(),
            input_tokens: tokens.input.unwrap_or_default(),
            output_tokens: tokens.output.unwrap_or_default(),
            cache_read_tokens: tokens
                .cache
                .as_ref()
                .and_then(|c| c.read)
                .unwrap_or_default(),
            thinking_tokens: tokens.reasoning.unwrap_or_default(),
            ..Default::default()
        },
    }
}

/// Top-level sessions grouped by project path, newest first — the same
/// shape the claude scan produces, so the sidebar renders both
/// identically. Subagent children (`parentID` set) are skipped; several
/// project IDs can share a canonical path (directory renames create
/// duplicates server-side) and merge into one group.
pub fn group_projects(sessions: &[OcSession], projects: &[OcProject]) -> Vec<ProjectInfo> {
    // canonical path → (project ids, summaries)
    let mut groups: BTreeMap<String, Vec<SessionSummary>> = BTreeMap::new();
    for s in sessions.iter().filter(|s| s.parent_id.is_none()) {
        let summary = session_summary(s, projects);
        let key = summary
            .project_path
            .as_deref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| s.project_id.clone());
        groups.entry(key).or_default().push(summary);
    }
    groups
        .into_iter()
        .map(|(canonical, mut sessions)| {
            sessions.sort_by(|a, b| b.last_timestamp.cmp(&a.last_timestamp));
            ProjectInfo {
                path: PathBuf::from(&canonical),
                // Display/scope key only (fold ids, egui ids); the
                // opencode- prefix keeps it from colliding with a claude
                // project directory of the same name.
                dir_name: format!("opencode-{canonical}"),
                sessions,
            }
        })
        .collect()
}

/// All messages of one session → shared transcript entries, oldest
/// first (the API pages ascending).
///
/// Mapping: user text → a user entry; assistant content parts → text /
/// thinking / tool-use blocks (a completed tool part also emits its
/// paired tool-result block, keyed by the part id, exactly like the
/// separate tool_result lines claude writes); unknown part types
/// degrade to raw-JSON blocks. Synthetic prompts and idle notes become
/// folded system entries, keeping their raw JSON for the raw view.
pub fn transcript_entries(msgs: &[OcMessage], session_id: &str) -> Vec<TranscriptEntry> {
    msgs.iter().map(|m| message_entry(m, session_id)).collect()
}

/// Merge a freshly fetched tail (ascending, from
/// [`crate::latest_messages`]) into the entries a view already holds.
/// Older messages never change and each message is one entry, so the
/// tail from the first overlap onward is replaced wholesale — that also
/// picks up streamed edits to the running assistant message.
///
/// `None` means the fetch can't line up with what we have (more new
/// messages than the fetch limit): the caller must do a full
/// [`crate::messages`] reload instead.
pub fn merge_tail(
    existing: &[TranscriptEntry],
    fetched: &[TranscriptEntry],
) -> Option<Vec<TranscriptEntry>> {
    if fetched.is_empty() {
        return Some(existing.to_vec());
    }
    let Some(pos) = existing.iter().position(|e| e.uuid == fetched[0].uuid) else {
        if existing.is_empty() {
            return Some(fetched.to_vec());
        }
        // The fetch starts after everything we hold: messages may be
        // missing in between.
        return None;
    };
    let mut merged = existing[..pos].to_vec();
    merged.extend_from_slice(fetched);
    Some(merged)
}

pub(crate) fn message_entry(m: &OcMessage, session_id: &str) -> TranscriptEntry {
    // The raw JSON is retained compacted into a string: a serde_json
    // Value costs roughly an order of magnitude more resident memory
    // than its text (a heap node per string, number and object), and a
    // big session holds thousands of entries for as long as it's open
    // — as Values that ballooned to hundreds of MB. The raw view
    // re-parses on demand (chat_ui::raw_json); nothing else reads it
    // (the claude-style meta classifiers see a string, same as they
    // see no claude "type" field in the real JSON).
    let raw = Value::String(serde_json::to_string(&m.raw).unwrap_or_default());
    let timestamp = m.time.created.map(ms_to_iso);
    let base = |kind, content| TranscriptEntry {
        kind,
        uuid: m.id.clone(),
        session_id: session_id.to_string(),
        parent_uuid: None,
        timestamp: timestamp.clone(),
        cwd: None,
        git_branch: None,
        version: None,
        is_sidechain: false,
        model_or_usertype: None,
        content,
        raw: raw.clone(),
    };
    match m.kind.as_str() {
        "user" => {
            let text = m.text.clone().unwrap_or_default();
            base(
                MessageKind::User,
                Some(TranscriptContent::User(UserContent::Text(text))),
            )
        }
        "assistant" => {
            let mut blocks = m
                .content
                .as_deref()
                .unwrap_or_default()
                .iter()
                .flat_map(part_blocks)
                .collect::<Vec<_>>();
            // A failed turn (`finish: "error"`) carries no content parts,
            // only the failure detail — without this the turn renders as
            // nothing at all and just looks interrupted.
            if m.finish.as_deref() == Some("error") || m.error.is_some() {
                blocks.push(ContentBlock::Error {
                    message: m
                        .error
                        .as_ref()
                        .and_then(|e| e.message.clone())
                        .or_else(|| m.error.as_ref().and_then(|e| e.kind.clone()))
                        .unwrap_or_else(|| "unknown provider error".into()),
                });
            }
            let mut e = base(
                MessageKind::Assistant,
                Some(TranscriptContent::Assistant(blocks)),
            );
            e.model_or_usertype = m.model.as_ref().and_then(|mo| mo.id.clone());
            e
        }
        // Synthetic system prompts and idle/outcome notes are CLI-internal
        // bookkeeping: folded system cards with the raw JSON available.
        _ => base(MessageKind::System, None),
    }
}

/// One assistant content part → content blocks (a completed tool part
/// yields its use AND its result).
fn part_blocks(part: &Value) -> Vec<ContentBlock> {
    match part.get("type").and_then(Value::as_str) {
        Some("text") => vec![ContentBlock::Text(
            part.get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        )],
        Some("reasoning") => vec![ContentBlock::Thinking(
            part.get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        )],
        Some("tool") => {
            let id = part.get("id").and_then(Value::as_str).unwrap_or_default();
            let name = part.get("name").and_then(Value::as_str).unwrap_or_default();
            let state = part.get("state").cloned().unwrap_or(Value::Null);
            let status = state.get("status").and_then(Value::as_str).unwrap_or("");
            let input = state.get("input").cloned().unwrap_or(Value::Null);
            let mut blocks = vec![ContentBlock::ToolUse {
                id: id.to_string(),
                name: name.to_string(),
                input,
            }];
            // Running tools have no output yet; finished ones carry their
            // result as content parts (or an error message).
            if status == "completed" || status == "error" {
                let content = tool_result_text(&state);
                blocks.push(ContentBlock::ToolResult {
                    tool_use_id: id.to_string(),
                    content,
                    is_error: status == "error",
                });
            }
            blocks
        }
        _ => vec![ContentBlock::Unknown(part.clone())],
    }
}

/// The text of a finished tool part's output: its content parts joined,
/// falling back to an error message field.
fn tool_result_text(state: &Value) -> String {
    if let Some(parts) = state.get("content").and_then(Value::as_array) {
        let joined = parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n");
        if !joined.is_empty() {
            return joined;
        }
    }
    state
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}
