//! Session transcript parsing and the project-grouped session index.
//!
//! claude-cli stores one JSONL file per session under
//! `~/.claude/projects/<encoded-cwd>/<session-uuid>.jsonl`. Each line is a
//! JSON object; the fields we care about are listed in [`RawLine`]. Unknown
//! line types and fields are tolerated: they surface as
//! [`MessageKind::Unknown`] with the raw value attached, so CLI version drift
//! degrades gracefully instead of breaking the GUI.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::paths::{decode_project_dir, ClaudePaths};

// ---------------------------------------------------------------------------
// Data model
// ---------------------------------------------------------------------------

/// Which tool owns a session (§15 multi-backend). Everything above the
/// backend boundary renders both identically; the tag decides where
/// listing/loading/deleting goes: claude = JSONL transcripts under
/// `~/.claude/projects`, opencode = the opencode V2 HTTP API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Backend {
    /// claude-cli transcripts (the original backend).
    #[default]
    Claude,
    /// opencode V2 sessions served by its background service.
    Opencode,
}

/// One content block of an assistant/user message.
#[derive(Debug, Clone)]
pub enum ContentBlock {
    Text(String),
    Thinking(String),
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        content: String,
        is_error: bool,
    },
    Image {
        media_type: String,
        data_b64: String,
    },
    /// A turn that failed at the model provider (opencode `finish:
    /// "error"` messages): the provider's error message. Rendered as an
    /// always-visible error card — a failed turn must never look like
    /// nothing happened.
    Error {
        message: String,
    },
    /// Anything we don't recognize; rendered as collapsible raw JSON.
    Unknown(Value),
}

/// How user message content arrives (string or block array).
#[derive(Debug, Clone)]
pub enum UserContent {
    Text(String),
    Blocks(Vec<ContentBlock>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    User,
    Assistant,
    System,
    Summary,
    Unknown,
}

/// A fully parsed transcript line.
#[derive(Debug, Clone)]
pub struct TranscriptEntry {
    pub kind: MessageKind,
    pub uuid: String,
    pub session_id: String,
    pub parent_uuid: Option<String>,
    pub timestamp: Option<String>,
    pub cwd: Option<String>,
    pub git_branch: Option<String>,
    pub version: Option<String>,
    pub is_sidechain: bool,
    /// assistant: model name; user: `external` for real user turns
    pub model_or_usertype: Option<String>,
    /// Parsed content for user/assistant lines.
    pub content: Option<TranscriptContent>,
    /// The raw JSON line, kept for the "raw view" fallback and re-parsing.
    pub raw: Value,
}

#[derive(Debug, Clone)]
pub enum TranscriptContent {
    User(UserContent),
    Assistant(Vec<ContentBlock>),
    /// summary-type lines carry a short conversation title
    Summary(String),
}

/// Lightweight per-line view used to build the session index quickly.
#[derive(Debug, Clone)]
pub struct MessageEntry {
    pub byte_offset: u64,
    pub kind: MessageKind,
    pub timestamp: Option<String>,
}

/// Session metadata shown in the browser sidebar.
#[derive(Debug, Clone, Default)]
pub struct SessionSummary {
    pub file_path: PathBuf,
    pub session_id: String,
    /// Which tool wrote this session; decides how it is listed, loaded
    /// and deleted ([`Backend`]).
    pub backend: Backend,
    /// Authoritative project path (from the `cwd` field; falls back to a
    /// heuristic decode of the directory name).
    pub project_path: Option<PathBuf>,
    pub title: String,
    pub first_timestamp: Option<String>,
    pub last_timestamp: Option<String>,
    pub size_bytes: u64,
    pub line_count: u64,
    pub models: Vec<String>,
    pub git_branch: Option<String>,
    /// File modification time, for "live" detection.
    pub modified: Option<std::time::SystemTime>,
    /// Usage analytics extracted from the transcript in the same scan
    /// pass (`result` lines and `tool_use` blocks).
    pub stats: SessionStats,
}

/// Per-session usage analytics, extracted while scanning the transcript
/// (the dashboard aggregates these across sessions).
///
/// Two sources, in order of authority:
/// 1. `cost-state` lines — the CLI's own cumulative accounting for the
///    session (`totalCostUSD`, `modelUsage`, `totalLinesAdded/Removed`),
///    present in transcripts written by recent CLI versions.
/// 2. `result` lines (one per completed turn, live `--output-format
///    stream-json` runs) and `tool_use` blocks, which also cover older
///    transcripts.
#[derive(Debug, Clone, Default)]
pub struct SessionStats {
    /// Total cost of the session in USD.
    pub cost_usd: f64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Cached-context read tokens (prompt caching).
    pub cache_read_tokens: u64,
    /// Extended-thinking tokens (counted within the output).
    pub thinking_tokens: u64,
    /// Code lines added/removed by tools (from `cost-state`).
    pub lines_added: u64,
    pub lines_removed: u64,
    /// Completed turns (`result` lines).
    pub turns: u64,
    /// Tool calls by tool name.
    pub tool_uses: BTreeMap<String, u64>,
    /// Tasks from the session's *latest* TodoWrite state that are still
    /// open (status `pending` or `in_progress`) — the CLI's todo list is
    /// rewritten whole on every call, so the last call is the current
    /// state. 0 for sessions that never used the tool.
    pub open_todos: u64,
    /// `"YYYY-MM-DD"` → cost that day, for the cost-per-day chart.
    pub cost_by_day: BTreeMap<String, f64>,
}

/// A session counts as live while its transcript was written to very
/// recently (i.e. a claude process is actively appending).
const LIVE_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

impl SessionSummary {
    pub fn is_live(&self) -> bool {
        self.modified
            .and_then(|m| m.elapsed().ok())
            .is_some_and(|age| age < LIVE_WINDOW)
    }
}

/// A group of sessions belonging to one project folder.
#[derive(Debug, Clone)]
pub struct ProjectInfo {
    /// Decoded/authoritative project path (display).
    pub path: PathBuf,
    /// Raw directory name under `~/.claude/projects`.
    pub dir_name: String,
    pub sessions: Vec<SessionSummary>,
}

/// Index of every session found on disk, grouped by project.
#[derive(Debug, Clone, Default)]
pub struct SessionIndex {
    pub projects: Vec<ProjectInfo>,
}

impl SessionIndex {
    /// Scan `~/.claude/projects` and build the full index.
    pub fn scan(paths: &ClaudePaths) -> Self {
        let mut index = SessionIndex::default();
        let Ok(entries) = fs::read_dir(&paths.projects_dir) else {
            return index;
        };
        for dir in entries.flatten() {
            if !dir.path().is_dir() {
                continue;
            }
            let dir_name = dir.file_name().to_string_lossy().into_owned();
            let mut sessions = Vec::new();
            if let Ok(files) = fs::read_dir(dir.path()) {
                for f in files.flatten() {
                    let p = f.path();
                    if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                        if let Some(s) = summarize_session(&p, &dir_name) {
                            sessions.push(s);
                        }
                    }
                }
            }
            sessions.sort_by(|a, b| b.last_timestamp.cmp(&a.last_timestamp));
            if sessions.is_empty() {
                continue;
            }
            // Authoritative project path: prefer cwd from the newest session.
            let path = sessions
                .iter()
                .find_map(|s| s.project_path.clone())
                .unwrap_or_else(|| {
                    decode_project_dir(&dir_name).unwrap_or_else(|| PathBuf::from(&dir_name))
                });
            index.projects.push(ProjectInfo {
                path,
                dir_name,
                sessions,
            });
        }
        index
            .projects
            .sort_by(|a, b| b.path.to_string_lossy().cmp(&a.path.to_string_lossy()));
        index
    }

    pub fn total_sessions(&self) -> usize {
        self.projects.iter().map(|p| p.sessions.len()).sum()
    }
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// Lenient wire shape of one JSONL line. Unknown fields are ignored.
#[derive(Debug, Deserialize)]
#[allow(non_snake_case)]
struct RawLine {
    #[serde(default)]
    r#type: String,
    #[serde(default)]
    uuid: String,
    #[serde(default, deserialize_with = "de_opt_string")]
    parentUuid: Option<String>,
    #[serde(default, deserialize_with = "de_opt_string")]
    timestamp: Option<String>,
    #[serde(default, deserialize_with = "de_opt_string")]
    cwd: Option<String>,
    #[serde(default, deserialize_with = "de_opt_string")]
    gitBranch: Option<String>,
    #[serde(default, deserialize_with = "de_opt_string")]
    version: Option<String>,
    #[serde(default)]
    isSidechain: bool,
    #[serde(default, deserialize_with = "de_opt_string")]
    userType: Option<String>,
    #[serde(default)]
    sessionId: String,
    #[serde(default)]
    message: Option<Value>,
    #[serde(default, deserialize_with = "de_opt_string")]
    summary: Option<String>,
}

fn de_opt_string<'de, D>(d: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v: Option<Value> = Option::deserialize(d)?;
    Ok(match v {
        Some(Value::String(s)) => Some(s),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::Bool(b)) => Some(b.to_string()),
        _ => None,
    })
}

fn kind_from_str(s: &str) -> MessageKind {
    match s {
        "user" => MessageKind::User,
        "assistant" => MessageKind::Assistant,
        "system" => MessageKind::System,
        "summary" => MessageKind::Summary,
        _ => MessageKind::Unknown,
    }
}

/// How a transcript line that is not a conversation message should be
/// presented: claude-cli journals a lot of internal bookkeeping into the
/// same JSONL file (API request shapes, queue operations, attachments,
/// hook results, …) that would otherwise drown the actual conversation.
#[derive(Debug, Clone, PartialEq)]
pub enum MetaLine {
    /// Pure internal bookkeeping — not worth showing at all.
    Hidden,
    /// A one-line status note; the raw JSON stays available, folded.
    Note { title: String, body: Option<Value> },
    /// A prompt the user queued while a turn was still running.
    QueuedPrompt { content: String },
    /// A queued prompt the CLI delivered mid-turn (attachment/queued_command).
    MidTurnMessage { prompt: String },
}

/// Line types that never carry user-visible conversation content: request
/// payloads (incl. cache-control flags), file-history tracking, mode
/// switches and other CLI-internal state.
const HIDDEN_LINE_TYPES: &[&str] = &[
    "api-request",
    "api-request-blob",
    "api-request-shape",
    "atis-latch",
    "ai-title",
    "last-prompt",
    "mode",
    "permission-mode",
    "tools-used",
    "file-history-snapshot",
    "file-history-delta",
];

/// Classify a transcript line for display. Returns `None` for real
/// conversation content (user/assistant/summary lines, subagent traces,
/// malformed lines) — those keep their own presentation — and `Some` for
/// everything else, down to "render nothing" for pure bookkeeping.
pub fn meta_line(e: &TranscriptEntry) -> Option<MetaLine> {
    if e.is_sidechain {
        return None; // subagent traces keep their own presentation
    }
    let ty = e.raw.get("type").and_then(|v| v.as_str())?;
    match ty {
        "user" | "assistant" | "summary" => None,
        "system" => Some(system_meta(e)),
        "queue-operation" => Some(queue_meta(&e.raw)),
        "attachment" => attachment_meta(&e.raw),
        other if HIDDEN_LINE_TYPES.contains(&other) => Some(MetaLine::Hidden),
        _ => Some(MetaLine::Note {
            title: format!("{ty} entry"),
            body: Some(e.raw.clone()),
        }),
    }
}

fn system_meta(e: &TranscriptEntry) -> MetaLine {
    let subtype = e
        .raw
        .get("subtype")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    match subtype {
        "turn_duration" => {
            let ms = e
                .raw
                .get("durationMs")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let secs = (ms / 1000.0).round() as u64;
            MetaLine::Note {
                title: format!("turn · {secs}s"),
                body: None,
            }
        }
        "stop_hook_summary" => {
            let n = e.raw.get("hookCount").and_then(|v| v.as_u64()).unwrap_or(0);
            MetaLine::Note {
                title: format!("stop hooks · {n} ran"),
                body: Some(e.raw.clone()),
            }
        }
        _ => {
            // Older CLIs log plain system notices with a content string;
            // show the message itself instead of the wrapping JSON.
            let content = e
                .raw
                .get("content")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty());
            match content {
                Some(content) => MetaLine::Note {
                    title: content.to_string(),
                    body: None,
                },
                None => MetaLine::Note {
                    title: "system".into(),
                    body: Some(e.raw.clone()),
                },
            }
        }
    }
}

fn queue_meta(raw: &Value) -> MetaLine {
    match raw
        .get("operation")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
    {
        // The enqueue line is the one real event: a prompt was queued.
        "enqueue" => MetaLine::QueuedPrompt {
            content: raw
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
        },
        // remove/dequeue are lifecycle echoes of the enqueue above; the
        // delivered message itself shows up as a user turn or a
        // queued_command attachment.
        _ => MetaLine::Hidden,
    }
}

fn attachment_meta(raw: &Value) -> Option<MetaLine> {
    let att = raw.get("attachment")?;
    let ty = att
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("attachment");
    let note = |title: String| {
        Some(MetaLine::Note {
            title,
            body: Some(att.clone()),
        })
    };
    match ty {
        "queued_command" => Some(MetaLine::MidTurnMessage {
            prompt: att
                .get("prompt")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
        }),
        "hook_success" => note(format!(
            "hook {} ✓",
            att.get("hookName")
                .and_then(|v| v.as_str())
                .unwrap_or("hook")
        )),
        "edited_text_file" => note(format!(
            "edited {}",
            att.get("filename")
                .and_then(|v| v.as_str())
                .unwrap_or("file")
        )),
        // Context injections (environment, model, prompt snapshots, skill
        // listings, …): name what was attached, keep contents folded.
        _ => note(format!("attached {ty}")),
    }
}

/// One hook execution record found in a transcript. The CLI logs hook runs
/// as `system` lines (`subtype: stop_hook_summary` and friends) and
/// `attachment` lines (`type: hook_success` and friends); this surfaces
/// them for the hooks debug pane.
#[derive(Debug, Clone, PartialEq)]
pub struct HookActivity {
    /// Record kind: the `subtype` / attachment `type` (`hook_success`,
    /// `stop_hook_summary`, …).
    pub kind: String,
    /// Hook name when the record carries one (`hookName`).
    pub name: Option<String>,
    /// Hook event (`SessionStart`, `Stop`, …) when present.
    pub hook_event: Option<String>,
    /// The command that ran, when the record carries it.
    pub command: Option<String>,
    /// Wall-clock duration of the hook run, milliseconds.
    pub duration_ms: Option<u64>,
    /// Process exit code (0 = success).
    pub exit_code: Option<i64>,
    /// Captured stdout, when present (may be empty).
    pub stdout: Option<String>,
    /// Captured stderr, when present (may be empty).
    pub stderr: Option<String>,
    /// One-line human summary, matching what the session viewer shows.
    pub title: String,
    pub raw: Value,
}

/// Extract a hook execution record from a transcript entry, if it is one.
pub fn hook_activity(e: &TranscriptEntry) -> Option<HookActivity> {
    let ty = e.raw.get("type").and_then(|v| v.as_str())?;
    match ty {
        "system" => {
            let subtype = e
                .raw
                .get("subtype")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            if !subtype.contains("hook") {
                return None;
            }
            let title = match subtype {
                "stop_hook_summary" => {
                    let n = e.raw.get("hookCount").and_then(|v| v.as_u64()).unwrap_or(0);
                    format!("stop hooks · {n} ran")
                }
                other => other.to_string(),
            };
            // `stop_hook_summary` carries per-hook runs in `hookInfos`.
            let first_info = e
                .raw
                .get("hookInfos")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first());
            Some(HookActivity {
                kind: subtype.to_string(),
                name: None,
                hook_event: Some("Stop".to_string()),
                command: first_info
                    .and_then(|i| i.get("command"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                duration_ms: first_info
                    .and_then(|i| i.get("durationMs"))
                    .and_then(|v| v.as_u64()),
                exit_code: None,
                stdout: None,
                stderr: None,
                title,
                raw: e.raw.clone(),
            })
        }
        "attachment" => {
            let att = e.raw.get("attachment")?;
            let att_ty = att.get("type").and_then(|v| v.as_str()).unwrap_or_default();
            if !att_ty.contains("hook") {
                return None;
            }
            let name = att
                .get("hookName")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let title = match att_ty {
                "hook_success" => format!("hook {} ✓", name.as_deref().unwrap_or("hook")),
                other => other.to_string(),
            };
            Some(HookActivity {
                kind: att_ty.to_string(),
                name,
                hook_event: att
                    .get("hookEvent")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                command: att
                    .get("command")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                duration_ms: att.get("durationMs").and_then(|v| v.as_u64()),
                exit_code: att.get("exitCode").and_then(|v| v.as_i64()),
                stdout: att
                    .get("stdout")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                stderr: att
                    .get("stderr")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                title,
                raw: att.clone(),
            })
        }
        _ => None,
    }
}

/// Parse one JSONL line into a [`TranscriptEntry`]. Never fails: malformed
/// JSON becomes an `Unknown` entry carrying the raw text.
pub fn parse_line(line: &str) -> TranscriptEntry {
    let raw: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => Value::String(line.to_string()),
    };
    let Ok(parsed) = serde_json::from_value::<RawLine>(raw.clone()) else {
        return TranscriptEntry {
            kind: MessageKind::Unknown,
            uuid: String::new(),
            session_id: String::new(),
            parent_uuid: None,
            timestamp: None,
            cwd: None,
            git_branch: None,
            version: None,
            is_sidechain: false,
            model_or_usertype: None,
            content: None,
            raw,
        };
    };
    let kind = kind_from_str(&parsed.r#type);
    let content = parse_content(kind, &parsed.message, parsed.summary.as_deref());
    TranscriptEntry {
        kind,
        uuid: parsed.uuid,
        session_id: parsed.sessionId,
        parent_uuid: parsed.parentUuid,
        timestamp: parsed.timestamp,
        cwd: parsed.cwd,
        git_branch: parsed.gitBranch,
        version: parsed.version,
        is_sidechain: parsed.isSidechain,
        model_or_usertype: if kind == MessageKind::Assistant {
            parsed
                .message
                .as_ref()
                .and_then(|m| m.get("model"))
                .and_then(|v| v.as_str())
                .map(String::from)
                .or(parsed.userType)
        } else {
            parsed.userType
        },
        content,
        raw,
    }
}

fn parse_content(
    kind: MessageKind,
    message: &Option<Value>,
    summary: Option<&str>,
) -> Option<TranscriptContent> {
    match kind {
        MessageKind::Summary => summary.map(|s| TranscriptContent::Summary(s.to_string())),
        MessageKind::User => {
            let msg = message.as_ref()?;
            let content = msg.get("content")?;
            Some(TranscriptContent::User(match content {
                Value::String(s) => UserContent::Text(s.clone()),
                Value::Array(blocks) => {
                    UserContent::Blocks(blocks.iter().map(parse_block).collect())
                }
                _ => UserContent::Text(content.to_string()),
            }))
        }
        MessageKind::Assistant => {
            let msg = message.as_ref()?;
            let blocks = msg.get("content")?;
            if let Value::Array(arr) = blocks {
                Some(TranscriptContent::Assistant(
                    arr.iter().map(parse_block).collect(),
                ))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn parse_block(v: &Value) -> ContentBlock {
    let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
    match ty {
        "text" => v
            .get("text")
            .and_then(|t| t.as_str())
            .map(|s| ContentBlock::Text(s.to_string()))
            .unwrap_or_else(|| ContentBlock::Unknown(v.clone())),
        "thinking" => v
            .get("thinking")
            .and_then(|t| t.as_str())
            .map(|s| ContentBlock::Thinking(s.to_string()))
            .unwrap_or_else(|| ContentBlock::Unknown(v.clone())),
        "tool_use" => ContentBlock::ToolUse {
            id: v
                .get("id")
                .and_then(|x| x.as_str())
                .unwrap_or_default()
                .to_string(),
            name: v
                .get("name")
                .and_then(|x| x.as_str())
                .unwrap_or("tool")
                .to_string(),
            input: v.get("input").cloned().unwrap_or(Value::Null),
        },
        "tool_result" => {
            let content = match v.get("content") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Array(items)) => items
                    .iter()
                    .filter_map(|i| i.get("text").and_then(|t| t.as_str()))
                    .collect::<Vec<_>>()
                    .join("\n"),
                Some(other) => other.to_string(),
                None => String::new(),
            };
            ContentBlock::ToolResult {
                tool_use_id: v
                    .get("tool_use_id")
                    .and_then(|x| x.as_str())
                    .unwrap_or_default()
                    .to_string(),
                content,
                is_error: v.get("is_error").and_then(|x| x.as_bool()).unwrap_or(false),
            }
        }
        "image" => ContentBlock::Image {
            media_type: v
                .get("media_type")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            data_b64: v
                .get("data")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
        },
        _ => ContentBlock::Unknown(v.clone()),
    }
}

/// Load and parse a whole session transcript (all lines).
pub fn load_transcript(path: &Path) -> Vec<TranscriptEntry> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    parse_transcript_bytes(&bytes)
}

pub fn parse_transcript_bytes(bytes: &[u8]) -> Vec<TranscriptEntry> {
    let text = String::from_utf8_lossy(bytes);
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(parse_line)
        .collect()
}

/// Build a [`SessionSummary`] for one session file with a single pass.
///
/// Reads the whole file (sessions are small; lazy block parsing is a later
/// optimization) but only extracts index-relevant fields.
fn summarize_session(path: &Path, dir_name: &str) -> Option<SessionSummary> {
    let bytes = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let mut session_id = String::new();
    let mut cwd: Option<String> = None;
    let mut first_ts: Option<String> = None;
    let mut last_ts: Option<String> = None;
    let mut summary_title: Option<String> = None;
    let mut first_user_text: Option<String> = None;
    let mut models: BTreeMap<String, ()> = BTreeMap::new();
    let mut git_branch: Option<String> = None;
    let mut line_count: u64 = 0;
    let mut stats = SessionStats::default();
    // Latest `cost-state` snapshot (cumulative session totals), plus the
    // transcript day it was seen on (the line itself has no timestamp).
    let mut cost_state: Option<(SessionStats, Option<String>)> = None;

    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        line_count += 1;
        let entry = parse_line(line);
        if session_id.is_empty() {
            session_id.clone_from(&entry.session_id);
        }
        if cwd.is_none() {
            cwd = entry.cwd.clone();
        }
        if git_branch.is_none() {
            git_branch = entry.git_branch.clone();
        }
        if entry.timestamp.is_some() {
            if first_ts.is_none() {
                first_ts.clone_from(&entry.timestamp);
            }
            last_ts = entry.timestamp.clone();
        }
        if let Some(TranscriptContent::Summary(s)) = &entry.content {
            if summary_title.is_none() {
                summary_title = Some(s.clone());
            }
        }
        if let Some(TranscriptContent::Assistant(_)) = &entry.content {
            if let Some(m) = &entry.model_or_usertype {
                models.insert(m.clone(), ());
            }
        }
        // Analytics, same pass: result lines carry the turn's cost and
        // token usage; assistant tool_use blocks name the tools called.
        if entry.raw.get("type").and_then(|t| t.as_str()) == Some("result") {
            stats.turns += 1;
            let cost = entry
                .raw
                .get("total_cost_usd")
                .and_then(|c| c.as_f64())
                .or_else(|| entry.raw.get("cost_usd").and_then(|c| c.as_f64()));
            if let Some(c) = cost {
                stats.cost_usd += c;
                if let Some(day) = entry.timestamp.as_deref().and_then(|t| t.get(..10)) {
                    *stats.cost_by_day.entry(day.to_string()).or_default() += c;
                }
            }
            if let Some(u) = entry.raw.get("usage") {
                stats.input_tokens += u.get("input_tokens").and_then(|t| t.as_u64()).unwrap_or(0);
                stats.output_tokens += u.get("output_tokens").and_then(|t| t.as_u64()).unwrap_or(0);
            }
        }
        if let Some(TranscriptContent::Assistant(blocks)) = &entry.content {
            for b in blocks {
                if let ContentBlock::ToolUse { name, input, .. } = b {
                    *stats.tool_uses.entry(name.clone()).or_default() += 1;
                    // TodoWrite rewrites the whole list on every call;
                    // the latest state is the current one.
                    if name == "TodoWrite" || name == "Todo" {
                        if let Some(todos) = input.get("todos").and_then(|t| t.as_array()) {
                            stats.open_todos = todos
                                .iter()
                                .filter(|td| {
                                    !matches!(
                                        td.get("status").and_then(|s| s.as_str()),
                                        Some("completed") | Some("cancelled")
                                    )
                                })
                                .count() as u64;
                        }
                    }
                }
            }
        }
        // `cost-state` lines carry the CLI's cumulative accounting for the
        // whole session (camelCase fields); the last snapshot wins.
        if entry.raw.get("type").and_then(|t| t.as_str()) == Some("cost-state") {
            let mut snap = SessionStats {
                cost_usd: entry
                    .raw
                    .get("totalCostUSD")
                    .and_then(|v| v.as_f64())
                    .unwrap_or_default(),
                lines_added: entry
                    .raw
                    .get("totalLinesAdded")
                    .and_then(|v| v.as_u64())
                    .unwrap_or_default(),
                lines_removed: entry
                    .raw
                    .get("totalLinesRemoved")
                    .and_then(|v| v.as_u64())
                    .unwrap_or_default(),
                ..Default::default()
            };
            if let Some(tiers) = entry.raw.get("modelUsage").and_then(|m| m.as_object()) {
                for tier in tiers.values() {
                    let get = |k: &str| tier.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
                    snap.input_tokens += get("inputTokens");
                    snap.output_tokens += get("outputTokens");
                    snap.thinking_tokens += get("thinkingTokens");
                    snap.cache_read_tokens += get("cacheReadInputTokens");
                }
            }
            let day = last_ts
                .as_deref()
                .and_then(|t| t.get(..10))
                .map(String::from);
            cost_state = Some((snap, day));
        }
        if first_user_text.is_none() {
            if let Some(TranscriptContent::User(UserContent::Text(t))) = &entry.content {
                if entry.model_or_usertype.as_deref() != Some("tool_result")
                    && !t.trim().is_empty()
                    && !t.starts_with('<')
                {
                    let mut t = t.clone();
                    if t.len() > 120 {
                        t.truncate(117);
                        t.push_str("...");
                    }
                    first_user_text = Some(t.replace('\n', " "));
                }
            }
        }
    }

    if session_id.is_empty() {
        // Fall back to the file stem (UUID).
        session_id = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
    }
    if session_id.is_empty() {
        return None;
    }

    let project_path = cwd
        .clone()
        .map(PathBuf::from)
        .or_else(|| decode_project_dir(dir_name));

    let modified = fs::metadata(path).and_then(|m| m.modified()).ok();

    // `cost-state` is the CLI's own accounting and more authoritative than
    // per-turn sums; it overrides them when present (and is the only cost
    // source in plain transcripts — `result` lines only exist in live
    // stream-json output).
    if let Some((snap, day)) = cost_state {
        let has_tokens = snap.input_tokens > 0 || snap.output_tokens > 0;
        stats.cost_usd = snap.cost_usd;
        stats.lines_added = snap.lines_added;
        stats.lines_removed = snap.lines_removed;
        if has_tokens {
            stats.input_tokens = snap.input_tokens;
            stats.output_tokens = snap.output_tokens;
            stats.thinking_tokens = snap.thinking_tokens;
            stats.cache_read_tokens = snap.cache_read_tokens;
        }
        if stats.cost_by_day.is_empty() {
            if let Some(day) = day {
                stats.cost_by_day.insert(day, snap.cost_usd);
            }
        }
    }

    Some(SessionSummary {
        file_path: path.to_path_buf(),
        session_id,
        project_path,
        title: summary_title
            .or(first_user_text)
            .unwrap_or_else(|| "Untitled session".to_string()),
        first_timestamp: first_ts,
        last_timestamp: last_ts,
        size_bytes: bytes.len() as u64,
        line_count,
        models: models.into_keys().collect(),
        git_branch,
        modified,
        stats,
        // The scanner only ever sees claude-cli transcripts; opencode
        // summaries are built by the aig-opencode client.
        backend: Backend::Claude,
    })
}

// ---------------------------------------------------------------------------
// Tests (golden fixtures)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = concat!(
        r#"{"parentUuid":null,"isSidechain":false,"userType":"external","cwd":"/home/u/proj","sessionId":"s1","version":"2.0.0","gitBranch":"main","type":"user","message":{"role":"user","content":"Fix the login flake"},"uuid":"u1","timestamp":"2026-11-25T10:00:00.000Z"}"#,
        "\n",
        r#"{"parentUuid":"u1","isSidechain":false,"userType":"external","cwd":"/home/u/proj","sessionId":"s1","version":"2.0.0","type":"assistant","message":{"role":"assistant","model":"claude-sonnet-4-5","content":[{"type":"text","text":"Looking at it."},{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"src/main.rs"}}]},"uuid":"a1","timestamp":"2026-11-25T10:00:05.000Z"}"#,
        "\n",
        r#"{"parentUuid":"a1","isSidechain":false,"userType":"tool_result","sessionId":"s1","type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"fn main() {}"}]},"uuid":"u2","timestamp":"2026-11-25T10:00:06.000Z"}"#,
        "\n",
        r#"{"type":"summary","summary":"Fix login flakiness","leafUuid":"a1","sessionId":"s1"}"#,
        "\n",
        r#"{"type":"future_format","whatever":{"x":1},"sessionId":"s1"}"#,
        "\n",
    );

    #[test]
    fn hook_activity_extracts_hook_records_only() {
        let lines = [
            r#"{"type":"system","subtype":"stop_hook_summary","hookCount":2,"hookInfos":[{"command":"run-stop.sh","durationMs":1509}],"sessionId":"s1","uuid":"h1","timestamp":"2026-11-25T10:00:10.000Z"}"#,
            r#"{"type":"attachment","attachment":{"type":"hook_success","hookName":"my-hook","hookEvent":"SessionStart","command":"launcher.py --event SessionStart","durationMs":663,"exitCode":0,"stdout":"ok\n","stderr":""},"sessionId":"s1","uuid":"h2","timestamp":"2026-11-25T10:00:09.000Z"}"#,
            r#"{"type":"attachment","attachment":{"type":"environment","cwd":"/h"},"sessionId":"s1","uuid":"v1"}"#,
            r#"{"type":"system","subtype":"turn_duration","durationMs":1200,"sessionId":"s1","uuid":"h3"}"#,
            r#"{"type":"user","sessionId":"s1","uuid":"u1","message":{"role":"user","content":"hi"}}"#,
        ];
        let entries = parse_transcript_bytes(
            &lines
                .iter()
                .flat_map(|l| l.as_bytes().iter().copied().chain(std::iter::once(b'\n')))
                .collect::<Vec<u8>>(),
        );

        let a = hook_activity(&entries[0]).expect("stop_hook_summary is hook activity");
        assert_eq!(a.kind, "stop_hook_summary");
        assert_eq!(a.title, "stop hooks · 2 ran");
        assert_eq!(a.hook_event.as_deref(), Some("Stop"));
        assert_eq!(a.command.as_deref(), Some("run-stop.sh"));
        assert_eq!(a.duration_ms, Some(1509));
        assert_eq!(a.exit_code, None, "summaries carry no exit code");

        let a = hook_activity(&entries[1]).expect("hook_success is hook activity");
        assert_eq!(a.kind, "hook_success");
        assert_eq!(a.name.as_deref(), Some("my-hook"));
        assert_eq!(a.title, "hook my-hook ✓");
        assert_eq!(a.hook_event.as_deref(), Some("SessionStart"));
        assert_eq!(a.duration_ms, Some(663));
        assert_eq!(a.exit_code, Some(0));
        assert_eq!(a.stdout.as_deref(), Some("ok\n"));
        assert_eq!(a.stderr.as_deref(), Some(""));

        for e in &entries[2..] {
            assert!(
                hook_activity(e).is_none(),
                "{} must not count as hook activity",
                e.uuid
            );
        }
    }

    #[test]
    fn parses_fixture() {
        let entries = parse_transcript_bytes(FIXTURE.as_bytes());
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0].kind, MessageKind::User);
        assert_eq!(entries[1].kind, MessageKind::Assistant);
        assert_eq!(entries[3].kind, MessageKind::Summary);
        assert_eq!(entries[4].kind, MessageKind::Unknown);

        let user = entries[0].content.as_ref().unwrap();
        let TranscriptContent::User(UserContent::Text(t)) = user else {
            panic!("expected user text");
        };
        assert_eq!(t, "Fix the login flake");

        let asst = entries[1].content.as_ref().unwrap();
        let TranscriptContent::Assistant(blocks) = asst else {
            panic!("expected assistant blocks");
        };
        assert_eq!(blocks.len(), 2);
        assert!(matches!(&blocks[0], ContentBlock::Text(t) if t == "Looking at it."));
        assert!(matches!(&blocks[1], ContentBlock::ToolUse { name, .. } if name == "Read"));

        let toolres = entries[2].content.as_ref().unwrap();
        let TranscriptContent::User(UserContent::Blocks(bs)) = toolres else {
            panic!("expected tool_result blocks");
        };
        assert!(
            matches!(&bs[0], ContentBlock::ToolResult { content, is_error: false, .. } if content == "fn main() {}")
        );
    }

    #[test]
    fn summary_fields() {
        // Write fixture into a fake projects tree and scan it.
        let tmp = tempfile();
        let dir = tmp.join(".claude/projects/-home-u-proj");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("s1.jsonl"), FIXTURE).unwrap();
        let paths = ClaudePaths::with_home(&tmp);
        let index = SessionIndex::scan(&paths);
        assert_eq!(index.projects.len(), 1);
        assert_eq!(index.projects[0].path, PathBuf::from("/home/u/proj"));
        let s = &index.projects[0].sessions[0];
        assert_eq!(s.session_id, "s1");
        assert_eq!(s.title, "Fix login flakiness");
        assert_eq!(s.models, vec!["claude-sonnet-4-5".to_string()]);
        assert_eq!(s.git_branch.as_deref(), Some("main"));
        assert_eq!(s.line_count, 5);
        assert_eq!(s.stats.tool_uses.get("Read"), Some(&1));
        assert_eq!(s.stats.cost_usd, 0.0);
    }

    #[test]
    fn stats_from_cost_state_snapshot() {
        // Plain transcripts carry no `result` lines — the `cost-state`
        // snapshot is the cost/usage source (camelCase fields).
        let tmp = tempfile();
        let dir = tmp.join(".claude/projects/-home-u-proj");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("s1.jsonl"),
            concat!(
                r#"{"type":"user","sessionId":"s1","cwd":"/home/u/proj","uuid":"u1","timestamp":"2026-11-25T10:00:00.000Z","message":{"role":"user","content":"hi"}}"#,
                "\n",
                r#"{"type":"assistant","sessionId":"s1","uuid":"a1","timestamp":"2026-11-25T10:00:05.000Z","message":{"role":"assistant","model":"m","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}"#,
                "\n",
                r#"{"type":"cost-state","sessionId":"s1","totalCostUSD":0.114692,"totalLinesAdded":13,"totalLinesRemoved":2,"modelUsage":{"standard[1m]":{"inputTokens":17238,"outputTokens":2183,"thinkingTokens":40,"cacheReadInputTokens":10400,"costUSD":0.114692}}}"#,
                "\n",
            ),
        )
        .unwrap();
        let index = SessionIndex::scan(&ClaudePaths::with_home(&tmp));
        let s = &index.projects[0].sessions[0];
        assert!((s.stats.cost_usd - 0.114_692).abs() < 1e-9);
        assert_eq!(s.stats.input_tokens, 17_238);
        assert_eq!(s.stats.output_tokens, 2_183);
        assert_eq!(s.stats.thinking_tokens, 40);
        assert_eq!(s.stats.cache_read_tokens, 10_400);
        assert_eq!(s.stats.lines_added, 13);
        assert_eq!(s.stats.lines_removed, 2);
        assert_eq!(s.stats.turns, 0);
        assert_eq!(s.stats.tool_uses.get("Bash"), Some(&1));
        // The snapshot lands on the day of the activity before it (the
        // cost-state line itself carries no ISO timestamp).
        assert_eq!(s.stats.cost_by_day.get("2026-11-25"), Some(&0.114_692));
    }

    /// The CLI's todo list is rewritten whole on every TodoWrite call, so
    /// the *latest* call is the session's current state: open todos are
    /// its pending/in_progress items, and completed/cancelled ones don't
    /// count. A cost-state snapshot must not clobber the count.
    #[test]
    fn open_todos_reflect_latest_todowrite_state() {
        let tmp = tempfile();
        let dir = tmp.join(".claude/projects/-home-u-proj");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("s1.jsonl"),
            concat!(
                r#"{"type":"user","sessionId":"s1","cwd":"/home/u/proj","uuid":"u1","timestamp":"2026-11-25T10:00:00.000Z","message":{"role":"user","content":"hi"}}"#,
                "\n",
                // First list: three tasks, all open.
                r#"{"type":"assistant","sessionId":"s1","uuid":"a1","timestamp":"2026-11-25T10:00:05.000Z","message":{"role":"assistant","model":"m","content":[{"type":"tool_use","id":"t1","name":"TodoWrite","input":{"todos":[{"content":"a","status":"pending"},{"content":"b","status":"in_progress"},{"content":"c","status":"pending"}]}}]}}"#,
                "\n",
                // Second (latest) list: one completed, one in progress,
                // one cancelled → 1 open.
                r#"{"type":"assistant","sessionId":"s1","uuid":"a2","timestamp":"2026-11-25T10:00:20.000Z","message":{"role":"assistant","model":"m","content":[{"type":"tool_use","id":"t2","name":"TodoWrite","input":{"todos":[{"content":"a","status":"completed"},{"content":"b","status":"in_progress"},{"content":"c","status":"cancelled"}]}}]}}"#,
                "\n",
                // A cost-state snapshot (would zero a fresh stats struct).
                r#"{"type":"cost-state","sessionId":"s1","totalCostUSD":0.01,"totalLinesAdded":0,"totalLinesRemoved":0,"modelUsage":{}}"#,
                "\n",
            ),
        )
        .unwrap();
        let index = SessionIndex::scan(&ClaudePaths::with_home(&tmp));
        let s = &index.projects[0].sessions[0];
        assert_eq!(s.stats.open_todos, 1, "latest TodoWrite state wins");
        assert_eq!(s.stats.tool_uses.get("TodoWrite"), Some(&2));
        assert!((s.stats.cost_usd - 0.01).abs() < 1e-9);
    }

    /// Sessions without TodoWrite calls report zero open todos.
    #[test]
    fn open_todos_zero_without_tool() {
        let tmp = tempfile();
        let dir = tmp.join(".claude/projects/-home-u-proj");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("s1.jsonl"),
            concat!(
                r#"{"type":"user","sessionId":"s1","cwd":"/home/u/proj","uuid":"u1","timestamp":"2026-11-25T10:00:00.000Z","message":{"role":"user","content":"hi"}}"#,
                "\n",
                r#"{"type":"assistant","sessionId":"s1","uuid":"a1","timestamp":"2026-11-25T10:00:05.000Z","message":{"role":"assistant","model":"m","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}"#,
                "\n",
            ),
        )
        .unwrap();
        let index = SessionIndex::scan(&ClaudePaths::with_home(&tmp));
        assert_eq!(index.projects[0].sessions[0].stats.open_todos, 0);
    }

    #[test]
    fn stats_from_result_lines_sum_per_turn() {
        // Live stream-json runs emit one `result` line per turn with the
        // turn's cost; they sum, and split per day by timestamp.
        let tmp = tempfile();
        let dir = tmp.join(".claude/projects/-home-u-proj");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("s1.jsonl"),
            concat!(
                r#"{"type":"user","sessionId":"s1","cwd":"/home/u/proj","uuid":"u1","timestamp":"2026-11-24T09:00:00.000Z","message":{"role":"user","content":"hi"}}"#,
                "\n",
                r#"{"type":"result","subtype":"success","total_cost_usd":0.05,"cost_usd":0.05,"usage":{"input_tokens":100,"output_tokens":50},"sessionId":"s1","uuid":"r1","timestamp":"2026-11-24T09:00:10.000Z"}"#,
                "\n",
                r#"{"type":"result","subtype":"success","total_cost_usd":0.07,"cost_usd":0.07,"usage":{"input_tokens":200,"output_tokens":80},"sessionId":"s1","uuid":"r2","timestamp":"2026-11-25T10:00:10.000Z"}"#,
                "\n",
            ),
        )
        .unwrap();
        let index = SessionIndex::scan(&ClaudePaths::with_home(&tmp));
        let s = &index.projects[0].sessions[0];
        assert!((s.stats.cost_usd - 0.12).abs() < 1e-9);
        assert_eq!(s.stats.turns, 2);
        assert_eq!(s.stats.input_tokens, 300);
        assert_eq!(s.stats.output_tokens, 130);
        assert_eq!(s.stats.cost_by_day.get("2026-11-24"), Some(&0.05));
        assert_eq!(s.stats.cost_by_day.get("2026-11-25"), Some(&0.07));
    }

    #[test]
    fn cost_state_overrides_result_line_sums() {
        // When both exist, the CLI's own cumulative accounting wins for
        // totals; the per-day split from result lines is kept.
        let tmp = tempfile();
        let dir = tmp.join(".claude/projects/-home-u-proj");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("s1.jsonl"),
            concat!(
                r#"{"type":"result","total_cost_usd":0.05,"usage":{"input_tokens":100,"output_tokens":50},"sessionId":"s1","uuid":"r1","timestamp":"2026-11-24T09:00:10.000Z"}"#,
                "\n",
                r#"{"type":"cost-state","sessionId":"s1","totalCostUSD":0.06,"totalLinesAdded":1,"totalLinesRemoved":0,"modelUsage":{"standard[1m]":{"inputTokens":120,"outputTokens":60}}}"#,
                "\n",
            ),
        )
        .unwrap();
        let index = SessionIndex::scan(&ClaudePaths::with_home(&tmp));
        let s = &index.projects[0].sessions[0];
        assert!((s.stats.cost_usd - 0.06).abs() < 1e-9);
        assert_eq!(s.stats.input_tokens, 120);
        assert_eq!(s.stats.output_tokens, 60);
        assert_eq!(s.stats.lines_added, 1);
        assert_eq!(s.stats.cost_by_day.get("2026-11-24"), Some(&0.05));
    }

    #[test]
    fn malformed_line_degrades() {
        let entries = parse_transcript_bytes(b"not json at all\n");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, MessageKind::Unknown);
    }

    fn tempfile() -> PathBuf {
        let d = std::env::temp_dir()
            .join(format!("aig-test-{}", std::process::id()))
            .join(format!(
                "{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        fs::create_dir_all(&d).unwrap();
        d
    }
}

#[cfg(test)]
mod meta_tests {
    use super::*;

    fn classify(line: &str) -> Option<MetaLine> {
        meta_line(&parse_line(line))
    }

    /// Conversation lines are never classified as meta.
    #[test]
    fn messages_are_not_meta() {
        assert_eq!(
            classify(r#"{"type":"user","message":{"role":"user","content":"hi"},"uuid":"u1"}"#),
            None
        );
        assert_eq!(classify(r#"{"type":"summary","summary":"t"}"#), None);
        // Malformed lines (raw is not even an object) keep the raw fallback.
        assert_eq!(classify("not json"), None);
    }

    /// Pure bookkeeping must vanish: API request payloads (cache-control
    /// flags and friends), file-history tracking, mode switches.
    #[test]
    fn internal_bookkeeping_is_hidden() {
        for ty in [
            "api-request",
            "api-request-blob",
            "api-request-shape",
            "atis-latch",
            "ai-title",
            "last-prompt",
            "mode",
            "permission-mode",
            "tools-used",
            "file-history-snapshot",
            "file-history-delta",
        ] {
            let line = format!(r#"{{"type":"{ty}","sessionId":"s"}}"#);
            assert_eq!(classify(&line), Some(MetaLine::Hidden), "{ty} not hidden");
        }
    }

    /// A queued prompt is one visible line (the enqueue); the remove/
    /// dequeue lifecycle echoes around it are hidden.
    #[test]
    fn queue_operations_collapse_to_one_line() {
        let enqueue =
            r#"{"type":"queue-operation","operation":"enqueue","content":"hi","sessionId":"s"}"#;
        assert_eq!(
            classify(enqueue),
            Some(MetaLine::QueuedPrompt {
                content: "hi".into()
            })
        );
        let dequeue = r#"{"type":"queue-operation","operation":"dequeue","sessionId":"s"}"#;
        assert_eq!(classify(dequeue), Some(MetaLine::Hidden));
        let remove = r#"{"type":"queue-operation","operation":"remove","content":"hi","reason":"absorbed_mid_turn","sessionId":"s"}"#;
        assert_eq!(classify(remove), Some(MetaLine::Hidden));
    }

    /// The mid-turn delivery of a queued prompt carries the prompt itself.
    #[test]
    fn queued_command_attachment_shows_the_prompt() {
        let line = r#"{"type":"attachment","attachment":{"type":"queued_command","prompt":"fix dns","commandMode":"prompt"},"uuid":"q1"}"#;
        assert_eq!(
            classify(line),
            Some(MetaLine::MidTurnMessage {
                prompt: "fix dns".into()
            })
        );
    }

    /// Attachments become short notes with the payload folded away.
    #[test]
    fn attachments_become_short_notes() {
        let hook = r#"{"type":"attachment","attachment":{"type":"hook_success","hookName":"SessionStart:startup","exitCode":0},"uuid":"h1"}"#;
        assert!(matches!(
            classify(hook),
            Some(MetaLine::Note { title, body: Some(_) }) if title == "hook SessionStart:startup ✓"
        ));
        let edited = r#"{"type":"attachment","attachment":{"type":"edited_text_file","filename":"/x/y.kdl"},"uuid":"e1"}"#;
        assert!(matches!(
            classify(edited),
            Some(MetaLine::Note { title, .. }) if title == "edited /x/y.kdl"
        ));
        let env = r#"{"type":"attachment","attachment":{"type":"environment","cwd":"/home"},"uuid":"v1"}"#;
        assert!(matches!(
            classify(env),
            Some(MetaLine::Note { title, body: Some(_) }) if title == "attached environment"
        ));
    }

    /// System lines: durations become one-liners, hook summaries short
    /// notes, plain notices keep their message text.
    #[test]
    fn system_lines_summarize() {
        let dur = r#"{"type":"system","subtype":"turn_duration","durationMs":179692,"uuid":"d1"}"#;
        assert!(matches!(
            classify(dur),
            Some(MetaLine::Note { title, body: None }) if title == "turn · 180s"
        ));
        let hooks = r#"{"type":"system","subtype":"stop_hook_summary","hookCount":1,"uuid":"h1"}"#;
        assert!(matches!(
            classify(hooks),
            Some(MetaLine::Note { title, body: Some(_) }) if title == "stop hooks · 1 ran"
        ));
        let notice = r#"{"type":"system","content":"Prompt is too long","uuid":"n1"}"#;
        assert!(matches!(
            classify(notice),
            Some(MetaLine::Note { title, body: None }) if title == "Prompt is too long"
        ));
    }

    /// Unknown future line types degrade to a folded note, not a hidden
    /// line — new CLI output stays inspectable.
    #[test]
    fn unknown_line_types_stay_visible_but_folded() {
        let line = r#"{"type":"brand-new-thing","payload":{"x":1},"sessionId":"s"}"#;
        assert!(matches!(
            classify(line),
            Some(MetaLine::Note { title, body: Some(_) }) if title == "brand-new-thing entry"
        ));
    }

    /// Sidechain lines keep their own presentation regardless of type.
    #[test]
    fn sidechain_lines_are_never_meta() {
        let line =
            r#"{"type":"queue-operation","operation":"enqueue","content":"hi","isSidechain":true}"#;
        let e = parse_line(line);
        assert!(e.is_sidechain);
        assert_eq!(meta_line(&e), None);
    }
}
