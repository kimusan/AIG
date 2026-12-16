//! Shared UI state: loaded index, selected session, fold states, prefs.

use std::path::PathBuf;

use aig_core::{
    ClaudePaths, ConfigSnapshot, Ecosystem, ProjectInfo, SessionIndex, SessionSummary,
    TranscriptEntry,
};
use aig_render::ThemePreference;

use crate::chat::ChatTab;

/// Live-chat state for an open opencode session (§15). opencode's
/// runtime is the background service, not a process AIG spawns: a
/// "chat" is just a session view plus a prompt pipe plus a poll loop.
#[derive(Default)]
pub struct OcLive {
    /// A turn is (probably) running — the update loop polls for
    /// updates while this is set.
    pub busy: bool,
    /// The session's `time.updated` at the last poll; message fetches
    /// are skipped while it hasn't moved.
    pub updated: i64,
    /// A poll is in flight (never stack two for one session).
    pub polling: bool,
    /// Last poll instant; busy sessions poll at most every 800 ms.
    pub last_poll: Option<std::time::Instant>,
    /// When the last prompt was sent (grace window: the service flips
    /// its busy flag slightly after the POST returns, so an immediate
    /// "not busy" poll must not stop the loop early).
    pub sent_at: Option<std::time::Instant>,
    /// The composer delivered a prompt; the update loop posts it.
    pub prompt: Option<String>,
    /// The user hit Interrupt.
    pub interrupt: bool,
    /// The user hit Compact (§15.4 step 4); the update loop posts it.
    pub compact: bool,
    /// The composer delivered a slash command (§15.4 step 4):
    /// (name, argument text); the update loop posts it to the
    /// service's command endpoint.
    pub command: Option<(String, String)>,
    /// Last send/poll failure, shown under the composer.
    pub error: Option<String>,
    /// The permission request currently blocking this session, if any.
    pub permission: Option<OcPermCard>,
    /// The user answered the pending request; the update loop posts it.
    pub permission_reply: Option<(String, OcDecision)>,
    /// A pending form (a question the agent asked) blocking this
    /// session, if any — polled only while busy, like permissions.
    pub form: Option<OcFormCard>,
    /// The user submitted the form; the update loop posts it.
    pub form_reply: Option<(String, serde_json::Value)>,
    /// The user dismissed the form; the update loop cancels it.
    pub form_cancel: Option<String>,
    /// Token usage for the context meter (§15.4 step 4), refreshed by
    /// every poll that fetched messages.
    pub usage: Option<OcUsage>,
    /// The session's context window, from the ecosystem
    /// catalogue; None when the model (or its limit) is unknown — the
    /// meter degrades to a plain token count.
    pub ctx_limit: Option<u64>,
    /// The initial transcript load was requested (set at open); the
    /// update loop consumes it and spawns the fetch.
    pub load_pending: bool,
    /// The initial transcript load is in flight — the view shows a
    /// spinner and the poll loop stands down until it lands.
    pub loading: bool,
    /// Windowed transcript (big sessions open with only the newest
    /// messages): the cursor for the next-older page, from the load.
    /// `None` = everything is loaded.
    pub older_cursor: Option<String>,
    /// An older page is in flight (the "load older" sentinel at the
    /// transcript top triggered it).
    pub older_loading: bool,
    /// Consecutive busy polls that saw no transcript movement and no
    /// blocking card. The service can report busy *forever* after an
    /// errored turn (the idle timestamp never flips back), and each
    /// poll spawns CLI subprocesses — past [`STAGNANT_SLOW`] of these
    /// the loop backs off to a heartbeat (and the polls themselves go
    /// probe-only, see [`crate::opencode_ui::poll_scope`]); past
    /// [`STAGNANT_DEEP`] it drops to a deep heartbeat so a stuck flag
    /// can't spin spawns (and repaints) at any visible cadence.
    pub stagnant: u32,
}

/// Polls without movement before the poll loop backs off to its
/// heartbeat cadence.
pub const STAGNANT_SLOW: u32 = 5;

/// Slow-heartbeat polls without movement before the loop drops to its
/// deep cadence: a busy flag this stuck is almost certainly the
/// never-clears-after-an-error case, and on Windows each poll is a
/// full CLI process boot. (5 × 800 ms + 10 × 5 s ≈ one minute.)
pub const STAGNANT_DEEP: u32 = 15;

impl OcLive {
    /// The poll cadence for the current stagnation: turn speed while a
    /// turn plausibly runs, then a slow heartbeat once the busy flag
    /// looks stuck, then a deep heartbeat once it has been stuck for
    /// minutes (a long tool still gets picked up within seconds of
    /// the turn moving again; a send resets stagnation, restoring
    /// turn speed immediately).
    pub fn poll_delay(stagnant: u32) -> std::time::Duration {
        if stagnant >= STAGNANT_DEEP {
            std::time::Duration::from_secs(20)
        } else if stagnant >= STAGNANT_SLOW {
            std::time::Duration::from_secs(5)
        } else {
            std::time::Duration::from_millis(800)
        }
    }

    /// How often an IDLE open session checks whether a turn started
    /// elsewhere (another client, the CLI): the poll loop only tracks
    /// running turns, so without this the view would sleep forever
    /// once idle — the user would never see a session go live again.
    /// One session_info spawn per open session per interval (on
    /// Windows every spawn is a fresh process, so this stays slow).
    pub fn idle_heartbeat() -> std::time::Duration {
        std::time::Duration::from_secs(30)
    }

    /// Stagnation tracking for one landed poll: busy with no transcript
    /// movement and nothing blocking the turn counts up; anything else
    /// (movement, a permission/form card, an idle service, a send still
    /// inside its grace window) resets — a fresh send must always
    /// restore turn-speed polling.
    pub fn track_stagnation(&mut self, busy: bool, moved: bool, blocked: bool, can_clear: bool) {
        if !can_clear {
            self.stagnant = 0;
        } else if busy && !moved && !blocked {
            self.stagnant = self.stagnant.saturating_add(1);
        } else {
            self.stagnant = 0;
        }
    }
}

/// What the context meter shows (§15.4 step 4): the prompt the model
/// actually saw in the last completed turn — the latest assistant
/// message's usage, where input + cache-read is the full context —
/// plus that message's output and the session's cost.
#[derive(Debug, Clone, Copy, Default)]
pub struct OcUsage {
    /// input + cache_read of the latest assistant message.
    pub context: u64,
    pub output: u64,
    pub cost_usd: f64,
}

/// Extract the meter's usage from a session's messages (newest last):
/// the last assistant message carrying tokens wins; the session-level
/// cost is preferred over the message's own. None when no assistant
/// message reports usage yet.
pub fn oc_usage_of(msgs: &[aig_opencode::OcMessage], session_cost: Option<f64>) -> Option<OcUsage> {
    let m = msgs
        .iter()
        .rev()
        .find(|m| m.kind == "assistant" && m.tokens.is_some())?;
    let tk = m.tokens.as_ref()?;
    let read = tk.cache.as_ref().and_then(|c| c.read).unwrap_or(0);
    Some(OcUsage {
        context: tk.input.unwrap_or(0) + read,
        output: tk.output.unwrap_or(0),
        cost_usd: session_cost.or(m.cost).unwrap_or(0.0),
    })
}

/// A permission card's content (from `GET /api/permission/request`).
#[derive(Debug, Clone)]
pub struct OcPermCard {
    pub id: String,
    pub action: Option<String>,
    pub resources: Vec<String>,
    pub message: Option<String>,
}

/// One field's draft answer on a pending form card: the chosen option
/// indices (one for single choice, many for multiselect) plus free
/// text — the question tool's automatic "type your own answer"
/// channel, which every question field allows.
#[derive(Debug, Clone, Default)]
pub struct OcFieldDraft {
    pub selected: Vec<usize>,
    pub custom: String,
}

/// A pending form card ([`aig_opencode::forms`]): the form plus the
/// user's draft answers. The draft lives in the state — not in egui —
/// so it survives frames, and a poll delivering the same form id keeps
/// it (only a new id resets the drafts).
pub struct OcFormCard {
    pub id: String,
    pub fields: Vec<aig_opencode::OcFormField>,
    /// Draft answers, parallel to `fields`.
    pub draft: Vec<OcFieldDraft>,
}

impl OcFormCard {
    pub fn new(form: aig_opencode::OcForm) -> Self {
        let n = form.fields.len();
        Self {
            id: form.id,
            fields: form.fields,
            draft: vec![OcFieldDraft::default(); n],
        }
    }

    /// Merge a poll's form delivery into the live card: the poll
    /// re-delivers the pending form every cycle, so the same id keeps
    /// the card (replacing it would wipe the user's typed answer
    /// mid-typing), a new id starts fresh, and None clears it.
    pub fn merge(existing: Option<OcFormCard>, fresh: Option<OcFormCard>) -> Option<OcFormCard> {
        match (existing, fresh) {
            (Some(existing), Some(new)) if existing.id == new.id => Some(existing),
            (_, fresh) => fresh,
        }
    }

    /// The reply payload (`POST …/form/{id}/reply`): field key →
    /// value. Free text answers a string field outright; a multiselect
    /// appends it to the selected options. Number/integer/boolean
    /// fields (never produced by the question tool) parse their free
    /// text. Unanswered fields are omitted.
    pub fn answer(&self) -> serde_json::Value {
        let mut answer = serde_json::Map::new();
        for (field, draft) in self.fields.iter().zip(self.draft.iter()) {
            if field.kind == "external" {
                continue;
            }
            let text = draft.custom.trim();
            let selected: Vec<&str> = draft
                .selected
                .iter()
                .filter_map(|&i| field.options.get(i).map(|o| o.value.as_str()))
                .collect();
            let value = match field.kind.as_str() {
                "multiselect" => {
                    let mut items: Vec<serde_json::Value> =
                        selected.into_iter().map(Into::into).collect();
                    if !text.is_empty() {
                        items.push(text.into());
                    }
                    serde_json::Value::Array(items)
                }
                "boolean" => serde_json::Value::Bool(text == "true"),
                "number" => match text.parse::<f64>() {
                    Ok(n) => serde_json::Value::from(n),
                    Err(_) => continue,
                },
                "integer" => match text.parse::<i64>() {
                    Ok(n) => serde_json::Value::from(n),
                    Err(_) => continue,
                },
                _ => {
                    if !text.is_empty() {
                        text.into()
                    } else {
                        match selected.first() {
                            Some(v) => (*v).into(),
                            None => continue,
                        }
                    }
                }
            };
            answer.insert(field.key.clone(), value);
        }
        serde_json::Value::Object(answer)
    }

    /// Submit is enabled once every rendered field carries an answer
    /// (a selection or typed text) — the card stays answerable, the
    /// Dismiss button is the escape hatch.
    pub fn complete(&self) -> bool {
        self.fields
            .iter()
            .zip(self.draft.iter())
            .filter(|(f, _)| f.kind != "external")
            .all(|(f, d)| {
                !d.selected.is_empty() || !d.custom.trim().is_empty() || f.kind == "boolean"
                // booleans answer "false" by design
            })
    }
}

/// The opencode ecosystem catalogues (§15 step 3): everything the
/// opencode section of Preferences shows, gathered by one background
/// scan. "Could not start `opencode`" (nothing installed/running) is
/// indistinguishable from empty catalogues by design — the tabs just
/// render their empty states.
#[derive(Default)]
pub struct OcEcosystem {
    pub agents: Vec<aig_opencode::OcAgent>,
    pub models: Vec<aig_opencode::OcModelInfo>,
    /// The model a new turn would use (`GET /api/model/default`);
    /// None when the endpoint failed or the payload was malformed —
    /// the tab just skips the "default" card.
    pub default_model: Option<aig_opencode::OcModelInfo>,
    pub commands: Vec<aig_opencode::OcCommand>,
    pub mcp: Vec<aig_opencode::OcMcpServer>,
    pub plugins: Vec<aig_opencode::OcPlugin>,
    pub config: Vec<aig_opencode::OcConfigLayer>,
}

/// The user's answer to a permission card; "always" also saves the
/// rules the service suggested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcDecision {
    Once,
    Always,
    Reject,
}

impl OcDecision {
    /// The API's decision string.
    pub fn api(self) -> &'static str {
        match self {
            OcDecision::Once => "once",
            OcDecision::Always => "always",
            OcDecision::Reject => "reject",
        }
    }
}

/// One terminal-panel block: (owning entry uuid, command, result with
/// its error flag if it landed yet).
pub type TerminalPair = (String, String, Option<(String, bool)>);

/// Terminal panel content cache (per open session): the command/result
/// pairs extracted from the transcript, with JSON wrappers already
/// unwrapped. Computed off the UI thread — extracting means cloning
/// every command and parsing every result, far too heavy for a frame.
pub struct TerminalCache {
    /// Transcript version the pairs were computed from; `u64::MAX`
    /// means "never computed" (a fresh view must extract before it can
    /// show anything).
    pub version: u64,
    pub pairs: Vec<TerminalPair>,
    /// Transcript version currently being extracted in the background;
    /// Some while the panel shows its loading spinner.
    pub pending: Option<u64>,
}

impl Default for TerminalCache {
    fn default() -> Self {
        Self {
            version: u64::MAX,
            pairs: Vec::new(),
            pending: None,
        }
    }
}

/// Which session/view the central panel shows.
#[derive(Default)]
pub struct OpenSession {
    pub summary: aig_core::SessionSummary,
    pub entries: Vec<TranscriptEntry>,
    /// Live-chat state for opencode sessions (the service is the
    /// runtime: prompts go through the API, progress arrives by
    /// polling). None for claude sessions.
    pub oc: Option<OcLive>,
    /// Fold ids the user opened (collapsibles default to folded; ids are
    /// `"{entry_uuid}:{block_index}"` or meta-note ids).
    pub folded: std::collections::HashSet<String>,
    /// The `folded` set as last persisted; divergence means the user
    /// toggled something and it needs saving.
    pub folded_persisted: std::collections::HashSet<String>,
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
    /// Terminal panel (right side): commands and their results in a
    /// monospace, terminal-style view. Toggled from the session
    /// toolbar; per-view state like `annotations_open`.
    pub terminal_open: bool,
    /// Bumped whenever `entries` is replaced (initial load, tail
    /// merge, full reload, attach refresh) — drives the terminal
    /// panel's background re-extraction.
    pub transcript_version: u64,
    /// Terminal panel content, extracted off the UI thread (see
    /// [`TerminalCache`]).
    pub terminal_cache: TerminalCache,
    /// Entry uuid to highlight (from a search hit); cleared with Escape.
    pub highlight: Option<String>,
    /// Scroll the highlighted entry into view on the next frame (once per
    /// jump — the highlight itself stays until dismissed).
    pub jump_pending: bool,
    /// Scroll this entry into view on the next frame WITHOUT the
    /// highlight — used to hold the user's position when older
    /// messages are prepended (the windowed transcript grows upward,
    /// which shifts everything down).
    pub scroll_to_uuid: Option<String>,
    /// Cursor into the tool-call landmarks for sticky tool navigation
    /// (↑/↓ tool); None = before the first tool call.
    pub tool_cursor: Option<usize>,
    /// Up/Down prompt recall for the composer (CLI per-project history +
    /// prompts sent through it).
    pub history: crate::input_history::InputHistory,
    /// Draft text in the session composer.
    pub composer_input: String,
    /// Composer autocomplete (roadmap 10): slash commands + @-mentions.
    pub ac: crate::autocomplete::AcState,
    /// Images staged in the composer (roadmap 10): carried into the
    /// live chat when the session is resumed.
    pub attachments: Vec<aig_ipc::ImageAttachment>,
    /// Last image-attach failure, shown under the composer.
    pub attach_error: Option<String>,
    /// Set when the user sends from the session composer; the app layer
    /// resumes the session live and delivers the text.
    pub resume_request: Option<String>,
    /// The ☰ menu's Delete was clicked; the app layer opens the
    /// confirmation dialog.
    pub delete_requested: bool,
    /// Bookmarked entry uuids (★ gutter toggle on messages), persisted
    /// per session in annotations.json.
    pub bookmarks: std::collections::HashSet<String>,
    /// Free-form notes draft for this session (the ★ panel's text area).
    pub notes: String,
    /// Annotations as last persisted; divergence means a save is due.
    pub annotations_persisted: crate::annotation_store::Annotations,
    /// The notes/bookmarks panel below the toolbar is open.
    pub annotations_open: bool,
}

impl OpenSession {
    /// Entry uuids carrying tool calls or tool results — the landmarks
    /// sticky tool navigation jumps between.
    fn tool_landmark_uuids(&self) -> Vec<String> {
        use aig_core::{ContentBlock, TranscriptContent, UserContent};
        let has_tool = |blocks: &Vec<ContentBlock>| {
            blocks.iter().any(|b| {
                matches!(
                    b,
                    ContentBlock::ToolUse { .. } | ContentBlock::ToolResult { .. }
                )
            })
        };
        self.entries
            .iter()
            .filter(|e| match &e.content {
                Some(TranscriptContent::Assistant(blocks)) => has_tool(blocks),
                Some(TranscriptContent::User(UserContent::Blocks(blocks))) => has_tool(blocks),
                _ => false,
            })
            .map(|e| e.uuid.clone())
            .collect()
    }

    /// Jump to the next (`forward`) or previous tool-call entry: moves the
    /// tool cursor, highlights the target, queues the scroll and opens the
    /// target's collapsible blocks (they default to folded, and landing on
    /// an invisible card would defeat the jump). Stepping back before the
    /// first landmark just clears the highlight.
    pub fn jump_to_tool(&mut self, forward: bool) {
        let landmarks = self.tool_landmark_uuids();
        if landmarks.is_empty() {
            return;
        }
        let next = match (self.tool_cursor, forward) {
            (None, true) => Some(0),
            (Some(i), true) => Some((i + 1).min(landmarks.len() - 1)),
            (Some(i), false) => i.checked_sub(1),
            (None, false) => None,
        };
        self.tool_cursor = next;
        match next {
            Some(i) => {
                let uuid = landmarks[i].clone();
                if let Some(e) = self.entries.iter().find(|e| e.uuid == uuid) {
                    self.folded.extend(crate::chat_ui::entry_foldable_ids(e));
                }
                self.highlight = Some(uuid);
                self.jump_pending = true;
            }
            None => self.highlight = None,
        }
    }

    /// Fold/unfold every collapsible block. Collapsibles default to folded
    /// (claude-cli convention); the set stores the blocks the user opened,
    /// so folding all clears it and unfolding all marks every foldable id
    /// as opened.
    pub fn fold_all(&mut self, folded: bool, ids: impl Iterator<Item = String>) {
        self.folded.clear();
        if !folded {
            self.folded.extend(ids);
        }
    }
}

/// One search result: where the hit is, and the text around it.
#[derive(Debug, Clone)]
pub struct SearchHit {
    pub session: aig_core::SessionSummary,
    /// "user" | "assistant" | "tool"
    pub role: String,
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

/// Draft state for the Hooks tab: statusline preview output (last run).
#[derive(Default)]
pub struct HooksUi {
    pub preview: Option<String>,
    pub preview_error: Option<String>,
}

/// Result of the Models tab's one-line `claude -p` ping (§8), produced
/// on a background thread and displayed next to the effective model.
#[derive(Debug, Clone)]
pub enum PingOutcome {
    Ok { reply: String, secs: f32 },
    Err(String),
}

/// Live connection status for one MCP server, parsed from
/// `claude mcp list` output (§8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpStatus {
    Connected,
    /// Detail after the ✗ marker (CLI text, e.g. "Failed to connect").
    Failed(String),
    /// ⏸ Pending approval (`.mcp.json` server not approved yet).
    PendingApproval,
    /// Listed but not health-checked (untrusted folder / disabled).
    NotChecked,
}

/// What a finished `claude mcp list` run produced.
#[derive(Debug, Default)]
pub struct McpCheckResult {
    pub statuses: std::collections::BTreeMap<String, McpStatus>,
    /// Set when the CLI is missing or the command itself failed.
    pub error: Option<String>,
}

/// Draft state for the Models tab.
#[derive(Default)]
pub struct ModelsUi {
    /// "Test" clicked; `run()` spawns the background thread.
    pub ping_pending: bool,
    /// A ping is in flight on the background thread.
    pub ping_running: bool,
    /// Last finished ping, kept until the next one starts.
    pub ping_result: Option<PingOutcome>,
}

/// Draft state for the MCP tab (§8 live connection status).
#[derive(Default)]
pub struct McpUi {
    /// "Check connections" clicked; `run()` spawns the background thread.
    pub check_pending: bool,
    /// `claude mcp list` is running on the background thread.
    pub check_running: bool,
    /// Server name → latest known status.
    pub statuses: std::collections::BTreeMap<String, McpStatus>,
    /// Last check-level failure (CLI missing / command failed).
    pub error: Option<String>,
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

/// One custom theme file (§9): the parsed theme plus provenance for the
/// hot-reload scan.
#[derive(Debug, Clone)]
pub struct CustomTheme {
    /// Display name (the file's `name` key, falling back to the file
    /// stem); also the selection key in the config.
    pub name: String,
    pub file: std::path::PathBuf,
    pub mtime: Option<std::time::SystemTime>,
    pub theme: aig_render::Theme,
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
    /// Custom themes (§9): `themes/*.toml` in AIG's config dir,
    /// rescanned on a slow cadence so edits hot-reload.
    pub custom_themes: Vec<CustomTheme>,
    /// Selected custom theme by name; None = the builtin `theme_pref`.
    /// Cleared by the scan when the file disappears.
    pub selected_custom_theme: Option<String>,
    pub show_prefs: bool,
    /// Preferences top-level section (§15 step 3): 0=General,
    /// 1=Claude, 2=opencode, 3=Theme, 4=About (EN.prefs_sections order).
    pub prefs_section: usize,
    /// The subtab within the current section (Claude → prefs_tabs,
    /// opencode → oc_tabs); reset when the section changes.
    pub prefs_tab: usize,
    /// Session pending the delete-confirmation dialog (sidebar
    /// right-click / session menu → "Delete session…").
    pub delete_confirm: Option<aig_core::SessionSummary>,
    /// Transient one-line messages (errors, confirmations) for the top bar.
    pub status: String,
    /// Session index size ("N sessions across M projects") — shown at the
    /// bottom of the sidebar, refreshed with the index.
    pub index_status: String,
    /// opencode backend (§15): project-grouped sessions from the
    /// opencode service, listed by the background scan and rendered in
    /// the same sidebar below the claude projects.
    pub opencode_projects: Vec<ProjectInfo>,
    /// Why the last opencode scan failed (None = fine, or opencode
    /// simply not installed/running — that case is silent).
    pub opencode_error: Option<String>,
    /// An opencode session scan is in flight. The first scan of a
    /// fresh start can take many seconds (service boot + CLI spawns),
    /// so the sidebar shows a spinner note meanwhile — an empty
    /// section must read "looking", not "nothing here".
    pub oc_scan_running: bool,
    /// An opencode session creation is in flight (the New Chat
    /// dialog's Start, or a fork). On Windows the create is several
    /// CLI process boots, so the dialog stays open with a spinner on
    /// Start instead of closing into silence.
    pub oc_creating: bool,
    /// Why the last opencode session creation failed (raw form; the
    /// dialog renders it through oc_error). Shown in the New Chat
    /// dialog so the retry lives next to the failure.
    pub oc_create_error: Option<String>,
    /// The update loop needs to spawn the background opencode scan
    /// (set by every refresh; the app layer owns the egui Context).
    pub opencode_scan_pending: bool,
    /// When the last opencode scan landed. The sidebar list goes
    /// stale without a periodic refresh: sessions created elsewhere
    /// (the CLI, the desktop app) never appear, and the live/idle
    /// badges of closed sessions never update. A slow cadence — each
    /// scan is a few CLI spawns, and on Windows every spawn is a
    /// fresh process.
    pub opencode_scan_last: Option<std::time::Instant>,
    /// opencode ecosystem catalogues (§15 step 3) for the opencode
    /// section of Preferences, fetched in one background scan.
    pub oc_eco: OcEcosystem,
    /// Why the last ecosystem fetch failed (None = fine, or opencode
    /// not installed/running — that case renders as empty tabs).
    pub oc_eco_error: Option<String>,
    /// The opencode section is being viewed; the update loop spawns the
    /// fetch (it owns the egui Context). Armed by the section while its
    /// data is stale, but only when no fetch is already in flight —
    /// without the [`Self::oc_eco_running`] guard the section re-arms
    /// this every frame (the loop repaints at ≥5 fps) and dozens of
    /// concurrent fetches hammer the CLI, whose slowest (timed-out)
    /// result lands last and wipes out the good ones.
    pub oc_eco_pending: bool,
    /// An ecosystem fetch is in flight; suppresses re-arming until its
    /// result is taken by the update loop.
    pub oc_eco_running: bool,
    /// When the ecosystem catalogues were last applied; the section
    /// refetches when this is older than 10 s.
    pub oc_eco_last: Option<std::time::Instant>,
    pub claude_version: Option<String>,
    pub claude_found: bool,
    /// Whether the `opencode` CLI binary can be spawned (the session
    /// scan's error classifies this). Drives the New Chat dialog: with
    /// both backends installed it asks which one to start on; with one,
    /// that one is used without asking.
    pub opencode_found: bool,
    /// The CLI's built-in slash commands (`/mcp`, `/compact`, …) —
    /// CLI-wide, not per-session. Captured from the first live chat's
    /// init message; until then, session-view autocomplete falls back
    /// to [`crate::chat::FALLBACK_BUILTIN_COMMANDS`].
    pub builtin_commands: Vec<String>,
    /// The project directory the last config + ecosystem scan ran
    /// against; divergence from [`AigState::active_project_path`] (the
    /// user opened a session elsewhere) triggers a rescan — local-scope
    /// MCP servers live in `~/.claude.json` keyed by project dir.
    pub eco_project: Option<std::path::PathBuf>,
    /// Opt-in update check on startup (roadmap 31); persisted in
    /// AppConfig as `checkUpdates`.
    pub check_updates: bool,
    /// Which backend the New Chat dialog's single Start button uses.
    /// Only meaningful when both backends are installed (the choice row
    /// is hidden otherwise); auto-set to the sole available backend.
    pub new_chat_backend: aig_core::Backend,
    /// Optional endpoint advertising AIG's own latest release; empty =
    /// the AIG half of the check stays off.
    pub update_url: String,
    /// Latest finished update check; shown in the About tab.
    pub update_report: Option<crate::update::UpdateReport>,
    /// A check was requested (startup pref or "Check now") and needs
    /// spawning by the UI loop.
    pub update_check_pending: bool,
    /// A check is in flight on the background thread.
    pub update_check_running: bool,
    /// Sidebar mode: project-grouped session list vs. search results.
    pub search_mode: bool,
    pub search_query: String,
    pub search_results: Vec<SearchHit>,
    /// Tantivy index over all indexed sessions; built and maintained by
    /// the background [`crate::search_worker::SearchWorker`] (transcript
    /// parsing never touches the UI thread).
    pub search_worker: Option<crate::search_worker::SearchWorker>,
    /// A search is in flight (requested, reply not applied yet).
    pub search_pending: bool,
    /// (sessions, documents) of the search index, known once asked.
    pub search_stats: Option<(usize, usize)>,
    /// A full index rebuild is in flight (About tab); cleared by the
    /// worker's Stats reply that follows the Rebuild.
    pub search_rebuilding: bool,
    /// Search filters (None = no filter).
    pub search_filter_project: Option<String>,
    pub search_filter_role: Option<String>,
    pub search_filter_model: Option<String>,
    /// Index into the sidebar's date-preset list (see
    /// [`crate::i18n::Strings::date_presets`]).
    pub search_date_preset: usize,
    /// Active user-settings editor, if the Settings tab is editing.
    pub settings_editor: Option<SettingsEditor>,
    /// Draft state for the Models tab (§8 ping test).
    pub models_ui: ModelsUi,
    /// Draft state for the MCP tab (§8 live status).
    pub mcp_ui: McpUi,
    /// Draft state for the Permissions tab.
    pub permissions_ui: PermissionsUi,
    /// Draft state for the Hooks tab (statusline preview).
    pub hooks_ui: HooksUi,
    /// Split-compare view: indices into `open_sessions` shown side by side.
    pub split: Option<(usize, usize)>,
    /// Per-session fold-state persistence (`folds.json` in the config dir).
    pub fold_store: crate::fold_store::FoldStore,
    /// Per-session bookmarks and notes (`annotations.json` in the config
    /// dir) — same persistence pattern as the fold store.
    pub annotation_store: crate::annotation_store::AnnotationStore,
    /// Per-session UI flags (`flags.json` in the config dir) — currently
    /// the terminal panel's open state; same persistence pattern as the
    /// fold store.
    pub terminal_store: crate::flag_store::FlagStore,
    /// OS desktop notifications on attention while unfocused (opt-in,
    /// persisted in AppConfig).
    pub notify_on_attention: bool,
    /// Which optional message categories (system notes, thinking, tool
    /// results, tool commands) are hidden from transcripts. Persisted in
    /// AppConfig; edited in Preferences → General.
    pub message_filter: crate::chat_ui::MessageFilter,
    /// Attention events raised this frame ((title, reason) pairs): watched
    /// sessions that grew while out of view. The app layer drains this to
    /// fire desktop notifications; in-app badges are handled separately.
    pub attention_events: Vec<(String, String)>,
    /// The multi-project dashboard is showing in the central area (it is
    /// just another central view; opening any session or chat closes it).
    pub dashboard_open: bool,
    /// A live chat the user is closing while it still runs: the close
    /// confirmation modal ("detach / stop / cancel") is open for it.
    /// Index into `chats`.
    pub close_confirm: Option<usize>,
    /// Next stable chat id (`ChatTab::id`); counts up monotonically.
    pub next_chat_id: u64,
    /// System tray availability for the Preferences row; refreshed each
    /// frame by the app layer (tests never start a tray, so it stays
    /// `Starting` there).
    pub tray_status: crate::tray::TrayStatus,
    /// Keep running in the tray after the window closes (persisted in
    /// AppConfig as `closeToTray`; only takes effect with an active
    /// tray backend).
    pub close_to_tray: bool,
    /// UI text scale mirror (roadmap 30): the live `ctx.zoom_factor()` is
    /// adopted here each frame, and Preferences/shortcuts set this to
    /// apply. Persisted in AppConfig as `zoom`.
    pub zoom: f32,
    /// UI language (roadmap 30): English or Korean; persisted in
    /// AppConfig as `lang`, defaulting to the system locale.
    pub lang: crate::i18n::Lang,
}

impl AigState {
    /// The strings table for the current language — every UI surface
    /// goes through this, so switching languages in Preferences
    /// relabels the whole app the next frame.
    pub fn t(&self) -> &'static crate::i18n::Strings {
        self.lang.strings()
    }

    /// The directory AIG watches for custom theme files (§9):
    /// `<user config dir>/themes`. Created on demand by the caller.
    pub fn themes_dir() -> Option<std::path::PathBuf> {
        crate::app_config::AppConfig::config_dir().map(|d| d.join("themes"))
    }

    /// (Re)scan the themes dir: parse every `*.toml`, remember mtimes,
    /// drop a selection whose file vanished. Lenient by design — a
    /// broken file is skipped rather than failing the whole scan.
    pub fn scan_custom_themes(&mut self) {
        let Some(dir) = Self::themes_dir() else {
            return;
        };
        self.custom_themes = Self::scan_dir(&dir);
        if let Some(sel) = &self.selected_custom_theme {
            if !self.custom_themes.iter().any(|c| &c.name == sel) {
                self.selected_custom_theme = None;
            }
        }
    }

    /// Pure core of [`Self::scan_custom_themes`] (tests pass a temp
    /// dir): parse `*.toml` files sorted by display name.
    pub fn scan_dir(dir: &std::path::Path) -> Vec<CustomTheme> {
        let mut scanned: Vec<CustomTheme> = Vec::new();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return scanned;
        };
        for e in entries.flatten() {
            let path = e.path();
            if path.extension().and_then(|x| x.to_str()) != Some("toml") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            let theme = aig_render::Theme::from_toml(&text, &stem);
            scanned.push(CustomTheme {
                name: theme.name.clone(),
                mtime,
                theme,
                file: path,
            });
        }
        scanned.sort_by(|a, b| a.name.cmp(&b.name));
        scanned
    }

    /// The theme to paint with: the selected custom theme if it still
    /// exists, else the builtin preference.
    pub fn selected_theme(&self) -> aig_render::Theme {
        if let Some(name) = &self.selected_custom_theme {
            if let Some(c) = self.custom_themes.iter().find(|c| &c.name == name) {
                return c.theme.clone();
            }
        }
        self.theme_pref.theme()
    }

    /// True when the themes dir differs from the known entries (a
    /// file's mtime moved, or the set of files changed). Cheap:
    /// metadata only, no parsing — the run loop calls this at most
    /// every 2s for the §9 hot reload.
    pub fn themes_dir_changed(&self) -> bool {
        let Some(dir) = Self::themes_dir() else {
            return false;
        };
        Self::dir_changed(&dir, &self.custom_themes)
    }

    /// Pure core of [`Self::themes_dir_changed`].
    pub fn dir_changed(dir: &std::path::Path, known: &[CustomTheme]) -> bool {
        let mut current: Vec<(String, Option<std::time::SystemTime>)> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                let path = e.path();
                if path.extension().and_then(|x| x.to_str()) != Some("toml") {
                    continue;
                }
                current.push((
                    path.file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    std::fs::metadata(&path).and_then(|m| m.modified()).ok(),
                ));
            }
        }
        current.sort();
        let known: Vec<_> = known
            .iter()
            .map(|c| {
                (
                    c.file
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    c.mtime,
                )
            })
            .collect();
        // No files and no known entries: nothing to reload (the dir may
        // not even exist yet).
        current != known
    }

    pub fn new() -> Self {
        let paths = ClaudePaths::detect();
        let mut s = AigState {
            paths,
            fold_store: crate::fold_store::FoldStore::load(),
            annotation_store: crate::annotation_store::AnnotationStore::load(),
            terminal_store: crate::flag_store::FlagStore::load(),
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
        let mut new_events: Vec<(String, String)> = Vec::new();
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
                if !open.needs_attention {
                    // Newly attending: worth a desktop notification (the
                    // in-app badge covers every subsequent refresh).
                    new_events.push((
                        updated.title.clone(),
                        "session grew while out of view".to_string(),
                    ));
                }
                open.needs_attention = true;
            }
            open.entries = aig_core::sessions::load_transcript(&updated.file_path);
            open.transcript_version += 1;
            open.loaded_size = updated.size_bytes;
            if updated.is_live() {
                open.auto_scroll = true;
            }
            open.summary = updated;
        }
        self.attention_events.extend(new_events);

        let project = self.active_project_path();
        self.config = ConfigSnapshot::load(&self.paths, project.as_deref());
        self.ecosystem = Ecosystem::scan(&self.paths, project.as_deref(), &self.config);
        self.eco_project = project;
        if self.claude_version.is_none() {
            self.claude_found = aig_core::config::find_claude_cli().is_some();
            // Version detection spawns a process; do it off the UI thread later.
        }
        // Transient top-bar messages don't survive a manual/automatic
        // index refresh.
        self.status.clear();
        // The opencode list refreshes through the background scan; the
        // update loop spawns it when it sees the pending flag (the egui
        // Context lives there, not here).
        self.opencode_error = None;
        self.opencode_scan_pending = true;
        self.recompute_index_status();
    }

    /// Sidebar footer counts, covering both backends.
    fn recompute_index_status(&mut self) {
        let sessions = self.index.total_sessions()
            + self
                .opencode_projects
                .iter()
                .map(|p| p.sessions.len())
                .sum::<usize>();
        let projects = self.index.projects.len() + self.opencode_projects.len();
        self.index_status = self.t().sessions_across(sessions, projects);
    }

    /// Apply a finished background opencode scan (from
    /// [`crate::opencode_ui`]): replaces the list, remembers failures
    /// for the dim note under the sidebar, refreshes the footer count.
    /// A transient failure (service wouldn't start, a timeout, an API
    /// error) KEEPS the last good list — a flaky rescan must not wipe
    /// the sidebar; the note under the list says what failed. Only an
    /// unusable CLI (missing, or too old for the V2 API) clears: with
    /// no working CLI the sessions can't be opened or refreshed, so
    /// the list would be a lie.
    /// Whether the slow list refresh should arm another scan: no scan
    /// in flight, none already armed, and the last landed scan older
    /// than a minute (or none ever). Sessions created elsewhere and
    /// live/idle badge changes only reach the sidebar through
    /// rescans — claude-side file writes don't trigger one for
    /// opencode.
    pub fn opencode_scan_due(&self) -> bool {
        !self.oc_scan_running
            && !self.opencode_scan_pending
            && self
                .opencode_scan_last
                .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(60))
    }

    pub fn apply_opencode_scan(&mut self, result: Result<Vec<ProjectInfo>, String>) {
        self.oc_scan_running = false;
        self.opencode_scan_last = Some(std::time::Instant::now());
        match result {
            Ok(projects) => {
                self.opencode_projects = projects;
                self.opencode_error = None;
            }
            Err(e) => {
                if matches!(
                    crate::i18n::oc_error_kind(&e),
                    crate::i18n::OcErrorKind::CliMissing | crate::i18n::OcErrorKind::CliTooOld
                ) {
                    self.opencode_projects.clear();
                }
                self.opencode_error = Some(e);
            }
        }
        // Backend availability for the New Chat dialog: a missing CLI
        // or one too old for the V2 API means opencode can't be used;
        // a service that wouldn't start, a timeout, … all still mean
        // the CLI exists.
        self.opencode_found = match &self.opencode_error {
            None => true,
            Some(err) => !matches!(
                crate::i18n::oc_error_kind(err),
                crate::i18n::OcErrorKind::CliMissing | crate::i18n::OcErrorKind::CliTooOld
            ),
        };
        self.recompute_index_status();
    }

    /// Apply a landed initial opencode transcript load (from
    /// [`crate::opencode_ui::take_opens`]): replace the (empty) view
    /// entries, seed the context meter, and let the poll loop resume
    /// with the load's `updated` watermark. A failed load surfaces as
    /// the view's error (shown in place of the transcript). Big
    /// sessions load windowed (newest messages only): the load's
    /// older-cursor arms the transcript-top sentinel to fetch the rest
    /// on demand.
    pub fn apply_oc_open(&mut self, result: crate::opencode_ui::OpenResult) {
        let t = self.t();
        let Some(open) = self
            .open_sessions
            .iter_mut()
            .find(|s| s.summary.session_id == result.session_id)
        else {
            return;
        };
        let Some(oc) = open.oc.as_mut() else {
            return;
        };
        oc.loading = false;
        oc.busy = result.busy;
        oc.updated = result.updated;
        oc.older_cursor = result.older_cursor;
        match result.entries {
            Ok(entries) => {
                oc.usage = result.usage;
                open.entries = entries;
                open.transcript_version += 1;
                open.auto_scroll = true;
            }
            Err(e) => {
                oc.usage = None;
                oc.error = Some(t.opencode_load_failed(&e));
            }
        }
        self.update_oc_ctx_limits();
    }

    /// Apply a landed older-page load (the transcript-top sentinel):
    /// prepend the page and remember the next-older cursor. The
    /// user's reading position is held by scrolling the previously
    /// oldest entry back into view — prepending shifts everything
    /// down, which would otherwise fling the viewport to the new
    /// chunk's top.
    pub fn apply_oc_older(&mut self, result: crate::opencode_ui::OlderResult) {
        let Some(open) = self
            .open_sessions
            .iter_mut()
            .find(|s| s.summary.session_id == result.session_id)
        else {
            return;
        };
        let Some(oc) = open.oc.as_mut() else {
            return;
        };
        oc.older_loading = false;
        match result.entries {
            Ok(page) => {
                oc.older_cursor = result.older_cursor;
                if !page.is_empty() {
                    // Capture before prepending: this is the entry the
                    // user was reading at, and scroll_to_uuid puts the
                    // viewport right back on it after the shift.
                    open.scroll_to_uuid = open.entries.first().map(|e| e.uuid.clone());
                    open.entries.splice(0..0, page);
                    open.transcript_version += 1;
                }
            }
            // A failed older-page fetch keeps the window; the result's
            // cursor re-arms the sentinel (the fetch thread passes the
            // same cursor back) so scrolling up retries.
            Err(_) => oc.older_cursor = result.older_cursor,
        }
    }

    /// Apply a finished background opencode ecosystem fetch (from
    /// [`crate::opencode_ui`]). Errors (including a missing CLI — the
    /// opencode section renders the dedicated note for that) are stored
    /// and shown; nothing is swallowed.
    pub fn apply_oc_ecosystem(&mut self, result: Result<OcEcosystem, String>) {
        match result {
            Ok(eco) => {
                self.oc_eco = eco;
                self.oc_eco_error = None;
            }
            // A failed refresh KEEPS the last good catalogues: the
            // values the user is looking at must not vanish because
            // one poll misfired (a transient service hiccup used to
            // blank every prefs tab seconds after real data
            // appeared). The note under the section says what failed;
            // the next success replaces the data.
            Err(e) => self.oc_eco_error = Some(e),
        }
        self.oc_eco_last = Some(std::time::Instant::now());
        // Open opencode views pick up their model's context window.
        self.update_oc_ctx_limits();
    }

    /// The project the user is currently looking at. Drives the
    /// per-project config + ecosystem scan (local-scope MCP servers are
    /// keyed by project dir in `~/.claude.json`). The OPEN view wins —
    /// its live chat's cwd, then the open session's project — so the
    /// scan reflects what's on screen, not whichever project happens to
    /// sort first in the index. With nothing open, the first known
    /// project that still exists on disk.
    pub fn active_project_path(&self) -> Option<PathBuf> {
        if let Some(p) = self
            .active_chat
            .and_then(|ci| self.chats.get(ci))
            .and_then(|c| c.cwd.as_ref())
            .filter(|p| p.is_dir())
        {
            return Some(p.clone());
        }
        if let Some(p) = self
            .active_session
            .and_then(|si| self.open_sessions.get(si))
            .and_then(|s| s.summary.project_path.as_ref())
            .filter(|p| p.is_dir())
        {
            return Some(p.clone());
        }
        self.index
            .projects
            .iter()
            .map(|p| p.path.clone())
            .find(|p| p.is_dir())
    }

    /// Re-run the per-project config + ecosystem scan when the project
    /// the user is looking at changed since the last one (opening a
    /// session in another project must surface that project's
    /// local-scope MCP servers, project commands, …). Cheap when
    /// unchanged: a path comparison; called from the update loop every
    /// frame.
    pub fn sync_ecosystem_project(&mut self) {
        let project = self.active_project_path();
        if project != self.eco_project {
            self.eco_project = project.clone();
            self.config = ConfigSnapshot::load(&self.paths, project.as_deref());
            self.ecosystem = Ecosystem::scan(&self.paths, project.as_deref(), &self.config);
        }
    }

    pub fn open_session(&mut self, summary: aig_core::SessionSummary) {
        // A live chat for this session owns the conversation — switch to
        // it rather than opening a second, duplicate view of the same
        // transcript. Detached (background) chats come back as a tab.
        if let Some(ci) = self.live_chat_for(&summary.session_id) {
            if self.chats.get(ci).is_some_and(|c| c.detached) {
                self.reattach_chat(ci);
            } else {
                self.active_chat = Some(ci);
                self.active_session = None;
            }
            self.split = None;
            self.dashboard_open = false;
            return;
        }
        let i = self.ensure_session_open(summary);
        self.active_session = Some(i);
        // Opening/activating a session exits split-compare mode and the
        // dashboard (it replaces the central view).
        self.split = None;
        self.dashboard_open = false;
    }

    /// Open (or switch to) a session and jump to one of its entries —
    /// used by search results: the entry is highlighted and scrolled
    /// into view.
    pub fn open_session_and_jump(&mut self, summary: aig_core::SessionSummary, entry_uuid: String) {
        // Same live-chat guard as open_session: no duplicate views of a
        // conversation that is running live.
        if let Some(ci) = self.live_chat_for(&summary.session_id) {
            if self.chats.get(ci).is_some_and(|c| c.detached) {
                self.reattach_chat(ci);
            } else {
                self.active_chat = Some(ci);
                self.active_session = None;
            }
            self.split = None;
            self.dashboard_open = false;
            return;
        }
        let i = self.ensure_session_open(summary);
        self.active_session = Some(i);
        self.split = None;
        self.dashboard_open = false;
        if let Some(open) = self.open_sessions.get_mut(i) {
            open.highlight = Some(entry_uuid);
            open.jump_pending = true;
        }
    }

    /// Index of the live chat continuing this session, if any. Resumed
    /// chats keep the session id (the CLI appends to the same
    /// transcript), so that conversation already has a live view.
    pub fn live_chat_for(&self, session_id: &str) -> Option<usize> {
        self.chats
            .iter()
            .position(|c| c.session_id.as_deref() == Some(session_id))
    }

    /// Attach a freshly created chat tab: assigns its stable id and
    /// makes it the active view. Returns its index.
    pub fn push_chat(&mut self, mut tab: crate::chat::ChatTab) -> usize {
        tab.id = self.next_chat_id;
        self.next_chat_id += 1;
        self.chats.push(tab);
        let idx = self.chats.len() - 1;
        self.active_chat = Some(idx);
        self.active_session = None;
        idx
    }

    /// Locate a chat by its stable id (tray commands arrive with ids;
    /// indices shift as tabs come and go).
    pub fn chat_by_id(&self, id: u64) -> Option<usize> {
        self.chats.iter().position(|c| c.id == id)
    }

    /// Move a running chat to the background: it loses its tab but keeps
    /// its driver alive, the transcript keeps growing, and attention
    /// badges still fire (background strip + tray). Roadmap 26.
    pub fn detach_chat(&mut self, idx: usize) {
        if let Some(c) = self.chats.get_mut(idx) {
            c.detached = true;
        }
        if self.active_chat == Some(idx) {
            self.active_chat = None;
        }
    }

    /// Bring a background chat back as a tab and focus it.
    pub fn reattach_chat(&mut self, idx: usize) {
        if let Some(c) = self.chats.get_mut(idx) {
            c.detached = false;
            c.needs_attention = false;
            c.unseen_turns = 0;
        }
        self.active_chat = Some(idx);
        self.active_session = None;
        self.dashboard_open = false;
    }

    /// Stop a chat's driver and remove it, keeping indices coherent.
    pub fn close_chat(&mut self, idx: usize) {
        if self.chats.len() <= idx {
            return;
        }
        self.chats[idx].stop();
        self.chats.remove(idx);
        self.active_chat =
            self.active_chat
                .filter(|&a| a != idx)
                .map(|a| if a > idx { a - 1 } else { a });
        self.close_confirm =
            self.close_confirm
                .filter(|&c| c != idx)
                .map(|c| if c > idx { c - 1 } else { c });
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
        // Loading goes through the owning backend: claude transcripts
        // are files on disk (a fast local read — synchronous is fine);
        // opencode sessions are paged reads through the service, which
        // can take seconds on a cold service — those open immediately
        // with a loading state and the transcript lands in the
        // background (the update loop spawns the fetch from
        // `load_pending`).
        let mut oc = None;
        let entries = match summary.backend {
            aig_core::Backend::Claude => aig_core::sessions::load_transcript(&summary.file_path),
            aig_core::Backend::Opencode => {
                // Context meter (§15.4 step 4): the catalogue must be
                // fresh enough to know the model's window.
                if self
                    .oc_eco_last
                    .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(10))
                {
                    self.oc_eco_pending = true;
                }
                // The view starts its poll loop immediately — a
                // session that is running right now (busy > idle in
                // the listing) keeps streaming after the load lands.
                oc = Some(OcLive {
                    busy: summary.is_live(),
                    load_pending: true,
                    ..Default::default()
                });
                Vec::new()
            }
        };
        let loaded_size = summary.size_bytes;
        // opencode views carry the live-chat state: a session that is
        // running right now (busy > idle in the listing) starts its
        // poll loop immediately, `updated: 0` forces the first poll to
        // fetch messages.
        let history = crate::input_history::InputHistory::load(summary.project_path.as_deref());
        // Restore the user's fold choices and annotations (bookmarks,
        // notes) from the persistent stores, and the terminal panel's
        // last open state.
        let folded = self.fold_store.get(&summary.session_id);
        let annotations = self.annotation_store.get(&summary.session_id);
        let terminal_open = self.terminal_store.get(&summary.session_id);
        let bookmarks = annotations.bookmarks.iter().cloned().collect();
        let notes = annotations.notes.clone();
        self.open_sessions.push(OpenSession {
            summary,
            entries,
            oc,
            history,
            folded_persisted: folded.clone(),
            folded,
            annotations_persisted: annotations,
            annotations_open: false,
            bookmarks,
            notes,
            // Start stuck to the bottom: the latest turns are what you open
            // a session for. Scrolling up un-sticks (egui semantics).
            auto_scroll: true,
            loaded_size,
            export_error: None,
            fork_requested: false,
            compare_requested: false,
            needs_attention: false,
            // The terminal panel restores its last open state (the
            // per-session flags store); untouched sessions stay closed.
            terminal_open,
            transcript_version: 0,
            terminal_cache: Default::default(),
            highlight: None,
            jump_pending: false,
            scroll_to_uuid: None,
            tool_cursor: None,
            composer_input: String::new(),
            ac: Default::default(),
            attachments: Vec::new(),
            attach_error: None,
            resume_request: None,
            delete_requested: false,
        });
        self.open_sessions.len() - 1
    }

    /// Write a session's fold state to the persistent store if it diverged
    /// from what was last saved (or restored). Called after rendering a
    /// session and when closing its tab — fold toggles never need an
    /// explicit "save" gesture.
    pub fn persist_session_folds(&mut self, idx: usize) {
        let Some(session) = self.open_sessions.get(idx) else {
            return;
        };
        if session.folded == session.folded_persisted {
            return;
        }
        let session_id = session.summary.session_id.clone();
        let folded = session.folded.clone();
        self.fold_store.set(&session_id, &folded);
        if let Some(session) = self.open_sessions.get_mut(idx) {
            session.folded_persisted = folded;
        }
    }

    /// Write a session's terminal-panel state to the flags store. Safe
    /// after every rendered frame: the store short-circuits unchanged
    /// values (and the closed default) before touching disk.
    pub fn persist_session_terminal(&mut self, idx: usize) {
        let Some(session) = self.open_sessions.get(idx) else {
            return;
        };
        let session_id = session.summary.session_id.clone();
        let open = session.terminal_open;
        self.terminal_store.set(&session_id, open);
    }

    /// Write a session's annotations (bookmarks, notes) to the persistent
    /// store if they diverged from what was last saved (or restored).
    /// Called after rendering a session and when closing its tab —
    /// toggling a ★ or typing a note never needs an explicit "save".
    pub fn persist_session_annotations(&mut self, idx: usize) {
        let Some(session) = self.open_sessions.get(idx) else {
            return;
        };
        let mut bookmarks: Vec<String> = session.bookmarks.iter().cloned().collect();
        bookmarks.sort();
        let current = crate::annotation_store::Annotations {
            bookmarks,
            notes: session.notes.clone(),
        };
        if current == session.annotations_persisted {
            return;
        }
        let session_id = session.summary.session_id.clone();
        self.annotation_store.set(&session_id, &current);
        if let Some(session) = self.open_sessions.get_mut(idx) {
            session.annotations_persisted = current;
        }
    }

    /// Delete a session's transcript from disk (sidebar right-click /
    /// session menu → confirm). Refuses sessions that were written to
    /// recently (a CLI probably still owns the file), closes any open
    /// view, drops it from the index, and tells the search worker to
    /// retire its documents.
    pub fn delete_session(&mut self, summary: &aig_core::SessionSummary) -> Result<(), String> {
        let t = self.t();
        if summary.is_live() {
            return Err(t.delete_live_refused.into());
        }
        // Close every open view of this session first (indices shift as
        // they close, hence the loop).
        while let Some(idx) = self
            .open_sessions
            .iter()
            .position(|s| s.summary.session_id == summary.session_id)
        {
            self.close_session(idx);
        }
        match summary.backend {
            // opencode sessions live in the service's database, not on
            // disk — deletion goes through the API.
            aig_core::Backend::Opencode => {
                aig_opencode::delete_session(&summary.session_id)?;
                for project in &mut self.opencode_projects {
                    project
                        .sessions
                        .retain(|s| s.session_id != summary.session_id);
                }
                self.opencode_projects.retain(|p| !p.sessions.is_empty());
                self.recompute_index_status();
                return Ok(());
            }
            aig_core::Backend::Claude => {}
        }
        // Safety: only ever delete files inside the projects dir — the
        // summary comes from the index scan, but belt-and-braces.
        let projects_dir = self
            .paths
            .projects_dir
            .canonicalize()
            .unwrap_or(self.paths.projects_dir.clone());
        let target = summary
            .file_path
            .canonicalize()
            .map_err(|e| format!("{}: {e}", summary.file_path.display()))?;
        if !target.starts_with(&projects_dir) {
            return Err(format!(
                "refusing to delete outside the projects dir: {}",
                target.display()
            ));
        }
        std::fs::remove_file(&summary.file_path).map_err(|e| e.to_string())?;
        // Drop from the in-memory index (a refresh would do it too, but
        // this is instant and doesn't rescan the ecosystem).
        for project in &mut self.index.projects {
            project
                .sessions
                .retain(|s| s.session_id != summary.session_id);
        }
        self.index.projects.retain(|p| !p.sessions.is_empty());
        self.recompute_index_status();
        // Retire the search documents: the worker's Sync retires
        // everything missing from the list it's given.
        if let Some(worker) = self.search_worker.as_ref() {
            let sessions: Vec<_> = self
                .index
                .projects
                .iter()
                .flat_map(|p| p.sessions.iter().cloned())
                .collect();
            worker.send(crate::search_worker::SearchCommand::Sync(sessions));
        }
        Ok(())
    }

    pub fn close_session(&mut self, idx: usize) {
        if self.open_sessions.len() <= idx {
            return;
        }
        self.persist_session_folds(idx);
        self.persist_session_annotations(idx);
        self.persist_session_terminal(idx);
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

    /// Full-text search across every indexed session's transcript via the
    /// tantivy index (built on first use, maintained incrementally).
    ///
    /// The query goes through tantivy's query language (bare terms, quoted
    /// phrases, wildcards); a parse error falls back to treating the whole
    /// input as one literal phrase. Results are capped and mapped back to
    /// session summaries so a click can jump to the hit's entry.
    ///
    /// Async: the request goes to the background search worker (which
    /// syncs changed transcripts and runs the query off-thread); results
    /// arrive via [`AigState::poll_search`] a frame or two later. Tests
    /// use the blocking [`Self::run_search_blocking`] wrapper.
    /// Refresh the context-window limits of every open opencode
    /// session from the ecosystem catalogue (called after an
    /// ecosystem fetch lands and after polls).
    pub fn update_oc_ctx_limits(&mut self) {
        // Snapshot the catalogue first: matching happens while the
        // open-session list is borrowed mutably.
        let limits: Vec<(String, u64)> = self
            .oc_eco
            .models
            .iter()
            .filter_map(|m| {
                m.limit
                    .as_ref()
                    .and_then(|l| l.context)
                    .map(|c| (m.id.clone(), c))
            })
            .collect();
        let default = self
            .oc_eco
            .default_model
            .as_ref()
            .and_then(|m| m.limit.as_ref().and_then(|l| l.context));
        for s in &mut self.open_sessions {
            if let Some(oc) = s.oc.as_mut() {
                oc.ctx_limit = s
                    .summary
                    .models
                    .first()
                    .and_then(|id| limits.iter().find(|(mid, _)| mid == id).map(|(_, c)| *c))
                    .or(default);
            }
        }
    }

    /// Every known session summary across both backends — the claude
    /// file index plus the opencode service scan (§15.4 step 5). This
    /// is the search worker's universe: syncs, rebuilds and
    /// result-mapping all see the same combined list.
    pub fn all_session_summaries(&self) -> Vec<SessionSummary> {
        self.index
            .projects
            .iter()
            .chain(self.opencode_projects.iter())
            .flat_map(|p| p.sessions.iter().cloned())
            .collect()
    }

    pub fn run_search(&mut self) {
        let query = self.search_query.trim().to_string();
        self.search_results.clear();
        if query.is_empty() {
            self.search_pending = false;
            return;
        }

        const MAX_HITS: usize = 100;
        const MAX_PER_SESSION: usize = 5;
        let since_ms = self.search_since_ms();
        let base = aig_search::SearchQuery {
            text: query.clone(),
            project: self.search_filter_project.clone(),
            role: self.search_filter_role.clone(),
            model: self.search_filter_model.clone(),
            since_ms,
            until_ms: None,
            limit: MAX_HITS,
            max_per_session: MAX_PER_SESSION,
        };
        // The user may type query-language syntax unintentionally
        // ("foo(bar", stray quotes…); retry the raw input as one phrase.
        let literal = aig_search::SearchQuery {
            text: format!("\"{}\"", query.replace('"', " ")),
            ..base.clone()
        };
        // Sync first so the search sees the newest transcripts; commands
        // are processed in order, and after the first build a sync only
        // touches sessions whose staleness key changed.
        let sessions = self.all_session_summaries();
        let worker = match self.search_worker.as_ref() {
            Some(w) => w,
            None => self
                .search_worker
                .get_or_insert(crate::search_worker::SearchWorker::spawn()),
        };
        worker.send(crate::search_worker::SearchCommand::Sync(sessions));
        worker.send(crate::search_worker::SearchCommand::Search {
            tag: query,
            base: Box::new(base),
            literal: Box::new(literal),
        });
        self.search_pending = true;
    }

    /// Apply finished search replies. Keeps the reply matching the current
    /// query (the user may have kept typing); stale replies are dropped.
    /// Call every frame from the app loop.
    /// Ask for index statistics without rebuilding (About tab, first
    /// view). Fire-and-forget: the reply lands in `poll_search`.
    pub fn request_search_stats(&mut self) {
        let sessions = self.all_session_summaries();
        if sessions.is_empty() {
            return; // nothing to index; stats stay hidden
        }
        let worker = match self.search_worker.as_ref() {
            Some(w) => w,
            None => self
                .search_worker
                .get_or_insert(crate::search_worker::SearchWorker::spawn()),
        };
        worker.send(crate::search_worker::SearchCommand::Stats);
    }

    /// Drop the search index and re-read every transcript from scratch
    /// (About-tab cache management). The worker owns the heavy work, so
    /// this returns immediately; the Stats reply that follows the
    /// Rebuild clears `search_rebuilding`.
    pub fn rebuild_search_index(&mut self) {
        let sessions = self.all_session_summaries();
        let worker = match self.search_worker.as_ref() {
            Some(w) => w,
            None => self
                .search_worker
                .get_or_insert(crate::search_worker::SearchWorker::spawn()),
        };
        worker.send(crate::search_worker::SearchCommand::Rebuild(sessions));
        self.search_rebuilding = true;
    }

    pub fn poll_search(&mut self) {
        let Some(worker) = self.search_worker.as_ref() else {
            return;
        };
        for reply in worker.poll() {
            match reply {
                crate::search_worker::SearchReply::Stats { sessions, docs } => {
                    // Also the "rebuild finished" signal (sent by the
                    // worker right after a Rebuild completes).
                    self.search_rebuilding = false;
                    self.search_stats = Some((sessions, docs));
                }
                crate::search_worker::SearchReply::Searched { tag, results } => {
                    self.apply_search_reply(tag, results);
                }
            }
        }
    }

    fn apply_search_reply(
        &mut self,
        tag: String,
        results: Result<Vec<aig_search::SearchDoc>, String>,
    ) {
        if tag != self.search_query.trim() {
            return; // superseded by a newer query
        }
        self.search_pending = false;
        match results {
            Ok(docs) => {
                // Map index documents back to session summaries across
                // both backends; documents of sessions missing from
                // the current lists are dropped.
                let summaries: std::collections::HashMap<_, _> = self
                    .index
                    .projects
                    .iter()
                    .chain(self.opencode_projects.iter())
                    .flat_map(|p| p.sessions.iter())
                    .map(|s| (s.session_id.clone(), s.clone()))
                    .collect();
                self.search_results = docs
                    .iter()
                    .filter_map(|d| {
                        summaries.get(&d.session_id).map(|s| SearchHit {
                            session: s.clone(),
                            role: d.role.clone(),
                            snippet: d.snippet.clone(),
                            entry_uuid: d.entry_uuid.clone(),
                        })
                    })
                    .collect();
            }
            Err(e) => self.status = format!("search failed: {e}"),
        }
    }

    /// `since` bound of the selected date preset, epoch milliseconds.
    pub fn search_since_ms(&self) -> Option<i64> {
        let days = match self.search_date_preset {
            1 => 1,
            2 => 7,
            3 => 30,
            _ => return None,
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        Some(now - days * 86_400_000)
    }
}

/// Sidebar date-filter presets live in the i18n tables
/// ([`crate::i18n::Strings::date_presets`]); only the index is stored in
/// [`AigState::search_date_preset`], so translations never invalidate a
/// saved filter. Keep the tables' lengths in sync with the index
/// mapping in [`AigState::search_cutoff_ms`].
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// The permission-card answers map onto the API's decision strings
    /// (§15 live chat): the reply body is `{"decision": …}` with exactly
    /// these values.
    #[test]
    fn oc_decisions_map_to_api_strings() {
        assert_eq!(OcDecision::Once.api(), "once");
        assert_eq!(OcDecision::Always.api(), "always");
        assert_eq!(OcDecision::Reject.api(), "reject");
    }

    /// A question form fixture in the exact shape the question tool
    /// sends (`GET /api/session/{id}/form`): one single-choice field
    /// with free text, one multiselect.
    fn question_form(id: &str) -> aig_opencode::OcForm {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "sessionID": "ses_oc",
            "title": "Questions",
            "metadata": { "kind": "question" },
            "fields": [
                {
                    "key": "q0", "type": "string",
                    "title": "v1.1.7 release?",
                    "description": "Cut the release now, or wait for verification?",
                    "options": [
                        { "value": "Cut v1.1.7 now", "label": "Cut v1.1.7 now" },
                        { "value": "Wait", "label": "Wait", "description": "Check first" }
                    ],
                    "custom": true
                },
                {
                    "key": "q1", "type": "multiselect",
                    "title": "Which artifacts?",
                    "options": [
                        { "value": "notes", "label": "Release notes" },
                        { "value": "binaries", "label": "Binaries" }
                    ],
                    "custom": true
                }
            ]
        }))
        .expect("question form must parse")
    }

    /// The question-form card builds the reply payload the service
    /// expects (`POST …/form/{id}/reply`, body `{"answer": {key:
    /// value}}`): a single choice sends the option's value, free text
    /// overrides it (the tool's automatic "type your own answer"), a
    /// multiselect sends the selection — appending typed text — as a
    /// string array, and unanswered fields stay out of the payload.
    /// Submit only unlocks once every field is answered.
    #[test]
    fn oc_form_card_builds_question_answers() {
        let mut card = OcFormCard::new(question_form("frm_1"));
        assert!(!card.complete(), "nothing answered: Submit stays locked");

        card.draft[0].selected = vec![0];
        assert!(!card.complete(), "q1 unanswered: Submit stays locked");
        card.draft[1].selected = vec![1, 0];
        assert!(card.complete());
        assert_eq!(
            card.answer(),
            // The reply carries option *values*, not labels.
            serde_json::json!({ "q0": "Cut v1.1.7 now", "q1": ["binaries", "notes"] })
        );

        card.draft[0].custom = "my own answer".into();
        card.draft[1].custom = "and this".into();
        assert_eq!(
            card.answer(),
            serde_json::json!({
                "q0": "my own answer",
                "q1": ["binaries", "notes", "and this"]
            })
        );

        // Free text alone answers a field (no selection needed).
        let mut card = OcFormCard::new(question_form("frm_1"));
        card.draft[0].custom = "typed".into();
        card.draft[1].custom = "typed too".into();
        assert!(card.complete());
        assert_eq!(
            card.answer(),
            serde_json::json!({ "q0": "typed", "q1": ["typed too"] })
        );
    }

    /// The poll merge: the poll re-delivers the pending form every
    /// cycle — the same id keeps the card (and the user's typed
    /// draft), a new id resets the drafts, and a poll with no form
    /// clears the card.
    #[test]
    fn oc_form_card_merge_keeps_the_draft() {
        let mut card = OcFormCard::new(question_form("frm_1"));
        card.draft[0].custom = "half-typed answer".into();

        let kept = OcFormCard::merge(Some(card), Some(OcFormCard::new(question_form("frm_1"))))
            .expect("same id must keep the card");
        assert_eq!(
            kept.draft[0].custom, "half-typed answer",
            "a poll redelivery must not wipe the typed draft"
        );

        let fresh = OcFormCard::merge(Some(kept), Some(OcFormCard::new(question_form("frm_2"))))
            .expect("a new id still shows a card");
        assert!(
            fresh.draft[0].custom.is_empty(),
            "a new form starts with fresh drafts"
        );

        assert!(
            OcFormCard::merge(Some(fresh), None).is_none(),
            "no pending form clears the card"
        );
        assert!(
            OcFormCard::merge(None, Some(OcFormCard::new(question_form("frm_3")))).is_some(),
            "a form arriving on an idle card shows it"
        );
    }

    /// Fields the question tool never produces still answer sanely:
    /// numbers parse their free text, booleans answer by checkbox
    /// state ("false" is an answer), and external fields stay out of
    /// the payload and never block Submit.
    #[test]
    fn oc_form_card_handles_typed_and_external_fields() {
        let form = serde_json::from_value::<aig_opencode::OcForm>(serde_json::json!({
            "id": "frm_x", "sessionID": "ses_oc", "title": "Elicitation",
            "fields": [
                { "key": "port", "type": "integer" },
                { "key": "ratio", "type": "number" },
                { "key": "live", "type": "boolean", "title": "Live?" },
                { "key": "ext", "type": "external", "url": "https://example.invalid" }
            ]
        }))
        .expect("elicitation form must parse");
        let mut card = OcFormCard::new(form);
        // The boolean answers "false" by design; external fields never
        // block — but the numeric fields need their text first.
        assert!(!card.complete());
        card.draft[0].custom = "8080".into();
        card.draft[1].custom = "1.5".into();
        assert!(card.complete());
        assert_eq!(
            card.answer(),
            serde_json::json!({ "port": 8080, "ratio": 1.5, "live": false })
        );
        // Unparseable numeric text counts as answered (the service
        // rejects it with an error AIG shows under the composer) but
        // stays out of the payload.
        card.draft[0].custom = "not a number".into();
        assert_eq!(card.answer().get("port"), None);
    }

    /// run_search is async (background worker); tests need the results
    /// applied before asserting, so block until the reply lands.
    fn run_search_blocking(state: &mut AigState) {
        state.run_search();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while state.search_pending {
            state.poll_search();
            assert!(
                std::time::Instant::now() < deadline,
                "search worker never replied"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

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

    /// Annotations (★ bookmarks, notes) persist across restarts: mutating
    /// a session's writes annotations.json, and a fresh state loading the
    /// same store restores them. An untouched session writes nothing.
    #[test]
    fn annotations_persist_across_restart() {
        let home = fixture_home();
        let ann_dir = std::env::temp_dir().join(format!(
            "aig-annotations-file-{nanos}",
            nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ann_path = ann_dir.join("annotations.json");

        let summary = {
            let mut state = AigState {
                paths: ClaudePaths::with_home(&home),
                annotation_store: crate::annotation_store::AnnotationStore::load_from(Some(
                    ann_path.clone(),
                )),
                ..Default::default()
            };
            state.refresh();
            let summary = state.index.projects[0].sessions[0].clone();
            let idx = state.ensure_session_open(summary.clone());
            // Persisting an untouched session must not write anything.
            state.persist_session_annotations(idx);
            assert!(!ann_path.exists(), "no bookmarks/notes, no file");

            // The user bookmarks a message and types a note.
            state.open_sessions[idx].bookmarks.insert("u1".into());
            state.open_sessions[idx].notes = "check the answer again".into();
            state.persist_session_annotations(idx);
            assert!(ann_path.exists(), "annotation change must save");
            summary
        };

        // A fresh app run against the same config dir restores them.
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            annotation_store: crate::annotation_store::AnnotationStore::load_from(Some(ann_path)),
            ..Default::default()
        };
        state.refresh();
        let idx = state.ensure_session_open(summary);
        assert!(
            state.open_sessions[idx].bookmarks.contains("u1"),
            "bookmark must survive the restart"
        );
        assert_eq!(
            state.open_sessions[idx].notes, "check the answer again",
            "notes must survive the restart"
        );

        fs::remove_dir_all(&home).ok();
        fs::remove_dir_all(&ann_dir).ok();
    }

    /// The oc poll loop backs off when the service's busy flag looks
    /// stuck: an errored turn never flips the service's busy > idle
    /// timestamps back, and at turn-speed polling that meant CLI
    /// subprocess spawns (and repaints) forever on a session where
    /// nothing is happening.
    #[test]
    fn oc_poll_backs_off_when_busy_goes_stagnant() {
        use std::time::Duration;
        let mut oc = OcLive::default();
        let turn_speed = Duration::from_millis(800);
        let heartbeat = Duration::from_secs(5);

        // Busy, nothing moving, nothing blocking: stagnation climbs,
        // cadence stays at turn speed until the threshold.
        for i in 1..STAGNANT_SLOW {
            oc.track_stagnation(true, false, false, true);
            assert_eq!(oc.stagnant, i);
            assert_eq!(OcLive::poll_delay(oc.stagnant), turn_speed);
        }
        oc.track_stagnation(true, false, false, true);
        assert_eq!(oc.stagnant, STAGNANT_SLOW);
        assert_eq!(OcLive::poll_delay(oc.stagnant), heartbeat);

        // Transcript movement resets (a long tool finished).
        oc.track_stagnation(true, true, false, true);
        assert_eq!(oc.stagnant, 0);
        // So does a blocking card (permission/question) — the turn is
        // alive, just waiting on the user.
        oc.stagnant = STAGNANT_SLOW;
        oc.track_stagnation(true, false, true, true);
        assert_eq!(oc.stagnant, 0);
        // So does the service going idle.
        oc.stagnant = STAGNANT_SLOW;
        oc.track_stagnation(false, false, false, true);
        assert_eq!(oc.stagnant, 0);
        // And a fresh send (inside its grace window): turn speed
        // always restored immediately.
        oc.stagnant = STAGNANT_SLOW;
        oc.track_stagnation(true, false, false, false);
        assert_eq!(oc.stagnant, 0);
        assert_eq!(OcLive::poll_delay(oc.stagnant), turn_speed);
    }

    /// Prolonged stagnation backs off further: a stuck busy flag that
    /// survives minutes of slow-heartbeat polls (nothing moving, no
    /// blocking card) drops to a deep heartbeat. On Windows every
    /// poll spawns a CLI process (a full bun boot, 1–2 s+ of CPU), so
    /// even the 5 s heartbeat is visible in Task Manager — the deep
    /// tier takes a truly stuck session to negligible cost while
    /// movement still restores turn speed instantly.
    #[test]
    fn oc_poll_deep_backoff_after_prolonged_stagnation() {
        let turn_speed = std::time::Duration::from_millis(800);
        let heartbeat = std::time::Duration::from_secs(5);
        let deep = std::time::Duration::from_secs(20);

        assert_eq!(OcLive::poll_delay(STAGNANT_SLOW), heartbeat);
        assert_eq!(OcLive::poll_delay(STAGNANT_DEEP - 1), heartbeat);
        assert_eq!(
            OcLive::poll_delay(STAGNANT_DEEP),
            deep,
            "minutes of stagnant polls drop to the deep heartbeat"
        );
        assert_eq!(OcLive::poll_delay(u32::MAX), deep);
        // Still bounded by the idle heartbeat (which must stay the
        // slowest cadence of all).
        assert!(OcLive::poll_delay(u32::MAX) < OcLive::idle_heartbeat());
        // And turn speed is one movement away, at every depth.
        assert_eq!(OcLive::poll_delay(0), turn_speed);
    }

    /// Deleting a session (sidebar right-click / session menu) removes
    /// the transcript, closes any open view, prunes the index — and
    /// refuses both recently-written ("live") sessions and paths that
    /// aren't inside the projects dir (belt-and-braces: the guard must
    /// hold even if a summary ever came from elsewhere).
    #[test]
    fn delete_session_removes_and_refuses() {
        let home = fixture_home();
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        let summary = state.index.projects[0].sessions[0].clone();

        // Live (recently modified) sessions are refused with the
        // localized reason.
        let mut live = summary.clone();
        live.modified = Some(std::time::SystemTime::now());
        let err = state.delete_session(&live).unwrap_err();
        assert!(
            err.contains("CLI") || err.contains("종료"),
            "refusal reason, got: {err}"
        );
        assert!(summary.file_path.exists(), "nothing was deleted");

        // A path outside the projects dir is refused outright.
        let outside = {
            let mut s = summary.clone();
            let other = std::env::temp_dir().join("aig-not-a-session.jsonl");
            fs::write(&other, "{}").unwrap();
            s.file_path = other.clone();
            s
        };
        assert!(state.delete_session(&outside).is_err());
        assert!(outside.file_path.exists(), "outside file untouched");

        // The real thing. The fixture was just written (so it's "live");
        // backdate its mtime past the live window, rescan, then delete:
        // open view closed, file gone, index pruned.
        {
            let f = fs::File::options()
                .write(true)
                .open(&summary.file_path)
                .unwrap();
            let past = std::time::SystemTime::now() - std::time::Duration::from_secs(60 * 60);
            f.set_times(std::fs::FileTimes::new().set_modified(past))
                .unwrap();
        }
        state.refresh();
        let summary = state.index.projects[0].sessions[0].clone();
        assert!(!summary.is_live(), "fixture backdated past live window");
        state.ensure_session_open(summary.clone());
        state.delete_session(&summary).expect("normal delete");
        assert!(!summary.file_path.exists(), "transcript removed");
        assert!(
            state
                .open_sessions
                .iter()
                .all(|s| s.summary.session_id != summary.session_id),
            "open view closed"
        );
        assert!(
            state.index.projects.iter().all(|p| p
                .sessions
                .iter()
                .all(|s| s.session_id != summary.session_id)),
            "index pruned"
        );

        fs::remove_dir_all(&home).ok();
    }

    /// The opencode background scan lands as project groups in the
    /// sidebar data, counts into the footer alongside the claude index,
    /// and failures surface as the sidebar's error note (§15 browse).
    #[test]
    fn opencode_scan_applies_to_sidebar_data() {
        let home = fixture_home();
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        assert!(
            state.opencode_scan_pending,
            "refresh must schedule the background opencode scan"
        );

        let oc_session = aig_core::SessionSummary {
            session_id: "ses_oc1".into(),
            backend: aig_core::Backend::Opencode,
            title: "opencode chat".into(),
            ..Default::default()
        };
        let groups = vec![aig_core::ProjectInfo {
            path: "/home/u/oc".into(),
            dir_name: "opencode-/home/u/oc".into(),
            sessions: vec![oc_session],
        }];
        state.apply_opencode_scan(Ok(groups.clone()));
        assert_eq!(state.opencode_projects.len(), 1);
        assert_eq!(state.opencode_projects[0].sessions.len(), 1);
        assert!(state.opencode_error.is_none());
        // 1 claude fixture session + 1 opencode session; 1 + 1 projects.
        assert_eq!(state.index_status, "2 sessions across 2 projects");

        // A transient scan failure keeps the last good list — the note
        // under it says what failed, but a flaky rescan must not wipe
        // the sidebar.
        state.apply_opencode_scan(Err("service exploded".into()));
        assert_eq!(state.opencode_projects.len(), 1);
        assert_eq!(state.opencode_error.as_deref(), Some("service exploded"));
        assert_eq!(state.index_status, "2 sessions across 2 projects");

        // An unusable CLI is the one failure that clears: without a
        // working CLI the sessions can't be opened or refreshed.
        state.apply_opencode_scan(Err("could not start `opencode`: not found".into()));
        assert!(state.opencode_projects.is_empty());
        state.apply_opencode_scan(Ok(groups));
        assert_eq!(state.opencode_projects.len(), 1);
        state.apply_opencode_scan(Err(
            "opencode CLI is too old: found 1.9.15, needs 2.0.0 or newer".into(),
        ));
        assert!(state.opencode_projects.is_empty());

        fs::remove_dir_all(&home).ok();
    }

    /// Backend availability for the New Chat dialog: a successful scan
    /// or any scan error EXCEPT a missing CLI binary counts as
    /// "opencode installed" — the dialog only asks which backend to
    /// use when both are truly available.
    #[test]
    fn opencode_found_tracks_cli_presence_not_service_health() {
        let mut state = AigState::default();
        state.apply_opencode_scan(Ok(Vec::new()));
        assert!(state.opencode_found, "successful scan: CLI exists");
        state.apply_opencode_scan(Err("service exploded".into()));
        assert!(state.opencode_found, "service error: the CLI still exists");
        state.apply_opencode_scan(Err("`opencode service` failed: no daemon".into()));
        assert!(state.opencode_found, "service failure: CLI still exists");
        state.apply_opencode_scan(Err("could not start `opencode`: No such file".into()));
        assert!(
            !state.opencode_found,
            "spawn failure: the CLI binary is missing"
        );
        state.apply_opencode_scan(Err(
            "opencode CLI is too old: found 1.9.15, needs 2.0.0 or newer".into(),
        ));
        assert!(
            !state.opencode_found,
            "too old: the CLI can't serve the V2 API"
        );
    }

    /// Opening an opencode session is instant: the view appears empty
    /// with a pending background load — the transcript fetch is a
    /// service round-trip (seconds on a cold service) and must never
    /// block the UI thread.
    #[test]
    fn opencode_session_opens_async() {
        let mut state = AigState::default();
        let summary = aig_core::SessionSummary {
            session_id: "oc_async".into(),
            backend: aig_core::Backend::Opencode,
            file_path: PathBuf::from("opencode://oc_async"),
            ..Default::default()
        };
        let i = state.ensure_session_open(summary);
        let open = &state.open_sessions[i];
        assert!(
            open.entries.is_empty(),
            "no transcript yet — loads in the background"
        );
        let oc = open.oc.as_ref().expect("opencode views carry live state");
        assert!(
            oc.load_pending,
            "load requested, waiting for the update loop"
        );
        assert!(!oc.loading, "not in flight until the update loop spawns it");
    }

    /// A landed initial load fills the view: entries, context-meter
    /// usage, the poll-loop watermark — and a failed load surfaces as
    /// the view's error instead of a silent empty transcript.
    #[test]
    fn opencode_initial_load_lands_in_view() {
        let mut state = AigState::default();
        state.open_sessions.push(OpenSession {
            summary: aig_core::SessionSummary {
                session_id: "oc_land".into(),
                backend: aig_core::Backend::Opencode,
                file_path: PathBuf::from("opencode://oc_land"),
                ..Default::default()
            },
            oc: Some(OcLive {
                load_pending: false,
                loading: true,
                ..Default::default()
            }),
            ..Default::default()
        });

        let bytes: Vec<u8> = concat!(
            r#"{"type":"user","sessionId":"oc_land","uuid":"u1","message":{"role":"user","content":"hi"}}"#,
            "\n",
        )
        .as_bytes()
        .to_vec();
        let entries = aig_core::sessions::parse_transcript_bytes(&bytes);
        assert_eq!(entries.len(), 1);

        state.apply_oc_open(crate::opencode_ui::OpenResult {
            session_id: "oc_land".into(),
            entries: Ok(entries),
            usage: Some(OcUsage {
                context: 300,
                output: 0,
                cost_usd: 0.0,
            }),
            updated: 12345,
            busy: true,
            older_cursor: None,
        });
        let open = &state.open_sessions[0];
        assert!(!open.oc.as_ref().unwrap().loading, "spinner stops");
        assert_eq!(open.entries.len(), 1, "transcript landed");
        assert!(open.auto_scroll, "view scrolls to the fresh tail");
        let oc = open.oc.as_ref().unwrap();
        assert_eq!(oc.updated, 12345, "poll watermark from the load");
        assert!(oc.busy, "a mid-turn session keeps polling");
        assert_eq!(oc.usage.as_ref().unwrap().context, 300);

        // A failed FIRST load: the error shows in the view, transcript
        // stays empty, no spinner stuck.
        state.open_sessions.push(OpenSession {
            summary: aig_core::SessionSummary {
                session_id: "oc_fail".into(),
                backend: aig_core::Backend::Opencode,
                file_path: PathBuf::from("opencode://oc_fail"),
                ..Default::default()
            },
            oc: Some(OcLive {
                loading: true,
                ..Default::default()
            }),
            ..Default::default()
        });
        state.apply_oc_open(crate::opencode_ui::OpenResult {
            session_id: "oc_fail".into(),
            entries: Err("service unreachable".into()),
            usage: None,
            updated: 0,
            busy: false,
            older_cursor: None,
        });
        let open = &state.open_sessions[1];
        let oc = open.oc.as_ref().unwrap();
        assert!(!oc.loading);
        assert!(open.entries.is_empty());
        assert!(
            oc.error
                .as_deref()
                .is_some_and(|e| e.contains("service unreachable")),
            "load failure surfaces in the view: {:?}",
            oc.error
        );
    }

    /// A failed ecosystem refresh must KEEP the last good catalogues:
    /// the values the user is looking at must not vanish because one
    /// poll misfired (a transient service hiccup on Windows used to
    /// blank every prefs tab seconds after real data appeared). The
    /// error note still shows; the next successful refresh replaces
    /// the data.
    #[test]
    fn oc_ecosystem_refresh_failure_keeps_data() {
        let mut state = AigState::default();
        let eco = crate::state::OcEcosystem {
            agents: vec![Default::default()],
            ..Default::default()
        };
        state.oc_eco = eco;
        state.oc_eco_last = Some(std::time::Instant::now());
        state.apply_oc_ecosystem(Err("service did not come up".into()));
        assert!(
            !state.oc_eco.agents.is_empty(),
            "a failed refresh keeps the last good catalogues"
        );
        assert!(state.oc_eco_error.is_some(), "the failure still shows");
        // A later success clears the error and replaces the data.
        state.apply_oc_ecosystem(Ok(crate::state::OcEcosystem::default()));
        assert!(state.oc_eco_error.is_none());
        assert!(state.oc_eco.agents.is_empty());
    }

    /// The slow list refresh's gating: due when never scanned or the
    /// last scan is a minute old; suppressed while a scan runs or is
    /// armed.
    #[test]
    fn opencode_scan_due_gating() {
        let mut state = AigState::default();
        assert!(state.opencode_scan_due(), "never scanned: due");

        state.opencode_scan_pending = true;
        assert!(!state.opencode_scan_due(), "armed: not due");
        state.opencode_scan_pending = false;

        state.oc_scan_running = true;
        assert!(!state.opencode_scan_due(), "in flight: not due");
        state.oc_scan_running = false;

        // A landed scan stamps the clock and suppresses re-arming.
        state.apply_opencode_scan(Ok(Vec::new()));
        assert!(!state.opencode_scan_due(), "fresh scan: not due");
        assert!(state.opencode_scan_last.is_some());
        assert!(!state.oc_scan_running, "running flag cleared on landing");
    }

    /// The idle heartbeat for open-but-idle opencode sessions must be
    /// far slower than a stagnant busy poll — it exists to notice a
    /// turn starting elsewhere, and each beat is a CLI spawn (a fresh
    /// process on Windows).
    #[test]
    fn oc_idle_heartbeat_is_slow() {
        assert!(OcLive::idle_heartbeat() >= std::time::Duration::from_secs(30));
        assert!(OcLive::idle_heartbeat() > OcLive::poll_delay(u32::MAX));
    }

    /// Windowed opens (big sessions): the initial load arms the
    /// transcript-top sentinel with its older-cursor; a landed older
    /// page PREPENDS (oldest-first order preserved), advances the
    /// cursor, and holds the reading position; a failed page keeps
    /// the window and the cursor (scrolling up retries).
    #[test]
    fn opencode_older_pages_prepend_and_hold_position() {
        use crate::opencode_ui::OlderResult;
        let mk = |uuid: &str| {
            let bytes = format!(
                r#"{{"type":"user","uuid":"{uuid}","message":{{"role":"user","content":"hi"}}}}"#
            )
            .as_bytes()
            .to_vec();
            aig_core::sessions::parse_transcript_bytes(&bytes)
                .into_iter()
                .next()
                .expect("one entry must parse")
        };
        let mut state = AigState::default();
        state.open_sessions.push(OpenSession {
            summary: SessionSummary {
                session_id: "oc_win".into(),
                backend: aig_core::Backend::Opencode,
                ..Default::default()
            },
            oc: Some(OcLive {
                older_cursor: Some("cursor-1".into()),
                older_loading: true,
                ..Default::default()
            }),
            entries: vec![mk("m3"), mk("m4")],
            ..Default::default()
        });

        // Landing page 1 (m1, m2): prepends before m3, cursor advances,
        // the reading position is the previously-oldest entry (m3).
        state.apply_oc_older(OlderResult {
            session_id: "oc_win".into(),
            entries: Ok(vec![mk("m1"), mk("m2")]),
            older_cursor: Some("cursor-2".into()),
        });
        let open = &state.open_sessions[0];
        let oc = open.oc.as_ref().unwrap();
        assert!(!oc.older_loading);
        assert_eq!(oc.older_cursor.as_deref(), Some("cursor-2"));
        assert_eq!(
            open.entries
                .iter()
                .map(|e| e.uuid.as_str())
                .collect::<Vec<_>>(),
            ["m1", "m2", "m3", "m4"],
            "older pages prepend, oldest-first order preserved"
        );
        assert_eq!(open.scroll_to_uuid.as_deref(), Some("m3"));

        // The last page (cursor None) ends the sentinel.
        state.apply_oc_older(OlderResult {
            session_id: "oc_win".into(),
            entries: Ok(vec![mk("m0")]),
            older_cursor: None,
        });
        let open = &state.open_sessions[0];
        assert_eq!(open.entries[0].uuid, "m0");
        assert!(open.oc.as_ref().unwrap().older_cursor.is_none());

        // A failed page: window untouched, cursor kept, loading cleared.
        state.apply_oc_older(OlderResult {
            session_id: "oc_win".into(),
            entries: Err("service unreachable".into()),
            older_cursor: Some("cursor-x".into()),
        });
        let open = &state.open_sessions[0];
        let oc = open.oc.as_ref().unwrap();
        assert!(!oc.older_loading, "spinner must stop");
        assert_eq!(open.entries.len(), 5, "window untouched on failure");
        assert!(oc.older_cursor.is_some(), "cursor kept so a retry can arm");
    }

    /// The initial open arms the sentinel: the load's older-cursor
    /// lands in the view (a small session loads whole — cursor None).
    #[test]
    fn opencode_open_arms_older_cursor() {
        let mut state = AigState::default();
        state.open_sessions.push(OpenSession {
            summary: SessionSummary {
                session_id: "oc_arm".into(),
                backend: aig_core::Backend::Opencode,
                ..Default::default()
            },
            oc: Some(OcLive {
                loading: true,
                ..Default::default()
            }),
            ..Default::default()
        });
        state.apply_oc_open(crate::opencode_ui::OpenResult {
            session_id: "oc_arm".into(),
            entries: Ok(vec![{
                let bytes =
                    r#"{"type":"user","uuid":"m1","message":{"role":"user","content":"hi"}}"#
                        .as_bytes()
                        .to_vec();
                aig_core::sessions::parse_transcript_bytes(&bytes)
                    .into_iter()
                    .next()
                    .expect("one entry must parse")
            }]),
            usage: None,
            updated: 1,
            busy: false,
            older_cursor: Some("cursor-1".into()),
        });
        assert_eq!(
            state.open_sessions[0]
                .oc
                .as_ref()
                .unwrap()
                .older_cursor
                .as_deref(),
            Some("cursor-1")
        );
    }

    /// The context meter's data path (§15.4 step 4): usage extracts
    /// from the latest assistant message that reports tokens (input +
    /// cache read = the full context, message cost as fallback), and
    /// the window limit matches the session's model in the ecosystem
    /// catalogue with a default-model fallback.
    #[test]
    fn oc_usage_extraction_and_ctx_limit_matching() {
        let msgs: Vec<aig_opencode::OcMessage> = serde_json::from_value(serde_json::json!([
            {"id": "m1", "type": "user", "time": {"created": 1000}, "text": "hi"},
            {"id": "m2", "type": "assistant", "time": {"created": 2000},
             "tokens": {"input": 131, "output": 281, "cache": {"read": 109056, "write": 0}},
             "cost": 0.01},
            {"id": "m3", "type": "assistant", "time": {"created": 3000},
             "tokens": {"input": 150, "output": 30, "cache": {"read": 110000}}, "cost": 0.02}
        ]))
        .unwrap();
        // No tokens on anything → None.
        let empty: Vec<aig_opencode::OcMessage> = serde_json::from_value(serde_json::json!([
            {"id": "m1", "type": "user", "time": {"created": 1000}, "text": "hi"}
        ]))
        .unwrap();
        assert!(oc_usage_of(&empty, None).is_none());

        // Latest assistant message wins; session cost overrides the
        // message's own.
        let u = oc_usage_of(&msgs, Some(0.5)).unwrap();
        assert_eq!(u.context, 150 + 110000);
        assert_eq!(u.output, 30);
        assert_eq!(u.cost_usd, 0.5);
        // Without a session cost, the message's own applies.
        let u = oc_usage_of(&msgs, None).unwrap();
        assert_eq!(u.cost_usd, 0.02);

        // Limit matching: the open session's model id resolves against
        // the catalogue; unknown ids fall back to the default model.
        let home = fixture_home();
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.oc_eco = OcEcosystem {
            models: vec![aig_opencode::OcModelInfo {
                id: "CodeLLMMax".into(),
                model_id: "CodeLLMMax".into(),
                provider_id: "codemate".into(),
                limit: Some(aig_opencode::OcModelLimit {
                    context: Some(262144),
                    ..Default::default()
                }),
                ..Default::default()
            }],
            default_model: Some(aig_opencode::OcModelInfo {
                id: "Other".into(),
                model_id: "Other".into(),
                provider_id: "codemate".into(),
                limit: Some(aig_opencode::OcModelLimit {
                    context: Some(100_000),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        state.open_sessions.push(OpenSession {
            summary: SessionSummary {
                session_id: "oc_x".into(),
                backend: aig_core::Backend::Opencode,
                models: vec!["CodeLLMMax".into()],
                ..Default::default()
            },
            oc: Some(OcLive {
                usage: Some(OcUsage {
                    context: 110_150,
                    output: 30,
                    cost_usd: 0.0,
                }),
                ..Default::default()
            }),
            ..Default::default()
        });
        state.open_sessions.push(OpenSession {
            summary: SessionSummary {
                session_id: "oc_y".into(),
                backend: aig_core::Backend::Opencode,
                models: vec!["MysteryModel".into()],
                ..Default::default()
            },
            oc: Some(OcLive::default()),
            ..Default::default()
        });
        state.update_oc_ctx_limits();
        assert_eq!(
            state.open_sessions[0].oc.as_ref().unwrap().ctx_limit,
            Some(262144),
            "known model matches its own limit"
        );
        assert_eq!(
            state.open_sessions[1].oc.as_ref().unwrap().ctx_limit,
            Some(100_000),
            "unknown model falls back to the default model's limit"
        );

        fs::remove_dir_all(&home).ok();
    }

    /// The opencode ecosystem fetch lands in the prefs data, with
    /// "could not start" quiet (nothing installed → empty tabs, not an
    /// error) and real failures surfacing as the section's error note
    /// (§15 step 3).
    #[test]
    fn oc_ecosystem_applies_to_prefs_data() {
        let home = fixture_home();
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.apply_oc_ecosystem(Ok(OcEcosystem {
            agents: vec![aig_opencode::OcAgent {
                id: "build".into(),
                name: Some("Build".into()),
                mode: Some("primary".into()),
                ..Default::default()
            }],
            ..Default::default()
        }));
        assert_eq!(state.oc_eco.agents.len(), 1);
        assert!(state.oc_eco_error.is_none());
        assert!(state.oc_eco_last.is_some(), "fetch timestamp recorded");

        // Real failure: error note shows, catalogues KEPT — the user
        // must not watch their values vanish because one refresh
        // misfired (see oc_ecosystem_refresh_failure_keeps_data).
        state.apply_oc_ecosystem(Err("service exploded".into()));
        assert_eq!(
            state.oc_eco.agents.len(),
            1,
            "a failed refresh keeps the last good catalogues"
        );
        assert_eq!(state.oc_eco_error.as_deref(), Some("service exploded"));

        // A missing CLI is stored like any error: the sidebar/prefs
        // renderers show the dedicated install-the-CLI note for it.
        state.apply_oc_ecosystem(Err("could not start `opencode`".into()));
        assert_eq!(
            state.oc_eco_error.as_deref(),
            Some("could not start `opencode`")
        );

        fs::remove_dir_all(&home).ok();
    }

    /// Fold state persists across restarts: opening a fold in a session
    /// writes it to folds.json, and a fresh state loading the same store
    /// restores the opened folds. Collapsibles start folded by default
    /// (claude-cli convention), so an untouched session stores nothing.
    #[test]
    fn fold_state_persists_across_restart() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("aig-folds-state-{nanos}"));
        let dir = home.join(".claude/projects/-home-u-proj");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("s1.jsonl"),
            concat!(
                r#"{"type":"assistant","sessionId":"s1","uuid":"a1","cwd":"/home/u/proj","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hm"}]}}"#,
                "\n",
            ),
        )
        .unwrap();
        let folds = std::env::temp_dir().join(format!("aig-folds-file-{nanos}"));
        let folds_path = folds.join("folds.json");

        let summary = {
            let mut state = AigState {
                paths: ClaudePaths::with_home(&home),
                fold_store: crate::fold_store::FoldStore::load_from(Some(folds_path.clone())),
                ..Default::default()
            };
            state.refresh();
            let summary = state.index.projects[0].sessions[0].clone();
            let idx = state.ensure_session_open(summary.clone());
            assert!(
                state.open_sessions[idx].folded.is_empty(),
                "fresh session starts fully folded"
            );
            // Persisting an untouched session must not write anything.
            state.persist_session_folds(idx);
            assert!(!folds_path.exists(), "no toggles, no file");

            // The user opens the thinking block; that's the only state
            // worth persisting.
            state.open_sessions[idx].folded.insert("a1:0".into());
            state.persist_session_folds(idx);
            assert!(folds_path.exists(), "toggle divergence must save");
            summary
        };

        // A fresh app run against the same config dir restores the fold.
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            fold_store: crate::fold_store::FoldStore::load_from(Some(folds_path)),
            ..Default::default()
        };
        state.refresh();
        let idx = state.ensure_session_open(summary);
        assert!(
            state.open_sessions[idx].folded.contains("a1:0"),
            "opened fold must survive the restart"
        );
        assert!(
            state.open_sessions[idx].folded_persisted.contains("a1:0"),
            "and count as persisted until toggled again"
        );

        fs::remove_dir_all(&home).ok();
        fs::remove_dir_all(&folds).ok();
    }

    /// The terminal panel's open state persists across restarts per
    /// session: toggling it open writes to flags.json, a fresh state
    /// loading the same store restores the panel, and closing it
    /// removes the entry. Untouched sessions store nothing.
    #[test]
    fn terminal_state_persists_across_restart() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("aig-term-state-{nanos}"));
        let dir = home.join(".claude/projects/-home-u-proj");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("s1.jsonl"),
            concat!(
                r#"{"type":"assistant","sessionId":"s1","uuid":"a1","cwd":"/home/u/proj","message":{"role":"assistant","content":[{"type":"text","text":"hi"}]}}"#,
                "\n",
            ),
        )
        .unwrap();
        let flags = std::env::temp_dir().join(format!("aig-term-file-{nanos}"));
        let flags_path = flags.join("flags.json");

        let summary = {
            let mut state = AigState {
                paths: ClaudePaths::with_home(&home),
                terminal_store: crate::flag_store::FlagStore::load_from(Some(flags_path.clone())),
                ..Default::default()
            };
            state.refresh();
            let summary = state.index.projects[0].sessions[0].clone();
            let idx = state.ensure_session_open(summary.clone());
            assert!(
                !state.open_sessions[idx].terminal_open,
                "a never-toggled panel starts closed"
            );
            // Persisting an untouched session must not write anything.
            state.persist_session_terminal(idx);
            assert!(!flags_path.exists(), "no toggle, no file");

            // The user opens the panel.
            state.open_sessions[idx].terminal_open = true;
            state.persist_session_terminal(idx);
            assert!(flags_path.exists(), "the open toggle must save");
            summary
        };

        // A fresh app run against the same config dir restores the panel.
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            terminal_store: crate::flag_store::FlagStore::load_from(Some(flags_path.clone())),
            ..Default::default()
        };
        state.refresh();
        let idx = state.ensure_session_open(summary);
        assert!(
            state.open_sessions[idx].terminal_open,
            "an open terminal panel must survive the restart"
        );

        // Closing the panel removes the entry — nothing lingers on disk.
        state.open_sessions[idx].terminal_open = false;
        state.persist_session_terminal(idx);
        let reloaded = crate::flag_store::FlagStore::load_from(Some(flags_path.clone()));
        assert!(
            !reloaded.get(state.open_sessions[idx].summary.session_id.as_str()),
            "a closed panel must not linger on disk"
        );

        fs::remove_dir_all(&home).ok();
        fs::remove_dir_all(&flags).ok();
    }

    /// Opening a session that is running live (a resumed chat keeps the
    /// same session id) must switch to the live chat instead of opening a
    /// second, duplicate view of the same transcript.
    #[cfg(unix)] // needs a unix-y spawnable stand-in for claude (/bin/cat)
    #[test]
    fn open_session_switches_to_live_chat_for_same_conversation() {
        let home = fixture_home();
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        let summary = state.index.projects[0].sessions[0].clone();

        // A live chat continuing that session (the session id arrives via
        // the SessionStarted event; set directly here).
        let chat = crate::chat::ChatTab::start(
            aig_ipc::DriverOptions {
                claude_path: Some(std::path::PathBuf::from("/bin/cat")),
                cwd: Some(home.clone()),
                ..Default::default()
            },
            "↻ test".into(),
        )
        .expect("chat stand-in failed to spawn");
        state.chats.push(chat);
        state.chats[0].session_id = Some(summary.session_id.clone());

        state.open_session(summary);
        assert_eq!(state.active_chat, Some(0), "must switch to the live chat");
        assert_eq!(state.active_session, None);
        assert!(
            state.open_sessions.is_empty(),
            "no duplicate replay tab for a live conversation"
        );

        // A different session still opens its replay tab.
        state.open_session(aig_core::SessionSummary {
            session_id: "other".into(),
            file_path: home.join(".claude/projects/-home-u-proj/s1.jsonl"),
            ..Default::default()
        });
        assert_eq!(state.active_session, Some(0));
        assert_eq!(state.open_sessions.len(), 1);
        assert_eq!(state.active_chat, Some(0), "the chat stays open");

        state.chats[0].stop();
        fs::remove_dir_all(&home).ok();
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

    /// Watched-session growth queues exactly one attention event per edge:
    /// the first refresh that sees the growth records it, subsequent
    /// refreshes of the same (still-unseen) state don't re-queue.
    #[test]
    fn session_growth_queues_one_attention_event_per_edge() {
        let home = fixture_home();
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        let summary = state.index.projects[0].sessions[0].clone();
        state.open_session(summary);
        // Watch it out of view: attention (and notifications) only apply
        // to sessions the user is not currently looking at.
        state.active_session = None;
        state.active_chat = None;
        assert!(state.attention_events.is_empty());

        let file = home.join(".claude/projects/-home-u-proj/s1.jsonl");
        let mut text = fs::read_to_string(&file).unwrap();
        text.push_str(concat!(
            r#"{"type":"assistant","sessionId":"s1","uuid":"a1","message":{"role":"assistant","model":"m","content":[{"type":"text","text":"answer"}]}}"#,
            "\n",
        ));
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&file, &text).unwrap();

        state.refresh();
        assert_eq!(state.attention_events.len(), 1, "growth = one event");
        assert_eq!(
            state.attention_events[0].1,
            "session grew while out of view"
        );

        // Same out-of-view state again: no second notification edge.
        state.refresh();
        assert_eq!(
            state.attention_events.len(),
            1,
            "already-attending sessions don't re-queue"
        );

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

    /// Detached chats (roadmap 26): detaching keeps the driver-backed chat
    /// running in the background (no tab, no active view), opening the
    /// session again reattaches it as a tab, and an explicit close is the
    /// only thing that stops the driver. Close keeps indices coherent.
    #[cfg(unix)]
    #[test]
    fn detached_chats_keep_running_and_reattach() {
        let home = fixture_home();
        let summary = {
            let mut state = AigState {
                paths: ClaudePaths::with_home(&home),
                ..Default::default()
            };
            state.refresh();
            state.index.projects[0].sessions[0].clone()
        };

        // A stand-in that ignores the CLI arguments and reads stdin until
        // it closes — unlike /bin/cat (which exits on the unknown
        // --options), this stays Running so detach/stop is observable.
        let script_dir = std::env::temp_dir().join(format!("aig-detach-{}", std::process::id()));
        fs::create_dir_all(&script_dir).unwrap();
        let script = script_dir.join("standin");
        fs::write(&script, "#!/bin/sh\nwhile IFS= read -r line; do :; done\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }

        let opts = aig_ipc::DriverOptions {
            claude_path: Some(script.clone()),
            ..Default::default()
        };
        let mut chat = crate::chat::ChatTab::start(opts, "live · one".into()).unwrap();
        chat.session_id = Some("s1".into());
        chat.busy = true;
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        state.chats.push(chat);
        state.chats.push(
            crate::chat::ChatTab::start(
                aig_ipc::DriverOptions {
                    claude_path: Some(script.clone()),
                    ..Default::default()
                },
                "live · two".into(),
            )
            .unwrap(),
        );
        state.active_chat = Some(0);

        // Detach: still in the state, driver alive, but no active view.
        state.detach_chat(0);
        assert_eq!(state.active_chat, None, "detached chat is not a view");
        assert!(state.chats[0].detached);
        assert_eq!(
            state.chats[0].driver.state(),
            aig_ipc::DriverState::Running,
            "detaching must not stop the CLI"
        );

        // Opening the session the detached chat owns reattaches it.
        state.open_session(summary);
        assert!(!state.chats[0].detached, "open_session reattaches");
        assert_eq!(state.active_chat, Some(0));

        // Closing is index-coherent: the tab after the closed one shifts.
        state.detach_chat(1);
        state.close_chat(1);
        assert_eq!(state.chats.len(), 1);
        assert_eq!(state.active_chat, Some(0));

        state.chats[0].stop();
        state.chats.clear();
        fs::remove_dir_all(&home).ok();
        fs::remove_dir_all(&script_dir).ok();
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
        run_search_blocking(&mut state);
        assert_eq!(state.search_results.len(), 1);
        let hit = &state.search_results[0];
        assert_eq!(hit.role, "user");
        assert_eq!(hit.session.session_id, "s1");
        assert_eq!(hit.entry_uuid, "u1", "hit must locate its transcript entry");
        assert!(hit.snippet.to_lowercase().contains("first question"));

        // A single absent token: multi-word queries are tokenized, so a
        // hyphenated "nonexistent-thing" would match docs containing
        // either word — a genuinely absent token is the no-hit case.
        state.search_query = "zzqnonexistentqzz".into();
        run_search_blocking(&mut state);
        assert!(state.search_results.is_empty());

        // Query-language syntax typed unintentionally falls back to a
        // literal phrase search instead of erroring out.
        state.search_query = "first (question".into();
        run_search_blocking(&mut state);
        assert_eq!(
            state.search_results.len(),
            1,
            "literal fallback for bad syntax"
        );

        state.search_query = "   ".into();
        run_search_blocking(&mut state);
        assert!(state.search_results.is_empty());

        fs::remove_dir_all(&home).ok();
    }

    /// Search covers both backends (§15.4 step 5): the combined
    /// session universe includes opencode service sessions, and worker
    /// replies map back through the opencode list — unknown ids drop.
    #[test]
    fn search_covers_opencode_sessions() {
        let home = fixture_home();
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        assert!(
            !state.index.projects.is_empty(),
            "fixture must produce claude sessions"
        );

        state.opencode_projects = vec![ProjectInfo {
            path: PathBuf::from("/home/u/ocproj"),
            dir_name: "ocproj".into(),
            sessions: vec![SessionSummary {
                file_path: PathBuf::from("opencode://oc_s1"),
                session_id: "oc_s1".into(),
                backend: aig_core::Backend::Opencode,
                project_path: Some(PathBuf::from("/home/u/ocproj")),
                title: "oc session".into(),
                modified: Some(std::time::SystemTime::now()),
                ..Default::default()
            }],
        }];

        // The combined universe sees both backends.
        let all = state.all_session_summaries();
        assert!(all.iter().any(|s| s.session_id == "oc_s1"));
        assert!(all
            .iter()
            .any(|s| s.backend == aig_core::Backend::Claude && s.session_id == "s1"));

        // Worker replies map back through the opencode list too.
        state.search_query = "needle".into();
        state.apply_search_reply(
            "needle".into(),
            Ok(vec![aig_search::SearchDoc {
                session_id: "oc_s1".into(),
                entry_uuid: "msg_1".into(),
                role: "assistant".into(),
                snippet: "a <mark>needle</mark> in the service".into(),
                timestamp_ms: 0,
            }]),
        );
        assert_eq!(state.search_results.len(), 1);
        let hit = &state.search_results[0];
        assert_eq!(hit.session.session_id, "oc_s1");
        assert_eq!(hit.session.backend, aig_core::Backend::Opencode);
        assert_eq!(hit.entry_uuid, "msg_1");

        // Sessions the UI no longer knows (deleted elsewhere) drop
        // instead of surfacing half-mapped hits.
        state.apply_search_reply(
            "needle".into(),
            Ok(vec![aig_search::SearchDoc {
                session_id: "gone".into(),
                entry_uuid: "x".into(),
                role: "user".into(),
                snippet: String::new(),
                timestamp_ms: 0,
            }]),
        );
        assert!(state.search_results.is_empty());

        fs::remove_dir_all(&home).ok();
    }

    /// Search filters: project, role and model restrict the hits; date
    /// presets produce sane since bounds.
    #[test]
    fn search_filters_project_role_model() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("aig-filter-test-{nanos}"));
        for (dir, session, _cwd, line) in [
            (
                "-home-u-alpha",
                "s1",
                "/home/u/alpha",
                r#"{"type":"user","sessionId":"s1","uuid":"u1","cwd":"/home/u/alpha","timestamp":"2026-11-20T10:00:00.000Z","message":{"role":"user","content":"needle from the user"}}"#,
            ),
            (
                "-home-u-beta",
                "s2",
                "/home/u/beta",
                r#"{"type":"assistant","sessionId":"s2","uuid":"a1","cwd":"/home/u/beta","timestamp":"2026-11-20T10:05:00.000Z","message":{"role":"assistant","model":"claude-sonnet-4-5","content":[{"type":"text","text":"needle answered by the model"}]}}"#,
            ),
        ] {
            let dir = home.join(".claude/projects").join(dir);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(format!("{session}.jsonl")), format!("{line}\n")).unwrap();
        }
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        assert_eq!(state.index.projects.len(), 2);

        state.search_query = "needle".into();
        run_search_blocking(&mut state);
        assert_eq!(state.search_results.len(), 2, "unfiltered");

        state.search_filter_project = Some("/home/u/alpha".into());
        run_search_blocking(&mut state);
        assert_eq!(state.search_results.len(), 1);
        assert_eq!(state.search_results[0].session.session_id, "s1");

        state.search_filter_project = None;
        state.search_filter_role = Some("assistant".into());
        run_search_blocking(&mut state);
        assert_eq!(state.search_results.len(), 1);
        assert_eq!(state.search_results[0].session.session_id, "s2");

        state.search_filter_role = None;
        state.search_filter_model = Some("claude-sonnet-4-5".into());
        run_search_blocking(&mut state);
        assert_eq!(state.search_results.len(), 1);
        assert_eq!(state.search_results[0].session.session_id, "s2");

        state.search_filter_model = None;
        run_search_blocking(&mut state);
        assert_eq!(state.search_results.len(), 2);

        // Date presets: 0 is unbounded, the rest grow monotonically.
        assert_eq!(state.search_since_ms(), None);
        let day = {
            state.search_date_preset = 1;
            state.search_since_ms().unwrap()
        };
        let week = {
            state.search_date_preset = 2;
            state.search_since_ms().unwrap()
        };
        let month = {
            state.search_date_preset = 3;
            state.search_since_ms().unwrap()
        };
        assert!(
            day > week && week > month,
            "presets must widen: {day} > {week} > {month}"
        );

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
        run_search_blocking(&mut state);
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

    /// Sticky tool navigation: ↑/↓ walk the tool-call landmarks in order,
    /// each jump highlights + queues the scroll and opens the target's
    /// collapsible blocks; stepping back before the first clears the
    /// highlight. Plain-text turns are not landmarks.
    #[test]
    fn jump_to_tool_walks_landmarks() {
        let lines = [
            r#"{"type":"user","sessionId":"s1","uuid":"u1","message":{"role":"user","content":"first question"}}"#,
            r#"{"type":"assistant","sessionId":"s1","uuid":"a1","message":{"role":"assistant","content":[{"type":"text","text":"hi"},{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"x"}}]}}"#,
            r#"{"type":"user","sessionId":"s1","uuid":"u2","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"out"}]}}"#,
            r#"{"type":"assistant","sessionId":"s1","uuid":"a2","message":{"role":"assistant","content":[{"type":"text","text":"all done"}]}}"#,
            r#"{"type":"assistant","sessionId":"s1","uuid":"a3","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hm"},{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"ls"}}]}}"#,
        ];
        let bytes: Vec<u8> = lines
            .iter()
            .flat_map(|l| l.as_bytes().iter().copied().chain(std::iter::once(b'\n')))
            .collect();
        let mut s = OpenSession {
            entries: aig_core::sessions::parse_transcript_bytes(&bytes),
            ..Default::default()
        };

        s.jump_to_tool(true);
        assert_eq!(s.highlight.as_deref(), Some("a1"), "first landmark");
        assert_eq!(s.tool_cursor, Some(0));
        assert!(
            s.folded.contains("a1:1"),
            "the landed-on tool card must be opened (collapsibles default folded)"
        );
        assert!(s.jump_pending);

        s.jump_to_tool(true);
        assert_eq!(
            s.highlight.as_deref(),
            Some("u2"),
            "tool results are landmarks"
        );
        s.jump_to_tool(true);
        assert_eq!(
            s.highlight.as_deref(),
            Some("a3"),
            "a2 (plain text) is skipped"
        );

        // Clamped at the last landmark.
        s.jump_to_tool(true);
        assert_eq!(s.highlight.as_deref(), Some("a3"));
        assert_eq!(s.tool_cursor, Some(2));

        // Walking back lands on the previous landmark each step, and
        // before the first the highlight clears.
        s.jump_to_tool(false);
        assert_eq!(s.highlight.as_deref(), Some("u2"));
        s.jump_to_tool(false);
        s.jump_to_tool(false);
        assert_eq!(s.highlight, None, "stepping before the first clears");

        // No tool calls at all: navigation is a no-op.
        let mut plain = OpenSession {
            entries: aig_core::sessions::parse_transcript_bytes(
                b"{\"type\":\"user\",\"sessionId\":\"s9\",\"uuid\":\"u1\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
            ),
            ..Default::default()
        };
        plain.jump_to_tool(true);
        assert_eq!(plain.highlight, None);
    }

    /// About-tab cache management: a rebuild request flags the UI
    /// state, and the worker's trailing Stats reply clears the flag and
    /// fills the (sessions, docs) counters.
    #[test]
    fn rebuild_search_index_reports_stats() {
        let home = fixture_home();
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        assert!(!state.index.projects.is_empty(), "fixture session indexed");

        assert!(state.search_stats.is_none());
        state.rebuild_search_index();
        assert!(state.search_rebuilding, "flag set while in flight");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while state.search_rebuilding {
            state.poll_search();
            assert!(
                std::time::Instant::now() < deadline,
                "rebuild never answered"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let (sessions, docs) = state.search_stats.expect("stats applied");
        assert_eq!(sessions, 1, "one session in the fixture");
        assert!(docs >= 1, "its entry is indexed");

        fs::remove_dir_all(&home).ok();
    }

    /// Custom themes (§9): scanning a themes dir, selection resolution
    /// and fallback, and the mtime-based change detection that drives
    /// hot reload.
    #[test]
    fn custom_themes_scan_select_and_hot_reload() {
        let dir =
            std::env::temp_dir().join(format!("aig-themes-{}-{}", std::process::id(), line!()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("zeta.toml"),
            "name = \"Zeta\"\naccent = \"#268bd2\"\n",
        )
        .unwrap();
        fs::write(dir.join("alpha.toml"), "name = \"Alpha\"\ndark = false\n").unwrap();
        // Not a theme file: ignored.
        fs::write(dir.join("notes.txt"), "hello").unwrap();

        let mut state = AigState {
            custom_themes: AigState::scan_dir(&dir),
            ..Default::default()
        };
        // Sorted by display name, non-TOML skipped.
        assert_eq!(
            state
                .custom_themes
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Alpha", "Zeta"]
        );

        // Selection resolves to the custom theme…
        state.selected_custom_theme = Some("Zeta".into());
        let th = state.selected_theme();
        assert_eq!(th.name, "Zeta");
        assert_eq!(th.accent, aig_render::parse_color("268bd2").unwrap());
        // …falls back to the builtin when the name is unknown…
        state.selected_custom_theme = Some("gone".into());
        assert_eq!(state.selected_theme().name, state.theme_pref.theme().name);
        // …and to the builtin with no selection at all.
        state.selected_custom_theme = None;
        assert_eq!(state.selected_theme(), state.theme_pref.theme());

        // No change since the scan.
        assert!(!AigState::dir_changed(&dir, &state.custom_themes));

        // Edit a file (different mtime, and the same on coarse clocks:
        // different size) → change detected; rescan picks it up.
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(
            dir.join("alpha.toml"),
            "name = \"Alpha\"\ndark = false\nbg = \"#ffffff\"\n",
        )
        .unwrap();
        assert!(AigState::dir_changed(&dir, &state.custom_themes));
        state.custom_themes = AigState::scan_dir(&dir);
        assert!(!AigState::dir_changed(&dir, &state.custom_themes));
        assert_eq!(
            state.custom_themes[0].theme.bg,
            aig_render::parse_color("ffffff").unwrap()
        );

        fs::remove_dir_all(&dir).ok();
    }

    /// A temp home with two REAL project dirs and one session in each
    /// (project identity comes from the transcript's `cwd` field), plus
    /// a local-scope MCP server registered for the "beta" project in
    /// `~/.claude.json` — the shape `claude mcp add` writes.
    fn fixture_two_projects() -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        let home = std::env::temp_dir().join(format!(
            "aig-two-projects-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let proj_a = home.join("work/alpha");
        let proj_b = home.join("work/beta");
        fs::create_dir_all(&proj_a).unwrap();
        fs::create_dir_all(&proj_b).unwrap();
        for (enc, sid, cwd) in [("alpha-enc", "s-a", &proj_a), ("beta-enc", "s-b", &proj_b)] {
            let dir = home.join(".claude/projects").join(enc);
            fs::create_dir_all(&dir).unwrap();
            // serde_json builds the line so the cwd path is properly
            // escaped on every platform (backslashes on Windows).
            let line = serde_json::json!({
                "type": "user",
                "sessionId": sid,
                "uuid": "u1",
                "cwd": cwd,
                "message": {"role": "user", "content": "q"},
            });
            fs::write(dir.join(format!("{sid}.jsonl")), format!("{line}\n")).unwrap();
        }
        // claude.json keys project entries by the plain project path —
        // same escaping concern, so build it with serde_json too.
        let mut projects = serde_json::Map::new();
        projects.insert(
            proj_b.display().to_string(),
            serde_json::json!({
                "mcpServers": {
                    "outlook-classic": {"type": "stdio", "command": "npx", "args": ["-y", "s"]}
                }
            }),
        );
        fs::write(
            home.join(".claude.json"),
            serde_json::json!({ "projects": projects }).to_string(),
        )
        .unwrap();
        (home, proj_a, proj_b)
    }

    /// The per-project scan follows the OPEN view: opening a session in
    /// beta must switch `active_project_path` to beta (not whichever
    /// project sorts first) and the next ecosystem sync must surface
    /// beta's local-scope MCP server.
    #[test]
    fn ecosystem_scan_follows_open_session_project() {
        let (home, proj_a, proj_b) = fixture_two_projects();
        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        let session_of = |state: &AigState, id: &str| {
            state
                .index
                .projects
                .iter()
                .flat_map(|p| p.sessions.iter())
                .find(|s| s.session_id == id)
                .expect("fixture session in the index")
                .clone()
        };

        // Open alpha: the scan follows the open view, so beta's
        // local-scope server must NOT be visible.
        state.open_session(session_of(&state, "s-a"));
        assert_eq!(
            state.active_project_path().as_deref(),
            Some(proj_a.as_path())
        );
        state.sync_ecosystem_project();
        assert_eq!(state.eco_project.as_deref(), Some(proj_a.as_path()));
        assert!(
            !state
                .ecosystem
                .mcp
                .iter()
                .any(|m| m.name == "outlook-classic"),
            "beta's local server must not leak into alpha's scan"
        );

        // Open beta: the sync notices the project change and rescans —
        // the local-scope server appears.
        state.open_session(session_of(&state, "s-b"));
        assert_eq!(
            state.active_project_path().as_deref(),
            Some(proj_b.as_path())
        );
        state.sync_ecosystem_project();
        let server = state
            .ecosystem
            .mcp
            .iter()
            .find(|m| m.name == "outlook-classic")
            .expect("local-scope server visible once its project is open");
        assert_eq!(server.source, aig_core::ecosystem::Source::Local);
        // Unchanged project → no rescan (the tracked path matches).
        let before: Vec<String> = state.ecosystem.mcp.iter().map(|m| m.name.clone()).collect();
        state.sync_ecosystem_project();
        let after: Vec<String> = state.ecosystem.mcp.iter().map(|m| m.name.clone()).collect();
        assert_eq!(after, before);

        fs::remove_dir_all(&home).ok();
    }
}
