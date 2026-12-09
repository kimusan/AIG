//! Background search worker: owns the tantivy index off the UI thread.
//!
//! For very large histories the first full index build reads and parses
//! every transcript — seconds of work that must never stall a frame. The
//! worker thread owns the [`aig_search::SearchIndex`] (created inside the
//! thread, so no tantivy types cross the boundary) and processes commands
//! in order: syncs re-index transcripts whose size changed, searches run
//! against whatever is indexed so far. The UI sends a request and polls
//! for the reply each frame.

use std::sync::mpsc;

use aig_core::SessionSummary;
use aig_search::{SearchDoc, SearchIndex, SearchQuery};

/// Work item for the worker thread.
#[derive(Debug)]
pub enum SearchCommand {
    /// Re-index everything whose transcript changed since it was last
    /// indexed (or was never indexed), retire sessions that vanished.
    Sync(Vec<SessionSummary>),
    /// Drop the index entirely and re-read every transcript from
    /// scratch (About-tab cache management: fixes a stale or wedged
    /// index). Slower than Sync but starts from a clean slate.
    Rebuild(Vec<SessionSummary>),
    /// Report index statistics (sessions indexed, documents).
    Stats,
    /// Run a query; `literal` is the fallback for stray query syntax.
    /// Boxed: the two SearchQueries are far bigger than a Vec header, and
    /// clippy rightly complains about the variant size spread.
    Search {
        /// The query as typed, echoed back so the UI can drop stale
        /// replies (the user kept typing while the worker was busy).
        tag: String,
        base: Box<SearchQuery>,
        literal: Box<SearchQuery>,
    },
}

/// Answer from the worker thread.
#[derive(Debug)]
pub enum SearchReply {
    /// Results of a Search (the query it answers, for staleness checks).
    Searched {
        tag: String,
        results: Result<Vec<SearchDoc>, String>,
    },
    /// Answer to a Stats command (or sent right after a Rebuild, so the
    /// UI can clear its "rebuilding" state once the work is done).
    Stats { sessions: usize, docs: usize },
}

/// Handle to the worker thread. Dropping it closes the command channel;
/// the worker exits after finishing its in-flight command.
pub struct SearchWorker {
    cmd_tx: mpsc::Sender<SearchCommand>,
    reply_rx: mpsc::Receiver<SearchReply>,
}

impl SearchWorker {
    /// Spawn a worker owning a fresh in-memory index.
    pub fn spawn() -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<SearchCommand>();
        let (reply_tx, reply_rx) = mpsc::channel::<SearchReply>();
        std::thread::spawn(move || {
            let mut index = SearchIndex::in_memory();
            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    SearchCommand::Sync(sessions) => sync_index(&mut index, &sessions),
                    SearchCommand::Rebuild(sessions) => {
                        // Fresh index: the size-changed optimization would
                        // keep stale state, and a wedged index should not
                        // survive a rebuild.
                        index = SearchIndex::in_memory();
                        sync_index(&mut index, &sessions);
                        let _ = reply_tx.send(SearchReply::Stats {
                            sessions: index.indexed_sessions(),
                            docs: index.num_docs(),
                        });
                    }
                    SearchCommand::Stats => {
                        let _ = reply_tx.send(SearchReply::Stats {
                            sessions: index.indexed_sessions(),
                            docs: index.num_docs(),
                        });
                    }
                    SearchCommand::Search { tag, base, literal } => {
                        // Sync was requested before every search by the UI
                        // side (Sync then Search in one batch), so the
                        // index is as fresh as the session list it knows.
                        let results = index.search(&base).or_else(|_| index.search(&literal));
                        if reply_tx
                            .send(SearchReply::Searched { tag, results })
                            .is_err()
                        {
                            return; // UI gone
                        }
                    }
                }
            }
        });
        Self { cmd_tx, reply_rx }
    }

    /// Queue a command (non-blocking; the worker processes in order).
    pub fn send(&self, cmd: SearchCommand) {
        // A dropped command (worker already gone) leaves the UI showing
        // stale results — recoverable by the next search.
        let _ = self.cmd_tx.send(cmd);
    }

    /// Drain pending replies, newest last (the caller keeps the latest).
    pub fn poll(&self) -> Vec<SearchReply> {
        let mut out = Vec::new();
        while let Ok(r) = self.reply_rx.try_recv() {
            out.push(r);
        }
        out
    }
}

/// Bring the index up to date with the session list: re-read transcripts
/// whose staleness key changed, retire sessions missing from the list,
/// commit once.
fn sync_index(index: &mut SearchIndex, sessions: &[SessionSummary]) {
    let mut changed = false;
    let mut keep = std::collections::HashSet::new();
    for summary in sessions {
        keep.insert(summary.session_id.clone());
        if index.needs_reindex(summary) {
            // A failed load skips the session without recording anything:
            // the next sync retries it instead of caching an empty index.
            if let Some(entries) = load_entries(summary) {
                index.sync_session(summary, &entries);
                changed = true;
            }
        }
    }
    let before = index.indexed_sessions();
    index.retire(&keep);
    if changed || index.indexed_sessions() != before {
        index.commit();
    }
}

/// Load one session's transcript through its backend. Claude sessions
/// are local JSONL files; opencode sessions have no file — their
/// messages load through the service API (§15.4 step 5: the boundary
/// is the aig-opencode client, never direct file access). Returns None
/// when the backend can't deliver (unreadable file / service down) so
/// the caller can retry later.
fn load_entries(summary: &SessionSummary) -> Option<Vec<aig_core::sessions::TranscriptEntry>> {
    match summary.backend {
        aig_core::Backend::Opencode => {
            let msgs = aig_opencode::messages(&summary.session_id).ok()?;
            Some(aig_opencode::transcript_entries(&msgs, &summary.session_id))
        }
        aig_core::Backend::Claude => Some(aig_core::sessions::load_transcript(&summary.file_path)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sync indexes new sessions; a search then finds their text; a
    /// second sync after growth picks up the new content — all through
    /// the real channel protocol the UI uses.
    #[test]
    fn worker_syncs_then_searches() {
        let dir =
            std::env::temp_dir().join(format!("aig-worker-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("s1.jsonl");
        std::fs::write(
            &file,
            concat!(
                r#"{"type":"user","sessionId":"s1","uuid":"u1","message":{"role":"user","content":"the needle is here"}}"#,
                "\n",
            ),
        )
        .unwrap();
        let summary = SessionSummary {
            file_path: file.clone(),
            session_id: "s1".into(),
            size_bytes: std::fs::metadata(&file).unwrap().len(),
            ..Default::default()
        };

        let worker = SearchWorker::spawn();
        worker.send(SearchCommand::Sync(vec![summary.clone()]));
        let base = SearchQuery {
            text: "needle".into(),
            limit: 100,
            max_per_session: 5,
            ..Default::default()
        };
        worker.send(SearchCommand::Search {
            tag: "q1".into(),
            literal: Box::new(base.clone()),
            base: Box::new(base),
        });

        // Wait for the search reply (sync runs first, in order).
        let reply = worker
            .reply_rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("worker never answered");
        let (tag, results) = match reply {
            SearchReply::Searched { tag, results } => (tag, results),
            SearchReply::Stats { .. } => panic!("expected a search reply, got stats"),
        };
        assert_eq!(tag, "q1");
        let docs = results.expect("search failed");
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].session_id, "s1");

        // Stats after a sync: the session and its documents are counted.
        worker.send(SearchCommand::Stats);
        let reply = worker
            .reply_rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("worker never answered stats");
        let (sessions, docs) = match reply {
            SearchReply::Stats { sessions, docs } => (sessions, docs),
            SearchReply::Searched { .. } => panic!("expected stats, got a search reply"),
        };
        assert_eq!(sessions, 1);
        assert!(docs >= 1);

        // Grow the transcript; a re-sync finds the new text.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let mut text = std::fs::read_to_string(&file).unwrap();
        text.push_str(concat!(
            r#"{"type":"assistant","sessionId":"s1","uuid":"a1","message":{"role":"assistant","content":[{"type":"text","text":"a second needle for the growth path"}]}}"#,
            "\n",
        ));
        std::fs::write(&file, &text).unwrap();
        let grown = SessionSummary {
            size_bytes: std::fs::metadata(&file).unwrap().len(),
            ..summary
        };
        worker.send(SearchCommand::Sync(vec![grown.clone()]));
        let base = SearchQuery {
            text: "growth".into(),
            limit: 100,
            max_per_session: 5,
            ..Default::default()
        };
        worker.send(SearchCommand::Search {
            tag: "q2".into(),
            literal: Box::new(base.clone()),
            base: Box::new(base),
        });
        let reply = worker
            .reply_rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("worker never answered the second search");
        let results = match reply {
            SearchReply::Searched { results, .. } => results,
            SearchReply::Stats { .. } => panic!("expected a search reply, got stats"),
        };
        assert_eq!(results.expect("second search failed").len(), 1);

        // A full rebuild starts from a fresh index, answers with stats,
        // and the rebuilt index still finds everything.
        worker.send(SearchCommand::Rebuild(vec![grown]));
        let reply = worker
            .reply_rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("rebuild never answered");
        let (sessions, docs) = match reply {
            SearchReply::Stats { sessions, docs } => (sessions, docs),
            SearchReply::Searched { .. } => panic!("rebuild should answer with stats"),
        };
        assert_eq!(sessions, 1);
        assert!(docs >= 2, "both entries indexed after rebuild");
        let base = SearchQuery {
            text: "growth".into(),
            limit: 100,
            max_per_session: 5,
            ..Default::default()
        };
        worker.send(SearchCommand::Search {
            tag: "q3".into(),
            literal: Box::new(base.clone()),
            base: Box::new(base),
        });
        let reply = worker
            .reply_rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("worker never answered the post-rebuild search");
        let results = match reply {
            SearchReply::Searched { results, .. } => results,
            SearchReply::Stats { .. } => panic!("expected a search reply, got stats"),
        };
        assert_eq!(results.expect("post-rebuild search failed").len(), 1);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// Manual end-to-end opencode search smoke against the real
    /// background service (`cargo test -p aig-app search --
    /// --ignored`): §15.4 step 5 — a scratch session is prompted with
    /// a needle, its messages load through the API (never a file),
    /// and the search worker must index and find them. Deletes the
    /// scratch session afterwards.
    #[test]
    #[ignore = "requires a running opencode background service"]
    fn opencode_sessions_index_and_search_live() {
        // Scratch session with a unique needle in the transcript.
        let session =
            aig_opencode::create_session("/tmp", Some("aig-search-smoke")).expect("scratch");
        let sid = session.id.clone();
        aig_opencode::prompt(&sid, "Reply with exactly: aig search needle qzwxecrv")
            .expect("prompt accepted");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            std::thread::sleep(std::time::Duration::from_millis(300));
            let msgs = aig_opencode::latest_messages(&sid, 100).expect("tail loads");
            let answered = msgs.iter().any(|m| {
                m.kind == "assistant"
                    && m.content.as_deref().unwrap_or_default().iter().any(|p| {
                        p.get("text").and_then(|t| t.as_str()) == Some("aig search needle qzwxecrv")
                    })
            });
            if answered {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the needle turn never finished"
            );
        }

        // Real summaries, exactly as the sidebar scan produces them.
        let sessions = aig_opencode::list_sessions().expect("sessions list");
        let projects = aig_opencode::list_projects().expect("projects list");
        let summaries: Vec<SessionSummary> = aig_opencode::group_projects(&sessions, &projects)
            .into_iter()
            .flat_map(|p| p.sessions)
            .collect();
        assert!(
            summaries.iter().any(|s| s.session_id == sid),
            "scratch session must appear in the scan"
        );

        // Sync + search through the real worker protocol.
        let worker = SearchWorker::spawn();
        worker.send(SearchCommand::Sync(summaries.clone()));
        let base = SearchQuery {
            text: "qzwxecrv".into(),
            limit: 100,
            max_per_session: 5,
            ..Default::default()
        };
        worker.send(SearchCommand::Search {
            tag: "qzwxecrv".into(),
            literal: Box::new(base.clone()),
            base: Box::new(base),
        });
        let reply = worker
            .reply_rx
            .recv_timeout(std::time::Duration::from_secs(120))
            .expect("worker never answered");
        let results = match reply {
            SearchReply::Searched { results, .. } => results,
            SearchReply::Stats { .. } => panic!("expected a search reply"),
        };
        let docs = results.expect("search failed");
        assert!(
            docs.iter().any(|d| d.session_id == sid),
            "the needle in the opencode session must be found: {docs:?}"
        );

        // Re-sync is a no-op: the staleness keys are unchanged.
        worker.send(SearchCommand::Sync(summaries));
        worker.send(SearchCommand::Stats);
        let reply = worker
            .reply_rx
            .recv_timeout(std::time::Duration::from_secs(120))
            .expect("stats never answered");
        if let SearchReply::Stats { sessions, .. } = reply {
            assert!(
                sessions >= 1,
                "opencode sessions must count toward the index stats"
            );
        }

        aig_opencode::delete_session(&sid).expect("scratch must delete");
    }
}
