//! aig-opencode: the opencode V2 backend client (§15 multi-backend).
//!
//! opencode V2 is a client-server system: a shared background service
//! owns sessions and exposes a documented HTTP API. This crate is AIG's
//! *entire* integration surface with it — no file formats, no process
//! supervision. Everything is deliberately lazy and lenient: the
//! service may be absent (nothing installed / not started), the CLI may
//! be an older version, and the API may grow fields — unknowns degrade
//! to raw JSON instead of errors, mirroring aig-core's parser style.
//!
//! Transport: the `opencode` CLI itself. `opencode api <method> <path>`
//! discovers (and, if needed, starts) the background service and
//! authenticates with it — AIG never sees URLs it must not probe, tokens,
//! or credentials (the raw HTTP endpoint requires auth that AIG must not
//! extract from opencode's data dir). This mirrors how the claude
//! backend shells out to `claude`. The CLI buffers SSE streams, so
//! [`crate::messages`] polls paged reads instead of subscribing to the
//! event bus.
//!
//! No UI dependencies: everything renders through the shared
//! `aig_core` model ([`aig_core::SessionSummary`],
//! [`aig_core::TranscriptEntry`]).

pub mod client;
pub mod convert;
pub mod model;

pub use client::{
    api, available, delete_session, list_projects, list_sessions, messages, service_url,
};
pub use convert::{group_projects, session_summary, transcript_entries};
pub use model::{OcMessage, OcModel, OcProject, OcSession, OcTime, OcTokens};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn session(id: &str, project: &str, title: Option<&str>, parent: Option<&str>) -> OcSession {
        serde_json::from_value(json!({
            "id": id,
            "projectID": project,
            "title": title,
            "parentID": parent,
            "time": {"created": 1795610389730i64, "updated": 1795610419788i64}
        }))
        .expect("fixture session must parse")
    }

    /// Epoch milliseconds → the "YYYY-MM-DDTHH:MM:SS" shape the rest of
    /// AIG uses for timestamps (verified against Python's datetime for
    /// epoch zero, a leap day, and a live-service value).
    #[test]
    fn ms_to_iso_matches_known_values() {
        assert_eq!(model::ms_to_iso(0), "1970-01-01T00:00:00");
        assert_eq!(model::ms_to_iso(951_782_400_000), "2000-02-29T00:00:00");
        assert_eq!(model::ms_to_iso(1_795_610_389_730), "2026-11-25T12:39:49");
        // Missing time degrades to nothing rather than panicking.
        assert_eq!(model::ms_to_iso(-1), "");
    }

    /// Sessions convert to shared summaries with the opencode backend
    /// tag, their project's canonical path, and API stats mapped onto
    /// SessionStats; subagent children (parentID set) are skipped by
    /// the grouping step.
    #[test]
    fn sessions_convert_to_summaries_and_group() {
        let sessions = vec![
            session("ses_a", "p1", Some("Rust GUI plan"), None),
            session("ses_child", "p1", None, Some("ses_a")),
            session("ses_b", "p2", None, None),
        ];
        let projects = vec![
            OcProject {
                id: "p1".into(),
                canonical: "/home/u/proj".into(),
            },
            OcProject {
                id: "p2".into(),
                canonical: "/home/u".into(),
            },
        ];

        let groups = group_projects(&sessions, &projects);
        assert_eq!(groups.len(), 2, "one group per canonical path");
        let proj = groups
            .iter()
            .find(|g| g.path == std::path::Path::new("/home/u/proj"))
            .expect("group for /home/u/proj");
        assert_eq!(proj.sessions.len(), 1);
        assert!(
            groups
                .iter()
                .all(|g| g.sessions.iter().all(|s| s.session_id != "ses_child")),
            "subagent children are not listed"
        );
        let s = &proj.sessions[0];
        assert_eq!(s.session_id, "ses_a");
        assert_eq!(s.backend, aig_core::Backend::Opencode);
        assert_eq!(s.title, "Rust GUI plan");
        assert_eq!(
            s.project_path.as_deref(),
            Some(std::path::Path::new("/home/u/proj"))
        );
        assert_eq!(s.first_timestamp.as_deref(), Some("2026-11-25T12:39:49"));
        assert_eq!(s.last_timestamp.as_deref(), Some("2026-11-25T12:40:19"));
        // API-side pseudo path: never a real file (deletion goes through
        // the API, not the filesystem).
        assert_eq!(s.file_path.display().to_string(), "opencode://ses_a");
    }

    /// A session whose busy time is newer than its idle time is running
    /// right now: it gets a fresh mtime so the shared is_live() logic
    /// (live badge, delete refusal) works unchanged.
    #[test]
    fn busy_newer_than_idle_marks_session_live() {
        let s = session_summary(
            &serde_json::from_value::<OcSession>(json!({
                "id": "ses_busy", "projectID": "p",
                "time": {"created": 1, "updated": 100, "busy": 500, "idle": 100}
            }))
            .unwrap(),
            &[OcProject {
                id: "p".into(),
                canonical: "/p".into(),
            }],
        );
        assert!(
            s.is_live(),
            "busy > idle means a turn is running; the session must count as live"
        );
    }

    /// Messages convert to shared transcript entries: user text, text /
    /// reasoning / tool parts (with paired tool results), and unknown
    /// part types degrading to raw-JSON blocks. Synthetic and idle
    /// messages become folded system entries with their raw JSON kept.
    #[test]
    fn messages_convert_to_transcript_entries() {
        let msgs: Vec<OcMessage> = serde_json::from_value(json!([
            {"id": "m1", "type": "user", "time": {"created": 1000}, "text": "hello"},
            {"id": "m2", "type": "assistant", "time": {"created": 2000}, "content": [
                {"type": "reasoning", "text": "thinking…"},
                {"type": "text", "text": "answer"},
                {"type": "tool", "id": "call_1", "name": "edit", "executed": true,
                 "state": {"status": "completed", "input": {"path": "/x"},
                           "content": [{"type": "text", "text": "done"}]}},
                {"type": "mystery-part", "x": 1}
            ]},
            {"id": "m3", "type": "synthetic", "time": {"created": 3000}, "text": "<system-reminder>…"},
            {"id": "m4", "type": "idle", "time": {"created": 4000}, "outcome": "succeeded"}
        ]))
        .unwrap();

        let entries = transcript_entries(&msgs, "ses_a");
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].kind, aig_core::MessageKind::User);
        assert!(matches!(
            entries[0].content,
            Some(aig_core::TranscriptContent::User(aig_core::UserContent::Text(ref t))) if t == "hello"
        ));

        let blocks = match &entries[1].content {
            Some(aig_core::TranscriptContent::Assistant(b)) => b.clone(),
            other => panic!("assistant content blocks, got {other:?}"),
        };
        assert!(matches!(&blocks[0], aig_core::ContentBlock::Thinking(t) if t == "thinking…"));
        assert!(matches!(&blocks[1], aig_core::ContentBlock::Text(t) if t == "answer"));
        assert!(matches!(
            &blocks[2],
            aig_core::ContentBlock::ToolUse { id, name, .. } if id == "call_1" && name == "edit"
        ));
        // The completed tool part carries its result; it pairs with the
        // ToolUse block via tool_use_id like claude's separate
        // tool_result lines do.
        assert!(matches!(
            &blocks[3],
            aig_core::ContentBlock::ToolResult { tool_use_id, content, is_error: false }
                if tool_use_id == "call_1" && content == "done"
        ));
        assert!(matches!(&blocks[4], aig_core::ContentBlock::Unknown(_)));

        assert_eq!(entries[2].kind, aig_core::MessageKind::System);
        assert_eq!(entries[3].kind, aig_core::MessageKind::System);
    }

    /// Paged list bodies ({data, cursor}) parse into the session list,
    /// tolerant of a missing cursor (last page / small installs).
    #[test]
    fn list_pages_parse() {
        let body = json!({
            "data": [
                {"id": "ses_x", "projectID": "p", "time": {"created": 5, "updated": 5}}
            ],
            "cursor": {"next": "tok"}
        });
        let (sessions, next) = model::parse_page(body);
        assert_eq!(sessions.len(), 1);
        assert_eq!(next.as_deref(), Some("tok"));

        let (empty, none) = model::parse_page(json!({"data": []}));
        assert!(empty.is_empty());
        assert_eq!(none, None);
    }

    /// Manual smoke test against the real background service
    /// (`cargo test -p aig-opencode -- --ignored`): listing, grouping
    /// and message conversion must produce sane shared-model data from
    /// whatever the service actually returns today. Not part of the
    /// normal gate — it requires a running service and real sessions.
    #[test]
    #[ignore = "requires a running opencode background service"]
    fn live_service_smoke() {
        let sessions = list_sessions().expect("service must list sessions");
        assert!(!sessions.is_empty(), "no sessions on the service?");
        let projects = list_projects().expect("service must list projects");
        let groups = group_projects(&sessions, &projects);
        assert!(!groups.is_empty());
        let first = &groups[0].sessions[0];
        let msgs = messages(&first.session_id).expect("messages must load");
        let entries = transcript_entries(&msgs, &first.session_id);
        assert!(!entries.is_empty());
        // Ascending load: timestamps must be non-decreasing.
        let ts: Vec<_> = entries.iter().map(|e| e.timestamp.clone()).collect();
        for w in ts.windows(2) {
            assert!(w[0] <= w[1], "messages must load oldest-first");
        }
    }
}
