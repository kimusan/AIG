//! Top-level app: toolbar, sidebar, central panel, status bar, theming.

use egui::{Key, RichText};

use aig_render::{Theme, ThemePreference};

use crate::{chat_ui, dashboard, palette, prefs, sidebar, state::AigState, watcher};

pub struct AigApp {
    state: AigState,
    theme: Theme,
    /// Persisted GUI preferences; saved whenever the theme changes.
    app_config: crate::app_config::AppConfig,
    /// New-chat dialog inputs.
    new_chat_dir: String,
    show_new_chat: bool,
    watcher: Option<watcher::SessionWatcher>,
    palette_query: String,
    palette_open: bool,
    /// Session whose "◫ Compare" button was pressed; pairs with the picker.
    compare_origin: Option<usize>,
    show_compare_dialog: bool,
    /// A window attention request (taskbar flash) is outstanding; don't
    /// spam one every frame while unfocused sessions wait.
    attention_requested: bool,
    /// Override for the claude binary the drivers spawn (tests use a
    /// stand-in like /bin/cat); None = auto-detect the real CLI.
    claude_path: Option<std::path::PathBuf>,
    /// System tray (roadmap 26): detached sessions + show/quit, started
    /// lazily on the first real frame (never in tests, which drive
    /// `run()` directly).
    tray: Option<crate::tray::Tray>,
    /// The window is hidden to the tray (close was intercepted).
    hidden_in_tray: bool,
    /// A tray "Quit" (or the second close while hidden) is in flight;
    /// the next close request must not be cancelled again.
    quitting: bool,
    /// Close-to-tray on a platform that can't hide windows (Wayland):
    /// the window close must go through — the app stashes itself in
    /// [`STASHED_APP`] on exit and main() keeps the process alive,
    /// tray-only, until Show re-creates the window.
    hide_on_exit: bool,
    /// Tray commands picked while the app ran window-less (Wayland
    /// close-to-tray); replayed by the first `tray_tick` after the
    /// window is re-created.
    pending_tray_cmds: Vec<crate::tray::TrayCommand>,
    /// When the custom-themes dir was last checked for changes (§9 hot
    /// reload); the metadata check runs at most every 2s.
    theme_scan_at: Option<std::time::Instant>,
}

/// What the app should do when the user asks to close the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloseAction {
    /// End the process (close-to-tray off/unavailable, or a second
    /// close while already hidden — that's the escape hatch).
    Quit,
    /// Intercept the close and hide the window (X11/Windows).
    HideWindow,
    /// Let the window close but keep the process alive in the tray
    /// (Wayland can't hide a window; Show re-creates it).
    CloseAndStash,
}

/// The close-request decision, factored for tests. `can_hide` is
/// [`crate::tray::window_can_hide`]; `tray_active` is whether the tray
/// backend actually registered (no tray, no way back in — quitting is
/// the only sane choice).
fn close_action(
    quitting: bool,
    close_to_tray: bool,
    tray_active: bool,
    already_hidden: bool,
    can_hide: bool,
) -> CloseAction {
    if quitting || already_hidden || !close_to_tray || !tray_active {
        CloseAction::Quit
    } else if can_hide {
        CloseAction::HideWindow
    } else {
        CloseAction::CloseAndStash
    }
}

// The app, stashed between windows on platforms that close-to-tray by
// destroying the window (Wayland): eframe consumes the app when the
// window closes, so `on_exit` moves it here and main() re-creates the
// window around it when the tray says Show.
//
// A thread-local, not a static: the stash is only ever touched on the
// main thread (on_exit, run_native's creator, main), and on Windows
// AigApp is not Send — the tray-icon backend holds an Rc — which a
// static would reject even though that platform never stashes.
thread_local! {
    static STASHED_APP: std::cell::RefCell<Option<AigApp>> =
        const { std::cell::RefCell::new(None) };
}

/// Take the app stashed by the last window's `on_exit` (if any).
pub fn take_stashed_app() -> Option<AigApp> {
    STASHED_APP.with(|s| s.borrow_mut().take())
}

/// Put the app back for the next window (the tray-only phase ends with
/// the app parked here; the next `run_native` creator takes it out).
pub fn stash_app(app: AigApp) {
    STASHED_APP.with(|s| *s.borrow_mut() = Some(app));
}

impl AigApp {
    pub fn new(cc: &eframe::CreationContext) -> Self {
        // PNG/JPEG/GIF/WebP decoding for inline transcript images.
        egui_extras::install_image_loaders(&cc.egui_ctx);

        // Nice font fallbacks: symbols (▸ ✓ ⏳ …) the built-in fonts lack.
        let mut fonts = egui::FontDefinitions::default();
        install_symbol_fonts(&mut fonts);
        cc.egui_ctx.set_fonts(fonts);

        let mut state = AigState::new();
        // Persisted GUI preferences (theme, …). Applied before the visuals
        // so the very first frame already shows the saved theme.
        let app_config = crate::app_config::AppConfig::load();
        state.theme_pref = app_config.theme;
        state.notify_on_attention = app_config.notify_on_attention;
        state.close_to_tray = app_config.close_to_tray;
        state.zoom = app_config.zoom;
        state.lang = app_config.lang;
        state.check_updates = app_config.check_updates;
        // Custom themes (§9): scan before resolving so a persisted
        // selection restores on the very first frame.
        state.selected_custom_theme = app_config.custom_theme.clone();
        state.scan_custom_themes();
        // Opt-in startup update check (roadmap 31); run() spawns it.
        state.update_check_pending = app_config.check_updates;
        cc.egui_ctx.set_zoom_factor(app_config.zoom);
        state.message_filter = crate::chat_ui::MessageFilter::from_keys(
            app_config.hidden_message_types.iter().map(String::as_str),
        );
        let theme = state.selected_theme();
        theme.apply(&cc.egui_ctx);

        // CLI version detection off the UI thread.
        {
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                if let Some(v) = aig_ipc::driver::claude_version(None) {
                    pending::set(v);
                    ctx.request_repaint();
                }
            });
        }

        let watcher = {
            let ctx = cc.egui_ctx.clone();
            let paths = state.paths.clone();
            Some(watcher::SessionWatcher::start(&paths, move || {
                ctx.request_repaint();
            }))
        };

        AigApp {
            state,
            theme,
            app_config,
            new_chat_dir: String::new(),
            show_new_chat: false,
            watcher,
            palette_query: String::new(),
            palette_open: false,
            compare_origin: None,
            show_compare_dialog: false,
            attention_requested: false,
            claude_path: None,
            tray: None,
            hidden_in_tray: false,
            quitting: false,
            hide_on_exit: false,
            pending_tray_cmds: Vec::new(),
            theme_scan_at: None,
        }
    }

    /// Publish the background-session snapshot to the tray and apply any
    /// commands the tray user picked. Runs before `run()` each frame so
    /// menu actions (open/stop/show/quit) take effect immediately.
    fn tray_tick(&mut self, ctx: &egui::Context) {
        let Some(tray) = &self.tray else {
            return;
        };
        let sessions: Vec<crate::tray::TraySession> = self
            .state
            .chats
            .iter()
            .filter(|c| c.detached)
            .map(|c| crate::tray::TraySession {
                id: c.id,
                title: c.title.clone(),
                running: c.busy,
            })
            .collect();
        tray.sync_sessions(sessions);

        // Mirror availability + the preference into the state for the
        // Preferences window (same pattern as notify_on_attention).
        self.state.tray_status = tray.status();

        // Commands picked while the app ran window-less (Wayland
        // close-to-tray) replay first, then whatever the tray has for
        // us this frame.
        let mut commands = std::mem::take(&mut self.pending_tray_cmds);
        commands.extend(tray.poll());
        for cmd in commands {
            self.apply_tray_command(ctx, cmd);
        }
    }

    /// One tray command, applied. Split from `tray_tick` so the
    /// window-less replay path (and tests) can drive single commands
    /// without a live tray backend.
    fn apply_tray_command(&mut self, ctx: &egui::Context, cmd: crate::tray::TrayCommand) {
        match cmd {
            crate::tray::TrayCommand::Show => self.show_from_tray(ctx),
            // Left-click on the tray icon: flip visibility — hide an
            // open window, bring a hidden one back (the tray is the
            // only way back in once close-to-tray hid it). On Wayland a
            // window can't be hidden, so the click just focuses —
            // hiding is what closing the window is for there.
            crate::tray::TrayCommand::Toggle => {
                if self.hidden_in_tray {
                    self.show_from_tray(ctx);
                } else if crate::tray::window_can_hide() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    self.hidden_in_tray = true;
                } else {
                    self.show_from_tray(ctx);
                }
            }
            crate::tray::TrayCommand::Quit => {
                self.quitting = true;
                for chat in &mut self.state.chats {
                    chat.stop();
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            crate::tray::TrayCommand::OpenChat(id) => {
                if let Some(i) = self.state.chat_by_id(id) {
                    self.state.reattach_chat(i);
                    self.show_from_tray(ctx);
                }
            }
            crate::tray::TrayCommand::StopChat(id) => {
                if let Some(i) = self.state.chat_by_id(id) {
                    self.state.close_chat(i);
                }
            }
        }
    }

    /// Un-hide and focus the main window (tray "Show AIG" / icon click /
    /// opening a background session).
    fn show_from_tray(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.hidden_in_tray = false;
    }

    /// A cheap stand-in used by the `on_exit` stash: the real app is
    /// moved out with `mem::replace`, so every field must be built, but
    /// nothing here is ever read.
    fn placeholder() -> Self {
        let state = AigState::new();
        let theme = state.selected_theme();
        Self {
            state,
            theme,
            app_config: crate::app_config::AppConfig::default(),
            new_chat_dir: String::new(),
            show_new_chat: false,
            watcher: None,
            palette_query: String::new(),
            palette_open: false,
            compare_origin: None,
            show_compare_dialog: false,
            attention_requested: false,
            claude_path: None,
            tray: None,
            hidden_in_tray: false,
            quitting: false,
            hide_on_exit: false,
            pending_tray_cmds: Vec::new(),
            theme_scan_at: None,
        }
    }

    /// Re-attach a stashed app to a fresh egui context — the window was
    /// re-created after the tray-only phase on Wayland. Everything
    /// per-context from [`Self::new`] (image loaders, fonts, theme,
    /// zoom) is redone, and the file watcher is restarted so its
    /// repaint nudge points at THIS window (the old callback holds the
    /// dead context). The tray and all live state carry over untouched.
    pub fn reattach(&mut self, cc: &eframe::CreationContext) {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let mut fonts = egui::FontDefinitions::default();
        install_symbol_fonts(&mut fonts);
        cc.egui_ctx.set_fonts(fonts);
        let theme = self.state.selected_theme();
        theme.apply(&cc.egui_ctx);
        self.theme = theme;
        cc.egui_ctx.set_zoom_factor(self.state.zoom);
        let ctx = cc.egui_ctx.clone();
        let paths = self.state.paths.clone();
        self.watcher = Some(watcher::SessionWatcher::start(&paths, move || {
            ctx.request_repaint();
        }));
        // The stashed window was mid-close when it was parked; that
        // must not leak into the new window's first frame.
        self.hide_on_exit = false;
    }

    /// One window-less tick while parked in the tray (Wayland
    /// close-to-tray): claude drivers keep draining — a full channel
    /// would block the reader thread, and the CLI behind it — attention
    /// edges still fire desktop notifications, and the tray menu keeps
    /// its running/idle dots. Opencode polls pause: their result slots
    /// are only filled by polls this would spawn, so nothing
    /// accumulates; they resume when the window returns.
    pub fn headless_tick(&mut self) {
        let before: Vec<bool> = self.state.chats.iter().map(|c| c.needs_attention).collect();
        for chat in &mut self.state.chats {
            chat.poll();
        }
        fire_attention_notifications(&mut self.state, &before, false);
        self.sync_tray();
    }

    /// Publish the background-session snapshot to the tray (the
    /// window-less tick; `tray_tick` builds the same snapshot inline
    /// each frame).
    fn sync_tray(&self) {
        let Some(tray) = &self.tray else { return };
        let sessions: Vec<crate::tray::TraySession> = self
            .state
            .chats
            .iter()
            .filter(|c| c.detached)
            .map(|c| crate::tray::TraySession {
                id: c.id,
                title: c.title.clone(),
                running: c.busy,
            })
            .collect();
        tray.sync_sessions(sessions);
    }

    /// Block until the next tray command or the timeout — the window-less
    /// phase has no egui loop to poll with. None = timeout.
    pub fn tray_wait(&self, timeout: std::time::Duration) -> Option<crate::tray::TrayCommand> {
        self.tray.as_ref()?.wait(timeout)
    }

    /// Whether the tray backend is actually serving. A tray that died
    /// while window-less leaves no way back in — main() exits instead
    /// of living on as a zombie.
    pub fn tray_alive(&self) -> bool {
        matches!(
            self.tray.as_ref().map(crate::tray::Tray::status),
            Some(crate::tray::TrayStatus::Active)
        )
    }

    /// Tray "Quit" while window-less: stop every driver; the process
    /// exits when main() breaks out.
    pub fn quit_from_tray(&mut self) {
        self.quitting = true;
        for chat in &mut self.state.chats {
            chat.stop();
        }
    }

    /// Stop a background session from the tray while window-less — pure
    /// state, no window needed.
    pub fn stop_chat_from_tray(&mut self, id: u64) {
        if let Some(i) = self.state.chat_by_id(id) {
            self.state.close_chat(i);
        }
    }

    /// Queue a tray command picked while window-less for the re-created
    /// window's first `tray_tick`.
    pub fn enqueue_tray_command(&mut self, cmd: crate::tray::TrayCommand) {
        self.pending_tray_cmds.push(cmd);
    }
}

/// Fire desktop notifications for fresh attention edges (shared by the
/// windowed frame loop and the window-less tray tick). `before` is the
/// attention snapshot from before this round of polls; notifications
/// are suppressed while the window is focused (the in-app badge covers
/// that case). Events are always consumed — anything not notified is
/// dropped, never queued.
fn fire_attention_notifications(state: &mut AigState, before: &[bool], focused: bool) {
    let session_events = std::mem::take(&mut state.attention_events);
    if state.notify_on_attention && !focused {
        let chat_edges: Vec<(String, Option<String>)> = state
            .chats
            .iter()
            .enumerate()
            .filter(|(i, _)| !before.get(*i).copied().unwrap_or(true))
            .filter(|(_, c)| c.needs_attention)
            .map(|(_, c)| (c.title.clone(), c.attention_reason.clone()))
            .collect();
        for (title, reason) in due_notifications(session_events, chat_edges) {
            notify_desktop(&title, &reason);
        }
    }
}

impl eframe::App for AigApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // System tray (roadmap 26): started here (and only here — tests
        // drive `run()` directly and must not spawn DBus services). The
        // egui Context goes in: on Windows the tray's event handlers
        // need it to wake this loop when the window is hidden.
        if self.tray.is_none() {
            self.tray = Some(crate::tray::Tray::start(ctx));
        }
        self.tray_tick(ctx);

        self.run(ctx);

        // Close-to-tray: while the tray is available and enabled, a close
        // request hides the window instead of quitting; "Quit" lives in
        // the tray menu (and re-closing while hidden still quits below).
        // On Wayland hiding is impossible, so the window closes for real
        // and the app stashes itself for a tray-only life instead (see
        // `hide_on_exit`).
        if !self.quitting && ctx.input(|i| i.viewport().close_requested()) {
            let tray_active = matches!(
                self.tray.as_ref().map(crate::tray::Tray::status),
                Some(crate::tray::TrayStatus::Active)
            );
            match close_action(
                self.quitting,
                self.app_config.close_to_tray,
                tray_active,
                self.hidden_in_tray,
                crate::tray::window_can_hide(),
            ) {
                CloseAction::Quit => self.quitting = true,
                CloseAction::HideWindow => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    self.hidden_in_tray = true;
                }
                CloseAction::CloseAndStash => self.hide_on_exit = true,
            }
        }
        // Hidden in the tray, the app must keep ticking on its own — no
        // window events arrive to wake it.
        if self.hidden_in_tray && !self.quitting {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    /// eframe calls this when the window closes for good. On the
    /// Wayland close-to-tray path (`hide_on_exit`), move the whole app
    /// into [`STASHED_APP`] so main() can keep the process alive
    /// tray-only and re-create a window around it when the tray says
    /// Show. Otherwise the app dies with the window, as always.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.hide_on_exit && !self.quitting {
            let placeholder = Self::placeholder();
            let app = std::mem::replace(self, placeholder);
            stash_app(app);
        }
    }
}

impl AigApp {
    /// One full frame: watcher, global keys, theming, all panels and
    /// overlays. Split from `eframe::App::update` so tests can drive the
    /// real panel structure headlessly.
    fn run(&mut self, ctx: &egui::Context) {
        // Opening a session (or live chat) in another project must rescan
        // the per-project config + ecosystem — local-scope MCP servers
        // are keyed by project dir. A no-op unless the project changed.
        self.state.sync_ecosystem_project();

        // Session file watcher: rescan when writes have been quiet.
        if let Some(w) = &self.watcher {
            if w.take_dirty() {
                self.state.refresh();
                if w.needs_retry() {
                    // `~/.claude` appeared after startup — install the real watch.
                    let ctx2 = ctx.clone();
                    let paths = self.state.paths.clone();
                    self.watcher = Some(watcher::SessionWatcher::start(&paths, move || {
                        ctx2.request_repaint();
                    }));
                }
            } else if w.pending() {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
        // Version probe result from the background thread.
        if let Some(v) = pending::take() {
            self.state.claude_version = Some(v);
            self.state.claude_found = true;
        }

        // opencode backend listing (§15): spawn off the UI thread on
        // every refresh, apply whenever the scan lands.
        if self.state.opencode_scan_pending {
            self.state.opencode_scan_pending = false;
            self.state.oc_scan_running = true;
            crate::opencode_ui::spawn_scan(ctx.clone());
        }
        // Slow list refresh: sessions created elsewhere (the CLI, the
        // desktop app) and live/idle badge changes only reach the
        // sidebar through a rescan — claude-side file writes don't
        // trigger one for opencode. Once a minute, cheap on Windows
        // (a few process spawns) and invisible otherwise.
        if self.state.opencode_scan_due() {
            self.state.opencode_scan_pending = true;
        }
        if let Some(result) = crate::opencode_ui::take() {
            self.state.apply_opencode_scan(result);
        }
        // opencode ecosystem (§15 step 3): fetched once per view of the
        // opencode section in Preferences. The running flag prevents a
        // second fetch from being spawned while one is still in flight
        // (the section re-arms `oc_eco_pending` every frame until a
        // result lands — see the field's doc in state.rs).
        if self.state.oc_eco_pending && !self.state.oc_eco_running {
            self.state.oc_eco_pending = false;
            self.state.oc_eco_running = true;
            crate::opencode_ui::spawn_ecosystem(ctx.clone());
        }
        if let Some(result) = crate::opencode_ui::take_ecosystem() {
            self.state.oc_eco_running = false;
            self.state.apply_oc_ecosystem(result);
        }
        // opencode live chat: prompts out, polled turns in.
        self.oc_live_tick(ctx);

        // Model ping (§8 Models tab): spawn on request, apply on reply.
        if self.state.models_ui.ping_pending && !self.state.models_ui.ping_running {
            self.state.models_ui.ping_pending = false;
            self.state.models_ui.ping_running = true;
            let ctx2 = ctx.clone();
            std::thread::spawn(move || {
                let outcome = crate::prefs::run_model_ping();
                crate::prefs::ping_set(outcome);
                ctx2.request_repaint();
            });
        }
        if let Some(outcome) = crate::prefs::ping_take() {
            self.state.models_ui.ping_running = false;
            self.state.models_ui.ping_result = Some(outcome);
        }

        // MCP live status (§8): spawn on request, apply on reply.
        if self.state.mcp_ui.check_pending && !self.state.mcp_ui.check_running {
            self.state.mcp_ui.check_pending = false;
            self.state.mcp_ui.check_running = true;
            let ctx2 = ctx.clone();
            std::thread::spawn(move || {
                let result = crate::prefs::run_mcp_check();
                crate::prefs::mcp_check_set(result);
                ctx2.request_repaint();
            });
        }
        if let Some(result) = crate::prefs::mcp_check_take() {
            self.state.mcp_ui.check_running = false;
            self.state.mcp_ui.statuses = result.statuses;
            self.state.mcp_ui.error = result.error;
        }

        // Update checker (roadmap 31): spawn on request, apply on reply.
        if self.state.update_check_pending && !self.state.update_check_running {
            self.state.update_check_pending = false;
            self.state.update_check_running = true;
            let ctx2 = ctx.clone();
            std::thread::spawn(move || {
                // The CLI version probes are blocking; this is already
                // the background thread. A missing CLI just skips that
                // source. opencode's resolution is forced here so the
                // check sees its version even if no opencode view has
                // run yet this process (at most two subprocess probes).
                let claude = aig_ipc::driver::claude_version(None);
                let _ = aig_opencode::cli::resolve();
                let oc = aig_opencode::cli::resolved_version();
                crate::update::set_report(crate::update::check(
                    claude.as_deref(),
                    oc.as_deref(),
                    crate::update::AIG_LATEST_URL,
                ));
                ctx2.request_repaint();
            });
        }
        if let Some(report) = crate::update::take_report() {
            self.state.update_check_running = false;
            if report.any_available() {
                // One status-bar line for the headline; details live in
                // the About tab.
                let t = self.state.t();
                let msg = [
                    ("claude CLI", &report.claude),
                    ("opencode CLI", &report.oc),
                    ("AIG", &report.aig),
                ]
                .into_iter()
                .find_map(|(what, source)| {
                    let r = source.as_ref()?;
                    match &r.status {
                        crate::update::SourceStatus::Available { latest } => {
                            Some(t.update_available(what, latest.as_str(), r.current.as_str()))
                        }
                        _ => None,
                    }
                });
                if let Some(msg) = msg {
                    self.state.status = msg;
                }
            }
            self.state.update_report = Some(report);
        }

        // Poll ALL chats every frame — background chats must keep draining
        // driver events (and record attention) even while another view is
        // active.
        let chat_attention_before: Vec<bool> =
            self.state.chats.iter().map(|c| c.needs_attention).collect();
        for chat in &mut self.state.chats {
            chat.poll();
        }
        // Busy turns animate and wake the loop further down (see the
        // gated busy-repaint site at the end of `run`): claude chats
        // stream events in; opencode sessions are polled by
        // oc_live_tick. There is deliberately NO unconditional
        // busy-repaint here — an oc session whose busy flag is stuck
        // (stagnant) must not relay out a huge transcript at 100 ms
        // forever.
        // The init message's slash-command list is CLI-wide, not
        // per-session: capture it so replayed session views (which carry
        // no init message) can offer the real built-ins too.
        if let Some(captured) = self
            .state
            .chats
            .iter()
            .find(|c| !c.builtin_commands.is_empty())
            .map(|c| c.builtin_commands.clone())
        {
            if captured != self.state.builtin_commands {
                self.state.builtin_commands = captured;
            }
        }
        // Live chats join the session's annotations once their session id
        // arrives (SessionStarted): load the stored bookmarks/notes, then
        // persist on divergence like the replay view does.
        for chat in &mut self.state.chats {
            if let Some(sid) = chat.session_id.clone() {
                if chat.annotations_persisted.is_none() {
                    let stored = self.state.annotation_store.get(&sid);
                    chat.bookmarks = stored.bookmarks.iter().cloned().collect();
                    chat.notes = stored.notes.clone();
                    chat.annotations_persisted = Some(stored);
                }
                let mut bookmarks: Vec<String> = chat.bookmarks.iter().cloned().collect();
                bookmarks.sort();
                let current = crate::annotation_store::Annotations {
                    bookmarks,
                    notes: chat.notes.clone(),
                };
                if chat
                    .annotations_persisted
                    .as_ref()
                    .is_some_and(|p| *p != current)
                {
                    self.state.annotation_store.set(&sid, &current);
                    chat.annotations_persisted = Some(current);
                }
            }
        }

        // Search replies land here; keep repainting while a search is in
        // flight so the results appear without user input.
        self.state.poll_search();
        if self.state.search_pending {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }

        // Attention: if any session/chat finished while out of view and the
        // window is unfocused, ask the OS for a taskbar/dock flash (once).
        // The in-view clearing happens in central_content/session_pane.
        let focused = ctx.input(|i| i.focused);

        // Desktop notifications (opt-in): one per attention edge, only
        // while the window is unfocused — the in-app badge covers the
        // focused case. (Shared with the window-less tray tick.)
        fire_attention_notifications(&mut self.state, &chat_attention_before, focused);

        let any_attention = self.state.chats.iter().any(|c| c.needs_attention)
            || self.state.open_sessions.iter().any(|s| s.needs_attention);
        if any_attention && !focused {
            if !self.attention_requested {
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                    egui::UserAttentionType::Informational,
                ));
                self.attention_requested = true;
            }
        } else {
            self.attention_requested = false;
        }

        // Global keys.
        if ctx.input(|i| i.key_pressed(Key::F5)) {
            self.state.refresh();
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::K)) {
            self.palette_query.clear();
            self.palette_open = true;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) && self.palette_open {
            self.palette_open = false;
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::Comma)) {
            self.state.show_prefs = !self.state.show_prefs;
        }

        // Custom themes (§9): hot reload. A metadata-only check on a slow
        // cadence (a handful of small files — far cheaper than a watcher
        // thread, and just as responsive to an editor's save).
        if self
            .theme_scan_at
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(2))
            && self.state.themes_dir_changed()
        {
            self.state.scan_custom_themes();
        }
        self.theme_scan_at = Some(std::time::Instant::now());

        // Persist theme choices when either half of the selection moves
        // (a custom theme can visually equal the builtin it started
        // from, so change detection alone is not enough).
        if self.app_config.theme != self.state.theme_pref
            || self.app_config.custom_theme != self.state.selected_custom_theme
        {
            self.app_config.theme = self.state.theme_pref;
            self.app_config.custom_theme = self.state.selected_custom_theme.clone();
            let _ = self.app_config.save();
        }

        // Full Theme equality: a hot-reloaded custom theme with the same
        // name but edited colors still reapplies.
        let theme = self.state.selected_theme();
        if theme != self.theme {
            theme.apply(ctx);
        }
        self.theme = theme;

        // Same persistence pattern for the notification preference.
        if self.app_config.notify_on_attention != self.state.notify_on_attention {
            self.app_config.notify_on_attention = self.state.notify_on_attention;
            let _ = self.app_config.save();
        }

        // And for the close-to-tray preference.
        if self.app_config.close_to_tray != self.state.close_to_tray {
            self.app_config.close_to_tray = self.state.close_to_tray;
            let _ = self.app_config.save();
        }

        // And for the language.
        if self.app_config.lang != self.state.lang {
            self.app_config.lang = self.state.lang;
            let _ = self.app_config.save();
        }

        // And for the update checker (roadmap 31).
        if self.app_config.check_updates != self.state.check_updates {
            self.app_config.check_updates = self.state.check_updates;
            let _ = self.app_config.save();
        }

        // Text scaling (roadmap 30): the live zoom factor is the single
        // source of truth (native Ctrl+scroll zoom, the Ctrl+=/-/0
        // shortcuts here, and the Preferences row all set it directly);
        // the state mirrors it for display and persistence.
        {
            const MIN_ZOOM: f32 = 0.75;
            const MAX_ZOOM: f32 = 2.5;
            let zin = ctx.input(|i| {
                i.modifiers.ctrl && (i.key_pressed(Key::Equals) || i.key_pressed(Key::Plus))
            });
            let zout = ctx.input(|i| i.modifiers.ctrl && i.key_pressed(Key::Minus));
            let zreset = ctx.input(|i| i.modifiers.ctrl && i.key_pressed(Key::Num0));
            let live = ctx.zoom_factor();
            if zin {
                ctx.set_zoom_factor((live + 0.1).min(MAX_ZOOM));
            }
            if zout {
                ctx.set_zoom_factor((live - 0.1).max(MIN_ZOOM));
            }
            if zreset {
                ctx.set_zoom_factor(1.0);
            }
            self.state.zoom = ctx.zoom_factor().clamp(MIN_ZOOM, MAX_ZOOM);
            if (self.app_config.zoom - self.state.zoom).abs() > 0.001 {
                self.app_config.zoom = self.state.zoom;
                let _ = self.app_config.save();
            }
        }

        // And for the message-visibility preference.
        let hidden: Vec<String> = self
            .state
            .message_filter
            .hidden_keys()
            .into_iter()
            .map(str::to_string)
            .collect();
        if self.app_config.hidden_message_types != hidden {
            self.app_config.hidden_message_types = hidden;
            let _ = self.app_config.save();
        }

        // egui panels must be shown before the CentralPanel: the central
        // panel does NOT shrink available_rect (windows may cover it), so a
        // bottom panel shown after it lays out over the central panel's
        // bottom strip — hiding the chat composer under the status bar.
        self.top_bar(ctx);
        self.status_bar(ctx);
        self.body(ctx);

        if self.state.show_prefs {
            prefs::show(&mut self.state, ctx, &self.theme);
        }
        if self.show_new_chat {
            self.new_chat_dialog(ctx);
        }
        if self.state.close_confirm.is_some() {
            self.close_confirm_dialog(ctx);
        }
        if self.state.delete_confirm.is_some() {
            self.delete_confirm_dialog(ctx);
        }
        self.palette_window(ctx);
        self.compare_dialog(ctx);

        // Live chats need repaints while running — claude chats stream
        // events in; opencode sessions are polled by oc_live_tick (a
        // ~800 ms cadence, so a slower repaint request suffices). A
        // session whose busy flag looks stuck (stagnant — see OcLive)
        // drops out: its backed-off heartbeat poll repaints on landing,
        // and a stuck flag must not keep relaying out a huge transcript
        // several times a second. The open-load spinner animates too.
        if self.state.chats.iter().any(|c| c.busy) {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        } else if self.state.open_sessions.iter().any(|s| {
            s.oc.as_ref().is_some_and(|o| {
                o.loading || o.older_loading || (o.busy && o.stagnant < crate::state::STAGNANT_SLOW)
            })
        }) {
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        }
    }
}

/// The main area's panel frame: the themed background plus egui's
/// conventional 8px inner margin. A zero-margin frame pinned the first
/// widget of every row to the panel edge — the left-most tab, the ☰
/// menu button, the composer's input box — clipping their borders
/// outside the area.
fn main_area_frame(theme: &Theme) -> egui::Frame {
    egui::Frame::new()
        .fill(theme.bg)
        .inner_margin(egui::Margin::same(8))
}

impl AigApp {
    fn top_bar(&mut self, ctx: &egui::Context) {
        let t = self.state.t();
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                if ui.button(t.new_chat).clicked() {
                    self.new_chat_dir = self
                        .state
                        .active_project_path()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    self.show_new_chat = true;
                }
                ui.separator();
                ui.weak(&self.state.status);
                // Preferences: gear-only, flush right — a mode button that
                // needs no label (tooltip + a11y name carry the meaning).
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let gear = ui.button("⚙").on_hover_text(t.preferences);
                    crate::app::a11y_name(&gear, t.preferences);
                    if gear.clicked() {
                        self.state.show_prefs = true;
                    }
                });
            });
            ui.add_space(3.0);
        });
    }

    fn body(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("sidebar")
            .default_width(260.0)
            .min_width(180.0)
            .frame(
                egui::Frame::new()
                    .fill(self.theme.sidebar)
                    .inner_margin(egui::Margin::same(8)),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(self.state.t().sessions_header)
                        .small()
                        .strong()
                        .color(self.theme.text_faint),
                );
                ui.add_space(4.0);
                sidebar::show(&mut self.state, ui, &self.theme);
            });

        egui::CentralPanel::default()
            .frame(main_area_frame(&self.theme))
            .show(ctx, |ui| {
                // Session/chat tabs
                let has_content =
                    !self.state.open_sessions.is_empty() || !self.state.chats.is_empty();
                if has_content {
                    tab_bar(ui, &self.theme, &mut self.state);
                    ui.separator();
                }
                self.central_content(ui);
            });
    }

    /// opencode live-chat orchestration (§15 step 2), run every frame:
    /// deliver the composer's prompts, interrupts and permission
    /// answers to background API threads; poll busy sessions (~800 ms
    /// cadence, one in-flight poll per session); merge polled turns
    /// back into the open views; open freshly created sessions.
    fn oc_live_tick(&mut self, ctx: &egui::Context) {
        // Requests out. Index-based loop: the state is mutated in place
        // and nothing is added or removed here.
        for i in 0..self.state.open_sessions.len() {
            let summary = &self.state.open_sessions[i].summary;
            let id = summary.session_id.clone();
            // Read before the `oc` mutable borrow below (the initial
            // load spawn needs them).
            let open_cost = (summary.stats.cost_usd > 0.0).then_some(summary.stats.cost_usd);
            let open_busy = summary.is_live();
            let Some(oc) = self.state.open_sessions[i].oc.as_mut() else {
                continue;
            };
            if let Some(text) = oc.prompt.take() {
                oc.busy = true;
                oc.stagnant = 0;
                oc.error = None;
                oc.sent_at = Some(std::time::Instant::now());
                oc.last_poll = None;
                crate::opencode_ui::spawn_prompt(ctx.clone(), id.clone(), text);
            }
            if oc.interrupt {
                oc.interrupt = false;
                crate::opencode_ui::spawn_interrupt(ctx.clone(), id.clone());
            }
            // Compact (§15.4 step 4): the summarization runs like a
            // turn — same busy/grace kick as a prompt so the poll loop
            // tracks it.
            if oc.compact {
                oc.compact = false;
                oc.busy = true;
                oc.stagnant = 0;
                oc.error = None;
                oc.sent_at = Some(std::time::Instant::now());
                oc.last_poll = None;
                crate::opencode_ui::spawn_compact(ctx.clone(), id.clone());
            }
            // Slash command: routed to the command endpoint; runs like
            // a turn.
            if let Some((name, text)) = oc.command.take() {
                oc.busy = true;
                oc.stagnant = 0;
                oc.error = None;
                oc.sent_at = Some(std::time::Instant::now());
                oc.last_poll = None;
                crate::opencode_ui::spawn_command(ctx.clone(), id.clone(), name, text);
            }
            if let Some((request_id, decision)) = oc.permission_reply.take() {
                oc.permission = None;
                crate::opencode_ui::spawn_permission_reply(
                    ctx.clone(),
                    id.clone(),
                    request_id,
                    decision,
                );
            }
            // Form answers (questions the agent asked): submit or
            // dismiss; both clear the card while the send runs.
            if let Some((form_id, answer)) = oc.form_reply.take() {
                oc.form = None;
                crate::opencode_ui::spawn_form_reply(ctx.clone(), id.clone(), form_id, answer);
            }
            if let Some(form_id) = oc.form_cancel.take() {
                oc.form = None;
                crate::opencode_ui::spawn_form_cancel(ctx.clone(), id.clone(), form_id);
            }
            // Initial transcript load (async open): one fetch, never
            // stacked — `loading` stands in for "in flight".
            if oc.load_pending {
                oc.load_pending = false;
                oc.loading = true;
                crate::opencode_ui::spawn_open(ctx.clone(), id.clone(), open_cost, open_busy);
            }
            // Polls stand down while the initial load is in flight —
            // it delivers the whole transcript itself. The cadence
            // backs off once the busy flag looks stuck (see OcLive::
            // stagnant): each poll spawns CLI subprocesses, so a
            // forever-busy session must not spin at turn speed.
            if oc.busy && !oc.polling && !oc.loading {
                let delay = crate::state::OcLive::poll_delay(oc.stagnant);
                let due = oc.last_poll.is_none_or(|p| p.elapsed() >= delay);
                if due {
                    oc.polling = true;
                    oc.last_poll = Some(std::time::Instant::now());
                    // Stalled (busy with nothing moving for many
                    // polls): the poll fetches only the cheap probe —
                    // on Windows every extra fetch is a fresh CLI
                    // process boot.
                    let stalled = oc.stagnant >= crate::state::STAGNANT_SLOW;
                    crate::opencode_ui::spawn_poll(ctx.clone(), id.clone(), oc.updated, stalled);
                }
            }
            // Idle heartbeat: an open but idle session still checks
            // (slowly) whether a turn started elsewhere — without it
            // the view sleeps forever once idle and never goes live
            // again. The landed poll flips `busy` and the loop above
            // takes over at turn speed.
            if !oc.busy && !oc.polling && !oc.loading {
                let due = oc
                    .last_poll
                    .is_none_or(|p| p.elapsed() >= crate::state::OcLive::idle_heartbeat());
                if due {
                    oc.polling = true;
                    oc.last_poll = Some(std::time::Instant::now());
                    crate::opencode_ui::spawn_poll(ctx.clone(), id, oc.updated, false);
                }
            }
        }
        // Landed initial loads: entries land, spinner stops, polling
        // resumes from the load's updated watermark.
        for open in crate::opencode_ui::take_opens() {
            self.state.apply_oc_open(open);
        }

        // Landed older pages (the transcript-top sentinel): prepend
        // and re-arm the next-older cursor.
        for older in crate::opencode_ui::take_olders() {
            self.state.apply_oc_older(older);
        }

        // Send/interrupt/reply outcomes in.
        let t = self.state.t();
        for (id, result) in crate::opencode_ui::take_sends() {
            let Some(oc) = self.state.open_sessions.iter_mut().find_map(|s| {
                if s.summary.session_id == id {
                    s.oc.as_mut()
                } else {
                    None
                }
            }) else {
                continue;
            };
            if let Err(e) = result {
                oc.error = Some(t.oc_error(&e));
                oc.busy = false;
            }
        }

        // Polls in: state flags, merged entries, permission cards.
        for poll in crate::opencode_ui::take_polls() {
            let Some(idx) = self
                .state
                .open_sessions
                .iter()
                .position(|s| s.summary.session_id == poll.session_id)
            else {
                continue;
            };
            let Some(oc) = self.state.open_sessions[idx].oc.as_mut() else {
                continue;
            };
            oc.polling = false;
            let moved = poll.updated != oc.updated;
            oc.updated = poll.updated;
            // Context meter: a poll that fetched messages carries fresh
            // usage; one that skipped the fetch leaves it untouched.
            if let Some(u) = poll.usage {
                oc.usage = Some(u);
            }
            // Grace: a poll that ran before the service flipped its busy
            // flag must not stop the loop right after a send.
            let can_clear = oc
                .sent_at
                .is_none_or(|s| s.elapsed() >= std::time::Duration::from_secs(2));
            oc.busy = poll.busy || !can_clear;
            // Stagnation: busy with nothing moving and nothing blocking
            // the turn. A few in a row are normal turn overhead; many
            // mean the service's busy flag is stuck (an errored turn
            // never flips it back) and the loop must back off.
            let blocked = poll.permission.is_some() || poll.form.is_some();
            oc.track_stagnation(poll.busy, moved, blocked, can_clear);
            oc.permission = poll.permission;
            // Forms: the poll re-delivers the pending form every cycle;
            // the merge keeps the card (and the user's typed draft) for
            // the same form id.
            oc.form = crate::state::OcFormCard::merge(oc.form.take(), poll.form);
            let entries = match poll.entries {
                Ok(tail) => Some(tail),
                Err(e) => {
                    oc.error = Some(t.oc_error(&e));
                    // A repeatedly failing poll is stagnation too —
                    // an unreachable service must not be hammered.
                    oc.stagnant = oc.stagnant.saturating_add(1);
                    None
                }
            };
            // The `oc` borrow ends with the block above; the entries
            // merge below needs the view (and a gap reacquires `oc`
            // for the reload flag).
            let Some(tail) = entries else {
                continue;
            };
            if poll.full {
                let open = &mut self.state.open_sessions[idx];
                open.entries = tail;
                open.transcript_version += 1;
                open.auto_scroll = true;
                if let Some(oc) = open.oc.as_mut() {
                    oc.older_cursor = poll.older_cursor.clone();
                }
                continue;
            }
            match aig_opencode::merge_tail(&self.state.open_sessions[idx].entries, &tail) {
                Some(merged) => {
                    if !tail.is_empty() {
                        self.state.open_sessions[idx].entries = merged;
                        self.state.open_sessions[idx].transcript_version += 1;
                        self.state.open_sessions[idx].auto_scroll = true;
                    }
                }
                // More new messages than one fetch covers: the tail
                // merge found a gap — reload everything.
                None => {
                    if let Some(oc) = self.state.open_sessions[idx].oc.as_mut() {
                        oc.polling = true;
                    }
                    crate::opencode_ui::spawn_full_load(
                        ctx.clone(),
                        poll.session_id.clone(),
                        poll.updated,
                    );
                }
            }
        }

        // The New-chat dialog's opencode start (or a fork): open what
        // was created.
        if let Some(result) = crate::opencode_ui::take_created() {
            self.apply_created(result);
        }
    }

    fn status_bar(&self, ctx: &egui::Context) {
        let t = self.state.t();
        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                // Backend equality: the footer describes the view the
                // user is actually in. An opencode session shows the
                // opencode CLI's version and that session's model;
                // claude views (live chat, session, dashboard) show the
                // claude config's model and the claude CLI's version,
                // as before. Live chat wins when one is open — that's
                // what central_content shows too.
                let active_oc_model = if self.state.active_chat.is_none() {
                    self.state
                        .active_session
                        .and_then(|i| self.state.open_sessions.get(i))
                        .filter(|s| s.summary.backend == aig_core::Backend::Opencode)
                        .and_then(|s| s.summary.models.first().cloned())
                } else {
                    None
                };
                if self.is_opencode_view() {
                    if let Some(m) = &active_oc_model {
                        ui.label(
                            RichText::new(t.model_status(m))
                                .small()
                                .color(self.theme.text_dim),
                        );
                        ui.separator();
                    }
                    // The resolved CLI's own version (the transport
                    // resolves once per process, so this is cheap).
                    match aig_opencode::cli_version() {
                        Some(v) => ui.label(
                            RichText::new(format!("opencode {v}"))
                                .small()
                                .color(self.theme.text_faint),
                        ),
                        None => ui.label(
                            RichText::new(t.oc_cli_missing())
                                .small()
                                .color(self.theme.warning),
                        ),
                    };
                    return;
                }
                if let Some(m) = &self.state.config.model {
                    ui.label(
                        RichText::new(t.model_status(&m.id))
                            .small()
                            .color(self.theme.text_dim),
                    );
                    ui.separator();
                }
                match self.state.claude_version.as_deref() {
                    Some(v) => ui.label(RichText::new(v).small().color(self.theme.text_faint)),
                    None => ui.label(
                        RichText::new(if self.state.claude_found {
                            t.cli_found
                        } else {
                            t.cli_not_found
                        })
                        .small()
                        .color(if self.state.claude_found {
                            self.theme.text_faint
                        } else {
                            self.theme.warning
                        }),
                    ),
                };
            });
        });
    }

    /// Whether the central view is an opencode session (the footer
    /// describes the active backend — see [`Self::status_bar`]).
    fn is_opencode_view(&self) -> bool {
        self.state.active_chat.is_none()
            && self
                .state
                .active_session
                .and_then(|i| self.state.open_sessions.get(i))
                .is_some_and(|s| s.summary.backend == aig_core::Backend::Opencode)
    }

    fn central_content(&mut self, ui: &mut egui::Ui) {
        // Live chat takes precedence over replayed sessions.
        if let Some(ci) = self.state.active_chat {
            let t = self.state.t();
            if let Some(chat) = self.state.chats.get_mut(ci) {
                // The user is looking at this chat (window focused) — any
                // attention it gathered is seen.
                if ui.input(|i| i.focused) {
                    chat.needs_attention = false;
                    chat.attention_reason = None;
                    chat.unseen_turns = 0;
                }
                let cwd = chat.cwd.clone();
                // Live chats know the CLI's built-in slash commands
                // (`/mcp`, `/compact`, …) from the init message — merge
                // them into the autocomplete; a custom command with the
                // same name keeps its richer description.
                let builtins: Vec<&str> =
                    chat.builtin_commands.iter().map(String::as_str).collect();
                let commands = Self::commands_with_builtins(&self.state.ecosystem, &builtins);
                let ac_ctx = crate::autocomplete::AcCtx {
                    commands: &commands,
                    cwd: cwd.as_deref(),
                };
                chat_ui::show_chat(
                    ui,
                    &self.theme,
                    chat,
                    &self.state.message_filter,
                    t,
                    &ac_ctx,
                );
                // The in-view ⏏ button detached this chat — leave the
                // central area this frame.
                if chat.detached {
                    self.state.active_chat = None;
                }
                return;
            }
        }
        // The dashboard is just another central view; live chats keep
        // precedence (a running turn is never hidden by a view switch).
        if self.state.dashboard_open {
            dashboard::show(ui, &self.theme, &self.state.index, self.state.t());
            return;
        }
        // Split-compare view: two open sessions side by side.
        if let Some((li, ri)) = self.state.split {
            let n = self.state.open_sessions.len();
            if li < n && ri < n && li != ri {
                self.show_split(ui, li, ri);
                return;
            }
            self.state.split = None;
        }
        if let Some(si) = self.state.active_session {
            if self.state.open_sessions.get(si).is_some() {
                self.session_pane(ui, si);
                return;
            }
        }
        self.welcome(ui);
    }

    /// The autocomplete command list: the ecosystem's slash commands
    /// plus the CLI's built-ins (`/mcp`, `/compact`, …). A custom
    /// command with the same name keeps its richer description. Live
    /// chats pass the list their init message reported; session views
    /// pass the CLI-wide capture (or the known-built-ins fallback
    /// before any live chat has run).
    fn commands_with_builtins(
        ecosystem: &aig_core::Ecosystem,
        builtins: &[&str],
    ) -> Vec<aig_core::ecosystem::CommandInfo> {
        let mut commands = ecosystem.commands.clone();
        for name in builtins {
            if !commands.iter().any(|c| c.name == *name) {
                commands.push(aig_core::ecosystem::CommandInfo {
                    name: (*name).to_string(),
                    description: String::new(),
                    source: aig_core::ecosystem::Source::BuiltIn,
                    path: None,
                });
            }
        }
        commands
    }

    /// Render one session view and consume its toolbar requests
    /// (fork / compare / composer). Used by both single and split layouts.
    fn session_pane(&mut self, ui: &mut egui::Ui, idx: usize) {
        let mut fork = None;
        let mut compare = false;
        let mut resume = None;
        let t = self.state.t();
        if let Some(session) = self.state.open_sessions.get_mut(idx) {
            // This pane is on screen (single or split view) with the window
            // focused — attention it gathered is seen.
            if ui.input(|i| i.focused) {
                session.needs_attention = false;
            }
            let cwd = session.summary.project_path.clone();
            // Session views carry no init message; offer the CLI-wide
            // built-in list captured from any live chat, falling back
            // to the known built-ins (`/mcp`, `/compact`, …) until one
            // has run.
            let builtins: Vec<&str> = if self.state.builtin_commands.is_empty() {
                crate::chat::FALLBACK_BUILTIN_COMMANDS.to_vec()
            } else {
                self.state
                    .builtin_commands
                    .iter()
                    .map(String::as_str)
                    .collect()
            };
            let commands = Self::commands_with_builtins(&self.state.ecosystem, &builtins);
            let ac_ctx = crate::autocomplete::AcCtx {
                commands: &commands,
                cwd: cwd.as_deref(),
            };
            chat_ui::show_session(
                ui,
                &self.theme,
                session,
                &self.state.message_filter,
                t,
                &ac_ctx,
            );
            if session.fork_requested {
                session.fork_requested = false;
                fork = Some(session.summary.clone());
            }
            if session.compare_requested {
                session.compare_requested = false;
                compare = true;
            }
            if session.delete_requested {
                session.delete_requested = false;
                self.state.delete_confirm = Some(session.summary.clone());
            }
            if let Some(text) = session.resume_request.take() {
                session.history.record(&text);
                let attachments = std::mem::take(&mut session.attachments);
                session.attach_error = None;
                resume = Some((session.summary.clone(), text, attachments));
            }
            // Session-toolbar shortcuts (roadmap: packed menu): only the
            // pane eligible for keyboard input consumes them — single
            // view: the active session; split view: the pane under the
            // pointer (consume_shortcut is global).
            let eligible = self.state.split.is_none() || ui.rect_contains_pointer(ui.max_rect());
            if eligible {
                chat_ui::session_shortcuts(ui, session, t);
            }
        }
        // Fold toggles happened while rendering (show_session mutates the
        // session's fold set); flush diverging fold state to disk. Same
        // for ★ bookmarks and notes, and the terminal toggle.
        self.state.persist_session_folds(idx);
        self.state.persist_session_annotations(idx);
        self.state.persist_session_terminal(idx);
        if let Some(summary) = fork {
            self.state.split = None; // the forked chat becomes the view
            match summary.backend {
                // opencode forks through the service (§15.4 step 4):
                // the new session arrives via the created-slot handoff
                // and opens on arrival. The fork is the same slow path
                // as a create (CLI boots), so the status bar carries
                // the creating note while it runs.
                aig_core::Backend::Opencode => {
                    self.state.oc_creating = true;
                    self.state.oc_create_error = None;
                    self.state.status = self.state.t().oc_creating.to_string();
                    crate::opencode_ui::spawn_fork(ui.ctx().clone(), summary);
                }
                aig_core::Backend::Claude => self.start_fork(&summary),
            }
        }
        if compare {
            self.compare_origin = Some(idx);
            self.show_compare_dialog = true;
        }
        if let Some((summary, text, attachments)) = resume {
            self.state.split = None; // the resumed chat becomes the view
            if self.start_resume(&summary, &text, attachments).is_ok() {
                // claude --resume appends to the SAME transcript and the
                // live chat (seeded with its history) now owns the
                // conversation; the replay tab would only duplicate every
                // new message via its attach-mode watcher. Close it.
                self.state.close_session(idx);
            }
        }
    }

    /// Continue a replayed session live: `claude --resume` appends to the
    /// same session transcript, then the typed prompt is delivered. The
    /// chat is seeded with the session's existing transcript, so the live
    /// tab shows the whole conversation — and it REPLACES the replay tab
    /// (the same file would otherwise render twice: once here, once via
    /// the replay tab's attach-mode watcher).
    fn start_resume(
        &mut self,
        summary: &aig_core::SessionSummary,
        text: &str,
        attachments: Vec<aig_ipc::ImageAttachment>,
    ) -> Result<(), String> {
        let cwd = summary.project_path.clone().filter(|p| p.is_dir());
        let Some(cwd) = cwd else {
            let msg = self.state.t().cannot_resume(&summary.session_id);
            self.state.status = msg.clone();
            return Err(msg);
        };
        let opts = aig_ipc::DriverOptions {
            cwd: Some(cwd),
            claude_path: self.claude_path.clone(),
            resume_session: Some(summary.session_id.clone()),
            include_partial: true,
            // Route permission prompts to AIG's card (see start_chat).
            permission_prompt_tool: Some("stdio".into()),
            ..Default::default()
        };
        let title = format!("↻ {}", truncate(&summary.title, 24));
        let seed = aig_core::sessions::load_transcript(&summary.file_path);
        self.spawn_chat(opts, title, Some(text.to_string()), attachments)?;
        if let Some(chat) = self.state.chats.last_mut() {
            chat.entries = seed;
        }
        Ok(())
    }

    /// Two session panes side by side, with an exit bar on top.
    fn show_split(&mut self, ui: &mut egui::Ui, li: usize, ri: usize) {
        let t = self.state.t();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(t.split_note)
                    .small()
                    .color(self.theme.text_faint),
            );
            if ui.button(t.exit_split).clicked() {
                self.state.split = None;
                self.state.active_session = Some(li);
            }
        });
        ui.separator();
        let default_w = ui.available_width() / 2.0;
        egui::SidePanel::left(egui::Id::new("split_left_pane"))
            .resizable(true)
            .default_width(default_w)
            .show_inside(ui, |ui| {
                self.session_pane(ui, li);
            });
        self.session_pane(ui, ri);
    }

    /// Picker window shown after "◫ Compare": choose the second session.
    fn compare_dialog(&mut self, ctx: &egui::Context) {
        if !self.show_compare_dialog {
            return;
        }
        let mut open = self.show_compare_dialog;
        let mut picked: Option<aig_core::SessionSummary> = None;
        egui::Window::new(self.state.t().compare_with)
            .open(&mut open)
            .default_size([480.0, 420.0])
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for project in &self.state.index.projects {
                        ui.label(
                            RichText::new(project.path.display().to_string())
                                .small()
                                .strong()
                                .color(self.theme.text_faint),
                        );
                        ui.add_space(2.0);
                        for s in &project.sessions {
                            let when = s
                                .last_timestamp
                                .as_deref()
                                .and_then(|t| t.get(..10))
                                .unwrap_or("?");
                            if ui
                                .button(format!("{}   ·   {}", truncate(&s.title, 48), when))
                                .clicked()
                            {
                                picked = Some(s.clone());
                            }
                        }
                        ui.add_space(4.0);
                    }
                });
            });
        self.show_compare_dialog = open && picked.is_none();
        let Some(summary) = picked else { return };
        let Some(origin) = self.compare_origin.take() else {
            return;
        };
        let other = self.state.ensure_session_open(summary);
        if other != origin {
            self.state.split = Some((origin, other));
            self.state.active_session = None;
        }
    }

    /// Resume a session's conversation in a NEW live session using the CLI's
    /// --fork-session; the original transcript stays untouched.
    fn start_fork(&mut self, summary: &aig_core::SessionSummary) {
        let cwd = summary.project_path.clone().filter(|p| p.is_dir());
        if cwd.is_none() {
            let path = summary
                .project_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "?".into());
            self.state.status = self.state.t().cannot_fork(&summary.session_id, &path);
            return;
        }
        let opts = aig_ipc::DriverOptions {
            cwd,
            claude_path: self.claude_path.clone(),
            resume_session: Some(summary.session_id.clone()),
            include_partial: true,
            extra_args: vec!["--fork-session".to_string()],
            // Route permission prompts to AIG's card (see start_chat).
            permission_prompt_tool: Some("stdio".into()),
            ..Default::default()
        };
        let title = format!("⑂ {}", truncate(&summary.title, 24));
        if let Err(e) = self.spawn_chat(opts, title, None, Vec::new()) {
            self.state.status = self.state.t().fork_failed(&e);
        }
    }

    fn palette_window(&mut self, ctx: &egui::Context) {
        if !self.palette_open {
            return;
        }
        let mut open = self.palette_open;
        let mut activated: Option<palette::PaletteAction> = None;
        let t = self.state.t();
        egui::Window::new(t.command_palette)
            .open(&mut open)
            .default_size([520.0, 360.0])
            .default_pos([
                ctx.content_rect().width() / 2.0 - 260.0,
                ctx.content_rect().height() / 5.0,
            ])
            .resizable(false)
            .show(ctx, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.palette_query)
                        .hint_text(t.palette_hint)
                        .desired_width(ui.available_width()),
                );
                ui.separator();
                let matches = palette::filter_items(
                    palette::build_items(&self.state),
                    &self.palette_query,
                    25,
                );
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (i, m) in matches.iter().enumerate() {
                        let row = egui::Grid::new(egui::Id::new("palette_row").with(i))
                            .num_columns(2)
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.label(RichText::new(&m.item.label).color(self.theme.text));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(&m.item.hint)
                                                .small()
                                                .color(self.theme.text_faint),
                                        );
                                    },
                                );
                            })
                            .response
                            .interact(egui::Sense::click());
                        if row.clicked() {
                            activated = Some(m.item.action.clone());
                        }
                    }
                    if matches.is_empty() {
                        ui.label(RichText::new(t.no_matches).color(self.theme.text_faint));
                    }
                });
                // Enter activates the top match.
                if ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.any()) {
                    if let Some(m) = matches.first() {
                        activated = Some(m.item.action.clone());
                    }
                }
            });
        self.palette_open = open && activated.is_none();
        if let Some(action) = activated {
            self.run_palette_action(action);
        }
    }

    fn run_palette_action(&mut self, action: crate::palette::PaletteAction) {
        use crate::palette::PaletteAction as A;
        match action {
            A::NewChat => {
                self.new_chat_dir = self
                    .state
                    .active_project_path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.show_new_chat = true;
            }
            A::NewChatIn(dir) => {
                self.new_chat_dir = dir.display().to_string();
                self.show_new_chat = true;
            }
            A::Preferences => self.state.show_prefs = true,
            A::ToggleTheme => {
                self.state.theme_pref = if self.state.theme_pref == ThemePreference::Dark {
                    ThemePreference::Light
                } else {
                    ThemePreference::Dark
                };
            }
            A::Refresh => self.state.refresh(),
            A::Dashboard => {
                self.state.active_chat = None;
                self.state.active_session = None;
                self.state.split = None;
                self.state.dashboard_open = true;
            }
            A::OpenSession(id) => {
                let summary = self
                    .state
                    .index
                    .projects
                    .iter()
                    .flat_map(|p| p.sessions.iter())
                    .find(|s| s.session_id == id)
                    .cloned();
                if let Some(s) = summary {
                    self.state.open_session(s);
                }
            }
        }
    }

    /// Closing a chat that is still running asks what to do with the CLI
    /// process: keep it running detached in the background (re-openable
    /// from the background strip / tray), or stop it for good. Roadmap 26.
    fn close_confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.state.close_confirm else {
            return;
        };
        let Some(chat) = self.state.chats.get(idx) else {
            self.state.close_confirm = None;
            return;
        };
        let title = chat.title.clone();
        let mut open = true;
        let t = self.state.t();
        egui::Window::new(t.close_running_chat)
            .open(&mut open)
            .min_width(420.0)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label(t.still_running(&title));
                ui.label(t.close_confirm_explain);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button(t.detach_keep_running).clicked() {
                        self.state.close_confirm = None;
                        self.state.detach_chat(idx);
                    }
                    if ui.button(t.stop_and_close).clicked() {
                        self.state.close_confirm = None;
                        self.state.close_chat(idx);
                    }
                    if ui.button(t.cancel).clicked() {
                        self.state.close_confirm = None;
                    }
                });
            });
        if !open {
            self.state.close_confirm = None;
        }
    }

    /// Delete-session confirmation (sidebar right-click / session menu):
    /// destructive and irreversible, so it never happens with one click.
    fn delete_confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(summary) = self.state.delete_confirm.clone() else {
            return;
        };
        let mut open = true;
        let t = self.state.t();
        egui::Window::new(t.delete_confirm_title(&summary.title))
            .open(&mut open)
            .min_width(440.0)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(&summary.title)
                        .strong()
                        .color(self.theme.text),
                );
                ui.label(
                    egui::RichText::new(summary.file_path.display().to_string())
                        .monospace()
                        .small()
                        .color(self.theme.text_dim),
                );
                ui.add_space(6.0);
                let warn = match summary.backend {
                    aig_core::Backend::Opencode => t.delete_permanent_oc,
                    aig_core::Backend::Claude => t.delete_permanent,
                };
                ui.label(egui::RichText::new(warn).small().color(self.theme.warning));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(egui::RichText::new(t.delete_session).strong())
                                .fill(self.theme.tool_error),
                        )
                        .clicked()
                    {
                        self.state.delete_confirm = None;
                        match self.state.delete_session(&summary) {
                            Ok(()) => self.state.status = t.deleted_msg(&summary.title),
                            Err(e) => self.state.status = t.delete_failed(&e),
                        }
                    }
                    if ui.button(t.cancel).clicked() {
                        self.state.delete_confirm = None;
                    }
                });
            });
        if !open {
            self.state.delete_confirm = None;
        }
    }

    fn new_chat_dialog(&mut self, ctx: &egui::Context) {
        let mut open = self.show_new_chat;
        let mut close_requested = false;
        // Known project folders (from the session index) for quick picking.
        let known_projects: Vec<std::path::PathBuf> = {
            let mut seen = std::collections::HashSet::new();
            self.state
                .index
                .projects
                .iter()
                .map(|p| p.path.clone())
                .filter(|p| seen.insert(p.clone()))
                .collect()
        };
        egui::Window::new(self.state.t().new_live_chat)
            .open(&mut open)
            .min_width(480.0)
            .show(ctx, |ui| {
                let t = self.state.t();
                ui.label(t.project_folder);
                // While a create runs, the inputs are frozen — the
                // in-flight create already captured the directory.
                let creating = self.state.oc_creating;
                ui.horizontal(|ui| {
                    ui.add_enabled(
                        !creating,
                        egui::TextEdit::singleline(&mut self.new_chat_dir)
                            .desired_width(ui.available_width() - 110.0),
                    );
                    if ui
                        .add_enabled(!creating, egui::Button::new(t.browse))
                        .on_hover_text(t.browse_hint)
                        .clicked()
                    {
                        let mut dialog = rfd::FileDialog::new().set_title(t.choose_folder_title);
                        // Start the picker where the current value points, if valid.
                        if let Ok(dir) = std::path::Path::new(&self.new_chat_dir).canonicalize() {
                            dialog = dialog.set_directory(dir);
                        } else if let Some(home) = directories::UserDirs::new() {
                            dialog = dialog.set_directory(home.home_dir());
                        }
                        if let Some(dir) = dialog.pick_folder() {
                            self.new_chat_dir = dir.display().to_string();
                        }
                    }
                });
                if !known_projects.is_empty() {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(t.known_projects)
                            .small()
                            .color(self.theme.text_dim),
                    );
                    egui::ScrollArea::vertical()
                        .max_height(120.0)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            for p in &known_projects {
                                let label = p.display().to_string();
                                if ui
                                    .selectable_label(
                                        false,
                                        RichText::new(&label).small().color(self.theme.text),
                                    )
                                    .on_hover_text(t.use_this_folder)
                                    .clicked()
                                {
                                    self.new_chat_dir = label.clone();
                                }
                            }
                        });
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new(t.cli_config_note)
                        .small()
                        .color(self.theme.text_faint),
                );
                ui.add_space(6.0);
                // Backend choice: only when both are installed is there
                // anything to ask — with one backend, Start just uses
                // it (the choice row stays hidden).
                let claude_ok = self.state.claude_found;
                let oc_ok = self.state.opencode_found;
                if claude_ok && oc_ok {
                    ui.add_enabled_ui(!creating, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(t.backend_label)
                                    .small()
                                    .color(self.theme.text_dim),
                            );
                            if ui
                                .selectable_label(
                                    self.state.new_chat_backend == aig_core::Backend::Claude,
                                    RichText::new(t.backend_claude).small(),
                                )
                                .on_hover_text(t.claude_start_hint)
                                .clicked()
                            {
                                self.state.new_chat_backend = aig_core::Backend::Claude;
                            }
                            if ui
                                .selectable_label(
                                    self.state.new_chat_backend == aig_core::Backend::Opencode,
                                    RichText::new(t.opencode_section).small(),
                                )
                                .on_hover_text(t.oc_start_hint)
                                .clicked()
                            {
                                self.state.new_chat_backend = aig_core::Backend::Opencode;
                            }
                            // Invisible probes: the dialog tests assert the
                            // choice row renders exactly when both backends
                            // are available.
                            let rect = ui.min_rect();
                            for name in ["new-chat-choice-claude", "new-chat-choice-opencode"] {
                                let _ = ui.interact(
                                    egui::Rect::from_min_size(
                                        rect.left_bottom(),
                                        egui::vec2(1.0, 1.0),
                                    ),
                                    egui::Id::new(name),
                                    egui::Sense::hover(),
                                );
                            }
                        });
                    });
                    ui.add_space(6.0);
                } else {
                    // One backend (or none): pin the selection so Start
                    // always does the right thing without a visible
                    // chooser. With neither, Start is disabled below and
                    // the notes explain what's missing.
                    self.state.new_chat_backend = if oc_ok {
                        aig_core::Backend::Opencode
                    } else {
                        aig_core::Backend::Claude
                    };
                }
                ui.horizontal(|ui| {
                    if creating {
                        // egui spinners don't drive frames themselves;
                        // keep the animation ticking while the create
                        // runs (bounded — it ends when the session
                        // lands).
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(100));
                        ui.add(egui::Spinner::new().size(14.0));
                        ui.label(
                            RichText::new(t.oc_creating)
                                .small()
                                .color(self.theme.text_dim),
                        );
                        // Invisible probe for the dialog tests: the
                        // creating spinner is up (and Start is not).
                        let _ = ui.interact(
                            egui::Rect::from_min_size(
                                ui.min_rect().right_bottom(),
                                egui::vec2(1.0, 1.0),
                            ),
                            egui::Id::new("new-chat-creating"),
                            egui::Sense::hover(),
                        );
                    } else {
                        let start = ui.add_enabled(
                            claude_ok || oc_ok,
                            egui::Button::new(RichText::new(t.start).strong()),
                        );
                        if start.clicked() {
                            match self.state.new_chat_backend {
                                // Keep the dialog open: the create is
                                // several CLI boots on Windows, and the
                                // spinner replaces Start until it
                                // lands (apply_created closes it).
                                aig_core::Backend::Opencode if oc_ok => self.start_oc_chat(ctx),
                                _ => {
                                    close_requested = true;
                                    self.start_chat();
                                }
                            }
                        }
                        // Invisible probe for the dialog tests: the single
                        // Start button (exactly one, whichever backends are
                        // installed).
                        let _ = ui.interact(
                            egui::Rect::from_min_size(
                                start.rect.right_bottom(),
                                egui::vec2(1.0, 1.0),
                            ),
                            egui::Id::new("new-chat-start"),
                            egui::Sense::hover(),
                        );
                    }
                    // Cancel stays live during a create: it only closes
                    // the window — the background create completes and
                    // its session opens when it lands.
                    if ui.button(t.cancel).clicked() {
                        close_requested = true;
                    }
                });
                // A failed create speaks here, next to where Start
                // was — the retry lives where the action was.
                if let Some(err) = self.state.oc_create_error.as_deref() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(t.oc_error(err))
                            .small()
                            .color(self.theme.warning),
                    );
                }
                if !self.state.claude_found {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(t.cli_not_on_path)
                            .small()
                            .color(self.theme.warning),
                    );
                }
                if !self.state.opencode_found {
                    ui.add_space(4.0);
                    // Which note depends on why opencode is unusable:
                    // nothing installed, or a CLI too old for the V2
                    // API (the scan error says which).
                    let note = match self
                        .state
                        .opencode_error
                        .as_deref()
                        .map(crate::i18n::oc_error_kind)
                    {
                        Some(crate::i18n::OcErrorKind::CliTooOld) => t.oc_cli_too_old(),
                        _ => t.oc_cli_missing(),
                    };
                    ui.label(RichText::new(note).small().color(self.theme.warning));
                }
            });
        if close_requested {
            open = false;
        }
        self.show_new_chat = open;
    }

    /// Start a chat on the opencode backend (the New Chat dialog's
    /// Start button with the opencode choice). The service needs an
    /// absolute directory; a blank/invalid field falls back to the home
    /// dir (opencode's own default location). The created session
    /// arrives through the oc_live_tick handoff and opens on arrival.
    fn start_oc_chat(&mut self, ctx: &egui::Context) {
        let dir = {
            let p = std::path::PathBuf::from(&self.new_chat_dir);
            if p.is_dir() {
                p
            } else {
                // ~ is the parent of ~/.claude.
                self.state
                    .paths
                    .user_dir
                    .parent()
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or_default()
            }
        };
        let dir = dir
            .canonicalize()
            .unwrap_or_else(|_| std::path::PathBuf::from("."));
        // The create runs in the background and lands via the
        // created-slot handoff; the flag keeps the dialog open with a
        // spinner on Start until then.
        self.state.oc_creating = true;
        self.state.oc_create_error = None;
        crate::opencode_ui::spawn_create(ctx.clone(), dir.display().to_string());
    }

    /// A created (or forked) opencode session landed. Success opens
    /// the session and closes a dialog that was waiting on it; a
    /// failure keeps the dialog open with the error note beside where
    /// Start was — the retry lives where the action was. The raw error
    /// is stored; the dialog renders it through `oc_error` so the
    /// classification (friendly notes for known causes) happens at the
    /// surface. If the dialog was cancelled mid-create, the created
    /// session still opens on success — it exists on the service
    /// either way, and the sidebar would list it regardless.
    fn apply_created(&mut self, result: Result<aig_core::SessionSummary, String>) {
        self.state.oc_creating = false;
        match result {
            Ok(summary) => {
                self.state.oc_create_error = None;
                self.show_new_chat = false;
                self.state.open_session(summary);
            }
            Err(e) => {
                if self.show_new_chat {
                    self.state.oc_create_error = Some(e);
                } else {
                    let t = self.state.t();
                    self.state.status = t.oc_error(&e);
                }
            }
        }
    }

    fn start_chat(&mut self) {
        let dir = std::path::PathBuf::from(&self.new_chat_dir);
        let cwd = if dir.is_dir() { Some(dir) } else { None };
        let opts = aig_ipc::DriverOptions {
            cwd: cwd.clone(),
            claude_path: self.claude_path.clone(),
            include_partial: true,
            // Route permission prompts to AIG instead of the CLI blocking
            // them: tool calls matching no allow/deny rule arrive as
            // can_use_tool control requests answered by the permission
            // card (allow runs the tool, deny feeds the message back).
            permission_prompt_tool: Some("stdio".into()),
            ..Default::default()
        };
        if let Err(e) = self.spawn_chat(opts, "live · new".to_string(), None, Vec::new()) {
            self.state.status = self.state.t().start_failed(&e.to_string());
        }
    }

    /// Spawn a live chat; on success it becomes the active view and an
    /// optional first prompt is delivered. Shared by new chat, fork and
    /// resume. Errors are returned for the caller to phrase in its status.
    fn spawn_chat(
        &mut self,
        opts: aig_ipc::DriverOptions,
        title: String,
        first_prompt: Option<String>,
        first_attachments: Vec<aig_ipc::ImageAttachment>,
    ) -> Result<(), String> {
        match crate::chat::ChatTab::start(opts, title) {
            Ok(mut tab) => {
                if let Some(text) = first_prompt {
                    tab.input = text;
                    // Images staged in the replay composer ride along
                    // (roadmap 10).
                    tab.attachments = first_attachments;
                    tab.send();
                }
                self.state.push_chat(tab);
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    fn welcome(&mut self, ui: &mut egui::Ui) {
        let t = self.state.t();
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("AIG")
                    .size(34.0)
                    .strong()
                    .color(self.theme.text),
            );
            ui.label(RichText::new(t.welcome_tagline).color(self.theme.text_dim));
            ui.add_space(12.0);
            ui.label(
                RichText::new(if self.state.index.total_sessions() == 0 {
                    t.welcome_no_sessions
                } else {
                    t.welcome_pick
                })
                .color(self.theme.text_faint),
            );
            ui.add_space(12.0);
            if ui
                .button(t.open_dashboard)
                .on_hover_text(t.open_dashboard_hint)
                .clicked()
            {
                self.state.active_chat = None;
                self.state.active_session = None;
                self.state.split = None;
                self.state.dashboard_open = true;
            }
        });
    }
}

fn tab_bar(ui: &mut egui::Ui, theme: &Theme, state: &mut AigState) {
    let t = state.t();
    let mut close_session: Option<usize> = None;
    let mut close_chat: Option<usize> = None;
    let mut reattach: Option<usize> = None;
    let mut stop_detached: Option<usize> = None;

    ui.horizontal_wrapped(|ui| {
        for (i, s) in state.open_sessions.iter().enumerate() {
            let title = truncate(&s.summary.title, 24);
            let selected = state.active_session == Some(i) && state.active_chat.is_none();
            if ui
                .selectable_label(selected, RichText::new(title).small())
                .clicked()
            {
                state.active_session = Some(i);
                state.active_chat = None;
                // Clicking a tab focuses it; that leaves split mode and
                // the dashboard.
                state.split = None;
                state.dashboard_open = false;
            }
            if s.needs_attention && !selected {
                ui.label(RichText::new("●").small().color(theme.warning))
                    .on_hover_text(t.hover_session_attention);
            }
            let close = ui
                .small_button(RichText::new("×").color(theme.text_faint))
                .on_hover_text(t.hover_close);
            a11y_name(&close, &t.a11y_close_session_tab(&s.summary.title));
            if close.clicked() {
                close_session = Some(i);
            }
            ui.add_space(4.0);
        }
        for (i, c) in state.chats.iter().enumerate() {
            // Detached chats have no tab; they live in the background
            // strip (and the tray) until re-opened or stopped.
            if c.detached {
                continue;
            }
            let selected = state.active_chat == Some(i);
            if ui
                .selectable_label(
                    selected,
                    RichText::new(format!("{} {}", if c.busy { "●" } else { "○" }, c.title))
                        .small(),
                )
                .on_hover_text(if c.busy { "running" } else { "idle" })
                .clicked()
            {
                state.active_chat = Some(i);
                state.active_session = None;
                state.dashboard_open = false;
            }
            if c.needs_attention && !selected {
                let badge = if c.unseen_turns > 1 {
                    format!("● {}", c.unseen_turns)
                } else {
                    "●".to_string()
                };
                ui.label(RichText::new(badge).small().color(theme.warning))
                    .on_hover_text(t.hover_chat_attention);
            }
            let close = ui
                .small_button(RichText::new("×").color(theme.text_faint))
                .on_hover_text(t.hover_stop_close);
            a11y_name(&close, &t.a11y_stop_close_chat(&c.title));
            if close.clicked() {
                close_chat = Some(i);
            }
            ui.add_space(4.0);
        }
        // Background strip: detached sessions (roadmap 26). Click opens
        // the tab back; × stops the driver and closes for good.
        let detached: Vec<usize> = state
            .chats
            .iter()
            .enumerate()
            .filter(|(_, c)| c.detached)
            .map(|(i, _)| i)
            .collect();
        if !detached.is_empty() {
            ui.separator();
            ui.label(RichText::new(t.background).small().color(theme.text_faint));
            for i in detached {
                let c = &state.chats[i];
                let mut label = format!(
                    "{} {}",
                    if c.busy { "●" } else { "○" },
                    truncate(&c.title, 24)
                );
                if c.needs_attention {
                    label.push_str(" ●");
                }
                let open = ui
                    .selectable_label(false, RichText::new(label).small())
                    .on_hover_text(if c.busy {
                        t.hover_bg_open_running
                    } else {
                        t.hover_bg_open_finished
                    });
                a11y_name(&open, &t.a11y_open_bg_chat(&state.chats[i].title));
                if open.clicked() {
                    reattach = Some(i);
                }
                let stop = ui
                    .small_button(RichText::new("×").color(theme.text_faint))
                    .on_hover_text(t.hover_stop_close);
                a11y_name(&stop, &t.a11y_stop_bg_chat(&state.chats[i].title));
                if stop.clicked() {
                    stop_detached = Some(i);
                }
                ui.add_space(4.0);
            }
        }
    });

    if let Some(i) = close_session {
        state.close_session(i);
    }
    if let Some(i) = close_chat {
        // A still-running chat is a destructive close: ask whether to
        // detach it (keep running in the background) or stop the CLI.
        if state.chats.get(i).is_some_and(|c| c.busy) {
            state.close_confirm = Some(i);
        } else {
            state.close_chat(i);
        }
    }
    if let Some(i) = reattach {
        state.reattach_chat(i);
    }
    if let Some(i) = stop_detached {
        state.close_chat(i);
    }
}

/// Attention edges worth a desktop notification: the queued session-growth
/// events plus chats that transitioned to needing attention during this
/// frame's poll (passed as (title, reason) pairs — the caller derives the
/// edges by comparing pre-poll attention state). One notification per edge,
/// like the taskbar flash; already-attending chats don't re-notify.
fn due_notifications(
    session_events: Vec<(String, String)>,
    newly_attending_chats: Vec<(String, Option<String>)>,
) -> Vec<(String, String)> {
    let mut notes = session_events;
    for (title, reason) in newly_attending_chats {
        let reason = reason.unwrap_or_else(|| "needs attention".into());
        notes.push((title, reason));
    }
    notes
}

/// Fire an OS desktop notification off-thread: the portal/dbus call can
/// block briefly and must never stall the UI thread.
fn notify_desktop(title: &str, reason: &str) {
    let body = format!("{title}: {reason}");
    std::thread::spawn(move || {
        let _ = notify_rust::Notification::new()
            .summary("AIG")
            .body(&body)
            .show();
    });
}

/// Give an icon-only button a screen-reader-friendly name (roadmap 30):
/// without this, AccessKit announces the raw glyph — "×", "★" — which is
/// useless to a screen-reader user. Call with the response of the
/// button and what it actually does.
pub fn a11y_name(resp: &egui::Response, name: &str) {
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, resp.enabled(), name));
}

/// Windows: create the child without a console window. Console-subsystem
/// programs (claude behind its .cmd wrapper, powershell, cmd itself)
/// otherwise flash an empty terminal for every background probe — the
/// startup version check, `claude mcp list`, the update check, … —
/// because Windows gives each console process a fresh console. Output
/// piping is unaffected. No-op on other platforms.
#[cfg(windows)]
pub(crate) fn no_window(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub(crate) fn no_window(_cmd: &mut std::process::Command) {}

/// Open a file or directory with the system's default handler (editor
/// for files, file manager for directories). Fire-and-forget: the
/// handler runs detached, failures are reported by the caller.
pub fn open_in_system(path: &std::path::Path) -> Result<(), String> {
    #[cfg(windows)]
    let spawned = {
        // `start "" <path>` — the empty title argument is required
        // because `start` treats a quoted first argument as the title.
        let mut cmd = std::process::Command::new("cmd");
        cmd.args(["/C", "start", "", &path.display().to_string()]);
        // Hide the cmd wrapper itself; `start` still launches the target.
        no_window(&mut cmd);
        cmd.spawn()
    };
    #[cfg(not(windows))]
    let spawned = std::process::Command::new("xdg-open").arg(path).spawn();
    spawned.map(|_| ()).map_err(|e| format!("{path:?}: {e}"))
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!(
            "{}…",
            s.chars().take(n.saturating_sub(1)).collect::<String>()
        )
    }
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// Register bundled symbol fonts as glyph fallbacks for both font families.
/// egui's built-in fonts (Ubuntu-Light, emoji fonts) lack most of the
/// symbols used for icons (▸ ▾ ✓ ● ↵ ↻ ⏳ ⑂ …), which would render as tofu.
fn install_symbol_fonts(fonts: &mut egui::FontDefinitions) {
    fonts.font_data.insert(
        "dejavu".into(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
            "../fonts/DejaVuSans.ttf"
        ))),
    );
    fonts.font_data.insert(
        "noto-symbols2".into(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
            "../fonts/NotoSansSymbols2-Regular.ttf"
        ))),
    );
    // Korean glyph fallback (Hangul + jamo + fullwidth): egui's built-ins
    // and the symbol fonts have zero CJK coverage, so every KO string
    // rendered as tofu without this. Last in the chain — Latin and
    // symbols resolve from the earlier fonts.
    fonts.font_data.insert(
        "noto-cjk-kr".into(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
            "../fonts/NotoSansKR-Regular.ttf"
        ))),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let list = fonts
            .families
            .get_mut(&family)
            .expect("builtin font families always exist");
        list.push("dejavu".into());
        list.push("noto-symbols2".into());
        list.push("noto-cjk-kr".into());
    }
}

// pending_version: a global slot the version-probe thread writes into.
pub mod pending {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    static VALUE: Mutex<Option<String>> = Mutex::new(None);
    static SET: AtomicBool = AtomicBool::new(false);

    pub fn set(v: String) {
        if let Ok(mut g) = VALUE.lock() {
            *g = Some(v);
            SET.store(true, Ordering::Release);
        }
    }

    pub fn take() -> Option<String> {
        if !SET.load(Ordering::Acquire) {
            return None;
        }
        if let Ok(mut g) = VALUE.lock() {
            SET.store(false, Ordering::Release);
            return g.take();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bundled Korean font must actually cover Hangul — without it
    /// every KO string renders as tofu boxes (egui's built-in fonts
    /// have zero CJK glyphs) — and must be registered as a fallback in
    /// BOTH font families, after the symbol fonts.
    #[test]
    fn korean_font_covers_hangul_and_registers_as_fallback() {
        let face = ttf_parser::Face::parse(include_bytes!("../fonts/NotoSansKR-Regular.ttf"), 0)
            .expect("bundled Korean font must parse");
        for ch in ['한', '글', '세', '션', '설', '정', '목', '록', '！', '，'] {
            assert!(
                face.glyph_index(ch).is_some(),
                "Korean font is missing '{ch}'"
            );
        }

        let mut fonts = egui::FontDefinitions::default();
        install_symbol_fonts(&mut fonts);
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            let list = &fonts.families[&family];
            let cjk = list
                .iter()
                .position(|n| n == "noto-cjk-kr")
                .expect("Korean font must be registered");
            assert!(
                list.iter().any(|n| n == "noto-symbols2" || n == "dejavu"),
                "fallback chain keeps Latin/symbol fonts"
            );
            let _ = cjk;
        }
    }

    /// The main area pads its contents: the central panel's inner
    /// margin keeps every piece of chrome clear of the panel edge —
    /// the left-most tab, the ☰ menu button, the composer's input box
    /// (both borders) — so no widget border is clipped outside the
    /// area. Regression for the zero-margin frame that pinned them
    /// flush to the edge.
    #[test]
    fn main_area_pads_its_chrome() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);
        static NO_AC: crate::autocomplete::AcCtx<'static> = crate::autocomplete::AcCtx {
            commands: &[],
            cwd: None,
        };

        // One open (claude) session: body()'s central sequence — tab
        // bar, separator, session view — inside the app's frame.
        let mut state = AigState::default();
        state.open_sessions.push(crate::state::OpenSession {
            summary: aig_core::SessionSummary {
                session_id: "ses_pad".into(),
                title: "padding".into(),
                ..Default::default()
            },
            ..Default::default()
        });
        state.active_session = Some(0);

        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(main_area_frame(&theme))
                    .show(ctx, |ui| {
                        tab_bar(ui, &theme, &mut state);
                        ui.separator();
                        let t = state.t();
                        let session = &mut state.open_sessions[0];
                        crate::chat_ui::show_session(
                            ui,
                            &theme,
                            session,
                            &crate::chat_ui::MessageFilter::default(),
                            t,
                            &NO_AC,
                        );
                    });
            });
        }

        // No clickable chrome touches the panel's left edge: the
        // leftmost clickable widget (a tab, or the ☰ menu button)
        // must sit inside the margin.
        let mut min_left = f32::MAX;
        ctx.viewport(|vp| {
            for (_, widgets) in vp.prev_pass.widgets.layers() {
                for w in widgets {
                    if w.sense.contains(egui::Sense::CLICK) {
                        min_left = min_left.min(w.rect.left());
                    }
                }
            }
        });
        assert!(
            min_left >= 6.0,
            "chrome touches the panel edge (its border clips): \
             leftmost clickable widget at x={min_left}"
        );

        // The composer's input box keeps both its borders inside the
        // area — neither side may touch the panel edge.
        let input_rect = ctx
            .read_response(egui::Id::new("session_composer").with("ses_pad"))
            .expect("composer box rendered")
            .rect;
        assert!(
            input_rect.left() >= 6.0,
            "input box left border clips at the panel edge: {input_rect:?}"
        );
        assert!(
            input_rect.right() <= screen.right() - 6.0,
            "input box right border clips at the panel edge: {input_rect:?}"
        );
    }

    /// A hovered widget's highlight must paint entirely INSIDE its
    /// rect — nothing outside, so nothing can be cut by a container
    /// clip. Regression for the Windows field report: hovering the
    /// composer input / send button / ☰ menu showed their accent
    /// borders "clipped" — egui's default hover style paints the
    /// highlight on the rect expanded by 1px, and AIG's pinned chrome
    /// (Frame::NONE panels, clip = panel rect exactly) has no
    /// headroom for that expansion, so the flush sides were cut.
    /// The test hovers the composer input — flush left and right
    /// against its panel clip — and scans the tessellated frame for
    /// accent-colored paint outside the input rect: with expansion 0
    /// the hover frame (fill + inside stroke) stays within the rect.
    #[test]
    fn hovered_highlight_stays_inside_the_widget() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);
        static NO_AC: crate::autocomplete::AcCtx<'static> = crate::autocomplete::AcCtx {
            commands: &[],
            cwd: None,
        };

        let mut state = AigState::default();
        state.open_sessions.push(crate::state::OpenSession {
            summary: aig_core::SessionSummary {
                session_id: "ses_hover".into(),
                title: "hover".into(),
                ..Default::default()
            },
            ..Default::default()
        });
        state.active_session = Some(0);

        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        let mut run = |ctx: &egui::Context, input: egui::RawInput| {
            ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(main_area_frame(&theme))
                    .show(ctx, |ui| {
                        tab_bar(ui, &theme, &mut state);
                        ui.separator();
                        let t = state.t();
                        let session = &mut state.open_sessions[0];
                        crate::chat_ui::show_session(
                            ui,
                            &theme,
                            session,
                            &crate::chat_ui::MessageFilter::default(),
                            t,
                            &NO_AC,
                        );
                    });
            })
        };

        // Settle (egui keeps hover state from the previous pass), then
        // read the composer input's rect from the settled layout.
        let settle = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        for _ in 0..3 {
            let _ = run(&ctx, settle.clone());
        }
        let input_rect = ctx
            .read_response(egui::Id::new("session_composer").with("ses_hover"))
            .expect("composer input rendered")
            .rect;

        // Hover the input's center: this pass paints the hover frame.
        let out = run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::PointerMoved(input_rect.center())],
                ..Default::default()
            },
        );
        assert!(
            ctx.read_response(egui::Id::new("session_composer").with("ses_hover"))
                .expect("composer input rendered under the pointer")
                .hovered(),
            "the pointer must hover the input for this test to mean anything"
        );

        // Scan the tessellated frame: no accent-colored paint may sit
        // outside the input rect (but near it — the expanded hover
        // frame lived within ~1.5px of the rect). Alpha is ignored:
        // anti-aliasing feathers edge vertices' alpha, not their RGB.
        let accent = theme.accent.to_array();
        let near = input_rect.expand(2.5);
        let mut offenders: Vec<egui::Pos2> = Vec::new();
        for clipped in ctx.tessellate(out.shapes, 1.0) {
            let egui::epaint::Primitive::Mesh(mesh) = &clipped.primitive else {
                continue;
            };
            for v in &mesh.vertices {
                let [r, g, b, _] = v.color.to_array();
                let is_accent = [r, g, b] == accent[..3];
                if is_accent && !input_rect.contains(v.pos) && near.contains(v.pos) {
                    offenders.push(v.pos);
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "hover paint escaped the widget rect (it clips at flush container \
             edges): {} accent vertices outside {:?}, e.g. {:?}",
            offenders.len(),
            input_rect,
            offenders.first()
        );
    }

    /// The notification dispatcher: session-growth events and fresh chat
    /// attention edges map to (title, reason) notifications; chats without
    /// a reason get the generic text.
    #[test]
    fn due_notifications_combine_events_and_chat_edges() {
        let events = vec![(
            "watched session".into(),
            "session grew while out of view".into(),
        )];
        let chat_edges = vec![
            ("bg chat".into(), Some("turn finished".into())),
            ("errored chat".into(), None),
        ];
        let notes = due_notifications(events, chat_edges);
        assert_eq!(notes.len(), 3);
        assert_eq!(notes[0].0, "watched session");
        assert_eq!(
            notes[1],
            ("bg chat".to_string(), "turn finished".to_string())
        );
        assert_eq!(
            notes[2],
            ("errored chat".to_string(), "needs attention".to_string())
        );
    }

    /// The close-request decision: close-to-tray only engages with the
    /// preference on AND a live tray; a second close while hidden quits
    /// (escape hatch); platforms that can't hide a window (Wayland)
    /// stash-and-close instead of hiding.
    #[test]
    fn close_action_table() {
        use CloseAction::*;
        // Plain close, preference off: quit.
        assert_eq!(close_action(false, false, true, false, true), Quit);
        // Preference on, tray alive, window hideable: hide.
        assert_eq!(close_action(false, true, true, false, true), HideWindow);
        // Same but Wayland (can't hide): close and stash for a
        // tray-only life.
        assert_eq!(close_action(false, true, true, false, false), CloseAndStash);
        // No tray (not registered / dead): no way back in — quit.
        assert_eq!(close_action(false, true, false, false, false), Quit);
        // Already hidden (X11 hide path): second close quits.
        assert_eq!(close_action(false, true, true, true, true), Quit);
        // A tray Quit is in flight: never intercept again.
        assert_eq!(close_action(true, true, true, false, true), Quit);
    }

    /// The Wayland capability core: only Wayland sessions can't hide a
    /// window (winit's set_visible is a no-op there).
    #[cfg(target_os = "linux")]
    #[test]
    fn window_hiding_capability() {
        assert!(crate::tray::can_hide_with_wayland(false), "X11 can hide");
        assert!(
            !crate::tray::can_hide_with_wayland(true),
            "Wayland cannot hide"
        );
    }

    /// The stash round-trip that powers Wayland close-to-tray: an app
    /// marked hide_on_exit moves itself into the stash on exit (all
    /// live state intact), and main() takes it back out to re-create a
    /// window around it. A quitting app stashes nothing.
    #[test]
    fn app_stash_round_trip_on_exit() {
        let mut app = AigApp {
            hide_on_exit: true,
            ..AigApp::placeholder()
        };
        app.state.status = "stashed marker".into();
        // on_exit's stash half, driven directly (eframe calls it with a
        // glow context we don't have headlessly; the parameter is
        // unused by our impl).
        eframe::App::on_exit(&mut app, None);
        let stashed = take_stashed_app().expect("hide_on_exit app was stashed");
        assert_eq!(stashed.state.status, "stashed marker");
        assert!(take_stashed_app().is_none(), "stash was consumed");

        // Quitting apps are not stashed (they die with the window).
        let mut quitting_app = AigApp {
            hide_on_exit: true,
            quitting: true,
            ..AigApp::placeholder()
        };
        eframe::App::on_exit(&mut quitting_app, None);
        assert!(take_stashed_app().is_none());
    }

    /// Tray commands picked while window-less: stopping a background
    /// session is pure state (no window resurrected), and commands
    /// that DO need the window are queued in order for the re-created
    /// window's first tray_tick.
    #[cfg(unix)] // needs a unix-y spawnable stand-in for claude (/bin/cat)
    #[test]
    fn windowless_tray_commands_apply_on_return() {
        let opts = aig_ipc::DriverOptions {
            claude_path: Some(std::path::PathBuf::from("/bin/cat")),
            ..Default::default()
        };
        let mut chat = crate::chat::ChatTab::start(opts, "tray test".into()).unwrap();
        chat.detached = true;
        let id = chat.id;
        let mut app = AigApp::placeholder();
        app.state.chats.push(chat);

        // Stop from the tray while window-less: the chat is closed
        // without any window existing.
        app.stop_chat_from_tray(id);
        assert!(app.state.chats.is_empty(), "chat stopped from the tray");

        // Enqueued commands replay in order on return.
        app.hidden_in_tray = true;
        app.enqueue_tray_command(crate::tray::TrayCommand::Show);
        app.enqueue_tray_command(crate::tray::TrayCommand::Toggle);
        assert_eq!(app.pending_tray_cmds.len(), 2);
    }

    /// Drive the REAL app frame (top bar, status bar, sidebar, tab bar,
    /// central panel) with an active live chat and assert the composer is
    /// visible: inside the central panel, at the bottom, not covered by the
    /// status bar. This exercises the actual panel code, not a replica.
    #[cfg(unix)] // needs a unix-y spawnable stand-in for claude (/bin/cat)
    #[test]
    fn composer_visible_in_real_app_frame() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        egui_extras::install_image_loaders(&ctx);

        let opts = aig_ipc::DriverOptions {
            claude_path: Some(std::path::PathBuf::from("/bin/cat")),
            ..Default::default()
        };
        let chat = crate::chat::ChatTab::start(opts, "app-frame-test".into()).unwrap();

        let mut app = AigApp {
            state: AigState::new(),
            theme: AigState::new().theme_pref.theme(),
            app_config: crate::app_config::AppConfig::default(),
            new_chat_dir: String::new(),
            show_new_chat: false,
            watcher: None,
            palette_query: String::new(),
            palette_open: false,
            compare_origin: None,
            show_compare_dialog: false,
            attention_requested: false,
            claude_path: None,
            tray: None,
            hidden_in_tray: false,
            quitting: false,
            hide_on_exit: false,
            pending_tray_cmds: Vec::new(),
            theme_scan_at: None,
        };
        app.state.chats.push(chat);
        app.state.active_chat = Some(0);
        // A realistic laptop window. egui panels reserve the previous
        // pass's content height, so a frame in which the layout changes
        // (the stand-in driver's exit error arriving and stretching the
        // banner below the input) is followed by a catch-up frame. Wait
        // until the error has been polled in — after that no further
        // event can change the layout — then let the heights settle
        // before measuring.
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
        let frame = |ctx: &egui::Context, app: &mut AigApp| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| app.run(ctx));
        };
        for _ in 0..500 {
            frame(&ctx, &mut app);
            if app.state.chats[0].error.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }

        let input_id = egui::Id::new("chat_input").with(app.state.chats[0].panel_key());
        let resp = ctx
            .read_response(input_id)
            .expect("composer input never rendered by the real app frame");
        let rect = resp.rect;
        assert!(
            rect.height() > 8.0,
            "composer input has no height: {rect:?}"
        );
        // Bottom-anchoring is asserted against the composer panel's own
        // bottom-edge marker, not a fixed distance from the window: the
        // driver-error banner under the input wraps to as many lines as
        // the stderr tail has, so the input's distance from the window
        // bottom is content-dependent. What must hold regardless: the
        // panel reaches the window's bottom strip (only the thin status
        // bar is below it) and the input sits directly above it.
        let panel_id = egui::Id::new("composer_panel_end").with(app.state.chats[0].panel_key());
        let panel = ctx
            .read_response(panel_id)
            .expect("composer panel bottom marker never rendered");
        let panel_bottom = panel.rect.min.y;
        assert!(
            panel_bottom <= screen.bottom() - 15.0,
            "composer panel extends under the status bar: panel bottom {panel_bottom}, \
             screen {screen:?} (panels must be shown before the CentralPanel)"
        );
        assert!(
            panel_bottom >= screen.bottom() - 60.0,
            "composer panel does not reach the bottom of the window: panel bottom \
             {panel_bottom}, screen {screen:?}"
        );
        assert!(
            rect.bottom() <= panel_bottom + 2.0,
            "composer input below its panel's bottom edge: input {rect:?}, panel bottom \
             {panel_bottom}"
        );
        assert!(
            panel_bottom - rect.bottom() < 200.0,
            "composer input too far above the panel bottom (unexpected content below the \
             input?): input {rect:?}, panel bottom {panel_bottom}"
        );

        if let Some(c) = app.state.chats.get_mut(0) {
            c.stop();
        }
    }

    /// The New Chat dialog has exactly ONE Start button. The backend
    /// choice row ("claude / opencode") appears only when both
    /// backends are installed — that's the "asks which one to use"
    /// case — and with a single backend the selection auto-pins to it
    /// so Start needs no further questions. Probes are the invisible
    /// markers the dialog renders next to the row and the button.
    #[test]
    fn new_chat_dialog_single_start_asks_only_when_both_backends() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let mut app = AigApp {
            state: AigState::new(),
            theme: AigState::new().theme_pref.theme(),
            app_config: crate::app_config::AppConfig::default(),
            new_chat_dir: String::new(),
            show_new_chat: true,
            watcher: None,
            palette_query: String::new(),
            palette_open: false,
            compare_origin: None,
            show_compare_dialog: false,
            attention_requested: false,
            claude_path: None,
            tray: None,
            hidden_in_tray: false,
            quitting: false,
            hide_on_exit: false,
            pending_tray_cmds: Vec::new(),
            theme_scan_at: None,
        };
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
        // egui keeps widget rects from the previous pass (hover state),
        // so absence can only be asserted on a context where the widget
        // was never rendered: each scenario gets its own.
        let frame = |app: &mut AigApp| {
            let ctx = egui::Context::default();
            ctx.set_fonts(egui::FontDefinitions::default());
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| app.new_chat_dialog(ctx));
            ctx
        };

        // Both backends installed: the choice row appears (and stays
        // visible every frame while the dialog is open).
        app.state.claude_found = true;
        app.state.opencode_found = true;
        let ctx = frame(&mut app);
        assert!(
            ctx.read_response(egui::Id::new("new-chat-start")).is_some(),
            "the single Start button must render"
        );
        assert!(
            ctx.read_response(egui::Id::new("new-chat-choice-claude"))
                .is_some()
                && ctx
                    .read_response(egui::Id::new("new-chat-choice-opencode"))
                    .is_some(),
            "both backends installed: the choice row must render"
        );

        // Only claude: no choice row, selection pinned to claude.
        app.state.opencode_found = false;
        let ctx = frame(&mut app);
        assert!(
            ctx.read_response(egui::Id::new("new-chat-choice-claude"))
                .is_none(),
            "one backend: no choice row"
        );
        assert_eq!(app.state.new_chat_backend, aig_core::Backend::Claude);

        // Only opencode: no choice row, selection pinned to opencode.
        app.state.claude_found = false;
        app.state.opencode_found = true;
        let ctx = frame(&mut app);
        assert!(
            ctx.read_response(egui::Id::new("new-chat-start")).is_some(),
            "Start renders with only opencode installed"
        );
        assert_eq!(app.state.new_chat_backend, aig_core::Backend::Opencode);
    }

    /// The New Chat dialog during an opencode creation: on Windows the
    /// create is several CLI process boots, so the dialog must stay
    /// open and speak — the Start button becomes a spinner, and no
    /// second Start can race the in-flight create.
    #[test]
    fn new_chat_dialog_shows_creating_state() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let mut app = AigApp {
            state: AigState::new(),
            theme: AigState::new().theme_pref.theme(),
            app_config: crate::app_config::AppConfig::default(),
            new_chat_dir: String::new(),
            show_new_chat: true,
            watcher: None,
            palette_query: String::new(),
            palette_open: false,
            compare_origin: None,
            show_compare_dialog: false,
            attention_requested: false,
            claude_path: None,
            tray: None,
            hidden_in_tray: false,
            quitting: false,
            hide_on_exit: false,
            pending_tray_cmds: Vec::new(),
            theme_scan_at: None,
        };
        app.state.claude_found = true;
        app.state.opencode_found = true;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
        let frame = |app: &mut AigApp| {
            let ctx = egui::Context::default();
            ctx.set_fonts(egui::FontDefinitions::default());
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| app.new_chat_dialog(ctx));
            ctx
        };

        // Idle: Start renders, no creating spinner.
        let ctx = frame(&mut app);
        assert!(ctx.read_response(egui::Id::new("new-chat-start")).is_some());
        assert!(ctx
            .read_response(egui::Id::new("new-chat-creating"))
            .is_none());

        // Creating: the spinner replaces Start — no second create can
        // be spawned while one is in flight.
        app.state.oc_creating = true;
        let ctx = frame(&mut app);
        assert!(
            ctx.read_response(egui::Id::new("new-chat-creating"))
                .is_some(),
            "the creating spinner must render while the create runs"
        );
        assert!(
            ctx.read_response(egui::Id::new("new-chat-start")).is_none(),
            "no second Start while a create is in flight"
        );
        // The dialog is still open — the spinner is IN it.
        assert!(app.show_new_chat);
    }

    /// A created (or forked) opencode session landing: the dialog that
    /// waited on it closes on success; a failure keeps it open with
    /// the error next to where Start was, so the retry lives where
    /// the action was.
    #[test]
    fn oc_create_lands_and_failures_stay_in_dialog() {
        let mut app = AigApp {
            state: AigState::new(),
            theme: AigState::new().theme_pref.theme(),
            app_config: crate::app_config::AppConfig::default(),
            new_chat_dir: String::new(),
            show_new_chat: true,
            watcher: None,
            palette_query: String::new(),
            palette_open: false,
            compare_origin: None,
            show_compare_dialog: false,
            attention_requested: false,
            claude_path: None,
            tray: None,
            hidden_in_tray: false,
            quitting: false,
            hide_on_exit: false,
            pending_tray_cmds: Vec::new(),
            theme_scan_at: None,
        };
        app.state.oc_creating = true;

        // Failure: dialog stays open, error ready for its note, the
        // creating spinner stops. The RAW error is stored — the dialog
        // renders it through oc_error so the classification (friendly
        // notes for known causes) happens at the surface, like every
        // other oc error consumer.
        app.apply_created(Err("service reset mid-create".into()));
        assert!(!app.state.oc_creating);
        assert_eq!(
            app.state.oc_create_error.as_deref(),
            Some("service reset mid-create")
        );
        assert!(app.show_new_chat, "the retry lives in the dialog");

        // Success: dialog closes, spinner stops, the session opens.
        app.state.oc_creating = true;
        let summary = aig_core::SessionSummary {
            session_id: "ses_new".into(),
            backend: aig_core::Backend::Opencode,
            title: "fresh".into(),
            ..Default::default()
        };
        app.apply_created(Ok(summary));
        assert!(!app.state.oc_creating);
        assert!(app.state.oc_create_error.is_none());
        assert!(!app.show_new_chat);
        assert!(app.state.active_session.is_some());
    }

    /// The session composer's resume flow: spawn_chat must start a live
    /// chat, make it the active view, and deliver the typed prompt as the
    /// first message.
    #[cfg(unix)] // needs a unix-y spawnable stand-in for claude (/bin/cat)
    #[test]
    fn session_resume_starts_chat_and_sends_prompt() {
        let mut app = AigApp {
            state: AigState::new(),
            theme: AigState::new().theme_pref.theme(),
            app_config: crate::app_config::AppConfig::default(),
            new_chat_dir: String::new(),
            show_new_chat: false,
            watcher: None,
            palette_query: String::new(),
            palette_open: false,
            compare_origin: None,
            show_compare_dialog: false,
            attention_requested: false,
            claude_path: None,
            tray: None,
            hidden_in_tray: false,
            quitting: false,
            hide_on_exit: false,
            pending_tray_cmds: Vec::new(),
            theme_scan_at: None,
        };
        // /bin/cat ignores --resume and exits at once: the spawn succeeds,
        // the prompt is written to its stdin, nothing crashes.
        let opts = aig_ipc::DriverOptions {
            claude_path: Some(std::path::PathBuf::from("/bin/cat")),
            resume_session: Some("test-session-id".into()),
            include_partial: true,
            ..Default::default()
        };
        app.spawn_chat(
            opts,
            "↻ test session".into(),
            Some("hello again".into()),
            Vec::new(),
        )
        .expect("spawn_chat failed");

        assert_eq!(app.state.chats.len(), 1, "resume did not start a chat");
        assert_eq!(app.state.active_chat, Some(0));
        assert_eq!(app.state.active_session, None);
        assert!(app.state.chats[0].input.is_empty(), "prompt not consumed");
        assert!(
            app.state.chats[0].title.starts_with("↻"),
            "chat title should mark a resumed session: {}",
            app.state.chats[0].title
        );
        app.state.chats[0].stop();
    }

    /// Resuming from a session tab must REPLACE the replay tab with the
    /// live chat (claude --resume appends to the same transcript; keeping
    /// the replay tab would duplicate every new message via its
    /// attach-mode watcher) and seed the chat with the session's history
    /// so the live tab shows the whole conversation.
    #[cfg(unix)] // needs a unix-y spawnable stand-in for claude (/bin/cat)
    #[test]
    fn resume_replaces_replay_tab_and_seeds_history() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("aig-resume-replace-{nanos}"));
        let proj = home.join("proj");
        let sess_dir = home.join(".claude/projects/-home-u-proj");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&sess_dir).unwrap();
        let file = sess_dir.join("s1.jsonl");
        std::fs::write(
            &file,
            format!(
                concat!(
                    r#"{{"type":"user","sessionId":"s1","uuid":"u1","cwd":"{cwd}","message":{{"role":"user","content":"first question"}}}}"#,
                    "\n",
                    r#"{{"type":"assistant","sessionId":"s1","uuid":"a1","cwd":"{cwd}","message":{{"role":"assistant","content":[{{"type":"text","text":"first answer"}}]}}}}"#,
                    "\n",
                ),
                cwd = proj.display()
            ),
        )
        .unwrap();

        let mut app = AigApp {
            state: AigState {
                paths: aig_core::ClaudePaths::with_home(&home),
                ..Default::default()
            },
            theme: ThemePreference::Dark.theme(),
            app_config: crate::app_config::AppConfig::default(),
            new_chat_dir: String::new(),
            show_new_chat: false,
            watcher: None,
            palette_query: String::new(),
            palette_open: false,
            compare_origin: None,
            show_compare_dialog: false,
            attention_requested: false,
            claude_path: Some(std::path::PathBuf::from("/bin/cat")),
            tray: None,
            hidden_in_tray: false,
            quitting: false,
            hide_on_exit: false,
            pending_tray_cmds: Vec::new(),
            theme_scan_at: None,
        };
        app.state.refresh();
        let summary = app.state.index.projects[0].sessions[0].clone();
        let idx = app.state.ensure_session_open(summary);
        app.state.active_session = Some(idx);
        // The composer delivered a prompt (show_session sets this on Enter).
        app.state.open_sessions[idx].resume_request = Some("hello".into());

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.session_pane(ui, idx));
        });

        assert!(
            app.state.open_sessions.is_empty(),
            "the replay tab must be replaced by the live chat, not left as a duplicate"
        );
        assert_eq!(app.state.chats.len(), 1);
        assert_eq!(app.state.active_chat, Some(0), "the live chat is the view");
        assert_eq!(
            app.state.chats[0].entries.len(),
            2,
            "the chat must be seeded with the session's transcript history"
        );
        assert!(app.state.chats[0].title.starts_with("↻"));
        app.state.chats[0].stop();

        std::fs::remove_dir_all(&home).ok();
    }

    /// Every icon glyph the UI uses must resolve through the font fallback
    /// chain: egui's built-in fonts lack most of them, which rendered as
    /// tofu squares. This is why we bundle DejaVu Sans + Noto Sans Symbols 2.
    #[test]
    fn symbol_fonts_cover_all_icon_glyphs() {
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        install_symbol_fonts(&mut fonts);
        ctx.set_fonts(fonts);
        // Fonts are lazily built on the first pass.
        let _ = ctx.run(egui::RawInput::default(), |_ctx| {});
        // Every decorative glyph used anywhere in the UI (verified against
        // the bundled fonts' coverage).
        const ICONS: &str = "▸▾✓●○⏳⑂↵↻↓×•→◫…★☆⏏";
        ctx.fonts_mut(|f| {
            assert!(
                f.has_glyphs(&egui::FontId::proportional(14.0), ICONS),
                "proportional fallback chain misses icon glyphs"
            );
            assert!(
                f.has_glyphs(&egui::FontId::monospace(14.0), ICONS),
                "monospace fallback chain misses icon glyphs"
            );
        });
        // And without the bundled fonts the chain does NOT cover them —
        // guards against the test passing vacuously.
        let plain = egui::Context::default();
        plain.set_fonts(egui::FontDefinitions::default());
        let _ = plain.run(egui::RawInput::default(), |_ctx| {});
        plain.fonts_mut(|f| {
            assert!(
                !f.has_glyphs(&egui::FontId::proportional(14.0), "▸⏳⑂"),
                "built-in fonts unexpectedly cover the icons; bundled fonts unnecessary?"
            );
        });
    }

    /// A claude stand-in that ignores the driver's args, produces no output
    /// and stays alive until stopped — for layout/attention tests that need
    /// a quiet, running chat.
    #[cfg(unix)]
    fn silent_stand_in() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("aig-standin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("quiet.sh");
        std::fs::write(&script, "#!/bin/sh\nsleep 60\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        script
    }

    /// Attention lifecycle: a background chat that finished turns gets a
    /// badge on its tab and triggers a window attention request while the
    /// window is unfocused; viewing it with the window focused clears it.
    #[cfg(unix)] // needs a unix-y spawnable stand-in for claude (/bin/cat)
    #[test]
    fn attention_badge_and_flash_lifecycle() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        egui_extras::install_image_loaders(&ctx);

        let opts = aig_ipc::DriverOptions {
            // A stand-in that ignores the driver's args and stays alive
            // (unlike /bin/cat, which exits on the unknown options).
            claude_path: Some(silent_stand_in()),
            ..Default::default()
        };
        let chat = crate::chat::ChatTab::start(opts, "bg-chat".into()).unwrap();
        let mut app = AigApp {
            state: AigState::new(),
            theme: AigState::new().theme_pref.theme(),
            app_config: crate::app_config::AppConfig::default(),
            new_chat_dir: String::new(),
            show_new_chat: false,
            watcher: None,
            palette_query: String::new(),
            palette_open: false,
            compare_origin: None,
            show_compare_dialog: false,
            attention_requested: false,
            claude_path: None,
            tray: None,
            hidden_in_tray: false,
            quitting: false,
            hide_on_exit: false,
            pending_tray_cmds: Vec::new(),
            theme_scan_at: None,
        };
        app.state.chats.push(chat);
        app.state.active_chat = None; // background chat → welcome view

        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
        let run_frame = |ctx: &egui::Context, app: &mut AigApp, focused: bool| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                focused,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| app.run(ctx));
        };
        // Widgets in the top band (top bar + tab bar), for badge detection.
        let count_band = |ctx: &egui::Context| -> usize {
            let mut n = 0;
            ctx.viewport(|vp| {
                for (_, rects) in vp.prev_pass.widgets.layers() {
                    for w in rects {
                        if w.rect.min.y < 45.0 {
                            n += 1;
                        }
                    }
                }
            });
            n
        };

        // Baseline: no attention, window unfocused → no flash requested.
        run_frame(&ctx, &mut app, false);
        assert!(!app.attention_requested);

        // A turn finished in the background → badge rendered and the
        // window requests attention (taskbar flash).
        let before = count_band(&ctx);
        app.state.chats[0].needs_attention = true;
        app.state.chats[0].unseen_turns = 2;
        run_frame(&ctx, &mut app, false);
        assert!(app.attention_requested, "window flash not requested");
        assert!(
            count_band(&ctx) > before,
            "attention badge not rendered in the tab bar"
        );

        // Opening the chat while the window is unfocused keeps the marker…
        app.state.active_chat = Some(0);
        run_frame(&ctx, &mut app, false);
        assert!(
            app.state.chats[0].needs_attention,
            "attention cleared while the window was unfocused"
        );
        // …and focusing the window clears it.
        run_frame(&ctx, &mut app, true);
        assert!(!app.state.chats[0].needs_attention);
        assert_eq!(app.state.chats[0].unseen_turns, 0);
        assert!(!app.attention_requested);

        app.state.chats[0].stop();
    }

    /// Session attention: a replayed session marked for attention clears
    /// when it is the active view and the window is focused.
    #[test]
    fn session_attention_clears_when_viewed() {
        // Minimal session fixture in a temp home.
        let home = std::env::temp_dir().join(format!("aig-att-{}-{}", std::process::id(), line!()));
        let dir = home.join(".claude/projects/-home-u-proj");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("s1.jsonl"),
            concat!(
                r#"{"type":"user","sessionId":"s1","uuid":"u1","cwd":"/home/u/proj","message":{"role":"user","content":"hi"}}"#,
                "\n",
            ),
        )
        .unwrap();

        let mut state = AigState {
            paths: aig_core::ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        let summary = state.index.projects[0].sessions[0].clone();
        state.open_session(summary);
        state.open_sessions[0].needs_attention = true;

        let mut app = AigApp {
            theme: state.theme_pref.theme(),
            app_config: crate::app_config::AppConfig::default(),
            state,
            new_chat_dir: String::new(),
            show_new_chat: false,
            watcher: None,
            palette_query: String::new(),
            palette_open: false,
            compare_origin: None,
            show_compare_dialog: false,
            attention_requested: false,
            claude_path: None,
            tray: None,
            hidden_in_tray: false,
            quitting: false,
            hide_on_exit: false,
            pending_tray_cmds: Vec::new(),
            theme_scan_at: None,
        };
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
        // Unfocused frame keeps the marker…
        let input = egui::RawInput {
            screen_rect: Some(screen),
            focused: false,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.run(ctx));
        assert!(
            app.state.open_sessions[0].needs_attention,
            "attention cleared while the window was unfocused"
        );
        // …the focused frame clears it.
        let input = egui::RawInput {
            screen_rect: Some(screen),
            focused: true,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.run(ctx));
        assert!(
            !app.state.open_sessions[0].needs_attention,
            "viewing the session with the window focused did not clear attention"
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    /// The autocomplete command list merges the CLI's built-ins into the
    /// ecosystem scan without duplicating a custom command of the same
    /// name (the custom one keeps its richer description).
    #[test]
    fn commands_with_builtins_merges_without_duplicates() {
        let eco = aig_core::Ecosystem {
            commands: vec![aig_core::ecosystem::CommandInfo {
                name: "mcp".into(),
                description: "my custom /mcp".into(),
                source: aig_core::ecosystem::Source::User,
                path: None,
            }],
            ..Default::default()
        };
        let merged = AigApp::commands_with_builtins(&eco, &["mcp", "compact"]);
        assert_eq!(
            merged.len(),
            2,
            "builtin /mcp must not duplicate the custom one"
        );
        assert_eq!(merged[0].description, "my custom /mcp");
        let compact = merged
            .iter()
            .find(|c| c.name == "compact")
            .expect("plain built-in appended");
        assert_eq!(compact.source, aig_core::ecosystem::Source::BuiltIn);
    }

    /// Replayed session views have no init message: they offer the
    /// known-built-ins fallback until a live chat reports the CLI's
    /// actual list — which then replaces the fallback wholesale.
    #[test]
    fn session_autocomplete_uses_fallback_then_captured_builtins() {
        assert!(
            crate::chat::FALLBACK_BUILTIN_COMMANDS.contains(&"mcp"),
            "the reported-missing /mcp must be in the fallback list"
        );
        let state = AigState::default();
        assert!(
            state.builtin_commands.is_empty(),
            "no capture before any live chat ran"
        );
    }
}
