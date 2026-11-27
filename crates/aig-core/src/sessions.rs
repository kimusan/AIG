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
