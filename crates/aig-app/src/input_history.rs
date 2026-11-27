//! Prompt history recall for the composers: loads the CLI's own per-project
//! history from `~/.claude.json`, appends prompts sent through the GUI, and
//! browses them with Up/Down (claude-cli convention) while preserving the
//! in-progress draft.

use aig_core::PromptHistoryEntry;

pub struct InputHistory {
    /// Oldest first; recall starts from the newest (last).
    entries: Vec<String>,
    /// Browsing position into `entries`; None = live input, not browsing.
    index: Option<usize>,
    /// The in-progress draft saved when browsing started.
    draft: String,
}

impl InputHistory {
    /// From the CLI's per-project prompt history.
    pub fn load(project: Option<&std::path::Path>) -> Self {
        let paths = aig_core::ClaudePaths::detect();
        let entries = aig_core::prompt_history(&paths, project)
            .into_iter()
            .map(|PromptHistoryEntry { display, .. }| display)
            .collect();
        Self {
            entries,
            index: None,
            draft: String::new(),
        }
    }

    pub fn empty() -> Self {
        Self {
            entries: Vec::new(),
            index: None,
            draft: String::new(),
        }
    }

    /// From already-known prompts (e.g. seeding tests or a future
    /// in-memory-only history source).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_entries(entries: impl IntoIterator<Item = String>) -> Self {
        Self {
            entries: entries.into_iter().collect(),
            index: None,
            draft: String::new(),
        }
    }

    /// A prompt was sent: append it (skipping consecutive duplicates) and
    /// leave browsing mode.
    pub fn record(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if self.entries.last().map(String::as_str) != Some(text) {
            self.entries.push(text.to_string());
        }
        self.index = None;
        self.draft.clear();
    }

    /// True while browsing history (Up has been pressed).
    pub fn browsing(&self) -> bool {
        self.index.is_some()
    }

    /// Recall the previous (older) prompt. Returns true if the buffer was
    /// replaced — i.e. Up should not also move the text cursor.
    pub fn up(&mut self, current: &mut String) -> bool {
        match self.index {
            None => {
                let Some(last) = self.entries.len().checked_sub(1) else {
                    return false;
                };
                self.draft = current.clone();
                self.index = Some(last);
                *current = self.entries[last].clone();
                true
            }
            Some(0) => true, // already at the oldest — swallow the key
            Some(i) => {
                self.index = Some(i - 1);
                *current = self.entries[i - 1].clone();
                true
            }
        }
    }

    /// Step back toward the live input; past the newest entry the saved
    /// draft is restored. Returns true if the buffer was replaced.
    pub fn down(&mut self, current: &mut String) -> bool {
        let Some(i) = self.index else {
            return false;
        };
        match self.entries.len().checked_sub(1) {
            Some(last) if i < last => {
                self.index = Some(i + 1);
                *current = self.entries[i + 1].clone();
            }
            _ => {
                // Past the newest: back to the draft.
                self.index = None;
                *current = std::mem::take(&mut self.draft);
            }
        }
        true
    }

    /// Leave browsing mode without touching the buffer (e.g. the user
    /// edited the recalled text — it becomes the new draft).
    pub fn stop_browsing(&mut self) {
        self.index = None;
        self.draft.clear();
    }
}

impl Default for InputHistory {
    fn default() -> Self {
        Self::empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hist(items: &[&str]) -> InputHistory {
        InputHistory {
            entries: items.iter().map(|s| s.to_string()).collect(),
            index: None,
            draft: String::new(),
        }
    }

    #[test]
    fn up_down_roundtrip_restores_draft() {
        let mut h = hist(&["one", "two", "three"]);
        let mut buf = "draft text".to_string();

        assert!(h.up(&mut buf));
        assert_eq!(buf, "three");
        assert!(h.up(&mut buf));
        assert_eq!(buf, "two");
        assert!(h.up(&mut buf));
        assert_eq!(buf, "one");
        // At the oldest: swallowed, stays.
        assert!(h.up(&mut buf));
        assert_eq!(buf, "one");

        assert!(h.down(&mut buf));
        assert_eq!(buf, "two");
        assert!(h.down(&mut buf));
        assert_eq!(buf, "three");
        // Past the newest: draft restored, browsing ends.
        assert!(h.down(&mut buf));
        assert_eq!(buf, "draft text");
        assert!(!h.browsing());
        // Further Down does nothing.
        assert!(!h.down(&mut buf));
    }

    #[test]
    fn record_appends_and_dedupes() {
        let mut h = hist(&["one"]);
        let mut buf = String::new();
        h.record("two");
        h.record("two"); // consecutive duplicate skipped
        h.record("   "); // blank skipped
        assert_eq!(h.entries, vec!["one", "two"]);

        // Browsing state resets on send.
        assert!(h.up(&mut buf));
        assert!(h.browsing());
        h.record("three");
        assert!(!h.browsing());
        assert_eq!(h.entries, vec!["one", "two", "three"]);
        // Recall starts from the newest.
        assert!(h.up(&mut buf));
        assert_eq!(buf, "three");
    }

    #[test]
    fn empty_history_swallows_nothing() {
        let mut h = InputHistory::empty();
        let mut buf = String::new();
        assert!(!h.up(&mut buf));
        assert!(!h.down(&mut buf));
        assert_eq!(buf, "");
    }
}
