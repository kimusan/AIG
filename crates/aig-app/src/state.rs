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
                    if s.session_id == open.summary.session_id
                        && s.size_bytes != open.loaded_size
                    {
                        updates.push((i, s.clone()));
                    }
                }
            }
        }
        for (i, updated) in updates {
            let Some(open) = self.open_sessions.get_mut(i) else { continue };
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
        if let Some(i) = self
            .open_sessions
            .iter()
            .position(|s| s.summary.session_id == summary.session_id)
        {
            self.active_session = Some(i);
            return;
        }
        let entries = aig_core::sessions::load_transcript(&summary.file_path);
        let loaded_size = summary.size_bytes;
        self.open_sessions.push(OpenSession {
            summary,
            entries,
            folded: Default::default(),
            auto_scroll: false,
            loaded_size,
        });
        self.active_session = Some(self.open_sessions.len() - 1);
    }

    pub fn close_session(&mut self, idx: usize) {
        if self.open_sessions.len() <= idx {
            return;
        }
        self.open_sessions.remove(idx);
        self.active_session = self.active_session.filter(|&a| a != idx).map(|a| {
            if a > idx {
                a - 1
            } else {
                a
            }
        });
        if self.active_session.is_none() {
            self.active_session = self.open_sessions.len().checked_sub(1);
        }
    }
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
        assert!(!state.open_sessions[0].auto_scroll);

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
        assert_eq!(state.open_sessions[0].loaded_size, fs::metadata(&file).unwrap().len());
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
}
