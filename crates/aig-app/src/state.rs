//! Shared UI state: loaded index, selected session, fold states, prefs.

use std::path::PathBuf;

use aig_core::{ClaudePaths, ConfigSnapshot, Ecosystem, SessionIndex, TranscriptEntry};
use aig_render::ThemePreference;

use crate::chat::ChatTab;

/// Which session/view the central panel shows.
#[derive(Default)]
pub struct OpenSession {
    pub summary: aig_core::SessionSummary,
    pub entries: Vec<TranscriptEntry>,
    /// id -> folded (per tool card / thinking block)
    pub folded: std::collections::HashSet<String>,
    pub auto_scroll: bool,
    /// Transcript size at last load; used to detect growth (attach mode).
    pub loaded_size: u64,
    /// Last export error, shown once above the transcript.
    pub export_error: Option<String>,
    /// Set by the Fork button; consumed by the app layer.
    pub fork_requested: bool,
    /// Set by the Compare button; consumed by the app layer.
    pub compare_requested: bool,
    /// The transcript grew while this session was not the active view
    /// (attach mode) — shown as a badge until the user looks at it.
    pub needs_attention: bool,
    /// Entry uuid to highlight (from a search hit); cleared with Escape.
    pub highlight: Option<String>,
    /// Scroll the highlighted entry into view on the next frame (once per
    /// jump — the highlight itself stays until dismissed).
    pub jump_pending: bool,
    /// Up/Down prompt recall for the composer (CLI per-project history +
    /// prompts sent through it).
    pub history: crate::input_history::InputHistory,
    /// Draft text in the session composer.
    pub composer_input: String,
    /// Set when the user sends from the session composer; the app layer
    /// resumes the session live and delivers the text.
    pub resume_request: Option<String>,
}

impl OpenSession {
    /// Fold all tool cards and thinking blocks; unfold all resets.
    pub fn fold_all(&mut self, folded: bool, ids: impl Iterator<Item = String>) {
        self.folded.clear();
        if folded {
            self.folded.extend(ids);
        }
    }
}

/// One search result: where the hit is, and the text around it.
#[derive(Debug, Clone)]
pub struct SearchHit {
    pub session: aig_core::SessionSummary,
    /// "user" | "assistant" | "tool"
    pub role: &'static str,
    pub snippet: String,
    /// Uuid of the transcript entry the hit is in — used to jump to and
    /// highlight it when the hit is clicked.
    pub entry_uuid: String,
}

/// In-progress user-settings edit (Preferences → Settings).
#[derive(Clone, Default)]
pub struct SettingsEditor {
    /// Pretty-printed contents as loaded from disk.
    pub original: String,
    pub draft: String,
    /// Last save failure, shown once below the buttons.
    pub save_error: Option<String>,
}

/// Which file the Permissions tab is editing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PermScope {
    /// `~/.claude/settings.json`
    User,
    /// `<project>/.claude/settings.local.json` — index into
    /// `AigState::index.projects`.
    Project(usize),
}

/// Draft state for the Permissions tab (tool allow/deny/ask rules).
#[derive(Default)]
pub struct PermissionsUi {
    pub scope: Option<PermScope>,
    /// Scope whose rules are currently loaded; when it differs from
    /// `scope` the tab reloads from disk.
    pub loaded_scope: Option<PermScope>,
    /// Rules as loaded from the scoped file.
    pub original: aig_core::PermissionRules,
    /// In-progress edits.
    pub draft: aig_core::PermissionRules,
    /// Text for the add-rule field.
    pub add_input: String,
    /// Validation / add failure, shown inline.
    pub add_error: Option<String>,
    /// Last save failure, shown once below the buttons.
    pub save_error: Option<String>,
}

#[derive(Default)]
pub struct AigState {
    pub paths: ClaudePaths,
    pub index: SessionIndex,
    pub config: ConfigSnapshot,
    pub ecosystem: Ecosystem,
    pub open_sessions: Vec<OpenSession>,
    pub active_session: Option<usize>,
    /// Live chat tabs (driver-backed).
    pub chats: Vec<ChatTab>,
    pub active_chat: Option<usize>,
    pub theme_pref: ThemePreference,
    pub show_prefs: bool,
    pub prefs_tab: usize,
    pub status: String,
    pub claude_version: Option<String>,
    pub claude_found: bool,
    /// Sidebar mode: project-grouped session list vs. search results.
    pub search_mode: bool,
    pub search_query: String,
    pub search_results: Vec<SearchHit>,
    /// Active user-settings editor, if the Settings tab is editing.
    pub settings_editor: Option<SettingsEditor>,
    /// Draft state for the Permissions tab.
    pub permissions_ui: PermissionsUi,
    /// Split-compare view: indices into `open_sessions` shown side by side.
    pub split: Option<(usize, usize)>,
}

impl AigState {
    pub fn new() -> Self {
        let paths = ClaudePaths::detect();
        let mut s = AigState {
            paths,
            ..Default::default()
        };
        s.refresh();
        s
    }

    /// Rescan everything (sessions, config, ecosystem, CLI detection) and
    /// reload open sessions whose transcripts changed on disk (attach mode).
    pub fn refresh(&mut self) {
        self.index = SessionIndex::scan(&self.paths);

        // Attach mode: any open session whose file grew gets its entries
        // reloaded so the view follows the live conversation.
        let mut updates: Vec<(usize, aig_core::SessionSummary)> = Vec::new();
        for (i, open) in self.open_sessions.iter().enumerate() {
            for p in &self.index.projects {
                for s in &p.sessions {
                    if s.session_id == open.summary.session_id && s.size_bytes != open.loaded_size {
                        updates.push((i, s.clone()));
                    }
                }
            }
        }
        for (i, updated) in updates {
            let Some(open) = self.open_sessions.get_mut(i) else {
                continue;
            };
            // Attention: the conversation advanced while the user was
            // looking at something else. Skipped when this session IS the
            // active view, or when the growth comes from a live chat the
            // user is actively watching (a resume of this very session).
            let is_active_view = self.active_chat.is_none() && self.active_session == Some(i);
            let watched_by_active_chat = self.active_chat.is_some_and(|ci| {
                self.chats
                    .get(ci)
                    .is_some_and(|c| c.session_id == Some(updated.session_id.clone()))
            });
            if !is_active_view && !watched_by_active_chat {
                open.needs_attention = true;
            }
            open.entries = aig_core::sessions::load_transcript(&updated.file_path);
            open.loaded_size = updated.size_bytes;
            if updated.is_live() {
                open.auto_scroll = true;
            }
            open.summary = updated;
        }

        let project = self.active_project_path();
        self.config = ConfigSnapshot::load(&self.paths, project.as_deref());
        self.ecosystem = Ecosystem::scan(&self.paths, project.as_deref(), &self.config);
        if self.claude_version.is_none() {
            self.claude_found = aig_core::config::find_claude_cli().is_some();
            // Version detection spawns a process; do it off the UI thread later.
        }
        self.status = format!(
            "{} projects · {} sessions",
            self.index.projects.len(),
            self.index.total_sessions()
        );
    }

    pub fn active_project_path(&self) -> Option<PathBuf> {
        self.index
            .projects
            .iter()
            .map(|p| p.path.clone())
            .find(|p| p.is_dir())
    }

    pub fn open_session(&mut self, summary: aig_core::SessionSummary) {
        let i = self.ensure_session_open(summary);
        self.active_session = Some(i);
        // Opening/activating a session exits split-compare mode.
        self.split = None;
    }

    /// Open (or switch to) a session and jump to one of its entries —
    /// used by search results: the entry is highlighted and scrolled
    /// into view.
    pub fn open_session_and_jump(&mut self, summary: aig_core::SessionSummary, entry_uuid: String) {
        let i = self.ensure_session_open(summary);
        self.active_session = Some(i);
        self.split = None;
        if let Some(open) = self.open_sessions.get_mut(i) {
            open.highlight = Some(entry_uuid);
            open.jump_pending = true;
        }
    }

    /// Ensure a session is open, returning its index. Does not change the
    /// active session or leave split mode (used by the compare picker).
    pub fn ensure_session_open(&mut self, summary: aig_core::SessionSummary) -> usize {
        if let Some(i) = self
            .open_sessions
            .iter()
            .position(|s| s.summary.session_id == summary.session_id)
        {
            return i;
        }
        let entries = aig_core::sessions::load_transcript(&summary.file_path);
        let loaded_size = summary.size_bytes;
        let history = crate::input_history::InputHistory::load(summary.project_path.as_deref());
        self.open_sessions.push(OpenSession {
            summary,
            entries,
            history,
            folded: Default::default(),
            // Start stuck to the bottom: the latest turns are what you open
            // a session for. Scrolling up un-sticks (egui semantics).
            auto_scroll: true,
            loaded_size,
            export_error: None,
            fork_requested: false,
            compare_requested: false,
            needs_attention: false,
            highlight: None,
            jump_pending: false,
            composer_input: String::new(),
            resume_request: None,
        });
        self.open_sessions.len() - 1
    }

    pub fn close_session(&mut self, idx: usize) {
        if self.open_sessions.len() <= idx {
            return;
        }
        self.open_sessions.remove(idx);
        self.active_session =
            self.active_session
                .filter(|&a| a != idx)
                .map(|a| if a > idx { a - 1 } else { a });
        if self.active_session.is_none() {
            self.active_session = self.open_sessions.len().checked_sub(1);
        }
        // Keep the split view coherent: dropping either side exits it,
        // otherwise indices shift down past the removed one.
        self.split = self.split.and_then(|(a, b)| {
            if a == idx || b == idx || a == b {
                None
            } else {
                Some((
                    if a > idx { a - 1 } else { a },
                    if b > idx { b - 1 } else { b },
                ))
            }
        });
    }

    /// Full-text search across every indexed session's transcript.
    ///
    /// Scans user text, assistant text blocks, and tool results
    /// (case-insensitive substring). Results are capped; snippets show the
    /// matching line trimmed around the hit.
    pub fn run_search(&mut self) {
        let query = self.search_query.trim().to_lowercase();
        let mut results: Vec<SearchHit> = Vec::new();
        if query.is_empty() {
            self.search_results = results;
            return;
        }
        const MAX_HITS: usize = 100;
        const MAX_PER_SESSION: usize = 5;

        'sessions: for project in &self.index.projects {
            for summary in &project.sessions {
                let entries = aig_core::sessions::load_transcript(&summary.file_path);
                let mut hits_in_session = 0;
                for e in &entries {
                    for (role, text) in searchable_text(e) {
                        if let Some(snippet) = snippet_around(&text, &query) {
                            results.push(SearchHit {
                                session: summary.clone(),
                                role,
                                snippet,
                                entry_uuid: e.uuid.clone(),
                            });
                            hits_in_session += 1;
                        }
                        if results.len() >= MAX_HITS {
                            break 'sessions;
                        }
                        if hits_in_session >= MAX_PER_SESSION {
                            break;
                        }
                    }
                }
            }
        }
        self.search_results = results;
    }
}

/// Extract (role, text) pairs searched in one transcript entry.
fn searchable_text(e: &TranscriptEntry) -> Vec<(&'static str, String)> {
    use aig_core::{TranscriptContent, UserContent};
    let mut out = Vec::new();
    match &e.content {
        Some(TranscriptContent::User(UserContent::Text(t))) => {
            out.push(("user", t.clone()));
        }
        Some(TranscriptContent::User(UserContent::Blocks(blocks))) => {
            for b in blocks {
                if let aig_core::ContentBlock::ToolResult { content, .. } = b {
                    out.push(("tool", content.clone()));
                }
            }
        }
        Some(TranscriptContent::Assistant(blocks)) => {
            for b in blocks {
                if let aig_core::ContentBlock::Text(t) = b {
                    out.push(("assistant", t.clone()));
                }
            }
        }
        _ => {}
    }
    out
}

/// One-line snippet around the first case-insensitive match, or None.
fn snippet_around(text: &str, query: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let pos = lower.find(query)?;
    // The line containing the match.
    let line_start = text[..pos].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let line_end = text[pos..]
        .find('\n')
        .map(|p| pos + p)
        .unwrap_or(text.len());
    let line = &text[line_start..line_end];
    let mut s: String = line.trim().chars().take(120).collect();
    if line.trim().chars().count() > 120 {
        s.push('…');
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture_home() -> std::path::PathBuf {
        let home = std::env::temp_dir().join(format!(
            "aig-state-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let dir = home.join(".claude/projects/-home-u-proj");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("s1.jsonl"),
            concat!(
                r#"{"type":"user","sessionId":"s1","uuid":"u1","cwd":"/home/u/proj","message":{"role":"user","content":"first question"}}"#,
                "\n",
            ),
        )
        .unwrap();
        home
    }

    /// Attach mode: an open session must pick up transcript growth on refresh
    /// and flag auto-scroll while the file is being actively written.
    #[test]
    fn open_session_reloads_on_growth() {
        let home = fixture_home();
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        let summary = state.index.projects[0].sessions[0].clone();
        state.open_session(summary);
        assert_eq!(state.open_sessions[0].entries.len(), 1);
        // Sessions open stuck to the bottom (latest responses visible).
        assert!(state.open_sessions[0].auto_scroll);

        // Append a turn (fresh mtime => live).
        std::thread::sleep(std::time::Duration::from_millis(20));
        let file = home.join(".claude/projects/-home-u-proj/s1.jsonl");
        let mut text = fs::read_to_string(&file).unwrap();
        text.push_str(concat!(
            r#"{"type":"assistant","sessionId":"s1","uuid":"a1","message":{"role":"assistant","model":"m","content":[{"type":"text","text":"answer"}]}}"#,
            "\n",
        ));
        fs::write(&file, &text).unwrap();

        state.refresh();
        assert_eq!(state.open_sessions[0].entries.len(), 2);
        assert_eq!(
            state.open_sessions[0].loaded_size,
            fs::metadata(&file).unwrap().len()
        );
        assert!(state.open_sessions[0].summary.is_live());
        assert!(state.open_sessions[0].auto_scroll);

        // Fold state survives the reload.
        state.open_sessions[0].folded.insert("keep".into());
        let doubled = format!("{text}{text}");
        fs::write(&file, doubled).unwrap();
        state.refresh();
        assert!(state.open_sessions[0].folded.contains("keep"));

        fs::remove_dir_all(&home).ok();
    }

    /// Attention: transcript growth marks an open session only when the
    /// user is not looking at it.
    #[test]
    fn growth_marks_attention_only_when_not_viewed() {
        let home = fixture_home();
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        let summary = state.index.projects[0].sessions[0].clone();
        state.open_session(summary); // becomes the active view

        // Grow while it IS the active view → no attention.
        let file = home.join(".claude/projects/-home-u-proj/s1.jsonl");
        let mut text = fs::read_to_string(&file).unwrap();
        text.push_str(concat!(
            r#"{"type":"assistant","sessionId":"s1","uuid":"a1","message":{"role":"assistant","model":"m","content":[{"type":"text","text":"answer"}]}}"#,
            "\n",
        ));
        fs::write(&file, &text).unwrap();
        state.refresh();
        assert!(!state.open_sessions[0].needs_attention);

        // Switch the view away, grow again → attention.
        state.active_session = None;
        text.push_str(concat!(
            r#"{"type":"assistant","sessionId":"s1","uuid":"a2","message":{"role":"assistant","model":"m","content":[{"type":"text","text":"more"}]}}"#,
            "\n",
        ));
        fs::write(&file, &text).unwrap();
        state.refresh();
        assert!(
            state.open_sessions[0].needs_attention,
            "growth while out of view did not mark attention"
        );

        fs::remove_dir_all(&home).ok();
    }

    /// Growth caused by a live chat the user is actively watching (a
    /// resume of that very session) must not mark the session.
    #[cfg(unix)] // needs a unix-y spawnable stand-in for claude (/bin/cat)
    #[test]
    fn growth_from_watched_chat_does_not_mark() {
        let home = fixture_home();
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        let summary = state.index.projects[0].sessions[0].clone();
        state.open_session(summary);

        // Simulate the resume flow: the active view is a live chat that
        // writes to this session's transcript.
        let opts = aig_ipc::DriverOptions {
            claude_path: Some(std::path::PathBuf::from("/bin/cat")),
            ..Default::default()
        };
        let mut chat = crate::chat::ChatTab::start(opts, "live".into()).unwrap();
        chat.session_id = Some("s1".into());
        state.chats.push(chat);
        state.active_chat = Some(0);
        state.active_session = None;

        let file = home.join(".claude/projects/-home-u-proj/s1.jsonl");
        let mut text = fs::read_to_string(&file).unwrap();
        text.push_str(concat!(
            r#"{"type":"assistant","sessionId":"s1","uuid":"a1","message":{"role":"assistant","model":"m","content":[{"type":"text","text":"answer"}]}}"#,
            "\n",
        ));
        fs::write(&file, &text).unwrap();
        state.refresh();
        assert!(
            !state.open_sessions[0].needs_attention,
            "growth from the watched live chat marked the session"
        );

        state.chats[0].stop();
        fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn search_finds_hits_with_snippets() {
        let home = fixture_home();
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();

        state.search_query = "FIRST question".into();
        state.run_search();
        assert_eq!(state.search_results.len(), 1);
        let hit = &state.search_results[0];
        assert_eq!(hit.role, "user");
        assert_eq!(hit.session.session_id, "s1");
        assert_eq!(hit.entry_uuid, "u1", "hit must locate its transcript entry");
        assert!(hit.snippet.to_lowercase().contains("first question"));

        state.search_query = "nonexistent-thing".into();
        state.run_search();
        assert!(state.search_results.is_empty());

        state.search_query = "   ".into();
        state.run_search();
        assert!(state.search_results.is_empty());

        fs::remove_dir_all(&home).ok();
    }

    /// Search jump: clicking a hit opens the session with the matching
    /// entry highlighted and a pending scroll; opening the same session
    /// again (second hit) replaces the highlight.
    #[test]
    fn search_jump_sets_highlight() {
        let home = fixture_home();
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        state.search_query = "first question".into();
        state.run_search();
        let hit = state.search_results[0].clone();

        state.open_session_and_jump(hit.session.clone(), hit.entry_uuid.clone());
        assert_eq!(state.active_session, Some(0));
        assert_eq!(state.open_sessions[0].highlight.as_deref(), Some("u1"));
        assert!(state.open_sessions[0].jump_pending);

        // A second jump to the same session replaces the highlight target.
        state.open_session_and_jump(hit.session, "u9".into());
        assert_eq!(state.open_sessions[0].highlight.as_deref(), Some("u9"));

        fs::remove_dir_all(&home).ok();
    }

    /// Split-compare bookkeeping: entering/opening sessions exits split,
    /// closing a side exits it, closing an earlier session remaps indices.
    #[test]
    fn split_view_bookkeeping() {
        let home = fixture_home();
        // A second session in the same project.
        let dir = home.join(".claude/projects/-home-u-proj");
        fs::write(
            dir.join("s2.jsonl"),
            concat!(
                r#"{"type":"user","sessionId":"s2","uuid":"u2","cwd":"/home/u/proj","message":{"role":"user","content":"second session"}}"#,
                "\n",
            ),
        )
        .unwrap();

        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        let s1 = state.index.projects[0]
            .sessions
            .iter()
            .find(|s| s.session_id == "s1")
            .cloned()
            .unwrap();
        let s2 = state.index.projects[0]
            .sessions
            .iter()
            .find(|s| s.session_id == "s2")
            .cloned()
            .unwrap();

        state.open_session(s1.clone());
        state.open_session(s2.clone());
        assert_eq!(state.open_sessions.len(), 2);

        // Compare pairing.
        let i1 = state.ensure_session_open(s1.clone());
        let i2 = state.ensure_session_open(s2.clone());
        state.split = Some((i1, i2));
        assert_eq!(
            state.ensure_session_open(s2.clone()),
            i2,
            "no duplicate open"
        );

        // Opening (activating) any session leaves split mode.
        state.open_session(s2.clone());
        assert!(state.split.is_none());

        // Closing one side of a split exits it.
        state.split = Some((0, 1));
        state.close_session(1);
        assert!(state.split.is_none());
        assert_eq!(state.open_sessions.len(), 1);

        // Closing a session BEFORE both split sides remaps the indices.
        // Reopen both: [s1 at 0, s2 at 1].
        state.open_session(s1.clone());
        state.open_session(s2.clone());
        state.split = Some((1, 2));
        state.close_session(0);
        assert_eq!(state.split, Some((0, 1)));

        fs::remove_dir_all(&home).ok();
    }
}
