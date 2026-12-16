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

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::cli::{self, CliResolution};
use crate::convert::message_entry;
use crate::model::{
    parse_message_page, parse_page, OcMessage, OcPermissionRequest, OcProject, OcSession,
};

/// Generous ceiling for one `opencode api` invocation (service cold
/// start can take a moment; normal calls return in well under a second).
const API_TIMEOUT: Duration = Duration::from_secs(30);

/// The resolved CLI (see [`crate::cli`]): the desktop-app bundle when
/// it's the only current binary, else the newest 2.x+ candidate.
/// Probed once per process — installing or updating a CLI takes an app
/// restart, like any PATH change.
static CLI: OnceLock<Result<PathBuf, String>> = OnceLock::new();

/// The resolved CLI's own version string (e.g. "2.3.0"), once
/// resolution has run. Display-only: the status bar shows it the way
/// the claude backend shows the claude CLI's version.
static CLI_VERSION: OnceLock<Option<String>> = OnceLock::new();

/// The version of the CLI the transport resolved to, if any.
pub fn cli_version() -> Option<String> {
    CLI_VERSION.get().cloned().flatten()
}

fn cli() -> &'static Result<PathBuf, String> {
    CLI.get_or_init(|| {
        let resolved = cli::resolve();
        let _ = CLI_VERSION.set(match &resolved {
            CliResolution::Usable(_) => cli::resolved_version(),
            _ => None,
        });
        match resolved {
            CliResolution::Usable(path) => Ok(path),
            CliResolution::TooOld { version } => Err(format!(
                "opencode CLI is too old: found {version}, needs 2.0.0 or newer"
            )),
            CliResolution::Missing => {
                Err("could not start `opencode`: program not found".to_string())
            }
        }
    })
}

/// Pages fetched per list load (the service caps `limit` at 200). The
/// cursor token embeds the sort order, so follow-up requests must pass
/// ONLY the cursor (cursor + order is an API error). Fewer, bigger
/// pages matter on Windows, where every `opencode api` call is a
/// fresh process spawn (~1-2 s) — halving the pages halves the load
/// time of a big session.
const PAGE_LIMIT: &str = "200";

fn run(args: &[&str], timeout: Duration) -> Result<String, String> {
    let program = cli().as_ref().map_err(Clone::clone)?;
    run_with(program, args, timeout)
}

fn run_with(program: &PathBuf, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        // Without the flag every `opencode api` call flashes a cmd
        // window (Windows gives each console process a fresh console).
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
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
///
/// The CLI prints service errors (`{"_tag": "…Error", "message": …}`) on
/// stdout with a zero exit code — those bodies are turned into Errs so
/// callers never mistake an error object for a payload (a deleted
/// session, an invalid cursor, …).
pub fn api(method: &str, path: &str, body: Option<&str>) -> Result<Value, String> {
    let mut args = vec!["api", method, path];
    if let Some(json) = body {
        args.push("-d");
        args.push(json);
    }
    let out = run(&args, API_TIMEOUT)?;
    // Empty body (e.g. DELETE) is a success, not a JSON error.
    if out.trim().is_empty() {
        // Only a genuinely successful call proves the service is up —
        // refresh the freshness stamp so ensure_service can skip its
        // pre-checks (see SERVICE_OK). Stamping earlier would let a
        // zero-exit error body ("Error: …" text the CLI prints when
        // no service runs) count as proof.
        note_service_ok();
        return Ok(Value::Null);
    }
    let v: Value =
        serde_json::from_str(&out).map_err(|e| format!("opencode returned invalid JSON: {e}"))?;
    if let Some(tag) = v.get("_tag").and_then(Value::as_str) {
        if tag.ends_with("Error") {
            let msg = v.get("message").and_then(Value::as_str).unwrap_or(tag);
            return Err(format!("opencode: {msg}"));
        }
    }
    note_service_ok();
    Ok(v)
}

/// Connection-level failures: the CLI process's own fetch to the
/// local service died mid-connection (the CLI prints its cause chain
/// on failure). The request almost certainly never reached the agent,
/// and on Windows these cluster at first-boot churn for a project —
/// the service is simultaneously loading config, plugins and LSP for
/// a brand-new session directory (field report: the FIRST prompt to a
/// freshly created session failed with ECONNRESET). This is the
/// retriable class; everything else (service refusals, AIG's own
/// watchdog timeouts, invalid JSON) is not.
fn is_transport_error(err: &str) -> bool {
    const MARKERS: [&str; 5] = [
        "ECONNRESET",
        "ECONNREFUSED",
        "ETIMEDOUT",
        "socket connection was closed",
        "fetch failed",
    ];
    MARKERS.iter().any(|m| err.contains(m))
}

/// A turn-initiating POST (prompt, create, fork, command) with one
/// automatic retry on a transport failure. Worst case the first
/// attempt landed server-side and only its response socket died, so
/// the retry duplicates the action (a doubled steer message, an extra
/// empty session) — far better than losing the user's first message
/// to a race nothing else retries. The retry sleeps a beat and then
/// boots a fresh CLI process (1–2 s+ on Windows), which gives the
/// service time to clear its churn; the double failure reports both
/// errors.
fn api_retry(method: &str, path: &str, body: Option<&str>) -> Result<Value, String> {
    match api(method, path, body) {
        Err(e) if is_transport_error(&e) => {
            std::thread::sleep(Duration::from_secs(1));
            api(method, path, body).map_err(|e2| format!("{e}; retried once: {e2}"))
        }
        other => other,
    }
}

/// The background service URL, if one is running (`opencode service
/// status`). Display-only: AIG never talks to the port directly.
/// The probe is a full CLI process boot (1–2 s+ on Windows), so
/// callers with a freshness guarantee should prefer
/// [`ensure_service`], which skips it when the service was confirmed
/// up recently.
pub fn service_url() -> Option<String> {
    run(&["service", "status"], Duration::from_secs(15))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| s.starts_with("http"))
}

/// Cheap availability probe: is there an opencode service to talk to?
pub fn available() -> bool {
    service_url().is_some()
}

/// When the service was last confirmed up (a successful API call, or
/// a successful [`ensure_service`]). Within the TTL the pre-checks are
/// skipped entirely: every `opencode` invocation is a full process
/// boot — on Windows well over a second — and the status/start
/// pre-checks multiply every scan's cost and can misfire on slow
/// boots (a `service status` that exceeds its timeout made AIG try to
/// "start" an already-running service, or report it down while calls
/// go through fine). A dead service self-heals: failed calls stop
/// refreshing the stamp, and once it expires the full check — and a
/// restart attempt — runs again.
static SERVICE_OK: Mutex<Option<Instant>> = Mutex::new(None);
const SERVICE_OK_TTL: Duration = Duration::from_secs(90);

fn note_service_ok() {
    *SERVICE_OK.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
}

/// How long `opencode service start` may take to bring the daemon up
/// (cold start: bun boot, project scan — minutes-slow machines exist,
/// and killing the start mid-boot can orphan the daemon child).
const SERVICE_START_TIMEOUT: Duration = Duration::from_secs(60);

/// Make sure the shared background service is running, starting it if
/// needed. The service only exists while an opencode session is active
/// or something asked it to serve — with just the CLI installed, AIG
/// would otherwise see "not running" and show nothing. `opencode
/// service start` is the CLI's own managed-daemon path; AIG still never
/// touches the service's port or credentials.
///
/// Cheap when the service is known up: a recent success (see
/// [`SERVICE_OK`]) returns immediately without spawning anything.
///
/// Error contract with the sidebar: a missing CLI propagates the usual
/// `could not start \`opencode\`` spawn error (rendered as the
/// install-the-CLI note); a too-old CLI propagates its own distinct
/// `CLI is too old` error (rendered as the update-the-CLI note); a
/// daemon that won't come up gets a distinct `opencode service …`
/// message.
pub fn ensure_service() -> Result<(), String> {
    if SERVICE_OK
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|t| t.elapsed() < SERVICE_OK_TTL)
    {
        return Ok(());
    }
    if service_url().is_some() {
        note_service_ok();
        return Ok(());
    }
    run(&["service", "start"], SERVICE_START_TIMEOUT)
        .map_err(|e| format!("opencode service failed to start: {e}"))?;
    if service_url().is_none() {
        return Err(format!(
            "opencode service did not come up within {}s",
            SERVICE_START_TIMEOUT.as_secs()
        ));
    }
    note_service_ok();
    Ok(())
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

/// A session's whole transcript loaded through [`load_transcript`] or
/// windowed through [`load_recent`]: the converted entries plus the
/// context-meter and poll-loop bookkeeping the callers need, so the
/// raw messages never have to leave this crate.
#[derive(Default)]
pub struct TranscriptLoad {
    /// The loaded portion of the conversation, oldest first.
    pub entries: Vec<aig_core::TranscriptEntry>,
    /// Context-meter source, from the newest assistant message that
    /// reports tokens: (input + cache-read, output, that message's own
    /// cost) — the session-level cost is the caller's preference.
    pub usage: Option<(u64, u64, f64)>,
    /// Newest `time.updated` across the loaded messages.
    pub updated: i64,
    /// Windowed loads only: the cursor for the next-older page
    /// (descending). `None` when everything is loaded — or after a
    /// full [`load_transcript`], which by construction loads all.
    pub older_cursor: Option<String>,
}

/// Load a session's transcript page by page, converting each page as
/// it lands: only ONE page of raw JSON Values is alive at a time. The
/// Value tree costs roughly an order of magnitude more memory than the
/// converted entries, so accumulating it for the whole session (as
/// [`messages`] + [`convert::transcript_entries`] does) briefly doubled
/// a big session's footprint at open — and the OS heap retains the
/// peak long after.
pub fn load_transcript(session_id: &str) -> Result<TranscriptLoad, String> {
    let first = api(
        "get",
        &format!("/api/session/{session_id}/message?limit={PAGE_LIMIT}&order=asc"),
        None,
    )?;
    let (items, mut cursor) = parse_message_page(first);
    let mut load = TranscriptLoad::default();
    absorb_page(items, session_id, &mut load);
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
        absorb_page(items, session_id, &mut load);
        cursor = next;
    }
    Ok(load)
}

/// Fold one ascending page of messages into the load: entries append,
/// the usage tracker keeps the newest assistant message that reports
/// tokens (pages arrive oldest-first, so a later one wins), and the
/// `updated` watermark takes the newest timestamp seen.
fn absorb_page(items: Vec<OcMessage>, session_id: &str, load: &mut TranscriptLoad) {
    for m in items {
        load.updated = load
            .updated
            .max(m.time.updated.or(m.time.created).unwrap_or(0));
        if m.kind == "assistant" {
            if let Some(tk) = &m.tokens {
                let read = tk.cache.as_ref().and_then(|c| c.read).unwrap_or(0);
                load.usage = Some((
                    tk.input.unwrap_or(0) + read,
                    tk.output.unwrap_or(0),
                    m.cost.unwrap_or(0.0),
                ));
            }
        }
        load.entries.push(message_entry(&m, session_id));
    }
}

/// The newest `limit` messages of a session, oldest-first, plus the
/// cursor for loading older ones ([`load_older`]). One API call
/// instead of one per 200 messages — on Windows each call is a fresh
/// process spawn, so a big session opens in seconds, not tens of
/// seconds — and the view holds only the window, not the whole
/// conversation, which is what keeps both memory and per-frame layout
/// cost proportional to the window, not the session.
pub fn load_recent(session_id: &str, limit: u32) -> Result<TranscriptLoad, String> {
    let first = api(
        "get",
        &format!("/api/session/{session_id}/message?limit={limit}&order=desc"),
        None,
    )?;
    let (items, older_cursor) = parse_message_page(first);
    // Descending page: newest first. Reverse into ascending so the
    // entries vector keeps its oldest-first contract.
    let mut load = TranscriptLoad {
        older_cursor,
        ..Default::default()
    };
    absorb_page(items.into_iter().rev().collect(), session_id, &mut load);
    Ok(load)
}

/// One older page, oldest-first, continuing a windowed load's cursor
/// ([`TranscriptLoad::older_cursor`]). The returned load's cursor is
/// the next-older page, or `None` at the beginning of the session.
pub fn load_older(session_id: &str, cursor: &str) -> Result<TranscriptLoad, String> {
    let page = api(
        "get",
        &format!("/api/session/{session_id}/message?limit={PAGE_LIMIT}&cursor={cursor}"),
        None,
    )?;
    let (items, older_cursor) = parse_message_page(page);
    let mut load = TranscriptLoad {
        older_cursor,
        ..Default::default()
    };
    absorb_page(items.into_iter().rev().collect(), session_id, &mut load);
    Ok(load)
}

/// Delete a session on the service (`DELETE /api/session/{id}`).
pub fn delete_session(session_id: &str) -> Result<(), String> {
    api("delete", &format!("/api/session/{session_id}"), None).map(|_| ())
}

/// One session's current state (`GET /api/session/{id}`), for cheap
/// poll-change detection (time.updated / busy vs idle).
pub fn session_info(session_id: &str) -> Result<OcSession, String> {
    let body = api("get", &format!("/api/session/{session_id}"), None)?;
    // The single-session responses wrap the payload in {data: …}
    // (verified live); tolerate a bare object for older/newer shapes.
    let inner = body.get("data").cloned().unwrap_or(body);
    serde_json::from_value(inner).map_err(|e| format!("unexpected session body: {e}"))
}

/// The newest messages of a session, converted to ASCENDING order —
/// the poll tail. Older messages never change, so callers merge this
/// into what they already have (see [`crate::merge_tail`]).
pub fn latest_messages(session_id: &str, limit: usize) -> Result<Vec<OcMessage>, String> {
    let body = api(
        "get",
        &format!("/api/session/{session_id}/message?limit={limit}"),
        None,
    )?;
    let (mut msgs, _) = parse_message_page(body);
    msgs.reverse(); // service returns newest-first
    Ok(msgs)
}

/// Send a prompt to a session; the turn runs on the service
/// asynchronously (poll [`session_info`]/[`latest_messages`] for the
/// result). May block until the service accepts the prompt.
pub fn prompt(session_id: &str, text: &str) -> Result<(), String> {
    let body = serde_json::json!({ "text": text }).to_string();
    api_retry(
        "post",
        &format!("/api/session/{session_id}/prompt"),
        Some(&body),
    )
    .map(|_| ())
}

/// Interrupt the running turn.
pub fn interrupt(session_id: &str) -> Result<(), String> {
    api(
        "post",
        &format!("/api/session/{session_id}/interrupt"),
        None,
    )
    .map(|_| ())
}

/// Fork a session (`POST /api/session/{id}/fork`, verified live): the
/// service copies the transcript into a fresh session titled
/// "… (fork #N)" through the latest message and returns it, wrapped.
pub fn fork(session_id: &str) -> Result<crate::model::OcSession, String> {
    api_retry(
        "post",
        &format!("/api/session/{session_id}/fork"),
        Some("{}"),
    )
    .and_then(|v| crate::model::parse_wrapped(v).ok_or_else(|| "fork returned no session".into()))
}

/// Compact a session (`POST /api/session/{id}/compact`, verified
/// live): the service summarizes the context into a compaction
/// message. The summarization runs like a turn — the response is the
/// compaction message; poll for the finished transcript.
pub fn compact(session_id: &str) -> Result<(), String> {
    api(
        "post",
        &format!("/api/session/{session_id}/compact"),
        Some("{}"),
    )
    .map(|_| ())
}

/// Run a named command (`POST /api/session/{id}/command`) — the
/// endpoint behind slash commands (names from `GET /api/command`).
/// `text` is the argument string. Runs like a turn; 204 on accept.
pub fn run_command(session_id: &str, name: &str, text: &str) -> Result<(), String> {
    let body = serde_json::json!({ "name": name, "text": text }).to_string();
    api_retry(
        "post",
        &format!("/api/session/{session_id}/command"),
        Some(&body),
    )
    .map(|_| ())
}

/// Create a session rooted at `directory` (absolute path); the working
/// directory for its tools.
pub fn create_session(directory: &str, title: Option<&str>) -> Result<OcSession, String> {
    let mut body = serde_json::json!({ "location": { "directory": directory } });
    if let Some(t) = title {
        body["title"] = serde_json::json!(t);
    }
    let resp = api_retry("post", "/api/session", Some(&body.to_string()))?;
    let inner = resp.get("data").cloned().unwrap_or(resp);
    serde_json::from_value(inner).map_err(|e| format!("unexpected session body: {e}"))
}

/// Pending permission requests across all sessions (each carries its
/// own sessionID).
pub fn permission_requests() -> Result<Vec<OcPermissionRequest>, String> {
    let body = api("get", "/api/permission/request", None)?;
    Ok(body
        .get("data")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| serde_json::from_value(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default())
}

/// Answer a permission request: "once", "always" (also applies the
/// request's suggested save rules server-side), or "reject".
pub fn permission_reply(session_id: &str, request_id: &str, decision: &str) -> Result<(), String> {
    let body = serde_json::json!({ "decision": decision }).to_string();
    api(
        "post",
        &format!("/api/session/{session_id}/permission/{request_id}/reply"),
        Some(&body),
    )
    .map(|_| ())
}

/// Pending forms for one session (`GET /api/session/{id}/form`) — the
/// question tool blocks on one mid-turn; the list is empty otherwise.
pub fn forms(session_id: &str) -> Result<Vec<crate::model::OcForm>, String> {
    let body = api("get", &format!("/api/session/{session_id}/form"), None)?;
    Ok(body
        .get("data")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| serde_json::from_value(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default())
}

/// Submit an answer to a pending form: field key → value ("q0": a
/// label string, or a string array for multiselect fields). Unknown
/// keys and values outside a non-custom field's options are rejected
/// server-side.
pub fn form_reply(session_id: &str, form_id: &str, answer: &Value) -> Result<(), String> {
    let body = serde_json::json!({ "answer": answer }).to_string();
    api(
        "post",
        &format!("/api/session/{session_id}/form/{form_id}/reply"),
        Some(&body),
    )
    .map(|_| ())
}

/// Cancel a pending form (Dismiss): the question tool treats a plain
/// cancel as "The user dismissed this question" and ends the step.
pub fn form_cancel(session_id: &str, form_id: &str) -> Result<(), String> {
    api(
        "delete",
        &format!("/api/session/{session_id}/form/{form_id}"),
        None,
    )
    .map(|_| ())
}

// ---------------------------------------------------------------------------
// Ecosystem inspection (§15 step 3): the read-only catalogues behind
// the opencode section of Preferences.
// ---------------------------------------------------------------------------

/// All agent definitions (`GET /api/agent`).
pub fn agents() -> Result<Vec<crate::model::OcAgent>, String> {
    api("get", "/api/agent", None).map(crate::model::parse_wrapped_list)
}

/// All user-defined commands (`GET /api/command`).
pub fn commands() -> Result<Vec<crate::model::OcCommand>, String> {
    api("get", "/api/command", None).map(crate::model::parse_wrapped_list)
}

/// All MCP servers and their connection status (`GET /api/mcp`).
pub fn mcp_servers() -> Result<Vec<crate::model::OcMcpServer>, String> {
    api("get", "/api/mcp", None).map(crate::model::parse_wrapped_list)
}

/// All loaded plugins (`GET /api/plugin`).
pub fn plugins() -> Result<Vec<crate::model::OcPlugin>, String> {
    api("get", "/api/plugin", None).map(crate::model::parse_wrapped_list)
}

/// The config provenance chain (`GET /api/config`): parsed documents
/// and directories, outermost layer first.
pub fn config_layers() -> Result<Vec<crate::model::OcConfigLayer>, String> {
    api("get", "/api/config", None).map(crate::model::parse_wrapped_list)
}

/// All models offered by every enabled provider (`GET /api/model`).
pub fn models() -> Result<Vec<crate::model::OcModelInfo>, String> {
    api("get", "/api/model", None).map(crate::model::parse_wrapped_list)
}

/// The model the service would use for a new turn
/// (`GET /api/model/default`).
pub fn default_model() -> Result<crate::model::OcModelInfo, String> {
    api("get", "/api/model/default", None)
        .and_then(|v| crate::model::parse_wrapped(v).ok_or_else(|| "no default model".into()))
}

#[cfg(test)]
mod tests {
    use super::is_transport_error;

    /// Connection-level failures (the CLI's own fetch to the local
    /// service died mid-connection) are the retriable class: the
    /// request almost certainly never reached the agent, and on
    /// Windows they cluster at first-boot churn for a project. Field
    /// report: the FIRST prompt to a freshly created session failed
    /// with ECONNRESET. Service-level refusals and AIG's own timeouts
    /// must NOT match — retrying those would double-send a request
    /// the service did process, or hide a genuine deadlock.
    #[test]
    fn transport_error_classifier() {
        // The reported Windows failure, verbatim shape.
        assert!(is_transport_error(
            "`opencode api post /api/session/ses_x/prompt` failed: UnknownError: An error occurred \
             in Effect.tryPromise { [cause]: TypeError: ECONNRESET: The socket connection was \
             closed unexpectedly. }"
        ));
        assert!(is_transport_error(
            "`opencode api post /api/session` failed: TypeError: ECONNREFUSED"
        ));
        assert!(is_transport_error(
            "`opencode api get /api/session` failed: ETIMEDOUT connecting to 127.0.0.1:49374"
        ));
        assert!(is_transport_error(
            "`opencode api get` failed: fetch failed"
        ));

        // NOT transport: the service answered (refused the action),
        // or AIG's own watchdog killed the call.
        assert!(!is_transport_error(
            "opencode: session ses_x not found (SessionNotFoundError)"
        ));
        assert!(!is_transport_error(
            "`opencode api post /api/session/ses_x/prompt` timed out after 30s"
        ));
        assert!(!is_transport_error("opencode returned invalid JSON:"));
    }
}
