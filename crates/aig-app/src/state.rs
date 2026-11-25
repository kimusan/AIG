//! Shared UI state: loaded index, selected session, fold states, prefs.

use std::path::PathBuf;

use aig_core::{ClaudePaths, ConfigSnapshot, Ecosystem, SessionIndex, TranscriptEntry};
use aig_render::ThemePreference;

use crate::chat::ChatTab;

/// Which session/view the central panel shows.
#[derive(Debug, Clone)]
pub struct OpenSession {
    pub summary: aig_core::SessionSummary,
    pub entries: Vec<TranscriptEntry>,
    /// id -> folded (per tool card / thinking block)
    pub folded: std::collections::HashSet<String>,
    pub auto_scroll: bool,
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

    /// Rescan everything (sessions, config, ecosystem, CLI detection).
    pub fn refresh(&mut self) {
        self.index = SessionIndex::scan(&self.paths);
        let project = self
            .active_project_path();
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
        self.open_sessions.push(OpenSession {
            summary,
            entries,
            folded: Default::default(),
            auto_scroll: false,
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
