//! Transport: the `opencode` CLI.
//!
//! `opencode api <method> <path> [-d <json>]` discovers (and, if
//! needed, starts) the shared background service and authenticates with
//! it. AIG never handles URLs, tokens or credentials — the service's
//! raw HTTP port requires auth, and the credentials live in opencode's
//! own data dir, which AIG must not read. Shelling out mirrors how the
//! claude backend uses the `claude` CLI.
//!
//! The CLI buffers SSE streams, so streaming-style endpoints are not
//! usable through it; live updates poll paged reads instead
//! ([`messages`]). Every call runs on a timeout so a wedged service
//! can't hang a caller forever — callers are still expected to keep
//! these calls off the UI thread where latency matters.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::model::{parse_message_page, parse_page, OcMessage, OcProject, OcSession};

/// Generous ceiling for one `opencode api` invocation (service cold
/// start can take a moment; normal calls return in well under a second).
const API_TIMEOUT: Duration = Duration::from_secs(30);

/// Pages fetched per list load. The cursor token embeds the sort order,
/// so follow-up requests must pass ONLY the cursor (cursor + order is
/// an API error).
const PAGE_LIMIT: &str = "100";

fn run(args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut child = Command::new("opencode")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start `opencode`: {e}"))?;
    // Drain both pipes on threads BEFORE waiting: large responses
    // (message pages can be hundreds of KB) fill the OS pipe buffer and
    // block the child on write — waiting first would deadlock.
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out_handle = std::thread::spawn(move || drain(&mut stdout));
    let err_handle = std::thread::spawn(move || drain(&mut stderr));

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let out = out_handle.join().unwrap_or_default();
    let err = err_handle.join().unwrap_or_default();
    match status {
        Some(status) if status.success() => Ok(out),
        Some(_) => {
            let detail = if err.trim().is_empty() { out } else { err };
            Err(format!(
                "`opencode {}` failed: {}",
                args.join(" "),
                detail.trim()
            ))
        }
        None => Err(format!(
            "`opencode {}` timed out after {}s",
            args.join(" "),
            timeout.as_secs()
        )),
    }
}

/// Read a child pipe to EOF (on its own thread so a full OS pipe
/// buffer can't block the child).
fn drain<R: std::io::Read>(pipe: &mut Option<R>) -> String {
    let mut s = String::new();
    if let Some(p) = pipe.as_mut() {
        let _ = p.read_to_string(&mut s);
    }
    s
}

/// One authenticated API call through the CLI. `path` may carry a query
/// string. Returns the parsed JSON body.
pub fn api(method: &str, path: &str, body: Option<&str>) -> Result<Value, String> {
    let mut args = vec!["api", method, path];
    if let Some(json) = body {
        args.push("-d");
        args.push(json);
    }
    let out = run(&args, API_TIMEOUT)?;
    serde_json::from_str(&out).map_err(|e| format!("opencode returned invalid JSON: {e}"))
}

/// The background service URL, if one is running (`opencode service
/// status`). Display-only: AIG never talks to the port directly.
pub fn service_url() -> Option<String> {
    run(&["service", "status"], Duration::from_secs(5))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| s.starts_with("http"))
}

/// Cheap availability probe: is there an opencode service to talk to?
pub fn available() -> bool {
    service_url().is_some()
}

/// All sessions (paged, newest-first from the service), including
/// subagent children — callers filter by `parent_id`.
pub fn list_sessions() -> Result<Vec<OcSession>, String> {
    let first = api("get", &format!("/api/session?limit={PAGE_LIMIT}"), None)?;
    let (mut sessions, mut cursor) = parse_page(first);
    while let Some(tok) = cursor.take() {
        let page = api(
            "get",
            &format!("/api/session?limit={PAGE_LIMIT}&cursor={tok}"),
            None,
        )?;
        let (items, next) = parse_page(page);
        if items.is_empty() {
            break;
        }
        sessions.extend(items);
        cursor = next;
    }
    Ok(sessions)
}

/// All known projects (id → canonical working-directory path).
pub fn list_projects() -> Result<Vec<OcProject>, String> {
    let body = api("get", "/api/project", None)?;
    let items = body.as_array().cloned().unwrap_or_else(|| {
        body.get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    });
    Ok(items
        .iter()
        .filter_map(|v| serde_json::from_value(v.clone()).ok())
        .collect())
}

/// All messages of one session, oldest first (paged ascending: the
/// first page sets the order, follow-ups pass only the cursor).
pub fn messages(session_id: &str) -> Result<Vec<OcMessage>, String> {
    let first = api(
        "get",
        &format!("/api/session/{session_id}/message?limit={PAGE_LIMIT}&order=asc"),
        None,
    )?;
    let (mut msgs, mut cursor) = parse_message_page(first);
    while let Some(tok) = cursor.take() {
        let page = api(
            "get",
            &format!("/api/session/{session_id}/message?limit={PAGE_LIMIT}&cursor={tok}"),
            None,
        )?;
        let (items, next) = parse_message_page(page);
        if items.is_empty() {
            break;
        }
        msgs.extend(items);
        cursor = next;
    }
    Ok(msgs)
}

/// Delete a session on the service (`DELETE /api/session/{id}`).
pub fn delete_session(session_id: &str) -> Result<(), String> {
    api("delete", &format!("/api/session/{session_id}"), None).map(|_| ())
}
