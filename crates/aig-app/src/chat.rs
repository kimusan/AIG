//! Live chat tab: owns a driver handle and an in-memory transcript built
//! from AppEvents (identical model to replayed sessions).

use aig_core::{ContentBlock, MessageKind, TranscriptContent, TranscriptEntry, UserContent};
use aig_ipc::{AppEvent, Driver, DriverHandle, DriverOptions, ImageAttachment, PermissionDecision};

use crate::input_history::InputHistory;

/// A tool call the CLI asked AIG to decide (`can_use_tool` control request).
/// The CLI is blocked until [`ChatTab::resolve_permission`] answers.
#[derive(Debug, Clone)]
pub struct PendingPermission {
    pub request_id: String,
    pub tool_name: String,
    pub input: serde_json::Value,
    /// Suggested permission-rule updates the CLI offers ("always allow
    /// Bash(cmd:*)", …); shown on the card for context.
    pub suggestions: Vec<serde_json::Value>,
}

pub struct ChatTab {
    /// Stable identity across tab-index shifts (tray commands, roadmap
    /// 26). Assigned by the app when the tab is created; never reused.
    pub id: u64,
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
    /// Composer autocomplete (roadmap 10): slash commands + @-mentions.
    pub ac: crate::autocomplete::AcState,
    /// Images staged for the next turn (roadmap 10): base64-encoded,
    /// shown as removable chips until the turn is sent.
    pub attachments: Vec<ImageAttachment>,
    /// Last image-attach failure, shown under the composer until the
    /// next successful action.
    pub attach_error: Option<String>,
    /// MCP servers this live session's init message reported, with
    /// their tool lists (shown in the Preferences MCP tab).
    pub mcp_servers: Vec<aig_ipc::LiveMcpServer>,
    /// Built-in slash commands reported by the CLI in the init message
    /// (`/mcp`, `/compact`, …). Feeds the composer autocomplete; custom
    /// commands from the ecosystem scan take precedence by name.
    pub builtin_commands: Vec<String>,
    /// Persistent fold state for tool cards / thinking blocks.
    pub folded: std::collections::HashSet<String>,
    /// Bookmarked entry uuids (★ gutter toggle), shared with the replay
    /// view via annotations.json (loaded once the session id arrives).
    pub bookmarks: std::collections::HashSet<String>,
    /// Free-form notes draft (the ★ panel's text area).
    pub notes: String,
    /// Annotations as last persisted; None = not loaded yet (no session
    /// id before SessionStarted).
    pub annotations_persisted: Option<crate::annotation_store::Annotations>,
    /// The notes/bookmarks panel above the composer is open.
    pub annotations_open: bool,
    /// Tool call awaiting an allow/deny decision; the CLI blocks until it
    /// is answered.
    pub pending_permission: Option<PendingPermission>,
    /// Detached: keeps running in the background without a tab (roadmap
    /// 26). Monitored from the background strip and the tray; the
    /// transcript keeps growing.
    pub detached: bool,
}

/// Built-in slash commands offered in replayed session views, where no
/// init message exists to report the CLI's actual list. Conservative —
/// core commands only, verified against the claude CLI's init message
/// (2.1.341); the first live chat replaces this with the authoritative
/// CLI-reported list (see `AigState::builtin_commands`).
pub const FALLBACK_BUILTIN_COMMANDS: &[&str] = &[
    "agents",
    "autocompact",
    "clear",
    "color",
    "compact",
    "config",
    "context",
    "doctor",
    "effort",
    "fast",
    "focus",
    "init",
    "insights",
    "mcp",
    "model",
    "output-style",
    "recap",
    "rename",
    "security-review",
    "usage",
];

impl ChatTab {
    pub fn start(opts: DriverOptions, title: String) -> anyhow::Result<Self> {
        let cwd = opts.cwd.clone();
        let driver = Driver::spawn(opts)?;
        let history = InputHistory::load(cwd.as_deref());
        Ok(ChatTab {
            id: 0,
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
            ac: Default::default(),
            attachments: Vec::new(),
            attach_error: None,
            mcp_servers: Vec::new(),
            builtin_commands: Vec::new(),
            folded: Default::default(),
            bookmarks: Default::default(),
            notes: String::new(),
            annotations_persisted: None,
            annotations_open: false,
            pending_permission: None,
            detached: false,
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
                    self.mcp_servers = aig_ipc::events::parse_init_mcp_servers(&raw);
                    self.builtin_commands = raw
                        .get("slash_commands")
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|s| s.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();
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
                AppEvent::PermissionRequest {
                    request_id,
                    tool_name,
                    input,
                    suggestions,
                    ..
                } => {
                    // A prompt while one is already pending shouldn't happen
                    // (the CLI asks one at a time), but never leave a
                    // request unanswered: reject the stale one.
                    if let Some(stale) = self.pending_permission.replace(PendingPermission {
                        request_id,
                        tool_name,
                        input,
                        suggestions,
                    }) {
                        self.driver
                            .send_control_error(&stale.request_id, "superseded by a newer request");
                    }
                    // The CLI is blocked on the answer — as attention-worthy
                    // as a finished turn for a background chat.
                    self.needs_attention = true;
                    self.attention_reason = Some("permission needed".into());
                }
                AppEvent::UnsupportedControlRequest { request_id, .. } => {
                    // hook callbacks, SDK MCP and future subtypes: AIG
                    // advertises none of them, but answer anyway so the CLI
                    // can't hang on the request.
                    self.driver.send_control_error(
                        &request_id,
                        "AIG does not handle this control request",
                    );
                }
                AppEvent::Exited {
                    success,
                    stderr_tail,
                } => {
                    self.busy = false;
                    // The CLI is gone: nothing left to answer.
                    self.pending_permission = None;
                    if !success && !stderr_tail.trim().is_empty() {
                        self.error = Some(stderr_tail);
                        self.needs_attention = true;
                        self.attention_reason = Some("driver exited with an error".into());
                    }
                }
                AppEvent::Error { message } => {
                    self.error = Some(message);
                    self.busy = false;
                    self.pending_permission = None;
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
        let attachments = std::mem::take(&mut self.attachments);
        if text.is_empty() && attachments.is_empty() {
            return;
        }
        self.attach_error = None;
        // Optimistically show the user turn (images render inline).
        self.entries.push(user_entry(&text, &attachments));
        self.busy = true;
        self.history.record(&text);
        if attachments.is_empty() {
            self.driver.send_user_turn(&text);
        } else {
            self.driver.send_user_turn_with_images(&text, &attachments);
        }
    }

    pub fn stop(&mut self) {
        self.driver.stop();
        self.busy = false;
    }

    /// Answer the pending permission request: allow runs the tool with its
    /// original input, deny returns the message to the model as the tool
    /// result. A no-op when nothing is pending (or the driver already
    /// exited — the send just drops).
    pub fn resolve_permission(&mut self, allow: bool) {
        let Some(p) = self.pending_permission.take() else {
            return;
        };
        let decision = if allow {
            PermissionDecision::Allow {
                updated_input: p.input.clone(),
            }
        } else {
            PermissionDecision::Deny {
                message: "User declined".into(),
            }
        };
        self.driver
            .send_permission_response(&p.request_id, &decision);
        // The turn resumes (or ends with the denial); either way the prompt
        // itself is resolved.
        self.attention_reason = None;
    }
}

/// Build a local user-turn TranscriptEntry for optimistic rendering.
/// With attached images (roadmap 10) the content is a block array so
/// they render inline like any other user image.
pub fn user_entry(text: &str, images: &[ImageAttachment]) -> TranscriptEntry {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let content = if images.is_empty() {
        TranscriptContent::User(UserContent::Text(text.to_string()))
    } else {
        let mut blocks: Vec<ContentBlock> = Vec::with_capacity(images.len() + 1);
        if !text.is_empty() {
            blocks.push(ContentBlock::Text(text.to_string()));
        }
        blocks.extend(images.iter().map(|img| ContentBlock::Image {
            media_type: img.media_type.clone(),
            data_b64: img.data_b64.clone(),
        }));
        TranscriptContent::User(UserContent::Blocks(blocks))
    };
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
        content: Some(content),
        raw: serde_json::Value::Null,
    }
}

/// Why an image couldn't be attached (roadmap 10); the UI localizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachError {
    /// Over the 5 MiB API limit.
    TooLarge,
    /// Not one of png/jpeg/gif/webp.
    Unsupported,
    /// The file couldn't be read (the message carries the io error).
    Unreadable(String),
}

/// Load and base64-encode an image for attaching (roadmap 10). Only
/// the types the API accepts are allowed, capped at its 5 MiB limit.
pub fn encode_image(path: &std::path::Path) -> Result<ImageAttachment, AttachError> {
    use base64::Engine as _;
    const MAX_BYTES: u64 = 5 * 1024 * 1024;
    let media_type = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        _ => return Err(AttachError::Unsupported),
    };
    let meta = std::fs::metadata(path).map_err(|e| AttachError::Unreadable(e.to_string()))?;
    if meta.len() > MAX_BYTES {
        return Err(AttachError::TooLarge);
    }
    let bytes = std::fs::read(path).map_err(|e| AttachError::Unreadable(e.to_string()))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    Ok(ImageAttachment {
        media_type: media_type.into(),
        data_b64: base64::engine::general_purpose::STANDARD.encode(bytes),
        name,
    })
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

    /// The init message's slash_commands (the CLI's built-ins, incl.
    /// `/mcp`, `/compact`, …) are captured for the composer autocomplete.
    #[cfg(unix)] // needs a unix shell script stand-in for claude
    #[test]
    fn poll_captures_builtin_slash_commands() {
        let dir = std::env::temp_dir().join(format!("aig-init-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("init.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\n\
             echo '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\",\"model\":\"m\",\
             \"slash_commands\":[\"mcp\",\"compact\",\"custom-one\"],\"mcp_servers\":[]}'\n\
             echo '{\"type\":\"result\",\"subtype\":\"success\",\"total_cost_usd\":0}'\n",
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let opts = DriverOptions {
            claude_path: Some(script),
            ..Default::default()
        };
        let mut chat = ChatTab::start(opts, "init-chat".into()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        chat.poll();
        assert_eq!(chat.session_id.as_deref(), Some("s1"));
        assert_eq!(chat.builtin_commands, vec!["mcp", "compact", "custom-one"]);
        // An init without the field degrades to an empty list.
        assert!(chat.mcp_servers.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// End to end over a stand-in CLI: a `can_use_tool` control request on
    /// stdout becomes a pending permission, Allow writes the
    /// control_response line back to the CLI's stdin, and the CLI resumes
    /// (result arrives, driver exits cleanly).
    #[cfg(unix)] // needs a unix shell script stand-in for claude
    #[test]
    fn permission_card_round_trip() {
        let dir = std::env::temp_dir().join(format!("aig-perm-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&dir).unwrap();
        let answer_file = dir.join("answer.json");
        // Stand-in claude: announce the session, ask for Bash permission,
        // capture whatever AIG writes to stdin, then finish the turn.
        let script = format!(
            "#!/bin/sh\n\
             echo '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"perm-test\",\"model\":\"m\"}}'\n\
             echo '{{\"type\":\"control_request\",\"request_id\":\"r1\",\"request\":{{\"subtype\":\"can_use_tool\",\"tool_name\":\"Bash\",\"input\":{{\"command\":\"rm -rf /important\"}},\"permission_suggestions\":[]}}}}'\n\
             read -r line\n\
             printf '%s' \"$line\" > {answer}\n\
             echo '{{\"type\":\"result\",\"subtype\":\"success\",\"total_cost_usd\":0.0,\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}},\"duration_ms\":1.0}}'\n",
            answer = answer_file.display(),
        );
        let script_path = dir.join("claude-standin.sh");
        std::fs::write(&script_path, script).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let opts = DriverOptions {
            claude_path: Some(script_path),
            ..Default::default()
        };
        let mut chat = ChatTab::start(opts, "perm-chat".into()).unwrap();

        // Wait for the request to arrive, then answer it.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while chat.pending_permission.is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "stand-in never asked for permission"
            );
            chat.poll();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(chat.needs_attention, "a prompt must badge the chat");
        assert_eq!(
            chat.attention_reason.as_deref(),
            Some("permission needed"),
            "the notification reason names the prompt"
        );
        chat.needs_attention = false; // user is looking at it now
        chat.resolve_permission(true);
        assert!(chat.pending_permission.is_none(), "resolved means consumed");

        // The CLI unblocks and finishes its turn (result => unseen_turns).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            chat.poll();
            if chat.unseen_turns > 0 {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "turn never finished after allow"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        // What the CLI saw on stdin: an allow control_response echoing the
        // original input as updatedInput.
        let answer =
            std::fs::read_to_string(&answer_file).expect("stand-in never received a response");
        let v: serde_json::Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(v["type"], "control_response");
        assert_eq!(v["response"]["subtype"], "success");
        assert_eq!(v["response"]["request_id"], "r1");
        assert_eq!(v["response"]["response"]["behavior"], "allow");
        assert_eq!(
            v["response"]["response"]["updatedInput"]["command"],
            "rm -rf /important"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Deny answers carry the message the model sees; resolving with
    /// nothing pending is a no-op.
    #[cfg(unix)] // needs a unix shell script stand-in for claude
    #[test]
    fn permission_deny_round_trip() {
        let dir =
            std::env::temp_dir().join(format!("aig-perm-deny-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&dir).unwrap();
        let answer_file = dir.join("answer.json");
        let script = format!(
            "#!/bin/sh\n\
             echo '{{\"type\":\"control_request\",\"request_id\":\"r2\",\"request\":{{\"subtype\":\"can_use_tool\",\"tool_name\":\"WebFetch\",\"input\":{{\"url\":\"https://x.example\"}}}}}}'\n\
             read -r line\n\
             printf '%s' \"$line\" > {answer}\n\
             echo '{{\"type\":\"result\",\"subtype\":\"success\",\"total_cost_usd\":0.0,\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}},\"duration_ms\":1.0}}'\n",
            answer = answer_file.display(),
        );
        let script_path = dir.join("claude-standin.sh");
        std::fs::write(&script_path, script).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let opts = DriverOptions {
            claude_path: Some(script_path),
            ..Default::default()
        };
        let mut chat = ChatTab::start(opts, "deny-chat".into()).unwrap();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while chat.pending_permission.is_none() {
            assert!(std::time::Instant::now() < deadline, "no prompt arrived");
            chat.poll();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        chat.resolve_permission(false);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !answer_file.exists() {
            assert!(std::time::Instant::now() < deadline, "no answer written");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let answer = std::fs::read_to_string(&answer_file).unwrap();
        let v: serde_json::Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(v["response"]["response"]["behavior"], "deny");
        assert_eq!(v["response"]["response"]["message"], "User declined");

        // No-op resolve: nothing pending, nothing panics.
        chat.resolve_permission(true);
        assert!(chat.pending_permission.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// encode_image: happy path (png), unsupported extension, size cap,
    /// unreadable file.
    #[test]
    fn encode_image_paths_and_limits() {
        let dir = std::env::temp_dir().join(format!("aig-img-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&dir).unwrap();

        let png = dir.join("dot.png");
        std::fs::write(&png, [0x89, 0x50, 0x4E, 0x47]).unwrap();
        let img = encode_image(&png).unwrap();
        assert_eq!(img.media_type, "image/png");
        assert_eq!(img.name, "dot.png");
        assert!(!img.data_b64.is_empty());
        // Round-trips to the original bytes.
        use base64::Engine as _;
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(&img.data_b64)
                .unwrap(),
            vec![0x89, 0x50, 0x4E, 0x47]
        );

        // Extension case-insensitive, jpeg folded.
        let jpg = dir.join("PHOTO.JPG");
        std::fs::write(&jpg, [0xFF, 0xD8]).unwrap();
        assert_eq!(encode_image(&jpg).unwrap().media_type, "image/jpeg");
        let webp = dir.join("a.webp");
        std::fs::write(&webp, [0x0]).unwrap();
        assert_eq!(encode_image(&webp).unwrap().media_type, "image/webp");

        // Unsupported type.
        let txt = dir.join("notes.txt");
        std::fs::write(&txt, b"hi").unwrap();
        assert_eq!(encode_image(&txt), Err(AttachError::Unsupported));
        assert_eq!(
            encode_image(&dir.join("noext")),
            Err(AttachError::Unsupported)
        );

        // Over the 5 MiB API cap.
        let big = dir.join("big.png");
        let too_big = vec![0u8; 5 * 1024 * 1024 + 1];
        std::fs::write(&big, &too_big).unwrap();
        assert_eq!(encode_image(&big), Err(AttachError::TooLarge));
        // Exactly at the cap is fine.
        let max = dir.join("max.png");
        std::fs::write(&max, vec![0u8; 5 * 1024 * 1024]).unwrap();
        assert!(encode_image(&max).is_ok());

        // Unreadable.
        assert!(matches!(
            encode_image(&dir.join("missing.png")),
            Err(AttachError::Unreadable(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// user_entry with staged images produces a block-array user turn
    /// (text first, then the images) that renders inline.
    #[test]
    fn user_entry_with_images_builds_blocks() {
        let e = user_entry("look", &[]);
        assert!(matches!(
            e.content,
            Some(TranscriptContent::User(UserContent::Text(_)))
        ));
        let e = user_entry(
            "look",
            &[ImageAttachment {
                media_type: "image/png".into(),
                data_b64: "aGk=".into(),
                name: "dot.png".into(),
            }],
        );
        let Some(TranscriptContent::User(UserContent::Blocks(bs))) = e.content else {
            panic!("images must produce a block array");
        };
        assert_eq!(bs.len(), 2);
        assert!(matches!(&bs[0], ContentBlock::Text(t) if t == "look"));
        assert!(
            matches!(&bs[1], ContentBlock::Image { media_type, data_b64 }
            if media_type == "image/png" && data_b64 == "aGk=")
        );
        // Images without text: no empty text block.
        let e = user_entry(
            "",
            &[ImageAttachment {
                media_type: "image/png".into(),
                data_b64: "aGk=".into(),
                name: "dot.png".into(),
            }],
        );
        let Some(TranscriptContent::User(UserContent::Blocks(bs))) = e.content else {
            panic!("images must produce a block array");
        };
        assert_eq!(bs.len(), 1);
        assert!(matches!(bs[0], ContentBlock::Image { .. }));
    }

    /// Sending with staged attachments writes a block-array user turn to
    /// the CLI's stdin and shows the images optimistically.
    #[cfg(unix)] // needs a unix shell script stand-in for claude
    #[test]
    fn send_with_images_writes_block_array() {
        let dir =
            std::env::temp_dir().join(format!("aig-imgsend-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&dir).unwrap();
        let capture = dir.join("turn.json");
        let script = format!(
            "#!/bin/sh\n\
             echo '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"img-test\",\"model\":\"m\"}}'\n\
             read -r line\n\
             printf '%s' \"$line\" > {capture}\n\
             echo '{{\"type\":\"result\",\"subtype\":\"success\",\"total_cost_usd\":0.0,\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}},\"duration_ms\":1.0}}'\n",
            capture = capture.display(),
        );
        let script_path = dir.join("claude-standin.sh");
        std::fs::write(&script_path, script).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let opts = DriverOptions {
            claude_path: Some(script_path),
            ..Default::default()
        };
        let mut chat = ChatTab::start(opts, "img-chat".into()).unwrap();
        chat.input = "look at this".into();
        chat.attachments.push(ImageAttachment {
            media_type: "image/png".into(),
            data_b64: "aGk=".into(),
            name: "dot.png".into(),
        });
        chat.send();
        assert!(chat.busy);
        assert!(chat.attachments.is_empty(), "staged images are consumed");
        // Optimistic entry: block array with text + image.
        let last = chat.entries.last().expect("optimistic user entry");
        assert!(matches!(
            last.content,
            Some(TranscriptContent::User(UserContent::Blocks(_)))
        ));

        // The CLI saw a block-array turn on stdin.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let v = loop {
            if let Ok(text) = std::fs::read_to_string(&capture) {
                if !text.is_empty() {
                    break serde_json::from_str::<serde_json::Value>(&text).unwrap();
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "stand-in never received the turn"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(v["type"], "user");
        let content = &v["message"]["content"];
        assert!(content.is_array());
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[0]["text"], "look at this");
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["source"]["media_type"], "image/png");
        assert_eq!(content[1]["source"]["data"], "aGk=");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The session-view fallback list is well-formed: bare command
    /// names (no slash, no description payload), unique, and containing
    /// the ones users actually reach for.
    #[test]
    fn fallback_builtin_commands_are_well_formed() {
        for name in FALLBACK_BUILTIN_COMMANDS {
            assert!(!name.is_empty(), "empty command name");
            assert!(
                !name.contains('/'),
                "names are bare, not /-prefixed: {name}"
            );
        }
        let mut sorted = FALLBACK_BUILTIN_COMMANDS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            sorted.len(),
            FALLBACK_BUILTIN_COMMANDS.len(),
            "duplicate names in the fallback list"
        );
        for expected in ["mcp", "compact", "model", "clear"] {
            assert!(
                FALLBACK_BUILTIN_COMMANDS.contains(&expected),
                "/{expected} missing from the fallback list"
            );
        }
    }
}
