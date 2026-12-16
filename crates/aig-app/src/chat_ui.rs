//! Central panel: transcript rendering shared by replayed sessions and live
//! chats, plus the composer for live chats.

use aig_core::{
    ContentBlock, MessageKind, MetaLine, TranscriptContent, TranscriptEntry, UserContent,
};
use aig_render::markdown::markdown;
use aig_render::theme::Theme;

use crate::chat::ChatTab;
use crate::state::OpenSession;

// ---------------------------------------------------------------------------
// Replayed session view
// ---------------------------------------------------------------------------

pub fn show_session(
    ui: &mut egui::Ui,
    theme: &Theme,
    session: &mut OpenSession,
    filter: &MessageFilter,
    t: &'static crate::i18n::Strings,
    ac_ctx: &crate::autocomplete::AcCtx,
) {
    // Async initial load (opencode sessions opened from the sidebar):
    // a spinner in place of the whole view until the service delivers,
    // or the load error if it never does — never a frozen window, and
    // nothing to type into until the conversation is actually there.
    if let Some(oc) = session.oc.as_ref() {
        if oc.loading {
            ui.vertical_centered(|ui| {
                ui.add_space(48.0);
                ui.add(egui::Spinner::new().size(28.0));
                ui.label(egui::RichText::new(t.oc_loading_session).color(theme.text_dim));
            });
            return;
        }
    }
    // The composer lives in a nested bottom panel: show_inside reserves
    // its space synchronously, so it is always visible at the bottom and
    // the toolbar/transcript above can never push it off-screen.
    // Which composer depends on the backend: claude's resumes the CLI
    // (`claude --resume`, same session id); opencode's prompts the
    // service and polls for the streamed turn.
    let is_claude = session.summary.backend == aig_core::Backend::Claude;
    if is_claude {
        egui::TopBottomPanel::bottom(
            egui::Id::new("session_composer_panel").with(&session.summary.session_id),
        )
        .frame(egui::Frame::NONE)
        .resizable(false)
        .show_inside(ui, |ui| {
            ui.add_space(4.0);
            ui.separator();

            // Multi-line composer: Enter resumes this session live (claude
            // --resume, same session id — the transcript keeps growing) and
            // delivers the typed prompt; Shift+Enter adds a line.
            let mut send_clicked = false;
            attachment_row(
                ui,
                theme,
                t,
                &mut session.attachments,
                session.attach_error.as_deref(),
            );
            let input_id = egui::Id::new("session_composer").with(&session.summary.session_id);
            let output = egui::TextEdit::multiline(&mut session.composer_input)
                .id(input_id)
                .hint_text(t.resume_hint)
                .desired_rows(4)
                .desired_width(ui.available_width())
                .show(ui);
            let resp = output.response;

            // Autocomplete (roadmap 10), as in the live composer: the popup
            // wins Up/Down/Enter/Tab/Escape over send and history recall.
            let cursor = output.cursor_range.map(|r| r.primary.index);
            session.ac.update(&session.composer_input, cursor, *ac_ctx);
            let mut apply = None;
            if resp.has_focus() {
                match session
                    .ac
                    .handle_keys(ui, &session.composer_input, cursor.unwrap_or(0))
                {
                    crate::autocomplete::AcAction::Accept => {
                        apply = Some(session.ac.selected);
                    }
                    crate::autocomplete::AcAction::Dismiss => {
                        session.ac.update(&session.composer_input, None, *ac_ctx);
                    }
                    crate::autocomplete::AcAction::None => {}
                }
            }
            if let (Some(i), Some(caret)) = (apply, cursor) {
                let (new_input, new_caret) = session.ac.apply_at(&session.composer_input, caret, i);
                session.composer_input = new_input;
                set_textedit_caret(ui.ctx(), input_id, new_caret);
                session.ac.update(&session.composer_input, None, *ac_ctx);
            }
            if let Some(i) = crate::autocomplete::popup(&resp, &session.ac, theme) {
                if let Some(caret) = cursor {
                    let (new_input, new_caret) =
                        session.ac.apply_at(&session.composer_input, caret, i);
                    session.composer_input = new_input;
                    set_textedit_caret(ui.ctx(), input_id, new_caret);
                }
                session.ac.update(&session.composer_input, None, *ac_ctx);
            }

            let enter_to_send = ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
            if resp.has_focus() && enter_to_send && !session.ac.is_open() {
                send_clicked = true;
                resp.request_focus();
            }
            // Prompt recall, as in the chat composer.
            if resp.has_focus() && !session.ac.is_open() {
                if resp.changed() {
                    session.history.stop_browsing();
                }
                let up = ui.input(|i| i.key_pressed(egui::Key::ArrowUp));
                let down = ui.input(|i| i.key_pressed(egui::Key::ArrowDown));
                if up && (session.composer_input.trim().is_empty() || session.history.browsing()) {
                    session.history.up(&mut session.composer_input);
                }
                if down && session.history.browsing() {
                    session.history.down(&mut session.composer_input);
                }
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                // Image attach (roadmap 10): staged as chips above the input
                // and carried into the live chat on resume.
                if ui.button("📎").on_hover_text(t.attach_image).clicked() {
                    prompt_attach(&mut session.attachments, &mut session.attach_error, t);
                }
                if ui
                    .button(t.resume_btn)
                    .on_hover_text(t.resume_hover)
                    .clicked()
                {
                    send_clicked = true;
                }
                // Hint truncates in narrow windows rather than widening the
                // composer row (labels don't wrap inside a horizontal).
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(t.enter_to_send)
                            .small()
                            .color(theme.text_faint),
                    )
                    .truncate(),
                );
            });
            // Resume fires on text, staged images, or both (roadmap 10).
            if send_clicked
                && (!session.composer_input.trim().is_empty() || !session.attachments.is_empty())
            {
                session.resume_request = Some(session.composer_input.trim().to_string());
                session.composer_input.clear();
            }
            ui.add_space(4.0);
        });
    } else {
        oc_composer(ui, theme, session, t);
    }

    // Minimap strip on the right edge: one tick per transcript entry
    // (tool calls accent-colored), click to jump to that entry. Added
    // before the toolbar so it reserves its slim width from everything
    // that follows.
    egui::SidePanel::right(egui::Id::new("session_minimap").with(&session.summary.session_id))
        .frame(egui::Frame::NONE)
        .resizable(false)
        .exact_width(14.0)
        .show_inside(ui, |ui| minimap(ui, theme, session, t));

    // Terminal panel (right side, toggled from the toolbar): every
    // command the session ran with its result, in monospace — a
    // terminal-style view. Added after the minimap so the minimap keeps
    // the far right edge and the panel sits between it and the
    // transcript.
    if session.terminal_open {
        egui::SidePanel::right(egui::Id::new("session_terminal").with(&session.summary.session_id))
            .frame(egui::Frame::NONE)
            .resizable(true)
            .default_width(380.0)
            .min_width(220.0)
            .show_inside(ui, |ui| terminal_panel(ui, theme, session, t));

        // Grab-space gap: the panel's resize handle is a thin strip on
        // its left edge with a ~5px grab radius on each side, and the
        // transcript's scrollbar hugs that same edge — without a
        // spacer the two compete for the pointer and the splitter is
        // nearly impossible to grab. A small dead strip (plain
        // background, no widgets) keeps them apart; the resize grab
        // still reaches across it.
        egui::SidePanel::right(
            egui::Id::new("session_terminal_gap").with(&session.summary.session_id),
        )
        .frame(egui::Frame::NONE)
        .resizable(false)
        .exact_width(8.0)
        .show_inside(ui, |_| {});
    }

    // Nothing rendered below may paint into the reserved side panels:
    // egui panels shrink the sibling layout rect but NOT the clip rect,
    // so any widget that lays out past the reserved width (wide
    // markdown tables were the live case) would paint over the panel's
    // background. Widgets are bounded at the source (tables scroll,
    // like code blocks); this clip is the backstop that keeps a single
    // oversized widget from breaking the whole layout.
    ui.set_clip_rect(ui.clip_rect().intersect(ui.available_rect_before_wrap()));

    // Toolbar: laid out FIRST in the remaining space (top-down), so it
    // always gets its space. Infrequent actions (fold/export/fork/
    // compare/annotations/tool jumps) are packed into ONE menu — they
    // each have a keyboard shortcut, hinted on the menu items and
    // handled by [`session_shortcuts`] (called by the app layer so only
    // the eligible pane consumes them).
    let mut export_clicked = false;
    ui.horizontal_wrapped(|ui| {
        ui.menu_button("☰", |ui| {
            let hint = shortcut_hint(ui);
            if ui
                .add(egui::Button::new(t.fold_all).shortcut_text(hint(&SessionShortcuts::FOLD_ALL)))
                .on_hover_text(t.fold_all_hint)
                .clicked()
            {
                // Everything defaults to folded, so folding all just
                // drops the user's opened exceptions.
                session.fold_all(true, std::iter::empty());
            }
            if ui
                .add(
                    egui::Button::new(t.unfold_all)
                        .shortcut_text(hint(&SessionShortcuts::UNFOLD_ALL)),
                )
                .clicked()
            {
                // Unfolding means opening every foldable block
                // explicitly — the set is "opened by the user".
                let all_ids: Vec<String> = foldable_ids(&session.entries).collect();
                session.fold_all(false, all_ids.into_iter());
            }
            ui.separator();
            if ui
                .add(egui::Button::new(t.export_btn).shortcut_text(hint(&SessionShortcuts::EXPORT)))
                .on_hover_text(t.export_hint)
                .clicked()
            {
                export_clicked = true;
            }
            if ui
                .add(egui::Button::new(t.fork_btn).shortcut_text(hint(&SessionShortcuts::FORK)))
                .on_hover_text(t.fork_hint)
                .clicked()
            {
                session.fork_requested = true;
            }
            // opencode sessions compact through the service (§15.4
            // step 4); the summarization runs like a turn.
            if session.oc.is_some() {
                let busy = session.oc.as_ref().is_some_and(|o| o.busy);
                if ui
                    .add_enabled(!busy, egui::Button::new(t.oc_compact))
                    .on_hover_text(t.oc_compact_hint)
                    .clicked()
                {
                    if let Some(oc) = session.oc.as_mut() {
                        oc.compact = true;
                    }
                }
            }
            if ui
                .add(
                    egui::Button::new(t.compare_btn)
                        .shortcut_text(hint(&SessionShortcuts::COMPARE)),
                )
                .on_hover_text(t.compare_hint)
                .clicked()
            {
                session.compare_requested = true;
            }
            ui.separator();
            if ui
                .add(
                    egui::Button::new(t.prev_tool)
                        .shortcut_text(hint(&SessionShortcuts::PREV_TOOL)),
                )
                .on_hover_text(t.jump_prev_tool)
                .clicked()
            {
                session.jump_to_tool(false);
            }
            if ui
                .add(
                    egui::Button::new(t.next_tool)
                        .shortcut_text(hint(&SessionShortcuts::NEXT_TOOL)),
                )
                .on_hover_text(t.jump_next_tool)
                .clicked()
            {
                session.jump_to_tool(true);
            }
            ui.separator();
            if ui
                .add(
                    egui::Button::new(format!("★ {}", session.bookmarks.len()))
                        .shortcut_text(hint(&SessionShortcuts::BOOKMARKS)),
                )
                .on_hover_text(t.annotations_btn_hint)
                .clicked()
            {
                session.annotations_open = !session.annotations_open;
            }
            // Delete lives behind the same confirmation as the sidebar
            // right-click; live (recently written) sessions are refused,
            // with the reason on the disabled item's hover.
            let del_btn = ui.add_enabled(
                !session.summary.is_live(),
                egui::Button::new(t.delete_session),
            );
            if del_btn.clicked() {
                session.delete_requested = true;
            }
            del_btn.on_disabled_hover_text(t.delete_live_refused);
        })
        .response
        .on_hover_text(t.session_menu);
        // Terminal panel toggle, visible in the toolbar row (not buried
        // in the ☰ menu): selectable so the pressed state shows whether
        // the panel is open.
        let term_resp = ui
            .add(egui::Button::selectable(
                session.terminal_open,
                t.terminal_btn,
            ))
            .on_hover_text(t.terminal_btn_hint);
        // Test probe: stable id over the button's rect — menu content
        // only renders when the menu is open, so this marker proves the
        // toggle sits in the always-visible toolbar row.
        let _ = ui.interact(
            term_resp.rect,
            egui::Id::new("terminal_toggle_marker").with(&session.summary.session_id),
            egui::Sense::hover(),
        );
        if term_resp.clicked() {
            session.terminal_open = !session.terminal_open;
        }
        if session.summary.is_live() {
            ui.label(egui::RichText::new(t.live_badge).small().color(theme.live));
        }
        let messages = session
            .entries
            .iter()
            .filter(|e| matches!(e.kind, MessageKind::User | MessageKind::Assistant))
            .count();
        ui.weak(t.n_messages(messages));
        // The transcript path can be far longer than a narrow window; it
        // must never widen the toolbar (and with it the whole session
        // view) — truncate to the remaining space, full path on hover.
        let path = session.summary.file_path.display().to_string();
        ui.add(
            egui::Label::new(egui::RichText::new(path.clone()).color(theme.text_faint)).truncate(),
        )
        .on_hover_text(path);
    });
    ui.separator();
    // Notes & bookmarks panel, toggled from the toolbar.
    if session.annotations_open {
        let entries = &session.entries;
        let bookmarks = &session.bookmarks;
        if let Some(uuid) = annotations_panel(ui, theme, entries, bookmarks, &mut session.notes, t)
        {
            // A bookmark was clicked: highlight it and scroll to it.
            session.highlight = Some(uuid);
            session.jump_pending = true;
        }
    }
    if export_clicked {
        let md = aig_core::export_markdown(&session.summary.title, &session.entries);
        let file_name = format!("{}.md", session.summary.session_id);
        if let Some(path) = rfd::FileDialog::new()
            .set_title(t.export_title)
            .set_file_name(file_name)
            .save_file()
        {
            if let Err(e) = std::fs::write(&path, md) {
                session.export_error = Some(format!("{path:?}: {e}"));
            }
        }
    }
    if let Some(err) = session.export_error.take() {
        egui::Frame::new()
            .fill(theme.tool_error)
            .corner_radius(egui::CornerRadius::same(theme.radius as u8))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.label(egui::RichText::new(t.export_failed(&err)).color(theme.warning));
            });
    }
    ui.add_space(4.0);

    // A failed initial load with no transcript: the error in place of
    // the (empty) transcript view. (The loading spinner itself lives at
    // the top of the view — the composer must not render either.)
    if let Some(oc) = session.oc.as_ref() {
        if let Some(err) = &oc.error {
            if session.entries.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(16.0);
                    ui.label(egui::RichText::new(err).small().color(theme.warning));
                });
                return;
            }
        }
    }

    // Transcript fills everything between toolbar and composer.
    let mut jumped = false;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .stick_to_bottom(session.auto_scroll)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Test probe: the transcript's allocated width. Panels
            // (minimap, terminal) reserve first, so this rect's right
            // edge must stay clear of them — tests assert the terminal
            // panel doesn't render behind the bubbles.
            let _ = ui.interact(
                ui.max_rect(),
                egui::Id::new("transcript_width_marker").with(&session.summary.session_id),
                egui::Sense::hover(),
            );
            // Windowed opencode transcripts: a sentinel at the very top
            // fetches the next-older page on demand. The full
            // conversation is one click per page — big sessions stay
            // cheap to open and hold in memory.
            if let Some(oc) = session.oc.as_ref() {
                if oc.older_loading {
                    ui.vertical_centered(|ui| {
                        ui.add_space(8.0);
                        // Test probe: the in-flight variant of the
                        // sentinel (spinner, no button).
                        let probe = ui.cursor();
                        let _ = ui.interact(
                            probe,
                            egui::Id::new("load_older_loading_marker")
                                .with(&session.summary.session_id),
                            egui::Sense::hover(),
                        );
                        ui.add(egui::Spinner::new().size(14.0));
                        ui.label(
                            egui::RichText::new(t.oc_loading_older)
                                .size(12.0)
                                .color(theme.text_dim),
                        );
                        ui.add_space(4.0);
                    });
                } else if let Some(cursor) = oc.older_cursor.clone() {
                    let sid = session.summary.session_id.clone();
                    ui.vertical_centered(|ui| {
                        ui.add_space(6.0);
                        // Test probe: the armed sentinel (button present,
                        // at this rect). Absent when the window covers
                        // the whole session.
                        let probe = ui.cursor();
                        let _ = ui.interact(
                            probe,
                            egui::Id::new("load_older_marker").with(&session.summary.session_id),
                            egui::Sense::hover(),
                        );
                        if ui
                            .small_button(
                                egui::RichText::new(t.oc_load_older)
                                    .size(12.0)
                                    .color(theme.text_dim),
                            )
                            .clicked()
                        {
                            // Reading history: the view must not fight
                            // the prepend by sticking to the bottom.
                            session.auto_scroll = false;
                            if let Some(oc) = session.oc.as_mut() {
                                oc.older_loading = true;
                            }
                            crate::opencode_ui::spawn_older(ui.ctx().clone(), sid, cursor);
                        }
                        ui.add_space(2.0);
                    });
                }
            }
            // An older page just prepended: scroll the entry the user
            // was reading at back into view (prepending shifts the
            // whole window down). Same mechanics as the search-hit
            // jump, without the highlight.
            let mut hold_position = session.scroll_to_uuid.clone();
            // Consecutive bookkeeping notes merge into one folded group
            // (a burst of system lines must not fill the screen).
            for run in group_note_runs(&session.entries, session.highlight.as_deref()) {
                match run {
                    EntryRun::Single(e) => {
                        if session.highlight.as_deref() == Some(e.uuid.as_str()) {
                            // Search-hit marker: outlined frame; the first frame
                            // after the jump also scrolls it into view.
                            let inner = egui::Frame::new()
                                .fill(theme.accent_dim)
                                .stroke(egui::Stroke::new(1.5_f32, theme.accent))
                                .corner_radius(egui::CornerRadius::same(theme.radius as u8))
                                .inner_margin(egui::Margin::same(4))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    entry(
                                        ui,
                                        theme,
                                        e,
                                        &mut session.folded,
                                        filter,
                                        &mut session.bookmarks,
                                        t,
                                    );
                                });
                            if session.jump_pending {
                                inner.response.scroll_to_me(Some(egui::Align::Center));
                                jumped = true;
                            }
                            if hold_position.as_deref() == Some(e.uuid.as_str()) {
                                inner.response.scroll_to_me(Some(egui::Align::Min));
                                hold_position = None;
                            }
                        } else {
                            // Capture where this entry starts: an
                            // older-page prepend scrolls the entry the
                            // user was reading at back to the top of
                            // the viewport.
                            let entry_top = ui.cursor();
                            entry(
                                ui,
                                theme,
                                e,
                                &mut session.folded,
                                filter,
                                &mut session.bookmarks,
                                t,
                            );
                            if hold_position.as_deref() == Some(e.uuid.as_str()) {
                                ui.scroll_to_rect(entry_top, Some(egui::Align::Min));
                                hold_position = None;
                            }
                        }
                    }
                    EntryRun::Notes(notes) => {
                        note_group(
                            ui,
                            theme,
                            &notes,
                            &mut session.folded,
                            filter,
                            &mut session.bookmarks,
                            t,
                        );
                    }
                }
            }
            // Test probe: the transcript's laid-out extent. Allocated
            // width (the probe above) is only half the story — widgets
            // that cannot wrap (markdown tables, code) used to lay out
            // past the reserved column and paint over the terminal
            // panel. Everything that renders here must stay inside the
            // allocated rect.
            let _ = ui.interact(
                ui.min_rect(),
                egui::Id::new("transcript_extent_marker").with(&session.summary.session_id),
                egui::Sense::hover(),
            );
        });
    if jumped {
        session.jump_pending = false;
    }
    // Consumed either way: an unmatched target (filtered-out entry,
    // cleared highlight) must not scroll on a later frame.
    session.scroll_to_uuid = None;
    // Escape dismisses the search-hit highlight.
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) && session.highlight.is_some() {
        session.highlight = None;
    }
}

fn foldable_ids(entries: &[TranscriptEntry]) -> impl Iterator<Item = String> + '_ {
    // Fold ids are per block ("{uuid}:{block_index}" — see
    // entry/block_ui), not per entry, so enumerate the foldable blocks of
    // each message. A plain uuid here would match nothing, making "Unfold
    // all" insert dead ids — i.e. fold everything.
    entries.iter().flat_map(entry_foldable_ids)
}

/// Foldable-block ids of one entry ("{uuid}:{block_index}" for each
/// collapsible block).
///
/// Collapsible blocks: assistant Thinking / ToolUse / Unknown, and user
/// ToolResult / Unknown (plain text and images are always visible).
pub(crate) fn entry_foldable_ids(e: &TranscriptEntry) -> impl Iterator<Item = String> + '_ {
    use aig_core::UserContent;
    let foldable = |b: &ContentBlock| {
        matches!(
            b,
            ContentBlock::ToolUse { .. }
                | ContentBlock::Thinking(_)
                | ContentBlock::ToolResult { .. }
                | ContentBlock::Unknown(_)
        )
    };
    let blocks: Box<dyn Iterator<Item = (String, usize, &ContentBlock)>> = match &e.content {
        Some(TranscriptContent::Assistant(bs)) => Box::new(
            bs.iter()
                .enumerate()
                .map(move |(bi, b)| (e.uuid.clone(), bi, b)),
        ),
        Some(TranscriptContent::User(UserContent::Blocks(bs))) => Box::new(
            bs.iter()
                .enumerate()
                .map(move |(bi, b)| (e.uuid.clone(), bi, b)),
        ),
        _ => Box::new(std::iter::empty()),
    };
    blocks
        .filter(move |(_, _, b)| foldable(b))
        .map(|(uuid, bi, _)| format!("{uuid}:{bi}"))
}

// ---------------------------------------------------------------------------
// Message visibility & note grouping

/// Which optional message categories are hidden from transcripts.
/// Persisted in the app config (`hideMessageTypes`) and editable in
/// Preferences → General.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MessageFilter {
    /// CLI bookkeeping notes: system notices, hook summaries, turn
    /// durations, unknown line types. Queued prompts stay visible (they
    /// are user-driven).
    pub hide_system: bool,
    /// Assistant thinking blocks.
    pub hide_thinking: bool,
    /// Tool result cards.
    pub hide_results: bool,
    /// Tool call cards (commands: Read/Bash/… runs).
    pub hide_commands: bool,
}

impl MessageFilter {
    const SYSTEM_KEY: &'static str = "system";
    const THINKING_KEY: &'static str = "thinking";
    const RESULTS_KEY: &'static str = "results";
    const COMMANDS_KEY: &'static str = "commands";

    /// Keys of every category this filter hides (persistence order).
    pub fn hidden_keys(&self) -> Vec<&'static str> {
        let mut keys = Vec::new();
        if self.hide_system {
            keys.push(Self::SYSTEM_KEY);
        }
        if self.hide_thinking {
            keys.push(Self::THINKING_KEY);
        }
        if self.hide_results {
            keys.push(Self::RESULTS_KEY);
        }
        if self.hide_commands {
            keys.push(Self::COMMANDS_KEY);
        }
        keys
    }

    /// Build from persisted keys; unknown keys are ignored.
    pub fn from_keys<'a>(keys: impl IntoIterator<Item = &'a str>) -> Self {
        let mut filter = Self::default();
        for key in keys {
            match key {
                Self::SYSTEM_KEY => filter.hide_system = true,
                Self::THINKING_KEY => filter.hide_thinking = true,
                Self::RESULTS_KEY => filter.hide_results = true,
                Self::COMMANDS_KEY => filter.hide_commands = true,
                _ => {}
            }
        }
        filter
    }

    /// Does this filter hide the given meta line? Only Notes can be
    /// hidden — queued prompts and mid-turn messages are user-driven.
    fn hides_meta(&self, meta: &aig_core::MetaLine) -> bool {
        matches!(meta, aig_core::MetaLine::Note { .. }) && self.hide_system
    }

    /// Does this filter hide the given content block?
    fn hides_block(&self, block: &ContentBlock) -> bool {
        match block {
            ContentBlock::Thinking(_) => self.hide_thinking,
            ContentBlock::ToolUse { .. } => self.hide_commands,
            ContentBlock::ToolResult { .. } => self.hide_results,
            _ => false,
        }
    }
}

/// One element of the transcript render plan: a single entry, or a run
/// of consecutive bookkeeping notes merged under one fold.
enum EntryRun<'a> {
    Single(&'a TranscriptEntry),
    Notes(Vec<&'a TranscriptEntry>),
}

/// Plan entry rendering: consecutive bookkeeping notes (system notices,
/// hook summaries, turn durations, …) merge into one folded group — a
/// burst of 20 system lines becomes a single "System · 20" row instead
/// of filling the screen. The highlighted entry (search hit, tool jump)
/// always stays on its own so the highlight frame can wrap it.
fn group_note_runs<'a>(
    entries: &'a [TranscriptEntry],
    highlight: Option<&str>,
) -> Vec<EntryRun<'a>> {
    fn flush<'a>(notes: &mut Vec<&'a TranscriptEntry>, runs: &mut Vec<EntryRun<'a>>) {
        match notes.as_slice() {
            [] => {}
            [only] => runs.push(EntryRun::Single(only)),
            many => runs.push(EntryRun::Notes(many.to_vec())),
        }
        notes.clear();
    }

    let mut runs = Vec::new();
    let mut notes: Vec<&TranscriptEntry> = Vec::new();
    for e in entries {
        let is_note = matches!(
            aig_core::sessions::meta_line(e),
            Some(aig_core::MetaLine::Note { .. })
        );
        if is_note && highlight != Some(e.uuid.as_str()) {
            notes.push(e);
        } else {
            flush(&mut notes, &mut runs);
            runs.push(EntryRun::Single(e));
        }
    }
    flush(&mut notes, &mut runs);
    runs
}

/// Render a merged run of bookkeeping notes as one folded group.
fn note_group(
    ui: &mut egui::Ui,
    theme: &Theme,
    entries: &[&TranscriptEntry],
    folded: &mut std::collections::HashSet<String>,
    filter: &MessageFilter,
    bookmarks: &mut std::collections::HashSet<String>,
    t: &'static crate::i18n::Strings,
) {
    if filter.hide_system {
        return; // the whole group is hidden
    }
    // Stable id: derived from the first and last member, like the meta
    // ids themselves. A group that grows (new lines appended) gets a new
    // id and folds again — exactly the wanted default for new noise.
    let id = format!(
        "meta-group-{}..{}",
        meta_id(entries[0]),
        meta_id(entries[entries.len() - 1])
    );
    collapsible(
        ui,
        theme,
        &id,
        t.system_group(entries.len()),
        folded,
        |ui, folded| {
            for e in entries {
                entry(ui, theme, e, folded, filter, bookmarks, t);
            }
        },
        theme.tool_card,
    )
    .on_hover_text(t.notes_group_hint);
}

// ---------------------------------------------------------------------------
// Minimap (session structure strip)

/// Right-edge minimap: every transcript entry is one tick, colored by what
/// it is (user turns, assistant text, tool calls, bookkeeping). Clicking a
/// tick highlights and scrolls to that entry — a map of the conversation
/// for long sessions.
fn minimap(
    ui: &mut egui::Ui,
    theme: &Theme,
    session: &mut OpenSession,
    t: &'static crate::i18n::Strings,
) {
    let n = session.entries.len();
    if n == 0 {
        return;
    }
    let size = egui::vec2(ui.available_width(), ui.available_height());
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    // Sub-pixel steps are fine: with more entries than pixels the ticks
    // blend, but hit-testing stays exact.
    let step = rect.height() / n as f32;
    let painter = ui.painter_at(rect);
    for (i, e) in session.entries.iter().enumerate() {
        let Some(color) = minimap_color(theme, e) else {
            continue; // hidden bookkeeping lines leave gaps
        };
        let seg = minimap_segment(rect, step, i);
        painter.rect_filled(seg, 0.0, color);
    }
    // Outline the currently highlighted entry (search hit, tool jump or a
    // minimap click) so the map shows where you are.
    if let Some(h) = &session.highlight {
        if let Some(i) = session.entries.iter().position(|e| e.uuid == *h) {
            let seg = minimap_segment(rect, step, i);
            painter.rect_stroke(
                seg,
                0.0,
                egui::Stroke::new(1.0_f32, theme.text),
                egui::StrokeKind::Middle,
            );
        }
    }
    if resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let i = minimap_hit(rect, step, n, pos);
            session.highlight = Some(session.entries[i].uuid.clone());
            session.jump_pending = true;
        }
    }
    resp.on_hover_text(t.minimap_hint);
}

/// Vertical slice of entry `i` inside the minimap strip.
fn minimap_segment(rect: egui::Rect, step: f32, i: usize) -> egui::Rect {
    let y = rect.top() + step * i as f32;
    egui::Rect::from_min_max(
        egui::pos2(rect.left() + 3.0, y + step * 0.15),
        egui::pos2(rect.right() - 3.0, y + step * 0.85),
    )
}

/// Which entry a minimap click at `pos` targets.
fn minimap_hit(rect: egui::Rect, step: f32, n: usize, pos: egui::Pos2) -> usize {
    let rel = (pos.y - rect.top()).max(0.0);
    ((rel / step).floor() as usize).min(n - 1)
}

/// Right-side terminal panel: every command the session ran (any tool
/// whose input carries a `command` string — Bash on claude, bash on
/// opencode) with its result, rendered like a real terminal session:
/// `$ <highlighted command>` followed by the raw output. Clicking a
/// block jumps to its entry in the transcript.
fn terminal_panel(
    ui: &mut egui::Ui,
    theme: &Theme,
    session: &mut OpenSession,
    t: &'static crate::i18n::Strings,
) {
    // Test probe: the panel's full rect under a stable id — layout
    // tests assert the panel never grows beyond its default width
    // (long commands must not poison egui's persisted panel state).
    let _ = ui.interact(
        ui.max_rect(),
        egui::Id::new("terminal_panel_marker").with(&session.summary.session_id),
        egui::Sense::hover(),
    );
    egui::Frame::new()
        .fill(theme.code_bg)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            // Landed background extractions: apply this session's.
            // Results for other/closed sessions are dropped.
            let sid = session.summary.session_id.clone();
            for (v, pairs) in take_terminal_extracts(&sid) {
                if session.terminal_cache.pending == Some(v) {
                    session.terminal_cache.pending = None;
                    session.terminal_cache.version = v;
                    session.terminal_cache.pairs = pairs;
                }
            }

            // Stale content (first open, or the transcript changed):
            // extract off the UI thread — never stacked, one in flight
            // per session. The panel renders the spinner (or the stale
            // pairs) while it runs and swaps when it lands.
            let ver = session.transcript_version;
            if session.terminal_cache.version != ver && session.terminal_cache.pending.is_none() {
                session.terminal_cache.pending = Some(ver);
                spawn_terminal_extraction(ui.ctx().clone(), sid, ver, session.entries.clone());
            }

            // First open: nothing to show while the extraction runs.
            if session.terminal_cache.pending.is_some() && session.terminal_cache.pairs.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(24.0);
                    ui.add(egui::Spinner::new().size(24.0));
                    ui.label(
                        egui::RichText::new(t.terminal_loading)
                            .small()
                            .color(theme.text_dim),
                    );
                });
                let _ = ui.interact(
                    ui.min_rect(),
                    egui::Id::new("terminal_loading_marker").with(&session.summary.session_id),
                    egui::Sense::hover(),
                );
                return;
            }
            if session.terminal_cache.pairs.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(24.0);
                    ui.label(
                        egui::RichText::new(t.terminal_empty)
                            .small()
                            .color(theme.text_faint),
                    );
                });
                return;
            }

            // Clicks are collected and applied after the loop: the
            // pairs are borrowed from the session across the render.
            let mut jump_to: Option<String> = None;
            egui::ScrollArea::both()
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (uuid, cmd, result) in &session.terminal_cache.pairs {
                        let block = egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(6, 4))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new("$")
                                            .monospace()
                                            .strong()
                                            .color(theme.accent),
                                    );
                                    aig_render::code::code_line(ui, theme, cmd, "bash");
                                });
                                if let Some((out, is_error)) = result {
                                    if !out.is_empty() {
                                        let color = if *is_error {
                                            theme.warning
                                        } else {
                                            theme.text_dim
                                        };
                                        ui.label(
                                            egui::RichText::new(out)
                                                .monospace()
                                                .small()
                                                .color(color),
                                        );
                                    }
                                }
                            });
                        // The frame itself isn't a widget; overlay a
                        // click target so a block jumps to its entry.
                        let resp = ui.interact(
                            block.response.rect,
                            egui::Id::new("terminal_block").with(uuid),
                            egui::Sense::click(),
                        );
                        if resp.clicked() {
                            jump_to = Some(uuid.clone());
                        }
                        resp.on_hover_text(t.terminal_jump_hint);
                        ui.add_space(4.0);
                    }
                });
            if let Some(uuid) = jump_to {
                session.highlight = Some(uuid);
                session.jump_pending = true;
            }
        });
}

/// One terminal-panel block lives in [`crate::state::TerminalPair`];
/// extraction and rendering happen here.
///
/// Command/result pairs for the terminal panel, in transcript order:
/// every ToolUse whose input carries a `command` string, paired with
/// the ToolResult for its id — which may live in a later entry (claude:
/// results come back as user turns) or the same one (opencode: a
/// finished tool part yields use and result together). Owned data: the
/// caller mutates the session while iterating.
fn command_pairs(entries: &[TranscriptEntry]) -> Vec<crate::state::TerminalPair> {
    use aig_core::{ContentBlock, TranscriptContent, UserContent};

    fn blocks_of(e: &TranscriptEntry) -> Vec<&ContentBlock> {
        match &e.content {
            Some(TranscriptContent::Assistant(bs)) => bs.iter().collect(),
            Some(TranscriptContent::User(UserContent::Blocks(bs))) => bs.iter().collect(),
            _ => Vec::new(),
        }
    }

    let mut results = std::collections::HashMap::new();
    for e in entries {
        for b in blocks_of(e) {
            if let ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } = b
            {
                results.insert(tool_use_id.clone(), (content.clone(), *is_error));
            }
        }
    }
    let mut out = Vec::new();
    for e in entries {
        for b in blocks_of(e) {
            if let ContentBlock::ToolUse { id, input, .. } = b {
                if let Some(cmd) = input.get("command").and_then(serde_json::Value::as_str) {
                    if !cmd.is_empty() {
                        out.push((e.uuid.clone(), cmd.to_string(), results.get(id).cloned()));
                    }
                }
            }
        }
    }
    out
}

/// Strip JSON wrapping from a command result so the terminal panel
/// reads like a real session: a lone JSON string (`"out\n"`) unescapes
/// to its text, and a wrapper object — claude's `{"stdout":…,"stderr":…}`
/// style or opencode's `{"output":…,"metadata":{…}}` — flattens to its
/// payload fields. Anything else, including JSON the command itself
/// printed, is returned unchanged.
fn unwrap_result_json(content: &str) -> String {
    let trimmed = content.trim();
    if trimmed.starts_with('"') {
        if let Ok(s) = serde_json::from_str::<String>(trimmed) {
            return s;
        }
    }
    if trimmed.starts_with('{') {
        if let Ok(serde_json::Value::Object(map)) =
            serde_json::from_str::<serde_json::Value>(trimmed)
        {
            let mut parts = Vec::new();
            for key in ["stdout", "stderr", "output", "result", "error"] {
                if let Some(serde_json::Value::String(s)) = map.get(key) {
                    if !s.is_empty() {
                        parts.push(s.clone());
                    }
                }
            }
            // Only flatten when the object looks like a wrapper (it
            // carries recognized payload fields).
            if !parts.is_empty() {
                return parts.join("\n");
            }
        }
    }
    content.to_string()
}

/// Extract the terminal panel's content: command pairs with result
/// JSON wrappers already unwrapped. Parsing every result is the heavy
/// part, so this runs off the UI thread and lands in
/// [`TERMINAL_EXTRACTS`].
fn extract_terminal_pairs(entries: &[TranscriptEntry]) -> Vec<crate::state::TerminalPair> {
    command_pairs(entries)
        .into_iter()
        .map(|(uuid, cmd, res)| {
            (
                uuid,
                cmd,
                res.map(|(content, is_error)| (unwrap_result_json(&content), is_error)),
            )
        })
        .collect()
}

/// Landed background extractions: (session id, transcript version,
/// pairs). The panel drains its own session's entries each frame and
/// leaves the rest (other views, closed sessions) in place.
static TERMINAL_EXTRACTS: std::sync::Mutex<Vec<(String, u64, Vec<crate::state::TerminalPair>)>> =
    std::sync::Mutex::new(Vec::new());

/// Take the landed extractions for one session: (transcript version,
/// pairs). Non-matching entries stay in the slot for their own views.
pub(crate) fn take_terminal_extracts(
    session_id: &str,
) -> Vec<(u64, Vec<crate::state::TerminalPair>)> {
    let mut slot = TERMINAL_EXTRACTS.lock().unwrap_or_else(|e| e.into_inner());
    let all = std::mem::take(&mut *slot);
    let mut mine = Vec::new();
    let mut others = Vec::new();
    for entry in all {
        if entry.0 == session_id {
            mine.push((entry.1, entry.2));
        } else {
            others.push(entry);
        }
    }
    *slot = others;
    mine
}

/// Extract a session's terminal content off the UI thread so the panel
/// opens instantly and fills when the work lands (spinner meanwhile).
fn spawn_terminal_extraction(
    ctx: egui::Context,
    session_id: String,
    version: u64,
    entries: Vec<TranscriptEntry>,
) {
    std::thread::spawn(move || {
        let pairs = extract_terminal_pairs(&entries);
        TERMINAL_EXTRACTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((session_id, version, pairs));
        ctx.request_repaint();
    });
}

/// Tick color for one entry: None = leave a gap.
fn minimap_color(theme: &Theme, e: &TranscriptEntry) -> Option<egui::Color32> {
    use aig_core::{ContentBlock, TranscriptContent, UserContent};
    if e.is_sidechain {
        return Some(theme.thinking); // subagent traces read as one block
    }
    match &e.content {
        Some(TranscriptContent::User(UserContent::Text(_))) => Some(theme.user_bubble),
        Some(TranscriptContent::User(UserContent::Blocks(bs))) => {
            if bs
                .iter()
                .any(|b| matches!(b, ContentBlock::ToolResult { .. }))
            {
                Some(theme.accent)
            } else {
                Some(theme.user_bubble)
            }
        }
        Some(TranscriptContent::Assistant(bs)) => {
            if bs.iter().any(|b| matches!(b, ContentBlock::Error { .. })) {
                Some(theme.warning)
            } else if bs.iter().any(|b| matches!(b, ContentBlock::ToolUse { .. })) {
                Some(theme.accent)
            } else {
                Some(theme.text_dim)
            }
        }
        Some(TranscriptContent::Summary(_)) => None,
        None => match aig_core::sessions::meta_line(e) {
            // Real conversation lines without parsed content (malformed
            // fallback) still mark; hidden bookkeeping doesn't.
            None => Some(theme.text_dim),
            Some(aig_core::sessions::MetaLine::Hidden) => None,
            Some(_) => Some(theme.text_faint),
        },
    }
}

// ---------------------------------------------------------------------------
// Live chat view
// ---------------------------------------------------------------------------

pub fn show_chat(
    ui: &mut egui::Ui,
    theme: &Theme,
    chat: &mut ChatTab,
    filter: &MessageFilter,
    t: &'static crate::i18n::Strings,
    ac_ctx: &crate::autocomplete::AcCtx,
) {
    // The composer lives in a nested bottom panel: unlike a ctx-level
    // panel (whose height can lag one frame behind), show_inside reserves
    // its space synchronously, so the composer is always visible and the
    // transcript above simply gets whatever remains.
    egui::TopBottomPanel::bottom(egui::Id::new("chat_composer_panel").with(chat.panel_key()))
        .frame(egui::Frame::NONE)
        .resizable(false)
        .show_inside(ui, |ui| {
            ui.add_space(4.0);
            ui.separator();
            // Notes & bookmarks panel, toggled from the info row below.
            if chat.annotations_open {
                let entries = &chat.entries;
                let bookmarks = &chat.bookmarks;
                let _ = annotations_panel(ui, theme, entries, bookmarks, &mut chat.notes, t);
            }
            ui.horizontal(|ui| {
                let panel = ui
                    .button(format!("★ {}", chat.bookmarks.len()))
                    .on_hover_text(t.annotations_btn_hint);
                crate::app::a11y_name(&panel, &t.a11y_toggle_annotations(chat.bookmarks.len()));
                if panel.clicked() {
                    chat.annotations_open = !chat.annotations_open;
                }
                let detach = ui.small_button("⏏").on_hover_text(t.detach_hint);
                crate::app::a11y_name(&detach, t.detach_a11y);
                if detach.clicked() {
                    chat.detached = true;
                }
                // The project path can be longer than a narrow window;
                // truncate to the remaining space, full path on hover.
                let cwd = chat
                    .cwd
                    .as_ref()
                    .map(|c| c.display().to_string())
                    .unwrap_or_else(|| "?".into());
                ui.weak(t.tokens_in_short);
                ui.add(
                    egui::Label::new(egui::RichText::new(cwd.clone()).color(theme.text_faint))
                        .truncate(),
                )
                .on_hover_text(cwd);
                if let Some(m) = &chat.model {
                    ui.weak(format!("· {m}"));
                }
                if chat.input_tokens > 0 || chat.output_tokens > 0 {
                    ui.weak(t.token_io(chat.input_tokens, chat.output_tokens));
                }
                if chat.cost_usd > 0.0 {
                    ui.weak(format!("· ${:.4}", chat.cost_usd));
                }
                if let Some(id) = &chat.session_id {
                    ui.weak(t.session_id_label(id));
                }
            });
            ui.add_space(4.0);

            // Multi-line composer: Enter sends, Shift+Enter adds a line.
            // The input gets its own full-width row: the Send/Interrupt
            // controls live BELOW it, so appearing and disappearing
            // (running state changes) never resizes the input field.
            let input_id = egui::Id::new("chat_input").with(chat.panel_key());
            attachment_row(
                ui,
                theme,
                t,
                &mut chat.attachments,
                chat.attach_error.as_deref(),
            );
            let output = egui::TextEdit::multiline(&mut chat.input)
                .id(input_id)
                .hint_text(t.msg_hint)
                .desired_rows(4)
                .desired_width(ui.available_width())
                .show(ui);
            let resp = output.response;

            // Autocomplete (roadmap 10): keys first — the popup wins
            // Up/Down/Enter/Tab/Escape over send and history recall.
            let cursor = output.cursor_range.map(|r| r.primary.index);
            chat.ac.update(&chat.input, cursor, *ac_ctx);
            let mut apply = None;
            if resp.has_focus() {
                match chat.ac.handle_keys(ui, &chat.input, cursor.unwrap_or(0)) {
                    crate::autocomplete::AcAction::Accept => {
                        apply = Some(chat.ac.selected);
                    }
                    crate::autocomplete::AcAction::Dismiss => {
                        chat.ac.update(&chat.input, None, *ac_ctx);
                    }
                    crate::autocomplete::AcAction::None => {}
                }
            }
            if let (Some(i), Some(caret)) = (apply, cursor) {
                let (new_input, new_caret) = chat.ac.apply_at(&chat.input, caret, i);
                chat.input = new_input;
                set_textedit_caret(ui.ctx(), input_id, new_caret);
                chat.ac.update(&chat.input, None, *ac_ctx);
            }
            // Popup after the input; a click applies like Enter.
            if let Some(i) = crate::autocomplete::popup(&resp, &chat.ac, theme) {
                if let Some(caret) = cursor {
                    let (new_input, new_caret) = chat.ac.apply_at(&chat.input, caret, i);
                    chat.input = new_input;
                    set_textedit_caret(ui.ctx(), input_id, new_caret);
                }
                chat.ac.update(&chat.input, None, *ac_ctx);
            }

            let enter_to_send = ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
            if resp.has_focus() && enter_to_send && !chat.ac.is_open() {
                chat.send();
                resp.request_focus();
            }
            // Prompt recall: Up steps through history when the buffer
            // is empty or already browsing; Down steps back toward the
            // live draft; editing a recalled prompt leaves browse mode.
            if resp.has_focus() && !chat.ac.is_open() {
                if resp.changed() {
                    chat.history.stop_browsing();
                }
                let up = ui.input(|i| i.key_pressed(egui::Key::ArrowUp));
                let down = ui.input(|i| i.key_pressed(egui::Key::ArrowDown));
                if up && (chat.input.trim().is_empty() || chat.history.browsing()) {
                    chat.history.up(&mut chat.input);
                }
                if down && chat.history.browsing() {
                    chat.history.down(&mut chat.input);
                }
            }
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                // Image attach (roadmap 10): staged as chips above the
                // input, sent as base64 blocks with the next turn.
                if ui.button("📎").on_hover_text(t.attach_image).clicked() {
                    prompt_attach(&mut chat.attachments, &mut chat.attach_error, t);
                }
                let send = egui::Button::new(egui::RichText::new(t.send).strong());
                if chat.busy {
                    // Live activity: an animated spinner takes the send
                    // button's place (it's disabled anyway — nothing to
                    // click while a turn runs; interrupt is the action).
                    ui.add(egui::Spinner::new().size(14.0));
                    ui.label(egui::RichText::new(t.running).small().color(theme.text_dim));
                } else if ui.add(send).on_hover_text("Enter").clicked() {
                    chat.send();
                }
                if chat.busy && ui.button(t.interrupt).clicked() {
                    chat.stop();
                }
                // Hint truncates in narrow windows rather than widening
                // the controls row (labels don't wrap inside a horizontal).
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(t.enter_to_send)
                            .small()
                            .color(theme.text_faint),
                    )
                    .truncate(),
                );
            });

            if let Some(err) = &chat.error {
                ui.add_space(4.0);
                egui::Frame::new()
                    .fill(theme.tool_error)
                    .corner_radius(egui::CornerRadius::same(theme.radius as u8))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(t.driver_error(err))
                                .color(theme.warning)
                                .small(),
                        );
                    });
            }
            ui.add_space(4.0);
            // Test probe (prefs-marker pattern): 1px under a stable id
            // marking the composer panel's bottom edge, so tests can
            // assert bottom-anchoring without depending on the height
            // of the content above (which the banner below the input
            // can stretch arbitrarily — stderr tails up to 4 KiB).
            let rect = ui.min_rect();
            let _ = ui.interact(
                egui::Rect::from_min_size(rect.left_bottom(), egui::vec2(1.0, 1.0)),
                egui::Id::new("composer_panel_end").with(chat.panel_key()),
                egui::Sense::hover(),
            );
        });

    // Permission card: the CLI is BLOCKED waiting on this answer, so it
    // must stay visible regardless of transcript length — a second bottom
    // panel stacked above the composer.
    let mut decision: Option<bool> = None;
    if let Some(p) = &chat.pending_permission {
        egui::TopBottomPanel::bottom(egui::Id::new("chat_permission_panel").with(chat.panel_key()))
            .frame(
                egui::Frame::new()
                    .fill(theme.accent_dim)
                    .stroke(egui::Stroke::new(1.0_f32, theme.accent))
                    .corner_radius(egui::CornerRadius::same(theme.radius as u8))
                    .inner_margin(egui::Margin::same(8)),
            )
            .resizable(false)
            .show_inside(ui, |ui| {
                ui.label(
                    egui::RichText::new(t.permission_title)
                        .strong()
                        .color(theme.warning),
                );
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&p.tool_name).strong().color(theme.text));
                    // Summary truncates in narrow windows rather than widening
                    // the card (labels don't wrap inside a horizontal).
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(permission_summary(&p.tool_name, &p.input))
                                .monospace()
                                .small()
                                .color(theme.text_dim),
                        )
                        .truncate(),
                    );
                });
                if !p.suggestions.is_empty() {
                    ui.label(
                        egui::RichText::new(
                            t.rule_suggestions(
                                &p.suggestions
                                    .iter()
                                    .map(compact_json)
                                    .collect::<Vec<_>>()
                                    .join(", "),
                            ),
                        )
                        .small()
                        .color(theme.text_faint),
                    );
                }
                // Full input, folded by default (egui keeps the header's own
                // state; the card is transient — one request at a time).
                egui::CollapsingHeader::new(
                    egui::RichText::new(t.permission_input)
                        .small()
                        .color(theme.text_faint),
                )
                .id_salt(egui::Id::new("perm_input").with(chat.panel_key()))
                .default_open(false)
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(compact_json(&p.input))
                            .monospace()
                            .small()
                            .color(theme.text_dim),
                    );
                });
                ui.horizontal(|ui| {
                    if ui
                        .button(egui::RichText::new(t.allow).strong())
                        .on_hover_text(t.allow_hint)
                        .clicked()
                    {
                        decision = Some(true);
                    }
                    if ui
                        .button(egui::RichText::new(t.deny).color(theme.warning))
                        .on_hover_text(t.deny_hint)
                        .clicked()
                    {
                        decision = Some(false);
                    }
                });
            });
    }
    if let Some(allow) = decision {
        chat.resolve_permission(allow);
    }

    // Transcript fills everything above the composer.
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Consecutive bookkeeping notes merge into one folded group
            // (a burst of system lines must not fill the screen).
            for run in group_note_runs(&chat.entries, None) {
                match run {
                    EntryRun::Single(e) => entry(
                        ui,
                        theme,
                        e,
                        &mut chat.folded,
                        filter,
                        &mut chat.bookmarks,
                        t,
                    ),
                    EntryRun::Notes(notes) => {
                        note_group(
                            ui,
                            theme,
                            &notes,
                            &mut chat.folded,
                            filter,
                            &mut chat.bookmarks,
                            t,
                        );
                    }
                }
            }
            if !chat.streaming_text.is_empty() {
                assistant_frame(theme, ui, |ui| {
                    markdown_open_tail(ui, theme, &chat.streaming_text);
                });
            }
        });
}

/// Keyboard shortcuts for the packed session-toolbar actions (roadmap:
/// "toolbar → menu, shortcuts for direct access"). Consumed by
/// [`session_shortcuts`] at the app layer so only the eligible pane
/// acts on them (split view: the pane under the pointer).
pub struct SessionShortcuts;

impl SessionShortcuts {
    pub const FOLD_ALL: egui::KeyboardShortcut =
        egui::KeyboardShortcut::new(ctrl_shift(), egui::Key::F);
    pub const UNFOLD_ALL: egui::KeyboardShortcut =
        egui::KeyboardShortcut::new(ctrl_shift(), egui::Key::U);
    pub const EXPORT: egui::KeyboardShortcut =
        egui::KeyboardShortcut::new(egui::Modifiers::CTRL, egui::Key::E);
    pub const FORK: egui::KeyboardShortcut =
        egui::KeyboardShortcut::new(egui::Modifiers::CTRL, egui::Key::D);
    pub const COMPARE: egui::KeyboardShortcut =
        egui::KeyboardShortcut::new(ctrl_shift(), egui::Key::C);
    pub const PREV_TOOL: egui::KeyboardShortcut =
        egui::KeyboardShortcut::new(ctrl_shift(), egui::Key::J);
    pub const NEXT_TOOL: egui::KeyboardShortcut =
        egui::KeyboardShortcut::new(egui::Modifiers::CTRL, egui::Key::J);
    pub const BOOKMARKS: egui::KeyboardShortcut =
        egui::KeyboardShortcut::new(egui::Modifiers::CTRL, egui::Key::B);
}

/// `Ctrl+Shift` modifiers, usable in a const.
const fn ctrl_shift() -> egui::Modifiers {
    egui::Modifiers {
        ctrl: true,
        shift: true,
        ..egui::Modifiers::NONE
    }
}

/// Build the display hint for a menu-item shortcut ("Ctrl+Shift+F";
/// ⌘-flavored names on mac via egui's formatter). Returns an owned
/// closure so the Ui isn't borrowed while the menu body renders.
fn shortcut_hint(ui: &egui::Ui) -> impl Fn(&egui::KeyboardShortcut) -> String {
    let is_mac = ui.ctx().os().is_mac();
    move |sc: &egui::KeyboardShortcut| sc.format(&egui::ModifierNames::NAMES, is_mac)
}

/// Consume the session-toolbar shortcuts and apply their actions to the
/// session being viewed. Called by the app layer AFTER show_session,
/// only for the pane eligible for keyboard input (single view: the
/// active session; split view: the pane under the pointer —
/// consume_shortcut is global, so two panes must not both act).
pub fn session_shortcuts(
    ui: &mut egui::Ui,
    session: &mut OpenSession,
    t: &'static crate::i18n::Strings,
) {
    let fold = ui.input_mut(|i| i.consume_shortcut(&SessionShortcuts::FOLD_ALL));
    let unfold = ui.input_mut(|i| i.consume_shortcut(&SessionShortcuts::UNFOLD_ALL));
    let export = ui.input_mut(|i| i.consume_shortcut(&SessionShortcuts::EXPORT));
    let fork = ui.input_mut(|i| i.consume_shortcut(&SessionShortcuts::FORK));
    let compare = ui.input_mut(|i| i.consume_shortcut(&SessionShortcuts::COMPARE));
    let prev = ui.input_mut(|i| i.consume_shortcut(&SessionShortcuts::PREV_TOOL));
    let next = ui.input_mut(|i| i.consume_shortcut(&SessionShortcuts::NEXT_TOOL));
    let bookmarks = ui.input_mut(|i| i.consume_shortcut(&SessionShortcuts::BOOKMARKS));
    if fold {
        session.fold_all(true, std::iter::empty());
    }
    if unfold {
        let all_ids: Vec<String> = foldable_ids(&session.entries).collect();
        session.fold_all(false, all_ids.into_iter());
    }
    if fork {
        session.fork_requested = true;
    }
    if compare {
        session.compare_requested = true;
    }
    if prev {
        session.jump_to_tool(false);
    }
    if next {
        session.jump_to_tool(true);
    }
    if bookmarks {
        session.annotations_open = !session.annotations_open;
    }
    // Export opens a blocking file dialog — only after the frame's UI is
    // done; flag it the same way the menu click does.
    if export {
        let md = aig_core::export_markdown(&session.summary.title, &session.entries);
        let file_name = format!("{}.md", session.summary.session_id);
        if let Some(path) = rfd::FileDialog::new()
            .set_title(t.export_title)
            .set_file_name(file_name)
            .save_file()
        {
            if let Err(e) = std::fs::write(&path, md) {
                session.export_error = Some(format!("{path:?}: {e}"));
            }
        }
    }
}

/// The opencode session composer (§15 live chat): prompts the opencode
/// service (the turn runs there; the poll loop streams the result into
/// the view), with interrupt while busy and the permission card when a
/// tool call is waiting for an answer.
fn oc_composer(
    ui: &mut egui::Ui,
    theme: &Theme,
    session: &mut OpenSession,
    t: &'static crate::i18n::Strings,
) {
    egui::TopBottomPanel::bottom(
        egui::Id::new("session_composer_panel").with(&session.summary.session_id),
    )
    .frame(egui::Frame::NONE)
    .resizable(false)
    .show_inside(ui, |ui| {
        ui.add_space(4.0);
        ui.separator();

        // Question form card: the agent asked a question mid-turn and
        // blocks on the answer. The card is taken out of the state for
        // rendering (the drafts need mutable access) and put back
        // afterwards; submit/dismiss leave it out and deliver to the
        // pipes instead.
        let oc_sid = session.summary.session_id.clone();
        let mut form_card = session.oc.as_mut().and_then(|o| o.form.take());
        if let Some(card) = form_card.as_mut() {
            let mut gone = false;
            egui::Frame::new()
                .fill(theme.tool_card)
                .corner_radius(egui::CornerRadius::same(theme.radius as u8))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        egui::RichText::new(t.oc_question_title)
                            .strong()
                            .color(theme.warning),
                    );
                    for (fi, (field, draft)) in
                        card.fields.iter().zip(card.draft.iter_mut()).enumerate()
                    {
                        if field.kind == "external" {
                            continue;
                        }
                        ui.add_space(4.0);
                        // Booleans have no options: one checkbox.
                        if field.kind == "boolean" {
                            let label = field.title.clone().unwrap_or_default();
                            let mut checked = draft.custom == "true";
                            ui.checkbox(&mut checked, &label);
                            draft.custom = if checked {
                                "true".into()
                            } else {
                                "false".into()
                            };
                            continue;
                        }
                        if let Some(title) = &field.title {
                            ui.label(egui::RichText::new(title).strong().color(theme.text));
                        }
                        if let Some(desc) = &field.description {
                            ui.label(egui::RichText::new(desc).color(theme.text));
                        }
                        let multi = field.kind == "multiselect";
                        // Options stack vertically as an ordered list —
                        // one per line with its number in front, like
                        // the questions they answer.
                        for (oi, opt) in field.options.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!("{}.", oi + 1))
                                        .strong()
                                        .color(theme.text_dim),
                                );
                                let selected = draft.selected.contains(&oi);
                                let text = egui::RichText::new(&opt.label);
                                let btn = ui.selectable_label(
                                    selected,
                                    if selected { text.strong() } else { text },
                                );
                                let btn = match &opt.description {
                                    Some(d) => btn.on_hover_text(d),
                                    None => btn,
                                };
                                if btn.clicked() {
                                    if multi {
                                        if let Some(pos) =
                                            draft.selected.iter().position(|&s| s == oi)
                                        {
                                            draft.selected.remove(pos);
                                        } else {
                                            draft.selected.push(oi);
                                        }
                                    } else {
                                        // Single choice: picking an
                                        // option drops typed text.
                                        draft.selected = vec![oi];
                                        draft.custom.clear();
                                    }
                                }
                                // Test probe (prefs-marker pattern):
                                // a 1px sliver at each option's left
                                // edge locates the buttons for clicks
                                // and layout assertions (a full-size
                                // marker would steal the pointer hit).
                                if fi == 0 {
                                    let _ = ui.interact(
                                        egui::Rect::from_min_size(
                                            btn.rect.left_top(),
                                            egui::vec2(1.0, btn.rect.height()),
                                        ),
                                        egui::Id::new("oc_form_opt_marker").with(&oc_sid).with(oi),
                                        egui::Sense::hover(),
                                    );
                                }
                            });
                        }
                        // Free text: every question field is `custom`
                        // (the tool adds "type your own answer"
                        // automatically), and option-less fields
                        // answer as plain text.
                        if field.custom.unwrap_or(false) || field.options.is_empty() {
                            let edit = ui.add(
                                egui::TextEdit::singleline(&mut draft.custom)
                                    .hint_text(t.oc_form_custom_hint)
                                    .id(egui::Id::new("oc_form_custom")
                                        .with(&oc_sid)
                                        .with(&field.key)),
                            );
                            // Typing drops a single choice (the text is
                            // the answer); a multiselect keeps both.
                            if edit.changed() && !multi && !field.options.is_empty() {
                                draft.selected.clear();
                            }
                            if fi == 0 {
                                let _ = ui.interact(
                                    egui::Rect::from_min_size(
                                        edit.rect.left_top(),
                                        egui::vec2(1.0, edit.rect.height()),
                                    ),
                                    egui::Id::new("oc_form_edit_marker").with(&oc_sid),
                                    egui::Sense::hover(),
                                );
                            }
                        }
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let complete = card.complete();
                        let submit = ui.add_enabled(complete, egui::Button::new(t.oc_form_submit));
                        let submit_clicked = submit.clicked();
                        let _ = ui.interact(
                            egui::Rect::from_min_size(
                                submit.rect.left_top(),
                                egui::vec2(1.0, submit.rect.height()),
                            ),
                            egui::Id::new("oc_form_submit_marker").with(&oc_sid),
                            egui::Sense::hover(),
                        );
                        if complete {
                            submit.on_hover_text(t.oc_form_submit_hint);
                        } else {
                            submit.on_hover_text(t.oc_form_submit_blocked);
                        }
                        if submit_clicked {
                            if let Some(oc) = session.oc.as_mut() {
                                oc.form_reply = Some((card.id.clone(), card.answer()));
                            }
                            gone = true;
                        }
                        let dismiss = ui.button(t.oc_form_dismiss);
                        let dismiss_clicked = dismiss.clicked();
                        let _ = ui.interact(
                            egui::Rect::from_min_size(
                                dismiss.rect.left_top(),
                                egui::vec2(1.0, dismiss.rect.height()),
                            ),
                            egui::Id::new("oc_form_dismiss_marker").with(&oc_sid),
                            egui::Sense::hover(),
                        );
                        dismiss.on_hover_text(t.oc_form_dismiss_hint);
                        if dismiss_clicked {
                            if let Some(oc) = session.oc.as_mut() {
                                oc.form_cancel = Some(card.id.clone());
                            }
                            gone = true;
                        }
                    });
                });
            ui.add_space(4.0);
            if gone {
                form_card = None;
            }
        }
        if let Some(oc) = session.oc.as_mut() {
            oc.form = form_card;
        }

        // Permission card: a tool call is blocking on the service until
        // answered. Cloned out of the state so the borrows below stay
        // short (the composer needs `session` mutably).
        if let Some(card) = session.oc.as_ref().and_then(|o| o.permission.clone()) {
            egui::Frame::new()
                .fill(theme.tool_card)
                .corner_radius(egui::CornerRadius::same(theme.radius as u8))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        egui::RichText::new(t.oc_permission_title)
                            .strong()
                            .color(theme.warning),
                    );
                    if let Some(action) = &card.action {
                        ui.label(egui::RichText::new(action).color(theme.text));
                    }
                    for r in &card.resources {
                        ui.label(
                            egui::RichText::new(r)
                                .monospace()
                                .small()
                                .color(theme.text_dim),
                        );
                    }
                    if let Some(msg) = &card.message {
                        ui.label(egui::RichText::new(msg).small().color(theme.text_dim));
                    }
                    ui.horizontal(|ui| {
                        let mut answer = None;
                        if ui.button(t.allow).on_hover_text(t.allow_hint).clicked() {
                            answer = Some(crate::state::OcDecision::Once);
                        }
                        if ui
                            .button(t.allow_always)
                            .on_hover_text(t.allow_always_hint)
                            .clicked()
                        {
                            answer = Some(crate::state::OcDecision::Always);
                        }
                        let deny = ui.button(t.deny);
                        let deny_clicked = deny.clicked();
                        // Test probe (prefs-marker pattern): a 1px sliver
                        // at the deny button's left edge under a stable
                        // id, so tests can locate the button without
                        // depending on egui's auto-generated widget ids
                        // (a full-size marker would steal the clicks).
                        let _ = ui.interact(
                            egui::Rect::from_min_size(
                                deny.rect.left_top(),
                                egui::vec2(1.0, deny.rect.height()),
                            ),
                            egui::Id::new("oc_perm_deny_marker").with(&session.summary.session_id),
                            egui::Sense::hover(),
                        );
                        deny.on_hover_text(t.deny_hint);
                        if deny_clicked {
                            answer = Some(crate::state::OcDecision::Reject);
                        }
                        if let (Some(oc), Some(decision)) = (session.oc.as_mut(), answer) {
                            oc.permission_reply = Some((card.id.clone(), decision));
                        }
                    });
                });
            ui.add_space(4.0);
        }

        if let Some(err) = session.oc.as_ref().and_then(|o| o.error.clone()) {
            ui.label(egui::RichText::new(err).small().color(theme.tool_error));
        }

        // Context meter (§15.4 step 4): model, the context the last
        // turn consumed against the model's window (from the ecosystem
        // catalogue), and the session cost. Degrades to a plain token
        // count when the window is unknown. The labels render above the
        // input; the fill bar renders on the send row (right-aligned),
        // so `meter` carries the data down to it.
        let mut meter: Option<(crate::state::OcUsage, Option<u64>)> = None;
        if let Some(oc) = session.oc.as_ref() {
            if let Some(u) = oc.usage {
                // Model + token counts + cost as plain labels above the
                // input — they keep their natural size and never clip.
                // The fill bar lives on the send row (right-aligned);
                // without a known window these labels stand alone.
                meter = Some((u, oc.ctx_limit.filter(|l| *l > 0)));
                ui.horizontal(|ui| {
                    if let Some(m) = session.summary.models.first() {
                        ui.label(egui::RichText::new(m).small().color(theme.text_dim));
                    }
                    ui.label(
                        egui::RichText::new(t.oc_tokens_in(u.context))
                            .small()
                            .color(theme.text_faint),
                    );
                    if u.output > 0 {
                        ui.label(
                            egui::RichText::new(t.oc_tokens_out(u.output))
                                .small()
                                .color(theme.text_faint),
                        );
                    }
                    if u.cost_usd > 0.0 {
                        ui.label(
                            egui::RichText::new(format!("· ${:.4}", u.cost_usd))
                                .small()
                                .color(theme.text_faint),
                        );
                    }
                    let _ = ui.interact(
                        ui.min_rect(),
                        egui::Id::new("oc_tokens_row_marker").with(&session.summary.session_id),
                        egui::Sense::hover(),
                    );
                });
            }
        }

        // Multi-line composer, same ergonomics as the claude one: Enter
        // sends (steering a running turn is allowed — the service
        // queues/steers), Shift+Enter adds a line.
        let input_id = egui::Id::new("oc_composer").with(&session.summary.session_id);
        let output = egui::TextEdit::multiline(&mut session.composer_input)
            .id(input_id)
            .hint_text(t.oc_prompt_hint)
            .desired_rows(4)
            .desired_width(ui.available_width())
            .show(ui);
        let resp = output.response;

        // Prompt recall, as in the other composers.
        if resp.has_focus() {
            if resp.changed() {
                session.history.stop_browsing();
            }
            let up = ui.input(|i| i.key_pressed(egui::Key::ArrowUp));
            let down = ui.input(|i| i.key_pressed(egui::Key::ArrowDown));
            if up && (session.composer_input.trim().is_empty() || session.history.browsing()) {
                session.history.up(&mut session.composer_input);
            }
            if down && session.history.browsing() {
                session.history.down(&mut session.composer_input);
            }
        }

        let enter_to_send = ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
        let send_on_enter = resp.has_focus() && enter_to_send;

        ui.add_space(4.0);
        let busy = session.oc.as_ref().is_some_and(|o| o.busy);
        let mut send_on_click = false;
        ui.horizontal(|ui| {
            if busy
                && !session.oc.as_ref().is_some_and(|o| {
                    // egui spinners request full-rate repaints while
                    // visible; once the poll loop has backed off
                    // (stagnant — no movement for many polls, possibly a
                    // stuck busy flag), the "Running…" button label
                    // carries the state without the animation.
                    o.stagnant >= crate::state::STAGNANT_SLOW
                })
            {
                // Live activity (the send button stays clickable — a
                // typed prompt steers the running turn — so the spinner
                // sits beside it instead of replacing it).
                ui.add(egui::Spinner::new().size(14.0));
            }
            if ui
                .add(
                    egui::Button::new(
                        egui::RichText::new(if busy { t.running } else { t.send }).strong(),
                    )
                    .fill(theme.user_bubble),
                )
                .clicked()
            {
                send_on_click = true;
            }
            // The hint text can be long; truncate, never widen.
            ui.add(
                egui::Label::new(
                    egui::RichText::new(t.enter_to_send)
                        .small()
                        .color(theme.text_faint),
                )
                .truncate(),
            );
            if busy && ui.button(t.interrupt).clicked() {
                if let Some(oc) = session.oc.as_mut() {
                    oc.interrupt = true;
                }
            }
            // Context fill bar (§15.4 step 4), right-aligned on the
            // send row: it takes whatever width the left controls
            // leave, so its "context x / limit (n%)" text gets the
            // whole gap instead of a squeezed slice of a shared row.
            if let Some((u, limit)) = meter {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let Some(limit) = limit else {
                        return;
                    };
                    let frac = (u.context as f32 / limit as f32).min(1.0);
                    let bar = egui::ProgressBar::new(frac)
                        .desired_width(ui.available_width())
                        .text(t.oc_context_meter(u.context, limit));
                    // Near the window edge the bar turns the
                    // warning color.
                    let bar = if frac >= 0.9 {
                        bar.fill(theme.warning)
                    } else {
                        bar
                    };
                    // Test probe (prefs-marker pattern): the bar's own
                    // rect under a stable id, so tests can verify the
                    // layout without the bar's auto-generated id.
                    let bar_rect = ui.add(bar).rect;
                    let _ = ui.interact(
                        bar_rect,
                        egui::Id::new("oc_ctx_meter_marker").with(&session.summary.session_id),
                        egui::Sense::hover(),
                    );
                });
            }
        });
        if send_on_enter || send_on_click {
            oc_send(session);
            resp.request_focus();
        }
        ui.add_space(4.0);
    });
}

/// Deliver the composer's text to the opencode prompt pipe (shared by
/// the Enter key and the send button). Text starting with "/" routes
/// to the service's command endpoint instead (§15.4 step 4).
fn oc_send(session: &mut OpenSession) {
    let text = session.composer_input.trim().to_string();
    if text.is_empty() {
        return;
    }
    let Some(oc) = session.oc.as_mut() else {
        return;
    };
    session.history.record(&text);
    oc.error = None;
    // "/name args" → the command endpoint; a bare "/" falls through to
    // the prompt pipe (the service will say so).
    if let Some(rest) = text.strip_prefix('/') {
        let mut parts = rest.splitn(2, char::is_whitespace);
        let name = parts.next().unwrap_or_default();
        let arg = parts.next().unwrap_or_default().trim();
        if !name.is_empty() {
            oc.command = Some((name.to_string(), arg.to_string()));
            session.composer_input.clear();
            return;
        }
    }
    oc.prompt = Some(text);
    session.composer_input.clear();
}

/// Attachment chips (roadmap 10): one removable chip per staged image
/// plus the last attach error. Renders nothing when the strip is empty,
/// so the composer layout only grows when images are staged.
fn attachment_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    t: &'static crate::i18n::Strings,
    attachments: &mut Vec<aig_ipc::ImageAttachment>,
    attach_error: Option<&str>,
) {
    if attachments.is_empty() && attach_error.is_none() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        let mut remove = None;
        for (i, a) in attachments.iter().enumerate() {
            let chip = egui::Button::new(egui::RichText::new(format!("🖼 {} ×", a.name)).small());
            if ui.add(chip).on_hover_text(t.remove_attachment).clicked() {
                remove = Some(i);
            }
        }
        if let Some(i) = remove {
            attachments.remove(i);
        }
        if let Some(err) = attach_error {
            ui.label(egui::RichText::new(err).small().color(theme.warning));
        }
    });
    ui.add_space(2.0);
}

/// Open the image picker and stage the chosen files (roadmap 10).
/// Failures (wrong type, over the size cap, unreadable) surface as a
/// localized warning under the chips instead of failing the whole pick.
fn prompt_attach(
    attachments: &mut Vec<aig_ipc::ImageAttachment>,
    attach_error: &mut Option<String>,
    t: &'static crate::i18n::Strings,
) {
    let Some(paths) = rfd::FileDialog::new()
        .add_filter("Images", &["png", "jpg", "jpeg", "gif", "webp"])
        .pick_files()
    else {
        return;
    };
    for p in paths {
        match crate::chat::encode_image(&p) {
            Ok(img) => attachments.push(img),
            Err(e) => {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.display().to_string());
                *attach_error = Some(t.attach_error(&name, &e));
            }
        }
    }
}

/// Move a TextEdit's caret (char cursor) to `pos`, after autocomplete
/// applied text behind it. Loads the persisted TextEdit state, so it
/// must be the same Id the TextEdit was built with.
fn set_textedit_caret(ctx: &egui::Context, id: egui::Id, pos: usize) {
    if let Some(mut state) = egui::text_edit::TextEditState::load(ctx, id) {
        let ccursor = egui::text::CCursor::new(pos);
        state
            .cursor
            .set_char_range(Some(egui::text_selection::CCursorRange::two(
                ccursor, ccursor,
            )));
        state.store(ctx, id);
    }
}

fn markdown_open_tail(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    // Render complete blocks as markdown; keep the trailing partial line raw.
    let (complete, tail) = split_partial_line(text);
    markdown(ui, theme, &complete);
    if !tail.is_empty() {
        ui.label(egui::RichText::new(tail).color(theme.text));
    }
}

fn split_partial_line(text: &str) -> (String, String) {
    match text.rfind('\n') {
        Some(pos) => (text[..=pos].to_string(), text[pos + 1..].to_string()),
        None => (String::new(), text.to_string()),
    }
}

// ---------------------------------------------------------------------------
// Entry rendering (shared)
// ---------------------------------------------------------------------------

pub fn entry(
    ui: &mut egui::Ui,
    theme: &Theme,
    e: &TranscriptEntry,
    folded: &mut std::collections::HashSet<String>,
    filter: &MessageFilter,
    bookmarks: &mut std::collections::HashSet<String>,
    t: &'static crate::i18n::Strings,
) {
    if e.is_sidechain {
        // Subagent trace: indented, dimmed, collapsed by default.
        egui::Frame::new()
            .fill(theme.sidebar)
            .corner_radius(egui::CornerRadius::same(theme.radius as u8))
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new(t.subagent_trace)
                        .small()
                        .color(theme.text_faint),
                );
                raw_json(ui, theme, &e.raw);
            });
        return;
    }

    // Non-message lines (CLI bookkeeping, queued prompts, attachments,
    // hooks): classified summaries instead of raw JSON dumps.
    if let Some(meta) = aig_core::sessions::meta_line(e) {
        if filter.hides_meta(&meta) {
            return; // hidden by the message-visibility preference
        }
        meta_ui(ui, theme, e, meta, folded, t);
        return;
    }

    match (&e.kind, &e.content) {
        (MessageKind::User, Some(TranscriptContent::User(content))) => {
            user_content(ui, theme, content, &e.uuid, folded, filter, bookmarks, t);
        }
        (MessageKind::Assistant, Some(TranscriptContent::Assistant(blocks))) => {
            // ★ gutter left of the bubble: bookmarkable conversation turn.
            // Same top-down requirement as the user bubble — see there.
            ui.horizontal(|ui| {
                bookmark_toggle(ui, theme, &e.uuid, bookmarks, t);
                ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    assistant_frame(theme, ui, |ui| {
                        for (bi, block) in blocks.iter().enumerate() {
                            block_ui(
                                ui,
                                theme,
                                block,
                                &format!("{}:{bi}", e.uuid),
                                folded,
                                filter,
                                t,
                            );
                        }
                    });
                });
            });
        }
        (MessageKind::Summary, Some(TranscriptContent::Summary(s))) => {
            ui.label(
                egui::RichText::new(t.summary_line(s))
                    .small()
                    .color(theme.text_faint),
            );
        }
        (MessageKind::System, _) => {
            // Unreachable for well-formed lines (meta_line classifies all
            // "system" types); kept as a folded fallback.
            collapsible(
                ui,
                theme,
                &e.uuid,
                "system".into(),
                folded,
                |ui, _folded| raw_json(ui, theme, &e.raw),
                theme.tool_card,
            );
        }
        _ => {
            ui.label(
                egui::RichText::new(t.kind_entry(kind_label(e.kind)))
                    .small()
                    .color(theme.text_faint),
            );
            raw_json(ui, theme, &e.raw);
        }
    }
    ui.add_space(theme.spacing.y);
}

/// Render a classified non-message line: hidden ones vanish, notes become
/// folded one-liners, queued prompts and mid-turn messages stay visible as
/// (compact) user content.
fn meta_ui(
    ui: &mut egui::Ui,
    theme: &Theme,
    e: &TranscriptEntry,
    meta: MetaLine,
    folded: &mut std::collections::HashSet<String>,
    t: &'static crate::i18n::Strings,
) {
    match meta {
        MetaLine::Hidden => {}
        MetaLine::QueuedPrompt { content } => {
            ui.label(
                egui::RichText::new(t.queued_prompt(&content))
                    .small()
                    .color(theme.text_faint),
            );
        }
        MetaLine::MidTurnMessage { prompt } => {
            egui::Frame::new()
                .fill(theme.user_bubble)
                .corner_radius(egui::CornerRadius::same(theme.radius as u8))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(egui::RichText::new(&prompt).color(theme.text).strong());
                    ui.label(
                        egui::RichText::new(t.midturn_note)
                            .small()
                            .color(theme.text_faint),
                    );
                });
        }
        MetaLine::Note { title, body } => {
            if let Some(body) = body {
                collapsible(
                    ui,
                    theme,
                    &meta_id(e),
                    title,
                    folded,
                    |ui, _folded| raw_json(ui, theme, &body),
                    theme.tool_card,
                );
            } else {
                ui.label(egui::RichText::new(title).small().color(theme.text_faint));
            }
        }
    }
    ui.add_space(theme.spacing.y);
}

/// ★ gutter toggle for bookmarkable messages (user text, assistant
/// turns). Frameless so it reads as a glyph; filled and colored when
/// bookmarked, faint otherwise.
fn bookmark_toggle(
    ui: &mut egui::Ui,
    theme: &Theme,
    uuid: &str,
    bookmarks: &mut std::collections::HashSet<String>,
    t: &'static crate::i18n::Strings,
) {
    let marked = bookmarks.contains(uuid);
    let color = if marked {
        theme.warning
    } else {
        theme.text_faint
    };
    let star = if marked { "★" } else { "☆" };
    let resp = ui
        .add(egui::Button::new(egui::RichText::new(star).small().color(color)).frame(false))
        .on_hover_text(if marked {
            t.remove_bookmark
        } else {
            t.add_bookmark
        });
    crate::app::a11y_name(
        &resp,
        if marked {
            t.remove_bookmark_a11y
        } else {
            t.add_bookmark
        },
    );
    if resp.clicked() {
        if marked {
            bookmarks.remove(uuid);
        } else {
            bookmarks.insert(uuid.to_string());
        }
    }
}

/// First line of a message's text content — the bookmark list entry.
fn entry_snippet(e: &TranscriptEntry) -> Option<String> {
    let text = match &e.content {
        Some(TranscriptContent::User(UserContent::Text(t))) => Some(t),
        Some(TranscriptContent::User(UserContent::Blocks(bs))) => bs.iter().find_map(|b| match b {
            ContentBlock::Text(t) => Some(t),
            _ => None,
        }),
        Some(TranscriptContent::Assistant(bs)) => bs.iter().find_map(|b| match b {
            ContentBlock::Text(t) => Some(t),
            _ => None,
        }),
        _ => None,
    }?;
    Some(truncate_chars(text.lines().next().unwrap_or("").trim(), 60))
}

/// The notes/bookmarks panel (session toolbar and chat composer share
/// it). Returns the uuid of a bookmark the user clicked to jump to.
fn annotations_panel(
    ui: &mut egui::Ui,
    theme: &Theme,
    entries: &[TranscriptEntry],
    bookmarks: &std::collections::HashSet<String>,
    notes: &mut String,
    t: &'static crate::i18n::Strings,
) -> Option<String> {
    let mut jump_to = None;
    egui::Frame::new()
        .fill(theme.panel)
        .corner_radius(egui::CornerRadius::same(theme.radius as u8))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new(t.notes_title)
                    .small()
                    .strong()
                    .color(theme.text_dim),
            );
            ui.add(
                egui::TextEdit::multiline(notes)
                    .desired_rows(3)
                    .desired_width(ui.available_width())
                    .hint_text(t.notes_hint),
            );
            let marked: Vec<&TranscriptEntry> = entries
                .iter()
                .filter(|e| bookmarks.contains(&e.uuid))
                .collect();
            if !marked.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(t.bookmarks_title)
                        .small()
                        .strong()
                        .color(theme.text_dim),
                );
                for e in marked {
                    let Some(snippet) = entry_snippet(e) else {
                        continue;
                    };
                    if ui
                        .button(
                            egui::RichText::new(format!("★ {snippet}"))
                                .small()
                                .color(theme.text),
                        )
                        .on_hover_text(t.jump_to_message)
                        .clicked()
                    {
                        jump_to = Some(e.uuid.clone());
                    }
                }
            }
        });
    jump_to
}

/// Stable fold id for a meta line: uuid when present, else a hash of the
/// raw JSON (queue and bookkeeping lines often carry no uuid).
fn meta_id(e: &TranscriptEntry) -> String {
    if !e.uuid.is_empty() {
        return format!("meta-{}", e.uuid);
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hasher::write(&mut h, &serde_json::to_vec(&e.raw).unwrap_or_default());
    format!("meta-{:x}", std::hash::Hasher::finish(&h))
}

fn kind_label(k: MessageKind) -> &'static str {
    match k {
        MessageKind::User => "user",
        MessageKind::Assistant => "assistant",
        MessageKind::System => "system",
        MessageKind::Summary => "summary",
        MessageKind::Unknown => "unknown",
    }
}

#[allow(clippy::too_many_arguments)] // internal helper; the wrapper keeps call sites short
fn user_content(
    ui: &mut egui::Ui,
    theme: &Theme,
    content: &UserContent,
    uuid: &str,
    folded: &mut std::collections::HashSet<String>,
    filter: &MessageFilter,
    bookmarks: &mut std::collections::HashSet<String>,
    t: &'static crate::i18n::Strings,
) {
    match content {
        UserContent::Text(text) => {
            // ★ gutter left of the bubble: bookmarkable conversation turn.
            // The bubble must lay out top-down inside the row: a ui
            // inherited from the horizontal doesn't wrap labels (egui
            // gives them infinite wrap width without main_wrap), which
            // would blow out narrow windows.
            ui.horizontal(|ui| {
                bookmark_toggle(ui, theme, uuid, bookmarks, t);
                ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    egui::Frame::new()
                        .fill(theme.user_bubble)
                        .corner_radius(egui::CornerRadius::same(theme.radius as u8))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(egui::RichText::new(text).color(theme.text).strong());
                        });
                });
            });
        }
        UserContent::Blocks(blocks) => {
            // tool_result lines arrive as user turns; render as result
            // cards. Fold ids are per block, same shape as the assistant
            // side, so toggles persist in the session's fold set.
            for (i, b) in blocks.iter().enumerate() {
                if let ContentBlock::ToolResult {
                    content, is_error, ..
                } = b
                {
                    if filter.hide_results {
                        continue; // hidden by the message-visibility preference
                    }
                    tool_result_card(
                        ui,
                        theme,
                        content,
                        *is_error,
                        &format!("{uuid}:{i}"),
                        folded,
                        t,
                    );
                } else if let ContentBlock::Text(text) = b {
                    ui.label(egui::RichText::new(text).color(theme.text));
                }
            }
        }
    }
}

fn assistant_frame(theme: &Theme, ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(theme.assistant_bubble)
        .corner_radius(egui::CornerRadius::same(theme.radius as u8))
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
}

fn block_ui(
    ui: &mut egui::Ui,
    theme: &Theme,
    block: &ContentBlock,
    id: &str,
    folded: &mut std::collections::HashSet<String>,
    filter: &MessageFilter,
    t: &'static crate::i18n::Strings,
) {
    if filter.hides_block(block) {
        return; // hidden by the message-visibility preference
    }
    match block {
        ContentBlock::Text(text) => markdown(ui, theme, text),
        ContentBlock::Thinking(text) => {
            collapsible(
                ui,
                theme,
                id,
                t.thinking_title(text.chars().count()),
                folded,
                |ui, _folded| {
                    ui.label(
                        egui::RichText::new(text)
                            .monospace()
                            .small()
                            .color(theme.text_dim),
                    );
                },
                theme.thinking,
            );
        }
        ContentBlock::ToolUse { name, input, .. } => {
            let summary = tool_summary(name, input);
            match edit_payload(name, input) {
                Some(EditPayload::Diff { old, new, lang }) => {
                    let (add, rem) = aig_render::diff::diff_counts(&old, &new);
                    collapsible(
                        ui,
                        theme,
                        id,
                        t.tool_title_diff(name, &summary, add, rem),
                        folded,
                        |ui, _folded| aig_render::diff::diff_view(ui, theme, &old, &new),
                        theme.tool_card,
                    );
                    let _ = lang;
                }
                Some(EditPayload::Content { content, lang }) => {
                    collapsible(
                        ui,
                        theme,
                        id,
                        t.tool_title(name, &summary),
                        folded,
                        |ui, _folded| {
                            aig_render::code::code_block(ui, theme, &content, &lang, true)
                        },
                        theme.tool_card,
                    );
                }
                None => {
                    collapsible(
                        ui,
                        theme,
                        id,
                        t.tool_title(name, &summary),
                        folded,
                        |ui, _folded| {
                            // Show key input fields nicely; fall back to raw JSON.
                            if let Some(obj) = input.as_object() {
                                for (k, v) in obj {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            egui::RichText::new(k).monospace().color(theme.accent),
                                        );
                                        let vs = match v {
                                            serde_json::Value::String(s) => s.clone(),
                                            other => other.to_string(),
                                        };
                                        ui.label(
                                            egui::RichText::new(truncate_chars(&vs, 200))
                                                .monospace()
                                                .color(theme.text_dim),
                                        );
                                    });
                                }
                            } else {
                                raw_json(ui, theme, input);
                            }
                        },
                        theme.tool_card,
                    );
                }
            }
        }
        ContentBlock::ToolResult {
            content, is_error, ..
        } => {
            tool_result_card(ui, theme, content, *is_error, id, folded, t);
        }
        ContentBlock::Image {
            media_type,
            data_b64,
        } => {
            image_block(ui, theme, id, media_type, data_b64, t);
        }
        ContentBlock::Error { message } => {
            // A turn that failed at the model provider. Always visible,
            // never folded — the failure must not look like the turn
            // was simply interrupted (that was the bug: opencode 413s
            // carry no content parts, so the entry rendered as nothing).
            egui::Frame::new()
                .fill(theme.tool_error)
                .corner_radius(egui::CornerRadius::same(theme.radius as u8))
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        egui::RichText::new(t.turn_error_title)
                            .strong()
                            .color(theme.warning),
                    );
                    ui.label(egui::RichText::new(t.turn_failed(message)).color(theme.text));
                    // Test probe (marker pattern): locate the card in
                    // render tests without depending on egui's
                    // auto-generated widget ids.
                    let _ = ui.interact(
                        ui.min_rect(),
                        egui::Id::new("turn_error_marker").with(id),
                        egui::Sense::hover(),
                    );
                });
        }
        ContentBlock::Unknown(v) => {
            collapsible(
                ui,
                theme,
                id,
                t.unknown_block.into(),
                folded,
                |ui, _folded| raw_json(ui, theme, v),
                theme.tool_card,
            );
        }
    }
}

fn tool_result_card(
    ui: &mut egui::Ui,
    theme: &Theme,
    content: &str,
    is_error: bool,
    id: &str,
    folded: &mut std::collections::HashSet<String>,
    t: &'static crate::i18n::Strings,
) {
    let bg = if is_error {
        theme.tool_error
    } else {
        theme.tool_card
    };
    let title = if is_error {
        t.result_error_title(content.lines().count())
    } else {
        t.result_title(content.lines().count())
    };
    collapsible(
        ui,
        theme,
        id,
        title,
        folded,
        |ui, _folded| {
            // If the result looks like fenced code, render it highlighted.
            if let Some(lang) = fenced_lang(content) {
                aig_render::code::code_block(ui, theme, &strip_fence(content), lang, false);
            } else if content.lines().count() > 3 {
                aig_render::code::code_block(ui, theme, content, "", false);
            } else {
                ui.label(egui::RichText::new(content).color(theme.text_dim));
            }
        },
        bg,
    );
}

/// Inline image block: base64-decode and render as a scaled texture.
///
/// The bytes go through egui's image loaders (`egui_extras::install_image_loaders`
/// is called at startup), which cache decoded textures by URI — one decode per
/// image block, not per frame.
fn image_block(
    ui: &mut egui::Ui,
    theme: &Theme,
    id: &str,
    media_type: &str,
    data_b64: &str,
    t: &'static crate::i18n::Strings,
) {
    use base64::Engine as _;

    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data_b64) else {
        ui.label(
            egui::RichText::new(t.invalid_base64(media_type))
                .small()
                .color(theme.warning),
        );
        return;
    };
    let _ = media_type; // the loaders sniff the format from the bytes
    ui.add(
        egui::Image::from_bytes(format!("bytes://{id}.img"), bytes)
            .fit_to_original_size(1.0)
            .max_width(ui.available_width())
            .max_height(600.0)
            .maintain_aspect_ratio(true),
    );
}

fn collapsible(
    ui: &mut egui::Ui,
    theme: &Theme,
    id: &str,
    title: String,
    folded: &mut std::collections::HashSet<String>,
    body: impl FnOnce(&mut egui::Ui, &mut std::collections::HashSet<String>),
    bg: egui::Color32,
) -> egui::Response {
    collapsible_inner(ui, theme, id, title, folded, body, bg)
}

#[allow(clippy::too_many_arguments)] // internal helper; the wrapper keeps call sites short
fn collapsible_inner(
    ui: &mut egui::Ui,
    theme: &Theme,
    id: &str,
    title: String,
    folded: &mut std::collections::HashSet<String>,
    body: impl FnOnce(&mut egui::Ui, &mut std::collections::HashSet<String>),
    bg: egui::Color32,
) -> egui::Response {
    // claude-cli convention: collapsibles (tool runs, thinking, results,
    // raw-JSON fallbacks) start folded; set membership means the user
    // opened one.
    let mut is_folded = !folded.contains(id);
    egui::Frame::new()
        .fill(bg)
        .corner_radius(egui::CornerRadius::same(theme.radius as u8))
        .inner_margin(egui::Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let arrow = if is_folded { "▸" } else { "▾" };
                let full = format!("{arrow} {title}");
                // The header must never widen the card (narrow windows):
                // truncate to the available width, full title on hover.
                let budget = ui.available_width() - ui.style().spacing.button_padding.x * 2.0;
                let label = truncate_to_width(ui, &full, budget.max(0.0));
                let mut btn = ui.button(
                    egui::RichText::new(label.clone())
                        .small()
                        .color(theme.text_dim),
                );
                if label != full {
                    btn = btn.on_hover_text(&full);
                }
                if btn.clicked() {
                    toggle_fold(folded, id);
                    is_folded = !folded.contains(id);
                }
            });
            if !is_folded {
                body(ui, folded);
            }
        })
        .response
}

/// Truncate `s` (measured in the small text style) to fit `max_width`,
/// appending an ellipsis when anything was cut. Measured with the real
/// font, so mixed-width content is handled exactly.
fn truncate_to_width(ui: &egui::Ui, s: &str, max_width: f32) -> String {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let width = |t: &str| {
        ui.fonts_mut(|f| {
            f.layout_no_wrap(t.to_string(), font.clone(), egui::Color32::WHITE)
                .size()
                .x
        })
    };
    if width(s) <= max_width {
        return s.to_string();
    }
    let mut kept = s.to_string();
    while !kept.is_empty() {
        kept.pop();
        let candidate = format!("{kept}…");
        if width(&candidate) <= max_width {
            return candidate;
        }
    }
    "…".into()
}

/// Flip the fold state of one collapsible (in the set = opened).
fn toggle_fold(folded: &mut std::collections::HashSet<String>, id: &str) {
    if folded.contains(id) {
        folded.remove(id);
    } else {
        folded.insert(id.to_string());
    }
}

fn raw_json(ui: &mut egui::Ui, theme: &Theme, v: &serde_json::Value) {
    // opencode entries keep their raw JSON compacted into a string
    // (memory: see convert::message_entry) — re-parse it for display.
    let reparsed = v
        .as_str()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
    let v = reparsed.as_ref().unwrap_or(v);
    let text = serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string());
    aig_render::code::code_block(ui, theme, &text, "json", false);
}

fn tool_summary(name: &str, input: &serde_json::Value) -> String {
    let key_candidates = [
        "file_path",
        "path",
        "pattern",
        "command",
        "url",
        "query",
        "description",
    ];
    for k in key_candidates {
        if let Some(v) = input.get(k) {
            let s = match v {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            return truncate_chars(&s, 60);
        }
    }
    let _ = name;
    String::new()
}

/// One-line description of a pending permission request's tool input for
/// the card: the same key fields tool cards show, falling back to compact
/// JSON when nothing recognized.
fn permission_summary(tool_name: &str, input: &serde_json::Value) -> String {
    let s = tool_summary(tool_name, input);
    if s.is_empty() {
        compact_json(input)
    } else {
        s
    }
}

/// Compact single-line JSON, bounded for inline display.
fn compact_json(v: &serde_json::Value) -> String {
    truncate_chars(&v.to_string(), 120)
}

/// What a mutating tool call carries, for rich rendering.
#[derive(Debug)]
enum EditPayload {
    /// old -> new text, plus a syntax language guess.
    Diff {
        old: String,
        new: String,
        lang: String,
    },
    /// Whole new file content (Write).
    Content { content: String, lang: String },
}

/// Both backends' mutating tools funnel through here: claude names its
/// tools `Edit`/`Write` with snake_case keys, opencode `edit`/`write`
/// with camelCase (verified live: `state.input = {path, oldString,
/// newString}`) — matching is case-insensitive and tries both key
/// spellings.
fn edit_payload(name: &str, input: &serde_json::Value) -> Option<EditPayload> {
    let file_lang = || {
        ["file_path", "filePath", "path"]
            .iter()
            .find_map(|k| input.get(*k).and_then(|v| v.as_str()))
            .and_then(|p| p.rsplit('.').next())
            .unwrap_or("")
            .to_string()
    };
    let str_field = |ks: &[&str]| {
        ks.iter()
            .find_map(|k| input.get(*k).and_then(|v| v.as_str()))
            .map(String::from)
    };
    if name.eq_ignore_ascii_case("edit") || name.eq_ignore_ascii_case("notebookedit") {
        let old =
            str_field(&["old_string", "oldString", "oldText", "old_source"]).unwrap_or_default();
        let new =
            str_field(&["new_string", "newString", "newText", "new_source"]).unwrap_or_default();
        (!old.is_empty() || !new.is_empty()).then(|| EditPayload::Diff {
            old,
            new,
            lang: file_lang(),
        })
    } else if name.eq_ignore_ascii_case("write") {
        str_field(&["content"]).map(|content| EditPayload::Content {
            content,
            lang: file_lang(),
        })
    } else {
        None
    }
}

fn truncate_chars(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let t: String = s.chars().take(n.saturating_sub(1)).collect();
        format!("{t}…")
    }
}

fn fenced_lang(content: &str) -> Option<&str> {
    let first = content.lines().next()?;
    let rest = first.strip_prefix("```")?;
    Some(rest.trim())
}

fn strip_fence(content: &str) -> String {
    let mut lines = content.lines();
    let mut out = String::new();
    let mut started = false;
    for line in lines.by_ref() {
        if !started {
            if line.starts_with("```") {
                started = true;
                continue;
            } else {
                return content.to_string();
            }
        }
        if line.trim_end() == "```" {
            break;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    /// Empty autocomplete context: most tests don't exercise the popup.
    /// Only the /bin/cat stand-in tests use it, so it's unix-gated with
    /// them (dead code on Windows otherwise).
    #[cfg(unix)]
    static NO_AC: crate::autocomplete::AcCtx<'static> = crate::autocomplete::AcCtx {
        commands: &[],
        cwd: None,
    };
    use super::*;
    // Only the /bin/cat stand-in tests need these; gating the imports
    // keeps the module clippy-clean on Windows where those tests are
    // compiled out.
    #[cfg(unix)]
    use crate::chat::ChatTab;
    #[cfg(unix)]
    use aig_ipc::DriverOptions;
    #[cfg(unix)]
    use std::path::PathBuf;

    /// Both backends' mutating tools produce diff payloads: claude's
    /// `Edit` (snake_case keys) and opencode's `edit` (camelCase keys,
    /// verified against the live service) must both reach the diff
    /// viewer, and `write` must produce whole-file content.
    #[test]
    fn edit_payload_accepts_both_backends() {
        // claude: Edit with old_string/new_string + file_path.
        let claude = serde_json::json!({
            "file_path": "/x/main.rs", "old_string": "beta", "new_string": "BETA"
        });
        match edit_payload("Edit", &claude) {
            Some(EditPayload::Diff { old, new, lang }) => {
                assert_eq!(old, "beta");
                assert_eq!(new, "BETA");
                assert_eq!(lang, "rs");
            }
            other => panic!("claude Edit must be a diff: {other:?}"),
        }

        // opencode: lowercase `edit` with path/oldString/newString.
        let oc = serde_json::json!({
            "path": "sample.txt", "oldString": "beta", "newString": "BETA"
        });
        match edit_payload("edit", &oc) {
            Some(EditPayload::Diff { old, new, lang }) => {
                assert_eq!(old, "beta");
                assert_eq!(new, "BETA");
                assert_eq!(lang, "txt");
            }
            other => panic!("opencode edit must be a diff: {other:?}"),
        }

        // write: whole-file content, both spellings of the path key.
        let w = serde_json::json!({"filePath": "/x/a.py", "content": "print(1)"});
        match edit_payload("write", &w) {
            Some(EditPayload::Content { content, lang }) => {
                assert_eq!(content, "print(1)");
                assert_eq!(lang, "py");
            }
            other => panic!("write must be content: {other:?}"),
        }
        assert!(matches!(
            edit_payload(
                "Write",
                &serde_json::json!({"file_path": "/x/a.py", "content": "x"})
            ),
            Some(EditPayload::Content { .. })
        ));

        // Non-mutating tools and empty edits stay generic cards.
        assert!(edit_payload("read", &serde_json::json!({"path": "/x"})).is_none());
        assert!(edit_payload("edit", &serde_json::json!({"path": "/x"})).is_none());
    }

    /// Regression test for the invisible-composer bug: the transcript
    /// ScrollArea (auto_shrink(false)) must not consume the space the
    /// composer needs. Renders a real ChatTab headlessly with a long
    /// transcript and asserts the input field gets visible space.
    #[cfg(unix)] // needs a unix-y spawnable stand-in for claude (/bin/cat)
    #[test]
    fn composer_visible_with_long_transcript() {
        use crate::chat::user_entry;
        // /bin/cat stands in for claude: spawns fine, exits immediately —
        // the test only exercises layout, not IPC.
        let opts = DriverOptions {
            claude_path: Some(PathBuf::from("/bin/cat")),
            ..Default::default()
        };
        let mut chat = ChatTab::start(opts, "layout-test".into()).unwrap();
        for _ in 0..200 {
            chat.entries
                .push(user_entry("a long line of conversation text", &[]));
        }
        // Let the cat stand-in exit and drain its events so the composer
        // content (incl. the error banner) is stable before we render —
        // egui auto-height panels converge one frame after content changes.
        std::thread::sleep(std::time::Duration::from_millis(200));
        chat.poll();

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        let input_id = egui::Id::new("chat_input").with(chat.panel_key());
        let mut central_rect = egui::Rect::NOTHING;
        let mut status_bar_rect = egui::Rect::NOTHING;
        // The composer panel converges from its stale default height to the
        // content height over the first frames (egui panel semantics);
        // read_response returns the second-to-last pass, so run 3 frames.
        //
        // The frame replicates the full app panel structure, in the same
        // order as `AigApp::update`: top bar, status bar, sidebar, central.
        // The status bar must be shown BEFORE the central panel — the central
        // panel does not shrink `available_rect`, so a bottom panel shown
        // after it overlays the composer (the original on-screen bug).
        for _ in 0..3 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
                    ui.label("top");
                });
                egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
                    status_bar_rect = ui.max_rect();
                    ui.label("status");
                });
                egui::SidePanel::left("sidebar").show(ctx, |ui| {
                    ui.label("sidebar");
                });
                egui::CentralPanel::default().show(ctx, |ui| {
                    central_rect = ui.max_rect();
                    show_chat(
                        ui,
                        &theme,
                        &mut chat,
                        &MessageFilter::default(),
                        &crate::i18n::EN,
                        &NO_AC,
                    );
                });
            });
        }

        let resp = ctx
            .read_response(input_id)
            .expect("composer input widget was never rendered");
        let rect = resp.rect;
        assert!(
            rect.height() > 8.0,
            "composer input has no height: {rect:?}"
        );
        assert!(
            rect.bottom() <= central_rect.bottom() + 1.0,
            "composer input is cut off below the panel: {rect:?} vs {central_rect:?}"
        );
        // It must sit in the lower part of the panel, not under the fold.
        assert!(
            rect.bottom() > central_rect.bottom() - 200.0,
            "composer input is not near the bottom: {rect:?} vs {central_rect:?}"
        );
        // And it must not be covered by the status bar.
        assert!(
            !rect.intersects(status_bar_rect),
            "composer input is overlapped by the status bar: {rect:?} vs {status_bar_rect:?}"
        );

        chat.stop();
    }

    /// The permission card summary: recognized tools show their key input
    /// field; anything else falls back to compact JSON so the card is
    /// never blank.
    #[test]
    fn permission_summary_picks_key_fields() {
        use serde_json::json;
        assert_eq!(
            permission_summary("Bash", &json!({"command": "rm -rf /"})),
            "rm -rf /"
        );
        assert_eq!(
            permission_summary(
                "Write",
                &json!({"file_path": "/tmp/a.txt", "content": "hi"})
            ),
            "/tmp/a.txt"
        );
        assert_eq!(
            permission_summary(
                "WebFetch",
                &json!({"url": "https://example.com", "prompt": "p"})
            ),
            "https://example.com"
        );
        // Unknown tool / exotic input: compact JSON fallback.
        let s = permission_summary("mcp__weird__tool", &json!({"a": 1}));
        assert_eq!(s, r#"{"a":1}"#.to_string());
        // Long fallbacks are bounded for the one-line card.
        let long = permission_summary("mcp__weird__tool", &json!({"a": "x".repeat(400)}));
        assert!(long.chars().count() <= 120, "{}", long.chars().count());
    }

    /// The permission card renders inside the chat layout (stacked above
    /// the composer) without breaking it, and disappears once resolved.
    #[cfg(unix)] // needs a unix-y spawnable stand-in for claude (/bin/cat)
    #[test]
    fn permission_card_renders_and_leaves_composer_visible() {
        let opts = DriverOptions {
            claude_path: Some(PathBuf::from("/bin/cat")),
            ..Default::default()
        };
        let mut chat = ChatTab::start(opts, "perm-layout".into()).unwrap();
        chat.pending_permission = Some(crate::chat::PendingPermission {
            request_id: "r1".into(),
            tool_name: "Bash".into(),
            input: serde_json::json!({"command": "ls"}),
            suggestions: vec![serde_json::json!({"type": "allow", "value": "Bash(ls)"})],
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        chat.poll();

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);
        let input_id = egui::Id::new("chat_input").with(chat.panel_key());
        for _ in 0..3 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show_chat(
                        ui,
                        &theme,
                        &mut chat,
                        &MessageFilter::default(),
                        &crate::i18n::EN,
                        &NO_AC,
                    );
                });
            });
        }
        // The card rendered (no panic) and the composer still has space.
        let resp = ctx
            .read_response(input_id)
            .expect("composer input was never rendered");
        assert!(
            resp.rect.height() > 8.0,
            "composer lost space: {:?}",
            resp.rect
        );

        // Resolving removes the card; the next frame renders without it.
        chat.resolve_permission(false);
        assert!(chat.pending_permission.is_none());
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                show_chat(
                    ui,
                    &theme,
                    &mut chat,
                    &MessageFilter::default(),
                    &crate::i18n::EN,
                    &NO_AC,
                );
            });
        });

        chat.stop();
    }

    /// The Send/Running…/Interrupt controls must not affect the composer
    /// input's geometry: they live BELOW the input, so a busy-state change
    /// (Send→Running…, Interrupt appearing) never resizes or moves the
    /// field the user is typing in.
    #[cfg(unix)] // needs a unix-y spawnable stand-in for claude (/bin/cat)
    #[test]
    fn chat_input_width_stable_across_running_state() {
        let opts = DriverOptions {
            claude_path: Some(PathBuf::from("/bin/cat")),
            ..Default::default()
        };
        let mut chat = ChatTab::start(opts, "composer-stability".into()).unwrap();
        chat.input = "some draft text mid-typing".into();

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let input_id = egui::Id::new("chat_input").with(chat.panel_key());
        let render = |chat: &mut ChatTab| {
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        show_chat(
                            ui,
                            &theme,
                            chat,
                            &MessageFilter::default(),
                            &crate::i18n::EN,
                            &NO_AC,
                        );
                    });
                });
            }
            ctx.read_response(input_id)
                .expect("composer input was never rendered")
                .rect
        };

        let idle = render(&mut chat);
        chat.busy = true;
        let busy = render(&mut chat);

        assert_eq!(
            idle.width(),
            busy.width(),
            "the input field must not resize when the running state changes"
        );
        assert_eq!(
            idle.min, busy.min,
            "the input field must not move when the running state changes"
        );
        assert!(
            idle.width() > 700.0,
            "the input spans (nearly) the full window: {idle:?}"
        );
        // The controls sit below the input, not beside it.
        assert!(
            busy.bottom() < idle.bottom() + 80.0,
            "controls row drifted far below the input: {busy:?} vs {idle:?}"
        );

        chat.stop();
    }

    /// A 1x1 red PNG (hand-encoded: IHDR + IDAT + IEND, CRCs included).
    const TINY_PNG_B64: &str = concat!(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4",
        "z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg=="
    );

    /// Inline image blocks must render as an image widget without panicking,
    /// and invalid base64 must degrade to a label, not a crash.
    #[test]
    fn image_block_renders_png_and_survives_bad_data() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        egui_extras::install_image_loaders(&ctx);
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                image_block(
                    ui,
                    &theme,
                    "img-ok",
                    "image/png",
                    TINY_PNG_B64,
                    &crate::i18n::EN,
                );
                image_block(
                    ui,
                    &theme,
                    "img-bad",
                    "image/png",
                    "!!!not-base64!!!",
                    &crate::i18n::EN,
                );
                // Valid base64 but garbage bytes: the loaders must error
                // gracefully, not panic.
                image_block(
                    ui,
                    &theme,
                    "img-garbage",
                    "image/png",
                    "aGVsbG8=",
                    &crate::i18n::EN,
                );
            });
        });
        // Run enough frames for the async loader to settle and re-render.
        for _ in 0..5 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    image_block(
                        ui,
                        &theme,
                        "img-ok",
                        "image/png",
                        TINY_PNG_B64,
                        &crate::i18n::EN,
                    );
                    image_block(
                        ui,
                        &theme,
                        "img-bad",
                        "image/png",
                        "!!!not-base64!!!",
                        &crate::i18n::EN,
                    );
                    image_block(
                        ui,
                        &theme,
                        "img-garbage",
                        "image/png",
                        "aGVsbG8=",
                        &crate::i18n::EN,
                    );
                });
            });
        }
    }
}

#[cfg(test)]
mod meta_render_tests {
    use super::*;
    use crate::state::OpenSession;

    /// Empty autocomplete context: these tests don't exercise the popup.
    static NO_AC: crate::autocomplete::AcCtx<'static> = crate::autocomplete::AcCtx {
        commands: &[],
        cwd: None,
    };

    /// Windowed opencode transcripts: the transcript-top sentinel
    /// renders only while older pages exist — armed (button) when a
    /// cursor is set, spinner while a page is in flight, nothing when
    /// the window covers the whole session.
    #[test]
    fn load_older_sentinel_arms_and_exhausts() {
        static NO_AC: crate::autocomplete::AcCtx<'static> = crate::autocomplete::AcCtx {
            commands: &[],
            cwd: None,
        };
        let theme = aig_render::ThemePreference::Dark.theme();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));

        let mut session = session_with(&[
            r#"{"type":"user","message":{"role":"user","content":"hi"},"uuid":"u1"}"#,
        ]);
        session.summary.session_id = "oc_win".into();
        session.summary.backend = aig_core::Backend::Opencode;
        session.oc = Some(crate::state::OcLive {
            older_cursor: Some("cursor-1".into()),
            ..Default::default()
        });

        let render = |session: &mut OpenSession| {
            let ctx = egui::Context::default();
            ctx.set_fonts(egui::FontDefinitions::default());
            theme.apply(&ctx);
            for _ in 0..3 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            show_session(
                                ui,
                                &theme,
                                session,
                                &MessageFilter::default(),
                                &crate::i18n::EN,
                                &NO_AC,
                            );
                        });
                    },
                );
            }
            ctx
        };

        // Armed: the button sentinel sits at the transcript top.
        let ctx = render(&mut session);
        assert!(
            ctx.read_response(egui::Id::new("load_older_marker").with("oc_win"))
                .is_some(),
            "an armed cursor must render the load-older sentinel"
        );
        assert!(
            ctx.read_response(egui::Id::new("load_older_loading_marker").with("oc_win"))
                .is_none(),
            "no spinner while idle"
        );

        // Exhausted: nothing to load, no sentinel.
        session.oc.as_mut().unwrap().older_cursor = None;
        let ctx = render(&mut session);
        assert!(
            ctx.read_response(egui::Id::new("load_older_marker").with("oc_win"))
                .is_none(),
            "a fully-loaded session must not offer more pages"
        );

        // In flight: the spinner variant replaces the button.
        let oc = session.oc.as_mut().unwrap();
        oc.older_cursor = Some("cursor-2".into());
        oc.older_loading = true;
        let ctx = render(&mut session);
        assert!(
            ctx.read_response(egui::Id::new("load_older_loading_marker").with("oc_win"))
                .is_some(),
            "an in-flight page must render the spinner sentinel"
        );
        assert!(
            ctx.read_response(egui::Id::new("load_older_marker").with("oc_win"))
                .is_none(),
            "no button while a page is in flight"
        );
    }

    /// The packed-menu shortcuts act on the session when their key
    /// combos arrive (fold-all, fork, bookmarks toggle), and
    /// consume_shortcut means a second pane in the same frame sees
    /// nothing.
    #[test]
    fn session_shortcuts_consume_and_act() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);
        let mut session = session_with(&[
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{}}]}}"#,
        ]);
        assert!(!session.annotations_open);

        // Ctrl+D → fork request.
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::D,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                session_shortcuts(ui, &mut session, &crate::i18n::EN);
            });
        });
        assert!(session.fork_requested, "Ctrl+D must request a fork");
        session.fork_requested = false;

        // Ctrl+Shift+F → fold all.  Ctrl+B → annotations toggle.
        let input = egui::RawInput {
            events: vec![
                egui::Event::Key {
                    key: egui::Key::F,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: ctrl_shift(),
                },
                egui::Event::Key {
                    key: egui::Key::B,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::CTRL,
                },
            ],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                session_shortcuts(ui, &mut session, &crate::i18n::EN);
            });
        });
        assert!(!session.fork_requested, "unrelated combo was consumed");
        assert!(session.annotations_open, "Ctrl+B must toggle annotations");

        // No keys: nothing changes, nothing panics.
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                session_shortcuts(ui, &mut session, &crate::i18n::EN);
            });
        });
        assert!(session.annotations_open);
    }

    /// The context meter around the opencode composer must show its
    /// full status: the token labels (in/out) on their own content-
    /// sized row above the input, and the fill bar on the send-button
    /// row, right-aligned, taking the width the left controls leave —
    /// so its inline "context x / limit (n%)" text never clips.
    #[test]
    fn oc_context_meter_labels_row_and_bar_on_send_row() {
        static NO_AC: crate::autocomplete::AcCtx<'static> = crate::autocomplete::AcCtx {
            commands: &[],
            cwd: None,
        };
        let theme = aig_render::ThemePreference::Dark.theme();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));

        let mut session = session_with(&[]);
        session.summary.backend = aig_core::Backend::Opencode;
        session.summary.session_id = "oc_meter".into();
        session.summary.models = vec!["anthropic/claude-sonnet-4-5".into()];
        session.oc = Some(crate::state::OcLive {
            usage: Some(crate::state::OcUsage {
                context: 110_150,
                output: 2_048,
                cost_usd: 0.0123,
            }),
            ctx_limit: Some(262_144),
            ..Default::default()
        });

        let tokens_row = egui::Id::new("oc_tokens_row_marker").with("oc_meter");
        let bar = egui::Id::new("oc_ctx_meter_marker").with("oc_meter");

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        theme.apply(&ctx);
        for _ in 0..3 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        show_session(
                            ui,
                            &theme,
                            &mut session,
                            &MessageFilter::default(),
                            &crate::i18n::EN,
                            &NO_AC,
                        );
                    });
                },
            );
        }

        let row = ctx.read_response(tokens_row).expect("token labels row");
        let bar = ctx.read_response(bar).expect("context bar");
        assert!(
            bar.rect.top() >= row.rect.bottom(),
            "bar sits on the send row, below the labels row and the input"
        );
        assert!(
            bar.rect.right() >= 770.0,
            "bar must be right-aligned on the send row: {:?}",
            bar.rect
        );
        assert!(
            bar.rect.width() >= 250.0,
            "bar takes the width the send controls leave, so its text cannot clip: {:?}",
            bar.rect
        );
        assert!(
            row.rect.width() < bar.rect.width(),
            "labels row is content-sized; the bar gets the remaining gap"
        );

        // The "in" side is labelled explicitly (the context the model
        // saw), matching the "out" label — EN and KO.
        assert!(crate::i18n::EN.oc_tokens_in(110_150).ends_with("in"));
        assert!(crate::i18n::EN.oc_tokens_out(2_048).ends_with("out"));
        let ko = &crate::i18n::KO;
        assert!(ko.oc_tokens_in(110_150).contains("입력"));
        assert!(ko.oc_tokens_out(2_048).contains("출력"));

        // Unknown window: no bar, but the token labels still carry the
        // context count.
        session.oc.as_mut().unwrap().ctx_limit = None;
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        theme.apply(&ctx);
        for _ in 0..3 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        show_session(
                            ui,
                            &theme,
                            &mut session,
                            &MessageFilter::default(),
                            &crate::i18n::EN,
                            &NO_AC,
                        );
                    });
                },
            );
        }
        assert!(
            ctx.read_response(tokens_row).is_some(),
            "token labels render even without a known window"
        );
        assert!(
            ctx.read_response(egui::Id::new("oc_ctx_meter_marker").with("oc_meter"))
                .is_none(),
            "no window: no percentage bar"
        );
    }

    /// The terminal panel's JSON handling: wrapper payloads flatten and
    /// escaped strings unescape so the panel reads like a real terminal
    /// session, while JSON the command itself printed stays verbatim.
    #[test]
    fn terminal_unwrap_result_json() {
        // Plain output: untouched.
        assert_eq!(
            unwrap_result_json("Compiling aig-core\nFinished"),
            "Compiling aig-core\nFinished"
        );
        // A lone JSON string unescapes.
        assert_eq!(unwrap_result_json("\"line1\\nline2\\n\""), "line1\nline2\n");
        // stdout/stderr wrapper flattens in terminal order.
        assert_eq!(
            unwrap_result_json(r#"{"stdout":"ok","stderr":"warning: unused"}"#),
            "ok\nwarning: unused"
        );
        // opencode-style wrapper: only the payload shows.
        assert_eq!(
            unwrap_result_json(
                r#"{"output":"built in 3s","title":"Bash","metadata":{"exit_code":0,"duration":120}}"#
            ),
            "built in 3s"
        );
        // JSON the command itself printed is NOT a wrapper: verbatim.
        let own = r#"{"items":[1,2],"count":2}"#;
        assert_eq!(unwrap_result_json(own), own);
        // Broken JSON: verbatim, never a parse error in the UI.
        let broken = "{\"stdout\": \"unterminated";
        assert_eq!(unwrap_result_json(broken), broken);
    }

    /// The terminal panel's source data: every command ToolUse in
    /// transcript order, paired with its ToolResult wherever that
    /// landed (a later user entry for claude, the same entry for
    /// opencode), and non-command tools ignored.
    #[test]
    fn terminal_command_pairs_order_and_results() {
        let session = session_with(&[
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"let me check"}]},"uuid":"a0"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo build","description":"build"}}]},"uuid":"a1"}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"Compiling...\nDone","is_error":false}]},"uuid":"u1"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"t2","name":"Read","input":{"file_path":"/x"}}]},"uuid":"a2"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"t3","name":"Bash","input":{"command":"cargo test","description":"test"}}]},"uuid":"a3"}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t3","content":"0 failed","is_error":true}]},"uuid":"u3"}"#,
        ]);
        let pairs = command_pairs(&session.entries);
        assert_eq!(pairs.len(), 2, "Read is not a command: {:?}", pairs);
        assert_eq!(pairs[0].1, "cargo build");
        assert_eq!(
            pairs[0].2.as_ref().expect("result paired"),
            &("Compiling...\nDone".to_string(), false)
        );
        assert_eq!(pairs[1].1, "cargo test");
        assert_eq!(
            pairs[1].2.as_ref().expect("result paired"),
            &("0 failed".to_string(), true)
        );
        assert_eq!(pairs[0].0, "a1", "entry uuid for the jump");
    }

    /// The terminal panel renders when toggled, hides the composer-less
    /// empty state when there are no commands, and clicking a command
    /// block jumps to its entry in the transcript.
    #[test]
    fn terminal_panel_toggles_and_jumps() {
        static NO_AC: crate::autocomplete::AcCtx<'static> = crate::autocomplete::AcCtx {
            commands: &[],
            cwd: None,
        };
        let theme = aig_render::ThemePreference::Dark.theme();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));

        let mut session = session_with(&[
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo build"}}]},"uuid":"a1"}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"{\"stdout\":\"Done\"}","is_error":false}]},"uuid":"u1"}"#,
        ]);
        session.summary.session_id = "oc_term".into();
        let block_id = egui::Id::new("terminal_block").with("a1");

        // Fresh context per phase (read_response keeps prior widgets).
        let render = |session: &mut OpenSession| {
            let ctx = egui::Context::default();
            ctx.set_fonts(egui::FontDefinitions::default());
            theme.apply(&ctx);
            for _ in 0..3 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            show_session(
                                ui,
                                &theme,
                                session,
                                &MessageFilter::default(),
                                &crate::i18n::EN,
                                &NO_AC,
                            );
                        });
                    },
                );
            }
            ctx
        };

        // Closed: no panel content — but the toolbar toggle itself must
        // be visible (a button buried in the ☰ menu would not render
        // with the menu closed).
        let ctx = render(&mut session);
        assert!(
            ctx.read_response(egui::Id::new("terminal_toggle_marker").with("oc_term"))
                .is_some(),
            "terminal toggle must sit in the visible toolbar row"
        );
        assert!(ctx.read_response(block_id).is_none(), "panel closed");

        // Open: the panel shows immediately — on the very first frame
        // the background extraction has just been spawned, so the
        // spinner note is the only content.
        session.terminal_open = true;
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        theme.apply(&ctx);
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show_session(
                        ui,
                        &theme,
                        &mut session,
                        &MessageFilter::default(),
                        &crate::i18n::EN,
                        &NO_AC,
                    );
                });
            },
        );
        assert!(
            ctx.read_response(egui::Id::new("terminal_loading_marker").with("oc_term"))
                .is_some(),
            "panel opens instantly with the loading spinner"
        );
        assert!(
            ctx.read_response(block_id).is_none(),
            "content not landed yet"
        );

        // Drive frames until the background extraction lands (the
        // thread pushes into the slot; the next frame's panel drains).
        let mut landed = None;
        for _ in 0..200 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        show_session(
                            ui,
                            &theme,
                            &mut session,
                            &MessageFilter::default(),
                            &crate::i18n::EN,
                            &NO_AC,
                        );
                    });
                },
            );
            if let Some(block) = ctx.read_response(block_id) {
                landed = Some((ctx.clone(), block));
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let (ctx, block) =
            landed.expect("background extraction lands and renders the command block");
        let transcript = ctx
            .read_response(egui::Id::new("transcript_width_marker").with("oc_term"))
            .expect("transcript marker rendered");
        assert!(
            block.rect.left() > 700.0 && block.rect.right() > 1100.0,
            "panel sits on the right side: {:?}",
            block.rect
        );
        assert!(
            transcript.rect.right() <= block.rect.left() + 1.0,
            "transcript must not run under the terminal panel: transcript {:?}, panel block {:?}",
            transcript.rect,
            block.rect
        );

        // Clicking the block jumps to the entry in the transcript.
        let center = block.rect.center();
        let _ = ctx.run(
            egui::RawInput {
                events: vec![
                    egui::Event::PointerMoved(center),
                    egui::Event::PointerButton {
                        pos: center,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Default::default(),
                    },
                ],
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show_session(
                        ui,
                        &theme,
                        &mut session,
                        &MessageFilter::default(),
                        &crate::i18n::EN,
                        &NO_AC,
                    );
                });
            },
        );
        let _ = ctx.run(
            egui::RawInput {
                events: vec![egui::Event::PointerButton {
                    pos: center,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                }],
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show_session(
                        ui,
                        &theme,
                        &mut session,
                        &MessageFilter::default(),
                        &crate::i18n::EN,
                        &NO_AC,
                    );
                });
            },
        );
        assert_eq!(
            session.highlight.as_deref(),
            Some("a1"),
            "click highlights the entry"
        );
        // jump_pending was set with the highlight and already consumed
        // by these render frames (the transcript scrolled to the entry
        // and cleared it) — that consume-on-render is itself the
        // tested behavior of the annotations/minimap jumps.
    }

    /// Long command lines must not poison the terminal panel: the
    /// panel's content scroll area is scrollable in BOTH axes, so an
    /// unbounded-width command (a LayoutJob label never wraps) clips
    /// inside the viewport instead of expanding the panel's min_rect —
    /// egui persists the panel's content rect as PanelState every
    /// frame, and a vertical-only scroll area with auto_shrink([false,
    /// false]) expands to fit content on the cross axis. A poisoned
    /// state made the resizable panel swallow the whole view on the
    /// next frame, painting its background behind the bubbles.
    #[test]
    fn terminal_panel_long_commands_do_not_grow_the_panel() {
        static NO_AC: crate::autocomplete::AcCtx<'static> = crate::autocomplete::AcCtx {
            commands: &[],
            cwd: None,
        };
        let theme = aig_render::ThemePreference::Dark.theme();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));

        let long_cmd = format!(
            "cargo build --features {} --release",
            "very-long-flag ".repeat(40)
        );
        let mut session = session_with(&[
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"short"}}]},"uuid":"a1"}"#,
        ]);
        session.summary.session_id = "oc_longcmd".into();
        session.summary.backend = aig_core::Backend::Opencode;
        {
            let e = &mut session.entries[0];
            if let Some(aig_core::TranscriptContent::Assistant(bs)) = e.content.as_mut() {
                if let Some(aig_core::ContentBlock::ToolUse { input, .. }) = bs.first_mut() {
                    input["command"] = serde_json::json!(long_cmd);
                }
            }
        }
        session.terminal_open = true;
        // Deterministic content: pre-fill the cache the way the
        // background extraction would (the async landing path is
        // covered by terminal_panel_toggles_and_jumps).
        session.terminal_cache.version = session.transcript_version;
        session.terminal_cache.pairs = extract_terminal_pairs(&session.entries);

        let panel_id = egui::Id::new("terminal_panel_marker").with("oc_longcmd");
        let transcript_id = egui::Id::new("transcript_width_marker").with("oc_longcmd");
        let block_id = egui::Id::new("terminal_block").with("a1");

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        theme.apply(&ctx);
        // Many frames: the poisoning took one frame to store and one to
        // load — a stable layout across a dozen frames proves the state
        // the panel persists never widens.
        for frame in 0..12 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        show_session(
                            ui,
                            &theme,
                            &mut session,
                            &MessageFilter::default(),
                            &crate::i18n::EN,
                            &NO_AC,
                        );
                    });
                },
            );
            let panel = ctx
                .read_response(panel_id)
                .expect("panel marker rendered")
                .rect;
            assert!(
                panel.width() <= 400.0,
                "frame {frame}: panel grew past its default width: {panel:?}"
            );
            let transcript = ctx
                .read_response(transcript_id)
                .expect("transcript marker rendered")
                .rect;
            assert!(
                transcript.right() <= panel.left() + 1.0,
                "frame {frame}: transcript runs under the panel: {transcript:?} vs {panel:?}"
            );
        }
        // The long command still rendered (clipped/scrollable, not lost).
        assert!(
            ctx.read_response(block_id).is_some(),
            "long command block renders"
        );
    }

    /// Regression (reported: "panel shows below/behind the session
    /// text", opencode sessions): markdown tables lay out at content
    /// width (Grid cells never wrap), so a wide table grew the
    /// transcript's laid-out extent past its reserved column and
    /// painted over the terminal panel's background. Tables now sit in
    /// a horizontal scroll area (like code blocks); this test pins the
    /// end-to-end invariant — nothing rendered by the transcript may
    /// lay out past its allocated width.
    #[test]
    fn transcript_content_stays_out_of_terminal_panel() {
        static NO_AC: crate::autocomplete::AcCtx<'static> = crate::autocomplete::AcCtx {
            commands: &[],
            cwd: None,
        };
        let theme = aig_render::ThemePreference::Dark.theme();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));

        // One command pair (so the panel has a block to anchor on) and
        // an assistant turn whose markdown carries a table far wider
        // than the transcript column — the content that used to lay
        // out under the panel.
        let wide_cell = "cell text ".repeat(60);
        let table_md =
            format!("Summary:\n\n| Check | Result |\n|---|---|\n| `resolve` | {wide_cell} |\n");
        let mut session = session_with(&[
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo build"}}]},"uuid":"a1"}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"{\"stdout\":\"Done\"}","is_error":false}]},"uuid":"u1"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"placeholder"}]},"uuid":"a2"}"#,
        ]);
        session.summary.session_id = "oc_clip".into();
        {
            let e = &mut session.entries[2];
            if let Some(aig_core::TranscriptContent::Assistant(bs)) = e.content.as_mut() {
                if let Some(aig_core::ContentBlock::Text(text)) = bs.first_mut() {
                    *text = table_md;
                }
            }
        }
        session.terminal_open = true;
        session.terminal_cache.version = session.transcript_version;
        session.terminal_cache.pairs = extract_terminal_pairs(&session.entries);

        let width_id = egui::Id::new("transcript_width_marker").with("oc_clip");
        let extent_id = egui::Id::new("transcript_extent_marker").with("oc_clip");
        let block_id = egui::Id::new("terminal_block").with("a1");
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        theme.apply(&ctx);
        for _ in 0..3 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        show_session(
                            ui,
                            &theme,
                            &mut session,
                            &MessageFilter::default(),
                            &crate::i18n::EN,
                            &NO_AC,
                        );
                    });
                },
            );
        }
        let width = ctx.read_response(width_id).expect("width marker").rect;
        let extent = ctx.read_response(extent_id).expect("extent marker").rect;
        let block = ctx
            .read_response(block_id)
            .expect("terminal block rendered")
            .rect;

        // The table must render (bounded and scrollable, not lost).
        assert!(extent.width() > 100.0, "table content rendered");
        // …and everything the transcript laid out stays inside its
        // allocated column, clear of the panel.
        assert!(
            extent.right() <= width.right() + 1.0,
            "transcript content lays out past its column into the terminal panel: \
             extent {extent:?} vs allocated {width:?}"
        );
        assert!(
            width.right() <= block.left() + 1.0,
            "transcript column overlaps the panel: {width:?} vs block {block:?}"
        );

        // Grab space: the panel's resize splitter needs clearance from
        // the transcript's scrollbar (egui's resize grab radius is 5px
        // each side) — the spacer panel keeps the panel's left edge a
        // full gap away from the transcript's column.
        let panel = ctx
            .read_response(egui::Id::new("terminal_panel_marker").with("oc_clip"))
            .expect("panel marker rendered")
            .rect;
        assert!(
            panel.left() - width.right() >= 6.0,
            "no grab space between the transcript scrollbar and the panel \
             resizer: gap {:.1}px ({width:?} vs {panel:?})",
            panel.left() - width.right()
        );
    }

    /// The opencode session composer (§15 live chat): opencode sessions
    /// get the API-driven composer instead of the claude-resume one,
    /// Enter delivers the typed prompt to the oc pipe, and the
    /// permission card's buttons answer the pending request.
    #[test]
    fn oc_composer_sends_and_answers_permissions() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));

        let mut session = session_with(&[]);
        session.summary.backend = aig_core::Backend::Opencode;
        session.summary.session_id = "ses_oc".into();
        session.oc = Some(crate::state::OcLive::default());

        let oc_input = egui::Id::new("oc_composer").with("ses_oc");
        let claude_input = egui::Id::new("session_composer").with("ses_oc");
        let deny_marker = egui::Id::new("oc_perm_deny_marker").with("ses_oc");
        let meter_marker = egui::Id::new("oc_ctx_meter_marker").with("ses_oc");

        let render = |session: &mut OpenSession, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                screen_rect: Some(screen),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show_session(
                        ui,
                        &theme,
                        session,
                        &MessageFilter::default(),
                        &crate::i18n::EN,
                        &NO_AC,
                    );
                });
            });
        };
        // egui registers a click only when the press and release land in
        // different frames: press, then release.
        let click_at = |pos: egui::Pos2| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
            ]
        };
        let release_at = |pos: egui::Pos2| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                },
            ]
        };

        // Settle: the oc composer renders, the claude one doesn't. The
        // composer panel converges from its stale default height over
        // the first frames and read_response reports the previous pass,
        // so run 3 frames before trusting any rect (see
        // composer_visible_with_long_transcript).
        for _ in 0..3 {
            render(&mut session, vec![]);
        }
        assert!(
            ctx.read_response(oc_input).is_some(),
            "the opencode composer must render"
        );
        assert!(
            ctx.read_response(claude_input).is_none(),
            "the claude-resume composer must stay hidden for opencode sessions"
        );
        assert!(
            ctx.read_response(meter_marker).is_none(),
            "no usage yet: the context meter must stay hidden"
        );

        // Usage lands (a poll fetched messages): the meter renders as a
        // progress bar against the model's window — the probe appears.
        session.oc.as_mut().unwrap().usage = Some(crate::state::OcUsage {
            context: 110_150,
            output: 30,
            cost_usd: 0.01,
        });
        session.oc.as_mut().unwrap().ctx_limit = Some(262_144);
        for _ in 0..3 {
            render(&mut session, vec![]);
        }
        assert!(
            ctx.read_response(meter_marker).is_some(),
            "usage present: the context meter must render"
        );
        session.oc.as_mut().unwrap().usage = None;

        // Click into the composer to focus it, type (state set directly),
        // press Enter: the prompt must land in the oc pipe, the composer
        // must clear, and the text must be recorded for recall.
        let input_rect = ctx.read_response(oc_input).unwrap().rect;
        let pos = input_rect.center();
        render(&mut session, click_at(pos));
        render(&mut session, release_at(pos));
        session.composer_input = "hello opencode".into();
        render(
            &mut session,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }],
        );
        let oc = session.oc.as_ref().expect("live state vanished");
        assert_eq!(oc.prompt.as_deref(), Some("hello opencode"));
        assert!(session.composer_input.is_empty(), "composer must clear");
        let mut recall = String::new();
        session.history.up(&mut recall);
        assert_eq!(
            recall, "hello opencode",
            "sent text must be recorded for recall"
        );

        // Permission card: a blocking request renders with the three
        // answers; Deny delivers (id, Reject) to the reply pipe. A 1px
        // marker at the deny button's left edge locates it for the
        // click (a full-size marker would steal the pointer hit).
        session.oc.as_mut().unwrap().prompt = None;
        session.oc.as_mut().unwrap().permission = Some(crate::state::OcPermCard {
            id: "req_1".into(),
            action: Some("run tool Bash".into()),
            resources: vec!["rm -rf /tmp/x".into()],
            message: None,
        });
        for _ in 0..3 {
            render(&mut session, vec![]);
        }
        let btn_rect = ctx
            .read_response(deny_marker)
            .expect("permission card must render its deny button")
            .rect;
        // A few px right of the marker sliver: inside the deny button.
        let click_pos = egui::Pos2::new(btn_rect.right() + 5.0, btn_rect.center().y);
        render(&mut session, click_at(click_pos));
        render(&mut session, release_at(click_pos));
        let oc = session.oc.as_ref().expect("live state vanished");
        let reply = oc
            .permission_reply
            .as_ref()
            .expect("clicking an answer must deliver a reply");
        assert_eq!(reply.0, "req_1");
        assert_eq!(reply.1, crate::state::OcDecision::Reject);
    }

    /// The question form card: a pending form (the question tool
    /// blocking mid-turn) renders with its options; picking one and
    /// Submit delivers (form id, answer payload) to the reply pipe,
    /// typing an own answer overrides the pick, Dismiss delivers to the
    /// cancel pipe — and Submit stays inert until the question is
    /// answered.
    #[test]
    fn oc_composer_answers_question_forms() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));

        let mut session = session_with(&[]);
        session.summary.backend = aig_core::Backend::Opencode;
        session.summary.session_id = "ses_oc".into();
        session.oc = Some(crate::state::OcLive::default());

        let opt_marker = |oi: usize| egui::Id::new("oc_form_opt_marker").with("ses_oc").with(oi);
        let submit_marker = egui::Id::new("oc_form_submit_marker").with("ses_oc");
        let dismiss_marker = egui::Id::new("oc_form_dismiss_marker").with("ses_oc");
        let edit_marker = egui::Id::new("oc_form_edit_marker").with("ses_oc");

        // A pending question form in the exact shape the question tool
        // sends; `draft_custom` pre-fills the free-text answer.
        let give_form = |session: &mut OpenSession, draft_custom: &str| {
            let form = aig_opencode::OcForm {
                id: "frm_1".into(),
                session_id: "ses_oc".into(),
                title: "Questions".into(),
                metadata: None,
                fields: vec![aig_opencode::OcFormField {
                    key: "q0".into(),
                    kind: "string".into(),
                    title: Some("v1.1.7 release?".into()),
                    description: Some("Cut the release now, or wait for verification?".into()),
                    required: None,
                    custom: Some(true),
                    options: vec![
                        aig_opencode::OcFormOption {
                            value: "Cut v1.1.7 now".into(),
                            label: "Cut v1.1.7 now".into(),
                            description: None,
                        },
                        aig_opencode::OcFormOption {
                            value: "Wait".into(),
                            label: "Wait".into(),
                            description: Some("Check the 413 card first".into()),
                        },
                    ],
                }],
            };
            let mut card = crate::state::OcFormCard::new(form);
            card.draft[0].custom = draft_custom.into();
            session.oc.as_mut().unwrap().form = Some(card);
        };

        let render = |session: &mut OpenSession, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                screen_rect: Some(screen),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show_session(
                        ui,
                        &theme,
                        session,
                        &MessageFilter::default(),
                        &crate::i18n::EN,
                        &NO_AC,
                    );
                });
            });
        };
        let click_at = |pos: egui::Pos2| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
            ]
        };
        let release_at = |pos: egui::Pos2| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                },
            ]
        };
        let click_button = |marker: egui::Id| -> egui::Pos2 {
            let rect = ctx
                .read_response(marker)
                .expect("question card must render its buttons")
                .rect;
            egui::Pos2::new(rect.right() + 5.0, rect.center().y)
        };

        // The card renders with the question, its options, the free-text
        // box and both buttons (3 frames for panel convergence). The
        // options stack vertically as an ordered list: one per line,
        // number in front — the second option starts below the first.
        give_form(&mut session, "");
        for _ in 0..3 {
            render(&mut session, vec![]);
        }
        assert!(ctx.read_response(opt_marker(0)).is_some());
        assert!(ctx.read_response(opt_marker(1)).is_some());
        assert!(ctx.read_response(submit_marker).is_some());
        assert!(ctx.read_response(dismiss_marker).is_some());
        assert!(ctx.read_response(edit_marker).is_some());
        let first = ctx.read_response(opt_marker(0)).unwrap().rect;
        let second = ctx.read_response(opt_marker(1)).unwrap().rect;
        assert!(
            second.top() >= first.bottom() - 1.0,
            "options must each sit on a line of their own: {first:?} vs {second:?}"
        );
        assert!(
            second.left() <= first.left() + 1.0,
            "options align as a list: {first:?} vs {second:?}"
        );

        // Submit before answering: the button stays inert — nothing
        // reaches the reply pipe, the card stays.
        let pos = click_button(submit_marker);
        render(&mut session, click_at(pos));
        render(&mut session, release_at(pos));
        let oc = session.oc.as_ref().expect("live state vanished");
        assert!(
            oc.form_reply.is_none(),
            "an unanswered question must not submit"
        );
        assert!(oc.form.is_some(), "the card must stay up");

        // Pick the first option: the draft records the selection.
        let pos = click_button(opt_marker(0));
        render(&mut session, click_at(pos));
        render(&mut session, release_at(pos));
        let oc = session.oc.as_ref().expect("live state vanished");
        assert_eq!(
            oc.form.as_ref().unwrap().draft[0].selected,
            vec![0],
            "clicking an option must select it"
        );

        // Submit: the reply pipe gets (form id, {q0: option value}) and
        // the card comes down.
        let pos = click_button(submit_marker);
        render(&mut session, click_at(pos));
        render(&mut session, release_at(pos));
        let oc = session.oc.as_ref().expect("live state vanished");
        let (form_id, answer) = oc
            .form_reply
            .as_ref()
            .expect("submitting must deliver a reply");
        assert_eq!(form_id, "frm_1");
        assert_eq!(answer, &serde_json::json!({ "q0": "Cut v1.1.7 now" }));
        assert!(oc.form.is_none(), "the card must come down on submit");

        // An own answer overrides the pick: the typed text is q0.
        session.oc.as_mut().unwrap().form_reply = None;
        give_form(&mut session, "my own answer");
        for _ in 0..3 {
            render(&mut session, vec![]);
        }
        let pos = click_button(submit_marker);
        render(&mut session, click_at(pos));
        render(&mut session, release_at(pos));
        let oc = session.oc.as_ref().expect("live state vanished");
        assert_eq!(
            oc.form_reply.as_ref().unwrap().1,
            serde_json::json!({ "q0": "my own answer" }),
            "typed text must win over any selection"
        );

        // Dismiss: the cancel pipe gets the form id, no reply, card
        // down.
        session.oc.as_mut().unwrap().form_reply = None;
        give_form(&mut session, "");
        for _ in 0..3 {
            render(&mut session, vec![]);
        }
        let pos = click_button(dismiss_marker);
        render(&mut session, click_at(pos));
        render(&mut session, release_at(pos));
        let oc = session.oc.as_ref().expect("live state vanished");
        assert_eq!(oc.form_cancel.as_deref(), Some("frm_1"));
        assert!(oc.form_reply.is_none());
        assert!(oc.form.is_none(), "the card must come down on dismiss");
    }

    /// The oc composer routes "/name args" to the service's command
    /// endpoint (§15.4 step 4); everything else goes down the prompt
    /// pipe.
    #[test]
    fn oc_send_routes_slash_commands() {
        let mut session = session_with(&[]);
        session.summary.backend = aig_core::Backend::Opencode;
        session.oc = Some(crate::state::OcLive::default());

        // Plain text → the prompt pipe.
        session.composer_input = "hello there".into();
        oc_send(&mut session);
        let oc = session.oc.as_ref().unwrap();
        assert_eq!(oc.prompt.as_deref(), Some("hello there"));
        assert!(oc.command.is_none());
        assert!(session.composer_input.is_empty(), "composer must clear");

        // "/name args" → the command endpoint, prompt untouched.
        session.oc.as_mut().unwrap().prompt = None;
        session.composer_input = "/review uncommitted changes".into();
        oc_send(&mut session);
        let oc = session.oc.as_ref().unwrap();
        assert!(
            oc.prompt.is_none(),
            "commands must not enter the prompt pipe"
        );
        assert_eq!(
            oc.command.clone(),
            Some(("review".to_string(), "uncommitted changes".to_string()))
        );

        // No-argument command.
        session.oc.as_mut().unwrap().command = None;
        session.composer_input = "/goal".into();
        oc_send(&mut session);
        assert_eq!(
            session.oc.as_ref().unwrap().command.clone(),
            Some(("goal".to_string(), String::new()))
        );

        // Bare "/" is not a command: it falls through to the prompt.
        session.oc.as_mut().unwrap().command = None;
        session.composer_input = "/".into();
        oc_send(&mut session);
        assert!(session.oc.as_ref().unwrap().command.is_none());
        assert_eq!(session.oc.as_ref().unwrap().prompt.as_deref(), Some("/"));

        // Empty input never sends anything.
        session.oc.as_mut().unwrap().prompt = None;
        session.composer_input = "   ".into();
        oc_send(&mut session);
        assert!(session.oc.as_ref().unwrap().prompt.is_none());
    }

    fn session_with(lines: &[&str]) -> OpenSession {
        let bytes: Vec<u8> = lines
            .iter()
            .flat_map(|l| l.as_bytes().iter().copied().chain(std::iter::once(b'\n')))
            .collect();
        OpenSession {
            summary: aig_core::SessionSummary {
                file_path: "/tmp/x.jsonl".into(),
                session_id: "sess-1".into(),
                backend: Default::default(),
                project_path: Some("/tmp".into()),
                title: "test".into(),
                first_timestamp: None,
                last_timestamp: None,
                size_bytes: 0,
                line_count: lines.len() as u64,
                models: vec![],
                git_branch: None,
                modified: None,
                stats: Default::default(),
            },
            entries: aig_core::sessions::parse_transcript_bytes(&bytes),
            oc: None,
            folded: Default::default(),
            folded_persisted: Default::default(),
            auto_scroll: true,
            loaded_size: 0,
            export_error: None,
            fork_requested: false,
            compare_requested: false,
            needs_attention: false,
            terminal_open: false,
            transcript_version: 0,
            terminal_cache: Default::default(),
            highlight: None,
            jump_pending: false,
            scroll_to_uuid: None,
            tool_cursor: None,
            history: crate::input_history::InputHistory::empty(),
            composer_input: String::new(),
            ac: Default::default(),
            attachments: Vec::new(),
            attach_error: None,
            resume_request: None,
            delete_requested: false,
            bookmarks: Default::default(),
            notes: String::new(),
            annotations_persisted: Default::default(),
            annotations_open: false,
        }
    }

    /// The session view must follow the window width: none of its rows
    /// (toolbar with the transcript path, tool-card headers, composer)
    /// may widen the layout when the window is narrower than their
    /// natural content — long text truncates into its box instead.
    #[test]
    fn session_view_follows_window_width() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        let long = "/home/kschulz/StudioProjects/AIG/very/deeply/nested/directory/structure/with/a/long/name/session-file-uuid-here.jsonl";
        let lines = [
            r#"{"type":"user","message":{"role":"user","content":"a rather long user question that goes on and on about some topic or another and keeps going past the edge"},"uuid":"u1"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"thinking","thinking":"let me think about this problem at some length because thinking blocks can also be very long indeed"},{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/home/kschulz/StudioProjects/AIG/some/quite/deeply/nested/path/src/lib.rs"}}]},"uuid":"a1"}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"fn main() { println!(\"a long line of output code that would be very wide if not wrapped or scrolled: 1111111111111111111111111111111111\"); }"}]},"uuid":"u2"}"#,
            r#"{"type":"system","subtype":"stop_hook_summary","hookCount":2,"uuid":"h1","timestamp":"2026-11-25T10:00:10.000Z"}"#,
        ];
        let mut session = session_with(&lines);
        session.summary.file_path = long.into();

        // Far narrower than the toolbar + path; 3 frames let the composer
        // panel converge (egui panel semantics).
        for width in [300.0, 200.0] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.0));
            let mut overflow = 0.0;
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let avail = ui.max_rect();
                        show_session(
                            ui,
                            &theme,
                            &mut session,
                            &MessageFilter::default(),
                            &crate::i18n::EN,
                            &NO_AC,
                        );
                        overflow = ui.min_rect().right() - avail.right();
                    });
                });
            }
            assert!(
                overflow < 1.0,
                "session content overflows a {width}px window by {overflow:.1}px"
            );
        }
    }

    /// A realistic noisy transcript (hooks, queued prompts, cache-control
    /// request payloads, attachments, mode switches) must render without
    /// panicking — and the session composer must stay visible at the bottom.
    #[test]
    fn meta_lines_render_and_composer_stays_visible() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        let mut session = session_with(&[
            r#"{"type":"user","message":{"role":"user","content":"hi"},"uuid":"u1"}"#,
            r#"{"type":"queue-operation","operation":"enqueue","content":"and this?","sessionId":"s"}"#,
            r#"{"type":"queue-operation","operation":"dequeue","sessionId":"s"}"#,
            r#"{"type":"api-request","sessionId":"s","params":{"cacheControl":{"type":"ephemeral"},"model":"x"}}"#,
            r#"{"type":"api-request-blob","sessionId":"s","message":{"role":"user","content":[{"type":"text","text":"<system-reminder>…"}]}}"#,
            r#"{"type":"mode","mode":"normal","sessionId":"s"}"#,
            r#"{"type":"file-history-snapshot","messageId":"m1","snapshot":{}}"#,
            r#"{"type":"attachment","attachment":{"type":"hook_success","hookName":"SessionStart:startup","exitCode":0},"uuid":"h1"}"#,
            r#"{"type":"attachment","attachment":{"type":"queued_command","prompt":"and this?","commandMode":"prompt"},"uuid":"q1"}"#,
            r#"{"type":"attachment","attachment":{"type":"environment","cwd":"/h"},"uuid":"v1"}"#,
            r#"{"type":"system","subtype":"turn_duration","durationMs":1234,"uuid":"d1"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"answer"}]},"uuid":"a1"}"#,
        ]);

        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        // The composer panel needs a couple of frames to converge from its
        // stale default height to the content height (egui panel semantics);
        // read_response returns the second-to-last pass, so run 3 frames.
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show_session(
                        ui,
                        &theme,
                        &mut session,
                        &MessageFilter::default(),
                        &crate::i18n::EN,
                        &NO_AC,
                    );
                });
            });
        }

        let composer_id = egui::Id::new("session_composer").with("sess-1");
        let resp = ctx
            .read_response(composer_id)
            .expect("session composer never rendered");
        assert!(
            resp.rect.height() > 8.0 && resp.rect.bottom() <= screen.bottom(),
            "session composer not visible at the bottom: {:?}",
            resp.rect
        );
        assert!(resp.rect.bottom() > screen.bottom() - 200.0);

        // Hidden meta lines must not leave any raw-JSON code blocks behind:
        // count painted widgets is hard headlessly, but the full render must
        // at least not panic — covered by reaching this point.
    }

    /// Layout guarantees: the toolbar renders at the top, the transcript
    /// scroll area gets the bulk of the panel, and the multi-line composer
    /// sits at the bottom without overlapping either. Regression test for
    /// the cramped layout where the toolbar vanished and no transcript
    /// text was visible.
    /// While an opencode session's initial transcript load is in
    /// flight, the view shows the spinner note and nothing else — no
    /// blank transcript, no composer to type into; once the load
    /// lands, the full view (composer included) returns.
    #[test]
    fn oc_session_view_loading_state() {
        static NO_AC: crate::autocomplete::AcCtx<'static> = crate::autocomplete::AcCtx {
            commands: &[],
            cwd: None,
        };
        let theme = aig_render::ThemePreference::Dark.theme();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        let mut session = session_with(&[]);
        session.summary.session_id = "oc_loading_view".into();
        session.summary.backend = aig_core::Backend::Opencode;
        session.oc = Some(crate::state::OcLive {
            loading: true,
            ..Default::default()
        });

        // Fresh context per phase: read_response keeps widgets from the
        // previous pass, so "not rendered" needs a context that never
        // saw the widget. 3 frames per phase: egui panels converge from
        // a stale default height over a couple of passes, and
        // read_response only sees the second-to-last one.
        let render = |session: &mut OpenSession| {
            let ctx = egui::Context::default();
            ctx.set_fonts(egui::FontDefinitions::default());
            theme.apply(&ctx);
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        show_session(
                            ui,
                            &theme,
                            session,
                            &MessageFilter::default(),
                            &crate::i18n::EN,
                            &NO_AC,
                        );
                    });
                });
            }
            ctx
        };

        // Loading: spinner note, no composer.
        let ctx = render(&mut session);
        assert!(
            ctx.read_response(egui::Id::new("oc_composer").with("oc_loading_view"))
                .is_none(),
            "loading view must not render the composer"
        );

        // Landed: the full view returns.
        session.oc.as_mut().unwrap().loading = false;
        let ctx = render(&mut session);
        assert!(
            ctx.read_response(egui::Id::new("oc_composer").with("oc_loading_view"))
                .is_some(),
            "loaded view renders the composer again"
        );
    }

    #[test]
    fn session_layout_gives_toolbar_transcript_and_composer_space() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        let lines: Vec<String> = (0..50)
            .map(|i| {
                format!(
                    r#"{{"type":"assistant","message":{{"role":"assistant","content":[{{"type":"text","text":"conversation line {i}"}}]}},"uuid":"a{i}"}}"#
                )
            })
            .collect();
        let refs: Vec<&str> = lines.iter().map(|s| s.as_str()).collect();
        let mut session = session_with(&refs);

        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        // See the meta-lines test: 3 frames let the composer panel converge.
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show_session(
                        ui,
                        &theme,
                        &mut session,
                        &MessageFilter::default(),
                        &crate::i18n::EN,
                        &NO_AC,
                    );
                });
            });
        }

        // Composer: multi-line (4+ rows) and pinned to the bottom.
        let composer_id = egui::Id::new("session_composer").with("sess-1");
        let composer = ctx
            .read_response(composer_id)
            .expect("session composer never rendered")
            .rect;
        assert!(
            composer.height() >= 50.0,
            "composer is a cramped single line: {composer:?}"
        );
        assert!(
            composer.bottom() <= screen.bottom() && composer.bottom() > screen.bottom() - 200.0,
            "composer not at the bottom: {composer:?} vs screen {screen:?}"
        );

        // Scan the previous pass for the transcript scroll area and the
        // toolbar buttons. The scroll area is the tallest widget starting
        // below the toolbar; buttons are small clickable widgets above it.
        let mut scroll = egui::Rect::NOTHING;
        let mut toolbar_buttons = 0usize;
        ctx.viewport(|vp| {
            for (_, rects) in vp.prev_pass.widgets.layers() {
                for w in rects {
                    // Skip the panel-wide Ui rects (central panel, scroll
                    // area containers) that start at the very top.
                    if w.rect.min.y > 30.0 && w.rect.height() > scroll.height() {
                        scroll = w.rect;
                    }
                    if w.sense.contains(egui::Sense::CLICK)
                        && w.rect.max.y <= 35.0
                        && w.rect.height() < 45.0
                    {
                        toolbar_buttons += 1;
                    }
                }
            }
        });
        assert!(
            scroll.height() > 300.0,
            "transcript scroll area has no room: {scroll:?} (composer {composer:?})"
        );
        assert!(
            scroll.max.y <= composer.min.y + 1.0,
            "transcript overlaps the composer: {scroll:?} vs {composer:?}"
        );
        assert!(
            toolbar_buttons >= 4,
            "toolbar buttons (Fold/Unfold/Export/Fork/Compare) are not visible: found {toolbar_buttons}"
        );
    }

    /// "Unfold all" must insert the ids the collapsibles actually use:
    /// per block ("{uuid}:{index}"), not per entry. The old per-uuid ids
    /// matched nothing, so unfolding inserted dead ids — folding
    /// everything instead.
    #[test]
    fn fold_all_ids_match_block_collapsible_ids() {
        let lines = [
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"hi"},{"type":"thinking","thinking":"hm"},{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"x"}}]},"uuid":"a1"}"#,
        ];
        let mut session = session_with(&lines);
        let ids: Vec<String> = foldable_ids(&session.entries).collect();
        assert_eq!(
            ids,
            vec!["a1:1".to_string(), "a1:2".to_string()],
            "fold ids must be per collapsible block, got {ids:?}"
        );
        // Collapsibles default to folded (empty set = everything folded);
        // unfolding all marks every foldable id as opened.
        assert!(
            session.folded.is_empty(),
            "collapsibles start folded without any set entries"
        );
        session.fold_all(false, {
            let ids: Vec<String> = foldable_ids(&session.entries).collect();
            ids.into_iter()
        });
        assert!(session.folded.contains("a1:1"));
        assert!(session.folded.contains("a1:2"));
        // Folding all drops the opened exceptions back to the default.
        session.fold_all(true, std::iter::empty());
        assert!(session.folded.is_empty());
    }

    /// User-turn tool results are foldable too, with the same per-block id
    /// shape as assistant blocks — so their toggles share the session's
    /// (persisted) fold set instead of a throwaway per-frame one.
    #[test]
    fn user_tool_results_use_session_fold_ids() {
        let lines = [
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"output","is_error":false}]},"uuid":"u1"}"#,
        ];
        let session = session_with(&lines);
        let ids: Vec<String> = foldable_ids(&session.entries).collect();
        assert_eq!(ids, vec!["u1:0".to_string()], "got {ids:?}");
    }

    /// Minimap colors classify the conversation structure: tool traffic
    /// accent, user bubbles, assistant text dim, hidden bookkeeping gaps.
    #[test]
    fn minimap_colors_and_hit_testing() {
        let theme = aig_render::ThemePreference::Dark.theme();
        let lines = [
            r#"{"type":"user","message":{"role":"user","content":"q"},"uuid":"u1"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Read","input":{}}]},"uuid":"a1"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"done"}]},"uuid":"a2"}"#,
            r#"{"type":"attachment","attachment":{"type":"environment"},"uuid":"v1"}"#,
        ];
        let session = session_with(&lines);
        assert_eq!(
            minimap_color(&theme, &session.entries[0]),
            Some(theme.user_bubble)
        );
        assert_eq!(
            minimap_color(&theme, &session.entries[1]),
            Some(theme.accent)
        );
        assert_eq!(
            minimap_color(&theme, &session.entries[2]),
            Some(theme.text_dim)
        );
        assert_eq!(
            minimap_color(&theme, &session.entries[3]),
            Some(theme.text_faint),
            "meta notes are faint ticks"
        );

        // Hit testing maps click positions onto entries, clamped at the
        // edges; sub-pixel sessions still resolve exactly.
        let rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(14.0, 100.0));
        let step = rect.height() / 4.0;
        assert_eq!(minimap_hit(rect, step, 4, egui::pos2(7.0, 0.0)), 0);
        assert_eq!(minimap_hit(rect, step, 4, egui::pos2(7.0, 26.0)), 1);
        assert_eq!(minimap_hit(rect, step, 4, egui::pos2(7.0, 99.9)), 3);
        assert_eq!(
            minimap_hit(rect, step, 4, egui::pos2(7.0, 500.0)),
            3,
            "clamped"
        );
    }

    /// The minimap panel renders as part of show_session (the session
    /// layout test covers the whole view); this pins the interaction
    /// contract: a click resolves to an entry and marks highlight + jump.
    /// Exercised through minimap_hit + the highlight assignment the click
    /// handler performs, since egui panel rects aren't exposed to tests.
    #[test]
    fn minimap_click_marks_highlight_and_jump() {
        let lines = [
            r#"{"type":"user","message":{"role":"user","content":"first"},"uuid":"u1"}"#,
            r#"{"type":"user","message":{"role":"user","content":"second"},"uuid":"u2"}"#,
            r#"{"type":"user","message":{"role":"user","content":"third"},"uuid":"u3"}"#,
        ];
        let mut session = session_with(&lines);
        assert!(session.highlight.is_none());

        // What the click handler does, with a click 75% down the strip.
        let rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(14.0, 120.0));
        let step = rect.height() / session.entries.len() as f32;
        let pos = egui::pos2(7.0, rect.top() + rect.height() * 0.75);
        let i = minimap_hit(rect, step, session.entries.len(), pos);
        session.highlight = Some(session.entries[i].uuid.clone());
        session.jump_pending = true;

        assert_eq!(session.highlight.as_deref(), Some("u3"));
        assert!(session.jump_pending);
    }

    /// Search-hit highlight: the highlighted entry gets an outlined frame,
    /// the pending jump scrolls exactly once, and Escape clears it.
    #[test]
    fn highlight_jumps_once_and_escape_clears() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        let lines = [
            r#"{"type":"user","message":{"role":"user","content":"first line"},"uuid":"u1"}"#,
            r#"{"type":"user","message":{"role":"user","content":"the hit is here"},"uuid":"u2"}"#,
            r#"{"type":"user","message":{"role":"user","content":"last line"},"uuid":"u3"}"#,
        ];
        let mut session = session_with(&lines);
        session.highlight = Some("u2".into());
        session.jump_pending = true;

        let run = |ctx: &egui::Context, session: &mut OpenSession, escape: bool| {
            let events = if escape {
                vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: Some(egui::Key::Escape),
                    pressed: true,
                    repeat: false,
                    modifiers: Default::default(),
                }]
            } else {
                vec![]
            };
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show_session(
                        ui,
                        &theme,
                        session,
                        &MessageFilter::default(),
                        &crate::i18n::EN,
                        &NO_AC,
                    );
                });
            })
        };

        // Frame 1: highlight rendered (outlined frame exists around u2) and
        // the jump is consumed.
        let full = run(&ctx, &mut session, false);
        assert!(
            !session.jump_pending,
            "pending jump was not consumed by the first frame"
        );
        assert_eq!(session.highlight.as_deref(), Some("u2"));

        // The outlined frame is painted: the accent-colored stroke must
        // appear in the tessellated output.
        let accent = theme.accent;
        let prims = ctx.tessellate(full.shapes, 1.0);
        let framed = prims.iter().any(|cp| match &cp.primitive {
            egui::epaint::Primitive::Mesh(m) => m.vertices.iter().any(|v| v.color == accent),
            _ => false,
        });
        assert!(framed, "highlight outline not painted");

        // Escape clears the highlight.
        run(&ctx, &mut session, true);
        assert_eq!(session.highlight, None);
    }

    /// Prompt recall wiring: focusing the composer (click) and pressing
    /// Up fills it with the newest history entry; Down walks back to the
    /// empty draft.
    #[test]
    fn composer_up_arrow_recalls_history() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        let lines = [r#"{"type":"user","message":{"role":"user","content":"hi"},"uuid":"u1"}"#];
        let mut session = session_with(&lines);
        session.history = crate::input_history::InputHistory::from_entries([
            "old prompt".to_string(),
            "newer prompt".to_string(),
        ]);

        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        let run = |ctx: &egui::Context, session: &mut OpenSession, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show_session(
                        ui,
                        &theme,
                        session,
                        &MessageFilter::default(),
                        &crate::i18n::EN,
                        &NO_AC,
                    );
                });
            });
        };

        // One settle frame to register the composer widget.
        run(&ctx, &mut session, vec![]);
        let composer_id = egui::Id::new("session_composer").with("sess-1");
        // Focus the composer directly: egui's focus state is what the
        // recall wiring keys off (`resp.has_focus()`). One extra empty
        // frame lets the TextEdit install its focus-lock filter (it does
        // so one pass after gaining focus) — otherwise egui treats the
        // arrow keys as cardinal focus movement and jumps focus away,
        // exactly like a click would behave in the real app.
        ctx.memory_mut(|m| m.request_focus(composer_id));
        run(&ctx, &mut session, vec![]);

        // Up recalls the newest prompt; a second Up goes older.
        run(&ctx, &mut session, vec![key(egui::Key::ArrowUp)]);
        assert_eq!(
            session.composer_input, "newer prompt",
            "Up did not recall the newest history entry"
        );
        run(&ctx, &mut session, vec![key(egui::Key::ArrowUp)]);
        assert_eq!(session.composer_input, "old prompt");

        // Down twice: back to the newest, then back to the (empty) draft.
        run(&ctx, &mut session, vec![key(egui::Key::ArrowDown)]);
        assert_eq!(session.composer_input, "newer prompt");
        run(&ctx, &mut session, vec![key(egui::Key::ArrowDown)]);
        assert_eq!(session.composer_input, "");
    }

    fn key(k: egui::Key) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: Some(k),
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }
    }

    /// Folded-by-default notes: meta note bodies start folded; opening one
    /// registers the fold id, so the state round-trips.
    #[test]
    fn meta_notes_start_folded() {
        let lines =
            [r#"{"type":"attachment","attachment":{"type":"environment","cwd":"/h"},"uuid":"v1"}"#];
        let mut session = session_with(&lines);
        assert!(session.folded.is_empty());

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                show_session(
                    ui,
                    &theme,
                    &mut session,
                    &MessageFilter::default(),
                    &crate::i18n::EN,
                    &NO_AC,
                );
            });
        });
        // After one frame without clicks the note stays folded: the fold id
        // is only registered when the user opens it.
        assert!(
            session.folded.is_empty(),
            "meta note body must not start expanded"
        );
    }

    fn note_runs(lines: &[&str], highlight: Option<&str>) -> Vec<String> {
        // Describe the grouping plan in a comparable form.
        let bytes: Vec<u8> = lines
            .iter()
            .flat_map(|l| l.as_bytes().iter().copied().chain(std::iter::once(b'\n')))
            .collect();
        let entries = aig_core::sessions::parse_transcript_bytes(&bytes);
        group_note_runs(&entries, highlight)
            .into_iter()
            .map(|run| match run {
                EntryRun::Single(e) => format!("single:{}", e.uuid),
                EntryRun::Notes(notes) => format!(
                    "notes:{}:{}",
                    notes.len(),
                    notes.first().map(|e| e.uuid.as_str()).unwrap_or("?")
                ),
            })
            .collect()
    }

    /// Consecutive bookkeeping notes merge into one run; real messages and
    /// queued prompts stay on their own and break the runs.
    #[test]
    fn consecutive_notes_merge_into_one_group() {
        let plan = note_runs(
            &[
                r#"{"type":"user","message":{"role":"user","content":"hi"},"uuid":"u1"}"#,
                r#"{"type":"system","subtype":"turn_duration","durationMs":1000,"uuid":"s1"}"#,
                r#"{"type":"system","subtype":"stop_hook_summary","hookCount":1,"uuid":"s2"}"#,
                r#"{"type":"system","content":"notice","uuid":"s3"}"#,
                r#"{"type":"queue-operation","operation":"enqueue","content":"and?","sessionId":"s","uuid":"q1"}"#,
                r#"{"type":"system","subtype":"turn_duration","durationMs":2000,"uuid":"s4"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"answer"}]},"uuid":"a1"}"#,
            ],
            None,
        );
        assert_eq!(
            plan,
            vec![
                "single:u1".to_string(),
                "notes:3:s1".to_string(), // the burst merges under one fold
                "single:q1".to_string(),  // queued prompt breaks the run
                "single:s4".to_string(),  // lone note stays as-is
                "single:a1".to_string(),
            ]
        );
    }

    /// The highlighted entry (search hit, tool jump) never merges into a
    /// group, so the highlight frame can wrap it.
    #[test]
    fn highlighted_note_stays_single() {
        let lines = [
            r#"{"type":"system","subtype":"turn_duration","durationMs":1000,"uuid":"s1"}"#,
            r#"{"type":"system","subtype":"stop_hook_summary","hookCount":1,"uuid":"s2"}"#,
            r#"{"type":"system","content":"notice","uuid":"s3"}"#,
        ];
        assert_eq!(note_runs(&lines, None), vec!["notes:3:s1".to_string()]);
        assert_eq!(
            note_runs(&lines, Some("s2")),
            vec![
                "single:s1".to_string(),
                "single:s2".to_string(), // highlighted: frameable
                "single:s3".to_string(),
            ]
        );
    }

    /// A burst of system lines renders as ONE folded group (one header
    /// row), and hiding system messages skips the group entirely —
    /// neither may panic, and the composer must stay visible.
    #[test]
    fn note_burst_renders_compact_and_hide_system_smoke() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        let mut lines: Vec<String> =
            vec![r#"{"type":"user","message":{"role":"user","content":"hi"},"uuid":"u1"}"#.into()];
        for i in 0..20 {
            lines.push(format!(
                r#"{{"type":"system","subtype":"turn_duration","durationMs":{i}000,"uuid":"s{i}"}}"#
            ));
        }
        lines.push(
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"answer"}]},"uuid":"a1"}"#
                .into(),
        );
        let refs: Vec<&str> = lines.iter().map(|s| s.as_str()).collect();
        let mut session = session_with(&refs);

        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        for filter in [
            MessageFilter::default(),
            MessageFilter {
                hide_system: true,
                ..Default::default()
            },
        ] {
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        show_session(ui, &theme, &mut session, &filter, &crate::i18n::EN, &NO_AC);
                    });
                });
            }
            let composer_id = egui::Id::new("session_composer").with("sess-1");
            let resp = ctx
                .read_response(composer_id)
                .expect("session composer never rendered");
            assert!(
                resp.rect.bottom() <= screen.bottom(),
                "composer pushed off-screen with filter {filter:?}"
            );
            // The group starts folded: the fold id is only registered on
            // an explicit open.
            assert!(
                session.folded.is_empty(),
                "the merged group must start folded"
            );
        }
    }

    /// The filter's hidden categories round-trip through their persistence
    /// keys, and unknown keys are ignored.
    #[test]
    fn message_filter_keys_roundtrip() {
        let full = MessageFilter {
            hide_system: true,
            hide_thinking: true,
            hide_results: true,
            hide_commands: true,
        };
        assert_eq!(
            MessageFilter::from_keys(full.hidden_keys()),
            full,
            "all categories must round-trip"
        );
        assert_eq!(MessageFilter::from_keys([]), MessageFilter::default());
        assert_eq!(
            MessageFilter::from_keys(["system", "bogus", "commands"]),
            MessageFilter {
                hide_system: true,
                hide_commands: true,
                ..Default::default()
            },
            "unknown keys are dropped"
        );
        assert_eq!(MessageFilter::default().hidden_keys(), Vec::<&str>::new());
    }

    /// The visibility filter applies to the right categories only:
    /// system hides notes (not queued prompts), thinking/results/commands
    /// hide their blocks, text is never hidden.
    #[test]
    fn message_filter_hides_the_right_things() {
        use aig_core::{ContentBlock, MetaLine};
        let hide_all = MessageFilter {
            hide_system: true,
            hide_thinking: true,
            hide_results: true,
            hide_commands: true,
        };
        assert!(hide_all.hides_meta(&MetaLine::Note {
            title: "turn · 1s".into(),
            body: None
        }));
        assert!(!hide_all.hides_meta(&MetaLine::QueuedPrompt {
            content: "queued".into()
        }));
        assert!(hide_all.hides_block(&ContentBlock::Thinking("hm".into())));
        assert!(hide_all.hides_block(&ContentBlock::ToolResult {
            tool_use_id: "t".into(),
            content: "out".into(),
            is_error: false
        }));
        assert!(hide_all.hides_block(&ContentBlock::ToolUse {
            id: "t".into(),
            name: "Read".into(),
            input: serde_json::json!({})
        }));
        assert!(!hide_all.hides_block(&ContentBlock::Text("hi".into())));
    }
}
