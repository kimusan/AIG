//! aig-opencode: the opencode V2 backend client (§15 multi-backend).
//!
//! opencode V2 is a client-server system: a shared background service
//! owns sessions and exposes a documented HTTP API. This crate is AIG's
//! *entire* integration surface with it — no file formats, no process
//! supervision. Everything is deliberately lazy and lenient: the
//! service may be absent (nothing installed / not started), and the API
//! may grow fields — unknowns degrade to raw JSON instead of errors,
//! mirroring aig-core's parser style. The one hard gate is the CLI
//! version (see [`cli`]): only a 2.x-or-newer binary can serve the V2
//! API, and a current CLI bundled with the opencode Desktop app is
//! preferred over a stale PATH install.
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

pub mod cli;
pub mod client;
pub mod convert;
pub mod model;

pub use client::{
    agents, api, available, cli_version, commands, compact, config_layers, create_session,
    default_model, delete_session, ensure_service, fork, form_cancel, form_reply, forms, interrupt,
    latest_messages, list_projects, list_sessions, load_older, load_recent, load_transcript,
    mcp_servers, messages, models, permission_reply, permission_requests, plugins, prompt,
    run_command, service_url, session_info, TranscriptLoad,
};
pub use convert::{group_projects, merge_tail, session_summary, transcript_entries};
pub use model::{
    parse_wrapped, parse_wrapped_list, OcAgent, OcCommand, OcConfigLayer, OcForm, OcFormField,
    OcFormOption, OcMcpServer, OcMessage, OcModel, OcModelCapabilities, OcModelInfo, OcModelLimit,
    OcModelVariant, OcPermissionRequest, OcPlugin, OcProject, OcSession, OcTime, OcTokens,
};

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

    /// The question tool's form parses (`GET /api/session/{id}/form`):
    /// the tool maps each question to a `q0..qN` field — `title` is
    /// the question's header, `description` its text, every option's
    /// `value` equals its `label`, and `custom` is always set (the
    /// "Type your own answer" option is automatic). This fixture is
    /// the exact wire shape a 2.3.0 service delivers.
    #[test]
    fn question_form_parses_the_question_tool_shape() {
        let form: OcForm = serde_json::from_value(json!({
            "id": "frm_9xYrUrEum1vewpkcqcz2p",
            "sessionID": "ses_ded47d3acffedo0sGUjuGGhRt9",
            "title": "Questions",
            "metadata": {
                "kind": "question",
                "tool": { "messageID": "msg_273632", "id": "tool_1" }
            },
            "fields": [
                {
                    "key": "q0",
                    "type": "string",
                    "title": "v1.1.7 release?",
                    "description": "Cut the release now, or wait until you've verified the 413 card?",
                    "options": [
                        { "value": "Cut v1.1.7 now", "label": "Cut v1.1.7 now",
                          "description": "Tag, build, publish" },
                        { "value": "Wait for my verification", "label": "Wait for my verification" }
                    ],
                    "custom": true
                },
                {
                    "key": "q1",
                    "type": "multiselect",
                    "title": "Which extras?",
                    "options": [
                        { "value": "Release notes", "label": "Release notes" },
                        { "value": "Binaries", "label": "Binaries" }
                    ],
                    "custom": true
                }
            ]
        }))
        .expect("question form must parse");
        assert_eq!(form.id, "frm_9xYrUrEum1vewpkcqcz2p");
        assert_eq!(form.session_id, "ses_ded47d3acffedo0sGUjuGGhRt9");
        assert_eq!(form.title, "Questions");
        assert_eq!(form.metadata.unwrap()["kind"], "question");

        let single = &form.fields[0];
        assert_eq!(single.key, "q0");
        assert_eq!(single.kind, "string");
        assert_eq!(single.title.as_deref(), Some("v1.1.7 release?"));
        assert_eq!(single.custom, Some(true));
        assert_eq!(single.options.len(), 2);
        assert_eq!(single.options[0].value, single.options[0].label);
        assert_eq!(
            single.options[0].description.as_deref(),
            Some("Tag, build, publish")
        );
        assert_eq!(single.options[1].description, None);

        let multi = &form.fields[1];
        assert_eq!(multi.kind, "multiselect");
        assert_eq!(multi.options[1].value, "Binaries");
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
                 "state": {"status": "completed",
                           "input": {"path": "sample.txt", "oldString": "beta", "newString": "BETA"},
                           "content": [{"type": "text", "text": "done"}]}},
                {"type": "mystery-part", "x": 1}
            ]},            {"id": "m3", "type": "synthetic", "time": {"created": 3000}, "text": "<system-reminder>…"},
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
        // The edit input survives intact (§15.4 step 4): the diff
        // viewer reads oldString/newString/path straight from it.
        assert!(matches!(
            &blocks[2],
            aig_core::ContentBlock::ToolUse { input, .. }
                if input["oldString"] == "beta"
                    && input["newString"] == "BETA"
                    && input["path"] == "sample.txt"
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

    /// Entry raw JSON is retained COMPACTED (a string): the serde_json
    /// Value tree costs roughly an order of magnitude more resident
    /// memory than its text, and big sessions hold thousands of
    /// entries for as long as they're open. The string must round-trip
    /// to the original message JSON — the raw view re-parses it.
    #[test]
    fn entry_raw_is_compacted_but_round_trips() {
        let v = json!({"id": "m1", "type": "user", "time": {"created": 1000}, "text": "hello",
                        "parts": [{"type": "text", "text": "body"}]});
        let mut msg: OcMessage = serde_json::from_value(v.clone()).unwrap();
        // The page parser attaches the raw JSON after deserializing.
        msg.raw = v.clone();

        let entries = transcript_entries(&[msg], "ses_a");
        let compact = entries[0]
            .raw
            .as_str()
            .expect("raw retained as a compact JSON string, not a Value tree");
        let reparsed: serde_json::Value =
            serde_json::from_str(compact).expect("compact raw re-parses");
        assert_eq!(reparsed, v);
    }

    /// A turn that failed at the model provider (real shape from an
    /// opencode 2.3.0 session: `finish: "error"`, NO content parts,
    /// `error: {type, message, status}`) must surface as a visible
    /// error block — without it the turn rendered as nothing at all
    /// and just looked interrupted.
    #[test]
    fn failed_turn_becomes_visible_error_block() {
        let msgs: Vec<OcMessage> = serde_json::from_value(json!([
            {"id": "m1", "type": "user", "time": {"created": 1000}, "text": "go"},
            {"id": "m2", "type": "assistant", "time": {"created": 2000},
             "content": [], "finish": "error",
             "error": {"type": "provider.invalid-request",
                        "message": "Provider request failed with HTTP 413",
                        "status": 413,
                        "response": {"body": "<html>413 Request Entity Too Large</html>"}}},
            {"id": "m3", "type": "assistant", "time": {"created": 3000},
             "content": [], "finish": "error"}
        ]))
        .unwrap();

        let entries = transcript_entries(&msgs, "ses_a");
        let blocks = match &entries[1].content {
            Some(aig_core::TranscriptContent::Assistant(b)) => b.clone(),
            other => panic!("assistant content blocks, got {other:?}"),
        };
        assert!(
            matches!(&blocks[0], aig_core::ContentBlock::Error { message }
                if message == "Provider request failed with HTTP 413"),
            "the provider failure must land as an Error block: {blocks:?}"
        );
        // Missing error object: the block still renders, with a
        // fallback message (never silently empty).
        let blocks = match &entries[2].content {
            Some(aig_core::TranscriptContent::Assistant(b)) => b.clone(),
            other => panic!("assistant content blocks, got {other:?}"),
        };
        assert!(
            matches!(&blocks[0], aig_core::ContentBlock::Error { message }
                if !message.is_empty()),
            "finish=error without detail still yields an Error block: {blocks:?}"
        );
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

    /// Polling merges the fetched tail into the existing entries:
    /// overlapping ids replace from the first hit onward (streamed
    /// edits to the running message included), fully-new tails that
    /// skip past a gap demand a full reload, and empty fetches keep
    /// what's there.
    #[test]
    fn poll_tail_merges_or_demands_full_reload() {
        let entry = |id: &str, text: &str| {
            serde_json::from_value::<OcMessage>(json!({
                "id": id, "type": "user", "time": {"created": 1}, "text": text
            }))
            .map(|m| transcript_entries(&[m], "ses").pop().unwrap())
            .unwrap()
        };
        let existing = vec![
            entry("a", "old a"),
            entry("b", "old b"),
            entry("c", "old c"),
        ];

        // Overlap: the tail starts at "b" (which changed in place —
        // same id, new content) and grew by "d".
        let fetched = vec![
            entry("b", "NEW b"),
            entry("c", "old c"),
            entry("d", "new d"),
        ];
        let merged = merge_tail(&existing, &fetched).expect("overlap must merge");
        assert_eq!(
            merged.iter().map(|e| e.uuid.clone()).collect::<Vec<_>>(),
            vec!["a", "b", "c", "d"]
        );
        let b_text = match &merged[1].content {
            Some(aig_core::TranscriptContent::User(aig_core::UserContent::Text(t))) => t.clone(),
            other => panic!("user text, got {other:?}"),
        };
        assert_eq!(
            b_text, "NEW b",
            "the streamed edit must replace the old tail"
        );

        // Gap: the fetch starts after everything we hold — more new
        // messages arrived than the fetch covered.
        assert!(
            merge_tail(&existing, &[entry("d", "x"), entry("e", "x")]).is_none(),
            "gap must demand a full reload"
        );

        // Empty fetch (nothing changed): keep the existing entries.
        assert_eq!(
            merge_tail(&existing, &[]).unwrap().len(),
            3,
            "empty fetch keeps the view"
        );

        // First load (no existing entries): the fetch IS the view.
        assert_eq!(merge_tail(&[], &fetched).unwrap().len(), 3);
    }

    /// The ecosystem catalogues (§15 step 3) parse from the wrapped
    /// list bodies and the bare config array, tolerating unknown
    /// fields, and the plugin/mcp helpers dig their status tags out.
    #[test]
    fn ecosystem_catalogues_parse() {
        let agents: Vec<OcAgent> = model::parse_wrapped_list(json!({
            "location": {"directory": "/x"},
            "data": [{
                "id": "build", "name": "Build", "mode": "primary", "hidden": false,
                "description": "default agent",
                "permissions": [{"action": "*", "resource": "*", "effect": "allow"}]
            }]
        }));
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].id, "build");
        assert_eq!(agents[0].mode.as_deref(), Some("primary"));
        assert_eq!(agents[0].permissions.len(), 1);

        // Bare arrays parse too (older/alternative shapes).
        let cmds: Vec<OcCommand> = model::parse_wrapped_list(json!([
            {"name": "review", "description": "review changes"}
        ]));
        assert_eq!(cmds[0].name, "review");

        let plugins: Vec<OcPlugin> = model::parse_wrapped_list(json!({
            "data": [{
                "id": "opencode.tool.input.repair",
                "source": {"type": "builtin"},
                "state": {"status": "active"}
            }]
        }));
        assert_eq!(plugins[0].source_kind(), "builtin");
        assert_eq!(plugins[0].status(), "active");

        // Status objects are tagged (verified against the OpenAPI):
        // the helper digs the tag out, strings pass through.
        let servers: Vec<OcMcpServer> = model::parse_wrapped_list(json!({
            "data": [
                {"name": "gh", "status": {"type": "connected"}},
                {"name": "flat", "status": "pending"}
            ]
        }));
        assert_eq!(servers[0].status_str(), "connected");
        assert_eq!(servers[1].status_str(), "pending");

        // Config provenance: a mix of documents and directories.
        let layers: Vec<OcConfigLayer> = model::parse_wrapped_list(json!([
            {"type": "document", "path": "/a/opencode.json", "info": {"model": "x/y"}},
            {"type": "directory", "path": "/a"}
        ]));
        assert_eq!(layers[0].kind, "document");
        assert_eq!(layers[0].info.as_ref().unwrap()["model"], "x/y");
        assert_eq!(layers[1].kind, "directory");
        assert!(layers[1].info.is_none());

        // The model catalogue (§15 step 3 "models" gap): wrapped list
        // with limits, capabilities, variants and pricing; the default
        // model comes wrapped as a single object.
        let models: Vec<OcModelInfo> = model::parse_wrapped_list(json!({
            "data": [{
                "id": "CodeLLMMax", "modelID": "CodeLLMMax", "providerID": "codemate",
                "type": "chat", "name": "Code LLM - Max", "status": "active", "enabled": true,
                "limit": {"context": 262144, "input": 200000, "output": 32768},
                "capabilities": {"tools": true, "input": ["text"], "output": ["text"]},
                "variants": [{"id": "low"}, {"id": "high"}],
                "cost": [
                    {"input": 0, "output": 0, "cache": {"read": 0, "write": 0}},
                    {"input": 3, "output": 15, "cache": {"read": 0.3, "write": 3.75}}
                ]
            }]
        }));
        assert_eq!(models.len(), 1);
        let m = &models[0];
        assert_eq!(m.reference(), "codemate/CodeLLMMax");
        assert_eq!(m.limit.as_ref().unwrap().context, Some(262144));
        assert!(m.capabilities.as_ref().unwrap().tools);
        assert_eq!(m.variants.len(), 2);
        // Zero-priced tiers are skipped; the first priced tier surfaces.
        assert_eq!(m.price(), Some((3.0, 15.0)));

        let default = model::parse_wrapped::<OcModelInfo>(json!({
            "data": {"id": "m", "modelID": "m", "providerID": "p"}
        }))
        .expect("wrapped default model must parse");
        assert_eq!(default.provider_id, "p");
        assert_eq!(default.price(), None, "unpriced models stay unpriced");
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

        // The ecosystem catalogues (§15 step 3) must all answer, even
        // if some are legitimately empty on this install.
        for catalogue in [
            agents().map(|v| (v.len(), "agents")),
            models().map(|v| (v.len(), "models")),
            commands().map(|v| (v.len(), "commands")),
            mcp_servers().map(|v| (v.len(), "mcp")),
            plugins().map(|v| (v.len(), "plugins")),
            config_layers().map(|v| (v.len(), "config")),
        ] {
            let (n, name) = catalogue.expect("ecosystem catalogue failed");
            eprintln!("live_service_smoke: {name}: {n} entries");
        }
        assert!(
            !models().unwrap().is_empty(),
            "the model catalogue is never empty on a working service"
        );
        assert!(
            default_model().is_ok(),
            "the default-model endpoint must answer"
        );
        assert!(
            !config_layers().unwrap().is_empty(),
            "config provenance is never empty on a working service"
        );
    }

    /// Manual smoke test against the real background service
    /// (`cargo test -p aig-opencode -- --ignored`): the windowed load
    /// path the GUI uses to open big sessions. `load_recent` must
    /// deliver the newest ≤200 messages oldest-first; `load_older`
    /// must walk backwards to the session's start without overlaps or
    /// gaps, covering exactly what a full load covers.
    #[test]
    #[ignore = "requires a running opencode background service"]
    fn live_windowed_load() {
        let sessions = list_sessions().expect("service must list sessions");
        assert!(!sessions.is_empty(), "no sessions on the service?");
        // The biggest session exercises the paging hardest.
        let sid = sessions
            .iter()
            .max_by_key(|s| s.tokens.as_ref().and_then(|t| t.output).unwrap_or(0))
            .map(|s| s.id.clone())
            .expect("at least one session");

        let full = load_transcript(&sid).expect("full load must work");
        let window = load_recent(&sid, 200).expect("windowed load must work");
        assert!(window.entries.len() <= 200);
        // Oldest-first, same as a full load.
        let ts: Vec<_> = window.entries.iter().map(|e| e.timestamp.clone()).collect();
        for w in ts.windows(2) {
            assert!(w[0] <= w[1], "window must load oldest-first");
        }
        if full.entries.len() > 200 {
            // The window is exactly the full load's tail.
            let tail = &full.entries[full.entries.len() - window.entries.len()..];
            assert_eq!(
                window
                    .entries
                    .iter()
                    .map(|e| e.uuid.as_str())
                    .collect::<Vec<_>>(),
                tail.iter().map(|e| e.uuid.as_str()).collect::<Vec<_>>(),
                "window must be the newest messages"
            );
            // Walk older pages to the start: no duplicates, no gaps.
            let mut seen: Vec<String> = window.entries.iter().map(|e| e.uuid.clone()).collect();
            let mut cursor = window.older_cursor.clone();
            assert!(cursor.is_some(), "a longer session must page");
            while let Some(c) = cursor.clone() {
                let page = load_older(&sid, &c).expect("older page must load");
                for e in &page.entries {
                    assert!(
                        !seen.contains(&e.uuid),
                        "older page must not repeat a message"
                    );
                    seen.push(e.uuid.clone());
                }
                cursor = page.older_cursor;
            }
            assert_eq!(
                seen.len(),
                full.entries.len(),
                "window + older pages must cover the whole session"
            );
            for e in &full.entries {
                assert!(seen.contains(&e.uuid), "message {} went missing", e.uuid);
            }
        } else {
            assert!(
                window.older_cursor.is_none(),
                "a fully-covered session must not page"
            );
        }
    }

    /// Manual live-chat cycle against the real background service
    /// (`cargo test -p aig-opencode -- --ignored`): create a scratch
    /// session, prompt it, poll busy/idle like the app's oc_live_tick
    /// does, interrupt a second turn, and clean up. This exercises the
    /// exact client functions the GUI live chat drives.
    #[test]
    #[ignore = "requires a running opencode background service"]
    fn live_chat_cycle() {
        // Scratch session, clearly titled, deleted at the end.
        let session = create_session("/tmp", Some("aig-live-chat-cycle"))
            .expect("scratch session must be created");
        let sid = session.id.clone();

        // Prompt: returns immediately; the turn runs on the service.
        prompt(&sid, "Reply with exactly the single word: ok").expect("prompt must be accepted");

        // Poll like the app: session_info for busy detection, tail
        // fetches merged through merge_tail. 60s ceiling for a turn.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let (busy_seen, answered) = loop {
            std::thread::sleep(std::time::Duration::from_millis(300));
            let info = session_info(&sid).expect("session info must load");
            let busy = match (info.time.busy, info.time.idle) {
                (Some(b), Some(i)) => b > i,
                (Some(_), None) => true,
                _ => false,
            };
            let tail = latest_messages(&sid, 100).expect("tail must load");
            let answered = tail.iter().any(|m| {
                m.kind == "assistant"
                    && m.content
                        .as_deref()
                        .unwrap_or_default()
                        .iter()
                        .any(|p| p.get("text").and_then(|t| t.as_str()) == Some("ok"))
            });
            if !busy && answered {
                break (true, true);
            }
            assert!(
                std::time::Instant::now() < deadline,
                "turn never finished: busy={busy} answered={answered}"
            );
        };
        assert!(busy_seen || answered);

        // A second turn gets interrupted: prompt, wait for busy, fire
        // the interrupt, wait for idle again.
        prompt(&sid, "Count from 1 to 50 slowly").expect("second prompt must be accepted");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            std::thread::sleep(std::time::Duration::from_millis(200));
            let info = session_info(&sid).expect("session info must load");
            let busy = match (info.time.busy, info.time.idle) {
                (Some(b), Some(i)) => b > i,
                (Some(_), None) => true,
                _ => false,
            };
            if busy {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "second turn never became busy"
            );
        }
        interrupt(&sid).expect("interrupt must be accepted");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            std::thread::sleep(std::time::Duration::from_millis(300));
            let info = session_info(&sid).expect("session info must load");
            let busy = match (info.time.busy, info.time.idle) {
                (Some(b), Some(i)) => b > i,
                (Some(_), None) => true,
                _ => false,
            };
            if !busy {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "turn kept running after the interrupt"
            );
        }

        // Clean up: the scratch session must be gone.
        delete_session(&sid).expect("scratch session must delete");
        assert!(
            session_info(&sid).is_err(),
            "session must be gone after delete"
        );
    }

    /// Manual live smoke for the session actions (§15.4 step 4)
    /// (`cargo test -p aig-opencode -- --ignored`): fork and compact
    /// against the real service on a scratch session in a scratch
    /// directory, plus the command endpoint's transport (an unknown
    /// name must surface the service error). A real command run is
    /// deliberately NOT exercised: the catalogue's commands are
    /// open-ended agent turns (guided setup, reviews) that can block
    /// on questions — the endpoint itself is a fire-and-forget 204.
    #[test]
    #[ignore = "requires a running opencode background service"]
    fn live_session_actions() {
        let dir = std::env::temp_dir().join(format!("aig-actions-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let session = create_session(dir.to_str().unwrap(), Some("aig-actions-smoke"))
            .expect("scratch session must be created");
        let sid = session.id.clone();
        let is_busy = || match session_info(&sid).expect("session info").time {
            OcTime {
                busy: Some(b),
                idle: Some(i),
                ..
            } => b > i,
            OcTime {
                busy: Some(_),
                idle: None,
                ..
            } => true,
            _ => false,
        };
        let wait_idle = |what: &str| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
            while is_busy() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "{what} never finished"
                );
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        };

        prompt(&sid, "Reply with exactly the single word: ok").expect("prompt");
        wait_idle("first turn");
        assert!(
            messages(&sid)
                .expect("messages")
                .iter()
                .any(|m| m.kind == "assistant"),
            "the turn must answer"
        );

        // Fork: a fresh session through the latest message, titled
        // "… (fork #N)", in the same project.
        let forked = fork(&sid).expect("fork");
        assert_ne!(forked.id, sid, "fork must be a new session");
        assert!(
            forked.title.clone().unwrap_or_default().contains("fork"),
            "fork title must say so: {:?}",
            forked.title
        );
        delete_session(&forked.id).expect("fork cleanup");

        // Compact: the summarization runs like a turn and leaves a
        // compaction message in the transcript.
        compact(&sid).expect("compact");
        wait_idle("compaction");
        assert!(
            messages(&sid)
                .expect("messages")
                .iter()
                .any(|m| m.kind == "compaction"),
            "the transcript must gain a compaction message"
        );

        // Command transport: an unknown name surfaces the service's
        // error body (the CLI prints it with exit 0).
        assert!(
            run_command(&sid, "definitely-not-a-command", "").is_err(),
            "unknown commands must error"
        );

        delete_session(&sid).expect("scratch cleanup");
        std::fs::remove_dir_all(&dir).ok();
    }
}
