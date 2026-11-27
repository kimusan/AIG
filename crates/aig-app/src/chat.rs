//! Live chat tab: owns a driver handle and an in-memory transcript built
//! from AppEvents (identical model to replayed sessions).

use aig_core::{MessageKind, TranscriptContent, TranscriptEntry, UserContent};
use aig_ipc::{AppEvent, Driver, DriverHandle, DriverOptions};

use crate::input_history::InputHistory;

pub struct ChatTab {
    pub title: String,
    pub cwd: Option<std::path::PathBuf>,
    pub driver: DriverHandle,
    pub entries: Vec<TranscriptEntry>,
    pub streaming_text: String,
    pub input: String,
    pub session_id: Option<String>,
    pub model: Option<String>,
    pub cost_usd: f64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub busy: bool,
    pub error: Option<String>,
    /// A turn finished (or the driver errored) while this chat was not the
    /// active view — shown as a badge until the user looks at it.
    pub needs_attention: bool,
    /// Why attention was requested (notification text); None while the
    /// chat isn't awaiting attention.
    pub attention_reason: Option<String>,
    /// Turns that finished unseen; shown on the tab badge.
    pub unseen_turns: u32,
    /// Up/Down prompt recall (CLI per-project history + prompts sent here).
    pub history: InputHistory,
    /// Persistent fold state for tool cards / thinking blocks.
    pub folded: std::collections::HashSet<String>,
}

impl ChatTab {
    pub fn start(opts: DriverOptions, title: String) -> anyhow::Result<Self> {
        let cwd = opts.cwd.clone();
        let driver = Driver::spawn(opts)?;
        let history = InputHistory::load(cwd.as_deref());
        Ok(ChatTab {
            title,
            cwd,
            driver,
            entries: Vec::new(),
            streaming_text: String::new(),
            input: String::new(),
            session_id: None,
            model: None,
            cost_usd: 0.0,
            input_tokens: 0,
            output_tokens: 0,
            busy: false,
            error: None,
            needs_attention: false,
            attention_reason: None,
            unseen_turns: 0,
            history,
            folded: Default::default(),
        })
    }

    /// Stable identity for egui panel ids ( survives the session-id arriving
    /// mid-conversation).
    pub fn panel_key(&self) -> String {
        format!(
            "{}-{:?}",
            self.title,
            self.cwd.as_ref().map(|c| c.display().to_string())
        )
    }

    /// Drain driver events into the transcript. Call every frame.
    pub fn poll(&mut self) {
        for ev in self.driver.poll_events() {
            match ev {
                AppEvent::SessionStarted { session_id, raw } => {
                    self.session_id = Some(session_id);
                    if let Some(m) = raw.get("model").and_then(|m| m.as_str()) {
                        self.model = Some(m.to_string());
                        self.title = format!("live · {m}");
                    }
                }
                AppEvent::Entry(e) => {
                    if e.kind == MessageKind::Assistant || e.kind == MessageKind::User {
                        self.streaming_text.clear();
                    }
                    self.entries.push(e);
                }
                AppEvent::Delta { text } => {
                    self.streaming_text.push_str(&text);
                    self.busy = true;
                }
                AppEvent::TurnFinished {
                    cost_usd,
                    input_tokens,
                    output_tokens,
                    ..
                } => {
                    if let Some(c) = cost_usd {
                        self.cost_usd += c;
                    }
                    if let Some(t) = input_tokens {
                        self.input_tokens += t;
                    }
                    if let Some(t) = output_tokens {
                        self.output_tokens += t;
                    }
                    self.streaming_text.clear();
                    self.busy = false;
                    self.needs_attention = true;
                    self.attention_reason = Some("turn finished".into());
                    self.unseen_turns += 1;
                }
                AppEvent::SystemNotice { .. } => {}
                AppEvent::Exited {
                    success,
                    stderr_tail,
                } => {
                    self.busy = false;
                    if !success && !stderr_tail.trim().is_empty() {
                        self.error = Some(stderr_tail);
                        self.needs_attention = true;
                        self.attention_reason = Some("driver exited with an error".into());
                    }
                }
                AppEvent::Error { message } => {
                    self.error = Some(message);
                    self.busy = false;
                    self.needs_attention = true;
                    self.attention_reason = Some("driver error".into());
                }
            }
        }
    }

    pub fn send(&mut self) {
        // Multiline composer: Enter inserts a newline before we intercept
        // it, so trim the buffer (leading/trailing blank lines too).
        let text = std::mem::take(&mut self.input).trim().to_string();
        if text.is_empty() {
            return;
        }
        // Optimistically show the user turn.
        self.entries.push(user_entry(&text));
        self.busy = true;
        self.history.record(&text);
        self.driver.send_user_turn(&text);
    }

    pub fn stop(&mut self) {
        self.driver.stop();
        self.busy = false;
    }
}

/// Build a local user-turn TranscriptEntry for optimistic rendering.
pub fn user_entry(text: &str) -> TranscriptEntry {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    TranscriptEntry {
        kind: MessageKind::User,
        uuid: format!("local-{}", COUNTER.fetch_add(1, Ordering::Relaxed)),
        session_id: String::new(),
        parent_uuid: None,
        timestamp: None,
        cwd: None,
        git_branch: None,
        version: None,
        is_sidechain: false,
        model_or_usertype: Some("external".into()),
        content: Some(TranscriptContent::User(UserContent::Text(text.to_string()))),
        raw: serde_json::Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Driver errors and failed exits mark the chat for attention so its
    /// tab can badge it while the user is elsewhere.
    #[cfg(unix)] // needs a unix shell script stand-in for claude
    #[test]
    fn poll_marks_attention_on_driver_error() {
        let dir = std::env::temp_dir().join(format!("aig-err-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fail.sh");
        std::fs::write(&script, "#!/bin/sh\necho boom >&2\nexit 1\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let opts = DriverOptions {
            claude_path: Some(script),
            ..Default::default()
        };
        let mut chat = ChatTab::start(opts, "err-chat".into()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        chat.poll();
        assert!(chat.error.is_some(), "stand-in did not fail");
        assert!(chat.needs_attention, "driver error did not mark attention");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
