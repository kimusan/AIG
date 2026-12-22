//! UI strings (roadmap 30): English and Korean in one type-checked
//! table — a missing or extra string is a compile error, not a runtime
//! surprise. `Strings` holds plain `&'static str` fields plus small
//! methods for the few parameterized (counts, plurals) strings; call
//! sites go through [`crate::state::AigState::t`] (or the equivalent
//! on `ChatTab`'s callers), so the language follows the persisted
//! preference everywhere at once.

/// UI language. Default: detected from the system locale (Korean
/// locales start with "ko"), falling back to English.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    En,
    Ko,
}

impl Lang {
    pub fn key(&self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Ko => "ko",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "ko" => Lang::Ko,
            _ => Lang::En,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Ko => "한국어",
        }
    }

    /// The strings table for this language.
    pub fn strings(&self) -> &'static Strings {
        match self {
            Lang::En => &EN,
            Lang::Ko => &KO,
        }
    }

    /// System-locale detection: LANG/LC_ALL/LC_MESSAGES starting with
    /// "ko" selects Korean; anything else (or none set) is English.
    pub fn detect() -> Self {
        let lang = std::env::var("LANG")
            .or_else(|_| std::env::var("LC_ALL"))
            .or_else(|_| std::env::var("LC_MESSAGES"))
            .unwrap_or_default();
        Self::detect_from(&lang)
    }

    /// Pure core of [`Self::detect`] (tests pass locale strings):
    /// Korean locales start with "ko", everything else is English.
    pub fn detect_from(locale: &str) -> Self {
        if locale.to_ascii_lowercase().starts_with("ko") {
            Lang::Ko
        } else {
            Lang::En
        }
    }
}

/// All static UI strings. Fields are grouped by surface (top bar,
/// welcome, dialogs, …); methods cover parameterized strings.
#[derive(Debug)]
pub struct Strings {
    pub lang: Lang,
    // --- top bar / status bar ---
    pub new_chat: &'static str,
    pub preferences: &'static str,
    pub refresh: &'static str,
    pub sessions_header: &'static str,
    pub cli_found: &'static str,
    pub cli_not_found: &'static str,
    // --- welcome ---
    pub welcome_tagline: &'static str,
    pub welcome_no_sessions: &'static str,
    pub welcome_pick: &'static str,
    pub open_dashboard: &'static str,
    pub open_dashboard_hint: &'static str,
    // --- split view ---
    pub split_note: &'static str,
    pub exit_split: &'static str,
    // --- compare picker ---
    pub compare_with: &'static str,
    // --- command palette ---
    pub command_palette: &'static str,
    pub palette_hint: &'static str,
    pub no_matches: &'static str,
    // --- close-running-chat dialog ---
    pub close_running_chat: &'static str,
    pub close_confirm_explain: &'static str,
    pub detach_keep_running: &'static str,
    pub stop_and_close: &'static str,
    pub cancel: &'static str,
    // --- new-chat dialog ---
    pub new_live_chat: &'static str,
    pub project_folder: &'static str,
    pub browse: &'static str,
    pub browse_hint: &'static str,
    pub choose_folder_title: &'static str,
    pub known_projects: &'static str,
    pub use_this_folder: &'static str,
    pub cli_config_note: &'static str,
    pub cli_not_on_path: &'static str,
    pub start: &'static str,
    // --- tab bar ---
    pub background: &'static str,
    pub hover_close: &'static str,
    pub hover_stop_close: &'static str,
    pub hover_session_attention: &'static str,
    pub hover_chat_attention: &'static str,
    pub hover_bg_open_running: &'static str,
    pub hover_bg_open_finished: &'static str,
    // --- sidebar: session browser ---
    pub sidebar_sessions: &'static str,
    pub sidebar_search: &'static str,
    pub no_sessions_found: &'static str,
    pub search_hint: &'static str,
    pub find: &'static str,
    pub filter_in: &'static str,
    pub filter_from: &'static str,
    pub filter_model: &'static str,
    pub filter_when: &'static str,
    pub all_projects: &'static str,
    pub any_role: &'static str,
    pub any_model: &'static str,
    /// Date-range presets, by index (0 = any time). The search stores
    /// only the index, so translations never invalidate saved filters.
    pub date_presets: &'static [&'static str],
    pub type_a_query: &'static str,
    pub searching: &'static str,
    pub live_badge: &'static str,
    pub new_badge: &'static str,
    // --- command palette items ---
    pub pal_new_chat: &'static str,
    pub pal_new_chat_hint: &'static str,
    pub pal_preferences: &'static str,
    pub pal_preferences_hint: &'static str,
    pub pal_toggle_theme: &'static str,
    pub pal_refresh: &'static str,
    pub pal_refresh_hint: &'static str,
    pub pal_dashboard: &'static str,
    pub pal_dashboard_hint: &'static str,
    pub pal_new_chat_in_hint: &'static str,
    // --- dashboard ---
    pub dashboard: &'static str,
    pub projects: &'static str,
    pub cost_per_day: &'static str,
    pub tool_usage: &'static str,
    pub stat_spend: &'static str,
    pub stat_tokens_in: &'static str,
    pub stat_tokens_out: &'static str,
    pub stat_code_lines: &'static str,
    pub no_tool_calls: &'static str,
    pub no_projects_found: &'static str,
    pub no_cost_data: &'static str,
    // --- session view (replay) ---
    pub resume_hint: &'static str,
    pub resume_btn: &'static str,
    pub resume_hover: &'static str,
    pub enter_to_send: &'static str,
    pub attach_image: &'static str,
    pub remove_attachment: &'static str,
    pub session_menu: &'static str,
    pub delete_session: &'static str,
    /// Sidebar section header for the opencode backend's sessions.
    pub opencode_section: &'static str,
    /// opencode session composer hint.
    pub oc_prompt_hint: &'static str,
    /// opencode permission card title.
    pub oc_permission_title: &'static str,
    /// "Always allow" answer on the opencode permission card.
    pub allow_always: &'static str,
    pub allow_always_hint: &'static str,
    /// opencode question form card: the banner above a pending form
    /// (a question the agent asked mid-turn).
    pub oc_question_title: &'static str,
    /// Placeholder in a form field's free-text answer box.
    pub oc_form_custom_hint: &'static str,
    /// Submit button on the question form card.
    pub oc_form_submit: &'static str,
    /// Hover for Submit.
    pub oc_form_submit_hint: &'static str,
    /// Hover for Submit while some field is unanswered.
    pub oc_form_submit_blocked: &'static str,
    /// Dismiss button on the question form card.
    pub oc_form_dismiss: &'static str,
    /// Hover for Dismiss.
    pub oc_form_dismiss_hint: &'static str,
    /// New-chat dialog: the single Start button starts on the selected
    /// backend. The choice row only appears when both backends are
    /// installed; with one backend there is nothing to choose.
    pub backend_label: &'static str,
    /// Brand tag for claude sessions/choice (the opencode brand reuses
    /// [`Strings::opencode_section`]).
    pub backend_claude: &'static str,
    /// New-chat dialog: what starting on the claude backend does.
    pub claude_start_hint: &'static str,
    /// New-chat dialog: start a chat on the opencode service instead.
    pub oc_start_hint: &'static str,
    pub delete_permanent: &'static str,
    /// Same warning, for opencode sessions (no file — the session lives
    /// in the opencode service's database).
    pub delete_permanent_oc: &'static str,
    pub delete_live_refused: &'static str,
    pub fold_all: &'static str,
    pub fold_all_hint: &'static str,
    pub unfold_all: &'static str,
    pub export_btn: &'static str,
    pub export_hint: &'static str,
    pub export_title: &'static str,
    pub fork_btn: &'static str,
    pub fork_hint: &'static str,
    pub compare_btn: &'static str,
    pub compare_hint: &'static str,
    pub prev_tool: &'static str,
    pub next_tool: &'static str,
    pub jump_prev_tool: &'static str,
    pub jump_next_tool: &'static str,
    pub annotations_btn_hint: &'static str,
    /// Terminal panel toggle (session toolbar) and its content.
    pub terminal_btn: &'static str,
    pub terminal_btn_hint: &'static str,
    pub terminal_empty: &'static str,
    pub terminal_loading: &'static str,
    pub terminal_jump_hint: &'static str,
    pub turn_error_title: &'static str,
    pub minimap_hint: &'static str,
    pub notes_group_hint: &'static str,
    pub remove_bookmark: &'static str,
    pub add_bookmark: &'static str,
    pub remove_bookmark_a11y: &'static str,
    pub notes_title: &'static str,
    pub notes_hint: &'static str,
    pub bookmarks_title: &'static str,
    pub jump_to_message: &'static str,
    pub subagent_trace: &'static str,
    pub midturn_note: &'static str,
    pub unknown_block: &'static str,
    // --- live chat ---
    pub detach_hint: &'static str,
    pub detach_a11y: &'static str,
    pub tokens_in_short: &'static str,
    pub msg_hint: &'static str,
    pub running: &'static str,
    pub send: &'static str,
    pub interrupt: &'static str,
    pub permission_title: &'static str,
    pub permission_input: &'static str,
    pub allow: &'static str,
    pub allow_hint: &'static str,
    pub deny: &'static str,
    pub deny_hint: &'static str,
    // --- preferences (ecosystem inspector) ---
    /// Top-level section names, by index; `prefs_section` relies on
    /// the order: General, Claude, opencode, Theme, About.
    pub prefs_sections: &'static [&'static str],
    /// Claude ecosystem subtab names, by index; `prefs_tab` (within
    /// the Claude section) relies on the order.
    pub prefs_tabs: &'static [&'static str],
    /// opencode ecosystem subtab names, by index (within the opencode
    /// section): Agents, Models, Commands, MCP, Plugins, Config.
    pub oc_tabs: &'static [&'static str],
    /// Empty-state notes for the opencode ecosystem tabs.
    pub oc_no_agents: &'static str,
    pub oc_no_models: &'static str,
    pub oc_no_commands: &'static str,
    pub oc_no_mcp: &'static str,
    pub oc_no_plugins: &'static str,
    /// opencode section: the catalogues are being fetched right now
    /// (shown instead of the empty notes on the first load).
    pub oc_fetching: &'static str,
    /// An opencode session's initial transcript load (spinner + note
    /// in place of the transcript while it downloads).
    pub oc_loading_session: &'static str,
    /// Windowed opencode transcripts: the transcript-top sentinel
    /// button that fetches the next-older page.
    pub oc_load_older: &'static str,
    /// Windowed opencode transcripts: the sentinel's spinner state
    /// while an older page downloads.
    pub oc_loading_older: &'static str,
    /// Sidebar: an opencode session scan is in flight (spinner note
    /// under the section label — the first scan can take seconds).
    pub oc_scanning: &'static str,
    /// New Chat dialog / status bar: an opencode session creation is
    /// in flight (several CLI process boots on Windows).
    pub oc_creating: &'static str,
    /// opencode Config tab note: how the provenance chain reads.
    pub oc_config_hint: &'static str,
    /// opencode Models tab: the model a new turn would use.
    pub oc_default_model: &'static str,
    /// opencode Models tab: context/output limit line prefixes.
    pub oc_model_limit: &'static str,
    /// opencode Models tab: named reasoning-effort presets label.
    pub oc_variants: &'static str,
    /// opencode session-toolbar Compact button (native /compact).
    pub oc_compact: &'static str,
    pub oc_compact_hint: &'static str,
    pub prefs_title: &'static str,
    pub theme_hint: &'static str,
    pub dark_label: &'static str,
    pub light_label: &'static str,
    pub custom_themes: &'static str,
    pub custom_themes_hint: &'static str,
    pub no_custom_themes: &'static str,
    pub export_theme: &'static str,
    pub export_theme_hint: &'static str,
    pub open_themes_folder: &'static str,
    pub open_themes_folder_hint: &'static str,
    pub app_section: &'static str,
    pub desktop_notifications: &'static str,
    pub desktop_notifications_hint: &'static str,
    pub text_size: &'static str,
    pub smaller_text: &'static str,
    pub larger_text: &'static str,
    pub back_to_100: &'static str,
    pub reset: &'static str,
    pub text_scale_hint: &'static str,
    pub keep_in_tray: &'static str,
    pub keep_in_tray_hint: &'static str,
    /// Note under the close-to-tray preference on platforms where a
    /// window cannot be hidden (Wayland): close destroys the window and
    /// Show re-creates it.
    pub keep_in_tray_wayland_note: &'static str,
    pub system_tray: &'static str,
    pub tray_active: &'static str,
    pub tray_active_hint: &'static str,
    pub tray_starting: &'static str,
    pub tray_unavailable_hint: &'static str,
    pub settings_stored_in: &'static str,
    pub transcript_section: &'static str,
    pub hide_system: &'static str,
    pub hide_system_hint: &'static str,
    pub hide_thinking: &'static str,
    pub hide_thinking_hint: &'static str,
    pub hide_results: &'static str,
    pub hide_results_hint: &'static str,
    pub hide_commands: &'static str,
    pub hide_commands_hint: &'static str,
    pub general_footnote: &'static str,
    pub effective_model: &'static str,
    pub model_note: &'static str,
    pub test_model: &'static str,
    pub test_model_hint: &'static str,
    pub testing: &'static str,
    pub no_model_override: &'static str,
    pub model_sources_checked: &'static str,
    pub models_seen_in_sessions: &'static str,
    pub no_models_in_sessions_found: &'static str,
    pub no_skills_found: &'static str,
    pub preview: &'static str,
    pub preview_hint: &'static str,
    pub open_file: &'static str,
    pub open_file_hint: &'static str,
    pub no_mcp_found: &'static str,
    pub check_connections: &'static str,
    pub check_connections_hint: &'static str,
    pub mcp_connected: &'static str,
    pub mcp_pending: &'static str,
    pub mcp_not_checked: &'static str,
    pub no_plugins_found: &'static str,
    pub no_commands_found: &'static str,
    pub no_subagents_found: &'static str,
    pub no_hooks_found: &'static str,
    pub mcp_note: &'static str,
    pub mcp_live_session: &'static str,
    pub mcp_no_tools: &'static str,
    pub commands_note: &'static str,
    pub hooks_configured: &'static str,
    pub hooks_recent_activity: &'static str,
    pub hooks_recent_hint: &'static str,
    pub no_hook_runs: &'static str,
    pub hook_output: &'static str,
    pub statusline: &'static str,
    pub no_statusline: &'static str,
    pub statusline_no_command: &'static str,
    pub run_preview: &'static str,
    pub preview_first_render: &'static str,
    pub perm_scope_gone: &'static str,
    pub user_settings_label: &'static str,
    pub user_settings_combo: &'static str,
    pub perm_gone: &'static str,
    pub perm_allow_list: &'static str,
    pub perm_ask_list: &'static str,
    pub perm_deny_list: &'static str,
    pub no_rules: &'static str,
    pub remove_rule: &'static str,
    pub add_rule: &'static str,
    pub add_rule_hint: &'static str,
    pub add_btn: &'static str,
    pub saving_will_change: &'static str,
    pub save: &'static str,
    pub revert: &'static str,
    pub unsaved_changes: &'static str,
    pub reset_draft: &'static str,
    pub unchanged: &'static str,
    pub settings_merged_note: &'static str,
    pub settings_provenance: &'static str,
    pub settings_provenance_hint: &'static str,
    pub scope_user: &'static str,
    pub scope_project: &'static str,
    pub scope_local: &'static str,
    pub edit_user_settings: &'static str,
    pub must_be_json_object: &'static str,
    pub claude_cli_found: &'static str,
    pub claude_cli_not_found: &'static str,
    /// About tab: the opencode CLI's presence line, the twin of the
    /// claude one (the backends are equals there).
    pub oc_cli_found: &'static str,
    pub oc_cli_not_found: &'static str,
    pub search_index_section: &'static str,
    pub rebuild_index: &'static str,
    pub rebuild_index_hint: &'static str,
    pub rebuilding: &'static str,
    pub data_locations: &'static str,
    // --- update checker (roadmap 31) ---
    pub check_updates: &'static str,
    pub check_updates_hint: &'static str,
    pub update_url: &'static str,
    pub update_url_hint: &'static str,
    pub check_now: &'static str,
    pub checking: &'static str,
    pub updates_section: &'static str,
}

/// Compact token counts for the context meter: 1234 → "1.2k",
/// 1_500_000 → "1.5M".
fn fmt_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

impl Strings {
    // --- parameterized strings ---

    pub fn model_status(&self, id: &str) -> String {
        match self.lang {
            Lang::Ko => format!("모델: {id}"),
            _ => format!("model: {id}"),
        }
    }

    pub fn still_running(&self, title: &str) -> String {
        match self.lang {
            Lang::Ko => format!("“{title}” 세션이 아직 실행 중입니다."),
            _ => format!("“{title}” is still running."),
        }
    }

    pub fn a11y_close_session_tab(&self, title: &str) -> String {
        match self.lang {
            Lang::Ko => format!("세션 탭 닫기 {title}"),
            _ => format!("close session tab {title}"),
        }
    }

    pub fn a11y_stop_close_chat(&self, title: &str) -> String {
        match self.lang {
            Lang::Ko => format!("채팅 중지 후 닫기 {title}"),
            _ => format!("stop and close chat {title}"),
        }
    }

    pub fn a11y_open_bg_chat(&self, title: &str) -> String {
        match self.lang {
            Lang::Ko => format!("백그라운드 채팅 열기 {title}"),
            _ => format!("open background chat {title}"),
        }
    }

    pub fn a11y_stop_bg_chat(&self, title: &str) -> String {
        match self.lang {
            Lang::Ko => format!("백그라운드 채팅 중지 {title}"),
            _ => format!("stop background chat {title}"),
        }
    }

    pub fn cannot_resume(&self, session_id: &str) -> String {
        match self.lang {
            Lang::Ko => {
                format!("{session_id} 세션을 재개할 수 없음: 프로젝트 폴더를 찾을 수 없습니다")
            }
            _ => format!("cannot resume {session_id}: project folder not found"),
        }
    }

    /// Tool count for a live MCP server's fold header (§8).
    pub fn mcp_tools_count(&self, n: usize) -> String {
        match self.lang {
            Lang::Ko => format!("도구 {n}개"),
            _ => format!("{n} tools"),
        }
    }

    /// Delete-session confirmation dialog title.
    pub fn delete_confirm_title(&self, title: &str) -> String {
        match self.lang {
            Lang::Ko => format!("\"{title}\" 세션을 삭제할까요?"),
            _ => format!("Delete \"{title}\"?"),
        }
    }

    /// Status line after a successful delete.
    pub fn deleted_msg(&self, title: &str) -> String {
        match self.lang {
            Lang::Ko => format!("\"{title}\" 세션 삭제됨"),
            _ => format!("deleted {title}"),
        }
    }

    /// Status line after a failed delete.
    pub fn delete_failed(&self, err: &str) -> String {
        match self.lang {
            Lang::Ko => format!("삭제 실패: {err}"),
            _ => format!("delete failed: {err}"),
        }
    }

    /// The dim note under the sidebar list when the opencode service
    /// answered with an error.
    pub fn opencode_scan_failed(&self, err: &str) -> String {
        match self.lang {
            Lang::Ko => format!("opencode 목록을 가져오지 못했습니다: {err}"),
            _ => format!("opencode list failed: {err}"),
        }
    }

    /// The note shown in the sidebar and the opencode Preferences
    /// section when no usable `opencode` CLI exists at all: AIG
    /// reaches opencode's shared background service through the CLI —
    /// the one on PATH, or the current one bundled with the opencode
    /// Desktop app (picked up automatically on Windows).
    pub fn oc_cli_missing(&self) -> String {
        match self.lang {
            Lang::Ko => {
                "opencode CLI를 찾을 수 없습니다 — PATH에도 없고 opencode 데스크톱 앱에 포함된 \
                CLI도 없습니다. AIG는 opencode의 공유 백그라운드 서비스에 CLI를 통해 접속합니다. \
                opencode CLI(2.0.0 이상)를 설치하면 세션이 나타납니다."
                    .into()
            }
            _ => "No usable opencode CLI was found — neither on PATH nor bundled with the \
                opencode Desktop app. AIG reaches opencode's shared background service \
                through the CLI — install the opencode CLI (2.0.0 or newer) and its \
                sessions will appear."
                .into(),
        }
    }

    /// The note shown when the only `opencode` CLI found predates the
    /// V2 service API (AIG requires 2.0.0+): the fix is an update, not
    /// an install — the version bundled with the opencode Desktop app
    /// works too (and is picked up automatically on Windows).
    pub fn oc_cli_too_old(&self) -> String {
        match self.lang {
            Lang::Ko => {
                "설치된 opencode CLI가 너무 오래되었습니다 — AIG는 V2 서비스 API가 필요해서 \
                2.0.0 이상의 CLI가 있어야 합니다. opencode CLI를 업데이트하거나, 최신 CLI를 \
                포함한 opencode 데스크톱 앱을 설치하면 자동으로 사용됩니다."
                    .into()
            }
            _ => "The installed opencode CLI is too old — AIG needs 2.0.0 or newer (the V2 \
                service API). Update the opencode CLI, or install the opencode Desktop \
                app: the current CLI bundled with it is picked up automatically."
                .into(),
        }
    }

    /// The note shown when the CLI exists but its shared background
    /// service refused to start (AIG asks `opencode service start`
    /// before listing anything).
    pub fn oc_service_failed(&self) -> String {
        match self.lang {
            Lang::Ko => "opencode 백그라운드 서비스를 시작하지 못했습니다. 터미널에서 \
                `opencode service start`를 직접 실행해 오류를 확인해 보세요."
                .into(),
            _ => "The opencode background service could not be started. Run \
                `opencode service start` in a terminal to see why."
                .into(),
        }
    }

    /// Top-bar message when an opencode session's messages could not be
    /// loaded for the viewer.
    pub fn opencode_load_failed(&self, err: &str) -> String {
        match self.lang {
            Lang::Ko => format!("opencode 세션을 불러오지 못했습니다: {err}"),
            _ => format!("could not load the opencode session: {err}"),
        }
    }

    /// opencode live-chat errors (send, interrupt, permission reply,
    /// poll), shown under the composer. Known failure classes get a
    /// friendly, actionable message (with the raw detail kept for
    /// debugging); everything else keeps the raw form.
    pub fn oc_error(&self, err: &str) -> String {
        match oc_error_kind(err) {
            OcErrorKind::PayloadTooLarge => {
                format!("{} ({err})", self.oc_err_context_too_large())
            }
            OcErrorKind::RateLimited => format!("{} ({err})", self.oc_err_rate_limited()),
            _ => match self.lang {
                Lang::Ko => format!("opencode 오류: {err}"),
                _ => format!("opencode error: {err}"),
            },
        }
    }

    /// The body of a failed-turn error card (opencode `finish: "error"`
    /// messages): classified the same way as live-chat errors.
    pub fn turn_failed(&self, detail: &str) -> String {
        match oc_error_kind(detail) {
            OcErrorKind::PayloadTooLarge => self.oc_err_context_too_large(),
            OcErrorKind::RateLimited => self.oc_err_rate_limited(),
            _ => match self.lang {
                Lang::Ko => format!("턴이 실패했습니다: {detail}"),
                _ => format!("The turn failed: {detail}"),
            },
        }
    }

    /// HTTP 413: the session's context no longer fits what the model
    /// provider accepts — the actionable fix is a compaction.
    pub fn oc_err_context_too_large(&self) -> String {
        match self.lang {
            Lang::Ko => "세션 컨텍스트가 모델 제공자의 크기 제한을 초과했습니다 (HTTP 413). \
                /compact를 실행하거나 도구 모음의 Compact 버튼으로 대화를 요약해 컨텍스트를 확보하세요."
                .into(),
            _ => "The session's context is too large for the model provider (HTTP 413). \
                Run /compact — or the Compact button in the toolbar — to summarize the conversation and free up context."
                .into(),
        }
    }

    /// HTTP 429: the model provider is throttling.
    pub fn oc_err_rate_limited(&self) -> String {
        match self.lang {
            Lang::Ko => "모델 제공자가 요청을 제한하고 있습니다 (HTTP 429). 잠시 후 다시 시도하세요."
                .into(),
            _ => "The model provider is rate-limiting requests (HTTP 429). Wait a moment, then send again."
                .into(),
        }
    }

    /// Why an attached image was rejected (roadmap 10).
    pub fn attach_error(&self, name: &str, err: &crate::chat::AttachError) -> String {
        use crate::chat::AttachError;
        match self.lang {
            Lang::Ko => match err {
                AttachError::TooLarge => {
                    format!("{name}: 이미지가 너무 큽니다 (최대 5 MiB)")
                }
                AttachError::Unsupported => {
                    format!("{name}: 지원하지 않는 이미지 형식입니다 (png/jpeg/gif/webp)")
                }
                AttachError::Unreadable(e) => {
                    format!("{name}: 이미지를 읽을 수 없습니다 — {e}")
                }
            },
            _ => match err {
                AttachError::TooLarge => format!("{name}: image too large (max 5 MiB)"),
                AttachError::Unsupported => {
                    format!("{name}: unsupported image type (png/jpeg/gif/webp)")
                }
                AttachError::Unreadable(e) => format!("{name}: could not read image — {e}"),
            },
        }
    }

    pub fn cannot_fork(&self, session_id: &str, path: &str) -> String {
        match self.lang {
            Lang::Ko => format!(
                "{session_id} 세션을 포크할 수 없음: 프로젝트 폴더 {path}를 찾을 수 없습니다"
            ),
            _ => format!("cannot fork {session_id}: project folder {path} not found"),
        }
    }

    pub fn fork_failed(&self, err: &str) -> String {
        match self.lang {
            Lang::Ko => format!("세션 포크 실패: {err}"),
            _ => format!("failed to fork session: {err}"),
        }
    }

    pub fn start_failed(&self, err: &str) -> String {
        match self.lang {
            Lang::Ko => format!("claude 시작 실패: {err}"),
            _ => format!("failed to start claude: {err}"),
        }
    }

    pub fn looked_in(&self, dir: &str) -> String {
        match self.lang {
            Lang::Ko => format!("이 폴더에서 찾아봄:\n{dir}"),
            _ => format!("Looked in:\n{dir}"),
        }
    }

    /// Sidebar session hover: full title, file, model, line count, size.
    pub fn session_hover(
        &self,
        title: &str,
        path: &str,
        model: &str,
        lines: u64,
        size: &str,
    ) -> String {
        match self.lang {
            Lang::Ko => {
                format!("{title}\n{path}\n{model} · {lines}줄 · {size}")
            }
            _ => format!("{title}\n{path}\n{model} · {lines} lines · {size}"),
        }
    }

    pub fn unknown_model(&self) -> &'static str {
        match self.lang {
            Lang::Ko => "알 수 없는 모델",
            _ => "unknown model",
        }
    }

    pub fn new_chat_in(&self, path: &str) -> String {
        match self.lang {
            Lang::Ko => format!("{path}에서 새 채팅"),
            _ => format!("New chat in {path}"),
        }
    }

    pub fn sessions_across(&self, sessions: usize, projects: usize) -> String {
        match self.lang {
            Lang::Ko => format!("프로젝트 {projects}개 · 세션 {sessions}개"),
            _ => format!("{sessions} sessions across {projects} projects"),
        }
    }

    pub fn n_sessions(&self, n: usize) -> String {
        match self.lang {
            Lang::Ko => format!("세션 {n}개"),
            _ => format!("{n} sessions"),
        }
    }

    pub fn tokens_in_out(&self, input: &str, output: &str) -> String {
        match self.lang {
            Lang::Ko => format!("입력 {input} / 출력 {output}"),
            _ => format!("{input} in / {output} out"),
        }
    }

    pub fn code_lines(&self, added: &str, removed: &str) -> String {
        format!("+{added} −{removed}")
    }

    pub fn last_active(&self, when: &str) -> String {
        match self.lang {
            Lang::Ko => format!("마지막 활동 {when}"),
            _ => format!("last {when}"),
        }
    }

    // --- chat / session view ---

    pub fn n_messages(&self, n: usize) -> String {
        match self.lang {
            Lang::Ko => format!("메시지 {n}개"),
            _ => format!("{n} messages"),
        }
    }

    pub fn a11y_toggle_annotations(&self, n: usize) -> String {
        match self.lang {
            Lang::Ko => format!("북마크·메모 패널 열기/닫기 (북마크 {n}개)"),
            _ => format!("toggle bookmarks and notes panel ({n} bookmarks)"),
        }
    }

    pub fn system_group(&self, n: usize) -> String {
        match self.lang {
            Lang::Ko => format!("시스템 · 메시지 {n}개"),
            _ => format!("System · {n} messages"),
        }
    }

    pub fn queued_prompt(&self, content: &str) -> String {
        match self.lang {
            Lang::Ko => format!("⏳ 대기 중: {content}"),
            _ => format!("⏳ queued: {content}"),
        }
    }

    pub fn summary_line(&self, s: &str) -> String {
        match self.lang {
            Lang::Ko => format!("요약: {s}"),
            _ => format!("Summary: {s}"),
        }
    }

    pub fn kind_entry(&self, kind: &str) -> String {
        match self.lang {
            Lang::Ko => format!("{kind} 항목"),
            _ => format!("{kind} entry"),
        }
    }

    pub fn thinking_title(&self, chars: usize) -> String {
        match self.lang {
            Lang::Ko => format!("사고 · {chars}자"),
            _ => format!("Thinking · {chars} chars"),
        }
    }

    pub fn tool_title(&self, name: &str, summary: &str) -> String {
        match self.lang {
            Lang::Ko => format!("도구: {name}  {summary}"),
            _ => format!("Tool: {name}  {summary}"),
        }
    }

    pub fn tool_title_diff(&self, name: &str, summary: &str, add: usize, rem: usize) -> String {
        match self.lang {
            Lang::Ko => format!("도구: {name}  {summary}  (+{add} −{rem})"),
            _ => format!("Tool: {name}  {summary}  (+{add} −{rem})"),
        }
    }

    pub fn result_error_title(&self, lines: usize) -> String {
        match self.lang {
            Lang::Ko => format!("결과 (오류) · {lines}줄"),
            _ => format!("Result (error) · {lines} lines"),
        }
    }

    pub fn result_title(&self, lines: usize) -> String {
        match self.lang {
            Lang::Ko => format!("결과 · {lines}줄"),
            _ => format!("Result · {lines} lines"),
        }
    }

    pub fn invalid_base64(&self, media_type: &str) -> String {
        match self.lang {
            Lang::Ko => format!("[이미지 {media_type}: 잘못된 base64]"),
            _ => format!("[image {media_type}: invalid base64]"),
        }
    }

    pub fn driver_error(&self, err: &str) -> String {
        match self.lang {
            Lang::Ko => format!("claude 프로세스: {err}"),
            _ => format!("claude process: {err}"),
        }
    }

    pub fn export_failed(&self, err: &str) -> String {
        match self.lang {
            Lang::Ko => format!("내보내기 실패: {err}"),
            _ => format!("export failed: {err}"),
        }
    }

    pub fn token_io(&self, input: u64, output: u64) -> String {
        match self.lang {
            Lang::Ko => format!("· 입력 {input} / 출력 {output}"),
            _ => format!("· {input} in / {output} out"),
        }
    }

    pub fn session_id_label(&self, id: &str) -> String {
        match self.lang {
            Lang::Ko => format!("· 세션 {id}"),
            _ => format!("· session {id}"),
        }
    }

    pub fn rule_suggestions(&self, joined: &str) -> String {
        match self.lang {
            Lang::Ko => format!("규칙 제안: {joined}"),
            _ => format!("rule suggestions: {joined}"),
        }
    }

    pub fn n_open_todos(&self, n: u64) -> String {
        match self.lang {
            Lang::Ko => format!("할 일 {n}개 열림"),
            _ => format!("{n} open TODOs"),
        }
    }

    pub fn open_failed(&self, path: &str) -> String {
        match self.lang {
            Lang::Ko => format!("열 수 없음: {path}"),
            _ => format!("could not open: {path}"),
        }
    }

    pub fn save_failed(&self, err: &str) -> String {
        match self.lang {
            Lang::Ko => format!("저장할 수 없음: {err}"),
            _ => format!("could not save: {err}"),
        }
    }

    pub fn overrides(&self, what: &str) -> String {
        match self.lang {
            Lang::Ko => format!("{what} 대체"),
            _ => format!("overrides {what}"),
        }
    }

    pub fn scope_label(&self, scope: aig_core::SettingsScope) -> &'static str {
        match scope {
            aig_core::SettingsScope::Local => self.scope_local,
            aig_core::SettingsScope::Project => self.scope_project,
            aig_core::SettingsScope::User => self.scope_user,
        }
    }

    pub fn ping_ok(&self, reply: &str, secs: f32) -> String {
        match self.lang {
            Lang::Ko => format!("✓ {reply} · {secs:.1}초"),
            _ => format!("✓ {reply} · {secs:.1}s"),
        }
    }

    pub fn ping_err(&self, err: &str) -> String {
        format!("✗ {err}")
    }

    pub fn mcp_check_failed(&self, err: &str) -> String {
        match self.lang {
            Lang::Ko => format!("확인 실패: {err}"),
            _ => format!("check failed: {err}"),
        }
    }

    pub fn n_indexed(&self, sessions: usize, docs: usize) -> String {
        match self.lang {
            Lang::Ko => format!("세션 {sessions}개 · 문서 {docs}개 색인됨"),
            _ => format!("{sessions} sessions · {docs} documents indexed"),
        }
    }

    // --- preferences (ecosystem inspector) ---

    pub fn resolved_from(&self, source: &str) -> String {
        match self.lang {
            Lang::Ko => format!("출처: {source}"),
            _ => format!("resolved from: {source}"),
        }
    }

    pub fn custom_endpoint(&self, url: &str) -> String {
        match self.lang {
            Lang::Ko => format!("사용자 지정 엔드포인트: {url}"),
            _ => format!("custom endpoint: {url}"),
        }
    }

    /// opencode Models tab: price per million tokens.
    pub fn oc_model_price(&self, input: f64, output: f64) -> String {
        match self.lang {
            Lang::Ko => format!("백만 토큰당 입력 ${input:.2} · 출력 ${output:.2}"),
            _ => format!("${input:.2} in / ${output:.2} out per M tokens"),
        }
    }

    /// opencode context meter (§15.4 step 4): used tokens against the
    /// model's context window, with the fill percentage.
    pub fn oc_context_meter(&self, used: u64, limit: u64) -> String {
        let pct = if limit > 0 {
            (used as f64 / limit as f64 * 100.0).round() as u64
        } else {
            0
        };
        match self.lang {
            Lang::Ko => format!(
                "컨텍스트 {} / {} ({pct}%)",
                fmt_tokens(used),
                fmt_tokens(limit)
            ),
            _ => format!(
                "context {} / {} ({pct}%)",
                fmt_tokens(used),
                fmt_tokens(limit)
            ),
        }
    }

    /// opencode context meter: input tokens of the last turn (input +
    /// cache read — the context the model saw).
    pub fn oc_tokens_in(&self, used: u64) -> String {
        match self.lang {
            Lang::Ko => format!("입력 {}", fmt_tokens(used)),
            _ => format!("{} in", fmt_tokens(used)),
        }
    }

    /// opencode context meter: generated tokens of the last turn.
    pub fn oc_tokens_out(&self, out: u64) -> String {
        match self.lang {
            Lang::Ko => format!("출력 {}", fmt_tokens(out)),
            _ => format!("{} out", fmt_tokens(out)),
        }
    }

    pub fn auth_token_present(&self) -> &'static str {
        match self.lang {
            Lang::Ko => "인증 토큰: 있음 (환경변수에서)",
            _ => "auth token: present (from environment)",
        }
    }

    pub fn small_fast_model(&self, sfm: &str) -> String {
        match self.lang {
            Lang::Ko => format!("small/fast 모델: {sfm}"),
            _ => format!("small/fast model: {sfm}"),
        }
    }

    pub fn tray_unavailable(&self, reason: &str) -> String {
        match self.lang {
            Lang::Ko => format!("사용 불가 — {reason}"),
            _ => format!("unavailable — {reason}"),
        }
    }

    pub fn portable_hover(&self, shown: &str) -> String {
        match self.lang {
            Lang::Ko => format!(
                "{shown}\n\nAIG 바이너리 옆에 `portable` 파일을 만들면\n모든 설정을 그 폴더에 저장합니다."
            ),
            _ => format!(
                "{shown}\n\nCreate a file named `portable` next to the \
                 AIG binary to store everything beside it instead."
            ),
        }
    }

    pub fn project_scope_label(&self, path: &str) -> String {
        format!("{path}  (.claude/settings.local.json)")
    }

    pub fn perm_save_note(&self, path: &str) -> String {
        match self.lang {
            Lang::Ko => format!(
                "{path}  —  저장 시 다른 설정은 그대로 유지되며, 이전 파일은 .bak으로 보관됩니다"
            ),
            _ => format!(
                "{path}  —  saving preserves all other settings; the previous file is kept as .bak"
            ),
        }
    }

    pub fn invalid_rule(&self, rule: &str) -> String {
        match self.lang {
            Lang::Ko => format!("잘못된 규칙: {rule:?}"),
            _ => format!("invalid rule: {rule:?}"),
        }
    }

    pub fn already_listed(&self, rule: &str) -> String {
        match self.lang {
            Lang::Ko => format!("이미 목록에 있음: {rule}"),
            _ => format!("already listed: {rule}"),
        }
    }

    pub fn saved_status(&self, path: &str) -> String {
        match self.lang {
            Lang::Ko => format!("저장됨: {path}"),
            _ => format!("saved {path}"),
        }
    }

    pub fn editing_note(&self, path: &str) -> String {
        match self.lang {
            Lang::Ko => {
                format!("{path} 편집 중  —  저장 시 이전 버전은 settings.json.bak으로 백업됩니다")
            }
            _ => format!(
                "Editing {path}  —  the previous version is backed up to settings.json.bak on save"
            ),
        }
    }

    pub fn invalid_json(&self, err: &str) -> String {
        match self.lang {
            Lang::Ko => format!("잘못된 JSON: {err}"),
            _ => format!("invalid JSON: {err}"),
        }
    }

    // --- update checker (roadmap 31) ---

    pub fn update_available(&self, what: &str, latest: &str, current: &str) -> String {
        match self.lang {
            Lang::Ko => format!("{what} {latest} 사용 가능 (설치됨: {current})"),
            _ => format!("{what} {latest} is available (installed: {current})"),
        }
    }

    pub fn up_to_date(&self, what: &str, current: &str) -> String {
        match self.lang {
            Lang::Ko => format!("{what} 최신 버전입니다 ({current})"),
            _ => format!("{what} is up to date ({current})"),
        }
    }

    pub fn update_failed(&self, what: &str, err: &str) -> String {
        match self.lang {
            Lang::Ko => format!("{what} 확인 실패: {err}"),
            _ => format!("{what} check failed: {err}"),
        }
    }
}

/// Which note to show for an opencode scan/fetch error — actionable when
/// the cause is known, raw detail otherwise. Classified by substring
/// against the exact error strings aig-opencode produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OcErrorKind {
    /// The `opencode` binary is not on PATH → install-the-CLI note.
    CliMissing,
    /// A CLI exists but predates the V2 service API (< 2.0.0) →
    /// update-the-CLI note.
    CliTooOld,
    /// The CLI is there but its background service refused to start →
    /// service note.
    ServiceFailed,
    /// The model provider rejected the request as too large (HTTP 413)
    /// → the context-overflows-the-model case; the fix is /compact.
    PayloadTooLarge,
    /// The model provider is rate-limiting (HTTP 429) → wait and retry.
    RateLimited,
    /// Anything else → raw error with detail.
    Raw,
}

/// Classify an opencode scan/fetch/live error (see [`OcErrorKind`]).
/// Callers map the kind to the i18n note; a free function so tests can
/// pin the contract without a UI. Substring matching is deliberate —
/// the same failure arrives wrapped differently depending on which CLI
/// call surfaced it — but the HTTP-status patterns carry context
/// ("http 413") so digit runs inside session ids never match.
pub fn oc_error_kind(err: &str) -> OcErrorKind {
    let hay = err.to_lowercase();
    // The too-old check comes first: ensure_service wraps every error
    // in an "opencode service …" prefix that would otherwise swallow
    // it into the ServiceFailed note.
    if hay.contains("cli is too old") {
        OcErrorKind::CliTooOld
    } else if hay.contains("could not start `opencode`") {
        OcErrorKind::CliMissing
    } else if hay.contains("opencode service") {
        OcErrorKind::ServiceFailed
    } else if hay.contains("http 413")
        || hay.contains("413 request")
        || hay.contains("payload too large")
        || hay.contains("request entity too large")
        || hay.contains("request too large")
        || hay.contains("content too large")
    {
        OcErrorKind::PayloadTooLarge
    } else if hay.contains("http 429")
        || hay.contains("too many requests")
        || hay.contains("rate limit")
    {
        OcErrorKind::RateLimited
    } else {
        OcErrorKind::Raw
    }
}

/// English strings.
pub static EN: Strings = Strings {
    lang: Lang::En,
    new_chat: "+ New chat",
    preferences: "⚙ Preferences",
    refresh: "↻ Refresh",
    sessions_header: "SESSIONS",
    cli_found: "claude CLI found",
    cli_not_found: "claude CLI not found — live chat unavailable",
    welcome_tagline: "a native GUI for claude code & opencode",
    welcome_no_sessions:
        "No sessions found yet.\nSend a prompt in a claude session and it will appear here automatically.",
    welcome_pick: "Pick a session on the left, or start a new chat.",
    open_dashboard: "Open the dashboard",
    open_dashboard_hint: "Usage analytics across all projects: cost per day, tokens, tools",
    split_note: "◫ split view — folding and scrolling are per side",
    exit_split: "✕ Exit split",
    compare_with: "Compare with…",
    command_palette: "Command palette",
    palette_hint: "Search sessions, projects, actions…",
    no_matches: "No matches",
    close_running_chat: "Close running chat",
    close_confirm_explain: "Detach it to keep the CLI process going in the background — the transcript keeps growing and you can re-open it from the background strip.",
    detach_keep_running: "Detach (keep running)",
    stop_and_close: "Stop & close",
    cancel: "Cancel",
    new_live_chat: "New live chat",
    project_folder: "Project folder (claude runs here):",
    browse: "Browse…",
    browse_hint: "Open the system folder picker",
    choose_folder_title: "Choose project folder",
    known_projects: "Known projects",
    use_this_folder: "Use this folder",
    cli_config_note: "The CLI's own config decides auth, model and permissions.",
    cli_not_on_path: "claude CLI was not found on PATH.",
    start: "Start",
    background: "background",
    hover_close: "close",
    hover_stop_close: "stop & close",
    hover_session_attention: "this session advanced while you were elsewhere",
    hover_chat_attention: "turns finished while you were elsewhere",
    hover_bg_open_running: "running in the background — click to open",
    hover_bg_open_finished: "finished in the background — click to open",
    sidebar_sessions: "Sessions",
    sidebar_search: "Search",
    no_sessions_found: "No sessions found.",
    search_hint: "Search all sessions…",
    find: "Find",
    filter_in: "In",
    filter_from: "From",
    filter_model: "Model",
    filter_when: "When",
    all_projects: "All projects",
    any_role: "Any role",
    any_model: "Any model",
    date_presets: &["Any time", "Past day", "Past week", "Past month"],
    type_a_query: "Type a query and press Enter.",
    searching: "Searching…",
    live_badge: "● live",
    new_badge: "● new",
    pal_new_chat: "New chat…",
    pal_new_chat_hint: "start a live claude session",
    pal_preferences: "Preferences",
    pal_preferences_hint: "ecosystem inspector",
    pal_toggle_theme: "Toggle dark/light theme",
    pal_refresh: "Refresh sessions",
    pal_refresh_hint: "rescan ~/.claude",
    pal_dashboard: "Dashboard",
    pal_dashboard_hint: "usage analytics across projects",
    pal_new_chat_in_hint: "live session",
    dashboard: "Dashboard",
    projects: "Projects",
    cost_per_day: "Cost per day",
    tool_usage: "Tool usage",
    stat_spend: "spend",
    stat_tokens_in: "tokens in",
    stat_tokens_out: "tokens out",
    stat_code_lines: "code lines",
    no_tool_calls: "No tool calls in any indexed session.",
    no_projects_found: "No projects found.",
    no_cost_data: "No cost data yet — it comes from cost-state lines in transcripts\n(recent claude-cli versions) or result lines of live sessions.",
    resume_hint: "Send a prompt — resumes this session…",
    resume_btn: "Resume ↵",
    resume_hover: "Continue this conversation live: claude --resume appends to this\nsession, then your prompt is sent. Use ⑂ Fork instead to keep\nthe original session untouched.",
    enter_to_send: "Enter to send · Shift+Enter for a new line",
    attach_image: "Attach images",
    remove_attachment: "Remove",
    session_menu: "Session actions",
    delete_session: "Delete session…",
    opencode_section: "opencode",
    oc_prompt_hint: "Message opencode — Enter sends, Shift+Enter adds a line",
    oc_permission_title: "⚠ Permission needed — opencode is waiting",
    allow_always: "Always allow",
    allow_always_hint: "Allow and save the suggested permission rule",
    oc_question_title: "❓ opencode has a question",
    oc_form_custom_hint: "Type your own answer…",
    oc_form_submit: "Submit",
    oc_form_submit_hint: "Send your answers to the waiting question",
    oc_form_submit_blocked: "Answer the question first",
    oc_form_dismiss: "Dismiss",
    oc_form_dismiss_hint: "Cancel the question — the agent stops waiting",
    backend_label: "Backend",
    backend_claude: "claude",
    claude_start_hint: "Starts a claude-cli session in the project folder",
    oc_start_hint: "Creates a session on the opencode background service",
    delete_permanent: "Deleting is permanent: the transcript file is removed from disk, and with it every turn of the conversation. AIG's own metadata (folds, bookmarks, search-index entries) is cleaned up too.",
    delete_permanent_oc: "Deleting is permanent: the session and every message in it are removed from the opencode service. AIG's own metadata (folds, bookmarks) is cleaned up too.",
    delete_live_refused: "This session was written to recently (probably still running in a terminal) — close that CLI first.",
    fold_all: "Fold all",
    fold_all_hint: "Collapse every tool run and thinking block",
    unfold_all: "Unfold all",
    export_btn: "Export ↓",
    export_hint: "Save this session as a Markdown file",
    export_title: "Export session as Markdown",
    fork_btn: "⑂ Fork",
    fork_hint: "Resume this conversation in a new live session (original untouched)",
    compare_btn: "◫ Compare",
    compare_hint: "Show this session side by side with another one",
    prev_tool: "↑ tool",
    next_tool: "↓ tool",
    jump_prev_tool: "Jump to the previous tool call",
    jump_next_tool: "Jump to the next tool call",
    annotations_btn_hint: "Bookmarks and notes for this session",
    terminal_btn: ">_ Terminal",
    terminal_btn_hint: "Show the commands this session ran, with their results, in a terminal-style side panel",
    terminal_empty: "No commands run in this session yet.",
    terminal_loading: "Loading commands…",
    terminal_jump_hint: "Jump to this command in the transcript",
    turn_error_title: "Turn failed",
    minimap_hint: "Session minimap — click to jump to an entry",
    notes_group_hint: "Consecutive bookkeeping lines (system notices, hook summaries, turn timings) merged into one fold",
    remove_bookmark: "remove bookmark",
    add_bookmark: "bookmark this message",
    remove_bookmark_a11y: "remove bookmark from this message",
    notes_title: "Notes",
    notes_hint: "Free-form notes for this session — saved automatically",
    bookmarks_title: "Bookmarks",
    jump_to_message: "jump to this message",
    subagent_trace: "subagent trace",
    midturn_note: "sent while a turn was running",
    unknown_block: "Unknown block",
    detach_hint: "detach — keep this session running in the background without a tab",
    detach_a11y: "detach this chat to the background",
    tokens_in_short: "in",
    msg_hint: "Message claude…",
    running: "Running…",
    send: "Send",
    interrupt: "Interrupt",
    permission_title: "⚠ Permission needed — claude is waiting",
    permission_input: "input",
    allow: "Allow",
    allow_hint: "Run the tool with its original input",
    deny: "Deny",
    deny_hint: "Refuse the call; claude sees \"User declined\"",
    prefs_sections: &["General", "Claude", "opencode", "Theme", "About"],
    prefs_tabs: &[
        "Models", "Skills", "MCP", "Plugins", "Commands", "Subagents", "Hooks", "Permissions",
        "Settings",
    ],
    oc_tabs: &["Agents", "Models", "Commands", "MCP", "Plugins", "Config"],
    oc_no_agents: "No agents configured",
    oc_no_models: "No models available",
    oc_no_commands: "No commands configured",
    oc_no_mcp: "No MCP servers configured",
    oc_no_plugins: "No plugins loaded",
    oc_fetching: "Fetching opencode catalogues…",
    oc_loading_session: "Loading session…",
    oc_load_older: "Load older messages",
    oc_loading_older: "Loading older messages…",
    oc_scanning: "Finding opencode sessions…",
    oc_creating: "Creating opencode session…",
    oc_config_hint: "opencode resolves its configuration from these files and directories, outermost layer first. Documents show their parsed contents.",
    oc_default_model: "Default model",
    oc_model_limit: "context",
    oc_variants: "variants",
    oc_compact: "Compact",
    oc_compact_hint: "Summarize the session's context into a compaction message (the service's native /compact). Best run while idle.",
    prefs_title: "Preferences — Ecosystem Inspector",
    theme_hint: "Themes apply instantly. The palette (Ctrl+K) also has a dark/light toggle.",
    dark_label: "dark",
    light_label: "light",
    custom_themes: "Custom themes",
    custom_themes_hint: "TOML files in this folder appear here; edits hot-reload while AIG runs.",
    no_custom_themes: "No custom themes yet — export the current one as a starting point.",
    export_theme: "Export current theme…",
    export_theme_hint: "Save the active theme as an editable TOML file in the themes folder",
    open_themes_folder: "Open themes folder",
    open_themes_folder_hint: "Create (if needed) and open the folder AIG watches for custom theme files",
    app_section: "Application",
    desktop_notifications: "Desktop notifications",
    desktop_notifications_hint: "Show an OS notification when a turn finishes or a watched \
         session grows while the AIG window is unfocused. Off by default; the in-app \
         attention badge and taskbar flash are always on.",
    text_size: "Text size:",
    smaller_text: "Smaller text",
    larger_text: "Larger text",
    back_to_100: "Back to 100%",
    reset: "Reset",
    text_scale_hint: "Scales the whole interface (Ctrl+scroll wheel or Ctrl+=/-/0 work too); \
         saved between runs.",
    keep_in_tray: "Keep running in the tray",
    keep_in_tray_hint: "Closing the window hides it to the system tray instead of \
         quitting while detached sessions run; Quit then lives in the tray menu. \
         Needs a working tray (see below).",
    keep_in_tray_wayland_note: "Wayland cannot hide a window: closing it parks AIG in the \
         tray, and “Show AIG” re-opens the window.",
    system_tray: "System tray:",
    tray_active: "active",
    tray_active_hint: "Background sessions appear in the tray menu",
    tray_starting: "starting…",
    tray_unavailable_hint: "On Linux the tray needs a StatusNotifierItem host \
         (KDE, XFCE and most desktops have one; GNOME needs the AppIndicator \
         extension). Everything else works without it.",
    settings_stored_in: "Settings stored in:",
    transcript_section: "Transcript",
    hide_system: "Hide system messages",
    hide_system_hint: "CLI bookkeeping: system notices, hook summaries, turn timings. \
         Consecutive system messages are always merged under one fold; this hides \
         them entirely.",
    hide_thinking: "Hide thinking blocks",
    hide_thinking_hint: "The model's extended-thinking blocks.",
    hide_results: "Hide tool results",
    hide_results_hint: "Tool output cards (file contents, command output).",
    hide_commands: "Hide tool commands",
    hide_commands_hint: "Tool call cards (Read, Bash, Edit, … runs).",
    general_footnote: "claude-cli models, skills and settings live in their own tabs.",
    effective_model: "Effective model",
    model_note: "Note: the model actually used by a live session is reported by the session's init message and shown in the session view.",
    test_model: "Test",
    test_model_hint: "Run a one-line claude -p ping and show the round-trip time (goes through the CLI, so it uses a few tokens)",
    testing: "Testing…",
    no_model_override: "No model override found — claude-cli will use its default.",
    model_sources_checked: "Sources checked: ANTHROPIC_MODEL, CLAUDE_CODE_USE_BEDROCK/VERTEX, settings.json \"model\"",
    models_seen_in_sessions: "Models seen in your sessions",
    no_models_in_sessions_found: "No models found in sessions.",
    no_skills_found: "No skills found.",
    preview: "Preview",
    preview_hint: "Show the first lines of the skill body",
    open_file: "Open",
    open_file_hint: "Open this file with the system's default editor",
    no_mcp_found: "No MCP servers found.",
    check_connections: "Check connections",
    check_connections_hint: "Run `claude mcp list` — health-checks every configured server (starts them, so it can take a while)",
    mcp_connected: "Connected",
    mcp_pending: "Pending approval",
    mcp_not_checked: "Not checked",
    no_plugins_found: "No plugins found.",
    no_commands_found: "No custom commands found.",
    no_subagents_found: "No subagents found.",
    no_hooks_found: "No hooks found.",
    mcp_note: "Live connection status: for sessions started from the GUI it comes from the init message; \"Check connections\" runs `claude mcp list` for this folder.",
    mcp_live_session: "live session",
    mcp_no_tools: "no tools reported yet",
    commands_note: "Built-in slash commands are listed by the CLI in live sessions.",
    hooks_configured: "Configured",
    hooks_recent_activity: "Recent activity",
    hooks_recent_hint: "Hook runs recorded in open sessions and live chats",
    no_hook_runs: "No hook runs recorded yet — open a session with hook activity.",
    hook_output: "Details",
    statusline: "Statusline",
    no_statusline: "No statusLine configured in settings.",
    statusline_no_command: "statusLine has no command entry.",
    run_preview: "Run preview",
    preview_first_render: "Preview (first render):",
    perm_scope_gone: "This project is no longer indexed — pick another scope.",
    user_settings_label: "User settings",
    user_settings_combo: "User settings (~/.claude/settings.json)",
    perm_gone: "(gone)",
    perm_allow_list: "Allow — run without asking",
    perm_ask_list: "Ask — always confirm",
    perm_deny_list: "Deny — never run",
    no_rules: "(no rules)",
    remove_rule: "remove rule",
    add_rule: "Add rule:",
    add_rule_hint: "Bash(npm run test:*)",
    add_btn: "Add",
    saving_will_change: "Saving will change:",
    save: "Save",
    revert: "Revert",
    unsaved_changes: "unsaved changes",
    reset_draft: "Reset draft",
    unchanged: "unchanged",
    settings_merged_note: "Merged effective settings (user + project + local).",
    settings_provenance: "Where each setting comes from",
    settings_provenance_hint: "Per key of the merged tree: the effective file first; files it overrides follow.",
    scope_user: "user settings",
    scope_project: "project settings",
    scope_local: "project-local settings",
    edit_user_settings: "Edit user settings…",
    must_be_json_object: "settings must be a JSON object",
    claude_cli_found: "claude CLI: found",
    oc_cli_found: "opencode CLI: found",
    oc_cli_not_found: "opencode CLI: NOT found on PATH",
    search_index_section: "Search index",
    rebuild_index: "Rebuild index",
    rebuild_index_hint: "Discard the search index and re-read every transcript from scratch (fixes a stale or inconsistent index)",
    rebuilding: "Rebuilding…",
    claude_cli_not_found: "claude CLI: NOT found on PATH",
    data_locations: "Data locations",
    check_updates: "Check for updates on startup",
    check_updates_hint: "One plain HTTPS request per source when AIG starts — the npm \
         registry for the claude CLI and the URL below for AIG itself. No version or \
         usage data is sent to anyone; off by default.",
    update_url: "AIG release URL:",
    update_url_hint: "optional — JSON with a \"version\" or GitHub-style \"tag_name\" \
         field, e.g. https://api.github.com/repos/OWNER/REPO/releases/latest",
    check_now: "Check now",
    checking: "Checking…",
    updates_section: "Updates",
};

/// Korean strings.
pub static KO: Strings = Strings {
    lang: Lang::Ko,
    new_chat: "＋ 새 채팅",
    preferences: "⚙ 환경설정",
    refresh: "↻ 새로 고침",
    sessions_header: "세션",
    cli_found: "claude CLI 찾음",
    cli_not_found: "claude CLI를 찾을 수 없음 — 실시간 채팅 불가",
    welcome_tagline: "claude code와 opencode를 위한 네이티브 GUI",
    welcome_no_sessions:
        "아직 세션이 없습니다.\nclaude 세션에서 프롬프트를 보내면 자동으로 여기에 나타납니다.",
    welcome_pick: "왼쪽에서 세션을 선택하거나 새 채팅을 시작하세요.",
    open_dashboard: "대시보드 열기",
    open_dashboard_hint: "모든 프로젝트의 사용 통계: 일별 비용, 토큰, 도구",
    split_note: "◫ 분할 보기 — 접기와 스크롤은 각 화면마다 독립적입니다",
    exit_split: "✕ 분할 종료",
    compare_with: "비교 대상…",
    command_palette: "커맨드 팔레트",
    palette_hint: "세션, 프로젝트, 동작 검색…",
    no_matches: "일치 항목 없음",
    close_running_chat: "실행 중인 채팅 닫기",
    close_confirm_explain: "분리하면 CLI 프로세스가 백그라운드에서 계속 실행됩니다 — 대화 기록이 계속 쌓이고, 백그라운드 목록에서 다시 열 수 있습니다.",
    detach_keep_running: "분리 (계속 실행)",
    stop_and_close: "중지 후 닫기",
    cancel: "취소",
    new_live_chat: "새 실시간 채팅",
    project_folder: "프로젝트 폴더 (claude가 여기서 실행됨):",
    browse: "찾아보기…",
    browse_hint: "시스템 폴더 선택기 열기",
    choose_folder_title: "프로젝트 폴더 선택",
    known_projects: "알려진 프로젝트",
    use_this_folder: "이 폴더 사용",
    cli_config_note: "인증, 모델, 권한은 CLI 자체 설정을 따릅니다.",
    cli_not_on_path: "PATH에서 claude CLI를 찾지 못했습니다.",
    start: "시작",
    background: "백그라운드",
    hover_close: "닫기",
    hover_stop_close: "중지 후 닫기",
    hover_session_attention: "다른 곳을 보는 동안 이 세션이 진행되었습니다",
    hover_chat_attention: "다른 곳을 보는 동안 턴이 완료되었습니다",
    hover_bg_open_running: "백그라운드에서 실행 중 — 클릭하여 열기",
    hover_bg_open_finished: "백그라운드에서 종료됨 — 클릭하여 열기",
    sidebar_sessions: "세션",
    sidebar_search: "검색",
    no_sessions_found: "세션을 찾을 수 없습니다.",
    search_hint: "모든 세션 검색…",
    find: "찾기",
    filter_in: "범위",
    filter_from: "역할",
    filter_model: "모델",
    filter_when: "기간",
    all_projects: "모든 프로젝트",
    any_role: "모든 역할",
    any_model: "모든 모델",
    date_presets: &["전체 기간", "최근 1일", "최근 1주", "최근 1개월"],
    type_a_query: "검색어를 입력하고 Enter를 누르세요.",
    searching: "검색 중…",
    live_badge: "● 실시간",
    new_badge: "● 새로움",
    pal_new_chat: "새 채팅…",
    pal_new_chat_hint: "실시간 claude 세션 시작",
    pal_preferences: "환경설정",
    pal_preferences_hint: "생태계 인스펙터",
    pal_toggle_theme: "다크/라이트 테마 전환",
    pal_refresh: "세션 새로 고침",
    pal_refresh_hint: "~/.claude 다시 스캔",
    pal_dashboard: "대시보드",
    pal_dashboard_hint: "프로젝트별 사용 통계",
    pal_new_chat_in_hint: "실시간 세션",
    dashboard: "대시보드",
    projects: "프로젝트",
    cost_per_day: "일별 비용",
    tool_usage: "도구 사용",
    stat_spend: "비용",
    stat_tokens_in: "입력 토큰",
    stat_tokens_out: "출력 토큰",
    stat_code_lines: "코드 줄",
    no_tool_calls: "인덱싱된 세션에 도구 호출이 없습니다.",
    no_projects_found: "프로젝트를 찾을 수 없습니다.",
    no_cost_data: "아직 비용 데이터가 없습니다 — 대화 기록의 cost-state 라인\n(최신 claude-cli) 또는 실시간 세션의 result 라인에서 수집됩니다.",
    resume_hint: "프롬프트를 보내면 이 세션이 이어집니다…",
    resume_btn: "이어서 진행 ↵",
    resume_hover: "이 대화를 실시간으로 계속합니다: claude --resume가 이 세션에\n이어 붙은 뒤 프롬프트가 전송됩니다. 원본을 그대로 두려면\n⑂ 포크를 사용하세요.",
    enter_to_send: "Enter로 전송 · Shift+Enter로 줄바꿈",
    attach_image: "이미지 첨부",
    remove_attachment: "제거",
    session_menu: "세션 동작",
    delete_session: "세션 삭제…",
    opencode_section: "opencode",
    oc_prompt_hint: "opencode에 메시지 보내기 — Enter 전송, Shift+Enter 줄 바꿈",
    oc_permission_title: "⚠ 권한 필요 — opencode가 대기 중입니다",
    allow_always: "항상 허용",
    allow_always_hint: "허용하고 제안된 권한 규칙을 저장합니다",
    oc_question_title: "❓ opencode에 질문이 있습니다",
    oc_form_custom_hint: "직접 답변 입력…",
    oc_form_submit: "제출",
    oc_form_submit_hint: "대기 중인 질문에 답변을 보냅니다",
    oc_form_submit_blocked: "먼저 질문에 답변하세요",
    oc_form_dismiss: "무시",
    oc_form_dismiss_hint: "질문을 취소합니다 — 에이전트가 대기를 멈춥니다",
    backend_label: "백엔드",
    backend_claude: "claude",
    claude_start_hint: "프로젝트 폴더에서 claude-cli 세션을 시작합니다",
    oc_start_hint: "opencode 백그라운드 서비스에 세션을 만듭니다",
    delete_permanent: "삭제는 영구적입니다: 대화 기록 파일이 디스크에서 제거되며 대화 전체가 사라집니다. AIG의 메타데이터(접기, 책갈피, 검색 인덱스 항목)도 함께 정리됩니다.",
    delete_permanent_oc: "삭제는 영구적입니다: 세션과 그 안의 모든 메시지가 opencode 서비스에서 제거됩니다. AIG의 메타데이터(접기, 책갈피)도 함께 정리됩니다.",
    delete_live_refused: "이 세션은 최근에 기록되었습니다 (터미널에서 아직 실행 중일 수 있음) — 먼저 해당 CLI를 종료하세요.",
    fold_all: "모두 접기",
    fold_all_hint: "모든 도구 실행과 사고 블록을 접습니다",
    unfold_all: "모두 펼치기",
    export_btn: "내보내기 ↓",
    export_hint: "이 세션을 Markdown 파일로 저장",
    export_title: "세션을 Markdown으로 내보내기",
    fork_btn: "⑂ 포크",
    fork_hint: "이 대화를 새 실시간 세션으로 이어서 진행 (원본은 그대로)",
    compare_btn: "◫ 비교",
    compare_hint: "이 세션을 다른 세션과 나란히 표시",
    prev_tool: "↑ 도구",
    next_tool: "↓ 도구",
    jump_prev_tool: "이전 도구 호출로 이동",
    jump_next_tool: "다음 도구 호출로 이동",
    annotations_btn_hint: "이 세션의 북마크와 메모",
    terminal_btn: ">_ 터미널",
    terminal_btn_hint: "이 세션이 실행한 명령과 결과를 터미널 스타일 사이드 패널에 표시",
    terminal_empty: "이 세션에는 아직 실행한 명령이 없습니다.",
    terminal_loading: "명령을 불러오는 중…",
    terminal_jump_hint: "기록에서 이 명령 위치로 이동",
    turn_error_title: "턴 실패",
    minimap_hint: "세션 미니맵 — 클릭하면 해당 항목으로 이동",
    notes_group_hint: "연속된 기록 라인(시스템 알림, 훅 요약, 턴 타이밍)을 하나의 접기로 묶었습니다",
    remove_bookmark: "북마크 제거",
    add_bookmark: "이 메시지 북마크",
    remove_bookmark_a11y: "이 메시지의 북마크 제거",
    notes_title: "메모",
    notes_hint: "이 세션에 대한 자유 메모 — 자동 저장됩니다",
    bookmarks_title: "북마크",
    jump_to_message: "이 메시지로 이동",
    subagent_trace: "서브에이전트 추적",
    midturn_note: "턴이 실행 중일 때 전송됨",
    unknown_block: "알 수 없는 블록",
    detach_hint: "분리 — 탭 없이 백그라운드에서 계속 실행",
    detach_a11y: "이 채팅을 백그라운드로 분리",
    tokens_in_short: "입력",
    msg_hint: "claude에게 메시지 보내기…",
    running: "실행 중…",
    send: "전송",
    interrupt: "중단",
    permission_title: "⚠ 권한 필요 — claude가 대기 중입니다",
    permission_input: "입력",
    allow: "허용",
    allow_hint: "원래 입력으로 도구를 실행",
    deny: "거부",
    deny_hint: "호출을 거부 — claude는 \"User declined\"를 받습니다",
    prefs_sections: &["일반", "Claude", "opencode", "테마", "정보"],
    prefs_tabs: &[
        "모델", "스킬", "MCP", "플러그인", "명령", "서브에이전트", "훅", "권한", "설정",
    ],
    oc_tabs: &["에이전트", "모델", "명령", "MCP", "플러그인", "설정"],
    oc_no_agents: "구성된 에이전트가 없습니다",
    oc_no_models: "사용 가능한 모델이 없습니다",
    oc_no_commands: "구성된 명령이 없습니다",
    oc_no_mcp: "구성된 MCP 서버가 없습니다",
    oc_no_plugins: "로드된 플러그인이 없습니다",
    oc_fetching: "opencode 카탈로그를 가져오는 중…",
    oc_loading_session: "세션을 불러오는 중…",
    oc_load_older: "이전 메시지 더 불러오기",
    oc_loading_older: "이전 메시지를 불러오는 중…",
    oc_scanning: "opencode 세션을 찾는 중…",
    oc_creating: "opencode 세션을 만드는 중…",
    oc_config_hint: "opencode는 이 파일들과 디렉터리에서 설정을 해석하며, 바깥 계층이 먼저 적용됩니다. 문서 항목은 파싱된 내용을 보여줍니다.",
    oc_default_model: "기본 모델",
    oc_model_limit: "컨텍스트",
    oc_variants: "변형",
    oc_compact: "컴팩트",
    oc_compact_hint: "세션 컨텍스트를 컴팩션 메시지로 요약합니다 (서비스의 기본 /compact). 대기 중일 때 실행하는 것이 좋습니다.",
    prefs_title: "환경설정 — 생태계 인스펙터",
    theme_hint: "테마는 즉시 적용됩니다. 팔레트(Ctrl+K)에도 다크/라이트 전환이 있습니다.",
    dark_label: "다크",
    light_label: "라이트",
    custom_themes: "사용자 지정 테마",
    custom_themes_hint: "이 폴더의 TOML 파일이 여기에 나타나며, AIG 실행 중 편집한 내용이 즉시 반영됩니다.",
    no_custom_themes: "아직 사용자 지정 테마가 없습니다 — 현재 테마를 내보내 시작점으로 삼아 보세요.",
    export_theme: "현재 테마 내보내기…",
    export_theme_hint: "현재 테마를 편집 가능한 TOML 파일로 테마 폴더에 저장합니다",
    open_themes_folder: "테마 폴더 열기",
    open_themes_folder_hint: "사용자 지정 테마 파일을 감시하는 폴더를 만들고(필요 시) 엽니다",
    app_section: "애플리케이션",
    desktop_notifications: "데스크톱 알림",
    desktop_notifications_hint: "AIG 창이 포커스되지 않은 동안 턴이 끝나거나 주시 중인 \
         세션이 늘어나면 OS 알림을 표시합니다. 기본값은 꺼짐; 앱 내 주의 배지와 \
         작업표시줄 깜빡임은 항상 켜져 있습니다.",
    text_size: "글자 크기:",
    smaller_text: "글자 작게",
    larger_text: "글자 크게",
    back_to_100: "100%로 되돌리기",
    reset: "초기화",
    text_scale_hint: "전체 인터페이스 크기를 조절합니다(Ctrl+휠, Ctrl+=/-/0도 동작); \
         실행 사이에 저장됩니다.",
    keep_in_tray: "트레이에서 계속 실행",
    keep_in_tray_hint: "창을 닫으면 종료하지 않고 시스템 트레이로 숨깁니다(분리 세션 \
         실행 중); 종료는 트레이 메뉴에 있습니다. 동작하는 트레이가 필요합니다(아래 참고).",
    keep_in_tray_wayland_note: "Wayland에서는 창을 숨길 수 없습니다: 창을 닫으면 AIG가 \
         트레이에서 대기하고, “AIG 표시”가 창을 다시 엽니다.",
    system_tray: "시스템 트레이:",
    tray_active: "활성",
    tray_active_hint: "백그라운드 세션이 트레이 메뉴에 나타납니다",
    tray_starting: "시작 중…",
    tray_unavailable_hint: "Linux에서 트레이는 StatusNotifierItem 호스트가 필요합니다 \
         (KDE, XFCE 등 대부분의 데스크톱에 있음; GNOME은 AppIndicator 확장 필요). \
         트레이 없이도 나머지 기능은 모두 동작합니다.",
    settings_stored_in: "설정 저장 위치:",
    transcript_section: "대화 기록",
    hide_system: "시스템 메시지 숨기기",
    hide_system_hint: "CLI 기록 라인: 시스템 알림, 훅 요약, 턴 타이밍. 연속된 시스템 \
         메시지는 항상 하나의 접기로 묶입니다; 이 옵션은 완전히 숨깁니다.",
    hide_thinking: "사고 블록 숨기기",
    hide_thinking_hint: "모델의 확장 사고(extended-thinking) 블록입니다.",
    hide_results: "도구 결과 숨기기",
    hide_results_hint: "도구 출력 카드(파일 내용, 명령 출력).",
    hide_commands: "도구 명령 숨기기",
    hide_commands_hint: "도구 호출 카드(Read, Bash, Edit, … 실행).",
    general_footnote: "claude-cli의 모델·스킬·설정은 각각 자체 탭에 있습니다.",
    effective_model: "적용 중인 모델",
    model_note: "참고: 실시간 세션이 실제로 사용하는 모델은 세션의 init 메시지가 알려주며 세션 보기에 표시됩니다.",
    test_model: "테스트",
    test_model_hint: "한 줄 claude -p 핑을 실행하고 왕복 시간을 표시합니다(CLI를 거치므로 약간의 토큰 사용)",
    testing: "테스트 중…",
    no_model_override: "모델 재정의가 없습니다 — claude-cli가 기본값을 사용합니다.",
    model_sources_checked: "확인한 출처: ANTHROPIC_MODEL, CLAUDE_CODE_USE_BEDROCK/VERTEX, settings.json \"model\"",
    models_seen_in_sessions: "세션에서 본 모델",
    no_models_in_sessions_found: "세션에서 모델을 찾지 못했습니다.",
    no_skills_found: "스킬을 찾을 수 없습니다.",
    preview: "미리보기",
    preview_hint: "스킬 본문의 첫 부분을 표시",
    open_file: "열기",
    open_file_hint: "이 파일을 시스템 기본 편집기로 엽니다",
    no_mcp_found: "MCP 서버를 찾을 수 없습니다.",
    check_connections: "연결 확인",
    check_connections_hint: "`claude mcp list` 실행 — 구성된 모든 서버를 상태 점검합니다(서버를 직접 시작하므로 시간이 걸릴 수 있음)",
    mcp_connected: "연결됨",
    mcp_pending: "승인 대기 중",
    mcp_not_checked: "확인 안 됨",
    no_plugins_found: "플러그인을 찾을 수 없습니다.",
    no_commands_found: "사용자 지정 명령을 찾을 수 없습니다.",
    no_subagents_found: "서브에이전트를 찾을 수 없습니다.",
    no_hooks_found: "훅을 찾을 수 없습니다.",
    mcp_note: "실시간 연결 상태: GUI에서 시작한 세션은 init 메시지에서 가져오고, \"연결 확인\"은 이 폴더에서 `claude mcp list`를 실행합니다.",
    mcp_live_session: "라이브 세션",
    mcp_no_tools: "아직 보고된 도구 없음",
    commands_note: "내장 슬래시 명령은 실시간 세션에서 CLI가 나열합니다.",
    hooks_configured: "구성됨",
    hooks_recent_activity: "최근 활동",
    hooks_recent_hint: "열린 세션과 실시간 채팅에 기록된 훅 실행",
    no_hook_runs: "아직 기록된 훅 실행이 없습니다 — 훅 활동이 있는 세션을 여세요.",
    hook_output: "상세 정보",
    statusline: "상태 표시줄",
    no_statusline: "settings에 statusLine이 구성되어 있지 않습니다.",
    statusline_no_command: "statusLine에 command 항목이 없습니다.",
    run_preview: "미리보기 실행",
    preview_first_render: "미리보기 (첫 렌더링):",
    perm_scope_gone: "이 프로젝트는 더 이상 인덱스에 없습니다 — 다른 범위를 선택하세요.",
    user_settings_label: "사용자 설정",
    user_settings_combo: "사용자 설정 (~/.claude/settings.json)",
    perm_gone: "(없어짐)",
    perm_allow_list: "허용 — 묻지 않고 실행",
    perm_ask_list: "확인 — 항상 물어보기",
    perm_deny_list: "거부 — 절대 실행하지 않음",
    no_rules: "(규칙 없음)",
    remove_rule: "규칙 제거",
    add_rule: "규칙 추가:",
    add_rule_hint: "Bash(npm run test:*)",
    add_btn: "추가",
    saving_will_change: "저장 시 변경되는 내용:",
    save: "저장",
    revert: "되돌리기",
    unsaved_changes: "저장되지 않은 변경",
    reset_draft: "초안 초기화",
    unchanged: "변경 없음",
    settings_merged_note: "병합된 실효 설정 (사용자 + 프로젝트 + 로컬).",
    settings_provenance: "각 설정의 출처",
    settings_provenance_hint: "병합 트리의 각 키별: 실제 적용되는 파일이 먼저, 그것이 대체하는 파일이 이어집니다.",
    scope_user: "사용자 설정",
    scope_project: "프로젝트 설정",
    scope_local: "프로젝트 로컬 설정",
    edit_user_settings: "사용자 설정 편집…",
    must_be_json_object: "설정은 JSON 객체여야 합니다",
    claude_cli_found: "claude CLI: 있음",
    oc_cli_found: "opencode CLI: 있음",
    oc_cli_not_found: "opencode CLI: PATH에서 찾을 수 없음",
    search_index_section: "검색 인덱스",
    rebuild_index: "인덱스 재구축",
    rebuild_index_hint: "검색 인덱스를 버리고 모든 세션 기록을 처음부터 다시 읽습니다(오래되었거나 일치하지 않는 인덱스를 수정)",
    rebuilding: "재구축 중…",
    claude_cli_not_found: "claude CLI: PATH에서 찾을 수 없음",
    data_locations: "데이터 위치",
    check_updates: "시작 시 업데이트 확인",
    check_updates_hint: "AIG 시작 시 출처당 일반 HTTPS 요청 한 번 — claude CLI는 npm \
         레지스트리, AIG 자체는 아래 URL. 버전이나 사용 데이터는 어디에도 전송하지 \
         않습니다; 기본값은 꺼짐.",
    update_url: "AIG 릴리스 URL:",
    update_url_hint: "선택 사항 — \"version\" 또는 GitHub 스타일 \"tag_name\" 필드가 있는 \
         JSON, 예: https://api.github.com/repos/OWNER/REPO/releases/latest",
    check_now: "지금 확인",
    checking: "확인 중…",
    updates_section: "업데이트",
};

/// The tables must differ in language (sanity for the test below).
#[cfg(test)]
pub fn tables() -> &'static [&'static Strings] {
    static TABLES: std::sync::OnceLock<[&'static Strings; 2]> = std::sync::OnceLock::new();
    TABLES.get_or_init(|| [&EN, &KO])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spot-checks representative fields for emptiness in both languages —
    /// an empty entry is almost always a missed translation. (Missing
    /// *fields* are already a compile error: both statics share one
    /// struct.)
    #[test]
    fn no_empty_strings_in_either_language() {
        for t in tables() {
            assert!(!t.prefs_title.is_empty(), "{:?}: prefs_title", t.lang);
            assert!(
                !t.no_sessions_found.is_empty(),
                "{:?}: no_sessions_found",
                t.lang
            );
            assert!(
                !t.permission_title.is_empty(),
                "{:?}: permission_title",
                t.lang
            );
            assert!(!t.no_matches.is_empty(), "{:?}: no_matches", t.lang);
            assert!(!t.resume_hover.is_empty(), "{:?}: resume_hover", t.lang);
            assert!(
                !t.general_footnote.is_empty(),
                "{:?}: general_footnote",
                t.lang
            );
        }
    }

    /// The two languages are actually different where it matters, and the
    /// struct is wired to the right table.
    #[test]
    fn tables_match_their_language() {
        assert_eq!(EN.lang, Lang::En);
        assert_eq!(KO.lang, Lang::Ko);
        assert_ne!(EN.prefs_title, KO.prefs_title);
        assert_ne!(EN.find, KO.find);
        assert_eq!(Lang::En.strings().prefs_title, EN.prefs_title);
        assert_eq!(Lang::Ko.strings().prefs_title, KO.prefs_title);
    }

    /// Indexed lists (prefs tabs, date presets) must have the same length
    /// in both languages: state stores only the index, so a mismatch
    /// would break saved filters / tab selection.
    #[test]
    fn indexed_lists_have_identical_lengths() {
        assert_eq!(EN.prefs_sections.len(), KO.prefs_sections.len());
        assert_eq!(EN.prefs_tabs.len(), KO.prefs_tabs.len());
        assert_eq!(EN.oc_tabs.len(), KO.oc_tabs.len());
        assert_eq!(EN.date_presets.len(), KO.date_presets.len());
        assert_eq!(
            EN.date_presets.len(),
            4,
            "state::search_cutoff_ms maps indices 1..3"
        );
        // The prefs tests locate tabs by EN name.
        assert!(EN.prefs_tabs.contains(&"Settings"));
        assert!(EN.prefs_sections.contains(&"Theme"));
        assert_eq!(EN.prefs_sections.len(), 5, "state::prefs_section order");
        assert_eq!(EN.oc_tabs.len(), 6, "opencode section subtab order");
    }

    /// Locale detection: Korean locales (any ko_* variant, any case)
    /// select Korean; everything else falls back to English.
    #[test]
    fn detect_from_locale_strings() {
        assert_eq!(Lang::detect_from("ko_KR.UTF-8"), Lang::Ko);
        assert_eq!(Lang::detect_from("KO_kr"), Lang::Ko);
        assert_eq!(Lang::detect_from("korean"), Lang::Ko);
        assert_eq!(Lang::detect_from("en_US.UTF-8"), Lang::En);
        assert_eq!(Lang::detect_from("de_DE"), Lang::En);
        assert_eq!(Lang::detect_from(""), Lang::En);
    }

    /// Language keys roundtrip through the config file format.
    #[test]
    fn lang_keys_roundtrip() {
        for lang in [Lang::En, Lang::Ko] {
            assert_eq!(Lang::from_key(lang.key()), lang);
        }
        assert_eq!(Lang::from_key("ko"), Lang::Ko);
        assert_eq!(Lang::from_key("anything-else"), Lang::En);
    }

    /// The sidebar/prefs error notes are classified by substring against
    /// the exact error strings aig-opencode produces — pin every shape:
    /// the spawn error (CLI missing), the two service-start failures,
    /// the wrapped spawn error inside a service failure (still the
    /// missing CLI), the too-old CLI (bare and service-wrapped), and a
    /// plain API failure.
    #[test]
    fn oc_error_classification_matches_transport_errors() {
        use OcErrorKind as K;
        assert_eq!(
            oc_error_kind("could not start `opencode`: program not found"),
            K::CliMissing
        );
        assert_eq!(
            oc_error_kind(
                "opencode service failed to start: could not start `opencode`: program not found"
            ),
            K::CliMissing
        );
        assert_eq!(
            oc_error_kind("opencode CLI is too old: found 1.9.15, needs 2.0.0 or newer"),
            K::CliTooOld
        );
        // ensure_service wraps every error in its own prefix — the
        // too-old class must survive that wrap.
        assert_eq!(
            oc_error_kind(
                "opencode service failed to start: opencode CLI is too old: found 1.9.15, \
                 needs 2.0.0 or newer"
            ),
            K::CliTooOld
        );
        assert_eq!(
            oc_error_kind(
                "opencode service failed to start: `opencode service start` failed: boom"
            ),
            K::ServiceFailed
        );
        assert_eq!(
            oc_error_kind("opencode service did not come up within 30s"),
            K::ServiceFailed
        );
        assert_eq!(
            oc_error_kind("`opencode api get /api/session?limit=100` failed: weird detail"),
            K::Raw
        );
    }

    /// Provider-failure classes: the exact strings a failed opencode
    /// turn reports for a too-large request (HTTP 413, the real 2.3.0
    /// shape from the user's session) and a rate limit (HTTP 429), plus
    /// the guards — the status patterns need context ("http 413", "413
    /// request") so digit runs inside session/message ids never match.
    #[test]
    fn oc_error_classification_matches_provider_failures() {
        use OcErrorKind as K;
        // 413: the live-send error and the failed-turn error message.
        assert_eq!(
            oc_error_kind("opencode: Provider request failed with HTTP 413"),
            K::PayloadTooLarge
        );
        assert_eq!(
            oc_error_kind("413 Request Entity Too Large"),
            K::PayloadTooLarge
        );
        assert_eq!(
            oc_error_kind("ai error: request entity too large"),
            K::PayloadTooLarge
        );
        assert_eq!(
            oc_error_kind("ai error: content too large for the model"),
            K::PayloadTooLarge
        );
        // 429: live and turn shapes.
        assert_eq!(
            oc_error_kind("opencode: Provider request failed with HTTP 429"),
            K::RateLimited
        );
        assert_eq!(oc_error_kind("429 Too Many Requests"), K::RateLimited);
        assert_eq!(
            oc_error_kind("provider rate limit exceeded, retry later"),
            K::RateLimited
        );
        // Guards: digit runs inside ids and unrelated numbers must stay
        // Raw — 413/429 alone (without "http "/"… request" context)
        // never classify.
        assert_eq!(
            oc_error_kind(
                "`opencode api get /api/session/ses_274101a630019gMCgm4MKI43up/message?limit=413` failed: weird detail"
            ),
            K::Raw
        );
        assert_eq!(
            oc_error_kind("opencode: model CodeLLMMax costs 429 tokens"),
            K::Raw
        );
    }

    /// Failed-turn cards and composer errors carry the friendly,
    /// actionable text for the known classes — proposing /compact for
    /// 413 in both languages — and keep the raw detail otherwise.
    #[test]
    fn provider_failure_text_is_friendly_in_both_languages() {
        let four13 = "Provider request failed with HTTP 413";
        let four29 = "Provider request failed with HTTP 429";
        for t in [&EN, &KO] {
            let card = t.turn_failed(four13);
            assert!(card.contains("413"), "{:?}: status kept: {card}", t.lang);
            assert!(
                card.to_lowercase().contains("compact"),
                "{:?}: 413 card proposes a compaction: {card}",
                t.lang
            );
            let card = t.turn_failed(four29);
            assert!(card.contains("429"), "{:?}: status kept: {card}", t.lang);
            assert!(
                !card.to_lowercase().contains("compact"),
                "{:?}: 429 card is about waiting, not compacting: {card}",
                t.lang
            );
            // Unknown failures keep the raw detail for debugging.
            assert!(
                t.turn_failed("weird provider detail")
                    .contains("weird provider detail"),
                "{:?}: raw turn failure keeps its detail",
                t.lang
            );
            // The composer error prefixes the friendly text with the
            // raw detail in parentheses.
            let err = t.oc_error(four13);
            assert!(
                err.contains("compact") && err.contains(four13),
                "{:?}: live 413 error is friendly AND keeps detail: {err}",
                t.lang
            );
        }
    }
}
